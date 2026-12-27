//! Implementation of `#[derive(RadioChoice)]`.

use std::collections::BTreeSet;
use std::fmt::Write;

use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

struct ChoiceEnumOptions {
    crate_path: String,
}

struct VariantChoice {
    id: String,
    label_key: String,
}

pub(crate) fn expand_radio_choice(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let options = parse_enum_options(&mut tokens)?;
    let (name, body) = parse_enum_header(&mut tokens)?;

    let mut seen_ids = BTreeSet::new();
    let mut all_list = String::new();
    let mut id_arms = String::new();
    let mut label_arms = String::new();
    let mut from_arms = String::new();
    let mut items = body.stream().into_iter().peekable();

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        let Some(TokenTree::Ident(variant)) = items.next() else {
            return Err((body.span(), "expected a RadioChoice enum variant"));
        };
        if let Some(group) = items.next_if(|t| matches!(t, TokenTree::Group(_))) {
            return Err((
                group.span(),
                "RadioChoice variants must be unit variants without payload fields",
            ));
        }
        if let Some(token) = items.next()
            && !matches!(&token, TokenTree::Punct(p) if p.as_char() == ',')
        {
            return Err((
                token.span(),
                "RadioChoice variants cannot have explicit discriminants",
            ));
        }

        let spec = extract_variant_choice(&attrs, variant.span())?;
        if !seen_ids.insert(spec.id.clone()) {
            return Err((
                variant.span(),
                "duplicate #[choice(\"...\")] wire id in RadioChoice enum",
            ));
        }

        let id_lit = Literal::string(&spec.id);
        let label_lit = Literal::string(&spec.label_key);
        let _ = write!(all_list, "Self::{variant},");
        let _ = write!(id_arms, "Self::{variant} => {id_lit},");
        let _ = write!(label_arms, "Self::{variant} => {label_lit},");
        let _ = write!(
            from_arms,
            "{id_lit} => ::core::option::Option::Some(Self::{variant}),"
        );
    }

    if all_list.is_empty() {
        return Err((name.span(), "RadioChoice needs at least one variant"));
    }

    let crate_path = options.crate_path;
    format!(
        "#[allow(clippy::absolute_paths)]
         impl {crate_path}::dialog::typed::RadioChoice for {name} {{
             const ALL_CHOICES: &'static [Self] = &[{all_list}];
             fn choice_id(self) -> &'static str {{ match self {{ {id_arms} }} }}
             fn choice_label_key(self) -> &'static str {{ match self {{ {label_arms} }} }}
             fn from_choice_id(id: &str) -> ::core::option::Option<Self> {{
                 match id {{
                     {from_arms}
                     _ => ::core::option::Option::None,
                 }}
             }}
         }}
         #[allow(clippy::absolute_paths)]
         impl {crate_path}::dialog::typed::RadioField for {name} {{
             fn get_radio_id(&self) -> ::core::option::Option<::std::string::String> {{
                 ::core::option::Option::Some(
                     ::std::borrow::ToOwned::to_owned(
                         <Self as {crate_path}::dialog::typed::RadioChoice>::choice_id(*self)
                     )
                 )
             }}
             fn set_radio_id(&mut self, picked: &str) {{
                 if let ::core::option::Option::Some(choice) =
                     <Self as {crate_path}::dialog::typed::RadioChoice>::from_choice_id(picked)
                 {{
                     *self = choice;
                 }}
             }}
         }}"
    )
    .parse()
    .map_err(|_| (name.span(), "could not generate RadioChoice implementation"))
}

fn parse_enum_header(tokens: &mut Tokens) -> Result<(proc_macro::Ident, Group), Error> {
    if tokens.next_if(|t| is_ident(Some(t), "pub")).is_some() {
        let _ = tokens.next_if(
            |t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis),
        );
    }
    let kind = tokens.next();
    if !is_ident(kind.as_ref(), "enum") {
        return Err((
            kind.as_ref().map_or_else(Span::call_site, TokenTree::span),
            "RadioChoice can only be derived for an enum",
        ));
    }
    let Some(TokenTree::Ident(name)) = tokens.next() else {
        return Err((Span::call_site(), "expected a RadioChoice enum name"));
    };
    let body = match tokens.next() {
        Some(TokenTree::Group(body)) if body.delimiter() == Delimiter::Brace => body,
        _ => {
            return Err((
                name.span(),
                "RadioChoice requires a non-generic enum without a where clause",
            ));
        }
    };
    Ok((name, body))
}

fn parse_enum_options(tokens: &mut Tokens) -> Result<ChoiceEnumOptions, Error> {
    let mut crate_path = None;
    for attr in attributes(tokens) {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "choice") {
            continue;
        }
        let invalid = (attr.span(), "expected #[choice(crate = path)]");
        let Some(TokenTree::Group(options)) = args.next() else {
            return Err(invalid);
        };
        if options.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
            return Err(invalid);
        }
        let mut inner = options.stream().into_iter();
        if !is_ident(inner.next().as_ref(), "crate")
            || !matches!(inner.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=')
        {
            return Err(invalid);
        }
        let path_tokens: TokenStream = inner.collect();
        if path_tokens.is_empty() {
            return Err(invalid);
        }
        if crate_path.replace(path_tokens.to_string()).is_some() {
            return Err((attr.span(), "duplicate #[choice(crate = ...)]"));
        }
    }
    Ok(ChoiceEnumOptions {
        crate_path: crate_path.unwrap_or_else(|| "::relega_flow".into()),
    })
}

fn extract_variant_choice(attrs: &[Group], variant_span: Span) -> Result<VariantChoice, Error> {
    let mut found: Option<VariantChoice> = None;
    for attr in attrs {
        let mut args = attr.stream().into_iter();
        if !is_ident(args.next().as_ref(), "choice") {
            continue;
        }
        let invalid = (
            attr.span(),
            "expected #[choice(\"id\")] or #[choice(\"id\", label = \"i18n.key\")]",
        );
        let Some(TokenTree::Group(group)) = args.next() else {
            return Err(invalid);
        };
        if group.delimiter() != Delimiter::Parenthesis || args.next().is_some() {
            return Err(invalid);
        }
        let mut inner = group.stream().into_iter().peekable();
        let Some(id_tok) = inner.next() else {
            return Err(invalid);
        };
        let id = parse_string_literal(&id_tok)?;
        if id.trim().is_empty() || id.contains(':') || id.contains('@') || id.contains('\0') {
            return Err((
                id_tok.span(),
                "#[choice(\"...\")] wire id must be non-empty and must not contain `:`, `@`, or NUL",
            ));
        }
        let mut label_key: Option<String> = None;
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
            if !is_ident(Some(&key), "label")
                || !matches!(inner.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=')
            {
                return Err(invalid);
            }
            let Some(val_tok) = inner.next() else {
                return Err(invalid);
            };
            let val = parse_string_literal(&val_tok)?;
            if val.is_empty() || val.contains('\0') {
                return Err((
                    val_tok.span(),
                    "#[choice(..., label = \"...\")] must be non-empty and contain no NUL bytes",
                ));
            }
            if label_key.replace(val).is_some() {
                return Err((attr.span(), "duplicate `label` in #[choice(...)]"));
            }
        }
        let resolved_label = label_key.unwrap_or_else(|| id.clone());
        if found
            .replace(VariantChoice {
                id,
                label_key: resolved_label,
            })
            .is_some()
        {
            return Err((attr.span(), "duplicate #[choice(...)] on variant"));
        }
    }
    found.ok_or((
        variant_span,
        "RadioChoice requires an explicit #[choice(\"id\", ...)] attribute on every variant",
    ))
}
