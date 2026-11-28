#!/bin/bash

set -e

cargo version
cargo build --verbose

cargo clippy --all-targets --features full -- -D warnings

cargo test --verbose --workspace
cargo test --verbose --workspace --features full
cargo test --verbose --workspace --lib ## Default feature (std)
cargo test --verbose --workspace --lib --no-default-features
cargo test --verbose --workspace --lib --no-default-features --features=toml
cargo test --verbose --workspace --lib --no-default-features --features=yaml
cargo test --verbose --workspace --lib --no-default-features --features=rand

# no_std: the switch wins over the default `std` feature.
cargo check --features no_std
cargo check --features no_std,toml
cargo check --features no_std,json
cargo check --features no_std,log
cargo check --features no_std,toml,json,log
# The classic `default-features = false` idiom must also select no_std.
cargo check --no-default-features --features toml
# Unit tests exercise the no_std code paths (per-call caches, BTreeMap, spin).
cargo test --lib --features no_std,toml,json
# Fixture crate: a real `#![no_std]` crate using the public API and macros.
cargo build --manifest-path no_std/Cargo.toml

# Invalid combinations fail with an actionable message instead of a broken build.
if cargo check --features no_std,yaml 2>&1 | grep -q 'cannot be combined with `no_std`'; then
  :
else
  echo "expected no_std + yaml to be rejected" >&2
  exit 1
fi
if cargo check --all-features 2>&1 | grep -q '`--all-features` is not supported'; then
  :
else
  echo "expected --all-features to be rejected" >&2
  exit 1
fi

cargo run --example simple --features full
cargo run --example test_suit
cargo run --example salak
cargo run --example thread_pool
cargo run --example logger --features full
cargo run --example refresh
cargo run --example watch --features yaml
cargo run --example profile --features toml
cargo run --example validate --features regex
cargo run --example cli --features toml -- --port=9090 --max-connections=8 --verbose --name=cli-demo
