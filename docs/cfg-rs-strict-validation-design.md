# cfg-rs Design Document: Strict Loading — Load Success Implies a Valid Configuration

- Status: Implemented (1.2, opt-in). M1–M5 from §11 are in the tree; M6–M7 stay
  future work.
- Date: 2026-11-28
- Target: cfg-rs 1.2 (opt-in) / 2.0 (default)
- Related: cfg-rs 1.1.1; consumer evidence from xn GOAL-207
- Supersedes: v1 of this document. The changes are listed in §15.

Revision history:

- v1: First proposal. Strict loading as a load-time policy, presence-aware
  `Option<T>`, shape validation, read-set based unknown-key detection, error
  aggregation, retired keys, validation diagnostics, and a 1.2/2.0 split.
- v2: Review revision. Resolves the internal inconsistencies and factual errors
  found in review: the inverted `ConfigTypeMismatch` message, the conflict
  between key-carrying parse errors and default-mode compatibility, the missing
  determinism rule, shape/unknown double reporting, empty-string semantics for
  `Option<Struct>`, source names that do not exist, origin tracking through
  cache/reload/`RefValue`, the `no_std` decision, and the entry-point/API
  definitions. Adds the scalar-receives-container shape rule, the fully-unread
  subtree compression rule, and a release-order note for `cfg-derive`.
- v3: Implemented M1–M5. Added implementation notes below, updated the API
  sketches to the names that shipped, and marked §12 as verified.

Implementation status:

- `configuration/strict.rs` holds `Strict`, `Severity`, `SourceKind`, `Origin`,
  `ConfigReport`, `UnknownKey`, and `ConfigIssue`.
- `configuration/storage.rs` holds the `HashSource` key store, origin interning,
  child enumeration, and the deterministic unknown-key walk.
- `configuration/mod.rs` holds `ConfigContext`, `IssueSink`, the builders, and
  the entry points.
- `cfg-derive` generates presence/shape/report-aware field parsing, retired and
  renamed keys, rule aggregation, `show_value`, and `custom_issues`.
- Deviations from the v2 sketches, all behavior-preserving:
  - The empty-value default is applied through
    `ConfigContext::without_field_default` and `ConfigContext::parse_default`
    (closures) instead of take/restore accessors; the default value never leaves
    the context.
  - `IssueSink` lives in `configuration` and is returned by
    `ConfigContext::issue_sink`; multi-issue struct validators use the
    `custom_issues` attribute key.
  - `get_predefined()` with a policy runs the report internally and returns its
    first error, so the first-error contract is shared with the aggregate path.
  - Source severity uses `SourceKind::default_severity` unless
    `Strict::source_policy` overrides it; `Strict::unknown_keys` is the fallback
    for a key with no origin.
  - Shape checks are emitted only under `ctx.strict_shapes()`; permissive loads
    skip the generated blocks entirely.
- Verification: `cargo test --workspace --features full`,
  `cargo clippy --all-targets --features full -- -D warnings`,
  `cargo clippy --features no_std -- -D warnings`,
  `cargo test --lib --features no_std,toml,json`, `deslop-please --features full`,
  `cargo fmt --all -- --check`, and the full `local_test.sh` matrix.
  The aggregate tests live in `tests/strict_mode.rs`.

---

## 1. Summary

cfg-rs is deliberately lenient today: unknown keys are ignored, container shape is
not checked, and an `Option<T>` section can silently become `None` when a required
field *inside* it is missing. A consumer can therefore load a configuration
"successfully" while a large part of the user's intent was dropped on the floor.

This RFC defines a strict loading mode with a single guarantee:

> If strict loading succeeds for a report scope, the configuration is valid
> within that scope: every key under `T::prefix()` was either read by a declared
> field, explicitly retired, or explicitly allowed; every value matched its
> declared type and shape; every validation rule passed; and all failures were
> reported together, not one per run.

"Valid" here means structurally and value-level valid: every key exists as
declared, has the declared shape and type, and satisfies its constraints.
Environment-dependent validity (does the referenced file exist, is the interface
up, is the peer reachable) cannot be decided while loading and remains the
consumer's responsibility. The consumer should run its semantic checks in the
same load entry point so that the end-to-end contract still holds.

Scope: a load is scoped by the key passed to `get_report`, or by `T::prefix()` for
the predefined entry points. Those entry points only enumerate keys under the
scope; keys outside it are not examined by that call. Multiple typed roots are therefore supported as long as their prefixes
are disjoint (the empty prefix contains every other prefix, so an unprefixed root
and any prefixed root overlap). A whole-file guarantee needs a root with prefix
`""`, or a verified partition of the file across scopes, which cfg-rs cannot
check. §5.9 lists the consequences.

The mode is additive in 1.x and becomes the default in 2.0.

### 1.1 Decisions requested

1. Approve the strict-mode direction and the 1.2 opt-in / 2.0 default split.
2. Approve the read-set approach for unknown keys (§5.4) over a schema-first
   implementation; schema generation stays a separate RFC.
3. Approve the v2 resolutions R1–R15 in §10. They close the review findings
   without changing the direction of v1; each one is a decision the
   implementation depends on.
4. Note the release-order constraint in §6.5: `cfg-derive` 1.2 generated code
   requires cfg-rs 1.2, so both crates are released together and consumers who
   pin `cfg-derive` directly must upgrade both.

---

## 2. Motivation

### 2.1 The consumer guarantee

A daemon that loads configuration once at startup (and on SIGHUP) wants this
contract:

```
load(config) -> Ok(T)   =>   T faithfully represents the user's file + env + argv
load(config) -> Err(e)  =>   e lists every problem that can be found without
                             touching the environment (files, interfaces, peers)
```

Today cfg-rs satisfies the first implication only for type errors on *scalar*
fields. For structural mistakes it returns `Ok` with a value that differs from
what the user wrote.

### 2.2 Consumer evidence (xn GOAL-207)

xn moved all value-level constraints to `#[validate]`, but still has to compensate
for cfg-rs behavior outside the derive:

- ~170 lines of hand-written YAML key scanner and a key allowlist for the `web:`
  section, because unknown keys are invisible (`xn-tui-bin/src/web/screens/config.rs`).
- 40+ `*_legacy` tombstone fields and explicit migration checks, because removed
  keys would otherwise be silently ignored.
- 22 `is_configured()` methods, because "section absent" and "section present but
  empty/defaulted" cannot be distinguished through `Option<T>`.
- Workarounds such as making every field of a DNS upstream optional, purely to
  avoid `Option<UpstreamConfig>` turning the whole section into `None` when one
  required field is missing (`xn-dns-bin/src/upstream/mod.rs`).
- Comments in the consumer code that document the behavior rather than fixing it
  (`src/core/utils/config/outbound.rs`: "`Option<Vec<T>>` is `Some([])` when
  omitted"; "a struct whose fields are all `Option` always parses successfully").

Every one of these is a symptom of the same missing capability: cfg-rs does not
distinguish "the user did not write this" from "the user wrote this and it did not
parse as declared".

---

## 3. Current Behavior (probed against the pre-strict tree)

The following table was produced with a small probe crate against the local
pre-strict source. Probe output for the new rows was added during the v2 review; see
§13. The `Option`, `Vec`, and struct-derive implementations were verified by
inspection to be identical in 1.1.1, so the results apply to both versions.

| User writes | Current result | Expected under strict loading |
| --- | --- | --- |
| `dns.clients[0]` without `name` (a required field of the element) | the whole `dns:` section becomes `None`; the feature is silently disabled | `dns.clients[0].name` is required |
| `outer: "garbage"` where `Outer` is a struct | scalar is ignored; struct is parsed from defaults | shape error: expected mapping |
| `list: "x"` where `list: Vec<T>` | `[]` | shape error: expected sequence |
| `list: {a: 1}` where `list: Vec<T>` | `[]` (string children are ignored) | shape error: expected sequence |
| `map: [1, 2]` where `map: BTreeMap<String, T>` | `{}` | shape error: expected mapping |
| `sec[0].a: 1` where `sec: Sec` is a struct | struct parsed from defaults | shape error: expected mapping |
| `name: {a: 1}` where `name: String` | `Configuration not found: name` (misleading key message) | shape error: expected scalar |
| `name: {a: 1}` where `name: Option<String>` | `None` (silent) | shape error: expected scalar |
| `typo_key: 1` | ignored | unknown key |
| two `#[validate]` fields both out of range | only the first is reported | both are reported |
| `port: "abc"` (`u16`) | `Configuration error caused by: invalid digit found in string` — no key | `port: ...` |
| `port: ""` when `port` has a default | `Configuration not found: port` (the key *was* written) | "empty value" or fall back to the default |
| `n: 1` where `n: bool` | message reads `expected Integer, found bool` | message reads `expected bool, found Integer` |
| `dns` absent, `Option<Dns>` whose fields all parse without a value (defaults, `Vec`, `Option`) | `Some(Dns { clients: [] })` | `None` |

Root causes:

1. `Option<V>` catches **any** `ConfigNotFound` and returns `None`
   (`src/configuration/value.rs`). It cannot tell "this key is absent" from
   "this section is present but a required child is absent".
2. The `FromConfig` impl generated for structs ignores its `value` argument and
   only reads child keys (`cfg-derive/src/lib.rs`). A scalar at a section key is
   never inspected.
3. `Vec` and `Map` `FromConfig` impls also ignore `value` and only inspect the
   *kind* of child keys they find. A sequence written as a mapping yields an empty
   `Vec`; a mapping written as a sequence yields an empty `Map`.
4. Nothing records which keys were actually read, so unknown keys are invisible.
5. Parsing stops at the first error. Primitive `FromStr` failures are wrapped with
   `ConfigError::from_cause`, which drops the key path.
6. Defaults are validated, but an explicitly empty value shadows a default and is
   then reported as "not found".
7. `ConfigTypeMismatch` stores `(key, found, expected)` but `Display` prints the
   second field as "expected" and the third as "found", so every type-mismatch
   message is inverted (`src/err.rs`).

---

## 4. Goals and Non-Goals

### Goals

- G1 **Presence**: `Option<T>` distinguishes "key absent" from "section present
  but invalid".
- G2 **Shape**: struct, sequence, mapping, and scalar mismatches are hard errors.
- G3 **Unknown keys**: strict mode reports every key that no declared field read.
- G4 **Aggregation**: all parse and validation errors are reported in one pass,
  each with a full key path.
- G5 **Retired keys**: first-class support for removed/renamed keys, replacing
  consumer tombstones.
- G6 **Diagnostics**: error messages contain the key, the offending value (where
  practical), and the violated constraint.
- G7 **Compatibility**: 1.x default behavior is unchanged except for documented
  diagnostic fixes; strict mode is opt-in. The strict machinery compiles in
  `no_std` builds but is inert unless enabled; only the predefined *builders*
  remain `std`-only.

### Non-Goals

- Semantic or environment-dependent checks (file existence, interface names,
  platform capabilities, cross-section references). Those stay in the consumer;
  cfg-rs only provides the custom-validator hooks for the checks that can be
  expressed from the typed config alone.
- serde compatibility or `serde(deny_unknown_fields)` semantics.
- JSON Schema / schema export (see §5.8; separate RFC).
- Hot-path performance work. Configuration parsing is a startup/refresh path.
- Per-file or per-key source policy. Policy is per source *kind*; a source that
  needs a different policy can expose a distinct name only if it maps to a
  different kind (§5.4.4). The read-set design's remaining scope limits are listed
  in §5.9.

---

## 5. Design

### 5.1 Strict policy and API

Strictness is a load-time policy, not a property of a type, so it lives on
`Configuration` (and its builders):

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Allow,
    Warn,
    Deny,
}

/// Classification of a [`ConfigSource::name`] for policy purposes.
///
/// `SourceKind::of` is the only mapping from names to kinds; it is documented
/// in §5.4.4 so consumers can reason about which policy applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceKind {
    File,
    Args,
    Env,
    Cargo,
    Program,
    Inline,
    Random,
    Other,
}

impl SourceKind {
    pub fn of(name: &str) -> Self { /* mapping from §5.4.4 */ }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// `ConfigSource::name()` of the source that first wrote the value.
    pub source: String,
}

#[derive(Clone, Debug)]
pub struct Strict {
    /// What to do with keys that were never read. Default: `Deny`.
    pub unknown_keys: Severity,
    /// Presence-aware `Option<T>` (§5.2). Default: `true`.
    pub presence: bool,
    /// Check struct/sequence/mapping/scalar shape (§5.3). Default: `true`.
    pub shapes: bool,
    /// Path prefixes that are always allowed (`app`, `cargo`, ...).
    pub allow_prefixes: Vec<String>,
    /// Individual keys that are always allowed (`help`, `version`, ...).
    pub allow_keys: Vec<String>,
    /// Per-source-kind override of `unknown_keys`.
    pub source_policy: BTreeMap<SourceKind, Severity>,
}

impl Strict {
    pub fn allow_prefix<I, S>(mut self, prefixes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allow_prefixes.extend(prefixes.into_iter().map(Into::into));
        self
    }

    pub fn allow_key<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allow_keys.extend(keys.into_iter().map(Into::into));
        self
    }

    pub fn source(mut self, kind: SourceKind, severity: Severity) -> Self {
        self.source_policy.insert(kind, severity);
        self
    }
}

impl Default for Strict {
    fn default() -> Self {
        Self {
            unknown_keys: Severity::Deny,
            presence: true,
            shapes: true,
            allow_prefixes: Vec::new(),
            allow_keys: Vec::new(),
            source_policy: BTreeMap::new(),
        }
    }
}
```

Precedence for unknown keys (from highest to lowest):

1. `allow_keys` (exact path) and `allow_prefixes` (path-prefix match) make the key
   `Allow`, and it is not listed at all. By default both match in canonical key
   form, so `max-connections` also allows `max_connections`; disabling
   `separator_equivalence` makes the match exact.
2. `source_policy[kind]` for the key's first-writer origin; when no entry is
   configured, the kind's default from §5.4.4 applies.
3. `unknown_keys` for a key with no origin.

`allow_prefix` matches on path segments: `app` matches `app` and `app.x` and
`app[0]`, but not `application`. A prefix also covers its whole subtree, so an
allowed prefix is never descended into for diagnostics.

```rust
impl Configuration {
    /// Set the strict policy for subsequent loads.
    pub fn strict(self, strict: Strict) -> Self;

    /// Parse and validate one subtree without stopping at the first error.
    pub fn get_report<T: FromConfig>(&self, key: &str) -> ConfigReport<T>;

    /// Parse and validate the predefined subtree without stopping at the first
    /// error.
    pub fn get_predefined_report<T: FromConfigWithPrefix>(&self) -> ConfigReport<T>;
}

pub struct ConfigReport<T> {
    /// `Some` only when every declared field parsed and every rule passed and
    /// no `Deny` unknown key was found.
    pub value: Option<T>,
    /// Parse and validation failures, in declaration order.
    pub errors: Vec<ConfigError>,
    /// Non-fatal issues (retired keys, renamed keys, ...), in declaration order.
    pub warnings: Vec<ConfigIssue>,
    /// Unknown keys that are `Warn` or `Deny`, sorted by path. `Allow` entries
    /// are not listed at all.
    pub unknown: Vec<UnknownKey>,
}

impl<T> ConfigReport<T> {
    pub fn is_ok(&self) -> bool {
        self.value.is_some()
            && self.errors.is_empty()
            && !self.unknown.iter().any(|key| key.severity == Severity::Deny)
    }
}

pub struct UnknownKey {
    pub path: String,
    pub origin: Option<Origin>,
    pub severity: Severity,
}

pub struct ConfigIssue {
    pub path: String,
    pub message: String,
    pub origin: Option<Origin>,
}
```

Both `ConfigurationBuilder` and `PredefinedConfigurationBuilder` forward
`.strict(...)`; the policy is stored on the `Configuration` they build. A typical
call site is:

```rust
let config = Configuration::with_predefined_builder()
    .set_dir(dir)
    .args()
    // cfg-rs seeds the keys it consumes itself (`app.*`, `env.prefix`, ...);
    // the allowlist is for CLI flags consumed outside cfg-rs.
    .strict(Strict::default().allow_key(["help", "version"]))
    .init()?;

let report = config.get_predefined_report::<RawConfig>();

if !report.is_ok() {
    for error in &report.errors {
        eprintln!("{}", error);
    }
    for unknown in &report.unknown {
        eprintln!("unknown key {} ({:?})", unknown.path, unknown.origin);
    }
    for warning in &report.warnings {
        eprintln!("warning at {}: {}", warning.path, warning.message);
    }
    return Err(/* aggregate into the consumer's error type */);
}
let raw = report.value.expect("value is Some when is_ok() is true");
```

`ConfigReport<T>` implements `Debug` without requiring `T: Debug` (it prints
`value: Some(_)` / `value: None`), so the type stays usable for non-`Debug`
configs.

#### 5.1.1 Entry points and what each one enforces

| Entry point | Presence (`Option`) | Shape | Aggregation | Unknown keys |
| --- | --- | --- | --- | --- |
| `get::<T>(key)` | policy* | policy* | no | no (lookup) |
| `get_or(key, def)` | policy* | policy* | no | no (lookup) |
| `get_report::<T>(key)` | yes | yes | yes | yes |
| `get_predefined::<T>()` | policy* | policy* | no | yes (first error) |
| `get_predefined_report::<T>()` | yes | yes | yes | yes |

\* when `.strict(...)` was configured; without a policy the permissive path is
used.

- The report entry points always apply at least `Strict::default()`; calling
  `.strict()` is only needed to change the policy. `.strict()` also affects
  `get` and `get_predefined`, so a policy is never silently ignored.
- `get`/`get_or` are single-key lookups. They apply presence and shape checks
  when a policy is configured, but they never enumerate the tree, because a
  lookup cannot know which sibling keys belong to the caller's type. Use
  `get_report` (or `get_predefined_report`) for a full load.
- `get_predefined()` keeps its signature and its "first error wins" behavior. It
  is a full-tree load of `T::prefix()`, so with a policy it enforces unknown keys
  as well: the first `Deny` unknown key becomes
  `ConfigParseError(path, "unknown key")`, while parse/validation errors keep
  their declaration order. It does not aggregate. This is the compatibility
  promise: existing callers see the same `Result<T, ConfigError>` type and the
  same first-error semantics.
- `get_report` is scoped: unknown-key detection only covers the subtree under
  `key`. `get_predefined_report` uses `T::prefix()`; a prefix of `""` covers the
  whole configuration. Keys outside the prefix are outside the report and are
  never validated by that call, which is what makes disjoint-prefix multi-root
  loads work.
- `refresh()` and `RefValue` use the policy captured at load time; unknown-key
  detection is not re-run on refresh (§6.4).

### 5.2 Presence-aware `Option<T>`

#### 5.2.1 Behavior

For `Option<V>` in strict mode:

1. If neither a value nor any child key exists at the current key, return `None`.
2. Otherwise parse `V` and **propagate nested errors**. Only a `ConfigNotFound`
   whose key is exactly the current key means "empty value at this key" and
   returns `None` (preserves the existing `--KEY=` semantics for scalars).
3. Shape errors (§5.3) are propagated.
4. A field-level `default` applies only when the key is absent. While the key is
   present the default is ignored: `Option` means "the user either wrote
   something or did not", and an explicit empty value is "wrote something"
   (§5.5.4).

```rust
impl<V: FromConfig> FromConfig for Option<V> {
    fn from_config(
        ctx: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError> {
        if ctx.strict_presence() {
            let present = ctx.is_present();
            if !present && !ctx.has_field_default() {
                return Ok(None);
            }
            // An explicit empty value stays "explicit"; a field default must not
            // silently turn `opt: ""` into `Some(default)`. An absent key with a
            // default keeps using that default, as it does in 1.x.
            let parsed = if present {
                ctx.without_field_default(|ctx| V::from_config(ctx, value))
            } else {
                V::from_config(ctx, value)
            };
            return match parsed {
                // "empty value at this key", e.g. `opt.port = ""`
                Err(ConfigError::ConfigNotFound(k)) if k == ctx.current_key_str() => Ok(None),
                other => other.map(Some),
            };
        }
        // legacy behavior, unchanged
        match V::from_config(ctx, value) {
            Err(ConfigError::ConfigNotFound(_)) => Ok(None),
            other => other.map(Some),
        }
    }
}
```

`is_present()` is public (doc-hidden) because consumer `FromConfig`
implementations use it:

```rust
/// `true` when a value exists at the current key or the key has at least one
/// child key. O(1): it does not build a key collector.
pub fn is_present(&self) -> bool {
    self.source.has_entry(&self.key)
}

/// `true` when the current key has registered child keys.
pub fn has_children(&self) -> bool {
    self.source.has_children(&self.key)
}
```

`HashSource::has_entry` checks the value map and the registered `sub_str` /
`sub_int` sets directly. The v1 sketch called `collect_keys().is_empty()`, which
allocates a `HashSet` per optional field and is not O(1); v2 removes that.

`Configuration::get_or` is implemented in terms of `get::<Option<T>>`, so it
inherits the fix: an absent key uses the fallback, a present-but-invalid section
returns the error instead of the fallback.

#### 5.2.2 Resulting semantics

| Configuration text | Strict `Option<Struct>` | Strict `Option<Vec>` | Strict `Option<Map>` | Strict `Option<String>` | Strict `Option<u16>` |
| --- | --- | --- | --- | --- | --- |
| section absent | `None` | `None` | `None` | `None` | `None` |
| `{}` / `[]` / `null` | `None` | `None` | `None` | `None` | `None` |
| `section: ""` | `Some(defaults)`* | `Some([])` | `Some({})` | `Some("")` | `None` |
| `section.a: 1` (valid) | `Some(parsed)` | `Some([..])` | `Some({..})` | shape error | shape error |
| `section: "garbage"` | shape error | shape error | shape error | `Some("garbage")` | parse error |
| `section.a: 1` (required `a` missing) | error | n/a | n/a | n/a | n/a |
| `section.b: 1` (unknown `b`, required `a` missing) | error: `section.a` required | n/a | n/a | n/a | n/a |

\* when every field of the struct has a default; a required field still reports
its own not-found error, because `section: ""` is an explicit (empty) section.

Notes:

- The `{}` versus absent distinction is not representable without changing the
  source adaptors. This RFC accepts `{}` == absent; documenting it is enough.
  `section: ""` remains distinguishable because it is a scalar value, and it is
  consequently `Some(empty)` for every container: an empty string is an explicit
  empty value, consistent with `Option<String>`. This is deliberate and is
  listed in §6.2 as a 2.0 note.
- For containers, empty string and empty container differ (`Some(empty)` versus
  `None`) only because the adaptors drop empty containers. R14 keeps that; a
  future adaptor marker could close the gap.
- `Option<()>` follows the same rule: absent → `None`, present → `Some(())`.
  This is a behavior change in 2.0 for users who used `Option<()>` as an
  existence marker (listed in §6.2).
- `Option<Result<T, ConfigError>>` keeps the current contract: the `Result`
  wrapper catches the error inside itself, so the outer `Option` sees `Ok`.

#### 5.2.3 Why this must be gated

The change is observable: callers that relied on `Option<AllDefaultsStruct>`
being `Some(defaults)` when the section was absent will now see `None`. In xn, the
22 `is_configured()` helpers exist precisely because of the old behavior, so the
consumer benefits, but other users may not. Gate it behind `Strict::presence` in
1.x and flip it in 2.0.

### 5.3 Shape validation

#### 5.3.1 Behavior

The four declared shapes must reject values (or child-key kinds) of the other
shapes:

| Declared | Value is scalar | Value has indexed children | Value has named children |
| --- | --- | --- | --- |
| struct | error (except empty string) | error | ok |
| `Vec<T>` | error (except empty string) | ok | error |
| `Map<String, T>` | error (except empty string) | error | ok |
| scalar (`FromValue`) | ok | error | error |

Mixed children are an error: for struct/`Map`, any indexed child is a shape
error; for `Vec`, any named child is a shape error even when indexed children also
exist. (v1 only rejected named children when no indexed child existed, which let
`list.a` plus `list[0]` slip through to the unknown-key pass with a confusing
message.)

#### 5.3.2 Implementation

Error construction is standardized on `(key, found, expected)`, matching the
existing tuple order used by `type_mismatch` and the tests:

```rust
impl ConfigContext<'_> {
    /// `expected`: "mapping", "sequence", or a scalar type label.
    /// `found`: `ConfigValue::type_name()` or a container kind label.
    ///
    /// Also marks the current key and all of its descendants as read in the
    /// report read set, so the same mistake is not reported again as an unknown
    /// key (§5.4.2).
    pub fn shape_mismatch(&self, expected: &'static str, found: &'static str) -> ConfigError {
        self.mark_subtree_read();
        ConfigError::ConfigTypeMismatch(self.current_key(), found, expected)
    }
}
```

`ConfigError`'s `Display` is corrected in the same release so that
`ConfigTypeMismatch(key, found, expected)` renders
`expected {expected}, found {found}` (§6.1). Existing pattern matches on the
tuple order are unaffected; message-based assertions are not (diagnostic fix).

Generated struct code (before parsing fields; the whole block is skipped when
the policy is permissive, so 1.x behavior is unchanged):

```rust
if ctx.strict_shapes() {
    if let Some(v) = &value {
        if !v.is_empty_str() {
            return Err(ctx.shape_mismatch("mapping", v.type_name()));
        }
    }
    let keys = ctx.collect_keys();
    if keys.int_key.is_some() {
        return Err(ctx.shape_mismatch("mapping", "sequence"));
    }
}
```

`Vec<T>`:

```rust
if ctx.strict_shapes() {
    if let Some(v) = value {
        if !v.is_empty_str() {
            return Err(ctx.shape_mismatch("sequence", v.type_name()));
        }
    }
    let keys = ctx.collect_keys();
    if !keys.str_key.is_empty() {
        return Err(ctx.shape_mismatch("sequence", "mapping"));
    }
}
```

`Map` is the mirror image. The scalar rule lives in the blanket `FromValue`
implementation, so every scalar type (including consumer `FromValue` impls)
gets it without changes:

```rust
impl<V: FromValue> FromConfig for V {
    fn from_config(ctx: &mut ConfigContext<'_>, value: Option<ConfigValue<'_>>) -> Result<Self, ConfigError> {
        match value {
            None if ctx.strict_shapes() && ctx.has_children() => {
                Err(ctx.shape_mismatch("scalar", ctx.children_kind())) // "mapping" | "sequence"
            }
            None => Err(ctx.not_found()),
            Some(ConfigValue::Str(v)) if v.is_empty() => Self::empty_value(ctx),
            Some(ConfigValue::StrRef("")) => Self::empty_value(ctx),
            Some(val) => V::from_value(ctx, val),
        }
    }
}
```

Notes:

- The adaptors register only child keys for containers and only a value for
  scalars, so the checks have no false positives. Null is ignored by the YAML,
  TOML, JSON and INI adaptors.
- Empty string keeps its "unset" meaning for containers to stay consistent with
  scalar fields: `list: ""` is an empty list, not an error. `section: ""` parses
  a struct from its defaults when every field has a default; a required field
  still reports its own not-found error.
- Both `ConfigTypeMismatch` arguments are `&'static str`, so no new error
  variant is needed.
- Shape checks also catch `sec[0].a` for a struct (`collect_keys().int_key` is
  `Some`) and `list.a` for a `Vec` (`str_key` is non-empty).
- `ConfigValue::is_empty_str()` and `type_name()` are small new helpers;
  `ConfigContext::children_kind()` returns `"mapping"` when the key has named
  children and `"sequence"` when it only has indexed children. No public type
  changes.
- A shape mismatch **consumes the whole subtree for unknown-key purposes**: when
  a struct/`Vec`/`Map` rejects its key shape, the read set is extended with that
  key and all of its descendants, so the report contains one shape error and not
  an additional unknown-key error for the same mistake.
- At the root of a report entry point the root value's shape error is recorded
  once by the entry point itself; it is never wrapped in a sentinel (§5.5.2).

### 5.4 Unknown keys

#### 5.4.1 Design: record what was attempted, not what was declared

Every key access goes through `ConfigContext::do_parse_config`. Recording the key
there requires **no derive changes** and naturally handles dynamic maps and
sequences:

1. In report mode, `ConfigContext` carries `Option<&ReadSet>`, where
   `ReadSet = RefCell<HashSet<Box<str>>>`. The `RefCell` makes the set shareable
   across nested contexts (core `core::cell::RefCell`, available in `no_std`).
2. `do_parse_config(partial_key, ...)` inserts the full current key into the
   `ReadSet` before looking up the value. This marks declared-but-absent fields as
   read as well.
3. Nested contexts created for `${...}` placeholder expansion share the same
   `ReadSet`; `parse_placeholder` therefore takes the policy/sink/read-set from
   its caller instead of constructing a bare context.
4. After parsing, enumerate the keys in `HashSource` under the report prefix and
   subtract the `ReadSet` (§5.4.2).
5. Compress each fully-unread subtree to its top-most key (§5.4.2).
6. Apply policy: `allow_prefixes`, `allow_keys`, and per-source severity
   (§5.4.4).

Maps and sequences iterate all their children, so every child of a declared map
or `Vec` is marked read. This is correct: arbitrary keys under a declared
`BTreeMap<String, T>` are legal. Unknown-key detection only flags keys that no
declared field (or map iteration) touched. It applies to the full-tree entry
points (`get_report`, `get_predefined`, `get_predefined_report`); `get(key)` and
`get_or` remain single-key lookups and do not enumerate the tree (table in
§5.1.1).

#### 5.4.2 Enumeration, compression, and determinism

`HashSource` stores a flat map from the path as written to a `HashValue` that
registers its children (`sub_str: HashSet<String>`, `sub_int: Option<usize>` where
the value is the child *count*). Enumeration is a recursive walk from the report
prefix:

```
# Bottom-up, one pass, memoized: is the key's own data (its value, or its
# whole child set) untouched?
fn fully_unread(key):
    if read.contains(key): return false          # the key itself was read
    if has_value(key):     return true           # its value was never consumed
    if !has_children(key): return true           # a structural leaf
    return all(fully_unread(child) for child in children(key))

# Top-down: report the shallowest fully-unread node and stop descending there.
fn walk(key):
    for child in sorted_children(key):           # strings lexicographic, then ints
        child_key = join(key, child)
        if allowed(child_key):                   # allow_keys / allow_prefixes
            continue
        if fully_unread(child_key):
            report(child_key)
        else:
            walk(child_key)
```

Consequences:

- A whole untouched section is reported once (`dnsx`, not
  `dnsx.clients[0].name`).
- A structural key that has at least one read child is not reported itself; the
  walk descends and reports only the unread branch (`app.typo`, not `app`). This
  is what keeps cfg-rs's own `app.*` / `env.prefix` keys from turning their
  parent into a false positive.
- A key whose own value was never consumed is reported even if something below
  it was read (this happens when a placeholder reads a sibling key). The value
  and the child set are separate data, so this is intentional.
- The bottom-up pass computes every node once; the top-down pass visits each
  node once, so enumeration is O(n) over the subtree.
- Ordering is deterministic: string children are sorted lexicographically before
  recursion, integer children are visited in index order, and the final
  `unknown` vector is sorted by path. Map-element parse errors are ordered the
  same way (the `Map` impls sort the collected keys before iterating), and `Vec`
  errors are in index order.

Determinism is an acceptance criterion (§12): `HashMap`/`HashSet` iteration order
must never leak into `errors`, `warnings`, or `unknown`.

#### 5.4.3 Origin tracking

To report *where* an unknown key came from and to apply per-source policy, the
internal value record gains an interned origin:

```rust
struct HashValue {
    value: Option<ConfigValue<'static>>,
    sub_str: HashSet<String>,
    sub_int: Option<usize>,
    origin: Option<OriginId>,   // index into HashSource::origins
}

pub(crate) struct HashSource {
    value: HashMap<String, HashValue>,
    origins: Vec<String>,       // interned source names
    name: String,
}
```

- `ConfigSourceBuilder` carries the current origin id; `prefixed_with(name)`
  interns `Configuration::add_source`'s `loader.name()`. Every
  `set`/`insert`/`insert_map`/`insert_array` call stamps the origin of the value
  it writes.
- Origin is recorded when a value is first written, matching first-writer-wins
  semantics. A structural key without a value takes the origin of its first
  value descendant; if it has none (impossible for a reported unknown key), the
  origin is `None`.
- `HashSource::load` writes through the destination builder, so the origin is the
  destination's `loader.name()`. `CacheConfigSource` caches the parsed values of
  its inner source, but it reports the inner source's name through `name()` and
  the destination builder stamps that name, so caching preserves the correct
  origin.
- `Configuration::reload` currently reuses one builder for every loader; it must
  set the origin per loader before each `load` call. `replace_values` moves the
  origin table together with the values.
- `Configuration` keeps no origin table of its own; the interner lives in
  `HashSource`, so refresh and replacement stay consistent.
- `Origin` is exposed in `UnknownKey.origin` and `ConfigIssue.origin`. `Deny`
  unknown keys are not duplicated into `ConfigReport::errors`; they are listed in
  `ConfigReport::unknown` and make `is_ok()` false. `get_predefined()` synthesizes
  `ConfigParseError(path, "unknown key")` from the first `Deny` entry because its
  signature has no report channel.

#### 5.4.4 Source names, kinds, and default policy

`SourceKind::of` maps the actual `ConfigSource::name()` values emitted by this
crate:

| Kind | Recognized names | Default policy |
| --- | --- | --- |
| `File` | names starting with `file:` | `Deny` |
| `Args` | `args` | `Deny` |
| `Inline` | names starting with `inline:` | `Deny` |
| `Env` | names starting with `prefix_env:` | `Warn` |
| `Cargo` | `cargo_env` | `Allow` |
| `Program` | `configuration`, names starting with `fixed:` | `Allow` |
| `Random` | `random_generator` | `Allow` |
| `Other` | everything else, including `builder` and custom sources | `Warn` |

Notes:

- The predefined builder's programming layer is named
  `fixed:FromProgram/CommandLineArgs`; the fluent builder's values are named
  `builder` (kind `Other`, default `Warn`).
- File names embed the path and the extension list
  (`file:<path>.[toml,tml]`), which is why policy is per kind and not per exact
  name. Per-file policy is out of scope (§4).
- `cache:` names never reach the policy: `CacheConfigSource::name` delegates to
  the wrapped source.
- v1 listed `env:*` as a source name and simultaneously proposed `Allow` for env
  in §5.4 and `Warn` in the open questions. v2 resolves both: the name is
  `prefix_env:*`, and the default is `Warn` (visible in the report, not fatal).
  Callers who want env typos to fail use
  `.source(SourceKind::Env, Severity::Deny)`.
- `Other` defaults to `Warn` so custom sources never fail a load silently but
  also never break it by default.

#### 5.4.5 Keys consumed by cfg-rs itself

The predefined builder injects and reads its own bookkeeping keys:
`app.dir`, `app.name`, `app.profile`, `env.prefix`, and
`app.sources.<format>.enabled` for each compiled format. Those reads happen
during `init`, before the consumer's report parse, so a per-parse read set cannot
see them. Without a fix, a strict predefined load would reject cfg-rs's own keys.

v2 seeds the report read set with the exact keys cfg-rs consumed:

- `Configuration` accumulates the keys in an internal
  `internal_keys: Vec<String>` at the points where `init` reads them (it does
  not seed a static list blindly: `env.prefix` is only recorded when `init`
  actually consults it). The list is fixed for the life of the configuration.
- `get_report`/`get_predefined_report` start from a read set containing
  `internal_keys`.
- The seed is exact keys, never prefixes. Auto-allowing `app` or `env` as a
  prefix would hide the consumer's own typos under those namespaces (a
  `#[config(prefix = "app")]` config would lose unknown-key detection
  entirely).
- Configurations built through `Configuration::builder()` have no internal keys.
- `PredefinedConfigurationBuilder::init` attaches the policy to the returned
  `Configuration` only after its own bookkeeping reads. The internal
  `get_predefined::<AppConfig>()`/`get::<Option<String>>("env.prefix")` calls run
  on a permissive configuration, so strict mode can never reject cfg-rs's own
  startup lookups. `ConfigurationBuilder::build` installs the policy at the end
  as well.

#### 5.4.6 False positives that must be handled

- **`cfg`-gated fields**: a field compiled out on this target (for example `vpn`
  when the `tun` feature is off) cannot mark its keys as read. The consumer must
  add those prefixes to `allow_prefixes`, or the derive must emit metadata for
  gated fields. Start with the allowlist; schema metadata can replace it later.
- **CLI flags consumed outside cfg-rs**: `--help`, `--version`, `--app.dir`.
  Add them to `allow_keys`. `CliArgsParser` turns every `--flag` into a
  configuration key (`--flag` → `Bool(true)`), so an unlisted flag becomes an
  unknown key; that is the intended `argv` policy.
- **Tombstones**: a `BTreeMap<String, ()>` tombstone reads all children, so
  unknown-key detection will not flag retired keys under it. This is why §5.6
  (retired keys) is a prerequisite for deleting tombstones.
- **Test fixtures**: `from_map!` / `from_static_map!` default to permissive. To
  exercise strict mode in tests, build a `Configuration` with `.strict(...)` and
  call `get_report`.
- **Placeholder targets**: `${other.key}` marks `other.key` read even if no
  declared field owns it. This is intended: a placeholder reference is a read.
- **`RefValue`**: the initial parse marks its key; refresh parses a single value
  and does not participate in unknown-key detection.

#### 5.4.7 Why not a derive-generated schema first

A schema (`const KEYS: &[KeyDef]`) can also drive unknown-key checks, but it must
model map wildcards, `Vec` indices, `as_type`, `cfg` gating, and flattened
prefixes. The read-set approach handles all of them for free and ships in 1.2.
Schema generation remains valuable for docs and tooling (§5.8), but it should not
block this work.

### 5.5 Aggregated errors

#### 5.5.1 Two layers

1. **Cheap layer (no report-mode plumbing)**: the generated validation block runs
   every rule of a field instead of returning at the first failure, and collects
   the failures. Primitive `FromStr` failures carry the key via a keyed cause wrapper
   (§5.5.3), and the `ConfigTypeMismatch` message is corrected (§6.1). This fixes
   "one error per run" for the most common cases and is the M1 deliverable.
2. **Report layer (derive change)**: each field is parsed into `Option<T>`; on
   error the error is pushed into a shared sink and the field is marked invalid.
   The struct is constructed only when all fields are `Some` and all rules passed.

#### 5.5.2 Generated code shape and the sentinel

```rust
let a = match ctx.parse_config::<A>("a", None) {
    Ok(value) => {
        let mut __cfg_failed = false;
        // For each rule, in source order:
        match validate::validate_range(&field_key, &value, Some(&1), Some(&10)) {
            Ok(()) => {}
            // In report mode `note_error` pushes and returns Ok(()); otherwise it
            // returns the error, so `?` preserves the fast path.
            Err(e) => { ctx.note_error(e)?; __cfg_failed = true; }
        }
        if __cfg_failed { None } else { Some(value) }
    }
    Err(e) => { ctx.note_error(e)?; None }
};
let b = match ctx.parse_config::<B>("b", Some(default_b)) {
    Ok(v) => Some(v),
    Err(e) => { ctx.note_error(e)?; None }
};
if let (Some(a), Some(b)) = (a, b) {
    let value = Self { a, b };
    let mut __cfg_issues = ctx.issue_sink();     // collects struct-level issues
    // struct-level `custom_issues` validators write into __cfg_issues
    // struct-level `custom` validators keep returning Result<(), String>
    __cfg_issues.finish()?;                      // Ok, the first error, or Reported
    Ok(value)
} else {
    Err(ctx.reported())
}
```

Details:

- `ConfigContext` holds `sink: Option<&ErrorSink>`, where
  `ErrorSink = RefCell<Vec<ConfigError>>`, shared by nested structs, placeholder
  contexts, and `IssueSink`. Report mode also carries a
  `warnings: Option<&RefCell<Vec<ConfigIssue>>>`.
- `note_error(e)` in report mode pushes `e` unless it is the already-reported
  `Reported` sentinel (those details are already in the sink) and returns
  `Ok(())`; otherwise it returns `Err(e)`. The derive-generated code uses it for
  parse errors and field rule failures, so a parent never has to branch on
  `is_reported` itself.
- `IssueSink` is the struct-level validator channel:
  - `error(path, message)` builds a `ConfigParseError`; in report mode it pushes
    every issue into the shared sink, in first-error mode it keeps the first one.
  - `warn(path, message)` pushes a `ConfigIssue` in report mode and logs it
    otherwise.
  - `finish(self)` returns `Ok(())`, the kept first error, or the `Reported`
    sentinel when the details are already in the sink. The generated code uses
    `finish()?` and never pushes the same issue twice.
- Nested `from_config` calls return the private `Reported` sentinel after
  pushing their own errors; the parent records the field as failed but does not
  push a duplicate (`ctx.is_reported(&e)`).
- Because `ConfigError` must not gain a public variant in 1.x, `Reported` is a
  private unit error wrapped as `ConfigError::from_cause(Reported)`; cfg-rs
  matches it via `downcast_ref::<Reported>()` internally. A public aggregate
  variant (`ConfigError::Multiple(Vec<ConfigError>)`) can be added in 2.0.
- The report entry point pushes a root shape error itself (there is no parent to
  note it) and skips any `Reported` that reaches it after the sink already holds
  the details.
- `Vec<T>` and `Map<String, T>` iterate all elements and collect all element
  errors instead of stopping at the first bad index; `Map` iterates its children
  in sorted key order (§5.4.2).
- `Option<T>` uses the presence logic from §5.2; an absent optional field is not
  an error.
- Ordering is deterministic: field declaration order (depth-first for nested
  structs), then element/index order, then lexicographic map-key order. Unknown
  keys are a separate sorted vector (§5.4.2).
- `get_predefined()` keeps returning the first error for compatibility. Without
  a policy it has no sink, so `note_error` propagates immediately; with a policy
  it runs the report internally and returns the first error (parse/validation
  order, then the first denied unknown key).
- In report mode, every rule of a field runs even after one fails. Rules are
  pure by contract (`fn(&T) -> Result<(), String>`), so this is safe.

#### 5.5.3 Primitive errors carry the key without changing the variant

v1 proposed routing primitive parse failures through `context.parse_error`,
which changes the returned variant from `ConfigCause` to `ConfigParseError` and
therefore contradicts the "no behavior change in default mode" promise and the
existing tests that match `ConfigCause`. v2 keeps the variant and adds a keyed
payload:

```rust
#[derive(Debug)]
struct KeyedCause {
    key: String,
    cause: Box<dyn Error + 'static>,
}

impl Display for KeyedCause {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "for key '{}': {}", self.key, self.cause)
    }
}
impl Error for KeyedCause {}

// in the integer/float/FromStringValue impls:
value.parse::<$x>()
    .map_err(|e| ConfigError::from_cause(KeyedCause::new(context.current_key(), e)))?;
```

- `ConfigError::ConfigCause(Box<dyn Error>)` stays exactly as it is; consumers
  that match `ConfigCause(_)` are unaffected.
- The message becomes
  `Configuration error caused by: for key 'port': invalid digit found in string`.
- In 2.0, primitive failures become `ConfigParseError` with the key in the
  variant (§6.2), which is cleaner but breaking for `ConfigCause` matchers.

#### 5.5.4 Empty value semantics

`port: ""` should not be reported as `Configuration not found`. The rule is:

1. In strict mode, an explicit empty string on a field whose type uses the
   default `FromValue::empty_value` (every non-string scalar, including
   user-defined `FromValue` types that do not override it) is resolved as
   follows:
   - if the field has `#[config(default = ...)]`, parse the default;
   - otherwise report `ConfigParseError(key, "empty value")`.
2. String and `Option<String>` keep the existing behavior (empty string is a real
   value). Containers keep the existing behavior (empty string is an empty
   container).
3. `Option<V>` ignores the field default while the key is present, and still
   uses it when the key is absent (§5.2.1): `option_u16: ""` stays `None`,
   `opt: ""` with a `default` stays `None`, and an absent `opt` with a `default`
   is `Some(default)`.
4. The permissive (non-strict) path keeps today's behavior: empty shadows the
   default and the primitive reports `Configuration not found: <key>`.

Implementation: `do_parse_config` stores a cloned `ConfigValue<'static>` of the
field default in `ConfigContext` for the duration of the field parse (it already
has the value; `clone_static` exists). The blanket `FromValue` impl consults it in
`empty_value` before falling back to `not_found`. `Option` suppresses it for the
inner call with `without_field_default` (§5.2.1), and the default itself is
applied through `ConfigContext::parse_default`; it never leaves the context. This
keeps the public `parse_config` signature and all `FromValue` impls unchanged.

### 5.6 Retired and renamed keys

Consumer tombstones and hand-written migration checks should become declarative:

```rust
#[derive(FromConfig)]
#[config(prefix = "")]
struct RawConfig {
    // Removed section: any key under it is a migration error.
    #[config(retired = "base", message = "move each key to its one-level section")]
    _base: (),

    // Removed top-level keys.
    #[config(retired = ["console", "log_level"], level = "error")]
    _removed: (),

    // Renamed scalar: read the old key as a fallback and warn.
    #[config(renamed_from = "paths.old_dir")]
    dir: String,
}
```

Semantics:

- `retired` accepts a key or a list of keys, relative to the struct prefix.
  During parse, if the key has a value or children, mark the key and all its
  children as read (so unknown-key detection does not report them twice) and
  report according to `level` (default `"error"`):
  - `level = "error"` → `Severity::Deny`: push
    `ConfigParseError(path, message)` into `errors`; `value` becomes `None`.
  - `level = "warn"` → `Severity::Warn`: push a `ConfigIssue` into `warnings`.
  - `level = "allow"` → `Severity::Allow`: no report entry; the key is only
    marked read.
- `retired` requires the consumer to enumerate removed keys. That is intentional:
  "this key used to be valid" is not derivable from the current schema.
- A `retired` field is a marker: the derive does not emit a normal parse for it,
  the field must be `()` and is constructed as `()`, so it participates in the
  struct literal without storing anything. This keeps the declaration close to
  the replacement. A struct-level `#[config(retired(...))]` list is deferred to a
  follow-up; 1.2 supports field-level markers only.
- Retired keys are *not* readable as a fallback in 1.x; only `renamed_from` reads
  an old key. A future attribute can make a retired key readable if a consumer
  needs staged migration.
- `renamed_from` takes an absolute key path from the configuration root (for
  example `paths.old_dir`, independent of the struct prefix). The derive calls a
  new public (doc-hidden) entry point:

  ```rust
  impl ConfigContext<'_> {
      /// Parse a key rooted at the configuration root, sharing the current
      /// policy, read set, and sink. Used by `#[config(renamed_from = "...")]`.
      pub fn parse_absolute_config<T: FromConfig>(&mut self, key: &str) -> Result<T, ConfigError>;

      /// `true` when the absolute key has a value or child keys. Used by the
      /// derive to detect that both the old and the new key are present.
      pub fn is_present_absolute(&self, key: &str) -> bool;
  }
  ```

  Behavior:
  - new key present, old key absent → use the new key, no warning;
  - new key absent, old key present → read the old key, emit a `Warn`
    `ConfigIssue` whose path is the new key and whose message defaults to
    `renamed from <old key>`, and mark the old key read;
  - both present → error (`ConfigParseError(new_key, "both <old> and <new> are set")`);
  - both absent → the field's normal path (default or not-found error).
  The derive emits the "both present" check before accepting the new value; the
  old-key presence test is `is_present_absolute(old)`, which does not parse.
- Warnings are rendered by `get_report`/`get_predefined_report`. `get_predefined()`
  has no warning channel; it logs them at `log::Level::Warn` when the `log`
  feature is enabled and otherwise drops them. This asymmetry is documented in
  the method's docs.
- `retired` and `renamed_from` do not interact with shape checks: they are marker
  reads, not parsed values.

### 5.7 Validation diagnostics

- `validate_range` / `validate_length` / `validate_bytes` / `validate_size`
  messages state the violated bound: `must be <= 10`, not `must be <= max`. The
  derive already prefixes the rule label (`range(min = 1, max = 10)`), so the
  final text carries both the rule and the bound; direct helper users benefit
  too. This is a message-text change; it is not gated by strictness and is
  recorded in the 1.2 changelog (§6.1).
- `one_of` includes the actual rejected string: `value must be one of ["a", "b"],
  found "c"`. The helper already receives the value as `&str`, so this needs no
  `Debug` bound and is not opt-in.
- Generic value-bearing rules (range/length/bytes/size) can include the actual
  value with `Debug`, which is opt-in per rule:
  `#[validate(range(min = 1, max = 10), show_value)]`. `show_value` applies to
  the preceding rule, like `message`; using it before any rule is a compile
  error, and at most one `show_value` is accepted per `#[validate(...)]`
  attribute (the same restriction `message` has today). The public helpers keep
  their current signatures;
  the derive generates calls to new internal helpers that carry a `T: Debug`
  bound only when `show_value` is present.
- Struct-level `custom` validators should be able to report multiple issues with
  paths. Because a function cannot implement both `Fn(&T) -> Result<(), String>`
  and `Fn(&T, &mut IssueSink)` behind one blanket adapter (coherence rejects the
  overlap), v2 adds a distinct attribute key instead of guessing the signature:

  ```rust
  #[config(validate(custom_issues = check_cross_field))]
  struct Cfg { /* ... */ }

  // `IssueSink` is the same report sink used for parse errors; paths are
  // relative to the struct prefix.
  fn check_cross_field(cfg: &Cfg, sink: &mut IssueSink<'_>) {
      if cfg.a > cfg.b {
          sink.error("a", "must be <= b");
      }
      if cfg.mode == "x" && cfg.b == 0 {
          sink.warn("b", "ignored when mode = x");
      }
  }
  ```

  `IssueSink::error` pushes every `ConfigParseError` into the sink in report
  mode and keeps the first one otherwise; `IssueSink::warn` pushes a
  `ConfigIssue` in report mode and logs it otherwise (§5.5.2). The existing
  `custom = path` form stays as a `fn(&T) -> Result<(), String>` convenience
  wrapper.
- Validators run after all fields parse, so they see the complete struct.
- Field-level `#[validate(custom = ...)]` stays `fn(&T) -> Result<(), String>`;
  multiple rule failures on one field are collected in report mode (§5.5.2).

### 5.8 Schema export (future, separate RFC)

The derive already parses a `desc` attribute and then never uses it
(`cfg-derive/src/lib.rs`, `FieldInfo::desc`). Finish it as part of a
`ConfigSchema` trait:

```rust
pub struct KeyDef {
    pub path: &'static str,       // "dns.clients[].name", "*" for map keys
    pub ty: &'static str,
    pub required: bool,
    pub default: Option<&'static str>,
    pub desc: &'static str,
    pub retired: bool,
}

pub trait ConfigSchema {
    const KEYS: &'static [KeyDef];
}
```

Uses:

- Documentation generation / validation (`docs/configuration.md` in consumers).
- TUI or web form generation.
- An alternative, compile-time unknown-key check (once `cfg` gating and map
  wildcards are modeled).
- `--print-config-schema` for operators.

This is not required for the strict guarantee; the read-set implementation in
§5.4 is independent and ships first.

### 5.9 Known limitations of the read-set design

These are accepted for 1.2. A report scope is the key passed to `get_report`, or
`T::prefix()` for the predefined entry points, and the guarantee is per scope. Multiple typed roots with pairwise disjoint prefixes are fully
supported: each report only examines its own subtree, so it never sees the other
root's keys. The limits below are the overlapping-scope case, scope coverage, and
a few explicit exemptions.

- **Overlapping report scopes.** The read set is per parse. If two roots' prefixes
  nest (one prefix is a prefix of the other, including two `""` roots), the outer
  report covers the inner subtree and flags the inner type's keys as unknown,
  because its own parse never read them. Supported: one typed root per report
  scope, with disjoint prefixes across scopes. Nested structs inside one root are
  not separate scopes and have no such problem. cfg-rs's own
  `AppConfig`/`SourceOption` reads are seeded (§5.4.5) and do not count as a second
  root. A shared read set across overlapping scopes
  (`get_report_with(&ReadSet)`) is a possible follow-up, not part of 1.2.
- **Scope coverage.** Keys outside the loaded prefix are never checked by that
  report, so a strict success only guarantees validity inside the scope. A
  whole-file guarantee needs a root with prefix `""`. cfg-rs cannot verify that a
  set of disjoint prefixes covers every key, so coverage is the consumer's
  responsibility.
- **Reads outside the typed load.** A direct `config.get("x")` before or between
  report calls is not counted as a read; the consumer should route all reads
  through the typed load, as §2.1 already requires.
- **Refresh.** `refresh()` re-validates presence and shape for `RefValue`, but
  unknown-key detection runs only on the next `get_report`/`get_predefined`; a
  refreshed source is not rejected by `refresh()` itself.
- **Lookups.** `get`/`get_or` never enforce unknown keys, even with a policy
  (§5.1.1).
- **Empty containers.** `{}`/`[]`/`null` cannot be distinguished from absent, and
  `section: ""` is `Some(empty)` rather than `None` (R14).
- **`cfg`-gated fields.** They need consumer allowlists until schema metadata
  exists (§5.4.6).
- **Per-file source policy.** Not offered; policy is per source kind (§4).
- **Memory.** The read set allocates one boxed key string per read. This is
  accepted for a startup path and is not measured on very large configurations
  (tens of thousands of keys). Do not hash it to 64 bits (§7).

---

## 6. Compatibility and Migration

### 6.1 1.2: additive behavior, corrected diagnostics

- Default `Configuration` behavior is unchanged unless `.strict(...)` is
  configured. All new checks are gated by `Strict`.
- The public `ConfigError` enum is unchanged (no new variants); the new
  `KeyedCause` payload is private and boxed inside `ConfigCause`.
- `get_predefined()` still returns the first error (including the first denied
  unknown key when a policy is set).
- Documented diagnostic corrections in 1.2 (message text is not part of the
  stable API, but the changelog lists them):
  - `ConfigTypeMismatch` now renders `expected <expected>, found <found>` in the
    correct order. Pattern matches on the tuple are unchanged.
  - Primitive parse errors include the key in the `ConfigCause` display.
  - Range/length/bytes/size messages state the bound; `one_of` states the actual
    value.
- `no_std`: the strict machinery (`Strict`, `Severity`, `SourceKind`, `Origin`,
  `ConfigReport`, `get_report`, `get_predefined`, `get_predefined_report`) is
  compiled in both modes. Strict is inert until configured, and `no_std` has no
  filesystem/args sources, so the default policy is never applied implicitly.
  Only the predefined *builders* (`with_predefined`, `with_predefined_builder`)
  stay `std`-only, as today; `get_predefined` itself already exists in `no_std`.
  The derive emits the same code in both modes; the `ConfigContext` helpers exist
  in both and are no-ops when no policy is set.
- New public helpers (`ConfigContext::is_present`, `has_children`,
  `shape_mismatch`, `children_kind`, `parse_absolute_config`,
  `is_present_absolute`, `current_key_str`, `strict_presence`, `strict_shapes`,
  `has_field_default`, `without_field_default`, `parse_default`, `note_error`,
  `reported`, `is_reported`, `issue_sink`, `parse_absolute_config`,
  `check_retired`, `parse_renamed`) are additive; they are
  called by derive-generated code, so they must remain public (mark
  `#[doc(hidden)]` if desired). `IssueSink` and `Origin` are public types.

### 6.2 2.0: strict by default

In 1.x, `Configuration` without `.strict(...)` keeps the permissive path, while
`Strict::default()` already describes the recommended strict policy. In 2.0 the
implicit policy becomes `Strict::default()`:

- presence-aware `Option<T>` (absent section -> `None`)
- shape checks enabled for struct/sequence/mapping/scalar
- unknown keys denied for file/args/inline sources, warned for env
- `get_predefined()` still returns the first error, now including the first
  denied unknown key, and the permissive fallbacks listed below are removed

Document the breaking changes:

- `Option<AllDefaultsStruct>` is `None` when absent, not `Some(defaults)`; the
  same applies to `Option<Vec>`, `Option<Map>`, and `Option<()>`.
- A scalar at a section key is an error; a sequence at a mapping key is an error;
  a scalar type receiving a mapping or sequence is an error.
- Empty containers (`{}` / `[]`) and `null` are indistinguishable from absent.
  `section: ""` remains an explicit empty value (`Some(empty)` for containers,
  `Some("")` for strings, `None` for other scalars) per R5/R14.
- Unknown keys in files, argv, and inline sources fail the load within the loaded
  scope; env unknowns produce warnings. Whole-file coverage needs a `prefix = ""`
  root (R15).
- `port: ""` with a default falls back to the default instead of failing as
  "not found"; without a default it reports `empty value` instead of
  `Configuration not found`.
- `Option<T>` ignores a field default while the key is present.
- Primitive parse failures move from `ConfigCause` to `ConfigParseError` with the
  key (§5.5.3).
- If needed, `ConfigError::Multiple(Vec<ConfigError>)` and
  `ConfigError::InvalidDefault(key, ...)` are introduced in 2.0.

Consumers migrate by:

- replacing hand-written `is_configured()` helpers with `is_some()` (now
  meaningful) or `unwrap_or_default()`;
- replacing tombstone maps with `#[config(retired)]`;
- adding internal namespaces and `cfg`-gated prefixes to the allowlist;
- switching `get_predefined()` to `get_predefined_report()` where they want the
  full list of errors;
- adding `allow_keys` for CLI flags consumed outside cfg-rs.

### 6.3 What does *not* become invalid

- Missing optional sections remain optional.
- Maps and sequences still accept arbitrary child keys.
- `from_map!` / `from_static_map!` remain permissive unless strict is requested
  through an explicit `Configuration`.
- Validation rules on defaults still run (already true today); the difference is
  that an invalid default is reported as a schema issue rather than a user config
  issue. Consider a distinct `ConfigError::InvalidDefault(key, ...)` in 2.0.

### 6.4 Refresh and `RefValue`

- `Configuration::refresh` rebuilds the source from the loaders and re-stamps the
  origin per loader. Only the refreshed values and origin table are moved into the
  existing `Configuration`; its policy and `internal_keys` are unchanged. Read
  sets and sinks are per report call and are never stored on `Configuration`.
- Unknown-key detection is not re-run on refresh. A refresh can add or remove
  keys; the next `get_report` sees the new source and reports accordingly.
- `RefValue` captures the `Strict` policy at registration and re-parses its single
  key with it (presence and shape only; no sink, no read set). If the refreshed
  value is invalid, the old value is kept and `refresh()` returns the error. This
  keeps a `RefValue<Option<T>>` consistent with the initial load.
- `Configuration::get` with a policy creates a context with the policy and no
  sink/read set; it therefore applies presence and shape but never unknown-key
  detection (§5.1.1).

### 6.5 Release order and version coupling

`cfg-derive` 1.2 generates calls to the new `ConfigContext` helpers. Those
helpers do not exist in cfg-rs 1.1, so **derive 1.2 requires cfg-rs 1.2**. The
release therefore:

- bumps both crates to 1.2.0 in the same change (repo convention) and pins
  `cfg-derive = "=1.2.0"` in cfg-rs;
- publishes `cfg-derive` 1.2 first, then cfg-rs 1.2 (`cargo package` for cfg-rs
  verifies against the published derive);
- documents in both READMEs and changelogs that a consumer who depends on
  `cfg-derive` directly must upgrade both crates together. A consumer who only
  upgrades `cfg-rs` gets the matching derive automatically because of the exact
  pin.

The reverse direction stays compatible: cfg-rs 1.2 works with cfg-derive 1.1
generated code, because all new runtime APIs are additive. A type generated by the
old derive uses the first-error path, still marks its keys as read, and still gets
presence-aware `Option` and the scalar shape rule from the runtime; the container
shape checks and aggregation require the new derive-generated code.

---

## 7. Performance

- Strict-only allocations: one `ReadSet` per report parse (`HashSet<Box<str>>`)
  and one enumeration pass over `HashSource`. Configuration parsing is a
  startup/refresh path, not a per-packet path.
- Origin tracking is always on so that a policy can be attached or changed after
  sources were loaded: one `u32` per stored key plus one interned string per
  source. This is small and has no per-parse cost.
- Non-strict parses add no allocation: `note_read`, `note_error`, and the sink are
  branch/`None` checks; `is_present` uses O(1) direct lookups and never builds a
  key collector.
- `do_parse_config` already allocates/formats the current key for lookups; the
  read-set insert reuses that string.
- `Option`'s not-found check compares the borrowed current key
  (`current_key_str()`), so the common path does not allocate a `String` per
  optional field.
- Storing a field default in the context clones one `ConfigValue` per field that
  has a default; defaults are literals, so this is one small allocation per such
  field.
- `Vec`/`Map` report mode allocates one error per failing element; acceptable
  because failures are exceptional. Map key sorting is O(k log k) per map.
- Unknown-key enumeration sorts the string children and the final report; the
  sort is O(n log n) over the reported keys, which is well below the cost of
  reading the files.
- Do **not** replace the read set with 64-bit key hashes. A collision would make
  a written key look read and silently suppress an unknown-key error, which
  breaks the central guarantee. If memory ever matters, use a 128-bit hash or a
  sorted `Vec<Box<str>>`, and only after measuring.

---

## 8. Testing Strategy

### Unit tests (table-driven)

For each row of the §3 table (including the v2 rows: scalar-receives-container,
the corrected type-mismatch message, absent all-default `Option<Struct>`), assert
the strict error path, the error key, and the rendered message. Cover `Option`,
struct, `Vec`, `Map`, scalar, and nested combinations.

### Format matrix

The same logical configuration in YAML, TOML, JSON, INI, inline, env, args, and
`from_map!`. Shape and unknown-key rules must behave identically across adaptors.
Include: scalar at struct key, sequence at map key, mapping at `Vec` key,
sequence at scalar key, empty containers, `null`, and empty strings.

### Presence matrix

Absent / `""` / `{}` / `null` / scalar / sequence / mapping / partial / complete,
for `Option<Struct>`, `Option<Vec>`, `Option<Map>`, `Option<Scalar>`,
`Option<String>`, and `Option<()>`. Include `default` on the `Option` field to
assert both sides of R5: a present empty value does not fall back to the default,
and an absent key still uses it.

### Shape

- Every row of §5.3.1, including mixed children (`list[0]` plus `list.a`).
- Shape mismatch produces exactly one error and no unknown-key error for the same
  subtree.
- Root-level shape mismatch is recorded once.
- Empty string is accepted for containers, rejected for non-empty scalars.
- With a permissive policy (no `.strict(...)`), every shape row keeps today's
  behavior; the generated shape blocks are skipped entirely.

### Unknown keys

- File/args/inline: deny by default; env: warn; cargo/program/random: allow;
  other: warn.
- `allow_prefixes` segment matching (`app` matches `app.x`, not `application`)
  and subtree skipping.
- `allow_keys`.
- Map children and `Vec` elements are not flagged.
- `cfg`-gated field allowlist.
- Origin appears in the report and matches the first writer.
- Fully-unread subtree compression; a parent with read children is not reported;
  an unknown leaf under a read parent is reported at the leaf.
- `internal_keys` seeding for predefined configurations; a consumer typo under
  `app.*` is still reported.
- `.strict(...)` on the predefined builder does not make `init` fail on its own
  `app.sources.*` / `env.prefix` bookkeeping (the policy is attached after those
  reads).
- The overlapping-scope limitation of §5.9: two types with overlapping prefixes
  (including both unprefixed) make each other's keys appear unknown; assert the
  documented failure and the disjoint-prefix workaround.
- `Deny` unknown keys appear in `unknown` and in `is_ok()`, but not in `errors`.
- `get_predefined()` with a policy fails on the first `Deny` unknown key;
  `get`/`get_or` do not enumerate and therefore do not.
- Scoped report: keys outside the prefix are not reported; a root with a prefix
  does not see its siblings.
- Nested prefixes: a `""` root and an `"app"` root loaded separately report the
  other's keys (the documented overlapping-scope failure).
- Determinism: two sources with different insertion orders produce identical
  sorted `errors` and `unknown` vectors.

### Aggregation

- Two invalid fields ⇒ two errors.
- Nested struct with two invalid fields ⇒ two errors.
- Two bad elements in a `Vec` ⇒ two errors, index order.
- Two bad elements in a `Map` ⇒ two errors, sorted key order.
- Multiple rules on one field ⇒ all rule failures.
- Deterministic ordering.
- No duplicate errors from nested `Reported` propagation.
- Struct-level `custom_issues` with two issues ⇒ two entries; `custom` keeps its
  single-result contract.
- Primitive parse error variant is still `ConfigCause` in 1.2, with the key in the
  message.

### Retired keys

- Retired key present ⇒ report entry with message and severity: an error for
  `level = "error"`, a warning for `level = "warn"`.
- A retired key at `level = "error"` does not also appear in `warnings`.
- Retired key absent ⇒ no issue.
- Both `renamed_from` and new key present ⇒ error.
- Retired keys do not appear as unknown.
- `level = "allow"` marks the key read without a report entry.
- Warnings are visible through the report entry points and logged from
  `get_predefined()`.

### Compatibility

- The entire existing test suite passes with strict disabled.
- Golden tests for `get_predefined()` first-error behavior.
- Golden tests for the corrected `ConfigTypeMismatch` display and keyed cause.
- `no_std` compile tests (`cargo check --features no_std`, the `no_std/` fixture)
  and strict unit tests under `cargo test --lib --features no_std,toml,json`.
- Release-order check: `cargo package` for cfg-rs against the published
  cfg-derive 1.2.

### Property-based tests

Generate random key trees over a fixed corpus of derived structs (derives are
compile-time, so structs cannot be generated at runtime). Assert:

- strict report never panics;
- `value.is_some()` ⇒ every leaf key was read, allowed, retired, or only a
  `Warn`-level unknown (no `Deny` entry remains);
- unknown set is a subset of the generated keys;
- `is_ok()` ⇒ `errors.is_empty()`;
- default mode result is unchanged by the presence of the strict machinery;
- report ordering is stable across runs for the same input.

---

## 9. Alternatives Considered

1. **serde + `deny_unknown_fields`.** cfg-rs intentionally avoids serde; serde
   cannot express placeholders, layered sources, defaults the same way, and
   `deny_unknown_fields` does not solve `Option` presence or shape errors.
2. **Derive-generated schema only.** Cleaner on paper, but must model map
   wildcards, `Vec` indices, `cfg` gating, `as_type`, and prefixed flattening.
   The read-set approach handles dynamic keys for free and needs no derive change
   for unknown-key detection. Schema remains useful for docs (§5.8).
3. **Make `Option` presence-first unconditionally.** Correct, but breaking for
   users relying on `Some(defaults)`. Gate it in 1.x.
4. **Only report unknown keys in `check-config`.** The consumer wants one load
   path for startup, check, and refresh; a separate diagnostic path would drift.
5. **Warn instead of error for shape mismatches.** Shape mismatches are almost
   always silent feature loss; warning reproduces today's failure mode. Error is
   the point of strict mode.
6. **Per-source-name policy.** Rejected: `file:` names embed the path and the
   extension list, so exact-name policy is unusable and per-file policy is out of
   scope. Policy is per `SourceKind` (§5.4.4).
7. **Treat empty string as absent for containers.** Rejected: it would change
   non-`Option` `list: ""` from "empty list" to a missing-field error, and the
   container impls cannot tell "the user wrote an empty string" from "the
   adaptor dropped an empty container" without an adaptor marker. The asymmetry
   (`""` versus `{}`/`null`) is documented instead (§5.2.2).
8. **64-bit hashes for the read set.** Rejected: collisions could suppress an
   unknown-key error, breaking the central guarantee (§7).
9. **Reading primitive keys from the error's display.** Rejected: parsing error
   strings to recover keys is fragile. The key is carried in the `KeyedCause`
   payload instead (§5.5.3).

---

## 10. Resolutions

These are the v2 decisions. R1–R9 close the review blockers; R10–R15 close the
review's secondary items, the v1 open questions, and the scope model. Each needs
sign-off before implementation.

| ID | Resolution | Where |
| --- | --- | --- |
| R1 | `ConfigTypeMismatch` tuple order is `(key, found, expected)`; `Display` is corrected to print `expected {3}, found {2}`; `shape_mismatch(expected, found)` follows it. Diagnostic fix in 1.2. | §5.3.2, §6.1 |
| R2 | Primitive parse failures keep the `ConfigCause` variant and carry the key in a private `KeyedCause`; `ConfigParseError` is the 2.0 form. | §5.5.3, §6.2 |
| R3 | All report vectors are deterministically ordered: field declaration, `Vec` index, sorted map keys, sorted unknown paths. | §5.4.2, §5.5.2 |
| R4 | A shape mismatch consumes the whole subtree for unknown-key purposes, so one mistake yields one diagnostic. | §5.3.2 |
| R5 | Empty-string semantics: explicit value; `Some(empty)` for containers/strings, `None` for other scalars; `Option` ignores a field default only while the key is present; `{}`/`null`/absent are `None`. | §5.2.1, §5.2.2, §5.5.4 |
| R6 | Source policy is per `SourceKind`; file/args/inline deny, env warn, cargo/program/random allow, other warn. | §5.4.4 |
| R7 | Predefined configurations seed the exact internal keys cfg-rs consumed; no prefix auto-allow; unknown compression uses fully-unread subtrees. | §5.4.2, §5.4.5 |
| R8 | Origins are interned in `HashSource` and re-stamped per loader on cache/reload; the origin table moves with the values. | §5.4.3, §6.4 |
| R9 | Strict is core (`no_std` included) and inert by default; no `cfg` in the derive; only the predefined builders stay `std`-only. | §6.1 |
| R10 | Entry points are explicit about presence/shape/aggregation/unknown keys; `get`/`get_or` are lookups, `get_predefined()` is a first-error full load, report entry points aggregate and imply `Strict::default()`. | §5.1.1 |
| R11 | `renamed_from` uses an absolute-key parse helper; both-present is an error; retired `level` maps to `Severity`. Warnings are report-only (logged from `get_predefined`). | §5.6 |
| R12 | Empty value with a default falls back to the default in strict mode through a context-held default; `Option` suppresses it only while the key is present. | §5.2.1, §5.5.4 |
| R13 | The read set stays string-based in 1.x; 64-bit hashing is rejected. | §7, §9 |
| R14 | `{}`/`null` remain indistinguishable from absent; `section: ""` remains an explicit empty value. | §5.2.2 |
| R15 | The guarantee is per report scope (the `get_report` key, or `T::prefix()`); disjoint scopes are the supported multi-root form; a whole-file guarantee needs a `prefix = ""` root. | §1, §5.1.1, §5.9 |

v1 open questions, resolved:

1. **Empty containers distinguishable from absent?** No (R14).
2. **Empty string for a defaulted non-string field: default or error?** Default,
   strict mode only (R12).
3. **Unknown-key severity for `CFG_*` env vars?** `Warn` (R6).
4. **`Debug` bound for value-bearing validation messages?** Opt-in
   `show_value` for generic rules; `one_of` already has the string and needs no
   bound (§5.7; the public helpers keep their signatures).
5. **Naming: `Strict` / `Lint` / `ValidationPolicy` / `LoadPolicy`?** `Strict`
   (v2 keeps it; `Strict` also names the policy struct, and the field names make
   the scope explicit).
6. **Should `retired` keys be readable as fallback?** No; only `renamed_from`
   reads an old key (R11).
7. **Is the `ReadSet` memory acceptable?** Yes in 1.x; do not hash (R13).

Still open (not blocking M1/M2):

- Whether strict should become the default before 2.0. Proposal: no; 2.0 only.
- The exact 2.0 shape of `ConfigError::Multiple` and `InvalidDefault`.
- Whether `show_value` should be allowed on all rules or only value-bearing ones.
  Proposal: all rules with a `Debug` value.

---

## 11. Rollout Plan

| Milestone | Content | Compatibility |
| --- | --- | --- |
| M1 | Error plumbing: keyed `ConfigCause`, corrected `ConfigTypeMismatch` display, per-field rule collection, `ConfigContext` error sink, `note_error`/`reported`/`is_reported` | additive; diagnostic message fixes in default mode |
| M2 | `Strict` policy + `get_report` + `get_predefined_report` + presence-aware `Option` + shape checks (including the scalar rule) | opt-in |
| M3 | Read-set, origin tracking, unknown-key report, source kinds/policy, internal-key seeding, deterministic compression | opt-in |
| M4 | `retired` / `renamed_from` attributes, absolute-key parse, `IssueSink` for struct validators | additive |
| M5 | Validation message improvements, `show_value`, multi-issue custom validators | additive (diagnostic text) |
| M6 | 2.0: flip defaults, remove deprecated behavior, `ConfigError::Multiple` / `InvalidDefault` | breaking, major |
| M7 | `ConfigSchema` / docs generation | separate RFC |

Each milestone ships with the tests in §8 and updates the README/docs. M1–M5 are
independent enough to be reviewed separately, but M3 depends on M1's sink and M4
depends on M3's read marking. Release order and derive coupling are in §6.5.

---

## 12. Acceptance Criteria

Strict mode is complete when all of the following hold:

- [x] The §3 table produces errors (not silent defaults) in strict mode, with the
      documented key paths, including the scalar-receives-container rows.
- [x] `Option<T>` absent sections return `None` unless the field has a default;
      present-but-invalid sections return errors; the `""`/`{}`/`null` matrix
      matches §5.2.2 and R5.
- [x] A scalar, sequence, or mapping at the wrong container key is an error in
      every supported format, and a shape mismatch yields exactly one diagnostic.
- [x] Shape checks are gated by the policy: without `.strict(...)`, every §3 row
      keeps its current behavior.
- [x] `Option` keeps a field default for an absent key and ignores it for a
      present empty value.
- [x] Every key in the loaded scope of file/argv/inline sources is either read,
      retired, allowed, or reported as unknown; cfg-rs's own predefined keys are
      seeded. A `prefix = ""` root covers the whole file, and disjoint-prefix
      roots cover their own scopes without cross-reporting.
- [x] Multiple errors are returned in one call, deterministically ordered, with
      no duplicates, even for `HashMap`-backed sources.
- [x] Primitive type errors include the full key path without changing their
      `ConfigError` variant in 1.x.
- [x] Retired keys report their migration message and are not double-reported as
      unknown; `renamed_from` warnings are visible in the report.
- [x] The existing test suite passes unchanged with strict disabled (apart from
      the documented diagnostic message fixes).
- [x] `.strict()` on the predefined builder does not change `init`'s behavior.
- [x] `no_std` builds compile, expose the strict API, and remain permissive by
      default.
- [x] Documentation states precisely what strict mode does and does not
      guarantee (environment-dependent checks remain the caller's job), and the
      1.2/2.0 compatibility table (§6) is reflected in `README.md`.
- [ ] The release order in §6.5 is followed: cfg-derive 1.2 is published before
      cfg-rs 1.2, and both are bumped in the same change. (Versions and the exact
      pin are in the tree; publishing is the remaining release step.)

---

## 13. Appendix: Probe Results

The table in §3 was produced with a scratch crate depending on cfg-rs (local
pre-strict path). The 1.1.1 `Option`, `Vec`, and struct-derive implementations were
verified by inspection to be identical. Selected raw output from the original
probe:

```
outer-partial (missing required child)      -> OK outer: None
outer-scalar ("garbage")                    -> OK outer: None
list-scalar ("nope")                        -> OK list: []
list-as-map (list.a.y)                      -> OK list: []
map-as-list (map[0].y)                      -> OK map: {}
struct-as-list (sec[0].a)                   -> OK sec: defaults
unknown (typo_key)                          -> OK ignored
two-range (a=99, b=88)                      -> ERR only a
optlist-both-bad (name ok, y=abc)           -> ERR "invalid digit ..." (no key)
port-empty (default=1, port="")             -> ERR "Configuration not found: port"
```

Additional probes added during the v2 review:

```
get::<bool>("n") where n = 1                -> "expected Integer, found bool"      # inverted
get::<u8>("t") where t = true               -> "expected Bool, found u8"           # inverted
Option<Struct> absent, all-default struct   -> Some(Outer { d: "d", n: 1 })          # v1 §3 row
Option<Struct> with section = ""            -> Some(Outer { d: "d", n: 1 })          # §5.2.2 row
Option<Dns> absent                          -> Some(Dns { clients: [] })            # silent default
```

These results are the normative motivation for §5.2–§5.5.

---

## 14. Appendix: Consumer Impact (xn)

| Current workaround | Removed by |
| --- | --- |
| ~170-line YAML key scanner + `web:` allowlist | §5.4 unknown keys |
| 40+ `*_legacy` tombstone fields | §5.6 retired keys |
| 22 `is_configured()` methods | §5.2 presence-aware `Option` |
| DNS upstream "all fields optional" workaround | §5.2 presence-aware `Option` |
| `check-config` stops at the first cfg-rs error | §5.5 aggregation |
| `--bad-flag` silently accepted | §5.4 unknown keys (argv policy) |
| "`Option<Vec<T>>` is `Some([])` when omitted" comments | §5.2 presence |

---

## 15. Review Findings Incorporated in v2

| v1 finding | Resolution in v2 |
| --- | --- |
| `ConfigTypeMismatch` tuple/`Display` inverted; §5.3 sketch would emit reversed shape errors | R1, §3 row, §5.3.2, §6.1 |
| M1 key-carrying primitive errors change the variant and contradict "no behavior change" | R2, §5.5.3 |
| Deterministic ordering impossible with `HashMap`/`HashSet` iteration | R3, §5.4.2 |
| Shape error plus unknown-key error for the same subtree | R4, §5.3.2 |
| `Option<Struct>` with `section: ""` becomes `Some(defaults)`, absent from the v1 table | R5, §5.2.2 |
| Source names `env:*` / `cargo_env` policy mismatch; exact `file:` names unusable; cfg-rs internal keys not seeded | R6, R7, §5.4.4, §5.4.5 |
| Origins lost through `CacheConfigSource`, `reload`, `RefValue` | R8, §5.4.3, §6.4 |
| Strict declared `std`-only while the derive emits unconditional helper calls | R9, §6.1 |
| `get_predefined_report` signature vs `?` example; `strict(self)` forwarding; `get_predefined` ambiguity; absolute `renamed_from` | R10, R11, §5.1, §5.6 |
| `is_present` allocating a collector per optional field | §5.2.1, §7 |
| 64-bit read-set hashing unsound | R13, §7, §9 |
| Property tests cannot generate derived structs | §8 |
| Source policy exact/prefix precedence undefined; `allow_prefix` matching undefined | §5.1, §5.4.4 |
| `retired` level mapping and warning visibility undefined | R11, §5.6 |
| Validation message changes not scoped to a version | §5.7, §6.1, §6.2 |
| Release-order / derive coupling not stated | §6.5, §11 |
| v2 additions found while revising: scalar-receives-container was not a shape rule; `get_predefined()` under a policy must also fail on unknown keys or the central guarantee has a hole; struct-level `#[config(strict)]` contradicted "strictness is load-time"; `run_struct_checks` was invented API; the fully-unread compression rule was missing; `shape_mismatch` must consume the subtree; `Option` must keep a default when the key is absent | §3, §5.1.1, §5.2.1, §5.3.1, §5.3.2, §5.4.2, §5.5.2 |
| Residual limits not solved by v2: overlapping report scopes, keys outside the loaded scope, reads outside the typed load, refresh not re-running unknown detection, empty containers, `cfg`-gated fields, per-file policy, read-set memory | §4, §5.9, R15 |
