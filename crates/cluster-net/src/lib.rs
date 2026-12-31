//! Live Tokio TCP + mutual TLS peer cluster driver.
//!
//! Connects the `#![no_std]` Sans-I/O [`relega_cluster::Replica`] state machine to:
//! - atomic `fsync`ed disk images with shared group-commit writer pool ([`disk`]),
//! - mutual TLS 1.3 length-bounded compact binary v3 framing ([`tls`], [`wire`]),
//! - pluggable [`transport::PeerTransport`] and [`disk::ClusterFs`] DI abstractions,
//! - deterministic SHA-256 HRW placement and SWIM peer membership ([`placement`]),
//! - pipelined Multi-Paxos with leader forwarding, quorum `ReadIndex`, and live handoff ([`node`]), and
//! - external delivery with consensus-replicated pre-send claims and `Unknown` reconciliation ([`delivery`]).

pub mod automigrate;
pub mod config;
pub mod delivery;
pub mod discovery;
pub mod disk;
#[cfg(feature = "worker")]
pub mod entity;
pub mod node;
pub mod opaque;
pub mod placement;
pub mod tls;
pub mod transport;
pub mod wire;
#[cfg(feature = "worker")]
pub mod worker;

pub use automigrate::{
    AutoMigrationConfig, AutoMigrationController, MigrationCoordinatorFuture, MigrationDecision,
    MigrationLeaseCoordinator, MigrationLeaseOutcome, TriggerStatus, TurnSample,
};
pub use config::{
    ClusterEnvConfig, ClusterEnvError, parse_pod_ordinal_node_id, parse_seed_endpoints,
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
    ClaimMutation, ClaimState, ClusterFs, DiskClaimLog, DiskCrashPoint, DiskError,
    DiskReplicaStore, DiskWriterPool, NodeGroupWal, StdClusterFs,
};
#[cfg(feature = "worker")]
pub use entity::ClusterAggregate;
pub use node::{
    ClusterError, ClusterNode, ClusterTopology, DrainReport, HandoffReservationGrant, NodeConfig,
    PeerTopologyView, ShardTopology,
};
pub use opaque::{OpaqueSnapshotChunk, OpaqueStateEngine};
pub use placement::{
    Membership, NodeRole, PeerRecord, PeerState, owner_score, rank_candidates, shard_for_key,
};
pub use tls::{
    NodeTlsMaterial, ReloadableTlsMaterial, TlsError, build_client_config, build_server_config,
    decode_pem_blocks, encode_pem_block,
};
pub use transport::{
    BoxedPeerStream, PeerListener, PeerStream, PeerTransport, TokioTcpTransport, TransportFuture,
};
pub use wire::{
    DEFAULT_MAX_FRAME_BYTES, DEFAULT_WIRE_CAPABILITIES, FRAME_MAGIC, MAX_SUPPORTED_WIRE_VERSION,
    MIN_SUPPORTED_WIRE_VERSION, RpcBody, RpcResult, WIRE_CAP_BINARY_V3, WIRE_CAP_PIPELINING,
    WIRE_CAP_READ_INDEX, WIRE_CAP_STREAM_SNAPSHOT, WIRE_VERSION, WireChatView, WireError,
    WireFrame, negotiate_wire_version,
};
#[cfg(feature = "worker")]
pub use worker::{ClusterOutboxCollector, ClusterStep, ClusterWorkerError, ClusterWorkerHost};
