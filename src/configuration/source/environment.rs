//! Environment sources.
use std::env::vars;

use crate::ConfigError;

use super::{ConfigSource, ConfigSourceBuilder};

/// Prefixed environment source.
#[derive(Debug)]
pub(crate) struct PrefixEnvironment(String, String);

impl ConfigSource for PrefixEnvironment {
    fn name(&self) -> &str {
        &self.1
    }
    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        for (k, v) in vars() {
            if let Some(kk) = k.strip_prefix(&self.0) {
                let mut key = String::with_capacity(kk.len());
                for ch in kk.chars() {
                    if ch == '_' {
                        key.push('.');
                    } else {
                        key.extend(ch.to_lowercase());
                    }
                }
                builder.set_str(&key, v);
            }
        }
        Ok(())
    }
}

impl PrefixEnvironment {
    /// Create new prefix env.
    #[allow(clippy::all)]
    pub(crate) fn new(prefix: &str) -> Self {
        let n = format!("{}_", prefix.to_uppercase());
        let nm = format!("prefix_env:{}**", n);
        Self(n, nm)
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use std::{collections::HashMap, env::set_var};

    use crate::test::TestConfigExt;

    use super::*;

    #[test]
    fn env_key_test() {
        unsafe { set_var("HELLO_WORLD", "hello") };

        let config = PrefixEnvironment::new("hello").new_config();

        let value = config.get::<String>("world");
        assert_eq!("hello", value.unwrap());

        let value = config.get::<String>("world2");
        assert!(value.is_err());
    }

    #[test]
    fn env_arr_test() {
        unsafe {
            set_var("HELLO_ARR_0", "h0");
            set_var("HELLO_ARR_1", "h1");
            set_var("HELLO_BRR_1", "b0");
            set_var("HELLO_CRR_0_0", "c0");
        }
        let config = PrefixEnvironment::new("hello").new_config();

        let value = config.get::<Vec<String>>("arr");
        assert_eq!(vec!["h0", "h1"], value.unwrap());

        let value = config.get::<Vec<String>>("arr2");
        let vs: Vec<String> = vec![];
        assert_eq!(vs, value.unwrap());

        let value = config.get::<Vec<String>>("brr");
        assert!(value.is_err());

        let value = config.get::<Vec<Option<String>>>("brr");
        let vs: Vec<Option<String>> = vec![None, Some("b0".to_string())];
        assert_eq!(vs, value.unwrap());

        let value = config.get::<Vec<Vec<String>>>("rrr");
        let vs: Vec<Vec<String>> = vec![];
        assert_eq!(vs, value.unwrap());

        let value = config.get::<Vec<Vec<String>>>("crr");
        let vs: Vec<Vec<String>> = vec![vec!["c0".to_string()]];
        assert_eq!(vs, value.unwrap());
    }

    #[test]
    fn env_map_test() {
        unsafe {
            set_var("HELLO_MAP_0", "h0");
            set_var("HELLO_MAP_K1", "v1");
            set_var("HELLO_MAP_K2", "v2");
        }
        let config = PrefixEnvironment::new("hello").new_config();
        let value = config.get::<HashMap<String, String>>("map");
        let mut map: HashMap<String, String> = HashMap::new();
        map.insert("k1".into(), "v1".into());
        map.insert("k2".into(), "v2".into());
        assert_eq!(map, value.unwrap());

        let value = config.get::<HashMap<String, String>>("map2");
        let map: HashMap<String, String> = HashMap::new();
        assert_eq!(map, value.unwrap());
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use std::{collections::HashMap, env::set_var};

    use crate::test::TestConfigExt;

    use super::*;

    #[test]
    fn name_describes_the_prefix_pattern() {
        let source = PrefixEnvironment::new("app");
        assert_eq!(source.name(), "prefix_env:APP_**");
    }

    #[test]
    fn only_variables_with_the_prefix_and_separator_are_loaded() {
        unsafe {
            set_var("CFGRSENVNONE", "ignored");
            set_var("CFGRSENVNONEX_OTHER", "ignored");
        }
        let config = PrefixEnvironment::new("cfgrsenvnone").new_config();
        let map: HashMap<String, String> = config.get("").unwrap();
        assert!(map.is_empty(), "unexpected keys: {:?}", map);
    }

    #[test]
    fn underscores_become_dots_and_numeric_segments_become_indices() {
        unsafe {
            set_var("CFGRSENVDOTS_A_B", "ab");
            set_var("CFGRSENVDOTS_LIST_0", "x");
            set_var("CFGRSENVDOTS_LIST_1", "y");
        }
        let config = PrefixEnvironment::new("cfgrsenvdots").new_config();
        assert_eq!(config.get::<String>("a.b").unwrap(), "ab");
        assert_eq!(
            config.get::<Vec<String>>("list").unwrap(),
            vec!["x".to_string(), "y".to_string()]
        );
    }

    #[test]
    fn empty_variable_values_stay_empty_strings() {
        unsafe { set_var("CFGRSENVEMPTY_KEY", "") };
        let config = PrefixEnvironment::new("cfgrsenvempty").new_config();
        assert_eq!(config.get::<String>("key").unwrap(), "");
        assert!(config.get::<Option<String>>("key").unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn lowercase_variable_names_are_ignored_on_unix() {
        unsafe { set_var("cfgrsenvcase_key", "lower") };
        let config = PrefixEnvironment::new("cfgrsenvcase").new_config();
        assert!(config.get::<String>("key").is_err());
    }
}
