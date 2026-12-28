//! Discord Snowflake identifiers and strongly typed ID newtypes.
//!
//! Discord encodes Snowflakes as decimal strings on the wire (`"123456789012345678"`).
//! [`Snowflake`] deserializes both string and unsigned integer representations and always
//! serializes as a decimal string.

use alloc::string::ToString as _;
use core::error::Error;
use core::fmt;
use core::str::FromStr;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// First millisecond of 2015 in Unix epoch milliseconds (Discord Snowflake epoch).
pub const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

/// Error returned when parsing a [`Snowflake`] from a decimal string fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnowflakeParseError;

impl fmt::Display for SnowflakeParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid Discord snowflake ID")
    }
}

impl Error for SnowflakeParseError {}

/// Raw 64-bit Discord Snowflake identifier.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Snowflake(u64);

impl Snowflake {
    /// Construct a [`Snowflake`] from a raw `u64`.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Return the underlying `u64` value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Creation timestamp in milliseconds since the Unix epoch.
    #[must_use]
    pub const fn timestamp_millis(self) -> u64 {
        (self.0 >> 22).saturating_add(DISCORD_EPOCH_MS)
    }

    /// Internal Discord worker ID (bits 17..=21).
    #[must_use]
    pub const fn worker_id(self) -> u8 {
        ((self.0 & 0x003E_0000) >> 17) as u8
    }

    /// Internal Discord process ID (bits 12..=16).
    #[must_use]
    pub const fn process_id(self) -> u8 {
        ((self.0 & 0x0001_F000) >> 12) as u8
    }

    /// Per-process sequence increment (bits 0..=11).
    #[must_use]
    pub const fn increment(self) -> u16 {
        (self.0 & 0x0FFF) as u16
    }

    /// Shard index responsible for a guild with this Snowflake ID: `(id >> 22) % shard_count`.
    #[must_use]
    pub const fn shard_id(self, shard_count: u64) -> Option<u64> {
        if shard_count == 0 {
            return None;
        }
        Some((self.0 >> 22) % shard_count)
    }
}

impl From<u64> for Snowflake {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl From<Snowflake> for u64 {
    fn from(value: Snowflake) -> Self {
        value.0
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for Snowflake {
    type Err = SnowflakeParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(SnowflakeParseError);
        }
        s.parse::<u64>().map(Self).map_err(|_| SnowflakeParseError)
    }
}

impl Serialize for Snowflake {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

struct SnowflakeVisitor;

impl Visitor<'_> for SnowflakeVisitor {
    type Value = Snowflake;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Discord snowflake as a decimal string or unsigned integer")
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Snowflake(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        u64::try_from(v)
            .map(Snowflake)
            .map_err(|_| E::custom("negative Discord snowflake"))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Snowflake::from_str(v).map_err(|_| E::custom("invalid Discord snowflake string"))
    }
}

impl<'de> Deserialize<'de> for Snowflake {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(SnowflakeVisitor)
    }
}

macro_rules! define_id {
    ($($(#[$meta:meta])* $name:ident),* $(,)?) => {
        $(
            $(#[$meta])*
            #[repr(transparent)]
            #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
            #[serde(transparent)]
            pub struct $name(Snowflake);

            impl $name {
                /// Construct from a raw `u64` snowflake value.
                #[must_use]
                pub const fn new(raw: u64) -> Self {
                    Self(Snowflake::new(raw))
                }

                /// Return the underlying [`Snowflake`].
                #[must_use]
                pub const fn snowflake(self) -> Snowflake {
                    self.0
                }

                /// Return the raw `u64` value.
                #[must_use]
                pub const fn get(self) -> u64 {
                    self.0.get()
                }
            }

            impl From<u64> for $name {
                fn from(value: u64) -> Self {
                    Self::new(value)
                }
            }

            impl From<Snowflake> for $name {
                fn from(value: Snowflake) -> Self {
                    Self(value)
                }
            }

            impl From<$name> for Snowflake {
                fn from(value: $name) -> Self {
                    value.0
                }
            }

            impl fmt::Display for $name {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    fmt::Display::fmt(&self.0, f)
                }
            }

            impl FromStr for $name {
                type Err = SnowflakeParseError;

                fn from_str(s: &str) -> Result<Self, Self::Err> {
                    Snowflake::from_str(s).map(Self)
                }
            }
        )*
    };
}

define_id! {
    /// Discord Application Snowflake ID.
    ApplicationId,
    /// Discord Guild (server) Snowflake ID.
    GuildId,
    /// Discord Channel (or Thread) Snowflake ID.
    ChannelId,
    /// Discord Message Snowflake ID.
    MessageId,
    /// Discord User Snowflake ID.
    UserId,
    /// Discord Role Snowflake ID.
    RoleId,
    /// Discord Custom Emoji Snowflake ID.
    EmojiId,
    /// Discord Sticker Snowflake ID.
    StickerId,
    /// Discord Webhook Snowflake ID.
    WebhookId,
    /// Discord Interaction Snowflake ID.
    InteractionId,
    /// Discord Attachment Snowflake ID.
    AttachmentId,
    /// Discord Application Command Snowflake ID.
    CommandId,
    /// Discord Monetization Entitlement Snowflake ID.
    EntitlementId,
    /// Discord Monetization SKU Snowflake ID.
    SkuId,
    /// Discord Guild Scheduled Event Snowflake ID.
    ScheduledEventId,
    /// Discord Auto Moderation Rule Snowflake ID.
    AutoModRuleId,
    /// Discord Stage Instance Snowflake ID.
    StageInstanceId,
    /// Discord Soundboard Sound Snowflake ID.
    SoundId,
    /// Discord Lobby Snowflake ID.
    LobbyId,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn snowflake_extracts_timestamp_and_shard_and_round_trips() {
        let sf: Snowflake = serde_json::from_str("\"175928847299117063\"").expect("parse str");
        assert_eq!(sf.get(), 175_928_847_299_117_063);
        assert_eq!(sf.timestamp_millis(), 1_462_015_105_796);
        assert_eq!(sf.worker_id(), 1);
        assert_eq!(sf.process_id(), 0);
        assert_eq!(sf.increment(), 7);
        assert_eq!(sf.shard_id(16), Some((175_928_847_299_117_063 >> 22) % 16));
        assert_eq!(sf.shard_id(0), None);
        assert_eq!(
            serde_json::to_string(&sf).expect("serialize"),
            "\"175928847299117063\""
        );
        let from_int: Snowflake = serde_json::from_str("175928847299117063").expect("parse int");
        assert_eq!(from_int, sf);
    }
}
