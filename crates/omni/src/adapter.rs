//! Open channel adapter contract ([`OmniChannelAdapter`]) and static platform capability
//! declarations ([`ChannelCapabilities`]) enabling graceful UI, form, and streaming degradation
//! across Telegram, Discord, Web, Slack, `WhatsApp`, Matrix, and custom third-party channels.

use serde::{Deserialize, Serialize};

use crate::channel::ChannelId;
use crate::runtime::OmniPushSink;
use crate::ui::{OmniButton, OmniRichText, OmniScreen, OmniTextSpan};

/// Streaming delivery mechanism supported by a channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamingCapability {
    /// Channel does not support live in-place updates; emit only the final complete message.
    #[default]
    None,
    /// Channel supports editing a posted message in place (`chat.update` on Slack, message edit on Discord).
    EditInPlace,
    /// Channel supports native streaming draft frames (Telegram `sendMessageDraft`, WebSocket frames).
    NativeDraft,
}

/// Interactive form / input collection capability supported by a channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormCapability {
    /// Channel supports popup modal dialogs (Discord Modals V2, Slack `views.open`, Web form JSON).
    NativeModal,
    /// Channel collects form fields sequentially via chat prompts (Telegram, `WhatsApp`, Matrix).
    #[default]
    LinearTextPrompts,
}

/// Presentation, interactivity, and transport limits declared by a messaging channel.
///
/// Used by [`crate::OmniRuntime`] and [`OmniScreen::adapt_to_capabilities`] to degrade rich
/// interactive screens, HITL approval cards, forms, and live streams gracefully across diverse
/// platforms (including strict button caps on `WhatsApp` and text-only rooms on Matrix).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "ChannelCapabilities declares orthogonal per-platform feature flags"
)]
pub struct ChannelCapabilities {
    /// Live token streaming strategy.
    pub streaming: StreamingCapability,
    /// Maximum text payload length in Unicode scalar values per single message.
    pub max_message_chars: usize,
    /// Maximum total interactive buttons allowed on a single message (`0` = text fallback).
    pub max_buttons_per_message: usize,
    /// Maximum buttons per horizontal action row (`0` = text fallback).
    pub max_buttons_per_row: usize,
    /// Maximum serialized callback/action payload byte length (`0` = no native callbacks).
    pub max_callback_bytes: usize,
    /// Whether posted messages can be edited in place.
    pub supports_edit: bool,
    /// Whether private ephemeral replies visible only to the invoking user are supported.
    pub supports_ephemeral: bool,
    /// Whether message threads / forum topics are supported.
    pub supports_threads: bool,
    /// Whether emoji reactions are supported.
    pub supports_reactions: bool,
    /// Whether binary media attachments (photos, files, audio) are supported.
    pub supports_attachments: bool,
    /// Form input presentation strategy.
    pub forms: FormCapability,
}

impl Default for ChannelCapabilities {
    fn default() -> Self {
        Self::minimal_text()
    }
}

impl ChannelCapabilities {
    /// Conservative baseline for unknown custom text-only channels.
    #[must_use]
    pub const fn minimal_text() -> Self {
        Self {
            streaming: StreamingCapability::None,
            max_message_chars: 4_096,
            max_buttons_per_message: 0,
            max_buttons_per_row: 0,
            max_callback_bytes: 0,
            supports_edit: false,
            supports_ephemeral: false,
            supports_threads: false,
            supports_reactions: false,
            supports_attachments: false,
            forms: FormCapability::LinearTextPrompts,
        }
    }

    /// Capabilities of Telegram Bot API 10.5.
    #[must_use]
    pub const fn telegram() -> Self {
        Self {
            streaming: StreamingCapability::NativeDraft,
            max_message_chars: 4_096,
            max_buttons_per_message: 100,
            max_buttons_per_row: 8,
            max_callback_bytes: 64,
            supports_edit: true,
            supports_ephemeral: false,
            supports_threads: true,
            supports_reactions: true,
            supports_attachments: true,
            forms: FormCapability::LinearTextPrompts,
        }
    }

    /// Capabilities of native Discord API v10 (Components V2 + Modals V2).
    #[must_use]
    pub const fn discord() -> Self {
        Self {
            streaming: StreamingCapability::EditInPlace,
            max_message_chars: 2_000,
            max_buttons_per_message: 25,
            max_buttons_per_row: 5,
            max_callback_bytes: 100,
            supports_edit: true,
            supports_ephemeral: true,
            supports_threads: true,
            supports_reactions: true,
            supports_attachments: true,
            forms: FormCapability::NativeModal,
        }
    }

    /// Capabilities of Relega Web / Axum WebSocket channels.
    #[must_use]
    pub const fn web() -> Self {
        Self {
            streaming: StreamingCapability::NativeDraft,
            max_message_chars: 65_536,
            max_buttons_per_message: 100,
            max_buttons_per_row: 8,
            max_callback_bytes: 1_024,
            supports_edit: true,
            supports_ephemeral: true,
            supports_threads: true,
            supports_reactions: true,
            supports_attachments: true,
            forms: FormCapability::NativeModal,
        }
    }

    /// Capabilities of Slack (Block Kit + Modals + Socket Mode / Events API).
    #[must_use]
    pub const fn slack() -> Self {
        Self {
            streaming: StreamingCapability::EditInPlace,
            max_message_chars: 3_000,
            max_buttons_per_message: 25,
            max_buttons_per_row: 5,
            max_callback_bytes: 2_000,
            supports_edit: true,
            supports_ephemeral: true,
            supports_threads: true,
            supports_reactions: true,
            supports_attachments: true,
            forms: FormCapability::NativeModal,
        }
    }

    /// Capabilities of `WhatsApp` Cloud API (max 3 interactive reply buttons, no in-place edit).
    #[must_use]
    pub const fn whatsapp() -> Self {
        Self {
            streaming: StreamingCapability::None,
            max_message_chars: 4_096,
            max_buttons_per_message: 3,
            max_buttons_per_row: 3,
            max_callback_bytes: 256,
            supports_edit: false,
            supports_ephemeral: false,
            supports_threads: false,
            supports_reactions: true,
            supports_attachments: true,
            forms: FormCapability::LinearTextPrompts,
        }
    }

    /// Capabilities of Matrix rooms (rich text/HTML, threads, reactions; no native buttons/modals).
    #[must_use]
    pub const fn matrix() -> Self {
        Self {
            streaming: StreamingCapability::EditInPlace,
            max_message_chars: 65_535,
            max_buttons_per_message: 0,
            max_buttons_per_row: 0,
            max_callback_bytes: 0,
            supports_edit: true,
            supports_ephemeral: false,
            supports_threads: true,
            supports_reactions: true,
            supports_attachments: true,
            forms: FormCapability::LinearTextPrompts,
        }
    }

    /// Lookup built-in capabilities for a known [`ChannelId`], falling back to [`Self::minimal_text`].
    #[must_use]
    pub fn for_channel(channel: &ChannelId) -> Self {
        match channel.as_str() {
            "telegram" => Self::telegram(),
            "discord" => Self::discord(),
            "web" => Self::web(),
            "slack" => Self::slack(),
            "whatsapp" => Self::whatsapp(),
            "matrix" => Self::matrix(),
            _ => Self::minimal_text(),
        }
    }
}

/// Open channel adapter contract implemented by built-in and external channel crates
/// (`relega-slack`, `relega-whatsapp`, `relega-matrix`, and custom adapters) and registered on
/// [`crate::OmniRuntime::register_adapter`].
pub trait OmniChannelAdapter: OmniPushSink + Send + Sync {
    /// Canonical [`ChannelId`] handled by this adapter.
    fn channel_id(&self) -> ChannelId;

    /// Presentation, streaming, and interactive capabilities of this channel.
    fn capabilities(&self) -> ChannelCapabilities;
}

/// Adapt an [`OmniScreen`] to target [`ChannelCapabilities`], gracefully degrading interactive
/// button rows (for example `WhatsApp`'s 3-button ceiling or Matrix's text-only rooms) and
/// respecting `supports_edit` and `max_message_chars`.
#[must_use]
pub fn adapt_screen_to_capabilities(screen: &OmniScreen, caps: &ChannelCapabilities) -> OmniScreen {
    let mut adapted = screen.clone();
    if !caps.supports_edit {
        adapted.edit_in_place = false;
    }

    let flat_buttons: Vec<OmniButton> = adapted
        .rows
        .iter()
        .flat_map(|row| row.iter().cloned())
        .collect();

    if flat_buttons.is_empty() {
        truncate_rich_text(&mut adapted.body, caps.max_message_chars);
        return adapted;
    }

    let max_total = caps.max_buttons_per_message;
    let max_row = caps.max_buttons_per_row;
    if max_total == 0 || max_row == 0 {
        adapted.rows.clear();
        append_text_fallback_actions(&mut adapted.body, &flat_buttons, 1);
        truncate_rich_text(&mut adapted.body, caps.max_message_chars);
        return adapted;
    }

    let keep_count = flat_buttons.len().min(max_total);
    let kept = &flat_buttons[..keep_count];
    let overflow = &flat_buttons[keep_count..];

    // Preserve caller row boundaries when all rows already fit; otherwise re-chunk cleanly.
    let rows_fit =
        flat_buttons.len() <= max_total && adapted.rows.iter().all(|row| row.len() <= max_row);
    if !rows_fit {
        adapted.rows = kept.chunks(max_row).map(<[OmniButton]>::to_vec).collect();
    }

    if !overflow.is_empty() {
        append_text_fallback_actions(&mut adapted.body, overflow, keep_count + 1);
    }

    truncate_rich_text(&mut adapted.body, caps.max_message_chars);
    adapted
}

fn append_text_fallback_actions(
    body: &mut OmniRichText,
    buttons: &[OmniButton],
    start_index: usize,
) {
    if !body.spans.is_empty() {
        body.spans.push(OmniTextSpan::Newline);
        body.spans.push(OmniTextSpan::Newline);
    }
    body.spans.push(OmniTextSpan::Bold {
        text: String::from("Actions:"),
    });
    for (offset, btn) in buttons.iter().enumerate() {
        let num = start_index + offset;
        body.spans.push(OmniTextSpan::Newline);
        if let Some(url) = &btn.url {
            body.spans.push(OmniTextSpan::Plain {
                text: format!("{num}. "),
            });
            body.spans.push(OmniTextSpan::Link {
                label: btn.label.clone(),
                url: url.clone(),
            });
        } else {
            body.spans.push(OmniTextSpan::Plain {
                text: format!("{num}. {} (`{}`)", btn.label, btn.action_id),
            });
        }
    }
}

fn truncate_rich_text(body: &mut OmniRichText, max_chars: usize) {
    if max_chars == 0 {
        body.spans.clear();
        return;
    }
    let total_chars = body.to_plain_text().chars().count();
    if total_chars <= max_chars {
        return;
    }
    let budget = max_chars.saturating_sub(3);
    let mut used = 0_usize;
    let mut kept = Vec::with_capacity(body.spans.len());
    for span in body.spans.drain(..) {
        if used >= budget {
            break;
        }
        let rem = budget - used;
        match span {
            OmniTextSpan::Newline => {
                used += 1;
                kept.push(OmniTextSpan::Newline);
            }
            OmniTextSpan::Plain { text } => {
                let clipped = clip_chars(&text, rem);
                used += clipped.chars().count();
                kept.push(OmniTextSpan::Plain { text: clipped });
            }
            OmniTextSpan::Bold { text } => {
                let clipped = clip_chars(&text, rem);
                used += clipped.chars().count();
                kept.push(OmniTextSpan::Bold { text: clipped });
            }
            OmniTextSpan::Italic { text } => {
                let clipped = clip_chars(&text, rem);
                used += clipped.chars().count();
                kept.push(OmniTextSpan::Italic { text: clipped });
            }
            OmniTextSpan::Code { text } => {
                let clipped = clip_chars(&text, rem);
                used += clipped.chars().count();
                kept.push(OmniTextSpan::Code { text: clipped });
            }
            OmniTextSpan::CodeBlock { lang, code } => {
                let clipped = clip_chars(&code, rem);
                used += clipped.chars().count();
                kept.push(OmniTextSpan::CodeBlock {
                    lang,
                    code: clipped,
                });
            }
            OmniTextSpan::Link { label, url } => {
                let clipped = clip_chars(&label, rem);
                used += clipped.chars().count();
                kept.push(OmniTextSpan::Link {
                    label: clipped,
                    url,
                });
            }
        }
    }
    kept.push(OmniTextSpan::Plain {
        text: String::from("..."),
    });
    body.spans = kept;
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}
