//! Bifrost-style `redb` materialized shard storage engine, replicated [`ClusterDurableHost`],
//! streaming MVCC snapshots (>50 MiB), HRW dirty-key worker discovery (`ClusterWorkerPool`),
//! Metadata Shard 0 routing epochs, online shard split/merge ([`OnlineShardManager`]),
//! cluster-coordinated auto-migration ([`ClusterMigrationCoordinator`]), and cross-shard
//! Two-Phase-Hold [`DurableSagaCoordinator`] for Relega clusters.

pub mod archive;
pub mod host;
#[cfg(feature = "distributed-kv")]
pub mod kv;
pub mod metadata;
pub mod protocol;
mod redb_apply;
pub mod redb_engine;
pub mod saga;
pub mod split;
pub mod telemetry;

pub use archive::{
    ARCHIVE_SNAPSHOT_FORMAT_VERSION, ArchiveError, ArchiveFuture, ArchiveManager, ArchivedWalEntry,
    InMemoryArchiveStore, LocalFsArchiveStore, SnapshotArchiveStore, SnapshotManifest,
    WalSegmentManifest, verify_snapshot_bytes, verify_wal_segment_bytes,
};
pub use host::{ClusterDurableHost, ClusterWorkerPool};
#[cfg(feature = "distributed-kv")]
pub use kv::{ClusterKvConfig, ClusterKvStore, CursorTopologyPolicy};
pub use metadata::{
    ClusterMigrationCoordinator, METADATA_LOG_NAMESPACE, METADATA_SHARD_ID, MetadataClient,
    MetadataOp, MetadataQuery, MetadataReply, MetadataState, MigrationLeaseRecord, RoutingTable,
    ShardDescriptor, ShardEpoch, ShardId, ShardState, WireMigrationLeaseOutcome,
    is_valid_split_key, range_contains,
};
pub use protocol::{
    DIRTY_FLAG_INBOX, DIRTY_FLAG_OUTBOX, DIRTY_FLAG_TIMER, DURABLE_LOG_NAMESPACE,
    RetentionPruneReport, ShardFence, ShardRedirectHint, ShardRouter,
};
pub use redb_engine::{RedbDurabilityMode, RedbShardStore, StoreError};
pub use saga::{
    CrossShardTransfer, DurableSagaCoordinator, LEDGER_TURN_CODEC, LedgerAccountClient,
    LedgerAccountState, LedgerOp, PendingHold, SAGA_TIMEOUT_HANDLER, SAGA_TURN_CODEC, SagaError,
    SagaOutcome, SagaPhase, TransferSagaState,
};
pub use split::{ManagedVoterHandle, OnlineShardManager};
pub use telemetry::{
    StoreMetricsSnapshot, render_store_prometheus_metrics, store_metrics_snapshot,
};
