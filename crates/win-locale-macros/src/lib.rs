//! Compile-time expansion of `win_locale::tr_format!`.
//!
//! For each supported language the translated format template is looked up in
//! the same generated catalog used by `win_locale::tr`, then emitted as a
//! literal `format!` branch so Rust's own compile-time format checking still
//! applies. If a translation changes the placeholder sequence or is otherwise
//! not a valid format template, the source template is kept for that language.

use std::collections::HashMap;
use std::sync::OnceLock;

use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{LitStr, Token, parse_macro_input};

/// JSON-escaped tab-separated rows: source followed by the nine translations.
const DATA: &str = include_str!("../../win-locale/src/catalog_data.txt");

fn catalog() -> &'static HashMap<String, Vec<String>> {
    static CATALOG: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut map = HashMap::new();
        for line in DATA.lines() {
            if line.is_empty() {
                continue;
            }
            let fields: Vec<String> = line.split('\t').map(unescape_json).collect();
            if fields.len() != 10 {
                continue;
            }
            map.insert(fields[0].clone(), fields[1..].to_vec());
        }
        map
    })
}

fn unescape_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        // JSON string value without surrounding quotes: handle escapes only.
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000C}'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let mut hex = String::new();
                for _ in 0..4 {
                    if let Some(c) = chars.next() {
                        hex.push(c);
                    }
                }
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if (0xD800..=0xDBFF).contains(&code) {
                        // Consume the following `\uXXXX` low surrogate when present.
                        let rest: String = chars.clone().collect();
                        if let Some(stripped) = rest.strip_prefix("\\u")
                            && let Ok(low) = u32::from_str_radix(
                                &stripped.chars().take(4).collect::<String>(),
                                16,
                            )
                            && (0xDC00..=0xDFFF).contains(&low)
                        {
                            let scalar = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            if let Some(c) = char::from_u32(scalar) {
                                out.push(c);
                            }
                            for _ in 0..6 {
                                chars.next();
                            }
                            continue;
                        }
                    }
                    if let Some(c) = char::from_u32(code) {
                        out.push(c);
                    }
                }
            }
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

/// Extracts the sequence of `{...}` placeholders, ignoring escaped `{{` / `}}`.
/// Returns `None` if braces are unbalanced.
fn format_placeholders(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    continue;
                }
                let mut token = String::from("{");
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == '}' {
                        token.push('}');
                        closed = true;
                        break;
                    }
                    if inner == '{' {
                        return None;
                    }
                    token.push(inner);
                }
                if !closed {
                    return None;
                }
                out.push(token);
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                    continue;
                }
                return None;
            }
            _ => {}
        }
    }
    Some(out)
}

struct Input {
    format: LitStr,
    rest: proc_macro2::TokenStream,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let format: LitStr = input.parse()?;
        let rest = if input.peek(Token![,]) {
            let _: Token![,] = input.parse()?;
            input.parse::<proc_macro2::TokenStream>()?
        } else if input.is_empty() {
            proc_macro2::TokenStream::new()
        } else {
            return Err(input.error("expected comma after format string"));
        };
        Ok(Self { format, rest })
    }
}

fn variant_path(index: usize) -> proc_macro2::TokenStream {
    let ident = match index {
        0 => quote!(ZhCn),
        1 => quote!(EnUs),
        2 => quote!(JaJp),
        3 => quote!(KoKr),
        4 => quote!(DeDe),
        5 => quote!(FrFr),
        6 => quote!(EsEs),
        7 => quote!(RuRu),
        8 => quote!(PtBr),
        _ => quote!(ItIt),
    };
    quote!(::win_locale::Language::#ident)
}

#[proc_macro]
pub fn tr_format(input: TokenStream) -> TokenStream {
    let parsed = parse_macro_input!(input as Input);
    let format = parsed.format;
    let source = format.value();
    let source_placeholders = format_placeholders(&source);
    let args = if parsed.rest.is_empty() {
        quote! {}
    } else {
        let rest = parsed.rest;
        quote! {, #rest}
    };
    let catalog = catalog();
    let translations: Vec<String> = if let Some(columns) = catalog.get(&source) {
        columns.clone()
    } else {
        Vec::new()
    };
    let mut branches = Vec::new();
    for index in 0..10usize {
        let template = if index == 0 {
            source.clone()
        } else {
            let translated = translations
                .get(index - 1)
                .cloned()
                .unwrap_or_else(|| source.clone());
            let valid = source_placeholders.as_ref().is_some_and(|expected| {
                format_placeholders(&translated).as_ref() == Some(expected)
            });
            if valid { translated } else { source.clone() }
        };
        let literal = LitStr::new(&template, Span::call_site());
        let variant = variant_path(index);
        branches.push(quote! {
            #variant => ::std::format!(#literal #args)
        });
    }
    quote! {
        match ::win_locale::current() {
            #(#branches,)*
        }
    }
    .into()
}
