//! Pure `#![no_std]` + `alloc` Discord API v10 data models and protocol metadata.
//!
//! Generated from `codegen/discord/openapi.json` (552 schemas, 250 REST operations)
//! and `codegen/discord/gateway.json` (79 Gateway v10 dispatch events, Voice v8,
//! and Application Webhook Events), paired with hand-crafted ergonomic primitives:
//! [`Snowflake`] typed IDs, three-state [`Patch`], [`Permissions`], [`GatewayIntents`],
//! [`MessageFlags`], and strongly typed Components V2 / Modals V2 trees.

#![no_std]

extern crate alloc;

pub mod components;
pub mod flags;
pub mod gateway;
pub mod generated;
pub mod intents;
pub mod patch;
pub mod permissions;
pub mod snowflake;
pub mod voice;
pub mod webhook_events;

pub use flags::{
    ApplicationFlags, AttachmentFlags, ChannelFlags, GuildMemberFlags, MessageFlags, RoleFlags,
    UserFlags,
};
pub use generated::gateway_info::{
    ApplicationWebhookEventKind, DISPATCH_EVENT_COUNT, GATEWAY_VERSION, GatewayCloseCode,
    GatewayDispatchKind, GatewayOpcode, VOICE_GATEWAY_VERSION, VoiceCloseCode, VoiceOpcode,
};
pub use generated::method_info::{
    AuthMode, DISCORD_API_VERSION, DISCORD_OPENAPI_VERSION, HttpMethod, MajorParamKind,
    OPERATION_COUNT, OPERATIONS, OperationMeta, SCHEMA_COUNT, is_idempotent, operation_meta,
};
pub use generated::models;
pub use intents::GatewayIntents;
pub use patch::Patch;
pub use permissions::Permissions;
pub use snowflake::{
    ApplicationId, AttachmentId, AutoModRuleId, ChannelId, CommandId, EmojiId, EntitlementId,
    GuildId, InteractionId, LobbyId, MessageId, RoleId, ScheduledEventId, SkuId, Snowflake,
    SnowflakeParseError, SoundId, StageInstanceId, StickerId, UserId, WebhookId,
};
