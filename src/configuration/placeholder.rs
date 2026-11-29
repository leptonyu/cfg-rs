//! `${key}` and `${key:fallback}` expansion.
//!
//! Expansion runs while a value is parsed, so it lives beside [`ConfigContext`]
//! but owns its scratch buffer and recursion guard.
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[cfg(cfg_rs_std)]
use crate::sys::RefCell;

use crate::{
    ConfigError, ConfigValue, impl_cache,
    key::{CacheString, canonical},
    sys::HashSet,
};

use super::ConfigContext;

/// Scratch buffer for one placeholder expansion.
pub(crate) struct CacheValue {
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
    pub(crate) fn parse_placeholder(
        &self,
        val: &str,
        history: &mut HashSet<String>,
    ) -> Result<(bool, Option<ConfigValue<'a>>), ConfigError> {
        if !val
            .as_bytes()
            .iter()
            .any(|&b| b == b'$' || b == b'\\' || b == b'}')
        {
            return Ok((true, None));
        }
        let source = self.source;
        let refs = self.refs;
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
                                self.current_key(),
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
                                self.current_key(),
                                val.to_owned(),
                            ));
                        }
                        cv.buf.push_str(&value[..pos]);
                        cv.buf.push_str(&value[pos_1..=pos_1]);
                        value = &value[pos + 2..];
                    }
                    "}" => {
                        let last = cv.stack.pop().ok_or_else(|| {
                            ConfigError::ConfigParseError(self.current_key(), val.to_owned())
                        })?;

                        cv.buf.push_str(&value[..pos]);
                        let v = &(cv.buf.as_str())[last..];
                        let (key, def) = match v.find(':') {
                            Some(pos) => (&v[..pos], Some(&v[pos + 1..])),
                            _ => (v, None),
                        };
                        // Cycle detection follows the configured matching mode.
                        let canonical_key = if self.separator_equivalence {
                            canonical(key).into_owned()
                        } else {
                            key.to_owned()
                        };
                        if !history.insert(canonical_key.clone()) {
                            return Err(ConfigError::ConfigRecursiveError(self.current_key()));
                        }
                        let v = match CacheString::with_key_place(|cache| {
                            ConfigContext {
                                key: cache.new_key(),
                                source,
                                refs,
                                ref_value_flag: false,
                                policy: self.policy,
                                sink: self.sink,
                                warnings: self.warnings,
                                reads: self.reads,
                                default: None,
                                separator_equivalence: self.separator_equivalence,
                            }
                            .do_parse_config::<String, &str>(key, None, history)
                        }) {
                            Err(ConfigError::ConfigNotFound(v)) => match def {
                                Some(v) => v.to_owned(),
                                _ => return Err(ConfigError::ConfigRecursiveNotFound(v)),
                            },
                            ret => ret?,
                        };
                        history.remove(&canonical_key);
                        cv.buf.truncate(last);
                        cv.buf.push_str(&v);
                        value = &value[pos + 1..];
                    }
                    _ => {
                        return Err(ConfigError::ConfigRecursiveError(self.current_key()));
                    }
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
                self.current_key(),
                val.to_owned(),
            ))
        })
    }
}
