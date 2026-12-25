//! Durable two-transaction turn contracts (`S7`), reliable outbox delivery (`MSG2`),
//! and resumable event publication/subscriptions (`MSG3`), plus an in-memory reference host.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::clock::{Clock, SystemClock};
use crate::kv::StorageError;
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

/// Lifecycle state of one persisted outbox effect (`MSG2`, `S7`).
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

/// Persisted actor snapshot and metadata (`S7` `Actor` record).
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

/// Persisted inbox entry waiting for turn execution (`S7` `Inbox` record).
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

/// Terminal or pending receipt record (`S7` `Receipt` record).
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

/// Committed fact appended to a durable stream during Transaction 2 (`MSG3`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactSpec {
    /// Target stream identifier.
    pub stream_id: String,
    /// Fact schema version.
    pub schema_version: u32,
    /// Serialized fact payload.
    pub payload: Vec<u8>,
}

/// One ordered committed fact stored in a [`MSG3`](relega_core::messaging::Operation::Publish) stream.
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

/// Snapshot checkpoint paired with a compaction gap for subscriber resynchronization (`AC-MSG3.4`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamCheckpoint {
    /// Stream position covered by `snapshot`. Subscriber resumes from `position + 1`.
    pub position: u64,
    /// Schema version of `snapshot`.
    pub schema_version: u32,
    /// Compatible serialized snapshot bytes.
    pub snapshot: Vec<u8>,
}

/// Result of polling a durable subscription (`MSG3`).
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
        /// Optional unique domain operation key guarded atomically inside this commit (`AC-S7.2`).
        operation_key: Option<(String, Vec<u8>)>,
        /// Committed domain facts appended to `MSG3` streams.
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

/// Operator reconciliation action for an `Unknown` outbound effect (`AC-MSG2.3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileAction {
    /// External receiver confirmed the send landed -> mark `Delivered`.
    ConfirmDelivered,
    /// Operator verified absence at receiver -> reset to `Pending` for explicit resend.
    RequeuePending,
    /// Mark permanently failed so dependent sends can proceed or be handled explicitly.
    MarkFailed,
}

/// Errors returned by durable host operations (`S7`, `MSG2`, `MSG3`).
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
}

/// Deterministic in-memory reference implementation of the `S7`/`MSG2`/`MSG3`
/// durable host contract (for memory-vs-disk comparison in `AC-MSG2.1`).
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
}

struct MemSubscription {
    acked_pos: u64,
    max_in_flight: usize,
    delivered_in_flight: BTreeSet<u64>,
    buffered_acks: BTreeSet<u64>,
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

    /// Claim or advance write authority for `address`.
    pub fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<(), DurableError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match guard.actors.get_mut(address) {
            Some(actor) => {
                if epoch <= actor.owner_epoch {
                    return Err(DurableError::StaleOwner);
                }
                owner_id.clone_into(&mut actor.owner_id);
                actor.owner_epoch = epoch;
            }
            None => {
                guard.actors.insert(
                    address.to_owned(),
                    DurableActor {
                        address: address.to_owned(),
                        schema_version: 0,
                        revision: 0,
                        owner_id: owner_id.to_owned(),
                        owner_epoch: epoch,
                        snapshot: Vec::new(),
                        completed_seq: 0,
                    },
                );
            }
        }
        Ok(())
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
    /// timer/schedule mutations (`MSG5`).
    pub fn complete_turn_with_schedules(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
    ) -> Result<AckStatus, DurableError> {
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

    /// Insert or replace a schedule by ID, incrementing its generation (`S4`, `MSG5`).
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

    /// Baseline `S4` CAS claim on the in-memory host, returning all due occurrences for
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

    /// Atomically admit due occurrences per schedule into the in-memory inbox + advance
    /// schedules (`MSG5`).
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

    /// Inspect confirmed source offset for a source stream.
    pub fn confirm_source_offset(&self, stream: &str, offset: i64) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.source_offsets.insert(stream.to_owned(), offset);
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

    /// Register or fetch a subscription (`MSG3`).
    pub fn register_subscription(&self, sub_id: &str, stream_id: &str, max_in_flight: usize) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .subscriptions
            .entry((sub_id.to_owned(), stream_id.to_owned()))
            .or_insert_with(|| MemSubscription {
                acked_pos: 0,
                max_in_flight: max_in_flight.max(1),
                delivered_in_flight: BTreeSet::new(),
                buffered_acks: BTreeSet::new(),
            });
    }

    /// Poll next events for a subscription or report an explicit compaction gap (`MSG3`).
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
        let in_flight_avail = sub
            .max_in_flight
            .saturating_sub(sub.delivered_in_flight.len());
        if in_flight_avail == 0 {
            return Err(DurableError::InFlightLimit);
        }
        let Some(stream) = guard.streams.get(stream_id) else {
            return Ok(SubscriptionPoll::Events(Vec::new()));
        };
        if stream.earliest_pos > 0 && expected_next < stream.earliest_pos {
            return Ok(SubscriptionPoll::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available: stream.earliest_pos,
                    latest_position: stream.latest_pos,
                },
                checkpoint: stream.checkpoint.clone(),
            });
        }
        let cap = limit.max(1).min(in_flight_avail);
        let events: Vec<StreamEvent> = stream
            .events
            .iter()
            .filter(|ev| {
                ev.position >= expected_next && !sub.delivered_in_flight.contains(&ev.position)
            })
            .take(cap)
            .cloned()
            .collect();
        let sub_mut = guard
            .subscriptions
            .get_mut(&key)
            .expect("subscription exists");
        for ev in &events {
            sub_mut.delivered_in_flight.insert(ev.position);
        }
        Ok(SubscriptionPoll::Events(events))
    }

    /// Acknowledge processed stream position, advancing cursor strictly along the
    /// contiguous prefix (`AC-MSG3.3`).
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
        if position <= sub.acked_pos {
            return Ok(sub.acked_pos);
        }
        sub.delivered_in_flight.remove(&position);
        sub.buffered_acks.insert(position);
        while sub.buffered_acks.remove(&(sub.acked_pos + 1)) {
            sub.acked_pos += 1;
        }
        Ok(sub.acked_pos)
    }

    /// Compact history older than `retain_from_pos` with a verified checkpoint (`AC-MSG3.4`).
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
        sub.delivered_in_flight.clear();
        sub.buffered_acks.clear();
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
            return Ok(SubscriptionPoll::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available: stream.earliest_pos,
                    latest_position: stream.latest_pos,
                },
                checkpoint: stream.checkpoint.clone(),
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
