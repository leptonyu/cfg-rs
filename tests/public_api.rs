//! Integration tests that compile against the crate like an external user.
//!
//! Unlike the unit tests, the derives here rely on the default `::cfg_rs` crate
//! path instead of the `#[config(crate = "crate")]` override, so these tests
//! cover the code path that real users compile.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};

use cfg_rs::*;

#[derive(Debug, PartialEq, Eq, FromConfig)]
struct BasicApp {
    #[config(default = "localhost")]
    host: String,
    #[config(default = 8080)]
    port: u16,
    #[config(name = "renamed")]
    value: u8,
}

#[test]
fn derive_defaults_and_renamed_fields() {
    let app: BasicApp = from_static_map!(BasicApp, { "renamed" => "7" });
    assert_eq!(
        app,
        BasicApp {
            host: "localhost".to_string(),
            port: 8080,
            value: 7,
        }
    );
}

#[derive(Debug, PartialEq, Eq, FromConfig)]
#[config(prefix = "cfg.app")]
struct PrefixedApp {
    port: u16,
}

#[test]
fn prefix_supports_get_and_get_predefined() {
    let config = Configuration::builder()
        .set("cfg.app.port", "9000")
        .build()
        .unwrap();

    let explicit: PrefixedApp = config.get("cfg.app").unwrap();
    let predefined: PrefixedApp = config.get_predefined().unwrap();
    assert_eq!(explicit, predefined);
    assert_eq!(explicit.port, 9000);
}

#[derive(Debug, FromConfig)]
struct LiteralDefaults {
    #[config(default = "s")]
    s: String,
    #[config(default = b"bs")]
    bs: String,
    #[config(default = b'X')]
    bch: String,
    #[config(default = 'Y')]
    ch: String,
    #[config(default = true)]
    bo: bool,
    #[config(default = 3)]
    n: u8,
    #[config(default = 3.5)]
    f: f32,
}

#[test]
fn literal_defaults_cover_all_literal_kinds() {
    let value: LiteralDefaults = from_map(Vec::<(&str, &str)>::new(), "").unwrap();
    assert_eq!(value.s, "s");
    assert_eq!(value.bs, "bs");
    assert_eq!(value.bch, "X");
    assert_eq!(value.ch, "Y");
    assert!(value.bo);
    assert_eq!(value.n, 3);
    assert!((value.f - 3.5).abs() < 1e-6);
}

#[derive(Debug, PartialEq, FromConfig)]
struct Service {
    #[config(default = 1)]
    replicas: u8,
    hosts: Vec<String>,
    limits: BTreeMap<String, u32>,
    label: Option<String>,
}

#[derive(Debug, PartialEq, FromConfig)]
struct Root {
    service: Service,
}

#[test]
fn nested_structs_collections_and_options() {
    let config = Configuration::builder()
        .set("service.replicas", "3")
        .set("service.hosts[0]", "a")
        .set("service.hosts[1]", "b")
        .set("service.limits.cpu", "2")
        .set("service.limits.memory", "4")
        .build()
        .unwrap();

    let root: Root = config.get("").unwrap();
    assert_eq!(root.service.replicas, 3);
    assert_eq!(root.service.hosts, vec!["a", "b"]);
    assert_eq!(root.service.limits.get("cpu"), Some(&2));
    assert_eq!(root.service.limits.get("memory"), Some(&4));
    assert_eq!(root.service.label, None);

    let service: Service = config.get("service").unwrap();
    assert_eq!(service, root.service);
}

#[derive(Debug, FromConfig)]
struct Validated {
    #[validate(range(min = 1, max = 10))]
    port: u8,
    #[validate(length(min = 2, max = 4), not_empty)]
    name: String,
    #[validate(one_of = ["fast", "slow"])]
    mode: String,
}

#[test]
fn validation_rules_accept_and_reject_values() {
    let value: Validated = from_static_map!(Validated, {
        "port" => "2",
        "name" => "rs",
        "mode" => "fast",
    });
    assert_eq!(value.port, 2);
    assert_eq!(value.name, "rs");
    assert_eq!(value.mode, "fast");

    let err =
        from_map::<Validated, _, _, _>([("port", "11"), ("name", "rs"), ("mode", "fast")], "")
            .unwrap_err();
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "port");
            assert!(message.contains("range("), "unexpected message: {message}");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[derive(Debug, PartialEq, Eq, FromConfig, ConfigUnwrap)]
struct Port(u16);

#[derive(Debug, PartialEq, Eq, FromConfig)]
struct Wrapped {
    #[config(as_type = "Port")]
    port: u16,
    #[config(as_type = "Option<Port>")]
    optional: Option<u16>,
}

#[test]
fn derive_unwrap_stores_the_inner_value() {
    let value: Wrapped = from_static_map!(Wrapped, {
        "port" => "8080",
        "optional" => "9090",
    });
    assert_eq!(
        value,
        Wrapped {
            port: 8080,
            optional: Some(9090),
        }
    );
}

#[derive(Debug, FromConfig)]
struct Sizes {
    #[config(default = "1kb")]
    cache: ByteSize,
    #[config(name = "max")]
    maximum: ByteSize,
}

#[test]
fn byte_size_defaults_and_values() {
    let value: Sizes = from_static_map!(Sizes, { "max" => "2mb" });
    assert_eq!(value.cache.as_bytes(), 1024);
    assert_eq!(value.maximum.as_bytes(), 2 * 1024 * 1024);
}

#[test]
fn builder_collects_values_and_reports_public_errors() {
    let config = Configuration::builder()
        .set("a.b", 5)
        .values([("c.d", "x"), ("e[0]", "y")])
        .build()
        .unwrap();

    assert_eq!(config.get::<u8>("a.b").unwrap(), 5);
    assert_eq!(config.get::<String>("c.d").unwrap(), "x");
    assert_eq!(config.get::<Vec<String>>("e").unwrap(), vec!["y"]);
    assert_eq!(config.get_or("missing", 7u8).unwrap(), 7);
    assert_eq!(config.source_names(), vec!["builder"]);

    let err = config.get::<u8>("missing").unwrap_err();
    assert!(
        err.to_string().contains("Configuration not found: missing"),
        "unexpected message: {err}"
    );
}

#[test]
fn placeholders_expand_from_other_keys() {
    let config = Configuration::builder()
        .set("app.name", "demo")
        .set("app.id", "${app.name}-1")
        .set("app.fallback", "${missing:${app.name}}")
        .build()
        .unwrap();

    assert_eq!(config.get::<String>("app.id").unwrap(), "demo-1");
    assert_eq!(config.get::<String>("app.fallback").unwrap(), "demo");
}

#[derive(Debug, PartialEq, FromConfig)]
struct Mapped {
    port: u16,
    hosts: HashMap<String, String>,
}

#[test]
fn from_map_scopes_keys_by_prefix() {
    let value: Mapped = from_map(
        [
            ("svc.port", "8080"),
            ("svc.hosts.a", "1.1.1.1"),
            ("svc.hosts.b", "2.2.2.2"),
        ],
        "svc",
    )
    .unwrap();

    assert_eq!(value.port, 8080);
    assert_eq!(value.hosts.get("a").map(String::as_str), Some("1.1.1.1"));
    assert_eq!(value.hosts.get("b").map(String::as_str), Some("2.2.2.2"));
}

#[cfg(feature = "toml")]
#[test]
fn loads_a_toml_file_by_extension() {
    let path = "target/integration_public_api.toml";
    std::fs::write(path, "port = 8080\n[hosts]\na = \"1.1.1.1\"\n").unwrap();

    let config = Configuration::builder().file(path).build().unwrap();
    assert_eq!(config.get::<u16>("port").unwrap(), 8080);
    assert_eq!(config.get::<String>("hosts.a").unwrap(), "1.1.1.1");

    std::fs::remove_file(path).unwrap();
}

#[cfg(feature = "rand")]
#[test]
fn random_values_can_be_registered() {
    let config = Configuration::builder().random().build().unwrap();
    assert!(config.get::<u64>("random.u64").is_ok());
}

#[cfg(feature = "regex")]
#[derive(Debug, FromConfig)]
struct Email {
    #[validate(regex = "^[^@\\s]+@[^@\\s]+\\.[^@\\s]+$")]
    value: String,
}

#[cfg(feature = "regex")]
#[test]
fn regex_validation_runs_after_parsing() {
    let ok: Email = from_static_map!(Email, { "value" => "user@example.com" });
    assert_eq!(ok.value, "user@example.com");

    let err = from_map::<Email, _, _, _>([("value", "not-an-email")], "").unwrap_err();
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "value");
            assert!(message.contains("regex("), "unexpected message: {message}");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[cfg(feature = "log")]
#[test]
fn log_levels_parse_from_strings() {
    let config = Configuration::builder()
        .set("log.level", "warn")
        .set("log.filter", "trace")
        .build()
        .unwrap();

    assert_eq!(
        config.get::<log::Level>("log.level").unwrap(),
        log::Level::Warn
    );
    assert_eq!(
        config.get::<log::LevelFilter>("log.filter").unwrap(),
        log::LevelFilter::Trace
    );
}

#[allow(dead_code)]
type PublicKey<'a> = cfg_rs::source::key::CacheKey<'a>;

#[allow(dead_code)]
type PublicBuilder<'a> = cfg_rs::source::ConfigSourceBuilder<'a>;

#[allow(dead_code)]
fn _public_adaptor<T: cfg_rs::source::ConfigSourceAdaptor>() {}

#[allow(dead_code)]
fn _public_parser<T: cfg_rs::source::ConfigSourceParser>() {}

#[allow(dead_code, deprecated)]
type PublicManual = cfg_rs::source::ManualSource;

#[test]
fn public_source_module_is_reachable() {
    struct Custom;

    impl cfg_rs::source::ConfigSource for Custom {
        fn name(&self) -> &str {
            "custom"
        }

        fn load(
            &self,
            builder: &mut cfg_rs::source::ConfigSourceBuilder<'_>,
        ) -> Result<(), ConfigError> {
            builder.set("loaded", "yes");
            Ok(())
        }
    }

    let config = Configuration::builder().source(Custom).build().unwrap();
    assert_eq!(config.source_names(), vec!["custom"]);
    assert_eq!(config.get::<String>("loaded").unwrap(), "yes");
}

#[cfg(feature = "toml")]
#[test]
fn inline_source_macro_is_usable_downstream() -> Result<(), ConfigError> {
    let source = inline_source!("../app.toml")?;
    let config = Configuration::builder().source(source).build()?;
    assert_eq!(config.get::<String>("hello.toml").unwrap(), "toml");
    Ok(())
}

#[test]
fn parses_command_line_arguments() {
    let config = Configuration::parse_args_from([
        "--app.port=8080",
        "--max-connections=8",
        "--verbose",
        "--name=",
    ])
    .unwrap();

    assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    assert_eq!(config.get::<usize>("max_connections").unwrap(), 8);
    assert!(config.get::<bool>("verbose").unwrap());
    assert_eq!(config.get::<String>("name").unwrap(), "");
}

#[test]
fn argument_source_follows_registration_order() {
    let args_first = Configuration::builder()
        .args_from(["--port=9000"])
        .set("port", "8000")
        .build()
        .unwrap();
    assert_eq!(args_first.get::<u16>("port").unwrap(), 9000);

    let set_first = Configuration::builder()
        .set("port", "8000")
        .args_from(["--port=9000"])
        .build()
        .unwrap();
    assert_eq!(set_first.get::<u16>("port").unwrap(), 8000);
}

#[test]
fn duplicate_command_line_options_are_rejected() {
    let error = match Configuration::builder()
        .args_from(["--app-port=1", "--app_port=2"])
        .build()
    {
        Ok(_) => panic!("expected a duplicate option error"),
        Err(error) => error,
    };

    match error {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "app_port");
            assert!(
                message.contains("duplicate"),
                "unexpected message: {message}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

struct PropertyArgs;

impl cfg_rs::source::args::ArgsParser for PropertyArgs {
    fn name(&self) -> &str {
        "property"
    }

    fn parse(
        &self,
        args: &[String],
        out: &mut cfg_rs::source::ConfigSourceBuilder<'_>,
    ) -> Result<(), ConfigError> {
        for arg in args {
            if let Some(spec) = arg.strip_prefix("--property=") {
                let (key, value) = spec.split_once('=').ok_or_else(|| {
                    ConfigError::ConfigParseError(spec.to_owned(), "expected KEY=VALUE".to_owned())
                })?;
                out.set(key, value.to_owned());
            }
        }
        Ok(())
    }
}

#[test]
fn custom_argument_parser_is_supported() {
    let config = Configuration::builder()
        .args_with(PropertyArgs, ["--property=app.port=9000"])
        .build()
        .unwrap();

    assert_eq!(config.get::<u16>("app.port").unwrap(), 9000);
    assert_eq!(config.source_names(), vec!["property"]);
}

#[test]
fn predefined_builder_registers_arguments_after_programmatic_values() {
    let config = Configuration::with_predefined_builder()
        .set("app.port", "8000")
        .args_from(["--app.port=9000"])
        .init()
        .unwrap();

    assert_eq!(config.get::<u16>("app.port").unwrap(), 8000);
    assert!(config.source_names().contains(&"args"));
}

// ---------------------------------------------------------------------------
// `#[config(embed)]` / `#[config(flatten)]`
// ---------------------------------------------------------------------------

#[derive(Debug, FromConfig, PartialEq)]
struct EmbedShared {
    port: u16,
    #[config(default = "localhost")]
    host: String,
}

#[derive(Debug, FromConfig, PartialEq)]
struct EmbedApp {
    #[config(embed)]
    shared: EmbedShared,
    name: String,
}

#[test]
fn embed_flattens_fields_into_the_parent_level() {
    let app: EmbedApp = from_static_map!(EmbedApp, {
        "port" => "8080",
        "name" => "demo",
    });
    assert_eq!(
        app,
        EmbedApp {
            shared: EmbedShared {
                port: 8080,
                host: "localhost".to_string(),
            },
            name: "demo".to_string(),
        }
    );

    // The old nested shape does not address the embedded fields: they no longer
    // live under `shared`.
    let err =
        from_map::<EmbedApp, _, _, _>([("shared.port", "8080"), ("name", "demo")], "").unwrap_err();
    assert!(matches!(err, ConfigError::ConfigNotFound(_)), "{err:?}");
}

#[derive(Debug, FromConfig)]
struct EmbedFlatAlias {
    #[config(flatten)]
    shared: EmbedShared,
}

#[derive(Debug, FromConfig, PartialEq)]
struct EmbedOptionalShared {
    label: Option<String>,
}

#[derive(Debug, FromConfig, PartialEq)]
struct EmbedOptionalApp {
    #[config(embed)]
    shared: EmbedOptionalShared,
    port: u16,
}

#[test]
fn optional_fields_inside_an_embedded_type_keep_their_own_fallback() {
    let present: EmbedOptionalApp = from_static_map!(EmbedOptionalApp, {
        "label" => "demo",
        "port" => "1",
    });
    assert_eq!(present.shared.label.as_deref(), Some("demo"));

    let absent: EmbedOptionalApp = from_static_map!(EmbedOptionalApp, { "port" => "1" });
    assert_eq!(absent.shared.label, None);
}

#[test]
fn flatten_is_an_alias_for_embed() {
    let app: EmbedFlatAlias = from_static_map!(EmbedFlatAlias, { "port" => "9090" });
    assert_eq!(app.shared.port, 9090);
    assert_eq!(app.shared.host, "localhost");
}

#[derive(Debug, FromConfig)]
#[allow(dead_code)]
struct EmbedA {
    x: u8,
}

#[derive(Debug, FromConfig)]
#[allow(dead_code)]
struct EmbedC {
    x: u8,
}

#[derive(Debug, FromConfig)]
struct EmbedConflict {
    #[config(embed)]
    left: EmbedA,
    #[config(embed)]
    right: EmbedC,
}

#[test]
fn embed_rejects_two_embedded_types_with_the_same_key() {
    let err = from_map::<EmbedConflict, _, _, _>([("x", "1")], "").unwrap_err();
    match err {
        ConfigError::ConfigParseError(_, message) => {
            assert!(message.contains('x'), "{message}");
            assert!(
                message.contains("EmbedA") && message.contains("EmbedC"),
                "{message}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[derive(Debug, FromConfig)]
struct EmbedParentConflict {
    x: u8,
    #[config(embed)]
    shared: EmbedA,
}

#[test]
fn embed_rejects_a_key_shared_with_a_parent_field() {
    let err = from_map::<EmbedParentConflict, _, _, _>([("x", "1")], "").unwrap_err();
    match err {
        ConfigError::ConfigParseError(_, message) => {
            assert!(message.contains('x'), "{message}");
            assert!(
                message.contains("EmbedParentConflict") && message.contains("EmbedA"),
                "{message}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[derive(Debug, FromConfig)]
struct EmbedDeep {
    z: u8,
}

#[derive(Debug, FromConfig)]
struct EmbedMiddle {
    #[config(embed)]
    deep: EmbedDeep,
    y: u8,
}

#[derive(Debug, FromConfig)]
struct EmbedTop {
    #[config(embed)]
    middle: EmbedMiddle,
    z: u8,
}

#[test]
fn embed_rejects_a_key_shared_with_a_nested_embed() {
    // The conflict is between `EmbedTop::z` and `EmbedDeep::z`, which reaches
    // the top level through two levels of embedding.
    let err = from_map::<EmbedTop, _, _, _>([("y", "1"), ("z", "2")], "").unwrap_err();
    match err {
        ConfigError::ConfigParseError(_, message) => {
            assert!(message.contains('z'), "{message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[derive(Debug, FromConfig)]
struct EmbedNested {
    #[config(embed)]
    middle: EmbedMiddle,
    x: u8,
}

#[test]
fn embed_supports_recursive_flattening() {
    let value: EmbedNested = from_static_map!(EmbedNested, { "z" => "1", "y" => "2", "x" => "3" });
    assert_eq!(value.middle.deep.z, 1);
    assert_eq!(value.middle.y, 2);
    assert_eq!(value.x, 3);
}

#[derive(Debug, FromConfig)]
struct EmbedRetired {
    #[config(retired = "old_port")]
    _old_port: (),
    port: u16,
}

#[derive(Debug, FromConfig)]
struct EmbedRetiredApp {
    #[config(embed)]
    shared: EmbedRetired,
}

#[test]
fn retired_keys_inside_an_embedded_type_still_report() {
    let err =
        from_map::<EmbedRetiredApp, _, _, _>([("old_port", "1"), ("port", "2")], "").unwrap_err();
    match err {
        ConfigError::ConfigParseError(key, message) => {
            assert_eq!(key, "old_port");
            assert!(message.contains("removed key"), "{message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn embedded_keys_are_read_and_unknown_keys_still_denied_under_strict() {
    let config = Configuration::builder()
        .set("port", "8080")
        .set("name", "demo")
        .set("typo", "x")
        .strict(Strict::default())
        .build()
        .unwrap();

    let report = config.get_report::<EmbedApp>("");
    assert!(report.value.is_some(), "{report:?}");
    assert_eq!(report.unknown.len(), 1, "{:?}", report.unknown);
    assert_eq!(report.unknown[0].path, "typo");
}
