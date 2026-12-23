//! Auto derive `FromConfig` and `ConfigUnwrap`.
//!
//! This crate implements the derive macros re-exported by
//! [`cfg-rs`](https://crates.io/crates/cfg-rs). Depend on `cfg-rs` and use the
//! re-exported macros; the full attribute reference and runnable examples live
//! in the [`FromConfig`](https://docs.rs/cfg-rs/latest/cfg_rs/derive.FromConfig.html)
//! documentation there.
//!
//! The derive generates calls to runtime helpers, so the `cfg-derive` version
//! must match the `cfg-rs` version. `cfg-rs` pins the matching derive version,
//! so a consumer only needs to upgrade both crates together when depending on
//! `cfg-derive` directly.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(
    anonymous_parameters,
    missing_copy_implementations,
    missing_debug_implementations,
    missing_docs,
    nonstandard_style,
    rust_2018_idioms,
    single_use_lifetimes,
    trivial_casts,
    trivial_numeric_casts,
    unreachable_pub,
    unused_extern_crates,
    unused_qualifications,
    variant_size_differences
)]
use quote::{
    __private::{Span, TokenStream},
    quote,
};
use std::collections::BTreeMap;
mod patch;
use patch::build_patch_deep;
use syn::meta::ParseNestedMeta;
use syn::parse::ParseStream;
use syn::spanned::Spanned;
use syn::*;

/// Derive `FromConfig` for a struct.
///
/// The generated implementation reads the struct's keys from the current
/// configuration context, applies `#[validate(...)]` rules, and reports strict
/// mode findings through the context helpers added in `cfg-rs` 1.2.
///
/// The attribute reference and examples are in the
/// [`cfg-rs` `FromConfig`](https://docs.rs/cfg-rs/latest/cfg_rs/derive.FromConfig.html)
/// documentation.
#[proc_macro_derive(FromConfig, attributes(config, validate))]
pub fn derive_config(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input: DeriveInput = parse_macro_input!(input as DeriveInput);
    let name = input.ident.clone();
    let body = match input.data {
        Data::Struct(data) => derive_config_struct(&name, input.attrs, data),
        _ => Err(Error::new_spanned(name, "Only support struct")),
    };
    let body = match body {
        Ok(tokens) => tokens,
        Err(err) => err.to_compile_error(),
    };
    proc_macro::TokenStream::from(body)
}

fn derive_config_struct(
    name: &Ident,
    attrs: Vec<Attribute>,
    data: DataStruct,
) -> Result<TokenStream> {
    // Resolve cfg-rs crate path without relying on proc_macro_crate.
    // Default to ::cfg_rs, allow override via #[config(crate = "your_crate_name")]
    let mut cfg_crate_path = quote!(::cfg_rs);

    let struct_info = derive_struct_info(attrs, &mut cfg_crate_path)?;
    let prefix = match struct_info.prefix {
        Some(ref p) => quote! {
            #[automatically_derived]
            impl #cfg_crate_path::FromConfigWithPrefix for #name {
                fn prefix() -> &'static str {
                    #p
                }
            }
        },
        None => quote! {},
    };
    let struct_checks = build_struct_validate_block(&struct_info.validates, &cfg_crate_path);
    let has_struct_checks = !struct_info.validates.is_empty();
    let shape_check = build_struct_shape_check();

    if let Fields::Unnamed(fields) = &data.fields {
        return derive_newtype_config(
            name,
            fields,
            &cfg_crate_path,
            &prefix,
            &struct_checks,
            has_struct_checks,
        );
    }

    let fields = derive_config_fields(data)?;
    let own_keys = declared_keys(&fields);
    let embeds: Vec<&FieldInfo> = fields.iter().filter(|field| field.embed).collect();
    let embed_conflicts = build_embed_conflict_checks(name, &own_keys, &embeds, &cfg_crate_path);
    let flattened_keys = build_flattened_keys(&embeds, &cfg_crate_path);
    let patch_deep = build_patch_deep(&fields, &cfg_crate_path);
    #[cfg(feature = "regex")]
    let regex_map = {
        use quote::ToTokens;
        let mut map: BTreeMap<String, Ident> = BTreeMap::new();
        let mut idx = 0usize;
        for field in &fields {
            for rule in &field.validates {
                if let ValidateRule::Regex { pattern, .. } = rule {
                    let key = pattern.to_token_stream().to_string();
                    map.entry(key).or_insert_with(|| {
                        let ident = quote::format_ident!("__CFG_REGEX_{}", idx);
                        idx += 1;
                        ident
                    });
                }
            }
        }
        map
    };
    #[cfg(not(feature = "regex"))]
    let regex_map: BTreeMap<String, Ident> = BTreeMap::new();

    let regex_cache_decl = if regex_map.is_empty() {
        quote! {}
    } else {
        let decls = regex_map.values().map(|ident| {
            quote! {
                static #ident: ::std::sync::OnceLock<
                    ::core::result::Result<
                        #cfg_crate_path::__private::regex::Regex,
                        ::std::string::String,
                    >
                > = ::std::sync::OnceLock::new();
            }
        });
        quote! { #(#decls)* }
    };

    let parse_fields: Vec<TokenStream> = fields
        .iter()
        .filter(|f| f.retired.is_none())
        .map(|f| build_parse_and_validate(f, &cfg_crate_path, &regex_map))
        .collect();
    let retired_checks = build_retired_checks(&fields);
    let has_retired = fields.iter().any(|f| f.retired.is_some());
    let retired_decl = if has_retired {
        quote! { let mut __cfg_retired_ok = true; }
    } else {
        quote! {}
    };
    // A retired key found at `error` level decides the outcome before the value
    // is built, so a failed load does not construct and drop the struct.
    let retired_abort = if has_retired {
        quote! {
            if !__cfg_retired_ok {
                return ::core::result::Result::Err(context.reported());
            }
        }
    } else {
        quote! {}
    };
    let field_inits: Vec<TokenStream> = fields
        .iter()
        .map(|field| {
            let name = &field.name;
            if field.retired.is_some() {
                quote! { #name: () }
            } else {
                quote! { #name }
            }
        })
        .collect();
    let some_fields: Vec<TokenStream> = fields
        .iter()
        .filter(|field| field.retired.is_none())
        .map(|field| {
            let name = &field.name;
            quote! { ::core::option::Option::Some(#name) }
        })
        .collect();
    let normal: Vec<&Ident> = fields
        .iter()
        .filter(|field| field.retired.is_none())
        .map(|field| &field.name)
        .collect();
    let (failed_decl, finish) = if has_struct_checks {
        (
            quote! { let mut __cfg_struct_failed = false; },
            quote! {
                if __cfg_struct_failed {
                    ::core::result::Result::Err(context.reported())
                } else {
                    ::core::result::Result::Ok(__cfg_value)
                }
            },
        )
    } else {
        (
            quote! {},
            quote! { ::core::result::Result::Ok(__cfg_value) },
        )
    };

    Ok(quote! {
        #[automatically_derived]
        impl #cfg_crate_path::FromConfig for #name {
            const FIELD_KEYS: &'static [&'static str] = &[#(#own_keys),*];

            #flattened_keys
            #patch_deep

            fn from_config(
                context: &mut #cfg_crate_path::ConfigContext<'_>,
                value: ::core::option::Option<#cfg_crate_path::ConfigValue<'_>>,
            ) -> ::core::result::Result<Self, #cfg_crate_path::ConfigError> {
                #regex_cache_decl
                #shape_check
                #embed_conflicts
                #(#parse_fields)*
                #retired_decl
                #retired_checks
                if let (#(#some_fields,)*) = (#(#normal,)*) {
                    #retired_abort
                    let __cfg_value = Self {
                        #(#field_inits,)*
                    };
                    #failed_decl
                    #struct_checks
                    #finish
                } else {
                    ::core::result::Result::Err(context.reported())
                }
            }
        }

        #prefix
    })
}

/// The keys a struct declares at its own level.
///
/// Embedded fields contribute no key here (their own keys are flattened in by
/// `build_embed_conflict_checks` and `build_flattened_keys`); retired fields
/// contribute every retired alias.
fn declared_keys(fields: &[FieldInfo]) -> Vec<LitStr> {
    let mut keys = Vec::new();
    for field in fields {
        if field.embed {
            continue;
        }
        match &field.retired {
            Some(retired) => {
                keys.extend(
                    retired
                        .keys
                        .iter()
                        .map(|key| LitStr::new(key, Span::call_site())),
                );
            }
            None => keys.push(LitStr::new(&field.ren, Span::call_site())),
        }
    }
    keys
}

/// Reject two fields that claim the same key at one level.
///
/// The check compares the parent's own keys with each embedded type's flattened
/// keys and every pair of embedded types with each other. It runs before any
/// value is read, so a duplicate definition never silently wins; the error
/// names the key and both types. `FromConfig::flattened_keys` makes this
/// allocation-free.
fn build_embed_conflict_checks(
    name: &Ident,
    own_keys: &[LitStr],
    embeds: &[&FieldInfo],
    crate_path: &TokenStream,
) -> TokenStream {
    if embeds.is_empty() {
        return quote! {};
    }
    let mut checks = Vec::new();
    for field in embeds {
        let ty = &field.ty;
        checks.push(quote! {
            if let ::core::option::Option::Some(__cfg_key) =
                #crate_path::__private::duplicate_key(
                    __CFG_OWN_KEYS.iter().copied(),
                    <#ty as #crate_path::FromConfig>::flattened_keys(),
                )
            {
                return ::core::result::Result::Err(context.embed_key_conflict(
                    __cfg_key,
                    stringify!(#name),
                    stringify!(#ty),
                ));
            }
        });
    }
    for (index, left) in embeds.iter().enumerate() {
        for right in embeds.iter().skip(index + 1) {
            let left_ty = &left.ty;
            let right_ty = &right.ty;
            checks.push(quote! {
                if let ::core::option::Option::Some(__cfg_key) =
                    #crate_path::__private::duplicate_key(
                        <#left_ty as #crate_path::FromConfig>::flattened_keys(),
                        <#right_ty as #crate_path::FromConfig>::flattened_keys(),
                    )
                {
                    return ::core::result::Result::Err(context.embed_key_conflict(
                        __cfg_key,
                        stringify!(#left_ty),
                        stringify!(#right_ty),
                    ));
                }
            });
        }
    }
    // The key sets are static per type, so the conflict scan only has to run
    // once per process. A relaxed flag is enough: a racing thread may repeat
    // the scan and reach the same result.
    quote! {
        {
            const __CFG_OWN_KEYS: &[&str] = &[#(#own_keys),*];
            static __CFG_EMBED_KEYS_CHECKED: ::core::sync::atomic::AtomicBool =
                ::core::sync::atomic::AtomicBool::new(false);
            if !__CFG_EMBED_KEYS_CHECKED
                .load(::core::sync::atomic::Ordering::Relaxed)
            {
                #(#checks)*
                __CFG_EMBED_KEYS_CHECKED.store(true, ::core::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

/// Flatten the embedded types' keys into this type's iterator.
///
/// Only emitted when the struct embeds another type; otherwise the trait default
/// (this type's own `FIELD_KEYS`) is used, so structs without embeds have no
/// extra code.
fn build_flattened_keys(embeds: &[&FieldInfo], crate_path: &TokenStream) -> TokenStream {
    if embeds.is_empty() {
        return quote! {};
    }
    let mut iter = quote! { Self::FIELD_KEYS.iter().copied() };
    for field in embeds {
        let ty = &field.ty;
        iter = quote! {
            #iter.chain(<#ty as #crate_path::FromConfig>::flattened_keys())
        };
    }
    quote! {
        fn flattened_keys() -> impl ::core::iter::Iterator<Item = &'static str>
            + ::core::clone::Clone
        {
            #iter
        }
    }
}

fn derive_newtype_config(
    name: &Ident,
    fields: &FieldsUnnamed,
    crate_path: &TokenStream,
    prefix: &TokenStream,
    struct_checks: &TokenStream,
    has_struct_checks: bool,
) -> Result<TokenStream> {
    if fields.unnamed.len() != 1 {
        return Err(Error::new_spanned(
            fields,
            "Only support named body or single-field tuple structs",
        ));
    }
    let field = fields.unnamed.first().expect("length checked");
    for attr in &field.attrs {
        if attr.path().is_ident("config") || attr.path().is_ident("validate") {
            return Err(Error::new(
                attr.span(),
                "Tuple struct fields cannot use config or validate attributes",
            ));
        }
    }
    let ty = &field.ty;
    let (failed_decl, finish) = if has_struct_checks {
        (
            quote! { let mut __cfg_struct_failed = false; },
            quote! {
                if __cfg_struct_failed {
                    ::core::result::Result::Err(context.reported())
                } else {
                    ::core::result::Result::Ok(__cfg_value)
                }
            },
        )
    } else {
        (
            quote! {},
            quote! { ::core::result::Result::Ok(__cfg_value) },
        )
    };
    Ok(quote! {
        #[automatically_derived]
        impl #crate_path::FromConfig for #name {
            fn patch_deep(path: &str) -> bool {
                <#ty as #crate_path::FromConfig>::patch_deep(path)
            }

            fn from_config(
                context: &mut #crate_path::ConfigContext<'_>,
                value: ::core::option::Option<#crate_path::ConfigValue<'_>>,
            ) -> ::core::result::Result<Self, #crate_path::ConfigError> {
                let value = <#ty as #crate_path::FromConfig>::from_config(context, value)?;
                let __cfg_value = Self(value);
                #failed_decl
                #struct_checks
                #finish
            }
        }

        #prefix
    })
}

struct StructInfo {
    prefix: Option<String>,
    validates: Vec<ValidateRule>,
}

fn derive_struct_info(attrs: Vec<Attribute>, crate_path: &mut TokenStream) -> Result<StructInfo> {
    let mut info = StructInfo {
        prefix: None,
        validates: Vec::new(),
    };
    for attr in attrs {
        if attr.path().is_ident("config") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("prefix") {
                    let value = meta.value()?;
                    let s: LitStr = value.parse()?;
                    info.prefix = Some(s.value());
                    Ok(())
                } else if meta.path.is_ident("crate") {
                    let value = meta.value()?;
                    let s: LitStr = value.parse()?;
                    let ident = Ident::new(&s.value(), s.span());
                    *crate_path = quote!(#ident);
                    Ok(())
                } else {
                    Err(meta.error("Only support prefix/crate"))
                }
            })?;
        } else if attr.path().is_ident("validate") {
            let span = attr.span();
            let rules = parse_validate_rules(attr)?;
            if rules.iter().any(|rule| {
                !matches!(
                    rule,
                    ValidateRule::Custom { .. } | ValidateRule::CustomIssues { .. }
                )
            }) {
                return Err(Error::new(
                    span,
                    "Only custom/custom_issues validation is supported on structs",
                ));
            }
            info.validates.extend(rules);
        }
    }
    Ok(info)
}

struct FieldInfo {
    name: Ident,
    def: Option<String>,
    ren: String,
    desc: Option<String>,
    ty: Type,
    as_type: Option<Type>,
    validates: Vec<ValidateRule>,
    retired: Option<RetiredInfo>,
    renamed_from: Option<String>,
    /// `#[config(embed)]`: parse the field type at the parent's key instead of
    /// under a child key.
    embed: bool,
    /// `#[config(merge = "deep")]`: a patch merges this field recursively.
    deep_merge: bool,
    /// `#[config(name = "...")]` was written.
    name_attr: bool,
}

struct RetiredInfo {
    keys: Vec<String>,
    message: Option<String>,
    level: Option<String>,
}

fn derive_config_fields(data: DataStruct) -> Result<Vec<FieldInfo>> {
    if let Fields::Named(fields) = data.fields {
        let mut fs = vec![];
        for field in fields.named {
            fs.push(derive_config_field(field)?);
        }
        return Ok(fs);
    }
    Err(Error::new_spanned(data.fields, "Only support named body"))
}

fn derive_config_field(field: Field) -> Result<FieldInfo> {
    let name = field.ident.expect("Not possible");
    let mut f = FieldInfo {
        ren: name.to_string(),
        name,
        def: None,
        desc: None,
        ty: field.ty.clone(),
        as_type: None,
        validates: vec![],
        retired: None,
        renamed_from: None,
        embed: false,
        deep_merge: false,
        name_attr: false,
    };
    derive_config_field_attr(&mut f, field.attrs)?;
    validate_field_info(&f)?;
    Ok(f)
}

fn validate_field_info(field: &FieldInfo) -> Result<()> {
    if field.embed {
        if field.def.is_some()
            || field.as_type.is_some()
            || field.renamed_from.is_some()
            || field.retired.is_some()
            || field.deep_merge
        {
            return Err(Error::new(
                field.name.span(),
                "embed cannot be combined with default, as_type, renamed_from, retired, or merge",
            ));
        }
        if !field.validates.is_empty() {
            return Err(Error::new(
                field.name.span(),
                "embed fields cannot use validate; put the rules inside the embedded type",
            ));
        }
        if field.name_attr {
            return Err(Error::new(
                field.name.span(),
                "embed fields cannot use name; the field has no key of its own",
            ));
        }
        if option_inner(&field.ty).is_some() {
            return Err(Error::new(
                field.ty.span(),
                "embed fields cannot be Option<...>; each embedded field keeps its own fallback",
            ));
        }
    }
    if let Some(retired) = &field.retired {
        if field.renamed_from.is_some() {
            return Err(Error::new(
                field.name.span(),
                "retired and renamed_from are mutually exclusive",
            ));
        }
        if field.def.is_some() || field.as_type.is_some() || !field.validates.is_empty() {
            return Err(Error::new(
                field.name.span(),
                "retired fields cannot use default, as_type, or validate attributes",
            ));
        }
        if field.deep_merge {
            return Err(Error::new(
                field.name.span(),
                "retired fields cannot use the merge attribute",
            ));
        }
        if !matches!(&field.ty, Type::Tuple(tuple) if tuple.elems.is_empty()) {
            return Err(Error::new(
                field.ty.span(),
                "retired fields must have type ()",
            ));
        }
        if let Some(level) = &retired.level {
            if !matches!(level.as_str(), "error" | "deny" | "warn" | "allow") {
                return Err(Error::new(
                    field.name.span(),
                    "retired level must be \"error\", \"warn\", or \"allow\"",
                ));
            }
        }
    }
    if field.renamed_from.is_some() && field.as_type.is_some() {
        return Err(Error::new(
            field.name.span(),
            "renamed_from cannot be combined with as_type",
        ));
    }
    if field
        .validates
        .iter()
        .any(|rule| matches!(rule, ValidateRule::CustomIssues { .. }))
    {
        return Err(Error::new(
            field.name.span(),
            "custom_issues is only supported on structs",
        ));
    }
    Ok(())
}

fn derive_config_field_attr(f: &mut FieldInfo, attrs: Vec<Attribute>) -> Result<()> {
    for attr in attrs {
        if attr.path().is_ident("config") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("embed") || meta.path.is_ident("flatten") {
                    f.embed = true;
                } else if meta.path.is_ident("default") {
                    f.def = Some(parse_lit(meta.value()?.parse::<Lit>()?));
                } else if meta.path.is_ident("name") {
                    f.ren = parse_lit(meta.value()?.parse::<Lit>()?);
                    f.name_attr = true;
                } else if meta.path.is_ident("desc") {
                    f.desc = Some(parse_lit(meta.value()?.parse::<Lit>()?));
                } else if meta.path.is_ident("retired") {
                    let keys = parse_string_list(meta.value()?)?;
                    f.retired = Some(RetiredInfo {
                        keys,
                        message: None,
                        level: None,
                    });
                } else if meta.path.is_ident("renamed_from") {
                    let literal: LitStr = meta.value()?.parse()?;
                    f.renamed_from = Some(literal.value());
                } else if meta.path.is_ident("message") {
                    let Some(retired) = f.retired.as_mut() else {
                        return Err(meta.error("message is only supported with retired"));
                    };
                    retired.message = Some(parse_lit(meta.value()?.parse::<Lit>()?));
                } else if meta.path.is_ident("level") {
                    let Some(retired) = f.retired.as_mut() else {
                        return Err(meta.error("level is only supported with retired"));
                    };
                    retired.level = Some(parse_lit(meta.value()?.parse::<Lit>()?));
                } else if meta.path.is_ident("as_type") {
                    let value = meta.value()?;
                    let lit: LitStr = match value.parse() {
                        Ok(lit) => lit,
                        Err(err) => {
                            return Err(Error::new(
                                err.span(),
                                "as_type must be a string literal containing a Rust type, \
                                 e.g. as_type = \"SecretString\"",
                            ));
                        }
                    };
                    let ty = parse_str::<Type>(&lit.value()).map_err(|err| {
                        Error::new(
                            lit.span(),
                            format!("as_type is not a valid Rust type: {}", err),
                        )
                    })?;
                    f.as_type = Some(ty);
                } else if meta.path.is_ident("merge") {
                    let lit: LitStr = meta.value()?.parse()?;
                    match lit.value().as_str() {
                        "replace" => f.deep_merge = false,
                        "deep" => f.deep_merge = true,
                        _ => {
                            return Err(Error::new(
                                lit.span(),
                                "merge must be \"replace\" or \"deep\"",
                            ));
                        }
                    }
                } else {
                    return Err(meta.error(
                        "Only support embed/flatten/default/name/desc/as_type/merge/retired/renamed_from/message/level",
                    ));
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("validate") {
            f.validates.extend(parse_validate_rules(attr)?);
        }
    }
    Ok(())
}

enum ValidateRule {
    Range {
        min: Option<Expr>,
        max: Option<Expr>,
        message: Option<LitStr>,
        show_value: bool,
    },
    NotEmpty {
        message: Option<LitStr>,
        show_value: bool,
    },
    Length {
        min: Option<Expr>,
        max: Option<Expr>,
        message: Option<LitStr>,
        show_value: bool,
    },
    Bytes {
        min: Option<Expr>,
        max: Option<Expr>,
        message: Option<LitStr>,
        show_value: bool,
    },
    OneOf {
        values: Vec<LitStr>,
        message: Option<LitStr>,
        show_value: bool,
    },
    Size {
        min: Option<LitStr>,
        max: Option<LitStr>,
        message: Option<LitStr>,
        show_value: bool,
    },
    #[cfg(feature = "regex")]
    Regex {
        pattern: Expr,
        message: Option<LitStr>,
        show_value: bool,
    },
    Custom {
        path: Path,
        message: Option<LitStr>,
        show_value: bool,
    },
    CustomIssues {
        path: Path,
    },
}

fn parse_validate_rules(attr: Attribute) -> Result<Vec<ValidateRule>> {
    let mut rules: Vec<ValidateRule> = Vec::new();
    let mut message_seen = false;
    attr.parse_nested_meta(|meta| {
        let item = meta.path.get_ident().map(|i| i.to_string());
        let ret = match item.as_deref() {
            Some("range") => {
                let (min, max) = parse_min_max(meta)?;
                rules.push(ValidateRule::Range {
                    min,
                    max,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("length") => {
                let (min, max) = parse_min_max(meta)?;
                rules.push(ValidateRule::Length {
                    min,
                    max,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("bytes") => {
                let (min, max) = parse_min_max(meta)?;
                rules.push(ValidateRule::Bytes {
                    min,
                    max,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("one_of") => {
                let values = parse_one_of_values(meta.value()?)?;
                rules.push(ValidateRule::OneOf {
                    values,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("size") => {
                let mut min: Option<LitStr> = None;
                let mut max: Option<LitStr> = None;
                meta.parse_nested_meta(|inner| {
                    if inner.path.is_ident("min") {
                        min = Some(parse_size_bound(inner.value()?)?);
                        Ok(())
                    } else if inner.path.is_ident("max") {
                        max = Some(parse_size_bound(inner.value()?)?);
                        Ok(())
                    } else {
                        Err(inner.error("Only support min/max"))
                    }
                })?;
                rules.push(ValidateRule::Size {
                    min,
                    max,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("not_empty") => {
                rules.push(ValidateRule::NotEmpty {
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            #[cfg(feature = "regex")]
            Some("regex") => {
                let value = meta.value()?;
                let s: Expr = value.parse()?;
                if let Expr::Lit(ExprLit {
                    lit: Lit::Str(pattern),
                    ..
                }) = &s
                {
                    if let Err(err) = regex::Regex::new(&pattern.value()) {
                        return Err(Error::new(
                            pattern.span(),
                            format!("invalid regex: {}", err),
                        ));
                    }
                }
                rules.push(ValidateRule::Regex {
                    pattern: s,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("custom") => {
                let value = meta.value()?;
                let path = parse_validator_path(value)?;
                rules.push(ValidateRule::Custom {
                    path,
                    message: None,
                    show_value: false,
                });
                Ok(())
            }
            Some("custom_issues") => {
                let value = meta.value()?;
                let path = parse_validator_path(value)?;
                rules.push(ValidateRule::CustomIssues { path });
                Ok(())
            }
            Some("show_value") => {
                let Some(last) = rules.pop() else {
                    return Err(meta.error("show_value must follow a rule"));
                };
                if last.show_value() {
                    return Err(meta.error("show_value already set for this rule"));
                }
                rules.push(last.with_show_value());
                Ok(())
            }
            Some("message") => {
                let message = if let Ok(value) = meta.value() {
                    value.parse::<LitStr>()?
                } else {
                    meta.input.parse::<LitStr>()?
                };
                if rules.is_empty() {
                    return Err(meta.error("validate message must follow a rule"));
                }
                if message_seen {
                    return Err(meta.error("Only one message allowed per validate attribute"));
                }
                message_seen = true;
                if let Some(last) = rules.pop() {
                    if validate_rule_has_message(&last) {
                        return Err(meta.error("validate message already set for this rule"));
                    }
                    rules.push(apply_validate_message(last, Some(message)));
                }
                Ok(())
            }
            _ => Err(meta.error(
                "Only support range/length/bytes/one_of/size/not_empty/regex/custom/custom_issues/message",
            )),
        };

        ret
    })?;

    if rules.is_empty() {
        return Err(Error::new(
            attr.span(),
            "validate attribute must contain a rule",
        ));
    }
    Ok(rules)
}

fn parse_min_max(meta: ParseNestedMeta<'_>) -> Result<(Option<Expr>, Option<Expr>)> {
    let mut min: Option<Expr> = None;
    let mut max: Option<Expr> = None;
    meta.parse_nested_meta(|inner| {
        if inner.path.is_ident("min") {
            min = Some(inner.value()?.parse::<Expr>()?);
            Ok(())
        } else if inner.path.is_ident("max") {
            max = Some(inner.value()?.parse::<Expr>()?);
            Ok(())
        } else {
            Err(inner.error("Only support min/max"))
        }
    })?;
    Ok((min, max))
}

fn parse_one_of_values(input: ParseStream<'_>) -> Result<Vec<LitStr>> {
    if input.peek(token::Bracket) {
        let content;
        syn::bracketed!(content in input);
        let mut values = Vec::new();
        while !content.is_empty() {
            values.push(content.parse::<LitStr>()?);
            if content.is_empty() {
                break;
            }
            content.parse::<Token![,]>()?;
        }
        if values.is_empty() {
            return Err(content.error("one_of must contain at least one value"));
        }
        Ok(values)
    } else {
        Ok(vec![input.parse::<LitStr>()?])
    }
}

fn parse_validator_path(value: ParseStream<'_>) -> Result<Path> {
    if let Ok(path) = value.parse::<Path>() {
        return Ok(path);
    }
    let literal: LitStr = value.parse()?;
    parse_str::<Path>(&literal.value()).map_err(|err| {
        Error::new(
            literal.span(),
            format!("validator must be a valid path: {}", err),
        )
    })
}

fn parse_string_list(input: ParseStream<'_>) -> Result<Vec<String>> {
    if input.peek(token::Bracket) {
        let content;
        syn::bracketed!(content in input);
        let mut keys = Vec::new();
        while !content.is_empty() {
            keys.push(content.parse::<LitStr>()?.value());
            if content.is_empty() {
                break;
            }
            content.parse::<Token![,]>()?;
        }
        if keys.is_empty() {
            return Err(content.error("retired must contain at least one key"));
        }
        Ok(keys)
    } else {
        Ok(vec![input.parse::<LitStr>()?.value()])
    }
}

fn parse_size_bound(value: ParseStream<'_>) -> Result<LitStr> {
    value.parse::<LitStr>().map_err(|err| {
        Error::new(
            err.span(),
            "size bounds must be string literals such as \"1KiB\"",
        )
    })
}

fn validate_rule_has_message(rule: &ValidateRule) -> bool {
    match rule {
        ValidateRule::Range { message, .. }
        | ValidateRule::NotEmpty { message, .. }
        | ValidateRule::Length { message, .. }
        | ValidateRule::Bytes { message, .. }
        | ValidateRule::OneOf { message, .. }
        | ValidateRule::Size { message, .. }
        | ValidateRule::Custom { message, .. } => message.is_some(),
        ValidateRule::CustomIssues { .. } => false,
        #[cfg(feature = "regex")]
        ValidateRule::Regex { message, .. } => message.is_some(),
    }
}

fn apply_validate_message(rule: ValidateRule, message: Option<LitStr>) -> ValidateRule {
    match rule {
        ValidateRule::Range {
            min,
            max,
            show_value,
            ..
        } => ValidateRule::Range {
            min,
            max,
            message,
            show_value,
        },
        ValidateRule::NotEmpty { show_value, .. } => ValidateRule::NotEmpty {
            message,
            show_value,
        },
        ValidateRule::Length {
            min,
            max,
            show_value,
            ..
        } => ValidateRule::Length {
            min,
            max,
            message,
            show_value,
        },
        ValidateRule::Bytes {
            min,
            max,
            show_value,
            ..
        } => ValidateRule::Bytes {
            min,
            max,
            message,
            show_value,
        },
        ValidateRule::OneOf {
            values, show_value, ..
        } => ValidateRule::OneOf {
            values,
            message,
            show_value,
        },
        ValidateRule::Size {
            min,
            max,
            show_value,
            ..
        } => ValidateRule::Size {
            min,
            max,
            message,
            show_value,
        },
        #[cfg(feature = "regex")]
        ValidateRule::Regex {
            pattern,
            show_value,
            ..
        } => ValidateRule::Regex {
            pattern,
            message,
            show_value,
        },
        ValidateRule::Custom {
            path, show_value, ..
        } => ValidateRule::Custom {
            path,
            message,
            show_value,
        },
        ValidateRule::CustomIssues { path } => ValidateRule::CustomIssues { path },
    }
}

impl ValidateRule {
    fn show_value(&self) -> bool {
        match self {
            ValidateRule::Range { show_value, .. }
            | ValidateRule::NotEmpty { show_value, .. }
            | ValidateRule::Length { show_value, .. }
            | ValidateRule::Bytes { show_value, .. }
            | ValidateRule::OneOf { show_value, .. }
            | ValidateRule::Size { show_value, .. }
            | ValidateRule::Custom { show_value, .. } => *show_value,
            #[cfg(feature = "regex")]
            ValidateRule::Regex { show_value, .. } => *show_value,
            ValidateRule::CustomIssues { .. } => false,
        }
    }

    fn with_show_value(self) -> Self {
        match self {
            ValidateRule::Range {
                min, max, message, ..
            } => ValidateRule::Range {
                min,
                max,
                message,
                show_value: true,
            },
            ValidateRule::NotEmpty { message, .. } => ValidateRule::NotEmpty {
                message,
                show_value: true,
            },
            ValidateRule::Length {
                min, max, message, ..
            } => ValidateRule::Length {
                min,
                max,
                message,
                show_value: true,
            },
            ValidateRule::Bytes {
                min, max, message, ..
            } => ValidateRule::Bytes {
                min,
                max,
                message,
                show_value: true,
            },
            ValidateRule::OneOf {
                values, message, ..
            } => ValidateRule::OneOf {
                values,
                message,
                show_value: true,
            },
            ValidateRule::Size {
                min, max, message, ..
            } => ValidateRule::Size {
                min,
                max,
                message,
                show_value: true,
            },
            #[cfg(feature = "regex")]
            ValidateRule::Regex {
                pattern, message, ..
            } => ValidateRule::Regex {
                pattern,
                message,
                show_value: true,
            },
            ValidateRule::Custom { path, message, .. } => ValidateRule::Custom {
                path,
                message,
                show_value: true,
            },
            ValidateRule::CustomIssues { path } => ValidateRule::CustomIssues { path },
        }
    }
}

fn build_parse_and_validate(
    field: &FieldInfo,
    crate_path: &TokenStream,
    regex_map: &BTreeMap<String, Ident>,
) -> TokenStream {
    let name = &field.name;
    let ty = &field.ty;

    // An embedded field is parsed at the parent's key, so its keys land on the
    // same level as the parent's own fields. There is no key to push and no
    // field default: each embedded field keeps its own fallback.
    if field.embed {
        return quote! {
            let #name = match <#ty as #crate_path::FromConfig>::from_config(
                context,
                ::core::option::Option::None,
            ) {
                ::core::result::Result::Ok(__cfg_value) => ::core::option::Option::Some(__cfg_value),
                ::core::result::Result::Err(__cfg_error) => {
                    context.note_error(__cfg_error)?;
                    ::core::option::Option::None
                }
            };
        };
    }

    let key = field.ren.as_str();
    let def = match &field.def {
        Some(d) => quote! {,Some(#d.into())},
        None => quote! {,None},
    };
    let checks = build_validate_block(field, crate_path, regex_map);
    let finish = if field.validates.is_empty() {
        quote! { ::core::option::Option::Some(__cfg_value) }
    } else {
        quote! {
            if __cfg_failed {
                ::core::option::Option::None
            } else {
                ::core::option::Option::Some(__cfg_value)
            }
        }
    };

    // The key/value lookup is shared across every field type through
    // `begin_field`/`end_field`; only the field type's own `from_config` is
    // monomorphized. `renamed_from` keeps the generic entry point because a
    // fallback parses a different key and needs its own type parameter.
    let begin = if let Some(old) = &field.renamed_from {
        let old = LitStr::new(old, Span::call_site());
        quote! {
            let __cfg_parsed = context.parse_renamed::<#ty>(#key, #old, None #def);
        }
    } else if let Some(wrap_ty) = &field.as_type {
        quote! {
            let __cfg_parsed = context.parse_field::<#wrap_ty>(#key #def);
        }
    } else {
        quote! {
            let __cfg_parsed = context.parse_field::<#ty>(#key #def);
        }
    };

    let (ok_binding, ok_body) = match &field.as_type {
        None => (
            quote! { __cfg_value },
            quote! {
                #checks
                #finish
            },
        ),
        Some(wrap_ty) => (
            quote! { __cfg_wrapped },
            quote! {
                let __cfg_value: #ty = {
                    fn __cfg_unwrap<__CfgWrapper, __CfgInner>(value: __CfgWrapper) -> __CfgInner
                    where
                        __CfgWrapper: #crate_path::ConfigUnwrap<Inner = __CfgInner>,
                    {
                        <__CfgWrapper as #crate_path::ConfigUnwrap>::into_inner(value)
                    }
                    __cfg_unwrap::<#wrap_ty, #ty>(__cfg_wrapped)
                };
                #checks
                #finish
            },
        ),
    };

    quote! {
        #begin
        let #name = match __cfg_parsed {
            ::core::result::Result::Ok(#ok_binding) => {
                #ok_body
            }
            ::core::result::Result::Err(__cfg_error) => {
                context.note_error(__cfg_error)?;
                ::core::option::Option::None
            }
        };
    }
}

fn build_validate_block(
    field: &FieldInfo,
    crate_path: &TokenStream,
    regex_map: &BTreeMap<String, Ident>,
) -> TokenStream {
    if field.validates.is_empty() {
        return quote! {};
    }

    let key = field.ren.as_str();
    let is_option = option_inner(&field.ty).is_some();

    // The qualified key is only needed when a rule fails; building it lazily
    // keeps the success path allocation-free. Each use creates a temporary
    // closure so the shared borrow of `context` ends before `note_error`.
    let field_key_expr = quote! {
        &(|| {
            let current_key = context.current_key();
            if current_key.is_empty() {
                #crate_path::__private::ToString::to_string(#key)
            } else {
                #crate_path::__private::format!("{}.{}", current_key, #key)
            }
        })
    };

    let value_expr = if is_option {
        quote! { value }
    } else {
        quote! { &__cfg_value }
    };
    let checks: Vec<TokenStream> = field
        .validates
        .iter()
        .map(|rule| {
            let expr =
                build_validate_rule(rule, crate_path, &field_key_expr, &value_expr, regex_map);
            quote! {
                if let ::core::result::Result::Err(__cfg_rule_error) = { #expr } {
                    context.note_error(__cfg_rule_error)?;
                    __cfg_failed = true;
                }
            }
        })
        .collect();

    if is_option {
        quote! {
            let mut __cfg_failed = false;
            if let ::core::option::Option::Some(value) = __cfg_value.as_ref() {
                #(#checks)*
            }
        }
    } else {
        quote! {
            let mut __cfg_failed = false;
            #(#checks)*
        }
    }
}

fn build_validate_rule(
    rule: &ValidateRule,
    crate_path: &TokenStream,
    field_key: &TokenStream,
    value: &TokenStream,
    _regex_map: &BTreeMap<String, Ident>,
) -> TokenStream {
    let label = rule_label(rule);
    let expr = match rule {
        ValidateRule::Range {
            min, max, message, ..
        } => {
            let min_expr = min
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(&#v) });
            let max_expr = max
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(&#v) });
            let min_ref = min_expr.unwrap_or_else(|| quote! { ::core::option::Option::None });
            let max_ref = max_expr.unwrap_or_else(|| quote! { ::core::option::Option::None });
            let call = quote! {
                #crate_path::validate::validate_range(
                    #field_key,
                    #value,
                    #min_ref,
                    #max_ref,
                )
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::Length {
            min, max, message, ..
        } => {
            let min_expr = min
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(#v) });
            let max_expr = max
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(#v) });
            let min_ref = min_expr.unwrap_or_else(|| quote! { ::core::option::Option::None });
            let max_ref = max_expr.unwrap_or_else(|| quote! { ::core::option::Option::None });
            let call = quote! {
                #crate_path::validate::validate_length(
                    #field_key,
                    #value,
                    #min_ref,
                    #max_ref,
                )
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::Bytes {
            min, max, message, ..
        } => {
            let min_expr = min
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(#v) });
            let max_expr = max
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(#v) });
            let min_ref = min_expr.unwrap_or_else(|| quote! { ::core::option::Option::None });
            let max_ref = max_expr.unwrap_or_else(|| quote! { ::core::option::Option::None });
            let call = quote! {
                #crate_path::validate::validate_bytes(
                    #field_key,
                    #value,
                    #min_ref,
                    #max_ref,
                )
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::OneOf {
            values, message, ..
        } => {
            let call = quote! {
                #crate_path::validate::validate_one_of(
                    #field_key,
                    (#value).as_ref(),
                    &[#(#values),*],
                )
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::Size {
            min, max, message, ..
        } => {
            let min_ref = min
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(#v) })
                .unwrap_or_else(|| quote! { ::core::option::Option::None });
            let max_ref = max
                .as_ref()
                .map(|v| quote! { ::core::option::Option::Some(#v) })
                .unwrap_or_else(|| quote! { ::core::option::Option::None });
            let call = quote! {
                #crate_path::validate::validate_size(
                    #field_key,
                    #value,
                    #min_ref,
                    #max_ref,
                )
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::NotEmpty { message, .. } => {
            let call = quote! {
                #crate_path::validate::validate_not_empty(
                    #field_key,
                    #value,
                )
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        #[cfg(feature = "regex")]
        ValidateRule::Regex {
            pattern, message, ..
        } => {
            use quote::ToTokens;
            let key = pattern.to_token_stream().to_string();
            let regex_ident = _regex_map.get(&key).expect("missing regex cache entry");
            let call = quote! {
                match #regex_ident.get_or_init(|| {
                    #crate_path::__private::regex::Regex::new(#pattern)
                        .map_err(|err| #crate_path::__private::format!("invalid regex: {}", err))
                }) {
                    ::core::result::Result::Ok(regex) => {
                        #crate_path::validate::validate_regex(
                            #field_key,
                            regex,
                            (#value).as_ref(),
                        )
                    }
                    ::core::result::Result::Err(message) => {
                        ::core::result::Result::Err(
                            #crate_path::ConfigError::ConfigParseError(
                                (#field_key)(),
                                message.clone(),
                            ),
                        )
                    }
                }
            };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::Custom { path, message, .. } => {
            let call = quote! { #crate_path::validate::validate_custom(#field_key, #value, #path) };
            build_validate_expr(call, crate_path, field_key, message, label)
        }
        ValidateRule::CustomIssues { .. } => quote! {},
    };
    if rule.show_value() {
        quote! {
            match #expr {
                ::core::result::Result::Ok(()) => ::core::result::Result::Ok(()),
                ::core::result::Result::Err(
                    #crate_path::ConfigError::ConfigParseError(key, message)
                ) => ::core::result::Result::Err(
                    #crate_path::ConfigError::ConfigParseError(
                        key,
                        #crate_path::__private::format!("{} (value: {:?})", message, #value),
                    ),
                ),
                ::core::result::Result::Err(err) => ::core::result::Result::Err(err),
            }
        }
    } else {
        expr
    }
}

fn build_validate_expr(
    call: TokenStream,
    crate_path: &TokenStream,
    field_key: &TokenStream,
    message: &Option<LitStr>,
    label: Option<LitStr>,
) -> TokenStream {
    if let Some(message) = message {
        quote! {
            match #call {
                ::core::result::Result::Ok(()) => ::core::result::Result::Ok(()),
                ::core::result::Result::Err(_) => ::core::result::Result::Err(
                    #crate_path::ConfigError::ConfigParseError(
                        (#field_key)(),
                        #crate_path::__private::ToString::to_string(#message),
                    ),
                ),
            }
        }
    } else if let Some(label) = label {
        quote! {
            match #call {
                ::core::result::Result::Ok(()) => ::core::result::Result::Ok(()),
                ::core::result::Result::Err(
                    #crate_path::ConfigError::ConfigParseError(key, message)
                ) => ::core::result::Result::Err(
                    #crate_path::ConfigError::ConfigParseError(
                        key,
                        #crate_path::__private::format!("{}: {}", #label, message),
                    ),
                ),
                ::core::result::Result::Err(err) => ::core::result::Result::Err(err),
            }
        }
    } else {
        call
    }
}

fn build_retired_checks(fields: &[FieldInfo]) -> TokenStream {
    let checks: Vec<TokenStream> = fields
        .iter()
        .filter_map(|field| {
            let retired = field.retired.as_ref()?;
            let level = retired.level.as_deref().unwrap_or("error");
            let level = LitStr::new(level, Span::call_site());
            Some(
                retired
                    .keys
                    .iter()
                    .map(|key| {
                        let key = LitStr::new(key, Span::call_site());
                        let message = match &retired.message {
                            Some(message) => {
                                let message = LitStr::new(message, Span::call_site());
                                quote! { ::core::option::Option::Some(#message) }
                            }
                            None => quote! { ::core::option::Option::None },
                        };
                        quote! {
                            if !context.check_retired(#key, #message, #level)? {
                                __cfg_retired_ok = false;
                            }
                        }
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect();
    quote! { #(#checks)* }
}

fn build_struct_validate_block(rules: &[ValidateRule], crate_path: &TokenStream) -> TokenStream {
    if !rules.iter().any(|rule| {
        matches!(
            rule,
            ValidateRule::Custom { .. } | ValidateRule::CustomIssues { .. }
        )
    }) {
        return quote! {};
    }
    let field_key_expr = quote! { &(|| context.current_key()) };
    let checks: Vec<TokenStream> = rules
        .iter()
        .filter_map(|rule| match rule {
            ValidateRule::Custom { path, message, .. } => {
                let call = quote! {
                    #crate_path::validate::validate_custom(
                        #field_key_expr,
                        &__cfg_value,
                        #path,
                    )
                };
                let expr = build_validate_expr(call, crate_path, &field_key_expr, message, None);
                Some(quote! {
                    if let ::core::result::Result::Err(__cfg_check_error) = { #expr } {
                        context.note_error(__cfg_check_error)?;
                        __cfg_struct_failed = true;
                    }
                })
            }
            ValidateRule::CustomIssues { path } => Some(quote! {
                {
                    let mut __cfg_issues = context.issue_sink();
                    #path(&__cfg_value, &mut __cfg_issues);
                    __cfg_issues.finish()?;
                }
            }),
            _ => None,
        })
        .collect();
    quote! {
        #(#checks)*
    }
}

fn build_struct_shape_check() -> TokenStream {
    quote! {
        context.check_struct_shape(value.as_ref())?;
    }
}

fn rule_label(rule: &ValidateRule) -> Option<LitStr> {
    let text = match rule {
        ValidateRule::Range { min, max, .. } => format!("range({})", bound_text(min, max)),
        ValidateRule::Length { min, max, .. } => format!("length({})", bound_text(min, max)),
        ValidateRule::Bytes { min, max, .. } => format!("bytes({})", bound_text(min, max)),
        ValidateRule::NotEmpty { .. } => "not_empty".to_string(),
        ValidateRule::OneOf { values, .. } => format!(
            "one_of([{}])",
            values
                .iter()
                .map(|value| format!("{:?}", value.value()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ValidateRule::Size { min, max, .. } => {
            let mut parts = Vec::new();
            if let Some(min) = min {
                parts.push(format!("min = {:?}", min.value()));
            }
            if let Some(max) = max {
                parts.push(format!("max = {:?}", max.value()));
            }
            format!("size({})", parts.join(", "))
        }
        #[cfg(feature = "regex")]
        ValidateRule::Regex { pattern, .. } => format!("regex({})", quote!(#pattern)),
        ValidateRule::Custom { .. } | ValidateRule::CustomIssues { .. } => return None,
    };
    Some(LitStr::new(&text, Span::call_site()))
}

fn bound_text(min: &Option<Expr>, max: &Option<Expr>) -> String {
    let mut parts = Vec::new();
    if let Some(min) = min {
        parts.push(format!("min = {}", quote!(#min)));
    }
    if let Some(max) = max {
        parts.push(format!("max = {}", quote!(#max)));
    }
    parts.join(", ")
}

fn option_inner(ty: &Type) -> Option<&Type> {
    let Type::Path(type_path) = ty else {
        return None;
    };
    let segment = type_path.path.segments.last()?;
    if segment.ident != "Option" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    for arg in &args.args {
        if let GenericArgument::Type(inner) = arg {
            return Some(inner);
        }
    }
    None
}

fn parse_lit(lit: Lit) -> String {
    match lit {
        Lit::Str(s) => s.value(),
        Lit::ByteStr(s) => match String::from_utf8(s.value()) {
            Ok(v) => v,
            Err(e) => panic!("Invalid UTF-8 sequence: {}", e),
        },
        Lit::Byte(b) => (b.value() as char).to_string(),
        Lit::Int(i) => i.base10_digits().to_owned(),
        Lit::Float(f) => f.base10_digits().to_owned(),
        Lit::Bool(b) => b.value.to_string(),
        Lit::Char(c) => c.value().to_string(),
        Lit::Verbatim(_) => panic!("cfg-rs not support Verbatim"),
        _ => panic!("cfg-rs not support new types"),
    }
}

/// Derive `ConfigUnwrap` for a struct with exactly one field.
///
/// The generated implementation sets `Inner` to the field type and returns
/// that field from `into_inner`. The struct must implement `FromConfig`,
/// either by deriving it (single-field tuple structs are supported) or by
/// implementing it manually.
/// Derive `ConfigUnwrap` for a single-field struct.
///
/// `ConfigUnwrap` lets `#[config(as_type = "Wrapper")]` parse through the
/// wrapper and store the inner value. The attribute reference is in the
/// [`cfg-rs` `ConfigUnwrap`](https://docs.rs/cfg-rs/latest/cfg_rs/trait.ConfigUnwrap.html)
/// documentation.
#[proc_macro_derive(ConfigUnwrap, attributes(config))]
pub fn derive_config_unwrap(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input: DeriveInput = parse_macro_input!(input as DeriveInput);
    let body = match derive_config_unwrap_impl(input) {
        Ok(tokens) => tokens,
        Err(err) => err.to_compile_error(),
    };
    proc_macro::TokenStream::from(body)
}

fn derive_config_unwrap_impl(input: DeriveInput) -> Result<TokenStream> {
    let name = input.ident;
    let crate_path = parse_unwrap_crate_path(&input.attrs)?;

    let (inner_ty, accessor) = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                let field = fields.unnamed.first().expect("length checked");
                (field.ty.clone(), quote!(self.0))
            }
            Fields::Named(fields) if fields.named.len() == 1 => {
                let field = fields.named.first().expect("length checked");
                let ident = field.ident.as_ref().expect("named field");
                (field.ty.clone(), quote!(self.#ident))
            }
            _ => {
                return Err(Error::new_spanned(
                    &name,
                    "ConfigUnwrap requires a struct with exactly one field",
                ));
            }
        },
        _ => {
            return Err(Error::new_spanned(
                &name,
                "ConfigUnwrap can only be derived for structs",
            ));
        }
    };

    let mut generics = input.generics.clone();
    if !generics.params.is_empty() {
        let (_, ty_generics, _) = input.generics.split_for_impl();
        generics.make_where_clause().predicates.push(parse_quote! {
            #name #ty_generics: #crate_path::FromConfig
        });
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #crate_path::ConfigUnwrap for #name #ty_generics #where_clause {
            type Inner = #inner_ty;

            fn into_inner(self) -> Self::Inner {
                #accessor
            }
        }
    })
}

fn parse_unwrap_crate_path(attrs: &[Attribute]) -> Result<TokenStream> {
    let mut crate_path = quote!(::cfg_rs);
    for attr in attrs {
        if !attr.path().is_ident("config") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("crate") {
                let value = meta.value()?;
                let s: LitStr = value.parse()?;
                let ident = Ident::new(&s.value(), s.span());
                crate_path = quote!(#ident);
                Ok(())
            } else {
                // Other keys belong to `FromConfig`; consume their values so the
                // shared `#[config(...)]` attribute keeps parsing.
                if meta.input.peek(Token![=]) {
                    let _: Expr = meta.value()?.parse()?;
                }
                Ok(())
            }
        })?;
    }
    Ok(crate_path)
}

#[cfg(test)]
mod codegen_tests {
    use super::*;

    #[test]
    fn named_fields_parse_through_the_shared_getter() {
        let input: DeriveInput = syn::parse_quote! {
            struct App {
                port: u16,
                host: String,
            }
        };
        let Data::Struct(data) = input.data else {
            panic!("expected a struct");
        };
        let tokens = derive_config_struct(&input.ident, input.attrs, data)
            .expect("derive output")
            .to_string();
        assert_eq!(tokens.matches("parse_field").count(), 2, "{}", tokens);
        assert!(!tokens.contains("parse_config"), "{}", tokens);
    }

    fn derive_error(source: DeriveInput) -> String {
        let Data::Struct(data) = source.data else {
            panic!("expected a struct");
        };
        derive_config_struct(&source.ident, source.attrs, data)
            .expect_err("expected a derive error")
            .to_string()
    }

    #[test]
    fn embed_emits_same_level_parse_and_key_metadata() {
        let input: DeriveInput = syn::parse_quote! {
            struct App {
                #[config(embed)]
                shared: Shared,
                name: String,
            }
        };
        let Data::Struct(data) = input.data else {
            panic!("expected a struct");
        };
        let tokens = derive_config_struct(&input.ident, input.attrs, data)
            .expect("derive output")
            .to_string();
        assert!(tokens.contains("FIELD_KEYS"), "{}", tokens);
        assert!(tokens.contains("flattened_keys"), "{}", tokens);
        assert!(tokens.contains("Shared"), "{}", tokens);
        assert!(tokens.contains("embed_key_conflict"), "{}", tokens);
        // Only the plain field goes through `parse_field`.
        assert_eq!(tokens.matches("parse_field").count(), 1, "{}", tokens);
    }

    #[test]
    fn embed_uses_the_configured_crate_path() {
        let input: DeriveInput = syn::parse_quote! {
            #[config(crate = "cfg")]
            struct App {
                #[config(embed)]
                shared: Shared,
            }
        };
        let Data::Struct(data) = input.data else {
            panic!("expected a struct");
        };
        let tokens = derive_config_struct(&input.ident, input.attrs, data)
            .expect("derive output")
            .to_string();
        assert!(
            tokens.contains("cfg :: __private :: duplicate_key"),
            "{}",
            tokens
        );
        assert!(!tokens.contains(":: cfg_rs"), "{}", tokens);
    }

    #[test]
    fn flatten_is_an_alias_for_embed() {
        let input: DeriveInput = syn::parse_quote! {
            struct App {
                #[config(flatten)]
                shared: Shared,
            }
        };
        let Data::Struct(data) = input.data else {
            panic!("expected a struct");
        };
        let tokens = derive_config_struct(&input.ident, input.attrs, data)
            .expect("derive output")
            .to_string();
        assert!(tokens.contains("FIELD_KEYS"), "{}", tokens);
        assert_eq!(tokens.matches("parse_field").count(), 0, "{}", tokens);
    }

    #[test]
    fn embed_rejects_incompatible_attributes() {
        let cases: &[(&str, &str)] = &[
            ("default = 1", "embed cannot be combined"),
            ("as_type = \"Port\"", "embed cannot be combined"),
            ("renamed_from = \"old\"", "embed cannot be combined"),
            ("retired = \"old\"", "embed cannot be combined"),
            ("name = \"other\"", "embed fields cannot use name"),
        ];
        for (attr, expected) in cases {
            let source: DeriveInput = parse_str(&format!(
                "struct App {{ #[config(embed, {attr})] shared: Shared }}"
            ))
            .expect("input");
            let message = derive_error(source);
            assert!(message.contains(expected), "{}", message);
        }
    }

    #[test]
    fn embed_rejects_option_and_validate() {
        let source: DeriveInput = syn::parse_quote! {
            struct App {
                #[config(embed)]
                shared: Option<Shared>,
            }
        };
        assert!(derive_error(source).contains("cannot be Option"));

        let source: DeriveInput = syn::parse_quote! {
            struct App {
                #[config(embed)]
                #[validate(custom = check)]
                shared: Shared,
            }
        };
        assert!(derive_error(source).contains("cannot use validate"));
    }

    #[test]
    fn tuple_structs_still_parse_the_inner_type_directly() {
        let input: DeriveInput = syn::parse_quote! {
            struct Port(u16);
        };
        let Data::Struct(data) = input.data else {
            panic!("expected a struct");
        };
        let tokens = derive_config_struct(&input.ident, input.attrs, data)
            .expect("derive output")
            .to_string();
        assert!(tokens.contains("from_config"), "{}", tokens);
        assert!(!tokens.contains("parse_field"), "{}", tokens);
    }
}

#[cfg(all(test, feature = "regex"))]
mod tests {
    use super::*;

    #[test]
    fn regex_validator_resolves_through_the_cfg_rs_reexport() {
        let input: DeriveInput = syn::parse_quote! {
            struct Email {
                #[validate(regex = "^[a-z]+$")]
                value: String,
            }
        };
        let Data::Struct(data) = input.data else {
            panic!("expected a struct");
        };
        let tokens = derive_config_struct(&input.ident, input.attrs, data)
            .expect("derive output")
            .to_string();
        assert!(tokens.contains("__private :: regex :: Regex"), "{}", tokens);
        assert!(tokens.contains("__private :: format !"), "{}", tokens);
    }
}
