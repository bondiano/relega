//! Implementation of `#[derive(CallbackData)]` (zero-dependency pure `proc_macro`).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use proc_macro::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

const MAX_CALLBACK_BYTES: usize = 64;

struct CallbackOpts {
    crate_path: String,
    prefix: String,
    separator: String,
}

enum FieldList {
    Unit,
    Tuple(usize),
    Named(Vec<String>),
}

struct EnumVariant {
    ident: String,
    wire_name: String,
    fields: FieldList,
}

enum Shape {
    Struct(FieldList),
    Enum(Vec<EnumVariant>),
}

pub(crate) fn expand_callback_data(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let opts = parse_container_opts(&mut tokens)?;

    // Skip visibility (`pub`, `pub(crate)`, etc.).
    if is_ident(tokens.peek(), "pub") {
        tokens.next();
        if let Some(TokenTree::Group(g)) = tokens.peek()
            && g.delimiter() == Delimiter::Parenthesis
        {
            tokens.next();
        }
    }

    let Some(TokenTree::Ident(kind_kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "CallbackData can only be derived for a struct or enum",
        ));
    };
    let kind_str = kind_kw.to_string();
    if kind_str != "struct" && kind_str != "enum" {
        return Err((
            kind_kw.span(),
            "CallbackData can only be derived for a struct or enum",
        ));
    }

    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((kind_kw.span(), "expected struct or enum name"));
    };

    // Reject generic parameters.
    if matches!(tokens.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '<') {
        let span = tokens.peek().map_or_else(Span::call_site, TokenTree::span);
        return Err((
            span,
            "CallbackData requires a concrete (non-generic) struct or enum",
        ));
    }

    let shape = if kind_str == "struct" {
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

    Ok(emit_impl(&name, &opts, &shape))
}

fn parse_container_opts(tokens: &mut Tokens) -> Result<CallbackOpts, Error> {
    let mut crate_path = String::from("::relega::telegram");
    let mut prefix: Option<(String, Span)> = None;
    let mut separator = String::from(":");

    for attr in attributes(tokens) {
        let mut inner = attr.stream().into_iter().peekable();
        if !is_ident(inner.peek(), "callback") {
            continue;
        }
        inner.next();
        let Some(TokenTree::Group(args)) = inner.next() else {
            return Err((attr.span(), "expected `#[callback(prefix = \"...\")]`"));
        };
        if args.delimiter() != Delimiter::Parenthesis {
            return Err((args.span(), "expected parenthesized `#[callback(...)]`"));
        }
        let mut items = args.stream().into_iter().peekable();
        while let Some(key_tok) = items.next() {
            let TokenTree::Ident(key) = key_tok else {
                return Err((
                    key_tok.span(),
                    "expected option name inside `#[callback(...)]`",
                ));
            };
            let key_str = key.to_string();
            let Some(eq) = items.next() else {
                return Err((key.span(), "expected `=` after option name"));
            };
            if !matches!(&eq, TokenTree::Punct(p) if p.as_char() == '=') {
                return Err((eq.span(), "expected `=` after option name"));
            }
            match key_str.as_str() {
                "prefix" => {
                    let Some(lit) = items.next() else {
                        return Err((key.span(), "expected string literal for `prefix`"));
                    };
                    let span = lit.span();
                    let val = parse_string_literal(&lit)?;
                    prefix = Some((val, span));
                }
                "separator" => {
                    let Some(lit) = items.next() else {
                        return Err((key.span(), "expected string literal for `separator`"));
                    };
                    separator = parse_string_literal(&lit)?;
                }
                "crate" => {
                    crate_path = parse_path_value(&mut items, key.span())?;
                }
                _ => {
                    return Err((
                        key.span(),
                        "unknown `#[callback(...)]` option; expected `prefix`, `separator`, or `crate`",
                    ));
                }
            }
            if let Some(comma) = items.peek()
                && matches!(comma, TokenTree::Punct(p) if p.as_char() == ',')
            {
                items.next();
            }
        }
    }

    let Some((prefix_str, prefix_span)) = prefix else {
        return Err((
            Span::call_site(),
            "CallbackData requires `#[callback(prefix = \"...\")]`",
        ));
    };
    validate_separator(&separator, prefix_span)?;
    validate_component(&prefix_str, &separator, prefix_span)?;

    Ok(CallbackOpts {
        crate_path,
        prefix: prefix_str,
        separator,
    })
}

fn parse_path_value(tokens: &mut Tokens, span: Span) -> Result<String, Error> {
    let mut path = String::new();
    while let Some(tok) = tokens.peek() {
        if matches!(tok, TokenTree::Punct(p) if p.as_char() == ',') {
            break;
        }
        let Some(tok) = tokens.next() else {
            break;
        };
        match tok {
            TokenTree::Ident(id) => path.push_str(&id.to_string()),
            TokenTree::Punct(p) if p.as_char() == ':' => path.push(':'),
            other => return Err((other.span(), "expected Rust module path for `crate`")),
        }
    }
    if path.is_empty() {
        return Err((span, "expected Rust module path for `crate`"));
    }
    Ok(path)
}

fn validate_separator(separator: &str, span: Span) -> Result<(), Error> {
    if separator.is_empty() {
        return Err((span, "callback `separator` must be non-empty"));
    }
    Ok(())
}

fn has_separator_collision(component: &str, separator: &str) -> bool {
    let trailing = format!("{component}{separator}");
    if trailing.find(separator) != Some(component.len()) {
        return true;
    }
    let leading = format!("{separator}{component}");
    leading.rfind(separator) != Some(0)
}

fn validate_component(value: &str, separator: &str, span: Span) -> Result<(), Error> {
    if value.is_empty() || has_separator_collision(value, separator) {
        return Err((
            span,
            "callback prefix and variant names must be non-empty and must not contain or overlap the separator",
        ));
    }
    if value.len() > MAX_CALLBACK_BYTES {
        return Err((
            span,
            "callback prefix or variant name exceeds Telegram's 64-byte UTF-8 limit; shorten `prefix` or add `#[callback(rename = \"...\")]`",
        ));
    }
    Ok(())
}

fn parse_struct_fields(tokens: &mut Tokens) -> Result<FieldList, Error> {
    match tokens.next() {
        Some(TokenTree::Punct(p)) if p.as_char() == ';' => Ok(FieldList::Unit),
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
            Ok(FieldList::Tuple(count_tuple_fields(&g)))
        }
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => {
            Ok(FieldList::Named(collect_named_fields(&g)?))
        }
        other => Err((
            other.map_or_else(Span::call_site, |t| t.span()),
            "expected struct fields or `;`",
        )),
    }
}

fn parse_enum_variants(body: &Group, opts: &CallbackOpts) -> Result<Vec<EnumVariant>, Error> {
    let mut items = body.stream().into_iter().peekable();
    let mut variants = Vec::new();
    let mut seen_wires = BTreeSet::new();

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(ident)) = items.next() else {
            return Err((body.span(), "expected enum variant identifier"));
        };
        let rename = parse_variant_rename(&attrs)?;
        let fields = match items.peek() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
                let Some(TokenTree::Group(g)) = items.next() else {
                    break;
                };
                FieldList::Tuple(count_tuple_fields(&g))
            }
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => {
                let Some(TokenTree::Group(g)) = items.next() else {
                    break;
                };
                FieldList::Named(collect_named_fields(&g)?)
            }
            _ => FieldList::Unit,
        };
        if let Some(tok) = items.peek() {
            if matches!(tok, TokenTree::Punct(p) if p.as_char() == ',') {
                items.next();
            } else {
                return Err((
                    tok.span(),
                    "CallbackData enum variants cannot have explicit discriminants",
                ));
            }
        }

        let ident_str = ident.to_string();
        let wire_name = rename.unwrap_or_else(|| to_snake_case(&ident_str));
        validate_component(&wire_name, &opts.separator, ident.span())?;
        if opts.prefix.len() + opts.separator.len() + wire_name.len() > MAX_CALLBACK_BYTES {
            return Err((
                ident.span(),
                "callback prefix + separator + variant wire name exceeds Telegram's 64-byte limit; shorten `prefix` or add `#[callback(rename = \"...\")]`",
            ));
        }
        if !seen_wires.insert(wire_name.clone()) {
            return Err((ident.span(), "duplicate CallbackData variant wire name"));
        }
        variants.push(EnumVariant {
            ident: ident_str,
            wire_name,
            fields,
        });
    }

    if variants.is_empty() {
        return Err((body.span(), "CallbackData enum needs at least one variant"));
    }
    Ok(variants)
}

fn parse_variant_rename(attrs: &[Group]) -> Result<Option<String>, Error> {
    let mut rename = None;
    for attr in attrs {
        let mut inner = attr.stream().into_iter().peekable();
        if !is_ident(inner.peek(), "callback") {
            continue;
        }
        inner.next();
        let Some(TokenTree::Group(args)) = inner.next() else {
            return Err((attr.span(), "expected `#[callback(rename = \"...\")]`"));
        };
        let mut items = args.stream().into_iter().peekable();
        while let Some(tok) = items.next() {
            let TokenTree::Ident(key) = tok else {
                return Err((
                    tok.span(),
                    "expected `rename` inside variant `#[callback(...)]`",
                ));
            };
            if key.to_string() != "rename" {
                return Err((
                    key.span(),
                    "only `rename = \"...\"` is supported on variants",
                ));
            }
            let Some(eq) = items.next() else {
                return Err((key.span(), "expected `=` after `rename`"));
            };
            if !matches!(&eq, TokenTree::Punct(p) if p.as_char() == '=') {
                return Err((eq.span(), "expected `=` after `rename`"));
            }
            let Some(lit) = items.next() else {
                return Err((key.span(), "expected string literal for `rename`"));
            };
            rename = Some(parse_string_literal(&lit)?);
            if matches!(items.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                items.next();
            }
        }
    }
    Ok(rename)
}

fn count_tuple_fields(group: &Group) -> usize {
    let mut count = 0_usize;
    let mut depth = 0_usize;
    let mut saw_token = false;
    for tok in group.stream() {
        match &tok {
            TokenTree::Punct(p) if p.as_char() == '<' => {
                depth += 1;
                saw_token = true;
            }
            TokenTree::Punct(p) if p.as_char() == '>' => {
                depth = depth.saturating_sub(1);
                saw_token = true;
            }
            TokenTree::Punct(p) if p.as_char() == ',' && depth == 0 => {
                if saw_token {
                    count += 1;
                    saw_token = false;
                }
            }
            _ => saw_token = true,
        }
    }
    if saw_token {
        count += 1;
    }
    count
}

fn collect_named_fields(group: &Group) -> Result<Vec<String>, Error> {
    let mut fields = Vec::new();
    let mut items = group.stream().into_iter().peekable();
    while items.peek().is_some() {
        let _attrs: Vec<Group> = attributes(&mut items).collect();
        if is_ident(items.peek(), "pub") {
            items.next();
            if let Some(TokenTree::Group(g)) = items.peek()
                && g.delimiter() == Delimiter::Parenthesis
            {
                items.next();
            }
        }
        let Some(TokenTree::Ident(field_ident)) = items.next() else {
            return Err((group.span(), "expected named field identifier"));
        };
        fields.push(field_ident.to_string());
        // Consume until top-level `,` or end of group.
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
    Ok(fields)
}

fn to_snake_case(ident: &str) -> String {
    let clean = ident.strip_prefix("r#").unwrap_or(ident);
    let mut out = String::with_capacity(clean.len() + 4);
    let chars: Vec<char> = clean.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                let prev = chars[idx - 1];
                let next_lower = chars.get(idx + 1).is_some_and(char::is_ascii_lowercase);
                if prev.is_ascii_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_ascii_uppercase() && next_lower)
                {
                    out.push('_');
                }
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn emit_impl(name: &Ident, opts: &CallbackOpts, shape: &Shape) -> TokenStream {
    let root = &opts.crate_path;
    let prefix_lit = Literal::string(&opts.prefix);
    let sep_lit = Literal::string(&opts.separator);

    let (pack_body, unpack_body) = match shape {
        Shape::Struct(fields) => emit_struct_bodies(name, fields),
        Shape::Enum(variants) => emit_enum_bodies(root, variants),
    };

    let code = format!(
        "#[allow(clippy::all, clippy::pedantic)]
        impl {root}::keyboard::CallbackData for {name} {{
            const PREFIX: &'static str = {prefix_lit};
            const SEPARATOR: &'static str = {sep_lit};

            fn pack(&self) -> ::core::result::Result<{root}::keyboard::CallbackString, {root}::keyboard::KeyboardError> {{
                let mut __writer = {root}::keyboard::CallbackDataWriter::new(Self::PREFIX, Self::SEPARATOR)?;
                {pack_body}
                __writer.finish()
            }}

            fn unpack(raw: &str) -> ::core::result::Result<::core::option::Option<Self>, {root}::keyboard::KeyboardError> {{
                let ::core::option::Option::Some(mut __reader) =
                    {root}::keyboard::CallbackDataReader::new(raw, Self::PREFIX, Self::SEPARATOR)?
                else {{
                    return ::core::result::Result::Ok(::core::option::Option::None);
                }};
                {unpack_body}
            }}
        }}"
    );
    code.parse()
        .expect("generated CallbackData impl is valid Rust")
}

fn emit_struct_bodies(name: &Ident, fields: &FieldList) -> (String, String) {
    let mut pack = String::new();
    let mut unpack = String::new();
    match fields {
        FieldList::Unit => {
            let _ = write!(
                unpack,
                "__reader.finish()?; ::core::result::Result::Ok(::core::option::Option::Some({name}))"
            );
        }
        FieldList::Tuple(n) => {
            let mut parsed = Vec::with_capacity(*n);
            for i in 0..*n {
                let _ = writeln!(pack, "__writer.push(&self.{i})?;");
                let _ = writeln!(unpack, "let __f{i} = __reader.parse()?;");
                parsed.push(format!("__f{i}"));
            }
            let _ = write!(
                unpack,
                "__reader.finish()?; ::core::result::Result::Ok(::core::option::Option::Some({name}({})))",
                parsed.join(", ")
            );
        }
        FieldList::Named(names) => {
            for field in names {
                let _ = writeln!(pack, "__writer.push(&self.{field})?;");
                let _ = writeln!(unpack, "let {field} = __reader.parse()?;");
            }
            let _ = write!(
                unpack,
                "__reader.finish()?; ::core::result::Result::Ok(::core::option::Option::Some({name} {{ {} }}))",
                names.join(", ")
            );
        }
    }
    (pack, unpack)
}

fn emit_enum_bodies(root: &str, variants: &[EnumVariant]) -> (String, String) {
    let mut pack_arms = String::new();
    let mut unpack_arms = String::new();

    for v in variants {
        let ident = &v.ident;
        let wire_lit = Literal::string(&v.wire_name);
        match &v.fields {
            FieldList::Unit => {
                let _ = writeln!(
                    pack_arms,
                    "Self::{ident} => {{ __writer.push(&{wire_lit})?; }}"
                );
                let _ = writeln!(
                    unpack_arms,
                    "{wire_lit} => {{ __reader.finish()?; ::core::result::Result::Ok(::core::option::Option::Some(Self::{ident})) }}"
                );
            }
            FieldList::Tuple(n) => {
                let bindings: Vec<String> = (0..*n).map(|i| format!("__f{i}")).collect();
                let mut pushes = format!("__writer.push(&{wire_lit})?; ");
                let mut parses = String::new();
                for b in &bindings {
                    let _ = write!(pushes, "__writer.push({b})?; ");
                    let _ = write!(parses, "let {b} = __reader.parse()?; ");
                }
                let joined = bindings.join(", ");
                let _ = writeln!(pack_arms, "Self::{ident}({joined}) => {{ {pushes} }}");
                let _ = writeln!(
                    unpack_arms,
                    "{wire_lit} => {{ {parses} __reader.finish()?; ::core::result::Result::Ok(::core::option::Option::Some(Self::{ident}({joined}))) }}"
                );
            }
            FieldList::Named(names) => {
                let mut pushes = format!("__writer.push(&{wire_lit})?; ");
                let mut parses = String::new();
                for field in names {
                    let _ = write!(pushes, "__writer.push({field})?; ");
                    let _ = write!(parses, "let {field} = __reader.parse()?; ");
                }
                let joined = names.join(", ");
                let _ = writeln!(pack_arms, "Self::{ident} {{ {joined} }} => {{ {pushes} }}");
                let _ = writeln!(
                    unpack_arms,
                    "{wire_lit} => {{ {parses} __reader.finish()?; ::core::result::Result::Ok(::core::option::Option::Some(Self::{ident} {{ {joined} }})) }}"
                );
            }
        }
    }

    let pack = format!("match self {{ {pack_arms} }}");
    let unpack = format!(
        "let __variant = __reader.next_raw()?;
         match __variant {{
             {unpack_arms}
             _ => ::core::result::Result::Err({root}::keyboard::KeyboardError::InvalidPayload),
         }}"
    );
    (pack, unpack)
}
