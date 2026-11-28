//! Toml config source.

use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser};
use crate::ConfigError;
use toml::Value;

pub type Toml = Value;

impl ConfigSourceAdaptor for Toml {
    fn convert_source(self, source: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        match self {
            Value::String(v) => source.insert(v),
            Value::Integer(v) => source.insert(v),
            Value::Float(v) => source.insert(v),
            Value::Boolean(v) => source.insert(v),
            Value::Datetime(v) => source.insert(v.to_string()),
            Value::Array(v) => source.insert_array(v)?,
            Value::Table(v) => source.insert_map(v)?,
        }
        Ok(())
    }
}

impl ConfigSourceParser for Toml {
    type Adaptor = Toml;
    fn parse_source(c: &str) -> Result<Self::Adaptor, ConfigError> {
        toml::from_str::<Value>(c).map_err(ConfigError::from_cause)
    }

    fn file_extensions() -> Vec<&'static str> {
        vec!["toml", "tml"]
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use super::*;
    #[cfg(cfg_rs_std)]
    use crate::source::inline_source;
    #[cfg(cfg_rs_std)]
    use crate::test::source_test_suit;

    #[cfg(cfg_rs_std)]
    #[test]
    #[allow(unused_qualifications)]
    fn inline_test() -> Result<(), ConfigError> {
        source_test_suit(inline_source!("../../../app.toml")?)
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
        let mut source = HashSource::new("toml");
        <Toml as ConfigSourceParser>::parse_source(content)?
            .convert_source(&mut source.prefixed())?;
        Configuration::builder().source(source).build()
    }

    #[test]
    fn converts_every_toml_value_kind() {
        let config = config_of(
            r#"
s = "text"
i = 7
f = 1.5
b = true
d = 1979-05-27T07:32:00Z
a = [1, "two"]

[t]
k = "v"
"#,
        )
        .unwrap();

        assert_eq!(config.get::<String>("s").unwrap(), "text");
        assert_eq!(config.get::<i32>("i").unwrap(), 7);
        assert_eq!(config.get::<f64>("f").unwrap(), 1.5);
        assert!(config.get::<bool>("b").unwrap());
        assert!(config.get::<String>("d").unwrap().contains("1979"));
        assert_eq!(config.get::<i32>("a[0]").unwrap(), 1);
        assert_eq!(config.get::<String>("a[1]").unwrap(), "two");
        assert_eq!(config.get::<String>("t.k").unwrap(), "v");
    }

    #[test]
    fn rejects_invalid_documents() {
        assert!(<Toml as ConfigSourceParser>::parse_source("a = [1,").is_err());
        assert!(<Toml as ConfigSourceParser>::parse_source("a = ").is_err());
    }

    #[test]
    fn reports_supported_extensions() {
        assert_eq!(<Toml as ConfigSourceParser>::file_extensions(), vec!["toml", "tml"]);
    }
}
