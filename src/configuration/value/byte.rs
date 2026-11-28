use crate::{ConfigContext, FromValue};
use alloc::format;
use alloc::string::{String, ToString};
use core::convert::TryFrom;

/// Byte size value in bytes. Use `u64` for platform independence.
#[derive(Debug, Clone, Copy)]
pub struct ByteSize(u64);

impl ByteSize {
    /// Parses a byte size such as `"512"`, `"1kb"` or `"64MiB"`.
    ///
    /// Units are binary (1 kb = 1024 bytes) and case-insensitive. Both the
    /// short and the IEC spellings are accepted: `b`, `kb`/`kib`, `mb`/`mib`,
    /// `gb`/`gib`, `tb`/`tib` and `pb`/`pib`.
    ///
    /// # Example
    /// ```rust
    /// use cfg_rs::ByteSize;
    ///
    /// let size = ByteSize::parse("2MiB").unwrap();
    /// assert_eq!(size.as_bytes(), 2 * 1024 * 1024);
    /// assert!(ByteSize::parse("1.5gb").is_err());
    /// ```
    pub fn parse(input: &str) -> Result<Self, String> {
        let v = input.trim();
        if v.is_empty() {
            return Err("byte size must not be empty".to_string());
        }

        let mut split = 0usize;
        for (idx, c) in v.char_indices() {
            if c.is_ascii_digit() {
                split = idx + c.len_utf8();
            } else {
                break;
            }
        }
        if split == 0 {
            return Err(format!("invalid byte size: {}", input));
        }

        let num = v[..split]
            .parse::<u64>()
            .map_err(|err| format!("invalid byte size: {}", err))?;
        let unit = v[split..].trim().to_ascii_lowercase();
        let mul = match unit.as_str() {
            "" | "b" => 1,
            "kb" | "kib" => 1024,
            "mb" | "mib" => 1024u64.pow(2),
            "gb" | "gib" => 1024u64.pow(3),
            "tb" | "tib" => 1024u64.pow(4),
            "pb" | "pib" => 1024u64.pow(5),
            _ => return Err(format!("unknown byte size unit: {}", unit)),
        };
        num.checked_mul(mul)
            .map(ByteSize)
            .ok_or_else(|| "byte size overflow".to_string())
    }

    /// Returns the number of bytes.
    pub fn as_bytes(&self) -> u64 {
        self.0
    }
}

impl core::ops::Deref for ByteSize {
    type Target = u64;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<ByteSize> for u64 {
    fn from(v: ByteSize) -> Self {
        v.0
    }
}

impl From<ByteSize> for usize {
    fn from(v: ByteSize) -> Self {
        usize::try_from(v.0).expect("ByteSize value doesn't fit usize")
    }
}

#[inline]
fn parse_byte_size_from_str(
    context: &mut ConfigContext<'_>,
    value: &str,
) -> Result<ByteSize, crate::err::ConfigError> {
    ByteSize::parse(value).map_err(|_| context.parse_error(value))
}

impl FromValue for ByteSize {
    fn from_value(
        context: &mut ConfigContext<'_>,
        value: crate::ConfigValue<'_>,
    ) -> Result<Self, crate::err::ConfigError> {
        match value {
            crate::ConfigValue::Str(v) => parse_byte_size_from_str(context, &v),
            crate::ConfigValue::StrRef(v) => parse_byte_size_from_str(context, v),
            crate::ConfigValue::Int(v) => Ok(ByteSize(
                u64::try_from(v).map_err(crate::err::ConfigError::from_cause)?,
            )),
            _ => Err(context.type_mismatch::<Self>(&value)),
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod test {
    use super::*;
    use crate::ConfigValue;
    use crate::{Configuration, key::CacheString};

    struct TestContext(Configuration, CacheString);

    impl TestContext {
        fn new() -> Self {
            Self(Configuration::new(), CacheString::new())
        }
    }

    #[test]
    fn parse_byte_size_from_str_cases() {
        let mut context = TestContext::new();

        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "1").unwrap(),
            1
        );
        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "1b").unwrap(),
            1
        );
        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "2KB").unwrap(),
            2 * 1024
        );
        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "3mb").unwrap(),
            3 * 1024 * 1024
        );
        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "4Gb").unwrap(),
            4 * 1024 * 1024 * 1024
        );
        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "1tb").unwrap(),
            1024u64.pow(4)
        );
        assert_eq!(
            *parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "1PB").unwrap(),
            1024u64.pow(5)
        );

        assert!(
            parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "abc").is_err()
        );
        assert!(
            parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "1.5kb").is_err()
        );
        assert!(
            parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "1zb").is_err()
        );
        assert!(
            parse_byte_size_from_str(&mut context.0.new_context(&mut context.1), "   ").is_err()
        );
        assert!(
            parse_byte_size_from_str(
                &mut context.0.new_context(&mut context.1),
                "18446744073709551616b"
            )
            .is_err()
        );
        assert!(
            parse_byte_size_from_str(
                &mut context.0.new_context(&mut context.1),
                &format!("{}pb", u64::MAX)
            )
            .is_err()
        );
    }

    #[test]
    fn from_value_for_byte_size() {
        let mut context = TestContext::new();

        let v = <ByteSize as FromValue>::from_value(
            &mut context.0.new_context(&mut context.1),
            ConfigValue::Str("1kb".to_string()),
        );
        assert_eq!(*v.unwrap(), 1024);

        let v = <ByteSize as FromValue>::from_value(
            &mut context.0.new_context(&mut context.1),
            ConfigValue::StrRef("2MB"),
        );
        assert_eq!(*v.unwrap(), 2 * 1024 * 1024);

        let v = <ByteSize as FromValue>::from_value(
            &mut context.0.new_context(&mut context.1),
            ConfigValue::Int(7),
        );
        assert_eq!(*v.unwrap(), 7);

        let v = <ByteSize as FromValue>::from_value(
            &mut context.0.new_context(&mut context.1),
            ConfigValue::Int(-1),
        );
        assert!(v.is_err());

        let v = <ByteSize as FromValue>::from_value(
            &mut context.0.new_context(&mut context.1),
            ConfigValue::Float(1.0),
        );
        assert!(v.is_err());
    }

    #[test]
    fn byte_size_accessors() {
        let v = ByteSize(1024);
        assert_eq!(*v, 1024);
        assert_eq!(v.as_bytes(), 1024);
        let n: usize = v.into();
        assert_eq!(n, 1024);
        let n64: u64 = v.into();
        assert_eq!(n64, 1024);
    }

    #[test]
    fn byte_size_parse_supports_iec_units() {
        assert_eq!(ByteSize::parse("1kib").unwrap().as_bytes(), 1024);
        assert_eq!(ByteSize::parse("2MiB").unwrap().as_bytes(), 2 * 1024 * 1024);
        assert_eq!(
            ByteSize::parse(" 3 gb ").unwrap().as_bytes(),
            3 * 1024 * 1024 * 1024
        );
        assert_eq!(ByteSize::parse("7").unwrap().as_bytes(), 7);
        assert!(ByteSize::parse("").is_err());
        assert!(ByteSize::parse("1.5gb").is_err());
        assert!(ByteSize::parse("1xb").is_err());
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod extra_tests {
    use super::super::ConfigValue;
    use super::*;
    use crate::{ConfigError, Configuration, FromValue, key::CacheString};

    #[test]
    fn parse_trims_and_accepts_mixed_case_units() {
        assert_eq!(ByteSize::parse(" 2 KB ").unwrap().as_bytes(), 2 * 1024);
        assert_eq!(
            ByteSize::parse("\t3mIb\n").unwrap().as_bytes(),
            3 * 1024 * 1024
        );
        assert_eq!(ByteSize::parse("1B").unwrap().as_bytes(), 1);
        assert_eq!(ByteSize::parse("0").unwrap().as_bytes(), 0);
        assert_eq!(ByteSize::parse("007kb").unwrap().as_bytes(), 7 * 1024);
        assert_eq!(ByteSize::parse("1 tib").unwrap().as_bytes(), 1024u64.pow(4));
    }

    #[test]
    fn parse_rejects_invalid_input() {
        for input in [
            "", "   ", "kb", "-1", "+1", "1_000b", "1 kb x", "1zb", "1.5kb", "é",
        ] {
            assert!(
                ByteSize::parse(input).is_err(),
                "expected {:?} to be rejected",
                input
            );
        }
    }

    #[test]
    fn parse_accepts_largest_value_and_rejects_overflow() {
        let max = ByteSize::parse(&u64::MAX.to_string()).unwrap();
        assert_eq!(max.as_bytes(), u64::MAX);
        assert!(ByteSize::parse(&format!("{}pb", u64::MAX)).is_err());
        assert!(ByteSize::parse("18446744073709551616b").is_err());
    }

    #[test]
    fn from_value_rejects_non_numeric_variants() {
        let config = Configuration::new();
        let mut cache = CacheString::new();
        let mut context = config.new_context(&mut cache);

        let err =
            <ByteSize as FromValue>::from_value(&mut context, ConfigValue::Bool(true)).unwrap_err();
        match err {
            ConfigError::ConfigTypeMismatch(_, actual, expected) => {
                assert_eq!(actual, "Bool");
                assert!(
                    expected.ends_with("ByteSize"),
                    "unexpected type: {expected}"
                );
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn byte_size_can_be_read_through_configuration() {
        let config = Configuration::builder()
            .set("cache.size", "2mb")
            .build()
            .unwrap();
        let size: ByteSize = config.get("cache.size").unwrap();
        assert_eq!(size.as_bytes(), 2 * 1024 * 1024);
    }
}
