//! Serializable replicated-log command and linearizable `ReadIndex` query protocol
//! for `relega-cluster-store`.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::time::Duration;

use relega_cluster::NodeId;
use relega_cluster_net::shard_for_key;
use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
use relega_storage::{
    AdmitDueReport, AdmitOutcome, CasExpected, CasOutcome, CompactionReport, DueOccurrence,
    DurableActor, DurableDiagnostics, DurableEffectId, DurableError, DurableHostSnapshot,
    DurableReceipt, EffectStatus, InboxEntry, OutboxRecord, ReconcileAction, ReplaySnapshot,
    ScheduleOp, ScheduleRecord, ScheduleSpec, StoredValue, StreamCheckpoint, StreamEvent,
    StreamRevisionGuard, SubscriptionPoll, TurnCommit, TurnCommitKind, VerifiedCheckpoint, Version,
};
use serde::{Deserialize, Serialize};

use crate::metadata::{MetadataQuery, MetadataReply};

/// Stable `Command::OpaqueLog` namespace tag (`"RELD"`) owned by `relega-cluster-store`.
pub const DURABLE_LOG_NAMESPACE: u64 = 0x5245_4C44;

/// Dirty-key bitmask flag: address has at least one pending (non-exhausted) inbox entry.
pub const DIRTY_FLAG_INBOX: u8 = 1 << 0;
/// Dirty-key bitmask flag: address has at least one `Pending` or `Claimed` outbox effect.
pub const DIRTY_FLAG_OUTBOX: u8 = 1 << 1;
/// Dirty-key bitmask flag: address has an active durable schedule due or scheduled.
pub const DIRTY_FLAG_TIMER: u8 = 1 << 2;

/// Tx2 appends facts on the actor shard. Use that same key for queries, subscription
/// updates and range migration, without changing the persistent stream identifier.
pub(crate) fn stream_routing_key(stream_id: &str) -> Cow<'_, str> {
    if let Some(address) = stream_id.strip_prefix("es:") {
        return Cow::Borrowed(address);
    }
    if let Some(key) = stream_id.strip_prefix("stream:") {
        // DurableActors omits the default "actor:" prefix. Namespaced IDs
        // and DurableRunner normally include the entire address.
        if key.contains(':') {
            return Cow::Borrowed(key);
        }
        return Cow::Owned(format!("actor:{key}"));
    }
    Cow::Borrowed(stream_id)
}

/// Deterministic mapping from actor/stream keys to active cluster shard IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShardRouter {
    shards: Vec<usize>,
}

impl ShardRouter {
    /// Construct a router over the given non-empty list of shard IDs (deduplicated & sorted).
    ///
    /// # Panics
    ///
    /// Panics if `shards` is empty.
    #[must_use]
    pub fn new(shards: impl Into<Vec<usize>>) -> Self {
        let mut shards = shards.into();
        shards.sort_unstable();
        shards.dedup();
        assert!(
            !shards.is_empty(),
            "ShardRouter requires at least one shard"
        );
        Self { shards }
    }

    /// Single-shard router targeting shard `0`.
    #[must_use]
    pub fn single(shard: usize) -> Self {
        Self {
            shards: vec![shard],
        }
    }

    /// All configured shard IDs in ascending order.
    #[must_use]
    pub fn shards(&self) -> &[usize] {
        &self.shards
    }

    /// Deterministic shard owning `address`.
    #[must_use]
    pub fn shard_for_address(&self, address: &str) -> usize {
        if self.shards.len() == 1 {
            return self.shards[0];
        }
        let bucket = usize::from(shard_for_key(address));
        self.shards[bucket % self.shards.len()]
    }

    /// Deterministic shard owning `stream_id`.
    ///
    /// Per-address event streams and `DurableActors` streams co-locate with their actor
    /// so `complete_turn_guarded` + `StreamRevisionGuard` execute inside one shard slot.
    #[must_use]
    pub fn shard_for_stream(&self, stream_id: &str) -> usize {
        self.shard_for_address(&stream_routing_key(stream_id))
    }
}

/// Summary of one deterministic background retention pruning sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionPruneReport {
    /// Expired completed/rejected receipts deleted.
    pub pruned_receipts: usize,
    /// Delivered outbox rows deleted.
    pub pruned_delivered_outbox: usize,
    /// Inactive schedules deleted.
    pub pruned_inactive_schedules: usize,
    /// Old domain operation keys trimmed when above cap.
    pub pruned_domain_ops: usize,
}

/// Serializable wire mirror of [`TurnCommitKind`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WireTurnCommitKind {
    /// Commit snapshot, facts, effects, and optional domain op key.
    Commit {
        /// Snapshot schema version.
        schema_version: u32,
        /// Serialized actor snapshot.
        next_snapshot: Vec<u8>,
        /// Optional cached reply.
        cached_reply: Option<Vec<u8>>,
        /// Optional unique domain operation key.
        operation_key: Option<(String, Vec<u8>)>,
        /// Committed stream facts.
        facts: Vec<relega_storage::FactSpec>,
        /// Ordered outbound effects.
        effects: Vec<relega_storage::OutboxSpec>,
    },
    /// Terminal business refusal.
    Reject {
        /// Cached typed refusal bytes.
        cached_rejection: Vec<u8>,
    },
}

impl From<TurnCommitKind> for WireTurnCommitKind {
    fn from(kind: TurnCommitKind) -> Self {
        match kind {
            TurnCommitKind::Commit {
                schema_version,
                next_snapshot,
                cached_reply,
                operation_key,
                facts,
                effects,
            } => Self::Commit {
                schema_version,
                next_snapshot,
                cached_reply,
                operation_key,
                facts,
                effects,
            },
            TurnCommitKind::Reject { cached_rejection } => Self::Reject { cached_rejection },
        }
    }
}

/// Serializable wire mirror of [`TurnCommit`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireTurnCommit {
    /// Target actor address.
    pub address: String,
    /// Expected inbox head sequence.
    pub expected_seq: u64,
    /// Expected actor revision.
    pub expected_revision: u64,
    /// Owner identifier.
    pub owner_id: String,
    /// Owner epoch.
    pub owner_epoch: u64,
    /// Commit or reject kind.
    pub kind: WireTurnCommitKind,
    /// Optional receipt TTL in milliseconds.
    pub receipt_ttl_ms: Option<u64>,
}

impl From<TurnCommit> for WireTurnCommit {
    fn from(commit: TurnCommit) -> Self {
        Self {
            address: commit.address,
            expected_seq: commit.expected_seq,
            expected_revision: commit.expected_revision,
            owner_id: commit.owner_id,
            owner_epoch: commit.owner_epoch,
            kind: commit.kind.into(),
            receipt_ttl_ms: commit
                .receipt_ttl
                .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
        }
    }
}

/// Serializable mirror of [`StreamRevisionGuard`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireStreamGuard {
    /// Stream identifier.
    pub stream_id: String,
    /// Expected revision.
    pub expected_revision: u64,
}

impl From<&StreamRevisionGuard> for WireStreamGuard {
    fn from(g: &StreamRevisionGuard) -> Self {
        Self {
            stream_id: g.stream_id.clone(),
            expected_revision: g.expected_revision,
        }
    }
}

/// Serializable mirror of [`DeliveryPolicy`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum WireDeliveryPolicy {
    /// Best-effort (rejected on durable admission).
    BestEffort,
    /// At-least-once.
    AtLeastOnce,
    /// Effectively-once.
    EffectivelyOnce,
}

impl From<DeliveryPolicy> for WireDeliveryPolicy {
    fn from(p: DeliveryPolicy) -> Self {
        match p {
            DeliveryPolicy::BestEffort => Self::BestEffort,
            DeliveryPolicy::AtLeastOnce => Self::AtLeastOnce,
            DeliveryPolicy::EffectivelyOnce => Self::EffectivelyOnce,
        }
    }
}

impl From<WireDeliveryPolicy> for DeliveryPolicy {
    fn from(p: WireDeliveryPolicy) -> Self {
        match p {
            WireDeliveryPolicy::BestEffort => Self::BestEffort,
            WireDeliveryPolicy::AtLeastOnce => Self::AtLeastOnce,
            WireDeliveryPolicy::EffectivelyOnce => Self::EffectivelyOnce,
        }
    }
}

/// Serializable mirror of [`AdmissionLevel`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum WireAdmissionLevel {
    /// In-memory.
    Memory,
    /// Local disk.
    LocalDisk,
    /// Replicated quorum log.
    Quorum,
}

impl From<AdmissionLevel> for WireAdmissionLevel {
    fn from(l: AdmissionLevel) -> Self {
        match l {
            AdmissionLevel::Memory => Self::Memory,
            AdmissionLevel::LocalDisk => Self::LocalDisk,
            AdmissionLevel::Quorum => Self::Quorum,
        }
    }
}

impl From<WireAdmissionLevel> for AdmissionLevel {
    fn from(l: WireAdmissionLevel) -> Self {
        match l {
            WireAdmissionLevel::Memory => Self::Memory,
            WireAdmissionLevel::LocalDisk => Self::LocalDisk,
            WireAdmissionLevel::Quorum => Self::Quorum,
        }
    }
}

/// Serializable mirror of [`AckStatus`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum WireAckStatus {
    /// Accepted into durable inbox.
    Accepted {
        /// Admission durability level.
        level: WireAdmissionLevel,
        /// Assigned inbox sequence.
        seq: u64,
    },
    /// Committed turn.
    Committed {
        /// Completed sequence.
        seq: u64,
    },
    /// Terminal business refusal.
    Rejected {
        /// Refused sequence.
        seq: u64,
    },
    /// Outbound effect delivered.
    Delivered,
    /// Ambiguous external send outcome.
    Unknown,
}

impl From<AckStatus> for WireAckStatus {
    fn from(s: AckStatus) -> Self {
        match s {
            AckStatus::Accepted { level, seq } => Self::Accepted {
                level: level.into(),
                seq,
            },
            AckStatus::Committed { seq } => Self::Committed { seq },
            AckStatus::Rejected { seq } => Self::Rejected { seq },
            AckStatus::Delivered => Self::Delivered,
            AckStatus::Unknown => Self::Unknown,
        }
    }
}

impl From<WireAckStatus> for AckStatus {
    fn from(s: WireAckStatus) -> Self {
        match s {
            WireAckStatus::Accepted { level, seq } => Self::Accepted {
                level: level.into(),
                seq,
            },
            WireAckStatus::Committed { seq } => Self::Committed { seq },
            WireAckStatus::Rejected { seq } => Self::Rejected { seq },
            WireAckStatus::Delivered => Self::Delivered,
            WireAckStatus::Unknown => Self::Unknown,
        }
    }
}

/// Serializable mirror of [`AdmitOutcome`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WireAdmitOutcome {
    /// Fresh admission accepted.
    Accepted {
        /// Durability level (`ReplicatedDisk`).
        level: WireAdmissionLevel,
        /// Assigned inbox sequence.
        seq: u64,
    },
    /// Duplicate receipt matched.
    Duplicate {
        /// Original sequence.
        seq: u64,
        /// Current status.
        status: WireAckStatus,
        /// Cached outcome bytes if completed.
        cached_outcome: Option<Vec<u8>>,
    },
}

impl From<WireAdmitOutcome> for AdmitOutcome {
    fn from(o: WireAdmitOutcome) -> Self {
        match o {
            WireAdmitOutcome::Accepted { level, seq } => Self::Accepted {
                level: level.into(),
                seq,
            },
            WireAdmitOutcome::Duplicate {
                seq,
                status,
                cached_outcome,
            } => Self::Duplicate {
                seq,
                status: status.into(),
                cached_outcome,
            },
        }
    }
}

/// Serializable mirror of [`DurableReceipt`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireDurableReceipt {
    /// Scoped receipt key.
    pub receipt_key: String,
    /// Target address.
    pub address: String,
    /// Assigned sequence.
    pub seq: u64,
    /// Current status.
    pub status: WireAckStatus,
    /// Cached reply or refusal.
    pub cached_outcome: Option<Vec<u8>>,
    /// Optional monotonic source ID.
    pub source_id: Option<i64>,
}

impl From<WireDurableReceipt> for DurableReceipt {
    fn from(r: WireDurableReceipt) -> Self {
        Self {
            receipt_key: r.receipt_key,
            address: r.address,
            seq: r.seq,
            status: r.status.into(),
            cached_outcome: r.cached_outcome,
            source_id: r.source_id,
        }
    }
}

/// Serializable mirror of [`SubscriptionPoll`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WireSubscriptionPoll {
    /// Contiguous committed events.
    Events(Vec<StreamEvent>),
    /// Compaction gap requiring checkpoint resynchronization.
    Gap {
        /// Expected next position.
        expected_next: u64,
        /// Earliest retained position.
        earliest_available: u64,
        /// Latest committed position.
        latest_position: u64,
        /// Verified active checkpoint snapshot if available.
        checkpoint: Option<StreamCheckpoint>,
    },
}

impl From<WireSubscriptionPoll> for SubscriptionPoll {
    fn from(p: WireSubscriptionPoll) -> Self {
        match p {
            WireSubscriptionPoll::Events(evs) => Self::Events(evs),
            WireSubscriptionPoll::Gap {
                expected_next,
                earliest_available,
                latest_position,
                checkpoint,
            } => Self::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available,
                    latest_position,
                },
                checkpoint,
            },
        }
    }
}

/// Serializable mirror of [`CompactionReport`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireCompactionReport {
    /// Active checkpoint generation used.
    pub checkpoint_generation: u64,
    /// Active checkpoint position.
    pub checkpoint_position: u64,
    /// Pruned event count.
    pub pruned_events: usize,
    /// Resulting earliest retained position.
    pub earliest_pos: u64,
    /// True if audit retention floor clamped pruning.
    pub retained_by_audit: bool,
    /// True if active subscriber cursor clamped pruning.
    pub retained_by_subscribers: bool,
}

impl From<WireCompactionReport> for CompactionReport {
    fn from(r: WireCompactionReport) -> Self {
        Self {
            checkpoint_generation: r.checkpoint_generation,
            checkpoint_position: r.checkpoint_position,
            pruned_events: r.pruned_events,
            earliest_pos: r.earliest_pos,
            retained_by_audit: r.retained_by_audit,
            retained_by_subscribers: r.retained_by_subscribers,
        }
    }
}

/// Serializable mirror of [`AdmitDueReport`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WireAdmitDueReport {
    /// Admitted schedule occurrences.
    pub admitted: Vec<DueOccurrence>,
    /// Deferred schedule IDs whose inbox was full.
    pub deferred_full: Vec<String>,
}

impl From<WireAdmitDueReport> for AdmitDueReport {
    fn from(r: WireAdmitDueReport) -> Self {
        Self {
            admitted: r.admitted,
            deferred_full: r.deferred_full,
        }
    }
}

/// Serializable mirror of [`ReplaySnapshot`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WireReplaySnapshot {
    /// All checkpoints for stream.
    pub checkpoints: Vec<VerifiedCheckpoint>,
    /// Earliest retained event position.
    pub earliest_pos: u64,
    /// Latest committed event position.
    pub latest_pos: u64,
    /// Retained events.
    pub events: Vec<StreamEvent>,
}

impl From<WireReplaySnapshot> for ReplaySnapshot {
    fn from(r: WireReplaySnapshot) -> Self {
        Self {
            checkpoints: r.checkpoints,
            earliest_pos: r.earliest_pos,
            latest_pos: r.latest_pos,
            events: r.events,
        }
    }
}

/// Serializable mirror of [`DurableError`] returned inside consensus/query replies.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum WireDurableError {
    /// Storage backend error.
    Storage(String),
    /// Storage corruption error.
    Corruption(String),
    /// Unsupported delivery policy.
    UnsupportedPolicy(WireDeliveryPolicy),
    /// Inbox full.
    InboxFull,
    /// Receipt payload or address conflict.
    Conflict,
    /// Stale owner or epoch.
    StaleOwner,
    /// Expected sequence or revision mismatch.
    SequenceMismatch,
    /// Stream revision conflict.
    StreamRevisionConflict {
        /// Expected revision.
        expected: u64,
        /// Actual revision.
        actual: u64,
    },
    /// Invalid checkpoint.
    CheckpointInvalid(String),
    /// Duplicate domain operation key.
    DuplicateOperationKey,
    /// Outbox blocked by unresolved `Unknown` effect.
    BlockedByUnknown(DurableEffectId),
    /// Record not found.
    NotFound,
    /// Unauthorized operator action.
    Unauthorized,
    /// Out-of-order subscription acknowledgment.
    OutOfOrderAck,
    /// Subscription in-flight limit reached.
    InFlightLimit,
    /// Invalid argument.
    InvalidArgument(String),
    /// Shard routing epoch or key range changed (online split/merge/rebalance); client should
    /// refresh Metadata Shard 0 and retry against the authoritative shard.
    ShardMoved {
        /// Suggested target shard ID.
        shard: u32,
        /// Target or latest known shard epoch.
        epoch: u64,
        /// Voter hint for the target shard.
        hint_voters: Vec<NodeId>,
    },
    /// Caller/node clock lagged behind the shard's replicated KV logical clock floor by more
    /// than the configured maximum backward clock skew bound (`K04`).
    ClockSkew {
        /// Caller-supplied wall-clock timestamp in epoch milliseconds.
        observed_ms: u64,
        /// Replicated monotonic KV logical clock floor on the shard.
        logical_floor_ms: u64,
        /// Configured maximum tolerated backward clock skew in milliseconds.
        max_skew_ms: u64,
    },
}

/// Optional redirect target attached to a [`ShardFence`] after an online split or merge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardRedirectHint {
    /// Inclusive lower bound of the moved range.
    pub range_lo: Vec<u8>,
    /// Exclusive upper bound of the moved range.
    pub range_hi: Vec<u8>,
    /// Target shard now owning `[range_lo, range_hi)`.
    pub target_shard: u32,
    /// Target shard epoch.
    pub target_epoch: u64,
    /// Voters hosting `target_shard`.
    pub target_voters: Vec<NodeId>,
}

/// Replicated per-shard epoch and key-range fence enforced inside `redb` apply/query transactions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardFence {
    /// Numeric shard ID owning this fence.
    pub shard_id: u32,
    /// Current shard routing epoch.
    pub epoch: u64,
    /// Inclusive lower key bound (empty = `-inf`).
    pub range_lo: Vec<u8>,
    /// Exclusive upper key bound (empty = `+inf`).
    pub range_hi: Vec<u8>,
    /// Authoritative voter list for this shard.
    pub voters: Vec<NodeId>,
    /// When `false`, all fenced reads/writes fail with [`WireDurableError::ShardMoved`].
    pub active: bool,
    /// Optional redirect hint for keys migrated to a split child or merged sibling.
    pub moved_hint: Option<ShardRedirectHint>,
}

impl From<WireDurableError> for DurableError {
    fn from(err: WireDurableError) -> Self {
        match err {
            WireDurableError::Storage(msg) => Self::Storage(relega_storage::StorageError::backend(
                relega_storage::BackendErrorKind::Io,
                msg,
            )),
            WireDurableError::Corruption(msg) => {
                Self::Storage(relega_storage::StorageError::backend(
                    relega_storage::BackendErrorKind::Corruption,
                    msg,
                ))
            }
            WireDurableError::UnsupportedPolicy(p) => Self::UnsupportedPolicy(p.into()),
            WireDurableError::InboxFull => Self::InboxFull,
            WireDurableError::Conflict => Self::Conflict,
            WireDurableError::StaleOwner => Self::StaleOwner,
            WireDurableError::SequenceMismatch => Self::SequenceMismatch,
            WireDurableError::StreamRevisionConflict { expected, actual } => {
                Self::StreamRevisionConflict { expected, actual }
            }
            WireDurableError::CheckpointInvalid(msg) => Self::CheckpointInvalid(msg),
            WireDurableError::DuplicateOperationKey => Self::DuplicateOperationKey,
            WireDurableError::BlockedByUnknown(id) => Self::BlockedByUnknown(id),
            WireDurableError::NotFound => Self::NotFound,
            WireDurableError::Unauthorized => Self::Unauthorized,
            WireDurableError::OutOfOrderAck => Self::OutOfOrderAck,
            WireDurableError::InFlightLimit => Self::InFlightLimit,
            WireDurableError::InvalidArgument(msg) => Self::InvalidArgument(msg),
            WireDurableError::ShardMoved { shard, epoch, .. } => {
                Self::Storage(relega_storage::StorageError::backend(
                    relega_storage::BackendErrorKind::Io,
                    format!("shard moved to {shard} (epoch {epoch})"),
                ))
            }
            WireDurableError::ClockSkew {
                observed_ms,
                logical_floor_ms,
                max_skew_ms,
            } => Self::Storage(relega_storage::StorageError::backend(
                relega_storage::BackendErrorKind::Unavailable,
                format!(
                    "clock skew violation: observed_ms={observed_ms} lags shard logical_floor_ms={logical_floor_ms} by {}ms (max allowed {max_skew_ms}ms)",
                    logical_floor_ms.saturating_sub(observed_ms)
                ),
            )),
        }
    }
}

/// Serializable wire mirror of [`CasExpected`] (`K02`–`K06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireCasExpected {
    /// Key must not exist or must already be expired.
    Absent,
    /// Key must be live with this exact monotonic version.
    Version(u64),
    /// Key must be live with these exact bytes.
    Exact(Vec<u8>),
}

impl From<CasExpected> for WireCasExpected {
    fn from(expected: CasExpected) -> Self {
        match expected {
            CasExpected::Absent => Self::Absent,
            CasExpected::Version(Version(v)) => Self::Version(v),
            CasExpected::Exact(bytes) => Self::Exact(bytes),
        }
    }
}

/// Serializable wire mirror of [`StoredValue`] (`K02`–`K06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireStoredValue {
    /// Opaque stored value bytes.
    pub value: Vec<u8>,
    /// Strictly monotonic key version.
    pub version: u64,
}

impl From<WireStoredValue> for StoredValue {
    fn from(val: WireStoredValue) -> Self {
        Self {
            value: val.value,
            version: Version(val.version),
        }
    }
}

/// Serializable wire mirror of [`CasOutcome`] (`K02`–`K06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireCasOutcome {
    /// Precondition matched and new value was committed with returned version.
    Applied(u64),
    /// Precondition failed; returns current live value (or `None` when absent/expired).
    Conflict(Option<WireStoredValue>),
}

impl From<WireCasOutcome> for CasOutcome {
    fn from(outcome: WireCasOutcome) -> Self {
        match outcome {
            WireCasOutcome::Applied(v) => Self::Applied(Version(v)),
            WireCasOutcome::Conflict(opt) => Self::Conflict(opt.map(Into::into)),
        }
    }
}

/// Deterministic replicated write operation serialized into `Command::OpaqueLog`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DurableLogOp {
    /// Claim or advance write authority for `address`.
    ClaimOwner {
        /// Target address.
        address: String,
        /// Owner identifier.
        owner_id: String,
        /// Strictly monotonic owner epoch.
        epoch: u64,
    },
    /// Transaction 1: deduplicate and persist inbox + receipt.
    Admit {
        /// Target address.
        address: String,
        /// Scoped receipt key.
        receipt_key: String,
        /// Payload codec label.
        codec: String,
        /// Raw input payload.
        payload: Vec<u8>,
        /// Delivery policy.
        policy: WireDeliveryPolicy,
        /// Optional monotonic source ID.
        source_id: Option<i64>,
        /// Optional source stream name.
        source_stream: Option<String>,
        /// Inbox capacity cap.
        inbox_capacity: usize,
    },
    /// Transaction 2: atomically commit snapshot, facts, effects, schedules, and receipt outcome.
    CompleteTurnGuarded {
        /// Turn commit details.
        commit: WireTurnCommit,
        /// Atomic schedule mutations.
        schedule_ops: Vec<ScheduleOp>,
        /// Optional per-address stream revision guard.
        stream_guard: Option<WireStreamGuard>,
        /// Deterministic proposer timestamp in epoch milliseconds.
        now_ms: u64,
    },
    /// Record a transient turn failure with backoff and attempt cap.
    RecordTurnFailure {
        /// Target address.
        address: String,
        /// Expected head sequence.
        expected_seq: u64,
        /// Owner ID.
        owner_id: String,
        /// Owner epoch.
        owner_epoch: u64,
        /// Safe redacted error cause.
        safe_cause: String,
        /// Backoff delay in milliseconds.
        backoff_ms: u64,
        /// Max attempts before setting `exhausted = true`.
        max_attempts: u32,
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
    },
    /// Manually reset an exhausted head inbox entry under operator authorization.
    ManualRetryHead {
        /// Target address.
        address: String,
        /// Operator authorization flag.
        authorized: bool,
    },
    /// Consensus-replicated pre-send outbox effect claim.
    ClaimNextEffect {
        /// Target address.
        address: String,
        /// Claiming owner ID.
        owner_id: String,
        /// Claiming owner epoch.
        owner_epoch: u64,
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
        /// Optional visibility lease in milliseconds for idempotent effect re-claims.
        #[serde(default)]
        claim_lease_ms: u64,
        /// Optional recipient `target` filter isolating per-binding outbox lanes (`M08`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_filter: Option<String>,
    },
    /// Mark a claimed outbox effect delivered.
    MarkEffectDelivered {
        /// Effect identifier.
        id: DurableEffectId,
        /// Owner ID.
        owner_id: String,
        /// Owner epoch.
        owner_epoch: u64,
    },
    /// Mark a claimed outbox effect `Unknown` cluster-wide (blocks dependent sends across failover).
    MarkEffectUnknown {
        /// Effect identifier.
        id: DurableEffectId,
        /// Owner ID.
        owner_id: String,
        /// Owner epoch.
        owner_epoch: u64,
        /// Safe diagnostic cause.
        safe_cause: String,
    },
    /// Mark a claimed effect retryable (`Pending` with backoff) or terminal (`Failed`).
    MarkEffectRetryOrFail {
        /// Effect identifier.
        id: DurableEffectId,
        /// Owner ID.
        owner_id: String,
        /// Owner epoch.
        owner_epoch: u64,
        /// Safe diagnostic cause.
        safe_cause: String,
        /// Optional retry backoff in milliseconds (`None` marks `Failed`).
        retry_after_ms: Option<u64>,
        /// Max delivery attempts.
        max_attempts: u32,
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
    },
    /// Operator reconciliation of an `Unknown` effect.
    ReconcileUnknown {
        /// Effect identifier.
        id: DurableEffectId,
        /// Operator decision.
        action: ReconcileAction,
        /// Operator authorization flag.
        authorized: bool,
    },
    /// Operator-authorized manual retry of a single `Failed` or backed-off `Pending` effect.
    ManualRetryEffect {
        /// Effect identifier.
        id: DurableEffectId,
        /// Operator authorization flag.
        authorized: bool,
    },
    /// Monotonically advance confirmed ingress source offset.
    ConfirmSourceOffset {
        /// Source stream identifier.
        source_stream: String,
        /// Confirmed contiguous offset.
        confirmed_offset: i64,
    },
    /// Prune expired completed/rejected receipts not pinned by an unconfirmed source gap.
    PruneCompletedReceipts {
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
    },
    /// Register or fetch a durable stream subscription.
    RegisterSubscription {
        /// Subscriber ID.
        sub_id: String,
        /// Stream ID.
        stream_id: String,
        /// Max in-flight unacked messages shared across all workers.
        max_in_flight: usize,
    },
    /// Poll next events for `(sub_id, stream_id)` and mark them durably in-flight.
    PollSubscription {
        /// Subscriber ID.
        sub_id: String,
        /// Stream ID.
        stream_id: String,
        /// Max events to return.
        limit: usize,
        /// Deterministic timestamp in milliseconds for reclaiming expired in-flight leases.
        #[serde(default)]
        now_ms: u64,
        /// Visibility lease timeout in milliseconds before unacked positions are reclaimed.
        #[serde(default)]
        visibility_timeout_ms: u64,
    },
    /// Acknowledge processed stream position along contiguous prefix.
    AckSubscription {
        /// Subscriber ID.
        sub_id: String,
        /// Stream ID.
        stream_id: String,
        /// Processed position.
        position: u64,
    },
    /// Resynchronize lagging subscription cursor to a verified checkpoint position.
    ResyncSubscription {
        /// Subscriber ID.
        sub_id: String,
        /// Stream ID.
        stream_id: String,
        /// Checkpoint position.
        checkpoint_pos: u64,
    },
    /// Phase 1 of compaction: install staging CRC32 checkpoint.
    InstallStagingCheckpoint {
        /// Stream ID.
        stream_id: String,
        /// Stream position covered.
        position: u64,
        /// Snapshot schema version.
        schema_version: u32,
        /// Serialized snapshot bytes.
        snapshot: Vec<u8>,
    },
    /// Phase 2 of compaction: promote verified staging checkpoint to `Active`.
    PromoteCheckpoint {
        /// Stream ID.
        stream_id: String,
        /// Staging generation to promote.
        generation: u64,
    },
    /// Phase 3 of compaction: prune events strictly below policy-clamped boundary.
    PruneStreamWithPolicy {
        /// Stream ID.
        stream_id: String,
        /// Requested retain-from position.
        retain_from_pos: u64,
        /// Optional audit floor.
        audit_retain_from: Option<u64>,
        /// True for `AllowResyncWithCheckpoint`, false for `BlockActive`.
        allow_resync: bool,
        /// Max batch size.
        prune_batch_size: usize,
    },
    /// Insert or replace a durable schedule.
    UpsertSchedule {
        /// Schedule spec.
        spec: ScheduleSpec,
    },
    /// Cancel an active schedule.
    CancelSchedule {
        /// Schedule ID.
        schedule_id: String,
    },
    /// Baseline CAS claim for a due schedule.
    ClaimDueS4 {
        /// Schedule ID.
        schedule_id: String,
        /// Expected generation.
        expected_generation: u64,
        /// Expected next run timestamp.
        expected_next_run_ms: u64,
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
    },
    /// Atomically admit due schedule occurrences into `inbox` + `receipts` and advance timers.
    AdmitDueMsg5 {
        /// Optional allowlist of registered handler names.
        known_handlers: Option<BTreeSet<String>>,
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
    },
    /// Automatic background retention pruning across receipts, delivered outbox, domain ops,
    /// and inactive schedules.
    PruneRetention {
        /// Deterministic timestamp in milliseconds.
        now_ms: u64,
        /// Delete `EffectStatus::Delivered` outbox records.
        prune_delivered_outbox: bool,
        /// Delete inactive (`active == false`) schedules.
        prune_inactive_schedules: bool,
        /// Optional cap on retained domain operation keys (`0` keeps all).
        max_domain_ops: usize,
    },
    /// Delete up to `limit` already-delivered outbox rows.
    PruneDeliveredOutbox {
        /// Maximum number of delivered outbox records to remove.
        limit: usize,
    },
    /// Delete up to `limit` persisted domain operation keys.
    PruneDomainOperations {
        /// Maximum number of domain operation keys to remove.
        limit: usize,
    },
    /// Delete up to `limit` inactive (`active == false`) schedule records.
    PruneInactiveSchedules {
        /// Maximum number of inactive schedules to remove.
        limit: usize,
    },
    /// Execute an inner write operation fenced by `(expected_epoch, routing_key)` against
    /// this shard's committed [`ShardFence`].
    Fenced {
        /// Expected shard epoch from the client's cached routing table (`0` skips epoch check).
        expected_epoch: u64,
        /// Routing key validated against `[fence.range_lo, fence.range_hi)` (empty skips key check).
        routing_key: Vec<u8>,
        /// Inner write operation executed atomically when fence validation succeeds.
        inner: Box<Self>,
    },
    /// Atomically install or update this shard's replicated [`ShardFence`].
    SetShardFence {
        /// New shard fence state.
        fence: ShardFence,
    },
    /// Replicated MVCC key-range transfer chunk used during online shard split and merge.
    ImportRangeChunk {
        /// Unique transfer session ID.
        transfer_id: u64,
        /// Zero-based sequential chunk index.
        chunk_index: u32,
        /// Clears any partial staging rows for `transfer_id` before appending.
        is_first: bool,
        /// Materializes all staged chunks for `transfer_id` atomically into this shard's tables.
        is_last: bool,
        /// When `true`, clears existing data tables before materializing; when `false`, merges rows.
        replace_existing: bool,
        /// Raw framed MVCC stream slice.
        data: Vec<u8>,
    },
    /// Asynchronously delete keys inside `[range_lo, range_hi)` after an online split completes.
    PruneKeyRange {
        /// Inclusive lower bound to prune.
        range_lo: Vec<u8>,
        /// Exclusive upper bound to prune.
        range_hi: Vec<u8>,
    },
    /// Idempotently import a validated [`DurableHostSnapshot`] slice during offline migration (`A07`).
    ImportDurableSnapshotSlice {
        /// Self-contained snapshot slice belonging to this shard.
        slice: Box<DurableHostSnapshot>,
    },
    /// Unconditionally put a versioned KV entry (`K02`–`K06`).
    KvPut {
        /// Exact KV key routed to its owning shard.
        key: String,
        /// Raw payload bytes.
        value: Vec<u8>,
        /// Optional relative TTL in milliseconds (`None` clears prior TTL).
        ttl_ms: Option<u64>,
        /// Proposer logical timestamp in epoch milliseconds.
        now_ms: u64,
        /// Optional maximum tolerated backward clock skew against the shard logical floor (`K04`).
        #[serde(default)]
        max_backward_skew_ms: Option<u64>,
    },
    /// Delete a KV entry, preserving a monotonic high-water version tombstone (`K02`–`K06`).
    KvDelete {
        /// Exact KV key.
        key: String,
        /// Proposer logical timestamp in epoch milliseconds.
        now_ms: u64,
        /// Optional maximum tolerated backward clock skew against the shard logical floor (`K04`).
        #[serde(default)]
        max_backward_skew_ms: Option<u64>,
    },
    /// Atomically compare `expected` and write `value` if matched (`K02`–`K06`).
    KvCompareAndSet {
        /// Exact KV key.
        key: String,
        /// Compare precondition (`Absent`, `Version`, or `Exact`).
        expected: WireCasExpected,
        /// Replacement payload bytes.
        value: Vec<u8>,
        /// Optional relative TTL in milliseconds.
        ttl_ms: Option<u64>,
        /// Proposer logical timestamp in epoch milliseconds.
        now_ms: u64,
        /// Optional maximum tolerated backward clock skew against the shard logical floor (`K04`).
        #[serde(default)]
        max_backward_skew_ms: Option<u64>,
    },
    /// Atomically delete `key` only if live and at `expected_version` (`K02`–`K06`).
    KvCompareAndDelete {
        /// Exact KV key.
        key: String,
        /// Required live version.
        expected_version: u64,
        /// Proposer logical timestamp in epoch milliseconds.
        now_ms: u64,
        /// Optional maximum tolerated backward clock skew against the shard logical floor (`K04`).
        #[serde(default)]
        max_backward_skew_ms: Option<u64>,
    },
}

/// Deterministic reply serialized back from `RedbShardStore::apply_batch`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DurableReply {
    /// Typed `DurableError`.
    Err(WireDurableError),
    /// Empty success.
    Unit,
    /// Boolean result.
    Bool(bool),
    /// `u64` counter/position result.
    U64(u64),
    /// `usize` count result.
    Count(usize),
    /// Actor metadata/snapshot.
    Actor(DurableActor),
    /// Admission outcome.
    Admit(WireAdmitOutcome),
    /// Turn completion ack status.
    AckStatus(WireAckStatus),
    /// Inbox entry.
    InboxEntry(InboxEntry),
    /// Optional outbox record.
    OptOutbox(Option<OutboxRecord>),
    /// Effect status.
    EffectStatus(EffectStatus),
    /// Subscription poll result.
    SubPoll(WireSubscriptionPoll),
    /// Verified checkpoint.
    Checkpoint(VerifiedCheckpoint),
    /// Compaction report.
    Compaction(WireCompactionReport),
    /// Schedule record.
    Schedule(ScheduleRecord),
    /// Claimed due occurrences.
    DueOccurrences(Vec<DueOccurrence>),
    /// Admitted due schedule report.
    AdmitDue(WireAdmitDueReport),
    /// Background retention prune report.
    Retention(RetentionPruneReport),
    /// Atomic KV compare-and-set outcome (`K02`–`K06`).
    KvCas(WireCasOutcome),
}

/// Linearizable read-only query executed after quorum `ReadIndex` (0 WAL writes, 0 `fsync`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DurableQuery {
    /// Inspect head inbox entry for `address`.
    PeekHead {
        /// Target address.
        address: String,
    },
    /// Inspect durable actor for `address`.
    Actor {
        /// Target address.
        address: String,
    },
    /// List actor addresses starting with `prefix`.
    ListActorAddresses {
        /// Lexicographical prefix.
        prefix: String,
    },
    /// Inspect receipt by key.
    Receipt {
        /// Receipt key.
        receipt_key: String,
    },
    /// List all outbox effects for `address`.
    OutboxFor {
        /// Target address.
        address: String,
    },
    /// Read confirmed ingress source offset.
    ConfirmedSourceOffset {
        /// Source stream ID.
        source_stream: String,
    },
    /// Read committed stream events strictly after `after_pos`.
    ReadStreamAfter {
        /// Stream ID.
        stream_id: String,
        /// Exclusive lower bound.
        after_pos: u64,
        /// Max events to return.
        limit: usize,
    },
    /// Current stream revision (`latest_pos`).
    StreamRevision {
        /// Stream ID.
        stream_id: String,
    },
    /// Load all checkpoint generations for `stream_id`.
    LoadCheckpoints {
        /// Stream ID.
        stream_id: String,
    },
    /// Load `(earliest_pos, latest_pos, events)` for `stream_id`.
    LoadStreamRange {
        /// Stream ID.
        stream_id: String,
    },
    /// Atomically load checkpoints and retained events in one `redb::ReadTransaction` MVCC snapshot.
    LoadReplaySnapshot {
        /// Stream ID.
        stream_id: String,
    },
    /// Inspect a single schedule.
    Schedule {
        /// Schedule ID.
        schedule_id: String,
    },
    /// List all active schedules ordered by `(next_run_ms, schedule_id)`.
    ListPendingSchedules,
    /// Collect unified operator diagnostics snapshot.
    DurableDiagnostics,
    /// List up to `limit` dirty `(address, flags)` keys for HRW worker discovery,
    /// optionally resuming strictly after `after_key`.
    ListDirtyKeys {
        /// Exclusive lexicographical cursor to resume pagination from.
        #[serde(default)]
        after_key: Option<String>,
        /// Max entries returned.
        limit: usize,
    },
    /// Zero-WAL `ReadIndex` peek of the head idempotent outbox effect (fast path for dedup sinks).
    FastPeekIdempotentEffect {
        /// Target address.
        address: String,
        /// Current timestamp in ms.
        now_ms: u64,
    },
    /// Execute an inner linearizable read fenced by `(expected_epoch, routing_key)`.
    Fenced {
        /// Expected shard epoch (`0` skips epoch check).
        expected_epoch: u64,
        /// Routing key validated against `[fence.range_lo, fence.range_hi)` (empty skips key check).
        routing_key: Vec<u8>,
        /// Inner read query executed under the same `ReadTransaction` MVCC snapshot.
        inner: Box<Self>,
    },
    /// Read-only query targeting Metadata Shard 0 state.
    Metadata(MetadataQuery),
    /// Inspect this shard's installed [`ShardFence`], if any.
    GetShardFence,
    /// Export all durable state held on this shard into a canonical [`DurableHostSnapshot`] (`A07`).
    ExportDurableSnapshot,
    /// Linearizable `ReadIndex` lookup for a versioned KV entry (`K02`–`K06`).
    KvGet {
        /// Exact KV key.
        key: String,
        /// Caller logical timestamp in epoch milliseconds (clamped against shard logical floor).
        now_ms: u64,
        /// Optional maximum tolerated backward clock skew against the shard logical floor (`K04`).
        #[serde(default)]
        max_backward_skew_ms: Option<u64>,
    },
    /// Linearizable `ReadIndex` prefix scan over live KV entries on this shard (`K05`–`K06`).
    KvScanPrefix {
        /// Literal lexicographic key prefix.
        prefix: String,
        /// Exclusive lexicographic resume cursor key (`None` starts at `prefix`).
        after_key: Option<String>,
        /// Maximum number of live entries to return (`>= 1`).
        limit: usize,
        /// Caller logical timestamp in epoch milliseconds (clamped against shard logical floor).
        now_ms: u64,
        /// Optional maximum tolerated backward clock skew against the shard logical floor (`K04`).
        #[serde(default)]
        max_backward_skew_ms: Option<u64>,
    },
}

/// Reply returned by `RedbShardStore::query` under a `ReadIndex`-fenced MVCC read transaction.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DurableQueryReply {
    /// Typed `DurableError`.
    Err(WireDurableError),
    /// Optional inbox entry.
    OptInbox(Option<InboxEntry>),
    /// Optional actor.
    OptActor(Option<DurableActor>),
    /// Actor address list.
    Addresses(Vec<String>),
    /// Optional receipt.
    OptReceipt(Option<WireDurableReceipt>),
    /// Outbox list.
    Outbox(Vec<OutboxRecord>),
    /// Confirmed source offset.
    I64(i64),
    /// Stream revision.
    U64(u64),
    /// Stream poll result.
    SubPoll(WireSubscriptionPoll),
    /// Checkpoints list.
    Checkpoints(Vec<VerifiedCheckpoint>),
    /// Stream range `(earliest_pos, latest_pos, events)`.
    StreamRange(u64, u64, Vec<StreamEvent>),
    /// Atomic replay snapshot.
    ReplaySnapshot(WireReplaySnapshot),
    /// Optional schedule.
    OptSchedule(Option<ScheduleRecord>),
    /// Pending schedules list.
    Schedules(Vec<ScheduleRecord>),
    /// Operator diagnostics.
    Diagnostics(DurableDiagnostics),
    /// Dirty `(address, flags)` entries.
    DirtyKeys(Vec<(String, u8)>),
    /// Optional idempotent outbox record.
    OptOutbox(Option<OutboxRecord>),
    /// Metadata Shard 0 query reply.
    Metadata(MetadataReply),
    /// Installed [`ShardFence`] lookup result.
    OptShardFence(Option<ShardFence>),
    /// Exported per-shard durable state snapshot (`A07`).
    DurableSnapshot(Box<DurableHostSnapshot>),
    /// Optional versioned KV entry returned by [`DurableQuery::KvGet`] (`K02`–`K06`).
    OptKvValue(Option<WireStoredValue>),
    /// Page of live prefix-matched KV entries returned by [`DurableQuery::KvScanPrefix`] (`K05`).
    KvScanPage {
        /// Live `(key, value)` entries in strictly ascending lexicographic order.
        entries: Vec<(String, Vec<u8>)>,
        /// True when more live entries (or unscanned rows beyond the per-RPC scan cap) exist on this shard.
        has_more: bool,
        /// Last raw key inspected on this shard (used to continue over runs of expired/tombstoned keys without silent truncation).
        last_scanned_key: Option<String>,
    },
}

/// Helper converting `Duration` to saturated `u64` milliseconds.
#[must_use]
pub fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
