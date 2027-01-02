//! High-level ergonomic Discord API v10 bot facade for Relega.
//!
//! Built 100% on Relega's native Discord stack (`relega-discord-types`, `relega-discord-client`,
//! `relega-discord-ratelimit`, `relega-discord-gateway`, `relega-discord-cache`, and optional
//! `relega-discord-reqwest`, `relega-discord-ureq`, `relega-axum`, `relega-i18n`, `relega-flow`),
//! with zero Telegram dependencies.

pub mod command;
pub mod ctx;
pub mod custom_id;
pub mod entitlements;
pub mod hybrid;
pub mod interaction;
pub mod markdown;
pub mod modal;
pub mod polls;
pub mod prelude;
pub mod router;

#[cfg(feature = "axum")]
pub use relega_axum as axum;
#[cfg(feature = "activities")]
pub use relega_discord_activities as activities;
pub use relega_discord_cache as cache;
pub use relega_discord_client as client;
#[cfg(feature = "gateway")]
pub use relega_discord_gateway as gateway;
#[cfg(feature = "reqwest")]
pub use relega_discord_reqwest as reqwest;
pub use relega_discord_types as types;
#[cfg(feature = "ureq")]
pub use relega_discord_ureq as ureq;
#[cfg(feature = "voice")]
pub use relega_discord_voice as voice;
#[cfg(feature = "dialog")]
pub use relega_flow::discord_dialog as flow_dialog;
#[cfg(feature = "i18n")]
pub use relega_i18n as i18n;
pub use relega_macros::{
    ContextCommands, CustomId, DiscordModal, SlashChoice, SlashCommands, SlashSubCommands,
    discord_dialog, embed, md, ui,
};

pub use command::{
    CommandKind, CommandParseError, ContextCommands, SlashArg, SlashChoice, SlashCommandSpec,
    SlashCommands, SlashOptionChoice, SlashOptionSpec, SlashOptionType, SlashSubCommands,
    sync_commands,
};
pub use ctx::{Ctx, CtxError, DEFAULT_AUTO_DEFER_AFTER, HARD_INTERACTION_DEADLINE, ReplyOptions};
pub use custom_id::{CustomId, CustomIdError, FencedCustomId};
pub use entitlements::{
    Entitled, EntitlementCache, EntitlementInfo, MissingEntitlement, Sku, SkuId, check_entitlement,
};
pub use hybrid::{
    HybridConfig, HybridCtx, HybridOrigin, PrefixContext, PrefixInvocation, PrefixToken,
    format_command_usage, parse_prefix_command, tokenize_prefix_args,
};
pub use interaction::{
    AckState, Grant, InteractionAckMetrics, InteractionAckMetricsSnapshot, InteractionEnvelope,
    InteractionKind, MissingPermission,
};
pub use markdown::{TimestampStyle, escape_markdown, split_message};
pub use modal::{DiscordModal, ModalDecodeError, ModalFieldParse};
pub use polls::{PollAnswerDraft, PollBuildError, PollBuilder, PollEmojiDraft};
pub use router::{DiscordRouter, PrivilegedIntentError, RouteOutcome, WaitRegistry};
