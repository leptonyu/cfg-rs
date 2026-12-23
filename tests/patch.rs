//! Integration tests for layered configuration patches.

use cfg_rs::*;

#[derive(Debug, FromConfig, PartialEq)]
struct Service {
    #[config(default = "localhost")]
    host: String,
    #[config(default = 8080)]
    port: u16,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Tls {
    #[config(default = "default-cert")]
    cert: String,
    #[config(default = "default-key")]
    key: String,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Nested {
    #[config(default = 1)]
    a: u16,
    #[config(default = 2)]
    b: u16,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Layered {
    tls: Tls,
    #[config(merge = "deep")]
    nested: Nested,
}

#[derive(Debug, FromConfig, PartialEq)]
struct ListApp {
    items: Vec<String>,
}

fn config(pairs: &[(&'static str, &'static str)]) -> Configuration {
    let mut builder = Configuration::builder();
    for (key, value) in pairs {
        builder = builder.set(*key, *value);
    }
    builder.build().unwrap()
}

#[cfg(feature = "toml")]
struct TomlSource(&'static str);

#[cfg(feature = "toml")]
impl source::ConfigSource for TomlSource {
    fn name(&self) -> &str {
        "file:patch-test.toml.[toml]"
    }

    fn load(&self, out: &mut source::ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        use source::{ConfigSourceAdaptor, ConfigSourceParser};
        let value = <source::toml::Toml as ConfigSourceParser>::parse_source(self.0)?;
        value.convert_source(out)
    }
}

#[cfg(feature = "toml")]
fn toml_config(text: &'static str) -> Configuration {
    Configuration::builder()
        .source(TomlSource(text))
        .build()
        .unwrap()
}

#[test]
fn layered_patch_keeps_low_values_and_ignores_unwritten_defaults() {
    let low = config(&[("host", "127.0.0.1")]);
    let high = config(&[("port", "9000")]);
    let base: ConfigPatch<Service> = low.get_patch("").unwrap();
    let over: ConfigPatch<Service> = high.get_patch("").unwrap();
    let service = base.merge(over).materialize().unwrap();
    assert_eq!(service.host, "127.0.0.1");
    assert_eq!(service.port, 9000);
}

#[test]
fn explicit_value_equal_to_the_default_still_overrides() {
    let low = config(&[("port", "9000")]);
    let high = config(&[("port", "8080")]);
    let base: ConfigPatch<Service> = low.get_patch("").unwrap();
    let over: ConfigPatch<Service> = high.get_patch("").unwrap();
    assert_eq!(base.merge(over).materialize().unwrap().port, 8080);
}

#[test]
fn defaults_apply_once_at_materialization() {
    let patch: ConfigPatch<Service> = config(&[]).get_patch("").unwrap();
    let service = patch.materialize().unwrap();
    assert_eq!(service.host, "localhost");
    assert_eq!(service.port, 8080);
}

#[test]
fn nested_fields_replace_by_default_and_deep_merges_only_when_marked() {
    let low = config(&[
        ("tls.cert", "low-cert"),
        ("tls.key", "low-key"),
        ("nested.a", "10"),
    ]);
    let high = config(&[("tls.key", "high-key"), ("nested.b", "20")]);

    let base: ConfigPatch<Layered> = low.get_patch("").unwrap();
    let over: ConfigPatch<Layered> = high.get_patch("").unwrap();
    let value = base.merge(over).materialize().unwrap();

    assert_eq!(
        value.tls,
        Tls {
            cert: "default-cert".to_string(),
            key: "high-key".to_string(),
        },
        "an unmarked nested field is replaced as a whole"
    );
    assert_eq!(
        value.nested,
        Nested { a: 10, b: 20 },
        "a deep field keeps its low-layer children"
    );
}

#[test]
fn deep_merge_replaces_lists_and_recurses_only_into_marked_children() {
    #[derive(Debug, FromConfig, PartialEq)]
    struct DeepSection {
        domains: Vec<String>,
        #[config(merge = "deep")]
        nested: Nested,
    }

    #[derive(Debug, FromConfig, PartialEq)]
    struct DeepRoot {
        #[config(merge = "deep")]
        section: DeepSection,
    }

    let low = config(&[
        ("section.domains.0", "a.example"),
        ("section.domains.1", "b.example"),
        ("section.nested.a", "10"),
    ]);
    let high = config(&[
        ("section.domains.0", "c.example"),
        ("section.nested.b", "20"),
    ]);
    let base: ConfigPatch<DeepRoot> = low.get_patch("").unwrap();
    let over: ConfigPatch<DeepRoot> = high.get_patch("").unwrap();
    let value = base.merge(over).materialize().unwrap();
    assert_eq!(value.section.domains, vec!["c.example".to_string()]);
    assert_eq!(
        value.section.nested,
        Nested { a: 10, b: 20 },
        "a marked child recurses while an unmarked one is replaced"
    );
}

#[test]
fn deep_merge_honours_separator_equivalence() {
    #[derive(Debug, FromConfig, PartialEq)]
    struct Weird {
        #[config(merge = "deep", name = "my_nested")]
        nested: Nested,
    }

    let low = config(&[("my-nested.a", "10")]);
    let high = config(&[("my-nested.b", "20")]);
    let base: ConfigPatch<Weird> = low.get_patch("").unwrap();
    let over: ConfigPatch<Weird> = high.get_patch("").unwrap();
    assert_eq!(
        base.merge(over).materialize().unwrap().nested,
        Nested { a: 10, b: 20 }
    );
}

#[test]
fn get_patch_does_not_require_required_fields_or_validate() {
    #[derive(Debug, FromConfig, PartialEq)]
    struct Validated {
        #[validate(not_empty)]
        name: String,
        #[config(default = 1)]
        port: u16,
    }

    let low = config(&[("port", "7")]);
    let patch: ConfigPatch<Validated> = low.get_patch("").unwrap();
    let error = patch.materialize().unwrap_err();
    let text = error.to_string();
    assert!(text.contains("name"), "{text}");

    let high = config(&[("name", "")]);
    let base: ConfigPatch<Validated> = low.get_patch("").unwrap();
    let over: ConfigPatch<Validated> = high.get_patch("").unwrap();
    let report = base.merge(over).materialize_report();
    assert!(!report.is_ok());
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.to_string().contains("name")),
        "{report:?}"
    );
}

#[test]
fn materialize_report_reports_unknown_keys() {
    let patch: ConfigPatch<Service> = config(&[("typo", "1")]).get_patch("").unwrap();
    let report = patch.materialize_report();
    assert!(!report.is_ok());
    assert_eq!(report.unknown[0].path, "typo");
}

#[test]
fn an_empty_list_replaces_the_lower_list() {
    #[cfg(feature = "toml")]
    {
        let low = config(&[("items.0", "a"), ("items.1", "b")]);
        let high = toml_config("items = []\n");
        let base: ConfigPatch<ListApp> = low.get_patch("").unwrap();
        let over: ConfigPatch<ListApp> = high.get_patch("").unwrap();
        let value = base.merge(over).materialize().unwrap();
        assert!(value.items.is_empty(), "{value:?}");
    }

    #[cfg(not(feature = "toml"))]
    {
        let low = config(&[("items.0", "a")]);
        let high = config(&[("items.0", "b")]);
        let base: ConfigPatch<ListApp> = low.get_patch("").unwrap();
        let over: ConfigPatch<ListApp> = high.get_patch("").unwrap();
        assert_eq!(
            base.merge(over).materialize().unwrap().items,
            vec!["b".to_string()]
        );
    }
}

#[cfg(feature = "toml")]
#[test]
fn an_explicit_empty_section_resets_a_nested_field() {
    let low = config(&[("tls.cert", "low-cert"), ("tls.key", "low-key")]);
    let high = toml_config("tls = {}\n");
    let base: ConfigPatch<Layered> = low.get_patch("").unwrap();
    let over: ConfigPatch<Layered> = high.get_patch("").unwrap();
    let value = base.merge(over).materialize().unwrap();
    assert_eq!(value.tls.cert, "default-cert");
    assert_eq!(value.tls.key, "default-key");
}

#[test]
fn get_patch_rejects_a_missing_path() {
    let config = config(&[("host", "127.0.0.1")]);
    let error = config.get_patch::<Service>("missing").unwrap_err();
    assert!(error.to_string().contains("missing"), "{error}");
}

#[test]
fn empty_patch_is_a_noop_when_merged() {
    let low = config(&[("host", "127.0.0.1")]);
    let base: ConfigPatch<Service> = low.get_patch("").unwrap();
    let empty: ConfigPatch<Service> = ConfigPatch::empty();
    assert!(empty.is_empty());
    let service = base.merge(empty).materialize().unwrap();
    assert_eq!(service.host, "127.0.0.1");
}

#[test]
fn an_empty_config_layer_is_a_noop_patch() {
    let low = config(&[("host", "127.0.0.1")]);
    let empty = Configuration::builder().build().unwrap();
    let base: ConfigPatch<Service> = low.get_patch("").unwrap();
    let none: ConfigPatch<Service> = empty.get_patch("").unwrap();
    assert!(none.is_empty());
    let service = base.merge(none).materialize().unwrap();
    assert_eq!(service.host, "127.0.0.1");
}
