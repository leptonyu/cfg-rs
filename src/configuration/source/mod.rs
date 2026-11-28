//! Configuration sources module, see the [examples](https://github.com/leptonyu/cfg-rs/tree/main/examples) for general usage information.
use crate::*;

#[allow(unused_imports)]
use self::file::FileLoader;
use std::path::PathBuf;

/// Config key module.
pub mod key {
    pub use crate::key::{CacheKey, PartialKey, PartialKeyCollector};
}
#[allow(deprecated)]
pub use super::ManualSource;
pub use memory::{ConfigSourceAdaptor, ConfigSourceBuilder};

/// Command-line argument sources.
pub mod args;
pub use args::{ArgsParser, ArgsSource, CliArgsParser};

pub(crate) mod cargo;
pub(crate) mod environment;
pub(crate) mod file;
pub(crate) mod memory;
#[doc(hidden)]
#[cfg(feature = "rand")]
#[cfg_attr(docsrs, doc(cfg(feature = "rand")))]
pub(crate) mod random;

#[allow(dead_code)]
#[derive(Debug, FromConfig)]
#[config(crate = "crate")]
pub(crate) struct EnabledOption {
    #[config(default = true)]
    pub(crate) enabled: bool,
}

macro_rules! file_block {
    ($($nm:ident.$name:literal.$file:literal: $($k:pat_param)|* => $x:path,)+) => {
$(
#[doc(hidden)]
#[cfg(feature = $name)]
#[cfg_attr(docsrs, doc(cfg(feature = $name)))]
pub mod $nm;
)+

#[derive(Debug, FromConfig)]
#[config(prefix = "app.sources", crate = "crate")]
pub(crate) struct SourceOption {
    #[cfg(feature = "rand")]
    pub(crate) random: EnabledOption,
    $(
    #[cfg(feature = $name)]
    $nm: EnabledOption,
    )+
}

#[inline]
#[allow(unreachable_code, unused_variables, unused_mut)]
pub(crate) fn register_by_ext(
    mut config: Configuration,
    path: PathBuf,
    required: bool,
) -> Result<Configuration, ConfigError> {
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .ok_or_else(|| ConfigError::ConfigFileNotSupported(path.clone()))?;
        match ext {
            $(
                #[cfg(feature = $name)]
                $($k)|* => {
                    config = config.add_source(<FileLoader<$x>>::new(
                        path.clone(),
                        required,
                        true,
                    ))?;
                }
            )+
            _ => return Err(ConfigError::ConfigFileNotSupported(path)),
        }
    Ok(config)
}

#[allow(unused_mut, unused_variables)]
pub(crate) fn register_files(
    mut config: Configuration,
    option: &SourceOption,
    path: PathBuf,
    has_ext: bool,
) -> Result<Configuration, ConfigError> {
    $(
    #[cfg(feature = $name)]
    if option.$nm.enabled {
        config =
            config.add_source(<FileLoader<$x>>::new(path.clone(), false, has_ext))?;
    }
    )+
    Ok(config)
}


#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    $(
    #[test]
    #[cfg(not(feature = $name))]
    fn $nm() {
        use super::super::HashSource;
        use crate::*;

        let _v: Result<HashSource, ConfigError> = inline_source!($file);
        match _v {
          Err(ConfigError::ConfigFileNotSupported(_)) =>{}
          _ => assert_eq!(true, false),
        }
    }
    )+
}
    };
}

file_block!(
    toml."toml"."../../../app.toml" : "toml" | "tml" => toml::Toml,
    yaml."yaml"."../../../app.yaml" : "yaml" | "yml" => yaml::Yaml,
    json."json"."../../../app.json" : "json" => json::Json,
    ini."ini"."../../../app.ini" : "ini" => ini::Ini,
);

/// Inline config file in repo, see [Supported File Formats](index.html#supported-file-format).
#[macro_export]
macro_rules! inline_source {
    ($path:literal) => {
        $crate::inline_source_internal!(
        $path:
        toml."toml": "toml" | "tml" => $crate::source::toml::Toml,
        yaml."yaml": "yaml" | "yml" => $crate::source::yaml::Yaml,
        json."json": "json" => $crate::source::json::Json,
        ini."ini": "ini" => $crate::source::ini::Ini,
        )
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! inline_source_internal {
    ($path:literal: $($nm:ident.$name:literal: $($k:pat_param)|* => $x:path,)+) => {
        match $path.rsplit_once(".") {
            Some((_, ext)) => {
                let _name = format!("inline:{}", $path);
                let _content = include_str!($path);
                match ext {
                    $(
                    #[cfg(feature = $name)]
                    $($k)|*  => $crate::inline_source_config::<$x>(_name, _content),
                    )+
                    _ => Err($crate::ConfigError::ConfigFileNotSupported($path.into()))
                }
            }
            _ => Err($crate::ConfigError::ConfigFileNotSupported($path.into()))
        }
    };
}

/// Parse config source from string.
pub trait ConfigSourceParser: Send {
    /// Config source adaptor.
    type Adaptor: ConfigSourceAdaptor;

    /// Parse config source.
    fn parse_source(_: &str) -> Result<Self::Adaptor, ConfigError>;

    /// File extenstions.
    fn file_extensions() -> Vec<&'static str>;
}

/// Config source.
///
/// Config source examples:
/// * Load from programming.
/// * Load from environment.
/// * Load from file.
/// * Load from network.
/// * ...
pub trait ConfigSource: Send {
    /// Config source name.
    fn name(&self) -> &str;

    /// Load config source.
    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError>;

    /// If this config source can be refreshed.
    fn allow_refresh(&self) -> bool {
        false
    }

    /// Check if config source is refreshable.
    ///
    /// Implementor should notice that everytime this method is called, the refreshable state **must** be reset to **false**.
    fn refreshable(&self) -> Result<bool, ConfigError> {
        Ok(false)
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use std::path::PathBuf;

    use super::*;
    use crate::configuration::HashSource;
    use crate::{ConfigError, Configuration, from_static_map, source::ConfigSource};

    struct Minimal;

    impl ConfigSource for Minimal {
        fn name(&self) -> &str {
            "minimal"
        }

        fn load(&self, _: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            Ok(())
        }
    }

    #[test]
    fn register_by_ext_rejects_missing_extension() {
        let path = PathBuf::from("target/no_extension_here");
        match register_by_ext(Configuration::new(), path.clone(), false) {
            Err(ConfigError::ConfigFileNotSupported(unsupported)) => {
                assert_eq!(unsupported, path);
            }
            Ok(_) => panic!("expected a missing extension error"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn register_by_ext_rejects_unknown_extension() {
        let path = PathBuf::from("target/unknown_extension.txt");
        match register_by_ext(Configuration::new(), path.clone(), false) {
            Err(ConfigError::ConfigFileNotSupported(unsupported)) => {
                assert_eq!(unsupported, path);
            }
            Ok(_) => panic!("expected an unsupported extension error"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
    }

    #[test]
    fn register_by_ext_is_case_sensitive() {
        let path = PathBuf::from("target/uppercase.TOML");
        match register_by_ext(Configuration::new(), path.clone(), false) {
            Err(ConfigError::ConfigFileNotSupported(unsupported)) => {
                assert_eq!(unsupported, path);
            }
            Ok(_) => panic!("expected an unsupported extension error"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
    }

    #[cfg(feature = "toml")]
    #[test]
    fn register_by_ext_selects_toml_loaders() {
        for path in ["target/register_by_ext.toml", "target/register_by_ext.tml"] {
            let config = register_by_ext(Configuration::new(), path.into(), false).unwrap();
            let names = config.source_names();
            assert_eq!(names.len(), 1);
            assert!(names[0].contains("[toml,tml]"), "unexpected: {}", names[0]);
        }
    }

    #[cfg(feature = "yaml")]
    #[test]
    fn register_by_ext_selects_yaml_loaders() {
        for path in ["target/register_by_ext.yaml", "target/register_by_ext.yml"] {
            let config = register_by_ext(Configuration::new(), path.into(), false).unwrap();
            let names = config.source_names();
            assert_eq!(names.len(), 1);
            assert!(names[0].contains("[yaml,yml]"), "unexpected: {}", names[0]);
        }
    }

    #[cfg(feature = "json")]
    #[test]
    fn register_by_ext_selects_json_loader() {
        let config = register_by_ext(
            Configuration::new(),
            "target/register_by_ext.json".into(),
            false,
        )
        .unwrap();
        let names = config.source_names();
        assert_eq!(names.len(), 1);
        assert!(names[0].contains("[json]"), "unexpected: {}", names[0]);
    }

    #[cfg(feature = "ini")]
    #[test]
    fn register_by_ext_selects_ini_loader() {
        let config = register_by_ext(
            Configuration::new(),
            "target/register_by_ext.ini".into(),
            false,
        )
        .unwrap();
        let names = config.source_names();
        assert_eq!(names.len(), 1);
        assert!(names[0].contains("[ini]"), "unexpected: {}", names[0]);
    }

    #[test]
    fn source_option_defaults_enable_every_compiled_format() {
        let config = Configuration::new();
        let _option: SourceOption = config.get_predefined().unwrap();

        #[cfg(feature = "rand")]
        assert!(_option.random.enabled);
        #[cfg(feature = "toml")]
        assert!(_option.toml.enabled);
        #[cfg(feature = "yaml")]
        assert!(_option.yaml.enabled);
        #[cfg(feature = "json")]
        assert!(_option.json.enabled);
        #[cfg(feature = "ini")]
        assert!(_option.ini.enabled);
    }

    #[test]
    fn register_files_adds_one_loader_per_enabled_format() {
        let config = Configuration::new();
        let option: SourceOption = config.get_predefined().unwrap();
        let config =
            register_files(config, &option, "target/register_files_all".into(), false).unwrap();

        let expected = cfg!(feature = "toml") as usize
            + cfg!(feature = "yaml") as usize
            + cfg!(feature = "json") as usize
            + cfg!(feature = "ini") as usize;
        assert_eq!(config.source_names().len(), expected);
    }

    #[cfg(feature = "toml")]
    #[test]
    fn register_files_skips_disabled_formats() {
        let config = Configuration::builder()
            .set("app.sources.toml.enabled", false)
            .build()
            .unwrap();
        let option: SourceOption = config.get_predefined().unwrap();
        assert!(!option.toml.enabled);

        let config = register_files(
            Configuration::new(),
            &option,
            "target/register_files_none".into(),
            false,
        )
        .unwrap();
        assert!(
            config
                .source_names()
                .iter()
                .all(|name| !name.contains("[toml,tml]"))
        );
    }

    #[test]
    fn enabled_option_defaults_to_true_and_accepts_false() {
        let on: EnabledOption = from_map(Vec::<(&str, &str)>::new(), "").unwrap();
        assert!(on.enabled);

        let off: EnabledOption = from_static_map!(EnabledOption, { "enabled" => "false" });
        assert!(!off.enabled);
    }

    #[test]
    fn config_source_defaults_are_not_refreshable() {
        let source = Minimal;
        assert_eq!(source.name(), "minimal");
        assert!(!source.allow_refresh());
        assert!(!source.refreshable().unwrap());

        let mut hash_source = HashSource::new("target");
        source.load(&mut hash_source.prefixed()).unwrap();
    }
}
