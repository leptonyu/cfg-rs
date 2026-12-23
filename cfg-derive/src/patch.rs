//! Generated patch merge-rule helpers for `FromConfig`.

use quote::{
    __private::{Span, TokenStream},
    quote,
};
use syn::LitStr;

use crate::FieldInfo;

/// Emit the recursive patch merge rule for a derived struct.
///
/// A field marked `#[config(merge = "deep")]` answers `true` for its own path.
/// Descendants delegate to the field type, so a nested type can mark its own
/// fields deep. An embedded type delegates with the same path.
pub(crate) fn build_patch_deep(fields: &[FieldInfo], crate_path: &TokenStream) -> TokenStream {
    let mut checks = Vec::new();
    for field in fields {
        if field.retired.is_some() {
            continue;
        }
        if field.embed {
            let ty = &field.ty;
            checks.push(quote! {
                if <#ty as #crate_path::FromConfig>::patch_deep(path) {
                    return true;
                }
            });
            continue;
        }
        let key = field.ren.replace('-', "_");
        let key = LitStr::new(&key, Span::call_site());
        if field.deep_merge {
            checks.push(quote! {
                if path == #key {
                    return true;
                }
            });
        }
        let ty = field.as_type.as_ref().unwrap_or(&field.ty);
        checks.push(quote! {
            if let Some(rest) = path.strip_prefix(#key).and_then(|rest| rest.strip_prefix('.')) {
                if <#ty as #crate_path::FromConfig>::patch_deep(rest) {
                    return true;
                }
            }
        });
    }
    quote! {
        fn patch_deep(path: &str) -> bool {
            #(#checks)*
            false
        }
    }
}
