//! Implementation of the `#[actor(...)]` attribute macro.
//!
//! Generates typed message/action/reply enums, a `relega_core::bot::Plugin`
//! implementation, a routing helper, and (by default) a cloneable typed
//! `<Actor>Ref` client backed by `relega_tokio::DynActors`.

use std::fmt::Write;
use std::mem;

use proc_macro::{Delimiter, Group, Spacing, Span, TokenStream, TokenTree};

use crate::{Error, attributes, is_ident};

struct ActorOptions {
    key_ty: String,
    state_ty: String,
    deps_ty: String,
    error_ty: String,
    vis: String,
    core_crate: String,
    tokio_crate: String,
    msg_name: Option<String>,
    action_name: Option<String>,
    reply_name: Option<String>,
    ref_name: Option<String>,
    ctx_name: Option<String>,
    generate_ref: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MethodKind {
    AskInfallible,
    AskTry,
    AskChange,
    TellInfallible,
    TellTry,
    TellChange,
}

impl MethodKind {
    const fn is_ask(self) -> bool {
        matches!(self, Self::AskInfallible | Self::AskTry | Self::AskChange)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamKind {
    Ctx,
    StateRef,
    StateMut,
    Deps,
    Key,
    PayloadStrRef,
    PayloadRef,
    PayloadOwned,
}

struct MethodParam {
    name: String,
    ty: String,
    inner_ty: String,
    kind: ParamKind,
}

struct ActorMethod {
    name: String,
    variant: String,
    is_async: bool,
    kind: MethodKind,
    reply_ty: String,
    params: Vec<MethodParam>,
    uses_mut_state: bool,
    span: Span,
}

pub(crate) fn expand_actor(attr: TokenStream, item: TokenStream) -> Result<TokenStream, Error> {
    let options = parse_actor_options(attr)?;
    let parsed = parse_impl_block(item)?;

    let actor_name = &parsed.self_ty;
    let msg_name = options
        .msg_name
        .clone()
        .unwrap_or_else(|| format!("{actor_name}Msg"));
    let action_name = options
        .action_name
        .clone()
        .unwrap_or_else(|| format!("{actor_name}Action"));
    let reply_name = options
        .reply_name
        .clone()
        .unwrap_or_else(|| format!("{actor_name}Reply"));
    let ref_name = options
        .ref_name
        .clone()
        .unwrap_or_else(|| format!("{actor_name}Ref"));
    let ctx_name = options
        .ctx_name
        .clone()
        .unwrap_or_else(|| format!("{actor_name}Ctx"));

    let has_asks = parsed.methods.iter().any(|m| m.kind.is_ask());
    let mut out = String::new();

    // Re-emit cleaned impl block with actor-specific method/param attributes stripped.
    out.push_str(&parsed.cleaned_impl);
    out.push('\n');

    emit_types(
        &mut out,
        &options,
        actor_name,
        &msg_name,
        &action_name,
        &reply_name,
        &ctx_name,
        &parsed.methods,
        has_asks,
    );
    emit_plugin_impl(
        &mut out,
        &options,
        actor_name,
        &msg_name,
        &action_name,
        &reply_name,
        &ctx_name,
        &parsed.methods,
        has_asks,
    )?;
    if options.generate_ref {
        emit_ref_client(
            &mut out,
            &options,
            &msg_name,
            &action_name,
            &reply_name,
            &ref_name,
            &parsed.methods,
            has_asks,
        );
    }

    out.parse()
        .map_err(|_| (parsed.span, "failed to emit generated #[actor] items"))
}

fn parse_actor_options(attr: TokenStream) -> Result<ActorOptions, Error> {
    let mut key_ty = None;
    let mut state_ty = None;
    let mut deps_ty = None;
    let mut error_ty = None;
    let mut vis = String::from("pub(crate)");
    let mut core_crate = String::from("::relega_core");
    let mut tokio_crate = String::from("::relega_tokio");
    let mut msg_name = None;
    let mut action_name = None;
    let mut reply_name = None;
    let mut ref_name = None;
    let mut ctx_name = None;
    let mut generate_ref = true;

    let pairs = split_top_level_commas(attr.into_iter().collect());
    for pair in pairs {
        if pair.is_empty() {
            continue;
        }
        let Some(TokenTree::Ident(key)) = pair.first() else {
            return Err((pair[0].span(), "expected option name in #[actor(...)]"));
        };
        if !matches!(pair.get(1), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
            return Err((
                key.span(),
                "expected `=` after option name in #[actor(...)]",
            ));
        }
        let value = tokens_to_string(&pair[2..]).trim().to_owned();
        if value.is_empty() && key.to_string() != "vis" {
            return Err((key.span(), "missing value for #[actor(...)] option"));
        }
        match key.to_string().as_str() {
            "key" => key_ty = Some(value),
            "state" => state_ty = Some(value),
            "deps" => deps_ty = Some(value),
            "error" => error_ty = Some(value),
            "vis" => vis = value,
            "core_crate" => core_crate = value,
            "tokio_crate" => tokio_crate = value,
            "msg" => msg_name = Some(value),
            "action" => action_name = Some(value),
            "reply" => reply_name = Some(value),
            "ref_name" => ref_name = Some(value),
            "ctx_name" => ctx_name = Some(value),
            "generate_ref" => match value.as_str() {
                "true" => generate_ref = true,
                "false" => generate_ref = false,
                _ => {
                    return Err((key.span(), "`generate_ref` must be `true` or `false`"));
                }
            },
            _ => {
                return Err((
                    key.span(),
                    "unknown #[actor(...)] option (supported: key, state, deps, error, vis, core_crate, tokio_crate, msg, action, reply, ref_name, ctx_name, generate_ref)",
                ));
            }
        }
    }

    let key_ty = key_ty.ok_or((Span::call_site(), "#[actor(...)] requires `key = <Type>`"))?;
    let state_ty =
        state_ty.ok_or((Span::call_site(), "#[actor(...)] requires `state = <Type>`"))?;
    let deps_ty = deps_ty.unwrap_or_else(|| String::from("()"));
    let error_ty = error_ty.unwrap_or_else(|| String::from("::core::convert::Infallible"));

    Ok(ActorOptions {
        key_ty,
        state_ty,
        deps_ty,
        error_ty,
        vis,
        core_crate,
        tokio_crate,
        msg_name,
        action_name,
        reply_name,
        ref_name,
        ctx_name,
        generate_ref,
    })
}

struct ParsedImpl {
    self_ty: String,
    cleaned_impl: String,
    methods: Vec<ActorMethod>,
    span: Span,
}

fn parse_impl_block(item: TokenStream) -> Result<ParsedImpl, Error> {
    let mut tokens = item.into_iter().peekable();
    let mut outer_attrs = String::new();
    for attr in attributes(&mut tokens) {
        let _ = writeln!(outer_attrs, "#[{}]", attr.stream());
    }

    let Some(impl_tok) = tokens.next() else {
        return Err((
            Span::call_site(),
            "#[actor] must be applied to an `impl` block",
        ));
    };
    if !is_ident(Some(&impl_tok), "impl") {
        return Err((
            impl_tok.span(),
            "#[actor] must be applied to an `impl` block",
        ));
    }

    let mut header_tokens = Vec::new();
    let mut body_group = None;
    for tok in tokens {
        if let TokenTree::Group(g) = &tok
            && g.delimiter() == Delimiter::Brace
        {
            body_group = Some(g.clone());
            break;
        }
        header_tokens.push(tok);
    }
    let body = body_group.ok_or((impl_tok.span(), "expected `{ ... }` impl body"))?;
    let self_ty = extract_simple_type_name(&header_tokens).ok_or((
        impl_tok.span(),
        "#[actor] requires a concrete `impl MyActor { ... }` block",
    ))?;

    let mut methods = Vec::new();
    let mut cleaned_body = String::new();
    let mut items = body.stream().into_iter().peekable();

    while items.peek().is_some() {
        let raw_attrs: Vec<Group> = attributes(&mut items).collect();
        let (method_attr, kept_attrs) = extract_method_attr(&raw_attrs)?;

        // Collect all tokens of this impl item through its `{ ... }` body or `;`.
        let mut item_tokens = Vec::new();
        for tok in items.by_ref() {
            let done = matches!(&tok, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
                || matches!(&tok, TokenTree::Punct(p) if p.as_char() == ';');
            item_tokens.push(tok);
            if done {
                break;
            }
        }

        if let Some(attr) = method_attr {
            let (parsed_method, cleaned_fn) =
                parse_actor_method(&item_tokens, attr.kind, attr.explicit_reply)?;
            for a in kept_attrs {
                let _ = writeln!(cleaned_body, "#[{}]", a.stream());
            }
            cleaned_body.push_str(&cleaned_fn);
            cleaned_body.push('\n');
            methods.push(parsed_method);
        } else {
            for a in kept_attrs {
                let _ = writeln!(cleaned_body, "#[{}]", a.stream());
            }
            cleaned_body.push_str(&tokens_to_string(&item_tokens));
            cleaned_body.push('\n');
        }
    }

    if methods.is_empty() {
        return Err((
            impl_tok.span(),
            "#[actor] requires at least one #[ask] or #[tell] method",
        ));
    }

    let header_str = tokens_to_string(&header_tokens);
    let cleaned_impl = format!("{outer_attrs}impl {header_str} {{\n{cleaned_body}}}");
    Ok(ParsedImpl {
        self_ty,
        cleaned_impl,
        methods,
        span: impl_tok.span(),
    })
}

fn extract_simple_type_name(tokens: &[TokenTree]) -> Option<String> {
    if tokens.len() == 1
        && let TokenTree::Ident(id) = &tokens[0]
    {
        return Some(id.to_string());
    }
    None
}

struct MethodAttrSpec {
    kind: MethodKind,
    explicit_reply: Option<String>,
}

fn extract_method_attr(attrs: &[Group]) -> Result<(Option<MethodAttrSpec>, Vec<Group>), Error> {
    let mut found = None;
    let mut kept = Vec::new();
    for attr in attrs {
        let mut inner = attr.stream().into_iter().peekable();
        let Some(TokenTree::Ident(name)) = inner.next() else {
            kept.push(attr.clone());
            continue;
        };
        let name_str = name.to_string();
        if name_str != "ask" && name_str != "tell" {
            kept.push(attr.clone());
            continue;
        }
        if found.is_some() {
            return Err((
                name.span(),
                "duplicate #[ask] / #[tell] attribute on method",
            ));
        }
        let is_ask = name_str == "ask";
        let mut mode = None;
        let mut explicit_reply = None;

        if let Some(TokenTree::Group(args)) = inner.next() {
            if args.delimiter() != Delimiter::Parenthesis {
                return Err((
                    args.span(),
                    "expected parenthesized options in #[ask(...)] / #[tell(...)]",
                ));
            }
            for part in split_top_level_commas(args.stream().into_iter().collect()) {
                if part.is_empty() {
                    continue;
                }
                let Some(TokenTree::Ident(opt)) = part.first() else {
                    return Err((part[0].span(), "expected option identifier"));
                };
                match opt.to_string().as_str() {
                    "try" => mode = Some("try"),
                    "change" => mode = Some("change"),
                    "reply" => {
                        if !matches!(part.get(1), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                            return Err((opt.span(), "expected `reply = <Type>`"));
                        }
                        explicit_reply = Some(tokens_to_string(&part[2..]).trim().to_owned());
                    }
                    _ => {
                        return Err((
                            opt.span(),
                            "unknown #[ask]/#[tell] option (supported: try, change, reply = Type)",
                        ));
                    }
                }
            }
        }

        let kind = match (is_ask, mode) {
            (true, None) => MethodKind::AskInfallible,
            (true, Some("try")) => MethodKind::AskTry,
            (true, Some("change")) => MethodKind::AskChange,
            (false, None) => MethodKind::TellInfallible,
            (false, Some("try")) => MethodKind::TellTry,
            (false, Some("change")) => MethodKind::TellChange,
            _ => unreachable!(),
        };
        found = Some(MethodAttrSpec {
            kind,
            explicit_reply,
        });
    }
    Ok((found, kept))
}

fn parse_actor_method(
    tokens: &[TokenTree],
    kind: MethodKind,
    explicit_reply: Option<String>,
) -> Result<(ActorMethod, String), Error> {
    let mut idx = 0;
    let mut prefix = Vec::new();
    // Optional visibility (`pub`, `pub(crate)`, etc.)
    if is_ident(tokens.get(idx), "pub") {
        prefix.push(tokens[idx].clone());
        idx += 1;
        if let Some(TokenTree::Group(g)) = tokens.get(idx)
            && g.delimiter() == Delimiter::Parenthesis
        {
            prefix.push(tokens[idx].clone());
            idx += 1;
        }
    }
    let is_async = if is_ident(tokens.get(idx), "async") {
        prefix.push(tokens[idx].clone());
        idx += 1;
        true
    } else {
        false
    };
    if !is_ident(tokens.get(idx), "fn") {
        return Err((
            tokens
                .get(idx)
                .map_or_else(Span::call_site, TokenTree::span),
            "#[ask] / #[tell] must be placed on a method (`fn` or `async fn`)",
        ));
    }
    let fn_span = tokens[idx].span();
    prefix.push(tokens[idx].clone());
    idx += 1;

    let Some(TokenTree::Ident(name_ident)) = tokens.get(idx) else {
        return Err((fn_span, "expected method name"));
    };
    let name = name_ident.to_string();
    let variant = to_upper_camel(&name);
    prefix.push(tokens[idx].clone());
    idx += 1;

    let Some(TokenTree::Group(params_group)) = tokens.get(idx) else {
        return Err((name_ident.span(), "expected method parameter list `(...)`"));
    };
    if params_group.delimiter() != Delimiter::Parenthesis {
        return Err((params_group.span(), "expected `(...)` parameter list"));
    }
    idx += 1;

    // Parse return type (up to `{`).
    let mut ret_tokens = Vec::new();
    let mut body_tok = None;
    for tok in &tokens[idx..] {
        if let TokenTree::Group(g) = tok
            && g.delimiter() == Delimiter::Brace
        {
            body_tok = Some(tok.clone());
            break;
        }
        ret_tokens.push(tok.clone());
    }
    let body_tok = body_tok.ok_or((name_ident.span(), "expected method body `{ ... }`"))?;

    let ret_ty = extract_return_type(&ret_tokens);
    let reply_ty = resolve_reply_type(kind, ret_ty.as_deref(), explicit_reply, name_ident.span())?;

    let (params, cleaned_params_str) = parse_method_params(params_group)?;
    let uses_mut_state = params.iter().any(|p| p.kind == ParamKind::StateMut);

    let ret_str = if ret_tokens.is_empty() {
        String::new()
    } else {
        format!(" {}", tokens_to_string(&ret_tokens))
    };
    let cleaned_fn = format!(
        "{}({cleaned_params_str}){ret_str} {}",
        tokens_to_string(&prefix),
        tokens_to_string(&[body_tok])
    );

    Ok((
        ActorMethod {
            name,
            variant,
            is_async,
            kind,
            reply_ty,
            params,
            uses_mut_state,
            span: name_ident.span(),
        },
        cleaned_fn,
    ))
}

fn extract_return_type(ret_tokens: &[TokenTree]) -> Option<String> {
    if ret_tokens.len() >= 2
        && matches!(&ret_tokens[0], TokenTree::Punct(p) if p.as_char() == '-')
        && matches!(&ret_tokens[1], TokenTree::Punct(p) if p.as_char() == '>')
    {
        return Some(tokens_to_string(&ret_tokens[2..]).trim().to_owned());
    }
    None
}

fn resolve_reply_type(
    kind: MethodKind,
    ret_ty: Option<&str>,
    explicit_reply: Option<String>,
    span: Span,
) -> Result<String, Error> {
    if !kind.is_ask() {
        return Ok(String::from("()"));
    }
    if let Some(explicit) = explicit_reply {
        return Ok(explicit);
    }
    let raw = ret_ty.unwrap_or("()");
    match kind {
        MethodKind::AskInfallible => Ok(raw.to_owned()),
        MethodKind::AskTry => {
            let args = extract_generic_args(raw).ok_or((
                span,
                "#[ask(try)] expects `Result<T, E>` (or specify `#[ask(try, reply = T)]`)",
            ))?;
            Ok(args.first().cloned().unwrap_or_else(|| String::from("()")))
        }
        MethodKind::AskChange => {
            let outer = extract_generic_args(raw).ok_or((
                span,
                "#[ask(change)] expects `Result<Change<S, T>, E>` (or specify `#[ask(change, reply = T)]`)",
            ))?;
            let change_ty = outer
                .first()
                .ok_or((span, "#[ask(change)] expects `Result<Change<S, T>, E>`"))?;
            let change_args = extract_generic_args(change_ty).ok_or((
                span,
                "#[ask(change)] expects `Change<S, T>` inside `Result`",
            ))?;
            Ok(change_args
                .get(1)
                .cloned()
                .unwrap_or_else(|| String::from("()")))
        }
        MethodKind::TellInfallible | MethodKind::TellTry | MethodKind::TellChange => {
            Ok(String::from("()"))
        }
    }
}

fn parse_method_params(group: &Group) -> Result<(Vec<MethodParam>, String), Error> {
    let raw_parts = split_top_level_commas(group.stream().into_iter().collect());
    let mut cleaned_parts = Vec::new();
    let mut params = Vec::new();

    for (idx, part) in raw_parts.into_iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            let s = tokens_to_string(&part);
            if !s.contains("self") {
                return Err((group.span(), "#[ask]/#[tell] methods must take `&self`"));
            }
            cleaned_parts.push(s);
            continue;
        }

        let (attrs, rest) = split_leading_attrs(&part);
        let (explicit_kind, kept_attrs) = extract_param_attr(&attrs)?;

        let mut cleaned_param = String::new();
        for a in kept_attrs {
            let _ = write!(cleaned_param, "#[{}] ", a.stream());
        }
        cleaned_param.push_str(&tokens_to_string(rest));
        cleaned_parts.push(cleaned_param);

        // Split `name: Type` (allowing optional `mut` before `name`).
        let mut r_idx = 0;
        if is_ident(rest.get(r_idx), "mut") {
            r_idx += 1;
        }
        let Some(TokenTree::Ident(param_name)) = rest.get(r_idx) else {
            return Err((group.span(), "expected parameter name in #[actor] method"));
        };
        let name = param_name.to_string();
        r_idx += 1;
        if !matches!(rest.get(r_idx), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return Err((param_name.span(), "expected `:` after parameter name"));
        }
        let ty_tokens = &rest[r_idx + 1..];
        let ty = tokens_to_string(ty_tokens).trim().to_owned();
        let (is_ref, is_mut_ref, inner_ty) = strip_leading_ref(ty_tokens);

        let kind = match explicit_kind {
            Some("ctx") => ParamKind::Ctx,
            Some("deps") => ParamKind::Deps,
            Some("key") => ParamKind::Key,
            Some("state") => {
                if is_mut_ref {
                    ParamKind::StateMut
                } else {
                    ParamKind::StateRef
                }
            }
            Some(_) => unreachable!(),
            None => match name.as_str() {
                "ctx" => ParamKind::Ctx,
                "deps" => ParamKind::Deps,
                "key" => ParamKind::Key,
                "state" => {
                    if is_mut_ref {
                        ParamKind::StateMut
                    } else {
                        ParamKind::StateRef
                    }
                }
                _ => {
                    if is_mut_ref {
                        return Err((
                            param_name.span(),
                            "payload parameters cannot be `&mut`; mark state with `#[state] state: &mut S`",
                        ));
                    }
                    if is_ref && inner_ty.trim() == "str" {
                        ParamKind::PayloadStrRef
                    } else if is_ref {
                        ParamKind::PayloadRef
                    } else {
                        ParamKind::PayloadOwned
                    }
                }
            },
        };

        params.push(MethodParam {
            name,
            ty,
            inner_ty,
            kind,
        });
    }

    Ok((params, cleaned_parts.join(", ")))
}

fn split_leading_attrs(tokens: &[TokenTree]) -> (Vec<Group>, &[TokenTree]) {
    let mut attrs = Vec::new();
    let mut idx = 0;
    while idx + 1 < tokens.len()
        && matches!(&tokens[idx], TokenTree::Punct(p) if p.as_char() == '#')
        && let TokenTree::Group(g) = &tokens[idx + 1]
        && g.delimiter() == Delimiter::Bracket
    {
        attrs.push(g.clone());
        idx += 2;
    }
    (attrs, &tokens[idx..])
}

fn extract_param_attr(attrs: &[Group]) -> Result<(Option<&'static str>, Vec<Group>), Error> {
    let mut found = None;
    let mut kept = Vec::new();
    for attr in attrs {
        let mut inner = attr.stream().into_iter();
        if let Some(TokenTree::Ident(id)) = inner.next()
            && inner.next().is_none()
        {
            let matched = match id.to_string().as_str() {
                "ctx" => Some("ctx"),
                "state" => Some("state"),
                "deps" => Some("deps"),
                "key" => Some("key"),
                _ => None,
            };
            if let Some(tag) = matched {
                if found.is_some() {
                    return Err((id.span(), "duplicate parameter role attribute"));
                }
                found = Some(tag);
                continue;
            }
        }
        kept.push(attr.clone());
    }
    Ok((found, kept))
}

fn strip_leading_ref(tokens: &[TokenTree]) -> (bool, bool, String) {
    if !matches!(tokens.first(), Some(TokenTree::Punct(p)) if p.as_char() == '&') {
        return (false, false, tokens_to_string(tokens).trim().to_owned());
    }
    let mut i = 1;
    // Skip optional lifetime `'a`
    if matches!(tokens.get(i), Some(TokenTree::Punct(p)) if p.as_char() == '\'') {
        i += 2;
    }
    let is_mut = if is_ident(tokens.get(i), "mut") {
        i += 1;
        true
    } else {
        false
    };
    (
        true,
        is_mut,
        tokens_to_string(&tokens[i..]).trim().to_owned(),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "code generator passes resolved identifiers cleanly"
)]
fn emit_types(
    out: &mut String,
    opt: &ActorOptions,
    actor_name: &str,
    msg_name: &str,
    action_name: &str,
    reply_name: &str,
    ctx_name: &str,
    methods: &[ActorMethod],
    has_asks: bool,
) {
    let vis = &opt.vis;
    let key_ty = &opt.key_ty;
    let state_ty = &opt.state_ty;
    let deps_ty = &opt.deps_ty;
    let err_ty = &opt.error_ty;
    let tokio_crate = &opt.tokio_crate;

    let allow = "#[allow(missing_docs, unreachable_pub, dead_code, clippy::all, clippy::pedantic, clippy::absolute_paths)]";

    let _ = writeln!(
        out,
        "{allow}\n{vis} struct {msg_name} {{\n    {vis} key: {key_ty},\n    {vis} action: {action_name},\n}}"
    );

    let _ = writeln!(out, "{allow}\n{vis} enum {action_name} {{");
    for m in methods {
        let payload_fields: Vec<String> = m
            .params
            .iter()
            .filter_map(|p| match p.kind {
                ParamKind::PayloadStrRef => Some(format!("{}: ::std::string::String", p.name)),
                ParamKind::PayloadRef => Some(format!("{}: {}", p.name, p.inner_ty)),
                ParamKind::PayloadOwned => Some(format!("{}: {}", p.name, p.ty)),
                ParamKind::Ctx
                | ParamKind::StateRef
                | ParamKind::StateMut
                | ParamKind::Deps
                | ParamKind::Key => None,
            })
            .collect();
        if payload_fields.is_empty() {
            let _ = writeln!(out, "    {},", m.variant);
        } else {
            let _ = writeln!(
                out,
                "    {} {{ {} }},",
                m.variant,
                payload_fields.join(", ")
            );
        }
    }
    let _ = writeln!(out, "}}");

    if has_asks {
        let _ = writeln!(out, "{allow}\n{vis} enum {reply_name} {{");
        for m in methods.iter().filter(|m| m.kind.is_ask()) {
            let _ = writeln!(out, "    {}({}),", m.variant, m.reply_ty);
        }
        let _ = writeln!(out, "}}");
    } else {
        let _ = writeln!(out, "{allow}\n{vis} type {reply_name} = ();");
    }

    if opt.generate_ref {
        let _ = writeln!(
            out,
            "{allow}\n{vis} type {ctx_name}<'a> = {tokio_crate}::ActorCtx<'a, {key_ty}, {state_ty}, {deps_ty}, {msg_name}, {err_ty}, {reply_name}>;"
        );
    }

    let _ = writeln!(
        out,
        "{allow}\nimpl {actor_name} {{\n    {vis} fn route_key(msg: &{msg_name}) -> ::core::option::Option<{key_ty}> {{\n        ::core::option::Option::Some(::core::clone::Clone::clone(&msg.key))\n    }}\n}}"
    );
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "code generator emits complete Plugin match arms in one pass"
)]
fn emit_plugin_impl(
    out: &mut String,
    opt: &ActorOptions,
    actor_name: &str,
    msg_name: &str,
    action_name: &str,
    reply_name: &str,
    ctx_name: &str,
    methods: &[ActorMethod],
    has_asks: bool,
) -> Result<(), Error> {
    let core_crate = &opt.core_crate;
    let state_ty = &opt.state_ty;
    let deps_ty = &opt.deps_ty;
    let err_ty = &opt.error_ty;

    let allow = "#[allow(missing_docs, unreachable_pub, dead_code, unused_variables, clippy::all, clippy::pedantic, clippy::absolute_paths)]";

    let _ = writeln!(
        out,
        "{allow}\nimpl {core_crate}::bot::Plugin<{state_ty}, {err_ty}, {deps_ty}, {msg_name}, {reply_name}> for {actor_name} {{\n    async fn handle(\n        &self,\n        __ctx: {core_crate}::bot::Context<'_, {state_ty}, {deps_ty}, {msg_name}>,\n    ) -> ::core::result::Result<{core_crate}::bot::Change<{state_ty}, {reply_name}>, {err_ty}> {{"
    );
    let _ = writeln!(out, "        match &__ctx.update.action {{");

    for m in methods {
        if m.uses_mut_state && matches!(m.kind, MethodKind::AskChange | MethodKind::TellChange) {
            return Err((
                m.span,
                "do not combine `#[ask(change)]`/`#[tell(change)]` with `state: &mut S`; return `Change` with `&S` or use `#[ask]`/`#[ask(try)]` with `&mut S`",
            ));
        }

        let pat_fields: Vec<&str> = m
            .params
            .iter()
            .filter_map(|p| match p.kind {
                ParamKind::PayloadStrRef | ParamKind::PayloadRef | ParamKind::PayloadOwned => {
                    Some(p.name.as_str())
                }
                ParamKind::Ctx
                | ParamKind::StateRef
                | ParamKind::StateMut
                | ParamKind::Deps
                | ParamKind::Key => None,
            })
            .collect();
        let pattern = if pat_fields.is_empty() {
            format!("{action_name}::{}", m.variant)
        } else {
            format!(
                "{action_name}::{} {{ {} }}",
                m.variant,
                pat_fields.join(", ")
            )
        };

        let _ = writeln!(out, "            {pattern} => {{");
        if m.uses_mut_state {
            let _ = writeln!(
                out,
                "                let mut __next_state = ::core::clone::Clone::clone(__ctx.session);"
            );
        }
        let needs_actor_ctx = m.params.iter().any(|p| p.kind == ParamKind::Ctx);
        if needs_actor_ctx && opt.generate_ref {
            let _ = writeln!(
                out,
                "                let __actor_ctx = {ctx_name}::from_context(&__ctx.update.key, &__ctx);"
            );
        }

        let call_args: Vec<String> = m
            .params
            .iter()
            .map(|p| match p.kind {
                ParamKind::Ctx => {
                    if opt.generate_ref {
                        String::from("&__actor_ctx")
                    } else {
                        String::from("&__ctx")
                    }
                }
                ParamKind::StateRef => String::from("__ctx.session"),
                ParamKind::StateMut => String::from("&mut __next_state"),
                ParamKind::Deps => String::from("__ctx.deps"),
                ParamKind::Key => String::from("&__ctx.update.key"),
                ParamKind::PayloadStrRef => format!("{}.as_str()", p.name),
                ParamKind::PayloadRef => p.name.clone(),
                ParamKind::PayloadOwned => format!("::core::clone::Clone::clone({})", p.name),
            })
            .collect();

        let await_suffix = if m.is_async { ".await" } else { "" };
        let call_expr = format!("self.{}({}){await_suffix}", m.name, call_args.join(", "));
        let v = &m.variant;

        match m.kind {
            MethodKind::AskInfallible => {
                let _ = writeln!(out, "                let __res = {call_expr};");
                if m.uses_mut_state {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::SetAndReply(__next_state, {reply_name}::{v}(__res)))"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::Reply({reply_name}::{v}(__res)))"
                    );
                }
            }
            MethodKind::AskTry => {
                let _ = writeln!(out, "                let __res = {call_expr}?;");
                if m.uses_mut_state {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::SetAndReply(__next_state, {reply_name}::{v}(__res)))"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::Reply({reply_name}::{v}(__res)))"
                    );
                }
            }
            MethodKind::AskChange => {
                let _ = writeln!(out, "                let __chg = {call_expr}?;");
                let _ = writeln!(
                    out,
                    "                ::core::result::Result::Ok(match __chg {{\n                    {core_crate}::bot::Change::Pass => {core_crate}::bot::Change::Pass,\n                    {core_crate}::bot::Change::Handled => {core_crate}::bot::Change::Handled,\n                    {core_crate}::bot::Change::Set(__s) => {core_crate}::bot::Change::Set(__s),\n                    {core_crate}::bot::Change::Reply(__r) => {core_crate}::bot::Change::Reply({reply_name}::{v}(__r)),\n                    {core_crate}::bot::Change::SetAndReply(__s, __r) => {core_crate}::bot::Change::SetAndReply(__s, {reply_name}::{v}(__r)),\n                }})"
                );
            }
            MethodKind::TellInfallible => {
                let _ = writeln!(out, "                {call_expr};");
                if m.uses_mut_state {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::Set(__next_state))"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::Handled)"
                    );
                }
            }
            MethodKind::TellTry => {
                let _ = writeln!(out, "                {call_expr}?;");
                if m.uses_mut_state {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::Set(__next_state))"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok({core_crate}::bot::Change::Handled)"
                    );
                }
            }
            MethodKind::TellChange => {
                let _ = writeln!(out, "                let __chg = {call_expr}?;");
                if has_asks {
                    let _ = writeln!(
                        out,
                        "                ::core::result::Result::Ok(match __chg {{\n                    {core_crate}::bot::Change::Pass => {core_crate}::bot::Change::Pass,\n                    {core_crate}::bot::Change::Handled | {core_crate}::bot::Change::Reply(()) => {core_crate}::bot::Change::Handled,\n                    {core_crate}::bot::Change::Set(__s) | {core_crate}::bot::Change::SetAndReply(__s, ()) => {core_crate}::bot::Change::Set(__s),\n                }})"
                    );
                } else {
                    let _ = writeln!(out, "                ::core::result::Result::Ok(__chg)");
                }
            }
        }
        let _ = writeln!(out, "            }}");
    }

    let _ = writeln!(out, "        }}\n    }}\n}}");
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "code generator passes resolved identifiers cleanly"
)]
fn emit_ref_client(
    out: &mut String,
    opt: &ActorOptions,
    msg_name: &str,
    action_name: &str,
    reply_name: &str,
    ref_name: &str,
    methods: &[ActorMethod],
    has_asks: bool,
) {
    let vis = &opt.vis;
    let key_ty = &opt.key_ty;
    let err_ty = &opt.error_ty;
    let tokio_crate = &opt.tokio_crate;
    let allow = "#[allow(missing_docs, unreachable_pub, dead_code, unreachable_patterns, clippy::all, clippy::pedantic, clippy::absolute_paths)]";

    let _ = writeln!(
        out,
        "{allow}\n#[derive(Clone)]\n{vis} struct {ref_name} {{\n    actors: {tokio_crate}::DynActors<{key_ty}, {msg_name}, {err_ty}, {reply_name}>,\n}}"
    );

    let _ = writeln!(out, "{allow}\nimpl {ref_name} {{");
    let _ = writeln!(
        out,
        "    {vis} fn new(actors: {tokio_crate}::DynActors<{key_ty}, {msg_name}, {err_ty}, {reply_name}>) -> Self {{\n        Self {{ actors }}\n    }}"
    );
    let _ = writeln!(
        out,
        "    {vis} fn actors(&self) -> &{tokio_crate}::DynActors<{key_ty}, {msg_name}, {err_ty}, {reply_name}> {{\n        &self.actors\n    }}"
    );
    let _ = writeln!(
        out,
        "    {vis} async fn health(&self, probe: ::core::time::Duration) -> {tokio_crate}::HealthReport {{\n        self.actors.health(probe).await\n    }}"
    );
    let _ = writeln!(
        out,
        "    {vis} async fn shutdown(&self, grace: ::core::time::Duration) -> bool {{\n        self.actors.shutdown(grace).await\n    }}"
    );

    for m in methods {
        let mut sig_args = vec![format!("key: {key_ty}")];
        let mut field_inits = Vec::new();
        for p in &m.params {
            match p.kind {
                ParamKind::PayloadStrRef => {
                    sig_args.push(format!(
                        "{}: impl ::core::convert::Into<::std::string::String>",
                        p.name
                    ));
                    field_inits.push(format!("{}: {}.into()", p.name, p.name));
                }
                ParamKind::PayloadRef => {
                    sig_args.push(format!("{}: {}", p.name, p.inner_ty));
                    field_inits.push(p.name.clone());
                }
                ParamKind::PayloadOwned => {
                    sig_args.push(format!("{}: {}", p.name, p.ty));
                    field_inits.push(p.name.clone());
                }
                ParamKind::Ctx
                | ParamKind::StateRef
                | ParamKind::StateMut
                | ParamKind::Deps
                | ParamKind::Key => {}
            }
        }
        let action_expr = if field_inits.is_empty() {
            format!("{action_name}::{}", m.variant)
        } else {
            format!(
                "{action_name}::{} {{ {} }}",
                m.variant,
                field_inits.join(", ")
            )
        };
        let args_str = sig_args.join(", ");

        if m.kind.is_ask() && has_asks {
            let v = &m.variant;
            let r = &m.reply_ty;
            let _ = writeln!(
                out,
                "    {vis} async fn {name}(&self, {args_str}) -> ::core::result::Result<{r}, {tokio_crate}::AskError<{err_ty}>> {{\n        let __reply = self.actors.ask({msg_name} {{ key, action: {action_expr} }}).await?;\n        match __reply {{\n            {reply_name}::{v}(__val) => ::core::result::Result::Ok(__val),\n            _ => ::core::result::Result::Err({tokio_crate}::AskError::NoReply),\n        }}\n    }}",
                name = m.name
            );
        } else {
            let _ = writeln!(
                out,
                "    {vis} fn {name}(&self, {args_str}) -> ::core::result::Result<(), {tokio_crate}::Rejected<{msg_name}>> {{\n        self.actors.try_tell({msg_name} {{ key, action: {action_expr} }})\n    }}",
                name = m.name
            );
        }
    }

    let _ = writeln!(out, "}}");

    let _ = writeln!(
        out,
        "{allow}\nimpl ::core::convert::From<{tokio_crate}::DynActors<{key_ty}, {msg_name}, {err_ty}, {reply_name}>> for {ref_name} {{\n    fn from(actors: {tokio_crate}::DynActors<{key_ty}, {msg_name}, {err_ty}, {reply_name}>) -> Self {{\n        Self::new(actors)\n    }}\n}}"
    );
}

fn split_top_level_commas(tokens: Vec<TokenTree>) -> Vec<Vec<TokenTree>> {
    let mut parts = Vec::new();
    let mut current = Vec::new();
    let mut angle_depth = 0_usize;
    let mut prev_minus = false;

    for tok in tokens {
        let is_minus = matches!(&tok, TokenTree::Punct(p) if p.as_char() == '-');
        match &tok {
            TokenTree::Punct(p) if p.as_char() == '<' => {
                angle_depth += 1;
                current.push(tok);
            }
            TokenTree::Punct(p) if p.as_char() == '>' && !prev_minus => {
                angle_depth = angle_depth.saturating_sub(1);
                current.push(tok);
            }
            TokenTree::Punct(p) if p.as_char() == ',' && angle_depth == 0 => {
                parts.push(mem::take(&mut current));
            }
            _ => current.push(tok),
        }
        prev_minus = is_minus;
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

fn extract_generic_args(ty: &str) -> Option<Vec<String>> {
    let start = ty.find('<')?;
    let end = ty.rfind('>')?;
    if end <= start + 1 {
        return None;
    }
    let inner = &ty[start + 1..end];
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut angle = 0_usize;
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut prev = '\0';

    for ch in inner.chars() {
        match ch {
            '<' => {
                angle += 1;
                cur.push(ch);
            }
            '>' if prev != '-' => {
                angle = angle.saturating_sub(1);
                cur.push(ch);
            }
            '(' => {
                paren += 1;
                cur.push(ch);
            }
            ')' => {
                paren = paren.saturating_sub(1);
                cur.push(ch);
            }
            '[' => {
                bracket += 1;
                cur.push(ch);
            }
            ']' => {
                bracket = bracket.saturating_sub(1);
                cur.push(ch);
            }
            ',' if angle == 0 && paren == 0 && bracket == 0 => {
                args.push(cur.trim().to_owned());
                cur.clear();
            }
            _ => cur.push(ch),
        }
        prev = ch;
    }
    if !cur.trim().is_empty() {
        args.push(cur.trim().to_owned());
    }
    Some(args)
}

fn to_upper_camel(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    for part in snake.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

fn tokens_to_string(tokens: &[TokenTree]) -> String {
    let mut out = String::new();
    for (idx, tok) in tokens.iter().enumerate() {
        if idx > 0 {
            let prev_joint = matches!(
                &tokens[idx - 1],
                TokenTree::Punct(p) if p.spacing() == Spacing::Joint
            );
            let tight_punct = matches!(
                tok,
                TokenTree::Punct(p) if matches!(p.as_char(), ',' | ';' | ':' | '.' | '>' | '<')
            ) || matches!(
                &tokens[idx - 1],
                TokenTree::Punct(p) if matches!(p.as_char(), ':' | '.' | '<' | '&' | '\'')
            );
            if !prev_joint && !tight_punct {
                out.push(' ');
            }
        }
        match tok {
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter() {
                    Delimiter::Parenthesis => ('(', ')'),
                    Delimiter::Brace => ('{', '}'),
                    Delimiter::Bracket => ('[', ']'),
                    Delimiter::None => (' ', ' '),
                };
                out.push(open);
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                out.push_str(&tokens_to_string(&inner));
                out.push(close);
            }
            TokenTree::Ident(id) => out.push_str(&id.to_string()),
            TokenTree::Punct(p) => out.push(p.as_char()),
            TokenTree::Literal(lit) => out.push_str(&lit.to_string()),
        }
    }
    out
}
