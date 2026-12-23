//! In memory source.
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::borrow::Borrow;

use crate::{
    ConfigError, ConfigValue,
    key::{PartialKey, PartialKeyIter},
    sys::{HashMap, HashSet},
};

/// Hash Value.
#[derive(Debug)]
pub(crate) struct HashValue {
    pub(crate) sub_str: HashSet<String>,
    pub(crate) sub_int: Option<usize>,
    pub(crate) value: Option<ConfigValue<'static>>,
    pub(crate) origin: Option<u32>,
    pub(crate) written: bool,
}

/// Config source builder.
#[derive(Debug)]
pub struct ConfigSourceBuilder<'a> {
    key: Vec<String>,
    map: &'a mut HashMap<String, HashValue>,
    origin: Option<u32>,
    count: usize,
    random: &'a mut bool,
}

impl HashValue {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            sub_str: HashSet::new(),
            sub_int: None,
            value: None,
            origin: None,
            written: false,
        }
    }

    #[inline]
    pub(crate) fn push_val<V: Into<ConfigValue<'static>>>(&mut self, val: V, origin: Option<u32>) {
        self.written = true;
        if self.value.is_none() {
            self.value = Some(val.into());
            self.origin = origin;
        }
    }

    #[inline]
    fn push_key(&mut self, key: &PartialKey<'_>) {
        match key {
            PartialKey::Str(i) => {
                self.sub_str.insert(i.to_string());
            }
            PartialKey::Int(i) => {
                let v = self.sub_int.get_or_insert(*i);
                if *v < *i {
                    *v = *i;
                }
            }
        }
    }
}

/// `true` for a single-segment key.
fn is_flat_key(key: &str) -> bool {
    !key.is_empty() && !key.contains(['.', '[', ']']) && key.parse::<usize>().is_err()
}

/// `true` for a dot-separated path without brackets or empty segments.
fn is_dotted_path(key: &str) -> bool {
    key.contains('.')
        && !key.contains(['[', ']'])
        && !key.starts_with('.')
        && !key.ends_with('.')
        && !key.contains("..")
        && !key
            .split('.')
            .any(|segment| segment.parse::<usize>().is_ok())
}

/// Insert a flat key and register it on the root entry.
fn insert_flat<V: Into<ConfigValue<'static>>>(
    map: &mut HashMap<String, HashValue>,
    key: &str,
    value: V,
    origin: Option<u32>,
) {
    map.entry(String::new())
        .or_insert_with(HashValue::new)
        .sub_str
        .insert(key.to_owned());
    map.entry(key.to_owned())
        .or_insert_with(HashValue::new)
        .push_val(value, origin);
}

/// Insert a dot-separated path from slices.
fn insert_path<V: Into<ConfigValue<'static>>>(
    map: &mut HashMap<String, HashValue>,
    key: &str,
    value: V,
    origin: Option<u32>,
) {
    let mut offset = 0;
    while let Some(rel) = key[offset..].find('.') {
        let dot = offset + rel;
        let segment = &key[offset..dot];
        let parent = &key[..offset.saturating_sub(1)];
        map.entry(parent.to_owned())
            .or_insert_with(HashValue::new)
            .sub_str
            .insert(segment.to_owned());
        offset = dot + 1;
    }
    let leaf = &key[offset..];
    let parent = &key[..offset.saturating_sub(1)];
    map.entry(parent.to_owned())
        .or_insert_with(HashValue::new)
        .sub_str
        .insert(leaf.to_owned());
    map.entry(key.to_owned())
        .or_insert_with(HashValue::new)
        .push_val(value, origin);
}

impl<'a> ConfigSourceBuilder<'a> {
    pub(crate) fn new(
        map: &'a mut HashMap<String, HashValue>,
        origin: Option<u32>,
        random: &'a mut bool,
    ) -> Self {
        Self {
            key: vec![],
            map,
            origin,
            count: 0,
            random,
        }
    }

    /// Resolve `random.*` keys on demand for the source being built.
    pub(crate) fn enable_random(&mut self) {
        *self.random = true;
    }

    /// Insert a key that is already a full path.
    ///
    /// Used when a source copies complete keys (cache reload, environment,
    /// arguments); nested adaptors keep using [`set`](Self::set). Keys are
    /// stored as typed.
    pub(crate) fn set_str<V: Into<ConfigValue<'static>>>(&mut self, key: &str, value: V) {
        if self.key.is_empty() {
            if is_flat_key(key) {
                insert_flat(self.map, key, value.into(), self.origin);
                self.count += 1;
                return;
            }
            if is_dotted_path(key) {
                insert_path(self.map, key, value.into(), self.origin);
                self.count += 1;
                return;
            }
        }
        self.set(key, value);
    }
}

impl ConfigSourceBuilder<'_> {
    /// Set value.
    #[allow(single_use_lifetimes)]
    pub fn set<'b, K: Into<PartialKeyIter<'b>>, V: Into<ConfigValue<'static>>>(
        &mut self,
        k: K,
        v: V,
    ) {
        self.push(k);
        self.insert(v);
        self.pop();
    }

    /// Mark a key as written without giving it a value.
    ///
    /// Used when a cached HashSource is reloaded: an empty container leaves only
    /// this marker.
    pub(crate) fn mark_str(&mut self, key: &str) {
        self.push(key);
        let curr = self.curr();
        self.map.entry(curr).or_insert_with(HashValue::new).written = true;
        self.pop();
    }

    fn mark_current(&mut self) {
        let curr = self.curr();
        if curr.is_empty() {
            return;
        }
        self.map.entry(curr).or_insert_with(HashValue::new).written = true;
    }

    /// Insert map into source.
    pub fn insert_map<I: IntoIterator<Item = (K, V)>, K: Borrow<str>, V: ConfigSourceAdaptor>(
        &mut self,
        iter: I,
    ) -> Result<(), ConfigError> {
        self.mark_current();
        for (k, v) in iter {
            self.push(k.borrow());
            let x = v.convert_source(self);
            self.pop();
            x?;
        }
        Ok(())
    }

    /// Insert array into source.
    pub fn insert_array<I: IntoIterator<Item = S>, S: ConfigSourceAdaptor>(
        &mut self,
        iter: I,
    ) -> Result<(), ConfigError> {
        self.mark_current();
        for (i, s) in iter.into_iter().enumerate() {
            self.push(i);
            let x = s.convert_source(self);
            self.pop();
            x?;
        }
        Ok(())
    }

    #[inline]
    fn push<'b, K: Into<PartialKeyIter<'b>>>(&mut self, key: K) {
        let mut curr = self.curr();
        let iter: PartialKeyIter<'b> = key.into();
        for k in iter {
            let v = self.map.entry(curr.clone()).or_insert_with(HashValue::new);
            v.push_key(&k);
            k.update_string(&mut curr);
        }
        self.key.push(curr);
    }

    #[inline]
    fn pop(&mut self) {
        self.key.pop();
    }

    #[inline]
    fn curr(&self) -> String {
        self.key
            .last()
            .map(|f| f.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// Insert value into source.
    #[inline]
    pub fn insert<V: Into<ConfigValue<'static>>>(&mut self, value: V) {
        self.count += 1;
        let origin = self.origin;
        self.map
            .entry(self.curr())
            .or_insert_with(HashValue::new)
            .push_val(value, origin);
    }

    pub(crate) fn count(&self) -> usize {
        self.count
    }
}

/// Config source adaptor is an intermediate representation of config source.
/// It can convert to [`ConfigSource`](crate::source::ConfigSource). We have toml, yaml and json values implement this trait.
///
/// Config source adaptor examples:
/// * Toml format.
/// * Yaml format.
/// * Json format.
/// * Ini  format.
/// * ...
pub trait ConfigSourceAdaptor {
    /// Convert adaptor to standard config source.
    fn convert_source(self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError>;
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::HashSource;
    use crate::key::PartialKeyCollector;
    use crate::source::ConfigSource;

    #[test]
    fn hash_source_new_and_name() {
        let hs = HashSource::new("abc");
        assert_eq!(hs.name(), "abc");
    }

    #[test]
    fn hash_source_prefixed_and_builder_set() {
        let mut hs = HashSource::new("test");
        {
            let mut builder = hs.prefixed();
            builder.set("a", 1);
            builder.set("b", "str");
        }
        let mut cache_a = crate::key::CacheString::new();
        let mut ka = cache_a.new_key();
        ka.push("a");
        let mut cache_b = crate::key::CacheString::new();
        let mut kb = cache_b.new_key();
        kb.push("b");
        match hs.get_value(&ka, true) {
            Some(ConfigValue::Int(1)) => {}
            _ => panic!("Expected Int(1)"),
        }
        match hs.get_value(&kb, true) {
            Some(ConfigValue::StrRef("str")) => {}
            Some(ConfigValue::Str(s)) if s == "str" => {}
            _ => panic!("Expected StrRef(\"str\")"),
        }
    }

    #[test]
    fn hash_source_collect_keys() {
        let mut hs = HashSource::new("test");
        {
            let mut builder = hs.prefixed();
            builder.set("foo.bar", 1);
            builder.set("foo.baz", 2);
            builder.set("foo[0]", 3);
        }
        let mut collector = PartialKeyCollector::new();
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("foo");
        hs.collect_keys(&key, &mut collector, true);
        assert!(collector.str_key.iter().any(|&x| x == "bar"));
        assert!(collector.str_key.iter().any(|&x| x == "baz"));
        assert!(collector.int_key.iter().any(|&x| x == 1));
    }

    #[test]
    fn hash_value_push_key_and_val() {
        let mut hv = HashValue::new();
        hv.push_key(&PartialKey::Str("abc"));
        hv.push_key(&PartialKey::Int(2));
        hv.push_key(&PartialKey::Int(1));
        hv.push_val("val", None);
        hv.push_val("should_not_overwrite", None);
        assert!(hv.sub_str.contains("abc"));
        assert_eq!(hv.sub_int, Some(2));
        match hv.value {
            Some(ConfigValue::Str(ref s)) => assert_eq!(s, "val"),
            Some(ConfigValue::StrRef(s)) => assert_eq!(s, "val"),
            _ => panic!("Expected Str(\"val\")"),
        }
    }

    #[test]
    fn config_source_builder_insert_map_and_array() {
        struct Dummy;
        impl ConfigSourceAdaptor for Dummy {
            fn convert_source(
                self,
                builder: &mut ConfigSourceBuilder<'_>,
            ) -> Result<(), ConfigError> {
                builder.insert("dummy");
                Ok(())
            }
        }
        let mut hs = HashSource::new("test");
        {
            let mut builder = hs.prefixed();
            let map = vec![("k1", Dummy), ("k2", Dummy)];
            builder.insert_map(map).unwrap();
            let arr = vec![Dummy, Dummy];
            builder.insert_array(arr).unwrap();
        }
        assert!(hs.value.contains_key("k1"));
        assert!(hs.value.contains_key("k2"));
        assert!(hs.value.contains_key("[0]")); // index 1 of array
    }

    #[test]
    fn config_source_builder_push_pop_curr_count() {
        let mut hs = HashSource::new("test");
        let mut builder = hs.prefixed();
        assert_eq!(builder.curr(), "");
        builder.push("foo");
        assert_eq!(builder.curr(), "foo");
        builder.push("bar");
        assert_eq!(builder.curr(), "foo.bar");
        builder.pop();
        assert_eq!(builder.curr(), "foo");
        builder.pop();
        assert_eq!(builder.curr(), "");
        let c = builder.count();
        assert_eq!(c, 0);
    }

    #[test]
    fn config_source_load_sets_values() {
        let mut hs = HashSource::new("test");
        {
            let mut builder = hs.prefixed();
            builder.set("x", 42);
        }
        let mut target = HashSource::new("target");
        {
            let mut builder = target.prefixed();
            hs.load(&mut builder).unwrap();
        }
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("x");
        match target.get_value(&key, true) {
            Some(ConfigValue::Int(42)) => {}
            _ => panic!("Expected Int(42)"),
        }
    }

    #[test]
    fn hash_source_get_value_variants() {
        let mut hs = HashSource::new("test");
        {
            let mut builder = hs.prefixed();
            builder.set("s1", "abc");
            builder.set("i1", 123);
            builder.set("f1", std::f64::consts::PI);
            builder.set("b1", true);
        }
        // String
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("s1");
        match hs.get_value(&key, true) {
            Some(ConfigValue::StrRef("abc")) => {}
            Some(ConfigValue::Str(s)) if s == "abc" => {}
            _ => panic!("Expected StrRef(\"abc\")"),
        }
        // Int
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("i1");
        match hs.get_value(&key, true) {
            Some(ConfigValue::Int(123)) => {}
            _ => panic!("Expected Int(123)"),
        }
        // Float
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("f1");
        match hs.get_value(&key, true) {
            Some(ConfigValue::Float(f)) if (f - std::f64::consts::PI).abs() < 1e-6 => {}
            _ => panic!("Expected Float(PI)"),
        }
        // Bool
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("b1");
        match hs.get_value(&key, true) {
            Some(ConfigValue::Bool(true)) => {}
            _ => panic!("Expected Bool(true)"),
        }
        // Not found
        let mut cache = crate::key::CacheString::new();
        let mut key = cache.new_key();
        key.push("notfound");
        assert!(hs.get_value(&key, true).is_none());
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;
    use crate::configuration::HashSource;
    use crate::key::{CacheString, PartialKeyCollector};
    use crate::source::ConfigSource;

    fn value_of<'a>(source: &'a HashSource, key: &str) -> Option<ConfigValue<'a>> {
        let mut cache = CacheString::new();
        let mut cache_key = cache.new_key();
        cache_key.push(key);
        source.get_value(&cache_key, true)
    }

    enum Adaptor {
        Insert(&'static str),
        Fail,
    }

    impl ConfigSourceAdaptor for Adaptor {
        fn convert_source(self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            match self {
                Adaptor::Insert(value) => {
                    builder.insert(value);
                    Ok(())
                }
                Adaptor::Fail => Err(ConfigError::LockPoisoned),
            }
        }
    }

    #[test]
    fn set_keeps_the_first_value_for_duplicate_keys() {
        let source = HashSource::new("test").set("k", "first").set("k", "second");
        match value_of(&source, "k") {
            Some(ConfigValue::StrRef(v)) => assert_eq!(v, "first"),
            other => panic!("unexpected value: {:?}", other),
        }
    }

    #[test]
    fn set_accepts_an_empty_key() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            builder.set("", "root");
        }
        match value_of(&source, "") {
            Some(ConfigValue::StrRef(v)) => assert_eq!(v, "root"),
            other => panic!("unexpected value: {:?}", other),
        }
    }

    #[test]
    fn nested_keys_are_indexed_and_collectable() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            builder.set("a.b[0].c", 1);
        }
        match value_of(&source, "a.b[0].c") {
            Some(ConfigValue::Int(1)) => {}
            other => panic!("unexpected value: {:?}", other),
        }

        let mut cache = CacheString::new();
        let mut key = cache.new_key();
        key.push("a");
        let mut collector = PartialKeyCollector::new();
        source.collect_keys(&key, &mut collector, true);
        assert!(collector.str_key.contains("b"));
        assert_eq!(collector.int_key, None);
    }

    #[test]
    fn collect_keys_with_unknown_prefix_is_empty() {
        let source = HashSource::new("test").set("a", 1);
        let mut cache = CacheString::new();
        let mut key = cache.new_key();
        key.push("missing");
        let mut collector = PartialKeyCollector::new();
        source.collect_keys(&key, &mut collector, true);
        assert!(collector.str_key.is_empty());
        assert_eq!(collector.int_key, None);
    }

    #[test]
    fn insert_map_stops_at_the_first_error() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            let result = builder.insert_map(vec![
                ("a", Adaptor::Insert("1")),
                ("b", Adaptor::Fail),
                ("c", Adaptor::Insert("3")),
            ]);
            assert!(matches!(result, Err(ConfigError::LockPoisoned)));
        }
        assert!(value_of(&source, "a").is_some());
        assert!(value_of(&source, "b").is_none());
        assert!(!source.value.contains_key("c"));
    }

    #[test]
    fn insert_array_stops_at_the_first_error() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            let result = builder.insert_array(vec![
                Adaptor::Insert("0"),
                Adaptor::Fail,
                Adaptor::Insert("2"),
            ]);
            assert!(matches!(result, Err(ConfigError::LockPoisoned)));
        }
        assert!(value_of(&source, "[0]").is_some());
        assert!(value_of(&source, "[1]").is_none());
        assert!(!source.value.contains_key("[2]"));
    }

    #[test]
    fn builder_count_tracks_inserted_values() {
        let mut source = HashSource::new("test");
        let mut builder = source.prefixed();
        builder.set("a", 1);
        builder.set("b", 2);
        assert_eq!(builder.count(), 2);
        builder
            .insert_map(vec![("c", Adaptor::Insert("3"))])
            .unwrap();
        assert_eq!(builder.count(), 3);
        builder
            .insert_array(vec![Adaptor::Insert("4"), Adaptor::Insert("5")])
            .unwrap();
        assert_eq!(builder.count(), 5);
    }

    #[test]
    fn load_skips_keys_without_values() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            builder.push("empty");
            builder.pop();
        }

        let mut target = HashSource::new("target");
        {
            let mut builder = target.prefixed();
            source.load(&mut builder).unwrap();
            assert_eq!(builder.count(), 0);
        }
        assert!(value_of(&target, "empty").is_none());
    }

    #[test]
    fn get_value_returns_borrowed_string_for_owned_value() {
        let source = HashSource::new("test").set("s", String::from("owned"));
        match value_of(&source, "s") {
            Some(ConfigValue::StrRef(v)) => assert_eq!(v, "owned"),
            other => panic!("unexpected value: {:?}", other),
        }
    }

    #[test]
    fn keys_are_stored_verbatim() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            builder.set("a-b", 1);
            builder.set_str("x-y", 2);
            builder.set("p.q-r", 3);
        }

        assert!(source.value.contains_key("a-b"));
        assert!(source.value.contains_key("x-y"));
        assert!(source.value.contains_key("p.q-r"));
        assert!(!source.value.contains_key("a_b"));
        assert!(!source.value.contains_key("x_y"));
    }

    #[test]
    fn equivalent_spellings_resolve_on_lookup() {
        let mut source = HashSource::new("test");
        {
            let mut builder = source.prefixed();
            builder.set("a-b.c-d", 1);
            builder.set_str("x-y", 2);
            builder.set("plain", 3);
        }

        assert_eq!(source.resolve("a_b.c_d", true).as_deref(), Some("a-b.c-d"));
        assert_eq!(source.resolve("x_y", true).as_deref(), Some("x-y"));
        assert_eq!(source.resolve("a-b.c-d", true).as_deref(), Some("a-b.c-d"));
        assert_eq!(source.resolve("missing", true), None);
        assert!(value_of(&source, "a_b.c_d").is_some());
        assert!(value_of(&source, "x_y").is_some());

        let mut cache = CacheString::new();
        let mut root = cache.new_key();
        root.push("");
        assert!(source.named_children(&root, true).contains(&"a-b"));
        assert!(source.named_children(&root, true).contains(&"x-y"));
    }
}
