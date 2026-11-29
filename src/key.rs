use crate::sys::HashSet;
#[cfg(cfg_rs_std)]
use crate::sys::RefCell;

use crate::{ConfigError, impl_cache};
use alloc::borrow::Cow;
use alloc::string::String;
use core::fmt::Write as _;

/// Config key, [ConfigSource](source/trait.ConfigSource.html) use this key to access config properties.
///
/// It's designed for better querying sources.
///
/// Config key has a normalized string representation, it is composed by
/// multiple partial keys, which are [`&str`] or [`usize`]. We use dot(`.`) and
/// square bracket `[]` to separate partial keys in a config key.
///
/// # Partial Key
///
/// ## String Partial Key
///
/// String partial key has regex pattern `[a-z][_a-z0-9]`, usually string partial keys are separated by dot(`.`).
/// For example: `cfg.k1`.
///
/// ## Index Partial Key
///
/// Index partial keys are [`usize`] values, which is around by a pair of square bracket.
/// For example: `[0]`, `[1]`.
///
/// # Config Key
///
/// Config key is composed by partial keys. String partial key can be followed by index partial key for zero or more times.
/// If the string config key is not in head, then it should after a dot(`.`).
/// For example:
///
///   * `cfg.v1`
///   * `cfg.v2[0]`
///   * `cfg.v3[0][1]`
///   * `cfg.v4.key`
///   * `cfg.v5.arr[0]`
///   * `[0]`
///
/// Please notice that `cfg.[0]` is invalid key.
///
/// # Separator-Equivalent Keys
///
/// Keys are stored with the spelling they are written with. A lookup matches
/// the exact spelling first; when that misses, each segment may match a stored
/// segment that differs only in `-`/`_`, unless the configuration disables
/// separator equivalence. A configuration file may spell a key
/// `max-connections`, a struct may name the field `max_connections`, and the
/// command line may pass `--max-connections`; all three address the same value.
/// Case, dots and brackets are preserved, so `app.port` and `app-port` stay
/// different keys (`app.port` and `app_port`).
///
/// Equivalence applies to lookups only, never to stored data: dynamic map keys
/// keep their spelling, and diagnostics report the spelling a key resolves to.
pub type ConfigKey<'a> = CacheKey<'a>;

#[derive(Debug)]
pub(crate) struct CacheString {
    current: String,
    mark: usize,
}
#[cfg(cfg_rs_std)]
thread_local! {
    static BUG: RefCell<CacheString> = RefCell::new(CacheString::new());
}
impl CacheString {
    pub(crate) fn new() -> CacheString {
        Self {
            current: String::with_capacity(10),
            mark: 0,
        }
    }

    #[inline]
    #[allow(single_use_lifetimes)]
    pub(crate) fn push<'a, I: IntoIterator<Item = PartialKey<'a>>>(&mut self, iter: I) -> usize {
        let mark = self.mark;
        self.mark = self.current.len();
        for i in iter {
            i.update_string(&mut self.current);
        }
        mark
    }

    #[inline]
    fn pop(&mut self, mark: usize) {
        self.current.truncate(self.mark);
        self.mark = mark;
    }

    #[inline]
    fn clear(&mut self) {
        self.current.clear();
        self.mark = 0;
    }

    #[inline]
    pub(crate) fn new_key(&mut self) -> CacheKey<'_> {
        CacheKey { cache: self }
    }

    // Nested placeholder expansion (`${${g}}`) needs a second key buffer while
    // the outer one is borrowed. `std` keeps a dedicated thread-local for it;
    // `no_std` has no thread-local storage and allocates per call, which is
    // also naturally reentrant.
    #[cfg(cfg_rs_std)]
    #[inline]
    pub(crate) fn with_key_place<T, F: FnMut(&mut Self) -> Result<T, ConfigError>>(
        f: F,
    ) -> Result<T, ConfigError> {
        BUG.with(move |buf| Self::with_key_buf(buf, f))
    }

    #[cfg(cfg_rs_no_std)]
    #[inline]
    pub(crate) fn with_key_place<T, F: FnMut(&mut Self) -> Result<T, ConfigError>>(
        f: F,
    ) -> Result<T, ConfigError> {
        Self::with_key(f)
    }
}

impl_cache!(CacheString);

/// The implementation of [`ConfigKey`].
#[derive(Debug)]
pub struct CacheKey<'a> {
    cache: &'a mut CacheString,
}

impl Drop for CacheKey<'_> {
    fn drop(&mut self) {
        self.cache.clear();
    }
}

impl<'a> CacheKey<'a> {
    pub(crate) fn push<I: Into<PartialKeyIter<'a>>>(&mut self, iter: I) -> usize {
        self.cache.push(iter.into())
    }
    pub(crate) fn pop(&mut self, mark: usize) {
        self.cache.pop(mark);
    }

    /// As string
    pub(crate) fn as_str(&self) -> &str {
        &self.cache.current
    }
}
impl core::fmt::Display for CacheKey<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}
/// Partial key, plese refer to [`ConfigKey`].
#[allow(single_use_lifetimes)]
#[derive(Debug, PartialEq, Eq)]
pub enum PartialKey<'a> {
    /// String Partial Key.
    Str(&'a str),
    /// Index Partial Key.
    Int(usize),
}

/// Canonical spelling of a config key or key segment: every `-` becomes `_`.
///
/// Used where a single normalized form is needed, such as matching strict
/// allow lists and detecting duplicate command-line options.
#[inline]
pub(crate) fn canonical(key: &str) -> Cow<'_, str> {
    if key.as_bytes().contains(&b'-') {
        Cow::Owned(key.replace('-', "_"))
    } else {
        Cow::Borrowed(key)
    }
}

/// `true` when two key segments differ only in the `-`/`_` separator.
///
/// This is the lookup-time equivalence: stored keys keep their spelling, so a
/// match compares the two forms instead of rewriting either of them.
#[inline]
pub(crate) fn equivalent(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .all(|(left, right)| left == right || (is_separator(left) && is_separator(right)))
}

#[inline]
fn is_separator(byte: u8) -> bool {
    byte == b'-' || byte == b'_'
}

impl PartialKey<'_> {
    #[inline]
    pub(crate) fn update_string(&self, key_long: &mut String) {
        match self {
            PartialKey::Int(i) => {
                key_long.push('[');
                let _ = write!(key_long, "{i}");
                key_long.push(']');
            }
            PartialKey::Str(v) => {
                if !key_long.is_empty() {
                    key_long.push('.');
                }
                key_long.push_str(v);
            }
        }
    }
}

#[derive(Debug)]
#[allow(variant_size_differences)]
pub enum PartialKeyIter<'a> {
    Str(core::str::Split<'a, &'a [char]>),
    Int(Option<usize>),
}

impl<'a> Iterator for PartialKeyIter<'a> {
    type Item = PartialKey<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            PartialKeyIter::Str(s) => {
                for v in s {
                    if v.is_empty() {
                        continue;
                    }
                    return Some(if let Ok(i) = v.parse() {
                        PartialKey::Int(i)
                    } else {
                        PartialKey::Str(v)
                    });
                }
                None
            }
            PartialKeyIter::Int(x) => x.take().map(|x| x.into()),
        }
    }
}

/// Partial key collector.
#[derive(Debug)]
pub struct PartialKeyCollector<'a> {
    pub(crate) str_key: HashSet<&'a str>,
    pub(crate) int_key: Option<usize>,
}

#[allow(single_use_lifetimes)]
impl PartialKeyCollector<'_> {
    pub(crate) fn new() -> Self {
        Self {
            str_key: HashSet::new(),
            int_key: None,
        }
    }

    /// Add index of array.
    pub(crate) fn insert_int(&mut self, key: usize) {
        if let Some(u) = self.int_key {
            if u > key {
                return;
            }
        }
        self.int_key = Some(key + 1);
    }
}

impl<'a> From<&'a str> for PartialKeyIter<'a> {
    fn from(s: &'a str) -> Self {
        PartialKeyIter::Str(s.split(&['.', '[', ']'][..]))
    }
}

impl From<usize> for PartialKey<'_> {
    fn from(s: usize) -> Self {
        PartialKey::Int(s)
    }
}

impl From<usize> for PartialKeyIter<'_> {
    fn from(s: usize) -> Self {
        PartialKeyIter::Int(Some(s))
    }
}

impl<'a> From<&'a String> for PartialKeyIter<'a> {
    fn from(s: &'a String) -> Self {
        s.as_str().into()
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use super::*;

    macro_rules! should_eq {
        ($origin:expr => $norm:expr) => {
            let mut che = CacheString::new();
            let mut key = che.new_key();
            key.push($origin);
            assert_eq!(&key.to_string(), $norm);
            let mut chd = CacheString::new();
            let mut kez = chd.new_key();
            kez.push($norm);
            assert_eq!(true, key.as_str() == kez.as_str());
        };
    }

    #[test]
    fn key_test() {
        should_eq!("" => "");
        should_eq!("." => "");
        should_eq!(".." => "");
        should_eq!("[" => "");
        should_eq!("[1]" => "[1]");
        should_eq!("1" => "[1]");
        should_eq!("1[1]" => "[1][1]");
        should_eq!("prefix.prop" => "prefix.prop");
        should_eq!(".prefix.prop"=> "prefix.prop");
        should_eq!("[]prefix.prop"=> "prefix.prop");
        should_eq!("[0]prefix.prop"=> "[0].prefix.prop");
        should_eq!("prefix[0].prop"=> "prefix[0].prop");
        should_eq!("prefix.0.prop"=> "prefix[0].prop");
        should_eq!("hello" => "hello");
    }

    macro_rules! should_ls {
        ($($origin:literal => $norm:literal,)+) => {
            let mut che = CacheString::new();
            let mut key = che.new_key();
            let mut vec = vec![];
            let mut xxx = vec![];
            $(
                xxx.push(key.push($origin));
                assert_eq!($norm, key.as_str());
                vec.push(key.to_string());
            )+
            while let Some(v) = vec.pop() {
                assert_eq!(&v, key.as_str());
                key.pop(xxx.pop().unwrap());
            }
        };
    }

    #[test]
    fn key_push_test() {
        should_ls!(
            "a" => "a",
            "" => "a",
            "b" => "a.b",
            "1" => "a.b[1]",
            "1" => "a.b[1][1]",
            "a.1" => "a.b[1][1].a[1]",
        );
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;

    #[test]
    fn partial_key_iter_splits_dots_and_brackets() {
        let items: Vec<PartialKey<'_>> = PartialKeyIter::from("a.0.b[12][3]").collect();
        assert_eq!(
            items,
            vec![
                PartialKey::Str("a"),
                PartialKey::Int(0),
                PartialKey::Str("b"),
                PartialKey::Int(12),
                PartialKey::Int(3),
            ]
        );
    }

    #[test]
    fn partial_key_iter_skips_empty_segments() {
        let items: Vec<PartialKey<'_>> = PartialKeyIter::from("..a[[]].[].b.").collect();
        assert_eq!(items, vec![PartialKey::Str("a"), PartialKey::Str("b")]);
    }

    #[test]
    fn partial_key_iter_from_index_and_owned_string() {
        let mut idx = PartialKeyIter::from(7usize);
        assert_eq!(idx.next(), Some(PartialKey::Int(7)));
        assert_eq!(idx.next(), None);

        let owned = String::from("x.1");
        let items: Vec<PartialKey<'_>> = PartialKeyIter::from(&owned).collect();
        assert_eq!(items, vec![PartialKey::Str("x"), PartialKey::Int(1)]);
    }

    #[test]
    fn partial_key_update_string_handles_first_and_nested_segments() {
        let mut key = String::new();
        PartialKey::Str("a").update_string(&mut key);
        assert_eq!(key, "a");
        PartialKey::Int(0).update_string(&mut key);
        assert_eq!(key, "a[0]");
        PartialKey::Str("b").update_string(&mut key);
        assert_eq!(key, "a[0].b");

        let mut key = String::new();
        PartialKey::Int(2).update_string(&mut key);
        assert_eq!(key, "[2]");
    }

    #[test]
    fn partial_key_collector_keeps_highest_index() {
        let mut collector = PartialKeyCollector::new();
        assert!(collector.str_key.is_empty());
        assert_eq!(collector.int_key, None);

        collector.insert_int(5);
        assert_eq!(collector.int_key, Some(6));
        collector.insert_int(2);
        assert_eq!(collector.int_key, Some(6));
        collector.insert_int(9);
        assert_eq!(collector.int_key, Some(10));
    }

    #[test]
    fn cache_key_is_cleared_on_drop() {
        let mut cache = CacheString::new();
        {
            let mut key = cache.new_key();
            key.push("a.b");
            assert_eq!(key.to_string(), "a.b");
        }
        let mut key = cache.new_key();
        key.push("c");
        assert_eq!(key.to_string(), "c");
    }

    #[test]
    fn keys_keep_their_spelling() {
        let mut cache = CacheString::new();
        let mut key = cache.new_key();
        key.push("a-b.c_d[0].e-F");
        assert_eq!(key.to_string(), "a-b.c_d[0].e-F");
    }

    #[test]
    fn canonical_rewrites_dashes_and_keeps_case_and_separators() {
        assert_eq!(canonical("plain").as_ref(), "plain");
        assert_eq!(canonical("a-b").as_ref(), "a_b");
        assert!(matches!(canonical("plain"), Cow::Borrowed(_)));
        assert!(matches!(canonical("a-b"), Cow::Owned(_)));
    }

    #[test]
    fn equivalent_treats_separators_as_the_same_byte() {
        assert!(equivalent("foo-bar", "foo_bar"));
        assert!(equivalent("foo_bar", "foo-bar"));
        assert!(equivalent("plain", "plain"));
        assert!(!equivalent("foo-bar", "foo-baz"));
        assert!(!equivalent("foo-bar", "foo_bar_"));
        assert!(!equivalent("a-b.c", "a_b.c_"));
    }

    #[test]
    fn cache_with_key_falls_back_when_already_borrowed() {
        CacheString::with_key(|cache| {
            let mut outer = cache.new_key();
            outer.push("outer");
            let inner = CacheString::with_key(|cache| {
                let mut key = cache.new_key();
                key.push("inner");
                Ok(key.to_string())
            })?;
            assert_eq!(inner, "inner");
            assert_eq!(outer.to_string(), "outer");
            Ok(())
        })
        .unwrap();
    }
}
