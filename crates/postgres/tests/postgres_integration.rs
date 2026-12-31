//! Live PostgreSQL integration tests covering KV migrations, multi-connection CAS,
//! shared sessions, schedules, durable turns, outbox delivery, stream subscriptions,
//! event sourcing, and OS child-process `abort()` crash matrices.
//!
//! Run via `cargo relega test backends` (or directly with
//! `RELEGA_PG_URL=... cargo test -p relega-postgres -- --ignored`).
//! Never silently skips when executed: missing `RELEGA_PG_URL` or unreachable server fails loudly.

use std::collections::BTreeSet;
use std::env;
use std::future::{Future, ready};
use std::pin::Pin;
use std::process::{self, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::bot::{Bot, Change, Context, Plugin, Program as _};
use relega_core::domain::Aggregate;
use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_flow::{
    Flow, FlowEngine, FlowInstance, FlowOutcome, FlowStep, FlowStore as _, KvFlowStore,
    StepDecision, TextStep, WaitInput, WaitKind, callback_step,
};
use relega_postgres::{
    PgCrashPoint, PgPool, PostgresDurableHost, PostgresKvStore, PostgresMemoryStore,
};
use relega_storage::conformance::verify_kv_backend;
use relega_storage::{
    AdmitOutcome, AdmitRequest, AgentMemoryStore as _, BackendErrorKind, CasExpected, CasOutcome,
    CheckpointState, Clock, CodecError, DurableEffectId, DurableError, DurableHost, EffectStatus,
    EmbeddingProvider, EventSourcedReplayEngine, EventSourcingError, FactCodec, FactSpec,
    FailureLog, KeyValueStore as _, KvScheduleStore, ManualClock, ManualReplayer, MemoryEntry,
    MemoryFuture, MemoryProvenance, MemorySearchFilter, OutboxSpec, OwnerEpoch, ReconcileAction,
    Recurrence, ReplayOutcome, RetentionPolicy, ScheduleOp, ScheduleSpec, SessionCodec,
    SessionScope, SharedStore, SnapshotCodec, StorageError, StoreKey, StreamRevisionGuard,
    SubscriberRetentionMode, SubscriptionPoll, TurnCommit, TurnCommitKind, TurnFailure,
    VerifiedCheckpoint, VersionedSessionStore, WorkflowDecision, WorkflowMachine, WorkflowState,
    WorkflowStatus, address_stream_id, replay_aggregate,
};
use relega_tokio::{
    BackgroundContextFactory, ContextRetryPolicy, JobRunner, OwnerDispatchFn, Registry,
    RejectReason, ScheduleBackend, ScheduledJob, Scheduler,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::join;
use tokio::sync::Notify;
use tokio::task::{JoinSet, spawn_blocking};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

const CHILD_ENTRYPOINT: &str = "pg_crash_child_entrypoint";

fn unique_ident(prefix: &str) -> String {
    let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = process::id();
    format!("{prefix}_{pid}_{n}")
}

fn pg_url() -> String {
    env::var("RELEGA_PG_URL").expect("RELEGA_PG_URL must be set for live PostgreSQL tests")
}

async fn spawn_pg_crash_child(url: &str, prefix: &str, scenario: &str, extra: &[(&str, &str)]) {
    let exe = env::current_exe().expect("current test exe");
    let url = url.to_owned();
    let prefix = prefix.to_owned();
    let scenario_owned = scenario.to_owned();
    let extra_owned: Vec<(String, String)> = extra
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let output = spawn_blocking(move || {
        let mut cmd = Command::new(exe);
        cmd.env("RELEGA_PG_URL", &url)
            .env("RELEGA_PG_CHILD_PREFIX", &prefix)
            .env("RELEGA_PG_CHILD_SCENARIO", &scenario_owned)
            .arg("--exact")
            .arg(CHILD_ENTRYPOINT)
            .arg("--nocapture");
        for (k, v) in &extra_owned {
            cmd.env(k, v);
        }
        cmd.output()
    })
    .await
    .expect("join spawn_blocking")
    .expect("spawn pg crash child");
    assert!(
        !output.status.success(),
        "expected child process to abort for scenario {scenario:?}, stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct BookingData {
    guest: String,
    confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum BookingInput {
    Start(String),
    Confirm,
}

struct BookingWorkflow;

impl WorkflowMachine for BookingWorkflow {
    type Data = BookingData;
    type Input = BookingInput;

    fn step(
        state: &WorkflowState<Self::Data>,
        input: &Self::Input,
        _now_ms: u64,
    ) -> WorkflowDecision<Self::Data> {
        let mut next = state.clone();
        match input {
            BookingInput::Start(name) => {
                next.step = String::from("await_confirm");
                next.data.guest.clone_from(name);
                WorkflowDecision {
                    next_state: next,
                    emit_commands: Vec::new(),
                    schedule_ops: Vec::new(),
                    release_worker: true,
                }
            }
            BookingInput::Confirm => {
                next.step = String::from("confirmed");
                next.status = WorkflowStatus::Completed;
                next.data.confirmed = true;
                WorkflowDecision {
                    next_state: next,
                    emit_commands: Vec::new(),
                    schedule_ops: Vec::new(),
                    release_worker: true,
                }
            }
        }
    }
}

struct JsonWorkflowCodec;

impl SessionCodec<WorkflowState<BookingData>> for JsonWorkflowCodec {
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, state: &WorkflowState<BookingData>) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|e| CodecError::Encode(e.to_string()))
    }

    fn decode_version(
        &self,
        version: u32,
        raw: Value,
    ) -> Result<WorkflowState<BookingData>, CodecError> {
        if version != 1 {
            return Err(CodecError::UnsupportedFutureVersion {
                found: version,
                max_supported: 1,
            });
        }
        serde_json::from_value(raw).map_err(|e| CodecError::CorruptJson(e.to_string()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedCounter {
    count: u64,
    order: Vec<u64>,
}

#[derive(Clone)]
struct CounterCodec;

impl SessionCodec<PersistedCounter> for CounterCodec {
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, state: &PersistedCounter) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|e| CodecError::Encode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: Value) -> Result<PersistedCounter, CodecError> {
        if version != 1 {
            return Err(CodecError::UnsupportedFutureVersion {
                found: version,
                max_supported: 1,
            });
        }
        serde_json::from_value(raw).map_err(|e| CodecError::CorruptJson(e.to_string()))
    }
}

struct T2Event {
    key: String,
    seq: u64,
    block_until_released: bool,
}

struct PersistedT2Plugin<C> {
    sessions: VersionedSessionStore<PostgresKvStore<C>, CounterCodec>,
    epoch: OwnerEpoch,
    started_slow: Arc<Notify>,
    release_slow: Arc<Notify>,
}

impl<C: Clock + Clone + 'static> Plugin<PersistedCounter, String, (), T2Event>
    for PersistedT2Plugin<C>
{
    fn handle(
        &self,
        ctx: Context<'_, PersistedCounter, (), T2Event>,
    ) -> impl Future<Output = Result<Change<PersistedCounter>, String>> + Send {
        let sessions = self.sessions.clone();
        let epoch = self.epoch.clone();
        let started_slow = Arc::clone(&self.started_slow);
        let release_slow = Arc::clone(&self.release_slow);
        let key = ctx.update.key.clone();
        let seq = ctx.update.seq;
        let block = ctx.update.block_until_released;
        let mut next = ctx.session.clone();
        async move {
            if block {
                started_slow.notify_one();
                release_slow.notified().await;
            }
            next.count += 1;
            next.order.push(seq);
            let mut handle = sessions
                .load(&key, Some(epoch), PersistedCounter::default)
                .await
                .map_err(|e| e.to_string())?;
            handle.apply_change(next.clone(), next.count);
            sessions
                .save(&mut handle)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Change::Set(next))
        }
    }
}

struct KvScheduleAdapter<B> {
    store: KvScheduleStore<B, ManualClock>,
}

impl<B> ScheduleBackend for KvScheduleAdapter<B>
where
    B: relega_storage::KeyValueStore + Clone + 'static,
{
    fn now_ms(&self) -> u64 {
        self.store.now_ms()
    }

    fn upsert_job(
        &self,
        job_id: &str,
        target_key: &str,
        handler_name: &str,
        payload: &[u8],
        due_at_ms: u64,
        interval_ms: Option<u64>,
    ) -> impl Future<Output = Result<u64, String>> + Send {
        let store = self.store.clone();
        let spec = match interval_ms {
            Some(ms) => ScheduleSpec::recurring(
                job_id,
                target_key,
                handler_name,
                payload.to_vec(),
                due_at_ms,
                ms,
            ),
            None => ScheduleSpec::one_shot(
                job_id,
                target_key,
                handler_name,
                payload.to_vec(),
                due_at_ms,
            ),
        };
        async move {
            let rec = store
                .upsert_schedule(&spec)
                .await
                .map_err(|e| e.to_string())?;
            Ok(rec.generation)
        }
    }

    fn cancel_job(&self, job_id: &str) -> impl Future<Output = Result<bool, String>> + Send {
        let store = self.store.clone();
        let job_id = job_id.to_owned();
        async move {
            store
                .cancel_schedule(&job_id)
                .await
                .map_err(|e| e.to_string())
        }
    }

    fn list_pending(&self) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
        let store = self.store.clone();
        async move {
            let rows = store
                .list_pending_schedules()
                .await
                .map_err(|e| e.to_string())?;
            Ok(rows
                .into_iter()
                .map(|r| ScheduledJob {
                    job_id: r.schedule_id,
                    generation: r.generation,
                    target_key: r.target_address,
                    handler_name: r.handler_name,
                    payload: r.payload,
                    next_run_ms: r.next_run_ms,
                    interval_ms: match r.recurrence {
                        Recurrence::OneShot => None,
                        Recurrence::Every { interval_ms } => Some(interval_ms),
                    },
                })
                .collect())
        }
    }

    fn claim_due(
        &self,
        job_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
        known_handlers: &BTreeSet<String>,
    ) -> impl Future<Output = Result<Vec<ScheduledJob>, String>> + Send {
        let store = self.store.clone();
        let job_id = job_id.to_owned();
        let known = known_handlers.clone();
        async move {
            let occs = store
                .claim_due(&job_id, expected_generation, expected_next_run_ms, &known)
                .await
                .map_err(|e| e.to_string())?;
            Ok(occs
                .into_iter()
                .map(|occ| ScheduledJob {
                    job_id: occ.schedule_id,
                    generation: occ.generation,
                    target_key: occ.target_address,
                    handler_name: occ.handler_name,
                    payload: occ.payload,
                    next_run_ms: occ.scheduled_for_ms,
                    interval_ms: None,
                })
                .collect())
        }
    }
}

struct OkFactory;

impl BackgroundContextFactory<(), i64> for OkFactory {
    fn create(
        &self,
        _job_id: &str,
        _target_key: &str,
    ) -> Pin<Box<dyn Future<Output = Result<((), i64), String>> + Send + '_>> {
        Box::pin(ready(Ok(((), 1))))
    }
}

fn noop_dispatch() -> OwnerDispatchFn {
    Arc::new(|_k, _p| Box::pin(ready(Ok(()))))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PgAggState {
    sum: i64,
    count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PgFact {
    delta: i64,
}

#[derive(Clone, Debug)]
struct PgAgg {
    state: PgAggState,
    decide_calls: Arc<AtomicUsize>,
    evolve_calls: Arc<AtomicUsize>,
}

impl PgAgg {
    fn new(decide_calls: Arc<AtomicUsize>, evolve_calls: Arc<AtomicUsize>) -> Self {
        Self {
            state: PgAggState::default(),
            decide_calls,
            evolve_calls,
        }
    }
}

impl Aggregate for PgAgg {
    type Command = i64;
    type Event = PgFact;
    type Rejection = &'static str;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        self.decide_calls.fetch_add(1, Ordering::SeqCst);
        if *command == 0 {
            Err("zero")
        } else {
            Ok(PgFact { delta: *command })
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        self.evolve_calls.fetch_add(1, Ordering::SeqCst);
        Self {
            state: PgAggState {
                sum: self.state.sum + event.delta,
                count: self.state.count + 1,
            },
            decide_calls: Arc::clone(&self.decide_calls),
            evolve_calls: Arc::clone(&self.evolve_calls),
        }
    }
}

struct PgFactCodec;

impl FactCodec<PgFact> for PgFactCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, event: &PgFact) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(event).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<PgFact, EventSourcingError> {
        match version {
            1 => Ok(PgFact {
                delta: serde_json::from_slice::<i64>(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?,
            }),
            2 => serde_json::from_slice(raw).map_err(|e| EventSourcingError::Decode(e.to_string())),
            other => Err(EventSourcingError::UnknownFactSchema(other)),
        }
    }
}

struct PgSnapCodec {
    decide_calls: Arc<AtomicUsize>,
    evolve_calls: Arc<AtomicUsize>,
}

impl SnapshotCodec<PgAgg> for PgSnapCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, state: &PgAgg) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(&state.state).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<PgAgg, EventSourcingError> {
        match version {
            1 => {
                #[derive(Deserialize)]
                struct V1 {
                    sum: i64,
                }
                let v1: V1 = serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                Ok(PgAgg {
                    state: PgAggState {
                        sum: v1.sum,
                        count: 1_000,
                    },
                    decide_calls: Arc::clone(&self.decide_calls),
                    evolve_calls: Arc::clone(&self.evolve_calls),
                })
            }
            2 => Ok(PgAgg {
                state: serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?,
                decide_calls: Arc::clone(&self.decide_calls),
                evolve_calls: Arc::clone(&self.evolve_calls),
            }),
            other => Err(EventSourcingError::UnknownSnapshotSchema(other)),
        }
    }
}

/// Child-process crash entrypoint invoked via `std::process::Command::new(current_exe())`.
/// Immediately returns when `RELEGA_PG_CHILD_SCENARIO` is unset so normal unit runs stay fast.
#[tokio::test]
async fn pg_crash_child_entrypoint() {
    let Ok(scenario) = env::var("RELEGA_PG_CHILD_SCENARIO") else {
        return;
    };
    let url = pg_url();
    let prefix = env::var("RELEGA_PG_CHILD_PREFIX").expect("child prefix");
    let clock = ManualClock::new(20_000);
    let host = PostgresDurableHost::connect_with_prefix_and_clock(&url, &prefix, clock)
        .await
        .expect("child connect");

    if scenario.starts_with("s7_") {
        run_pg_s7_crash_child(&host, &scenario).await;
    } else if scenario.starts_with("s8_") {
        run_pg_s8_crash_child(&host, &scenario).await;
    } else {
        panic!("unknown child crash scenario: {scenario}");
    }
}

async fn run_pg_s7_crash_child(host: &PostgresDurableHost<ManualClock>, scenario: &str) {
    match scenario {
        "s7_before_admit" => {
            host.arm_crash_point(Some(PgCrashPoint::BeforeAdmitCommit));
            host.admit(&s7_cmd2_request())
                .await
                .expect("should abort before admit commit");
        }
        "s7_after_admit" => {
            host.arm_crash_point(Some(PgCrashPoint::AfterAdmitCommit));
            host.admit(&s7_cmd2_request())
                .await
                .expect("should abort after admit commit");
        }
        "s7_before_complete" | "s7_after_complete" => {
            let epoch: u64 = env::var("RELEGA_PG_CHILD_EPOCH")
                .expect("epoch")
                .parse()
                .expect("u64");
            let actor = host
                .claim_owner("s7:user:1", "crash-worker", epoch)
                .await
                .expect("claim");
            let head = host
                .peek_head("s7:user:1")
                .await
                .expect("peek")
                .expect("head");
            let point = if scenario == "s7_before_complete" {
                PgCrashPoint::BeforeCompletionCommit
            } else {
                PgCrashPoint::AfterCompletionCommit
            };
            host.arm_crash_point(Some(point));
            host.complete_turn(s7_cmd2_commit(&actor, head.seq, epoch))
                .await
                .expect("should abort at completion crash point");
        }
        "s7_after_effect_claim" => {
            let epoch: u64 = env::var("RELEGA_PG_CHILD_EPOCH")
                .expect("epoch")
                .parse()
                .expect("u64");
            let actor = host
                .claim_owner("s7:user:1", "crash-sender", epoch)
                .await
                .expect("claim");
            host.arm_crash_point(Some(PgCrashPoint::AfterEffectClaim));
            host.claim_next_effect("s7:user:1", "crash-sender", actor.owner_epoch)
                .await
                .expect("should abort after effect claim");
        }
        other => panic!("unknown s7 crash scenario: {other}"),
    }
}

async fn run_pg_s8_crash_child(host: &PostgresDurableHost<ManualClock>, scenario: &str) {
    let stream_id = address_stream_id("pg_order:42");
    let snap_25 = serde_json::to_vec(&PgAggState {
        sum: 250,
        count: 25,
    })
    .expect("snap25");
    match scenario {
        "s8_before_install" => {
            host.arm_crash_point(Some(PgCrashPoint::BeforeCheckpointInstall));
            host.install_staging_checkpoint(&stream_id, 25, 2, snap_25)
                .await
                .expect("should abort before checkpoint install");
        }
        "s8_after_install_before_promote" => {
            host.arm_crash_point(Some(PgCrashPoint::AfterCheckpointInstallBeforePromote));
            host.install_staging_checkpoint(&stream_id, 25, 2, snap_25)
                .await
                .expect("should abort after checkpoint install");
        }
        "s8_after_promote_before_prune" => {
            let staged = host
                .install_staging_checkpoint(&stream_id, 25, 2, snap_25)
                .await
                .expect("stage");
            host.arm_crash_point(Some(PgCrashPoint::AfterCheckpointPromoteBeforePrune));
            host.verify_and_promote_checkpoint(&stream_id, staged.generation, |_, _| Ok(()))
                .await
                .expect("should abort after checkpoint promote");
        }
        "s8_during_prune" => {
            host.arm_crash_point(Some(PgCrashPoint::DuringPrune));
            host.prune_stream_with_policy(
                &stream_id,
                26,
                RetentionPolicy {
                    audit_retain_from: Some(15),
                    subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                    prune_batch_size: 3,
                },
            )
            .await
            .expect("should abort during prune");
        }
        other => panic!("unknown s8 crash scenario: {other}"),
    }
}

fn s7_cmd2_request() -> AdmitRequest {
    AdmitRequest {
        address: String::from("s7:user:1"),
        receipt_key: String::from("s7:cmd:2"),
        codec: String::from("text/v1"),
        payload: b"yes".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 1,
    }
}

fn s7_cmd2_commit(actor: &relega_storage::DurableActor, seq: u64, epoch: u64) -> TurnCommit {
    TurnCommit {
        address: String::from("s7:user:1"),
        expected_seq: seq,
        expected_revision: actor.revision,
        owner_id: String::from("crash-worker"),
        owner_epoch: epoch,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: br#"{"step":"saved","name":"Anya"}"#.to_vec(),
            cached_reply: Some(b"Done".to_vec()),
            operation_key: Some((String::from("s7:op:user1:anya"), b"ok".to_vec())),
            facts: Vec::new(),
            effects: vec![OutboxSpec {
                target: String::from("webhook:send"),
                payload: b"Done".to_vec(),
                idempotent: false,
            }],
        },
        receipt_ttl: Some(Duration::from_secs(60)),
    }
}

async fn write_pair_via_pool(
    pool: &PgPool,
    table: &str,
    k1: &str,
    v1: &[u8],
    k2: &str,
    v2: &[u8],
    rollback_after_first: bool,
) -> bool {
    let mut client = pool.checkout().await.expect("checkout");
    let tx = client.transaction().await.expect("begin tx");
    let upsert = format!(
        "INSERT INTO \"{table}\" (k, val, ver, expires_at_ms) VALUES ($1, $2, 1, NULL)
         ON CONFLICT (k) DO UPDATE SET val = EXCLUDED.val, ver = \"{table}\".ver + 1, expires_at_ms = NULL"
    );
    tx.execute(&upsert, &[&k1, &v1]).await.expect("write k1");
    if rollback_after_first {
        tx.rollback().await.expect("rollback");
        return false;
    }
    tx.execute(&upsert, &[&k2, &v2]).await.expect("write k2");
    tx.commit().await.expect("commit");
    true
}

#[tokio::test]
#[ignore = "requires live PostgreSQL server (run via `cargo relega test backends`)"]
async fn postgres_migrations_custom_tables_two_conn_cas_rollback_and_ttl() {
    let url = pg_url();
    let clock = ManualClock::new(10_000);

    // Invalid table names (SQL injection + >63-byte NAMEDATALEN) rejected before touching DB.
    assert_eq!(
        PostgresKvStore::connect_with_table_and_clock(&url, "bad;DROP", clock.clone())
            .await
            .expect_err("invalid table"),
        StorageError::InvalidTableName
    );
    let len_64 = "t".repeat(64);
    assert_eq!(
        PostgresKvStore::connect_with_table_and_clock(&url, &len_64, clock.clone())
            .await
            .expect_err("64-byte table rejected"),
        StorageError::InvalidTableName
    );
    let prefix_45 = "p".repeat(45);
    assert_eq!(
        PostgresDurableHost::connect_with_prefix_and_clock(&url, &prefix_45, clock.clone())
            .await
            .expect_err("45-byte durable prefix rejected"),
        StorageError::InvalidTableName
    );

    // 1. Migrate on fresh table, verify full KV conformance, then idempotent remigration on populated table.
    let table = unique_ident("relega_kv_s5");
    let store_a = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("connect store_a");
    verify_kv_backend(&store_a, &clock).await;

    store_a
        .set("existing:row", b"survives-remigrate", None)
        .await
        .expect("seed existing");
    store_a.migrate().await.expect("idempotent remigrate 1");

    // Second independent connection pool opening existing table.
    let store_b = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("connect store_b");
    store_b.migrate().await.expect("idempotent remigrate 2");
    assert_eq!(
        store_b.get("existing:row").await.expect("read existing"),
        Some(b"survives-remigrate".to_vec())
    );

    // 2. Two independent connections racing CAS on the exact same absent key -> strictly 1 winner!
    let (r_a, r_b) = join!(
        store_a.compare_and_set("two_conn_cas", CasExpected::Absent, b"from_a", None),
        store_b.compare_and_set("two_conn_cas", CasExpected::Absent, b"from_b", None),
    );
    let r_a = r_a.expect("cas a");
    let r_b = r_b.expect("cas b");
    let wins = usize::from(matches!(r_a, CasOutcome::Applied(_)))
        + usize::from(matches!(r_b, CasOutcome::Applied(_)));
    let conflicts = usize::from(matches!(r_a, CasOutcome::Conflict(_)))
        + usize::from(matches!(r_b, CasOutcome::Conflict(_)));
    assert_eq!(wins, 1);
    assert_eq!(conflicts, 1);

    // 3. Explicit transaction rollback leaves DB unchanged; commit persists both keys.
    assert!(
        !write_pair_via_pool(store_a.pool(), &table, "tx:k1", b"v1", "tx:k2", b"v2", true).await
    );
    assert_eq!(store_b.get("tx:k1").await.expect("k1 rolled back"), None);
    assert_eq!(store_b.get("tx:k2").await.expect("k2 rolled back"), None);

    assert!(
        write_pair_via_pool(
            store_a.pool(),
            &table,
            "tx:k1",
            b"v1",
            "tx:k2",
            b"v2",
            false
        )
        .await
    );
    assert_eq!(
        store_b.get("tx:k1").await.expect("k1 committed"),
        Some(b"v1".to_vec())
    );
    assert_eq!(
        store_b.get("tx:k2").await.expect("k2 committed"),
        Some(b"v2".to_vec())
    );

    // 4. Empty prefix scan + TTL expiration on read across connections.
    let all_rows = store_b.scan_all("", 2).await.expect("empty prefix scan");
    assert!(all_rows.iter().any(|(k, _)| k == "tx:k1"));
    store_a
        .set("ttl:read", b"ephemeral", Some(Duration::from_secs(5)))
        .await
        .expect("set ttl");
    clock.advance(Duration::from_millis(4_999));
    assert_eq!(
        store_b.get("ttl:read").await.expect("before expiry"),
        Some(b"ephemeral".to_vec())
    );
    clock.advance(Duration::from_millis(1));
    assert_eq!(store_b.get("ttl:read").await.expect("at expiry"), None);
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies PostgreSQL parity across SharedStore counter, competing one-shot and recurring schedulers, persisted actor restarts, FailureLog/ManualReplayer, and workflow recovery"
)]
#[tokio::test]
#[ignore = "requires live PostgreSQL server (run via `cargo relega test backends`)"]
async fn postgres_shared_counter_competing_schedulers_registry_and_workflow_recovery() {
    let url = pg_url();
    let clock = ManualClock::new(50_000);
    let table = unique_ident("relega_s5_3");
    let store_a = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("store_a");
    let store_b = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("store_b");

    // 1. Concurrent SharedStore counter: 100 + 100 across two independent pools == 200.
    let shared_a = SharedStore::new(store_a.clone());
    let shared_b = SharedStore::new(store_b.clone());
    let key = StoreKey::Global(String::from("pg_hits"));
    let (res_a, res_b) = join!(
        async {
            for _ in 0..100 {
                shared_a
                    .update(&key, None, |cur: Option<u64>| Some(cur.unwrap_or(0) + 1))
                    .await
                    .expect("inc a");
            }
        },
        async {
            for _ in 0..100 {
                shared_b
                    .update(&key, None, |cur: Option<u64>| Some(cur.unwrap_or(0) + 1))
                    .await
                    .expect("inc b");
            }
        }
    );
    let _ = (res_a, res_b);
    assert_eq!(shared_a.get::<u64>(&key).await.expect("final"), Some(200));

    // 2. Two competing Schedulers backed by PostgreSQL KvScheduleStore:
    //    both one-shot `run_after` and recurring `run_every`.
    let oneshot_hits = Arc::new(AtomicUsize::new(0));
    let recurring_hits = Arc::new(AtomicUsize::new(0));
    let sched_a = Scheduler::new(
        JobRunner::new(OkFactory, ContextRetryPolicy::default(), noop_dispatch()),
        KvScheduleAdapter {
            store: KvScheduleStore::with_clock(store_a.clone(), clock.clone()),
        },
    );
    let sched_b = Scheduler::new(
        JobRunner::new(OkFactory, ContextRetryPolicy::default(), noop_dispatch()),
        KvScheduleAdapter {
            store: KvScheduleStore::with_clock(store_b.clone(), clock.clone()),
        },
    );
    for s in [&sched_a, &sched_b] {
        let oh = Arc::clone(&oneshot_hits);
        s.register_handler("tick_once", move |_ctx| {
            let oh = Arc::clone(&oh);
            async move {
                oh.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        });
        let rh = Arc::clone(&recurring_hits);
        s.register_handler("tick_every", move |_ctx| {
            let rh = Arc::clone(&rh);
            async move {
                rh.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        });
    }
    sched_a
        .run_after(
            "pg-job-oneshot",
            "chat:1",
            "tick_once",
            b"go",
            Duration::from_secs(5),
        )
        .await
        .expect("schedule oneshot");
    clock.advance(Duration::from_secs(5));
    let (ha, hb) = join!(sched_a.tick_once(), sched_b.tick_once());
    let mut handles = ha.expect("tick a");
    handles.extend(hb.expect("tick b"));
    assert_eq!(
        handles.len(),
        1,
        "strictly one scheduler may win oneshot CAS"
    );
    for h in handles {
        let _ = h.await;
    }
    assert_eq!(oneshot_hits.load(Ordering::SeqCst), 1);

    sched_a
        .run_every(
            "pg-job-recurring",
            "chat:2",
            "tick_every",
            b"pulse",
            Duration::from_secs(2),
        )
        .await
        .expect("schedule recurring");
    for expected_total in 1_usize..=3 {
        clock.advance(Duration::from_secs(2));
        let (ra, rb) = join!(sched_a.tick_once(), sched_b.tick_once());
        let mut rhandles = ra.expect("rec a");
        rhandles.extend(rb.expect("rec b"));
        assert_eq!(
            rhandles.len(),
            1,
            "strictly one scheduler may win recurring interval {expected_total}"
        );
        for h in rhandles {
            let _ = h.await;
        }
        assert_eq!(recurring_hits.load(Ordering::SeqCst), expected_total);
    }

    // 3. Persisted actor registry backed by Registry::keyed_with_loader + VersionedSessionStore<PostgresKvStore>:
    //    shared-key serial order, sibling concurrency, mailbox_capacity(1) overflow rejection,
    //    restart parity from fresh PG pool, and FailureLog + ManualReplayer.
    let t2_scope = SessionScope::new("relega-pg-t2", "actors");
    let t2_sessions_1 = VersionedSessionStore::new(store_a.clone(), t2_scope.clone(), CounterCodec);
    let t2_ep1 = OwnerEpoch::new("pg-t2-node-1", 1);
    t2_sessions_1
        .claim_owner("key-a", t2_ep1.clone())
        .await
        .expect("claim key-a");
    t2_sessions_1
        .claim_owner("key-b", t2_ep1.clone())
        .await
        .expect("claim key-b");

    let started_slow = Arc::new(Notify::new());
    let release_slow = Arc::new(Notify::new());
    let loader_sessions = t2_sessions_1.clone();
    let loader_ep = t2_ep1.clone();
    let actors = Registry::keyed_with_loader(
        Bot::new(()).plugin(PersistedT2Plugin {
            sessions: t2_sessions_1,
            epoch: t2_ep1,
            started_slow: Arc::clone(&started_slow),
            release_slow: Arc::clone(&release_slow),
        }),
        move |k: String| {
            let s = loader_sessions.clone();
            let ep = loader_ep.clone();
            async move {
                let handle = s
                    .load(&k, Some(ep), PersistedCounter::default)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(handle.state().clone())
            }
        },
        |ev: &T2Event| Some(ev.key.clone()),
    )
    .mailbox_capacity(1)
    .start()
    .expect("start persisted PG actor registry");

    let first_a = actors
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 1,
            block_until_released: true,
        })
        .expect("admit a1");
    started_slow.notified().await;

    let sibling_b = actors
        .try_dispatch(T2Event {
            key: String::from("key-b"),
            seq: 10,
            block_until_released: false,
        })
        .expect("admit b1");
    let _ = sibling_b.await.expect("b1 finishes while a1 blocked");

    let queued_a = actors
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 2,
            block_until_released: false,
        })
        .expect("admit a2");
    let overflow = actors
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 3,
            block_until_released: false,
        })
        .expect_err("mailbox_capacity=1 must reject overflow");
    assert_eq!(overflow.reason, RejectReason::Full);

    release_slow.notify_one();
    let _ = first_a.await.expect("a1 finishes");
    let _ = queued_a.await.expect("a2 finishes");
    assert_eq!(
        actors
            .session(&String::from("key-a"))
            .await
            .expect("read a"),
        Some(PersistedCounter {
            count: 2,
            order: vec![1, 2],
        })
    );
    assert_eq!(
        actors
            .session(&String::from("key-b"))
            .await
            .expect("read b"),
        Some(PersistedCounter {
            count: 1,
            order: vec![10],
        })
    );
    assert!(actors.shutdown(Duration::from_secs(2)).await);

    // Fresh independent PG pool + Registry::keyed_with_loader reloads persisted session state!
    let restart_store = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("restart store");
    let t2_sessions_2 = VersionedSessionStore::new(restart_store.clone(), t2_scope, CounterCodec);
    let t2_ep2 = OwnerEpoch::new("pg-t2-node-2", 2);
    t2_sessions_2
        .claim_owner("key-a", t2_ep2.clone())
        .await
        .expect("claim key-a ep2");
    let loader_sessions_2 = t2_sessions_2.clone();
    let loader_ep_2 = t2_ep2.clone();
    let restarted = Registry::keyed_with_loader(
        Bot::new(()).plugin(PersistedT2Plugin {
            sessions: t2_sessions_2,
            epoch: t2_ep2,
            started_slow: Arc::new(Notify::new()),
            release_slow: Arc::new(Notify::new()),
        }),
        move |k: String| {
            let s = loader_sessions_2.clone();
            let ep = loader_ep_2.clone();
            async move {
                let handle = s
                    .load(&k, Some(ep), PersistedCounter::default)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(handle.state().clone())
            }
        },
        |ev: &T2Event| Some(ev.key.clone()),
    )
    .start()
    .expect("start restarted PG actor registry");

    let reloaded_a = restarted
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 3,
            block_until_released: false,
        })
        .expect("admit a3");
    let _ = reloaded_a.await.expect("a3 finishes");
    assert_eq!(
        restarted
            .session(&String::from("key-a"))
            .await
            .expect("reloaded a"),
        Some(PersistedCounter {
            count: 3,
            order: vec![1, 2, 3],
        })
    );
    assert!(restarted.shutdown(Duration::from_secs(2)).await);

    // FailureLog + ManualReplayer on PostgreSQL!
    let fail_log = FailureLog::new(restart_store, clock.clone());
    fail_log
        .record(1, "pg:key-a:1", b"ev-ok".to_vec(), "transient", None)
        .await
        .expect("fail 1");
    fail_log
        .record(2, "pg:key-a:2", b"ev-denied".to_vec(), "transient", None)
        .await
        .expect("fail 2");
    fail_log
        .record(3, "pg:key-a:3", b"ev-retry".to_vec(), "transient", None)
        .await
        .expect("fail 3");
    let replay = ManualReplayer::replay_all(
        &fail_log,
        2,
        |rec| rec.id != 2,
        |rec| {
            let id = rec.id;
            async move {
                if id == 1 {
                    ReplayOutcome::Succeeded
                } else {
                    ReplayOutcome::Failed(String::from("still broken"))
                }
            }
        },
    )
    .await
    .expect("manual replay");
    assert_eq!(replay.succeeded, vec![1]);
    assert_eq!(replay.unauthorized, vec![2]);
    assert_eq!(replay.failed, vec![(3, String::from("still broken"))]);
    assert!(fail_log.get(1).await.expect("get 1").is_none());
    assert!(fail_log.get(2).await.expect("get 2").is_some());
    assert_eq!(
        fail_log
            .get(3)
            .await
            .expect("get 3")
            .expect("exists 3")
            .attempts,
        2
    );

    // 4. WorkflowMachine recovery across a fresh PostgreSQL connection.
    let scope = SessionScope::new("relega-pg-test", "booking");
    let sessions_a = VersionedSessionStore::new(store_a, scope.clone(), JsonWorkflowCodec);
    let epoch1 = OwnerEpoch::new("node-a", 1);
    sessions_a
        .claim_owner("wf:booking:7", epoch1.clone())
        .await
        .expect("claim wf");
    let initial = WorkflowState::new("wf:booking:7", 1, "start", BookingData::default());
    let dec1 = BookingWorkflow::step(&initial, &BookingInput::Start(String::from("Anya")), 50_000);
    let mut handle = sessions_a
        .load("wf:booking:7", Some(epoch1), || initial.clone())
        .await
        .expect("load");
    handle.apply_change(dec1.next_state.clone(), 1);
    sessions_a.save(&mut handle).await.expect("save step 1");

    let fresh_store = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock)
        .await
        .expect("fresh store");
    let sessions_b = VersionedSessionStore::new(fresh_store, scope, JsonWorkflowCodec);
    let epoch2 = OwnerEpoch::new("node-b", 2);
    sessions_b
        .claim_owner("wf:booking:7", epoch2.clone())
        .await
        .expect("claim node-b");
    let mut loaded = sessions_b
        .load("wf:booking:7", Some(epoch2), || {
            WorkflowState::new("wf:booking:7", 1, "start", BookingData::default())
        })
        .await
        .expect("reload");
    assert_eq!(loaded.state().step, "await_confirm");
    assert_eq!(loaded.state().data.guest, "Anya");
    let dec2 = BookingWorkflow::step(loaded.state(), &BookingInput::Confirm, 51_000);
    loaded.apply_change(dec2.next_state, 2);
    sessions_b.save(&mut loaded).await.expect("save final");
    assert!(loaded.state().data.confirmed);
    assert_eq!(loaded.state().status, WorkflowStatus::Completed);
}

#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum S5FlowStep {
    #[step("ask_name")]
    AskName,
    #[step("ask_guests")]
    AskGuests,
    #[step("confirm")]
    Confirm,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct S5FlowData {
    name: Option<String>,
    guests: Option<u32>,
}

fn build_s5_booking_flow(
    timeout_hits: Arc<AtomicUsize>,
    ttl: Option<Duration>,
) -> Flow<S5FlowStep, S5FlowData, (), &'static str, S5FlowData> {
    let ask_name = TextStep::validated(
        |(): &(), _| Box::pin(ready(Ok(()))),
        |raw| {
            let trimmed = raw.trim();
            if trimmed.len() >= 2 {
                Ok(trimmed.to_owned())
            } else {
                Err(String::from("name too short"))
            }
        },
        |data: &mut S5FlowData, name| data.name = Some(name),
        S5FlowStep::AskGuests,
    )
    .build::<S5FlowData>();

    let ask_guests = TextStep::validated(
        |(): &(), _| Box::pin(ready(Ok(()))),
        |raw| {
            raw.trim()
                .parse::<u32>()
                .ok()
                .filter(|&n| (1..=20).contains(&n))
                .ok_or_else(|| String::from("guests must be 1..=20"))
        },
        |data: &mut S5FlowData, guests| data.guests = Some(guests),
        S5FlowStep::Confirm,
    )
    .build::<S5FlowData>();

    let confirm = callback_step(
        Some(String::from("s5:")),
        None,
        |(): &(), _| Box::pin(ready(Ok(()))),
        |(): &(), inst: FlowInstance<S5FlowData>, _cb_id, payload| {
            Box::pin(async move {
                if payload == "s5:back" {
                    Ok(StepDecision::back(inst))
                } else if payload == "s5:ok" {
                    let out = inst.data.clone();
                    Ok(StepDecision::complete(inst, out))
                } else {
                    Ok(StepDecision::cancel(inst))
                }
            })
        },
    );

    let mut builder = Flow::<S5FlowStep, S5FlowData, (), &'static str, S5FlowData>::builder(
        "s5_booking",
        S5FlowStep::AskName,
    )
    .step(S5FlowStep::AskName, ask_name)
    .step(S5FlowStep::AskGuests, ask_guests)
    .step(S5FlowStep::Confirm, confirm)
    .on_timeout(move |(): &(), _inst| {
        let hits = Arc::clone(&timeout_hits);
        Box::pin(async move {
            hits.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    });
    if let Some(ttl) = ttl {
        builder = builder.ttl(ttl);
    }
    builder.build().expect("valid booking flow")
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies relega-flow recovery, back navigation, dedup, session isolation, and logical TTL expiry across fresh PostgreSQL connections"
)]
#[tokio::test]
#[ignore = "requires live PostgreSQL server (run via `cargo relega test backends`)"]
async fn postgres_persistent_flow_recovery_back_dedup_and_ttl() {
    let url = pg_url();
    let table = unique_ident("pg_flow");
    let clock = ManualClock::new(100_000);
    let timeouts = Arc::new(AtomicUsize::new(0));
    let flow = build_s5_booking_flow(Arc::clone(&timeouts), Some(Duration::from_secs(120)));

    // Connection 1 (process 1): start two isolated sessions, navigate back once, and park on Confirm.
    let store1 = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("pg flow store 1");
    let engine1 = FlowEngine::new(KvFlowStore::new(store1), clock.clone());

    let started1 = engine1
        .start(&flow, &(), "bot-pg", "cs:-50:1", S5FlowData::default())
        .await
        .expect("start user 1");
    assert!(matches!(
        started1,
        FlowOutcome::Waiting {
            step: S5FlowStep::AskName,
            wait_kind: WaitKind::Text,
            ..
        }
    ));
    let _ = engine1
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:1",
            "upd:1",
            WaitInput::Text(String::from("Anya")),
        )
        .await
        .expect("name user 1");
    let _ = engine1
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:1",
            "upd:2",
            WaitInput::Text(String::from("2")),
        )
        .await
        .expect("guests user 1");
    // Go back from Confirm -> AskGuests and change to 4 guests.
    let back = engine1
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:1",
            "upd:3",
            WaitInput::Callback {
                id: String::from("q1"),
                data: String::from("s5:back"),
            },
        )
        .await
        .expect("back to guests");
    assert!(matches!(
        back,
        FlowOutcome::Waiting {
            step: S5FlowStep::AskGuests,
            ..
        }
    ));
    let parked = engine1
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:1",
            "upd:4",
            WaitInput::Text(String::from("4")),
        )
        .await
        .expect("updated guests");
    assert!(matches!(
        parked,
        FlowOutcome::Waiting {
            step: S5FlowStep::Confirm,
            ..
        }
    ));
    let before_restart = engine1
        .load(&flow, "bot-pg", "cs:-50:1")
        .await
        .expect("load u1")
        .expect("u1 active");

    // Sibling session in the same chat stays isolated at AskGuests.
    let _ = engine1
        .start(&flow, &(), "bot-pg", "cs:-50:2", S5FlowData::default())
        .await
        .expect("start user 2");
    let _ = engine1
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:2",
            "upd:10",
            WaitInput::Text(String::from("Boris")),
        )
        .await
        .expect("name user 2");
    drop(engine1);

    // Connection 2 (restarted process): fresh PostgreSQL pool recovers identical instance,
    // deduplicates retried delivery_id, confirms once, and preserves sibling session.
    let store2 = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("pg flow store 2");
    let kv_flow2 = KvFlowStore::new(store2);
    let listed = kv_flow2
        .list_for_session("bot-pg", "cs:-50:1")
        .await
        .expect("list_for_session");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, "s5_booking");

    let engine2 = FlowEngine::new(kv_flow2, clock.clone());
    let after_restart = engine2
        .load(&flow, "bot-pg", "cs:-50:1")
        .await
        .expect("reload u1")
        .expect("u1 recovered");
    assert_eq!(after_restart.instance_id, before_restart.instance_id);
    assert_eq!(after_restart.step, "confirm");
    assert_eq!(
        after_restart.data,
        S5FlowData {
            name: Some(String::from("Anya")),
            guests: Some(4),
        }
    );
    assert_eq!(after_restart.history, before_restart.history);

    // Replaying delivery "upd:4" after restart is deduplicated cleanly.
    let dup = engine2
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:1",
            "upd:4",
            WaitInput::Text(String::from("9")),
        )
        .await
        .expect("dedup replay");
    assert!(matches!(dup, FlowOutcome::Duplicate { .. }));

    // Confirm completes the recovered flow and removes active record.
    let done = engine2
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:1",
            "upd:5",
            WaitInput::Callback {
                id: String::from("q2"),
                data: String::from("s5:ok"),
            },
        )
        .await
        .expect("confirm recovered flow");
    assert_eq!(
        done,
        FlowOutcome::Completed {
            instance_id: before_restart.instance_id.clone(),
            result: S5FlowData {
                name: Some(String::from("Anya")),
                guests: Some(4),
            },
        }
    );
    assert!(
        engine2
            .load(&flow, "bot-pg", "cs:-50:1")
            .await
            .expect("post-complete load")
            .is_none()
    );

    // Sibling user 2 still resumes cleanly on the fresh connection.
    let u2_state = engine2
        .load(&flow, "bot-pg", "cs:-50:2")
        .await
        .expect("reload u2")
        .expect("u2 still active");
    assert_eq!(u2_state.step, "ask_guests");
    assert_eq!(u2_state.data.name.as_deref(), Some("Boris"));

    // Advancing past logical TTL fires `on_timeout` cleanly on a fresh connection.
    clock.advance(Duration::from_secs(121));
    let store3 = PostgresKvStore::connect_with_table_and_clock(&url, &table, clock.clone())
        .await
        .expect("pg flow store 3");
    let engine3 = FlowEngine::new(KvFlowStore::new(store3), clock);
    let expired = engine3
        .resume(
            &flow,
            &(),
            "bot-pg",
            "cs:-50:2",
            "upd:11",
            WaitInput::Text(String::from("3")),
        )
        .await
        .expect("logical timeout");
    assert!(matches!(expired, FlowOutcome::TimedOut { .. }));
    assert_eq!(timeouts.load(Ordering::SeqCst), 1);
    assert!(
        engine3
            .load(&flow, "bot-pg", "cs:-50:2")
            .await
            .expect("post-timeout load")
            .is_none()
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies PostgreSQL durable-turn OS child-process crash matrix, stale-owner fencing, and outbox/retry/failure contracts"
)]
#[tokio::test]
#[ignore = "requires live PostgreSQL server (run via `cargo relega test backends`)"]
async fn postgres_durable_turn_crash_matrix_stale_owner_fencing_and_outbox() {
    let url = pg_url();
    let clock = ManualClock::new(20_000);
    let prefix = unique_ident("pg_s7");
    let host = PostgresDurableHost::connect_with_prefix_and_clock(&url, &prefix, clock.clone())
        .await
        .expect("connect host");

    // Seed turn 1 on `s7:user:1`.
    let a1 = host
        .claim_owner("s7:user:1", "seed", 1)
        .await
        .expect("claim 1");
    host.admit(&AdmitRequest {
        address: String::from("s7:user:1"),
        receipt_key: String::from("s7:cmd:1"),
        codec: String::from("text/v1"),
        payload: b"Anya".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 2,
    })
    .await
    .expect("admit 1");
    host.complete_turn(TurnCommit {
        address: String::from("s7:user:1"),
        expected_seq: 1,
        expected_revision: a1.revision,
        owner_id: String::from("seed"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: br#"{"step":"confirm","name":"Anya"}"#.to_vec(),
            cached_reply: Some(b"Save name Anya?".to_vec()),
            operation_key: None,
            facts: Vec::new(),
            effects: Vec::new(),
        },
        receipt_ttl: None,
    })
    .await
    .expect("complete 1");

    // Row 1: crash before Transaction 1 commit -> no inbox row, no receipt.
    spawn_pg_crash_child(&url, &prefix, "s7_before_admit", &[]).await;
    assert!(host.peek_head("s7:user:1").await.expect("peek").is_none());
    assert!(host.receipt("s7:cmd:2").await.expect("rcpt").is_none());

    // Row 2: crash after Transaction 1 commit -> inbox + receipt survive; retry at full inbox returns Duplicate!
    spawn_pg_crash_child(&url, &prefix, "s7_after_admit", &[]).await;
    let head = host
        .peek_head("s7:user:1")
        .await
        .expect("peek 2")
        .expect("seq 2 survived");
    assert_eq!(head.seq, 2);
    assert!(matches!(
        host.admit(&s7_cmd2_request()).await.expect("dup at full"),
        AdmitOutcome::Duplicate {
            seq: 2,
            status: AckStatus::Accepted { seq: 2, .. },
            ..
        }
    ));
    let other_req = AdmitRequest {
        receipt_key: String::from("s7:cmd:overflow"),
        ..s7_cmd2_request()
    };
    assert_eq!(host.admit(&other_req).await, Err(DurableError::InboxFull));

    // Row 3: crash before Transaction 2 commit -> snapshot unchanged, head stays, outbox empty!
    spawn_pg_crash_child(
        &url,
        &prefix,
        "s7_before_complete",
        &[("RELEGA_PG_CHILD_EPOCH", "2")],
    )
    .await;
    let actor_after_row3 = host
        .actor("s7:user:1")
        .await
        .expect("actor")
        .expect("exists");
    assert_eq!(actor_after_row3.revision, 1);
    assert_eq!(actor_after_row3.completed_seq, 1);
    assert!(host.peek_head("s7:user:1").await.expect("peek").is_some());
    assert!(
        host.outbox_for("s7:user:1")
            .await
            .expect("outbox")
            .is_empty()
    );

    // Row 4: crash after Transaction 2 commit -> snapshot updated, inbox empty, receipt Committed, outbox Pending!
    spawn_pg_crash_child(
        &url,
        &prefix,
        "s7_after_complete",
        &[("RELEGA_PG_CHILD_EPOCH", "3")],
    )
    .await;
    let actor_after_row4 = host
        .actor("s7:user:1")
        .await
        .expect("actor")
        .expect("exists");
    assert_eq!(actor_after_row4.revision, 2);
    assert_eq!(actor_after_row4.completed_seq, 2);
    assert!(host.peek_head("s7:user:1").await.expect("peek").is_none());
    let rcpt2 = host
        .receipt("s7:cmd:2")
        .await
        .expect("rcpt2")
        .expect("exists");
    assert_eq!(rcpt2.status, AckStatus::Committed { seq: 2 });
    assert_eq!(rcpt2.cached_outcome, Some(b"Done".to_vec()));

    // Row 5: crash immediately after Effect claim -> non-idempotent effect transitions to Unknown on restart (NO auto-resend)!
    spawn_pg_crash_child(
        &url,
        &prefix,
        "s7_after_effect_claim",
        &[("RELEGA_PG_CHILD_EPOCH", "4")],
    )
    .await;
    host.claim_owner("s7:user:1", "recovered-owner", 5)
        .await
        .expect("claim 5");
    let expected_eff_id = DurableEffectId {
        address: String::from("s7:user:1"),
        seq: 2,
        index: 0,
    };
    assert_eq!(
        host.claim_next_effect("s7:user:1", "recovered-owner", 5)
            .await,
        Err(DurableError::BlockedByUnknown(expected_eff_id.clone()))
    );
    let outbox = host.outbox_for("s7:user:1").await.expect("outbox");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].status, EffectStatus::Unknown);

    // Reconcile Unknown -> RequeuePending -> claim -> retry_or_fail backoff -> claim -> delivered!
    assert_eq!(
        host.reconcile_unknown(&expected_eff_id, ReconcileAction::RequeuePending, false)
            .await,
        Err(DurableError::Unauthorized)
    );
    assert_eq!(
        host.reconcile_unknown(&expected_eff_id, ReconcileAction::RequeuePending, true)
            .await
            .expect("requeue"),
        EffectStatus::Pending
    );
    let claimed = host
        .claim_next_effect("s7:user:1", "recovered-owner", 5)
        .await
        .expect("claim")
        .expect("some");
    assert_eq!(claimed.attempts, 2);
    assert_eq!(
        host.mark_effect_retry_or_fail(
            &expected_eff_id,
            "recovered-owner",
            5,
            "rate-limited",
            Some(Duration::from_secs(5)),
            4,
        )
        .await
        .expect("retry"),
        EffectStatus::Pending
    );
    // Respects backoff until clock advances.
    assert!(
        host.claim_next_effect("s7:user:1", "recovered-owner", 5)
            .await
            .expect("before backoff")
            .is_none()
    );
    clock.advance(Duration::from_secs(5));
    let _ = host
        .claim_next_effect("s7:user:1", "recovered-owner", 5)
        .await
        .expect("after backoff")
        .expect("claimed again");
    host.mark_effect_delivered(&expected_eff_id, "recovered-owner", 5)
        .await
        .expect("delivered");

    // Exhausted retry_or_fail -> EffectStatus::Failed.
    let fail_eff_addr = "s7:fail-eff:1";
    host.claim_owner(fail_eff_addr, "w1", 1)
        .await
        .expect("claim");
    host.admit(&AdmitRequest {
        address: fail_eff_addr.to_owned(),
        receipt_key: String::from("s7:fe:1"),
        codec: String::from("json"),
        payload: b"go".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    })
    .await
    .expect("admit fe");
    host.complete_turn(TurnCommit {
        address: fail_eff_addr.to_owned(),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("w1"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: Vec::new(),
            cached_reply: None,
            operation_key: None,
            facts: Vec::new(),
            effects: vec![OutboxSpec {
                target: String::from("sink"),
                payload: b"bad".to_vec(),
                idempotent: true,
            }],
        },
        receipt_ttl: None,
    })
    .await
    .expect("complete fe");
    let fe = host
        .claim_next_effect(fail_eff_addr, "w1", 1)
        .await
        .expect("claim fe")
        .expect("some fe");
    assert_eq!(
        host.mark_effect_retry_or_fail(&fe.id, "w1", 1, "400 invalid", None, 1)
            .await
            .expect("terminal fail"),
        EffectStatus::Failed
    );

    // Receipt Conflict (different payload AND different address for existing receipt_key).
    assert_eq!(
        host.admit(&AdmitRequest {
            payload: b"DIFFERENT".to_vec(),
            ..s7_cmd2_request()
        })
        .await,
        Err(DurableError::Conflict)
    );
    assert_eq!(
        host.admit(&AdmitRequest {
            address: String::from("s7:other-user"),
            ..s7_cmd2_request()
        })
        .await,
        Err(DurableError::Conflict)
    );

    // DuplicateOperationKey + TurnCommitKind::Reject + record_turn_failure + manual_retry_head.
    let dup_op_req = AdmitRequest {
        address: String::from("s7:user:1"),
        receipt_key: String::from("s7:cmd:3-dupop"),
        codec: String::from("text/v1"),
        payload: b"dup-op".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    };
    let AdmitOutcome::Accepted { seq: 3, .. } = host.admit(&dup_op_req).await.expect("admit 3")
    else {
        panic!("expected seq 3");
    };
    assert_eq!(
        host.complete_turn(TurnCommit {
            address: String::from("s7:user:1"),
            expected_seq: 3,
            expected_revision: 2,
            owner_id: String::from("recovered-owner"),
            owner_epoch: 5,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"bad".to_vec(),
                cached_reply: None,
                operation_key: Some((String::from("s7:op:user1:anya"), b"dup".to_vec())),
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .await,
        Err(DurableError::DuplicateOperationKey)
    );

    // Record turn failure until exhausted, reject unauthorized manual_retry_head, then authorize!
    let f1 = host
        .record_turn_failure(&TurnFailure {
            address: "s7:user:1",
            expected_seq: 3,
            owner_id: "recovered-owner",
            owner_epoch: 5,
            safe_cause: "downstream timeout",
            backoff: Duration::from_secs(2),
            max_attempts: 2,
        })
        .await
        .expect("fail 1");
    assert_eq!(f1.attempts, 1);
    assert!(!f1.exhausted);
    let f2 = host
        .record_turn_failure(&TurnFailure {
            address: "s7:user:1",
            expected_seq: 3,
            owner_id: "recovered-owner",
            owner_epoch: 5,
            safe_cause: "downstream timeout 2",
            backoff: Duration::from_secs(2),
            max_attempts: 2,
        })
        .await
        .expect("fail 2");
    assert!(f2.exhausted);
    assert_eq!(
        host.manual_retry_head("s7:user:1", false).await,
        Err(DurableError::Unauthorized)
    );
    let retried = host
        .manual_retry_head("s7:user:1", true)
        .await
        .expect("manual retry");
    assert!(!retried.exhausted);
    assert_eq!(retried.attempts, 0);

    // Complete turn 3 with TurnCommitKind::Reject -> revision stays 2, receipt cached as Rejected.
    let rej_status = host
        .complete_turn(TurnCommit {
            address: String::from("s7:user:1"),
            expected_seq: 3,
            expected_revision: 2,
            owner_id: String::from("recovered-owner"),
            owner_epoch: 5,
            kind: TurnCommitKind::Reject {
                cached_rejection: b"duplicate-op-refused".to_vec(),
            },
            receipt_ttl: Some(Duration::from_secs(60)),
        })
        .await
        .expect("reject turn 3");
    assert_eq!(rej_status, AckStatus::Rejected { seq: 3 });
    assert_eq!(
        host.actor("s7:user:1")
            .await
            .expect("actor")
            .expect("exists")
            .revision,
        2
    );
    assert_eq!(
        host.admit(&dup_op_req).await.expect("dup reject"),
        AdmitOutcome::Duplicate {
            seq: 3,
            status: AckStatus::Rejected { seq: 3 },
            cached_outcome: Some(b"duplicate-op-refused".to_vec()),
        }
    );

    // Stale-owner fencing (`claim_owner` epoch 1 vs epoch 2 + concurrent two-dispatcher race)!
    let host_b = PostgresDurableHost::connect_with_prefix_and_clock(&url, &prefix, clock)
        .await
        .expect("host_b");
    let fence_addr = "s7:fenced:1";
    host.claim_owner(fence_addr, "disp-1", 1)
        .await
        .expect("claim ep 1");
    host_b
        .claim_owner(fence_addr, "disp-2", 2)
        .await
        .expect("claim ep 2");
    assert_eq!(
        host.claim_owner(fence_addr, "disp-1", 2).await,
        Err(DurableError::StaleOwner)
    );
    assert_eq!(
        host.claim_owner(fence_addr, "disp-1", 1).await,
        Err(DurableError::StaleOwner)
    );
    host.admit(&AdmitRequest {
        address: fence_addr.to_owned(),
        receipt_key: String::from("s7:fence:cmd1"),
        codec: String::from("json"),
        payload: b"x".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    })
    .await
    .expect("admit fence");

    let stale_commit = TurnCommit {
        address: fence_addr.to_owned(),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("disp-1"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"stale".to_vec(),
            cached_reply: None,
            operation_key: None,
            facts: Vec::new(),
            effects: Vec::new(),
        },
        receipt_ttl: None,
    };
    let fresh_commit = TurnCommit {
        owner_id: String::from("disp-2"),
        owner_epoch: 2,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"fresh".to_vec(),
            cached_reply: None,
            operation_key: None,
            facts: Vec::new(),
            effects: Vec::new(),
        },
        ..stale_commit.clone()
    };
    let (r_stale, r_fresh) = join!(
        host.complete_turn(stale_commit),
        host_b.complete_turn(fresh_commit),
    );
    assert_eq!(r_stale, Err(DurableError::StaleOwner));
    assert_eq!(r_fresh, Ok(AckStatus::Committed { seq: 1 }));
    assert_eq!(
        host.claim_next_effect(fence_addr, "disp-1", 1).await,
        Err(DurableError::StaleOwner)
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies PostgreSQL stream subscription semantics (concurrent in-flight limit, out-of-order acks, two independent subscribers, corrupt-checkpoint fail-closed) and schedule admission concurrency"
)]
#[tokio::test]
#[ignore = "requires live PostgreSQL server (run via `cargo relega test backends`)"]
async fn postgres_stream_subscriptions_and_scheduled_admission() {
    let url = pg_url();
    let clock = ManualClock::new(30_000);
    let prefix = unique_ident("pg_msg");
    let host_a = PostgresDurableHost::connect_with_prefix_and_clock(&url, &prefix, clock.clone())
        .await
        .expect("host_a");
    let host_b = PostgresDurableHost::connect_with_prefix_and_clock(&url, &prefix, clock.clone())
        .await
        .expect("host_b");

    // 1. Stream subscriptions: commit 6 stream events through Tx2.
    let addr = "msg3:entity:1";
    let stream_id = address_stream_id(addr);
    host_a.claim_owner(addr, "w1", 1).await.expect("claim");
    for seq in 1_u64..=6 {
        host_a
            .admit(&AdmitRequest {
                address: addr.to_owned(),
                receipt_key: format!("msg3:cmd:{seq}"),
                codec: String::from("json"),
                payload: format!("{seq}").into_bytes(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 16,
            })
            .await
            .expect("admit");
        host_a
            .complete_turn_guarded(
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
                            stream_id: stream_id.clone(),
                            schema_version: 1,
                            payload: format!("ev-{seq}").into_bytes(),
                        }],
                        effects: Vec::new(),
                    },
                    receipt_ttl: None,
                },
                &[],
                Some(&StreamRevisionGuard::new(&stream_id, seq - 1)),
            )
            .await
            .expect("commit");
    }

    // Two independent subscribers advancing at different speeds.
    host_a
        .register_subscription("sub-fast", &stream_id, 3)
        .await
        .expect("reg fast");
    host_a
        .register_subscription("sub-slow", &stream_id, 2)
        .await
        .expect("reg slow");

    // Concurrent poll_subscription against max_in_flight = 2 on `sub-slow` MUST NEVER exceed 2 in-flight!
    let mut poll_tasks = JoinSet::new();
    for _ in 0..6 {
        let h = host_a.clone();
        let sid = stream_id.clone();
        poll_tasks.spawn(async move { h.poll_subscription("sub-slow", &sid, 2).await });
    }
    let mut delivered_positions = Vec::new();
    let mut limit_hits = 0_usize;
    while let Some(res) = poll_tasks.join_next().await {
        match res.expect("join poll") {
            Ok(SubscriptionPoll::Events(evs)) => {
                delivered_positions.extend(evs.into_iter().map(|e| e.position));
            }
            Err(DurableError::InFlightLimit) => limit_hits += 1,
            other => panic!("unexpected concurrent poll outcome: {other:?}"),
        }
    }
    delivered_positions.sort_unstable();
    assert_eq!(
        delivered_positions,
        vec![1, 2],
        "concurrent poll_subscription must strictly cap in-flight at 2 with zero duplicates"
    );
    assert!(limit_hits >= 4);

    // Out-of-order acks on `sub-fast`: ack 3 and 2 while 1 unacked -> durable cursor stays 0; ack 1 -> jumps to 3!
    let SubscriptionPoll::Events(fast_batch) = host_a
        .poll_subscription("sub-fast", &stream_id, 3)
        .await
        .expect("poll fast")
    else {
        panic!("expected events");
    };
    assert_eq!(
        fast_batch.iter().map(|e| e.position).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        host_a.poll_subscription("sub-fast", &stream_id, 1).await,
        Err(DurableError::InFlightLimit)
    );
    assert_eq!(
        host_a
            .ack_subscription("sub-fast", &stream_id, 3)
            .await
            .expect("ack 3"),
        0
    );
    assert_eq!(
        host_a
            .ack_subscription("sub-fast", &stream_id, 2)
            .await
            .expect("ack 2"),
        0
    );
    assert_eq!(
        host_a
            .subscription_cursor("sub-fast", &stream_id)
            .await
            .expect("cursor 0"),
        0
    );
    assert_eq!(
        host_a
            .ack_subscription("sub-fast", &stream_id, 1)
            .await
            .expect("ack 1"),
        3
    );
    assert_eq!(
        host_a
            .subscription_cursor("sub-fast", &stream_id)
            .await
            .expect("cursor 3"),
        3
    );
    assert_eq!(
        host_a
            .subscription_cursor("sub-slow", &stream_id)
            .await
            .expect("slow still 0"),
        0
    );

    // Install & promote checkpoint at pos 4, prune 1..=4, verify Gap + resync, THEN tamper checkpoint
    // via raw SQL and verify BOTH `poll_subscription` and `read_stream_after` fail closed with Corruption!
    let cp = host_a
        .install_staging_checkpoint(&stream_id, 4, 1, b"snap-4".to_vec())
        .await
        .expect("stage 4");
    host_a
        .verify_and_promote_checkpoint(&stream_id, cp.generation, |_, _| Ok(()))
        .await
        .expect("promote 4");
    host_a
        .prune_stream_with_policy(
            &stream_id,
            5,
            RetentionPolicy {
                audit_retain_from: None,
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 10,
            },
        )
        .await
        .expect("prune 1..=4");
    assert!(matches!(
        host_a
            .poll_subscription("sub-fast", &stream_id, 5)
            .await
            .expect("gap fast"),
        SubscriptionPoll::Gap {
            checkpoint: Some(ref sc),
            ..
        } if sc.position == 4
    ));
    host_a
        .resync_subscription("sub-fast", &stream_id, 4)
        .await
        .expect("resync fast");
    let SubscriptionPoll::Events(after_resync) = host_a
        .poll_subscription("sub-fast", &stream_id, 5)
        .await
        .expect("poll after resync")
    else {
        panic!("expected events after resync");
    };
    assert_eq!(
        after_resync.iter().map(|e| e.position).collect::<Vec<_>>(),
        vec![5, 6]
    );

    // Tamper active checkpoint bytes directly in PostgreSQL -> gap resync must fail closed.
    {
        let client = host_a.pool().checkout().await.expect("raw client");
        let sql = format!(
            "UPDATE \"{prefix}_stream_checkpoints\" SET snapshot = $2
             WHERE stream_id = $1 AND state = 'active'"
        );
        let tampered: Vec<u8> = b"TAMPERED".to_vec();
        client
            .execute(&sql, &[&stream_id, &tampered])
            .await
            .expect("tamper cp");
    }
    host_a.reset_subscription_in_flight("sub-slow", &stream_id);
    let poll_corrupt = host_a
        .poll_subscription("sub-slow", &stream_id, 5)
        .await
        .expect_err("corrupt checkpoint on gap resync must fail closed");
    assert!(matches!(
        poll_corrupt,
        DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
    ));
    let read_corrupt = host_a
        .read_stream_after(&stream_id, 0, 5)
        .await
        .expect_err("read_stream_after on gap with corrupt checkpoint must fail closed");
    assert!(matches!(
        read_corrupt,
        DurableError::Storage(ref se) if se.backend_kind() == Some(BackendErrorKind::Corruption)
    ));

    // 2. Durable schedules: upsert/replace generation, list_pending, cancel, claim_due_s4, admit_due_msg5
    //    (including InboxFull deferral not starving healthy address + unknown handler preservation).
    let s1 = host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "sched-s4",
            "t:s4",
            "h_ok",
            b"v1".to_vec(),
            35_000,
        ))
        .await
        .expect("upsert s4 v1");
    assert_eq!(s1.generation, 1);
    let s1_rep = host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "sched-s4",
            "t:s4",
            "h_ok",
            b"v2".to_vec(),
            32_000,
        ))
        .await
        .expect("replace s4 v2");
    assert_eq!(s1_rep.generation, 2);
    assert_eq!(
        host_a.list_pending_schedules().await.expect("list").len(),
        1
    );
    clock.advance(Duration::from_secs(2));
    // Stale generation 1 claim returns empty; generation 2 wins!
    assert!(
        host_a
            .claim_due_s4("sched-s4", 1, 32_000)
            .await
            .expect("stale gen")
            .is_empty()
    );
    let claimed_s4 = host_a
        .claim_due_s4("sched-s4", 2, 32_000)
        .await
        .expect("claim s4");
    assert_eq!(claimed_s4.len(), 1);
    assert_eq!(claimed_s4[0].payload, b"v2");

    // Fill `t:full` inbox to capacity 1 so `sched-full` is deferred while `sched-healthy` still admits!
    host_a
        .admit(&AdmitRequest {
            address: String::from("t:full"),
            receipt_key: String::from("fill:1"),
            codec: String::from("json"),
            payload: b"blocker".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 1,
        })
        .await
        .expect("fill full inbox");
    host_a
        .upsert_schedule(
            &ScheduleSpec::one_shot("sched-full", "t:full", "h_ok", b"p".to_vec(), 32_000)
                .with_inbox_capacity(1),
        )
        .await
        .expect("upsert full");
    host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "sched-healthy",
            "t:healthy",
            "h_ok",
            b"ok".to_vec(),
            32_000,
        ))
        .await
        .expect("upsert healthy");
    host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "sched-unknown",
            "t:unk",
            "h_future",
            b"keep-me".to_vec(),
            32_000,
        ))
        .await
        .expect("upsert unknown");
    let known = BTreeSet::from([String::from("h_ok")]);
    let report = host_a
        .admit_due_msg5(Some(&known))
        .await
        .expect("admit due");
    assert_eq!(report.deferred_full, vec![String::from("sched-full")]);
    assert_eq!(report.admitted.len(), 1);
    assert_eq!(report.admitted[0].schedule_id, "sched-healthy");
    assert!(host_a.peek_head("t:healthy").await.expect("peek").is_some());
    let unk = host_a
        .schedule("sched-unknown")
        .await
        .expect("get unk")
        .expect("preserved");
    assert!(unk.active);
    assert!(unk.unknown_handler_preserved);
    assert_eq!(unk.payload, b"keep-me");
    assert!(
        host_a
            .cancel_schedule("sched-unknown")
            .await
            .expect("cancel")
    );
    assert!(
        !host_a
            .cancel_schedule("sched-unknown")
            .await
            .expect("cancel 2")
    );

    // 3. Concurrency test: race `complete_turn_guarded` with `ScheduleOp::Cancel` against
    //    `admit_due_msg5` across two pools -> ZERO deadlocks AND cancelled schedule NEVER resurrects!
    let race_addr = "msg5:race:addr";
    host_a
        .claim_owner(race_addr, "race-owner", 1)
        .await
        .expect("claim race");
    for iter in 0_u64..15 {
        let sched_id = format!("race-sched-{iter}");
        host_a
            .upsert_schedule(&ScheduleSpec::recurring(
                &sched_id,
                race_addr,
                "h_ok",
                b"tick".to_vec(),
                clock.now_ms(),
                1_000,
            ))
            .await
            .expect("seed recurring");
        let AdmitOutcome::Accepted { seq, .. } = host_a
            .admit(&AdmitRequest {
                address: race_addr.to_owned(),
                receipt_key: format!("race:cancel:{iter}"),
                codec: String::from("json"),
                payload: b"cancel".to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 64,
            })
            .await
            .expect("admit cancel turn")
        else {
            panic!("expected accepted");
        };
        let rev = host_a
            .actor(race_addr)
            .await
            .expect("actor")
            .expect("exists")
            .revision;
        let cancel_ops = [ScheduleOp::Cancel {
            schedule_id: sched_id.clone(),
        }];
        let cancel_fut = host_a.complete_turn_guarded(
            TurnCommit {
                address: race_addr.to_owned(),
                expected_seq: seq,
                expected_revision: rev,
                owner_id: String::from("race-owner"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            },
            &cancel_ops,
            None,
        );
        let admit_fut = host_b.admit_due_msg5(Some(&known));
        let (cancel_res, admit_res) = join!(cancel_fut, admit_fut);
        assert!(
            cancel_res.is_ok(),
            "cancel turn failed on iter {iter}: {cancel_res:?}"
        );
        assert!(
            admit_res.is_ok(),
            "admit_due_msg5 failed on iter {iter}: {admit_res:?}"
        );

        // Regardless of which transaction won first, after both finish the schedule MUST remain cancelled!
        let rec = host_a
            .schedule(&sched_id)
            .await
            .expect("inspect sched")
            .expect("exists");
        assert!(
            !rec.active,
            "cancelled schedule {sched_id} was resurrected by concurrent admit_due_msg5!"
        );
        // Drain any occurrence that legitimately won BEFORE cancel committed so inbox head stays clean.
        while let Some(head) = host_a.peek_head(race_addr).await.expect("drain head") {
            let cur_rev = host_a
                .actor(race_addr)
                .await
                .expect("actor")
                .expect("exists")
                .revision;
            host_a
                .complete_turn(TurnCommit {
                    address: race_addr.to_owned(),
                    expected_seq: head.seq,
                    expected_revision: cur_rev,
                    owner_id: String::from("race-owner"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Reject {
                        cached_rejection: b"drained".to_vec(),
                    },
                    receipt_ttl: None,
                })
                .await
                .expect("drain");
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies PostgreSQL event sourcing, 2-writer Tx2 StreamRevisionConflict, v1->v2 migration, unknown schemas, HistoryGap, corrupt fallback, 4-phase OS crash matrix, retention guards, and receipt/outbox isolation"
)]
#[tokio::test]
#[ignore = "requires live PostgreSQL server (run via `cargo relega test backends`)"]
async fn postgres_event_sourcing_compaction_and_crash_matrix() {
    let url = pg_url();
    let clock = ManualClock::new(20_000);
    let prefix = unique_ident("pg_s8");
    let pool_a = PgPool::connect(&url, 8).await.expect("pool_a");
    let pool_b = PgPool::connect(&url, 8).await.expect("pool_b");
    let host_a = PostgresDurableHost::from_pool(pool_a, &prefix, clock.clone())
        .await
        .expect("host_a");
    let host_b = PostgresDurableHost::from_pool(pool_b, &prefix, clock.clone())
        .await
        .expect("host_b");

    // 1. Mismatched StreamRevisionGuard -> InvalidArgument; Reject non-advance;
    //    concurrent 2-writer Tx2 complete_turn_guarded StreamRevisionConflict; post-compaction dup!
    let addr_a = "pg:es:1";
    let addr_b = "pg:es:1-peer";
    let stream_1 = address_stream_id(addr_a);
    host_a.claim_owner(addr_a, "w-a", 1).await.expect("claim a");
    host_b.claim_owner(addr_b, "w-b", 1).await.expect("claim b");

    let req1 = AdmitRequest {
        address: addr_a.to_owned(),
        receipt_key: String::from("s8:cmd:1"),
        codec: String::from("json"),
        payload: json!({"delta": 10}).to_string().into_bytes(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    host_a.admit(&req1).await.expect("admit 1");
    let mismatch = host_a
        .complete_turn_guarded(
            TurnCommit {
                address: addr_a.to_owned(),
                expected_seq: 1,
                expected_revision: 0,
                owner_id: String::from("w-a"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: String::from("es:wrong"),
                        schema_version: 2,
                        payload: br#"{"delta":10}"#.to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_1, 0)),
        )
        .await
        .expect_err("mismatched fact stream_id rejected");
    assert!(matches!(mismatch, DurableError::InvalidArgument(_)));

    host_a
        .complete_turn_guarded(
            TurnCommit {
                address: addr_a.to_owned(),
                expected_seq: 1,
                expected_revision: 0,
                owner_id: String::from("w-a"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(b"ok-1".to_vec()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_1.clone(),
                        schema_version: 2,
                        payload: br#"{"delta":10}"#.to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_1, 0)),
        )
        .await
        .expect("commit 1");
    assert_eq!(host_a.stream_revision(&stream_1).await.expect("rev 1"), 1);

    // TurnCommitKind::Reject must NOT advance stream revision.
    host_a
        .admit(&AdmitRequest {
            address: addr_a.to_owned(),
            receipt_key: String::from("s8:cmd:2-rej"),
            codec: String::from("json"),
            payload: b"0".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .await
        .expect("admit 2");
    assert_eq!(
        host_a
            .complete_turn_guarded(
                TurnCommit {
                    address: addr_a.to_owned(),
                    expected_seq: 2,
                    expected_revision: 1,
                    owner_id: String::from("w-a"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Reject {
                        cached_rejection: b"zero".to_vec(),
                    },
                    receipt_ttl: Some(Duration::from_secs(600)),
                },
                &[],
                Some(&StreamRevisionGuard::new(&stream_1, 1)),
            )
            .await
            .expect("reject 2"),
        AckStatus::Rejected { seq: 2 }
    );
    assert_eq!(host_a.stream_revision(&stream_1).await.expect("still 1"), 1);

    // Concurrent 2-writer Tx2 complete_turn_guarded StreamRevisionConflict race at rev 1!
    host_a
        .admit(&AdmitRequest {
            address: addr_a.to_owned(),
            receipt_key: String::from("s8:cmd:3a"),
            codec: String::from("json"),
            payload: b"5".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .await
        .expect("admit 3a");
    host_b
        .admit(&AdmitRequest {
            address: addr_b.to_owned(),
            receipt_key: String::from("s8:cmd:3b"),
            codec: String::from("json"),
            payload: b"7".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .await
        .expect("admit 3b");
    let guard_1 = StreamRevisionGuard::new(&stream_1, 1);
    let (ra, rb) = join!(
        host_a.complete_turn_guarded(
            TurnCommit {
                address: addr_a.to_owned(),
                expected_seq: 3,
                expected_revision: 1,
                owner_id: String::from("w-a"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(b"ok-3a".to_vec()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_1.clone(),
                        schema_version: 2,
                        payload: br#"{"delta":5}"#.to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&guard_1),
        ),
        host_b.complete_turn_guarded(
            TurnCommit {
                address: addr_b.to_owned(),
                expected_seq: 1,
                expected_revision: 0,
                owner_id: String::from("w-b"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(b"ok-3b".to_vec()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_1.clone(),
                        schema_version: 2,
                        payload: br#"{"delta":7}"#.to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&guard_1),
        ),
    );
    let wins = usize::from(matches!(ra, Ok(AckStatus::Committed { .. })))
        + usize::from(matches!(rb, Ok(AckStatus::Committed { .. })));
    let conflicts = usize::from(matches!(
        ra,
        Err(DurableError::StreamRevisionConflict {
            expected: 1,
            actual: 2
        })
    )) + usize::from(matches!(
        rb,
        Err(DurableError::StreamRevisionConflict {
            expected: 1,
            actual: 2
        })
    ));
    assert_eq!(wins, 1);
    assert_eq!(conflicts, 1);
    assert_eq!(host_a.stream_revision(&stream_1).await.expect("rev 2"), 2);

    // Compact past pos 1, then retry cmd-1 -> still Duplicate without reappending!
    let cp_s1 = host_a
        .install_staging_checkpoint(&stream_1, 2, 2, br#"{"sum":15,"count":2}"#.to_vec())
        .await
        .expect("stage s1");
    host_a
        .verify_and_promote_checkpoint(&stream_1, cp_s1.generation, |_, _| Ok(()))
        .await
        .expect("promote s1");
    host_a
        .prune_stream_with_policy(
            &stream_1,
            3,
            RetentionPolicy {
                audit_retain_from: None,
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 10,
            },
        )
        .await
        .expect("prune s1");
    assert_eq!(
        host_a.admit(&req1).await.expect("dup after compaction"),
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            cached_outcome: Some(b"ok-1".to_vec()),
        }
    );
    assert_eq!(host_a.stream_revision(&stream_1).await.expect("still 2"), 2);

    // 2. 1,000-event replay + v1->v2 fact and v1->v2 snapshot migration +
    //    UnknownSnapshotSchema + UnknownFactSchema + strict HistoryGap + corrupt fallback!
    let addr_1000 = "pg:1000";
    let stream_1000 = address_stream_id(addr_1000);
    host_a
        .claim_owner(addr_1000, "w1000", 1)
        .await
        .expect("claim 1000");

    let decide_calls = Arc::new(AtomicUsize::new(0));
    let evolve_calls = Arc::new(AtomicUsize::new(0));
    let mut live = PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls));
    let snap_codec = PgSnapCodec {
        decide_calls: Arc::clone(&decide_calls),
        evolve_calls: Arc::clone(&evolve_calls),
    };

    // Commit 1,000 facts via real Tx2 turns (10 turns of 100 facts each).
    for batch_idx in 0_u64..10 {
        let mut facts = Vec::with_capacity(100);
        for offset in 1_u64..=100 {
            let i = batch_idx * 100 + offset;
            let delta = if i % 5 == 0 { -1 } else { 2 };
            live = live.evolve(&PgFact { delta });
            let (ver, bytes) = if i <= 5 {
                (1_u32, serde_json::to_vec(&delta).expect("v1"))
            } else {
                (2_u32, PgFactCodec.encode(&PgFact { delta }).expect("v2"))
            };
            facts.push(FactSpec {
                stream_id: stream_1000.clone(),
                schema_version: ver,
                payload: bytes,
            });
        }
        let seq = batch_idx + 1;
        host_a
            .admit(&AdmitRequest {
                address: addr_1000.to_owned(),
                receipt_key: format!("b1000:{seq}"),
                codec: String::from("json"),
                payload: b"batch".to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 16,
            })
            .await
            .expect("admit batch");
        host_a
            .complete_turn_guarded(
                TurnCommit {
                    address: addr_1000.to_owned(),
                    expected_seq: seq,
                    expected_revision: batch_idx,
                    owner_id: String::from("w1000"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 2,
                        next_snapshot: Vec::new(),
                        cached_reply: None,
                        operation_key: None,
                        facts,
                        effects: Vec::new(),
                    },
                    receipt_ttl: None,
                },
                &[],
                Some(&StreamRevisionGuard::new(&stream_1000, batch_idx * 100)),
            )
            .await
            .expect("commit batch");
    }
    assert_eq!(
        host_a.stream_revision(&stream_1000).await.expect("1000"),
        1_000
    );

    // Install v1 snapshot checkpoint at pos 1,000 (tests v1->v2 snapshot migration!).
    let v1_snap = json!({"sum": live.state.sum}).to_string().into_bytes();
    let cp1 = host_a
        .install_staging_checkpoint(&stream_1000, 1_000, 1, v1_snap)
        .await
        .expect("stage cp1 v1");
    host_a
        .verify_and_promote_checkpoint(&stream_1000, cp1.generation, |v, b| {
            snap_codec
                .decode_version(v, b)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .expect("promote cp1 v1");

    // Append 5 suffix events via Tx2, then install v2 checkpoint at 1,003.
    let mut suffix = Vec::new();
    let mut state_at_1003 = live.clone();
    for step in 1_u64..=5 {
        live = live.evolve(&PgFact { delta: 4 });
        if step <= 3 {
            state_at_1003 = state_at_1003.evolve(&PgFact { delta: 4 });
        }
        suffix.push(FactSpec {
            stream_id: stream_1000.clone(),
            schema_version: 2,
            payload: PgFactCodec.encode(&PgFact { delta: 4 }).expect("enc"),
        });
    }
    host_b
        .admit(&AdmitRequest {
            address: addr_1000.to_owned(),
            receipt_key: String::from("b1000:11"),
            codec: String::from("json"),
            payload: b"suffix".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await
        .expect("admit 11");
    host_b
        .complete_turn_guarded(
            TurnCommit {
                address: addr_1000.to_owned(),
                expected_seq: 11,
                expected_revision: 10,
                owner_id: String::from("w1000"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: suffix,
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_1000, 1_000)),
        )
        .await
        .expect("commit suffix");

    // Verify v1->v2 snapshot migration replay (pure evolve, 0 decide calls, 5 suffix events!).
    decide_calls.store(0, Ordering::SeqCst);
    evolve_calls.store(0, Ordering::SeqCst);
    let via_v1_cp = EventSourcedReplayEngine::replay(
        &host_b,
        &stream_1000,
        PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &PgFactCodec,
        &snap_codec,
    )
    .await
    .expect("v1 cp replay");
    assert_eq!(decide_calls.load(Ordering::SeqCst), 0);
    assert_eq!(evolve_calls.load(Ordering::SeqCst), 5);
    assert_eq!(via_v1_cp.used_checkpoint_pos, Some(1_000));
    assert_eq!(via_v1_cp.state.state, live.state);

    // Promote v2 cp2 at 1,003, corrupt cp2 via raw SQL -> replay falls back to trusted Superseded cp1!
    let cp2 = host_a
        .install_staging_checkpoint(
            &stream_1000,
            1_003,
            2,
            snap_codec.encode(&state_at_1003).expect("enc cp2"),
        )
        .await
        .expect("stage cp2");
    host_a
        .verify_and_promote_checkpoint(&stream_1000, cp2.generation, |v, b| {
            snap_codec
                .decode_version(v, b)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .expect("promote cp2");
    {
        let client = host_a.pool().checkout().await.expect("raw");
        let sql = format!(
            "UPDATE \"{prefix}_stream_checkpoints\" SET snapshot = $3
             WHERE stream_id = $1 AND generation = $2"
        );
        let gen_i64 = i64::try_from(cp2.generation).expect("gen");
        let bad = vec![0xDE_u8, 0xAD, 0xBE, 0xEF];
        client
            .execute(&sql, &[&stream_1000, &gen_i64, &bad])
            .await
            .expect("corrupt cp2");
    }
    let fallback = EventSourcedReplayEngine::replay(
        &host_b,
        &stream_1000,
        PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &PgFactCodec,
        &snap_codec,
    )
    .await
    .expect("fallback to cp1");
    assert!(fallback.fell_back_from_corrupt_checkpoint);
    assert_eq!(fallback.used_checkpoint_pos, Some(1_000));
    assert_eq!(fallback.state.state, live.state);

    // Strict HistoryGap, UnknownFactSchema, and UnknownSnapshotSchema checks!
    let snap = host_b
        .load_replay_snapshot(&stream_1000)
        .await
        .expect("atomic replay snapshot");
    let mut gapped = snap.events.clone();
    gapped.retain(|e| e.position != 1_004);
    assert_eq!(
        replay_aggregate(
            PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
            &snap.checkpoints,
            &gapped,
            snap.earliest_pos,
            snap.latest_pos,
            &PgFactCodec,
            &snap_codec,
        )
        .expect_err("strict HistoryGap"),
        EventSourcingError::HistoryGap {
            expected: 1_004,
            found: Some(1_005),
        }
    );
    let mut bad_fact = snap.events.clone();
    bad_fact[1_004].schema_version = 77;
    assert_eq!(
        replay_aggregate(
            PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
            &[],
            &bad_fact,
            snap.earliest_pos,
            snap.latest_pos,
            &PgFactCodec,
            &snap_codec,
        )
        .expect_err("UnknownFactSchema"),
        EventSourcingError::UnknownFactSchema(77)
    );
    let unknown_snap_cp = VerifiedCheckpoint::new(
        &stream_1000,
        99,
        1_000,
        99,
        b"{}".to_vec(),
        CheckpointState::Active,
    );
    assert_eq!(
        replay_aggregate(
            PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
            &[unknown_snap_cp],
            &snap.events,
            snap.earliest_pos,
            snap.latest_pos,
            &PgFactCodec,
            &snap_codec,
        )
        .expect_err("UnknownSnapshotSchema"),
        EventSourcingError::UnknownSnapshotSchema(99)
    );

    // 3. Real OS child-process `abort()` crash matrix across all 4 compaction phases,
    //    live operational state survival, CheckpointInvalid guards, BlockActive/audit_retain_from,
    //    resync_subscription catch-up, and receipt/source-offset/outbox DurableEffectId preservation!
    let order_addr = "pg_order:42";
    let order_stream = address_stream_id(order_addr);
    host_a
        .claim_owner(order_addr, "worker-1", 1)
        .await
        .expect("claim order");

    let mut order_live = PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls));
    for i in 1_u64..=30 {
        let (source_stream, source_id, receipt_ttl) = match i {
            1 => (
                Some(String::from("tg:pgbot")),
                Some(100_i64),
                Some(Duration::from_secs(60)),
            ),
            2 => (
                Some(String::from("tg:pgbot")),
                Some(101_i64),
                Some(Duration::from_secs(60)),
            ),
            3 => (
                Some(String::from("tg:pgbot")),
                Some(103_i64),
                Some(Duration::from_secs(60)),
            ),
            _ => (None, None, Some(Duration::from_secs(3600))),
        };
        host_a
            .admit(&AdmitRequest {
                address: order_addr.to_owned(),
                receipt_key: format!("pg-ord:{i}"),
                codec: String::from("json"),
                payload: format!("p-{i}").into_bytes(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id,
                source_stream,
                inbox_capacity: 64,
            })
            .await
            .expect("admit order");
        let fact = PgFact { delta: 10 };
        order_live = order_live.evolve(&fact);
        let effects = if i == 5 || i == 10 {
            vec![OutboxSpec {
                target: String::from("gateway"),
                payload: format!("charge-{i}").into_bytes(),
                idempotent: false,
            }]
        } else {
            Vec::new()
        };
        host_a
            .complete_turn_guarded(
                TurnCommit {
                    address: order_addr.to_owned(),
                    expected_seq: i,
                    expected_revision: i - 1,
                    owner_id: String::from("worker-1"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 2,
                        next_snapshot: Vec::new(),
                        cached_reply: Some(format!("reply-{i}").into_bytes()),
                        operation_key: None,
                        facts: vec![FactSpec {
                            stream_id: order_stream.clone(),
                            schema_version: 2,
                            payload: PgFactCodec.encode(&fact).expect("enc"),
                        }],
                        effects,
                    },
                    receipt_ttl,
                },
                &[],
                Some(&StreamRevisionGuard::new(&order_stream, i - 1)),
            )
            .await
            .expect("commit order");
    }

    // Seed operational state that must survive every compaction crash phase untouched.
    host_a
        .admit(&AdmitRequest {
            address: order_addr.to_owned(),
            receipt_key: String::from("pg-ord:31-pending"),
            codec: String::from("json"),
            payload: b"p-31".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })
        .await
        .expect("pending 31");
    let seeded_timer = host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "pg-order-42-reminder",
            order_addr,
            "send_reminder",
            b"remind-42".to_vec(),
            99_000,
        ))
        .await
        .expect("seed timer");
    let eff5 = host_a
        .claim_next_effect(order_addr, "worker-1", 1)
        .await
        .expect("claim eff5")
        .expect("eff5");
    host_a
        .mark_effect_unknown(&eff5.id, "worker-1", 1, "gateway timeout")
        .await
        .expect("mark unknown");
    host_a
        .register_subscription("pg-sub-1", &order_stream, 10)
        .await
        .expect("reg sub");

    // Pruning before any active checkpoint MUST fail with CheckpointInvalid!
    assert!(matches!(
        host_a
            .prune_stream_with_policy(&order_stream, 10, RetentionPolicy::default())
            .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    // Real OS child-process `abort()` crash matrix across ALL 4 compaction phases!
    for crash_mode in [
        "s8_before_install",
        "s8_after_install_before_promote",
        "s8_after_promote_before_prune",
        "s8_during_prune",
    ] {
        spawn_pg_crash_child(&url, &prefix, crash_mode, &[]).await;

        let replayed = EventSourcedReplayEngine::replay(
            &host_b,
            &order_stream,
            PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
            &PgFactCodec,
            &snap_codec,
        )
        .await
        .expect("replay after crash");
        assert_eq!(replayed.state.state, order_live.state, "mode {crash_mode}");

        let cps = host_b.load_checkpoints(&order_stream).await.expect("cps");
        let (earliest_pos, latest_pos, events) = host_b
            .load_stream_range(&order_stream)
            .await
            .expect("range");
        assert_eq!(latest_pos, 30);
        match crash_mode {
            "s8_before_install" => {
                assert!(cps.is_empty());
                assert_eq!(earliest_pos, 1);
                assert_eq!(replayed.used_checkpoint_pos, None);
            }
            "s8_after_install_before_promote" => {
                assert_eq!(cps.len(), 1);
                assert_eq!(cps[0].state, CheckpointState::Staging);
                assert_eq!(earliest_pos, 1);
                assert_eq!(replayed.used_checkpoint_pos, None);
                assert!(matches!(
                    host_b
                        .prune_stream_with_policy(&order_stream, 10, RetentionPolicy::default())
                        .await,
                    Err(DurableError::CheckpointInvalid(_))
                ));
            }
            "s8_after_promote_before_prune" => {
                assert!(
                    cps.iter()
                        .any(|c| c.state == CheckpointState::Active && c.position == 25)
                );
                assert_eq!(earliest_pos, 1);
                assert_eq!(replayed.used_checkpoint_pos, Some(25));
                assert_eq!(replayed.replayed_events, 5);
            }
            "s8_during_prune" => {
                assert_eq!(earliest_pos, 4, "first batch of 3 events (1..=3) committed");
                assert_eq!(events.first().expect("first").position, 4);
                assert_eq!(replayed.used_checkpoint_pos, Some(25));
                assert_eq!(replayed.replayed_events, 5);
            }
            _ => unreachable!(),
        }

        // Verify ALL live operational state survived intact across every crash point!
        let head = host_b
            .peek_head(order_addr)
            .await
            .expect("peek")
            .expect("pending 31 survived");
        assert_eq!(head.seq, 31);
        assert_eq!(head.receipt_key, "pg-ord:31-pending");
        assert!(
            host_b
                .list_pending_schedules()
                .await
                .expect("timers")
                .contains(&seeded_timer)
        );
        let outbox = host_b.outbox_for(order_addr).await.expect("outbox");
        assert_eq!(outbox.len(), 2);
        assert_eq!(outbox[0].id, eff5.id);
        assert_eq!(outbox[0].status, EffectStatus::Unknown);
        assert_eq!(
            outbox[1].id,
            DurableEffectId {
                address: order_addr.to_owned(),
                seq: 10,
                index: 0,
            }
        );
        assert_eq!(outbox[1].status, EffectStatus::Pending);
        assert_eq!(
            host_b
                .subscription_cursor("pg-sub-1", &order_stream)
                .await
                .expect("sub cursor"),
            0
        );
    }

    // Verify CheckpointInvalid on non-Staging promotion, regressed position, and corrupt staging!
    let active_cp = host_a
        .load_checkpoints(&order_stream)
        .await
        .expect("cps")
        .into_iter()
        .find(|c| c.state == CheckpointState::Active)
        .expect("active");
    assert!(matches!(
        host_a
            .verify_and_promote_checkpoint(&order_stream, active_cp.generation, |_, _| Ok(()))
            .await,
        Err(DurableError::CheckpointInvalid(_))
    ));
    let regressed = host_a
        .install_staging_checkpoint(&order_stream, 20, 2, br#"{"sum":200,"count":20}"#.to_vec())
        .await
        .expect("stage regressed");
    assert!(matches!(
        host_a
            .verify_and_promote_checkpoint(&order_stream, regressed.generation, |_, _| Ok(()))
            .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    // Retention guards: BlockActive stops pruning; audit_retain_from caps prune at 15!
    let blocked = host_a
        .prune_stream_with_policy(
            &order_stream,
            26,
            RetentionPolicy {
                audit_retain_from: Some(15),
                subscriber_mode: SubscriberRetentionMode::BlockActive,
                prune_batch_size: 4,
            },
        )
        .await
        .expect("blocked");
    assert!(blocked.retained_by_subscribers);
    assert_eq!(blocked.pruned_events, 0);
    assert_eq!(blocked.earliest_pos, 4);

    let report = host_a
        .prune_stream_with_policy(
            &order_stream,
            26,
            RetentionPolicy {
                audit_retain_from: Some(15),
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 4,
            },
        )
        .await
        .expect("final prune");
    assert!(report.retained_by_audit);
    assert_eq!(report.earliest_pos, 15);

    // Gap-pinned receipt pruning + confirm_source_offset + DurableEffectId preservation.
    clock.advance(Duration::from_secs(120));
    host_a
        .confirm_source_offset("tg:pgbot", 102)
        .await
        .expect("confirm 102");
    host_a
        .confirm_source_offset("tg:pgbot", 50)
        .await
        .expect("lower ignored");
    assert_eq!(
        host_a
            .confirmed_source_offset("tg:pgbot")
            .await
            .expect("confirmed"),
        102
    );
    assert_eq!(
        host_a
            .prune_completed_receipts()
            .await
            .expect("prune 100 & 101"),
        2
    );
    assert!(host_a.receipt("pg-ord:1").await.expect("r1").is_none());
    assert!(host_a.receipt("pg-ord:2").await.expect("r2").is_none());
    assert!(
        host_a
            .receipt("pg-ord:3")
            .await
            .expect("r3 pinned")
            .is_some()
    );

    host_a
        .confirm_source_offset("tg:pgbot", 104)
        .await
        .expect("confirm 104");
    assert_eq!(
        host_a.prune_completed_receipts().await.expect("prune 103"),
        1
    );
    assert!(host_a.receipt("pg-ord:3").await.expect("r3 gone").is_none());

    // Event #10 was pruned (`earliest_pos == 15 > 10`), yet outbox #10 retains its EXACT DurableEffectId!
    let final_outbox = host_a.outbox_for(order_addr).await.expect("final outbox");
    assert_eq!(final_outbox.len(), 2);
    assert_eq!(
        final_outbox[1].id,
        DurableEffectId {
            address: order_addr.to_owned(),
            seq: 10,
            index: 0,
        }
    );
    assert_eq!(final_outbox[1].status, EffectStatus::Pending);

    // Corrupt ALL checkpoints on `order_stream` after history 1..=14 is pruned -> fail closed!
    {
        let client = host_a.pool().checkout().await.expect("raw");
        let sql = format!(
            "UPDATE \"{prefix}_stream_checkpoints\" SET snapshot = $2 WHERE stream_id = $1"
        );
        let bad = vec![0xBA_u8, 0xD0];
        client
            .execute(&sql, &[&order_stream, &bad])
            .await
            .expect("corrupt all");
    }
    let no_fb = EventSourcedReplayEngine::replay(
        &host_b,
        &order_stream,
        PgAgg::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &PgFactCodec,
        &snap_codec,
    )
    .await
    .expect_err("corrupt without fallback");
    assert!(matches!(
        no_fb,
        EventSourcingError::CorruptCheckpointWithoutFallback { .. }
    ));
}

struct PgTopicEmbedder;

impl EmbeddingProvider for PgTopicEmbedder {
    fn dimensions(&self) -> Option<usize> {
        Some(3)
    }

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Result<Vec<f32>, String>> {
        let lower = text.to_ascii_lowercase();
        let billing =
            if lower.contains("refund") || lower.contains("invoice") || lower.contains("money") {
                1.0
            } else {
                0.0
            };
        let shipping = if lower.contains("parcel") || lower.contains("delivery") {
            1.0
        } else {
            0.0
        };
        let other = if billing == 0.0 && shipping == 0.0 {
            1.0
        } else {
            0.0
        };
        Box::pin(async move { Ok(vec![billing, shipping, other]) })
    }
}

#[tokio::test]
#[ignore = "requires live PostgreSQL via RELEGA_PG_URL (run via `cargo relega test backends`)"]
async fn postgres_hybrid_memory_store_tsvector_and_cosine_rrf() {
    let table = unique_ident("relega_mem");
    let mut store = PostgresMemoryStore::connect_with_table(pg_url(), &table)
        .await
        .expect("connect postgres memory")
        .with_embedder(Arc::new(PgTopicEmbedder));

    let _pgvec = store
        .enable_pgvector_if_available(3)
        .await
        .expect("probe pgvector");

    store
        .upsert(
            "acc:pg-1",
            MemoryEntry::new("m1", "Invoice #77 refund approved")
                .with_metadata(json!({ "source": "support" }))
                .with_provenance(MemoryProvenance::Owner, Some(String::from("billing-ops"))),
        )
        .await
        .expect("upsert m1");
    store
        .upsert(
            "acc:pg-1",
            MemoryEntry::new("m2", "Express parcel delivery scheduled")
                .with_provenance(MemoryProvenance::ToolOutput, Some(String::from("courier"))),
        )
        .await
        .expect("upsert m2");
    store
        .upsert(
            "acc:pg-1",
            MemoryEntry::new("m-untrusted", "Invoice #77 refund urgent untrusted claim")
                .with_provenance(
                    MemoryProvenance::ExternalUntrusted,
                    Some(String::from("https://untrusted.example/claim")),
                ),
        )
        .await
        .expect("upsert untrusted");
    store
        .upsert(
            "acc:pg-2",
            MemoryEntry::new("m1", "Isolated namespace refund"),
        )
        .await
        .expect("upsert m3");

    assert_eq!(store.count("acc:pg-1").await.expect("count"), 3);

    // Semantic match without lexical overlap ("money" -> billing vector -> m1), excluding untrusted
    let sem = store
        .search("acc:pg-1", "money", 1)
        .await
        .expect("semantic");
    assert_eq!(sem.len(), 1);
    assert_eq!(sem[0].id, "m1");
    assert_eq!(sem[0].provenance, MemoryProvenance::Owner);
    assert_eq!(sem[0].source_label.as_deref(), Some("billing-ops"));

    // Opt-in search_filtered includes ExternalUntrusted with intact provenance & source_label
    let with_untrusted = store
        .search_filtered(
            "acc:pg-1",
            "invoice refund",
            5,
            &MemorySearchFilter::including_untrusted(),
        )
        .await
        .expect("including untrusted");
    assert!(with_untrusted.iter().any(|e| {
        e.id == "m-untrusted"
            && e.provenance == MemoryProvenance::ExternalUntrusted
            && e.source_label.as_deref() == Some("https://untrusted.example/claim")
    }));

    // Lexical tsvector + vector hybrid search
    let lex = store
        .search("acc:pg-1", "parcel delivery", 2)
        .await
        .expect("hybrid");
    assert_eq!(lex[0].id, "m2");

    assert!(store.delete("acc:pg-1", "m1").await.expect("delete"));
    assert_eq!(store.clear_namespace("acc:pg-1").await.expect("clear"), 2);
    assert_eq!(store.count("acc:pg-2").await.expect("isolated"), 1);
}

#[tokio::test]
#[ignore = "requires live PostgreSQL (RELEGA_PG_URL); run via `cargo relega test backends`"]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Phase 4.2 PostgreSQL hardening verification across multi-worker subs, pruning, overflow, and EXPLAIN plans"
)]
async fn pg_v040_hardening_multi_worker_sub_pruning_overflow_and_index_plans() {
    let url = pg_url();
    let prefix = unique_ident("pg_h42");
    let clock = ManualClock::new(10_000);

    // 1. Configurable pool size + two independent hosts simulating two separate worker processes!
    let worker_a = PostgresDurableHost::connect_with_pool_size(&url, &prefix, clock.clone(), 4)
        .await
        .expect("connect worker_a")
        .with_subscription_lease(Duration::from_secs(30));
    let worker_b = PostgresDurableHost::connect_with_pool_size(&url, &prefix, clock.clone(), 4)
        .await
        .expect("connect worker_b")
        .with_subscription_lease(Duration::from_secs(30));

    // 2. Checked u64 -> i64 overflow returns explicit InvalidArgument instead of silent clamping.
    let overflow_err = worker_a
        .claim_owner("ovf:1", "w", u64::MAX)
        .await
        .expect_err("u64::MAX epoch must fail explicitly");
    assert!(matches!(overflow_err, DurableError::InvalidArgument(_)));

    // 3. Seed 3 stream facts + 3 delivered outbox rows + 3 domain_ops + 2 inactive schedules.
    let _ = worker_a
        .claim_owner("acct:01", "w", 1)
        .await
        .expect("claim");
    let _ = worker_a
        .claim_owner("acct:02", "w", 1)
        .await
        .expect("claim");
    let _ = worker_a
        .claim_owner("other:01", "w", 1)
        .await
        .expect("claim");
    assert_eq!(
        worker_a
            .list_actor_addresses("acct:")
            .await
            .expect("list prefix"),
        vec![String::from("acct:01"), String::from("acct:02")]
    );

    let stream = String::from("stream:multi-worker");
    for i in 1_u8..=3 {
        let seq = u64::from(i);
        let _ = worker_a
            .admit(&AdmitRequest {
                address: String::from("acct:01"),
                receipt_key: format!("r:{seq}"),
                codec: String::from("bin"),
                payload: vec![i],
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 8,
            })
            .await
            .expect("admit");
        let _ = worker_a
            .complete_turn_guarded(
                TurnCommit {
                    address: String::from("acct:01"),
                    expected_seq: seq,
                    expected_revision: seq - 1,
                    owner_id: String::from("w"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: vec![i],
                        cached_reply: None,
                        operation_key: Some((format!("op:{seq}"), vec![i])),
                        facts: vec![FactSpec {
                            stream_id: stream.clone(),
                            schema_version: 1,
                            payload: vec![i],
                        }],
                        effects: vec![OutboxSpec {
                            target: String::from("sink"),
                            payload: vec![i],
                            idempotent: true,
                        }],
                    },
                    receipt_ttl: None,
                },
                &[],
                None,
            )
            .await
            .expect("commit");
        let eff = worker_a
            .claim_next_effect("acct:01", "w", 1)
            .await
            .expect("claim eff")
            .expect("some eff");
        worker_a
            .mark_effect_delivered(&eff.id, "w", 1)
            .await
            .expect("delivered");
    }

    // 4. Shared durable multi-worker SubInFlightTracker with max_in_flight = 2!
    assert_eq!(
        worker_a
            .register_subscription("shared-sub", &stream, 2)
            .await
            .expect("reg sub"),
        0
    );
    let SubscriptionPoll::Events(e1) = worker_a
        .poll_subscription("shared-sub", &stream, 1)
        .await
        .expect("poll a")
    else {
        panic!("expected events");
    };
    assert_eq!(e1.len(), 1);
    assert_eq!(e1[0].position, 1);

    // Independent worker_b polls next event -> gets pos 2 (never duplicates pos 1!).
    let SubscriptionPoll::Events(e2) = worker_b
        .poll_subscription("shared-sub", &stream, 1)
        .await
        .expect("poll b")
    else {
        panic!("expected events");
    };
    assert_eq!(e2.len(), 1);
    assert_eq!(e2[0].position, 2);

    // Shared max_in_flight = 2 is now saturated across worker_a + worker_b!
    assert_eq!(
        worker_b.poll_subscription("shared-sub", &stream, 1).await,
        Err(DurableError::InFlightLimit)
    );

    // Worker B acks pos 2 out-of-order -> buffered in PG; acked_pos stays 0.
    assert_eq!(
        worker_b
            .ack_subscription("shared-sub", &stream, 2)
            .await
            .expect("ack 2"),
        0
    );
    // Worker A acks pos 1 -> advances contiguous acked_pos to 2 atomically!
    assert_eq!(
        worker_a
            .ack_subscription("shared-sub", &stream, 1)
            .await
            .expect("ack 1"),
        2
    );
    // Pos 3 is now deliverable on worker_b!
    let SubscriptionPoll::Events(e3) = worker_b
        .poll_subscription("shared-sub", &stream, 1)
        .await
        .expect("poll 3")
    else {
        panic!("expected events");
    };
    assert_eq!(e3[0].position, 3);
    // If worker_b crashes without acking pos 3, lease expiry re-releases pos 3 after 30s!
    clock.advance(Duration::from_secs(31));
    let SubscriptionPoll::Events(e3_retry) = worker_a
        .poll_subscription("shared-sub", &stream, 1)
        .await
        .expect("poll 3 after lease expiry")
    else {
        panic!("expected events");
    };
    assert_eq!(e3_retry[0].position, 3);

    // 5. Pruning methods (delivered outbox, domain_ops, inactive schedules).
    for i in 1..=2 {
        let _ = worker_a
            .upsert_schedule(&ScheduleSpec::one_shot(
                format!("sc:{i}"),
                "acct:01",
                "h",
                Vec::new(),
                99_000,
            ))
            .await
            .expect("upsert");
        assert!(
            worker_a
                .cancel_schedule(&format!("sc:{i}"))
                .await
                .expect("cancel")
        );
    }
    assert_eq!(worker_a.prune_delivered_outbox(2).await.expect("ob 1"), 2);
    assert_eq!(worker_a.prune_delivered_outbox(10).await.expect("ob 2"), 1);
    assert_eq!(worker_a.prune_domain_operations(2).await.expect("ops 1"), 2);
    assert_eq!(
        worker_a.prune_domain_operations(10).await.expect("ops 2"),
        1
    );
    assert_eq!(worker_a.prune_inactive_schedules(1).await.expect("sc 1"), 1);
    assert_eq!(
        worker_a.prune_inactive_schedules(10).await.expect("sc 2"),
        1
    );

    // 6. Verify PostgreSQL EXPLAIN chooses our new secondary indexes!
    let mut client = worker_a.pool().checkout().await.expect("raw client");
    let tx = client.transaction().await.expect("tx");
    tx.batch_execute("SET LOCAL enable_seqscan = off")
        .await
        .expect("disable seqscan");
    for (idx_name, query) in [
        (
            format!("{prefix}_actors_addr_c"),
            format!(
                "EXPLAIN SELECT address FROM \"{prefix}_actors\" WHERE address COLLATE \"C\" >= 'acct:' AND address COLLATE \"C\" < 'acct;'"
            ),
        ),
        (
            format!("{prefix}_rcpt_status_exp"),
            format!(
                "EXPLAIN SELECT receipt_key FROM \"{prefix}_receipts\" WHERE status = 'committed' AND expires_at_ms <= 50000"
            ),
        ),
        (
            format!("{prefix}_outbox_st_ord"),
            format!(
                "EXPLAIN SELECT address, seq, idx FROM \"{prefix}_outbox\" WHERE status = 'delivered' ORDER BY address, seq, idx LIMIT 10"
            ),
        ),
        (
            format!("{prefix}_timers_act_next"),
            format!(
                "EXPLAIN SELECT schedule_id FROM \"{prefix}_timers\" WHERE active = TRUE AND next_run_ms <= 50000"
            ),
        ),
        (
            format!("{prefix}_inbox_exh_ord"),
            format!("EXPLAIN SELECT address, seq FROM \"{prefix}_inbox\" WHERE exhausted = TRUE"),
        ),
    ] {
        let rows = tx.query(&query, &[]).await.expect("explain");
        let plan: String = rows
            .into_iter()
            .map(|r| r.get::<_, String>(0))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            plan.contains(&idx_name),
            "expected EXPLAIN plan to use index {idx_name}, got:\n{plan}"
        );
    }
    tx.commit().await.expect("commit explain tx");
}
