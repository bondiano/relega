//! Realtime WebSocket channel facade (`feature = "web"`).
//!
//! Re-exports Axum WebSocket replay-before-live topic streaming and actor pub/sub
//! primitives without pulling Telegram or Discord channel dependencies.

pub use relega_axum::ws;
pub use relega_tokio::hub;
