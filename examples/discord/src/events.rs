//! Typed Discord event mapping and reply context extraction.
//!
//! Incoming `twilight_model` Gateway payloads are translated into [`DiscordEvent`]:
//! the portable scene only ever sees `scene_input` (`&str`), bot-authored messages
//! and interactions are dropped to prevent self-loops, and [`ReplyTarget`] stays
//! owned by the Discord adapter to select the right REST or interaction response.

use serde::{Deserialize, Serialize};
use twilight_model::application::interaction::InteractionData;
use twilight_model::gateway::event::Event;
use twilight_model::gateway::payload::incoming::{InteractionCreate, MessageCreate};
use twilight_model::id::Id;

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
///
/// Pairs a stable Discord snowflake `event_id` and [`DiscordSessionKey`] with the
/// pure text `scene_input` and adapter-private [`ReplyTarget`].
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

/// Translate a `MESSAGE_CREATE` payload into a [`DiscordEvent`].
///
/// Bot-authored messages are ignored so the bot never triggers itself.
pub fn map_message_create(msg: &MessageCreate, mode: SessionKeyMode) -> Option<DiscordEvent> {
    if msg.author.bot {
        return None;
    }
    let guild_id = msg.guild_id.map(Id::get);
    let channel_id = msg.channel_id.get();
    let user_id = msg.author.id.get();
    let message_id = msg.id.get();
    Some(DiscordEvent {
        event_id: format!("msg:{message_id}"),
        key: DiscordSessionKey::from_context(guild_id, channel_id, user_id, mode),
        scene_input: msg.content.clone(),
        reply_target: ReplyTarget::ChannelMessage {
            channel_id,
            reply_to_message_id: message_id,
        },
    })
}

/// Translate an `INTERACTION_CREATE` payload (slash commands and confirmation buttons)
/// into a [`DiscordEvent`].
pub fn map_interaction_create(
    interaction: &InteractionCreate,
    mode: SessionKeyMode,
) -> Option<DiscordEvent> {
    let inner = &interaction.0;
    let user = inner.author()?;
    if user.bot {
        return None;
    }
    let channel_id = inner.channel.as_ref().map(|c| c.id.get())?;
    let guild_id = inner.guild_id.map(Id::get);
    let user_id = user.id.get();
    let application_id = inner.application_id.get();
    let interaction_id = inner.id.get();
    let interaction_token = inner.token.clone();

    let (scene_input, reply_target) = match inner.data.as_ref()? {
        InteractionData::ApplicationCommand(cmd) => {
            let input = match cmd.name.as_str() {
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
        InteractionData::MessageComponent(comp) => {
            let input = match comp.custom_id.as_str() {
                CONFIRM_YES_CUSTOM_ID => "yes".to_owned(),
                CONFIRM_NO_CUSTOM_ID => "no".to_owned(),
                _ => return None,
            };
            let message_id = inner.message.as_ref().map_or(0, |m| m.id.get());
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

/// Translate any supported Gateway [`Event`] into a [`DiscordEvent`].
pub fn map_gateway_event(event: &Event, mode: SessionKeyMode) -> Option<DiscordEvent> {
    match event {
        Event::MessageCreate(msg) => map_message_create(msg, mode),
        Event::InteractionCreate(interaction) => map_interaction_create(interaction, mode),
        _ => None,
    }
}
