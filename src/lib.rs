#![doc = include_str!("../README.md")]
#![doc(issue_tracker_base_url = "https://github.com/leptonyu/cfg-rs/issues/")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(coverage_nightly, feature(coverage_attribute))]
#![allow(unused_attributes)]
#![cfg_attr(all(cfg_rs_no_std, not(test)), no_std)]
#![warn(
    anonymous_parameters,
    missing_copy_implementations,
    missing_debug_implementations,
    missing_docs,
    nonstandard_style,
    rust_2018_idioms,
    single_use_lifetimes,
    trivial_casts,
    trivial_numeric_casts,
    unreachable_pub,
    unused_extern_crates,
    unused_qualifications,
    variant_size_differences
)]

extern crate alloc;

#[cfg(all(
    cfg_rs_no_std,
    any(
        feature = "yaml",
        feature = "ini",
        feature = "rand",
        feature = "coarsetime",
        feature = "regex"
    )
))]
compile_error!(
    "`yaml`, `ini`, `rand`, `coarsetime` and `regex` cannot be combined with `no_std` (they \
     require `std`); remove `no_std` or those features (note: `--all-features` is not \
     supported, use `--features full`)"
);

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test;
#[cfg(test)]
#[macro_use(quickcheck)]
extern crate quickcheck_macros;

#[doc(hidden)]
pub mod __private;
mod configuration;
mod err;
mod key;
pub(crate) mod sys;

mod prelude;
pub mod unwrap;
pub mod validate;
mod value_ref;

/// Automatic derive [`FromConfig`] instance.
///
/// We use annotation attributes to customize the derived instances' behavior.
/// All attributes in `cfg-rs` have format `#[config(key = value, key2 = value2)]`.
///
/// # Struct Annotation Attribute
///
/// * `#[config(prefix = "cfg.app")]`
///
/// This attr will lead to implement trait [`FromConfigWithPrefix`].
///
/// ```ignore,rust
/// #[derive(FromConfig)]
/// #[config(prefix = "cfg.test")]
/// struct Test {
///   //fields...   
/// }
/// ```
///
/// # Crate Annotation Attribute
///
/// * `#[config(crate = "cfg")]`
///
/// This attr will specify the crate name of `cfg-rs` in generated code. It is useful when you rename the crate in `Cargo.toml`.
///
/// ```ignore,rust
/// // In Cargo.toml
/// // [dependencies]
/// // cfg = { path = "../cfg-rs" }
///
/// #[derive(FromConfig)]
/// #[config(crate = "cfg")]
/// struct Test {
///   //fields...   
/// }
/// ```
///
/// # Field Annotation Attribute
///
/// * `#[config(name = "val")]`
///
/// This attr will replace the default config partial key, which is name of field.
///
/// ```ignore,rust
/// #[derive(FromConfig)]
/// struct Test {
///   val: u8,
///   #[config(name = "val")]
///   other: u8, // This field `other` will use the same partial key as `val`.
/// }
/// ```
///
/// * `#[config(default = true)]`
///
/// This attr provides default value for underlying field.
///
/// ```ignore,rust
/// #[derive(FromConfig)]
/// struct Test {
///   enabled: bool, // User must provide value for this field.
///   #[config(default = true)]
///   enabled_with_default: bool, // This field has default value `true`.
/// }
/// ```
///
/// * `#[config(as_type = "Wrapper")]`
///
/// This attr parses the field as `Wrapper` and automatically unwraps it with
/// [`ConfigUnwrap`], so the field type is the plain inner value. The wrapper
/// type is written as a string literal containing a Rust type, which keeps
/// generic wrappers (`Option<Wrapper>`, `Vec<Wrapper>`) unambiguous.
///
/// ```ignore,rust
/// impl ConfigUnwrap for Port {
///     type Inner = u16;
///     fn into_inner(self) -> u16 {
///         self.0
///     }
/// }
///
/// #[derive(FromConfig)]
/// struct Test {
///   #[config(as_type = "Port")]
///   port: u16, // Parsed as `Port`, stored as `u16`.
/// }
/// ```
///
/// `#[validate(...)]` rules run on the unwrapped value, and `default = ...` is
/// parsed by the wrapper.
///
/// For newtypes, `#[derive(ConfigUnwrap)]` generates the unwrapping
/// implementation. The derive also supports single-field named structs. A
/// plain single-field tuple struct can derive both macros:
///
/// ```ignore,rust
/// #[derive(FromConfig, ConfigUnwrap)]
/// struct Port(u16);
///
/// #[derive(FromConfig)]
/// struct App {
///   #[config(as_type = "Port")]
///   port: u16,
/// }
/// ```
///
/// * `#[config(retired = "old.key", level = "warn", message = "...")]`
///
/// Declares that a key, or a list of keys, was removed. The field must have type
/// `()`; it is skipped during parsing and initialized to `()`.
///
/// When a retired key is present, the load reports `message`, which defaults to
/// `"removed key"`, at the severity given by `level`:
///
/// * `"error"` (the default, `"deny"` is accepted as an alias) fails the load.
/// * `"warn"` records a warning without failing the load.
/// * `"allow"` only marks the key as read.
///
/// Retired keys are marked as read, so they are not reported again as unknown
/// keys. A retired field cannot also use `default`, `as_type`, `validate`, or
/// `renamed_from`; those combinations are rejected at compile time.
///
/// ```ignore,rust
/// #[derive(FromConfig)]
/// struct App {
///     #[config(retired = "old", message = "move it to the new section")]
///     _old: (),
///     #[config(retired = ["console", "log_level"], level = "warn")]
///     _removed: (),
/// }
/// ```
///
/// * `#[config(renamed_from = "old.absolute.key")]`
///
/// Reads the old key when the new field key is absent and reports a warning. If
/// both keys are present the load fails. The old key is absolute (from the
/// configuration root), not relative to the struct prefix. `renamed_from` cannot
/// be combined with `as_type`.
///
/// ```ignore,rust
/// #[derive(FromConfig)]
/// struct App {
///     #[config(renamed_from = "paths.old_dir")]
///     dir: String,
/// }
/// ```
///
/// Retired and renamed keys report through warnings and the strict error sink, so
/// [`Configuration::get_predefined_report`] exposes them programmatically. Without
/// a strict policy, warnings are logged, error-level retired keys still fail the
/// load, and [`Configuration::get_predefined`] continues to return only the first
/// error.
///
/// * `#[config(embed)]` (alias `#[config(flatten)]`)
///
/// Parses the field type at the parent's key instead of under a child key, so
/// the embedded type's fields sit at the same level as the parent's fields.
/// This is the cfg-rs equivalent of `#[serde(flatten)]`.
///
/// ```ignore,rust
/// #[derive(FromConfig)]
/// struct App {
///     #[config(embed)]
///     tls: Tls, // `Tls`'s fields are read next to `port`, not under `tls`
///     port: u16,
/// }
/// ```
///
/// The field type must be a struct with named fields. The embed field itself
/// cannot use `default`, `name`, `as_type`, `renamed_from`, `retired`,
/// `validate`, or `Option<...>`; each embedded field keeps its own fallback,
/// key name, and rules. Duplicate keys between the parent and an embedded type,
/// or between two embedded types, fail the load before any value is read; the
/// error names the key and both types.
///
/// # Validation Attribute
///
/// `#[validate(...)]` enforces constraints on parsed values. The following
/// rules are supported:
///
/// * `range(min = ..., max = ...)` for comparable values.
/// * `length(min = ..., max = ...)` for character/element counts.
/// * `bytes(min = ..., max = ...)` for encoded (UTF-8) byte lengths.
/// * `not_empty`.
/// * `one_of = ["a", "b"]` (or a single string) for allowed values; the message
///   names the rejected value.
/// * `show_value` in the same `#[validate(...)]` list as a rule adds the actual
///   value with `{:?}` to that rule's message. The field type must implement
///   `Debug`, and at most one `show_value` may follow each rule:
///   `#[validate(range(min = 1, max = 10), show_value)]`.
/// * `size(min = "...", max = "...")` for [`ByteSize`] bounds such as `"1KiB"`.
/// * `regex = "..."` under the opt-in `regex` feature (also enabled by
///   `full`), checked at compile time when the pattern is a literal. Without
///   the feature a `regex` rule is rejected at compile time.
/// * `custom = path`, a `fn(&T) -> Result<(), String>` validator.
///
/// A `message = "..."` after a rule replaces the generated error text.
///
/// Struct-level `#[validate(custom = path)]` runs `fn(&Self) -> Result<(), String>`
/// after every field has been parsed, which supports cross-field checks.
/// `#[validate(custom_issues = path)]` runs `fn(&Self, &mut IssueSink<'_>)`
/// instead and can report several errors and warnings with paths. It is only
/// valid at the struct level.
///
/// See the [`validate`] module for the helper functions.
///
/// # Strict loading
///
/// The derive records every key it reads. When a load uses a [`Strict`] policy,
/// that read set lets report entry points reject unknown keys, distinguish an
/// absent optional section from an invalid one, and check container shapes. The
/// report entry points collect every field, rule, and element failure in one
/// pass instead of stopping at the first one.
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
/// assert!(report.is_ok(), "{report:?}");
/// ```
///
/// See [`Strict`], [`Configuration::get_report`], and the README section on
/// strict loading for the full policy.
pub use cfg_derive::{ConfigUnwrap, FromConfig};
#[cfg(cfg_rs_std)]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use configuration::PredefinedConfigurationBuilder;
pub use configuration::source;
#[cfg(cfg_rs_std)]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use configuration::source::args::{ArgsParser, ArgsSource, CliArgsParser};
#[allow(unused_imports)]
#[cfg(feature = "log")]
pub use configuration::value::log as _;
// Deprecated: the `coarsetime` feature is kept for 1.x and removed in 2.0.
#[allow(unused_imports)]
#[cfg(feature = "coarsetime")]
pub use configuration::value::time as _;
pub use configuration::value::{ByteSize, ConfigFromStr, ConfigValue, FromStringValue, FromValue};

/// Deprecated alias for [`ConfigFromStr`].
#[deprecated(since = "1.2.0", note = "renamed to `ConfigFromStr`")]
pub type FromStrHolder<V> = ConfigFromStr<V>;

pub use configuration::patch::ConfigPatch;
pub use configuration::strict::{
    ConfigIssue, ConfigReport, IssueSink, Origin, Severity, SourceKind, Strict, UnknownKey,
};
pub use configuration::{
    ConfigContext, Configuration, ConfigurationBuilder, FromConfig, FromConfigWithPrefix,
};
pub(crate) use err::ConfigLock;
pub use err::{ConfigError, ConfigPath};
pub use key::ConfigKey;
pub use prelude::*;
pub use unwrap::ConfigUnwrap;
pub use value_ref::RefValue;

#[doc(hidden)]
pub use configuration::source::cargo::Cargo;
#[doc(hidden)]
pub use configuration::{FieldParse, inline_source_config, inline_source_dispatch};

#[cfg(cfg_rs_std)]
pub(crate) use sys::Mutex;

pub(crate) mod macros {
    macro_rules! cfg_log {
    ($b:expr => $lvl:expr,$($arg:tt)+) => {
        #[cfg(feature = "log")]
        {
            if  $b {
                log::log!($lvl, $($arg)+);
            }
        }
    };
    ($lvl:expr,$($arg:tt)+) => {
        #[cfg(feature = "log")]
        {
            log::log!($lvl, $($arg)+);
        }
    };
    }

    macro_rules! impl_default {
        ($x:ident) => {
            impl ::core::default::Default for $x {
                fn default() -> Self {
                    Self::new()
                }
            }
        };
    }

    #[cfg(cfg_rs_std)]
    #[macro_export]
    #[doc(hidden)]
    macro_rules! impl_cache {
        ($x:ident) => {
            thread_local! {
                static BUF: RefCell<$x> = RefCell::new($x::new());
            }
            impl $x {
                #[inline]
                #[allow(dead_code)]
                pub(crate) fn with_key<T, F: FnMut(&mut Self) -> Result<T, ConfigError>>(
                    f: F,
                ) -> Result<T, ConfigError> {
                    BUF.with(move |buf| Self::with_key_buf(buf, f))
                }

                #[allow(dead_code)]
                fn with_key_buf<T, F: FnMut(&mut Self) -> Result<T, ConfigError>>(
                    buf: &RefCell<$x>,
                    mut f: F,
                ) -> Result<T, ConfigError> {
                    let borrow = buf.try_borrow_mut();
                    let mut a;
                    let mut b;
                    let buf = match borrow {
                        Ok(buf) => {
                            a = buf;
                            &mut *a
                        }
                        _ => {
                            b = $x::new();
                            &mut b
                        }
                    };
                    (f)(buf)
                }
            }
        };
    }

    // Without `thread_local!` there is no place to keep a scratch buffer, and a
    // global one would need a lock (a `no_std` build has no thread-local
    // storage). Allocate per call instead: `Configuration::get` is a startup
    // operation, and nested placeholder expansion stays reentrant because every
    // level owns its buffer.
    #[cfg(cfg_rs_no_std)]
    #[macro_export]
    #[doc(hidden)]
    macro_rules! impl_cache {
        ($x:ident) => {
            impl $x {
                #[inline]
                #[allow(dead_code)]
                pub(crate) fn with_key<T, F: FnMut(&mut Self) -> Result<T, ConfigError>>(
                    mut f: F,
                ) -> Result<T, ConfigError> {
                    let mut buf = $x::new();
                    (f)(&mut buf)
                }
            }
        };
    }

    pub(crate) use cfg_log;
    pub(crate) use impl_default;
}
