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
//! `Result<T, ConfigError>`, `HashMap`/`BTreeMap`, [`ConfigFromStr`] and
//! [`ByteSize`]. [`RefValue`](crate::RefValue) is intentionally not supported: it is a shared
//! refreshable handle, so unwrapping it would silently break refresh
//! semantics.
use crate::{ByteSize, ConfigError, ConfigFromStr, FromConfig};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::str::FromStr;

#[cfg(cfg_rs_std)]
use std::collections::HashMap;
#[cfg(cfg_rs_std)]
use std::hash::BuildHasher;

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

#[cfg(cfg_rs_std)]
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

impl<V, E> ConfigUnwrap for ConfigFromStr<V>
where
    V: FromStr<Err = E> + 'static,
    E: core::error::Error + 'static,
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

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    #[cfg(cfg_rs_std)]
    use std::collections::HashMap;
    use std::net::SocketAddr;

    fn size(bytes: u64) -> ByteSize {
        ByteSize::parse(&format!("{}b", bytes)).unwrap()
    }

    #[test]
    fn option_unwraps_present_and_absent_values() {
        let value: Option<u64> = Some(size(3)).into_inner();
        assert_eq!(value, Some(3));

        let value: Option<u64> = Option::<ByteSize>::None.into_inner();
        assert_eq!(value, None);
    }

    #[test]
    fn vec_unwraps_every_element() {
        let value: Vec<u64> = vec![size(1), size(2)].into_inner();
        assert_eq!(value, vec![1, 2]);

        let value: Vec<u64> = Vec::<ByteSize>::new().into_inner();
        assert!(value.is_empty());
    }

    #[test]
    fn result_unwraps_ok_and_keeps_errors() {
        let value: Result<u64, ConfigError> = Ok(size(4)).into_inner();
        assert_eq!(value.unwrap(), 4);

        let value: Result<u64, ConfigError> =
            Err::<ByteSize, _>(ConfigError::LockPoisoned).into_inner();
        assert!(matches!(value, Err(ConfigError::LockPoisoned)));
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn hash_map_unwraps_values_and_keeps_keys() {
        let mut map = HashMap::new();
        map.insert("a".to_string(), size(10));
        map.insert("b".to_string(), size(20));

        let value: HashMap<String, u64> = map.into_inner();
        assert_eq!(value.get("a"), Some(&10));
        assert_eq!(value.get("b"), Some(&20));
    }

    #[test]
    fn btree_map_unwraps_values_in_order() {
        let mut map = BTreeMap::new();
        map.insert("b".to_string(), size(2));
        map.insert("a".to_string(), size(1));

        let value: BTreeMap<String, u64> = map.into_inner();
        let keys: Vec<&String> = value.keys().collect();
        assert_eq!(keys, vec!["a", "b"]);
        assert_eq!(value.get("a"), Some(&1));
    }

    #[test]
    fn config_from_str_unwraps_parsed_value() {
        let addr: SocketAddr = "127.0.0.1:80".parse().unwrap();
        let value: SocketAddr = ConfigFromStr(addr).into_inner();
        assert_eq!(value, addr);
    }

    #[test]
    fn byte_size_unwraps_to_bytes() {
        let value: u64 = size(2048).into_inner();
        assert_eq!(value, 2048);
    }
}
