//! 64-bit Discord permission bitflags (`Permissions`).
//!
//! Serializes and deserializes as a decimal string per Discord API v10 wire rules,
//! while also tolerating raw integers during deserialization.

use alloc::string::ToString as _;
use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, Not};

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// Bitfield of Discord guild, role, channel, and application permissions.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Permissions(u64);

impl Permissions {
    /// Empty permission set (`0`).
    pub const EMPTY: Self = Self(0);
    /// Allows creation of instant invites (`1 << 0`).
    pub const CREATE_INSTANT_INVITE: Self = Self(1 << 0);
    /// Allows kicking members (`1 << 1`).
    pub const KICK_MEMBERS: Self = Self(1 << 1);
    /// Allows banning members (`1 << 2`).
    pub const BAN_MEMBERS: Self = Self(1 << 2);
    /// Allows all permissions and bypasses channel permission overwrites (`1 << 3`).
    pub const ADMINISTRATOR: Self = Self(1 << 3);
    /// Allows management and editing of channels (`1 << 4`).
    pub const MANAGE_CHANNELS: Self = Self(1 << 4);
    /// Allows management and editing of the guild (`1 << 5`).
    pub const MANAGE_GUILD: Self = Self(1 << 5);
    /// Allows for the addition of reactions to messages (`1 << 6`).
    pub const ADD_REACTIONS: Self = Self(1 << 6);
    /// Allows for viewing of audit logs (`1 << 7`).
    pub const VIEW_AUDIT_LOG: Self = Self(1 << 7);
    /// Allows for using priority speaker in a voice channel (`1 << 8`).
    pub const PRIORITY_SPEAKER: Self = Self(1 << 8);
    /// Allows the user to go live (`1 << 9`).
    pub const STREAM: Self = Self(1 << 9);
    /// Allows guild members to view a channel (`1 << 10`).
    pub const VIEW_CHANNEL: Self = Self(1 << 10);
    /// Allows sending messages in a channel (`1 << 11`).
    pub const SEND_MESSAGES: Self = Self(1 << 11);
    /// Allows sending of `/tts` messages (`1 << 12`).
    pub const SEND_TTS_MESSAGES: Self = Self(1 << 12);
    /// Allows deletion of other users messages (`1 << 13`).
    pub const MANAGE_MESSAGES: Self = Self(1 << 13);
    /// Links sent by users with this permission will be auto-embedded (`1 << 14`).
    pub const EMBED_LINKS: Self = Self(1 << 14);
    /// Allows for uploading images and files (`1 << 15`).
    pub const ATTACH_FILES: Self = Self(1 << 15);
    /// Allows for reading of message history (`1 << 16`).
    pub const READ_MESSAGE_HISTORY: Self = Self(1 << 16);
    /// Allows using `@everyone` and `@here` (`1 << 17`).
    pub const MENTION_EVERYONE: Self = Self(1 << 17);
    /// Allows usage of custom emojis from different servers (`1 << 18`).
    pub const USE_EXTERNAL_EMOJIS: Self = Self(1 << 18);
    /// Allows viewing guild insights (`1 << 19`).
    pub const VIEW_GUILD_INSIGHTS: Self = Self(1 << 19);
    /// Allows connecting to a voice channel (`1 << 20`).
    pub const CONNECT: Self = Self(1 << 20);
    /// Allows speaking in a voice channel (`1 << 21`).
    pub const SPEAK: Self = Self(1 << 21);
    /// Allows muting members in a voice channel (`1 << 22`).
    pub const MUTE_MEMBERS: Self = Self(1 << 22);
    /// Allows deafening members in a voice channel (`1 << 23`).
    pub const DEAFEN_MEMBERS: Self = Self(1 << 23);
    /// Allows moving members between voice channels (`1 << 24`).
    pub const MOVE_MEMBERS: Self = Self(1 << 24);
    /// Allows using voice-activity-detection in a voice channel (`1 << 25`).
    pub const USE_VAD: Self = Self(1 << 25);
    /// Allows modification of own nickname (`1 << 26`).
    pub const CHANGE_NICKNAME: Self = Self(1 << 26);
    /// Allows modification of other users' nicknames (`1 << 27`).
    pub const MANAGE_NICKNAMES: Self = Self(1 << 27);
    /// Allows management and editing of roles (`1 << 28`).
    pub const MANAGE_ROLES: Self = Self(1 << 28);
    /// Allows management and editing of webhooks (`1 << 29`).
    pub const MANAGE_WEBHOOKS: Self = Self(1 << 29);
    /// Allows creating, editing, and deleting emojis, stickers, and soundboard sounds (`1 << 30`).
    pub const MANAGE_GUILD_EXPRESSIONS: Self = Self(1 << 30);
    /// Allows members to use application commands (`1 << 31`).
    pub const USE_APPLICATION_COMMANDS: Self = Self(1 << 31);
    /// Allows requesting to speak in stage channels (`1 << 32`).
    pub const REQUEST_TO_SPEAK: Self = Self(1 << 32);
    /// Allows editing and deleting scheduled events (`1 << 33`).
    pub const MANAGE_EVENTS: Self = Self(1 << 33);
    /// Allows deleting/archiving threads and viewing all private threads (`1 << 34`).
    pub const MANAGE_THREADS: Self = Self(1 << 34);
    /// Allows creating public and announcement threads (`1 << 35`).
    pub const CREATE_PUBLIC_THREADS: Self = Self(1 << 35);
    /// Allows creating private threads (`1 << 36`).
    pub const CREATE_PRIVATE_THREADS: Self = Self(1 << 36);
    /// Allows usage of custom stickers from other servers (`1 << 37`).
    pub const USE_EXTERNAL_STICKERS: Self = Self(1 << 37);
    /// Allows sending messages in threads (`1 << 38`).
    pub const SEND_MESSAGES_IN_THREADS: Self = Self(1 << 38);
    /// Allows using Embedded Apps (Activities) in a voice channel (`1 << 39`).
    pub const USE_EMBEDDED_ACTIVITIES: Self = Self(1 << 39);
    /// Allows timing out users (`1 << 40`).
    pub const MODERATE_MEMBERS: Self = Self(1 << 40);
    /// Allows viewing role subscription insights (`1 << 41`).
    pub const VIEW_CREATOR_MONETIZATION_ANALYTICS: Self = Self(1 << 41);
    /// Allows using soundboard in a voice channel (`1 << 42`).
    pub const USE_SOUNDBOARD: Self = Self(1 << 42);
    /// Allows creating emojis, stickers, and soundboard sounds (`1 << 43`).
    pub const CREATE_GUILD_EXPRESSIONS: Self = Self(1 << 43);
    /// Allows creating scheduled events (`1 << 44`).
    pub const CREATE_EVENTS: Self = Self(1 << 44);
    /// Allows using custom soundboard sounds from different servers (`1 << 45`).
    pub const USE_EXTERNAL_SOUNDS: Self = Self(1 << 45);
    /// Allows sending voice messages (`1 << 46`).
    pub const SEND_VOICE_MESSAGES: Self = Self(1 << 46);
    /// Allows sending polls (`1 << 49`).
    pub const SEND_POLLS: Self = Self(1 << 49);
    /// Allows user-installed apps to send public responses (`1 << 50`).
    pub const USE_EXTERNAL_APPS: Self = Self(1 << 50);
    /// Allows pinning and unpinning messages (`1 << 51`).
    pub const PIN_MESSAGES: Self = Self(1 << 51);
    /// Allows bypassing channel slowmode (`1 << 52`).
    pub const BYPASS_SLOWMODE: Self = Self(1 << 52);

    /// Construct from raw bits.
    #[must_use]
    pub const fn from_bits_retain(bits: u64) -> Self {
        Self(bits)
    }

    /// Return the raw 64-bit mask.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Returns `true` if no permissions are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` when every bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` when at least one bit in `other` is set in `self`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Returns `true` if `self` holds `ADMINISTRATOR` or all bits of `required`.
    #[must_use]
    pub const fn satisfies(self, required: Self) -> bool {
        self.contains(Self::ADMINISTRATOR) || self.contains(required)
    }

    /// Combine two permission sets (const-friendly alternative to `|`).
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Remove bits in `other` from `self`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// All currently defined Discord permission bits.
    #[must_use]
    pub const fn all() -> Self {
        Self(((1_u64 << 47) - 1) | (1_u64 << 49) | (1_u64 << 50) | (1_u64 << 51) | (1_u64 << 52))
    }
}

impl BitOr for Permissions {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for Permissions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for Permissions {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl BitAndAssign for Permissions {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl BitXor for Permissions {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self::Output {
        Self(self.0 ^ rhs.0)
    }
}

impl Not for Permissions {
    type Output = Self;
    fn not(self) -> Self::Output {
        Self(!self.0)
    }
}

impl Serialize for Permissions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

struct PermissionsVisitor;

impl Visitor<'_> for PermissionsVisitor {
    type Value = Permissions;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Discord permission bitfield as a decimal string or unsigned integer")
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Permissions(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        v.parse::<u64>()
            .map(Permissions)
            .map_err(|_| E::custom("invalid Discord permissions bitfield"))
    }
}

impl<'de> Deserialize<'de> for Permissions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(PermissionsVisitor)
    }
}
