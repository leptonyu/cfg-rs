# cfg-rs: A Configuration Library for Rust Applications

[![Crates.io](https://img.shields.io/crates/v/cfg-rs?style=flat-square)](https://crates.io/crates/cfg-rs)
[![Crates.io](https://img.shields.io/crates/d/cfg-rs?style=flat-square)](https://crates.io/crates/cfg-rs)
[![Documentation](https://docs.rs/cfg-rs/badge.svg)](https://docs.rs/cfg-rs)
[![dependency status](https://deps.rs/repo/github/leptonyu/cfg-rs/status.svg)](https://deps.rs/crate/cfg-rs)
[![License](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](https://github.com/leptonyu/cfg-rs/blob/master/LICENSE)
[![Actions Status](https://github.com/leptonyu/cfg-rs/workflows/Rust/badge.svg)](https://github.com/leptonyu/cfg-rs/actions)
[![Minimum supported Rust version](https://img.shields.io/badge/rustc-1.85+-green.svg)](#minimum-supported-rust-version)

cfg-rs loads typed configuration from TOML, YAML, JSON or INI files,
environment variables, or in-memory values. It derives config structs, expands
`${...}` placeholders, validates fields, and keeps serde out of the core.

## Quick start

Add the format you use to `Cargo.toml`:

```toml
[dependencies]
cfg-rs = { version = "^1.2", features = ["toml"] }
```

Create `config/app.toml`:

```toml
[app]
name = "demo"
port = 8080
```

Load it into a struct:

```rust,no_run
use cfg_rs::*;

#[derive(Debug, FromConfig)]
#[config(prefix = "app")]
struct AppCfg {
    name: String,
    #[config(default = 8080)]
    port: u16,
}

fn main() -> Result<(), ConfigError> {
    let config = Configuration::builder().file("config/app.toml").build()?;
    let app: AppCfg = config.get_predefined()?;
    println!("{app:?}");
    Ok(())
}
```

No file needed? Build the same struct from in-memory values:

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
struct AppCfg {
    port: u16,
}

let app: AppCfg = from_static_map!(AppCfg, { "port" => "8080" });
assert_eq!(app.port, 8080);
```

Pairs are converted with `ToString` (borrowing the expressions, not consuming
them) and applied in the order written; a key written twice keeps the first
value.

## Field attributes

| Attribute | Purpose |
| --- | --- |
| `#[config(prefix = "app")]` | Load with `get_predefined()` from the `app` key |
| `#[config(name = "listen_port")]` | Read the value from a different key |
| `#[config(default = ...)]` | Fallback when the key is missing |
| `#[config(as_type = "Wrapper")]` | Parse through a wrapper, store the plain value |
| `#[config(retired = "old")]` | Report a removed key (or a list of keys) |
| `#[config(renamed_from = "old.key")]` | Read an old absolute key and warn |
| `#[config(embed)]` | Parse the field type at the parent's key (flatten its fields) |
| `#[config(merge = "deep")]` | Merge this field field by field instead of replacing it |
| `#[validate(...)]` | Reject invalid values after parsing |

### Defaults, renames and placeholders

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
#[config(prefix = "app")]
struct AppCfg {
    #[config(name = "service_name", default = "demo")]
    name: String,
    #[config(default = "${server.host:127.0.0.1}")]
    host: String,
    #[config(default = 4)]
    workers: usize,
}
```

`${key}` reads another key; `${key:fallback}` uses the fallback when that key
is missing. `default = ...` values are parsed and validated like configured
ones.

### Embedded (flattened) fields

`#[config(embed)]` (alias `#[config(flatten)]`) parses the field type at the
parent's key instead of under a child key, so the embedded type's fields sit on
the same level as the parent's. This is the cfg-rs equivalent of
`#[serde(flatten)]`: it lets two structs share one field set without changing the
configuration shape.

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
struct Tls {
    cert: String,
    key: String,
}

#[derive(Debug, FromConfig)]
struct Server {
    #[config(embed)]
    tls: Tls,
    port: u16,
}

// `cert`, `key`, and `port` are all read at the same level.
let server: Server = from_static_map!(Server, {
    "cert" => "/etc/cert.pem",
    "key" => "/etc/key.pem",
    "port" => "8443",
});
assert_eq!(server.tls.cert, "/etc/cert.pem");
assert_eq!(server.port, 8443);
```

The field type must be a struct with named fields. The embed field itself cannot
use `default`, `name`, `as_type`, `renamed_from`, `retired`, `validate`, or
`Option<...>`; each embedded field keeps its own fallback, key name, and
validation. Duplicate keys between the parent and an embedded type, or between
two embedded types, fail the load before any value is read and the error names
the key and both types. Retired keys, renamed keys, validation, and strict-mode
read tracking keep working inside the embedded type.

### Key spelling

Keys are stored with the spelling they are written with. A lookup matches the
exact spelling first; when that misses, each segment may match a stored segment
that differs only in `-`/`_`. So a file may write `max-connections`, a struct
may name the field `max_connections`, and the command line may pass
`--max-connections`; all three address the same value. Case, dots and brackets
are preserved, so `app.port` and `app_port` are different keys.

Equivalence is a lookup rule, never a rewrite of stored data. Dynamic map keys
are data: a `BTreeMap` or `HashMap` field sees exactly the keys the source
wrote, and `a-b` and `a_b` are two different entries.

Separator equivalence is on by default. Disable it with
`.separator_equivalence(false)` on the builder or on a configuration to match
exact spellings only; dynamic map keys are never rewritten in either mode.

Diagnostics show the spelling a key resolves to, or the requested spelling when
the key is absent, so a file key `max-connections` is reported as written and a
missing field as the struct declares it. Exact spellings take precedence over
equivalence, including across sources. When several equivalent spellings exist
and none matches the lookup exactly, the higher-priority source wins; strict
mode reports the unused spelling as unknown, so the ambiguity is visible
instead of silent.

### Validation

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
#[validate(custom = check_window)]
struct ServerCfg {
    #[validate(range(min = 1, max = 65535))]
    port: u16,
    #[validate(length(min = 1, max = 64))]
    host: String,
    #[config(default = "fast")]
    #[validate(one_of = ["fast", "balanced", "slow"])]
    mode: String,
    start: u64,
    end: u64,
}

fn check_window(cfg: &ServerCfg) -> Result<(), String> {
    if cfg.start > cfg.end {
        return Err("start must be <= end".to_string());
    }
    Ok(())
}
```

- Rules: `range`, `length`, `bytes`, `not_empty`, `one_of`, `size`, `custom`,
  and `regex` under the opt-in `regex` feature.
- `range`, `length`, `bytes` and `size` accept `min` and/or `max`; `length`
  counts characters (or elements), while `bytes` counts encoded bytes.
- A `message = "..."` after a rule replaces the generated error text.
  `show_value` in the same `#[validate(...)]` list adds the actual value with
  `{:?}` to the message, e.g. `#[validate(range(min = 1, max = 10), show_value)]`.
- `Option<T>` is checked only when present. Struct-level `custom` runs after
  every field has been parsed, which supports cross-field checks. Use
  `#[validate(custom_issues = path)]` with `fn(&Self, &mut IssueSink<'_>)` to
  report several errors and warnings instead of only the first one.

### Wrapper types

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig, ConfigUnwrap)]
struct Port(u16);

#[derive(Debug, FromConfig)]
struct AppCfg {
    #[config(as_type = "Port")]
    #[validate(range(min = 1, max = 65535))]
    port: u16,
}
```

The configuration value is parsed as `Port` and then unwrapped, so
`AppCfg::port` stays a `u16`. `#[derive(ConfigUnwrap)]` works for any
single-field struct; implement `FromConfig` by hand when the wrapper needs
custom checks. `Option<Wrapper>`, `Vec<Wrapper>`,
`Result<Wrapper, ConfigError>` and maps compose automatically.

Types that already implement `FromStr` need no custom wrapper: annotate the
field with `ConfigFromStr<T>` and the value is parsed with `T::from_str`
before it is stored:

```rust
use cfg_rs::*;
use std::net::SocketAddr;

#[derive(Debug, FromConfig)]
struct Listen {
    #[config(as_type = "ConfigFromStr<SocketAddr>")]
    addr: SocketAddr,
}

let cfg: Listen = from_static_map!(Listen, { "addr" => "127.0.0.1:8080" });
assert_eq!(cfg.addr, "127.0.0.1:8080".parse::<SocketAddr>().unwrap());
```

## Loading configuration

For the common environment + file stack, use the predefined configuration:

```rust,no_run
use cfg_rs::*;

fn main() -> Result<(), ConfigError> {
    let config = Configuration::with_predefined()?;
    let name: String = config.get("app.name")?;
    println!("{name}");
    Ok(())
}
```

For explicit sources, `Configuration::builder()` registers them in call order,
defers errors to `build()`, and makes earlier sources win:

```rust,no_run
use cfg_rs::*;

fn main() -> Result<(), ConfigError> {
    let config = Configuration::builder()
        .set("app.name", "demo")
        .file("config/app.toml")
        .env("APP")
        .build()?;
    let name: String = config.get("app.name")?;
    println!("{name}");
    Ok(())
}
```

`file(...)` chooses the parser from the file extension, so enable the matching
feature; `optional_file(...)` ignores a missing file. The older
`Configuration::register_*` methods still work but are deprecated in favor of
the builder.

## Strict loading

Lenient loading silently drops what it cannot understand: unknown keys are
ignored, a scalar at a section key is skipped, and a section whose required child
is missing can turn an `Option<T>` into `None`. Strict loading makes a successful
load mean the configuration was actually read:

```rust,no_run
use cfg_rs::*;

#[derive(Debug, FromConfig)]
#[config(prefix = "")]
struct App {
    port: u16,
    #[config(default = "localhost")]
    host: String,
}

fn main() -> Result<(), ConfigError> {
    let config = Configuration::with_predefined_builder()
        .args()
        .strict(Strict::default().allow_key(["help", "version"]))
        .init()?;

    let report = config.get_predefined_report::<App>();
    for error in &report.errors {
        eprintln!("{error}");
    }
    for unknown in &report.unknown {
        eprintln!("unknown key {} from {:?}", unknown.path, unknown.origin);
    }
    let app = report.value.ok_or_else(|| ConfigError::ConfigNotFound("app".into()))?;
    println!("{}:{}", app.host, app.port);
    Ok(())
}
```

`Strict` controls presence-aware `Option<T>` (`presence`), struct/sequence/
mapping/scalar shape checks (`shapes`), and unknown-key severity
(`unknown_keys`), plus `allow_keys` / `allow_prefixes`. The default unknown-key
policy denies unknown keys in files, argv and inline sources, warns for
environment variables, and allows cargo/programmatic/random keys. Override one
kind with `.source(SourceKind::Env, Severity::Deny)`.

| Entry point | Presence | Shape | Collects all errors | Unknown keys |
| --- | --- | --- | --- | --- |
| `get::<T>(key)` | policy | policy | no | no (lookup) |
| `get_predefined::<T>()` | policy | policy | no, first error | yes, first error |
| `get_report::<T>(key)` | yes | yes | yes | yes |
| `get_predefined_report::<T>()` | yes | yes | yes | yes |

The report entry points use `Strict::default()` when no policy was configured.
A report only covers its scope: `get_report` checks keys under its key and
`get_predefined_report` checks keys under `T::prefix()`. Disjoint prefixes are
therefore the supported way to load several configuration types; keys outside
every loaded scope are not checked.

`ConfigReport::value` is `Some` only when the load is clean. `errors` contains
parse, shape, and validation failures; `warnings` contains non-fatal findings
such as retired or renamed keys; and `unknown` contains unknown keys with their
effective severity and first writer. Warnings and `Warn`-level unknown keys do
not make `is_ok()` false.

Removed and renamed keys are declarative, so consumer tombstones can go away:

```rust,ignore
#[derive(Debug, FromConfig)]
#[config(prefix = "")]
struct App {
    #[config(retired = "old", message = "move it to the new section")]
    _old: (),
    #[config(retired = ["console"], level = "warn")]
    _removed: (),
    #[config(renamed_from = "paths.old_dir")]
    dir: String,
}
```

`retired` accepts one key or a list of keys; `level` is `"error"` (the default),
`"warn"`, or `"allow"`. `renamed_from` takes an absolute key from the
configuration root. Retired keys are marked as read, so strict mode does not also
report them as unknown.

Without a `.strict(...)` policy the permissive behavior is unchanged. The 1.2
diagnostic corrections apply in both modes: `ConfigTypeMismatch` renders the
expected and found types in the right order, primitive parse causes name the key,
and validation messages state the configured bound or rejected value.

| | 1.2 | 2.0 |
| --- | --- | --- |
| Strict checks | opt-in via `.strict(...)` | on by default |
| Absent `Option<T>` | permissive fallbacks unless strict | `None`, or the field default when one is set |
| Wrong container shape | ignored unless strict | error |
| Unknown keys | ignored unless strict | denied in files/argv/inline, warned for env |
| `ConfigError` variants | unchanged | `Multiple`/`InvalidDefault` may be added |

See [Upgrade.md](Upgrade.md) for the step-by-step 1.x -> 2.0 migration guide.

Strict mode is a per-load guarantee, not a substitute for environment-dependent
checks that only the consumer can make. See
`docs/cfg-rs-strict-validation-design.md` for the full contract and the known
limitations.

## Layered patches

`Configuration::get_patch::<T>(key)` reads only the keys a layer wrote. It does
not apply field defaults, so a missing field stays missing when patches are
merged. Merge higher layers with `ConfigPatch::merge` and call `materialize`
once to apply defaults, validation, and strict checks.

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
struct Service {
    #[config(default = "localhost")]
    host: String,
    #[config(default = 8080)]
    port: u16,
}

let low = Configuration::builder().set("host", "127.0.0.1").build().unwrap();
let high = Configuration::builder().set("port", "9000").build().unwrap();
let base: ConfigPatch<Service> = low.get_patch("").unwrap();
let over: ConfigPatch<Service> = high.get_patch("").unwrap();
let service = base.merge(over).materialize().unwrap();
assert_eq!(service.host, "127.0.0.1");
assert_eq!(service.port, 9000);
```

A field in the overlay replaces the current field by default. Mark a struct
field `#[config(merge = "deep")]` to merge its fields recursively; fields not
marked deep, including lists and maps, are replaced as a whole. An explicitly
written empty section or list is preserved, so it clears the lower value.
`get_patch` requires the path to exist; `ConfigPatch::empty()` is a no-op base.
Use `materialize_report` for all parse, validation, and unknown-key findings;
`materialize` returns the first error.

## Command-line arguments

`Configuration::parse_args()` reads `std::env::args_os().skip(1)` and treats
long options as configuration overrides:

```rust,no_run
use cfg_rs::*;

fn main() -> Result<(), ConfigError> {
    let config = Configuration::builder()
        .args() // --app.port=8080 --verbose
        .file("app.toml")
        .build()?;
    let port: u16 = config.get("app.port")?;
    println!("{port}");
    Ok(())
}
```

| Command line | Config key |
| --- | --- |
| `--app.port=8080` | `app.port` |
| `--max-connections=8` | `max_connections` |
| `--verbose` | `verbose` = `true` |
| `--name=` | `name` = `""` |
| `--hosts[0]=a` | `hosts[0]` |

Option names keep their spelling; duplicate detection always treats `-` and `_`
as equivalent, so `--app-port` and `--app_port` conflict even when separator
equivalence is disabled. Lookups match either
spelling (see [Key spelling](#key-spelling)), so `--max-connections` sets a
field declared `#[config(name = "max-connections")]` and a file key
`max-connections`. Exact spellings win, so pass the same form a key is declared
or written with when overriding it. Duplicate options, empty option names and
non-UTF-8 arguments are errors, and `--` stops option parsing. Register `.args()`
before other sources to give command-line values the highest priority, or use
`Configuration::with_predefined_builder().args()` to add them to the predefined
stack.

Implement `ArgsParser` for a different syntax. `clap` users can implement
`ConfigSource` for their typed CLI struct and pass it to `.source(...)`; see
`examples/cli.rs` (`cargo run --example cli --features toml -- --port=9090`).
The library itself does not depend on `clap`.

## Feature flags

| Feature | Enables |
| --- | --- |
| `toml` | `.toml` and `.tml` files |
| `yaml` | `.yaml` and `.yml` files |
| `json` | `.json` files (via `serde_json`) |
| `ini` | `.ini` files |
| `regex` | `#[validate(regex = "...")]` rules, off by default |
| `rand` | `random.*` values |
| `log` | minimal logging integration |
| `coarsetime` | coarse time helpers (deprecated; removed in 2.0) |
| `full` | all of the above |
| `std` | **default**: files, environment variables, arguments, predefined stack, `PathBuf`/`OsString` support |
| `no_std` | `no_std` + `alloc` build; takes precedence over `std` |

`full` enables `regex` too. Cargo features are additive, so to keep regex
validation off, list the features you need instead of `full`. The generated
`#[validate(regex = "...")]` code resolves the crate through `cfg-rs`, so
enabling the feature is enough; no direct `regex` dependency is needed.

`coarsetime` is deprecated and will be removed in 2.0. It only provides a
`FromValue` impl for `coarsetime::Duration`; cfg-rs does not use it internally.
Use `std::time::Duration` or a small wrapper instead. The feature stays
available in 1.x, including through `full`.

## `no_std` support

`cfg-rs` builds without `std` against `alloc`. Enable the `no_std` feature; it
wins over the default `std` feature, so `default-features = false` is not
required:

```toml
[dependencies]
cfg-rs = { version = "1.2", features = ["no_std", "toml"] }
```

`default-features = false` also selects the `no_std` build (the usual Cargo
idiom), and `default-features = false, features = ["std"]` selects `std` again.

Available without `std`: deriving, `toml`/`json` parsing, `log` integration,
placeholders, validation (except `regex` rules), the builder and in-memory
sources, `RefValue`, and compile-time embedded files via `inline_source!`, which
uses `include_str!` and needs no filesystem:

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
struct AppCfg {
    #[config(default = 8080)]
    port: u16,
}

let config = Configuration::builder().set("port", "9090").build().unwrap();
let app: AppCfg = config.get("").unwrap();
assert_eq!(app.port, 9090);
```

What stays `std`-only: files, environment variables, process arguments, the
predefined stack, `PathBuf`/`OsString` conversions, and the `yaml`, `ini`,
`rand`, `coarsetime` and `regex` features (their dependencies need `std` today).
Map fields use `BTreeMap` without `std`; `HashMap`-typed config fields need
`std`.

Two constraints to know about:

- `no_std` locks are spin locks and are not reentrant. Do not call
  `RefValue::with` from an interrupt that can preempt a context holding the same
  value.
- `no_std` cannot be combined with `yaml`, `ini`, `rand`, `coarsetime` or
  `regex`; the build fails with an actionable error. For the same reason
  `--all-features` is invalid (it enables both modes) — use `--features full`.

## More

- Placeholders: `${key}` and `${key:fallback}` inside string values.
- Command-line arguments: `--KEY[=VALUE]` via `Configuration::parse_args()`.
- Random values under `rand`: keys such as `random.u8` and `random.string`.
- Refreshable values: `Configuration::refresh()` and `RefValue<T>`.
- Strict loading: `Strict`, `get_report`, `get_predefined_report`, and
  retired/renamed keys.
- No serde in the core; only the optional `json` feature pulls in `serde_json`.

## Examples

Runnable examples live in the
[examples](https://github.com/leptonyu/cfg-rs/tree/main/examples) directory:

- `simple`: minimal file loading
- `validate`: field and struct validation rules
- `unwrap`: wrapper types with `as_type`
- `profile`: profile-aware loading
- `watch`: file watching and refresh
- `refresh`: `RefValue`
- `logger`: logging integration
- `thread_pool`, `salak`, `test_suit`: larger samples

API documentation: <https://docs.rs/cfg-rs>.

## License

MIT © contributors. See [LICENSE](https://github.com/leptonyu/cfg-rs/blob/main/LICENSE).

## Minimum supported Rust version

This crate supports Rust **1.85** and newer. Older Rust versions are not
guaranteed to compile or be tested.
