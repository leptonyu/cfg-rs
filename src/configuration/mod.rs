use alloc::borrow::ToOwned;
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::{
    any::{Any, type_name},
    borrow::Borrow,
};

#[cfg(cfg_rs_std)]
use std::{env::var, path::PathBuf};

use crate::{
    err::{ConfigError, ConfigLock, KeyedCause},
    key::{CacheString, ConfigKey, PartialKeyCollector, PartialKeyIter},
    macros::{cfg_log, impl_default},
    sys::{HashSet, Mutex},
};

use self::strict::{
    ConfigIssue, ConfigReport, ErrorSink, IssueSink, ReadSet, Reported, Severity, Strict,
    WarningSink,
};
use self::value::ConfigValue;

#[cfg(any(cfg_rs_std, test))]
use cfg_derive::FromConfig;

use self::source::{ConfigSource, ConfigSourceAdaptor, ConfigSourceParser};
#[cfg(cfg_rs_std)]
use self::source::{
    SourceOption, cargo::Cargo, environment::PrefixEnvironment, register_by_ext, register_files,
};

#[macro_use]
mod field;
pub(crate) mod patch;
mod placeholder;
pub use field::FieldParse;
pub mod source;
pub(crate) mod storage;
pub(crate) mod strict;
pub(crate) mod value;

pub(crate) use self::storage::{CacheConfigSource, HashSource, collect_unknown};

/// Generate config instance from configuration.
///
/// The most power of this crate is automatically deriving this trait.
/// Please refer to [Derive FromConfig](macro@crate::FromConfig) for details.
pub trait FromConfig: Sized {
    /// Generate config from [`ConfigValue`] under context.
    fn from_config(
        context: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError>;

    /// `true` when an absent value can only mean `None` for `Option<Self>`.
    ///
    /// Scalar values derive from [`FromValue`](crate::FromValue) and never
    /// produce a default without a field default; containers and structs need
    /// the full parse. Used to avoid building a `ConfigNotFound` error that
    /// `Option` immediately discards.
    #[doc(hidden)]
    fn absent_is_none() -> bool {
        false
    }

    /// Keys this type declares at its own level (renamed names, retired
    /// aliases). `#[config(embed)]` compares them before parsing; manual impls
    /// keep the empty default.
    #[doc(hidden)]
    const FIELD_KEYS: &'static [&'static str] = &[];

    /// [`FIELD_KEYS`](Self::FIELD_KEYS) plus embedded types' keys, recursively.
    #[doc(hidden)]
    fn flattened_keys() -> impl Iterator<Item = &'static str> + Clone {
        Self::FIELD_KEYS.iter().copied()
    }
    #[doc(hidden)]
    fn patch_deep(_path: &str) -> bool {
        false
    }
}

/// Config with prefix. This trait is auto derived by [FromConfig](macro@crate::FromConfig).
pub trait FromConfigWithPrefix: FromConfig {
    /// Predefined key of config, so you don't have to provide it.
    fn prefix() -> &'static str;
}

/// Configuration Context.
///
/// The context carries the current config key and the sources. It is created for
/// a partial key and supports parsing with a default value, which is how
/// `FromConfig` walks a configuration tree.
///
/// During a report parse it also carries the strict-mode state:
///
/// * the [`Strict`] policy (`presence`, `shapes`, and unknown-key settings);
/// * the shared error sink and warning list used by
///   [`Configuration::get_report`](crate::Configuration::get_report);
/// * the read set used to compute unknown keys;
/// * the current field default, so an explicit empty value can fall back to it.
///
/// In permissive mode these fields are empty and every strict check is a cheap
/// branch. Consumer `FromConfig` implementations can use the context helpers
/// documented on this type; derive-generated code uses the `#[doc(hidden)]`
/// ones.
#[allow(missing_debug_implementations)]
pub struct ConfigContext<'a> {
    key: ConfigKey<'a>,
    source: &'a HashSource,
    refs: &'a Refresher,
    pub(crate) ref_value_flag: bool,
    policy: Option<&'a Strict>,
    sink: Option<&'a ErrorSink>,
    warnings: Option<&'a WarningSink>,
    reads: Option<&'a ReadSet>,
    default: Option<ConfigValue<'static>>,
    /// Treat `-` and `_` as equivalent during lookups.
    separator_equivalence: bool,
}

impl<'a> ConfigContext<'a> {
    pub(crate) fn new(key: ConfigKey<'a>, source: &'a HashSource, refs: &'a Refresher) -> Self {
        Self {
            key,
            source,
            refs,
            ref_value_flag: false,
            policy: None,
            sink: None,
            warnings: None,
            reads: None,
            default: None,
            separator_equivalence: true,
        }
    }

    #[inline]
    pub(crate) fn with_separator_equivalence(mut self, enabled: bool) -> Self {
        self.separator_equivalence = enabled;
        self
    }

    /// Whether `-` and `_` are treated as equivalent during lookups.
    #[inline]
    pub(crate) fn separator_equivalence(&self) -> bool {
        self.separator_equivalence
    }

    #[inline]
    pub(crate) fn with_policy(mut self, policy: Option<&'a Strict>) -> Self {
        self.policy = policy;
        self
    }

    #[inline]
    pub(crate) fn with_sink(mut self, sink: Option<&'a ErrorSink>) -> Self {
        self.sink = sink;
        self
    }

    #[inline]
    pub(crate) fn with_warnings(mut self, warnings: Option<&'a WarningSink>) -> Self {
        self.warnings = warnings;
        self
    }

    #[inline]
    pub(crate) fn with_reads(mut self, reads: Option<&'a ReadSet>) -> Self {
        self.reads = reads;
        self
    }

    pub(crate) fn as_refresher(&self) -> &Refresher {
        self.refs
    }

    pub(crate) fn enter_ref_value(&mut self) -> Result<(), ConfigError> {
        if self.ref_value_flag {
            return Err(ConfigError::RefValueRecursiveError);
        }
        self.ref_value_flag = true;
        Ok(())
    }

    pub(crate) fn leave_ref_value(&mut self) {
        self.ref_value_flag = false;
    }

    /// Record a finding. In report mode it is pushed into the shared sink and
    /// `Ok(())` is returned; otherwise the error is returned unchanged.
    ///
    /// The private "already reported" sentinel is filtered here, so generated
    /// code never has to branch on it.
    #[doc(hidden)]
    pub fn note_error(&mut self, error: ConfigError) -> Result<(), ConfigError> {
        match self.sink {
            Some(sink) => {
                if !Self::is_reported(&error) {
                    sink.borrow_mut().push(error);
                }
                Ok(())
            }
            None => Err(error),
        }
    }

    /// The sentinel returned by a nested type that already pushed its errors.
    #[doc(hidden)]
    #[must_use]
    pub fn reported(&self) -> ConfigError {
        ConfigError::from_cause(Reported)
    }

    #[inline]
    pub(crate) fn is_reported(error: &ConfigError) -> bool {
        match error {
            ConfigError::ConfigCause(cause) => cause.downcast_ref::<Reported>().is_some(),
            _ => false,
        }
    }

    /// Whether the strict presence policy is enabled.
    #[doc(hidden)]
    #[must_use]
    pub fn strict_presence(&self) -> bool {
        self.policy.is_some_and(|p| p.presence)
    }

    /// Whether the strict shape policy is enabled.
    #[doc(hidden)]
    #[must_use]
    pub fn strict_shapes(&self) -> bool {
        self.policy.is_some_and(|p| p.shapes)
    }

    /// Whether any strict policy is configured.
    #[inline]
    pub(crate) fn strict_mode(&self) -> bool {
        self.policy.is_some()
    }

    /// Build a parse error that keeps the key even for primitive `FromStr`
    /// failures.
    #[inline]
    pub(crate) fn parse_cause<E: core::error::Error + 'static>(&self, cause: E) -> ConfigError {
        ConfigError::from_cause(KeyedCause::new(self.current_key(), cause))
    }

    /// Clone the current strict policy, if any.
    #[inline]
    pub(crate) fn strict_policy(&self) -> Option<Strict> {
        self.policy.cloned()
    }

    /// `true` when a value or at least one child key exists at the current key.
    ///
    /// This is the presence check used by `Option<T>` in strict mode: a key that
    /// only has children is present, even when it has no scalar value.
    #[doc(hidden)]
    #[must_use]
    pub fn is_present(&self) -> bool {
        self.source.has_entry(&self.key, self.separator_equivalence)
    }

    /// `true` when the current key has registered child keys, of either kind.
    #[doc(hidden)]
    #[must_use]
    pub fn has_children(&self) -> bool {
        self.source
            .has_children(&self.key, self.separator_equivalence)
    }

    /// `true` when the current key has indexed children.
    #[doc(hidden)]
    #[must_use]
    pub fn has_indexed_children(&self) -> bool {
        self.source
            .has_indexed_children(&self.key, self.separator_equivalence)
    }

    /// `true` when the current key has named children.
    #[doc(hidden)]
    #[must_use]
    pub fn has_named_children(&self) -> bool {
        self.source
            .has_named_children(&self.key, self.separator_equivalence)
    }

    /// The container kind of the current key's children (`"mapping"` or
    /// `"sequence"`), used in shape diagnostics.
    #[doc(hidden)]
    #[must_use]
    pub fn children_kind(&self) -> &'static str {
        let keys = self.collect_keys();
        if keys.int_key.is_some() && keys.str_key.is_empty() {
            "sequence"
        } else {
            "mapping"
        }
    }

    /// Build a shape error and consume the mismatched subtree for unknown-key
    /// detection.
    #[doc(hidden)]
    #[must_use]
    pub fn shape_mismatch(&self, expected: &'static str, found: &'static str) -> ConfigError {
        self.mark_subtree_read();
        ConfigError::ConfigTypeMismatch(self.current_key(), found, expected)
    }

    /// Mark the current key and its descendants as read.
    pub(crate) fn mark_subtree_read(&self) {
        let Some(reads) = self.reads else {
            return;
        };
        self.source.mark_subtree(
            self.key.as_str(),
            &mut reads.borrow_mut(),
            self.separator_equivalence,
        );
    }

    /// `true` when the absolute key has a value or child keys.
    #[doc(hidden)]
    #[must_use]
    pub fn is_present_absolute(&self, key: &str) -> bool {
        let mut cache = CacheString::new();
        let mut absolute = cache.new_key();
        absolute.push(key);
        self.source.has_entry(&absolute, self.separator_equivalence)
    }

    /// Parse an absolute key, sharing policy, sink, warnings, and read set.
    #[doc(hidden)]
    pub fn parse_absolute_config<T: FromConfig>(&mut self, key: &str) -> Result<T, ConfigError> {
        let mut cache = CacheString::new();
        let mut nested = ConfigContext {
            key: cache.new_key(),
            source: self.source,
            refs: self.refs,
            ref_value_flag: false,
            policy: self.policy,
            sink: self.sink,
            warnings: self.warnings,
            reads: self.reads,
            default: None,
            separator_equivalence: self.separator_equivalence,
        };
        nested.parse_config(key, None)
    }

    /// Check a retired key and report it according to `level`.
    ///
    /// Returns `false` when the key was found at `error` level, so the caller
    /// does not construct the value.
    #[doc(hidden)]
    pub fn check_retired(
        &mut self,
        key: &'a str,
        message: Option<&str>,
        level: &str,
    ) -> Result<bool, ConfigError> {
        let mark = self.key.push(key);
        let path = self.current_key();
        let present = self.is_present();
        if !present {
            self.key.pop(mark);
            return Ok(true);
        }
        self.mark_subtree_read();
        self.key.pop(mark);
        let message = message.unwrap_or("removed key").to_owned();
        match level {
            "error" | "deny" => {
                self.note_error(ConfigError::ConfigParseError(path, message))?;
                Ok(false)
            }
            "warn" => {
                self.push_warning(path, message);
                Ok(true)
            }
            _ => Ok(true),
        }
    }

    /// Parse `key`, falling back to the absolute `old` key when it is absent.
    ///
    /// A successful fallback emits a warning. Both keys present is an error.
    #[doc(hidden)]
    pub fn parse_renamed<T: FromConfig>(
        &mut self,
        key: &'a str,
        old: &str,
        message: Option<&str>,
        default: Option<ConfigValue<'_>>,
    ) -> Result<T, ConfigError> {
        let mark = self.key.push(key);
        let new_path = self.current_key();
        let new_present = self.is_present();
        self.key.pop(mark);
        let old_present = self.is_present_absolute(old);
        if new_present && old_present {
            let mark = self.key.push(key);
            self.mark_subtree_read();
            self.key.pop(mark);
            self.mark_absolute_read(old);
            let message = format!("both '{old}' and '{new_path}' are set");
            return Err(ConfigError::ConfigParseError(new_path, message));
        }
        if !new_present && old_present {
            let value = self.parse_absolute_config::<T>(old)?;
            let message =
                message.map_or_else(|| format!("renamed from '{old}'"), ToString::to_string);
            self.push_warning(new_path, message);
            return Ok(value);
        }
        self.do_parse_config::<T, _>(key, default, &mut HashSet::new())
    }

    /// Build an issue sink for a struct-level `custom_issues` validator.
    #[doc(hidden)]
    #[must_use]
    pub fn issue_sink(&self) -> IssueSink<'a> {
        let prefix = self.current_key();
        IssueSink::new(
            self.sink,
            self.warnings,
            self.source
                .origin_of(self.current_key_str(), self.separator_equivalence),
            prefix,
        )
    }

    fn push_warning(&self, path: String, message: String) {
        let origin = self.source.origin_of(&path, self.separator_equivalence);
        if let Some(warnings) = self.warnings {
            warnings.borrow_mut().push(ConfigIssue {
                path,
                message,
                origin,
            });
        } else {
            cfg_log!(log::Level::Warn, "config issue at {}: {}", path, message);
        }
    }

    fn mark_absolute_read(&self, key: &str) {
        let Some(reads) = self.reads else {
            return;
        };
        let mut cache = CacheString::new();
        let mut absolute = cache.new_key();
        absolute.push(key);
        self.source.mark_subtree(
            absolute.as_str(),
            &mut reads.borrow_mut(),
            self.separator_equivalence,
        );
    }

    /// `true` when a field default is in scope.
    #[inline]
    pub(crate) fn has_field_default(&self) -> bool {
        self.default.is_some()
    }

    /// Run `f` with the field default suppressed, restoring it afterwards.
    #[inline]
    pub(crate) fn without_field_default<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let default = self.default.take();
        let result = f(self);
        self.default = default;
        result
    }

    /// Apply `parse` to the field default, when one is in scope.
    ///
    /// The closure keeps the default value private to `ConfigContext` while
    /// letting the caller decide how to parse it.
    #[inline]
    pub(crate) fn parse_default<T>(
        &mut self,
        parse: impl FnOnce(&mut Self, ConfigValue<'static>) -> T,
    ) -> Option<T> {
        let default = self.default.as_ref()?.clone_static();
        Some(parse(self, default))
    }

    /// Mark the current key as read.
    #[inline]
    fn note_read(&self) {
        if let Some(reads) = self.reads {
            let key = self
                .source
                .resolve(self.key.as_str(), self.separator_equivalence);
            let path = key.as_deref().unwrap_or(self.key.as_str());
            reads.borrow_mut().insert(path.into());
        }
    }

    /// Parse one field by key, with an optional default.
    ///
    /// The shared entry point emitted by `#[derive(FromConfig)]` for every
    /// field. Only the `T` in this signature is generic, so the consumer crate
    /// monomorphizes a small trampoline per field type instead of the whole
    /// lookup; the lookup itself is resolved by the non-generic
    /// [`begin_field`](Self::begin_field).
    ///
    /// The key is pushed and the field default installed before the field type
    /// parses, and both are unwound before this function returns, so an error
    /// never leaves the context in a field scope.
    ///
    /// # Errors
    ///
    /// Returns the field's parse error, including a malformed placeholder
    /// expression.
    #[doc(hidden)]
    pub fn parse_field<'v, T: FromConfig>(
        &mut self,
        partial_key: &'a str,
        default_value: Option<ConfigValue<'v>>,
    ) -> Result<T, ConfigError>
    where
        'a: 'v,
    {
        let mut field = self.begin_field(partial_key, default_value)?;
        let value = T::from_config(self, field.take());
        self.end_field(field);
        value
    }

    #[inline]
    pub(crate) fn do_parse_config<T: FromConfig, K: Into<PartialKeyIter<'a>>>(
        &mut self,
        partial_key: K,
        default_value: Option<ConfigValue<'_>>,
        history: &mut HashSet<String>,
    ) -> Result<T, ConfigError> {
        // This path is used by `parse_config`, `Vec`, maps, and placeholder
        // recursion; it keeps the lookup inlined per type, as it has always
        // been, so hot element parsing does not pay a second call.
        let (mark, previous_default, value) =
            resolve_field!(self, partial_key.into(), default_value, history);
        let value = T::from_config(self, value);
        self.default = previous_default;
        self.key.pop(mark);
        value
    }

    /// Parse partial config by partial key and default value.
    #[inline]
    pub fn parse_config<T: FromConfig>(
        &mut self,
        partial_key: &'a str,
        default_value: Option<ConfigValue<'_>>,
    ) -> Result<T, ConfigError> {
        self.do_parse_config(partial_key, default_value, &mut HashSet::new())
    }

    /// Get current key in context.
    ///
    /// This is the spelling the key resolves to in the configuration (or the
    /// requested spelling when the key is absent), used in diagnostics. The
    /// requested form used for matching is available through
    /// [`current_key_str`](Self::current_key_str).
    #[inline]
    pub fn current_key(&self) -> String {
        self.source
            .resolve(self.key.as_str(), self.separator_equivalence)
            .map_or_else(|| self.key.to_string(), |path| path.into_owned())
    }

    /// Borrowed requested spelling of the current key, used for matching and by
    /// generated code to avoid allocating for presence checks.
    #[doc(hidden)]
    pub fn current_key_str(&self) -> &str {
        self.key.as_str()
    }

    #[inline]
    pub(crate) fn type_mismatch<T: Any>(&self, value: &ConfigValue<'_>) -> ConfigError {
        let tp = match value {
            ConfigValue::StrRef(_) => "String",
            ConfigValue::Str(_) => "String",
            ConfigValue::Int(_) => "Integer",
            ConfigValue::Float(_) => "Float",
            ConfigValue::Bool(_) => "Bool",
            #[cfg(feature = "rand")]
            ConfigValue::Rand(_) => "Random",
        };
        ConfigError::ConfigTypeMismatch(self.current_key(), tp, type_name::<T>())
    }

    #[inline]
    pub(crate) fn not_found(&self) -> ConfigError {
        ConfigError::ConfigNotFound(self.current_key())
    }

    /// Parse config value error.
    #[inline]
    pub fn parse_error(&self, value: &str) -> ConfigError {
        ConfigError::ConfigParseError(self.current_key(), value.to_owned())
    }

    pub(crate) fn collect_keys(&self) -> PartialKeyCollector<'a> {
        let mut c = PartialKeyCollector::new();
        self.source
            .collect_keys(&self.key, &mut c, self.separator_equivalence);
        c
    }

    /// Named children of the current key, ready for map parsing.
    pub(crate) fn named_children(&self) -> Vec<&'a str> {
        self.source
            .named_children(&self.key, self.separator_equivalence)
    }

    /// Number of indexed children of the current key.
    pub(crate) fn child_count(&self) -> Option<usize> {
        self.source
            .child_count(&self.key, self.separator_equivalence)
    }
}

/// Work to run against a freshly loaded source when a configuration refreshes.
///
/// The callback receives the new source and the refresher itself, never the
/// configuration: naming it here would make the refresher and the
/// configuration depend on each other.
type Refresh = dyn Fn(&HashSource, &Refresher) -> Result<(), ConfigError> + Send + 'static;

pub(crate) struct Refresher {
    max: usize,
    refs: Mutex<Vec<Box<Refresh>>>,
}

impl Refresher {
    pub(crate) fn new() -> Self {
        Self {
            max: 1024,
            refs: Mutex::new(vec![]),
        }
    }

    pub(crate) fn push(
        &self,
        refresh: impl Fn(&HashSource, &Refresher) -> Result<(), ConfigError> + Send + 'static,
    ) -> Result<(), ConfigError> {
        // Use try_lock to avoid re-entrant deadlocks during refresh.
        // Lock contention is treated as recursive usage; Refresher should be single-threaded.
        let g = self.refs.try_lock_c()?;
        if let Some(mut g) = g {
            if g.len() >= self.max {
                return Err(ConfigError::TooManyInstances(self.max));
            }
            g.push(Box::new(refresh));
            Ok(())
        } else {
            Err(ConfigError::RefValueRecursiveError)
        }
    }

    pub(crate) fn refresh(&self, source: &HashSource) -> Result<(), ConfigError> {
        let g = self.refs.lock_c()?;
        for refresh in g.iter() {
            refresh(source, self)?;
        }
        Ok(())
    }
}

/// Configuration Instance, See [Examples](https://github.com/leptonyu/cfg-rs/tree/main/examples),
/// [How to Initialize Configuration](index.html#how-to-initialize-configuration) for details.
///
/// Use [`Configuration::builder`] for a fluent setup that defers errors to
/// [`ConfigurationBuilder::build`].
///
/// # Strict loading
///
/// The default behavior is permissive: unknown keys are ignored, and shape
/// mismatches can collapse a section into an empty value. Attach a [`Strict`]
/// policy with [`Configuration::strict`] and load through
/// [`Configuration::get_report`] or
/// [`Configuration::get_predefined_report`] to make a successful load mean the
/// configuration was actually read. The report entry points apply at least
/// [`Strict::default`] and collect every parse, shape, validation, and unknown-key
/// finding in one pass.
///
/// The guarantee is scoped: a report only examines keys under its key (or
/// `T::prefix()`), so disjoint prefixes are the supported way to load several
/// configuration types from one tree. Keys outside every loaded scope are not
/// checked. Without a policy, [`Configuration::get`] and
/// [`Configuration::get_predefined`] keep the 1.x behavior; with a policy they
/// apply presence and shape checks, but only full-report loads check unknown
/// keys.
#[allow(missing_debug_implementations)]
pub struct Configuration {
    pub(crate) source: HashSource,
    max: usize,
    refs: Refresher,
    loaders: Vec<Box<dyn ConfigSource + Send + 'static>>,
    /// Strict policy, installed by `.strict(...)`.
    pub(crate) strict: Option<Strict>,
    /// Treat `-` and `_` as equivalent during lookups.
    pub(crate) separator_equivalence: bool,
    /// Keys cfg-rs itself consumed while building a predefined configuration.
    pub(crate) internal_keys: Vec<String>,
}

impl_default!(Configuration);

impl Configuration {
    /// Create an empty [`Configuration`].
    ///
    /// If you want to use predefined sources, please try [`Configuration::with_predefined`] or [`Configuration::with_predefined_builder`].
    /// For a fluent setup, use [`Configuration::builder`].
    ///
    pub fn new() -> Self {
        Self {
            source: HashSource::new("configuration"),
            max: 64,
            refs: Refresher::new(),
            loaders: vec![],
            strict: None,
            separator_equivalence: true,
            internal_keys: vec![],
        }
    }

    /// Create a configuration from the process command-line arguments.
    ///
    /// This reads `std::env::args_os().skip(1)` and parses `--KEY` and
    /// `--KEY=VALUE` arguments with [`CliArgsParser`](crate::CliArgsParser).
    /// The returned configuration contains only the argument source; combine
    /// [`Configuration::builder`] with [`ConfigurationBuilder::args`] to layer
    /// files and environment variables. This reads the real process arguments,
    /// so use [`Configuration::parse_args_from`] in tests that pass their own
    /// flags to the harness.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::parse_args().unwrap();
    /// let port: u16 = config.get("port").unwrap();
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn parse_args() -> Result<Self, ConfigError> {
        Self::parse_args_from(std::env::args_os().skip(1))
    }

    /// Create a configuration from an explicit argument list.
    ///
    /// The default parser accepts `--KEY` and `--KEY=VALUE`; a single `-` in
    /// the option name is rewritten to `_`, matching field names such as
    /// `max_connections`. See [`ArgsSource`](crate::ArgsSource) for the full
    /// grammar.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::parse_args_from(["--max-connections=8"]).unwrap();
    /// assert_eq!(config.get::<usize>("max_connections").unwrap(), 8);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn parse_args_from<I, S>(args: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        Self::builder().args_from(args).build()
    }

    /// Create a configuration from an explicit argument list with a custom
    /// parser.
    ///
    /// The parser receives the arguments converted to UTF-8 and writes values
    /// through [`ConfigSourceBuilder`](crate::source::ConfigSourceBuilder).
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// struct KeyValue;
    ///
    /// impl ArgsParser for KeyValue {
    ///     fn parse(
    ///         &self,
    ///         args: &[String],
    ///         out: &mut source::ConfigSourceBuilder<'_>,
    ///     ) -> Result<(), ConfigError> {
    ///         for arg in args {
    ///             if let Some((key, value)) =
    ///                 arg.strip_prefix("--kv=").and_then(|value| value.split_once('='))
    ///             {
    ///                 out.set(key, value.to_owned());
    ///             }
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let config = Configuration::parse_args_with(
    ///     KeyValue,
    ///     ["--kv=app.port=8080"],
    /// )
    /// .unwrap();
    /// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn parse_args_with<P, I, S>(parser: P, args: I) -> Result<Self, ConfigError>
    where
        P: source::args::ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        Self::builder().args_with(parser, args).build()
    }

    /// Register all env variables with prefix, default prefix is `CFG`.
    ///
    /// * `prefix` - Env variable prefix.
    ///
    /// If prefix is `CFG`, then all env variables with pattern `CFG_*` will be added into configuration.
    ///
    /// Examples:
    /// 1. `CFG_APP_NAME` => `app.name`
    /// 2. `CFG_APP_0_NAME` => `app[0].name`
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().env(prefix)` instead"
    )]
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn register_prefix_env(self, prefix: &str) -> Result<Self, ConfigError> {
        self.add_source(PrefixEnvironment::new(prefix))
    }

    /// Register file source, this method uses file extension[^ext] to choose how to parsing configuration.
    ///
    /// * `path` - Config file path.
    /// * `required` - Whether config file must exist.
    ///
    /// See [Supported File Formats](index.html#supported-file-format) for details.
    ///
    /// [^ext]: `cfg-rs` does not **enable** any file format by default, please enable specific features when use this method.
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().file(path)` or `.optional_file(path)` instead"
    )]
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn register_file<P: Into<PathBuf>>(
        self,
        path: P,
        required: bool,
    ) -> Result<Self, ConfigError> {
        self.add_file(path.into(), required)
    }

    /// Register random value source, must enable feature **rand**.
    ///
    /// Supported integer types:
    /// * random.u8
    /// * random.u16
    /// * random.u32
    /// * random.u64
    /// * random.u128
    /// * random.usize
    /// * random.i8
    /// * random.i16
    /// * random.i32
    /// * random.i64
    /// * random.i128
    /// * random.isize
    #[cfg(feature = "rand")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rand")))]
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().random()` instead"
    )]
    pub fn register_random(self) -> Result<Self, ConfigError> {
        self.add_source(source::random::Random)
    }

    /// Register customized source, see [How to Initialize Configuration](index.html#how-to-initialize-configuration),
    /// [ConfigSource](source/trait.ConfigSource.html) for details.
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().source(source)` instead"
    )]
    pub fn register_source<L: ConfigSource + 'static>(
        self,
        loader: L,
    ) -> Result<Self, ConfigError> {
        self.add_source(loader)
    }

    /// Record the `app.sources.<format>.enabled` keys consumed by `SourceOption`.
    #[cfg(cfg_rs_std)]
    fn record_internal_source_keys(&mut self) {
        #[cfg(feature = "rand")]
        self.internal_keys
            .push("app.sources.random.enabled".to_owned());
        #[cfg(feature = "toml")]
        self.internal_keys
            .push("app.sources.toml.enabled".to_owned());
        #[cfg(feature = "yaml")]
        self.internal_keys
            .push("app.sources.yaml.enabled".to_owned());
        #[cfg(feature = "json")]
        self.internal_keys
            .push("app.sources.json.enabled".to_owned());
        #[cfg(feature = "ini")]
        self.internal_keys
            .push("app.sources.ini.enabled".to_owned());
    }

    pub(crate) fn add_source<L: ConfigSource + 'static>(
        mut self,
        loader: L,
    ) -> Result<Self, ConfigError> {
        if self.max <= self.loaders.len() {
            return Err(ConfigError::TooManyInstances(self.max));
        }
        let name = loader.name().to_owned();
        let loader = CacheConfigSource::new(loader);
        let builder = &mut self.source.prefixed_with(Some(&name));
        loader.load(builder)?;
        cfg_log!(
            log::Level::Debug,
            "Config source {}:{} registered.",
            self.loaders.len() + 1,
            loader.name()
        );
        self.loaders.push(Box::new(loader));
        Ok(self)
    }

    /// Merge an in-memory source directly into the configuration.
    ///
    /// The fluent builder and the predefined stack already hold a fully built
    /// [`HashSource`]; loading it through [`CacheConfigSource`] would clone
    /// every key and value twice more. Merging moves the entries into the
    /// configuration, while a snapshot keeps the values available to
    /// `refresh()` in the loader slot that `source_names` reports.
    pub(crate) fn add_hash_source(
        mut self,
        source: HashSource,
        snapshot: bool,
    ) -> Result<Self, ConfigError> {
        if self.max <= self.loaders.len() {
            return Err(ConfigError::TooManyInstances(self.max));
        }
        let snapshot = snapshot.then(|| source.snapshot());
        let name = source.name().to_owned();
        let origin = self.source.intern_origin(&name);
        self.source.merge(source, Some(origin));
        if let Some(snapshot) = snapshot {
            self.loaders.push(Box::new(snapshot));
        }
        Ok(self)
    }

    #[cfg(cfg_rs_std)]
    pub(crate) fn add_file(self, path: PathBuf, required: bool) -> Result<Self, ConfigError> {
        register_by_ext(self, path, required)
    }

    #[inline]
    fn reload(&self) -> Result<(bool, Configuration), ConfigError> {
        let mut s = Configuration::new();
        let mut refreshed = false;
        for i in self.loaders.iter() {
            if i.refreshable()? {
                refreshed = true;
            }
        }
        if refreshed {
            for i in self.loaders.iter() {
                let mut c = s.source.prefixed_with(Some(i.name()));
                i.load(&mut c)?;
            }
            self.refs.refresh(&s.source)?;
            cfg_log!(log::Level::Info, "Configuration refreshed");
        }
        Ok((refreshed, s))
    }

    /// Refresh all [RefValue](struct.RefValue.html)s without change [`Configuration`] itself.
    ///
    /// A `RefValue` re-parses its key with the [`Strict`] policy captured at
    /// registration (presence and shape checks only; no unknown-key pass). If a
    /// refreshed value becomes invalid, the previous value is kept and the error
    /// is returned.
    pub fn refresh_ref(&self) -> Result<bool, ConfigError> {
        Ok(self.reload()?.0)
    }

    /// Refresh all [RefValue](struct.RefValue.html)s and [`Configuration`] itself.
    pub fn refresh(&mut self) -> Result<bool, ConfigError> {
        let (x, c) = self.reload()?;
        if x {
            self.source.replace_values(c.source);
        }
        Ok(x)
    }

    /// Set the strict loading policy.
    ///
    /// The policy is applied by [`Configuration::get`] to presence and shape
    /// checks and by the report entry points to every check. Without a policy,
    /// loading keeps the 1.x permissive behavior. The report entry points fall
    /// back to [`Strict::default`] when no policy was attached, so attaching one
    /// is only required to customize it or to enable presence and shape checks in
    /// [`Configuration::get`] and [`Configuration::get_predefined`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct App {
    ///     port: u16,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("port", "8080")
    ///     .strict(Strict::default())
    ///     .build()
    ///     .unwrap();
    /// let report = config.get_report::<App>("");
    /// assert!(report.is_ok());
    /// assert_eq!(report.value.unwrap().port, 8080);
    /// ```
    #[must_use]
    pub fn strict(mut self, strict: Strict) -> Self {
        self.strict = Some(strict);
        self
    }

    /// Treat `-` and `_` as equivalent when looking keys up. Enabled by default.
    ///
    /// Disable it when keys must match exactly, for example when a dynamic map
    /// mixes both spellings on purpose. Dynamic map keys are never rewritten in
    /// either mode; the switch only controls lookup aliases.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::builder()
    ///     .separator_equivalence(false)
    ///     .set("max-connections", "8")
    ///     .build()
    ///     .unwrap();
    ///
    /// assert_eq!(config.get::<u8>("max-connections").unwrap(), 8);
    /// assert!(config.get::<u8>("max_connections").is_err());
    /// ```
    #[must_use]
    pub fn separator_equivalence(mut self, enabled: bool) -> Self {
        self.separator_equivalence = enabled;
        self
    }

    /// Install the strict policy resolved by a builder.
    ///
    /// Unlike [`strict`](Self::strict), this accepts the absence of a policy,
    /// so a builder can pass its own `Option<Strict>` through.
    pub(crate) fn apply_strict(mut self, strict: Option<Strict>) -> Self {
        self.strict = strict;
        self
    }

    /// Resolve `random.*` lookups on demand on the merged source.
    ///
    /// [`from_map`](crate::from_map) and [`from_env`](crate::from_env) enable
    /// the random generator without registering a source, so there is no
    /// loader to carry the flag.
    pub(crate) fn enable_random_resolution(&mut self) {
        self.source.enable_random();
    }

    /// Get config from configuration by key, see [`ConfigKey`] for the key's pattern details.
    ///
    /// * `key` - Config Key.
    ///   Key examples:
    /// 1. `cfg.v1`
    /// 2. `cfg.v2[0]`
    /// 3. `cfg.v3[0][1]`
    /// 4. `cfg.v4.key`
    /// 5. `cfg.v5.arr[0]`
    ///
    /// When a strict policy is configured, this applies the presence (`Option<T>`)
    /// and shape checks to the parsed subtree. It is a single-key lookup: it never
    /// enumerates the tree, so it does not report unknown keys. Use
    /// [`Configuration::get_report`] for a full load.
    #[inline]
    pub fn get<T: FromConfig>(&self, key: &str) -> Result<T, ConfigError> {
        CacheString::with_key(|cache| {
            let mut context = self.new_context(cache);
            context.parse_config(key, None)
        })
    }

    pub(crate) fn new_context<'a>(&'a self, cache: &'a mut CacheString) -> ConfigContext<'a> {
        ConfigContext::new(cache.new_key(), &self.source, &self.refs)
            .with_policy(self.strict.as_ref())
            .with_separator_equivalence(self.separator_equivalence)
    }

    /// Parse one subtree and collect every finding in a [`ConfigReport`].
    ///
    /// The report uses the configured [`Strict`] policy, or [`Strict::default`]
    /// when none was set. It parses into a shared sink so sibling fields, nested
    /// structs, `Vec` elements, and `Map` entries all contribute their errors in
    /// one pass; `value` is `Some` only when the load is clean.
    ///
    /// Unknown-key detection only covers keys under `key`; keys outside that
    /// subtree are not examined, which is what makes disjoint-prefix multi-root
    /// loads work. Keys that cfg-rs itself consumed while building a predefined
    /// configuration are seeded as read. Unknown entries carry their first
    /// writer as [`Origin`](crate::Origin) when known and are sorted by path.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct App {
    ///     port: u16,
    ///     #[config(default = "localhost")]
    ///     host: String,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("port", "8080")
    ///     .build()
    ///     .unwrap();
    /// let report = config.get_report::<App>("");
    /// assert!(report.is_ok());
    /// ```
    #[must_use]
    pub fn get_report<T: FromConfig>(&self, key: &str) -> ConfigReport<T> {
        let policy = self.strict.clone().unwrap_or_default();
        let sink = ErrorSink::default();
        let warnings = WarningSink::default();
        let reads = ReadSet::default();
        {
            let mut reads_ref = reads.borrow_mut();
            for internal in &self.internal_keys {
                reads_ref.insert(internal.as_str().into());
            }
        }
        let outcome = CacheString::with_key(|cache| {
            let mut context = ConfigContext::new(cache.new_key(), &self.source, &self.refs)
                .with_policy(Some(&policy))
                .with_sink(Some(&sink))
                .with_warnings(Some(&warnings))
                .with_reads(Some(&reads))
                .with_separator_equivalence(self.separator_equivalence);
            context.parse_config::<T>(key, None)
        });
        let mut errors = sink.into_inner();
        let warnings = warnings.into_inner();
        let mut value = match outcome {
            Ok(value) => Some(value),
            Err(error) => {
                if !ConfigContext::is_reported(&error) {
                    errors.push(error);
                }
                None
            }
        };
        let unknown = collect_unknown(
            &self.source,
            key,
            &reads.borrow(),
            &policy,
            self.separator_equivalence,
        );
        if unknown.iter().any(|key| key.severity == Severity::Deny) {
            value = None;
        }
        ConfigReport {
            value,
            errors,
            warnings,
            unknown,
        }
    }

    /// Parse the predefined subtree and collect every finding.
    ///
    /// Equivalent to `self.get_report::<T>(T::prefix())`; it uses the configured
    /// [`Strict`] policy, or [`Strict::default`] when none was configured. See
    /// [`Configuration::get_report`] for the collection and scoping guarantees.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// #[config(prefix = "app")]
    /// struct App {
    ///     port: u16,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("app.port", "8080")
    ///     .build()
    ///     .unwrap();
    /// let report = config.get_predefined_report::<App>();
    /// assert!(report.is_ok());
    /// ```
    #[must_use]
    pub fn get_predefined_report<T: FromConfigWithPrefix>(&self) -> ConfigReport<T> {
        self.get_report(T::prefix())
    }

    /// Get config from configuration by key, otherwise return default. See [`ConfigKey`] for the key's pattern details.
    ///
    /// * `key` - Config Key.
    /// * `def` - If config value is not found, then return def.
    ///
    /// With a strict policy, an absent key uses `def`; a present but invalid
    /// subtree returns the error instead of the fallback. Like [`Configuration::get`],
    /// this is a lookup and does not check unknown keys.
    #[inline]
    pub fn get_or<T: FromConfig>(&self, key: &str, def: T) -> Result<T, ConfigError> {
        Ok(self.get::<Option<T>>(key)?.unwrap_or(def))
    }

    /// Get config with predefined key, which is automatically derived by [FromConfig](macro@crate::FromConfig).
    ///
    /// With a strict policy this is a full load of `T::prefix()`: it stops at the
    /// first parse, shape, validation, or denied unknown-key finding. Warnings
    /// from retired/renamed keys are emitted through `log` when the `log` feature
    /// is enabled; use [`Configuration::get_predefined_report`] to inspect them
    /// programmatically.
    #[inline]
    pub fn get_predefined<T: FromConfigWithPrefix>(&self) -> Result<T, ConfigError> {
        if self.strict.is_none() {
            return self.get(T::prefix());
        }
        let report = self.get_predefined_report::<T>();
        for warning in &report.warnings {
            cfg_log!(
                log::Level::Warn,
                "config issue at {}: {}",
                warning.path,
                warning.message
            );
            #[cfg(not(feature = "log"))]
            let _ = warning;
        }
        if report.is_ok() {
            Ok(report.value.expect("is_ok() guarantees a value"))
        } else {
            Err(report.into_first_error(T::prefix()))
        }
    }

    /// Get source names, just for test.
    pub fn source_names(&self) -> Vec<&str> {
        self.loaders.iter().map(|l| l.name()).collect()
    }
}

/// Fluent builder for [`Configuration`].
///
/// Sources are registered in call order and earlier sources win, matching
/// [`Configuration`]'s normal precedence. Errors are deferred until
/// [`build`](ConfigurationBuilder::build), so a chain never needs a `mut`
/// binding or a `?` after every step. [`ConfigurationBuilder::strict`] attaches a
/// [`Strict`] policy to the built configuration.
///
/// # Example
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig)]
/// struct AppCfg {
///     port: u16,
/// }
///
/// let config = Configuration::builder()
///     .set("port", "8080")
///     .build()
///     .unwrap();
/// let app: AppCfg = config.get("").unwrap();
/// assert_eq!(app.port, 8080);
/// ```
#[allow(missing_debug_implementations)]
pub struct ConfigurationBuilder {
    config: Result<Configuration, ConfigError>,
    values: HashSource,
    has_values: bool,
    strict: Option<Strict>,
    separator_equivalence: bool,
    random: bool,
    refresh_snapshot: bool,
}

impl ConfigurationBuilder {
    pub(crate) fn new() -> Self {
        Self {
            config: Ok(Configuration::new()),
            values: HashSource::new("builder"),
            has_values: false,
            strict: None,
            separator_equivalence: true,
            random: false,
            refresh_snapshot: true,
        }
    }

    fn flush_values(mut self) -> Self {
        if self.has_values {
            let values = core::mem::replace(&mut self.values, HashSource::new("builder"));
            self.has_values = false;
            let snapshot = self.refresh_snapshot;
            self.config = self
                .config
                .and_then(|config| config.add_hash_source(values, snapshot));
        }
        self
    }

    fn apply_source<F>(self, f: F) -> Self
    where
        F: FnOnce(Configuration) -> Result<Configuration, ConfigError>,
    {
        let mut builder = self.flush_values();
        builder.config = builder.config.and_then(f);
        builder
    }

    /// Set one key-value pair.
    ///
    /// Consecutive `set`/`values` calls are collected into a single source, so
    /// they keep their relative order without consuming the source limit.
    pub fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, key: K, value: V) -> Self {
        self.values = self.values.set(key, value);
        self.has_values = true;
        self
    }

    /// Set several key-value pairs.
    pub fn values<I, K, V>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Borrow<str>,
        V: Into<ConfigValue<'static>>,
    {
        for (key, value) in values {
            self.values = self.values.set(key, value);
            self.has_values = true;
        }
        self
    }

    /// Register the process command-line arguments as a source.
    ///
    /// The default parser accepts `--KEY` and `--KEY=VALUE`. Register this
    /// source before files and environment variables to give command-line
    /// values the highest priority.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::builder()
    ///     .args()
    ///     .file("app.toml")
    ///     .build()
    ///     .unwrap();
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn args(self) -> Self {
        self.args_from(std::env::args_os().skip(1))
    }

    /// Register an explicit argument list with the default parser.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::builder()
    ///     .args_from(["--app.port=8080"])
    ///     .build()
    ///     .unwrap();
    /// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn args_from<I, S>(self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.source(source::args::ArgsSource::from_args(args))
    }

    /// Register an explicit argument list with a custom parser.
    ///
    /// See [`ArgsParser`](crate::ArgsParser) for the customization contract.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// struct KeyValue;
    ///
    /// impl ArgsParser for KeyValue {
    ///     fn parse(
    ///         &self,
    ///         args: &[String],
    ///         out: &mut source::ConfigSourceBuilder<'_>,
    ///     ) -> Result<(), ConfigError> {
    ///         for arg in args {
    ///             if let Some((key, value)) =
    ///                 arg.strip_prefix("--kv=").and_then(|value| value.split_once('='))
    ///             {
    ///                 out.set(key, value.to_owned());
    ///             }
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .args_with(KeyValue, ["--kv=app.port=8080"])
    ///     .build()
    ///     .unwrap();
    /// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn args_with<P, I, S>(self, parser: P, args: I) -> Self
    where
        P: source::args::ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.source(source::args::ArgsSource::from_args_with(args, parser))
    }

    /// Register a required config file; the parser is chosen by extension.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn file<P: Into<PathBuf>>(self, path: P) -> Self {
        let path = path.into();
        self.apply_source(move |config| config.add_file(path, true))
    }

    /// Register an optional config file; a missing file is not an error.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn optional_file<P: Into<PathBuf>>(self, path: P) -> Self {
        let path = path.into();
        self.apply_source(move |config| config.add_file(path, false))
    }

    /// Register all environment variables with the given prefix.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn env(self, prefix: &str) -> Self {
        self.apply_source(move |config| config.add_source(PrefixEnvironment::new(prefix)))
    }

    /// Register a custom [`ConfigSource`].
    pub fn source<L: ConfigSource + 'static>(self, source: L) -> Self {
        self.apply_source(move |config| config.add_source(source))
    }

    /// Allow `random.*` lookups without registering a named source.
    ///
    /// Used by [`from_map`](crate::from_map) and
    /// [`from_env`](crate::from_env), whose configuration is not exposed, so the
    /// extra loader name would only cost allocations.
    #[cfg(feature = "rand")]
    pub(crate) fn enable_random(mut self) -> Self {
        self.random = true;
        self
    }

    /// The caller drops the finished configuration immediately, so it can never
    /// be refreshed and needs no snapshot of the builder values.
    pub(crate) fn transient(mut self) -> Self {
        self.refresh_snapshot = false;
        self
    }

    /// Reserve room for programmatic values.
    pub(crate) fn reserve_values(mut self, additional: usize) -> Self {
        self.values.reserve(additional);
        self
    }

    /// Register the random value source. Requires the `rand` feature.
    #[cfg(feature = "rand")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rand")))]
    pub fn random(self) -> Self {
        self.apply_source(|config| config.add_source(source::random::Random))
    }

    /// Set the strict loading policy for the resulting [`Configuration`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::builder()
    ///     .set("port", "8080")
    ///     .strict(Strict::default())
    ///     .build()
    ///     .unwrap();
    /// assert_eq!(config.get::<u16>("port").unwrap(), 8080);
    /// ```
    #[must_use]
    pub fn strict(mut self, strict: Strict) -> Self {
        self.strict = Some(strict);
        self
    }

    /// Treat `-` and `_` as equivalent when looking keys up. Enabled by default.
    ///
    /// See [`Configuration::separator_equivalence`] for details.
    #[must_use]
    pub fn separator_equivalence(mut self, enabled: bool) -> Self {
        self.separator_equivalence = enabled;
        self
    }

    /// Finish the builder and return the resulting [`Configuration`].
    pub fn build(mut self) -> Result<Configuration, ConfigError> {
        let strict = self.strict.take();
        let separator_equivalence = self.separator_equivalence;
        let random = self.random;
        let mut config = self.flush_values().config?;
        if random {
            config.enable_random_resolution();
        }
        Ok(config
            .apply_strict(strict)
            .separator_equivalence(separator_equivalence))
    }
}

#[doc(hidden)]
pub fn inline_source_config<S: ConfigSourceParser>(
    name: String,
    content: &'static str,
) -> Result<HashSource, ConfigError> {
    let value = S::parse_source(content)?;
    let mut source = HashSource::new(name);
    value.convert_source(&mut source.prefixed())?;
    Ok(source)
}

/// Parses an embedded source, dispatching on the file extension.
///
/// This lives in the crate (not in the macro) so that `#[cfg(feature = ...)]`
/// is evaluated against `cfg-rs`'s features instead of the caller's.
#[doc(hidden)]
pub fn inline_source_dispatch(
    path: &'static str,
    content: &'static str,
) -> Result<HashSource, ConfigError> {
    let name = format!("inline:{}", path);
    let _ = (&name, content);
    let Some((_, ext)) = path.rsplit_once('.') else {
        return Err(ConfigError::ConfigFileNotSupported(path.into()));
    };
    match ext {
        #[cfg(feature = "toml")]
        "toml" | "tml" => inline_source_config::<source::toml::Toml>(name, content),
        #[cfg(feature = "yaml")]
        "yaml" | "yml" => inline_source_config::<source::yaml::Yaml>(name, content),
        #[cfg(feature = "json")]
        "json" => inline_source_config::<source::json::Json>(name, content),
        #[cfg(feature = "ini")]
        "ini" => inline_source_config::<source::ini::Ini>(name, content),
        _ => Err(ConfigError::ConfigFileNotSupported(path.into())),
    }
}

/// Predefined Configuration Builder. See [init](struct.PredefinedConfigurationBuilder.html#method.init) for details.
///
/// With [`PredefinedConfigurationBuilder::strict`], the policy is attached to the
/// returned [`Configuration`] after `init` finishes its own bookkeeping reads.
/// The keys cfg-rs consumes itself (`app.name`, `app.dir`, `app.profile`,
/// `app.sources.*.enabled`, `env.prefix`) are recorded and seeded into later
/// reports as read, so strict mode never rejects them, while typos under `app.*`
/// still surface.
#[allow(clippy::type_complexity, missing_debug_implementations)]
#[cfg(cfg_rs_std)]
pub struct PredefinedConfigurationBuilder {
    memory: HashSource,
    args: Option<source::args::ArgsSource>,
    cargo: Option<Cargo>,
    prefix: Option<String>,
    init: Option<Box<dyn FnOnce(&Configuration) -> Result<(), ConfigError> + 'static>>,
    strict: Option<Strict>,
    separator_equivalence: bool,
}

#[cfg(cfg_rs_std)]
impl PredefinedConfigurationBuilder {
    pub(crate) fn new() -> Self {
        Self {
            memory: HashSource::new("fixed:FromProgram/CommandLineArgs"),
            args: None,
            cargo: None,
            prefix: None,
            init: None,
            strict: None,
            separator_equivalence: true,
        }
    }

    /// Set the strict loading policy.
    ///
    /// The policy is attached to the returned [`Configuration`] after `init`
    /// finishes its own bookkeeping reads, so strict mode never rejects the keys
    /// cfg-rs consumes while building the predefined sources.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .strict(Strict::default().allow_key(["help", "version"]))
    ///     .init()
    ///     .unwrap();
    /// # let _ = config;
    /// ```
    #[must_use]
    pub fn strict(mut self, strict: Strict) -> Self {
        self.strict = Some(strict);
        self
    }

    /// Treat `-` and `_` as equivalent when looking keys up. Enabled by default.
    ///
    /// See [`Configuration::separator_equivalence`] for details.
    #[must_use]
    pub fn separator_equivalence(mut self, enabled: bool) -> Self {
        self.separator_equivalence = enabled;
        self
    }

    /// Set environment prefix, default value if `CFG`.
    /// By default, following environment variables will be loaded in to configuration.
    /// # Environment Variable Regex Pattern: `CFG_[0-9a-zA-Z]+`
    ///
    /// These are some predefined environment variables:
    /// * `CFG_ENV_PREFIX=CFG`
    /// * `CFG_APP_NAME=app`
    /// * `CFG_APP_DIR=`
    /// * `CFG_APP_PROFILE=`
    ///
    /// You can change `CFG` to other prefix by this method.
    pub fn set_prefix_env<K: ToString>(mut self, prefix: K) -> Self {
        self.prefix = Some(prefix.to_string());
        self
    }

    /// Set config file directory.
    #[cfg(cfg_rs_std)]
    pub fn set_dir<V: Into<PathBuf>>(self, path: V) -> Self {
        self.set("app.dir", path.into().display().to_string())
    }

    /// Set config file name.
    pub fn set_name<V: Into<String>>(self, name: V) -> Self {
        self.set("app.name", name.into())
    }

    /// Set config file profile.
    pub fn set_profile<V: Into<String>>(self, profile: V) -> Self {
        self.set("app.profile", profile.into())
    }

    /// Set config into configuration by programming, or from command line arguments.
    pub fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, key: K, value: V) -> Self {
        self.memory = self.memory.set(key, value);
        self
    }

    /// Register the process command-line arguments as a source.
    ///
    /// Arguments are registered after [`set`](PredefinedConfigurationBuilder::set)
    /// values and before environment variables and files, so explicit
    /// programmatic values still win while command-line arguments override the
    /// environment.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .args()
    ///     .init()
    ///     .unwrap();
    /// ```
    pub fn args(mut self) -> Self {
        self.args = Some(source::args::ArgsSource::from_process());
        self
    }

    /// Register an explicit argument list with the default parser.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .args_from(["--app.name=demo"])
    ///     .init()
    ///     .unwrap();
    /// assert_eq!(config.get::<String>("app.name").unwrap(), "demo");
    /// ```
    pub fn args_from<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.args = Some(source::args::ArgsSource::from_args(args));
        self
    }

    /// Register an explicit argument list with a custom parser.
    ///
    /// See [`ArgsParser`](crate::ArgsParser) for the customization contract.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .args_with(CliArgsParser, ["--app.name=demo"])
    ///     .init()
    ///     .unwrap();
    /// assert_eq!(config.get::<String>("app.name").unwrap(), "demo");
    /// ```
    pub fn args_with<P, I, S>(mut self, parser: P, args: I) -> Self
    where
        P: source::args::ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.args = Some(source::args::ArgsSource::from_args_with(args, parser));
        self
    }

    /// Set source from cargo build env. Macro [init_cargo_env](macro.init_cargo_env.html) will collect
    /// all `CARGO_PKG_*` env variables, and `CARGO_BIN_NAME` into configuration.
    ///
    /// ### Usage
    /// ```rust, no_run
    /// use cfg_rs::*;
    /// // Generate fn init_cargo_env().
    /// init_cargo_env!();
    /// let c = Configuration::with_predefined_builder()
    ///   .set_cargo_env(init_cargo_env())
    ///   .init()
    ///   .unwrap();
    /// ```
    pub fn set_cargo_env(mut self, cargo: Cargo) -> Self {
        self.cargo = Some(cargo);
        self
    }

    /// Set init func, which will be run after env source loaded.
    pub fn set_init<F: FnOnce(&Configuration) -> Result<(), ConfigError> + 'static>(
        mut self,
        f: F,
    ) -> Self {
        self.init = Some(Box::new(f));
        self
    }

    /// Initialize configuration by multiple predefined sources.
    ///
    /// ## Predefined Sources.
    ///
    /// 0. Cargo Package Env Variables (Must be explicitly set by [set_cargo_env](struct.PredefinedConfigurationBuilder.html#method.set_cargo_env)).
    /// 1. Customized by Programming.[^f_default]
    /// 2. Command-line Arguments, when enabled by [args](PredefinedConfigurationBuilder::args), [args_from](PredefinedConfigurationBuilder::args_from) or [args_with](PredefinedConfigurationBuilder::args_with).
    /// 3. Random Value (Auto enabled with feature `rand`).
    /// 4. Environment Variable with Prefix `CFG`, referto [set_prefix_env](struct.PredefinedConfigurationBuilder.html#method.set_prefix_env) for details.[^f_default]
    /// 5. Profiled File Source with Path, `${app.dir}/${app.name}-${app.profile}.EXT`. EXT: toml, json, yaml.[^f_file]
    /// 6. File Source with Path, `${app.dir}/${app.name}.EXT`. EXT: toml, json, yaml.[^f_file]
    /// 7. Customized Source Can be Registered by [Configuration::builder](struct.Configuration.html#method.builder).
    ///
    /// [^f_default]: Always be enabled.
    ///
    /// [^f_file]: See [Supported File Formats](index.html#supported-file-format) for details.
    ///
    /// ## Crate Feature
    ///
    /// * Feature `rand` to enable random value source.
    /// * Feature `toml` to enable toml supports.
    /// * Feature `yaml` to enable yaml supports.
    /// * Feature `json` to enable json supports.
    pub fn init(self) -> Result<Configuration, ConfigError> {
        let separator_equivalence = self.separator_equivalence;
        let mut config = Configuration::new().separator_equivalence(separator_equivalence);

        // Layer 0, cargo dev envs.
        if let Some(cargo) = self.cargo {
            config = config.add_source(cargo)?;
        }

        // Layer 1, programming.
        config = config.add_hash_source(self.memory, true)?;

        // Layer 2, command-line arguments.
        if let Some(args) = self.args {
            config = config.add_source(args)?;
        }

        let option: SourceOption = config.get_predefined()?;
        config.record_internal_source_keys();

        // Layer 3, random
        #[cfg(feature = "rand")]
        if option.random.enabled {
            config = config.add_source(source::random::Random)?;
        }

        // Layer 4, environment.
        let prefix = if let Some(prefix) = self.prefix {
            prefix
        } else {
            let from_config = config.get::<Option<String>>("env.prefix").ok().flatten();
            config.internal_keys.push("env.prefix".to_owned());
            from_config
                .or_else(|| var("CFG_ENV_PREFIX").ok())
                .unwrap_or_else(|| "CFG".to_owned())
        };
        config = config.add_source(PrefixEnvironment::new(&prefix))?;

        if let Some(init) = self.init {
            (init)(&config)?;
            cfg_log!(log::Level::Info, "Early initialization completed.");
        }

        // Layer 5, profile file.
        let app = config.get_predefined::<AppConfig>()?;
        config.internal_keys.push("app.dir".to_owned());
        config.internal_keys.push("app.name".to_owned());
        config.internal_keys.push("app.profile".to_owned());
        let mut path = PathBuf::new();
        if let Some(d) = app.dir {
            path.push(d);
        };
        if let Some(profile) = &app.profile {
            let mut path = path.clone();
            path.push(format!("{}-{}", app.name, profile));
            config = register_files(config, &option, path, false)?;
        }

        // Layer 6, file.
        path.push(app.name);
        config = register_files(config, &option, path, false)?;

        cfg_log!(
            log::Level::Info,
            "Predefined configuration initialization completed."
        );
        Ok(config.apply_strict(self.strict))
    }
}

#[cfg(cfg_rs_std)]
#[derive(Debug, FromConfig)]
#[config(prefix = "app", crate = "crate")]
pub(crate) struct AppConfig {
    #[config(default = "app")]
    name: String,
    dir: Option<String>,
    profile: Option<String>,
}

/// Manually register key value to [`Configuration`].
#[deprecated(
    since = "1.1.0",
    note = "use `Configuration::builder().values(...)` or `.set(...)` instead"
)]
#[allow(missing_debug_implementations)]
pub struct ManualSource(Configuration, HashSource);

#[allow(deprecated)]
impl ManualSource {
    pub(crate) fn new(config: Configuration, source: HashSource) -> Self {
        Self(config, source)
    }

    /// Set config into configuration by programming, or from command line arguments.
    pub fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, key: K, value: V) -> Self {
        self.0.source = self.0.source.set(key, value);
        self
    }

    /// Finish customized kv.
    pub fn finish(self) -> Result<Configuration, ConfigError> {
        self.0.add_source(self.1)
    }
}

impl Configuration {
    /// Create a fluent builder for this configuration.
    ///
    /// Sources are registered in call order (earlier sources win) and errors
    /// are reported once by [`ConfigurationBuilder::build`], so callers do not
    /// need to reassign a `mut` binding after every step.
    ///
    /// # Example
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct AppCfg {
    ///     port: u16,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("port", "8080")
    ///     .build()
    ///     .unwrap();
    /// let app: AppCfg = config.get("").unwrap();
    /// assert_eq!(app.port, 8080);
    /// ```
    pub fn builder() -> ConfigurationBuilder {
        ConfigurationBuilder::new()
    }

    /// Register key value manually.
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().values(...)` or `.set(...)` instead"
    )]
    #[allow(deprecated)]
    pub fn register_kv<N: Into<String>>(self, name: N) -> ManualSource {
        ManualSource::new(self, HashSource::new(name.into()))
    }
}

#[cfg(cfg_rs_std)]
impl Configuration {
    /// Create predefined sources builder, see [init](struct.PredefinedConfigurationBuilder.html#method.init) for details.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn with_predefined_builder() -> PredefinedConfigurationBuilder {
        PredefinedConfigurationBuilder::new()
    }

    /// Create predefined configuration, see [init](struct.PredefinedConfigurationBuilder.html#method.init) for details.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn with_predefined() -> Result<Self, ConfigError> {
        Self::with_predefined_builder().init()
    }
}

#[cfg(test)]
mod tests;
