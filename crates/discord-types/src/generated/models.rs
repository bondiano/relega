//! Discord API v10 data models generated from `codegen/discord/openapi.json`.
//!
//! Do not edit by hand — run `cargo relega discord-codegen` to regenerate.
#![allow(
    clippy::doc_markdown,
    clippy::large_enum_variant,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    clippy::derive_partial_eq_without_eq,
    clippy::pub_underscore_fields,
    missing_docs
)]

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString as _};
use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, from_value};

use crate::{Patch, Snowflake};

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActivityActionTypes {
    /// Wire value `1`.
    Join,
    /// Wire value `2`.
    Spectate,
    /// Wire value `3`.
    Listen,
    /// Wire value `5`.
    JoinRequest,
    /// Wire value `6`.
    StreamRequest,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ActivityActionTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Join => 1,
            Self::Spectate => 2,
            Self::Listen => 3,
            Self::JoinRequest => 5,
            Self::StreamRequest => 6,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Join,
            2 => Self::Spectate,
            3 => Self::Listen,
            5 => Self::JoinRequest,
            6 => Self::StreamRequest,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ActivityActionTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ActivityActionTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AfkTimeouts {
    /// Wire value `60`.
    OneMinute,
    /// Wire value `300`.
    FiveMinutes,
    /// Wire value `900`.
    FifteenMinutes,
    /// Wire value `1800`.
    ThirtyMinutes,
    /// Wire value `3600`.
    OneHour,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl AfkTimeouts {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::OneMinute => 60,
            Self::FiveMinutes => 300,
            Self::FifteenMinutes => 900,
            Self::ThirtyMinutes => 1800,
            Self::OneHour => 3600,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            60 => Self::OneMinute,
            300 => Self::FiveMinutes,
            900 => Self::FifteenMinutes,
            1800 => Self::ThirtyMinutes,
            3600 => Self::OneHour,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for AfkTimeouts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for AfkTimeouts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationCommandHandler {
    /// The app handles the interaction using an interaction token
    AppHandler,
    /// Discord handles the interaction by launching an Activity and sending a follow-up message without coordinating with the app
    DiscordLaunchActivity,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationCommandHandler {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::AppHandler => 1,
            Self::DiscordLaunchActivity => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::AppHandler,
            2 => Self::DiscordLaunchActivity,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationCommandHandler {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandHandler {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationCommandOptionType {
    /// A sub-action within a command or group
    SubCommand,
    /// A group of subcommands
    SubCommandGroup,
    /// A string option
    String,
    /// An integer option. Any integer between -2^53 and 2^53 is a valid value
    Integer,
    /// A boolean option
    Boolean,
    /// A snowflake option that represents a User
    User,
    /// A snowflake option that represents a Channel. Includes all channel types and categories
    Channel,
    /// A snowflake option that represents a Role
    Role,
    /// A snowflake option that represents anything you can mention
    Mentionable,
    /// A number option. Any double between -2^53 and 2^53 is a valid value
    Number,
    /// An attachment option
    Attachment,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationCommandOptionType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::SubCommand => 1,
            Self::SubCommandGroup => 2,
            Self::String => 3,
            Self::Integer => 4,
            Self::Boolean => 5,
            Self::User => 6,
            Self::Channel => 7,
            Self::Role => 8,
            Self::Mentionable => 9,
            Self::Number => 10,
            Self::Attachment => 11,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::SubCommand,
            2 => Self::SubCommandGroup,
            3 => Self::String,
            4 => Self::Integer,
            5 => Self::Boolean,
            6 => Self::User,
            7 => Self::Channel,
            8 => Self::Role,
            9 => Self::Mentionable,
            10 => Self::Number,
            11 => Self::Attachment,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationCommandOptionType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandOptionType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationCommandPermissionType {
    /// This permission is for a role.
    Role,
    /// This permission is for a user.
    User,
    /// This permission is for a channel.
    Channel,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationCommandPermissionType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Role => 1,
            Self::User => 2,
            Self::Channel => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Role,
            2 => Self::User,
            3 => Self::Channel,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationCommandPermissionType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandPermissionType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationCommandType {
    /// Slash commands; a text-based command that shows up when a user types /
    Chat,
    /// A UI-based command that shows up when you right click or tap on a user
    User,
    /// A UI-based command that shows up when you right click or tap on a message
    Message,
    /// A command that represents the primary way to use an application (e.g. launching an Activity)
    PrimaryEntryPoint,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationCommandType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Chat => 1,
            Self::User => 2,
            Self::Message => 3,
            Self::PrimaryEntryPoint => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Chat,
            2 => Self::User,
            3 => Self::Message,
            4 => Self::PrimaryEntryPoint,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationCommandType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationEventWebhooksStatus {
    /// Webhook events are disabled by developer
    Disabled,
    /// Webhook events are enabled by developer
    Enabled,
    /// Webhook events are disabled by Discord, usually due to inactivity
    DisabledByDiscord,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationEventWebhooksStatus {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Disabled => 1,
            Self::Enabled => 2,
            Self::DisabledByDiscord => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Disabled,
            2 => Self::Enabled,
            3 => Self::DisabledByDiscord,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationEventWebhooksStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationEventWebhooksStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationExplicitContentFilterTypes {
    /// inherit guild content filter setting
    Inherit,
    /// interactions will always be scanned
    Always,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationExplicitContentFilterTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Inherit => 0,
            Self::Always => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Inherit,
            1 => Self::Always,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationExplicitContentFilterTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationExplicitContentFilterTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationIntegrationType {
    /// For Guild install.
    GuildInstall,
    /// For User install.
    UserInstall,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationIntegrationType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::GuildInstall => 0,
            Self::UserInstall => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::GuildInstall,
            1 => Self::UserInstall,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationIntegrationType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationIntegrationType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationTypes {
    /// Wire value `4`.
    GuildRoleSubscriptions,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ApplicationTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::GuildRoleSubscriptions => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            4 => Self::GuildRoleSubscriptions,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ApplicationTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ApplicationTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AuditLogActionTypes {
    /// Wire value `1`.
    GuildUpdate,
    /// Wire value `10`.
    ChannelCreate,
    /// Wire value `11`.
    ChannelUpdate,
    /// Wire value `12`.
    ChannelDelete,
    /// Wire value `13`.
    ChannelOverwriteCreate,
    /// Wire value `14`.
    ChannelOverwriteUpdate,
    /// Wire value `15`.
    ChannelOverwriteDelete,
    /// Channels were reordered
    ChannelPositionUpdate,
    /// Wire value `20`.
    MemberKick,
    /// Wire value `21`.
    MemberPrune,
    /// Wire value `22`.
    MemberBanAdd,
    /// Wire value `23`.
    MemberBanRemove,
    /// Wire value `24`.
    MemberUpdate,
    /// Wire value `25`.
    MemberRoleUpdate,
    /// Wire value `26`.
    MemberMove,
    /// Wire value `27`.
    MemberDisconnect,
    /// Wire value `28`.
    BotAdd,
    /// Wire value `30`.
    RoleCreate,
    /// Wire value `31`.
    RoleUpdate,
    /// Wire value `32`.
    RoleDelete,
    /// Roles were reordered
    RolePositionUpdate,
    /// Wire value `40`.
    InviteCreate,
    /// Wire value `41`.
    InviteUpdate,
    /// Wire value `42`.
    InviteDelete,
    /// Wire value `50`.
    WebhookCreate,
    /// Wire value `51`.
    WebhookUpdate,
    /// Wire value `52`.
    WebhookDelete,
    /// Wire value `60`.
    EmojiCreate,
    /// Wire value `61`.
    EmojiUpdate,
    /// Wire value `62`.
    EmojiDelete,
    /// Wire value `72`.
    MessageDelete,
    /// Wire value `73`.
    MessageBulkDelete,
    /// Wire value `74`.
    MessagePin,
    /// Wire value `75`.
    MessageUnpin,
    /// Wire value `80`.
    IntegrationCreate,
    /// Wire value `81`.
    IntegrationUpdate,
    /// Wire value `82`.
    IntegrationDelete,
    /// Wire value `83`.
    StageInstanceCreate,
    /// Wire value `84`.
    StageInstanceUpdate,
    /// Wire value `85`.
    StageInstanceDelete,
    /// Wire value `90`.
    StickerCreate,
    /// Wire value `91`.
    StickerUpdate,
    /// Wire value `92`.
    StickerDelete,
    /// Wire value `100`.
    GuildScheduledEventCreate,
    /// Wire value `101`.
    GuildScheduledEventUpdate,
    /// Wire value `102`.
    GuildScheduledEventDelete,
    /// Wire value `110`.
    ThreadCreate,
    /// Wire value `111`.
    ThreadUpdate,
    /// Wire value `112`.
    ThreadDelete,
    /// Wire value `121`.
    ApplicationCommandPermissionUpdate,
    /// Wire value `130`.
    SoundboardSoundCreate,
    /// Wire value `131`.
    SoundboardSoundUpdate,
    /// Wire value `132`.
    SoundboardSoundDelete,
    /// Wire value `140`.
    AutoModerationRuleCreate,
    /// Wire value `141`.
    AutoModerationRuleUpdate,
    /// Wire value `142`.
    AutoModerationRuleDelete,
    /// Wire value `143`.
    AutoModerationBlockMessage,
    /// Wire value `144`.
    AutoModerationFlagToChannel,
    /// Wire value `145`.
    AutoModerationUserCommDisabled,
    /// Wire value `146`.
    AutoModerationQuarantineUser,
    /// Wire value `150`.
    CreatorMonetizationRequestCreated,
    /// Wire value `151`.
    CreatorMonetizationTermsAccepted,
    /// Wire value `163`.
    OnboardingPromptCreate,
    /// Wire value `164`.
    OnboardingPromptUpdate,
    /// Wire value `165`.
    OnboardingPromptDelete,
    /// Wire value `166`.
    OnboardingCreate,
    /// Wire value `167`.
    OnboardingUpdate,
    /// Wire value `171`.
    GuildHomeFeatureItem,
    /// Wire value `172`.
    GuildHomeRemoveItem,
    /// Wire value `180`.
    HarmfulLinksBlockedMessage,
    /// Wire value `190`.
    HomeSettingsCreate,
    /// Wire value `191`.
    HomeSettingsUpdate,
    /// Wire value `192`.
    VoiceChannelStatusCreate,
    /// Wire value `193`.
    VoiceChannelStatusDelete,
    /// Scheduled event exception was created
    GuildScheduledEventExceptionCreate,
    /// Scheduled event exception was updated
    GuildScheduledEventExceptionUpdate,
    /// Scheduled event exception was deleted
    GuildScheduledEventExceptionDelete,
    /// Wire value `211`.
    GuildProfileUpdate,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl AuditLogActionTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::GuildUpdate => 1,
            Self::ChannelCreate => 10,
            Self::ChannelUpdate => 11,
            Self::ChannelDelete => 12,
            Self::ChannelOverwriteCreate => 13,
            Self::ChannelOverwriteUpdate => 14,
            Self::ChannelOverwriteDelete => 15,
            Self::ChannelPositionUpdate => 16,
            Self::MemberKick => 20,
            Self::MemberPrune => 21,
            Self::MemberBanAdd => 22,
            Self::MemberBanRemove => 23,
            Self::MemberUpdate => 24,
            Self::MemberRoleUpdate => 25,
            Self::MemberMove => 26,
            Self::MemberDisconnect => 27,
            Self::BotAdd => 28,
            Self::RoleCreate => 30,
            Self::RoleUpdate => 31,
            Self::RoleDelete => 32,
            Self::RolePositionUpdate => 33,
            Self::InviteCreate => 40,
            Self::InviteUpdate => 41,
            Self::InviteDelete => 42,
            Self::WebhookCreate => 50,
            Self::WebhookUpdate => 51,
            Self::WebhookDelete => 52,
            Self::EmojiCreate => 60,
            Self::EmojiUpdate => 61,
            Self::EmojiDelete => 62,
            Self::MessageDelete => 72,
            Self::MessageBulkDelete => 73,
            Self::MessagePin => 74,
            Self::MessageUnpin => 75,
            Self::IntegrationCreate => 80,
            Self::IntegrationUpdate => 81,
            Self::IntegrationDelete => 82,
            Self::StageInstanceCreate => 83,
            Self::StageInstanceUpdate => 84,
            Self::StageInstanceDelete => 85,
            Self::StickerCreate => 90,
            Self::StickerUpdate => 91,
            Self::StickerDelete => 92,
            Self::GuildScheduledEventCreate => 100,
            Self::GuildScheduledEventUpdate => 101,
            Self::GuildScheduledEventDelete => 102,
            Self::ThreadCreate => 110,
            Self::ThreadUpdate => 111,
            Self::ThreadDelete => 112,
            Self::ApplicationCommandPermissionUpdate => 121,
            Self::SoundboardSoundCreate => 130,
            Self::SoundboardSoundUpdate => 131,
            Self::SoundboardSoundDelete => 132,
            Self::AutoModerationRuleCreate => 140,
            Self::AutoModerationRuleUpdate => 141,
            Self::AutoModerationRuleDelete => 142,
            Self::AutoModerationBlockMessage => 143,
            Self::AutoModerationFlagToChannel => 144,
            Self::AutoModerationUserCommDisabled => 145,
            Self::AutoModerationQuarantineUser => 146,
            Self::CreatorMonetizationRequestCreated => 150,
            Self::CreatorMonetizationTermsAccepted => 151,
            Self::OnboardingPromptCreate => 163,
            Self::OnboardingPromptUpdate => 164,
            Self::OnboardingPromptDelete => 165,
            Self::OnboardingCreate => 166,
            Self::OnboardingUpdate => 167,
            Self::GuildHomeFeatureItem => 171,
            Self::GuildHomeRemoveItem => 172,
            Self::HarmfulLinksBlockedMessage => 180,
            Self::HomeSettingsCreate => 190,
            Self::HomeSettingsUpdate => 191,
            Self::VoiceChannelStatusCreate => 192,
            Self::VoiceChannelStatusDelete => 193,
            Self::GuildScheduledEventExceptionCreate => 200,
            Self::GuildScheduledEventExceptionUpdate => 201,
            Self::GuildScheduledEventExceptionDelete => 202,
            Self::GuildProfileUpdate => 211,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::GuildUpdate,
            10 => Self::ChannelCreate,
            11 => Self::ChannelUpdate,
            12 => Self::ChannelDelete,
            13 => Self::ChannelOverwriteCreate,
            14 => Self::ChannelOverwriteUpdate,
            15 => Self::ChannelOverwriteDelete,
            16 => Self::ChannelPositionUpdate,
            20 => Self::MemberKick,
            21 => Self::MemberPrune,
            22 => Self::MemberBanAdd,
            23 => Self::MemberBanRemove,
            24 => Self::MemberUpdate,
            25 => Self::MemberRoleUpdate,
            26 => Self::MemberMove,
            27 => Self::MemberDisconnect,
            28 => Self::BotAdd,
            30 => Self::RoleCreate,
            31 => Self::RoleUpdate,
            32 => Self::RoleDelete,
            33 => Self::RolePositionUpdate,
            40 => Self::InviteCreate,
            41 => Self::InviteUpdate,
            42 => Self::InviteDelete,
            50 => Self::WebhookCreate,
            51 => Self::WebhookUpdate,
            52 => Self::WebhookDelete,
            60 => Self::EmojiCreate,
            61 => Self::EmojiUpdate,
            62 => Self::EmojiDelete,
            72 => Self::MessageDelete,
            73 => Self::MessageBulkDelete,
            74 => Self::MessagePin,
            75 => Self::MessageUnpin,
            80 => Self::IntegrationCreate,
            81 => Self::IntegrationUpdate,
            82 => Self::IntegrationDelete,
            83 => Self::StageInstanceCreate,
            84 => Self::StageInstanceUpdate,
            85 => Self::StageInstanceDelete,
            90 => Self::StickerCreate,
            91 => Self::StickerUpdate,
            92 => Self::StickerDelete,
            100 => Self::GuildScheduledEventCreate,
            101 => Self::GuildScheduledEventUpdate,
            102 => Self::GuildScheduledEventDelete,
            110 => Self::ThreadCreate,
            111 => Self::ThreadUpdate,
            112 => Self::ThreadDelete,
            121 => Self::ApplicationCommandPermissionUpdate,
            130 => Self::SoundboardSoundCreate,
            131 => Self::SoundboardSoundUpdate,
            132 => Self::SoundboardSoundDelete,
            140 => Self::AutoModerationRuleCreate,
            141 => Self::AutoModerationRuleUpdate,
            142 => Self::AutoModerationRuleDelete,
            143 => Self::AutoModerationBlockMessage,
            144 => Self::AutoModerationFlagToChannel,
            145 => Self::AutoModerationUserCommDisabled,
            146 => Self::AutoModerationQuarantineUser,
            150 => Self::CreatorMonetizationRequestCreated,
            151 => Self::CreatorMonetizationTermsAccepted,
            163 => Self::OnboardingPromptCreate,
            164 => Self::OnboardingPromptUpdate,
            165 => Self::OnboardingPromptDelete,
            166 => Self::OnboardingCreate,
            167 => Self::OnboardingUpdate,
            171 => Self::GuildHomeFeatureItem,
            172 => Self::GuildHomeRemoveItem,
            180 => Self::HarmfulLinksBlockedMessage,
            190 => Self::HomeSettingsCreate,
            191 => Self::HomeSettingsUpdate,
            192 => Self::VoiceChannelStatusCreate,
            193 => Self::VoiceChannelStatusDelete,
            200 => Self::GuildScheduledEventExceptionCreate,
            201 => Self::GuildScheduledEventExceptionUpdate,
            202 => Self::GuildScheduledEventExceptionDelete,
            211 => Self::GuildProfileUpdate,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for AuditLogActionTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for AuditLogActionTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AutomodActionType {
    /// Block a user's message and prevent it from being posted. A custom explanation can be specified and shown to members whenever their message is blocked
    BlockMessage,
    /// Send a system message to a channel in order to log the user message that triggered the rule
    FlagToChannel,
    /// Temporarily disable a user's ability to communicate in the server (timeout)
    UserCommunicationDisabled,
    /// Prevent a user from interacting in the server
    QuarantineUser,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl AutomodActionType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::BlockMessage => 1,
            Self::FlagToChannel => 2,
            Self::UserCommunicationDisabled => 3,
            Self::QuarantineUser => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::BlockMessage,
            2 => Self::FlagToChannel,
            3 => Self::UserCommunicationDisabled,
            4 => Self::QuarantineUser,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for AutomodActionType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for AutomodActionType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AutomodEventType {
    /// A user submitted a message to a channel
    MessageSend,
    /// A user is attempting to join the server or a member's properties were updated.
    GuildMemberJoinOrUpdate,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl AutomodEventType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::MessageSend => 1,
            Self::GuildMemberJoinOrUpdate => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::MessageSend,
            2 => Self::GuildMemberJoinOrUpdate,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for AutomodEventType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for AutomodEventType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AutomodKeywordPresetType {
    /// Words and phrases that may be considered profanity
    Profanity,
    /// Words and phrases that may be considered as sexual content
    SexualContent,
    /// Words and phrases that may be considered slurs and hate speech
    Slurs,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl AutomodKeywordPresetType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Profanity => 1,
            Self::SexualContent => 2,
            Self::Slurs => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Profanity,
            2 => Self::SexualContent,
            3 => Self::Slurs,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for AutomodKeywordPresetType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for AutomodKeywordPresetType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AutomodTriggerType {
    /// Check if content contains words from a list of keywords or matches regex
    Keyword,
    /// Check if content represents generic spam
    MlSpam,
    /// Check if content contains words from internal pre-defined wordsets
    DefaultKeywordList,
    /// Check if content contains more unique mentions than allowed
    MentionSpam,
    /// Check if user profile fields contains words from a list of keywords or matches regex
    UserProfile,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl AutomodTriggerType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Keyword => 1,
            Self::MlSpam => 3,
            Self::DefaultKeywordList => 4,
            Self::MentionSpam => 5,
            Self::UserProfile => 6,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Keyword,
            3 => Self::MlSpam,
            4 => Self::DefaultKeywordList,
            5 => Self::MentionSpam,
            6 => Self::UserProfile,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for AutomodTriggerType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for AutomodTriggerType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ButtonStyleTypes {
    /// Wire value `1`.
    Primary,
    /// Wire value `2`.
    Secondary,
    /// Wire value `3`.
    Success,
    /// Wire value `4`.
    Danger,
    /// Wire value `5`.
    Link,
    /// Wire value `6`.
    Premium,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ButtonStyleTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Primary => 1,
            Self::Secondary => 2,
            Self::Success => 3,
            Self::Danger => 4,
            Self::Link => 5,
            Self::Premium => 6,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Primary,
            2 => Self::Secondary,
            3 => Self::Success,
            4 => Self::Danger,
            5 => Self::Link,
            6 => Self::Premium,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ButtonStyleTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ButtonStyleTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChannelPermissionOverwrites {
    /// Wire value `0`.
    Role,
    /// Wire value `1`.
    Member,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ChannelPermissionOverwrites {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Role => 0,
            Self::Member => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Role,
            1 => Self::Member,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ChannelPermissionOverwrites {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ChannelPermissionOverwrites {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChannelTypes {
    /// A direct message between users
    Dm,
    /// A direct message between multiple users
    GroupDm,
    /// A text channel within a server
    GuildText,
    /// A voice channel within a server
    GuildVoice,
    /// An organizational category that contains up to 50 channels
    GuildCategory,
    /// A channel that users can follow and crosspost into their own server (formerly news channels)
    GuildAnnouncement,
    /// A temporary sub-channel within a GUILD_ANNOUNCEMENT channel
    AnnouncementThread,
    /// A temporary sub-channel within a GUILD_TEXT or GUILD_THREADS_ONLY channel type set
    PublicThread,
    /// A temporary sub-channel within a GUILD_TEXT channel that is only viewable by those invited and those with the MANAGE_THREADS permission
    PrivateThread,
    /// A voice channel for hosting events with an audience
    GuildStageVoice,
    /// The channel in a hub containing the listed servers
    GuildDirectory,
    /// Channel that can only contain threads
    GuildForum,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ChannelTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Dm => 1,
            Self::GroupDm => 3,
            Self::GuildText => 0,
            Self::GuildVoice => 2,
            Self::GuildCategory => 4,
            Self::GuildAnnouncement => 5,
            Self::AnnouncementThread => 10,
            Self::PublicThread => 11,
            Self::PrivateThread => 12,
            Self::GuildStageVoice => 13,
            Self::GuildDirectory => 14,
            Self::GuildForum => 15,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Dm,
            3 => Self::GroupDm,
            0 => Self::GuildText,
            2 => Self::GuildVoice,
            4 => Self::GuildCategory,
            5 => Self::GuildAnnouncement,
            10 => Self::AnnouncementThread,
            11 => Self::PublicThread,
            12 => Self::PrivateThread,
            13 => Self::GuildStageVoice,
            14 => Self::GuildDirectory,
            15 => Self::GuildForum,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ChannelTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ChannelTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConnectedAccountVisibility {
    /// Wire value `0`.
    None,
    /// Wire value `1`.
    Everyone,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ConnectedAccountVisibility {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Everyone => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::None,
            1 => Self::Everyone,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ConnectedAccountVisibility {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ConnectedAccountVisibility {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntitlementOwnerTypes {
    /// A guild subscription
    Guild,
    /// A user subscription
    User,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl EntitlementOwnerTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Guild => 1,
            Self::User => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Guild,
            2 => Self::User,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for EntitlementOwnerTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for EntitlementOwnerTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntitlementTenantFulfillmentStatusResponse {
    /// Wire value `0`.
    Value,
    /// Wire value `1`.
    FulfillmentNotNeeded,
    /// Wire value `2`.
    FulfillmentNeeded,
    /// Wire value `3`.
    Fulfilled,
    /// Wire value `4`.
    FulfillmentFailed,
    /// Wire value `5`.
    UnfulfillmentNeeded,
    /// Wire value `6`.
    Unfulfilled,
    /// Wire value `7`.
    UnfulfillmentFailed,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl EntitlementTenantFulfillmentStatusResponse {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Value => 0,
            Self::FulfillmentNotNeeded => 1,
            Self::FulfillmentNeeded => 2,
            Self::Fulfilled => 3,
            Self::FulfillmentFailed => 4,
            Self::UnfulfillmentNeeded => 5,
            Self::Unfulfilled => 6,
            Self::UnfulfillmentFailed => 7,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Value,
            1 => Self::FulfillmentNotNeeded,
            2 => Self::FulfillmentNeeded,
            3 => Self::Fulfilled,
            4 => Self::FulfillmentFailed,
            5 => Self::UnfulfillmentNeeded,
            6 => Self::Unfulfilled,
            7 => Self::UnfulfillmentFailed,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for EntitlementTenantFulfillmentStatusResponse {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for EntitlementTenantFulfillmentStatusResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntitlementTypes {
    /// Wire value `8`.
    ApplicationSubscription,
    /// Wire value `10`.
    QuestReward,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl EntitlementTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::ApplicationSubscription => 8,
            Self::QuestReward => 10,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            8 => Self::ApplicationSubscription,
            10 => Self::QuestReward,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for EntitlementTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for EntitlementTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ForumLayout {
    /// No default has been set for forum channel
    Default,
    /// Display posts as a list
    List,
    /// Display posts as a collection of tiles
    Grid,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ForumLayout {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Default => 0,
            Self::List => 1,
            Self::Grid => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Default,
            1 => Self::List,
            2 => Self::Grid,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ForumLayout {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ForumLayout {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildExplicitContentFilterTypes {
    /// media content will not be scanned
    Disabled,
    /// media content sent by members without roles will be scanned
    MembersWithoutRoles,
    /// media content sent by all members will be scanned
    AllMembers,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildExplicitContentFilterTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Disabled => 0,
            Self::MembersWithoutRoles => 1,
            Self::AllMembers => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Disabled,
            1 => Self::MembersWithoutRoles,
            2 => Self::AllMembers,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildExplicitContentFilterTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildExplicitContentFilterTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildMFALevel {
    /// Guild has no MFA/2FA requirement for moderation actions
    None,
    /// Guild has a 2FA requirement for moderation actions
    Elevated,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildMFALevel {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Elevated => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::None,
            1 => Self::Elevated,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildMFALevel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildMFALevel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildNSFWContentLevel {
    /// Wire value `0`.
    Default,
    /// Wire value `1`.
    Explicit,
    /// Wire value `2`.
    Safe,
    /// Wire value `3`.
    AgeRestricted,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildNSFWContentLevel {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Default => 0,
            Self::Explicit => 1,
            Self::Safe => 2,
            Self::AgeRestricted => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Default,
            1 => Self::Explicit,
            2 => Self::Safe,
            3 => Self::AgeRestricted,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildNSFWContentLevel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildNSFWContentLevel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildOnboardingMode {
    /// Only Default Channels considered in constraints
    OnboardingDefault,
    /// Default Channels and Onboarding Prompts considered in constraints
    OnboardingAdvanced,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildOnboardingMode {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::OnboardingDefault => 0,
            Self::OnboardingAdvanced => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::OnboardingDefault,
            1 => Self::OnboardingAdvanced,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildOnboardingMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildOnboardingMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildScheduledEventEntityTypes {
    /// Wire value `0`.
    None,
    /// Wire value `1`.
    StageInstance,
    /// Wire value `2`.
    Voice,
    /// Wire value `3`.
    External,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildScheduledEventEntityTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::None => 0,
            Self::StageInstance => 1,
            Self::Voice => 2,
            Self::External => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::None,
            1 => Self::StageInstance,
            2 => Self::Voice,
            3 => Self::External,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildScheduledEventEntityTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildScheduledEventEntityTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildScheduledEventPrivacyLevels {
    /// the scheduled event is only accessible to guild members
    GuildOnly,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildScheduledEventPrivacyLevels {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::GuildOnly => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            2 => Self::GuildOnly,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildScheduledEventPrivacyLevels {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildScheduledEventPrivacyLevels {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildScheduledEventStatuses {
    /// Wire value `1`.
    Scheduled,
    /// Wire value `2`.
    Active,
    /// Wire value `3`.
    Completed,
    /// Wire value `4`.
    Canceled,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildScheduledEventStatuses {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Scheduled => 1,
            Self::Active => 2,
            Self::Completed => 3,
            Self::Canceled => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Scheduled,
            2 => Self::Active,
            3 => Self::Completed,
            4 => Self::Canceled,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildScheduledEventStatuses {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildScheduledEventStatuses {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildScheduledEventUserResponses {
    /// User is not interested in the event
    Uninterested,
    /// User is interested in the event
    Interested,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl GuildScheduledEventUserResponses {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Uninterested => 0,
            Self::Interested => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Uninterested,
            1 => Self::Interested,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for GuildScheduledEventUserResponses {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for GuildScheduledEventUserResponses {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntegrationExpireBehaviorTypes {
    /// Remove role
    RemoveRole,
    /// Kick
    Kick,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl IntegrationExpireBehaviorTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::RemoveRole => 0,
            Self::Kick => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::RemoveRole,
            1 => Self::Kick,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for IntegrationExpireBehaviorTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for IntegrationExpireBehaviorTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntegrationExpireGracePeriodTypes {
    /// 1 day
    OneDay,
    /// 3 days
    ThreeDays,
    /// 7 days
    SevenDays,
    /// 14 days
    FourteenDays,
    /// 30 days
    ThirtyDays,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl IntegrationExpireGracePeriodTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::OneDay => 1,
            Self::ThreeDays => 3,
            Self::SevenDays => 7,
            Self::FourteenDays => 14,
            Self::ThirtyDays => 30,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::OneDay,
            3 => Self::ThreeDays,
            7 => Self::SevenDays,
            14 => Self::FourteenDays,
            30 => Self::ThirtyDays,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for IntegrationExpireGracePeriodTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for IntegrationExpireGracePeriodTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InteractionCallbackTypes {
    /// Wire value `1`.
    Pong,
    /// Wire value `4`.
    ChannelMessageWithSource,
    /// Wire value `5`.
    DeferredChannelMessageWithSource,
    /// Wire value `6`.
    DeferredUpdateMessage,
    /// Wire value `7`.
    UpdateMessage,
    /// Wire value `8`.
    ApplicationCommandAutocompleteResult,
    /// Wire value `9`.
    Modal,
    /// Wire value `12`.
    LaunchActivity,
    /// Wire value `13`.
    SocialLayerSkuPurchaseEligibility,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl InteractionCallbackTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Pong => 1,
            Self::ChannelMessageWithSource => 4,
            Self::DeferredChannelMessageWithSource => 5,
            Self::DeferredUpdateMessage => 6,
            Self::UpdateMessage => 7,
            Self::ApplicationCommandAutocompleteResult => 8,
            Self::Modal => 9,
            Self::LaunchActivity => 12,
            Self::SocialLayerSkuPurchaseEligibility => 13,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Pong,
            4 => Self::ChannelMessageWithSource,
            5 => Self::DeferredChannelMessageWithSource,
            6 => Self::DeferredUpdateMessage,
            7 => Self::UpdateMessage,
            8 => Self::ApplicationCommandAutocompleteResult,
            9 => Self::Modal,
            12 => Self::LaunchActivity,
            13 => Self::SocialLayerSkuPurchaseEligibility,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for InteractionCallbackTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for InteractionCallbackTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InteractionContextType {
    /// This command can be used within a Guild.
    Guild,
    /// This command can be used within a DM with this application's bot.
    BotDm,
    /// This command can be used within DMs and Group DMs with users.
    PrivateChannel,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl InteractionContextType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Guild => 0,
            Self::BotDm => 1,
            Self::PrivateChannel => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Guild,
            1 => Self::BotDm,
            2 => Self::PrivateChannel,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for InteractionContextType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for InteractionContextType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InteractionTypes {
    /// Sent by Discord to validate your application's interaction handler
    Ping,
    /// Sent when a user uses an application command
    ApplicationCommand,
    /// Sent when a user interacts with a message component previously sent by your application
    MessageComponent,
    /// Sent when a user is filling in an autocomplete option in a chat command
    ApplicationCommandAutocomplete,
    /// Sent when a user submits a modal previously sent by your application
    ModalSubmit,
    /// Sent when Discord is checking if a user can purchase a Social Layer SKU
    SocialLayerSkuPurchaseEligibility,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl InteractionTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Ping => 1,
            Self::ApplicationCommand => 2,
            Self::MessageComponent => 3,
            Self::ApplicationCommandAutocomplete => 4,
            Self::ModalSubmit => 5,
            Self::SocialLayerSkuPurchaseEligibility => 6,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Ping,
            2 => Self::ApplicationCommand,
            3 => Self::MessageComponent,
            4 => Self::ApplicationCommandAutocomplete,
            5 => Self::ModalSubmit,
            6 => Self::SocialLayerSkuPurchaseEligibility,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for InteractionTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for InteractionTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InviteTargetTypes {
    /// Wire value `1`.
    Stream,
    /// Wire value `2`.
    EmbeddedApplication,
    /// Wire value `3`.
    RoleSubscriptionsPurchase,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl InviteTargetTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Stream => 1,
            Self::EmbeddedApplication => 2,
            Self::RoleSubscriptionsPurchase => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Stream,
            2 => Self::EmbeddedApplication,
            3 => Self::RoleSubscriptionsPurchase,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for InviteTargetTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for InviteTargetTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InviteTypes {
    /// Wire value `0`.
    Guild,
    /// Wire value `1`.
    GroupDm,
    /// Wire value `2`.
    Friend,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl InviteTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Guild => 0,
            Self::GroupDm => 1,
            Self::Friend => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Guild,
            1 => Self::GroupDm,
            2 => Self::Friend,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for InviteTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for InviteTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MenuActionItemStyleTypes {
    /// Wire value `1`.
    Default,
    /// Wire value `2`.
    Danger,
    /// Wire value `3`.
    Link,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MenuActionItemStyleTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Default => 1,
            Self::Danger => 2,
            Self::Link => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Default,
            2 => Self::Danger,
            3 => Self::Link,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MenuActionItemStyleTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MenuActionItemStyleTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageComponentSeparatorSpacingSize {
    /// Small spacing
    Small,
    /// Large spacing
    Large,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MessageComponentSeparatorSpacingSize {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Small => 1,
            Self::Large => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Small,
            2 => Self::Large,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MessageComponentSeparatorSpacingSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MessageComponentSeparatorSpacingSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageComponentTypes {
    /// Container for other components
    ActionRow,
    /// Button object
    Button,
    /// Select menu for picking from defined text options
    StringSelect,
    /// Text input object
    TextInput,
    /// Select menu for users
    UserSelect,
    /// Select menu for roles
    RoleSelect,
    /// Select menu for mentionables (users and roles)
    MentionableSelect,
    /// Select menu for channels
    ChannelSelect,
    /// Section component
    Section,
    /// Text component
    TextDisplay,
    /// Thumbnail component
    Thumbnail,
    /// Media gallery component
    MediaGallery,
    /// File component
    File,
    /// Separator component
    Separator,
    /// Container component
    Container,
    /// Label component
    Label,
    /// File upload component
    FileUpload,
    /// Radio group component
    RadioGroup,
    /// Checkbox group component
    CheckboxGroup,
    /// Checkbox component
    Checkbox,
    /// Collapsible component
    Collapsible,
    /// Overflow menu component
    OverflowMenu,
    /// Menu action item component
    MenuActionItem,
    /// Color picker component
    ColorPicker,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MessageComponentTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::ActionRow => 1,
            Self::Button => 2,
            Self::StringSelect => 3,
            Self::TextInput => 4,
            Self::UserSelect => 5,
            Self::RoleSelect => 6,
            Self::MentionableSelect => 7,
            Self::ChannelSelect => 8,
            Self::Section => 9,
            Self::TextDisplay => 10,
            Self::Thumbnail => 11,
            Self::MediaGallery => 12,
            Self::File => 13,
            Self::Separator => 14,
            Self::Container => 17,
            Self::Label => 18,
            Self::FileUpload => 19,
            Self::RadioGroup => 21,
            Self::CheckboxGroup => 22,
            Self::Checkbox => 23,
            Self::Collapsible => 24,
            Self::OverflowMenu => 25,
            Self::MenuActionItem => 26,
            Self::ColorPicker => 28,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::ActionRow,
            2 => Self::Button,
            3 => Self::StringSelect,
            4 => Self::TextInput,
            5 => Self::UserSelect,
            6 => Self::RoleSelect,
            7 => Self::MentionableSelect,
            8 => Self::ChannelSelect,
            9 => Self::Section,
            10 => Self::TextDisplay,
            11 => Self::Thumbnail,
            12 => Self::MediaGallery,
            13 => Self::File,
            14 => Self::Separator,
            17 => Self::Container,
            18 => Self::Label,
            19 => Self::FileUpload,
            21 => Self::RadioGroup,
            22 => Self::CheckboxGroup,
            23 => Self::Checkbox,
            24 => Self::Collapsible,
            25 => Self::OverflowMenu,
            26 => Self::MenuActionItem,
            28 => Self::ColorPicker,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MessageComponentTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MessageComponentTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageReferenceType {
    /// Reference to a message
    Default,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MessageReferenceType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Default => 0,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Default,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MessageReferenceType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MessageReferenceType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageShareCustomUserThemeBaseTheme {
    /// No base theme
    Unset,
    /// Dark base theme
    Dark,
    /// Light base theme
    Light,
    /// Darker base theme
    Darker,
    /// Midnight base theme
    Midnight,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MessageShareCustomUserThemeBaseTheme {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Unset => 0,
            Self::Dark => 1,
            Self::Light => 2,
            Self::Darker => 3,
            Self::Midnight => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Unset,
            1 => Self::Dark,
            2 => Self::Light,
            3 => Self::Darker,
            4 => Self::Midnight,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MessageShareCustomUserThemeBaseTheme {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MessageShareCustomUserThemeBaseTheme {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageType {
    /// Wire value `0`.
    Default,
    /// Wire value `1`.
    RecipientAdd,
    /// Wire value `2`.
    RecipientRemove,
    /// Wire value `3`.
    Call,
    /// Wire value `4`.
    ChannelNameChange,
    /// Wire value `5`.
    ChannelIconChange,
    /// Wire value `6`.
    ChannelPinnedMessage,
    /// Wire value `7`.
    UserJoin,
    /// Wire value `8`.
    GuildBoost,
    /// Wire value `9`.
    GuildBoostTier1,
    /// Wire value `10`.
    GuildBoostTier2,
    /// Wire value `11`.
    GuildBoostTier3,
    /// Wire value `12`.
    ChannelFollowAdd,
    /// Wire value `14`.
    GuildDiscoveryDisqualified,
    /// Wire value `15`.
    GuildDiscoveryRequalified,
    /// Wire value `16`.
    GuildDiscoveryGracePeriodInitialWarning,
    /// Wire value `17`.
    GuildDiscoveryGracePeriodFinalWarning,
    /// Wire value `18`.
    ThreadCreated,
    /// Wire value `19`.
    Reply,
    /// Wire value `20`.
    ChatInputCommand,
    /// Wire value `21`.
    ThreadStarterMessage,
    /// Wire value `22`.
    GuildInviteReminder,
    /// Wire value `23`.
    ContextMenuCommand,
    /// Wire value `24`.
    AutoModerationAction,
    /// Wire value `25`.
    RoleSubscriptionPurchase,
    /// Wire value `26`.
    InteractionPremiumUpsell,
    /// Wire value `27`.
    StageStart,
    /// Wire value `28`.
    StageEnd,
    /// Wire value `29`.
    StageSpeaker,
    /// Wire value `31`.
    StageTopic,
    /// Wire value `32`.
    GuildApplicationPremiumSubscription,
    /// Wire value `36`.
    GuildIncidentAlertModeEnabled,
    /// Wire value `37`.
    GuildIncidentAlertModeDisabled,
    /// Wire value `38`.
    GuildIncidentReportRaid,
    /// Wire value `39`.
    GuildIncidentReportFalseAlarm,
    /// Wire value `46`.
    PollResult,
    /// Wire value `55`.
    HdStreamingUpgraded,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MessageType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Default => 0,
            Self::RecipientAdd => 1,
            Self::RecipientRemove => 2,
            Self::Call => 3,
            Self::ChannelNameChange => 4,
            Self::ChannelIconChange => 5,
            Self::ChannelPinnedMessage => 6,
            Self::UserJoin => 7,
            Self::GuildBoost => 8,
            Self::GuildBoostTier1 => 9,
            Self::GuildBoostTier2 => 10,
            Self::GuildBoostTier3 => 11,
            Self::ChannelFollowAdd => 12,
            Self::GuildDiscoveryDisqualified => 14,
            Self::GuildDiscoveryRequalified => 15,
            Self::GuildDiscoveryGracePeriodInitialWarning => 16,
            Self::GuildDiscoveryGracePeriodFinalWarning => 17,
            Self::ThreadCreated => 18,
            Self::Reply => 19,
            Self::ChatInputCommand => 20,
            Self::ThreadStarterMessage => 21,
            Self::GuildInviteReminder => 22,
            Self::ContextMenuCommand => 23,
            Self::AutoModerationAction => 24,
            Self::RoleSubscriptionPurchase => 25,
            Self::InteractionPremiumUpsell => 26,
            Self::StageStart => 27,
            Self::StageEnd => 28,
            Self::StageSpeaker => 29,
            Self::StageTopic => 31,
            Self::GuildApplicationPremiumSubscription => 32,
            Self::GuildIncidentAlertModeEnabled => 36,
            Self::GuildIncidentAlertModeDisabled => 37,
            Self::GuildIncidentReportRaid => 38,
            Self::GuildIncidentReportFalseAlarm => 39,
            Self::PollResult => 46,
            Self::HdStreamingUpgraded => 55,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Default,
            1 => Self::RecipientAdd,
            2 => Self::RecipientRemove,
            3 => Self::Call,
            4 => Self::ChannelNameChange,
            5 => Self::ChannelIconChange,
            6 => Self::ChannelPinnedMessage,
            7 => Self::UserJoin,
            8 => Self::GuildBoost,
            9 => Self::GuildBoostTier1,
            10 => Self::GuildBoostTier2,
            11 => Self::GuildBoostTier3,
            12 => Self::ChannelFollowAdd,
            14 => Self::GuildDiscoveryDisqualified,
            15 => Self::GuildDiscoveryRequalified,
            16 => Self::GuildDiscoveryGracePeriodInitialWarning,
            17 => Self::GuildDiscoveryGracePeriodFinalWarning,
            18 => Self::ThreadCreated,
            19 => Self::Reply,
            20 => Self::ChatInputCommand,
            21 => Self::ThreadStarterMessage,
            22 => Self::GuildInviteReminder,
            23 => Self::ContextMenuCommand,
            24 => Self::AutoModerationAction,
            25 => Self::RoleSubscriptionPurchase,
            26 => Self::InteractionPremiumUpsell,
            27 => Self::StageStart,
            28 => Self::StageEnd,
            29 => Self::StageSpeaker,
            31 => Self::StageTopic,
            32 => Self::GuildApplicationPremiumSubscription,
            36 => Self::GuildIncidentAlertModeEnabled,
            37 => Self::GuildIncidentAlertModeDisabled,
            38 => Self::GuildIncidentReportRaid,
            39 => Self::GuildIncidentReportFalseAlarm,
            46 => Self::PollResult,
            55 => Self::HdStreamingUpgraded,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MessageType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MessageType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MetadataItemTypes {
    /// the metadata value (integer) is less than or equal to the guild's configured value (integer)
    IntegerLessThanEqual,
    /// the metadata value (integer) is greater than or equal to the guild's configured value (integer)
    IntegerGreaterThanEqual,
    /// the metadata value (integer) is equal to the guild's configured value (integer)
    IntegerEqual,
    /// the metadata value (integer) is not equal to the guild's configured value (integer)
    IntegerNotEqual,
    /// the metadata value (ISO8601 string) is less than or equal to the guild's configured value (integer; days before current date)
    DatetimeLessThanEqual,
    /// the metadata value (ISO8601 string) is greater than or equal to the guild's configured value (integer; days before current date)
    DatetimeGreaterThanEqual,
    /// the metadata value (integer) is equal to the guild's configured value (integer; 1)
    BooleanEqual,
    /// the metadata value (integer) is not equal to the guild's configured value (integer; 1)
    BooleanNotEqual,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl MetadataItemTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::IntegerLessThanEqual => 1,
            Self::IntegerGreaterThanEqual => 2,
            Self::IntegerEqual => 3,
            Self::IntegerNotEqual => 4,
            Self::DatetimeLessThanEqual => 5,
            Self::DatetimeGreaterThanEqual => 6,
            Self::BooleanEqual => 7,
            Self::BooleanNotEqual => 8,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::IntegerLessThanEqual,
            2 => Self::IntegerGreaterThanEqual,
            3 => Self::IntegerEqual,
            4 => Self::IntegerNotEqual,
            5 => Self::DatetimeLessThanEqual,
            6 => Self::DatetimeGreaterThanEqual,
            7 => Self::BooleanEqual,
            8 => Self::BooleanNotEqual,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for MetadataItemTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for MetadataItemTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NewMemberActionType {
    /// Wire value `0`.
    View,
    /// Wire value `1`.
    Talk,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl NewMemberActionType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::View => 0,
            Self::Talk => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::View,
            1 => Self::Talk,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for NewMemberActionType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for NewMemberActionType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OnboardingPromptType {
    /// Multiple choice options
    MultipleChoice,
    /// Many options shown as a dropdown
    Dropdown,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl OnboardingPromptType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::MultipleChoice => 0,
            Self::Dropdown => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::MultipleChoice,
            1 => Self::Dropdown,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for OnboardingPromptType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for OnboardingPromptType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PollLayoutTypes {
    /// The, uhm, default layout type.
    Default,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl PollLayoutTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Default => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Default,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for PollLayoutTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for PollLayoutTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PremiumGuildTiers {
    /// Guild has not unlocked any Server Boost perks
    None,
    /// Guild has unlocked Server Boost level 1 perks
    Tier1,
    /// Guild has unlocked Server Boost level 2 perks
    Tier2,
    /// Guild has unlocked Server Boost level 3 perks
    Tier3,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl PremiumGuildTiers {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Tier1 => 1,
            Self::Tier2 => 2,
            Self::Tier3 => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::None,
            1 => Self::Tier1,
            2 => Self::Tier2,
            3 => Self::Tier3,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for PremiumGuildTiers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for PremiumGuildTiers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PremiumTypes {
    /// None
    None,
    /// Nitro Classic
    Tier1,
    /// Nitro Standard
    Tier2,
    /// Nitro Basic
    Tier0,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl PremiumTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Tier1 => 1,
            Self::Tier2 => 2,
            Self::Tier0 => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::None,
            1 => Self::Tier1,
            2 => Self::Tier2,
            3 => Self::Tier0,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for PremiumTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for PremiumTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PurchaseType {
    /// Wire value `0`.
    GuildProduct,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl PurchaseType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::GuildProduct => 0,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::GuildProduct,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for PurchaseType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for PurchaseType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReactionTypes {
    /// Normal reaction type
    Normal,
    /// Burst reaction type
    Burst,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ReactionTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Normal => 0,
            Self::Burst => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Normal,
            1 => Self::Burst,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ReactionTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ReactionTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecurrenceRuleFrequencies {
    /// Wire value `3`.
    Daily,
    /// Wire value `2`.
    Weekly,
    /// Wire value `1`.
    Monthly,
    /// Wire value `0`.
    Yearly,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl RecurrenceRuleFrequencies {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Daily => 3,
            Self::Weekly => 2,
            Self::Monthly => 1,
            Self::Yearly => 0,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            3 => Self::Daily,
            2 => Self::Weekly,
            1 => Self::Monthly,
            0 => Self::Yearly,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for RecurrenceRuleFrequencies {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for RecurrenceRuleFrequencies {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecurrenceRuleMonths {
    /// Wire value `1`.
    January,
    /// Wire value `2`.
    February,
    /// Wire value `3`.
    March,
    /// Wire value `4`.
    April,
    /// Wire value `5`.
    May,
    /// Wire value `6`.
    June,
    /// Wire value `7`.
    July,
    /// Wire value `8`.
    August,
    /// Wire value `9`.
    September,
    /// Wire value `10`.
    October,
    /// Wire value `11`.
    November,
    /// Wire value `12`.
    December,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl RecurrenceRuleMonths {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::January => 1,
            Self::February => 2,
            Self::March => 3,
            Self::April => 4,
            Self::May => 5,
            Self::June => 6,
            Self::July => 7,
            Self::August => 8,
            Self::September => 9,
            Self::October => 10,
            Self::November => 11,
            Self::December => 12,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::January,
            2 => Self::February,
            3 => Self::March,
            4 => Self::April,
            5 => Self::May,
            6 => Self::June,
            7 => Self::July,
            8 => Self::August,
            9 => Self::September,
            10 => Self::October,
            11 => Self::November,
            12 => Self::December,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for RecurrenceRuleMonths {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for RecurrenceRuleMonths {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecurrenceRuleWeekdays {
    /// Wire value `0`.
    Monday,
    /// Wire value `1`.
    Tuesday,
    /// Wire value `2`.
    Wednesday,
    /// Wire value `3`.
    Thursday,
    /// Wire value `4`.
    Friday,
    /// Wire value `5`.
    Saturday,
    /// Wire value `6`.
    Sunday,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl RecurrenceRuleWeekdays {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Monday => 0,
            Self::Tuesday => 1,
            Self::Wednesday => 2,
            Self::Thursday => 3,
            Self::Friday => 4,
            Self::Saturday => 5,
            Self::Sunday => 6,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Monday,
            1 => Self::Tuesday,
            2 => Self::Wednesday,
            3 => Self::Thursday,
            4 => Self::Friday,
            5 => Self::Saturday,
            6 => Self::Sunday,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for RecurrenceRuleWeekdays {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for RecurrenceRuleWeekdays {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SKUIneligibilityReason {
    /// Other / catch-all
    Other,
    /// User already owns this SKU or one of its components
    OwnsSkuOrBundleComponent,
    /// User account is not on an eligible platform
    PlatformRestriction,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl SKUIneligibilityReason {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Other => 0,
            Self::OwnsSkuOrBundleComponent => 1,
            Self::PlatformRestriction => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Other,
            1 => Self::OwnsSkuOrBundleComponent,
            2 => Self::PlatformRestriction,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for SKUIneligibilityReason {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for SKUIneligibilityReason {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StageInstancesPrivacyLevels {
    /// The Stage instance is visible publicly. (deprecated)
    Public,
    /// The Stage instance is visible to only guild members.
    GuildOnly,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl StageInstancesPrivacyLevels {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Public => 1,
            Self::GuildOnly => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Public,
            2 => Self::GuildOnly,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for StageInstancesPrivacyLevels {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for StageInstancesPrivacyLevels {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StickerFormatTypes {
    /// Wire value `1`.
    Png,
    /// Wire value `2`.
    Apng,
    /// Wire value `3`.
    Lottie,
    /// Wire value `4`.
    Gif,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl StickerFormatTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Png => 1,
            Self::Apng => 2,
            Self::Lottie => 3,
            Self::Gif => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Png,
            2 => Self::Apng,
            3 => Self::Lottie,
            4 => Self::Gif,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for StickerFormatTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for StickerFormatTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StickerTypes {
    /// an official sticker in a pack, part of Nitro or in a removed purchasable pack
    Standard,
    /// a sticker uploaded to a guild for the guild's members
    Guild,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl StickerTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Standard => 1,
            Self::Guild => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Standard,
            2 => Self::Guild,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for StickerTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for StickerTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubscriptionResponseStatusType {
    /// Subscription is active and scheduled to renew
    Active,
    /// Subscription is inactive and not being charged
    Inactive,
    /// Subscription is active but will not renew
    Ending,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl SubscriptionResponseStatusType {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Active => 0,
            Self::Inactive => 1,
            Self::Ending => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Active,
            1 => Self::Inactive,
            2 => Self::Ending,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for SubscriptionResponseStatusType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for SubscriptionResponseStatusType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TargetUsersJobStatusTypes {
    /// The default value.
    Unspecified,
    /// The job is still being processed.
    Processing,
    /// The job has been completed successfully.
    Completed,
    /// The job has failed, see error_message field for more details.
    Failed,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl TargetUsersJobStatusTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Unspecified => 0,
            Self::Processing => 1,
            Self::Completed => 2,
            Self::Failed => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::Unspecified,
            1 => Self::Processing,
            2 => Self::Completed,
            3 => Self::Failed,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for TargetUsersJobStatusTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for TargetUsersJobStatusTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TeamMembershipStates {
    /// User has been invited to the team.
    Invited,
    /// User has accepted the team invitation.
    Accepted,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl TeamMembershipStates {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Invited => 1,
            Self::Accepted => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Invited,
            2 => Self::Accepted,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for TeamMembershipStates {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for TeamMembershipStates {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TextInputStyleTypes {
    /// Single-line input
    Short,
    /// Multi-line input
    Paragraph,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl TextInputStyleTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Short => 1,
            Self::Paragraph => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Short,
            2 => Self::Paragraph,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for TextInputStyleTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for TextInputStyleTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThreadAutoArchiveDuration {
    /// One hour
    OneHour,
    /// One day
    OneDay,
    /// Three days
    ThreeDay,
    /// Seven days
    SevenDay,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ThreadAutoArchiveDuration {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::OneHour => 60,
            Self::OneDay => 1440,
            Self::ThreeDay => 4320,
            Self::SevenDay => 10080,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            60 => Self::OneHour,
            1440 => Self::OneDay,
            4320 => Self::ThreeDay,
            10080 => Self::SevenDay,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ThreadAutoArchiveDuration {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ThreadAutoArchiveDuration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThreadSortOrder {
    /// Sort forum posts by activity
    LatestActivity,
    /// Sort forum posts by creation time (from most recent to oldest)
    CreationDate,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ThreadSortOrder {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::LatestActivity => 0,
            Self::CreationDate => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::LatestActivity,
            1 => Self::CreationDate,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ThreadSortOrder {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ThreadSortOrder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThumbnailComponentSizes {
    /// Large on wide layouts, medium on phones. Default
    LargeResponsive,
    /// Large on every layout
    Large,
    /// Medium on wide layouts, small on phones
    MediumResponsive,
    /// Medium on every layout
    Medium,
    /// Small on every layout
    Small,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl ThumbnailComponentSizes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::LargeResponsive => 0,
            Self::Large => 1,
            Self::MediumResponsive => 2,
            Self::Medium => 3,
            Self::Small => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::LargeResponsive,
            1 => Self::Large,
            2 => Self::MediumResponsive,
            3 => Self::Medium,
            4 => Self::Small,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for ThumbnailComponentSizes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for ThumbnailComponentSizes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UserNotificationSettings {
    /// members will receive notifications for all messages by default
    AllMessages,
    /// members will receive notifications only for messages that @mention them by default
    OnlyMentions,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl UserNotificationSettings {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::AllMessages => 0,
            Self::OnlyMentions => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::AllMessages,
            1 => Self::OnlyMentions,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for UserNotificationSettings {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for UserNotificationSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VerificationLevels {
    /// unrestricted
    None,
    /// must have verified email on account
    Low,
    /// must be registered on Discord for longer than 5 minutes
    Medium,
    /// must be a member of the server for longer than 10 minutes
    High,
    /// must have a verified phone number
    VeryHigh,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl VerificationLevels {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::VeryHigh => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            0 => Self::None,
            1 => Self::Low,
            2 => Self::Medium,
            3 => Self::High,
            4 => Self::VeryHigh,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for VerificationLevels {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for VerificationLevels {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VideoQualityModes {
    /// Discord chooses the quality for optimal performance
    Auto,
    /// 720p
    Full,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl VideoQualityModes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Auto => 1,
            Self::Full => 2,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Auto,
            2 => Self::Full,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for VideoQualityModes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for VideoQualityModes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord integer enumeration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WebhookTypes {
    /// Incoming Webhooks can post messages to channels with a generated token
    GuildIncoming,
    /// Channel Follower Webhooks are internal webhooks used with Channel Following to post new messages into channels
    ChannelFollower,
    /// Application webhooks are webhooks used with Interactions
    ApplicationIncoming,
    /// Forward-compatible unknown wire value.
    Unknown(i64),
}

impl WebhookTypes {
    /// Convert to Discord wire integer.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::GuildIncoming => 1,
            Self::ChannelFollower => 2,
            Self::ApplicationIncoming => 3,
            Self::Unknown(v) => v,
        }
    }

    /// Parse from Discord wire integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::GuildIncoming,
            2 => Self::ChannelFollower,
            3 => Self::ApplicationIncoming,
            other => Self::Unknown(other),
        }
    }
}

impl Serialize for WebhookTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.as_i64())
    }
}

impl<'de> Deserialize<'de> for WebhookTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        i64::deserialize(deserializer).map(Self::from_i64)
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActionTypes {
    /// User started typing in a channel
    TypingStart,
    /// Invite to a channel was created
    InviteCreate,
    /// Invite to a channel was deleted
    InviteDelete,
    /// Guild channel webhook was created, updated, or deleted
    WebhooksUpdate,
    /// New guild channel created
    ChannelCreate,
    /// Voice channel status was updated
    VoiceChannelStatusUpdate,
    /// Channel was updated
    ChannelUpdate,
    /// Channel was deleted
    ChannelDelete,
    /// Message was pinned or unpinned
    ChannelPinsUpdate,
    /// Thread created, also sent when being added to a private thread
    ThreadCreate,
    /// Thread was updated
    ThreadUpdate,
    /// Thread was deleted
    ThreadDelete,
    /// Sent when gaining access to a channel, contains all active threads in that channel
    ThreadListSync,
    /// Thread member for the current user was updated
    ThreadMemberUpdate,
    /// Some user(s) were added to or removed from a thread
    ThreadMembersUpdate,
    /// Lazy-load for unavailable guild, guild became available, or user joined a new guild
    GuildCreate,
    /// Guild was updated
    GuildUpdate,
    /// Guild became unavailable, or user left/was removed from a guild
    GuildDelete,
    /// Guild emojis were updated
    GuildEmojisUpdate,
    /// Guild stickers were updated
    GuildStickersUpdate,
    /// Guild integration was updated
    GuildIntegrationsUpdate,
    /// New user joined a guild
    GuildMemberAdd,
    /// Guild member was updated
    GuildMemberUpdate,
    /// User was removed from a guild
    GuildMemberRemove,
    /// User was banned from a guild
    GuildBanAdd,
    /// User was unbanned from a guild
    GuildBanRemove,
    /// Guild role was created
    GuildRoleCreate,
    /// Guild role was updated
    GuildRoleUpdate,
    /// Guild role was deleted
    GuildRoleDelete,
    /// Response to Request Guild Members
    GuildMembersChunk,
    /// Message was created
    MessageCreate,
    /// Message was edited
    MessageUpdate,
    /// Message was deleted
    MessageDelete,
    /// Multiple messages were deleted at once
    MessageDeleteBulk,
    /// User reacted to a message
    MessageReactionAdd,
    /// User removed a reaction from a message
    MessageReactionRemove,
    /// All reactions were explicitly removed from a message
    MessageReactionRemoveAll,
    /// All reactions for a given emoji were explicitly removed from a message
    MessageReactionRemoveEmoji,
    /// Properties about the user changed
    UserUpdate,
    /// Entitlement was created
    EntitlementCreate,
    /// Entitlement was updated
    EntitlementUpdate,
    /// Entitlement was deleted
    EntitlementDelete,
    /// Contains the initial state information
    Ready,
    /// Response to Resume
    Resumed,
    /// User was updated
    PresenceUpdate,
    /// Someone joined, left, or moved a voice channel
    VoiceStateUpdate,
    /// Guild's voice server was updated
    VoiceServerUpdate,
    /// Sent when a message is created in a lobby
    LobbyMessageCreate,
    /// Sent when a message is updated in a lobby
    LobbyMessageUpdate,
    /// Sent when a message is deleted from a lobby
    LobbyMessageDelete,
    /// Sent when a direct message is created during an active Social SDK session
    GameDirectMessageCreate,
    /// Sent when a direct message is deleted during an active Social SDK session
    GameDirectMessageDelete,
    /// Sent when a direct message is updated during an active Social SDK session
    GameDirectMessageUpdate,
    /// User used an interaction, such as an Application Command
    InteractionCreate,
    /// Guild integration was created
    IntegrationCreate,
    /// Guild integration was updated
    IntegrationUpdate,
    /// Guild integration was deleted
    IntegrationDelete,
    /// Application command permission was updated
    ApplicationCommandPermissionsUpdate,
    /// Sent when an app was authorized by a user to a server or their account
    ApplicationAuthorized,
    /// Sent when an app was deauthorized by a user
    ApplicationDeauthorized,
    /// Stage instance was created
    StageInstanceCreate,
    /// Stage instance was updated
    StageInstanceUpdate,
    /// Stage instance was deleted or closed
    StageInstanceDelete,
    /// A guild audit log entry was created
    GuildAuditLogEntryCreate,
    /// Guild scheduled event was created
    GuildScheduledEventCreate,
    /// Guild scheduled event was updated
    GuildScheduledEventUpdate,
    /// Guild scheduled event was deleted
    GuildScheduledEventDelete,
    /// User subscribed to a guild scheduled event
    GuildScheduledEventUserAdd,
    /// User unsubscribed from a guild scheduled event
    GuildScheduledEventUserRemove,
    /// Auto Moderation rule was created
    AutoModerationRuleCreate,
    /// Auto Moderation rule was updated
    AutoModerationRuleUpdate,
    /// Auto Moderation rule was deleted
    AutoModerationRuleDelete,
    /// Auto Moderation rule was triggered and an action was executed (.e.g. a message was blocked)
    AutoModerationActionExecution,
    /// Wire value `GUILD_SOUNDBOARD_SOUNDS_UPDATE`.
    GuildSoundboardSoundsUpdate,
    /// Wire value `GUILD_SOUNDBOARD_SOUND_CREATE`.
    GuildSoundboardSoundCreate,
    /// Wire value `GUILD_SOUNDBOARD_SOUND_UPDATE`.
    GuildSoundboardSoundUpdate,
    /// Wire value `GUILD_SOUNDBOARD_SOUND_DELETE`.
    GuildSoundboardSoundDelete,
    /// User was added to a Quest (currently unavailable)
    QuestUserEnrollment,
    /// Wire value `RATE_LIMITED`.
    RateLimited,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl ActionTypes {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::TypingStart => "TYPING_START",
            Self::InviteCreate => "INVITE_CREATE",
            Self::InviteDelete => "INVITE_DELETE",
            Self::WebhooksUpdate => "WEBHOOKS_UPDATE",
            Self::ChannelCreate => "CHANNEL_CREATE",
            Self::VoiceChannelStatusUpdate => "VOICE_CHANNEL_STATUS_UPDATE",
            Self::ChannelUpdate => "CHANNEL_UPDATE",
            Self::ChannelDelete => "CHANNEL_DELETE",
            Self::ChannelPinsUpdate => "CHANNEL_PINS_UPDATE",
            Self::ThreadCreate => "THREAD_CREATE",
            Self::ThreadUpdate => "THREAD_UPDATE",
            Self::ThreadDelete => "THREAD_DELETE",
            Self::ThreadListSync => "THREAD_LIST_SYNC",
            Self::ThreadMemberUpdate => "THREAD_MEMBER_UPDATE",
            Self::ThreadMembersUpdate => "THREAD_MEMBERS_UPDATE",
            Self::GuildCreate => "GUILD_CREATE",
            Self::GuildUpdate => "GUILD_UPDATE",
            Self::GuildDelete => "GUILD_DELETE",
            Self::GuildEmojisUpdate => "GUILD_EMOJIS_UPDATE",
            Self::GuildStickersUpdate => "GUILD_STICKERS_UPDATE",
            Self::GuildIntegrationsUpdate => "GUILD_INTEGRATIONS_UPDATE",
            Self::GuildMemberAdd => "GUILD_MEMBER_ADD",
            Self::GuildMemberUpdate => "GUILD_MEMBER_UPDATE",
            Self::GuildMemberRemove => "GUILD_MEMBER_REMOVE",
            Self::GuildBanAdd => "GUILD_BAN_ADD",
            Self::GuildBanRemove => "GUILD_BAN_REMOVE",
            Self::GuildRoleCreate => "GUILD_ROLE_CREATE",
            Self::GuildRoleUpdate => "GUILD_ROLE_UPDATE",
            Self::GuildRoleDelete => "GUILD_ROLE_DELETE",
            Self::GuildMembersChunk => "GUILD_MEMBERS_CHUNK",
            Self::MessageCreate => "MESSAGE_CREATE",
            Self::MessageUpdate => "MESSAGE_UPDATE",
            Self::MessageDelete => "MESSAGE_DELETE",
            Self::MessageDeleteBulk => "MESSAGE_DELETE_BULK",
            Self::MessageReactionAdd => "MESSAGE_REACTION_ADD",
            Self::MessageReactionRemove => "MESSAGE_REACTION_REMOVE",
            Self::MessageReactionRemoveAll => "MESSAGE_REACTION_REMOVE_ALL",
            Self::MessageReactionRemoveEmoji => "MESSAGE_REACTION_REMOVE_EMOJI",
            Self::UserUpdate => "USER_UPDATE",
            Self::EntitlementCreate => "ENTITLEMENT_CREATE",
            Self::EntitlementUpdate => "ENTITLEMENT_UPDATE",
            Self::EntitlementDelete => "ENTITLEMENT_DELETE",
            Self::Ready => "READY",
            Self::Resumed => "RESUMED",
            Self::PresenceUpdate => "PRESENCE_UPDATE",
            Self::VoiceStateUpdate => "VOICE_STATE_UPDATE",
            Self::VoiceServerUpdate => "VOICE_SERVER_UPDATE",
            Self::LobbyMessageCreate => "LOBBY_MESSAGE_CREATE",
            Self::LobbyMessageUpdate => "LOBBY_MESSAGE_UPDATE",
            Self::LobbyMessageDelete => "LOBBY_MESSAGE_DELETE",
            Self::GameDirectMessageCreate => "GAME_DIRECT_MESSAGE_CREATE",
            Self::GameDirectMessageDelete => "GAME_DIRECT_MESSAGE_DELETE",
            Self::GameDirectMessageUpdate => "GAME_DIRECT_MESSAGE_UPDATE",
            Self::InteractionCreate => "INTERACTION_CREATE",
            Self::IntegrationCreate => "INTEGRATION_CREATE",
            Self::IntegrationUpdate => "INTEGRATION_UPDATE",
            Self::IntegrationDelete => "INTEGRATION_DELETE",
            Self::ApplicationCommandPermissionsUpdate => "APPLICATION_COMMAND_PERMISSIONS_UPDATE",
            Self::ApplicationAuthorized => "APPLICATION_AUTHORIZED",
            Self::ApplicationDeauthorized => "APPLICATION_DEAUTHORIZED",
            Self::StageInstanceCreate => "STAGE_INSTANCE_CREATE",
            Self::StageInstanceUpdate => "STAGE_INSTANCE_UPDATE",
            Self::StageInstanceDelete => "STAGE_INSTANCE_DELETE",
            Self::GuildAuditLogEntryCreate => "GUILD_AUDIT_LOG_ENTRY_CREATE",
            Self::GuildScheduledEventCreate => "GUILD_SCHEDULED_EVENT_CREATE",
            Self::GuildScheduledEventUpdate => "GUILD_SCHEDULED_EVENT_UPDATE",
            Self::GuildScheduledEventDelete => "GUILD_SCHEDULED_EVENT_DELETE",
            Self::GuildScheduledEventUserAdd => "GUILD_SCHEDULED_EVENT_USER_ADD",
            Self::GuildScheduledEventUserRemove => "GUILD_SCHEDULED_EVENT_USER_REMOVE",
            Self::AutoModerationRuleCreate => "AUTO_MODERATION_RULE_CREATE",
            Self::AutoModerationRuleUpdate => "AUTO_MODERATION_RULE_UPDATE",
            Self::AutoModerationRuleDelete => "AUTO_MODERATION_RULE_DELETE",
            Self::AutoModerationActionExecution => "AUTO_MODERATION_ACTION_EXECUTION",
            Self::GuildSoundboardSoundsUpdate => "GUILD_SOUNDBOARD_SOUNDS_UPDATE",
            Self::GuildSoundboardSoundCreate => "GUILD_SOUNDBOARD_SOUND_CREATE",
            Self::GuildSoundboardSoundUpdate => "GUILD_SOUNDBOARD_SOUND_UPDATE",
            Self::GuildSoundboardSoundDelete => "GUILD_SOUNDBOARD_SOUND_DELETE",
            Self::QuestUserEnrollment => "QUEST_USER_ENROLLMENT",
            Self::RateLimited => "RATE_LIMITED",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "TYPING_START" => Self::TypingStart,
            "INVITE_CREATE" => Self::InviteCreate,
            "INVITE_DELETE" => Self::InviteDelete,
            "WEBHOOKS_UPDATE" => Self::WebhooksUpdate,
            "CHANNEL_CREATE" => Self::ChannelCreate,
            "VOICE_CHANNEL_STATUS_UPDATE" => Self::VoiceChannelStatusUpdate,
            "CHANNEL_UPDATE" => Self::ChannelUpdate,
            "CHANNEL_DELETE" => Self::ChannelDelete,
            "CHANNEL_PINS_UPDATE" => Self::ChannelPinsUpdate,
            "THREAD_CREATE" => Self::ThreadCreate,
            "THREAD_UPDATE" => Self::ThreadUpdate,
            "THREAD_DELETE" => Self::ThreadDelete,
            "THREAD_LIST_SYNC" => Self::ThreadListSync,
            "THREAD_MEMBER_UPDATE" => Self::ThreadMemberUpdate,
            "THREAD_MEMBERS_UPDATE" => Self::ThreadMembersUpdate,
            "GUILD_CREATE" => Self::GuildCreate,
            "GUILD_UPDATE" => Self::GuildUpdate,
            "GUILD_DELETE" => Self::GuildDelete,
            "GUILD_EMOJIS_UPDATE" => Self::GuildEmojisUpdate,
            "GUILD_STICKERS_UPDATE" => Self::GuildStickersUpdate,
            "GUILD_INTEGRATIONS_UPDATE" => Self::GuildIntegrationsUpdate,
            "GUILD_MEMBER_ADD" => Self::GuildMemberAdd,
            "GUILD_MEMBER_UPDATE" => Self::GuildMemberUpdate,
            "GUILD_MEMBER_REMOVE" => Self::GuildMemberRemove,
            "GUILD_BAN_ADD" => Self::GuildBanAdd,
            "GUILD_BAN_REMOVE" => Self::GuildBanRemove,
            "GUILD_ROLE_CREATE" => Self::GuildRoleCreate,
            "GUILD_ROLE_UPDATE" => Self::GuildRoleUpdate,
            "GUILD_ROLE_DELETE" => Self::GuildRoleDelete,
            "GUILD_MEMBERS_CHUNK" => Self::GuildMembersChunk,
            "MESSAGE_CREATE" => Self::MessageCreate,
            "MESSAGE_UPDATE" => Self::MessageUpdate,
            "MESSAGE_DELETE" => Self::MessageDelete,
            "MESSAGE_DELETE_BULK" => Self::MessageDeleteBulk,
            "MESSAGE_REACTION_ADD" => Self::MessageReactionAdd,
            "MESSAGE_REACTION_REMOVE" => Self::MessageReactionRemove,
            "MESSAGE_REACTION_REMOVE_ALL" => Self::MessageReactionRemoveAll,
            "MESSAGE_REACTION_REMOVE_EMOJI" => Self::MessageReactionRemoveEmoji,
            "USER_UPDATE" => Self::UserUpdate,
            "ENTITLEMENT_CREATE" => Self::EntitlementCreate,
            "ENTITLEMENT_UPDATE" => Self::EntitlementUpdate,
            "ENTITLEMENT_DELETE" => Self::EntitlementDelete,
            "READY" => Self::Ready,
            "RESUMED" => Self::Resumed,
            "PRESENCE_UPDATE" => Self::PresenceUpdate,
            "VOICE_STATE_UPDATE" => Self::VoiceStateUpdate,
            "VOICE_SERVER_UPDATE" => Self::VoiceServerUpdate,
            "LOBBY_MESSAGE_CREATE" => Self::LobbyMessageCreate,
            "LOBBY_MESSAGE_UPDATE" => Self::LobbyMessageUpdate,
            "LOBBY_MESSAGE_DELETE" => Self::LobbyMessageDelete,
            "GAME_DIRECT_MESSAGE_CREATE" => Self::GameDirectMessageCreate,
            "GAME_DIRECT_MESSAGE_DELETE" => Self::GameDirectMessageDelete,
            "GAME_DIRECT_MESSAGE_UPDATE" => Self::GameDirectMessageUpdate,
            "INTERACTION_CREATE" => Self::InteractionCreate,
            "INTEGRATION_CREATE" => Self::IntegrationCreate,
            "INTEGRATION_UPDATE" => Self::IntegrationUpdate,
            "INTEGRATION_DELETE" => Self::IntegrationDelete,
            "APPLICATION_COMMAND_PERMISSIONS_UPDATE" => Self::ApplicationCommandPermissionsUpdate,
            "APPLICATION_AUTHORIZED" => Self::ApplicationAuthorized,
            "APPLICATION_DEAUTHORIZED" => Self::ApplicationDeauthorized,
            "STAGE_INSTANCE_CREATE" => Self::StageInstanceCreate,
            "STAGE_INSTANCE_UPDATE" => Self::StageInstanceUpdate,
            "STAGE_INSTANCE_DELETE" => Self::StageInstanceDelete,
            "GUILD_AUDIT_LOG_ENTRY_CREATE" => Self::GuildAuditLogEntryCreate,
            "GUILD_SCHEDULED_EVENT_CREATE" => Self::GuildScheduledEventCreate,
            "GUILD_SCHEDULED_EVENT_UPDATE" => Self::GuildScheduledEventUpdate,
            "GUILD_SCHEDULED_EVENT_DELETE" => Self::GuildScheduledEventDelete,
            "GUILD_SCHEDULED_EVENT_USER_ADD" => Self::GuildScheduledEventUserAdd,
            "GUILD_SCHEDULED_EVENT_USER_REMOVE" => Self::GuildScheduledEventUserRemove,
            "AUTO_MODERATION_RULE_CREATE" => Self::AutoModerationRuleCreate,
            "AUTO_MODERATION_RULE_UPDATE" => Self::AutoModerationRuleUpdate,
            "AUTO_MODERATION_RULE_DELETE" => Self::AutoModerationRuleDelete,
            "AUTO_MODERATION_ACTION_EXECUTION" => Self::AutoModerationActionExecution,
            "GUILD_SOUNDBOARD_SOUNDS_UPDATE" => Self::GuildSoundboardSoundsUpdate,
            "GUILD_SOUNDBOARD_SOUND_CREATE" => Self::GuildSoundboardSoundCreate,
            "GUILD_SOUNDBOARD_SOUND_UPDATE" => Self::GuildSoundboardSoundUpdate,
            "GUILD_SOUNDBOARD_SOUND_DELETE" => Self::GuildSoundboardSoundDelete,
            "QUEST_USER_ENROLLMENT" => Self::QuestUserEnrollment,
            "RATE_LIMITED" => Self::RateLimited,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for ActionTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ActionTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AllowedMentionTypes {
    /// Controls role mentions
    Users,
    /// Controls user mentions
    Roles,
    /// Controls @everyone and @here mentions
    Everyone,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl AllowedMentionTypes {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Users => "users",
            Self::Roles => "roles",
            Self::Everyone => "everyone",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "users" => Self::Users,
            "roles" => Self::Roles,
            "everyone" => Self::Everyone,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for AllowedMentionTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AllowedMentionTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplicationIdentityProviderAuthType {
    /// Wire value `OIDC`.
    Oidc,
    /// Wire value `EPIC_ONLINE_SERVICES_ACCESS_TOKEN`.
    EpicOnlineServicesAccessToken,
    /// Wire value `EPIC_ONLINE_SERVICES_ID_TOKEN`.
    EpicOnlineServicesIdToken,
    /// Wire value `STEAM_SESSION_TICKET`.
    SteamSessionTicket,
    /// Wire value `UNITY_SERVICES_ID_TOKEN`.
    UnityServicesIdToken,
    /// Wire value `DISCORD_BOT_ISSUED_ACCESS_TOKEN`.
    DiscordBotIssuedAccessToken,
    /// Wire value `APPLE_ID_TOKEN`.
    AppleIdToken,
    /// Wire value `PLAYSTATION_NETWORK_ID_TOKEN`.
    PlaystationNetworkIdToken,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl ApplicationIdentityProviderAuthType {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Oidc => "OIDC",
            Self::EpicOnlineServicesAccessToken => "EPIC_ONLINE_SERVICES_ACCESS_TOKEN",
            Self::EpicOnlineServicesIdToken => "EPIC_ONLINE_SERVICES_ID_TOKEN",
            Self::SteamSessionTicket => "STEAM_SESSION_TICKET",
            Self::UnityServicesIdToken => "UNITY_SERVICES_ID_TOKEN",
            Self::DiscordBotIssuedAccessToken => "DISCORD_BOT_ISSUED_ACCESS_TOKEN",
            Self::AppleIdToken => "APPLE_ID_TOKEN",
            Self::PlaystationNetworkIdToken => "PLAYSTATION_NETWORK_ID_TOKEN",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "OIDC" => Self::Oidc,
            "EPIC_ONLINE_SERVICES_ACCESS_TOKEN" => Self::EpicOnlineServicesAccessToken,
            "EPIC_ONLINE_SERVICES_ID_TOKEN" => Self::EpicOnlineServicesIdToken,
            "STEAM_SESSION_TICKET" => Self::SteamSessionTicket,
            "UNITY_SERVICES_ID_TOKEN" => Self::UnityServicesIdToken,
            "DISCORD_BOT_ISSUED_ACCESS_TOKEN" => Self::DiscordBotIssuedAccessToken,
            "APPLE_ID_TOKEN" => Self::AppleIdToken,
            "PLAYSTATION_NETWORK_ID_TOKEN" => Self::PlaystationNetworkIdToken,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for ApplicationIdentityProviderAuthType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ApplicationIdentityProviderAuthType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AuthorType {
    /// Wire value `user`.
    User,
    /// Wire value `bot`.
    Bot,
    /// Wire value `webhook`.
    Webhook,
    /// Wire value `-user`.
    NoUser,
    /// Wire value `-bot`.
    NoBot,
    /// Wire value `-webhook`.
    NoWebhook,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl AuthorType {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::User => "user",
            Self::Bot => "bot",
            Self::Webhook => "webhook",
            Self::NoUser => "-user",
            Self::NoBot => "-bot",
            Self::NoWebhook => "-webhook",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "user" => Self::User,
            "bot" => Self::Bot,
            "webhook" => Self::Webhook,
            "-user" => Self::NoUser,
            "-bot" => Self::NoBot,
            "-webhook" => Self::NoWebhook,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for AuthorType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AuthorType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AvailableLocalesEnum {
    /// The ar locale
    Ar,
    /// The bg locale
    Bg,
    /// The cs locale
    Cs,
    /// The da locale
    Da,
    /// The de locale
    De,
    /// The el locale
    El,
    /// The en-GB locale
    EnGb,
    /// The en-US locale
    EnUs,
    /// The es-419 locale
    Es419,
    /// The es-ES locale
    EsEs,
    /// The fi locale
    Fi,
    /// The fr locale
    Fr,
    /// The he locale
    He,
    /// The hi locale
    Hi,
    /// The hr locale
    Hr,
    /// The hu locale
    Hu,
    /// The id locale
    Id,
    /// The it locale
    It,
    /// The ja locale
    Ja,
    /// The ko locale
    Ko,
    /// The lt locale
    Lt,
    /// The nl locale
    Nl,
    /// The no locale
    No,
    /// The pl locale
    Pl,
    /// The pt-BR locale
    PtBr,
    /// The ro locale
    Ro,
    /// The ru locale
    Ru,
    /// The sv-SE locale
    SvSe,
    /// The th locale
    Th,
    /// The tr locale
    Tr,
    /// The uk locale
    Uk,
    /// The vi locale
    Vi,
    /// The zh-CN locale
    ZhCn,
    /// The zh-TW locale
    ZhTw,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl AvailableLocalesEnum {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Ar => "ar",
            Self::Bg => "bg",
            Self::Cs => "cs",
            Self::Da => "da",
            Self::De => "de",
            Self::El => "el",
            Self::EnGb => "en-GB",
            Self::EnUs => "en-US",
            Self::Es419 => "es-419",
            Self::EsEs => "es-ES",
            Self::Fi => "fi",
            Self::Fr => "fr",
            Self::He => "he",
            Self::Hi => "hi",
            Self::Hr => "hr",
            Self::Hu => "hu",
            Self::Id => "id",
            Self::It => "it",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Lt => "lt",
            Self::Nl => "nl",
            Self::No => "no",
            Self::Pl => "pl",
            Self::PtBr => "pt-BR",
            Self::Ro => "ro",
            Self::Ru => "ru",
            Self::SvSe => "sv-SE",
            Self::Th => "th",
            Self::Tr => "tr",
            Self::Uk => "uk",
            Self::Vi => "vi",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "ar" => Self::Ar,
            "bg" => Self::Bg,
            "cs" => Self::Cs,
            "da" => Self::Da,
            "de" => Self::De,
            "el" => Self::El,
            "en-GB" => Self::EnGb,
            "en-US" => Self::EnUs,
            "es-419" => Self::Es419,
            "es-ES" => Self::EsEs,
            "fi" => Self::Fi,
            "fr" => Self::Fr,
            "he" => Self::He,
            "hi" => Self::Hi,
            "hr" => Self::Hr,
            "hu" => Self::Hu,
            "id" => Self::Id,
            "it" => Self::It,
            "ja" => Self::Ja,
            "ko" => Self::Ko,
            "lt" => Self::Lt,
            "nl" => Self::Nl,
            "no" => Self::No,
            "pl" => Self::Pl,
            "pt-BR" => Self::PtBr,
            "ro" => Self::Ro,
            "ru" => Self::Ru,
            "sv-SE" => Self::SvSe,
            "th" => Self::Th,
            "tr" => Self::Tr,
            "uk" => Self::Uk,
            "vi" => Self::Vi,
            "zh-CN" => Self::ZhCn,
            "zh-TW" => Self::ZhTw,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for AvailableLocalesEnum {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AvailableLocalesEnum {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConnectedAccountProviders {
    /// Wire value `battlenet`.
    Battlenet,
    /// Wire value `bluesky`.
    Bluesky,
    /// Wire value `bungie`.
    Bungie,
    /// Wire value `ebay`.
    Ebay,
    /// Wire value `epicgames`.
    EpicGames,
    /// Wire value `facebook`.
    Facebook,
    /// Wire value `github`.
    Github,
    /// Wire value `instagram`.
    Instagram,
    /// Wire value `letterboxd`.
    Letterboxd,
    /// Wire value `mastodon`.
    Mastodon,
    /// Wire value `leagueoflegends`.
    LeagueOfLegends,
    /// Wire value `paypal`.
    Paypal,
    /// Wire value `playstation`.
    Playstation,
    /// Wire value `reddit`.
    Reddit,
    /// Wire value `riotgames`.
    RiotGames,
    /// Wire value `roblox`.
    Roblox,
    /// Wire value `skype`.
    Skype,
    /// Wire value `spotify`.
    Spotify,
    /// Wire value `steam`.
    Steam,
    /// Wire value `tiktok`.
    Tiktok,
    /// Wire value `twitch`.
    Twitch,
    /// Wire value `twitter`.
    Twitter,
    /// Wire value `xbox`.
    Xbox,
    /// Wire value `youtube`.
    Youtube,
    /// Wire value `domain`.
    Domain,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl ConnectedAccountProviders {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Battlenet => "battlenet",
            Self::Bluesky => "bluesky",
            Self::Bungie => "bungie",
            Self::Ebay => "ebay",
            Self::EpicGames => "epicgames",
            Self::Facebook => "facebook",
            Self::Github => "github",
            Self::Instagram => "instagram",
            Self::Letterboxd => "letterboxd",
            Self::Mastodon => "mastodon",
            Self::LeagueOfLegends => "leagueoflegends",
            Self::Paypal => "paypal",
            Self::Playstation => "playstation",
            Self::Reddit => "reddit",
            Self::RiotGames => "riotgames",
            Self::Roblox => "roblox",
            Self::Skype => "skype",
            Self::Spotify => "spotify",
            Self::Steam => "steam",
            Self::Tiktok => "tiktok",
            Self::Twitch => "twitch",
            Self::Twitter => "twitter",
            Self::Xbox => "xbox",
            Self::Youtube => "youtube",
            Self::Domain => "domain",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "battlenet" => Self::Battlenet,
            "bluesky" => Self::Bluesky,
            "bungie" => Self::Bungie,
            "ebay" => Self::Ebay,
            "epicgames" => Self::EpicGames,
            "facebook" => Self::Facebook,
            "github" => Self::Github,
            "instagram" => Self::Instagram,
            "letterboxd" => Self::Letterboxd,
            "mastodon" => Self::Mastodon,
            "leagueoflegends" => Self::LeagueOfLegends,
            "paypal" => Self::Paypal,
            "playstation" => Self::Playstation,
            "reddit" => Self::Reddit,
            "riotgames" => Self::RiotGames,
            "roblox" => Self::Roblox,
            "skype" => Self::Skype,
            "spotify" => Self::Spotify,
            "steam" => Self::Steam,
            "tiktok" => Self::Tiktok,
            "twitch" => Self::Twitch,
            "twitter" => Self::Twitter,
            "xbox" => Self::Xbox,
            "youtube" => Self::Youtube,
            "domain" => Self::Domain,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for ConnectedAccountProviders {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ConnectedAccountProviders {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EmbeddedActivityLocationKind {
    /// guild channel
    GuildChannel,
    /// private channel
    PrivateChannel,
    /// party
    Party,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl EmbeddedActivityLocationKind {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::GuildChannel => "gc",
            Self::PrivateChannel => "pc",
            Self::Party => "party",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "gc" => Self::GuildChannel,
            "pc" => Self::PrivateChannel,
            "party" => Self::Party,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for EmbeddedActivityLocationKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EmbeddedActivityLocationKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildFeatures {
    /// guild has access to set an animated guild banner image
    AnimatedBanner,
    /// guild has access to set an animated guild icon
    AnimatedIcon,
    /// guild is using the old permissions configuration behavior
    ApplicationCommandPermissionsV2,
    /// guild has set up auto moderation rules
    AutoModeration,
    /// guild has access to set a guild banner image
    Banner,
    /// guild can enable welcome screen, Membership Screening, stage channels and discovery, and receives community updates
    Community,
    /// guild has enabled monetization
    CreatorMonetizableProvisional,
    /// guild has enabled the role subscription promo page
    CreatorStorePage,
    /// guild has been set as a support server on the App Directory
    DeveloperSupportServer,
    /// guild is able to be discovered in the directory
    Discoverable,
    /// guild is able to be featured in the directory
    Featurable,
    /// guild has paused invites, preventing new users from joining
    InvitesDisabled,
    /// guild has access to set an invite splash background
    InviteSplash,
    /// guild has enabled Membership Screening
    MemberVerificationGateEnabled,
    /// guild has increased custom sticker slots
    MoreStickers,
    /// guild has access to create announcement channels
    News,
    /// guild is partnered
    Partnered,
    /// guild can be previewed before joining via Membership Screening or the directory
    PreviewEnabled,
    /// guild has disabled activity alerts in the configured safety alerts channel
    RaidAlertsDisabled,
    /// guild has restricted member prune to administrators and the guild owner
    PruneRequiresAdmin,
    /// guild is able to set role icons
    RoleIcons,
    /// guild has role subscriptions that can be purchased
    RoleSubscriptionsAvailableForPurchase,
    /// guild has enabled role subscriptions
    RoleSubscriptionsEnabled,
    /// guild has enabled ticketed events
    TicketedEventsEnabled,
    /// guild has access to set a vanity URL
    VanityUrl,
    /// guild is verified
    Verified,
    /// guild has access to set 384kbps bitrate in voice (previously VIP voice servers)
    VipRegions,
    /// guild has enabled the welcome screen
    WelcomeScreenEnabled,
    /// guild is an official guild for one or more games
    OfficialGameGuild,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl GuildFeatures {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::AnimatedBanner => "ANIMATED_BANNER",
            Self::AnimatedIcon => "ANIMATED_ICON",
            Self::ApplicationCommandPermissionsV2 => "APPLICATION_COMMAND_PERMISSIONS_V2",
            Self::AutoModeration => "AUTO_MODERATION",
            Self::Banner => "BANNER",
            Self::Community => "COMMUNITY",
            Self::CreatorMonetizableProvisional => "CREATOR_MONETIZABLE_PROVISIONAL",
            Self::CreatorStorePage => "CREATOR_STORE_PAGE",
            Self::DeveloperSupportServer => "DEVELOPER_SUPPORT_SERVER",
            Self::Discoverable => "DISCOVERABLE",
            Self::Featurable => "FEATURABLE",
            Self::InvitesDisabled => "INVITES_DISABLED",
            Self::InviteSplash => "INVITE_SPLASH",
            Self::MemberVerificationGateEnabled => "MEMBER_VERIFICATION_GATE_ENABLED",
            Self::MoreStickers => "MORE_STICKERS",
            Self::News => "NEWS",
            Self::Partnered => "PARTNERED",
            Self::PreviewEnabled => "PREVIEW_ENABLED",
            Self::RaidAlertsDisabled => "RAID_ALERTS_DISABLED",
            Self::PruneRequiresAdmin => "PRUNE_REQUIRES_ADMIN",
            Self::RoleIcons => "ROLE_ICONS",
            Self::RoleSubscriptionsAvailableForPurchase => {
                "ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE"
            }
            Self::RoleSubscriptionsEnabled => "ROLE_SUBSCRIPTIONS_ENABLED",
            Self::TicketedEventsEnabled => "TICKETED_EVENTS_ENABLED",
            Self::VanityUrl => "VANITY_URL",
            Self::Verified => "VERIFIED",
            Self::VipRegions => "VIP_REGIONS",
            Self::WelcomeScreenEnabled => "WELCOME_SCREEN_ENABLED",
            Self::OfficialGameGuild => "OFFICIAL_GAME_GUILD",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "ANIMATED_BANNER" => Self::AnimatedBanner,
            "ANIMATED_ICON" => Self::AnimatedIcon,
            "APPLICATION_COMMAND_PERMISSIONS_V2" => Self::ApplicationCommandPermissionsV2,
            "AUTO_MODERATION" => Self::AutoModeration,
            "BANNER" => Self::Banner,
            "COMMUNITY" => Self::Community,
            "CREATOR_MONETIZABLE_PROVISIONAL" => Self::CreatorMonetizableProvisional,
            "CREATOR_STORE_PAGE" => Self::CreatorStorePage,
            "DEVELOPER_SUPPORT_SERVER" => Self::DeveloperSupportServer,
            "DISCOVERABLE" => Self::Discoverable,
            "FEATURABLE" => Self::Featurable,
            "INVITES_DISABLED" => Self::InvitesDisabled,
            "INVITE_SPLASH" => Self::InviteSplash,
            "MEMBER_VERIFICATION_GATE_ENABLED" => Self::MemberVerificationGateEnabled,
            "MORE_STICKERS" => Self::MoreStickers,
            "NEWS" => Self::News,
            "PARTNERED" => Self::Partnered,
            "PREVIEW_ENABLED" => Self::PreviewEnabled,
            "RAID_ALERTS_DISABLED" => Self::RaidAlertsDisabled,
            "PRUNE_REQUIRES_ADMIN" => Self::PruneRequiresAdmin,
            "ROLE_ICONS" => Self::RoleIcons,
            "ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE" => {
                Self::RoleSubscriptionsAvailableForPurchase
            }
            "ROLE_SUBSCRIPTIONS_ENABLED" => Self::RoleSubscriptionsEnabled,
            "TICKETED_EVENTS_ENABLED" => Self::TicketedEventsEnabled,
            "VANITY_URL" => Self::VanityUrl,
            "VERIFIED" => Self::Verified,
            "VIP_REGIONS" => Self::VipRegions,
            "WELCOME_SCREEN_ENABLED" => Self::WelcomeScreenEnabled,
            "OFFICIAL_GAME_GUILD" => Self::OfficialGameGuild,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for GuildFeatures {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for GuildFeatures {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildJoinRequestApplicationStatus {
    /// Applicant started but not yet submitted join request
    Started,
    /// Applicant submitted join request that is awaiting review
    Submitted,
    /// Join request rejected
    Rejected,
    /// Join request approved
    Approved,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl GuildJoinRequestApplicationStatus {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Started => "STARTED",
            Self::Submitted => "SUBMITTED",
            Self::Rejected => "REJECTED",
            Self::Approved => "APPROVED",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "STARTED" => Self::Started,
            "SUBMITTED" => Self::Submitted,
            "REJECTED" => Self::Rejected,
            "APPROVED" => Self::Approved,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for GuildJoinRequestApplicationStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for GuildJoinRequestApplicationStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GuildMemberVerificationFormFieldType {
    /// Field requiring applicant to acknowledge list of terms
    Terms,
    /// Short text input field
    TextInput,
    /// Long-form text input field
    Paragraph,
    /// Field where applicant selects one of many options
    MultipleChoice,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl GuildMemberVerificationFormFieldType {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Terms => "TERMS",
            Self::TextInput => "TEXT_INPUT",
            Self::Paragraph => "PARAGRAPH",
            Self::MultipleChoice => "MULTIPLE_CHOICE",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "TERMS" => Self::Terms,
            "TEXT_INPUT" => Self::TextInput,
            "PARAGRAPH" => Self::Paragraph,
            "MULTIPLE_CHOICE" => Self::MultipleChoice,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for GuildMemberVerificationFormFieldType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for GuildMemberVerificationFormFieldType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HasOption {
    /// Wire value `link`.
    Link,
    /// Wire value `embed`.
    Embed,
    /// Wire value `file`.
    File,
    /// Wire value `image`.
    Image,
    /// Wire value `video`.
    Video,
    /// Wire value `sound`.
    Sound,
    /// Wire value `sticker`.
    Sticker,
    /// Wire value `poll`.
    Poll,
    /// Wire value `snapshot`.
    Snapshot,
    /// Wire value `-link`.
    NoLink,
    /// Wire value `-embed`.
    NoEmbed,
    /// Wire value `-file`.
    NoFile,
    /// Wire value `-image`.
    NoImage,
    /// Wire value `-video`.
    NoVideo,
    /// Wire value `-sound`.
    NoSound,
    /// Wire value `-sticker`.
    NoSticker,
    /// Wire value `-poll`.
    NoPoll,
    /// Wire value `-snapshot`.
    NoSnapshot,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl HasOption {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Link => "link",
            Self::Embed => "embed",
            Self::File => "file",
            Self::Image => "image",
            Self::Video => "video",
            Self::Sound => "sound",
            Self::Sticker => "sticker",
            Self::Poll => "poll",
            Self::Snapshot => "snapshot",
            Self::NoLink => "-link",
            Self::NoEmbed => "-embed",
            Self::NoFile => "-file",
            Self::NoImage => "-image",
            Self::NoVideo => "-video",
            Self::NoSound => "-sound",
            Self::NoSticker => "-sticker",
            Self::NoPoll => "-poll",
            Self::NoSnapshot => "-snapshot",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "link" => Self::Link,
            "embed" => Self::Embed,
            "file" => Self::File,
            "image" => Self::Image,
            "video" => Self::Video,
            "sound" => Self::Sound,
            "sticker" => Self::Sticker,
            "poll" => Self::Poll,
            "snapshot" => Self::Snapshot,
            "-link" => Self::NoLink,
            "-embed" => Self::NoEmbed,
            "-file" => Self::NoFile,
            "-image" => Self::NoImage,
            "-video" => Self::NoVideo,
            "-sound" => Self::NoSound,
            "-sticker" => Self::NoSticker,
            "-poll" => Self::NoPoll,
            "-snapshot" => Self::NoSnapshot,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for HasOption {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for HasOption {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntegrationTypes {
    /// Wire value `discord`.
    Discord,
    /// Wire value `twitch`.
    Twitch,
    /// Wire value `youtube`.
    Youtube,
    /// Wire value `guild_subscription`.
    GuildSubscription,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl IntegrationTypes {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Discord => "discord",
            Self::Twitch => "twitch",
            Self::Youtube => "youtube",
            Self::GuildSubscription => "guild_subscription",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "discord" => Self::Discord,
            "twitch" => Self::Twitch,
            "youtube" => Self::Youtube,
            "guild_subscription" => Self::GuildSubscription,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for IntegrationTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for IntegrationTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NameplatePalette {
    /// Crimson color palette
    Crimson,
    /// Berry color palette
    Berry,
    /// Sky color palette
    Sky,
    /// Teal color palette
    Teal,
    /// Forest color palette
    Forest,
    /// Bubble gum color palette
    BubbleGum,
    /// Violet color palette
    Violet,
    /// Cobalt color palette
    Cobalt,
    /// Clover color palette
    Clover,
    /// Lemon color palette
    Lemon,
    /// White color palette
    White,
    /// Black color palette
    Black,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl NameplatePalette {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Crimson => "crimson",
            Self::Berry => "berry",
            Self::Sky => "sky",
            Self::Teal => "teal",
            Self::Forest => "forest",
            Self::BubbleGum => "bubble_gum",
            Self::Violet => "violet",
            Self::Cobalt => "cobalt",
            Self::Clover => "clover",
            Self::Lemon => "lemon",
            Self::White => "white",
            Self::Black => "black",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "crimson" => Self::Crimson,
            "berry" => Self::Berry,
            "sky" => Self::Sky,
            "teal" => Self::Teal,
            "forest" => Self::Forest,
            "bubble_gum" => Self::BubbleGum,
            "violet" => Self::Violet,
            "cobalt" => Self::Cobalt,
            "clover" => Self::Clover,
            "lemon" => Self::Lemon,
            "white" => Self::White,
            "black" => Self::Black,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for NameplatePalette {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for NameplatePalette {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OAuth2Scopes {
    /// allows /users/@me without email
    Identify,
    /// enables /users/@me to return an email
    Email,
    /// allows /users/@me/connections to return linked third-party accounts
    Connections,
    /// allows /users/@me/guilds to return basic information about all of a user's guilds
    Guilds,
    /// allows /guilds/{guild.id}/members/{user.id} to be used for joining users to a guild
    GuildsJoin,
    /// allows /users/@me/guilds/{guild.id}/member to return a user's member information in a guild
    GuildsMembersRead,
    /// allows your app to join users to a group dm
    GdmJoin,
    /// for oauth2 bots, this puts the bot in the user's selected guild by default
    Bot,
    /// for local rpc server access, this allows you to control a user's local Discord client - requires Discord approval
    Rpc,
    /// for local rpc server access, this allows you to receive notifications pushed out to the user - requires Discord approval
    RpcNotificationsRead,
    /// for local rpc server access, this allows you to read a user's voice settings and listen for voice events - requires Discord approval
    RpcVoiceRead,
    /// for local rpc server access, this allows you to update a user's voice settings - requires Discord approval
    RpcVoiceWrite,
    /// for local rpc server access, this allows you to read a user's video status - requires Discord approval
    RpcVideoRead,
    /// for local rpc server access, this allows you to update a user's video settings - requires Discord approval
    RpcVideoWrite,
    /// for local rpc server access, this allows you to read a user's screenshare status- requires Discord approval
    RpcScreenshareRead,
    /// for local rpc server access, this allows you to update a user's screenshare settings- requires Discord approval
    RpcScreenshareWrite,
    /// for local rpc server access, this allows you to update a user's activity - requires Discord approval
    RpcActivitiesWrite,
    /// this generates a webhook that is returned in the oauth token response for authorization code grants
    WebhookIncoming,
    /// for local rpc server api access, this allows you to read messages from all client channels (otherwise restricted to channels/guilds your app creates)
    MessagesRead,
    /// allows your app to upload/update builds for a user's applications - requires Discord approval
    ApplicationsBuildsUpload,
    /// allows your app to read build data for a user's applications
    ApplicationsBuildsRead,
    /// allows your app to use commands in a guild
    ApplicationsCommands,
    /// allows your app to update permissions for its commands in a guild a user has permissions to
    ApplicationsCommandsPermissionsUpdate,
    /// allows your app to update its commands using a Bearer token - client credentials grant only
    ApplicationsCommandsUpdate,
    /// allows your app to read and update store data (SKUs, store listings, achievements, etc.) for a user's applications
    ApplicationsStoreUpdate,
    /// allows your app to read entitlements for a user's applications
    ApplicationsEntitlements,
    /// allows your app to fetch data from a user's "Now Playing/Recently Played" list - requires Discord approval
    ActivitiesRead,
    /// allows your app to update a user's activity - requires Discord approval (NOT REQUIRED FOR GAMESDK ACTIVITY MANAGER)
    ActivitiesWrite,
    /// allows your app to send activity invites - requires Discord approval (NOT REQUIRED FOR GAMESDK ACTIVITY MANAGER)
    ActivitiesInvitesWrite,
    /// allows your app to know a user's friends and implicit relationships - requires Discord approval
    RelationshipsRead,
    /// allows your app to connect to voice on user's behalf and see all the voice members - requires Discord approval
    Voice,
    /// allows your app to see information about the user's DMs and group DMs - requires Discord approval
    DmChannelsRead,
    /// allows your app to update a user's connection and metadata for the app
    RoleConnectionsWrite,
    /// for OpenID Connect, this allows your app to receive user id and basic profile information
    Openid,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl OAuth2Scopes {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Identify => "identify",
            Self::Email => "email",
            Self::Connections => "connections",
            Self::Guilds => "guilds",
            Self::GuildsJoin => "guilds.join",
            Self::GuildsMembersRead => "guilds.members.read",
            Self::GdmJoin => "gdm.join",
            Self::Bot => "bot",
            Self::Rpc => "rpc",
            Self::RpcNotificationsRead => "rpc.notifications.read",
            Self::RpcVoiceRead => "rpc.voice.read",
            Self::RpcVoiceWrite => "rpc.voice.write",
            Self::RpcVideoRead => "rpc.video.read",
            Self::RpcVideoWrite => "rpc.video.write",
            Self::RpcScreenshareRead => "rpc.screenshare.read",
            Self::RpcScreenshareWrite => "rpc.screenshare.write",
            Self::RpcActivitiesWrite => "rpc.activities.write",
            Self::WebhookIncoming => "webhook.incoming",
            Self::MessagesRead => "messages.read",
            Self::ApplicationsBuildsUpload => "applications.builds.upload",
            Self::ApplicationsBuildsRead => "applications.builds.read",
            Self::ApplicationsCommands => "applications.commands",
            Self::ApplicationsCommandsPermissionsUpdate => {
                "applications.commands.permissions.update"
            }
            Self::ApplicationsCommandsUpdate => "applications.commands.update",
            Self::ApplicationsStoreUpdate => "applications.store.update",
            Self::ApplicationsEntitlements => "applications.entitlements",
            Self::ActivitiesRead => "activities.read",
            Self::ActivitiesWrite => "activities.write",
            Self::ActivitiesInvitesWrite => "activities.invites.write",
            Self::RelationshipsRead => "relationships.read",
            Self::Voice => "voice",
            Self::DmChannelsRead => "dm_channels.read",
            Self::RoleConnectionsWrite => "role_connections.write",
            Self::Openid => "openid",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "identify" => Self::Identify,
            "email" => Self::Email,
            "connections" => Self::Connections,
            "guilds" => Self::Guilds,
            "guilds.join" => Self::GuildsJoin,
            "guilds.members.read" => Self::GuildsMembersRead,
            "gdm.join" => Self::GdmJoin,
            "bot" => Self::Bot,
            "rpc" => Self::Rpc,
            "rpc.notifications.read" => Self::RpcNotificationsRead,
            "rpc.voice.read" => Self::RpcVoiceRead,
            "rpc.voice.write" => Self::RpcVoiceWrite,
            "rpc.video.read" => Self::RpcVideoRead,
            "rpc.video.write" => Self::RpcVideoWrite,
            "rpc.screenshare.read" => Self::RpcScreenshareRead,
            "rpc.screenshare.write" => Self::RpcScreenshareWrite,
            "rpc.activities.write" => Self::RpcActivitiesWrite,
            "webhook.incoming" => Self::WebhookIncoming,
            "messages.read" => Self::MessagesRead,
            "applications.builds.upload" => Self::ApplicationsBuildsUpload,
            "applications.builds.read" => Self::ApplicationsBuildsRead,
            "applications.commands" => Self::ApplicationsCommands,
            "applications.commands.permissions.update" => {
                Self::ApplicationsCommandsPermissionsUpdate
            }
            "applications.commands.update" => Self::ApplicationsCommandsUpdate,
            "applications.store.update" => Self::ApplicationsStoreUpdate,
            "applications.entitlements" => Self::ApplicationsEntitlements,
            "activities.read" => Self::ActivitiesRead,
            "activities.write" => Self::ActivitiesWrite,
            "activities.invites.write" => Self::ActivitiesInvitesWrite,
            "relationships.read" => Self::RelationshipsRead,
            "voice" => Self::Voice,
            "dm_channels.read" => Self::DmChannelsRead,
            "role_connections.write" => Self::RoleConnectionsWrite,
            "openid" => Self::Openid,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for OAuth2Scopes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for OAuth2Scopes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SearchableEmbedType {
    /// Wire value `image`.
    Image,
    /// Wire value `video`.
    Video,
    /// Wire value `gif`.
    Gifv,
    /// Wire value `sound`.
    Sound,
    /// Wire value `article`.
    Article,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl SearchableEmbedType {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Gifv => "gif",
            Self::Sound => "sound",
            Self::Article => "article",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "image" => Self::Image,
            "video" => Self::Video,
            "gif" => Self::Gifv,
            "sound" => Self::Sound,
            "article" => Self::Article,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for SearchableEmbedType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SearchableEmbedType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SnowflakeSelectDefaultValueTypes {
    /// Wire value `user`.
    User,
    /// Wire value `role`.
    Role,
    /// Wire value `channel`.
    Channel,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl SnowflakeSelectDefaultValueTypes {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::User => "user",
            Self::Role => "role",
            Self::Channel => "channel",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "user" => Self::User,
            "role" => Self::Role,
            "channel" => Self::Channel,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for SnowflakeSelectDefaultValueTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SnowflakeSelectDefaultValueTypes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SortingMode {
    /// Wire value `relevance`.
    Relevance,
    /// Wire value `timestamp`.
    Timestamp,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl SortingMode {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Relevance => "relevance",
            Self::Timestamp => "timestamp",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "relevance" => Self::Relevance,
            "timestamp" => Self::Timestamp,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for SortingMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SortingMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SortingOrder {
    /// Wire value `asc`.
    Asc,
    /// Wire value `desc`.
    Desc,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl SortingOrder {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "asc" => Self::Asc,
            "desc" => Self::Desc,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for SortingOrder {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SortingOrder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TeamMemberRoles {
    /// Admins have similar access as owners, except they cannot take destructive actions on the team or team-owned apps.
    Admin,
    /// Developers can access information about team-owned apps, like the client secret or public key. They can also take limited actions on team-owned apps, like configuring interaction endpoints or resetting the bot token. Members with the Developer role cannot manage the team or its members, or take destructive actions on team-owned apps.
    Developer,
    /// Read-only members can access information about a team and any team-owned apps. Some examples include getting the IDs of applications and exporting payout records. Members can also invite bots associated with team-owned apps that are marked private.
    ReadOnly,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl TeamMemberRoles {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Admin => "admin",
            Self::Developer => "developer",
            Self::ReadOnly => "read_only",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "admin" => Self::Admin,
            "developer" => Self::Developer,
            "read_only" => Self::ReadOnly,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for TeamMemberRoles {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TeamMemberRoles {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThreadSearchTagSetting {
    /// The thread tags must contain all tags in the search query
    MatchAll,
    /// The thread tags must contain at least one of tags in the search query
    MatchSome,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl ThreadSearchTagSetting {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::MatchAll => "match_all",
            Self::MatchSome => "match_some",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "match_all" => Self::MatchAll,
            "match_some" => Self::MatchSome,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for ThreadSearchTagSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ThreadSearchTagSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThreadSortingMode {
    /// Wire value `relevance`.
    Relevance,
    /// Wire value `creation_time`.
    CreationTime,
    /// Wire value `last_message_time`.
    LastMessageTime,
    /// Wire value `archive_time`.
    ArchiveTime,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl ThreadSortingMode {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Relevance => "relevance",
            Self::CreationTime => "creation_time",
            Self::LastMessageTime => "last_message_time",
            Self::ArchiveTime => "archive_time",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "relevance" => Self::Relevance,
            "creation_time" => Self::CreationTime,
            "last_message_time" => Self::LastMessageTime,
            "archive_time" => Self::ArchiveTime,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for ThreadSortingMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ThreadSortingMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WidgetImageStyles {
    /// shield style widget with Discord icon and guild members online count
    Shield,
    /// large image with guild icon, name and online count. "POWERED BY DISCORD" as the footer of the widget
    Banner1,
    /// smaller widget style with guild icon, name and online count. Split on the right with Discord logo
    Banner2,
    /// large image with guild icon, name and online count. In the footer, Discord logo on the left and "Chat Now" on the right
    Banner3,
    /// large Discord logo at the top of the widget. Guild icon, name and online count in the middle portion of the widget and a "JOIN MY SERVER" button at the bottom
    Banner4,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl WidgetImageStyles {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Shield => "shield",
            Self::Banner1 => "banner1",
            Self::Banner2 => "banner2",
            Self::Banner3 => "banner3",
            Self::Banner4 => "banner4",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "shield" => Self::Shield,
            "banner1" => Self::Banner1,
            "banner2" => Self::Banner2,
            "banner3" => Self::Banner3,
            "banner4" => Self::Banner4,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for WidgetImageStyles {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for WidgetImageStyles {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord string enumeration.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WidgetUserDiscriminator {
    /// Wire value `0000`.
    Zeroes,
    /// Forward-compatible unknown wire string.
    Unknown(String),
}

impl WidgetUserDiscriminator {
    /// Wire string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Zeroes => "0000",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse from wire string.
    #[must_use]
    pub fn from_wire(value: &str) -> Self {
        match value {
            "0000" => Self::Zeroes,
            other => Self::Unknown(other.to_string()),
        }
    }
}

impl Serialize for WidgetUserDiscriminator {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for WidgetUserDiscriminator {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self::from_wire(&s))
    }
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountResponse {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionRowComponentForMessageRequest {
    pub components: Vec<ActionRowComponentForMessageRequestComponentsItemUnion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionRowComponentForModalRequest {
    pub components: Vec<TextInputComponentForModalRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionRowComponentResponse {
    pub components: Vec<ActionRowComponentResponseComponentsItemUnion>,
    pub id: i64,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivitiesAttachmentResponse {
    pub attachment: AttachmentResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivityInstanceCallbackResponse {
    pub id: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandAttachmentOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_types: Option<Vec<String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandAttachmentOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_types: Option<Vec<String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandAutocompleteCallbackRequest {
    pub data: ApplicationCommandAutocompleteCallbackRequestDataUnion,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandBooleanOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandBooleanOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandChannelOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_types: Option<Vec<ChannelTypes>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandChannelOptionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_types: Option<Vec<ChannelTypes>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contexts: Option<Vec<InteractionContextType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_member_permissions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm_permission: Option<bool>,
    /// Determines whether the interaction is handled by the app's interactions handler or by Discord
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<ApplicationCommandHandler>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_types: Option<Vec<ApplicationIntegrationType>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApplicationCommandCreateRequestOptionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationCommandType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandIntegerOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ApplicationCommandOptionIntegerChoice>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_value: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_value: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandIntegerOptionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ApplicationCommandOptionIntegerChoiceResponse>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_value: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_value: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandInteractionMetadataResponse {
    pub authorizing_integration_owners: BTreeMap<String, Snowflake>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_response_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user: Option<UserResponse>,
    pub r#type: InteractionTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandMentionableOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandMentionableOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandNumberOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ApplicationCommandOptionNumberChoice>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_value: Option<f64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandNumberOptionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ApplicationCommandOptionNumberChoiceResponse>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_value: Option<f64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandOptionIntegerChoice {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    pub value: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandOptionIntegerChoiceResponse {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    pub value: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandOptionNumberChoice {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    pub value: f64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandOptionNumberChoiceResponse {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    pub value: f64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandOptionStringChoice {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandOptionStringChoiceResponse {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub contexts: Patch<Vec<InteractionContextType>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_member_permissions: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description_localizations: Patch<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub dm_permission: Patch<bool>,
    /// Determines whether the interaction is handled by the app's interactions handler or by Discord
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub handler: Patch<ApplicationCommandHandler>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub integration_types: Patch<Vec<ApplicationIntegrationType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub name_localizations: Patch<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub options: Patch<Vec<ApplicationCommandCreateRequestOptionsItemUnion>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandPermission {
    pub id: Snowflake,
    pub permission: bool,
    pub r#type: ApplicationCommandPermissionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandResponse {
    pub application_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contexts: Option<Vec<InteractionContextType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_member_permissions: Option<String>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm_permission: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    /// Determines whether the interaction is handled by the app's interactions handler or by Discord
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<ApplicationCommandHandler>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_types: Option<Vec<ApplicationIntegrationType>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApplicationCommandResponseOptionsItemUnion>>,
    pub r#type: ApplicationCommandType,
    pub version: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandRoleOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandRoleOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandStringOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ApplicationCommandOptionStringChoice>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandStringOptionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ApplicationCommandOptionStringChoiceResponse>>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandSubcommandGroupOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApplicationCommandSubcommandOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandSubcommandGroupOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApplicationCommandSubcommandOptionResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandSubcommandOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApplicationCommandSubcommandOptionOptionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandSubcommandOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApplicationCommandSubcommandOptionResponseOptionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandUpdateRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub contexts: Patch<Vec<InteractionContextType>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_member_permissions: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description_localizations: Patch<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub dm_permission: Patch<bool>,
    /// Determines whether the interaction is handled by the app's interactions handler or by Discord
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub handler: Patch<ApplicationCommandHandler>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub integration_types: Patch<Vec<ApplicationIntegrationType>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub name_localizations: Patch<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub options: Patch<Vec<ApplicationCommandCreateRequestOptionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub r#type: Patch<ApplicationCommandType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandUserOption {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationCommandUserOptionResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localized: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: ApplicationCommandOptionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationIncomingWebhookResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub id: Snowflake,
    pub name: String,
    pub r#type: WebhookTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationIntegrationTypeConfiguration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth2_install_params: Option<ApplicationOAuth2InstallParams>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationIntegrationTypeConfigurationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth2_install_params: Option<ApplicationOAuth2InstallParamsResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationOAuth2InstallParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<OAuth2Scopes>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationOAuth2InstallParamsResponse {
    pub permissions: String,
    pub scopes: Vec<OAuth2Scopes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_public: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_require_code_grant: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conjure_project_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_install_url: Option<String>,
    pub description: String,
    pub flags: i64,
    pub flags_new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_params: Option<ApplicationOAuth2InstallParamsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_types_config:
        Option<BTreeMap<String, ApplicationIntegrationTypeConfigurationResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_participants: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_sku_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_policy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_origins: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_of_service_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationTypes>,
    pub verify_key: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationRoleConnectionsMetadataItemRequest {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, Option<String>>>,
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, Option<String>>>,
    pub r#type: MetadataItemTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationRoleConnectionsMetadataItemResponse {
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_localizations: Option<BTreeMap<String, String>>,
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localizations: Option<BTreeMap<String, String>>,
    pub r#type: MetadataItemTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationUpdateFormPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_install_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_webhooks_status: Option<ApplicationEventWebhooksStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_webhooks_types: Option<Vec<ActionTypes>>,
    /// Event webhooks URL for the app to receive webhook events
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_webhooks_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_content_filter: Option<ApplicationExplicitContentFilterTypes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_params: Option<ApplicationOAuth2InstallParams>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_types_config:
        Option<BTreeMap<String, Option<ApplicationIntegrationTypeConfiguration>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactions_endpoint_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_participants: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_connections_verification_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationTypes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApplicationUserRoleConnectionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_username: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttachmentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<ApplicationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_participants: Option<Vec<UserResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral: Option<bool>,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<i64>,
    pub proxy_url: String,
    pub size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditLogEntryResponse {
    pub action_type: AuditLogActionTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<AuditLogObjectChangeResponse>>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AuditLogObjectChangeResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_value: Option<Value>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BanUserFromGuildRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_message_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_message_seconds: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BaseCreateMessageCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_mentions: Option<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeds: Option<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollCreateRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_client_theme: Option<CustomClientThemeShareRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_ids: Option<Vec<Snowflake>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BasicApplicationResponseWithBot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conjure_project_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    pub description: String,
    pub flags: i64,
    pub flags_new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_sku_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationTypes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BasicGuildMemberResponse {
    /// the member's guild avatar hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// data for the member's guild avatar decoration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decoration_data: Option<UserAvatarDecorationResponse>,
    /// the member's guild banner hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// data for the member's collectibles
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collectibles: Option<UserCollectiblesResponse>,
    /// when the user's timeout will expire and the user will be able to communicate in the guild again, null or a time in the past if the user is not timed out
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub communication_disabled_until: Option<String>,
    /// guild member flags represented as a bit set, defaults to 0
    pub flags: i64,
    /// when the user joined the guild
    pub joined_at: String,
    /// this user's guild nickname
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
    /// whether the user has not yet passed the guild's Membership Screening requirements
    pub pending: bool,
    /// when the user started boosting the guild
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_since: Option<String>,
    /// array of role object ids
    pub roles: Vec<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BasicMessageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<MessageActivityResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<BasicApplicationResponseWithBot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    pub attachments: Vec<MessageAttachmentResponse>,
    pub author: UserResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<MessageCallResponse>,
    pub channel_id: Snowflake,
    pub components: Vec<BasicMessageResponseComponentsItemUnion>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_timestamp: Option<String>,
    pub embeds: Vec<MessageEmbedResponse>,
    pub flags: i64,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction: Option<MessageInteractionResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_metadata: Option<BasicMessageResponseInteractionMetadataUnion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobby_member: Option<MessageLobbyMemberResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_channels: Option<Vec<MessageMentionChannelResponse>>,
    pub mention_everyone: bool,
    pub mention_roles: Vec<Snowflake>,
    pub mentions: Vec<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reference: Option<MessageReferenceResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_snapshots: Option<Vec<MessageSnapshotResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<NonceValue>,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_notification: Option<PurchaseNotificationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedObjectsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_subscription_data: Option<MessageRoleSubscriptionDataResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_client_theme: Option<CustomClientThemeResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_items: Option<Vec<MessageStickerItemResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stickers: Option<Vec<BasicMessageResponseStickersItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadResponse>,
    pub timestamp: String,
    pub tts: bool,
    pub r#type: MessageType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockMessageAction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BlockMessageActionMetadata>,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlockMessageActionMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_message: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlockMessageActionMetadataResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_message: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockMessageActionResponse {
    pub metadata: BlockMessageActionMetadataResponse,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BotAccountPatchRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub avatar: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub banner: Patch<String>,
    pub username: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BotAddGuildMemberRequest {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deaf: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<Snowflake>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BulkBanUsersRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_message_seconds: Option<i64>,
    pub user_ids: Vec<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BulkBanUsersResponse {
    pub banned_users: Vec<Snowflake>,
    pub failed_users: Vec<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BulkLobbyMemberRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_member: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ButtonComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ComponentEmojiForRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku_id: Option<Snowflake>,
    pub style: ButtonStyleTypes,
    pub r#type: MessageComponentTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ButtonComponentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ComponentEmojiResponse>,
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku_id: Option<Snowflake>,
    pub style: ButtonStyleTypes,
    pub r#type: MessageComponentTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ByNWeekday {
    /// The day within the week to reoccur on
    pub day: RecurrenceRuleWeekdays,
    /// The week to reoccur on (1-5, where 5 represents the last week)
    pub n: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ByNWeekdayResponse {
    /// The day within the week to reoccur on
    pub day: RecurrenceRuleWeekdays,
    /// The week to reoccur on (1-5, where 5 represents the last week)
    pub n: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelFollowerResponse {
    pub channel_id: Snowflake,
    pub webhook_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelFollowerWebhookResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_channel: Option<WebhookSourceChannelResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_guild: Option<WebhookSourceGuildResponse>,
    pub r#type: WebhookTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelPermissionOverwriteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny: Option<i64>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ChannelPermissionOverwrites>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelPermissionOverwriteResponse {
    pub allow: String,
    pub deny: String,
    pub id: Snowflake,
    pub r#type: ChannelPermissionOverwrites,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelSelectComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_types: Option<Vec<ChannelTypes>>,
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<ChannelSelectDefaultValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelSelectComponentForModalRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_types: Option<Vec<ChannelTypes>>,
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<ChannelSelectDefaultValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelSelectComponentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_types: Option<Vec<ChannelTypes>>,
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<ChannelSelectDefaultValueResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    pub id: i64,
    pub max_values: i64,
    pub min_values: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelSelectDefaultValue {
    pub id: Snowflake,
    pub r#type: SnowflakeSelectDefaultValueTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelSelectDefaultValueResponse {
    pub id: Snowflake,
    pub r#type: SnowflakeSelectDefaultValueTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckboxComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckboxGroupComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    pub options: Vec<CheckboxGroupOptionForRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckboxGroupOptionForRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub label: String,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollapsibleComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub items: Vec<CollapsibleItemRequest>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CollapsibleComponentResponse {
    pub id: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CollapsibleItemRequest {
    pub components: Vec<CollapsibleItemRequestComponentsItemUnion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    pub label: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorPickerComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandPermissionResponse {
    pub id: Snowflake,
    pub permission: bool,
    pub r#type: ApplicationCommandPermissionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandPermissionsResponse {
    pub application_id: Snowflake,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub permissions: Vec<CommandPermissionResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ComponentEmojiForRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ComponentEmojiResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectedAccountGuildResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnectedAccountIntegrationResponse {
    pub account: AccountResponse,
    pub guild: ConnectedAccountGuildResponse,
    pub id: String,
    pub r#type: IntegrationTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnectedAccountResponse {
    pub friend_sync: bool,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrations: Option<Vec<ConnectedAccountIntegrationResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<bool>,
    pub show_activity: bool,
    pub two_way_link: bool,
    pub r#type: ConnectedAccountProviders,
    pub verified: bool,
    pub visibility: ConnectedAccountVisibility,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContainerComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<i64>,
    pub components: Vec<ContainerComponentForMessageRequestComponentsItemUnion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoiler: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContainerComponentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<i64>,
    pub components: Vec<ContainerComponentResponseComponentsItemUnion>,
    pub id: i64,
    pub spoiler: bool,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContentScanMetadataResponse {
    pub flags: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateEntitlementRequestData {
    /// ID of the guild or user to grant the entitlement to
    pub owner_id: Snowflake,
    /// 1 for a guild subscription, 2 for a user subscription
    pub owner_type: EntitlementOwnerTypes,
    /// ID of the SKU to grant the entitlement to
    pub sku_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateForumThreadRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_tags: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_archive_duration: Option<ThreadAutoArchiveDuration>,
    pub message: BaseCreateMessageCreateRequest,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateGroupDMInviteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateGuildChannelRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_tags: Option<Vec<Option<CreateOrUpdateThreadTagRequest>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_auto_archive_duration: Option<ThreadAutoArchiveDuration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_forum_layout: Option<ForumLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reaction_emoji: Option<UpdateDefaultReactionEmojiRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_sort_order: Option<ThreadSortOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tag_setting: Option<ThreadSearchTagSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thread_rate_limit_per_user: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_overwrites: Option<Vec<ChannelPermissionOverwriteRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc_region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ChannelTypes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_quality_mode: Option<VideoQualityModes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateGuildInviteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_ids: Option<StringOrSnowflakeList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_application_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_type: Option<InviteTargetTypes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user_id: Option<Snowflake>,
    /// The IDs of the users to target with this invite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user_ids: Option<StringOrSnowflakeList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temporary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateMessageInteractionCallbackRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<IncomingWebhookInteractionRequest>,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateMessageInteractionCallbackResponse {
    pub message: MessageResponse,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateOrUpdateThreadTagRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub moderated: Patch<bool>,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreatePrivateChannelRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_tokens: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nicks: Option<BTreeMap<String, Option<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateRoleRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<RoleColors>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoist: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mentionable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unicode_emoji: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateTextThreadWithMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_archive_duration: Option<ThreadAutoArchiveDuration>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateTextThreadWithoutMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_archive_duration: Option<ThreadAutoArchiveDuration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invitable: Option<bool>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ChannelTypes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreatedThreadResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_tags: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    pub flags: i64,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pin_timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<ThreadMemberResponse>,
    pub member_count: i64,
    pub message_count: i64,
    pub name: String,
    pub owner_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc_region: Option<String>,
    pub thread_metadata: ThreadMetadataResponse,
    pub total_message_sent: i64,
    pub r#type: ChannelTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_quality_mode: Option<VideoQualityModes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomClientThemeResponse {
    pub base_mix: i64,
    pub base_theme: MessageShareCustomUserThemeBaseTheme,
    pub colors: Vec<String>,
    pub gradient_angle: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomClientThemeShareRequest {
    pub base_mix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_theme: Option<MessageShareCustomUserThemeBaseTheme>,
    pub colors: Vec<String>,
    pub gradient_angle: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DefaultKeywordListTriggerMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_list: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets: Option<Vec<AutomodKeywordPresetType>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DefaultKeywordListTriggerMetadataResponse {
    pub allow_list: Vec<String>,
    pub presets: Vec<AutomodKeywordPresetType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DefaultKeywordListUpsertRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub event_type: AutomodEventType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    pub name: String,
    pub trigger_metadata: DefaultKeywordListTriggerMetadata,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DefaultKeywordListUpsertRequestPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<AutomodEventType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<DefaultKeywordListTriggerMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_type: Option<AutomodTriggerType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DefaultKeywordRuleResponse {
    pub actions: Vec<DefaultKeywordRuleResponseActionsItemUnion>,
    pub creator_id: Snowflake,
    pub enabled: bool,
    pub event_type: AutomodEventType,
    pub exempt_channels: Vec<Snowflake>,
    pub exempt_roles: Vec<Snowflake>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub trigger_metadata: DefaultKeywordListTriggerMetadataResponse,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DefaultReactionEmojiResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiscordIntegrationResponse {
    pub account: AccountResponse,
    pub application: IntegrationApplicationResponse,
    pub enabled: bool,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub scopes: Vec<OAuth2Scopes>,
    pub r#type: IntegrationTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbeddedActivityInstance {
    pub application_id: Snowflake,
    pub instance_id: String,
    pub launch_id: String,
    pub location: EmbeddedActivityInstanceLocationUnion,
    pub users: Vec<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EmojiResponse {
    pub animated: bool,
    pub available: bool,
    pub id: Snowflake,
    pub managed: bool,
    pub name: String,
    pub require_colons: bool,
    pub roles: Vec<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntitlementResponse {
    pub application_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed: Option<bool>,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fulfilled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fulfillment_status: Option<EntitlementTenantFulfillmentStatusResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gifter_user_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    pub sku_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<String>,
    pub r#type: EntitlementTypes,
    pub user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityMetadataExternal {
    pub location: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityMetadataExternalResponse {
    /// Location of the external event
    pub location: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityMetadataStageInstance {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityMetadataStageInstanceResponse {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityMetadataVoice {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityMetadataVoiceResponse {}

/// A single error, either for an API response or a specific field.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Error {
    /// Discord internal error code. See error code reference
    pub code: i64,
    /// Human-readable error message
    pub message: String,
}

/// Errors object returned by the Discord API
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ErrorResponse {
    /// Discord internal error code. See error code reference
    pub code: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<ErrorDetails>,
    /// Human-readable error message
    pub message: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExternalConnectionIntegrationResponse {
    pub account: AccountResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_emoticons: Option<bool>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_behavior: Option<IntegrationExpireBehaviorTypes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_grace_period: Option<IntegrationExpireGracePeriodTypes>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscriber_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syncing: Option<bool>,
    pub r#type: IntegrationTypes,
    pub user: UserResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExternalScheduledEventCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub entity_metadata: EntityMetadataExternal,
    pub entity_type: GuildScheduledEventEntityTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub name: String,
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    pub scheduled_start_time: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExternalScheduledEventPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_metadata: Option<EntityMetadataExternal>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub entity_type: Patch<GuildScheduledEventEntityTypes>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_level: Option<GuildScheduledEventPrivacyLevels>,
    /// Recurrence rule for the scheduled event
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub recurrence_rule: Patch<RecurrenceRule>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub scheduled_end_time: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub status: Patch<GuildScheduledEventStatuses>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExternalScheduledEventResponse {
    /// Channel ID in which the scheduled event will be hosted, or null if entity type is EXTERNAL
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    /// User that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<UserResponse>,
    /// ID of the user that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_id: Option<Snowflake>,
    /// Description of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// ID of the hosting entity associated with the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<Snowflake>,
    pub entity_metadata: EntityMetadataExternalResponse,
    /// Type of hosting entity associated with the scheduled event
    pub entity_type: GuildScheduledEventEntityTypes,
    /// ID of the guild the scheduled event belongs to
    pub guild_id: Snowflake,
    pub guild_scheduled_event_exceptions: Vec<GuildScheduledEventExceptionResponse>,
    /// ID of the scheduled event
    pub id: Snowflake,
    /// Cover image hash of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Name of the scheduled event
    pub name: String,
    /// Privacy level of the scheduled event
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event, or null if not recurring
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRuleResponse>,
    /// When the scheduled event will end, or null if no end time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    /// When the scheduled event will start
    pub scheduled_start_time: String,
    /// Status of the scheduled event
    pub status: GuildScheduledEventStatuses,
    /// Number of users subscribed to the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_rsvp: Option<ScheduledEventUserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileComponentForMessageRequest {
    pub file: UnfurledMediaRequestWithAttachmentReferenceRequired,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoiler: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileComponentResponse {
    pub file: UnfurledMediaResponse,
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    pub spoiler: bool,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileUploadComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_types: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlagToChannelAction {
    pub metadata: FlagToChannelActionMetadata,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlagToChannelActionMetadata {
    pub channel_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlagToChannelActionMetadataResponse {
    pub channel_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlagToChannelActionResponse {
    pub metadata: FlagToChannelActionMetadataResponse,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ForumTagResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    pub id: Snowflake,
    pub moderated: bool,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FriendInviteResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<InviteChannelResponse>,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friends_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inviter: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_contact: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<i64>,
    pub r#type: InviteTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GatewayBotResponse {
    pub session_start_limit: GatewayBotSessionStartLimitResponse,
    pub shards: i64,
    pub url: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GatewayBotSessionStartLimitResponse {
    pub max_concurrency: i64,
    pub remaining: i64,
    pub reset_after: i64,
    pub total: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GatewayResponse {
    pub url: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubAuthor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubCheckApp {
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubCheckPullRequest {
    pub number: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubCheckRun {
    pub check_suite: GithubCheckSuite,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details_url: Option<String>,
    pub html_url: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<GithubCheckRunOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<Vec<GithubCheckPullRequest>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubCheckRunOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubCheckSuite {
    pub app: GithubCheckApp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_branch: Option<String>,
    pub head_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<Vec<GithubCheckPullRequest>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubComment {
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_id: Option<String>,
    pub html_url: String,
    pub id: i64,
    pub user: GithubUser,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubCommit {
    pub author: GithubAuthor,
    pub id: String,
    pub message: String,
    pub url: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubDiscussion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_html_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub html_url: String,
    pub number: i64,
    pub title: String,
    pub user: GithubUser,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubIssue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub html_url: String,
    pub id: i64,
    pub number: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<Value>,
    pub title: String,
    pub user: GithubUser,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubRelease {
    pub author: GithubUser,
    pub html_url: String,
    pub id: i64,
    pub tag_name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubRepository {
    pub full_name: String,
    pub html_url: String,
    pub id: i64,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubReview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub html_url: String,
    pub state: String,
    pub user: GithubUser,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubUser {
    pub avatar_url: String,
    pub html_url: String,
    pub id: i64,
    pub login: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubWebhook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<GithubComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_run: Option<GithubCheckRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_suite: Option<GithubCheckSuite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<GithubComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits: Option<Vec<GithubCommit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discussion: Option<GithubDiscussion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forkee: Option<GithubRepository>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<GithubCommit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<GithubIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<GithubUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<GithubIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<GithubRelease>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<GithubRepository>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<GithubReview>,
    pub sender: GithubUser,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupDMInviteResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_member_count: Option<i64>,
    pub channel: InviteChannelResponse,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inviter: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<i64>,
    pub r#type: InviteTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildAuditLogResponse {
    pub application_commands: Vec<ApplicationCommandResponse>,
    pub audit_log_entries: Vec<AuditLogEntryResponse>,
    pub auto_moderation_rules: Vec<Option<GuildAuditLogResponseAutoModerationRulesItemUnion>>,
    pub guild_scheduled_events: Vec<GuildAuditLogResponseGuildScheduledEventsItemUnion>,
    pub integrations: Vec<GuildAuditLogResponseIntegrationsItemUnion>,
    pub threads: Vec<ThreadResponse>,
    pub users: Vec<UserResponse>,
    pub webhooks: Vec<GuildAuditLogResponseWebhooksItemUnion>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildBanResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub user: UserResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildChannelLocation {
    pub channel_id: Snowflake,
    pub guild_id: Snowflake,
    pub id: String,
    pub kind: EmbeddedActivityLocationKind,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildChannelResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_tags: Option<Vec<ForumTagResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_auto_archive_duration: Option<ThreadAutoArchiveDuration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_forum_layout: Option<ForumLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reaction_emoji: Option<DefaultReactionEmojiResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_sort_order: Option<ThreadSortOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tag_setting: Option<ThreadSearchTagSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thread_rate_limit_per_user: Option<i64>,
    pub flags: i64,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pin_timestamp: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_overwrites: Option<Vec<ChannelPermissionOverwriteResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<String>,
    pub position: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc_region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub r#type: ChannelTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_quality_mode: Option<VideoQualityModes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildHomeSettingsResponse {
    pub enabled: bool,
    pub guild_id: Snowflake,
    pub new_member_actions: Vec<NewMemberActionResponse>,
    pub resource_channels: Vec<ResourceChannelResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub welcome_message: Option<WelcomeMessageResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildIncidentActionsRequest {
    /// When direct messages will be enabled again
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dms_disabled_until: Option<String>,
    /// When invites will be enabled again
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invites_disabled_until: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildIncidentsDataResponse {
    /// When direct messages get enabled again
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dms_disabled_until: Option<String>,
    /// When invites get enabled again
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invites_disabled_until: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildIncomingWebhookResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    pub r#type: WebhookTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildInviteResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_member_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_presence_count: Option<i64>,
    pub channel: InviteChannelResponse,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    pub guild: InviteGuildResponse,
    pub guild_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_scheduled_event: Option<ScheduledEventResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inviter: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_contact: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_nickname_changeable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<InviteGuildRoleResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_application: Option<InviteApplicationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_type: Option<InviteTargetTypes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temporary: Option<bool>,
    pub r#type: InviteTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildJoinRequestResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actioned_by_user: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_status: Option<GuildJoinRequestApplicationStatus>,
    pub created_at: String,
    /// Applicant's responses on join request form
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_responses: Option<Vec<GuildJoinRequestResponseFormResponsesItemUnion>>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    /// Reason request was rejected. Only set when application_status is REJECTED
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
    pub user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildJoinRequestsListResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_join_requests: Option<Vec<GuildJoinRequestResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildMemberResponse {
    /// the member's guild avatar hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// data for the member's guild avatar decoration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decoration_data: Option<UserAvatarDecorationResponse>,
    /// the member's guild banner hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// data for the member's collectibles
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collectibles: Option<UserCollectiblesResponse>,
    /// when the user's timeout will expire and the user will be able to communicate in the guild again, null or a time in the past if the user is not timed out
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub communication_disabled_until: Option<String>,
    /// whether the user is deafened in voice channels
    pub deaf: bool,
    /// guild member flags represented as a bit set, defaults to 0
    pub flags: i64,
    /// when the user joined the guild
    pub joined_at: String,
    /// whether the user is muted in voice channels
    pub mute: bool,
    /// this user's guild nickname
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
    /// whether the user has not yet passed the guild's Membership Screening requirements
    pub pending: bool,
    /// when the user started boosting the guild
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_since: Option<String>,
    /// array of role object ids
    pub roles: Vec<Snowflake>,
    /// the user this guild member represents
    pub user: UserResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildOnboardingResponse {
    pub default_channel_ids: Vec<Snowflake>,
    pub enabled: bool,
    pub guild_id: Snowflake,
    pub mode: GuildOnboardingMode,
    pub prompts: Vec<OnboardingPromptResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub afk_channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub afk_timeout: Patch<AfkTimeouts>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub banner: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_message_notifications: Patch<UserNotificationSettings>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub discovery_splash: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub explicit_content_filter: Patch<GuildExplicitContentFilterTypes>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub features: Patch<Vec<Option<String>>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub home_header: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub icon: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub preferred_locale: Patch<AvailableLocalesEnum>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub premium_progress_bar_enabled: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub public_updates_channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub region: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub rules_channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub safety_alerts_channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub splash: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub system_channel_flags: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub system_channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub verification_level: Patch<VerificationLevels>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildPreviewResponse {
    pub approximate_member_count: i64,
    pub approximate_presence_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_splash: Option<String>,
    pub emojis: Vec<EmojiResponse>,
    pub features: Vec<GuildFeatures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splash: Option<String>,
    pub stickers: Vec<GuildStickerResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildProductPurchaseResponse {
    pub listing_id: Snowflake,
    pub product_name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildPruneResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pruned: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub afk_channel_id: Option<Snowflake>,
    pub afk_timeout: AfkTimeouts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    pub default_message_notifications: UserNotificationSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_splash: Option<String>,
    pub emojis: Vec<EmojiResponse>,
    pub explicit_content_filter: GuildExplicitContentFilterTypes,
    pub features: Vec<GuildFeatures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incidents_data: Option<GuildIncidentsDataResponse>,
    pub max_members: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_presences: Option<i64>,
    pub max_stage_video_channel_users: i64,
    pub max_video_channel_users: i64,
    pub mfa_level: GuildMFALevel,
    pub name: String,
    pub nsfw: bool,
    pub nsfw_level: GuildNSFWContentLevel,
    pub owner_id: Snowflake,
    pub preferred_locale: AvailableLocalesEnum,
    pub premium_progress_bar_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_progress_bar_enabled_user_updated_at: Option<String>,
    pub premium_subscription_count: i64,
    pub premium_tier: PremiumGuildTiers,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_updates_channel_id: Option<Snowflake>,
    pub region: String,
    pub roles: Vec<GuildRoleResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety_alerts_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splash: Option<String>,
    pub stickers: Vec<GuildStickerResponse>,
    pub system_channel_flags: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vanity_url_code: Option<String>,
    pub verification_level: VerificationLevels,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_channel_id: Option<Snowflake>,
    pub widget_enabled: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildRoleColorsResponse {
    pub primary_color: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tertiary_color: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildRoleResponse {
    pub color: i64,
    pub colors: GuildRoleColorsResponse,
    pub flags: i64,
    pub hoist: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub managed: bool,
    pub mentionable: bool,
    pub name: String,
    pub permissions: String,
    pub position: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<GuildRoleTagsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unicode_emoji: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildRoleTagsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_for_purchase: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_connections: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_subscriber: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_listing_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildScheduledEventExceptionCreateRequest {
    /// Whether this occurrence is canceled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_canceled: Option<bool>,
    /// The original start time of the occurrence to create an exception for
    pub original_scheduled_start_time: String,
    /// Overridden end time of this occurrence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    /// Overridden start time of this occurrence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start_time: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildScheduledEventExceptionPatchRequestPartial {
    /// Whether this occurrence is canceled
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub is_canceled: Patch<bool>,
    /// Overridden end time of this occurrence
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub scheduled_end_time: Patch<String>,
    /// Overridden start time of this occurrence
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub scheduled_start_time: Patch<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildScheduledEventExceptionResponse {
    /// ID of the event exception
    pub event_exception_id: Snowflake,
    /// ID of the scheduled event this exception belongs to
    pub event_id: Snowflake,
    /// Whether this occurrence is canceled
    pub is_canceled: bool,
    /// Overridden end time of this occurrence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    /// Overridden start time of this occurrence
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start_time: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildSearchResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_indexed: Option<i64>,
    pub doing_deep_historical_index: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<ThreadMemberResponse>>,
    pub messages: Vec<Vec<SearchMessageResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<Vec<ThreadResponse>>,
    pub total_results: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildStickerResponse {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_type: Option<StickerFormatTypes>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub tags: String,
    pub r#type: StickerTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildSubscriptionIntegrationResponse {
    pub account: AccountResponse,
    pub enabled: bool,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub r#type: IntegrationTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildTemplateChannelResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_tags: Option<Vec<GuildTemplateChannelTags>>,
    pub bitrate: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_auto_archive_duration: Option<ThreadAutoArchiveDuration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_forum_layout: Option<ForumLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reaction_emoji: Option<DefaultReactionEmojiResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_sort_order: Option<ThreadSortOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tag_setting: Option<ThreadSearchTagSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thread_rate_limit_per_user: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub nsfw: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    pub permission_overwrites: Vec<ChannelPermissionOverwriteResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    pub rate_limit_per_user: i64,
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub r#type: ChannelTypes,
    pub user_limit: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildTemplateChannelTags {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moderated: Option<bool>,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildTemplateResponse {
    pub code: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<UserResponse>,
    pub creator_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_dirty: Option<bool>,
    pub name: String,
    pub serialized_source_guild: GuildTemplateSnapshotResponse,
    pub source_guild_id: Snowflake,
    pub updated_at: String,
    pub usage_count: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildTemplateRoleColorsResponse {
    pub primary_color: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tertiary_color: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildTemplateRoleResponse {
    pub color: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<GuildTemplateRoleColorsResponse>,
    pub hoist: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: i64,
    pub mentionable: bool,
    pub name: String,
    pub permissions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unicode_emoji: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildTemplateSnapshotResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub afk_channel_id: Option<Snowflake>,
    pub afk_timeout: AfkTimeouts,
    pub channels: Vec<GuildTemplateChannelResponse>,
    pub default_message_notifications: UserNotificationSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub explicit_content_filter: GuildExplicitContentFilterTypes,
    pub name: String,
    pub preferred_locale: AvailableLocalesEnum,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub roles: Vec<GuildTemplateRoleResponse>,
    pub system_channel_flags: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_channel_id: Option<Snowflake>,
    pub verification_level: VerificationLevels,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildWelcomeChannel {
    pub channel_id: Snowflake,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildWelcomeScreenChannelResponse {
    pub channel_id: Snowflake,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuildWelcomeScreenResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub welcome_channels: Vec<GuildWelcomeScreenChannelResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuildWithCountsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub afk_channel_id: Option<Snowflake>,
    pub afk_timeout: AfkTimeouts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_member_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_presence_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    pub default_message_notifications: UserNotificationSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_splash: Option<String>,
    pub emojis: Vec<EmojiResponse>,
    pub explicit_content_filter: GuildExplicitContentFilterTypes,
    pub features: Vec<GuildFeatures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incidents_data: Option<GuildIncidentsDataResponse>,
    pub max_members: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_presences: Option<i64>,
    pub max_stage_video_channel_users: i64,
    pub max_video_channel_users: i64,
    pub mfa_level: GuildMFALevel,
    pub name: String,
    pub nsfw: bool,
    pub nsfw_level: GuildNSFWContentLevel,
    pub owner_id: Snowflake,
    pub preferred_locale: AvailableLocalesEnum,
    pub premium_progress_bar_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_progress_bar_enabled_user_updated_at: Option<String>,
    pub premium_subscription_count: i64,
    pub premium_tier: PremiumGuildTiers,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_updates_channel_id: Option<Snowflake>,
    pub region: String,
    pub roles: Vec<GuildRoleResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety_alerts_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splash: Option<String>,
    pub stickers: Vec<GuildStickerResponse>,
    pub system_channel_flags: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vanity_url_code: Option<String>,
    pub verification_level: VerificationLevels,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_channel_id: Option<Snowflake>,
    pub widget_enabled: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IncomingWebhookInteractionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_mentions: Option<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeds: Option<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollCreateRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IncomingWebhookRequestPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_mentions: Option<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_tags: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeds: Option<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollCreateRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IncomingWebhookUpdateForInteractionCallbackRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub allowed_mentions: Patch<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub attachments: Patch<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub components: Patch<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub content: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub embeds: Patch<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub flags: Patch<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IncomingWebhookUpdateRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub allowed_mentions: Patch<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub attachments: Patch<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub components: Patch<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub content: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub embeds: Patch<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub flags: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub poll: Patch<PollCreateRequest>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InnerErrors {
    /// The list of errors for this field
    pub _errors: Vec<Error>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IntegrationApplicationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conjure_project_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    pub description: String,
    pub flags: i64,
    pub flags_new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_sku_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationTypes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InteractionApplicationCommandAutocompleteCallbackIntegerData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<Option<ApplicationCommandOptionIntegerChoice>>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InteractionApplicationCommandAutocompleteCallbackNumberData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<Option<ApplicationCommandOptionNumberChoice>>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InteractionApplicationCommandAutocompleteCallbackStringData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<Option<ApplicationCommandOptionStringChoice>>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractionCallbackResponse {
    pub interaction: InteractionResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<InteractionCallbackResponseResourceUnion>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_message_ephemeral: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_message_loading: Option<bool>,
    pub r#type: InteractionTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InviteApplicationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_public: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_require_code_grant: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conjure_project_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_install_url: Option<String>,
    pub description: String,
    pub flags: i64,
    pub flags_new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_params: Option<ApplicationOAuth2InstallParamsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_types_config:
        Option<BTreeMap<String, ApplicationIntegrationTypeConfigurationResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_participants: Option<i64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_sku_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_policy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_origins: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_of_service_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationTypes>,
    pub verify_key: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InviteChannelRecipientResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    pub id: Snowflake,
    pub username: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InviteChannelResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipients: Option<Vec<InviteChannelRecipientResponse>>,
    pub r#type: ChannelTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InviteGuildResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub features: Vec<GuildFeatures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw_level: Option<GuildNSFWContentLevel>,
    pub premium_subscription_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vanity_url_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_level: Option<VerificationLevels>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InviteGuildRoleResponse {
    pub color: i64,
    pub colors: GuildRoleColorsResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<String>,
    pub position: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unicode_emoji: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeywordRuleResponse {
    pub actions: Vec<DefaultKeywordRuleResponseActionsItemUnion>,
    pub creator_id: Snowflake,
    pub enabled: bool,
    pub event_type: AutomodEventType,
    pub exempt_channels: Vec<Snowflake>,
    pub exempt_roles: Vec<Snowflake>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub trigger_metadata: KeywordTriggerMetadataResponse,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeywordTriggerMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_list: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyword_filter: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex_patterns: Option<Vec<String>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeywordTriggerMetadataResponse {
    pub allow_list: Vec<String>,
    pub keyword_filter: Vec<String>,
    pub regex_patterns: Vec<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeywordUpsertRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub event_type: AutomodEventType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<KeywordTriggerMetadata>,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeywordUpsertRequestPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<AutomodEventType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<KeywordTriggerMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_type: Option<AutomodTriggerType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LabelComponentForModalRequest {
    pub component: LabelComponentForModalRequestComponentUnion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub label: String,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaunchActivityInteractionCallbackRequest {
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaunchActivityInteractionCallbackResponse {
    pub activity_instance: ActivityInstanceCallbackResponse,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListApplicationEmojisResponse {
    pub items: Vec<EmojiResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListGuildSoundboardSoundsResponse {
    pub items: Vec<SoundboardSoundResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LobbyGuildInviteResponse {
    pub code: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LobbyMemberRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LobbyMemberResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_name: Option<String>,
    pub flags: i64,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LobbyMessageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    pub author: UserResponse,
    pub channel_id: Snowflake,
    pub content: String,
    pub flags: i64,
    pub id: Snowflake,
    pub lobby_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobby_member: Option<MessageLobbyMemberResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moderation_metadata: Option<BTreeMap<String, String>>,
    pub r#type: MessageType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LobbyResponse {
    pub application_id: Snowflake,
    pub flags: u32,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_channel: Option<GuildChannelResponse>,
    pub members: Vec<LobbyMemberResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_event_webhooks_url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MLSpamRuleResponse {
    pub actions: Vec<DefaultKeywordRuleResponseActionsItemUnion>,
    pub creator_id: Snowflake,
    pub enabled: bool,
    pub event_type: AutomodEventType,
    pub exempt_channels: Vec<Snowflake>,
    pub exempt_roles: Vec<Snowflake>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub trigger_metadata: MLSpamTriggerMetadataResponse,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MLSpamTriggerMetadata {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MLSpamTriggerMetadataResponse {}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MLSpamUpsertRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub event_type: AutomodEventType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<MLSpamTriggerMetadata>,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MLSpamUpsertRequestPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<AutomodEventType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<MLSpamTriggerMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_type: Option<AutomodTriggerType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaGalleryComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub items: Vec<MediaGalleryItemForMessageRequest>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaGalleryComponentResponse {
    pub id: i64,
    pub items: Vec<MediaGalleryItemResponse>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaGalleryItemForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub media: UnfurledMediaRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoiler: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaGalleryItemResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub media: UnfurledMediaResponse,
    pub spoiler: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MentionSpamRuleResponse {
    pub actions: Vec<DefaultKeywordRuleResponseActionsItemUnion>,
    pub creator_id: Snowflake,
    pub enabled: bool,
    pub event_type: AutomodEventType,
    pub exempt_channels: Vec<Snowflake>,
    pub exempt_roles: Vec<Snowflake>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub trigger_metadata: MentionSpamTriggerMetadataResponse,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionSpamTriggerMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_raid_protection_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_total_limit: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionSpamTriggerMetadataResponse {
    pub mention_raid_protection_enabled: bool,
    pub mention_total_limit: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MentionSpamUpsertRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub event_type: AutomodEventType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<MentionSpamTriggerMetadata>,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionSpamUpsertRequestPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<AutomodEventType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<MentionSpamTriggerMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_type: Option<AutomodTriggerType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MentionableSelectComponentForMessageRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values:
        Option<Vec<MentionableSelectComponentForMessageRequestDefaultValuesItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MentionableSelectComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values:
        Option<Vec<MentionableSelectComponentForMessageRequestDefaultValuesItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MentionableSelectComponentResponse {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<MentionableSelectComponentResponseDefaultValuesItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    pub id: i64,
    pub max_values: i64,
    pub min_values: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MenuActionItemComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ComponentEmojiForRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<MenuActionItemStyleTypes>,
    pub r#type: MessageComponentTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageActivityResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party_id: Option<String>,
    pub r#type: ActivityActionTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageAllowedMentionsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse: Option<Vec<Option<AllowedMentionTypes>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replied_user: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<Option<Snowflake>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users: Option<Vec<Option<Snowflake>>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageAttachmentRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_spoiler: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageAttachmentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<ApplicationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_participants: Option<Vec<UserResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral: Option<bool>,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<i64>,
    pub proxy_url: String,
    pub size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageCallResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_timestamp: Option<String>,
    pub participants: Vec<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageComponentInteractionMetadataResponse {
    pub authorizing_integration_owners: BTreeMap<String, Snowflake>,
    pub id: Snowflake,
    pub interacted_message_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_response_message_id: Option<Snowflake>,
    pub r#type: InteractionTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_mentions: Option<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeds: Option<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforce_nonce: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reference: Option<MessageReferenceRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<NonceValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollCreateRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_client_theme: Option<CustomClientThemeShareRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_ids: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEditRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub allowed_mentions: Patch<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub attachments: Patch<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub components: Patch<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub content: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub embeds: Patch<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub flags: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub sticker_ids: Patch<Vec<Snowflake>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedAudioResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedAuthorResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedFieldResponse {
    pub inline: bool,
    pub name: String,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedFooterResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_icon_url: Option<String>,
    pub text: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedImageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedProviderResponse {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<MessageEmbedAudioResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<MessageEmbedAuthorResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<ContainerComponentResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<MessageEmbedFieldResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<MessageEmbedFooterResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<MessageEmbedImageResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<MessageEmbedProviderResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<MessageEmbedImageResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<MessageEmbedVideoResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageEmbedVideoResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageInteractionResponse {
    pub id: Snowflake,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_localized: Option<String>,
    pub r#type: InteractionTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageLobbyMemberResponse {
    pub additional_name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageMentionChannelResponse {
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub r#type: ChannelTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageReactionCountDetailsResponse {
    pub burst: i64,
    pub normal: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageReactionEmojiResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageReactionResponse {
    pub burst_colors: Vec<String>,
    pub count: i64,
    pub count_details: MessageReactionCountDetailsResponse,
    pub emoji: MessageReactionEmojiResponse,
    pub me: bool,
    pub me_burst: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageReferenceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_if_not_exists: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub message_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<MessageReferenceType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageReferenceResponse {
    pub channel_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<Snowflake>,
    pub r#type: MessageReferenceType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<MessageActivityResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<BasicApplicationResponseWithBot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    pub attachments: Vec<MessageAttachmentResponse>,
    pub author: UserResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<MessageCallResponse>,
    pub channel_id: Snowflake,
    pub components: Vec<BasicMessageResponseComponentsItemUnion>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_timestamp: Option<String>,
    pub embeds: Vec<MessageEmbedResponse>,
    pub flags: i64,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction: Option<MessageInteractionResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_metadata: Option<BasicMessageResponseInteractionMetadataUnion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobby_member: Option<MessageLobbyMemberResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_channels: Option<Vec<MessageMentionChannelResponse>>,
    pub mention_everyone: bool,
    pub mention_roles: Vec<Snowflake>,
    pub mentions: Vec<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reference: Option<MessageReferenceResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_snapshots: Option<Vec<MessageSnapshotResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<NonceValue>,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_notification: Option<PurchaseNotificationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<MessageReactionResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referenced_message: Option<BasicMessageResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedObjectsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_subscription_data: Option<MessageRoleSubscriptionDataResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_client_theme: Option<CustomClientThemeResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_items: Option<Vec<MessageStickerItemResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stickers: Option<Vec<BasicMessageResponseStickersItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadResponse>,
    pub timestamp: String,
    pub tts: bool,
    pub r#type: MessageType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageRoleSubscriptionDataResponse {
    pub is_renewal: bool,
    pub role_subscription_listing_id: Snowflake,
    pub tier_name: String,
    pub total_months_subscribed: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageSnapshotResponse {
    pub message: MinimalContentMessageResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageStickerItemResponse {
    pub format_type: StickerFormatTypes,
    pub id: Snowflake,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MinimalContentMessageResponse {
    pub attachments: Vec<MessageAttachmentResponse>,
    pub components: Vec<BasicMessageResponseComponentsItemUnion>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_timestamp: Option<String>,
    pub embeds: Vec<MessageEmbedResponse>,
    pub flags: i64,
    pub mention_roles: Vec<Snowflake>,
    pub mentions: Vec<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_items: Option<Vec<MessageStickerItemResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stickers: Option<Vec<BasicMessageResponseStickersItemUnion>>,
    pub timestamp: String,
    pub r#type: MessageType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModalInteractionCallbackRequest {
    pub data: ModalInteractionCallbackRequestData,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModalInteractionCallbackRequestData {
    pub components: Vec<ModalInteractionCallbackRequestDataComponentsItemUnion>,
    pub custom_id: String,
    pub title: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModalSubmitInteractionMetadataResponse {
    pub authorizing_integration_owners: BTreeMap<String, Snowflake>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_response_message_id: Option<Snowflake>,
    pub triggering_interaction_metadata:
        ModalSubmitInteractionMetadataResponseTriggeringInteractionMetadataUnion,
    pub r#type: InteractionTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MultipleChoiceFormFieldResponse {
    /// Choices applicant can select from
    pub choices: Vec<String>,
    /// Optional helper text shown below label
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Type of form field
    pub field_type: GuildMemberVerificationFormFieldType,
    /// Label shown above field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether applicant must fill in field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// Index of choice selected by applicant
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MyGuildResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_member_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate_presence_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    pub features: Vec<GuildFeatures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
    pub owner: bool,
    pub permissions: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewMemberActionResponse {
    pub action_type: NewMemberActionType,
    pub channel_id: Snowflake,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<SettingsEmojiResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub title: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OAuth2GetAuthorizationResponse {
    pub application: ApplicationResponse,
    pub expires: String,
    pub scopes: Vec<OAuth2Scopes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OAuth2GetKeys {
    pub keys: Vec<OAuth2Key>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OAuth2GetOpenIDConnectUserInfoResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_username: Option<String>,
    pub sub: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OAuth2Key {
    pub alg: String,
    pub e: String,
    pub kid: String,
    pub kty: String,
    pub n: String,
    pub r#use: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OnboardingPromptOptionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_ids: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_animated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_ids: Option<Vec<Snowflake>>,
    pub title: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OnboardingPromptOptionResponse {
    pub channel_ids: Vec<Snowflake>,
    pub description: String,
    pub emoji: SettingsEmojiResponse,
    pub id: Snowflake,
    pub role_ids: Vec<Snowflake>,
    pub title: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OnboardingPromptResponse {
    pub id: Snowflake,
    pub in_onboarding: bool,
    pub options: Vec<OnboardingPromptOptionResponse>,
    pub required: bool,
    pub single_select: bool,
    pub title: String,
    pub r#type: OnboardingPromptType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverflowMenuComponentForMessageRequest {
    pub groups: Vec<OverflowMenuGroupRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OverflowMenuComponentResponse {
    pub id: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OverflowMenuGroupRequest {
    pub components: Vec<MenuActionItemComponentForMessageRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParagraphFormFieldResponse {
    /// Optional helper text shown below label
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Type of form field
    pub field_type: GuildMemberVerificationFormFieldType,
    /// Label shown above field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Placeholder text shown in empty input
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Whether applicant must fill in field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// Applicant's text response
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartialDiscordIntegrationResponse {
    pub account: AccountResponse,
    pub application_id: Snowflake,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub r#type: IntegrationTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartialExternalConnectionIntegrationResponse {
    pub account: AccountResponse,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub r#type: IntegrationTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartialGuildSubscriptionIntegrationResponse {
    pub account: AccountResponse,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub r#type: IntegrationTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionsResponse {
    /// The computed permissions, as a stringified bitfield
    pub permissions: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PinnedMessageResponse {
    pub message: MessageResponse,
    pub pinned_at: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PinnedMessagesResponse {
    pub has_more: bool,
    pub items: Vec<PinnedMessageResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollAnswerCreateRequest {
    /// The data of the answer
    pub poll_media: PollMediaCreateRequest,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollAnswerDetailsResponse {
    pub users: Vec<UserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollAnswerResponse {
    /// The ID of the answer
    pub answer_id: i64,
    /// The data of the answer
    pub poll_media: PollMediaResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollCreateRequest {
    /// Whether a user can select multiple answers
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_multiselect: Option<bool>,
    /// Each of the answers available in the poll, up to 10
    pub answers: Vec<PollAnswerCreateRequest>,
    /// Number of hours the poll should be open for, up to 32 days. Defaults to 24
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    /// The layout type of the poll. Defaults to... DEFAULT!
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_type: Option<PollLayoutTypes>,
    /// The question of the poll. Only `text` is supported.
    pub question: PollMedia,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollEmoji {
    /// Whether the emoji is animated
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animated: Option<bool>,
    /// The ID of the custom emoji
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    /// The name of the emoji, or the unicode emoji character
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollEmojiCreateRequest {
    /// Whether the emoji is animated
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animated: Option<bool>,
    /// The ID of the custom emoji
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    /// The name of the emoji, or the unicode emoji character
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollMedia {
    /// The emoji of the field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<PollEmoji>,
    /// The text of the field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollMediaCreateRequest {
    /// The emoji of the field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<PollEmojiCreateRequest>,
    /// The text of the field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollMediaResponse {
    /// The emoji of the field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<MessageReactionEmojiResponse>,
    /// The text of the field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PollResponse {
    /// Whether a user can select multiple answers
    pub allow_multiselect: bool,
    /// Each of the answers available in the poll
    pub answers: Vec<PollAnswerResponse>,
    /// The time when the poll ends
    pub expiry: String,
    /// The layout type of the poll
    pub layout_type: PollLayoutTypes,
    /// The question of the poll. Only `text` is supported.
    pub question: PollMediaResponse,
    /// The results of the poll
    pub results: PollResultsResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollResultsEntryResponse {
    /// The number of votes for this answer
    pub count: i64,
    /// The answer_id
    pub id: i64,
    /// Whether the current user voted for this answer
    pub me_voted: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PollResultsResponse {
    /// The counts for each answer
    pub answer_counts: Vec<PollResultsEntryResponse>,
    /// Whether the votes have been precisely counted
    pub is_finalized: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PongInteractionCallbackRequest {
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivateApplicationResponse {
    pub approximate_guild_count: i64,
    pub approximate_user_authorization_count: i64,
    pub approximate_user_install_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_public: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_require_code_grant: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conjure_project_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_install_url: Option<String>,
    pub description: String,
    pub eligible_oauth2_scopes: Vec<OAuth2Scopes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_webhooks_status: Option<ApplicationEventWebhooksStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_webhooks_types: Option<Vec<ActionTypes>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_webhooks_url: Option<String>,
    pub explicit_content_filter: ApplicationExplicitContentFilterTypes,
    pub flags: i64,
    pub flags_new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_params: Option<ApplicationOAuth2InstallParamsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_types_config:
        Option<BTreeMap<String, ApplicationIntegrationTypeConfigurationResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactions_endpoint_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_participants: Option<i64>,
    pub name: String,
    pub owner: UserResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_sku_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_policy_url: Option<String>,
    pub redirect_uris: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_connections_verification_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_origins: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<TeamResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_of_service_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<ApplicationTypes>,
    pub verify_key: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivateChannelLocation {
    pub channel_id: Snowflake,
    pub id: String,
    pub kind: EmbeddedActivityLocationKind,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivateChannelResponse {
    pub flags: i64,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pin_timestamp: Option<String>,
    pub recipients: Vec<UserResponse>,
    pub r#type: ChannelTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivateGroupChannelResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    pub flags: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pin_timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub owner_id: Snowflake,
    pub recipients: Vec<UserResponse>,
    pub r#type: ChannelTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrivateGuildMemberResponse {
    /// the member's guild avatar hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// data for the member's guild avatar decoration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decoration_data: Option<UserAvatarDecorationResponse>,
    /// the member's guild banner hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// data for the member's collectibles
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collectibles: Option<UserCollectiblesResponse>,
    /// when the user's timeout will expire and the user will be able to communicate in the guild again, null or a time in the past if the user is not timed out
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub communication_disabled_until: Option<String>,
    /// whether the user is deafened in voice channels
    pub deaf: bool,
    /// guild member flags represented as a bit set, defaults to 0
    pub flags: i64,
    /// when the user joined the guild
    pub joined_at: String,
    /// whether the user is muted in voice channels
    pub mute: bool,
    /// this user's guild nickname
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nick: Option<String>,
    /// whether the user has not yet passed the guild's Membership Screening requirements
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<String>,
    /// when the user started boosting the guild
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_since: Option<String>,
    /// array of role object ids
    pub roles: Vec<Snowflake>,
    /// the user this guild member represents
    pub user: UserResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProvisionalTokenResponse {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_s: Option<i64>,
    pub expires_in: i64,
    pub id_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    pub token_type: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PruneGuildRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_prune_count: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_roles: Option<StringOrSnowflakeList>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PurchaseNotificationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_product_purchase: Option<GuildProductPurchaseResponse>,
    pub r#type: PurchaseType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuarantineUserAction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<QuarantineUserActionMetadata>,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuarantineUserActionMetadata {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuarantineUserActionMetadataResponse {}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuarantineUserActionResponse {
    pub metadata: QuarantineUserActionMetadataResponse,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadioGroupComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub options: Vec<RadioGroupOptionForRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RadioGroupOptionForRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub label: String,
    pub value: String,
}

/// Ratelimit error object returned by the Discord API
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RatelimitedResponse {
    /// Discord internal error code. See error code reference
    pub code: i64,
    /// Whether you are being ratelimited by the global ratelimit or a per-endpoint ratelimit
    pub global: bool,
    /// Human-readable error message
    pub message: String,
    /// The number of seconds to wait before retrying your request
    pub retry_after: f64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecurrenceRule {
    /// Set of specific months to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_month: Option<Vec<RecurrenceRuleMonths>>,
    /// Set of specific dates within a month to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_month_day: Option<Vec<i64>>,
    /// List of specific days within a specific week to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_n_weekday: Option<Vec<ByNWeekday>>,
    /// Set of specific days within a week for the event to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_weekday: Option<Vec<RecurrenceRuleWeekdays>>,
    /// Set of days within a year to recur on (1-364)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_year_day: Option<Vec<i64>>,
    /// Total number of times the event is allowed to recur
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    /// Ending time of the recurrence interval
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// How often the event occurs
    pub frequency: RecurrenceRuleFrequencies,
    /// The spacing between events, defined by frequency
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<i64>,
    /// Starting time of the recurrence interval
    pub start: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecurrenceRuleResponse {
    /// Set of specific months to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_month: Option<Vec<RecurrenceRuleMonths>>,
    /// Set of specific dates within a month to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_month_day: Option<Vec<i64>>,
    /// List of specific days within a specific week to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_n_weekday: Option<Vec<ByNWeekdayResponse>>,
    /// Set of specific days within a week for the event to recur on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_weekday: Option<Vec<RecurrenceRuleWeekdays>>,
    /// Set of days within a year to recur on (1-364)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_year_day: Option<Vec<i64>>,
    /// Total number of times the event is allowed to recur
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    /// Ending time of the recurrence interval
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// How often the event occurs
    pub frequency: RecurrenceRuleFrequencies,
    /// The spacing between events, defined by frequency
    pub interval: i64,
    /// Starting time of the recurrence interval
    pub start: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResolvedObjectsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<BTreeMap<String, ResolvedObjectsResponseChannelsValueUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<BTreeMap<String, BasicGuildMemberResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<BTreeMap<String, GuildRoleResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users: Option<BTreeMap<String, UserResponse>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResourceChannelResponse {
    pub channel_id: Snowflake,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<SettingsEmojiResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub title: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<RichEmbedAudio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<RichEmbedAuthor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<RichEmbedField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<RichEmbedFooter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<RichEmbedImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<RichEmbedProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<RichEmbedThumbnail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<RichEmbedVideo>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedAudio {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedAuthor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedField {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<bool>,
    pub name: String,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedFooter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedImage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_animated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedProvider {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedThumbnail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_animated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RichEmbedVideo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_animated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoleColors {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tertiary_color: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleSelectComponentForMessageRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<RoleSelectDefaultValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleSelectComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<RoleSelectDefaultValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleSelectComponentResponse {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<RoleSelectDefaultValueResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    pub id: i64,
    pub max_values: i64,
    pub min_values: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleSelectDefaultValue {
    pub id: Snowflake,
    pub r#type: SnowflakeSelectDefaultValueTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleSelectDefaultValueResponse {
    pub id: Snowflake,
    pub r#type: SnowflakeSelectDefaultValueTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SDKMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_mentions: Option<MessageAllowedMentionsRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachmentRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<BaseCreateMessageCreateRequestComponentsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeds: Option<Vec<RichEmbed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforce_nonce: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reference: Option<MessageReferenceRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<NonceValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollCreateRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_client_theme: Option<CustomClientThemeShareRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_ids: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScheduledEventResponse {
    /// Channel ID in which the scheduled event will be hosted, or null if entity type is EXTERNAL
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    /// User that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<UserResponse>,
    /// ID of the user that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_id: Option<Snowflake>,
    /// Description of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// ID of the hosting entity associated with the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<Snowflake>,
    /// Type of hosting entity associated with the scheduled event
    pub entity_type: GuildScheduledEventEntityTypes,
    /// ID of the guild the scheduled event belongs to
    pub guild_id: Snowflake,
    pub guild_scheduled_event_exceptions: Vec<GuildScheduledEventExceptionResponse>,
    /// ID of the scheduled event
    pub id: Snowflake,
    /// Cover image hash of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Name of the scheduled event
    pub name: String,
    /// Privacy level of the scheduled event
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event, or null if not recurring
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRuleResponse>,
    /// When the scheduled event will end, or null if no end time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    /// When the scheduled event will start
    pub scheduled_start_time: String,
    /// Status of the scheduled event
    pub status: GuildScheduledEventStatuses,
    /// Number of users subscribed to the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_rsvp: Option<ScheduledEventUserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScheduledEventUserCountResponse {
    /// The number of users subscribed to the scheduled event
    pub guild_scheduled_event_count: i64,
    /// Map of exception IDs to user counts for each exception
    pub guild_scheduled_event_exception_counts: BTreeMap<String, i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScheduledEventUserResponse {
    /// ID of the scheduled event exception
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_scheduled_event_exception_id: Option<Snowflake>,
    /// ID of the scheduled event
    pub guild_scheduled_event_id: Snowflake,
    /// Guild member object for the RSVP user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<GuildMemberResponse>,
    /// User's RSVP status for the event
    pub response: GuildScheduledEventUserResponses,
    /// User object for the RSVP user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
    /// ID of the user
    pub user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchIndexNotReadyResponse {
    pub code: i64,
    pub documents_indexed: i64,
    pub message: String,
    pub retry_after: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchMessageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<MessageActivityResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<BasicApplicationResponseWithBot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<Snowflake>,
    pub attachments: Vec<MessageAttachmentResponse>,
    pub author: UserResponse,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_restriction_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<MessageCallResponse>,
    pub channel_id: Snowflake,
    pub components: Vec<BasicMessageResponseComponentsItemUnion>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_timestamp: Option<String>,
    pub embeds: Vec<MessageEmbedResponse>,
    pub flags: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_source_author_id: Option<Snowflake>,
    pub hit: bool,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction: Option<MessageInteractionResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_metadata: Option<BasicMessageResponseInteractionMetadataUnion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobby_member: Option<MessageLobbyMemberResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_channels: Option<Vec<MessageMentionChannelResponse>>,
    pub mention_everyone: bool,
    pub mention_roles: Vec<Snowflake>,
    pub mentions: Vec<UserResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_reference: Option<MessageReferenceResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_snapshots: Option<Vec<MessageSnapshotResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<NonceValue>,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_notification: Option<PurchaseNotificationResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<MessageReactionResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referenced_message: Option<BasicMessageResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedObjectsResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restriction_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_subscription_data: Option<MessageRoleSubscriptionDataResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_client_theme: Option<CustomClientThemeResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_author_restriction_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_items: Option<Vec<MessageStickerItemResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stickers: Option<Vec<BasicMessageResponseStickersItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadResponse>,
    pub timestamp: String,
    pub tts: bool,
    pub r#type: MessageType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SectionComponentForMessageRequest {
    pub accessory: SectionComponentForMessageRequestAccessoryUnion,
    pub components: Vec<TextDisplayComponentForMessageRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SectionComponentResponse {
    pub accessory: SectionComponentResponseAccessoryUnion,
    pub components: Vec<TextDisplayComponentResponse>,
    pub id: i64,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeparatorComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divider: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<MessageComponentSeparatorSpacingSize>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeparatorComponentResponse {
    pub divider: bool,
    pub id: i64,
    pub spacing: MessageComponentSeparatorSpacingSize,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsEmojiResponse {
    pub animated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackWebhook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<WebhookSlackEmbed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SocialLayerSKUPurchaseEligibilityCallbackData {
    pub eligible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ineligible_reason: Option<SKUIneligibilityReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ineligible_reason_description: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocialLayerSKUPurchaseEligibilityInteractionCallbackRequest {
    pub data: SocialLayerSKUPurchaseEligibilityCallbackData,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundboardCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    pub name: String,
    pub sound: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundboardPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub volume: Patch<f64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundboardSoundResponse {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    pub name: String,
    pub sound_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserResponse>,
    pub volume: f64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundboardSoundSendRequest {
    pub sound_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_guild_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageInstanceResponse {
    pub channel_id: Snowflake,
    pub discoverable_disabled: bool,
    pub guild_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_scheduled_event_id: Option<Snowflake>,
    pub id: Snowflake,
    pub privacy_level: StageInstancesPrivacyLevels,
    pub topic: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageScheduledEventCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_metadata: Option<EntityMetadataStageInstance>,
    pub entity_type: GuildScheduledEventEntityTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub name: String,
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    pub scheduled_start_time: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StageScheduledEventPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub entity_metadata: Patch<EntityMetadataStageInstance>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub entity_type: Patch<GuildScheduledEventEntityTypes>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_level: Option<GuildScheduledEventPrivacyLevels>,
    /// Recurrence rule for the scheduled event
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub recurrence_rule: Patch<RecurrenceRule>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub scheduled_end_time: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub status: Patch<GuildScheduledEventStatuses>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageScheduledEventResponse {
    /// Channel ID in which the scheduled event will be hosted, or null if entity type is EXTERNAL
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    /// User that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<UserResponse>,
    /// ID of the user that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_id: Option<Snowflake>,
    /// Description of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// ID of the hosting entity associated with the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_metadata: Option<EntityMetadataStageInstanceResponse>,
    /// Type of hosting entity associated with the scheduled event
    pub entity_type: GuildScheduledEventEntityTypes,
    /// ID of the guild the scheduled event belongs to
    pub guild_id: Snowflake,
    pub guild_scheduled_event_exceptions: Vec<GuildScheduledEventExceptionResponse>,
    /// ID of the scheduled event
    pub id: Snowflake,
    /// Cover image hash of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Name of the scheduled event
    pub name: String,
    /// Privacy level of the scheduled event
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event, or null if not recurring
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRuleResponse>,
    /// When the scheduled event will end, or null if no end time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    /// When the scheduled event will start
    pub scheduled_start_time: String,
    /// Status of the scheduled event
    pub status: GuildScheduledEventStatuses,
    /// Number of users subscribed to the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_rsvp: Option<ScheduledEventUserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StandardStickerResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_type: Option<StickerFormatTypes>,
    pub id: Snowflake,
    pub name: String,
    pub pack_id: Snowflake,
    pub sort_value: i64,
    pub tags: String,
    pub r#type: StickerTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StickerPackCollectionResponse {
    pub sticker_packs: Vec<StickerPackResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StickerPackResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner_asset_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_sticker_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub id: Snowflake,
    pub name: String,
    pub sku_id: Snowflake,
    pub stickers: Vec<StandardStickerResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StringSelectComponentForMessageRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    pub options: Vec<StringSelectOptionForRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StringSelectComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    pub options: Vec<StringSelectOptionForRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StringSelectComponentResponse {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    pub id: i64,
    pub max_values: i64,
    pub min_values: i64,
    pub options: Vec<StringSelectOptionResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StringSelectOptionForRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ComponentEmojiForRequest>,
    pub label: String,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StringSelectOptionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<ComponentEmojiResponse>,
    pub label: String,
    pub value: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionResponse {
    /// When the subscription was canceled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canceled_at: Option<String>,
    /// ISO3166-1 alpha-2 country code of the payment source used to purchase the subscription
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// End of the current subscription period
    pub current_period_end: String,
    /// Start of the current subscription period
    pub current_period_start: String,
    /// List of entitlements granted for this subscription
    pub entitlement_ids: Vec<Snowflake>,
    /// ID of the subscription
    pub id: Snowflake,
    /// List of SKUs that this user will be subscribed to at renewal
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal_sku_ids: Option<Vec<Snowflake>>,
    /// List of SKUs subscribed to
    pub sku_ids: Vec<Snowflake>,
    /// Current status of the subscription
    pub status: SubscriptionResponseStatusType,
    /// ID of the user who is subscribed
    pub user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetUsersJobStatusResponse {
    /// The timestamp when the job was successfully completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    /// The timestamp when the job was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// The error message if the job failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// The number of users processed so far.
    pub processed_users: u32,
    /// The status of the job processing the target users.
    pub status: TargetUsersJobStatusTypes,
    /// The total number of users in the provided list.
    pub total_users: u32,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamMemberResponse {
    pub membership_state: TeamMembershipStates,
    pub permissions: Vec<String>,
    pub role: TeamMemberRoles,
    pub team_id: Snowflake,
    pub user: UserResponse,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeamResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub members: Vec<TeamMemberResponse>,
    pub name: String,
    pub owner_user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TermsFormFieldResponse {
    /// Optional helper text shown below label
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Type of form field
    pub field_type: GuildMemberVerificationFormFieldType,
    /// Label shown above field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether applicant must fill in field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// Whether applicant accepted terms
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<bool>,
    /// Terms applicant must acknowledge
    pub values: Vec<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextDisplayComponentForMessageRequest {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextDisplayComponentForModalRequest {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextDisplayComponentResponse {
    pub content: String,
    pub id: i64,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextInputComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub style: TextInputStyleTypes,
    pub r#type: MessageComponentTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextInputComponentResponse {
    pub custom_id: String,
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub style: TextInputStyleTypes,
    pub r#type: MessageComponentTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextInputFormFieldResponse {
    /// Optional helper text shown below label
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Type of form field
    pub field_type: GuildMemberVerificationFormFieldType,
    /// Label shown above field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Placeholder text shown in empty input
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Whether applicant must fill in field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// Applicant's text response
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadMemberResponse {
    pub flags: i64,
    pub id: Snowflake,
    pub join_timestamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<GuildMemberResponse>,
    pub user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadMetadataResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_timestamp: Option<String>,
    pub archived: bool,
    pub auto_archive_duration: ThreadAutoArchiveDuration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invitable: Option<bool>,
    pub locked: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_tags: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    pub flags: i64,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pin_timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<ThreadMemberResponse>,
    pub member_count: i64,
    pub message_count: i64,
    pub name: String,
    pub owner_id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_user: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc_region: Option<String>,
    pub thread_metadata: ThreadMetadataResponse,
    pub total_message_sent: i64,
    pub r#type: ChannelTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_quality_mode: Option<VideoQualityModes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadSearchResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_messages: Option<Vec<MessageResponse>>,
    pub has_more: bool,
    pub members: Vec<ThreadMemberResponse>,
    pub threads: Vec<ThreadResponse>,
    pub total_results: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_messages: Option<Vec<MessageResponse>>,
    pub has_more: bool,
    pub members: Vec<ThreadMemberResponse>,
    pub threads: Vec<ThreadResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThumbnailComponentForMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub media: UnfurledMediaRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<ThumbnailComponentSizes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoiler: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThumbnailComponentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub id: i64,
    pub media: UnfurledMediaResponse,
    pub spoiler: bool,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TypingIndicatorResponse {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnbanUserFromGuildRequest {}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnfurledMediaRequest {
    pub url: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnfurledMediaRequestWithAttachmentReferenceRequired {
    pub url: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnfurledMediaResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_scan_metadata: Option<ContentScanMetadataResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateApplicationUserRoleConnectionRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub metadata: Patch<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub platform_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub platform_username: Patch<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateDMRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub name: Patch<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateDefaultReactionEmojiRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_name: Patch<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateGroupDMRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub icon: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub name: Patch<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateGuildChannelRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub available_tags: Patch<Vec<UpdateThreadTagRequest>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub bitrate: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_auto_archive_duration: Patch<ThreadAutoArchiveDuration>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_forum_layout: Patch<ForumLayout>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_reaction_emoji: Patch<UpdateDefaultReactionEmojiRequest>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_sort_order: Patch<ThreadSortOrder>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_tag_setting: Patch<ThreadSearchTagSetting>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_thread_rate_limit_per_user: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub flags: Patch<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub nsfw: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub parent_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub permission_overwrites: Patch<Vec<ChannelPermissionOverwriteRequest>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub position: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub rate_limit_per_user: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub rtc_region: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub topic: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub r#type: Patch<ChannelTypes>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub user_limit: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_quality_mode: Patch<VideoQualityModes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateGuildOnboardingRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub default_channel_ids: Patch<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub enabled: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub mode: Patch<GuildOnboardingMode>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub prompts: Patch<Vec<UpdateOnboardingPromptRequest>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateMessageInteractionCallbackRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub data: Patch<IncomingWebhookUpdateForInteractionCallbackRequestPartial>,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateMessageInteractionCallbackResponse {
    pub message: MessageResponse,
    pub r#type: InteractionCallbackTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateOnboardingPromptRequest {
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub in_onboarding: Patch<bool>,
    pub options: Vec<OnboardingPromptOptionRequest>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub required: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub single_select: Patch<bool>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub r#type: Patch<OnboardingPromptType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateRolePositionsRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub position: Patch<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateRoleRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub color: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub colors: Patch<RoleColors>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub hoist: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub icon: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub mentionable: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub permissions: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub unicode_emoji: Patch<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateSelfVoiceStateRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub request_to_speak_timestamp: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub suppress: Patch<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateThreadRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub applied_tags: Patch<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub archived: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub auto_archive_duration: Patch<ThreadAutoArchiveDuration>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub bitrate: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub flags: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub invitable: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub locked: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub rate_limit_per_user: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub rtc_region: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub user_limit: Patch<i64>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub video_quality_mode: Patch<VideoQualityModes>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateThreadTagRequest {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub emoji_name: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub moderated: Patch<bool>,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateVoiceStateRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub suppress: Patch<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserAvatarDecorationResponse {
    /// the avatar decoration hash
    pub asset: String,
    /// id of the avatar decoration's SKU
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserCollectiblesResponse {
    /// Object mapping of nameplate data
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nameplate: Option<UserNameplateResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserCommunicationDisabledAction {
    pub metadata: UserCommunicationDisabledActionMetadata,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserCommunicationDisabledActionMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserCommunicationDisabledActionMetadataResponse {
    pub duration_seconds: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserCommunicationDisabledActionResponse {
    pub metadata: UserCommunicationDisabledActionMetadataResponse,
    pub r#type: AutomodActionType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserGuildOnboardingResponse {
    pub default_channel_ids: Vec<Snowflake>,
    pub enabled: bool,
    pub guild_id: Snowflake,
    pub mode: GuildOnboardingMode,
    pub prompts: Vec<OnboardingPromptResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserNameplateResponse {
    /// Path to the nameplate asset
    pub asset: String,
    /// The label of this nameplate. Currently unused
    pub label: String,
    /// Background color of the nameplate
    pub palette: NameplatePalette,
    /// ID of the nameplate SKU
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku_id: Option<Snowflake>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserPIIResponse {
    /// the user's banner color encoded as an integer representation of hexadecimal color code
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<i64>,
    /// the user's avatar hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// data for the user's avatar decoration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decoration_data: Option<UserAvatarDecorationResponse>,
    /// the user's banner hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// whether the user belongs to an OAuth2 application
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<bool>,
    /// data for the user's collectibles
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collectibles: Option<UserCollectiblesResponse>,
    /// the user's Discord-tag
    pub discriminator: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// the flags on a user's account
    pub flags: i64,
    /// the user's display name, if it is set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_name: Option<String>,
    /// the user's id
    pub id: Snowflake,
    pub locale: AvailableLocalesEnum,
    pub mfa_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premium_type: Option<PremiumTypes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_guild: Option<UserPrimaryGuildResponse>,
    /// the public flags on a user's account
    pub public_flags: i64,
    /// whether the user is an Official Discord System user (part of the urgent message system)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<bool>,
    /// the user's username, not unique across the platform
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserPrimaryGuildResponse {
    /// the server tag badge hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// whether the user is displaying the primary guild's server tag
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_enabled: Option<bool>,
    /// the id of the user's primary guild
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_guild_id: Option<Snowflake>,
    /// the text of the user's server tag, limited to 4 characters
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserProfileMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_list: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyword_filter: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex_patterns: Option<Vec<String>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserProfileMetadataResponse {
    pub allow_list: Vec<String>,
    pub keyword_filter: Vec<String>,
    pub regex_patterns: Vec<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserProfileRuleResponse {
    pub actions: Vec<DefaultKeywordRuleResponseActionsItemUnion>,
    pub creator_id: Snowflake,
    pub enabled: bool,
    pub event_type: AutomodEventType,
    pub exempt_channels: Vec<Snowflake>,
    pub exempt_roles: Vec<Snowflake>,
    pub guild_id: Snowflake,
    pub id: Snowflake,
    pub name: String,
    pub trigger_metadata: UserProfileMetadataResponse,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserProfileUpsertRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub event_type: AutomodEventType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    pub name: String,
    pub trigger_metadata: UserProfileMetadata,
    pub trigger_type: AutomodTriggerType,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserProfileUpsertRequestPartial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<DefaultKeywordListUpsertRequestActionsItemUnion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<AutomodEventType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_channels: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exempt_roles: Option<Vec<Snowflake>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_metadata: Option<UserProfileMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_type: Option<AutomodTriggerType>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserResponse {
    /// the user's banner color encoded as an integer representation of hexadecimal color code
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<i64>,
    /// the user's avatar hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// data for the user's avatar decoration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decoration_data: Option<UserAvatarDecorationResponse>,
    /// the user's banner hash
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// whether the user belongs to an OAuth2 application
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<bool>,
    /// data for the user's collectibles
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collectibles: Option<UserCollectiblesResponse>,
    /// the user's Discord-tag
    pub discriminator: String,
    /// the flags on a user's account
    pub flags: i64,
    /// the user's display name, if it is set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_name: Option<String>,
    /// the user's id
    pub id: Snowflake,
    /// the user's primary guild
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_guild: Option<UserPrimaryGuildResponse>,
    /// the public flags on a user's account
    pub public_flags: i64,
    /// whether the user is an Official Discord System user (part of the urgent message system)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<bool>,
    /// the user's username, not unique across the platform
    pub username: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserSelectComponentForMessageRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<UserSelectDefaultValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserSelectComponentForModalRequest {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<UserSelectDefaultValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_values: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserSelectComponentResponse {
    pub custom_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_values: Option<Vec<UserSelectDefaultValueResponse>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    pub id: i64,
    pub max_values: i64,
    pub min_values: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub r#type: MessageComponentTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserSelectDefaultValue {
    pub id: Snowflake,
    pub r#type: SnowflakeSelectDefaultValueTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserSelectDefaultValueResponse {
    pub id: Snowflake,
    pub r#type: SnowflakeSelectDefaultValueTypes,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VanityURLErrorResponse {
    pub code: i64,
    pub message: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VanityURLResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<VanityURLErrorResponse>,
    pub uses: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VoiceRegionResponse {
    pub custom: bool,
    pub deprecated: bool,
    pub id: String,
    pub name: String,
    pub optimal: bool,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceScheduledEventCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_metadata: Option<EntityMetadataVoice>,
    pub entity_type: GuildScheduledEventEntityTypes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub name: String,
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    pub scheduled_start_time: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VoiceScheduledEventPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub channel_id: Patch<Snowflake>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub entity_metadata: Patch<EntityMetadataVoice>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub entity_type: Patch<GuildScheduledEventEntityTypes>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub image: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_level: Option<GuildScheduledEventPrivacyLevels>,
    /// Recurrence rule for the scheduled event
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub recurrence_rule: Patch<RecurrenceRule>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub scheduled_end_time: Patch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub status: Patch<GuildScheduledEventStatuses>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceScheduledEventResponse {
    /// Channel ID in which the scheduled event will be hosted, or null if entity type is EXTERNAL
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    /// User that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<UserResponse>,
    /// ID of the user that created the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_id: Option<Snowflake>,
    /// Description of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// ID of the hosting entity associated with the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_metadata: Option<EntityMetadataVoiceResponse>,
    /// Type of hosting entity associated with the scheduled event
    pub entity_type: GuildScheduledEventEntityTypes,
    /// ID of the guild the scheduled event belongs to
    pub guild_id: Snowflake,
    pub guild_scheduled_event_exceptions: Vec<GuildScheduledEventExceptionResponse>,
    /// ID of the scheduled event
    pub id: Snowflake,
    /// Cover image hash of the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Name of the scheduled event
    pub name: String,
    /// Privacy level of the scheduled event
    pub privacy_level: GuildScheduledEventPrivacyLevels,
    /// Recurrence rule for the scheduled event, or null if not recurring
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence_rule: Option<RecurrenceRuleResponse>,
    /// When the scheduled event will end, or null if no end time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end_time: Option<String>,
    /// When the scheduled event will start
    pub scheduled_start_time: String,
    /// Status of the scheduled event
    pub status: GuildScheduledEventStatuses,
    /// Number of users subscribed to the scheduled event
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_rsvp: Option<ScheduledEventUserResponse>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VoiceStateResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    pub deaf: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<GuildMemberResponse>,
    pub mute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_to_speak_timestamp: Option<String>,
    pub self_deaf: bool,
    pub self_mute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_stream: Option<bool>,
    pub self_video: bool,
    pub session_id: String,
    pub suppress: bool,
    pub user_id: Snowflake,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WebhookSlackEmbed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<WebhookSlackEmbedField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer_icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pretext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<i64>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WebhookSlackEmbedField {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WebhookSourceChannelResponse {
    pub id: Snowflake,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WebhookSourceGuildResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub id: Snowflake,
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WelcomeMessageResponse {
    pub author_ids: Vec<Snowflake>,
    pub message: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WelcomeScreenPatchRequestPartial {
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub description: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub enabled: Patch<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
    pub welcome_channels: Patch<Vec<GuildWelcomeChannel>>,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidgetActivity {
    pub name: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidgetChannel {
    pub id: Snowflake,
    pub name: String,
    pub position: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetMember {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<WidgetActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Value>,
    pub avatar_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deaf: Option<bool>,
    pub discriminator: WidgetUserDiscriminator,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_deaf: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_mute: Option<bool>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppress: Option<bool>,
    pub username: String,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidgetResponse {
    pub channels: Vec<WidgetChannel>,
    pub id: Snowflake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instant_invite: Option<String>,
    pub members: Vec<WidgetMember>,
    pub name: String,
    pub presence_count: i64,
}

/// Discord API v10 schema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidgetSettingsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Snowflake>,
    pub enabled: bool,
}

/// Union type generated for `ActionRowComponentForMessageRequest.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ActionRowComponentForMessageRequestComponentsItemUnion {
    Button(ButtonComponentForMessageRequest),
    ChannelSelect(ChannelSelectComponentForMessageRequest),
    MentionableSelect(MentionableSelectComponentForMessageRequest),
    OverflowMenu(OverflowMenuComponentForMessageRequest),
    RoleSelect(RoleSelectComponentForMessageRequest),
    StringSelect(StringSelectComponentForMessageRequest),
    UserSelect(UserSelectComponentForMessageRequest),
    Unknown(Value),
}

impl Serialize for ActionRowComponentForMessageRequestComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Button(v) => v.serialize(serializer),
            Self::ChannelSelect(v) => v.serialize(serializer),
            Self::MentionableSelect(v) => v.serialize(serializer),
            Self::OverflowMenu(v) => v.serialize(serializer),
            Self::RoleSelect(v) => v.serialize(serializer),
            Self::StringSelect(v) => v.serialize(serializer),
            Self::UserSelect(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ActionRowComponentForMessageRequestComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(2) => from_value::<ButtonComponentForMessageRequest>(raw)
                .map(Self::Button)
                .map_err(de::Error::custom),
            Some(8) => from_value::<ChannelSelectComponentForMessageRequest>(raw)
                .map(Self::ChannelSelect)
                .map_err(de::Error::custom),
            Some(7) => from_value::<MentionableSelectComponentForMessageRequest>(raw)
                .map(Self::MentionableSelect)
                .map_err(de::Error::custom),
            Some(25) => from_value::<OverflowMenuComponentForMessageRequest>(raw)
                .map(Self::OverflowMenu)
                .map_err(de::Error::custom),
            Some(6) => from_value::<RoleSelectComponentForMessageRequest>(raw)
                .map(Self::RoleSelect)
                .map_err(de::Error::custom),
            Some(3) => from_value::<StringSelectComponentForMessageRequest>(raw)
                .map(Self::StringSelect)
                .map_err(de::Error::custom),
            Some(5) => from_value::<UserSelectComponentForMessageRequest>(raw)
                .map(Self::UserSelect)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ActionRowComponentResponse.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ActionRowComponentResponseComponentsItemUnion {
    Button(ButtonComponentResponse),
    ChannelSelect(ChannelSelectComponentResponse),
    MentionableSelect(MentionableSelectComponentResponse),
    OverflowMenu(OverflowMenuComponentResponse),
    RoleSelect(RoleSelectComponentResponse),
    StringSelect(StringSelectComponentResponse),
    TextInput(TextInputComponentResponse),
    UserSelect(UserSelectComponentResponse),
    Unknown(Value),
}

impl Serialize for ActionRowComponentResponseComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Button(v) => v.serialize(serializer),
            Self::ChannelSelect(v) => v.serialize(serializer),
            Self::MentionableSelect(v) => v.serialize(serializer),
            Self::OverflowMenu(v) => v.serialize(serializer),
            Self::RoleSelect(v) => v.serialize(serializer),
            Self::StringSelect(v) => v.serialize(serializer),
            Self::TextInput(v) => v.serialize(serializer),
            Self::UserSelect(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ActionRowComponentResponseComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<ButtonComponentResponse>(raw.clone()) {
            return Ok(Self::Button(v));
        }
        if let Ok(v) = from_value::<ChannelSelectComponentResponse>(raw.clone()) {
            return Ok(Self::ChannelSelect(v));
        }
        if let Ok(v) = from_value::<MentionableSelectComponentResponse>(raw.clone()) {
            return Ok(Self::MentionableSelect(v));
        }
        if let Ok(v) = from_value::<OverflowMenuComponentResponse>(raw.clone()) {
            return Ok(Self::OverflowMenu(v));
        }
        if let Ok(v) = from_value::<RoleSelectComponentResponse>(raw.clone()) {
            return Ok(Self::RoleSelect(v));
        }
        if let Ok(v) = from_value::<StringSelectComponentResponse>(raw.clone()) {
            return Ok(Self::StringSelect(v));
        }
        if let Ok(v) = from_value::<TextInputComponentResponse>(raw.clone()) {
            return Ok(Self::TextInput(v));
        }
        if let Ok(v) = from_value::<UserSelectComponentResponse>(raw.clone()) {
            return Ok(Self::UserSelect(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `AddGroupDmUser.response`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum AddGroupDmUserResponseUnion {
    PrivateChannel(PrivateChannelResponse),
    PrivateGroupChannel(PrivateGroupChannelResponse),
    Unknown(Value),
}

impl Serialize for AddGroupDmUserResponseUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::PrivateChannel(v) => v.serialize(serializer),
            Self::PrivateGroupChannel(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for AddGroupDmUserResponseUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<PrivateChannelResponse>(raw)
                .map(Self::PrivateChannel)
                .map_err(de::Error::custom),
            Some(3) => from_value::<PrivateGroupChannelResponse>(raw)
                .map(Self::PrivateGroupChannel)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ApplicationCommandAutocompleteCallbackRequest.data`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ApplicationCommandAutocompleteCallbackRequestDataUnion {
    InteractionApplicationCommandAutocompleteCallbackIntegerData(
        InteractionApplicationCommandAutocompleteCallbackIntegerData,
    ),
    InteractionApplicationCommandAutocompleteCallbackNumberData(
        InteractionApplicationCommandAutocompleteCallbackNumberData,
    ),
    InteractionApplicationCommandAutocompleteCallbackStringData(
        InteractionApplicationCommandAutocompleteCallbackStringData,
    ),
    Unknown(Value),
}

impl Serialize for ApplicationCommandAutocompleteCallbackRequestDataUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::InteractionApplicationCommandAutocompleteCallbackIntegerData(v) => {
                v.serialize(serializer)
            }
            Self::InteractionApplicationCommandAutocompleteCallbackNumberData(v) => {
                v.serialize(serializer)
            }
            Self::InteractionApplicationCommandAutocompleteCallbackStringData(v) => {
                v.serialize(serializer)
            }
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandAutocompleteCallbackRequestDataUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) =
            from_value::<InteractionApplicationCommandAutocompleteCallbackIntegerData>(raw.clone())
        {
            return Ok(Self::InteractionApplicationCommandAutocompleteCallbackIntegerData(v));
        }
        if let Ok(v) =
            from_value::<InteractionApplicationCommandAutocompleteCallbackNumberData>(raw.clone())
        {
            return Ok(Self::InteractionApplicationCommandAutocompleteCallbackNumberData(v));
        }
        if let Ok(v) =
            from_value::<InteractionApplicationCommandAutocompleteCallbackStringData>(raw.clone())
        {
            return Ok(Self::InteractionApplicationCommandAutocompleteCallbackStringData(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `ApplicationCommandCreateRequest.options_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ApplicationCommandCreateRequestOptionsItemUnion {
    ApplicationCommandAttachmentOption(ApplicationCommandAttachmentOption),
    ApplicationCommandBooleanOption(ApplicationCommandBooleanOption),
    ApplicationCommandChannelOption(ApplicationCommandChannelOption),
    ApplicationCommandIntegerOption(ApplicationCommandIntegerOption),
    ApplicationCommandMentionableOption(ApplicationCommandMentionableOption),
    ApplicationCommandNumberOption(ApplicationCommandNumberOption),
    ApplicationCommandRoleOption(ApplicationCommandRoleOption),
    ApplicationCommandStringOption(ApplicationCommandStringOption),
    ApplicationCommandSubcommandGroupOption(ApplicationCommandSubcommandGroupOption),
    ApplicationCommandSubcommandOption(ApplicationCommandSubcommandOption),
    ApplicationCommandUserOption(ApplicationCommandUserOption),
    Unknown(Value),
}

impl Serialize for ApplicationCommandCreateRequestOptionsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandAttachmentOption(v) => v.serialize(serializer),
            Self::ApplicationCommandBooleanOption(v) => v.serialize(serializer),
            Self::ApplicationCommandChannelOption(v) => v.serialize(serializer),
            Self::ApplicationCommandIntegerOption(v) => v.serialize(serializer),
            Self::ApplicationCommandMentionableOption(v) => v.serialize(serializer),
            Self::ApplicationCommandNumberOption(v) => v.serialize(serializer),
            Self::ApplicationCommandRoleOption(v) => v.serialize(serializer),
            Self::ApplicationCommandStringOption(v) => v.serialize(serializer),
            Self::ApplicationCommandSubcommandGroupOption(v) => v.serialize(serializer),
            Self::ApplicationCommandSubcommandOption(v) => v.serialize(serializer),
            Self::ApplicationCommandUserOption(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandCreateRequestOptionsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(11) => from_value::<ApplicationCommandAttachmentOption>(raw)
                .map(Self::ApplicationCommandAttachmentOption)
                .map_err(de::Error::custom),
            Some(5) => from_value::<ApplicationCommandBooleanOption>(raw)
                .map(Self::ApplicationCommandBooleanOption)
                .map_err(de::Error::custom),
            Some(7) => from_value::<ApplicationCommandChannelOption>(raw)
                .map(Self::ApplicationCommandChannelOption)
                .map_err(de::Error::custom),
            Some(4) => from_value::<ApplicationCommandIntegerOption>(raw)
                .map(Self::ApplicationCommandIntegerOption)
                .map_err(de::Error::custom),
            Some(9) => from_value::<ApplicationCommandMentionableOption>(raw)
                .map(Self::ApplicationCommandMentionableOption)
                .map_err(de::Error::custom),
            Some(10) => from_value::<ApplicationCommandNumberOption>(raw)
                .map(Self::ApplicationCommandNumberOption)
                .map_err(de::Error::custom),
            Some(8) => from_value::<ApplicationCommandRoleOption>(raw)
                .map(Self::ApplicationCommandRoleOption)
                .map_err(de::Error::custom),
            Some(3) => from_value::<ApplicationCommandStringOption>(raw)
                .map(Self::ApplicationCommandStringOption)
                .map_err(de::Error::custom),
            Some(2) => from_value::<ApplicationCommandSubcommandGroupOption>(raw)
                .map(Self::ApplicationCommandSubcommandGroupOption)
                .map_err(de::Error::custom),
            Some(1) => from_value::<ApplicationCommandSubcommandOption>(raw)
                .map(Self::ApplicationCommandSubcommandOption)
                .map_err(de::Error::custom),
            Some(6) => from_value::<ApplicationCommandUserOption>(raw)
                .map(Self::ApplicationCommandUserOption)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ApplicationCommandResponse.options_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ApplicationCommandResponseOptionsItemUnion {
    ApplicationCommandAttachmentOption(ApplicationCommandAttachmentOptionResponse),
    ApplicationCommandBooleanOption(ApplicationCommandBooleanOptionResponse),
    ApplicationCommandChannelOption(ApplicationCommandChannelOptionResponse),
    ApplicationCommandIntegerOption(ApplicationCommandIntegerOptionResponse),
    ApplicationCommandMentionableOption(ApplicationCommandMentionableOptionResponse),
    ApplicationCommandNumberOption(ApplicationCommandNumberOptionResponse),
    ApplicationCommandRoleOption(ApplicationCommandRoleOptionResponse),
    ApplicationCommandStringOption(ApplicationCommandStringOptionResponse),
    ApplicationCommandSubcommandGroupOption(ApplicationCommandSubcommandGroupOptionResponse),
    ApplicationCommandSubcommandOption(ApplicationCommandSubcommandOptionResponse),
    ApplicationCommandUserOption(ApplicationCommandUserOptionResponse),
    Unknown(Value),
}

impl Serialize for ApplicationCommandResponseOptionsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandAttachmentOption(v) => v.serialize(serializer),
            Self::ApplicationCommandBooleanOption(v) => v.serialize(serializer),
            Self::ApplicationCommandChannelOption(v) => v.serialize(serializer),
            Self::ApplicationCommandIntegerOption(v) => v.serialize(serializer),
            Self::ApplicationCommandMentionableOption(v) => v.serialize(serializer),
            Self::ApplicationCommandNumberOption(v) => v.serialize(serializer),
            Self::ApplicationCommandRoleOption(v) => v.serialize(serializer),
            Self::ApplicationCommandStringOption(v) => v.serialize(serializer),
            Self::ApplicationCommandSubcommandGroupOption(v) => v.serialize(serializer),
            Self::ApplicationCommandSubcommandOption(v) => v.serialize(serializer),
            Self::ApplicationCommandUserOption(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandResponseOptionsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(11) => from_value::<ApplicationCommandAttachmentOptionResponse>(raw)
                .map(Self::ApplicationCommandAttachmentOption)
                .map_err(de::Error::custom),
            Some(5) => from_value::<ApplicationCommandBooleanOptionResponse>(raw)
                .map(Self::ApplicationCommandBooleanOption)
                .map_err(de::Error::custom),
            Some(7) => from_value::<ApplicationCommandChannelOptionResponse>(raw)
                .map(Self::ApplicationCommandChannelOption)
                .map_err(de::Error::custom),
            Some(4) => from_value::<ApplicationCommandIntegerOptionResponse>(raw)
                .map(Self::ApplicationCommandIntegerOption)
                .map_err(de::Error::custom),
            Some(9) => from_value::<ApplicationCommandMentionableOptionResponse>(raw)
                .map(Self::ApplicationCommandMentionableOption)
                .map_err(de::Error::custom),
            Some(10) => from_value::<ApplicationCommandNumberOptionResponse>(raw)
                .map(Self::ApplicationCommandNumberOption)
                .map_err(de::Error::custom),
            Some(8) => from_value::<ApplicationCommandRoleOptionResponse>(raw)
                .map(Self::ApplicationCommandRoleOption)
                .map_err(de::Error::custom),
            Some(3) => from_value::<ApplicationCommandStringOptionResponse>(raw)
                .map(Self::ApplicationCommandStringOption)
                .map_err(de::Error::custom),
            Some(2) => from_value::<ApplicationCommandSubcommandGroupOptionResponse>(raw)
                .map(Self::ApplicationCommandSubcommandGroupOption)
                .map_err(de::Error::custom),
            Some(1) => from_value::<ApplicationCommandSubcommandOptionResponse>(raw)
                .map(Self::ApplicationCommandSubcommandOption)
                .map_err(de::Error::custom),
            Some(6) => from_value::<ApplicationCommandUserOptionResponse>(raw)
                .map(Self::ApplicationCommandUserOption)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ApplicationCommandSubcommandOption.options_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ApplicationCommandSubcommandOptionOptionsItemUnion {
    ApplicationCommandAttachmentOption(ApplicationCommandAttachmentOption),
    ApplicationCommandBooleanOption(ApplicationCommandBooleanOption),
    ApplicationCommandChannelOption(ApplicationCommandChannelOption),
    ApplicationCommandIntegerOption(ApplicationCommandIntegerOption),
    ApplicationCommandMentionableOption(ApplicationCommandMentionableOption),
    ApplicationCommandNumberOption(ApplicationCommandNumberOption),
    ApplicationCommandRoleOption(ApplicationCommandRoleOption),
    ApplicationCommandStringOption(ApplicationCommandStringOption),
    ApplicationCommandUserOption(ApplicationCommandUserOption),
    Unknown(Value),
}

impl Serialize for ApplicationCommandSubcommandOptionOptionsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandAttachmentOption(v) => v.serialize(serializer),
            Self::ApplicationCommandBooleanOption(v) => v.serialize(serializer),
            Self::ApplicationCommandChannelOption(v) => v.serialize(serializer),
            Self::ApplicationCommandIntegerOption(v) => v.serialize(serializer),
            Self::ApplicationCommandMentionableOption(v) => v.serialize(serializer),
            Self::ApplicationCommandNumberOption(v) => v.serialize(serializer),
            Self::ApplicationCommandRoleOption(v) => v.serialize(serializer),
            Self::ApplicationCommandStringOption(v) => v.serialize(serializer),
            Self::ApplicationCommandUserOption(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandSubcommandOptionOptionsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(11) => from_value::<ApplicationCommandAttachmentOption>(raw)
                .map(Self::ApplicationCommandAttachmentOption)
                .map_err(de::Error::custom),
            Some(5) => from_value::<ApplicationCommandBooleanOption>(raw)
                .map(Self::ApplicationCommandBooleanOption)
                .map_err(de::Error::custom),
            Some(7) => from_value::<ApplicationCommandChannelOption>(raw)
                .map(Self::ApplicationCommandChannelOption)
                .map_err(de::Error::custom),
            Some(4) => from_value::<ApplicationCommandIntegerOption>(raw)
                .map(Self::ApplicationCommandIntegerOption)
                .map_err(de::Error::custom),
            Some(9) => from_value::<ApplicationCommandMentionableOption>(raw)
                .map(Self::ApplicationCommandMentionableOption)
                .map_err(de::Error::custom),
            Some(10) => from_value::<ApplicationCommandNumberOption>(raw)
                .map(Self::ApplicationCommandNumberOption)
                .map_err(de::Error::custom),
            Some(8) => from_value::<ApplicationCommandRoleOption>(raw)
                .map(Self::ApplicationCommandRoleOption)
                .map_err(de::Error::custom),
            Some(3) => from_value::<ApplicationCommandStringOption>(raw)
                .map(Self::ApplicationCommandStringOption)
                .map_err(de::Error::custom),
            Some(6) => from_value::<ApplicationCommandUserOption>(raw)
                .map(Self::ApplicationCommandUserOption)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ApplicationCommandSubcommandOptionResponse.options_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ApplicationCommandSubcommandOptionResponseOptionsItemUnion {
    ApplicationCommandAttachmentOption(ApplicationCommandAttachmentOptionResponse),
    ApplicationCommandBooleanOption(ApplicationCommandBooleanOptionResponse),
    ApplicationCommandChannelOption(ApplicationCommandChannelOptionResponse),
    ApplicationCommandIntegerOption(ApplicationCommandIntegerOptionResponse),
    ApplicationCommandMentionableOption(ApplicationCommandMentionableOptionResponse),
    ApplicationCommandNumberOption(ApplicationCommandNumberOptionResponse),
    ApplicationCommandRoleOption(ApplicationCommandRoleOptionResponse),
    ApplicationCommandStringOption(ApplicationCommandStringOptionResponse),
    ApplicationCommandUserOption(ApplicationCommandUserOptionResponse),
    Unknown(Value),
}

impl Serialize for ApplicationCommandSubcommandOptionResponseOptionsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandAttachmentOption(v) => v.serialize(serializer),
            Self::ApplicationCommandBooleanOption(v) => v.serialize(serializer),
            Self::ApplicationCommandChannelOption(v) => v.serialize(serializer),
            Self::ApplicationCommandIntegerOption(v) => v.serialize(serializer),
            Self::ApplicationCommandMentionableOption(v) => v.serialize(serializer),
            Self::ApplicationCommandNumberOption(v) => v.serialize(serializer),
            Self::ApplicationCommandRoleOption(v) => v.serialize(serializer),
            Self::ApplicationCommandStringOption(v) => v.serialize(serializer),
            Self::ApplicationCommandUserOption(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ApplicationCommandSubcommandOptionResponseOptionsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(11) => from_value::<ApplicationCommandAttachmentOptionResponse>(raw)
                .map(Self::ApplicationCommandAttachmentOption)
                .map_err(de::Error::custom),
            Some(5) => from_value::<ApplicationCommandBooleanOptionResponse>(raw)
                .map(Self::ApplicationCommandBooleanOption)
                .map_err(de::Error::custom),
            Some(7) => from_value::<ApplicationCommandChannelOptionResponse>(raw)
                .map(Self::ApplicationCommandChannelOption)
                .map_err(de::Error::custom),
            Some(4) => from_value::<ApplicationCommandIntegerOptionResponse>(raw)
                .map(Self::ApplicationCommandIntegerOption)
                .map_err(de::Error::custom),
            Some(9) => from_value::<ApplicationCommandMentionableOptionResponse>(raw)
                .map(Self::ApplicationCommandMentionableOption)
                .map_err(de::Error::custom),
            Some(10) => from_value::<ApplicationCommandNumberOptionResponse>(raw)
                .map(Self::ApplicationCommandNumberOption)
                .map_err(de::Error::custom),
            Some(8) => from_value::<ApplicationCommandRoleOptionResponse>(raw)
                .map(Self::ApplicationCommandRoleOption)
                .map_err(de::Error::custom),
            Some(3) => from_value::<ApplicationCommandStringOptionResponse>(raw)
                .map(Self::ApplicationCommandStringOption)
                .map_err(de::Error::custom),
            Some(6) => from_value::<ApplicationCommandUserOptionResponse>(raw)
                .map(Self::ApplicationCommandUserOption)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `BaseCreateMessageCreateRequest.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum BaseCreateMessageCreateRequestComponentsItemUnion {
    ActionRow(ActionRowComponentForMessageRequest),
    Collapsible(CollapsibleComponentForMessageRequest),
    Container(ContainerComponentForMessageRequest),
    File(FileComponentForMessageRequest),
    MediaGallery(MediaGalleryComponentForMessageRequest),
    Section(SectionComponentForMessageRequest),
    Separator(SeparatorComponentForMessageRequest),
    TextDisplay(TextDisplayComponentForMessageRequest),
    Unknown(Value),
}

impl Serialize for BaseCreateMessageCreateRequestComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ActionRow(v) => v.serialize(serializer),
            Self::Collapsible(v) => v.serialize(serializer),
            Self::Container(v) => v.serialize(serializer),
            Self::File(v) => v.serialize(serializer),
            Self::MediaGallery(v) => v.serialize(serializer),
            Self::Section(v) => v.serialize(serializer),
            Self::Separator(v) => v.serialize(serializer),
            Self::TextDisplay(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for BaseCreateMessageCreateRequestComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<ActionRowComponentForMessageRequest>(raw)
                .map(Self::ActionRow)
                .map_err(de::Error::custom),
            Some(24) => from_value::<CollapsibleComponentForMessageRequest>(raw)
                .map(Self::Collapsible)
                .map_err(de::Error::custom),
            Some(17) => from_value::<ContainerComponentForMessageRequest>(raw)
                .map(Self::Container)
                .map_err(de::Error::custom),
            Some(13) => from_value::<FileComponentForMessageRequest>(raw)
                .map(Self::File)
                .map_err(de::Error::custom),
            Some(12) => from_value::<MediaGalleryComponentForMessageRequest>(raw)
                .map(Self::MediaGallery)
                .map_err(de::Error::custom),
            Some(9) => from_value::<SectionComponentForMessageRequest>(raw)
                .map(Self::Section)
                .map_err(de::Error::custom),
            Some(14) => from_value::<SeparatorComponentForMessageRequest>(raw)
                .map(Self::Separator)
                .map_err(de::Error::custom),
            Some(10) => from_value::<TextDisplayComponentForMessageRequest>(raw)
                .map(Self::TextDisplay)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `BasicMessageResponse.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum BasicMessageResponseComponentsItemUnion {
    ActionRow(ActionRowComponentResponse),
    Collapsible(CollapsibleComponentResponse),
    Container(ContainerComponentResponse),
    File(FileComponentResponse),
    MediaGallery(MediaGalleryComponentResponse),
    Section(SectionComponentResponse),
    Separator(SeparatorComponentResponse),
    TextDisplay(TextDisplayComponentResponse),
    Unknown(Value),
}

impl Serialize for BasicMessageResponseComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ActionRow(v) => v.serialize(serializer),
            Self::Collapsible(v) => v.serialize(serializer),
            Self::Container(v) => v.serialize(serializer),
            Self::File(v) => v.serialize(serializer),
            Self::MediaGallery(v) => v.serialize(serializer),
            Self::Section(v) => v.serialize(serializer),
            Self::Separator(v) => v.serialize(serializer),
            Self::TextDisplay(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for BasicMessageResponseComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<ActionRowComponentResponse>(raw.clone()) {
            return Ok(Self::ActionRow(v));
        }
        if let Ok(v) = from_value::<CollapsibleComponentResponse>(raw.clone()) {
            return Ok(Self::Collapsible(v));
        }
        if let Ok(v) = from_value::<ContainerComponentResponse>(raw.clone()) {
            return Ok(Self::Container(v));
        }
        if let Ok(v) = from_value::<FileComponentResponse>(raw.clone()) {
            return Ok(Self::File(v));
        }
        if let Ok(v) = from_value::<MediaGalleryComponentResponse>(raw.clone()) {
            return Ok(Self::MediaGallery(v));
        }
        if let Ok(v) = from_value::<SectionComponentResponse>(raw.clone()) {
            return Ok(Self::Section(v));
        }
        if let Ok(v) = from_value::<SeparatorComponentResponse>(raw.clone()) {
            return Ok(Self::Separator(v));
        }
        if let Ok(v) = from_value::<TextDisplayComponentResponse>(raw.clone()) {
            return Ok(Self::TextDisplay(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `BasicMessageResponse.interaction_metadata`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum BasicMessageResponseInteractionMetadataUnion {
    ApplicationCommandInteractionMetadata(ApplicationCommandInteractionMetadataResponse),
    MessageComponentInteractionMetadata(MessageComponentInteractionMetadataResponse),
    ModalSubmitInteractionMetadata(ModalSubmitInteractionMetadataResponse),
    Unknown(Value),
}

impl Serialize for BasicMessageResponseInteractionMetadataUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandInteractionMetadata(v) => v.serialize(serializer),
            Self::MessageComponentInteractionMetadata(v) => v.serialize(serializer),
            Self::ModalSubmitInteractionMetadata(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for BasicMessageResponseInteractionMetadataUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(2) => from_value::<ApplicationCommandInteractionMetadataResponse>(raw)
                .map(Self::ApplicationCommandInteractionMetadata)
                .map_err(de::Error::custom),
            Some(3) => from_value::<MessageComponentInteractionMetadataResponse>(raw)
                .map(Self::MessageComponentInteractionMetadata)
                .map_err(de::Error::custom),
            Some(5) => from_value::<ModalSubmitInteractionMetadataResponse>(raw)
                .map(Self::ModalSubmitInteractionMetadata)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `BasicMessageResponse.stickers_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum BasicMessageResponseStickersItemUnion {
    GuildSticker(GuildStickerResponse),
    StandardSticker(StandardStickerResponse),
    Unknown(Value),
}

impl Serialize for BasicMessageResponseStickersItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::GuildSticker(v) => v.serialize(serializer),
            Self::StandardSticker(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for BasicMessageResponseStickersItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(2) => from_value::<GuildStickerResponse>(raw)
                .map(Self::GuildSticker)
                .map_err(de::Error::custom),
            Some(1) => from_value::<StandardStickerResponse>(raw)
                .map(Self::StandardSticker)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `CollapsibleItemRequest.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CollapsibleItemRequestComponentsItemUnion {
    ActionRow(ActionRowComponentForMessageRequest),
    File(FileComponentForMessageRequest),
    MediaGallery(MediaGalleryComponentForMessageRequest),
    Section(SectionComponentForMessageRequest),
    Separator(SeparatorComponentForMessageRequest),
    TextDisplay(TextDisplayComponentForMessageRequest),
    Unknown(Value),
}

impl Serialize for CollapsibleItemRequestComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ActionRow(v) => v.serialize(serializer),
            Self::File(v) => v.serialize(serializer),
            Self::MediaGallery(v) => v.serialize(serializer),
            Self::Section(v) => v.serialize(serializer),
            Self::Separator(v) => v.serialize(serializer),
            Self::TextDisplay(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CollapsibleItemRequestComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<ActionRowComponentForMessageRequest>(raw)
                .map(Self::ActionRow)
                .map_err(de::Error::custom),
            Some(13) => from_value::<FileComponentForMessageRequest>(raw)
                .map(Self::File)
                .map_err(de::Error::custom),
            Some(12) => from_value::<MediaGalleryComponentForMessageRequest>(raw)
                .map(Self::MediaGallery)
                .map_err(de::Error::custom),
            Some(9) => from_value::<SectionComponentForMessageRequest>(raw)
                .map(Self::Section)
                .map_err(de::Error::custom),
            Some(14) => from_value::<SeparatorComponentForMessageRequest>(raw)
                .map(Self::Separator)
                .map_err(de::Error::custom),
            Some(10) => from_value::<TextDisplayComponentForMessageRequest>(raw)
                .map(Self::TextDisplay)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ContainerComponentForMessageRequest.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ContainerComponentForMessageRequestComponentsItemUnion {
    ActionRow(ActionRowComponentForMessageRequest),
    Collapsible(CollapsibleComponentForMessageRequest),
    File(FileComponentForMessageRequest),
    MediaGallery(MediaGalleryComponentForMessageRequest),
    Section(SectionComponentForMessageRequest),
    Separator(SeparatorComponentForMessageRequest),
    TextDisplay(TextDisplayComponentForMessageRequest),
    Unknown(Value),
}

impl Serialize for ContainerComponentForMessageRequestComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ActionRow(v) => v.serialize(serializer),
            Self::Collapsible(v) => v.serialize(serializer),
            Self::File(v) => v.serialize(serializer),
            Self::MediaGallery(v) => v.serialize(serializer),
            Self::Section(v) => v.serialize(serializer),
            Self::Separator(v) => v.serialize(serializer),
            Self::TextDisplay(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ContainerComponentForMessageRequestComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<ActionRowComponentForMessageRequest>(raw)
                .map(Self::ActionRow)
                .map_err(de::Error::custom),
            Some(24) => from_value::<CollapsibleComponentForMessageRequest>(raw)
                .map(Self::Collapsible)
                .map_err(de::Error::custom),
            Some(13) => from_value::<FileComponentForMessageRequest>(raw)
                .map(Self::File)
                .map_err(de::Error::custom),
            Some(12) => from_value::<MediaGalleryComponentForMessageRequest>(raw)
                .map(Self::MediaGallery)
                .map_err(de::Error::custom),
            Some(9) => from_value::<SectionComponentForMessageRequest>(raw)
                .map(Self::Section)
                .map_err(de::Error::custom),
            Some(14) => from_value::<SeparatorComponentForMessageRequest>(raw)
                .map(Self::Separator)
                .map_err(de::Error::custom),
            Some(10) => from_value::<TextDisplayComponentForMessageRequest>(raw)
                .map(Self::TextDisplay)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ContainerComponentResponse.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ContainerComponentResponseComponentsItemUnion {
    ActionRow(ActionRowComponentResponse),
    Collapsible(CollapsibleComponentResponse),
    File(FileComponentResponse),
    MediaGallery(MediaGalleryComponentResponse),
    Section(SectionComponentResponse),
    Separator(SeparatorComponentResponse),
    TextDisplay(TextDisplayComponentResponse),
    Unknown(Value),
}

impl Serialize for ContainerComponentResponseComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ActionRow(v) => v.serialize(serializer),
            Self::Collapsible(v) => v.serialize(serializer),
            Self::File(v) => v.serialize(serializer),
            Self::MediaGallery(v) => v.serialize(serializer),
            Self::Section(v) => v.serialize(serializer),
            Self::Separator(v) => v.serialize(serializer),
            Self::TextDisplay(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ContainerComponentResponseComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<ActionRowComponentResponse>(raw.clone()) {
            return Ok(Self::ActionRow(v));
        }
        if let Ok(v) = from_value::<CollapsibleComponentResponse>(raw.clone()) {
            return Ok(Self::Collapsible(v));
        }
        if let Ok(v) = from_value::<FileComponentResponse>(raw.clone()) {
            return Ok(Self::File(v));
        }
        if let Ok(v) = from_value::<MediaGalleryComponentResponse>(raw.clone()) {
            return Ok(Self::MediaGallery(v));
        }
        if let Ok(v) = from_value::<SectionComponentResponse>(raw.clone()) {
            return Ok(Self::Section(v));
        }
        if let Ok(v) = from_value::<SeparatorComponentResponse>(raw.clone()) {
            return Ok(Self::Separator(v));
        }
        if let Ok(v) = from_value::<TextDisplayComponentResponse>(raw.clone()) {
            return Ok(Self::TextDisplay(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `CreateAutoModerationRule.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CreateAutoModerationRuleBodyUnion {
    DefaultKeywordListUpsert(DefaultKeywordListUpsertRequest),
    KeywordUpsert(KeywordUpsertRequest),
    MLSpamUpsert(MLSpamUpsertRequest),
    MentionSpamUpsert(MentionSpamUpsertRequest),
    UserProfileUpsert(UserProfileUpsertRequest),
    Unknown(Value),
}

impl Serialize for CreateAutoModerationRuleBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::DefaultKeywordListUpsert(v) => v.serialize(serializer),
            Self::KeywordUpsert(v) => v.serialize(serializer),
            Self::MLSpamUpsert(v) => v.serialize(serializer),
            Self::MentionSpamUpsert(v) => v.serialize(serializer),
            Self::UserProfileUpsert(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CreateAutoModerationRuleBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("trigger_type").and_then(Value::as_i64) {
            Some(4) => from_value::<DefaultKeywordListUpsertRequest>(raw)
                .map(Self::DefaultKeywordListUpsert)
                .map_err(de::Error::custom),
            Some(1) => from_value::<KeywordUpsertRequest>(raw)
                .map(Self::KeywordUpsert)
                .map_err(de::Error::custom),
            Some(3) => from_value::<MLSpamUpsertRequest>(raw)
                .map(Self::MLSpamUpsert)
                .map_err(de::Error::custom),
            Some(5) => from_value::<MentionSpamUpsertRequest>(raw)
                .map(Self::MentionSpamUpsert)
                .map_err(de::Error::custom),
            Some(6) => from_value::<UserProfileUpsertRequest>(raw)
                .map(Self::UserProfileUpsert)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `CreateChannelInvite.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CreateChannelInviteBodyUnion {
    CreateGroupDMInvite(CreateGroupDMInviteRequest),
    CreateGuildInvite(CreateGuildInviteRequest),
    Unknown(Value),
}

impl Serialize for CreateChannelInviteBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::CreateGroupDMInvite(v) => v.serialize(serializer),
            Self::CreateGuildInvite(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CreateChannelInviteBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<CreateGroupDMInviteRequest>(raw.clone()) {
            return Ok(Self::CreateGroupDMInvite(v));
        }
        if let Ok(v) = from_value::<CreateGuildInviteRequest>(raw.clone()) {
            return Ok(Self::CreateGuildInvite(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `CreateGuildScheduledEvent.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CreateGuildScheduledEventBodyUnion {
    ExternalScheduledEventCreate(ExternalScheduledEventCreateRequest),
    StageScheduledEventCreate(StageScheduledEventCreateRequest),
    VoiceScheduledEventCreate(VoiceScheduledEventCreateRequest),
    Unknown(Value),
}

impl Serialize for CreateGuildScheduledEventBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ExternalScheduledEventCreate(v) => v.serialize(serializer),
            Self::StageScheduledEventCreate(v) => v.serialize(serializer),
            Self::VoiceScheduledEventCreate(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CreateGuildScheduledEventBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("entity_type").and_then(Value::as_i64) {
            Some(3) => from_value::<ExternalScheduledEventCreateRequest>(raw)
                .map(Self::ExternalScheduledEventCreate)
                .map_err(de::Error::custom),
            Some(1) => from_value::<StageScheduledEventCreateRequest>(raw)
                .map(Self::StageScheduledEventCreate)
                .map_err(de::Error::custom),
            Some(2) => from_value::<VoiceScheduledEventCreateRequest>(raw)
                .map(Self::VoiceScheduledEventCreate)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `CreateInteractionResponse.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CreateInteractionResponseBodyUnion {
    ApplicationCommandAutocompleteCallback(ApplicationCommandAutocompleteCallbackRequest),
    CreateMessageInteractionCallback(CreateMessageInteractionCallbackRequest),
    LaunchActivityInteractionCallback(LaunchActivityInteractionCallbackRequest),
    ModalInteractionCallback(ModalInteractionCallbackRequest),
    PongInteractionCallback(PongInteractionCallbackRequest),
    SocialLayerSKUPurchaseEligibilityInteractionCallback(
        SocialLayerSKUPurchaseEligibilityInteractionCallbackRequest,
    ),
    UpdateMessageInteractionCallback(UpdateMessageInteractionCallbackRequest),
    Unknown(Value),
}

impl Serialize for CreateInteractionResponseBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandAutocompleteCallback(v) => v.serialize(serializer),
            Self::CreateMessageInteractionCallback(v) => v.serialize(serializer),
            Self::LaunchActivityInteractionCallback(v) => v.serialize(serializer),
            Self::ModalInteractionCallback(v) => v.serialize(serializer),
            Self::PongInteractionCallback(v) => v.serialize(serializer),
            Self::SocialLayerSKUPurchaseEligibilityInteractionCallback(v) => {
                v.serialize(serializer)
            }
            Self::UpdateMessageInteractionCallback(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CreateInteractionResponseBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<ApplicationCommandAutocompleteCallbackRequest>(raw.clone()) {
            return Ok(Self::ApplicationCommandAutocompleteCallback(v));
        }
        if let Ok(v) = from_value::<CreateMessageInteractionCallbackRequest>(raw.clone()) {
            return Ok(Self::CreateMessageInteractionCallback(v));
        }
        if let Ok(v) = from_value::<LaunchActivityInteractionCallbackRequest>(raw.clone()) {
            return Ok(Self::LaunchActivityInteractionCallback(v));
        }
        if let Ok(v) = from_value::<ModalInteractionCallbackRequest>(raw.clone()) {
            return Ok(Self::ModalInteractionCallback(v));
        }
        if let Ok(v) = from_value::<PongInteractionCallbackRequest>(raw.clone()) {
            return Ok(Self::PongInteractionCallback(v));
        }
        if let Ok(v) =
            from_value::<SocialLayerSKUPurchaseEligibilityInteractionCallbackRequest>(raw.clone())
        {
            return Ok(Self::SocialLayerSKUPurchaseEligibilityInteractionCallback(
                v,
            ));
        }
        if let Ok(v) = from_value::<UpdateMessageInteractionCallbackRequest>(raw.clone()) {
            return Ok(Self::UpdateMessageInteractionCallback(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `CreateThread.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CreateThreadBodyUnion {
    CreateForumThread(CreateForumThreadRequest),
    CreateTextThreadWithoutMessage(CreateTextThreadWithoutMessageRequest),
    Unknown(Value),
}

impl Serialize for CreateThreadBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::CreateForumThread(v) => v.serialize(serializer),
            Self::CreateTextThreadWithoutMessage(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CreateThreadBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<CreateForumThreadRequest>(raw.clone()) {
            return Ok(Self::CreateForumThread(v));
        }
        if let Ok(v) = from_value::<CreateTextThreadWithoutMessageRequest>(raw.clone()) {
            return Ok(Self::CreateTextThreadWithoutMessage(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `DefaultKeywordListUpsertRequest.actions_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum DefaultKeywordListUpsertRequestActionsItemUnion {
    BlockMessageAction(BlockMessageAction),
    FlagToChannelAction(FlagToChannelAction),
    QuarantineUserAction(QuarantineUserAction),
    UserCommunicationDisabledAction(UserCommunicationDisabledAction),
    Unknown(Value),
}

impl Serialize for DefaultKeywordListUpsertRequestActionsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::BlockMessageAction(v) => v.serialize(serializer),
            Self::FlagToChannelAction(v) => v.serialize(serializer),
            Self::QuarantineUserAction(v) => v.serialize(serializer),
            Self::UserCommunicationDisabledAction(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for DefaultKeywordListUpsertRequestActionsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<BlockMessageAction>(raw)
                .map(Self::BlockMessageAction)
                .map_err(de::Error::custom),
            Some(2) => from_value::<FlagToChannelAction>(raw)
                .map(Self::FlagToChannelAction)
                .map_err(de::Error::custom),
            Some(4) => from_value::<QuarantineUserAction>(raw)
                .map(Self::QuarantineUserAction)
                .map_err(de::Error::custom),
            Some(3) => from_value::<UserCommunicationDisabledAction>(raw)
                .map(Self::UserCommunicationDisabledAction)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `DefaultKeywordRuleResponse.actions_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum DefaultKeywordRuleResponseActionsItemUnion {
    BlockMessageAction(BlockMessageActionResponse),
    FlagToChannelAction(FlagToChannelActionResponse),
    QuarantineUserAction(QuarantineUserActionResponse),
    UserCommunicationDisabledAction(UserCommunicationDisabledActionResponse),
    Unknown(Value),
}

impl Serialize for DefaultKeywordRuleResponseActionsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::BlockMessageAction(v) => v.serialize(serializer),
            Self::FlagToChannelAction(v) => v.serialize(serializer),
            Self::QuarantineUserAction(v) => v.serialize(serializer),
            Self::UserCommunicationDisabledAction(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for DefaultKeywordRuleResponseActionsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<BlockMessageActionResponse>(raw)
                .map(Self::BlockMessageAction)
                .map_err(de::Error::custom),
            Some(2) => from_value::<FlagToChannelActionResponse>(raw)
                .map(Self::FlagToChannelAction)
                .map_err(de::Error::custom),
            Some(4) => from_value::<QuarantineUserActionResponse>(raw)
                .map(Self::QuarantineUserAction)
                .map_err(de::Error::custom),
            Some(3) => from_value::<UserCommunicationDisabledActionResponse>(raw)
                .map(Self::UserCommunicationDisabledAction)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `EmbeddedActivityInstance.location`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum EmbeddedActivityInstanceLocationUnion {
    GuildChannelLocation(GuildChannelLocation),
    PrivateChannelLocation(PrivateChannelLocation),
    Unknown(Value),
}

impl Serialize for EmbeddedActivityInstanceLocationUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::GuildChannelLocation(v) => v.serialize(serializer),
            Self::PrivateChannelLocation(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for EmbeddedActivityInstanceLocationUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("kind").and_then(Value::as_str) {
            Some("gc") => from_value::<GuildChannelLocation>(raw)
                .map(Self::GuildChannelLocation)
                .map_err(de::Error::custom),
            Some("pc") => from_value::<PrivateChannelLocation>(raw)
                .map(Self::PrivateChannelLocation)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Discord validation error details.
#[derive(Clone, Debug, PartialEq)]
pub enum ErrorDetails {
    Inner(InnerErrors),
    Nested(BTreeMap<String, ErrorDetails>),
}

impl Serialize for ErrorDetails {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Inner(v) => v.serialize(serializer),
            Self::Nested(m) => m.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ErrorDetails {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if raw.get("_errors").is_some() {
            from_value::<InnerErrors>(raw)
                .map(Self::Inner)
                .map_err(de::Error::custom)
        } else {
            from_value::<BTreeMap<String, ErrorDetails>>(raw)
                .map(Self::Nested)
                .map_err(de::Error::custom)
        }
    }
}

/// Union type generated for `ExecuteWebhook.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ExecuteWebhookBodyUnion {
    IncomingWebhookRequestPartial(IncomingWebhookRequestPartial),
    IncomingWebhookUpdateRequestPartial(IncomingWebhookUpdateRequestPartial),
    Unknown(Value),
}

impl Serialize for ExecuteWebhookBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::IncomingWebhookRequestPartial(v) => v.serialize(serializer),
            Self::IncomingWebhookUpdateRequestPartial(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ExecuteWebhookBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<IncomingWebhookRequestPartial>(raw.clone()) {
            return Ok(Self::IncomingWebhookRequestPartial(v));
        }
        if let Ok(v) = from_value::<IncomingWebhookUpdateRequestPartial>(raw.clone()) {
            return Ok(Self::IncomingWebhookUpdateRequestPartial(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `GuildAuditLogResponse.auto_moderation_rules_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GuildAuditLogResponseAutoModerationRulesItemUnion {
    DefaultKeywordRule(DefaultKeywordRuleResponse),
    KeywordRule(KeywordRuleResponse),
    MLSpamRule(MLSpamRuleResponse),
    MentionSpamRule(MentionSpamRuleResponse),
    UserProfileRule(UserProfileRuleResponse),
    Unknown(Value),
}

impl Serialize for GuildAuditLogResponseAutoModerationRulesItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::DefaultKeywordRule(v) => v.serialize(serializer),
            Self::KeywordRule(v) => v.serialize(serializer),
            Self::MLSpamRule(v) => v.serialize(serializer),
            Self::MentionSpamRule(v) => v.serialize(serializer),
            Self::UserProfileRule(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for GuildAuditLogResponseAutoModerationRulesItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("trigger_type").and_then(Value::as_i64) {
            Some(4) => from_value::<DefaultKeywordRuleResponse>(raw)
                .map(Self::DefaultKeywordRule)
                .map_err(de::Error::custom),
            Some(1) => from_value::<KeywordRuleResponse>(raw)
                .map(Self::KeywordRule)
                .map_err(de::Error::custom),
            Some(3) => from_value::<MLSpamRuleResponse>(raw)
                .map(Self::MLSpamRule)
                .map_err(de::Error::custom),
            Some(5) => from_value::<MentionSpamRuleResponse>(raw)
                .map(Self::MentionSpamRule)
                .map_err(de::Error::custom),
            Some(6) => from_value::<UserProfileRuleResponse>(raw)
                .map(Self::UserProfileRule)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `GuildAuditLogResponse.guild_scheduled_events_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GuildAuditLogResponseGuildScheduledEventsItemUnion {
    ExternalScheduledEvent(ExternalScheduledEventResponse),
    StageScheduledEvent(StageScheduledEventResponse),
    VoiceScheduledEvent(VoiceScheduledEventResponse),
    Unknown(Value),
}

impl Serialize for GuildAuditLogResponseGuildScheduledEventsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ExternalScheduledEvent(v) => v.serialize(serializer),
            Self::StageScheduledEvent(v) => v.serialize(serializer),
            Self::VoiceScheduledEvent(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for GuildAuditLogResponseGuildScheduledEventsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("entity_type").and_then(Value::as_i64) {
            Some(3) => from_value::<ExternalScheduledEventResponse>(raw)
                .map(Self::ExternalScheduledEvent)
                .map_err(de::Error::custom),
            Some(1) => from_value::<StageScheduledEventResponse>(raw)
                .map(Self::StageScheduledEvent)
                .map_err(de::Error::custom),
            Some(2) => from_value::<VoiceScheduledEventResponse>(raw)
                .map(Self::VoiceScheduledEvent)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `GuildAuditLogResponse.integrations_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GuildAuditLogResponseIntegrationsItemUnion {
    PartialDiscordIntegration(PartialDiscordIntegrationResponse),
    PartialExternalConnectionIntegration(PartialExternalConnectionIntegrationResponse),
    PartialGuildSubscriptionIntegration(PartialGuildSubscriptionIntegrationResponse),
    Unknown(Value),
}

impl Serialize for GuildAuditLogResponseIntegrationsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::PartialDiscordIntegration(v) => v.serialize(serializer),
            Self::PartialExternalConnectionIntegration(v) => v.serialize(serializer),
            Self::PartialGuildSubscriptionIntegration(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for GuildAuditLogResponseIntegrationsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<PartialDiscordIntegrationResponse>(raw.clone()) {
            return Ok(Self::PartialDiscordIntegration(v));
        }
        if let Ok(v) = from_value::<PartialExternalConnectionIntegrationResponse>(raw.clone()) {
            return Ok(Self::PartialExternalConnectionIntegration(v));
        }
        if let Ok(v) = from_value::<PartialGuildSubscriptionIntegrationResponse>(raw.clone()) {
            return Ok(Self::PartialGuildSubscriptionIntegration(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `GuildAuditLogResponse.webhooks_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GuildAuditLogResponseWebhooksItemUnion {
    ApplicationIncomingWebhook(ApplicationIncomingWebhookResponse),
    ChannelFollowerWebhook(ChannelFollowerWebhookResponse),
    GuildIncomingWebhook(GuildIncomingWebhookResponse),
    Unknown(Value),
}

impl Serialize for GuildAuditLogResponseWebhooksItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationIncomingWebhook(v) => v.serialize(serializer),
            Self::ChannelFollowerWebhook(v) => v.serialize(serializer),
            Self::GuildIncomingWebhook(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for GuildAuditLogResponseWebhooksItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(3) => from_value::<ApplicationIncomingWebhookResponse>(raw)
                .map(Self::ApplicationIncomingWebhook)
                .map_err(de::Error::custom),
            Some(2) => from_value::<ChannelFollowerWebhookResponse>(raw)
                .map(Self::ChannelFollowerWebhook)
                .map_err(de::Error::custom),
            Some(1) => from_value::<GuildIncomingWebhookResponse>(raw)
                .map(Self::GuildIncomingWebhook)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `GuildJoinRequestResponse.form_responses_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GuildJoinRequestResponseFormResponsesItemUnion {
    MultipleChoiceFormField(MultipleChoiceFormFieldResponse),
    ParagraphFormField(ParagraphFormFieldResponse),
    TermsFormField(TermsFormFieldResponse),
    TextInputFormField(TextInputFormFieldResponse),
    Unknown(Value),
}

impl Serialize for GuildJoinRequestResponseFormResponsesItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::MultipleChoiceFormField(v) => v.serialize(serializer),
            Self::ParagraphFormField(v) => v.serialize(serializer),
            Self::TermsFormField(v) => v.serialize(serializer),
            Self::TextInputFormField(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for GuildJoinRequestResponseFormResponsesItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<MultipleChoiceFormFieldResponse>(raw.clone()) {
            return Ok(Self::MultipleChoiceFormField(v));
        }
        if let Ok(v) = from_value::<ParagraphFormFieldResponse>(raw.clone()) {
            return Ok(Self::ParagraphFormField(v));
        }
        if let Ok(v) = from_value::<TermsFormFieldResponse>(raw.clone()) {
            return Ok(Self::TermsFormField(v));
        }
        if let Ok(v) = from_value::<TextInputFormFieldResponse>(raw.clone()) {
            return Ok(Self::TextInputFormField(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `InteractionCallbackResponse.resource`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum InteractionCallbackResponseResourceUnion {
    CreateMessageInteractionCallback(CreateMessageInteractionCallbackResponse),
    LaunchActivityInteractionCallback(LaunchActivityInteractionCallbackResponse),
    UpdateMessageInteractionCallback(UpdateMessageInteractionCallbackResponse),
    Unknown(Value),
}

impl Serialize for InteractionCallbackResponseResourceUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::CreateMessageInteractionCallback(v) => v.serialize(serializer),
            Self::LaunchActivityInteractionCallback(v) => v.serialize(serializer),
            Self::UpdateMessageInteractionCallback(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for InteractionCallbackResponseResourceUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(4) => from_value::<CreateMessageInteractionCallbackResponse>(raw)
                .map(Self::CreateMessageInteractionCallback)
                .map_err(de::Error::custom),
            Some(12) => from_value::<LaunchActivityInteractionCallbackResponse>(raw)
                .map(Self::LaunchActivityInteractionCallback)
                .map_err(de::Error::custom),
            Some(7) => from_value::<UpdateMessageInteractionCallbackResponse>(raw)
                .map(Self::UpdateMessageInteractionCallback)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `LabelComponentForModalRequest.component`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum LabelComponentForModalRequestComponentUnion {
    ChannelSelect(ChannelSelectComponentForModalRequest),
    Checkbox(CheckboxComponentForModalRequest),
    CheckboxGroup(CheckboxGroupComponentForModalRequest),
    ColorPicker(ColorPickerComponentForModalRequest),
    FileUpload(FileUploadComponentForModalRequest),
    MentionableSelect(MentionableSelectComponentForModalRequest),
    RadioGroup(RadioGroupComponentForModalRequest),
    RoleSelect(RoleSelectComponentForModalRequest),
    StringSelect(StringSelectComponentForModalRequest),
    TextInput(TextInputComponentForModalRequest),
    UserSelect(UserSelectComponentForModalRequest),
    Unknown(Value),
}

impl Serialize for LabelComponentForModalRequestComponentUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ChannelSelect(v) => v.serialize(serializer),
            Self::Checkbox(v) => v.serialize(serializer),
            Self::CheckboxGroup(v) => v.serialize(serializer),
            Self::ColorPicker(v) => v.serialize(serializer),
            Self::FileUpload(v) => v.serialize(serializer),
            Self::MentionableSelect(v) => v.serialize(serializer),
            Self::RadioGroup(v) => v.serialize(serializer),
            Self::RoleSelect(v) => v.serialize(serializer),
            Self::StringSelect(v) => v.serialize(serializer),
            Self::TextInput(v) => v.serialize(serializer),
            Self::UserSelect(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for LabelComponentForModalRequestComponentUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(8) => from_value::<ChannelSelectComponentForModalRequest>(raw)
                .map(Self::ChannelSelect)
                .map_err(de::Error::custom),
            Some(23) => from_value::<CheckboxComponentForModalRequest>(raw)
                .map(Self::Checkbox)
                .map_err(de::Error::custom),
            Some(22) => from_value::<CheckboxGroupComponentForModalRequest>(raw)
                .map(Self::CheckboxGroup)
                .map_err(de::Error::custom),
            Some(28) => from_value::<ColorPickerComponentForModalRequest>(raw)
                .map(Self::ColorPicker)
                .map_err(de::Error::custom),
            Some(19) => from_value::<FileUploadComponentForModalRequest>(raw)
                .map(Self::FileUpload)
                .map_err(de::Error::custom),
            Some(7) => from_value::<MentionableSelectComponentForModalRequest>(raw)
                .map(Self::MentionableSelect)
                .map_err(de::Error::custom),
            Some(21) => from_value::<RadioGroupComponentForModalRequest>(raw)
                .map(Self::RadioGroup)
                .map_err(de::Error::custom),
            Some(6) => from_value::<RoleSelectComponentForModalRequest>(raw)
                .map(Self::RoleSelect)
                .map_err(de::Error::custom),
            Some(3) => from_value::<StringSelectComponentForModalRequest>(raw)
                .map(Self::StringSelect)
                .map_err(de::Error::custom),
            Some(4) => from_value::<TextInputComponentForModalRequest>(raw)
                .map(Self::TextInput)
                .map_err(de::Error::custom),
            Some(5) => from_value::<UserSelectComponentForModalRequest>(raw)
                .map(Self::UserSelect)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ListChannelInvites.response_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ListChannelInvitesResponseItemUnion {
    FriendInvite(FriendInviteResponse),
    GroupDMInvite(GroupDMInviteResponse),
    GuildInvite(GuildInviteResponse),
    Unknown(Value),
}

impl Serialize for ListChannelInvitesResponseItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::FriendInvite(v) => v.serialize(serializer),
            Self::GroupDMInvite(v) => v.serialize(serializer),
            Self::GuildInvite(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ListChannelInvitesResponseItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(2) => from_value::<FriendInviteResponse>(raw)
                .map(Self::FriendInvite)
                .map_err(de::Error::custom),
            Some(1) => from_value::<GroupDMInviteResponse>(raw)
                .map(Self::GroupDMInvite)
                .map_err(de::Error::custom),
            Some(0) => from_value::<GuildInviteResponse>(raw)
                .map(Self::GuildInvite)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ListGuildIntegrations.response_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ListGuildIntegrationsResponseItemUnion {
    DiscordIntegration(DiscordIntegrationResponse),
    ExternalConnectionIntegration(ExternalConnectionIntegrationResponse),
    GuildSubscriptionIntegration(GuildSubscriptionIntegrationResponse),
    Unknown(Value),
}

impl Serialize for ListGuildIntegrationsResponseItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::DiscordIntegration(v) => v.serialize(serializer),
            Self::ExternalConnectionIntegration(v) => v.serialize(serializer),
            Self::GuildSubscriptionIntegration(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ListGuildIntegrationsResponseItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<DiscordIntegrationResponse>(raw.clone()) {
            return Ok(Self::DiscordIntegration(v));
        }
        if let Ok(v) = from_value::<ExternalConnectionIntegrationResponse>(raw.clone()) {
            return Ok(Self::ExternalConnectionIntegration(v));
        }
        if let Ok(v) = from_value::<GuildSubscriptionIntegrationResponse>(raw.clone()) {
            return Ok(Self::GuildSubscriptionIntegration(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `MentionableSelectComponentForMessageRequest.default_values_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum MentionableSelectComponentForMessageRequestDefaultValuesItemUnion {
    RoleSelectDefaultValue(RoleSelectDefaultValue),
    UserSelectDefaultValue(UserSelectDefaultValue),
    Unknown(Value),
}

impl Serialize for MentionableSelectComponentForMessageRequestDefaultValuesItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::RoleSelectDefaultValue(v) => v.serialize(serializer),
            Self::UserSelectDefaultValue(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MentionableSelectComponentForMessageRequestDefaultValuesItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_str) {
            Some("role") => from_value::<RoleSelectDefaultValue>(raw)
                .map(Self::RoleSelectDefaultValue)
                .map_err(de::Error::custom),
            Some("user") => from_value::<UserSelectDefaultValue>(raw)
                .map(Self::UserSelectDefaultValue)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `MentionableSelectComponentResponse.default_values_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum MentionableSelectComponentResponseDefaultValuesItemUnion {
    RoleSelectDefaultValue(RoleSelectDefaultValueResponse),
    UserSelectDefaultValue(UserSelectDefaultValueResponse),
    Unknown(Value),
}

impl Serialize for MentionableSelectComponentResponseDefaultValuesItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::RoleSelectDefaultValue(v) => v.serialize(serializer),
            Self::UserSelectDefaultValue(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MentionableSelectComponentResponseDefaultValuesItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_str) {
            Some("role") => from_value::<RoleSelectDefaultValueResponse>(raw)
                .map(Self::RoleSelectDefaultValue)
                .map_err(de::Error::custom),
            Some("user") => from_value::<UserSelectDefaultValueResponse>(raw)
                .map(Self::UserSelectDefaultValue)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ModalInteractionCallbackRequestData.components_item`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ModalInteractionCallbackRequestDataComponentsItemUnion {
    ActionRow(ActionRowComponentForModalRequest),
    Label(LabelComponentForModalRequest),
    TextDisplay(TextDisplayComponentForModalRequest),
    Unknown(Value),
}

impl Serialize for ModalInteractionCallbackRequestDataComponentsItemUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ActionRow(v) => v.serialize(serializer),
            Self::Label(v) => v.serialize(serializer),
            Self::TextDisplay(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ModalInteractionCallbackRequestDataComponentsItemUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(1) => from_value::<ActionRowComponentForModalRequest>(raw)
                .map(Self::ActionRow)
                .map_err(de::Error::custom),
            Some(18) => from_value::<LabelComponentForModalRequest>(raw)
                .map(Self::Label)
                .map_err(de::Error::custom),
            Some(10) => from_value::<TextDisplayComponentForModalRequest>(raw)
                .map(Self::TextDisplay)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `ModalSubmitInteractionMetadataResponse.triggering_interaction_metadata`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ModalSubmitInteractionMetadataResponseTriggeringInteractionMetadataUnion {
    ApplicationCommandInteractionMetadata(ApplicationCommandInteractionMetadataResponse),
    MessageComponentInteractionMetadata(MessageComponentInteractionMetadataResponse),
    Unknown(Value),
}

impl Serialize for ModalSubmitInteractionMetadataResponseTriggeringInteractionMetadataUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ApplicationCommandInteractionMetadata(v) => v.serialize(serializer),
            Self::MessageComponentInteractionMetadata(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de>
    for ModalSubmitInteractionMetadataResponseTriggeringInteractionMetadataUnion
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(2) => from_value::<ApplicationCommandInteractionMetadataResponse>(raw)
                .map(Self::ApplicationCommandInteractionMetadata)
                .map_err(de::Error::custom),
            Some(3) => from_value::<MessageComponentInteractionMetadataResponse>(raw)
                .map(Self::MessageComponentInteractionMetadata)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Integer or string nonce value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NonceValue {
    Integer(i64),
    String(String),
}

impl Serialize for NonceValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Integer(v) => serializer.serialize_i64(*v),
            Self::String(s) => serializer.serialize_str(s),
        }
    }
}

impl<'de> Deserialize<'de> for NonceValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = NonceValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("integer or string")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(NonceValue::Integer(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                i64::try_from(v)
                    .map(NonceValue::Integer)
                    .map_err(|_| E::custom("out of i64 range"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(NonceValue::String(v.to_string()))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Union type generated for `ResolvedObjectsResponse.channels_value`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedObjectsResponseChannelsValueUnion {
    GuildChannel(GuildChannelResponse),
    PrivateChannel(PrivateChannelResponse),
    PrivateGroupChannel(PrivateGroupChannelResponse),
    Thread(ThreadResponse),
    Unknown(Value),
}

impl Serialize for ResolvedObjectsResponseChannelsValueUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::GuildChannel(v) => v.serialize(serializer),
            Self::PrivateChannel(v) => v.serialize(serializer),
            Self::PrivateGroupChannel(v) => v.serialize(serializer),
            Self::Thread(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ResolvedObjectsResponseChannelsValueUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<GuildChannelResponse>(raw.clone()) {
            return Ok(Self::GuildChannel(v));
        }
        if let Ok(v) = from_value::<PrivateChannelResponse>(raw.clone()) {
            return Ok(Self::PrivateChannel(v));
        }
        if let Ok(v) = from_value::<PrivateGroupChannelResponse>(raw.clone()) {
            return Ok(Self::PrivateGroupChannel(v));
        }
        if let Ok(v) = from_value::<ThreadResponse>(raw.clone()) {
            return Ok(Self::Thread(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `SectionComponentForMessageRequest.accessory`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum SectionComponentForMessageRequestAccessoryUnion {
    Button(ButtonComponentForMessageRequest),
    OverflowMenu(OverflowMenuComponentForMessageRequest),
    Thumbnail(ThumbnailComponentForMessageRequest),
    Unknown(Value),
}

impl Serialize for SectionComponentForMessageRequestAccessoryUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Button(v) => v.serialize(serializer),
            Self::OverflowMenu(v) => v.serialize(serializer),
            Self::Thumbnail(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SectionComponentForMessageRequestAccessoryUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_i64) {
            Some(2) => from_value::<ButtonComponentForMessageRequest>(raw)
                .map(Self::Button)
                .map_err(de::Error::custom),
            Some(25) => from_value::<OverflowMenuComponentForMessageRequest>(raw)
                .map(Self::OverflowMenu)
                .map_err(de::Error::custom),
            Some(11) => from_value::<ThumbnailComponentForMessageRequest>(raw)
                .map(Self::Thumbnail)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `SectionComponentResponse.accessory`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum SectionComponentResponseAccessoryUnion {
    Button(ButtonComponentResponse),
    OverflowMenu(OverflowMenuComponentResponse),
    Thumbnail(ThumbnailComponentResponse),
    Unknown(Value),
}

impl Serialize for SectionComponentResponseAccessoryUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Button(v) => v.serialize(serializer),
            Self::OverflowMenu(v) => v.serialize(serializer),
            Self::Thumbnail(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SectionComponentResponseAccessoryUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<ButtonComponentResponse>(raw.clone()) {
            return Ok(Self::Button(v));
        }
        if let Ok(v) = from_value::<OverflowMenuComponentResponse>(raw.clone()) {
            return Ok(Self::OverflowMenu(v));
        }
        if let Ok(v) = from_value::<ThumbnailComponentResponse>(raw.clone()) {
            return Ok(Self::Thumbnail(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Single string or list of Discord Snowflakes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StringOrSnowflakeList {
    String(String),
    List(Vec<Snowflake>),
}

impl Serialize for StringOrSnowflakeList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::String(s) => serializer.serialize_str(s),
            Self::List(xs) => xs.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for StringOrSnowflakeList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Some(s) = raw.as_str() {
            Ok(Self::String(s.to_string()))
        } else {
            from_value::<Vec<Snowflake>>(raw)
                .map(Self::List)
                .map_err(de::Error::custom)
        }
    }
}

/// Union type generated for `UpdateAutoModerationRule.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateAutoModerationRuleBodyUnion {
    DefaultKeywordListUpsertRequestPartial(DefaultKeywordListUpsertRequestPartial),
    KeywordUpsertRequestPartial(KeywordUpsertRequestPartial),
    MLSpamUpsertRequestPartial(MLSpamUpsertRequestPartial),
    MentionSpamUpsertRequestPartial(MentionSpamUpsertRequestPartial),
    UserProfileUpsertRequestPartial(UserProfileUpsertRequestPartial),
    Unknown(Value),
}

impl Serialize for UpdateAutoModerationRuleBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::DefaultKeywordListUpsertRequestPartial(v) => v.serialize(serializer),
            Self::KeywordUpsertRequestPartial(v) => v.serialize(serializer),
            Self::MLSpamUpsertRequestPartial(v) => v.serialize(serializer),
            Self::MentionSpamUpsertRequestPartial(v) => v.serialize(serializer),
            Self::UserProfileUpsertRequestPartial(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for UpdateAutoModerationRuleBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        match raw.get("trigger_type").and_then(Value::as_i64) {
            Some(4) => from_value::<DefaultKeywordListUpsertRequestPartial>(raw)
                .map(Self::DefaultKeywordListUpsertRequestPartial)
                .map_err(de::Error::custom),
            Some(1) => from_value::<KeywordUpsertRequestPartial>(raw)
                .map(Self::KeywordUpsertRequestPartial)
                .map_err(de::Error::custom),
            Some(3) => from_value::<MLSpamUpsertRequestPartial>(raw)
                .map(Self::MLSpamUpsertRequestPartial)
                .map_err(de::Error::custom),
            Some(5) => from_value::<MentionSpamUpsertRequestPartial>(raw)
                .map(Self::MentionSpamUpsertRequestPartial)
                .map_err(de::Error::custom),
            Some(6) => from_value::<UserProfileUpsertRequestPartial>(raw)
                .map(Self::UserProfileUpsertRequestPartial)
                .map_err(de::Error::custom),
            _ => Ok(Self::Unknown(raw)),
        }
    }
}

/// Union type generated for `UpdateChannel.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateChannelBodyUnion {
    UpdateDMRequestPartial(UpdateDMRequestPartial),
    UpdateGroupDMRequestPartial(UpdateGroupDMRequestPartial),
    UpdateGuildChannelRequestPartial(UpdateGuildChannelRequestPartial),
    UpdateThreadRequestPartial(UpdateThreadRequestPartial),
    Unknown(Value),
}

impl Serialize for UpdateChannelBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::UpdateDMRequestPartial(v) => v.serialize(serializer),
            Self::UpdateGroupDMRequestPartial(v) => v.serialize(serializer),
            Self::UpdateGuildChannelRequestPartial(v) => v.serialize(serializer),
            Self::UpdateThreadRequestPartial(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for UpdateChannelBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<UpdateDMRequestPartial>(raw.clone()) {
            return Ok(Self::UpdateDMRequestPartial(v));
        }
        if let Ok(v) = from_value::<UpdateGroupDMRequestPartial>(raw.clone()) {
            return Ok(Self::UpdateGroupDMRequestPartial(v));
        }
        if let Ok(v) = from_value::<UpdateGuildChannelRequestPartial>(raw.clone()) {
            return Ok(Self::UpdateGuildChannelRequestPartial(v));
        }
        if let Ok(v) = from_value::<UpdateThreadRequestPartial>(raw.clone()) {
            return Ok(Self::UpdateThreadRequestPartial(v));
        }
        Ok(Self::Unknown(raw))
    }
}

/// Union type generated for `UpdateGuildScheduledEvent.body`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateGuildScheduledEventBodyUnion {
    ExternalScheduledEventPatchRequestPartial(ExternalScheduledEventPatchRequestPartial),
    StageScheduledEventPatchRequestPartial(StageScheduledEventPatchRequestPartial),
    VoiceScheduledEventPatchRequestPartial(VoiceScheduledEventPatchRequestPartial),
    Unknown(Value),
}

impl Serialize for UpdateGuildScheduledEventBodyUnion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::ExternalScheduledEventPatchRequestPartial(v) => v.serialize(serializer),
            Self::StageScheduledEventPatchRequestPartial(v) => v.serialize(serializer),
            Self::VoiceScheduledEventPatchRequestPartial(v) => v.serialize(serializer),
            Self::Unknown(v) => v.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for UpdateGuildScheduledEventBodyUnion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        if let Ok(v) = from_value::<ExternalScheduledEventPatchRequestPartial>(raw.clone()) {
            return Ok(Self::ExternalScheduledEventPatchRequestPartial(v));
        }
        if let Ok(v) = from_value::<StageScheduledEventPatchRequestPartial>(raw.clone()) {
            return Ok(Self::StageScheduledEventPatchRequestPartial(v));
        }
        if let Ok(v) = from_value::<VoiceScheduledEventPatchRequestPartial>(raw.clone()) {
            return Ok(Self::VoiceScheduledEventPatchRequestPartial(v));
        }
        Ok(Self::Unknown(raw))
    }
}
