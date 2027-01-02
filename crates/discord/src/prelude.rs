//! Curated, clash-free prelude for everyday native Discord API v10 bots.
//!
//! Import with `use relega_discord::prelude::*;` (or `use relega::discord::prelude::*;`)
//! to bring the typed Discord router, interaction context, Components V2 / Modals V2 DSLs,
//! slash/context commands, permissions, Snowflakes, REST client, cache, and enabled
//! transport/gateway/dialog/i18n/axum helpers into scope.
//!
//! Synchronous blocking `ureq` helpers remain under `relega_discord::ureq` so enabling
//! both `reqwest` and `ureq` features never causes name collisions.

#[cfg(feature = "axum")]
pub use relega_axum::{
    DiscordEndpointConfig, DiscordPublicKey, DiscordSignatureError, VerifiedDiscordInteraction,
    discord_interactions_router, discord_webhook_events_router,
};
pub use relega_discord_cache::{CacheConfig, CacheResources, DiscordCache, InMemoryCache};
pub use relega_discord_client::{
    Client, ClientError, DiscordApiError, DiscordFile, Execute, Request, Transport,
};
#[cfg(feature = "gateway")]
pub use relega_discord_gateway::{
    GatewayEvent, GatewayHandle, OutboundCommand, ShardConfig, ShardGroup, ShardGroupConfig,
    ShardPlan, ShardRunner,
};
#[cfg(feature = "reqwest")]
pub use relega_discord_reqwest::{Discord, ReqwestTransport, discord, discord_bearer};
pub use relega_discord_types::{
    ApplicationId, ChannelId, EmojiId, GatewayDispatchKind, GatewayIntents, GuildId, InteractionId,
    MessageFlags, MessageId, Patch, Permissions, RoleId, Snowflake, UserId, WebhookId,
};
#[cfg(feature = "dialog")]
pub use relega_flow::discord_dialog::{
    DiscordDialogError, DiscordDialogForm, DiscordDialogScreen, DiscordDialogSession,
    DiscordDialogStore, DiscordDialogTransition, DiscordFormField, DiscordFormFieldKind,
    DiscordSubdialogFrame, DiscordWidgetRenderOptions, render_widgets_to_discord_children,
    render_widgets_to_discord_v2,
};
#[cfg(feature = "dialog")]
pub use relega_flow::widgets::{
    PortableButtonStyle, PortableSelectItem, PortableSelectMenu, PortableWidget,
    PortableWidgetButton, PortableWidgetLabels, PortableWidgetOutcome, PortableWidgetSet,
    PortableWidgetStore, PortableWidgetView,
};
#[cfg(feature = "i18n")]
pub use relega_i18n::discord::{
    build_discord_localizations, resolve_discord_locale, to_discord_locale,
};
#[cfg(feature = "i18n")]
pub use relega_i18n::{Catalog, I18nError, TranslateSource, t, t_plural};
pub use relega_macros::{
    ContextCommands, CustomId, DiscordModal, SlashChoice, SlashCommands, SlashSubCommands,
    discord_dialog, embed, md, ui,
};

pub use crate::command::{
    CommandKind, CommandParseError, ContextCommands, SlashArg, SlashChoice, SlashCommandSpec,
    SlashCommands, SlashOptionChoice, SlashOptionSpec, SlashOptionType, SlashSubCommands,
    sync_commands,
};
pub use crate::ctx::{
    Ctx, CtxError, DEFAULT_AUTO_DEFER_AFTER, HARD_INTERACTION_DEADLINE, ReplyOptions,
};
pub use crate::custom_id::{CustomId, CustomIdError, FencedCustomId};
pub use crate::entitlements::{
    Entitled, EntitlementCache, EntitlementInfo, MissingEntitlement, Sku, SkuId, check_entitlement,
};
pub use crate::hybrid::{
    HybridConfig, HybridCtx, HybridOrigin, PrefixContext, PrefixInvocation, PrefixToken,
    format_command_usage, parse_prefix_command, tokenize_prefix_args,
};
pub use crate::interaction::{
    AckState, Grant, InteractionAckMetrics, InteractionAckMetricsSnapshot, InteractionEnvelope,
    InteractionKind, MissingPermission,
};
pub use crate::markdown::{TimestampStyle, escape_markdown, split_message};
pub use crate::modal::{DiscordModal, ModalDecodeError, ModalFieldParse};
pub use crate::polls::{PollAnswerDraft, PollBuildError, PollBuilder, PollEmojiDraft};
pub use crate::router::{DiscordRouter, PrivilegedIntentError, RouteOutcome, WaitRegistry};
