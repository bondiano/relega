//! Session key namespaces for Discord guilds, direct messages, and shared channels (`AC-A5.2`).

use std::fmt;

/// Selects how guild channel conversations are keyed in `Registry::keyed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionKeyMode {
    /// Each user owns an isolated registration form per `(guild, channel, user)`.
    #[default]
    PerMember,
    /// Explicitly opt in to a shared form keyed by `(guild, channel)`.
    SharedChannel,
}

/// Stable actor key passed to `Registry::keyed` and durable storage (`AC-A5.2`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiscordSessionKey {
    /// Server conversation isolated to one user inside one channel.
    GuildMember {
        /// Discord guild (server) snowflake ID.
        guild_id: u64,
        /// Discord channel snowflake ID.
        channel_id: u64,
        /// Discord user snowflake ID.
        user_id: u64,
    },
    /// Direct message conversation in a distinct namespace from any guild channel.
    DirectMessage {
        /// Discord DM channel snowflake ID.
        channel_id: u64,
        /// Discord user snowflake ID.
        user_id: u64,
    },
    /// Explicitly shared guild channel conversation operated by multiple participants.
    SharedChannel {
        /// Discord guild (server) snowflake ID.
        guild_id: u64,
        /// Discord channel snowflake ID.
        channel_id: u64,
    },
}

impl DiscordSessionKey {
    /// Build a session key from Discord routing IDs and the chosen [`SessionKeyMode`].
    pub const fn from_context(
        guild_id: Option<u64>,
        channel_id: u64,
        user_id: u64,
        mode: SessionKeyMode,
    ) -> Self {
        match (guild_id, mode) {
            (Some(guild_id), SessionKeyMode::PerMember) => Self::GuildMember {
                guild_id,
                channel_id,
                user_id,
            },
            (Some(guild_id), SessionKeyMode::SharedChannel) => Self::SharedChannel {
                guild_id,
                channel_id,
            },
            (None, _) => Self::DirectMessage {
                channel_id,
                user_id,
            },
        }
    }

    /// Stable address string used by durable SQLite storage (`S7`/`MSG2`).
    pub fn durable_address(&self) -> String {
        match self {
            Self::GuildMember {
                guild_id,
                channel_id,
                user_id,
            } => format!("discord:guild:{guild_id}:ch:{channel_id}:u:{user_id}"),
            Self::DirectMessage {
                channel_id,
                user_id,
            } => format!("discord:dm:{channel_id}:u:{user_id}"),
            Self::SharedChannel {
                guild_id,
                channel_id,
            } => format!("discord:shared:{guild_id}:ch:{channel_id}"),
        }
    }
}

impl fmt::Display for DiscordSessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.durable_address())
    }
}
