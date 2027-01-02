//! Embeddable admin HTTP, JSON, and SSE introspection server for Relega actors,
//! durable turn hosts, and cluster nodes.
//!
//! Designed to bind on loopback (`127.0.0.1:9091`) or a Unix domain socket, stay
//! read-only by default (`allow_mutations = false`), scrub sensitive fields before
//! serialization, and route every state mutation strictly through the target actor's
//! own mailbox with optimistic `expected_revision` verification.

mod audit;
mod backend;
pub mod codec;
pub mod drain;
pub mod reproducer;
mod server;
pub mod wire;

pub use backend::{
    AgentInspectBackend, ChannelsInspectBackend, InspectFuture, SupportDeliveryInspectBackend,
};
pub use codec::{
    InspectCodec, InspectKey, JsonInspectCodec, ReadOnlyJsonCodec, apply_json_merge_patch,
    redact_sensitive_keys,
};
pub use drain::{DrainCliError, run_drain_http};
pub use reproducer::{export_actor_reproducer, export_cluster_reproducer};
pub use server::{InspectConfig, InspectHandle, InspectHost};
