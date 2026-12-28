//! Generate the public method surface from the same contract as the model.
//! Naming and cross-field policies live here. The runtime has no method registry.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::builders::{self, Parameter};
use miette::{Result, bail};

use super::{
    RawField, RawMethod, RawSpec, extract_discriminator, map_field_name, map_single_type,
    snake_to_pascal, write_doc,
};

fn emit_default_field_tables(out: &mut String, spec: &RawSpec) {
    let mut link_preview_methods: Vec<&str> = Vec::new();
    let mut protect_content_methods: Vec<&str> = Vec::new();
    let mut disable_notification_methods: Vec<&str> = Vec::new();
    let mut allow_paid_broadcast_methods: Vec<&str> = Vec::new();
    for (wire, method) in &spec.methods {
        for field in &method.fields {
            match field.name.as_str() {
                "link_preview_options" => link_preview_methods.push(wire.as_str()),
                "protect_content" => protect_content_methods.push(wire.as_str()),
                "disable_notification" => disable_notification_methods.push(wire.as_str()),
                "allow_paid_broadcast" => allow_paid_broadcast_methods.push(wire.as_str()),
                _ => {}
            }
        }
    }
    let _ = writeln!(out, "#[allow(dead_code)]");
    let _ = writeln!(
        out,
        "pub(crate) const LINK_PREVIEW_METHODS: &[&str] = &{link_preview_methods:?};"
    );
    let _ = writeln!(out, "#[allow(dead_code)]");
    let _ = writeln!(
        out,
        "pub(crate) const PROTECT_CONTENT_METHODS: &[&str] = &{protect_content_methods:?};"
    );
    let _ = writeln!(out, "#[allow(dead_code)]");
    let _ = writeln!(
        out,
        "pub(crate) const DISABLE_NOTIFICATION_METHODS: &[&str] = &{disable_notification_methods:?};"
    );
    let _ = writeln!(out, "#[allow(dead_code)]");
    let _ = writeln!(
        out,
        "pub(crate) const ALLOW_PAID_BROADCAST_METHODS: &[&str] = &{allow_paid_broadcast_methods:?};\n"
    );
}

fn emit_parse_mode_fields(out: &mut String, spec: &RawSpec) {
    let mut parse_mode_fields: Vec<(&str, &str, &str)> = Vec::new();
    for (wire, method) in &spec.methods {
        for field in &method.fields {
            if field.name == "parse_mode" {
                let entities = if method.fields.iter().any(|f| f.name == "entities") {
                    "entities"
                } else {
                    "caption_entities"
                };
                parse_mode_fields.push((wire.as_str(), "parse_mode", entities));
            } else if let Some(prefix) = field.name.strip_suffix("_parse_mode") {
                let entities_name = format!("{prefix}_entities");
                if let Some(entities) = method.fields.iter().find(|f| f.name == entities_name) {
                    parse_mode_fields.push((
                        wire.as_str(),
                        field.name.as_str(),
                        entities.name.as_str(),
                    ));
                }
            }
        }
    }
    let _ = writeln!(
        out,
        "/// `(method, parse_mode_field, entities_field)` tuples derived from the Bot API contract."
    );
    let _ = writeln!(out, "#[allow(dead_code)]");
    let _ = writeln!(
        out,
        "pub(crate) const PARSE_MODE_FIELDS: &[(&str, &str, &str)] = &{parse_mode_fields:?};\n"
    );
}

pub(super) fn generate(spec: &RawSpec, floats: &BTreeSet<String>) -> Result<String> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! Typed requests generated from `codegen/telegram/api.json` ({}).",
        spec.version
    );
    out.push_str(
        "//! Do not edit by hand. Run `cargo relega codegen` to regenerate.\n\
        #![allow(clippy::doc_markdown)]\n\n\
        use alloc::borrow::ToOwned;\nuse alloc::boxed::Box;\n\
        use alloc::string::String;\nuse alloc::vec::Vec;\n\
        use core::fmt;\nuse relega_telegram_types::{ChatId, model};\n\
        use serde::Serialize;\n\
        use crate::{FileSource, InputFile, Request, validate};\n\n\
        /// Telegram Bot API version used to generate the client bindings.\n",
    );
    let _ = writeln!(
        out,
        "pub const BOT_API_VERSION: &str = {:?};\n",
        spec.version
    );

    let nested_keys: BTreeSet<_> = spec
        .types
        .values()
        .flat_map(|ty| &ty.fields)
        .filter(|field| field.description.contains("attach://"))
        .map(|field| field.name.as_str())
        .collect();
    let nested_keys: Vec<_> = nested_keys.into_iter().collect();
    let _ = writeln!(
        out,
        "pub(crate) const NESTED_FILE_KEYS: &[&str] = &{nested_keys:?};\n"
    );
    emit_parse_mode_fields(&mut out, spec);
    emit_default_field_tables(&mut out, spec);
    let mut unions = BTreeSet::new();
    let mut names = BTreeSet::new();
    for (wire, method) in &spec.methods {
        if wire != &method.name {
            bail!(
                "method key `{wire}` does not match declared name `{}`",
                method.name
            );
        }
        let name = snake_to_pascal(wire);
        if !names.insert(name.clone()) {
            bail!("method `{wire}` has a duplicate Rust request name `{name}`");
        }
        let mut keys = BTreeSet::new();
        let mut fields = Vec::new();
        for raw in &method.fields {
            let key = map_field_name(&raw.name);
            if !keys.insert(key) {
                bail!("duplicate parameter `{wire}.{key}`");
            }
            let ty = parameter_type(spec, wire, raw)?;
            if matches!(ty.as_str(), "ReplyMarkup" | "Vec<AlbumItem>") && unions.insert(ty.clone())
            {
                emit_union(&mut out, spec, raw, ty == "Vec<AlbumItem>")?;
            }
            fields.push(Parameter { raw, key, ty });
        }
        let output = result_type(spec, method)?;
        if output == "MessageOrBoolean" && unions.insert(output.clone()) {
            out.push_str(
                "/// An edited message or the acknowledgement of an inline edit.\n\
                #[derive(Debug, Clone, PartialEq, serde::Deserialize, Serialize)]\n\
                #[serde(untagged)]\n\
                pub enum MessageOrBoolean {\n\
                /// The message returned by Telegram.\nMessage(Box<model::Message>),\n\
                /// Telegram returned a boolean for an inline message.\nBoolean(bool),\n}\n\n",
            );
        }
        emit_request(&mut out, &name, method, &fields, &output, floats);
    }

    out.push_str(
        "#[cfg(all(test, feature = \"serde-deserialize\"))]\nmod generated_contract_tests {\n\
        use super::*;\n\
        #[test]\n#[allow(clippy::too_many_lines)]\n\
        fn every_request_matches_the_wire_contract() {\n\
        use crate::contract::Contract;\nlet mut spec = Contract::load();\n",
    );
    for name in names {
        let _ = writeln!(out, "spec.check::<{name}>();");
    }
    out.push_str("spec.finish();\n}\n}\n");
    Ok(out)
}

fn single(spec: &RawSpec, path: &str, ty: &str) -> Result<String> {
    if let Some(inner) = ty.strip_prefix("Array of ") {
        return Ok(format!("Vec<{}>", single(spec, path, inner)?));
    }
    let primitive = map_single_type(ty);
    if primitive != ty || ty == "String" {
        return Ok(primitive);
    }
    if ty != "InputFile" && spec.types.contains_key(ty) {
        return Ok(format!("model::{ty}"));
    }
    bail!("unknown or unsupported Telegram type `{ty}` at `{path}`");
}

fn result_type(spec: &RawSpec, method: &RawMethod) -> Result<String> {
    let path = format!("{}.returns", method.name);
    match method.returns.as_slice() {
        [single_type] => single(spec, &path, single_type),
        [a, b] if (a == "Message" && b == "Boolean") || (a == "Boolean" && b == "Message") => {
            single(spec, &path, "Message")?;
            Ok("MessageOrBoolean".to_owned())
        }
        other => {
            bail!("unsupported result at `{path}`: {other:?}");
        }
    }
}

fn parameter_type(spec: &RawSpec, method: &str, field: &RawField) -> Result<String> {
    let path = format!("{method}.{}", field.name);
    if let [ty] = field.types.as_slice()
        && ty != "InputFile"
    {
        return single(spec, &path, ty);
    }
    for ty in &field.types {
        if ty != "InputFile" || !spec.types.contains_key(ty) {
            single(spec, &path, ty)?;
        }
    }
    let mut types: Vec<_> = field.types.iter().map(String::as_str).collect();
    types.sort_unstable();
    Ok(match types.as_slice() {
        ["InputFile"] => "InputFile".to_owned(),
        ["Integer", "String"] => "ChatId".to_owned(),
        ["InputFile", "String"] => "FileSource".to_owned(),
        [
            "ForceReply",
            "InlineKeyboardMarkup",
            "ReplyKeyboardMarkup",
            "ReplyKeyboardRemove",
        ] => "ReplyMarkup".to_owned(),
        [
            "Array of InputMediaAudio",
            "Array of InputMediaDocument",
            "Array of InputMediaLivePhoto",
            "Array of InputMediaPhoto",
            "Array of InputMediaVideo",
        ] => "Vec<AlbumItem>".to_owned(),
        other => {
            bail!("unsupported parameter types at `{path}`: {other:?}");
        }
    })
}

// A media group accepts a narrower set of variants than the general InputMedia type.
fn emit_union(out: &mut String, spec: &RawSpec, raw: &RawField, album: bool) -> Result<()> {
    let name = if album { "AlbumItem" } else { "ReplyMarkup" };
    let _ = writeln!(
        out,
        "/// One of the Bot API alternatives for `{}`.",
        raw.name
    );
    out.push_str(
        "#[derive(Debug, Clone, PartialEq, Eq, Serialize)]\n\
        #[cfg_attr(feature = \"serde-deserialize\", derive(serde::Deserialize))]\n",
    );
    if album {
        out.push_str("#[serde(tag = \"type\")]\n");
    } else {
        out.push_str("#[serde(untagged)]\n");
    }
    let _ = writeln!(out, "pub enum {name} {{");
    let mut conversions = String::new();
    for ty in &raw.types {
        let ty = ty.strip_prefix("Array of ").unwrap_or(ty);
        let variant = ty.strip_prefix("InputMedia").unwrap_or(ty);
        let _ = writeln!(out, "/// A [`model::{ty}`].");
        if album {
            let Some(("type", tag)) = spec.types.get(ty).and_then(extract_discriminator) else {
                bail!("missing media discriminator for `{ty}`");
            };
            let _ = writeln!(out, "#[serde(rename = {tag:?})]");
        }
        let _ = writeln!(out, "{variant}(model::{ty}),");
        let _ = writeln!(
            conversions,
            "impl From<model::{ty}> for {name} {{ fn from(value: model::{ty}) -> Self {{ Self::{variant}(value) }} }}"
        );
    }
    let _ = writeln!(out, "}}\n{conversions}");
    Ok(())
}

impl Parameter<'_> {
    fn is_file(&self) -> bool {
        matches!(self.ty.as_str(), "FileSource" | "InputFile")
    }

    fn emit_field(&self, out: &mut String) {
        write_doc(out, "", &self.raw.description);
        if self.key != self.raw.name {
            let _ = writeln!(out, "#[serde(rename = {:?})]", self.raw.name);
        }
        let attr = match (self.ty.as_str(), self.raw.required) {
            ("InputFile", _) => Some("skip_serializing"),
            ("FileSource", true) => Some("skip_serializing_if = \"FileSource::is_upload\""),
            ("FileSource", false) => Some("skip_serializing_if = \"FileSource::omit_from_json\""),
            (_, false) => Some("skip_serializing_if = \"Option::is_none\""),
            (_, true) => None,
        };
        if let Some(attr) = attr {
            let _ = writeln!(out, "#[serde({attr})]");
        }
        if self.raw.required {
            let _ = writeln!(out, "pub {}: {},", self.key, self.ty);
        } else {
            let _ = writeln!(out, "pub {}: Option<{}>,", self.key, self.ty);
        }
    }
}

fn emit_request(
    out: &mut String,
    name: &str,
    method: &RawMethod,
    fields: &[Parameter<'_>],
    output: &str,
    floats: &BTreeSet<String>,
) {
    let ephemeral = fields
        .iter()
        .any(|f| f.key == "ephemeral_message_parameters");
    let has_float = fields.iter().flat_map(|f| &f.raw.types).any(|ty| {
        let ty = ty.trim_start_matches("Array of ");
        matches!(ty, "Float" | "Float number") || floats.contains(ty)
    });
    let wire = &method.name;
    let _ = writeln!(
        out,
        "/// [`{wire}`](https://core.telegram.org/bots/api#{}).\n///",
        wire.to_ascii_lowercase()
    );
    write_doc(out, "", &method.description.join("\n\n"));
    let redact = fields.iter().any(|field| field.key.ends_with("_token"));
    let debug = if redact { "" } else { "Debug, " };
    let eq = if has_float { "" } else { ", Eq" };
    let default = if fields.iter().any(|f| f.raw.required) {
        ""
    } else {
        ", Default"
    };
    let _ = writeln!(
        out,
        "#[derive({debug}Clone, PartialEq{eq}{default}, Serialize)]"
    );
    out.push_str("#[cfg_attr(feature = \"serde-deserialize\", derive(serde::Deserialize))]\n#[non_exhaustive]\n");
    let _ = writeln!(out, "pub struct {name} {{");
    for field in fields {
        field.emit_field(out);
    }
    if wire == "sendMediaGroup" {
        out.push_str("#[serde(skip)]\npub(crate) attachments: Vec<(String, InputFile)>,\n");
    }
    out.push_str("}\n\n");
    if redact {
        let _ = writeln!(
            out,
            "impl fmt::Debug for {name} {{ fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{ f.debug_struct({name:?}).finish_non_exhaustive() }} }}"
        );
    }
    builders::emit(out, name, fields, ephemeral);
    let _ = writeln!(out, "impl Request for {name} {{");
    let _ = writeln!(
        out,
        "const METHOD: &'static str = {wire:?};\ntype Output = {output};"
    );
    emit_validation(out, fields, wire, ephemeral);
    emit_target_chat_id(out, fields);
    if fields.iter().any(|f| f.key == "allow_paid_broadcast") {
        out.push_str("fn is_paid_broadcast(&self) -> bool {\nself.allow_paid_broadcast.unwrap_or(false)\n}\n");
    }
    if wire == "sendMediaGroup" {
        out.push_str("fn into_files(self) -> Vec<(String, InputFile)> {\nself.attachments\n}\n");
    } else if fields.iter().any(Parameter::is_file) {
        emit_files(out, fields);
    }
    out.push_str("}\n\n");
}

fn emit_target_chat_id(out: &mut String, fields: &[Parameter<'_>]) {
    let Some(chat) = fields.iter().find(|f| f.key == "chat_id") else {
        return;
    };
    let body = match (chat.ty.as_str(), chat.raw.required) {
        ("ChatId", true) => {
            "match self.chat_id { ChatId::Id(id) => Some(id), ChatId::Username(_) => None }"
        }
        ("ChatId", false) => "match self.chat_id { Some(ChatId::Id(id)) => Some(id), _ => None }",
        ("i64", true) => "Some(self.chat_id)",
        ("i64", false) => "self.chat_id",
        _ => return,
    };
    let _ = writeln!(
        out,
        "fn target_chat_id(&self) -> Option<i64> {{\n{body}\n}}"
    );
}

fn emit_validation(out: &mut String, fields: &[Parameter<'_>], wire: &str, ephemeral: bool) {
    let has = |key| fields.iter().any(|f| f.key == key);
    let mut rules = Vec::new();
    if ephemeral {
        rules.push("validate::destination(self.chat_id.is_some(), self.ephemeral_message_parameters.as_ref())");
    }
    if has("inline_message_id") && has("chat_id") && has("message_id") {
        rules.push("validate::message(self.chat_id.is_some(), self.message_id.is_some(), self.inline_message_id.as_deref())");
    }
    if has("text") && has("rich_message") {
        rules.push("validate::text(self.text.is_some(), self.rich_message.is_some())");
    }
    if wire == "sendGift" {
        rules.push("validate::gift(self.chat_id.is_some(), self.user_id.is_some())");
    }
    if wire == "sendMediaGroup" {
        rules.push("validate::send_media_group(&self.media)");
    }
    if wire == "answerShippingQuery" {
        rules.push("validate::shipping_query(self.ok, self.shipping_options.as_deref(), self.error_message.as_deref())");
    }
    if wire == "answerPreCheckoutQuery" {
        rules.push("validate::pre_checkout_query(self.ok, self.error_message.as_deref())");
    }
    if matches!(wire, "sendInvoice" | "createInvoiceLink") {
        rules.push(
            "validate::invoice(&self.currency, self.provider_token.as_deref(), &self.prices)",
        );
    }
    if wire == "setMessageReaction" {
        rules.push("validate::set_message_reaction(self.reaction.as_deref())");
    }
    if wire == "answerInlineQuery" {
        rules.push("validate::inline_query(&self.results)");
    }
    if wire == "sendPaidMedia" {
        rules.push("validate::send_paid_media(self.star_count, &self.media)");
    }
    if let Some((last, rest)) = rules.split_last() {
        out.push_str("fn validate(&self) -> Result<(), &'static str> {\n");
        for rule in rest {
            let _ = writeln!(out, "{rule}?;");
        }
        let _ = writeln!(out, "{last}\n}}");
    }
}

fn emit_files(out: &mut String, fields: &[Parameter<'_>]) {
    let keys: Vec<_> = fields
        .iter()
        .filter(|f| f.is_file())
        .map(|f| &f.raw.name)
        .collect();
    let _ = writeln!(
        out,
        "const FILE_FIELDS: &'static [&'static str] = &{keys:?};"
    );
    out.push_str("fn into_files(self) -> Vec<(String, InputFile)> {\n");
    let mut items = Vec::new();
    for field in fields.iter().filter(|f| f.is_file()) {
        let key = field.key;
        let value = match (field.ty.as_str(), field.raw.required) {
            ("InputFile", true) => format!("Some(self.{key})"),
            ("InputFile", false) => format!("self.{key}"),
            (_, true) => format!("self.{key}.into_upload()"),
            (_, false) => format!("self.{key}.and_then(FileSource::into_upload)"),
        };
        items.push(format!(
            "{value}.map(|file| ({:?}.to_owned(), file))",
            field.raw.name
        ));
    }
    let _ = writeln!(
        out,
        "[{}].into_iter().flatten().collect()\n}}",
        items.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::from_str;

    fn contract() -> RawSpec {
        from_str(include_str!("../../../codegen/telegram/api.json")).expect("pinned Bot API")
    }

    #[test]
    fn reads_method_arguments_and_return_types_from_the_wire_keys() {
        let spec = contract();
        let methods = &spec.methods;
        assert_eq!(methods.len(), 194);
        assert_eq!(methods.values().filter(|m| m.fields.is_empty()).count(), 9);
        let all: Vec<_> = methods.values().flat_map(|m| &m.fields).collect();
        assert_eq!(all.len(), 997);
        assert_eq!(all.iter().filter(|f| f.required).count(), 309);
        assert_eq!(methods.values().filter(|m| m.returns.len() > 1).count(), 7);
        assert_eq!(methods["getUpdates"].returns, ["Array of Update"]);
        assert_eq!(methods["getMe"].returns, ["BotFullInfo"]);
        assert_eq!(methods["setMySettings"].returns, ["Boolean"]);
    }

    #[test]
    fn unknown_field_and_result_types_report_the_full_path() {
        let mut spec = contract();
        let send = spec.methods.get_mut("sendMessage").expect("method");
        let text = send
            .fields
            .iter_mut()
            .find(|f| f.name == "text")
            .expect("text");
        text.types = vec!["Array of MissingType".into()];
        let error = generate(&spec, &BTreeSet::new())
            .expect_err("missing type")
            .to_string();
        assert!(
            error.contains("sendMessage.text") && error.contains("MissingType"),
            "{error}"
        );

        let get = spec.methods.get_mut("getMe").expect("method");
        get.returns.push("Boolean".into());
        let error = generate(&spec, &BTreeSet::new())
            .expect_err("unknown union")
            .to_string();
        assert!(
            error.contains("getMe.returns") && error.contains("Boolean"),
            "{error}"
        );
    }

    #[test]
    fn ambiguities_and_mismatched_paths_stop_generation() {
        let mut spec = contract();
        let send = spec.methods.get_mut("sendMessage").expect("method");
        send.fields[0].name = "text".into();
        let error = generate(&spec, &BTreeSet::new())
            .expect_err("duplicate key")
            .to_string();
        assert!(error.contains("sendMessage.text"), "{error}");

        spec.methods.get_mut("getMe").expect("method").name = "getSomeone".into();
        let error = generate(&spec, &BTreeSet::new())
            .expect_err("wrong endpoint")
            .to_string();
        assert!(
            error.contains("getMe") && error.contains("getSomeone"),
            "{error}"
        );
    }

    #[test]
    fn changing_the_contract_changes_the_public_binding() {
        let mut spec = contract();
        let send = spec.methods.get_mut("sendMessage").expect("method");
        let text = send
            .fields
            .iter_mut()
            .find(|f| f.name == "text")
            .expect("text");
        text.required = false;
        spec.methods.remove("getMe");
        let code = generate(&spec, &BTreeSet::new()).expect("modified spec");
        assert!(!code.contains("impl Request for GetMe {"));
        let body = code
            .split_once("pub struct SendMessage {")
            .expect("sendMessage")
            .1;
        let declaration = body
            .split_once("impl SendMessage {")
            .expect("constructor")
            .0;
        assert!(declaration.contains("pub text: Option<String>"));
    }
}
