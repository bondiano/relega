//! Implementation of the typed `dialog!` procedural macro (v2).
//!
//! Enforces compile-time guarantees across non-linear graph dialogs:
//! 1. Scoped navigation `Nav<Step, Sub>` (cannot jump to foreign steps or unattached subdialogs).
//! 2. Per-window typed action enums `Act` (and `Infallible` on windows with no `on` handlers,
//!    plus typed `ActionArg` decoding and `dead_code` detection for unrendered actions).
//! 3. 100% compile-time exhaustiveness (inline `FlowStep` generation or exhaustive `match`
//!    with `#[deny(unreachable_patterns)]` against an existing `FlowStep` enum).
//! 4. Compile-time `const` validation of all IDs, widget uniqueness, 64-byte static callback
//!    budgets, and cross-module `assert_sub_fits::<Sub>(ID)` -> infallible `Dialog` return.
//! 5. Declarative `bind = state.<field>` via `FieldSlot`, `CounterField`, `RadioField`/`RadioChoice`,
//!    and `MultiSelectField`.

use std::collections::BTreeSet;
use std::fmt::Write;

use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

enum StepDecl {
    Generate { vis: String, ident: String },
    Existing(String),
}

struct SubDecl {
    variant: String,
    variant_span: Span,
    spec_path: String,
    dialog_expr: String,
    init_expr: Option<String>,
}

struct DialogHeader {
    attrs: Vec<Group>,
    fn_vis: String,
    fn_name: String,
    fn_span: Span,
    env_ty: String,
    api_ty: String,
    err_ty: String,
    state_ty: String,
    id: String,
    id_span: Span,
    spec_ident: String,
    mod_ident: String,
    step_decl: StepDecl,
    initial_variant: String,
    initial_span: Span,
    init_expr: Option<String>,
    i18n_expr: Option<String>,
    back_key: Option<String>,
    ttl_ms: Option<String>,
    ttl_duration: Option<String>,
    show_mode: Option<String>,
    labels: Option<String>,
    subs: Vec<SubDecl>,
    on_done: Option<String>,
    crate_path: String,
}

enum PromptAsk {
    Key { key: String, args: Vec<String> },
    With(String),
}

enum PromptTarget {
    Bind(String),
    Apply(String),
}

enum PromptNext {
    Step(String),
    Finish,
}

enum BackSpec {
    None,
    Default,
    Custom(String),
}

struct PromptItem {
    variant: String,
    variant_span: Span,
    wire: Option<(String, Span)>,
    ask: PromptAsk,
    err_key: String,
    parse_expr: Option<String>,
    target: PromptTarget,
    next: PromptNext,
    back: BackSpec,
    show_mode: Option<String>,
}

enum WindowLoader {
    None,
    Sync(String),
    Async(String),
}

enum WindowBody {
    View(String),
    Text { key: String, args: Vec<String> },
    TextFn(String),
}

enum WindowMedia {
    None,
    Static(String),
    Dynamic(String),
}

enum ButtonSpec {
    Goto {
        label_key: String,
        graph_label: Option<String>,
        target: String,
    },
    Sub {
        label_key: String,
        graph_label: Option<String>,
        sub_variant: String,
        span: Span,
    },
    Action {
        label_key: String,
        act_expr: String,
    },
    Done {
        label_key: String,
        graph_label: Option<String>,
    },
    Back(Option<String>),
    Noop(String),
}

enum PickOutcome {
    BindNext { field: String, next: String },
    OnPick(String),
}

enum WidgetDecl {
    Counter {
        id: String,
        id_span: Span,
        min: String,
        max: String,
        step: String,
        field: String,
    },
    Radio {
        id: String,
        id_span: Span,
        items: Option<String>,
        field: String,
    },
    MultiSelect {
        id: String,
        id_span: Span,
        min: String,
        max: String,
        items: String,
        field: String,
        next: String,
    },
    PagedSelect {
        id: String,
        id_span: Span,
        page: String,
        cols: String,
        items: String,
        items_is_ctx: bool,
        outcome: PickOutcome,
    },
    Select {
        id: String,
        id_span: Span,
        cols: String,
        items: String,
        outcome: PickOutcome,
    },
}

struct ActionDecl {
    is_sync: bool,
    wire_id: String,
    variant: String,
    span: Span,
    arg: Option<(String, String)>,
    handler: String,
}

struct SubResultDecl {
    is_sync: bool,
    sub_variant: String,
    span: Span,
    handler: String,
}

enum TextHandlerDecl {
    Sync(String),
    Async(String),
}

struct WindowItem {
    variant: String,
    variant_span: Span,
    wire: Option<(String, Span)>,
    loader: WindowLoader,
    body: WindowBody,
    media: WindowMedia,
    back: BackSpec,
    button_rows: Vec<Vec<ButtonSpec>>,
    show_mode: Option<String>,
    widgets: Vec<WidgetDecl>,
    actions: Vec<ActionDecl>,
    sub_results: Vec<SubResultDecl>,
    on_text: Option<TextHandlerDecl>,
    on_message: Option<String>,
}

enum StepItem {
    Prompt(PromptItem),
    Window(WindowItem),
}

impl StepItem {
    fn variant(&self) -> &str {
        match self {
            Self::Prompt(p) => &p.variant,
            Self::Window(w) => &w.variant,
        }
    }

    fn variant_span(&self) -> Span {
        match self {
            Self::Prompt(p) => p.variant_span,
            Self::Window(w) => w.variant_span,
        }
    }

    fn wire(&self) -> Option<(&str, Span)> {
        match self {
            Self::Prompt(p) => p.wire.as_ref().map(|(s, sp)| (s.as_str(), *sp)),
            Self::Window(w) => w.wire.as_ref().map(|(s, sp)| (s.as_str(), *sp)),
        }
    }
}

pub(crate) fn expand_dialog_dsl(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let header = parse_header(&mut tokens)?;

    let body = match tokens.next() {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => g,
        other => {
            return Err((
                other.as_ref().map_or(header.fn_span, TokenTree::span),
                "expected `{ ... }` body containing `prompt` and `window` definitions",
            ));
        }
    };
    if let Some(extra) = tokens.next() {
        return Err((extra.span(), "unexpected tokens after dialog! body"));
    }

    let items = parse_step_items(&body)?;
    validate_dialog(&header, &items)?;
    render_dialog(&header, &items)
}

fn parse_visibility(tokens: &mut Tokens) -> String {
    let mut vis = TokenStream::new();
    if let Some(public) = tokens.next_if(|t| is_ident(Some(t), "pub")) {
        vis.extend([public]);
        vis.extend(tokens.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        ));
    }
    vis.to_string()
}

fn expect_punct(tokens: &mut Tokens, ch: char, err: Error) -> Result<(), Error> {
    if matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == ch) {
        Ok(())
    } else {
        Err(err)
    }
}

fn expect_arrow(tokens: &mut Tokens, err: Error) -> Result<(), Error> {
    expect_punct(tokens, '-', err)?;
    expect_punct(tokens, '>', err)
}

fn expect_fat_arrow(tokens: &mut Tokens, err: Error) -> Result<(), Error> {
    expect_punct(tokens, '=', err)?;
    expect_punct(tokens, '>', err)
}

fn collect_until_delim(tokens: &mut Tokens, stops: &[char]) -> String {
    let mut out = TokenStream::new();
    let mut angle_depth = 0_usize;
    let mut prev_minus = false;
    while let Some(tok) = tokens.peek() {
        if angle_depth == 0
            && let TokenTree::Punct(p) = tok
            && stops.contains(&p.as_char())
        {
            break;
        }
        let Some(tok) = tokens.next() else {
            break;
        };
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == '<') {
            angle_depth += 1;
        } else if matches!(&tok, TokenTree::Punct(p) if p.as_char() == '>') && !prev_minus {
            angle_depth = angle_depth.saturating_sub(1);
        }
        prev_minus = matches!(&tok, TokenTree::Punct(p) if p.as_char() == '-');
        out.extend([tok]);
    }
    out.to_string()
}

/// Collect a single expression until `,` or `;` at top level, OR stop right after a `{ ... }`
/// block if followed by another clause keyword (so `|st, x| { ... }` does not require `;`).
fn collect_expr_clause(tokens: &mut Tokens) -> String {
    let mut out = TokenStream::new();
    let mut angle_depth = 0_usize;
    let mut prev_minus = false;
    let mut saw_pipe_closure = false;
    let mut open_pipes = false;
    while let Some(tok) = tokens.peek() {
        if angle_depth == 0
            && !open_pipes
            && let TokenTree::Punct(p) = tok
            && matches!(p.as_char(), ',' | ';')
        {
            break;
        }
        let Some(tok) = tokens.next() else {
            break;
        };
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == '|') {
            saw_pipe_closure = true;
            open_pipes = !open_pipes;
        }
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == '<') {
            angle_depth += 1;
        } else if matches!(&tok, TokenTree::Punct(p) if p.as_char() == '>') && !prev_minus {
            angle_depth = angle_depth.saturating_sub(1);
        }
        let ended_with_brace =
            matches!(&tok, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace);
        prev_minus = matches!(&tok, TokenTree::Punct(p) if p.as_char() == '-');
        out.extend([tok]);
        if ended_with_brace && saw_pipe_closure && !open_pipes && angle_depth == 0 {
            // If next token is `;` or `,` the caller consumes it; if not, stop here.
            if !matches!(tokens.peek(), Some(TokenTree::Punct(p)) if matches!(p.as_char(), '.' | '?'))
            {
                break;
            }
        }
    }
    out.to_string()
}

fn collect_type_before_group(tokens: &mut Tokens) -> String {
    let mut out = TokenStream::new();
    while let Some(tok) = tokens.peek() {
        if matches!(tok, TokenTree::Group(g) if matches!(g.delimiter(), Delimiter::Parenthesis | Delimiter::Brace))
        {
            break;
        }
        if let Some(tok) = tokens.next() {
            out.extend([tok]);
        }
    }
    out.to_string()
}

#[expect(
    clippy::too_many_lines,
    reason = "flat header option keyword dispatch table"
)]
fn parse_header(tokens: &mut Tokens) -> Result<DialogHeader, Error> {
    let attrs: Vec<Group> = attributes(tokens).collect();
    let fn_vis = parse_visibility(tokens);

    let fn_kw = tokens.next();
    if !is_ident(fn_kw.as_ref(), "fn") {
        return Err((
            fn_kw.as_ref().map_or_else(Span::call_site, TokenTree::span),
            "dialog! expects `[pub] fn <name>(env: Env, api: Api, err: Err) -> State (...) { ... }`",
        ));
    }
    let Some(TokenTree::Ident(fn_ident)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "expected dialog function name after `fn`",
        ));
    };
    let fn_name = fn_ident.to_string();
    let fn_span = fn_ident.span();

    let params_group = match tokens.next() {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => g,
        other => {
            return Err((
                other.as_ref().map_or(fn_span, TokenTree::span),
                "expected `(env: Env, api: Api, err: Err)` parameters after function name",
            ));
        }
    };
    let (env_ty, api_ty, err_ty) = parse_fn_params(&params_group)?;

    expect_arrow(
        tokens,
        (fn_span, "expected `-> <StateType>` after dialog parameters"),
    )?;
    let state_ty = collect_type_before_group(tokens);
    if state_ty.is_empty() {
        return Err((fn_span, "expected `<StateType>` after `->`"));
    }

    let opts_group = match tokens.next() {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => g,
        other => {
            return Err((
                other.as_ref().map_or(fn_span, TokenTree::span),
                "expected `(id = \"...\", step = ..., initial = ..., ...)` options after state type",
            ));
        }
    };

    let mut id: Option<(String, Span)> = None;
    let mut spec_ident: Option<String> = None;
    let mut mod_ident: Option<String> = None;
    let mut step_decl: Option<StepDecl> = None;
    let mut initial: Option<(String, Span)> = None;
    let mut init_expr: Option<String> = None;
    let mut i18n_expr: Option<String> = None;
    let mut back_key: Option<String> = None;
    let mut ttl_ms: Option<String> = None;
    let mut ttl_duration: Option<String> = None;
    let mut show_mode: Option<String> = None;
    let mut labels: Option<String> = None;
    let mut subs: Vec<SubDecl> = Vec::new();
    let mut on_done: Option<String> = None;
    let mut crate_path: Option<String> = None;

    let mut opts = opts_group.stream().into_iter().peekable();
    let invalid = (
        opts_group.span(),
        "invalid option in dialog! header `(id = \"...\", step = ..., initial = ..., ...)`",
    );

    while let Some(key) = opts.next() {
        expect_punct(&mut opts, '=', invalid)?;
        if is_ident(Some(&key), "id") {
            let Some(val) = opts.next() else {
                return Err(invalid);
            };
            let parsed = parse_string_literal(&val)?;
            if id.replace((parsed, val.span())).is_some() {
                return Err((key.span(), "duplicate `id` in dialog! header"));
            }
        } else if is_ident(Some(&key), "spec") {
            let Some(TokenTree::Ident(ident)) = opts.next() else {
                return Err((key.span(), "expected identifier after `spec =`"));
            };
            if spec_ident.replace(ident.to_string()).is_some() {
                return Err((key.span(), "duplicate `spec` in dialog! header"));
            }
        } else if is_ident(Some(&key), "mod_name") {
            let Some(TokenTree::Ident(ident)) = opts.next() else {
                return Err((key.span(), "expected identifier after `mod_name =`"));
            };
            if mod_ident.replace(ident.to_string()).is_some() {
                return Err((key.span(), "duplicate `mod_name` in dialog! header"));
            }
        } else if is_ident(Some(&key), "step") {
            let parsed = parse_step_decl(&mut opts, key.span())?;
            if step_decl.replace(parsed).is_some() {
                return Err((key.span(), "duplicate `step` in dialog! header"));
            }
        } else if is_ident(Some(&key), "initial") {
            let Some(TokenTree::Ident(ident)) = opts.next() else {
                return Err((
                    key.span(),
                    "expected step variant identifier after `initial =`",
                ));
            };
            if initial.replace((ident.to_string(), ident.span())).is_some() {
                return Err((key.span(), "duplicate `initial` in dialog! header"));
            }
        } else if is_ident(Some(&key), "init") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err((
                    key.span(),
                    "expected state initializer expression after `init =`",
                ));
            }
            if init_expr.replace(expr).is_some() {
                return Err((key.span(), "duplicate `init` in dialog! header"));
            }
        } else if is_ident(Some(&key), "i18n") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err((key.span(), "expected translator expression after `i18n =`"));
            }
            if i18n_expr.replace(expr).is_some() {
                return Err((key.span(), "duplicate `i18n` in dialog! header"));
            }
        } else if is_ident(Some(&key), "back") {
            let Some(val) = opts.next() else {
                return Err(invalid);
            };
            let parsed = parse_string_literal(&val)?;
            if back_key.replace(parsed).is_some() {
                return Err((key.span(), "duplicate `back` in dialog! header"));
            }
        } else if is_ident(Some(&key), "ttl_ms") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err(invalid);
            }
            if ttl_ms.replace(expr).is_some() {
                return Err((key.span(), "duplicate `ttl_ms` in dialog! header"));
            }
        } else if is_ident(Some(&key), "ttl") {
            let expr = parse_ttl_expr(&mut opts, key.span())?;
            if ttl_duration.replace(expr).is_some() {
                return Err((key.span(), "duplicate `ttl` in dialog! header"));
            }
        } else if is_ident(Some(&key), "show_mode") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err(invalid);
            }
            if show_mode.replace(expr).is_some() {
                return Err((key.span(), "duplicate `show_mode` in dialog! header"));
            }
        } else if is_ident(Some(&key), "labels") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err(invalid);
            }
            if labels.replace(expr).is_some() {
                return Err((key.span(), "duplicate `labels` in dialog! header"));
            }
        } else if is_ident(Some(&key), "subs") {
            let Some(TokenTree::Group(g)) = opts.next() else {
                return Err((
                    key.span(),
                    "expected `subs = { Variant [: Spec] => dialog_expr, ... }`",
                ));
            };
            if g.delimiter() != Delimiter::Brace {
                return Err((g.span(), "expected `{ ... }` for `subs`"));
            }
            subs.extend(parse_subs(&g)?);
        } else if is_ident(Some(&key), "on_done") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err(invalid);
            }
            if on_done.replace(expr).is_some() {
                return Err((key.span(), "duplicate `on_done` in dialog! header"));
            }
        } else if is_ident(Some(&key), "crate") {
            let expr = collect_until_delim(&mut opts, &[',']);
            if expr.is_empty() {
                return Err(invalid);
            }
            if crate_path.replace(expr).is_some() {
                return Err((key.span(), "duplicate `crate` in dialog! header"));
            }
        } else {
            return Err((key.span(), "unknown option in dialog! header"));
        }

        if let Some(sep) = opts.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((sep.span(), "expected `,` between dialog! header options"));
        }
    }

    let Some((id, id_span)) = id else {
        return Err((opts_group.span(), "dialog! header requires `id = \"...\"`"));
    };
    let Some(step_decl) = step_decl else {
        return Err((
            opts_group.span(),
            "dialog! header requires `step = [pub] enum StepName` or `step = ExistingStep`",
        ));
    };
    let Some((initial_variant, initial_span)) = initial else {
        return Err((
            opts_group.span(),
            "dialog! header requires `initial = Variant`",
        ));
    };

    let spec_ident = spec_ident.unwrap_or_else(|| snake_to_pascal(&id));
    let mod_ident = mod_ident.unwrap_or_else(|| sanitize_mod_ident(&id));

    Ok(DialogHeader {
        attrs,
        fn_vis,
        fn_name,
        fn_span,
        env_ty,
        api_ty,
        err_ty,
        state_ty,
        id,
        id_span,
        spec_ident,
        mod_ident,
        step_decl,
        initial_variant,
        initial_span,
        init_expr,
        i18n_expr,
        back_key,
        ttl_ms,
        ttl_duration,
        show_mode,
        labels,
        subs,
        on_done,
        crate_path: crate_path.unwrap_or_else(|| "::relega_flow".into()),
    })
}

fn parse_fn_params(group: &Group) -> Result<(String, String, String), Error> {
    let mut env_ty: Option<String> = None;
    let mut api_ty: Option<String> = None;
    let mut err_ty: Option<String> = None;
    let mut items = group.stream().into_iter().peekable();
    let invalid = (
        group.span(),
        "expected `(env: EnvType, api: ApiType, err: ErrType)`",
    );

    while let Some(key) = items.next() {
        expect_punct(&mut items, ':', invalid)?;
        let ty = collect_until_delim(&mut items, &[',']);
        if ty.is_empty() {
            return Err(invalid);
        }
        if is_ident(Some(&key), "env") {
            if env_ty.replace(ty).is_some() {
                return Err((key.span(), "duplicate `env:` parameter"));
            }
        } else if is_ident(Some(&key), "api") {
            if api_ty.replace(ty).is_some() {
                return Err((key.span(), "duplicate `api:` parameter"));
            }
        } else if is_ident(Some(&key), "err") {
            if err_ty.replace(ty).is_some() {
                return Err((key.span(), "duplicate `err:` parameter"));
            }
        } else {
            return Err((key.span(), "expected `env:`, `api:`, or `err:`"));
        }
        if let Some(sep) = items.next()
            && !matches!(sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err(invalid);
        }
    }

    let Some(api_ty) = api_ty else {
        return Err((group.span(), "dialog! requires `api: <ApiType>`"));
    };
    let Some(err_ty) = err_ty else {
        return Err((group.span(), "dialog! requires `err: <ErrType>`"));
    };
    Ok((env_ty.unwrap_or_else(|| String::from("()")), api_ty, err_ty))
}

fn parse_step_decl(tokens: &mut Tokens, span: Span) -> Result<StepDecl, Error> {
    let is_pub = is_ident(tokens.peek(), "pub");
    let is_enum = is_ident(tokens.peek(), "enum");
    if is_pub || is_enum {
        let vis = parse_visibility(tokens);
        let kw = tokens.next();
        if !is_ident(kw.as_ref(), "enum") {
            return Err((span, "expected `enum <StepName>` after visibility"));
        }
        let Some(TokenTree::Ident(ident)) = tokens.next() else {
            return Err((span, "expected step enum identifier after `enum`"));
        };
        Ok(StepDecl::Generate {
            vis,
            ident: ident.to_string(),
        })
    } else {
        let path = collect_until_delim(tokens, &[',']);
        if path.is_empty() {
            return Err((span, "expected step enum type after `step =`"));
        }
        Ok(StepDecl::Existing(path))
    }
}

fn parse_ttl_expr(tokens: &mut Tokens, span: Span) -> Result<String, Error> {
    let raw = collect_until_delim(tokens, &[',']);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err((span, "expected duration expression after `ttl =`"));
    }
    if let Some(ms_raw) = trimmed.strip_suffix("ms")
        && ms_raw.chars().all(|c| c.is_ascii_digit() || c == '_')
        && !ms_raw.is_empty()
    {
        return Ok(format!("::std::time::Duration::from_millis({ms_raw})"));
    }
    if let Some(s_raw) = trimmed.strip_suffix('s')
        && s_raw.chars().all(|c| c.is_ascii_digit() || c == '_')
        && !s_raw.is_empty()
    {
        return Ok(format!("::std::time::Duration::from_secs({s_raw})"));
    }
    if let Some(m_raw) = trimmed.strip_suffix('m')
        && m_raw.chars().all(|c| c.is_ascii_digit() || c == '_')
        && !m_raw.is_empty()
    {
        return Ok(format!("::std::time::Duration::from_secs(({m_raw}) * 60)"));
    }
    Ok(raw)
}

fn parse_subs(group: &Group) -> Result<Vec<SubDecl>, Error> {
    let mut out = Vec::new();
    let mut items = group.stream().into_iter().peekable();
    while let Some(tok) = items.next() {
        let TokenTree::Ident(var_ident) = tok else {
            return Err((tok.span(), "expected subdialog variant identifier"));
        };
        let variant = var_ident.to_string();
        let variant_span = var_ident.span();

        let spec_path = if matches!(items.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            let _ = items.next();
            let mut path = TokenStream::new();
            while let Some(next) = items.peek() {
                if matches!(next, TokenTree::Punct(p) if p.as_char() == '=') {
                    break;
                }
                if let Some(t) = items.next() {
                    path.extend([t]);
                }
            }
            let s = path.to_string();
            if s.is_empty() {
                return Err((variant_span, "expected DialogSpec type path after `:`"));
            }
            s
        } else {
            variant.clone()
        };

        expect_fat_arrow(
            &mut items,
            (variant_span, "expected `=> <subdialog_expr>` in `subs`"),
        )?;
        let dialog_expr = collect_until_delim(&mut items, &[',', ';']);
        if dialog_expr.is_empty() {
            return Err((variant_span, "expected subdialog expression after `=>`"));
        }
        let mut init_expr = None;
        if matches!(items.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
            let _ = items.next();
            if is_ident(items.peek(), "init") {
                let _ = items.next();
                expect_punct(
                    &mut items,
                    '=',
                    (variant_span, "expected `init = <closure>`"),
                )?;
                let expr = collect_until_delim(&mut items, &[',', ';']);
                if expr.is_empty() {
                    return Err((
                        variant_span,
                        "expected initializer expression after `init =`",
                    ));
                }
                init_expr = Some(expr);
                if matches!(items.peek(), Some(TokenTree::Punct(p)) if matches!(p.as_char(), ',' | ';'))
                {
                    let _ = items.next();
                }
            }
        } else if matches!(items.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ';') {
            let _ = items.next();
        }

        out.push(SubDecl {
            variant,
            variant_span,
            spec_path,
            dialog_expr,
            init_expr,
        });
    }
    Ok(out)
}

fn parse_step_items(body: &Group) -> Result<Vec<StepItem>, Error> {
    let mut items = Vec::new();
    let mut iter = body.stream().into_iter().peekable();
    while let Some(kw) = iter.next() {
        let is_prompt = is_ident(Some(&kw), "prompt");
        let is_window = is_ident(Some(&kw), "window");
        if !is_prompt && !is_window {
            return Err((
                kw.span(),
                "expected `prompt` or `window` inside dialog! body",
            ));
        }

        let Some(TokenTree::Ident(var_ident)) = iter.next() else {
            return Err((kw.span(), "expected window/prompt variant identifier"));
        };
        let variant = var_ident.to_string();
        let variant_span = var_ident.span();

        let wire = if let Some(TokenTree::Group(g)) = iter.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        ) {
            let mut inner = g.stream().into_iter();
            let Some(lit_tok) = inner.next() else {
                return Err((g.span(), "expected wire name string literal `(\"wire\")`"));
            };
            if inner.next().is_some() {
                return Err((g.span(), "expected single wire name literal `(\"wire\")`"));
            }
            let wire_str = parse_string_literal(&lit_tok)?;
            Some((wire_str, lit_tok.span()))
        } else {
            None
        };

        let block = match iter.next() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => g,
            other => {
                return Err((
                    other.as_ref().map_or(variant_span, TokenTree::span),
                    "expected `{ ... }` body for window/prompt",
                ));
            }
        };
        let _ =
            iter.next_if(|t| matches!(t, TokenTree::Punct(p) if matches!(p.as_char(), ',' | ';')));

        if is_prompt {
            items.push(StepItem::Prompt(parse_prompt_body(
                variant,
                variant_span,
                wire,
                &block,
            )?));
        } else {
            items.push(StepItem::Window(parse_window_body(
                variant,
                variant_span,
                wire,
                &block,
            )?));
        }
    }
    Ok(items)
}

fn parse_args_parens(group: &Group) -> Result<Vec<String>, Error> {
    if group.delimiter() != Delimiter::Parenthesis {
        return Err((group.span(), "expected `args(field1, field2, ...)`"));
    }
    let mut out = Vec::new();
    let mut iter = group.stream().into_iter().peekable();
    while let Some(tok) = iter.next() {
        let TokenTree::Ident(id) = tok else {
            return Err((tok.span(), "expected state field identifier in `args(...)`"));
        };
        out.push(id.to_string());
        if let Some(sep) = iter.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((sep.span(), "expected `,` in `args(...)`"));
        }
    }
    Ok(out)
}

fn parse_state_field_bind(tokens: &mut Tokens, span: Span) -> Result<String, Error> {
    let first = tokens.next();
    if !is_ident(first.as_ref(), "state") && !is_ident(first.as_ref(), "st") {
        return Err((span, "expected `state.<field>` binding"));
    }
    expect_punct(tokens, '.', (span, "expected `.` in `state.<field>`"))?;
    let Some(TokenTree::Ident(field)) = tokens.next() else {
        return Err((span, "expected field identifier after `state.`"));
    };
    Ok(field.to_string())
}

#[expect(
    clippy::too_many_lines,
    reason = "flat prompt clause keyword dispatch table"
)]
fn parse_prompt_body(
    variant: String,
    variant_span: Span,
    wire: Option<(String, Span)>,
    block: &Group,
) -> Result<PromptItem, Error> {
    let mut ask: Option<PromptAsk> = None;
    let mut extra_args: Vec<String> = Vec::new();
    let mut err_key: Option<String> = None;
    let mut parse_expr: Option<String> = None;
    let mut target: Option<PromptTarget> = None;
    let mut next: Option<PromptNext> = None;
    let mut back = BackSpec::None;
    let mut show_mode: Option<String> = None;

    let mut iter = block.stream().into_iter().peekable();
    while let Some(key) = iter.next() {
        if is_ident(Some(&key), "ask") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `ask`"))?;
            let Some(val) = iter.next() else {
                return Err((key.span(), "expected string literal after `ask:`"));
            };
            let key_str = parse_string_literal(&val)?;
            let mut inline_args = Vec::new();
            if matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                // Peek if next after comma is `args(...)`
                let _ = iter.next();
                if is_ident(iter.peek(), "args") {
                    let _ = iter.next();
                    let Some(TokenTree::Group(g)) = iter.next() else {
                        return Err((key.span(), "expected `args(...)`"));
                    };
                    inline_args = parse_args_parens(&g)?;
                } else {
                    if ask
                        .replace(PromptAsk::Key {
                            key: key_str,
                            args: inline_args,
                        })
                        .is_some()
                    {
                        return Err((key.span(), "duplicate `ask` / `ask_with` in prompt"));
                    }
                    continue;
                }
            }
            if ask
                .replace(PromptAsk::Key {
                    key: key_str,
                    args: inline_args,
                })
                .is_some()
            {
                return Err((key.span(), "duplicate `ask` / `ask_with` in prompt"));
            }
        } else if is_ident(Some(&key), "args") {
            let Some(TokenTree::Group(g)) = iter.next() else {
                return Err((key.span(), "expected `args(field1, ...)`"));
            };
            extra_args.extend(parse_args_parens(&g)?);
        } else if is_ident(Some(&key), "ask_with") {
            expect_punct(
                &mut iter,
                ':',
                (key.span(), "expected `:` after `ask_with`"),
            )?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected closure after `ask_with:`"));
            }
            if ask.replace(PromptAsk::With(expr)).is_some() {
                return Err((key.span(), "duplicate `ask` / `ask_with` in prompt"));
            }
        } else if is_ident(Some(&key), "err") || is_ident(Some(&key), "error") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `err`"))?;
            let Some(val) = iter.next() else {
                return Err((key.span(), "expected error key literal after `err:`"));
            };
            let parsed = parse_string_literal(&val)?;
            if err_key.replace(parsed).is_some() {
                return Err((key.span(), "duplicate `err` in prompt"));
            }
        } else if is_ident(Some(&key), "parse") || is_ident(Some(&key), "validate") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `parse`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected parser expression after `parse:`"));
            }
            if parse_expr.replace(expr).is_some() {
                return Err((key.span(), "duplicate `parse` in prompt"));
            }
        } else if is_ident(Some(&key), "bind") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `bind`"))?;
            let field = parse_state_field_bind(&mut iter, key.span())?;
            if target.replace(PromptTarget::Bind(field)).is_some() {
                return Err((key.span(), "prompt cannot specify both `bind` and `apply`"));
            }
        } else if is_ident(Some(&key), "apply") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `apply`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected closure after `apply:`"));
            }
            if target.replace(PromptTarget::Apply(expr)).is_some() {
                return Err((key.span(), "prompt cannot specify both `bind` and `apply`"));
            }
        } else if is_ident(Some(&key), "next") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `next`"))?;
            let step_path = collect_until_delim(&mut iter, &[',', ';']);
            if step_path.is_empty() {
                return Err((key.span(), "expected target step after `next:`"));
            }
            if next.replace(PromptNext::Step(step_path)).is_some() {
                return Err((key.span(), "duplicate `next` / `finish` in prompt"));
            }
        } else if is_ident(Some(&key), "finish") {
            if matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                let _ = iter.next();
                let tok = iter.next();
                if !is_ident(tok.as_ref(), "true") {
                    return Err((key.span(), "expected `finish: true` or `finish;`"));
                }
            }
            if next.replace(PromptNext::Finish).is_some() {
                return Err((key.span(), "duplicate `next` / `finish` in prompt"));
            }
        } else if is_ident(Some(&key), "back") {
            back = if matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                let _ = iter.next();
                let Some(val) = iter.next() else {
                    return Err((key.span(), "expected back label key after `back:`"));
                };
                BackSpec::Custom(parse_string_literal(&val)?)
            } else {
                BackSpec::Default
            };
        } else if is_ident(Some(&key), "show_mode") {
            expect_punct(
                &mut iter,
                ':',
                (key.span(), "expected `:` after `show_mode`"),
            )?;
            let expr = collect_until_delim(&mut iter, &[',', ';']);
            if expr.is_empty() {
                return Err((key.span(), "expected ShowMode expression"));
            }
            show_mode = Some(expr);
        } else {
            return Err((key.span(), "unknown clause in `prompt` block"));
        }

        let _ =
            iter.next_if(|t| matches!(t, TokenTree::Punct(p) if matches!(p.as_char(), ',' | ';')));
    }

    let mut ask = ask.ok_or((
        variant_span,
        "prompt requires `ask: \"...\"` or `ask_with: ...`",
    ))?;
    if !extra_args.is_empty() {
        match &mut ask {
            PromptAsk::Key { args, .. } => args.extend(extra_args),
            PromptAsk::With(_) => {
                return Err((
                    variant_span,
                    "`args(...)` cannot be combined with `ask_with:`",
                ));
            }
        }
    }
    let err_key = err_key.ok_or((variant_span, "prompt requires `err: \"...\"`"))?;
    let target = target.ok_or((
        variant_span,
        "prompt requires `bind: state.<field>` or `apply: ...`",
    ))?;
    if matches!(target, PromptTarget::Apply(_)) && parse_expr.is_none() {
        return Err((variant_span, "prompt with `apply:` requires `parse:`"));
    }
    let next = next.ok_or((
        variant_span,
        "prompt requires `next: <Step>` or `finish: true`",
    ))?;

    Ok(PromptItem {
        variant,
        variant_span,
        wire,
        ask,
        err_key,
        parse_expr,
        target,
        next,
        back,
        show_mode,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "flat window clause keyword dispatch table"
)]
fn parse_window_body(
    variant: String,
    variant_span: Span,
    wire: Option<(String, Span)>,
    block: &Group,
) -> Result<WindowItem, Error> {
    let mut loader = WindowLoader::None;
    let mut body: Option<WindowBody> = None;
    let mut extra_args: Vec<String> = Vec::new();
    let mut media = WindowMedia::None;
    let mut back = BackSpec::None;
    let mut button_rows: Vec<Vec<ButtonSpec>> = Vec::new();
    let mut show_mode: Option<String> = None;
    let mut widgets: Vec<WidgetDecl> = Vec::new();
    let mut actions: Vec<ActionDecl> = Vec::new();
    let mut sub_results: Vec<SubResultDecl> = Vec::new();
    let mut on_text: Option<TextHandlerDecl> = None;
    let mut on_message: Option<String> = None;

    let mut iter = block.stream().into_iter().peekable();
    while let Some(key) = iter.next() {
        if is_ident(Some(&key), "load") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `load`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected loader closure after `load:`"));
            }
            if !matches!(loader, WindowLoader::None) {
                return Err((key.span(), "duplicate `load` / `load_async` in window"));
            }
            loader = WindowLoader::Sync(expr);
        } else if is_ident(Some(&key), "load_async") {
            expect_punct(
                &mut iter,
                ':',
                (key.span(), "expected `:` after `load_async`"),
            )?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((
                    key.span(),
                    "expected async loader closure after `load_async:`",
                ));
            }
            if !matches!(loader, WindowLoader::None) {
                return Err((key.span(), "duplicate `load` / `load_async` in window"));
            }
            loader = WindowLoader::Async(expr);
        } else if is_ident(Some(&key), "view") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `view`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected view function/closure after `view:`"));
            }
            if body.replace(WindowBody::View(expr)).is_some() {
                return Err((
                    key.span(),
                    "window can specify only one of `view`, `text`, or `text_fn`",
                ));
            }
        } else if is_ident(Some(&key), "text") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `text`"))?;
            let Some(val) = iter.next() else {
                return Err((key.span(), "expected string literal after `text:`"));
            };
            let key_str = parse_string_literal(&val)?;
            let mut inline_args = Vec::new();
            if matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ',') {
                let _ = iter.next();
                if is_ident(iter.peek(), "args") {
                    let _ = iter.next();
                    let Some(TokenTree::Group(g)) = iter.next() else {
                        return Err((key.span(), "expected `args(...)`"));
                    };
                    inline_args = parse_args_parens(&g)?;
                } else {
                    if body
                        .replace(WindowBody::Text {
                            key: key_str,
                            args: inline_args,
                        })
                        .is_some()
                    {
                        return Err((
                            key.span(),
                            "window can specify only one of `view`, `text`, or `text_fn`",
                        ));
                    }
                    continue;
                }
            }
            if body
                .replace(WindowBody::Text {
                    key: key_str,
                    args: inline_args,
                })
                .is_some()
            {
                return Err((
                    key.span(),
                    "window can specify only one of `view`, `text`, or `text_fn`",
                ));
            }
        } else if is_ident(Some(&key), "args") {
            let Some(TokenTree::Group(g)) = iter.next() else {
                return Err((key.span(), "expected `args(...)`"));
            };
            extra_args.extend(parse_args_parens(&g)?);
        } else if is_ident(Some(&key), "text_fn") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `text_fn`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected closure after `text_fn:`"));
            }
            if body.replace(WindowBody::TextFn(expr)).is_some() {
                return Err((
                    key.span(),
                    "window can specify only one of `view`, `text`, or `text_fn`",
                ));
            }
        } else if is_ident(Some(&key), "media") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `media`"))?;
            let expr = collect_until_delim(&mut iter, &[',', ';']);
            if expr.is_empty() {
                return Err((key.span(), "expected DialogMedia expression after `media:`"));
            }
            media = WindowMedia::Static(expr);
        } else if is_ident(Some(&key), "media_fn") {
            expect_punct(
                &mut iter,
                ':',
                (key.span(), "expected `:` after `media_fn`"),
            )?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected closure after `media_fn:`"));
            }
            media = WindowMedia::Dynamic(expr);
        } else if is_ident(Some(&key), "back") {
            back = if matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
                let _ = iter.next();
                let Some(val) = iter.next() else {
                    return Err((key.span(), "expected key literal after `back:`"));
                };
                BackSpec::Custom(parse_string_literal(&val)?)
            } else if let Some(TokenTree::Group(g)) = iter.next_if(
                |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
            ) {
                let mut inner = g.stream().into_iter();
                let Some(val) = inner.next() else {
                    return Err((g.span(), "expected key literal in `back(\"...\")`"));
                };
                if inner.next().is_some() {
                    return Err((g.span(), "expected single key literal in `back(\"...\")`"));
                }
                BackSpec::Custom(parse_string_literal(&val)?)
            } else {
                BackSpec::Default
            };
        } else if is_ident(Some(&key), "buttons") {
            expect_punct(&mut iter, ':', (key.span(), "expected `:` after `buttons`"))?;
            let Some(TokenTree::Group(g)) = iter.next() else {
                return Err((key.span(), "expected `[ ... ]` after `buttons:`"));
            };
            if g.delimiter() != Delimiter::Bracket {
                return Err((g.span(), "expected `[ ... ]` after `buttons:`"));
            }
            button_rows.extend(parse_button_rows(&g)?);
        } else if is_ident(Some(&key), "show_mode") {
            expect_punct(
                &mut iter,
                ':',
                (key.span(), "expected `:` after `show_mode`"),
            )?;
            let expr = collect_until_delim(&mut iter, &[',', ';']);
            if expr.is_empty() {
                return Err((key.span(), "expected ShowMode expression"));
            }
            show_mode = Some(expr);
        } else if is_ident(Some(&key), "widget") {
            widgets.push(parse_widget_decl(&mut iter, key.span())?);
        } else if is_ident(Some(&key), "on") {
            actions.push(parse_action_decl(&mut iter, key.span())?);
        } else if is_ident(Some(&key), "on_sub") {
            sub_results.push(parse_sub_result_decl(&mut iter, key.span())?);
        } else if is_ident(Some(&key), "on_text") {
            let is_sync = iter.next_if(|t| is_ident(Some(t), "sync")).is_some();
            expect_fat_arrow(&mut iter, (key.span(), "expected `=>` in `on_text`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected handler expression in `on_text`"));
            }
            let decl = if is_sync {
                TextHandlerDecl::Sync(expr)
            } else {
                TextHandlerDecl::Async(expr)
            };
            if on_text.replace(decl).is_some() {
                return Err((key.span(), "duplicate `on_text` in window"));
            }
        } else if is_ident(Some(&key), "on_message") {
            expect_fat_arrow(&mut iter, (key.span(), "expected `=>` in `on_message`"))?;
            let expr = collect_expr_clause(&mut iter);
            if expr.is_empty() {
                return Err((key.span(), "expected handler expression in `on_message`"));
            }
            if on_message.replace(expr).is_some() {
                return Err((key.span(), "duplicate `on_message` in window"));
            }
        } else {
            return Err((key.span(), "unknown clause in `window` block"));
        }

        let _ =
            iter.next_if(|t| matches!(t, TokenTree::Punct(p) if matches!(p.as_char(), ',' | ';')));
    }

    let mut body = body.ok_or((
        variant_span,
        "window requires `view: ...`, `text: \"...\"`, or `text_fn: ...`",
    ))?;
    if !extra_args.is_empty() {
        match &mut body {
            WindowBody::Text { args, .. } => args.extend(extra_args),
            _ => {
                return Err((
                    variant_span,
                    "`args(...)` is only valid with `text: \"...\"`",
                ));
            }
        }
    }
    if matches!(body, WindowBody::View(_))
        && (!matches!(back, BackSpec::None)
            || !button_rows.is_empty()
            || !matches!(media, WindowMedia::None))
    {
        return Err((
            variant_span,
            "`view:` builds the full WindowUi directly; do not combine with `back`, `buttons:`, or `media:`",
        ));
    }

    Ok(WindowItem {
        variant,
        variant_span,
        wire,
        loader,
        body,
        media,
        back,
        button_rows,
        show_mode,
        widgets,
        actions,
        sub_results,
        on_text,
        on_message,
    })
}

fn parse_button_rows(group: &Group) -> Result<Vec<Vec<ButtonSpec>>, Error> {
    let mut rows = Vec::new();
    let mut iter = group.stream().into_iter().peekable();
    while let Some(tok) = iter.peek() {
        if matches!(tok, TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket) {
            let Some(TokenTree::Group(row_group)) = iter.next() else {
                break;
            };
            let mut row = Vec::new();
            let mut row_iter = row_group.stream().into_iter().peekable();
            while row_iter.peek().is_some() {
                row.push(parse_single_button(&mut row_iter, row_group.span())?);
                let _ =
                    row_iter.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
            }
            rows.push(row);
        } else {
            rows.push(vec![parse_single_button(&mut iter, group.span())?]);
        }
        let _ = iter.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
    }
    Ok(rows)
}

fn parse_back_button_arg(tokens: &mut Tokens) -> Result<Option<String>, Error> {
    let Some(TokenTree::Group(g)) = tokens
        .next_if(|t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis))
    else {
        return Ok(None);
    };
    let mut inner = g.stream().into_iter();
    let Some(val) = inner.next() else {
        return Err((g.span(), "expected key literal in `back(\"...\")`"));
    };
    if inner.next().is_some() {
        return Err((g.span(), "expected single key literal in `back(\"...\")`"));
    }
    Ok(Some(parse_string_literal(&val)?))
}

fn parse_single_button(tokens: &mut Tokens, fallback: Span) -> Result<ButtonSpec, Error> {
    let Some(kw) = tokens.next() else {
        return Err((fallback, "expected button specification"));
    };
    let span = kw.span();
    if is_ident(Some(&kw), "back") {
        return Ok(ButtonSpec::Back(parse_back_button_arg(tokens)?));
    }

    let Some(TokenTree::Group(g)) = tokens.next() else {
        return Err((span, "expected `(...)` after button kind"));
    };
    if g.delimiter() != Delimiter::Parenthesis {
        return Err((g.span(), "expected `(...)` after button kind"));
    }
    let mut inner = g.stream().into_iter().peekable();
    let Some(lbl_tok) = inner.next() else {
        return Err((g.span(), "expected button label key literal"));
    };
    let label_key = parse_string_literal(&lbl_tok)?;

    if is_ident(Some(&kw), "noop") {
        if inner.next().is_some() {
            return Err((g.span(), "expected `noop(\"label_key\")`"));
        }
        return Ok(ButtonSpec::Noop(label_key));
    }

    let graph_label = if is_ident(inner.peek(), "as") {
        let _ = inner.next();
        let Some(gl_tok) = inner.next() else {
            return Err((g.span(), "expected label literal after `as`"));
        };
        Some(parse_string_literal(&gl_tok)?)
    } else {
        None
    };

    if is_ident(Some(&kw), "done") {
        if inner.next().is_some() {
            return Err((g.span(), "expected `done(\"label_key\" [as \"graph\"])`"));
        }
        return Ok(ButtonSpec::Done {
            label_key,
            graph_label,
        });
    }

    expect_fat_arrow(&mut inner, (g.span(), "expected `=>` inside button spec"))?;

    if is_ident(Some(&kw), "goto") {
        let target: TokenStream = inner.collect();
        let target_str = target.to_string();
        if target_str.is_empty() {
            return Err((g.span(), "expected step target after `=>` in `goto(...)`"));
        }
        Ok(ButtonSpec::Goto {
            label_key,
            graph_label,
            target: target_str,
        })
    } else if is_ident(Some(&kw), "sub") {
        let Some(TokenTree::Ident(sub_id)) = inner.next() else {
            return Err((
                g.span(),
                "expected subdialog variant after `=>` in `sub(...)`",
            ));
        };
        if inner.next().is_some() {
            return Err((g.span(), "unexpected tokens in `sub(...)`"));
        }
        Ok(ButtonSpec::Sub {
            label_key,
            graph_label,
            sub_variant: sub_id.to_string(),
            span: sub_id.span(),
        })
    } else if is_ident(Some(&kw), "action") {
        let act: TokenStream = inner.collect();
        let act_expr = act.to_string();
        if act_expr.is_empty() {
            return Err((
                g.span(),
                "expected action variant after `=>` in `action(...)`",
            ));
        }
        Ok(ButtonSpec::Action {
            label_key,
            act_expr,
        })
    } else {
        Err((
            span,
            "unknown button kind (expected `goto`, `sub`, `action`, `done`, `back`, or `noop`)",
        ))
    }
}

fn parse_range_bounds(tokens: &mut Tokens, span: Span) -> Result<(String, String), Error> {
    let mut min_ts = TokenStream::new();
    let mut found_dots = false;
    while let Some(tok) = tokens.next() {
        if matches!(&tok, TokenTree::Punct(p) if p.as_char() == '.') {
            expect_punct(tokens, '.', (span, "expected inclusive range `min..=max`"))?;
            expect_punct(tokens, '=', (span, "expected inclusive range `min..=max`"))?;
            found_dots = true;
            break;
        }
        min_ts.extend([tok]);
    }
    if !found_dots || min_ts.is_empty() {
        return Err((span, "expected inclusive range `min..=max`"));
    }
    let max = collect_until_delim(tokens, &[',']);
    if max.is_empty() {
        return Err((span, "expected upper bound in `min..=max`"));
    }
    Ok((min_ts.to_string(), max))
}

#[expect(
    clippy::too_many_lines,
    reason = "dispatches all five built-in widget DSL forms"
)]
fn parse_widget_decl(tokens: &mut Tokens, span: Span) -> Result<WidgetDecl, Error> {
    let Some(TokenTree::Ident(kind_ident)) = tokens.next() else {
        return Err((
            span,
            "expected widget kind (`counter`, `radio`, `multiselect`, `paged_select`, `select`)",
        ));
    };
    let kind_name = kind_ident.to_string();
    let Some(TokenTree::Group(args_group)) = tokens.next() else {
        return Err((kind_ident.span(), "expected `(...)` after widget kind"));
    };
    if args_group.delimiter() != Delimiter::Parenthesis {
        return Err((args_group.span(), "expected `(...)` after widget kind"));
    }
    let mut inner = args_group.stream().into_iter().peekable();
    let Some(id_tok) = inner.next() else {
        return Err((args_group.span(), "expected widget ID string literal"));
    };
    let id = parse_string_literal(&id_tok)?;
    let id_span = id_tok.span();
    let _ = inner.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));

    match kind_name.as_str() {
        "counter" => {
            let (min, max) = parse_range_bounds(&mut inner, args_group.span())?;
            let mut step = String::from("1");
            let mut field: Option<String> = None;
            while let Some(sep) = inner.next() {
                if !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',') {
                    return Err((sep.span(), "expected `,` in counter widget"));
                }
                if inner.peek().is_none() {
                    break;
                }
                let Some(k) = inner.next() else {
                    break;
                };
                expect_punct(
                    &mut inner,
                    '=',
                    (k.span(), "expected `=` in counter widget"),
                )?;
                if is_ident(Some(&k), "step") {
                    step = collect_until_delim(&mut inner, &[',']);
                } else if is_ident(Some(&k), "bind") {
                    field = Some(parse_state_field_bind(&mut inner, k.span())?);
                } else {
                    return Err((k.span(), "unknown option in `widget counter(...)`"));
                }
            }
            let field = field.ok_or((
                args_group.span(),
                "`widget counter` requires `bind = state.<field>`",
            ))?;
            Ok(WidgetDecl::Counter {
                id,
                id_span,
                min,
                max,
                step,
                field,
            })
        }
        "radio" => {
            let mut items: Option<String> = None;
            let mut field: Option<String> = None;
            while let Some(k) = inner.next() {
                expect_punct(&mut inner, '=', (k.span(), "expected `=` in radio widget"))?;
                if is_ident(Some(&k), "items") {
                    items = Some(collect_until_delim(&mut inner, &[',']));
                } else if is_ident(Some(&k), "bind") {
                    field = Some(parse_state_field_bind(&mut inner, k.span())?);
                } else {
                    return Err((k.span(), "unknown option in `widget radio(...)`"));
                }
                let _ = inner.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
            }
            let field = field.ok_or((
                args_group.span(),
                "`widget radio` requires `bind = state.<field>`",
            ))?;
            Ok(WidgetDecl::Radio {
                id,
                id_span,
                items,
                field,
            })
        }
        "multiselect" => {
            let (min, max) = parse_range_bounds(&mut inner, args_group.span())?;
            let mut items: Option<String> = None;
            let mut field: Option<String> = None;
            let mut next: Option<String> = None;
            while let Some(sep) = inner.next() {
                if !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',') {
                    return Err((sep.span(), "expected `,` in multiselect widget"));
                }
                if inner.peek().is_none() {
                    break;
                }
                let Some(k) = inner.next() else {
                    break;
                };
                expect_punct(
                    &mut inner,
                    '=',
                    (k.span(), "expected `=` in multiselect widget"),
                )?;
                if is_ident(Some(&k), "items") {
                    items = Some(collect_until_delim(&mut inner, &[',']));
                } else if is_ident(Some(&k), "bind") {
                    field = Some(parse_state_field_bind(&mut inner, k.span())?);
                } else if is_ident(Some(&k), "next") {
                    next = Some(collect_until_delim(&mut inner, &[',']));
                } else {
                    return Err((k.span(), "unknown option in `widget multiselect(...)`"));
                }
            }
            Ok(WidgetDecl::MultiSelect {
                id,
                id_span,
                min,
                max,
                items: items.ok_or((
                    args_group.span(),
                    "`widget multiselect` requires `items = ...`",
                ))?,
                field: field.ok_or((
                    args_group.span(),
                    "`widget multiselect` requires `bind = state.<field>`",
                ))?,
                next: next.ok_or((
                    args_group.span(),
                    "`widget multiselect` requires `next = <Step>`",
                ))?,
            })
        }
        "paged_select" => {
            let mut page: Option<String> = None;
            let mut cols: Option<String> = None;
            let mut items: Option<(String, bool)> = None;
            let mut bind_field: Option<String> = None;
            let mut next_step: Option<String> = None;
            let mut on_pick: Option<String> = None;

            parse_kv_options(
                &mut inner,
                &mut page,
                &mut cols,
                &mut items,
                &mut bind_field,
                &mut next_step,
                &mut on_pick,
                '=',
            )?;
            if let Some(TokenTree::Group(brace)) = tokens
                .next_if(|t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace))
            {
                let mut b_iter = brace.stream().into_iter().peekable();
                parse_kv_options(
                    &mut b_iter,
                    &mut page,
                    &mut cols,
                    &mut items,
                    &mut bind_field,
                    &mut next_step,
                    &mut on_pick,
                    ':',
                )?;
            }

            let (items_expr, items_is_ctx) = items.ok_or((
                args_group.span(),
                "`widget paged_select` requires `items = ...` or `items_ctx = ...`",
            ))?;
            let outcome = resolve_pick_outcome(bind_field, next_step, on_pick, args_group.span())?;
            Ok(WidgetDecl::PagedSelect {
                id,
                id_span,
                page: page.ok_or((
                    args_group.span(),
                    "`widget paged_select` requires `page = <n>`",
                ))?,
                cols: cols.unwrap_or_else(|| String::from("1")),
                items: items_expr,
                items_is_ctx,
                outcome,
            })
        }
        "select" => {
            let mut unused_page: Option<String> = None;
            let mut cols: Option<String> = None;
            let mut items: Option<(String, bool)> = None;
            let mut bind_field: Option<String> = None;
            let mut next_step: Option<String> = None;
            let mut on_pick: Option<String> = None;

            parse_kv_options(
                &mut inner,
                &mut unused_page,
                &mut cols,
                &mut items,
                &mut bind_field,
                &mut next_step,
                &mut on_pick,
                '=',
            )?;
            if let Some(TokenTree::Group(brace)) = tokens
                .next_if(|t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace))
            {
                let mut b_iter = brace.stream().into_iter().peekable();
                parse_kv_options(
                    &mut b_iter,
                    &mut unused_page,
                    &mut cols,
                    &mut items,
                    &mut bind_field,
                    &mut next_step,
                    &mut on_pick,
                    ':',
                )?;
            }
            let (items_expr, items_is_ctx) =
                items.ok_or((args_group.span(), "`widget select` requires `items = ...`"))?;
            if items_is_ctx {
                return Err((
                    args_group.span(),
                    "`widget select` supports `items`, not `items_ctx`",
                ));
            }
            let outcome = resolve_pick_outcome(bind_field, next_step, on_pick, args_group.span())?;
            Ok(WidgetDecl::Select {
                id,
                id_span,
                cols: cols.unwrap_or_else(|| String::from("1")),
                items: items_expr,
                outcome,
            })
        }
        _ => Err((
            kind_ident.span(),
            "unknown widget kind (expected `counter`, `radio`, `multiselect`, `paged_select`, or `select`)",
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_kv_options(
    iter: &mut Tokens,
    page: &mut Option<String>,
    cols: &mut Option<String>,
    items: &mut Option<(String, bool)>,
    bind_field: &mut Option<String>,
    next_step: &mut Option<String>,
    on_pick: &mut Option<String>,
    sep_char: char,
) -> Result<(), Error> {
    while let Some(k) = iter.next() {
        let sep_err = (k.span(), "expected `=` or `:` after widget option name");
        let Some(TokenTree::Punct(p)) = iter.next() else {
            return Err(sep_err);
        };
        if p.as_char() != sep_char && p.as_char() != '=' && p.as_char() != ':' {
            return Err(sep_err);
        }
        if is_ident(Some(&k), "page") {
            *page = Some(collect_until_delim(iter, &[',', ';']));
        } else if is_ident(Some(&k), "cols") {
            *cols = Some(collect_until_delim(iter, &[',', ';']));
        } else if is_ident(Some(&k), "items") {
            *items = Some((collect_expr_clause(iter), false));
        } else if is_ident(Some(&k), "items_ctx") {
            *items = Some((collect_expr_clause(iter), true));
        } else if is_ident(Some(&k), "bind") {
            *bind_field = Some(parse_state_field_bind(iter, k.span())?);
        } else if is_ident(Some(&k), "next") {
            *next_step = Some(collect_until_delim(iter, &[',', ';']));
        } else if is_ident(Some(&k), "on_pick") {
            *on_pick = Some(collect_expr_clause(iter));
        } else {
            return Err((k.span(), "unknown widget option"));
        }
        let _ =
            iter.next_if(|t| matches!(t, TokenTree::Punct(p) if matches!(p.as_char(), ',' | ';')));
    }
    Ok(())
}

fn resolve_pick_outcome(
    bind_field: Option<String>,
    next_step: Option<String>,
    on_pick: Option<String>,
    span: Span,
) -> Result<PickOutcome, Error> {
    match (bind_field, next_step, on_pick) {
        (Some(field), Some(next), None) => Ok(PickOutcome::BindNext { field, next }),
        (None, None, Some(handler)) => Ok(PickOutcome::OnPick(handler)),
        _ => Err((
            span,
            "selection widget requires either `bind = state.<field>, next = <Step>` OR `on_pick = ...`",
        )),
    }
}

fn parse_action_decl(tokens: &mut Tokens, span: Span) -> Result<ActionDecl, Error> {
    let is_sync = tokens.next_if(|t| is_ident(Some(t), "sync")).is_some();
    let Some(TokenTree::Ident(act_ident)) = tokens.next() else {
        return Err((span, "expected action identifier after `on [sync]`"));
    };
    let wire_id = act_ident.to_string();
    let act_span = act_ident.span();
    let variant = snake_to_pascal(wire_id.trim_start_matches("r#"));

    let arg = if let Some(TokenTree::Group(g)) = tokens
        .next_if(|t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis))
    {
        let mut inner = g.stream().into_iter().peekable();
        let Some(TokenTree::Ident(arg_ident)) = inner.next() else {
            return Err((g.span(), "expected `(arg_name: ArgType)`"));
        };
        expect_punct(
            &mut inner,
            ':',
            (g.span(), "expected `:` in `(arg_name: ArgType)`"),
        )?;
        let ty: TokenStream = inner.collect();
        let ty_str = ty.to_string();
        if ty_str.is_empty() {
            return Err((g.span(), "expected argument type in `(arg_name: ArgType)`"));
        }
        Some((arg_ident.to_string(), ty_str))
    } else {
        None
    };

    expect_fat_arrow(tokens, (act_span, "expected `=> <handler>` in `on` clause"))?;
    let handler = collect_expr_clause(tokens);
    if handler.is_empty() {
        return Err((act_span, "expected handler expression after `=>`"));
    }

    Ok(ActionDecl {
        is_sync,
        wire_id,
        variant,
        span: act_span,
        arg,
        handler,
    })
}

fn parse_sub_result_decl(tokens: &mut Tokens, span: Span) -> Result<SubResultDecl, Error> {
    let is_sync = tokens.next_if(|t| is_ident(Some(t), "sync")).is_some();
    let Some(TokenTree::Ident(sub_ident)) = tokens.next() else {
        return Err((
            span,
            "expected subdialog variant identifier after `on_sub [sync]`",
        ));
    };
    let sub_variant = sub_ident.to_string();
    let sub_span = sub_ident.span();
    expect_fat_arrow(tokens, (sub_span, "expected `=> <handler>` in `on_sub`"))?;
    let handler = collect_expr_clause(tokens);
    if handler.is_empty() {
        return Err((
            sub_span,
            "expected handler expression after `=>` in `on_sub`",
        ));
    }
    Ok(SubResultDecl {
        is_sync,
        sub_variant,
        span: sub_span,
        handler,
    })
}

fn check_strict_id(id: &str, span: Span, msg: &'static str) -> Result<(), Error> {
    if id.trim().is_empty()
        || id.contains(':')
        || id.contains('.')
        || id.contains('@')
        || id.contains('\0')
    {
        return Err((span, msg));
    }
    Ok(())
}

fn check_widget_id(id: &str, span: Span) -> Result<(), Error> {
    if id.trim().is_empty() || id.contains(':') || id.contains('@') || id.contains('\0') {
        return Err((
            span,
            "widget id must be non-empty and must not contain `:`, `@`, or NUL",
        ));
    }
    Ok(())
}

fn check_action_id(id: &str, span: Span) -> Result<(), Error> {
    if id.trim().is_empty()
        || id == "w"
        || id == "n"
        || id.contains(':')
        || id.contains('@')
        || id.contains('\0')
    {
        return Err((
            span,
            "action id must be non-empty, not reserved `w`/`n`, and contain no `:`, `@`, or NUL",
        ));
    }
    Ok(())
}

fn validate_dialog(header: &DialogHeader, items: &[StepItem]) -> Result<(), Error> {
    check_strict_id(
        &header.id,
        header.id_span,
        "dialog `id = \"...\"` must be non-empty and must not contain `:`, `.`, `@`, or NUL",
    )?;
    if items.is_empty() {
        return Err((
            header.fn_span,
            "dialog! must declare at least one `prompt` or `window`",
        ));
    }

    let mut seen_subs = BTreeSet::new();
    for sub in &header.subs {
        if !seen_subs.insert(sub.variant.clone()) {
            return Err((
                sub.variant_span,
                "duplicate subdialog variant in `subs = { ... }`",
            ));
        }
    }

    let mut seen_variants = BTreeSet::new();
    let mut seen_wires = BTreeSet::new();
    for item in items {
        if !seen_variants.insert(item.variant().to_owned()) {
            return Err((
                item.variant_span(),
                "duplicate window/prompt variant in dialog!",
            ));
        }
        match (&header.step_decl, item.wire()) {
            (StepDecl::Generate { .. }, None) => {
                return Err((
                    item.variant_span(),
                    "generated `step = enum ...` requires an explicit wire name `Variant(\"wire\")`",
                ));
            }
            (_, Some((wire, w_span))) => {
                check_strict_id(
                    wire,
                    w_span,
                    "window wire name must be non-empty and must not contain `:`, `.`, `@`, or NUL",
                )?;
                if !seen_wires.insert(wire.to_owned()) {
                    return Err((w_span, "duplicate window wire name in dialog!"));
                }
            }
            (StepDecl::Existing(_), None) => {}
        }

        if let StepItem::Window(win) = item {
            validate_window(win, &seen_subs)?;
        }
    }

    if !seen_variants.contains(&header.initial_variant) {
        return Err((
            header.initial_span,
            "`initial` must name one of the windows/prompts declared in this dialog!",
        ));
    }

    Ok(())
}

fn validate_window(win: &WindowItem, seen_subs: &BTreeSet<String>) -> Result<(), Error> {
    let mut seen_widgets = BTreeSet::new();
    for w in &win.widgets {
        let (wid, wsp) = match w {
            WidgetDecl::Counter { id, id_span, .. }
            | WidgetDecl::Radio { id, id_span, .. }
            | WidgetDecl::MultiSelect { id, id_span, .. }
            | WidgetDecl::PagedSelect { id, id_span, .. }
            | WidgetDecl::Select { id, id_span, .. } => (id.as_str(), *id_span),
        };
        check_widget_id(wid, wsp)?;
        if !seen_widgets.insert(wid.to_owned()) {
            return Err((wsp, "duplicate widget id on the same window"));
        }
    }
    let mut seen_actions = BTreeSet::new();
    for act in &win.actions {
        check_action_id(&act.wire_id, act.span)?;
        if !seen_actions.insert(act.wire_id.clone()) {
            return Err((
                act.span,
                "duplicate `on <action>` handler on the same window",
            ));
        }
    }
    let mut seen_sub_hooks = BTreeSet::new();
    for sr in &win.sub_results {
        if !seen_subs.contains(&sr.sub_variant) {
            return Err((
                sr.span,
                "unattached subdialog in `on_sub` (declare it in `subs = { ... }`)",
            ));
        }
        if !seen_sub_hooks.insert(sr.sub_variant.clone()) {
            return Err((
                sr.span,
                "duplicate `on_sub` handler for the same subdialog on this window",
            ));
        }
    }
    for row in &win.button_rows {
        for btn in row {
            if let ButtonSpec::Sub {
                sub_variant, span, ..
            } = btn
                && !seen_subs.contains(sub_variant)
            {
                return Err((
                    *span,
                    "unattached subdialog in `sub(...)` button (declare it in `subs = { ... }`)",
                ));
            }
        }
    }
    Ok(())
}

fn snake_to_pascal(s: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in s.chars() {
        if ch == '_' || ch == '-' {
            upper = true;
        } else if upper {
            for c in ch.to_uppercase() {
                out.push(c);
            }
            upper = false;
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        String::from("DialogSpec")
    } else {
        out
    }
}

fn sanitize_mod_ident(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        format!("dlg_{out}")
    } else {
        out
    }
}

fn resolve_step_expr(step_path: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains("::") {
        trimmed.to_owned()
    } else {
        format!("{step_path}::{trimmed}")
    }
}

fn mod_visibility(fn_vis: &str) -> String {
    let trimmed = fn_vis.trim();
    if trimmed == "pub" {
        String::from("pub(crate)")
    } else {
        trimmed.to_owned()
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-pass codegen template for DialogSpec, scoped module, const checks, and fn"
)]
fn render_dialog(header: &DialogHeader, items: &[StepItem]) -> Result<TokenStream, Error> {
    let c = &header.crate_path;
    let id_lit = Literal::string(&header.id);
    let fn_vis = &header.fn_vis;
    let mod_vis = mod_visibility(fn_vis);
    let mod_ident = &header.mod_ident;
    let spec_ident = &header.spec_ident;
    let state_ty = &header.state_ty;
    let env_ty = &header.env_ty;
    let api_ty = &header.api_ty;
    let err_ty = &header.err_ty;

    let step_path = match &header.step_decl {
        StepDecl::Generate { ident, .. } => ident.clone(),
        StepDecl::Existing(path) => path.clone(),
    };

    // 1. Step enum generation OR exhaustive match check
    let step_section = match &header.step_decl {
        StepDecl::Generate { vis, ident } => {
            let mut variants = String::new();
            let mut all_list = String::new();
            let mut wire_names = String::new();
            let mut to_wire = String::new();
            let mut from_wire = String::new();
            for item in items {
                let var = item.variant();
                let wire = item.wire().map_or("", |(w, _)| w);
                let wlit = Literal::string(wire);
                let _ = write!(variants, "#[doc = \"Window `{wire}`.\"] {var},");
                let _ = write!(all_list, "Self::{var},");
                let _ = write!(wire_names, "{wlit},");
                let _ = write!(to_wire, "Self::{var} => {wlit},");
                let _ = write!(
                    from_wire,
                    "{wlit} => ::core::option::Option::Some(Self::{var}),"
                );
            }
            format!(
                "#[doc = \"Typed step enum generated for [`{spec_ident}`].\"]
                 #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
                 {vis} enum {ident} {{
                     {variants}
                 }}
                 #[allow(clippy::absolute_paths)]
                 impl {ident} {{
                     #[doc = \"Compile-time stable wire name for this window.\"]
                     #[must_use]
                     {vis} const fn wire_name_const(self) -> &'static str {{
                         match self {{ {to_wire} }}
                     }}
                 }}
                 #[allow(clippy::absolute_paths)]
                 impl {c}::FlowStep for {ident} {{
                     const ALL_STEPS: &'static [Self] = &[{all_list}];
                     const WIRE_NAMES: &'static [&'static str] = &[{wire_names}];
                     fn wire_name(self) -> &'static str {{ self.wire_name_const() }}
                     fn from_wire_name(name: &str) -> ::core::option::Option<Self> {{
                         match name {{
                             {from_wire}
                             _ => ::core::option::Option::None,
                         }}
                     }}
                 }}"
            )
        }
        StepDecl::Existing(path) => {
            let mut arms = String::new();
            for item in items {
                let var = item.variant();
                let _ = write!(arms, "{path}::{var} => {{}}");
            }
            format!(
                "#[allow(clippy::absolute_paths)]
                 #[deny(unreachable_patterns)]
                 const _: fn({path}) = |__step| match __step {{ {arms} }};"
            )
        }
    };

    // 2. Helper module `mod <mod_ident>` with `Step`, `Sub`, `Nav`, `<Win>Act`, `<Win>Ui`
    let sub_def = if header.subs.is_empty() {
        String::from("pub type Sub = ::core::convert::Infallible;")
    } else {
        let mut variants = String::new();
        let mut arms = String::new();
        for sub in &header.subs {
            let v = &sub.variant;
            let sp = &sub.spec_path;
            let _ = write!(variants, "{v},");
            let sp_ref = if sp.trim() == "Sub" {
                format!("super::{sp}")
            } else {
                sp.clone()
            };
            let _ = write!(
                arms,
                "Self::{v} => <{sp_ref} as {c}::dialog::typed::DialogSpec>::ID,"
            );
        }
        format!(
            "#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
             pub enum Sub {{ {variants} }}
             impl {c}::dialog::typed::SubDialogKey for Sub {{
                 fn sub_id(self) -> &'static str {{
                     match self {{ {arms} }}
                 }}
             }}"
        )
    };

    let mut win_act_tokens = TokenStream::new();
    for item in items {
        let var = item.variant();
        let act_name = format!("{var}Act");
        let ui_name = format!("{var}Ui");
        match item {
            StepItem::Window(win) if !win.actions.is_empty() => {
                win_act_tokens.extend(build_window_act_tokens(
                    c,
                    &act_name,
                    &ui_name,
                    &win.actions,
                    win.variant_span,
                )?);
            }
            _ => {
                let ts: TokenStream = format!(
                    "pub type {act_name} = ::core::convert::Infallible;
                     pub type {ui_name}<'a> = {c}::dialog::typed::WindowUi<'a, Step, {act_name}, Sub>;"
                )
                .parse()
                .map_err(|_| (item.variant_span(), "could not generate Infallible window act"))?;
                win_act_tokens.extend(ts);
            }
        }
    }

    // 3. Compile-time `const` checks & `MAX_WINDOW_ACTION_BYTES` calculation
    let mut const_checks = String::new();
    let mut wire_const_list = String::new();
    let mut max_suffix_stmts = String::from("let mut __max: usize = 0;");

    let _ = write!(
        const_checks,
        "{c}::dialog::typed::checks::assert_valid_strict_id({id_lit});"
    );

    for (idx, item) in items.iter().enumerate() {
        let var = item.variant();
        let w_ident = format!("__W_{idx}");
        let _ = write!(
            const_checks,
            "const {w_ident}: &str = {step_path}::{var}.wire_name_const(); \
             {c}::dialog::typed::checks::assert_valid_strict_id({w_ident}); \
             {c}::dialog::typed::checks::assert_callback_budget_len({id_lit}, {w_ident}, {c}::dialog::typed::checks::NAV_BASE_ACTION_BYTES);"
        );
        let _ = write!(wire_const_list, "{w_ident},");
        let _ = write!(
            max_suffix_stmts,
            "let __w_{idx} = {step_path}::{var}.wire_name_const().len(); \
             __max = {c}::dialog::typed::checks::max_usize(__max, __w_{idx} + {c}::dialog::typed::checks::NAV_BASE_ACTION_BYTES);"
        );

        if let Some((explicit_wire, _)) = item.wire() {
            let elit = Literal::string(explicit_wire);
            let _ = write!(
                const_checks,
                "::core::assert!({c}::dialog::typed::checks::str_eq({w_ident}, {elit}), \"window wire name mismatch with existing FlowStep\");"
            );
        }

        if let StepItem::Window(win) = item {
            // Check actions
            for act in &win.actions {
                let act_len = if act.arg.is_some() {
                    act.wire_id.len() + 2
                } else {
                    act.wire_id.len()
                };
                let alit = Literal::string(&act.wire_id);
                let _ = write!(
                    const_checks,
                    "{c}::dialog::typed::checks::assert_valid_action_id({alit}); \
                     {c}::dialog::typed::checks::assert_callback_budget_len({id_lit}, {w_ident}, {act_len});"
                );
                let _ = write!(
                    max_suffix_stmts,
                    "__max = {c}::dialog::typed::checks::max_usize(__max, __w_{idx} + {act_len});"
                );
            }
            // Check declarative goto/sub button targets
            for row in &win.button_rows {
                for btn in row {
                    if let ButtonSpec::Goto { target, .. } = btn {
                        let resolved = resolve_step_expr(&step_path, target);
                        let _ = write!(
                            const_checks,
                            "{{ \
                                     const __T: {step_path} = {resolved}; \
                                     let __act_len = 5 + __T.wire_name_const().len(); \
                                     {c}::dialog::typed::checks::assert_callback_budget_len({id_lit}, {w_ident}, __act_len); \
                                 }}"
                        );
                        let _ = write!(
                            max_suffix_stmts,
                            "__max = {c}::dialog::typed::checks::max_usize(__max, __w_{idx} + 5 + ({resolved}).wire_name_const().len());"
                        );
                    } else if let ButtonSpec::Sub { sub_variant, .. } = btn
                        && let Some(sub) = header.subs.iter().find(|s| &s.variant == sub_variant)
                    {
                        let sp = &sub.spec_path;
                        let _ = write!(
                            const_checks,
                            "{{ \
                                     let __act_len = 6 + <{sp} as {c}::dialog::typed::DialogSpec>::ID.len(); \
                                     {c}::dialog::typed::checks::assert_callback_budget_len({id_lit}, {w_ident}, __act_len); \
                                 }}"
                        );
                        let _ = write!(
                            max_suffix_stmts,
                            "__max = {c}::dialog::typed::checks::max_usize(__max, __w_{idx} + 6 + <{sp} as {c}::dialog::typed::DialogSpec>::ID.len());"
                        );
                    }
                }
            }
            // Check widgets
            for w in &win.widgets {
                let (wid, len_fn) = match w {
                    WidgetDecl::Counter { id, .. } => (id.as_str(), "counter_action_len"),
                    WidgetDecl::Radio { id, .. } | WidgetDecl::Select { id, .. } => {
                        (id.as_str(), "pick_widget_action_len")
                    }
                    WidgetDecl::MultiSelect { id, .. } => (id.as_str(), "multiselect_action_len"),
                    WidgetDecl::PagedSelect { id, .. } => (id.as_str(), "paged_select_action_len"),
                };
                let wlit = Literal::string(wid);
                let _ = write!(
                    const_checks,
                    "{c}::dialog::typed::checks::assert_valid_widget_id({wlit}); \
                     {c}::dialog::typed::checks::assert_callback_budget_len( \
                         {id_lit}, \
                         {w_ident}, \
                         {c}::dialog::typed::checks::{len_fn}({wlit}), \
                     );"
                );
                let _ = write!(
                    max_suffix_stmts,
                    "__max = {c}::dialog::typed::checks::max_usize( \
                         __max, \
                         __w_{idx} + {c}::dialog::typed::checks::{len_fn}({wlit}), \
                     );"
                );
            }
        }
    }

    let _ = write!(
        const_checks,
        "{c}::dialog::typed::checks::assert_unique_str_slice(&[{wire_const_list}]);"
    );

    if !header.subs.is_empty() {
        let mut sub_ids = String::new();
        for sub in &header.subs {
            let sp = &sub.spec_path;
            let _ = write!(
                const_checks,
                "{c}::dialog::typed::checks::assert_sub_fits::<{sp}>({id_lit});"
            );
            let _ = write!(
                max_suffix_stmts,
                "__max = {c}::dialog::typed::checks::max_suffix_with_sub::<{sp}>(__max);"
            );
            let _ = write!(sub_ids, "<{sp} as {c}::dialog::typed::DialogSpec>::ID,");
        }
        let _ = write!(
            const_checks,
            "{c}::dialog::typed::checks::assert_unique_str_slice(&[{sub_ids}]);"
        );
    }

    // 4. Function body constructing the verified Dialog
    let fn_attrs: String = header
        .attrs
        .iter()
        .map(|g| format!("#{}", TokenTree::Group(g.clone())))
        .collect::<Vec<_>>()
        .join("\n");

    let back_key_expr = match &header.back_key {
        Some(k) => Literal::string(k).to_string(),
        None => format!("<{env_ty} as {c}::dialog::typed::DialogEnv>::BACK_KEY"),
    };

    let init_expr = match &header.init_expr {
        Some(expr) => {
            format!("{c}::dialog::typed::coerce_init::<{state_ty}, {api_ty}, {env_ty}, _>({expr})")
        }
        None => format!(
            "|_: &{c}::dialog::types::DialogCtx<{api_ty}, {env_ty}>| <{state_ty} as ::core::default::Default>::default()"
        ),
    };

    let mut fn_body = String::new();
    let _ = write!(fn_body, "let __back_key: &'static str = {back_key_expr};");

    // Pre-instantiate subdialogs with compile-time state type checks against DialogSpec::State!
    for sub in &header.subs {
        let v = &sub.variant;
        let sp = &sub.spec_path;
        let expr = &sub.dialog_expr;
        let _ = write!(
            fn_body,
            "let __sub_{v}: {c}::dialog::Dialog<<{sp} as {c}::dialog::typed::DialogSpec>::State, {api_ty}, {env_ty}, {err_ty}> = {expr};"
        );
    }

    let init_var = &header.initial_variant;
    let _ = write!(
        fn_body,
        "let mut __builder = {c}::dialog::Dialog::<{state_ty}, {api_ty}, {env_ty}, {err_ty}>::typed::<{step_path}, _>( \
             {id_lit}, \
             {step_path}::{init_var}, \
             {init_expr}, \
         );"
    );

    if let Some(i18n) = &header.i18n_expr {
        let _ = write!(fn_body, "__builder = __builder.i18n({i18n});");
    } else {
        let _ = write!(
            fn_body,
            "__builder = __builder.i18n_from_deps(<{env_ty} as {c}::dialog::typed::DialogEnv>::translator);"
        );
    }
    if let Some(ttl_ms) = &header.ttl_ms {
        let _ = write!(fn_body, "__builder = __builder.ttl_ms({ttl_ms});");
    }
    if let Some(ttl) = &header.ttl_duration {
        let _ = write!(fn_body, "__builder = __builder.ttl({ttl});");
    }
    if let Some(mode) = &header.show_mode {
        let _ = write!(fn_body, "__builder = __builder.show_mode({mode});");
    }
    if let Some(labels) = &header.labels {
        let _ = write!(fn_body, "__builder = __builder.labels({labels});");
    }

    // Emit each prompt and window
    for item in items {
        match item {
            StepItem::Prompt(p) => {
                emit_prompt(header, &step_path, p, &mut fn_body);
            }
            StepItem::Window(w) => {
                emit_window(header, &step_path, w, &mut fn_body);
            }
        }
    }

    // Attach subdialogs
    for sub in &header.subs {
        let v = &sub.variant;
        let sp = &sub.spec_path;
        let init_fn = match &sub.init_expr {
            Some(expr) => expr.clone(),
            None => format!(
                "|_: &{state_ty}, _: &::std::collections::BTreeMap<::std::string::String, ::std::string::String>| \
                 <<{sp} as {c}::dialog::typed::DialogSpec>::State as ::core::default::Default>::default()"
            ),
        };
        let _ = write!(
            fn_body,
            "__builder = __builder.subdialog(&__sub_{v}, {init_fn});"
        );
    }

    if let Some(on_done) = &header.on_done {
        let _ = write!(fn_body, "__builder = __builder.on_done_async({on_done});");
    }

    let _ = write!(fn_body, "__builder.build_verified()");

    let step_in_mod = if step_path.trim() == "Step" {
        format!("super::{step_path}")
    } else {
        step_path.clone()
    };

    let prefix_ts: TokenStream = format!(
        "{step_section}

         #[doc = \"Compile-time specification marker for the `{id}` dialog.\"]
         #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
         {fn_vis} struct {spec_ident};

         #[allow(clippy::absolute_paths)]
         impl {c}::dialog::typed::DialogSpec for {spec_ident} {{
             const ID: &'static str = {id_lit};
             const MAX_WINDOW_ACTION_BYTES: usize = {{
                 {max_suffix_stmts}
                 __max
             }};
             type State = {state_ty};
             type Output = {state_ty};
             type Step = {step_path};
             fn into_output(state: Self::State) -> ::core::option::Option<Self::Output> {{
                 ::core::option::Option::Some(state)
             }}
         }}",
        id = header.id,
    )
    .parse()
    .map_err(|_| (header.fn_span, "could not generate dialog! spec"))?;

    let mut mod_body: TokenStream = format!(
        "use super::*;
         pub type Step = {step_in_mod};
         {sub_def}
         pub type Nav = {c}::dialog::typed::Nav<Step, Sub>;"
    )
    .parse()
    .map_err(|_| (header.fn_span, "could not generate dialog! module header"))?;
    mod_body.extend(win_act_tokens);

    let mut mod_ts: TokenStream = format!(
        "#[allow(clippy::absolute_paths, unused_imports, missing_docs)]
         {mod_vis} mod {mod_ident}"
    )
    .parse()
    .map_err(|_| (header.fn_span, "could not generate dialog! module decl"))?;
    mod_ts.extend([TokenTree::Group(Group::new(Delimiter::Brace, mod_body))]);

    let suffix_ts: TokenStream = format!(
        "#[allow(clippy::absolute_paths)]
         const _: () = {{
             {const_checks}
         }};

         {fn_attrs}
         #[allow(clippy::absolute_paths, clippy::redundant_closure_call)]
         {fn_vis} fn {fn_name}() -> {c}::dialog::Dialog<{state_ty}, {api_ty}, {env_ty}, {err_ty}> {{
             {fn_body}
         }}",
        fn_name = header.fn_name,
    )
    .parse()
    .map_err(|_| (header.fn_span, "could not generate dialog! fn"))?;

    let mut total = prefix_ts;
    total.extend(mod_ts);
    total.extend(suffix_ts);
    Ok(total)
}

fn build_window_act_tokens(
    crate_path: &str,
    act_name: &str,
    ui_name: &str,
    actions: &[ActionDecl],
    win_span: Span,
) -> Result<TokenStream, Error> {
    let mut variants_ts = TokenStream::new();
    let mut arms = String::new();
    for act in actions {
        let av = &act.variant;
        let wlit = Literal::string(&act.wire_id);
        variants_ts.extend([TokenTree::Ident(Ident::new(av, act.span))]);
        if let Some((_, arg_ty)) = &act.arg {
            let arg_ts: TokenStream = arg_ty
                .parse()
                .map_err(|_| (act.span, "invalid action argument type"))?;
            let mut paren = Group::new(Delimiter::Parenthesis, arg_ts);
            paren.set_span(act.span);
            variants_ts.extend([TokenTree::Group(paren)]);
            let _ = write!(
                arms,
                "Self::{av}(__arg) => ({wlit}, ::core::option::Option::Some( \
                     {crate_path}::dialog::typed::ActionArg::encode_action_arg(&__arg) \
                 )),"
            );
        } else {
            let _ = write!(
                arms,
                "Self::{av} => ({wlit}, ::core::option::Option::None),"
            );
        }
        let mut comma = Punct::new(',', Spacing::Alone);
        comma.set_span(act.span);
        variants_ts.extend([TokenTree::Punct(comma)]);
    }

    let mut out: TokenStream = "#[derive(Debug, PartialEq, Eq)] pub enum"
        .parse()
        .map_err(|_| (win_span, "could not generate action enum header"))?;
    out.extend([
        TokenTree::Ident(Ident::new(act_name, win_span)),
        TokenTree::Group(Group::new(Delimiter::Brace, variants_ts)),
    ]);

    let impl_ts: TokenStream = format!(
        "impl {crate_path}::dialog::typed::WindowAction for {act_name} {{
             fn into_wire_action(self) -> (&'static str, ::core::option::Option<::std::string::String>) {{
                 match self {{ {arms} }}
             }}
         }}
         pub type {ui_name}<'a> = {crate_path}::dialog::typed::WindowUi<'a, Step, {act_name}, Sub>;"
    )
    .parse()
    .map_err(|_| (win_span, "could not generate WindowAction impl"))?;
    out.extend(impl_ts);
    Ok(out)
}

#[expect(
    clippy::too_many_lines,
    reason = "single-pass codegen template for prompt window"
)]
fn emit_prompt(header: &DialogHeader, step_path: &str, p: &PromptItem, out: &mut String) {
    let c = &header.crate_path;
    let state_ty = &header.state_ty;
    let api_ty = &header.api_ty;
    let env_ty = &header.env_ty;
    let err_ty = &header.err_ty;
    let var = &p.variant;
    let err_lit = Literal::string(&p.err_key);

    let text_expr = match &p.ask {
        PromptAsk::Key { key, args } => {
            let klit = Literal::string(key);
            if args.is_empty() {
                format!("__rctx.prompt_text({klit})")
            } else {
                let mut binds = String::new();
                let mut pairs = String::new();
                for (i, field) in args.iter().enumerate() {
                    let flit = Literal::string(field);
                    let _ = write!(
                        binds,
                        "let __a_{i} = {{ \
                             use {c}::dialog::typed::FormatDisplayArg as _; \
                             (&{c}::dialog::typed::DisplayArgWrap(&__st.{field})).format_template_arg() \
                         }};"
                    );
                    let _ = write!(pairs, "({flit}, __a_{i}.as_str()),");
                }
                format!("{{ {binds} __rctx.prompt_text_args({klit}, &[{pairs}]) }}")
            }
        }
        PromptAsk::With(expr) => {
            format!("({c}::dialog::typed::coerce_ask_with::<{state_ty}, _>({expr}))(__st, __rctx)")
        }
    };

    let buttons_expr = match &p.back {
        BackSpec::Custom(custom_key) => {
            let klit = Literal::string(custom_key);
            format!(
                "::std::vec![::std::vec![{c}::dialog::types::DialogButton::back(__rctx.t({klit}))]]"
            )
        }
        BackSpec::Default => {
            format!(
                "::std::vec![::std::vec![{c}::dialog::types::DialogButton::back(__rctx.t(__back_key))]]"
            )
        }
        BackSpec::None => String::from("::std::vec::Vec::new()"),
    };

    let next_action = match &p.next {
        PromptNext::Step(target) => {
            let resolved = resolve_step_expr(step_path, target);
            format!(
                "{{ let __next_step: {step_path} = {resolved}; {c}::dialog::types::DialogAction::goto(__next_step, __st) }}"
            )
        }
        PromptNext::Finish => format!("{c}::dialog::types::DialogAction::done(__st)"),
    };

    let handle_text = match (&p.parse_expr, &p.target) {
        (Some(parse), PromptTarget::Bind(field)) => {
            format!(
                "let __parse = {c}::dialog::typed::coerce_parse({parse}); \
                 if {c}::dialog::typed::apply_parsed_slot(&mut __st, &__text, __parse, |__s: &mut {state_ty}| &mut __s.{field}) {{ \
                     {next_action} \
                 }} else {{ \
                     {c}::dialog::types::DialogAction::reject(__st, {err_lit}) \
                 }}"
            )
        }
        (None, PromptTarget::Bind(field)) => {
            format!(
                "if {c}::dialog::typed::InputFieldSlot::parse_and_set(&mut __st.{field}, &__text) {{ \
                     {next_action} \
                 }} else {{ \
                     {c}::dialog::types::DialogAction::reject(__st, {err_lit}) \
                 }}"
            )
        }
        (Some(parse), PromptTarget::Apply(apply)) => {
            format!(
                "let __parse = {c}::dialog::typed::coerce_parse({parse}); \
                 let __apply = {c}::dialog::typed::coerce_apply::<{state_ty}, _, _>({apply}); \
                 match (__parse)(&__text) {{ \
                     ::core::option::Option::Some(__val) => {{ \
                         (__apply)(&mut __st, __val); \
                         {next_action} \
                     }} \
                     ::core::option::Option::None => {{ \
                         {c}::dialog::types::DialogAction::reject(__st, {err_lit}) \
                     }} \
                 }}"
            )
        }
        (None, PromptTarget::Apply(_)) => unreachable!("validated in parse_prompt_body"),
    };

    let show_mode_chain = match &p.show_mode {
        Some(mode) => format!(".show_mode({mode})"),
        None => String::new(),
    };

    let _ = write!(
        out,
        "__builder = __builder.window( \
             {c}::dialog::Window::<{state_ty}, {api_ty}, {env_ty}, {err_ty}>::view( \
                 {step_path}::{var}, \
                 move |__st: &{state_ty}, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                     let __text = {text_expr}; \
                     {c}::dialog::types::RenderedWindow::new( \
                         {c}::dialog::typed::render_into_rich_text(__text), \
                         {buttons_expr}, \
                     ) \
                 }}, \
             ) \
             .on_text_sync(move |mut __st: {state_ty}, __text: ::std::string::String| {{ \
                 {handle_text} \
             }}) \
             {show_mode_chain} \
         );"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "single-pass codegen template for window, actions, and subdialog hooks"
)]
fn emit_window(header: &DialogHeader, step_path: &str, w: &WindowItem, out: &mut String) {
    let c = &header.crate_path;
    let state_ty = &header.state_ty;
    let api_ty = &header.api_ty;
    let env_ty = &header.env_ty;
    let err_ty = &header.err_ty;
    let mod_ident = &header.mod_ident;
    let var = &w.variant;
    let act_ty = format!("{mod_ident}::{var}Act");
    let ui_ty = format!("{mod_ident}::{var}Ui");
    let nav_ty = format!("{mod_ident}::Nav");

    let has_loader = !matches!(w.loader, WindowLoader::None);

    let render_closure = match &w.body {
        WindowBody::View(view_expr) => {
            if has_loader {
                format!(
                    "move |__st: &{state_ty}, __data: &_, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                         let mut __ui = {ui_ty}::new(__rctx, __back_key); \
                         {c}::dialog::typed::invoke_view_data(__st, __data, &mut __ui, {view_expr}); \
                         __ui.finish() \
                     }}"
                )
            } else {
                format!(
                    "move |__st: &{state_ty}, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                         let mut __ui = {ui_ty}::new(__rctx, __back_key); \
                         {c}::dialog::typed::invoke_view(__st, &mut __ui, {view_expr}); \
                         __ui.finish() \
                     }}"
                )
            }
        }
        WindowBody::Text { key, args } => {
            let klit = Literal::string(key);
            let text_stmt = if args.is_empty() {
                format!("__ui.text(__rctx.t({klit}));")
            } else {
                let mut binds = String::new();
                let mut pairs = String::new();
                for (i, field) in args.iter().enumerate() {
                    let flit = Literal::string(field);
                    let _ = write!(
                        binds,
                        "let __a_{i} = {{ \
                             use {c}::dialog::typed::FormatDisplayArg as _; \
                             (&{c}::dialog::typed::DisplayArgWrap(&__st.{field})).format_template_arg() \
                         }};"
                    );
                    let _ = write!(pairs, "({flit}, __a_{i}.as_str()),");
                }
                format!("{{ {binds} __ui.text(__rctx.t_args({klit}, &[{pairs}])); }}")
            };
            let chrome = emit_window_chrome(header, step_path, w, &act_ty);
            if has_loader {
                format!(
                    "move |__st: &{state_ty}, _data: &_, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                         let mut __ui = {ui_ty}::new(__rctx, __back_key); \
                         {text_stmt} \
                         {chrome} \
                         __ui.finish() \
                     }}"
                )
            } else {
                format!(
                    "move |__st: &{state_ty}, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                         let mut __ui = {ui_ty}::new(__rctx, __back_key); \
                         {text_stmt} \
                         {chrome} \
                         __ui.finish() \
                     }}"
                )
            }
        }
        WindowBody::TextFn(expr) => {
            let chrome = emit_window_chrome(header, step_path, w, &act_ty);
            if has_loader {
                format!(
                    "move |__st: &{state_ty}, __data: &_, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                         let mut __ui = {ui_ty}::new(__rctx, __back_key); \
                         __ui.rich_text({c}::dialog::typed::invoke_text_fn_data(__st, __data, __rctx, {expr})); \
                         {chrome} \
                         __ui.finish() \
                     }}"
                )
            } else {
                format!(
                    "move |__st: &{state_ty}, __rctx: &{c}::dialog::types::RenderCtx<'_>| {{ \
                         let mut __ui = {ui_ty}::new(__rctx, __back_key); \
                         __ui.rich_text({c}::dialog::typed::invoke_text_fn(__st, __rctx, {expr})); \
                         {chrome} \
                         __ui.finish() \
                     }}"
                )
            }
        }
    };

    let win_ctor = match &w.loader {
        WindowLoader::None => format!(
            "{c}::dialog::Window::<{state_ty}, {api_ty}, {env_ty}, {err_ty}>::view({step_path}::{var}, {render_closure})"
        ),
        WindowLoader::Sync(load_expr) => format!(
            "{c}::dialog::Window::<{state_ty}, {api_ty}, {env_ty}, {err_ty}>::derived({step_path}::{var}, {load_expr}, {render_closure})"
        ),
        WindowLoader::Async(load_expr) => format!(
            "{c}::dialog::Window::<{state_ty}, {api_ty}, {env_ty}, {err_ty}>::loaded({step_path}::{var}, {load_expr}, {render_closure})"
        ),
    };

    let mut chain = String::new();
    if let Some(mode) = &w.show_mode {
        let _ = write!(chain, ".show_mode({mode})");
    }

    // Widgets
    for widget in &w.widgets {
        let w_expr = emit_widget(header, step_path, widget);
        let _ = write!(chain, ".widget({w_expr})");
    }

    // Custom typed actions
    for act in &w.actions {
        let alit = Literal::string(&act.wire_id);
        let handler = &act.handler;
        match (act.is_sync, &act.arg) {
            (true, None) => {
                let _ = write!(
                    chain,
                    ".on_click_raw({alit}, {{ \
                         let __h = {c}::dialog::typed::share( \
                             {c}::dialog::typed::coerce_sync_act::<{state_ty}, {step_path}, {mod_ident}::Sub, _>({handler}) \
                         ); \
                         move |mut __st: {state_ty}, _ev, _ctx| {{ \
                             let __nav: {nav_ty} = (__h)(&mut __st); \
                             let __act = __nav.into_action(__st); \
                             ::std::boxed::Box::pin(async move {{ ::core::result::Result::Ok(__act) }}) \
                         }} \
                     }})"
                );
            }
            (true, Some((_, arg_ty))) => {
                let _ = write!(
                    chain,
                    ".on_click_raw({alit}, {{ \
                         let __h = {c}::dialog::typed::share( \
                             {c}::dialog::typed::coerce_sync_act_arg::<{state_ty}, {arg_ty}, {step_path}, {mod_ident}::Sub, _>({handler}) \
                         ); \
                         move |mut __st: {state_ty}, __ev: {c}::dialog::types::ActionEvent, _ctx| {{ \
                             let __act = match __ev.arg.as_deref().and_then(<{arg_ty} as {c}::dialog::typed::ActionArg>::decode_action_arg) {{ \
                                 ::core::option::Option::Some(__arg) => {{ \
                                     let __nav: {nav_ty} = (__h)(&mut __st, __arg); \
                                     __nav.into_action(__st) \
                                 }} \
                                 ::core::option::Option::None => {c}::dialog::types::DialogAction::stay(__st), \
                             }}; \
                             ::std::boxed::Box::pin(async move {{ ::core::result::Result::Ok(__act) }}) \
                         }} \
                     }})"
                );
            }
            (false, None) => {
                let _ = write!(
                    chain,
                    ".on_click_raw({alit}, {{ \
                         let __h = {c}::dialog::typed::share({handler}); \
                         move |mut __st: {state_ty}, _ev, __ctx| {{ \
                             let __h = ::std::sync::Arc::clone(&__h); \
                             let __owned_ctx = __ctx.clone(); \
                             ::std::boxed::Box::pin(async move {{ \
                                 let __nav: {nav_ty} = (__h)(&mut __st, __owned_ctx).await?; \
                                 ::core::result::Result::Ok(__nav.into_action(__st)) \
                             }}) \
                         }} \
                     }})"
                );
            }
            (false, Some((_, arg_ty))) => {
                let _ = write!(
                    chain,
                    ".on_click_raw({alit}, {{ \
                         let __h = {c}::dialog::typed::share({handler}); \
                         move |mut __st: {state_ty}, __ev: {c}::dialog::types::ActionEvent, __ctx| {{ \
                             let __h = ::std::sync::Arc::clone(&__h); \
                             let __owned_ctx = __ctx.clone(); \
                             ::std::boxed::Box::pin(async move {{ \
                                 match __ev.arg.as_deref().and_then(<{arg_ty} as {c}::dialog::typed::ActionArg>::decode_action_arg) {{ \
                                     ::core::option::Option::Some(__arg) => {{ \
                                         let __nav: {nav_ty} = (__h)(&mut __st, __arg, __owned_ctx).await?; \
                                         ::core::result::Result::Ok(__nav.into_action(__st)) \
                                     }} \
                                     ::core::option::Option::None => ::core::result::Result::Ok( \
                                         {c}::dialog::types::DialogAction::stay(__st) \
                                     ), \
                                 }} \
                             }}) \
                         }} \
                     }})"
                );
            }
        }
    }

    // Text / Message handlers
    if let Some(th) = &w.on_text {
        match th {
            TextHandlerDecl::Sync(expr) => {
                let _ = write!(
                    chain,
                    ".on_text_sync({{ \
                         let __h = {c}::dialog::typed::coerce_sync_text::<{state_ty}, {step_path}, {mod_ident}::Sub, _>({expr}); \
                         move |mut __st: {state_ty}, __txt: ::std::string::String| {{ \
                             let __nav: {nav_ty} = (__h)(&mut __st, __txt); \
                             __nav.into_action(__st) \
                         }} \
                     }})"
                );
            }
            TextHandlerDecl::Async(expr) => {
                let _ = write!(
                    chain,
                    ".on_text({{ \
                         let __h = {c}::dialog::typed::share({expr}); \
                         move |mut __st: {state_ty}, __txt: ::std::string::String, __ctx| {{ \
                             let __h = ::std::sync::Arc::clone(&__h); \
                             let __owned_ctx = __ctx.clone(); \
                             ::std::boxed::Box::pin(async move {{ \
                                 let __nav: {nav_ty} = (__h)(&mut __st, __txt, __owned_ctx).await?; \
                                 ::core::result::Result::Ok(__nav.into_action(__st)) \
                             }}) \
                         }} \
                     }})"
                );
            }
        }
    }
    if let Some(msg_expr) = &w.on_message {
        let _ = write!(
            chain,
            ".on_message({{ \
                 let __h = {c}::dialog::typed::share({msg_expr}); \
                 move |mut __st: {state_ty}, __msg: {c}::dialog::types::MessageInput, __ctx| {{ \
                     let __h = ::std::sync::Arc::clone(&__h); \
                     let __owned_ctx = __ctx.clone(); \
                     ::std::boxed::Box::pin(async move {{ \
                         let __nav: {nav_ty} = (__h)(&mut __st, __msg, __owned_ctx).await?; \
                         ::core::result::Result::Ok(__nav.into_action(__st)) \
                     }}) \
                 }} \
             }})"
        );
    }

    let _ = write!(out, "__builder = __builder.window({win_ctor}{chain});");

    // Subdialog result hooks scoped to this window
    for sr in &w.sub_results {
        let sub_var = &sr.sub_variant;
        let sub_decl = header
            .subs
            .iter()
            .find(|s| &s.variant == sub_var)
            .expect("validated subdialog variant");
        let sp = &sub_decl.spec_path;
        let handler = &sr.handler;
        if sr.is_sync {
            let _ = write!(
                out,
                "__builder = __builder.on_sub_result_sync({step_path}::{var}, &__sub_{sub_var}, {{ \
                     let __h = {c}::dialog::typed::coerce_sync_sub::<{state_ty}, <{sp} as {c}::dialog::typed::DialogSpec>::Output, {step_path}, {mod_ident}::Sub, _>({handler}); \
                     move |mut __st: {state_ty}, __sub_state: <{sp} as {c}::dialog::typed::DialogSpec>::State| {{ \
                         match <{sp} as {c}::dialog::typed::DialogSpec>::into_output(__sub_state) {{ \
                             ::core::option::Option::Some(__out) => {{ \
                                 let __nav: {nav_ty} = (__h)(&mut __st, __out); \
                                 __nav.into_action(__st) \
                             }} \
                             ::core::option::Option::None => {c}::dialog::types::DialogAction::stay(__st), \
                         }} \
                     }} \
                 }});"
            );
        } else {
            let _ = write!(
                out,
                "__builder = __builder.on_sub_result({step_path}::{var}, &__sub_{sub_var}, {{ \
                     let __h = {c}::dialog::typed::share({handler}); \
                     move |mut __st: {state_ty}, __sub_state: <{sp} as {c}::dialog::typed::DialogSpec>::State, __ctx| {{ \
                         let __h = ::std::sync::Arc::clone(&__h); \
                         let __owned_ctx = __ctx.clone(); \
                         ::std::boxed::Box::pin(async move {{ \
                             match <{sp} as {c}::dialog::typed::DialogSpec>::into_output(__sub_state) {{ \
                                 ::core::option::Option::Some(__out) => {{ \
                                     let __nav: {nav_ty} = (__h)(&mut __st, __out, __owned_ctx).await?; \
                                     ::core::result::Result::Ok(__nav.into_action(__st)) \
                                 }} \
                                 ::core::option::Option::None => ::core::result::Result::Ok( \
                                     {c}::dialog::types::DialogAction::stay(__st) \
                                 ), \
                             }} \
                         }}) \
                     }} \
                 }});"
            );
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-pass codegen for declarative button rows and window chrome"
)]
fn emit_window_chrome(
    header: &DialogHeader,
    step_path: &str,
    w: &WindowItem,
    act_ty: &str,
) -> String {
    let c = &header.crate_path;
    let mod_ident = &header.mod_ident;
    let state_ty = &header.state_ty;
    let mut s = String::new();

    match &w.media {
        WindowMedia::None => {}
        WindowMedia::Static(expr) => {
            let _ = write!(s, "__ui.media({expr});");
        }
        WindowMedia::Dynamic(expr) => {
            let _ = write!(
                s,
                "__ui.media(({c}::dialog::typed::coerce_media_fn::<{state_ty}, _>({expr}))(__st));"
            );
        }
    }

    for row in &w.button_rows {
        let mut row_items = String::new();
        for btn in row {
            match btn {
                ButtonSpec::Goto {
                    label_key,
                    graph_label,
                    target,
                } => {
                    let llit = Literal::string(label_key);
                    let resolved = resolve_step_expr(step_path, target);
                    if let Some(gl) = graph_label {
                        let glit = Literal::string(gl);
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::goto_as(__rctx.t({llit}), {glit}, {resolved}),"
                        );
                    } else {
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::goto(__rctx.t({llit}), {resolved}),"
                        );
                    }
                }
                ButtonSpec::Sub {
                    label_key,
                    graph_label,
                    sub_variant,
                    ..
                } => {
                    let llit = Literal::string(label_key);
                    if let Some(gl) = graph_label {
                        let glit = Literal::string(gl);
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::sub_as(__rctx.t({llit}), {glit}, {mod_ident}::Sub::{sub_variant}),"
                        );
                    } else {
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::sub(__rctx.t({llit}), {mod_ident}::Sub::{sub_variant}),"
                        );
                    }
                }
                ButtonSpec::Action {
                    label_key,
                    act_expr,
                } => {
                    let llit = Literal::string(label_key);
                    let resolved = if act_expr.contains("::") {
                        act_expr.clone()
                    } else {
                        format!("{act_ty}::{act_expr}")
                    };
                    let _ = write!(
                        row_items,
                        "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::action(__rctx.t({llit}), {resolved}),"
                    );
                }
                ButtonSpec::Done {
                    label_key,
                    graph_label,
                } => {
                    let llit = Literal::string(label_key);
                    if let Some(gl) = graph_label {
                        let glit = Literal::string(gl);
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::done_as(__rctx.t({llit}), {glit}),"
                        );
                    } else {
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::done(__rctx.t({llit})),"
                        );
                    }
                }
                ButtonSpec::Back(custom) => {
                    if let Some(k) = custom {
                        let klit = Literal::string(k);
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::back(__rctx.t({klit})),"
                        );
                    } else {
                        let _ = write!(
                            row_items,
                            "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::back(__rctx.t(__back_key)),"
                        );
                    }
                }
                ButtonSpec::Noop(label_key) => {
                    let llit = Literal::string(label_key);
                    let _ = write!(
                        row_items,
                        "{c}::dialog::typed::TypedButton::<{step_path}, {act_ty}, {mod_ident}::Sub>::noop(__rctx.t({llit})),"
                    );
                }
            }
        }
        let _ = write!(s, "__ui.row([{row_items}]);");
    }

    match &w.back {
        BackSpec::Custom(k) => {
            let klit = Literal::string(k);
            let _ = write!(s, "__ui.btn_back_key({klit});");
        }
        BackSpec::Default => {
            let _ = write!(s, "__ui.btn_back();");
        }
        BackSpec::None => {}
    }

    s
}

#[expect(
    clippy::too_many_lines,
    reason = "dispatches all five typed widget codegen templates"
)]
fn emit_widget(header: &DialogHeader, step_path: &str, w: &WidgetDecl) -> String {
    let c = &header.crate_path;
    let state_ty = &header.state_ty;
    let api_ty = &header.api_ty;
    let env_ty = &header.env_ty;
    let err_ty = &header.err_ty;
    let mod_ident = &header.mod_ident;

    match w {
        WidgetDecl::Counter {
            id,
            min,
            max,
            step,
            field,
            ..
        } => {
            let wlit = Literal::string(id);
            format!(
                "{c}::dialog::typed::counter_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, _, _, _>( \
                     {wlit}, {min}, {max}, {step}, \
                     |__st: &{state_ty}| &__st.{field}, \
                     |__st: &mut {state_ty}| &mut __st.{field}, \
                 )"
            )
        }
        WidgetDecl::Radio {
            id, items, field, ..
        } => {
            let wlit = Literal::string(id);
            match items {
                Some(items_expr) => format!(
                    "{c}::dialog::typed::radio_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, _, _, _, _>( \
                         {wlit}, \
                         {c}::dialog::typed::coerce_items::<{state_ty}, _>({items_expr}), \
                         |__st: &{state_ty}| &__st.{field}, \
                         |__st: &mut {state_ty}| &mut __st.{field}, \
                     )"
                ),
                None => format!(
                    "{c}::dialog::typed::radio_choice_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, _, _, _>( \
                         {wlit}, \
                         |__st: &{state_ty}| &__st.{field}, \
                         |__st: &mut {state_ty}| &mut __st.{field}, \
                     )"
                ),
            }
        }
        WidgetDecl::MultiSelect {
            id,
            min,
            max,
            items,
            field,
            next,
            ..
        } => {
            let wlit = Literal::string(id);
            let resolved = resolve_step_expr(step_path, next);
            format!(
                "{c}::dialog::typed::multiselect_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, _, _, _, _>( \
                     {wlit}, \
                     {c}::dialog::typed::coerce_items::<{state_ty}, _>({items}), \
                     {min}, {max}, \
                     {resolved}, \
                     |__st: &{state_ty}| &__st.{field}, \
                     |__st: &mut {state_ty}| &mut __st.{field}, \
                 )"
            )
        }
        WidgetDecl::PagedSelect {
            id,
            page,
            cols,
            items,
            items_is_ctx,
            outcome,
            ..
        } => {
            let wlit = Literal::string(id);
            match (items_is_ctx, outcome) {
                (false, PickOutcome::BindNext { field, next }) => {
                    let resolved = resolve_step_expr(step_path, next);
                    format!(
                        "{c}::dialog::typed::paged_select_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, _, _, _>( \
                             {wlit}, \
                             {c}::dialog::typed::coerce_items::<{state_ty}, _>({items}), \
                             {page}, {cols}, \
                             {resolved}, \
                             |__st: &mut {state_ty}| &mut __st.{field}, \
                         )"
                    )
                }
                (false, PickOutcome::OnPick(handler)) => {
                    format!(
                        "{c}::dialog::typed::paged_select_nav::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, {mod_ident}::Sub, _, _>( \
                             {wlit}, \
                             {c}::dialog::typed::coerce_items::<{state_ty}, _>({items}), \
                             {page}, {cols}, \
                             {handler}, \
                         )"
                    )
                }
                (true, PickOutcome::BindNext { field, next }) => {
                    let resolved = resolve_step_expr(step_path, next);
                    format!(
                        "{c}::dialog::typed::paged_select_ctx_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, _, _, _>( \
                             {wlit}, \
                             {c}::dialog::typed::coerce_items_ctx::<{state_ty}, {api_ty}, {env_ty}, _>({items}), \
                             {page}, {cols}, \
                             {resolved}, \
                             |__st: &mut {state_ty}| &mut __st.{field}, \
                         )"
                    )
                }
                (true, PickOutcome::OnPick(handler)) => {
                    format!(
                        "{c}::dialog::typed::paged_select_ctx_nav::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, {mod_ident}::Sub, _, _>( \
                             {wlit}, \
                             {c}::dialog::typed::coerce_items_ctx::<{state_ty}, {api_ty}, {env_ty}, _>({items}), \
                             {page}, {cols}, \
                             {handler}, \
                         )"
                    )
                }
            }
        }
        WidgetDecl::Select {
            id,
            cols,
            items,
            outcome,
            ..
        } => {
            let wlit = Literal::string(id);
            match outcome {
                PickOutcome::BindNext { field, next } => {
                    let resolved = resolve_step_expr(step_path, next);
                    format!(
                        "{c}::dialog::typed::select_bound::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, _, _, _>( \
                             {wlit}, \
                             {c}::dialog::typed::coerce_items::<{state_ty}, _>({items}), \
                             {cols}, \
                             {resolved}, \
                             |__st: &mut {state_ty}| &mut __st.{field}, \
                         )"
                    )
                }
                PickOutcome::OnPick(handler) => {
                    format!(
                        "{c}::dialog::typed::select_nav::<{state_ty}, {api_ty}, {env_ty}, {err_ty}, {step_path}, {mod_ident}::Sub, _, _>( \
                             {wlit}, \
                             {c}::dialog::typed::coerce_items::<{state_ty}, _>({items}), \
                             {cols}, \
                             {handler}, \
                         )"
                    )
                }
            }
        }
    }
}
