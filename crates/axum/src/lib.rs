//! Thin Axum 0.8 adapters for Relega Telegram webhooks (`feature = "telegram"`, default),
//! Discord HTTP Interactions & Webhook Events (`feature = "discord"`, zero Telegram deps),
//! and transport-agnostic realtime WebSocket actors (`feature = "ws"`).

#[cfg(feature = "discord")]
pub mod discord;
#[cfg(feature = "telegram")]
mod telegram_webhook;
#[cfg(feature = "ws")]
pub mod ws;

#[cfg(feature = "discord")]
pub use discord::{
    DiscordEndpointConfig, DiscordPublicKey, DiscordSignatureError, VerifiedDiscordInteraction,
    discord_interactions_router, discord_webhook_events_router, verify_discord_signature,
};
#[cfg(feature = "telegram")]
pub use telegram_webhook::{
    TrustedProxyIpExtractor, WebhookIpFilter, WebhookRouterConfig,
    handle_multi_bot_webhook_request_with_config, handle_webhook_request,
    handle_webhook_request_with_config, is_telegram_webhook_ip, multi_bot_webhook_router,
    multi_bot_webhook_router_with_config, webhook_router, webhook_router_with_config,
};
