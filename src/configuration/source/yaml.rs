//! Yaml config source.
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use yaml_rust2::YamlLoader;

use super::{ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser};
use crate::ConfigError;

impl ConfigSourceAdaptor for yaml_rust2::Yaml {
    fn convert_source(self, source: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        match self {
            yaml_rust2::Yaml::Real(v) => source.insert(v),
            yaml_rust2::Yaml::Integer(v) => source.insert(v),
            yaml_rust2::Yaml::String(v) => source.insert(v),
            yaml_rust2::Yaml::Boolean(v) => source.insert(v),
            yaml_rust2::Yaml::Array(v) => source.insert_array(v)?,
            yaml_rust2::Yaml::Hash(v) => source.insert_map(
                v.into_iter()
                    .filter_map(|(k, v)| k.as_str().map(|k| (k.to_string(), v))),
            )?,
            _ => {}
        }
        Ok(())
    }
}

impl ConfigSourceAdaptor for Yaml {
    fn convert_source(self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        for y in self.0 {
            y.convert_source(builder)?;
        }
        Ok(())
    }
}

impl ConfigSourceParser for Yaml {
    type Adaptor = Yaml;
    fn parse_source(content: &str) -> Result<Self::Adaptor, ConfigError> {
        Ok(Yaml(
            YamlLoader::load_from_str(content).map_err(ConfigError::from_cause)?,
        ))
    }

    fn file_extensions() -> Vec<&'static str> {
        vec!["yaml", "yml"]
    }
}

/// Yaml source.
#[allow(missing_debug_implementations)]
pub struct Yaml(Vec<yaml_rust2::Yaml>);

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use super::*;
    use crate::{source::inline_source, test::source_suite::source_test_suit};

    #[test]
    #[allow(unused_qualifications)]
    fn inline_test() -> Result<(), ConfigError> {
        source_test_suit(inline_source!("../../../app.yaml")?)
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use std::collections::HashMap;

    use super::*;
    use crate::configuration::HashSource;
    use crate::{
        ConfigError, Configuration,
        source::{ConfigSourceAdaptor, ConfigSourceParser},
    };

    fn config_of(content: &str) -> Result<Configuration, ConfigError> {
        let mut source = HashSource::new("yaml");
        <Yaml as ConfigSourceParser>::parse_source(content)?
            .convert_source(&mut source.prefixed())?;
        Configuration::builder().source(source).build()
    }

    #[test]
    fn converts_scalar_array_and_hash_values() {
        let config = config_of(
            r#"
i: 7
f: 1.5
b: true
s: text
list:
  - 1
  - two
map:
  k: v
"#,
        )
        .unwrap();

        assert_eq!(config.get::<i32>("i").unwrap(), 7);
        assert_eq!(config.get::<f64>("f").unwrap(), 1.5);
        assert!(config.get::<bool>("b").unwrap());
        assert_eq!(config.get::<String>("s").unwrap(), "text");
        assert_eq!(config.get::<u8>("list[0]").unwrap(), 1);
        assert_eq!(config.get::<String>("list[1]").unwrap(), "two");
        assert_eq!(config.get::<String>("map.k").unwrap(), "v");
    }

    #[test]
    fn merges_multiple_documents() {
        let config = config_of("a: 1\n---\nb: 2\n").unwrap();
        assert_eq!(config.get::<u8>("a").unwrap(), 1);
        assert_eq!(config.get::<u8>("b").unwrap(), 2);
    }

    #[test]
    fn skips_null_values_and_non_string_keys() {
        let config = config_of("a: null\n1: one\ntrue: yes\nb: 2\n").unwrap();
        assert!(config.get::<String>("a").is_err());
        assert_eq!(config.get::<u8>("b").unwrap(), 2);

        let root: HashMap<String, String> = config.get("").unwrap();
        assert!(!root.contains_key("1"));
        assert!(!root.contains_key("true"));
    }

    #[test]
    fn rejects_invalid_documents() {
        assert!(<Yaml as ConfigSourceParser>::parse_source("a: [1,").is_err());
    }

    #[test]
    fn kebab_keys_and_underscore_lookups_share_a_slot() {
        let config = config_of(
            r#"
dashed-key: [one]
snake_key: [two]
nested:
  dashed-key: value
"#,
        )
        .unwrap();

        assert_eq!(
            config.get::<Vec<String>>("dashed_key").unwrap(),
            vec!["one".to_string()]
        );
        assert_eq!(
            config.get::<Vec<String>>("dashed-key").unwrap(),
            vec!["one".to_string()]
        );
        assert_eq!(
            config.get::<Vec<String>>("snake-key").unwrap(),
            vec!["two".to_string()]
        );
        assert_eq!(config.get::<String>("nested.dashed_key").unwrap(), "value");

        // Dynamic map keys keep the spelling the file uses.
        let nested: HashMap<String, String> = config.get("nested").unwrap();
        assert_eq!(
            nested.get("dashed-key").map(String::as_str),
            Some("value")
        );
        assert!(!nested.contains_key("dashed_key"));
    }

    #[test]
    fn dynamic_map_keys_are_not_collapsed() {
        let config = config_of("map:\n  a-b: dash\n  a_b: underscore\n").unwrap();
        let map: HashMap<String, String> = config.get("map").unwrap();
        assert_eq!(map.len(), 2, "{map:?}");
        assert_eq!(map.get("a-b").map(String::as_str), Some("dash"));
        assert_eq!(map.get("a_b").map(String::as_str), Some("underscore"));
    }

    #[test]
    fn reports_supported_extensions() {
        assert_eq!(<Yaml as ConfigSourceParser>::file_extensions(), vec!["yaml", "yml"]);
    }
}
