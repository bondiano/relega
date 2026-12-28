//! Relega is a typed Rust framework for building stateful agents.
//!
//! A [program](bot::Program) defines how an agent responds to typed events.
//! Each [actor](bot::Actor) owns its state and handles one event at a time.
//! A [domain aggregate](domain::Aggregate) decides commands and applies facts
//! independently of the event source. Local actors and [entities](domain::Entity)
//! keep state in memory. The separate `relega-cluster` simulator exercises
//! handoff and failure recovery with virtual disks.
//!
//! This facade includes the Telegram adapter and a standalone [client].
//! For application events without Telegram, use `relega-core` and optionally
//! `relega-tokio` with default features disabled on both crates.
//!
//! Disable default features for bare-metal targets. The application supplies
//! a global allocator and a transport for the [client].
//!
//! # Telegram Bot API example
//!
//! ```
//! use relega::method_info::is_idempotent;
//! use relega::update_info::UpdateKind;
//! use relega::ChatId;
//!
//! let chat = ChatId::from(123_456_789_i64);
//! assert_eq!(chat.to_string(), "123456789");
//! assert!(is_idempotent("getUpdates"));
//! assert!(!is_idempotent("sendMessage"));
//! assert_eq!(UpdateKind::from_field_name("message"), Some(UpdateKind::Message));
//! ```

#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
pub mod business;
#[cfg(feature = "std")]
pub mod command_args;
#[cfg(feature = "std")]
pub mod ctx;
#[cfg(feature = "std")]
pub mod deep_link_api;
pub mod prelude;
#[cfg(feature = "std")]
pub mod reply;
#[cfg(feature = "tokio")]
pub mod runner;
mod text_scene;
#[cfg(feature = "std")]
mod wait_choice;

#[cfg(feature = "std")]
pub use ctx::{BotError, BotResult, Ctx, CtxError, OutgoingText};
#[cfg(feature = "axum")]
pub use relega_axum as axum;
pub use relega_client as client;
#[cfg(feature = "std")]
pub use relega_client::DynClient;
pub use relega_core::album;
pub use relega_core::command::{self, BotCommands, CommandOutcome, CommandTrigger};
pub use relega_core::deep_link;
pub use relega_core::extensions;
pub use relega_core::format;
pub use relega_core::keyboard;
pub use relega_core::metadata;
pub use relega_core::middleware;
pub use relega_core::rate_limit;
pub use relega_core::reactions;
pub use relega_core::rich;
pub use relega_core::roles;
pub use relega_core::scene::Scene;
#[cfg(feature = "std")]
pub use relega_core::scope;
pub use relega_core::session;
pub use relega_core::text;
pub use relega_core::translate;
pub use relega_core::update;
pub use relega_core::{Error, bot, domain, impl_scene, parse_allowed_updates, router, scene, wait};
#[cfg(feature = "flow")]
pub use relega_flow as flow;
#[cfg(feature = "i18n")]
pub use relega_i18n as i18n;
pub use relega_macros::{BotCommands, CallbackData, Scene, actor, t, t_plural};
#[cfg(feature = "reqwest")]
pub use relega_reqwest::{ReqwestTransport, Telegram, TransportError as ReqwestError, telegram};
#[cfg(feature = "tokio")]
pub use relega_tokio as runtime;
pub use relega_types::method_info::BOT_API_VERSION;
pub use relega_types::{
    ChatId, ParseMode, RenderedText, TaggedVariant, TelegramEnvironment, method_info, model,
    target, update_info,
};
#[cfg(feature = "ureq")]
pub use relega_ureq::{
    Telegram as SyncTelegram, TransportError as UreqError, UreqTransport, telegram as telegram_sync,
};
#[cfg(feature = "webapp")]
pub use relega_webapp as webapp;
#[cfg(feature = "tokio")]
pub use runner::{HandlerActionExt, PollingApp, SessionScope, run_polling_program};
#[cfg(all(feature = "tokio", feature = "reqwest"))]
pub use runner::{polling, polling_from_env, polling_from_env_with_session, polling_with_session};
pub use text_scene::{text_scene, text_scene_with};
#[cfg(feature = "std")]
pub use wait_choice::ChoicePrompt;
