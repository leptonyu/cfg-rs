# Design: `#[config(embed)]` (flattened fields)

Status: implemented in 1.3.0.

## Motivation

Some configuration trees reuse one field set under several sibling sections:
two direction defaults and a named definition, several log sections, and so on.
Without a flattening attribute the only options are a nested child key (which
changes the configuration shape) or copying the fields into each struct (which
drifts). `#[config(embed)]` lets one struct own the field set while the parent
reads those fields at its own level.

## Surface

```rust
#[derive(Debug, FromConfig)]
struct OutboundDef {
    url: ProxyUrl,
    #[config(embed)]
    shared: OutboundShared,
}

#[derive(Debug, FromConfig)]
struct OutboundShared {
    tls: Option<TlsSection>,
    socks5: Option<CredsSection>,
}
```

`outbounds.up.tls` and `outbounds.up.socks5` are read at the same level as
`outbounds.up.url`; there is no `shared:` segment. `#[config(flatten)]` is an
alias for callers coming from serde.

## Semantics

- The embedded type is parsed at the parent's current key with no value:
  `<T as FromConfig>::from_config(context, None)`. All of its fields, retired
  keys, renamed keys, defaults, validation, and strict-mode reads are relative
  to that key, exactly as written.
- The embed field is a normal Rust field of the parent struct; it is `Some` when
  the embedded parse succeeds and `None` when it reported errors, like every
  other field.
- Nested embedding works: an embedded type may embed another type, and its
  `flattened_keys()` iterator includes those keys recursively.

## Restrictions

An embed field cannot use `default`, `name`, `as_type`, `renamed_from`,
`retired`, `validate`, or `Option<...>`. Each embedded field keeps its own
fallback, key name, and rules; a default or validator on the embed field itself
would have no field key to attach to. These combinations are rejected at derive
time with a targeted message.

The field type must be a struct whose `FromConfig` reads named keys at the
current level. The derive cannot inspect another type's shape, so a wrong choice
is a load-time error, not a compile-time one.

## Duplicate keys

`FromConfig` carries two hidden metadata items:

- `const FIELD_KEYS: &'static [&'static str]`: the keys the type declares at its
  own level (renamed names, retired aliases).
- `fn flattened_keys() -> impl Iterator<Item = &'static str> + Clone`: the
  default is `FIELD_KEYS`; a struct that embeds another type chains its keys in
  recursively.

Before parsing, a struct that has embedded fields compares the keys it declares
with each embedded type's flattened keys, and compares every pair of embedded
types with each other. The compare uses `__private::duplicate_key`, which is
allocation-free. A duplicate returns a `ConfigParseError` naming the key and
both types. The key sets are static per type, so a relaxed `AtomicBool` gate runs
the scan once per process; a failing check is not cached and is reported again on
the next load. Structs without embeds emit no check and no `flattened_keys`
override.

## Performance

Probe: an isolated binary depending on the local crate with `--features full`,
defining one 20-field set (scalars, strings, options, `Vec`, `BTreeMap`,
`HashMap`, `Duration`, `Ipv4Addr`) and 30 consumers, each adding three unique
fields and keys. The two variants are identical except that one writes the 20
fields into every consumer and the other embeds one shared struct. Release
profile, `codegen-units = 1`, no LTO. "text" is the sum of sized `__TEXT`
symbols from `nm` (stable across runs); `__TEXT` is the page-rounded section
total.

| Measurement | 30 copies | 1 shared + 30 embeds | change |
| --- | ---: | ---: | ---: |
| release text | 603,996 | 485,148 | −19.7% |
| release `__TEXT` | 737,280 | 606,208 | −17.8% |
| debug text | 1,163,100 | 903,452 | −22.3% |
| debug `__TEXT` | 1,507,328 | 1,228,800 | −18.5% |
| crate compile (release, no incremental) | 2.97 s | 1.76 s | −41% |
| one 23-field load (release) | 1,402 ns | 1,419 ns | +1.2% |

The shared `from_config` costs 7,616 B in release (9,984 B in debug), so avoiding
one copy of this 20-field set is worth roughly 4.2 KiB in release and 9.0 KiB in
debug; with two consumers the net gain is small, with three or more it grows
linearly. The read path pays one extra function call for the embed field
(about 1% of a load in the probe); the field parses themselves are unchanged.

The duplicate-key scan is allocation-free (`duplicate_key`), about 5 ns for one
20×4 comparison on the measurement machine. A parent with three embedded sets
runs roughly a dozen such comparisons once per process (the relaxed `AtomicBool`
gate); after that it is a single atomic load. The steady-state load of a struct
with embeds showed no measurable check overhead; a failing check is not cached
and is re-scanned on the next load.

## Compatibility

- **Semver**: `FromConfig` gains two `#[doc(hidden)]` provided items
  (`FIELD_KEYS` and `flattened_keys`). Implementations that use the defaults are
  unaffected; only a manual impl that already defines an item with either name
  would need to rename it. `cfg-derive` and `cfg-rs` remain pinned to the same
  exact version, so generated code never meets an older runtime.
- **No embed, no change**: a struct without embedded fields keeps the generated
  `from_config` shape; it adds only the `FIELD_KEYS` data constant and does not
  override `flattened_keys` or emit a conflict check. The full test suite runs
  unchanged on the previous behavior.
- **Configuration files**: for adopters the key layout is the hand-flattened one;
  there is no `shared:` segment. The old nested layout is deliberately rejected,
  so adopting `embed` on a field that was previously nested is an opt-in shape
  change, while adding it to a struct that was already flat preserves the file.
- **MSRV**: the generated metadata uses RPITIT (1.75), associated const defaults
  (1.20), and `core::sync::atomic::AtomicBool` (1.34), all below the crate's
  1.85 minimum. CI covers 1.85/stable/beta/nightly; this tree was verified on the
  installed stable toolchain.
- **`no_std`**: generated embed code uses `core::iter` and a `core` atomic; the
  conflict error is built with `alloc::format!` inside cfg-rs. The `no_std`
  fixture now includes an embed struct. Targets without 8-bit atomics cannot use
  `alloc::sync::Arc`, which cfg-rs already relies on, so no new target class is
  excluded in practice.
- **Conflict detection boundary**: the derive cannot see another type's field
  list, so duplicates are rejected at load time (first load per process), not at
  compile time. Manual `FromConfig` implementations keep `FIELD_KEYS = &[]` and
  therefore do not participate in conflict detection.
- **Type aliases**: `Option<...>` is rejected only when the field type is
  written as `Option`; an alias to an option type is not detected. The field type
  is otherwise required to be a struct with named fields, which cannot be checked
  by the derive and is a load-time error when violated.
- **Generics**: the derive does not support generic structs today (pre-existing
  limitation), so embed adds no new constraint; the metadata is generated for
  concrete field types.

## Tests

`tests/public_api.rs` covers the minimal positive case, the rejected old nested
shape, parent/embed and embed/embed conflicts, nested embedding, retired keys
inside an embedded type, the `flatten` alias, and strict-mode read tracking.
`cfg-derive` unit tests cover the rejected attribute combinations and the
generated metadata.
