//! Discord Gateway v10, Voice Gateway v8, and Webhook Events metadata.
//!
//! Generated from `codegen/discord/gateway.json` — run `cargo relega discord-codegen`.

use alloc::string::{String, ToString as _};

/// Discord Gateway protocol version.
pub const GATEWAY_VERSION: u8 = 10;
/// Discord Voice Gateway protocol version.
pub const VOICE_GATEWAY_VERSION: u8 = 8;
/// Number of known Gateway v10 dispatch events.
pub const DISPATCH_EVENT_COUNT: usize = 79;

/// Discord Gateway v10 opcodes.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GatewayOpcode {
    /// `0` (receive): An event was dispatched.
    Dispatch,
    /// `1` (both): Fired periodically by the client to keep the connection alive.
    Heartbeat,
    /// `2` (send): Starts a new session during the initial handshake.
    Identify,
    /// `3` (send): Update the client's presence.
    PresenceUpdate,
    /// `4` (send): Used to join/leave or move between voice channels.
    VoiceStateUpdate,
    /// `6` (send): Resume a previous session that was disconnected.
    Resume,
    /// `7` (receive): You should attempt to reconnect and resume immediately.
    Reconnect,
    /// `8` (send): Request information about offline guild members in a large guild.
    RequestGuildMembers,
    /// `9` (receive): The session has been invalidated. You should reconnect and identify/resume accordingly.
    InvalidSession,
    /// `10` (receive): Sent immediately after connecting; contains the `heartbeat_interval` to use.
    Hello,
    /// `11` (receive): Sent in response to receiving a heartbeat to acknowledge that it has been received.
    HeartbeatAck,
    /// `31` (send): Request information about soundboard sounds in a set of guilds.
    RequestSoundboardSounds,
    /// `43` (send): Request channel status/voice info for a guild.
    RequestChannelInfo,
    /// Unrecognized opcode.
    Unknown(u8),
}

impl GatewayOpcode {
    /// Convert from numeric opcode.
    #[must_use]
    pub const fn from_u8(code: u8) -> Self {
        match code {
            0 => Self::Dispatch,
            1 => Self::Heartbeat,
            2 => Self::Identify,
            3 => Self::PresenceUpdate,
            4 => Self::VoiceStateUpdate,
            6 => Self::Resume,
            7 => Self::Reconnect,
            8 => Self::RequestGuildMembers,
            9 => Self::InvalidSession,
            10 => Self::Hello,
            11 => Self::HeartbeatAck,
            31 => Self::RequestSoundboardSounds,
            43 => Self::RequestChannelInfo,
            other => Self::Unknown(other),
        }
    }

    /// Convert to numeric opcode.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Dispatch => 0,
            Self::Heartbeat => 1,
            Self::Identify => 2,
            Self::PresenceUpdate => 3,
            Self::VoiceStateUpdate => 4,
            Self::Resume => 6,
            Self::Reconnect => 7,
            Self::RequestGuildMembers => 8,
            Self::InvalidSession => 9,
            Self::Hello => 10,
            Self::HeartbeatAck => 11,
            Self::RequestSoundboardSounds => 31,
            Self::RequestChannelInfo => 43,
            Self::Unknown(c) => c,
        }
    }
}

/// Discord Gateway WebSocket close codes (`4000..=4014`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GatewayCloseCode {
    /// Close code `4000` (reconnect=true, resume=true).
    UnknownError,
    /// Close code `4001` (reconnect=true, resume=true).
    UnknownOpcode,
    /// Close code `4002` (reconnect=true, resume=true).
    DecodeError,
    /// Close code `4003` (reconnect=true, resume=false).
    NotAuthenticated,
    /// Close code `4004` (reconnect=false, resume=false).
    AuthenticationFailed,
    /// Close code `4005` (reconnect=true, resume=true).
    AlreadyAuthenticated,
    /// Close code `4007` (reconnect=true, resume=false).
    InvalidSeq,
    /// Close code `4008` (reconnect=true, resume=true).
    RateLimited,
    /// Close code `4009` (reconnect=true, resume=false).
    SessionTimedOut,
    /// Close code `4010` (reconnect=false, resume=false).
    InvalidShard,
    /// Close code `4011` (reconnect=false, resume=false).
    ShardingRequired,
    /// Close code `4012` (reconnect=false, resume=false).
    InvalidApiVersion,
    /// Close code `4013` (reconnect=false, resume=false).
    InvalidIntents,
    /// Close code `4014` (reconnect=false, resume=false).
    DisallowedIntents,
    /// Other WebSocket close code.
    Unknown(u16),
}

impl GatewayCloseCode {
    /// Parse a numeric WebSocket close code.
    #[must_use]
    pub const fn from_u16(code: u16) -> Self {
        match code {
            4000 => Self::UnknownError,
            4001 => Self::UnknownOpcode,
            4002 => Self::DecodeError,
            4003 => Self::NotAuthenticated,
            4004 => Self::AuthenticationFailed,
            4005 => Self::AlreadyAuthenticated,
            4007 => Self::InvalidSeq,
            4008 => Self::RateLimited,
            4009 => Self::SessionTimedOut,
            4010 => Self::InvalidShard,
            4011 => Self::ShardingRequired,
            4012 => Self::InvalidApiVersion,
            4013 => Self::InvalidIntents,
            4014 => Self::DisallowedIntents,
            other => Self::Unknown(other),
        }
    }

    /// Returns `true` when the shard should reconnect after this close code.
    #[must_use]
    pub const fn should_reconnect(self) -> bool {
        match self {
            Self::UnknownError
            | Self::UnknownOpcode
            | Self::DecodeError
            | Self::NotAuthenticated
            | Self::AlreadyAuthenticated
            | Self::InvalidSeq
            | Self::RateLimited
            | Self::SessionTimedOut => true,
            Self::AuthenticationFailed
            | Self::InvalidShard
            | Self::ShardingRequired
            | Self::InvalidApiVersion
            | Self::InvalidIntents
            | Self::DisallowedIntents => false,
            Self::Unknown(code) => code < 4000,
        }
    }

    /// Returns `true` when the existing session may be resumed instead of re-identifying.
    #[must_use]
    pub const fn can_resume(self) -> bool {
        match self {
            Self::UnknownError
            | Self::UnknownOpcode
            | Self::DecodeError
            | Self::AlreadyAuthenticated
            | Self::RateLimited => true,
            Self::NotAuthenticated
            | Self::AuthenticationFailed
            | Self::InvalidSeq
            | Self::SessionTimedOut
            | Self::InvalidShard
            | Self::ShardingRequired
            | Self::InvalidApiVersion
            | Self::InvalidIntents
            | Self::DisallowedIntents => false,
            Self::Unknown(code) => code < 4000,
        }
    }
}

/// All 79 Discord Gateway v10 dispatch event kinds.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GatewayDispatchKind {
    /// `APPLICATION_COMMAND_PERMISSIONS_UPDATE`.
    ApplicationCommandPermissionsUpdate,
    /// `AUTO_MODERATION_ACTION_EXECUTION`.
    AutoModerationActionExecution,
    /// `AUTO_MODERATION_RULE_CREATE`.
    AutoModerationRuleCreate,
    /// `AUTO_MODERATION_RULE_DELETE`.
    AutoModerationRuleDelete,
    /// `AUTO_MODERATION_RULE_UPDATE`.
    AutoModerationRuleUpdate,
    /// `CHANNEL_CREATE`.
    ChannelCreate,
    /// `CHANNEL_DELETE`.
    ChannelDelete,
    /// `CHANNEL_INFO`.
    ChannelInfo,
    /// `CHANNEL_PINS_UPDATE`.
    ChannelPinsUpdate,
    /// `CHANNEL_UPDATE`.
    ChannelUpdate,
    /// `ENTITLEMENT_CREATE`.
    EntitlementCreate,
    /// `ENTITLEMENT_DELETE`.
    EntitlementDelete,
    /// `ENTITLEMENT_UPDATE`.
    EntitlementUpdate,
    /// `GUILD_AUDIT_LOG_ENTRY_CREATE`.
    GuildAuditLogEntryCreate,
    /// `GUILD_BAN_ADD`.
    GuildBanAdd,
    /// `GUILD_BAN_REMOVE`.
    GuildBanRemove,
    /// `GUILD_CREATE`.
    GuildCreate,
    /// `GUILD_DELETE`.
    GuildDelete,
    /// `GUILD_EMOJIS_UPDATE`.
    GuildEmojisUpdate,
    /// `GUILD_INTEGRATIONS_UPDATE`.
    GuildIntegrationsUpdate,
    /// `GUILD_MEMBER_ADD`.
    GuildMemberAdd,
    /// `GUILD_MEMBER_REMOVE`.
    GuildMemberRemove,
    /// `GUILD_MEMBERS_CHUNK`.
    GuildMembersChunk,
    /// `GUILD_MEMBER_UPDATE`.
    GuildMemberUpdate,
    /// `GUILD_ROLE_CREATE`.
    GuildRoleCreate,
    /// `GUILD_ROLE_DELETE`.
    GuildRoleDelete,
    /// `GUILD_ROLE_UPDATE`.
    GuildRoleUpdate,
    /// `GUILD_SCHEDULED_EVENT_CREATE`.
    GuildScheduledEventCreate,
    /// `GUILD_SCHEDULED_EVENT_DELETE`.
    GuildScheduledEventDelete,
    /// `GUILD_SCHEDULED_EVENT_UPDATE`.
    GuildScheduledEventUpdate,
    /// `GUILD_SCHEDULED_EVENT_USER_ADD`.
    GuildScheduledEventUserAdd,
    /// `GUILD_SCHEDULED_EVENT_USER_REMOVE`.
    GuildScheduledEventUserRemove,
    /// `GUILD_SOUNDBOARD_SOUND_CREATE`.
    GuildSoundboardSoundCreate,
    /// `GUILD_SOUNDBOARD_SOUND_DELETE`.
    GuildSoundboardSoundDelete,
    /// `GUILD_SOUNDBOARD_SOUNDS_UPDATE`.
    GuildSoundboardSoundsUpdate,
    /// `GUILD_SOUNDBOARD_SOUND_UPDATE`.
    GuildSoundboardSoundUpdate,
    /// `SOUNDBOARD_SOUNDS`.
    SoundboardSounds,
    /// `GUILD_STICKERS_UPDATE`.
    GuildStickersUpdate,
    /// `GUILD_UPDATE`.
    GuildUpdate,
    /// `INTEGRATION_CREATE`.
    IntegrationCreate,
    /// `INTEGRATION_DELETE`.
    IntegrationDelete,
    /// `INTEGRATION_UPDATE`.
    IntegrationUpdate,
    /// `INTERACTION_CREATE`.
    InteractionCreate,
    /// `INVITE_CREATE`.
    InviteCreate,
    /// `INVITE_DELETE`.
    InviteDelete,
    /// `MESSAGE_CREATE`.
    MessageCreate,
    /// `MESSAGE_DELETE`.
    MessageDelete,
    /// `MESSAGE_DELETE_BULK`.
    MessageDeleteBulk,
    /// `MESSAGE_POLL_VOTE_ADD`.
    MessagePollVoteAdd,
    /// `MESSAGE_POLL_VOTE_REMOVE`.
    MessagePollVoteRemove,
    /// `MESSAGE_REACTION_ADD`.
    MessageReactionAdd,
    /// `MESSAGE_REACTION_REMOVE`.
    MessageReactionRemove,
    /// `MESSAGE_REACTION_REMOVE_ALL`.
    MessageReactionRemoveAll,
    /// `MESSAGE_REACTION_REMOVE_EMOJI`.
    MessageReactionRemoveEmoji,
    /// `MESSAGE_UPDATE`.
    MessageUpdate,
    /// `PRESENCE_UPDATE`.
    PresenceUpdate,
    /// `RATE_LIMITED`.
    RateLimited,
    /// `READY`.
    Ready,
    /// `RESUMED`.
    Resumed,
    /// `STAGE_INSTANCE_CREATE`.
    StageInstanceCreate,
    /// `STAGE_INSTANCE_DELETE`.
    StageInstanceDelete,
    /// `STAGE_INSTANCE_UPDATE`.
    StageInstanceUpdate,
    /// `SUBSCRIPTION_CREATE`.
    SubscriptionCreate,
    /// `SUBSCRIPTION_DELETE`.
    SubscriptionDelete,
    /// `SUBSCRIPTION_UPDATE`.
    SubscriptionUpdate,
    /// `THREAD_CREATE`.
    ThreadCreate,
    /// `THREAD_DELETE`.
    ThreadDelete,
    /// `THREAD_LIST_SYNC`.
    ThreadListSync,
    /// `THREAD_MEMBERS_UPDATE`.
    ThreadMembersUpdate,
    /// `THREAD_MEMBER_UPDATE`.
    ThreadMemberUpdate,
    /// `THREAD_UPDATE`.
    ThreadUpdate,
    /// `TYPING_START`.
    TypingStart,
    /// `USER_UPDATE`.
    UserUpdate,
    /// `VOICE_CHANNEL_EFFECT_SEND`.
    VoiceChannelEffectSend,
    /// `VOICE_CHANNEL_START_TIME_UPDATE`.
    VoiceChannelStartTimeUpdate,
    /// `VOICE_CHANNEL_STATUS_UPDATE`.
    VoiceChannelStatusUpdate,
    /// `VOICE_SERVER_UPDATE`.
    VoiceServerUpdate,
    /// `VOICE_STATE_UPDATE`.
    VoiceStateUpdate,
    /// `WEBHOOKS_UPDATE`.
    WebhooksUpdate,
    /// Forward-compatible unknown dispatch event.
    Unknown(String),
}

impl GatewayDispatchKind {
    /// Parse from Discord `t` event string.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Self {
        match name {
            "APPLICATION_COMMAND_PERMISSIONS_UPDATE" => Self::ApplicationCommandPermissionsUpdate,
            "AUTO_MODERATION_ACTION_EXECUTION" => Self::AutoModerationActionExecution,
            "AUTO_MODERATION_RULE_CREATE" => Self::AutoModerationRuleCreate,
            "AUTO_MODERATION_RULE_DELETE" => Self::AutoModerationRuleDelete,
            "AUTO_MODERATION_RULE_UPDATE" => Self::AutoModerationRuleUpdate,
            "CHANNEL_CREATE" => Self::ChannelCreate,
            "CHANNEL_DELETE" => Self::ChannelDelete,
            "CHANNEL_INFO" => Self::ChannelInfo,
            "CHANNEL_PINS_UPDATE" => Self::ChannelPinsUpdate,
            "CHANNEL_UPDATE" => Self::ChannelUpdate,
            "ENTITLEMENT_CREATE" => Self::EntitlementCreate,
            "ENTITLEMENT_DELETE" => Self::EntitlementDelete,
            "ENTITLEMENT_UPDATE" => Self::EntitlementUpdate,
            "GUILD_AUDIT_LOG_ENTRY_CREATE" => Self::GuildAuditLogEntryCreate,
            "GUILD_BAN_ADD" => Self::GuildBanAdd,
            "GUILD_BAN_REMOVE" => Self::GuildBanRemove,
            "GUILD_CREATE" => Self::GuildCreate,
            "GUILD_DELETE" => Self::GuildDelete,
            "GUILD_EMOJIS_UPDATE" => Self::GuildEmojisUpdate,
            "GUILD_INTEGRATIONS_UPDATE" => Self::GuildIntegrationsUpdate,
            "GUILD_MEMBER_ADD" => Self::GuildMemberAdd,
            "GUILD_MEMBER_REMOVE" => Self::GuildMemberRemove,
            "GUILD_MEMBERS_CHUNK" => Self::GuildMembersChunk,
            "GUILD_MEMBER_UPDATE" => Self::GuildMemberUpdate,
            "GUILD_ROLE_CREATE" => Self::GuildRoleCreate,
            "GUILD_ROLE_DELETE" => Self::GuildRoleDelete,
            "GUILD_ROLE_UPDATE" => Self::GuildRoleUpdate,
            "GUILD_SCHEDULED_EVENT_CREATE" => Self::GuildScheduledEventCreate,
            "GUILD_SCHEDULED_EVENT_DELETE" => Self::GuildScheduledEventDelete,
            "GUILD_SCHEDULED_EVENT_UPDATE" => Self::GuildScheduledEventUpdate,
            "GUILD_SCHEDULED_EVENT_USER_ADD" => Self::GuildScheduledEventUserAdd,
            "GUILD_SCHEDULED_EVENT_USER_REMOVE" => Self::GuildScheduledEventUserRemove,
            "GUILD_SOUNDBOARD_SOUND_CREATE" => Self::GuildSoundboardSoundCreate,
            "GUILD_SOUNDBOARD_SOUND_DELETE" => Self::GuildSoundboardSoundDelete,
            "GUILD_SOUNDBOARD_SOUNDS_UPDATE" => Self::GuildSoundboardSoundsUpdate,
            "GUILD_SOUNDBOARD_SOUND_UPDATE" => Self::GuildSoundboardSoundUpdate,
            "SOUNDBOARD_SOUNDS" => Self::SoundboardSounds,
            "GUILD_STICKERS_UPDATE" => Self::GuildStickersUpdate,
            "GUILD_UPDATE" => Self::GuildUpdate,
            "INTEGRATION_CREATE" => Self::IntegrationCreate,
            "INTEGRATION_DELETE" => Self::IntegrationDelete,
            "INTEGRATION_UPDATE" => Self::IntegrationUpdate,
            "INTERACTION_CREATE" => Self::InteractionCreate,
            "INVITE_CREATE" => Self::InviteCreate,
            "INVITE_DELETE" => Self::InviteDelete,
            "MESSAGE_CREATE" => Self::MessageCreate,
            "MESSAGE_DELETE" => Self::MessageDelete,
            "MESSAGE_DELETE_BULK" => Self::MessageDeleteBulk,
            "MESSAGE_POLL_VOTE_ADD" => Self::MessagePollVoteAdd,
            "MESSAGE_POLL_VOTE_REMOVE" => Self::MessagePollVoteRemove,
            "MESSAGE_REACTION_ADD" => Self::MessageReactionAdd,
            "MESSAGE_REACTION_REMOVE" => Self::MessageReactionRemove,
            "MESSAGE_REACTION_REMOVE_ALL" => Self::MessageReactionRemoveAll,
            "MESSAGE_REACTION_REMOVE_EMOJI" => Self::MessageReactionRemoveEmoji,
            "MESSAGE_UPDATE" => Self::MessageUpdate,
            "PRESENCE_UPDATE" => Self::PresenceUpdate,
            "RATE_LIMITED" => Self::RateLimited,
            "READY" => Self::Ready,
            "RESUMED" => Self::Resumed,
            "STAGE_INSTANCE_CREATE" => Self::StageInstanceCreate,
            "STAGE_INSTANCE_DELETE" => Self::StageInstanceDelete,
            "STAGE_INSTANCE_UPDATE" => Self::StageInstanceUpdate,
            "SUBSCRIPTION_CREATE" => Self::SubscriptionCreate,
            "SUBSCRIPTION_DELETE" => Self::SubscriptionDelete,
            "SUBSCRIPTION_UPDATE" => Self::SubscriptionUpdate,
            "THREAD_CREATE" => Self::ThreadCreate,
            "THREAD_DELETE" => Self::ThreadDelete,
            "THREAD_LIST_SYNC" => Self::ThreadListSync,
            "THREAD_MEMBERS_UPDATE" => Self::ThreadMembersUpdate,
            "THREAD_MEMBER_UPDATE" => Self::ThreadMemberUpdate,
            "THREAD_UPDATE" => Self::ThreadUpdate,
            "TYPING_START" => Self::TypingStart,
            "USER_UPDATE" => Self::UserUpdate,
            "VOICE_CHANNEL_EFFECT_SEND" => Self::VoiceChannelEffectSend,
            "VOICE_CHANNEL_START_TIME_UPDATE" => Self::VoiceChannelStartTimeUpdate,
            "VOICE_CHANNEL_STATUS_UPDATE" => Self::VoiceChannelStatusUpdate,
            "VOICE_SERVER_UPDATE" => Self::VoiceServerUpdate,
            "VOICE_STATE_UPDATE" => Self::VoiceStateUpdate,
            "WEBHOOKS_UPDATE" => Self::WebhooksUpdate,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// Return the Discord `t` wire name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::ApplicationCommandPermissionsUpdate => "APPLICATION_COMMAND_PERMISSIONS_UPDATE",
            Self::AutoModerationActionExecution => "AUTO_MODERATION_ACTION_EXECUTION",
            Self::AutoModerationRuleCreate => "AUTO_MODERATION_RULE_CREATE",
            Self::AutoModerationRuleDelete => "AUTO_MODERATION_RULE_DELETE",
            Self::AutoModerationRuleUpdate => "AUTO_MODERATION_RULE_UPDATE",
            Self::ChannelCreate => "CHANNEL_CREATE",
            Self::ChannelDelete => "CHANNEL_DELETE",
            Self::ChannelInfo => "CHANNEL_INFO",
            Self::ChannelPinsUpdate => "CHANNEL_PINS_UPDATE",
            Self::ChannelUpdate => "CHANNEL_UPDATE",
            Self::EntitlementCreate => "ENTITLEMENT_CREATE",
            Self::EntitlementDelete => "ENTITLEMENT_DELETE",
            Self::EntitlementUpdate => "ENTITLEMENT_UPDATE",
            Self::GuildAuditLogEntryCreate => "GUILD_AUDIT_LOG_ENTRY_CREATE",
            Self::GuildBanAdd => "GUILD_BAN_ADD",
            Self::GuildBanRemove => "GUILD_BAN_REMOVE",
            Self::GuildCreate => "GUILD_CREATE",
            Self::GuildDelete => "GUILD_DELETE",
            Self::GuildEmojisUpdate => "GUILD_EMOJIS_UPDATE",
            Self::GuildIntegrationsUpdate => "GUILD_INTEGRATIONS_UPDATE",
            Self::GuildMemberAdd => "GUILD_MEMBER_ADD",
            Self::GuildMemberRemove => "GUILD_MEMBER_REMOVE",
            Self::GuildMembersChunk => "GUILD_MEMBERS_CHUNK",
            Self::GuildMemberUpdate => "GUILD_MEMBER_UPDATE",
            Self::GuildRoleCreate => "GUILD_ROLE_CREATE",
            Self::GuildRoleDelete => "GUILD_ROLE_DELETE",
            Self::GuildRoleUpdate => "GUILD_ROLE_UPDATE",
            Self::GuildScheduledEventCreate => "GUILD_SCHEDULED_EVENT_CREATE",
            Self::GuildScheduledEventDelete => "GUILD_SCHEDULED_EVENT_DELETE",
            Self::GuildScheduledEventUpdate => "GUILD_SCHEDULED_EVENT_UPDATE",
            Self::GuildScheduledEventUserAdd => "GUILD_SCHEDULED_EVENT_USER_ADD",
            Self::GuildScheduledEventUserRemove => "GUILD_SCHEDULED_EVENT_USER_REMOVE",
            Self::GuildSoundboardSoundCreate => "GUILD_SOUNDBOARD_SOUND_CREATE",
            Self::GuildSoundboardSoundDelete => "GUILD_SOUNDBOARD_SOUND_DELETE",
            Self::GuildSoundboardSoundsUpdate => "GUILD_SOUNDBOARD_SOUNDS_UPDATE",
            Self::GuildSoundboardSoundUpdate => "GUILD_SOUNDBOARD_SOUND_UPDATE",
            Self::SoundboardSounds => "SOUNDBOARD_SOUNDS",
            Self::GuildStickersUpdate => "GUILD_STICKERS_UPDATE",
            Self::GuildUpdate => "GUILD_UPDATE",
            Self::IntegrationCreate => "INTEGRATION_CREATE",
            Self::IntegrationDelete => "INTEGRATION_DELETE",
            Self::IntegrationUpdate => "INTEGRATION_UPDATE",
            Self::InteractionCreate => "INTERACTION_CREATE",
            Self::InviteCreate => "INVITE_CREATE",
            Self::InviteDelete => "INVITE_DELETE",
            Self::MessageCreate => "MESSAGE_CREATE",
            Self::MessageDelete => "MESSAGE_DELETE",
            Self::MessageDeleteBulk => "MESSAGE_DELETE_BULK",
            Self::MessagePollVoteAdd => "MESSAGE_POLL_VOTE_ADD",
            Self::MessagePollVoteRemove => "MESSAGE_POLL_VOTE_REMOVE",
            Self::MessageReactionAdd => "MESSAGE_REACTION_ADD",
            Self::MessageReactionRemove => "MESSAGE_REACTION_REMOVE",
            Self::MessageReactionRemoveAll => "MESSAGE_REACTION_REMOVE_ALL",
            Self::MessageReactionRemoveEmoji => "MESSAGE_REACTION_REMOVE_EMOJI",
            Self::MessageUpdate => "MESSAGE_UPDATE",
            Self::PresenceUpdate => "PRESENCE_UPDATE",
            Self::RateLimited => "RATE_LIMITED",
            Self::Ready => "READY",
            Self::Resumed => "RESUMED",
            Self::StageInstanceCreate => "STAGE_INSTANCE_CREATE",
            Self::StageInstanceDelete => "STAGE_INSTANCE_DELETE",
            Self::StageInstanceUpdate => "STAGE_INSTANCE_UPDATE",
            Self::SubscriptionCreate => "SUBSCRIPTION_CREATE",
            Self::SubscriptionDelete => "SUBSCRIPTION_DELETE",
            Self::SubscriptionUpdate => "SUBSCRIPTION_UPDATE",
            Self::ThreadCreate => "THREAD_CREATE",
            Self::ThreadDelete => "THREAD_DELETE",
            Self::ThreadListSync => "THREAD_LIST_SYNC",
            Self::ThreadMembersUpdate => "THREAD_MEMBERS_UPDATE",
            Self::ThreadMemberUpdate => "THREAD_MEMBER_UPDATE",
            Self::ThreadUpdate => "THREAD_UPDATE",
            Self::TypingStart => "TYPING_START",
            Self::UserUpdate => "USER_UPDATE",
            Self::VoiceChannelEffectSend => "VOICE_CHANNEL_EFFECT_SEND",
            Self::VoiceChannelStartTimeUpdate => "VOICE_CHANNEL_START_TIME_UPDATE",
            Self::VoiceChannelStatusUpdate => "VOICE_CHANNEL_STATUS_UPDATE",
            Self::VoiceServerUpdate => "VOICE_SERVER_UPDATE",
            Self::VoiceStateUpdate => "VOICE_STATE_UPDATE",
            Self::WebhooksUpdate => "WEBHOOKS_UPDATE",
            Self::Unknown(s) => s.as_str(),
        }
    }
}

/// Discord Voice Gateway v8 opcodes (including DAVE E2EE MLS transitions `21..=31`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoiceOpcode {
    /// Voice opcode `0` (send).
    Identify,
    /// Voice opcode `1` (send).
    SelectProtocol,
    /// Voice opcode `2` (receive).
    Ready,
    /// Voice opcode `3` (send).
    Heartbeat,
    /// Voice opcode `4` (receive).
    SessionDescription,
    /// Voice opcode `5` (both).
    Speaking,
    /// Voice opcode `6` (receive).
    HeartbeatAck,
    /// Voice opcode `7` (send).
    Resume,
    /// Voice opcode `8` (receive).
    Hello,
    /// Voice opcode `9` (receive).
    Resumed,
    /// Voice opcode `11` (receive).
    ClientsConnect,
    /// Voice opcode `13` (receive).
    ClientDisconnect,
    /// Voice opcode `15` (send).
    MediaSinkWants,
    /// Voice opcode `21` (receive).
    DavePrepareTransition,
    /// Voice opcode `22` (receive).
    DaveExecuteTransition,
    /// Voice opcode `23` (send).
    DaveTransitionReady,
    /// Voice opcode `24` (receive).
    DavePrepareEpoch,
    /// Voice opcode `25` (receive).
    DaveMlsExternalSender,
    /// Voice opcode `26` (send).
    DaveMlsKeyPackage,
    /// Voice opcode `27` (receive).
    DaveMlsProposals,
    /// Voice opcode `28` (send).
    DaveMlsCommitWelcome,
    /// Voice opcode `29` (receive).
    DaveMlsAnnounceCommitTransition,
    /// Voice opcode `30` (receive).
    DaveMlsWelcome,
    /// Voice opcode `31` (send).
    DaveMlsInvalidCommitWelcome,
    /// Unknown voice opcode.
    Unknown(u8),
}

impl VoiceOpcode {
    /// Convert from numeric voice opcode.
    #[must_use]
    pub const fn from_u8(code: u8) -> Self {
        match code {
            0 => Self::Identify,
            1 => Self::SelectProtocol,
            2 => Self::Ready,
            3 => Self::Heartbeat,
            4 => Self::SessionDescription,
            5 => Self::Speaking,
            6 => Self::HeartbeatAck,
            7 => Self::Resume,
            8 => Self::Hello,
            9 => Self::Resumed,
            11 => Self::ClientsConnect,
            13 => Self::ClientDisconnect,
            15 => Self::MediaSinkWants,
            21 => Self::DavePrepareTransition,
            22 => Self::DaveExecuteTransition,
            23 => Self::DaveTransitionReady,
            24 => Self::DavePrepareEpoch,
            25 => Self::DaveMlsExternalSender,
            26 => Self::DaveMlsKeyPackage,
            27 => Self::DaveMlsProposals,
            28 => Self::DaveMlsCommitWelcome,
            29 => Self::DaveMlsAnnounceCommitTransition,
            30 => Self::DaveMlsWelcome,
            31 => Self::DaveMlsInvalidCommitWelcome,
            other => Self::Unknown(other),
        }
    }

    /// Convert to numeric voice opcode.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Identify => 0,
            Self::SelectProtocol => 1,
            Self::Ready => 2,
            Self::Heartbeat => 3,
            Self::SessionDescription => 4,
            Self::Speaking => 5,
            Self::HeartbeatAck => 6,
            Self::Resume => 7,
            Self::Hello => 8,
            Self::Resumed => 9,
            Self::ClientsConnect => 11,
            Self::ClientDisconnect => 13,
            Self::MediaSinkWants => 15,
            Self::DavePrepareTransition => 21,
            Self::DaveExecuteTransition => 22,
            Self::DaveTransitionReady => 23,
            Self::DavePrepareEpoch => 24,
            Self::DaveMlsExternalSender => 25,
            Self::DaveMlsKeyPackage => 26,
            Self::DaveMlsProposals => 27,
            Self::DaveMlsCommitWelcome => 28,
            Self::DaveMlsAnnounceCommitTransition => 29,
            Self::DaveMlsWelcome => 30,
            Self::DaveMlsInvalidCommitWelcome => 31,
            Self::Unknown(c) => c,
        }
    }
}

/// Discord Voice Gateway v8 close codes (including `4017` `DaveRequired`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoiceCloseCode {
    /// Voice close code `4001` (reconnect=false).
    UnknownOpcode,
    /// Voice close code `4002` (reconnect=true).
    FailedToDecodePayload,
    /// Voice close code `4003` (reconnect=false).
    NotAuthenticated,
    /// Voice close code `4004` (reconnect=false).
    AuthenticationFailed,
    /// Voice close code `4005` (reconnect=false).
    AlreadyAuthenticated,
    /// Voice close code `4006` (reconnect=true).
    SessionNoLongerValid,
    /// Voice close code `4009` (reconnect=true).
    SessionTimeout,
    /// Voice close code `4011` (reconnect=false).
    ServerNotFound,
    /// Voice close code `4012` (reconnect=false).
    UnknownProtocol,
    /// Voice close code `4014` (reconnect=false).
    Disconnected,
    /// Voice close code `4015` (reconnect=true).
    VoiceServerCrashed,
    /// Voice close code `4016` (reconnect=false).
    UnknownEncryptionMode,
    /// Voice close code `4017` (reconnect=false).
    DaveRequired,
    /// Voice close code `4020` (reconnect=false).
    BadRequest,
    /// Voice close code `4021` (reconnect=false).
    DisconnectedRateLimited,
    /// Voice close code `4022` (reconnect=false).
    DisconnectedCallTerminated,
    /// Unknown voice close code.
    Unknown(u16),
}

impl VoiceCloseCode {
    /// Parse numeric voice close code.
    #[must_use]
    pub const fn from_u16(code: u16) -> Self {
        match code {
            4001 => Self::UnknownOpcode,
            4002 => Self::FailedToDecodePayload,
            4003 => Self::NotAuthenticated,
            4004 => Self::AuthenticationFailed,
            4005 => Self::AlreadyAuthenticated,
            4006 => Self::SessionNoLongerValid,
            4009 => Self::SessionTimeout,
            4011 => Self::ServerNotFound,
            4012 => Self::UnknownProtocol,
            4014 => Self::Disconnected,
            4015 => Self::VoiceServerCrashed,
            4016 => Self::UnknownEncryptionMode,
            4017 => Self::DaveRequired,
            4020 => Self::BadRequest,
            4021 => Self::DisconnectedRateLimited,
            4022 => Self::DisconnectedCallTerminated,
            other => Self::Unknown(other),
        }
    }

    /// Returns `true` when the voice connection should attempt reconnection.
    #[must_use]
    pub const fn should_reconnect(self) -> bool {
        match self {
            Self::FailedToDecodePayload
            | Self::SessionNoLongerValid
            | Self::SessionTimeout
            | Self::VoiceServerCrashed => true,
            Self::UnknownOpcode
            | Self::NotAuthenticated
            | Self::AuthenticationFailed
            | Self::AlreadyAuthenticated
            | Self::ServerNotFound
            | Self::UnknownProtocol
            | Self::Disconnected
            | Self::UnknownEncryptionMode
            | Self::DaveRequired
            | Self::BadRequest
            | Self::DisconnectedRateLimited
            | Self::DisconnectedCallTerminated => false,
            Self::Unknown(code) => code < 4000,
        }
    }
}

/// Application Webhook Event types delivered over HTTP with Ed25519 signatures.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ApplicationWebhookEventKind {
    /// `APPLICATION_AUTHORIZED`.
    ApplicationAuthorized,
    /// `APPLICATION_DEAUTHORIZED`.
    ApplicationDeauthorized,
    /// `ENTITLEMENT_CREATE`.
    EntitlementCreate,
    /// `ENTITLEMENT_UPDATE`.
    EntitlementUpdate,
    /// `ENTITLEMENT_DELETE`.
    EntitlementDelete,
    /// `QUEST_USER_ENROLLMENT`.
    QuestUserEnrollment,
    /// Forward-compatible unknown webhook event.
    Unknown(String),
}

impl ApplicationWebhookEventKind {
    /// Parse from wire event type string.
    #[must_use]
    pub fn from_wire_name(name: &str) -> Self {
        match name {
            "APPLICATION_AUTHORIZED" => Self::ApplicationAuthorized,
            "APPLICATION_DEAUTHORIZED" => Self::ApplicationDeauthorized,
            "ENTITLEMENT_CREATE" => Self::EntitlementCreate,
            "ENTITLEMENT_UPDATE" => Self::EntitlementUpdate,
            "ENTITLEMENT_DELETE" => Self::EntitlementDelete,
            "QUEST_USER_ENROLLMENT" => Self::QuestUserEnrollment,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// Wire event string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::ApplicationAuthorized => "APPLICATION_AUTHORIZED",
            Self::ApplicationDeauthorized => "APPLICATION_DEAUTHORIZED",
            Self::EntitlementCreate => "ENTITLEMENT_CREATE",
            Self::EntitlementUpdate => "ENTITLEMENT_UPDATE",
            Self::EntitlementDelete => "ENTITLEMENT_DELETE",
            Self::QuestUserEnrollment => "QUEST_USER_ENROLLMENT",
            Self::Unknown(s) => s.as_str(),
        }
    }
}
