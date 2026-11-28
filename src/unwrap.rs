//! Automatic unwrapping of configuration wrapper types.
//!
//! A configuration field sometimes needs a dedicated type to parse, validate or
//! redact the raw value, while the rest of the application only cares about the
//! plain inner value. [`ConfigUnwrap`] describes that wrapper, and the
//! `#[config(as_type = "...")]` field attribute uses it to store the plain value
//! in the field:
//!
//! ```rust
//! use cfg_rs::*;
//!
//! struct Port(u16);
//!
//! impl FromConfig for Port {
//!     fn from_config(
//!         context: &mut ConfigContext<'_>,
//!         value: Option<ConfigValue<'_>>,
//!     ) -> Result<Self, ConfigError> {
//!         let port = <u16 as FromConfig>::from_config(context, value)?;
//!         if port == 0 {
//!             return Err(ConfigError::ConfigParseError(
//!                 context.current_key(),
//!                 "port must be greater than zero".to_string(),
//!             ));
//!         }
//!         Ok(Port(port))
//!     }
//! }
//!
//! impl ConfigUnwrap for Port {
//!     type Inner = u16;
//!
//!     fn into_inner(self) -> u16 {
//!         self.0
//!     }
//! }
//!
//! #[derive(Debug, FromConfig)]
//! struct App {
//!     #[config(as_type = "Port")]
//!     port: u16,
//! }
//!
//! let app: App = from_static_map!(App, { "port" => "8080" });
//! assert_eq!(app.port, 8080);
//! ```
//!
//! The crate provides implementations for `Option<T>`, `Vec<T>`,
//! `Result<T, ConfigError>`, `HashMap`/`BTreeMap`, [`FromStrHolder`] and
//! [`ByteSize`]. [`RefValue`](crate::RefValue) is intentionally not supported: it is a shared
//! refreshable handle, so unwrapping it would silently break refresh
//! semantics.
use crate::{ByteSize, ConfigError, FromConfig, FromStrHolder};
use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;
use std::str::FromStr;

/// Converts a configuration wrapper type into the plain value stored in a field.
///
/// Implement this for newtypes that add parsing, validation or redaction on top
/// of an inner value, then annotate the field with
/// `#[config(as_type = "Wrapper")]`. The derive macro parses the wrapper through
/// its [`FromConfig`] implementation and calls [`ConfigUnwrap::into_inner`], so
/// the field itself has the [`Inner`](ConfigUnwrap::Inner) type.
///
/// The unwrap is infallible by design: every check belongs in
/// [`FromConfig::from_config`], where the failing configuration key is
/// available.
///
/// `#[derive(ConfigUnwrap)]` implements this trait for a struct with exactly
/// one field. Single-field tuple structs can also derive [`FromConfig`], which
/// removes the manual unwrapping implementation entirely:
///
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig, ConfigUnwrap)]
/// struct Port(u16);
///
/// #[derive(Debug, FromConfig)]
/// struct App {
///     #[config(as_type = "Port")]
///     port: u16,
/// }
///
/// let app: App = from_static_map!(App, { "port" => "8080" });
/// assert_eq!(app.port, 8080);
/// ```
pub trait ConfigUnwrap: FromConfig {
    /// The plain value stored in the annotated field.
    ///
    /// The derive macro enforces that this type equals the field type at
    /// compile time.
    type Inner;

    /// Extracts the inner value.
    fn into_inner(self) -> Self::Inner;
}

impl<T: ConfigUnwrap> ConfigUnwrap for Option<T> {
    type Inner = Option<T::Inner>;

    fn into_inner(self) -> Self::Inner {
        self.map(T::into_inner)
    }
}

impl<T: ConfigUnwrap> ConfigUnwrap for Vec<T> {
    type Inner = Vec<T::Inner>;

    fn into_inner(self) -> Self::Inner {
        self.into_iter().map(T::into_inner).collect()
    }
}

impl<T: ConfigUnwrap> ConfigUnwrap for Result<T, ConfigError> {
    type Inner = Result<T::Inner, ConfigError>;

    fn into_inner(self) -> Self::Inner {
        self.map(T::into_inner)
    }
}

impl<T, S> ConfigUnwrap for HashMap<String, T, S>
where
    T: ConfigUnwrap,
    S: BuildHasher + Default,
{
    type Inner = HashMap<String, T::Inner, S>;

    fn into_inner(self) -> Self::Inner {
        self.into_iter()
            .map(|(key, value)| (key, T::into_inner(value)))
            .collect()
    }
}

impl<T> ConfigUnwrap for BTreeMap<String, T>
where
    T: ConfigUnwrap,
{
    type Inner = BTreeMap<String, T::Inner>;

    fn into_inner(self) -> Self::Inner {
        self.into_iter()
            .map(|(key, value)| (key, T::into_inner(value)))
            .collect()
    }
}

impl<V, E> ConfigUnwrap for FromStrHolder<V>
where
    V: FromStr<Err = E> + 'static,
    E: std::error::Error + 'static,
{
    type Inner = V;

    fn into_inner(self) -> V {
        self.0
    }
}

impl ConfigUnwrap for ByteSize {
    type Inner = u64;

    fn into_inner(self) -> u64 {
        self.as_bytes()
    }
}
