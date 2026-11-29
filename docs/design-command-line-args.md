# Design: command-line argument source and custom argument parsers

Status: **Implemented in `cfg-rs` 1.1.1**

Implementation notes: `src/configuration/source/args.rs` contains the source,
the parser trait and the default parser; `Configuration`, `ConfigurationBuilder`
and `PredefinedConfigurationBuilder` expose the argument entry points;
`examples/cli.rs` demonstrates the `clap` conversion without adding a library
dependency.

Related code: `src/configuration/mod.rs`, `src/configuration/source/mod.rs`,
`src/configuration/source/environment.rs`, `src/configuration/source/memory.rs`,
`src/key.rs`, `examples/`, `README.md`

Request summary:

- Provide a `parse_args`-style constructor that accepts `--KEY[=VALUE]`
  arguments, for example `--app.port=8080`, `--verbose`, `--hosts[0]=a`.
- Let callers replace the parsing rules with their own parser.
- Show how to convert the result of a `clap`-based CLI into configuration
  values. `clap` is an extension use case only: the library must not depend on
  it and must not ship an `ArgMatches` adapter.

## 1. Decisions

These decisions were confirmed before implementation:

| Topic | Decision |
| --- | --- |
| `clipcli` in the request | Means `clap`-based CLIs |
| Default key mapping | Only one rewrite: `-` becomes `_`. No lowercasing and no separator-to-dot rewriting |
| Duplicate option | An error, not first-wins or last-wins |
| `--KEY` without `=` | Boolean `true` |
| `clap` support | Example and documented `ConfigSource` pattern only; no dependency, no adapter |
| Release version | `1.1.1`: the change is additive and does not break any existing API |

The rest of this document describes the resulting API and behavior.

## 2. Goals and non-goals

### Goals

1. One obvious entry point for command-line configuration, matching the
   existing `Configuration::builder()` / `with_predefined_builder()` style.
2. Predictable parsing of long options only, with configuration keys written
   as the user typed them except for the single `-` to `_` rewrite.
3. A small, public extension point so applications can implement their own
   command-line syntax without touching `cfg-rs`.
4. No new mandatory dependency, and no behavior change for existing users.
5. Reuse the existing source layering, key normalization and value parsing;
   do not add a parallel configuration model.

### Non-goals

1. Replacing a CLI parser. `clap` handles help, version, subcommands,
   validation and typed arguments; `cfg-rs` only needs the resulting
   key/value pairs.
2. Supporting short options (`-p 8080`), combined short flags, or
   space-separated values in the default parser. A custom parser can add
   them (section 5).
3. Parsing `--option value` as a pair. The default grammar is deliberately
   limited to `--KEY` and `--KEY=VALUE`, which keeps positional arguments and
   flag values unambiguous.
4. Inferring value types (`"8080"` stays a string and is parsed by
   `FromConfig` later). This preserves placeholders and the existing typed
   parsing path.
5. Rewriting option names into dotted keys. `--app-port` becomes `app_port`,
   matching a Rust field name; users who want nested keys write `--app.port`
   and rely on the existing key grammar.
6. Automatic `--help` / `--version` handling. If `cfg-rs` owns the arguments,
   `--help` is just another key; applications that need help output should
   use a CLI parser.

## 3. Proposed public API

### 3.1 Direct constructors

```rust
use cfg_rs::*;

fn main() -> Result<(), ConfigError> {
    // Reads std::env::args_os().skip(1).
    let config = Configuration::parse_args()?;

    // Explicit argv, useful for tests and embedded invocations.
    let config = Configuration::parse_args_from(["--app.port=8080", "--verbose"])?;

    // Custom syntax, custom argv.
    let config = Configuration::parse_args_with(MyParser, ["--property=app.port=8080"])?;

    let port: u16 = config.get("app.port")?;
    println!("{port}");
    Ok(())
}
```

These are equivalent to `Configuration::builder().args()...build()` and only
register the argument source. They do not load files or environment variables;
callers can layer those explicitly:

```rust
let config = Configuration::builder()
    .args()                 // highest priority, because it is registered first
    .file("app.toml")
    .env("APP")
    .build()?;
```

### 3.2 Builder methods

```rust
impl ConfigurationBuilder {
    /// Read the process arguments and register them as a source.
    pub fn args(self) -> Self;

    /// Register an explicit argument list with the default parser.
    pub fn args_from<I, S>(self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>;

    /// Register an explicit argument list with a custom parser.
    pub fn args_with<P, I, S>(self, parser: P, args: I) -> Self
    where
        P: ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>;
}
```

`args()` is evaluated when called, so the captured `argv` is the one seen at
builder construction time. Source ordering keeps the crate's existing
"earlier source wins" rule.

### 3.3 Predefined builder

```rust
impl PredefinedConfigurationBuilder {
    pub fn args(self) -> Self;
    pub fn args_from<I, S>(self, args: I) -> Self;
    pub fn args_with<P, I, S>(self, parser: P, args: I) -> Self;
}
```

Arguments are registered in layer 1, immediately after the explicit
`set(...)`/`values(...)` memory source and before the random and environment
sources:

0. cargo environment (when requested)
1. explicit `set(...)` / `values(...)`
2. command-line arguments (opt-in)
3. random values
4. `CFG_*` environment variables
5. profile file
6. base file

Making this opt-in avoids a surprising behavior change: test harnesses and
applications pass many arguments that would otherwise end up as configuration
keys. `Configuration::with_predefined()` keeps its current behavior.

### 3.4 Argument source

```rust
pub struct ArgsSource { /* private */ }

impl ArgsSource {
    /// Capture the process arguments (`std::env::args_os().skip(1)`).
    pub fn from_process() -> Self;

    /// Capture an explicit argument list and use the default parser.
    pub fn from_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>;

    /// Capture an explicit argument list and use a custom parser.
    pub fn from_args_with<P, I, S>(args: I, parser: P) -> Self
    where
        P: ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>;
}

impl ConfigSource for ArgsSource { /* ... */ }
```

`ArgsSource` is useful when callers want to register it directly with
`.source(...)` or inspect `source_names()`.

## 4. Default parser (`CliArgsParser`)

The default parser is a zero-sized public type so it can be named when a
custom parser wants to delegate to it:

```rust
#[derive(Debug, Default, Clone, Copy)]
pub struct CliArgsParser;

impl ArgsParser for CliArgsParser {
    fn name(&self) -> &str {
        "args"
    }

    fn parse(
        &self,
        args: &[String],
        out: &mut ConfigSourceBuilder<'_>,
    ) -> Result<(), ConfigError> {
        /* section 4.1 */
    }
}
```

There is no key-style or duplicate-policy knob. The confirmed semantics are
the only semantics of the built-in parser; anything else is a custom parser.
This avoids two competing conventions in the same crate.

### 4.1 Grammar

For each raw argument:

| Input | Result |
| --- | --- |
| `--app.port=8080` | `app.port` = `"8080"` |
| `--app_port=8080` | `app_port` = `"8080"` |
| `--APP_PORT=8080` | `APP_PORT` = `"8080"` (case is not changed) |
| `--app-port=8080` | `app_port` = `"8080"` (equivalently matched) |
| `--verbose` | `verbose` = `true` (`ConfigValue::Bool(true)`) |
| `--verbose=false` | `verbose` = `"false"` (parsed as `bool` by `FromConfig`) |
| `--name=` | `name` = `""` (explicitly empty) |
| `--url=a=b` | `url` = `"a=b"` (split at the first `=`) |
| `--hosts.0=a` | `hosts[0]` = `"a"` (existing key grammar turns numeric segments into indices) |
| `--hosts[0]=a` | `hosts[0]` = `"a"` |
| `--` | Stops option parsing; the rest is ignored |
| `-p`, `8080`, `serve` | Ignored (short options and positionals are not config) |
| `--=value` | Error: the option name is empty |
| `---name=value` | Error: the option name starts with `-` |
| `--key=a --key=b` | Error: duplicate option `key` |
| `--app-port=a --app_port=b` | Error: both become `app_port` |
| non-UTF-8 argument | Error: configuration overrides must not be dropped silently |

Notes:

- The name after `--` is used as typed. There is no ASCII lowercasing, no `-`
  to `.` conversion and no `_` to `.` conversion. Dots express nesting, so
  `--app.port` is a different key from `--app-port` (`app.port` versus
  `app_port`).
- `-` and `_` are equivalent for matching (unless the configuration disables
  it with `separator_equivalence(false)`), not rewritten: a file key
  `max-connections`, a field declared
  `#[config(name = "max-connections")]`, and the lookup `max_connections` all
  address the same value. The parser stores the flag name as typed, so
  diagnostics show the spelling used on the command line.
- `--KEY` without `=` maps to `true`. `--KEY=` is an explicit empty string;
  these are different inputs and both are supported.
- Duplicate detection normalizes `-` to `_` and applies the configuration key
  grammar (`a.0` and `a[0]` denote the same key), so
  `--hosts.0=a --hosts[0]=b` and `--app-port=a --app_port=b` are duplicates.
- Keys are stored as typed; separator equivalence is applied when looking a key
  up, not when writing it. Users who need a different mapping use a custom
  parser (section 5).
- Arguments that do not start with `--` are ignored, including short options
  and positionals. This lets the parser coexist with application-specific
  argument handling.
- `--` terminates option parsing; the remaining tokens are ignored even if
  they look like options.

### 4.2 Duplicate options

Duplicates are an error. The parser parses all arguments into a temporary
list first, rejects a repeated normalized key, and only then writes to
`ConfigSourceBuilder`. This has three benefits:

1. A duplicate never silently overrides an earlier value.
2. A failed `load` does not leave partially written values in the builder.
3. The error is deterministic and identifies the key.

Error shape:

```text
Configuration parse error for key 'app.port': duplicate command-line option
```

Repeated flags (`--verbose --verbose`) are duplicates too. Arrays use explicit
indices (`--hosts[0]=a --hosts[1]=b`), which are distinct keys. A custom parser
that wants last-wins or repeated flags can implement its own collection and
write once.

## 5. Custom parsers

```rust
pub trait ArgsParser: Send + 'static {
    /// Name reported by `Configuration::source_names`.
    fn name(&self) -> &str {
        "args"
    }

    /// Convert raw arguments into configuration values.
    ///
    /// Duplicate keys follow `ConfigSourceBuilder::set` (first wins) unless
    /// the implementation deduplicates before writing. The built-in
    /// `CliArgsParser` rejects duplicates instead.
    fn parse(
        &self,
        args: &[String],
        out: &mut ConfigSourceBuilder<'_>,
    ) -> Result<(), ConfigError>;
}
```

`args` is a slice rather than an iterator so parsers can look ahead (for
example `-P KEY=VALUE` consumes the next token). `ArgsSource` converts
`OsString` values to UTF-8 once before calling the parser; non-UTF-8 arguments
produce a `ConfigParseError` instead of being skipped.

Example: a Spring-Boot-style `-P KEY=VALUE` parser.

```rust
use cfg_rs::source::{args::ArgsParser, ConfigSourceBuilder};
use cfg_rs::{ConfigError, Configuration};

struct PropertyParser;

impl ArgsParser for PropertyParser {
    fn name(&self) -> &str {
        "args:property"
    }

    fn parse(
        &self,
        args: &[String],
        out: &mut ConfigSourceBuilder<'_>,
    ) -> Result<(), ConfigError> {
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            let spec = if arg == "-P" || arg == "--property" {
                iter.next().ok_or_else(|| {
                    ConfigError::ConfigParseError(arg.clone(), "expected KEY=VALUE".into())
                })?
            } else if let Some(spec) = arg.strip_prefix("--property=") {
                spec
            } else {
                continue;
            };
            let (key, value) = spec.split_once('=').ok_or_else(|| {
                ConfigError::ConfigParseError(spec.to_string(), "expected KEY=VALUE".into())
            })?;
            out.set(key, value.to_owned());
        }
        Ok(())
    }
}

let config = Configuration::builder()
    .args_with(PropertyParser, ["-P", "app.port=8080"].map(String::from))
    .file("app.toml")
    .build()?;
```

No changes to `ConfigSourceBuilder` are required.

## 6. `clap` conversion (example only)

`clap` is a dev-dependency and is used by examples. The library must not
depend on it, must not add a `clap` feature, and must not provide an
`ArgMatches` walker. The conversion point is the existing public `ConfigSource`
trait, which the application implements for its own clap `Parser` struct.

### 6.1 Implement `ConfigSource` for the clap struct

```rust
use cfg_rs::source::{ConfigSource, ConfigSourceBuilder};
use cfg_rs::{ConfigError, Configuration};

#[derive(clap::Parser)]
struct Cli {
    #[arg(long)]
    port: Option<u16>,
    #[arg(long)]
    verbose: bool,
}

impl ConfigSource for Cli {
    fn name(&self) -> &str {
        "clap"
    }

    fn load(&self, out: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        if let Some(port) = self.port {
            out.set("app.port", port);
        }
        if self.verbose {
            out.set("app.verbose", true);
        }
        Ok(())
    }
}

let cli = <Cli as clap::Parser>::parse();
let config = Configuration::builder()
    .source(cli)
    .file("app.toml")
    .build()?;
```

Advantages: no new dependency, no clap version coupling, type-safe, handles
subcommands and custom value parsers naturally, and the mapping from CLI
fields to configuration keys is explicit and reviewable.

This lives in `examples/cli.rs`. `clap` is already available to examples
through `[dev-dependencies]`, so no manifest change is needed.

### 6.2 Alternative without a `ConfigSource` impl

Applications that do not want a trait impl can collect pairs and use the
existing builder method:

```rust
let mut pairs = Vec::new();
if let Some(port) = cli.port {
    pairs.push(("app.port", port.to_string()));
}
if cli.verbose {
    pairs.push(("app.verbose", "true".to_string()));
}
let config = Configuration::builder().values(pairs).build()?;
```

### 6.3 Rejected: built-in `ArgMatches` adapter

Walking `ArgMatches` generically is not viable:

- `ArgMatches` does not retain the `Arg` definition, so the conversion has to
  guess whether an id is a flag, a counter or a value, and typed value parsers
  lose their type.
- Multi-value arguments cannot be recovered generically from `ArgMatches` in
  clap 4 without type parameters; only the last raw value is available.
- It would couple `cfg-rs` releases to clap's release cadence and, under the
  repository dependency policy, pull clap into `full`.
- The typed clap struct already provides all the information needed, and the
  application owns that struct.

## 7. Internal implementation

### Module layout

- New file `src/configuration/source/args.rs`:
  - `ArgsSource`, its `ConfigSource` implementation and `Debug`.
  - `ArgsParser` trait.
  - `CliArgsParser`.
  - Unit tests for the grammar.
- `src/configuration/source/mod.rs`: add `pub mod args;`.
- `src/lib.rs` and/or `src/prelude.rs`: re-export `ArgsSource`, `ArgsParser`
  and `CliArgsParser`.
- `src/configuration/mod.rs`: constructors, builder methods and predefined
  builder support.

### Data flow

1. `ArgsSource` stores `Vec<OsString>` and a boxed parser
   (`Box<dyn ArgsParser>`), with a manual `Debug` implementation because a
   trait object is not `Debug`.
2. `ArgsSource::load` converts the stored arguments to `Vec<String>` and calls
   `parser.parse(&args, builder)`.
3. `CliArgsParser` validates the raw option name (non-empty, does not start
   with `-`), normalizes it through the existing key grammar with `-` folded to
   `_` for duplicate detection only, rejects duplicates, then writes the name
   as typed through `ConfigSourceBuilder::set`. Validation runs before
   normalization so that `---name` is rejected instead of becoming `_name`.
4. `CacheConfigSource` caches the loaded values as it does for every other
   source.
5. `allow_refresh()` keeps the default `false`, so `Configuration::refresh()`
   ignores argument values. Process arguments are a snapshot by definition.

### Precedence

- `ConfigurationBuilder` sources follow call order; `.args()` first gives
  arguments the highest priority.
- `PredefinedConfigurationBuilder` stores an optional boxed argument source
  and registers it after `memory` and before random/environment, so explicit
  `set(...)` calls still win over process arguments while arguments win over
  environment variables and files.

### Compatibility

- No new dependency. `clap` stays a dev-dependency for the example.
- No change to `Configuration::with_predefined()` behavior.
- New API is purely additive, so the release is `cfg-rs` `1.1.1` (not a minor
  bump): no existing item changes signature or behavior. The version bump
  belongs in the same commit as the implementation, per repository convention.
- `ConfigSource` already requires `Send`; the argument source is `Send`.
- The design uses no feature-gated code and is compatible with Rust 1.85.

## 8. Testing plan

Unit tests in `src/configuration/source/args.rs`:

- `--key=value`, `--key`, `--key=`, `--key=a=b`, `--` terminator.
- Ignored short options, positionals and empty strings.
- Key mapping: `--app.port` => `app.port`, `--app_port` => `app_port`,
  `--app-port` => `app_port`, `--APP_PORT` => `APP_PORT`.
- Numeric segments: `--hosts.0`, `--hosts[0]`.
- Duplicate errors, including `--hosts.0` plus `--hosts[0]`, `--app-port`
  plus `--app_port`, repeated flags, and `--key` plus `--key=`.
- `--=value` and `---name=value` errors.
- Non-UTF-8 argument error.
- Custom parser: lookahead, error propagation, custom source name.
- `ArgsSource::from_process` coverage is limited to name/refresh behavior;
  process args are tested through `from_args`.

Integration tests in `tests/public_api.rs`:

- `Configuration::parse_args_from` and `.get::<T>()`.
- `.args_with` custom parser in a crate-consumer position.
- Builder precedence: args before/after file values.
- `PredefinedConfigurationBuilder::args_from(...)` ordering against `set`.
- `source_names()` contains the argument source.
- The clap conversion example compiles (example build in CI/local_test).

## 9. Documentation plan

- `README.md`: add a "Command-line arguments" subsection with the
  `Configuration::parse_args()` example, the grammar table, and a note that
  `clap` integration is done by implementing `ConfigSource` for the clap
  struct or by passing key/value pairs to `.values(...)`.
- API docs on every new public item, including at least one runnable example
  (or `no_run` where process arguments are involved) as required by
  `CONTRIBUTING.md`.
- New `examples/cli.rs`: clap struct, `ConfigSource` implementation, layering
  over a TOML file.
- Add the example to `.github/workflows/rust.yaml` and `local_test.sh`.
- Link this design document from the README's "More" section.

## 10. Implementation order (completed)

1. Add `args.rs` with `CliArgsParser` and unit tests (no public wiring).
2. Add `ArgsSource` and `ArgsParser`, then wire `source/mod.rs` and crate
   exports.
3. Add `Configuration`/`ConfigurationBuilder` constructors and tests.
4. Add predefined builder support and precedence tests.
5. Add `examples/cli.rs`, README section and doc comments.
6. Bump the version and run `cargo fmt`, `cargo clippy --all-targets
   --all-features -- -D warnings`, `cargo test --workspace --all-features` and
   `local_test.sh`.
