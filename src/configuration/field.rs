//! Per-field configuration parsing.
//!
//! `FromConfig` derives used to call the generic `parse_config::<T>` once per
//! field, which monomorphized the whole lookup (key push, read recording,
//! placeholder expansion, field default handling) once per field type in every
//! consumer crate. The lookup now lives in the non-generic
//! [`ConfigContext::begin_field`], and [`ConfigContext::parse_field`] is the only
//! generic piece: a thin trampoline per field type around
//! `begin_field` + `T::from_config` + `end_field`.
//!
//! `do_parse_config` (the `parse_config`, `Vec`, map, and placeholder-recursion
//! path) keeps the lookup inlined per type and expands the same
//! `resolve_field` macro as `begin_field`, so the two paths cannot drift.

use crate::err::ConfigError;
use crate::key::PartialKeyIter;
use crate::sys::HashSet;

use super::ConfigContext;
use super::value::ConfigValue;

/// State for one field entered on a [`ConfigContext`].
///
/// [`ConfigContext::begin_field`] returns it after pushing the field key,
/// resolving the value, and installing the field default; passing it to
/// [`ConfigContext::end_field`] undoes those steps. This is the non-generic half
/// of a field parse: the lookup is compiled once here instead of once per field
/// type.
#[doc(hidden)]
#[allow(missing_debug_implementations)]
pub struct FieldParse<'a> {
    mark: usize,
    default: Option<ConfigValue<'static>>,
    value: Option<ConfigValue<'a>>,
}

impl<'a> FieldParse<'a> {
    /// Take the resolved value out of the field.
    ///
    /// `None` means the key was absent and the field has no default, exactly
    /// what `from_config` receives for a missing key.
    #[doc(hidden)]
    #[inline]
    pub fn take(&mut self) -> Option<ConfigValue<'a>> {
        self.value.take()
    }
}

/// Resolve one field key and return `(mark, previous_default, value)`.
///
/// Pushes the key, records the read, expands any placeholder, applies the field
/// default, and installs that default on the context. A malformed placeholder
/// pops the key and returns the error from the surrounding function.
///
/// `ConfigContext::begin_field` and `do_parse_config` both expand this, so the
/// shared derive getter and the inlined `parse_config` path cannot drift apart.
macro_rules! resolve_field {
    ($context:expr, $partial_key:expr, $default_value:expr, $history:expr) => {{
        let default_value = $default_value;
        let mark = $context.key.push($partial_key);
        $context.note_read();
        let source_value = $context
            .source
            .get_value(&$context.key, $context.separator_equivalence);
        // The default is only consulted when the key is absent or explicitly
        // empty; cloning it eagerly allocates for every configured field that
        // declares one.
        let uses_default =
            default_value.is_some() && source_value.as_ref().is_none_or(ConfigValue::is_empty_str);
        let field_default = if uses_default {
            default_value.as_ref().map(ConfigValue::clone_static)
        } else {
            None
        };
        let value = match source_value.or(default_value) {
            Some(ConfigValue::StrRef(s)) => match $context.parse_placeholder(s, $history) {
                Ok((true, _)) => Some(ConfigValue::StrRef(s)),
                Ok((false, v)) => v,
                Err(error) => {
                    $context.key.pop(mark);
                    return Err(error);
                }
            },
            Some(ConfigValue::Str(s)) => match $context.parse_placeholder(&s, $history) {
                Ok((true, _)) => Some(ConfigValue::Str(s)),
                Ok((_, v)) => v,
                Err(error) => {
                    $context.key.pop(mark);
                    return Err(error);
                }
            },
            #[cfg(feature = "rand")]
            Some(ConfigValue::Rand(s)) => Some(super::source::random::normalize(s)),
            v => v,
        };
        let previous_default = core::mem::replace(&mut $context.default, field_default);
        (mark, previous_default, value)
    }};
}

impl<'a> ConfigContext<'a> {
    /// Shared, non-generic lookup behind [`parse_field`](Self::parse_field).
    ///
    /// The resolved value and the saved field default travel in [`FieldParse`],
    /// so the lookup is compiled once here instead of once per field type.
    #[doc(hidden)]
    pub fn begin_field<'v>(
        &mut self,
        partial_key: &'a str,
        default_value: Option<ConfigValue<'v>>,
    ) -> Result<FieldParse<'v>, ConfigError>
    where
        'a: 'v,
    {
        let partial_key = PartialKeyIter::from(partial_key);
        let (mark, default, value) =
            resolve_field!(self, partial_key, default_value, &mut HashSet::new());
        Ok(FieldParse {
            mark,
            default,
            value,
        })
    }

    /// Check that the current subtree is a mapping.
    ///
    /// Shared, non-generic shape check emitted by `#[derive(FromConfig)]` for
    /// named structs; the field-level checks for collections and scalars stay
    /// in their `FromConfig` implementations. The permissive fast path is one
    /// branch so it can be inlined, while the strict checks stay shared.
    #[doc(hidden)]
    #[inline(always)]
    pub fn check_struct_shape(&self, value: Option<&ConfigValue<'_>>) -> Result<(), ConfigError> {
        if !self.strict_shapes() {
            return Ok(());
        }
        self.check_struct_shape_strict(value)
    }

    fn check_struct_shape_strict(
        &self,
        value: Option<&ConfigValue<'_>>,
    ) -> Result<(), ConfigError> {
        if let Some(value) = value {
            if !value.is_empty_str() {
                return Err(self.shape_mismatch("mapping", value.type_name()));
            }
        }
        if self.has_indexed_children() {
            return Err(self.shape_mismatch("mapping", "sequence"));
        }
        Ok(())
    }

    /// Restore the previous field default and pop the field key.
    ///
    /// [`parse_field`](Self::parse_field) calls this before it inspects the
    /// parse result, so an error never leaves the context in a field scope.
    #[doc(hidden)]
    #[inline]
    pub fn end_field(&mut self, field: FieldParse<'_>) {
        self.default = field.default;
        self.key.pop(field.mark);
    }

    /// Build the load error for two fields that claim the same key at one level.
    ///
    /// `#[config(embed)]` calls this before parsing, when the parent and an
    /// embedded type (or two embedded types) declare the same key.
    #[doc(hidden)]
    pub fn embed_key_conflict(&self, key: &str, owner: &str, other: &str) -> ConfigError {
        ConfigError::ConfigParseError(
            self.current_key(),
            alloc::format!(
                "duplicate key `{key}` at one level: declared by both `{owner}` and `{other}`"
            ),
        )
    }
}
