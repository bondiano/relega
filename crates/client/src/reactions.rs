//! Type-safe outbound reaction helpers forbidding unsupported `paid` reactions (`E5`: `AC-E5.1`).

use alloc::string::String;
use alloc::vec::Vec;

use relega_types::ChatId;
use relega_types::model::{ReactionType, ReactionTypeCustomEmoji, ReactionTypeEmoji};

use crate::requests::SetMessageReaction;

/// Reaction kinds valid for outbound `setMessageReaction` calls (`AC-E5.1`).
///
/// Deliberately omits `ReactionType::Paid`, which Telegram accepts on incoming updates
/// (`message_reaction`) but forbids bots from sending via `setMessageReaction`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SupportedReaction {
    /// Standard Unicode emoji reaction (for example `"👍"`).
    Emoji(String),
    /// Custom emoji identifier reaction.
    CustomEmoji(String),
}

impl SupportedReaction {
    /// Construct a standard Unicode emoji reaction.
    #[must_use]
    pub fn emoji(emoji: impl Into<String>) -> Self {
        Self::Emoji(emoji.into())
    }

    /// Construct a custom emoji reaction.
    #[must_use]
    pub fn custom_emoji(custom_emoji_id: impl Into<String>) -> Self {
        Self::CustomEmoji(custom_emoji_id.into())
    }

    /// Convert into the Bot API [`ReactionType`] wire representation.
    #[must_use]
    pub fn into_reaction_type(self) -> ReactionType {
        match self {
            Self::Emoji(emoji) => ReactionType::Emoji(ReactionTypeEmoji::new(emoji)),
            Self::CustomEmoji(id) => ReactionType::CustomEmoji(ReactionTypeCustomEmoji::new(id)),
        }
    }
}

impl From<SupportedReaction> for ReactionType {
    fn from(value: SupportedReaction) -> Self {
        value.into_reaction_type()
    }
}

/// Build a [`SetMessageReaction`] request with one or more supported reactions (`AC-E5.1`).
#[must_use]
pub fn set_reactions(
    chat_id: impl Into<ChatId>,
    message_id: i64,
    reactions: impl IntoIterator<Item = SupportedReaction>,
) -> SetMessageReaction {
    let items: Vec<ReactionType> = reactions
        .into_iter()
        .map(SupportedReaction::into_reaction_type)
        .collect();
    SetMessageReaction::new(chat_id, message_id).reaction(items)
}

/// Build a [`SetMessageReaction`] request setting a single supported reaction (`AC-E5.1`).
#[must_use]
pub fn set_reaction(
    chat_id: impl Into<ChatId>,
    message_id: i64,
    reaction: SupportedReaction,
) -> SetMessageReaction {
    set_reactions(chat_id, message_id, [reaction])
}

/// Build a [`SetMessageReaction`] request clearing the bot's reactions on a message (`AC-E5.1`).
#[must_use]
pub fn clear_reactions(chat_id: impl Into<ChatId>, message_id: i64) -> SetMessageReaction {
    SetMessageReaction::new(chat_id, message_id).reaction(Vec::new())
}
