//! Typed Discord Modals V2 builder and `MODAL_SUBMIT` decoder (`DiscordModal`).

use relega_discord_types::models::ModalInteractionCallbackRequest;
use serde_json::Value;
use thiserror::Error;

/// Failure decoding a Discord `MODAL_SUBMIT` payload into a typed [`DiscordModal`] struct.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ModalDecodeError {
    /// A mandatory field was absent or blank.
    #[error("missing required Discord modal field `{0}`")]
    MissingField(String),
    /// A submitted field could not be parsed into the target Rust type.
    #[error("invalid value for Discord modal field `{field}`: {reason}")]
    InvalidField {
        /// Field `custom_id`.
        field: String,
        /// Parse failure detail.
        reason: String,
    },
}

/// Trait implemented by `#[derive(DiscordModal)]` structs.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `DiscordModal`",
    label = "modal type must derive `DiscordModal`",
    note = "add `#[derive(DiscordModal)]` with `#[modal(id = \"...\", title = \"...\")]` to `{Self}`"
)]
pub trait DiscordModal: Sized {
    /// Modal `custom_id` (`1..=100` bytes).
    const CUSTOM_ID: &'static str;
    /// Modal dialog title (`1..=45` chars).
    const TITLE: &'static str;

    /// Build the Discord Modals V2 callback request ready to pass to `Ctx::show_modal`.
    fn build_modal() -> ModalInteractionCallbackRequest;

    /// Decode submitted `data.components` (supporting both Modals V2 `Label` trees and V1 `ActionRow`s).
    fn from_modal_submit(components: &[Value]) -> Result<Self, ModalDecodeError>;
}

/// Trait parsing a raw submitted modal component JSON object into a Rust field type.
#[diagnostic::on_unimplemented(
    message = "modal field type `{Self}` cannot be decoded from a Discord modal",
    label = "unsupported `DiscordModal` field type",
    note = "use `String`, `bool`, `i64`, `u32`, `Vec<String>`, `Option<T>`, or implement `ModalFieldParse`"
)]
pub trait ModalFieldParse: Sized {
    /// Parse the component's submitted value(s).
    fn parse_modal_component(comp: &Value, field: &str) -> Result<Self, ModalDecodeError>;
}

impl ModalFieldParse for String {
    fn parse_modal_component(comp: &Value, field: &str) -> Result<Self, ModalDecodeError> {
        if let Some(s) = comp.get("value").and_then(Value::as_str) {
            return Ok(s.to_owned());
        }
        if let Some(arr) = comp.get("values").and_then(Value::as_array)
            && let Some(first) = arr.first().and_then(Value::as_str)
        {
            return Ok(first.to_owned());
        }
        Err(ModalDecodeError::MissingField(field.to_owned()))
    }
}

impl ModalFieldParse for bool {
    fn parse_modal_component(comp: &Value, field: &str) -> Result<Self, ModalDecodeError> {
        if let Some(b) = comp.get("value").and_then(Value::as_bool) {
            return Ok(b);
        }
        if let Some(s) = comp.get("value").and_then(Value::as_str) {
            return s
                .parse::<bool>()
                .map_err(|_| ModalDecodeError::InvalidField {
                    field: field.to_owned(),
                    reason: "expected boolean".to_owned(),
                });
        }
        Err(ModalDecodeError::MissingField(field.to_owned()))
    }
}

impl ModalFieldParse for i64 {
    fn parse_modal_component(comp: &Value, field: &str) -> Result<Self, ModalDecodeError> {
        if let Some(n) = comp.get("value").and_then(Value::as_i64) {
            return Ok(n);
        }
        if let Some(s) = comp.get("value").and_then(Value::as_str) {
            return s
                .trim()
                .parse::<i64>()
                .map_err(|_| ModalDecodeError::InvalidField {
                    field: field.to_owned(),
                    reason: "expected integer".to_owned(),
                });
        }
        Err(ModalDecodeError::MissingField(field.to_owned()))
    }
}

impl ModalFieldParse for u32 {
    fn parse_modal_component(comp: &Value, field: &str) -> Result<Self, ModalDecodeError> {
        if let Some(n) = comp.get("value").and_then(Value::as_u64) {
            return u32::try_from(n).map_err(|_| ModalDecodeError::InvalidField {
                field: field.to_owned(),
                reason: "out of u32 range".to_owned(),
            });
        }
        if let Some(s) = comp.get("value").and_then(Value::as_str) {
            return s
                .trim()
                .parse::<u32>()
                .map_err(|_| ModalDecodeError::InvalidField {
                    field: field.to_owned(),
                    reason: "expected unsigned integer".to_owned(),
                });
        }
        Err(ModalDecodeError::MissingField(field.to_owned()))
    }
}

impl ModalFieldParse for Vec<String> {
    fn parse_modal_component(comp: &Value, _field: &str) -> Result<Self, ModalDecodeError> {
        if let Some(arr) = comp.get("values").and_then(Value::as_array) {
            return Ok(arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect());
        }
        Ok(Vec::new())
    }
}

fn find_modal_component<'a>(components: &'a [Value], custom_id: &str) -> Option<&'a Value> {
    for item in components {
        if item.get("custom_id").and_then(Value::as_str) == Some(custom_id) {
            return Some(item);
        }
        // Modals V2 Label (`type: 18`) wraps a single child under `"component"`.
        if let Some(child) = item.get("component")
            && child.get("custom_id").and_then(Value::as_str) == Some(custom_id)
        {
            return Some(child);
        }
        // Legacy V1 ActionRow (`type: 1`) wraps children under `"components"`.
        if let Some(children) = item.get("components").and_then(Value::as_array)
            && let Some(found) = find_modal_component(children, custom_id)
        {
            return Some(found);
        }
    }
    None
}

/// Decode a required modal field by `custom_id` (used by `#[derive(DiscordModal)]`).
pub fn decode_required_field<T: ModalFieldParse>(
    components: &[Value],
    custom_id: &str,
) -> Result<T, ModalDecodeError> {
    let comp = find_modal_component(components, custom_id)
        .ok_or_else(|| ModalDecodeError::MissingField(custom_id.to_owned()))?;
    T::parse_modal_component(comp, custom_id)
}

/// Decode an optional `Option<T>` modal field by `custom_id` (used by `#[derive(DiscordModal)]`).
pub fn decode_optional_field<T: ModalFieldParse>(
    components: &[Value],
    custom_id: &str,
) -> Result<Option<T>, ModalDecodeError> {
    let Some(comp) = find_modal_component(components, custom_id) else {
        return Ok(None);
    };
    if comp
        .get("value")
        .and_then(Value::as_str)
        .is_some_and(str::is_empty)
    {
        return Ok(None);
    }
    T::parse_modal_component(comp, custom_id).map(Some)
}
