//! Derive a payload-free routing key for a Relega scene.

use std::fmt::Write;
use std::iter::{Peekable, from_fn};

use proc_macro::token_stream::IntoIter;
use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

/// Derive `relega::scene::Scene` and a fieldless `<Name>Stage` enum.
///
/// Use `#[scene(crate = alias)]` to select a renamed Relega facade.
/// The scene must be a non-generic enum without explicit discriminants.
///
/// ```
/// # extern crate self as relega;
/// # pub mod scene {
/// #     pub trait Scene { type Stage; fn stage(&self) -> Self::Stage; }
/// # }
/// # use scene::Scene;
/// use relega_macros::Scene;
///
/// #[derive(Scene, Default)]
/// enum Media {
///     #[default]
///     Idle,
///     Upload { album: String },
///     Confirm(i64),
/// }
///
/// fn main() {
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

fn is_ident(token: Option<&TokenTree>, name: &str) -> bool {
    matches!(token, Some(TokenTree::Ident(ident)) if ident.to_string() == name)
}

// Attribute arguments and variant payloads arrive as groups. Their internal
// commas, types and punctuation never participate in the outer grammar.
fn attributes(tokens: &mut Tokens) -> impl Iterator<Item = Group> {
    from_fn(|| {
        tokens.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '#'))?;
        match tokens.next()? {
            TokenTree::Group(group) => Some(group),
            _ => None,
        }
    })
}

fn facade(tokens: &mut Tokens) -> Result<String, Error> {
    let mut path = None;
    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "scene") {
            continue;
        }
        let invalid = (attr.span(), "expected #[scene(crate = path)]");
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
            return Err((attr.span(), "duplicate #[scene(crate = ...)]"));
        }
    }
    Ok(path.unwrap_or_else(|| "::relega".into()))
}

fn expand(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let facade = facade(&mut tokens)?;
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

        // A struct pattern with '..' also matches unit and tuple variants.
        let _ = write!(variants, "#[doc = \"Stage for {name}::{id}.\"] {id},");
        let _ = write!(arms, "Self::{id} {{ .. }} => {stage}::{id},");
    }
    if variants.is_empty() {
        return Err((name.span(), "Scene needs at least one variant"));
    }
    format!(
        "#[doc = \"Routing key for {name}.\"]
         #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
         {vis} enum {stage} {{ {variants} }}
         impl {facade}::scene::Scene for {name} {{
             type Stage = {stage};
             fn stage(&self) -> {stage} {{ match self {{ {arms} }} }}
         }}"
    )
    .parse()
    .map_err(|_| (name.span(), "could not generate Scene implementation"))
}
