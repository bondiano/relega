//! Zero-dependency `proc_macro` implementations for `ui!`, `embed!`, `md!`, and `discord_dialog!`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, is_ident, parse_string_literal};

const MAX_V2_COMPONENTS: usize = 40;
const MAX_ACTION_ROW_BUTTONS: usize = 5;
const MAX_CUSTOM_ID_LEN: usize = 100;
const MAX_EMBED_TITLE_LEN: usize = 256;
const MAX_EMBED_DESC_LEN: usize = 4_096;
const MAX_EMBED_FIELDS: usize = 25;

fn split_comma_args(group: &Group) -> Vec<TokenStream> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for tok in group.stream() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ',') {
            if !cur.is_empty() {
                out.push(cur.into_iter().collect());
                cur = Vec::new();
            }
        } else {
            cur.push(tok);
        }
    }
    if !cur.is_empty() {
        out.push(cur.into_iter().collect());
    }
    out
}

fn check_literal_custom_id(ts: &TokenStream, span: Span) -> Result<(), Error> {
    let mut it = ts.clone().into_iter();
    if let (Some(tok), None) = (it.next(), it.next())
        && let Ok(lit) = parse_string_literal(&tok)
        && (lit.is_empty() || lit.len() > MAX_CUSTOM_ID_LEN)
    {
        return Err((span, "Discord button `custom_id` must be 1..=100 bytes"));
    }
    Ok(())
}

fn parse_button_expr(name: &str, args: &Group) -> Result<String, Error> {
    let parts = split_comma_args(args);
    if name == "link_button" {
        if parts.len() != 2 {
            return Err((args.span(), "expected `link_button(url, label)`"));
        }
        let url = parts[0].to_string();
        let label = parts[1].to_string();
        return Ok(format!(
            "::relega_discord_types::components::link_button({url}, {label})"
        ));
    }
    if parts.len() != 3 {
        return Err((
            args.span(),
            "expected `button(primary|secondary|success|danger, custom_id, label)`",
        ));
    }
    let style = match parts[0].to_string().trim() {
        "primary" => "Primary",
        "secondary" => "Secondary",
        "success" => "Success",
        "danger" => "Danger",
        _ => {
            return Err((
                args.span(),
                "button style must be `primary`, `secondary`, `success`, or `danger`",
            ));
        }
    };
    check_literal_custom_id(&parts[1], args.span())?;
    let cid = parts[1].to_string();
    let label = parts[2].to_string();
    Ok(format!(
        "::relega_discord_types::components::button(::relega_discord_types::models::ButtonStyleTypes::{style}, {cid}, {label})"
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "parses top-level and container-scoped Components V2 nodes while enforcing nesting and size limits"
)]
fn parse_ui_nodes(
    tokens: &mut Tokens,
    inside_container: bool,
    total_count: &mut usize,
) -> Result<Vec<String>, Error> {
    let mut nodes = Vec::new();
    while let Some(tok) = tokens.next() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ',' || p.as_char() == ';') {
            continue;
        }
        let TokenTree::Ident(kw) = tok else {
            return Err((
                tok.span(),
                "expected Components V2 node (`container`, `section`, `text`, `separator`, `row`)",
            ));
        };
        let kw_str = kw.to_string();
        let wrapper = if inside_container {
            "::relega_discord_types::components::ContainerChild"
        } else {
            "::relega_discord_types::components::MessageComponent"
        };

        match kw_str.as_str() {
            "container" => {
                if inside_container {
                    return Err((
                        kw.span(),
                        "Discord Components V2 forbids nesting a `container` inside another `container`",
                    ));
                }
                *total_count += 1;
                let mut accent = String::from("::core::option::Option::None");
                if let Some(TokenTree::Group(g)) = tokens.peek()
                    && g.delimiter() == Delimiter::Parenthesis
                {
                    let Some(TokenTree::Group(g)) = tokens.next() else {
                        return Err((kw.span(), "expected container options"));
                    };
                    let mut opts = g.stream().into_iter().peekable();
                    if is_ident(opts.peek(), "accent") {
                        opts.next();
                        let _ = opts.next();
                        let expr: TokenStream = opts.collect();
                        accent = format!("::core::option::Option::Some(({expr}) as i64)");
                    }
                }
                let Some(TokenTree::Group(body)) = tokens.next() else {
                    return Err((kw.span(), "expected `{ ... }` body after `container`"));
                };
                if body.delimiter() != Delimiter::Brace {
                    return Err((body.span(), "expected `{ ... }` body after `container`"));
                }
                let mut inner = body.stream().into_iter().peekable();
                let children = parse_ui_nodes(&mut inner, true, total_count)?;
                nodes.push(format!(
                    "{wrapper}::Container(::relega_discord_types::components::container(::std::vec![{}], {accent}))",
                    children.join(", ")
                ));
            }
            "text" => {
                *total_count += 1;
                let Some(TokenTree::Group(args)) = tokens.next() else {
                    return Err((kw.span(), "expected `text(\"...\")`"));
                };
                let expr = args.stream().to_string();
                nodes.push(format!(
                    "{wrapper}::TextDisplay(::relega_discord_types::components::text_display({expr}))"
                ));
            }
            "separator" => {
                *total_count += 1;
                let mut divider = String::from("true");
                let mut spacing = "Small";
                if let Some(TokenTree::Group(g)) = tokens.peek()
                    && g.delimiter() == Delimiter::Parenthesis
                {
                    let Some(TokenTree::Group(g)) = tokens.next() else {
                        return Err((kw.span(), "expected separator args"));
                    };
                    for part in split_comma_args(&g) {
                        let s = part.to_string();
                        if let Some(val) = s.strip_prefix("divider") {
                            val.trim_start_matches([' ', '='])
                                .trim()
                                .clone_into(&mut divider);
                        } else if let Some(val) = s.strip_prefix("spacing") {
                            let sp = val.trim_start_matches([' ', '=']).trim();
                            spacing = if sp == "large" { "Large" } else { "Small" };
                        }
                    }
                }
                nodes.push(format!(
                    "{wrapper}::Separator(::relega_discord_types::components::separator({divider}, ::relega_discord_types::models::MessageComponentSeparatorSpacingSize::{spacing}))"
                ));
            }
            "section" => {
                *total_count += 1;
                let Some(TokenTree::Group(opt_group)) = tokens.next() else {
                    return Err((
                        kw.span(),
                        "expected `section(accessory = button(...)) { ... }`",
                    ));
                };
                if opt_group.delimiter() != Delimiter::Parenthesis {
                    return Err((opt_group.span(), "expected `(...)` after `section`"));
                }
                let mut acc_tokens = opt_group.stream().into_iter().peekable();
                if is_ident(acc_tokens.peek(), "accessory") {
                    acc_tokens.next();
                    let _ = acc_tokens.next();
                }
                let Some(TokenTree::Ident(acc_fn)) = acc_tokens.next() else {
                    return Err((
                        opt_group.span(),
                        "section accessory must be `button(...)` or `link_button(...)`",
                    ));
                };
                let Some(TokenTree::Group(acc_args)) = acc_tokens.next() else {
                    return Err((acc_fn.span(), "expected accessory arguments"));
                };
                let btn_expr = parse_button_expr(&acc_fn.to_string(), &acc_args)?;
                *total_count += 1;

                let Some(TokenTree::Group(body)) = tokens.next() else {
                    return Err((
                        kw.span(),
                        "expected `{ text(...), ... }` body after `section(...)`",
                    ));
                };
                let mut inner = body.stream().into_iter().peekable();
                let mut texts = Vec::new();
                while let Some(it) = inner.next() {
                    if matches!(&it, TokenTree::Punct(p) if p.as_char() == ',' || p.as_char() == ';')
                    {
                        continue;
                    }
                    if !is_ident(Some(&it), "text") {
                        return Err((
                            it.span(),
                            "Discord Components V2 `section` children must be `text(...)` blocks",
                        ));
                    }
                    let Some(TokenTree::Group(targs)) = inner.next() else {
                        return Err((it.span(), "expected `text(...)`"));
                    };
                    *total_count += 1;
                    texts.push(format!(
                        "::relega_discord_types::components::text_display({})",
                        targs.stream()
                    ));
                }
                if texts.is_empty() || texts.len() > 3 {
                    return Err((
                        body.span(),
                        "Discord Components V2 `section` requires between 1 and 3 `text(...)` items",
                    ));
                }
                nodes.push(format!(
                    "{wrapper}::Section(::relega_discord_types::components::section(::std::vec![{}], ::relega_discord_types::components::SectionAccessory::Button({btn_expr})))",
                    texts.join(", ")
                ));
            }
            "row" => {
                *total_count += 1;
                let Some(TokenTree::Group(body)) = tokens.next() else {
                    return Err((kw.span(), "expected `{ button(...), ... }` after `row`"));
                };
                if body.delimiter() != Delimiter::Brace {
                    return Err((body.span(), "expected `{ ... }` after `row`"));
                }
                let mut inner = body.stream().into_iter().peekable();
                let mut btns = Vec::new();
                while let Some(it) = inner.next() {
                    if matches!(&it, TokenTree::Punct(p) if p.as_char() == ',' || p.as_char() == ';')
                    {
                        continue;
                    }
                    let TokenTree::Ident(bkw) = it else {
                        return Err((
                            it.span(),
                            "expected `button(...)` or `link_button(...)` in `row`",
                        ));
                    };
                    let bname = bkw.to_string();
                    if bname != "button" && bname != "link_button" {
                        return Err((
                            bkw.span(),
                            "expected `button(...)` or `link_button(...)` in `row`",
                        ));
                    }
                    let Some(TokenTree::Group(bargs)) = inner.next() else {
                        return Err((bkw.span(), "expected button arguments"));
                    };
                    let expr = parse_button_expr(&bname, &bargs)?;
                    *total_count += 1;
                    btns.push(format!(
                        "::relega_discord_types::components::ActionRowChild::Button({expr})"
                    ));
                }
                if btns.is_empty() || btns.len() > MAX_ACTION_ROW_BUTTONS {
                    return Err((
                        body.span(),
                        "Discord `ActionRow` must contain between 1 and 5 buttons",
                    ));
                }
                nodes.push(format!(
                    "{wrapper}::ActionRow(::relega_discord_types::components::action_row(::std::vec![{}]))",
                    btns.join(", ")
                ));
            }
            _ => {
                return Err((
                    kw.span(),
                    "unknown Components V2 node; supported: `container`, `section`, `text`, `separator`, `row`",
                ));
            }
        }
    }
    Ok(nodes)
}

pub(crate) fn expand_ui(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let mut total_count = 0_usize;
    let nodes = parse_ui_nodes(&mut tokens, false, &mut total_count)?;
    if total_count > MAX_V2_COMPONENTS {
        return Err((
            Span::call_site(),
            "Discord Components V2 allows at most 40 total components per message",
        ));
    }
    let code = format!("::std::vec![{}]", nodes.join(", "));
    code.parse()
        .map_err(|_| (Span::call_site(), "internal ui! codegen failure"))
}

#[expect(
    clippy::too_many_lines,
    reason = "parses embed! properties, validates Discord literal limits, and emits RichEmbed"
)]
pub(crate) fn expand_embed(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let mut title = String::from("::core::option::Option::None");
    let mut description = String::from("::core::option::Option::None");
    let mut color = String::from("::core::option::Option::None");
    let mut url = String::from("::core::option::Option::None");
    let mut fields = Vec::new();

    while let Some(tok) = tokens.next() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ',' || p.as_char() == ';') {
            continue;
        }
        let TokenTree::Ident(key) = tok else {
            return Err((tok.span(), "expected embed property name"));
        };
        let k = key.to_string();
        if k == "field" {
            let Some(TokenTree::Group(args)) = tokens.next() else {
                return Err((key.span(), "expected `field(name, value [, inline])`"));
            };
            let parts = split_comma_args(&args);
            if parts.len() < 2 || parts.len() > 3 {
                return Err((
                    args.span(),
                    "expected `field(name, value)` or `field(name, value, inline)`",
                ));
            }
            let fname = parts[0].to_string();
            let fval = parts[1].to_string();
            let inline = if parts.len() == 3 {
                let raw = parts[2].to_string();
                let cleaned = raw
                    .strip_prefix("inline")
                    .map_or(raw.as_str(), |r| r.trim_start_matches([' ', ':', '=']))
                    .trim();
                format!("::core::option::Option::Some({cleaned})")
            } else {
                "::core::option::Option::None".to_owned()
            };
            fields.push(format!(
                "::relega_discord_types::models::RichEmbedField {{\
                    name: ::std::string::String::from({fname}),\
                    value: ::std::string::String::from({fval}),\
                    inline: {inline},\
                }}"
            ));
            continue;
        }
        if !matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return Err((key.span(), "expected `:` after embed field name"));
        }
        let mut expr_tokens = Vec::new();
        while let Some(next) = tokens.peek() {
            if matches!(next, TokenTree::Punct(p) if p.as_char() == ',') {
                break;
            }
            if let Some(t) = tokens.next() {
                expr_tokens.push(t);
            }
        }
        if expr_tokens.len() == 1
            && let Ok(lit) = parse_string_literal(&expr_tokens[0])
        {
            if k == "title" && lit.chars().count() > MAX_EMBED_TITLE_LEN {
                return Err((key.span(), "Discord embed title exceeds 256 characters"));
            }
            if k == "description" && lit.chars().count() > MAX_EMBED_DESC_LEN {
                return Err((
                    key.span(),
                    "Discord embed description exceeds 4096 characters",
                ));
            }
        }
        let expr: TokenStream = expr_tokens.into_iter().collect();
        match k.as_str() {
            "title" => {
                title =
                    format!("::core::option::Option::Some(::std::string::String::from({expr}))");
            }
            "description" => {
                description =
                    format!("::core::option::Option::Some(::std::string::String::from({expr}))");
            }
            "url" => {
                url = format!("::core::option::Option::Some(::std::string::String::from({expr}))");
            }
            "color" => {
                color = format!("::core::option::Option::Some(({expr}) as i64)");
            }
            _ => {
                return Err((
                    key.span(),
                    "unknown embed property; supported: `title`, `description`, `color`, `url`, `field(...)`",
                ));
            }
        }
    }

    if fields.len() > MAX_EMBED_FIELDS {
        return Err((Span::call_site(), "Discord embeds allow at most 25 fields"));
    }

    let fields_expr = if fields.is_empty() {
        "::core::option::Option::None".to_owned()
    } else {
        format!(
            "::core::option::Option::Some(::std::vec![{}])",
            fields.join(", ")
        )
    };
    let code = format!(
        "::relega_discord_types::models::RichEmbed {{\
            title: {title},\
            description: {description},\
            color: {color},\
            url: {url},\
            fields: {fields_expr},\
            ..::core::default::Default::default()\
        }}"
    );
    code.parse()
        .map_err(|_| (Span::call_site(), "internal embed! codegen failure"))
}

#[expect(
    clippy::too_many_lines,
    reason = "parses all Discord markdown helpers and validates timestamp style codes"
)]
pub(crate) fn expand_md(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let mut stmts = String::new();
    while let Some(tok) = tokens.next() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ',') {
            continue;
        }
        match tok {
            TokenTree::Literal(lit) => {
                let _ = write!(stmts, "out.push_str({lit});");
            }
            TokenTree::Ident(id) => {
                let name = id.to_string();
                let Some(TokenTree::Group(args)) = tokens.next() else {
                    return Err((id.span(), "expected `(...)` after md! helper"));
                };
                let parts = split_comma_args(&args);
                match name.as_str() {
                    "bold" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"**{{}}**\", {}));",
                            parts[0]
                        );
                    }
                    "italic" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"*{{}}*\", {}));",
                            parts[0]
                        );
                    }
                    "underline" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"__{{}}__\", {}));",
                            parts[0]
                        );
                    }
                    "strike" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"~~{{}}~~\", {}));",
                            parts[0]
                        );
                    }
                    "spoiler" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"||{{}}||\", {}));",
                            parts[0]
                        );
                    }
                    "code" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"`{{}}`\", {}));",
                            parts[0]
                        );
                    }
                    "subtext" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"-# {{}}\", {}));",
                            parts[0]
                        );
                    }
                    "user" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"<@{{}}>\", {}));",
                            parts[0]
                        );
                    }
                    "role" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"<@&{{}}>\", {}));",
                            parts[0]
                        );
                    }
                    "channel" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"<#{{}}>\", {}));",
                            parts[0]
                        );
                    }
                    "slash" if parts.len() == 2 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"</{{}}:{{}}>\", {}, {}));",
                            parts[0], parts[1]
                        );
                    }
                    "ts" if parts.len() == 2 => {
                        let style = parts[1].to_string();
                        let style_trim = style.trim();
                        if !matches!(style_trim, "t" | "T" | "d" | "D" | "f" | "F" | "R") {
                            return Err((
                                args.span(),
                                "Discord timestamp style must be one of `t`, `T`, `d`, `D`, `f`, `F`, `R`",
                            ));
                        }
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::format!(\"<t:{{}}:{style_trim}>\", {}));",
                            parts[0]
                        );
                    }
                    "raw" if parts.len() == 1 => {
                        let _ = write!(
                            stmts,
                            "out.push_str(&::std::string::ToString::to_string(&{}));",
                            parts[0]
                        );
                    }
                    _ => {
                        return Err((
                            id.span(),
                            "unknown md! helper or wrong arity; supported: bold, italic, underline, strike, spoiler, code, subtext, user, role, channel, slash, ts, raw",
                        ));
                    }
                }
            }
            other => {
                return Err((
                    other.span(),
                    "expected string literal or md! formatting helper",
                ));
            }
        }
    }
    let code = format!("{{ let mut out = ::std::string::String::new(); {stmts} out }}");
    code.parse()
        .map_err(|_| (Span::call_site(), "internal md! codegen failure"))
}

struct DialogStepSpec {
    ident: String,
    title: String,
    actions: Vec<(String, String, String)>, // (ActionIdent, wire, label)
}

#[expect(
    clippy::too_many_lines,
    reason = "parses discord_dialog! definition, validates custom_id budgets, and emits Step/Action/Screen/Mermaid code"
)]
pub(crate) fn expand_discord_dialog(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let mut vis = String::new();
    if is_ident(tokens.peek(), "pub") {
        tokens.next();
        vis.push_str("pub");
        if let Some(TokenTree::Group(g)) = tokens.peek()
            && g.delimiter() == Delimiter::Parenthesis
            && let Some(tok) = tokens.next()
        {
            vis.push_str(&tok.to_string());
        }
        vis.push(' ');
    }
    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((Span::call_site(), "expected `dialog <Name> { ... }`"));
    };
    if kw.to_string() != "dialog" {
        return Err((kw.span(), "expected `dialog <Name> { ... }`"));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((kw.span(), "expected dialog name"));
    };
    let Some(TokenTree::Group(body)) = tokens.next() else {
        return Err((name.span(), "expected `{ ... }` dialog body"));
    };

    let mut items = body.stream().into_iter().peekable();
    let mut dialog_id: Option<String> = None;
    let mut ephemeral = true;
    let mut steps = Vec::new();

    while let Some(tok) = items.next() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ',' || p.as_char() == ';') {
            continue;
        }
        let TokenTree::Ident(key) = tok else {
            return Err((tok.span(), "expected `id`, `ephemeral`, or `steps`"));
        };
        let k = key.to_string();
        if k == "steps" {
            let Some(TokenTree::Group(sg)) = items.next() else {
                return Err((key.span(), "expected `{ ... }` after `steps`"));
            };
            let mut sitems = sg.stream().into_iter().peekable();
            while let Some(st) = sitems.next() {
                if matches!(&st, TokenTree::Punct(p) if p.as_char() == ',') {
                    continue;
                }
                let TokenTree::Ident(sident) = st else {
                    return Err((st.span(), "expected step identifier"));
                };
                let Some(TokenTree::Group(sbody)) = sitems.next() else {
                    return Err((sident.span(), "expected `{ title: ..., actions: [...] }`"));
                };
                let mut sb = sbody.stream().into_iter().peekable();
                let mut title = sident.to_string();
                let mut actions = Vec::new();
                while let Some(sk) = sb.next() {
                    if matches!(&sk, TokenTree::Punct(p) if p.as_char() == ',') {
                        continue;
                    }
                    let TokenTree::Ident(skid) = sk else {
                        return Err((sk.span(), "expected `title` or `actions`"));
                    };
                    let _ = sb.next(); // ':'
                    if skid.to_string() == "title" {
                        if let Some(v) = sb.next() {
                            title = parse_string_literal(&v)?;
                        }
                    } else if skid.to_string() == "actions" {
                        let Some(TokenTree::Group(ag)) = sb.next() else {
                            return Err((
                                skid.span(),
                                "expected `[Action(\"wire\", \"Label\"), ...]`",
                            ));
                        };
                        let mut aitems = ag.stream().into_iter().peekable();
                        while let Some(at) = aitems.next() {
                            if matches!(&at, TokenTree::Punct(p) if p.as_char() == ',') {
                                continue;
                            }
                            let TokenTree::Ident(aident) = at else {
                                return Err((at.span(), "expected action variant identifier"));
                            };
                            let Some(TokenTree::Group(aargs)) = aitems.next() else {
                                return Err((aident.span(), "expected `(\"wire\", \"Label\")`"));
                            };
                            let parts = split_comma_args(&aargs);
                            if parts.len() != 2 {
                                return Err((aargs.span(), "expected `(\"wire\", \"Label\")`"));
                            }
                            let wire_tok = parts[0]
                                .clone()
                                .into_iter()
                                .next()
                                .ok_or((aargs.span(), "expected string literal wire id"))?;
                            let lbl_tok = parts[1]
                                .clone()
                                .into_iter()
                                .next()
                                .ok_or((aargs.span(), "expected string literal label"))?;
                            actions.push((
                                aident.to_string(),
                                parse_string_literal(&wire_tok)?,
                                parse_string_literal(&lbl_tok)?,
                            ));
                        }
                        if actions.len() > MAX_ACTION_ROW_BUTTONS {
                            return Err((
                                ag.span(),
                                "discord_dialog! step supports at most 5 row buttons per step",
                            ));
                        }
                    } else {
                        return Err((
                            skid.span(),
                            "unknown step key; expected `title` or `actions`",
                        ));
                    }
                }
                steps.push(DialogStepSpec {
                    ident: sident.to_string(),
                    title,
                    actions,
                });
            }
            continue;
        }
        let _ = items.next(); // ':'
        let Some(val) = items.next() else {
            return Err((key.span(), "expected value"));
        };
        if k == "id" {
            dialog_id = Some(parse_string_literal(&val)?);
        } else if k == "ephemeral" {
            ephemeral = val.to_string() == "true";
        } else {
            return Err((key.span(), "unknown discord_dialog! option"));
        }
    }

    let did = dialog_id.ok_or((name.span(), "discord_dialog! requires `id: \"...\"`"))?;
    if did.is_empty() || did.contains([':', '@']) {
        return Err((
            name.span(),
            "discord_dialog! `id` must be non-empty and cannot contain `:` or `@`",
        ));
    }
    if steps.is_empty() {
        return Err((name.span(), "discord_dialog! requires at least one step"));
    }

    let step_enum = format!("{name}Step");
    let action_enum = format!("{name}Action");
    let mut step_variants = String::new();
    let mut action_variants = String::new();
    let mut enc_arms = String::new();
    let mut dec_arms = String::new();
    let mut render_arms = String::new();
    let mut mermaid = String::from("stateDiagram-v2\\n");
    let mut seen_wires = BTreeSet::new();

    for (idx, s) in steps.iter().enumerate() {
        let sident = &s.ident;
        let _ = write!(step_variants, "{sident},");
        if idx == 0 {
            let _ = write!(mermaid, "    [*] --> {sident}\\n");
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
            // Account for `<did>:<Step>:<wire>@999999`
            if did.len() + 1 + full_wire.len() + 7 > MAX_CUSTOM_ID_LEN {
                return Err((
                    name.span(),
                    "discord_dialog! custom_id + @<rev> headroom exceeds Discord's 100-byte limit",
                ));
            }
            if !seen_wires.insert(full_wire.clone()) {
                return Err((name.span(), "duplicate discord_dialog! action wire id"));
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
                "::relega_discord_types::components::ActionRowChild::Button(\
                    ::relega_discord_types::components::button(\
                        ::relega_discord_types::models::ButtonStyleTypes::Primary,\
                        {action_enum}::{av}.encode_fenced(rev),\
                        {llit},\
                    )\
                ),"
            );
            let _ = write!(mermaid, "    {sident} --> {sident} : {wire}\\n");
        }
        let row_child = if btns_code.is_empty() {
            String::new()
        } else {
            format!(
                "::relega_discord_types::components::ContainerChild::ActionRow(\
                    ::relega_discord_types::components::action_row(::std::vec![{btns_code}])\
                ),"
            )
        };
        let _ = write!(
            render_arms,
            "{step_enum}::{sident} => ::std::vec![\
                ::relega_discord_types::components::MessageComponent::Container(\
                    ::relega_discord_types::components::container(\
                        ::std::vec![\
                            ::relega_discord_types::components::ContainerChild::TextDisplay(\
                                ::relega_discord_types::components::text_display(\
                                    ::std::format!(\"### {{}}\\n{{body}}\", {title_lit})\
                                )\
                            ),\
                            {row_child}\
                        ],\
                        ::core::option::Option::Some(0x58_65F2),\
                    )\
                )\
            ],"
        );
    }

    let did_lit = Literal::string(&did);
    let mermaid_lit = Literal::string(&mermaid.replace("\\n", "\n"));
    let code = format!(
        "#[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq, ::core::hash::Hash, ::serde::Serialize, ::serde::Deserialize)]\
        {vis}enum {step_enum} {{ {step_variants} }}\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::cmp::PartialEq, ::core::cmp::Eq, ::core::hash::Hash)]\
        {vis}enum {action_enum} {{ {action_variants} }}\
        impl {action_enum} {{\
            {vis}fn encode_fenced(self, rev: u64) -> ::std::string::String {{\
                match self {{ {enc_arms} }}\
            }}\
            {vis}fn decode_fenced(raw: &str) -> ::core::option::Option<(Self, u64)> {{\
                let (head, rev_str) = raw.rsplit_once('@')?;\
                let rev = rev_str.parse::<u64>().ok()?;\
                let rest = head.strip_prefix(::core::concat!({did_lit}, \":\"))?;\
                let act = match rest {{ {dec_arms} _ => return ::core::option::Option::None }};\
                ::core::option::Option::Some((act, rev))\
            }}\
        }}\
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug, ::core::default::Default)]\
        {vis}struct {name};\
        impl {name} {{\
            {vis}const ID: &'static str = {did_lit};\
            {vis}const EPHEMERAL: bool = {ephemeral};\
            {vis}fn render_components(step: {step_enum}, body: &str, rev: u64) -> ::std::vec::Vec<::relega_discord_types::components::MessageComponent> {{\
                let _ = rev;\
                match step {{ {render_arms} }}\
            }}\
            {vis}const fn to_mermaid() -> &'static str {{ {mermaid_lit} }}\
        }}"
    );
    code.parse()
        .map_err(|_| (name.span(), "internal discord_dialog! codegen failure"))
}
