//! Zero-dependency `proc_macro` implementation for `#[derive(CustomId)]` (Discord `<= 100` char limit).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use proc_macro::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};

use crate::discord_commands::default_discord_crate_path;
use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

const MAX_CUSTOM_ID_BYTES: usize = 100;

struct CustomIdOpts {
    crate_path: String,
    prefix: String,
    separator: String,
}

enum FieldList {
    Unit,
    Tuple(usize),
    Named(Vec<String>),
}

struct VariantDef {
    ident: String,
    wire_name: String,
    fields: FieldList,
}

enum Shape {
    Struct(FieldList),
    Enum(Vec<VariantDef>),
}

pub(crate) fn expand_custom_id(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let opts = parse_opts(&mut tokens)?;

    if is_ident(tokens.peek(), "pub") {
        tokens.next();
        if let Some(TokenTree::Group(g)) = tokens.peek()
            && g.delimiter() == Delimiter::Parenthesis
        {
            tokens.next();
        }
    }

    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "CustomId can only be derived for a struct or enum",
        ));
    };
    let kind = kw.to_string();
    if kind != "struct" && kind != "enum" {
        return Err((
            kw.span(),
            "CustomId can only be derived for a struct or enum",
        ));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((kw.span(), "expected struct or enum name"));
    };

    let shape = if kind == "struct" {
        Shape::Struct(parse_struct_fields(&mut tokens)?)
    } else {
        let Some(TokenTree::Group(body)) = tokens.next() else {
            return Err((name.span(), "expected enum body `{ ... }`"));
        };
        if body.delimiter() != Delimiter::Brace {
            return Err((body.span(), "expected enum body `{ ... }`"));
        }
        Shape::Enum(parse_enum_variants(&body, &opts)?)
    };

    emit_impl(&name, &opts, &shape)
}

fn parse_opts(tokens: &mut Tokens) -> Result<CustomIdOpts, Error> {
    let mut crate_path = default_discord_crate_path();
    let mut prefix: Option<(String, Span)> = None;
    let mut separator = String::from(":");

    for attr in attributes(tokens) {
        let mut inner = attr.stream().into_iter().peekable();
        if !is_ident(inner.peek(), "custom_id") {
            continue;
        }
        inner.next();
        let Some(TokenTree::Group(args)) = inner.next() else {
            return Err((attr.span(), "expected `#[custom_id(prefix = \"...\")]`"));
        };
        let mut items = args.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err((key.span(), "expected `=` after option name"));
            }
            if is_ident(Some(&key), "prefix") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal for `prefix`"));
                };
                prefix = Some((parse_string_literal(&v)?, v.span()));
            } else if is_ident(Some(&key), "separator") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal for `separator`"));
                };
                separator = parse_string_literal(&v)?;
            } else if is_ident(Some(&key), "crate") {
                let mut collected = String::new();
                while let Some(next) = items.peek() {
                    if matches!(next, TokenTree::Punct(p) if p.as_char() == ',') {
                        break;
                    }
                    if let Some(tok) = items.next() {
                        collected.push_str(&tok.to_string());
                    }
                }
                if collected.is_empty() {
                    return Err((key.span(), "expected crate path"));
                }
                crate_path = collected;
            } else {
                return Err((key.span(), "unknown option in `#[custom_id(...)]`"));
            }
            let _ = items.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
        }
    }

    let (prefix, pspan) = prefix.ok_or((
        Span::call_site(),
        "CustomId requires `#[custom_id(prefix = \"...\")]`",
    ))?;
    if prefix.is_empty() {
        return Err((pspan, "`prefix` in `#[custom_id(...)]` cannot be empty"));
    }
    if separator.is_empty() {
        return Err((pspan, "`separator` in `#[custom_id(...)]` cannot be empty"));
    }
    if prefix.contains(&separator) {
        return Err((
            pspan,
            "`prefix` in `#[custom_id(...)]` cannot contain the separator; remove the separator from `prefix` or set a different `separator = \"...\"`",
        ));
    }
    if prefix.len() > MAX_CUSTOM_ID_BYTES {
        return Err((
            pspan,
            "`prefix` exceeds Discord's 100-byte custom_id limit; shorten `#[custom_id(prefix = \"...\")]` to <= 100 bytes",
        ));
    }
    Ok(CustomIdOpts {
        crate_path,
        prefix,
        separator,
    })
}

fn parse_struct_fields(tokens: &mut Tokens) -> Result<FieldList, Error> {
    match tokens.peek() {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
            let Some(TokenTree::Group(g)) = tokens.next() else {
                return Ok(FieldList::Unit);
            };
            let count = count_tuple_fields(&g);
            Ok(FieldList::Tuple(count))
        }
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => {
            let Some(TokenTree::Group(g)) = tokens.next() else {
                return Ok(FieldList::Unit);
            };
            Ok(FieldList::Named(parse_named_field_idents(&g)?))
        }
        _ => Ok(FieldList::Unit),
    }
}

fn count_tuple_fields(g: &Group) -> usize {
    let items = g.stream().into_iter().peekable();
    let mut count = 0_usize;
    let mut depth = 0_usize;
    let mut has_tokens = false;
    for tok in items {
        match &tok {
            TokenTree::Punct(p) if p.as_char() == '<' => depth += 1,
            TokenTree::Punct(p) if p.as_char() == '>' => depth = depth.saturating_sub(1),
            TokenTree::Punct(p) if p.as_char() == ',' && depth == 0 => {
                if has_tokens {
                    count += 1;
                    has_tokens = false;
                }
            }
            _ => has_tokens = true,
        }
    }
    if has_tokens {
        count += 1;
    }
    count
}

fn parse_named_field_idents(g: &Group) -> Result<Vec<String>, Error> {
    let mut items = g.stream().into_iter().peekable();
    let mut names = Vec::new();
    while items.peek().is_some() {
        for _ in attributes(&mut items) {}
        if is_ident(items.peek(), "pub") {
            items.next();
            if let Some(TokenTree::Group(pg)) = items.peek()
                && pg.delimiter() == Delimiter::Parenthesis
            {
                items.next();
            }
        }
        let Some(TokenTree::Ident(id)) = items.next() else {
            return Err((g.span(), "expected field name"));
        };
        names.push(id.to_string());
        let mut depth = 0_usize;
        for tok in items.by_ref() {
            match tok {
                TokenTree::Punct(p) if p.as_char() == '<' => depth += 1,
                TokenTree::Punct(p) if p.as_char() == '>' => depth = depth.saturating_sub(1),
                TokenTree::Punct(p) if p.as_char() == ',' && depth == 0 => break,
                _ => {}
            }
        }
    }
    Ok(names)
}

fn parse_enum_variants(body: &Group, opts: &CustomIdOpts) -> Result<Vec<VariantDef>, Error> {
    let mut items = body.stream().into_iter().peekable();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(ident)) = items.next() else {
            return Err((body.span(), "expected enum variant"));
        };
        let fields = parse_struct_fields(&mut items)?;
        let _ = items.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));

        let mut rename = None;
        for attr in &attrs {
            let mut a = attr.stream().into_iter().peekable();
            if !is_ident(a.peek(), "custom_id") {
                continue;
            }
            a.next();
            if let Some(TokenTree::Group(g)) = a.next() {
                let mut inner = g.stream().into_iter().peekable();
                while let Some(key) = inner.next() {
                    if is_ident(Some(&key), "rename") {
                        let _ = inner.next();
                        if let Some(v) = inner.next() {
                            rename = Some(parse_string_literal(&v)?);
                        }
                    }
                    let _ =
                        inner.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
                }
            }
        }

        let wire_name = rename.unwrap_or_else(|| ident.to_string().to_ascii_lowercase());
        if wire_name.is_empty() || wire_name.contains(&opts.separator) {
            return Err((
                ident.span(),
                "CustomId variant wire name must be non-empty and cannot contain the separator",
            ));
        }
        let static_len = opts.prefix.len() + opts.separator.len() + wire_name.len();
        if static_len > MAX_CUSTOM_ID_BYTES {
            return Err((
                ident.span(),
                "CustomId static prefix + variant name exceeds Discord's 100-byte limit; shorten `prefix` or add `#[custom_id(rename = \"...\")]`",
            ));
        }
        if !seen.insert(wire_name.clone()) {
            return Err((ident.span(), "duplicate CustomId variant wire name"));
        }
        out.push(VariantDef {
            ident: ident.to_string(),
            wire_name,
            fields,
        });
    }
    if out.is_empty() {
        return Err((body.span(), "CustomId enum needs at least one variant"));
    }
    Ok(out)
}

#[expect(
    clippy::too_many_lines,
    reason = "emits CustomId encode/decode implementations for unit, tuple, named structs and enums"
)]
fn emit_impl(name: &Ident, opts: &CustomIdOpts, shape: &Shape) -> Result<TokenStream, Error> {
    let cp = &opts.crate_path;
    let plit = Literal::string(&opts.prefix);
    let slit = Literal::string(&opts.separator);

    let (enc_body, dec_body) = match shape {
        Shape::Struct(fields) => {
            let enc = emit_encode_fields("self", fields, true);
            let dec = emit_decode_fields("Self", fields, 0, cp);
            (enc, dec)
        }
        Shape::Enum(variants) => {
            let mut enc_arms = String::new();
            let mut dec_arms = String::new();
            for v in variants {
                let vident = &v.ident;
                let wlit = Literal::string(&v.wire_name);
                match &v.fields {
                    FieldList::Unit => {
                        let _ = write!(
                            enc_arms,
                            "Self::{vident} => {{ parts.push(::std::string::String::from({wlit})); }}"
                        );
                        let _ = write!(
                            dec_arms,
                            "{wlit} => {{ if rest.len() != 1 {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }} ::core::result::Result::Ok(Self::{vident}) }}"
                        );
                    }
                    FieldList::Tuple(n) => {
                        let pat: Vec<String> = (0..*n).map(|i| format!("f{i}")).collect();
                        let mut pushes =
                            format!("parts.push(::std::string::String::from({wlit}));");
                        let mut parses = Vec::new();
                        for (idx, p) in pat.iter().enumerate() {
                            let _ = write!(
                                pushes,
                                "parts.push(::std::string::ToString::to_string({p}));"
                            );
                            parses.push(format!(
                                "rest[{}].parse().map_err(|_| {cp}::custom_id::CustomIdError::InvalidField)?",
                                idx + 1
                            ));
                        }
                        let _ = write!(
                            enc_arms,
                            "Self::{vident}({}) => {{ {pushes} }}",
                            pat.join(", ")
                        );
                        let expected = n + 1;
                        let _ = write!(
                            dec_arms,
                            "{wlit} => {{ if rest.len() != {expected} {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }} ::core::result::Result::Ok(Self::{vident}({})) }}",
                            parses.join(", ")
                        );
                    }
                    FieldList::Named(names) => {
                        let mut pushes =
                            format!("parts.push(::std::string::String::from({wlit}));");
                        let mut parses = Vec::new();
                        for (idx, fname) in names.iter().enumerate() {
                            let _ = write!(
                                pushes,
                                "parts.push(::std::string::ToString::to_string({fname}));"
                            );
                            parses.push(format!(
                                "{fname}: rest[{}].parse().map_err(|_| {cp}::custom_id::CustomIdError::InvalidField)?",
                                idx + 1
                            ));
                        }
                        let _ = write!(
                            enc_arms,
                            "Self::{vident} {{ {} }} => {{ {pushes} }}",
                            names.join(", ")
                        );
                        let expected = names.len() + 1;
                        let _ = write!(
                            dec_arms,
                            "{wlit} => {{ if rest.len() != {expected} {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }} ::core::result::Result::Ok(Self::{vident} {{ {} }}) }}",
                            parses.join(", ")
                        );
                    }
                }
            }
            let enc = format!("match self {{ {enc_arms} }}");
            let dec = format!(
                "if rest.is_empty() {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }}\
                 match rest[0] {{\
                     {dec_arms}\
                     _ => ::core::result::Result::Err({cp}::custom_id::CustomIdError::UnknownVariant),\
                 }}"
            );
            (enc, dec)
        }
    };

    let code = format!(
        "impl {cp}::custom_id::CustomId for {name} {{\
            const PREFIX: &'static str = {plit};\
            const SEPARATOR: &'static str = {slit};\
            fn encode(&self) -> ::core::result::Result<::std::string::String, {cp}::custom_id::CustomIdError> {{\
                let mut parts: ::std::vec::Vec<::std::string::String> = ::std::vec![::std::string::String::from(Self::PREFIX)];\
                {enc_body}\
                for part in &parts[1..] {{\
                    if part.contains(Self::SEPARATOR) {{\
                        return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ContainsSeparator);\
                    }}\
                }}\
                let encoded = parts.join(Self::SEPARATOR);\
                if encoded.len() > {MAX_CUSTOM_ID_BYTES} {{\
                    return ::core::result::Result::Err({cp}::custom_id::CustomIdError::TooLong(encoded.len()));\
                }}\
                ::core::result::Result::Ok(encoded)\
            }}\
            fn decode(raw: &str) -> ::core::result::Result<Self, {cp}::custom_id::CustomIdError> {{\
                let mut segs = raw.split(Self::SEPARATOR);\
                let Some(prefix) = segs.next() else {{\
                    return ::core::result::Result::Err({cp}::custom_id::CustomIdError::PrefixMismatch);\
                }};\
                if prefix != Self::PREFIX {{\
                    return ::core::result::Result::Err({cp}::custom_id::CustomIdError::PrefixMismatch);\
                }}\
                let rest: ::std::vec::Vec<&str> = segs.collect();\
                {dec_body}\
            }}\
        }}"
    );
    code.parse()
        .map_err(|_| (name.span(), "internal CustomId codegen failure"))
}

fn emit_encode_fields(binding: &str, fields: &FieldList, _is_struct: bool) -> String {
    match fields {
        FieldList::Unit => String::new(),
        FieldList::Tuple(n) => {
            let mut out = String::new();
            for i in 0..*n {
                let _ = write!(
                    out,
                    "parts.push(::std::string::ToString::to_string(&{binding}.{i}));"
                );
            }
            out
        }
        FieldList::Named(names) => {
            let mut out = String::new();
            for n in names {
                let _ = write!(
                    out,
                    "parts.push(::std::string::ToString::to_string(&{binding}.{n}));"
                );
            }
            out
        }
    }
}

fn emit_decode_fields(ctor: &str, fields: &FieldList, offset: usize, cp: &str) -> String {
    match fields {
        FieldList::Unit => format!(
            "if rest.len() != {offset} {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }}\
             ::core::result::Result::Ok({ctor})"
        ),
        FieldList::Tuple(n) => {
            let expected = offset + n;
            let parses: Vec<String> = (0..*n)
                .map(|i| {
                    format!(
                        "rest[{}].parse().map_err(|_| {cp}::custom_id::CustomIdError::InvalidField)?",
                        offset + i
                    )
                })
                .collect();
            format!(
                "if rest.len() != {expected} {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }}\
                 ::core::result::Result::Ok({ctor}({}))",
                parses.join(", ")
            )
        }
        FieldList::Named(names) => {
            let expected = offset + names.len();
            let parses: Vec<String> = names
                .iter()
                .enumerate()
                .map(|(i, fname)| {
                    format!(
                        "{fname}: rest[{}].parse().map_err(|_| {cp}::custom_id::CustomIdError::InvalidField)?",
                        offset + i
                    )
                })
                .collect();
            format!(
                "if rest.len() != {expected} {{ return ::core::result::Result::Err({cp}::custom_id::CustomIdError::ArityMismatch); }}\
                 ::core::result::Result::Ok({ctor} {{ {} }})",
                parses.join(", ")
            )
        }
    }
}
