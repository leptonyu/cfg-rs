//! In-memory key store shared by configuration sources.
use alloc::{
    borrow::{Cow, ToOwned},
    boxed::Box,
    format,
    string::String,
    vec::Vec,
};
use core::borrow::Borrow;

use crate::{
    ConfigError, ConfigValue,
    err::ConfigLock,
    key::{ConfigKey, PartialKeyCollector},
    macros::cfg_log,
    sys::{HashMap, HashSet, Mutex},
};

use super::source::{
    ConfigSource,
    memory::{ConfigSourceBuilder, HashValue},
};
use super::strict::{Origin, Severity, SourceKind, Strict, UnknownKey};

/// In-memory configuration source used by [`Configuration`].
#[doc(hidden)]
#[allow(missing_debug_implementations, unreachable_pub)]
pub struct HashSource {
    pub(crate) value: HashMap<String, HashValue>,
    /// Interned source names referenced by `HashValue::origin`.
    pub(crate) origins: Vec<String>,
    name: Cow<'static, str>,
    /// Resolve `random.*` keys on demand instead of materializing them.
    random: bool,
}

impl ConfigSource for HashSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        if self.random {
            builder.enable_random();
        }
        for (k, v) in &self.value {
            if let Some(v) = &v.value {
                builder.set_str(k, v.clone_static());
            }
        }
        Ok(())
    }
}

impl HashSource {
    pub(crate) fn new<K: Into<Cow<'static, str>>>(name: K) -> Self {
        Self {
            value: HashMap::new(),
            origins: Vec::new(),
            name: name.into(),
            random: false,
        }
    }

    #[inline]
    pub(crate) fn prefixed(&mut self) -> ConfigSourceBuilder<'_> {
        self.prefixed_with(None)
    }

    #[inline]
    pub(crate) fn prefixed_with<'a>(&'a mut self, origin: Option<&str>) -> ConfigSourceBuilder<'a> {
        let origin = origin.map(|name| self.intern_origin(name));
        ConfigSourceBuilder::new(&mut self.value, origin, &mut self.random)
    }

    pub(crate) fn get_value(&self, key: &ConfigKey<'_>) -> Option<ConfigValue<'_>> {
        let key = key.as_str();
        if let Some(v) = self.value.get(key).and_then(|f| f.value.as_ref()) {
            return Some(match v {
                ConfigValue::StrRef(v) => ConfigValue::StrRef(v),
                ConfigValue::Str(v) => ConfigValue::StrRef(v),
                ConfigValue::Int(v) => ConfigValue::Int(*v),
                ConfigValue::Float(v) => ConfigValue::Float(*v),
                ConfigValue::Bool(v) => ConfigValue::Bool(*v),
                #[cfg(feature = "rand")]
                ConfigValue::Rand(v) => ConfigValue::Rand(*v),
            });
        }
        #[cfg(feature = "rand")]
        if self.random {
            return super::source::random::from_key(key).map(ConfigValue::Rand);
        }
        None
    }

    pub(crate) fn collect_keys<'a>(
        &'a self,
        prefix: &ConfigKey<'_>,
        sub: &mut PartialKeyCollector<'a>,
    ) {
        if let Some(v) = self.value.get(prefix.as_str()) {
            for k in v.sub_str.iter() {
                sub.str_key.insert(k.as_str());
            }
            if let Some(i) = v.sub_int {
                sub.insert_int(i);
            }
        }
        #[cfg(feature = "rand")]
        if self.random && prefix.as_str() == "random" {
            for child in super::source::random::CHILD_KEYS {
                sub.str_key.insert(child);
            }
        }
    }

    /// Named child paths of a key, without building a collector set.
    pub(crate) fn named_children<'a>(&'a self, key: &ConfigKey<'_>) -> Vec<&'a str> {
        let mut names: Vec<&'a str> = Vec::new();
        if let Some(value) = self.value.get(key.as_str()) {
            names.extend(value.sub_str.iter().map(String::as_str));
        }
        #[cfg(feature = "rand")]
        if self.random && key.as_str() == "random" {
            for child in super::source::random::CHILD_KEYS {
                if !names.contains(&child) {
                    names.push(child);
                }
            }
        }
        names
    }

    /// Number of indexed children for a key (`max index + 1`).
    pub(crate) fn child_count(&self, key: &ConfigKey<'_>) -> Option<usize> {
        self.value
            .get(key.as_str())
            .and_then(|value| value.sub_int)
            .map(|max| max + 1)
    }

    /// `true` when the key has a value or at least one child key.
    #[inline]
    pub(crate) fn has_entry(&self, key: &ConfigKey<'_>) -> bool {
        #[cfg(feature = "rand")]
        if self.random && super::source::random::is_random_path(key.as_str()) {
            return true;
        }
        self.value
            .get(key.as_str())
            .is_some_and(|v| v.value.is_some() || !v.sub_str.is_empty() || v.sub_int.is_some())
    }

    /// `true` when the key has registered child keys.
    #[inline]
    pub(crate) fn has_children(&self, key: &ConfigKey<'_>) -> bool {
        #[cfg(feature = "rand")]
        if self.random && key.as_str() == "random" {
            return true;
        }
        self.value
            .get(key.as_str())
            .is_some_and(|v| !v.sub_str.is_empty() || v.sub_int.is_some())
    }

    /// `true` when the key has indexed children.
    #[inline]
    pub(crate) fn has_indexed_children(&self, key: &ConfigKey<'_>) -> bool {
        self.value
            .get(key.as_str())
            .is_some_and(|v| v.sub_int.is_some())
    }

    /// `true` when the key has named children.
    #[inline]
    pub(crate) fn has_named_children(&self, key: &ConfigKey<'_>) -> bool {
        #[cfg(feature = "rand")]
        if self.random && key.as_str() == "random" {
            return true;
        }
        self.value
            .get(key.as_str())
            .is_some_and(|v| !v.sub_str.is_empty())
    }

    /// Child paths of a key, with named children sorted before indexed ones.
    pub(crate) fn child_paths(&self, key: &str) -> Vec<String> {
        let Some(value) = self.value.get(key) else {
            return Vec::new();
        };
        let mut names: Vec<&String> = value.sub_str.iter().collect();
        names.sort_unstable();
        let mut children: Vec<String> = names
            .into_iter()
            .map(|child| join_name(key, child))
            .collect();
        // `sub_int` is the largest index written, not the element count.
        if let Some(max) = value.sub_int {
            for index in 0..=max {
                children.push(join_index(key, index));
            }
        }
        children
    }

    /// `true` when the key has a value.
    #[inline]
    pub(crate) fn has_value(&self, key: &str) -> bool {
        self.value
            .get(key)
            .is_some_and(|value| value.value.is_some())
    }

    /// Mark a key and all of its descendants as read.
    pub(crate) fn mark_subtree(&self, key: &str, reads: &mut HashSet<Box<str>>) {
        reads.insert(key.into());
        for child in self.child_paths(key) {
            self.mark_subtree(&child, reads);
        }
    }

    /// Intern a source name and return its origin id.
    pub(crate) fn intern_origin(&mut self, name: &str) -> u32 {
        if let Some(index) = self.origins.iter().position(|origin| origin == name) {
            return index as u32;
        }
        self.origins.push(name.to_owned());
        (self.origins.len() - 1) as u32
    }

    /// The origin of a key, falling back to its first value descendant.
    #[allow(dead_code)]
    pub(crate) fn origin_of(&self, key: &str) -> Option<Origin> {
        let direct = self
            .value
            .get(key)
            .and_then(|v| v.origin)
            .and_then(|id| self.origins.get(id as usize));
        direct
            .or_else(|| self.first_descendant_origin(key))
            .map(|source| Origin {
                source: source.clone(),
            })
    }

    #[allow(dead_code)]
    fn first_descendant_origin(&self, key: &str) -> Option<&String> {
        let value = self.value.get(key)?;
        if let Some(id) = value.origin {
            return self.origins.get(id as usize);
        }
        let mut names: Vec<&String> = value.sub_str.iter().collect();
        names.sort_unstable();
        for child in names {
            let child_key = if key.is_empty() {
                child.clone()
            } else {
                format!("{key}.{child}")
            };
            if let Some(origin) = self.first_descendant_origin(&child_key) {
                return Some(origin);
            }
        }
        // `sub_int` is the largest index written, not the element count.
        if let Some(max) = value.sub_int {
            for index in 0..=max {
                let child_key = format!("{key}[{index}]");
                if let Some(origin) = self.first_descendant_origin(&child_key) {
                    return Some(origin);
                }
            }
        }
        None
    }

    pub(crate) fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, k: K, v: V) -> Self {
        let mut c = self.prefixed();
        c.set_str(k.borrow(), v);
        self
    }

    pub(crate) fn replace_values(&mut self, mut other: HashSource) {
        self.value = core::mem::take(&mut other.value);
        self.origins = core::mem::take(&mut other.origins);
        self.random = other.random;
    }

    /// Resolve `random.*` lookups on demand for this source.
    #[inline]
    pub(crate) fn enable_random(&mut self) {
        self.random = true;
    }

    /// Leaf-value snapshot for refreshing a merged source.
    pub(crate) fn snapshot(&self) -> SnapshotSource {
        let values = self
            .value
            .iter()
            .filter_map(|(key, entry)| {
                entry
                    .value
                    .as_ref()
                    .map(|value| (key.clone(), value.clone_static()))
            })
            .collect();
        SnapshotSource {
            name: self.name.clone(),
            values,
            random: self.random,
        }
    }

    /// Reserve room for `additional` entries.
    pub(crate) fn reserve(&mut self, additional: usize) {
        #[cfg(cfg_rs_std)]
        self.value.reserve(additional);
        #[cfg(cfg_rs_no_std)]
        let _ = additional;
    }

    /// Merge another source into this one without rebuilding its keys.
    ///
    /// Values already present here win, matching source precedence. Values
    /// moved from `other` are attributed to `origin`, and the `random` flag is
    /// carried over. Structural children and indexed bounds are unioned.
    pub(crate) fn merge(&mut self, mut other: HashSource, origin: Option<u32>) {
        self.random |= other.random;
        if self.value.is_empty() {
            for entry in other.value.values_mut() {
                if entry.value.is_some() {
                    entry.origin = origin;
                }
            }
            self.value = other.value;
            return;
        }
        for (key, mut value) in other.value {
            if value.value.is_some() {
                value.origin = origin;
            }
            if let Some(existing) = self.value.get_mut(&key) {
                if existing.value.is_none() {
                    existing.value = value.value.take();
                    existing.origin = value.origin;
                }
                existing.sub_str.extend(value.sub_str);
                if let Some(index) = value.sub_int {
                    existing.sub_int =
                        Some(existing.sub_int.map_or(index, |current| current.max(index)));
                }
            } else {
                self.value.insert(key, value);
            }
        }
    }
}

fn join_name(parent: &str, child: &str) -> String {
    if parent.is_empty() {
        child.to_owned()
    } else {
        format!("{parent}.{child}")
    }
}

fn join_index(parent: &str, index: usize) -> String {
    format!("{parent}[{index}]")
}

fn allowed_key(path: &str, policy: &Strict) -> bool {
    policy.allow_keys.iter().any(|key| key == path)
        || policy.allow_prefixes.iter().any(|prefix| {
            path == prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
        })
}

fn fully_unread(source: &HashSource, key: &str, reads: &HashSet<Box<str>>) -> bool {
    if reads.contains(key) {
        return false;
    }
    if source.has_value(key) {
        return true;
    }
    let children = source.child_paths(key);
    if children.is_empty() {
        return true;
    }
    children
        .iter()
        .all(|child| fully_unread(source, child, reads))
}

fn severity_of(origin: Option<&Origin>, policy: &Strict) -> Severity {
    match origin.map(|origin| SourceKind::of(&origin.source)) {
        Some(kind) => policy
            .source_policy
            .get(&kind)
            .copied()
            .unwrap_or_else(|| kind.default_severity()),
        None => policy.unknown_keys,
    }
}

pub(crate) fn collect_unknown(
    source: &HashSource,
    scope: &str,
    reads: &HashSet<Box<str>>,
    policy: &Strict,
) -> Vec<UnknownKey> {
    let mut found = Vec::new();
    walk_unknown(source, scope, reads, policy, &mut found);
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found
}

fn walk_unknown(
    source: &HashSource,
    parent: &str,
    reads: &HashSet<Box<str>>,
    policy: &Strict,
    found: &mut Vec<UnknownKey>,
) {
    for child in source.child_paths(parent) {
        if allowed_key(&child, policy) {
            continue;
        }
        if fully_unread(source, &child, reads) {
            let origin = source.origin_of(&child);
            let severity = severity_of(origin.as_ref(), policy);
            if severity != Severity::Allow {
                found.push(UnknownKey {
                    path: child,
                    origin,
                    severity,
                });
            }
        } else {
            walk_unknown(source, &child, reads, policy, found);
        }
    }
}

/// Cacheable source.
pub(crate) struct CacheConfigSource<L: ConfigSource> {
    cache: Mutex<(Option<HashSource>, bool)>,
    origin: L,
}

impl<L: ConfigSource> CacheConfigSource<L> {
    pub(crate) fn new(origin: L) -> Self {
        Self {
            cache: Mutex::new((None, false)),
            origin,
        }
    }
}

impl<L: ConfigSource> ConfigSource for CacheConfigSource<L> {
    fn name(&self) -> &str {
        self.origin.name()
    }

    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        let mut g = self.cache.lock_c()?;
        let _c = builder.count();
        if g.1 || g.0.is_none() {
            let mut source = HashSource::new(format!("cache:{}", self.origin.name()));
            self.origin.load(&mut source.prefixed())?;
            *g = (Some(source), false);
        }
        let v = g.0.as_ref().expect("NP").load(builder);
        cfg_log!(
            builder.count() > _c =>
            log::Level::Info,
            "Config source {} loaded.",
            self.name()
        );
        v
    }

    fn allow_refresh(&self) -> bool {
        self.origin.allow_refresh()
    }

    fn refreshable(&self) -> Result<bool, ConfigError> {
        if !self.allow_refresh() {
            return Ok(false);
        }
        let flag = self.origin.refreshable()?;
        self.cache.lock_c()?.1 = flag;
        Ok(flag)
    }
}

/// Refresh snapshot for sources merged directly into a configuration.
///
/// Only leaf values are kept; reloading rebuilds the parent links through the
/// normal source builder. This is cheaper than cloning the whole tree.
pub(crate) struct SnapshotSource {
    name: Cow<'static, str>,
    values: Vec<(String, ConfigValue<'static>)>,
    random: bool,
}

impl ConfigSource for SnapshotSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        if self.random {
            builder.enable_random();
        }
        for (key, value) in &self.values {
            builder.set_str(key, value.clone_static());
        }
        Ok(())
    }
}
