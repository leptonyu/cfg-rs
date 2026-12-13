//! Compile-time smoke test for the `no_std` build of `cfg-rs`.
//!
//! The crate is `#![no_std]` and keeps `cfg-rs`'s default features enabled, so
//! it proves that `features = ["no_std"]` alone selects the alloc-only build
//! (including the macro and derive output, which must not rely on the caller's
//! prelude).

#![no_std]

extern crate alloc;

use alloc::string::String;

use cfg_rs::*;

/// Newtype whose `ConfigUnwrap` derive is exercised under `no_std`.
#[derive(Debug, FromConfig, ConfigUnwrap)]
pub struct Port(u16);

/// Minimal configuration used by the smoke test.
#[derive(Debug, FromConfig)]
pub struct AppCfg {
    /// Application name.
    #[validate(not_empty, message = "name must not be empty")]
    pub name: String,
    /// Application port.
    #[config(as_type = "Port")]
    pub port: u16,
}

/// Mode parsed from a string by the exported `impl_enum!` macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Fast mode.
    Fast,
    /// Slow mode.
    Slow,
}

impl_enum!(Mode {
    "fast" => Mode::Fast
    "slow" => Mode::Slow
});

init_cargo_env!();

/// Collect the `CARGO_PKG_*` variables into a `Cargo` source.
pub fn cargo() -> Cargo {
    init_cargo_env()
}

/// Parse a configuration embedded at compile time.
///
/// The `inline_source!` macro expands in this crate, so this function also
/// covers the allocation-path hygiene of exported macros under `no_std`.
pub fn load() -> Result<AppCfg, ConfigError> {
    let source = inline_source!("../../app.toml")?;
    let config = Configuration::builder().source(source).build()?;
    let app: AppCfg = config.get("app")?;
    Ok(app)
}

/// Build a configuration from code, without any source file.
pub fn from_values() -> Result<AppCfg, ConfigError> {
    Configuration::builder()
        .set("app.name", "demo")
        .set("app.port", 8080u16)
        .build()?
        .get("app")
}

/// Build a configuration from an inline map.
///
/// `from_static_map!` converts its pairs with `ToString`, so this function also
/// covers the allocation-path hygiene of the macro when the caller is
/// `#![no_std]`.
pub fn from_static_values() -> AppCfg {
    from_static_map!(AppCfg, { "name" => "demo", "port" => 8080u16 })
}

/// Limits embedded at the parent level.
#[derive(Debug, FromConfig)]
pub struct Limits {
    /// Maximum number of open connections.
    pub max_connections: u16,
}

/// Parent that flattens [`Limits`] into its own level.
#[derive(Debug, FromConfig)]
pub struct EmbeddedAppCfg {
    /// Flattened limits.
    #[config(embed)]
    pub limits: Limits,
    /// Application name, read next to the embedded keys.
    pub name: String,
}

/// Parse a flattened configuration under `no_std`.
///
/// This covers the `FIELD_KEYS`/`flattened_keys` metadata and the duplicate-key
/// check emitted for `#[config(embed)]`.
pub fn from_embedded_values() -> Result<EmbeddedAppCfg, ConfigError> {
    Configuration::builder()
        .set("name", "demo")
        .set("max_connections", 8u16)
        .build()?
        .get("")
}
