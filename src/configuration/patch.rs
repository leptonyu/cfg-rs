//! Layered configuration patches.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

use super::storage::HashSource;
use super::strict::{ConfigReport, ErrorSink, ReadSet, Severity, Strict, WarningSink};
use super::value::ConfigValue;
use super::{ConfigContext, Configuration, FromConfig, Refresher, collect_unknown};
use crate::err::ConfigError;
use crate::key::CacheString;

/// A sparse view of one configuration layer.
///
/// A patch contains only the entries a layer explicitly wrote. It has no field
/// defaults, so a missing field stays missing when patches are merged. Build
/// one with [`Configuration::get_patch`] and merge higher layers into it with
/// [`ConfigPatch::merge`]. Call [`ConfigPatch::materialize`] once the final
/// layer has been merged; field defaults, validation, and unknown-key checks
/// run there.
///
/// # Example
///
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig)]
/// struct Service {
///     #[config(default = "localhost")]
///     host: String,
///     #[config(default = 8080)]
///     port: u16,
/// }
///
/// let low = Configuration::builder().set("host", "127.0.0.1").build().unwrap();
/// let high = Configuration::builder().set("port", "9000").build().unwrap();
///
/// let base: ConfigPatch<Service> = low.get_patch("").unwrap();
/// let over: ConfigPatch<Service> = high.get_patch("").unwrap();
/// let service = base.merge(over).materialize().unwrap();
/// assert_eq!(service.host, "127.0.0.1");
/// assert_eq!(service.port, 9000);
/// ```
pub struct ConfigPatch<T> {
    entries: BTreeMap<String, ConfigValue<'static>>,
    separator_equivalence: bool,
    _target: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for ConfigPatch<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigPatch")
            .field("entries", &self.entries)
            .field("separator_equivalence", &self.separator_equivalence)
            .finish()
    }
}

impl<T> ConfigPatch<T> {
    /// An empty patch.
    ///
    /// Merging an empty patch leaves the current layer unchanged. Materializing
    /// an empty patch uses field defaults and reports fields without defaults
    /// as missing.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct Service {
    ///     #[config(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// let patch: ConfigPatch<Service> = ConfigPatch::empty();
    /// assert!(patch.is_empty());
    /// assert_eq!(patch.materialize().unwrap().port, 8080);
    /// ```
    #[must_use]
    pub fn empty() -> Self {
        Self {
            entries: BTreeMap::new(),
            separator_equivalence: true,
            _target: PhantomData,
        }
    }

    /// `true` when the patch carries no entries.
    ///
    /// An explicitly written empty section or list is still an entry, so it is
    /// not empty in this sense.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let patch: ConfigPatch<()> = ConfigPatch::empty();
    /// assert!(patch.is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<T: FromConfig> ConfigPatch<T> {
    /// Merge a higher layer into this patch.
    ///
    /// A field the overlay writes replaces the current field. A field marked
    /// `#[config(merge = "deep")]` merges recursively instead. A field the
    /// overlay does not write keeps the current value.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct Service {
    ///     #[config(default = "localhost")]
    ///     host: String,
    ///     #[config(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// let low = Configuration::builder().set("host", "127.0.0.1").build().unwrap();
    /// let high = Configuration::builder().set("port", "9000").build().unwrap();
    ///
    /// let base: ConfigPatch<Service> = low.get_patch("").unwrap();
    /// let over: ConfigPatch<Service> = high.get_patch("").unwrap();
    /// let merged = base.merge(over);
    /// let service = merged.materialize().unwrap();
    /// assert_eq!(service.host, "127.0.0.1");
    /// assert_eq!(service.port, 9000);
    /// ```
    #[must_use]
    pub fn merge(self, overlay: Self) -> Self {
        let Self {
            mut entries,
            separator_equivalence,
            _target,
        } = self;
        if overlay.entries.contains_key("") {
            return overlay;
        }
        merge_entries::<T>(&mut entries, overlay.entries, "");
        Self {
            entries,
            separator_equivalence,
            _target,
        }
    }

    /// Materialize the merged patch into a complete value.
    ///
    /// Field defaults are applied here and only here. Strict presence and shape
    /// checks run against the merged patch, and unknown keys are denied.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct Service {
    ///     #[config(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// let patch: ConfigPatch<Service> = Configuration::builder()
    ///     .set("port", "9000")
    ///     .build()
    ///     .unwrap()
    ///     .get_patch("")
    ///     .unwrap();
    /// assert_eq!(patch.materialize().unwrap().port, 9000);
    /// ```
    pub fn materialize(self) -> Result<T, ConfigError> {
        let report = self.materialize_report();
        match report.value {
            Some(value) => Ok(value),
            None => Err(report.into_first_error("patch")),
        }
    }

    /// Materialize the merged patch and return the complete report.
    ///
    /// This is the reporting form of [`ConfigPatch::materialize`]. The report
    /// includes the merged patch's errors, warnings, and unknown keys.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct Service {
    ///     #[config(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// let patch: ConfigPatch<Service> = Configuration::builder()
    ///     .set("port", "9000")
    ///     .set("typo", "1")
    ///     .build()
    ///     .unwrap()
    ///     .get_patch("")
    ///     .unwrap();
    /// let report = patch.materialize_report();
    /// assert!(!report.is_ok());
    /// assert_eq!(report.unknown[0].path, "typo");
    /// ```
    #[must_use]
    pub fn materialize_report(self) -> ConfigReport<T> {
        let Self {
            entries,
            separator_equivalence,
            _target,
        } = self;
        let mut source = HashSource::new("patch");
        {
            let mut builder = source.prefixed();
            for (path, value) in entries {
                builder.set_str(&path, value);
            }
        }
        report_from_source::<T>(&source, separator_equivalence)
    }
}

fn report_from_source<T: FromConfig>(source: &HashSource, separators: bool) -> ConfigReport<T> {
    let policy = Strict::default();
    let sink = ErrorSink::default();
    let warnings = WarningSink::default();
    let reads = ReadSet::default();
    let refs = Refresher::new();
    let outcome = CacheString::with_key(|cache| {
        let mut context = ConfigContext::new(cache.new_key(), source, &refs)
            .with_policy(Some(&policy))
            .with_sink(Some(&sink))
            .with_warnings(Some(&warnings))
            .with_reads(Some(&reads))
            .with_separator_equivalence(separators);
        context.parse_config::<T>("", None)
    });
    let mut errors = sink.into_inner();
    let warnings = warnings.into_inner();
    let mut value = match outcome {
        Ok(value) => Some(value),
        Err(error) => {
            if !ConfigContext::is_reported(&error) {
                errors.push(error);
            }
            None
        }
    };
    let unknown = collect_unknown(source, "", &reads.borrow(), &policy, separators);
    if unknown.iter().any(|key| key.severity == Severity::Deny) {
        value = None;
    }
    ConfigReport {
        value,
        errors,
        warnings,
        unknown,
    }
}

impl Configuration {
    /// Parse the named subtree into a [`ConfigPatch`] for `T`.
    ///
    /// The patch contains only keys the configuration explicitly wrote. Field
    /// defaults, validation, and unknown-key checks are deferred until
    /// [`ConfigPatch::materialize`]. The path must exist; an explicitly written
    /// empty section or list produces a patch that still records the empty
    /// value.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct Service {
    ///     #[config(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("services.api.port", "9000")
    ///     .build()
    ///     .unwrap();
    /// let patch: ConfigPatch<Service> = config.get_patch("services.api").unwrap();
    /// assert_eq!(patch.materialize().unwrap().port, 9000);
    /// ```
    pub fn get_patch<T: FromConfig>(&self, key: &str) -> Result<ConfigPatch<T>, ConfigError> {
        let entries = self.source.patch_entries(key, self.separator_equivalence)?;
        Ok(ConfigPatch {
            entries,
            separator_equivalence: self.separator_equivalence,
            _target: PhantomData,
        })
    }
}

fn canonical_path(path: &str) -> String {
    path.replace('-', "_")
}

fn merge_entries<T: FromConfig>(
    target: &mut BTreeMap<String, ConfigValue<'static>>,
    mut overlay: BTreeMap<String, ConfigValue<'static>>,
    prefix: &str,
) {
    if !prefix.is_empty() {
        if let Some(value) = overlay.remove(prefix) {
            target.insert(prefix.to_string(), value);
        }
    }
    for group in direct_children(&overlay, prefix) {
        let child = if prefix.is_empty() {
            group.clone()
        } else if group.starts_with('[') {
            format!("{prefix}{group}")
        } else {
            format!("{prefix}.{group}")
        };
        let keys: Vec<String> = overlay
            .keys()
            .filter(|path| belongs_to(path, &child))
            .cloned()
            .collect();
        let mut group_entries = BTreeMap::new();
        for key in keys {
            if let Some(value) = overlay.remove(&key) {
                group_entries.insert(key, value);
            }
        }
        if group_entries.is_empty() {
            continue;
        }
        if T::patch_deep(&canonical_path(&child)) {
            merge_entries::<T>(target, group_entries, &child);
        } else {
            target.retain(|path, _| !belongs_to(path, &child));
            for (key, value) in group_entries {
                target.insert(key, value);
            }
        }
    }
}

fn direct_children(
    overlay: &BTreeMap<String, ConfigValue<'static>>,
    prefix: &str,
) -> BTreeSet<String> {
    let mut groups = BTreeSet::new();
    for path in overlay.keys() {
        let relative = if prefix.is_empty() {
            Some(path.as_str())
        } else {
            path.strip_prefix(prefix).and_then(|rest| {
                if let Some(rest) = rest.strip_prefix('.') {
                    Some(rest)
                } else if rest.starts_with('[') {
                    Some(rest)
                } else {
                    None
                }
            })
        };
        let Some(relative) = relative else {
            continue;
        };
        if let Some(group) = first_group(relative) {
            groups.insert(group.to_string());
        }
    }
    groups
}

fn first_group(relative: &str) -> Option<&str> {
    if relative.is_empty() {
        return None;
    }
    if relative.starts_with('[') {
        let end = relative.find(']').map_or(relative.len(), |index| index + 1);
        return Some(&relative[..end]);
    }
    let end = relative.find(['.', '[']).unwrap_or(relative.len());
    Some(&relative[..end])
}

fn belongs_to(path: &str, group: &str) -> bool {
    path == group
        || path
            .strip_prefix(group)
            .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
}
