//! Derive and declarative macros for Relega scenes, persistent flow steps,
//! typed bot commands, dialog forms, radio choices, strongly typed dialogs,
//! and typed AI agent tools.

mod actor;
mod agent_tool;
mod bot_commands;
mod callback_data;
mod dialog_dsl;
mod dialog_form;
mod discord_commands;
mod discord_custom_id;
mod discord_modal;
mod discord_ui;
mod durable_flow;
mod omni;
mod radio_choice;
mod translate;

use std::collections::BTreeSet;
use std::fmt::Write;
use std::iter::{Peekable, from_fn};

use proc_macro::token_stream::IntoIter;
use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

/// Derive `relega::scene::Scene` and a fieldless `<Name>Stage` enum.
///
/// Optional `#[scene(...)]` attributes:
/// - `#[scene(name = "admin_media")]` sets `Scene::NAME` used by `impl_scene!`
///   for `RouteMatch` diagnostics and tracing (defaults to the enum name).
/// - `#[scene(crate = alias)]` selects a renamed Relega facade.
///
/// Options can be combined in one attribute (`#[scene(name = "media", crate = alias)]`)
/// or written across separate attributes. The scene must be a non-generic enum
/// without explicit discriminants.
///
/// ```
/// # extern crate self as relega;
/// # pub mod scene {
/// #     pub trait Scene {
/// #         const NAME: &'static str = "";
/// #         type Stage;
/// #         fn stage(&self) -> Self::Stage;
/// #         fn stage_name(&self) -> &'static str { "" }
/// #     }
/// # }
/// # use scene::Scene;
/// use relega_macros::Scene;
///
/// #[derive(Scene, Default)]
/// #[scene(name = "admin_media")]
/// enum Media {
///     #[default]
///     Idle,
///     Upload { album: String },
///     Confirm(i64),
/// }
///
/// fn main() {
///     assert_eq!(Media::NAME, "admin_media");
///     assert_eq!(Media::default().stage(), MediaStage::Idle);
///     let state = Media::Upload { album: "Summer".into() };
///     assert_eq!(state.stage(), MediaStage::Upload);
///     assert!(matches!(state, Media::Upload { album } if album == "Summer"));
///     assert_eq!(Media::Confirm(42).stage(), MediaStage::Confirm);
/// }
/// ```
///
/// ```compile_fail
/// use relega_macros::Scene;
/// #[derive(Scene)]
/// struct NotAnEnum;
/// ```
///
/// ```compile_fail
/// use relega_macros::Scene;
/// #[derive(Scene)]
/// #[scene(name = "")]
/// enum EmptyName { Idle }
/// ```
#[proc_macro_derive(Scene, attributes(scene))]
pub fn derive_scene(input: TokenStream) -> TokenStream {
    expand(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

type Tokens = Peekable<IntoIter>;
type Error = (Span, &'static str);

fn diagnostic(span: Span, message: &str) -> TokenStream {
    let literal = TokenTree::Literal(Literal::string(message));
    let mut group = Group::new(Delimiter::Brace, literal.into());
    group.set_span(span);
    [
        TokenTree::Ident(Ident::new("compile_error", span)),
        TokenTree::Punct(Punct::new('!', Spacing::Alone)),
        TokenTree::Group(group),
    ]
    .into_iter()
    .collect()
}

pub(crate) fn is_ident(token: Option<&TokenTree>, name: &str) -> bool {
    matches!(token, Some(TokenTree::Ident(ident)) if ident.to_string() == name)
}

// Attribute arguments and variant payloads arrive as groups. Their internal
// commas, types and punctuation never participate in the outer grammar.
pub(crate) fn attributes<I: Iterator<Item = TokenTree>>(
    tokens: &mut Peekable<I>,
) -> impl Iterator<Item = Group> {
    from_fn(|| {
        tokens.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '#'))?;
        match tokens.next()? {
            TokenTree::Group(group) => Some(group),
            _ => None,
        }
    })
}

struct SceneOptions {
    facade: String,
    name: Option<String>,
}

fn scene_options(tokens: &mut Tokens) -> Result<SceneOptions, Error> {
    let mut path = None;
    let mut scene_name = None;
    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "scene") {
            continue;
        }
        let invalid = (
            attr.span(),
            "expected #[scene(name = \"...\" | crate = path)]",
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
                if path.replace(collected.to_string()).is_some() {
                    return Err((attr.span(), "duplicate #[scene(crate = ...)]"));
                }
            } else if is_ident(Some(&key), "name") {
                let Some(val) = items.next() else {
                    return Err(invalid);
                };
                let parsed = parse_string_literal(&val)?;
                if parsed.trim().is_empty() || parsed.contains('\0') {
                    return Err((
                        val.span(),
                        "#[scene(name = \"...\")] must be non-empty and contain no NUL bytes",
                    ));
                }
                if scene_name.replace(parsed).is_some() {
                    return Err((attr.span(), "duplicate #[scene(name = ...)]"));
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
    Ok(SceneOptions {
        facade: path.unwrap_or_else(|| "::relega".into()),
        name: scene_name,
    })
}

fn expand(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let options = scene_options(&mut tokens)?;
    let facade = options.facade;
    let mut vis = TokenStream::new();
    if let Some(public) = tokens.next_if(|t| is_ident(Some(t), "pub")) {
        vis.extend([public]);
        vis.extend(tokens.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        ));
    }
    let kind = tokens.next();
    if !is_ident(kind.as_ref(), "enum") {
        return Err((
            kind.as_ref().map_or_else(Span::call_site, TokenTree::span),
            "Scene can only be derived for an enum",
        ));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((Span::call_site(), "expected a scene name"));
    };
    let body = match tokens.next() {
        Some(TokenTree::Group(body)) if body.delimiter() == Delimiter::Brace => body,
        _ => {
            return Err((
                name.span(),
                "Scene requires a non-generic enum without a where clause",
            ));
        }
    };
    let stage = format!("{}Stage", name.to_string().trim_start_matches("r#"));
    let mut variants = String::new();
    let mut arms = String::new();
    let mut stage_name_arms = String::new();
    let mut items = body.stream().into_iter().peekable();
    while items.peek().is_some() {
        for _ in attributes(&mut items) {}
        let Some(TokenTree::Ident(id)) = items.next() else {
            return Err((body.span(), "expected a scene variant"));
        };
        items.next_if(|t| matches!(t, TokenTree::Group(_)));
        if let Some(token) = items.next()
            && !matches!(&token, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                token.span(),
                "Scene variants cannot have explicit discriminants",
            ));
        }

        let variant_label = id.to_string();
        let variant_lit = Literal::string(variant_label.trim_start_matches("r#")).to_string();
        // A struct pattern with '..' also matches unit and tuple variants.
        let _ = write!(variants, "#[doc = \"Stage for {name}::{id}.\"] {id},");
        let _ = write!(arms, "Self::{id} {{ .. }} => {stage}::{id},");
        let _ = write!(stage_name_arms, "Self::{id} => {variant_lit},");
    }
    if variants.is_empty() {
        return Err((name.span(), "Scene needs at least one variant"));
    }
    let scene_name = options
        .name
        .unwrap_or_else(|| name.to_string().trim_start_matches("r#").to_owned());
    let scene_name_lit = Literal::string(&scene_name).to_string();
    format!(
        "#[doc = \"Routing key for {name}.\"]
         #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
         {vis} enum {stage} {{ {variants} }}
         impl {stage} {{
             #[doc = \"Static variant name for `{stage}`.\"]
             #[must_use]
             pub const fn as_str(self) -> &'static str {{
                 match self {{ {stage_name_arms} }}
             }}
         }}
         impl {facade}::scene::Scene for {name} {{
             const NAME: &'static str = {scene_name_lit};
             type Stage = {stage};
             fn stage(&self) -> {stage} {{ match self {{ {arms} }} }}
             fn stage_name(&self) -> &'static str {{ self.stage().as_str() }}
         }}"
    )
    .parse()
    .map_err(|_| (name.span(), "could not generate Scene implementation"))
}

/// Derive `relega_flow::FlowStep` and `wire_name_const` with explicit, refactor-safe
/// on-disk step names.
///
/// Every variant of the unit enum **must** carry `#[step("wire_name")]` with a unique,
/// non-empty string literal so renaming a Rust enum variant can never silently break
/// persisted flow records. Use `#[flow_step(crate = path)]` to target a re-export path
/// such as `#[flow_step(crate = relega::flow)]`.
///
/// ```
/// # pub mod relega_flow {
/// #     pub trait FlowStep: Copy + Eq + core::hash::Hash + Send + Sync + 'static {
/// #         const ALL_STEPS: &'static [Self];
/// #         const WIRE_NAMES: &'static [&'static str] = &[];
/// #         fn wire_name(self) -> &'static str;
/// #         fn from_wire_name(name: &str) -> Option<Self>;
/// #     }
/// # }
/// use relega_flow::FlowStep as _;
/// use relega_macros::FlowStep;
///
/// #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// #[flow_step(crate = relega_flow)]
/// enum RegisterStep {
///     #[step("ask_name")]
///     Name,
///     #[step("ask_phone")]
///     Phone,
///     #[step("confirm")]
///     Confirm,
/// }
///
/// fn main() {
///     assert_eq!(RegisterStep::Name.wire_name(), "ask_name");
///     assert_eq!(RegisterStep::from_wire_name("ask_phone"), Some(RegisterStep::Phone));
///     assert_eq!(RegisterStep::from_wire_name("unknown"), None);
///     assert_eq!(RegisterStep::ALL_STEPS.len(), 3);
/// }
/// ```
///
/// Missing `#[step("...")]` fails at compile time:
///
/// ```compile_fail
/// use relega_macros::FlowStep;
/// #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// enum Bad {
///     #[step("a")]
///     A,
///     B,
/// }
/// ```
///
/// Duplicate wire names fail at compile time:
///
/// ```compile_fail
/// use relega_macros::FlowStep;
/// #[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// enum Dup {
///     #[step("same")]
///     A,
///     #[step("same")]
///     B,
/// }
/// ```
#[proc_macro_derive(FlowStep, attributes(flow_step, step))]
pub fn derive_flow_step(input: TokenStream) -> TokenStream {
    expand_flow_step(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

fn flow_step_crate(tokens: &mut Tokens) -> Result<String, Error> {
    let mut path = None;
    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "flow_step") {
            continue;
        }
        let invalid = (attr.span(), "expected #[flow_step(crate = path)]");
        let Some(TokenTree::Group(options)) = args.next() else {
            return Err(invalid);
        };
        let mut options = options.stream().into_iter();
        if !is_ident(options.next().as_ref(), "crate")
            || !matches!(options.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=')
        {
            return Err(invalid);
        }
        let name: TokenStream = options.collect();
        if name.is_empty() || args.next().is_some() {
            return Err(invalid);
        }
        if path.replace(name.to_string()).is_some() {
            return Err((attr.span(), "duplicate #[flow_step(crate = ...)]"));
        }
    }
    Ok(path.unwrap_or_else(|| "::relega_flow".into()))
}

pub(crate) fn parse_string_literal(token: &TokenTree) -> Result<String, Error> {
    let TokenTree::Literal(lit) = token else {
        return Err((token.span(), "expected a string literal"));
    };
    let raw = lit.to_string();
    if let Some(after_r) = raw.strip_prefix('r') {
        let hashes = after_r.bytes().take_while(|&b| b == b'#').count();
        let rest = &after_r[hashes..];
        let suffix_len = 1 + hashes;
        if rest.starts_with('"')
            && rest.len() > suffix_len
            && rest.ends_with(&raw[1..=hashes + 1].chars().rev().collect::<String>())
        {
            return Ok(rest[1..rest.len() - suffix_len].to_owned());
        }
    }
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err((lit.span(), "expected a plain double-quoted string literal"));
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('0') => out.push('\0'),
                _ => {
                    return Err((lit.span(), "unsupported escape sequence in string literal"));
                }
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn extract_step_wire_name(variant_attrs: &[Group], variant_span: Span) -> Result<String, Error> {
    let mut found: Option<String> = None;
    for attr in variant_attrs {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "step") {
            continue;
        }
        let invalid = (attr.span(), "expected #[step(\"wire_name\")]");
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err(invalid);
        };
        if group.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
            return Err(invalid);
        }
        let mut inner = group.stream().into_iter();
        let Some(lit) = inner.next() else {
            return Err(invalid);
        };
        if inner.next().is_some() {
            return Err(invalid);
        }
        let name = parse_string_literal(&lit)?;
        if name.trim().is_empty() || name.contains('\0') {
            return Err((
                lit.span(),
                "#[step(\"...\")] wire name must be non-empty and contain no NUL bytes",
            ));
        }
        if found.replace(name).is_some() {
            return Err((attr.span(), "duplicate #[step(\"...\")] on variant"));
        }
    }
    found.ok_or((
        variant_span,
        "FlowStep requires an explicit #[step(\"wire_name\")] attribute on every variant",
    ))
}

fn expand_flow_step(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let crate_path = flow_step_crate(&mut tokens)?;
    let mut vis = TokenStream::new();
    if let Some(public) = tokens.next_if(|t| is_ident(Some(t), "pub")) {
        vis.extend([public]);
        vis.extend(tokens.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        ));
    }
    let kind = tokens.next();
    if !is_ident(kind.as_ref(), "enum") {
        return Err((
            kind.as_ref().map_or_else(Span::call_site, TokenTree::span),
            "FlowStep can only be derived for an enum",
        ));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((Span::call_site(), "expected a FlowStep enum name"));
    };
    let body = match tokens.next() {
        Some(TokenTree::Group(body)) if body.delimiter() == Delimiter::Brace => body,
        _ => {
            return Err((
                name.span(),
                "FlowStep requires a non-generic enum without a where clause",
            ));
        }
    };

    let mut seen_names = BTreeSet::new();
    let mut all_list = String::new();
    let mut wire_names = String::new();
    let mut to_wire_arms = String::new();
    let mut from_wire_arms = String::new();
    let mut items = body.stream().into_iter().peekable();

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected a FlowStep enum variant"));
        };
        if let Some(group) = items.next_if(|t| matches!(t, TokenTree::Group(_))) {
            return Err((
                group.span(),
                "FlowStep variants must be unit variants; store form fields in FlowInstance data",
            ));
        }
        if let Some(token) = items.next()
            && !matches!(&token, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                token.span(),
                "FlowStep variants cannot have explicit discriminants",
            ));
        }

        let wire = extract_step_wire_name(&attrs, variant.span())?;
        if !seen_names.insert(wire.clone()) {
            return Err((
                variant.span(),
                "duplicate #[step(\"...\")] wire name in FlowStep enum",
            ));
        }
        let escaped = format!("{wire:?}");
        let _ = write!(all_list, "Self::{variant},");
        let _ = write!(wire_names, "{escaped},");
        let _ = write!(to_wire_arms, "Self::{variant} => {escaped},");
        let _ = write!(
            from_wire_arms,
            "{escaped} => ::core::option::Option::Some(Self::{variant}),"
        );
    }

    if all_list.is_empty() {
        return Err((name.span(), "FlowStep needs at least one variant"));
    }

    format!(
        "impl {name} {{
             #[doc = \"Compile-time stable wire name for this step.\"]
             #[must_use]
             {vis} const fn wire_name_const(self) -> &'static str {{
                 match self {{ {to_wire_arms} }}
             }}
         }}
         impl {crate_path}::FlowStep for {name} {{
             const ALL_STEPS: &'static [Self] = &[{all_list}];
             const WIRE_NAMES: &'static [&'static str] = &[{wire_names}];
             fn wire_name(self) -> &'static str {{ self.wire_name_const() }}
             fn from_wire_name(name: &str) -> ::core::option::Option<Self> {{
                 match name {{
                     {from_wire_arms}
                     _ => ::core::option::Option::None,
                 }}
             }}
         }}"
    )
    .parse()
    .map_err(|_| (name.span(), "could not generate FlowStep implementation"))
}

/// Derive `relega_core::command::BotCommands` for a typed Telegram slash-command enum.
///
/// Unifies command matching, typed `FromStr` argument parsing, and `setMyCommands`
/// descriptions in a single enum.
///
/// Enum-level `#[command(...)]` options:
/// - `crate = path`: override the crate path (defaults to `::relega_core`; use
///   `#[command(crate = relega)]` when depending only on the umbrella `relega` crate).
/// - `rename_rule = "snake_case" | "lowercase"`: derive default command names from
///   variant identifiers (defaults to `"snake_case"`).
///
/// Variant-level options:
/// - Doc comments (`/// ...`) become the command's menu description in `DESCRIPTIONS`.
/// - `#[command(name = "...")]`: override the derived command name.
/// - `#[command(description = "...")]`: override the doc-comment description.
/// - `#[command(alias = "...")]`: register additional matching command names (repeatable).
/// - `#[command(hide)]`: parse the command normally but omit it from `DESCRIPTIONS`.
/// - `#[command(rest)]`: on a single-field tuple variant, pass the entire trimmed remainder
///   of the arguments into `FromStr` instead of splitting by whitespace.
///
/// Variant shapes:
/// - Unit (`Start`): matches `/start` (ignoring any trailing arguments).
/// - Single-field tuple (`Limit(u32)` or `Lang(Option<Locale>)`): parses one required or
///   optional whitespace-delimited token (or the whole remainder with `#[command(rest)]`).
/// - Multi-field tuple (`Move(i64, u32, Option<String>)`): parses whitespace-delimited
///   arguments in order; required arguments must precede optional `Option<T>` arguments.
///
/// ```
/// # pub mod relega_core {
/// #     pub mod command {
/// #         use core::str::{FromStr, SplitWhitespace};
/// #         #[derive(Debug, Clone, PartialEq, Eq)]
/// #         pub enum CommandArgsError { Missing(String), Invalid(String), Extra(String) }
/// #         pub trait BotCommands: Sized + Send + 'static {
/// #             const DESCRIPTIONS: &'static [(&'static str, &'static str)];
/// #             fn command_name(&self) -> &'static str;
/// #             fn command_names(&self) -> &'static [&'static str];
/// #             fn parse_command(name: &str, args: &str) -> Option<Result<Self, CommandArgsError>>;
/// #         }
/// #         pub fn normalize_cmd_buf<'a>(name: &str, buf: &'a mut [u8; 32]) -> Option<&'a str> {
/// #             let s = name.strip_prefix('/').unwrap_or(name);
/// #             if s.is_empty() || s.len() > 32 || !s.is_ascii() { return None; }
/// #             for (d, &b) in buf.iter_mut().zip(s.as_bytes()) { *d = b.to_ascii_lowercase(); }
/// #             core::str::from_utf8(&buf[..s.len()]).ok()
/// #         }
/// #         pub fn parse_command_arg<T: FromStr>(cmd: &str, args: &str) -> Result<T, CommandArgsError> {
/// #             let mut p = args.split_whitespace();
/// #             let v = parse_next_arg::<T>(cmd, &mut p)?;
/// #             ensure_no_extra_args(cmd, &mut p)?;
/// #             Ok(v)
/// #         }
/// #         pub fn parse_optional_command_arg<T: FromStr>(cmd: &str, args: &str) -> Result<Option<T>, CommandArgsError> {
/// #             let mut p = args.split_whitespace();
/// #             let v = parse_next_optional_arg::<T>(cmd, &mut p)?;
/// #             ensure_no_extra_args(cmd, &mut p)?;
/// #             Ok(v)
/// #         }
/// #         pub fn parse_rest_arg<T: FromStr>(cmd: &str, args: &str) -> Result<T, CommandArgsError> {
/// #             let t = args.trim();
/// #             if t.is_empty() { return Err(CommandArgsError::Missing(cmd.into())); }
/// #             t.parse().map_err(|_| CommandArgsError::Invalid(t.into()))
/// #         }
/// #         pub fn parse_next_arg<T: FromStr>(cmd: &str, p: &mut SplitWhitespace<'_>) -> Result<T, CommandArgsError> {
/// #             let t = p.next().ok_or_else(|| CommandArgsError::Missing(cmd.into()))?;
/// #             t.parse().map_err(|_| CommandArgsError::Invalid(t.into()))
/// #         }
/// #         pub fn parse_next_optional_arg<T: FromStr>(_cmd: &str, p: &mut SplitWhitespace<'_>) -> Result<Option<T>, CommandArgsError> {
/// #             match p.next() {
/// #                 None => Ok(None),
/// #                 Some(t) => t.parse().map(Some).map_err(|_| CommandArgsError::Invalid(t.into())),
/// #             }
/// #         }
/// #         pub fn ensure_no_extra_args(_cmd: &str, p: &mut SplitWhitespace<'_>) -> Result<(), CommandArgsError> {
/// #             if let Some(e) = p.next() { return Err(CommandArgsError::Extra(e.into())); }
/// #             Ok(())
/// #         }
/// #     }
/// # }
/// use relega_core::command::BotCommands as _;
/// use relega_macros::BotCommands;
///
/// #[derive(BotCommands, Debug, PartialEq, Eq)]
/// #[command(crate = relega_core)]
/// enum Cmd {
///     /// Open main menu
///     #[command(alias = "h")]
///     Start,
///     /// Switch UI language
///     Lang(Option<String>),
///     /// Echo the full rest of the line
///     #[command(rest)]
///     Say(String),
///     /// Hidden admin command
///     #[command(hide)]
///     DebugDump,
/// }
///
/// fn main() {
///     assert_eq!(Cmd::DESCRIPTIONS, &[
///         ("start", "Open main menu"),
///         ("lang", "Switch UI language"),
///         ("say", "Echo the full rest of the line"),
///     ]);
///     assert_eq!(Cmd::Start.command_name(), "start");
///     assert_eq!(Cmd::Start.command_names(), &["start", "h"]);
///     assert_eq!(Cmd::Lang(None).command_name(), "lang");
///     assert_eq!(Cmd::parse_command("START", ""), Some(Ok(Cmd::Start)));
///     assert_eq!(Cmd::parse_command("h", ""), Some(Ok(Cmd::Start)));
///     assert_eq!(Cmd::parse_command("lang", ""), Some(Ok(Cmd::Lang(None))));
///     assert_eq!(Cmd::parse_command("lang", "ru"), Some(Ok(Cmd::Lang(Some("ru".into())))));
///     assert_eq!(Cmd::parse_command("say", "hello world"), Some(Ok(Cmd::Say("hello world".into()))));
///     assert_eq!(Cmd::parse_command("debug_dump", ""), Some(Ok(Cmd::DebugDump)));
///     assert_eq!(Cmd::parse_command("unknown", ""), None);
/// }
/// ```
///
/// Duplicate command names fail at compile time:
///
/// ```compile_fail
/// use relega_macros::BotCommands;
/// #[derive(BotCommands)]
/// enum Dup {
///     Start,
///     #[command(name = "start")]
///     Other,
/// }
/// ```
///
/// Invalid Telegram command names fail at compile time:
///
/// ```compile_fail
/// use relega_macros::BotCommands;
/// #[derive(BotCommands)]
/// enum BadName {
///     #[command(name = "bad-name")]
///     Bad,
/// }
/// ```
///
/// Struct variants fail at compile time:
///
/// ```compile_fail
/// use relega_macros::BotCommands;
/// #[derive(BotCommands)]
/// enum BadShape {
///     Start { id: u32 },
/// }
/// ```
#[proc_macro_derive(BotCommands, attributes(command))]
pub fn derive_bot_commands(input: TokenStream) -> TokenStream {
    bot_commands::expand_bot_commands(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive `relega_core::keyboard::CallbackData` for a concrete struct or enum.
///
/// Container options (`#[callback(...)]`):
/// - `prefix = "..."` (required): non-empty namespace prefix (`1..=64` UTF-8 bytes, no overlap with separator).
/// - `separator = ":"` (optional): field delimiter (defaults to `":"`).
/// - `crate = relega_core` (optional): override path to the crate exposing `keyboard::CallbackData` (defaults to `::relega::telegram`).
///
/// Variant option:
/// - `#[callback(rename = "...")]` overrides the default `snake_case` wire tag on enum variants.
///
/// ```compile_fail
/// use relega_macros::CallbackData;
/// #[derive(CallbackData)]
/// #[callback(prefix = "a:b", separator = ":")]
/// struct BadPrefix;
/// ```
///
/// ```compile_fail
/// use relega_macros::CallbackData;
/// #[derive(CallbackData)]
/// #[callback(prefix = "p")]
/// enum DupWire {
///     Foo,
///     #[callback(rename = "foo")]
///     Bar,
/// }
/// ```
#[proc_macro_derive(CallbackData, attributes(callback))]
pub fn derive_callback_data(input: TokenStream) -> TokenStream {
    callback_data::expand_callback_data(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive `relega_flow::dialog::RadioChoice` and `RadioField` for a unit enum bound to
/// a `radio` widget (`widget radio("zone", bind = state.zone)`).
///
/// Every variant must carry `#[choice("wire_id")]` or `#[choice("wire_id", label = "i18n.key")]`.
/// Wire IDs are checked at compile time to be non-empty, unique, and free of `:`, `@`, or NUL.
#[proc_macro_derive(RadioChoice, attributes(choice))]
pub fn derive_radio_choice(input: TokenStream) -> TokenStream {
    radio_choice::expand_radio_choice(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive a compile-time-verified linear form dialog (`DialogForm` + `DialogSpec` +
/// `<Name>Step` + `<Name>Draft` + typestate `<Name>DialogBuilder`).
///
/// Enforces at compile time:
/// - non-empty refactor-safe `#[step("wire", ask = "...", err = "...")]` names with no `:`, `.`, `@`;
/// - 64-byte Telegram `callback_data` budget (including `@zzz` headroom and `n:back` / confirm);
/// - `args(earlier_field)` references only fields declared earlier in the form;
/// - complete, non-`Option` validated struct passed to `summary`, `on_confirm`, `on_done`,
///   and parent `on_sub_result`;
/// - typestate enforcement requiring `.summary(...).on_confirm(...)` when `confirm(...)` is declared;
/// - infallible `.finish()` without `.build().expect(...)`.
#[proc_macro_derive(DialogForm, attributes(form, step))]
pub fn derive_dialog_form(input: TokenStream) -> TokenStream {
    dialog_form::expand_dialog_form(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Declare a compile-time-verified interactive graph dialog.
///
/// Enforces at compile time:
/// 1. Scoped navigation `Nav<Step, Sub>` preventing jumps to foreign steps or unattached subdialogs.
/// 2. Per-window typed action enums `<Win>Act` (or `Infallible` when no `on` handlers exist)
///    with typed `ActionArg` decoding and `dead_code` detection for unrendered buttons.
/// 3. Exhaustive `FlowStep` coverage (either generating the enum inline or emitting an
///    exhaustive `#[deny(unreachable_patterns)]` match on an existing `FlowStep` enum).
/// 4. Compile-time `const` validation of all IDs, widget uniqueness, 64-byte callback budgets,
///    and cross-module nested subdialog budgets (`assert_sub_fits::<Sub>(ID)`).
/// 5. Declarative `bind = state.<field>` on prompts and widgets via `FieldSlot`, `CounterField`,
///    `RadioChoice`/`RadioField`, and `MultiSelectField`.
#[proc_macro]
pub fn dialog(input: TokenStream) -> TokenStream {
    dialog_dsl::expand_dialog_dsl(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Compile-time validated translation lookup against TOML, JSON, or Fluent (`.ftl`) locale files.
///
/// Validates at compile time that the key exists and all required `{placeholder}` / `{$var}`
/// arguments are supplied (with zero unknown extra arguments), and emits `include_bytes!` for
/// every locale file so Cargo recompiles when translations change.
///
/// Usage:
/// - `t!(scope, "welcome.greeting", name = user_name)`
/// - `t!((&catalog, "ru"), "welcome.greeting", name = user_name)`
/// - `t!(dir = "locales", (&catalog, "en"), "welcome.greeting", name = user_name)`
/// - Add `crate = relega` when depending only on the umbrella `relega` crate.
#[proc_macro]
pub fn t(input: TokenStream) -> TokenStream {
    translate::expand_translate(input, false)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Turn a Rust `impl` block into a typed Relega actor (`Plugin` + message/reply enums + typed `*Ref`).
///
/// Attribute options:
/// - `key = <Type>` (required): actor routing key type.
/// - `state = <Type>` (required): session/state type owned by each actor instance.
/// - `deps = <Type>` (optional, defaults to `()`): shared dependencies.
/// - `error = <Type>` (optional, defaults to `Infallible`): turn error type.
/// - `vis = <vis>` (optional, defaults to `pub(crate)`): visibility for generated items.
/// - `core_crate = <path>` / `tokio_crate = <path>`: crate path overrides.
/// - `generate_ref = false`: omit `relega_tokio::DynActors` client generation (for core-only actors).
///
/// Annotate methods with `#[ask]`, `#[ask(try)]`, `#[ask(change)]`, `#[tell]`, `#[tell(try)]`,
/// or `#[tell(change)]`. Special parameters `ctx`, `state` (`&S` or `&mut S` clone-on-write),
/// `deps`, and `key` are injected automatically (or explicitly via `#[ctx]`, `#[state]`, `#[deps]`,
/// `#[key]`).
#[proc_macro_attribute]
pub fn actor(attr: TokenStream, item: TokenStream) -> TokenStream {
    actor::expand_actor(attr, item).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Compile-time validated plural translation lookup against TOML, JSON, or Fluent (`.ftl`) files.
///
/// Usage:
/// - `t_plural!(scope, "items.count", count)`
/// - `t_plural!((&catalog, "ru"), "items.count", count, owner = name)`
/// - `t_plural!(dir = "locales", (&fluent, "ru"), "items-count", count)`
#[proc_macro]
pub fn t_plural(input: TokenStream) -> TokenStream {
    translate::expand_translate(input, true)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive strongly typed Discord Slash Commands (`SlashCommands`) with compile-time
/// validation of command/option names (`1..=32`), descriptions (`1..=100`), option caps (`<= 25`),
/// required-before-optional ordering, User-Installable Apps (`install` / `contexts`), and nested
/// `SubCommand` / `SubCommandGroup` tuple variants.
#[proc_macro_derive(SlashCommands, attributes(command, arg))]
pub fn derive_slash_commands(input: TokenStream) -> TokenStream {
    discord_commands::expand_slash_commands(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive nested Discord `SubCommand` (`type: 1`) and `SubCommandGroup` (`type: 2`) enums
/// (`SlashSubCommands`) embeddable inside `#[derive(SlashCommands)]` tuple variants.
#[proc_macro_derive(SlashSubCommands, attributes(command, arg))]
pub fn derive_slash_subcommands(input: TokenStream) -> TokenStream {
    discord_commands::expand_slash_subcommands(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive Discord static slash command option choices (`SlashChoice` + `SlashArg`, `1..=25` choices).
#[proc_macro_derive(SlashChoice, attributes(choice))]
pub fn derive_slash_choice(input: TokenStream) -> TokenStream {
    discord_commands::expand_slash_choice(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive Discord User and Message Context Menu commands (`ContextCommands`).
#[proc_macro_derive(ContextCommands, attributes(context))]
pub fn derive_context_commands(input: TokenStream) -> TokenStream {
    discord_commands::expand_context_commands(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive a compile-time-bounded Discord component `custom_id` codec (`<= 100` bytes).
#[proc_macro_derive(CustomId, attributes(custom_id))]
pub fn derive_custom_id(input: TokenStream) -> TokenStream {
    discord_custom_id::expand_custom_id(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive a compile-time-validated Discord Modals V2 form builder and typed submit decoder.
#[proc_macro_derive(DiscordModal, attributes(modal, field))]
pub fn derive_discord_modal(input: TokenStream) -> TokenStream {
    discord_modal::expand_discord_modal(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Build a compile-time-validated Discord Components V2 layout tree (`Vec<MessageComponent>`).
///
/// Rejects nested `container` blocks, `> 5` buttons in a `row`, `> 40` total components,
/// and invalid literal `custom_id` lengths at compile time.
#[proc_macro]
pub fn ui(input: TokenStream) -> TokenStream {
    discord_ui::expand_ui(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Build a compile-time-validated Discord `RichEmbed`.
#[proc_macro]
pub fn embed(input: TokenStream) -> TokenStream {
    discord_ui::expand_embed(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Build a Discord Markdown string with compile-time validated timestamp styles, mentions,
/// subtext (`-#`), spoilers, and formatting combinators.
#[proc_macro]
pub fn md(input: TokenStream) -> TokenStream {
    discord_ui::expand_md(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Declare a compile-time-validated live-message Discord Components V2 dialog with
/// `@<rev>` fenced button IDs, screen renderer, and Mermaid state graph export.
#[proc_macro]
pub fn discord_dialog(input: TokenStream) -> TokenStream {
    discord_ui::expand_discord_dialog(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive a cross-channel command enum (`relega_omni::OmniCommand`) shared simultaneously
/// across Telegram, Discord, and Web.
#[proc_macro_derive(OmniCommands, attributes(command, omni))]
pub fn derive_omni_commands(input: TokenStream) -> TokenStream {
    omni::expand_omni_commands(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Derive a typed multi-channel input form (`relega_omni::form::OmniFormSpec`) compiling to
/// Discord Modals V2 (`TextInput` + `StringSelect`), Web HTML forms, and Telegram step-by-step
/// prompts with compile-time validation of Discord's 5-field modal limit.
#[proc_macro_derive(OmniForm, attributes(omni_form, field))]
pub fn derive_omni_form(input: TokenStream) -> TokenStream {
    omni::expand_omni_form(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Declare a compile-time-validated multi-channel state-machine dialog implementing
/// `relega_omni::dialog::OmniDialog` with typed steps, fenced `@<rev>` actions, automatic
/// `back` stack navigation, typed `on form` handlers, `on text` handlers, and Mermaid export.
#[proc_macro]
pub fn omni_dialog(input: TokenStream) -> TokenStream {
    omni::expand_omni_dialog(input).unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Compile a linear imperative async dialog/workflow (`let`, `if`/`else`, `match`,
/// `while`/`loop`, `wait_text!`, `wait_action!`, `awakeable!`, `try_awakeable!`, `step!`,
/// `sleep!`) into a versioned serializable `relega_flow::DurableMachine`.
#[proc_macro]
pub fn durable_flow(input: TokenStream) -> TokenStream {
    durable_flow::expand_durable_flow_macro(input)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Attribute form of `durable_flow!` transforming an annotated async function into a
/// versioned serializable `relega_flow::DurableMachine`.
#[proc_macro_attribute]
pub fn durable_dialog(attr: TokenStream, item: TokenStream) -> TokenStream {
    durable_flow::expand_durable_dialog_attr(attr, item)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}

/// Turn a typed `async fn` into a companion `relega_agent::AgentTool` adapter struct.
///
/// Preserves the original `async fn` verbatim so it remains directly callable in tests,
/// and generates a companion `<PascalFnName>Tool` struct (or custom `struct_name`)
/// implementing `relega_agent::AgentTool` with JSON Schema generation via
/// `schemars::schema_for!` and typed `serde_json::from_value` decoding.
///
/// Optional comma-separated `key = value` arguments:
/// - `name = "tool_name"`: override the exposed tool name (defaults to the function name).
/// - `description = "..."`: override the LLM description (defaults to concatenated `///`
///   doc comments on the function; missing both fails at compile time).
/// - `idempotent = true | false`: mark whether retries are safe (defaults to `true`).
/// - `approval = "auto" | "self_user" | "any_operator"`: HITL approval policy (defaults
///   to `"auto"`, or `"self_user"` when a `Grant<ToolApproved>` parameter is present;
///   combining `approval = "auto"` with `Grant<ToolApproved>` fails at compile time).
/// - `approval_timeout_ms = 300000`: HITL approval timeout in milliseconds (defaults to
///   `300_000`, converted to `timeout_secs` on `ToolApprovalPolicy::RequireApproval`).
/// - `allow_edit_args = true | false`: allow approvers to edit arguments before execution
///   (defaults to `true`).
/// - `state = MyDeps`: hold `Arc<MyDeps>` inside the generated struct (providing
///   `pub fn new(state: Arc<MyDeps>) -> Self`) and inject `&*self.state` (or
///   `Arc::clone(&self.state)`) into the first parameter.
/// - `struct_name = CustomTool`: override the generated adapter struct name.
/// - `crate = path`: override the `relega_agent` crate path (defaults to `::relega_agent`).
///
/// ```
/// # extern crate self as relega_agent;
/// # extern crate self as serde_json;
/// # extern crate self as schemars;
/// # use std::future::Future;
/// # use std::pin::{Pin, pin};
/// # use std::sync::Arc;
/// # use std::task::{Context, Poll, Waker};
/// #
/// # pub type Value = String;
/// # pub fn to_value(s: String) -> Result<Value, &'static str> { Ok(s) }
/// # pub trait FromVal: Sized { fn from_val(v: Value) -> Result<Self, &'static str>; }
/// # pub fn from_value<T: FromVal>(v: Value) -> Result<T, &'static str> { T::from_val(v) }
/// # #[macro_export]
/// # macro_rules! json {
/// #     ($($tt:tt)*) => { String::from("{\"type\":\"object\"}") };
/// # }
/// # #[macro_export]
/// # macro_rules! schema_for {
/// #     ($ty:ty) => { format!("{{\"title\":\"{}\"}}", stringify!($ty)) };
/// # }
/// #
/// # pub type ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub struct ToolContext { pub run_id: String }
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub struct ToolOutput { pub content: String }
/// # impl ToolOutput { pub fn text(s: impl Into<String>) -> Self { Self { content: s.into() } } }
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub struct ToolError { pub message: String, pub ambiguous_effect: bool }
/// # impl ToolError {
/// #     pub fn definite(m: impl Into<String>) -> Self { Self { message: m.into(), ambiguous_effect: false } }
/// # }
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub enum ApprovalTarget {
/// #     SelfUser,
/// #     RoleGroup { role_id: String, allowed_users: Vec<String> },
/// # }
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub enum ToolApprovalPolicy {
/// #     AutoApprove,
/// #     RequireApproval { target: ApprovalTarget, timeout_secs: u64, allow_arg_edit: bool },
/// # }
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub struct ToolSchema {
/// #     pub name: String,
/// #     pub description: String,
/// #     pub parameters: Value,
/// #     pub approval: ToolApprovalPolicy,
/// #     pub idempotent: bool,
/// # }
/// # #[derive(Clone, Debug, PartialEq, Eq)]
/// # pub struct ToolApproved { pub approver: String }
/// # #[derive(Debug)]
/// # pub struct Grant<G>(pub G);
/// # pub trait AgentTool: Send + Sync {
/// #     fn schema(&self) -> ToolSchema;
/// #     fn execute<'a>(&'a self, ctx: &'a ToolContext, args: Value) -> ToolFuture<'a, Result<ToolOutput, ToolError>>;
/// #     fn execute_approved<'a>(&'a self, ctx: &'a ToolContext, args: Value, _grant: Grant<ToolApproved>) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
/// #         self.execute(ctx, args)
/// #     }
/// # }
/// # fn block_on<F: Future>(fut: F) -> F::Output {
/// #     let mut fut = pin!(fut);
/// #     let mut cx = Context::from_waker(Waker::noop());
/// #     match fut.as_mut().poll(&mut cx) {
/// #         Poll::Ready(v) => v,
/// #         Poll::Pending => panic!("unexpected pending future"),
/// #     }
/// # }
/// use relega_macros::relega_tool;
///
/// struct LookupArgs { order_id: String }
/// # impl FromVal for LookupArgs {
/// #     fn from_val(v: Value) -> Result<Self, &'static str> {
/// #         v.strip_prefix("id:").map(|s| Self { order_id: s.to_owned() }).ok_or("missing id:")
/// #     }
/// # }
///
/// // Does not implement Debug or Clone — proves stateful adapter does not require them.
/// struct AppDeps { prefix: String }
///
/// /// Look up an order by ID.
/// /// Returns its current status.
/// #[relega_tool]
/// async fn lookup_order(args: LookupArgs) -> Result<ToolOutput, ToolError> {
///     Ok(ToolOutput::text(format!("order:{}", args.order_id)))
/// }
///
/// #[relega_tool(
///     name = "charge_order",
///     description = "Charge a customer order.",
///     idempotent = false,
///     state = AppDeps,
///     struct_name = CustomChargeTool,
///     crate = relega_agent,
/// )]
/// async fn charge(
///     deps: &AppDeps,
///     args: LookupArgs,
///     ctx: &ToolContext,
/// ) -> Result<ToolOutput, ToolError> {
///     Ok(ToolOutput::text(format!("{}:{}:{}", deps.prefix, ctx.run_id, args.order_id)))
/// }
///
/// /// Issue a customer refund after HITL approval.
/// #[relega_tool(
///     idempotent = false,
///     approval = "any_operator",
///     approval_timeout_ms = 60_000,
///     allow_edit_args = false,
///     state = AppDeps,
/// )]
/// async fn refund_order(
///     deps: Arc<AppDeps>,
///     ctx: &ToolContext,
///     args: LookupArgs,
///     grant: Grant<ToolApproved>,
/// ) -> Result<ToolOutput, ToolError> {
///     Ok(ToolOutput::text(format!(
///         "{}:{}:{}:{}",
///         deps.prefix, ctx.run_id, args.order_id, grant.0.approver
///     )))
/// }
///
/// /// Delete a record with default self_user HITL approval.
/// #[relega_tool(idempotent = false)]
/// async fn delete_record(
///     args: LookupArgs,
///     grant: Grant<ToolApproved>,
/// ) -> Result<ToolOutput, ToolError> {
///     Ok(ToolOutput::text(format!("deleted:{}:{}", args.order_id, grant.0.approver)))
/// }
///
/// fn main() {
///     let ctx = ToolContext { run_id: String::from("run-1") };
///
///     // 1. Original async fn remains directly callable.
///     let direct = block_on(lookup_order(LookupArgs { order_id: String::from("42") }));
///     assert_eq!(direct, Ok(ToolOutput::text("order:42")));
///
///     // 2. Stateless tool with doc-comment description and auto-approval.
///     let lookup = LookupOrderTool::new();
///     let schema = lookup.schema();
///     assert_eq!(schema.name, "lookup_order");
///     assert_eq!(schema.description, "Look up an order by ID.\nReturns its current status.");
///     assert!(schema.idempotent);
///     assert_eq!(schema.approval, ToolApprovalPolicy::AutoApprove);
///     assert_eq!(schema.parameters, "{\"title\":\"LookupArgs\"}");
///     assert_eq!(block_on(lookup.execute(&ctx, String::from("id:99"))), Ok(ToolOutput::text("order:99")));
///     let bad = block_on(lookup.execute(&ctx, String::from("bad"))).unwrap_err();
///     assert!(!bad.ambiguous_effect);
///     assert!(bad.message.contains("invalid arguments for tool `lookup_order`"));
///
///     // 3. Stateful tool with &AppDeps, args before ctx, custom struct_name.
///     let deps = Arc::new(AppDeps { prefix: String::from("prod") });
///     let charge_tool = CustomChargeTool::new(Arc::clone(&deps));
///     assert_eq!(charge_tool.schema().name, "charge_order");
///     assert_eq!(charge_tool.schema().description, "Charge a customer order.");
///     assert!(!charge_tool.schema().idempotent);
///     assert_eq!(
///         block_on(charge_tool.execute(&ctx, String::from("id:7"))),
///         Ok(ToolOutput::text("prod:run-1:7"))
///     );
///
///     // 4. HITL tool with Grant<ToolApproved> + any_operator fails closed on execute().
///     let refund_tool = RefundOrderTool::new(Arc::clone(&deps));
///     let refund_schema = refund_tool.schema();
///     assert!(!refund_schema.idempotent);
///     assert_eq!(
///         refund_schema.approval,
///         ToolApprovalPolicy::RequireApproval {
///             target: ApprovalTarget::RoleGroup {
///                 role_id: String::from("operator"),
///                 allowed_users: Vec::new(),
///             },
///             timeout_secs: 60,
///             allow_arg_edit: false,
///         }
///     );
///     let unapproved = block_on(refund_tool.execute(&ctx, String::from("id:7"))).unwrap_err();
///     assert!(unapproved.message.contains("Grant<ToolApproved>"));
///     let grant = Grant(ToolApproved { approver: String::from("ops-alice") });
///     assert_eq!(
///         block_on(refund_tool.execute_approved(&ctx, String::from("id:7"), grant)),
///         Ok(ToolOutput::text("prod:run-1:7:ops-alice"))
///     );
///
///     // 5. HITL tool omitting `approval` defaults to `self_user` (300s, allow_arg_edit = true).
///     let del = DeleteRecordTool;
///     assert_eq!(
///         del.schema().approval,
///         ToolApprovalPolicy::RequireApproval {
///             target: ApprovalTarget::SelfUser,
///             timeout_secs: 300,
///             allow_arg_edit: true,
///         }
///     );
///     let grant2 = Grant(ToolApproved { approver: String::from("tg:1") });
///     assert_eq!(
///         block_on(del.execute_approved(&ctx, String::from("id:5"), grant2)),
///         Ok(ToolOutput::text("deleted:5:tg:1"))
///     );
/// }
/// ```
///
/// Missing both `description = "..."` and `///` doc comments fails at compile time:
///
/// ```compile_fail
/// use relega_macros::relega_tool;
/// struct Args;
/// #[relega_tool]
/// async fn missing_desc(_args: Args) -> Result<(), ()> { Ok(()) }
/// ```
///
/// Combining `approval = "auto"` with a `Grant<ToolApproved>` parameter fails at compile time:
///
/// ```compile_fail
/// use relega_macros::relega_tool;
/// struct Args;
/// struct ToolApproved;
/// struct Grant<T>(T);
/// /// Dangerous action.
/// #[relega_tool(approval = "auto")]
/// async fn auto_with_grant(_args: Args, _grant: Grant<ToolApproved>) -> Result<(), ()> { Ok(()) }
/// ```
///
/// Applying `#[relega_tool]` to a non-async function fails at compile time:
///
/// ```compile_fail
/// use relega_macros::relega_tool;
/// struct Args;
/// /// Sync tool.
/// #[relega_tool]
/// fn not_async(_args: Args) -> Result<(), ()> { Ok(()) }
/// ```
///
/// Declaring more than one typed arguments struct fails at compile time:
///
/// ```compile_fail
/// use relega_macros::relega_tool;
/// struct ArgsA;
/// struct ArgsB;
/// /// Too many args structs.
/// #[relega_tool]
/// async fn two_args(_a: ArgsA, _b: ArgsB) -> Result<(), ()> { Ok(()) }
/// ```
///
/// Omitting the typed arguments struct fails at compile time:
///
/// ```compile_fail
/// use relega_macros::relega_tool;
/// struct ToolContext;
/// /// Missing args struct.
/// #[relega_tool]
/// async fn no_args(_ctx: &ToolContext) -> Result<(), ()> { Ok(()) }
/// ```
///
/// Taking `&Grant<ToolApproved>` by reference fails at compile time:
///
/// ```compile_fail
/// use relega_macros::relega_tool;
/// struct Args;
/// struct ToolApproved;
/// struct Grant<T>(T);
/// /// Grant by ref is not Send.
/// #[relega_tool]
/// async fn ref_grant(_args: Args, _grant: &Grant<ToolApproved>) -> Result<(), ()> { Ok(()) }
/// ```
#[proc_macro_attribute]
pub fn relega_tool(attr: TokenStream, item: TokenStream) -> TokenStream {
    agent_tool::expand_relega_tool(attr, item)
        .unwrap_or_else(|(span, message)| diagnostic(span, message))
}
