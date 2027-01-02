//! Durable two-transaction turn contracts, reliable outbox delivery, resumable event
//! publication/subscriptions, durable schedules, and an in-memory reference host.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::clock::{Clock, SystemClock};
use crate::event_sourcing::{
    CheckpointState, CompactionReport, ReplaySnapshot, RetentionPolicy, StreamRevisionGuard,
    SubscriberRetentionMode, VerifiedCheckpoint, compute_prune_boundary, crc32_ieee,
    validate_checkpoint_promotion,
};
use crate::kv::{BackendErrorKind, StorageError};
use crate::schedule::{
    AdmitDueReport, DueOccurrence, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord, ScheduleSpec,
    ScheduledCommandEnvelope, compute_advance_plan,
};

/// Permanent identifier of one committed outbound effect across retries and owner moves.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DurableEffectId {
    /// Stable target actor/entity address string.
    pub address: String,
    /// Admitted turn sequence number that produced this effect.
    pub seq: u64,
    /// Zero-based index within that turn's outbox list.
    pub index: usize,
}

/// Lifecycle state of one persisted outbox effect across claim, retry, and reconciliation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EffectStatus {
    /// Committed at turn completion and waiting to be claimed for delivery.
    Pending,
    /// Claimed on disk before issuing the external send call.
    Claimed,
    /// Confirmed delivered by a matching receiver acknowledgment under current authority.
    Delivered,
    /// External send outcome is ambiguous; blocks dependent effects until reconciled.
    Unknown,
    /// Exhausted retry budget or hit a terminal rejection; requires operator intervention.
    Failed,
}

/// One ordered outbound effect recorded atomically during turn completion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxSpec {
    /// Destination identifier (for example channel, webhook, or receiver name).
    pub target: String,
    /// Opaque serialized outbound payload.
    pub payload: Vec<u8>,
    /// True only if the named receiver durably deduplicates by [`DurableEffectId`].
    pub idempotent: bool,
}

/// Persisted outbox record returned during claim, inspection, or reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRecord {
    /// Permanent effect identifier `(address, seq, index)`.
    pub id: DurableEffectId,
    /// Destination identifier.
    pub target: String,
    /// Serialized outbound payload.
    pub payload: Vec<u8>,
    /// Whether retrying after an uncertain response is safe without reconciliation.
    pub idempotent: bool,
    /// Current delivery status.
    pub status: EffectStatus,
    /// Owner that holds or held the latest claim.
    pub claim_owner: Option<String>,
    /// Owner epoch that authorized the latest claim.
    pub claim_epoch: u64,
    /// Number of send attempts recorded.
    pub attempts: u32,
    /// Earliest millisecond timestamp for the next retry attempt.
    pub next_retry_ms: u64,
    /// Safe diagnostic reason without secrets or unbounded payloads.
    pub last_error: Option<String>,
}

/// Persisted actor snapshot and ownership metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableActor {
    /// Stable address string.
    pub address: String,
    /// Application schema version of `snapshot`.
    pub schema_version: u32,
    /// Monotonic state revision incremented on each committed mutation.
    pub revision: u64,
    /// Current owner identifier.
    pub owner_id: String,
    /// Strictly increasing owner fencing epoch.
    pub owner_epoch: u64,
    /// Opaque serialized state bytes (never includes live sockets or credentials).
    pub snapshot: Vec<u8>,
    /// Highest completed inbox sequence (`0` initially).
    pub completed_seq: u64,
}

/// Persisted inbox entry waiting for turn execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxEntry {
    /// Target address.
    pub address: String,
    /// Strictly monotonic per-address admission sequence.
    pub seq: u64,
    /// Scoped receipt identifier.
    pub receipt_key: String,
    /// Input codec identifier.
    pub codec: String,
    /// Replayable raw input payload.
    pub payload: Vec<u8>,
    /// Number of failed execution attempts for this head entry.
    pub attempts: u32,
    /// Earliest retry timestamp in milliseconds.
    pub next_retry_ms: u64,
    /// Safe diagnostic error from the latest failed execution attempt.
    pub last_error: Option<String>,
    /// True once retry budget is exhausted; pauses this key until manual retry/disposition.
    pub exhausted: bool,
}

/// Terminal or pending command admission receipt record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurableReceipt {
    /// Scoped receipt key.
    pub receipt_key: String,
    /// Target address.
    pub address: String,
    /// Assigned per-address sequence number.
    pub seq: u64,
    /// Current command status (`Accepted`, `Committed`, or `Rejected`).
    pub status: AckStatus,
    /// Cached reply or typed refusal bytes once completed.
    pub cached_outcome: Option<Vec<u8>>,
    /// Source-ordered ID when linked to an ingress stream (such as Telegram `update_id`).
    pub source_id: Option<i64>,
}

/// Request passed to Transaction 1 (`Admission`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmitRequest {
    /// Target address string.
    pub address: String,
    /// Scoped deduplication key (for example `tg:<bot>:<update_id>` or `web:<room>:<user>:<cmd_id>`).
    pub receipt_key: String,
    /// Codec label for `payload`.
    pub codec: String,
    /// Immutable serialized command bytes.
    pub payload: Vec<u8>,
    /// Requested delivery policy (`BestEffort` is rejected from durable admission).
    pub policy: DeliveryPolicy,
    /// Optional monotonic source ID (for example Telegram `update_id`) for gap-pinned retention.
    pub source_id: Option<i64>,
    /// Optional source stream name when `source_id` is set.
    pub source_stream: Option<String>,
    /// Per-address maximum unfinished inbox entries.
    pub inbox_capacity: usize,
}

/// Outcome of Transaction 1 (`Admission`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmitOutcome {
    /// Newly persisted into the inbox and receipt table.
    Accepted {
        /// Confirmed admission durability level.
        level: AdmissionLevel,
        /// Assigned per-address sequence.
        seq: u64,
    },
    /// Matched an existing receipt with identical target and payload (works even when inbox is full).
    Duplicate {
        /// Original per-address sequence.
        seq: u64,
        /// Current recorded status (`Accepted`, `Committed`, or `Rejected`).
        status: AckStatus,
        /// Cached outcome if the turn already completed.
        cached_outcome: Option<Vec<u8>>,
    },
}

/// Committed fact appended to a durable stream during Transaction 2.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactSpec {
    /// Target stream identifier.
    pub stream_id: String,
    /// Fact schema version.
    pub schema_version: u32,
    /// Serialized fact payload.
    pub payload: Vec<u8>,
}

/// One ordered committed fact stored in a [`Publish`](relega_core::messaging::Operation::Publish) stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamEvent {
    /// Stream identifier.
    pub stream_id: String,
    /// Strictly monotonic 1-based stream position (independent of inbox `seq`).
    pub position: u64,
    /// Entity address that committed this fact.
    pub address: String,
    /// Turn inbox `seq` that produced this fact.
    pub turn_seq: u64,
    /// Fact schema version.
    pub schema_version: u32,
    /// Serialized fact bytes.
    pub payload: Vec<u8>,
}

/// Snapshot checkpoint paired with a compaction gap for subscriber resynchronization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamCheckpoint {
    /// Stream position covered by `snapshot`. Subscriber resumes from `position + 1`.
    pub position: u64,
    /// Schema version of `snapshot`.
    pub schema_version: u32,
    /// Compatible serialized snapshot bytes.
    pub snapshot: Vec<u8>,
}

/// Result of polling a durable stream subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscriptionPoll {
    /// Next contiguous batch of committed facts within `max_in_flight`.
    Events(Vec<StreamEvent>),
    /// Compaction overtook the subscriber's cursor; resynchronize from `checkpoint` before continuing.
    Gap {
        /// Explicit gap bounds.
        report: GapReport,
        /// Compatible checkpoint snapshot when available.
        checkpoint: Option<StreamCheckpoint>,
    },
}

/// Deterministic decision submitted to Transaction 2 (`Completion`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnCommit {
    /// Target address.
    pub address: String,
    /// Expected inbox head `seq`.
    pub expected_seq: u64,
    /// Expected actor state revision (`0` for a brand-new actor).
    pub expected_revision: u64,
    /// Caller owner identifier.
    pub owner_id: String,
    /// Caller fencing epoch.
    pub owner_epoch: u64,
    /// Decision kind: commit state + facts + effects, or record a terminal refusal.
    pub kind: TurnCommitKind,
    /// Completed receipt retention TTL starting at completion time.
    pub receipt_ttl: Option<Duration>,
}

/// Success vs terminal domain rejection within Transaction 2 (`Completion`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnCommitKind {
    /// Apply next state snapshot, optional operational key, optional facts, and ordered outbox effects.
    Commit {
        /// Schema version of `next_snapshot`.
        schema_version: u32,
        /// Serialized next actor state.
        next_snapshot: Vec<u8>,
        /// Cached application reply bytes returned on retries.
        cached_reply: Option<Vec<u8>>,
        /// Optional unique domain operation key guarded atomically inside this commit.
        operation_key: Option<(String, Vec<u8>)>,
        /// Committed domain facts appended to durable event streams.
        facts: Vec<FactSpec>,
        /// Ordered outbound effects inserted into the outbox.
        effects: Vec<OutboxSpec>,
    },
    /// Record a terminal business refusal without changing actor state or appending facts.
    Reject {
        /// Cached typed refusal bytes returned on retries.
        cached_rejection: Vec<u8>,
    },
}

/// Operator reconciliation action for an `Unknown` outbound effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReconcileAction {
    /// External receiver confirmed the send landed -> mark `Delivered`.
    ConfirmDelivered,
    /// Operator verified absence at receiver -> reset to `Pending` for explicit resend.
    RequeuePending,
    /// Mark permanently failed so dependent sends can proceed or be handled explicitly.
    MarkFailed,
}

/// Parameters for recording a transient turn execution failure with bounded retry backoff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnFailure<'a> {
    /// Target actor address.
    pub address: &'a str,
    /// Expected head inbox sequence number.
    pub expected_seq: u64,
    /// Fenced owner identifier.
    pub owner_id: &'a str,
    /// Fenced owner epoch.
    pub owner_epoch: u64,
    /// Redacted diagnostic cause (bounded on write).
    pub safe_cause: &'a str,
    /// Backoff delay before the next retry attempt.
    pub backoff: Duration,
    /// Maximum allowed attempts before pausing this address.
    pub max_attempts: u32,
}

/// Errors returned by durable host turn, outbox, subscription, and compaction operations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DurableError {
    /// Underlying storage error.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// Requested delivery policy is unsupported or `BestEffort` cannot enter durable backlog.
    #[error("unsupported durable delivery policy: {0:?}")]
    UnsupportedPolicy(DeliveryPolicy),
    /// Per-address inbox reached its configured limit for new inputs.
    #[error("durable inbox full")]
    InboxFull,
    /// Same receipt key already exists with a different address or payload.
    #[error("receipt payload or address conflict")]
    Conflict,
    /// Writer owner/epoch is stale and cannot mutate state or acknowledge effects.
    #[error("stale owner epoch")]
    StaleOwner,
    /// Expected inbox head sequence or actor state revision did not match.
    #[error("sequence or revision mismatch")]
    SequenceMismatch,
    /// Expected per-address event stream revision did not match the current stream head.
    #[error("stream revision conflict: expected {expected}, actual {actual}")]
    StreamRevisionConflict {
        /// Revision expected by the writer.
        expected: u64,
        /// Current stream revision persisted in storage.
        actual: u64,
    },
    /// Checkpoint verification failed before promotion or pruning.
    #[error("invalid checkpoint: {0}")]
    CheckpointInvalid(String),
    /// Duplicate domain operation key already committed inside this database.
    #[error("duplicate domain operation key")]
    DuplicateOperationKey,
    /// Dependent outbox effects are paused behind an unresolved `Unknown` effect.
    #[error("outbox blocked by unknown effect {0:?}")]
    BlockedByUnknown(DurableEffectId),
    /// Requested record was not found.
    #[error("record not found")]
    NotFound,
    /// Caller lacks permission for manual recovery or reconciliation.
    #[error("unauthorized operator action")]
    Unauthorized,
    /// Attempted to acknowledge out-of-order position before earlier gap was confirmed.
    #[error("out-of-order subscription acknowledgment")]
    OutOfOrderAck,
    /// Subscription is already at its bounded in-flight limit.
    #[error("subscription in-flight limit reached")]
    InFlightLimit,
    /// Invalid caller-supplied argument (for example mismatched stream guard and fact target).
    #[error("invalid durable argument: {0}")]
    InvalidArgument(String),
}

/// Validate that every fact in a [`TurnCommitKind::Commit`] targets `stream_guard.stream_id`
/// whenever a [`StreamRevisionGuard`] is supplied.
pub fn validate_stream_guard_facts(
    stream_guard: Option<&StreamRevisionGuard>,
    kind: &TurnCommitKind,
) -> Result<(), DurableError> {
    if let (Some(sg), TurnCommitKind::Commit { facts, .. }) = (stream_guard, kind)
        && let Some(bad) = facts.iter().find(|f| f.stream_id != sg.stream_id)
    {
        return Err(DurableError::InvalidArgument(format!(
            "fact stream_id {:?} does not match StreamRevisionGuard stream_id {:?}",
            bad.stream_id, sg.stream_id
        )));
    }
    Ok(())
}

/// Pure in-flight delivery and contiguous-prefix acknowledgment tracker shared by
/// durable stream subscription implementations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SubInFlightTracker {
    delivered: BTreeSet<u64>,
    buffered_acks: BTreeSet<u64>,
}

impl SubInFlightTracker {
    /// Create an empty in-flight tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Remaining delivery slots under `max_in_flight`.
    #[must_use]
    pub fn available_slots(&self, max_in_flight: usize) -> usize {
        max_in_flight.max(1).saturating_sub(self.delivered.len())
    }

    /// Return `true` if `position` is neither currently in-flight nor already buffered-acked.
    #[must_use]
    pub fn is_deliverable(&self, position: u64) -> bool {
        !self.delivered.contains(&position) && !self.buffered_acks.contains(&position)
    }

    /// Record `position` as delivered and awaiting acknowledgment.
    pub fn mark_delivered(&mut self, position: u64) {
        self.delivered.insert(position);
    }

    /// Acknowledge `position` given the current durable contiguous `acked_pos`,
    /// returning the updated contiguous `acked_pos`.
    ///
    /// Out-of-order acknowledgments beyond `acked_pos + 1` are buffered until every
    /// earlier position in the contiguous prefix is acknowledged.
    pub fn ack(&mut self, mut acked_pos: u64, position: u64) -> u64 {
        if position <= acked_pos {
            return acked_pos;
        }
        self.delivered.remove(&position);
        self.buffered_acks.insert(position);
        while self.buffered_acks.remove(&(acked_pos + 1)) {
            acked_pos += 1;
        }
        acked_pos
    }

    /// Clear all transient in-flight and buffered-ack tracking (for resync or reconnect).
    pub fn clear(&mut self) {
        self.delivered.clear();
        self.buffered_acks.clear();
    }
}

/// Diagnostic summary of one `EffectStatus::Unknown` outbox record blocking dependent effects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownEffectInfo {
    /// Permanent effect identifier `(address, seq, index)`.
    pub id: DurableEffectId,
    /// Destination identifier.
    pub target: String,
    /// Delivery attempts recorded so far.
    pub attempts: u32,
    /// Safe diagnostic error recorded when transitioning to `Unknown`.
    pub last_error: Option<String>,
    /// Number of later unfinished effects for the same address blocked behind this record.
    pub blocked_count: usize,
}

/// Diagnostic summary of a per-address inbox head paused due to `exhausted == true`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExhaustedInboxInfo {
    /// Target actor address.
    pub address: String,
    /// Head sequence number currently paused.
    pub seq: u64,
    /// Scoped receipt identifier of the paused head entry.
    pub receipt_key: String,
    /// Attempts recorded before exhausting retry budget.
    pub attempts: u32,
    /// Safe redacted diagnostic error from the latest failure.
    pub last_error: Option<String>,
    /// Total pending inbox items currently queued for this address.
    pub pending_count: usize,
}

/// Diagnostic lag view for one registered durable stream subscription.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionLagInfo {
    /// Subscriber identifier.
    pub subscription_id: String,
    /// Target durable stream identifier.
    pub stream_id: String,
    /// Highest contiguous acknowledged position.
    pub acked_pos: u64,
    /// Earliest currently retained event position in the stream.
    pub earliest_pos: u64,
    /// Latest committed event position in the stream.
    pub latest_pos: u64,
    /// Number of committed events behind the stream head (`latest_pos - acked_pos`).
    pub lag: u64,
    /// True when compaction overtook `acked_pos + 1` and checkpoint resync is required.
    pub gap_detected: bool,
}

/// Current binary/JSON interchange format version for [`DurableHostSnapshot`] (`A07`).
pub const DURABLE_SNAPSHOT_FORMAT_VERSION: u32 = 1;

/// Serializable mirror of [`AdmissionLevel`] inside [`DurableHostSnapshot`] (`A07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotAdmissionLevel {
    /// Volatile RAM admission.
    Memory,
    /// Single-node local durable disk admission.
    LocalDisk,
    /// Replicated quorum log admission.
    Quorum,
}

impl From<AdmissionLevel> for SnapshotAdmissionLevel {
    fn from(level: AdmissionLevel) -> Self {
        match level {
            AdmissionLevel::Memory => Self::Memory,
            AdmissionLevel::LocalDisk => Self::LocalDisk,
            AdmissionLevel::Quorum => Self::Quorum,
        }
    }
}

impl From<SnapshotAdmissionLevel> for AdmissionLevel {
    fn from(level: SnapshotAdmissionLevel) -> Self {
        match level {
            SnapshotAdmissionLevel::Memory => Self::Memory,
            SnapshotAdmissionLevel::LocalDisk => Self::LocalDisk,
            SnapshotAdmissionLevel::Quorum => Self::Quorum,
        }
    }
}

/// Serializable mirror of [`AckStatus`] inside [`DurableHostSnapshot`] (`A07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotReceiptStatus {
    /// Input accepted into durable inbox.
    Accepted {
        /// Original admission durability boundary.
        level: SnapshotAdmissionLevel,
        /// Assigned per-address sequence.
        seq: u64,
    },
    /// Turn committed.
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

impl From<AckStatus> for SnapshotReceiptStatus {
    fn from(status: AckStatus) -> Self {
        match status {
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

impl From<SnapshotReceiptStatus> for AckStatus {
    fn from(status: SnapshotReceiptStatus) -> Self {
        match status {
            SnapshotReceiptStatus::Accepted { level, seq } => Self::Accepted {
                level: level.into(),
                seq,
            },
            SnapshotReceiptStatus::Committed { seq } => Self::Committed { seq },
            SnapshotReceiptStatus::Rejected { seq } => Self::Rejected { seq },
            SnapshotReceiptStatus::Delivered => Self::Delivered,
            SnapshotReceiptStatus::Unknown => Self::Unknown,
        }
    }
}

/// Portable receipt record captured in [`DurableHostSnapshot`] (`A07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableReceiptSnapshot {
    /// Scoped receipt key.
    pub receipt_key: String,
    /// Target actor address.
    pub address: String,
    /// Original immutable input payload bytes used for conflict detection.
    pub payload: Vec<u8>,
    /// Assigned per-address sequence number.
    pub seq: u64,
    /// Recorded admission/completion status.
    pub status: SnapshotReceiptStatus,
    /// Cached reply or refusal bytes if completed.
    pub cached_outcome: Option<Vec<u8>>,
    /// Optional ingress source stream identifier.
    pub source_stream: Option<String>,
    /// Optional ingress monotonic source ID.
    pub source_id: Option<i64>,
    /// Optional receipt expiration timestamp in epoch milliseconds.
    pub expires_at_ms: Option<u64>,
}

/// Portable stream history & checkpoint bundle captured in [`DurableHostSnapshot`] (`A07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableStreamSnapshot {
    /// Durable stream identifier.
    pub stream_id: String,
    /// Earliest retained event position (`0` if empty).
    pub earliest_pos: u64,
    /// Latest committed event position (`0` if empty).
    pub latest_pos: u64,
    /// Ordered retained committed facts.
    pub events: Vec<StreamEvent>,
    /// Optional active stream checkpoint shortcut.
    pub checkpoint: Option<StreamCheckpoint>,
    /// Persisted verified checkpoint generations ordered by `generation`.
    pub checkpoints: Vec<VerifiedCheckpoint>,
}

/// Portable durable stream subscription cursor captured in [`DurableHostSnapshot`] (`A07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableSubscriptionSnapshot {
    /// Subscriber identifier.
    pub subscription_id: String,
    /// Stream identifier.
    pub stream_id: String,
    /// Highest contiguous acknowledged stream position.
    pub acked_pos: u64,
    /// Configured in-flight delivery ceiling.
    pub max_in_flight: usize,
}

/// Canonical, CRC32-verified offline migration export covering actors, inbox, receipts,
/// outbox, domain operation keys, event streams, subscriptions, ingress offsets, and timers (`A07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableHostSnapshot {
    /// Interchange format version (`DURABLE_SNAPSHOT_FORMAT_VERSION`).
    pub format_version: u32,
    /// Informational origin backend label (`"sqlite"`, `"memory"`, `"cluster"`).
    pub source_backend: String,
    /// Persisted actor snapshots sorted by `address`.
    pub actors: Vec<DurableActor>,
    /// Unfinished inbox entries sorted by `(address, seq)`.
    pub inbox: Vec<InboxEntry>,
    /// Admission/completion receipts sorted by `receipt_key`.
    pub receipts: Vec<DurableReceiptSnapshot>,
    /// Outbox records sorted by `(address, seq, index)`.
    pub outbox: Vec<OutboxRecord>,
    /// Committed unique domain operation keys.
    pub domain_ops: BTreeMap<String, Vec<u8>>,
    /// Event streams and checkpoints sorted by `stream_id`.
    pub streams: Vec<DurableStreamSnapshot>,
    /// Stream subscription cursors sorted by `(subscription_id, stream_id)`.
    pub subscriptions: Vec<DurableSubscriptionSnapshot>,
    /// Confirmed monotonic ingress offsets.
    pub source_offsets: BTreeMap<String, i64>,
    /// Persisted durable schedules sorted by `schedule_id`.
    pub schedules: Vec<ScheduleRecord>,
    /// IEEE CRC32 checksum computed over the canonical JSON encoding of all data fields.
    pub crc32: u32,
}

#[derive(Serialize)]
struct SnapshotCrcPayload<'a> {
    format_version: u32,
    actors: &'a [DurableActor],
    inbox: &'a [InboxEntry],
    receipts: &'a [DurableReceiptSnapshot],
    outbox: &'a [OutboxRecord],
    domain_ops: &'a BTreeMap<String, Vec<u8>>,
    streams: &'a [DurableStreamSnapshot],
    subscriptions: &'a [DurableSubscriptionSnapshot],
    source_offsets: &'a BTreeMap<String, i64>,
    schedules: &'a [ScheduleRecord],
}

/// Summary returned after an idempotent [`DurableHostSnapshot`] import (`A07`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableImportReport {
    /// Actor rows imported/upserted.
    pub actors: usize,
    /// Inbox rows imported/upserted.
    pub inbox: usize,
    /// Receipt rows imported/upserted.
    pub receipts: usize,
    /// Outbox rows imported/upserted.
    pub outbox: usize,
    /// Domain operation keys imported/upserted.
    pub domain_ops: usize,
    /// Streams imported/upserted.
    pub streams: usize,
    /// Subscriptions imported/upserted.
    pub subscriptions: usize,
    /// Ingress source offsets imported/upserted.
    pub source_offsets: usize,
    /// Schedules imported/upserted.
    pub schedules: usize,
    /// Number of replicated/transactional chunks applied.
    pub chunks_applied: usize,
    /// True when the full snapshot completed; false when intentionally stopped mid-import.
    pub completed: bool,
}

/// Structured before-vs-after parity verification report for offline migration (`A07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableSnapshotParityReport {
    /// `true` when every actor, inbox, receipt, outbox, domain op, stream position/event,
    /// subscription cursor, ingress offset, and schedule matches exactly.
    pub matches: bool,
    /// Human-readable mismatch descriptions (empty when `matches == true`).
    pub differences: Vec<String>,
}

impl DurableHostSnapshot {
    /// Canonicalize collection ordering and seal a fresh [`DurableHostSnapshot`] with CRC32.
    #[must_use]
    pub fn seal(mut self) -> Self {
        self.canonicalize();
        self.crc32 = self.compute_crc32();
        self
    }

    /// Sort all variable-order collections canonically so exports from different backends
    /// compare byte-for-byte identically.
    pub fn canonicalize(&mut self) {
        self.actors.sort_by(|a, b| a.address.cmp(&b.address));
        self.inbox
            .sort_by(|a, b| a.address.cmp(&b.address).then(a.seq.cmp(&b.seq)));
        self.receipts
            .sort_by(|a, b| a.receipt_key.cmp(&b.receipt_key));
        self.outbox.sort_by(|a, b| a.id.cmp(&b.id));
        self.streams.sort_by(|a, b| a.stream_id.cmp(&b.stream_id));
        for stream in &mut self.streams {
            stream.events.sort_by_key(|e| e.position);
            stream.checkpoints.sort_by_key(|c| c.generation);
        }
        self.subscriptions.sort_by(|a, b| {
            a.subscription_id
                .cmp(&b.subscription_id)
                .then(a.stream_id.cmp(&b.stream_id))
        });
        self.schedules
            .sort_by(|a, b| a.schedule_id.cmp(&b.schedule_id));
    }

    /// Compute the deterministic IEEE CRC32 checksum over all payload collections.
    #[must_use]
    pub fn compute_crc32(&self) -> u32 {
        let payload = SnapshotCrcPayload {
            format_version: self.format_version,
            actors: &self.actors,
            inbox: &self.inbox,
            receipts: &self.receipts,
            outbox: &self.outbox,
            domain_ops: &self.domain_ops,
            streams: &self.streams,
            subscriptions: &self.subscriptions,
            source_offsets: &self.source_offsets,
            schedules: &self.schedules,
        };
        let bytes = serde_json::to_vec(&payload).unwrap_or_default();
        crc32_ieee(&bytes)
    }

    /// Validate format version, CRC32 integrity, key uniqueness, and stream position monotonicity
    /// BEFORE mutating any migration target (`A07`).
    pub fn validate(&self) -> Result<(), DurableError> {
        if self.format_version != DURABLE_SNAPSHOT_FORMAT_VERSION {
            return Err(DurableError::InvalidArgument(format!(
                "unsupported durable snapshot format_version {} (expected {DURABLE_SNAPSHOT_FORMAT_VERSION})",
                self.format_version
            )));
        }
        let computed = self.compute_crc32();
        if computed != self.crc32 {
            return Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!(
                    "durable snapshot CRC32 mismatch: expected {:#010x}, computed {:#010x}",
                    self.crc32, computed
                ),
            )));
        }
        let mut actor_keys = BTreeSet::new();
        for actor in &self.actors {
            if actor.address.is_empty() || !actor_keys.insert(actor.address.as_str()) {
                return Err(DurableError::InvalidArgument(format!(
                    "invalid or duplicate actor address {:?}",
                    actor.address
                )));
            }
        }
        let mut receipt_keys = BTreeSet::new();
        for rcpt in &self.receipts {
            if rcpt.receipt_key.is_empty() || !receipt_keys.insert(rcpt.receipt_key.as_str()) {
                return Err(DurableError::InvalidArgument(format!(
                    "invalid or duplicate receipt_key {:?}",
                    rcpt.receipt_key
                )));
            }
        }
        let mut schedule_ids = BTreeSet::new();
        for sched in &self.schedules {
            if sched.schedule_id.is_empty() || !schedule_ids.insert(sched.schedule_id.as_str()) {
                return Err(DurableError::InvalidArgument(format!(
                    "invalid or duplicate schedule_id {:?}",
                    sched.schedule_id
                )));
            }
        }
        for stream in &self.streams {
            if stream.stream_id.is_empty() {
                return Err(DurableError::InvalidArgument(String::from(
                    "empty stream_id in durable snapshot",
                )));
            }
            let mut prev = 0_u64;
            for ev in &stream.events {
                if ev.position <= prev
                    || ev.position < stream.earliest_pos
                    || ev.position > stream.latest_pos
                {
                    return Err(DurableError::InvalidArgument(format!(
                        "stream {:?} event position {} violates monotonic bounds [{}..={}]",
                        stream.stream_id, ev.position, stream.earliest_pos, stream.latest_pos
                    )));
                }
                prev = ev.position;
            }
            for cp in &stream.checkpoints {
                if !cp.verify_integrity() {
                    return Err(DurableError::Storage(StorageError::backend(
                        BackendErrorKind::Corruption,
                        format!(
                            "checkpoint generation {} for stream {:?} failed CRC32 check",
                            cp.generation, stream.stream_id
                        ),
                    )));
                }
            }
        }
        Ok(())
    }

    /// Compare two canonical snapshots for exact data and position parity (ignoring backend label
    /// and transport-specific admission durability level on still-accepted receipts) (`A07`).
    #[must_use]
    pub fn compare_parity(&self, other: &Self) -> DurableSnapshotParityReport {
        let mut left = self.clone();
        let mut right = other.clone();
        left.canonicalize();
        right.canonicalize();

        let mut differences = Vec::new();
        if left.actors != right.actors {
            differences.push(format!(
                "actors differ: left={} right={}",
                left.actors.len(),
                right.actors.len()
            ));
        }
        if left.inbox != right.inbox {
            differences.push(format!(
                "inbox differs: left={} right={}",
                left.inbox.len(),
                right.inbox.len()
            ));
        }
        let normalize_receipt = |r: &DurableReceiptSnapshot| {
            let mut copy = r.clone();
            if let SnapshotReceiptStatus::Accepted { seq, .. } = copy.status {
                copy.status = SnapshotReceiptStatus::Accepted {
                    level: SnapshotAdmissionLevel::Quorum,
                    seq,
                };
            }
            copy
        };
        let norm_left_rcpts: Vec<_> = left.receipts.iter().map(normalize_receipt).collect();
        let norm_right_rcpts: Vec<_> = right.receipts.iter().map(normalize_receipt).collect();
        if norm_left_rcpts != norm_right_rcpts {
            differences.push(format!(
                "receipts differ: left={} right={}",
                norm_left_rcpts.len(),
                norm_right_rcpts.len()
            ));
        }
        if left.outbox != right.outbox {
            differences.push(format!(
                "outbox differs: left={} right={}",
                left.outbox.len(),
                right.outbox.len()
            ));
        }
        if left.domain_ops != right.domain_ops {
            differences.push(format!(
                "domain_ops differ: left={} right={}",
                left.domain_ops.len(),
                right.domain_ops.len()
            ));
        }
        if left.streams != right.streams {
            differences.push(format!(
                "streams differ: left={} right={}",
                left.streams.len(),
                right.streams.len()
            ));
        }
        if left.subscriptions != right.subscriptions {
            differences.push(format!(
                "subscriptions differ: left={} right={}",
                left.subscriptions.len(),
                right.subscriptions.len()
            ));
        }
        if left.source_offsets != right.source_offsets {
            differences.push(format!(
                "source_offsets differ: left={} right={}",
                left.source_offsets.len(),
                right.source_offsets.len()
            ));
        }
        if left.schedules != right.schedules {
            differences.push(format!(
                "schedules differ: left={} right={}",
                left.schedules.len(),
                right.schedules.len()
            ));
        }

        DurableSnapshotParityReport {
            matches: differences.is_empty(),
            differences,
        }
    }
}

/// Unified operator diagnostics snapshot returned by [`DurableHost::durable_diagnostics`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableDiagnostics {
    /// Total durable actor snapshots stored in this host.
    pub actors_count: usize,
    /// Total unfinished entries across all per-address inboxes.
    pub pending_inbox_total: usize,
    /// Total `Pending` or `Claimed` outbox records awaiting delivery.
    pub pending_outbox_total: usize,
    /// Total permanently `Failed` outbox records.
    pub failed_outbox_total: usize,
    /// Unresolved `Unknown` outbox effects blocking subsequent sends.
    pub unknown_effects: Vec<UnknownEffectInfo>,
    /// Per-address inbox heads paused because `exhausted == true`.
    pub exhausted_inboxes: Vec<ExhaustedInboxInfo>,
    /// Registered stream subscriptions and their current lag.
    pub subscriptions: Vec<SubscriptionLagInfo>,
    /// Total retained receipts (accepted + unpruned completed/rejected).
    pub unpruned_receipts: usize,
    /// Number of currently active durable schedules.
    pub active_schedules: usize,
}

/// Unified async durable host contract covering two-transaction turns, fenced outbox
/// delivery, resumable stream subscriptions, durable schedules, and guarded compaction.
///
/// Implemented by [`MemoryDurableHost`], `SqliteDurableHost`, and `PostgresDurableHost`.
pub trait DurableHost: Send + Sync {
    /// Resolve a configured per-actor fact stream ID for both writes and replay.
    /// A sharded host can disambiguate IDs that would route to another actor.
    #[must_use]
    fn actor_stream_id(&self, _address: &str, configured: String) -> String {
        configured
    }

    /// Claim or advance fenced write authority for `address`.
    fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> impl Future<Output = Result<DurableActor, DurableError>> + Send;

    /// Transaction 1 (`Admission`): deduplicate, validate inbox capacity, assign `seq`,
    /// and persist inbox + receipt rows atomically.
    fn admit(
        &self,
        req: &AdmitRequest,
    ) -> impl Future<Output = Result<AdmitOutcome, DurableError>> + Send;

    /// Inspect the next unfinished inbox entry for `address`.
    fn peek_head(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<InboxEntry>, DurableError>> + Send;

    /// Inspect current durable actor metadata and snapshot for `address`.
    fn actor(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<DurableActor>, DurableError>> + Send;

    /// List persisted actor addresses starting with `prefix` in lexicographical order.
    fn list_actor_addresses(
        &self,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<String>, DurableError>> + Send {
        let _ = prefix;
        async { Ok(Vec::new()) }
    }

    /// Inspect a receipt by key.
    fn receipt(
        &self,
        receipt_key: &str,
    ) -> impl Future<Output = Result<Option<DurableReceipt>, DurableError>> + Send;

    /// Transaction 2 (`Completion`): atomically verify owner, sequence, revision, and
    /// optional per-address stream revision guard, then commit snapshot,
    /// facts, outbox effects, and schedule mutations.
    fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> impl Future<Output = Result<AckStatus, DurableError>> + Send;

    /// Convenience wrapper over [`Self::complete_turn_guarded`] with no schedule ops or stream guard.
    fn complete_turn(
        &self,
        commit: TurnCommit,
    ) -> impl Future<Output = Result<AckStatus, DurableError>> + Send {
        async move { self.complete_turn_guarded(commit, &[], None).await }
    }

    /// Record a transient execution error on the head inbox entry with backoff and attempt ceiling.
    fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send;

    /// Manually re-enable an exhausted head inbox entry under operator authorization.
    fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send;

    /// Persist a fenced pre-send `Effect claim` for the head unresolved effect of `address`.
    fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<Option<OutboxRecord>, DurableError>> + Send;

    /// Persist a fenced pre-send `Effect claim` strictly for the head unresolved effect of
    /// `(address, target)` so rate-limits, latency, or `Unknown` states on one recipient queue
    /// never block independent recipient queues (`M08`).
    fn claim_next_effect_for_target(
        &self,
        address: &str,
        target: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<Option<OutboxRecord>, DurableError>> + Send {
        let _ = target;
        self.claim_next_effect(address, owner_id, owner_epoch)
    }

    /// Confirm delivery of a claimed outbox effect under fenced authority.
    fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send;

    /// Mark an ambiguous send outcome as `Unknown`, blocking dependent outbox entries.
    fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> impl Future<Output = Result<(), DurableError>> + Send;

    /// Record a known retryable or terminal send refusal with bounded backoff.
    fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send;

    /// Explicitly reconcile an `Unknown` effect under operator authorization.
    fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send;

    /// Operator-authorized manual retry of a single `Failed` or backed-off `Pending` outbox
    /// effect, resetting `status = Pending`, `attempts = 0`, and `next_retry_ms = 0` (`M11`).
    ///
    /// Strictly refuses `Unknown` effects (`BlockedByUnknown`) so ambiguous sends always go
    /// through explicit [`Self::reconcile_unknown`].
    fn manual_retry_effect(
        &self,
        id: &DurableEffectId,
        authorized: bool,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
        let _ = (id, authorized);
        async {
            Err(DurableError::InvalidArgument(String::from(
                "manual_retry_effect unsupported by backend",
            )))
        }
    }

    /// List all outbox effects for `address` in permanent `(seq, idx)` order.
    fn outbox_for(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Vec<OutboxRecord>, DurableError>> + Send;

    /// Persist the confirmed contiguous ingress offset for `source_stream`.
    fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send;

    /// Read the confirmed contiguous ingress offset for `source_stream`.
    fn confirmed_source_offset(
        &self,
        source_stream: &str,
    ) -> impl Future<Output = Result<i64, DurableError>> + Send;

    /// Prune expired completed receipts not pinned behind an unconfirmed source gap.
    fn prune_completed_receipts(&self) -> impl Future<Output = Result<usize, DurableError>> + Send;

    /// Prune up to `limit` already-delivered outbox rows to keep storage bounded.
    fn prune_delivered_outbox(
        &self,
        limit: usize,
    ) -> impl Future<Output = Result<usize, DurableError>> + Send {
        let _ = limit;
        async { Ok(0) }
    }

    /// Prune up to `limit` oldest persisted domain operation keys to bound deduplication tables.
    fn prune_domain_operations(
        &self,
        limit: usize,
    ) -> impl Future<Output = Result<usize, DurableError>> + Send {
        let _ = limit;
        async { Ok(0) }
    }

    /// Prune up to `limit` inactive (`active == false`) schedule records.
    fn prune_inactive_schedules(
        &self,
        limit: usize,
    ) -> impl Future<Output = Result<usize, DurableError>> + Send {
        let _ = limit;
        async { Ok(0) }
    }

    /// Register or fetch a durable stream subscription.
    fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send;

    /// Poll next committed events or an explicit compaction gap for `(sub_id, stream_id)`.
    fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send;

    /// Acknowledge processed stream position along the contiguous prefix.
    fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send;

    /// Resynchronize a lagging subscription cursor to a checkpoint position.
    fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send;

    /// Read committed stream events strictly after `after_pos`.
    fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send;

    /// Inspect the current monotonic revision (`latest_pos`, `0` if empty) of `stream_id`.
    fn stream_revision(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send;

    /// Phase 1 of safe compaction: write a staging CRC32-protected checkpoint before promotion.
    fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send;

    /// Phase 2 of safe compaction: read back, verify CRC32, run `verify_snapshot`,
    /// verify suffix continuity, and atomically promote `generation` to `Active` while retaining
    /// the prior trusted checkpoint as `Superseded`.
    fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send
    where
        F: Fn(u32, &[u8]) -> Result<(), String> + Send;

    /// Phase 3 of safe compaction: prune facts strictly below `retain_from_pos`
    /// while respecting active checkpoint coverage, audit floors, and active subscriber cursors.
    fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> impl Future<Output = Result<CompactionReport, DurableError>> + Send;

    /// Load all persisted checkpoint generations for `stream_id`.
    fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<Vec<VerifiedCheckpoint>, DurableError>> + Send;

    /// Load `(earliest_pos, latest_pos, events)` currently retained for `stream_id`.
    fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<(u64, u64, Vec<StreamEvent>), DurableError>> + Send;

    /// Atomically load checkpoints and retained stream events from one consistent snapshot,
    /// preventing torn reads between concurrent compaction and replay.
    fn load_replay_snapshot(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<ReplaySnapshot, DurableError>> + Send {
        async move {
            let checkpoints = self.load_checkpoints(stream_id).await?;
            let (earliest_pos, latest_pos, events) = self.load_stream_range(stream_id).await?;
            Ok(ReplaySnapshot {
                checkpoints,
                earliest_pos,
                latest_pos,
                events,
            })
        }
    }

    /// Insert or replace a schedule by ID, incrementing its replacement generation.
    fn upsert_schedule(
        &self,
        spec: &ScheduleSpec,
    ) -> impl Future<Output = Result<ScheduleRecord, DurableError>> + Send;

    /// Cancel an active schedule by ID.
    fn cancel_schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<bool, DurableError>> + Send;

    /// Inspect a single persisted schedule record.
    fn schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<Option<ScheduleRecord>, DurableError>> + Send;

    /// List all currently active schedules ordered by `(next_run_ms, schedule_id)`.
    fn list_pending_schedules(
        &self,
    ) -> impl Future<Output = Result<Vec<ScheduleRecord>, DurableError>> + Send;

    /// Baseline compare-and-set claim for one schedule (non-transactional scheduler mode).
    fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> impl Future<Output = Result<Vec<DueOccurrence>, DurableError>> + Send;

    /// Atomically admit due schedule occurrences into `durable_inbox` and advance schedule rows.
    fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> impl Future<Output = Result<AdmitDueReport, DurableError>> + Send;

    /// Collect an operator diagnostics report covering `Unknown` outbox effects,
    /// exhausted inbox heads, subscription lag, unpruned receipts, and active schedules.
    fn durable_diagnostics(
        &self,
    ) -> impl Future<Output = Result<DurableDiagnostics, DurableError>> + Send;
}

/// Deterministic in-memory reference implementation of [`DurableHost`] for unit tests
/// and memory-vs-disk behavioral parity comparisons.
#[derive(Clone)]
pub struct MemoryDurableHost<C = SystemClock> {
    clock: C,
    inner: Arc<Mutex<MemState>>,
}

#[derive(Default)]
struct MemState {
    actors: BTreeMap<String, DurableActor>,
    inboxes: BTreeMap<String, VecDeque<InboxEntry>>,
    receipts: BTreeMap<String, MemReceipt>,
    outbox: BTreeMap<String, Vec<OutboxRecord>>,
    domain_ops: BTreeMap<String, Vec<u8>>,
    streams: BTreeMap<String, MemStream>,
    subscriptions: BTreeMap<(String, String), MemSubscription>,
    source_offsets: BTreeMap<String, i64>,
    schedules: BTreeMap<String, ScheduleRecord>,
}

struct MemReceipt {
    record: DurableReceipt,
    payload: Vec<u8>,
    source_stream: Option<String>,
    expires_at_ms: Option<u64>,
}

#[derive(Default)]
struct MemStream {
    earliest_pos: u64,
    latest_pos: u64,
    events: VecDeque<StreamEvent>,
    checkpoint: Option<StreamCheckpoint>,
    checkpoints: BTreeMap<u64, VerifiedCheckpoint>,
    next_checkpoint_gen: u64,
}

struct MemSubscription {
    acked_pos: u64,
    max_in_flight: usize,
    in_flight: SubInFlightTracker,
}

impl Default for MemoryDurableHost<SystemClock> {
    fn default() -> Self {
        Self::new(SystemClock)
    }
}

impl<C: Clock> MemoryDurableHost<C> {
    /// Create a fresh in-memory host (advertises [`AdmissionLevel::Memory`]).
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            inner: Arc::new(Mutex::new(MemState::default())),
        }
    }

    /// Claim or advance write authority for `address`, returning the updated actor under one lock.
    pub fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = if let Some(actor) = guard.actors.get_mut(address) {
            if epoch <= actor.owner_epoch {
                return Err(DurableError::StaleOwner);
            }
            owner_id.clone_into(&mut actor.owner_id);
            actor.owner_epoch = epoch;
            actor.clone()
        } else {
            let fresh = DurableActor {
                address: address.to_owned(),
                schema_version: 0,
                revision: 0,
                owner_id: owner_id.to_owned(),
                owner_epoch: epoch,
                snapshot: Vec::new(),
                completed_seq: 0,
            };
            guard.actors.insert(address.to_owned(), fresh.clone());
            fresh
        };
        Ok(actor)
    }

    /// Transaction 1 (in-memory): deduplicate, check inbox quota, and admit input.
    pub fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        if matches!(req.policy, DeliveryPolicy::BestEffort) {
            return Err(DurableError::UnsupportedPolicy(req.policy));
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = guard.receipts.get(&req.receipt_key) {
            if existing.record.address != req.address || existing.payload != req.payload {
                return Err(DurableError::Conflict);
            }
            return Ok(AdmitOutcome::Duplicate {
                seq: existing.record.seq,
                status: existing.record.status,
                cached_outcome: existing.record.cached_outcome.clone(),
            });
        }
        let completed = guard
            .actors
            .get(&req.address)
            .map_or(0, |a| a.completed_seq);
        let inbox = guard.inboxes.entry(req.address.clone()).or_default();
        if inbox.len() >= req.inbox_capacity.max(1) {
            return Err(DurableError::InboxFull);
        }
        let max_queued = inbox.back().map_or(0, |e| e.seq);
        let seq = completed.max(max_queued) + 1;
        inbox.push_back(InboxEntry {
            address: req.address.clone(),
            seq,
            receipt_key: req.receipt_key.clone(),
            codec: req.codec.clone(),
            payload: req.payload.clone(),
            attempts: 0,
            next_retry_ms: 0,
            last_error: None,
            exhausted: false,
        });
        guard.receipts.insert(
            req.receipt_key.clone(),
            MemReceipt {
                record: DurableReceipt {
                    receipt_key: req.receipt_key.clone(),
                    address: req.address.clone(),
                    seq,
                    status: AckStatus::Accepted {
                        level: AdmissionLevel::Memory,
                        seq,
                    },
                    cached_outcome: None,
                    source_id: req.source_id,
                },
                payload: req.payload.clone(),
                source_stream: req.source_stream.clone(),
                expires_at_ms: None,
            },
        );
        Ok(AdmitOutcome::Accepted {
            level: AdmissionLevel::Memory,
            seq,
        })
    }

    /// Inspect the next pending inbox entry for `address`.
    pub fn peek_head(&self, address: &str) -> Option<InboxEntry> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.inboxes.get(address)?.front().cloned()
    }

    /// Inspect current actor state.
    pub fn actor(&self, address: &str) -> Option<DurableActor> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.actors.get(address).cloned()
    }

    /// List persisted actor addresses starting with `prefix` in lexicographical order.
    pub fn list_actor_addresses(&self, prefix: &str) -> Vec<String> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .actors
            .keys()
            .filter(|addr| addr.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// Inspect a receipt by key.
    pub fn receipt(&self, receipt_key: &str) -> Option<DurableReceipt> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.receipts.get(receipt_key).map(|r| r.record.clone())
    }

    /// Transaction 2 (in-memory): atomically commit decision, state, facts, and outbox.
    pub fn complete_turn(&self, commit: TurnCommit) -> Result<AckStatus, DurableError> {
        self.complete_turn_with_schedules(commit, &[])
    }

    /// Transaction 2 (in-memory): atomically commit decision, state, facts, outbox, and
    /// timer/schedule mutations.
    pub fn complete_turn_with_schedules(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
    ) -> Result<AckStatus, DurableError> {
        self.complete_turn_guarded(commit, schedule_ops, None)
    }

    /// Transaction 2 (in-memory) with optional per-address stream revision guard.
    pub fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> Result<AckStatus, DurableError> {
        validate_stream_guard_facts(stream_guard, &commit.kind)?;
        let now = self.clock.now_ms();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = guard
            .actors
            .get(&commit.address)
            .ok_or(DurableError::StaleOwner)?;
        if actor.owner_id != commit.owner_id || actor.owner_epoch != commit.owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        if actor.revision != commit.expected_revision {
            return Err(DurableError::SequenceMismatch);
        }
        let head = guard
            .inboxes
            .get(&commit.address)
            .and_then(VecDeque::front)
            .ok_or(DurableError::SequenceMismatch)?;
        if head.seq != commit.expected_seq {
            return Err(DurableError::SequenceMismatch);
        }
        if let Some(sg) = stream_guard {
            let actual = guard.streams.get(&sg.stream_id).map_or(0, |s| s.latest_pos);
            if actual != sg.expected_revision {
                return Err(DurableError::StreamRevisionConflict {
                    expected: sg.expected_revision,
                    actual,
                });
            }
        }
        let receipt_key = head.receipt_key.clone();

        let (status, cached_outcome) = apply_mem_commit(
            &mut guard,
            &commit.address,
            commit.expected_seq,
            commit.kind,
        )?;

        for op in schedule_ops {
            apply_mem_schedule_op(&mut guard, op);
        }

        if let Some(inbox) = guard.inboxes.get_mut(&commit.address) {
            let _ = inbox.pop_front();
        }
        if let Some(rec) = guard.receipts.get_mut(&receipt_key) {
            rec.record.status = status;
            rec.record.cached_outcome = cached_outcome;
            rec.expires_at_ms = commit
                .receipt_ttl
                .map(|ttl| now.saturating_add(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX)));
        }
        Ok(status)
    }

    /// Record a transient execution failure on the head inbox entry.
    pub fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> Result<InboxEntry, DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = guard
            .actors
            .get(failure.address)
            .ok_or(DurableError::StaleOwner)?;
        if actor.owner_id != failure.owner_id || actor.owner_epoch != failure.owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        let head = guard
            .inboxes
            .get_mut(failure.address)
            .and_then(VecDeque::front_mut)
            .ok_or(DurableError::SequenceMismatch)?;
        if head.seq != failure.expected_seq {
            return Err(DurableError::SequenceMismatch);
        }
        head.attempts = head.attempts.saturating_add(1);
        head.exhausted = head.attempts >= failure.max_attempts.max(1);
        let add = u64::try_from(failure.backoff.as_millis()).unwrap_or(u64::MAX);
        head.next_retry_ms = self.clock.now_ms().saturating_add(add);
        head.last_error = Some(failure.safe_cause.chars().take(256).collect());
        Ok(head.clone())
    }

    /// Manually re-enable an exhausted head entry under authorization.
    pub fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> Result<InboxEntry, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let head = guard
            .inboxes
            .get_mut(address)
            .and_then(VecDeque::front_mut)
            .ok_or(DurableError::NotFound)?;
        head.attempts = 0;
        head.next_retry_ms = 0;
        head.exhausted = false;
        Ok(head.clone())
    }

    /// Claim the head unresolved outbox effect for `address` under fenced authority.
    pub fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.claim_next_effect_filtered(address, None, owner_id, owner_epoch)
    }

    /// Claim the head unresolved outbox effect matching `target` for `address` under fenced
    /// authority, isolating independent recipient queues (`M08`).
    pub fn claim_next_effect_for_target(
        &self,
        address: &str,
        target: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.claim_next_effect_filtered(address, Some(target), owner_id, owner_epoch)
    }

    fn claim_next_effect_filtered(
        &self,
        address: &str,
        target_filter: Option<&str>,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        let now = self.clock.now_ms();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = guard.actors.get(address).ok_or(DurableError::StaleOwner)?;
        if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        let Some(list) = guard.outbox.get_mut(address) else {
            return Ok(None);
        };
        let Some(rec) = list.iter_mut().find(|e| {
            target_filter.is_none_or(|t| e.target == t)
                && !matches!(e.status, EffectStatus::Delivered | EffectStatus::Failed)
        }) else {
            return Ok(None);
        };
        if rec.status == EffectStatus::Unknown {
            return Err(DurableError::BlockedByUnknown(rec.id.clone()));
        }
        if rec.status == EffectStatus::Claimed && !rec.idempotent {
            rec.status = EffectStatus::Unknown;
            rec.last_error = Some(String::from(
                "unresolved prior claim on non-idempotent effect",
            ));
            return Err(DurableError::BlockedByUnknown(rec.id.clone()));
        }
        if now < rec.next_retry_ms {
            return Ok(None);
        }
        rec.status = EffectStatus::Claimed;
        rec.claim_owner = Some(owner_id.to_owned());
        rec.claim_epoch = owner_epoch;
        rec.attempts = rec.attempts.saturating_add(1);
        Ok(Some(rec.clone()))
    }

    /// Confirm receiver delivery for a claimed effect.
    pub fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<(), DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = guard
            .actors
            .get(&id.address)
            .ok_or(DurableError::StaleOwner)?;
        if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        let rec = guard
            .outbox
            .get_mut(&id.address)
            .and_then(|l| l.iter_mut().find(|e| &e.id == id))
            .ok_or(DurableError::StaleOwner)?;
        if rec.status != EffectStatus::Claimed || rec.claim_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        rec.status = EffectStatus::Delivered;
        rec.last_error = None;
        Ok(())
    }

    /// Record an ambiguous send outcome as `Unknown`, blocking dependent sends.
    pub fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> Result<(), DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = guard
            .actors
            .get(&id.address)
            .ok_or(DurableError::StaleOwner)?;
        if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        let rec = guard
            .outbox
            .get_mut(&id.address)
            .and_then(|l| l.iter_mut().find(|e| &e.id == id))
            .ok_or(DurableError::StaleOwner)?;
        if rec.claim_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        rec.status = EffectStatus::Unknown;
        rec.last_error = Some(safe_cause.chars().take(256).collect());
        Ok(())
    }

    /// Record a known retryable or terminal send refusal with bounded backoff.
    pub fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> Result<EffectStatus, DurableError> {
        let now = self.clock.now_ms();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actor = guard
            .actors
            .get(&id.address)
            .ok_or(DurableError::StaleOwner)?;
        if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        let rec = guard
            .outbox
            .get_mut(&id.address)
            .and_then(|l| l.iter_mut().find(|e| &e.id == id))
            .ok_or(DurableError::StaleOwner)?;
        if rec.claim_epoch != owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        rec.last_error = Some(safe_cause.chars().take(256).collect());
        match retry_after {
            Some(delay) if rec.attempts < max_attempts.max(1) => {
                rec.status = EffectStatus::Pending;
                rec.next_retry_ms =
                    now.saturating_add(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
            }
            _ => {
                rec.status = EffectStatus::Failed;
                rec.next_retry_ms = 0;
            }
        }
        Ok(rec.status)
    }

    /// Explicitly reconcile an `Unknown` outbox effect under authorization.
    pub fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let rec = guard
            .outbox
            .get_mut(&id.address)
            .and_then(|l| {
                l.iter_mut()
                    .find(|e| &e.id == id && e.status == EffectStatus::Unknown)
            })
            .ok_or(DurableError::NotFound)?;
        rec.status = match action {
            ReconcileAction::ConfirmDelivered => EffectStatus::Delivered,
            ReconcileAction::RequeuePending => EffectStatus::Pending,
            ReconcileAction::MarkFailed => EffectStatus::Failed,
        };
        rec.next_retry_ms = 0;
        Ok(rec.status)
    }

    /// Operator-authorized manual retry of a single `Failed` or backed-off `Pending` effect.
    pub fn manual_retry_effect(
        &self,
        id: &DurableEffectId,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let rec = guard
            .outbox
            .get_mut(&id.address)
            .and_then(|l| l.iter_mut().find(|e| &e.id == id))
            .ok_or(DurableError::NotFound)?;
        match rec.status {
            EffectStatus::Failed | EffectStatus::Pending => {
                rec.status = EffectStatus::Pending;
                rec.attempts = 0;
                rec.next_retry_ms = 0;
                Ok(EffectStatus::Pending)
            }
            EffectStatus::Unknown => Err(DurableError::BlockedByUnknown(rec.id.clone())),
            EffectStatus::Delivered | EffectStatus::Claimed => Err(DurableError::Conflict),
        }
    }

    /// List all outbox effects for `address` in `(seq, idx)` order.
    pub fn outbox_for(&self, address: &str) -> Vec<OutboxRecord> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.outbox.get(address).cloned().unwrap_or_default()
    }

    /// Inspect confirmed source offset for `stream`.
    pub fn confirmed_source_offset(&self, stream: &str) -> i64 {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.source_offsets.get(stream).copied().unwrap_or(0)
    }

    /// Inspect current monotonic stream revision (`0` if empty).
    pub fn stream_revision(&self, stream_id: &str) -> u64 {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.streams.get(stream_id).map_or(0, |s| s.latest_pos)
    }

    /// Phase 1 of safe compaction: persist a staging CRC32 checkpoint.
    pub fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> VerifiedCheckpoint {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let stream = guard.streams.entry(stream_id.to_owned()).or_default();
        stream.next_checkpoint_gen = stream.next_checkpoint_gen.saturating_add(1);
        let generation = stream.next_checkpoint_gen;
        let cp = VerifiedCheckpoint::new(
            stream_id,
            generation,
            position,
            schema_version,
            snapshot,
            CheckpointState::Staging,
        );
        stream.checkpoints.insert(generation, cp.clone());
        cp
    }

    /// Phase 2 of safe compaction: verify CRC32, decodeability, and suffix continuity,
    /// then atomically promote `generation` to `Active` while keeping at most the latest 2
    /// `Superseded` checkpoints for fallback.
    pub fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> Result<VerifiedCheckpoint, DurableError>
    where
        F: Fn(u32, &[u8]) -> Result<(), String>,
    {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let stream = guard
            .streams
            .get_mut(stream_id)
            .ok_or(DurableError::NotFound)?;
        let staged = stream
            .checkpoints
            .get(&generation)
            .cloned()
            .ok_or(DurableError::NotFound)?;
        let active_position = stream
            .checkpoints
            .values()
            .filter(|cp| cp.state == CheckpointState::Active)
            .map(|cp| cp.position)
            .max();
        validate_checkpoint_promotion(&staged, active_position, stream.latest_pos)?;
        verify_snapshot(staged.schema_version, &staged.snapshot)
            .map_err(DurableError::CheckpointInvalid)?;
        let mut expected = staged.position.saturating_add(1);
        for ev in &stream.events {
            if ev.position <= staged.position {
                continue;
            }
            if ev.position != expected {
                return Err(DurableError::CheckpointInvalid(format!(
                    "suffix gap before promotion: expected {expected}, found {}",
                    ev.position
                )));
            }
            expected = expected.saturating_add(1);
        }
        if expected <= stream.latest_pos {
            return Err(DurableError::CheckpointInvalid(format!(
                "incomplete suffix before promotion: expected through {}, reached {}",
                stream.latest_pos,
                expected.saturating_sub(1)
            )));
        }
        for existing in stream.checkpoints.values_mut() {
            if existing.state == CheckpointState::Active {
                existing.state = CheckpointState::Superseded;
            }
        }
        let promoted = VerifiedCheckpoint {
            state: CheckpointState::Active,
            ..staged
        };
        stream.checkpoint = Some(promoted.to_stream_checkpoint());
        stream.checkpoints.insert(generation, promoted.clone());

        // Bound superseded history to the latest 2 generations so fallback works while memory stays bounded.
        let superseded_gens: Vec<u64> = stream
            .checkpoints
            .iter()
            .filter_map(|(&g, cp)| (cp.state == CheckpointState::Superseded).then_some(g))
            .collect();
        if superseded_gens.len() > 2 {
            for old_gen in &superseded_gens[..superseded_gens.len() - 2] {
                stream.checkpoints.remove(old_gen);
            }
        }
        Ok(promoted)
    }

    /// Phase 3 of safe compaction: prune facts strictly below `retain_from_pos`
    /// respecting the verified active checkpoint, audit floor, and active subscriptions.
    pub fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> Result<CompactionReport, DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let min_sub_acked: Option<u64> = match policy.subscriber_mode {
            SubscriberRetentionMode::BlockActive => guard
                .subscriptions
                .iter()
                .filter(|((_, sid), _)| sid == stream_id)
                .map(|(_, sub)| sub.acked_pos)
                .min(),
            SubscriberRetentionMode::AllowResyncWithCheckpoint => None,
        };
        let stream = guard
            .streams
            .get_mut(stream_id)
            .ok_or(DurableError::NotFound)?;
        let active_cp = stream
            .checkpoints
            .values()
            .filter(|cp| cp.state == CheckpointState::Active)
            .max_by_key(|cp| cp.generation)
            .cloned()
            .ok_or_else(|| {
                DurableError::CheckpointInvalid(String::from(
                    "cannot prune stream before a verified active checkpoint is installed",
                ))
            })?;
        if !active_cp.verify_integrity() {
            return Err(DurableError::CheckpointInvalid(String::from(
                "active checkpoint CRC32 integrity failed before prune",
            )));
        }
        let plan =
            compute_prune_boundary(active_cp.position, retain_from_pos, policy, min_sub_acked);
        let effective = plan.effective_retain_from;
        let mut pruned = 0usize;
        while stream
            .events
            .front()
            .is_some_and(|ev| ev.position < effective)
        {
            let _ = stream.events.pop_front();
            pruned += 1;
        }
        stream.earliest_pos = stream
            .events
            .front()
            .map_or(effective.max(stream.earliest_pos), |ev| ev.position);
        Ok(CompactionReport {
            checkpoint_generation: active_cp.generation,
            checkpoint_position: active_cp.position,
            pruned_events: pruned,
            earliest_pos: stream.earliest_pos,
            retained_by_audit: plan.retained_by_audit,
            retained_by_subscribers: plan.retained_by_subscribers,
        })
    }

    /// Load all persisted checkpoint generations for `stream_id`.
    pub fn load_checkpoints(&self, stream_id: &str) -> Vec<VerifiedCheckpoint> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .streams
            .get(stream_id)
            .map_or_else(Vec::new, |s| s.checkpoints.values().cloned().collect())
    }

    /// Load `(earliest_pos, latest_pos, events)` currently retained for `stream_id`.
    pub fn load_stream_range(&self, stream_id: &str) -> (u64, u64, Vec<StreamEvent>) {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.streams.get(stream_id).map_or_else(
            || (0, 0, Vec::new()),
            |s| {
                (
                    s.earliest_pos,
                    s.latest_pos,
                    s.events.iter().cloned().collect(),
                )
            },
        )
    }

    /// Atomically load checkpoints and retained stream history under one lock.
    pub fn load_replay_snapshot(&self, stream_id: &str) -> ReplaySnapshot {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .streams
            .get(stream_id)
            .map_or_else(ReplaySnapshot::default, |s| ReplaySnapshot {
                checkpoints: s.checkpoints.values().cloned().collect(),
                earliest_pos: s.earliest_pos,
                latest_pos: s.latest_pos,
                events: s.events.iter().cloned().collect(),
            })
    }

    /// Insert or replace a schedule by ID, incrementing its replacement generation.
    pub fn upsert_schedule(&self, spec: &ScheduleSpec) -> ScheduleRecord {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        apply_mem_schedule_op(&mut guard, &ScheduleOp::Upsert(spec.clone()));
        guard
            .schedules
            .get(&spec.schedule_id)
            .cloned()
            .expect("schedule inserted")
    }

    /// Cancel an active schedule by ID. Returns `true` if it was active.
    pub fn cancel_schedule(&self, schedule_id: &str) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rec) = guard.schedules.get_mut(schedule_id)
            && rec.active
        {
            rec.active = false;
            return true;
        }
        false
    }

    /// Inspect a persisted schedule record by ID.
    pub fn schedule(&self, schedule_id: &str) -> Option<ScheduleRecord> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.schedules.get(schedule_id).cloned()
    }

    /// List all currently active schedules ordered by `(next_run_ms, schedule_id)`.
    pub fn list_pending_schedules(&self) -> Vec<ScheduleRecord> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut list: Vec<ScheduleRecord> = guard
            .schedules
            .values()
            .filter(|s| s.active)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            a.next_run_ms
                .cmp(&b.next_run_ms)
                .then_with(|| a.schedule_id.cmp(&b.schedule_id))
        });
        list
    }

    /// Baseline compare-and-set claim on the in-memory host, returning all due occurrences for
    /// this schedule without dropping bounded catch-up entries.
    pub fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Vec<DueOccurrence> {
        let now = self.clock.now_ms();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(rec) = guard.schedules.get(schedule_id).cloned() else {
            return Vec::new();
        };
        if !rec.active
            || rec.generation != expected_generation
            || rec.next_run_ms != expected_next_run_ms
            || now < rec.next_run_ms
        {
            return Vec::new();
        }
        let Some(plan) = compute_advance_plan(&rec, now) else {
            return Vec::new();
        };
        if let Some(slot) = guard.schedules.get_mut(schedule_id) {
            slot.occurrence_seq = plan.next_occurrence_seq;
            slot.next_run_ms = plan.next_run_ms;
            slot.active = plan.next_active;
            slot.unknown_handler_preserved = false;
        }
        plan.occurrences
    }

    /// Atomically admit due occurrences per schedule into the in-memory inbox and advance
    /// schedule rows.
    ///
    /// Deduplicates existing occurrence receipts, validates capacity before mutating
    /// a schedule, and isolates `InboxFull` per schedule so unrelated addresses proceed.
    pub fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        let now = self.clock.now_ms();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut due_records: Vec<ScheduleRecord> = guard
            .schedules
            .values()
            .filter(|s| s.active && s.next_run_ms <= now)
            .cloned()
            .collect();
        due_records.sort_by(|a, b| {
            a.next_run_ms
                .cmp(&b.next_run_ms)
                .then_with(|| a.schedule_id.cmp(&b.schedule_id))
        });

        let mut report = AdmitDueReport::default();
        for rec in due_records {
            let id = rec.schedule_id.clone();
            if let Some(known) = known_handlers
                && !known.contains(&rec.handler_name)
            {
                if let Some(slot) = guard.schedules.get_mut(&id) {
                    slot.unknown_handler_preserved = true;
                }
                continue;
            }
            let Some(plan) = compute_advance_plan(&rec, now) else {
                continue;
            };

            // Pre-check per-address capacity for all non-duplicate occurrences BEFORE mutating.
            let new_count = plan
                .occurrences
                .iter()
                .filter(|occ| !guard.receipts.contains_key(&occ.occurrence_id))
                .count();
            let current_queued = guard
                .inboxes
                .get(&rec.target_address)
                .map_or(0, VecDeque::len);
            if current_queued.saturating_add(new_count) > rec.inbox_capacity.max(1) {
                report.deferred_full.push(id);
                continue;
            }

            let mut encoded_envelopes = Vec::with_capacity(plan.occurrences.len());
            for occ in &plan.occurrences {
                let bytes = ScheduledCommandEnvelope::from_occurrence(occ).encode_bytes()?;
                encoded_envelopes.push(bytes);
            }

            for (mut occ, envelope_bytes) in plan.occurrences.into_iter().zip(encoded_envelopes) {
                if let Some(existing) = guard.receipts.get(&occ.occurrence_id) {
                    occ.admitted_seq = Some(existing.record.seq);
                    report.admitted.push(occ);
                    continue;
                }
                let completed = guard
                    .actors
                    .get(&occ.target_address)
                    .map_or(0, |a| a.completed_seq);
                let inbox = guard.inboxes.entry(occ.target_address.clone()).or_default();
                let max_q = inbox.back().map_or(0, |e| e.seq);
                let seq = completed.max(max_q).saturating_add(1);
                inbox.push_back(InboxEntry {
                    address: occ.target_address.clone(),
                    seq,
                    receipt_key: occ.occurrence_id.clone(),
                    codec: String::from(SCHEDULE_INBOX_CODEC),
                    payload: envelope_bytes.clone(),
                    attempts: 0,
                    next_retry_ms: 0,
                    last_error: None,
                    exhausted: false,
                });
                guard.receipts.insert(
                    occ.occurrence_id.clone(),
                    MemReceipt {
                        record: DurableReceipt {
                            receipt_key: occ.occurrence_id.clone(),
                            address: occ.target_address.clone(),
                            seq,
                            status: AckStatus::Accepted {
                                level: AdmissionLevel::Memory,
                                seq,
                            },
                            cached_outcome: None,
                            source_id: None,
                        },
                        payload: envelope_bytes,
                        source_stream: None,
                        expires_at_ms: None,
                    },
                );
                occ.admitted_seq = Some(seq);
                report.admitted.push(occ);
            }
            if let Some(slot) = guard.schedules.get_mut(&id) {
                slot.occurrence_seq = plan.next_occurrence_seq;
                slot.next_run_ms = plan.next_run_ms;
                slot.active = plan.next_active;
                slot.unknown_handler_preserved = false;
            }
        }
        Ok(report)
    }

    /// Persist the confirmed contiguous ingress offset for `stream` monotonically.
    pub fn confirm_source_offset(&self, stream: &str, offset: i64) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .source_offsets
            .entry(stream.to_owned())
            .and_modify(|cur| *cur = (*cur).max(offset))
            .or_insert(offset);
    }

    /// Prune expired completed receipts unless still pinned behind an unconfirmed source gap.
    pub fn prune_receipts(&self) -> usize {
        let now = self.clock.now_ms();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let offsets = guard.source_offsets.clone();
        let before = guard.receipts.len();
        guard.receipts.retain(|_, rec| {
            if matches!(rec.record.status, AckStatus::Accepted { .. }) {
                return true;
            }
            if let (Some(stream), Some(src_id)) = (&rec.source_stream, rec.record.source_id) {
                let confirmed = offsets.get(stream).copied().unwrap_or(0);
                if src_id >= confirmed {
                    return true;
                }
            }
            rec.expires_at_ms.is_none_or(|exp| now < exp)
        });
        before.saturating_sub(guard.receipts.len())
    }

    /// Prune up to `limit` already-delivered outbox records.
    pub fn prune_delivered_outbox(&self, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut removed = 0_usize;
        guard.outbox.retain(|_, list| {
            list.retain(|rec| {
                if removed < limit && rec.status == EffectStatus::Delivered {
                    removed += 1;
                    false
                } else {
                    true
                }
            });
            !list.is_empty()
        });
        removed
    }

    /// Prune up to `limit` persisted domain operation keys in deterministic key order.
    pub fn prune_domain_operations(&self, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let keys: Vec<String> = guard.domain_ops.keys().take(limit).cloned().collect();
        let mut removed = 0_usize;
        for k in keys {
            if guard.domain_ops.remove(&k).is_some() {
                removed += 1;
            }
        }
        removed
    }

    /// Prune up to `limit` inactive (`active == false`) schedules.
    pub fn prune_inactive_schedules(&self, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let keys: Vec<String> = guard
            .schedules
            .iter()
            .filter(|(_, s)| !s.active)
            .map(|(k, _)| k.clone())
            .take(limit)
            .collect();
        let mut removed = 0_usize;
        for k in keys {
            if guard.schedules.remove(&k).is_some() {
                removed += 1;
            }
        }
        removed
    }

    /// Register or fetch a stream subscription, returning its current `acked_pos` under one lock.
    pub fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> u64 {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let sub = guard
            .subscriptions
            .entry((sub_id.to_owned(), stream_id.to_owned()))
            .or_insert_with(|| MemSubscription {
                acked_pos: 0,
                max_in_flight: max_in_flight.max(1),
                in_flight: SubInFlightTracker::default(),
            });
        sub.acked_pos
    }

    /// Poll next events for a subscription or report an explicit compaction gap.
    pub fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (sub_id.to_owned(), stream_id.to_owned());
        let sub = guard
            .subscriptions
            .get(&key)
            .ok_or(DurableError::NotFound)?;
        let expected_next = sub.acked_pos + 1;
        let in_flight_avail = sub.in_flight.available_slots(sub.max_in_flight);
        if in_flight_avail == 0 {
            return Err(DurableError::InFlightLimit);
        }
        let Some(stream) = guard.streams.get(stream_id) else {
            return Ok(SubscriptionPoll::Events(Vec::new()));
        };
        if stream.earliest_pos > 0 && expected_next < stream.earliest_pos {
            let checkpoint = verified_mem_gap_checkpoint(stream, stream_id)?;
            return Ok(SubscriptionPoll::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available: stream.earliest_pos,
                    latest_position: stream.latest_pos,
                },
                checkpoint,
            });
        }
        let cap = limit.max(1).min(in_flight_avail);
        let events: Vec<StreamEvent> = stream
            .events
            .iter()
            .filter(|ev| ev.position >= expected_next && sub.in_flight.is_deliverable(ev.position))
            .take(cap)
            .cloned()
            .collect();
        let sub_mut = guard
            .subscriptions
            .get_mut(&key)
            .expect("subscription exists");
        for ev in &events {
            sub_mut.in_flight.mark_delivered(ev.position);
        }
        Ok(SubscriptionPoll::Events(events))
    }

    /// Acknowledge processed stream position, advancing cursor strictly along the
    /// contiguous prefix.
    pub fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> Result<u64, DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let sub = guard
            .subscriptions
            .get_mut(&(sub_id.to_owned(), stream_id.to_owned()))
            .ok_or(DurableError::NotFound)?;
        sub.acked_pos = sub.in_flight.ack(sub.acked_pos, position);
        Ok(sub.acked_pos)
    }

    /// Compact history older than `retain_from_pos` with a verified checkpoint.
    pub fn compact_stream(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        checkpoint: StreamCheckpoint,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let stream = guard.streams.entry(stream_id.to_owned()).or_default();
        while stream
            .events
            .front()
            .is_some_and(|ev| ev.position < retain_from_pos)
        {
            let _ = stream.events.pop_front();
        }
        stream.earliest_pos = stream
            .events
            .front()
            .map_or(retain_from_pos, |ev| ev.position);
        stream.checkpoint = Some(checkpoint);
    }

    /// Resync a lagging subscription cursor to a checkpoint position after observing a gap.
    pub fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> Result<(), DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let sub = guard
            .subscriptions
            .get_mut(&(sub_id.to_owned(), stream_id.to_owned()))
            .ok_or(DurableError::NotFound)?;
        sub.acked_pos = checkpoint_pos;
        sub.in_flight.clear();
        Ok(())
    }

    /// Read committed stream events strictly after `after_pos`, returning a [`SubscriptionPoll::Gap`]
    /// if compaction already removed `after_pos + 1`.
    pub fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(stream) = guard.streams.get(stream_id) else {
            return Ok(SubscriptionPoll::Events(Vec::new()));
        };
        let expected_next = after_pos.saturating_add(1);
        if stream.earliest_pos > expected_next {
            let checkpoint = verified_mem_gap_checkpoint(stream, stream_id)?;
            return Ok(SubscriptionPoll::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available: stream.earliest_pos,
                    latest_position: stream.latest_pos,
                },
                checkpoint,
            });
        }
        let events = stream
            .events
            .iter()
            .filter(|ev| ev.position > after_pos)
            .take(limit.max(1))
            .cloned()
            .collect();
        Ok(SubscriptionPoll::Events(events))
    }

    /// Collect an operator diagnostics snapshot across all inboxes, outboxes,
    /// subscriptions, receipts, and schedules.
    #[must_use]
    pub fn durable_diagnostics(&self) -> DurableDiagnostics {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut diag = DurableDiagnostics {
            actors_count: guard.actors.len(),
            unpruned_receipts: guard.receipts.len(),
            active_schedules: guard.schedules.values().filter(|s| s.active).count(),
            ..DurableDiagnostics::default()
        };

        for (address, queue) in &guard.inboxes {
            diag.pending_inbox_total = diag.pending_inbox_total.saturating_add(queue.len());
            if let Some(head) = queue.front()
                && head.exhausted
            {
                diag.exhausted_inboxes.push(ExhaustedInboxInfo {
                    address: address.clone(),
                    seq: head.seq,
                    receipt_key: head.receipt_key.clone(),
                    attempts: head.attempts,
                    last_error: head.last_error.clone(),
                    pending_count: queue.len(),
                });
            }
        }

        for records in guard.outbox.values() {
            for (idx, rec) in records.iter().enumerate() {
                match rec.status {
                    EffectStatus::Pending | EffectStatus::Claimed => {
                        diag.pending_outbox_total = diag.pending_outbox_total.saturating_add(1);
                    }
                    EffectStatus::Failed => {
                        diag.failed_outbox_total = diag.failed_outbox_total.saturating_add(1);
                    }
                    EffectStatus::Unknown => {
                        let blocked_count = records[idx + 1..]
                            .iter()
                            .filter(|later| {
                                matches!(
                                    later.status,
                                    EffectStatus::Pending
                                        | EffectStatus::Claimed
                                        | EffectStatus::Unknown
                                )
                            })
                            .count();
                        diag.unknown_effects.push(UnknownEffectInfo {
                            id: rec.id.clone(),
                            target: rec.target.clone(),
                            attempts: rec.attempts,
                            last_error: rec.last_error.clone(),
                            blocked_count,
                        });
                    }
                    EffectStatus::Delivered => {}
                }
            }
        }

        for ((subscription_id, stream_id), sub) in &guard.subscriptions {
            let (earliest_pos, latest_pos) = guard
                .streams
                .get(stream_id)
                .map_or((0, 0), |s| (s.earliest_pos, s.latest_pos));
            diag.subscriptions.push(SubscriptionLagInfo {
                subscription_id: subscription_id.clone(),
                stream_id: stream_id.clone(),
                acked_pos: sub.acked_pos,
                earliest_pos,
                latest_pos,
                lag: latest_pos.saturating_sub(sub.acked_pos),
                gap_detected: earliest_pos > sub.acked_pos.saturating_add(1),
            });
        }

        diag
    }

    /// Export a verifiable CRC32-sealed offline migration snapshot of all in-memory durable state (`A07`).
    #[must_use]
    pub fn export_durable_snapshot(&self) -> DurableHostSnapshot {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let actors = guard.actors.values().cloned().collect();
        let inbox = guard
            .inboxes
            .values()
            .flat_map(|q| q.iter().cloned())
            .collect();
        let receipts = guard
            .receipts
            .values()
            .map(|r| DurableReceiptSnapshot {
                receipt_key: r.record.receipt_key.clone(),
                address: r.record.address.clone(),
                payload: r.payload.clone(),
                seq: r.record.seq,
                status: r.record.status.into(),
                cached_outcome: r.record.cached_outcome.clone(),
                source_stream: r.source_stream.clone(),
                source_id: r.record.source_id,
                expires_at_ms: r.expires_at_ms,
            })
            .collect();
        let outbox = guard
            .outbox
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        let streams = guard
            .streams
            .iter()
            .map(|(stream_id, st)| DurableStreamSnapshot {
                stream_id: stream_id.clone(),
                earliest_pos: st.earliest_pos,
                latest_pos: st.latest_pos,
                events: st.events.iter().cloned().collect(),
                checkpoint: st.checkpoint.clone(),
                checkpoints: st.checkpoints.values().cloned().collect(),
            })
            .collect();
        let subscriptions = guard
            .subscriptions
            .iter()
            .map(
                |((subscription_id, stream_id), sub)| DurableSubscriptionSnapshot {
                    subscription_id: subscription_id.clone(),
                    stream_id: stream_id.clone(),
                    acked_pos: sub.acked_pos,
                    max_in_flight: sub.max_in_flight,
                },
            )
            .collect();
        let schedules = guard.schedules.values().cloned().collect();
        DurableHostSnapshot {
            format_version: DURABLE_SNAPSHOT_FORMAT_VERSION,
            source_backend: String::from("memory"),
            actors,
            inbox,
            receipts,
            outbox,
            domain_ops: guard.domain_ops.clone(),
            streams,
            subscriptions,
            source_offsets: guard.source_offsets.clone(),
            schedules,
            crc32: 0,
        }
        .seal()
    }

    /// Validate and idempotently import a [`DurableHostSnapshot`] into this in-memory host (`A07`).
    pub fn import_durable_snapshot(
        &self,
        snapshot: &DurableHostSnapshot,
    ) -> Result<DurableImportReport, DurableError> {
        snapshot.validate()?;
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for actor in &snapshot.actors {
            guard.actors.insert(actor.address.clone(), actor.clone());
        }
        for entry in &snapshot.inbox {
            let queue = guard.inboxes.entry(entry.address.clone()).or_default();
            if let Some(existing) = queue.iter_mut().find(|e| e.seq == entry.seq) {
                *existing = entry.clone();
            } else {
                queue.push_back(entry.clone());
                let mut sorted: Vec<_> = queue.drain(..).collect();
                sorted.sort_by_key(|e| e.seq);
                queue.extend(sorted);
            }
        }
        for rcpt in &snapshot.receipts {
            guard.receipts.insert(
                rcpt.receipt_key.clone(),
                MemReceipt {
                    record: DurableReceipt {
                        receipt_key: rcpt.receipt_key.clone(),
                        address: rcpt.address.clone(),
                        seq: rcpt.seq,
                        status: rcpt.status.into(),
                        cached_outcome: rcpt.cached_outcome.clone(),
                        source_id: rcpt.source_id,
                    },
                    payload: rcpt.payload.clone(),
                    source_stream: rcpt.source_stream.clone(),
                    expires_at_ms: rcpt.expires_at_ms,
                },
            );
        }
        for rec in &snapshot.outbox {
            let list = guard.outbox.entry(rec.id.address.clone()).or_default();
            if let Some(existing) = list.iter_mut().find(|r| r.id == rec.id) {
                *existing = rec.clone();
            } else {
                list.push(rec.clone());
                list.sort_by(|a, b| a.id.cmp(&b.id));
            }
        }
        for (k, v) in &snapshot.domain_ops {
            guard.domain_ops.insert(k.clone(), v.clone());
        }
        for stream in &snapshot.streams {
            let st = guard.streams.entry(stream.stream_id.clone()).or_default();
            st.earliest_pos = stream.earliest_pos;
            st.latest_pos = stream.latest_pos;
            let mut by_pos: BTreeMap<u64, StreamEvent> =
                st.events.drain(..).map(|e| (e.position, e)).collect();
            for ev in &stream.events {
                by_pos.insert(ev.position, ev.clone());
            }
            st.events = by_pos.into_values().collect();
            st.checkpoint.clone_from(&stream.checkpoint);
            for cp in &stream.checkpoints {
                st.next_checkpoint_gen = st.next_checkpoint_gen.max(cp.generation);
                st.checkpoints.insert(cp.generation, cp.clone());
            }
        }
        for sub in &snapshot.subscriptions {
            guard.subscriptions.insert(
                (sub.subscription_id.clone(), sub.stream_id.clone()),
                MemSubscription {
                    acked_pos: sub.acked_pos,
                    max_in_flight: sub.max_in_flight,
                    in_flight: SubInFlightTracker::new(),
                },
            );
        }
        for (src, off) in &snapshot.source_offsets {
            let cur = guard.source_offsets.entry(src.clone()).or_insert(*off);
            if *off > *cur {
                *cur = *off;
            }
        }
        for sched in &snapshot.schedules {
            guard
                .schedules
                .insert(sched.schedule_id.clone(), sched.clone());
        }
        Ok(DurableImportReport {
            actors: snapshot.actors.len(),
            inbox: snapshot.inbox.len(),
            receipts: snapshot.receipts.len(),
            outbox: snapshot.outbox.len(),
            domain_ops: snapshot.domain_ops.len(),
            streams: snapshot.streams.len(),
            subscriptions: snapshot.subscriptions.len(),
            source_offsets: snapshot.source_offsets.len(),
            schedules: snapshot.schedules.len(),
            chunks_applied: 1,
            completed: true,
        })
    }
}

fn verified_mem_gap_checkpoint(
    stream: &MemStream,
    stream_id: &str,
) -> Result<Option<StreamCheckpoint>, DurableError> {
    if let Some(active_cp) = stream
        .checkpoints
        .values()
        .filter(|cp| cp.state == CheckpointState::Active)
        .max_by_key(|cp| cp.generation)
    {
        if !active_cp.verify_integrity() {
            return Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!(
                    "active checkpoint generation {} for stream {stream_id:?} failed CRC32 verification on gap resync",
                    active_cp.generation
                ),
            )));
        }
        return Ok(Some(active_cp.to_stream_checkpoint()));
    }
    Ok(stream.checkpoint.clone())
}

fn apply_mem_schedule_op(guard: &mut MemState, op: &ScheduleOp) {
    match op {
        ScheduleOp::Upsert(spec) => {
            let next_gen = guard
                .schedules
                .get(&spec.schedule_id)
                .map_or(1, |prev| prev.generation.saturating_add(1));
            guard.schedules.insert(
                spec.schedule_id.clone(),
                ScheduleRecord {
                    schedule_id: spec.schedule_id.clone(),
                    generation: next_gen,
                    occurrence_seq: 0,
                    target_address: spec.target_address.clone(),
                    handler_name: spec.handler_name.clone(),
                    codec: spec.codec.clone(),
                    payload: spec.payload.clone(),
                    next_run_ms: spec.due_at_ms,
                    recurrence: spec.recurrence,
                    late_policy: spec.late_policy,
                    missed_policy: spec.missed_policy,
                    inbox_capacity: spec.inbox_capacity.max(1),
                    active: true,
                    unknown_handler_preserved: false,
                },
            );
        }
        ScheduleOp::Cancel { schedule_id } => {
            if let Some(rec) = guard.schedules.get_mut(schedule_id) {
                rec.active = false;
            }
        }
    }
}

fn apply_mem_commit(
    guard: &mut MemState,
    address: &str,
    expected_seq: u64,
    kind: TurnCommitKind,
) -> Result<(AckStatus, Option<Vec<u8>>), DurableError> {
    match kind {
        TurnCommitKind::Commit {
            schema_version,
            next_snapshot,
            cached_reply,
            operation_key,
            facts,
            effects,
        } => {
            if let Some((op_key, op_val)) = operation_key {
                if guard.domain_ops.contains_key(&op_key) {
                    return Err(DurableError::DuplicateOperationKey);
                }
                guard.domain_ops.insert(op_key, op_val);
            }
            let actor_mut = guard.actors.get_mut(address).expect("actor verified above");
            actor_mut.schema_version = schema_version;
            actor_mut.revision += 1;
            actor_mut.snapshot = next_snapshot;
            actor_mut.completed_seq = expected_seq;

            for fact in facts {
                let stream = guard.streams.entry(fact.stream_id.clone()).or_default();
                let pos = stream.latest_pos + 1;
                if stream.earliest_pos == 0 {
                    stream.earliest_pos = pos;
                }
                stream.latest_pos = pos;
                stream.events.push_back(StreamEvent {
                    stream_id: fact.stream_id,
                    position: pos,
                    address: address.to_owned(),
                    turn_seq: expected_seq,
                    schema_version: fact.schema_version,
                    payload: fact.payload,
                });
            }

            let out = guard.outbox.entry(address.to_owned()).or_default();
            for (index, spec) in effects.into_iter().enumerate() {
                out.push(OutboxRecord {
                    id: DurableEffectId {
                        address: address.to_owned(),
                        seq: expected_seq,
                        index,
                    },
                    target: spec.target,
                    payload: spec.payload,
                    idempotent: spec.idempotent,
                    status: EffectStatus::Pending,
                    claim_owner: None,
                    claim_epoch: 0,
                    attempts: 0,
                    next_retry_ms: 0,
                    last_error: None,
                });
            }
            Ok((AckStatus::Committed { seq: expected_seq }, cached_reply))
        }
        TurnCommitKind::Reject { cached_rejection } => {
            let actor_mut = guard.actors.get_mut(address).expect("actor verified above");
            actor_mut.completed_seq = expected_seq;
            Ok((
                AckStatus::Rejected { seq: expected_seq },
                Some(cached_rejection),
            ))
        }
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "futures must stay lazy so dropping an unpolled DurableHost future executes zero side effects"
)]
impl<C: Clock> DurableHost for MemoryDurableHost<C> {
    async fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        self.claim_owner(address, owner_id, epoch)
    }

    async fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        self.admit(req)
    }

    async fn peek_head(&self, address: &str) -> Result<Option<InboxEntry>, DurableError> {
        Ok(self.peek_head(address))
    }

    async fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        Ok(self.actor(address))
    }

    async fn list_actor_addresses(&self, prefix: &str) -> Result<Vec<String>, DurableError> {
        Ok(self.list_actor_addresses(prefix))
    }

    async fn receipt(&self, receipt_key: &str) -> Result<Option<DurableReceipt>, DurableError> {
        Ok(self.receipt(receipt_key))
    }

    async fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> Result<AckStatus, DurableError> {
        self.complete_turn_guarded(commit, schedule_ops, stream_guard)
    }

    async fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> Result<InboxEntry, DurableError> {
        self.record_turn_failure(failure)
    }

    async fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> Result<InboxEntry, DurableError> {
        self.manual_retry_head(address, authorized)
    }

    async fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.claim_next_effect(address, owner_id, owner_epoch)
    }

    async fn claim_next_effect_for_target(
        &self,
        address: &str,
        target: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.claim_next_effect_for_target(address, target, owner_id, owner_epoch)
    }

    async fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<(), DurableError> {
        self.mark_effect_delivered(id, owner_id, owner_epoch)
    }

    async fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> Result<(), DurableError> {
        self.mark_effect_unknown(id, owner_id, owner_epoch, safe_cause)
    }

    async fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> Result<EffectStatus, DurableError> {
        self.mark_effect_retry_or_fail(
            id,
            owner_id,
            owner_epoch,
            safe_cause,
            retry_after,
            max_attempts,
        )
    }

    async fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        self.reconcile_unknown(id, action, authorized)
    }

    async fn manual_retry_effect(
        &self,
        id: &DurableEffectId,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        self.manual_retry_effect(id, authorized)
    }

    async fn outbox_for(&self, address: &str) -> Result<Vec<OutboxRecord>, DurableError> {
        Ok(self.outbox_for(address))
    }

    async fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> Result<(), DurableError> {
        self.confirm_source_offset(source_stream, confirmed_offset);
        Ok(())
    }

    async fn confirmed_source_offset(&self, source_stream: &str) -> Result<i64, DurableError> {
        Ok(self.confirmed_source_offset(source_stream))
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        Ok(self.prune_receipts())
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        Ok(self.prune_delivered_outbox(limit))
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        Ok(self.prune_domain_operations(limit))
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        Ok(self.prune_inactive_schedules(limit))
    }

    async fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        Ok(self.register_subscription(sub_id, stream_id, max_in_flight))
    }

    async fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        self.poll_subscription(sub_id, stream_id, limit)
    }

    async fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> Result<u64, DurableError> {
        self.ack_subscription(sub_id, stream_id, position)
    }

    async fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> Result<(), DurableError> {
        self.resync_subscription(sub_id, stream_id, checkpoint_pos)
    }

    async fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        self.read_stream_after(stream_id, after_pos, limit)
    }

    async fn stream_revision(&self, stream_id: &str) -> Result<u64, DurableError> {
        Ok(self.stream_revision(stream_id))
    }

    async fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> Result<VerifiedCheckpoint, DurableError> {
        Ok(self.install_staging_checkpoint(stream_id, position, schema_version, snapshot))
    }

    async fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> Result<VerifiedCheckpoint, DurableError>
    where
        F: Fn(u32, &[u8]) -> Result<(), String> + Send,
    {
        self.verify_and_promote_checkpoint(stream_id, generation, verify_snapshot)
    }

    async fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> Result<CompactionReport, DurableError> {
        self.prune_stream_with_policy(stream_id, retain_from_pos, policy)
    }

    async fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
        Ok(self.load_checkpoints(stream_id))
    }

    async fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> Result<(u64, u64, Vec<StreamEvent>), DurableError> {
        Ok(self.load_stream_range(stream_id))
    }

    async fn load_replay_snapshot(&self, stream_id: &str) -> Result<ReplaySnapshot, DurableError> {
        Ok(self.load_replay_snapshot(stream_id))
    }

    async fn upsert_schedule(&self, spec: &ScheduleSpec) -> Result<ScheduleRecord, DurableError> {
        Ok(self.upsert_schedule(spec))
    }

    async fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, DurableError> {
        Ok(self.cancel_schedule(schedule_id))
    }

    async fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRecord>, DurableError> {
        Ok(self.schedule(schedule_id))
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        Ok(self.list_pending_schedules())
    }

    async fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        Ok(self.claim_due_s4(schedule_id, expected_generation, expected_next_run_ms))
    }

    async fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        self.admit_due_msg5(known_handlers)
    }

    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        Ok(self.durable_diagnostics())
    }
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type SnapshotVerifier<'a> = &'a (dyn Fn(u32, &[u8]) -> Result<(), String> + Send + Sync + 'a);
type StreamRange = (u64, u64, Vec<StreamEvent>);

trait ErasedDurableHost: Send + Sync {
    fn actor_stream_id(&self, address: &str, configured: String) -> String;

    fn claim_owner<'a>(
        &'a self,
        address: &'a str,
        owner_id: &'a str,
        epoch: u64,
    ) -> BoxFuture<'a, Result<DurableActor, DurableError>>;
    fn admit<'a>(
        &'a self,
        req: &'a AdmitRequest,
    ) -> BoxFuture<'a, Result<AdmitOutcome, DurableError>>;
    fn peek_head<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Option<InboxEntry>, DurableError>>;
    fn actor<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Option<DurableActor>, DurableError>>;
    fn list_actor_addresses<'a>(
        &'a self,
        prefix: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, DurableError>>;
    fn receipt<'a>(
        &'a self,
        receipt_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<DurableReceipt>, DurableError>>;
    fn complete_turn_guarded<'a>(
        &'a self,
        commit: TurnCommit,
        schedule_ops: &'a [ScheduleOp],
        stream_guard: Option<&'a StreamRevisionGuard>,
    ) -> BoxFuture<'a, Result<AckStatus, DurableError>>;
    fn record_turn_failure<'a>(
        &'a self,
        failure: &'a TurnFailure<'a>,
    ) -> BoxFuture<'a, Result<InboxEntry, DurableError>>;
    fn manual_retry_head<'a>(
        &'a self,
        address: &'a str,
        authorized: bool,
    ) -> BoxFuture<'a, Result<InboxEntry, DurableError>>;
    fn claim_next_effect<'a>(
        &'a self,
        address: &'a str,
        owner_id: &'a str,
        owner_epoch: u64,
    ) -> BoxFuture<'a, Result<Option<OutboxRecord>, DurableError>>;
    fn claim_next_effect_for_target<'a>(
        &'a self,
        address: &'a str,
        target: &'a str,
        owner_id: &'a str,
        owner_epoch: u64,
    ) -> BoxFuture<'a, Result<Option<OutboxRecord>, DurableError>>;
    fn mark_effect_delivered<'a>(
        &'a self,
        id: &'a DurableEffectId,
        owner_id: &'a str,
        owner_epoch: u64,
    ) -> BoxFuture<'a, Result<(), DurableError>>;
    fn mark_effect_unknown<'a>(
        &'a self,
        id: &'a DurableEffectId,
        owner_id: &'a str,
        owner_epoch: u64,
        safe_cause: &'a str,
    ) -> BoxFuture<'a, Result<(), DurableError>>;
    fn mark_effect_retry_or_fail<'a>(
        &'a self,
        id: &'a DurableEffectId,
        owner_id: &'a str,
        owner_epoch: u64,
        safe_cause: &'a str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> BoxFuture<'a, Result<EffectStatus, DurableError>>;
    fn reconcile_unknown<'a>(
        &'a self,
        id: &'a DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> BoxFuture<'a, Result<EffectStatus, DurableError>>;
    fn manual_retry_effect<'a>(
        &'a self,
        id: &'a DurableEffectId,
        authorized: bool,
    ) -> BoxFuture<'a, Result<EffectStatus, DurableError>>;
    fn outbox_for<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Vec<OutboxRecord>, DurableError>>;
    fn confirm_source_offset<'a>(
        &'a self,
        source_stream: &'a str,
        confirmed_offset: i64,
    ) -> BoxFuture<'a, Result<(), DurableError>>;
    fn confirmed_source_offset<'a>(
        &'a self,
        source_stream: &'a str,
    ) -> BoxFuture<'a, Result<i64, DurableError>>;
    fn prune_completed_receipts(&self) -> BoxFuture<'_, Result<usize, DurableError>>;
    fn prune_delivered_outbox(&self, limit: usize) -> BoxFuture<'_, Result<usize, DurableError>>;
    fn prune_domain_operations(&self, limit: usize) -> BoxFuture<'_, Result<usize, DurableError>>;
    fn prune_inactive_schedules(&self, limit: usize) -> BoxFuture<'_, Result<usize, DurableError>>;
    fn register_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        max_in_flight: usize,
    ) -> BoxFuture<'a, Result<u64, DurableError>>;
    fn poll_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<SubscriptionPoll, DurableError>>;
    fn ack_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        position: u64,
    ) -> BoxFuture<'a, Result<u64, DurableError>>;
    fn resync_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        checkpoint_pos: u64,
    ) -> BoxFuture<'a, Result<(), DurableError>>;
    fn read_stream_after<'a>(
        &'a self,
        stream_id: &'a str,
        after_pos: u64,
        limit: usize,
    ) -> BoxFuture<'a, Result<SubscriptionPoll, DurableError>>;
    fn stream_revision<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<u64, DurableError>>;
    fn install_staging_checkpoint<'a>(
        &'a self,
        stream_id: &'a str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> BoxFuture<'a, Result<VerifiedCheckpoint, DurableError>>;
    fn verify_and_promote_checkpoint<'a>(
        &'a self,
        stream_id: &'a str,
        generation: u64,
        verify_snapshot: SnapshotVerifier<'a>,
    ) -> BoxFuture<'a, Result<VerifiedCheckpoint, DurableError>>;
    fn prune_stream_with_policy<'a>(
        &'a self,
        stream_id: &'a str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> BoxFuture<'a, Result<CompactionReport, DurableError>>;
    fn load_checkpoints<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<VerifiedCheckpoint>, DurableError>>;
    fn load_stream_range<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<StreamRange, DurableError>>;
    fn load_replay_snapshot<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<ReplaySnapshot, DurableError>>;
    fn upsert_schedule<'a>(
        &'a self,
        spec: &'a ScheduleSpec,
    ) -> BoxFuture<'a, Result<ScheduleRecord, DurableError>>;
    fn cancel_schedule<'a>(
        &'a self,
        schedule_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, DurableError>>;
    fn schedule<'a>(
        &'a self,
        schedule_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ScheduleRecord>, DurableError>>;
    fn list_pending_schedules(&self) -> BoxFuture<'_, Result<Vec<ScheduleRecord>, DurableError>>;
    fn claim_due_s4<'a>(
        &'a self,
        schedule_id: &'a str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> BoxFuture<'a, Result<Vec<DueOccurrence>, DurableError>>;
    fn admit_due_msg5<'a>(
        &'a self,
        known_handlers: Option<&'a BTreeSet<String>>,
    ) -> BoxFuture<'a, Result<AdmitDueReport, DurableError>>;
    fn durable_diagnostics(&self) -> BoxFuture<'_, Result<DurableDiagnostics, DurableError>>;
}

impl<H: DurableHost> ErasedDurableHost for H {
    fn actor_stream_id(&self, address: &str, configured: String) -> String {
        DurableHost::actor_stream_id(self, address, configured)
    }

    fn claim_owner<'a>(
        &'a self,
        address: &'a str,
        owner_id: &'a str,
        epoch: u64,
    ) -> BoxFuture<'a, Result<DurableActor, DurableError>> {
        Box::pin(DurableHost::claim_owner(self, address, owner_id, epoch))
    }

    fn admit<'a>(
        &'a self,
        req: &'a AdmitRequest,
    ) -> BoxFuture<'a, Result<AdmitOutcome, DurableError>> {
        Box::pin(DurableHost::admit(self, req))
    }

    fn peek_head<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Option<InboxEntry>, DurableError>> {
        Box::pin(DurableHost::peek_head(self, address))
    }

    fn actor<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Option<DurableActor>, DurableError>> {
        Box::pin(DurableHost::actor(self, address))
    }

    fn list_actor_addresses<'a>(
        &'a self,
        prefix: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, DurableError>> {
        Box::pin(DurableHost::list_actor_addresses(self, prefix))
    }

    fn receipt<'a>(
        &'a self,
        receipt_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<DurableReceipt>, DurableError>> {
        Box::pin(DurableHost::receipt(self, receipt_key))
    }

    fn complete_turn_guarded<'a>(
        &'a self,
        commit: TurnCommit,
        schedule_ops: &'a [ScheduleOp],
        stream_guard: Option<&'a StreamRevisionGuard>,
    ) -> BoxFuture<'a, Result<AckStatus, DurableError>> {
        Box::pin(DurableHost::complete_turn_guarded(
            self,
            commit,
            schedule_ops,
            stream_guard,
        ))
    }

    fn record_turn_failure<'a>(
        &'a self,
        failure: &'a TurnFailure<'a>,
    ) -> BoxFuture<'a, Result<InboxEntry, DurableError>> {
        Box::pin(DurableHost::record_turn_failure(self, failure))
    }

    fn manual_retry_head<'a>(
        &'a self,
        address: &'a str,
        authorized: bool,
    ) -> BoxFuture<'a, Result<InboxEntry, DurableError>> {
        Box::pin(DurableHost::manual_retry_head(self, address, authorized))
    }

    fn claim_next_effect<'a>(
        &'a self,
        address: &'a str,
        owner_id: &'a str,
        owner_epoch: u64,
    ) -> BoxFuture<'a, Result<Option<OutboxRecord>, DurableError>> {
        Box::pin(DurableHost::claim_next_effect(
            self,
            address,
            owner_id,
            owner_epoch,
        ))
    }

    fn claim_next_effect_for_target<'a>(
        &'a self,
        address: &'a str,
        target: &'a str,
        owner_id: &'a str,
        owner_epoch: u64,
    ) -> BoxFuture<'a, Result<Option<OutboxRecord>, DurableError>> {
        Box::pin(DurableHost::claim_next_effect_for_target(
            self,
            address,
            target,
            owner_id,
            owner_epoch,
        ))
    }

    fn mark_effect_delivered<'a>(
        &'a self,
        id: &'a DurableEffectId,
        owner_id: &'a str,
        owner_epoch: u64,
    ) -> BoxFuture<'a, Result<(), DurableError>> {
        Box::pin(DurableHost::mark_effect_delivered(
            self,
            id,
            owner_id,
            owner_epoch,
        ))
    }

    fn mark_effect_unknown<'a>(
        &'a self,
        id: &'a DurableEffectId,
        owner_id: &'a str,
        owner_epoch: u64,
        safe_cause: &'a str,
    ) -> BoxFuture<'a, Result<(), DurableError>> {
        Box::pin(DurableHost::mark_effect_unknown(
            self,
            id,
            owner_id,
            owner_epoch,
            safe_cause,
        ))
    }

    fn mark_effect_retry_or_fail<'a>(
        &'a self,
        id: &'a DurableEffectId,
        owner_id: &'a str,
        owner_epoch: u64,
        safe_cause: &'a str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> BoxFuture<'a, Result<EffectStatus, DurableError>> {
        Box::pin(DurableHost::mark_effect_retry_or_fail(
            self,
            id,
            owner_id,
            owner_epoch,
            safe_cause,
            retry_after,
            max_attempts,
        ))
    }

    fn reconcile_unknown<'a>(
        &'a self,
        id: &'a DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> BoxFuture<'a, Result<EffectStatus, DurableError>> {
        Box::pin(DurableHost::reconcile_unknown(self, id, action, authorized))
    }

    fn manual_retry_effect<'a>(
        &'a self,
        id: &'a DurableEffectId,
        authorized: bool,
    ) -> BoxFuture<'a, Result<EffectStatus, DurableError>> {
        Box::pin(DurableHost::manual_retry_effect(self, id, authorized))
    }

    fn outbox_for<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Vec<OutboxRecord>, DurableError>> {
        Box::pin(DurableHost::outbox_for(self, address))
    }

    fn confirm_source_offset<'a>(
        &'a self,
        source_stream: &'a str,
        confirmed_offset: i64,
    ) -> BoxFuture<'a, Result<(), DurableError>> {
        Box::pin(DurableHost::confirm_source_offset(
            self,
            source_stream,
            confirmed_offset,
        ))
    }

    fn confirmed_source_offset<'a>(
        &'a self,
        source_stream: &'a str,
    ) -> BoxFuture<'a, Result<i64, DurableError>> {
        Box::pin(DurableHost::confirmed_source_offset(self, source_stream))
    }

    fn prune_completed_receipts(&self) -> BoxFuture<'_, Result<usize, DurableError>> {
        Box::pin(DurableHost::prune_completed_receipts(self))
    }

    fn prune_delivered_outbox(&self, limit: usize) -> BoxFuture<'_, Result<usize, DurableError>> {
        Box::pin(DurableHost::prune_delivered_outbox(self, limit))
    }

    fn prune_domain_operations(&self, limit: usize) -> BoxFuture<'_, Result<usize, DurableError>> {
        Box::pin(DurableHost::prune_domain_operations(self, limit))
    }

    fn prune_inactive_schedules(&self, limit: usize) -> BoxFuture<'_, Result<usize, DurableError>> {
        Box::pin(DurableHost::prune_inactive_schedules(self, limit))
    }

    fn register_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        max_in_flight: usize,
    ) -> BoxFuture<'a, Result<u64, DurableError>> {
        Box::pin(DurableHost::register_subscription(
            self,
            sub_id,
            stream_id,
            max_in_flight,
        ))
    }

    fn poll_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<SubscriptionPoll, DurableError>> {
        Box::pin(DurableHost::poll_subscription(
            self, sub_id, stream_id, limit,
        ))
    }

    fn ack_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        position: u64,
    ) -> BoxFuture<'a, Result<u64, DurableError>> {
        Box::pin(DurableHost::ack_subscription(
            self, sub_id, stream_id, position,
        ))
    }

    fn resync_subscription<'a>(
        &'a self,
        sub_id: &'a str,
        stream_id: &'a str,
        checkpoint_pos: u64,
    ) -> BoxFuture<'a, Result<(), DurableError>> {
        Box::pin(DurableHost::resync_subscription(
            self,
            sub_id,
            stream_id,
            checkpoint_pos,
        ))
    }

    fn read_stream_after<'a>(
        &'a self,
        stream_id: &'a str,
        after_pos: u64,
        limit: usize,
    ) -> BoxFuture<'a, Result<SubscriptionPoll, DurableError>> {
        Box::pin(DurableHost::read_stream_after(
            self, stream_id, after_pos, limit,
        ))
    }

    fn stream_revision<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<u64, DurableError>> {
        Box::pin(DurableHost::stream_revision(self, stream_id))
    }

    fn install_staging_checkpoint<'a>(
        &'a self,
        stream_id: &'a str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> BoxFuture<'a, Result<VerifiedCheckpoint, DurableError>> {
        Box::pin(DurableHost::install_staging_checkpoint(
            self,
            stream_id,
            position,
            schema_version,
            snapshot,
        ))
    }

    fn verify_and_promote_checkpoint<'a>(
        &'a self,
        stream_id: &'a str,
        generation: u64,
        verify_snapshot: SnapshotVerifier<'a>,
    ) -> BoxFuture<'a, Result<VerifiedCheckpoint, DurableError>> {
        Box::pin(DurableHost::verify_and_promote_checkpoint(
            self,
            stream_id,
            generation,
            verify_snapshot,
        ))
    }

    fn prune_stream_with_policy<'a>(
        &'a self,
        stream_id: &'a str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> BoxFuture<'a, Result<CompactionReport, DurableError>> {
        Box::pin(DurableHost::prune_stream_with_policy(
            self,
            stream_id,
            retain_from_pos,
            policy,
        ))
    }

    fn load_checkpoints<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<VerifiedCheckpoint>, DurableError>> {
        Box::pin(DurableHost::load_checkpoints(self, stream_id))
    }

    fn load_stream_range<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<StreamRange, DurableError>> {
        Box::pin(DurableHost::load_stream_range(self, stream_id))
    }

    fn load_replay_snapshot<'a>(
        &'a self,
        stream_id: &'a str,
    ) -> BoxFuture<'a, Result<ReplaySnapshot, DurableError>> {
        Box::pin(DurableHost::load_replay_snapshot(self, stream_id))
    }

    fn upsert_schedule<'a>(
        &'a self,
        spec: &'a ScheduleSpec,
    ) -> BoxFuture<'a, Result<ScheduleRecord, DurableError>> {
        Box::pin(DurableHost::upsert_schedule(self, spec))
    }

    fn cancel_schedule<'a>(
        &'a self,
        schedule_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, DurableError>> {
        Box::pin(DurableHost::cancel_schedule(self, schedule_id))
    }

    fn schedule<'a>(
        &'a self,
        schedule_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ScheduleRecord>, DurableError>> {
        Box::pin(DurableHost::schedule(self, schedule_id))
    }

    fn list_pending_schedules(&self) -> BoxFuture<'_, Result<Vec<ScheduleRecord>, DurableError>> {
        Box::pin(DurableHost::list_pending_schedules(self))
    }

    fn claim_due_s4<'a>(
        &'a self,
        schedule_id: &'a str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> BoxFuture<'a, Result<Vec<DueOccurrence>, DurableError>> {
        Box::pin(DurableHost::claim_due_s4(
            self,
            schedule_id,
            expected_generation,
            expected_next_run_ms,
        ))
    }

    fn admit_due_msg5<'a>(
        &'a self,
        known_handlers: Option<&'a BTreeSet<String>>,
    ) -> BoxFuture<'a, Result<AdmitDueReport, DurableError>> {
        Box::pin(DurableHost::admit_due_msg5(self, known_handlers))
    }

    fn durable_diagnostics(&self) -> BoxFuture<'_, Result<DurableDiagnostics, DurableError>> {
        Box::pin(DurableHost::durable_diagnostics(self))
    }
}

/// Cheaply cloneable, type-erased [`DurableHost`] handle hiding the concrete durable
/// backend (`MemoryDurableHost`, `SqliteDurableHost`, `PostgresDurableHost`) behind an [`Arc`].
#[derive(Clone)]
pub struct DynDurableHost {
    inner: Arc<dyn ErasedDurableHost>,
}

impl DynDurableHost {
    /// Erase any [`DurableHost`] behind a [`DynDurableHost`].
    ///
    /// Passing an already-erased [`DynDurableHost`] reuses its existing [`Arc`].
    #[must_use]
    pub fn new<H: DurableHost + 'static>(host: H) -> Self {
        let any: &dyn Any = &host;
        if let Some(existing) = any.downcast_ref::<Self>() {
            return existing.clone();
        }
        Self {
            inner: Arc::new(host),
        }
    }
}

impl fmt::Debug for DynDurableHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynDurableHost").finish_non_exhaustive()
    }
}

impl DurableHost for DynDurableHost {
    fn actor_stream_id(&self, address: &str, configured: String) -> String {
        self.inner.actor_stream_id(address, configured)
    }

    async fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        self.inner.claim_owner(address, owner_id, epoch).await
    }

    async fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        self.inner.admit(req).await
    }

    async fn peek_head(&self, address: &str) -> Result<Option<InboxEntry>, DurableError> {
        self.inner.peek_head(address).await
    }

    async fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        self.inner.actor(address).await
    }

    async fn list_actor_addresses(&self, prefix: &str) -> Result<Vec<String>, DurableError> {
        self.inner.list_actor_addresses(prefix).await
    }

    async fn receipt(&self, receipt_key: &str) -> Result<Option<DurableReceipt>, DurableError> {
        self.inner.receipt(receipt_key).await
    }

    async fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> Result<AckStatus, DurableError> {
        self.inner
            .complete_turn_guarded(commit, schedule_ops, stream_guard)
            .await
    }

    async fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> Result<InboxEntry, DurableError> {
        self.inner.record_turn_failure(failure).await
    }

    async fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> Result<InboxEntry, DurableError> {
        self.inner.manual_retry_head(address, authorized).await
    }

    async fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.inner
            .claim_next_effect(address, owner_id, owner_epoch)
            .await
    }

    async fn claim_next_effect_for_target(
        &self,
        address: &str,
        target: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.inner
            .claim_next_effect_for_target(address, target, owner_id, owner_epoch)
            .await
    }

    async fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<(), DurableError> {
        self.inner
            .mark_effect_delivered(id, owner_id, owner_epoch)
            .await
    }

    async fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> Result<(), DurableError> {
        self.inner
            .mark_effect_unknown(id, owner_id, owner_epoch, safe_cause)
            .await
    }

    async fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> Result<EffectStatus, DurableError> {
        self.inner
            .mark_effect_retry_or_fail(
                id,
                owner_id,
                owner_epoch,
                safe_cause,
                retry_after,
                max_attempts,
            )
            .await
    }

    async fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        self.inner.reconcile_unknown(id, action, authorized).await
    }

    async fn manual_retry_effect(
        &self,
        id: &DurableEffectId,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        self.inner.manual_retry_effect(id, authorized).await
    }

    async fn outbox_for(&self, address: &str) -> Result<Vec<OutboxRecord>, DurableError> {
        self.inner.outbox_for(address).await
    }

    async fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> Result<(), DurableError> {
        self.inner
            .confirm_source_offset(source_stream, confirmed_offset)
            .await
    }

    async fn confirmed_source_offset(&self, source_stream: &str) -> Result<i64, DurableError> {
        self.inner.confirmed_source_offset(source_stream).await
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        self.inner.prune_completed_receipts().await
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        self.inner.prune_delivered_outbox(limit).await
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        self.inner.prune_domain_operations(limit).await
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        self.inner.prune_inactive_schedules(limit).await
    }

    async fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        self.inner
            .register_subscription(sub_id, stream_id, max_in_flight)
            .await
    }

    async fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        self.inner.poll_subscription(sub_id, stream_id, limit).await
    }

    async fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> Result<u64, DurableError> {
        self.inner
            .ack_subscription(sub_id, stream_id, position)
            .await
    }

    async fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> Result<(), DurableError> {
        self.inner
            .resync_subscription(sub_id, stream_id, checkpoint_pos)
            .await
    }

    async fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        self.inner
            .read_stream_after(stream_id, after_pos, limit)
            .await
    }

    async fn stream_revision(&self, stream_id: &str) -> Result<u64, DurableError> {
        self.inner.stream_revision(stream_id).await
    }

    async fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> Result<VerifiedCheckpoint, DurableError> {
        self.inner
            .install_staging_checkpoint(stream_id, position, schema_version, snapshot)
            .await
    }

    async fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> Result<VerifiedCheckpoint, DurableError>
    where
        F: Fn(u32, &[u8]) -> Result<(), String> + Send,
    {
        let guard = Mutex::new(verify_snapshot);
        let verifier = |schema: u32, bytes: &[u8]| {
            let f = guard.lock().unwrap_or_else(PoisonError::into_inner);
            f(schema, bytes)
        };
        self.inner
            .verify_and_promote_checkpoint(stream_id, generation, &verifier)
            .await
    }

    async fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> Result<CompactionReport, DurableError> {
        self.inner
            .prune_stream_with_policy(stream_id, retain_from_pos, policy)
            .await
    }

    async fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
        self.inner.load_checkpoints(stream_id).await
    }

    async fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> Result<(u64, u64, Vec<StreamEvent>), DurableError> {
        self.inner.load_stream_range(stream_id).await
    }

    async fn load_replay_snapshot(&self, stream_id: &str) -> Result<ReplaySnapshot, DurableError> {
        self.inner.load_replay_snapshot(stream_id).await
    }

    async fn upsert_schedule(&self, spec: &ScheduleSpec) -> Result<ScheduleRecord, DurableError> {
        self.inner.upsert_schedule(spec).await
    }

    async fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, DurableError> {
        self.inner.cancel_schedule(schedule_id).await
    }

    async fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRecord>, DurableError> {
        self.inner.schedule(schedule_id).await
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        self.inner.list_pending_schedules().await
    }

    async fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        self.inner
            .claim_due_s4(schedule_id, expected_generation, expected_next_run_ms)
            .await
    }

    async fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        self.inner.admit_due_msg5(known_handlers).await
    }

    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        self.inner.durable_diagnostics().await
    }
}

#[cfg(test)]
mod tests {
    use relega_core::domain::Aggregate;

    use super::*;
    use crate::clock::ManualClock;
    use crate::event_sourcing::{
        EventSourcedReplayEngine, EventSourcingError, FactCodec, SnapshotCodec,
    };

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct NumAgg(i64);

    impl Aggregate for NumAgg {
        type Command = i64;
        type Event = i64;
        type Rejection = &'static str;

        fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
            Ok(*command)
        }

        fn evolve(&self, event: &Self::Event) -> Self {
            Self(self.0 + event)
        }
    }

    struct NumCodec;

    impl FactCodec<i64> for NumCodec {
        const CURRENT_VERSION: u32 = 1;

        fn encode(&self, event: &i64) -> Result<Vec<u8>, EventSourcingError> {
            Ok(event.to_be_bytes().to_vec())
        }

        fn decode_version(&self, version: u32, raw: &[u8]) -> Result<i64, EventSourcingError> {
            match version {
                1 => {
                    let arr: [u8; 8] = raw
                        .try_into()
                        .map_err(|_| EventSourcingError::Decode(String::from("bad fact")))?;
                    Ok(i64::from_be_bytes(arr))
                }
                other => Err(EventSourcingError::UnknownFactSchema(other)),
            }
        }
    }

    impl SnapshotCodec<NumAgg> for NumCodec {
        const CURRENT_VERSION: u32 = 1;

        fn encode(&self, state: &NumAgg) -> Result<Vec<u8>, EventSourcingError> {
            Ok(state.0.to_be_bytes().to_vec())
        }

        fn decode_version(&self, version: u32, raw: &[u8]) -> Result<NumAgg, EventSourcingError> {
            match version {
                1 => {
                    let arr: [u8; 8] = raw
                        .try_into()
                        .map_err(|_| EventSourcingError::Decode(String::from("bad snap")))?;
                    Ok(NumAgg(i64::from_be_bytes(arr)))
                }
                other => Err(EventSourcingError::UnknownSnapshotSchema(other)),
            }
        }
    }

    fn commit_fact(host: &MemoryDurableHost<ManualClock>, addr: &str, stream: &str, seq: u64) {
        let req = AdmitRequest {
            address: addr.to_owned(),
            receipt_key: format!("rk:{seq}"),
            codec: String::from("bin"),
            payload: seq.to_be_bytes().to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        };
        host.admit(&req).expect("admit");
        let guard = StreamRevisionGuard::new(stream, seq - 1);
        host.complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: seq - 1,
                owner_id: String::from("w1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream.to_owned(),
                        schema_version: 1,
                        payload: 10_i64.to_be_bytes().to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            },
            &[],
            Some(&guard),
        )
        .expect("commit");
    }

    #[test]
    fn memory_durable_host_lazy_futures_perform_zero_mutations_until_polled() {
        let host = MemoryDurableHost::new(ManualClock::new(1_000));
        let req = AdmitRequest {
            address: String::from("a:1"),
            receipt_key: String::from("r:1"),
            codec: String::from("json"),
            payload: b"hello".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 4,
        };
        let sched = ScheduleSpec::one_shot("s1", "a:1", "h1", b"p".to_vec(), 2_000);

        // Construct futures via DurableHost trait and drop them without polling.
        drop(DurableHost::claim_owner(&host, "a:1", "w1", 1));
        drop(DurableHost::admit(&host, &req));
        drop(DurableHost::confirm_source_offset(&host, "tg:1", 42));
        drop(DurableHost::register_subscription(
            &host, "sub", "es:a:1", 4,
        ));
        drop(DurableHost::install_staging_checkpoint(
            &host,
            "es:a:1",
            1,
            1,
            b"snap".to_vec(),
        ));
        drop(DurableHost::upsert_schedule(&host, &sched));

        assert!(host.actor("a:1").is_none());
        assert!(host.peek_head("a:1").is_none());
        assert!(host.receipt("r:1").is_none());
        assert_eq!(host.confirmed_source_offset("tg:1"), 0);
        assert!(host.load_checkpoints("es:a:1").is_empty());
        assert!(host.list_pending_schedules().is_empty());
        assert_eq!(
            host.poll_subscription("sub", "es:a:1", 4),
            Err(DurableError::NotFound)
        );
    }

    #[test]
    fn memory_durable_host_confirm_source_offset_is_monotonic() {
        let host = MemoryDurableHost::new(ManualClock::new(1_000));
        host.confirm_source_offset("tg:bot", 45);
        assert_eq!(host.confirmed_source_offset("tg:bot"), 45);
        host.confirm_source_offset("tg:bot", 30);
        assert_eq!(host.confirmed_source_offset("tg:bot"), 45);
        host.confirm_source_offset("tg:bot", 50);
        assert_eq!(host.confirmed_source_offset("tg:bot"), 50);
    }

    #[tokio::test]
    async fn memory_durable_host_corrupt_checkpoint_fallback_fail_closed_and_msg3_gap() {
        let host = MemoryDurableHost::new(ManualClock::new(1_000));
        let addr = "num:1";
        let stream = "es:num:1";
        host.claim_owner(addr, "w1", 1).expect("claim");
        for seq in 1..=6 {
            commit_fact(&host, addr, stream, seq);
        }

        // Install & promote cp1 @ pos 3, then cp2 @ pos 5.
        let cp1 = host.install_staging_checkpoint(stream, 3, 1, 30_i64.to_be_bytes().to_vec());
        host.verify_and_promote_checkpoint(stream, cp1.generation, |_, _| Ok(()))
            .expect("promote cp1");
        let cp2 = host.install_staging_checkpoint(stream, 5, 1, 50_i64.to_be_bytes().to_vec());
        host.verify_and_promote_checkpoint(stream, cp2.generation, |_, _| Ok(()))
            .expect("promote cp2");

        let corrupt_checkpoint = |stream_id: &str, generation: u64| -> bool {
            let mut guard = host.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(stream) = guard.streams.get_mut(stream_id)
                && let Some(cp) = stream.checkpoints.get_mut(&generation)
            {
                if let Some(first) = cp.snapshot.first_mut() {
                    *first ^= 0xFF;
                } else {
                    cp.snapshot.push(0xFF);
                }
                return true;
            }
            false
        };

        // Corrupt active cp2 while cp1 + full unpruned suffix exist -> falls back to cp1!
        assert!(corrupt_checkpoint(stream, cp2.generation));
        let recovered =
            EventSourcedReplayEngine::replay(&host, stream, NumAgg(0), &NumCodec, &NumCodec)
                .await
                .expect("fallback to cp1");
        assert!(recovered.fell_back_from_corrupt_checkpoint);
        assert_eq!(recovered.used_checkpoint_pos, Some(3));
        assert_eq!(recovered.state, NumAgg(60));

        // Promote a clean cp3 @ pos 5, register lagging sub, prune 1..=5, then corrupt cp3:
        // both replay and subscription gap resync must fail closed.
        let cp3 = host.install_staging_checkpoint(stream, 5, 1, 50_i64.to_be_bytes().to_vec());
        host.verify_and_promote_checkpoint(stream, cp3.generation, |_, _| Ok(()))
            .expect("promote cp3");
        host.register_subscription("lagging", stream, 4);
        host.prune_stream_with_policy(
            stream,
            6,
            RetentionPolicy {
                audit_retain_from: None,
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 10,
            },
        )
        .expect("prune 1..=5");

        assert!(corrupt_checkpoint(stream, cp3.generation));
        let replay_err =
            EventSourcedReplayEngine::replay(&host, stream, NumAgg(0), &NumCodec, &NumCodec)
                .await
                .expect_err("pruned prefix prevents fallback to cp1/cp2");
        assert!(matches!(
            replay_err,
            EventSourcingError::CorruptCheckpointWithoutFallback { position: 5, .. }
        ));

        let gap_err = host
            .poll_subscription("lagging", stream, 4)
            .expect_err("tampered active checkpoint must fail closed on subscription gap");
        assert!(matches!(
            gap_err,
            DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
        ));
        let read_err = host
            .read_stream_after(stream, 0, 4)
            .expect_err("tampered active checkpoint must fail closed on read_stream_after gap");
        assert!(matches!(
            read_err,
            DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
        ));
    }

    #[test]
    fn memory_durable_host_bounds_superseded_checkpoints_to_latest_two() {
        let host = MemoryDurableHost::new(ManualClock::new(1_000));
        let addr = "bound:1";
        let stream = "es:bound:1";
        host.claim_owner(addr, "w1", 1).expect("claim");
        for seq in 1..=5 {
            commit_fact(&host, addr, stream, seq);
            let cp = host.install_staging_checkpoint(
                stream,
                seq,
                1,
                (i64::try_from(seq).expect("seq") * 10)
                    .to_be_bytes()
                    .to_vec(),
            );
            host.verify_and_promote_checkpoint(stream, cp.generation, |_, _| Ok(()))
                .expect("promote");
        }
        let cps = host.load_checkpoints(stream);
        assert_eq!(cps.len(), 3, "must keep 1 Active + latest 2 Superseded");
        let gens: Vec<(u64, CheckpointState)> =
            cps.into_iter().map(|c| (c.generation, c.state)).collect();
        assert_eq!(
            gens,
            vec![
                (3, CheckpointState::Superseded),
                (4, CheckpointState::Superseded),
                (5, CheckpointState::Active),
            ]
        );
    }

    #[test]
    fn sub_in_flight_tracker_respects_cap_and_contiguous_prefix() {
        let mut tracker = SubInFlightTracker::new();
        assert_eq!(tracker.available_slots(2), 2);
        assert!(tracker.is_deliverable(1));
        tracker.mark_delivered(1);
        tracker.mark_delivered(2);
        assert_eq!(tracker.available_slots(2), 0);
        assert!(!tracker.is_deliverable(1));

        // Out-of-order ack for 2 buffers without advancing acked_pos and prevents redelivery of 2.
        assert_eq!(tracker.ack(0, 2), 0);
        assert!(!tracker.is_deliverable(2));
        assert_eq!(tracker.available_slots(2), 1);

        // Acking 1 advances contiguous prefix through 2.
        assert_eq!(tracker.ack(0, 1), 2);
        assert_eq!(tracker.available_slots(2), 2);
    }

    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "end-to-end verification of durable_diagnostics and ManualReplayer::dry_run"
    )]
    async fn memory_durable_diagnostics_and_dry_run_replayer() {
        use crate::dedup::{DryRunStatus, FailureLog, ManualReplayer};
        use crate::kv::MemoryStore;

        let clock = ManualClock::new(1_000);
        let host = MemoryDurableHost::new(clock.clone());
        host.claim_owner("room:1", "w1", 1).expect("claim1");
        host.claim_owner("room:2", "w1", 1).expect("claim2");

        // Commit turn with two outbox effects + 1 stream fact on room:1.
        host.admit(&AdmitRequest {
            address: String::from("room:1"),
            receipt_key: String::from("r:1"),
            codec: String::from("json"),
            payload: b"cmd1".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit1");
        host.complete_turn(TurnCommit {
            address: String::from("room:1"),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"s1".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: String::from("es:room:1"),
                    schema_version: 1,
                    payload: b"f1".to_vec(),
                }],
                effects: vec![
                    OutboxSpec {
                        target: String::from("webhook"),
                        payload: b"e0".to_vec(),
                        idempotent: false,
                    },
                    OutboxSpec {
                        target: String::from("webhook"),
                        payload: b"e1".to_vec(),
                        idempotent: false,
                    },
                ],
            },
            receipt_ttl: None,
        })
        .expect("commit1");
        let claimed = host
            .claim_next_effect("room:1", "w1", 1)
            .expect("claim eff")
            .expect("some");
        host.mark_effect_unknown(&claimed.id, "w1", 1, "timeout")
            .expect("mark unknown");

        // Exhaust inbox on room:2.
        host.admit(&AdmitRequest {
            address: String::from("room:2"),
            receipt_key: String::from("r:2"),
            codec: String::from("json"),
            payload: b"bad".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .expect("admit2");
        host.record_turn_failure(&TurnFailure {
            address: "room:2",
            expected_seq: 1,
            owner_id: "w1",
            owner_epoch: 1,
            safe_cause: "boom",
            backoff: Duration::from_secs(1),
            max_attempts: 1,
        })
        .expect("fail");

        // Register lagging subscription and schedule.
        host.register_subscription("sub1", "es:room:1", 4);
        host.upsert_schedule(&ScheduleSpec::one_shot(
            "sched:1",
            "room:1",
            "tick",
            b"{}".to_vec(),
            5_000,
        ));

        let diag = DurableHost::durable_diagnostics(&host)
            .await
            .expect("diagnostics");
        assert_eq!(diag.actors_count, 2);
        assert_eq!(diag.pending_inbox_total, 1);
        assert_eq!(diag.pending_outbox_total, 1);
        assert_eq!(diag.unknown_effects.len(), 1);
        assert_eq!(diag.unknown_effects[0].blocked_count, 1);
        assert_eq!(
            diag.unknown_effects[0].last_error.as_deref(),
            Some("timeout")
        );
        assert_eq!(diag.exhausted_inboxes.len(), 1);
        assert_eq!(diag.exhausted_inboxes[0].address, "room:2");
        assert_eq!(diag.subscriptions.len(), 1);
        assert_eq!(diag.subscriptions[0].lag, 1);
        assert_eq!(diag.unpruned_receipts, 2);
        assert_eq!(diag.active_schedules, 1);

        // Verify ManualReplayer::dry_run does not mutate FailureLog.
        let kv = MemoryStore::new(clock.clone());
        let log = FailureLog::new(kv, clock);
        log.record(1, "s:allow", b"a".to_vec(), "err1", None)
            .await
            .expect("rec1");
        log.record(2, "s:deny", b"bb".to_vec(), "err2", None)
            .await
            .expect("rec2");
        let dry = ManualReplayer::dry_run(&log, 16, |rec| rec.scope_key.contains("allow"))
            .await
            .expect("dry_run");
        assert_eq!(dry.would_replay.len(), 1);
        assert_eq!(dry.would_replay[0].id, 1);
        assert_eq!(dry.would_replay[0].status, DryRunStatus::WouldReplay);
        assert_eq!(dry.unauthorized.len(), 1);
        assert_eq!(dry.unauthorized[0].id, 2);
        assert_eq!(dry.unauthorized[0].status, DryRunStatus::Unauthorized);
        assert_eq!(log.list_all(16).await.expect("still intact").len(), 2);
    }
}
