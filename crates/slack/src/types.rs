//! Core Slack Web API, Events API, Interactions, Socket Mode, and `SlackOptions` types.

use std::fmt;

#[cfg(feature = "omni")]
use relega_omni::{ChannelId, ChannelOptionExt};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Redacted Slack Bot User OAuth Token (`xoxb-...`).
#[derive(Clone)]
pub struct SlackBotToken(SecretString);

impl SlackBotToken {
    /// Wrap a Slack bot token string (`xoxb-...`).
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self(SecretString::from(token.into()))
    }

    /// Expose the raw token strictly at the outbound HTTP Authorization boundary.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for SlackBotToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SlackBotToken([REDACTED])")
    }
}

/// Redacted Slack App-Level Token (`xapp-...`) used for Socket Mode (`apps.connections.open`).
#[derive(Clone)]
pub struct SlackAppToken(SecretString);

impl SlackAppToken {
    /// Wrap a Slack app-level token (`xapp-...`).
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self(SecretString::from(token.into()))
    }

    /// Expose the raw app token strictly at the `apps.connections.open` boundary.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for SlackAppToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SlackAppToken([REDACTED])")
    }
}

/// Redacted Slack Signing Secret verifying `X-Slack-Signature` (`v0=<hmac-sha256>`).
#[derive(Clone)]
pub struct SlackSigningSecret(SecretString);

impl SlackSigningSecret {
    /// Wrap a Slack signing secret.
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Self(SecretString::from(secret.into()))
    }

    /// Expose the signing secret bytes strictly inside the HMAC verifier.
    #[must_use]
    pub fn expose_bytes(&self) -> &[u8] {
        self.0.expose_secret().as_bytes()
    }
}

impl fmt::Debug for SlackSigningSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SlackSigningSecret([REDACTED])")
    }
}

/// Slack-specific presentation and delivery overrides stored in `ChannelOptions::extensions`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "SlackOptions maps directly to independent Slack Web API boolean delivery fields"
)]
pub struct SlackOptions {
    /// Deliver as a private ephemeral message (`chat.postEphemeral`) visible only to the user.
    #[serde(default)]
    pub ephemeral: bool,
    /// Optional Slack thread root timestamp (`thread_ts`) overriding `ChannelPeer::thread_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// Also broadcast a threaded reply to the main channel (`reply_broadcast: true`).
    #[serde(default)]
    pub reply_broadcast: bool,
    /// Enable link unfurling (`unfurl_links`).
    #[serde(default)]
    pub unfurl_links: bool,
    /// Enable media unfurling (`unfurl_media`).
    #[serde(default)]
    pub unfurl_media: bool,
    /// Optional Slack AI Assistant status text (`assistant.threads.setStatus`) emitted while streaming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_status: Option<String>,
    /// Optional Slack interaction `trigger_id` used to open a native Modal (`views.open`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<String>,
}

#[cfg(feature = "omni")]
impl ChannelOptionExt for SlackOptions {
    fn channel_id() -> ChannelId {
        ChannelId::SLACK
    }
}

/// File metadata attached to an inbound Slack message event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackFile {
    /// Slack file ID (e.g. `"F012AB3CD"`).
    pub id: String,
    /// Optional original filename.
    #[serde(default)]
    pub name: Option<String>,
    /// Optional MIME type (e.g. `"image/png"`, `"application/pdf"`).
    #[serde(default)]
    pub mimetype: Option<String>,
    /// Optional private download URL requiring `Authorization: Bearer <bot_token>`.
    #[serde(default)]
    pub url_private_download: Option<String>,
    /// Optional file size in bytes.
    #[serde(default)]
    pub size: Option<u64>,
}

/// Envelope received from Slack Events API HTTP webhook or Socket Mode `events_api` frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SlackEventsEnvelope {
    /// Initial endpoint verification handshake requiring `{ "challenge": "..." }` echo.
    UrlVerification {
        /// Challenge string to echo verbatim.
        challenge: String,
    },
    /// Standard event delivery wrapper.
    EventCallback {
        /// Workspace / Team ID (`T...`).
        #[serde(default)]
        team_id: Option<String>,
        /// Unique Slack event ID for deduplication.
        #[serde(default)]
        event_id: Option<String>,
        /// Unix timestamp of the event.
        #[serde(default)]
        event_time: Option<u64>,
        /// Inner Slack event object.
        event: Box<SlackEvent>,
    },
}

/// Inner Slack event dispatched inside [`SlackEventsEnvelope::EventCallback`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SlackEvent {
    /// Channel, group, or DM message.
    Message {
        /// Target Slack channel ID (`C...`, `D...`, `G...`).
        channel: String,
        /// Author Slack user ID (`U...`), absent for some bot/system subtypes.
        #[serde(default)]
        user: Option<String>,
        /// Optional bot ID when posted by an app/bot (ignored by default to avoid loops).
        #[serde(default)]
        bot_id: Option<String>,
        /// Optional message subtype (e.g. `"bot_message"`, `"message_changed"`).
        #[serde(default)]
        subtype: Option<String>,
        /// Message text body.
        #[serde(default)]
        text: Option<String>,
        /// Unique message timestamp identifier (`ts`).
        #[serde(default)]
        ts: Option<String>,
        /// Parent thread root timestamp (`thread_ts`), if inside a thread.
        #[serde(default)]
        thread_ts: Option<String>,
        /// Attached files, if any.
        #[serde(default)]
        files: Vec<SlackFile>,
    },
    /// Explicit `@bot` mention in a public or private channel.
    AppMention {
        /// Target Slack channel ID.
        channel: String,
        /// Invoking Slack user ID.
        user: String,
        /// Mention text body.
        #[serde(default)]
        text: String,
        /// Unique message timestamp identifier.
        #[serde(default)]
        ts: Option<String>,
        /// Parent thread root timestamp, if inside a thread.
        #[serde(default)]
        thread_ts: Option<String>,
        /// Attached files, if any.
        #[serde(default)]
        files: Vec<SlackFile>,
    },
    /// Emoji reaction added to a message.
    ReactionAdded {
        /// User who added the reaction.
        user: String,
        /// Emoji shortcode name (without colons).
        reaction: String,
        /// Target item metadata.
        item: SlackReactionItem,
    },
    /// Emoji reaction removed from a message.
    ReactionRemoved {
        /// User who removed the reaction.
        user: String,
        /// Emoji shortcode name.
        reaction: String,
        /// Target item metadata.
        item: SlackReactionItem,
    },
    /// Any other Slack event type preserved as raw JSON.
    #[serde(other)]
    Other,
}

/// Target message coordinates for Slack reaction events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackReactionItem {
    /// Channel containing the reacted message.
    #[serde(default)]
    pub channel: Option<String>,
    /// Message timestamp (`ts`).
    #[serde(default)]
    pub ts: Option<String>,
}

/// Minimal Slack user reference inside interactive payloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackUserRef {
    /// User ID (`U...`).
    pub id: String,
    /// Optional username.
    #[serde(default)]
    pub username: Option<String>,
    /// Optional display name.
    #[serde(default)]
    pub name: Option<String>,
}

/// Minimal Slack team / workspace reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackTeamRef {
    /// Team ID (`T...`).
    pub id: String,
}

/// Minimal Slack channel reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackChannelRef {
    /// Channel ID (`C...`, `D...`, `G...`).
    pub id: String,
}

/// Single Block Kit interactive action entry (`block_actions`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackBlockAction {
    /// Developer-supplied action identifier.
    pub action_id: String,
    /// Optional block identifier.
    #[serde(default)]
    pub block_id: Option<String>,
    /// Optional action value (for buttons, static selects, etc.).
    #[serde(default)]
    pub value: Option<String>,
}

/// Submitted Slack modal view payload (`view_submission`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlackSubmittedView {
    /// Modal callback identifier matching `OmniForm::id`.
    pub callback_id: String,
    /// Optional private metadata carrying conversation/thread routing coordinates.
    #[serde(default)]
    pub private_metadata: Option<String>,
    /// Nested `{ "values": { block_id: { action_id: { value / selected_option } } } }`.
    #[serde(default)]
    pub state: Option<Value>,
}

/// Slack interactive callback payload (`block_actions` or `view_submission`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SlackInteractionPayload {
    /// Button click, select menu choice, or other Block Kit action.
    BlockActions {
        /// Acting user.
        user: SlackUserRef,
        /// Workspace reference.
        #[serde(default)]
        team: Option<SlackTeamRef>,
        /// Originating channel.
        #[serde(default)]
        channel: Option<SlackChannelRef>,
        /// Trigger ID usable for opening a modal within 3 seconds.
        #[serde(default)]
        trigger_id: Option<String>,
        /// Originating message metadata (for `ts` / `thread_ts`).
        #[serde(default)]
        message: Option<Value>,
        /// Fired Block Kit actions.
        #[serde(default)]
        actions: Vec<SlackBlockAction>,
    },
    /// User submitted a Slack Modal dialog.
    ViewSubmission {
        /// Submitting user.
        user: SlackUserRef,
        /// Workspace reference.
        #[serde(default)]
        team: Option<SlackTeamRef>,
        /// Submitted modal view contents.
        view: SlackSubmittedView,
    },
    /// Any other Slack interactive callback kind.
    #[serde(other)]
    Other,
}

/// Slack Slash Command webhook / Socket Mode payload (`/deploy v0.3.0`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackSlashCommand {
    /// Workspace team ID (`T...`).
    #[serde(default)]
    pub team_id: Option<String>,
    /// Originating channel ID (`C...`, `D...`).
    pub channel_id: String,
    /// Invoking user ID (`U...`).
    pub user_id: String,
    /// Optional username.
    #[serde(default)]
    pub user_name: Option<String>,
    /// Command name including leading slash (e.g. `"/deploy"`).
    pub command: String,
    /// Raw argument text following the command.
    #[serde(default)]
    pub text: String,
    /// Trigger ID usable to open a Modal.
    #[serde(default)]
    pub trigger_id: Option<String>,
    /// Ephemeral/delayed response webhook URL.
    #[serde(default)]
    pub response_url: Option<String>,
}

/// Request payload for `chat.postMessage`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PostMessageRequest {
    /// Destination channel ID.
    pub channel: String,
    /// Fallback plain/mrkdwn text (required by Slack for notifications & accessibility).
    pub text: String,
    /// Optional Block Kit blocks array.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Value>,
    /// Optional thread root timestamp (`thread_ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    /// Broadcast threaded reply to channel.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reply_broadcast: bool,
    /// Unfurl links.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unfurl_links: bool,
    /// Unfurl media.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unfurl_media: bool,
}

/// Response fields returned by `chat.postMessage` / `chat.update`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackMessageReceipt {
    /// Target channel ID.
    #[serde(default)]
    pub channel: String,
    /// Slack message timestamp identifier (`ts`).
    #[serde(default)]
    pub ts: String,
}

/// Request payload for `chat.update` (used for edit-in-place and coalesced streaming).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateMessageRequest {
    /// Channel containing the message.
    pub channel: String,
    /// Message timestamp (`ts`) to update.
    pub ts: String,
    /// Updated text.
    pub text: String,
    /// Optional updated Block Kit blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Value>,
}

/// Request payload for `chat.postEphemeral`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PostEphemeralRequest {
    /// Destination channel ID.
    pub channel: String,
    /// Target user ID who can see the ephemeral message.
    pub user: String,
    /// Fallback text.
    pub text: String,
    /// Optional Block Kit blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Value>,
    /// Optional thread root timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
}

/// Request payload for `views.open` (Slack Modals).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenViewRequest {
    /// Trigger ID received from a Slack interaction or slash command.
    pub trigger_id: String,
    /// Block Kit modal view JSON object.
    pub view: Value,
}

/// Request payload for `assistant.threads.setStatus` (typing / streaming indicator in Slack AI threads).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantSetStatusRequest {
    /// Assistant thread channel ID.
    pub channel_id: String,
    /// Assistant thread root `thread_ts`.
    pub thread_ts: String,
    /// Status string (empty string clears the indicator).
    pub status: String,
}

/// Response from `apps.connections.open` returning a Socket Mode WSS URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketModeOpenResponse {
    /// Short-lived `wss://` endpoint URL for Socket Mode.
    pub url: String,
}

/// Response from `auth.test`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthTestResponse {
    /// Workspace team ID.
    #[serde(default)]
    pub team_id: Option<String>,
    /// Bot user ID.
    #[serde(default)]
    pub user_id: Option<String>,
    /// Bot ID.
    #[serde(default)]
    pub bot_id: Option<String>,
}

/// Standard Slack Web API JSON wrapper (`{ "ok": true|false, "error": ... }`).
#[derive(Clone, Debug, Deserialize)]
pub struct SlackApiEnvelope<T> {
    /// True when the API call succeeded.
    pub ok: bool,
    /// Slack error code when `ok == false` (e.g. `"channel_not_found"`, `"ratelimited"`).
    #[serde(default)]
    pub error: Option<String>,
    /// Flattened payload fields when `ok == true`.
    #[serde(flatten)]
    pub data: Option<T>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires `fn(&bool) -> bool`"
)]
const fn is_false(v: &bool) -> bool {
    !*v
}
