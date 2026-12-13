#![allow(dead_code)]

//! Integration tests for the strict loading mode (presence, shape, aggregation).

use std::collections::BTreeMap;

use cfg_rs::*;

#[derive(Debug, FromConfig, PartialEq)]
struct Inner {
    name: String,
    #[config(default = 1)]
    count: u8,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Root {
    #[config(default = 7)]
    port: u16,
    #[config(default = "localhost")]
    host: String,
    sec: Option<Inner>,
    list: Vec<u8>,
    map: BTreeMap<String, u8>,
}

#[derive(Debug, FromConfig)]
struct Clients {
    clients: Vec<Client>,
}

#[derive(Debug, FromConfig)]
struct Client {
    name: String,
}

fn config_with(pairs: &[(&str, &str)]) -> Configuration {
    let mut builder = Configuration::builder();
    for (key, value) in pairs {
        builder = builder.set(*key, value.to_string());
    }
    builder.build().unwrap()
}

#[derive(Debug, FromConfig)]
struct BrokenPlaceholder {
    broken: String,
    sibling: String,
}

#[test]
fn a_placeholder_error_does_not_leak_the_field_key() {
    // A malformed placeholder used to return before the field key was popped,
    // so the next sibling was looked up as `broken.sibling` and reported as a
    // second, bogus error.
    let config = config_with(&[("broken", "${missing"), ("sibling", "ok")]);
    let report = config.get_report::<BrokenPlaceholder>("");

    assert!(report.value.is_none());
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert!(
        report.errors[0].to_string().contains("broken"),
        "{:?}",
        report.errors
    );
    assert!(report.unknown.is_empty(), "{:?}", report.unknown);
}

#[test]
fn option_presence_distinguishes_absent_and_invalid() {
    let absent = config_with(&[]);
    let report = absent.get_report::<Root>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.value.unwrap().sec, None);

    // An explicit empty section is "present": a required child still errors.
    let empty = config_with(&[("sec", "")]);
    let report = empty.get_report::<Root>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("sec.name"),
        "{:?}",
        report.errors
    );

    // A section whose fields all have defaults parses from those defaults.
    #[derive(Debug, FromConfig, PartialEq)]
    struct AllDefaults {
        sec: Option<Defaults>,
    }
    #[derive(Debug, FromConfig, PartialEq)]
    struct Defaults {
        #[config(default = "d")]
        name: String,
    }
    let report = config_with(&[("sec", "")]).get_report::<AllDefaults>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(
        report.value.unwrap().sec,
        Some(Defaults {
            name: "d".to_string()
        })
    );

    let partial = config_with(&[("sec.count", "2")]);
    let report = partial.get_report::<Root>("");
    assert!(!report.is_ok());
    let messages = report
        .errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(messages.contains("sec.name"), "{messages}");
}

#[test]
fn shape_mismatches_are_errors() {
    #[derive(Debug, FromConfig)]
    struct Scalar {
        name: String,
    }

    #[derive(Debug, FromConfig)]
    struct StructShape {
        sec: Inner,
    }

    #[derive(Debug, FromConfig)]
    struct VecShape {
        list: Vec<u8>,
    }

    #[derive(Debug, FromConfig)]
    struct MapShape {
        map: BTreeMap<String, u8>,
    }

    let report = config_with(&[("sec", "garbage")]).get_report::<StructShape>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("expected mapping"),
        "{:?}",
        report.errors
    );

    let report = config_with(&[("list", "x")]).get_report::<VecShape>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("expected sequence"),
        "{:?}",
        report.errors
    );

    let report = config_with(&[("map[0]", "1")]).get_report::<MapShape>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("expected mapping"),
        "{:?}",
        report.errors
    );

    let report = config_with(&[("name.a", "1")]).get_report::<Scalar>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("expected scalar"),
        "{:?}",
        report.errors
    );
}

#[test]
fn report_aggregates_field_and_element_errors() {
    #[derive(Debug, FromConfig)]
    struct TwoFields {
        a: u8,
        b: u8,
    }

    let report = config_with(&[("a", "x"), ("b", "y")]).get_report::<TwoFields>("");
    assert!(!report.is_ok());
    assert_eq!(report.errors.len(), 2, "{:?}", report.errors);

    let report = config_with(&[("list[0]", "x"), ("list[1]", "y")]).get_report::<VecShapeOnly>("");
    assert!(!report.is_ok());
    assert_eq!(report.errors.len(), 2, "{:?}", report.errors);
}

#[derive(Debug, FromConfig)]
struct VecShapeOnly {
    list: Vec<u8>,
}

#[test]
fn permissive_mode_is_unchanged() {
    let config = config_with(&[("sec", "garbage"), ("list.a", "1")]);
    // Without a strict policy the legacy behavior is preserved: shape problems
    // are ignored and no report is involved.
    let value: Root = config.get("").unwrap();
    assert!(value.sec.is_none());
    assert!(value.list.is_empty());
}

#[test]
fn empty_value_with_default_falls_back_in_strict_mode() {
    #[derive(Debug, FromConfig)]
    struct Defaulted {
        #[config(default = 5)]
        port: u16,
    }

    let config = config_with(&[("port", "")]);
    // Permissive: the empty value shadows the default.
    assert!(config.get::<Defaulted>("").is_err());

    let strict = config_with(&[("port", "")]).strict(Strict::default());
    let report = strict.get_report::<Defaulted>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.value.unwrap().port, 5);
}

#[test]
fn type_mismatch_message_names_expected_and_found() {
    #[derive(Debug, FromConfig)]
    struct Flag {
        flag: bool,
    }

    let config = Configuration::builder().set("flag", 1).build().unwrap();
    let report = config.get_report::<Flag>("");
    assert!(!report.is_ok());
    let message = report.errors[0].to_string();
    assert!(message.contains("expected bool"), "{message}");
    assert!(message.contains("found Integer"), "{message}");
}

#[test]
fn primitive_parse_errors_carry_the_key() {
    #[derive(Debug, FromConfig)]
    struct Port {
        port: u16,
    }

    let config = config_with(&[("port", "abc")]);
    let report = config.get_report::<Port>("");
    assert!(!report.is_ok());
    let message = report.errors[0].to_string();
    assert!(message.contains("port"), "{message}");
    assert!(message.contains("invalid digit"), "{message}");
}

/// A config source that reports itself as a file, so the default policy denies
/// its unknown keys.
struct FileSource(Vec<(&'static str, &'static str)>);

impl source::ConfigSource for FileSource {
    fn name(&self) -> &str {
        "file:test.yaml.[yaml,yml]"
    }

    fn load(&self, out: &mut source::ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        for (key, value) in &self.0 {
            out.set(*key, *value);
        }
        Ok(())
    }
}

fn file_config(pairs: Vec<(&'static str, &'static str)>) -> Configuration {
    Configuration::builder()
        .source(FileSource(pairs))
        .build()
        .unwrap()
}

#[test]
fn unknown_keys_are_denied_for_file_sources() {
    #[derive(Debug, FromConfig)]
    struct App {
        port: u16,
    }

    let report = file_config(vec![("port", "8080"), ("typo", "1")]).get_report::<App>("");
    assert!(!report.is_ok());
    assert_eq!(report.unknown.len(), 1);
    assert_eq!(report.unknown[0].path, "typo");
    assert_eq!(report.unknown[0].severity, Severity::Deny);
    assert_eq!(
        report.unknown[0].origin.as_ref().map(|o| o.source.as_str()),
        Some("file:test.yaml.[yaml,yml]")
    );
}

#[test]
fn unknown_keys_can_be_allowed_or_sent_to_warnings() {
    #[derive(Debug, FromConfig)]
    struct App {
        port: u16,
    }

    let config = file_config(vec![("port", "8080"), ("typo", "1")])
        .strict(Strict::default().allow_key(["typo"]));
    let report = config.get_report::<App>("");
    assert!(report.is_ok());
    assert!(report.unknown.is_empty());

    let config = file_config(vec![("port", "8080"), ("app.typo", "1")])
        .strict(Strict::default().allow_prefix(["app"]));
    let report = config.get_report::<App>("");
    assert!(report.is_ok());
    assert!(report.unknown.is_empty());
}

#[test]
fn unknown_sections_are_compressed_and_builder_keys_warn() {
    #[derive(Debug, FromConfig)]
    struct App {
        port: u16,
    }

    let report = file_config(vec![
        ("port", "8080"),
        ("dnsx.clients[0].name", "a"),
        ("dnsx.clients[0].y", "1"),
    ])
    .get_report::<App>("");
    assert_eq!(report.unknown.len(), 1);
    assert_eq!(report.unknown[0].path, "dnsx");

    // The fluent builder's values are a programmatic source: unknown keys are
    // warnings, not failures.
    let report = config_with(&[("port", "8080"), ("typo", "1")]).get_report::<App>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.unknown.len(), 1);
    assert_eq!(report.unknown[0].severity, Severity::Warn);
}

#[test]
fn unknown_keys_are_reported_at_the_unread_leaf() {
    #[derive(Debug, FromConfig)]
    struct InnerKnown {
        #[config(default = 1)]
        port: u16,
    }

    #[derive(Debug, FromConfig)]
    struct App {
        inner: InnerKnown,
    }

    let report = file_config(vec![("inner.port", "2"), ("inner.typo", "1")]).get_report::<App>("");
    assert!(!report.is_ok());
    assert_eq!(report.unknown.len(), 1);
    assert_eq!(report.unknown[0].path, "inner.typo");
}

#[test]
fn unknown_keys_are_reported_in_single_element_vecs() {
    let report = file_config(vec![("clients[0].name", "a"), ("clients[0].typo", "1")])
        .get_report::<Clients>("");
    assert!(!report.is_ok());
    assert_eq!(report.unknown.len(), 1, "{:?}", report.unknown);
    assert_eq!(report.unknown[0].path, "clients[0].typo");
}

#[test]
fn unknown_keys_are_reported_in_the_last_vec_element() {
    let report = file_config(vec![
        ("clients[0].name", "a"),
        ("clients[1].name", "b"),
        ("clients[2].name", "c"),
        ("clients[2].typo", "1"),
    ])
    .get_report::<Clients>("");
    assert!(!report.is_ok());
    assert_eq!(report.unknown.len(), 1, "{:?}", report.unknown);
    assert_eq!(report.unknown[0].path, "clients[2].typo");
    assert_eq!(
        report.unknown[0]
            .origin
            .as_ref()
            .map(|origin| origin.source.as_str()),
        Some("file:test.yaml.[yaml,yml]")
    );
}

#[test]
fn unknown_key_origin_includes_the_last_vec_index() {
    // `extra` is an unknown structural key whose only child is indexed, so its
    // origin comes from `first_descendant_origin`, not from a direct value.
    let report = file_config(vec![
        ("clients[0].name", "a"),
        ("clients[1].name", "b"),
        ("clients[2].name", "c"),
        ("clients[2].extra[0].x", "1"),
    ])
    .get_report::<Clients>("");
    assert!(!report.is_ok());
    assert_eq!(report.unknown.len(), 1, "{:?}", report.unknown);
    assert_eq!(report.unknown[0].path, "clients[2].extra");
    assert_eq!(
        report.unknown[0]
            .origin
            .as_ref()
            .map(|origin| origin.source.as_str()),
        Some("file:test.yaml.[yaml,yml]")
    );
}

#[test]
fn get_predefined_fails_on_the_first_unknown_key() {
    #[derive(Debug, FromConfig)]
    #[config(prefix = "app")]
    struct App {
        port: u16,
    }

    let config =
        file_config(vec![("app.port", "8080"), ("app.typo", "1")]).strict(Strict::default());
    let error = config.get_predefined::<App>().unwrap_err();
    assert!(
        error.to_string().contains("app.typo"),
        "unexpected error: {error}"
    );
}

#[test]
fn unknown_key_order_is_deterministic() {
    #[derive(Debug, FromConfig)]
    struct App {
        port: u16,
    }

    let first = file_config(vec![("port", "1"), ("b", "1"), ("a", "1"), ("c", "1")])
        .get_report::<App>("")
        .unknown;
    let second = file_config(vec![("c", "1"), ("port", "1"), ("a", "1"), ("b", "1")])
        .get_report::<App>("")
        .unknown;
    let paths: Vec<&str> = first.iter().map(|key| key.path.as_str()).collect();
    assert_eq!(paths, vec!["a", "b", "c"]);
    let other: Vec<&str> = second.iter().map(|key| key.path.as_str()).collect();
    assert_eq!(paths, other);
}

#[test]
fn a_shape_error_consumes_the_subtree() {
    #[derive(Debug, FromConfig)]
    struct Sec {
        #[config(default = 1)]
        port: u16,
    }

    #[derive(Debug, FromConfig)]
    struct App {
        sec: Sec,
    }

    let report = file_config(vec![("sec[0].port", "1")]).get_report::<App>("");
    assert!(!report.is_ok());
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert!(report.unknown.is_empty(), "{:?}", report.unknown);
}

#[test]
fn disjoint_prefixes_scope_the_unknown_key_check() {
    #[derive(Debug, FromConfig)]
    #[config(prefix = "dns")]
    struct Dns {
        port: u16,
    }

    #[derive(Debug, FromConfig)]
    #[config(prefix = "web")]
    struct Web {
        port: u16,
    }

    let config = file_config(vec![
        ("dns.port", "53"),
        ("web.port", "80"),
        ("dns.typo", "1"),
        ("extra.key", "1"),
    ]);

    let dns = config.get_predefined_report::<Dns>();
    assert_eq!(dns.unknown.len(), 1);
    assert_eq!(dns.unknown[0].path, "dns.typo");

    let web = config.get_predefined_report::<Web>();
    assert!(web.is_ok(), "{web:?}");
    assert!(web.unknown.is_empty());
    // Keys outside every loaded scope are not checked by either report; coverage
    // is the consumer's responsibility (§5.9).
}

#[test]
fn env_sources_warn_about_unknown_keys() {
    struct EnvSource;
    impl source::ConfigSource for EnvSource {
        fn name(&self) -> &str {
            "prefix_env:CFG_**"
        }
        fn load(&self, out: &mut source::ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            out.set("port", "8080");
            out.set("typo", "1");
            Ok(())
        }
    }

    #[derive(Debug, FromConfig)]
    struct App {
        port: u16,
    }

    let config = Configuration::builder().source(EnvSource).build().unwrap();
    let report = config.get_report::<App>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.unknown.len(), 1);
    assert_eq!(report.unknown[0].severity, Severity::Warn);
}

#[derive(Debug, FromConfig)]
struct WithRetired {
    #[config(retired = "old", message = "move to the new section")]
    _old: (),
    #[config(default = "x")]
    value: String,
}

#[test]
fn retired_keys_are_reported_and_not_unknown() {
    let report = file_config(vec![("old.a", "1")]).get_report::<WithRetired>("");
    assert!(!report.is_ok());
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.to_string().contains("move to the new section")),
        "{:?}",
        report.errors
    );
    assert!(report.unknown.is_empty(), "{:?}", report.unknown);

    let report = file_config(Vec::new()).get_report::<WithRetired>("");
    assert!(report.is_ok(), "{report:?}");
    assert!(report.warnings.is_empty());
}

#[derive(Debug, FromConfig)]
struct WithWarnRetired {
    #[config(retired = "old", level = "warn", message = "deprecated")]
    _old: (),
    #[config(default = 1)]
    value: u8,
}

#[test]
fn retired_warn_level_goes_to_warnings() {
    let report = file_config(vec![("old", "1")]).get_report::<WithWarnRetired>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.warnings.len(), 1);
    assert_eq!(report.warnings[0].message, "deprecated");
    assert!(report.unknown.is_empty());
}

#[derive(Debug, FromConfig)]
struct Renamed {
    #[config(renamed_from = "paths.old_dir")]
    dir: String,
}

#[test]
fn renamed_from_reads_the_old_key_with_a_warning() {
    let report = file_config(vec![("paths.old_dir", "/tmp")]).get_report::<Renamed>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.value.unwrap().dir, "/tmp");
    assert_eq!(report.warnings.len(), 1);
    assert!(report.warnings[0].message.contains("paths.old_dir"));
    assert!(report.unknown.is_empty());

    let report =
        file_config(vec![("dir", "/new"), ("paths.old_dir", "/old")]).get_report::<Renamed>("");
    assert!(!report.is_ok());
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.to_string().contains("both")),
        "{:?}",
        report.errors
    );
}

#[derive(Debug, FromConfig)]
#[validate(custom_issues = check_cross)]
struct CrossFields {
    a: u8,
    b: u8,
}

fn check_cross(cfg: &CrossFields, sink: &mut IssueSink<'_>) {
    if cfg.a > cfg.b {
        sink.error("a", "must be <= b");
    }
    if cfg.a == 0 {
        sink.warn("a", "zero");
    }
}

#[test]
fn custom_issues_collects_multiple_findings() {
    let report = file_config(vec![("a", "2"), ("b", "1")]).get_report::<CrossFields>("");
    assert!(!report.is_ok());
    assert_eq!(report.errors.len(), 1);
    assert!(report.errors[0].to_string().contains("must be <= b"));

    let report = file_config(vec![("a", "0"), ("b", "1")]).get_report::<CrossFields>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.warnings.len(), 1);
    assert_eq!(report.warnings[0].message, "zero");
    assert_eq!(report.warnings[0].path, "a");
}

#[test]
fn show_value_and_bounds_appear_in_messages() {
    #[derive(Debug, FromConfig)]
    struct Bounded {
        #[validate(range(min = 1, max = 10), show_value)]
        n: u8,
    }

    let report = file_config(vec![("n", "99")]).get_report::<Bounded>("");
    assert!(!report.is_ok());
    let message = report.errors[0].to_string();
    assert!(message.contains("range(min = 1, max = 10)"), "{message}");
    assert!(message.contains("value: 99"), "{message}");

    #[derive(Debug, FromConfig)]
    struct Named {
        #[validate(length(min = 2, max = 4))]
        name: String,
    }

    let report = file_config(vec![("name", "x")]).get_report::<Named>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("length must be >= 2"),
        "{}",
        report.errors[0]
    );

    #[derive(Debug, FromConfig)]
    struct Mode {
        #[validate(one_of = ["fast", "slow"])]
        mode: String,
    }

    let report = file_config(vec![("mode", "other")]).get_report::<Mode>("");
    assert!(!report.is_ok());
    assert!(
        report.errors[0].to_string().contains("found \"other\""),
        "{}",
        report.errors[0]
    );
}

#[test]
fn option_empty_scalar_is_none_even_without_a_default() {
    #[derive(Debug, FromConfig)]
    struct Opt {
        port: Option<u16>,
        #[config(default = 9)]
        retries: Option<u8>,
    }

    let config = config_with(&[("port", ""), ("retries", "")]).strict(Strict::default());
    let report = config.get_report::<Opt>("");
    assert!(report.is_ok(), "{report:?}");
    let value = report.value.unwrap();
    assert_eq!(value.port, None);
    // An explicit empty value is "present": the default is not used.
    assert_eq!(value.retries, None);

    let report = config_with(&[]).get_report::<Opt>("");
    assert!(report.is_ok(), "{report:?}");
    // An absent key keeps using the default.
    assert_eq!(report.value.unwrap().retries, Some(9));
}

#[cfg(feature = "toml")]
#[test]
fn predefined_internal_keys_are_not_reported_as_unknown() {
    use std::fs;

    let dir = std::env::temp_dir().join("cfg-rs-strict-predefined");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("strict-predef.toml");
    fs::write(
        &path,
        "port = 8080\ntypo = 1\n[app]\nname = \"strict-predef\"\n",
    )
    .unwrap();

    #[derive(Debug, FromConfig)]
    #[config(prefix = "")]
    struct App {
        port: u16,
    }

    let config = Configuration::with_predefined_builder()
        .set_dir(&dir)
        .set_name("strict-predef")
        .strict(Strict::default())
        .init()
        .unwrap();
    let report = config.get_predefined_report::<App>();
    let unknown: Vec<&str> = report.unknown.iter().map(|key| key.path.as_str()).collect();
    assert!(unknown.contains(&"typo"), "{unknown:?}");
    assert!(
        !unknown.iter().any(|key| key.starts_with("app.")),
        "internal app keys were reported: {unknown:?}"
    );
    assert!(!report.is_ok());
    let _ = fs::remove_file(path);
    let _ = fs::remove_dir(dir);
}
