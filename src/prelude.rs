//! Umbrella clash-free prelude for multi-channel and transport-agnostic Relega apps.
//!
//! Always available (including `#![no_std]` with `default-features = false`).
//!
//! Combines [`crate::core::prelude`] with:
//! - Enabled Relega facade modules (`telegram`, `discord`, `omni`, `web`, `runtime`, `flow`,
//!   `i18n`) — deliberately omitting bare `core` and `axum` so glob imports never shadow
//!   Rust's `core` crate or an application's direct `axum` dependency.
//! - Strictly additive, non-colliding shared layers (`runtime`, neutral `flow`, `i18n`,
//!   and `omni`) when their feature flags are enabled.
//!
//! Channel-specific types with colliding names (`Ctx`, `CtxError`, `Client`, `ClientError`,
//! `Request`, `Execute`, `User`, `Message`, Discord's `Grant`, etc.) stay scoped inside
//! their channel facades and preludes:
//! - Telegram bots: `use relega::telegram::prelude::*;`
//! - Discord bots: `use relega::discord::prelude::*;`
//! - Omni-channel bots: `use relega::omni::prelude::*;`
//! - WebSocket actors: `use relega::web::prelude::*;`
//! - Strictly `#![no_std]` core only: `use relega::core::prelude::*;`

pub use crate::core::prelude::*;

#[cfg(feature = "discord")]
pub use crate::discord;
#[cfg(feature = "flow")]
pub use crate::flow;
#[cfg(feature = "i18n")]
pub use crate::i18n;
#[cfg(feature = "omni")]
pub use crate::omni;
#[cfg(feature = "tokio")]
pub use crate::runtime;
#[cfg(feature = "telegram")]
pub use crate::telegram;
#[cfg(feature = "web")]
pub use crate::web;

#[cfg(feature = "storage")]
pub use relega_tokio::DurableActors;
#[cfg(feature = "tokio")]
pub use relega_tokio::{
    ActorSystem, Actors, CloseReason, Registry, SubscriptionGuard, Ticket, TimeoutLayer, TopicHub,
    TopicSubscriber, handler_timeout, shutdown_signal,
};

#[cfg(feature = "flow")]
pub use relega_flow::{
    Flow, FlowAction, FlowBuilder, FlowEngine, FlowError, FlowOutcome, FlowRegistry, FlowStep,
    FlowStore, KvFlowStore, StepId,
};

#[cfg(feature = "fluent")]
pub use relega_i18n::FluentCatalog;
#[cfg(feature = "i18n")]
pub use relega_i18n::{Catalog, I18nError};

#[cfg(feature = "omni")]
pub use relega_omni::prelude::*;
