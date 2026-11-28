//! Compile-time inline config sources.
//!
//! `inline_source!` embeds a file with `include_str!` and parses it at runtime,
//! so it needs neither `std` nor a filesystem and stays available in a
//! `no_std` build.

use alloc::string::String;

use super::{ConfigSourceAdaptor, ConfigSourceParser};
use crate::{ConfigError, configuration::HashSource};

#[doc(hidden)]
pub fn inline_source_config<S: ConfigSourceParser>(
    name: String,
    content: &'static str,
) -> Result<HashSource, ConfigError> {
    let v = S::parse_source(content)?;
    let mut m = HashSource::new(name);
    v.convert_source(&mut m.prefixed())?;
    Ok(m)
}

/// Parses an embedded source, dispatching on the file extension.
///
/// This lives in the crate (not in the macro) so that `#[cfg(feature = ...)]`
/// is evaluated against `cfg-rs`'s features instead of the caller's. A macro
/// that gated on `feature = "toml"` at the call site silently dropped the arm
/// for any user crate without a feature of that name.
#[doc(hidden)]
pub fn inline_source_dispatch(
    path: &'static str,
    content: &'static str,
) -> Result<HashSource, ConfigError> {
    let name = crate::__private::format!("inline:{}", path);
    // Without a parser feature (e.g. bare `--features no_std`) every arm below
    // is compiled out, so keep both parameters used to stay warning-free.
    let _ = (&name, content);
    let Some((_, ext)) = path.rsplit_once('.') else {
        return Err(ConfigError::ConfigFileNotSupported(path.into()));
    };
    match ext {
        #[cfg(feature = "toml")]
        "toml" | "tml" => inline_source_config::<super::toml::Toml>(name, content),
        #[cfg(feature = "yaml")]
        "yaml" | "yml" => inline_source_config::<super::yaml::Yaml>(name, content),
        #[cfg(feature = "json")]
        "json" => inline_source_config::<super::json::Json>(name, content),
        #[cfg(feature = "ini")]
        "ini" => inline_source_config::<super::ini::Ini>(name, content),
        _ => Err(ConfigError::ConfigFileNotSupported(path.into())),
    }
}
