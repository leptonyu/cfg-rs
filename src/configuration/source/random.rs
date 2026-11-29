//! Random source.

use rand::Rng;

use super::super::value::RandValue;
use super::{ConfigSource, ConfigSourceBuilder};
use crate::{ConfigError, ConfigValue};

/// Child key names of the `random` namespace.
pub(crate) const CHILD_KEYS: [&str; 12] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
];

/// Resolve a full `random.*` key to its generator variant.
///
/// The random source registers no keys; [`ConfigSource`] lookups call this on
/// demand through the in-memory source, so a
/// configuration build does not materialize the twelve entries.
pub(crate) fn from_key(key: &str) -> Option<RandValue> {
    Some(match key.strip_prefix("random.")? {
        "u8" => RandValue::U8,
        "u16" => RandValue::U16,
        "u32" => RandValue::U32,
        "u64" => RandValue::U64,
        "u128" => RandValue::U128,
        "usize" => RandValue::Usize,
        "i8" => RandValue::I8,
        "i16" => RandValue::I16,
        "i32" => RandValue::I32,
        "i64" => RandValue::I64,
        "i128" => RandValue::I128,
        "isize" => RandValue::Isize,
        _ => return None,
    })
}

/// `true` for the `random` namespace root and its twelve leaf keys.
pub(crate) fn is_random_path(key: &str) -> bool {
    key == "random" || from_key(key).is_some()
}

/// Random source.
#[allow(missing_debug_implementations, missing_copy_implementations)]
pub(crate) struct Random;

impl ConfigSource for Random {
    fn name(&self) -> &str {
        "random_generator"
    }

    fn load(&self, source: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        source.enable_random();
        Ok(())
    }
}

macro_rules! get_val {
    ($($f:ident.$n:literal),+) => {$(
        #[inline]
        fn $f<R, F: Fn(&[u8; $n]) -> R>(f: F) -> R {
            let mut rng = rand::rng();
            let mut x = [0; $n];
            rng.fill_bytes(&mut x);
            (f)(&x)
        }
        )+};
}

get_val!(get_1.1, get_2.2, get_4.4, get_8.8, get_16.16);

pub(crate) fn normalize(value: RandValue) -> ConfigValue<'static> {
    match value {
        RandValue::U8 => get_1(|f| u8::from_le_bytes(*f)).into(),
        RandValue::U16 => get_2(|f| u16::from_le_bytes(*f)).into(),
        RandValue::U32 => get_4(|f| u32::from_le_bytes(*f)).into(),
        RandValue::U64 => get_8(|f| u64::from_le_bytes(*f)).into(),
        RandValue::U128 => get_16(|f| u128::from_le_bytes(*f)).into(),
        #[cfg(target_pointer_width = "64")]
        RandValue::Usize => get_8(|f| usize::from_le_bytes(*f)).into(),
        #[cfg(target_pointer_width = "32")]
        RandValue::Usize => get_4(|f| usize::from_le_bytes(*f)).into(),
        RandValue::I8 => get_1(|f| i8::from_le_bytes(*f)).into(),
        RandValue::I16 => get_2(|f| i16::from_le_bytes(*f)).into(),
        RandValue::I32 => get_4(|f| i32::from_le_bytes(*f)).into(),
        RandValue::I64 => get_8(|f| i64::from_le_bytes(*f)).into(),
        RandValue::I128 => get_16(|f| i128::from_le_bytes(*f)).into(),
        #[cfg(target_pointer_width = "64")]
        RandValue::Isize => get_8(|f| isize::from_le_bytes(*f)).into(),
        #[cfg(target_pointer_width = "32")]
        RandValue::Isize => get_4(|f| isize::from_le_bytes(*f)).into(),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {

    use crate::test::TestConfigExt;

    use super::Random;

    #[test]
    fn env_test() {
        let config = Random.new_config();
        let a = config.get::<u128>("random.u128").unwrap();
        let b = config.get::<u128>("random.u128").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn value_test() {
        let config = Random.new_config();
        assert!(config.get::<u8>("random.u8").is_ok());
        assert!(config.get::<u16>("random.u16").is_ok());
        assert!(config.get::<u32>("random.u32").is_ok());
        assert!(config.get::<u64>("random.u64").is_ok());
        assert!(config.get::<u128>("random.u128").is_ok());
        assert!(config.get::<usize>("random.usize").is_ok());
        assert!(config.get::<i8>("random.i8").is_ok());
        assert!(config.get::<i16>("random.i16").is_ok());
        assert!(config.get::<i32>("random.i32").is_ok());
        assert!(config.get::<i64>("random.i64").is_ok());
        assert!(config.get::<i128>("random.i128").is_ok());
        assert!(config.get::<isize>("random.isize").is_ok());
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;
    use crate::configuration::HashSource;
    use crate::configuration::value::RandValue;
    use crate::{Configuration, source::ConfigSource, test::TestConfigExt};

    #[test]
    fn random_keys_resolve_without_registration() {
        let source = Random;
        assert_eq!(source.name(), "random_generator");

        let mut hash_source = HashSource::new("random");
        {
            let mut builder = hash_source.prefixed();
            source.load(&mut builder).unwrap();
            assert_eq!(builder.count(), 0);
            assert!(hash_source.value.is_empty());
        }

        let config = Configuration::builder()
            .source(hash_source)
            .build()
            .unwrap();
        for key in [
            "random.u8",
            "random.u16",
            "random.u32",
            "random.u64",
            "random.u128",
            "random.usize",
            "random.i8",
            "random.i16",
            "random.i32",
            "random.i64",
            "random.i128",
            "random.isize",
        ] {
            assert!(config.get::<String>(key).is_ok(), "missing {key}");
        }
    }

    #[test]
    fn random_keys_need_the_source() {
        let config = Configuration::builder().build().unwrap();
        assert!(matches!(
            config.get::<u8>("random.u8"),
            Err(ConfigError::ConfigNotFound(_))
        ));
    }

    #[test]
    fn explicit_values_override_random_keys() {
        let config = Configuration::builder()
            .set("random.u8", 7u8)
            .random()
            .build()
            .unwrap();
        assert_eq!(config.get::<u8>("random.u8").unwrap(), 7);
    }

    #[test]
    fn strict_presence_sees_random_keys() {
        let config = Configuration::builder()
            .random()
            .strict(crate::Strict::default())
            .build()
            .unwrap();
        let value: Option<u8> = config.get("random.u8").unwrap();
        assert!(value.is_some());
    }

    #[test]
    fn random_parent_exposes_its_children() {
        let config = Configuration::builder().random().build().unwrap();
        let children: std::collections::HashMap<String, String> = config.get("random").unwrap();
        assert_eq!(children.len(), 12);
        assert!(children.contains_key("u8"));
        assert!(children.contains_key("isize"));
    }

    #[test]
    fn random_placeholders_resolve_through_from_map() {
        #[derive(Debug, crate::FromConfig)]
        #[config(crate = "crate")]
        struct Placeholder {
            id: u64,
        }

        let value: Placeholder = crate::from_map([("id", "${random.u64}")], "").unwrap();
        let other: Placeholder = crate::from_map([("id", "${random.u64}")], "").unwrap();
        assert_ne!(value.id, other.id);
    }

    #[test]
    fn every_lookup_generates_a_fresh_value() {
        let config = Random.new_config();
        let first = config.get::<u64>("random.u64").unwrap();
        let second = config.get::<u64>("random.u64").unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn every_variant_normalises_to_a_config_value() {
        for value in [
            RandValue::U8,
            RandValue::U16,
            RandValue::U32,
            RandValue::U64,
            RandValue::U128,
            RandValue::Usize,
            RandValue::I8,
            RandValue::I16,
            RandValue::I32,
            RandValue::I64,
            RandValue::I128,
            RandValue::Isize,
        ] {
            match normalize(value) {
                ConfigValue::Int(_) | ConfigValue::Str(_) => {}
                other => panic!("unexpected random value: {:?}", other),
            }
        }
    }
}
