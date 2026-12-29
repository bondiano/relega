//! Zero-dep proc-macros for Relega Omni-Channel:
//! - `#[derive(OmniCommands)]`
//! - `#[derive(OmniForm)]`
//! - `omni_dialog!`

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::iter::Peekable;

use proc_macro::token_stream::IntoIter;
use proc_macro::{Delimiter, Group, Ident, Literal, Spacing, Span, TokenStream, TokenTree};

type Error = (Span, &'static str);

fn to_snake_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, ch) in s.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_string_lit(tt: &TokenTree) -> Result<String, Error> {
    let raw = tt.to_string();
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err((tt.span(), "expected string literal"));
    };
    Ok(inner
        .replace("\\\"", "\"")
        .replace("\\n", "\n")
        .replace("\\\\", "\\"))
}

fn is_option_type(ty: &str) -> bool {
    let trimmed = ty.trim();
    trimmed.starts_with("Option<")
        || trimmed.starts_with("Option <")
        || trimmed.starts_with("::core::option::Option<")
        || trimmed.starts_with("std::option::Option<")
}

fn unwrap_option_inner(ty: &str) -> Option<&str> {
    let trimmed = ty.trim();
    let open = trimmed.find('<')?;
    let head = trimmed[..open].trim();
    if matches!(
        head,
        "Option" | "::core::option::Option" | "core::option::Option" | "std::option::Option"
    ) && trimmed.ends_with('>')
    {
        Some(trimmed[open + 1..trimmed.len() - 1].trim())
    } else {
        None
    }
}

fn is_string_type(ty: &str) -> bool {
    let inner = unwrap_option_inner(ty).unwrap_or_else(|| ty.trim());
    let compact: String = inner.chars().filter(|c| !c.is_whitespace()).collect();
    matches!(
        compact.as_str(),
        "String" | "std::string::String" | "::std::string::String" | "alloc::string::String"
    )
}

fn opt_str_expr(opt: Option<&str>) -> String {
    match opt {
        Some(s) => format!("::core::option::Option::Some({})", Literal::string(s)),
        None => String::from("::core::option::Option::None"),
    }
}

fn collect_until_semi(it: &mut Peekable<IntoIter>) -> Result<String, Error> {
    let mut out = String::new();
    let mut found = false;
    let mut prev_joint = false;
    for tok in it.by_ref() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ';') {
            found = true;
            break;
        }
        if !out.is_empty() && !prev_joint {
            out.push(' ');
        }
        prev_joint = matches!(&tok, TokenTree::Punct(p) if p.spacing() == Spacing::Joint);
        out.push_str(&tok.to_string());
    }
    if !found || out.trim().is_empty() {
        return Err((
            Span::call_site(),
            "expected expression terminated by `;` in omni_dialog!",
        ));
    }
    Ok(out)
}

fn collect_type_until_comma_or_end(it: &mut Peekable<IntoIter>) -> String {
    let mut ty_str = String::new();
    let mut depth = 0_i32;
    while let Some(tok) = it.peek() {
        if depth == 0 && matches!(tok, TokenTree::Punct(p) if p.as_char() == ',') {
            let _ = it.next();
            break;
        }
        let Some(tok) = it.next() else { break };
        if let TokenTree::Punct(p) = &tok {
            if p.as_char() == '<' {
                depth += 1;
            } else if p.as_char() == '>' {
                depth -= 1;
            }
        }
        ty_str.push_str(&tok.to_string());
    }
    ty_str
}

fn collect_path_until_comma_or_end(it: &mut Peekable<IntoIter>) -> String {
    let mut out = String::new();
    while let Some(tok) = it.peek() {
        if matches!(tok, TokenTree::Punct(p) if p.as_char() == ',') {
            break;
        }
        let Some(tok) = it.next() else { break };
        out.push_str(&tok.to_string());
    }
    out.trim().to_owned()
}

struct CmdMeta {
    name_override: Option<String>,
    desc: Option<String>,
    desc_key: Option<String>,
}

fn extract_cmd_meta(attrs: &[TokenTree]) -> CmdMeta {
    let mut name_override = None;
    let mut desc = None;
    let mut desc_key = None;
    for attr in attrs {
        let TokenTree::Group(g) = attr else { continue };
        let toks: Vec<TokenTree> = g.stream().into_iter().collect();
        if toks.is_empty() {
            continue;
        }
        let head = toks[0].to_string();
        if head == "doc" && toks.len() >= 3 && toks[1].to_string() == "=" {
            if desc.is_none()
                && let Ok(d) = parse_string_lit(&toks[2])
            {
                let trimmed = d.trim();
                if !trimmed.is_empty() {
                    desc = Some(trimmed.to_owned());
                }
            }
        } else if (head == "command" || head == "omni")
            && toks.len() >= 2
            && let TokenTree::Group(inner) = &toks[1]
        {
            let mut it = inner.stream().into_iter().peekable();
            while let Some(k) = it.next() {
                let key = k.to_string();
                if matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    let _ = it.next();
                    if let Some(val) = it.next()
                        && let Ok(s) = parse_string_lit(&val)
                    {
                        match key.as_str() {
                            "name" => name_override = Some(s),
                            "description" => desc = Some(s),
                            "desc_key" => desc_key = Some(s),
                            _ => {}
                        }
                    }
                }
                if matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = it.next();
                }
            }
        }
    }
    CmdMeta {
        name_override,
        desc,
        desc_key,
    }
}

/// Expand `#[derive(OmniCommands)]` into a `relega_omni::OmniCommand` implementation
/// shared simultaneously across Telegram, Discord, and Web.
#[expect(
    clippy::too_many_lines,
    reason = "single-pass zero-dep parser and code generator for OmniCommands"
)]
pub(crate) fn expand_omni_commands(input: TokenStream) -> Result<TokenStream, Error> {
    let mut it = input.into_iter().peekable();
    let mut enum_ident: Option<Ident> = None;
    let mut body_group = None;

    while let Some(tt) = it.next() {
        if let TokenTree::Ident(ref id) = tt
            && id.to_string() == "enum"
        {
            if let Some(TokenTree::Ident(name)) = it.next() {
                enum_ident = Some(name);
            }
        } else if let TokenTree::Group(g) = tt
            && g.delimiter() == Delimiter::Brace
            && enum_ident.is_some()
        {
            body_group = Some(g);
            break;
        }
    }

    let name = enum_ident.ok_or((
        Span::call_site(),
        "OmniCommands can only be derived on an enum",
    ))?;
    let body = body_group.ok_or((name.span(), "expected enum body"))?;

    let mut vit = body.stream().into_iter().peekable();
    let mut specs_code = String::new();
    let mut parse_arms = String::new();
    let mut seen_names = BTreeSet::new();

    while vit.peek().is_some() {
        let mut attrs = Vec::new();
        while matches!(vit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
            let _ = vit.next();
            if let Some(g) = vit.next() {
                attrs.push(g);
            }
        }
        let Some(TokenTree::Ident(var_ident)) = vit.next() else {
            break;
        };
        let meta = extract_cmd_meta(&attrs);
        let cmd_name = meta
            .name_override
            .unwrap_or_else(|| to_snake_case(&var_ident.to_string()));
        if cmd_name.is_empty() || cmd_name.len() > 32 {
            return Err((
                var_ident.span(),
                "OmniCommands command name must be 1..=32 lowercase ASCII characters",
            ));
        }
        if !cmd_name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            return Err((
                var_ident.span(),
                "OmniCommands command name must use lowercase ASCII letters, digits, `_`, or `-`",
            ));
        }
        if !seen_names.insert(cmd_name.clone()) {
            return Err((var_ident.span(), "duplicate OmniCommands command name"));
        }
        let cmd_desc = meta.desc.unwrap_or_else(|| format!("Run /{cmd_name}"));
        let name_lit = Literal::string(&cmd_name);
        let desc_lit = Literal::string(&cmd_desc);
        let desc_key_expr = opt_str_expr(meta.desc_key.as_deref());

        let mut fields: Vec<(String, String, String, bool)> = Vec::new();
        if let Some(TokenTree::Group(fg)) = vit.peek()
            && fg.delimiter() == Delimiter::Brace
        {
            let Some(TokenTree::Group(fg)) = vit.next() else {
                unreachable!();
            };
            let mut fit = fg.stream().into_iter().peekable();
            while fit.peek().is_some() {
                let mut fattrs = Vec::new();
                while matches!(fit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
                    let _ = fit.next();
                    if let Some(g) = fit.next() {
                        fattrs.push(g);
                    }
                }
                let Some(TokenTree::Ident(fident)) = fit.next() else {
                    break;
                };
                if !matches!(fit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                    return Err((fident.span(), "expected `:` after OmniCommands field name"));
                }
                let ty_str = collect_type_until_comma_or_end(&mut fit);
                let fmeta = extract_cmd_meta(&fattrs);
                let fname = fident.to_string();
                let required = !is_option_type(&ty_str);
                fields.push((
                    fname.clone(),
                    fmeta.desc.unwrap_or_else(|| format!("Argument `{fname}`")),
                    ty_str,
                    required,
                ));
            }
        }
        if matches!(vit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
            let _ = vit.next();
        }

        let mut arg_specs = String::new();
        let mut parse_fields = String::new();
        let total_fields = fields.len();
        for (idx, (fname, fdesc, fty, required)) in fields.iter().enumerate() {
            let flit = Literal::string(fname);
            let fdlit = Literal::string(fdesc);
            let is_last_string = idx + 1 == total_fields && is_string_type(fty);
            let _ = write!(
                arg_specs,
                "::relega_omni::OmniArgSpec {{ name: {flit}, description: {fdlit}, required: {required} }},"
            );
            if is_last_string {
                if *required {
                    let _ = write!(
                        parse_fields,
                        "{fname}: ::relega_omni::event::find_rest_arg(args, {flit}, {idx})\
                            .ok_or(::relega_omni::OmniCommandError::MissingArgument({flit}))?,"
                    );
                } else {
                    let _ = write!(
                        parse_fields,
                        "{fname}: ::relega_omni::event::find_rest_arg(args, {flit}, {idx}),"
                    );
                }
            } else if *required {
                let _ = write!(
                    parse_fields,
                    "{fname}: {{ \
                        let raw = ::relega_omni::event::find_arg(args, {flit}, {idx})\
                            .ok_or(::relega_omni::OmniCommandError::MissingArgument({flit}))?;\
                        raw.parse().map_err(|_| ::relega_omni::OmniCommandError::InvalidArgument {{ name: {flit}, value: raw.to_owned() }})?\
                    }},"
                );
            } else {
                let _ = write!(
                    parse_fields,
                    "{fname}: match ::relega_omni::event::find_arg(args, {flit}, {idx}) {{\
                        ::core::option::Option::Some(raw) => ::core::option::Option::Some(\
                            raw.parse().map_err(|_| ::relega_omni::OmniCommandError::InvalidArgument {{ name: {flit}, value: raw.to_owned() }})?\
                        ),\
                        ::core::option::Option::None => ::core::option::Option::None,\
                    }},"
                );
            }
        }

        let _ = write!(
            specs_code,
            "::relega_omni::OmniCommandSpec {{ name: {name_lit}, description: {desc_lit}, desc_key: {desc_key_expr}, args: &[{arg_specs}] }},"
        );

        if fields.is_empty() {
            let _ = write!(
                parse_arms,
                "{name_lit} => ::core::result::Result::Ok(Self::{var_ident}),"
            );
        } else {
            let _ = write!(
                parse_arms,
                "{name_lit} => ::core::result::Result::Ok(Self::{var_ident} {{ {parse_fields} }}),"
            );
        }
    }

    let code = format!(
        "#[allow(clippy::all, clippy::pedantic, missing_docs)]\n\
        impl ::relega_omni::OmniCommand for {name} {{\
            fn command_specs() -> &'static [::relega_omni::OmniCommandSpec] {{\
                &[{specs_code}]\
            }}\
            fn parse_omni(name: &str, args: &[(::std::string::String, ::std::string::String)]) -> ::core::result::Result<Self, ::relega_omni::OmniCommandError> {{\
                let _ = args;\
                match name {{\
                    {parse_arms}\
                    other => ::core::result::Result::Err(::relega_omni::OmniCommandError::UnknownCommand(::std::string::String::from(other))),\
                }}\
            }}\
        }}"
    );
    code.parse()
        .map_err(|_| (name.span(), "internal OmniCommands codegen failure"))
}

// ---------------------------------------------------------------------------
// #[derive(OmniForm)]
// ---------------------------------------------------------------------------

struct FormFieldMeta {
    ident: Ident,
    ty_str: String,
    required: bool,
    label: String,
    label_key: Option<String>,
    placeholder: Option<String>,
    placeholder_key: Option<String>,
    multiline: bool,
    select_static: Vec<(String, String)>,
    select_keys: Vec<(String, String)>,
    parse_fn: Option<String>,
    validate_fn: Option<String>,
    err: Option<String>,
    err_key: Option<String>,
}

fn parse_select_pairs(group: &Group) -> Result<Vec<(String, String)>, Error> {
    if group.delimiter() != Delimiter::Bracket {
        return Err((group.span(), "expected `[(\"value\", \"label\"), ...]`"));
    }
    let mut out = Vec::new();
    let mut it = group.stream().into_iter().peekable();
    while let Some(tok) = it.next() {
        let TokenTree::Group(pair) = tok else {
            return Err((tok.span(), "expected `(\"value\", \"label\")` tuple"));
        };
        if pair.delimiter() != Delimiter::Parenthesis {
            return Err((pair.span(), "expected `(\"value\", \"label\")` tuple"));
        }
        let mut pit = pair.stream().into_iter();
        let val = parse_string_lit(&pit.next().ok_or((pair.span(), "expected option value"))?)?;
        if !matches!(pit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
            return Err((pair.span(), "expected `,` in select option tuple"));
        }
        let lbl = parse_string_lit(&pit.next().ok_or((pair.span(), "expected option label"))?)?;
        out.push((val, lbl));
        if matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
            let _ = it.next();
        }
    }
    if out.is_empty() {
        return Err((group.span(), "select options list cannot be empty"));
    }
    if out.len() > 25 {
        return Err((
            group.span(),
            "Discord StringSelect supports at most 25 options",
        ));
    }
    Ok(out)
}

#[expect(
    clippy::too_many_lines,
    reason = "parses struct and field attributes for #[derive(OmniForm)] with compile-time limits"
)]
pub(crate) fn expand_omni_form(input: TokenStream) -> Result<TokenStream, Error> {
    let mut it = input.into_iter().peekable();
    let mut struct_attrs = Vec::new();
    let mut struct_ident: Option<Ident> = None;
    let mut body_group = None;

    while let Some(tt) = it.next() {
        match tt {
            TokenTree::Punct(p) if p.as_char() == '#' && struct_ident.is_none() => {
                if let Some(g) = it.next() {
                    struct_attrs.push(g);
                }
            }
            TokenTree::Ident(ref id) if id.to_string() == "struct" => {
                if let Some(TokenTree::Ident(name)) = it.next() {
                    struct_ident = Some(name);
                }
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace && struct_ident.is_some() => {
                body_group = Some(g);
                break;
            }
            _ => {}
        }
    }

    let name = struct_ident.ok_or((
        Span::call_site(),
        "OmniForm can only be derived on a struct with named fields",
    ))?;
    let body = body_group.ok_or((
        name.span(),
        "OmniForm requires a struct with named `{ ... }` fields",
    ))?;

    let mut form_id: Option<String> = None;
    let mut form_title: Option<String> = None;
    let mut form_title_key: Option<String> = None;

    for attr in &struct_attrs {
        let TokenTree::Group(g) = attr else { continue };
        let toks: Vec<TokenTree> = g.stream().into_iter().collect();
        if toks.is_empty() {
            continue;
        }
        let head = toks[0].to_string();
        if head == "doc" && toks.len() >= 3 && toks[1].to_string() == "=" {
            if form_title.is_none()
                && let Ok(d) = parse_string_lit(&toks[2])
            {
                let trimmed = d.trim();
                if !trimmed.is_empty() {
                    form_title = Some(trimmed.to_owned());
                }
            }
        } else if head == "omni_form"
            && toks.len() >= 2
            && let TokenTree::Group(inner) = &toks[1]
        {
            let mut ait = inner.stream().into_iter().peekable();
            while let Some(k) = ait.next() {
                let key = k.to_string();
                if matches!(ait.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    let _ = ait.next();
                    if let Some(val) = ait.next() {
                        let s = parse_string_lit(&val)?;
                        match key.as_str() {
                            "id" => form_id = Some(s),
                            "title" => form_title = Some(s),
                            "title_key" => form_title_key = Some(s),
                            _ => return Err((k.span(), "unknown #[omni_form(...)] attribute key")),
                        }
                    }
                }
                if matches!(ait.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = ait.next();
                }
            }
        }
    }

    let form_id = form_id.unwrap_or_else(|| to_snake_case(&name.to_string()));
    if form_id.is_empty() || form_id.contains([':', '@']) {
        return Err((
            name.span(),
            "OmniForm `id` must be non-empty and cannot contain `:` or `@`",
        ));
    }
    let form_title = form_title.unwrap_or_else(|| name.to_string());

    let mut fields = Vec::new();
    let mut fit = body.stream().into_iter().peekable();
    while fit.peek().is_some() {
        let mut fattrs = Vec::new();
        while matches!(fit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
            let _ = fit.next();
            if let Some(g) = fit.next() {
                fattrs.push(g);
            }
        }
        if matches!(fit.peek(), Some(TokenTree::Ident(id)) if id.to_string() == "pub") {
            let _ = fit.next();
            if matches!(fit.peek(), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis)
            {
                let _ = fit.next();
            }
        }
        let Some(TokenTree::Ident(fident)) = fit.next() else {
            break;
        };
        if !matches!(fit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return Err((fident.span(), "expected `:` after OmniForm field name"));
        }
        let ty_str = collect_type_until_comma_or_end(&mut fit);
        let required = !is_option_type(&ty_str);

        let mut label: Option<String> = None;
        let mut label_key: Option<String> = None;
        let mut placeholder: Option<String> = None;
        let mut placeholder_key: Option<String> = None;
        let mut multiline = false;
        let mut select_static = Vec::new();
        let mut select_keys = Vec::new();
        let mut parse_fn: Option<String> = None;
        let mut validate_fn: Option<String> = None;
        let mut err: Option<String> = None;
        let mut err_key: Option<String> = None;

        for attr in &fattrs {
            let TokenTree::Group(g) = attr else { continue };
            let toks: Vec<TokenTree> = g.stream().into_iter().collect();
            if toks.is_empty() {
                continue;
            }
            let head = toks[0].to_string();
            if head == "doc" && toks.len() >= 3 && toks[1].to_string() == "=" {
                if label.is_none()
                    && let Ok(d) = parse_string_lit(&toks[2])
                {
                    let trimmed = d.trim();
                    if !trimmed.is_empty() {
                        label = Some(trimmed.to_owned());
                    }
                }
            } else if head == "field"
                && toks.len() >= 2
                && let TokenTree::Group(inner) = &toks[1]
            {
                let mut ait = inner.stream().into_iter().peekable();
                while let Some(k) = ait.next() {
                    let key = k.to_string();
                    if key == "multiline" {
                        multiline = true;
                    } else if matches!(ait.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '=')
                    {
                        let _ = ait.next();
                        match key.as_str() {
                            "label" => {
                                let val = ait.next().ok_or((k.span(), "expected string"))?;
                                label = Some(parse_string_lit(&val)?);
                            }
                            "label_key" => {
                                let val = ait.next().ok_or((k.span(), "expected string"))?;
                                label_key = Some(parse_string_lit(&val)?);
                            }
                            "placeholder" => {
                                let val = ait.next().ok_or((k.span(), "expected string"))?;
                                placeholder = Some(parse_string_lit(&val)?);
                            }
                            "placeholder_key" => {
                                let val = ait.next().ok_or((k.span(), "expected string"))?;
                                placeholder_key = Some(parse_string_lit(&val)?);
                            }
                            "err" => {
                                let val = ait.next().ok_or((k.span(), "expected string"))?;
                                err = Some(parse_string_lit(&val)?);
                            }
                            "err_key" => {
                                let val = ait.next().ok_or((k.span(), "expected string"))?;
                                err_key = Some(parse_string_lit(&val)?);
                            }
                            "select" => {
                                let Some(TokenTree::Group(sg)) = ait.next() else {
                                    return Err((
                                        k.span(),
                                        "expected `[(\"val\", \"label\"), ...]`",
                                    ));
                                };
                                select_static = parse_select_pairs(&sg)?;
                            }
                            "select_keys" => {
                                let Some(TokenTree::Group(sg)) = ait.next() else {
                                    return Err((
                                        k.span(),
                                        "expected `[(\"val\", \"i18n.key\"), ...]`",
                                    ));
                                };
                                select_keys = parse_select_pairs(&sg)?;
                            }
                            "parse" => {
                                let path = collect_path_until_comma_or_end(&mut ait);
                                if path.is_empty() {
                                    return Err((k.span(), "expected parser function path"));
                                }
                                parse_fn = Some(path);
                            }
                            "validate" => {
                                let path = collect_path_until_comma_or_end(&mut ait);
                                if path.is_empty() {
                                    return Err((k.span(), "expected validator function path"));
                                }
                                validate_fn = Some(path);
                            }
                            _ => return Err((k.span(), "unknown #[field(...)] attribute key")),
                        }
                    } else {
                        return Err((k.span(), "unexpected #[field(...)] token"));
                    }
                    if matches!(ait.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                        let _ = ait.next();
                    }
                }
            }
        }

        if !select_static.is_empty() && !select_keys.is_empty() {
            return Err((
                fident.span(),
                "#[field(...)] cannot specify both `select` and `select_keys`",
            ));
        }

        let label_str = label.unwrap_or_else(|| fident.to_string());
        fields.push(FormFieldMeta {
            ident: fident,
            ty_str,
            required,
            label: label_str,
            label_key,
            placeholder,
            placeholder_key,
            multiline,
            select_static,
            select_keys,
            parse_fn,
            validate_fn,
            err,
            err_key,
        });
    }

    if fields.is_empty() {
        return Err((name.span(), "OmniForm requires at least 1 field"));
    }
    if fields.len() > 5 {
        return Err((
            name.span(),
            "OmniForm supports at most 5 fields for Discord Modals V2 compatibility",
        ));
    }

    let id_lit = Literal::string(&form_id);
    let title_expr = format!(
        "ctx.t_or({}, {})",
        opt_str_expr(form_title_key.as_deref()),
        Literal::string(&form_title)
    );

    let mut build_fields_code = String::new();
    let mut validate_arms = String::new();
    let mut parse_struct_fields = String::new();

    for f in &fields {
        let fname = f.ident.to_string();
        let field_id_lit = Literal::string(&fname);
        let lbl_expr = format!(
            "ctx.t_or({}, {})",
            opt_str_expr(f.label_key.as_deref()),
            Literal::string(&f.label)
        );
        let ph_expr = match (&f.placeholder_key, &f.placeholder) {
            (Some(k), Some(fb)) => format!(
                "::core::option::Option::Some(ctx.t_or(::core::option::Option::Some({}), {}))",
                Literal::string(k),
                Literal::string(fb)
            ),
            (Some(k), None) => format!(
                "::core::option::Option::Some(ctx.t({}))",
                Literal::string(k)
            ),
            (None, Some(fb)) => format!(
                "::core::option::Option::Some(::std::string::String::from({}))",
                Literal::string(fb)
            ),
            (None, None) => String::from("::core::option::Option::None"),
        };

        let kind_expr = if !f.select_static.is_empty() {
            let mut opts = String::new();
            for (val, lbl) in &f.select_static {
                let _ = write!(
                    opts,
                    "::relega_omni::OmniSelectOption::new({}, {}),",
                    Literal::string(val),
                    Literal::string(lbl)
                );
            }
            format!("::relega_omni::OmniFormFieldKind::Select {{ options: ::std::vec![{opts}] }}")
        } else if !f.select_keys.is_empty() {
            let mut opts = String::new();
            for (val, key) in &f.select_keys {
                let _ = write!(
                    opts,
                    "::relega_omni::OmniSelectOption::new({}, ctx.t_or(::core::option::Option::Some({}), {})),",
                    Literal::string(val),
                    Literal::string(key),
                    Literal::string(val)
                );
            }
            format!("::relega_omni::OmniFormFieldKind::Select {{ options: ::std::vec![{opts}] }}")
        } else if f.multiline {
            String::from("::relega_omni::OmniFormFieldKind::MultilineText")
        } else {
            String::from("::relega_omni::OmniFormFieldKind::ShortText")
        };

        let req = f.required;
        let multiline = f.multiline;
        let _ = write!(
            build_fields_code,
            "form.fields.push(::relega_omni::OmniFormField {{\
                id: ::std::string::String::from({field_id_lit}),\
                label: {lbl_expr},\
                placeholder: {ph_expr},\
                required: {req},\
                multiline: {multiline},\
                kind: {kind_expr},\
            }});"
        );

        let err_msg_expr = match (&f.err_key, &f.err) {
            (Some(k), Some(fb)) => format!(
                "ctx.t_or(::core::option::Option::Some({}), {})",
                Literal::string(k),
                Literal::string(fb)
            ),
            (Some(k), None) => format!("ctx.t({})", Literal::string(k)),
            (None, Some(fb)) => format!("::std::string::String::from({})", Literal::string(fb)),
            (None, None) => {
                format!("ctx.t_args(\"omni.form.invalid_input\", &[(\"field\", &{lbl_expr})])")
            }
        };

        let allowed_check = if !f.select_static.is_empty() || !f.select_keys.is_empty() {
            let pairs = if f.select_static.is_empty() {
                &f.select_keys
            } else {
                &f.select_static
            };
            let mut vals = String::new();
            for (v, _) in pairs {
                let _ = write!(vals, "{},", Literal::string(v));
            }
            format!(
                "if !([{vals}].contains(&trimmed)) {{ return ::core::result::Result::Err({err_msg_expr}); }}"
            )
        } else {
            String::new()
        };

        let inner_ty = unwrap_option_inner(&f.ty_str).unwrap_or(&f.ty_str);
        let parse_inner = match &f.parse_fn {
            Some(pfn) => format!("({pfn})(trimmed).ok_or_else(|| {err_msg_expr})?"),
            None => format!("trimmed.parse::<{inner_ty}>().map_err(|_| {err_msg_expr})?"),
        };
        let validate_check = match &f.validate_fn {
            Some(vfn) => format!(
                "if !({vfn})(&parsed) {{ return ::core::result::Result::Err({err_msg_expr}); }}"
            ),
            None => String::new(),
        };

        let field_parser_block = if f.required {
            format!(
                "{{\
                    let raw = raw_opt.unwrap_or(\"\");\
                    let trimmed = raw.trim();\
                    if trimmed.is_empty() {{ return ::core::result::Result::Err({err_msg_expr}); }}\
                    {allowed_check}\
                    let parsed: {inner_ty} = {parse_inner};\
                    {validate_check}\
                    ::core::result::Result::Ok(parsed)\
                }}"
            )
        } else {
            format!(
                "{{\
                    match raw_opt.map(str::trim).filter(|s| !s.is_empty()) {{\
                        ::core::option::Option::None => ::core::result::Result::Ok(::core::option::Option::None),\
                        ::core::option::Option::Some(trimmed) => {{\
                            {allowed_check}\
                            let parsed: {inner_ty} = {parse_inner};\
                            {validate_check}\
                            ::core::result::Result::Ok(::core::option::Option::Some(parsed))\
                        }}\
                    }}\
                }}"
            )
        };

        let _ = write!(
            validate_arms,
            "{field_id_lit} => {{\
                let res: ::core::result::Result<_, ::std::string::String> = (|| {field_parser_block})();\
                res.map(|_| ())\
            }},"
        );

        let _ = write!(
            parse_struct_fields,
            "{fname}: {{\
                let raw_opt = values.get({field_id_lit}).map(::std::string::String::as_str);\
                let res: ::core::result::Result<_, ::std::string::String> = (|| {field_parser_block})();\
                match res {{\
                    ::core::result::Result::Ok(v) => v,\
                    ::core::result::Result::Err(message) => return ::core::result::Result::Err(\
                        ::relega_omni::form::FormValidationError::InvalidField {{\
                            field_id: {field_id_lit},\
                            message,\
                        }}\
                    ),\
                }}\
            }},"
        );
    }

    let code = format!(
        "#[allow(clippy::all, clippy::pedantic, missing_docs)]\n\
        impl ::relega_omni::form::OmniFormSpec for {name} {{\n\
            const FORM_ID: &'static str = {id_lit};\n\
            fn build_form(ctx: &::relega_omni::OmniCtx) -> ::relega_omni::OmniForm {{\n\
                let mut form = ::relega_omni::OmniForm::new({id_lit}, {title_expr});\n\
                {build_fields_code}\n\
                form\n\
            }}\n\
            fn validate_field(\n\
                field_id: &str,\n\
                raw_opt: ::core::option::Option<&str>,\n\
                ctx: &::relega_omni::OmniCtx,\n\
            ) -> ::core::result::Result<(), ::std::string::String> {{\n\
                match field_id {{\n\
                    {validate_arms}\n\
                    _ => ::core::result::Result::Ok(()),\n\
                }}\n\
            }}\n\
            fn from_values(\n\
                values: &::std::collections::BTreeMap<::std::string::String, ::std::string::String>,\n\
                ctx: &::relega_omni::OmniCtx,\n\
            ) -> ::core::result::Result<Self, ::relega_omni::form::FormValidationError> {{\n\
                ::core::result::Result::Ok(Self {{\n\
                    {parse_struct_fields}\n\
                }})\n\
            }}\n\
        }}"
    );
    code.parse()
        .map_err(|_| (name.span(), "internal OmniForm codegen failure"))
}

// ---------------------------------------------------------------------------
// omni_dialog! full state-machine DSL
// ---------------------------------------------------------------------------

struct DialogActionDecl {
    ident: Ident,
    wire: String,
    payload: Option<(String, String)>, // (arg_name, ty)
    is_async: bool,
    handler: String,
}

struct DialogFormDecl {
    form_ty: String,
    is_async: bool,
    handler: String,
}

enum WindowBack {
    None,
    Default,
    Key(String),
}

struct DialogWindowDecl {
    ident: Ident,
    wire: String,
    back: WindowBack,
    view_async: bool,
    view: String,
    actions: Vec<DialogActionDecl>,
    forms: Vec<DialogFormDecl>,
    on_text: Option<(bool, String)>,
}

fn split_closure_params_body(raw: &str, expected: usize) -> Option<(Vec<String>, String)> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix('|')?;
    let end_bar = rest.find('|')?;
    let params: Vec<String> = rest[..end_bar]
        .split(',')
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect();
    if params.len() != expected {
        return None;
    }
    let body = rest[end_bar + 1..].trim().to_owned();
    Some((params, body))
}

/// Expand `omni_dialog!` into a full state-machine multi-channel dialog implementing
/// `relega_omni::dialog::OmniDialog`, typed `<Name>Step`, typed `<Name>Action` with
/// `@<rev>` stale-button fencing (and optional typed payloads), `on action`, `on form`,
/// `on text`, automatic `back` stack buttons, and `to_mermaid()`.
#[expect(
    clippy::too_many_lines,
    reason = "parses multi-channel state-machine dialog DSL and emits OmniDialog impl"
)]
pub(crate) fn expand_omni_dialog(input: TokenStream) -> Result<TokenStream, Error> {
    let mut it = input.into_iter().peekable();
    // Skip leading doc attributes on the dialog declaration
    while matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
        let _ = it.next();
        let _ = it.next();
    }
    let vis = if matches!(it.peek(), Some(TokenTree::Ident(i)) if i.to_string() == "pub") {
        let _ = it.next();
        "pub "
    } else {
        ""
    };
    let Some(TokenTree::Ident(name)) = it.next() else {
        return Err((Span::call_site(), "expected dialog name in omni_dialog!"));
    };
    let Some(TokenTree::Ident(for_kw)) = it.next() else {
        return Err((
            name.span(),
            "expected `for <StateType>` after dialog name in omni_dialog!",
        ));
    };
    if for_kw.to_string() != "for" {
        return Err((
            for_kw.span(),
            "expected `for <StateType>` after dialog name in omni_dialog!",
        ));
    }

    let mut state_ty = String::new();
    let mut body_group = None;
    for tok in it.by_ref() {
        if let TokenTree::Group(ref g) = tok
            && g.delimiter() == Delimiter::Brace
        {
            body_group = Some(g.clone());
            break;
        }
        state_ty.push_str(&tok.to_string());
    }
    let state_ty = state_ty.trim().to_owned();
    if state_ty.is_empty() {
        return Err((
            name.span(),
            "expected state type after `for` in omni_dialog!",
        ));
    }
    let body = body_group.ok_or((name.span(), "expected `{ ... }` body in omni_dialog!"))?;

    let mut bit = body.stream().into_iter().peekable();
    let mut dialog_id: Option<String> = None;
    let mut initial_step: Option<Ident> = None;
    let mut deps_ty = String::from("()");
    let mut windows: Vec<DialogWindowDecl> = Vec::new();

    while let Some(tok) = bit.next() {
        let TokenTree::Ident(kw) = tok else {
            return Err((
                tok.span(),
                "expected `id`, `initial`, `deps`, or `window` in omni_dialog!",
            ));
        };
        match kw.to_string().as_str() {
            "id" => {
                if !matches!(bit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                    return Err((kw.span(), "expected `:` after `id`"));
                }
                let val = bit
                    .next()
                    .ok_or((kw.span(), "expected string literal for `id`"))?;
                dialog_id = Some(parse_string_lit(&val)?);
                if matches!(bit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = bit.next();
                }
            }
            "deps" => {
                if !matches!(bit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                    return Err((kw.span(), "expected `:` after `deps`"));
                }
                let ty = collect_type_until_comma_or_end(&mut bit);
                let trimmed = ty.trim();
                if trimmed.is_empty() {
                    return Err((kw.span(), "expected dependency type after `deps:`"));
                }
                trimmed.clone_into(&mut deps_ty);
            }
            "initial" => {
                if !matches!(bit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                    return Err((kw.span(), "expected `:` after `initial`"));
                }
                let Some(TokenTree::Ident(init_ident)) = bit.next() else {
                    return Err((kw.span(), "expected window identifier for `initial`"));
                };
                initial_step = Some(init_ident);
                if matches!(bit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = bit.next();
                }
            }
            "window" => {
                let Some(TokenTree::Ident(wident)) = bit.next() else {
                    return Err((kw.span(), "expected window identifier after `window`"));
                };
                let wwire = if let Some(TokenTree::Group(wg)) = bit.peek()
                    && wg.delimiter() == Delimiter::Parenthesis
                {
                    let Some(TokenTree::Group(wg)) = bit.next() else {
                        unreachable!();
                    };
                    let mut wit = wg.stream().into_iter();
                    let wtok = wit
                        .next()
                        .ok_or((wg.span(), "expected window wire string"))?;
                    parse_string_lit(&wtok)?
                } else {
                    to_snake_case(&wident.to_string())
                };
                let Some(TokenTree::Group(wbody)) = bit.next() else {
                    return Err((wident.span(), "expected `{ ... }` body for window"));
                };
                let win = parse_window_body(wident, wwire, &wbody)?;
                windows.push(win);
                if matches!(bit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = bit.next();
                }
            }
            _ => {
                return Err((
                    kw.span(),
                    "unknown item in omni_dialog! (expected `id`, `initial`, or `window`)",
                ));
            }
        }
    }

    let did = dialog_id.ok_or((name.span(), "omni_dialog! requires `id: \"...\"`"))?;
    if did.is_empty() || did.contains([':', '@']) {
        return Err((
            name.span(),
            "omni_dialog! `id` must be non-empty and cannot contain `:` or `@`",
        ));
    }
    if windows.is_empty() {
        return Err((name.span(), "omni_dialog! requires at least one `window`"));
    }

    let init_ident = match initial_step {
        Some(id) => {
            if !windows
                .iter()
                .any(|w| w.ident.to_string() == id.to_string())
            {
                return Err((
                    id.span(),
                    "omni_dialog! `initial` must match a declared window",
                ));
            }
            id
        }
        None => windows[0].ident.clone(),
    };

    // Compile-time validation of wire IDs and Telegram 64-byte callback budget
    let mut seen_win_wires = BTreeSet::new();
    let mut seen_action_wires = BTreeSet::new();
    let mut all_form_types: Vec<String> = Vec::new();
    let mut seen_form_types = BTreeSet::new();

    for w in &windows {
        if w.wire.is_empty() || w.wire.contains([':', '@']) {
            return Err((
                w.ident.span(),
                "window wire ID must be non-empty and cannot contain `:` or `@`",
            ));
        }
        if !seen_win_wires.insert(w.wire.clone()) {
            return Err((w.ident.span(), "duplicate window wire ID in omni_dialog!"));
        }
        for a in &w.actions {
            if a.wire.is_empty() || a.wire.contains([':', '@']) {
                return Err((
                    a.ident.span(),
                    "action wire ID must be non-empty and cannot contain `:` or `@`",
                ));
            }
            let full_wire = format!("{}:{}", w.wire, a.wire);
            if !seen_action_wires.insert(full_wire.clone()) {
                return Err((a.ident.span(), "duplicate action wire ID in omni_dialog!"));
            }
            let extra_headroom = if a.payload.is_some() { 1 + 12 } else { 0 };
            if did.len() + 1 + full_wire.len() + extra_headroom + 7 > 64 {
                return Err((
                    a.ident.span(),
                    "omni_dialog! action ID + payload/@<rev> headroom exceeds Telegram's 64-byte callback limit",
                ));
            }
        }
        for f in &w.forms {
            if seen_form_types.insert(f.form_ty.clone()) {
                all_form_types.push(f.form_ty.clone());
            }
        }
    }

    let step_enum = format!("{name}Step");
    let action_enum = format!("{name}Action");
    let did_lit = Literal::string(&did);

    let mut step_variants = String::new();
    let mut step_to_wire = String::new();
    let mut step_from_wire = String::new();
    let mut action_variants = String::new();
    let mut action_enc_arms = String::new();
    let mut action_dec_arms = String::new();
    let mut render_arms = String::new();
    let mut render_async_arms = String::new();
    let mut on_action_arms = String::new();
    let mut on_action_async_arms = String::new();
    let mut on_text_arms = String::new();
    let mut on_text_async_arms = String::new();
    let mut on_form_arms = String::new();
    let mut on_form_async_arms = String::new();
    let mut has_async_view = false;
    let mut has_async_action = false;
    let mut has_async_text = false;
    let mut has_async_form = false;
    let mut validate_form_arms = String::new();
    let mut mermaid = String::from("stateDiagram-v2\n");
    let _ = writeln!(mermaid, "    [*] --> {init_ident}");

    for w in &windows {
        let wident = &w.ident;
        let wwire = &w.wire;
        let wwire_lit = Literal::string(wwire);
        let _ = write!(step_variants, "{wident},");
        let _ = write!(step_to_wire, "Self::{wident} => {wwire_lit},");
        let _ = write!(
            step_from_wire,
            "{wwire_lit} => ::core::option::Option::Some(Self::{wident}),"
        );

        let back_stmt = match &w.back {
            WindowBack::None => String::new(),
            WindowBack::Default => {
                let _ = writeln!(mermaid, "    {wident} --> {wident} : back");
                format!(
                    "if can_back {{ ui.add_back_button({did_lit}, ctx.t_or(::core::option::Option::Some(\"omni.dialog.back\"), \"Back\")); }}"
                )
            }
            WindowBack::Key(k) => {
                let _ = writeln!(mermaid, "    {wident} --> {wident} : back");
                let klit = Literal::string(k);
                format!(
                    "if can_back {{ ui.add_back_button({did_lit}, ctx.t_or(::core::option::Option::Some({klit}), {klit})); }}"
                )
            }
        };

        let view_expr = &w.view;
        if w.view_async {
            has_async_view = true;
            let (params, body) = split_closure_params_body(view_expr, 3).ok_or((
                w.ident.span(),
                "omni_dialog! `view async:` expects `|state, ctx, ui| { ... };`",
            ))?;
            let (p_st, p_ctx, p_ui) = (&params[0], &params[1], &params[2]);
            let _ = write!(
                render_arms,
                "{step_enum}::{wident} => ::relega_omni::OmniScreen::new(\"\", ::relega_omni::OmniRichText::new()),"
            );
            let _ = write!(
                render_async_arms,
                "{step_enum}::{wident} => {{\n\
                    let mut ui = ::relega_omni::dialog::OmniView::new(rev);\n\
                    {{\n\
                        let {p_st}: &{state_ty} = state;\n\
                        let {p_ctx}: &::relega_omni::OmniCtx<{deps_ty}> = ctx;\n\
                        let {p_ui}: &mut ::relega_omni::dialog::OmniView = &mut ui;\n\
                        {body}\n\
                    }}\n\
                    {back_stmt}\n\
                    ui.finish()\n\
                }},"
            );
        } else {
            let sync_arm = format!(
                "{step_enum}::{wident} => {{\n\
                    let mut ui = ::relega_omni::dialog::OmniView::new(rev);\n\
                    let view_fn: fn(&{state_ty}, &::relega_omni::OmniCtx<{deps_ty}>, &mut ::relega_omni::dialog::OmniView) = {view_expr};\n\
                    view_fn(state, ctx, &mut ui);\n\
                    {back_stmt}\n\
                    ui.finish()\n\
                }},"
            );
            render_arms.push_str(&sync_arm);
            render_async_arms.push_str(&sync_arm);
        }

        for a in &w.actions {
            let av = format!("{wident}{}", a.ident);
            let awire = &a.wire;
            let full_prefix = format!("{wwire}:{awire}");
            let full_prefix_lit = Literal::string(&full_prefix);
            let _ = writeln!(mermaid, "    {wident} --> {wident} : {awire}");

            if let Some((_arg_name, arg_ty)) = &a.payload {
                let _ = write!(action_variants, "{av}({arg_ty}),");
                let _ = write!(
                    action_enc_arms,
                    "Self::{av}(ref payload) => ::std::format!(\"{{}}:{{}}:{{}}@{{rev}}\", {did_lit}, {full_prefix_lit}, payload),"
                );
                let _ = write!(
                    action_dec_arms,
                    "if let ::core::option::Option::Some(raw_arg) = rest.strip_prefix(::core::concat!({full_prefix_lit}, \":\")) {{\n\
                        if let ::core::result::Result::Ok(parsed) = raw_arg.parse::<{arg_ty}>() {{\n\
                            return ::core::option::Option::Some((Self::{av}(parsed), rev));\n\
                        }}\n\
                    }}"
                );
                let handler_expr = &a.handler;
                if a.is_async {
                    has_async_action = true;
                    let (params, body) = split_closure_params_body(handler_expr, 3).ok_or((
                        a.ident.span(),
                        "omni_dialog! `on async action` with payload expects `|state, ctx, arg| { ... };`",
                    ))?;
                    let (p_st, p_ctx, p_arg) = (&params[0], &params[1], &params[2]);
                    let _ = write!(
                        on_action_arms,
                        "({step_enum}::{wident}, {action_enum}::{av}(_)) => ::relega_omni::dialog::DialogActionOutcome::Unhandled,"
                    );
                    let _ = write!(
                        on_action_async_arms,
                        "({step_enum}::{wident}, {action_enum}::{av}(payload)) => {{\n\
                            let {p_st}: &mut {state_ty} = state;\n\
                            let {p_ctx}: &::relega_omni::OmniCtx<{deps_ty}> = ctx;\n\
                            let {p_arg}: {arg_ty} = payload;\n\
                            let nav: ::relega_omni::dialog::OmniNav<{step_enum}> = {{ {body} }};\n\
                            ::relega_omni::dialog::DialogActionOutcome::Nav(nav)\n\
                        }},"
                    );
                } else {
                    let sync_arm = format!(
                        "({step_enum}::{wident}, {action_enum}::{av}(payload)) => {{\n\
                            let f: fn(&mut {state_ty}, &::relega_omni::OmniCtx<{deps_ty}>, {arg_ty}) -> ::relega_omni::dialog::OmniNav<{step_enum}> = {handler_expr};\n\
                            ::relega_omni::dialog::DialogActionOutcome::Nav(f(state, ctx, payload))\n\
                        }},"
                    );
                    on_action_arms.push_str(&sync_arm);
                    on_action_async_arms.push_str(&sync_arm);
                }
            } else {
                let _ = write!(action_variants, "{av},");
                let _ = write!(
                    action_enc_arms,
                    "Self::{av} => ::std::format!(\"{{}}:{{}}@{{rev}}\", {did_lit}, {full_prefix_lit}),"
                );
                let _ = write!(
                    action_dec_arms,
                    "if rest == {full_prefix_lit} {{\n\
                        return ::core::option::Option::Some((Self::{av}, rev));\n\
                    }}"
                );
                let handler_expr = &a.handler;
                if a.is_async {
                    has_async_action = true;
                    let (params, body) = split_closure_params_body(handler_expr, 2).ok_or((
                        a.ident.span(),
                        "omni_dialog! `on async action` expects `|state, ctx| { ... };`",
                    ))?;
                    let (p_st, p_ctx) = (&params[0], &params[1]);
                    let _ = write!(
                        on_action_arms,
                        "({step_enum}::{wident}, {action_enum}::{av}) => ::relega_omni::dialog::DialogActionOutcome::Unhandled,"
                    );
                    let _ = write!(
                        on_action_async_arms,
                        "({step_enum}::{wident}, {action_enum}::{av}) => {{\n\
                            let {p_st}: &mut {state_ty} = state;\n\
                            let {p_ctx}: &::relega_omni::OmniCtx<{deps_ty}> = ctx;\n\
                            let nav: ::relega_omni::dialog::OmniNav<{step_enum}> = {{ {body} }};\n\
                            ::relega_omni::dialog::DialogActionOutcome::Nav(nav)\n\
                        }},"
                    );
                } else {
                    let sync_arm = format!(
                        "({step_enum}::{wident}, {action_enum}::{av}) => {{\n\
                            let f: fn(&mut {state_ty}, &::relega_omni::OmniCtx<{deps_ty}>) -> ::relega_omni::dialog::OmniNav<{step_enum}> = {handler_expr};\n\
                            ::relega_omni::dialog::DialogActionOutcome::Nav(f(state, ctx))\n\
                        }},"
                    );
                    on_action_arms.push_str(&sync_arm);
                    on_action_async_arms.push_str(&sync_arm);
                }
            }
        }

        if let Some((text_async, text_handler)) = &w.on_text {
            let _ = writeln!(mermaid, "    {wident} --> {wident} : text");
            if *text_async {
                has_async_text = true;
                let (params, body) = split_closure_params_body(text_handler, 3).ok_or((
                    w.ident.span(),
                    "omni_dialog! `on async text` expects `|state, ctx, text| { ... };`",
                ))?;
                let (p_st, p_ctx, p_txt) = (&params[0], &params[1], &params[2]);
                let _ = write!(
                    on_text_async_arms,
                    "{step_enum}::{wident} => {{\n\
                        let {p_st}: &mut {state_ty} = state;\n\
                        let {p_ctx}: &::relega_omni::OmniCtx<{deps_ty}> = ctx;\n\
                        let {p_txt}: &str = text;\n\
                        let nav: ::relega_omni::dialog::OmniNav<{step_enum}> = {{ {body} }};\n\
                        ::core::option::Option::Some(nav)\n\
                    }},"
                );
            } else {
                let sync_arm = format!(
                    "{step_enum}::{wident} => {{\n\
                        let f: fn(&mut {state_ty}, &::relega_omni::OmniCtx<{deps_ty}>, &str) -> ::relega_omni::dialog::OmniNav<{step_enum}> = {text_handler};\n\
                        ::core::option::Option::Some(f(state, ctx, text))\n\
                    }},"
                );
                on_text_arms.push_str(&sync_arm);
                on_text_async_arms.push_str(&sync_arm);
            }
        }

        for f in &w.forms {
            let fty = &f.form_ty;
            let fhandler = &f.handler;
            let _ = writeln!(mermaid, "    {wident} --> {wident} : form_{fty}");
            if f.is_async {
                has_async_form = true;
                let (params, body) = split_closure_params_body(fhandler, 3).ok_or((
                    w.ident.span(),
                    "omni_dialog! `on async form` expects `|state, ctx, form| { ... };`",
                ))?;
                let (p_st, p_ctx, p_form) = (&params[0], &params[1], &params[2]);
                let _ = write!(
                    on_form_async_arms,
                    "{step_enum}::{wident} if form_id == <{fty} as ::relega_omni::form::OmniFormSpec>::FORM_ID => {{\n\
                        let untyped = ctx.untyped();\n\
                        match <{fty} as ::relega_omni::form::OmniFormSpec>::from_values(values, &untyped) {{\n\
                            ::core::result::Result::Ok(parsed) => {{\n\
                                let {p_st}: &mut {state_ty} = state;\n\
                                let {p_ctx}: &::relega_omni::OmniCtx<{deps_ty}> = ctx;\n\
                                let {p_form}: {fty} = parsed;\n\
                                let nav: ::relega_omni::dialog::OmniNav<{step_enum}> = {{ {body} }};\n\
                                ::relega_omni::dialog::DialogFormOutcome::Nav(nav)\n\
                            }}\n\
                            ::core::result::Result::Err(err) => ::relega_omni::dialog::DialogFormOutcome::ValidationError(err.to_string()),\n\
                        }}\n\
                    }},"
                );
            } else {
                let sync_arm = format!(
                    "{step_enum}::{wident} if form_id == <{fty} as ::relega_omni::form::OmniFormSpec>::FORM_ID => {{\n\
                        let untyped = ctx.untyped();\n\
                        match <{fty} as ::relega_omni::form::OmniFormSpec>::from_values(values, &untyped) {{\n\
                            ::core::result::Result::Ok(parsed) => {{\n\
                                let f: fn(&mut {state_ty}, &::relega_omni::OmniCtx<{deps_ty}>, {fty}) -> ::relega_omni::dialog::OmniNav<{step_enum}> = {fhandler};\n\
                                ::relega_omni::dialog::DialogFormOutcome::Nav(f(state, ctx, parsed))\n\
                            }}\n\
                            ::core::result::Result::Err(err) => ::relega_omni::dialog::DialogFormOutcome::ValidationError(err.to_string()),\n\
                        }}\n\
                    }},"
                );
                on_form_arms.push_str(&sync_arm);
                on_form_async_arms.push_str(&sync_arm);
            }
        }
    }

    for fty in &all_form_types {
        let _ = write!(
            validate_form_arms,
            "if form_id == <{fty} as ::relega_omni::form::OmniFormSpec>::FORM_ID {{\n\
                return ::core::option::Option::Some(<{fty} as ::relega_omni::form::OmniFormSpec>::validate_field(field_id, raw, ctx));\n\
            }}"
        );
    }

    let action_enum_def = if action_variants.is_empty() {
        format!(
            "#[allow(missing_docs)]\n\
            #[derive(::core::clone::Clone, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq)]\n\
            {vis}enum {action_enum} {{}}"
        )
    } else {
        format!(
            "#[allow(missing_docs)]\n\
            #[derive(::core::clone::Clone, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq)]\n\
            {vis}enum {action_enum} {{ {action_variants} }}"
        )
    };

    let enc_body = if action_variants.is_empty() {
        String::from("match self {}")
    } else {
        format!("match self {{ {action_enc_arms} }}")
    };

    let on_action_dispatch = if action_variants.is_empty() {
        String::from("::relega_omni::dialog::DialogActionOutcome::Unhandled")
    } else {
        format!(
            "let ::core::option::Option::Some((act, rev)) = {action_enum}::decode_fenced(action_id) else {{\n\
                return ::relega_omni::dialog::DialogActionOutcome::Unhandled;\n\
            }};\n\
            if rev != current_rev {{\n\
                return ::relega_omni::dialog::DialogActionOutcome::StaleRevision {{\n\
                    expected: current_rev,\n\
                    got: rev,\n\
                }};\n\
            }}\n\
            match (step, act) {{\n\
                {on_action_arms}\n\
                _ => ::relega_omni::dialog::DialogActionOutcome::StaleRevision {{\n\
                    expected: current_rev,\n\
                    got: rev,\n\
                }},\n\
            }}"
        )
    };

    let on_action_async_dispatch = if action_variants.is_empty() {
        String::from("::relega_omni::dialog::DialogActionOutcome::Unhandled")
    } else {
        format!(
            "let ::core::option::Option::Some((act, rev)) = {action_enum}::decode_fenced(action_id) else {{\n\
                return ::relega_omni::dialog::DialogActionOutcome::Unhandled;\n\
            }};\n\
            if rev != current_rev {{\n\
                return ::relega_omni::dialog::DialogActionOutcome::StaleRevision {{\n\
                    expected: current_rev,\n\
                    got: rev,\n\
                }};\n\
            }}\n\
            match (step, act) {{\n\
                {on_action_async_arms}\n\
                _ => ::relega_omni::dialog::DialogActionOutcome::StaleRevision {{\n\
                    expected: current_rev,\n\
                    got: rev,\n\
                }},\n\
            }}"
        )
    };

    let render_async_method = if has_async_view {
        format!(
            "fn render_async<'a>(\n\
                &'a self,\n\
                step: Self::Step,\n\
                state: &'a Self::State,\n\
                ctx: &'a ::relega_omni::OmniCtx<Self::Deps>,\n\
                rev: u64,\n\
                can_back: bool,\n\
            ) -> ::relega_omni::OmniFuture<'a, ::relega_omni::OmniScreen> {{\n\
                ::std::boxed::Box::pin(async move {{\n\
                    match step {{ {render_async_arms} }}\n\
                }})\n\
            }}\n"
        )
    } else {
        String::new()
    };

    let on_action_async_method = if has_async_action {
        format!(
            "fn on_action_async<'a>(\n\
                &'a self,\n\
                step: Self::Step,\n\
                state: &'a mut Self::State,\n\
                ctx: &'a ::relega_omni::OmniCtx<Self::Deps>,\n\
                action_id: &'a str,\n\
                current_rev: u64,\n\
            ) -> ::relega_omni::OmniFuture<'a, ::relega_omni::dialog::DialogActionOutcome<Self::Step>> {{\n\
                ::std::boxed::Box::pin(async move {{\n\
                    if let ::core::option::Option::Some(back_rev) = ::relega_omni::dialog::parse_back_action({did_lit}, action_id) {{\n\
                        if back_rev != current_rev {{\n\
                            return ::relega_omni::dialog::DialogActionOutcome::StaleRevision {{\n\
                                expected: current_rev,\n\
                                got: back_rev,\n\
                            }};\n\
                        }}\n\
                        return ::relega_omni::dialog::DialogActionOutcome::Nav(::relega_omni::dialog::OmniNav::Back);\n\
                    }}\n\
                    {on_action_async_dispatch}\n\
                }})\n\
            }}\n"
        )
    } else {
        String::new()
    };

    let on_text_async_method = if has_async_text {
        format!(
            "fn on_text_async<'a>(\n\
                &'a self,\n\
                step: Self::Step,\n\
                state: &'a mut Self::State,\n\
                ctx: &'a ::relega_omni::OmniCtx<Self::Deps>,\n\
                text: &'a str,\n\
            ) -> ::relega_omni::OmniFuture<'a, ::core::option::Option<::relega_omni::dialog::OmniNav<Self::Step>>> {{\n\
                ::std::boxed::Box::pin(async move {{\n\
                    match step {{\n\
                        {on_text_async_arms}\n\
                        _ => ::core::option::Option::None,\n\
                    }}\n\
                }})\n\
            }}\n"
        )
    } else {
        String::new()
    };

    let on_form_async_method = if has_async_form {
        format!(
            "fn on_form_async<'a>(\n\
                &'a self,\n\
                step: Self::Step,\n\
                state: &'a mut Self::State,\n\
                ctx: &'a ::relega_omni::OmniCtx<Self::Deps>,\n\
                form_id: &'a str,\n\
                values: &'a ::std::collections::BTreeMap<::std::string::String, ::std::string::String>,\n\
            ) -> ::relega_omni::OmniFuture<'a, ::relega_omni::dialog::DialogFormOutcome<Self::Step>> {{\n\
                ::std::boxed::Box::pin(async move {{\n\
                    match step {{\n\
                        {on_form_async_arms}\n\
                        _ => ::relega_omni::dialog::DialogFormOutcome::Unhandled,\n\
                    }}\n\
                }})\n\
            }}\n"
        )
    } else {
        String::new()
    };

    let mermaid_lit = Literal::string(&mermaid);
    let code = format!(
        "/// Generated step enum for the `{name}` omni-channel dialog.\n\
        #[allow(missing_docs, clippy::all, clippy::pedantic)]\n\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq, ::core::hash::Hash, ::serde::Serialize, ::serde::Deserialize)]\n\
        {vis}enum {step_enum} {{ {step_variants} }}\n\
        #[allow(missing_docs, clippy::all, clippy::pedantic)]\n\
        impl ::relega_omni::dialog::OmniDialogStep for {step_enum} {{\n\
            fn wire_id(self) -> &'static str {{\n\
                match self {{ {step_to_wire} }}\n\
            }}\n\
            fn from_wire_id(wire: &str) -> ::core::option::Option<Self> {{\n\
                match wire {{ {step_from_wire} _ => ::core::option::Option::None }}\n\
            }}\n\
        }}\n\
        /// Generated fenced action enum for the `{name}` omni-channel dialog.\n\
        {action_enum_def}\n\
        #[allow(missing_docs, clippy::all, clippy::pedantic)]\n\
        impl {action_enum} {{\n\
            {vis}fn encode_fenced(self, rev: u64) -> ::std::string::String {{\n\
                let _ = rev;\n\
                {enc_body}\n\
            }}\n\
            {vis}fn decode_fenced(raw: &str) -> ::core::option::Option<(Self, u64)> {{\n\
                let (head, rev_str) = raw.rsplit_once('@')?;\n\
                let rev = rev_str.parse::<u64>().ok()?;\n\
                let rest = head.strip_prefix(::core::concat!({did_lit}, \":\"))?;\n\
                {action_dec_arms}\n\
                let _ = (rest, rev);\n\
                ::core::option::Option::None\n\
            }}\n\
        }}\n\
        #[allow(missing_docs, clippy::all, clippy::pedantic)]\n\
        impl ::relega_omni::dialog::OmniDialogAction for {action_enum} {{\n\
            fn encode_fenced(self, rev: u64) -> ::std::string::String {{\n\
                {action_enum}::encode_fenced(self, rev)\n\
            }}\n\
        }}\n\
        /// Generated multi-channel state-machine dialog `{name}`.\n\
        #[allow(missing_docs)]\n\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::default::Default)]\n\
        {vis}struct {name};\n\
        #[allow(missing_docs, clippy::all, clippy::pedantic)]\n\
        impl {name} {{\n\
            {vis}const ID: &'static str = {did_lit};\n\
            {vis}const INITIAL: {step_enum} = {step_enum}::{init_ident};\n\
            {vis}const fn to_mermaid() -> &'static str {{ {mermaid_lit} }}\n\
        }}\n\
        #[allow(missing_docs, unused_variables, clippy::all, clippy::pedantic)]\n\
        impl ::relega_omni::dialog::OmniDialog for {name} {{\n\
            type State = {state_ty};\n\
            type Step = {step_enum};\n\
            type Deps = {deps_ty};\n\
            const ID: &'static str = {did_lit};\n\
            const INITIAL: Self::Step = {step_enum}::{init_ident};\n\
            fn render(\n\
                &self,\n\
                step: Self::Step,\n\
                state: &Self::State,\n\
                ctx: &::relega_omni::OmniCtx<Self::Deps>,\n\
                rev: u64,\n\
                can_back: bool,\n\
            ) -> ::relega_omni::OmniScreen {{\n\
                match step {{ {render_arms} }}\n\
            }}\n\
            {render_async_method}\
            fn on_action(\n\
                &self,\n\
                step: Self::Step,\n\
                state: &mut Self::State,\n\
                ctx: &::relega_omni::OmniCtx<Self::Deps>,\n\
                action_id: &str,\n\
                current_rev: u64,\n\
            ) -> ::relega_omni::dialog::DialogActionOutcome<Self::Step> {{\n\
                if let ::core::option::Option::Some(back_rev) = ::relega_omni::dialog::parse_back_action({did_lit}, action_id) {{\n\
                    if back_rev != current_rev {{\n\
                        return ::relega_omni::dialog::DialogActionOutcome::StaleRevision {{\n\
                            expected: current_rev,\n\
                            got: back_rev,\n\
                        }};\n\
                    }}\n\
                    return ::relega_omni::dialog::DialogActionOutcome::Nav(::relega_omni::dialog::OmniNav::Back);\n\
                }}\n\
                {on_action_dispatch}\n\
            }}\n\
            {on_action_async_method}\
            fn on_text(\n\
                &self,\n\
                step: Self::Step,\n\
                state: &mut Self::State,\n\
                ctx: &::relega_omni::OmniCtx<Self::Deps>,\n\
                text: &str,\n\
            ) -> ::core::option::Option<::relega_omni::dialog::OmniNav<Self::Step>> {{\n\
                match step {{\n\
                    {on_text_arms}\n\
                    _ => ::core::option::Option::None,\n\
                }}\n\
            }}\n\
            {on_text_async_method}\
            fn on_form(\n\
                &self,\n\
                step: Self::Step,\n\
                state: &mut Self::State,\n\
                ctx: &::relega_omni::OmniCtx<Self::Deps>,\n\
                form_id: &str,\n\
                values: &::std::collections::BTreeMap<::std::string::String, ::std::string::String>,\n\
            ) -> ::relega_omni::dialog::DialogFormOutcome<Self::Step> {{\n\
                match step {{\n\
                    {on_form_arms}\n\
                    _ => ::relega_omni::dialog::DialogFormOutcome::Unhandled,\n\
                }}\n\
            }}\n\
            {on_form_async_method}\
            fn validate_form_field(\n\
                &self,\n\
                form_id: &str,\n\
                field_id: &str,\n\
                raw: ::core::option::Option<&str>,\n\
                ctx: &::relega_omni::OmniCtx,\n\
            ) -> ::core::option::Option<::core::result::Result<(), ::std::string::String>> {{\n\
                {validate_form_arms}\n\
                ::core::option::Option::None\n\
            }}\n\
            fn mermaid(&self) -> &'static str {{ {mermaid_lit} }}\n\
        }}"
    );
    code.parse()
        .map_err(|_| (name.span(), "internal omni_dialog! codegen failure"))
}

#[expect(
    clippy::too_many_lines,
    reason = "single-pass parser for back, view, and on clauses inside omni_dialog! window"
)]
fn parse_window_body(
    wident: Ident,
    wwire: String,
    wbody: &Group,
) -> Result<DialogWindowDecl, Error> {
    let mut sit = wbody.stream().into_iter().peekable();
    let mut back = WindowBack::None;
    let mut view_async = false;
    let mut view: Option<String> = None;
    let mut actions = Vec::new();
    let mut forms = Vec::new();
    let mut on_text: Option<(bool, String)> = None;

    while let Some(tok) = sit.next() {
        let TokenTree::Ident(kw) = tok else {
            return Err((
                tok.span(),
                "expected `back`, `view`, or `on` inside omni_dialog! window",
            ));
        };
        match kw.to_string().as_str() {
            "back" => {
                if matches!(sit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                    let _ = sit.next();
                    let ktok = sit
                        .next()
                        .ok_or((kw.span(), "expected string literal after `back:`"))?;
                    back = WindowBack::Key(parse_string_lit(&ktok)?);
                } else {
                    back = WindowBack::Default;
                }
                if !matches!(sit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ';') {
                    return Err((kw.span(), "expected `;` after `back`"));
                }
            }
            "view" => {
                if matches!(sit.peek(), Some(TokenTree::Ident(id)) if id.to_string() == "async") {
                    let _ = sit.next();
                    view_async = true;
                }
                if !matches!(sit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                    return Err((kw.span(), "expected `:` after `view`"));
                }
                view = Some(collect_until_semi(&mut sit)?);
            }
            "on" => {
                let mut is_async = false;
                if matches!(sit.peek(), Some(TokenTree::Ident(id)) if id.to_string() == "async") {
                    let _ = sit.next();
                    is_async = true;
                }
                let Some(TokenTree::Ident(kind)) = sit.next() else {
                    return Err((kw.span(), "expected `action`, `form`, or `text` after `on`"));
                };
                match kind.to_string().as_str() {
                    "action" => {
                        let Some(TokenTree::Ident(aident)) = sit.next() else {
                            return Err((kind.span(), "expected action identifier"));
                        };
                        let Some(TokenTree::Group(ag)) = sit.next() else {
                            return Err((
                                aident.span(),
                                "expected `(\"wire\")` or `(\"wire\", arg: Type)` after action identifier",
                            ));
                        };
                        let (awire, payload) = parse_action_args(&ag)?;
                        consume_fat_arrow(&mut sit, aident.span())?;
                        let handler = collect_until_semi(&mut sit)?;
                        actions.push(DialogActionDecl {
                            ident: aident,
                            wire: awire,
                            payload,
                            is_async,
                            handler,
                        });
                    }
                    "form" => {
                        let mut fty = String::new();
                        while let Some(pt) = sit.peek() {
                            if matches!(pt, TokenTree::Punct(p) if p.as_char() == '=') {
                                break;
                            }
                            let Some(t) = sit.next() else { break };
                            fty.push_str(&t.to_string());
                        }
                        let fty = fty.trim().to_owned();
                        if fty.is_empty() {
                            return Err((kind.span(), "expected form type path after `on form`"));
                        }
                        consume_fat_arrow(&mut sit, kind.span())?;
                        let handler = collect_until_semi(&mut sit)?;
                        forms.push(DialogFormDecl {
                            form_ty: fty,
                            is_async,
                            handler,
                        });
                    }
                    "text" => {
                        consume_fat_arrow(&mut sit, kind.span())?;
                        let handler = collect_until_semi(&mut sit)?;
                        on_text = Some((is_async, handler));
                    }
                    _ => {
                        return Err((
                            kind.span(),
                            "unknown `on` clause (expected `action`, `form`, or `text`)",
                        ));
                    }
                }
            }
            _ => {
                return Err((
                    kw.span(),
                    "unknown item in window (expected `back`, `view`, or `on`)",
                ));
            }
        }
    }

    let view = view.ok_or((
        wident.span(),
        "omni_dialog! window requires a `view: |state, ctx, ui| { ... };` closure",
    ))?;

    Ok(DialogWindowDecl {
        ident: wident,
        wire: wwire,
        back,
        view_async,
        view,
        actions,
        forms,
        on_text,
    })
}

fn parse_action_args(ag: &Group) -> Result<(String, Option<(String, String)>), Error> {
    if ag.delimiter() != Delimiter::Parenthesis {
        return Err((ag.span(), "expected parenthesized action parameters"));
    }
    let mut ait = ag.stream().into_iter().peekable();
    let wtok = ait
        .next()
        .ok_or((ag.span(), "expected wire string literal for action"))?;
    let wire = parse_string_lit(&wtok)?;
    if matches!(ait.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
        let _ = ait.next();
    }
    if ait.peek().is_none() {
        return Ok((wire, None));
    }
    let Some(TokenTree::Ident(arg_ident)) = ait.next() else {
        return Err((ag.span(), "expected payload argument name"));
    };
    if !matches!(ait.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
        return Err((arg_ident.span(), "expected `:` after action payload name"));
    }
    let arg_ty = collect_type_until_comma_or_end(&mut ait);
    if arg_ty.trim().is_empty() {
        return Err((arg_ident.span(), "expected payload type after `:`"));
    }
    Ok((wire, Some((arg_ident.to_string(), arg_ty))))
}

fn consume_fat_arrow(it: &mut Peekable<IntoIter>, span: Span) -> Result<(), Error> {
    let p1 = it.next();
    let p2 = it.next();
    match (p1, p2) {
        (Some(TokenTree::Punct(a)), Some(TokenTree::Punct(b)))
            if a.as_char() == '=' && b.as_char() == '>' =>
        {
            Ok(())
        }
        _ => Err((span, "expected `=>` before handler closure")),
    }
}
