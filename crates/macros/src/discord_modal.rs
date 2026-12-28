//! Zero-dependency `proc_macro` implementation for `#[derive(DiscordModal)]` (Modals V2).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

use crate::{Error, Tokens, attributes, is_ident, parse_string_literal};

const MAX_MODAL_TITLE_LEN: usize = 45;
const MAX_MODAL_LABEL_LEN: usize = 45;
const MAX_MODAL_DESC_LEN: usize = 100;
const MAX_CUSTOM_ID_LEN: usize = 100;
const MAX_MODAL_COMPONENTS: usize = 5;

struct ModalContainerOpts {
    crate_path: String,
    id: String,
    title: String,
}

#[derive(Default)]
struct ModalFieldOpts {
    label: Option<String>,
    description: Option<String>,
    placeholder: Option<String>,
    style: Option<String>,
    min: Option<String>,
    max: Option<String>,
    kind: Option<String>,
}

fn parse_container_opts(tokens: &mut Tokens) -> Result<ModalContainerOpts, Error> {
    let mut crate_path = String::from("::relega_discord");
    let mut id: Option<(String, Span)> = None;
    let mut title: Option<(String, Span)> = None;

    for attr in attributes(tokens) {
        let mut inner = attr.stream().into_iter().peekable();
        if !is_ident(inner.peek(), "modal") {
            continue;
        }
        inner.next();
        let Some(TokenTree::Group(args)) = inner.next() else {
            return Err((
                attr.span(),
                "expected `#[modal(id = \"...\", title = \"...\")]`",
            ));
        };
        let mut items = args.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err((key.span(), "expected `=` after option name"));
            }
            if is_ident(Some(&key), "id") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal for `id`"));
                };
                id = Some((parse_string_literal(&v)?, v.span()));
            } else if is_ident(Some(&key), "title") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal for `title`"));
                };
                title = Some((parse_string_literal(&v)?, v.span()));
            } else if is_ident(Some(&key), "crate") {
                let mut collected = String::new();
                while let Some(next) = items.peek() {
                    if matches!(next, TokenTree::Punct(p) if p.as_char() == ',') {
                        break;
                    }
                    if let Some(tok) = items.next() {
                        collected.push_str(&tok.to_string());
                    }
                }
                crate_path = collected;
            } else {
                return Err((key.span(), "unknown option in `#[modal(...)]`"));
            }
            let _ = items.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
        }
    }

    let (id, id_span) = id.ok_or((
        Span::call_site(),
        "DiscordModal requires `#[modal(id = \"...\", title = \"...\")]`",
    ))?;
    let (title, title_span) = title.ok_or((
        Span::call_site(),
        "DiscordModal requires `#[modal(id = \"...\", title = \"...\")]`",
    ))?;
    if id.is_empty() || id.len() > MAX_CUSTOM_ID_LEN {
        return Err((id_span, "Discord modal `id` must be 1..=100 bytes"));
    }
    if title.is_empty() || title.chars().count() > MAX_MODAL_TITLE_LEN {
        return Err((
            title_span,
            "Discord modal `title` must be 1..=45 characters",
        ));
    }

    Ok(ModalContainerOpts {
        crate_path,
        id,
        title,
    })
}

fn parse_field_opts(attrs: &[Group]) -> Result<ModalFieldOpts, Error> {
    let mut out = ModalFieldOpts::default();
    for attr in attrs {
        let mut inner = attr.stream().into_iter().peekable();
        if !is_ident(inner.peek(), "field") {
            continue;
        }
        inner.next();
        let Some(TokenTree::Group(args)) = inner.next() else {
            return Err((attr.span(), "expected `#[field(...)]`"));
        };
        let mut items = args.stream().into_iter().peekable();
        while let Some(key) = items.next() {
            if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err((key.span(), "expected `=` after option name"));
            }
            if is_ident(Some(&key), "label") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal"));
                };
                out.label = Some(parse_string_literal(&v)?);
            } else if is_ident(Some(&key), "description") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal"));
                };
                out.description = Some(parse_string_literal(&v)?);
            } else if is_ident(Some(&key), "placeholder") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal"));
                };
                out.placeholder = Some(parse_string_literal(&v)?);
            } else if is_ident(Some(&key), "style") {
                let Some(v) = items.next() else {
                    return Err((
                        key.span(),
                        "expected string literal (`short` or `paragraph`)",
                    ));
                };
                out.style = Some(parse_string_literal(&v)?);
            } else if is_ident(Some(&key), "kind") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected string literal"));
                };
                out.kind = Some(parse_string_literal(&v)?);
            } else if is_ident(Some(&key), "min") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected integer literal"));
                };
                out.min = Some(v.to_string());
            } else if is_ident(Some(&key), "max") {
                let Some(v) = items.next() else {
                    return Err((key.span(), "expected integer literal"));
                };
                out.max = Some(v.to_string());
            } else {
                return Err((key.span(), "unknown option in `#[field(...)]`"));
            }
            let _ = items.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
        }
    }
    Ok(out)
}

fn is_option_type(ty: &str) -> Option<String> {
    let compact: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    for prefix in ["Option<", "core::option::Option<", "std::option::Option<"] {
        if let Some(rest) = compact.strip_prefix(prefix)
            && let Some(inner) = rest.strip_suffix('>')
        {
            return Some(inner.to_owned());
        }
    }
    None
}

#[expect(
    clippy::too_many_lines,
    reason = "parses DiscordModal struct fields, validates Modals V2 constraints, and emits builder + decoder"
)]
pub(crate) fn expand_discord_modal(input: TokenStream) -> Result<TokenStream, Error> {
    let mut tokens = input.into_iter().peekable();
    let opts = parse_container_opts(&mut tokens)?;

    if is_ident(tokens.peek(), "pub") {
        tokens.next();
        if let Some(TokenTree::Group(g)) = tokens.peek()
            && g.delimiter() == Delimiter::Parenthesis
        {
            tokens.next();
        }
    }
    let Some(TokenTree::Ident(kw)) = tokens.next() else {
        return Err((
            Span::call_site(),
            "DiscordModal can only be derived for a struct",
        ));
    };
    if kw.to_string() != "struct" {
        return Err((kw.span(), "DiscordModal can only be derived for a struct"));
    }
    let Some(TokenTree::Ident(struct_name)) = tokens.next() else {
        return Err((kw.span(), "expected struct name"));
    };
    let Some(TokenTree::Group(body)) = tokens.next() else {
        return Err((struct_name.span(), "expected struct body `{ ... }`"));
    };
    if body.delimiter() != Delimiter::Brace {
        return Err((body.span(), "DiscordModal requires named struct fields"));
    }

    let cp = &opts.crate_path;
    let mut items = body.stream().into_iter().peekable();
    let mut components_code = String::new();
    let mut decode_fields = String::new();
    let mut seen_ids = BTreeSet::new();
    let mut field_count = 0_usize;

    while items.peek().is_some() {
        let attrs: Vec<Group> = attributes(&mut items).collect();
        if is_ident(items.peek(), "pub") {
            items.next();
            if let Some(TokenTree::Group(pg)) = items.peek()
                && pg.delimiter() == Delimiter::Parenthesis
            {
                items.next();
            }
        }
        let Some(TokenTree::Ident(fident)) = items.next() else {
            return Err((body.span(), "expected modal field identifier"));
        };
        if !matches!(items.next(), Some(TokenTree::Punct(p)) if p.as_char() == ':') {
            return Err((fident.span(), "expected `:` after field name"));
        }
        let mut ty = String::new();
        let mut depth = 0_usize;
        for tok in items.by_ref() {
            match tok {
                TokenTree::Punct(p) if p.as_char() == '<' => {
                    depth += 1;
                    ty.push('<');
                }
                TokenTree::Punct(p) if p.as_char() == '>' => {
                    depth = depth.saturating_sub(1);
                    ty.push('>');
                }
                TokenTree::Punct(p) if p.as_char() == ',' && depth == 0 => break,
                other => ty.push_str(&other.to_string()),
            }
        }

        let fopts = parse_field_opts(&attrs)?;
        let fname = fident.to_string();
        let cid = fname.trim_start_matches("r#").to_owned();
        if !seen_ids.insert(cid.clone()) {
            return Err((fident.span(), "duplicate modal field custom_id"));
        }
        let label = fopts.label.unwrap_or_else(|| cid.clone());
        if label.is_empty() || label.chars().count() > MAX_MODAL_LABEL_LEN {
            return Err((
                fident.span(),
                "Discord modal field `label` must be 1..=45 characters",
            ));
        }
        if let Some(desc) = &fopts.description
            && desc.chars().count() > MAX_MODAL_DESC_LEN
        {
            return Err((
                fident.span(),
                "Discord modal field `description` must be <= 100 characters",
            ));
        }

        let opt_inner = is_option_type(&ty);
        let required = opt_inner.is_none();
        let inner_ty = opt_inner.as_deref().unwrap_or(ty.trim());
        let cid_lit = Literal::string(&cid);
        let label_lit = Literal::string(&label);
        let desc_expr = fopts.description.as_deref().map_or_else(
            || "::core::option::Option::None".to_owned(),
            |d| {
                format!(
                    "::core::option::Option::Some(::std::string::String::from({}))",
                    Literal::string(d)
                )
            },
        );
        let ph_expr = fopts.placeholder.as_deref().map_or_else(
            || "::core::option::Option::None".to_owned(),
            |p| {
                format!(
                    "::core::option::Option::Some(::std::string::String::from({}))",
                    Literal::string(p)
                )
            },
        );
        let min_expr = fopts.min.as_deref().map_or_else(
            || "::core::option::Option::None".to_owned(),
            |v| format!("::core::option::Option::Some({v})"),
        );
        let max_expr = fopts.max.as_deref().map_or_else(
            || "::core::option::Option::None".to_owned(),
            |v| format!("::core::option::Option::Some({v})"),
        );

        let kind = fopts.kind.as_deref().unwrap_or_else(|| {
            if inner_ty == "bool" {
                "checkbox"
            } else {
                "text"
            }
        });

        let widget_code = match kind {
            "checkbox" => format!(
                "::relega_discord_types::components::ModalLabelChild::Checkbox(\
                    ::relega_discord_types::models::CheckboxComponentForModalRequest {{\
                        custom_id: ::std::string::String::from({cid_lit}),\
                        default: ::core::option::Option::None,\
                        id: ::core::option::Option::None,\
                        r#type: ::relega_discord_types::models::MessageComponentTypes::Checkbox,\
                    }}\
                )"
            ),
            "color" => format!(
                "::relega_discord_types::components::ModalLabelChild::ColorPicker(\
                    ::relega_discord_types::models::ColorPickerComponentForModalRequest {{\
                        custom_id: ::std::string::String::from({cid_lit}),\
                        id: ::core::option::Option::None,\
                        r#type: ::relega_discord_types::models::MessageComponentTypes::Unknown(20),\
                        value: ::core::option::Option::None,\
                    }}\
                )"
            ),
            _ => {
                let style_variant = match fopts.style.as_deref() {
                    Some("paragraph") => "Paragraph",
                    _ => "Short",
                };
                format!(
                    "::relega_discord_types::components::ModalLabelChild::TextInput(\
                        ::relega_discord_types::models::TextInputComponentForModalRequest {{\
                            custom_id: ::std::string::String::from({cid_lit}),\
                            id: ::core::option::Option::None,\
                            label: ::core::option::Option::None,\
                            max_length: {max_expr},\
                            min_length: {min_expr},\
                            placeholder: {ph_expr},\
                            required: ::core::option::Option::Some({required}),\
                            style: ::relega_discord_types::models::TextInputStyleTypes::{style_variant},\
                            r#type: ::relega_discord_types::models::MessageComponentTypes::TextInput,\
                            value: ::core::option::Option::None,\
                        }}\
                    )"
                )
            }
        };

        let _ = write!(
            components_code,
            "::relega_discord_types::components::ModalComponent::Label(\
                ::relega_discord_types::components::modal_label({label_lit}, {desc_expr}, {widget_code})\
            ),"
        );

        if required {
            let _ = write!(
                decode_fields,
                "{fname}: {cp}::modal::decode_required_field::<{inner_ty}>(components, {cid_lit})?,"
            );
        } else {
            let _ = write!(
                decode_fields,
                "{fname}: {cp}::modal::decode_optional_field::<{inner_ty}>(components, {cid_lit})?,"
            );
        }
        field_count += 1;
    }

    if field_count == 0 || field_count > MAX_MODAL_COMPONENTS {
        return Err((
            struct_name.span(),
            "DiscordModal must declare between 1 and 5 fields",
        ));
    }

    let id_lit = Literal::string(&opts.id);
    let title_lit = Literal::string(&opts.title);

    let code = format!(
        "impl {cp}::modal::DiscordModal for {struct_name} {{\
            const CUSTOM_ID: &'static str = {id_lit};\
            const TITLE: &'static str = {title_lit};\
            fn build_modal() -> ::relega_discord_types::models::ModalInteractionCallbackRequest {{\
                ::relega_discord_types::components::modal(\
                    Self::CUSTOM_ID,\
                    Self::TITLE,\
                    ::std::vec![{components_code}],\
                )\
            }}\
            fn from_modal_submit(\
                components: &[::serde_json::Value],\
            ) -> ::core::result::Result<Self, {cp}::modal::ModalDecodeError> {{\
                ::core::result::Result::Ok(Self {{ {decode_fields} }})\
            }}\
        }}"
    );
    code.parse()
        .map_err(|_| (struct_name.span(), "internal DiscordModal codegen failure"))
}
