//! Implementation of `#[derive(BotCommands)]`.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::mem;

use proc_macro::token_stream::IntoIter;
use proc_macro::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

#[derive(Clone, Copy)]
enum RenameRule {
    SnakeCase,
    Lowercase,
}

struct EnumOptions {
    crate_path: String,
    rename_rule: RenameRule,
}

struct VariantAttrs {
    name: Option<String>,
    description: Option<String>,
    aliases: Vec<String>,
    hide: bool,
    rest: bool,
}

struct FieldSpec {
    ty: String,
    optional_inner: Option<String>,
    span: Span,
}

enum VariantFields {
    Unit,
    Tuple(Vec<FieldSpec>),
}

pub(crate) fn expand_bot_commands(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let options = parse_enum_options(&mut tokens)?;
    let (name, body) = parse_enum_header(&mut tokens)?;

    let mut seen_names = BTreeSet::new();
    let mut descriptions = String::new();
    let mut arms = String::new();
    let mut name_arms = String::new();
    let mut names_arms = String::new();
    let mut variant_count = 0_usize;
    let mut items = body.stream().into_iter().peekable();

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected a BotCommands enum variant"));
        };
        let fields = parse_variant_fields(&mut items)?;
        if let Some(token) = items.next()
            && !matches!(&token, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                token.span(),
                "BotCommands variants cannot have explicit discriminants",
            ));
        }

        let vattrs = parse_variant_attrs(&attrs)?;
        let primary = resolve_command_name(
            vattrs.name.as_deref(),
            &variant.to_string(),
            options.rename_rule,
            variant.span(),
        )?;
        register_command_name(&mut seen_names, &primary, variant.span())?;
        for alias in &vattrs.aliases {
            register_command_name(&mut seen_names, alias, variant.span())?;
        }

        if !vattrs.hide
            && let Some(desc) = &vattrs.description
            && !desc.is_empty()
        {
            let name_lit = Literal::string(&primary);
            let desc_lit = Literal::string(desc);
            let _ = write!(descriptions, "({name_lit}, {desc_lit}),");
        }

        append_match_arm(
            &mut arms,
            &ArmSpec {
                crate_path: &options.crate_path,
                enum_name: &name.to_string(),
                variant: &variant.to_string(),
                primary: &primary,
                vattrs: &vattrs,
                fields: &fields,
                span: variant.span(),
            },
        )?;
        append_name_arms(
            &mut name_arms,
            &mut names_arms,
            &variant.to_string(),
            &primary,
            &vattrs.aliases,
            &fields,
        );
        variant_count += 1;
    }

    if variant_count == 0 {
        return Err((name.span(), "BotCommands needs at least one variant"));
    }

    render_bot_commands_impl(
        &options.crate_path,
        &name,
        &descriptions,
        &arms,
        &name_arms,
        &names_arms,
    )
}

fn parse_enum_header(tokens: &mut Tokens) -> Result<(Ident, Group), Error> {
    if tokens.next_if(|t| is_ident(Some(t), "pub")).is_some() {
        let _ = tokens.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        );
    }
    let kind = tokens.next();
    if !is_ident(kind.as_ref(), "enum") {
        return Err((
            kind.as_ref().map_or_else(Span::call_site, TokenTree::span),
            "BotCommands can only be derived for an enum",
        ));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((Span::call_site(), "expected a BotCommands enum name"));
    };
    let body = match tokens.next() {
        Some(TokenTree::Group(body)) if body.delimiter() == Delimiter::Brace => body,
        _ => {
            return Err((
                name.span(),
                "BotCommands requires a non-generic enum without a where clause",
            ));
        }
    };
    Ok((name, body))
}

fn render_bot_commands_impl(
    crate_path: &str,
    name: &Ident,
    descriptions: &str,
    arms: &str,
    name_arms: &str,
    names_arms: &str,
) -> Result<TokenStream, Error> {
    format!(
        "#[allow(clippy::all, clippy::pedantic)]
         impl {crate_path}::command::BotCommands for {name} {{
             const DESCRIPTIONS: &'static [(&'static str, &'static str)] = &[{descriptions}];

             fn command_name(&self) -> &'static str {{
                 match self {{
                     {name_arms}
                 }}
             }}

             fn command_names(&self) -> &'static [&'static str] {{
                 match self {{
                     {names_arms}
                 }}
             }}

             fn parse_command(
                 name: &str,
                 args: &str,
             ) -> ::core::option::Option<
                 ::core::result::Result<Self, {crate_path}::command::CommandArgsError>,
             > {{
                 fn __parse_known(
                     __cmd: &str,
                     __args: &str,
                 ) -> ::core::result::Result<
                     ::core::option::Option<{name}>,
                     {crate_path}::command::CommandArgsError,
                 > {{
                     let _ = __args;
                     match __cmd {{
                         {arms}
                         _ => ::core::result::Result::Ok(::core::option::Option::None),
                     }}
                 }}
                 let mut __buf = [0_u8; 32];
                 let __normalized = {crate_path}::command::normalize_cmd_buf(name, &mut __buf)?;
                 __parse_known(__normalized, args).transpose()
             }}
         }}"
    )
    .parse()
    .map_err(|_| (name.span(), "could not generate BotCommands implementation"))
}

fn append_name_arms(
    name_arms: &mut String,
    names_arms: &mut String,
    variant: &str,
    primary: &str,
    aliases: &[String],
    fields: &VariantFields,
) {
    let pat = match fields {
        VariantFields::Unit => format!("Self::{variant}"),
        VariantFields::Tuple(_) => format!("Self::{variant}(..)"),
    };
    let primary_lit = Literal::string(primary);
    let _ = write!(name_arms, "{pat} => {primary_lit},");

    let mut all = primary_lit.to_string();
    for alias in aliases {
        let alias_lit = Literal::string(alias);
        let _ = write!(all, ", {alias_lit}");
    }
    let _ = write!(names_arms, "{pat} => &[{all}],");
}

fn parse_enum_options(tokens: &mut Tokens) -> Result<EnumOptions, Error> {
    let mut crate_path = None;
    let mut rename_rule = None;

    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "command") {
            continue;
        }
        let invalid = (
            attr.span(),
            "expected #[command(crate = path | rename_rule = \"snake_case\" | \"lowercase\")]",
        );
        let Some(TokenTree::Group(options)) = args.next() else {
            return Err(invalid);
        };
        if options.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
            return Err(invalid);
        }
        let mut items = options.stream().into_iter().peekable();
        if items.peek().is_none() {
            return Err(invalid);
        }
        while let Some(key) = items.next() {
            if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err(invalid);
            }
            if is_ident(Some(&key), "crate") {
                let mut collected = TokenStream::new();
                while let Some(next) = items.peek() {
                    if matches!(next, TokenTree::Punct(p) if p.as_char() == ',') {
                        break;
                    }
                    if let Some(tok) = items.next() {
                        collected.extend([tok]);
                    }
                }
                if collected.is_empty() {
                    return Err(invalid);
                }
                if crate_path.replace(collected.to_string()).is_some() {
                    return Err((attr.span(), "duplicate #[command(crate = ...)]"));
                }
            } else if is_ident(Some(&key), "rename_rule") {
                let Some(val) = items.next() else {
                    return Err(invalid);
                };
                let parsed = parse_string_literal(&val)?;
                let rule = match parsed.as_str() {
                    "snake_case" => RenameRule::SnakeCase,
                    "lowercase" => RenameRule::Lowercase,
                    _ => {
                        return Err((
                            val.span(),
                            "unsupported rename_rule; expected \"snake_case\" or \"lowercase\"",
                        ));
                    }
                };
                if rename_rule.replace(rule).is_some() {
                    return Err((attr.span(), "duplicate #[command(rename_rule = ...)]"));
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

    Ok(EnumOptions {
        crate_path: crate_path.unwrap_or_else(|| "::relega".into()),
        rename_rule: rename_rule.unwrap_or(RenameRule::SnakeCase),
    })
}

#[derive(Default)]
struct VariantAttrsBuilder {
    name: Option<String>,
    explicit_desc: Option<String>,
    doc_lines: Vec<String>,
    aliases: Vec<String>,
    hide: bool,
    rest: bool,
}

fn parse_variant_attrs(attrs: &[Group]) -> Result<VariantAttrs, Error> {
    let mut state = VariantAttrsBuilder::default();

    for attr in attrs {
        let mut args = attr.stream().into_iter();
        let Some(first) = args.next() else {
            continue;
        };
        if is_ident(Some(&first), "doc") {
            if matches!(args.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=')
                && let Some(val) = args.next()
                && let Ok(text) = parse_string_literal(&val)
            {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    state.doc_lines.push(trimmed.to_owned());
                }
            }
            continue;
        }
        if is_ident(Some(&first), "command") {
            parse_variant_command_attr(attr.span(), args, &mut state)?;
        }
    }

    let description = if let Some(explicit) = state.explicit_desc {
        Some(explicit.trim().to_owned())
    } else if state.doc_lines.is_empty() {
        None
    } else {
        let joined = state.doc_lines.join(" ");
        if joined.chars().count() > 256 {
            return Err((
                Span::call_site(),
                "command doc description exceeds Telegram's 256-character limit; use #[command(description = \"...\")]",
            ));
        }
        Some(joined)
    };

    Ok(VariantAttrs {
        name: state.name,
        description,
        aliases: state.aliases,
        hide: state.hide,
        rest: state.rest,
    })
}

fn parse_variant_command_attr(
    span: Span,
    mut args: IntoIter,
    state: &mut VariantAttrsBuilder,
) -> Result<(), Error> {
    let invalid = (
        span,
        "expected #[command(name = \"...\" | description = \"...\" | alias = \"...\" | hide | rest)]",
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
        if is_ident(Some(&key), "hide") {
            state.hide = true;
        } else if is_ident(Some(&key), "rest") {
            state.rest = true;
        } else if is_ident(Some(&key), "name")
            || is_ident(Some(&key), "description")
            || is_ident(Some(&key), "alias")
        {
            if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err(invalid);
            }
            let Some(val) = items.next() else {
                return Err(invalid);
            };
            let parsed = parse_string_literal(&val)?;
            if is_ident(Some(&key), "name") {
                if state.name.replace(parsed).is_some() {
                    return Err((span, "duplicate #[command(name = ...)] on variant"));
                }
            } else if is_ident(Some(&key), "description") {
                validate_description(&parsed, val.span())?;
                if state.explicit_desc.replace(parsed).is_some() {
                    return Err((span, "duplicate #[command(description = ...)] on variant"));
                }
            } else {
                let clean = validate_command_name(&parsed, val.span())?;
                state.aliases.push(clean);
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
    Ok(())
}

fn validate_description(raw: &str, span: Span) -> Result<(), Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 256 || trimmed.contains('\0') {
        return Err((
            span,
            "#[command(description = \"...\")] must be 1..=256 characters with no NUL bytes",
        ));
    }
    Ok(())
}

fn validate_command_name(raw: &str, span: Span) -> Result<String, Error> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let valid = !stripped.is_empty()
        && stripped.len() <= 32
        && stripped
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !valid {
        return Err((
            span,
            "command name must be 1..=32 lowercase ASCII letters, digits, or `_`",
        ));
    }
    Ok(stripped.to_owned())
}

fn resolve_command_name(
    explicit: Option<&str>,
    variant_ident: &str,
    rule: RenameRule,
    span: Span,
) -> Result<String, Error> {
    if let Some(name) = explicit {
        return validate_command_name(name, span);
    }
    let clean = variant_ident.trim_start_matches("r#");
    let derived = match rule {
        RenameRule::SnakeCase => to_snake_case(clean),
        RenameRule::Lowercase => clean.to_ascii_lowercase(),
    };
    validate_command_name(&derived, span)
}

fn to_snake_case(ident: &str) -> String {
    let chars: Vec<char> = ident.chars().collect();
    let mut out = String::with_capacity(ident.len() + 4);
    for (idx, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            let prev_is_lower_or_digit =
                idx > 0 && (chars[idx - 1].is_ascii_lowercase() || chars[idx - 1].is_ascii_digit());
            let prev_is_upper = idx > 0 && chars[idx - 1].is_ascii_uppercase();
            let next_is_lower = idx + 1 < chars.len() && chars[idx + 1].is_ascii_lowercase();
            if idx > 0 && (prev_is_lower_or_digit || (prev_is_upper && next_is_lower)) {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn register_command_name(seen: &mut BTreeSet<String>, name: &str, span: Span) -> Result<(), Error> {
    if !seen.insert(name.to_owned()) {
        return Err((span, "duplicate command name or alias in BotCommands enum"));
    }
    Ok(())
}

fn parse_variant_fields(items: &mut Tokens) -> Result<VariantFields, Error> {
    let Some(TokenTree::Group(group)) = items.next_if(|t| matches!(t, TokenTree::Group(_))) else {
        return Ok(VariantFields::Unit);
    };
    if group.delimiter() == Delimiter::Brace {
        return Err((
            group.span(),
            "BotCommands does not support struct variants; use unit or tuple variants",
        ));
    }
    if group.delimiter() != Delimiter::Parenthesis {
        return Err((group.span(), "unexpected variant payload"));
    }

    let raw_fields = split_top_level_commas(group.stream());
    if raw_fields.is_empty() {
        return Err((
            group.span(),
            "empty tuple variant in BotCommands; use a unit variant instead",
        ));
    }

    let mut specs = Vec::with_capacity(raw_fields.len());
    for field_tokens in raw_fields {
        let ty_tokens = strip_leading_field_attrs(&field_tokens);
        if ty_tokens.is_empty() {
            return Err((group.span(), "expected a field type in tuple variant"));
        }
        let span = ty_tokens
            .first()
            .map_or_else(|| group.span(), TokenTree::span);
        let ty = tokens_to_string(ty_tokens);
        let optional_inner = extract_option_inner(ty_tokens);
        specs.push(FieldSpec {
            ty,
            optional_inner,
            span,
        });
    }
    Ok(VariantFields::Tuple(specs))
}

fn split_top_level_commas(stream: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut fields = Vec::new();
    let mut current = Vec::new();
    let mut angle_depth = 0_usize;
    let mut prev_minus = false;

    for tok in stream {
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
                if !current.is_empty() {
                    fields.push(mem::take(&mut current));
                }
            }
            _ => current.push(tok),
        }
        prev_minus = is_minus;
    }
    if !current.is_empty() {
        fields.push(current);
    }
    fields
}

fn strip_leading_field_attrs(tokens: &[TokenTree]) -> &[TokenTree] {
    let mut idx = 0;
    while idx + 1 < tokens.len() {
        let is_hash = matches!(&tokens[idx], TokenTree::Punct(p) if p.as_char() == '#');
        let is_bracket =
            matches!(&tokens[idx + 1], TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket);
        if is_hash && is_bracket {
            idx += 2;
        } else {
            break;
        }
    }
    &tokens[idx..]
}

fn tokens_to_string(tokens: &[TokenTree]) -> String {
    let stream: TokenStream = tokens.iter().cloned().collect();
    stream.to_string()
}

fn extract_option_inner(tokens: &[TokenTree]) -> Option<String> {
    let open_idx = tokens
        .iter()
        .position(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '<'))?;
    if !matches!(tokens.last(), Some(TokenTree::Punct(p)) if p.as_char() == '>') {
        return None;
    }

    let mut path_segments: Vec<String> = Vec::new();
    for tok in &tokens[..open_idx] {
        match tok {
            TokenTree::Ident(id) => path_segments.push(id.to_string()),
            TokenTree::Punct(p) if p.as_char() == ':' => {}
            _ => return None,
        }
    }
    let is_std_option = matches!(
        path_segments
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice(),
        ["Option"] | ["core" | "std", "option", "Option"]
    );
    if !is_std_option {
        return None;
    }

    // Ensure the `<` at `open_idx` closes only at the final `>` token.
    let mut depth = 0_usize;
    let mut prev_minus = false;
    let last_idx = tokens.len() - 1;
    for (idx, tok) in tokens.iter().enumerate().skip(open_idx) {
        let is_minus = matches!(tok, TokenTree::Punct(p) if p.as_char() == '-');
        if matches!(tok, TokenTree::Punct(p) if p.as_char() == '<') {
            depth += 1;
        } else if matches!(tok, TokenTree::Punct(p) if p.as_char() == '>') && !prev_minus {
            depth = depth.saturating_sub(1);
            if depth == 0 && idx != last_idx {
                return None;
            }
        }
        prev_minus = is_minus;
    }
    if depth != 0 || open_idx + 1 >= last_idx {
        return None;
    }
    Some(tokens_to_string(&tokens[open_idx + 1..last_idx]))
}

struct ArmSpec<'a> {
    crate_path: &'a str,
    enum_name: &'a str,
    variant: &'a str,
    primary: &'a str,
    vattrs: &'a VariantAttrs,
    fields: &'a VariantFields,
    span: Span,
}

fn append_match_arm(arms: &mut String, spec: &ArmSpec<'_>) -> Result<(), Error> {
    let crate_path = spec.crate_path;
    let enum_name = spec.enum_name;
    let variant = spec.variant;
    let primary = spec.primary;
    let vattrs = spec.vattrs;
    let fields = spec.fields;
    let span = spec.span;
    let primary_lit = Literal::string(primary);
    let mut pattern = primary_lit.to_string();
    for alias in &vattrs.aliases {
        let alias_lit = Literal::string(alias);
        let _ = write!(pattern, " | {alias_lit}");
    }

    match fields {
        VariantFields::Unit => {
            if vattrs.rest {
                return Err((
                    span,
                    "#[command(rest)] is only supported on single-field tuple variants",
                ));
            }
            let _ = write!(
                arms,
                "{pattern} => ::core::result::Result::Ok(::core::option::Option::Some({enum_name}::{variant})),"
            );
        }
        VariantFields::Tuple(specs) if specs.len() == 1 => {
            let field = &specs[0];
            let helper = match (vattrs.rest, &field.optional_inner) {
                (true, Some(inner)) => {
                    format!("{crate_path}::command::parse_optional_rest_arg::<{inner}>")
                }
                (true, None) => {
                    format!("{crate_path}::command::parse_rest_arg::<{}>", field.ty)
                }
                (false, Some(inner)) => {
                    format!("{crate_path}::command::parse_optional_command_arg::<{inner}>")
                }
                (false, None) => {
                    format!("{crate_path}::command::parse_command_arg::<{}>", field.ty)
                }
            };
            let _ = write!(
                arms,
                "{pattern} => ::core::result::Result::Ok(::core::option::Option::Some({enum_name}::{variant}({helper}({primary_lit}, __args)?))),"
            );
        }
        VariantFields::Tuple(specs) => {
            if vattrs.rest {
                return Err((
                    span,
                    "#[command(rest)] is only supported on single-field tuple variants",
                ));
            }
            let mut seen_optional = false;
            let mut bindings = String::new();
            let mut arg_names = String::new();
            for (idx, field) in specs.iter().enumerate() {
                if field.optional_inner.is_some() {
                    seen_optional = true;
                } else if seen_optional {
                    return Err((
                        field.span,
                        "required command arguments must precede optional `Option<T>` arguments; move required parameters before any `Option<T>` field",
                    ));
                }
                if let Some(inner) = &field.optional_inner {
                    let _ = write!(
                        bindings,
                        "let __arg_{idx} = {crate_path}::command::parse_next_optional_arg::<{inner}>({primary_lit}, &mut __parts)?;"
                    );
                } else {
                    let _ = write!(
                        bindings,
                        "let __arg_{idx} = {crate_path}::command::parse_next_arg::<{ty}>({primary_lit}, &mut __parts)?;",
                        ty = field.ty
                    );
                }
                if idx > 0 {
                    arg_names.push_str(", ");
                }
                let _ = write!(arg_names, "__arg_{idx}");
            }
            let _ = write!(
                arms,
                "{pattern} => {{ \
                     let mut __parts = __args.split_whitespace(); \
                     {bindings} \
                     {crate_path}::command::ensure_no_extra_args({primary_lit}, &mut __parts)?; \
                     ::core::result::Result::Ok(::core::option::Option::Some({enum_name}::{variant}({arg_names}))) \
                 }}"
            );
        }
    }
    Ok(())
}
