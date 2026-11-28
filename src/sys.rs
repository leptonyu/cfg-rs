//! Build-mode shims.
//!
//! This is the only module that switches between the `std` and `no_std`
//! implementations. Everything else in the crate imports from here, so the
//! mode predicate is audited in one place (see `build.rs`).

// `spin` is only used by the `no_std` backend; reference the crate in `std`
// builds too so cargo's unused-dependency lint stays quiet.
#[cfg(cfg_rs_std)]
use spin as _;

#[cfg(cfg_rs_std)]
pub(crate) use std::sync::{Mutex, MutexGuard};

#[cfg(cfg_rs_no_std)]
pub(crate) use spin::{Mutex, MutexGuard};

#[cfg(cfg_rs_std)]
pub(crate) use std::collections::{HashMap, HashSet};

#[cfg(cfg_rs_no_std)]
pub(crate) use alloc::collections::{BTreeMap as HashMap, BTreeSet as HashSet};

#[cfg(cfg_rs_std)]
pub(crate) use std::cell::RefCell;

pub(crate) use alloc::sync::Arc;
