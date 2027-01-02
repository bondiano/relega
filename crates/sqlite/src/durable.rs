//! Single-process SQLite durable turn host supporting two-transaction turns,
//! reliable fenced outbox delivery, resumable event subscriptions, durable
//! schedules, and crash-safe two-phase stream compaction.
//!
//! Uses a single file-backed SQLite database in `WAL` mode with verified
//! `PRAGMA synchronous = FULL` so both transactions (`Admission` and
//! `Completion`) and pre-send `Effect claim` writes survive hard process crashes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::process::abort;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
pub use relega_storage::TurnFailure;
use relega_storage::{
    AdmitDueReport, AdmitOutcome, AdmitRequest, BackendErrorKind, CheckpointState, Clock,
    CompactionReport, DURABLE_SNAPSHOT_FORMAT_VERSION, DueOccurrence, DurableActor,
    DurableDiagnostics, DurableEffectId, DurableError, DurableHost, DurableHostSnapshot,
    DurableImportReport, DurableReceipt, DurableReceiptSnapshot, DurableStreamSnapshot,
    DurableSubscriptionSnapshot, EffectStatus, ExhaustedInboxInfo, InboxEntry, LatePolicy,
    OutboxRecord, PruneBoundaryPlan, ReconcileAction, Recurrence, ReplaySnapshot, RetentionPolicy,
    SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord, ScheduleSpec, ScheduledCommandEnvelope,
    SnapshotReceiptStatus, StorageError, StreamCheckpoint, StreamEvent, StreamRevisionGuard,
    SubInFlightTracker, SubscriberRetentionMode, SubscriptionLagInfo, SubscriptionPoll,
    SystemClock, TurnCommit, TurnCommitKind, UnknownEffectInfo, VerifiedCheckpoint,
    compute_advance_plan, compute_prune_boundary, decode_missed_policy, encode_missed_policy,
    validate_checkpoint_promotion, validate_stream_guard_facts,
};
use rusqlite::{
    Connection, Error as SqlError, OptionalExtension, Result as SqlResult, Row,
    TransactionBehavior, params, types::Type as SqlType,
};

use crate::kv::{configure_connection, map_sqlite_err};

/// Disposition returned by a transactional write helper so group-commit batches
/// know whether to commit or roll back the per-operation `SAVEPOINT`.
pub(crate) enum BatchOpOutcome<T> {
    /// Keep savepoint mutations and deliver `result` to the caller once the outer transaction commits.
    Commit(Result<T, DurableError>),
    /// Roll back this savepoint and return the error without affecting sibling operations in the batch.
    Rollback(DurableError),
}

struct ReceiptRow {
    address: String,
    payload_bytes: Vec<u8>,
    seq: i64,
    status_str: String,
    cached_outcome: Option<Vec<u8>>,
}

struct StreamMetaRow {
    earliest: i64,
    latest: i64,
    cp_pos: Option<i64>,
    cp_schema: Option<u32>,
    cp_snap: Option<Vec<u8>>,
}

/// Deterministic crash-injection points for OS child-process crash-matrix verification
/// across durable turns, outbox claims, schedule admission, and stream compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashPoint {
    /// Hard-abort process inside Transaction 1 immediately before `COMMIT`.
    BeforeAdmitCommit,
    /// Hard-abort process immediately after Transaction 1 commits, before returning `Accepted`.
    AfterAdmitCommit,
    /// Hard-abort process inside Transaction 2 immediately before `COMMIT`.
    BeforeCompletionCommit,
    /// Hard-abort process immediately after Transaction 2 commits, before returning `Committed`.
    AfterCompletionCommit,
    /// Hard-abort process immediately after persisting an outbox `Effect claim`, before sending.
    AfterEffectClaim,
    /// Hard-abort process inside atomic durable schedule `admit+advance` immediately before `COMMIT`.
    BeforeScheduleAdmitCommit,
    /// Hard-abort process immediately after atomic durable schedule `admit+advance` commits.
    AfterScheduleAdmitCommit,
    /// Hard-abort process immediately after a non-transactional schedule CAS claim commits, before execution.
    AfterS4ClaimBeforeExecute,
    /// Hard-abort process inside checkpoint staging immediately before `COMMIT`.
    BeforeCheckpointInstall,
    /// Hard-abort process immediately after a staging checkpoint commits, before verification/promotion.
    AfterCheckpointInstallBeforePromote,
    /// Hard-abort process immediately after checkpoint promotion commits, before pruning.
    AfterCheckpointPromoteBeforePrune,
    /// Hard-abort process during batched stream pruning after the first batch commits.
    DuringPrune,
}

/// File-backed synchronous SQLite WAL [`DurableHost`] supporting two-transaction durable turns,
/// fenced outbox delivery, stream subscriptions, schedules, and two-phase compaction.
///
/// # Runtime Warning
/// All operations on [`SqliteDurableHost`] acquire a blocking `std::sync::Mutex` and execute
/// synchronous `fsync` SQLite I/O on the calling thread. Inside a multi-threaded Tokio runtime,
/// prefer [`crate::AsyncSqliteDurableHost`] (dedicated group-commit writer thread + concurrent
/// read-only WAL connection pool with bounded queue backpressure).
#[derive(Clone)]
pub struct SqliteDurableHost<C = SystemClock> {
    conn: Arc<Mutex<Connection>>,
    clock: C,
    crash_point: Arc<Mutex<Option<CrashPoint>>>,
    in_flight_subs: Arc<Mutex<BTreeMap<(String, String), SubInFlightTracker>>>,
}

impl<C> fmt::Debug for SqliteDurableHost<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteDurableHost").finish_non_exhaustive()
    }
}

impl SqliteDurableHost<SystemClock> {
    /// Open or create a durable SQLite host at `path` (`WAL` + `synchronous=FULL`).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with_clock(path, SystemClock)
    }

    /// Open an in-memory SQLite durable host for unit tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::open_in_memory_with_clock(SystemClock)
    }
}

impl<C: Clock> SqliteDurableHost<C> {
    /// Open or create a durable SQLite host at `path` driven by `clock`.
    pub fn open_with_clock(path: impl AsRef<Path>, clock: C) -> Result<Self, StorageError> {
        let conn = Connection::open(path).map_err(map_sqlite_err)?;
        configure_connection(&conn, true)?;
        migrate_durable_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            clock,
            crash_point: Arc::new(Mutex::new(None)),
            in_flight_subs: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    /// Open an in-memory SQLite durable host driven by `clock`.
    pub fn open_in_memory_with_clock(clock: C) -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_connection(&conn, false)?;
        migrate_durable_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            clock,
            crash_point: Arc::new(Mutex::new(None)),
            in_flight_subs: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    /// Arm a deterministic process-abort point for child-process crash-matrix testing.
    pub fn arm_crash_point(&self, point: Option<CrashPoint>) {
        *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = point;
    }

    fn maybe_crash(&self, point: CrashPoint) {
        let armed = *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if armed == Some(point) {
            abort();
        }
    }

    fn now_i64(&self) -> i64 {
        i64::try_from(self.clock.now_ms()).unwrap_or(i64::MAX)
    }

    /// Acquire or advance fenced owner authority for `address`.
    pub fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        let now = self.now_i64();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let actor = claim_owner_in_tx(&tx, address, owner_id, epoch, now)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(actor)
    }

    /// Transaction 1 (`Admission`): atomically deduplicate, validate inbox quota,
    /// assign per-address `seq`, and persist inbox + receipt rows.
    pub fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        if matches!(req.policy, DeliveryPolicy::BestEffort) {
            return Err(DurableError::UnsupportedPolicy(req.policy));
        }
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let outcome = admit_in_tx(&tx, req)?;
        if matches!(outcome, AdmitOutcome::Accepted { .. }) {
            self.maybe_crash(CrashPoint::BeforeAdmitCommit);
        }
        tx.commit().map_err(map_sqlite_err)?;
        if matches!(outcome, AdmitOutcome::Accepted { .. }) {
            self.maybe_crash(CrashPoint::AfterAdmitCommit);
        }
        Ok(outcome)
    }

    /// List all unfinished inbox items in strictly ascending `seq` order for `address`.
    pub fn pending_for(&self, address: &str) -> Result<Vec<InboxEntry>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        pending_for_conn(&conn, address)
    }

    /// List every address that currently has unfinished work in `durable_inbox`.
    pub fn addresses_with_pending_work(&self) -> Result<Vec<String>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        addresses_with_pending_work_conn(&conn)
    }

    /// Peek at the next runnable head inbox entry for `address`.
    pub fn peek_head(&self, address: &str) -> Result<Option<InboxEntry>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        peek_head_conn(&conn, address)
    }

    /// Fetch the persisted actor snapshot for `address`.
    pub fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        actor_conn(&conn, address)
    }

    /// List persisted actor addresses starting with `prefix` in lexicographical order.
    pub fn list_actor_addresses(&self, prefix: &str) -> Result<Vec<String>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        list_actor_addresses_conn(&conn, prefix)
    }

    /// Look up one receipt by key.
    pub fn receipt(&self, receipt_key: &str) -> Result<Option<DurableReceipt>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        receipt_conn(&conn, receipt_key)
    }

    /// Transaction 2 (`Completion`): atomically verify owner/epoch/revision/head,
    /// persist snapshot, optional domain operation key, facts, outbox intents,
    /// finalize receipt, and dequeue the inbox head.
    pub fn complete_turn(&self, commit: TurnCommit) -> Result<AckStatus, DurableError> {
        self.complete_turn_with_schedules(commit, &[])
    }

    /// Transaction 2 (`Completion` with schedules): atomically commit the turn
    /// alongside schedule upserts/cancellations in one SQLite `BEGIN IMMEDIATE` transaction.
    pub fn complete_turn_with_schedules(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
    ) -> Result<AckStatus, DurableError> {
        self.complete_turn_guarded(commit, schedule_ops, None)
    }

    /// Transaction 2 (`Completion` with schedules and stream revision guard):
    /// atomically verifies owner/epoch/revision/head and optional expected stream revision.
    pub fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> Result<AckStatus, DurableError> {
        validate_stream_guard_facts(stream_guard, &commit.kind)?;
        let now_ms = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let status = complete_turn_guarded_in_tx(&tx, commit, schedule_ops, stream_guard, now_ms)?;
        self.maybe_crash(CrashPoint::BeforeCompletionCommit);
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterCompletionCommit);
        Ok(status)
    }

    /// Record a transient execution error on the head inbox item with bounded
    /// backoff and retry budget exhaustion.
    pub fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> Result<InboxEntry, DurableError> {
        let now_ms = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let entry = record_turn_failure_in_tx(&tx, failure, now_ms)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(entry)
    }

    /// Manually re-enable an exhausted head entry under explicit authorization.
    pub fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> Result<InboxEntry, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let entry = manual_retry_head_in_tx(&tx, address)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(entry)
    }

    /// Persist a fenced pre-send `Effect claim` for the head unresolved effect of `address`.
    ///
    /// If a prior process crashed with a non-idempotent effect in `Claimed` state,
    /// recovery automatically promotes it to `Unknown` and blocks dependent sends
    /// until explicit reconciliation.
    pub fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        self.claim_next_effect_filtered(address, None, owner_id, owner_epoch)
    }

    /// Persist a fenced pre-send `Effect claim` strictly for the head unresolved effect of
    /// `(address, target)` so slow, rate-limited, or `Unknown` recipients never block other targets.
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
        target: Option<&str>,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        let now_u64 = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        match claim_next_effect_in_tx(&tx, address, target, owner_id, owner_epoch, now_u64) {
            BatchOpOutcome::Commit(res) => {
                tx.commit().map_err(map_sqlite_err)?;
                if matches!(res, Ok(Some(_))) {
                    self.maybe_crash(CrashPoint::AfterEffectClaim);
                }
                res
            }
            BatchOpOutcome::Rollback(err) => Err(err),
        }
    }

    /// Record receiver delivery confirmation under current fenced authority.
    pub fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<(), DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        mark_effect_delivered_in_tx(&tx, id, owner_id, owner_epoch)?;
        tx.commit().map_err(map_sqlite_err)?;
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
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        mark_effect_unknown_in_tx(&tx, id, owner_id, owner_epoch, safe_cause)?;
        tx.commit().map_err(map_sqlite_err)?;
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
        let now_ms = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let status = mark_effect_retry_or_fail_in_tx(
            &tx,
            id,
            owner_id,
            owner_epoch,
            safe_cause,
            retry_after,
            max_attempts,
            now_ms,
        )?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(status)
    }

    /// Explicitly reconcile an `Unknown` effect under operator authorization.
    pub fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let status = reconcile_unknown_in_tx(&tx, id, action)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(status)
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
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let status = manual_retry_effect_in_tx(&tx, id)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(status)
    }

    /// List all outbox effects for `address` in permanent `(seq, idx)` order.
    pub fn outbox_for(&self, address: &str) -> Result<Vec<OutboxRecord>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        outbox_for_conn(&conn, address)
    }

    /// Record the confirmed ingress offset for `source_stream` (for example a contiguous
    /// Telegram polling offset such as `offset = 45`).
    pub fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> Result<(), DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        confirm_source_offset_in_tx(&conn, source_stream, confirmed_offset)
    }

    /// Read the durable confirmed ingress offset for `source_stream`.
    pub fn confirmed_source_offset(&self, source_stream: &str) -> Result<i64, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        confirmed_source_offset_conn(&conn, source_stream)
    }

    /// Prune completed receipts whose TTL has expired AND whose `source_id` (if any)
    /// is strictly below the confirmed ingress offset.
    ///
    /// Active (`accepted`) receipts and receipts pinned behind an unconfirmed source gap
    /// are NEVER pruned.
    pub fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        let now = self.now_i64();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        prune_completed_receipts_in_tx(&conn, now)
    }

    /// Prune up to `limit` already-delivered outbox rows.
    pub fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        prune_delivered_outbox_in_tx(&conn, limit)
    }

    /// Prune up to `limit` persisted domain operation keys in deterministic key order.
    pub fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        prune_domain_operations_in_tx(&conn, limit)
    }

    /// Prune up to `limit` inactive (`active == 0`) schedule records.
    pub fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        prune_inactive_schedules_in_tx(&conn, limit)
    }

    /// Register or fetch a durable stream subscription.
    pub fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        register_subscription_in_tx(&conn, sub_id, stream_id, max_in_flight)
    }

    /// Reset transient in-flight tracking for a reconnecting subscriber (unacked
    /// events after `acked_pos` will be redelivered cleanly on the next poll).
    pub fn reset_subscription_in_flight(&self, sub_id: &str, stream_id: &str) {
        let mut map = self
            .in_flight_subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.remove(&(sub_id.to_owned(), stream_id.to_owned()));
    }

    /// Read durable confirmed cursor for `(sub_id, stream_id)`.
    pub fn subscription_cursor(&self, sub_id: &str, stream_id: &str) -> Result<u64, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        subscription_cursor_conn(&conn, sub_id, stream_id)
    }

    /// Poll committed stream facts from a subscription cursor with bounded in-flight
    /// backpressure and explicit compaction gap detection.
    pub fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        poll_subscription_on_conn(&mut conn, &self.in_flight_subs, sub_id, stream_id, limit)
    }

    /// Acknowledge processed stream position, advancing durable `acked_pos` strictly
    /// along the contiguous prefix (out-of-order acks never skip an earlier gap).
    pub fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> Result<u64, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        ack_subscription_on_conn(&mut conn, &self.in_flight_subs, sub_id, stream_id, position)
    }

    /// Compact stream events strictly older than `retain_from_pos` while persisting
    /// a compatible checkpoint snapshot.
    pub fn compact_stream(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        checkpoint: &StreamCheckpoint,
    ) -> Result<(), DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        compact_stream_in_tx(&tx, stream_id, retain_from_pos, checkpoint)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Resynchronize a lagging subscription cursor to `checkpoint_pos` after applying
    /// a gap snapshot.
    pub fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> Result<(), DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        resync_subscription_on_conn(
            &conn,
            &self.in_flight_subs,
            sub_id,
            stream_id,
            checkpoint_pos,
        )
    }

    /// Fetch committed stream events directly starting after `after_pos` (used for
    /// authorized cursor replay and fetch-by-sequence recovery).
    pub fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        read_stream_after_conn(&mut conn, stream_id, after_pos, limit)
    }

    /// Inspect current monotonic stream revision (`0` if stream is empty).
    pub fn stream_revision(&self, stream_id: &str) -> Result<u64, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        stream_revision_conn(&conn, stream_id)
    }

    /// Phase 1 of safe compaction: write a CRC32-protected staging checkpoint
    /// before verification and promotion.
    pub fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> Result<VerifiedCheckpoint, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let cp =
            install_staging_checkpoint_in_tx(&tx, stream_id, position, schema_version, snapshot)?;
        self.maybe_crash(CrashPoint::BeforeCheckpointInstall);
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterCheckpointInstallBeforePromote);
        Ok(cp)
    }

    /// Phase 2 of safe compaction: read back the staging checkpoint, verify its
    /// `Staging` state, monotonic position, CRC32, decodeability via `verify_snapshot`, and
    /// suffix continuity, then atomically promote it to `Active` while retaining at most the
    /// latest 2 `Superseded` checkpoints for fallback.
    pub fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> Result<VerifiedCheckpoint, DurableError>
    where
        F: Fn(u32, &[u8]) -> Result<(), String>,
    {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let promoted = verify_and_promote_checkpoint_on_conn(
            &mut conn,
            stream_id,
            generation,
            verify_snapshot,
        )?;
        self.maybe_crash(CrashPoint::AfterCheckpointPromoteBeforePrune);
        Ok(promoted)
    }

    /// Phase 3 of safe compaction: prune stream facts strictly below
    /// `retain_from_pos` in bounded batches, recomputing retention boundaries and
    /// verifying active checkpoint integrity inside EVERY `BEGIN IMMEDIATE` transaction.
    pub fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> Result<CompactionReport, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        prune_stream_with_policy_on_conn(&mut conn, stream_id, retain_from_pos, policy, || {
            self.maybe_crash(CrashPoint::DuringPrune);
        })
    }

    /// Load all persisted checkpoint generations for `stream_id`.
    pub fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        load_checkpoints_conn(&conn, stream_id)
    }

    /// Load `(earliest_pos, latest_pos, events)` atomically inside one SQLite read
    /// transaction.
    pub fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> Result<(u64, u64, Vec<StreamEvent>), DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        load_stream_range_conn(&mut conn, stream_id)
    }

    /// Atomically load checkpoints, stream bounds, and retained events from one
    /// consistent SQLite WAL read transaction.
    pub fn load_replay_snapshot(&self, stream_id: &str) -> Result<ReplaySnapshot, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        load_replay_snapshot_conn(&mut conn, stream_id)
    }

    /// Inspect stored domain operational key payload.
    pub fn domain_operation(&self, op_key: &str) -> Result<Option<Vec<u8>>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        domain_operation_conn(&conn, op_key)
    }

    /// Insert or replace a schedule by `schedule_id`, incrementing `generation`.
    pub fn upsert_schedule(&self, spec: &ScheduleSpec) -> Result<ScheduleRecord, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let rec = upsert_schedule_in_tx(&tx, spec)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(rec)
    }

    /// Cancel an active schedule so no pending or future occurrence fires.
    pub fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let changed = cancel_schedule_in_tx(&tx, schedule_id)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(changed)
    }

    /// Inspect a single persisted schedule record by ID.
    pub fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRecord>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        schedule_conn(&conn, schedule_id)
    }

    /// List all active pending schedules ordered by `(next_run_ms, schedule_id)`.
    pub fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        list_pending_schedules_conn(&conn)
    }

    /// Non-transactional CAS claim: atomically claim one due schedule by verifying
    /// `(generation, next_run_ms, active=1)` and advancing `next_run_ms` before execution.
    ///
    /// Returns all due occurrences produced by the schedule's missed-run policy (never
    /// dropping `CatchUpBounded` entries).
    pub fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let occurrences = claim_due_s4_in_tx(
            &tx,
            schedule_id,
            expected_generation,
            expected_next_run_ms,
            now,
        )?;
        tx.commit().map_err(map_sqlite_err)?;
        if !occurrences.is_empty() {
            self.maybe_crash(CrashPoint::AfterS4ClaimBeforeExecute);
        }
        Ok(occurrences)
    }

    /// Non-transactional poll: claim all currently due schedules whose `handler_name` is known,
    /// preserving unknown handler records intact for a future compatible deploy.
    pub fn claim_all_due_s4(
        &self,
        known_handlers: &BTreeSet<String>,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let claimed = claim_all_due_s4_in_tx(&tx, known_handlers, now)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(claimed)
    }

    /// Durable atomic `admit + advance` for one specific `(schedule_id, expected_generation)`.
    ///
    /// Races against cancellation or replacement safely: if `schedule_id` was cancelled or
    /// replaced with a newer generation, returns `Ok(Vec::new())` without mutating state.
    pub fn admit_schedule_msg5(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let admitted =
            admit_schedule_msg5_in_tx(&tx, schedule_id, expected_generation, known_handlers, now)?;
        self.maybe_crash(CrashPoint::BeforeScheduleAdmitCommit);
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterScheduleAdmitCommit);
        Ok(admitted)
    }

    /// Durable atomic `admit + advance` across all currently due schedules.
    ///
    /// Runs one atomic `BEGIN IMMEDIATE` transaction **per due schedule** so a full or
    /// paused target inbox (`DurableError::InboxFull`) leaves only that schedule deferred
    /// for retry without rolling back or starving unrelated healthy addresses.
    pub fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        admit_due_msg5_on_conn(
            &mut conn,
            known_handlers,
            now,
            || self.maybe_crash(CrashPoint::BeforeScheduleAdmitCommit),
            || self.maybe_crash(CrashPoint::AfterScheduleAdmitCommit),
        )
    }
}

pub(crate) fn claim_owner_in_tx(
    conn: &Connection,
    address: &str,
    owner_id: &str,
    epoch: u64,
    now: i64,
) -> Result<DurableActor, DurableError> {
    let epoch_i64 = u64_to_i64(epoch);
    let existing: Option<(u32, i64, String, i64, Vec<u8>, i64)> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq
                 FROM durable_actors WHERE address = ?1",
            )
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![address], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .optional()
        .map_err(map_sqlite_err)?
    };

    if let Some((schema_version, rev, _old_owner, old_epoch, snapshot, completed_seq)) = existing {
        if epoch_i64 <= old_epoch {
            return Err(DurableError::StaleOwner);
        }
        let mut upd = conn
            .prepare_cached(
                "UPDATE durable_actors SET owner_id = ?2, owner_epoch = ?3, updated_at_ms = ?4
                 WHERE address = ?1",
            )
            .map_err(map_sqlite_err)?;
        upd.execute(params![address, owner_id, epoch_i64, now])
            .map_err(map_sqlite_err)?;
        Ok(DurableActor {
            address: address.to_owned(),
            schema_version,
            revision: i64_to_u64(rev),
            owner_id: owner_id.to_owned(),
            owner_epoch: epoch,
            snapshot,
            completed_seq: i64_to_u64(completed_seq),
        })
    } else {
        let mut ins = conn
            .prepare_cached(
                "INSERT INTO durable_actors
                 (address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq, updated_at_ms)
                 VALUES (?1, 0, 0, ?2, ?3, ?4, 0, ?5)",
            )
            .map_err(map_sqlite_err)?;
        ins.execute(params![address, owner_id, epoch_i64, Vec::<u8>::new(), now])
            .map_err(map_sqlite_err)?;
        Ok(DurableActor {
            address: address.to_owned(),
            schema_version: 0,
            revision: 0,
            owner_id: owner_id.to_owned(),
            owner_epoch: epoch,
            snapshot: Vec::new(),
            completed_seq: 0,
        })
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "atomic idempotency dedup, conflict check, capacity check, and inbox insert in one tx"
)]
pub(crate) fn admit_in_tx(
    conn: &Connection,
    req: &AdmitRequest,
) -> Result<AdmitOutcome, DurableError> {
    if matches!(req.policy, DeliveryPolicy::BestEffort) {
        return Err(DurableError::UnsupportedPolicy(req.policy));
    }
    // Receipt lookup MUST happen before inbox capacity checks so retries work even when full.
    let existing: Option<ReceiptRow> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT address, payload_bytes, seq, status, cached_outcome
                 FROM durable_receipts WHERE receipt_key = ?1",
            )
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![req.receipt_key], |r| {
            Ok(ReceiptRow {
                address: r.get(0)?,
                payload_bytes: r.get(1)?,
                seq: r.get(2)?,
                status_str: r.get(3)?,
                cached_outcome: r.get(4)?,
            })
        })
        .optional()
        .map_err(map_sqlite_err)?
    };

    if let Some(row) = existing {
        if row.address != req.address || row.payload_bytes != req.payload {
            return Err(DurableError::Conflict);
        }
        let seq_u64 = i64_to_u64(row.seq);
        let status = decode_receipt_status(&row.status_str, seq_u64);
        return Ok(AdmitOutcome::Duplicate {
            seq: seq_u64,
            status,
            cached_outcome: row.cached_outcome,
        });
    }

    let pending_count: i64 = {
        let mut stmt = conn
            .prepare_cached("SELECT COUNT(*) FROM durable_inbox WHERE address = ?1")
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![req.address], |r| r.get(0))
            .map_err(map_sqlite_err)?
    };
    if usize::try_from(pending_count).unwrap_or(usize::MAX) >= req.inbox_capacity.max(1) {
        return Err(DurableError::InboxFull);
    }

    let completed_seq: i64 = {
        let mut stmt = conn
            .prepare_cached("SELECT completed_seq FROM durable_actors WHERE address = ?1")
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![req.address], |r| r.get(0))
            .optional()
            .map_err(map_sqlite_err)?
            .unwrap_or(0)
    };
    let max_inbox_seq: i64 = {
        let mut stmt = conn
            .prepare_cached("SELECT COALESCE(MAX(seq), 0) FROM durable_inbox WHERE address = ?1")
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![req.address], |r| r.get(0))
            .map_err(map_sqlite_err)?
    };
    let next_seq = completed_seq.max(max_inbox_seq).saturating_add(1);

    {
        let mut ins_inbox = conn
            .prepare_cached(
                "INSERT INTO durable_inbox
                 (address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, NULL, 0)",
            )
            .map_err(map_sqlite_err)?;
        ins_inbox
            .execute(params![
                req.address,
                next_seq,
                req.receipt_key,
                req.codec,
                req.payload
            ])
            .map_err(map_sqlite_err)?;
    }
    {
        let mut ins_rcpt = conn
            .prepare_cached(
                "INSERT INTO durable_receipts
                 (receipt_key, address, payload_bytes, seq, status, cached_outcome, source_stream, source_id, completed_at_ms, expires_at_ms)
                 VALUES (?1, ?2, ?3, ?4, 'accepted', NULL, ?5, ?6, NULL, NULL)",
            )
            .map_err(map_sqlite_err)?;
        ins_rcpt
            .execute(params![
                req.receipt_key,
                req.address,
                req.payload,
                next_seq,
                req.source_stream,
                req.source_id,
            ])
            .map_err(map_sqlite_err)?;
    }

    Ok(AdmitOutcome::Accepted {
        level: AdmissionLevel::LocalDisk,
        seq: i64_to_u64(next_seq),
    })
}

pub(crate) fn pending_for_conn(
    conn: &Connection,
    address: &str,
) -> Result<Vec<InboxEntry>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
             FROM durable_inbox WHERE address = ?1 ORDER BY seq ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![address], row_to_inbox)
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

pub(crate) fn addresses_with_pending_work_conn(
    conn: &Connection,
) -> Result<Vec<String>, DurableError> {
    let mut stmt = conn
        .prepare_cached("SELECT DISTINCT address FROM durable_inbox ORDER BY address ASC")
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map([], |r| r.get(0))
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<String>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

pub(crate) fn peek_head_conn(
    conn: &Connection,
    address: &str,
) -> Result<Option<InboxEntry>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
             FROM durable_inbox WHERE address = ?1 ORDER BY seq ASC LIMIT 1",
        )
        .map_err(map_sqlite_err)?;
    stmt.query_row(params![address], row_to_inbox)
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
}

pub(crate) fn actor_conn(
    conn: &Connection,
    address: &str,
) -> Result<Option<DurableActor>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq
             FROM durable_actors WHERE address = ?1",
        )
        .map_err(map_sqlite_err)?;
    stmt.query_row(params![address], |r| {
        Ok(DurableActor {
            address: r.get(0)?,
            schema_version: r.get(1)?,
            revision: i64_to_u64(r.get(2)?),
            owner_id: r.get(3)?,
            owner_epoch: i64_to_u64(r.get(4)?),
            snapshot: r.get(5)?,
            completed_seq: i64_to_u64(r.get(6)?),
        })
    })
    .optional()
    .map_err(map_sqlite_err)
    .map_err(DurableError::Storage)
}

pub(crate) fn list_actor_addresses_conn(
    conn: &Connection,
    prefix: &str,
) -> Result<Vec<String>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT address FROM durable_actors
             WHERE substr(address, 1, length(?1)) = ?1
             ORDER BY address ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![prefix], |r| r.get::<_, String>(0))
        .map_err(map_sqlite_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(map_sqlite_err)?);
    }
    Ok(out)
}

pub(crate) fn receipt_conn(
    conn: &Connection,
    receipt_key: &str,
) -> Result<Option<DurableReceipt>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT receipt_key, address, seq, status, cached_outcome, source_id
             FROM durable_receipts WHERE receipt_key = ?1",
        )
        .map_err(map_sqlite_err)?;
    stmt.query_row(params![receipt_key], |r| {
        let seq = i64_to_u64(r.get(2)?);
        let status_str: String = r.get(3)?;
        Ok(DurableReceipt {
            receipt_key: r.get(0)?,
            address: r.get(1)?,
            seq,
            status: decode_receipt_status(&status_str, seq),
            cached_outcome: r.get(4)?,
            source_id: r.get(5)?,
        })
    })
    .optional()
    .map_err(map_sqlite_err)
    .map_err(DurableError::Storage)
}

pub(crate) fn complete_turn_guarded_in_tx(
    conn: &Connection,
    commit: TurnCommit,
    schedule_ops: &[ScheduleOp],
    stream_guard: Option<&StreamRevisionGuard>,
    now_ms: u64,
) -> Result<AckStatus, DurableError> {
    validate_stream_guard_facts(stream_guard, &commit.kind)?;
    let now = u64_to_i64(now_ms);
    let expires_at = commit.receipt_ttl.map(|ttl| {
        let add = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
        u64_to_i64(now_ms.saturating_add(add))
    });

    let actor_row: Option<(i64, String, i64)> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT revision, owner_id, owner_epoch FROM durable_actors WHERE address = ?1",
            )
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![commit.address], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(map_sqlite_err)?
    };
    let Some((rev, cur_owner, cur_epoch)) = actor_row else {
        return Err(DurableError::StaleOwner);
    };
    if cur_owner != commit.owner_id || i64_to_u64(cur_epoch) != commit.owner_epoch {
        return Err(DurableError::StaleOwner);
    }
    if i64_to_u64(rev) != commit.expected_revision {
        return Err(DurableError::SequenceMismatch);
    }

    let head_row: Option<(i64, String)> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT seq, receipt_key FROM durable_inbox
                 WHERE address = ?1 ORDER BY seq ASC LIMIT 1",
            )
            .map_err(map_sqlite_err)?;
        stmt.query_row(params![commit.address], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(map_sqlite_err)?
    };
    let Some((head_seq, receipt_key)) = head_row else {
        return Err(DurableError::SequenceMismatch);
    };
    if i64_to_u64(head_seq) != commit.expected_seq {
        return Err(DurableError::SequenceMismatch);
    }

    if let Some(sg) = stream_guard {
        let actual = stream_revision_conn(conn, &sg.stream_id)?;
        if actual != sg.expected_revision {
            return Err(DurableError::StreamRevisionConflict {
                expected: sg.expected_revision,
                actual,
            });
        }
    }

    let (status, status_str, cached_outcome) = apply_turn_commit_tx(
        conn,
        &commit.address,
        head_seq,
        commit.expected_seq,
        now,
        commit.kind,
    )?;

    for op in schedule_ops {
        apply_schedule_op_tx(conn, op)?;
    }

    {
        let mut del = conn
            .prepare_cached("DELETE FROM durable_inbox WHERE address = ?1 AND seq = ?2")
            .map_err(map_sqlite_err)?;
        del.execute(params![commit.address, head_seq])
            .map_err(map_sqlite_err)?;
    }
    {
        let mut upd = conn
            .prepare_cached(
                "UPDATE durable_receipts
                 SET status = ?2, cached_outcome = ?3, completed_at_ms = ?4, expires_at_ms = ?5
                 WHERE receipt_key = ?1",
            )
            .map_err(map_sqlite_err)?;
        upd.execute(params![
            receipt_key,
            status_str,
            cached_outcome,
            now,
            expires_at
        ])
        .map_err(map_sqlite_err)?;
    }
    Ok(status)
}

pub(crate) fn record_turn_failure_in_tx(
    conn: &Connection,
    failure: &TurnFailure<'_>,
    now_ms: u64,
) -> Result<InboxEntry, DurableError> {
    verify_owner_tx(conn, failure.address, failure.owner_id, failure.owner_epoch)?;
    let head = peek_head_conn(conn, failure.address)?.ok_or(DurableError::SequenceMismatch)?;
    if head.seq != failure.expected_seq {
        return Err(DurableError::SequenceMismatch);
    }
    let next_attempts = head.attempts.saturating_add(1);
    let exhausted = next_attempts >= failure.max_attempts.max(1);
    let add = u64::try_from(failure.backoff.as_millis()).unwrap_or(u64::MAX);
    let next_retry = now_ms.saturating_add(add);
    let bounded_cause: String = failure.safe_cause.chars().take(256).collect();
    let mut upd = conn
        .prepare_cached(
            "UPDATE durable_inbox
             SET attempts = ?3, next_retry_ms = ?4, last_error = ?5, exhausted = ?6
             WHERE address = ?1 AND seq = ?2",
        )
        .map_err(map_sqlite_err)?;
    upd.execute(params![
        failure.address,
        u64_to_i64(failure.expected_seq),
        next_attempts,
        u64_to_i64(next_retry),
        bounded_cause,
        i64::from(exhausted),
    ])
    .map_err(map_sqlite_err)?;
    Ok(InboxEntry {
        attempts: next_attempts,
        next_retry_ms: next_retry,
        last_error: Some(bounded_cause),
        exhausted,
        ..head
    })
}

pub(crate) fn manual_retry_head_in_tx(
    conn: &Connection,
    address: &str,
) -> Result<InboxEntry, DurableError> {
    let head = peek_head_conn(conn, address)?.ok_or(DurableError::NotFound)?;
    let mut upd = conn
        .prepare_cached(
            "UPDATE durable_inbox SET attempts = 0, next_retry_ms = 0, exhausted = 0
             WHERE address = ?1 AND seq = ?2",
        )
        .map_err(map_sqlite_err)?;
    upd.execute(params![address, u64_to_i64(head.seq)])
        .map_err(map_sqlite_err)?;
    Ok(InboxEntry {
        attempts: 0,
        next_retry_ms: 0,
        exhausted: false,
        ..head
    })
}

pub(crate) fn claim_next_effect_in_tx(
    conn: &Connection,
    address: &str,
    target_filter: Option<&str>,
    owner_id: &str,
    owner_epoch: u64,
    now_u64: u64,
) -> BatchOpOutcome<Option<OutboxRecord>> {
    if let Err(err) = verify_owner_tx(conn, address, owner_id, owner_epoch) {
        return BatchOpOutcome::Rollback(err);
    }

    let head_res = match target_filter {
        Some(target) => conn
            .prepare_cached(
                "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error
                 FROM durable_outbox
                 WHERE address = ?1 AND target = ?2 AND status NOT IN ('delivered', 'failed')
                 ORDER BY seq ASC, idx ASC LIMIT 1",
            )
            .and_then(|mut stmt| stmt.query_row(params![address, target], row_to_outbox).optional()),
        None => conn
            .prepare_cached(
                "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error
                 FROM durable_outbox
                 WHERE address = ?1 AND status NOT IN ('delivered', 'failed')
                 ORDER BY seq ASC, idx ASC LIMIT 1",
            )
            .and_then(|mut stmt| stmt.query_row(params![address], row_to_outbox).optional()),
    };
    let head: Option<OutboxRecord> = match head_res {
        Ok(row) => row,
        Err(err) => return BatchOpOutcome::Rollback(map_sqlite_err(err).into()),
    };

    let Some(mut rec) = head else {
        return BatchOpOutcome::Commit(Ok(None));
    };

    if rec.status == EffectStatus::Unknown {
        return BatchOpOutcome::Commit(Err(DurableError::BlockedByUnknown(rec.id)));
    }

    if rec.status == EffectStatus::Claimed && !rec.idempotent {
        // Prior process stopped after persisting claim on a non-idempotent sink:
        // outcome is ambiguous -> transition to Unknown and pause dependent sends.
        // MUST commit this savepoint so the `'unknown'` transition persists!
        let res = conn
            .prepare_cached(
                "UPDATE durable_outbox SET status = 'unknown', last_error = ?4
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3",
            )
            .and_then(|mut stmt| {
                stmt.execute(params![
                    rec.id.address,
                    u64_to_i64(rec.id.seq),
                    usize_to_i64(rec.id.index),
                    "unresolved prior claim on non-idempotent effect",
                ])
            });
        return match res {
            Ok(_) => BatchOpOutcome::Commit(Err(DurableError::BlockedByUnknown(rec.id))),
            Err(err) => BatchOpOutcome::Rollback(map_sqlite_err(err).into()),
        };
    }

    if now_u64 < rec.next_retry_ms {
        return BatchOpOutcome::Commit(Ok(None));
    }

    let next_attempts = rec.attempts.saturating_add(1);
    let res = conn
        .prepare_cached(
            "UPDATE durable_outbox
             SET status = 'claimed', claim_owner = ?4, claim_epoch = ?5, attempts = ?6
             WHERE address = ?1 AND seq = ?2 AND idx = ?3",
        )
        .and_then(|mut stmt| {
            stmt.execute(params![
                rec.id.address,
                u64_to_i64(rec.id.seq),
                usize_to_i64(rec.id.index),
                owner_id,
                u64_to_i64(owner_epoch),
                next_attempts,
            ])
        });
    if let Err(err) = res {
        return BatchOpOutcome::Rollback(map_sqlite_err(err).into());
    }

    rec.status = EffectStatus::Claimed;
    rec.claim_owner = Some(owner_id.to_owned());
    rec.claim_epoch = owner_epoch;
    rec.attempts = next_attempts;
    BatchOpOutcome::Commit(Ok(Some(rec)))
}

pub(crate) fn mark_effect_delivered_in_tx(
    conn: &Connection,
    id: &DurableEffectId,
    owner_id: &str,
    owner_epoch: u64,
) -> Result<(), DurableError> {
    verify_owner_tx(conn, &id.address, owner_id, owner_epoch)?;
    let mut upd = conn
        .prepare_cached(
            "UPDATE durable_outbox SET status = 'delivered', last_error = NULL
             WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND status = 'claimed' AND claim_epoch = ?4",
        )
        .map_err(map_sqlite_err)?;
    let updated = upd
        .execute(params![
            id.address,
            u64_to_i64(id.seq),
            usize_to_i64(id.index),
            u64_to_i64(owner_epoch),
        ])
        .map_err(map_sqlite_err)?;
    if updated == 0 {
        return Err(DurableError::StaleOwner);
    }
    Ok(())
}

pub(crate) fn mark_effect_unknown_in_tx(
    conn: &Connection,
    id: &DurableEffectId,
    owner_id: &str,
    owner_epoch: u64,
    safe_cause: &str,
) -> Result<(), DurableError> {
    verify_owner_tx(conn, &id.address, owner_id, owner_epoch)?;
    let bounded: String = safe_cause.chars().take(256).collect();
    let mut upd = conn
        .prepare_cached(
            "UPDATE durable_outbox SET status = 'unknown', last_error = ?4
             WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND claim_epoch = ?5",
        )
        .map_err(map_sqlite_err)?;
    let updated = upd
        .execute(params![
            id.address,
            u64_to_i64(id.seq),
            usize_to_i64(id.index),
            bounded,
            u64_to_i64(owner_epoch),
        ])
        .map_err(map_sqlite_err)?;
    if updated == 0 {
        return Err(DurableError::StaleOwner);
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared transactional outbox retry/fail helper"
)]
pub(crate) fn mark_effect_retry_or_fail_in_tx(
    conn: &Connection,
    id: &DurableEffectId,
    owner_id: &str,
    owner_epoch: u64,
    safe_cause: &str,
    retry_after: Option<Duration>,
    max_attempts: u32,
    now_ms: u64,
) -> Result<EffectStatus, DurableError> {
    verify_owner_tx(conn, &id.address, owner_id, owner_epoch)?;
    let attempts: u32 = {
        let mut sel = conn
            .prepare_cached(
                "SELECT attempts FROM durable_outbox
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND claim_epoch = ?4",
            )
            .map_err(map_sqlite_err)?;
        sel.query_row(
            params![
                id.address,
                u64_to_i64(id.seq),
                usize_to_i64(id.index),
                u64_to_i64(owner_epoch),
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sqlite_err)?
        .ok_or(DurableError::StaleOwner)?
    };
    let bounded: String = safe_cause.chars().take(256).collect();
    let (next_status, status_str, next_retry) = match retry_after {
        Some(delay) if attempts < max_attempts.max(1) => {
            let add = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
            (EffectStatus::Pending, "pending", now_ms.saturating_add(add))
        }
        _ => (EffectStatus::Failed, "failed", 0),
    };
    let mut upd = conn
        .prepare_cached(
            "UPDATE durable_outbox
             SET status = ?4, next_retry_ms = ?5, last_error = ?6
             WHERE address = ?1 AND seq = ?2 AND idx = ?3",
        )
        .map_err(map_sqlite_err)?;
    upd.execute(params![
        id.address,
        u64_to_i64(id.seq),
        usize_to_i64(id.index),
        status_str,
        u64_to_i64(next_retry),
        bounded,
    ])
    .map_err(map_sqlite_err)?;
    Ok(next_status)
}

pub(crate) fn reconcile_unknown_in_tx(
    conn: &Connection,
    id: &DurableEffectId,
    action: ReconcileAction,
) -> Result<EffectStatus, DurableError> {
    let (status, status_str) = match action {
        ReconcileAction::ConfirmDelivered => (EffectStatus::Delivered, "delivered"),
        ReconcileAction::RequeuePending => (EffectStatus::Pending, "pending"),
        ReconcileAction::MarkFailed => (EffectStatus::Failed, "failed"),
    };
    let mut upd = conn
        .prepare_cached(
            "UPDATE durable_outbox SET status = ?4, next_retry_ms = 0
             WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND status = 'unknown'",
        )
        .map_err(map_sqlite_err)?;
    let updated = upd
        .execute(params![
            id.address,
            u64_to_i64(id.seq),
            usize_to_i64(id.index),
            status_str,
        ])
        .map_err(map_sqlite_err)?;
    if updated == 0 {
        return Err(DurableError::NotFound);
    }
    Ok(status)
}

pub(crate) fn manual_retry_effect_in_tx(
    conn: &Connection,
    id: &DurableEffectId,
) -> Result<EffectStatus, DurableError> {
    let current: Option<String> = conn
        .prepare_cached(
            "SELECT status FROM durable_outbox
             WHERE address = ?1 AND seq = ?2 AND idx = ?3",
        )
        .map_err(map_sqlite_err)?
        .query_row(
            params![id.address, u64_to_i64(id.seq), usize_to_i64(id.index)],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sqlite_err)?;
    match current.as_deref() {
        None => Err(DurableError::NotFound),
        Some("unknown") => Err(DurableError::BlockedByUnknown(id.clone())),
        Some("delivered" | "claimed") => Err(DurableError::Conflict),
        Some(_) => {
            let mut upd = conn
                .prepare_cached(
                    "UPDATE durable_outbox
                     SET status = 'pending', attempts = 0, next_retry_ms = 0
                     WHERE address = ?1 AND seq = ?2 AND idx = ?3",
                )
                .map_err(map_sqlite_err)?;
            upd.execute(params![
                id.address,
                u64_to_i64(id.seq),
                usize_to_i64(id.index),
            ])
            .map_err(map_sqlite_err)?;
            Ok(EffectStatus::Pending)
        }
    }
}

pub(crate) fn outbox_for_conn(
    conn: &Connection,
    address: &str,
) -> Result<Vec<OutboxRecord>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error
             FROM durable_outbox WHERE address = ?1 ORDER BY seq ASC, idx ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![address], row_to_outbox)
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

pub(crate) fn confirm_source_offset_in_tx(
    conn: &Connection,
    source_stream: &str,
    confirmed_offset: i64,
) -> Result<(), DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "INSERT INTO durable_ingress_cursor (source_stream, confirmed_offset)
             VALUES (?1, ?2)
             ON CONFLICT(source_stream) DO UPDATE SET confirmed_offset = MAX(confirmed_offset, excluded.confirmed_offset)",
        )
        .map_err(map_sqlite_err)?;
    stmt.execute(params![source_stream, confirmed_offset])
        .map_err(map_sqlite_err)?;
    Ok(())
}

pub(crate) fn confirmed_source_offset_conn(
    conn: &Connection,
    source_stream: &str,
) -> Result<i64, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT confirmed_offset FROM durable_ingress_cursor WHERE source_stream = ?1",
        )
        .map_err(map_sqlite_err)?;
    Ok(stmt
        .query_row(params![source_stream], |r| r.get(0))
        .optional()
        .map_err(map_sqlite_err)?
        .unwrap_or(0))
}

pub(crate) fn prune_completed_receipts_in_tx(
    conn: &Connection,
    now: i64,
) -> Result<usize, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "DELETE FROM durable_receipts
             WHERE status != 'accepted'
               AND expires_at_ms IS NOT NULL
               AND expires_at_ms <= ?1
               AND (
                   source_stream IS NULL
                   OR source_id IS NULL
                   OR source_id < COALESCE(
                       (SELECT confirmed_offset FROM durable_ingress_cursor c
                        WHERE c.source_stream = durable_receipts.source_stream),
                       0
                   )
               )",
        )
        .map_err(map_sqlite_err)?;
    let removed = stmt.execute(params![now]).map_err(map_sqlite_err)?;
    Ok(removed)
}

pub(crate) fn prune_delivered_outbox_in_tx(
    conn: &Connection,
    limit: usize,
) -> Result<usize, DurableError> {
    if limit == 0 {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare_cached(
            "DELETE FROM durable_outbox
             WHERE rowid IN (
                 SELECT rowid FROM durable_outbox
                 WHERE status = 'delivered'
                 ORDER BY address ASC, seq ASC, idx ASC
                 LIMIT ?1
             )",
        )
        .map_err(map_sqlite_err)?;
    stmt.execute(params![usize_to_i64(limit)])
        .map_err(map_sqlite_err)
        .map_err(Into::into)
}

pub(crate) fn prune_domain_operations_in_tx(
    conn: &Connection,
    limit: usize,
) -> Result<usize, DurableError> {
    if limit == 0 {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare_cached(
            "DELETE FROM durable_domain_ops
             WHERE op_key IN (
                 SELECT op_key FROM durable_domain_ops
                 ORDER BY op_key ASC
                 LIMIT ?1
             )",
        )
        .map_err(map_sqlite_err)?;
    stmt.execute(params![usize_to_i64(limit)])
        .map_err(map_sqlite_err)
        .map_err(Into::into)
}

pub(crate) fn prune_inactive_schedules_in_tx(
    conn: &Connection,
    limit: usize,
) -> Result<usize, DurableError> {
    if limit == 0 {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare_cached(
            "DELETE FROM durable_timers
             WHERE schedule_id IN (
                 SELECT schedule_id FROM durable_timers
                 WHERE active = 0
                 ORDER BY schedule_id ASC
                 LIMIT ?1
             )",
        )
        .map_err(map_sqlite_err)?;
    stmt.execute(params![usize_to_i64(limit)])
        .map_err(map_sqlite_err)
        .map_err(Into::into)
}

pub(crate) fn register_subscription_in_tx(
    conn: &Connection,
    sub_id: &str,
    stream_id: &str,
    max_in_flight: usize,
) -> Result<u64, DurableError> {
    let limit = usize_to_i64(max_in_flight.max(1));
    {
        let mut ins = conn
            .prepare_cached(
                "INSERT OR IGNORE INTO durable_subscriptions (subscription_id, stream_id, acked_pos, max_in_flight)
                 VALUES (?1, ?2, 0, ?3)",
            )
            .map_err(map_sqlite_err)?;
        ins.execute(params![sub_id, stream_id, limit])
            .map_err(map_sqlite_err)?;
    }
    let mut sel = conn
        .prepare_cached(
            "SELECT acked_pos FROM durable_subscriptions WHERE subscription_id = ?1 AND stream_id = ?2",
        )
        .map_err(map_sqlite_err)?;
    let acked: i64 = sel
        .query_row(params![sub_id, stream_id], |r| r.get(0))
        .map_err(map_sqlite_err)?;
    Ok(i64_to_u64(acked))
}

pub(crate) fn subscription_cursor_conn(
    conn: &Connection,
    sub_id: &str,
    stream_id: &str,
) -> Result<u64, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT acked_pos FROM durable_subscriptions WHERE subscription_id = ?1 AND stream_id = ?2",
        )
        .map_err(map_sqlite_err)?;
    let acked: i64 = stmt
        .query_row(params![sub_id, stream_id], |r| r.get(0))
        .optional()
        .map_err(map_sqlite_err)?
        .ok_or(DurableError::NotFound)?;
    Ok(i64_to_u64(acked))
}

pub(crate) fn poll_subscription_on_conn(
    conn: &mut Connection,
    in_flight_subs: &Mutex<BTreeMap<(String, String), SubInFlightTracker>>,
    sub_id: &str,
    stream_id: &str,
    limit: usize,
) -> Result<SubscriptionPoll, DurableError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(map_sqlite_err)?;
    let (acked_pos, max_in_flight): (i64, i64) = tx
        .query_row(
            "SELECT acked_pos, max_in_flight FROM durable_subscriptions
             WHERE subscription_id = ?1 AND stream_id = ?2",
            params![sub_id, stream_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_sqlite_err)?
        .ok_or(DurableError::NotFound)?;

    let expected_next = i64_to_u64(acked_pos).saturating_add(1);
    let inflight_cap = usize::try_from(max_in_flight).unwrap_or(1).max(1);

    let mut in_flight_map = in_flight_subs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let state = in_flight_map
        .entry((sub_id.to_owned(), stream_id.to_owned()))
        .or_default();
    let available = state.available_slots(inflight_cap);
    if available == 0 {
        return Err(DurableError::InFlightLimit);
    }

    let Some(meta) = load_stream_meta(&tx, stream_id)? else {
        return Ok(SubscriptionPoll::Events(Vec::new()));
    };
    let earliest_u64 = i64_to_u64(meta.earliest);
    let latest_u64 = i64_to_u64(meta.latest);
    if earliest_u64 > 0 && expected_next < earliest_u64 {
        let checkpoint = verified_sqlite_gap_checkpoint(&tx, stream_id, meta)?;
        return Ok(SubscriptionPoll::Gap {
            report: GapReport {
                expected_next,
                earliest_available: earliest_u64,
                latest_position: latest_u64,
            },
            checkpoint,
        });
    }

    let mut stmt = tx
        .prepare_cached(
            "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
             FROM durable_stream WHERE stream_id = ?1 AND pos >= ?2 ORDER BY pos ASC",
        )
        .map_err(map_sqlite_err)?;
    let cap = limit.max(1).min(available);
    let mut events = Vec::new();
    let rows = stmt
        .query_map(params![stream_id, u64_to_i64(expected_next)], |r| {
            Ok(StreamEvent {
                stream_id: r.get(0)?,
                position: i64_to_u64(r.get(1)?),
                address: r.get(2)?,
                turn_seq: i64_to_u64(r.get(3)?),
                schema_version: r.get(4)?,
                payload: r.get(5)?,
            })
        })
        .map_err(map_sqlite_err)?;
    for row in rows {
        let ev = row.map_err(map_sqlite_err)?;
        if !state.is_deliverable(ev.position) {
            continue;
        }
        state.mark_delivered(ev.position);
        events.push(ev);
        if events.len() >= cap {
            break;
        }
    }
    Ok(SubscriptionPoll::Events(events))
}

pub(crate) fn ack_subscription_on_conn(
    conn: &mut Connection,
    in_flight_subs: &Mutex<BTreeMap<(String, String), SubInFlightTracker>>,
    sub_id: &str,
    stream_id: &str,
    position: u64,
) -> Result<u64, DurableError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_sqlite_err)?;
    let cur: i64 = tx
        .query_row(
            "SELECT acked_pos FROM durable_subscriptions
             WHERE subscription_id = ?1 AND stream_id = ?2",
            params![sub_id, stream_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sqlite_err)?
        .ok_or(DurableError::NotFound)?;
    let acked = i64_to_u64(cur);
    if position <= acked {
        tx.commit().map_err(map_sqlite_err)?;
        return Ok(acked);
    }

    let mut in_flight_map = in_flight_subs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let state = in_flight_map
        .entry((sub_id.to_owned(), stream_id.to_owned()))
        .or_default();
    let mut staged = state.clone();
    let next_acked = staged.ack(acked, position);
    tx.execute(
        "UPDATE durable_subscriptions SET acked_pos = ?3
         WHERE subscription_id = ?1 AND stream_id = ?2",
        params![sub_id, stream_id, u64_to_i64(next_acked)],
    )
    .map_err(map_sqlite_err)?;
    tx.commit().map_err(map_sqlite_err)?;
    *state = staged;
    Ok(next_acked)
}

pub(crate) fn compact_stream_in_tx(
    conn: &Connection,
    stream_id: &str,
    retain_from_pos: u64,
    checkpoint: &StreamCheckpoint,
) -> Result<(), DurableError> {
    conn.execute(
        "DELETE FROM durable_stream WHERE stream_id = ?1 AND pos < ?2",
        params![stream_id, u64_to_i64(retain_from_pos)],
    )
    .map_err(map_sqlite_err)?;
    let earliest: i64 = conn
        .query_row(
            "SELECT COALESCE(MIN(pos), ?2) FROM durable_stream WHERE stream_id = ?1",
            params![stream_id, u64_to_i64(retain_from_pos)],
            |r| r.get(0),
        )
        .map_err(map_sqlite_err)?;
    let latest: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(pos), ?2) FROM durable_stream WHERE stream_id = ?1",
            params![stream_id, u64_to_i64(checkpoint.position)],
            |r| r.get(0),
        )
        .map_err(map_sqlite_err)?;
    conn.execute(
        "INSERT INTO durable_stream_meta
         (stream_id, earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(stream_id) DO UPDATE SET
           earliest_pos = excluded.earliest_pos,
           latest_pos = MAX(latest_pos, excluded.latest_pos),
           checkpoint_pos = excluded.checkpoint_pos,
           checkpoint_schema = excluded.checkpoint_schema,
           checkpoint_snapshot = excluded.checkpoint_snapshot",
        params![
            stream_id,
            earliest,
            latest,
            u64_to_i64(checkpoint.position),
            checkpoint.schema_version,
            checkpoint.snapshot,
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(())
}

pub(crate) fn resync_subscription_on_conn(
    conn: &Connection,
    in_flight_subs: &Mutex<BTreeMap<(String, String), SubInFlightTracker>>,
    sub_id: &str,
    stream_id: &str,
    checkpoint_pos: u64,
) -> Result<(), DurableError> {
    let updated = conn
        .execute(
            "UPDATE durable_subscriptions SET acked_pos = ?3
             WHERE subscription_id = ?1 AND stream_id = ?2",
            params![sub_id, stream_id, u64_to_i64(checkpoint_pos)],
        )
        .map_err(map_sqlite_err)?;
    if updated == 0 {
        return Err(DurableError::NotFound);
    }
    let mut map = in_flight_subs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    map.remove(&(sub_id.to_owned(), stream_id.to_owned()));
    Ok(())
}

pub(crate) fn read_stream_after_conn(
    conn: &mut Connection,
    stream_id: &str,
    after_pos: u64,
    limit: usize,
) -> Result<SubscriptionPoll, DurableError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(map_sqlite_err)?;
    let expected_next = after_pos.saturating_add(1);
    let Some(meta) = load_stream_meta(&tx, stream_id)? else {
        return Ok(SubscriptionPoll::Events(Vec::new()));
    };
    let earliest_u64 = i64_to_u64(meta.earliest);
    let latest_u64 = i64_to_u64(meta.latest);
    if earliest_u64 > 0 && expected_next < earliest_u64 {
        let checkpoint = verified_sqlite_gap_checkpoint(&tx, stream_id, meta)?;
        return Ok(SubscriptionPoll::Gap {
            report: GapReport {
                expected_next,
                earliest_available: earliest_u64,
                latest_position: latest_u64,
            },
            checkpoint,
        });
    }
    let mut stmt = tx
        .prepare_cached(
            "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
             FROM durable_stream WHERE stream_id = ?1 AND pos >= ?2 ORDER BY pos ASC LIMIT ?3",
        )
        .map_err(map_sqlite_err)?;
    let events = stmt
        .query_map(
            params![
                stream_id,
                u64_to_i64(expected_next),
                usize_to_i64(limit.max(1))
            ],
            |r| {
                Ok(StreamEvent {
                    stream_id: r.get(0)?,
                    position: i64_to_u64(r.get(1)?),
                    address: r.get(2)?,
                    turn_seq: i64_to_u64(r.get(3)?),
                    schema_version: r.get(4)?,
                    payload: r.get(5)?,
                })
            },
        )
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(SubscriptionPoll::Events(events))
}

pub(crate) fn stream_revision_conn(
    conn: &Connection,
    stream_id: &str,
) -> Result<u64, DurableError> {
    let mut stmt = conn
        .prepare_cached("SELECT latest_pos FROM durable_stream_meta WHERE stream_id = ?1")
        .map_err(map_sqlite_err)?;
    let latest: Option<i64> = stmt
        .query_row(params![stream_id], |r| r.get(0))
        .optional()
        .map_err(map_sqlite_err)?;
    Ok(latest.map_or(0, i64_to_u64))
}

pub(crate) fn install_staging_checkpoint_in_tx(
    conn: &Connection,
    stream_id: &str,
    position: u64,
    schema_version: u32,
    snapshot: Vec<u8>,
) -> Result<VerifiedCheckpoint, DurableError> {
    let prev_gen: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(generation), 0) FROM durable_stream_checkpoints WHERE stream_id = ?1",
            params![stream_id],
            |r| r.get(0),
        )
        .map_err(map_sqlite_err)?;
    let generation = i64_to_u64(prev_gen).saturating_add(1);
    let cp = VerifiedCheckpoint::new(
        stream_id,
        generation,
        position,
        schema_version,
        snapshot,
        CheckpointState::Staging,
    );
    conn.execute(
        "INSERT INTO durable_stream_checkpoints
         (stream_id, generation, position, schema_version, snapshot, crc32, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'staging')",
        params![
            cp.stream_id,
            u64_to_i64(cp.generation),
            u64_to_i64(cp.position),
            cp.schema_version,
            cp.snapshot,
            i64::from(cp.crc32),
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(cp)
}

pub(crate) fn verify_and_promote_checkpoint_on_conn<F>(
    conn: &mut Connection,
    stream_id: &str,
    generation: u64,
    verify_snapshot: F,
) -> Result<VerifiedCheckpoint, DurableError>
where
    F: Fn(u32, &[u8]) -> Result<(), String>,
{
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_sqlite_err)?;
    let staged: VerifiedCheckpoint = tx
        .query_row(
            "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
             FROM durable_stream_checkpoints WHERE stream_id = ?1 AND generation = ?2",
            params![stream_id, u64_to_i64(generation)],
            row_to_checkpoint,
        )
        .optional()
        .map_err(map_sqlite_err)?
        .ok_or(DurableError::NotFound)?;
    let latest = stream_revision_conn(&tx, stream_id)?;
    let active_pos: Option<u64> = tx
        .query_row(
            "SELECT MAX(position) FROM durable_stream_checkpoints
             WHERE stream_id = ?1 AND state = 'active'",
            params![stream_id],
            |r| r.get::<_, Option<i64>>(0),
        )
        .map_err(map_sqlite_err)?
        .map(|p| {
            u64::try_from(p).map_err(|_| {
                StorageError::backend(
                    BackendErrorKind::Corruption,
                    format!("negative active checkpoint position: {p}"),
                )
            })
        })
        .transpose()?;
    validate_checkpoint_promotion(&staged, active_pos, latest)?;
    verify_snapshot(staged.schema_version, &staged.snapshot)
        .map_err(DurableError::CheckpointInvalid)?;
    verify_suffix_contiguous_tx(&tx, stream_id, staged.position, latest)?;

    tx.execute(
        "UPDATE durable_stream_checkpoints SET state = 'superseded'
         WHERE stream_id = ?1 AND state = 'active'",
        params![stream_id],
    )
    .map_err(map_sqlite_err)?;
    tx.execute(
        "UPDATE durable_stream_checkpoints SET state = 'active'
         WHERE stream_id = ?1 AND generation = ?2",
        params![stream_id, u64_to_i64(generation)],
    )
    .map_err(map_sqlite_err)?;
    tx.execute(
        "DELETE FROM durable_stream_checkpoints
         WHERE stream_id = ?1
           AND state = 'superseded'
           AND generation NOT IN (
               SELECT generation FROM durable_stream_checkpoints
               WHERE stream_id = ?1 AND state = 'superseded'
               ORDER BY generation DESC
               LIMIT 2
           )",
        params![stream_id],
    )
    .map_err(map_sqlite_err)?;

    let earliest: i64 = tx
        .query_row(
            "SELECT COALESCE(earliest_pos, 1) FROM durable_stream_meta WHERE stream_id = ?1",
            params![stream_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sqlite_err)?
        .unwrap_or(1);
    tx.execute(
        "INSERT INTO durable_stream_meta
         (stream_id, earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(stream_id) DO UPDATE SET
           checkpoint_pos = excluded.checkpoint_pos,
           checkpoint_schema = excluded.checkpoint_schema,
           checkpoint_snapshot = excluded.checkpoint_snapshot",
        params![
            stream_id,
            earliest,
            u64_to_i64(latest),
            u64_to_i64(staged.position),
            staged.schema_version,
            staged.snapshot,
        ],
    )
    .map_err(map_sqlite_err)?;

    tx.commit().map_err(map_sqlite_err)?;
    Ok(VerifiedCheckpoint {
        state: CheckpointState::Active,
        ..staged
    })
}

pub(crate) fn prune_stream_with_policy_on_conn(
    conn: &mut Connection,
    stream_id: &str,
    retain_from_pos: u64,
    policy: RetentionPolicy,
    mut on_batch_committed: impl FnMut(),
) -> Result<CompactionReport, DurableError> {
    let batch_limit = policy.prune_batch_size.max(1);
    let mut total_pruned = 0usize;
    let mut any_retained_by_audit = false;
    let mut any_retained_by_subscribers = false;

    loop {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        let (active_cp, plan) =
            compute_sqlite_prune_boundary(&tx, stream_id, retain_from_pos, policy)?;
        any_retained_by_audit |= plan.retained_by_audit;
        any_retained_by_subscribers |= plan.retained_by_subscribers;
        let effective = plan.effective_retain_from;

        let batch_positions: Vec<i64> = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT pos FROM durable_stream
                     WHERE stream_id = ?1 AND pos < ?2
                     ORDER BY pos ASC LIMIT ?3",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map(
                params![stream_id, u64_to_i64(effective), usize_to_i64(batch_limit)],
                |r| r.get::<_, i64>(0),
            )
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
        };
        if batch_positions.is_empty() {
            let cur_earliest: i64 = tx
                .query_row(
                    "SELECT COALESCE(MIN(pos), ?2) FROM durable_stream WHERE stream_id = ?1",
                    params![stream_id, u64_to_i64(effective)],
                    |r| r.get(0),
                )
                .map_err(map_sqlite_err)?;
            tx.execute(
                "UPDATE durable_stream_meta SET earliest_pos = MAX(earliest_pos, ?2) WHERE stream_id = ?1",
                params![stream_id, cur_earliest],
            )
            .map_err(map_sqlite_err)?;
            let persisted_earliest: i64 = tx
                .query_row(
                    "SELECT earliest_pos FROM durable_stream_meta WHERE stream_id = ?1",
                    params![stream_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sqlite_err)?
                .unwrap_or(cur_earliest);
            tx.commit().map_err(map_sqlite_err)?;
            return Ok(CompactionReport {
                checkpoint_generation: active_cp.generation,
                checkpoint_position: active_cp.position,
                pruned_events: total_pruned,
                earliest_pos: i64_to_u64(persisted_earliest),
                retained_by_audit: any_retained_by_audit,
                retained_by_subscribers: any_retained_by_subscribers,
            });
        }
        let max_in_batch = *batch_positions.last().expect("non-empty batch");
        let deleted = tx
            .execute(
                "DELETE FROM durable_stream WHERE stream_id = ?1 AND pos <= ?2",
                params![stream_id, max_in_batch],
            )
            .map_err(map_sqlite_err)?;
        let next_earliest: i64 = tx
            .query_row(
                "SELECT COALESCE(MIN(pos), ?2) FROM durable_stream WHERE stream_id = ?1",
                params![stream_id, max_in_batch.saturating_add(1)],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE durable_stream_meta SET earliest_pos = MAX(earliest_pos, ?2) WHERE stream_id = ?1",
            params![stream_id, next_earliest],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        total_pruned += deleted;
        on_batch_committed();
    }
}

pub(crate) fn load_stream_range_conn(
    conn: &mut Connection,
    stream_id: &str,
) -> Result<(u64, u64, Vec<StreamEvent>), DurableError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(map_sqlite_err)?;
    let Some(meta) = load_stream_meta(&tx, stream_id)? else {
        return Ok((0, 0, Vec::new()));
    };
    let events = load_stream_events_conn(&tx, stream_id)?;
    Ok((i64_to_u64(meta.earliest), i64_to_u64(meta.latest), events))
}

pub(crate) fn load_replay_snapshot_conn(
    conn: &mut Connection,
    stream_id: &str,
) -> Result<ReplaySnapshot, DurableError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(map_sqlite_err)?;
    let checkpoints = load_checkpoints_conn(&tx, stream_id)?;
    let Some(meta) = load_stream_meta(&tx, stream_id)? else {
        return Ok(ReplaySnapshot {
            checkpoints,
            earliest_pos: 0,
            latest_pos: 0,
            events: Vec::new(),
        });
    };
    let events = load_stream_events_conn(&tx, stream_id)?;
    Ok(ReplaySnapshot {
        checkpoints,
        earliest_pos: i64_to_u64(meta.earliest),
        latest_pos: i64_to_u64(meta.latest),
        events,
    })
}

pub(crate) fn domain_operation_conn(
    conn: &Connection,
    op_key: &str,
) -> Result<Option<Vec<u8>>, DurableError> {
    let mut stmt = conn
        .prepare_cached("SELECT result_bytes FROM durable_domain_ops WHERE op_key = ?1")
        .map_err(map_sqlite_err)?;
    stmt.query_row(params![op_key], |r| r.get(0))
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
}

pub(crate) fn upsert_schedule_in_tx(
    conn: &Connection,
    spec: &ScheduleSpec,
) -> Result<ScheduleRecord, DurableError> {
    apply_schedule_op_tx(conn, &ScheduleOp::Upsert(spec.clone()))?;
    load_schedule_tx(conn, &spec.schedule_id)?.ok_or(DurableError::NotFound)
}

pub(crate) fn cancel_schedule_in_tx(
    conn: &Connection,
    schedule_id: &str,
) -> Result<bool, DurableError> {
    let changed = conn
        .execute(
            "UPDATE durable_timers SET active = 0 WHERE schedule_id = ?1 AND active = 1",
            params![schedule_id],
        )
        .map_err(map_sqlite_err)?;
    Ok(changed > 0)
}

pub(crate) fn schedule_conn(
    conn: &Connection,
    schedule_id: &str,
) -> Result<Option<ScheduleRecord>, DurableError> {
    load_schedule_tx(conn, schedule_id)
}

pub(crate) fn list_pending_schedules_conn(
    conn: &Connection,
) -> Result<Vec<ScheduleRecord>, DurableError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                    payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                    inbox_capacity, active, unknown_preserved
             FROM durable_timers WHERE active = 1
             ORDER BY next_run_ms ASC, schedule_id ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map([], row_to_schedule)
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

pub(crate) fn claim_due_s4_in_tx(
    conn: &Connection,
    schedule_id: &str,
    expected_generation: u64,
    expected_next_run_ms: u64,
    now: u64,
) -> Result<Vec<DueOccurrence>, DurableError> {
    let Some(rec) = load_schedule_tx(conn, schedule_id)? else {
        return Ok(Vec::new());
    };
    if !rec.active
        || rec.generation != expected_generation
        || rec.next_run_ms != expected_next_run_ms
        || now < rec.next_run_ms
    {
        return Ok(Vec::new());
    }
    let Some(plan) = compute_advance_plan(&rec, now) else {
        return Ok(Vec::new());
    };
    let updated = conn
        .execute(
            "UPDATE durable_timers
             SET occurrence_seq = ?4, next_run_ms = ?5, active = ?6, unknown_preserved = 0
             WHERE schedule_id = ?1 AND generation = ?2 AND next_run_ms = ?3 AND active = 1",
            params![
                schedule_id,
                u64_to_i64(expected_generation),
                u64_to_i64(expected_next_run_ms),
                u64_to_i64(plan.next_occurrence_seq),
                u64_to_i64(plan.next_run_ms),
                i64::from(plan.next_active),
            ],
        )
        .map_err(map_sqlite_err)?;
    if updated == 0 {
        return Ok(Vec::new());
    }
    Ok(plan.occurrences)
}

pub(crate) fn claim_all_due_s4_in_tx(
    conn: &Connection,
    known_handlers: &BTreeSet<String>,
    now: u64,
) -> Result<Vec<DueOccurrence>, DurableError> {
    let due = load_due_schedules_tx(conn, now)?;
    let mut claimed = Vec::new();
    for rec in due {
        if !known_handlers.contains(&rec.handler_name) {
            conn.execute(
                "UPDATE durable_timers SET unknown_preserved = 1 WHERE schedule_id = ?1",
                params![rec.schedule_id],
            )
            .map_err(map_sqlite_err)?;
            continue;
        }
        let Some(plan) = compute_advance_plan(&rec, now) else {
            continue;
        };
        conn.execute(
            "UPDATE durable_timers
             SET occurrence_seq = ?2, next_run_ms = ?3, active = ?4, unknown_preserved = 0
             WHERE schedule_id = ?1 AND generation = ?5 AND active = 1",
            params![
                rec.schedule_id,
                u64_to_i64(plan.next_occurrence_seq),
                u64_to_i64(plan.next_run_ms),
                i64::from(plan.next_active),
                u64_to_i64(rec.generation),
            ],
        )
        .map_err(map_sqlite_err)?;
        claimed.extend(plan.occurrences);
    }
    Ok(claimed)
}

pub(crate) fn admit_schedule_msg5_in_tx(
    conn: &Connection,
    schedule_id: &str,
    expected_generation: u64,
    known_handlers: Option<&BTreeSet<String>>,
    now: u64,
) -> Result<Vec<DueOccurrence>, DurableError> {
    let Some(rec) = load_schedule_tx(conn, schedule_id)? else {
        return Ok(Vec::new());
    };
    if !rec.active || rec.generation != expected_generation || now < rec.next_run_ms {
        return Ok(Vec::new());
    }
    admit_one_schedule_tx(conn, &rec, now, known_handlers)
}

pub(crate) fn admit_due_msg5_on_conn(
    conn: &mut Connection,
    known_handlers: Option<&BTreeSet<String>>,
    now: u64,
    mut before_commit: impl FnMut(),
    mut after_commit: impl FnMut(),
) -> Result<AdmitDueReport, DurableError> {
    let due_ids: Vec<String> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT schedule_id FROM durable_timers
                 WHERE active = 1 AND next_run_ms <= ?1
                 ORDER BY next_run_ms ASC, schedule_id ASC",
            )
            .map_err(map_sqlite_err)?;
        stmt.query_map(params![u64_to_i64(now)], |r| r.get::<_, String>(0))
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
    };

    let mut report = AdmitDueReport::default();
    for schedule_id in due_ids {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let Some(rec) = load_schedule_tx(&tx, &schedule_id)? else {
            continue;
        };
        if !rec.active || now < rec.next_run_ms {
            continue;
        }
        match admit_one_schedule_tx(&tx, &rec, now, known_handlers) {
            Ok(batch) => {
                before_commit();
                tx.commit().map_err(map_sqlite_err)?;
                after_commit();
                report.admitted.extend(batch);
            }
            Err(DurableError::InboxFull) => {
                drop(tx);
                report.deferred_full.push(schedule_id);
            }
            Err(other) => return Err(other),
        }
    }
    Ok(report)
}

fn apply_turn_commit_tx(
    tx: &Connection,
    address: &str,
    head_seq: i64,
    expected_seq: u64,
    now: i64,
    kind: TurnCommitKind,
) -> Result<(AckStatus, &'static str, Option<Vec<u8>>), DurableError> {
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
                let mut stmt = tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO durable_domain_ops (op_key, result_bytes) VALUES (?1, ?2)",
                    )
                    .map_err(map_sqlite_err)?;
                let inserted = stmt
                    .execute(params![op_key, op_val])
                    .map_err(map_sqlite_err)?;
                if inserted == 0 {
                    return Err(DurableError::DuplicateOperationKey);
                }
            }
            {
                let mut upd = tx
                    .prepare_cached(
                        "UPDATE durable_actors
                         SET schema_version = ?2, revision = revision + 1, snapshot = ?3,
                             completed_seq = ?4, updated_at_ms = ?5
                         WHERE address = ?1",
                    )
                    .map_err(map_sqlite_err)?;
                upd.execute(params![
                    address,
                    schema_version,
                    next_snapshot,
                    head_seq,
                    now
                ])
                .map_err(map_sqlite_err)?;
            }
            for fact in facts {
                append_stream_fact(
                    tx,
                    &fact.stream_id,
                    address,
                    head_seq,
                    fact.schema_version,
                    &fact.payload,
                )?;
            }
            if !effects.is_empty() {
                let mut ins = tx
                    .prepare_cached(
                        "INSERT INTO durable_outbox
                         (address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', NULL, 0, 0, 0, NULL)",
                    )
                    .map_err(map_sqlite_err)?;
                for (index, spec) in effects.into_iter().enumerate() {
                    ins.execute(params![
                        address,
                        head_seq,
                        usize_to_i64(index),
                        spec.target,
                        spec.payload,
                        i64::from(spec.idempotent),
                    ])
                    .map_err(map_sqlite_err)?;
                }
            }
            Ok((
                AckStatus::Committed { seq: expected_seq },
                "committed",
                cached_reply,
            ))
        }
        TurnCommitKind::Reject { cached_rejection } => {
            let mut upd = tx
                .prepare_cached(
                    "UPDATE durable_actors SET completed_seq = ?2, updated_at_ms = ?3 WHERE address = ?1",
                )
                .map_err(map_sqlite_err)?;
            upd.execute(params![address, head_seq, now])
                .map_err(map_sqlite_err)?;
            Ok((
                AckStatus::Rejected { seq: expected_seq },
                "rejected",
                Some(cached_rejection),
            ))
        }
    }
}

fn verify_owner_tx(
    tx: &Connection,
    address: &str,
    owner_id: &str,
    owner_epoch: u64,
) -> Result<(), DurableError> {
    let mut stmt = tx
        .prepare_cached("SELECT owner_id, owner_epoch FROM durable_actors WHERE address = ?1")
        .map_err(map_sqlite_err)?;
    let row: Option<(String, i64)> = stmt
        .query_row(params![address], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(map_sqlite_err)?;
    let Some((cur_owner, cur_epoch)) = row else {
        return Err(DurableError::StaleOwner);
    };
    if cur_owner != owner_id || i64_to_u64(cur_epoch) != owner_epoch {
        return Err(DurableError::StaleOwner);
    }
    Ok(())
}

fn append_stream_fact(
    tx: &Connection,
    stream_id: &str,
    address: &str,
    turn_seq: i64,
    schema_version: u32,
    payload: &[u8],
) -> Result<u64, DurableError> {
    let cur_meta: Option<(i64, i64)> = {
        let mut sel = tx
            .prepare_cached(
                "SELECT earliest_pos, latest_pos FROM durable_stream_meta WHERE stream_id = ?1",
            )
            .map_err(map_sqlite_err)?;
        sel.query_row(params![stream_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(map_sqlite_err)?
    };
    let (earliest, next_pos) = match cur_meta {
        Some((e, l)) => (if e == 0 { l + 1 } else { e }, l + 1),
        None => (1, 1),
    };
    {
        let mut ins = tx
            .prepare_cached(
                "INSERT INTO durable_stream (stream_id, pos, address, turn_seq, schema_version, fact_bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(map_sqlite_err)?;
        ins.execute(params![
            stream_id,
            next_pos,
            address,
            turn_seq,
            schema_version,
            payload
        ])
        .map_err(map_sqlite_err)?;
    }
    {
        let mut upsert = tx
            .prepare_cached(
                "INSERT INTO durable_stream_meta (stream_id, earliest_pos, latest_pos)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(stream_id) DO UPDATE SET earliest_pos = ?2, latest_pos = ?3",
            )
            .map_err(map_sqlite_err)?;
        upsert
            .execute(params![stream_id, earliest, next_pos])
            .map_err(map_sqlite_err)?;
    }
    Ok(i64_to_u64(next_pos))
}

fn row_to_inbox(r: &Row<'_>) -> SqlResult<InboxEntry> {
    let exhausted: i64 = r.get(8)?;
    Ok(InboxEntry {
        address: r.get(0)?,
        seq: i64_to_u64(r.get(1)?),
        receipt_key: r.get(2)?,
        codec: r.get(3)?,
        payload: r.get(4)?,
        attempts: r.get(5)?,
        next_retry_ms: i64_to_u64(r.get(6)?),
        last_error: r.get(7)?,
        exhausted: exhausted != 0,
    })
}

fn row_to_outbox(r: &Row<'_>) -> SqlResult<OutboxRecord> {
    let idempotent: i64 = r.get(5)?;
    let status_str: String = r.get(6)?;
    let status = match status_str.as_str() {
        "claimed" => EffectStatus::Claimed,
        "delivered" => EffectStatus::Delivered,
        "unknown" => EffectStatus::Unknown,
        "failed" => EffectStatus::Failed,
        _ => EffectStatus::Pending,
    };
    Ok(OutboxRecord {
        id: DurableEffectId {
            address: r.get(0)?,
            seq: i64_to_u64(r.get(1)?),
            index: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
        },
        target: r.get(3)?,
        payload: r.get(4)?,
        idempotent: idempotent != 0,
        status,
        claim_owner: r.get(7)?,
        claim_epoch: i64_to_u64(r.get(8)?),
        attempts: r.get(9)?,
        next_retry_ms: i64_to_u64(r.get(10)?),
        last_error: r.get(11)?,
    })
}

fn decode_receipt_status(status: &str, seq: u64) -> AckStatus {
    match status {
        "committed" => AckStatus::Committed { seq },
        "rejected" => AckStatus::Rejected { seq },
        _ => AckStatus::Accepted {
            level: AdmissionLevel::LocalDisk,
            seq,
        },
    }
}

const DURABLE_SCHEMA_SQL: &str = "CREATE TABLE IF NOT EXISTS durable_actors (
    address TEXT PRIMARY KEY NOT NULL,
    schema_version INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    owner_id TEXT NOT NULL,
    owner_epoch INTEGER NOT NULL,
    snapshot BLOB NOT NULL,
    completed_seq INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS durable_inbox (
    address TEXT NOT NULL,
    seq INTEGER NOT NULL,
    receipt_key TEXT NOT NULL,
    codec TEXT NOT NULL,
    payload BLOB NOT NULL,
    attempts INTEGER NOT NULL,
    next_retry_ms INTEGER NOT NULL,
    last_error TEXT,
    exhausted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (address, seq)
);
CREATE TABLE IF NOT EXISTS durable_receipts (
    receipt_key TEXT PRIMARY KEY NOT NULL,
    address TEXT NOT NULL,
    payload_bytes BLOB NOT NULL,
    seq INTEGER NOT NULL,
    status TEXT NOT NULL,
    cached_outcome BLOB,
    source_stream TEXT,
    source_id INTEGER,
    completed_at_ms INTEGER,
    expires_at_ms INTEGER
);
CREATE TABLE IF NOT EXISTS durable_outbox (
    address TEXT NOT NULL,
    seq INTEGER NOT NULL,
    idx INTEGER NOT NULL,
    target TEXT NOT NULL,
    payload BLOB NOT NULL,
    idempotent INTEGER NOT NULL,
    status TEXT NOT NULL,
    claim_owner TEXT,
    claim_epoch INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    next_retry_ms INTEGER NOT NULL,
    last_error TEXT,
    PRIMARY KEY (address, seq, idx)
);
CREATE TABLE IF NOT EXISTS durable_domain_ops (
    op_key TEXT PRIMARY KEY NOT NULL,
    result_bytes BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS durable_stream (
    stream_id TEXT NOT NULL,
    pos INTEGER NOT NULL,
    address TEXT NOT NULL,
    turn_seq INTEGER NOT NULL,
    schema_version INTEGER NOT NULL,
    fact_bytes BLOB NOT NULL,
    PRIMARY KEY (stream_id, pos)
);
CREATE TABLE IF NOT EXISTS durable_stream_meta (
    stream_id TEXT PRIMARY KEY NOT NULL,
    earliest_pos INTEGER NOT NULL,
    latest_pos INTEGER NOT NULL,
    checkpoint_pos INTEGER,
    checkpoint_schema INTEGER,
    checkpoint_snapshot BLOB
);
CREATE TABLE IF NOT EXISTS durable_subscriptions (
    subscription_id TEXT NOT NULL,
    stream_id TEXT NOT NULL,
    acked_pos INTEGER NOT NULL,
    max_in_flight INTEGER NOT NULL,
    PRIMARY KEY (subscription_id, stream_id)
);
CREATE TABLE IF NOT EXISTS durable_ingress_cursor (
    source_stream TEXT PRIMARY KEY NOT NULL,
    confirmed_offset INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS durable_stream_checkpoints (
    stream_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    position INTEGER NOT NULL,
    schema_version INTEGER NOT NULL,
    snapshot BLOB NOT NULL,
    crc32 INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('staging', 'active', 'superseded')),
    PRIMARY KEY (stream_id, generation)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_durable_stream_checkpoints_one_active
    ON durable_stream_checkpoints(stream_id)
    WHERE state = 'active';
CREATE TABLE IF NOT EXISTS durable_timers (
    schedule_id TEXT PRIMARY KEY NOT NULL,
    generation INTEGER NOT NULL,
    occurrence_seq INTEGER NOT NULL,
    target_address TEXT NOT NULL,
    handler_name TEXT NOT NULL,
    codec TEXT NOT NULL,
    payload BLOB NOT NULL,
    next_run_ms INTEGER NOT NULL,
    interval_ms INTEGER,
    late_max_ms INTEGER,
    missed_policy TEXT NOT NULL,
    inbox_capacity INTEGER NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    unknown_preserved INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_durable_receipts_status_exp
    ON durable_receipts(status, expires_at_ms);
CREATE INDEX IF NOT EXISTS idx_durable_outbox_status_order
    ON durable_outbox(status, address, seq, idx);
CREATE INDEX IF NOT EXISTS idx_durable_timers_active_next
    ON durable_timers(active, next_run_ms, schedule_id);
CREATE INDEX IF NOT EXISTS idx_durable_inbox_exhausted
    ON durable_inbox(exhausted, address, seq);";

pub(crate) fn migrate_durable_schema(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(DURABLE_SCHEMA_SQL)
        .map_err(map_sqlite_err)?;
    Ok(())
}

impl StreamMetaRow {
    fn into_checkpoint(self) -> Option<StreamCheckpoint> {
        match (self.cp_pos, self.cp_schema, self.cp_snap) {
            (Some(p), Some(s), Some(snap)) => Some(StreamCheckpoint {
                position: i64_to_u64(p),
                schema_version: s,
                snapshot: snap,
            }),
            _ => None,
        }
    }
}

fn load_stream_meta(
    conn: &Connection,
    stream_id: &str,
) -> Result<Option<StreamMetaRow>, DurableError> {
    conn.query_row(
        "SELECT earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot
         FROM durable_stream_meta WHERE stream_id = ?1",
        params![stream_id],
        |r| {
            Ok(StreamMetaRow {
                earliest: r.get(0)?,
                latest: r.get(1)?,
                cp_pos: r.get(2)?,
                cp_schema: r.get(3)?,
                cp_snap: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(map_sqlite_err)
    .map_err(DurableError::Storage)
}

fn u64_to_i64(val: u64) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

fn i64_to_u64(val: i64) -> u64 {
    u64::try_from(val).unwrap_or(0)
}

fn usize_to_i64(val: usize) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

fn apply_schedule_op_tx(tx: &Connection, op: &ScheduleOp) -> Result<(), DurableError> {
    match op {
        ScheduleOp::Upsert(spec) => {
            let prev_gen: Option<i64> = tx
                .query_row(
                    "SELECT generation FROM durable_timers WHERE schedule_id = ?1",
                    params![spec.schedule_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sqlite_err)?;
            let next_gen = prev_gen.map_or(1, |g| g.saturating_add(1));
            let interval_ms = match spec.recurrence {
                Recurrence::OneShot => None,
                Recurrence::Every { interval_ms } => Some(u64_to_i64(interval_ms.max(1))),
            };
            let late_max_ms = match spec.late_policy {
                LatePolicy::FireImmediately => None,
                LatePolicy::ExpireAfter { max_lateness_ms } => Some(u64_to_i64(max_lateness_ms)),
            };
            let missed = encode_missed_policy(spec.missed_policy);
            tx.execute(
                "INSERT INTO durable_timers
                 (schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                  payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                  inbox_capacity, active, unknown_preserved)
                 VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, 0)
                 ON CONFLICT(schedule_id) DO UPDATE SET
                   generation = excluded.generation,
                   occurrence_seq = 0,
                   target_address = excluded.target_address,
                   handler_name = excluded.handler_name,
                   codec = excluded.codec,
                   payload = excluded.payload,
                   next_run_ms = excluded.next_run_ms,
                   interval_ms = excluded.interval_ms,
                   late_max_ms = excluded.late_max_ms,
                   missed_policy = excluded.missed_policy,
                   inbox_capacity = excluded.inbox_capacity,
                   active = 1,
                   unknown_preserved = 0",
                params![
                    spec.schedule_id,
                    next_gen,
                    spec.target_address,
                    spec.handler_name,
                    spec.codec,
                    spec.payload,
                    u64_to_i64(spec.due_at_ms),
                    interval_ms,
                    late_max_ms,
                    missed,
                    usize_to_i64(spec.inbox_capacity.max(1)),
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        ScheduleOp::Cancel { schedule_id } => {
            tx.execute(
                "UPDATE durable_timers SET active = 0 WHERE schedule_id = ?1",
                params![schedule_id],
            )
            .map_err(map_sqlite_err)?;
        }
    }
    Ok(())
}

fn load_schedule_tx(
    tx: &Connection,
    schedule_id: &str,
) -> Result<Option<ScheduleRecord>, DurableError> {
    let mut stmt = tx
        .prepare_cached(
            "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                    payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                    inbox_capacity, active, unknown_preserved
             FROM durable_timers WHERE schedule_id = ?1",
        )
        .map_err(map_sqlite_err)?;
    stmt.query_row(params![schedule_id], row_to_schedule)
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
}

fn load_due_schedules_tx(
    tx: &Connection,
    now_ms: u64,
) -> Result<Vec<ScheduleRecord>, DurableError> {
    let mut stmt = tx
        .prepare_cached(
            "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                    payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                    inbox_capacity, active, unknown_preserved
             FROM durable_timers
             WHERE active = 1 AND next_run_ms <= ?1
             ORDER BY next_run_ms ASC, schedule_id ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![u64_to_i64(now_ms)], row_to_schedule)
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

fn admit_one_schedule_tx(
    tx: &Connection,
    rec: &ScheduleRecord,
    now_ms: u64,
    known_handlers: Option<&BTreeSet<String>>,
) -> Result<Vec<DueOccurrence>, DurableError> {
    if let Some(known) = known_handlers
        && !known.contains(&rec.handler_name)
    {
        tx.execute(
            "UPDATE durable_timers SET unknown_preserved = 1 WHERE schedule_id = ?1",
            params![rec.schedule_id],
        )
        .map_err(map_sqlite_err)?;
        return Ok(Vec::new());
    }
    let Some(plan) = compute_advance_plan(rec, now_ms) else {
        return Ok(Vec::new());
    };
    let mut admitted = Vec::with_capacity(plan.occurrences.len());
    for mut occ in plan.occurrences {
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM durable_receipts WHERE receipt_key = ?1",
                params![occ.occurrence_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if let Some(seq) = existing_seq {
            occ.admitted_seq = Some(i64_to_u64(seq));
            admitted.push(occ);
            continue;
        }
        let queued_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM durable_inbox WHERE address = ?1",
                params![occ.target_address],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        if usize::try_from(queued_count).unwrap_or(usize::MAX) >= rec.inbox_capacity.max(1) {
            return Err(DurableError::InboxFull);
        }
        let completed_seq: i64 = tx
            .query_row(
                "SELECT completed_seq FROM durable_actors WHERE address = ?1",
                params![occ.target_address],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .unwrap_or(0);
        let max_inbox_seq: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM durable_inbox WHERE address = ?1",
                params![occ.target_address],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        let next_seq = completed_seq.max(max_inbox_seq).saturating_add(1);
        let envelope_bytes = ScheduledCommandEnvelope::from_occurrence(&occ).encode_bytes()?;
        tx.execute(
            "INSERT INTO durable_inbox
             (address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, NULL, 0)",
            params![
                occ.target_address,
                next_seq,
                occ.occurrence_id,
                SCHEDULE_INBOX_CODEC,
                envelope_bytes,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO durable_receipts
             (receipt_key, address, payload_bytes, seq, status, cached_outcome, source_stream, source_id, completed_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'accepted', NULL, NULL, NULL, NULL, NULL)",
            params![occ.occurrence_id, occ.target_address, envelope_bytes, next_seq],
        )
        .map_err(map_sqlite_err)?;
        occ.admitted_seq = Some(i64_to_u64(next_seq));
        admitted.push(occ);
    }
    tx.execute(
        "UPDATE durable_timers
         SET occurrence_seq = ?2, next_run_ms = ?3, active = ?4, unknown_preserved = 0
         WHERE schedule_id = ?1 AND generation = ?5",
        params![
            rec.schedule_id,
            u64_to_i64(plan.next_occurrence_seq),
            u64_to_i64(plan.next_run_ms),
            i64::from(plan.next_active),
            u64_to_i64(rec.generation),
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(admitted)
}

fn row_to_schedule(r: &Row<'_>) -> SqlResult<ScheduleRecord> {
    let interval_opt: Option<i64> = r.get(8)?;
    let late_opt: Option<i64> = r.get(9)?;
    let missed_str: String = r.get(10)?;
    let active_i64: i64 = r.get(12)?;
    let unknown_i64: i64 = r.get(13)?;
    let missed_policy = decode_missed_policy(&missed_str)
        .map_err(|err| SqlError::FromSqlConversionFailure(10, SqlType::Text, Box::new(err)))?;
    Ok(ScheduleRecord {
        schedule_id: r.get(0)?,
        generation: i64_to_u64(r.get(1)?),
        occurrence_seq: i64_to_u64(r.get(2)?),
        target_address: r.get(3)?,
        handler_name: r.get(4)?,
        codec: r.get(5)?,
        payload: r.get(6)?,
        next_run_ms: i64_to_u64(r.get(7)?),
        recurrence: match interval_opt {
            Some(ms) => Recurrence::Every {
                interval_ms: i64_to_u64(ms).max(1),
            },
            None => Recurrence::OneShot,
        },
        late_policy: match late_opt {
            Some(ms) => LatePolicy::ExpireAfter {
                max_lateness_ms: i64_to_u64(ms),
            },
            None => LatePolicy::FireImmediately,
        },
        missed_policy,
        inbox_capacity: usize::try_from(r.get::<_, i64>(11)?).unwrap_or(1).max(1),
        active: active_i64 != 0,
        unknown_handler_preserved: unknown_i64 != 0,
    })
}

fn verify_suffix_contiguous_tx(
    tx: &Connection,
    stream_id: &str,
    checkpoint_pos: u64,
    latest: u64,
) -> Result<(), DurableError> {
    let mut stmt = tx
        .prepare(
            "SELECT pos FROM durable_stream WHERE stream_id = ?1 AND pos > ?2 ORDER BY pos ASC",
        )
        .map_err(map_sqlite_err)?;
    let mut expected = checkpoint_pos.saturating_add(1);
    let rows = stmt
        .query_map(params![stream_id, u64_to_i64(checkpoint_pos)], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(map_sqlite_err)?;
    for row in rows {
        let pos = i64_to_u64(row.map_err(map_sqlite_err)?);
        if pos != expected {
            return Err(DurableError::CheckpointInvalid(format!(
                "suffix gap before promotion: expected {expected}, found {pos}"
            )));
        }
        expected = expected.saturating_add(1);
    }
    if expected <= latest {
        return Err(DurableError::CheckpointInvalid(format!(
            "incomplete suffix before promotion: expected through {latest}, reached {}",
            expected.saturating_sub(1)
        )));
    }
    Ok(())
}

pub(crate) fn load_checkpoints_conn(
    conn: &Connection,
    stream_id: &str,
) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
    let mut stmt = conn
        .prepare(
            "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
             FROM durable_stream_checkpoints WHERE stream_id = ?1 ORDER BY generation ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![stream_id], row_to_checkpoint)
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

fn load_stream_events_conn(
    conn: &Connection,
    stream_id: &str,
) -> Result<Vec<StreamEvent>, DurableError> {
    let mut stmt = conn
        .prepare(
            "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
             FROM durable_stream WHERE stream_id = ?1 ORDER BY pos ASC",
        )
        .map_err(map_sqlite_err)?;
    let events = stmt
        .query_map(params![stream_id], |r| {
            Ok(StreamEvent {
                stream_id: r.get(0)?,
                position: i64_to_u64(r.get(1)?),
                address: r.get(2)?,
                turn_seq: i64_to_u64(r.get(3)?),
                schema_version: r.get(4)?,
                payload: r.get(5)?,
            })
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(events)
}

fn verified_sqlite_gap_checkpoint(
    conn: &Connection,
    stream_id: &str,
    meta: StreamMetaRow,
) -> Result<Option<StreamCheckpoint>, DurableError> {
    let active_cp: Option<VerifiedCheckpoint> = conn
        .query_row(
            "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
             FROM durable_stream_checkpoints
             WHERE stream_id = ?1 AND state = 'active'
             ORDER BY generation DESC LIMIT 1",
            params![stream_id],
            row_to_checkpoint,
        )
        .optional()
        .map_err(map_sqlite_err)?;
    if let Some(active) = active_cp {
        if !active.verify_integrity() {
            return Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!(
                    "active checkpoint generation {} for stream {stream_id:?} failed CRC32 verification on gap resync",
                    active.generation
                ),
            )));
        }
        let expected_cp = active.to_stream_checkpoint();
        if let Some(meta_cp) = meta.into_checkpoint()
            && meta_cp != expected_cp
        {
            return Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!(
                    "stream metadata checkpoint disagrees with verified active checkpoint for {stream_id:?}"
                ),
            )));
        }
        return Ok(Some(expected_cp));
    }
    Ok(meta.into_checkpoint())
}

fn compute_sqlite_prune_boundary(
    tx: &Connection,
    stream_id: &str,
    retain_from_pos: u64,
    policy: RetentionPolicy,
) -> Result<(VerifiedCheckpoint, PruneBoundaryPlan), DurableError> {
    let active_cp: VerifiedCheckpoint = tx
        .query_row(
            "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
             FROM durable_stream_checkpoints
             WHERE stream_id = ?1 AND state = 'active'
             ORDER BY generation DESC LIMIT 1",
            params![stream_id],
            row_to_checkpoint,
        )
        .optional()
        .map_err(map_sqlite_err)?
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
    let min_sub_acked: Option<u64> = match policy.subscriber_mode {
        SubscriberRetentionMode::BlockActive => tx
            .query_row(
                "SELECT MIN(acked_pos) FROM durable_subscriptions WHERE stream_id = ?1",
                params![stream_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .map_err(map_sqlite_err)?
            .map(i64_to_u64),
        SubscriberRetentionMode::AllowResyncWithCheckpoint => None,
    };
    let plan = compute_prune_boundary(active_cp.position, retain_from_pos, policy, min_sub_acked);
    Ok((active_cp, plan))
}

fn row_to_checkpoint(r: &Row<'_>) -> SqlResult<VerifiedCheckpoint> {
    let stream_id: String = r.get(0)?;
    let gen_i64: i64 = r.get(1)?;
    let generation = u64::try_from(gen_i64).map_err(|_| {
        SqlError::FromSqlConversionFailure(
            1,
            SqlType::Integer,
            Box::new(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("negative checkpoint generation: {gen_i64}"),
            )),
        )
    })?;
    let pos_i64: i64 = r.get(2)?;
    let position = u64::try_from(pos_i64).map_err(|_| {
        SqlError::FromSqlConversionFailure(
            2,
            SqlType::Integer,
            Box::new(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("negative checkpoint position: {pos_i64}"),
            )),
        )
    })?;
    let schema_version: u32 = r.get(3)?;
    let snapshot: Vec<u8> = r.get(4)?;
    let crc_i64: i64 = r.get(5)?;
    let crc32 = u32::try_from(crc_i64).map_err(|_| {
        SqlError::FromSqlConversionFailure(
            5,
            SqlType::Integer,
            Box::new(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("out-of-range checkpoint crc32: {crc_i64}"),
            )),
        )
    })?;
    let state_str: String = r.get(6)?;
    let state = match state_str.as_str() {
        "staging" => CheckpointState::Staging,
        "active" => CheckpointState::Active,
        "superseded" => CheckpointState::Superseded,
        other => {
            return Err(SqlError::FromSqlConversionFailure(
                6,
                SqlType::Text,
                Box::new(StorageError::backend(
                    BackendErrorKind::Corruption,
                    format!("unknown checkpoint state: {other:?}"),
                )),
            ));
        }
    };
    Ok(VerifiedCheckpoint {
        stream_id,
        generation,
        position,
        schema_version,
        snapshot,
        crc32,
        state,
    })
}

/// Async [`DurableHost`] adapter over [`SqliteDurableHost`].
///
/// # Blocking
/// Every returned future is lazy (constructing and dropping a future without polling
/// performs zero database side effects) and executes synchronous SQLite WAL I/O on the
/// polling thread once `.await`ed. Callers running on latency-sensitive async executors
/// with large batches or slow disks should dispatch calls onto a dedicated blocking pool.
#[expect(
    clippy::unused_async_trait_impl,
    reason = "futures must stay lazy so dropping an unpolled DurableHost future executes zero side effects"
)]
impl<C: Clock> DurableHost for SqliteDurableHost<C> {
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
        self.peek_head(address)
    }

    async fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        self.actor(address)
    }

    async fn list_actor_addresses(&self, prefix: &str) -> Result<Vec<String>, DurableError> {
        self.list_actor_addresses(prefix)
    }

    async fn receipt(&self, receipt_key: &str) -> Result<Option<DurableReceipt>, DurableError> {
        self.receipt(receipt_key)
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
        self.outbox_for(address)
    }

    async fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> Result<(), DurableError> {
        self.confirm_source_offset(source_stream, confirmed_offset)
    }

    async fn confirmed_source_offset(&self, source_stream: &str) -> Result<i64, DurableError> {
        self.confirmed_source_offset(source_stream)
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        self.prune_completed_receipts()
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        self.prune_delivered_outbox(limit)
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        self.prune_domain_operations(limit)
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        self.prune_inactive_schedules(limit)
    }

    async fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        self.register_subscription(sub_id, stream_id, max_in_flight)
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
        self.stream_revision(stream_id)
    }

    async fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> Result<VerifiedCheckpoint, DurableError> {
        self.install_staging_checkpoint(stream_id, position, schema_version, snapshot)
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
        self.load_checkpoints(stream_id)
    }

    async fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> Result<(u64, u64, Vec<StreamEvent>), DurableError> {
        self.load_stream_range(stream_id)
    }

    async fn load_replay_snapshot(&self, stream_id: &str) -> Result<ReplaySnapshot, DurableError> {
        self.load_replay_snapshot(stream_id)
    }

    async fn upsert_schedule(&self, spec: &ScheduleSpec) -> Result<ScheduleRecord, DurableError> {
        self.upsert_schedule(spec)
    }

    async fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, DurableError> {
        self.cancel_schedule(schedule_id)
    }

    async fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRecord>, DurableError> {
        self.schedule(schedule_id)
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        self.list_pending_schedules()
    }

    async fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        self.claim_due_s4(schedule_id, expected_generation, expected_next_run_ms)
    }

    async fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        self.admit_due_msg5(known_handlers)
    }

    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        self.durable_diagnostics()
    }
}

impl<C: Clock> SqliteDurableHost<C> {
    /// Collect operator diagnostics covering `Unknown` outbox effects, exhausted inbox heads,
    /// subscription lag, unpruned receipts, and active schedules.
    pub fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        durable_diagnostics_conn(&conn)
    }

    /// Export a CRC32-verified offline migration snapshot of all durable state without mutating
    /// the source SQLite database (`A07`).
    #[expect(
        clippy::too_many_lines,
        reason = "exports all 10 durable SQLite tables inside one consistent read transaction"
    )]
    pub fn export_durable_snapshot(&self) -> Result<DurableHostSnapshot, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(map_sqlite_err)?;

        let actors = {
            let mut stmt = tx
                .prepare(
                    "SELECT address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq
                     FROM durable_actors ORDER BY address ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map([], |r| {
                Ok(DurableActor {
                    address: r.get(0)?,
                    schema_version: r.get(1)?,
                    revision: i64_to_u64(r.get(2)?),
                    owner_id: r.get(3)?,
                    owner_epoch: i64_to_u64(r.get(4)?),
                    snapshot: r.get(5)?,
                    completed_seq: i64_to_u64(r.get(6)?),
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
        };

        let inbox = {
            let mut stmt = tx
                .prepare(
                    "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
                     FROM durable_inbox ORDER BY address ASC, seq ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map([], row_to_inbox)
                .map_err(map_sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sqlite_err)?
        };

        let receipts = {
            let mut stmt = tx
                .prepare(
                    "SELECT receipt_key, address, payload_bytes, seq, status, cached_outcome,
                            source_stream, source_id, expires_at_ms
                     FROM durable_receipts ORDER BY receipt_key ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map([], |r| {
                let seq = i64_to_u64(r.get(3)?);
                let status_str: String = r.get(4)?;
                let exp: Option<i64> = r.get(8)?;
                Ok(DurableReceiptSnapshot {
                    receipt_key: r.get(0)?,
                    address: r.get(1)?,
                    payload: r.get(2)?,
                    seq,
                    status: decode_receipt_status(&status_str, seq).into(),
                    cached_outcome: r.get(5)?,
                    source_stream: r.get(6)?,
                    source_id: r.get(7)?,
                    expires_at_ms: exp.map(i64_to_u64),
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
        };

        let outbox = {
            let mut stmt = tx
                .prepare(
                    "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner,
                            claim_epoch, attempts, next_retry_ms, last_error
                     FROM durable_outbox ORDER BY address ASC, seq ASC, idx ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map([], row_to_outbox)
                .map_err(map_sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sqlite_err)?
        };

        let domain_ops = {
            let mut stmt = tx
                .prepare("SELECT op_key, result_bytes FROM durable_domain_ops ORDER BY op_key ASC")
                .map_err(map_sqlite_err)?;
            let mut map = BTreeMap::new();
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                let (k, v) = row.map_err(map_sqlite_err)?;
                map.insert(k, v);
            }
            map
        };

        let mut streams_map: BTreeMap<String, DurableStreamSnapshot> = BTreeMap::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT stream_id, earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot
                     FROM durable_stream_meta ORDER BY stream_id ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |r| {
                    let stream_id: String = r.get(0)?;
                    let meta = StreamMetaRow {
                        earliest: r.get(1)?,
                        latest: r.get(2)?,
                        cp_pos: r.get(3)?,
                        cp_schema: r.get(4)?,
                        cp_snap: r.get(5)?,
                    };
                    Ok((stream_id, meta))
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                let (stream_id, meta) = row.map_err(map_sqlite_err)?;
                streams_map.insert(
                    stream_id.clone(),
                    DurableStreamSnapshot {
                        stream_id,
                        earliest_pos: i64_to_u64(meta.earliest),
                        latest_pos: i64_to_u64(meta.latest),
                        events: Vec::new(),
                        checkpoint: meta.into_checkpoint(),
                        checkpoints: Vec::new(),
                    },
                );
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
                     FROM durable_stream ORDER BY stream_id ASC, pos ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(StreamEvent {
                        stream_id: r.get(0)?,
                        position: i64_to_u64(r.get(1)?),
                        address: r.get(2)?,
                        turn_seq: i64_to_u64(r.get(3)?),
                        schema_version: r.get(4)?,
                        payload: r.get(5)?,
                    })
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                let ev = row.map_err(map_sqlite_err)?;
                let entry = streams_map.entry(ev.stream_id.clone()).or_insert_with(|| {
                    DurableStreamSnapshot {
                        stream_id: ev.stream_id.clone(),
                        earliest_pos: ev.position,
                        latest_pos: ev.position,
                        events: Vec::new(),
                        checkpoint: None,
                        checkpoints: Vec::new(),
                    }
                });
                entry.events.push(ev);
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
                     FROM durable_stream_checkpoints ORDER BY stream_id ASC, generation ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], row_to_checkpoint)
                .map_err(map_sqlite_err)?;
            for row in rows {
                let cp = row.map_err(map_sqlite_err)?;
                let entry = streams_map.entry(cp.stream_id.clone()).or_insert_with(|| {
                    DurableStreamSnapshot {
                        stream_id: cp.stream_id.clone(),
                        earliest_pos: 0,
                        latest_pos: cp.position,
                        events: Vec::new(),
                        checkpoint: None,
                        checkpoints: Vec::new(),
                    }
                });
                entry.checkpoints.push(cp);
            }
        }
        let streams = streams_map.into_values().collect();

        let subscriptions = {
            let mut stmt = tx
                .prepare(
                    "SELECT subscription_id, stream_id, acked_pos, max_in_flight
                     FROM durable_subscriptions ORDER BY subscription_id ASC, stream_id ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map([], |r| {
                Ok(DurableSubscriptionSnapshot {
                    subscription_id: r.get(0)?,
                    stream_id: r.get(1)?,
                    acked_pos: i64_to_u64(r.get(2)?),
                    max_in_flight: usize::try_from(r.get::<_, i64>(3)?).unwrap_or(1),
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
        };

        let source_offsets = {
            let mut stmt = tx
                .prepare(
                    "SELECT source_stream, confirmed_offset FROM durable_ingress_cursor ORDER BY source_stream ASC",
                )
                .map_err(map_sqlite_err)?;
            let mut map = BTreeMap::new();
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(map_sqlite_err)?;
            for row in rows {
                let (k, v) = row.map_err(map_sqlite_err)?;
                map.insert(k, v);
            }
            map
        };

        let schedules = {
            let mut stmt = tx
                .prepare(
                    "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                            payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                            inbox_capacity, active, unknown_preserved
                     FROM durable_timers ORDER BY schedule_id ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map([], row_to_schedule)
                .map_err(map_sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sqlite_err)?
        };

        Ok(DurableHostSnapshot {
            format_version: DURABLE_SNAPSHOT_FORMAT_VERSION,
            source_backend: String::from("sqlite"),
            actors,
            inbox,
            receipts,
            outbox,
            domain_ops,
            streams,
            subscriptions,
            source_offsets,
            schedules,
            crc32: 0,
        }
        .seal())
    }

    /// Validate format/CRC32 before mutating SQLite, then idempotently import `snapshot` (`A07`).
    #[expect(
        clippy::too_many_lines,
        reason = "atomic SQLite snapshot import populates all 10 durable tables inside one immediate transaction"
    )]
    pub fn import_durable_snapshot(
        &self,
        snapshot: &DurableHostSnapshot,
    ) -> Result<DurableImportReport, DurableError> {
        snapshot.validate()?;
        let now = self.now_i64();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        for actor in &snapshot.actors {
            tx.execute(
                "INSERT OR REPLACE INTO durable_actors
                 (address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    actor.address,
                    actor.schema_version,
                    u64_to_i64(actor.revision),
                    actor.owner_id,
                    u64_to_i64(actor.owner_epoch),
                    actor.snapshot,
                    u64_to_i64(actor.completed_seq),
                    now,
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        for entry in &snapshot.inbox {
            tx.execute(
                "INSERT OR REPLACE INTO durable_inbox
                 (address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    entry.address,
                    u64_to_i64(entry.seq),
                    entry.receipt_key,
                    entry.codec,
                    entry.payload,
                    entry.attempts,
                    u64_to_i64(entry.next_retry_ms),
                    entry.last_error,
                    i64::from(entry.exhausted),
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        for rcpt in &snapshot.receipts {
            let status_str = match rcpt.status {
                SnapshotReceiptStatus::Committed { .. } => "committed",
                SnapshotReceiptStatus::Rejected { .. } => "rejected",
                SnapshotReceiptStatus::Accepted { .. }
                | SnapshotReceiptStatus::Delivered
                | SnapshotReceiptStatus::Unknown => "accepted",
            };
            let completed_at = matches!(
                rcpt.status,
                SnapshotReceiptStatus::Committed { .. } | SnapshotReceiptStatus::Rejected { .. }
            )
            .then_some(now);
            tx.execute(
                "INSERT OR REPLACE INTO durable_receipts
                 (receipt_key, address, payload_bytes, seq, status, cached_outcome, source_stream, source_id, completed_at_ms, expires_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    rcpt.receipt_key,
                    rcpt.address,
                    rcpt.payload,
                    u64_to_i64(rcpt.seq),
                    status_str,
                    rcpt.cached_outcome,
                    rcpt.source_stream,
                    rcpt.source_id,
                    completed_at,
                    rcpt.expires_at_ms.map(u64_to_i64),
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        for rec in &snapshot.outbox {
            let status_str = match rec.status {
                EffectStatus::Pending => "pending",
                EffectStatus::Claimed => "claimed",
                EffectStatus::Delivered => "delivered",
                EffectStatus::Unknown => "unknown",
                EffectStatus::Failed => "failed",
            };
            tx.execute(
                "INSERT OR REPLACE INTO durable_outbox
                 (address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    rec.id.address,
                    u64_to_i64(rec.id.seq),
                    usize_to_i64(rec.id.index),
                    rec.target,
                    rec.payload,
                    i64::from(rec.idempotent),
                    status_str,
                    rec.claim_owner,
                    u64_to_i64(rec.claim_epoch),
                    rec.attempts,
                    u64_to_i64(rec.next_retry_ms),
                    rec.last_error,
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        for (op_key, bytes) in &snapshot.domain_ops {
            tx.execute(
                "INSERT OR REPLACE INTO durable_domain_ops (op_key, result_bytes) VALUES (?1, ?2)",
                params![op_key, bytes],
            )
            .map_err(map_sqlite_err)?;
        }
        for stream in &snapshot.streams {
            let (cp_pos, cp_schema, cp_snap) = match &stream.checkpoint {
                Some(cp) => (
                    Some(u64_to_i64(cp.position)),
                    Some(cp.schema_version),
                    Some(cp.snapshot.as_slice()),
                ),
                None => (None, None, None),
            };
            tx.execute(
                "INSERT OR REPLACE INTO durable_stream_meta
                 (stream_id, earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    stream.stream_id,
                    u64_to_i64(stream.earliest_pos),
                    u64_to_i64(stream.latest_pos),
                    cp_pos,
                    cp_schema,
                    cp_snap,
                ],
            )
            .map_err(map_sqlite_err)?;
            for ev in &stream.events {
                tx.execute(
                    "INSERT OR REPLACE INTO durable_stream
                     (stream_id, pos, address, turn_seq, schema_version, fact_bytes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        ev.stream_id,
                        u64_to_i64(ev.position),
                        ev.address,
                        u64_to_i64(ev.turn_seq),
                        ev.schema_version,
                        ev.payload,
                    ],
                )
                .map_err(map_sqlite_err)?;
            }
            for cp in &stream.checkpoints {
                let state_str = match cp.state {
                    CheckpointState::Staging => "staging",
                    CheckpointState::Active => "active",
                    CheckpointState::Superseded => "superseded",
                };
                tx.execute(
                    "INSERT OR REPLACE INTO durable_stream_checkpoints
                     (stream_id, generation, position, schema_version, snapshot, crc32, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        cp.stream_id,
                        u64_to_i64(cp.generation),
                        u64_to_i64(cp.position),
                        cp.schema_version,
                        cp.snapshot,
                        i64::from(cp.crc32),
                        state_str,
                    ],
                )
                .map_err(map_sqlite_err)?;
            }
        }
        for sub in &snapshot.subscriptions {
            tx.execute(
                "INSERT OR REPLACE INTO durable_subscriptions
                 (subscription_id, stream_id, acked_pos, max_in_flight)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    sub.subscription_id,
                    sub.stream_id,
                    u64_to_i64(sub.acked_pos),
                    usize_to_i64(sub.max_in_flight.max(1)),
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        for (src, offset) in &snapshot.source_offsets {
            tx.execute(
                "INSERT OR REPLACE INTO durable_ingress_cursor (source_stream, confirmed_offset) VALUES (?1, ?2)",
                params![src, offset],
            )
            .map_err(map_sqlite_err)?;
        }
        for sched in &snapshot.schedules {
            let interval_ms = match sched.recurrence {
                Recurrence::OneShot => None,
                Recurrence::Every { interval_ms } => Some(u64_to_i64(interval_ms.max(1))),
            };
            let late_max_ms = match sched.late_policy {
                LatePolicy::FireImmediately => None,
                LatePolicy::ExpireAfter { max_lateness_ms } => Some(u64_to_i64(max_lateness_ms)),
            };
            tx.execute(
                "INSERT OR REPLACE INTO durable_timers
                 (schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                  payload, next_run_ms, interval_ms, late_max_ms, missed_policy, inbox_capacity, active, unknown_preserved)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    sched.schedule_id,
                    u64_to_i64(sched.generation),
                    u64_to_i64(sched.occurrence_seq),
                    sched.target_address,
                    sched.handler_name,
                    sched.codec,
                    sched.payload,
                    u64_to_i64(sched.next_run_ms),
                    interval_ms,
                    late_max_ms,
                    encode_missed_policy(sched.missed_policy),
                    usize_to_i64(sched.inbox_capacity.max(1)),
                    i64::from(sched.active),
                    i64::from(sched.unknown_handler_preserved),
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        tx.commit().map_err(map_sqlite_err)?;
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

#[expect(
    clippy::too_many_lines,
    reason = "single-connection SQLite diagnostics query collects counts, unknown effects, exhausted heads, and lag together"
)]
pub(crate) fn durable_diagnostics_conn(
    conn: &Connection,
) -> Result<DurableDiagnostics, DurableError> {
    let count = |sql: &str| -> Result<usize, DurableError> {
        let n: i64 = conn
            .query_row(sql, [], |r| r.get(0))
            .map_err(map_sqlite_err)?;
        Ok(usize::try_from(n).unwrap_or(0))
    };
    let actors_count = count("SELECT COUNT(*) FROM durable_actors")?;
    let pending_inbox_total = count("SELECT COUNT(*) FROM durable_inbox")?;
    let pending_outbox_total =
        count("SELECT COUNT(*) FROM durable_outbox WHERE status IN ('pending', 'claimed')")?;
    let failed_outbox_total = count("SELECT COUNT(*) FROM durable_outbox WHERE status = 'failed'")?;
    let unpruned_receipts = count("SELECT COUNT(*) FROM durable_receipts")?;
    let active_schedules = count("SELECT COUNT(*) FROM durable_timers WHERE active = 1")?;

    let mut unk_stmt = conn
        .prepare(
            "SELECT u.address, u.seq, u.idx, u.target, u.attempts, u.last_error,
                        (SELECT COUNT(*) FROM durable_outbox o
                         WHERE o.address = u.address
                           AND o.status IN ('pending', 'claimed', 'unknown')
                           AND (o.seq > u.seq OR (o.seq = u.seq AND o.idx > u.idx)))
                 FROM durable_outbox u
                 WHERE u.status = 'unknown'
                 ORDER BY u.address ASC, u.seq ASC, u.idx ASC",
        )
        .map_err(map_sqlite_err)?;
    let unknown_effects = unk_stmt
        .query_map([], |r| {
            Ok(UnknownEffectInfo {
                id: DurableEffectId {
                    address: r.get(0)?,
                    seq: i64_to_u64(r.get(1)?),
                    index: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                },
                target: r.get(3)?,
                attempts: u32::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                last_error: r.get(5)?,
                blocked_count: usize::try_from(r.get::<_, i64>(6)?).unwrap_or(0),
            })
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    let mut exh_stmt = conn
        .prepare(
            "SELECT i.address, i.seq, i.receipt_key, i.attempts, i.last_error,
                        (SELECT COUNT(*) FROM durable_inbox c WHERE c.address = i.address)
                 FROM durable_inbox i
                 WHERE i.exhausted = 1
                   AND i.seq = (SELECT MIN(m.seq) FROM durable_inbox m WHERE m.address = i.address)
                 ORDER BY i.address ASC",
        )
        .map_err(map_sqlite_err)?;
    let exhausted_inboxes = exh_stmt
        .query_map([], |r| {
            Ok(ExhaustedInboxInfo {
                address: r.get(0)?,
                seq: i64_to_u64(r.get(1)?),
                receipt_key: r.get(2)?,
                attempts: u32::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                last_error: r.get(4)?,
                pending_count: usize::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
            })
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    let mut sub_stmt = conn
        .prepare(
            "SELECT s.subscription_id, s.stream_id, s.acked_pos,
                        COALESCE(m.earliest_pos, 0), COALESCE(m.latest_pos, 0)
                 FROM durable_subscriptions s
                 LEFT JOIN durable_stream_meta m ON m.stream_id = s.stream_id
                 ORDER BY s.subscription_id ASC, s.stream_id ASC",
        )
        .map_err(map_sqlite_err)?;
    let subscriptions = sub_stmt
        .query_map([], |r| {
            let acked_pos = i64_to_u64(r.get(2)?);
            let earliest_pos = i64_to_u64(r.get(3)?);
            let latest_pos = i64_to_u64(r.get(4)?);
            Ok(SubscriptionLagInfo {
                subscription_id: r.get(0)?,
                stream_id: r.get(1)?,
                acked_pos,
                earliest_pos,
                latest_pos,
                lag: latest_pos.saturating_sub(acked_pos),
                gap_detected: earliest_pos > acked_pos.saturating_add(1),
            })
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    Ok(DurableDiagnostics {
        actors_count,
        pending_inbox_total,
        pending_outbox_total,
        failed_outbox_total,
        unknown_effects,
        exhausted_inboxes,
        subscriptions,
        unpruned_receipts,
        active_schedules,
    })
}

#[cfg(test)]
mod tests {
    use relega_storage::{FactSpec, ManualClock};

    use super::*;

    fn commit_one(host: &SqliteDurableHost<ManualClock>, addr: &str, stream: &str, seq: u64) {
        let req = AdmitRequest {
            address: addr.to_owned(),
            receipt_key: format!("rk:{seq}"),
            codec: String::from("json"),
            payload: format!("{seq}").into_bytes(),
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
                        payload: format!("ev-{seq}").into_bytes(),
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
    fn sqlite_durable_host_lazy_futures_perform_zero_mutations_until_polled() {
        let host =
            SqliteDurableHost::open_in_memory_with_clock(ManualClock::new(1_000)).expect("open");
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

        assert!(host.actor("a:1").expect("actor").is_none());
        assert!(host.peek_head("a:1").expect("head").is_none());
        assert!(host.receipt("r:1").expect("receipt").is_none());
        assert_eq!(host.confirmed_source_offset("tg:1").expect("off"), 0);
        assert!(host.load_checkpoints("es:a:1").expect("cps").is_empty());
        assert!(host.list_pending_schedules().expect("scheds").is_empty());
        assert_eq!(
            host.poll_subscription("sub", "es:a:1", 4),
            Err(DurableError::NotFound)
        );
    }

    #[test]
    fn sqlite_row_to_checkpoint_and_schema_constraints_fail_closed() {
        let host =
            SqliteDurableHost::open_in_memory_with_clock(ManualClock::new(1_000)).expect("open");
        let conn = host.conn.lock().unwrap_or_else(PoisonError::into_inner);

        // CHECK constraint rejects unknown state on fresh schema.
        assert!(
            conn.execute(
                "INSERT INTO durable_stream_checkpoints
                 (stream_id, generation, position, schema_version, snapshot, crc32, state)
                 VALUES ('es:c', 1, 1, 1, X'01', 0, 'bogus')",
                [],
            )
            .is_err()
        );

        // Partial unique index rejects two active rows for the same stream.
        conn.execute(
            "INSERT INTO durable_stream_checkpoints
             (stream_id, generation, position, schema_version, snapshot, crc32, state)
             VALUES ('es:c', 1, 1, 1, X'01', 0, 'active')",
            [],
        )
        .expect("first active");
        assert!(
            conn.execute(
                "INSERT INTO durable_stream_checkpoints
                 (stream_id, generation, position, schema_version, snapshot, crc32, state)
                 VALUES ('es:c', 2, 2, 1, X'02', 0, 'active')",
                [],
            )
            .is_err()
        );

        // Negative generation, negative position, and out-of-range crc32 fail closed with Corruption.
        for (stream, gen_v, pos_v, crc_v) in [
            ("es:bad-gen", -1_i64, 1_i64, 0_i64),
            ("es:bad-pos", 1_i64, -5_i64, 0_i64),
            ("es:bad-crc-neg", 1_i64, 1_i64, -1_i64),
            ("es:bad-crc-hi", 1_i64, 1_i64, i64::from(u32::MAX) + 1),
        ] {
            conn.execute(
                "INSERT INTO durable_stream_checkpoints
                 (stream_id, generation, position, schema_version, snapshot, crc32, state)
                 VALUES (?1, ?2, ?3, 1, X'01', ?4, 'staging')",
                params![stream, gen_v, pos_v, crc_v],
            )
            .expect("insert corrupt row");
            let err = load_checkpoints_conn(&conn, stream).expect_err("must reject corrupt row");
            assert!(
                matches!(
                    err,
                    DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
                ),
                "expected Corruption for {stream}, got {err:?}"
            );
        }

        // Legacy unconstrained table with unknown state string must also fail closed with Corruption.
        let legacy = Connection::open_in_memory().expect("legacy conn");
        legacy
            .execute_batch(
                "CREATE TABLE durable_stream_checkpoints (
                    stream_id TEXT NOT NULL,
                    generation INTEGER NOT NULL,
                    position INTEGER NOT NULL,
                    schema_version INTEGER NOT NULL,
                    snapshot BLOB NOT NULL,
                    crc32 INTEGER NOT NULL,
                    state TEXT NOT NULL
                );
                INSERT INTO durable_stream_checkpoints
                VALUES ('es:legacy', 1, 1, 1, X'01', 0, 'corrupt_state');",
            )
            .expect("seed legacy");
        let err = load_checkpoints_conn(&legacy, "es:legacy").expect_err("unknown state");
        assert!(matches!(
            err,
            DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
        ));
    }

    #[test]
    fn sqlite_bounds_superseded_checkpoints_and_verifies_msg3_gap_crc32_and_empty_earliest() {
        let host =
            SqliteDurableHost::open_in_memory_with_clock(ManualClock::new(1_000)).expect("open");
        let addr = "acct:bound";
        let stream = "es:acct:bound";
        host.claim_owner(addr, "w1", 1).expect("claim");

        for seq in 1..=5 {
            commit_one(&host, addr, stream, seq);
            let cp = host
                .install_staging_checkpoint(stream, seq, 1, format!("snap-{seq}").into_bytes())
                .expect("stage");
            host.verify_and_promote_checkpoint(stream, cp.generation, |_, _| Ok(()))
                .expect("promote");
        }
        let cps = host.load_checkpoints(stream).expect("load cps");
        let gens: Vec<(u64, CheckpointState)> =
            cps.iter().map(|c| (c.generation, c.state)).collect();
        assert_eq!(
            gens,
            vec![
                (3, CheckpointState::Superseded),
                (4, CheckpointState::Superseded),
                (5, CheckpointState::Active),
            ]
        );

        // Register lagging sub and prune all 5 events (`earliest_pos` becomes 6, stream now empty).
        host.register_subscription("lag", stream, 4).expect("reg");
        let r1 = host
            .prune_stream_with_policy(
                stream,
                6,
                RetentionPolicy {
                    audit_retain_from: None,
                    subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                    prune_batch_size: 2,
                },
            )
            .expect("prune all");
        assert_eq!(r1.pruned_events, 5);
        assert_eq!(r1.earliest_pos, 6);

        // Pruning again with a lower audit_retain_from on the now-empty stream must NEVER regress earliest_pos!
        let r2 = host
            .prune_stream_with_policy(
                stream,
                6,
                RetentionPolicy {
                    audit_retain_from: Some(2),
                    subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                    prune_batch_size: 2,
                },
            )
            .expect("re-prune empty");
        assert_eq!(r2.pruned_events, 0);
        assert_eq!(r2.earliest_pos, 6);

        // Tamper with active checkpoint snapshot in SQLite -> gap resync must fail closed with Corruption.
        {
            let conn = host.conn.lock().unwrap_or_else(PoisonError::into_inner);
            conn.execute(
                "UPDATE durable_stream_checkpoints SET snapshot = X'BAD0'
                 WHERE stream_id = ?1 AND state = 'active'",
                params![stream],
            )
            .expect("tamper");
        }
        let poll_err = host
            .poll_subscription("lag", stream, 4)
            .expect_err("tampered active checkpoint on poll gap");
        assert!(matches!(
            poll_err,
            DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
        ));
        let read_err = host
            .read_stream_after(stream, 0, 4)
            .expect_err("tampered active checkpoint on read_stream_after gap");
        assert!(matches!(
            read_err,
            DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
        ));
    }
}
