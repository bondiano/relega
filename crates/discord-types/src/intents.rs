//! Discord Gateway v10 Intents bitflags with privileged-intent awareness.

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

use serde::{Deserialize, Serialize};

/// Bitfield of Discord Gateway v10 Intents.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GatewayIntents(u32);

impl GatewayIntents {
    /// No gateway events requested (`0`, sufficient for interaction-only bots).
    pub const EMPTY: Self = Self(0);
    /// Guild lifecycle, channels, roles, threads, and stage instances (`1 << 0`).
    pub const GUILDS: Self = Self(1 << 0);
    /// Privileged: guild member join/update/remove (`1 << 1`).
    pub const GUILD_MEMBERS: Self = Self(1 << 1);
    /// Guild audit log, bans (`1 << 2`).
    pub const GUILD_MODERATION: Self = Self(1 << 2);
    /// Guild emojis, stickers, soundboard sounds (`1 << 3`).
    pub const GUILD_EXPRESSIONS: Self = Self(1 << 3);
    /// Guild integrations (`1 << 4`).
    pub const GUILD_INTEGRATIONS: Self = Self(1 << 4);
    /// Guild webhooks updates (`1 << 5`).
    pub const GUILD_WEBHOOKS: Self = Self(1 << 5);
    /// Guild invite create/delete (`1 << 6`).
    pub const GUILD_INVITES: Self = Self(1 << 6);
    /// Voice state and voice channel effects (`1 << 7`).
    pub const GUILD_VOICE_STATES: Self = Self(1 << 7);
    /// Privileged: member presence updates (`1 << 8`).
    pub const GUILD_PRESENCES: Self = Self(1 << 8);
    /// Guild message create/update/delete (`1 << 9`).
    pub const GUILD_MESSAGES: Self = Self(1 << 9);
    /// Guild message reactions (`1 << 10`).
    pub const GUILD_MESSAGE_REACTIONS: Self = Self(1 << 10);
    /// Guild typing start (`1 << 11`).
    pub const GUILD_MESSAGE_TYPING: Self = Self(1 << 11);
    /// Direct message create/update/delete (`1 << 12`).
    pub const DIRECT_MESSAGES: Self = Self(1 << 12);
    /// Direct message reactions (`1 << 13`).
    pub const DIRECT_MESSAGE_REACTIONS: Self = Self(1 << 13);
    /// Direct message typing start (`1 << 14`).
    pub const DIRECT_MESSAGE_TYPING: Self = Self(1 << 14);
    /// Privileged: receive message content, embeds, attachments, components (`1 << 15`).
    pub const MESSAGE_CONTENT: Self = Self(1 << 15);
    /// Guild scheduled events (`1 << 16`).
    pub const GUILD_SCHEDULED_EVENTS: Self = Self(1 << 16);
    /// Auto Moderation rule configuration (`1 << 20`).
    pub const AUTO_MODERATION_CONFIGURATION: Self = Self(1 << 20);
    /// Auto Moderation action execution (`1 << 21`).
    pub const AUTO_MODERATION_EXECUTION: Self = Self(1 << 21);
    /// Guild message polls (`1 << 24`).
    pub const GUILD_MESSAGE_POLLS: Self = Self(1 << 24);
    /// Direct message polls (`1 << 25`).
    pub const DIRECT_MESSAGE_POLLS: Self = Self(1 << 25);

    /// Bitmask of all three Discord privileged intents.
    pub const PRIVILEGED: Self =
        Self(Self::GUILD_MEMBERS.0 | Self::GUILD_PRESENCES.0 | Self::MESSAGE_CONTENT.0);

    /// Construct from raw bits.
    #[must_use]
    pub const fn from_bits_retain(bits: u32) -> Self {
        Self(bits)
    }

    /// Return the raw bitfield value.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Returns `true` when all bits in `other` are present.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` when any privileged intent bit is set.
    #[must_use]
    pub const fn has_privileged(self) -> bool {
        (self.0 & Self::PRIVILEGED.0) != 0
    }

    /// Return only the privileged bits present in `self`.
    #[must_use]
    pub const fn privileged_subset(self) -> Self {
        Self(self.0 & Self::PRIVILEGED.0)
    }

    /// Combine two intent masks (`const`-compatible).
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// All non-privileged Gateway intents.
    #[must_use]
    pub const fn non_privileged() -> Self {
        Self(
            Self::GUILDS.0
                | Self::GUILD_MODERATION.0
                | Self::GUILD_EXPRESSIONS.0
                | Self::GUILD_INTEGRATIONS.0
                | Self::GUILD_WEBHOOKS.0
                | Self::GUILD_INVITES.0
                | Self::GUILD_VOICE_STATES.0
                | Self::GUILD_MESSAGES.0
                | Self::GUILD_MESSAGE_REACTIONS.0
                | Self::GUILD_MESSAGE_TYPING.0
                | Self::DIRECT_MESSAGES.0
                | Self::DIRECT_MESSAGE_REACTIONS.0
                | Self::DIRECT_MESSAGE_TYPING.0
                | Self::GUILD_SCHEDULED_EVENTS.0
                | Self::AUTO_MODERATION_CONFIGURATION.0
                | Self::AUTO_MODERATION_EXECUTION.0
                | Self::GUILD_MESSAGE_POLLS.0
                | Self::DIRECT_MESSAGE_POLLS.0,
        )
    }

    /// All defined intents including privileged intents.
    #[must_use]
    pub const fn all() -> Self {
        Self(Self::non_privileged().0 | Self::PRIVILEGED.0)
    }
}

impl BitOr for GatewayIntents {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for GatewayIntents {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for GatewayIntents {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl BitAndAssign for GatewayIntents {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
