//! Transport-agnostic JSON wire DTOs, cluster topology views, and deterministic
//! Rust reproducer formatters shared by `relega-inspect`, `relega-cluster-net`,
//! `relega-observer`, and browser WASM builds.

pub mod cluster;
#[cfg(feature = "wire")]
pub mod reproducer;
#[cfg(feature = "wire")]
pub mod wire;

pub use cluster::{ClusterTopology, PeerTopologyView, ShardTopology};
#[cfg(feature = "wire")]
pub use reproducer::{export_actor_reproducer, export_cluster_reproducer};
