#![allow(dead_code)]

//! Canonical key form: `-` and `_` address the same slot in every source.

use std::collections::BTreeMap;

use cfg_rs::*;

#[derive(Debug, FromConfig, PartialEq)]
struct Kebab {
    #[config(name = "foo-bar")]
    foo_bar: Option<String>,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Snake {
    foo_bar: Option<String>,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Leaf {
    #[config(name = "foo-bar")]
    foo_bar: Option<Vec<String>>,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Item {
    leaf: Leaf,
}

#[derive(Debug, FromConfig, PartialEq)]
struct Root {
    items: Vec<Item>,
}

#[derive(Debug, FromConfig)]
struct Scoped {
    x: Option<String>,
}

#[derive(Debug, FromConfig)]
struct OnlyPort {
    port: Option<u16>,
}

#[derive(Debug, FromConfig)]
struct RequiredKebab {
    #[config(name = "foo-bar")]
    foo_bar: String,
}

#[derive(Debug, FromConfig)]
struct ValidatedKebab {
    #[config(name = "foo-bar")]
    #[validate(length(min = 2))]
    foo_bar: String,
}

#[derive(Debug, FromConfig)]
struct Ambiguous {
    #[config(name = "a-b_c")]
    value: Option<String>,
}

#[derive(Debug, FromConfig)]
struct RetiredKebab {
    #[config(retired = "foo-bar", level = "warn")]
    _removed: (),
}

#[test]
fn schema_kebab_reads_both_file_spellings() {
    for key in ["foo-bar", "foo_bar"] {
        let config = Configuration::builder()
            .set(key, "one".to_string())
            .build()
            .unwrap();
        let report = config.get_report::<Kebab>("");
        assert!(report.is_ok(), "{key}: {report:?}");
        assert!(report.unknown.is_empty(), "{key}: {:?}", report.unknown);
        assert_eq!(
            report.value.unwrap().foo_bar.as_deref(),
            Some("one"),
            "{key}"
        );
    }
}

#[test]
fn snake_schema_reads_kebab_file_key() {
    let config = Configuration::builder()
        .set("foo-bar", "one".to_string())
        .build()
        .unwrap();
    let report = config.get_report::<Snake>("");
    assert!(report.is_ok(), "{report:?}");
    assert!(report.unknown.is_empty(), "{:?}", report.unknown);
    assert_eq!(report.value.unwrap().foo_bar.as_deref(), Some("one"));
}

#[test]
fn cli_flag_sets_a_kebab_named_field() {
    let config = Configuration::builder()
        .args_from(["--foo-bar=one"])
        .build()
        .unwrap();
    let report = config.get_report::<Kebab>("");
    assert!(report.is_ok(), "{report:?}");
    assert!(report.unknown.is_empty(), "{:?}", report.unknown);
    assert_eq!(report.value.unwrap().foo_bar.as_deref(), Some("one"));
}

#[test]
fn cli_override_wins_over_a_differently_spelled_source() {
    let config = Configuration::builder()
        .args_from(["--foo-bar=cli"])
        .set("foo_bar", "file".to_string())
        .build()
        .unwrap();
    assert_eq!(
        config.get::<Kebab>("").unwrap().foo_bar.as_deref(),
        Some("cli")
    );
}

#[test]
fn exact_spelling_wins_when_both_forms_are_stored() {
    let config = Configuration::builder()
        .set("foo-bar", "first".to_string())
        .set("foo_bar", "second".to_string())
        .build()
        .unwrap();
    assert_eq!(
        config.get::<Kebab>("").unwrap().foo_bar.as_deref(),
        Some("first")
    );
}

#[test]
fn nested_kebab_paths_resolve_through_the_derive() {
    let config = Configuration::builder()
        .set("items[0].leaf.foo-bar[0]", "one".to_string())
        .build()
        .unwrap();
    let root = config.get::<Root>("").unwrap();
    assert_eq!(root.items[0].leaf.foo_bar, Some(vec!["one".to_string()]));

    let config = Configuration::builder()
        .args_from(["--items[0].leaf.foo-bar[0]=cli"])
        .set("items[0].leaf.foo_bar[0]", "file".to_string())
        .build()
        .unwrap();
    let root = config.get::<Root>("").unwrap();
    assert_eq!(root.items[0].leaf.foo_bar, Some(vec!["cli".to_string()]));
}

#[test]
fn strict_allow_key_accepts_either_spelling() {
    for allowed in ["foo_bar", "foo-bar"] {
        let config = Configuration::builder()
            .set("foo-bar", "1".to_string())
            .set("port", "8080".to_string())
            .strict(Strict::default().allow_key([allowed]))
            .build()
            .unwrap();
        let report = config.get_report::<OnlyPort>("");
        assert!(report.is_ok(), "{allowed}: {report:?}");
        assert!(report.unknown.is_empty(), "{allowed}: {:?}", report.unknown);
    }
}

#[test]
fn separator_equivalence_can_be_disabled() {
    let config = Configuration::builder()
        .separator_equivalence(false)
        .set("foo-bar", "dash".to_string())
        .build()
        .unwrap();
    assert_eq!(config.get::<String>("foo-bar").unwrap(), "dash");
    assert!(config.get::<String>("foo_bar").is_err());
}

#[test]
fn disabled_equivalence_keeps_strict_allow_lists_exact() {
    let config = Configuration::builder()
        .separator_equivalence(false)
        .set("foo-bar", "1".to_string())
        .set("port", "8080".to_string())
        .strict(Strict::default().allow_key(["foo_bar"]))
        .build()
        .unwrap();
    let report = config.get_report::<OnlyPort>("");
    assert_eq!(report.unknown.len(), 1, "{report:?}");
    assert_eq!(report.unknown[0].path, "foo-bar");
}

#[test]
fn dynamic_map_keys_keep_their_spelling() {
    let config = Configuration::builder()
        .set("map.dashed-key", "one".to_string())
        .build()
        .unwrap();
    let map: BTreeMap<String, String> = config.get("map").unwrap();
    assert_eq!(map.get("dashed-key").map(String::as_str), Some("one"));
    assert!(!map.contains_key("dashed_key"));
}

#[test]
fn map_keys_that_differ_only_by_separator_stay_distinct() {
    let config = Configuration::builder()
        .set("map.a-b", "dash".to_string())
        .set("map.a_b", "underscore".to_string())
        .build()
        .unwrap();
    let map: BTreeMap<String, String> = config.get("map").unwrap();
    assert_eq!(map.len(), 2, "{map:?}");
    assert_eq!(map.get("a-b").map(String::as_str), Some("dash"));
    assert_eq!(map.get("a_b").map(String::as_str), Some("underscore"));
}

#[test]
fn ambiguous_equivalent_segments_use_source_priority() {
    // The declared name matches neither stored spelling exactly, so the
    // higher-priority source decides.
    let config = Configuration::builder()
        .args_from(["--a-b-c=cli"])
        .set("a_b_c", "file".to_string())
        .build()
        .unwrap();
    assert_eq!(
        config.get::<Ambiguous>("").unwrap().value.as_deref(),
        Some("cli")
    );
}

#[test]
fn the_unused_spelling_is_reported_as_unknown() {
    let config = Configuration::builder()
        .set("foo-bar", "dash".to_string())
        .set("foo_bar", "underscore".to_string())
        .build()
        .unwrap();
    let report = config.get_report::<Snake>("");
    assert_eq!(report.unknown.len(), 1, "{report:?}");
    assert_eq!(report.unknown[0].path, "foo-bar");
}

#[test]
fn missing_field_reports_the_declared_spelling() {
    let config = Configuration::builder().build().unwrap();
    let error = config.get::<RequiredKebab>("").unwrap_err();
    assert!(error.to_string().contains("foo-bar"), "{error}");
}

#[test]
fn validation_error_reports_the_declared_spelling() {
    let config = Configuration::builder()
        .set("foo-bar", "x".to_string())
        .build()
        .unwrap();
    let report = config.get_report::<ValidatedKebab>("");
    assert!(!report.is_ok(), "{report:?}");
    assert!(
        report.errors[0].to_string().contains("foo-bar"),
        "{:?}",
        report.errors
    );
}

#[test]
fn unknown_keys_report_the_written_spelling() {
    for config in [
        Configuration::builder()
            .set("foo-bar", "one".to_string())
            .build()
            .unwrap(),
        Configuration::builder()
            .args_from(["--foo-bar=one"])
            .build()
            .unwrap(),
    ] {
        let report = config.get_report::<OnlyPort>("");
        assert_eq!(report.unknown.len(), 1, "{report:?}");
        assert_eq!(report.unknown[0].path, "foo-bar");
    }
}

#[test]
fn report_scope_accepts_the_equivalent_spelling() {
    let config = Configuration::builder()
        .set("foo_bar.x", "1".to_string())
        .build()
        .unwrap();
    let report = config.get_report::<Scoped>("foo-bar");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.value.unwrap().x.as_deref(), Some("1"));
}

#[test]
fn retired_key_warning_reports_the_declared_spelling() {
    let config = Configuration::builder()
        .set("foo-bar", "one".to_string())
        .build()
        .unwrap();
    let report = config.get_report::<RetiredKebab>("");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.warnings.len(), 1, "{report:?}");
    assert_eq!(report.warnings[0].path, "foo-bar");
}

#[cfg(feature = "yaml")]
#[test]
fn yaml_file_and_cli_flag_reach_the_same_kebab_key() {
    let path =
        std::env::temp_dir().join(format!("cfg-rs-canonical-keys-{}.yaml", std::process::id()));
    std::fs::write(&path, "items:\n  - leaf:\n      foo-bar: [one]\n").unwrap();

    let from_file = Configuration::builder().file(path.clone()).build().unwrap();
    let root: Root = from_file.get("").unwrap();
    assert_eq!(root.items[0].leaf.foo_bar, Some(vec!["one".to_string()]));

    let from_cli = Configuration::builder()
        .args_from(["--items[0].leaf.foo-bar[0]=cli"])
        .file(path.clone())
        .build()
        .unwrap();
    let report = from_cli.get_report::<Root>("");
    assert!(report.is_ok(), "{report:?}");
    assert!(report.unknown.is_empty(), "{:?}", report.unknown);
    assert_eq!(
        report.value.unwrap().items[0].leaf.foo_bar,
        Some(vec!["cli".to_string()])
    );

    std::fs::remove_file(&path).unwrap();
}
