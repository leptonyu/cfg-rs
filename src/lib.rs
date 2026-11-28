#![doc = include_str!("../README.md")]
#![doc(issue_tracker_base_url = "https://github.com/leptonyu/cfg-rs/issues/")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(coverage_nightly, feature(coverage_attribute))]
#![allow(unused_attributes)]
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

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test;
#[cfg(test)]
#[macro_use(quickcheck)]
extern crate quickcheck_macros;

mod configuration;
mod err;
mod key;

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
/// # Validation Attribute
///
/// `#[validate(...)]` enforces constraints on parsed values. The following
/// rules are supported:
///
/// * `range(min = ..., max = ...)` for comparable values.
/// * `length(min = ..., max = ...)` for character/element counts.
/// * `bytes(min = ..., max = ...)` for encoded (UTF-8) byte lengths.
/// * `not_empty`.
/// * `one_of = ["a", "b"]` (or a single string) for allowed values.
/// * `size(min = "...", max = "...")` for [`ByteSize`] bounds such as `"1KiB"`.
/// * `regex = "..."` under the opt-in `regex` feature (also enabled by
///   `full`), checked at compile time when the pattern is a literal. Without
///   the feature a `regex` rule is rejected at compile time.
/// * `custom = path`, a `fn(&T) -> Result<(), String>` validator.
///
/// A `message = "..."` after a rule replaces the generated error text.
/// Struct-level `#[validate(custom = path)]` runs `fn(&Self) -> Result<(), String>`
/// after every field has been parsed, which supports cross-field checks.
///
/// See the [`validate`] module for the helper functions.
pub use cfg_derive::{ConfigUnwrap, FromConfig};
pub use configuration::source;
pub use configuration::source::args::{ArgsParser, ArgsSource, CliArgsParser};
#[allow(unused_imports)]
#[cfg(feature = "log")]
pub use configuration::value::log as _;
#[allow(unused_imports)]
#[cfg(feature = "coarsetime")]
pub use configuration::value::time as _;
pub use configuration::value::{ByteSize, ConfigValue, FromStrHolder, FromStringValue, FromValue};
pub use configuration::{
    ConfigContext, Configuration, ConfigurationBuilder, FromConfig, FromConfigWithPrefix,
    PredefinedConfigurationBuilder,
};
pub use err::ConfigError;
pub(crate) use err::ConfigLock;
pub use key::ConfigKey;
pub use prelude::*;
pub use unwrap::ConfigUnwrap;
pub use value_ref::RefValue;

#[doc(hidden)]
pub use configuration::source::cargo::Cargo;
#[doc(hidden)]
pub use configuration::source::file::inline_source_config;

use std::sync::*;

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

    pub(crate) use cfg_log;
    pub(crate) use impl_default;
}
