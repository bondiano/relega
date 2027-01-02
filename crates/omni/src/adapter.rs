//! Open channel adapter contract ([`OmniChannelAdapter`]) and static platform capability
//! declarations ([`ChannelCapabilities`]) enabling graceful UI, form, and streaming degradation
//! across Telegram, Discord, Web, Slack, `WhatsApp`, Matrix, and custom third-party channels.

use std::time::Duration;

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

/// Policy describing what a channel does when a canonical edit or delete mutation is not
/// natively supported by the destination platform (`M14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsupportedOpBehavior {
    /// Surface an explicit `UnsupportedOperation` status on the copy without pretending success.
    ExplicitStatus,
    /// Post or edit a visible tombstone placeholder when native deletion is unavailable.
    TombstoneEdit,
    /// Audit and skip delivery while preserving canonical history state.
    IgnoreWithAudit,
}

/// Explicit per-channel mutation, reaction, and ephemeral signal support matrix (`M14`, `M16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "declares independent per-channel feature support flags"
)]
pub struct ChannelMutationSupport {
    /// Whether posted messages can be edited in place on this channel.
    pub supports_edit: bool,
    /// Whether posted messages can be deleted on this channel.
    pub supports_delete: bool,
    /// Whether emoji reactions add/remove are supported on this channel.
    pub supports_reactions: bool,
    /// Whether ephemeral typing / presence indicators are supported on this channel.
    pub supports_typing_signal: bool,
    /// Behavior when an edit is attempted and `supports_edit == false`.
    pub unsupported_edit_behavior: UnsupportedOpBehavior,
    /// Behavior when a delete is attempted and `supports_delete == false`.
    pub unsupported_delete_behavior: UnsupportedOpBehavior,
    /// Human-readable operational note documenting platform caveats.
    pub notes: &'static str,
}

impl ChannelMutationSupport {
    /// Resolve mutation/reaction/signal support for a canonical channel tag (`"telegram"`,
    /// `"discord"`, `"web"`, `"slack"`, `"whatsapp"`, `"matrix"`, or custom channels).
    #[must_use]
    pub fn for_channel_str(channel: &str) -> Self {
        match channel {
            "telegram" => Self {
                supports_edit: true,
                supports_delete: true,
                supports_reactions: true,
                supports_typing_signal: true,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "Telegram Bot API supports editMessageText, deleteMessage (48h window), setMessageReaction, and sendChatAction(typing).",
            },
            "discord" => Self {
                supports_edit: true,
                supports_delete: true,
                supports_reactions: true,
                supports_typing_signal: true,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "Discord API v10 supports PATCH/DELETE channel messages, PUT/DELETE reactions, and POST typing indicator.",
            },
            "web" => Self {
                supports_edit: true,
                supports_delete: true,
                supports_reactions: true,
                supports_typing_signal: true,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "Relega WebRooms/WS supports live edit/delete/reaction frames and droppable typing frames.",
            },
            "slack" => Self {
                supports_edit: true,
                supports_delete: true,
                supports_reactions: true,
                supports_typing_signal: false,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "Slack supports chat.update, chat.delete, reactions.add/remove; Slack Bot API has no generic typing indicator (assistant.threads.setStatus is AI-thread only).",
            },
            "whatsapp" => Self {
                supports_edit: false,
                supports_delete: false,
                supports_reactions: true,
                supports_typing_signal: false,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "WhatsApp Cloud API does not support editing or deleting sent bot messages; reactions are supported.",
            },
            "matrix" => Self {
                supports_edit: true,
                supports_delete: true,
                supports_reactions: true,
                supports_typing_signal: true,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "Matrix supports m.replace edits, m.room.redaction deletes, m.reaction, and ephemeral typing EDU.",
            },
            _ => Self {
                supports_edit: false,
                supports_delete: false,
                supports_reactions: false,
                supports_typing_signal: false,
                unsupported_edit_behavior: UnsupportedOpBehavior::ExplicitStatus,
                unsupported_delete_behavior: UnsupportedOpBehavior::ExplicitStatus,
                notes: "Minimal text channel: edits, deletes, reactions, and typing indicators are unsupported and surfaced explicitly.",
            },
        }
    }

    /// Resolve mutation/reaction/signal support for `channel`.
    #[must_use]
    pub fn for_channel(channel: &ChannelId) -> Self {
        Self::for_channel_str(channel.as_str())
    }
}

/// Result of validating one outbound or re-fetched attachment against an [`AttachmentPolicy`] (`M15`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AttachmentValidation {
    /// Attachment satisfies size, MIME type, TTL, and access constraints.
    Allowed,
    /// Attachment exceeds the channel's byte-size ceiling.
    RejectedSizeLimit {
        /// Actual attachment size in bytes.
        size_bytes: u64,
        /// Channel maximum allowed bytes.
        max_bytes: u64,
    },
    /// Attachment MIME type is outside the channel's allowlist.
    RejectedMimeType {
        /// Rejected MIME type string.
        mime_type: String,
    },
    /// Attachment download link or cached reference expired past TTL.
    Expired {
        /// Creation timestamp in epoch milliseconds.
        created_at_ms: u64,
        /// Expiration timestamp in epoch milliseconds.
        expires_at_ms: u64,
        /// Evaluation clock timestamp in epoch milliseconds.
        now_ms: u64,
    },
    /// Requesting or receiving participant's access was revoked before delivery or re-fetch.
    AccessRevoked,
}

/// Per-adapter attachment size, MIME type, link TTL, and re-fetch authorization policy (`M15`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentPolicy {
    /// Maximum allowed attachment size in bytes.
    pub max_bytes: u64,
    /// Allowed MIME type prefixes (for example `"image/"`, `"application/pdf"`, `"text/plain"`).
    pub allowed_mime_prefixes: Vec<String>,
    /// Maximum validity window for attachment links / cached tokens before re-fetch is rejected.
    pub link_ttl: Duration,
    /// Require active case access whenever a participant attempts to download or re-fetch the file.
    pub require_active_access_on_refetch: bool,
}

impl AttachmentPolicy {
    /// Default attachment limits and allowlist for `channel`.
    #[must_use]
    pub fn for_channel(channel: &ChannelId) -> Self {
        let common_mimes = vec![
            String::from("image/"),
            String::from("application/pdf"),
            String::from("text/plain"),
            String::from("text/csv"),
            String::from("application/json"),
            String::from("audio/"),
            String::from("video/"),
        ];
        match channel.as_str() {
            "telegram" => Self {
                max_bytes: 50 * 1024 * 1024,
                allowed_mime_prefixes: common_mimes,
                link_ttl: Duration::from_hours(1),
                require_active_access_on_refetch: true,
            },
            "discord" => Self {
                max_bytes: 25 * 1024 * 1024,
                allowed_mime_prefixes: common_mimes,
                link_ttl: Duration::from_hours(24),
                require_active_access_on_refetch: true,
            },
            "web" => Self {
                max_bytes: 20 * 1024 * 1024,
                allowed_mime_prefixes: common_mimes,
                link_ttl: Duration::from_mins(15),
                require_active_access_on_refetch: true,
            },
            "slack" => Self {
                max_bytes: 100 * 1024 * 1024,
                allowed_mime_prefixes: common_mimes,
                link_ttl: Duration::from_hours(12),
                require_active_access_on_refetch: true,
            },
            _ => Self {
                max_bytes: 10 * 1024 * 1024,
                allowed_mime_prefixes: vec![
                    String::from("image/"),
                    String::from("application/pdf"),
                    String::from("text/plain"),
                ],
                link_ttl: Duration::from_mins(30),
                require_active_access_on_refetch: true,
            },
        }
    }

    /// Evaluate an attachment's authorization, expiry, size limit, and MIME type deterministically.
    #[must_use]
    pub fn validate(
        &self,
        size_bytes: u64,
        mime_type: &str,
        created_at_ms: u64,
        now_ms: u64,
        has_active_access: bool,
    ) -> AttachmentValidation {
        if self.require_active_access_on_refetch && !has_active_access {
            return AttachmentValidation::AccessRevoked;
        }
        let ttl_ms = u64::try_from(self.link_ttl.as_millis()).unwrap_or(u64::MAX);
        let expires_at_ms = created_at_ms.saturating_add(ttl_ms);
        if now_ms >= expires_at_ms {
            return AttachmentValidation::Expired {
                created_at_ms,
                expires_at_ms,
                now_ms,
            };
        }
        if size_bytes > self.max_bytes {
            return AttachmentValidation::RejectedSizeLimit {
                size_bytes,
                max_bytes: self.max_bytes,
            };
        }
        let normalized = mime_type.trim().to_ascii_lowercase();
        let allowed = self
            .allowed_mime_prefixes
            .iter()
            .any(|prefix| normalized.starts_with(prefix.as_str()));
        if !allowed {
            return AttachmentValidation::RejectedMimeType {
                mime_type: mime_type.to_owned(),
            };
        }
        AttachmentValidation::Allowed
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
