//! Realtime WebSocket channel facade (`feature = "web"`).
//!
//! Re-exports Axum WebSocket replay-before-live topic streaming and actor pub/sub
//! primitives without pulling Telegram or Discord channel dependencies.
//!
//! Import `use relega::web::prelude::*;` for the self-contained WebSocket actor stack.

pub use relega_axum::ws;
pub use relega_tokio::hub;

/// Curated, self-contained prelude for realtime WebSocket actors and topic streaming.
pub mod prelude {
    pub use crate::core::prelude::*;

    pub use relega_axum::ws::{
        InitialFrames, WsConfig, WsOut, health_router, inspector_router, json_response,
        serve_topic_ws, verify_localhost_origin,
    };
    pub use relega_tokio::{
        ActorSystem, Actors, CloseReason, Registry, SubscriptionGuard, Ticket, TopicHub,
        TopicSubscriber, shutdown_signal,
    };
}
