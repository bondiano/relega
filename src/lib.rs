//! Relega is a typed Rust framework for building stateful multi-channel agents.
//!
//! A [program](bot::Program) defines how an agent responds to typed events.
//! Each [actor](bot::Actor) owns its state and handles one event at a time.
//! A [domain aggregate](domain::Aggregate) decides commands and applies facts
//! independently of the event source.
//!
//! Enable channel feature flags to compose the stacks you need:
//!
//! - `relega::core` (always available, `#![no_std]`): strictly channel-neutral actors,
//!   routing, scenes, commands, middleware, and domain aggregates (`use relega::core::prelude::*;`).
//! - `relega::prelude` (always available): clash-free umbrella prelude combining the neutral
//!   core, enabled shared layers (`runtime`, `flow`, `i18n`, `omni`), and channel facade modules.
//! - `telegram` (enabled by default): Telegram Bot API 10.5 client, DSLs, and runtime
//!   under `relega::telegram` (`use relega::telegram::prelude::*;`).
//! - `discord`: Native Discord API v10 stack (REST, Gateway v10, Components V2, Modals V2,
//!   DSLs, auto-defer 3s watchdog, cache) under `relega::discord` with zero Telegram
//!   dependencies (`use relega::discord::prelude::*;`).
//! - `omni`: Shared Omni-Channel actors spanning Telegram, Discord, and Web under
//!   `relega::omni` (`use relega::omni::prelude::*;`).
//! - `web`: Axum WebSocket realtime actors and `TopicHub` under `relega::web`
//!   (`use relega::web::prelude::*;`).
//! - Disable default features (`default-features = false`) for a `#![no_std]` neutral core
//!   with zero channel dependencies.

#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod core;
#[cfg(feature = "discord")]
pub mod discord;
#[cfg(feature = "omni")]
pub mod omni;
pub mod prelude;
#[cfg(feature = "telegram")]
pub mod telegram;
#[cfg(feature = "web")]
pub mod web;

// Neutral core exports (always available, including `#![no_std]`).
pub use crate::core::router;
pub use relega_core::command::{self, BotCommands, CommandOutcome, CommandTrigger};
pub use relega_core::scene::Scene;
#[cfg(feature = "std")]
pub use relega_core::scope;
pub use relega_core::{
    bot, domain, impl_scene, messaging, metadata, middleware, rate_limit, scene, translate, wait,
};
pub use relega_macros::{BotCommands, Scene, actor, t, t_plural};

#[cfg(feature = "a2a")]
pub use relega_a2a as a2a;
#[cfg(feature = "agent")]
pub use relega_agent as agent;
#[cfg(feature = "agui")]
pub use relega_agent::agui;
#[cfg(feature = "axum")]
pub use relega_axum as axum;
#[cfg(feature = "flow")]
pub use relega_flow as flow;
#[cfg(feature = "i18n")]
pub use relega_i18n as i18n;
#[cfg(feature = "mcp")]
pub use relega_mcp as mcp;
#[cfg(feature = "otel")]
pub use relega_otel as otel;
#[cfg(feature = "sandbox")]
pub use relega_sandbox as sandbox;
#[cfg(feature = "slack")]
pub use relega_slack as slack;
#[cfg(feature = "tokio")]
pub use relega_tokio as runtime;
#[cfg(feature = "voice")]
pub use relega_voice as voice;
