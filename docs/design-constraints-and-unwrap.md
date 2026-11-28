# Design: field constraints and automatic wrapper unwrapping (`as_type`)

Status: **Implemented** — M1 (wrapper unwrapping), M2 (constraint extensions)
and the M3 newtype-derive work have landed. The remaining M3 items are
deferred (see §8).

Implementation note: `ConfigUnwrap`, `#[config(as_type = "...")]`, the blanket
implementations, the new validation rules (`bytes`, `one_of`, `size`,
struct-level `custom`), rule-aware messages and compile-time regex checking are
in the tree, with runtime tests and examples. The repository no longer has an
active trybuild harness (`cfg-derive/tests_bak` is disabled), so compile-fail
coverage relies on rustc diagnostics; a UI-test harness can be reintroduced
later without changing this design. The `one_of` syntax is
`one_of = ["a", "b"]` / `one_of = "a"`, and `size` bounds are parsed at runtime
with the shared `ByteSize` grammar rather than duplicated in the macro.

Related code: `cfg-derive/src/lib.rs`, `src/validate.rs`, `src/lib.rs`, `src/configuration/value.rs`,
`src/value_ref.rs`, `src/configuration/value/byte.rs`, `docs/design-config-annotation.md`

Revision history:

- v1: Current-state audit; decision to keep the independent `#[validate]` attribute;
  planned constraint extensions (`bytes`, `size`, `one_of`, struct-level `custom`,
  better messages, compile-time regex checking); `ConfigUnwrap` trait and
  `#[config(as_type = "...")]`.
- v2: M1 implemented (trait, attribute, blanket impls, tests, example, docs and
  version bumps).
- v3: M2 implemented (`bytes`, `one_of`, `size`, struct-level `custom`,
  rule-aware messages, compile-time regex checking, struct-attribute panic
  fix); release version raised to 1.1.0.
- v4: M3 implemented the `ConfigUnwrap` derive for single-field structs and
  enabled `FromConfig` derivation for single-field tuple structs. Fallible
  unwrapping, metadata integration and error accumulation remain deferred.

---

## 1. Request and summary

The request has two parts:

- **A. Field constraints** such as length, numeric bounds and regular-expression
  matching, either folded into `#[config(...)]` or added as an independent
  `#[valid(...)]` attribute.
- **B. A wrapper-unwrapping trait**: a field annotated with
  `#[config(as_type = "WRAPPER_TYPE")]` is parsed as that wrapper type and then
  automatically unwrapped, so the field itself has the inner (plain) type and
  no manual `.into_inner()` calls are needed at every use site.

Findings from the current tree:

1. Part A is **already implemented** as a separate `#[validate(...)]` attribute
   (`src/validate.rs`, `cfg-derive/src/lib.rs`, `examples/validate.rs`,
   `src/test.rs`). It supports `range`, `length`, `not_empty`, `regex`
   (feature `regex`) and `custom`, with per-rule `message`.
2. Part B does **not exist** and is the genuinely new capability.
3. Part A still has concrete gaps (byte length, `ByteSize` bounds, enumeration
   membership, struct-level cross-field checks, compile-time regex checks, and
   a panic in struct-attribute parsing).

Recommendation in one sentence: **keep `#[validate]` as the independent
constraint attribute (do not fold it into `#[config]`, do not rename it to
`#[valid]`), extend it with the missing rules, and add a new public
`ConfigUnwrap` trait plus `#[config(as_type = "...")]`.**

---

## 2. Current state

### 2.1 What exists today

`#[proc_macro_derive(FromConfig, attributes(config, validate))]` parses field
attributes into `FieldInfo`; `build_parse_and_validate` emits one
`context.parse_config::<FieldTy>(key, default)?` call per field, followed by the
generated validation checks, then constructs the struct.

| Rule | Syntax | Supported values | Notes |
| --- | --- | --- | --- |
| `range` | `#[validate(range(min = 1, max = 10))]` | `T: PartialOrd` | Numbers, `Duration`; `NaN` is reported as "not comparable"; `ByteSize` does **not** implement `PartialOrd` |
| `length` | `#[validate(length(min = 1, max = 64))]` | `T: ValidateLength` | `String` counts **chars**, `Vec`/`HashMap`/`BTreeMap` count elements, `OsString`/`PathBuf` count lossy chars |
| `not_empty` | `#[validate(not_empty)]` | `T: ValidateLength` | `len != 0` |
| `regex` | `#[validate(regex = "^[a-z]+$")]` | `T: AsRef<str>` | Feature `regex`; patterns are cached in `OnceLock` statics, one per distinct pattern token stream |
| `custom` | `#[validate(custom = path)]` or `custom = "path"` | `fn(&T) -> Result<(), String>` | Field-level only |
| `message` | `#[validate(range(...), message = "...")]` | `LitStr` | Binds to the **preceding** rule in the same attribute; at most one message per rule |

Semantics already guaranteed by the current implementation:

- Validation runs **after** parsing, so values coming from `default = ...`
  and from placeholder expansion are validated too.
- For `Option<T>`, the rules run only when the value is `Some`; an absent
  optional field is not an error.
- The error type is `ConfigError::ConfigParseError(full_key, message)`; the key
  is the full path (`prefix.field`).
- Rules run in field-declaration order; the first failure returns immediately.
- Nested structs, `Vec<T>` elements and map values are validated automatically
  because their own `FromConfig::from_config` runs the child type's checks with
  the full key path. No `nested` rule is needed.

### 2.2 Gaps found in Part A

| # | Gap | Consequence |
| --- | --- | --- |
| A1 | `length` counts Unicode scalar values for strings | Byte-oriented limits (protocol headers, DB columns) cannot be expressed |
| A2 | No enumeration membership rule | Allowed-value sets need `regex` or a hand-written `custom` function |
| A3 | `range` does not work for `ByteSize` | `ByteSize` has no `PartialOrd`, and integer literals cannot infer to `ByteSize` anyway |
| A4 | No struct-level validation | Cross-field invariants (`start <= end`, `min <= max`) cannot be written |
| A5 | Default messages do not contain the bound | `"value must be >= min"` does not say which minimum; users must write `message` for every rule |
| A6 | Regex is only checked at runtime | A typo in a pattern becomes a runtime error (the `OnceLock` reports it at first parse) |
| A7 | `derive_config_prefix` uses `.unwrap()` on `parse_nested_meta` | An unknown struct attribute (`#[config(foo)]`) panics the proc macro instead of producing a spanned compile error; the error text still says `Only support prefix` although `crate` is supported |
| A8 | `Option<T>` + `not_empty` | An explicitly present empty string is an error, an absent field is not; this is correct but should be documented |
| A9 | Validation failures are first-error-only | No issue accumulation; acceptable for a config loader, documented as a non-goal |

### 2.3 Today's wrapper pain (motivating Part B)

A wrapper newtype is the idiomatic way to attach parsing/validation/redaction
to a single field. Without `as_type` the user must either put the wrapper in
the struct and unwrap at every use site:

```rust
struct App {
    password: SecretString,
}

impl App {
    fn password(&self) -> &str { self.password.as_str() }
}
```

or write a manual `FromConfig` for the whole struct. Neither is acceptable for
a derive-first crate. `as_type` fixes this at the derive layer:

```rust
#[derive(FromConfig)]
struct App {
    #[config(as_type = "SecretString")]
    #[validate(length(min = 8, max = 128))]
    password: String,
}
```

The field type is `String`; the wrapper is invisible after construction.

---

## 3. Decision for Part A: keep `#[validate]` independent

### 3.1 Do not fold constraints into `#[config]`

| Criterion | `#[config(...)]` | `#[validate(...)]` |
| --- | --- | --- |
| Meaning | Where the value comes from (`name`, `default`, `desc`, `sample`, `as_type`) | Whether the parsed value is acceptable |
| Failure mode | Missing value / parse error | Value is present but rejected |
| Namespace pressure | Would grow with every new rule | Flat rule list, easy to extend |
| Ordering | Key/default are evaluated before validation | Must run after parsing by definition |
| Tooling | Feeds metadata export (see `docs/design-config-annotation.md`) | Should not leak into exported templates |

Folding `range`/`length` into `#[config]` would mix "source" and "acceptance",
inflate an attribute that already has a metadata roadmap, and make it harder to
attach a `message` to one specific rule. The independent attribute is also
already shipped, documented in `README.md` and covered by tests.

### 3.2 Do not add `#[valid]`

`#[valid]` would be a pure alias of the shipped `#[validate]`:

- two names for one concept in every doc, error message and code review;
- `attributes(config, validate)` would need `valid` too, and
  `#[valid(...)]` + `#[validate(...)]` on the same field forces a precedence
  rule nobody needs;
- renaming instead of aliasing would be a breaking change for no benefit.

If the shorter spelling is desired later, the parser can accept `#[valid]` as
an alias, but this design does not recommend it.

### 3.3 Division of responsibilities

| Attribute | Responsibility |
| --- | --- |
| `#[config(...)]` | Source: key name, default, description/sample, wrapper type |
| `#[validate(...)]` | Acceptance: value rules and their messages |
| Doc comments (`///`) | Documentation fallback for `desc` (see the other design doc) |

---

## 4. Part A design: constraint extensions

### 4.1 Attribute summary after this design

Existing rules (unchanged syntax):

```rust
#[validate(range(min = 1, max = 65535))]
#[validate(length(min = 1, max = 64))]
#[validate(not_empty)]
#[validate(regex = "^[a-z0-9_]+$")]
#[validate(custom = check_workers)]
#[validate(range(min = 1), message = "port must be positive")]
```

New rules:

```rust
// A1: byte length (UTF-8 bytes for String; encoded bytes for OsString/PathBuf)
#[validate(bytes(min = 1, max = 255))]

// A2: membership in a set of string literals
#[validate(one_of = ["fast", "balanced", "slow"])]

// A3: ByteSize bounds with unit suffixes
#[validate(size(min = "1KiB", max = "64MiB"))]

// A4: whole-struct (cross-field) validation
#[derive(FromConfig)]
#[config(prefix = "app")]
#[validate(custom = check_window)]
struct WindowCfg {
    start: u64,
    end: u64,
}

fn check_window(cfg: &WindowCfg) -> Result<(), String> {
    if cfg.start > cfg.end {
        return Err("start must be <= end".to_string());
    }
    Ok(())
}
```

### 4.2 Semantics

| Aspect | Rule |
| --- | --- |
| Evaluation point | After the value (including `default`) is parsed and placeholder-expanded |
| Order | Field declaration order; inside one field, source order of rules; first failure wins |
| `Option<T>` | Rules are skipped when `None`; an empty present value is still checked |
| Nested types | Validated by the child type's own `from_config`; no extra annotation |
| `as_type` (Part B) | Rules apply to the **unwrapped** value (the field's declared type), never to the wrapper |
| Struct-level | `custom` only; runs once after `Self` is constructed, before returning |
| Error type | Remains `ConfigError::ConfigParseError(full_key, message)`; no new variant |
| Message precedence | Explicit `message` wins; otherwise the generated text includes the rule as written |

### 4.3 New rules in detail

#### A1. `bytes(min = ..., max = ...)`

Add a sibling trait to `ValidateLength`:

```rust
/// Byte length of a value.
pub trait ValidateBytes {
    fn validate_byte_len(&self) -> usize;
}

impl ValidateBytes for String { fn validate_byte_len(&self) -> usize { self.len() } }
impl ValidateBytes for OsString { /* as_encoded_bytes().len() */ }
impl ValidateBytes for PathBuf { /* as_os_str().as_encoded_bytes().len() */ }
```

`bytes` deliberately does not apply to `Vec<T>`: element count is already
`length`, and a generic "size in bytes" for arbitrary `T` would require
`size_of` semantics that do not match heap-allocated elements. If a collection
needs byte accounting, `custom` is the escape hatch.

Rationale for a separate rule rather than changing `length`: changing `length`
to bytes would silently break existing users who rely on character counts.

#### A2. `one_of = ["a", "b"]`

Helper:

```rust
pub fn validate_one_of<F: Fn() -> String>(
    field: F,
    value: &str,
    allowed: &[&str],
) -> Result<(), ConfigError>
```

The macro accepts an array of string literals (and a single string literal as
shorthand) and emits `&["fast", "balanced", "slow"]`. The field type must be
string-like (`String`; the generated code calls `.as_ref()` on the unwrapped
value). Numeric enumeration is intentionally out of scope: use `range` for
intervals or `custom` for arbitrary integer sets; supporting both through one
rule would need type-directed dispatch in the macro.

Error message: `value must be one of ["fast", "balanced", "slow"]`.

#### A3. `size(min = "1KiB", max = "64MiB")`

`ByteSize` is the crate's dedicated byte-count type, so it deserves a rule that
speaks its syntax. Two small changes:

1. Refactor `parse_byte_size_from_str` into a public, context-free parser:

   ```rust
   impl ByteSize {
       /// Parses a byte size such as `"1KiB"`, `"512"`, `"2mb"`.
       pub fn parse(input: &str) -> Result<Self, String>;
       /// Raw byte count.
       pub fn as_bytes(&self) -> u64;
   }
   ```

   Keep `FromValue for ByteSize` as a thin wrapper that maps the parse error via
   `context.parse_error(...)`.

2. Add the validation helper:

   ```rust
   pub fn validate_size<F: Fn() -> String>(
       field: F,
       value: &ByteSize,
       min: Option<&str>,
       max: Option<&str>,
   ) -> Result<(), ConfigError>
   ```

   Bounds are parsed once per call; `size` is a cold path, so this is
   acceptable. (An alternative would be to render `LitStr` bounds to `u64` at
   macro expansion time, but that duplicates the unit grammar in `cfg-derive`
   and lets the two parsers drift apart. Runtime parsing reuses one grammar.)

   Note: making `ByteSize` implement `PartialEq/Eq/PartialOrd/Ord` is useful on
   its own but does not make `range(min = 1024)` work, because integer literals
   cannot infer to `ByteSize`. Hence `size` with string bounds, not `range`.

#### A4. Struct-level `custom`

Allowed on the struct attribute, next to `prefix`/`crate`/`desc`:

```rust
#[validate(custom = check_window, message = "invalid window")]
```

Expansion:

```rust
let __cfg_value = Self { #(#fields,)* };
#crate_path::validate::validate_custom(
    || context.current_key(),
    &__cfg_value,
    #path,
)?;
::core::result::Result::Ok(__cfg_value)
```

Rules:

- Struct level supports `custom` and `message` only. `range`/`length`/`bytes`/
  `one_of`/`size` are field rules; accepting them at struct level would need a
  target field and adds no value.
- The function signature is `fn(&Self) -> Result<(), String>`, matching field
  `custom`.
- It runs after every field (and nested type) has parsed and validated, so it
  can rely on all invariants of the individual fields.
- The error key is the struct's own context key (`prefix` if present, otherwise
  the key the struct was loaded from).
- This is the recommended way to express cross-field constraints; it also
  keeps the rule list free of combinatorial `field_a <= field_b` attributes.

#### A5. Messages that contain the bound

Today the default message is `"value must be >= min"`, which is useless without
the bound. Proposal: when the user did not provide `message`, wrap built-in
rule errors with the rule source text as written:

```text
range(min = 1, max = 65535): value must be >= min
length(min = 8, max = 128): length must be <= max
bytes(min = 1, max = 255): byte length must be <= max
one_of(["fast", "balanced", "slow"]): value must be one of ["fast", "balanced", "slow"]
size(min = "1KiB", max = "64MiB"): byte size must be >= min
```

Implementation: `wrap_validate_call` already rewrites the error when a
`message` is present; extend it so the default branch maps
`Err(ConfigParseError(key, msg))` to
`Err(ConfigParseError(key, format!("{rule}: {msg}")))`. The rule text is
`quote!(#rule_tokens).to_string()` captured at expansion time, so this is
dependency-free and needs no `Debug` bound.

`custom` is exempt: its returned string is already the user's message and
prefixing it would only add noise.

This changes default error strings (not error variants). Tests that assert on
the full message must be updated; the key assertions stay valid.

#### A6. Compile-time regex checking

`cfg-derive` already has an optional `regex` dependency (feature `regex` is
forwarded from `cfg-rs`). When the pattern is a string literal, validate it at
macro expansion:

```rust
#[cfg(feature = "regex")]
if let Expr::Lit(ExprLit { lit: Lit::Str(pattern), .. }) = pattern_expr {
    if let Err(err) = regex::Regex::new(&pattern.value()) {
        return Err(Error::new(pattern.span(), format!("invalid regex: {err}")));
    }
}
```

- Literal patterns: compile error with a span on the literal.
- Non-literal expressions (constants, associated consts): keep the current
  runtime `OnceLock` path, which already reports `invalid regex: ...` on first
  use.
- No new feature flag: the check reuses the existing `regex` feature.
- Optional cleanup while touching this code: `std::sync::LazyLock<Regex>`
  (stable since 1.80, and this crate's MSRV is 1.85) would remove the
  `OnceLock<Result<Regex, String>>` dance. Not required for this design.

#### A7. Fix struct-attribute parsing

`derive_config_prefix` calls `attr.parse_nested_meta(...).unwrap()`. Replace the
`unwrap` with `?` propagation (change the function to return
`Result<Option<String>>`) and update the message to
`Only support prefix/desc/crate`. Consequences:

- `#[config(foo)]` becomes a spanned compile error instead of a proc-macro
  panic.
- The same function will parse struct-level `#[validate(...)]` in A4, so the
  error paths must be correct before that code is added.

`#[validate]` on a struct is currently **silently ignored** (struct attributes
are only inspected for `config`), which is another reason to handle it
explicitly rather than let typos pass.

### 4.4 Rejected alternatives for Part A

| Alternative | Why rejected |
| --- | --- |
| Fold rules into `#[config(range = ...)]` | Mixes source and acceptance; collides with the metadata roadmap; one `message` for several rules is ambiguous |
| Rename `#[validate]` to `#[valid]` | Breaking rename for a shorter word; alias adds two spellings for one concept |
| Implement constraints as a `Validated<T>` wrapper only | Forces the wrapper into the field type, which is exactly the pain Part B removes; field attributes are more ergonomic |
| Change `length` to count bytes | Silent behavior change; add `bytes` instead |
| Use `serde`/`validator` crates | Violates the crate's no-serde positioning; the existing rule set is dependency-free |
| Add `ConfigError::ValidationError` | Public enum without `#[non_exhaustive]`; adding a variant is semver-breaking for exhaustive matches. Keep `ConfigParseError` and put the rule in the message |
| Accumulate all validation errors | Changes the error model and `Result` shape; config loading should fail fast. Can be revisited as an opt-in reporting API |

---

## 5. Part B design: `ConfigUnwrap` and `as_type`

### 5.1 Trait

New module `src/unwrap.rs`, re-exported from the crate root and `prelude`:

```rust
/// Converts a configuration wrapper type into the plain value stored in a field.
///
/// Implement this for newtypes that add parsing, validation or redaction on top
/// of an inner configuration value, then annotate the field with
/// `#[config(as_type = "Wrapper")]` so the derive macro parses the wrapper and
/// unwraps it automatically.
///
/// The unwrap itself is infallible: every check belongs in
/// [`FromConfig::from_config`], where the failing configuration key is
/// available.
pub trait ConfigUnwrap: FromConfig {
    /// The type stored in the annotated field; it must match the field type.
    type Inner;

    /// Extracts the inner value.
    fn into_inner(self) -> Self::Inner;
}
```

Design points:

- **Supertrait `FromConfig`** guarantees the derive can parse the wrapper
  through the normal pipeline, with defaults, placeholders, source precedence
  and error keys all working unchanged.
- **Associated type `Inner`** is what makes the check exact: the derive emits a
  bound `W: ConfigUnwrap<Inner = FieldTy>`, so a mismatch is a compile error
  instead of a silent conversion.
- **Infallible `into_inner`** keeps the generated code simple and forces
  validation into `FromConfig`, where `ConfigContext` can attach the key. A
  fallible variant is discussed in §9 (open question 2).
- The method is named `into_inner`, not `unwrap`, to avoid confusion with
  `Option::unwrap`/`Result::unwrap` in generated and user code.

### 5.2 Implementations shipped by the crate

Blanket impls for the container types that have a meaningful "map the element"
semantics, so `as_type` composes with `Option`/`Vec`/`Result`/maps:

```rust
impl<T: ConfigUnwrap> ConfigUnwrap for Option<T> {
    type Inner = Option<T::Inner>;
    fn into_inner(self) -> Self::Inner { self.map(T::into_inner) }
}

impl<T: ConfigUnwrap> ConfigUnwrap for Vec<T> {
    type Inner = Vec<T::Inner>;
    fn into_inner(self) -> Self::Inner { self.into_iter().map(T::into_inner).collect() }
}

impl<T: ConfigUnwrap> ConfigUnwrap for Result<T, ConfigError> {
    type Inner = Result<T::Inner, ConfigError>;
    fn into_inner(self) -> Self::Inner { self.map(T::into_inner) }
}

impl<T: ConfigUnwrap, S: BuildHasher + Default> ConfigUnwrap for HashMap<String, T, S> {
    type Inner = HashMap<String, T::Inner, S>;
    // map over values
}

impl<T: ConfigUnwrap> ConfigUnwrap for BTreeMap<String, T> {
    type Inner = BTreeMap<String, T::Inner>;
    // map over values
}
```

Coherence: `Option`, `Vec`, `Result`, `HashMap` and `BTreeMap` are foreign
types, so a downstream crate cannot implement `ConfigUnwrap` for
`Option<LocalType>` itself (the orphan rule rejects it); these blanket impls
cannot conflict with user code.

`Result<T, ConfigError>` mirrors the existing `FromConfig` impl: a wrapper
error is captured by the field instead of failing the whole load, which is
useful for optional validation.

Ready-made wrapper for `FromStr` types:

```rust
impl<V, E> ConfigUnwrap for FromStrHolder<V>
where
    V: FromStr<Err = E> + 'static,
    E: std::error::Error + 'static,
{
    type Inner = V;
    fn into_inner(self) -> V { self.0 }
}
```

This gives users a zero-boilerplate path for existing `FromStr` types:

```rust
#[config(as_type = "FromStrHolder<SocketAddr>")]
listen: SocketAddr,
```

The crate's own `ByteSize` newtype also implements the trait, so a field can
opt into the raw byte count:

```rust
impl ConfigUnwrap for ByteSize {
    type Inner = u64;
    fn into_inner(self) -> u64 { self.as_bytes() }
}
```

`RefValue<T>` is intentionally **not** supported: it is a shared, refreshable
handle, so moving the inner value out (or replacing the handle with a plain
value) would silently break refresh semantics. A field cannot both be
refreshable and unwrapped to `T`.

### 5.3 Attribute syntax

Field level, inside the existing `#[config(...)]`:

```rust
#[config(as_type = "SecretString")]
password: String,

#[config(as_type = "Seconds")]
timeout: Duration,

#[config(as_type = "Option<Trimmed>")]
name: Option<String>,

#[config(as_type = "Vec<Port>")]
ports: Vec<u16>,

#[config(as_type = "HashMap<String, Port>")]
port_map: HashMap<String, u16>,
```

Rules:

- The value **must be a string literal** containing a valid Rust type.
  Rationale:
  - generic arguments contain commas, which the nested-meta parser splits on
    (`as_type = Option<Trimmed>` would be ambiguous);
  - paths such as `crate::secret::Secret` are parsed with `syn::parse_str::<Type>`;
  - the error span points at one literal, so diagnostics stay precise;
  - it matches the existing `#[config(crate = "...")]` convention.
- The type is resolved in the module where the struct is declared, exactly like
  a field type. `crate = "..."` (the crate-path override) does not affect it.
- The type may be a wrapper, a type alias, or a generic container of wrappers
  (`Option<W>`, `Vec<W>`, ...).
- `as_type` is per field. A struct-level form is not offered: it would be too
  coarse and would surprise on nested structs.
- Duplicate `as_type` follows the existing `name`/`default` behavior (last one
  wins). If strictness is preferred, duplicate detection can be added for all
  field keys at once, not only for `as_type`.

### 5.4 Generated code

For a field with `as_type` and no validation:

```rust
let password: String = {
    let __cfg_wrapped: SecretString = context.parse_config("password", None)?;
    fn __cfg_unwrap<W, T>(value: W) -> T
    where
        W: ::cfg_rs::ConfigUnwrap<Inner = T>,
    {
        <W as ::cfg_rs::ConfigUnwrap>::into_inner(value)
    }
    __cfg_unwrap::<SecretString, String>(__cfg_wrapped)
};
```

For `Option`/`Vec`, the same shape works because the wrapper type is the whole
container (`Option<Trimmed>`) and the blanket impls recurse:

```rust
let name: Option<String> = {
    let __cfg_wrapped: Option<Trimmed> = context.parse_config("name", None)?;
    /* same helper, W = Option<Trimmed>, T = Option<String> */
};
```

The helper function exists only for diagnostics. A plain
`<W as ConfigUnwrap>::into_inner(wrapped)` assignment also works, but its
mismatch error is a bare `expected String, found <W as ConfigUnwrap>::Inner`.
The bounded helper produces "the trait bound `W: ConfigUnwrap<Inner = String>`
is not satisfied" together with the actual `Inner`, which tells the user
exactly which type to fix. Each field's helper lives in its own block, so the
name never collides.

If the field also has `#[validate(...)]`, the existing validation block is
emitted unchanged after the parse/unwrap block; it operates on the unwrapped
value and the declared field type, so the current `Option` detection
(`option_inner(&field.ty)`) keeps working.

### 5.5 Semantics

| Aspect | Rule |
| --- | --- |
| Parsing | The wrapper is parsed by its own `FromConfig`, through `context.parse_config::<W>(key, default)`; source precedence, placeholders and error keys are unchanged |
| `default = ...` | The default is fed to the **wrapper**, not to the inner type. This guarantees wrapper invariants hold for defaulted values and avoids a second conversion path. Document that the default must use the wrapper's accepted syntax (for most wrappers this is the same textual form as the inner type) |
| Field type | Must equal `<W as ConfigUnwrap>::Inner`; enforced at compile time by the `Inner = FieldTy` bound |
| Validation | `#[validate(...)]` runs on the unwrapped value (the declared field type), after the unwrap. Wrapper-internal checks belong in the wrapper's `FromConfig` |
| `Option` | `as_type = "Option<W>"` on `Option<T>`: absence is still `None`, present values are parsed as `W` then unwrapped. Caveat: `Option<W>` converts only `ConfigNotFound` into `None`, so a wrapper that returns `ConfigNotFound` for an invalid value would silently become `None`; wrappers should return a parse error for invalid values |
| `Vec`/maps | `as_type = "Vec<W>"` / `"HashMap<String, W>"` with the blanket impls; children are parsed by `W::from_config` |
| Nested structs | Allowed: the wrapper may parse a table, as long as its `FromConfig` does so |
| `RefValue` | Not supported (see §5.2) |
| Lifetimes/borrowing | Wrapper types must satisfy the same `FromConfig` requirements as any field type; borrowed wrappers are effectively unsupported, as today |
| Metadata (`desc`/`sample`, future) | `kind`/`nested` should follow the **declared** (unwrapped) type, because that is the shape users consume; the value probe must parse through the wrapper. A future `ConfigFieldMeta` field could record the wrapper name for documentation |

### 5.6 Diagnostics

Planned compile errors:

| Situation | Error |
| --- | --- |
| Unknown field attribute | `Only support default/name/desc/as_type` (updated list) |
| `as_type` is not a string literal | `as_type must be a string literal containing a Rust type, e.g. as_type = "SecretString"` |
| Invalid type text | `as_type is not a valid Rust type: <syn error>` with the literal's span |
| Wrapper does not implement `FromConfig` | Rust's trait-bound error at the generated parse call, naming the wrapper |
| `Inner` does not match the field type | Rust's trait-bound error via the bounded helper, naming `W` and the expected inner type |
| `as_type` on a non-field (struct) | Rejected by the struct attribute parser with the updated allowed list |

Documentation requirements:

- The trait and attribute need doc comments and a runnable example
  (`CONTRIBUTING.md` rule).
- `README.md` gets a short "Wrapper types" subsection and one example.
- A new `examples/unwrap.rs` demonstrates: a validating newtype, a newtype for
  `FromStr`, `Option`/`Vec` composition, and `#[validate]` on the unwrapped
  value.

### 5.7 Rejected alternatives for Part B

| Alternative | Why rejected |
| --- | --- |
| Require `W: Into<T>` / use `From` | Too generic: many unrelated conversions exist; no place to document "this is a configuration wrapper"; no associated-type equality check, so a wrong conversion could silently compile |
| `Deref<Target = T>` | Cannot move the inner value out of the wrapper; also conflates borrowing with ownership |
| Associated type on `FromConfig` (`type Unwrapped = Self`) | Associated type defaults are unstable; it would force every impl in the crate and downstream to name it, a breaking change |
| A separate `ConfigMeta`-style trait without a supertrait | The derive then needs two bounds and users can implement unwrap for types that cannot be parsed; the supertrait makes the contract explicit |
| Function-based converter (`#[config(with = "parse_secret")]`) | Does not solve the "wrapper type in the config" case the user asked for; can be added later as an orthogonal feature |
| Fallible `unwrap_config() -> Result<Inner, ConfigError>` | Error keys are hard to attribute after parsing; validation belongs in `FromConfig`, which has the context. See open question 2 |
| Keep the wrapper in the field and add accessor generation | Does not remove the wrapper from the type; users still pay for it everywhere |
| Attribute named `wrap` / `via` / `parse_as` | `as_type` is the requested name and reads as "the field is this type in the configuration"; alternatives are not clearly better, so no alias is planned |

---

## 6. Compatibility and release

| Change | Impact |
| --- | --- |
| New public trait `ConfigUnwrap` + blanket impls | Additive, source compatible |
| New field attribute keyword `as_type` | Previously a compile error, now legal; no behavior change for existing code |
| New validation rules `bytes`, `one_of`, `size`, struct-level `custom` | Additive |
| Default validation messages gain a rule prefix | Message text changes only (the variant and key are unchanged); existing `message = ...` overrides keep working |
| `ByteSize::parse`/`as_bytes` | Additive public API; the internal parser was refactored, and every invalid input is now reported uniformly as `ConfigParseError` |
| Compile-time regex rejection | Previously accepted and failed at runtime; now fails at compile time for literal patterns |
| Struct `#[config(foo)]` | Was a proc-macro panic, now a proper spanned error |
| Versioning | Bump `cfg-rs` and `cfg-derive` to `1.1.0` in the same commit (repo convention). `cfg-rs` pins the derive crate with `=1.1.0`, so publish `cfg-derive` first |
| Dependencies | None added; compile-time regex reuses the existing optional `regex` dependency in `cfg-derive` |
| Features | `as_type` needs no feature; regex validation stays behind the opt-in `regex` feature, which `full` enables. To disable regex validation, select the individual format features instead of `full` (Cargo features are additive) |

---

## 7. Test plan

### 7.1 Unwrap

1. Newtype `SecretString(String)` that rejects empty values in `FromConfig`;
   `as_type` field parses and unwraps; empty input fails with the field key.
2. Numeric newtype `Port(u16)` with a wrapper-level range check; `default`
   goes through the wrapper; `#[validate(range(...))]` on the unwrapped value
   also fires.
3. `Option<Trimmed>` on `Option<String>`: absent -> `None`; present valid;
   present invalid -> wrapper error (not `None`).
4. `Vec<Port>` and `HashMap<String, Port>` on `Vec<u16>`/`HashMap<String, u16>`.
5. `FromStrHolder<SocketAddr>` on a `SocketAddr` field.
6. Generic wrapper with another wrapper inside (`Outer<Inner>`) using a manual
   `ConfigUnwrap` impl.
7. `crate = "..."` override combined with `as_type`.
8. `from_static_map!`/`from_map`/`from_env` paths with a wrapper (proves no
   dependence on a specific source).
9. Compile-fail (trybuild, following `cfg-derive/tests_bak/ui` style):
   - `Inner`/field-type mismatch;
   - invalid type string;
   - unknown field attribute;
   - wrapper without `FromConfig`;
   - `RefValue` + `as_type` (expect the documented trait error or a
     deliberately unsupported combination).

### 7.2 Constraints

1. `bytes` with multi-byte UTF-8 (a 2-byte character counts as 2).
2. `one_of` accepts/rejects correctly; message lists the allowed values.
3. `size` with `"1KiB"`, `"64MiB"`, plain `"512"` and an invalid unit.
4. Struct-level `custom` sees all fields; error key is the prefix; explicit
   `message` overrides the function text.
5. Default messages contain the rule text; explicit messages do not.
6. Compile-fail: invalid literal regex (feature `regex`); non-literal pattern
   still compiles and fails at runtime.
7. Compile-fail: `#[config(foo)]` on a struct produces a spanned error, no
   panic.
8. Regression: every existing `src/test.rs` validation test still passes after
   the message change (update assertions where they cover the message text).

### 7.3 Verification commands

```bash
cargo test --workspace --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
bash local_test.sh
```

Also run the feature matrix without `regex` to prove the new rules do not leak
feature gates.

---

## 8. Implementation plan

### M1: wrapper unwrapping (new capability)

| File | Change |
| --- | --- |
| `src/unwrap.rs` (new) | `ConfigUnwrap` trait, blanket impls, `FromStrHolder` impl, unit tests |
| `src/lib.rs` | `mod unwrap; pub use unwrap::ConfigUnwrap;` |
| `cfg-derive/src/lib.rs` | `FieldInfo.as_type: Option<Type>`; parse `as_type` from `LitStr` with `syn::parse_str`; emit the parse/unwrap block; update allowed-attribute messages |
| `src/test.rs` | Runtime tests for M1 |
| `examples/unwrap.rs` (new) | End-to-end example |
| `README.md` | "Wrapper types" subsection |
| Compile-fail coverage | Rustc's trait-bound diagnostics; the tree has no active trybuild harness (`cfg-derive/tests_bak` is disabled), so a UI harness is a separate follow-up |
| Versions | `cfg-rs` 1.1.0, `cfg-derive` 1.1.0 |

### M2: constraint extensions

| File | Change |
| --- | --- |
| `src/validate.rs` | `ValidateBytes` + `bytes`; `one_of`; `size`; keep existing helpers |
| `src/configuration/value/byte.rs` | `ByteSize::parse`, `as_bytes`; refactor `FromValue` |
| `cfg-derive/src/lib.rs` | Parse the new rules; struct-level `custom`/`message`; rule text in default messages; compile-time regex check; replace `.unwrap()` in `derive_config_prefix` and update its message |
| `src/test.rs` | New rule tests, struct-level test, message tests |
| `README.md` | Rule table and examples |
| `examples/validate.rs` | Cover the new rules |
| `docs/design-config-annotation.md` | Note the `as_type` metadata integration point |

### M3: newtype ergonomics (implemented) and deferred follow-ups

Implemented:

- `#[derive(ConfigUnwrap)]` for structs with exactly one field (tuple or
  named). It generates `type Inner = FieldTy` and `into_inner`, supports
  generics through a `Self: FromConfig` bound, and honors
  `#[config(crate = "...")]` while ignoring the other `FromConfig` keys.
- `#[derive(FromConfig)]` now accepts single-field tuple structs by delegating
  to the inner type, so a plain newtype can derive both macros:
  `#[derive(FromConfig, ConfigUnwrap)] struct Port(u16);`.
- Struct-level `#[validate(custom = ...)]` also applies to tuple structs; the
  inner field itself cannot carry `config` or `validate` attributes (a clear
  compile error is emitted instead of silently ignoring them).

Deferred:

- `try_into_inner` fallible variant (no concrete use case yet; the infallible
  contract keeps errors attached to the configuration key in `FromConfig`).
- `ConfigFieldMeta.wrapper: Option<&'static str>` once the metadata design from
  `docs/design-config-annotation.md` is implemented, so exported templates can
  show which wrapper a field uses.
- Validation error accumulation as an opt-in reporting API (out of scope for
  config loading itself).

---

## 9. Open questions

1. **`#[validate]` vs `#[valid]`**: this design keeps the shipped name and adds
   no alias. Confirm that the shorter spelling is not required.
2. **Infallible vs fallible unwrap**: `into_inner(self) -> Inner` is recommended
   because parsing errors belong in `FromConfig` where the key is known. Is a
   fallible `try_into_inner` needed for wrappers that must check something
   after construction?
3. **`as_type` value form**: string literal only (recommended), or also accept
   a bare type path (`as_type = SecretString`) for the simple cases?
4. **`default` through the wrapper**: recommended, to preserve wrapper
   invariants. The alternative (parse the default as the inner type, then wrap)
   would require `From<Inner>` and bypass wrapper checks.
5. **Struct-level syntax**: `#[validate(custom = ...)]` on the struct
   (recommended) or a separate `#[config(validate = ...)]`? The former keeps all
   constraints in one attribute.
6. **`one_of` scope**: string-like values only (recommended), or also numeric
   sets through an additional helper?
7. **Message prefixing** (A5): accept the change of default message text, or
   keep the existing short messages and only document the bounds?

---

## Appendix A: before/after

Before (manual wrapper handling):

```rust
struct App {
    port: Port,
}

impl App {
    fn port(&self) -> u16 { self.port.into_inner() } // every use
}
```

After:

```rust
#[derive(FromConfig)]
struct App {
    #[config(as_type = "Port")]
    #[validate(range(min = 1, max = 65535))]
    port: u16,
}
```

Constraints before (only what exists) and after:

```rust
#[validate(length(min = 8, max = 128))]          // chars (exists)
#[validate(bytes(min = 8, max = 128))]           // UTF-8 bytes (new)
#[validate(one_of = ["debug", "info", "warn"])]  // enum-like strings (new)
#[validate(size(min = "1KiB", max = "64MiB"))]   // ByteSize (new)
```
