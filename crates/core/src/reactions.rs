//! Typed reaction diffing, count deltas, totals, and sorting helpers (`E5`: `AC-E5.1`).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use relega_types::model::{
    Chat, MessageReactionCountUpdated, MessageReactionUpdated, ReactionCount, ReactionType, User,
};

/// Canonical key distinguishing emoji, custom emoji, and paid reactions (`AC-E5.1`).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReactionKey {
    /// Standard Unicode emoji reaction.
    Emoji(String),
    /// Custom emoji identifier reaction.
    CustomEmoji(String),
    /// Paid Telegram Stars reaction (valid on incoming updates; rejected on outbound `setMessageReaction`).
    Paid,
    /// Future Bot API reaction type unrecognized by this version of Relega.
    Other,
}

impl ReactionKey {
    /// Extract the canonical key from a Bot API [`ReactionType`].
    #[must_use]
    pub fn from_reaction(reaction: &ReactionType) -> Self {
        match reaction {
            ReactionType::Emoji(e) => Self::Emoji(e.emoji.clone()),
            ReactionType::CustomEmoji(c) => Self::CustomEmoji(c.custom_emoji_id.clone()),
            ReactionType::Paid(_) => Self::Paid,
            _ => Self::Other,
        }
    }
}

/// Computed diff of one [`MessageReactionUpdated`] event (`AC-E5.1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionDiff<'a> {
    /// Target chat where the reaction changed.
    pub chat: &'a Chat,
    /// Target message identifier.
    pub message_id: i64,
    /// Individual user who changed reactions, if not acting on behalf of a chat.
    pub user: Option<&'a User>,
    /// Chat on whose behalf the reaction was changed, if anonymous/channel.
    pub actor_chat: Option<&'a Chat>,
    /// Reactions present in `new_reaction` and absent from `old_reaction`.
    pub added: Vec<&'a ReactionType>,
    /// Reactions present in `old_reaction` and absent from `new_reaction`.
    pub removed: Vec<&'a ReactionType>,
}

impl<'a> ReactionDiff<'a> {
    /// Compute added and removed reaction sets from a Telegram `message_reaction` update.
    #[must_use]
    pub fn from_update(update: &'a MessageReactionUpdated) -> Self {
        let old_keys: Vec<ReactionKey> = update
            .old_reaction
            .iter()
            .map(ReactionKey::from_reaction)
            .collect();
        let new_keys: Vec<ReactionKey> = update
            .new_reaction
            .iter()
            .map(ReactionKey::from_reaction)
            .collect();

        let added = update
            .new_reaction
            .iter()
            .zip(&new_keys)
            .filter(|(_, key)| !old_keys.contains(key))
            .map(|(reaction, _)| reaction)
            .collect();
        let removed = update
            .old_reaction
            .iter()
            .zip(&old_keys)
            .filter(|(_, key)| !new_keys.contains(key))
            .map(|(reaction, _)| reaction)
            .collect();

        Self {
            chat: &update.chat,
            message_id: update.message_id,
            user: update.user.as_deref(),
            actor_chat: update.actor_chat.as_deref(),
            added,
            removed,
        }
    }

    /// Whether the reaction was performed on behalf of a chat (`actor_chat.is_some()`).
    #[must_use]
    pub const fn is_by_chat(&self) -> bool {
        self.actor_chat.is_some()
    }

    /// Returns `true` if `emoji` was newly added in this event.
    #[must_use]
    pub fn added_emoji(&self, emoji: &str) -> bool {
        self.added
            .iter()
            .any(|r| matches!(r, ReactionType::Emoji(e) if e.emoji == emoji))
    }

    /// Returns `true` if `emoji` was removed in this event.
    #[must_use]
    pub fn removed_emoji(&self, emoji: &str) -> bool {
        self.removed
            .iter()
            .any(|r| matches!(r, ReactionType::Emoji(e) if e.emoji == emoji))
    }

    /// Returns `true` if `custom_emoji_id` was newly added in this event.
    #[must_use]
    pub fn added_custom_emoji(&self, custom_emoji_id: &str) -> bool {
        self.added.iter().any(
            |r| matches!(r, ReactionType::CustomEmoji(c) if c.custom_emoji_id == custom_emoji_id),
        )
    }

    /// Returns `true` if a paid reaction was added in this event.
    #[must_use]
    pub fn added_paid(&self) -> bool {
        self.added
            .iter()
            .any(|r| matches!(r, ReactionType::Paid(_)))
    }
}

/// Signed count change for one reaction type between two snapshots (`AC-E5.1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionCountDelta {
    /// Reaction identity.
    pub reaction: ReactionKey,
    /// Previous total count (0 if absent).
    pub previous: i64,
    /// Current total count (0 if absent).
    pub current: i64,
    /// Signed change `current - previous`.
    pub delta: i64,
}

/// Summary helpers over [`MessageReactionCountUpdated`] (`AC-E5.1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionCountSummary<'a> {
    /// Source update.
    pub update: &'a MessageReactionCountUpdated,
}

impl<'a> ReactionCountSummary<'a> {
    /// Wrap a [`MessageReactionCountUpdated`] payload.
    #[must_use]
    pub const fn new(update: &'a MessageReactionCountUpdated) -> Self {
        Self { update }
    }

    /// Sum of `total_count` across all reactions on the message.
    #[must_use]
    pub fn total_reactions(&self) -> i64 {
        self.update
            .reactions
            .iter()
            .fold(0_i64, |acc, item| acc.saturating_add(item.total_count))
    }

    /// Look up the total count for one reaction key.
    #[must_use]
    pub fn count_of(&self, target: &ReactionKey) -> i64 {
        self.update
            .reactions
            .iter()
            .find(|item| ReactionKey::from_reaction(&item.kind) == *target)
            .map_or(0, |item| item.total_count)
    }

    /// Return reactions sorted from most popular to least popular (tie-broken deterministically by key).
    #[must_use]
    pub fn sorted_popular(&self) -> Vec<&'a ReactionCount> {
        let mut items: Vec<&'a ReactionCount> = self.update.reactions.iter().collect();
        items.sort_by(|a, b| {
            b.total_count.cmp(&a.total_count).then_with(|| {
                ReactionKey::from_reaction(&a.kind).cmp(&ReactionKey::from_reaction(&b.kind))
            })
        });
        items
    }

    /// Compute signed deltas relative to a previous reaction-count list (`AC-E5.1`).
    #[must_use]
    pub fn deltas_since(&self, previous: &[ReactionCount]) -> Vec<ReactionCountDelta> {
        let mut prev_map: BTreeMap<ReactionKey, i64> = BTreeMap::new();
        for item in previous {
            prev_map.insert(ReactionKey::from_reaction(&item.kind), item.total_count);
        }
        let mut curr_map: BTreeMap<ReactionKey, i64> = BTreeMap::new();
        for item in &self.update.reactions {
            curr_map.insert(ReactionKey::from_reaction(&item.kind), item.total_count);
        }

        let mut all_keys = BTreeMap::new();
        for (k, v) in &prev_map {
            all_keys.insert(k.clone(), (*v, 0_i64));
        }
        for (k, v) in &curr_map {
            all_keys
                .entry(k.clone())
                .and_modify(|pair| pair.1 = *v)
                .or_insert((0_i64, *v));
        }

        all_keys
            .into_iter()
            .filter_map(|(reaction, (previous, current))| {
                let delta = current.saturating_sub(previous);
                (delta != 0).then_some(ReactionCountDelta {
                    reaction,
                    previous,
                    current,
                    delta,
                })
            })
            .collect()
    }
}
