//! Relega is a typed Rust framework for building stateful multi-channel agents.
//!
//! A [program](bot::Program) defines how an agent responds to typed events.
//! Each [actor](bot::Actor) owns its state and handles one event at a time.
//! A [domain aggregate](domain::Aggregate) decides commands and applies facts
//! independently of the event source.
//!
//! Enable channel feature flags to compose the stacks you need:
//!
//! - `telegram` (enabled by default): Telegram Bot API 10.5 client, DSLs, and runtime
//!   under `relega::telegram` (also re-exported at the root for ergonomic single-channel bots).
//! - `discord`: Native Discord API v10 stack (REST, Gateway v10, Components V2, Modals V2,
//!   DSLs, auto-defer 3s watchdog, cache) under `relega::discord` with zero Telegram dependencies.
//! - `web`: Axum WebSocket realtime actors and `TopicHub` under `relega::web`.
//! - Disable default features (`default-features = false`) for a `#![no_std]` neutral core
//!   with zero channel dependencies.

#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(all(feature = "telegram", feature = "std"))]
pub mod business;
#[cfg(all(feature = "telegram", feature = "std"))]
pub mod command_args;
#[cfg(all(feature = "telegram", feature = "std"))]
pub mod ctx;
#[cfg(all(feature = "telegram", feature = "std"))]
pub mod deep_link_api;
#[cfg(feature = "discord")]
pub mod discord;
#[cfg(feature = "omni")]
pub mod omni;
#[cfg(feature = "telegram")]
pub mod prelude;
#[cfg(all(feature = "telegram", feature = "std"))]
pub mod reply;
#[cfg(all(feature = "telegram", feature = "tokio"))]
pub mod runner;
#[cfg(feature = "telegram")]
pub mod telegram;
#[cfg(feature = "telegram")]
mod text_scene;
#[cfg(all(feature = "telegram", feature = "std"))]
mod wait_choice;
#[cfg(feature = "web")]
pub mod web;

// Neutral core exports (always available, including `#![no_std]`).
pub use relega_core::command::{self, BotCommands, CommandOutcome, CommandTrigger};
pub use relega_core::metadata;
pub use relega_core::middleware;
pub use relega_core::rate_limit;
pub use relega_core::scene::Scene;
#[cfg(feature = "std")]
pub use relega_core::scope;
pub use relega_core::translate;
pub use relega_core::{bot, domain, impl_scene, router, scene, wait};
pub use relega_macros::{BotCommands, CallbackData, Scene, actor, t, t_plural};

#[cfg(feature = "axum")]
pub use relega_axum as axum;
#[cfg(feature = "flow")]
pub use relega_flow as flow;
#[cfg(feature = "i18n")]
pub use relega_i18n as i18n;
#[cfg(feature = "tokio")]
pub use relega_tokio as runtime;

// Telegram channel re-exports at the facade root for ergonomic Telegram bots.
#[cfg(all(feature = "telegram", feature = "std"))]
pub use ctx::{BotError, BotResult, Ctx, CtxError, OutgoingText};
#[cfg(feature = "telegram")]
pub use relega_core::Error;
#[cfg(feature = "telegram")]
pub use relega_core::album;
#[cfg(feature = "telegram")]
pub use relega_core::deep_link;
#[cfg(feature = "telegram")]
pub use relega_core::extensions;
#[cfg(feature = "telegram")]
pub use relega_core::format;
#[cfg(feature = "telegram")]
pub use relega_core::keyboard;
#[cfg(feature = "telegram")]
pub use relega_core::parse_allowed_updates;
#[cfg(feature = "telegram")]
pub use relega_core::reactions;
#[cfg(feature = "telegram")]
pub use relega_core::rich;
#[cfg(feature = "telegram")]
pub use relega_core::roles;
#[cfg(feature = "telegram")]
pub use relega_core::session;
#[cfg(feature = "telegram")]
pub use relega_core::text;
#[cfg(feature = "telegram")]
pub use relega_core::update;
#[cfg(feature = "telegram")]
pub use relega_telegram_client as client;
#[cfg(all(feature = "telegram", feature = "std"))]
pub use relega_telegram_client::DynClient;
#[cfg(feature = "reqwest")]
pub use relega_telegram_reqwest::{
    ReqwestTransport, Telegram, TransportError as ReqwestError, telegram,
};
#[cfg(feature = "telegram")]
pub use relega_telegram_types::method_info::BOT_API_VERSION;
#[cfg(feature = "telegram")]
pub use relega_telegram_types::{
    ChatId, ParseMode, RenderedText, TaggedVariant, TelegramEnvironment, method_info, model,
    target, update_info,
};
#[cfg(feature = "ureq")]
pub use relega_telegram_ureq::{
    Telegram as SyncTelegram, TransportError as UreqError, UreqTransport, telegram as telegram_sync,
};
#[cfg(feature = "webapp")]
pub use relega_telegram_webapp as webapp;
#[cfg(all(feature = "telegram", feature = "tokio"))]
pub use runner::{HandlerActionExt, PollingApp, SessionScope, run_polling_program};
#[cfg(all(feature = "telegram", feature = "tokio", feature = "reqwest"))]
pub use runner::{polling, polling_from_env, polling_from_env_with_session, polling_with_session};
#[cfg(feature = "telegram")]
pub use text_scene::{text_scene, text_scene_with};
#[cfg(all(feature = "telegram", feature = "std"))]
pub use wait_choice::ChoicePrompt;
