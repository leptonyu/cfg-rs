use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser};
use crate::ConfigError;

pub use ::ini::Ini;
use ::ini::Properties;

impl ConfigSourceAdaptor for Properties {
    fn convert_source(self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        for (k, v) in self.iter() {
            builder.set(k, v.to_string());
        }
        Ok(())
    }
}

impl ConfigSourceAdaptor for Ini {
    fn convert_source(self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        let map = self.into_iter().filter_map(|(k, v)| k.map(|k| (k, v)));
        builder.insert_map(map)?;
        Ok(())
    }
}

impl ConfigSourceParser for Ini {
    type Adaptor = Ini;

    fn parse_source(c: &str) -> Result<Self::Adaptor, ConfigError> {
        Self::load_from_str(c).map_err(ConfigError::from_cause)
    }

    fn file_extensions() -> Vec<&'static str> {
        vec!["ini"]
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use crate::{inline_source, test::source_suite::source_test_suit, ConfigError};

    #[test]
    #[allow(unused_qualifications)]
    fn inline_test() -> Result<(), ConfigError> {
        source_test_suit(inline_source!("../../../app.ini")?)
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use std::collections::HashMap;

    use super::*;
    use crate::configuration::HashSource;
    use crate::{
        Configuration,
        source::{ConfigSourceAdaptor, ConfigSourceParser},
    };

    fn config_of(content: &str) -> Result<Configuration, ConfigError> {
        let mut source = HashSource::new("ini");
        <Ini as ConfigSourceParser>::parse_source(content)?
            .convert_source(&mut source.prefixed())?;
        Configuration::builder().source(source).build()
    }

    #[test]
    fn converts_named_sections_into_nested_keys() {
        let config = config_of("[a]\nk = v\nnum = 7\n").unwrap();
        assert_eq!(config.get::<String>("a.k").unwrap(), "v");
        assert_eq!(config.get::<u8>("a.num").unwrap(), 7);
    }

    #[test]
    fn drops_keys_outside_a_section() {
        let config = config_of("root = ignored\n[a]\nk = v\n").unwrap();
        assert!(config.get::<String>("root").is_err());

        let sections: HashMap<String, HashMap<String, String>> = config.get("").unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections.get("a").and_then(|s| s.get("k")), Some(&"v".to_string()));
    }

    #[test]
    fn dotted_sections_and_keys_become_nested() {
        let config = config_of("[a.b]\nc.d = 1\n").unwrap();
        assert_eq!(config.get::<u8>("a.b.c.d").unwrap(), 1);
    }

    #[test]
    fn rejects_invalid_documents() {
        assert!(<Ini as ConfigSourceParser>::parse_source("[section\nkey=value").is_err());
    }

    #[test]
    fn reports_supported_extensions() {
        assert_eq!(<Ini as ConfigSourceParser>::file_extensions(), vec!["ini"]);
    }
}
