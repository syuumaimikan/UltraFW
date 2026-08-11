//! Optional proc-macros for UltraFW, enabled via the `macros` feature.

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn};

/// Marks the async `main` function as the UltraFW entry point.
///
/// Expands to a `#[tokio::main]`-equivalent: it builds a multi-threaded
/// Tokio runtime and blocks on the annotated function. Exists purely for
/// ergonomics (`#[ultrafw::main]` reads as "this is an UltraFW app" rather
/// than requiring users to depend on `tokio` directly just to spell
/// `#[tokio::main]`).
#[proc_macro_attribute]
pub fn main(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as ItemFn);
    let attrs = &input.attrs;
    let vis = &input.vis;
    let sig = &input.sig;
    let block = &input.block;
    let output = &sig.output;

    if sig.asyncness.is_none() {
        return syn::Error::new_spanned(sig.fn_token, "`#[ultrafw::main]` requires an `async fn`")
            .to_compile_error()
            .into();
    }
    if sig.ident != "main" {
        return syn::Error::new_spanned(&sig.ident, "`#[ultrafw::main]` must be used on `fn main`")
            .to_compile_error()
            .into();
    }

    let expanded = quote! {
        #(#attrs)*
        #vis fn main() #output {
            let rt = ::tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to build the UltraFW (tokio) runtime");
            rt.block_on(async #block)
        }
    };
    expanded.into()
}
