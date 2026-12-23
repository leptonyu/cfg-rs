# cfg-rs upstream request: layered configuration patches and explicit provision

> **Status**: proposal; R1 and the empty-container part of R0 are implemented in
> cfg-rs 1.4.0. `null` handling and R2 are open.
> **Target**: cfg-rs 1.4.0 and later.
> **Boundary**: this document defines requirements, semantics, acceptance, and the
> benefit estimate only. The API shape is for cfg-rs to decide; xN will not
> duplicate a generic parser in its application code.
> **Origin**: revised from xN's `docs/engineering/cfg-rs-layer-presence.md`.
> Paths under `src/` and xN file references below are relative to the xN
> repository; `docs/cfg-rs-strict-validation-design.md` is in this repository.

## Overview

cfg-rs already expresses a configuration structure, field defaults, value-level
validation, strict unknown-key checks, and field reuse through
`#[config(embed)]`. xN's `OutboundShared`, `InboundShared`, and
`LogSectionShared` already share their field declarations through `embed`. The
remaining duplication is not in field declarations. It is in merging the same
field across configuration layers and in deciding whether a field was configured
at all.

xN currently uses many `Option<T>` fields, hand-written `overlay_*` functions,
hand-written `is_configured()` helpers, and snapshot `*_set` flags to simulate
those two things. They are not business logic; they are glue forced by cfg-rs's
data model lacking "partial configuration" and "explicitly provided".

The request is a pair of capabilities:

1. **Layered config (patch)**: parse a configuration source into a patch that
   contains only fields that were written, then merge it into an existing value
   with a per-field strategy. Missing fields stay missing instead of being filled
   with defaults first.
2. **Explicit provision (`provided`)**: a parse result can also answer whether a
   key or section was explicitly provided by a source instead of being supplied
   by a field default. This document does not reuse `presence` as the new API
   name because cfg-rs already gives `Strict::presence` a different meaning.

The prerequisite is **R0**: source adaptors must retain a "this key was written"
marker. Without it `[]`, `{}`, and `null` are indistinguishable from absence,
and neither R1's "an explicit empty list clears" nor R2's explicit empty-value
semantics can work.

Run a small R1 pilot first; decide R2 after the pilot based on the remaining
value; leave R3 / R4 alone.

R1 has about 203 candidate lines of function bodies. Do not quote an expected net
deletion before the pilot, and do not quote a combined R1 + R2 saving. This work
will not halve the whole configuration directory, and it does not target runtime
code size.

This scope covers only the merge and presence code R1 / R2 would delete. It is
not the total compressible space of `src/assemble`. `src/assemble` is 24,936
lines; standalone tests are 12,322 lines, leaving 12,614 lines including inline
tests, and `src/assemble/config` itself is 6,073 lines. The rest is startup
orchestration, listener assembly, and three diagnostic commands. Business checks
and assembly logic will not disappear because cfg-rs gains an attribute. Removing
more of those 12,614 lines needs a separate goal to change the config assembly
model and does not belong in this upstream request.

## Current state and evidence

### What cfg-rs already does

- `#[config(embed)]` lets several structures share one field declaration (see
  xN's `docs/engineering/cfg-rs-embed.md`).
- `#[validate(...)]` / `custom_issues` cover value constraints and multi-issue
  reporting; xN already has 25 field validations that use them directly.
- `Strict` covers unknown keys and container shapes for file / argv / inline
  sources; xN reaches it through `get_predefined_report`. With
  `Strict::presence` on (the default), `Option<T>` returns `None` for an absent
  key.
- `retired` / `renamed_from`, placeholders, `as_type`, and enum parsing already
  exist.

Adding more cfg-rs surface in these directions would not significantly cut xN's
configuration code. Most remaining validation depends on credential files, the
platform, cross-section references, or runtime context and does not belong at
field parse time.

### 1. Layered merging is hand-written today

Direction defaults and named definitions use the same field set, but parsing is
still followed by manual merging. For outbounds:

- `src/core/utils/config/outbound/mod.rs:487-653` has `overlay_token`,
  `overlay_websocket`, `overlay_tls`, `overlay_gate`, `overlay_flow`,
  `overlay_policy`, and similar field-by-field overlays;
- `src/core/utils/config/outbound/mod.rs:1409-1451` has `overlay_def` and
  `overlay_creds`, which overlay the definition layer onto direction defaults;
- the related merge functions total about 203 lines, excluding the test-only
  `overlay` behind `#[cfg(test)]`.

The rules are not uniform. Scalars replace when the higher layer has a value,
nested TLS / DNS sections merge recursively, and lists often treat "non-empty"
as "provided". A generic derive that overlays two parsed structs is therefore
not enough; per-field strategies must be expressible.

### 2. Defaults hide "not written" only on non-`Option` fields

`Strict::presence` already makes `Option<T>` return `None` when a key is absent.
`Some(defaulted_struct)` and absence no longer collide, and xN's
`get_predefined_report` uses that path. The statement "`Option<T>`
cannot tell whether something was written" is therefore no longer true for an
`Option` field under strict mode.

Three gaps remain:

- **Defaults on non-`Option` fields**: a `T` with `#[config(default = ...)]`
  produces the same `T` when the key is absent and when the default is written
  explicitly. Merging it by layer requires changing the field to `Option<T>` or
  hand-writing a separate override structure.
- **Empty containers and `null`**: `{}`, `[]`, and `null` become absence in the
  source adaptor (see R0). "An explicit empty list clears a lower-layer value"
  is inexpressible today, and `Vec::is_empty()` cannot distinguish "not written"
  from "written empty".
- **Query and carrier**: the presence of `Option` is a value state on one field,
  not a queryable set of paths. It does not carry source information through
  transforms such as `renamed_from` or placeholders and cannot travel with a
  parse result into later layers. snapshot's `*_set` records whether a definition
  itself wrote something, which is not the same as `Option::is_some()` on a
  merged result.

Of xN's `GateOpts::is_configured()` and the `OutboundSnapshot` `*_set` flags,
some are left over from before `Strict::presence`; others depend on "whether
this definition explicitly wrote this section". R2's value can only count the
latter.

### 3. Defaults cannot take part in layered merging

Parsing the default layer and an override layer into values first, then merging
those values, is wrong by construction: fields the override layer did not write
already hold defaults and overwrite explicit lower-layer configuration. xN
currently avoids this by making every mergeable field an `Option`, but that
forces the configuration model and runtime consumers to distinguish "field has
no value" from "field was not provided", and produces `empty()`,
`is_configured()`, snapshot flags, and similar helpers.

The right boundary is therefore: **a patch forms before defaults are applied,
and defaults are applied only once, when the complete value is materialized**.

## Semantic proposal

### R0: keep a "written" marker at the source layer (prerequisite for R1 / R2)

Source adaptors drop empty containers when writing to `HashSource`: `[]`, `{}`,
and YAML / JSON `null` finish as "no value", the same as an absent key. The
cfg-rs strict design also records this as a known limitation (R14):
`section: ""` is a distinguishable explicit empty value, but `{}` / `null` still
mean absence.

R1's list rule and R2's explicit-empty-value query both depend on this
distinction. It needs source-level metadata:

- When a source writes a key, record that the key was provided even when its
  value is `[]`, `{}`, or `null`. A key that was not written has no record. Value
  semantics do not change; an empty container still has no children.
- The marker is only for the explicit-provision query and patch state. Ordinary
  `FromConfig` and `Strict` values and error messages do not change.
- When several sources write the same key, keep at least existence. Source names
  follow the current `Origin` meaning (first writer); the first version does not
  need to record every overwrite.
- If cfg-rs will not change the source adaptor, drop "an explicit empty list
  clears" from R1 and "explicit empty containers / null count as provided" from
  R2. The rest still stands.

### R1: partial parsing and layered merging

Provide a configuration patch type, for example `ConfigPatch<T>` / `Patch<T>`,
derived from the same `FromConfig` declaration. Parsing a patch:

- leaves an absent field "not set";
- does not apply field defaults, does not report a missing required field, and
  does not run `#[validate]` / `custom_issues`; those wait for materialization;
- preserves the difference between `false` / `0` / `""` / `[]` and absence
  (empty containers depend on R0);
- recurses into nested structures with the same partial semantics.

The default merge rule is **replace**:

| Field shape | Default merge rule |
|---|---|
| scalar, enum, hand-written `FromConfig` value | replace when the patch provides it; keep the old value when missing |
| nested structure | replace the whole value; recurse only when the field is explicitly marked `deep` |
| list | replace when the patch provides it; keep the old value when missing; an explicit empty list clears |
| `Map<K, V>` | replace the whole map; per-key merging is an explicit strategy and is out of scope for the first version |
| `#[config(embed)]` | no separate rule; its fields are fields of the parent and follow their own field rules |

The default must be replace, not "recurse into every nested structure":
`SecretHeader { name, value }` and similar values are atomic objects. Merging a
name from one layer with a value from another would silently produce a different
credential. Sections that need recursion (for example `tls.ech_dns` and `dns`)
are marked explicitly.

Field strategies must be declarable, for example `replace` and `deep`.
`replace_if_present` is the same thing as `replace` in a patch model because a
patch only contains provided fields, so it is not a separate value. Append and
prepend can come later.

There is one state flow:

```text
configuration layer -> Patch<T> (only explicitly written fields)
Patch<T> + Patch<T> -> Patch<T> (merge by field strategy)
Patch<T> + field defaults -> T (materialize exactly once)
```

The implemented API:

```rust
let base: ConfigPatch<OutboundShared> = conf.get_patch("outbound")?;
let over: ConfigPatch<OutboundShared> = conf.get_patch("outbounds.up")?;
let shared: OutboundShared = base.merge(over).materialize()?;
```

Use `materialize_report` instead of `materialize` when the errors, warnings,
and unknown keys of the merged layer are needed.

The API names are illustrative. What matters is that a patch comes from the
parse, not from a generic struct overlay on a `T` that already has defaults:
such an overlay cannot distinguish "wrote a value equal to the default" from
"did not write it", and it carries the higher layer's defaults into the merge.
Do not `apply(&patch)` to an existing `T` either: it has already materialized
defaults, which conflicts with the "materialize exactly once at the end"
constraint.

### R2: explicit provision (`provided`)

**First, draw the boundary with `Strict::presence`.** That setting is the value
semantics of `Option<T>`: under strict mode an absent key yields `None`, and an
explicitly written value yields `Some`. It is already public API and is on by
default. `provided` here does not change it. `provided` is a set of paths for
one parse, independent of whether a field is an `Option`, and it does not use
field defaults.

`Option<T>` can already answer "was this optional field written", so R2 no
longer argues from it. What remains:

- a non-`Option` field with `#[config(default = ...)]`, where absence and an
  explicit default value produce the same `T`;
- explicit `[]`, `{}`, and `null` (depends on R0), which strict currently treats
  as absence;
- a path set independent of field type that survives `renamed_from`, placeholders,
  and `embed`, and travels with a parse result. snapshot's `*_set` records the
  state of one definition and cannot be replaced by `Option::is_some()` on a
  merged value.

Suggested API:

```rust
let parsed: Provided<T> = conf.get_predefined_provided()?;
parsed.value
parsed.provided.contains("gate")
parsed.provided.any_under("gate")
```

The semantics must include at least:

- record keys explicitly provided by files, environment variables, argv, and
  programmatic sources; field defaults, placeholder defaults, and internal
  construction do not count;
- `contains(path)` uses the same path resolution as value lookup: the default
  `-` / `_` equivalence applies, `renamed_from` queries the current field path,
  and `retired` records the original key when there is no current field; both
  legal spellings of the same key resolve;
- paths are relative to the parsed type; `any_under(path)` is true when path
  itself or any descendant was explicitly provided. An explicit `{}` makes path
  itself true and does not make nonexistent descendants true;
- each record can at least report the writing source (following the current
  `Origin` meaning); queries use stable paths and diagnostics use the original
  key;
- explicitly written empty values, empty strings, and empty lists count as
  provided (empty containers depend on R0); a value resolved only from a
  placeholder default does not count as the user providing the target key;
- defaults and presence are separate information; strict presence behavior for
  `Option` does not change.

`get_predefined_report` already aggregates errors / warnings / unknown / value.
The new entry point should preferably carry this `Provided` on `ConfigReport`
or an equivalent result instead of adding a parallel result type without strict
checks. How it attaches is for cfg-rs to decide.

xN can use this to validate `OutboundSnapshot`'s `*_set` flags and
`GateOpts::is_configured()` and similar checks, but some of those may already be
unnecessary after `Strict::presence`; count R2's benefit only for what remains
after the pilot. If "which layer wrote last" is needed, propose a per-layer API
separately; do not mix it into the first version.

### R3: `embed` default override (candidate; use R1 to decide whether it is needed)

The clearest example is `ConnectOverride` and `ConnectSection`: the override at
`src/core/utils/config/outbound/mod.rs:812` is all `Option`, and the Section at
line 1003 is the same field set after defaults. This is not only "different
defaults"; it also materializes `Option<T>` into `T`, so adding one attribute to
override defaults is not enough.

Two steps:

1. First let R1 derive `Patch<T>` from a single `T` declaration. `Patch<T>` uses
   an independent "unset / set" state rather than making absence an
   `Option<Option<T>>`. The higher layer stores `Patch<ConnectSection>` and no
   longer keeps a second `ConnectOverride` field table. If this removes the
   existing case, do not add an `embed` default override.
2. Only if "the same embed field set with different defaults" still has a stable
   use after R1 should we propose `#[config(embed, defaults = path)]`: `path`
   returns `Patch<T>`, which is applied between the type's own defaults and user
   sources and does not count as provided. This attribute is only a candidate and
   is not a precondition for the first version.

`DnsStatsConfig` / `PoolStatsConfig` have the same field set and differ only in
the default of `dir`; they are a real candidate for an `embed` default override.
But they also differ from the existing `LogSectionShared`, and this request must
not change the configuration contract for the sake of it. Evaluate that group
after the R1 / R3 semantics settle.

### R4: custom scalar parsing derives (low priority; clean up locally first)

Do not ask upstream for a new macro yet. xN first classifies the current types:

- `Rate` accepts strings and integers, `ProxyUrl` is a protocol DSL, and
  `TlsMinVersion` carries migration text and historical aliases: keep hand-written
  `FromValue` / `FromStringValue`.
- For `MasqueradeV6Net`, `RouteCidr`, `Net<T>`, and similar "string parse + type
  label + unwrap" code, prefer the type's own `FromStr` wrapped with the existing
  `ConfigFromStr<T>` / `ConfigUnwrap`.

If local cleanup still leaves at least three types repeating the four parts
"parse, label, error, unwrap", propose the following derive:

```rust
#[derive(ConfigString, ConfigUnwrap)]
#[config(label = "IPv4 CIDR", example = "10.0.0.0/8")]
struct Cidr(Ipv4Net);
```

It handles only a single-field newtype: call `FromStr`, generate the error from
the current configuration key plus `label` / `example`, and generate
`ConfigUnwrap`. It does not grow into arbitrary parse functions, structured
values, or an integer compatibility layer. If local cleanup leaves only the
generic `Net<T>` wrapper, do not make this upstream request; it is worth at most
a few dozen to a hundred lines and is not part of the main benefit.

## Acceptance

These semantics should be covered by cfg-rs tests that do not depend on xN:

1. R0: `null`, `""`, `{}`, and `[]` are distinguishable from absence at the
   source layer; ordinary `FromConfig` values and error messages do not change;
   explicit empty containers can be found by `Provided`.
2. A missing patch field does not overwrite an existing value; explicit
   `false` / `0` / `""` / `[]` take effect. Lists and nested structures replace
   the whole value by default; only an explicit `deep` recurses; `Map` replaces
   the whole value by default.
3. Patch parsing does not apply field defaults, does not report missing required fields,
   and does not run `#[validate]` / `custom_issues`. Defaults are applied exactly
   once at materialization and validation runs only there.
4. Strict unknown-key checking across layers still reports the original key path
   and source; `renamed_from` does not cause duplicate reads; separator
   equivalence matches value lookup.
5. `Provided` distinguishes "explicitly provided by a source" from "filled by a
   field default"; explicit empty values count as provided; placeholder defaults
   do not; environment / argv sources have defined semantics; query paths
   support `-` / `_` equivalence and key transforms.
6. Existing `get` / `get_predefined` behavior, error text, and performance do not
   regress when patch / provided are unused; `Strict::presence`'s `Option<T>`
   semantics do not change.
7. Require a compile-time error only where type information suffices (for
   example `deep` on a scalar field). Conflicts that need another type's field
   list may be reported at load time like `embed`. Recursive types through
   `Box` / `Vec` work normally; no artificial depth or cycle limit is required.
8. `Provided` is returned together with `ConfigReport`'s errors / warnings /
   unknown; the new entry point does not bypass strict checks.

## Benefit estimate for xN

Static counts for `src/assemble`: 24,936 lines total, 12,322 lines of standalone
tests, 12,614 non-test lines, and 6,073 lines in `src/assemble/config`; 25 field
validations use `#[validate]`. These numbers are reproducible; they describe the
scope, not the saving.

The countable candidates are `overlay_token`, `overlay_websocket`,
`overlay_tls`, `overlay_gate`, `overlay_flow`, `overlay_policy`, and related
functions, about 203 lines excluding the test-only `overlay`. They give R1 a
candidate upper bound of about 200-300 lines; the net saving must subtract the
new field strategies, derive code, and caller-side adaptation.

| Capability | Expected deletion | Basis |
|---|---|---|
| R1 layered patch | about 200-300 lines, counted after the pilot | about 203 lines of overlay functions above |
| R2 explicit provision | not counted yet | `Strict::presence` already covers part of `Option`; count only what remains after the pilot |
| R3 / R4 candidates | not counted | need an R1 pilot or local cleanup to prove the duplication remains |

Do not quote a combined R1 + R2 300-500 line saving. The R1 pilot passes only
when configuration keys, defaults, and error text do not change; every old merge
rule is expressed through declarations; and the net source deletion is positive.
If not, stop and do not add R3's `embed defaults`.

Run a small pilot first: use R1 only to replace the field-by-field merges for
`OutboundShared` (`overlay_token`, `overlay_websocket`, `overlay_tls`,
`overlay_gate`, `overlay_flow`, `overlay_policy`, `overlay_dns`). Keep the
`connect` difference hand-written. Mark `ech_dns` as explicit `deep`;
`policy.backup`'s "an empty list means not written" needs its own strategy and
must not become a default rule. After the R1 pilot, check how many "written or
not" decisions remain for `GateOpts` and `OutboundSnapshot` before deciding R2.
Do not touch R3 / R4.

## Non-goals

- Do not add a cross-section business validation DSL; xN's `check*.rs` depends on
  credentials, the filesystem, the platform, and runtime context, so it belongs
  in `assemble`.
- Do not understand proxy URL protocol syntax; parsing `ProxyUrl` is protocol
  domain logic and must not become a generic cfg-rs capability.
- Do not provide arbitrary inheritance, projection, or auto-mapping between
  runtime structs; keep the configuration key model separate from the typed
  configuration as described by xN's
  `docs/design/core/config-model-boundary.md`.
- Do not change existing configuration keys, defaults, error messages, or
  `Strict` behavior.

## Details and references

- The previously landed upstream request: xN's
  `docs/engineering/cfg-rs-embed.md`
- Configuration field contract: xN's `docs/reference/configuration.md`
- Configuration model boundary:
  xN's `docs/design/core/config-model-boundary.md`
- Outbound merging and snapshot: xN's
  `src/core/utils/config/outbound/mod.rs`
- Gate presence enumeration: xN's
  `src/core/utils/config/outbound/gate_opts.rs`
- Strict loading entry point: xN's `src/assemble/config/resolve.rs`
- Existing cfg-rs strict and `Option<T>` presence semantics:
  `docs/cfg-rs-strict-validation-design.md` in this repository, sections 5.2
  and R14
