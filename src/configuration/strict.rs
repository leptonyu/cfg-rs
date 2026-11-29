//! Strict loading policy and report types.
//!
//! The policy is a load-time property of [`Configuration`](crate::Configuration)
//! rather than of a type. The report entry points on `Configuration` build the
//! policy (or [`Strict::default`]) and collect parse, shape, validation, and
//! unknown-key findings in one pass.
//!
//! Without a policy, parsing stays permissive: unknown keys are ignored and a
//! value of the wrong shape can silently collapse into a default. With a policy,
//! [`Configuration::get`](crate::Configuration::get) applies presence and shape
//! checks, and the report entry points additionally reject unknown keys and
//! return every finding instead of only the first one.
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{cell::RefCell, error::Error, fmt};

use crate::{ConfigError, macros::cfg_log, sys::HashSet};

/// Shared error sink used by the report entry points.
pub(crate) type ErrorSink = RefCell<Vec<ConfigError>>;
/// Keys read during one report parse.
pub(crate) type ReadSet = RefCell<HashSet<Box<str>>>;
/// Non-fatal findings collected by the report entry points.
pub(crate) type WarningSink = RefCell<Vec<ConfigIssue>>;

/// What to do with a finding (unknown key, retired key, ...).
///
/// Unknown keys are classified by [`SourceKind::default_severity`] or an
/// explicit [`Strict::source`] override; a retired key uses its `level`
/// attribute. Both map to these outcomes:
///
/// * [`Severity::Allow`] drops the finding; an allowed unknown key is not listed
///   in [`ConfigReport::unknown`] at all.
/// * [`Severity::Warn`] returns the finding in the report without failing the
///   load.
/// * [`Severity::Deny`] returns the finding and makes the report fail.
///
/// The default policy for unknown keys is [`Severity::Deny`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Drop the finding.
    Allow,
    /// Report the finding without failing the load.
    Warn,
    /// Report the finding and fail the load.
    Deny,
}

/// Classification of a [`ConfigSource::name`](crate::source::ConfigSource::name)
/// for policy purposes.
///
/// Source names map to kinds through [`SourceKind::of`] and each kind has a
/// default severity used when [`Strict::source_policy`] has no entry:
///
/// | Variant | Source names | Default severity |
/// | --- | --- | --- |
/// | [`SourceKind::File`] | `file:...` | [`Severity::Deny`] |
/// | [`SourceKind::Args`] | `args` | [`Severity::Deny`] |
/// | [`SourceKind::Env`] | `prefix_env:...` | [`Severity::Warn`] |
/// | [`SourceKind::Cargo`] | `cargo_env` | [`Severity::Allow`] |
/// | [`SourceKind::Program`] | `configuration`, `fixed:...` | [`Severity::Allow`] |
/// | [`SourceKind::Inline`] | `inline:...` | [`Severity::Deny`] |
/// | [`SourceKind::Random`] | `random_generator` | [`Severity::Allow`] |
/// | [`SourceKind::Other`] | anything else, e.g. `builder` | [`Severity::Warn`] |
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceKind {
    /// A `file:` source.
    File,
    /// The command-line argument source (`args`).
    Args,
    /// A `prefix_env:` source.
    Env,
    /// The cargo build-time environment source (`cargo_env`).
    Cargo,
    /// A programmatic source (`fixed:...`, `configuration`).
    Program,
    /// An `inline:` source.
    Inline,
    /// The random value generator (`random_generator`).
    Random,
    /// Any other source, including the fluent builder's `builder` source.
    Other,
}

impl SourceKind {
    /// Classify a source name.
    ///
    /// This is the single mapping used by the default strict policy. Unknown
    /// names fall back to [`SourceKind::Other`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// assert_eq!(SourceKind::of("args"), SourceKind::Args);
    /// assert_eq!(SourceKind::of("file:app.toml"), SourceKind::File);
    /// assert_eq!(SourceKind::of("prefix_env:APP"), SourceKind::Env);
    /// assert_eq!(SourceKind::of("my_source"), SourceKind::Other);
    /// ```
    #[must_use]
    pub fn of(name: &str) -> Self {
        if name == "args" {
            Self::Args
        } else if name.starts_with("file:") {
            Self::File
        } else if name.starts_with("inline:") {
            Self::Inline
        } else if name.starts_with("prefix_env:") {
            Self::Env
        } else if name == "cargo_env" {
            Self::Cargo
        } else if name == "configuration" || name.starts_with("fixed:") {
            Self::Program
        } else if name == "random_generator" {
            Self::Random
        } else {
            Self::Other
        }
    }

    /// The default severity for this source kind.
    ///
    /// Unknown keys from files, command-line arguments, and inline sources are
    /// denied; environment variables and unrecognized source kinds are warnings;
    /// cargo, programmatic, and random values are allowed. Override one kind with
    /// [`Strict::source`].
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// assert_eq!(SourceKind::Env.default_severity(), Severity::Warn);
    /// assert_eq!(SourceKind::Cargo.default_severity(), Severity::Allow);
    /// ```
    #[must_use]
    pub fn default_severity(self) -> Severity {
        match self {
            Self::File | Self::Args | Self::Inline => Severity::Deny,
            Self::Env | Self::Other => Severity::Warn,
            Self::Cargo | Self::Program | Self::Random => Severity::Allow,
        }
    }
}

/// The source that first wrote a value.
///
/// Origins are recorded when a source is registered, so a report can attribute
/// an unknown key to the file, environment, or programmatic source that
/// introduced it. For a structural key (a section with no value of its own), the
/// recorded origin is that of its first descendant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// `ConfigSource::name()` of the first writer.
    pub source: String,
}

/// Strict loading policy.
///
/// The policy is attached to a [`Configuration`](crate::Configuration) with
/// [`Configuration::strict`](crate::Configuration::strict) (or one of the
/// builders) and is applied by subsequent loads. The report entry points always
/// use at least [`Strict::default`], even when no policy was attached.
///
/// # Unknown-key precedence
///
/// When a report classifies an unknown key:
///
/// 1. [`Strict::allow_keys`] (exact path) and [`Strict::allow_prefixes`] (path
///    segment prefix) make it [`Severity::Allow`], and it is not listed at all.
///    Both match in canonical key form unless separator equivalence is
///    disabled, so by default `max-connections` also allows `max_connections`.
/// 2. [`Strict::source_policy`] overrides the severity for the key's first-writer
///    [`SourceKind`]; without an entry, [`SourceKind::default_severity`] applies.
/// 3. [`Strict::unknown_keys`] applies only to keys with no known origin.
///
/// # Example
///
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig)]
/// struct App {
///     port: u16,
/// }
///
/// let strict = Strict::default()
///     .allow_key(["help", "version"])
///     .allow_prefix(["internal"])
///     .source(SourceKind::Env, Severity::Deny);
///
/// let config = Configuration::builder()
///     .set("port", "8080")
///     .strict(strict)
///     .build()
///     .unwrap();
///
/// let report = config.get_report::<App>("");
/// assert!(report.is_ok(), "{report:?}");
/// ```
#[derive(Clone, Debug)]
pub struct Strict {
    /// Severity for keys that were never read. Defaults to [`Severity::Deny`].
    ///
    /// This is the fallback for keys without a known origin; keys written by a
    /// source use [`Strict::source_policy`] or
    /// [`SourceKind::default_severity`] instead.
    pub unknown_keys: Severity,
    /// Presence-aware `Option<T>`. Defaults to `true`.
    ///
    /// When enabled, an absent optional section yields `None` and a present but
    /// invalid section yields an error instead of collapsing to `None`.
    pub presence: bool,
    /// Struct/sequence/mapping/scalar shape checks. Defaults to `true`.
    ///
    /// When enabled, a scalar at a section key, a sequence at a mapping key, or a
    /// container at a scalar key is an error rather than a silently ignored value.
    pub shapes: bool,
    /// Path prefixes that are always allowed. A prefix covers its whole subtree.
    pub allow_prefixes: Vec<String>,
    /// Individual keys that are always allowed.
    pub allow_keys: Vec<String>,
    /// Per-source-kind override of [`Strict::unknown_keys`].
    pub source_policy: BTreeMap<SourceKind, Severity>,
}

impl Strict {
    /// Allow a set of path prefixes. A prefix covers its whole subtree.
    ///
    /// Matching is on whole path segments: `app` matches `app`, `app.name`, and
    /// `app[0]`, but not `application`. Allowed prefixes are never descended into
    /// during unknown-key reporting.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let strict = Strict::default().allow_prefix(["app", "cargo"]);
    /// assert_eq!(strict.allow_prefixes, ["app", "cargo"]);
    /// ```
    #[must_use]
    pub fn allow_prefix<I, S>(mut self, prefixes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allow_prefixes
            .extend(prefixes.into_iter().map(Into::into));
        self
    }

    /// Allow individual keys.
    ///
    /// Unlike [`Strict::allow_prefix`], the match is on the exact path; allowing
    /// a key also skips its subtree during unknown-key reporting.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let strict = Strict::default().allow_key(["help", "version"]);
    /// assert_eq!(strict.allow_keys, ["help", "version"]);
    /// ```
    #[must_use]
    pub fn allow_key<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allow_keys.extend(keys.into_iter().map(Into::into));
        self
    }

    /// Override the severity for one source kind.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let strict = Strict::default().source(SourceKind::Env, Severity::Deny);
    /// assert_eq!(
    ///     strict.source_policy.get(&SourceKind::Env),
    ///     Some(&Severity::Deny)
    /// );
    /// ```
    #[must_use]
    pub fn source(mut self, kind: SourceKind, severity: Severity) -> Self {
        self.source_policy.insert(kind, severity);
        self
    }
}

impl Default for Strict {
    fn default() -> Self {
        Self {
            unknown_keys: Severity::Deny,
            presence: true,
            shapes: true,
            allow_prefixes: Vec::new(),
            allow_keys: Vec::new(),
            source_policy: BTreeMap::new(),
        }
    }
}

/// An unknown key found by a report entry point.
///
/// `severity` is the effective severity after [`Strict::allow_keys`],
/// [`Strict::allow_prefixes`], and [`Strict::source_policy`] have been applied.
/// Entries with [`Severity::Allow`] are not included, and the remaining entries
/// are sorted by path.
#[derive(Clone, Debug)]
pub struct UnknownKey {
    /// Full key path.
    pub path: String,
    /// Source that first wrote the key, when known.
    ///
    /// For a structural key (a section with no value of its own) this is the
    /// origin of its first descendant.
    pub origin: Option<Origin>,
    /// Effective severity.
    pub severity: Severity,
}

/// A non-fatal finding (retired key, renamed key, ...).
///
/// Warnings are returned by the report entry points and do not fail a load.
/// [`Configuration::get_predefined`](crate::Configuration::get_predefined) emits
/// them through `log` when the `log` feature is enabled.
#[derive(Clone, Debug)]
pub struct ConfigIssue {
    /// Full key path.
    pub path: String,
    /// Human readable message.
    pub message: String,
    /// Source that first wrote the key, when known.
    pub origin: Option<Origin>,
}

/// Result of a report entry point.
///
/// `value` is `Some` only when every declared field parsed, every validation
/// rule passed, and no denied unknown key was found. `errors` contains parse,
/// shape, and validation failures, in declaration order for fields, index order
/// for sequences, and sorted key order for maps. Unknown keys are reported
/// separately in `unknown` so a caller can render its own policy without
/// duplicates. Warnings never prevent `is_ok` from returning `true`.
///
/// # Example
///
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig)]
/// struct App {
///     port: u16,
/// }
///
/// let config = Configuration::builder()
///     .set("port", "8080")
///     .build()
///     .unwrap();
/// let report = config.get_report::<App>("");
/// assert!(report.is_ok());
/// assert_eq!(report.value.unwrap().port, 8080);
/// ```
pub struct ConfigReport<T> {
    /// The parsed configuration, when the report is clean.
    pub value: Option<T>,
    /// Parse, shape, and validation failures, in declaration order.
    pub errors: Vec<ConfigError>,
    /// Non-fatal findings, in declaration order.
    pub warnings: Vec<ConfigIssue>,
    /// Unknown keys with `Warn` or `Deny` severity, sorted by path.
    pub unknown: Vec<UnknownKey>,
}

impl<T> ConfigReport<T> {
    /// `true` when the configuration parsed and no denied finding remains.
    ///
    /// Warnings do not make a report fail, so a report can be `is_ok` with a
    /// non-empty [`ConfigReport::warnings`] list. [`Severity::Warn`] unknown keys
    /// are likewise listed in [`ConfigReport::unknown`] without failing it.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct App {
    ///     port: u16,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("port", "8080")
    ///     .build()
    ///     .unwrap();
    /// assert!(config.get_report::<App>("").is_ok());
    /// assert!(!config.get_report::<App>("missing").is_ok());
    /// ```
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.value.is_some()
            && self.errors.is_empty()
            && !self
                .unknown
                .iter()
                .any(|key| key.severity == Severity::Deny)
    }

    /// Consume the report and return its first error.
    ///
    /// Used by [`Configuration::get_predefined`](crate::Configuration::get_predefined)
    /// to keep its first-error contract. Unknown-key entries are synthesized
    /// into [`ConfigError::ConfigParseError`].
    #[must_use]
    pub(crate) fn into_first_error(mut self, scope: &str) -> ConfigError {
        if !self.errors.is_empty() {
            return self.errors.remove(0);
        }
        if let Some(key) = self
            .unknown
            .into_iter()
            .find(|key| key.severity == Severity::Deny)
        {
            return ConfigError::ConfigParseError(key.path, "unknown key".to_string());
        }
        ConfigError::ConfigParseError(scope.to_string(), "invalid configuration".to_string())
    }
}

impl<T> fmt::Debug for ConfigReport<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigReport")
            .field(
                "value",
                &if self.value.is_some() {
                    "Some(_)"
                } else {
                    "None"
                },
            )
            .field("errors", &self.errors)
            .field("warnings", &self.warnings)
            .field("unknown", &self.unknown)
            .finish()
    }
}

/// Collects findings from a struct-level `custom_issues` validator.
///
/// Paths passed to [`IssueSink::error`] and [`IssueSink::warn`] are relative to
/// the struct prefix. In report mode every issue is recorded and the validator
/// can report several; in the first-error mode the first error is kept.
///
/// # Example
///
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig)]
/// #[validate(custom_issues = check_cross_field)]
/// struct Cfg {
///     a: u8,
///     b: u8,
/// }
///
/// fn check_cross_field(cfg: &Cfg, sink: &mut IssueSink<'_>) {
///     if cfg.a > cfg.b {
///         sink.error("a", "must be <= b");
///     }
/// }
///
/// let config = Configuration::builder().set("a", 2).set("b", 1).build().unwrap();
/// let report = config.get_report::<Cfg>("");
/// assert!(!report.is_ok());
/// assert!(report.errors[0].to_string().contains("must be <= b"));
/// ```
#[allow(missing_debug_implementations)]
pub struct IssueSink<'a> {
    sink: Option<&'a ErrorSink>,
    warnings: Option<&'a WarningSink>,
    origin: Option<Origin>,
    prefix: String,
    failed: bool,
    first: Option<ConfigError>,
}

impl<'a> IssueSink<'a> {
    pub(crate) fn new(
        sink: Option<&'a ErrorSink>,
        warnings: Option<&'a WarningSink>,
        origin: Option<Origin>,
        prefix: String,
    ) -> Self {
        Self {
            sink,
            warnings,
            origin,
            prefix,
            failed: false,
            first: None,
        }
    }

    /// Report an error at `path` (relative to the struct prefix).
    ///
    /// In report mode every call is kept, so a validator can report several
    /// independent problems. In first-error mode only the first error is
    /// retained.
    pub fn error(&mut self, path: &str, message: impl Into<String>) {
        let error = ConfigError::ConfigParseError(self.absolute(path), message.into());
        if let Some(sink) = self.sink {
            sink.borrow_mut().push(error);
        } else if self.first.is_none() {
            self.first = Some(error);
        }
        self.failed = true;
    }

    /// Report a warning at `path` (relative to the struct prefix).
    ///
    /// Warnings appear in [`ConfigReport::warnings`](crate::ConfigReport) and do
    /// not fail the load; they are logged when no report is being built and the
    /// `log` feature is enabled.
    pub fn warn(&mut self, path: &str, message: impl Into<String>) {
        let path = self.absolute(path);
        let message = message.into();
        if let Some(warnings) = self.warnings {
            warnings.borrow_mut().push(ConfigIssue {
                path,
                message,
                origin: self.origin.clone(),
            });
        } else {
            cfg_log!(log::Level::Warn, "config issue at {}: {}", path, message);
        }
    }

    /// Finish collecting. Returns `Ok(())` when no error was reported, the first
    /// kept error in first-error mode, or the report sentinel when the details
    /// are already in the shared sink.
    ///
    /// A `custom_issues` validator normally ends with
    /// `#[validate(custom_issues = path)]`; the derive calls `finish` for the
    /// validator, so user code only needs [`IssueSink::error`] and
    /// [`IssueSink::warn`].
    pub fn finish(self) -> Result<(), ConfigError> {
        if !self.failed {
            return Ok(());
        }
        if self.sink.is_some() {
            Err(ConfigError::from_cause(Reported))
        } else {
            Err(self
                .first
                .expect("an error was reported before finish was called"))
        }
    }

    fn absolute(&self, path: &str) -> String {
        if path.is_empty() {
            self.prefix.clone()
        } else if self.prefix.is_empty() {
            path.to_owned()
        } else {
            format!("{}.{}", self.prefix, path)
        }
    }
}

#[derive(Debug)]
pub(crate) struct Reported;

impl fmt::Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("configuration errors were already reported")
    }
}

impl Error for Reported {}
