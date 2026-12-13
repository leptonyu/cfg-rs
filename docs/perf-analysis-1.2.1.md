# Performance analysis of cfg-rs 1.2.1 (commit `5c57ea5`)

Scope: the newest change on `main`, "fix: restore from_static_map borrows and
self-contained regex validators" (`5c57ea5`, +148/-9 across 8 files). The
earlier 1.2 feature work (strict loading, `no_std`, command-line args) is not
covered here.

Update: the main costs found below and a second pass over the build/read paths
were implemented in 1.2.2, which is in the working tree. See the follow-up
section at the end for the new numbers and the behavior notes.

## Verdict

The change is **performance-neutral**. Every measured case has exactly the same
allocation count and allocated bytes as 1.2.0 (`286fe51`), and wall-clock
differences are inside run-to-run noise (about ±5–10%). This is expected from
the shape of the diff:

- `$key.to_string()` and the old `ToString::to_string($key)`/`&$key` form
  monomorphize to the same `ToString`/`Display` call. Both produce an owned
  `String`; the new form only removes the `&` requirement (1.2.0 rejected owned
  expressions — reproduced as a compile error, not a runtime difference).
- The regex validator now names `cfg_rs::__private::regex::Regex` instead of
  `::regex::Regex`. It is the same type from the same crate version; the
  re-export is a compile-time facade. `OnceLock` caching is unchanged.
- `__private::format!` only fires on the error path, which the derive makes
  unreachable for valid programs (patterns are validated at macro-expansion
  time).
- The remaining files are version bumps, docs, and `no_std` fixture coverage.

Two real costs showed up while measuring the affected paths. Both predate this
commit and both are worth knowing when reading (or writing) benchmarks:
the `rand` source that `from_map`/`from_env` register unconditionally, and the
eagerly built field key on every validated field.

## Method

- rustc 1.100.0, release profile, Apple M4, macOS; single-threaded loops.
- A temporary integration test with a counting global allocator plus
  `Instant`: 1,000 warm-up iterations, 100,000 measured iterations, results
  reported per call. The probe is reproduced in the appendix; it was removed
  after the measurements so the tree stayed clean.
- Same probe run on `5c57ea5` and on `286fe51` (1.2.0), with `--features full`
  and with default features (which disables `rand` and `regex`).
- Allocation counts are deterministic. Times are not: repeated runs of the
  same case varied by up to ~8%, so only differences larger than that are
  meaningful.

## Results

### `--features full`, 1.2.1 vs 1.2.0

| Case | 1.2.1 ns/call | 1.2.0 ns/call | allocs/call | B/call |
| --- | ---: | ---: | ---: | ---: |
| `from_static_map!`, 3 pairs, `&str` | 7,365 | 7,478 | 265 | 20,793 |
| `from_static_map!`, 3 pairs, borrowed `String` | 7,178 | 7,235 | 265 | 20,793 |
| `from_map` with a prebuilt pair array | 7,178 | 7,257 | 264 | 20,649 |
| Fluent builder, 3 pairs, `&str` values | 1,777 | 1,857 | 69 | 6,459 |
| Fluent builder, 3 pairs, owned values | 1,770 | 1,809 | 72 | 6,465 |
| Regex hit, one field, full build | 6,089 | 6,200 | 228 | 17,853 |
| Regex, warm `get` on a prebuilt config | 88 | — | 2 | 7 |
| Plain `get`, same shape, no validator | 67 | — | 1 | 3 |
| First regex `get` (pattern compile) | 26,000–51,000 | 33,500 | — | — |

`from_static_map!` with three pairs costs about 7.4 µs, but only ~1.8 µs of that
is the configuration build; see the random-source section below.

### Default features (no `rand`, no `regex`)

| Case | 1.2.1 ns/call | 1.2.0 ns/call | allocs/call | B/call |
| --- | ---: | ---: | ---: | ---: |
| `from_static_map!`, 3 pairs, `&str` | 2,254 | 2,298 | 76 | 6,621 |
| `from_map`, pair array | 1,889 | 1,906 | 75 | 6,477 |
| Fluent builder, 3 pairs, `&str` values | 1,956 | 1,778 | 69 | 6,459 |
| `from_map`, one pair | 917 | 924 | 37 | 2,869 |
| `from_map`, zero pairs | 124 | 128 | 3 | 28 |
| `get` on a prebuilt config, 3 fields | 156 | 157 | 2 | 2 |

Wall-clock spreads of up to 10% between two runs of the same case (the builder
row above is one) are measurement noise, not a change: the allocation columns
are identical, and the builder is not touched by this commit.

## Where the time goes

### The `rand` source dominates when `full` is enabled

`from_map` (and therefore `from_static_map!`) calls `builder.random()` whenever
the `rand` feature is on, and `from_env` does the same. The `Random` source
registers twelve keys (`random.u8` … `random.isize`), which costs about
**190 allocations and 5.1 µs per configuration build**, even when the
configuration never uses a `${random.*}` placeholder:

| Case | all features | default features | delta |
| --- | ---: | ---: | ---: |
| `from_map`, zero pairs | 5,059 ns / 195 allocs / 11,848 B | 124 ns / 3 allocs / 28 B | +4.9 µs / +192 allocs |
| `from_map`, one pair | 6,086 ns / 226 allocs / 17,809 B | 917 ns / 37 allocs / 2,869 B | +5.2 µs / +189 allocs |
| builder, 3 owned values (with `.random()` when available) | 6,982 ns / 261 allocs / 20,637 B | 1,905 ns / 72 allocs / 6,465 B | +5.1 µs / +189 allocs |

So under `full`, roughly two thirds of a `from_static_map!` call and about 85% of
`from_map(one pair)` is random-source registration. Allocation and time counts
are identical in 1.2.0, so this commit neither caused nor fixed it. It matters
for two reasons: any benchmark of `from_map`/`from_env` under `full` is really
measuring the random source unless it subtracts this floor, and a caller that
builds configurations per request pays 5 µs and ~190 allocations each time.

### `from_static_map!` overhead relative to a hand-written builder

With default features and three pairs, the macro costs 76 allocations against
72 for a builder fed owned values and 69 for one fed `&str` values. The
four-allocation difference from the owned-value chain is three pair-key
`String`s (the key is stringified into the pair and then copied into the
source) plus the pair `Vec` buffer. Emitting an array instead of a `Vec` drops
that buffer: 75 allocations and 144 fewer bytes. Values are converted once and
moved into the source, so they cost the same as owned builder values.

Borrowed `String` inputs cost the same as `&str` literals (265 allocations under
`full`, 76 under default features), and passing a truly owned `String`
measured the same 265 under `full`, because `ToString` copies rather than
moves. That is the documented contract of the macro (it is a test helper), so
there is no cheap way to make an owned `String` input cheaper without
specialization or a custom conversion trait, and no need to.

### Regex validators

The generated code is one `static OnceLock<Result<Regex, String>>` per
`(type, pattern)` pair, initialized with `get_or_init` at validation time:

- First validated `get` for a pattern: 26–51 µs, almost entirely inside
  `Regex::new`. It is paid once per type and pattern per process. Patterns are
  deduplicated within one struct (the derive keys the cache by pattern text)
  but not across structs, so the same pattern on two types compiles twice.
- Cached hit: 9.3 ns for `Regex::is_match("^[a-z]+$", "abc")`; the full
  validator adds about 22 ns over a plain parse (`get` on a single validated
  field is 88 ns vs 67 ns without the validator) and one allocation. That
  allocation is not regex: it is the qualified field key
  (`context.current_key()` joined with the field name) that the derive builds
  eagerly on every validated field, even on success.
- Invalid patterns are rejected by the derive at compile time (a
  `#[validate(regex = "(")]` fixture fails to compile), so the cached-error
  branch with its `message.clone()` is effectively dead code in normal builds.
  No runtime cost to remove or keep.

### Compile time and binary size

No expected effect, and none was measured separately. The diff changes token
paths and adds one `use` item per macro expansion; the set of monomorphized
functions is unchanged, and `pub use regex;` behind
`#[cfg(feature = "regex")]` neither links a second copy of the crate nor
changes codegen. Under `no_std` the regex feature is unavailable in both
versions, so that target is unaffected as well.

## Recommendations

1. **Do not change 1.2.1 for performance.** The measured behavior is identical
   to 1.2.0; the fix is purely about what compiles. Items 2 and 3 below are
   implemented in 1.2.2, so 1.2.1 itself stays untouched.
2. **For 2.0, stop registering the random source unconditionally.** It is the
   largest avoidable cost in these code paths. Options: scan the configured
   pairs for `${random.` before adding the source, special-case `random.*`
   lookups in value resolution, or make `from_map`/`from_env` opt in. Any of
   them removes ~5 µs and ~190 allocations per build under `full`; keep 1.x
   behavior unchanged.
3. **Optional micro-optimization:** emit an array instead of a `Vec` in
   `from_static_map!` (one allocation and 144 bytes per call). It is probably
   not worth the extra macro arm for a helper documented as test-only.
4. **Optional micro-optimization:** build the field-key string lazily (only
   when a rule fails) instead of on every validated field. Saves one
   allocation per validated field per `get`.
5. **Do not** add specialization or a custom conversion trait just to move
   owned `String`s in `from_static_map!`; the measured difference is nil, and
   the macro's `Display`-stringify contract makes copies inherent.

## Threats to validity

- One machine, one compiler version, release profile, microbenchmarks only;
  allocator behavior on macOS may differ from Linux CI.
- Times come from repeated runs on a warm target directory and a mostly idle
  machine; individual runs of the same case varied by ±5–10%, so the tables
  show representative values. Allocation counts are exact and are the primary
  evidence.
- The `from_static_map!` numbers under `full` are dominated by the random
  source, as shown above; use the default-feature table to compare macro
  overhead itself.

## Reproduction

Recreate `tests/perf_probe.rs` from the condensed probe below (the full probe
added the builder, array, and random-source variants in the same shape; it was
removed after measuring), then:

```bash
# 1.2.1
cargo test --release --features full --test perf_probe -- --nocapture
cargo test --release --test perf_probe -- --nocapture

# 1.2.0 baseline
git checkout --detach HEAD^
cargo test --release --features full --test perf_probe -- --nocapture
cargo test --release --test perf_probe -- --nocapture
git checkout main
```

The probe is a temporary integration test; it compiles the same source against
both versions (owned expressions must be borrowed for 1.2.0, which is the
compatibility point of the fix). Condensed version:

```rust
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use cfg_rs::*;

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[derive(Debug, FromConfig)]
struct Plain {
    port: u16,
    host: String,
    name: String,
}

#[derive(Debug, FromConfig)]
struct RegexOk {
    #[validate(regex = "^[a-z]+$")]
    host: String,
}

fn measure<F: FnMut()>(mut f: F) -> (f64, f64) {
    for _ in 0..1_000 {
        f();
    }
    let allocs = ALLOCS.load(Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..100_000 {
        black_box(f());
    }
    let ns = start.elapsed().as_nanos() as f64 / 100_000.0;
    let allocs = (ALLOCS.load(Ordering::Relaxed) - allocs) as f64 / 100_000.0;
    (ns, allocs)
}

#[test]
fn probe() {
    let (ns, allocs) = measure(|| {
        black_box(from_static_map!(Plain, {
            "port" => "8080",
            "host" => "h",
            "name" => "n",
        }));
    });
    println!("from_static_map! {ns:.1} ns, {allocs:.0} allocs");

    let (ns, allocs) = measure(|| {
        black_box(from_static_map!(RegexOk, { "host" => "abc" }));
    });
    println!("regex hit {ns:.1} ns, {allocs:.0} allocs");
}
```

Run the condensed probe with `--features full` (the regex case needs the
feature). The full probe also covered default features by gating the regex
structs behind `#[cfg(feature = "regex")]`.

## Follow-up: implemented in 1.2.2

The working tree now carries the main items from the analysis plus further
passes over the build and read paths, version `1.2.2` (not released yet;
`cfg-derive` is also `1.2.2` for the lazy validation key).

### What changed

- **Random source resolves on demand.** `Random::load` no longer inserts the
  twelve `random.*` keys; it sets a flag on the in-memory source, and
  `HashSource` resolves `random.*` lookups through `ConfigValue::Rand` and
  synthesizes the namespace for presence checks and `collect_keys`
  (`source_names`, strict source classification, user-value precedence, and
  `ConfigNotFound` without the source are unchanged). `from_map`/`from_env`
  enable the flag without registering a loader at all, since their
  configuration is not exposed.
- **Builder values are merged, not reloaded.** `ConfigurationBuilder` used to
  flush its values by registering them as a cached source, which parsed every
  key into a scratch `HashSource` and then copied it again into the
  configuration: three materializations of the same values. A direct
  `HashSource` merge moves the entries, preserves first-value-wins precedence,
  origin, `random`, children, and indexed bounds, and keeps the `builder` loader
  name that `source_names()` reports. A leaf-value snapshot (keys and values
  only) stays in the loader slot so `refresh()` still restores the values;
  `from_map`/`from_env` build a transient configuration and skip the snapshot.
  When the configuration has no values yet, the merge moves the whole map
  instead of reinserting every entry. `PredefinedConfigurationBuilder` memory
  values use the same path.
- **Fast key insertion.** Flat keys bypass the partial-key parser, and
  dot-separated paths are split once and inserted from slices; only keys with
  `[`/`]` fall back to the generic path. Cache reloads, environment variables,
  arguments, and the cargo source use the same path through
  `ConfigSourceBuilder::set_str`.
- **Static source names are borrowed.** `HashSource::name` is a
  `Cow<'static, str>`, so the common `configuration`/`builder` names allocate
  nothing; an empty builder now allocates zero times.
- **No temporary strings per index.** `PartialKey::update_string` writes indices
  via `write!`, removing one allocation for every `arr[0]`-style key push.
- **Bool/enum parsing does not lowercase eagerly.** `bool_from_str_value` uses
  `eq_ignore_ascii_case`, and `impl_enum!` goes through
  `__private::lowercase_if_needed`, which borrows already-lowercase ASCII and
  only allocates for uppercase/non-ASCII input. `ConfigSuit`-style parses with
  several bools drop those allocations.
- **Defaults are cloned only when used.** The field default is no longer cloned
  into the context when a non-empty value exists; the absent/empty paths behave
  as before.
- **Map/vector parsing reads children directly.** Named children and the indexed
  count come from the source without building a temporary `HashSet` collector;
  map keys are sorted as before.
- **Validation field keys are lazy.** The derive emits a temporary closure that
  only builds `parent.field` when a rule fails, so the success path of a
  validated field allocates only the parsed value.
- **`from_map` reserves from the iterator hint**, using only the guaranteed
  lower bound, so arrays and vectors of pairs do not grow the value map several
  times while a loose upper bound is never trusted.
- **Absent `Option<T>` no longer builds an error.** `FromConfig` exposes a hidden
  `absent_is_none` predicate that the `FromValue` blanket impl sets; `Option`
  returns `None` before constructing a `ConfigNotFound` that it would discard.
  Containers, structs, and field defaults still take the full path.
- **Plain strings skip placeholder machinery.** A quick byte scan returns early
  when the value contains no `$`, `\`, or `}`, avoiding the thread-local
  placeholder buffer for ordinary strings.
- **Environment keys are normalized in one pass** instead of `to_lowercase`
  followed by `replace`.
- **`from_static_map!` uses an array** instead of a `Vec` for its pairs, with a
  separate typed empty-map arm (from the first pass).

### Measurements

Same method as above (release, M4, 100,000 iterations; allocation counts are
exact, times are representative and varied by up to ~10% between runs):

| Case | 1.2.1 | 1.2.2 | change |
| --- | ---: | ---: | ---: |
| `from_map`, 0 pairs (`full`) | 5,059 ns / 195 allocs / 11,848 B | 106 ns / 1 / 8 | −98% time, −194 allocs |
| `from_map`, 1 pair (`full`) | 6,086 ns / 226 / 17,809 | 392 ns / 10 / 734 | −94% time, −216 allocs |
| `from_static_map!`, 3 pairs (`full`) | 7,365 ns / 265 / 20,793 | 677 ns / 20 / 1,730 | −91% time, −245 allocs |
| builder, 3 flat pairs (`full`) | 1,589 ns / 67 / 6,457 | ~600 ns / 21 / 2,040 | −62% time, −46 allocs |
| builder + `.random()` + `get` (`full`) | 6,982 ns / 261 / 20,637 | 928 ns / 32 / 2,308 | −87% time, −229 allocs |
| `from_static_map!`, 3 pairs (default) | 2,254 ns / 76 / 6,621 | 674 ns / 20 / 1,730 | −70% time, −56 allocs |
| empty builder | 60 ns / 2 / 20 | 67 ns / 0 / 0 | zero allocations |

Read paths, measured on prebuilt configurations:

| Case | 1.2.1 | 1.2.2 |
| --- | ---: | ---: |
| `get::<ConfigSuit>` (arrays, maps, bools, `Result`) | 22 allocs / 1,019 B | 20 allocs / 867 B |
| `get::<Option<String>>` for an absent key | 1 alloc | 0 allocs |
| validated field on the success path | 2 allocs | 1 alloc |
| defaulted field with a configured value | 2 allocs | 1 alloc |

The builder row still pays the refresh snapshot (a few allocations for the
three-key case); a configuration that is never refreshed cannot avoid it
without making `refresh()` lose the builder values, which is why
`from_map`/`from_env` opt out explicitly. The `ConfigSuit` time
stayed in the 1.4–1.7 µs range across runs (noise); the remaining allocations
are the returned data itself (`Vec`/`HashMap` buffers and `String`s) plus one
`String` per map key, so there is little left to remove without changing the
public types.

### What is left

- **`from_env` startup is dominated by `std::env::vars()`**, which allocates an
  owned pair for every process variable (~7 µs in this environment). The safe
  Rust API has no borrowed iterator; a platform-specific `/proc` or `environ`
  reader would be needed and is not worth it for a startup path.
- **`with_predefined` is dominated by file parsers** (mainly `yaml-rust2` when
  `app.yaml` is present), not by cfg-rs; the sample shows cfg-rs' share as the
  environment scan and the value merge.
- **File sources are still parsed into a cache and copied once** on first load
  so `refresh()` can reuse an unchanged parse. Removing that copy means
  choosing between re-parsing on refresh and keeping the cache; left for 2.0.
- `from_env` still pays `std::env::vars()` allocations for every process
  variable; the safe standard-library API has no borrowed iterator.

Validation: `cargo fmt --all -- --check`, `cargo clippy --all-targets --features
full -- -D warnings`, `deslop-please --features full`, the workspace tests with
full and default features, the full `local_test.sh` feature matrix, the
`no_std` fixture, and all examples pass.

## Follow-up: derive codegen in 1.3.0

1.3.0 moves the per-field lookup out of the derive's generic code. The derive
used to emit `context.parse_config::<T>("field", default)` for every field. That
function is generic, so every distinct field type monomorphized the whole lookup
— key push, read recording, placeholder expansion, field default handling — into
the consumer crate, on top of the field type's own parse. With many config
structs the mechanism, not the parsing, was most of the generated code.

### What changed

- `ConfigContext::begin_field` and `ConfigContext::end_field` are new
  `#[doc(hidden)]` runtime helpers. `begin_field` performs the non-generic
  lookup (push key, record the read, resolve placeholders, apply the field
  default, install it on the context) and returns a `FieldParse` holding the
  resolved `ConfigValue`, the key mark, and the previous field default.
  `end_field` restores the default and pops the key.
- The derive now emits one `context.parse_field::<T>(key, default)` call per
  field. `parse_field` is a thin per-type trampoline around `begin_field` +
  `T::from_config` + `end_field`; it is the only generic piece, so the lookup is
  compiled once instead of once per field type.
- The struct tail is unchanged: the all-`Some` arm still constructs `Self`, and
  `check_struct_shape` replaces the inlined shape block with a shared helper
  whose permissive fast path is a single inlined branch.
- `do_parse_config` (used by `parse_config`, `Vec`, maps, and placeholder
  recursion) keeps its inlined lookup, so those hot paths are unchanged. It and
  `begin_field` expand the same internal macro, so the two cannot drift.
- A malformed placeholder used to return from the lookup before the field key
  was popped, leaving the context inside a field scope. The next sibling was
  then looked up as `parent.sibling` and reported as a second, bogus error. The
  shared lookup now pops the key on that error; `tests/strict_mode.rs` covers it.

Why the tuple tail stays: it is not the cost. Replacing
`if let (Some(f1), .., Some(fN)) = (f1, .., fN)` with a struct literal that
unwraps each field with `?` makes every early return drop the already-built
fields, which is O(N²) cleanup glue: a 36-field struct grew from 17.7 KB to
28.0 KB of release text. A precheck plus `unwrap` is neutral in release but
doubles that struct's debug text (54.3 KB) because the unwrap paths are not
folded at `opt-level = 0`. The all-`Some` arm is the cheapest shape.

### Measurements

Probe: an isolated binary (not committed) depending on the local crate with
`--features full`, defining a 36-field struct with 34 distinct field types
(scalars, strings, options, `Vec`, maps, durations, IP/socket types, enums,
nested and newtype structs, defaults, a validation rule), a 13-field struct, a
2-field struct, an empty struct, and a prefixed struct. Release profile,
`codegen-units = 1`, no LTO. "Text" is the sum of sized `__TEXT` symbols from
`nm`, which is stable across runs; `__TEXT` page totals are coarser.

| Release text | 1.2.2 | 1.3.0 | change |
| --- | ---: | ---: | ---: |
| total (probe) | 510,940 | 475,420 | −7.0% |
| `parse_config::<T>` instantiations | 34 / 68,132 | 4 / 4,844 | −93% |
| shared `begin_field` | — | 2,248 | new |
| `parse_field::<T>` trampolines | — | 30 / 30,368 | new |
| 36-field struct `from_config` | 17,656 | 11,956 | −32% |

| Debug text | 1.2.2 | 1.3.0 | change |
| --- | ---: | ---: | ---: |
| total (probe) | 933,020 | 876,124 | −6.1% |
| `parse_config::<T>` instantiations | 87 / 102,444 | 28 / 27,980 | −73% |

Debug has more instantiations in both versions because generic functions are
monomorphized per codegen unit there; the shared lookup is emitted once.

Runtime: the field state that now crosses the shared lookup (the resolved
`ConfigValue`, the key mark, and the saved default) plus one extra call per
field. On the measurement machine the empty-struct load was unchanged (+0.5%,
it has no fields), and field-heavy loads measured roughly 2 ns per field, i.e.
2–5% of a 1 µs load. The absolute times were not stable enough for a precise
table: the same binaries moved by up to 15–20% between sessions under different
machine load, which is larger than the effect being measured. Allocation counts
are unchanged. Variants that inline the trampoline (one call per field)
measured no better and duplicate the field type's parse code per field site;
variants that inline the lookup per type lose the code-size win entirely.

The trade is deliberate:
generated code shrinks for every derive, and config loads stay in the same
microsecond range.
