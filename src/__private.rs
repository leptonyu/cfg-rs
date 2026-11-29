//! Internal re-exports for exported macros and derive output.
//!
//! Macro output expands in the *user's* crate, where `alloc` is not
//! necessarily in scope (a `#![no_std]` crate does not get `format!`,
//! `vec!` or `to_string` from its prelude). Exported macros and generated
//! code therefore name these items through `$crate::__private` /
//! `#crate_path::__private`.
#![doc(hidden)]

pub use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec,
    vec::Vec,
};

// Generated `#[validate(regex = "...")]` code names the regex crate through
// this re-export, so callers do not need `regex` as a direct dependency.
#[cfg(feature = "regex")]
pub use regex;
