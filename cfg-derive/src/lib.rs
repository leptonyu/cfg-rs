//! Auto derive `FromConfig` and `ConfigUnwrap`.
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
use syn::meta::ParseNestedMeta;
use syn::parse::ParseStream;
use syn::spanned::Spanned;
use syn::*;

#[allow(missing_docs)]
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

    if let Fields::Unnamed(fields) = &data.fields {
        return derive_newtype_config(name, fields, &cfg_crate_path, &prefix, &struct_checks);
    }

    let fields = derive_config_fields(data)?;
    let fs: Vec<Ident> = fields.iter().map(|f| f.name.clone()).collect();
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
                    ::core::result::Result<::regex::Regex, ::std::string::String>
                > = ::std::sync::OnceLock::new();
            }
        });
        quote! { #(#decls)* }
    };

    let parse_fields: Vec<TokenStream> = fields
        .iter()
        .map(|f| build_parse_and_validate(f, &cfg_crate_path, &regex_map))
        .collect();

    Ok(quote! {
        #[automatically_derived]
        impl #cfg_crate_path::FromConfig for #name {
            fn from_config(
                context: &mut #cfg_crate_path::ConfigContext<'_>,
                value: ::core::option::Option<#cfg_crate_path::ConfigValue<'_>>,
            ) -> ::core::result::Result<Self, #cfg_crate_path::ConfigError> {
                #regex_cache_decl
                #(#parse_fields)*
                let __cfg_value = Self {
                    #(#fs,)*
                };
                #struct_checks
                ::core::result::Result::Ok(__cfg_value)
            }
        }

        #prefix
    })
}

fn derive_newtype_config(
    name: &Ident,
    fields: &FieldsUnnamed,
    crate_path: &TokenStream,
    prefix: &TokenStream,
    struct_checks: &TokenStream,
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
    Ok(quote! {
        #[automatically_derived]
        impl #crate_path::FromConfig for #name {
            fn from_config(
                context: &mut #crate_path::ConfigContext<'_>,
                value: ::core::option::Option<#crate_path::ConfigValue<'_>>,
            ) -> ::core::result::Result<Self, #crate_path::ConfigError> {
                let value = <#ty as #crate_path::FromConfig>::from_config(context, value)?;
                let __cfg_value = Self(value);
                #struct_checks
                ::core::result::Result::Ok(__cfg_value)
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
            if rules
                .iter()
                .any(|rule| !matches!(rule, ValidateRule::Custom { .. }))
            {
                return Err(Error::new(
                    span,
                    "Only custom validation is supported on structs",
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
    };
    derive_config_field_attr(&mut f, field.attrs)?;
    Ok(f)
}

fn derive_config_field_attr(f: &mut FieldInfo, attrs: Vec<Attribute>) -> Result<()> {
    for attr in attrs {
        if attr.path().is_ident("config") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("default") {
                    f.def = Some(parse_lit(meta.value()?.parse::<Lit>()?));
                } else if meta.path.is_ident("name") {
                    f.ren = parse_lit(meta.value()?.parse::<Lit>()?);
                } else if meta.path.is_ident("desc") {
                    f.desc = Some(parse_lit(meta.value()?.parse::<Lit>()?));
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
                } else {
                    return Err(meta.error("Only support default/name/desc/as_type"));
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
    },
    NotEmpty {
        message: Option<LitStr>,
    },
    Length {
        min: Option<Expr>,
        max: Option<Expr>,
        message: Option<LitStr>,
    },
    Bytes {
        min: Option<Expr>,
        max: Option<Expr>,
        message: Option<LitStr>,
    },
    OneOf {
        values: Vec<LitStr>,
        message: Option<LitStr>,
    },
    Size {
        min: Option<LitStr>,
        max: Option<LitStr>,
        message: Option<LitStr>,
    },
    #[cfg(feature = "regex")]
    Regex {
        pattern: Expr,
        message: Option<LitStr>,
    },
    Custom {
        path: Path,
        message: Option<LitStr>,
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
                });
                Ok(())
            }
            Some("length") => {
                let (min, max) = parse_min_max(meta)?;
                rules.push(ValidateRule::Length {
                    min,
                    max,
                    message: None,
                });
                Ok(())
            }
            Some("bytes") => {
                let (min, max) = parse_min_max(meta)?;
                rules.push(ValidateRule::Bytes {
                    min,
                    max,
                    message: None,
                });
                Ok(())
            }
            Some("one_of") => {
                let values = parse_one_of_values(meta.value()?)?;
                rules.push(ValidateRule::OneOf {
                    values,
                    message: None,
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
                });
                Ok(())
            }
            Some("not_empty") => {
                rules.push(ValidateRule::NotEmpty { message: None });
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
                });
                Ok(())
            }
            Some("custom") => {
                let value = meta.value()?;
                let path = if let Ok(p) = value.parse::<Path>() {
                    p
                } else {
                    let s: LitStr = value.parse()?;
                    parse_str::<Path>(&s.value()).map_err(|err| {
                        Error::new(
                            s.span(),
                            format!("custom validator must be a valid path: {}", err),
                        )
                    })?
                };
                rules.push(ValidateRule::Custom {
                    path,
                    message: None,
                });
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
                "Only support range/length/bytes/one_of/size/not_empty/regex/custom/message",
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
        | ValidateRule::NotEmpty { message }
        | ValidateRule::Length { message, .. }
        | ValidateRule::Bytes { message, .. }
        | ValidateRule::OneOf { message, .. }
        | ValidateRule::Size { message, .. }
        | ValidateRule::Custom { message, .. } => message.is_some(),
        #[cfg(feature = "regex")]
        ValidateRule::Regex { message, .. } => message.is_some(),
    }
}

fn apply_validate_message(rule: ValidateRule, message: Option<LitStr>) -> ValidateRule {
    match rule {
        ValidateRule::Range { min, max, .. } => ValidateRule::Range { min, max, message },
        ValidateRule::NotEmpty { .. } => ValidateRule::NotEmpty { message },
        ValidateRule::Length { min, max, .. } => ValidateRule::Length { min, max, message },
        ValidateRule::Bytes { min, max, .. } => ValidateRule::Bytes { min, max, message },
        ValidateRule::OneOf { values, .. } => ValidateRule::OneOf { values, message },
        ValidateRule::Size { min, max, .. } => ValidateRule::Size { min, max, message },
        #[cfg(feature = "regex")]
        ValidateRule::Regex { pattern, .. } => ValidateRule::Regex { pattern, message },
        ValidateRule::Custom { path, .. } => ValidateRule::Custom { path, message },
    }
}

fn build_parse_and_validate(
    field: &FieldInfo,
    crate_path: &TokenStream,
    regex_map: &BTreeMap<String, Ident>,
) -> TokenStream {
    let parse = build_parse(field, crate_path);
    if field.validates.is_empty() {
        parse
    } else {
        let validate = build_validate_block(field, crate_path, regex_map);
        quote! {
            #parse
            #validate
        }
    }
}

fn build_parse(field: &FieldInfo, crate_path: &TokenStream) -> TokenStream {
    let name = &field.name;
    let ty = &field.ty;
    let key = field.ren.as_str();
    let def = match &field.def {
        Some(d) => quote! {,Some(#d.into())},
        None => quote! {,None},
    };
    match &field.as_type {
        None => quote! {
            let #name: #ty = context.parse_config(#key #def)?;
        },
        Some(wrap_ty) => quote! {
            let #name: #ty = {
                let __cfg_wrapped: #wrap_ty = context.parse_config(#key #def)?;
                fn __cfg_unwrap<__CfgWrapper, __CfgInner>(value: __CfgWrapper) -> __CfgInner
                where
                    __CfgWrapper: #crate_path::ConfigUnwrap<Inner = __CfgInner>,
                {
                    <__CfgWrapper as #crate_path::ConfigUnwrap>::into_inner(value)
                }
                __cfg_unwrap::<#wrap_ty, #ty>(__cfg_wrapped)
            };
        },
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

    let name = &field.name;
    let key = field.ren.as_str();
    let is_option = option_inner(&field.ty).is_some();

    let field_key_init = quote! {
        let field_key = || {
            let current_key = context.current_key();
            if current_key.is_empty() {
                #crate_path::__private::ToString::to_string(#key)
            } else {
                #crate_path::__private::format!("{}.{}", current_key, #key)
            }
        };
    };
    let field_key_expr = quote! { &field_key };

    if is_option {
        let value_expr = quote! { value };
        let checks: Vec<TokenStream> = field
            .validates
            .iter()
            .map(|rule| {
                build_validate_rule(rule, crate_path, &field_key_expr, &value_expr, regex_map)
            })
            .collect();
        quote! {
            #field_key_init
            if let ::core::option::Option::Some(value) = #name.as_ref() {
                #(#checks)*
            }
        }
    } else {
        let value_expr = quote! { &#name };
        let checks: Vec<TokenStream> = field
            .validates
            .iter()
            .map(|rule| {
                build_validate_rule(rule, crate_path, &field_key_expr, &value_expr, regex_map)
            })
            .collect();
        quote! {
            #field_key_init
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
    match rule {
        ValidateRule::Range { min, max, message } => {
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
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        ValidateRule::Length { min, max, message } => {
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
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        ValidateRule::Bytes { min, max, message } => {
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
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        ValidateRule::OneOf { values, message } => {
            let call = quote! {
                #crate_path::validate::validate_one_of(
                    #field_key,
                    (#value).as_ref(),
                    &[#(#values),*],
                )
            };
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        ValidateRule::Size { min, max, message } => {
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
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        ValidateRule::NotEmpty { message } => {
            let call = quote! {
                #crate_path::validate::validate_not_empty(
                    #field_key,
                    #value,
                )
            };
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        #[cfg(feature = "regex")]
        ValidateRule::Regex { pattern, message } => {
            use quote::ToTokens;
            let key = pattern.to_token_stream().to_string();
            let regex_ident = _regex_map.get(&key).expect("missing regex cache entry");
            let call = quote! {
                {
                    let regex_result = #regex_ident.get_or_init(|| {
                        ::regex::Regex::new(#pattern)
                            .map_err(|err| format!("invalid regex: {}", err))
                    });

                    let regex = match regex_result {
                        ::core::result::Result::Ok(re) => re,
                        ::core::result::Result::Err(message) => {
                            return ::core::result::Result::Err(
                                #crate_path::ConfigError::ConfigParseError(
                                    (#field_key)(),
                                    message.clone(),
                                ),
                            );
                        }
                    };

                    #crate_path::validate::validate_regex(
                        #field_key,
                        regex,
                        (#value).as_ref(),
                    )
                }
            };
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
        ValidateRule::Custom { path, message } => {
            let call = quote! { #crate_path::validate::validate_custom(#field_key, #value, #path) };
            wrap_validate_call(call, crate_path, field_key, message, label)
        }
    }
}

fn build_struct_validate_block(rules: &[ValidateRule], crate_path: &TokenStream) -> TokenStream {
    let field_key = quote! { || context.current_key() };
    let checks: Vec<TokenStream> = rules
        .iter()
        .map(|rule| match rule {
            ValidateRule::Custom { path, message } => {
                let call = quote! {
                    #crate_path::validate::validate_custom(
                        #field_key,
                        &__cfg_value,
                        #path,
                    )
                };
                wrap_validate_call(call, crate_path, &field_key, message, None)
            }
            _ => quote! {},
        })
        .collect();
    quote! { #(#checks)* }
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
        ValidateRule::Custom { .. } => return None,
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

fn wrap_validate_call(
    call: TokenStream,
    crate_path: &TokenStream,
    field_key: &TokenStream,
    message: &Option<LitStr>,
    label: Option<LitStr>,
) -> TokenStream {
    if let Some(message) = message {
        quote! {
            match #call {
                ::core::result::Result::Ok(()) => (),
                ::core::result::Result::Err(_) => {
                    return ::core::result::Result::Err(
                        #crate_path::ConfigError::ConfigParseError(
                            (#field_key)(),
                            #crate_path::__private::ToString::to_string(#message),
                        ),
                    );
                }
            }
        }
    } else if let Some(label) = label {
        quote! {
            match #call {
                ::core::result::Result::Ok(()) => (),
                ::core::result::Result::Err(
                    #crate_path::ConfigError::ConfigParseError(key, message)
                ) => {
                    return ::core::result::Result::Err(
                        #crate_path::ConfigError::ConfigParseError(
                            key,
                            format!("{}: {}", #label, message),
                        ),
                    );
                }
                ::core::result::Result::Err(err) => {
                    return ::core::result::Result::Err(err);
                }
            }
        }
    } else {
        quote! {
            #call?;
        }
    }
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
#[allow(missing_docs)]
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
