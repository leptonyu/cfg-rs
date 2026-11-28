//! Validation helpers used by the `#[validate(...)]` field attributes.
//!
//! These functions are called by the `FromConfig` derive to enforce ranges,
//! lengths, byte sizes, regex matches (with the `regex` feature), or custom
//! checks after parsing values.
//!
//! The derive rules map to the helpers as follows:
//!
//! | Rule | Helper |
//! | --- | --- |
//! | `range(min = ..., max = ...)` | [`validate_range`] |
//! | `length(min = ..., max = ...)` | [`validate_length`] |
//! | `bytes(min = ..., max = ...)` | [`validate_bytes`] |
//! | `not_empty` | [`validate_not_empty`] |
//! | `one_of = ["a", "b"]` | [`validate_one_of`] |
//! | `size(min = "...", max = "...")` | [`validate_size`] |
//! | `regex = "..."` (feature `regex`) | `validate_regex` |
//! | `custom = path` | [`validate_custom`] |
//!
//! Rules run after parsing, so values coming from `default = ...` are checked
//! as well. For `Option<T>` they run only when a value is present.
//!
//! The `regex` rule is compiled only when the `regex` feature is enabled. The
//! convenience `full` feature enables it; to keep regex validation off, enable
//! the format features you need instead of `full`.
//!
//! ```rust
//! use cfg_rs::*;
//!
//! #[derive(Debug, FromConfig)]
//! struct App {
//!     #[validate(bytes(min = 1, max = 64))]
//!     host: String,
//!     #[validate(one_of = ["fast", "slow"])]
//!     mode: String,
//! }
//!
//! let app: App = from_static_map!(App, {
//!     "host" => "localhost",
//!     "mode" => "fast",
//! });
//! assert_eq!(app.mode, "fast");
//! ```
use crate::{ByteSize, ConfigError};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[cfg(cfg_rs_std)]
use std::collections::HashMap;
#[cfg(cfg_rs_std)]
use std::ffi::OsString;
#[cfg(cfg_rs_std)]
use std::path::PathBuf;

/// Validate a string with a regex pattern.
#[cfg(feature = "regex")]
pub fn validate_regex<F: Fn() -> String>(
    field: F,
    pattern: &regex::Regex,
    value: &str,
) -> Result<(), ConfigError> {
    if pattern.is_match(value) {
        Ok(())
    } else {
        Err(ConfigError::ConfigParseError(
            field(),
            format!("regex mismatch: {}", pattern.as_str()),
        ))
    }
}

/// Validate range for comparable values.
pub fn validate_range<T: PartialOrd, F: Fn() -> String>(
    field: F,
    value: &T,
    min: Option<&T>,
    max: Option<&T>,
) -> Result<(), ConfigError> {
    if let Some(min) = min {
        match value.partial_cmp(min) {
            Some(core::cmp::Ordering::Less) => {
                return Err(ConfigError::ConfigParseError(
                    field(),
                    "value must be >= min".to_string(),
                ));
            }
            Some(_) => {}
            None => {
                return Err(ConfigError::ConfigParseError(
                    field(),
                    "value is not comparable to min".to_string(),
                ));
            }
        }
    }
    if let Some(max) = max {
        match value.partial_cmp(max) {
            Some(core::cmp::Ordering::Greater) => {
                return Err(ConfigError::ConfigParseError(
                    field(),
                    "value must be <= max".to_string(),
                ));
            }
            None => {
                return Err(ConfigError::ConfigParseError(
                    field(),
                    "value is not comparable to max".to_string(),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Trait for types that have a length.
///
/// Note: `OsString` and `PathBuf` are converted to lossy UTF-8 and measured
/// by character count, which may differ from byte length or platform-native
/// encodings.
pub trait ValidateLength {
    /// Returns the length of the value.
    fn validate_len(&self) -> usize;
}

impl ValidateLength for String {
    fn validate_len(&self) -> usize {
        self.chars().count()
    }
}

impl<T> ValidateLength for Vec<T> {
    fn validate_len(&self) -> usize {
        self.len()
    }
}

#[cfg(cfg_rs_std)]
impl<K, V> ValidateLength for HashMap<K, V> {
    fn validate_len(&self) -> usize {
        self.len()
    }
}

impl<K, V> ValidateLength for BTreeMap<K, V> {
    fn validate_len(&self) -> usize {
        self.len()
    }
}

#[cfg(cfg_rs_std)]
impl ValidateLength for OsString {
    fn validate_len(&self) -> usize {
        self.to_string_lossy().chars().count()
    }
}

#[cfg(cfg_rs_std)]
impl ValidateLength for PathBuf {
    fn validate_len(&self) -> usize {
        self.as_os_str().to_string_lossy().chars().count()
    }
}

/// Validate length for types implementing ValidateLength.
pub fn validate_length<T: ValidateLength, F: Fn() -> String>(
    field: F,
    value: &T,
    min: Option<usize>,
    max: Option<usize>,
) -> Result<(), ConfigError> {
    let len = value.validate_len();
    if let Some(min) = min {
        if len < min {
            return Err(ConfigError::ConfigParseError(
                field(),
                format!("length must be >= {min}"),
            ));
        }
    }
    if let Some(max) = max {
        if len > max {
            return Err(ConfigError::ConfigParseError(
                field(),
                format!("length must be <= {max}"),
            ));
        }
    }
    Ok(())
}

/// Validate that a value implementing ValidateLength is not empty.
pub fn validate_not_empty<T: ValidateLength, F: Fn() -> String>(
    field: F,
    value: &T,
) -> Result<(), ConfigError> {
    if value.validate_len() == 0 {
        return Err(ConfigError::ConfigParseError(
            field(),
            "value must not be empty".to_string(),
        ));
    }
    Ok(())
}

/// Trait for values whose byte length can be validated.
///
/// Unlike [`ValidateLength`], which counts characters for strings, this trait
/// reports the encoded size, so multi-byte UTF-8 characters count as several
/// bytes.
pub trait ValidateBytes {
    /// Returns the length in bytes.
    fn validate_byte_len(&self) -> usize;
}

impl ValidateBytes for String {
    fn validate_byte_len(&self) -> usize {
        self.len()
    }
}

#[cfg(cfg_rs_std)]
impl ValidateBytes for OsString {
    fn validate_byte_len(&self) -> usize {
        self.as_encoded_bytes().len()
    }
}

#[cfg(cfg_rs_std)]
impl ValidateBytes for PathBuf {
    fn validate_byte_len(&self) -> usize {
        self.as_os_str().as_encoded_bytes().len()
    }
}

/// Validate byte length for types implementing [`ValidateBytes`].
pub fn validate_bytes<T: ValidateBytes, F: Fn() -> String>(
    field: F,
    value: &T,
    min: Option<usize>,
    max: Option<usize>,
) -> Result<(), ConfigError> {
    let len = value.validate_byte_len();
    if let Some(min) = min {
        if len < min {
            return Err(ConfigError::ConfigParseError(
                field(),
                format!("byte length must be >= {min}"),
            ));
        }
    }
    if let Some(max) = max {
        if len > max {
            return Err(ConfigError::ConfigParseError(
                field(),
                format!("byte length must be <= {max}"),
            ));
        }
    }
    Ok(())
}

/// Validate that a value is one of the allowed strings.
pub fn validate_one_of<F: Fn() -> String>(
    field: F,
    value: &str,
    allowed: &[&str],
) -> Result<(), ConfigError> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(ConfigError::ConfigParseError(
            field(),
            format!("value must be one of {:?}, found {:?}", allowed, value),
        ))
    }
}

/// Validate a [`ByteSize`] against optional string bounds such as `"1KiB"`.
///
/// The bounds are parsed with [`ByteSize::parse`], so they accept the same
/// units as configuration values.
pub fn validate_size<F: Fn() -> String>(
    field: F,
    value: &ByteSize,
    min: Option<&str>,
    max: Option<&str>,
) -> Result<(), ConfigError> {
    let bytes = value.as_bytes();
    if let Some(min_text) = min {
        let min = ByteSize::parse(min_text).map_err(|err| {
            ConfigError::ConfigParseError(field(), format!("invalid size bound: {}", err))
        })?;
        if bytes < min.as_bytes() {
            return Err(ConfigError::ConfigParseError(
                field(),
                format!("byte size must be >= {min_text}"),
            ));
        }
    }
    if let Some(max_text) = max {
        let max = ByteSize::parse(max_text).map_err(|err| {
            ConfigError::ConfigParseError(field(), format!("invalid size bound: {}", err))
        })?;
        if bytes > max.as_bytes() {
            return Err(ConfigError::ConfigParseError(
                field(),
                format!("byte size must be <= {max_text}"),
            ));
        }
    }
    Ok(())
}

/// Validate with a custom function.
pub fn validate_custom<T, F, K>(field: K, value: &T, f: F) -> Result<(), ConfigError>
where
    F: Fn(&T) -> Result<(), String>,
    K: Fn() -> String,
{
    if let Err(err) = f(value) {
        return Err(ConfigError::ConfigParseError(field(), err));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn key(name: &'static str) -> impl Fn() -> String {
        move || name.to_string()
    }

    #[test]
    fn validate_range_numeric_and_duration() {
        assert!(validate_range(key("u8"), &5u8, Some(&1u8), Some(&10u8)).is_ok());
        assert!(validate_range(key("u8"), &0u8, Some(&1u8), None).is_err());
        assert!(validate_range(key("u16"), &5u16, Some(&1u16), Some(&10u16)).is_ok());
        assert!(validate_range(key("u32"), &5u32, Some(&1u32), Some(&10u32)).is_ok());
        assert!(validate_range(key("u64"), &5u64, Some(&1u64), Some(&10u64)).is_ok());
        assert!(validate_range(key("u128"), &5u128, Some(&1u128), Some(&10u128)).is_ok());
        assert!(validate_range(key("usize"), &5usize, Some(&1usize), Some(&10usize)).is_ok());

        assert!(validate_range(key("i8"), &-2i8, Some(&-5i8), Some(&-1i8)).is_ok());
        assert!(validate_range(key("i16"), &-2i16, Some(&-5i16), Some(&-1i16)).is_ok());
        assert!(validate_range(key("i32"), &-2i32, Some(&-5i32), Some(&-1i32)).is_ok());
        assert!(validate_range(key("i64"), &-2i64, Some(&-5i64), Some(&-1i64)).is_ok());
        assert!(validate_range(key("i128"), &-2i128, Some(&-5i128), Some(&-1i128)).is_ok());
        assert!(validate_range(key("isize"), &-2isize, Some(&-5isize), Some(&-1isize)).is_ok());

        assert!(validate_range(key("f32"), &1.5f32, Some(&0.5f32), Some(&2.0f32)).is_ok());
        assert!(validate_range(key("f64"), &1.5f64, Some(&0.5f64), Some(&2.0f64)).is_ok());

        let dur = Duration::from_secs(5);
        assert!(validate_range(key("dur"), &dur, Some(&Duration::from_secs(1)), None).is_ok());
        assert!(validate_range(key("dur"), &dur, Some(&Duration::from_secs(6)), None).is_err());
    }

    #[test]
    fn validate_range_rejects_nan() {
        let value = f64::NAN;
        let err = validate_range(key("nan"), &value, Some(&0.0f64), Some(&1.0f64))
            .expect_err("expected NaN to be rejected");
        match err {
            ConfigError::ConfigParseError(key, message) => {
                assert_eq!(key, "nan");
                assert!(message.contains("not comparable"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn validate_length_supported_types() {
        let s = "hello".to_string();
        assert!(validate_length(key("s"), &s, Some(1), Some(10)).is_ok());
        assert!(validate_length(key("s"), &s, Some(6), None).is_err());

        let v = vec![1, 2, 3];
        assert!(validate_length(key("v"), &v, Some(1), Some(3)).is_ok());
        assert!(validate_length(key("v"), &v, None, Some(2)).is_err());

        let mut hm = HashMap::new();
        hm.insert("a", 1);
        assert!(validate_length(key("hm"), &hm, Some(1), None).is_ok());

        let mut bm = BTreeMap::new();
        bm.insert("a", 1);
        bm.insert("b", 2);
        assert!(validate_length(key("bm"), &bm, Some(1), Some(2)).is_ok());

        let os = OsString::from("abc");
        assert!(validate_length(key("os"), &os, Some(1), Some(3)).is_ok());

        let pb = PathBuf::from("/tmp");
        assert!(validate_length(key("pb"), &pb, Some(1), None).is_ok());
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn validate_not_empty_supported_types() {
        let s = "hello".to_string();
        assert!(validate_not_empty(key("s"), &s).is_ok());
        let s_empty = "".to_string();
        assert!(validate_not_empty(key("s"), &s_empty).is_err());

        let v = vec![1, 2, 3];
        assert!(validate_not_empty(key("v"), &v).is_ok());
        let v_empty: Vec<u8> = Vec::new();
        assert!(validate_not_empty(key("v"), &v_empty).is_err());

        let mut hm = HashMap::new();
        hm.insert("a", 1);
        assert!(validate_not_empty(key("hm"), &hm).is_ok());
        let hm_empty: HashMap<&str, u8> = HashMap::new();
        assert!(validate_not_empty(key("hm"), &hm_empty).is_err());

        let os = OsString::from("abc");
        assert!(validate_not_empty(key("os"), &os).is_ok());
        let os_empty = OsString::from("");
        assert!(validate_not_empty(key("os"), &os_empty).is_err());

        let pb = PathBuf::from("/tmp");
        assert!(validate_not_empty(key("pb"), &pb).is_ok());
        let pb_empty = PathBuf::from("");
        assert!(validate_not_empty(key("pb"), &pb_empty).is_err());
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn validate_bytes_uses_encoded_length() {
        // Two UTF-8 bytes but a single character.
        let s = "é".to_string();
        assert_eq!(s.validate_len(), 1);
        assert_eq!(s.validate_byte_len(), 2);
        assert!(validate_bytes(key("s"), &s, Some(2), Some(2)).is_ok());
        assert!(validate_bytes(key("s"), &s, Some(1), Some(1)).is_err());
        assert!(validate_bytes(key("s"), &s, None, Some(1)).is_err());

        let os = OsString::from("é");
        assert!(validate_bytes(key("os"), &os, Some(2), None).is_ok());

        let pb = PathBuf::from("é");
        assert!(validate_bytes(key("pb"), &pb, None, Some(2)).is_ok());
    }

    #[test]
    fn validate_one_of_membership() {
        let allowed = &["fast", "balanced", "slow"];
        assert!(validate_one_of(key("mode"), "fast", allowed).is_ok());

        let err = validate_one_of(key("mode"), "other", allowed).unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, message) => {
                assert_eq!(key, "mode");
                assert!(message.contains("fast"));
                assert!(message.contains("balanced"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn validate_size_bounds() {
        let value = ByteSize::parse("2mb").unwrap();
        assert!(validate_size(key("cache"), &value, Some("1kb"), Some("3mb")).is_ok());
        assert!(validate_size(key("cache"), &value, Some("2MiB"), None).is_ok());

        assert!(validate_size(key("cache"), &value, Some("3mb"), None).is_err());
        assert!(validate_size(key("cache"), &value, None, Some("1mb")).is_err());

        let err = validate_size(key("cache"), &value, Some("1.5mb"), None).unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, message) => {
                assert_eq!(key, "cache");
                assert!(message.contains("invalid size bound"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod extra_tests {
    use super::*;

    fn key(name: &'static str) -> impl Fn() -> String {
        move || name.to_string()
    }

    #[test]
    fn validate_range_open_bounds_and_boundaries() {
        assert!(validate_range(key("v"), &5u8, None, Some(&5u8)).is_ok());
        assert!(validate_range(key("v"), &5u8, Some(&5u8), None).is_ok());
        assert!(validate_range(key("v"), &5u8, None, None).is_ok());
        assert!(validate_range(key("v"), &5u8, None, Some(&4u8)).is_err());
        assert!(validate_range(key("v"), &3u8, Some(&4u8), None).is_err());

        // `NaN` is not comparable, even when only the maximum is set.
        let err = validate_range(key("v"), &f64::NAN, None, Some(&1.0f64)).unwrap_err();
        match err {
            ConfigError::ConfigParseError(_, message) => {
                assert!(message.contains("not comparable to max"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn validate_length_boundaries_and_unicode_characters() {
        let s = "éé".to_string();
        assert_eq!(s.validate_len(), 2);
        assert!(validate_length(key("s"), &s, Some(2), Some(2)).is_ok());
        assert!(validate_length(key("s"), &s, Some(3), None).is_err());
        assert!(validate_length(key("s"), &s, None, Some(1)).is_err());
        assert!(validate_length(key("s"), &s, None, None).is_ok());
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn validate_bytes_boundaries_and_unicode_encoded_length() {
        let s = "é".to_string();
        assert_eq!(s.validate_byte_len(), 2);
        assert!(validate_bytes(key("s"), &s, Some(2), Some(2)).is_ok());
        assert!(validate_bytes(key("s"), &s, None, None).is_ok());
        assert!(validate_bytes(key("s"), &s, Some(3), None).is_err());

        let os = OsString::from("é");
        assert_eq!(os.validate_byte_len(), 2);
        assert!(validate_bytes(key("os"), &os, None, Some(2)).is_ok());
    }

    #[test]
    fn validate_not_empty_handles_btree_map() {
        let mut map = BTreeMap::new();
        map.insert("a", 1);
        assert!(validate_not_empty(key("map"), &map).is_ok());

        let empty: BTreeMap<&str, u8> = BTreeMap::new();
        assert!(validate_not_empty(key("map"), &empty).is_err());
    }

    #[test]
    fn validate_one_of_rejects_empty_allowed_list() {
        let err = validate_one_of(key("mode"), "fast", &[]).unwrap_err();
        match err {
            ConfigError::ConfigParseError(key_name, message) => {
                assert_eq!(key_name, "mode");
                assert!(message.contains("one of"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn validate_size_open_bounds_and_invalid_max() {
        let value = ByteSize::parse("1kb").unwrap();
        assert!(validate_size(key("size"), &value, None, None).is_ok());
        assert!(validate_size(key("size"), &value, Some("1kb"), Some("1kb")).is_ok());

        let err = validate_size(key("size"), &value, None, Some("nope")).unwrap_err();
        match err {
            ConfigError::ConfigParseError(_, message) => {
                assert!(message.contains("invalid size bound"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn validate_custom_reports_success_and_failure() {
        let ok = |v: &u8| -> Result<(), String> {
            if *v > 0 {
                Ok(())
            } else {
                Err("must be positive".to_string())
            }
        };
        assert!(validate_custom(key("n"), &1u8, ok).is_ok());

        let err = validate_custom(key("n"), &0u8, ok).unwrap_err();
        match err {
            ConfigError::ConfigParseError(field, message) => {
                assert_eq!(field, "n");
                assert_eq!(message, "must be positive");
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[cfg(feature = "regex")]
    #[test]
    fn validate_regex_matches_and_reports_pattern() {
        let pattern = regex::Regex::new("^u[a-z]+$").unwrap();
        assert!(validate_regex(key("user"), &pattern, "user").is_ok());

        let err = validate_regex(key("user"), &pattern, "USER").unwrap_err();
        match err {
            ConfigError::ConfigParseError(field, message) => {
                assert_eq!(field, "user");
                assert!(
                    message.contains("^u[a-z]+$"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }
}
