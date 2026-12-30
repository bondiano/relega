//! Slack Block Kit, `mrkdwn` rich-text, and Modal View renderers.
//!
//! Compiles portable `relega-omni` UI primitives (`OmniRichText`, `OmniScreen`, `OmniForm`,
//! and HITL approval cards) into valid Slack Block Kit JSON respecting Slack's block, button,
//! and text limits.

use std::fmt::Write as _;

#[cfg(feature = "omni")]
use relega_omni::{
    ChannelCapabilities, OmniButton, OmniButtonStyle, OmniForm, OmniFormFieldKind, OmniRichText,
    OmniScreen, OmniTextSpan,
};
use serde_json::{Map, Value, json};

/// Maximum length of a Slack Block Kit `header` `plain_text` field.
pub const SLACK_MAX_HEADER_CHARS: usize = 150;
/// Maximum length of a Slack Block Kit `section` `mrkdwn` text field.
pub const SLACK_MAX_SECTION_CHARS: usize = 3_000;
/// Maximum buttons inside one Slack `actions` block.
pub const SLACK_MAX_ACTIONS_PER_BLOCK: usize = 5;

/// Escape plain text for Slack `mrkdwn` (`&`, `<`, `>`).
#[must_use]
pub fn escape_mrkdwn(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

/// Build a Slack Block Kit `header` block (clipping safely to [`SLACK_MAX_HEADER_CHARS`]).
#[must_use]
pub fn header_block(title: &str) -> Value {
    let clipped: String = title.chars().take(SLACK_MAX_HEADER_CHARS).collect();
    json!({
        "type": "header",
        "text": {
            "type": "plain_text",
            "text": clipped,
            "emoji": true
        }
    })
}

/// Build a Slack Block Kit `section` block with `mrkdwn` text.
#[must_use]
pub fn section_mrkdwn_block(mrkdwn: &str) -> Value {
    let clipped: String = mrkdwn.chars().take(SLACK_MAX_SECTION_CHARS).collect();
    json!({
        "type": "section",
        "text": {
            "type": "mrkdwn",
            "text": clipped
        }
    })
}

/// Build a Slack Block Kit `divider` block.
#[must_use]
pub fn divider_block() -> Value {
    json!({ "type": "divider" })
}

/// Build a Slack Block Kit `button` element (`style`: `"primary"`, `"danger"`, or omitted).
#[must_use]
pub fn button_element(
    action_id: &str,
    label: &str,
    value: Option<&str>,
    style: Option<&str>,
    url: Option<&str>,
) -> Value {
    let clipped_label: String = label.chars().take(75).collect();
    let mut obj = Map::new();
    obj.insert(String::from("type"), Value::String(String::from("button")));
    obj.insert(
        String::from("text"),
        json!({
            "type": "plain_text",
            "text": clipped_label,
            "emoji": true
        }),
    );
    obj.insert(
        String::from("action_id"),
        Value::String(action_id.to_owned()),
    );
    if let Some(val) = value {
        obj.insert(String::from("value"), Value::String(val.to_owned()));
    }
    if let Some(st) = style {
        obj.insert(String::from("style"), Value::String(st.to_owned()));
    }
    if let Some(link) = url {
        obj.insert(String::from("url"), Value::String(link.to_owned()));
    }
    Value::Object(obj)
}

/// Render an [`OmniRichText`] document into Slack `mrkdwn`.
#[cfg(feature = "omni")]
#[must_use]
pub fn render_rich_text_mrkdwn(rich: &OmniRichText) -> String {
    let mut out = String::new();
    for span in &rich.spans {
        match span {
            OmniTextSpan::Plain { text } => out.push_str(&escape_mrkdwn(text)),
            OmniTextSpan::Bold { text } => {
                let _ = write!(out, "*{}*", escape_mrkdwn(text));
            }
            OmniTextSpan::Italic { text } => {
                let _ = write!(out, "_{}_", escape_mrkdwn(text));
            }
            OmniTextSpan::Code { text } => {
                let _ = write!(out, "`{}`", escape_mrkdwn(text));
            }
            OmniTextSpan::CodeBlock { code, .. } => {
                let _ = write!(out, "\n```\n{}\n```\n", escape_mrkdwn(code));
            }
            OmniTextSpan::Link { label, url } => {
                let _ = write!(out, "<{}|{}>", escape_mrkdwn(url), escape_mrkdwn(label));
            }
            OmniTextSpan::Newline => out.push('\n'),
        }
    }
    out
}

/// Render an [`OmniScreen`] (including HITL `[Approve / Edit Args / Reject]` cards) into
/// `(fallback_text, block_kit_blocks)`.
#[cfg(feature = "omni")]
#[must_use]
pub fn render_screen_blocks(screen: &OmniScreen) -> (String, Vec<Value>) {
    let adapted = screen.adapt_to_capabilities(&ChannelCapabilities::slack());
    let mut blocks = Vec::new();
    if !adapted.title.trim().is_empty() {
        blocks.push(header_block(&adapted.title));
    }
    let mrkdwn = render_rich_text_mrkdwn(&adapted.body);
    if !mrkdwn.trim().is_empty() {
        blocks.push(section_mrkdwn_block(&mrkdwn));
    }
    for (row_idx, row) in adapted.rows.iter().enumerate() {
        if row.is_empty() {
            continue;
        }
        let elements: Vec<Value> = row
            .iter()
            .take(SLACK_MAX_ACTIONS_PER_BLOCK)
            .enumerate()
            .map(|(col_idx, btn)| render_omni_button(btn, row_idx, col_idx))
            .collect();
        blocks.push(json!({
            "type": "actions",
            "block_id": format!("relega_row_{row_idx}"),
            "elements": elements
        }));
    }
    let fallback = if adapted.title.trim().is_empty() {
        adapted.body.to_plain_text()
    } else {
        format!("{}\n{}", adapted.title, adapted.body.to_plain_text())
    };
    (fallback, blocks)
}

#[cfg(feature = "omni")]
fn render_omni_button(btn: &OmniButton, row_idx: usize, col_idx: usize) -> Value {
    let style = match btn.style {
        OmniButtonStyle::Primary | OmniButtonStyle::Success => Some("primary"),
        OmniButtonStyle::Danger => Some("danger"),
        OmniButtonStyle::Secondary => None,
    };
    let action_id = if btn.action_id.is_empty() {
        format!("link_{row_idx}_{col_idx}")
    } else {
        btn.action_id.clone()
    };
    let value = btn.url.is_none().then_some(action_id.as_str());
    button_element(&action_id, &btn.label, value, style, btn.url.as_deref())
}

/// Render an [`struct@OmniForm`] into a Slack Modal `View` JSON object for `views.open`.
///
/// `private_metadata` carries serialized conversation/thread routing coordinates so
/// `view_submission` callbacks route back to the originating Slack channel and thread.
#[cfg(feature = "omni")]
#[must_use]
pub fn render_form_modal_view(form: &OmniForm, private_metadata: Option<&str>) -> Value {
    let title: String = form.title.chars().take(24).collect();
    let blocks: Vec<Value> = form
        .fields
        .iter()
        .map(|field| {
            let element = match &field.kind {
                OmniFormFieldKind::Select { options } => {
                    let slack_opts: Vec<Value> = options
                        .iter()
                        .take(100)
                        .map(|opt| {
                            json!({
                                "text": {
                                    "type": "plain_text",
                                    "text": opt.label.chars().take(75).collect::<String>(),
                                    "emoji": true
                                },
                                "value": opt.value
                            })
                        })
                        .collect();
                    let mut el = Map::new();
                    el.insert(
                        String::from("type"),
                        Value::String(String::from("static_select")),
                    );
                    el.insert(String::from("action_id"), Value::String(field.id.clone()));
                    el.insert(String::from("options"), Value::Array(slack_opts));
                    if let Some(ph) = &field.placeholder {
                        el.insert(
                            String::from("placeholder"),
                            json!({ "type": "plain_text", "text": ph }),
                        );
                    }
                    Value::Object(el)
                }
                OmniFormFieldKind::ShortText | OmniFormFieldKind::MultilineText => {
                    let multiline =
                        field.multiline || matches!(field.kind, OmniFormFieldKind::MultilineText);
                    let mut el = Map::new();
                    el.insert(
                        String::from("type"),
                        Value::String(String::from("plain_text_input")),
                    );
                    el.insert(String::from("action_id"), Value::String(field.id.clone()));
                    el.insert(String::from("multiline"), Value::Bool(multiline));
                    if let Some(ph) = &field.placeholder {
                        el.insert(
                            String::from("placeholder"),
                            json!({ "type": "plain_text", "text": ph }),
                        );
                    }
                    Value::Object(el)
                }
            };
            json!({
                "type": "input",
                "block_id": field.id,
                "optional": !field.required,
                "label": {
                    "type": "plain_text",
                    "text": field.label.chars().take(2_000).collect::<String>(),
                    "emoji": true
                },
                "element": element
            })
        })
        .collect();

    let mut view = Map::new();
    view.insert(String::from("type"), Value::String(String::from("modal")));
    view.insert(String::from("callback_id"), Value::String(form.id.clone()));
    view.insert(
        String::from("title"),
        json!({ "type": "plain_text", "text": title, "emoji": true }),
    );
    view.insert(
        String::from("submit"),
        json!({ "type": "plain_text", "text": "Submit", "emoji": true }),
    );
    view.insert(
        String::from("close"),
        json!({ "type": "plain_text", "text": "Cancel", "emoji": true }),
    );
    if let Some(meta) = private_metadata {
        view.insert(
            String::from("private_metadata"),
            Value::String(meta.to_owned()),
        );
    }
    view.insert(String::from("blocks"), Value::Array(blocks));
    Value::Object(view)
}
