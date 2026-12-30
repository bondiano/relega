//! Zero-dependency implementation of the `#[relega_tool(...)]` attribute macro.
//!
//! Turns an annotated `async fn` into a companion struct implementing
//! `relega_agent::AgentTool` with compile-time JSON Schema generation via
//! `schemars::schema_for!`, typed `serde_json::from_value` decoding, optional
//! shared `Arc<State>` injection, and fail-closed HITL `Grant<ToolApproved>`
//! enforcement.

use std::fmt::Write as _;
use std::iter::Peekable;
use std::mem::take;

use proc_macro::{Delimiter, Group, Ident, Literal, Spacing, Span, TokenStream, TokenTree};

use crate::{Error, attributes, is_ident, parse_string_literal};

const DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 300_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApprovalMode {
    Auto,
    SelfUser,
    AnyOperator,
}

#[derive(Default)]
struct ToolOptions {
    name: Option<String>,
    description: Option<String>,
    idempotent: Option<bool>,
    approval: Option<(ApprovalMode, Span)>,
    approval_timeout_ms: Option<u64>,
    allow_edit_args: Option<bool>,
    state_ty: Option<String>,
    struct_name: Option<String>,
    crate_path: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallArg {
    StateRef,
    StateArc,
    CtxRef,
    CtxOwned,
    Args,
    Grant,
}

struct ParsedParams {
    call_args: Vec<CallArg>,
    args_ty: String,
    grant_ty: Option<String>,
    uses_ctx: bool,
}

struct ParsedToolFn {
    vis: String,
    fn_ident: Ident,
    doc_description: Option<String>,
    params: ParsedParams,
}

struct RenderSpec<'a> {
    vis: &'a str,
    fn_ident: &'a str,
    struct_name: &'a str,
    tool_name: &'a str,
    description: &'a str,
    crate_path: &'a str,
    idempotent: bool,
    approval: ApprovalMode,
    timeout_secs: u64,
    allow_edit_args: bool,
    state_ty: Option<&'a str>,
    params: &'a ParsedParams,
}

pub(crate) fn expand_relega_tool(
    attr: TokenStream,
    item: TokenStream,
) -> Result<TokenStream, Error> {
    let options = parse_tool_options(attr)?;
    let parsed = parse_tool_fn(item.clone(), options.state_ty.is_some())?;

    let fn_ident_str = parsed.fn_ident.to_string();
    let clean_fn_name = fn_ident_str.trim_start_matches("r#");
    let fn_span = parsed.fn_ident.span();

    let tool_name = options.name.unwrap_or_else(|| clean_fn_name.to_owned());
    let description = match (options.description, parsed.doc_description) {
        (Some(explicit), _) => explicit,
        (None, Some(from_docs)) => from_docs,
        (None, None) => {
            return Err((
                fn_span,
                "`#[relega_tool]` requires a tool description via `description = \"...\"` or `///` doc comments on the function",
            ));
        }
    };

    let has_grant = parsed.params.grant_ty.is_some();
    let approval = resolve_approval(options.approval, has_grant)?;
    let timeout_ms = options
        .approval_timeout_ms
        .unwrap_or(DEFAULT_APPROVAL_TIMEOUT_MS);
    let timeout_secs = timeout_ms.div_ceil(1_000);
    let allow_edit_args = options.allow_edit_args.unwrap_or(true);
    let idempotent = options.idempotent.unwrap_or(true);
    let crate_path = options
        .crate_path
        .unwrap_or_else(|| String::from("::relega_agent"));
    let struct_name = options
        .struct_name
        .unwrap_or_else(|| format!("{}Tool", to_pascal_case(clean_fn_name)));

    let spec = RenderSpec {
        vis: &parsed.vis,
        fn_ident: &fn_ident_str,
        struct_name: &struct_name,
        tool_name: &tool_name,
        description: &description,
        crate_path: &crate_path,
        idempotent,
        approval,
        timeout_secs,
        allow_edit_args,
        state_ty: options.state_ty.as_deref(),
        params: &parsed.params,
    };

    let generated_src = render_tool_adapter(&spec);
    let generated_tokens: TokenStream = generated_src
        .parse()
        .map_err(|_| (fn_span, "could not generate #[relega_tool] implementation"))?;

    let mut output: TokenStream = "#[allow(clippy::unused_async)]"
        .parse()
        .map_err(|_| (fn_span, "could not emit #[allow(clippy::unused_async)]"))?;
    output.extend(item);
    output.extend(generated_tokens);
    Ok(output)
}

fn resolve_approval(
    explicit: Option<(ApprovalMode, Span)>,
    has_grant: bool,
) -> Result<ApprovalMode, Error> {
    match (explicit, has_grant) {
        (Some((ApprovalMode::Auto, span)), true) => Err((
            span,
            "`#[relega_tool(approval = \"auto\")]` cannot be combined with a `Grant<ToolApproved>` parameter; use `approval = \"self_user\"` or `approval = \"any_operator\"`",
        )),
        (Some((mode, _)), _) => Ok(mode),
        (None, true) => Ok(ApprovalMode::SelfUser),
        (None, false) => Ok(ApprovalMode::Auto),
    }
}

fn parse_tool_options(attr: TokenStream) -> Result<ToolOptions, Error> {
    let tokens: Vec<TokenTree> = attr.into_iter().collect();
    if tokens.is_empty() {
        return Ok(ToolOptions::default());
    }

    let pairs = split_top_level_commas(&tokens, true)?;
    let mut opts = ToolOptions::default();

    for pair in pairs {
        apply_option_pair(&pair, &mut opts)?;
    }

    Ok(opts)
}

fn apply_option_pair(pair: &[TokenTree], opts: &mut ToolOptions) -> Result<(), Error> {
    let Some(TokenTree::Ident(key)) = pair.first() else {
        let span = pair.first().map_or_else(Span::call_site, TokenTree::span);
        return Err((span, "expected option name in #[relega_tool(...)]"));
    };
    let Some(TokenTree::Punct(eq)) = pair.get(1) else {
        return Err((
            key.span(),
            "expected `=` after option name in #[relega_tool(...)]",
        ));
    };
    if eq.as_char() != '=' || eq.spacing() != Spacing::Alone {
        return Err((
            eq.span(),
            "expected `=` after option name in #[relega_tool(...)]",
        ));
    }
    let val = &pair[2..];
    if val.is_empty() {
        return Err((key.span(), "missing value for #[relega_tool(...)] option"));
    }

    match key.to_string().as_str() {
        "name" => parse_opt_name(key.span(), val, opts),
        "description" => parse_opt_description(key.span(), val, opts),
        "idempotent" => parse_opt_bool(key.span(), val, &mut opts.idempotent, "idempotent"),
        "approval" => parse_opt_approval(key.span(), val, opts),
        "approval_timeout_ms" => parse_opt_timeout_ms(key.span(), val, opts),
        "allow_edit_args" => parse_opt_bool(
            key.span(),
            val,
            &mut opts.allow_edit_args,
            "allow_edit_args",
        ),
        "state" => parse_opt_state(key.span(), val, opts),
        "struct_name" => parse_opt_struct_name(key.span(), val, opts),
        "crate" => parse_opt_crate(key.span(), val, opts),
        _ => Err((
            key.span(),
            "unknown #[relega_tool(...)] option (supported: name, description, idempotent, approval, approval_timeout_ms, allow_edit_args, state, struct_name, crate)",
        )),
    }
}

fn parse_opt_name(key_span: Span, val: &[TokenTree], opts: &mut ToolOptions) -> Result<(), Error> {
    let parsed = parse_single_string(val, key_span)?;
    if !is_valid_tool_name(&parsed) {
        return Err((
            val[0].span(),
            "`#[relega_tool(name = \"...\")]` must be non-empty and contain only ASCII letters, digits, `_`, `-`, or `.`",
        ));
    }
    if opts.name.replace(parsed).is_some() {
        return Err((key_span, "duplicate `name` option in #[relega_tool(...)]"));
    }
    Ok(())
}

fn parse_opt_description(
    key_span: Span,
    val: &[TokenTree],
    opts: &mut ToolOptions,
) -> Result<(), Error> {
    let parsed = parse_single_string(val, key_span)?;
    if parsed.trim().is_empty() || parsed.contains('\0') {
        return Err((
            val[0].span(),
            "`#[relega_tool(description = \"...\")]` must be non-empty and contain no NUL bytes",
        ));
    }
    if opts.description.replace(parsed).is_some() {
        return Err((
            key_span,
            "duplicate `description` option in #[relega_tool(...)]",
        ));
    }
    Ok(())
}

fn parse_opt_bool(
    key_span: Span,
    val: &[TokenTree],
    slot: &mut Option<bool>,
    option_name: &str,
) -> Result<(), Error> {
    let parsed = match val {
        [TokenTree::Ident(id)] if id.to_string() == "true" => true,
        [TokenTree::Ident(id)] if id.to_string() == "false" => false,
        _ => {
            let msg = if option_name == "idempotent" {
                "`idempotent` must be `true` or `false`"
            } else {
                "`allow_edit_args` must be `true` or `false`"
            };
            return Err((val[0].span(), msg));
        }
    };
    if slot.replace(parsed).is_some() {
        let msg = if option_name == "idempotent" {
            "duplicate `idempotent` option in #[relega_tool(...)]"
        } else {
            "duplicate `allow_edit_args` option in #[relega_tool(...)]"
        };
        return Err((key_span, msg));
    }
    Ok(())
}

fn parse_opt_approval(
    key_span: Span,
    val: &[TokenTree],
    opts: &mut ToolOptions,
) -> Result<(), Error> {
    let parsed = parse_single_string(val, key_span)?;
    let mode = match parsed.as_str() {
        "auto" => ApprovalMode::Auto,
        "self_user" => ApprovalMode::SelfUser,
        "any_operator" => ApprovalMode::AnyOperator,
        _ => {
            return Err((
                val[0].span(),
                "unsupported `approval` value; expected \"auto\", \"self_user\", or \"any_operator\"",
            ));
        }
    };
    if opts.approval.replace((mode, val[0].span())).is_some() {
        return Err((
            key_span,
            "duplicate `approval` option in #[relega_tool(...)]",
        ));
    }
    Ok(())
}

fn parse_opt_timeout_ms(
    key_span: Span,
    val: &[TokenTree],
    opts: &mut ToolOptions,
) -> Result<(), Error> {
    let [TokenTree::Literal(lit)] = val else {
        return Err((
            val[0].span(),
            "`approval_timeout_ms` must be an unsigned `u64` integer literal",
        ));
    };
    let parsed = parse_u64_str(&lit.to_string()).ok_or((
        lit.span(),
        "`approval_timeout_ms` must be an unsigned `u64` integer literal",
    ))?;
    if opts.approval_timeout_ms.replace(parsed).is_some() {
        return Err((
            key_span,
            "duplicate `approval_timeout_ms` option in #[relega_tool(...)]",
        ));
    }
    Ok(())
}

fn parse_opt_state(key_span: Span, val: &[TokenTree], opts: &mut ToolOptions) -> Result<(), Error> {
    if matches!(val.first(), Some(TokenTree::Punct(p)) if p.as_char() == '&') {
        return Err((
            val[0].span(),
            "`#[relega_tool(state = MyDeps)]` expects the concrete state type `MyDeps`, not a reference `&MyDeps`",
        ));
    }
    if matches!(val, [TokenTree::Literal(_)]) {
        return Err((
            val[0].span(),
            "`#[relega_tool(state = MyDeps)]` expects a Rust type path, not a literal",
        ));
    }
    let state_ty = tokens_to_string(val);
    if opts.state_ty.replace(state_ty).is_some() {
        return Err((key_span, "duplicate `state` option in #[relega_tool(...)]"));
    }
    Ok(())
}

fn parse_opt_struct_name(
    key_span: Span,
    val: &[TokenTree],
    opts: &mut ToolOptions,
) -> Result<(), Error> {
    let [TokenTree::Ident(id)] = val else {
        return Err((
            val[0].span(),
            "`#[relega_tool(struct_name = Ident)]` expects a single Rust identifier",
        ));
    };
    if opts.struct_name.replace(id.to_string()).is_some() {
        return Err((
            key_span,
            "duplicate `struct_name` option in #[relega_tool(...)]",
        ));
    }
    Ok(())
}

fn parse_opt_crate(key_span: Span, val: &[TokenTree], opts: &mut ToolOptions) -> Result<(), Error> {
    if path_last_ident(val).is_none() {
        return Err((
            val[0].span(),
            "`#[relega_tool(crate = path)]` expects a valid Rust module path",
        ));
    }
    let crate_path = tokens_to_string(val);
    if opts.crate_path.replace(crate_path).is_some() {
        return Err((key_span, "duplicate `crate` option in #[relega_tool(...)]"));
    }
    Ok(())
}

fn parse_single_string(val: &[TokenTree], fallback_span: Span) -> Result<String, Error> {
    let [tok] = val else {
        let span = val.first().map_or(fallback_span, TokenTree::span);
        return Err((span, "expected a single string literal"));
    };
    parse_string_literal(tok)
}

fn parse_tool_fn(item: TokenStream, has_state: bool) -> Result<ParsedToolFn, Error> {
    let mut tokens = item.into_iter().peekable();
    let mut doc_lines = Vec::new();
    for attr in attributes(&mut tokens) {
        collect_doc_attr(&attr, &mut doc_lines);
    }

    let mut vis_tokens = Vec::new();
    if let Some(pub_tok) = tokens.next_if(|t| is_ident(Some(t), "pub")) {
        vis_tokens.push(pub_tok);
        if let Some(group) = tokens.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        ) {
            vis_tokens.push(group);
        }
    }
    let vis = tokens_to_string(&vis_tokens);

    let first_kw = tokens.next();
    if !is_ident(first_kw.as_ref(), "async") {
        let span = first_kw
            .as_ref()
            .map_or_else(Span::call_site, TokenTree::span);
        return Err((
            span,
            "`#[relega_tool]` can only be applied to an `async fn`",
        ));
    }

    let fn_kw = tokens.next();
    if !is_ident(fn_kw.as_ref(), "fn") {
        let span = fn_kw.as_ref().map_or_else(Span::call_site, TokenTree::span);
        return Err((span, "`#[relega_tool]` requires a safe `async fn`"));
    }

    let Some(TokenTree::Ident(fn_ident)) = tokens.next() else {
        return Err((Span::call_site(), "expected function name after `async fn`"));
    };

    if matches!(tokens.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '<') {
        skip_lifetime_only_generics(&mut tokens)?;
    }

    let Some(TokenTree::Group(params_group)) = tokens.next() else {
        return Err((
            fn_ident.span(),
            "expected parameter list `(...)` on `async fn`",
        ));
    };
    if params_group.delimiter() != Delimiter::Parenthesis {
        return Err((
            params_group.span(),
            "expected parameter list `(...)` on `async fn`",
        ));
    }

    validate_return_and_body(&mut tokens, fn_ident.span())?;
    let params = parse_params(&params_group, has_state)?;
    let doc_description = join_doc_lines(&doc_lines);

    Ok(ParsedToolFn {
        vis,
        fn_ident,
        doc_description,
        params,
    })
}

fn collect_doc_attr(attr: &Group, doc_lines: &mut Vec<String>) {
    let mut inner = attr.stream().into_iter();
    if !is_ident(inner.next().as_ref(), "doc") {
        return;
    }
    let Some(TokenTree::Punct(eq)) = inner.next() else {
        return;
    };
    if eq.as_char() != '=' {
        return;
    }
    if let Some(val) = inner.next()
        && inner.next().is_none()
        && let Ok(text) = parse_string_literal(&val)
    {
        for line in text.lines() {
            doc_lines.push(line.trim().to_owned());
        }
    }
}

fn skip_lifetime_only_generics<I: Iterator<Item = TokenTree>>(
    tokens: &mut Peekable<I>,
) -> Result<(), Error> {
    let Some(lt) = tokens.next() else {
        return Ok(());
    };
    let lt_span = lt.span();
    let mut depth = 1_usize;
    let mut inner = Vec::new();
    for tok in tokens.by_ref() {
        if let TokenTree::Punct(p) = &tok {
            if p.as_char() == '<' {
                depth += 1;
            } else if p.as_char() == '>' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
        }
        inner.push(tok);
    }
    if depth != 0 {
        return Err((lt_span, "unclosed `<...>` generic parameter list"));
    }
    let generic_params = split_top_level_commas(&inner, true)?;
    for param in generic_params {
        if !matches!(param.first(), Some(TokenTree::Punct(p)) if p.as_char() == '\'') {
            return Err((
                lt_span,
                "`#[relega_tool]` does not support generic type or const parameters on the annotated `async fn`",
            ));
        }
    }
    Ok(())
}

fn validate_return_and_body<I: Iterator<Item = TokenTree>>(
    tokens: &mut Peekable<I>,
    fn_span: Span,
) -> Result<(), Error> {
    let has_arrow = matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == '-' && p.spacing() == Spacing::Joint)
        && matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == '>');
    if !has_arrow {
        return Err((
            fn_span,
            "`#[relega_tool]` async fn must declare a return type (`-> Result<ToolOutput, ToolError>`)",
        ));
    }

    let mut saw_ret_tok = false;
    let mut saw_body = false;
    for tok in tokens.by_ref() {
        if let TokenTree::Group(g) = &tok
            && g.delimiter() == Delimiter::Brace
        {
            saw_body = true;
            break;
        }
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == ';') {
            return Err((
                tok.span(),
                "`#[relega_tool]` requires an `async fn` with a function body `{ ... }`",
            ));
        }
        saw_ret_tok = true;
    }

    if !saw_ret_tok {
        return Err((
            fn_span,
            "`#[relega_tool]` async fn must declare a return type (`-> Result<ToolOutput, ToolError>`)",
        ));
    }
    if !saw_body {
        return Err((
            fn_span,
            "`#[relega_tool]` requires an `async fn` with a function body `{ ... }`",
        ));
    }
    Ok(())
}

fn parse_params(params_group: &Group, has_state: bool) -> Result<ParsedParams, Error> {
    let raw: Vec<TokenTree> = params_group.stream().into_iter().collect();
    if raw.is_empty() {
        let msg = if has_state {
            "when `#[relega_tool(state = T)]` is set, the first parameter must be the state dependency (`&T` or `Arc<T>`)"
        } else {
            "`#[relega_tool]` requires exactly one typed arguments parameter implementing `DeserializeOwned + JsonSchema`"
        };
        return Err((params_group.span(), msg));
    }

    let param_slices = split_top_level_commas(&raw, true)?;
    let mut call_args = Vec::with_capacity(param_slices.len());
    let mut args_ty: Option<String> = None;
    let mut grant_ty: Option<String> = None;
    let mut uses_ctx = false;

    for (idx, slice) in param_slices.iter().enumerate() {
        let ty_tokens = extract_param_type(slice, params_group.span())?;
        let ty_span = ty_tokens[0].span();

        if has_state && idx == 0 {
            let state_arg = classify_state_param(ty_tokens, ty_span)?;
            call_args.push(state_arg);
            continue;
        }

        if let Some(ctx_arg) = classify_ctx_param(ty_tokens, ty_span)? {
            if uses_ctx {
                return Err((
                    ty_span,
                    "duplicate `ToolContext` parameter in #[relega_tool]",
                ));
            }
            uses_ctx = true;
            call_args.push(ctx_arg);
            continue;
        }

        if let Some(grant_type_str) = classify_grant_param(ty_tokens, ty_span)? {
            if grant_ty.replace(grant_type_str).is_some() {
                return Err((
                    ty_span,
                    "duplicate `Grant<ToolApproved>` parameter in #[relega_tool]",
                ));
            }
            call_args.push(CallArg::Grant);
            continue;
        }

        if strip_ref(ty_tokens).is_some() {
            return Err((
                ty_span,
                "tool arguments parameter must be an owned type implementing `DeserializeOwned + JsonSchema`, not a reference",
            ));
        }

        let ty_str = tokens_to_string(ty_tokens);
        if args_ty.replace(ty_str).is_some() {
            return Err((
                ty_span,
                "`#[relega_tool]` accepts at most one typed arguments parameter; combine multiple fields into a single `#[derive(Deserialize, JsonSchema)]` struct",
            ));
        }
        call_args.push(CallArg::Args);
    }

    let args_ty = args_ty.ok_or((
        params_group.span(),
        "`#[relega_tool]` requires exactly one typed arguments parameter implementing `DeserializeOwned + JsonSchema`",
    ))?;

    Ok(ParsedParams {
        call_args,
        args_ty,
        grant_ty,
        uses_ctx,
    })
}

fn extract_param_type(param: &[TokenTree], fallback_span: Span) -> Result<&[TokenTree], Error> {
    let mut start = 0_usize;
    while matches!(param.get(start), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
        start += 1;
        if matches!(param.get(start), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket)
        {
            start += 1;
        } else {
            return Err((fallback_span, "malformed attribute on function parameter"));
        }
    }

    let rest = &param[start..];
    let colon_pos = find_top_level_colon(rest);
    let Some(colon_idx) = colon_pos else {
        if rest.iter().any(|t| is_ident(Some(t), "self")) {
            return Err((
                rest[0].span(),
                "`#[relega_tool]` must be applied to a free `async fn`, not a method taking `self`",
            ));
        }
        let span = rest.first().map_or(fallback_span, TokenTree::span);
        return Err((span, "expected `name: Type` parameter in #[relega_tool]"));
    };

    if rest[..colon_idx].iter().any(|t| is_ident(Some(t), "self")) {
        return Err((
            rest[0].span(),
            "`#[relega_tool]` must be applied to a free `async fn`, not a method taking `self`",
        ));
    }

    let ty_tokens = &rest[colon_idx + 1..];
    if ty_tokens.is_empty() {
        return Err((
            rest[colon_idx].span(),
            "expected parameter type after `:` in #[relega_tool]",
        ));
    }
    Ok(ty_tokens)
}

fn find_top_level_colon(tokens: &[TokenTree]) -> Option<usize> {
    let mut angle_depth = 0_usize;
    let mut prev_joint_colon = false;
    let mut prev_joint_dash = false;

    for (idx, tok) in tokens.iter().enumerate() {
        if let TokenTree::Punct(p) = tok {
            let ch = p.as_char();
            if ch == '<' {
                angle_depth += 1;
            } else if ch == '>' && !prev_joint_dash && angle_depth > 0 {
                angle_depth -= 1;
            } else if ch == ':'
                && angle_depth == 0
                && !prev_joint_colon
                && p.spacing() == Spacing::Alone
            {
                return Some(idx);
            }
            prev_joint_colon = ch == ':' && p.spacing() == Spacing::Joint;
            prev_joint_dash = ch == '-' && p.spacing() == Spacing::Joint;
        } else {
            prev_joint_colon = false;
            prev_joint_dash = false;
        }
    }
    None
}

fn classify_state_param(ty_tokens: &[TokenTree], span: Span) -> Result<CallArg, Error> {
    if is_tool_context_type(ty_tokens) || is_any_grant_tool_approved(ty_tokens) {
        return Err((
            span,
            "when `#[relega_tool(state = T)]` is set, the first parameter must be the state dependency (`&T` or `Arc<T>`)",
        ));
    }
    if let Some((is_mut, _)) = strip_ref(ty_tokens) {
        if is_mut {
            return Err((
                span,
                "state parameter cannot be mutable (`&mut`); use `&T` or `Arc<T>`",
            ));
        }
        return Ok(CallArg::StateRef);
    }
    if let Some((outer, _)) = split_generic_path(ty_tokens)
        && outer == "Arc"
    {
        return Ok(CallArg::StateArc);
    }
    Err((
        span,
        "when `#[relega_tool(state = T)]` is set, the first parameter must be `&T` or `Arc<T>`",
    ))
}

fn classify_ctx_param(ty_tokens: &[TokenTree], span: Span) -> Result<Option<CallArg>, Error> {
    if let Some((is_mut, inner)) = strip_ref(ty_tokens) {
        if path_last_ident(inner).as_deref() == Some("ToolContext") {
            if is_mut {
                return Err((
                    span,
                    "`ToolContext` parameter must be an immutable reference `&ToolContext`, not `&mut ToolContext`",
                ));
            }
            return Ok(Some(CallArg::CtxRef));
        }
        return Ok(None);
    }
    if path_last_ident(ty_tokens).as_deref() == Some("ToolContext") {
        return Ok(Some(CallArg::CtxOwned));
    }
    Ok(None)
}

fn classify_grant_param(ty_tokens: &[TokenTree], span: Span) -> Result<Option<String>, Error> {
    if let Some((_, inner_ref)) = strip_ref(ty_tokens) {
        if is_grant_tool_approved_value(inner_ref) {
            return Err((
                span,
                "`Grant<ToolApproved>` must be taken by value, not by reference (`Grant` is `!Sync`, so `&Grant<ToolApproved>` is not `Send`)",
            ));
        }
        return Ok(None);
    }
    if is_grant_tool_approved_value(ty_tokens) {
        return Ok(Some(tokens_to_string(ty_tokens)));
    }
    Ok(None)
}

fn is_tool_context_type(ty_tokens: &[TokenTree]) -> bool {
    if let Some((_, inner)) = strip_ref(ty_tokens) {
        path_last_ident(inner).as_deref() == Some("ToolContext")
    } else {
        path_last_ident(ty_tokens).as_deref() == Some("ToolContext")
    }
}

fn is_any_grant_tool_approved(ty_tokens: &[TokenTree]) -> bool {
    if let Some((_, inner)) = strip_ref(ty_tokens) {
        is_grant_tool_approved_value(inner)
    } else {
        is_grant_tool_approved_value(ty_tokens)
    }
}

fn is_grant_tool_approved_value(ty_tokens: &[TokenTree]) -> bool {
    let Some((outer, inner)) = split_generic_path(ty_tokens) else {
        return false;
    };
    outer == "Grant" && path_last_ident(inner).as_deref() == Some("ToolApproved")
}

fn strip_ref(ty: &[TokenTree]) -> Option<(bool, &[TokenTree])> {
    if !matches!(ty.first(), Some(TokenTree::Punct(p)) if p.as_char() == '&') {
        return None;
    }
    let mut idx = 1_usize;
    if matches!(ty.get(idx), Some(TokenTree::Punct(p)) if p.as_char() == '\'' && p.spacing() == Spacing::Joint)
        && matches!(ty.get(idx + 1), Some(TokenTree::Ident(_)))
    {
        idx += 2;
    }
    let mut is_mut = false;
    if is_ident(ty.get(idx), "mut") {
        is_mut = true;
        idx += 1;
    }
    Some((is_mut, &ty[idx..]))
}

fn path_last_ident(tokens: &[TokenTree]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let mut idx = 0_usize;
    if is_double_colon(tokens, 0) {
        idx = 2;
    }
    let mut last: Option<String> = None;
    while idx < tokens.len() {
        let Some(TokenTree::Ident(id)) = tokens.get(idx) else {
            return None;
        };
        last = Some(id.to_string());
        idx += 1;
        if idx == tokens.len() {
            break;
        }
        if !is_double_colon(tokens, idx) {
            return None;
        }
        idx += 2;
        if idx == tokens.len() {
            return None;
        }
    }
    last
}

fn is_double_colon(tokens: &[TokenTree], idx: usize) -> bool {
    matches!(
        (tokens.get(idx), tokens.get(idx + 1)),
        (Some(TokenTree::Punct(first)), Some(TokenTree::Punct(second)))
            if first.as_char() == ':'
                && first.spacing() == Spacing::Joint
                && second.as_char() == ':'
    )
}

fn split_generic_path(tokens: &[TokenTree]) -> Option<(String, &[TokenTree])> {
    let lt_idx = tokens
        .iter()
        .position(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '<'))?;
    let outer = path_last_ident(&tokens[..lt_idx])?;
    if !matches!(tokens.last(), Some(TokenTree::Punct(p)) if p.as_char() == '>') {
        return None;
    }
    let mut depth = 0_usize;
    let mut prev_joint_dash = false;
    for (idx, tok) in tokens.iter().enumerate().skip(lt_idx) {
        if let TokenTree::Punct(p) = tok {
            if p.as_char() == '<' {
                depth += 1;
            } else if p.as_char() == '>' && !prev_joint_dash {
                depth = depth.checked_sub(1)?;
                if depth == 0 && idx + 1 != tokens.len() {
                    return None;
                }
            }
            prev_joint_dash = p.as_char() == '-' && p.spacing() == Spacing::Joint;
        } else {
            prev_joint_dash = false;
        }
    }
    if depth != 0 {
        return None;
    }
    Some((outer, &tokens[lt_idx + 1..tokens.len() - 1]))
}

fn split_top_level_commas(
    tokens: &[TokenTree],
    allow_trailing_comma: bool,
) -> Result<Vec<Vec<TokenTree>>, Error> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    let mut angle_depth = 0_usize;
    let mut prev_joint_dash = false;

    for tok in tokens {
        if let TokenTree::Punct(p) = tok {
            let ch = p.as_char();
            if ch == '<' {
                angle_depth += 1;
                cur.push(tok.clone());
            } else if ch == '>' && !prev_joint_dash && angle_depth > 0 {
                angle_depth -= 1;
                cur.push(tok.clone());
            } else if ch == ',' && angle_depth == 0 {
                if cur.is_empty() {
                    return Err((p.span(), "unexpected empty item before `,`"));
                }
                out.push(take(&mut cur));
            } else {
                cur.push(tok.clone());
            }
            prev_joint_dash = ch == '-' && p.spacing() == Spacing::Joint;
        } else {
            prev_joint_dash = false;
            cur.push(tok.clone());
        }
    }

    if !cur.is_empty() {
        out.push(cur);
    } else if !allow_trailing_comma && !out.is_empty() {
        return Err((Span::call_site(), "unexpected trailing `,`"));
    }

    Ok(out)
}

fn render_tool_adapter(spec: &RenderSpec<'_>) -> String {
    let mut out = String::new();
    emit_struct_and_ctor(&mut out, spec);
    emit_agent_tool_impl(&mut out, spec);
    out
}

fn emit_struct_and_ctor(out: &mut String, spec: &RenderSpec<'_>) {
    let vis = spec.vis;
    let struct_name = spec.struct_name;
    let struct_name_lit = Literal::string(struct_name);
    let struct_doc = Literal::string(&format!(
        "Generated `AgentTool` adapter for `{}`.",
        spec.fn_ident
    ));

    if let Some(state_ty) = spec.state_ty {
        let new_doc = Literal::string(&format!(
            "Construct a new `{struct_name}` with shared `state`."
        ));
        let _ = writeln!(
            out,
            "#[doc = {struct_doc}]
             #[allow(clippy::all, clippy::pedantic, clippy::absolute_paths)]
             {vis} struct {struct_name} {{
                 state: ::std::sync::Arc<{state_ty}>,
             }}
             #[allow(clippy::all, clippy::pedantic, clippy::absolute_paths)]
             impl ::core::fmt::Debug for {struct_name} {{
                 fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {{
                     f.debug_struct({struct_name_lit}).finish_non_exhaustive()
                 }}
             }}
             #[allow(clippy::all, clippy::pedantic, clippy::absolute_paths)]
             impl ::core::clone::Clone for {struct_name} {{
                 fn clone(&self) -> Self {{
                     Self {{
                         state: ::std::sync::Arc::clone(&self.state),
                     }}
                 }}
             }}
             #[allow(unreachable_pub, clippy::all, clippy::pedantic, clippy::absolute_paths)]
             impl {struct_name} {{
                 #[doc = {new_doc}]
                 #[must_use]
                 pub fn new(state: ::std::sync::Arc<{state_ty}>) -> Self {{
                     Self {{ state }}
                 }}
             }}"
        );
    } else {
        let new_doc = Literal::string(&format!("Construct a new `{struct_name}` adapter."));
        let _ = writeln!(
            out,
            "#[doc = {struct_doc}]
             #[derive(::core::fmt::Debug, ::core::clone::Clone, ::core::marker::Copy, ::core::default::Default)]
             #[allow(clippy::all, clippy::pedantic, clippy::absolute_paths)]
             {vis} struct {struct_name};
             #[allow(unreachable_pub, clippy::all, clippy::pedantic, clippy::absolute_paths)]
             impl {struct_name} {{
                 #[doc = {new_doc}]
                 #[must_use]
                 pub const fn new() -> Self {{
                     Self
                 }}
             }}"
        );
    }
}

fn emit_agent_tool_impl(out: &mut String, spec: &RenderSpec<'_>) {
    let crate_path = spec.crate_path;
    let struct_name = spec.struct_name;
    let args_ty = &spec.params.args_ty;
    let tool_name_lit = Literal::string(spec.tool_name);
    let desc_lit = Literal::string(spec.description);
    let approval_expr = render_approval_expr(spec);
    let call_expr = render_call_expr(spec.fn_ident, &spec.params.call_args);
    let ctx_binding = if spec.params.uses_ctx {
        "__relega_ctx"
    } else {
        "_ctx"
    };

    let _ = writeln!(
        out,
        "#[allow(clippy::all, clippy::pedantic, clippy::absolute_paths)]
         impl {crate_path}::AgentTool for {struct_name} {{
             fn schema(&self) -> {crate_path}::ToolSchema {{
                 let __relega_parameters = ::serde_json::to_value(::schemars::schema_for!({args_ty}))
                     .unwrap_or_else(|_| ::serde_json::json!({{\"type\": \"object\"}}));
                 {crate_path}::ToolSchema {{
                     name: ::std::string::String::from({tool_name_lit}),
                     description: ::std::string::String::from({desc_lit}),
                     parameters: __relega_parameters,
                     approval: {approval_expr},
                     idempotent: {idempotent},
                 }}
             }}",
        idempotent = spec.idempotent,
    );

    if let Some(grant_ty) = &spec.params.grant_ty {
        let _ = writeln!(
            out,
            "    fn execute<'a>(
                     &'a self,
                     _ctx: &'a {crate_path}::ToolContext,
                     _args: ::serde_json::Value,
                 ) -> {crate_path}::ToolFuture<'a, ::core::result::Result<{crate_path}::ToolOutput, {crate_path}::ToolError>> {{
                     ::std::boxed::Box::pin(async {{
                         ::core::result::Result::Err({crate_path}::ToolError::definite(
                             \"tool requires verified HITL Grant<ToolApproved>\",
                         ))
                     }})
                 }}

                 fn execute_approved<'a>(
                     &'a self,
                     {ctx_binding}: &'a {crate_path}::ToolContext,
                     __relega_args: ::serde_json::Value,
                     __relega_grant: {grant_ty},
                 ) -> {crate_path}::ToolFuture<'a, ::core::result::Result<{crate_path}::ToolOutput, {crate_path}::ToolError>> {{
                     ::std::boxed::Box::pin(async move {{
                         let __relega_parsed_args: {args_ty} =
                             match ::serde_json::from_value::<{args_ty}>(__relega_args) {{
                                 ::core::result::Result::Ok(parsed) => parsed,
                                 ::core::result::Result::Err(__relega_err) => {{
                                     return ::core::result::Result::Err({crate_path}::ToolError::definite(
                                         ::std::format!(
                                             \"invalid arguments for tool `{{}}`: {{}}\",
                                             {tool_name_lit},
                                             __relega_err,
                                         ),
                                     ));
                                 }}
                             }};
                         {call_expr}.await
                     }})
                 }}
             }}"
        );
    } else {
        let _ = writeln!(
            out,
            "    fn execute<'a>(
                     &'a self,
                     {ctx_binding}: &'a {crate_path}::ToolContext,
                     __relega_args: ::serde_json::Value,
                 ) -> {crate_path}::ToolFuture<'a, ::core::result::Result<{crate_path}::ToolOutput, {crate_path}::ToolError>> {{
                     ::std::boxed::Box::pin(async move {{
                         let __relega_parsed_args: {args_ty} =
                             match ::serde_json::from_value::<{args_ty}>(__relega_args) {{
                                 ::core::result::Result::Ok(parsed) => parsed,
                                 ::core::result::Result::Err(__relega_err) => {{
                                     return ::core::result::Result::Err({crate_path}::ToolError::definite(
                                         ::std::format!(
                                             \"invalid arguments for tool `{{}}`: {{}}\",
                                             {tool_name_lit},
                                             __relega_err,
                                         ),
                                     ));
                                 }}
                             }};
                         {call_expr}.await
                     }})
                 }}
             }}"
        );
    }
}

fn render_approval_expr(spec: &RenderSpec<'_>) -> String {
    let crate_path = spec.crate_path;
    let timeout_secs = spec.timeout_secs;
    let allow_arg_edit = spec.allow_edit_args;
    match spec.approval {
        ApprovalMode::Auto => format!("{crate_path}::ToolApprovalPolicy::AutoApprove"),
        ApprovalMode::SelfUser => format!(
            "{crate_path}::ToolApprovalPolicy::RequireApproval {{
                 target: {crate_path}::ApprovalTarget::SelfUser,
                 timeout_secs: {timeout_secs}u64,
                 allow_arg_edit: {allow_arg_edit},
             }}"
        ),
        ApprovalMode::AnyOperator => format!(
            "{crate_path}::ToolApprovalPolicy::RequireApproval {{
                 target: {crate_path}::ApprovalTarget::RoleGroup {{
                     role_id: ::std::string::String::from(\"operator\"),
                     allowed_users: ::std::vec::Vec::new(),
                 }},
                 timeout_secs: {timeout_secs}u64,
                 allow_arg_edit: {allow_arg_edit},
             }}"
        ),
    }
}

fn render_call_expr(fn_ident: &str, call_args: &[CallArg]) -> String {
    let mut expr = format!("{fn_ident}(");
    for (idx, arg) in call_args.iter().enumerate() {
        if idx > 0 {
            expr.push_str(", ");
        }
        let part = match arg {
            CallArg::StateRef => "&*self.state",
            CallArg::StateArc => "::std::sync::Arc::clone(&self.state)",
            CallArg::CtxRef => "__relega_ctx",
            CallArg::CtxOwned => "::core::clone::Clone::clone(__relega_ctx)",
            CallArg::Args => "__relega_parsed_args",
            CallArg::Grant => "__relega_grant",
        };
        expr.push_str(part);
    }
    expr.push(')');
    expr
}

fn tokens_to_string(tokens: &[TokenTree]) -> String {
    let mut out = String::new();
    let mut prev_joint = false;
    for (idx, tok) in tokens.iter().enumerate() {
        if idx > 0 && !prev_joint {
            out.push(' ');
        }
        match tok {
            TokenTree::Punct(p) => {
                out.push(p.as_char());
                prev_joint = p.spacing() == Spacing::Joint;
            }
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter() {
                    Delimiter::Parenthesis => ('(', ')'),
                    Delimiter::Bracket => ('[', ']'),
                    Delimiter::Brace => ('{', '}'),
                    Delimiter::None => (' ', ' '),
                };
                out.push(open);
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                out.push_str(&tokens_to_string(&inner));
                out.push(close);
                prev_joint = false;
            }
            TokenTree::Ident(id) => {
                out.push_str(&id.to_string());
                prev_joint = false;
            }
            TokenTree::Literal(lit) => {
                out.push_str(&lit.to_string());
                prev_joint = false;
            }
        }
    }
    out
}

fn to_pascal_case(snake: &str) -> String {
    let mut out = String::new();
    for part in snake.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            for up in first.to_uppercase() {
                out.push(up);
            }
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        String::from("Agent")
    } else {
        out
    }
}

fn is_valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn parse_u64_str(raw: &str) -> Option<u64> {
    let without_suffix = raw.strip_suffix("u64").unwrap_or(raw);
    let compact: String = without_suffix.chars().filter(|&c| c != '_').collect();
    if compact.is_empty() {
        return None;
    }
    if let Some(hex) = compact
        .strip_prefix("0x")
        .or_else(|| compact.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else if let Some(oct) = compact
        .strip_prefix("0o")
        .or_else(|| compact.strip_prefix("0O"))
    {
        u64::from_str_radix(oct, 8).ok()
    } else if let Some(bin) = compact
        .strip_prefix("0b")
        .or_else(|| compact.strip_prefix("0B"))
    {
        u64::from_str_radix(bin, 2).ok()
    } else {
        compact.parse::<u64>().ok()
    }
}

fn join_doc_lines(lines: &[String]) -> Option<String> {
    let first = lines.iter().position(|l| !l.is_empty())?;
    let last = lines.iter().rposition(|l| !l.is_empty())?;
    let joined = lines[first..=last].join("\n");
    if joined.is_empty() || joined.contains('\0') {
        None
    } else {
        Some(joined)
    }
}

#[cfg(test)]
mod tests {
    use super::{is_valid_tool_name, join_doc_lines, parse_u64_str, to_pascal_case};

    #[test]
    fn pascal_case_converts_snake_names() {
        assert_eq!(to_pascal_case("lookup_order"), "LookupOrder");
        assert_eq!(to_pascal_case("refund"), "Refund");
        assert_eq!(to_pascal_case("get_user_by_id"), "GetUserById");
        assert_eq!(to_pascal_case("_leading_under"), "LeadingUnder");
        assert_eq!(to_pascal_case("___"), "Agent");
    }

    #[test]
    fn tool_name_validation_accepts_safe_ascii_and_rejects_bad_chars() {
        assert!(is_valid_tool_name("lookup_order"));
        assert!(is_valid_tool_name("ops-refund.v2"));
        assert!(!is_valid_tool_name(""));
        assert!(!is_valid_tool_name("bad name"));
        assert!(!is_valid_tool_name("bad/name"));
        assert!(!is_valid_tool_name("bad\0name"));
    }

    #[test]
    fn parse_u64_handles_underscores_suffix_and_radices() {
        assert_eq!(parse_u64_str("300000"), Some(300_000));
        assert_eq!(parse_u64_str("300_000"), Some(300_000));
        assert_eq!(parse_u64_str("60_000u64"), Some(60_000));
        assert_eq!(parse_u64_str("60_000_u64"), Some(60_000));
        assert_eq!(parse_u64_str("0x10"), Some(16));
        assert_eq!(parse_u64_str("0o10"), Some(8));
        assert_eq!(parse_u64_str("0b1010"), Some(10));
        assert_eq!(parse_u64_str("0"), Some(0));
        assert_eq!(parse_u64_str("-1"), None);
        assert_eq!(parse_u64_str("300.5"), None);
        assert_eq!(parse_u64_str("\"300\""), None);
        assert_eq!(parse_u64_str("1u32"), None);
    }

    #[test]
    fn join_doc_lines_trims_outer_blank_lines_and_preserves_inner() {
        assert_eq!(join_doc_lines(&[]), None);
        assert_eq!(join_doc_lines(&[String::new(), String::new()]), None);
        assert_eq!(
            join_doc_lines(&[String::from("Look up an order.")]),
            Some(String::from("Look up an order."))
        );
        assert_eq!(
            join_doc_lines(&[
                String::new(),
                String::from("Line one."),
                String::from("Line two."),
                String::new(),
            ]),
            Some(String::from("Line one.\nLine two."))
        );
    }
}
