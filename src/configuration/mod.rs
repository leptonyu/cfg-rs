use alloc::borrow::ToOwned;
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::{
    any::{Any, type_name},
    borrow::Borrow,
};

#[cfg(cfg_rs_std)]
use core::cell::RefCell;
#[cfg(cfg_rs_std)]
use std::env::var;
#[cfg(cfg_rs_std)]
use std::path::PathBuf;

use crate::{
    err::{ConfigError, ConfigLock},
    impl_cache,
    key::{CacheString, ConfigKey, PartialKeyCollector, PartialKeyIter},
    macros::{cfg_log, impl_default},
    sys::{HashMap, HashSet, Mutex},
};

#[cfg(cfg_rs_std)]
use self::source::cargo::Cargo;
use self::source::{
    ConfigSource,
    memory::{ConfigSourceBuilder, HashValue},
};
#[cfg(cfg_rs_std)]
use self::source::{SourceOption, environment::PrefixEnvironment, register_by_ext, register_files};
use self::value::ConfigValue;
use cfg_derive::FromConfig;

pub mod source;
pub(crate) mod value;

/// Generate config instance from configuration.
///
/// The most power of this crate is automatically deriving this trait.
/// Please refer to [Derive FromConfig](macro@crate::FromConfig) for details.
pub trait FromConfig: Sized {
    /// Generate config from [`ConfigValue`] under context.
    fn from_config(
        context: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError>;
}

/// Config with prefix. This trait is auto derived by [FromConfig](macro@crate::FromConfig).
pub trait FromConfigWithPrefix: FromConfig {
    /// Predefined key of config, so you don't have to provide it.
    fn prefix() -> &'static str;
}

/// Configuration Context.
///
/// Configuration context contains current level of config key and configuration instance.
/// It is designed for parsing partial config by partial key and default value.
#[allow(missing_debug_implementations)]
pub struct ConfigContext<'a> {
    key: ConfigKey<'a>,
    source: &'a HashSource,
    refs: &'a Refresher,
    pub(crate) ref_value_flag: bool,
}

struct CacheValue {
    buf: String,
    stack: Vec<usize>,
}

impl CacheValue {
    fn new() -> Self {
        Self {
            buf: String::with_capacity(10),
            stack: Vec::with_capacity(3),
        }
    }

    fn clear(&mut self) {
        self.buf.clear();
        self.stack.clear();
    }
}

impl_cache!(CacheValue);

impl<'a> ConfigContext<'a> {
    pub(crate) fn new(key: ConfigKey<'a>, source: &'a HashSource, refs: &'a Refresher) -> Self {
        Self {
            key,
            source,
            refs,
            ref_value_flag: false,
        }
    }

    pub(crate) fn as_refresher(&self) -> &Refresher {
        self.refs
    }

    pub(crate) fn enter_ref_value(&mut self) -> Result<(), ConfigError> {
        if self.ref_value_flag {
            return Err(ConfigError::RefValueRecursiveError);
        }
        self.ref_value_flag = true;
        Ok(())
    }

    pub(crate) fn leave_ref_value(&mut self) {
        self.ref_value_flag = false;
    }

    fn parse_placeholder(
        source: &'a HashSource,
        refs: &'a Refresher,
        current_key: &ConfigKey<'_>,
        val: &str,
        history: &mut HashSet<String>,
    ) -> Result<(bool, Option<ConfigValue<'a>>), ConfigError> {
        let pat: &[_] = &['$', '\\', '}'];
        CacheValue::with_key(move |cv| {
            cv.clear();
            let mut value = val;
            let mut flag = true;
            while let Some(pos) = value.find(pat) {
                flag = false;
                match &value[pos..=pos] {
                    "$" => {
                        let pos_1 = pos + 1;
                        if value.len() == pos_1 || &value[pos_1..=pos_1] != "{" {
                            return Err(ConfigError::ConfigParseError(
                                current_key.to_string(),
                                val.to_owned(),
                            ));
                        }
                        cv.buf.push_str(&value[..pos]);
                        cv.stack.push(cv.buf.len());
                        value = &value[pos + 2..];
                    }
                    "\\" => {
                        let pos_1 = pos + 1;
                        if value.len() == pos_1 {
                            return Err(ConfigError::ConfigParseError(
                                current_key.to_string(),
                                val.to_owned(),
                            ));
                        }
                        cv.buf.push_str(&value[..pos]);
                        cv.buf.push_str(&value[pos_1..=pos_1]);
                        value = &value[pos + 2..];
                    }
                    "}" => {
                        let last = cv.stack.pop().ok_or_else(|| {
                            ConfigError::ConfigParseError(current_key.to_string(), val.to_owned())
                        })?;

                        cv.buf.push_str(&value[..pos]);
                        let v = &(cv.buf.as_str())[last..];
                        let (key, def) = match v.find(':') {
                            Some(pos) => (&v[..pos], Some(&v[pos + 1..])),
                            _ => (v, None),
                        };
                        if !history.insert(key.to_string()) {
                            return Err(ConfigError::ConfigRecursiveError(current_key.to_string()));
                        }
                        let v = match CacheString::with_key_place(|cache| {
                            ConfigContext {
                                key: cache.new_key(),
                                source,
                                refs,
                                ref_value_flag: false,
                            }
                            .do_parse_config::<String, &str>(key, None, history)
                        }) {
                            Err(ConfigError::ConfigNotFound(v)) => match def {
                                Some(v) => v.to_owned(),
                                _ => return Err(ConfigError::ConfigRecursiveNotFound(v)),
                            },
                            ret => ret?,
                        };
                        history.remove(key);
                        cv.buf.truncate(last);
                        cv.buf.push_str(&v);
                        value = &value[pos + 1..];
                    }
                    _ => return Err(ConfigError::ConfigRecursiveError(current_key.to_string())),
                }
            }
            if flag {
                return Ok((true, None));
            }

            if cv.stack.is_empty() {
                cv.buf.push_str(value);
                return Ok((false, Some(cv.buf.to_string().into())));
            }

            Err(ConfigError::ConfigParseError(
                current_key.to_string(),
                val.to_owned(),
            ))
        })
    }

    #[inline]
    pub(crate) fn do_parse_config<T: FromConfig, K: Into<PartialKeyIter<'a>>>(
        &mut self,
        partial_key: K,
        default_value: Option<ConfigValue<'_>>,
        history: &mut HashSet<String>,
    ) -> Result<T, ConfigError> {
        let mark = self.key.push(partial_key);
        let value = match self.source.get_value(&self.key).or(default_value) {
            Some(ConfigValue::StrRef(s)) => {
                match Self::parse_placeholder(self.source, self.refs, &self.key, s, history)? {
                    (true, _) => Some(ConfigValue::StrRef(s)),
                    (false, v) => v,
                }
            }
            Some(ConfigValue::Str(s)) => {
                match Self::parse_placeholder(self.source, self.refs, &self.key, &s, history)? {
                    (true, _) => Some(ConfigValue::Str(s)),
                    (_, v) => v,
                }
            }
            #[cfg(feature = "rand")]
            Some(ConfigValue::Rand(s)) => Some(source::random::normalize(s)),
            v => v,
        };

        let v = T::from_config(self, value);
        self.key.pop(mark);
        v
    }

    /// Parse partial config by partial key and default value.
    #[inline]
    pub fn parse_config<T: FromConfig>(
        &mut self,
        partial_key: &'a str,
        default_value: Option<ConfigValue<'_>>,
    ) -> Result<T, ConfigError> {
        self.do_parse_config(partial_key, default_value, &mut HashSet::new())
    }

    /// Get current key in context.
    #[inline]
    pub fn current_key(&self) -> String {
        self.key.to_string()
    }

    #[allow(dead_code)]
    pub(crate) fn current_key_str(&self) -> &str {
        self.key.as_str()
    }

    #[inline]
    pub(crate) fn type_mismatch<T: Any>(&self, value: &ConfigValue<'_>) -> ConfigError {
        let tp = match value {
            ConfigValue::StrRef(_) => "String",
            ConfigValue::Str(_) => "String",
            ConfigValue::Int(_) => "Integer",
            ConfigValue::Float(_) => "Float",
            ConfigValue::Bool(_) => "Bool",
            #[cfg(feature = "rand")]
            ConfigValue::Rand(_) => "Random",
        };
        ConfigError::ConfigTypeMismatch(self.current_key(), tp, type_name::<T>())
    }

    #[inline]
    pub(crate) fn not_found(&self) -> ConfigError {
        ConfigError::ConfigNotFound(self.current_key())
    }

    /// Parse config value error.
    #[inline]
    pub fn parse_error(&self, value: &str) -> ConfigError {
        ConfigError::ConfigParseError(self.current_key(), value.to_owned())
    }

    pub(crate) fn collect_keys(&self) -> PartialKeyCollector<'a> {
        let mut c = PartialKeyCollector::new();
        self.source.collect_keys(&self.key, &mut c);
        c
    }
}

/// In-memory configuration source used by [`Configuration`].
#[doc(hidden)]
#[allow(missing_debug_implementations, unreachable_pub)]
pub struct HashSource {
    pub(crate) value: HashMap<String, HashValue>,
    name: String,
}

impl ConfigSource for HashSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        for (k, v) in &self.value {
            if let Some(v) = &v.value {
                builder.set(k, v.clone_static());
            }
        }
        Ok(())
    }
}

impl HashSource {
    pub(crate) fn new<K: Into<String>>(name: K) -> Self {
        Self {
            value: HashMap::new(),
            name: name.into(),
        }
    }

    #[inline]
    pub(crate) fn prefixed(&mut self) -> ConfigSourceBuilder<'_> {
        ConfigSourceBuilder::new(&mut self.value)
    }

    pub(crate) fn get_value(&self, key: &ConfigKey<'_>) -> Option<ConfigValue<'_>> {
        let key = key.as_str();
        self.value
            .get(key)
            .and_then(|f| f.value.as_ref())
            .map(|v| match v {
                ConfigValue::StrRef(v) => ConfigValue::StrRef(v),
                ConfigValue::Str(v) => ConfigValue::StrRef(v),
                ConfigValue::Int(v) => ConfigValue::Int(*v),
                ConfigValue::Float(v) => ConfigValue::Float(*v),
                ConfigValue::Bool(v) => ConfigValue::Bool(*v),
                #[cfg(feature = "rand")]
                ConfigValue::Rand(v) => ConfigValue::Rand(*v),
            })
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
    }

    pub(crate) fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, k: K, v: V) -> Self {
        let mut c = self.prefixed();
        c.set(k.borrow(), v);
        self
    }

    pub(crate) fn replace_values(&mut self, mut other: HashSource) {
        self.value = core::mem::take(&mut other.value);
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

/// Work to run against a freshly loaded source when a configuration refreshes.
///
/// The callback receives the new source and the refresher itself, never the
/// configuration: naming it here would make the refresher and the
/// configuration depend on each other.
type Refresh = dyn Fn(&HashSource, &Refresher) -> Result<(), ConfigError> + Send + 'static;

pub(crate) struct Refresher {
    max: usize,
    refs: Mutex<Vec<Box<Refresh>>>,
}

impl Refresher {
    pub(crate) fn new() -> Self {
        Self {
            max: 1024,
            refs: Mutex::new(vec![]),
        }
    }

    pub(crate) fn push(
        &self,
        refresh: impl Fn(&HashSource, &Refresher) -> Result<(), ConfigError> + Send + 'static,
    ) -> Result<(), ConfigError> {
        // Use try_lock to avoid re-entrant deadlocks during refresh.
        // Lock contention is treated as recursive usage; Refresher should be single-threaded.
        let g = self.refs.try_lock_c()?;
        if let Some(mut g) = g {
            if g.len() >= self.max {
                return Err(ConfigError::TooManyInstances(self.max));
            }
            g.push(Box::new(refresh));
            Ok(())
        } else {
            Err(ConfigError::RefValueRecursiveError)
        }
    }

    pub(crate) fn refresh(&self, source: &HashSource) -> Result<(), ConfigError> {
        let g = self.refs.lock_c()?;
        for refresh in g.iter() {
            refresh(source, self)?;
        }
        Ok(())
    }
}

/// Configuration Instance, See [Examples](https://github.com/leptonyu/cfg-rs/tree/main/examples),
/// [How to Initialize Configuration](index.html#how-to-initialize-configuration) for details.
///
/// Use [`Configuration::builder`] for a fluent setup that defers errors to
/// [`ConfigurationBuilder::build`].
#[allow(missing_debug_implementations)]
pub struct Configuration {
    pub(crate) source: HashSource,
    max: usize,
    refs: Refresher,
    loaders: Vec<Box<dyn ConfigSource + Send + 'static>>,
}

impl_default!(Configuration);

impl Configuration {
    /// Create an empty [`Configuration`].
    ///
    /// If you want to use predefined sources, please try [`Configuration::with_predefined`] or [`Configuration::with_predefined_builder`].
    /// For a fluent setup, use [`Configuration::builder`].
    ///
    pub fn new() -> Self {
        Self {
            source: HashSource::new("configuration"),
            max: 64,
            refs: Refresher::new(),
            loaders: vec![],
        }
    }

    /// Create a fluent builder for this configuration.
    ///
    /// Sources are registered in call order (earlier sources win) and errors
    /// are reported once by [`ConfigurationBuilder::build`], so callers do not
    /// need to reassign a `mut` binding after every step.
    ///
    /// # Example
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// #[derive(Debug, FromConfig)]
    /// struct AppCfg {
    ///     port: u16,
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .set("port", "8080")
    ///     .build()
    ///     .unwrap();
    /// let app: AppCfg = config.get("").unwrap();
    /// assert_eq!(app.port, 8080);
    /// ```
    pub fn builder() -> ConfigurationBuilder {
        ConfigurationBuilder::new()
    }

    /// Create a configuration from the process command-line arguments.
    ///
    /// This reads `std::env::args_os().skip(1)` and parses `--KEY` and
    /// `--KEY=VALUE` arguments with [`CliArgsParser`](crate::CliArgsParser).
    /// The returned configuration contains only the argument source; combine
    /// [`Configuration::builder`] with [`ConfigurationBuilder::args`] to layer
    /// files and environment variables. This reads the real process arguments,
    /// so use [`Configuration::parse_args_from`] in tests that pass their own
    /// flags to the harness.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::parse_args().unwrap();
    /// let port: u16 = config.get("port").unwrap();
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn parse_args() -> Result<Self, ConfigError> {
        Self::parse_args_from(std::env::args_os().skip(1))
    }

    /// Create a configuration from an explicit argument list.
    ///
    /// The default parser accepts `--KEY` and `--KEY=VALUE`; a single `-` in
    /// the option name is rewritten to `_`, matching field names such as
    /// `max_connections`. See [`ArgsSource`](crate::ArgsSource) for the full
    /// grammar.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::parse_args_from(["--max-connections=8"]).unwrap();
    /// assert_eq!(config.get::<usize>("max_connections").unwrap(), 8);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn parse_args_from<I, S>(args: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        Self::builder().args_from(args).build()
    }

    /// Create a configuration from an explicit argument list with a custom
    /// parser.
    ///
    /// The parser receives the arguments converted to UTF-8 and writes values
    /// through [`ConfigSourceBuilder`](crate::source::ConfigSourceBuilder).
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// struct KeyValue;
    ///
    /// impl ArgsParser for KeyValue {
    ///     fn parse(
    ///         &self,
    ///         args: &[String],
    ///         out: &mut source::ConfigSourceBuilder<'_>,
    ///     ) -> Result<(), ConfigError> {
    ///         for arg in args {
    ///             if let Some((key, value)) =
    ///                 arg.strip_prefix("--kv=").and_then(|value| value.split_once('='))
    ///             {
    ///                 out.set(key, value.to_owned());
    ///             }
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let config = Configuration::parse_args_with(
    ///     KeyValue,
    ///     ["--kv=app.port=8080"],
    /// )
    /// .unwrap();
    /// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn parse_args_with<P, I, S>(parser: P, args: I) -> Result<Self, ConfigError>
    where
        P: source::args::ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        Self::builder().args_with(parser, args).build()
    }

    /// Register key value manually.
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().values(...)` or `.set(...)` instead"
    )]
    #[allow(deprecated)]
    pub fn register_kv<N: Into<String>>(self, name: N) -> ManualSource {
        ManualSource(self, HashSource::new(name))
    }

    /// Register all env variables with prefix, default prefix is `CFG`.
    ///
    /// * `prefix` - Env variable prefix.
    ///
    /// If prefix is `CFG`, then all env variables with pattern `CFG_*` will be added into configuration.
    ///
    /// Examples:
    /// 1. `CFG_APP_NAME` => `app.name`
    /// 2. `CFG_APP_0_NAME` => `app[0].name`
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().env(prefix)` instead"
    )]
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn register_prefix_env(self, prefix: &str) -> Result<Self, ConfigError> {
        self.add_source(PrefixEnvironment::new(prefix))
    }

    /// Register file source, this method uses file extension[^ext] to choose how to parsing configuration.
    ///
    /// * `path` - Config file path.
    /// * `required` - Whether config file must exist.
    ///
    /// See [Supported File Formats](index.html#supported-file-format) for details.
    ///
    /// [^ext]: `cfg-rs` does not **enable** any file format by default, please enable specific features when use this method.
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().file(path)` or `.optional_file(path)` instead"
    )]
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn register_file<P: Into<PathBuf>>(
        self,
        path: P,
        required: bool,
    ) -> Result<Self, ConfigError> {
        self.add_file(path.into(), required)
    }

    /// Register random value source, must enable feature **rand**.
    ///
    /// Supported integer types:
    /// * random.u8
    /// * random.u16
    /// * random.u32
    /// * random.u64
    /// * random.u128
    /// * random.usize
    /// * random.i8
    /// * random.i16
    /// * random.i32
    /// * random.i64
    /// * random.i128
    /// * random.isize
    #[cfg(feature = "rand")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rand")))]
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().random()` instead"
    )]
    pub fn register_random(self) -> Result<Self, ConfigError> {
        self.add_source(source::random::Random)
    }

    /// Register customized source, see [How to Initialize Configuration](index.html#how-to-initialize-configuration),
    /// [ConfigSource](source/trait.ConfigSource.html) for details.
    #[deprecated(
        since = "1.1.0",
        note = "use `Configuration::builder().source(source)` instead"
    )]
    pub fn register_source<L: ConfigSource + 'static>(
        self,
        loader: L,
    ) -> Result<Self, ConfigError> {
        self.add_source(loader)
    }

    pub(crate) fn add_source<L: ConfigSource + 'static>(
        mut self,
        loader: L,
    ) -> Result<Self, ConfigError> {
        if self.max <= self.loaders.len() {
            return Err(ConfigError::TooManyInstances(self.max));
        }
        let loader = CacheConfigSource::new(loader);
        let builder = &mut self.source.prefixed();
        loader.load(builder)?;
        cfg_log!(
            log::Level::Debug,
            "Config source {}:{} registered.",
            self.loaders.len() + 1,
            loader.name()
        );
        self.loaders.push(Box::new(loader));
        Ok(self)
    }

    #[cfg(cfg_rs_std)]
    pub(crate) fn add_file(self, path: PathBuf, required: bool) -> Result<Self, ConfigError> {
        register_by_ext(self, path, required)
    }

    #[inline]
    fn reload(&self) -> Result<(bool, Configuration), ConfigError> {
        let mut s = Configuration::new();
        let mut refreshed = false;
        for i in self.loaders.iter() {
            if i.refreshable()? {
                refreshed = true;
            }
        }
        if refreshed {
            let c = &mut s.source.prefixed();
            for i in self.loaders.iter() {
                i.load(c)?;
            }
            self.refs.refresh(&s.source)?;
            cfg_log!(log::Level::Info, "Configuration refreshed");
        }
        Ok((refreshed, s))
    }

    /// Refresh all [RefValue](struct.RefValue.html)s without change [`Configuration`] itself.
    pub fn refresh_ref(&self) -> Result<bool, ConfigError> {
        Ok(self.reload()?.0)
    }

    /// Refresh all [RefValue](struct.RefValue.html)s and [`Configuration`] itself.
    pub fn refresh(&mut self) -> Result<bool, ConfigError> {
        let (x, c) = self.reload()?;
        if x {
            self.source.replace_values(c.source);
        }
        Ok(x)
    }

    /// Get config from configuration by key, see [`ConfigKey`] for the key's pattern details.
    ///
    /// * `key` - Config Key.
    ///   Key examples:
    /// 1. `cfg.v1`
    /// 2. `cfg.v2[0]`
    /// 3. `cfg.v3[0][1]`
    /// 4. `cfg.v4.key`
    /// 5. `cfg.v5.arr[0]`
    #[inline]
    pub fn get<T: FromConfig>(&self, key: &str) -> Result<T, ConfigError> {
        CacheString::with_key(|cache| {
            let mut context = self.new_context(cache);
            context.parse_config(key, None)
        })
    }

    pub(crate) fn new_context<'a>(&'a self, cache: &'a mut CacheString) -> ConfigContext<'a> {
        ConfigContext::new(cache.new_key(), &self.source, &self.refs)
    }

    /// Get config from configuration by key, otherwise return default. See [`ConfigKey`] for the key's pattern details.
    ///
    /// * `key` - Config Key.
    /// * `def` - If config value is not found, then return def.
    #[inline]
    pub fn get_or<T: FromConfig>(&self, key: &str, def: T) -> Result<T, ConfigError> {
        Ok(self.get::<Option<T>>(key)?.unwrap_or(def))
    }

    /// Get config with predefined key, which is automatically derived by [FromConfig](macro@crate::FromConfig).
    #[inline]
    pub fn get_predefined<T: FromConfigWithPrefix>(&self) -> Result<T, ConfigError> {
        self.get(T::prefix())
    }

    /// Get source names, just for test.
    pub fn source_names(&self) -> Vec<&str> {
        self.loaders.iter().map(|l| l.name()).collect()
    }

    /// Create predefined sources builder, see [init](struct.PredefinedConfigurationBuilder.html#method.init) for details.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn with_predefined_builder() -> PredefinedConfigurationBuilder {
        PredefinedConfigurationBuilder {
            memory: HashSource::new("fixed:FromProgram/CommandLineArgs"),
            args: None,
            cargo: None,
            prefix: None,
            init: None,
        }
    }

    /// Create predefined configuration, see [init](struct.PredefinedConfigurationBuilder.html#method.init) for details.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn with_predefined() -> Result<Self, ConfigError> {
        Self::with_predefined_builder().init()
    }
}

/// Fluent builder for [`Configuration`].
///
/// Sources are registered in call order and earlier sources win, matching
/// [`Configuration`]'s normal precedence. Errors are deferred until
/// [`build`](ConfigurationBuilder::build), so a chain never needs a `mut`
/// binding or a `?` after every step.
///
/// # Example
/// ```rust
/// use cfg_rs::*;
///
/// #[derive(Debug, FromConfig)]
/// struct AppCfg {
///     port: u16,
/// }
///
/// let config = Configuration::builder()
///     .set("port", "8080")
///     .build()
///     .unwrap();
/// let app: AppCfg = config.get("").unwrap();
/// assert_eq!(app.port, 8080);
/// ```
#[allow(missing_debug_implementations)]
pub struct ConfigurationBuilder {
    config: Result<Configuration, ConfigError>,
    values: HashSource,
    has_values: bool,
}

impl ConfigurationBuilder {
    fn new() -> Self {
        Self {
            config: Ok(Configuration::new()),
            values: HashSource::new("builder"),
            has_values: false,
        }
    }

    fn flush_values(mut self) -> Self {
        if self.has_values {
            let values = core::mem::replace(&mut self.values, HashSource::new("builder"));
            self.has_values = false;
            self.config = self.config.and_then(|config| config.add_source(values));
        }
        self
    }

    fn apply_source<F>(self, f: F) -> Self
    where
        F: FnOnce(Configuration) -> Result<Configuration, ConfigError>,
    {
        let mut builder = self.flush_values();
        builder.config = builder.config.and_then(f);
        builder
    }

    /// Set one key-value pair.
    ///
    /// Consecutive `set`/`values` calls are collected into a single source, so
    /// they keep their relative order without consuming the source limit.
    pub fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, key: K, value: V) -> Self {
        self.values = self.values.set(key, value);
        self.has_values = true;
        self
    }

    /// Set several key-value pairs.
    pub fn values<I, K, V>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Borrow<str>,
        V: Into<ConfigValue<'static>>,
    {
        for (key, value) in values {
            self.values = self.values.set(key, value);
            self.has_values = true;
        }
        self
    }

    /// Register the process command-line arguments as a source.
    ///
    /// The default parser accepts `--KEY` and `--KEY=VALUE`. Register this
    /// source before files and environment variables to give command-line
    /// values the highest priority.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::builder()
    ///     .args()
    ///     .file("app.toml")
    ///     .build()
    ///     .unwrap();
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn args(self) -> Self {
        self.args_from(std::env::args_os().skip(1))
    }

    /// Register an explicit argument list with the default parser.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::builder()
    ///     .args_from(["--app.port=8080"])
    ///     .build()
    ///     .unwrap();
    /// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn args_from<I, S>(self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.source(source::args::ArgsSource::from_args(args))
    }

    /// Register an explicit argument list with a custom parser.
    ///
    /// See [`ArgsParser`](crate::ArgsParser) for the customization contract.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// struct KeyValue;
    ///
    /// impl ArgsParser for KeyValue {
    ///     fn parse(
    ///         &self,
    ///         args: &[String],
    ///         out: &mut source::ConfigSourceBuilder<'_>,
    ///     ) -> Result<(), ConfigError> {
    ///         for arg in args {
    ///             if let Some((key, value)) =
    ///                 arg.strip_prefix("--kv=").and_then(|value| value.split_once('='))
    ///             {
    ///                 out.set(key, value.to_owned());
    ///             }
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let config = Configuration::builder()
    ///     .args_with(KeyValue, ["--kv=app.port=8080"])
    ///     .build()
    ///     .unwrap();
    /// assert_eq!(config.get::<u16>("app.port").unwrap(), 8080);
    /// ```
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn args_with<P, I, S>(self, parser: P, args: I) -> Self
    where
        P: source::args::ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.source(source::args::ArgsSource::from_args_with(args, parser))
    }

    /// Register a required config file; the parser is chosen by extension.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn file<P: Into<PathBuf>>(self, path: P) -> Self {
        let path = path.into();
        self.apply_source(move |config| config.add_file(path, true))
    }

    /// Register an optional config file; a missing file is not an error.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn optional_file<P: Into<PathBuf>>(self, path: P) -> Self {
        let path = path.into();
        self.apply_source(move |config| config.add_file(path, false))
    }

    /// Register all environment variables with the given prefix.
    #[cfg(cfg_rs_std)]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn env(self, prefix: &str) -> Self {
        self.apply_source(move |config| config.add_source(PrefixEnvironment::new(prefix)))
    }

    /// Register a custom [`ConfigSource`].
    pub fn source<L: ConfigSource + 'static>(self, source: L) -> Self {
        self.apply_source(move |config| config.add_source(source))
    }

    /// Register the random value source. Requires the `rand` feature.
    #[cfg(feature = "rand")]
    #[cfg_attr(docsrs, doc(cfg(feature = "rand")))]
    pub fn random(self) -> Self {
        self.apply_source(|config| config.add_source(source::random::Random))
    }

    /// Finish the builder and return the resulting [`Configuration`].
    pub fn build(self) -> Result<Configuration, ConfigError> {
        self.flush_values().config
    }
}

/// Predefined Configuration Builder. See [init](struct.PredefinedConfigurationBuilder.html#method.init) for details.
#[allow(clippy::type_complexity, missing_debug_implementations)]
#[cfg(cfg_rs_std)]
pub struct PredefinedConfigurationBuilder {
    memory: HashSource,
    args: Option<source::args::ArgsSource>,
    cargo: Option<Cargo>,
    prefix: Option<String>,
    init: Option<Box<dyn FnOnce(&Configuration) -> Result<(), ConfigError> + 'static>>,
}

#[cfg(cfg_rs_std)]
impl PredefinedConfigurationBuilder {
    /// Set environment prefix, default value if `CFG`.
    /// By default, following environment variables will be loaded in to configuration.
    /// # Environment Variable Regex Pattern: `CFG_[0-9a-zA-Z]+`
    ///
    /// These are some predefined environment variables:
    /// * `CFG_ENV_PREFIX=CFG`
    /// * `CFG_APP_NAME=app`
    /// * `CFG_APP_DIR=`
    /// * `CFG_APP_PROFILE=`
    ///
    /// You can change `CFG` to other prefix by this method.
    pub fn set_prefix_env<K: ToString>(mut self, prefix: K) -> Self {
        self.prefix = Some(prefix.to_string());
        self
    }

    /// Set config file directory.
    #[cfg(cfg_rs_std)]
    pub fn set_dir<V: Into<PathBuf>>(self, path: V) -> Self {
        self.set("app.dir", path.into().display().to_string())
    }

    /// Set config file name.
    pub fn set_name<V: Into<String>>(self, name: V) -> Self {
        self.set("app.name", name.into())
    }

    /// Set config file profile.
    pub fn set_profile<V: Into<String>>(self, profile: V) -> Self {
        self.set("app.profile", profile.into())
    }

    /// Set config into configuration by programming, or from command line arguments.
    pub fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, key: K, value: V) -> Self {
        self.memory = self.memory.set(key, value);
        self
    }

    /// Register the process command-line arguments as a source.
    ///
    /// Arguments are registered after [`set`](PredefinedConfigurationBuilder::set)
    /// values and before environment variables and files, so explicit
    /// programmatic values still win while command-line arguments override the
    /// environment.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .args()
    ///     .init()
    ///     .unwrap();
    /// ```
    pub fn args(mut self) -> Self {
        self.args = Some(source::args::ArgsSource::from_process());
        self
    }

    /// Register an explicit argument list with the default parser.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .args_from(["--app.name=demo"])
    ///     .init()
    ///     .unwrap();
    /// assert_eq!(config.get::<String>("app.name").unwrap(), "demo");
    /// ```
    pub fn args_from<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.args = Some(source::args::ArgsSource::from_args(args));
        self
    }

    /// Register an explicit argument list with a custom parser.
    ///
    /// See [`ArgsParser`](crate::ArgsParser) for the customization contract.
    ///
    /// # Example
    ///
    /// ```rust
    /// use cfg_rs::*;
    ///
    /// let config = Configuration::with_predefined_builder()
    ///     .args_with(CliArgsParser, ["--app.name=demo"])
    ///     .init()
    ///     .unwrap();
    /// assert_eq!(config.get::<String>("app.name").unwrap(), "demo");
    /// ```
    pub fn args_with<P, I, S>(mut self, parser: P, args: I) -> Self
    where
        P: source::args::ArgsParser,
        I: IntoIterator<Item = S>,
        S: Into<std::ffi::OsString>,
    {
        self.args = Some(source::args::ArgsSource::from_args_with(args, parser));
        self
    }

    /// Set source from cargo build env. Macro [init_cargo_env](macro.init_cargo_env.html) will collect
    /// all `CARGO_PKG_*` env variables, and `CARGO_BIN_NAME` into configuration.
    ///
    /// ### Usage
    /// ```rust, no_run
    /// use cfg_rs::*;
    /// // Generate fn init_cargo_env().
    /// init_cargo_env!();
    /// let c = Configuration::with_predefined_builder()
    ///   .set_cargo_env(init_cargo_env())
    ///   .init()
    ///   .unwrap();
    /// ```
    pub fn set_cargo_env(mut self, cargo: Cargo) -> Self {
        self.cargo = Some(cargo);
        self
    }

    /// Set init func, which will be run after env source loaded.
    pub fn set_init<F: FnOnce(&Configuration) -> Result<(), ConfigError> + 'static>(
        mut self,
        f: F,
    ) -> Self {
        self.init = Some(Box::new(f));
        self
    }

    /// Initialize configuration by multiple predefined sources.
    ///
    /// ## Predefined Sources.
    ///
    /// 0. Cargo Package Env Variables (Must be explicitly set by [set_cargo_env](struct.PredefinedConfigurationBuilder.html#method.set_cargo_env)).
    /// 1. Customized by Programming.[^f_default]
    /// 2. Command-line Arguments, when enabled by [args](PredefinedConfigurationBuilder::args), [args_from](PredefinedConfigurationBuilder::args_from) or [args_with](PredefinedConfigurationBuilder::args_with).
    /// 3. Random Value (Auto enabled with feature `rand`).
    /// 4. Environment Variable with Prefix `CFG`, referto [set_prefix_env](struct.PredefinedConfigurationBuilder.html#method.set_prefix_env) for details.[^f_default]
    /// 5. Profiled File Source with Path, `${app.dir}/${app.name}-${app.profile}.EXT`. EXT: toml, json, yaml.[^f_file]
    /// 6. File Source with Path, `${app.dir}/${app.name}.EXT`. EXT: toml, json, yaml.[^f_file]
    /// 7. Customized Source Can be Registered by [Configuration::builder](struct.Configuration.html#method.builder).
    ///
    /// [^f_default]: Always be enabled.
    ///
    /// [^f_file]: See [Supported File Formats](index.html#supported-file-format) for details.
    ///
    /// ## Crate Feature
    ///
    /// * Feature `rand` to enable random value source.
    /// * Feature `toml` to enable toml supports.
    /// * Feature `yaml` to enable yaml supports.
    /// * Feature `json` to enable json supports.
    pub fn init(self) -> Result<Configuration, ConfigError> {
        let mut config = Configuration::new();

        // Layer 0, cargo dev envs.
        if let Some(cargo) = self.cargo {
            config = config.add_source(cargo)?;
        }

        // Layer 1, programming.
        config = config.add_source(self.memory)?;

        // Layer 2, command-line arguments.
        if let Some(args) = self.args {
            config = config.add_source(args)?;
        }

        let option: SourceOption = config.get_predefined()?;

        // Layer 3, random
        #[cfg(feature = "rand")]
        if option.random.enabled {
            config = config.add_source(source::random::Random)?;
        }

        // Layer 4, environment.
        let prefix = self
            .prefix
            .or_else(|| config.get::<Option<String>>("env.prefix").ok().flatten())
            .or_else(|| var("CFG_ENV_PREFIX").ok())
            .unwrap_or_else(|| "CFG".to_owned());
        config = config.add_source(PrefixEnvironment::new(&prefix))?;

        if let Some(init) = self.init {
            (init)(&config)?;
            cfg_log!(log::Level::Info, "Early initialization completed.");
        }

        // Layer 5, profile file.
        let app = config.get_predefined::<AppConfig>()?;
        let mut path = PathBuf::new();
        if let Some(d) = app.dir {
            path.push(d);
        };
        if let Some(profile) = &app.profile {
            let mut path = path.clone();
            path.push(format!("{}-{}", app.name, profile));
            config = register_files(config, &option, path, false)?;
        }

        // Layer 6, file.
        path.push(app.name);
        config = register_files(config, &option, path, false)?;

        cfg_log!(
            log::Level::Info,
            "Predefined configuration initialization completed."
        );
        Ok(config)
    }
}

#[cfg(cfg_rs_std)]
#[derive(Debug, FromConfig)]
#[config(prefix = "app", crate = "crate")]
struct AppConfig {
    #[config(default = "app")]
    name: String,
    dir: Option<String>,
    profile: Option<String>,
}

/// Manually register key value to [`Configuration`].
#[deprecated(
    since = "1.1.0",
    note = "use `Configuration::builder().values(...)` or `.set(...)` instead"
)]
#[allow(missing_debug_implementations)]
pub struct ManualSource(Configuration, HashSource);

#[allow(deprecated)]
impl ManualSource {
    /// Set config into configuration by programming, or from command line arguments.
    pub fn set<K: Borrow<str>, V: Into<ConfigValue<'static>>>(mut self, key: K, value: V) -> Self {
        self.0.source = self.0.source.set(key, value);
        self
    }

    /// Finish customized kv.
    pub fn finish(self) -> Result<Configuration, ConfigError> {
        self.0.add_source(self.1)
    }
}

#[cfg(test)]
mod tests;
