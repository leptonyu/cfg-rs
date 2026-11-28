# Design: `no_std` support (`no_std` + `alloc`)

Status: **Implemented** — M1 (mode switch, alloc-only core), M2 (parsing,
macro/derive hygiene, fixture crate) and M3 (matrix, CI, docs, versions) landed.
This document is the design and decision record.

Implementation notes:

- The two build modes are emitted from `build.rs` as `cfg_rs_std` /
  `cfg_rs_no_std`; no `feature = "std"` check exists in `src/`.
- Test targets stay on `std` (`cfg_attr(all(cfg_rs_no_std, not(test)), no_std)`),
  so the unit tests can exercise the `no_std` *logic* (per-call caches,
  `BTreeMap`/`BTreeSet`, `spin`) while `cargo check --features no_std` and the
  bare-metal CI job prove the crate itself does not use `std`.
- `inline_source!` gained a crate-side dispatcher (`inline_source_dispatch`).
  The old macro gated `#[cfg(feature = "toml")]` at the call site, so the parser
  arm disappeared in any user crate without a feature of the same name; the
  `no_std/` fixture caught it.
- Tests that call `std`-only APIs are gated with `#[cfg(cfg_rs_std)]`, so
  `cargo test --lib --features no_std,toml,json` runs the remaining core tests
  (166 of 273 at the time of writing).
- `spin` is referenced from `src/sys.rs` in `std` builds (`use spin as _;`) so
  cargo's unused-dependency lint stays quiet.

Decisions D1 (non-optional `spin`), D6 (`1.2.0`, treated as a bug fix), D8
(cache option A) and D9 (`build.rs` predicate) are settled.

Related code: `Cargo.toml`, `src/lib.rs`, `src/err.rs`, `src/key.rs`,
`src/configuration/mod.rs`, `src/configuration/value.rs`,
`src/configuration/source/*`, `src/prelude.rs`, `src/validate.rs`,
`src/unwrap.rs`, `src/value_ref.rs`, `cfg-derive/src/lib.rs`,
`local_test.sh`, `.github/workflows/rust.yaml`

Revision history:

- v1: First proposal. `no_std` + `alloc` scope, default-on `std` feature,
  `spin` for locking, per-call key buffers, `BTreeMap`/`BTreeSet` shims, a
  `ConfigPath` alias, and macro/derive hygiene through a hidden `__private`
  module.
- v2: Switched to an **explicit `no_std` feature** that wins over `std`, so
  `features = ["no_std"]` alone turns off every `std`-only item (v1 required
  `default-features = false`). Follow-up changes: a single `cfg` predicate
  emitted by a build script, parser dependencies pinned to `alloc` mode with no
  `std` propagation, `spin` as a non-optional dependency, `compile_error!` for
  `no_std` + `yaml`/`ini`/`rand`/`coarsetime`/`regex`, and `--all-features`
  replaced by `--features full` in tooling (`--all-features` is now an invalid
  combination by construction).
- v3: Decisions settled. D1: `spin` is non-optional. D6: the release is
  **1.2.0**, not 2.0.0 — the `default-features = false` semantics change is
  treated as a bug fix and must be in the release notes. D8: cache option A
  (per-call buffer under `no_std`, thread-local under `std`) is the delivered
  design; option B stays deferred, option C is rejected.
- v4: Implemented. D9 settled (`build.rs` predicate). Added the test-target
  `not(test)` exception, the `inline_source_dispatch` fix, the `no_std/` fixture
  crate, the CI matrix and the README section. Versions: `cfg-rs` 1.2.0,
  `cfg-derive` 1.2.0.

---

## 1. Request and summary

The request is to consider supporting `no_std` targets, and specifically to
offer a **`no_std` feature that automatically disables the `std`-only code**.
This document answers **whether** it is feasible, **how** it would be
structured, and **what** the implementation would touch. It is a plan, not an
implementation.

Recommendation in one sentence: **`no_std` support is feasible without a
redesign — parsing is already separated from I/O and values are already owned —
and the requested switch is implementable if `no_std` is defined as a
higher-priority feature (`no_std` wins over `std`), every `std`-only item is
gated by one predicate emitted from `build.rs`, and the parser dependencies are
pinned to `alloc` mode so that enabling `no_std` also turns off their `std`
features.**

The work is mechanically broad but architecturally shallow. Nothing in the
`FromConfig`/`ConfigValue`/`Configuration` model assumes an operating system;
the blockers are specific imports, global state and Cargo feature plumbing.

Deliberate scope boundary: this proposal targets **`no_std` + `alloc`**. A
`no_std` build without a global allocator is out of scope (§3, N1), because
`ConfigValue::Str(String)`, `Vec`, `Box`, and the in-memory source all allocate
by construction.

---

## 2. Current state: why the crate needs `std` today

### 2.1 Blockers found in the tree

| # | Blocker | Evidence | `no_std` remedy |
| --- | --- | --- | --- |
| B1 | Crate root links `std`, no `no_std` attribute | `src/lib.rs:190` `use std::sync::*;` | `#![cfg_attr(cfg_rs_no_std, no_std)]` + `extern crate alloc;`; replace the glob import with a shim |
| B2 | `std::sync::Mutex` as the only lock | `src/err.rs:4,103-125` (`ConfigLock`), `src/configuration/mod.rs:355,362,408,415`, `src/value_ref.rs:24` | `spin::Mutex` under `cfg_rs_no_std` behind a crate-level alias |
| B3 | `thread_local!` key/value caches | `src/lib.rs:220-260` (`impl_cache!`), `src/key.rs:47` (`BUG`) | per-call buffers in `no_std`; keep thread-local reuse under `std` |
| B4 | `PathBuf`, `fs`, `SystemTime` | `src/configuration/source/file.rs:1-8,24,53`, `src/configuration/source/mod.rs:6,61,88`, `src/configuration/mod.rs:632,1028,1206` | gate file loading and path APIs behind `cfg_rs_std`; keep compile-time `inline_source!` allocation-only |
| B5 | Path-carrying error variants | `src/err.rs:20,22` (`ConfigFileNotExists(PathBuf)`, `ConfigFileNotSupported(PathBuf)`) | introduce `pub type ConfigPath` (`PathBuf` under `std`, `String` under `no_std`); same type under `std`, so no break |
| B6 | Environment and process arguments | `src/configuration/source/environment.rs:2` (`env::vars`), `src/configuration/source/args.rs:21,199-200,214` (`OsString`, `env::args_os`), `src/configuration/mod.rs:521,898`, `src/prelude.rs:109` (`from_env`) | gate behind `cfg_rs_std` |
| B7 | `HashMap`/`HashSet` in private state **and** in public impls | `src/configuration/mod.rs:279,302`, `src/configuration/source/memory.rs:16,19`, `src/key.rs:187,195`, public impls at `src/configuration/value.rs:225`, `src/unwrap.rs:124`, `src/validate.rs:132` | private state: type-alias shim (`BTreeMap`/`BTreeSet` under `no_std`); public impls: keep `HashMap` impls under `std`, `BTreeMap` impls already exist in `unwrap.rs`/`validate.rs` and are `alloc`-only |
| B8 | `PathBuf`/`OsString` conversions | `src/configuration/value.rs:364-365`, `src/validate.rs:144-150,213-219` | gate those impls behind `cfg_rs_std`; the `core::net` conversions stay |
| B9 | `std::error::Error` in public bounds | `src/err.rs:1,30`, `src/configuration/value.rs:372`, `src/unwrap.rs:154` | `core::error::Error` + `alloc::boxed::Box`; `std::error::Error` *is* `core::error::Error`, so `std` users see no difference |
| B10 | Derive output uses `std`-prelude items | `cfg-derive/src/lib.rs:100-102` (`::std::sync::OnceLock`), `618` (`#key.to_string()`), `620` (`format!`), `879` (`#message.to_string()`) | emit `#crate_path::__private::{format, ToString, ...}`; keep `OnceLock` behind the `std`-only `regex` feature for now |
| B11 | Exported macros use `std`-prelude items | `src/prelude.rs:30-41` (`from_static_map!` uses `std::collections::HashMap` + `to_string`), `src/configuration/source/mod.rs:146-170` (`format!`) | route through `$crate::__private::{format, vec, String, ToString}` |
| B12 | `std`-named types in value/byte helpers | `src/configuration/value/byte.rs:2,65`, `src/configuration/value.rs:3-11` | `core::convert`, `core::ops`, `core::time::Duration`, `core::net`, `core::str`, `core::any` |
| B13 | `default = []` gives no way to name a mode | `Cargo.toml [features]` | add `default = ["std"]`, `std`, and `no_std` (the switch requested here) |

### 2.2 Facts verified while writing this plan

Dependency capabilities were checked against the actual sources in the local
registry and, where possible, by compiling `#![no_std]` probe crates:

| Dependency | `no_std`? | Evidence |
| --- | --- | --- |
| `toml` 1.1.8 | **yes**, with `alloc` | `#![cfg_attr(all(not(feature = "std"), not(test)), no_std)]`; `Value`/`from_str`/`Datetime` `Display`/table iteration compile with `default-features = false, features = ["parse", "serde"]`; the `std` feature only adds `From<HashMap>` conversions cfg-rs does not use (`src/value.rs:9,272`) |
| `serde_json` 1.0.151 | **yes**, with `alloc` | `#![no_std]`; probe compiled `from_str`, `Value`, `Debug`, and `Box<dyn core::error::Error>` from `serde_json::Error` with `features = ["alloc"]`; its `std` feature only adds `from_reader`/`to_writer` |
| `log` 0.4.34 | **yes** | `#![cfg_attr(all(not(feature = "std"), not(test)), no_std)]`; `log!` works without `std`; its `std` feature only adds `set_boxed_logger` and kv support |
| `regex` 1.13.1 | **yes**, with `alloc` | `#![no_std]` unconditionally; only our derive's `OnceLock` blocks it |
| `spin` 0.9.9 | **yes** | `#![cfg_attr(..., no_std)]`; `default-features = false, features = ["spin_mutex"]` compiles in the probe |
| `yaml-rust2` 0.13.0 | **no** | no `#![no_std]`; `src/parser.rs` uses `std::collections::HashMap`, `src/emitter.rs` uses `std::error::Error` |
| `rust-ini` 0.21.3 | **no** | no `#![no_std]`; `src/lib.rs:45` `use std::{...}` |
| `coarsetime` 0.1.38 | **no** | no `#![no_std]`; `src/clock.rs` uses `std::time` and `std::sync::atomic` |
| `rand` 0.10.3 | library yes, **our use no** | `#![no_std]`, but `rand::rng()` (`src/configuration/source/random.rs:41`) needs the `thread_rng`/`std` features |

Language-level facts confirmed with the probes (they drive the macro/derive
work):

- In a `#![no_std]` crate, `format!`, `vec!` and `.to_string()` are **not**
  available without an explicit `alloc` import, so macro/derive output that
  emits them fails at the *call site*.
- `"ABC".to_lowercase()` (used by `impl_enum!`) still resolves: it is an
  inherent `str` method provided by `alloc`, not a prelude item.
- `core::error::Error`, `core::time::Duration`, `core::net::*`,
  `core::any::{Any, type_name}`, `core::str::FromStr`, `alloc::collections::BTreeMap`
  and `alloc::sync::Arc` cover everything the core model needs.
- A build script can compute the mode predicate from `CARGO_FEATURE_*`
  (`CARGO_FEATURE_NO_STD` for a feature literally named `no_std`).

A bare-metal compile check could not be run in this environment (the
`x86_64-unknown-none` / `thumbv7em-none-eabihf` rust-std components could not be
downloaded), so §6 makes cross-target verification a CI requirement rather than
a claim.

---

## 3. Goals and non-goals

### Goals

- **G1** `features = ["no_std"]` — with default features still enabled — builds
  on a target without `std` and without the `std`-only surface. No
  `default-features = false` required.
- **G2** The classic idiom (`default-features = false`) keeps selecting the
  `no_std` build, and `default-features = false, features = ["std"]` still
  selects the `std` build.
- **G3** No behavioral or API regression for `std` users; `std` stays the
  default.
- **G4** Parsing, deriving, placeholder expansion, validation and the in-memory
  source keep working under `no_std`; `toml`, `json` and `log` remain usable.
- **G5** The `no_std` code path is exercised by the existing unit tests on the
  host (via `cargo test --lib --features no_std,...`), not only by a compile
  check.
- **G6** Invalid combinations fail with an actionable `compile_error!`
  (`no_std` + a `std`-only parser feature), not with a dependency build error.

### Non-goals (this plan)

- **N1** No-allocator (`no_std` without `alloc`) support. `ConfigValue` owns
  `String`, sources own `Vec`/`Box`: this would be a different data model
  (fixed-capacity/borrowed values) and is a separate design.
- **N2** `std`-only sources must not be emulated: files, environment variables,
  process arguments, `Cargo`-profile loading, `with_predefined*`, `coarsetime`,
  `yaml`, `ini`, `rand` are unavailable under `no_std`.
- **N3** `no_std` randomness (`rand`): needs an entropy-policy decision
  (user-supplied `RngCore`, `getrandom` backend, or seed-only API). Deferred to
  M4.
- **N4** `no_std` regex validation: the dependency supports it, but the derive
  caches compiled patterns in `std::sync::OnceLock`. Deferred to M4 (see §5).
- **N5** Targets without atomic CAS (`thumbv6m`, some `riscv32` bases): `Arc`
  and the spin lock need atomics. Deferred; `spin`'s `portable_atomic` feature
  or `portable-atomic` is the escape hatch.
- **N6** Reentrancy guarantees for locking across interrupt priorities. The
  `no_std` lock is a spin lock: locking from an interrupt while the main context
  holds the same lock spins forever. Documented, not prevented (§7, R2).

---

## 4. Design

### 4.1 Feature model: `no_std` is an explicit, winning switch

```toml
[features]
default = ["std"]
std = []
no_std = []
full = ["toml", "yaml", "json", "rand", "ini", "log", "coarsetime", "regex"]
toml = ["dep:toml"]
json = ["dep:serde_json"]
log = ["dep:log"]
yaml = ["dep:yaml-rust2", "std"]
ini = ["dep:rust-ini", "std"]
rand = ["dep:rand", "std"]
coarsetime = ["dep:coarsetime", "std"]
regex = ["dep:regex", "cfg-derive/regex", "std"]
```

There are exactly two build modes, expressed by two `cfg`s computed in one place
(§4.2):

| Mode | `cfg` | Condition |
| --- | --- | --- |
| `std` | `cfg_rs_std` | `std` enabled and `no_std` disabled |
| `no_std` | `cfg_rs_no_std` | `no_std` enabled, **or** `std` disabled |

So `no_std_build = feature "no_std" || !feature "std"`, and **`no_std` wins when
both are on**. Enabling both is legal and not an error: that is what makes the
requested syntax work with default features untouched.

Supported invocations:

| `Cargo.toml` | Result |
| --- | --- |
| `cfg-rs = "1.2"` | `std` |
| `cfg-rs = { version = "1.2", features = ["no_std"] }` | **`no_std`** (defaults still on; this is the requested switch) |
| `cfg-rs = { version = "1.2", features = ["no_std", "toml"] }` | `no_std` + TOML |
| `cfg-rs = { version = "1.2", default-features = false }` | `no_std` (ecosystem idiom preserved) |
| `cfg-rs = { version = "1.2", default-features = false, features = ["std"] }` | `std` (escape hatch) |
| `cfg-rs = { version = "1.2", default-features = false, features = ["yaml"] }` | `std` (`yaml` implies `std`) |
| `cfg-rs = { version = "1.2", features = ["no_std", "yaml"] }` | **compile error**, message names `yaml` |
| `cargo test --all-features` | **compile error** by construction; use `--features full` |

Rules that follow from this:

1. **`no_std` wins over `std`.** This is the core of the request: it makes
   `features = ["no_std"]` sufficient, and it prevents a `std` pulled in from
   defaults or another crate from silently re-enabling I/O. The cost is that in a
   mixed dependency graph the `no_std` request wins for every consumer, so a
   `std` consumer then fails loudly on missing `file`/`env`/`args` methods. That
   is the *loud* direction of an inevitable feature-additivity conflict; §7 R12
   records it and the README documents it.
2. **Parser dependencies are pinned to `alloc` mode unconditionally** — `toml`
   (`parse`, `serde`), `serde_json` (`alloc`), `log` (no `std`) — with no
   `toml?/std` propagation. Verified: their `std` features only add APIs cfg-rs
   does not use (`From<HashMap>` for `toml::Value`, `from_reader`/`to_writer` for
   `serde_json`, `set_boxed_logger` for `log`); values, `Display` and
   `core::error::Error` are identical. Without this, `features = ["no_std",
   "toml"]` with defaults on would compile `toml` with `std` and fail on bare
   metal — the switch could not keep its promise. Consequence: cfg-rs's `std`
   feature no longer propagates to dependencies; it selects only cfg-rs's own
   `std` surface.
3. **`std`-only parser features imply `std`** (`yaml = [..., "std"]`, same for
   `ini`, `rand`, `coarsetime`, `regex`). This preserves the existing
   `--no-default-features --features=yaml` CI line as a real `std` build, and it
   makes the `no_std` conflict detectable: the build script names the offending
   feature and `lib.rs` carries a matching `compile_error!` (§4.2).
4. **`spin` is a non-optional dependency.** The `no_std` mode can be selected
   without any feature being enabled (`!std`), so an optional dependency cannot
   cover both paths; making `no_std` the only activation would force an extra
   flag on the `default-features = false` idiom and on cfg-rs's own CI lines.
   `spin` is compiled in every build and used only under `cfg_rs_no_std`
   (D1, settled in v3).
5. **`--all-features` is no longer a valid configuration** because it enables
   `no_std` together with the `std`-only parser features. Tooling switches to
   `--features full`, and `docs.rs`/playground metadata moves from
   `all-features = true` to `features = ["full"]` (§5, M3). The `compile_error!`
   message says so explicitly, because `--all-features` is the first thing a
   contributor types.

### 4.2 Crate root, build script, shims and `__private`

The mode predicate is computed once, in `build.rs`, and every gate in `src/`
uses it:

```rust
// build.rs
fn main() {
    println!("cargo::rustc-check-cfg=cfg(cfg_rs_std)");
    println!("cargo::rustc-check-cfg=cfg(cfg_rs_no_std)");

    let std_on = std::env::var_os("CARGO_FEATURE_STD").is_some();
    let no_std_on = std::env::var_os("CARGO_FEATURE_NO_STD").is_some();
    if std_on && !no_std_on {
        println!("cargo::rustc-cfg=cfg_rs_std");
    } else {
        println!("cargo::rustc-cfg=cfg_rs_no_std");
    }

    // Fail early, before the std-only dependencies are compiled for a
    // bare-metal target. The lib.rs compile_error! block remains as the
    // source-level message (and for tools that skip build scripts).
    if !(std_on && !no_std_on) {
        let offending: Vec<&str> = [
            ("CARGO_FEATURE_YAML", "yaml"),
            ("CARGO_FEATURE_INI", "ini"),
            ("CARGO_FEATURE_RAND", "rand"),
            ("CARGO_FEATURE_COARSETIME", "coarsetime"),
            ("CARGO_FEATURE_REGEX", "regex"),
        ]
        .into_iter()
        .filter(|(env, _)| std::env::var_os(env).is_some())
        .map(|(_, name)| name)
        .collect();
        if !offending.is_empty() {
            println!(
                "cargo::error=feature(s) {} require `std` and cannot be combined with `no_std`; \
                 remove `no_std` or those features (note: `--all-features` is not supported, use `--features full`)",
                offending.join(", ")
            );
        }
    }
}
```

```rust
// src/lib.rs
#![cfg_attr(all(cfg_rs_no_std, not(test)), no_std)]
extern crate alloc;

#[cfg(all(
    cfg_rs_no_std,
    any(feature = "yaml", feature = "ini", feature = "rand",
        feature = "coarsetime", feature = "regex"),
))]
compile_error!(
    "`yaml`, `ini`, `rand`, `coarsetime` and `regex` require `std`; \
     remove `no_std` or those features (note: `--all-features` is not supported, \
     use `--features full`)"
);

pub(crate) mod sys;   // lock + collection shims, one place to audit
#[doc(hidden)]
pub mod __private;    // allocation re-exports for exported macros and derives
```

The conflict check exists twice on purpose: the build-script `cargo::error`
fires before the `std`-only dependency is compiled for a bare-metal target (where
the dependency's own "can't find crate `std`" would otherwise be the first thing
the user sees), and the `compile_error!` block keeps the message in the source
tree and cover tools that do not run build scripts.

Why a build script rather than repeating a predicate:

- The literal predicate is `any(not(feature = "std"), feature = "no_std")`. It
  would appear at ~18 gate sites; a single typo (a missing `not`, an `any` vs
  `all`) silently changes which items exist in which mode, and the failure shows
  up far from the mistake.
- `rustc-check-cfg` keeps `-D warnings`/`unexpected_cfgs` clean without listing
  the cfgs in `[lints.rust]`.
- rust-analyzer and docs.rs run build scripts, so IDE and docs behavior are
  preserved. `cargo` ≥ 1.77 understands the `cargo::` key syntax; the crate's
  MSRV is 1.85.

Alternative if a build script is unwanted: inline the predicate everywhere and
accept the repetition. It is the same semantics with more chances to get it
wrong; recorded in §8 D9.

`src/sys.rs` owns every mode switch that other modules need:

```rust
#[cfg(cfg_rs_std)]
pub(crate) use std::sync::{Mutex, MutexGuard};
#[cfg(cfg_rs_no_std)]
pub(crate) use spin::{Mutex, MutexGuard};

#[cfg(cfg_rs_std)]
pub(crate) use std::collections::{HashMap, HashSet};
#[cfg(cfg_rs_no_std)]
pub(crate) use alloc::collections::{BTreeMap as HashMap, BTreeSet as HashSet};

pub(crate) use alloc::sync::Arc;
```

`src/__private.rs` re-exports the `alloc` items that exported macros and derive
output need, so they never depend on the caller's prelude:

```rust
#[doc(hidden)]
pub use alloc::{
    boxed::Box, format, string::{String, ToString}, sync::Arc, vec, vec::Vec,
};
```

Both modules are internal plumbing; `__private` is `#[doc(hidden)]` but public
because macro output must be able to name it (the derive uses the same
`#[config(crate = "...")]` path it already threads through).

### 4.3 Synchronization

`ConfigLock` (`src/err.rs:103`) stays the internal abstraction; only the
concrete backend changes:

| Concern | `cfg_rs_std` | `cfg_rs_no_std` |
| --- | --- | --- |
| `Mutex`/`MutexGuard` | `std::sync` | `spin` (`spin_mutex`) |
| `lock_c` | `lock()` mapped to `LockPoisoned` | `lock()`, infallible |
| `try_lock_c` | `try_lock()` → `WouldBlock`/`Poisoned` | `try_lock()` → `Option` |
| `LockPoisoned` | reachable | never constructed (variant kept for API stability) |

Notes:

- `Refresher::push` (`src/configuration/mod.rs:420`) already uses `try_lock_c`
  to turn re-entrancy into `RefValueRecursiveError`; `spin::Mutex::try_lock`
  maps onto the same contract (`None` → `Ok(None)`).
- The hot path is unaffected: `Configuration::get` never takes a lock (it reads
  `self.source`); locks are only used during source registration, refresh, and
  `RefValue` access.
- `Configuration` auto traits are unchanged: it is `Send` and **not** `Sync`
  today (rustdoc reports `!Sync !UnwindSafe !RefUnwindSafe !Freeze Send`; the
  cause is `loaders: Vec<Box<dyn ConfigSource + Send>>`), and the `spin` backend
  does not change that. M1 adds static assertions (`assert_send::<Configuration>()`
  plus a documented note on `Sync`) so a future refactor cannot silently change
  it.
- Interrupt-context caveat is documented on `RefValue::with` and on the
  `no_std` section of the README (§7, R2).

### 4.4 Key/value caches: where the scratch buffer should live

`CacheString` (`src/key.rs`) and `CacheValue` (`src/configuration/mod.rs:61`)
exist to reuse one small `String` across key pushes. They are **scratch, not
configuration state**: nothing in them outlives a single
`Configuration::get`. Today `impl_cache!` (`src/lib.rs:220`) keeps them in
`thread_local!` cells.

#### What is actually wrong with that

Correctness is not the issue; the costs are:

1. `thread_local!` is `std`-only. That is the blocker — not "globals are bad".
2. The cache is best-effort by construction: `with_key_buf` already does
   `try_borrow_mut` and falls back to a freshly allocated instance when the cell
   is occupied (`src/lib.rs:240-255`). Nested expansion is real and tested
   (`${${g}}`, `${z:${a}}`, `src/configuration/mod.rs:1281-1286`), so nested
   parses allocate anyway.
3. Because the outer key cell is occupied during nested expansion, a *second*
   thread-local (`BUG`, `src/key.rs:47`) exists only to preserve the fast path
   for nested keys. One conceptual buffer is spread over two cells.
4. It is hidden state shared by unrelated callers: every `Configuration` and
   every direct `ConfigContext` user on a thread reuse the same buffer, memory
   is retained for the thread's lifetime, async tasks that migrate threads get
   no reuse, and there is no way to bound or inspect it.
5. A `no_std` "global" would need a `static` behind a lock. Holding that lock
   across nested expansion deadlocks; a `try_lock` fallback re-creates (2) while
   adding atomics and a lock to the hot path. That is strictly worse than a
   per-call buffer.

#### Option A — per-call buffer under `no_std` (chosen, M1)

```rust
#[cfg(cfg_rs_no_std)]
macro_rules! impl_cache {
    ($x:ident) => {
        impl $x {
            pub(crate) fn with_key<T, F: FnMut(&mut Self) -> Result<T, ConfigError>>(
                mut f: F,
            ) -> Result<T, ConfigError> {
                let mut buf = $x::new();
                (f)(&mut buf)
            }
        }
    };
}
```

`CacheString::with_key_place` (`src/key.rs:87`) delegates to `with_key` under
`no_std`, which also removes the need for the second `BUG` cell. Zero public API
change, no interior mutability, no lock in `get`, nesting trivially safe; the
`std` fast path is untouched. Cost: one or two small allocations per `get` in
`no_std`, where configuration is read at startup rather than per request.

#### Option B — caller-owned handle (deferred, target shape)

```rust
let mut buf = ConfigBuffer::new();
let port: u16 = config.get_with(&mut buf, "app.port")?;
// get(&self, key) == get_with(&mut ConfigBuffer::new(), key)
```

- `Configuration` stays a read-only snapshot and `get` stays `&self`.
- No `thread_local!` at all, in either mode, so the cache stops being a
  mode-gated concern and `std`/`no_std` share one implementation.
- Reuse is explicit, bounded and inspectable; `ConfigBuffer` is `Send` and
  needs no `Sync`.
- Prerequisites: `ConfigContext` must carry the scratch buffer, and nesting must
  be solved — either a pool inside `ConfigBuffer` or the mark-based `CacheKey`
  refactor below. That is why it is not M1.

#### Option C — the handle owned by `Configuration` (rejected)

- `get` must stay `&self`: `RefValue` closures and callers holding `&Configuration`
  depend on it, so the field would be `RefCell<...>` or `Mutex<...>`. `Mutex`
  puts a lock in the hot path; `RefCell` avoids that but adds a borrow check per
  `get`.
- Auto traits would **not** visibly change (Configuration is already
  `Send + !Sync`), but `!Sync` would stop being incidental and become
  load-bearing, and a double borrow would turn today's silent fallback into a
  panic unless the fallback is preserved.
- Nesting depth is data-dependent, so one cell is not enough. A depth-indexed
  pool cannot grow while outer frames hold `&mut` into it (that `&mut` borrows
  the pool), so it must be pre-grown with a fallback — the fallback survives and
  the nested-case allocation remains.
- It buys reuse only for depth-0 `get`; it does not help `from_map` or
  `inline_source!`, which build a throwaway `Configuration` per call; and it
  gives callers no control over the buffer.
- Verdict: workable, but it gives the buffer the wrong owner and keeps the
  complexity. The owner should follow the lifetime — call scope (A) or caller
  (B), not a long-lived object (C).

#### Enabler for B: mark-based `CacheKey`

`CacheString` already tracks `mark`; if a key recorded its own end offset instead
of holding `&mut CacheString`, nested keys could be pushed onto one buffer and
`as_str` would return the slice up to that key's end. One buffer then serves any
nesting depth, `BUG` disappears, and `ConfigBuffer` becomes a plain owned
buffer. This touches `src/key.rs` plus `ConfigContext`/error-key formatting
(`current_key()` currently reports the whole buffer) and should be done
deliberately, not as part of M1.

### 4.5 Collections

Private state (`HashSource`, `HashValue::sub_str`, `PartialKeyCollector`,
placeholder `history`) switches through `sys::{HashMap, HashSet}`. All methods
used are present on both flavors: `new`, `get`, `insert`, `remove`, `len`,
`contains`, `entry(..).or_insert_with`, iteration. Ordering differs, which is
irrelevant here: sources are looked up by exact key and key sets are
order-insensitive (array indices are tracked separately by
`HashValue::sub_int`).

Public impls are split by capability, not duplicated wholesale:

| Impl | `cfg_rs_std` | `cfg_rs_no_std` |
| --- | --- | --- |
| `FromConfig for HashMap<String, V, S>` (`value.rs:225`) | keep | dropped (no `BuildHasher`-generic map) |
| `FromConfig for BTreeMap<String, V>` (`value.rs:247`) | keep | keep (`alloc`) |
| `ConfigUnwrap for HashMap<String, T, S>` (`unwrap.rs:124`) | keep | dropped |
| `ConfigUnwrap for BTreeMap<String, T>` (`unwrap.rs:138`) | keep | keep |
| `ValidateLength for HashMap` (`validate.rs:132`) | keep | dropped |
| `ValidateLength for BTreeMap` (`validate.rs:138`) | keep | keep |
| `ValidateLength/ValidateBytes for OsString/PathBuf` | keep | dropped (`std` types) |

`impl_map_hash!` and the `HashMap` impls get `#[cfg(cfg_rs_std)]`. The `no_std`
documentation states that config structs use `BTreeMap` for map fields. A
`hashbrown`-backed `HashMap` impl is a possible M4 add-on if users ask.

### 4.6 Paths and errors

- New public alias: `pub type ConfigPath = std::path::PathBuf;` (`std`) /
  `pub type ConfigPath = alloc::string::String;` (`no_std`). The two path
  variants in `ConfigError` (`src/err.rs:20,22`) use it. Under `std` the alias
  *is* `PathBuf`, so every existing pattern match, `into()` and `Debug` print
  keeps working; the only visible change is the rustdoc rendering.
- `ConfigCause` becomes `Box<dyn core::error::Error + 'static>`; `std::error::Error`
  is a re-export of the same trait, so `std` users are unaffected.
- `ConfigError::from_cause` bound becomes `core::error::Error`.
- `ConfigError::LockPoisoned` stays. It is only constructed by the `std` lock.
- The compile-time `inline_source!` path must keep working under `no_std`
  (embedded firmware embedding a TOML file with `include_str!`). It only needs
  `ConfigPath: From<&'static str>` and `format!`, both satisfied by the alias and
  `__private::format!`.

`FromStringValue` impls split:

- `core::net::{Ipv4Addr, Ipv6Addr, IpAddr, SocketAddrV4, SocketAddrV6, SocketAddr}`
  stay in both modes (`core::net` exists since Rust 1.77).
- `PathBuf` and `OsString` become `#[cfg(cfg_rs_std)]`.
- `ConfigFromStr` uses `core::str::FromStr` + `core::error::Error` in both modes.

### 4.7 Source and builder gating

| Module / API | `cfg_rs_std` | `cfg_rs_no_std` |
| --- | --- | --- |
| `source::toml`, `source::json` | yes | yes (`alloc` mode) |
| `source::yaml`, `source::ini` | yes | no (dep is `std`-only; `compile_error!` if requested) |
| `source::random` (`rand`) | yes | no (M4) |
| `source::environment` (`PrefixEnvironment`) | yes | no |
| `source::args` (`ArgsSource`, `OsString`) | yes | no (M4: `from_str_args`) |
| `source::cargo` (`Cargo`, `init_cargo_env!`) | yes | **yes** — it is only a map plus `env!`, both `alloc`/`core`; collection goes through `sys` |
| `source::file` (`FileLoader`, fs, `SystemTime`) | yes | no |
| `inline_source_config` (currently `source/file.rs:95`) | yes | **yes** — move to `source/inline.rs`; it is pure string parsing |
| `register_by_ext`, `register_files`, `SourceOption`, `EnabledOption` | yes | no — split `file_block!` so parser module declarations stay unconditional |
| `Configuration::parse_args*`, `builder().args*()`, `.file()`, `.optional_file()`, `.env()`, `with_predefined*()`, `set_dir/set_name/set_profile`, `register_file/prefix_env` | yes | no (`#[cfg(cfg_rs_std)]` + `doc(cfg)`) |
| `Configuration::new/builder()/set/values/source/build/get/get_or/get_predefined/source_names/refresh/refresh_ref` | yes | yes |
| `prelude::from_map`, `from_static_map!`, `impl_enum!` | yes | yes (macro hygiene fix) |
| `prelude::from_env` | yes | no |

`RefValue` and refresh stay available in `no_std` (with `spin`), so a
`no_std` app can still reload configuration from a source it controls.

Every gated public item gets `#[cfg_attr(docsrs, doc(cfg(feature = "std")))]`,
matching the existing `rand`/`regex` style; the feature docs explain that the
effective rule is "`std` unless `no_std` is enabled".

### 4.8 Macros and derive hygiene

This is the part that is easy to miss: macro output is expanded in the *user's*
crate, and a `no_std` user has no `format!`/`vec!`/`ToString` in scope
(verified, §2.2).

- `from_static_map!` (`src/prelude.rs:30`) stops building a `HashMap` and
  instead builds a slice/`Vec` of pairs — `from_map` already accepts any
  `IntoIterator<Item = (K, V)>`. Then it needs no collection type at all:
  `$crate::from_map::<$ty, _, _, _>([$(($key, $value)),*], "")`.
  Note this also removes a needless `HashMap` allocation from a test helper.
- `inline_source!` expands to a call into the crate
  (`$crate::inline_source_dispatch(path, include_str!(path))`). The extension
  dispatch lives in `src/configuration/source/inline.rs`, where
  `#[cfg(feature = ...)]` refers to cfg-rs's features. The previous macro gated
  the arms at the call site, where `feature = "toml"` is the *user's* feature,
  so the parser arm vanished for crates that do not declare it — a latent bug
  the `no_std/` fixture exposed.
- `from_static_map!` builds a `Vec` of pairs and names `format!`/`ToString`
  through `$crate::__private`.
- `impl_cache!` is internal and gets the `cfg`-split shown in §4.4.
- Derive output (`cfg-derive/src/lib.rs`) replaces prelude-dependent items with
  fully qualified ones that respect `#[config(crate = "...")]`:
  - `format!("{}.{}", current_key, #key)` → `#crate_path::__private::format!(...)`
  - `#key.to_string()` → `#crate_path::__private::ToString::to_string(#key)`
  - `#message.to_string()` → same treatment
  - `::std::sync::OnceLock` (regex cache) stays, because `regex` implies `std`
    in M1; M4 replaces it with `#crate_path::__private::Once` backed by
    `spin::Once` and drops the `std` requirement from `regex`.
- `impl_enum!` keeps `value.to_lowercase()` (inherent `alloc` method, verified)
  but the generated `Result`/`Err` paths already use `$crate` and `context`,
  so nothing else changes.
- `cfg-derive` keeps `edition = "2018"` and its own `std` usage (a proc-macro
  crate always runs on the host); only its *output* must be allocation-path
  explicit.

### 4.9 Dependency matrix (resulting `Cargo.toml`)

```toml
[dependencies]
cfg-derive = { path = './cfg-derive', version = '=1.2.0' }
spin = { version = "0.9.9", default-features = false, features = ["spin_mutex"] }
toml = { version = "1.1.8", optional = true, default-features = false, features = ["parse", "serde"] }
serde_json = { version = "1.0.151", optional = true, default-features = false, features = ["alloc"] }
log = { version = "0.4.34", optional = true, default-features = false }
yaml-rust2 = { version = "0.13.0", optional = true, default-features = false }
rust-ini = { version = "0.21.3", optional = true }
rand = { version = "0.10.3", optional = true }
coarsetime = { version = "0.1.38", optional = true }
regex = { version = "1.13.1", optional = true }
```

- `toml` keeps `parse` and `serde` (needed for `toml::Value` and `from_str`);
  it does **not** need `display`.
- `serde_json`'s `alloc` feature replaces the default `std` feature.
- No dependency gets a `?/std` weak feature: a single dependency configuration
  must be valid for both modes, because `no_std` is selected by precedence, not
  by the absence of one dependency flag (§4.1 rule 2).
- `spin` is non-optional (§4.1 rule 4, D1).
- Every requirement stays a caret pinned to a verified version, per repository
  policy; no open-ended ranges. The newest verified `spin` major must be
  confirmed at implementation time (0.9.9 is what compiled in this
  investigation).

### 4.10 Public API available under `no_std`

| Available | Not available |
| --- | --- |
| `Configuration::{new, builder, set, values, source, build, get, get_or, get_predefined, refresh, refresh_ref, source_names}` | `Configuration::{parse_args*, with_predefined*}` |
| `ConfigurationBuilder::{set, values, source, build}` | `ConfigurationBuilder::{args*, file, optional_file, env, random}` |
| `FromConfig`/`ConfigUnwrap` derives, `ConfigValue`, `ConfigKey`, `ConfigError`, `ByteSize`, `RefValue`, `validate::*` (except `regex` rules), `impl_enum!`, `from_map`, `from_static_map!`, `inline_source!` | `prelude::from_env`, `source::{file, environment, args}`, `Cargo` profiles, `init_cargo_env!` wiring in `with_predefined*`, `PathBuf`/`OsString` conversions and validators, `HashMap`-typed config fields |
| `toml`, `json`, `log`, `Cargo`-as-a-source | `yaml`, `ini`, `rand`, `coarsetime`, `regex` |

---

## 5. Milestones and work breakdown

Status: M1–M3 implemented in this change; M4 remains deferred.

### M1 — Mode switch, predicate and `no_std` core

Goal: std stays green, and `cargo test --lib --features no_std,toml,json`
exercises the `no_std` code paths on the host.

| File | Work |
| --- | --- |
| `Cargo.toml` | `default = ["std"]`, `std`, `no_std`, `spin` dep, `alloc`-mode parser deps, `features = ["full"]` for docs.rs/playground, version bump |
| `build.rs` (new) | mode predicate + `rustc-check-cfg` (§4.2); included by `cargo package` automatically |
| `src/lib.rs` | `cfg_attr(cfg_rs_no_std, no_std)`, `extern crate alloc`, `#[cfg(all(test, cfg_rs_no_std))] extern crate std`, the `compile_error!` block for the `std`-only features, `sys`/`__private`, cfg-split `impl_cache!`, drop `use std::sync::*` |
| `src/sys.rs` (new) | lock/collection/Arc shims (§4.2) |
| `src/__private.rs` (new) | allocation re-exports (§4.2) |
| `src/err.rs` | `core::error::Error`, `ConfigPath`, `Box<dyn Error>` via `alloc`, cfg-split `ConfigLock` impls and poison helpers |
| `src/key.rs` | `alloc` imports, `with_key_place` fallback, collection shim |
| `src/value_ref.rs` | `sys::{Arc, Mutex}` |
| `src/configuration/mod.rs` | imports, collection shim, `core::mem`, cfg gates for args/file/env/predefined, `ConfigPath` use, `cfg(test)` fixups |
| `src/configuration/value.rs` | `core::{any, cmp, convert, hash, net, str, time}`, cfg-split `PathBuf`/`OsString` and `HashMap` impls |
| `src/configuration/source/{mod,file,memory,environment,args,cargo}.rs` | module gating, `inline_source_config` move, collection shim, split `file_block!` |
| `src/prelude.rs` | `from_static_map!` rewrite, gate `from_env` |
| `src/validate.rs`, `src/unwrap.rs`, `src/configuration/value/byte.rs` | `core` paths, cfg gates for `std`-only impls |
| `src/test.rs` | test support only; gate the `PathBuf`/`SocketAddr` fixtures (`src/test.rs:15,302-303`) and their tests with `cfg_rs_std`, since the `PathBuf`/`OsString` `FromStringValue` impls are `std`-only |
| `*::test` modules | gate individual tests that call `file`/`with_predefined`/`env`/`PathBuf` APIs with `cfg_rs_std`, so the remaining core tests run in both modes; integration tests (`tests/public_api.rs`) are `std`-only and stay out of the `no_std` runs |

Acceptance: `cargo test --lib --features no_std,toml,json` green;
`cargo test --workspace --features full` still green;
`cargo clippy --all-targets --features full -- -D warnings` clean;
`cargo check --features no_std,yaml` fails with the intended message.
Estimated ~500–600 lines, concentrated in `configuration/mod.rs` and the
sources.

### M2 — `no_std` parsers and macro/derive hygiene

- `toml`, `json`, `log` compile in `no_std` mode; `inline_source!` works without
  `std`.
- `cfg-derive` output and `from_static_map!` use `__private` paths.
- Add a `no_std` fixture crate (`no_std/`, `[workspace] exclude`) that depends
  on `cfg-rs` with `features = ["no_std", "toml"]` (defaults left on, so the
  fixture proves the new switch) and exercises `inline_source!("../../app.toml")`
  + `builder().source(...)` + `get::<T>()`. It is built by `local_test.sh`, so
  the claim is tested rather than asserted.

Acceptance: `cargo build --features no_std,toml,json,log` and the fixture crate
build; `tests/public_api.rs` still passes (it covers the default `::cfg_rs`
derive path, while unit tests cover `#[config(crate = "crate")]`).

### M3 — Matrix, CI, docs, release

- `local_test.sh`: `cargo test --workspace --features full` (replaces
  `--all-features`); a host `cargo check` loop over `no_std`,
  `no_std,toml`, `no_std,json`, `no_std,log`, `no_std,toml,json,log`, plus
  `--no-default-features --features toml` (the `!std` idiom) and the expected
  failures for `no_std,yaml` / `--all-features`.
- `.github/workflows/rust.yaml`: same replacements, plus a `thumbv7em-none-eabihf`
  job with `cargo build --features no_std,toml,json,log`. This is the only check
  that proves transitive dependencies are really `no_std`.
- `[package.metadata.docs.rs]` and `[package.metadata.playground]` switch from
  `all-features = true` to `features = ["full"]`.
- README: a `no_std` section with the exact one-line switch
  (`features = ["no_std"]`), the supported sub-set, the `BTreeMap` note, the
  precedence rule ("`no_std` wins; do not combine with `yaml`/`ini`/`rand`/
  `coarsetime`/`regex`"), the locking caveat, and a note that `--all-features`
  is not supported. The README is the crate-level doc, so `no_std`-only snippets
  use `ignore`/`text` fences (doctests run in `std` mode).
- `CONTRIBUTING.md`: the rule that new code must gate on `cfg_rs_std`, never on
  `feature = "std"`.
- Versions: `cfg-rs` 1.1.1 → **1.2.0** (D6, settled),
  `cfg-derive` 1.1.0 → **1.2.0** (hygiene only, kept in lockstep with cfg-rs),
  publish `cfg-derive` first (the repository does `cargo package` against the
  published derive).

### M4 — Deferred follow-ups

1. `no_std` regex: replace the derive's `OnceLock` with a `__private::Once`
   (`spin::Once`) and drop the `std` implication from `regex`. Verified feasible:
   `regex` 1.13.1 is `#![no_std]`.
2. Pluggable RNG for `rand` under `no_std` (`rand::RngCore` supplied by the
   user, or a `getrandom`-backed seed), which also needs a decision about
   which sources may panic without entropy.
3. `ArgsSource::from_str_args` so CLI-style parsing is usable without `OsString`.
4. Optional `hashbrown` feature to keep `HashMap` config fields in `no_std`.
5. Caller-owned key buffer (`ConfigBuffer` + `get_with`) after the mark-based
   `CacheKey` refactor; removes the last thread-locals and gives `no_std` the same
   allocation reuse as `std`.
6. `portable-atomic` support for CAS-less targets.

---

## 6. Testing and verification

```bash
# std, unchanged behavior (note: --all-features is invalid by design)
cargo build --features full
cargo test --workspace --features full
cargo clippy --all-targets --features full -- -D warnings
cargo fmt --all -- --check

# the requested switch: defaults stay on, no_std wins
cargo check --features no_std
cargo check --features no_std,toml
cargo check --features no_std,json
cargo check --features no_std,log
cargo check --features no_std,toml,json,log

# the classic idiom still selects no_std
cargo check --no-default-features --features toml

# std escape hatch
cargo check --no-default-features --features std,toml

# exercise the no_std code paths (per-call caches, BTreeMap shim, spin lock)
cargo test --lib --features no_std,toml,json

# bare metal: proves dependencies are really no_std (CI only)
rustup target add thumbv7em-none-eabihf
cargo build --target thumbv7em-none-eabihf --features no_std,toml,json,log

# expected failures: assert the diagnostic, not just the exit code
cargo check --features no_std,yaml 2>&1 | grep -q 'cannot be combined with `no_std`'
cargo check --all-features 2>&1 | grep -q '`--all-features` is not supported'

# fixture crate from M2
cargo build --manifest-path no_std/Cargo.toml
```

Additional checks:

- Static assertions for auto traits: `Configuration: Send`, `RefValue<T>: Send +
  Sync` for `T: Send + 'static`.
- A CI grep guards the single-predicate rule:
  `! grep -rn 'feature = "std"' src/` (only `cfg_rs_std` may appear in `src/`).
- Keep the existing `--lib` feature-matrix runs. `cargo test` without default
  features needs the test-only `extern crate std` in `lib.rs`, and doctests are
  not part of the `no_std` matrix (they assume `std` APIs).
- `no_std` verification is lib-only on purpose: `--lib` skips integration tests
  and examples, which are `std` binaries (`tests/public_api.rs` uses `.file()`,
  `with_predefined_builder()` and `HashMap` fields; `examples/*` use `std`).

---

## 7. Risks and mitigations

| # | Risk | Mitigation |
| --- | --- | --- |
| R1 | A `no_std` feature is not "free": someone will try `--all-features` | `compile_error!` names the offending feature and points at `--features full`; CI, `local_test.sh`, docs.rs and playground all use `features = ["full"]` |
| R2 | Spin lock spins forever if an interrupt handler re-enters `RefValue::with` or triggers a refresh while the main context holds the lock | Document the constraint; note that `get` is lock-free; keep `try_lock` for `Refresher::push`; `portable-atomic`/`critical-section` alternative recorded in M4 |
| R3 | Adding `cfg`s silently changes auto traits | Static assertions in tests; `Configuration` is already `!Sync` because of `loaders`, documented in the design |
| R4 | BTreeMap ordering changes observable behavior | No code relies on ordering (verified: key lookups by exact key, `sub_int` tracks array bounds, `source_names()` iterates `loaders`) |
| R5 | Feature unification: a dependency can enable `std` while another requests `no_std` | `no_std` wins, so the failure mode is a loud missing-method error in the `std` consumer, not a silent `std` link in firmware. Documented in the README |
| R6 | Macro/derive hygiene regressions break users who renamed the crate | Test both `#[config(crate = "crate")]` (unit tests) and the default `::cfg_rs` path (`tests/public_api.rs`); apply `cfg_crate_path` consistently |
| R7 | `ConfigPath = String` under `no_std` changes `Debug` output for path errors (quoted string) | Only affects `no_std`, where file errors do not occur; document in the variant docs |
| R8 | Per-call allocation in `no_std` `get` | Accept for M1; `ConfigBuffer` is M4; measure before optimizing |
| R9 | `toml`/`serde_json`/`log` are now compiled without their `std` features in `std` builds | Verified they only add unused APIs (`From<HashMap>`, `from_reader`, `set_boxed_logger`); values, `Display` and `core::error::Error` are identical. Call it out in the changelog |
| R10 | MSRV drift: `core::error::Error` (1.81), `alloc` collections, `cargo::` build-script syntax (1.77) | All within the 1.85 MSRV; the 1.85 CI leg runs the `no_std` builds |
| R11 | `#[warn(missing_docs)]`/`unreachable_pub` on the new `pub` items (`ConfigPath`, `__private`) | `ConfigPath` gets docs + example; `__private` is `#[doc(hidden)]` |
| R12 | Mixed graph: one consumer's `no_std` disables `std` APIs for everyone | Inherent to additive features; choose the loud failure direction; document precedence; std consumers in a mixed graph can be identified quickly from the missing-method error |
| R13 | `default-features = false` changes meaning: it used to be a no-op (defaults were empty) and now selects `no_std` | Treated as a bug fix (D6, settled), shipped as `1.2.0`; mandatory release-note entry with the one-line fix (`features = ["std"]`) and the `--all-features` change |
| R14 | Build script becomes a required part of the build (IDE, docs, packaging) | Cargo, rust-analyzer and docs.rs all run build scripts; `cargo package` includes it; kept dependency-free and side-effect-free |
| R15 | `spin` is unused in `std` builds, so cargo reports an unused dependency | `src/sys.rs` references it in `std` builds behind `use spin as _;`; the dependency stays non-optional by D1 |

---

## 8. Decisions

All decisions are settled: D1, D2, D6 and D8 in v3, D9 in v4. D3, D4, D5, D7
and D10 were implemented as recommended.

| # | Decision | Status / recommendation |
| --- | --- | --- |
| D1 | How `no_std` gets its lock | **DECIDED (v3): (a) non-optional `spin`.** One rule for every `no_std` invocation, including `default-features = false` and cfg-rs's own CI lines. Rejected: (b) optional `spin` + `compile_error!` for `!std` (extra flag on the documented idiom), (c) internal `unsafe` spinlock, (d) `critical-section` (forces every user to provide an implementation) |
| D2 | Feature naming | **DECIDED (v3): `no_std`** (matches the request and the cfg name). `std` stays the default so plain builds and the `std`-only parser features keep working |
| D3 | How to represent paths in `ConfigError` | `pub type ConfigPath` alias (§4.6); no new variants, no breaking change under `std` |
| D4 | Is `toml` + `json` + `log` the right `no_std` feature set for M1? | Yes. `yaml`/`ini` are blocked upstream; `rand`/`regex` need separate designs |
| D5 | Should `no_std` error variants be `cfg`-gated instead of aliased? | No — `inline_source!` needs `ConfigFileNotSupported` in `no_std`, and gating variants would be a breaking change |
| D6 | Version for this change | **DECIDED (v3): `1.2.0`.** The `default-features = false` semantics change is treated as a bug fix (the flag was previously a no-op because `default` was empty, and its new meaning is the ecosystem-standard one). `--all-features` is not a semver surface. The release notes must still call out both changes explicitly |
| D7 | Should the `no_std` fixture live in `tests/` or `no_std/`? | `no_std/`, listed under `[workspace] exclude`, built explicitly by `local_test.sh` and CI |
| D8 | Should the key cache leave `thread_local!` entirely? | **DECIDED (v3): option A** — per-call buffer under `no_std`, thread-local under `std` (§4.4). Option B (`ConfigBuffer` + `get_with` after a mark-based `CacheKey` refactor) stays a deferred M4 item; option C (owned by `Configuration`) is rejected |
| D9 | Build script vs inline predicate | **DECIDED (v4): build script.** One definition, typo-proof, `check-cfg`-clean. Implemented in `build.rs`; the inline `any(not(feature = "std"), feature = "no_std")` form is documented as the fallback |
| D10 | Should `no_std` also imply `default-features = false` semantics for future parsers? | Yes by rule: every new optional dependency must be declared in `alloc` mode and be usable in both modes, or be listed in the `compile_error!` set |

---

## 9. Alternatives considered

1. **`no_std` without `alloc` (heavily borrowed config).** Requires
   `ConfigValue<'a>` borrowing from source buffers, a `Vec`-free source model and
   a different derive contract. Out of proportion for this request; recorded as
   N1.
2. **Only `std` as a default feature (v1 design): `default-features = false`
   selects `no_std`.** Correct and ecosystem-idiomatic, but it does not provide
   the requested `no_std` switch, and `features = ["no_std", "toml"]` would
   compile `toml` with `std` unless dependency propagation is dropped too.
   Superseded by the precedence rule, which supports both spellings.
3. **`no_std` feature that only enables the spin backend, with `std` still
   gating the code.** Rejected: with defaults on, `features = ["no_std"]` would
   leave `std` code enabled, which is exactly what the request says must not
   happen.
4. **A separate `cfg-rs-core` crate containing the alloc-only model, with
   `cfg-rs` re-exporting it.** Cleanest long-term split, but it moves every
   public path and doubles the release choreography. The two-mode approach gets
   the same user-visible result with far less churn; the crate can be split
   later if the `cfg` density becomes a maintenance problem.
5. **`RefCell`-based configuration under `no_std` (no lock).** Cheaper to
   implement, but `Arc<RefCell<T>>` is neither `Send` nor `Sync`, so `RefValue`
   would lose multi-core sharing — a functional regression, not just an
   implementation detail. This is distinct from moving only the key cache: see
   §4.4, option C.
6. **`critical-section` instead of `spin`.** The right primitive for interrupt
   safety, but it requires the application (or a HAL) to provide the
   implementation; a configuration library must not force that.
7. **Keep `thread_local!` and require `std`.** Rejected: it is exactly the
   global state that makes `no_std` impossible, and the replacement is small.

---

## 10. One-line summary

`no_std` + `alloc` is a bounded, mechanical change: `default = ["std"]` plus a
`no_std` feature that wins over `std`, one `build.rs` predicate (`cfg_rs_std` /
`cfg_rs_no_std`) behind every gate, `alloc`-mode parser dependencies so the
switch also turns off their `std` features, a non-optional `spin` lock,
per-call key caches instead of thread-locals, `BTreeMap`/`BTreeSet` shims, a
`ConfigPath` alias, `std`-gated I/O sources, and allocation-explicit
macro/derive output — with `toml`, `json` and `log` as the `no_std` parser set,
`compile_error!` for invalid feature combinations, and a bare-metal CI job as
the acceptance gate.
