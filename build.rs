//! Build-mode selection.
//!
//! `cfg-rs` has two build modes, selected by Cargo features:
//!
//! * `std` (default): the full `std` surface, including files, environment
//!   variables, command-line arguments and the predefined stack.
//! * `no_std`: the `no_std` + `alloc` surface.
//!
//! The `no_std` mode is selected when the `no_std` feature is enabled **or**
//! when `std` is disabled, so `no_std` wins when both are on. That predicate is
//! computed here once, and the rest of the crate only tests `cfg_rs_std` /
//! `cfg_rs_no_std`.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(cfg_rs_std)");
    println!("cargo::rustc-check-cfg=cfg(cfg_rs_no_std)");

    let std_on = std::env::var_os("CARGO_FEATURE_STD").is_some();
    let no_std_on = std::env::var_os("CARGO_FEATURE_NO_STD").is_some();

    let std_build = std_on && !no_std_on;
    if std_build {
        println!("cargo::rustc-cfg=cfg_rs_std");
    } else {
        println!("cargo::rustc-cfg=cfg_rs_no_std");
    }

    // Fail early, before the `std`-only dependencies are compiled for a
    // bare-metal target, where their own "can't find crate `std`" error would
    // be the first thing the user sees. `src/lib.rs` carries a matching
    // `compile_error!` for tools that do not run build scripts.
    if !std_build {
        let offending: Vec<&str> = [
            ("CARGO_FEATURE_YAML", "yaml"),
            ("CARGO_FEATURE_INI", "ini"),
            ("CARGO_FEATURE_RAND", "rand"),
            ("CARGO_FEATURE_COARSETIME", "coarsetime"),
            ("CARGO_FEATURE_REGEX", "regex"),
        ]
        .into_iter()
        .filter(|(env, _)| std::env::var_os(env).is_some())
        .map(|(_, name)| name)
        .collect();

        if !offending.is_empty() {
            println!(
                "cargo::error=feature(s) {} require `std` and cannot be combined with `no_std`; \
                 remove `no_std` or those features (note: `--all-features` is not supported, \
                 use `--features full`)",
                offending.join(", ")
            );
        }
    }
}
