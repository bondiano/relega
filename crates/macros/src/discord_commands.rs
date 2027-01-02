//! Zero-dependency `proc_macro` implementations for `#[derive(SlashCommands)]`,
//! `#[derive(SlashChoice)]`, and `#[derive(ContextCommands)]`.

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

const MAX_COMMAND_NAME_LEN: usize = 32;
const MAX_DESCRIPTION_LEN: usize = 100;
const MAX_OPTIONS: usize = 25;
const MAX_CHOICES: usize = 25;

/// Resolve the default Discord facade path for the invoking crate:
/// returns `"::relega::discord"` for crates depending on the umbrella `relega` crate
/// without a direct `relega-discord` dependency, and `"::relega_discord"` otherwise.
pub(crate) fn default_discord_crate_path() -> String {
    if env::var("CARGO_PKG_NAME").ok().as_deref() == Some("relega-discord") {
        return String::from("::relega_discord");
    }
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR")
        && let Ok(raw) = fs::read_to_string(Path::new(&manifest_dir).join("Cargo.toml"))
    {
        let mut has_discord = false;
        let mut has_relega = false;
        let mut in_deps = false;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_deps = trimmed.contains("dependencies]");
                continue;
            }
            if !in_deps || trimmed.starts_with('#') {
                continue;
            }
            let key = trimmed.split(['=', ' ', '.']).next().unwrap_or("");
            if key == "relega-discord" {
                has_discord = true;
            } else if key == "relega" {
                has_relega = true;
            }
        }
        if has_relega && !has_discord {
            return String::from("::relega::discord");
        }
    }
    String::from("::relega_discord")
}

/// Resolve the default `relega-discord-types` module path for the invoking crate.
pub(crate) fn default_discord_types_path() -> String {
    let base = default_discord_crate_path();
    if base == "::relega::discord" {
        String::from("::relega::discord::types")
    } else {
        String::from("::relega_discord_types")
    }
}

pub(crate) fn is_valid_discord_ident(name: &str) -> bool {
    if name.is_empty() || name.chars().count() > MAX_COMMAND_NAME_LEN {
        return false;
    }
    name.chars().all(|ch| {
        if ch.is_ascii() {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_'
        } else {
            !ch.is_whitespace() && !ch.is_control()
        }
    })
}

fn to_kebab_or_snake(raw: &str) -> String {
    let clean = raw.trim_start_matches("r#");
    let mut out = String::with_capacity(clean.len() + 4);
    for (idx, ch) in clean.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn skip_visibility(tokens: &mut Tokens) {
    if is_ident(tokens.peek(), "pub") {
        tokens.next();
        if let Some(TokenTree::Group(g)) = tokens.peek()
            && g.delimiter() == Delimiter::Parenthesis
        {
            tokens.next();
        }
    }
}

fn collect_type_until_comma(tokens: &mut Tokens) -> String {
    let mut out = String::new();
    let mut angle_depth = 0_usize;
    while let Some(tok) = tokens.peek() {
        match tok {
            TokenTree::Punct(p) if p.as_char() == ',' && angle_depth == 0 => break,
            TokenTree::Punct(p) if p.as_char() == '<' => {
                angle_depth += 1;
                if let Some(t) = tokens.next() {
                    out.push_str(&t.to_string());
                }
            }
            TokenTree::Punct(p) if p.as_char() == '>' => {
                angle_depth = angle_depth.saturating_sub(1);
                if let Some(t) = tokens.next() {
                    out.push_str(&t.to_string());
                }
            }
            _ => {
                if let Some(t) = tokens.next() {
                    out.push_str(&t.to_string());
                }
            }
        }
    }
    out.trim().to_owned()
}

fn strip_option_type(ty: &str) -> Option<String> {
    let compact: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    for prefix in [
        "Option<",
        "core::option::Option<",
        "std::option::Option<",
        "::core::option::Option<",
        "::std::option::Option<",
    ] {
        if let Some(rest) = compact.strip_prefix(prefix)
            && let Some(inner) = rest.strip_suffix('>')
        {
            return Some(inner.to_owned());
        }
    }
    None
}

fn parse_crate_opt_stream(items: &mut Tokens) -> String {
    let mut out = String::new();
    while let Some(next) = items.peek() {
        if matches!(next, TokenTree::Punct(p) if p.as_char() == ',') {
            break;
        }
        if let Some(tok) = items.next() {
            out.push_str(&tok.to_string());
        }
    }
    out
}

fn parse_expr_until_comma(items: &mut Tokens) -> String {
    let mut out = String::new();
    while let Some(next) = items.peek() {
        if matches!(next, TokenTree::Punct(p) if p.as_char() == ',') {
            break;
        }
        if let Some(tok) = items.next() {
            out.push_str(&tok.to_string());
        }
    }
    out.trim().to_owned()
}

struct SlashContainerOpts {
    crate_path: String,
    default_integration_types: Option<String>,
    default_contexts: Option<String>,
}

#[derive(Default)]
struct SlashVariantOpts {
    name: Option<String>,
    description: Option<String>,
    permissions: Option<String>,
    contexts: Option<String>,
    integration_types: Option<String>,
    nsfw: bool,
    group: Option<String>,
}

fn parse_install_shorthand(raw: &str, span: Span) -> Result<String, Error> {
    let mut vals = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match part {
            "guild" | "guild_install" => vals.push("0_u8"),
            "user" | "user_install" => vals.push("1_u8"),
            _ => {
                return Err((
                    span,
                    "unknown `install` target; expected comma-separated `guild`, `user`",
                ));
            }
        }
    }
    if vals.is_empty() {
        return Err((span, "`install` must list at least one of `guild`, `user`"));
    }
    Ok(format!("[{}]", vals.join(", ")))
}

fn parse_contexts_shorthand(raw: &str, span: Span) -> Result<String, Error> {
    let mut vals = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match part {
            "guild" => vals.push("0_u8"),
            "bot_dm" | "dm" => vals.push("1_u8"),
            "private_channel" | "private" => vals.push("2_u8"),
            _ => {
                return Err((
                    span,
                    "unknown `contexts` target; expected comma-separated `guild`, `bot_dm`, `private_channel`",
                ));
            }
        }
    }
    if vals.is_empty() {
        return Err((
            span,
            "`contexts` must list at least one of `guild`, `bot_dm`, `private_channel`",
        ));
    }
    Ok(format!("[{}]", vals.join(", ")))
}

fn parse_single_tuple_type(group: &Group) -> Result<String, Error> {
    let mut it = group.stream().into_iter().peekable();
    let ty = collect_type_until_comma(&mut it);
    if ty.is_empty() {
        return Err((
            group.span(),
            "expected single subcommand enum type inside tuple variant",
        ));
    }
    if let Some(sep) = it.next()
        && !(matches!(sep, TokenTree::Punct(p) if p.as_char() == ',') && it.peek().is_none())
    {
        return Err((
            group.span(),
            "subcommand tuple variants must have exactly one inner enum type",
        ));
    }
    Ok(ty)
}

#[derive(Default)]
struct ArgOpts {
    name: Option<String>,
    description: Option<String>,
    autocomplete: bool,
    min: Option<String>,
    max: Option<String>,
    min_len: Option<String>,
    max_len: Option<String>,
}

struct ParsedField {
    ident: String,
    wire_name: String,
    ty: String,
    optional_inner: Option<String>,
    opts: ArgOpts,
}

fn parse_slash_container_opts(tokens: &mut Tokens) -> Result<SlashContainerOpts, Error> {
    let mut crate_path = default_discord_crate_path();
    let mut default_integration_types = None;
    let mut default_contexts = None;
    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter().peekable();
        if !is_ident(args.peek(), "command") {
            continue;
        }
        args.next();
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err((attr.span(), "expected `#[command(...)]`"));
        };
        if group.delimiter() != Delimiter::Parenthesis {
            return Err((group.span(), "expected parenthesized `#[command(...)]`"));
        }
        let mut items = group.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err((key.span(), "expected `=` after container option name"));
            }
            if is_ident(Some(&key), "crate") {
                let path = parse_crate_opt_stream(&mut items);
                if path.is_empty() {
                    return Err((key.span(), "expected crate path after `crate =`"));
                }
                crate_path = path;
            } else if is_ident(Some(&key), "install") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal for `install`"));
                };
                let raw = parse_string_literal(&v)?;
                default_integration_types = Some(parse_install_shorthand(&raw, v.span())?);
            } else if is_ident(Some(&key), "integration_types") {
                default_integration_types = Some(parse_expr_until_comma(&mut items));
            } else if is_ident(Some(&key), "contexts") {
                if let Some(TokenTree::Literal(_)) = items.peek() {
                    let Some(v) = items.next() else {
                        unreachable!();
                    };
                    let raw = parse_string_literal(&v)?;
                    default_contexts = Some(parse_contexts_shorthand(&raw, v.span())?);
                } else {
                    default_contexts = Some(parse_expr_until_comma(&mut items));
                }
            } else {
                return Err((
                    key.span(),
                    "unknown container option in `#[command(...)]`; supported: `crate`, `install`, `integration_types`, `contexts`",
                ));
            }
            if let Some(sep) = items.next()
                && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
            {
                return Err((sep.span(), "expected `,` between `#[command(...)]` options"));
            }
        }
    }
    Ok(SlashContainerOpts {
        crate_path,
        default_integration_types,
        default_contexts,
    })
}

fn parse_slash_variant_opts(attrs: &[Group]) -> Result<SlashVariantOpts, Error> {
    let mut out = SlashVariantOpts::default();
    for attr in attrs {
        let mut args = attr.stream().into_iter().peekable();
        if !is_ident(args.peek(), "command") {
            continue;
        }
        args.next();
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err((attr.span(), "expected `#[command(...)]`"));
        };
        if group.delimiter() != Delimiter::Parenthesis {
            return Err((group.span(), "expected parenthesized `#[command(...)]`"));
        }
        let mut items = group.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if is_ident(Some(&key), "nsfw") {
                out.nsfw = true;
            } else {
                if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    return Err((key.span(), "expected `=` after option name"));
                }
                if is_ident(Some(&key), "name") {
                    let Some(v) = items.next() else {
                        return Err((key.span(), "expected string literal for `name`"));
                    };
                    out.name = Some(parse_string_literal(&v)?);
                } else if is_ident(Some(&key), "description") {
                    let Some(v) = items.next() else {
                        return Err((key.span(), "expected string literal for `description`"));
                    };
                    out.description = Some(parse_string_literal(&v)?);
                } else if is_ident(Some(&key), "group") {
                    let Some(v) = items.next() else {
                        return Err((key.span(), "expected string literal for `group`"));
                    };
                    out.group = Some(parse_string_literal(&v)?);
                } else if is_ident(Some(&key), "permissions") {
                    out.permissions = Some(parse_expr_until_comma(&mut items));
                } else if is_ident(Some(&key), "contexts") {
                    if let Some(TokenTree::Literal(_)) = items.peek() {
                        let Some(v) = items.next() else {
                            unreachable!();
                        };
                        let raw = parse_string_literal(&v)?;
                        out.contexts = Some(parse_contexts_shorthand(&raw, v.span())?);
                    } else {
                        out.contexts = Some(parse_expr_until_comma(&mut items));
                    }
                } else if is_ident(Some(&key), "install") {
                    let Some(v) = items.next() else {
                        return Err((key.span(), "expected string literal for `install`"));
                    };
                    let raw = parse_string_literal(&v)?;
                    out.integration_types = Some(parse_install_shorthand(&raw, v.span())?);
                } else if is_ident(Some(&key), "integration_types") {
                    out.integration_types = Some(parse_expr_until_comma(&mut items));
                } else {
                    return Err((key.span(), "unknown option in `#[command(...)]`"));
                }
            }
            if let Some(sep) = items.next()
                && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
            {
                return Err((sep.span(), "expected `,` between `#[command(...)]` options"));
            }
        }
    }
    Ok(out)
}

fn parse_arg_opts(attrs: &[Group]) -> Result<ArgOpts, Error> {
    let mut out = ArgOpts::default();
    for attr in attrs {
        let mut args = attr.stream().into_iter().peekable();
        if !is_ident(args.peek(), "arg") {
            continue;
        }
        args.next();
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err((attr.span(), "expected `#[arg(...)]`"));
        };
        if group.delimiter() != Delimiter::Parenthesis {
            return Err((group.span(), "expected parenthesized `#[arg(...)]`"));
        }
        let mut items = group.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if is_ident(Some(&key), "autocomplete") {
                out.autocomplete = true;
            } else {
                if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    return Err((key.span(), "expected `=` after option name"));
                }
                if is_ident(Some(&key), "name") {
                    let Some(v) = items.next() else {
                        return Err((key.span(), "expected string literal for `name`"));
                    };
                    out.name = Some(parse_string_literal(&v)?);
                } else if is_ident(Some(&key), "description") {
                    let Some(v) = items.next() else {
                        return Err((key.span(), "expected string literal for `description`"));
                    };
                    out.description = Some(parse_string_literal(&v)?);
                } else if is_ident(Some(&key), "min") {
                    out.min = Some(parse_expr_until_comma(&mut items));
                } else if is_ident(Some(&key), "max") {
                    out.max = Some(parse_expr_until_comma(&mut items));
                } else if is_ident(Some(&key), "min_len") {
                    out.min_len = Some(parse_expr_until_comma(&mut items));
                } else if is_ident(Some(&key), "max_len") {
                    out.max_len = Some(parse_expr_until_comma(&mut items));
                } else {
                    return Err((key.span(), "unknown option in `#[arg(...)]`"));
                }
            }
            if let Some(sep) = items.next()
                && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
            {
                return Err((sep.span(), "expected `,` between `#[arg(...)]` options"));
            }
        }
    }
    Ok(out)
}

fn parse_named_fields(group: &Group) -> Result<Vec<ParsedField>, Error> {
    let mut items = group.stream().into_iter().peekable();
    let mut fields = Vec::new();
    let mut seen_names = BTreeSet::new();
    let mut saw_optional = false;

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(field_ident)) = items.next() else {
            return Err((
                group.span(),
                "expected named field in SlashCommands variant",
            ));
        };
        if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return Err((field_ident.span(), "expected `:` after field name"));
        }
        let ty = collect_type_until_comma(&mut items);
        if ty.is_empty() {
            return Err((field_ident.span(), "expected field type"));
        }
        if let Some(sep) = items.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((sep.span(), "expected `,` after field type"));
        }

        let opts = parse_arg_opts(&attrs)?;
        let wire_name = opts
            .name
            .clone()
            .unwrap_or_else(|| to_kebab_or_snake(&field_ident.to_string()));
        if !is_valid_discord_ident(&wire_name) {
            return Err((
                field_ident.span(),
                "Discord slash option name must be 1..=32 lowercase chars, digits, `-`, or `_`",
            ));
        }
        if !seen_names.insert(wire_name.clone()) {
            return Err((field_ident.span(), "duplicate slash command option name"));
        }
        if let Some(desc) = &opts.description
            && (desc.is_empty() || desc.chars().count() > MAX_DESCRIPTION_LEN)
        {
            return Err((
                field_ident.span(),
                "Discord option description must be 1..=100 characters",
            ));
        }

        let optional_inner = strip_option_type(&ty);
        if optional_inner.is_some() {
            saw_optional = true;
        } else if saw_optional {
            return Err((
                field_ident.span(),
                "Discord requires all mandatory slash command options to appear before optional `Option<T>` options; move this required field above optional fields",
            ));
        }

        fields.push(ParsedField {
            ident: field_ident.to_string(),
            wire_name,
            ty,
            optional_inner,
            opts,
        });
    }

    if fields.len() > MAX_OPTIONS {
        return Err((
            group.span(),
            "Discord slash commands allow at most 25 options per command",
        ));
    }
    Ok(fields)
}

enum VariantPayload {
    Unit,
    Named(Vec<ParsedField>),
    SubCommands(String),
}

enum SubPayload {
    Unit,
    Named(Vec<ParsedField>),
    Group(String),
}

#[expect(
    clippy::too_many_lines,
    reason = "parses SlashCommands enum variants, validates Discord limits, and emits spec + parser impl"
)]
pub(crate) fn expand_slash_commands(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let container = parse_slash_container_opts(&mut tokens)?;
    skip_visibility(&mut tokens);

    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "SlashCommands can only be derived for an enum",
        ));
    };
    if kw.to_string() != "enum" {
        return Err((kw.span(), "SlashCommands can only be derived for an enum"));
    }
    let Some(TokenTree::Ident(enum_name)) = tokens.next() else {
        return Err((kw.span(), "expected enum name"));
    };
    let Some(TokenTree::Group(body)) = tokens.next() else {
        return Err((enum_name.span(), "expected enum body `{ ... }`"));
    };
    if body.delimiter() != Delimiter::Brace {
        return Err((body.span(), "expected enum body `{ ... }`"));
    }

    let cp = &container.crate_path;
    let mut items = body.stream().into_iter().peekable();
    let mut seen_cmds = BTreeSet::new();
    let mut spec_entries = String::new();
    let mut parse_arms = String::new();
    let mut count = 0_usize;

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected SlashCommands enum variant"));
        };
        let payload = match items.peek() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => {
                let Some(TokenTree::Group(g)) = items.next() else {
                    return Err((variant.span(), "expected struct variant fields"));
                };
                VariantPayload::Named(parse_named_fields(&g)?)
            }
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
                let Some(TokenTree::Group(g)) = items.next() else {
                    return Err((variant.span(), "expected tuple variant type"));
                };
                VariantPayload::SubCommands(parse_single_tuple_type(&g)?)
            }
            Some(TokenTree::Group(g)) => {
                return Err((
                    g.span(),
                    "SlashCommands variants must be unit, named-field struct, or single-field subcommand tuple variants",
                ));
            }
            _ => VariantPayload::Unit,
        };
        if let Some(sep) = items.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                sep.span(),
                "SlashCommands variants cannot have explicit discriminants",
            ));
        }

        let vopts = parse_slash_variant_opts(&attrs)?;
        let cmd_name = vopts
            .name
            .clone()
            .unwrap_or_else(|| to_kebab_or_snake(&variant.to_string()));
        if !is_valid_discord_ident(&cmd_name) {
            return Err((
                variant.span(),
                "Discord slash command name must be 1..=32 lowercase chars, digits, `-`, or `_`; rename the variant or set `#[command(name = \"lowercase_name\")]`",
            ));
        }
        if let Some(group_name) = &vopts.group
            && !is_valid_discord_ident(group_name)
        {
            return Err((
                variant.span(),
                "Discord subcommand group name must be 1..=32 lowercase chars, digits, `-`, or `_`",
            ));
        }
        let desc = vopts
            .description
            .clone()
            .unwrap_or_else(|| format!("Run /{cmd_name}"));
        if desc.is_empty() || desc.chars().count() > MAX_DESCRIPTION_LEN {
            return Err((
                variant.span(),
                "Discord slash command description must be 1..=100 characters",
            ));
        }
        if !seen_cmds.insert(cmd_name.clone()) {
            return Err((variant.span(), "duplicate slash command name"));
        }

        // Build option specs and parse expressions for this variant
        let mut opt_specs = String::new();
        let mut field_inits = String::new();
        let options_vec_expr = match &payload {
            VariantPayload::SubCommands(sub_ty) => {
                format!("<{sub_ty} as {cp}::command::SlashSubCommands>::subcommand_specs()")
            }
            VariantPayload::Unit => String::from("::std::vec::Vec::new()"),
            VariantPayload::Named(field_list) => {
                for f in field_list {
                    let wlit = Literal::string(&f.wire_name);
                    let dlit =
                        Literal::string(f.opts.description.as_deref().unwrap_or(&f.wire_name));
                    let arg_ty = f.optional_inner.as_deref().unwrap_or(&f.ty);
                    let required = f.optional_inner.is_none();
                    let ac = f.opts.autocomplete;
                    let min_v = f
                        .opts
                        .min
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some(({v}) as f64)"));
                    let max_v = f
                        .opts
                        .max
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some(({v}) as f64)"));
                    let min_l = f
                        .opts
                        .min_len
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some({v})"));
                    let max_l = f
                        .opts
                        .max_len
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some({v})"));
                    let _ = write!(
                        opt_specs,
                        "{cp}::command::SlashOptionSpec {{\
                            name: ::std::string::String::from({wlit}),\
                            description: ::std::string::String::from({dlit}),\
                            kind: <{arg_ty} as {cp}::command::SlashArg>::OPTION_TYPE,\
                            required: {required},\
                            autocomplete: {ac},\
                            choices: <{arg_ty} as {cp}::command::SlashArg>::choices(),\
                            min_value: {min_v},\
                            max_value: {max_v},\
                            min_length: {min_l},\
                            max_length: {max_l},\
                            options: ::std::vec::Vec::new(),\
                            name_localizations: ::std::collections::BTreeMap::new(),\
                            description_localizations: ::std::collections::BTreeMap::new(),\
                        }},"
                    );
                    let fident = &f.ident;
                    if required {
                        let _ = write!(
                            field_inits,
                            "{fident}: {cp}::command::parse_required_option::<{arg_ty}>(options, {wlit}, resolved)?,"
                        );
                    } else {
                        let _ = write!(
                            field_inits,
                            "{fident}: {cp}::command::parse_optional_option::<{arg_ty}>(options, {wlit}, resolved)?,"
                        );
                    }
                }
                format!("::std::vec![{opt_specs}]")
            }
        };

        let cmd_lit = Literal::string(&cmd_name);
        let desc_lit = Literal::string(&desc);
        let perms_expr = vopts
            .permissions
            .as_deref()
            .map_or_else(|| "None".to_owned(), |p| format!("Some({p})"));
        let ctx_expr = vopts
            .contexts
            .as_deref()
            .or(container.default_contexts.as_deref())
            .map_or_else(
                || "None".to_owned(),
                |c| format!("Some(::std::vec::Vec::from({c}))"),
            );
        let int_expr = vopts
            .integration_types
            .as_deref()
            .or(container.default_integration_types.as_deref())
            .map_or_else(
                || "None".to_owned(),
                |c| format!("Some(::std::vec::Vec::from({c}))"),
            );
        let nsfw = vopts.nsfw;

        let _ = write!(
            spec_entries,
            "{cp}::command::SlashCommandSpec {{\
                name: ::std::string::String::from({cmd_lit}),\
                description: ::std::string::String::from({desc_lit}),\
                kind: {cp}::command::CommandKind::ChatInput,\
                options: {options_vec_expr},\
                default_member_permissions: {perms_expr},\
                integration_types: {int_expr},\
                contexts: {ctx_expr},\
                nsfw: {nsfw},\
                name_localizations: ::std::collections::BTreeMap::new(),\
                description_localizations: ::std::collections::BTreeMap::new(),\
            }},"
        );

        let vident = variant.to_string();
        match &payload {
            VariantPayload::Named(_) => {
                let _ = write!(
                    parse_arms,
                    "{cmd_lit} => ::core::result::Result::Ok(Self::{vident} {{ {field_inits} }}),"
                );
            }
            VariantPayload::SubCommands(sub_ty) => {
                let _ = write!(
                    parse_arms,
                    "{cmd_lit} => ::core::result::Result::Ok(Self::{vident}(<{sub_ty} as {cp}::command::SlashSubCommands>::parse_subcommand(options, resolved)?)),"
                );
            }
            VariantPayload::Unit => {
                let _ = write!(
                    parse_arms,
                    "{cmd_lit} => ::core::result::Result::Ok(Self::{vident}),"
                );
            }
        }
        count += 1;
    }

    if count == 0 {
        return Err((enum_name.span(), "SlashCommands needs at least one variant"));
    }

    let code = format!(
        "impl {cp}::command::SlashCommands for {enum_name} {{\
            fn command_specs() -> ::std::vec::Vec<{cp}::command::SlashCommandSpec> {{\
                ::std::vec![{spec_entries}]\
            }}\
            fn parse_interaction(\
                name: &str,\
                options: &[::serde_json::Value],\
                resolved: ::core::option::Option<&::serde_json::Value>,\
            ) -> ::core::result::Result<Self, {cp}::command::CommandParseError> {{\
                let _ = (options, resolved);\
                match name {{\
                    {parse_arms}\
                    other => ::core::result::Result::Err({cp}::command::CommandParseError::UnknownCommand(::std::string::String::from(other))),\
                }}\
            }}\
        }}"
    );
    code.parse()
        .map_err(|_| (enum_name.span(), "internal SlashCommands codegen failure"))
}

#[expect(
    clippy::too_many_lines,
    reason = "parses SlashChoice enum variants, checks Discord 1..=25 choice limit, and emits SlashChoice + SlashArg"
)]
pub(crate) fn expand_slash_choice(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let mut crate_path = default_discord_crate_path();
    for attr in attributes(&mut tokens) {
        let mut args = attr.stream().into_iter().peekable();
        if !is_ident(args.peek(), "choice") {
            continue;
        }
        args.next();
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err((attr.span(), "expected `#[choice(crate = ...)]`"));
        };
        let mut items = group.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if is_ident(Some(&key), "crate") {
                if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    return Err((key.span(), "expected `=` after `crate`"));
                }
                crate_path = parse_crate_opt_stream(&mut items);
            } else {
                return Err((key.span(), "unknown container option in `#[choice(...)]`"));
            }
            let _ = items.next();
        }
    }

    skip_visibility(&mut tokens);
    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "SlashChoice can only be derived for a unit enum",
        ));
    };
    if kw.to_string() != "enum" {
        return Err((kw.span(), "SlashChoice can only be derived for a unit enum"));
    }
    let Some(TokenTree::Ident(enum_name)) = tokens.next() else {
        return Err((kw.span(), "expected enum name"));
    };
    let Some(TokenTree::Group(body)) = tokens.next() else {
        return Err((enum_name.span(), "expected enum body `{ ... }`"));
    };

    let mut items = body.stream().into_iter().peekable();
    let mut choices_code = String::new();
    let mut decode_arms = String::new();
    let mut seen_values = BTreeSet::new();
    let mut count = 0_usize;

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected SlashChoice variant"));
        };
        if let Some(TokenTree::Group(g)) = items.peek() {
            return Err((
                g.span(),
                "SlashChoice variants must be fieldless unit variants",
            ));
        }
        if let Some(sep) = items.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                sep.span(),
                "SlashChoice variants cannot have explicit discriminants",
            ));
        }

        let mut display_name: Option<String> = None;
        let mut wire_val: Option<String> = None;
        for attr in &attrs {
            let mut a = attr.stream().into_iter().peekable();
            if !is_ident(a.peek(), "choice") {
                continue;
            }
            a.next();
            let Some(TokenTree::Group(g)) = a.next() else {
                return Err((attr.span(), "expected `#[choice(...)]`"));
            };
            let mut inner = g.stream().into_iter().peekable();
            while let Some(key) = inner.next() {
                if !matches!(inner.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                    return Err((key.span(), "expected `=` after option name"));
                }
                let Some(val) = inner.next() else {
                    return Err((key.span(), "expected string literal"));
                };
                let s = parse_string_literal(&val)?;
                if is_ident(Some(&key), "name") {
                    display_name = Some(s);
                } else if is_ident(Some(&key), "value") {
                    wire_val = Some(s);
                } else {
                    return Err((key.span(), "unknown option in `#[choice(...)]`"));
                }
                let _ = inner.next();
            }
        }

        let vident = variant.to_string();
        let dname = display_name.unwrap_or_else(|| vident.clone());
        let wval = wire_val.unwrap_or_else(|| to_kebab_or_snake(&vident));
        if dname.is_empty() || dname.chars().count() > MAX_DESCRIPTION_LEN {
            return Err((variant.span(), "Discord choice name must be 1..=100 chars"));
        }
        if wval.is_empty() || wval.chars().count() > MAX_DESCRIPTION_LEN {
            return Err((variant.span(), "Discord choice value must be 1..=100 chars"));
        }
        if !seen_values.insert(wval.clone()) {
            return Err((variant.span(), "duplicate SlashChoice wire value"));
        }

        let dlit = Literal::string(&dname);
        let wlit = Literal::string(&wval);
        let _ = write!(
            choices_code,
            "{crate_path}::command::SlashOptionChoice {{\
                name: ::std::string::String::from({dlit}),\
                value: ::serde_json::Value::String(::std::string::String::from({wlit})),\
                name_localizations: ::std::collections::BTreeMap::new(),\
            }},"
        );
        let _ = write!(
            decode_arms,
            "{wlit} => ::core::option::Option::Some(Self::{vident}),"
        );
        count += 1;
    }

    if count == 0 || count > MAX_CHOICES {
        return Err((
            enum_name.span(),
            "SlashChoice enum must declare between 1 and 25 variants",
        ));
    }

    let code = format!(
        "impl {crate_path}::command::SlashChoice for {enum_name} {{\
            fn choices() -> ::std::vec::Vec<{crate_path}::command::SlashOptionChoice> {{\
                ::std::vec![{choices_code}]\
            }}\
            fn from_choice_value(val: &::serde_json::Value) -> ::core::option::Option<Self> {{\
                match val.as_str()? {{\
                    {decode_arms}\
                    _ => ::core::option::Option::None,\
                }}\
            }}\
        }}\
        impl {crate_path}::command::SlashArg for {enum_name} {{\
            const OPTION_TYPE: {crate_path}::command::SlashOptionType = {crate_path}::command::SlashOptionType::String;\
            fn choices() -> ::std::vec::Vec<{crate_path}::command::SlashOptionChoice> {{\
                <Self as {crate_path}::command::SlashChoice>::choices()\
            }}\
            fn parse_option(\
                value: &::serde_json::Value,\
                _resolved: ::core::option::Option<&::serde_json::Value>,\
            ) -> ::core::result::Result<Self, {crate_path}::command::CommandParseError> {{\
                <Self as {crate_path}::command::SlashChoice>::from_choice_value(value)\
                    .ok_or_else(|| {crate_path}::command::CommandParseError::InvalidChoice(value.to_string()))\
            }}\
        }}"
    );
    code.parse()
        .map_err(|_| (enum_name.span(), "internal SlashChoice codegen failure"))
}

#[expect(
    clippy::too_many_lines,
    reason = "parses ContextCommands User/Message enum variants and emits registration specs + parser"
)]
pub(crate) fn expand_context_commands(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let mut crate_path = default_discord_crate_path();
    for attr in attributes(&mut tokens) {
        let mut args = attr.stream().into_iter().peekable();
        if !is_ident(args.peek(), "context") {
            continue;
        }
        args.next();
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err((attr.span(), "expected `#[context(crate = ...)]`"));
        };
        let mut items = group.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if is_ident(Some(&key), "crate") {
                let _ = items.next();
                crate_path = parse_crate_opt_stream(&mut items);
            } else {
                return Err((key.span(), "unknown container option in `#[context(...)]`"));
            }
            let _ = items.next();
        }
    }

    skip_visibility(&mut tokens);
    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "ContextCommands can only be derived for an enum",
        ));
    };
    if kw.to_string() != "enum" {
        return Err((kw.span(), "ContextCommands can only be derived for an enum"));
    }
    let Some(TokenTree::Ident(enum_name)) = tokens.next() else {
        return Err((kw.span(), "expected enum name"));
    };
    let Some(TokenTree::Group(body)) = tokens.next() else {
        return Err((enum_name.span(), "expected enum body `{ ... }`"));
    };

    let mut items = body.stream().into_iter().peekable();
    let mut specs = String::new();
    let mut arms = String::new();
    let mut seen = BTreeSet::new();
    let mut count = 0_usize;

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected ContextCommands variant"));
        };
        let has_tuple = match items.peek() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
                let _ = items.next();
                true
            }
            _ => false,
        };
        let _ = items.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));

        let mut kind: Option<u8> = None;
        let mut name: Option<String> = None;
        for attr in &attrs {
            let mut a = attr.stream().into_iter().peekable();
            if !is_ident(a.peek(), "context") {
                continue;
            }
            a.next();
            let Some(TokenTree::Group(g)) = a.next() else {
                return Err((
                    attr.span(),
                    "expected `#[context(user|message, name = \"...\")]`",
                ));
            };
            let mut inner = g.stream().into_iter().peekable();
            while let Some(key) = inner.next() {
                if is_ident(Some(&key), "user") {
                    kind = Some(2);
                } else if is_ident(Some(&key), "message") {
                    kind = Some(3);
                } else if is_ident(Some(&key), "name") {
                    if !matches!(inner.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                        return Err((key.span(), "expected `=` after `name`"));
                    }
                    let Some(v) = inner.next() else {
                        return Err((key.span(), "expected string literal for `name`"));
                    };
                    name = Some(parse_string_literal(&v)?);
                } else {
                    return Err((key.span(), "unknown option in `#[context(...)]`"));
                }
                let _ = inner.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
            }
        }

        let kind_num = kind.ok_or((
            variant.span(),
            "ContextCommands variant must specify `#[context(user, ...)]` or `#[context(message, ...)]`",
        ))?;
        let display = name.unwrap_or_else(|| variant.to_string());
        if display.is_empty() || display.chars().count() > MAX_COMMAND_NAME_LEN {
            return Err((
                variant.span(),
                "Discord context menu command name must be 1..=32 characters",
            ));
        }
        if !seen.insert((kind_num, display.clone())) {
            return Err((variant.span(), "duplicate ContextCommands entry"));
        }

        let kind_expr = if kind_num == 2 {
            format!("{crate_path}::command::CommandKind::User")
        } else {
            format!("{crate_path}::command::CommandKind::Message")
        };
        let dlit = Literal::string(&display);
        let _ = write!(
            specs,
            "{crate_path}::command::SlashCommandSpec {{\
                name: ::std::string::String::from({dlit}),\
                description: ::std::string::String::new(),\
                kind: {kind_expr},\
                options: ::std::vec::Vec::new(),\
                default_member_permissions: ::core::option::Option::None,\
                integration_types: ::core::option::Option::None,\
                contexts: ::core::option::Option::None,\
                nsfw: false,\
                name_localizations: ::std::collections::BTreeMap::new(),\
                description_localizations: ::std::collections::BTreeMap::new(),\
            }},"
        );
        let vident = variant.to_string();
        if has_tuple {
            let _ = write!(
                arms,
                "({kind_num}, {dlit}) => ::core::result::Result::Ok(Self::{vident}(target_id.into())),"
            );
        } else {
            let _ = write!(
                arms,
                "({kind_num}, {dlit}) => ::core::result::Result::Ok(Self::{vident}),"
            );
        }
        count += 1;
    }

    if count == 0 {
        return Err((
            enum_name.span(),
            "ContextCommands needs at least one variant",
        ));
    }

    let code = format!(
        "impl {crate_path}::command::ContextCommands for {enum_name} {{\
            fn command_specs() -> ::std::vec::Vec<{crate_path}::command::SlashCommandSpec> {{\
                ::std::vec![{specs}]\
            }}\
            fn parse_context(\
                kind: u8,\
                name: &str,\
                target_id: {crate_path}::types::Snowflake,\
            ) -> ::core::result::Result<Self, {crate_path}::command::CommandParseError> {{\
                let _ = target_id;\
                match (kind, name) {{\
                    {arms}\
                    _ => ::core::result::Result::Err({crate_path}::command::CommandParseError::UnknownCommand(::std::string::String::from(name))),\
                }}\
            }}\
        }}"
    );
    code.parse()
        .map_err(|_| (enum_name.span(), "internal ContextCommands codegen failure"))
}

/// Expand `#[derive(SlashSubCommands)]` for nested Discord `SubCommand` (`type: 1`) and
/// `SubCommandGroup` (`type: 2`) enums.
#[expect(
    clippy::too_many_lines,
    reason = "parses nested SubCommand and SubCommandGroup variants and emits SlashSubCommands impl"
)]
pub(crate) fn expand_slash_subcommands(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let container = parse_slash_container_opts(&mut tokens)?;
    skip_visibility(&mut tokens);

    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "SlashSubCommands can only be derived for an enum",
        ));
    };
    if kw.to_string() != "enum" {
        return Err((
            kw.span(),
            "SlashSubCommands can only be derived for an enum",
        ));
    }
    let Some(TokenTree::Ident(enum_name)) = tokens.next() else {
        return Err((kw.span(), "expected enum name"));
    };
    let Some(TokenTree::Group(body)) = tokens.next() else {
        return Err((enum_name.span(), "expected enum body `{ ... }`"));
    };
    if body.delimiter() != Delimiter::Brace {
        return Err((body.span(), "expected enum body `{ ... }`"));
    }

    let cp = &container.crate_path;
    let mut items = body.stream().into_iter().peekable();
    let mut seen_names = BTreeSet::new();
    let mut spec_entries = String::new();
    let mut parse_arms = String::new();
    let mut count = 0_usize;

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected SlashSubCommands enum variant"));
        };
        let payload = match items.peek() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => {
                let Some(TokenTree::Group(g)) = items.next() else {
                    return Err((variant.span(), "expected struct variant fields"));
                };
                SubPayload::Named(parse_named_fields(&g)?)
            }
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
                let Some(TokenTree::Group(g)) = items.next() else {
                    return Err((variant.span(), "expected subcommand group inner enum"));
                };
                SubPayload::Group(parse_single_tuple_type(&g)?)
            }
            Some(TokenTree::Group(g)) => {
                return Err((
                    g.span(),
                    "SlashSubCommands variants must be unit, named-field struct, or single-field group tuple variants",
                ));
            }
            _ => SubPayload::Unit,
        };
        if let Some(sep) = items.next()
            && !matches!(&sep, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                sep.span(),
                "SlashSubCommands variants cannot have explicit discriminants",
            ));
        }

        let vopts = parse_slash_variant_opts(&attrs)?;
        let sub_name = vopts
            .name
            .clone()
            .unwrap_or_else(|| to_kebab_or_snake(&variant.to_string()));
        if !is_valid_discord_ident(&sub_name) {
            return Err((
                variant.span(),
                "Discord subcommand name must be 1..=32 lowercase chars, digits, `-`, or `_`",
            ));
        }
        let desc = vopts
            .description
            .clone()
            .unwrap_or_else(|| format!("Run {sub_name}"));
        if desc.is_empty() || desc.chars().count() > MAX_DESCRIPTION_LEN {
            return Err((
                variant.span(),
                "Discord subcommand description must be 1..=100 characters",
            ));
        }
        if !seen_names.insert(sub_name.clone()) {
            return Err((variant.span(), "duplicate subcommand name"));
        }

        let sub_lit = Literal::string(&sub_name);
        let desc_lit = Literal::string(&desc);
        let vident = variant.to_string();

        match payload {
            SubPayload::Group(inner_ty) => {
                let _ = write!(
                    spec_entries,
                    "{cp}::command::SlashOptionSpec {{\
                        name: ::std::string::String::from({sub_lit}),\
                        description: ::std::string::String::from({desc_lit}),\
                        kind: {cp}::command::SlashOptionType::SubCommandGroup,\
                        required: false,\
                        autocomplete: false,\
                        choices: ::std::vec::Vec::new(),\
                        min_value: ::core::option::Option::None,\
                        max_value: ::core::option::Option::None,\
                        min_length: ::core::option::Option::None,\
                        max_length: ::core::option::Option::None,\
                        options: <{inner_ty} as {cp}::command::SlashSubCommands>::subcommand_specs(),\
                        name_localizations: ::std::collections::BTreeMap::new(),\
                        description_localizations: ::std::collections::BTreeMap::new(),\
                    }},"
                );
                let _ = write!(
                    parse_arms,
                    "{sub_lit} => ::core::result::Result::Ok(Self::{vident}(<{inner_ty} as {cp}::command::SlashSubCommands>::parse_subcommand(nested, resolved)?)),"
                );
            }
            SubPayload::Unit => {
                let _ = write!(
                    spec_entries,
                    "{cp}::command::SlashOptionSpec {{\
                        name: ::std::string::String::from({sub_lit}),\
                        description: ::std::string::String::from({desc_lit}),\
                        kind: {cp}::command::SlashOptionType::SubCommand,\
                        required: false,\
                        autocomplete: false,\
                        choices: ::std::vec::Vec::new(),\
                        min_value: ::core::option::Option::None,\
                        max_value: ::core::option::Option::None,\
                        min_length: ::core::option::Option::None,\
                        max_length: ::core::option::Option::None,\
                        options: ::std::vec::Vec::new(),\
                        name_localizations: ::std::collections::BTreeMap::new(),\
                        description_localizations: ::std::collections::BTreeMap::new(),\
                    }},"
                );
                let _ = write!(
                    parse_arms,
                    "{sub_lit} => ::core::result::Result::Ok(Self::{vident}),"
                );
            }
            SubPayload::Named(field_list) => {
                let mut opt_specs = String::new();
                let mut field_inits = String::new();
                for f in &field_list {
                    let wlit = Literal::string(&f.wire_name);
                    let dlit =
                        Literal::string(f.opts.description.as_deref().unwrap_or(&f.wire_name));
                    let arg_ty = f.optional_inner.as_deref().unwrap_or(&f.ty);
                    let required = f.optional_inner.is_none();
                    let ac = f.opts.autocomplete;
                    let min_v = f
                        .opts
                        .min
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some(({v}) as f64)"));
                    let max_v = f
                        .opts
                        .max
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some(({v}) as f64)"));
                    let min_l = f
                        .opts
                        .min_len
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some({v})"));
                    let max_l = f
                        .opts
                        .max_len
                        .as_deref()
                        .map_or_else(|| "None".to_owned(), |v| format!("Some({v})"));
                    let _ = write!(
                        opt_specs,
                        "{cp}::command::SlashOptionSpec {{\
                            name: ::std::string::String::from({wlit}),\
                            description: ::std::string::String::from({dlit}),\
                            kind: <{arg_ty} as {cp}::command::SlashArg>::OPTION_TYPE,\
                            required: {required},\
                            autocomplete: {ac},\
                            choices: <{arg_ty} as {cp}::command::SlashArg>::choices(),\
                            min_value: {min_v},\
                            max_value: {max_v},\
                            min_length: {min_l},\
                            max_length: {max_l},\
                            options: ::std::vec::Vec::new(),\
                            name_localizations: ::std::collections::BTreeMap::new(),\
                            description_localizations: ::std::collections::BTreeMap::new(),\
                        }},"
                    );
                    let fident = &f.ident;
                    if required {
                        let _ = write!(
                            field_inits,
                            "{fident}: {cp}::command::parse_required_option::<{arg_ty}>(nested, {wlit}, resolved)?,"
                        );
                    } else {
                        let _ = write!(
                            field_inits,
                            "{fident}: {cp}::command::parse_optional_option::<{arg_ty}>(nested, {wlit}, resolved)?,"
                        );
                    }
                }
                let _ = write!(
                    spec_entries,
                    "{cp}::command::SlashOptionSpec {{\
                        name: ::std::string::String::from({sub_lit}),\
                        description: ::std::string::String::from({desc_lit}),\
                        kind: {cp}::command::SlashOptionType::SubCommand,\
                        required: false,\
                        autocomplete: false,\
                        choices: ::std::vec::Vec::new(),\
                        min_value: ::core::option::Option::None,\
                        max_value: ::core::option::Option::None,\
                        min_length: ::core::option::Option::None,\
                        max_length: ::core::option::Option::None,\
                        options: ::std::vec![{opt_specs}],\
                        name_localizations: ::std::collections::BTreeMap::new(),\
                        description_localizations: ::std::collections::BTreeMap::new(),\
                    }},"
                );
                let _ = write!(
                    parse_arms,
                    "{sub_lit} => ::core::result::Result::Ok(Self::{vident} {{ {field_inits} }}),"
                );
            }
        }
        count += 1;
    }

    if count == 0 || count > MAX_OPTIONS {
        return Err((
            enum_name.span(),
            "SlashSubCommands enum must declare between 1 and 25 variants",
        ));
    }

    let code = format!(
        "impl {cp}::command::SlashSubCommands for {enum_name} {{\
            fn subcommand_specs() -> ::std::vec::Vec<{cp}::command::SlashOptionSpec> {{\
                ::std::vec![{spec_entries}]\
            }}\
            fn parse_subcommand(\
                options: &[::serde_json::Value],\
                resolved: ::core::option::Option<&::serde_json::Value>,\
            ) -> ::core::result::Result<Self, {cp}::command::CommandParseError> {{\
                let (name, nested) = {cp}::command::extract_subcommand_option(options, 1)\
                    .or_else(|| {cp}::command::extract_subcommand_option(options, 2))\
                    .ok_or_else(|| {cp}::command::CommandParseError::MissingOption(::std::string::String::from(\"subcommand\")))?;\
                let _ = (nested, resolved);\
                match name {{\
                    {parse_arms}\
                    other => ::core::result::Result::Err({cp}::command::CommandParseError::UnknownCommand(::std::string::String::from(other))),\
                }}\
            }}\
        }}"
    );
    code.parse().map_err(|_| {
        (
            enum_name.span(),
            "internal SlashSubCommands codegen failure",
        )
    })
}
