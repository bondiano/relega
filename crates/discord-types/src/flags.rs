//! Common Discord integer bitflags (`MessageFlags`, `ChannelFlags`, `UserFlags`, etc.).

use core::ops::{BitAnd, BitOr, BitOrAssign};

use serde::{Deserialize, Serialize};

macro_rules! define_u32_flags {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$fmeta:meta])*
                pub const $fname:ident = $val:expr;
            )*
        }
    ) => {
        $(#[$meta])*
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(u32);

        impl $name {
            /// Empty flag set (`0`).
            pub const EMPTY: Self = Self(0);
            $(
                $(#[$fmeta])*
                pub const $fname: Self = Self($val);
            )*

            /// Construct from raw bits.
            #[must_use]
            pub const fn from_bits_retain(bits: u32) -> Self {
                Self(bits)
            }

            /// Return raw bitfield value.
            #[must_use]
            pub const fn bits(self) -> u32 {
                self.0
            }

            /// Returns `true` when all bits in `other` are set.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                (self.0 & other.0) == other.0
            }

            /// Union two flag masks (`const`-compatible).
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }
        }

        impl BitOr for $name {
            type Output = Self;
            fn bitor(self, rhs: Self) -> Self::Output {
                Self(self.0 | rhs.0)
            }
        }

        impl BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: Self) {
                self.0 |= rhs.0;
            }
        }

        impl BitAnd for $name {
            type Output = Self;
            fn bitand(self, rhs: Self) -> Self::Output {
                Self(self.0 & rhs.0)
            }
        }
    };
}

define_u32_flags! {
    /// Discord message flags, including `EPHEMERAL` and `IS_COMPONENTS_V2`.
    pub struct MessageFlags {
        /// Published to subscribed channels via Channel Following (`1 << 0`).
        pub const CROSSPOSTED = 1 << 0;
        /// Originated from a message in another channel (`1 << 1`).
        pub const IS_CROSSPOST = 1 << 1;
        /// Suppresses link embeds on the message (`1 << 2`).
        pub const SUPPRESS_EMBEDS = 1 << 2;
        /// Source crossposted message was deleted (`1 << 3`).
        pub const SOURCE_MESSAGE_DELETED = 1 << 3;
        /// Urgent Discord system message (`1 << 4`).
        pub const URGENT = 1 << 4;
        /// Message has an associated thread (`1 << 5`).
        pub const HAS_THREAD = 1 << 5;
        /// Only visible to the invoking user (`1 << 6`).
        pub const EPHEMERAL = 1 << 6;
        /// Deferred interaction response ("thinking...") (`1 << 7`).
        pub const LOADING = 1 << 7;
        /// Failed to mention some roles in thread (`1 << 8`).
        pub const FAILED_TO_MENTION_SOME_ROLES_IN_THREAD = 1 << 8;
        /// Does not trigger push/desktop notifications (`1 << 12`).
        pub const SUPPRESS_NOTIFICATIONS = 1 << 12;
        /// Voice message (`1 << 13`).
        pub const IS_VOICE_MESSAGE = 1 << 13;
        /// Forwarded message carrying `message_snapshots` (`1 << 14`).
        pub const HAS_SNAPSHOT = 1 << 14;
        /// Enables Discord Components V2 layout mode (`1 << 15`).
        pub const IS_COMPONENTS_V2 = 1 << 15;
    }
}

define_u32_flags! {
    /// Discord channel flags.
    pub struct ChannelFlags {
        /// Thread pinned to the top of its forum/media channel (`1 << 1`).
        pub const PINNED = 1 << 1;
        /// Forum/media channel requires at least one tag (`1 << 4`).
        pub const REQUIRE_TAG = 1 << 4;
        /// Hide embedded media download options (`1 << 15`).
        pub const HIDE_MEDIA_DOWNLOAD_OPTIONS = 1 << 15;
    }
}

define_u32_flags! {
    /// Discord public user flags.
    pub struct UserFlags {
        /// Discord Employee (`1 << 0`).
        pub const STAFF = 1 << 0;
        /// Partnered Server Owner (`1 << 1`).
        pub const PARTNER = 1 << 1;
        /// `HypeSquad` Events (`1 << 2`).
        pub const HYPESQUAD = 1 << 2;
        /// Bug Hunter Level 1 (`1 << 3`).
        pub const BUG_HUNTER_LEVEL_1 = 1 << 3;
        /// Verified Bot (`1 << 16`).
        pub const VERIFIED_BOT = 1 << 16;
        /// Early Verified Bot Developer (`1 << 17`).
        pub const VERIFIED_DEVELOPER = 1 << 17;
        /// Active Developer (`1 << 22`).
        pub const ACTIVE_DEVELOPER = 1 << 22;
    }
}

define_u32_flags! {
    /// Discord application flags.
    pub struct ApplicationFlags {
        /// Embedded application (`1 << 17`).
        pub const EMBEDDED = 1 << 17;
        /// Verified for `GUILD_PRESENCES` (`1 << 12`).
        pub const GATEWAY_PRESENCE = 1 << 12;
        /// Limited `GUILD_PRESENCES` (`1 << 13`).
        pub const GATEWAY_PRESENCE_LIMITED = 1 << 13;
        /// Verified for `GUILD_MEMBERS` (`1 << 14`).
        pub const GATEWAY_GUILD_MEMBERS = 1 << 14;
        /// Limited `GUILD_MEMBERS` (`1 << 15`).
        pub const GATEWAY_GUILD_MEMBERS_LIMITED = 1 << 15;
        /// Verified for `MESSAGE_CONTENT` (`1 << 18`).
        pub const GATEWAY_MESSAGE_CONTENT = 1 << 18;
        /// Limited `MESSAGE_CONTENT` (`1 << 19`).
        pub const GATEWAY_MESSAGE_CONTENT_LIMITED = 1 << 19;
        /// Application has registered global commands (`1 << 23`).
        pub const APPLICATION_COMMAND_BADGE = 1 << 23;
    }
}

define_u32_flags! {
    /// Discord guild member flags.
    pub struct GuildMemberFlags {
        /// Member has left and rejoined the guild (`1 << 0`).
        pub const DID_REJOIN = 1 << 0;
        /// Member completed onboarding (`1 << 1`).
        pub const COMPLETED_ONBOARDING = 1 << 1;
        /// Member bypasses verification requirements (`1 << 2`).
        pub const BYPASSES_VERIFICATION = 1 << 2;
        /// Member started onboarding (`1 << 3`).
        pub const STARTED_ONBOARDING = 1 << 3;
    }
}

define_u32_flags! {
    /// Discord attachment flags.
    pub struct AttachmentFlags {
        /// Attachment has been edited using the remix feature (`1 << 2`).
        pub const IS_REMIX = 1 << 2;
    }
}

define_u32_flags! {
    /// Discord role flags.
    pub struct RoleFlags {
        /// Role can be selected by members in an onboarding prompt (`1 << 0`).
        pub const IN_PROMPT = 1 << 0;
    }
}
