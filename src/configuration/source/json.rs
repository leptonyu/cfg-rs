//! Json config source.

use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser};
use crate::ConfigError;
use serde_json::Value;

/// Json value.
#[doc(hidden)]
pub type Json = Value;

impl ConfigSourceAdaptor for Json {
    fn convert_source(self, source: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        match self {
            Value::Null => {}
            Value::Bool(v) => source.insert(v),
            Value::Number(v) => source.insert(v.to_string()),
            Value::String(v) => source.insert(v),
            Value::Array(v) => source.insert_array(v)?,
            Value::Object(v) => source.insert_map(v)?,
        }
        Ok(())
    }
}

impl ConfigSourceParser for Json {
    type Adaptor = Json;
    fn parse_source(content: &str) -> Result<Self::Adaptor, ConfigError> {
        serde_json::from_str(content).map_err(ConfigError::from_cause)
    }

    fn file_extensions() -> Vec<&'static str> {
        vec!["json"]
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    #[cfg(cfg_rs_std)]
    use crate::{inline_source, test::source_test_suit};
    use crate::ConfigError;

    #[cfg(cfg_rs_std)]
    #[test]
    #[allow(unused_qualifications)]
    fn inline_test() -> Result<(), ConfigError> {
        source_test_suit(inline_source!("../../../app.json")?)
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;
    use crate::configuration::HashSource;
    use crate::{
        ConfigError, Configuration,
        source::{ConfigSourceAdaptor, ConfigSourceParser},
    };

    fn config_of(content: &str) -> Result<Configuration, ConfigError> {
        let mut source = HashSource::new("json");
        <Json as ConfigSourceParser>::parse_source(content)?
            .convert_source(&mut source.prefixed())?;
        Configuration::builder().source(source).build()
    }

    #[test]
    fn converts_numbers_to_strings_and_keeps_other_kinds() {
        let config = config_of(
            r#"{
                "i": 42,
                "f": 1.5,
                "b": true,
                "s": "text",
                "a": [1, "two"],
                "o": { "k": "v" },
                "nothing": null
            }"#,
        )
        .unwrap();

        assert_eq!(config.get::<String>("i").unwrap(), "42");
        assert_eq!(config.get::<u8>("i").unwrap(), 42);
        assert_eq!(config.get::<f64>("f").unwrap(), 1.5);
        assert!(config.get::<bool>("b").unwrap());
        assert_eq!(config.get::<String>("s").unwrap(), "text");
        assert_eq!(config.get::<u8>("a[0]").unwrap(), 1);
        assert_eq!(config.get::<String>("a[1]").unwrap(), "two");
        assert_eq!(config.get::<String>("o.k").unwrap(), "v");
        assert!(config.get::<String>("nothing").is_err());
    }

    #[test]
    fn rejects_invalid_documents() {
        assert!(<Json as ConfigSourceParser>::parse_source("{").is_err());
        assert!(<Json as ConfigSourceParser>::parse_source("").is_err());
    }

    #[test]
    fn reports_supported_extensions() {
        assert_eq!(<Json as ConfigSourceParser>::file_extensions(), vec!["json"]);
    }
}
