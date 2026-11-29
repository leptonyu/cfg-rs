use core::borrow::Borrow;

use crate::{ConfigError, ConfigValue, Configuration, FromConfig};

/// Test macro to generate config instance from a static map of key-value pairs.
///
/// Macro to generate config instance from a map of key-value pairs.
/// The keys in the map are config keys, e.g. "port".
/// The values in the map are string values, e.g. "8080".
/// This macro will panic if any required config is missing or
/// if any config value cannot be parsed into the expected type.
///
/// Keys and values may be any expression that can be converted to a string
/// (normally through [`Display`](core::fmt::Display)); they are borrowed for
/// the conversion, so owned values stay usable after the macro call. Pairs are
/// applied in the declared order, and a repeated key keeps the first value,
/// the same rule
/// [`ConfigurationBuilder::values`](crate::ConfigurationBuilder::values)
/// applies.
///
/// # Example
/// ```rust
/// use cfg_rs::*;
/// #[derive(Debug, FromConfig)]
/// struct AppConfig {
///    port: u16,
///   host: String,
/// }
/// let config: AppConfig = from_static_map!(AppConfig, {
///    "port" => "8080",
///   "host" => "localhost",
/// });
/// assert_eq!(config.port, 8080);
/// assert_eq!(config.host, "localhost");
/// ```
/// Note: This macro is intended for use in tests or examples where
/// you want to quickly create a config instance from inline key-value pairs.
/// It is not recommended for use in production code.
#[macro_export]
macro_rules! from_static_map {
    ( $ty:ty, {} ) => {{
        let __cfg_pairs: [(
            $crate::__private::String,
            $crate::__private::String,
        ); 0] = [];
        $crate::from_map::<$ty, _, _, _>(__cfg_pairs, "").expect("from_static_map failed")
    }};
    ( $ty:ty, { $( $key:expr => $value:expr ),+ $(,)? } ) => {{
        #[allow(unused_imports)]
        use $crate::__private::ToString as _;
        let __cfg_pairs = [
            $(
                (
                    $key.to_string(),
                    $value.to_string(),
                )
            ),+
        ];
        $crate::from_map::<$ty, _, _, _>(__cfg_pairs, "").expect("from_static_map failed")
    }};
}

/// Generate config instance from a map of key-value pairs.
///
/// The keys in the map are full config keys, e.g. "cfg.app.port".
/// The values in the map are string values, e.g. "8080".
/// The `prefix` is used to scope the config keys, e.g. "cfg.app".
/// This function will return an error if any required config is missing or
/// if any config value cannot be parsed into the expected type.
/// # Example
/// ```rust
/// use std::collections::HashMap;
/// use cfg_rs::*;
/// #[derive(Debug, FromConfig)]
/// struct AppConfig {
///     port: u16,
///     host: String,
/// }
/// let mut map = HashMap::new();
/// map.insert("cfg.app.port", "8080");
/// map.insert("cfg.app.host", "localhost");
/// let config: AppConfig = from_map(map, "cfg.app").unwrap();
/// assert_eq!(config.port, 8080);
/// assert_eq!(config.host, "localhost");
/// ```
#[allow(unused_mut)]
pub fn from_map<
    T: FromConfig,
    I: IntoIterator<Item = (K, V)>,
    K: Borrow<str>,
    V: Into<ConfigValue<'static>>,
>(
    map: I,
    prefix: &str,
) -> Result<T, ConfigError> {
    let mut map = map.into_iter();
    // Only the lower bound is guaranteed. The upper bound stays loose for
    // adaptors such as `filter` and `flat_map`, and reserving it can allocate
    // far more than the iterator yields (or overflow on a huge hint).
    let (lower, _) = map.size_hint();
    let mut builder = Configuration::builder().transient().reserve_values(lower);
    for (k, v) in map {
        builder = builder.set(k, v);
    }
    #[cfg(feature = "rand")]
    {
        builder = builder.enable_random();
    }
    builder.build()?.get(prefix)
}

/// Generate config instance from environment variables.
///
/// The `prefix` is used to scope the config keys, e.g. "CFG_APP".
/// This function will return an error if any required config is missing or
/// if any config value cannot be parsed into the expected type.
/// # Example
/// ```rust
/// use cfg_rs::*;
/// #[derive(Debug, FromConfig)]
/// struct AppConfig {
///     port: u16,
///     host: String,
/// }
/// unsafe {
///     std::env::set_var("CFG_APP_PORT", "8080");
///     std::env::set_var("CFG_APP_HOST", "localhost");
/// }
/// let config: AppConfig = from_env("CFG_APP").unwrap();
/// assert_eq!(config.port, 8080);
/// assert_eq!(config.host, "localhost");
/// ```
#[cfg(cfg_rs_std)]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
#[allow(unused_mut)]
pub fn from_env<T: FromConfig>(prefix: &str) -> Result<T, ConfigError> {
    let mut builder = Configuration::builder().env(prefix).transient();
    #[cfg(feature = "rand")]
    {
        builder = builder.enable_random();
    }
    builder.build()?.get("")
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromConfig;
    use std::collections::HashMap;

    #[derive(Debug, PartialEq, FromConfig)]
    #[config(crate = "crate")]
    struct TestApp {
        port: u16,
        host: String,
    }

    #[test]
    fn test_from_map_happy_path() {
        let mut map = HashMap::new();
        map.insert("cfg.app.port", "8080");
        map.insert("cfg.app.host", "localhost");

        let cfg: TestApp = from_map(map, "cfg.app").expect("from_map failed");
        assert_eq!(
            cfg,
            TestApp {
                port: 8080,
                host: "localhost".to_string()
            }
        );
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn test_from_env_happy_path() {
        // Use a unique prefix to avoid colliding with other env vars
        let prefix = "TEST_APP";
        unsafe {
            std::env::set_var("TEST_APP_PORT", "9090");
            std::env::set_var("TEST_APP_HOST", "127.0.0.1");
        }

        let cfg: TestApp = from_env(prefix).expect("from_env failed");
        assert_eq!(
            cfg,
            TestApp {
                port: 9090,
                host: "127.0.0.1".to_string()
            }
        );

        // Clean up
        unsafe {
            std::env::remove_var("TEST_APP_PORT");
            std::env::remove_var("TEST_APP_HOST");
        }
    }

    #[test]
    fn test_load_from_map_macro_happy_path() {
        // Use the macro to construct TestApp from inline kvs
        let app: TestApp = from_static_map!(TestApp, {
            "port" => "8080",
            "host" => "localhost",
        });

        assert_eq!(
            app,
            TestApp {
                port: 8080,
                host: "localhost".to_string()
            }
        );
    }

    #[test]
    fn test_load_from_map_macro_single_entry() {
        // Single entry form should also work
        // host is missing so deriving FromConfig would error; instead test getting a struct with only port
        #[derive(Debug, PartialEq, FromConfig)]
        #[config(crate = "crate")]
        struct OnlyPort {
            port: u16,
        }
        let only: OnlyPort = from_static_map!(OnlyPort, { "port" => "7070" });
        assert_eq!(only, OnlyPort { port: 7070 });
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    #[cfg(cfg_rs_std)]
    use std::env::set_var;

    use super::*;
    use crate::FromConfig;

    #[derive(Debug, PartialEq, FromConfig)]
    #[config(crate = "crate")]
    struct App {
        port: u16,
        host: String,
    }

    #[test]
    fn from_map_reports_missing_and_invalid_values() {
        match from_map::<App, _, _, _>([("port", "8080")], "") {
            Err(ConfigError::ConfigNotFound(key)) => assert_eq!(key, "host"),
            other => panic!("unexpected result: {:?}", other),
        }

        match from_map::<App, _, _, _>([("port", "nope"), ("host", "h")], "") {
            Err(ConfigError::ConfigCause(_)) => {}
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn from_map_ignores_unknown_keys_and_scopes_by_prefix() {
        let app: App = from_map(
            [
                ("scope.port", "1"),
                ("scope.host", "h"),
                ("scope.extra", "ignored"),
            ],
            "scope",
        )
        .unwrap();
        assert_eq!(
            app,
            App {
                port: 1,
                host: "h".to_string(),
            }
        );
    }

    #[test]
    #[should_panic(expected = "from_static_map failed")]
    fn from_static_map_panics_on_missing_values() {
        let _: App = from_static_map!(App, { "port" => "1" });
    }

    #[test]
    fn from_static_map_borrows_owned_expressions() {
        let key = String::from("port");
        let port = 8080u16;
        let host = String::from("h");
        let app: App = from_static_map!(App, { key => port, "host" => host });
        assert_eq!(
            app,
            App {
                port: 8080,
                host: "h".to_string(),
            }
        );
        // The macro borrows its arguments instead of consuming them.
        assert_eq!(key, "port");
        assert_eq!(port, 8080);
        assert_eq!(host, "h");
    }

    #[test]
    fn from_static_map_accepts_an_empty_map() {
        #[derive(Debug, PartialEq, FromConfig)]
        #[config(crate = "crate")]
        struct Defaults {
            #[config(default = "demo")]
            name: String,
        }
        let cfg: Defaults = from_static_map!(Defaults, {});
        assert_eq!(cfg.name, "demo");
    }

    #[test]
    fn from_static_map_keeps_the_first_duplicate_key() {
        let app: App = from_static_map!(App, {
            "port" => "1",
            "port" => "2",
            "host" => "h",
        });
        assert_eq!(
            app,
            App {
                port: 1,
                host: "h".to_string(),
            }
        );
    }

    #[test]
    fn from_map_reserves_only_the_lower_size_hint() {
        // `filter` keeps the loose upper bound of its source range, so
        // `size_hint().1` can be enormous for an iterator that yields a few
        // pairs. Reserving it would allocate hundreds of megabytes or panic on
        // a hint such as `usize::MAX`.
        struct LooseHint {
            remaining: u8,
        }

        impl Iterator for LooseHint {
            type Item = (&'static str, &'static str);

            fn next(&mut self) -> Option<Self::Item> {
                let item = match self.remaining {
                    2 => ("port", "8080"),
                    1 => ("host", "localhost"),
                    _ => return None,
                };
                self.remaining -= 1;
                Some(item)
            }

            fn size_hint(&self) -> (usize, Option<usize>) {
                (0, Some(usize::MAX))
            }
        }

        let app: App = from_map(LooseHint { remaining: 2 }, "").unwrap();
        assert_eq!(
            app,
            App {
                port: 8080,
                host: "localhost".to_string(),
            }
        );
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn from_env_reports_missing_values() {
        match from_env::<App>("CFGRSPRELUDEEMPTY") {
            Err(ConfigError::ConfigNotFound(key)) => assert_eq!(key, "port"),
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn from_env_reads_prefixed_variables_and_collections() {
        #[derive(Debug, FromConfig)]
        #[config(crate = "crate")]
        struct EnvCfg {
            port: u16,
            hosts: Vec<String>,
        }

        unsafe {
            set_var("CFGRSPRELUDE_PORT", "9000");
            set_var("CFGRSPRELUDE_HOSTS_0", "a");
            set_var("CFGRSPRELUDE_HOSTS_1", "b");
        }

        let cfg: EnvCfg = from_env("CFGRSPRELUDE").unwrap();
        assert_eq!(cfg.port, 9000);
        assert_eq!(cfg.hosts, vec!["a".to_string(), "b".to_string()]);
    }

    #[cfg(feature = "rand")]
    #[test]
    fn from_map_adds_the_random_source_when_available() {
        #[derive(Debug, FromConfig)]
        #[config(crate = "crate")]
        #[allow(dead_code)]
        struct RandomCfg {
            #[config(name = "random.u64")]
            seed: u64,
        }

        let _cfg: RandomCfg =
            from_map::<RandomCfg, _, _, _>(Vec::<(&str, &str)>::new(), "").unwrap();
    }
}
