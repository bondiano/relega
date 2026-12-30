//! Live Tokio TCP + mutual TLS peer cluster driver.
//!
//! Connects the `#![no_std]` Sans-I/O [`relega_cluster::Replica`] state machine to:
//! - atomic `fsync`ed disk images ([`disk`]),
//! - mutual TLS 1.3 length-bounded framing ([`tls`], [`wire`]),
//! - deterministic SHA-256 HRW placement and SWIM peer membership ([`placement`]),
//! - multi-process quorum execution and live handoff ([`node`]), and
//! - external delivery with pre-send claims and `Unknown` reconciliation ([`delivery`]).

pub mod automigrate;
pub mod delivery;
pub mod discovery;
pub mod disk;
#[cfg(feature = "worker")]
pub mod entity;
pub mod node;
pub mod placement;
pub mod tls;
pub mod wire;
#[cfg(feature = "worker")]
pub mod worker;

pub use automigrate::{
    AutoMigrationConfig, AutoMigrationController, MigrationDecision, TriggerStatus, TurnSample,
};
pub use delivery::{
    DeliveryError, DeliveryId, DeliveryOutcome, EffectReceiver, ExternalDeliveryWorker,
    ReconcileRequest, Reconciliation, ReconciliationAuth,
};
pub use discovery::{
    DiscoveryError, DnsDiscoveryConfig, HostResolver, ResolvedSeeds, SeedEndpoint,
    TokioHostResolver, resolve_seed_endpoints,
};
pub use disk::{
    ClaimMutation, ClaimState, DiskClaimLog, DiskCrashPoint, DiskError, DiskReplicaStore,
};
#[cfg(feature = "worker")]
pub use entity::ClusterAggregate;
pub use node::{
    ClusterError, ClusterNode, ClusterTopology, HandoffReservationGrant, NodeConfig,
    PeerTopologyView, ShardTopology,
};
pub use placement::{
    Membership, NodeRole, PeerRecord, PeerState, owner_score, rank_candidates, shard_for_key,
};
pub use tls::{NodeTlsMaterial, TlsError, build_client_config, build_server_config};
pub use wire::{
    DEFAULT_MAX_FRAME_BYTES, FRAME_MAGIC, RpcBody, RpcResult, WIRE_VERSION, WireChatView,
    WireError, WireFrame,
};
#[cfg(feature = "worker")]
pub use worker::{ClusterOutboxCollector, ClusterStep, ClusterWorkerError, ClusterWorkerHost};
