//! Zero-dep proc-macros for Relega Omni-Channel (`#[derive(OmniCommands)]` & `omni_dialog!`).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use proc_macro::{Delimiter, Ident, Literal, Span, TokenStream, TokenTree};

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

fn extract_doc_or_cmd_desc(attrs: &[TokenTree]) -> (Option<String>, Option<String>) {
    let mut name_override = None;
    let mut desc = None;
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
                        if key == "name" {
                            name_override = Some(s);
                        } else if key == "description" {
                            desc = Some(s);
                        }
                    }
                }
                if matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = it.next();
                }
            }
        }
    }
    (name_override, desc)
}

fn is_option_type(ty: &str) -> bool {
    let trimmed = ty.trim();
    trimmed.starts_with("Option<") || trimmed.starts_with("Option <")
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
        let (name_ov, desc_opt) = extract_doc_or_cmd_desc(&attrs);
        let cmd_name = name_ov.unwrap_or_else(|| to_snake_case(&var_ident.to_string()));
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
        let cmd_desc = desc_opt.unwrap_or_else(|| format!("Run /{cmd_name}"));
        let name_lit = Literal::string(&cmd_name);
        let desc_lit = Literal::string(&cmd_desc);

        // Parse optional struct-like `{ field: Type, ... }` variant fields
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
                let mut ty_str = String::new();
                let mut depth = 0_i32;
                while let Some(tok) = fit.peek() {
                    if depth == 0 && matches!(tok, TokenTree::Punct(p) if p.as_char() == ',') {
                        let _ = fit.next();
                        break;
                    }
                    let tok = fit.next().expect("peeked");
                    if let TokenTree::Punct(p) = &tok {
                        if p.as_char() == '<' {
                            depth += 1;
                        } else if p.as_char() == '>' {
                            depth -= 1;
                        }
                    }
                    ty_str.push_str(&tok.to_string());
                }
                let (_, fdesc) = extract_doc_or_cmd_desc(&fattrs);
                let fname = fident.to_string();
                let required = !is_option_type(&ty_str);
                fields.push((
                    fname.clone(),
                    fdesc.unwrap_or_else(|| format!("Argument `{fname}`")),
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
        for (idx, (fname, fdesc, _fty, required)) in fields.iter().enumerate() {
            let flit = Literal::string(fname);
            let fdlit = Literal::string(fdesc);
            let _ = write!(
                arg_specs,
                "::relega_omni::OmniArgSpec {{ name: {flit}, description: {fdlit}, required: {required} }},"
            );
            if *required {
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
            "::relega_omni::OmniCommandSpec {{ name: {name_lit}, description: {desc_lit}, args: &[{arg_specs}] }},"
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
        "impl ::relega_omni::OmniCommand for {name} {{\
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

struct OmniStep {
    ident: Ident,
    title: String,
    actions: Vec<(Ident, String, String)>,
}

/// Expand `omni_dialog!` into typed multi-channel `<Name>Step`, `<Name>Action` (with `@<rev>`
/// revision fencing), `<Name>::render_screen(step, body, rev) -> OmniScreen`, and `to_mermaid()`.
#[expect(
    clippy::too_many_lines,
    reason = "parses multi-channel dialog steps and emits screen renderer + fenced codec"
)]
pub(crate) fn expand_omni_dialog(input: TokenStream) -> Result<TokenStream, Error> {
    let mut it = input.into_iter().peekable();
    let vis = if matches!(it.peek(), Some(TokenTree::Ident(i)) if i.to_string() == "pub") {
        let _ = it.next();
        "pub "
    } else {
        ""
    };
    let Some(TokenTree::Ident(name)) = it.next() else {
        return Err((Span::call_site(), "expected dialog name in omni_dialog!"));
    };
    let Some(TokenTree::Group(body)) = it.next() else {
        return Err((name.span(), "expected `{ ... }` body in omni_dialog!"));
    };
    let mut bit = body.stream().into_iter().peekable();
    let mut dialog_id = None;
    let mut steps = Vec::new();

    while let Some(tok) = bit.next() {
        let TokenTree::Ident(kw) = tok else {
            return Err((tok.span(), "expected `id` or `step` in omni_dialog!"));
        };
        let kws = kw.to_string();
        if kws == "id" {
            if !matches!(bit.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                return Err((kw.span(), "expected `:` after `id`"));
            }
            let Some(v) = bit.next() else {
                return Err((kw.span(), "expected string literal for `id`"));
            };
            dialog_id = Some(parse_string_lit(&v)?);
            if matches!(bit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                let _ = bit.next();
            }
        } else if kws == "step" {
            let Some(TokenTree::Ident(sident)) = bit.next() else {
                return Err((kw.span(), "expected step identifier"));
            };
            let Some(TokenTree::Group(sbody)) = bit.next() else {
                return Err((sident.span(), "expected `{ ... }` after step name"));
            };
            let mut sit = sbody.stream().into_iter().peekable();
            let mut title = sident.to_string();
            let mut actions = Vec::new();
            while let Some(st) = sit.next() {
                let TokenTree::Ident(sk) = st else { continue };
                let sks = sk.to_string();
                if sks == "title" {
                    let _ = sit.next();
                    if let Some(v) = sit.next() {
                        title = parse_string_lit(&v)?;
                    }
                } else if sks == "action" {
                    let Some(TokenTree::Ident(aident)) = sit.next() else {
                        return Err((sk.span(), "expected action ident"));
                    };
                    let Some(TokenTree::Group(ag)) = sit.next() else {
                        return Err((aident.span(), "expected `(wire, label)`"));
                    };
                    let mut ait = ag.stream().into_iter();
                    let w = parse_string_lit(&ait.next().ok_or((ag.span(), "expected wire"))?)?;
                    let _ = ait.next();
                    let l = parse_string_lit(&ait.next().ok_or((ag.span(), "expected label"))?)?;
                    actions.push((aident, w, l));
                }
                if matches!(sit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                    let _ = sit.next();
                }
            }
            steps.push(OmniStep {
                ident: sident,
                title,
                actions,
            });
            if matches!(bit.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                let _ = bit.next();
            }
        } else {
            return Err((
                kw.span(),
                "unknown item in omni_dialog! (expected `id` or `step`)",
            ));
        }
    }

    let did = dialog_id.ok_or((name.span(), "omni_dialog! requires `id: \"...\"`"))?;
    if did.is_empty() || did.contains([':', '@']) {
        return Err((
            name.span(),
            "omni_dialog! `id` must be non-empty and cannot contain `:` or `@`",
        ));
    }
    if steps.is_empty() {
        return Err((name.span(), "omni_dialog! requires at least one step"));
    }

    let step_enum = format!("{name}Step");
    let action_enum = format!("{name}Action");
    let mut step_variants = String::new();
    let mut action_variants = String::new();
    let mut enc_arms = String::new();
    let mut dec_arms = String::new();
    let mut render_arms = String::new();
    let mut mermaid = String::from("stateDiagram-v2\n");
    let mut seen_wires = BTreeSet::new();

    for (idx, s) in steps.iter().enumerate() {
        let sident = &s.ident;
        let _ = write!(step_variants, "{sident},");
        if idx == 0 {
            let _ = writeln!(mermaid, "    [*] --> {sident}");
        }
        let title_lit = Literal::string(&s.title);
        let mut btns_code = String::new();
        for (aident, wire, label) in &s.actions {
            let full_wire = format!("{sident}:{wire}");
            if wire.is_empty() || wire.contains([':', '@']) {
                return Err((
                    name.span(),
                    "action wire ID must be non-empty and cannot contain `:` or `@`",
                ));
            }
            // Must fit Telegram's 64-byte callback_data limit (stricter than Discord's 100 bytes!)
            if did.len() + 1 + full_wire.len() + 7 > 64 {
                return Err((
                    name.span(),
                    "omni_dialog! action ID + @<rev> headroom exceeds Telegram's 64-byte callback limit",
                ));
            }
            if !seen_wires.insert(full_wire.clone()) {
                return Err((name.span(), "duplicate omni_dialog! action wire id"));
            }
            let av = format!("{sident}{aident}");
            let _ = write!(action_variants, "{av},");
            let wlit = Literal::string(&full_wire);
            let dlit = Literal::string(&did);
            let llit = Literal::string(label);
            let _ = write!(
                enc_arms,
                "Self::{av} => ::std::format!(\"{{}}:{{}}@{{rev}}\", {dlit}, {wlit}),"
            );
            let _ = write!(dec_arms, "{wlit} => Self::{av},");
            let _ = write!(
                btns_code,
                "::relega_omni::OmniButton::primary({action_enum}::{av}.encode_fenced(rev), {llit}),"
            );
            let _ = writeln!(mermaid, "    {sident} --> {sident} : {wire}");
        }
        let row_stmt = if btns_code.is_empty() {
            String::new()
        } else {
            format!(".row(::std::vec![{btns_code}])")
        };
        let _ = write!(
            render_arms,
            "{step_enum}::{sident} => ::relega_omni::OmniScreen::new({title_lit}, ::relega_omni::OmniRichText::plain(body)){row_stmt},"
        );
    }

    let did_lit = Literal::string(&did);
    let mermaid_lit = Literal::string(&mermaid);
    let code = format!(
        "/// Generated step enum for the `{name}` omni-channel dialog.\n\
        #[allow(missing_docs)]\n\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq, ::core::hash::Hash, ::serde::Serialize, ::serde::Deserialize)]\n\
        {vis}enum {step_enum} {{ {step_variants} }}\n\
        /// Generated fenced action enum for the `{name}` omni-channel dialog.\n\
        #[allow(missing_docs)]\n\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq, ::core::hash::Hash)]\n\
        {vis}enum {action_enum} {{ {action_variants} }}\n\
        #[allow(missing_docs)]\n\
        impl {action_enum} {{\n\
            {vis}fn encode_fenced(self, rev: u64) -> ::std::string::String {{\n\
                match self {{ {enc_arms} }}\n\
            }}\n\
            {vis}fn decode_fenced(raw: &str) -> ::core::option::Option<(Self, u64)> {{\n\
                let (head, rev_str) = raw.rsplit_once('@')?;\n\
                let rev = rev_str.parse::<u64>().ok()?;\n\
                let rest = head.strip_prefix(::core::concat!({did_lit}, \":\"))?;\n\
                let act = match rest {{ {dec_arms} _ => return ::core::option::Option::None }};\n\
                ::core::option::Option::Some((act, rev))\n\
            }}\n\
        }}\n\
        /// Generated multi-channel dialog descriptor for `{name}`.\n\
        #[allow(missing_docs)]\n\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::default::Default)]\n\
        {vis}struct {name};\n\
        #[allow(missing_docs)]\n\
        impl {name} {{\n\
            {vis}const ID: &'static str = {did_lit};\n\
            {vis}fn render_screen(step: {step_enum}, body: &str, rev: u64) -> ::relega_omni::OmniScreen {{\n\
                let _ = rev;\n\
                match step {{ {render_arms} }}\n\
            }}\n\
            {vis}const fn to_mermaid() -> &'static str {{ {mermaid_lit} }}\n\
        }}"
    );
    code.parse()
        .map_err(|_| (name.span(), "internal omni_dialog! codegen failure"))
}
