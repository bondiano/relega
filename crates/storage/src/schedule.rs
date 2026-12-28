//! Portable durable schedule contracts, missed-run policies, and deterministic
//! occurrence advancement math driven by [`crate::Clock`].

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use serde::{Deserialize, Serialize};

use crate::clock::{Clock, SystemClock};
use crate::kv::{BackendErrorKind, CasExpected, CasOutcome, KeyValueStore, StorageError};

/// Codec tag written into `durable_inbox.codec` when a durable host atomically
/// admits a due schedule occurrence, preserving `handler_name` and schedule identity
/// for fresh processes.
pub const SCHEDULE_INBOX_CODEC: &str = "relega.schedule.v1";

/// Serializable inbox envelope written when a durable host atomically admits a due schedule.
///
/// Allows a fresh worker process reading `durable_inbox` to route the admitted
/// command to the exact registered `handler_name` without side-channel metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledCommandEnvelope {
    /// Originating schedule ID.
    pub schedule_id: String,
    /// Schedule replacement generation at admission time.
    pub generation: u64,
    /// Monotonic occurrence number within `generation`.
    pub occurrence_seq: u64,
    /// Globally stable occurrence/receipt key.
    pub occurrence_id: String,
    /// Registered handler name that must execute this command.
    pub handler_name: String,
    /// Inner application codec label.
    pub inner_codec: String,
    /// Original serialized handler payload bytes.
    pub payload: Vec<u8>,
    /// Nominal timestamp this occurrence represents.
    pub scheduled_for_ms: u64,
}

impl ScheduledCommandEnvelope {
    /// Wrap a [`DueOccurrence`] for durable inbox persistence.
    pub fn from_occurrence(occ: &DueOccurrence) -> Self {
        Self {
            schedule_id: occ.schedule_id.clone(),
            generation: occ.generation,
            occurrence_seq: occ.occurrence_seq,
            occurrence_id: occ.occurrence_id.clone(),
            handler_name: occ.handler_name.clone(),
            inner_codec: occ.codec.clone(),
            payload: occ.payload.clone(),
            scheduled_for_ms: occ.scheduled_for_ms,
        }
    }

    /// Encode into JSON bytes for `durable_inbox.payload`.
    pub fn encode_bytes(&self) -> Result<Vec<u8>, StorageError> {
        serde_json::to_vec(self)
            .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))
    }

    /// Decode from `durable_inbox.payload`.
    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, StorageError> {
        serde_json::from_slice(bytes)
            .map_err(|e| StorageError::backend(BackendErrorKind::Corruption, e.to_string()))
    }
}

/// Outcome of one atomic due-schedule admission sweep across all addresses.
///
/// Reports admitted occurrences and addresses deferred due to `InboxFull`
/// independently so one saturated address never starves unrelated addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdmitDueReport {
    /// Occurrences atomically admitted into `durable_inbox` + `durable_receipts`.
    pub admitted: Vec<DueOccurrence>,
    /// Schedule IDs deferred without advancing because their target address inbox was full.
    pub deferred_full: Vec<String>,
}

/// One-shot vs periodic schedule cadence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Recurrence {
    /// Execute once when `now_ms >= due_at_ms`.
    OneShot,
    /// Repeat on a positive millisecond cadence.
    Every {
        /// Positive interval in milliseconds (`>= 1`).
        interval_ms: u64,
    },
}

/// Policy applied when a one-shot job wakes up after its scheduled `due_at_ms`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LatePolicy {
    /// Fire overdue jobs immediately (default).
    #[default]
    FireImmediately,
    /// Expire without firing if `now_ms > due_at_ms + max_lateness_ms`.
    ExpireAfter {
        /// Maximum acceptable delay beyond `due_at_ms`.
        max_lateness_ms: u64,
    },
}

/// Policy applied when a recurring job recovers after one or more missed intervals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MissedRunPolicy {
    /// Fire once for the current tick and skip missed intermediate intervals (zero burst; default).
    #[default]
    Skip,
    /// Emit one coalesced catch-up occurrence representing the missed window, then resume on grid.
    CoalesceOne,
    /// Replay missed occurrences sequentially within strict per-tick and total caps (zero unbounded burst).
    CatchUpBounded {
        /// Maximum occurrences admitted in a single scheduler tick.
        max_per_tick: u32,
        /// Maximum missed occurrences ever caught up across one outage window.
        max_total: u32,
    },
    /// Fixed-delay cadence: emit one occurrence now and schedule the next at `now_ms + interval_ms`.
    ShiftFromCompletion,
}

/// Specification used to create or atomically replace a schedule by `schedule_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleSpec {
    /// Stable application schedule identifier (replacing by ID increments `generation`).
    pub schedule_id: String,
    /// Target entity/actor address receiving the admitted command.
    pub target_address: String,
    /// Registered background or workflow handler name.
    pub handler_name: String,
    /// Codec label for `payload` (for example `"json-v1"` or `"rlcb-v1"`).
    pub codec: String,
    /// Opaque serialized handler data preserved even if `handler_name` is unknown in a deploy.
    pub payload: Vec<u8>,
    /// First millisecond timestamp at which this schedule becomes due.
    pub due_at_ms: u64,
    /// One-shot or recurring cadence.
    pub recurrence: Recurrence,
    /// Overdue policy for one-shot schedules.
    pub late_policy: LatePolicy,
    /// Missed-interval policy for recurring schedules.
    pub missed_policy: MissedRunPolicy,
    /// Inbox capacity enforced when atomically admitting due occurrences into `durable_inbox`.
    pub inbox_capacity: usize,
}

impl ScheduleSpec {
    /// Construct a one-shot schedule due at `due_at_ms` with safe defaults.
    pub fn one_shot(
        schedule_id: impl Into<String>,
        target_address: impl Into<String>,
        handler_name: impl Into<String>,
        payload: Vec<u8>,
        due_at_ms: u64,
    ) -> Self {
        Self {
            schedule_id: schedule_id.into(),
            target_address: target_address.into(),
            handler_name: handler_name.into(),
            codec: String::from("schedule-v1"),
            payload,
            due_at_ms,
            recurrence: Recurrence::OneShot,
            late_policy: LatePolicy::FireImmediately,
            missed_policy: MissedRunPolicy::Skip,
            inbox_capacity: 64,
        }
    }

    /// Construct a recurring schedule starting at `first_due_ms` with `interval_ms`.
    pub fn recurring(
        schedule_id: impl Into<String>,
        target_address: impl Into<String>,
        handler_name: impl Into<String>,
        payload: Vec<u8>,
        first_due_ms: u64,
        interval_ms: u64,
    ) -> Self {
        Self {
            schedule_id: schedule_id.into(),
            target_address: target_address.into(),
            handler_name: handler_name.into(),
            codec: String::from("schedule-v1"),
            payload,
            due_at_ms: first_due_ms,
            recurrence: Recurrence::Every {
                interval_ms: interval_ms.max(1),
            },
            late_policy: LatePolicy::FireImmediately,
            missed_policy: MissedRunPolicy::Skip,
            inbox_capacity: 64,
        }
    }

    /// Override the one-shot late-firing policy.
    #[must_use]
    pub const fn with_late_policy(mut self, policy: LatePolicy) -> Self {
        self.late_policy = policy;
        self
    }

    /// Override the recurring missed-run policy.
    #[must_use]
    pub const fn with_missed_policy(mut self, policy: MissedRunPolicy) -> Self {
        self.missed_policy = policy;
        self
    }

    /// Override the inbox capacity enforced during atomic durable schedule admission.
    #[must_use]
    pub const fn with_inbox_capacity(mut self, capacity: usize) -> Self {
        self.inbox_capacity = capacity;
        self
    }
}

/// Atomic timer mutation applied inside Transaction 2 (`complete_turn_with_schedules`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScheduleOp {
    /// Insert a new schedule or replace an existing schedule (bumping `generation`).
    Upsert(ScheduleSpec),
    /// Cancel an active schedule so no pending or future occurrence fires.
    Cancel {
        /// Identifier of the schedule to cancel.
        schedule_id: String,
    },
}

/// Persisted timer record stored by schedule and durable-host backends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRecord {
    /// Stable schedule identifier.
    pub schedule_id: String,
    /// Strictly monotonic replacement generation (`>= 1`); blocks stale timers after replace.
    pub generation: u64,
    /// Monotonic occurrence counter within `generation` (`0` before first firing).
    pub occurrence_seq: u64,
    /// Target actor/entity address.
    pub target_address: String,
    /// Registered handler name.
    pub handler_name: String,
    /// Input codec label.
    pub codec: String,
    /// Opaque persisted payload bytes (retained across unknown-handler deploys).
    pub payload: Vec<u8>,
    /// Next millisecond timestamp at which this schedule becomes due.
    pub next_run_ms: u64,
    /// Cadence (`OneShot` or `Every`).
    pub recurrence: Recurrence,
    /// Overdue policy for one-shot schedules.
    pub late_policy: LatePolicy,
    /// Missed-interval policy for recurring schedules.
    pub missed_policy: MissedRunPolicy,
    /// Inbox capacity enforced during atomic durable schedule admission.
    pub inbox_capacity: usize,
    /// `true` while pending/repeating; `false` once completed, expired, or cancelled.
    pub active: bool,
    /// `true` when skipped by a deployment that did not know `handler_name` (data kept intact).
    pub unknown_handler_preserved: bool,
}

/// One materialized occurrence emitted by claiming or atomically admitting a due schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DueOccurrence {
    /// Parent schedule ID.
    pub schedule_id: String,
    /// Schedule replacement generation at firing time.
    pub generation: u64,
    /// Monotonic occurrence number within `generation`.
    pub occurrence_seq: u64,
    /// Globally stable receipt/deduplication identifier for this exact occurrence.
    pub occurrence_id: String,
    /// Target entity/actor address.
    pub target_address: String,
    /// Registered handler name.
    pub handler_name: String,
    /// Codec label.
    pub codec: String,
    /// Serialized payload bytes.
    pub payload: Vec<u8>,
    /// Nominal timestamp this occurrence represents.
    pub scheduled_for_ms: u64,
    /// Assigned durable inbox `seq` when admitted atomically (`None` for KV claim mode).
    pub admitted_seq: Option<u64>,
}

/// Deterministic receipt key for one schedule occurrence (`sched:<id>:gen:<gen>:occ:<seq>`).
pub fn format_occurrence_id(schedule_id: &str, generation: u64, occurrence_seq: u64) -> String {
    format!("sched:{schedule_id}:gen:{generation}:occ:{occurrence_seq}")
}

/// Result of advancing a due [`ScheduleRecord`] at `now_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvancePlan {
    /// Zero, one, or bounded-multiple occurrences due for this tick.
    pub occurrences: Vec<DueOccurrence>,
    /// Next `occurrence_seq` persisted on the schedule row.
    pub next_occurrence_seq: u64,
    /// Next `next_run_ms` persisted on the schedule row.
    pub next_run_ms: u64,
    /// Whether the schedule remains active after this tick.
    pub next_active: bool,
    /// `true` if a one-shot schedule expired under [`LatePolicy::ExpireAfter`].
    pub expired: bool,
}

/// Pure deterministic advancement logic shared by in-memory, SQLite, and PostgreSQL schedulers.
pub fn compute_advance_plan(rec: &ScheduleRecord, now_ms: u64) -> Option<AdvancePlan> {
    if !rec.active || now_ms < rec.next_run_ms {
        return None;
    }
    match rec.recurrence {
        Recurrence::OneShot => Some(compute_one_shot_advance(rec, now_ms)),
        Recurrence::Every { interval_ms } => {
            Some(compute_recurring_advance(rec, now_ms, interval_ms))
        }
    }
}

fn compute_one_shot_advance(rec: &ScheduleRecord, now_ms: u64) -> AdvancePlan {
    if let LatePolicy::ExpireAfter { max_lateness_ms } = rec.late_policy
        && now_ms > rec.next_run_ms.saturating_add(max_lateness_ms)
    {
        return AdvancePlan {
            occurrences: Vec::new(),
            next_occurrence_seq: rec.occurrence_seq,
            next_run_ms: rec.next_run_ms,
            next_active: false,
            expired: true,
        };
    }
    let next_occ = rec.occurrence_seq.saturating_add(1);
    AdvancePlan {
        occurrences: vec![build_occurrence(rec, next_occ, rec.next_run_ms)],
        next_occurrence_seq: next_occ,
        next_run_ms: rec.next_run_ms,
        next_active: false,
        expired: false,
    }
}

fn compute_recurring_advance(rec: &ScheduleRecord, now_ms: u64, interval_ms: u64) -> AdvancePlan {
    let interval = interval_ms.max(1);
    let elapsed = now_ms - rec.next_run_ms;
    let missed_steps = elapsed / interval;
    let total_due = missed_steps.saturating_add(1);

    match rec.missed_policy {
        MissedRunPolicy::Skip => {
            let latest_grid = rec
                .next_run_ms
                .saturating_add(missed_steps.saturating_mul(interval));
            let next_run = latest_grid.saturating_add(interval);
            let next_occ = rec.occurrence_seq.saturating_add(1);
            AdvancePlan {
                occurrences: vec![build_occurrence(rec, next_occ, latest_grid)],
                next_occurrence_seq: next_occ,
                next_run_ms: next_run,
                next_active: true,
                expired: false,
            }
        }
        MissedRunPolicy::CoalesceOne => {
            let next_run = rec
                .next_run_ms
                .saturating_add(total_due.saturating_mul(interval));
            let next_occ = rec.occurrence_seq.saturating_add(1);
            AdvancePlan {
                occurrences: vec![build_occurrence(rec, next_occ, rec.next_run_ms)],
                next_occurrence_seq: next_occ,
                next_run_ms: next_run,
                next_active: true,
                expired: false,
            }
        }
        MissedRunPolicy::CatchUpBounded {
            max_per_tick,
            max_total,
        } => {
            let cap_tick = u64::from(max_per_tick.max(1));
            let cap_total = u64::from(max_total.max(1));
            let (start_ms, remaining_due) = if total_due > cap_total {
                let dropped = total_due - cap_total;
                (
                    rec.next_run_ms
                        .saturating_add(dropped.saturating_mul(interval)),
                    cap_total,
                )
            } else {
                (rec.next_run_ms, total_due)
            };
            let emit_count = remaining_due.min(cap_tick);
            let mut occurrences = Vec::with_capacity(usize::try_from(emit_count).unwrap_or(1));
            let mut occ = rec.occurrence_seq;
            for step in 0..emit_count {
                occ = occ.saturating_add(1);
                let scheduled_for = start_ms.saturating_add(step.saturating_mul(interval));
                occurrences.push(build_occurrence(rec, occ, scheduled_for));
            }
            let next_run = start_ms.saturating_add(emit_count.saturating_mul(interval));
            AdvancePlan {
                occurrences,
                next_occurrence_seq: occ,
                next_run_ms: next_run,
                next_active: true,
                expired: false,
            }
        }
        MissedRunPolicy::ShiftFromCompletion => {
            let next_occ = rec.occurrence_seq.saturating_add(1);
            AdvancePlan {
                occurrences: vec![build_occurrence(rec, next_occ, now_ms)],
                next_occurrence_seq: next_occ,
                next_run_ms: now_ms.saturating_add(interval),
                next_active: true,
                expired: false,
            }
        }
    }
}

fn build_occurrence(
    rec: &ScheduleRecord,
    occurrence_seq: u64,
    scheduled_for_ms: u64,
) -> DueOccurrence {
    DueOccurrence {
        schedule_id: rec.schedule_id.clone(),
        generation: rec.generation,
        occurrence_seq,
        occurrence_id: format_occurrence_id(&rec.schedule_id, rec.generation, occurrence_seq),
        target_address: rec.target_address.clone(),
        handler_name: rec.handler_name.clone(),
        codec: rec.codec.clone(),
        payload: rec.payload.clone(),
        scheduled_for_ms,
        admitted_seq: None,
    }
}

/// Encode [`MissedRunPolicy`] into a compact stable string for SQLite persistence.
pub fn encode_missed_policy(policy: MissedRunPolicy) -> String {
    match policy {
        MissedRunPolicy::Skip => String::from("skip"),
        MissedRunPolicy::CoalesceOne => String::from("coalesce_one"),
        MissedRunPolicy::CatchUpBounded {
            max_per_tick,
            max_total,
        } => format!("catch_up:{max_per_tick}:{max_total}"),
        MissedRunPolicy::ShiftFromCompletion => String::from("shift"),
    }
}

/// Decode a persisted [`MissedRunPolicy`] string from SQLite, failing closed on corruption.
pub fn decode_missed_policy(raw: &str) -> Result<MissedRunPolicy, StorageError> {
    match raw {
        "skip" => Ok(MissedRunPolicy::Skip),
        "coalesce_one" => Ok(MissedRunPolicy::CoalesceOne),
        "shift" => Ok(MissedRunPolicy::ShiftFromCompletion),
        other => {
            if let Some(rest) = other.strip_prefix("catch_up:")
                && let Some((a, b)) = rest.split_once(':')
                && let (Ok(max_per_tick), Ok(max_total)) = (a.parse::<u32>(), b.parse::<u32>())
            {
                return Ok(MissedRunPolicy::CatchUpBounded {
                    max_per_tick,
                    max_total,
                });
            }
            Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("corrupt missed_policy value: {raw:?}"),
            ))
        }
    }
}

const KV_SCHEDULE_PREFIX: &str = "sched:job:";
const KV_SCHEDULE_MAX_CAS_RETRIES: usize = 64;

/// CAS-backed schedule store implemented purely over [`KeyValueStore`].
///
/// Works uniformly across `MemoryStore`, `SqliteStore`, `PostgresKvStore`, and
/// `RedisKvStore` (both ordered and unordered `scan`), enabling multi-scheduler CAS
/// competition without requiring SQL-only tables.
#[derive(Clone, Debug)]
pub struct KvScheduleStore<B, C = SystemClock> {
    store: B,
    clock: C,
}

impl<B> KvScheduleStore<B, SystemClock> {
    /// Wrap `store` using the system wall clock.
    pub const fn new(store: B) -> Self {
        Self {
            store,
            clock: SystemClock,
        }
    }
}

impl<B, C> KvScheduleStore<B, C> {
    /// Wrap `store` driven by `clock`.
    pub const fn with_clock(store: B, clock: C) -> Self {
        Self { store, clock }
    }

    /// Borrow the underlying [`KeyValueStore`].
    pub const fn store(&self) -> &B {
        &self.store
    }

    /// Borrow the clock.
    pub const fn clock(&self) -> &C {
        &self.clock
    }
}

impl<B, C> KvScheduleStore<B, C>
where
    B: KeyValueStore,
    C: Clock,
{
    /// Current clock time in milliseconds.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    fn key_for(job_id: &str) -> String {
        format!("{KV_SCHEDULE_PREFIX}{job_id}")
    }

    /// Insert or atomically replace a schedule by ID, incrementing `generation`.
    pub async fn upsert_schedule(
        &self,
        spec: &ScheduleSpec,
    ) -> Result<ScheduleRecord, StorageError> {
        let key = Self::key_for(&spec.schedule_id);
        for _ in 0..KV_SCHEDULE_MAX_CAS_RETRIES {
            let current = self.store.get_versioned(&key).await?;
            let (expected, next_gen) = match current {
                Some(stored) => {
                    let prev: ScheduleRecord =
                        serde_json::from_slice(&stored.value).map_err(|e| {
                            StorageError::backend(BackendErrorKind::Corruption, e.to_string())
                        })?;
                    (
                        CasExpected::Version(stored.version),
                        prev.generation.saturating_add(1),
                    )
                }
                None => (CasExpected::Absent, 1),
            };
            let record = ScheduleRecord {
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
            };
            let encoded = serde_json::to_vec(&record)
                .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))?;
            match self
                .store
                .compare_and_set(&key, expected, &encoded, None)
                .await?
            {
                CasOutcome::Applied(_) => return Ok(record),
                CasOutcome::Conflict(_) => {}
            }
        }
        Err(StorageError::backend(
            BackendErrorKind::Busy,
            "schedule upsert CAS contention limit exceeded",
        ))
    }

    /// Cancel an active schedule by ID; returns `true` if it was active.
    pub async fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, StorageError> {
        let key = Self::key_for(schedule_id);
        for _ in 0..KV_SCHEDULE_MAX_CAS_RETRIES {
            let Some(stored) = self.store.get_versioned(&key).await? else {
                return Ok(false);
            };
            let mut rec: ScheduleRecord = serde_json::from_slice(&stored.value)
                .map_err(|e| StorageError::backend(BackendErrorKind::Corruption, e.to_string()))?;
            if !rec.active {
                return Ok(false);
            }
            rec.active = false;
            let encoded = serde_json::to_vec(&rec)
                .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))?;
            match self
                .store
                .compare_and_set(&key, CasExpected::Version(stored.version), &encoded, None)
                .await?
            {
                CasOutcome::Applied(_) => return Ok(true),
                CasOutcome::Conflict(_) => {}
            }
        }
        Err(StorageError::backend(
            BackendErrorKind::Busy,
            "schedule cancel CAS contention limit exceeded",
        ))
    }

    /// Inspect a single persisted schedule record by ID.
    pub async fn schedule(
        &self,
        schedule_id: &str,
    ) -> Result<Option<ScheduleRecord>, StorageError> {
        let key = Self::key_for(schedule_id);
        let Some(bytes) = self.store.get(&key).await? else {
            return Ok(None);
        };
        let rec = serde_json::from_slice(&bytes)
            .map_err(|e| StorageError::backend(BackendErrorKind::Corruption, e.to_string()))?;
        Ok(Some(rec))
    }

    /// List all currently active schedules ordered by `(next_run_ms, schedule_id)`.
    ///
    /// Deduplicates records by `schedule_id` so unordered cursor scans (such as
    /// Redis/Valkey `SCAN` during live hash-table rehashes) never emit duplicates.
    pub async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, StorageError> {
        let entries = self.store.scan_all(KV_SCHEDULE_PREFIX, 64).await?;
        let mut by_id: BTreeMap<String, ScheduleRecord> = BTreeMap::new();
        for (_k, bytes) in entries {
            let rec: ScheduleRecord = serde_json::from_slice(&bytes)
                .map_err(|e| StorageError::backend(BackendErrorKind::Corruption, e.to_string()))?;
            match by_id.entry(rec.schedule_id.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(rec);
                }
                Entry::Occupied(mut slot) => {
                    let cur = slot.get();
                    let newer = rec.generation > cur.generation
                        || (rec.generation == cur.generation
                            && (rec.occurrence_seq > cur.occurrence_seq
                                || (rec.occurrence_seq == cur.occurrence_seq && !rec.active)));
                    if newer {
                        slot.insert(rec);
                    }
                }
            }
        }
        let mut records: Vec<ScheduleRecord> =
            by_id.into_values().filter(|rec| rec.active).collect();
        records.sort_by(|a, b| {
            a.next_run_ms
                .cmp(&b.next_run_ms)
                .then_with(|| a.schedule_id.cmp(&b.schedule_id))
        });
        Ok(records)
    }

    /// Atomically CAS-claim one due schedule for `(job_id, expected_generation, expected_next_run_ms)`.
    ///
    /// Unknown handlers are preserved intact (`unknown_handler_preserved = true`) without claiming.
    /// Contending schedulers observe `CasOutcome::Conflict` and cleanly return an empty `Vec`.
    pub async fn claim_due(
        &self,
        job_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
        known_handlers: &BTreeSet<String>,
    ) -> Result<Vec<DueOccurrence>, StorageError> {
        let now = self.clock.now_ms();
        let key = Self::key_for(job_id);
        let Some(stored) = self.store.get_versioned(&key).await? else {
            return Ok(Vec::new());
        };
        let mut rec: ScheduleRecord = serde_json::from_slice(&stored.value)
            .map_err(|e| StorageError::backend(BackendErrorKind::Corruption, e.to_string()))?;
        if !rec.active
            || rec.generation != expected_generation
            || rec.next_run_ms != expected_next_run_ms
            || now < rec.next_run_ms
        {
            return Ok(Vec::new());
        }
        if !known_handlers.contains(&rec.handler_name) {
            if !rec.unknown_handler_preserved {
                rec.unknown_handler_preserved = true;
                let encoded = serde_json::to_vec(&rec)
                    .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))?;
                let _ = self
                    .store
                    .compare_and_set(&key, CasExpected::Version(stored.version), &encoded, None)
                    .await?;
            }
            return Ok(Vec::new());
        }
        let Some(plan) = compute_advance_plan(&rec, now) else {
            return Ok(Vec::new());
        };
        rec.occurrence_seq = plan.next_occurrence_seq;
        rec.next_run_ms = plan.next_run_ms;
        rec.active = plan.next_active;
        rec.unknown_handler_preserved = false;
        let encoded = serde_json::to_vec(&rec)
            .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))?;
        match self
            .store
            .compare_and_set(&key, CasExpected::Version(stored.version), &encoded, None)
            .await?
        {
            CasOutcome::Applied(_) => Ok(plan.occurrences),
            CasOutcome::Conflict(_) => Ok(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::time::Duration;

    use super::*;
    use crate::clock::ManualClock;
    use crate::kv::{MemoryStore, ScanPage, StoredValue, Version};

    /// Wraps `MemoryStore` and intentionally repeats entries across scan pages,
    /// simulating an unordered Redis/Valkey `SCAN` mid-rehash.
    #[derive(Clone)]
    struct DuplicatingScanStore {
        inner: MemoryStore<ManualClock>,
    }

    impl KeyValueStore for DuplicatingScanStore {
        fn get(
            &self,
            key: &str,
        ) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
            self.inner.get(key)
        }

        fn get_versioned(
            &self,
            key: &str,
        ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> + Send {
            self.inner.get_versioned(key)
        }

        fn set(
            &self,
            key: &str,
            value: &[u8],
            ttl: Option<Duration>,
        ) -> impl Future<Output = Result<Version, StorageError>> + Send {
            self.inner.set(key, value, ttl)
        }

        fn delete(&self, key: &str) -> impl Future<Output = Result<bool, StorageError>> + Send {
            self.inner.delete(key)
        }

        fn compare_and_delete(
            &self,
            key: &str,
            expected: Version,
        ) -> impl Future<Output = Result<bool, StorageError>> + Send {
            self.inner.compare_and_delete(key, expected)
        }

        fn compare_and_set(
            &self,
            key: &str,
            expected: CasExpected,
            next: &[u8],
            ttl: Option<Duration>,
        ) -> impl Future<Output = Result<CasOutcome, StorageError>> + Send {
            self.inner.compare_and_set(key, expected, next, ttl)
        }

        fn scan(
            &self,
            prefix: &str,
            cursor: Option<&str>,
            limit: usize,
        ) -> impl Future<Output = Result<ScanPage, StorageError>> + Send {
            let prefix = prefix.to_owned();
            let cursor = cursor.map(str::to_owned);
            async move {
                let all = self.inner.scan_all(&prefix, limit.max(1)).await?;
                match cursor.as_deref() {
                    None => Ok(ScanPage {
                        entries: all,
                        next_cursor: Some(String::from("rehash-page-2")),
                    }),
                    Some(_) => Ok(ScanPage {
                        entries: all.into_iter().rev().collect(),
                        next_cursor: None,
                    }),
                }
            }
        }
    }

    #[tokio::test]
    async fn list_pending_schedules_deduplicates_rehashed_scan_entries() {
        let clock = ManualClock::new(1_000);
        let store = DuplicatingScanStore {
            inner: MemoryStore::new(clock.clone()),
        };
        let sched = KvScheduleStore::with_clock(store, clock);

        sched
            .upsert_schedule(&ScheduleSpec::one_shot(
                "job-b",
                "a",
                "h",
                b"b".to_vec(),
                3_000,
            ))
            .await
            .expect("upsert b");
        sched
            .upsert_schedule(&ScheduleSpec::one_shot(
                "job-a",
                "a",
                "h",
                b"a".to_vec(),
                2_000,
            ))
            .await
            .expect("upsert a");

        let pending = sched.list_pending_schedules().await.expect("list pending");
        let ids: Vec<&str> = pending.iter().map(|r| r.schedule_id.as_str()).collect();
        assert_eq!(ids, vec!["job-a", "job-b"]);
    }
}
