//! Shared constructors and optional setters for request and nested input records.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::{RawField, RawSpec};

/// Follow only inputs reachable from method parameters, including arrays and union members.
pub(super) fn input_types(spec: &RawSpec) -> BTreeSet<&str> {
    let mut pending: Vec<_> = spec
        .methods
        .values()
        .flat_map(|m| &m.fields)
        .flat_map(|f| &f.types)
        .collect();
    let mut inputs = BTreeSet::new();
    while let Some(ty) = pending.pop() {
        let name = ty.trim_start_matches("Array of ");
        if let Some(model) = spec.types.get(name)
            && inputs.insert(name)
        {
            pending.extend(&model.subtypes);
            pending.extend(model.fields.iter().flat_map(|f| &f.types));
        }
    }
    inputs
}

pub(super) struct Parameter<'a> {
    pub(super) raw: &'a RawField,
    pub(super) key: &'a str,
    pub(super) ty: String,
}

impl Parameter<'_> {
    fn converts(&self) -> bool {
        matches!(
            self.ty.as_str(),
            "String" | "ChatId" | "ReplyMarkup" | "FileSource"
        ) || self.ty.starts_with("Box<")
    }

    fn argument(&self) -> String {
        if self.converts() {
            format!("impl Into<{}>", self.ty)
        } else {
            self.ty.clone()
        }
    }

    fn value(&self, variable: &str) -> String {
        if self.converts() {
            format!("{variable}.into()")
        } else {
            variable.to_owned()
        }
    }

    fn emit_setter(&self, out: &mut String) {
        let key = self.key;
        let _ = writeln!(out, "/// Set [`Self::{key}`].\n#[must_use]");
        let _ = writeln!(
            out,
            "pub fn {key}(mut self, value: {}) -> Self {{ self.{key} = Some({}); self }}",
            self.argument(),
            self.value("value")
        );
    }
}

pub(super) fn emit(out: &mut String, name: &str, fields: &[Parameter<'_>], ephemeral: bool) {
    let _ = writeln!(out, "impl {name} {{");
    emit_constructor(
        out,
        name,
        fields,
        if ephemeral {
            Target::Chat
        } else {
            Target::Standard
        },
    );
    if ephemeral {
        emit_constructor(out, name, fields, Target::Callback);
    }
    for field in fields.iter().filter(|f| !f.raw.required) {
        field.emit_setter(out);
    }
    out.push_str("}\n\n");
}

#[derive(Clone, Copy)]
enum Target {
    Standard,
    Chat,
    Callback,
}

fn emit_constructor(out: &mut String, struct_name: &str, fields: &[Parameter<'_>], target: Target) {
    let album_request = struct_name == "SendMediaGroup";
    let mut args = Vec::new();
    let name = match target {
        Target::Standard => "new",
        Target::Chat => {
            args.push("chat_id: impl Into<ChatId>".to_owned());
            "new"
        }
        Target::Callback => {
            args.push("callback_query_id: impl Into<String>".to_owned());
            "for_callback"
        }
    };
    for field in fields.iter().filter(|f| f.raw.required) {
        if album_request && field.key == "media" {
            args.push("media: impl Into<crate::AlbumInput>".to_owned());
        } else {
            args.push(format!("{}: {}", field.key, field.argument()));
        }
    }
    out.push_str(match target {
        Target::Callback => "/// Prepare an ephemeral reply to a callback without a chat ID.\n",
        _ => "/// Construct a value with only the required fields set.\n",
    });
    if args.len() > 7 {
        out.push_str("#[allow(clippy::too_many_arguments)]\n");
    }
    if fields
        .iter()
        .filter(|f| f.raw.required && f.ty == "bool")
        .count()
        > 3
    {
        out.push_str("#[allow(clippy::fn_params_excessive_bools)]\n");
    }
    let _ = writeln!(out, "pub fn {name}({}) -> Self {{", args.join(", "));
    if album_request {
        out.push_str("let album: crate::AlbumInput = media.into();\n");
    }
    out.push_str("Self {\n");
    for field in fields {
        let key = field.key;
        let expr = match (target, key) {
            (Target::Chat, "chat_id") => "Some(chat_id.into())".to_owned(),
            (Target::Callback, "ephemeral_message_parameters") =>
                "Some(model::EphemeralMessageParameters { callback_query_id: Some(callback_query_id.into()), ..Default::default() })".to_owned(),
            _ if album_request && key == "media" => "album.media".to_owned(),
            _ if field.raw.required => field.value(key),
            _ => "None".to_owned(),
        };
        if expr == key {
            let _ = writeln!(out, "{key},");
        } else {
            let _ = writeln!(out, "{key}: {expr},");
        }
    }
    if album_request {
        out.push_str("attachments: album.attachments,\n");
    }
    out.push_str("} }\n");
}
