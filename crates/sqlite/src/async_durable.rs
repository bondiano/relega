//! Asynchronous SQLite [`DurableHost`] with group-commit write batching and a
//! concurrent read-only WAL connection pool.
//!
//! Preserves strict `WAL` + verified `PRAGMA synchronous = FULL` durability while
//! amortizing per-transaction fsync overhead across concurrent writers through
//! per-operation `SAVEPOINT` error isolation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::process::abort;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::Builder as ThreadBuilder;
use std::time::{Duration, Instant};

use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_storage::{
    AdmitDueReport, AdmitOutcome, AdmitRequest, BackendErrorKind, Clock, CompactionReport,
    DueOccurrence, DurableActor, DurableDiagnostics, DurableEffectId, DurableError, DurableHost,
    DurableReceipt, EffectStatus, InboxEntry, OutboxRecord, ReconcileAction, ReplaySnapshot,
    RetentionPolicy, ScheduleOp, ScheduleRecord, ScheduleSpec, StorageError, StreamCheckpoint,
    StreamEvent, StreamRevisionGuard, SubInFlightTracker, SubscriptionPoll, SystemClock,
    TurnCommit, TurnFailure, VerifiedCheckpoint, validate_stream_guard_facts,
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::spawn_blocking;

use crate::durable::{
    BatchOpOutcome, CrashPoint, ack_subscription_on_conn, actor_conn,
    addresses_with_pending_work_conn, admit_due_msg5_on_conn, admit_in_tx,
    admit_schedule_msg5_in_tx, cancel_schedule_in_tx, claim_all_due_s4_in_tx, claim_due_s4_in_tx,
    claim_next_effect_in_tx, claim_owner_in_tx, compact_stream_in_tx, complete_turn_guarded_in_tx,
    confirm_source_offset_in_tx, confirmed_source_offset_conn, domain_operation_conn,
    durable_diagnostics_conn, install_staging_checkpoint_in_tx, list_actor_addresses_conn,
    list_pending_schedules_conn, load_checkpoints_conn, load_replay_snapshot_conn,
    load_stream_range_conn, manual_retry_effect_in_tx, manual_retry_head_in_tx,
    mark_effect_delivered_in_tx, mark_effect_retry_or_fail_in_tx, mark_effect_unknown_in_tx,
    migrate_durable_schema, outbox_for_conn, peek_head_conn, pending_for_conn,
    poll_subscription_on_conn, prune_completed_receipts_in_tx, prune_delivered_outbox_in_tx,
    prune_domain_operations_in_tx, prune_inactive_schedules_in_tx,
    prune_stream_with_policy_on_conn, read_stream_after_conn, receipt_conn,
    reconcile_unknown_in_tx, record_turn_failure_in_tx, register_subscription_in_tx,
    resync_subscription_on_conn, schedule_conn, stream_revision_conn, subscription_cursor_conn,
    upsert_schedule_in_tx, verify_and_promote_checkpoint_on_conn,
};
use crate::kv::{configure_connection, map_sqlite_err};

/// Default maximum write operations coalesced into one SQLite `BEGIN IMMEDIATE` transaction.
pub const DEFAULT_GROUP_COMMIT_MAX_BATCH: usize = 64;
/// Default number of read-only WAL connections in the concurrent read pool.
pub const DEFAULT_READ_POOL_SIZE: usize = 4;
/// Default bounded write queue capacity before returning [`StorageError::Overloaded`].
pub const DEFAULT_MAX_PENDING_WRITES: usize = 4_096;

/// Configuration for [`AsyncSqliteDurableHost`] write group-commit, backpressure, and read pooling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupCommitConfig {
    /// Maximum write operations coalesced into a single `BEGIN IMMEDIATE ... COMMIT` transaction.
    pub max_batch: usize,
    /// Optional linger window waiting for additional writes after the first op arrives.
    ///
    /// `Duration::ZERO` (the default) uses pure piggyback batching: drains all already-queued
    /// writes immediately without introducing artificial wait latency under low concurrency.
    pub linger: Duration,
    /// Number of read-only WAL connections used to execute concurrent reads (clamped `1..=64`
    /// for file-backed databases; ignored for `:memory:` databases).
    pub read_pool_size: usize,
    /// Maximum queued write commands allowed before rejecting new writes with
    /// [`StorageError::Overloaded`] (clamped to `>= 1`).
    pub max_pending_writes: usize,
}

impl Default for GroupCommitConfig {
    fn default() -> Self {
        Self {
            max_batch: DEFAULT_GROUP_COMMIT_MAX_BATCH,
            linger: Duration::ZERO,
            read_pool_size: DEFAULT_READ_POOL_SIZE,
            max_pending_writes: DEFAULT_MAX_PENDING_WRITES,
        }
    }
}

impl GroupCommitConfig {
    /// Create a default configuration (`max_batch = 64`, `linger = 0`, `read_pool_size = 4`,
    /// `max_pending_writes = 4096`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Override maximum operations per group-commit transaction (clamped to `>= 1`).
    #[must_use]
    pub fn with_max_batch(mut self, max_batch: usize) -> Self {
        self.max_batch = max_batch.max(1);
        self
    }

    /// Override optional batching linger duration (`Duration::ZERO` for piggyback-only).
    #[must_use]
    pub const fn with_linger(mut self, linger: Duration) -> Self {
        self.linger = linger;
        self
    }

    /// Override the number of read-only WAL pool connections (clamped `1..=64`).
    #[must_use]
    pub fn with_read_pool_size(mut self, size: usize) -> Self {
        self.read_pool_size = size.clamp(1, 64);
        self
    }

    /// Override bounded write queue capacity before returning [`StorageError::Overloaded`]
    /// (clamped to `>= 1`).
    #[must_use]
    pub fn with_max_pending_writes(mut self, max_pending_writes: usize) -> Self {
        self.max_pending_writes = max_pending_writes.max(1);
        self
    }
}

struct ReadPool {
    permits: Arc<Semaphore>,
    idle: Mutex<Vec<Connection>>,
    size: usize,
}

struct ReadConnGuard {
    pool: Arc<ReadPool>,
    conn: Option<Connection>,
}

impl Drop for ReadConnGuard {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            let mut idle = self
                .pool
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            idle.push(conn);
        }
    }
}

impl ReadPool {
    fn open(path: &Path, size: usize) -> Result<Self, StorageError> {
        let count = size.clamp(1, 64);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut conns = Vec::with_capacity(count);
        for _ in 0..count {
            let conn = Connection::open_with_flags(path, flags).map_err(map_sqlite_err)?;
            conn.busy_timeout(Duration::from_secs(5))
                .map_err(map_sqlite_err)?;
            conn.pragma_update(None, "query_only", "ON")
                .map_err(map_sqlite_err)?;
            conns.push(conn);
        }
        Ok(Self {
            permits: Arc::new(Semaphore::new(count)),
            idle: Mutex::new(conns),
            size: count,
        })
    }

    async fn run<T, F>(self: &Arc<Self>, f: F) -> Result<T, DurableError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DurableError> + Send + 'static,
    {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| closed_host_error())?;
        let conn = {
            let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
            idle.pop()
                .ok_or_else(|| StorageError::backend(BackendErrorKind::Io, "read pool empty"))?
        };
        let pool = Arc::clone(self);
        spawn_blocking(move || {
            let _permit = permit;
            let mut guard = ReadConnGuard {
                pool,
                conn: Some(conn),
            };
            let conn_ref = guard.conn.as_mut().expect("read connection present");
            f(conn_ref)
        })
        .await
        .map_err(|_| closed_host_error())?
    }
}

type PendingReply = Box<dyn FnOnce(Result<(), StorageError>) + Send>;

#[derive(Default)]
struct BatchCrashFlags {
    admit_accepted: bool,
    completion: bool,
    effect_claim: bool,
}

enum BatchCall<'a> {
    Run(&'a Connection, &'a mut BatchCrashFlags),
    Abort(StorageError),
}

type BatchExecFn = Box<dyn FnOnce(BatchCall<'_>) -> Option<PendingReply> + Send>;
type BarrierExecFn = Box<dyn FnOnce(&mut Connection, &WriterCtx) + Send>;

enum WriterCommand {
    Batch(BatchExecFn),
    Barrier(BarrierExecFn),
}

struct WriterQueueState {
    queue: VecDeque<WriterCommand>,
    closed: bool,
}

struct WriterQueue {
    state: Mutex<WriterQueueState>,
    cvar: Condvar,
    max_pending_writes: usize,
}

impl WriterQueue {
    fn new(max_pending_writes: usize) -> Self {
        Self {
            state: Mutex::new(WriterQueueState {
                queue: VecDeque::new(),
                closed: false,
            }),
            cvar: Condvar::new(),
            max_pending_writes: max_pending_writes.max(1),
        }
    }

    fn push(&self, cmd: WriterCommand) -> Result<(), DurableError> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.closed {
            return Err(closed_host_error());
        }
        if guard.queue.len() >= self.max_pending_writes {
            return Err(DurableError::Storage(StorageError::Overloaded));
        }
        let was_empty = guard.queue.is_empty();
        guard.queue.push_back(cmd);
        drop(guard);
        if was_empty {
            self.cvar.notify_one();
        }
        Ok(())
    }

    fn close(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.closed = true;
        drop(guard);
        self.cvar.notify_all();
    }
}

struct WriterCtx {
    crash_point: Arc<Mutex<Option<CrashPoint>>>,
    in_flight_subs: Arc<Mutex<BTreeMap<(String, String), SubInFlightTracker>>>,
    committed_batches: Arc<AtomicU64>,
    committed_ops: Arc<AtomicU64>,
}

impl WriterCtx {
    fn maybe_crash(&self, point: CrashPoint) {
        let armed = *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if armed == Some(point) {
            abort();
        }
    }
}

struct AsyncHostInner<C> {
    queue: Arc<WriterQueue>,
    read_pool: Option<Arc<ReadPool>>,
    clock: C,
    crash_point: Arc<Mutex<Option<CrashPoint>>>,
    in_flight_subs: Arc<Mutex<BTreeMap<(String, String), SubInFlightTracker>>>,
    committed_batches: Arc<AtomicU64>,
    committed_ops: Arc<AtomicU64>,
}

impl<C> Drop for AsyncHostInner<C> {
    fn drop(&mut self) {
        self.queue.close();
    }
}

/// Async SQLite WAL [`DurableHost`] combining a dedicated group-commit writer thread
/// (`PRAGMA synchronous = FULL`, per-op `SAVEPOINT` isolation) with a concurrent
/// read-only WAL connection pool.
#[derive(Clone)]
pub struct AsyncSqliteDurableHost<C = SystemClock> {
    inner: Arc<AsyncHostInner<C>>,
}

impl<C> AsyncSqliteDurableHost<C> {
    /// Arm a deterministic process-abort point for child-process crash-matrix testing.
    pub fn arm_crash_point(&self, point: Option<CrashPoint>) {
        *self
            .inner
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = point;
    }

    /// Number of SQLite group-commit transactions committed by the writer thread.
    #[must_use]
    pub fn committed_batches(&self) -> u64 {
        self.inner.committed_batches.load(Ordering::Relaxed)
    }

    /// Total write operations committed across all group-commit batches.
    #[must_use]
    pub fn committed_ops(&self) -> u64 {
        self.inner.committed_ops.load(Ordering::Relaxed)
    }

    /// Active read-only WAL connection pool size (`0` for in-memory databases).
    #[must_use]
    pub fn read_pool_size(&self) -> usize {
        self.inner.read_pool.as_ref().map_or(0, |p| p.size)
    }
}

impl<C> fmt::Debug for AsyncSqliteDurableHost<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncSqliteDurableHost")
            .field("read_pool_size", &self.read_pool_size())
            .field("committed_batches", &self.committed_batches())
            .field("committed_ops", &self.committed_ops())
            .finish_non_exhaustive()
    }
}

impl AsyncSqliteDurableHost<SystemClock> {
    /// Open or create an async group-commit SQLite durable host at `path` with defaults.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with_clock_and_config(path, SystemClock, GroupCommitConfig::default())
    }

    /// Open or create an async group-commit SQLite durable host at `path` with custom config.
    pub fn open_with_config(
        path: impl AsRef<Path>,
        config: GroupCommitConfig,
    ) -> Result<Self, StorageError> {
        Self::open_with_clock_and_config(path, SystemClock, config)
    }

    /// Open an in-memory async group-commit SQLite durable host for tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::open_in_memory_with_clock_and_config(SystemClock, GroupCommitConfig::default())
    }
}

impl<C: Clock> AsyncSqliteDurableHost<C> {
    /// Open or create an async group-commit SQLite durable host at `path` driven by `clock`
    /// and `config`.
    pub fn open_with_clock_and_config(
        path: impl AsRef<Path>,
        clock: C,
        config: GroupCommitConfig,
    ) -> Result<Self, StorageError> {
        let path_ref = path.as_ref();
        let writer_conn = Connection::open(path_ref).map_err(map_sqlite_err)?;
        configure_connection(&writer_conn, true)?;
        migrate_durable_schema(&writer_conn)?;
        let read_pool = Arc::new(ReadPool::open(path_ref, config.read_pool_size)?);
        Self::spawn_with_conn(writer_conn, Some(read_pool), clock, config)
    }

    /// Open an in-memory async group-commit SQLite durable host driven by `clock` and `config`.
    pub fn open_in_memory_with_clock_and_config(
        clock: C,
        config: GroupCommitConfig,
    ) -> Result<Self, StorageError> {
        let writer_conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_connection(&writer_conn, false)?;
        migrate_durable_schema(&writer_conn)?;
        Self::spawn_with_conn(writer_conn, None, clock, config)
    }

    fn spawn_with_conn(
        writer_conn: Connection,
        read_pool: Option<Arc<ReadPool>>,
        clock: C,
        config: GroupCommitConfig,
    ) -> Result<Self, StorageError> {
        let queue = Arc::new(WriterQueue::new(config.max_pending_writes));
        let crash_point = Arc::new(Mutex::new(None));
        let in_flight_subs = Arc::new(Mutex::new(BTreeMap::new()));
        let committed_batches = Arc::new(AtomicU64::new(0));
        let committed_ops = Arc::new(AtomicU64::new(0));

        let ctx = WriterCtx {
            crash_point: Arc::clone(&crash_point),
            in_flight_subs: Arc::clone(&in_flight_subs),
            committed_batches: Arc::clone(&committed_batches),
            committed_ops: Arc::clone(&committed_ops),
        };
        let worker_queue = Arc::clone(&queue);
        let max_batch = config.max_batch.max(1);
        let linger = config.linger;

        ThreadBuilder::new()
            .name(String::from("relega-sqlite-writer"))
            .spawn(move || writer_loop(writer_conn, &worker_queue, &ctx, max_batch, linger))
            .map_err(|err| {
                StorageError::backend(
                    BackendErrorKind::Io,
                    format!("failed to spawn SQLite group-commit writer thread: {err}"),
                )
            })?;

        Ok(Self {
            inner: Arc::new(AsyncHostInner {
                queue,
                read_pool,
                clock,
                crash_point,
                in_flight_subs,
                committed_batches,
                committed_ops,
            }),
        })
    }

    /// Clear transient in-flight subscription state on subscriber reconnect.
    pub fn reset_subscription_in_flight(&self, sub_id: &str, stream_id: &str) {
        let mut map = self
            .inner
            .in_flight_subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.remove(&(sub_id.to_owned(), stream_id.to_owned()));
    }

    /// List all unfinished inbox items in strictly ascending `seq` order for `address`.
    pub async fn pending_for(&self, address: &str) -> Result<Vec<InboxEntry>, DurableError> {
        let address = address.to_owned();
        self.run_read(move |conn| pending_for_conn(conn, &address))
            .await
    }

    /// List every address that currently has unfinished work in `durable_inbox`.
    pub async fn addresses_with_pending_work(&self) -> Result<Vec<String>, DurableError> {
        self.run_read(|conn| addresses_with_pending_work_conn(conn))
            .await
    }

    /// Read durable confirmed cursor for `(sub_id, stream_id)`.
    pub async fn subscription_cursor(
        &self,
        sub_id: &str,
        stream_id: &str,
    ) -> Result<u64, DurableError> {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        self.run_read(move |conn| subscription_cursor_conn(conn, &sub_id, &stream_id))
            .await
    }

    /// Compact stream events strictly older than `retain_from_pos`.
    pub async fn compact_stream(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        checkpoint: &StreamCheckpoint,
    ) -> Result<(), DurableError> {
        let stream_id = stream_id.to_owned();
        let checkpoint = checkpoint.clone();
        self.submit_batch(move |conn, _flags| {
            result_to_outcome(compact_stream_in_tx(
                conn,
                &stream_id,
                retain_from_pos,
                &checkpoint,
            ))
        })
        .await
    }

    /// Inspect stored domain operational key payload.
    pub async fn domain_operation(&self, op_key: &str) -> Result<Option<Vec<u8>>, DurableError> {
        let op_key = op_key.to_owned();
        self.run_read(move |conn| domain_operation_conn(conn, &op_key))
            .await
    }

    /// Non-transactional poll: claim all currently due schedules whose `handler_name` is known.
    pub async fn claim_all_due_s4(
        &self,
        known_handlers: &BTreeSet<String>,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let known = known_handlers.clone();
        let now = self.inner.clock.now_ms();
        self.submit_batch(move |conn, _flags| {
            result_to_outcome(claim_all_due_s4_in_tx(conn, &known, now))
        })
        .await
    }

    /// Durable atomic `admit + advance` for one specific `(schedule_id, expected_generation)`.
    pub async fn admit_schedule_msg5(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let schedule_id = schedule_id.to_owned();
        let known = known_handlers.cloned();
        let now = self.inner.clock.now_ms();
        self.submit_barrier(move |conn, ctx| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(map_sqlite_err)?;
            let admitted = admit_schedule_msg5_in_tx(
                &tx,
                &schedule_id,
                expected_generation,
                known.as_ref(),
                now,
            )?;
            ctx.maybe_crash(CrashPoint::BeforeScheduleAdmitCommit);
            tx.commit().map_err(map_sqlite_err)?;
            ctx.maybe_crash(CrashPoint::AfterScheduleAdmitCommit);
            Ok(admitted)
        })
        .await
    }

    async fn run_read<T, F>(&self, f: F) -> Result<T, DurableError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DurableError> + Send + 'static,
    {
        if let Some(pool) = &self.inner.read_pool {
            pool.run(f).await
        } else {
            self.submit_barrier(move |conn, _ctx| f(conn)).await
        }
    }

    async fn submit_batch<T, F>(&self, f: F) -> Result<T, DurableError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection, &mut BatchCrashFlags) -> BatchOpOutcome<T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let exec: BatchExecFn = Box::new(move |call| match call {
            BatchCall::Run(conn, flags) => match f(conn, flags) {
                BatchOpOutcome::Commit(res) => Some(Box::new(move |commit_res| {
                    let final_res = match commit_res {
                        Ok(()) => res,
                        Err(err) => Err(DurableError::Storage(err)),
                    };
                    let _ = tx.send(final_res);
                })),
                BatchOpOutcome::Rollback(err) => {
                    let _ = tx.send(Err(err));
                    None
                }
            },
            BatchCall::Abort(err) => {
                let _ = tx.send(Err(DurableError::Storage(err)));
                None
            }
        });
        self.inner.queue.push(WriterCommand::Batch(exec))?;
        rx.await.map_err(|_| closed_host_error())?
    }

    async fn submit_barrier<T, F>(&self, f: F) -> Result<T, DurableError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection, &WriterCtx) -> Result<T, DurableError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let exec: BarrierExecFn = Box::new(move |conn, ctx| {
            let res = f(conn, ctx);
            let _ = tx.send(res);
        });
        self.inner.queue.push(WriterCommand::Barrier(exec))?;
        rx.await.map_err(|_| closed_host_error())?
    }

    fn now_i64(&self) -> i64 {
        i64::try_from(self.inner.clock.now_ms()).unwrap_or(i64::MAX)
    }
}

fn result_to_outcome<T>(res: Result<T, DurableError>) -> BatchOpOutcome<T> {
    match res {
        Ok(val) => BatchOpOutcome::Commit(Ok(val)),
        Err(err) => BatchOpOutcome::Rollback(err),
    }
}

fn closed_host_error() -> DurableError {
    DurableError::Storage(StorageError::backend(
        BackendErrorKind::Unavailable,
        "SQLite group-commit writer closed",
    ))
}

fn writer_loop(
    mut conn: Connection,
    queue: &WriterQueue,
    ctx: &WriterCtx,
    max_batch: usize,
    linger: Duration,
) {
    let mut batch: Vec<BatchExecFn> = Vec::with_capacity(max_batch);
    let mut pending_barrier: Option<BarrierExecFn> = None;

    loop {
        if let Some(barrier) = pending_barrier.take() {
            barrier(&mut conn, ctx);
            continue;
        }

        batch.clear();
        let mut guard = queue.state.lock().unwrap_or_else(PoisonError::into_inner);
        while guard.queue.is_empty() && !guard.closed {
            guard = queue
                .cvar
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }

        let Some(first) = guard.queue.pop_front() else {
            if guard.closed {
                return;
            }
            continue;
        };

        match first {
            WriterCommand::Barrier(barrier) => {
                drop(guard);
                barrier(&mut conn, ctx);
                continue;
            }
            WriterCommand::Batch(op) => {
                batch.push(op);
            }
        }

        // Piggyback drain of all already-queued batchable ops up to max_batch.
        drain_batch_from_queue(
            &mut guard.queue,
            &mut batch,
            &mut pending_barrier,
            max_batch,
        );

        if !linger.is_zero()
            && batch.len() < max_batch
            && pending_barrier.is_none()
            && !guard.closed
        {
            let deadline = Instant::now() + linger;
            while batch.len() < max_batch && pending_barrier.is_none() && !guard.closed {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if remaining.is_zero() {
                    break;
                }
                let (next_guard, timeout_res) = queue
                    .cvar
                    .wait_timeout(guard, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                guard = next_guard;
                drain_batch_from_queue(
                    &mut guard.queue,
                    &mut batch,
                    &mut pending_barrier,
                    max_batch,
                );
                if timeout_res.timed_out() {
                    break;
                }
            }
        }
        drop(guard);

        execute_group_commit_batch(&mut conn, ctx, &mut batch);
    }
}

fn drain_batch_from_queue(
    queue: &mut VecDeque<WriterCommand>,
    batch: &mut Vec<BatchExecFn>,
    pending_barrier: &mut Option<BarrierExecFn>,
    max_batch: usize,
) {
    while batch.len() < max_batch {
        let Some(next) = queue.pop_front() else {
            break;
        };
        match next {
            WriterCommand::Batch(op) => batch.push(op),
            WriterCommand::Barrier(barrier) => {
                *pending_barrier = Some(barrier);
                break;
            }
        }
    }
}

fn execute_group_commit_batch(
    conn: &mut Connection,
    ctx: &WriterCtx,
    batch: &mut Vec<BatchExecFn>,
) {
    let mut tx = match conn.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(tx) => tx,
        Err(err) => {
            let storage_err = map_sqlite_err(err);
            for op in batch.drain(..) {
                let _ = op(BatchCall::Abort(storage_err.clone()));
            }
            return;
        }
    };

    let mut flags = BatchCrashFlags::default();
    let mut replies: Vec<PendingReply> = Vec::with_capacity(batch.len());

    // Fast path: when batch has only 1 op, no inner SAVEPOINT is needed because the outer tx rolls back on error.
    if batch.len() == 1 {
        let op = batch.pop().expect("single op");
        if let Some(reply) = op(BatchCall::Run(&tx, &mut flags)) {
            replies.push(reply);
        } else {
            let _ = tx.rollback();
            return;
        }
    } else {
        let mut sp_abort_err: Option<StorageError> = None;
        let mut iter = batch.drain(..);
        for op in iter.by_ref() {
            match tx.savepoint() {
                Ok(mut sp) => {
                    if let Some(reply) = op(BatchCall::Run(&sp, &mut flags)) {
                        if let Err(err) = sp.commit() {
                            reply(Err(map_sqlite_err(err)));
                        } else {
                            replies.push(reply);
                        }
                    } else {
                        let _ = sp.rollback();
                    }
                }
                Err(err) => {
                    let storage_err = map_sqlite_err(err);
                    let _ = op(BatchCall::Abort(storage_err.clone()));
                    sp_abort_err = Some(storage_err);
                    break;
                }
            }
        }
        if let Some(storage_err) = sp_abort_err {
            let _ = tx.rollback();
            for op in iter {
                let _ = op(BatchCall::Abort(storage_err.clone()));
            }
            for reply in replies {
                reply(Err(storage_err.clone()));
            }
            return;
        }
    }

    if replies.is_empty() {
        let _ = tx.rollback();
        return;
    }

    if flags.admit_accepted {
        ctx.maybe_crash(CrashPoint::BeforeAdmitCommit);
    }
    if flags.completion {
        ctx.maybe_crash(CrashPoint::BeforeCompletionCommit);
    }

    match tx.commit() {
        Ok(()) => {
            if flags.admit_accepted {
                ctx.maybe_crash(CrashPoint::AfterAdmitCommit);
            }
            if flags.completion {
                ctx.maybe_crash(CrashPoint::AfterCompletionCommit);
            }
            if flags.effect_claim {
                ctx.maybe_crash(CrashPoint::AfterEffectClaim);
            }
            let ops = u64::try_from(replies.len()).unwrap_or(u64::MAX);
            ctx.committed_batches.fetch_add(1, Ordering::Relaxed);
            ctx.committed_ops.fetch_add(ops, Ordering::Relaxed);
            for reply in replies {
                reply(Ok(()));
            }
        }
        Err(err) => {
            let storage_err = map_sqlite_err(err);
            for reply in replies {
                reply(Err(storage_err.clone()));
            }
        }
    }
}

impl<C: Clock> DurableHost for AsyncSqliteDurableHost<C> {
    fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> impl Future<Output = Result<DurableActor, DurableError>> + Send {
        let address = address.to_owned();
        let owner_id = owner_id.to_owned();
        async move {
            let now = self.now_i64();
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(claim_owner_in_tx(conn, &address, &owner_id, epoch, now))
            })
            .await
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
            self.submit_batch(move |conn, flags| match admit_in_tx(conn, &req) {
                Ok(out) => {
                    if matches!(out, AdmitOutcome::Accepted { .. }) {
                        flags.admit_accepted = true;
                    }
                    BatchOpOutcome::Commit(Ok(out))
                }
                Err(err) => BatchOpOutcome::Rollback(err),
            })
            .await
        }
    }

    fn peek_head(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<InboxEntry>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            self.run_read(move |conn| peek_head_conn(conn, &address))
                .await
        }
    }

    fn actor(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<DurableActor>, DurableError>> + Send {
        let address = address.to_owned();
        async move { self.run_read(move |conn| actor_conn(conn, &address)).await }
    }

    fn list_actor_addresses(
        &self,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<String>, DurableError>> + Send {
        let prefix = prefix.to_owned();
        async move {
            self.run_read(move |conn| list_actor_addresses_conn(conn, &prefix))
                .await
        }
    }

    fn receipt(
        &self,
        receipt_key: &str,
    ) -> impl Future<Output = Result<Option<DurableReceipt>, DurableError>> + Send {
        let receipt_key = receipt_key.to_owned();
        async move {
            self.run_read(move |conn| receipt_conn(conn, &receipt_key))
                .await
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
            let now_ms = self.inner.clock.now_ms();
            self.submit_batch(move |conn, flags| {
                match complete_turn_guarded_in_tx(
                    conn,
                    commit,
                    &schedule_ops,
                    stream_guard.as_ref(),
                    now_ms,
                ) {
                    Ok(status) => {
                        flags.completion = true;
                        BatchOpOutcome::Commit(Ok(status))
                    }
                    Err(err) => BatchOpOutcome::Rollback(err),
                }
            })
            .await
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
        let safe_cause = failure.safe_cause.to_owned();
        let backoff = failure.backoff;
        let max_attempts = failure.max_attempts;
        async move {
            let now_ms = self.inner.clock.now_ms();
            self.submit_batch(move |conn, _flags| {
                let failure_ref = TurnFailure {
                    address: &address,
                    expected_seq,
                    owner_id: &owner_id,
                    owner_epoch,
                    safe_cause: &safe_cause,
                    backoff,
                    max_attempts,
                };
                result_to_outcome(record_turn_failure_in_tx(conn, &failure_ref, now_ms))
            })
            .await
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
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(manual_retry_head_in_tx(conn, &address))
            })
            .await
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
            let now_u64 = self.inner.clock.now_ms();
            self.submit_batch(move |conn, flags| {
                let outcome =
                    claim_next_effect_in_tx(conn, &address, None, &owner_id, owner_epoch, now_u64);
                if matches!(outcome, BatchOpOutcome::Commit(Ok(Some(_)))) {
                    flags.effect_claim = true;
                }
                outcome
            })
            .await
        }
    }

    fn claim_next_effect_for_target(
        &self,
        address: &str,
        target: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<Option<OutboxRecord>, DurableError>> + Send {
        let address = address.to_owned();
        let target = target.to_owned();
        let owner_id = owner_id.to_owned();
        async move {
            let now_u64 = self.inner.clock.now_ms();
            self.submit_batch(move |conn, flags| {
                let outcome = claim_next_effect_in_tx(
                    conn,
                    &address,
                    Some(&target),
                    &owner_id,
                    owner_epoch,
                    now_u64,
                );
                if matches!(outcome, BatchOpOutcome::Commit(Ok(Some(_)))) {
                    flags.effect_claim = true;
                }
                outcome
            })
            .await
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
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(mark_effect_delivered_in_tx(
                    conn,
                    &id,
                    &owner_id,
                    owner_epoch,
                ))
            })
            .await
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
        let safe_cause = safe_cause.to_owned();
        async move {
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(mark_effect_unknown_in_tx(
                    conn,
                    &id,
                    &owner_id,
                    owner_epoch,
                    &safe_cause,
                ))
            })
            .await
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
        let safe_cause = safe_cause.to_owned();
        async move {
            let now_ms = self.inner.clock.now_ms();
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(mark_effect_retry_or_fail_in_tx(
                    conn,
                    &id,
                    &owner_id,
                    owner_epoch,
                    &safe_cause,
                    retry_after,
                    max_attempts,
                    now_ms,
                ))
            })
            .await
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
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(reconcile_unknown_in_tx(conn, &id, action))
            })
            .await
        }
    }

    fn manual_retry_effect(
        &self,
        id: &DurableEffectId,
        authorized: bool,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
        let id = id.clone();
        async move {
            if !authorized {
                return Err(DurableError::Unauthorized);
            }
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(manual_retry_effect_in_tx(conn, &id))
            })
            .await
        }
    }

    fn outbox_for(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Vec<OutboxRecord>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            self.run_read(move |conn| outbox_for_conn(conn, &address))
                .await
        }
    }

    fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let source_stream = source_stream.to_owned();
        async move {
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(confirm_source_offset_in_tx(
                    conn,
                    &source_stream,
                    confirmed_offset,
                ))
            })
            .await
        }
    }

    fn confirmed_source_offset(
        &self,
        source_stream: &str,
    ) -> impl Future<Output = Result<i64, DurableError>> + Send {
        let source_stream = source_stream.to_owned();
        async move {
            self.run_read(move |conn| confirmed_source_offset_conn(conn, &source_stream))
                .await
        }
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        let now = self.now_i64();
        self.submit_batch(move |conn, _flags| {
            result_to_outcome(prune_completed_receipts_in_tx(conn, now))
        })
        .await
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        self.submit_batch(move |conn, _flags| {
            result_to_outcome(prune_delivered_outbox_in_tx(conn, limit))
        })
        .await
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        self.submit_batch(move |conn, _flags| {
            result_to_outcome(prune_domain_operations_in_tx(conn, limit))
        })
        .await
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        self.submit_batch(move |conn, _flags| {
            result_to_outcome(prune_inactive_schedules_in_tx(conn, limit))
        })
        .await
    }

    fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(register_subscription_in_tx(
                    conn,
                    &sub_id,
                    &stream_id,
                    max_in_flight,
                ))
            })
            .await
        }
    }

    fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            self.submit_barrier(move |conn, ctx| {
                poll_subscription_on_conn(conn, &ctx.in_flight_subs, &sub_id, &stream_id, limit)
            })
            .await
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
            self.submit_barrier(move |conn, ctx| {
                ack_subscription_on_conn(conn, &ctx.in_flight_subs, &sub_id, &stream_id, position)
            })
            .await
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
            self.submit_barrier(move |conn, ctx| {
                resync_subscription_on_conn(
                    conn,
                    &ctx.in_flight_subs,
                    &sub_id,
                    &stream_id,
                    checkpoint_pos,
                )
            })
            .await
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
            self.run_read(move |conn| read_stream_after_conn(conn, &stream_id, after_pos, limit))
                .await
        }
    }

    fn stream_revision(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            self.run_read(move |conn| stream_revision_conn(conn, &stream_id))
                .await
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
            self.submit_barrier(move |conn, ctx| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(map_sqlite_err)?;
                let cp = install_staging_checkpoint_in_tx(
                    &tx,
                    &stream_id,
                    position,
                    schema_version,
                    snapshot,
                )?;
                ctx.maybe_crash(CrashPoint::BeforeCheckpointInstall);
                tx.commit().map_err(map_sqlite_err)?;
                ctx.maybe_crash(CrashPoint::AfterCheckpointInstallBeforePromote);
                Ok(cp)
            })
            .await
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
            // Keep the entire promotion atomic in one `BEGIN IMMEDIATE` transaction on the
            // writer thread while executing the non-`'static` `verify_snapshot` closure on the
            // async caller's stack via a two-oneshot handshake.
            let (prompt_tx, prompt_rx) = oneshot::channel::<(u32, Vec<u8>)>();
            let (verdict_tx, verdict_rx) = oneshot::channel::<Result<(), String>>();
            let (done_tx, done_rx) = oneshot::channel::<Result<VerifiedCheckpoint, DurableError>>();

            let prompt_slot = Mutex::new(Some(prompt_tx));
            let verdict_slot = Mutex::new(Some(verdict_rx));

            let exec: BarrierExecFn = Box::new(move |conn, ctx| {
                let promoted = verify_and_promote_checkpoint_on_conn(
                    conn,
                    &stream_id,
                    generation,
                    |schema_ver, snap| {
                        let tx = prompt_slot
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take()
                            .ok_or_else(|| String::from("verify_snapshot called twice"))?;
                        let rx = verdict_slot
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take()
                            .ok_or_else(|| String::from("verify_snapshot response missing"))?;
                        tx.send((schema_ver, snap.to_vec()))
                            .map_err(|_| String::from("checkpoint verifier cancelled"))?;
                        rx.blocking_recv()
                            .map_err(|_| String::from("checkpoint verifier dropped"))?
                    },
                );
                if promoted.is_ok() {
                    ctx.maybe_crash(CrashPoint::AfterCheckpointPromoteBeforePrune);
                }
                let _ = done_tx.send(promoted);
            });

            self.inner.queue.push(WriterCommand::Barrier(exec))?;

            if let Ok((schema_ver, snap)) = prompt_rx.await {
                let verdict = verify_snapshot(schema_ver, &snap);
                let _ = verdict_tx.send(verdict);
            }
            done_rx.await.map_err(|_| closed_host_error())?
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
            self.submit_barrier(move |conn, ctx| {
                prune_stream_with_policy_on_conn(conn, &stream_id, retain_from_pos, policy, || {
                    ctx.maybe_crash(CrashPoint::DuringPrune);
                })
            })
            .await
        }
    }

    fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<Vec<VerifiedCheckpoint>, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            self.run_read(move |conn| load_checkpoints_conn(conn, &stream_id))
                .await
        }
    }

    fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<(u64, u64, Vec<StreamEvent>), DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            self.run_read(move |conn| load_stream_range_conn(conn, &stream_id))
                .await
        }
    }

    fn load_replay_snapshot(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<ReplaySnapshot, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            self.run_read(move |conn| load_replay_snapshot_conn(conn, &stream_id))
                .await
        }
    }

    fn upsert_schedule(
        &self,
        spec: &ScheduleSpec,
    ) -> impl Future<Output = Result<ScheduleRecord, DurableError>> + Send {
        let spec = spec.clone();
        async move {
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(upsert_schedule_in_tx(conn, &spec))
            })
            .await
        }
    }

    fn cancel_schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<bool, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            self.submit_batch(move |conn, _flags| {
                result_to_outcome(cancel_schedule_in_tx(conn, &schedule_id))
            })
            .await
        }
    }

    fn schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<Option<ScheduleRecord>, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            self.run_read(move |conn| schedule_conn(conn, &schedule_id))
                .await
        }
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        self.run_read(|conn| list_pending_schedules_conn(conn))
            .await
    }

    fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> impl Future<Output = Result<Vec<DueOccurrence>, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            let now = self.inner.clock.now_ms();
            self.submit_barrier(move |conn, ctx| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(map_sqlite_err)?;
                let occurrences = claim_due_s4_in_tx(
                    &tx,
                    &schedule_id,
                    expected_generation,
                    expected_next_run_ms,
                    now,
                )?;
                tx.commit().map_err(map_sqlite_err)?;
                if !occurrences.is_empty() {
                    ctx.maybe_crash(CrashPoint::AfterS4ClaimBeforeExecute);
                }
                Ok(occurrences)
            })
            .await
        }
    }

    fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> impl Future<Output = Result<AdmitDueReport, DurableError>> + Send {
        let known = known_handlers.cloned();
        async move {
            let now = self.inner.clock.now_ms();
            self.submit_barrier(move |conn, ctx| {
                admit_due_msg5_on_conn(
                    conn,
                    known.as_ref(),
                    now,
                    || ctx.maybe_crash(CrashPoint::BeforeScheduleAdmitCommit),
                    || ctx.maybe_crash(CrashPoint::AfterScheduleAdmitCommit),
                )
            })
            .await
        }
    }

    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        self.run_read(|conn| durable_diagnostics_conn(conn)).await
    }
}

#[cfg(test)]
mod tests {
    use relega_storage::{CheckpointState, FactSpec, ManualClock, OutboxSpec, TurnCommitKind};
    use tempfile::tempdir;
    use tokio::task::JoinSet;

    use super::*;

    fn req_for(addr: &str, receipt: &str, cap: usize) -> AdmitRequest {
        AdmitRequest {
            address: addr.to_owned(),
            receipt_key: receipt.to_owned(),
            codec: String::from("json"),
            payload: format!("payload:{receipt}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: cap,
        }
    }

    #[tokio::test]
    async fn concurrent_group_commit_coalesces_batches_and_isolates_savepoint_failures() {
        let dir = tempdir().expect("tempdir");
        let db = dir.path().join("group_commit.db");
        let host = AsyncSqliteDurableHost::open_with_clock_and_config(
            &db,
            ManualClock::new(1_000),
            GroupCommitConfig::new()
                .with_max_batch(32)
                .with_linger(Duration::from_millis(2))
                .with_read_pool_size(4),
        )
        .expect("open async host");

        // Pre-fill one address to capacity=1 so concurrent admits hit InboxFull alongside valid ops.
        let full_addr = "actor:full";
        host.admit(&req_for(full_addr, "rk:full:1", 1))
            .await
            .expect("seed full");

        let mut set = JoinSet::new();
        for idx in 0..24_usize {
            let h = host.clone();
            set.spawn(async move {
                if idx % 6 == 0 {
                    // Must fail with InboxFull without rolling back sibling ops in the same SQLite batch.
                    let err = h
                        .admit(&req_for(full_addr, &format!("rk:full:overflow:{idx}"), 1))
                        .await
                        .expect_err("expected InboxFull");
                    assert_eq!(err, DurableError::InboxFull);
                    None
                } else {
                    let addr = format!("actor:{idx}");
                    let out = h
                        .admit(&req_for(&addr, &format!("rk:{idx}"), 8))
                        .await
                        .expect("admit ok");
                    assert!(matches!(out, AdmitOutcome::Accepted { seq: 1, .. }));
                    Some(addr)
                }
            });
        }

        let mut accepted = Vec::new();
        while let Some(res) = set.join_next().await {
            if let Some(addr) = res.expect("join") {
                accepted.push(addr);
            }
        }
        assert_eq!(accepted.len(), 20);
        // Group commit must have coalesced multiple concurrent admits into fewer transactions.
        assert!(
            host.committed_batches() < host.committed_ops(),
            "expected batching: batches={} ops={}",
            host.committed_batches(),
            host.committed_ops()
        );

        // Concurrent reads on the WAL read pool immediately observe every committed row.
        let mut readers = JoinSet::new();
        for addr in accepted {
            let h = host.clone();
            readers.spawn(async move {
                let head = h.peek_head(&addr).await.expect("peek");
                assert!(head.is_some(), "missing committed head for {addr}");
            });
        }
        while let Some(res) = readers.join_next().await {
            res.expect("reader join");
        }
    }

    #[tokio::test]
    async fn claim_next_effect_persists_unknown_promotion_inside_group_commit_batch() {
        let dir = tempdir().expect("tempdir");
        let db = dir.path().join("unknown_effect.db");
        let host = AsyncSqliteDurableHost::open_with_clock_and_config(
            &db,
            ManualClock::new(2_000),
            GroupCommitConfig::new().with_linger(Duration::from_millis(2)),
        )
        .expect("open");

        host.claim_owner("a:1", "w1", 1).await.expect("claim");
        host.admit(&req_for("a:1", "rk:1", 8)).await.expect("admit");
        host.complete_turn(TurnCommit {
            address: String::from("a:1"),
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
                    stream_id: String::from("es:a:1"),
                    schema_version: 1,
                    payload: b"f1".to_vec(),
                }],
                effects: vec![OutboxSpec {
                    target: String::from("stripe"),
                    payload: b"charge".to_vec(),
                    idempotent: false,
                }],
            },
            receipt_ttl: None,
        })
        .await
        .expect("commit");

        // First claim moves effect to Claimed.
        let claimed = host
            .claim_next_effect("a:1", "w1", 1)
            .await
            .expect("first claim")
            .expect("record");
        assert_eq!(claimed.status, EffectStatus::Claimed);

        // Second claim (after crash/failover) must promote non-idempotent Claimed -> Unknown
        // AND commit that status transition even though it returns Err(BlockedByUnknown).
        let err = host
            .claim_next_effect("a:1", "w1", 1)
            .await
            .expect_err("must block on unknown");
        assert_eq!(err, DurableError::BlockedByUnknown(claimed.id.clone()));

        let outbox = host.outbox_for("a:1").await.expect("outbox");
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].status, EffectStatus::Unknown);
    }

    #[tokio::test]
    async fn verify_and_promote_checkpoint_supports_non_static_closure_on_async_host() {
        let dir = tempdir().expect("tempdir");
        let db = dir.path().join("cp.db");
        let host = AsyncSqliteDurableHost::open_with_clock_and_config(
            &db,
            ManualClock::new(3_000),
            GroupCommitConfig::default(),
        )
        .expect("open");

        host.claim_owner("a:1", "w1", 1).await.expect("claim");
        host.admit(&req_for("a:1", "rk:1", 8)).await.expect("admit");
        host.complete_turn(TurnCommit {
            address: String::from("a:1"),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"snap".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: String::from("es:a:1"),
                    schema_version: 1,
                    payload: b"ev1".to_vec(),
                }],
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .await
        .expect("commit");

        let staged = host
            .install_staging_checkpoint("es:a:1", 1, 1, b"valid-snap".to_vec())
            .await
            .expect("stage");

        // Borrow local stack state inside the verifier closure (non-'static!).
        let expected_prefix = String::from("valid-");
        let promoted = host
            .verify_and_promote_checkpoint("es:a:1", staged.generation, |_ver, bytes| {
                if bytes.starts_with(expected_prefix.as_bytes()) {
                    Ok(())
                } else {
                    Err(String::from("bad snapshot"))
                }
            })
            .await
            .expect("promote");
        assert_eq!(promoted.state, CheckpointState::Active);
    }

    #[test]
    fn async_sqlite_lazy_futures_perform_zero_mutations_until_polled() {
        let host = AsyncSqliteDurableHost::open_in_memory_with_clock_and_config(
            ManualClock::new(1_000),
            GroupCommitConfig::default(),
        )
        .expect("open");
        let req = req_for("a:1", "rk:lazy", 4);
        drop(DurableHost::claim_owner(&host, "a:1", "w1", 1));
        drop(DurableHost::admit(&host, &req));
        assert_eq!(host.committed_ops(), 0);
    }
}
