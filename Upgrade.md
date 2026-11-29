# Upgrading cfg-rs from 1.x to 2.0

> Status: migration guide planned for the 2.0 release. The 1.x baseline in this
> document is 1.2, the release that introduces strict mode. Items marked **2.0**
> are not in 1.2 yet; they describe the target release. The exact shape of the
> error additions marked "may" is not final.

2.0 is a major release. It makes strict loading the default, removes APIs and
features that were deprecated during 1.x, and changes how primitive parse
failures are reported. The intended upgrade path is:

```text
1.0 / 1.1  ->  1.2  ->  2.0
```

Upgrade to 1.2 first. 1.2 contains the opt-in strict mode, the deprecations, and
the compatibility fixes that 2.0 builds on. If you adopt strict mode in 1.2 and
fix the findings there, the 2.0 default is mostly a no-op.

## Upgrade at a glance

| Area | 1.x default | 2.0 default |
| --- | --- | --- |
| Strict checks | opt-in via `.strict(...)` | on by default |
| Unknown keys | ignored | denied for file/argv/inline, warned for env |
| Wrong container shape | ignored | error |
| Absent `Option<T>` | permissive fallbacks unless strict | `None`, or the field default when one is set |
| Present but invalid `Option<T>` | may collapse to `None` unless strict | error |
| `get_predefined()` | first error | first error, including the first denied unknown key |
| Primitive parse errors | `ConfigCause` | `ConfigParseError` with the key (2.0) |
| `ConfigError` variants | unchanged | may add `Multiple` / `InvalidDefault` |
| Deprecated `register_*` | available | removed (2.0) |
| `FromStrHolder<V>` | deprecated in 1.2 | removed (2.0) |
| `coarsetime` feature | available, deprecated in 1.2 | removed (2.0) |

## Separator-equivalent keys

Keys are stored exactly as written. A lookup matches the exact spelling first,
then falls back to a stored spelling that differs only in `-`/`_`, segment by
segment. `max-connections`, `max_connections`, and `--max-connections` address
the same value without either side being rewritten. Case, dots and brackets are
unchanged.

What changes for existing 1.x users:

- Fields declared `#[config(name = "max-connections")]` are reachable through
  either spelling, from a file, the command line, or a lookup.
- Dynamic map keys keep their spelling: `a-b` and `a_b` are two entries. The
  equivalence rule applies to lookups, not to data.
- Diagnostics show the spelling a key resolves to (the requested spelling when
  the key is absent), so error messages stay recognizable.
- When several equivalent spellings exist and none matches the lookup exactly,
  the higher-priority source wins; strict mode reports the unused spelling as
  unknown.
- The alias is on by default and can be turned off with
  `separator_equivalence(false)`; lookups then match exact spellings only.
  Dynamic map data is never rewritten in either mode.

## 1. Strict loading becomes the default (2.0)

In 1.x, a `Configuration` without `.strict(...)` uses the permissive path. In
2.0 the implicit policy is `Strict::default()`:

- presence-aware `Option<T>`;
- shape checks for struct, sequence, mapping, and scalar values;
- unknown keys follow `SourceKind::default_severity`: denied for file, argv, and
  inline sources; warned for env and unrecognized sources (including the fluent
  builder); allowed for cargo, `fixed:`/`configuration`, and random sources;
- `get_predefined()` still returns the first error, but now includes the first
  denied unknown key.

These defaults apply to `Configuration` loads. `from_map!` / `from_static_map!`
remain permissive unless strict is requested through an explicit
`Configuration`. Unknown-key enforcement requires a report entry point
(`get_report` / `get_predefined_report`) or `get_predefined()`; `get()` /
`get_or()` apply presence and shape checks but never enumerate unknown keys.

### 1.1 What starts failing

| Change | 1.x behavior | 2.0 behavior |
| --- | --- | --- |
| Unknown key in a file | ignored | load fails |
| Unknown key in argv or inline | ignored | load fails |
| Unknown key from an env source | ignored | warning |
| Scalar at a section key | silently ignored | shape error |
| Sequence at a mapping key | silently ignored | shape error |
| Mapping at a scalar key | silently ignored | shape error |
| Missing required field in an `Option<Struct>` | may become `None` | error if the section is present |
| `Option<Struct>` absent | permissive fallback | `None`, or the field default when one is set |

Unknown-key failures are reported with a full key path and an origin. Use
`get_report` or `get_predefined_report` when you want the complete list:

```rust
use cfg_rs::*;

#[derive(Debug, FromConfig)]
struct App {
    port: u16,
    host: String,
}

let config = Configuration::builder()
    .file("app.toml")
    .strict(Strict::default())
    .build()?;

let report = config.get_report::<App>("");
for unknown in &report.unknown {
    eprintln!("{}: {:?}", unknown.path, unknown.severity);
}
for error in &report.errors {
    eprintln!("{error}");
}
```

`get()` and `get_or()` remain single-key lookups. They apply presence and shape
checks when a policy is present, but they never enumerate the tree, so they do
not report unknown keys. If your load must reject unknown keys, use
`get_report`/`get_predefined_report`, or `get_predefined()` for a predefined
configuration.

### 1.2 Migration recipes

**Declare the keys, or allowlist them.** Keys owned by another layer (UI state,
tool metadata, CLI flags consumed outside cfg-rs) need an allowlist:

```rust
let strict = Strict::default()
    .allow_key(["help", "version"])          // exact paths
    .allow_prefix(["internal", "web"]);      // whole subtrees

let config = Configuration::builder()
    .file("app.toml")
    .strict(strict)
    .build()?;
```

`allow_prefix` matches whole path segments: `web` covers `web` and `web.auth`,
but not `website`. Allowed keys are skipped during unknown-key reporting.

**Tune one source kind.** File and argv sources deny by default; environment
sources warn. During migration you can downgrade or upgrade a source without
touching the others:

```rust
let strict = Strict::default()
    .source(SourceKind::File, Severity::Warn)
    .source(SourceKind::Env, Severity::Allow);
```

**Replace tombstones with `retired` / `renamed_from`.** These attributes are
part of 1.2 and are the supported replacement for hand-written removed-key
maps:

```rust
#[derive(Debug, FromConfig)]
struct App {
    #[config(retired = ["old", "legacy"], level = "warn", message = "use `new`")]
    _old: (),
    #[config(renamed_from = "paths.old_dir")]
    dir: String,
}
```

`retired` accepts one key or a list of keys. `level` is `"error"` (default),
`"warn"`, or `"allow"`. `renamed_from` reads the old absolute key and emits a
warning; setting both the old and the new key is an error.

**Cover the whole file.** A report only checks keys under its loaded scope. For a
whole-file guarantee, use a root with `prefix = ""`. For multiple typed roots,
use pairwise disjoint prefixes and load each root with its own report.
Overlapping prefixes (for example a `prefix = ""` root and a `prefix = "web"`
root) require an allowlist on the outer root or a single combined root.

**Add CLI flags consumed outside cfg-rs.** `.args()` turns `--help` and
`--version` into the keys `help` and `version`; add them to `allow_key` if another
layer consumes them.

**Handle `cfg`-gated fields.** A field removed by `#[cfg(...)]` is undeclared in
that build. Add the corresponding prefixes to `allow_prefixes`, or keep the field
declared in every build.

### 1.3 `Option<T>` and empty values

The 2.0 rules are:

- An absent optional section is `None` unless the field has a default.
- A present section with a missing required field is an error.
- A present empty section (`section: ""`) is `Some(empty)`; if every field inside
  has a default, it is `Some(defaults)`.
- `{}`, `[]`, and `null` are indistinguishable from absent.
- `section: ""` is an explicit empty value: `Some(empty)` for containers,
  `Some("")` for strings, and `None` for other scalars.
- A field default on `Option<T>` applies when the key is absent and is ignored
  while the key is present.
- `port: ""` with a default falls back to the default; without a default it
  reports `empty value`, not `Configuration not found`.

If you relied on an absent section producing defaults, make the section
non-optional and put `#[config(default = ...)]` on its fields, or handle `None`
explicitly. Prefer `is_some()` / `unwrap_or_default()` over hand-written
`is_configured()` helpers; `Option` now distinguishes absent from invalid.

### 1.4 Transitional permissive policy

If you cannot fix every finding before upgrading, 2.0 still lets you attach a
custom policy. A permissive policy is a transition aid, not a supported
long-term mode:

```rust
let mut policy = Strict {
    presence: false,
    shapes: false,
    unknown_keys: Severity::Allow,
    ..Strict::default()
};
policy.source_policy = [
    SourceKind::File,
    SourceKind::Args,
    SourceKind::Inline,
    SourceKind::Env,
    SourceKind::Cargo,
    SourceKind::Program,
    SourceKind::Random,
    SourceKind::Other,
]
.into_iter()
.map(|kind| (kind, Severity::Allow))
.collect();

let config = Configuration::builder()
    .file("app.toml")
    .strict(policy)
    .build()?;
```

This is an approximation of 1.x, not a guarantee of identical behavior. Source
kinds are allowed individually because source-kind defaults take precedence over
`unknown_keys`. Prefer the dry-run path: enable `Strict::default()` in 1.2, fix
the findings, and let 2.0's default be a no-op.

## 2. Removed deprecated APIs (2.0)

These APIs are deprecated in 1.x and removed in 2.0:

| Removed in 2.0 | Deprecated since | Replacement |
| --- | --- | --- |
| `Configuration::register_prefix_env` | 1.1.0 | `Configuration::builder().env(prefix)` |
| `Configuration::register_file` | 1.1.0 | `.file(path)` or `.optional_file(path)` |
| `Configuration::register_random` | 1.1.0 | `.random()` |
| `Configuration::register_source` | 1.1.0 | `.source(source)` |
| `Configuration::register_kv` / `ManualSource` | 1.1.0 | `.values(...)` / `.set(...)` |
| `FromStrHolder<V>` | 1.2.0 | `ConfigFromStr<V>` |

For example:

```rust
// 1.x
let config = Configuration::new()
    .register_file("app.toml", true)?
    .register_prefix_env("APP")?;

// 2.0
let config = Configuration::builder()
    .file("app.toml")
    .env("APP")
    .build()?;
```

Builder order is precedence order: the first source wins. Put `.args()` and other
overrides before files and environment sources if they should win.

`FromStrHolder` is an alias for `ConfigFromStr`. Update both imports and
`as_type` strings; a string in an attribute is not a Rust `use` path:

```rust
// 1.x
use cfg_rs::FromStrHolder;
#[config(as_type = "FromStrHolder<SocketAddr>")]

// 2.0
use cfg_rs::ConfigFromStr;
#[config(as_type = "ConfigFromStr<SocketAddr>")]
```

## 3. Removed `coarsetime` feature (2.0)

The `coarsetime` feature is deprecated in 1.2 and removed in 2.0. In 1.2 it is
still available and `full` still enables it; only 2.0 removes it. It only
provides a `FromValue` impl for `coarsetime::Duration`; cfg-rs does not use it
internally. In 2.0:

- the `coarsetime` feature no longer exists;
- the optional `coarsetime` dependency is gone;
- `full` no longer enables it;
- the hidden `FromValue for coarsetime::Duration` impl is gone.

Remove the feature from your dependency declaration:

```toml
# 1.x
cfg-rs = { version = "1", features = ["coarsetime"] }

# 2.0
cfg-rs = { version = "2" }
```

If a field uses `coarsetime::Duration`, switch it to `std::time::Duration`, or
keep a local newtype that implements `FromValue` and convert at the boundary.
`std::time::Duration` already supports the same `"10m"` / `"123ms"` / `"1h"`
syntax.

## 4. Error type changes

### 4.1 Primitive parse errors (2.0)

In 1.2, a primitive `FromStr` failure keeps the `ConfigCause` variant and carries
the key in a private `KeyedCause` wrapper. In 2.0 the plan is to report it as
`ConfigParseError` with the key in the variant:

```rust
// 1.2: ConfigCause, key in the display
ConfigError::ConfigCause(_)

// 2.0: ConfigParseError, key in the variant
ConfigError::ConfigParseError(key, message)
```

During a transition, match both variants or compare the rendered message instead
of downcasting. The keyed `ConfigCause` payload is private, so
`downcast_ref::<ParseIntError>()` no longer succeeds in 1.2 even though the
variant is unchanged.

### 4.2 Error changes already landed in 1.2

These are not 2.0-specific, but they matter if you are upgrading from 1.1:

- `ConfigTypeMismatch` tuple order changed from `(key, expected, found)` to
  `(key, found, expected)`. The `Display` output is now correct. Update code that
  constructs or pattern-matches the variant.
- Primitive parse failures now wrap the cause in a private `KeyedCause`;
  matching `ConfigCause(_)` still compiles, but downcasting to the original
  parse error does not.

### 4.3 Possible new variants (2.0)

The 2.0 plan may add:

- `ConfigError::Multiple(Vec<ConfigError>)` for aggregated errors;
- `ConfigError::InvalidDefault(key, ...)` for invalid defaults.

The exact shape is not final. Add a wildcard arm to exhaustive `ConfigError`
matches now so a 2.0 addition is a compile-time no-op for you.

## 5. Feature and version notes

### 5.1 Already changed in 1.2

- `default-features = false` now selects the `no_std` build. If you disabled
  default features but still wanted `std`, add `features = ["std"]`.
- `--all-features` is invalid because it enables both `std` and `no_std`; use
  `--features full`.
- `from_static_map!` converts its pairs in declaration order instead of through
  a `HashMap`, so a key written twice keeps the first value (1.x kept the last).
  The macro is usable from `no_std` callers, and 1.2.1 restores the 1.x
  `to_string()` conversion, so owned and borrowed expressions both work again
  (1.2.0 required references).
- `#[validate(regex = "...")]` resolves the `regex` crate through `cfg-rs` as
  of 1.2.1 / `cfg-derive` 1.2.1, so enabling the `regex` feature no longer
  requires a direct `regex` dependency.

### 5.2 2.0 notes

- `coarsetime` is removed in 2.0; `full` no longer includes it. Other feature
  names are unchanged.
- `cfg-rs` 2.0 is expected to pair with `cfg-derive` 2.0. The exact pin in
  `cfg-rs` pulls the matching derive; if you depend on `cfg-derive` directly,
  upgrade both crates together.
- Strict is core and compiles in `no_std` builds; `no_std` still has no
  filesystem, environment, or argv sources.
- The 2.0 MSRV is whatever the 2.0 release notes state; do not assume it stays at
  the 1.2 value.

## 6. What does not change

- Missing optional sections remain optional.
- Maps and sequences still accept arbitrary child keys. Map keys are data, not
  schema; unknown-key reporting still applies to undeclared fields inside typed
  map values.
- `from_map!` / `from_static_map!` remain permissive unless strict is requested
  through an explicit `Configuration`.
- Validation rules on defaults still run.
- `get()` / `get_or()` still do not enumerate keys, so they still do not report
  unknown keys.
- `refresh()` still does not re-run unknown-key detection; the next
  `get_report` sees the refreshed source.

## 7. Migration checklist

- [ ] Upgrade to 1.2 and run your test suite.
- [ ] Enable `Strict::default()` in a branch and run the suite to collect
      findings before 2.0.
- [ ] Fix unknown keys in config files, or add `allow_key` / `allow_prefix`.
- [ ] Replace removed-key tombstones with `#[config(retired)]` and
      `#[config(renamed_from)]`.
- [ ] Audit `Option<T>` fields for absent-vs-invalid assumptions.
- [ ] Add `allow_key(["help", "version"])` for CLI flags consumed elsewhere.
- [ ] Add `cfg`-gated prefixes to the allowlist.
- [ ] Update `ConfigTypeMismatch` construction and matching (1.2).
- [ ] Stop downcasting `ConfigCause`; use the display or match both variants.
- [ ] Replace `register_*` calls with the builder.
- [ ] Replace `FromStrHolder` with `ConfigFromStr` in imports and `as_type`
      strings.
- [ ] Remove the `coarsetime` feature and migrate `coarsetime::Duration` fields.
- [ ] Upgrade `cfg-rs` and `cfg-derive` together.
- [ ] Re-run tests with `--features full` and, if applicable, `no_std`.

## See also

- [README.md](README.md) - current API and the 1.2 / 2.0 behavior table.
- [docs/cfg-rs-strict-validation-design.md](docs/cfg-rs-strict-validation-design.md) -
  strict mode contract, limitations, and the 2.0 plan.
- [docs/design-no-std.md](docs/design-no-std.md) - `no_std` feature model and the
  1.2 `default-features = false` change.
