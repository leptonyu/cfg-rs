use crate::configuration::HashSource;
use crate::source::ConfigSource;
use crate::*;

pub(crate) trait TestConfigExt: ConfigSource + Sized + 'static {
    fn new_config(self) -> Configuration {
        Configuration::builder().source(self).build().unwrap()
    }
}

impl<C: ConfigSource + 'static> TestConfigExt for C {}

/// Fixtures that need `std` collections and the predefined stack.
#[cfg(cfg_rs_std)]
pub(crate) mod source_suite {
    use super::*;
    use std::collections::{BTreeMap, HashMap};

    type R<V> = Result<V, ConfigError>;

    #[derive(Debug, FromConfig)]
    #[config(crate = "crate")]
    struct ConfigSuit {
        #[config(name = "val")]
        int: IntSuit,
        arr: Vec<String>,
        brr: Vec<Vec<String>>,
        #[config(name = "val")]
        map: HashMap<String, usize>,
        #[config(name = "val")]
        bmap: BTreeMap<String, usize>,
        #[config(name = "map")]
        bap: HashMap<String, Vec<bool>>,
        crr: Vec<FloatSuit>,
        err: R<u8>,
    }
    #[derive(Debug, FromConfig)]
    #[config(crate = "crate")]
    struct FloatSuit {
        v1: f32,
        v2: f64,
    }

    #[derive(Debug, FromConfig)]
    #[config(crate = "crate")]
    struct IntSuit {
        v1: u8,
        v2: u16,
        v3: u32,
    }

    #[allow(dead_code)]
    pub(crate) fn source_test_suit(src: impl ConfigSource + 'static) -> Result<(), ConfigError> {
        let config = src.new_config();
        let v: ConfigSuit = config.get("suit")?;
        assert_eq!(vec!["a0", "a1", "a2"], v.arr);
        assert_eq!(Some(&vec![true]), v.bap.get("b1"));
        assert_eq!(Some(&vec![true, false]), v.bap.get("b2"));
        let brr = vec!["b00"];
        assert_eq!(vec![brr], v.brr);
        for i in 1..=3 {
            assert_eq!(Some(&i), v.map.get(&format!("v{}", i)));
            assert_eq!(Some(&i), v.bmap.get(&format!("v{}", i)));
        }
        assert_eq!(1, v.int.v1);
        assert_eq!(2, v.int.v2);
        assert_eq!(3, v.int.v3);

        assert_eq!(1, v.crr.len());
        let crr = &v.crr[0];
        assert_eq!(1.0, crr.v1);
        assert_eq!(2.0, crr.v2);
        assert!(v.err.is_err());
        Ok(())
    }

    #[test]
    fn in_memory_test() {
        source_test_suit(
            HashSource::new("test")
                .set("suit.val.v1", "1")
                .set("suit.val.v2", "2")
                .set("suit.val.v3", "3")
                .set("suit.arr[0]", "a0")
                .set("suit.arr[1]", "a1")
                .set("suit.arr[2]", "a2")
                .set("suit.map.b1[0]", "true")
                .set("suit.map.b2[0]", "true")
                .set("suit.map.b2[1]", "false")
                .set("suit.crr[0].v1", "1.0")
                .set("suit.crr[0].v2", "2.0")
                .set("suit.brr[0][0]", "b00"),
        )
        .unwrap();
    }
}

/// Validation fixtures and their tests; `PathBuf` keeps them `std`-only.
#[cfg(cfg_rs_std)]
mod validate_suite {
    use super::*;
    use std::path::PathBuf;

    #[allow(dead_code)]
    #[derive(Debug, FromConfig)]
    #[config(crate = "crate", prefix = "validate")]
    struct ValidateCfg {
        #[validate(range(min = 1, max = 3), message = "port must be between 1 and 3")]
        port: u8,
        #[validate(length(min = 1, max = 5))]
        name: String,
        #[validate(not_empty)]
        alias: String,
        #[validate(length(min = 1, max = 2))]
        tags: Vec<String>,
        #[validate(length(min = 1, max = 10))]
        path: PathBuf,
        #[validate(custom = check_threads)]
        threads: usize,
        #[validate(length(min = 1, max = 3))]
        optional: Option<String>,
        #[cfg(feature = "regex")]
        #[validate(regex = "^u[a-z]+$")]
        user: String,
        #[cfg(feature = "regex")]
        #[validate(regex = "^[^@\\s]+@[^@\\s]+\\.[^@\\s]+$")]
        email: String,
    }

    fn check_threads(v: &usize) -> Result<(), String> {
        if *v == 0 {
            return Err("threads must be > 0".to_string());
        }
        Ok(())
    }

    #[test]
    fn validate_annotations_happy_path() {
        let config = HashSource::new("validate")
            .set("validate.port", "2")
            .set("validate.name", "rust")
            .set("validate.alias", "rs")
            .set("validate.tags[0]", "a")
            .set("validate.path", "/tmp")
            .set("validate.threads", "2")
            .set("validate.user", "user")
            .set("validate.email", "user@example.com")
            .set("validate.optional", "opt")
            .new_config();

        let cfg: ValidateCfg = config.get_predefined().unwrap();
        assert_eq!(cfg.port, 2);
        assert_eq!(cfg.name, "rust");
        assert_eq!(cfg.tags.len(), 1);
        assert_eq!(cfg.threads, 2);
    }

    #[test]
    fn validate_annotations_custom_error() {
        let config = HashSource::new("validate")
            .set("validate.port", "2")
            .set("validate.name", "rust")
            .set("validate.alias", "rs")
            .set("validate.tags[0]", "a")
            .set("validate.path", "/tmp")
            .set("validate.threads", "0")
            .set("validate.user", "user")
            .set("validate.email", "user@example.com")
            .new_config();

        let err = config.get_predefined::<ValidateCfg>().unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, _) => assert_eq!(key, "validate.threads"),
            _ => panic!("unexpected error: {:?}", err),
        }
    }

    #[cfg(feature = "regex")]
    #[test]
    fn validate_annotations_regex_email_error() {
        let config = HashSource::new("validate")
            .set("validate.port", "2")
            .set("validate.name", "rust")
            .set("validate.alias", "rs")
            .set("validate.tags[0]", "a")
            .set("validate.path", "/tmp")
            .set("validate.threads", "2")
            .set("validate.user", "BAD")
            .set("validate.email", "not-an-email")
            .new_config();

        let err = config.get_predefined::<ValidateCfg>().unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, _) => assert_eq!(key, "validate.user"),
            _ => panic!("unexpected error: {:?}", err),
        }
    }

    #[test]
    fn validate_annotations_not_empty_error() {
        let config = HashSource::new("validate")
            .set("validate.port", "2")
            .set("validate.name", "rust")
            .set("validate.alias", "")
            .set("validate.tags[0]", "a")
            .set("validate.path", "/tmp")
            .set("validate.threads", "2")
            .set("validate.user", "user")
            .set("validate.email", "user@example.com")
            .new_config();

        let err = config.get_predefined::<ValidateCfg>().unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, _) => assert_eq!(key, "validate.alias"),
            _ => panic!("unexpected error: {:?}", err),
        }
    }
}

#[derive(Debug, FromConfig)]
#[config(crate = "crate")]
#[allow(dead_code)]
struct MultiRuleValidation {
    #[validate(length(min = 0, max = 4), not_empty, message = "empty")]
    name: String,
}

#[test]
fn test_validate_multiple_rules_in_one_attribute() {
    let err = from_map::<MultiRuleValidation, _, _, _>([("name", "")], "")
        .expect_err("expected validation failure");
    match err {
        ConfigError::ConfigParseError(field, message) => {
            assert_eq!(field, "name");
            assert_eq!(message, "empty");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

/// `ConfigUnwrap` fixtures and their tests.
#[cfg(cfg_rs_std)]
mod unwrap_suite {
    use super::*;
    use std::collections::{BTreeMap, HashMap};

    /// Wrapper that rejects empty strings.
    #[derive(Debug, PartialEq, Eq)]
    struct Secret(String);

    impl FromConfig for Secret {
        fn from_config(
            context: &mut ConfigContext<'_>,
            value: Option<ConfigValue<'_>>,
        ) -> Result<Self, ConfigError> {
            let value = <String as FromConfig>::from_config(context, value)?;
            if value.is_empty() {
                return Err(ConfigError::ConfigParseError(
                    context.current_key(),
                    "secret must not be empty".to_string(),
                ));
            }
            Ok(Secret(value))
        }
    }

    impl ConfigUnwrap for Secret {
        type Inner = String;

        fn into_inner(self) -> String {
            self.0
        }
    }

    /// Wrapper that rejects zero.
    #[derive(Debug, PartialEq, Eq)]
    struct Port(u16);

    impl FromConfig for Port {
        fn from_config(
            context: &mut ConfigContext<'_>,
            value: Option<ConfigValue<'_>>,
        ) -> Result<Self, ConfigError> {
            let value = <u16 as FromConfig>::from_config(context, value)?;
            if value == 0 {
                return Err(ConfigError::ConfigParseError(
                    context.current_key(),
                    "port must be greater than zero".to_string(),
                ));
            }
            Ok(Port(value))
        }
    }

    impl ConfigUnwrap for Port {
        type Inner = u16;

        fn into_inner(self) -> u16 {
            self.0
        }
    }

    #[derive(Debug, PartialEq, Eq, FromConfig)]
    #[config(crate = "crate", prefix = "wrap")]
    struct WrappedCfg {
        #[config(as_type = "Secret")]
        #[validate(length(min = 3, max = 8))]
        password: String,
        #[config(as_type = "Port", default = 8080)]
        port: u16,
        #[config(as_type = "Option<Secret>")]
        token: Option<String>,
        #[config(as_type = "Option<Port>", default = 9090)]
        opt_port: Option<u16>,
        #[config(as_type = "Vec<Port>")]
        ports: Vec<u16>,
        #[config(as_type = "ConfigFromStr<std::net::SocketAddr>")]
        listen: std::net::SocketAddr,
        #[config(as_type = "HashMap<String, Port>")]
        limits: HashMap<String, u16>,
        #[config(as_type = "BTreeMap<String, Port>")]
        limits_sorted: BTreeMap<String, u16>,
    }

    #[test]
    fn wrapper_unwrap_happy_path() {
        let config = HashSource::new("wrap")
            .set("wrap.password", "s3cret")
            .set("wrap.token", "tok")
            .set("wrap.ports[0]", "1")
            .set("wrap.ports[1]", "2")
            .set("wrap.listen", "127.0.0.1:8080")
            .set("wrap.limits.a", "10")
            .set("wrap.limits_sorted.b", "20")
            .new_config();

        let cfg: WrappedCfg = config.get_predefined().unwrap();
        assert_eq!(cfg.password, "s3cret");
        assert_eq!(cfg.port, 8080);
        assert_eq!(cfg.token, Some("tok".to_string()));
        assert_eq!(cfg.opt_port, Some(9090));
        assert_eq!(cfg.ports, vec![1, 2]);
        assert_eq!(cfg.listen, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(cfg.limits.get("a"), Some(&10));
        assert_eq!(cfg.limits_sorted.get("b"), Some(&20));
    }

    #[test]
    fn wrapper_unwrap_defaults_and_optional() {
        let config = HashSource::new("wrap")
            .set("wrap.password", "s3cret")
            .set("wrap.ports[0]", "1")
            .set("wrap.listen", "127.0.0.1:8080")
            .new_config();

        let cfg: WrappedCfg = config.get_predefined().unwrap();
        assert_eq!(cfg.port, 8080, "default is parsed by the wrapper");
        assert_eq!(cfg.opt_port, Some(9090));
        assert_eq!(cfg.token, None);
        assert!(cfg.limits.is_empty());
    }

    #[test]
    fn wrapper_unwrap_from_static_map() {
        let cfg: WrappedCfg = from_static_map!(WrappedCfg, {
            "password" => "s3cret",
            "ports[0]" => "1",
            "listen" => "127.0.0.1:8080",
        });
        assert_eq!(cfg.password, "s3cret");
        assert_eq!(cfg.port, 8080);
        assert_eq!(cfg.ports, vec![1]);
    }

    #[test]
    fn wrapper_unwrap_rejects_invalid_values() {
        let base = || HashSource::new("wrap");

        let err = base()
            .set("wrap.password", "")
            .set("wrap.listen", "127.0.0.1:8080")
            .set("wrap.ports[0]", "1")
            .new_config()
            .get_predefined::<WrappedCfg>()
            .unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, message) => {
                assert_eq!(key, "wrap.password");
                assert_eq!(message, "secret must not be empty");
            }
            other => panic!("unexpected error: {:?}", other),
        }

        let err = base()
            .set("wrap.password", "s3cret")
            .set("wrap.port", "0")
            .set("wrap.listen", "127.0.0.1:8080")
            .set("wrap.ports[0]", "1")
            .new_config()
            .get_predefined::<WrappedCfg>()
            .unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, _) => assert_eq!(key, "wrap.port"),
            other => panic!("unexpected error: {:?}", other),
        }

        // An explicitly present invalid optional value is an error, not `None`.
        let err = base()
            .set("wrap.password", "s3cret")
            .set("wrap.token", "")
            .set("wrap.listen", "127.0.0.1:8080")
            .set("wrap.ports[0]", "1")
            .new_config()
            .get_predefined::<WrappedCfg>()
            .unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, _) => assert_eq!(key, "wrap.token"),
            other => panic!("unexpected error: {:?}", other),
        }

        let err = base()
            .set("wrap.password", "s3cret")
            .set("wrap.ports[0]", "1")
            .set("wrap.listen", "not-an-address")
            .new_config()
            .get_predefined::<WrappedCfg>()
            .unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, _) => assert_eq!(key, "wrap.listen"),
            ConfigError::ConfigCause(_) => {}
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn wrapper_validation_runs_on_inner_value() {
        let config = HashSource::new("wrap")
            .set("wrap.password", "ab")
            .set("wrap.ports[0]", "1")
            .set("wrap.listen", "127.0.0.1:8080")
            .new_config();

        let err = config.get_predefined::<WrappedCfg>().unwrap_err();
        match err {
            ConfigError::ConfigParseError(key, message) => {
                assert_eq!(key, "wrap.password");
                assert!(
                    message.contains("length"),
                    "unexpected message: {}",
                    message
                );
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }
}

#[derive(Debug, FromConfig)]
#[config(crate = "crate", prefix = "constraint")]
struct ConstraintCfg {
    #[validate(bytes(min = 2, max = 4))]
    text: String,
    #[validate(one_of = ["fast", "balanced", "slow"])]
    mode: String,
    #[validate(one_of = "single")]
    single: String,
    #[validate(size(min = "1kb", max = "1mb"))]
    cache: ByteSize,
    #[validate(length(min = 1, max = 4))]
    short: String,
}

fn constraint_config() -> Configuration {
    HashSource::new("constraint")
        .set("constraint.text", "é")
        .set("constraint.mode", "fast")
        .set("constraint.single", "single")
        .set("constraint.cache", "512kb")
        .set("constraint.short", "abc")
        .new_config()
}

fn constraint_error(config: Configuration) -> ConfigError {
    config
        .get_predefined::<ConstraintCfg>()
        .expect_err("expected validation failure")
}

#[test]
fn constraint_rules_happy_path() {
    let cfg: ConstraintCfg = constraint_config().get_predefined().unwrap();
    assert_eq!(cfg.text, "é");
    assert_eq!(cfg.mode, "fast");
    assert_eq!(cfg.single, "single");
    assert_eq!(cfg.cache.as_bytes(), 512 * 1024);
    assert_eq!(cfg.short, "abc");
}

#[test]
fn constraint_bytes_counts_encoded_bytes() {
    // "é" is two UTF-8 bytes but one character, so `bytes` passes while a
    // `length(min = 2)` rule would not.
    let cfg: ConstraintCfg = constraint_config().get_predefined().unwrap();
    assert_eq!(cfg.text, "é");
}

#[test]
fn constraint_rule_failures_include_rule_text() {
    let err = constraint_error(
        HashSource::new("constraint")
            .set("constraint.text", "abcde")
            .set("constraint.mode", "fast")
            .set("constraint.single", "single")
            .set("constraint.cache", "512kb")
            .set("constraint.short", "abc")
            .new_config(),
    );
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "constraint.text");
            assert!(message.contains("bytes("), "unexpected message: {message}");
        }
        other => panic!("unexpected error: {:?}", other),
    }

    let err = constraint_error(
        HashSource::new("constraint")
            .set("constraint.text", "ab")
            .set("constraint.mode", "turbo")
            .set("constraint.single", "single")
            .set("constraint.cache", "512kb")
            .set("constraint.short", "abc")
            .new_config(),
    );
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "constraint.mode");
            assert!(message.contains("one_of("), "unexpected message: {message}");
        }
        other => panic!("unexpected error: {:?}", other),
    }

    let err = constraint_error(
        HashSource::new("constraint")
            .set("constraint.text", "ab")
            .set("constraint.mode", "fast")
            .set("constraint.single", "single")
            .set("constraint.cache", "512kb")
            .set("constraint.short", "abcde")
            .new_config(),
    );
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "constraint.short");
            assert!(message.contains("length("), "unexpected message: {message}");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[test]
fn constraint_size_bounds_and_parse_error() {
    let err = constraint_error(
        HashSource::new("constraint")
            .set("constraint.text", "ab")
            .set("constraint.mode", "fast")
            .set("constraint.single", "single")
            .set("constraint.cache", "2mb")
            .set("constraint.short", "abc")
            .new_config(),
    );
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "constraint.cache");
            assert!(message.contains("size("), "unexpected message: {message}");
        }
        other => panic!("unexpected error: {:?}", other),
    }

    let err = constraint_error(
        HashSource::new("constraint")
            .set("constraint.text", "ab")
            .set("constraint.mode", "fast")
            .set("constraint.single", "single")
            .set("constraint.cache", "1xb")
            .set("constraint.short", "abc")
            .new_config(),
    );
    match err {
        ConfigError::ConfigParseError(key, _) => assert_eq!(key, "constraint.cache"),
        other => panic!("unexpected error: {:?}", other),
    }
}

#[derive(Debug, FromConfig)]
#[config(crate = "crate")]
#[validate(custom = check_window, message = "start must be <= end")]
struct WindowCfg {
    start: u64,
    end: u64,
}

fn check_window(cfg: &WindowCfg) -> Result<(), String> {
    if cfg.start > cfg.end {
        Err(format!("{} > {}", cfg.start, cfg.end))
    } else {
        Ok(())
    }
}

#[derive(Debug, FromConfig)]
#[config(crate = "crate")]
#[validate(custom = check_window_plain)]
struct WindowCfgPlain {
    start: u64,
    end: u64,
}

fn check_window_plain(cfg: &WindowCfgPlain) -> Result<(), String> {
    if cfg.start > cfg.end {
        Err("start must not exceed end".to_string())
    } else {
        Ok(())
    }
}

#[test]
fn struct_level_validation() {
    let cfg: WindowCfg = from_static_map!(WindowCfg, {
        "start" => "1",
        "end" => "2",
    });
    assert_eq!((cfg.start, cfg.end), (1, 2));

    let err = from_map::<WindowCfg, _, _, _>([("start", "3"), ("end", "2")], "")
        .expect_err("expected struct validation failure");
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "");
            assert_eq!(message, "start must be <= end");
        }
        other => panic!("unexpected error: {:?}", other),
    }

    let err = from_map::<WindowCfgPlain, _, _, _>([("start", "3"), ("end", "2")], "")
        .expect_err("expected struct validation failure");
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "");
            assert_eq!(message, "start must not exceed end");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[derive(Debug, PartialEq, Eq, FromConfig, ConfigUnwrap)]
#[config(crate = "crate")]
struct RawPort(u16);

#[derive(Debug, PartialEq, Eq, FromConfig)]
#[config(crate = "crate")]
struct RawPortCfg {
    #[config(as_type = "RawPort")]
    port: u16,
}

#[test]
fn derived_newtype_config_and_unwrap() {
    let cfg: RawPortCfg = from_static_map!(RawPortCfg, { "port" => "8080" });
    assert_eq!(cfg.port, 8080);
}

#[derive(Debug, PartialEq, Eq, ConfigUnwrap)]
#[config(crate = "crate")]
struct Trimmed {
    value: String,
}

impl FromConfig for Trimmed {
    fn from_config(
        context: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError> {
        let value = <String as FromConfig>::from_config(context, value)?;
        Ok(Trimmed {
            value: value.trim().to_string(),
        })
    }
}

#[derive(Debug, PartialEq, Eq, FromConfig)]
#[config(crate = "crate")]
struct TrimmedCfg {
    #[config(as_type = "Trimmed")]
    name: String,
}

#[test]
fn derived_named_single_field_unwrap() {
    let cfg: TrimmedCfg = from_static_map!(TrimmedCfg, { "name" => "  demo  " });
    assert_eq!(cfg.name, "demo");
}

#[derive(Debug, PartialEq, Eq, ConfigUnwrap)]
#[config(crate = "crate")]
struct Wrapper<T>(T);

impl<T: FromConfig> FromConfig for Wrapper<T> {
    fn from_config(
        context: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError> {
        Ok(Wrapper(T::from_config(context, value)?))
    }
}

#[derive(Debug, PartialEq, Eq, FromConfig)]
#[config(crate = "crate")]
struct GenericWrapperCfg {
    #[config(as_type = "Wrapper<u16>")]
    wrapped: u16,
}

#[test]
fn derived_generic_newtype_unwrap() {
    let cfg: GenericWrapperCfg = from_static_map!(GenericWrapperCfg, { "wrapped" => "42" });
    assert_eq!(cfg.wrapped, 42);
}

#[derive(Debug, FromConfig)]
#[config(crate = "crate")]
#[validate(custom = check_positive, message = "value must be positive")]
struct Positive(u64);

fn check_positive(value: &Positive) -> Result<(), String> {
    if value.0 == 0 {
        Err("zero is not positive".to_string())
    } else {
        Ok(())
    }
}

#[test]
fn tuple_struct_from_config_and_struct_validation() {
    let config = HashSource::new("positive")
        .set("positive", "5")
        .new_config();
    let value: Positive = config.get("positive").unwrap();
    assert_eq!(value.0, 5);

    let config = HashSource::new("positive")
        .set("positive", "0")
        .new_config();
    let err = config.get::<Positive>("positive").unwrap_err();
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "positive");
            assert_eq!(message, "value must be positive");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[derive(Debug, PartialEq, Eq, FromConfig, ConfigUnwrap)]
#[config(crate = "crate", prefix = "prefixed")]
struct PrefixedValue {
    value: String,
}

#[test]
fn unwrap_derive_ignores_other_config_keys() {
    let cfg: PrefixedValue = from_static_map!(PrefixedValue, { "value" => "demo" });
    assert_eq!(cfg.value, "demo");
}

#[derive(Debug, PartialEq, Eq, FromConfig)]
#[config(crate = "crate")]
struct ByteSizeUnwrapCfg {
    #[config(as_type = "ByteSize")]
    size: u64,
}

#[test]
fn byte_size_can_be_unwrapped() {
    let cfg: ByteSizeUnwrapCfg = from_static_map!(ByteSizeUnwrapCfg, { "size" => "2mb" });
    assert_eq!(cfg.size, 2 * 1024 * 1024);
}

#[derive(Debug, FromConfig)]
#[config(crate = "crate")]
struct ResultWrapperCfg {
    #[config(as_type = "Result<RawPort, ConfigError>")]
    port: Result<u16, ConfigError>,
}

#[test]
fn result_can_be_unwrapped() {
    let cfg: ResultWrapperCfg = from_static_map!(ResultWrapperCfg, { "port" => "8080" });
    assert_eq!(cfg.port.unwrap(), 8080);

    // A wrapper error is captured by the field instead of failing the load.
    let cfg: ResultWrapperCfg = from_static_map!(ResultWrapperCfg, { "port" => "nope" });
    assert!(cfg.port.is_err());
}
