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
pub use reproducer::{
    CASE_REVOKED_ACCESS_DELAYED_INTERNAL_NOTE, INCIDENT_EXPORT_VERSION, IncidentCompleteness,
    IncidentExport, IncidentExternalOutcome, IncidentInput, ReproducerGenerationError,
    export_actor_reproducer, export_cluster_reproducer, generate_observer_rust_reproducer,
    redact_sensitive_json, validate_incident_export,
};
