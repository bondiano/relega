//! Discord Gateway v10 Sans-I/O state machine, transport decompression, sharding
//! coordinator, and Tokio WebSocket runner.
//!
//! Architecture splits pure protocol logic from network I/O:
//! - [`fsm`] implements the deterministic [`ShardFsm`] handling `HELLO`, jittered
//!   heartbeats, ACK watchdog zombie detection, `IDENTIFY`, `RESUME` over
//!   `resume_gateway_url`, `RECONNECT`, `INVALID_SESSION`, close code matrix
//!   (`4000..=4014`), and the 120-command / 60s outbound rate limiter.
//! - [`compress`] implements bounded pure-Rust `zlib-stream` and `zstd-stream`
//!   transport decompression.
//! - [`shard`] implements [`ShardPlan`], [`ShardCoordinator`], and [`LocalShardCoordinator`]
//!   enforcing Discord's `shard_id % max_concurrency` 5-second bucket spacing.
//! - [`driver`] drives one [`ShardRunner`] or a full [`ShardGroup`] over `tokio-tungstenite`.

pub mod compress;
pub mod driver;
pub mod fsm;
pub mod shard;

pub use compress::{CompressionError, TransportCompression, TransportDecompressor};
pub use driver::{GatewayHandle, OutboundCommand, ShardGroup, ShardGroupConfig, ShardRunner};
pub use fsm::{
    DEFAULT_GATEWAY_URL, DEFAULT_OUTBOUND_LIMIT_PER_MIN, GatewayAction, GatewayError, GatewayEvent,
    HeartbeatReserve, ReconnectReason, ShardConfig, ShardFsm, ShardState,
};
pub use shard::{LocalShardCoordinator, ShardCoordinator, ShardPlan};
