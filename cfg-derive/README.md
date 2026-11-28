# cfg_derive
[![Crates.io](https://img.shields.io/crates/v/cfg-derive?style=flat-square)](https://crates.io/crates/cfg-derive)
[![Crates.io](https://img.shields.io/crates/d/cfg-derive?style=flat-square)](https://crates.io/crates/cfg-derive)
[![Documentation](https://docs.rs/cfg-derive/badge.svg)](https://docs.rs/cfg-derive)
[![dependency status](https://deps.rs/repo/github/leptonyu/cfg-rs/status.svg)](https://deps.rs/crate/cfg-derive)
[![License](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](https://github.com/leptonyu/cfg-rs/blob/master/LICENSE-MIT)
[![Actions Status](https://github.com/leptonyu/cfg-rs/workflows/Rust/badge.svg)](https://github.com/leptonyu/cfg-rs/actions)


`cfg-derive` provides the derive macros [`FromConfig`] and [`ConfigUnwrap`] for
[cfg-rs](https://crates.io/crates/cfg-rs). Most users should depend on `cfg-rs`
and use the re-exported macros; this crate is an implementation detail.

## Attributes

`#[derive(FromConfig)]` understands these `#[config(...)]` attributes:

| Attribute | Purpose |
| --- | --- |
| `prefix = "app"` | Implement `FromConfigWithPrefix` and load from the `app` key |
| `name = "listen_port"` | Read the value from a different key |
| `default = ...` | Fall back when the key is missing |
| `as_type = "Wrapper"` | Parse through a wrapper and store the unwrapped value |
| `desc = "..."` | Attach a description for documentation tooling |
| `crate = "cfg"` | Override the path of the `cfg-rs` crate in generated code |
| `retired = "old"` | Report a removed key; the field must have type `()` |
| `renamed_from = "old.key"` | Read an old absolute key when the new key is absent |

`retired` also accepts a list of keys and the modifiers `level = "warn"` and
`message = "..."`. Its default level is `"error"`; `"allow"` only marks the key
as read. `renamed_from` is absolute and cannot be combined with `as_type`.

`#[validate(...)]` supports `range`, `length`, `bytes`, `not_empty`, `one_of`,
`size`, `regex` (with the opt-in `regex` feature), and `custom`, plus the
`message = "..."` and `show_value` modifiers. Struct-level validation accepts
`custom` and `custom_issues`; the latter receives a `&mut IssueSink<'_>` and can
report several issues.

See the [`FromConfig`](https://docs.rs/cfg-rs/latest/cfg_rs/derive.FromConfig.html)
documentation in `cfg-rs` for the complete attribute reference and runnable
examples.

## Version compatibility

`cfg-derive` 1.2 generates calls to strict-loading helpers that first appear in
`cfg-rs` 1.2, so **derive 1.2 requires cfg-rs 1.2 or newer**. `cfg-rs` pins the
matching derive version, so upgrading `cfg-rs` alone is enough; a consumer that
depends on `cfg-derive` directly must upgrade both crates together.

## License

MIT
