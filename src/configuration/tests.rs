use super::*;

#[cfg(test)]
mod test {

    #[cfg(cfg_rs_std)]
    use crate::init_cargo_env;

    use super::*;

    // Pin the auto-trait surface: the `no_std` lock backend must not change it.
    #[test]
    fn configuration_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Configuration>();
        assert_send::<crate::RefValue<u8>>();
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<crate::RefValue<u8>>();
    }

    macro_rules! should_eq {
        ($context:ident: $val:literal as $t:ty = $x:expr  ) => {
            println!("{} key: {}", type_name::<$t>(), $val);
            assert_eq!($x, &format!("{:?}", $context.get::<$t>($val)));
        };
    }

    fn build_config() -> Configuration {
        Configuration::builder()
            .set("a", "0")
            .set("b", "${b}")
            .set("c", "${a}")
            .set("d", "${z}")
            .set("e", "${z:}")
            .set("f", "${z:${a}}")
            .set("g", "a")
            .set("h", "${${g}}")
            .set("i", "\\$\\{a\\}")
            .set("j", "${${g}:a}")
            .set("k", "${a} ${a}")
            .set("l", "${c}")
            .set("m", "${no_found:${no_found_2:hello}}")
            .set("n", "$")
            .set("o", "\\")
            .set("p", "}")
            .set("q", "${")
            .set("r", "${a}suffix")
            .set("a0", "0")
            .set("a", "1")
            .set("b", "1")
            .set("c", "1")
            .build()
            .unwrap()
    }

    #[test]
    fn parse_string_test() {
        let config = build_config();
        should_eq!(config: "a0" as String = "Ok(\"0\")");

        should_eq!(config: "a" as String = "Ok(\"0\")");
        should_eq!(config: "b" as String = "Err(ConfigRecursiveError(\"b\"))");
        should_eq!(config: "c" as String = "Ok(\"0\")");
        should_eq!(config: "d" as String = "Err(ConfigRecursiveNotFound(\"z\"))");
        should_eq!(config: "e" as String = "Ok(\"\")");
        should_eq!(config: "f" as String = "Ok(\"0\")");
        should_eq!(config: "g" as String = "Ok(\"a\")");
        should_eq!(config: "h" as String = "Ok(\"0\")");
        should_eq!(config: "i" as String = "Ok(\"${a}\")");
        should_eq!(config: "j" as String = "Ok(\"0\")");
        should_eq!(config: "k" as String = "Ok(\"0 0\")");
        should_eq!(config: "l" as String = "Ok(\"0\")");
        should_eq!(config: "m" as String = "Ok(\"hello\")");
        should_eq!(config: "n" as String = "Err(ConfigParseError(\"n\", \"$\"))");
        should_eq!(config: "o" as String = "Err(ConfigParseError(\"o\", \"\\\\\"))");
        should_eq!(config: "p" as String = "Err(ConfigParseError(\"p\", \"}\"))");
        should_eq!(config: "q" as String = "Err(ConfigParseError(\"q\", \"${\"))");
        should_eq!(config: "r" as String = "Ok(\"0suffix\")");
    }

    #[test]
    fn parse_bool_test() {
        let config = build_config();
        should_eq!(config: "a0" as bool = "Err(ConfigParseError(\"a0\", \"0\"))");

        should_eq!(config: "a" as bool = "Err(ConfigParseError(\"a\", \"0\"))");
        should_eq!(config: "b" as bool = "Err(ConfigRecursiveError(\"b\"))");
        should_eq!(config: "c" as bool = "Err(ConfigParseError(\"c\", \"0\"))");
        should_eq!(config: "d" as bool = "Err(ConfigRecursiveNotFound(\"z\"))");
        should_eq!(config: "e" as bool = "Err(ConfigNotFound(\"e\"))");
        should_eq!(config: "f" as bool = "Err(ConfigParseError(\"f\", \"0\"))");
        should_eq!(config: "g" as bool = "Err(ConfigParseError(\"g\", \"a\"))");
        should_eq!(config: "h" as bool = "Err(ConfigParseError(\"h\", \"0\"))");
        should_eq!(config: "i" as bool = "Err(ConfigParseError(\"i\", \"${a}\"))");
        should_eq!(config: "j" as bool = "Err(ConfigParseError(\"j\", \"0\"))");
        should_eq!(config: "k" as bool = "Err(ConfigParseError(\"k\", \"0 0\"))");
        should_eq!(config: "l" as bool = "Err(ConfigParseError(\"l\", \"0\"))");
        should_eq!(config: "m" as bool = "Err(ConfigParseError(\"m\", \"hello\"))");
        should_eq!(config: "n" as bool = "Err(ConfigParseError(\"n\", \"$\"))");
        should_eq!(config: "o" as bool = "Err(ConfigParseError(\"o\", \"\\\\\"))");
        should_eq!(config: "p" as bool = "Err(ConfigParseError(\"p\", \"}\"))");
        should_eq!(config: "q" as bool = "Err(ConfigParseError(\"q\", \"${\"))");
    }

    #[test]
    fn parse_u8_test() {
        let config = build_config();
        should_eq!(config: "a0" as u8 = "Ok(0)");

        should_eq!(config: "a" as u8 = "Ok(0)");
        should_eq!(config: "b" as u8 = "Err(ConfigRecursiveError(\"b\"))");
        should_eq!(config: "c" as u8 = "Ok(0)");
        should_eq!(config: "d" as u8 = "Err(ConfigRecursiveNotFound(\"z\"))");
        should_eq!(config: "e" as u8 = "Err(ConfigNotFound(\"e\"))");
        should_eq!(config: "f" as u8 = "Ok(0)");
        should_eq!(config: "g" as u8 = "Err(ConfigCause(KeyedCause { key: \"g\", cause: ParseIntError { kind: InvalidDigit } }))");
        should_eq!(config: "h" as u8 = "Ok(0)");
        should_eq!(config: "i" as u8 = "Err(ConfigCause(KeyedCause { key: \"i\", cause: ParseIntError { kind: InvalidDigit } }))");
        should_eq!(config: "j" as u8 = "Ok(0)");
        should_eq!(config: "k" as u8 = "Err(ConfigCause(KeyedCause { key: \"k\", cause: ParseIntError { kind: InvalidDigit } }))");
        should_eq!(config: "l" as u8 = "Ok(0)");
        should_eq!(config: "m" as u8 = "Err(ConfigCause(KeyedCause { key: \"m\", cause: ParseIntError { kind: InvalidDigit } }))");
        should_eq!(config: "n" as u8 = "Err(ConfigParseError(\"n\", \"$\"))");
        should_eq!(config: "o" as u8 = "Err(ConfigParseError(\"o\", \"\\\\\"))");
        should_eq!(config: "p" as u8 = "Err(ConfigParseError(\"p\", \"}\"))");
        should_eq!(config: "q" as u8 = "Err(ConfigParseError(\"q\", \"${\"))");
    }

    #[test]
    #[allow(deprecated)]
    fn get_test() {
        let config = build_config()
            .register_kv("k1")
            .set("key[0]", "xx")
            .finish()
            .unwrap()
            .register_kv("k2")
            .set("key[5]", "xx")
            .finish()
            .unwrap()
            .register_kv("k3")
            .set("key[3]", "xx")
            .finish()
            .unwrap();
        assert_eq!(1, config.get_or("a1", 1).unwrap());
        let v = config.get::<Vec<Option<String>>>("key").unwrap();
        assert_eq!(
            vec![
                Some("xx".to_string()),
                None,
                None,
                Some("xx".to_string()),
                None,
                Some("xx".to_string())
            ],
            v
        );
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn predefined_test() {
        let _config = Configuration::with_predefined().unwrap();
        let _conf2 = Configuration::with_predefined_builder().init().unwrap();
        println!("Total count = {}", _conf2.source.value.len());
        for v in _config.source_names() {
            println!("{}", v);
        }
        assert_eq!(_conf2.source.value.len(), _config.source.value.len());

        init_cargo_env!();
        let _conf3 = Configuration::with_predefined_builder()
            .set("key", "value")
            .set_prefix_env("XXX")
            .set_cargo_env(init_cargo_env())
            .init()
            .unwrap();

        let _conf3 = Configuration::with_predefined_builder()
            .set_dir("")
            .set_name("app")
            .set_profile("dev")
            .set_prefix_env("XXX")
            .set_cargo_env(init_cargo_env())
            .init()
            .unwrap();

        match Configuration::builder()
            .optional_file("/conf/no_extension")
            .build()
        {
            Err(ConfigError::ConfigFileNotSupported(_)) => {}
            _ => assert_eq!(true, false),
        }
        match Configuration::builder()
            .optional_file("/conf/app.not_exist")
            .build()
        {
            Err(ConfigError::ConfigFileNotSupported(_)) => {}
            _ => assert_eq!(true, false),
        }
    }

    #[test]
    fn configuration_refresh_tests() {
        let mut cfg = Configuration::new();
        // No loader registered, refresh should return false
        assert!(!cfg.refresh_ref().unwrap());
        assert!(!cfg.refresh().unwrap());
    }

    #[test]
    #[allow(deprecated)]
    fn manual_source_chain_finish() {
        let cfg = Configuration::new();
        let manual = cfg.register_kv("ms").set("k", "v");
        let cfg = manual.finish().unwrap();
        let got = cfg.get::<String>("k").unwrap();
        assert_eq!(got, "v".to_string());
    }

    #[cfg(cfg_rs_std)]
    use std::sync::Arc;
    #[cfg(cfg_rs_std)]
    use std::sync::atomic::{AtomicBool, Ordering};

    #[cfg(cfg_rs_std)]
    #[test]
    fn set_init_should_be_called() {
        let called = Arc::new(AtomicBool::new(false));
        let flag = called.clone();

        let builder =
            Configuration::with_predefined_builder().set_init(move |_cfg: &Configuration| {
                // Mark as called
                flag.store(true, Ordering::SeqCst);
                Ok(())
            });

        // init should succeed and call the closure
        let _ = builder.init().unwrap();
        assert!(called.load(Ordering::SeqCst));
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn set_init_error_propagates() {
        let builder = Configuration::with_predefined_builder().set_init(|_cfg: &Configuration| {
            Err(ConfigError::ConfigParseError(
                "init".to_string(),
                "err".to_string(),
            ))
        });

        // init should return the error produced in the closure
        assert!(builder.init().is_err());
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn app_config_default_and_parse() {
        // Construct a config with only the name field
        let src = HashSource::new("test")
            .set("app.name", "myapp")
            .set("app.dir", "/tmp")
            .set("app.profile", "dev");

        let refs = Refresher::new();
        let app_cfg = ConfigContext {
            key: CacheString::new().new_key(),
            source: &src,
            refs: &refs,
            ref_value_flag: false,
            policy: None,
            sink: None,
            warnings: None,
            reads: None,
            default: None,
            separator_equivalence: true,
        }
        .parse_config::<AppConfig>("app", None)
        .unwrap();

        assert_eq!(app_cfg.name, "myapp");
        assert_eq!(app_cfg.dir.as_deref(), Some("/tmp"));
        assert_eq!(app_cfg.profile.as_deref(), Some("dev"));

        // Test default values
        let src2 = HashSource::new("test");
        let refs2 = Refresher::new();
        let app_cfg = ConfigContext {
            key: CacheString::new().new_key(),
            source: &src2,
            refs: &refs2,
            ref_value_flag: false,
            policy: None,
            sink: None,
            warnings: None,
            reads: None,
            default: None,
            separator_equivalence: true,
        }
        .parse_config::<AppConfig>("app", None)
        .unwrap();

        assert_eq!(app_cfg.name, "app");
        assert_eq!(app_cfg.dir, None);
        assert_eq!(app_cfg.profile, None);
    }
}

#[cfg(test)]
mod builder_test {
    use super::*;

    #[test]
    fn builder_values_and_sources_keep_order() {
        let config = Configuration::builder()
            .set("k", "from-values")
            .source(HashSource::new("source").set("k", "from-source"))
            .build()
            .unwrap();
        assert_eq!(config.get::<String>("k").unwrap(), "from-values");

        let config = Configuration::builder()
            .source(HashSource::new("source").set("k", "from-source"))
            .set("k", "from-values")
            .build()
            .unwrap();
        assert_eq!(config.get::<String>("k").unwrap(), "from-source");
    }

    #[test]
    fn builder_values_are_collected_into_one_source() {
        let config = Configuration::builder()
            .values([("a", "1"), ("b", "2")])
            .set("c", "3")
            .build()
            .unwrap();
        assert_eq!(config.get::<String>("a").unwrap(), "1");
        assert_eq!(config.get::<String>("b").unwrap(), "2");
        assert_eq!(config.get::<String>("c").unwrap(), "3");
    }

    #[cfg(feature = "toml")]
    #[cfg(cfg_rs_std)]
    #[test]
    fn builder_defers_file_errors() {
        let path = "target/__cfg_rs_builder_missing.toml";
        let result = Configuration::builder().file(path).build();
        match result {
            Err(ConfigError::ConfigFileNotExists(p)) => {
                assert_eq!(p.as_path(), std::path::Path::new(path));
            }
            Err(err) => panic!("unexpected error: {:?}", err),
            Ok(_) => panic!("expected a missing file error"),
        }

        assert!(Configuration::builder().optional_file(path).build().is_ok());
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;

    struct KeySpy(String);

    impl FromConfig for KeySpy {
        fn from_config(
            context: &mut ConfigContext<'_>,
            _: Option<ConfigValue<'_>>,
        ) -> Result<Self, ConfigError> {
            Ok(KeySpy(context.current_key()))
        }
    }

    #[test]
    fn placeholder_edge_cases() {
        let config = Configuration::builder()
            .set("a", "A")
            .set("unterminated", "${a")
            .set("stray_close", "a}")
            .set("extra_close", "${a}}")
            .set("escaped", "\\${a\\}")
            .set("escaped_backslash", "\\\\")
            .set("empty_key", "${}")
            .set("colon_default", "${missing:b:c}")
            .set("nested_default", "${missing:${missing2:fallback}}")
            .set("literal", "${a}suffix")
            .build()
            .unwrap();

        assert_eq!(config.get::<String>("a").unwrap(), "A");
        assert!(matches!(
            config.get::<String>("unterminated"),
            Err(ConfigError::ConfigParseError(_, _))
        ));
        assert!(matches!(
            config.get::<String>("stray_close"),
            Err(ConfigError::ConfigParseError(_, _))
        ));
        assert!(matches!(
            config.get::<String>("extra_close"),
            Err(ConfigError::ConfigParseError(_, _))
        ));
        assert!(config.get::<String>("empty_key").is_err());
        assert_eq!(config.get::<String>("escaped").unwrap(), "${a}");
        assert_eq!(config.get::<String>("escaped_backslash").unwrap(), "\\");
        assert_eq!(config.get::<String>("colon_default").unwrap(), "b:c");
        assert_eq!(config.get::<String>("nested_default").unwrap(), "fallback");
        assert_eq!(config.get::<String>("literal").unwrap(), "Asuffix");
    }

    #[test]
    fn owned_string_values_support_placeholders() {
        let config = Configuration::builder()
            .set("base", String::from("root"))
            .set("derived", String::from("${base}/path"))
            .set("plain", String::from("text"))
            .build()
            .unwrap();

        assert_eq!(config.get::<String>("derived").unwrap(), "root/path");
        assert_eq!(config.get::<String>("plain").unwrap(), "text");
    }

    #[test]
    fn placeholder_cycles_are_detected() {
        let config = Configuration::builder()
            .set("self_ref", "${self_ref}")
            .set("x", "${y}")
            .set("y", "${x}")
            .build()
            .unwrap();

        assert!(matches!(
            config.get::<String>("self_ref"),
            Err(ConfigError::ConfigRecursiveError(_))
        ));
        assert!(matches!(
            config.get::<String>("x"),
            Err(ConfigError::ConfigRecursiveError(_))
        ));
    }

    #[test]
    fn parse_config_prefers_source_values_over_defaults() {
        let source = HashSource::new("test").set("key", 1);
        let refs = Refresher::new();
        let mut cache = CacheString::new();
        let mut context = ConfigContext {
            key: cache.new_key(),
            source: &source,
            refs: &refs,
            ref_value_flag: false,
            policy: None,
            sink: None,
            warnings: None,
            reads: None,
            default: None,
            separator_equivalence: true,
        };

        assert_eq!(
            context
                .parse_config::<u8>("key", Some(ConfigValue::Int(9)))
                .unwrap(),
            1
        );
        assert_eq!(
            context
                .parse_config::<u8>("missing", Some(ConfigValue::Int(9)))
                .unwrap(),
            9
        );
        assert_eq!(context.current_key(), "");
    }

    #[test]
    fn get_reports_type_mismatch_and_missing_keys() {
        let config = Configuration::builder().set("n", 1).build().unwrap();

        match config.get::<bool>("n") {
            Err(ConfigError::ConfigTypeMismatch(key, actual, expected)) => {
                assert_eq!(key, "n");
                assert_eq!(actual, "Integer");
                assert_eq!(expected, "bool");
            }
            other => panic!("unexpected result: {:?}", other),
        }

        match config.get::<u8>("missing") {
            Err(ConfigError::ConfigNotFound(key)) => assert_eq!(key, "missing"),
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn get_or_falls_back_for_missing_and_empty_values() {
        let config = Configuration::builder()
            .set("present", "5")
            .set("empty", "")
            .set("invalid", "abc")
            .build()
            .unwrap();

        assert_eq!(config.get_or("missing", 7u8).unwrap(), 7);
        assert_eq!(config.get_or("empty", 7u8).unwrap(), 7);
        assert_eq!(config.get_or("present", 7u8).unwrap(), 5);
        assert!(config.get_or("invalid", 7u8).is_err());
    }

    #[test]
    fn current_key_reports_the_key_being_parsed() {
        let config = Configuration::builder().set("a.b", "x").build().unwrap();
        let spy: KeySpy = config.get("a.b").unwrap();
        assert_eq!(spy.0, "a.b");
    }

    #[test]
    fn nested_keys_are_normalized() {
        let config = Configuration::builder().set("a.b.c", "5").build().unwrap();
        assert_eq!(config.get::<u8>("a.b.c").unwrap(), 5);
        assert_eq!(config.get::<u8>("a[b].c").unwrap(), 5);
        match config.get::<u8>("a.b.missing") {
            Err(ConfigError::ConfigNotFound(key)) => assert_eq!(key, "a.b.missing"),
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn builder_values_are_first_write_wins() {
        let config = Configuration::builder()
            .set("k", "first")
            .set("k", "second")
            .build()
            .unwrap();
        assert_eq!(config.get::<String>("k").unwrap(), "first");
    }

    #[test]
    fn source_limit_is_enforced() {
        let mut builder = Configuration::builder();
        for i in 0..64 {
            builder = builder.source(HashSource::new(format!("s{i}")));
        }
        let config = builder.build().unwrap();
        assert_eq!(config.source_names().len(), 64);

        let mut builder = Configuration::builder();
        for i in 0..65 {
            builder = builder.source(HashSource::new(format!("s{i}")));
        }
        match builder.build() {
            Err(ConfigError::TooManyInstances(64)) => {}
            Ok(_) => panic!("expected too many instances"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
    }

    #[cfg(feature = "toml")]
    #[cfg(cfg_rs_std)]
    #[test]
    fn builder_keeps_the_first_error() {
        let path = "target/__cfg_rs_first_error.toml";
        let _ = std::fs::remove_file(path);
        let result = Configuration::builder()
            .file(path)
            .set("k", "v")
            .source(HashSource::new("late"))
            .build();
        match result {
            Err(ConfigError::ConfigFileNotExists(missing)) => {
                assert_eq!(missing.as_path(), std::path::Path::new(path));
            }
            Ok(_) => panic!("expected a missing file error"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn source_names_follow_registration_order() {
        let empty = Configuration::new();
        assert!(empty.source_names().is_empty());

        let config = Configuration::builder()
            .source(HashSource::new("one"))
            .source(HashSource::new("two"))
            .build()
            .unwrap();
        assert_eq!(config.source_names(), vec!["one", "two"]);

        let default = Configuration::default();
        assert!(default.source_names().is_empty());
    }

    #[cfg(cfg_rs_std)]
    #[test]
    fn builder_env_registers_prefixed_variables() {
        unsafe { std::env::set_var("CFGRSCONFBUILDER_PORT", "8080") };
        let config = Configuration::builder()
            .env("cfgrsconfbuilder")
            .build()
            .unwrap();
        assert_eq!(config.get::<u16>("port").unwrap(), 8080);
    }

    #[cfg(feature = "rand")]
    #[test]
    fn builder_random_registers_the_random_source() {
        let config = Configuration::builder().random().build().unwrap();
        assert!(config.get::<u8>("random.u8").is_ok());
        assert_eq!(config.source_names(), vec!["random_generator"]);
    }

    #[allow(deprecated)]
    #[cfg(cfg_rs_std)]
    #[test]
    fn deprecated_register_source_and_prefix_env_still_work() {
        unsafe { std::env::set_var("CFGRSDEPRECATED_KEY", "v") };

        let config = Configuration::new()
            .register_source(HashSource::new("custom").set("k", "custom"))
            .unwrap()
            .register_prefix_env("cfgrsdeprecated")
            .unwrap();
        assert_eq!(config.get::<String>("k").unwrap(), "custom");
        assert_eq!(config.get::<String>("key").unwrap(), "v");
    }

    #[cfg(feature = "toml")]
    #[allow(deprecated)]
    #[cfg(cfg_rs_std)]
    #[test]
    fn deprecated_register_file_loads_configuration() {
        let path = "target/__cfg_rs_deprecated_register.toml";
        std::fs::write(path, "k = \"v\"\n").unwrap();
        let config = Configuration::new().register_file(path, true).unwrap();
        assert_eq!(config.get::<String>("k").unwrap(), "v");
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(feature = "rand")]
    #[allow(deprecated)]
    #[test]
    fn deprecated_register_random_adds_the_source() {
        let config = Configuration::new().register_random().unwrap();
        assert_eq!(config.source_names(), vec!["random_generator"]);
        assert!(config.get::<u8>("random.u8").is_ok());
    }

    #[cfg(feature = "toml")]
    #[cfg(cfg_rs_std)]
    #[test]
    fn predefined_profile_file_overrides_the_base_file() {
        let dir = "target/predefined_layering";
        std::fs::create_dir_all(dir).unwrap();
        let base = format!("{dir}/app.toml");
        let profile = format!("{dir}/app-dev.toml");
        std::fs::write(&base, "hello = \"base\"\n").unwrap();
        std::fs::write(&profile, "hello = \"profile\"\n").unwrap();

        let config = Configuration::with_predefined_builder()
            .set_dir(dir)
            .set_name("app")
            .set_profile("dev")
            .set_prefix_env("CFGRSPREDEF")
            .init()
            .unwrap();

        assert_eq!(config.get::<String>("hello").unwrap(), "profile");
        assert_eq!(config.get::<String>("app.name").unwrap(), "app");
        assert_eq!(config.get::<String>("app.profile").unwrap(), "dev");
        assert_eq!(config.get::<String>("app.dir").unwrap(), dir);

        std::fs::remove_file(base).unwrap();
        std::fs::remove_file(profile).unwrap();
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod derive_test {
    use super::*;
    use crate::test::TestConfigExt;
    #[derive(FromConfig, Debug, PartialEq, Eq)]
    #[config(prefix = "app", crate = "crate")]
    pub(crate) struct ConfigObject {
        hello: String,
        option: Option<String>,
        list: Vec<String>,
        count: u8,
        #[config(name = "count")]
        count_rename: u8,
        #[config(default = 3)]
        def: u8,
    }

    #[test]
    fn derive_test() {
        let config = HashSource::new("test")
            .set("app.hello", "world")
            .set("app.count", "1")
            .set("app.count_rename", "2")
            .new_config();
        let object: ConfigObject = config.get("app").unwrap();
        assert_eq!("world", object.hello);
        assert_eq!(None, object.option);
        let v: Vec<String> = vec![];
        assert_eq!(v, object.list);
        assert_eq!(1, object.count);
        assert_eq!(1, object.count_rename);
        assert_eq!(3, object.def);
        let object2: ConfigObject = config.get_predefined().unwrap();
        assert_eq!(object, object2);
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod cache_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    };

    use super::*;
    use crate::source::ConfigSourceBuilder;

    struct TestSource {
        loads: Arc<AtomicUsize>,
        refresh_flag: Arc<AtomicBool>,
        value: Arc<AtomicI64>,
        allow_refresh: bool,
        fail_load: bool,
        fail_refreshable: bool,
    }

    impl TestSource {
        fn new() -> (Self, Arc<AtomicUsize>, Arc<AtomicBool>, Arc<AtomicI64>) {
            let loads = Arc::new(AtomicUsize::new(0));
            let refresh_flag = Arc::new(AtomicBool::new(false));
            let value = Arc::new(AtomicI64::new(1));
            (
                Self {
                    loads: loads.clone(),
                    refresh_flag: refresh_flag.clone(),
                    value: value.clone(),
                    allow_refresh: true,
                    fail_load: false,
                    fail_refreshable: false,
                },
                loads,
                refresh_flag,
                value,
            )
        }
    }

    impl ConfigSource for TestSource {
        fn name(&self) -> &str {
            "origin"
        }

        fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            if self.fail_load {
                return Err(ConfigError::ConfigParseError(
                    "origin".to_string(),
                    "load failed".to_string(),
                ));
            }
            builder.set("key", self.value.load(Ordering::SeqCst));
            Ok(())
        }

        fn allow_refresh(&self) -> bool {
            self.allow_refresh
        }

        fn refreshable(&self) -> Result<bool, ConfigError> {
            if self.fail_refreshable {
                return Err(ConfigError::ConfigParseError(
                    "origin".to_string(),
                    "refresh failed".to_string(),
                ));
            }
            Ok(self.refresh_flag.swap(false, Ordering::SeqCst))
        }
    }

    fn value_of<'a>(source: &'a HashSource, key: &str) -> Option<ConfigValue<'a>> {
        let mut cache = CacheString::new();
        let mut cache_key = cache.new_key();
        cache_key.push(key);
        source.get_value(&cache_key, true)
    }

    fn load_into(source: &CacheConfigSource<TestSource>) -> HashSource {
        let mut target = HashSource::new("target");
        {
            let mut builder = target.prefixed();
            source.load(&mut builder).unwrap();
        }
        target
    }

    #[test]
    fn load_caches_origin_between_calls() {
        let (origin, loads, _, _) = TestSource::new();
        let source = CacheConfigSource::new(origin);

        let first = load_into(&source);
        let second = load_into(&source);

        assert_eq!(loads.load(Ordering::SeqCst), 1);
        for target in [&first, &second] {
            match value_of(target, "key") {
                Some(ConfigValue::Int(1)) => {}
                other => panic!("unexpected value: {:?}", other),
            }
        }
        assert_eq!(source.name(), "origin");
    }

    #[test]
    fn builder_values_survive_refresh() {
        let (origin, _, refresh_flag, _) = TestSource::new();
        let mut config = Configuration::builder()
            .set("k", "v")
            .source(origin)
            .build()
            .unwrap();

        refresh_flag.store(true, Ordering::SeqCst);
        assert!(config.refresh().unwrap());
        assert_eq!(config.get::<String>("k").unwrap(), "v");
    }

    #[test]
    fn refreshable_is_false_when_origin_disallows_refresh() {
        let (mut origin, _, refresh_flag, _) = TestSource::new();
        origin.allow_refresh = false;
        let source = CacheConfigSource::new(origin);

        refresh_flag.store(true, Ordering::SeqCst);
        assert!(!source.refreshable().unwrap());
        // The flag must stay untouched: the origin is never consulted.
        assert!(refresh_flag.load(Ordering::SeqCst));
    }

    #[test]
    fn refreshable_marks_cache_for_a_single_reload() {
        let (origin, loads, refresh_flag, value) = TestSource::new();
        let source = CacheConfigSource::new(origin);

        load_into(&source);
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(!source.refreshable().unwrap());
        load_into(&source);
        assert_eq!(loads.load(Ordering::SeqCst), 1, "cached load");

        value.store(2, Ordering::SeqCst);
        refresh_flag.store(true, Ordering::SeqCst);
        assert!(source.refreshable().unwrap());

        let reloaded = load_into(&source);
        assert_eq!(loads.load(Ordering::SeqCst), 2, "refresh reloads origin");
        match value_of(&reloaded, "key") {
            Some(ConfigValue::Int(2)) => {}
            other => panic!("unexpected value: {:?}", other),
        }

        refresh_flag.store(false, Ordering::SeqCst);
        load_into(&source);
        assert_eq!(loads.load(Ordering::SeqCst), 2, "cache is reused again");
    }

    #[test]
    fn refreshable_error_is_propagated() {
        let (mut origin, loads, _, _) = TestSource::new();
        origin.fail_refreshable = true;
        let source = CacheConfigSource::new(origin);

        match source.refreshable() {
            Err(ConfigError::ConfigParseError(key, message)) => {
                assert_eq!(key, "origin");
                assert_eq!(message, "refresh failed");
            }
            other => panic!("unexpected result: {:?}", other),
        }
        assert_eq!(loads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn load_error_is_propagated_and_not_cached() {
        let (mut origin, loads, _, _) = TestSource::new();
        origin.fail_load = true;
        let source = CacheConfigSource::new(origin);

        for _ in 0..2 {
            let mut target = HashSource::new("target");
            let mut builder = target.prefixed();
            match source.load(&mut builder) {
                Err(ConfigError::ConfigParseError(key, _)) => assert_eq!(key, "origin"),
                other => panic!("unexpected result: {:?}", other),
            }
        }
        assert_eq!(loads.load(Ordering::SeqCst), 2, "failed loads are retried");
    }

    #[test]
    fn load_reports_new_values_to_builder_count() {
        let (origin, _, _, _) = TestSource::new();
        let source = CacheConfigSource::new(origin);

        let mut target = HashSource::new("target");
        let mut builder = target.prefixed();
        source.load(&mut builder).unwrap();
        assert_eq!(builder.count(), 1);
        source.load(&mut builder).unwrap();
        assert_eq!(builder.count(), 2, "cached loads still insert values");
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod refresher_tests {
    use super::*;
    use crate::err::ConfigLock;

    #[test]
    fn refresher_try_lock_conflict_returns_error() {
        let refresher = Refresher::new();
        let _guard = refresher.refs.lock_c().unwrap();

        let err = refresher
            .push(|_: &HashSource, _: &Refresher| Ok(()))
            .unwrap_err();
        match err {
            ConfigError::RefValueRecursiveError => {}
            other => panic!("unexpected error: {:?}", other),
        }
    }
}
