//! Thin Axum 0.8 adapters for Relega Telegram webhooks (`feature = "telegram"`, default)
//! and transport-agnostic realtime WebSocket actors (`feature = "ws"`, zero Telegram deps
//! when `default-features = false`).

#[cfg(feature = "telegram")]
mod telegram_webhook;
#[cfg(feature = "ws")]
pub mod ws;

#[cfg(feature = "telegram")]
pub use telegram_webhook::{
    TrustedProxyIpExtractor, WebhookIpFilter, WebhookRouterConfig,
    handle_multi_bot_webhook_request_with_config, handle_webhook_request,
    handle_webhook_request_with_config, is_telegram_webhook_ip, multi_bot_webhook_router,
    multi_bot_webhook_router_with_config, webhook_router, webhook_router_with_config,
};
