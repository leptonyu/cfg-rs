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

/// Minimal configuration used by the smoke test.
#[derive(Debug, FromConfig)]
pub struct AppCfg {
    /// Application name.
    pub name: String,
    /// Application port.
    pub port: u16,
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
