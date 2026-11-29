use crate::key::CacheString;
use crate::macros::cfg_log;
use crate::sys::{Arc, Mutex};
use crate::*;
use alloc::string::String;

/// [`RefValue`] means reference of value or refreshable value,
/// it holds a value which can be updated when [`Configuration`] is refreshed.
///
/// It implements [`FromConfig`], user can use it in auto deriving config objects.
///
/// But it is not supporting **recursively** usage, following example will cause runtime error:
/// ```rust,ignore
/// #[derive(FromConfig)]
/// struct A {
///   ref_b: RefValue<B>,
/// }
/// #[derive(FromConfig)]
/// struct B {
///   ref_c: RefValue<u8>,
/// }
/// ```
///
/// `RefValue` can be read from multiple threads, but registration/refresh is expected
/// to happen on a single thread (see `Refresher`).
#[allow(missing_debug_implementations)]
pub struct RefValue<T>(Arc<Mutex<T>>, String);

impl<T> Clone for RefValue<T> {
    fn clone(&self) -> Self {
        RefValue(self.0.clone(), self.1.clone())
    }
}

impl<T> RefValue<T> {
    fn new(k: String, v: T) -> Self {
        Self(Arc::new(Mutex::new(v)), k)
    }

    fn set(&self, v: T) -> Result<(), ConfigError> {
        *self.0.lock_c()? = v;
        Ok(())
    }

    /// Use referenced value, be careful with lock.
    pub fn with<F: FnOnce(&T) -> R, R>(&self, f: F) -> Result<R, ConfigError> {
        let g = self.0.lock_c()?;
        Ok((f)(&*g))
    }
}
impl<T: Clone> RefValue<T> {
    /// Get cloned value.
    pub fn get(&self) -> Result<T, ConfigError> {
        self.with(|v| v.clone())
    }
}

impl<T: FromConfig + Send + 'static> FromConfig for RefValue<T> {
    fn from_config(
        context: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError> {
        context.enter_ref_value()?;
        let v = do_from_config(context, value);
        context.leave_ref_value();
        if v.is_ok() {
            cfg_log!(
                log::Level::Debug,
                "RefValue {} registered!",
                context.current_key()
            );
        }
        v
    }
}

#[inline]
fn do_from_config<T: FromConfig + Send + 'static>(
    context: &mut ConfigContext<'_>,
    value: Option<ConfigValue<'_>>,
) -> Result<RefValue<T>, ConfigError> {
    // Re-parsing on refresh needs the canonical key; diagnostics use the
    // original spelling.
    let key = String::from(context.current_key_str());
    let _display = context.current_key();
    let policy = context.strict_policy();
    let separators = context.separator_equivalence();
    let v = RefValue::new(key.clone(), T::from_config(context, value)?);
    let registered = v.clone();
    context.as_refresher().push(move |source, refs| {
        cfg_log!(log::Level::Debug, "RefValue {} refreshing...", &_display);
        CacheString::with_key(|cache| {
            let mut context = ConfigContext::new(cache.new_key(), source, refs)
                .with_policy(policy.as_ref())
                .with_separator_equivalence(separators);
            registered.set(context.parse_config(&key, None)?)
        })
    })?;
    Ok(v)
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use std::sync::Arc;

    use crate::configuration::HashSource;
    use crate::err::ConfigLock;
    use crate::sys::Mutex;
    use crate::{
        source::{ConfigSource, ConfigSourceBuilder},
        *,
    };

    #[derive(FromConfig)]
    #[config(crate = "crate")]
    struct A {
        _ref_b: RefValue<B>,
    }
    #[derive(FromConfig)]
    #[config(crate = "crate")]
    struct B {
        _ref_c: RefValue<u8>,
    }

    macro_rules! should_err {
        ($v:ident) => {
            assert_eq!(true, $v.is_err());
            match $v.err().unwrap() {
                ConfigError::RefValueRecursiveError => {}
                e => {
                    println!("{:?}", e);
                    assert_eq!(true, false)
                }
            }
        };
    }

    #[test]
    fn recursive_test() {
        let config = Configuration::new();
        let v = config.get::<A>("hello");
        should_err!(v);
        let v = config.get::<RefValue<B>>("hello");
        should_err!(v);
        let v = config.get::<RefValue<RefValue<u8>>>("hello");
        should_err!(v);
    }

    struct R(Arc<Mutex<(u64, bool)>>);

    impl ConfigSource for R {
        fn name(&self) -> &str {
            "r"
        }

        fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            builder.set("hello", self.0.lock_c()?.0);
            Ok(())
        }

        fn allow_refresh(&self) -> bool {
            true
        }

        fn refreshable(&self) -> Result<bool, ConfigError> {
            let mut g = self.0.lock_c()?;
            let flag = g.1;
            g.1 = false;
            Ok(flag)
        }
    }

    impl R {
        fn set(&self, v: u64) {
            *self.0.lock_c().unwrap() = (v, true);
        }

        fn get(&self) -> u64 {
            self.0.lock_c().unwrap().0
        }
    }

    macro_rules! should_eq {
        ($config:ident: $r:ident. $v:ident = $i:ident) => {
            $r.set($i);
            assert_eq!(true, $config.refresh_ref().unwrap());
            assert_eq!(false, $config.refresh_ref().unwrap());
            assert_eq!($i, $v.get().unwrap());
            assert_eq!(0, $config.get::<u64>("hello").unwrap());
        };
    }

    #[test]
    fn refresh_test() {
        let r = R(Arc::new(Mutex::new((0, true))));
        assert_eq!("r", r.name());
        let config = Configuration::builder()
            .source(R(r.0.clone()))
            .build()
            .unwrap();
        let v = config.get::<RefValue<u64>>("hello").unwrap();

        for i in 0..1000 {
            should_eq!(config: r.v = i);
        }
    }

    macro_rules! should_eq_mut {
        ($config:ident: $r:ident. $v:ident = $i:ident) => {
            $r.set($i);
            assert_eq!(true, $config.refresh().unwrap());
            assert_eq!(false, $config.refresh().unwrap());
            assert_eq!($i, $v.get().unwrap());
            assert_eq!($i, $config.get::<u64>("hello").unwrap());
        };
    }
    #[test]
    fn refresh_mut_test() {
        let r = R(Arc::new(Mutex::new((0, true))));
        assert_eq!("r", r.name());
        let mut config = Configuration::builder()
            .source(R(r.0.clone()))
            .build()
            .unwrap();
        let v = config.get::<RefValue<u64>>("hello").unwrap();

        for i in 0..1000 {
            should_eq_mut!(config: r.v = i);
        }
    }

    macro_rules! should_eq_2 {
        ($config:ident: $r:ident.$s:ident. $v:ident = $i:ident) => {
            $s.set($i);
            assert_eq!(true, $config.refresh().unwrap());
            assert_eq!(false, $config.refresh().unwrap());
            assert_eq!($r.get(), $v.get().unwrap());
            $r.set($i);
            assert_eq!($i, $r.get());
            assert_ne!($r.get(), $v.get().unwrap());
            assert_eq!(true, $config.refresh().unwrap());
            assert_eq!(false, $config.refresh().unwrap());
            assert_eq!($i, $v.get().unwrap());
            assert_eq!($i, $config.get::<u64>("hello").unwrap());
        };
    }

    #[test]
    fn multiple_source_refresh_test() {
        let a = HashSource::new("name");
        let r = R(Arc::new(Mutex::new((0, true))));
        let s = R(Arc::new(Mutex::new((0, true))));
        assert_eq!("r", r.name());
        let mut config = Configuration::builder()
            .source(a)
            .source(R(r.0.clone()))
            .source(R(s.0.clone()))
            .build()
            .unwrap();
        let v = config.get::<RefValue<u64>>("hello").unwrap();

        for i in 1..1000 {
            should_eq_2!(config: r.s.v = i);
        }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;
    use crate::Configuration;

    #[test]
    fn cloned_ref_values_share_the_underlying_value() {
        let config = Configuration::builder().set("k", "5").build().unwrap();
        let value = config.get::<RefValue<u8>>("k").unwrap();
        let clone = value.clone();

        assert_eq!(value.get().unwrap(), 5);
        assert_eq!(clone.get().unwrap(), 5);
        assert_eq!(value.with(|v| *v + 1).unwrap(), 6);
    }

    #[test]
    fn refresher_rejects_more_values_than_the_limit() {
        let config = Configuration::builder().set("k", "1").build().unwrap();

        for _ in 0..1024 {
            let value = config.get::<RefValue<u8>>("k").unwrap();
            assert_eq!(value.get().unwrap(), 1);
        }

        match config.get::<RefValue<u8>>("k") {
            Err(ConfigError::TooManyInstances(1024)) => {}
            Ok(_) => panic!("expected too many ref values"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
    }
}
