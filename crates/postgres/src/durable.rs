//! PostgreSQL implementation of [`relega_storage::DurableHost`].
//!
//! Executes two-transaction durable turns (`Tx1` atomic intake and receipt reservation;
//! `Tx2` owner-epoch-fenced snapshot, cursor, outbox intent, fact stream, and schedule
//! commit), stream subscriptions with bounded in-flight delivery, scheduled job admission,
//! and two-phase verified checkpoint compaction.
//!
//! Uses transaction-scoped `pg_advisory_xact_lock` locks acquired in a single global
//! canonical order (`addr -> rcpt -> sorted stream -> sorted sched`) inside
//! `BEGIN ... COMMIT` transactions so concurrent connections and independent workers
//! observe strict linearizability with zero lock-order deadlocks.

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::future::Future;
use std::process::abort;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
use relega_storage::{
    AdmitDueReport, AdmitOutcome, AdmitRequest, BackendErrorKind, CheckpointState, Clock,
    CompactionReport, DueOccurrence, DurableActor, DurableDiagnostics, DurableEffectId,
    DurableError, DurableHost, DurableReceipt, EffectStatus, ExhaustedInboxInfo, InboxEntry,
    LatePolicy, OutboxRecord, PruneBoundaryPlan, ReconcileAction, Recurrence, ReplaySnapshot,
    RetentionPolicy, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord, ScheduleSpec,
    ScheduledCommandEnvelope, StorageError, StreamCheckpoint, StreamEvent, StreamRevisionGuard,
    SubscriberRetentionMode, SubscriptionLagInfo, SubscriptionPoll, SystemClock, TurnCommit,
    TurnCommitKind, TurnFailure, UnknownEffectInfo, VerifiedCheckpoint, compute_advance_plan,
    compute_prune_boundary, decode_missed_policy, encode_missed_policy,
    validate_checkpoint_promotion, validate_stream_guard_facts,
};
use tokio_postgres::{IsolationLevel, Row, Transaction};

use crate::kv::{PG_MAX_IDENT_LEN, validate_pg_ident};
use crate::pool::{PgPool, StatementCache, map_pg_err};

/// Default table name prefix for [`PostgresDurableHost`] tables (`durable_*`).
pub const DEFAULT_DURABLE_PREFIX: &str = "durable";

/// Default PostgreSQL connection pool size for [`PostgresDurableHost`].
pub const DEFAULT_PG_POOL_SIZE: usize = 12;

/// Default lease duration for in-flight stream subscription deliveries shared across workers.
pub const DEFAULT_SUB_INFLIGHT_LEASE: Duration = Duration::from_secs(300);

/// Longest suffix appended to `prefix` in [`build_durable_ddl`] (`_stream_checkpoints` = 19 bytes),
/// leaving at most 44 bytes for `prefix` under PostgreSQL's 63-byte `NAMEDATALEN` limit.
const MAX_DURABLE_PREFIX_LEN: usize = PG_MAX_IDENT_LEN - "_stream_checkpoints".len();

/// Deterministic crash-injection points for OS child-process crash-matrix verification
/// across durable turns, outbox claims, and two-phase checkpoint compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PgCrashPoint {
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
    /// Hard-abort process inside checkpoint staging immediately before `COMMIT`.
    BeforeCheckpointInstall,
    /// Hard-abort process immediately after a staging checkpoint commits, before promotion.
    AfterCheckpointInstallBeforePromote,
    /// Hard-abort process immediately after checkpoint promotion commits, before pruning.
    AfterCheckpointPromoteBeforePrune,
    /// Hard-abort process during batched stream pruning after the first batch commits.
    DuringPrune,
}

type SubKey = (String, String);

/// Precomputed prefixed SQL statements for hot-path [`PostgresDurableHost`] queries
/// and mutations, eliminating per-call string formatting and enabling per-connection
/// prepared statement reuse via [`StatementCache`].
struct DurableSql {
    select_sub_cursor: String,
    select_actor_claim: String,
    update_actor_owner: String,
    insert_actor_init: String,
    select_actor_full: String,
    select_actor_owner: String,
    select_actor_turn_precond: String,
    list_actor_addresses_all: String,
    list_actor_addresses_ge: String,
    list_actor_addresses_range: String,
    select_receipt_admit: String,
    select_receipt_full: String,
    insert_receipt: String,
    update_receipt_complete: String,
    count_inbox: String,
    select_actor_completed_seq: String,
    max_inbox_seq: String,
    insert_inbox: String,
    select_inbox_head: String,
    select_inbox_head_seq: String,
    delete_inbox_entry: String,
    update_inbox_failure: String,
    reset_inbox_head: String,
    insert_domain_op: String,
    update_actor_commit: String,
    update_actor_reject: String,
    select_stream_rev: String,
    select_stream_meta_bounds: String,
    insert_stream_fact: String,
    upsert_stream_meta_bounds: String,
    insert_outbox: String,
    select_outbox_head: String,
    select_outbox_for: String,
    update_outbox_unknown_prior: String,
    update_outbox_claimed: String,
    update_outbox_delivered: String,
    update_outbox_unknown: String,
    select_outbox_attempts: String,
    update_outbox_retry: String,
    select_timer_gen: String,
    upsert_timer: String,
    cancel_timer: String,
}

impl DurableSql {
    #[expect(
        clippy::too_many_lines,
        reason = "preformatted SQL statement catalog for one validated table prefix"
    )]
    fn new(p: &str) -> Self {
        Self {
            select_sub_cursor: format!(
                "SELECT acked_pos FROM \"{p}_subscriptions\" WHERE subscription_id = $1 AND stream_id = $2"
            ),
            select_actor_claim: format!(
                "SELECT schema_version, revision, owner_epoch, snapshot, completed_seq FROM \"{p}_actors\" WHERE address = $1"
            ),
            update_actor_owner: format!(
                "UPDATE \"{p}_actors\" SET owner_id = $2, owner_epoch = $3, updated_at_ms = $4 WHERE address = $1"
            ),
            insert_actor_init: format!(
                "INSERT INTO \"{p}_actors\" (address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq, updated_at_ms) VALUES ($1, 0, 0, $2, $3, $4, 0, $5)"
            ),
            select_actor_full: format!(
                "SELECT address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq FROM \"{p}_actors\" WHERE address = $1"
            ),
            select_actor_owner: format!(
                "SELECT owner_id, owner_epoch FROM \"{p}_actors\" WHERE address = $1"
            ),
            select_actor_turn_precond: format!(
                "SELECT revision, owner_id, owner_epoch FROM \"{p}_actors\" WHERE address = $1"
            ),
            list_actor_addresses_all: format!(
                "SELECT address FROM \"{p}_actors\" ORDER BY address COLLATE \"C\" ASC"
            ),
            list_actor_addresses_ge: format!(
                "SELECT address FROM \"{p}_actors\" WHERE address COLLATE \"C\" >= $1 ORDER BY address COLLATE \"C\" ASC"
            ),
            list_actor_addresses_range: format!(
                "SELECT address FROM \"{p}_actors\" WHERE address COLLATE \"C\" >= $1 AND address COLLATE \"C\" < $2 ORDER BY address COLLATE \"C\" ASC"
            ),
            select_receipt_admit: format!(
                "SELECT address, payload_bytes, seq, status, cached_outcome FROM \"{p}_receipts\" WHERE receipt_key = $1"
            ),
            select_receipt_full: format!(
                "SELECT receipt_key, address, seq, status, cached_outcome, source_id FROM \"{p}_receipts\" WHERE receipt_key = $1"
            ),
            insert_receipt: format!(
                "INSERT INTO \"{p}_receipts\" (receipt_key, address, payload_bytes, seq, status, cached_outcome, source_stream, source_id, completed_at_ms, expires_at_ms) VALUES ($1, $2, $3, $4, 'accepted', NULL, $5, $6, NULL, NULL)"
            ),
            update_receipt_complete: format!(
                "UPDATE \"{p}_receipts\" SET status = $2, cached_outcome = $3, completed_at_ms = $4, expires_at_ms = $5 WHERE receipt_key = $1"
            ),
            count_inbox: format!("SELECT COUNT(*) FROM \"{p}_inbox\" WHERE address = $1"),
            select_actor_completed_seq: format!(
                "SELECT completed_seq FROM \"{p}_actors\" WHERE address = $1"
            ),
            max_inbox_seq: format!(
                "SELECT COALESCE(MAX(seq), 0) FROM \"{p}_inbox\" WHERE address = $1"
            ),
            insert_inbox: format!(
                "INSERT INTO \"{p}_inbox\" (address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted) VALUES ($1, $2, $3, $4, $5, 0, 0, NULL, FALSE)"
            ),
            select_inbox_head: format!(
                "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted FROM \"{p}_inbox\" WHERE address = $1 ORDER BY seq ASC LIMIT 1"
            ),
            select_inbox_head_seq: format!(
                "SELECT seq, receipt_key FROM \"{p}_inbox\" WHERE address = $1 ORDER BY seq ASC LIMIT 1"
            ),
            delete_inbox_entry: format!(
                "DELETE FROM \"{p}_inbox\" WHERE address = $1 AND seq = $2"
            ),
            update_inbox_failure: format!(
                "UPDATE \"{p}_inbox\" SET attempts = $3, next_retry_ms = $4, last_error = $5, exhausted = $6 WHERE address = $1 AND seq = $2"
            ),
            reset_inbox_head: format!(
                "UPDATE \"{p}_inbox\" SET attempts = 0, next_retry_ms = 0, exhausted = FALSE WHERE address = $1 AND seq = $2"
            ),
            insert_domain_op: format!(
                "INSERT INTO \"{p}_domain_ops\" (op_key, result_bytes) VALUES ($1, $2) ON CONFLICT (op_key) DO NOTHING"
            ),
            update_actor_commit: format!(
                "UPDATE \"{p}_actors\" SET schema_version = $2, revision = revision + 1, snapshot = $3, completed_seq = $4, updated_at_ms = $5 WHERE address = $1"
            ),
            update_actor_reject: format!(
                "UPDATE \"{p}_actors\" SET completed_seq = $2, updated_at_ms = $3 WHERE address = $1"
            ),
            select_stream_rev: format!(
                "SELECT latest_pos FROM \"{p}_stream_meta\" WHERE stream_id = $1"
            ),
            select_stream_meta_bounds: format!(
                "SELECT earliest_pos, latest_pos FROM \"{p}_stream_meta\" WHERE stream_id = $1"
            ),
            insert_stream_fact: format!(
                "INSERT INTO \"{p}_stream\" (stream_id, pos, address, turn_seq, schema_version, fact_bytes) VALUES ($1, $2, $3, $4, $5, $6)"
            ),
            upsert_stream_meta_bounds: format!(
                "INSERT INTO \"{p}_stream_meta\" (stream_id, earliest_pos, latest_pos) VALUES ($1, $2, $3) ON CONFLICT (stream_id) DO UPDATE SET earliest_pos = $2, latest_pos = $3"
            ),
            insert_outbox: format!(
                "INSERT INTO \"{p}_outbox\" (address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error) VALUES ($1, $2, $3, $4, $5, $6, 'pending', NULL, 0, 0, 0, NULL)"
            ),
            select_outbox_head: format!(
                "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error FROM \"{p}_outbox\" WHERE address = $1 AND status NOT IN ('delivered', 'failed') ORDER BY seq ASC, idx ASC LIMIT 1"
            ),
            select_outbox_for: format!(
                "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error FROM \"{p}_outbox\" WHERE address = $1 ORDER BY seq ASC, idx ASC"
            ),
            update_outbox_unknown_prior: format!(
                "UPDATE \"{p}_outbox\" SET status = 'unknown', last_error = $4 WHERE address = $1 AND seq = $2 AND idx = $3"
            ),
            update_outbox_claimed: format!(
                "UPDATE \"{p}_outbox\" SET status = 'claimed', claim_owner = $4, claim_epoch = $5, attempts = $6 WHERE address = $1 AND seq = $2 AND idx = $3"
            ),
            update_outbox_delivered: format!(
                "UPDATE \"{p}_outbox\" SET status = 'delivered', last_error = NULL WHERE address = $1 AND seq = $2 AND idx = $3 AND status = 'claimed' AND claim_epoch = $4"
            ),
            update_outbox_unknown: format!(
                "UPDATE \"{p}_outbox\" SET status = 'unknown', last_error = $4 WHERE address = $1 AND seq = $2 AND idx = $3 AND claim_epoch = $5"
            ),
            select_outbox_attempts: format!(
                "SELECT attempts FROM \"{p}_outbox\" WHERE address = $1 AND seq = $2 AND idx = $3 AND claim_epoch = $4"
            ),
            update_outbox_retry: format!(
                "UPDATE \"{p}_outbox\" SET status = $4, next_retry_ms = $5, last_error = $6 WHERE address = $1 AND seq = $2 AND idx = $3"
            ),
            select_timer_gen: format!(
                "SELECT generation FROM \"{p}_timers\" WHERE schedule_id = $1"
            ),
            upsert_timer: format!(
                "INSERT INTO \"{p}_timers\" (schedule_id, generation, occurrence_seq, target_address, handler_name, codec, payload, next_run_ms, interval_ms, late_max_ms, missed_policy, inbox_capacity, active, unknown_preserved) VALUES ($1, $2, 0, $3, $4, $5, $6, $7, $8, $9, $10, $11, TRUE, FALSE) ON CONFLICT (schedule_id) DO UPDATE SET generation = EXCLUDED.generation, occurrence_seq = 0, target_address = EXCLUDED.target_address, handler_name = EXCLUDED.handler_name, codec = EXCLUDED.codec, payload = EXCLUDED.payload, next_run_ms = EXCLUDED.next_run_ms, interval_ms = EXCLUDED.interval_ms, late_max_ms = EXCLUDED.late_max_ms, missed_policy = EXCLUDED.missed_policy, inbox_capacity = EXCLUDED.inbox_capacity, active = TRUE, unknown_preserved = FALSE"
            ),
            cancel_timer: format!(
                "UPDATE \"{p}_timers\" SET active = FALSE WHERE schedule_id = $1"
            ),
        }
    }
}

const ADVISORY_LOCK_SQL: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

/// Multi-connection PostgreSQL [`DurableHost`] supporting two-transaction durable turns,
/// fenced outbox delivery, stream subscriptions, schedules, and two-phase stream compaction.
#[derive(Clone)]
pub struct PostgresDurableHost<C = SystemClock> {
    pool: PgPool,
    prefix: Arc<str>,
    sql: Arc<DurableSql>,
    clock: C,
    crash_point: Arc<Mutex<Option<PgCrashPoint>>>,
    pending_sub_resets: Arc<Mutex<BTreeSet<SubKey>>>,
    sub_in_flight_lease: Duration,
}

impl<C> fmt::Debug for PostgresDurableHost<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresDurableHost")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl PostgresDurableHost<SystemClock> {
    /// Connect to PostgreSQL at `url` using [`DEFAULT_DURABLE_PREFIX`] and run idempotent migration.
    pub async fn connect(url: impl Into<String>) -> Result<Self, StorageError> {
        Self::connect_with_prefix_and_clock(url, DEFAULT_DURABLE_PREFIX, SystemClock).await
    }
}

impl<C: Clock> PostgresDurableHost<C> {
    /// Connect to PostgreSQL at `url` with a validated custom table prefix (`<= 44` bytes)
    /// and clock, running idempotent schema migration with [`DEFAULT_PG_POOL_SIZE`] connections.
    pub async fn connect_with_prefix_and_clock(
        url: impl Into<String>,
        prefix: &str,
        clock: C,
    ) -> Result<Self, StorageError> {
        Self::connect_with_pool_size(url, prefix, clock, DEFAULT_PG_POOL_SIZE).await
    }

    /// Connect to PostgreSQL at `url` with explicit pool size (`max_connections >= 1`),
    /// validated custom table prefix (`<= 44` bytes), and clock.
    pub async fn connect_with_pool_size(
        url: impl Into<String>,
        prefix: &str,
        clock: C,
        max_connections: usize,
    ) -> Result<Self, StorageError> {
        validate_pg_ident(prefix, MAX_DURABLE_PREFIX_LEN)?;
        let pool = PgPool::connect(url, max_connections.max(1)).await?;
        Self::from_pool(pool, prefix, clock).await
    }

    /// Wrap an existing [`PgPool`] with a validated custom table prefix (`<= 44` bytes)
    /// and clock, running idempotent schema migration.
    pub async fn from_pool(pool: PgPool, prefix: &str, clock: C) -> Result<Self, StorageError> {
        validate_pg_ident(prefix, MAX_DURABLE_PREFIX_LEN)?;
        let host = Self {
            pool,
            prefix: Arc::from(prefix),
            sql: Arc::new(DurableSql::new(prefix)),
            clock,
            crash_point: Arc::new(Mutex::new(None)),
            pending_sub_resets: Arc::new(Mutex::new(BTreeSet::new())),
            sub_in_flight_lease: DEFAULT_SUB_INFLIGHT_LEASE,
        };
        host.migrate().await?;
        Ok(host)
    }

    /// Override the lease duration for durable multi-worker in-flight subscription deliveries.
    #[must_use]
    pub const fn with_subscription_lease(mut self, lease: Duration) -> Self {
        self.sub_in_flight_lease = lease;
        self
    }

    /// Borrow the underlying [`PgPool`].
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Configured table prefix.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Arm a deterministic process-abort point for child-process crash-matrix testing.
    pub fn arm_crash_point(&self, point: Option<PgCrashPoint>) {
        *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = point;
    }

    fn maybe_crash(&self, point: PgCrashPoint) {
        let armed = *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if armed == Some(point) {
            abort();
        }
    }

    /// Idempotently create all durable host tables and constraints under `self.prefix`.
    pub async fn migrate(&self) -> Result<(), StorageError> {
        let ddl = build_durable_ddl(&self.prefix);
        let client = self.pool.checkout().await?;
        client.batch_execute(&ddl).await.map_err(map_pg_err)?;
        Ok(())
    }

    /// Read durable confirmed cursor for `(sub_id, stream_id)`.
    pub async fn subscription_cursor(
        &self,
        sub_id: &str,
        stream_id: &str,
    ) -> Result<u64, DurableError> {
        let mut client = self.pool.checkout().await?;
        let stmt = client
            .prepare_cached(&self.sql.select_sub_cursor)
            .await
            .map_err(map_pg_err)?;
        let acked: i64 = client
            .query_opt(&stmt, &[&sub_id, &stream_id])
            .await
            .map_err(map_pg_err)?
            .ok_or(DurableError::NotFound)?
            .get(0);
        Ok(i64_to_u64(acked))
    }

    /// Schedule clearing durable in-flight subscription rows on the next subscription
    /// operation for `(sub_id, stream_id)` (preserves sync ergonomics for reconnect paths).
    pub fn reset_subscription_in_flight(&self, sub_id: &str, stream_id: &str) {
        self.pending_sub_resets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((sub_id.to_owned(), stream_id.to_owned()));
    }

    /// Immediately clear durable in-flight delivery leases for `(sub_id, stream_id)` in PostgreSQL.
    pub async fn clear_subscription_in_flight(
        &self,
        sub_id: &str,
        stream_id: &str,
    ) -> Result<(), DurableError> {
        let mut client = self.pool.checkout().await?;
        let tx = client.transaction().await.map_err(map_pg_err)?;
        advisory_lock(&tx, &self.lock_key("sub", &format!("{sub_id}:{stream_id}"))).await?;
        let del = format!(
            "DELETE FROM \"{}_sub_inflight\" WHERE subscription_id = $1 AND stream_id = $2",
            self.prefix
        );
        tx.execute(&del, &[&sub_id, &stream_id])
            .await
            .map_err(map_pg_err)?;
        tx.commit().await.map_err(map_pg_err)?;
        self.pending_sub_resets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(sub_id.to_owned(), stream_id.to_owned()));
        Ok(())
    }

    fn take_pending_sub_reset(&self, sub_id: &str, stream_id: &str) -> bool {
        self.pending_sub_resets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(sub_id.to_owned(), stream_id.to_owned()))
    }

    fn now_i64(&self) -> Result<i64, DurableError> {
        try_u64_to_i64(self.clock.now_ms(), "clock.now_ms")
    }

    fn lock_key(&self, kind: &str, id: &str) -> String {
        format!("{}:{kind}:{id}", self.prefix)
    }
}

impl<C: Clock> DurableHost for PostgresDurableHost<C> {
    fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> impl Future<Output = Result<DurableActor, DurableError>> + Send {
        let address = address.to_owned();
        let owner_id = owner_id.to_owned();
        async move {
            let now = self.now_i64()?;
            let epoch_i64 = try_u64_to_i64(epoch, "owner_epoch")?;
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &address)).await?;

            let res: Result<DurableActor, DurableError> = async {
                let sel_stmt = cache
                    .prepare(&tx, &self.sql.select_actor_claim)
                    .await
                    .map_err(map_pg_err)?;
                let existing = tx
                    .query_opt(&sel_stmt, &[&address])
                    .await
                    .map_err(map_pg_err)?;
                if let Some(row) = existing {
                    let schema_version = i32_to_u32(row.get(0));
                    let rev: i64 = row.get(1);
                    let old_epoch: i64 = row.get(2);
                    let snapshot: Vec<u8> = row.get(3);
                    let completed_seq: i64 = row.get(4);
                    if epoch_i64 <= old_epoch {
                        return Err(DurableError::StaleOwner);
                    }
                    let upd_stmt = cache
                        .prepare(&tx, &self.sql.update_actor_owner)
                        .await
                        .map_err(map_pg_err)?;
                    tx.execute(&upd_stmt, &[&address, &owner_id, &epoch_i64, &now])
                        .await
                        .map_err(map_pg_err)?;
                    Ok(DurableActor {
                        address,
                        schema_version,
                        revision: i64_to_u64(rev),
                        owner_id,
                        owner_epoch: epoch,
                        snapshot,
                        completed_seq: i64_to_u64(completed_seq),
                    })
                } else {
                    let empty: Vec<u8> = Vec::new();
                    let ins_stmt = cache
                        .prepare(&tx, &self.sql.insert_actor_init)
                        .await
                        .map_err(map_pg_err)?;
                    tx.execute(&ins_stmt, &[&address, &owner_id, &epoch_i64, &empty, &now])
                        .await
                        .map_err(map_pg_err)?;
                    Ok(DurableActor {
                        address,
                        schema_version: 0,
                        revision: 0,
                        owner_id,
                        owner_epoch: epoch,
                        snapshot: empty,
                        completed_seq: 0,
                    })
                }
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn admit(
        &self,
        req: &AdmitRequest,
    ) -> impl Future<Output = Result<AdmitOutcome, DurableError>> + Send {
        let req = req.clone();
        async move {
            if matches!(req.policy, DeliveryPolicy::BestEffort) {
                return Err(DurableError::UnsupportedPolicy(req.policy));
            }
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            // Canonical lock order: addr -> rcpt.
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &req.address)).await?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("rcpt", &req.receipt_key)).await?;
            let outcome = match admit_pg_tx(&tx, &mut cache, &self.sql, &req).await {
                Ok(out) => out,
                Err(err) => return rollback_and_return(tx, err).await,
            };
            if matches!(outcome, AdmitOutcome::Accepted { .. }) {
                self.maybe_crash(PgCrashPoint::BeforeAdmitCommit);
            }
            tx.commit().await.map_err(map_pg_err)?;
            if matches!(outcome, AdmitOutcome::Accepted { .. }) {
                self.maybe_crash(PgCrashPoint::AfterAdmitCommit);
            }
            Ok(outcome)
        }
    }

    fn peek_head(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<InboxEntry>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let stmt = client
                .prepare_cached(&self.sql.select_inbox_head)
                .await
                .map_err(map_pg_err)?;
            let row = client
                .query_opt(&stmt, &[&address])
                .await
                .map_err(map_pg_err)?;
            Ok(row.as_ref().map(row_to_inbox))
        }
    }

    fn actor(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<DurableActor>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let stmt = client
                .prepare_cached(&self.sql.select_actor_full)
                .await
                .map_err(map_pg_err)?;
            let row = client
                .query_opt(&stmt, &[&address])
                .await
                .map_err(map_pg_err)?;
            Ok(row.map(|r| DurableActor {
                address: r.get(0),
                schema_version: i32_to_u32(r.get(1)),
                revision: i64_to_u64(r.get(2)),
                owner_id: r.get(3),
                owner_epoch: i64_to_u64(r.get(4)),
                snapshot: r.get(5),
                completed_seq: i64_to_u64(r.get(6)),
            }))
        }
    }

    fn list_actor_addresses(
        &self,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<String>, DurableError>> + Send {
        let prefix = prefix.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let rows = if prefix.is_empty() {
                let stmt = client
                    .prepare_cached(&self.sql.list_actor_addresses_all)
                    .await
                    .map_err(map_pg_err)?;
                client.query(&stmt, &[]).await.map_err(map_pg_err)?
            } else if let Some(upper) = prefix_upper_bound_utf8(&prefix) {
                let stmt = client
                    .prepare_cached(&self.sql.list_actor_addresses_range)
                    .await
                    .map_err(map_pg_err)?;
                client
                    .query(&stmt, &[&prefix, &upper])
                    .await
                    .map_err(map_pg_err)?
            } else {
                let stmt = client
                    .prepare_cached(&self.sql.list_actor_addresses_ge)
                    .await
                    .map_err(map_pg_err)?;
                client.query(&stmt, &[&prefix]).await.map_err(map_pg_err)?
            };
            Ok(rows.into_iter().map(|r| r.get(0)).collect())
        }
    }

    fn receipt(
        &self,
        receipt_key: &str,
    ) -> impl Future<Output = Result<Option<DurableReceipt>, DurableError>> + Send {
        let receipt_key = receipt_key.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let stmt = client
                .prepare_cached(&self.sql.select_receipt_full)
                .await
                .map_err(map_pg_err)?;
            let row = client
                .query_opt(&stmt, &[&receipt_key])
                .await
                .map_err(map_pg_err)?;
            Ok(row.map(|r| {
                let seq = i64_to_u64(r.get(2));
                let status_str: String = r.get(3);
                DurableReceipt {
                    receipt_key: r.get(0),
                    address: r.get(1),
                    seq,
                    status: decode_receipt_status(&status_str, seq),
                    cached_outcome: r.get(4),
                    source_id: r.get(5),
                }
            }))
        }
    }

    fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> impl Future<Output = Result<AckStatus, DurableError>> + Send {
        let schedule_ops = schedule_ops.to_vec();
        let stream_guard = stream_guard.cloned();
        async move {
            validate_stream_guard_facts(stream_guard.as_ref(), &commit.kind)?;

            let (stream_ids, sched_ids) =
                collect_turn_lock_ids(stream_guard.as_ref(), &commit.kind, &schedule_ops);
            let now = self.now_i64()?;
            let expires_at = commit
                .receipt_ttl
                .map(|ttl| {
                    let add = u64::try_from(ttl.as_millis()).map_err(|_| {
                        DurableError::InvalidArgument(String::from("receipt_ttl overflows u64 ms"))
                    })?;
                    let sum = self.clock.now_ms().checked_add(add).ok_or_else(|| {
                        DurableError::InvalidArgument(String::from(
                            "receipt expiry timestamp overflows u64",
                        ))
                    })?;
                    try_u64_to_i64(sum, "expires_at_ms")
                })
                .transpose()?;
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;

            // Canonical lock order: addr -> sorted stream -> sorted sched.
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &commit.address)).await?;
            for sid in &stream_ids {
                advisory_lock_cached(&tx, &mut cache, &self.lock_key("stream", sid)).await?;
            }
            for sched_id in &sched_ids {
                advisory_lock_cached(&tx, &mut cache, &self.lock_key("sched", sched_id)).await?;
            }

            let status = match async {
                let (head_seq, receipt_key) = verify_turn_preconditions_tx(
                    &tx,
                    &mut cache,
                    &self.sql,
                    &commit,
                    stream_guard.as_ref(),
                )
                .await?;

                let (status, status_str, cached_outcome) = apply_pg_turn_commit_tx(
                    &tx,
                    &mut cache,
                    &self.sql,
                    &commit.address,
                    head_seq,
                    commit.expected_seq,
                    now,
                    commit.kind,
                )
                .await?;

                for op in &schedule_ops {
                    apply_pg_schedule_op_tx(&tx, &mut cache, &self.sql, op).await?;
                }

                let del_stmt = cache
                    .prepare(&tx, &self.sql.delete_inbox_entry)
                    .await
                    .map_err(map_pg_err)?;
                tx.execute(&del_stmt, &[&commit.address, &head_seq])
                    .await
                    .map_err(map_pg_err)?;

                let upd_stmt = cache
                    .prepare(&tx, &self.sql.update_receipt_complete)
                    .await
                    .map_err(map_pg_err)?;
                tx.execute(
                    &upd_stmt,
                    &[
                        &receipt_key,
                        &status_str,
                        &cached_outcome,
                        &now,
                        &expires_at,
                    ],
                )
                .await
                .map_err(map_pg_err)?;
                Ok(status)
            }
            .await
            {
                Ok(st) => st,
                Err(err) => return rollback_and_return(tx, err).await,
            };

            self.maybe_crash(PgCrashPoint::BeforeCompletionCommit);
            tx.commit().await.map_err(map_pg_err)?;
            self.maybe_crash(PgCrashPoint::AfterCompletionCommit);
            Ok(status)
        }
    }

    fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send {
        let address = failure.address.to_owned();
        let expected_seq = failure.expected_seq;
        let owner_id = failure.owner_id.to_owned();
        let owner_epoch = failure.owner_epoch;
        let safe_cause: String = failure.safe_cause.chars().take(256).collect();
        let backoff = failure.backoff;
        let max_attempts = failure.max_attempts;
        async move {
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &address)).await?;
            let res: Result<InboxEntry, DurableError> = async {
                verify_pg_owner_tx(&tx, &mut cache, &self.sql, &address, &owner_id, owner_epoch)
                    .await?;
                let sel_stmt = cache
                    .prepare(&tx, &self.sql.select_inbox_head)
                    .await
                    .map_err(map_pg_err)?;
                let head = tx
                    .query_opt(&sel_stmt, &[&address])
                    .await
                    .map_err(map_pg_err)?
                    .map(|r| row_to_inbox(&r))
                    .ok_or(DurableError::SequenceMismatch)?;
                if head.seq != expected_seq {
                    return Err(DurableError::SequenceMismatch);
                }
                let next_attempts = head.attempts.saturating_add(1);
                let exhausted = next_attempts >= max_attempts.max(1);
                let add = u64::try_from(backoff.as_millis()).unwrap_or(u64::MAX);
                let next_retry = self.clock.now_ms().saturating_add(add);
                let upd_stmt = cache
                    .prepare(&tx, &self.sql.update_inbox_failure)
                    .await
                    .map_err(map_pg_err)?;
                let seq_i64 = try_u64_to_i64(expected_seq, "expected_seq")?;
                let att_i32 = u32_to_i32(next_attempts);
                let nr_i64 = try_u64_to_i64(next_retry, "next_retry_ms")?;
                tx.execute(
                    &upd_stmt,
                    &[
                        &address,
                        &seq_i64,
                        &att_i32,
                        &nr_i64,
                        &safe_cause,
                        &exhausted,
                    ],
                )
                .await
                .map_err(map_pg_err)?;
                Ok(InboxEntry {
                    attempts: next_attempts,
                    next_retry_ms: next_retry,
                    last_error: Some(safe_cause),
                    exhausted,
                    ..head
                })
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            if !authorized {
                return Err(DurableError::Unauthorized);
            }
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &address)).await?;
            let res: Result<InboxEntry, DurableError> = async {
                let sel_stmt = cache
                    .prepare(&tx, &self.sql.select_inbox_head)
                    .await
                    .map_err(map_pg_err)?;
                let head = tx
                    .query_opt(&sel_stmt, &[&address])
                    .await
                    .map_err(map_pg_err)?
                    .map(|r| row_to_inbox(&r))
                    .ok_or(DurableError::NotFound)?;
                let upd_stmt = cache
                    .prepare(&tx, &self.sql.reset_inbox_head)
                    .await
                    .map_err(map_pg_err)?;
                let seq_i64 = try_u64_to_i64(head.seq, "head.seq")?;
                tx.execute(&upd_stmt, &[&address, &seq_i64])
                    .await
                    .map_err(map_pg_err)?;
                Ok(InboxEntry {
                    attempts: 0,
                    next_retry_ms: 0,
                    exhausted: false,
                    ..head
                })
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<Option<OutboxRecord>, DurableError>> + Send {
        let address = address.to_owned();
        let owner_id = owner_id.to_owned();
        async move {
            let now_u64 = self.clock.now_ms();
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &address)).await?;
            if let Err(err) =
                verify_pg_owner_tx(&tx, &mut cache, &self.sql, &address, &owner_id, owner_epoch)
                    .await
            {
                return rollback_and_return(tx, err).await;
            }

            let sel_stmt = cache
                .prepare(&tx, &self.sql.select_outbox_head)
                .await
                .map_err(map_pg_err)?;
            let Some(mut rec) = tx
                .query_opt(&sel_stmt, &[&address])
                .await
                .map_err(map_pg_err)?
                .map(|r| row_to_outbox(&r))
            else {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(None);
            };
            if rec.status == EffectStatus::Unknown {
                tx.commit().await.map_err(map_pg_err)?;
                return Err(DurableError::BlockedByUnknown(rec.id));
            }
            if rec.status == EffectStatus::Claimed && !rec.idempotent {
                let upd_stmt = cache
                    .prepare(&tx, &self.sql.update_outbox_unknown_prior)
                    .await
                    .map_err(map_pg_err)?;
                let seq_i64 = try_u64_to_i64(rec.id.seq, "effect.seq")?;
                let idx_i32 = usize_to_i32(rec.id.index);
                let cause = "unresolved prior claim on non-idempotent effect";
                tx.execute(&upd_stmt, &[&rec.id.address, &seq_i64, &idx_i32, &cause])
                    .await
                    .map_err(map_pg_err)?;
                tx.commit().await.map_err(map_pg_err)?;
                return Err(DurableError::BlockedByUnknown(rec.id));
            }
            if now_u64 < rec.next_retry_ms {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(None);
            }
            let next_attempts = rec.attempts.saturating_add(1);
            let upd_stmt = cache
                .prepare(&tx, &self.sql.update_outbox_claimed)
                .await
                .map_err(map_pg_err)?;
            let seq_i64 = try_u64_to_i64(rec.id.seq, "effect.seq")?;
            let idx_i32 = usize_to_i32(rec.id.index);
            let ep_i64 = try_u64_to_i64(owner_epoch, "owner_epoch")?;
            let att_i32 = u32_to_i32(next_attempts);
            tx.execute(
                &upd_stmt,
                &[
                    &rec.id.address,
                    &seq_i64,
                    &idx_i32,
                    &owner_id,
                    &ep_i64,
                    &att_i32,
                ],
            )
            .await
            .map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            self.maybe_crash(PgCrashPoint::AfterEffectClaim);
            rec.status = EffectStatus::Claimed;
            rec.claim_owner = Some(owner_id);
            rec.claim_epoch = owner_epoch;
            rec.attempts = next_attempts;
            Ok(Some(rec))
        }
    }

    fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let id = id.clone();
        let owner_id = owner_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &id.address)).await?;
            let res: Result<(), DurableError> = async {
                verify_pg_owner_tx(
                    &tx,
                    &mut cache,
                    &self.sql,
                    &id.address,
                    &owner_id,
                    owner_epoch,
                )
                .await?;
                let upd_stmt = cache
                    .prepare(&tx, &self.sql.update_outbox_delivered)
                    .await
                    .map_err(map_pg_err)?;
                let seq_i64 = try_u64_to_i64(id.seq, "effect.seq")?;
                let idx_i32 = usize_to_i32(id.index);
                let ep_i64 = try_u64_to_i64(owner_epoch, "owner_epoch")?;
                let updated = tx
                    .execute(&upd_stmt, &[&id.address, &seq_i64, &idx_i32, &ep_i64])
                    .await
                    .map_err(map_pg_err)?;
                if updated == 0 {
                    return Err(DurableError::StaleOwner);
                }
                Ok(())
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let id = id.clone();
        let owner_id = owner_id.to_owned();
        let bounded: String = safe_cause.chars().take(256).collect();
        async move {
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &id.address)).await?;
            let res: Result<(), DurableError> = async {
                verify_pg_owner_tx(
                    &tx,
                    &mut cache,
                    &self.sql,
                    &id.address,
                    &owner_id,
                    owner_epoch,
                )
                .await?;
                let upd_stmt = cache
                    .prepare(&tx, &self.sql.update_outbox_unknown)
                    .await
                    .map_err(map_pg_err)?;
                let seq_i64 = try_u64_to_i64(id.seq, "effect.seq")?;
                let idx_i32 = usize_to_i32(id.index);
                let ep_i64 = try_u64_to_i64(owner_epoch, "owner_epoch")?;
                let updated = tx
                    .execute(
                        &upd_stmt,
                        &[&id.address, &seq_i64, &idx_i32, &bounded, &ep_i64],
                    )
                    .await
                    .map_err(map_pg_err)?;
                if updated == 0 {
                    return Err(DurableError::StaleOwner);
                }
                Ok(())
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
        let id = id.clone();
        let owner_id = owner_id.to_owned();
        let bounded: String = safe_cause.chars().take(256).collect();
        async move {
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &id.address)).await?;
            let res: Result<EffectStatus, DurableError> = async {
                verify_pg_owner_tx(
                    &tx,
                    &mut cache,
                    &self.sql,
                    &id.address,
                    &owner_id,
                    owner_epoch,
                )
                .await?;
                let sel_stmt = cache
                    .prepare(&tx, &self.sql.select_outbox_attempts)
                    .await
                    .map_err(map_pg_err)?;
                let seq_i64 = try_u64_to_i64(id.seq, "effect.seq")?;
                let idx_i32 = usize_to_i32(id.index);
                let ep_i64 = try_u64_to_i64(owner_epoch, "owner_epoch")?;
                let attempts = i32_to_u32(
                    tx.query_opt(&sel_stmt, &[&id.address, &seq_i64, &idx_i32, &ep_i64])
                        .await
                        .map_err(map_pg_err)?
                        .ok_or(DurableError::StaleOwner)?
                        .get(0),
                );
                let (next_status, status_str, next_retry) = match retry_after {
                    Some(delay) if attempts < max_attempts.max(1) => {
                        let add = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
                        (
                            EffectStatus::Pending,
                            "pending",
                            self.clock.now_ms().saturating_add(add),
                        )
                    }
                    _ => (EffectStatus::Failed, "failed", 0),
                };
                let upd_stmt = cache
                    .prepare(&tx, &self.sql.update_outbox_retry)
                    .await
                    .map_err(map_pg_err)?;
                let nr_i64 = try_u64_to_i64(next_retry, "next_retry_ms")?;
                tx.execute(
                    &upd_stmt,
                    &[
                        &id.address,
                        &seq_i64,
                        &idx_i32,
                        &status_str,
                        &nr_i64,
                        &bounded,
                    ],
                )
                .await
                .map_err(map_pg_err)?;
                Ok(next_status)
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
        let id = id.clone();
        async move {
            if !authorized {
                return Err(DurableError::Unauthorized);
            }
            let (status, status_str) = match action {
                ReconcileAction::ConfirmDelivered => (EffectStatus::Delivered, "delivered"),
                ReconcileAction::RequeuePending => (EffectStatus::Pending, "pending"),
                ReconcileAction::MarkFailed => (EffectStatus::Failed, "failed"),
            };
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("addr", &id.address)).await?;
            let upd = format!(
                "UPDATE \"{}_outbox\" SET status = $4, next_retry_ms = 0
                 WHERE address = $1 AND seq = $2 AND idx = $3 AND status = 'unknown'",
                self.prefix
            );
            let seq_i64 = try_u64_to_i64(id.seq, "effect.seq")?;
            let idx_i32 = usize_to_i32(id.index);
            let updated = match tx
                .execute(&upd, &[&id.address, &seq_i64, &idx_i32, &status_str])
                .await
                .map_err(map_pg_err)
            {
                Ok(n) => n,
                Err(err) => return rollback_and_return(tx, err.into()).await,
            };
            if updated == 0 {
                return rollback_and_return(tx, DurableError::NotFound).await;
            }
            tx.commit().await.map_err(map_pg_err)?;
            Ok(status)
        }
    }

    fn outbox_for(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Vec<OutboxRecord>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let stmt = client
                .prepare_cached(&self.sql.select_outbox_for)
                .await
                .map_err(map_pg_err)?;
            let rows = client.query(&stmt, &[&address]).await.map_err(map_pg_err)?;
            Ok(rows.iter().map(row_to_outbox).collect())
        }
    }

    fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let source_stream = source_stream.to_owned();
        async move {
            let client = self.pool.checkout().await?;
            let sql = format!(
                "INSERT INTO \"{}_ingress_cursor\" (source_stream, confirmed_offset)
                 VALUES ($1, $2)
                 ON CONFLICT (source_stream) DO UPDATE SET
                   confirmed_offset = GREATEST(\"{}_ingress_cursor\".confirmed_offset, EXCLUDED.confirmed_offset)",
                self.prefix, self.prefix
            );
            client
                .execute(&sql, &[&source_stream, &confirmed_offset])
                .await
                .map_err(map_pg_err)?;
            Ok(())
        }
    }

    fn confirmed_source_offset(
        &self,
        source_stream: &str,
    ) -> impl Future<Output = Result<i64, DurableError>> + Send {
        let source_stream = source_stream.to_owned();
        async move {
            let client = self.pool.checkout().await?;
            let sql = format!(
                "SELECT confirmed_offset FROM \"{}_ingress_cursor\" WHERE source_stream = $1",
                self.prefix
            );
            Ok(client
                .query_opt(&sql, &[&source_stream])
                .await
                .map_err(map_pg_err)?
                .map_or(0, |r| r.get(0)))
        }
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        let now = self.now_i64()?;
        let client = self.pool.checkout().await?;
        let p = &self.prefix;
        let sql = format!(
            "DELETE FROM \"{p}_receipts\" r
             WHERE r.status != 'accepted'
               AND r.expires_at_ms IS NOT NULL
               AND r.expires_at_ms <= $1
               AND (
                   r.source_stream IS NULL
                   OR r.source_id IS NULL
                   OR r.source_id < COALESCE(
                       (SELECT c.confirmed_offset FROM \"{p}_ingress_cursor\" c
                        WHERE c.source_stream = r.source_stream),
                       0
                   )
               )"
        );
        let removed = client.execute(&sql, &[&now]).await.map_err(map_pg_err)?;
        Ok(usize::try_from(removed).unwrap_or(0))
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        if limit == 0 {
            return Ok(0);
        }
        let lim = i64::try_from(limit).unwrap_or(i64::MAX);
        let client = self.pool.checkout().await?;
        let p = &self.prefix;
        let sql = format!(
            "DELETE FROM \"{p}_outbox\"
             WHERE ctid IN (
                 SELECT ctid FROM \"{p}_outbox\"
                 WHERE status = 'delivered'
                 ORDER BY address ASC, seq ASC, idx ASC
                 LIMIT $1
             )"
        );
        let removed = client.execute(&sql, &[&lim]).await.map_err(map_pg_err)?;
        Ok(usize::try_from(removed).unwrap_or(0))
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        if limit == 0 {
            return Ok(0);
        }
        let lim = i64::try_from(limit).unwrap_or(i64::MAX);
        let client = self.pool.checkout().await?;
        let p = &self.prefix;
        let sql = format!(
            "DELETE FROM \"{p}_domain_ops\"
             WHERE op_key IN (
                 SELECT op_key FROM \"{p}_domain_ops\"
                 ORDER BY op_key ASC
                 LIMIT $1
             )"
        );
        let removed = client.execute(&sql, &[&lim]).await.map_err(map_pg_err)?;
        Ok(usize::try_from(removed).unwrap_or(0))
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        if limit == 0 {
            return Ok(0);
        }
        let lim = i64::try_from(limit).unwrap_or(i64::MAX);
        let client = self.pool.checkout().await?;
        let p = &self.prefix;
        let sql = format!(
            "DELETE FROM \"{p}_timers\"
             WHERE schedule_id IN (
                 SELECT schedule_id FROM \"{p}_timers\"
                 WHERE active = FALSE
                 ORDER BY schedule_id ASC
                 LIMIT $1
             )"
        );
        let removed = client.execute(&sql, &[&lim]).await.map_err(map_pg_err)?;
        Ok(usize::try_from(removed).unwrap_or(0))
    }

    fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        let cap = usize_to_i32(max_in_flight.max(1));
        async move {
            let client = self.pool.checkout().await?;
            let ins = format!(
                "INSERT INTO \"{}_subscriptions\" (subscription_id, stream_id, acked_pos, max_in_flight)
                 VALUES ($1, $2, 0, $3)
                 ON CONFLICT (subscription_id, stream_id) DO NOTHING",
                self.prefix
            );
            client
                .execute(&ins, &[&sub_id, &stream_id, &cap])
                .await
                .map_err(map_pg_err)?;
            let sel = format!(
                "SELECT acked_pos FROM \"{}_subscriptions\"
                 WHERE subscription_id = $1 AND stream_id = $2",
                self.prefix
            );
            let acked: i64 = client
                .query_one(&sel, &[&sub_id, &stream_id])
                .await
                .map_err(map_pg_err)?
                .get(0);
            Ok(i64_to_u64(acked))
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "transactional multi-worker shared in-flight lease cleanup, gap verification, and bounded event claim"
    )]
    fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            let now_ms = self.clock.now_ms();
            let now_i64 = try_u64_to_i64(now_ms, "clock.now_ms")?;
            let lease_ms = u64::try_from(self.sub_in_flight_lease.as_millis()).unwrap_or(u64::MAX);
            let lease_until_i64 = try_u64_to_i64(
                now_ms.saturating_add(lease_ms).min(i64::MAX as u64),
                "leased_until_ms",
            )?;
            let pending_reset = self.take_pending_sub_reset(&sub_id, &stream_id);

            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("sub", &format!("{sub_id}:{stream_id}"))).await?;

            if pending_reset {
                let clr = format!(
                    "DELETE FROM \"{}_sub_inflight\" WHERE subscription_id = $1 AND stream_id = $2",
                    self.prefix
                );
                tx.execute(&clr, &[&sub_id, &stream_id])
                    .await
                    .map_err(map_pg_err)?;
            }

            let expire_sql = format!(
                "DELETE FROM \"{}_sub_inflight\"
                 WHERE subscription_id = $1 AND stream_id = $2
                   AND state = 'delivered' AND leased_until_ms <= $3",
                self.prefix
            );
            tx.execute(&expire_sql, &[&sub_id, &stream_id, &now_i64])
                .await
                .map_err(map_pg_err)?;

            let sel_sub = format!(
                "SELECT acked_pos, max_in_flight FROM \"{}_subscriptions\"
                 WHERE subscription_id = $1 AND stream_id = $2",
                self.prefix
            );
            let Some(sub_row) = tx
                .query_opt(&sel_sub, &[&sub_id, &stream_id])
                .await
                .map_err(map_pg_err)?
            else {
                return rollback_and_return(tx, DurableError::NotFound).await;
            };
            let acked_pos: i64 = sub_row.get(0);
            let max_in_flight: i32 = sub_row.get(1);
            let expected_next = i64_to_u64(acked_pos).saturating_add(1);
            let inflight_cap = usize::try_from(max_in_flight).unwrap_or(1).max(1);

            let (delivered_set, acked_set) =
                load_pg_sub_inflight_tx(&tx, &self.prefix, &sub_id, &stream_id).await?;
            let available = inflight_cap.saturating_sub(delivered_set.len());
            if available == 0 {
                tx.commit().await.map_err(map_pg_err)?;
                return Err(DurableError::InFlightLimit);
            }

            let Some(meta) = load_pg_stream_meta_tx(&tx, &self.prefix, &stream_id).await? else {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(SubscriptionPoll::Events(Vec::new()));
            };
            if meta.earliest > 0 && expected_next < meta.earliest {
                let earliest_available = meta.earliest;
                let latest_position = meta.latest;
                let checkpoint = match verified_pg_gap_checkpoint_tx(
                    &tx,
                    &self.prefix,
                    &stream_id,
                    meta,
                )
                .await
                {
                    Ok(cp) => cp,
                    Err(err) => return rollback_and_return(tx, err).await,
                };
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(SubscriptionPoll::Gap {
                    report: GapReport {
                        expected_next,
                        earliest_available,
                        latest_position,
                    },
                    checkpoint,
                });
            }

            let cap = limit.max(1).min(available);
            let mut occupied = delivered_set;
            occupied.extend(acked_set);
            let events = match fetch_deliverable_events_tx(
                &tx,
                &self.prefix,
                &stream_id,
                expected_next,
                cap,
                inflight_cap,
                &mut occupied,
            )
            .await
            {
                Ok(evs) => evs,
                Err(err) => return rollback_and_return(tx, err).await,
            };

            let ins_sql = format!(
                "INSERT INTO \"{}_sub_inflight\" (subscription_id, stream_id, pos, state, leased_until_ms)
                 VALUES ($1, $2, $3, 'delivered', $4)
                 ON CONFLICT (subscription_id, stream_id, pos) DO UPDATE
                 SET state = 'delivered', leased_until_ms = EXCLUDED.leased_until_ms",
                self.prefix
            );
            for ev in &events {
                let pos_i64 = try_u64_to_i64(ev.position, "stream.position")?;
                if let Err(err) = tx
                    .execute(&ins_sql, &[&sub_id, &stream_id, &pos_i64, &lease_until_i64])
                    .await
                    .map_err(map_pg_err)
                {
                    return rollback_and_return(tx, err.into()).await;
                }
            }
            tx.commit().await.map_err(map_pg_err)?;
            Ok(SubscriptionPoll::Events(events))
        }
    }

    fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            let pending_reset = self.take_pending_sub_reset(&sub_id, &stream_id);
            let pos_i64 = try_u64_to_i64(position, "ack.position")?;

            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("sub", &format!("{sub_id}:{stream_id}"))).await?;
            let res: Result<u64, DurableError> = async {
                if pending_reset {
                    let clr = format!(
                        "DELETE FROM \"{}_sub_inflight\" WHERE subscription_id = $1 AND stream_id = $2",
                        self.prefix
                    );
                    tx.execute(&clr, &[&sub_id, &stream_id])
                        .await
                        .map_err(map_pg_err)?;
                }
                let sel = format!(
                    "SELECT acked_pos FROM \"{}_subscriptions\"
                     WHERE subscription_id = $1 AND stream_id = $2",
                    self.prefix
                );
                let cur: i64 = tx
                    .query_opt(&sel, &[&sub_id, &stream_id])
                    .await
                    .map_err(map_pg_err)?
                    .ok_or(DurableError::NotFound)?
                    .get(0);
                let acked = i64_to_u64(cur);
                if position <= acked {
                    return Ok(acked);
                }

                let (_, mut acked_set) =
                    load_pg_sub_inflight_tx(&tx, &self.prefix, &sub_id, &stream_id).await?;
                acked_set.insert(position);

                let mut next_acked = acked;
                while acked_set.remove(&next_acked.saturating_add(1)) {
                    next_acked = next_acked.saturating_add(1);
                }

                let acked_i64 = try_u64_to_i64(next_acked, "acked_pos")?;
                let upd = format!(
                    "UPDATE \"{}_subscriptions\" SET acked_pos = $3
                     WHERE subscription_id = $1 AND stream_id = $2",
                    self.prefix
                );
                tx.execute(&upd, &[&sub_id, &stream_id, &acked_i64])
                    .await
                    .map_err(map_pg_err)?;

                let prune_inflight = format!(
                    "DELETE FROM \"{}_sub_inflight\"
                     WHERE subscription_id = $1 AND stream_id = $2 AND pos <= $3",
                    self.prefix
                );
                tx.execute(&prune_inflight, &[&sub_id, &stream_id, &acked_i64])
                    .await
                    .map_err(map_pg_err)?;

                if position > next_acked {
                    let upsert_ack = format!(
                        "INSERT INTO \"{}_sub_inflight\" (subscription_id, stream_id, pos, state, leased_until_ms)
                         VALUES ($1, $2, $3, 'acked', 0)
                         ON CONFLICT (subscription_id, stream_id, pos) DO UPDATE
                         SET state = 'acked', leased_until_ms = 0",
                        self.prefix
                    );
                    tx.execute(&upsert_ack, &[&sub_id, &stream_id, &pos_i64])
                        .await
                        .map_err(map_pg_err)?;
                }
                Ok(next_acked)
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            let pos_i64 = try_u64_to_i64(checkpoint_pos, "checkpoint_pos")?;
            let _ = self.take_pending_sub_reset(&sub_id, &stream_id);

            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("sub", &format!("{sub_id}:{stream_id}"))).await?;
            let upd = format!(
                "UPDATE \"{}_subscriptions\" SET acked_pos = $3
                 WHERE subscription_id = $1 AND stream_id = $2",
                self.prefix
            );
            let updated = tx
                .execute(&upd, &[&sub_id, &stream_id, &pos_i64])
                .await
                .map_err(map_pg_err)?;
            if updated == 0 {
                return rollback_and_return(tx, DurableError::NotFound).await;
            }
            let clr = format!(
                "DELETE FROM \"{}_sub_inflight\" WHERE subscription_id = $1 AND stream_id = $2",
                self.prefix
            );
            tx.execute(&clr, &[&sub_id, &stream_id])
                .await
                .map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(())
        }
    }

    fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client
                .build_transaction()
                .isolation_level(IsolationLevel::RepeatableRead)
                .read_only(true)
                .start()
                .await
                .map_err(map_pg_err)?;
            let expected_next = after_pos.saturating_add(1);
            let Some(meta) = load_pg_stream_meta_tx(&tx, &self.prefix, &stream_id).await? else {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(SubscriptionPoll::Events(Vec::new()));
            };
            if meta.earliest > 0 && expected_next < meta.earliest {
                let earliest_available = meta.earliest;
                let latest_position = meta.latest;
                let checkpoint = match verified_pg_gap_checkpoint_tx(
                    &tx,
                    &self.prefix,
                    &stream_id,
                    meta,
                )
                .await
                {
                    Ok(cp) => cp,
                    Err(err) => return rollback_and_return(tx, err).await,
                };
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(SubscriptionPoll::Gap {
                    report: GapReport {
                        expected_next,
                        earliest_available,
                        latest_position,
                    },
                    checkpoint,
                });
            }
            let sql = format!(
                "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
                 FROM \"{}_stream\" WHERE stream_id = $1 AND pos >= $2 ORDER BY pos ASC LIMIT $3",
                self.prefix
            );
            let exp_i64 = try_u64_to_i64(expected_next, "expected_next")?;
            let lim_i64 = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
            let rows = tx
                .query(&sql, &[&stream_id, &exp_i64, &lim_i64])
                .await
                .map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(SubscriptionPoll::Events(
                rows.iter().map(row_to_stream_event).collect(),
            ))
        }
    }

    fn stream_revision(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let stmt = client
                .prepare_cached(&self.sql.select_stream_rev)
                .await
                .map_err(map_pg_err)?;
            Ok(client
                .query_opt(&stmt, &[&stream_id])
                .await
                .map_err(map_pg_err)?
                .map_or(0, |r| i64_to_u64(r.get(0))))
        }
    }

    fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("stream", &stream_id)).await?;
            let sel = format!(
                "SELECT COALESCE(MAX(generation), 0) FROM \"{}_stream_checkpoints\" WHERE stream_id = $1",
                self.prefix
            );
            let prev: i64 = tx
                .query_one(&sel, &[&stream_id])
                .await
                .map_err(map_pg_err)?
                .get(0);
            let generation = i64_to_u64(prev).saturating_add(1);
            let cp = VerifiedCheckpoint::new(
                &stream_id,
                generation,
                position,
                schema_version,
                snapshot,
                CheckpointState::Staging,
            );
            let ins = format!(
                "INSERT INTO \"{}_stream_checkpoints\"
                 (stream_id, generation, position, schema_version, snapshot, crc32, state)
                 VALUES ($1, $2, $3, $4, $5, $6, 'staging')",
                self.prefix
            );
            let gen_i64 = try_u64_to_i64(cp.generation, "checkpoint.generation")?;
            let pos_i64 = try_u64_to_i64(cp.position, "checkpoint.position")?;
            let sch_i32 = u32_to_i32(cp.schema_version);
            let crc_i64 = i64::from(cp.crc32);
            tx.execute(
                &ins,
                &[
                    &cp.stream_id,
                    &gen_i64,
                    &pos_i64,
                    &sch_i32,
                    &cp.snapshot,
                    &crc_i64,
                ],
            )
            .await
            .map_err(map_pg_err)?;
            self.maybe_crash(PgCrashPoint::BeforeCheckpointInstall);
            tx.commit().await.map_err(map_pg_err)?;
            self.maybe_crash(PgCrashPoint::AfterCheckpointInstallBeforePromote);
            Ok(cp)
        }
    }

    fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send
    where
        F: Fn(u32, &[u8]) -> Result<(), String> + Send,
    {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("stream", &stream_id)).await?;

            let promoted = match promote_pg_checkpoint_tx(
                &tx,
                &self.prefix,
                &stream_id,
                generation,
                verify_snapshot,
            )
            .await
            {
                Ok(cp) => cp,
                Err(err) => return rollback_and_return(tx, err).await,
            };
            tx.commit().await.map_err(map_pg_err)?;
            self.maybe_crash(PgCrashPoint::AfterCheckpointPromoteBeforePrune);
            Ok(promoted)
        }
    }

    fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> impl Future<Output = Result<CompactionReport, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let batch_limit = i64::try_from(policy.prune_batch_size.max(1)).unwrap_or(500);
            let mut total_pruned = 0usize;
            let mut any_retained_by_audit = false;
            let mut any_retained_by_subscribers = false;

            loop {
                let mut client = self.pool.checkout().await?;
                let tx = client.transaction().await.map_err(map_pg_err)?;
                advisory_lock(&tx, &self.lock_key("stream", &stream_id)).await?;

                let step = match prune_one_pg_batch_tx(
                    &tx,
                    &self.prefix,
                    &stream_id,
                    retain_from_pos,
                    policy,
                    batch_limit,
                )
                .await
                {
                    Ok(s) => s,
                    Err(err) => return rollback_and_return(tx, err).await,
                };
                tx.commit().await.map_err(map_pg_err)?;

                any_retained_by_audit |= step.plan.retained_by_audit;
                any_retained_by_subscribers |= step.plan.retained_by_subscribers;
                if let Some(earliest_pos) = step.finished_earliest {
                    return Ok(CompactionReport {
                        checkpoint_generation: step.active_cp.generation,
                        checkpoint_position: step.active_cp.position,
                        pruned_events: total_pruned,
                        earliest_pos,
                        retained_by_audit: any_retained_by_audit,
                        retained_by_subscribers: any_retained_by_subscribers,
                    });
                }
                total_pruned += step.pruned;
                self.maybe_crash(PgCrashPoint::DuringPrune);
            }
        }
    }

    fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<Vec<VerifiedCheckpoint>, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client
                .build_transaction()
                .isolation_level(IsolationLevel::RepeatableRead)
                .read_only(true)
                .start()
                .await
                .map_err(map_pg_err)?;
            let cps = load_pg_checkpoints_tx(&tx, &self.prefix, &stream_id).await?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(cps)
        }
    }

    fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<(u64, u64, Vec<StreamEvent>), DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client
                .build_transaction()
                .isolation_level(IsolationLevel::RepeatableRead)
                .read_only(true)
                .start()
                .await
                .map_err(map_pg_err)?;
            let Some(meta) = load_pg_stream_meta_tx(&tx, &self.prefix, &stream_id).await? else {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok((0, 0, Vec::new()));
            };
            let events = load_pg_stream_events_tx(&tx, &self.prefix, &stream_id).await?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok((meta.earliest, meta.latest, events))
        }
    }

    fn load_replay_snapshot(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<ReplaySnapshot, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client
                .build_transaction()
                .isolation_level(IsolationLevel::RepeatableRead)
                .read_only(true)
                .start()
                .await
                .map_err(map_pg_err)?;
            let checkpoints = load_pg_checkpoints_tx(&tx, &self.prefix, &stream_id).await?;
            let Some(meta) = load_pg_stream_meta_tx(&tx, &self.prefix, &stream_id).await? else {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(ReplaySnapshot {
                    checkpoints,
                    earliest_pos: 0,
                    latest_pos: 0,
                    events: Vec::new(),
                });
            };
            let events = load_pg_stream_events_tx(&tx, &self.prefix, &stream_id).await?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(ReplaySnapshot {
                checkpoints,
                earliest_pos: meta.earliest,
                latest_pos: meta.latest,
                events,
            })
        }
    }

    fn upsert_schedule(
        &self,
        spec: &ScheduleSpec,
    ) -> impl Future<Output = Result<ScheduleRecord, DurableError>> + Send {
        let spec = spec.clone();
        async move {
            let mut client = self.pool.checkout().await?;
            let (tx, mut cache) = client.transaction_with_cache().await.map_err(map_pg_err)?;
            advisory_lock_cached(&tx, &mut cache, &self.lock_key("sched", &spec.schedule_id))
                .await?;
            apply_pg_schedule_op_tx(
                &tx,
                &mut cache,
                &self.sql,
                &ScheduleOp::Upsert(spec.clone()),
            )
            .await?;
            let rec = load_pg_schedule_tx(&tx, &self.prefix, &spec.schedule_id)
                .await?
                .ok_or(DurableError::NotFound)?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(rec)
        }
    }

    fn cancel_schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<bool, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("sched", &schedule_id)).await?;
            let upd = format!(
                "UPDATE \"{}_timers\" SET active = FALSE WHERE schedule_id = $1 AND active = TRUE",
                self.prefix
            );
            let changed = tx
                .execute(&upd, &[&schedule_id])
                .await
                .map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(changed > 0)
        }
    }

    fn schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<Option<ScheduleRecord>, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            let client = self.pool.checkout().await?;
            let sql = format!(
                "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                        payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                        inbox_capacity, active, unknown_preserved
                 FROM \"{}_timers\" WHERE schedule_id = $1",
                self.prefix
            );
            let row = client
                .query_opt(&sql, &[&schedule_id])
                .await
                .map_err(map_pg_err)?;
            match row {
                Some(r) => Ok(Some(row_to_schedule(&r)?)),
                None => Ok(None),
            }
        }
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        let client = self.pool.checkout().await?;
        let sql = format!(
            "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                    payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                    inbox_capacity, active, unknown_preserved
             FROM \"{}_timers\" WHERE active = TRUE
             ORDER BY next_run_ms ASC, schedule_id COLLATE \"C\" ASC",
            self.prefix
        );
        let rows = client.query(&sql, &[]).await.map_err(map_pg_err)?;
        rows.iter().map(row_to_schedule).collect()
    }

    fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> impl Future<Output = Result<Vec<DueOccurrence>, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            let now = self.clock.now_ms();
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            advisory_lock(&tx, &self.lock_key("sched", &schedule_id)).await?;
            let res: Result<Vec<DueOccurrence>, DurableError> = async {
                let Some(rec) = load_pg_schedule_tx(&tx, &self.prefix, &schedule_id).await? else {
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
                let upd = format!(
                    "UPDATE \"{}_timers\"
                     SET occurrence_seq = $4, next_run_ms = $5, active = $6, unknown_preserved = FALSE
                     WHERE schedule_id = $1 AND generation = $2 AND next_run_ms = $3 AND active = TRUE",
                    self.prefix
                );
                let exp_gen = try_u64_to_i64(expected_generation, "expected_generation")?;
                let exp_nr = try_u64_to_i64(expected_next_run_ms, "expected_next_run_ms")?;
                let next_occ = try_u64_to_i64(plan.next_occurrence_seq, "next_occurrence_seq")?;
                let next_nr = try_u64_to_i64(plan.next_run_ms, "next_run_ms")?;
                let updated = tx
                    .execute(
                        &upd,
                        &[
                            &schedule_id,
                            &exp_gen,
                            &exp_nr,
                            &next_occ,
                            &next_nr,
                            &plan.next_active,
                        ],
                    )
                    .await
                    .map_err(map_pg_err)?;
                if updated == 0 {
                    return Ok(Vec::new());
                }
                Ok(plan.occurrences)
            }
            .await;
            finish_or_rollback(tx, res).await
        }
    }

    fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> impl Future<Output = Result<AdmitDueReport, DurableError>> + Send {
        let known = known_handlers.cloned();
        async move {
            let now = self.clock.now_ms();
            let now_i64 = try_u64_to_i64(now, "clock.now_ms")?;
            let due_targets: Vec<(String, String)> = {
                let client = self.pool.checkout().await?;
                let sql = format!(
                    "SELECT schedule_id, target_address FROM \"{}_timers\"
                     WHERE active = TRUE AND next_run_ms <= $1
                     ORDER BY next_run_ms ASC, schedule_id COLLATE \"C\" ASC",
                    self.prefix
                );
                client
                    .query(&sql, &[&now_i64])
                    .await
                    .map_err(map_pg_err)?
                    .into_iter()
                    .map(|r| (r.get(0), r.get(1)))
                    .collect()
            };

            let mut report = AdmitDueReport::default();
            for (schedule_id, mut target_address) in due_targets {
                for _attempt in 0..4 {
                    let mut client = self.pool.checkout().await?;
                    let (tx, mut cache) =
                        client.transaction_with_cache().await.map_err(map_pg_err)?;
                    // Canonical lock order matching `complete_turn_guarded`:
                    // acquire `addr:{target_address}` FIRST, then `sched:{schedule_id}` SECOND!
                    advisory_lock_cached(&tx, &mut cache, &self.lock_key("addr", &target_address))
                        .await?;
                    advisory_lock_cached(&tx, &mut cache, &self.lock_key("sched", &schedule_id))
                        .await?;

                    let Some(rec) = load_pg_schedule_tx(&tx, &self.prefix, &schedule_id).await?
                    else {
                        tx.rollback().await.map_err(map_pg_err)?;
                        break;
                    };
                    if !rec.active || now < rec.next_run_ms {
                        tx.rollback().await.map_err(map_pg_err)?;
                        break;
                    }
                    if rec.target_address != target_address {
                        target_address = rec.target_address;
                        tx.rollback().await.map_err(map_pg_err)?;
                        continue;
                    }

                    match admit_one_pg_schedule_tx(
                        &tx,
                        &mut cache,
                        &self.prefix,
                        &self.sql,
                        &rec,
                        now,
                        known.as_ref(),
                    )
                    .await
                    {
                        Ok(Some(batch)) => {
                            tx.commit().await.map_err(map_pg_err)?;
                            report.admitted.extend(batch);
                            break;
                        }
                        Ok(None) => {
                            tx.rollback().await.map_err(map_pg_err)?;
                            break;
                        }
                        Err(DurableError::InboxFull) => {
                            tx.rollback().await.map_err(map_pg_err)?;
                            report.deferred_full.push(schedule_id);
                            break;
                        }
                        Err(other) => return rollback_and_return(tx, other).await,
                    }
                }
            }
            Ok(report)
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "single REPEATABLE READ PostgreSQL diagnostics transaction collects counts, unknown effects, exhausted heads, and lag atomically"
    )]
    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        let p = &self.prefix;
        let mut client = self.pool.checkout().await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await
            .map_err(map_pg_err)?;

        let actors_count =
            pg_count_tx(&tx, &format!("SELECT COUNT(*) FROM \"{p}_actors\"")).await?;
        let pending_inbox_total =
            pg_count_tx(&tx, &format!("SELECT COUNT(*) FROM \"{p}_inbox\"")).await?;
        let pending_outbox_total = pg_count_tx(
            &tx,
            &format!("SELECT COUNT(*) FROM \"{p}_outbox\" WHERE status IN ('pending', 'claimed')"),
        )
        .await?;
        let failed_outbox_total = pg_count_tx(
            &tx,
            &format!("SELECT COUNT(*) FROM \"{p}_outbox\" WHERE status = 'failed'"),
        )
        .await?;
        let unpruned_receipts =
            pg_count_tx(&tx, &format!("SELECT COUNT(*) FROM \"{p}_receipts\"")).await?;
        let active_schedules = pg_count_tx(
            &tx,
            &format!("SELECT COUNT(*) FROM \"{p}_timers\" WHERE active = TRUE"),
        )
        .await?;

        let unk_sql = format!(
            "SELECT u.address, u.seq, u.idx, u.target, u.attempts, u.last_error,
                    (SELECT COUNT(*) FROM \"{p}_outbox\" o
                     WHERE o.address = u.address
                       AND o.status IN ('pending', 'claimed', 'unknown')
                       AND (o.seq > u.seq OR (o.seq = u.seq AND o.idx > u.idx)))
             FROM \"{p}_outbox\" u
             WHERE u.status = 'unknown'
             ORDER BY u.address ASC, u.seq ASC, u.idx ASC"
        );
        let unknown_effects = tx
            .query(&unk_sql, &[])
            .await
            .map_err(map_pg_err)?
            .into_iter()
            .map(|r| UnknownEffectInfo {
                id: DurableEffectId {
                    address: r.get(0),
                    seq: i64_to_u64(r.get(1)),
                    index: usize::try_from(r.get::<_, i32>(2)).unwrap_or(0),
                },
                target: r.get(3),
                attempts: i32_to_u32(r.get(4)),
                last_error: r.get(5),
                blocked_count: usize::try_from(r.get::<_, i64>(6)).unwrap_or(0),
            })
            .collect();

        let exh_sql = format!(
            "SELECT i.address, i.seq, i.receipt_key, i.attempts, i.last_error,
                    (SELECT COUNT(*) FROM \"{p}_inbox\" c WHERE c.address = i.address)
             FROM \"{p}_inbox\" i
             WHERE i.exhausted = TRUE
               AND i.seq = (SELECT MIN(m.seq) FROM \"{p}_inbox\" m WHERE m.address = i.address)
             ORDER BY i.address ASC"
        );
        let exhausted_inboxes = tx
            .query(&exh_sql, &[])
            .await
            .map_err(map_pg_err)?
            .into_iter()
            .map(|r| ExhaustedInboxInfo {
                address: r.get(0),
                seq: i64_to_u64(r.get(1)),
                receipt_key: r.get(2),
                attempts: i32_to_u32(r.get(3)),
                last_error: r.get(4),
                pending_count: usize::try_from(r.get::<_, i64>(5)).unwrap_or(0),
            })
            .collect();

        let sub_sql = format!(
            "SELECT s.subscription_id, s.stream_id, s.acked_pos,
                    COALESCE(m.earliest_pos, 0), COALESCE(m.latest_pos, 0)
             FROM \"{p}_subscriptions\" s
             LEFT JOIN \"{p}_stream_meta\" m ON m.stream_id = s.stream_id
             ORDER BY s.subscription_id ASC, s.stream_id ASC"
        );
        let subscriptions = tx
            .query(&sub_sql, &[])
            .await
            .map_err(map_pg_err)?
            .into_iter()
            .map(|r| {
                let acked_pos = i64_to_u64(r.get(2));
                let earliest_pos = i64_to_u64(r.get(3));
                let latest_pos = i64_to_u64(r.get(4));
                SubscriptionLagInfo {
                    subscription_id: r.get(0),
                    stream_id: r.get(1),
                    acked_pos,
                    earliest_pos,
                    latest_pos,
                    lag: latest_pos.saturating_sub(acked_pos),
                    gap_detected: earliest_pos > acked_pos.saturating_add(1),
                }
            })
            .collect();

        tx.commit().await.map_err(map_pg_err)?;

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
}

async fn pg_count_tx(tx: &Transaction<'_>, sql: &str) -> Result<usize, DurableError> {
    let raw: i64 = tx.query_one(sql, &[]).await.map_err(map_pg_err)?.get(0);
    Ok(usize::try_from(raw).unwrap_or(0))
}

async fn load_pg_sub_inflight_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    sub_id: &str,
    stream_id: &str,
) -> Result<(BTreeSet<u64>, BTreeSet<u64>), DurableError> {
    let sql = format!(
        "SELECT pos, state FROM \"{prefix}_sub_inflight\"
         WHERE subscription_id = $1 AND stream_id = $2"
    );
    let rows = tx
        .query(&sql, &[&sub_id, &stream_id])
        .await
        .map_err(map_pg_err)?;
    let mut delivered = BTreeSet::new();
    let mut acked = BTreeSet::new();
    for r in rows {
        let pos = i64_to_u64(r.get(0));
        let st: String = r.get(1);
        if st == "acked" {
            acked.insert(pos);
        } else {
            delivered.insert(pos);
        }
    }
    Ok((delivered, acked))
}

fn build_durable_ddl(p: &str) -> String {
    let mut ddl = String::with_capacity(2400);
    let _ = write!(
        ddl,
        "CREATE TABLE IF NOT EXISTS \"{p}_actors\" (
            address TEXT PRIMARY KEY NOT NULL, schema_version INT NOT NULL,
            revision BIGINT NOT NULL, owner_id TEXT NOT NULL, owner_epoch BIGINT NOT NULL,
            snapshot BYTEA NOT NULL, completed_seq BIGINT NOT NULL, updated_at_ms BIGINT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS \"{p}_inbox\" (
            address TEXT NOT NULL, seq BIGINT NOT NULL, receipt_key TEXT NOT NULL,
            codec TEXT NOT NULL, payload BYTEA NOT NULL, attempts INT NOT NULL,
            next_retry_ms BIGINT NOT NULL, last_error TEXT, exhausted BOOLEAN NOT NULL DEFAULT FALSE,
            PRIMARY KEY (address, seq)
        );
        CREATE TABLE IF NOT EXISTS \"{p}_receipts\" (
            receipt_key TEXT PRIMARY KEY NOT NULL, address TEXT NOT NULL,
            payload_bytes BYTEA NOT NULL, seq BIGINT NOT NULL, status TEXT NOT NULL,
            cached_outcome BYTEA, source_stream TEXT, source_id BIGINT,
            completed_at_ms BIGINT, expires_at_ms BIGINT
        );
        CREATE TABLE IF NOT EXISTS \"{p}_outbox\" (
            address TEXT NOT NULL, seq BIGINT NOT NULL, idx INT NOT NULL,
            target TEXT NOT NULL, payload BYTEA NOT NULL, idempotent BOOLEAN NOT NULL,
            status TEXT NOT NULL, claim_owner TEXT, claim_epoch BIGINT NOT NULL,
            attempts INT NOT NULL, next_retry_ms BIGINT NOT NULL, last_error TEXT,
            PRIMARY KEY (address, seq, idx)
        );
        CREATE TABLE IF NOT EXISTS \"{p}_domain_ops\" (
            op_key TEXT PRIMARY KEY NOT NULL, result_bytes BYTEA NOT NULL
        );"
    );
    let _ = write!(
        ddl,
        "CREATE TABLE IF NOT EXISTS \"{p}_stream\" (
            stream_id TEXT NOT NULL, pos BIGINT NOT NULL, address TEXT NOT NULL,
            turn_seq BIGINT NOT NULL, schema_version INT NOT NULL, fact_bytes BYTEA NOT NULL,
            PRIMARY KEY (stream_id, pos)
        );
        CREATE TABLE IF NOT EXISTS \"{p}_stream_meta\" (
            stream_id TEXT PRIMARY KEY NOT NULL, earliest_pos BIGINT NOT NULL,
            latest_pos BIGINT NOT NULL, checkpoint_pos BIGINT,
            checkpoint_schema INT, checkpoint_snapshot BYTEA
        );
        CREATE TABLE IF NOT EXISTS \"{p}_stream_checkpoints\" (
            stream_id TEXT NOT NULL, generation BIGINT NOT NULL, position BIGINT NOT NULL,
            schema_version INT NOT NULL, snapshot BYTEA NOT NULL, crc32 BIGINT NOT NULL,
            state TEXT NOT NULL CHECK (state IN ('staging', 'active', 'superseded')),
            PRIMARY KEY (stream_id, generation)
        );
        CREATE UNIQUE INDEX IF NOT EXISTS \"{p}_cp_one_active\"
            ON \"{p}_stream_checkpoints\" (stream_id) WHERE state = 'active';
        CREATE TABLE IF NOT EXISTS \"{p}_subscriptions\" (
            subscription_id TEXT NOT NULL, stream_id TEXT NOT NULL,
            acked_pos BIGINT NOT NULL, max_in_flight INT NOT NULL,
            PRIMARY KEY (subscription_id, stream_id)
        );
        CREATE TABLE IF NOT EXISTS \"{p}_sub_inflight\" (
            subscription_id TEXT NOT NULL, stream_id TEXT NOT NULL,
            pos BIGINT NOT NULL,
            state TEXT NOT NULL CHECK (state IN ('delivered', 'acked')),
            leased_until_ms BIGINT NOT NULL,
            PRIMARY KEY (subscription_id, stream_id, pos)
        );
        CREATE TABLE IF NOT EXISTS \"{p}_ingress_cursor\" (
            source_stream TEXT PRIMARY KEY NOT NULL, confirmed_offset BIGINT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS \"{p}_timers\" (
            schedule_id TEXT PRIMARY KEY NOT NULL, generation BIGINT NOT NULL,
            occurrence_seq BIGINT NOT NULL, target_address TEXT NOT NULL,
            handler_name TEXT NOT NULL, codec TEXT NOT NULL, payload BYTEA NOT NULL,
            next_run_ms BIGINT NOT NULL, interval_ms BIGINT, late_max_ms BIGINT,
            missed_policy TEXT NOT NULL, inbox_capacity INT NOT NULL,
            active BOOLEAN NOT NULL DEFAULT TRUE, unknown_preserved BOOLEAN NOT NULL DEFAULT FALSE
        );
        CREATE INDEX IF NOT EXISTS \"{p}_actors_addr_c\"
            ON \"{p}_actors\" (address COLLATE \"C\");
        CREATE INDEX IF NOT EXISTS \"{p}_inbox_exh_ord\"
            ON \"{p}_inbox\" (exhausted, address, seq);
        CREATE INDEX IF NOT EXISTS \"{p}_rcpt_status_exp\"
            ON \"{p}_receipts\" (status, expires_at_ms);
        CREATE INDEX IF NOT EXISTS \"{p}_outbox_st_ord\"
            ON \"{p}_outbox\" (status, address, seq, idx);
        CREATE INDEX IF NOT EXISTS \"{p}_timers_act_next\"
            ON \"{p}_timers\" (active, next_run_ms, schedule_id COLLATE \"C\");"
    );
    ddl
}

async fn admit_pg_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    req: &AdmitRequest,
) -> Result<AdmitOutcome, DurableError> {
    let sel_stmt = cache
        .prepare(tx, &sql.select_receipt_admit)
        .await
        .map_err(map_pg_err)?;
    if let Some(row) = tx
        .query_opt(&sel_stmt, &[&req.receipt_key])
        .await
        .map_err(map_pg_err)?
    {
        let address: String = row.get(0);
        let payload_bytes: Vec<u8> = row.get(1);
        let seq: i64 = row.get(2);
        let status_str: String = row.get(3);
        let cached_outcome: Option<Vec<u8>> = row.get(4);
        if address != req.address || payload_bytes != req.payload {
            return Err(DurableError::Conflict);
        }
        let seq_u64 = i64_to_u64(seq);
        return Ok(AdmitOutcome::Duplicate {
            seq: seq_u64,
            status: decode_receipt_status(&status_str, seq_u64),
            cached_outcome,
        });
    }
    let next_seq = next_inbox_seq_checked(tx, cache, sql, &req.address, req.inbox_capacity).await?;
    insert_inbox_and_receipt(
        tx,
        cache,
        sql,
        &req.address,
        next_seq,
        &req.receipt_key,
        &req.codec,
        &req.payload,
        req.source_stream.as_deref(),
        req.source_id,
    )
    .await?;
    Ok(AdmitOutcome::Accepted {
        level: AdmissionLevel::LocalDisk,
        seq: i64_to_u64(next_seq),
    })
}

async fn next_inbox_seq_checked(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    address: &str,
    inbox_capacity: usize,
) -> Result<i64, DurableError> {
    let cnt_stmt = cache
        .prepare(tx, &sql.count_inbox)
        .await
        .map_err(map_pg_err)?;
    let queued: i64 = tx
        .query_one(&cnt_stmt, &[&address])
        .await
        .map_err(map_pg_err)?
        .get(0);
    if usize::try_from(queued).unwrap_or(usize::MAX) >= inbox_capacity.max(1) {
        return Err(DurableError::InboxFull);
    }
    let comp_stmt = cache
        .prepare(tx, &sql.select_actor_completed_seq)
        .await
        .map_err(map_pg_err)?;
    let completed: i64 = tx
        .query_opt(&comp_stmt, &[&address])
        .await
        .map_err(map_pg_err)?
        .map_or(0, |r| r.get(0));
    let max_stmt = cache
        .prepare(tx, &sql.max_inbox_seq)
        .await
        .map_err(map_pg_err)?;
    let max_q: i64 = tx
        .query_one(&max_stmt, &[&address])
        .await
        .map_err(map_pg_err)?
        .get(0);
    Ok(completed.max(max_q).saturating_add(1))
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared transactional helper inserting matching inbox and receipt rows"
)]
async fn insert_inbox_and_receipt(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    address: &str,
    seq: i64,
    receipt_key: &str,
    codec: &str,
    payload: &[u8],
    source_stream: Option<&str>,
    source_id: Option<i64>,
) -> Result<(), DurableError> {
    let ins_inbox = cache
        .prepare(tx, &sql.insert_inbox)
        .await
        .map_err(map_pg_err)?;
    tx.execute(
        &ins_inbox,
        &[&address, &seq, &receipt_key, &codec, &payload],
    )
    .await
    .map_err(map_pg_err)?;
    let ins_rcpt = cache
        .prepare(tx, &sql.insert_receipt)
        .await
        .map_err(map_pg_err)?;
    tx.execute(
        &ins_rcpt,
        &[
            &receipt_key,
            &address,
            &payload,
            &seq,
            &source_stream,
            &source_id,
        ],
    )
    .await
    .map_err(map_pg_err)?;
    Ok(())
}

struct PgStreamMeta {
    earliest: u64,
    latest: u64,
    checkpoint: Option<StreamCheckpoint>,
}

fn collect_turn_lock_ids(
    stream_guard: Option<&StreamRevisionGuard>,
    kind: &TurnCommitKind,
    schedule_ops: &[ScheduleOp],
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut stream_ids = BTreeSet::new();
    if let Some(sg) = stream_guard {
        stream_ids.insert(sg.stream_id.clone());
    }
    if let TurnCommitKind::Commit { facts, .. } = kind {
        for fact in facts {
            stream_ids.insert(fact.stream_id.clone());
        }
    }
    let mut sched_ids = BTreeSet::new();
    for op in schedule_ops {
        match op {
            ScheduleOp::Upsert(spec) => {
                sched_ids.insert(spec.schedule_id.clone());
            }
            ScheduleOp::Cancel { schedule_id } => {
                sched_ids.insert(schedule_id.clone());
            }
        }
    }
    (stream_ids, sched_ids)
}

async fn verify_turn_preconditions_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    commit: &TurnCommit,
    stream_guard: Option<&StreamRevisionGuard>,
) -> Result<(i64, String), DurableError> {
    let sel_actor = cache
        .prepare(tx, &sql.select_actor_turn_precond)
        .await
        .map_err(map_pg_err)?;
    let actor_row = tx
        .query_opt(&sel_actor, &[&commit.address])
        .await
        .map_err(map_pg_err)?
        .ok_or(DurableError::StaleOwner)?;
    let rev: i64 = actor_row.get(0);
    let cur_owner: String = actor_row.get(1);
    let cur_epoch: i64 = actor_row.get(2);
    if cur_owner != commit.owner_id || i64_to_u64(cur_epoch) != commit.owner_epoch {
        return Err(DurableError::StaleOwner);
    }
    if i64_to_u64(rev) != commit.expected_revision {
        return Err(DurableError::SequenceMismatch);
    }

    let sel_head = cache
        .prepare(tx, &sql.select_inbox_head_seq)
        .await
        .map_err(map_pg_err)?;
    let head_row = tx
        .query_opt(&sel_head, &[&commit.address])
        .await
        .map_err(map_pg_err)?
        .ok_or(DurableError::SequenceMismatch)?;
    let head_seq: i64 = head_row.get(0);
    let receipt_key: String = head_row.get(1);
    if i64_to_u64(head_seq) != commit.expected_seq {
        return Err(DurableError::SequenceMismatch);
    }

    if let Some(sg) = stream_guard {
        let rev_stmt = cache
            .prepare(tx, &sql.select_stream_rev)
            .await
            .map_err(map_pg_err)?;
        let actual = tx
            .query_opt(&rev_stmt, &[&sg.stream_id])
            .await
            .map_err(map_pg_err)?
            .map_or(0, |r| i64_to_u64(r.get(0)));
        if actual != sg.expected_revision {
            return Err(DurableError::StreamRevisionConflict {
                expected: sg.expected_revision,
                actual,
            });
        }
    }
    Ok((head_seq, receipt_key))
}

async fn promote_pg_checkpoint_tx<F>(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
    generation: u64,
    verify_snapshot: F,
) -> Result<VerifiedCheckpoint, DurableError>
where
    F: Fn(u32, &[u8]) -> Result<(), String>,
{
    let sel = format!(
        "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
         FROM \"{prefix}_stream_checkpoints\" WHERE stream_id = $1 AND generation = $2"
    );
    let gen_i64 = try_u64_to_i64(generation, "checkpoint.generation")?;
    let staged_row = tx
        .query_opt(&sel, &[&stream_id, &gen_i64])
        .await
        .map_err(map_pg_err)?
        .ok_or(DurableError::NotFound)?;
    let staged = row_to_checkpoint(&staged_row)?;
    let latest = pg_stream_revision_tx(tx, prefix, stream_id).await?;
    let active_pos_sql = format!(
        "SELECT MAX(position) FROM \"{prefix}_stream_checkpoints\"
         WHERE stream_id = $1 AND state = 'active'"
    );
    let active_pos: Option<u64> = tx
        .query_one(&active_pos_sql, &[&stream_id])
        .await
        .map_err(map_pg_err)?
        .get::<_, Option<i64>>(0)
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
    verify_pg_suffix_contiguous_tx(tx, prefix, stream_id, staged.position, latest).await?;

    let sup = format!(
        "UPDATE \"{prefix}_stream_checkpoints\" SET state = 'superseded'
         WHERE stream_id = $1 AND state = 'active'"
    );
    tx.execute(&sup, &[&stream_id]).await.map_err(map_pg_err)?;
    let act = format!(
        "UPDATE \"{prefix}_stream_checkpoints\" SET state = 'active'
         WHERE stream_id = $1 AND generation = $2"
    );
    tx.execute(&act, &[&stream_id, &gen_i64])
        .await
        .map_err(map_pg_err)?;

    // Retain at most the 2 newest Superseded generations for corruption fallback.
    let trim = format!(
        "DELETE FROM \"{prefix}_stream_checkpoints\"
         WHERE stream_id = $1
           AND state = 'superseded'
           AND generation NOT IN (
               SELECT generation FROM \"{prefix}_stream_checkpoints\"
               WHERE stream_id = $1 AND state = 'superseded'
               ORDER BY generation DESC
               LIMIT 2
           )"
    );
    tx.execute(&trim, &[&stream_id]).await.map_err(map_pg_err)?;

    let earliest_sql =
        format!("SELECT earliest_pos FROM \"{prefix}_stream_meta\" WHERE stream_id = $1");
    let earliest: i64 = tx
        .query_opt(&earliest_sql, &[&stream_id])
        .await
        .map_err(map_pg_err)?
        .map_or(1, |r| r.get(0));
    let upsert_meta = format!(
        "INSERT INTO \"{prefix}_stream_meta\"
         (stream_id, earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (stream_id) DO UPDATE SET
           checkpoint_pos = EXCLUDED.checkpoint_pos,
           checkpoint_schema = EXCLUDED.checkpoint_schema,
           checkpoint_snapshot = EXCLUDED.checkpoint_snapshot"
    );
    let latest_i64 = try_u64_to_i64(latest, "stream.latest_pos")?;
    let pos_i64 = try_u64_to_i64(staged.position, "checkpoint.position")?;
    let sch_i32 = u32_to_i32(staged.schema_version);
    tx.execute(
        &upsert_meta,
        &[
            &stream_id,
            &earliest,
            &latest_i64,
            &pos_i64,
            &sch_i32,
            &staged.snapshot,
        ],
    )
    .await
    .map_err(map_pg_err)?;
    Ok(VerifiedCheckpoint {
        state: CheckpointState::Active,
        ..staged
    })
}

struct PruneBatchStep {
    active_cp: VerifiedCheckpoint,
    plan: PruneBoundaryPlan,
    pruned: usize,
    finished_earliest: Option<u64>,
}

async fn prune_one_pg_batch_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
    retain_from_pos: u64,
    policy: RetentionPolicy,
    batch_limit: i64,
) -> Result<PruneBatchStep, DurableError> {
    let (active_cp, plan) =
        compute_pg_prune_boundary_tx(tx, prefix, stream_id, retain_from_pos, policy).await?;
    let eff_i64 = try_u64_to_i64(plan.effective_retain_from, "effective_retain_from")?;
    let sel = format!(
        "SELECT pos FROM \"{prefix}_stream\"
         WHERE stream_id = $1 AND pos < $2
         ORDER BY pos ASC LIMIT $3"
    );
    let rows = tx
        .query(&sel, &[&stream_id, &eff_i64, &batch_limit])
        .await
        .map_err(map_pg_err)?;
    if rows.is_empty() {
        let min_sql =
            format!("SELECT COALESCE(MIN(pos), $2) FROM \"{prefix}_stream\" WHERE stream_id = $1");
        let cur_earliest: i64 = tx
            .query_one(&min_sql, &[&stream_id, &eff_i64])
            .await
            .map_err(map_pg_err)?
            .get(0);
        let upd = format!(
            "UPDATE \"{prefix}_stream_meta\"
             SET earliest_pos = GREATEST(earliest_pos, $2)
             WHERE stream_id = $1
             RETURNING earliest_pos"
        );
        let persisted_earliest: i64 = tx
            .query_opt(&upd, &[&stream_id, &cur_earliest])
            .await
            .map_err(map_pg_err)?
            .map_or(cur_earliest, |r| r.get(0));
        return Ok(PruneBatchStep {
            active_cp,
            plan,
            pruned: 0,
            finished_earliest: Some(i64_to_u64(persisted_earliest)),
        });
    }

    let max_in_batch: i64 = rows.last().expect("non-empty batch").get(0);
    let del = format!("DELETE FROM \"{prefix}_stream\" WHERE stream_id = $1 AND pos <= $2");
    let deleted = tx
        .execute(&del, &[&stream_id, &max_in_batch])
        .await
        .map_err(map_pg_err)?;
    let fallback_next = max_in_batch.saturating_add(1);
    let min_sql =
        format!("SELECT COALESCE(MIN(pos), $2) FROM \"{prefix}_stream\" WHERE stream_id = $1");
    let next_earliest: i64 = tx
        .query_one(&min_sql, &[&stream_id, &fallback_next])
        .await
        .map_err(map_pg_err)?
        .get(0);
    let upd = format!(
        "UPDATE \"{prefix}_stream_meta\"
         SET earliest_pos = GREATEST(earliest_pos, $2)
         WHERE stream_id = $1"
    );
    tx.execute(&upd, &[&stream_id, &next_earliest])
        .await
        .map_err(map_pg_err)?;
    Ok(PruneBatchStep {
        active_cp,
        plan,
        pruned: usize::try_from(deleted).unwrap_or(0),
        finished_earliest: None,
    })
}

async fn fetch_deliverable_events_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
    expected_next: u64,
    cap: usize,
    inflight_cap: usize,
    occupied: &mut BTreeSet<u64>,
) -> Result<Vec<StreamEvent>, DurableError> {
    let fetch_limit = cap.saturating_add(inflight_cap).max(1);
    let fetch_limit_i64 = i64::try_from(fetch_limit).unwrap_or(i64::MAX);
    let sel_ev = format!(
        "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
         FROM \"{prefix}_stream\"
         WHERE stream_id = $1 AND pos >= $2
         ORDER BY pos ASC LIMIT $3"
    );

    let mut events = Vec::with_capacity(cap);
    let mut scan_from = expected_next;
    loop {
        let scan_i64 = try_u64_to_i64(scan_from, "scan_from")?;
        let rows = tx
            .query(&sel_ev, &[&stream_id, &scan_i64, &fetch_limit_i64])
            .await
            .map_err(map_pg_err)?;
        if rows.is_empty() {
            break;
        }
        let mut last_pos = scan_from;
        for row in &rows {
            let ev = row_to_stream_event(row);
            last_pos = ev.position;
            if !occupied.insert(ev.position) {
                continue;
            }
            events.push(ev);
            if events.len() >= cap {
                break;
            }
        }
        if events.len() >= cap || rows.len() < fetch_limit {
            break;
        }
        scan_from = last_pos.saturating_add(1);
    }
    Ok(events)
}

async fn finish_or_rollback<T>(
    tx: Transaction<'_>,
    res: Result<T, DurableError>,
) -> Result<T, DurableError> {
    match res {
        Ok(val) => {
            tx.commit().await.map_err(map_pg_err)?;
            Ok(val)
        }
        Err(err) => rollback_and_return(tx, err).await,
    }
}

async fn rollback_and_return<T>(tx: Transaction<'_>, err: DurableError) -> Result<T, DurableError> {
    let _ = tx.rollback().await;
    Err(err)
}

async fn advisory_lock(tx: &Transaction<'_>, key: &str) -> Result<(), DurableError> {
    tx.execute(ADVISORY_LOCK_SQL, &[&key])
        .await
        .map_err(map_pg_err)?;
    Ok(())
}

async fn advisory_lock_cached(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    key: &str,
) -> Result<(), DurableError> {
    let stmt = cache
        .prepare(tx, ADVISORY_LOCK_SQL)
        .await
        .map_err(map_pg_err)?;
    tx.execute(&stmt, &[&key]).await.map_err(map_pg_err)?;
    Ok(())
}

async fn verify_pg_owner_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    address: &str,
    owner_id: &str,
    owner_epoch: u64,
) -> Result<(), DurableError> {
    let stmt = cache
        .prepare(tx, &sql.select_actor_owner)
        .await
        .map_err(map_pg_err)?;
    let row = tx
        .query_opt(&stmt, &[&address])
        .await
        .map_err(map_pg_err)?
        .ok_or(DurableError::StaleOwner)?;
    let cur_owner: String = row.get(0);
    let cur_epoch: i64 = row.get(1);
    if cur_owner != owner_id || i64_to_u64(cur_epoch) != owner_epoch {
        return Err(DurableError::StaleOwner);
    }
    Ok(())
}

async fn pg_stream_revision_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
) -> Result<u64, DurableError> {
    let sql = format!("SELECT latest_pos FROM \"{prefix}_stream_meta\" WHERE stream_id = $1");
    Ok(tx
        .query_opt(&sql, &[&stream_id])
        .await
        .map_err(map_pg_err)?
        .map_or(0, |r| i64_to_u64(r.get(0))))
}

#[expect(
    clippy::too_many_arguments,
    reason = "transactional stream fact insert with statement cache and precomputed SQL"
)]
async fn append_pg_stream_fact_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    stream_id: &str,
    address: &str,
    turn_seq: i64,
    schema_version: u32,
    payload: &[u8],
) -> Result<u64, DurableError> {
    let sel_stmt = cache
        .prepare(tx, &sql.select_stream_meta_bounds)
        .await
        .map_err(map_pg_err)?;
    let meta = tx
        .query_opt(&sel_stmt, &[&stream_id])
        .await
        .map_err(map_pg_err)?;
    let (earliest, next_pos) = match meta {
        Some(r) => {
            let e: i64 = r.get(0);
            let l: i64 = r.get(1);
            (if e == 0 { l + 1 } else { e }, l + 1)
        }
        None => (1_i64, 1_i64),
    };
    let ins_stmt = cache
        .prepare(tx, &sql.insert_stream_fact)
        .await
        .map_err(map_pg_err)?;
    let sch = u32_to_i32(schema_version);
    tx.execute(
        &ins_stmt,
        &[&stream_id, &next_pos, &address, &turn_seq, &sch, &payload],
    )
    .await
    .map_err(map_pg_err)?;
    let upsert_stmt = cache
        .prepare(tx, &sql.upsert_stream_meta_bounds)
        .await
        .map_err(map_pg_err)?;
    tx.execute(&upsert_stmt, &[&stream_id, &earliest, &next_pos])
        .await
        .map_err(map_pg_err)?;
    Ok(i64_to_u64(next_pos))
}

#[expect(
    clippy::too_many_arguments,
    reason = "transactional turn commit helper with statement cache and precomputed SQL"
)]
async fn apply_pg_turn_commit_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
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
                let ins_op = cache
                    .prepare(tx, &sql.insert_domain_op)
                    .await
                    .map_err(map_pg_err)?;
                let inserted = tx
                    .execute(&ins_op, &[&op_key, &op_val])
                    .await
                    .map_err(map_pg_err)?;
                if inserted == 0 {
                    return Err(DurableError::DuplicateOperationKey);
                }
            }
            let upd = cache
                .prepare(tx, &sql.update_actor_commit)
                .await
                .map_err(map_pg_err)?;
            let sch = u32_to_i32(schema_version);
            tx.execute(&upd, &[&address, &sch, &next_snapshot, &head_seq, &now])
                .await
                .map_err(map_pg_err)?;
            for fact in facts {
                append_pg_stream_fact_tx(
                    tx,
                    cache,
                    sql,
                    &fact.stream_id,
                    address,
                    head_seq,
                    fact.schema_version,
                    &fact.payload,
                )
                .await?;
            }
            if !effects.is_empty() {
                let ins_out = cache
                    .prepare(tx, &sql.insert_outbox)
                    .await
                    .map_err(map_pg_err)?;
                for (index, spec) in effects.into_iter().enumerate() {
                    let idx_i32 = usize_to_i32(index);
                    tx.execute(
                        &ins_out,
                        &[
                            &address,
                            &head_seq,
                            &idx_i32,
                            &spec.target,
                            &spec.payload,
                            &spec.idempotent,
                        ],
                    )
                    .await
                    .map_err(map_pg_err)?;
                }
            }
            Ok((
                AckStatus::Committed { seq: expected_seq },
                "committed",
                cached_reply,
            ))
        }
        TurnCommitKind::Reject { cached_rejection } => {
            let upd = cache
                .prepare(tx, &sql.update_actor_reject)
                .await
                .map_err(map_pg_err)?;
            tx.execute(&upd, &[&address, &head_seq, &now])
                .await
                .map_err(map_pg_err)?;
            Ok((
                AckStatus::Rejected { seq: expected_seq },
                "rejected",
                Some(cached_rejection),
            ))
        }
    }
}

async fn verify_pg_suffix_contiguous_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
    checkpoint_pos: u64,
    latest: u64,
) -> Result<(), DurableError> {
    let sql = format!(
        "SELECT pos FROM \"{prefix}_stream\" WHERE stream_id = $1 AND pos > $2 ORDER BY pos ASC"
    );
    let pos_i64 = try_u64_to_i64(checkpoint_pos, "checkpoint_pos")?;
    let rows = tx
        .query(&sql, &[&stream_id, &pos_i64])
        .await
        .map_err(map_pg_err)?;
    let mut expected = checkpoint_pos.saturating_add(1);
    for row in rows {
        let pos = i64_to_u64(row.get(0));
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

async fn compute_pg_prune_boundary_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
    retain_from_pos: u64,
    policy: RetentionPolicy,
) -> Result<(VerifiedCheckpoint, PruneBoundaryPlan), DurableError> {
    let sel = format!(
        "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
         FROM \"{prefix}_stream_checkpoints\"
         WHERE stream_id = $1 AND state = 'active'
         ORDER BY generation DESC LIMIT 1"
    );
    let active_row = tx
        .query_opt(&sel, &[&stream_id])
        .await
        .map_err(map_pg_err)?
        .ok_or_else(|| {
            DurableError::CheckpointInvalid(String::from(
                "cannot prune stream before a verified active checkpoint is installed",
            ))
        })?;
    let active_cp = row_to_checkpoint(&active_row)?;
    if !active_cp.verify_integrity() {
        return Err(DurableError::CheckpointInvalid(String::from(
            "active checkpoint CRC32 integrity failed before prune",
        )));
    }
    let min_sub_acked: Option<u64> = match policy.subscriber_mode {
        SubscriberRetentionMode::BlockActive => {
            let sub_sql = format!(
                "SELECT MIN(acked_pos) FROM \"{prefix}_subscriptions\" WHERE stream_id = $1"
            );
            let min_acked: Option<i64> = tx
                .query_one(&sub_sql, &[&stream_id])
                .await
                .map_err(map_pg_err)?
                .get(0);
            min_acked.map(i64_to_u64)
        }
        SubscriberRetentionMode::AllowResyncWithCheckpoint => None,
    };
    let plan = compute_prune_boundary(active_cp.position, retain_from_pos, policy, min_sub_acked);
    Ok((active_cp, plan))
}

async fn load_pg_checkpoints_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
    let sql = format!(
        "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
         FROM \"{prefix}_stream_checkpoints\" WHERE stream_id = $1 ORDER BY generation ASC"
    );
    let rows = tx.query(&sql, &[&stream_id]).await.map_err(map_pg_err)?;
    rows.iter().map(row_to_checkpoint).collect()
}

async fn load_pg_stream_events_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
) -> Result<Vec<StreamEvent>, DurableError> {
    let sql = format!(
        "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
         FROM \"{prefix}_stream\" WHERE stream_id = $1 ORDER BY pos ASC"
    );
    let rows = tx.query(&sql, &[&stream_id]).await.map_err(map_pg_err)?;
    Ok(rows.iter().map(row_to_stream_event).collect())
}

async fn load_pg_stream_meta_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
) -> Result<Option<PgStreamMeta>, DurableError> {
    let sql = format!(
        "SELECT earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot
         FROM \"{prefix}_stream_meta\" WHERE stream_id = $1"
    );
    let Some(row) = tx
        .query_opt(&sql, &[&stream_id])
        .await
        .map_err(map_pg_err)?
    else {
        return Ok(None);
    };
    let earliest = i64_to_u64(row.get(0));
    let latest = i64_to_u64(row.get(1));
    let cp_pos: Option<i64> = row.get(2);
    let cp_schema: Option<i32> = row.get(3);
    let cp_snap: Option<Vec<u8>> = row.get(4);
    let checkpoint = match (cp_pos, cp_schema, cp_snap) {
        (Some(p), Some(s), Some(snap)) => Some(StreamCheckpoint {
            position: i64_to_u64(p),
            schema_version: i32_to_u32(s),
            snapshot: snap,
        }),
        _ => None,
    };
    Ok(Some(PgStreamMeta {
        earliest,
        latest,
        checkpoint,
    }))
}

async fn verified_pg_gap_checkpoint_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    stream_id: &str,
    meta: PgStreamMeta,
) -> Result<Option<StreamCheckpoint>, DurableError> {
    let sel = format!(
        "SELECT stream_id, generation, position, schema_version, snapshot, crc32, state
         FROM \"{prefix}_stream_checkpoints\"
         WHERE stream_id = $1 AND state = 'active'
         ORDER BY generation DESC LIMIT 1"
    );
    if let Some(active_row) = tx
        .query_opt(&sel, &[&stream_id])
        .await
        .map_err(map_pg_err)?
    {
        let active = row_to_checkpoint(&active_row)?;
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
        if let Some(meta_cp) = meta.checkpoint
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
    Ok(meta.checkpoint)
}

async fn apply_pg_schedule_op_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    sql: &DurableSql,
    op: &ScheduleOp,
) -> Result<(), DurableError> {
    match op {
        ScheduleOp::Upsert(spec) => {
            let sel = cache
                .prepare(tx, &sql.select_timer_gen)
                .await
                .map_err(map_pg_err)?;
            let prev: Option<i64> = tx
                .query_opt(&sel, &[&spec.schedule_id])
                .await
                .map_err(map_pg_err)?
                .map(|r| r.get(0));
            let next_gen = prev.map_or(1, |g| g.saturating_add(1));
            let interval_ms = match spec.recurrence {
                Recurrence::OneShot => None,
                Recurrence::Every { interval_ms } => {
                    Some(try_u64_to_i64(interval_ms.max(1), "interval_ms")?)
                }
            };
            let late_max_ms = match spec.late_policy {
                LatePolicy::FireImmediately => None,
                LatePolicy::ExpireAfter { max_lateness_ms } => {
                    Some(try_u64_to_i64(max_lateness_ms, "max_lateness_ms")?)
                }
            };
            let missed = encode_missed_policy(spec.missed_policy);
            let due_i64 = try_u64_to_i64(spec.due_at_ms, "due_at_ms")?;
            let cap_i32 = usize_to_i32(spec.inbox_capacity.max(1));
            let upsert = cache
                .prepare(tx, &sql.upsert_timer)
                .await
                .map_err(map_pg_err)?;
            tx.execute(
                &upsert,
                &[
                    &spec.schedule_id,
                    &next_gen,
                    &spec.target_address,
                    &spec.handler_name,
                    &spec.codec,
                    &spec.payload,
                    &due_i64,
                    &interval_ms,
                    &late_max_ms,
                    &missed,
                    &cap_i32,
                ],
            )
            .await
            .map_err(map_pg_err)?;
        }
        ScheduleOp::Cancel { schedule_id } => {
            let upd = cache
                .prepare(tx, &sql.cancel_timer)
                .await
                .map_err(map_pg_err)?;
            tx.execute(&upd, &[schedule_id]).await.map_err(map_pg_err)?;
        }
    }
    Ok(())
}

async fn load_pg_schedule_tx(
    tx: &Transaction<'_>,
    prefix: &str,
    schedule_id: &str,
) -> Result<Option<ScheduleRecord>, DurableError> {
    let sql = format!(
        "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                inbox_capacity, active, unknown_preserved
         FROM \"{prefix}_timers\" WHERE schedule_id = $1"
    );
    let Some(row) = tx
        .query_opt(&sql, &[&schedule_id])
        .await
        .map_err(map_pg_err)?
    else {
        return Ok(None);
    };
    Ok(Some(row_to_schedule(&row)?))
}

async fn admit_one_pg_schedule_tx(
    tx: &Transaction<'_>,
    cache: &mut StatementCache<'_>,
    prefix: &str,
    sql: &DurableSql,
    rec: &ScheduleRecord,
    now_ms: u64,
    known_handlers: Option<&BTreeSet<String>>,
) -> Result<Option<Vec<DueOccurrence>>, DurableError> {
    if let Some(known) = known_handlers
        && !known.contains(&rec.handler_name)
    {
        let upd = format!(
            "UPDATE \"{prefix}_timers\" SET unknown_preserved = TRUE
             WHERE schedule_id = $1 AND active = TRUE"
        );
        tx.execute(&upd, &[&rec.schedule_id])
            .await
            .map_err(map_pg_err)?;
        return Ok(Some(Vec::new()));
    }
    let Some(plan) = compute_advance_plan(rec, now_ms) else {
        return Ok(Some(Vec::new()));
    };
    let mut admitted = Vec::with_capacity(plan.occurrences.len());
    for mut occ in plan.occurrences {
        // Lock the occurrence's receipt_key so concurrent `admit` calls serialize cleanly.
        advisory_lock_cached(tx, cache, &format!("{prefix}:rcpt:{}", occ.occurrence_id)).await?;
        let sel_rcpt = format!("SELECT seq FROM \"{prefix}_receipts\" WHERE receipt_key = $1");
        if let Some(row) = tx
            .query_opt(&sel_rcpt, &[&occ.occurrence_id])
            .await
            .map_err(map_pg_err)?
        {
            occ.admitted_seq = Some(i64_to_u64(row.get(0)));
            admitted.push(occ);
            continue;
        }
        let next_seq =
            next_inbox_seq_checked(tx, cache, sql, &occ.target_address, rec.inbox_capacity).await?;
        let envelope_bytes = ScheduledCommandEnvelope::from_occurrence(&occ).encode_bytes()?;
        insert_inbox_and_receipt(
            tx,
            cache,
            sql,
            &occ.target_address,
            next_seq,
            &occ.occurrence_id,
            SCHEDULE_INBOX_CODEC,
            &envelope_bytes,
            None,
            None,
        )
        .await?;
        occ.admitted_seq = Some(i64_to_u64(next_seq));
        admitted.push(occ);
    }
    let upd_timer = format!(
        "UPDATE \"{prefix}_timers\"
         SET occurrence_seq = $2, next_run_ms = $3, active = $4, unknown_preserved = FALSE
         WHERE schedule_id = $1 AND generation = $5 AND active = TRUE"
    );
    let next_occ = try_u64_to_i64(plan.next_occurrence_seq, "next_occurrence_seq")?;
    let next_nr = try_u64_to_i64(plan.next_run_ms, "next_run_ms")?;
    let gen_i64 = try_u64_to_i64(rec.generation, "schedule.generation")?;
    let updated = tx
        .execute(
            &upd_timer,
            &[
                &rec.schedule_id,
                &next_occ,
                &next_nr,
                &plan.next_active,
                &gen_i64,
            ],
        )
        .await
        .map_err(map_pg_err)?;
    if updated != 1 {
        return Ok(None);
    }
    Ok(Some(admitted))
}

fn row_to_inbox(r: &Row) -> InboxEntry {
    InboxEntry {
        address: r.get(0),
        seq: i64_to_u64(r.get(1)),
        receipt_key: r.get(2),
        codec: r.get(3),
        payload: r.get(4),
        attempts: i32_to_u32(r.get(5)),
        next_retry_ms: i64_to_u64(r.get(6)),
        last_error: r.get(7),
        exhausted: r.get(8),
    }
}

fn row_to_outbox(r: &Row) -> OutboxRecord {
    let status_str: String = r.get(6);
    let status = match status_str.as_str() {
        "claimed" => EffectStatus::Claimed,
        "delivered" => EffectStatus::Delivered,
        "unknown" => EffectStatus::Unknown,
        "failed" => EffectStatus::Failed,
        _ => EffectStatus::Pending,
    };
    OutboxRecord {
        id: DurableEffectId {
            address: r.get(0),
            seq: i64_to_u64(r.get(1)),
            index: usize::try_from(r.get::<_, i32>(2)).unwrap_or(0),
        },
        target: r.get(3),
        payload: r.get(4),
        idempotent: r.get(5),
        status,
        claim_owner: r.get(7),
        claim_epoch: i64_to_u64(r.get(8)),
        attempts: i32_to_u32(r.get(9)),
        next_retry_ms: i64_to_u64(r.get(10)),
        last_error: r.get(11),
    }
}

fn row_to_stream_event(r: &Row) -> StreamEvent {
    StreamEvent {
        stream_id: r.get(0),
        position: i64_to_u64(r.get(1)),
        address: r.get(2),
        turn_seq: i64_to_u64(r.get(3)),
        schema_version: i32_to_u32(r.get(4)),
        payload: r.get(5),
    }
}

fn row_to_checkpoint(r: &Row) -> Result<VerifiedCheckpoint, DurableError> {
    let stream_id: String = r.get(0);
    let gen_i64: i64 = r.get(1);
    let generation = u64::try_from(gen_i64).map_err(|_| {
        StorageError::backend(
            BackendErrorKind::Corruption,
            format!("negative checkpoint generation: {gen_i64}"),
        )
    })?;
    let pos_i64: i64 = r.get(2);
    let position = u64::try_from(pos_i64).map_err(|_| {
        StorageError::backend(
            BackendErrorKind::Corruption,
            format!("negative checkpoint position: {pos_i64}"),
        )
    })?;
    let schema_i32: i32 = r.get(3);
    let schema_version = u32::try_from(schema_i32).map_err(|_| {
        StorageError::backend(
            BackendErrorKind::Corruption,
            format!("negative checkpoint schema_version: {schema_i32}"),
        )
    })?;
    let snapshot: Vec<u8> = r.get(4);
    let crc_i64: i64 = r.get(5);
    let crc32 = u32::try_from(crc_i64).map_err(|_| {
        StorageError::backend(
            BackendErrorKind::Corruption,
            format!("out-of-range checkpoint crc32: {crc_i64}"),
        )
    })?;
    let state_str: String = r.get(6);
    let state = match state_str.as_str() {
        "staging" => CheckpointState::Staging,
        "active" => CheckpointState::Active,
        "superseded" => CheckpointState::Superseded,
        other => {
            return Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unknown checkpoint state: {other:?}"),
            )));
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

fn row_to_schedule(r: &Row) -> Result<ScheduleRecord, DurableError> {
    let interval_opt: Option<i64> = r.get(8);
    let late_opt: Option<i64> = r.get(9);
    let missed_str: String = r.get(10);
    let missed_policy = decode_missed_policy(&missed_str)?;
    Ok(ScheduleRecord {
        schedule_id: r.get(0),
        generation: i64_to_u64(r.get(1)),
        occurrence_seq: i64_to_u64(r.get(2)),
        target_address: r.get(3),
        handler_name: r.get(4),
        codec: r.get(5),
        payload: r.get(6),
        next_run_ms: i64_to_u64(r.get(7)),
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
        inbox_capacity: usize::try_from(r.get::<_, i32>(11)).unwrap_or(1).max(1),
        active: r.get(12),
        unknown_handler_preserved: r.get(13),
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

fn prefix_upper_bound_utf8(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(ch) = chars.pop() {
        let mut code = u32::from(ch);
        while code < u32::from(char::MAX) {
            code += 1;
            if let Some(next_ch) = char::from_u32(code) {
                chars.push(next_ch);
                return Some(chars.into_iter().collect());
            }
        }
    }
    None
}

fn try_u64_to_i64(val: u64, field: &str) -> Result<i64, DurableError> {
    i64::try_from(val).map_err(|_| {
        DurableError::InvalidArgument(format!(
            "{field} value {val} exceeds PostgreSQL BIGINT maximum ({})",
            i64::MAX
        ))
    })
}

fn i64_to_u64(val: i64) -> u64 {
    u64::try_from(val).unwrap_or(0)
}

fn u32_to_i32(val: u32) -> i32 {
    i32::try_from(val).unwrap_or(i32::MAX)
}

fn i32_to_u32(val: i32) -> u32 {
    u32::try_from(val).unwrap_or(0)
}

fn usize_to_i32(val: usize) -> i32 {
    i32::try_from(val).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use relega_storage::ManualClock;

    #[test]
    fn durable_prefix_enforces_postgres_63_byte_namedatalen_for_all_tables_and_indexes() {
        assert_eq!(MAX_DURABLE_PREFIX_LEN, 44);
        let max_prefix = "p".repeat(44);
        let too_long = "p".repeat(45);
        assert_eq!(
            validate_pg_ident(&max_prefix, MAX_DURABLE_PREFIX_LEN),
            Ok(())
        );
        assert_eq!(
            validate_pg_ident(&too_long, MAX_DURABLE_PREFIX_LEN),
            Err(StorageError::InvalidTableName)
        );

        let ddl = build_durable_ddl(&max_prefix);
        for suffix in [
            "_actors",
            "_inbox",
            "_receipts",
            "_outbox",
            "_domain_ops",
            "_stream",
            "_stream_meta",
            "_stream_checkpoints",
            "_cp_one_active",
            "_subscriptions",
            "_sub_inflight",
            "_ingress_cursor",
            "_timers",
            "_actors_addr_c",
            "_inbox_exh_ord",
            "_rcpt_status_exp",
            "_outbox_st_ord",
            "_timers_act_next",
        ] {
            let ident = format!("{max_prefix}{suffix}");
            assert!(
                ident.len() <= PG_MAX_IDENT_LEN,
                "identifier {ident} exceeds 63 bytes ({})",
                ident.len()
            );
            assert!(
                ddl.contains(&format!("\"{ident}\"")),
                "DDL missing identifier {ident}"
            );
        }
        assert!(ddl.contains("CHECK (state IN ('staging', 'active', 'superseded'))"));
    }

    #[tokio::test]
    async fn connect_rejects_prefix_longer_than_44_bytes_before_dialing() {
        let too_long = "p".repeat(45);
        let err = PostgresDurableHost::connect_with_prefix_and_clock(
            "postgres://127.0.0.1:1/unused",
            &too_long,
            ManualClock::new(0),
        )
        .await
        .expect_err("prefix > 44 bytes must be rejected");
        assert_eq!(err, StorageError::InvalidTableName);
    }
}
