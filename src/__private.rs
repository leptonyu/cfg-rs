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

/// Lowercase a value only when it actually contains uppercase or non-ASCII
/// bytes.
///
/// Bool and `impl_enum!` parsing is case-insensitive. Lowercasing every value
/// allocates; the common case (already-lowercase ASCII) can borrow the input.
pub fn lowercase_if_needed(value: &str) -> alloc::borrow::Cow<'_, str> {
    if value
        .bytes()
        .any(|b| !b.is_ascii() || b.is_ascii_uppercase())
    {
        alloc::borrow::Cow::Owned(value.to_lowercase())
    } else {
        alloc::borrow::Cow::Borrowed(value)
    }
}

// Generated `#[validate(regex = "...")]` code names the regex crate through
// this re-export, so callers do not need `regex` as a direct dependency.
#[cfg(feature = "regex")]
pub use regex;

/// Find the first key produced by `left` that also appears in `right`.
///
/// `right` is cloned for each probe, so callers pass cheap, allocation-free
/// iterators. Generated `#[config(embed)]` conflict checks use this to compare
/// the parent's keys with an embedded type's keys, and two embedded types with
/// each other.
#[doc(hidden)]
pub fn duplicate_key<'a>(
    left: impl Iterator<Item = &'a str>,
    right: impl Iterator<Item = &'a str> + Clone,
) -> Option<&'a str> {
    left.into_iter()
        .find(|key| right.clone().into_iter().any(|other| other == *key))
}
