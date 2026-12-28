//! Typed Discord event mapping and reply context extraction on Relega's native Discord stack.

use relega_discord::{InteractionEnvelope, InteractionKind};
use relega_discord_types::{GatewayDispatchKind, GuildId, MessageId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::key::{DiscordSessionKey, SessionKeyMode};

/// Button `custom_id` mapped to `"yes"` for confirmation interactions.
pub const CONFIRM_YES_CUSTOM_ID: &str = "profile:confirm:yes";
/// Button `custom_id` mapped to `"no"` for confirmation interactions.
pub const CONFIRM_NO_CUSTOM_ID: &str = "profile:confirm:no";

/// Controls whether an outbound Discord reply attaches confirmation buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplyButtons {
    /// Plain text reply without interactive buttons.
    #[default]
    None,
    /// Attach `Yes` and `No` buttons wired to [`CONFIRM_YES_CUSTOM_ID`] and [`CONFIRM_NO_CUSTOM_ID`].
    ConfirmYesNo,
}

/// Originating Discord response target preserved strictly inside the adapter so
/// channel messages, slash commands, and button interactions use their native response path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplyTarget {
    /// Respond by posting a reply message into the originating channel.
    ChannelMessage {
        /// Channel snowflake ID.
        channel_id: u64,
        /// Source message snowflake ID to reference as a reply.
        reply_to_message_id: u64,
    },
    /// Respond to a slash command interaction via `CHANNEL_MESSAGE_WITH_SOURCE`.
    InteractionCallback {
        /// Discord application snowflake ID.
        application_id: u64,
        /// Interaction snowflake ID.
        interaction_id: u64,
        /// Ephemeral interaction callback token.
        interaction_token: String,
    },
    /// Respond to a button component click via `UPDATE_MESSAGE`.
    ComponentUpdate {
        /// Discord application snowflake ID.
        application_id: u64,
        /// Interaction snowflake ID.
        interaction_id: u64,
        /// Ephemeral interaction callback token.
        interaction_token: String,
        /// Original message carrying the clicked component.
        message_id: u64,
    },
}

impl ReplyTarget {
    /// Short non-secret label suitable for outbox destination records and diagnostics.
    pub fn destination_label(&self) -> String {
        match self {
            Self::ChannelMessage { channel_id, .. } => format!("channel:{channel_id}"),
            Self::InteractionCallback { interaction_id, .. } => {
                format!("interaction:{interaction_id}")
            }
            Self::ComponentUpdate {
                interaction_id,
                message_id,
                ..
            } => format!("component:{interaction_id}:msg:{message_id}"),
        }
    }
}

/// Outbound reply queued or delivered by the Discord adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundReply {
    /// Originating channel or interaction response target.
    pub target: ReplyTarget,
    /// Plain reply text produced by `Profile::step`.
    pub text: String,
    /// Whether to attach `Yes` / `No` confirmation buttons.
    pub buttons: ReplyButtons,
}

/// Typed application event routed into `Registry::keyed` and durable storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordEvent {
    /// Stable Discord snowflake event identifier (`msg:<id>` or `int:<id>`).
    pub event_id: String,
    /// Actor key derived from `(guild, channel, user)` or DM / shared-channel rules.
    pub key: DiscordSessionKey,
    /// Pure text input extracted for `Profile::step`.
    pub scene_input: String,
    /// Originating Discord reply context kept outside `relega-core`.
    pub reply_target: ReplyTarget,
}

fn parse_u64(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

/// Translate a `MESSAGE_CREATE` JSON dispatch payload into a [`DiscordEvent`].
///
/// Bot-authored messages are ignored so the bot never triggers itself.
pub fn map_message_create(msg: &Value, mode: SessionKeyMode) -> Option<DiscordEvent> {
    let author = msg.get("author")?;
    if author.get("bot").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let guild_id = parse_u64(msg.get("guild_id"));
    let channel_id = parse_u64(msg.get("channel_id"))?;
    let user_id = parse_u64(author.get("id"))?;
    let message_id = parse_u64(msg.get("id"))?;
    let content = msg
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some(DiscordEvent {
        event_id: format!("msg:{message_id}"),
        key: DiscordSessionKey::from_context(guild_id, channel_id, user_id, mode),
        scene_input: content,
        reply_target: ReplyTarget::ChannelMessage {
            channel_id,
            reply_to_message_id: message_id,
        },
    })
}

/// Translate an `INTERACTION_CREATE` JSON dispatch payload into a [`DiscordEvent`].
pub fn map_interaction_create(raw: &Value, mode: SessionKeyMode) -> Option<DiscordEvent> {
    let env = InteractionEnvelope::from_json(raw)?;
    if env.user_is_bot {
        return None;
    }
    let channel_id = env.channel_id?.get();
    let guild_id = env.guild_id.map(GuildId::get);
    let user_id = env.user_id.get();
    let application_id = env.application_id.get();
    let interaction_id = env.id.get();
    let interaction_token = env.token.clone();

    let (scene_input, reply_target) = match env.kind {
        InteractionKind::ApplicationCommand => {
            let input = match env.command_name()? {
                "name" => "/name".to_owned(),
                "cancel" => "/cancel".to_owned(),
                _ => return None,
            };
            (
                input,
                ReplyTarget::InteractionCallback {
                    application_id,
                    interaction_id,
                    interaction_token,
                },
            )
        }
        InteractionKind::MessageComponent => {
            let input = match env.custom_id()? {
                CONFIRM_YES_CUSTOM_ID => "yes".to_owned(),
                CONFIRM_NO_CUSTOM_ID => "no".to_owned(),
                _ => return None,
            };
            let message_id = env.message_id.map_or(0, MessageId::get);
            (
                input,
                ReplyTarget::ComponentUpdate {
                    application_id,
                    interaction_id,
                    interaction_token,
                    message_id,
                },
            )
        }
        _ => return None,
    };

    Some(DiscordEvent {
        event_id: format!("int:{interaction_id}"),
        key: DiscordSessionKey::from_context(guild_id, channel_id, user_id, mode),
        scene_input,
        reply_target,
    })
}

/// Translate any supported Gateway v10 dispatch into a [`DiscordEvent`].
pub fn map_gateway_dispatch(
    kind: &GatewayDispatchKind,
    data: &Value,
    mode: SessionKeyMode,
) -> Option<DiscordEvent> {
    match kind {
        GatewayDispatchKind::MessageCreate => map_message_create(data, mode),
        GatewayDispatchKind::InteractionCreate => map_interaction_create(data, mode),
        _ => None,
    }
}
