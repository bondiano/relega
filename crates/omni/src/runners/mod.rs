//! Live opt-in channel runners connecting one shared [`crate::OmniRuntime`] to real
//! Telegram Long Polling (`telegram-runner`), Discord Gateway (`discord-runner`), and
//! Axum WebSocket / HTTP (`web-axum`).

#[cfg(feature = "discord-runner")]
pub mod discord;
#[cfg(feature = "telegram-runner")]
pub mod telegram;
#[cfg(feature = "web-axum")]
pub mod web;
