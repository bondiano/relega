//! Portable key-value storage contracts, versioned sessions and [`SharedStore`],
//! atomic event reservations and manual replay, two-transaction [`DurableHost`]
//! contracts (outbox delivery, stream subscriptions, and durable schedules),
//! optional event sourcing with safe two-phase compaction, and deterministic
//! in-memory backends for testing without external database drivers.
//!
//! Concrete database drivers (such as `relega-sqlite`, `relega-postgres`, `relega-redis`)
//! implement [`KeyValueStore`] (and [`DurableHost`] for transactional backends) outside
//! this crate and run through [`conformance::verify_kv_backend`].

pub mod agent_memory;
pub mod blob;
pub mod clock;
pub mod conformance;
pub mod dedup;
pub mod durable;
pub mod event_sourcing;
pub mod execution;
pub mod executor;
pub mod file_cache;
pub mod kv;
pub mod schedule;
pub mod session;
pub mod workflow;

pub use agent_memory::{
    AgentMemoryStore, EmbeddingProvider, HybridSearchConfig, InMemoryAgentMemoryStore, MemoryEntry,
    MemoryFuture, MemoryProvenance, MemorySearchFilter, NoEmbeddings, cosine_similarity,
    decode_embedding_le, encode_embedding_le, format_pgvector, rrf_fuse, sanitize_fts5_query,
};
pub use blob::{
    BlobData, BlobFuture, BlobRef, BlobStore, BlobStoreError, DEFAULT_KV_BLOB_PREFIX,
    DEFAULT_MAX_BLOB_BYTES, DEFAULT_MEMORY_BLOB_CAPACITY, KvBlobStore, MemoryBlobStore,
};
pub use clock::{Clock, DynClock, ManualClock, SystemClock};
pub use conformance::{ScanOrder, VersionResetPolicy};
pub use dedup::{
    DedupError, DedupScope, DryRunEntry, DryRunReport, DryRunStatus, FailureLog, FailureMode,
    FailureRecord, LeaseToken, ManualReplayer, OperationLedger, ReplayOutcome, ReplayReport,
    ReservationStore, ReserveOutcome, scoped_key,
};
pub use durable::{
    AdmitOutcome, AdmitRequest, DURABLE_SNAPSHOT_FORMAT_VERSION, DurableActor, DurableDiagnostics,
    DurableEffectId, DurableError, DurableHost, DurableHostSnapshot, DurableImportReport,
    DurableReceipt, DurableReceiptSnapshot, DurableSnapshotParityReport, DurableStreamSnapshot,
    DurableSubscriptionSnapshot, DynDurableHost, EffectStatus, ExhaustedInboxInfo, FactSpec,
    InboxEntry, MemoryDurableHost, OutboxRecord, OutboxSpec, ReconcileAction,
    SnapshotAdmissionLevel, SnapshotReceiptStatus, StreamCheckpoint, StreamEvent,
    SubInFlightTracker, SubscriptionLagInfo, SubscriptionPoll, TurnCommit, TurnCommitKind,
    TurnFailure, UnknownEffectInfo, validate_stream_guard_facts,
};
pub use event_sourcing::{
    CheckpointState, CompactionReport, EventSourcedReplayEngine, EventSourcingError, FactCodec,
    ProjectionApplier, ProjectionReplayReport, PruneBoundaryPlan, ReplayResult, ReplaySnapshot,
    RetentionPolicy, SnapshotCodec, StreamRevisionGuard, SubscriberRetentionMode,
    VerifiedCheckpoint, address_stream_id, compute_prune_boundary, crc32_ieee, replay_aggregate,
    replay_fact_stream, validate_checkpoint_promotion,
};
pub use execution::{
    AwakeableId, AwakeableRecord, AwakeableRegistry, AwakeableStatus, DurableExecutionEnvelope,
    EXEC_AWAKEABLE_CODEC, EXEC_INPUT_CODEC, EXEC_RECONCILE_CODEC, EXEC_SLEEP_HANDLER,
    EXEC_START_CODEC, EXEC_TIMEOUT_HANDLER, ExecutionError, ExecutionStatus, StepJournal,
    StepReconcileAction, StepRecord, StepStatus,
};
pub use executor::{CommittedEntry, DynEntityExecutor, EntityExecutor, SubmitOutcome};
pub use file_cache::{
    CachedFileEntry, FileIdCache, FileIdCacheConfig, FileIdCacheKey, MediaCacheKey, sha256_hex,
};
pub use kv::{
    BackendErrorKind, CasExpected, CasOutcome, DISTRIBUTED_KV_CONTRACT, DistributedKvContract,
    DynKeyValueStore, FaultSchedule, FaultyStore, KeyValueStore, KvAtomicityScope,
    KvConsistencyModel, KvCursorPolicy, KvOperationContract, KvTtlClockModel, MemoryStore,
    NamespacedStore, ScanPage, StorageError, StoredValue, Version, validate_table_name,
};
pub use schedule::{
    AdmitDueReport, AdvancePlan, DueOccurrence, KvScheduleStore, LatePolicy, MissedRunPolicy,
    Recurrence, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord, ScheduleSpec,
    ScheduledCommandEnvelope, compute_advance_plan, decode_missed_policy, encode_missed_policy,
    format_occurrence_id,
};
pub use session::{
    CodecError, CorruptDataPolicy, EvictStatus, OwnerEpoch, PersistPolicy, ReadFailurePolicy,
    SessionCodec, SessionError, SessionHandle, SessionScope, SharedStore, StoreKey,
    VersionedSessionStore,
};
pub use workflow::{
    CompensationOutcome, CompensationRecord, ExternalSendRecord, ExternalSendStatus,
    PendingCommand, WorkflowDecision, WorkflowMachine, WorkflowState, WorkflowStatus,
};
