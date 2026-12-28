//! Implementation of `#[derive(DialogForm)]`.

use std::collections::BTreeSet;
use std::fmt::Write;

use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

const TELEGRAM_MAX_CALLBACK_DATA_BYTES: usize = 64;
const CALLBACK_FRAMING_BYTES: usize = 10; // "dlg:" (4) + ":" (1) + "@zzz" (4) + ":" (1)
const BACK_ACTION_BYTES: usize = 6; // "n:back"

struct ConfirmConfig {
    step_wire: String,
    step_span: Span,
    btn_key: String,
    action_id: String,
}

struct FormOptions {
    id: String,
    id_span: Span,
    env: Option<String>,
    back_key: Option<String>,
    back_on_first: bool,
    confirm: Option<ConfirmConfig>,
    ttl_ms: Option<String>,
    show_mode: Option<String>,
    draft_name: Option<String>,
    step_name: Option<String>,
    crate_path: String,
}

enum FieldKind {
    Init(String),
    DefaultInit,
    Step {
        wire_name: String,
        wire_span: Span,
        ask_key: String,
        args: Vec<(String, Span)>,
        err_key: String,
        parse_expr: Option<String>,
    },
}

struct FormField {
    ident: String,
    variant_name: String,
    ty: String,
    vis: String,
    kind: FieldKind,
}

pub(crate) fn expand_dialog_form(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let options = parse_form_options(&mut tokens)?;
    let vis = parse_visibility(&mut tokens);

    let kind = tokens.next();
    if !is_ident(kind.as_ref(), "struct") {
        return Err((
            kind.as_ref().map_or_else(Span::call_site, TokenTree::span),
            "DialogForm can only be derived for a struct with named fields",
        ));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((Span::call_site(), "expected a DialogForm struct name"));
    };
    let body = match tokens.next() {
        Some(TokenTree::Group(body)) if body.delimiter() == Delimiter::Brace => body,
        _ => {
            return Err((
                name.span(),
                "DialogForm requires a non-generic struct with named fields",
            ));
        }
    };

    let fields = parse_form_fields(&body)?;
    validate_form(&options, &fields, name.span())?;

    render_dialog_form(&options, &vis, &name.to_string(), &fields, name.span())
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

fn collect_until_comma(tokens: &mut Tokens) -> String {
    let mut out = TokenStream::new();
    let mut angle_depth = 0_usize;
    let mut prev_minus = false;
    while let Some(tok) = tokens.peek() {
        if angle_depth == 0 && matches!(tok, TokenTree::Punct(p) if p.as_char() == ',') {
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

fn expect_eq(tokens: &mut Tokens, err: Error) -> Result<(), Error> {
    if matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
        Ok(())
    } else {
        Err(err)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "flat #[form(...)] attribute keyword dispatch table"
)]
fn parse_form_options(tokens: &mut Tokens) -> Result<FormOptions, Error> {
    let mut id: Option<(String, Span)> = None;
    let mut env: Option<String> = None;
    let mut back_key: Option<String> = None;
    let mut back_on_first = false;
    let mut confirm: Option<ConfirmConfig> = None;
    let mut ttl_ms: Option<String> = None;
    let mut show_mode: Option<String> = None;
    let mut draft_name: Option<String> = None;
    let mut step_name: Option<String> = None;
    let mut crate_path: Option<String> = None;

    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "form") {
            continue;
        }
        let invalid = (
            attr.span(),
            "expected #[form(id = \"...\", [env = Type,] [back = \"...\",] [back_on_first,] [confirm(step = \"...\", btn = \"...\"),] ...)]",
        );
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err(invalid);
        };
        if group.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
            return Err(invalid);
        }
        let mut items = group.stream().into_iter().peekable();
        if items.peek().is_none() {
            return Err(invalid);
        }
        while let Some(key) = items.next() {
            if is_ident(Some(&key), "id") {
                expect_eq(&mut items, invalid)?;
                let Some(val) = items.next() else {
                    return Err(invalid);
                };
                let parsed = parse_string_literal(&val)?;
                if id.replace((parsed, val.span())).is_some() {
                    return Err((key.span(), "duplicate `id` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "env") {
                expect_eq(&mut items, invalid)?;
                let ty = collect_until_comma(&mut items);
                if ty.is_empty() {
                    return Err(invalid);
                }
                if env.replace(ty).is_some() {
                    return Err((key.span(), "duplicate `env` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "back") {
                expect_eq(&mut items, invalid)?;
                let Some(val) = items.next() else {
                    return Err(invalid);
                };
                let parsed = parse_string_literal(&val)?;
                if back_key.replace(parsed).is_some() {
                    return Err((key.span(), "duplicate `back` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "back_on_first") {
                back_on_first = true;
            } else if is_ident(Some(&key), "confirm") {
                let Some(TokenTree::Group(cfg)) = items.next() else {
                    return Err((
                        key.span(),
                        "expected `confirm(step = \"...\", btn = \"...\" [, action = \"...\"])`",
                    ));
                };
                if cfg.delimiter() != Delimiter::Parenthesis {
                    return Err((
                        cfg.span(),
                        "expected `confirm(step = \"...\", btn = \"...\" [, action = \"...\"])`",
                    ));
                }
                let parsed = parse_confirm_config(&cfg)?;
                if confirm.replace(parsed).is_some() {
                    return Err((key.span(), "duplicate `confirm(...)` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "ttl_ms") {
                expect_eq(&mut items, invalid)?;
                let expr = collect_until_comma(&mut items);
                if expr.is_empty() {
                    return Err(invalid);
                }
                if ttl_ms.replace(expr).is_some() {
                    return Err((key.span(), "duplicate `ttl_ms` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "show_mode") {
                expect_eq(&mut items, invalid)?;
                let expr = collect_until_comma(&mut items);
                if expr.is_empty() {
                    return Err(invalid);
                }
                if show_mode.replace(expr).is_some() {
                    return Err((key.span(), "duplicate `show_mode` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "draft") {
                expect_eq(&mut items, invalid)?;
                let Some(TokenTree::Ident(ident)) = items.next() else {
                    return Err(invalid);
                };
                if draft_name.replace(ident.to_string()).is_some() {
                    return Err((key.span(), "duplicate `draft` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "step_enum") {
                expect_eq(&mut items, invalid)?;
                let Some(TokenTree::Ident(ident)) = items.next() else {
                    return Err(invalid);
                };
                if step_name.replace(ident.to_string()).is_some() {
                    return Err((key.span(), "duplicate `step_enum` in #[form(...)]"));
                }
            } else if is_ident(Some(&key), "crate") {
                expect_eq(&mut items, invalid)?;
                let path = collect_until_comma(&mut items);
                if path.is_empty() {
                    return Err(invalid);
                }
                if crate_path.replace(path).is_some() {
                    return Err((key.span(), "duplicate `crate` in #[form(...)]"));
                }
            } else {
                return Err(invalid);
            }

            if let Some(sep) = items.next()
                && !matches!(sep, TokenTree::Punct(p) if p.as_char() == ',')
            {
                return Err(invalid);
            }
        }
    }

    let Some((id, id_span)) = id else {
        return Err((
            Span::call_site(),
            "DialogForm requires #[form(id = \"...\")] on the struct",
        ));
    };

    Ok(FormOptions {
        id,
        id_span,
        env,
        back_key,
        back_on_first,
        confirm,
        ttl_ms,
        show_mode,
        draft_name,
        step_name,
        crate_path: crate_path.unwrap_or_else(|| "::relega_flow".into()),
    })
}

fn parse_confirm_config(group: &Group) -> Result<ConfirmConfig, Error> {
    let invalid = (
        group.span(),
        "expected `confirm(step = \"...\", btn = \"...\" [, action = \"...\"])`",
    );
    let mut items = group.stream().into_iter().peekable();
    let mut step: Option<(String, Span)> = None;
    let mut btn: Option<String> = None;
    let mut action: Option<String> = None;

    while let Some(key) = items.next() {
        expect_eq(&mut items, invalid)?;
        let Some(val) = items.next() else {
            return Err(invalid);
        };
        let parsed = parse_string_literal(&val)?;
        if is_ident(Some(&key), "step") {
            if step.replace((parsed, val.span())).is_some() {
                return Err((key.span(), "duplicate `step` in confirm(...)"));
            }
        } else if is_ident(Some(&key), "btn") || is_ident(Some(&key), "button") {
            if btn.replace(parsed).is_some() {
                return Err((key.span(), "duplicate `btn` in confirm(...)"));
            }
        } else if is_ident(Some(&key), "action") {
            if action.replace(parsed).is_some() {
                return Err((key.span(), "duplicate `action` in confirm(...)"));
            }
        } else {
            return Err(invalid);
        }

        if let Some(sep) = items.next()
            && !matches!(sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err(invalid);
        }
    }

    let Some((step_wire, step_span)) = step else {
        return Err((group.span(), "confirm(...) requires `step = \"...\"`"));
    };
    let Some(btn_key) = btn else {
        return Err((group.span(), "confirm(...) requires `btn = \"...\"`"));
    };
    let action_id = action.unwrap_or_else(|| String::from("confirm"));
    Ok(ConfirmConfig {
        step_wire,
        step_span,
        btn_key,
        action_id,
    })
}

fn parse_form_fields(body: &Group) -> Result<Vec<FormField>, Error> {
    let mut fields = Vec::new();
    let mut items = body.stream().into_iter().peekable();
    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let vis = parse_visibility(&mut items);
        let Some(TokenTree::Ident(ident)) = items.next() else {
            return Err((body.span(), "expected a named field in DialogForm struct"));
        };
        if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return Err((ident.span(), "expected `:` after field name"));
        }
        let ty = collect_until_comma(&mut items);
        if ty.is_empty() {
            return Err((ident.span(), "expected field type"));
        }
        if let Some(sep) = items.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((sep.span(), "expected `,` after field"));
        }

        let kind = parse_field_kind(&attrs, ident.span())?;
        let ident_str = ident.to_string();
        let variant_name = snake_to_pascal(ident_str.trim_start_matches("r#"));
        fields.push(FormField {
            ident: ident_str,
            variant_name,
            ty,
            vis,
            kind,
        });
    }
    Ok(fields)
}

#[expect(
    clippy::too_many_lines,
    reason = "flat #[step(...)] / #[form(...)] field attribute parser"
)]
fn parse_field_kind(attrs: &[Group], field_span: Span) -> Result<FieldKind, Error> {
    let mut found: Option<FieldKind> = None;
    for attr in attrs {
        let mut args = attr.stream().into_iter();
        let Some(head) = args.next() else {
            continue;
        };
        if is_ident(Some(&head), "form") {
            let invalid = (
                attr.span(),
                "expected #[form(init = |ctx| ...)] or #[form(default)] on non-step field",
            );
            let Some(TokenTree::Group(group)) = args.next() else {
                return Err(invalid);
            };
            if group.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
                return Err(invalid);
            }
            let mut inner = group.stream().into_iter().peekable();
            let Some(key) = inner.next() else {
                return Err(invalid);
            };
            let kind = if is_ident(Some(&key), "default") {
                if inner.next().is_some() {
                    return Err(invalid);
                }
                FieldKind::DefaultInit
            } else if is_ident(Some(&key), "init") {
                expect_eq(&mut inner, invalid)?;
                let expr: TokenStream = inner.collect();
                if expr.is_empty() {
                    return Err(invalid);
                }
                FieldKind::Init(expr.to_string())
            } else {
                return Err(invalid);
            };
            if found.replace(kind).is_some() {
                return Err((
                    attr.span(),
                    "field cannot combine multiple #[step]/#[form] attributes",
                ));
            }
        } else if is_ident(Some(&head), "step") {
            let invalid = (
                attr.span(),
                "expected #[step(\"wire\", ask = \"...\", err = \"...\" [, parse = fn] [, args(f1, ...)])]",
            );
            let Some(TokenTree::Group(group)) = args.next() else {
                return Err(invalid);
            };
            if group.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
                return Err(invalid);
            }
            let mut inner = group.stream().into_iter().peekable();
            let Some(wire_tok) = inner.next() else {
                return Err(invalid);
            };
            let wire_name = parse_string_literal(&wire_tok)?;
            let wire_span = wire_tok.span();
            let mut ask_key: Option<String> = None;
            let mut err_key: Option<String> = None;
            let mut parse_expr: Option<String> = None;
            let mut step_args: Vec<(String, Span)> = Vec::new();

            while let Some(sep) = inner.next() {
                if !matches!(sep, TokenTree::Punct(p) if p.as_char() == ',') {
                    return Err(invalid);
                }
                if inner.peek().is_none() {
                    break;
                }
                let Some(key) = inner.next() else {
                    return Err(invalid);
                };
                if is_ident(Some(&key), "ask") {
                    expect_eq(&mut inner, invalid)?;
                    let Some(val) = inner.next() else {
                        return Err(invalid);
                    };
                    let parsed = parse_string_literal(&val)?;
                    if ask_key.replace(parsed).is_some() {
                        return Err((key.span(), "duplicate `ask` in #[step(...)]"));
                    }
                } else if is_ident(Some(&key), "err") || is_ident(Some(&key), "error") {
                    expect_eq(&mut inner, invalid)?;
                    let Some(val) = inner.next() else {
                        return Err(invalid);
                    };
                    let parsed = parse_string_literal(&val)?;
                    if err_key.replace(parsed).is_some() {
                        return Err((key.span(), "duplicate `err` in #[step(...)]"));
                    }
                } else if is_ident(Some(&key), "parse") {
                    expect_eq(&mut inner, invalid)?;
                    let expr = collect_until_comma(&mut inner);
                    if expr.is_empty() {
                        return Err(invalid);
                    }
                    if parse_expr.replace(expr).is_some() {
                        return Err((key.span(), "duplicate `parse` in #[step(...)]"));
                    }
                } else if is_ident(Some(&key), "args") {
                    let Some(TokenTree::Group(arg_group)) = inner.next() else {
                        return Err((key.span(), "expected `args(field1, field2, ...)`"));
                    };
                    if arg_group.delimiter() != Delimiter::Parenthesis {
                        return Err((arg_group.span(), "expected `args(field1, field2, ...)`"));
                    }
                    let mut a_iter = arg_group.stream().into_iter().peekable();
                    while let Some(tok) = a_iter.next() {
                        let TokenTree::Ident(arg_id) = tok else {
                            return Err((
                                tok.span(),
                                "expected earlier field identifier in `args(...)`",
                            ));
                        };
                        step_args.push((arg_id.to_string(), arg_id.span()));
                        if let Some(comma) = a_iter.next()
                            && !matches!(&comma, TokenTree::Punct(p) if p.as_char() == ',')
                        {
                            return Err((comma.span(), "expected `,` in `args(...)`"));
                        }
                    }
                } else {
                    return Err(invalid);
                }
            }

            let Some(ask_key) = ask_key else {
                return Err((attr.span(), "#[step(...)] requires `ask = \"...\"`"));
            };
            let Some(err_key) = err_key else {
                return Err((attr.span(), "#[step(...)] requires `err = \"...\"`"));
            };
            if found
                .replace(FieldKind::Step {
                    wire_name,
                    wire_span,
                    ask_key,
                    args: step_args,
                    err_key,
                    parse_expr,
                })
                .is_some()
            {
                return Err((
                    attr.span(),
                    "field cannot combine multiple #[step]/#[form] attributes",
                ));
            }
        }
    }

    found.ok_or((
        field_span,
        "every DialogForm field must carry either #[step(\"wire\", ...)] or #[form(init = ... | default)]",
    ))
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
            "confirm action id must be non-empty, not `w`/`n`, and contain no `:`, `@`, or NUL",
        ));
    }
    Ok(())
}

fn validate_form(
    options: &FormOptions,
    fields: &[FormField],
    struct_span: Span,
) -> Result<(), Error> {
    check_strict_id(
        &options.id,
        options.id_span,
        "#[form(id = \"...\")] must be non-empty and must not contain `:`, `.`, `@`, or NUL",
    )?;

    let mut seen_wires = BTreeSet::new();
    let mut seen_variants = BTreeSet::new();
    let mut earlier_fields: BTreeSet<String> = BTreeSet::new();
    let mut step_count = 0_usize;

    for field in fields {
        match &field.kind {
            FieldKind::Init(_) | FieldKind::DefaultInit => {
                earlier_fields.insert(field.ident.clone());
            }
            FieldKind::Step {
                wire_name,
                wire_span,
                args,
                ..
            } => {
                step_count += 1;
                check_strict_id(
                    wire_name,
                    *wire_span,
                    "#[step(\"...\")] wire name must be non-empty and must not contain `:`, `.`, `@`, or NUL",
                )?;
                if !seen_wires.insert(wire_name.clone()) {
                    return Err((
                        *wire_span,
                        "duplicate #[step(\"...\")] wire name in DialogForm",
                    ));
                }
                if !seen_variants.insert(field.variant_name.clone()) {
                    return Err((
                        *wire_span,
                        "two DialogForm fields map to the same Step enum variant name",
                    ));
                }
                let max_bytes =
                    CALLBACK_FRAMING_BYTES + options.id.len() + wire_name.len() + BACK_ACTION_BYTES;
                if max_bytes > TELEGRAM_MAX_CALLBACK_DATA_BYTES {
                    return Err((
                        *wire_span,
                        "step callback_data exceeds Telegram's 64-byte limit (including @zzz headroom and n:back)",
                    ));
                }
                for (arg_name, arg_span) in args {
                    if !earlier_fields.contains(arg_name) {
                        return Err((
                            *arg_span,
                            "step `args(...)` may only reference fields declared earlier in the form",
                        ));
                    }
                }
                earlier_fields.insert(field.ident.clone());
            }
        }
    }

    if step_count == 0 {
        return Err((
            struct_span,
            "DialogForm requires at least one #[step(\"...\")] field",
        ));
    }

    if let Some(confirm) = &options.confirm {
        check_strict_id(
            &confirm.step_wire,
            confirm.step_span,
            "confirm(step = \"...\") wire name must be non-empty and must not contain `:`, `.`, `@`, or NUL",
        )?;
        check_action_id(&confirm.action_id, confirm.step_span)?;
        if !seen_wires.insert(confirm.step_wire.clone()) {
            return Err((
                confirm.step_span,
                "confirm step wire name collides with a #[step(\"...\")] field",
            ));
        }
        if !seen_variants.insert(String::from("Confirm")) {
            return Err((
                confirm.step_span,
                "confirm step collides with a field named `confirm`",
            ));
        }
        let max_action = BACK_ACTION_BYTES.max(confirm.action_id.len());
        let max_bytes =
            CALLBACK_FRAMING_BYTES + options.id.len() + confirm.step_wire.len() + max_action;
        if max_bytes > TELEGRAM_MAX_CALLBACK_DATA_BYTES {
            return Err((
                confirm.step_span,
                "confirm callback_data exceeds Telegram's 64-byte limit (including @zzz headroom)",
            ));
        }
    }

    Ok(())
}

fn snake_to_pascal(s: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in s.chars() {
        if ch == '_' {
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
        String::from("Step")
    } else {
        out
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-pass codegen template for Step, Draft, DialogSpec, and typestate builder"
)]
fn render_dialog_form(
    options: &FormOptions,
    vis: &str,
    name: &str,
    fields: &[FormField],
    span: Span,
) -> Result<TokenStream, Error> {
    let crate_path = &options.crate_path;
    let step_enum = options
        .step_name
        .clone()
        .unwrap_or_else(|| format!("{name}Step"));
    let draft_struct = options
        .draft_name
        .clone()
        .unwrap_or_else(|| format!("{name}Draft"));
    let builder_struct = format!("{name}DialogBuilder");
    let id_lit = Literal::string(&options.id);

    let step_fields: Vec<&FormField> = fields
        .iter()
        .filter(|f| matches!(f.kind, FieldKind::Step { .. }))
        .collect();
    let has_init_closures = fields.iter().any(|f| matches!(f.kind, FieldKind::Init(_)));

    // 1. Step enum + FlowStep impl + wire_name_const
    let mut step_variants = String::new();
    let mut all_steps = String::new();
    let mut wire_names_list = String::new();
    let mut to_wire_arms = String::new();
    let mut from_wire_arms = String::new();
    let mut max_window_action_bytes = 0_usize;

    for f in &step_fields {
        if let FieldKind::Step { wire_name, .. } = &f.kind {
            let wlit = Literal::string(wire_name);
            let var = &f.variant_name;
            let _ = write!(
                step_variants,
                "#[doc = \"Prompt step for `{name}::{ident}`.\"] {var},",
                ident = f.ident
            );
            let _ = write!(all_steps, "Self::{var},");
            let _ = write!(wire_names_list, "{wlit},");
            let _ = write!(to_wire_arms, "Self::{var} => {wlit},");
            let _ = write!(
                from_wire_arms,
                "{wlit} => ::core::option::Option::Some(Self::{var}),"
            );
            max_window_action_bytes =
                max_window_action_bytes.max(wire_name.len() + BACK_ACTION_BYTES);
        }
    }
    if let Some(confirm) = &options.confirm {
        let wlit = Literal::string(&confirm.step_wire);
        let _ = write!(
            step_variants,
            "#[doc = \"Confirmation step for `{name}`.\"] Confirm,"
        );
        let _ = write!(all_steps, "Self::Confirm,");
        let _ = write!(wire_names_list, "{wlit},");
        let _ = write!(to_wire_arms, "Self::Confirm => {wlit},");
        let _ = write!(
            from_wire_arms,
            "{wlit} => ::core::option::Option::Some(Self::Confirm),"
        );
        let confirm_act_len = BACK_ACTION_BYTES.max(confirm.action_id.len());
        max_window_action_bytes =
            max_window_action_bytes.max(confirm.step_wire.len() + confirm_act_len);
    }

    let finish_ret_d = if let Some(env_ty) = &options.env {
        env_ty.as_str()
    } else {
        "D"
    };

    // 2. Draft struct + conversion helpers
    let mut draft_fields_def = String::new();
    let mut draft_init_fields = String::new();
    let mut try_complete_fields = String::new();
    let mut into_complete_fields = String::new();
    let mut from_complete_fields = String::new();

    for f in fields {
        let ident = &f.ident;
        let ty = &f.ty;
        let fvis = &f.vis;
        match &f.kind {
            FieldKind::Init(expr) => {
                let _ = write!(
                    draft_fields_def,
                    "#[doc = \"Initialized metadata field `{ident}`.\"] {fvis} {ident}: {ty},"
                );
                let _ = write!(
                    draft_init_fields,
                    "{ident}: ({crate_path}::dialog::typed::coerce_init::<{ty}, A, {finish_ret_d}, _>({expr}))(__ctx),"
                );
                let _ = write!(
                    try_complete_fields,
                    "{ident}: ::core::clone::Clone::clone(&self.{ident}),"
                );
                let _ = write!(into_complete_fields, "{ident}: self.{ident},");
                let _ = write!(from_complete_fields, "{ident}: value.{ident},");
            }
            FieldKind::DefaultInit => {
                let _ = write!(
                    draft_fields_def,
                    "#[doc = \"Default metadata field `{ident}`.\"] {fvis} {ident}: {ty},"
                );
                let _ = write!(
                    draft_init_fields,
                    "{ident}: ::core::default::Default::default(),"
                );
                let _ = write!(
                    try_complete_fields,
                    "{ident}: ::core::clone::Clone::clone(&self.{ident}),"
                );
                let _ = write!(into_complete_fields, "{ident}: self.{ident},");
                let _ = write!(from_complete_fields, "{ident}: value.{ident},");
            }
            FieldKind::Step { .. } => {
                let var = &f.variant_name;
                let _ = write!(
                    draft_fields_def,
                    "#[doc = \"Pending form value for `{ident}`.\"] {fvis} {ident}: ::core::option::Option<{ty}>,"
                );
                let _ = write!(draft_init_fields, "{ident}: ::core::option::Option::None,");
                let _ = write!(
                    try_complete_fields,
                    "{ident}: ::core::clone::Clone::clone(self.{ident}.as_ref().ok_or({step_enum}::{var})?),"
                );
                let _ = write!(
                    into_complete_fields,
                    "{ident}: self.{ident}.ok_or({step_enum}::{var})?,"
                );
                let _ = write!(
                    from_complete_fields,
                    "{ident}: ::core::option::Option::Some(value.{ident}),"
                );
            }
        }
    }

    let draft_default_derive = if has_init_closures { "" } else { ", Default" };

    // 3. Per-step pure render arms (`render_step_with_back`)
    let mut render_step_arms = String::new();
    for (idx, f) in step_fields.iter().enumerate() {
        let FieldKind::Step { ask_key, args, .. } = &f.kind else {
            continue;
        };
        let var = &f.variant_name;
        let ask_lit = Literal::string(ask_key);
        let show_back = idx > 0 || options.back_on_first;
        let buttons_expr = if show_back {
            "::std::vec![::std::vec![__dialog_btn_back(__rctx, __back_key)]]"
        } else {
            "::std::vec::Vec::new()"
        };

        let text_expr = if args.is_empty() {
            format!("__rctx.prompt_text({ask_lit})")
        } else {
            let mut bindings = String::new();
            let mut pairs = String::new();
            for (arg_idx, (arg_name, _)) in args.iter().enumerate() {
                let arg_lit = Literal::string(arg_name);
                let _ = write!(
                    bindings,
                    "let __arg_{arg_idx} = {{ \
                         use {crate_path}::dialog::typed::FormatDisplayArg as _; \
                         (&{crate_path}::dialog::typed::DisplayArgWrap(&__draft.{arg_name})).format_template_arg() \
                     }};"
                );
                let _ = write!(pairs, "({arg_lit}, __arg_{arg_idx}.as_str()),");
            }
            format!("{{ {bindings} __rctx.prompt_text_args({ask_lit}, &[{pairs}]) }}")
        };

        let _ = write!(
            render_step_arms,
            "{step_enum}::{var} => {{ \
                 let __text = {text_expr}; \
                 {crate_path}::dialog::types::RenderedWindow::new( \
                     {crate_path}::dialog::typed::render_into_rich_text(__text), \
                     {buttons_expr}, \
                 ) \
             }},"
        );
    }
    if options.confirm.is_some() {
        let _ = write!(
            render_step_arms,
            "{step_enum}::Confirm => {crate_path}::dialog::types::RenderedWindow::new( \
                 {crate_path}::dialog::typed::render_into_rich_text(\"\"), \
                 ::std::vec![::std::vec![__dialog_btn_back(__rctx, __back_key)]], \
             ),"
        );
    }

    // 4. Window construction inside `finish()`
    let first_variant = &step_fields[0].variant_name;
    let back_key_expr = match &options.back_key {
        Some(k) => Literal::string(k).to_string(),
        None => format!("<D as {crate_path}::dialog::typed::DialogEnv>::BACK_KEY"),
    };

    let mut add_windows = String::new();
    for (idx, f) in step_fields.iter().enumerate() {
        let FieldKind::Step {
            err_key,
            parse_expr,
            ..
        } = &f.kind
        else {
            continue;
        };
        let var = &f.variant_name;
        let ident = &f.ident;
        let ty = &f.ty;
        let err_lit = Literal::string(err_key);

        let parse_stmt = match parse_expr {
            Some(expr) => {
                format!("let __parsed: ::core::option::Option<{ty}> = ({expr})(&__text);")
            }
            None => format!(
                "let __parsed: ::core::option::Option<{ty}> = <{ty} as {crate_path}::dialog::typed::DialogInput>::parse_dialog_input(&__text);"
            ),
        };

        let next_action = if let Some(next_field) = step_fields.get(idx + 1) {
            let next_var = &next_field.variant_name;
            format!(
                "{crate_path}::dialog::types::DialogAction::goto({step_enum}::{next_var}, __st)"
            )
        } else if options.confirm.is_some() {
            format!("{crate_path}::dialog::types::DialogAction::goto({step_enum}::Confirm, __st)")
        } else {
            format!("{crate_path}::dialog::types::DialogAction::done(__st)")
        };

        let _ = write!(
            add_windows,
            "__builder = __builder.window( \
                 {crate_path}::dialog::Window::view( \
                     {step_enum}::{var}, \
                     move |__draft: &{draft_struct}, __rctx: &{crate_path}::dialog::types::RenderCtx<'_>| {{ \
                         {name}::render_step_with_back({step_enum}::{var}, __draft, __rctx, __back_key) \
                     }}, \
                 ) \
                 .on_text_sync(move |mut __st: {draft_struct}, __text: ::std::string::String| {{ \
                     {parse_stmt} \
                     match __parsed {{ \
                         ::core::option::Option::Some(__val) => {{ \
                             __st.{ident} = ::core::option::Option::Some(__val); \
                             {next_action} \
                         }} \
                         ::core::option::Option::None => {{ \
                             {crate_path}::dialog::types::DialogAction::reject(__st, {err_lit}) \
                         }} \
                     }} \
                 }}) \
             );"
        );
    }

    if let Some(confirm) = &options.confirm {
        let act_lit = Literal::string(&confirm.action_id);
        let _ = write!(
            add_windows,
            "let __confirm_view = self.confirm_view.expect(\"typestate guarantees confirm view\"); \
             let __on_confirm = self.on_confirm.expect(\"typestate guarantees confirm handler\"); \
             __builder = __builder.window( \
                 {crate_path}::dialog::Window::view( \
                     {step_enum}::Confirm, \
                     move |__draft: &{draft_struct}, __rctx: &{crate_path}::dialog::types::RenderCtx<'_>| {{ \
                         match __draft.try_complete() {{ \
                             ::core::result::Result::Ok(__complete) => (__confirm_view)(&__complete, __rctx), \
                             ::core::result::Result::Err(__missing) => {{ \
                                 {name}::render_step_with_back(__missing, __draft, __rctx, __back_key) \
                             }} \
                         }} \
                     }}, \
                 ) \
                 .on_click_raw({act_lit}, move |__draft: {draft_struct}, _ev, __ctx| {{ \
                     let __on_confirm = ::std::sync::Arc::clone(&__on_confirm); \
                     let __ctx = __ctx.clone(); \
                     ::std::boxed::Box::pin(async move {{ \
                         match __draft.try_complete() {{ \
                             ::core::result::Result::Ok(__complete) => {{ \
                                 match (__on_confirm)(__complete, &__ctx).await? {{ \
                                     {crate_path}::dialog::typed::ConfirmOutcome::Done => {{ \
                                         ::core::result::Result::Ok( \
                                             {crate_path}::dialog::types::DialogAction::done(__draft) \
                                         ) \
                                     }} \
                                     {crate_path}::dialog::typed::ConfirmOutcome::Reject(__err) => {{ \
                                         ::core::result::Result::Ok( \
                                             {crate_path}::dialog::types::DialogAction::reject(__draft, __err) \
                                         ) \
                                     }} \
                                 }} \
                             }} \
                             ::core::result::Result::Err(__missing) => {{ \
                                 ::core::result::Result::Ok( \
                                     {crate_path}::dialog::types::DialogAction::goto(__missing, __draft) \
                                 ) \
                             }} \
                         }} \
                     }}) \
                 }}) \
             );"
        );
    }

    let default_ttl = match &options.ttl_ms {
        Some(expr) => format!("::core::option::Option::Some({expr})"),
        None => "::core::option::Option::None".into(),
    };
    let default_show_mode = match &options.show_mode {
        Some(expr) => format!("::core::option::Option::Some({expr})"),
        None => "::core::option::Option::None".into(),
    };

    let (dialog_fn_sig, dialog_env_ty) = match &options.env {
        Some(env_ty) => (
            format!(
                "{vis} fn dialog<A, E>() -> {builder_struct}<{init_stage}, A, {env_ty}, E> \
                 where \
                     A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static, \
                     E: ::core::marker::Send + 'static",
                init_stage = if options.confirm.is_some() {
                    format!("{crate_path}::dialog::typed::NeedsConfirmView")
                } else {
                    format!("{crate_path}::dialog::typed::FormReady")
                }
            ),
            env_ty.clone(),
        ),
        None => (
            format!(
                "{vis} fn dialog<A, D, E>() -> {builder_struct}<{init_stage}, A, D, E> \
                 where \
                     A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static, \
                     D: {crate_path}::dialog::typed::DialogEnv + ::core::clone::Clone + 'static, \
                     E: ::core::marker::Send + 'static",
                init_stage = if options.confirm.is_some() {
                    format!("{crate_path}::dialog::typed::NeedsConfirmView")
                } else {
                    format!("{crate_path}::dialog::typed::FormReady")
                }
            ),
            String::from("D"),
        ),
    };

    let confirm_impl_blocks = if let Some(confirm) = &options.confirm {
        let act_lit = Literal::string(&confirm.action_id);
        let btn_lit = Literal::string(&confirm.btn_key);
        let back_expr = match &options.back_key {
            Some(k) => Literal::string(k).to_string(),
            None => format!("<D as {crate_path}::dialog::typed::DialogEnv>::BACK_KEY"),
        };
        format!(
            "#[allow(clippy::absolute_paths)]
             impl<A, D, E> {builder_struct}<{crate_path}::dialog::typed::NeedsConfirmView, A, D, E>
             where
                 A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static,
                 D: {crate_path}::dialog::typed::DialogEnv + ::core::clone::Clone + 'static,
                 E: ::core::marker::Send + 'static,
             {{
                 #[doc = \"Render the confirmation summary text with automatic Confirm and Back buttons.\"]
                 #[must_use]
                 pub fn summary<F, R>(
                     self,
                     render: F,
                 ) -> {builder_struct}<{crate_path}::dialog::typed::NeedsConfirmCommit, A, D, E>
                 where
                     F: ::core::ops::Fn(&{name}, &{crate_path}::dialog::types::RenderCtx<'_>) -> R
                         + ::core::marker::Send
                         + ::core::marker::Sync
                         + 'static,
                     R: ::core::convert::Into<{crate_path}::dialog::typed::StyledText>,
                 {{
                     let __back_key: &'static str = {back_expr};
                     {builder_struct} {{
                         confirm_view: ::core::option::Option::Some(::std::sync::Arc::new(
                             move |__complete: &{name}, __rctx: &{crate_path}::dialog::types::RenderCtx<'_>| {{
                                 let mut __body: {crate_path}::dialog::typed::StyledText = (render)(__complete, __rctx).into();
                                 if let ::core::option::Option::Some(__err) = __rctx.validation_error_text() {{
                                     __body = __body.text(::std::format!(\"\\n{{__err}}\"));
                                 }}
                                 {crate_path}::dialog::types::RenderedWindow::new(
                                     __body,
                                     ::std::vec![
                                         ::std::vec![{crate_path}::dialog::types::DialogButton::action(
                                             __rctx.t({btn_lit}),
                                             {act_lit},
                                         )],
                                         ::std::vec![{crate_path}::dialog::types::DialogButton::back(
                                             __rctx.t(__back_key),
                                         )],
                                     ],
                                 )
                             }}
                         )),
                         on_confirm: self.on_confirm,
                         on_done: self.on_done,
                         ttl_ms: self.ttl_ms,
                         show_mode: self.show_mode,
                         marker: ::core::marker::PhantomData,
                     }}
                 }}

                 #[doc = \"Render a custom confirmation view using [`ConfirmUi`] (typed confirm button action).\"]
                 #[must_use]
                 pub fn confirm_view<F>(
                     self,
                     render: F,
                 ) -> {builder_struct}<{crate_path}::dialog::typed::NeedsConfirmCommit, A, D, E>
                 where
                     F: ::core::ops::Fn(&{name}, &mut {crate_path}::dialog::typed::ConfirmUi<'_>)
                         + ::core::marker::Send
                         + ::core::marker::Sync
                         + 'static,
                 {{
                     let __back_key: &'static str = {back_expr};
                     {builder_struct} {{
                         confirm_view: ::core::option::Option::Some(::std::sync::Arc::new(
                             move |__complete: &{name}, __rctx: &{crate_path}::dialog::types::RenderCtx<'_>| {{
                                 let mut __ui = {crate_path}::dialog::typed::ConfirmUi::new(
                                     __rctx,
                                     {act_lit},
                                     {btn_lit},
                                     __back_key,
                                 );
                                 (render)(__complete, &mut __ui);
                                 __ui.finish()
                             }}
                         )),
                         on_confirm: self.on_confirm,
                         on_done: self.on_done,
                         ttl_ms: self.ttl_ms,
                         show_mode: self.show_mode,
                         marker: ::core::marker::PhantomData,
                     }}
                 }}

                 #[doc = \"Configure both the confirmation summary and async commit handler in one step.\"]
                 #[must_use]
                 pub fn confirm<F, R, H, Fut, Res>(
                     self,
                     render: F,
                     on_confirm: H,
                 ) -> {builder_struct}<{crate_path}::dialog::typed::FormReady, A, D, E>
                 where
                     F: ::core::ops::Fn(&{name}, &{crate_path}::dialog::types::RenderCtx<'_>) -> R
                         + ::core::marker::Send
                         + ::core::marker::Sync
                         + 'static,
                     R: ::core::convert::Into<{crate_path}::dialog::typed::StyledText>,
                     Res: {crate_path}::dialog::typed::IntoConfirmOutcome,
                     H: ::core::ops::Fn({name}, {crate_path}::dialog::types::DialogCtx<A, D>) -> Fut
                         + ::core::marker::Send
                         + ::core::marker::Sync
                         + 'static,
                     Fut: ::core::future::Future<Output = ::core::result::Result<Res, E>>
                         + ::core::marker::Send
                         + 'static,
                 {{
                     self.summary(render).on_confirm(on_confirm)
                 }}
             }}

             #[allow(clippy::absolute_paths)]
             impl<A, D, E> {builder_struct}<{crate_path}::dialog::typed::NeedsConfirmCommit, A, D, E>
             where
                 A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static,
                 D: {crate_path}::dialog::typed::DialogEnv + ::core::clone::Clone + 'static,
                 E: ::core::marker::Send + 'static,
             {{
                 #[doc = \"Set the async confirmation commit handler receiving the complete validated `{name}`.\"]
                 #[must_use]
                 pub fn on_confirm<H, Fut, Res>(
                     self,
                     handler: H,
                 ) -> {builder_struct}<{crate_path}::dialog::typed::FormReady, A, D, E>
                 where
                     Res: {crate_path}::dialog::typed::IntoConfirmOutcome,
                     H: ::core::ops::Fn({name}, {crate_path}::dialog::types::DialogCtx<A, D>) -> Fut
                         + ::core::marker::Send
                         + ::core::marker::Sync
                         + 'static,
                     Fut: ::core::future::Future<Output = ::core::result::Result<Res, E>>
                         + ::core::marker::Send
                         + 'static,
                 {{
                     let __handler = ::std::sync::Arc::new(handler);
                     {builder_struct} {{
                         confirm_view: self.confirm_view,
                         on_confirm: ::core::option::Option::Some(::std::sync::Arc::new(
                             move |__complete: {name}, __ctx: &{crate_path}::dialog::types::DialogCtx<A, D>| {{
                                 let __handler = ::std::sync::Arc::clone(&__handler);
                                 let __owned_ctx = __ctx.clone();
                                 ::std::boxed::Box::pin(async move {{
                                     let __res = (__handler)(__complete, __owned_ctx).await?;
                                     ::core::result::Result::Ok(
                                         {crate_path}::dialog::typed::IntoConfirmOutcome::into_confirm_outcome(__res)
                                     )
                                 }})
                             }}
                         )),
                         on_done: self.on_done,
                         ttl_ms: self.ttl_ms,
                         show_mode: self.show_mode,
                         marker: ::core::marker::PhantomData,
                     }}
                 }}
             }}"
        )
    } else {
        String::new()
    };

    let render_step_back_default = match &options.back_key {
        Some(k) => Literal::string(k).to_string(),
        None => match &options.env {
            Some(env_ty) => {
                format!("<{env_ty} as {crate_path}::dialog::typed::DialogEnv>::BACK_KEY")
            }
            None => String::from("\"common.back\""),
        },
    };

    // Note: when `env` is pinned, `finish()` uses concrete `D = env_ty` so `init` closures have full type info!
    let finish_impl_header = match &options.env {
        Some(env_ty) => format!(
            "impl<A, E> {builder_struct}<{crate_path}::dialog::typed::FormReady, A, {env_ty}, E> \
             where \
                 A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static, \
                 E: ::core::marker::Send + 'static"
        ),
        None => format!(
            "impl<A, D, E> {builder_struct}<{crate_path}::dialog::typed::FormReady, A, D, E> \
             where \
                 A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static, \
                 D: {crate_path}::dialog::typed::DialogEnv + ::core::clone::Clone + 'static, \
                 E: ::core::marker::Send + 'static"
        ),
    };
    let _ = dialog_env_ty;
    let finish_back_key_expr = match &options.back_key {
        Some(k) => Literal::string(k).to_string(),
        None => format!("<{finish_ret_d} as {crate_path}::dialog::typed::DialogEnv>::BACK_KEY"),
    };
    let _ = back_key_expr;

    format!(
        "#[doc = \"Typed step enum generated for [`{name}`].\"]
         #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
         {vis} enum {step_enum} {{
             {step_variants}
         }}

         #[allow(clippy::absolute_paths)]
         impl {step_enum} {{
             #[doc = \"Compile-time stable wire name for this step.\"]
             #[must_use]
             {vis} const fn wire_name_const(self) -> &'static str {{
                 match self {{ {to_wire_arms} }}
             }}
         }}

         #[allow(clippy::absolute_paths)]
         impl {crate_path}::FlowStep for {step_enum} {{
             const ALL_STEPS: &'static [Self] = &[{all_steps}];
             const WIRE_NAMES: &'static [&'static str] = &[{wire_names_list}];
             fn wire_name(self) -> &'static str {{ self.wire_name_const() }}
             fn from_wire_name(name: &str) -> ::core::option::Option<Self> {{
                 match name {{
                     {from_wire_arms}
                     _ => ::core::option::Option::None,
                 }}
             }}
         }}

         #[doc = \"Serializable in-progress draft state generated for [`{name}`].\"]
         #[derive(Clone, Debug, PartialEq, Eq{draft_default_derive}, ::serde::Serialize, ::serde::Deserialize)]
         {vis} struct {draft_struct} {{
             {draft_fields_def}
         }}

         #[allow(clippy::absolute_paths)]
         impl {draft_struct} {{
             #[doc = \"Validate and clone into a complete [`{name}`], or return the first missing [`{step_enum}`].\"]
             {vis} fn try_complete(&self) -> ::core::result::Result<{name}, {step_enum}> {{
                 ::core::result::Result::Ok({name} {{
                     {try_complete_fields}
                 }})
             }}

             #[doc = \"Consume this draft into a complete [`{name}`], or return the first missing [`{step_enum}`].\"]
             {vis} fn into_complete(self) -> ::core::result::Result<{name}, {step_enum}> {{
                 ::core::result::Result::Ok({name} {{
                     {into_complete_fields}
                 }})
             }}

             #[doc = \"Construct a populated draft from a complete [`{name}`] (useful in tests and snapshots).\"]
             #[must_use]
             {vis} fn from_complete(value: {name}) -> Self {{
                 Self {{
                     {from_complete_fields}
                 }}
             }}
         }}

         #[allow(clippy::absolute_paths)]
         impl {crate_path}::dialog::typed::DialogSpec for {name} {{
             const ID: &'static str = {id_lit};
             const MAX_WINDOW_ACTION_BYTES: usize = {max_window_action_bytes};
             type State = {draft_struct};
             type Output = {name};
             type Step = {step_enum};
             fn into_output(state: Self::State) -> ::core::option::Option<Self::Output> {{
                 state.into_complete().ok()
             }}
         }}

         #[allow(clippy::absolute_paths)]
         impl {crate_path}::dialog::typed::DialogForm for {name} {{
             type Draft = {draft_struct};
         }}

         #[doc = \"Compile-time typestate builder for [`{name}`].\"]
         #[allow(clippy::absolute_paths, clippy::type_complexity)]
         {vis} struct {builder_struct}<Stage, A, D, E> {{
             confirm_view: ::core::option::Option<
                 ::std::sync::Arc<
                     dyn ::core::ops::Fn(&{name}, &{crate_path}::dialog::types::RenderCtx<'_>)
                         -> {crate_path}::dialog::types::RenderedWindow
                         + ::core::marker::Send
                         + ::core::marker::Sync
                 >
             >,
             on_confirm: ::core::option::Option<
                 ::std::sync::Arc<
                     dyn for<'a> ::core::ops::Fn(
                             {name},
                             &'a {crate_path}::dialog::types::DialogCtx<A, D>,
                         ) -> {crate_path}::FlowFuture<
                             'a,
                             ::core::result::Result<{crate_path}::dialog::typed::ConfirmOutcome, E>,
                         >
                         + ::core::marker::Send
                         + ::core::marker::Sync
                 >
             >,
             on_done: ::core::option::Option<
                 ::std::sync::Arc<
                     dyn for<'a> ::core::ops::Fn(
                             {name},
                             &'a {crate_path}::dialog::types::DialogCtx<A, D>,
                         ) -> {crate_path}::FlowFuture<'a, ::core::result::Result<(), E>>
                         + ::core::marker::Send
                         + ::core::marker::Sync
                 >
             >,
             ttl_ms: ::core::option::Option<u64>,
             show_mode: ::core::option::Option<{crate_path}::dialog::types::ShowMode>,
             marker: ::core::marker::PhantomData<fn() -> Stage>,
         }}

         #[allow(clippy::absolute_paths)]
         impl {name} {{
             #[doc = \"Start building a compile-time-verified [`Dialog`] for [`{name}`].\"]
             #[must_use]
             {dialog_fn_sig} {{
                 {builder_struct} {{
                     confirm_view: ::core::option::Option::None,
                     on_confirm: ::core::option::Option::None,
                     on_done: ::core::option::Option::None,
                     ttl_ms: {default_ttl},
                     show_mode: {default_show_mode},
                     marker: ::core::marker::PhantomData,
                 }}
             }}

             #[doc = \"Pure per-step renderer for [`{name}`] (offline snapshot-testable).\"]
             #[must_use]
             {vis} fn render_step(
                 step: {step_enum},
                 draft: &{draft_struct},
                 rctx: &{crate_path}::dialog::types::RenderCtx<'_>,
             ) -> {crate_path}::dialog::types::RenderedWindow {{
                 Self::render_step_with_back(step, draft, rctx, {render_step_back_default})
             }}

             fn render_step_with_back(
                 __step: {step_enum},
                 __draft: &{draft_struct},
                 __rctx: &{crate_path}::dialog::types::RenderCtx<'_>,
                 __back_key: &'static str,
             ) -> {crate_path}::dialog::types::RenderedWindow {{
                 fn __dialog_btn_back(
                     rctx: &{crate_path}::dialog::types::RenderCtx<'_>,
                     key: &'static str,
                 ) -> {crate_path}::dialog::types::DialogButton {{
                     {crate_path}::dialog::types::DialogButton::back(rctx.t(key))
                 }}
                 match __step {{
                     {render_step_arms}
                 }}
             }}
         }}

         #[allow(clippy::absolute_paths)]
         impl<Stage, A, D, E> {builder_struct}<Stage, A, D, E>
         where
             A: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static,
             D: {crate_path}::dialog::typed::DialogEnv + ::core::clone::Clone + 'static,
             E: ::core::marker::Send + 'static,
         {{
             #[doc = \"Set the async completion hook receiving the complete validated [`{name}`].\"]
             #[must_use]
             pub fn on_done<H, Fut>(mut self, handler: H) -> Self
             where
                 H: ::core::ops::Fn({name}, {crate_path}::dialog::types::DialogCtx<A, D>) -> Fut
                     + ::core::marker::Send
                     + ::core::marker::Sync
                     + 'static,
                 Fut: ::core::future::Future<Output = ::core::result::Result<(), E>>
                     + ::core::marker::Send
                     + 'static,
             {{
                 let __handler = ::std::sync::Arc::new(handler);
                 self.on_done = ::core::option::Option::Some(::std::sync::Arc::new(
                     move |__complete: {name}, __ctx: &{crate_path}::dialog::types::DialogCtx<A, D>| {{
                         let __handler = ::std::sync::Arc::clone(&__handler);
                         let __owned_ctx = __ctx.clone();
                         ::std::boxed::Box::pin(async move {{
                             (__handler)(__complete, __owned_ctx).await
                         }})
                     }}
                 ));
                 self
             }}

             #[doc = \"Set the dialog TTL in milliseconds.\"]
             #[must_use]
             pub const fn ttl_ms(mut self, ttl_ms: u64) -> Self {{
                 self.ttl_ms = ::core::option::Option::Some(ttl_ms);
                 self
             }}

             #[doc = \"Set the dialog TTL as a [`std::time::Duration`].\"]
             #[must_use]
             pub fn ttl(mut self, ttl: ::std::time::Duration) -> Self {{
                 self.ttl_ms = ::core::option::Option::Some(
                     u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX)
                 );
                 self
             }}

             #[doc = \"Set the dialog-level default [`ShowMode`].\"]
             #[must_use]
             pub const fn show_mode(mut self, mode: {crate_path}::dialog::types::ShowMode) -> Self {{
                 self.show_mode = ::core::option::Option::Some(mode);
                 self
             }}
         }}

         {confirm_impl_blocks}

         #[allow(clippy::absolute_paths)]
         {finish_impl_header} {{
             #[doc = \"Finalize into a validated [`Dialog`] without runtime build errors.\"]
             #[must_use]
             pub fn finish(self) -> {crate_path}::dialog::Dialog<{draft_struct}, A, {finish_ret_d}, E> {{
                 let __back_key: &'static str = {finish_back_key_expr};
                 let mut __builder = {crate_path}::dialog::Dialog::typed::<{step_enum}, _>(
                     {id_lit},
                     {step_enum}::{first_variant},
                     |__ctx: &{crate_path}::dialog::types::DialogCtx<A, {finish_ret_d}>| {draft_struct} {{
                         {draft_init_fields}
                     }},
                 )
                 .i18n_from_deps(<{finish_ret_d} as {crate_path}::dialog::typed::DialogEnv>::translator);

                 if let ::core::option::Option::Some(__ttl) = self.ttl_ms {{
                     __builder = __builder.ttl_ms(__ttl);
                 }}
                 if let ::core::option::Option::Some(__mode) = self.show_mode {{
                     __builder = __builder.show_mode(__mode);
                 }}

                 {add_windows}

                 if let ::core::option::Option::Some(__on_done) = self.on_done {{
                     __builder = __builder.on_done(move |__draft: {draft_struct}, __ctx| {{
                         let __on_done = ::std::sync::Arc::clone(&__on_done);
                         ::std::boxed::Box::pin(async move {{
                             if let ::core::result::Result::Ok(__complete) = __draft.into_complete() {{
                                 (__on_done)(__complete, __ctx).await?;
                             }}
                             ::core::result::Result::Ok(())
                         }})
                     }});
                 }}

                 __builder.build_verified()
             }}
         }}"
    )
    .parse()
    .map_err(|_| (span, "could not generate DialogForm implementation"))
}
