//! Pure canonicalizers for deterministic snapshot testing.
//!
//! Produces stable, token-free, human-readable strings for JSON payloads, Bot API
//! call transcripts, inline keyboard grids, formatted text frames, UTF-16 entity
//! spans, and dialog window frames.

use std::fmt::Write as _;

use relega_core::format::{ParseMode, StyledText};
#[cfg(feature = "dialog")]
use relega_flow::dialog::types::{DialogButton, DialogMedia, RenderedWindow};
use relega_telegram_types::model::{InlineKeyboardButton, InlineKeyboardMarkup, MessageEntity};
use serde_json::{Error as JsonError, Map, Value};

use crate::mock::Call;

/// Parse a JSON string and re-serialize it canonically with recursively sorted
/// object keys and two-space indentation.
///
/// # Errors
/// Returns [`JsonError`] if `input` is not valid JSON.
pub fn canonical_json(input: &str) -> Result<String, JsonError> {
    let mut value: Value = serde_json::from_str(input)?;
    value.sort_all_objects();
    serde_json::to_string_pretty(&value)
}

pub(crate) fn canonical_json_value(value: &Value) -> String {
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    serde_json::to_string_pretty(&sorted).unwrap_or_else(|_| sorted.to_string())
}

pub(crate) fn format_calls_transcript(calls: &[Call], omit_empty_body: bool) -> String {
    calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            let header = format!("{}. {}", index + 1, call.method);
            let is_empty_body =
                call.body.is_null() || call.body.as_object().is_some_and(Map::is_empty);
            if omit_empty_body && is_empty_body {
                header
            } else {
                format!("{header}\n{}", canonical_json_value(&call.body))
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Render a numbered, token-free transcript of recorded Bot API calls with
/// canonically sorted JSON bodies.
///
/// Parameterless requests (`null` or empty JSON object `{}`) omit the body block.
/// Use [`crate::mock::transcript`] when empty `{}` bodies should be printed explicitly.
#[must_use]
pub fn calls_transcript(calls: &[Call]) -> String {
    format_calls_transcript(calls, true)
}

/// Render an [`InlineKeyboardMarkup`] as an ASCII grid (`[ label ](payload)`)
/// separated by ` | `, one row per line.
///
/// Covers `callback_data`, URLs, Web Apps, copy-text, inline-switch, login URL,
/// pay, and callback-game buttons.
#[must_use]
pub fn keyboard_grid(markup: &InlineKeyboardMarkup) -> String {
    render_grid(&markup.inline_keyboard, button_cell)
}

/// Render [`StyledText`] using its default parse mode as a `parse_mode` header
/// followed by `---` and the escaped body, pinning escaping rules for `HTML`,
/// `Markdown`, or `MarkdownV2`.
#[must_use]
pub fn formatted_frame(formatted: &StyledText) -> String {
    let (text, mode) = formatted.render();
    format!("parse_mode: {}\n---\n{text}", parse_mode_name(mode))
}

/// Render [`StyledText`] under an explicit [`ParseMode`] override as a
/// `parse_mode` header followed by `---` and the escaped body.
#[must_use]
pub fn formatted_frame_as(formatted: &StyledText, mode: ParseMode) -> String {
    let text = match mode {
        ParseMode::Html => formatted.to_html(),
        ParseMode::Markdown => formatted.to_markdown(),
        ParseMode::MarkdownV2 => formatted.to_markdown_v2(),
    };
    format!("parse_mode: {}\n---\n{text}", parse_mode_name(mode))
}

/// Render [`StyledText`] as plain text (`text: ...`) followed by `---` and one
/// half-open UTF-16 entity span (`[offset..end) kind`) per line, including
/// `url`, `language`, and `custom_emoji_id` metadata when present.
#[must_use]
pub fn entities_frame(formatted: &StyledText) -> String {
    let (text, entities) = formatted.to_entities();
    let rows = entities
        .iter()
        .map(entity_row)
        .collect::<Vec<_>>()
        .join("\n");
    format!("text: {text}\n---\n{rows}")
}

/// Render the full visible frame of a pure dialog [`RenderedWindow`] — parse mode,
/// optional `media:` header, body text, and ASCII button grid when buttons exist.
#[cfg(feature = "dialog")]
#[must_use]
pub fn window_frame(window: &RenderedWindow) -> String {
    let frame = match &window.media {
        Some(media) => {
            let (text, mode) = window.text.render();
            format!(
                "parse_mode: {}\nmedia: {}\n---\n{text}",
                parse_mode_name(mode),
                media_cell(media)
            )
        }
        None => formatted_frame(&window.text),
    };
    if window.buttons.is_empty() {
        frame
    } else {
        format!(
            "{frame}\n---\n{}",
            render_grid(&window.buttons, dialog_button_cell)
        )
    }
}

const fn parse_mode_name(mode: ParseMode) -> &'static str {
    match mode {
        ParseMode::Html => "HTML",
        ParseMode::Markdown => "Markdown",
        ParseMode::MarkdownV2 => "MarkdownV2",
    }
}

fn entity_row(entity: &MessageEntity) -> String {
    let mut line = format!(
        "[{}..{}) {}",
        entity.offset,
        entity.offset + entity.length,
        entity.kind
    );
    if let Some(url) = &entity.url {
        let _ = write!(line, " url={url}");
    }
    if let Some(language) = &entity.language {
        let _ = write!(line, " language={language}");
    }
    if let Some(emoji_id) = &entity.custom_emoji_id {
        let _ = write!(line, " custom_emoji_id={emoji_id}");
    }
    line
}

fn render_grid<T>(rows: &[Vec<T>], cell: fn(&T) -> String) -> String {
    rows.iter()
        .map(|row| row.iter().map(cell).collect::<Vec<_>>().join(" | "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn button_cell(button: &InlineKeyboardButton) -> String {
    format!("[ {} ]({})", button.text, button_payload(button))
}

fn button_payload(button: &InlineKeyboardButton) -> String {
    if let Some(data) = &button.callback_data {
        return data.clone();
    }
    if let Some(url) = &button.url {
        return format!("url:{url}");
    }
    if let Some(web_app) = &button.web_app {
        return format!("web_app:{}", web_app.url);
    }
    if let Some(copy) = &button.copy_text {
        return format!("copy:{}", copy.text);
    }
    if let Some(query) = &button.switch_inline_query {
        return format!("switch:{query}");
    }
    if let Some(query) = &button.switch_inline_query_current_chat {
        return format!("switch_current:{query}");
    }
    if let Some(login) = &button.login_url {
        return format!("login:{}", login.url);
    }
    if button.pay == Some(true) {
        return String::from("pay");
    }
    if button.callback_game.is_some() {
        return String::from("game");
    }
    String::from("-")
}

#[cfg(feature = "dialog")]
fn media_cell(media: &DialogMedia) -> String {
    match media {
        DialogMedia::Photo { media, has_spoiler } => {
            if *has_spoiler {
                format!("photo {media} (spoiler)")
            } else {
                format!("photo {media}")
            }
        }
        DialogMedia::Video { media, has_spoiler } => {
            if *has_spoiler {
                format!("video {media} (spoiler)")
            } else {
                format!("video {media}")
            }
        }
        DialogMedia::Animation { media } => format!("animation {media}"),
        DialogMedia::Document { media } => format!("document {media}"),
    }
}

#[cfg(feature = "dialog")]
fn dialog_button_cell(button: &DialogButton) -> String {
    match button {
        DialogButton::Action { text, action_id } => format!("[ {text} ]({action_id})"),
        DialogButton::ActionArg {
            text,
            action_id,
            arg,
        } => format!("[ {text} ]({action_id}:{arg})"),
        DialogButton::Url { text, url } => format!("[ {text} ](url:{url})"),
        DialogButton::WebApp { text, url } => format!("[ {text} ](web_app:{url})"),
        DialogButton::Noop { text } => format!("[ {text} ](noop)"),
        DialogButton::Back { text } => format!("[ {text} ](back)"),
        DialogButton::Goto {
            text,
            target,
            label,
        } => format!("[ {text} ]({})", label.as_deref().unwrap_or(target)),
        DialogButton::StartSub {
            text,
            sub_id,
            label,
        } => format!("[ {text} ]({})", label.as_deref().unwrap_or(sub_id)),
        DialogButton::Done { text, label } => {
            format!("[ {text} ]({})", label.as_deref().unwrap_or("done"))
        }
    }
}
