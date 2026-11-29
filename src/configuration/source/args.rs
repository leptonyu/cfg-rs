//! Command-line argument sources.
//!
//! The source parses long options of the form `--KEY` and `--KEY=VALUE`.
//! Values are stored as strings and are converted to the target type by
//! [`FromConfig`](crate::FromConfig), exactly like values from other sources.
//!
//! # Example
//!
//! ```rust
//! use cfg_rs::Configuration;
//!
//! let config = Configuration::builder()
//!     .args_from(["--app.port=8080", "--verbose"])
//!     .build()
//!     .unwrap();
//!
//! assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
//! assert!(config.get::<bool>("verbose").unwrap());
//! ```

use std::{collections::HashSet, ffi::OsString, fmt};

use crate::{ConfigError, ConfigValue, key::CacheString};

use super::{ConfigSource, ConfigSourceBuilder};

/// Parser for raw command-line arguments.
///
/// Implement this trait to support a syntax that [`CliArgsParser`] does not
/// handle, such as short options or `-P KEY=VALUE` pairs. The source converts
/// every argument to UTF-8 before calling [`parse`](ArgsParser::parse), so a
/// parser always receives strings; an invalid UTF-8 argument is reported
/// before the parser runs.
///
/// # Example
///
/// ```rust
/// use cfg_rs::source::{ConfigSourceBuilder, args::ArgsParser};
/// use cfg_rs::ConfigError;
///
/// struct UpperParser;
///
/// impl ArgsParser for UpperParser {
///     fn parse(
///         &self,
///         args: &[String],
///         out: &mut ConfigSourceBuilder<'_>,
///     ) -> Result<(), ConfigError> {
///         for arg in args {
///             if let Some(key) = arg.strip_prefix("--upper=") {
///                 out.set(key, "1");
///             }
///         }
///         Ok(())
///     }
/// }
/// ```
pub trait ArgsParser: Send + 'static {
    /// Name reported by [`Configuration::source_names`](crate::Configuration::source_names).
    fn name(&self) -> &str {
        "args"
    }

    /// Convert raw arguments into configuration values.
    ///
    /// Implementations write through [`ConfigSourceBuilder::set`]. Duplicate
    /// keys follow that method's first-wins behavior unless the parser
    /// deduplicates before writing; [`CliArgsParser`] rejects duplicates
    /// instead.
    fn parse(&self, args: &[String], out: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError>;
}

/// Default parser for `--KEY` and `--KEY=VALUE` arguments.
///
/// Parsing rules:
///
/// * `--KEY=VALUE` stores `VALUE` under `KEY`.
/// * `--KEY` stores `true`.
/// * `--KEY=` stores an empty string.
/// * The option name keeps its spelling. `-` and `_` are always equivalent for
///   duplicate detection; lookups follow the configuration's
///   `separator_equivalence` setting. Case and dots are preserved.
/// * `--` stops option parsing, and the remaining arguments are ignored.
/// * Short options and positional arguments are ignored.
/// * A duplicate key, an empty option name, an option name starting with `-`
///   and a non-UTF-8 argument are errors. Duplicate detection uses the
///   normalized key, so `--hosts.0` and `--hosts[0]` conflict.
///
/// # Example
///
/// ```rust
/// use cfg_rs::Configuration;
///
/// let config = Configuration::builder()
///     .args_from(["--max-connections=8", "--verbose"])
///     .build()
///     .unwrap();
///
/// assert_eq!(config.get::<usize>("max_connections").unwrap(), 8);
/// assert!(config.get::<bool>("verbose").unwrap());
/// ```
#[derive(Debug, Default, Clone, Copy)]
pub struct CliArgsParser;

impl ArgsParser for CliArgsParser {
    fn name(&self) -> &str {
        "args"
    }

    fn parse(&self, args: &[String], out: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        let mut parsed = Vec::with_capacity(args.len());
        let mut seen = HashSet::new();
        let mut options_done = false;

        for arg in args {
            if options_done {
                continue;
            }
            if arg == "--" {
                options_done = true;
                continue;
            }
            let Some(body) = arg.strip_prefix("--") else {
                continue;
            };
            let (name, value) = match body.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (body, None),
            };
            if name.is_empty() {
                return Err(ConfigError::ConfigParseError(
                    arg.clone(),
                    "option name is empty".to_owned(),
                ));
            }
            if name.starts_with('-') {
                return Err(ConfigError::ConfigParseError(
                    arg.clone(),
                    "option name starts with '-'".to_owned(),
                ));
            }
            // The normalized form is only used to detect duplicates; the value
            // is stored under the option name as typed and the lookup resolves
            // either separator spelling.
            let key = normalize_key(&name.replace('-', "_"));
            if key.is_empty() {
                return Err(ConfigError::ConfigParseError(
                    arg.clone(),
                    "option name is empty".to_owned(),
                ));
            }
            if !seen.insert(key.clone()) {
                return Err(ConfigError::ConfigParseError(
                    key,
                    "duplicate command-line option".to_owned(),
                ));
            }
            let value = match value {
                Some(value) => ConfigValue::Str(value.to_owned()),
                None => ConfigValue::Bool(true),
            };
            parsed.push((name.to_owned(), value));
        }

        for (key, value) in parsed {
            out.set_str(key.as_str(), value);
        }
        Ok(())
    }
}

/// Normalize an option name with the same key grammar used by
/// [`ConfigSourceBuilder::set`], so duplicate detection sees the key that will
/// actually be stored (`hosts.0` and `hosts[0]` are the same key).
fn normalize_key(name: &str) -> String {
    let mut cache = CacheString::new();
    let mut key = cache.new_key();
    key.push(name);
    key.to_string()
}

/// Command-line argument source.
///
/// The source captures raw [`OsString`] arguments and defers parsing until
/// [`ConfigSource::load`] runs, so invalid UTF-8 is reported as a configuration
/// error instead of being dropped.
///
/// # Example
///
/// ```rust
/// use cfg_rs::source::args::ArgsSource;
/// use cfg_rs::Configuration;
///
/// let config = Configuration::builder()
///     .source(ArgsSource::from_args(["--app.port=8080"]))
///     .build()
///     .unwrap();
///
/// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
/// ```
pub struct ArgsSource {
    args: Vec<OsString>,
    parser: Box<dyn ArgsParser>,
}

impl ArgsSource {
    /// Capture the process arguments (`std::env::args_os().skip(1)`).
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::source::args::ArgsSource;
    ///
    /// let source = ArgsSource::from_process();
    /// ```
    pub fn from_process() -> Self {
        Self::from_args(std::env::args_os().skip(1))
    }

    /// Capture an explicit argument list with the default [`CliArgsParser`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::source::args::ArgsSource;
    ///
    /// let source = ArgsSource::from_args(["--app.port=8080"]);
    /// ```
    pub fn from_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self::from_args_with(args, CliArgsParser)
    }

    /// Capture an explicit argument list with a custom [`ArgsParser`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::source::{ConfigSourceBuilder, args::{ArgsParser, ArgsSource}};
    /// use cfg_rs::ConfigError;
    ///
    /// struct KeyValue;
    ///
    /// impl ArgsParser for KeyValue {
    ///     fn parse(
    ///         &self,
    ///         args: &[String],
    ///         out: &mut ConfigSourceBuilder<'_>,
    ///     ) -> Result<(), ConfigError> {
    ///         for arg in args {
    ///             if let Some((key, value)) = arg.strip_prefix("--kv=").and_then(|s| s.split_once('=')) {
    ///                 out.set(key, value.to_owned());
    ///             }
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let source = ArgsSource::from_args_with(["--kv=app.port=8080"], KeyValue);
    /// ```
    pub fn from_args_with<P, I, S>(args: I, parser: P) -> Self
    where
        P: ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            args: args.into_iter().map(Into::into).collect(),
            parser: Box::new(parser),
        }
    }
}

impl fmt::Debug for ArgsSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArgsSource")
            .field("args", &self.args)
            .field("parser", &self.parser.name())
            .finish()
    }
}

impl ConfigSource for ArgsSource {
    fn name(&self) -> &str {
        self.parser.name()
    }

    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        let mut args = Vec::with_capacity(self.args.len());
        for arg in &self.args {
            let value = arg.to_str().ok_or_else(|| {
                ConfigError::ConfigParseError(
                    arg.to_string_lossy().into_owned(),
                    "argument is not valid UTF-8".to_owned(),
                )
            })?;
            args.push(value.to_owned());
        }
        self.parser.parse(&args, builder)
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod tests {
    use crate::test::TestConfigExt;

    use super::*;

    fn config_from(args: &[&str]) -> Result<crate::Configuration, ConfigError> {
        crate::Configuration::builder()
            .args_from(args.iter().copied())
            .build()
    }

    fn error_from(args: &[&str]) -> ConfigError {
        match config_from(args) {
            Ok(_) => panic!("expected an error for {args:?}"),
            Err(error) => error,
        }
    }

    fn parse_error(error: ConfigError) -> (String, String) {
        match error {
            ConfigError::ConfigParseError(key, message) => (key, message),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parses_values_flags_and_empty_values() {
        let config =
            config_from(&["--app.port=8080", "--verbose", "--name=", "--url=a=b"]).unwrap();

        assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
        assert!(config.get::<bool>("verbose").unwrap());
        assert_eq!(config.get::<String>("name").unwrap(), "");
        assert!(config.get::<Option<String>>("name").unwrap().is_some());
        assert_eq!(config.get::<String>("url").unwrap(), "a=b");
    }

    #[test]
    fn keeps_flag_spelling_and_matches_either_separator() {
        let config = config_from(&[
            "--max-connections=8",
            "--app_port=9",
            "--APP_PORT=upper",
            "--app.port=10",
        ])
        .unwrap();

        assert_eq!(config.get::<usize>("max_connections").unwrap(), 8);
        // The rewrite is applied to lookups as well, so both spellings address
        // the same slot.
        assert_eq!(config.get::<usize>("max-connections").unwrap(), 8);
        assert_eq!(config.get::<u8>("app_port").unwrap(), 9);
        assert_eq!(config.get::<u8>("app-port").unwrap(), 9);
        // Only `-` is rewritten: case and dots are preserved, so `app.port` is
        // a different key from `app_port`.
        assert_eq!(config.get::<String>("APP_PORT").unwrap(), "upper");
        assert_eq!(config.get::<u8>("app.port").unwrap(), 10);
        assert!(config.get::<String>("app-port.port").is_err());
    }

    #[test]
    fn numeric_segments_become_indices() {
        let config = config_from(&["--hosts.0=a", "--hosts[1]=b"]).unwrap();
        assert_eq!(
            config.get::<Vec<String>>("hosts").unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn stops_at_double_dash_and_ignores_short_options_and_positionals() {
        let config = config_from(&["-p", "8080", "serve", "--app=ok", "--", "--late=1"]).unwrap();

        assert_eq!(config.get::<String>("app").unwrap(), "ok");
        assert!(config.get::<String>("p").is_err());
        assert!(config.get::<String>("late").is_err());
    }

    #[test]
    fn rejects_duplicate_keys() {
        for args in [
            &["--key=a", "--key=b"][..],
            &["--app-port=a", "--app_port=b"][..],
            &["--hosts.0=a", "--hosts[0]=b"][..],
            &["--verbose", "--verbose"][..],
            &["--key", "--key="][..],
        ] {
            let (key, message) = parse_error(error_from(args));
            assert!(
                message.contains("duplicate command-line option"),
                "unexpected message for {args:?}: {message}"
            );
            assert!(!key.is_empty(), "missing key for {args:?}");
        }
    }

    #[test]
    fn rejects_empty_and_invalid_option_names() {
        let (_, message) = parse_error(error_from(&["--=value"]));
        assert!(message.contains("empty"), "{message}");

        let (_, message) = parse_error(error_from(&["---name=value"]));
        assert!(message.contains("starts with"), "{message}");

        let (_, message) = parse_error(error_from(&["--."]));
        assert!(message.contains("empty"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_arguments() {
        use std::os::unix::ffi::OsStringExt;

        let arg = OsString::from_vec(b"--name=\xFF".to_vec());
        let error = match crate::Configuration::builder().args_from([arg]).build() {
            Ok(_) => panic!("expected a non-UTF-8 error"),
            Err(error) => error,
        };
        let (_, message) = parse_error(error);
        assert!(message.contains("UTF-8"), "{message}");
    }

    #[test]
    fn custom_parser_receives_arguments_and_reports_its_name() {
        struct KeyValue;

        impl ArgsParser for KeyValue {
            fn name(&self) -> &str {
                "key-value"
            }

            fn parse(
                &self,
                args: &[String],
                out: &mut ConfigSourceBuilder<'_>,
            ) -> Result<(), ConfigError> {
                for arg in args {
                    if let Some((key, value)) = arg
                        .strip_prefix("--kv=")
                        .and_then(|value| value.split_once('='))
                    {
                        out.set(key, value.to_owned());
                    }
                }
                Ok(())
            }
        }

        let config = ArgsSource::from_args_with(["--kv=app.port=9000"], KeyValue).new_config();

        assert_eq!(config.get::<u16>("app.port").unwrap(), 9000);
        assert_eq!(config.source_names(), vec!["key-value"]);
    }

    #[test]
    fn custom_parser_errors_propagate() {
        struct Failing;

        impl ArgsParser for Failing {
            fn parse(
                &self,
                _: &[String],
                _: &mut ConfigSourceBuilder<'_>,
            ) -> Result<(), ConfigError> {
                Err(ConfigError::ConfigParseError(
                    "custom".to_owned(),
                    "failed".to_owned(),
                ))
            }
        }

        let error = match crate::Configuration::builder()
            .args_with(Failing, ["--anything"])
            .build()
        {
            Ok(_) => panic!("expected the custom parser error"),
            Err(error) => error,
        };
        let (key, message) = parse_error(error);
        assert_eq!(key, "custom");
        assert_eq!(message, "failed");
    }

    #[test]
    fn source_is_not_refreshable_and_uses_the_parser_name() {
        let source = ArgsSource::from_process();
        assert_eq!(source.name(), "args");
        assert!(!source.allow_refresh());
        assert!(!source.refreshable().unwrap());
    }
}
