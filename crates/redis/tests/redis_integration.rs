//! Live Redis and Valkey integration tests covering KV conformance, shared sessions,
//! deduplication leases, competing schedulers, persisted actor restarts, workflows, and flows.
//!
//! Run via `cargo relega test backends` (which invokes this suite once against Redis and
//! separately against Valkey with `RELEGA_REDIS_BACKEND_LABEL=valkey`).
//! Never silently skips: missing `RELEGA_REDIS_URL` or unreachable server fails loudly.

use std::collections::BTreeSet;
use std::env;
use std::future::{Future, ready};
use std::pin::Pin;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::bot::{Bot, Change, Context, Plugin, Program as _};
use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy};
use relega_flow::{
    Flow, FlowEngine, FlowInstance, FlowOutcome, FlowStep, FlowStore as _, KvFlowStore,
    StepDecision, TextStep, WaitInput, WaitKind, callback_step,
};
use relega_redis::{RedisConfig, RedisDurableHost, RedisKvStore};
use relega_storage::conformance::{ScanOrder, verify_kv_backend_realtime};
use relega_storage::{
    AdmitOutcome, AdmitRequest, BackendErrorKind, CasExpected, CasOutcome, CheckpointState,
    CodecError, DedupScope, DurableError, DurableHost as _, EffectStatus, FactSpec, FailureLog,
    FailureMode, KeyValueStore as _, KvScheduleStore, ManualClock, ManualReplayer, OperationLedger,
    OutboxSpec, OwnerEpoch, ReconcileAction, Recurrence, ReplayOutcome, ReservationStore,
    ReserveOutcome, RetentionPolicy, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleSpec,
    ScheduledCommandEnvelope, SessionCodec, SessionScope, SharedStore, StoreKey,
    StreamRevisionGuard, SubscriberRetentionMode, SubscriptionPoll, TurnCommit, TurnCommitKind,
    TurnFailure, VersionedSessionStore, WorkflowDecision, WorkflowMachine, WorkflowState,
    WorkflowStatus,
};
use relega_tokio::{
    BackgroundContextFactory, ContextRetryPolicy, JobRunner, OwnerDispatchFn, Registry,
    RejectReason, ScheduleBackend, ScheduledJob, Scheduler,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::time::sleep;
use tokio::{join, spawn};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_prefix(tag: &str) -> String {
    let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = process::id();
    format!("relega_test:{tag}:{pid}:{n}:")
}

fn redis_url() -> String {
    env::var("RELEGA_REDIS_URL").expect("RELEGA_REDIS_URL must be set for live Redis/Valkey tests")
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

struct PersistedT2Plugin {
    sessions: VersionedSessionStore<RedisKvStore, CounterCodec>,
    epoch: OwnerEpoch,
    started_slow: Arc<Notify>,
    release_slow: Arc<Notify>,
}

impl Plugin<PersistedCounter, String, (), T2Event> for PersistedT2Plugin {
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

struct RedisScheduleAdapter {
    store: KvScheduleStore<RedisKvStore, ManualClock>,
}

impl ScheduleBackend for RedisScheduleAdapter {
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

/// Fault-injecting TCP proxy forwarding to the real Redis/Valkey server so disconnect
/// and command-timeout handling are verified deterministically.
struct FaultProxy {
    proxy_url: String,
    drop_next: Arc<AtomicBool>,
    stall_all: Arc<AtomicBool>,
}

impl FaultProxy {
    async fn start(upstream_url: &str) -> Self {
        let stripped = upstream_url
            .strip_prefix("redis://")
            .expect("redis:// url")
            .trim_end_matches('/');
        let upstream_addr = stripped.to_owned();
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fault proxy");
        let port = listener.local_addr().expect("addr").port();
        let drop_next = Arc::new(AtomicBool::new(false));
        let stall_all = Arc::new(AtomicBool::new(false));
        let drop_flag = Arc::clone(&drop_next);
        let stall_flag = Arc::clone(&stall_all);

        let _task = spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let upstream = upstream_addr.clone();
                let drop_f = Arc::clone(&drop_flag);
                let stall_f = Arc::clone(&stall_flag);
                let _conn = spawn(async move {
                    let Ok(mut server) = TcpStream::connect(&upstream).await else {
                        return;
                    };
                    let mut c_buf = [0_u8; 4096];
                    let mut s_buf = [0_u8; 4096];
                    loop {
                        tokio::select! {
                            res = client.read(&mut c_buf) => {
                                match res {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        if drop_f.swap(false, Ordering::SeqCst) {
                                            break;
                                        }
                                        while stall_f.load(Ordering::SeqCst) {
                                            sleep(Duration::from_millis(25)).await;
                                        }
                                        if server.write_all(&c_buf[..n]).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            res = server.read(&mut s_buf) => {
                                match res {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        if client.write_all(&s_buf[..n]).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                });
            }
        });

        Self {
            proxy_url: format!("redis://127.0.0.1:{port}/"),
            drop_next,
            stall_all,
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies native TTL, Duration::MAX TTL, Lua CAS, multi-page glob-escaped SCAN, disconnect, and timeout contracts"
)]
#[tokio::test]
#[ignore = "requires live Redis or Valkey server (run via `cargo relega test backends`)"]
async fn redis_or_valkey_native_ttl_lua_cas_opaque_scan_disconnect_and_timeouts() {
    let url = redis_url();
    let prefix = unique_prefix("s5_2");
    let store = RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
        .await
        .expect("connect redis/valkey");

    // Verify server identity when running explicit Valkey compatibility pass.
    let info = store.server_info().await.expect("INFO server");
    if env::var("RELEGA_REDIS_BACKEND_LABEL").as_deref() == Ok("valkey") {
        assert!(
            info.to_ascii_lowercase().contains("valkey"),
            "expected Valkey server in Valkey run, got INFO:\n{info}"
        );
    }

    // 1. Full KV conformance suite with native server PX TTL, unordered opaque-cursor multi-page SCAN,
    //    and strict page-2 error injection (zero silent skips).
    verify_kv_backend_realtime(
        &store,
        ScanOrder::Unordered,
        Duration::from_millis(160),
        Duration::from_millis(280),
        sleep,
    )
    .await;

    // 2. Duration::MAX TTL in both set() and compare_and_set() stays exact in Lua 5.1 & PX bounds!
    let max_v1 = store
        .set("ttl:max:set", b"long-lived-set", Some(Duration::MAX))
        .await
        .expect("set with Duration::MAX");
    assert_eq!(
        store.get("ttl:max:set").await.expect("read max set"),
        Some(b"long-lived-set".to_vec())
    );
    let max_cas = store
        .compare_and_set(
            "ttl:max:cas",
            CasExpected::Absent,
            b"long-lived-cas",
            Some(Duration::MAX),
        )
        .await
        .expect("cas with Duration::MAX");
    assert!(matches!(max_cas, CasOutcome::Applied(_)));
    let max_cas_upd = store
        .compare_and_set(
            "ttl:max:set",
            CasExpected::Version(max_v1),
            b"updated-max",
            Some(Duration::MAX),
        )
        .await
        .expect("cas update Duration::MAX");
    assert!(matches!(max_cas_upd, CasOutcome::Applied(_)));
    assert_eq!(
        store.get("ttl:max:cas").await.expect("read max cas"),
        Some(b"long-lived-cas".to_vec())
    );

    // 3. Glob metacharacters `[`, `]`, `\`, `*`, `?`, `%`, `_` in prefix MUST match literally!
    let tricky_prefix = r"tricky:[a-z]*?\_%:";
    store
        .set(&format!("{tricky_prefix}hit1"), b"yes1", None)
        .await
        .expect("seed tricky 1");
    store
        .set(&format!("{tricky_prefix}hit2"), b"yes2", None)
        .await
        .expect("seed tricky 2");
    store
        .set("tricky:aXXXX:miss", b"no", None)
        .await
        .expect("seed glob distractor");
    let hits = store
        .scan_all(tricky_prefix, 1)
        .await
        .expect("scan tricky prefix");
    let hit_keys: BTreeSet<String> = hits.into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        hit_keys,
        BTreeSet::from([
            format!("{tricky_prefix}hit1"),
            format!("{tricky_prefix}hit2"),
        ])
    );

    // 4. Multi-page opaque-cursor SCAN + deduplicated scan_all across 160 keys.
    let mp_prefix = "mp_scan:";
    let mut expected_mp = BTreeSet::new();
    for i in 0_usize..160 {
        let k = format!("{mp_prefix}{i:04}");
        store.set(&k, b"v", None).await.expect("seed mp");
        expected_mp.insert(k);
    }
    let mut pages = 0_usize;
    let mut cur: Option<String> = None;
    let mut manual_seen = BTreeSet::new();
    loop {
        let page = store
            .scan(mp_prefix, cur.as_deref(), 5)
            .await
            .expect("mp scan page");
        pages += 1;
        for (k, _) in page.entries {
            manual_seen.insert(k);
        }
        match page.next_cursor {
            Some(next) => cur = Some(next),
            None => break,
        }
    }
    assert!(pages > 1, "160 keys at COUNT 5 must span multiple pages");
    assert_eq!(manual_seen, expected_mp);
    let all_mp = store.scan_all(mp_prefix, 5).await.expect("scan_all mp");
    assert_eq!(all_mp.len(), 160, "scan_all must deduplicate every key");

    // 5. Atomic Lua CAS race from two independent clients: strictly 1 winner!
    let client_b =
        RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
            .await
            .expect("connect client b");
    let (ra, rb) = join!(
        store.compare_and_set("two_client_cas", CasExpected::Absent, b"a", None),
        client_b.compare_and_set("two_client_cas", CasExpected::Absent, b"b", None),
    );
    let ra = ra.expect("cas a");
    let rb = rb.expect("cas b");
    assert_eq!(
        usize::from(matches!(ra, CasOutcome::Applied(_)))
            + usize::from(matches!(rb, CasOutcome::Applied(_))),
        1
    );
    assert_eq!(
        usize::from(matches!(ra, CasOutcome::Conflict(_)))
            + usize::from(matches!(rb, CasOutcome::Conflict(_))),
        1
    );

    // 6. Connection drop & command timeout (including ping() timeout!) via local fault-injecting proxy.
    let proxy = FaultProxy::start(&url).await;
    let proxied = RedisKvStore::connect_with_config(
        RedisConfig::new(&proxy.proxy_url)
            .with_key_prefix(unique_prefix("fault"))
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(120)),
    )
    .await
    .expect("connect proxied");
    proxied
        .set("k", b"before-drop", None)
        .await
        .expect("set ok");

    // Mid-command TCP disconnect -> categorized error, then automatic reconnect!
    proxy.drop_next.store(true, Ordering::SeqCst);
    let drop_err = proxied
        .get("k")
        .await
        .expect_err("dropped socket must return categorized error");
    assert!(
        matches!(
            drop_err.backend_kind(),
            Some(BackendErrorKind::Unavailable | BackendErrorKind::Io)
        ),
        "unexpected drop error: {drop_err:?}"
    );
    assert_eq!(
        proxied.get("k").await.expect("reconnected cleanly"),
        Some(b"before-drop".to_vec())
    );

    // Command stall exceeding 120ms timeout on get() AND ping() -> invalidates stale conn & recovers!
    proxy.stall_all.store(true, Ordering::SeqCst);
    let timeout_err = proxied
        .get("k")
        .await
        .expect_err("stalled command must time out");
    assert_eq!(
        timeout_err.backend_kind(),
        Some(BackendErrorKind::Unavailable)
    );
    let ping_timeout_err = proxied
        .ping()
        .await
        .expect_err("stalled ping must time out");
    assert_eq!(
        ping_timeout_err.backend_kind(),
        Some(BackendErrorKind::Unavailable)
    );
    proxy.stall_all.store(false, Ordering::SeqCst);
    assert_eq!(proxied.ping().await.expect("ping recovers"), "PONG");
    assert_eq!(
        proxied.get("k").await.expect("recovered after timeout"),
        Some(b"before-drop".to_vec())
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies Redis/Valkey parity across SharedStore counter, ReservationStore dedup, competing one-shot and recurring schedulers, persisted actor restarts, FailureLog/ManualReplayer, and workflow recovery"
)]
#[tokio::test]
#[ignore = "requires live Redis or Valkey server (run via `cargo relega test backends`)"]
async fn redis_or_valkey_shared_counter_dedup_competing_schedulers_registry_and_workflow_recovery()
{
    let url = redis_url();
    let prefix = unique_prefix("s5_3");
    let store_a =
        RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
            .await
            .expect("store a");
    let store_b =
        RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
            .await
            .expect("store b");

    // 1. SharedStore concurrent 100 + 100 increments == 200 across two clients.
    let shared_a = SharedStore::new(store_a.clone());
    let shared_b = SharedStore::new(store_b.clone());
    let key = StoreKey::Global(String::from("redis_hits"));
    let (r1, r2) = join!(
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
    let _ = (r1, r2);
    assert_eq!(shared_a.get::<u64>(&key).await.expect("final"), Some(200));

    // 2. ReservationStore (including release using Duration::ZERO Lua CAS) + OperationLedger.
    let clock = ManualClock::new(10_000);
    let dedup = ReservationStore::new(store_a.clone(), clock.clone());
    let scope = DedupScope::Entity {
        namespace: 1,
        entity_id: String::from("7"),
        command_id: 1,
    };
    let ReserveOutcome::Acquired(lease) = dedup
        .reserve(
            scope.clone(),
            b"payload",
            "worker-a",
            Duration::from_secs(30),
            FailureMode::FailClosed,
        )
        .await
        .expect("reserve")
    else {
        panic!("expected Acquired");
    };
    dedup.release(&lease).await.expect("release");
    assert!(matches!(
        dedup
            .reserve(
                scope,
                b"payload",
                "worker-a",
                Duration::from_secs(30),
                FailureMode::FailClosed,
            )
            .await
            .expect("re-reserve after release"),
        ReserveOutcome::Acquired(_)
    ));
    let ledger = OperationLedger::new(store_a.clone());
    let (_, existed1) = ledger.commit_once("redis-op-1", b"ok").await.expect("op 1");
    let (_, existed2) = ledger
        .commit_once("redis-op-1", b"ok")
        .await
        .expect("op dup");
    assert!(!existed1);
    assert!(existed2);

    // 3. Two competing Schedulers backed by KvScheduleStore<RedisKvStore>:
    //    both one-shot `run_after` and recurring `run_every`.
    let oneshot_hits = Arc::new(AtomicUsize::new(0));
    let recurring_hits = Arc::new(AtomicUsize::new(0));
    let sched_a = Scheduler::new(
        JobRunner::new(OkFactory, ContextRetryPolicy::default(), noop_dispatch()),
        RedisScheduleAdapter {
            store: KvScheduleStore::with_clock(store_a.clone(), clock.clone()),
        },
    );
    let sched_b = Scheduler::new(
        JobRunner::new(OkFactory, ContextRetryPolicy::default(), noop_dispatch()),
        RedisScheduleAdapter {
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
            "redis-job-oneshot",
            "chat:9",
            "tick_once",
            b"go",
            Duration::from_secs(3),
        )
        .await
        .expect("schedule oneshot");
    clock.advance(Duration::from_secs(3));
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
            "redis-job-recurring",
            "chat:10",
            "tick_every",
            b"pulse",
            Duration::from_secs(2),
        )
        .await
        .expect("schedule recurring");
    for expected_total in 1_usize..=3 {
        clock.advance(Duration::from_secs(2));
        let (ra, rb) = join!(sched_a.tick_once(), sched_b.tick_once());
        let mut rhandles = ra.expect("rec tick a");
        rhandles.extend(rb.expect("rec tick b"));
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

    // 4. Persisted actor registry backed by Registry::keyed_with_loader + VersionedSessionStore<RedisKvStore>:
    //    shared-key serial execution, sibling concurrency, mailbox_capacity(1) overflow rejection,
    //    restart parity from a fresh client, and FailureLog + ManualReplayer.
    let t2_scope = SessionScope::new("relega-redis-t2", "actors");
    let t2_sessions_1 = VersionedSessionStore::new(store_a.clone(), t2_scope.clone(), CounterCodec);
    let t2_ep1 = OwnerEpoch::new("t2-node-1", 1);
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
    .expect("start persisted actor registry");

    let first_a = actors
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 1,
            block_until_released: true,
        })
        .expect("admit a1");
    started_slow.notified().await;

    // Sibling key-b runs concurrently and completes while key-a is blocked.
    let sibling_b = actors
        .try_dispatch(T2Event {
            key: String::from("key-b"),
            seq: 10,
            block_until_released: false,
        })
        .expect("admit b1");
    let _ = sibling_b.await.expect("b1 finishes");

    // Fill key-a's 1-slot mailbox, then verify overflow backpressure rejects the next event.
    let queued_a = actors
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 2,
            block_until_released: false,
        })
        .expect("admit a2 into mailbox");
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

    // Restart parity: fresh Redis connection + fresh Registry::keyed_with_loader reloads persisted sessions!
    let restart_store =
        RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
            .await
            .expect("restart store");
    let t2_sessions_2 = VersionedSessionStore::new(restart_store.clone(), t2_scope, CounterCodec);
    let t2_ep2 = OwnerEpoch::new("t2-node-2", 2);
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
    .expect("start restarted actor registry");

    let reloaded_a = restarted
        .try_dispatch(T2Event {
            key: String::from("key-a"),
            seq: 3,
            block_until_released: false,
        })
        .expect("admit a3 after restart");
    let _ = reloaded_a.await.expect("a3 finishes");
    assert_eq!(
        restarted
            .session(&String::from("key-a"))
            .await
            .expect("read reloaded a"),
        Some(PersistedCounter {
            count: 3,
            order: vec![1, 2, 3],
        })
    );
    assert!(restarted.shutdown(Duration::from_secs(2)).await);

    // FailureLog + ManualReplayer on Redis/Valkey!
    let fail_log = FailureLog::new(restart_store, clock);
    fail_log
        .record(1, "redis:key-a:1", b"ev-ok".to_vec(), "transient", None)
        .await
        .expect("rec fail 1");
    fail_log
        .record(2, "redis:key-a:2", b"ev-denied".to_vec(), "transient", None)
        .await
        .expect("rec fail 2");
    fail_log
        .record(3, "redis:key-a:3", b"ev-retry".to_vec(), "transient", None)
        .await
        .expect("rec fail 3");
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

    // 5. WorkflowMachine checkpoint & recovery across a fresh Redis/Valkey client.
    let sess_scope = SessionScope::new("relega-redis-test", "booking");
    let sessions_a = VersionedSessionStore::new(store_a, sess_scope.clone(), JsonWorkflowCodec);
    let ep1 = OwnerEpoch::new("node-a", 1);
    sessions_a
        .claim_owner("wf:booking:42", ep1.clone())
        .await
        .expect("claim");
    let initial = WorkflowState::new("wf:booking:42", 1, "start", BookingData::default());
    let dec1 = BookingWorkflow::step(
        &initial,
        &BookingInput::Start(String::from("Boris")),
        10_000,
    );
    let mut handle = sessions_a
        .load("wf:booking:42", Some(ep1), || initial.clone())
        .await
        .expect("load");
    handle.apply_change(dec1.next_state, 1);
    sessions_a.save(&mut handle).await.expect("save step 1");

    let fresh = RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
        .await
        .expect("fresh");
    let sessions_b = VersionedSessionStore::new(fresh, sess_scope, JsonWorkflowCodec);
    let ep2 = OwnerEpoch::new("node-b", 2);
    sessions_b
        .claim_owner("wf:booking:42", ep2.clone())
        .await
        .expect("claim b");
    let mut loaded = sessions_b
        .load("wf:booking:42", Some(ep2), || {
            WorkflowState::new("wf:booking:42", 1, "start", BookingData::default())
        })
        .await
        .expect("reload");
    assert_eq!(loaded.state().step, "await_confirm");
    assert_eq!(loaded.state().data.guest, "Boris");
    let dec2 = BookingWorkflow::step(loaded.state(), &BookingInput::Confirm, 11_000);
    loaded.apply_change(dec2.next_state, 2);
    sessions_b.save(&mut loaded).await.expect("save final");
    assert!(loaded.state().data.confirmed);
    assert_eq!(loaded.state().status, WorkflowStatus::Completed);
}

#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum RedisFlowStep {
    #[step("ask_name")]
    AskName,
    #[step("ask_guests")]
    AskGuests,
    #[step("confirm")]
    Confirm,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RedisFlowData {
    name: Option<String>,
    guests: Option<u32>,
}

fn build_redis_booking_flow(
    timeout_hits: Arc<AtomicUsize>,
    ttl: Option<Duration>,
) -> Flow<RedisFlowStep, RedisFlowData, (), &'static str, RedisFlowData> {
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
        |data: &mut RedisFlowData, name| data.name = Some(name),
        RedisFlowStep::AskGuests,
    )
    .build::<RedisFlowData>();

    let ask_guests = TextStep::validated(
        |(): &(), _| Box::pin(ready(Ok(()))),
        |raw| {
            raw.trim()
                .parse::<u32>()
                .ok()
                .filter(|&n| (1..=20).contains(&n))
                .ok_or_else(|| String::from("guests must be 1..=20"))
        },
        |data: &mut RedisFlowData, guests| data.guests = Some(guests),
        RedisFlowStep::Confirm,
    )
    .build::<RedisFlowData>();

    let confirm = callback_step(
        Some(String::from("rd:")),
        None,
        |(): &(), _| Box::pin(ready(Ok(()))),
        |(): &(), inst: FlowInstance<RedisFlowData>, _cb_id, payload| {
            Box::pin(async move {
                if payload == "rd:back" {
                    Ok(StepDecision::back(inst))
                } else if payload == "rd:ok" {
                    let out = inst.data.clone();
                    Ok(StepDecision::complete(inst, out))
                } else {
                    Ok(StepDecision::cancel(inst))
                }
            })
        },
    );

    let mut builder =
        Flow::<RedisFlowStep, RedisFlowData, (), &'static str, RedisFlowData>::builder(
            "s5_redis_booking",
            RedisFlowStep::AskName,
        )
        .step(RedisFlowStep::AskName, ask_name)
        .step(RedisFlowStep::AskGuests, ask_guests)
        .step(RedisFlowStep::Confirm, confirm)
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
    reason = "verifies relega-flow recovery, back navigation, dedup, session isolation, and logical TTL expiry across fresh Redis/Valkey clients"
)]
#[tokio::test]
#[ignore = "requires live Redis or Valkey server (run via `cargo relega test backends`)"]
async fn redis_or_valkey_persistent_flow_recovery_back_dedup_and_ttl() {
    let url = redis_url();
    let prefix = unique_prefix("redis_flow");
    let clock = ManualClock::new(200_000);
    let timeouts = Arc::new(AtomicUsize::new(0));
    let flow = build_redis_booking_flow(Arc::clone(&timeouts), Some(Duration::from_secs(120)));

    // Client 1: start two isolated sessions, navigate back once, and park on Confirm.
    let store1 = RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
        .await
        .expect("redis flow store 1");
    let engine1 = FlowEngine::new(KvFlowStore::new(store1), clock.clone());

    let started1 = engine1
        .start(&flow, &(), "bot-rd", "cs:-60:1", RedisFlowData::default())
        .await
        .expect("start user 1");
    assert!(matches!(
        started1,
        FlowOutcome::Waiting {
            step: RedisFlowStep::AskName,
            wait_kind: WaitKind::Text,
            ..
        }
    ));
    let _ = engine1
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:1",
            "upd:1",
            WaitInput::Text(String::from("Anya")),
        )
        .await
        .expect("name user 1");
    let _ = engine1
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:1",
            "upd:2",
            WaitInput::Text(String::from("2")),
        )
        .await
        .expect("guests user 1");
    let back = engine1
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:1",
            "upd:3",
            WaitInput::Callback {
                id: String::from("q1"),
                data: String::from("rd:back"),
            },
        )
        .await
        .expect("back to guests");
    assert!(matches!(
        back,
        FlowOutcome::Waiting {
            step: RedisFlowStep::AskGuests,
            ..
        }
    ));
    let parked = engine1
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:1",
            "upd:4",
            WaitInput::Text(String::from("5")),
        )
        .await
        .expect("updated guests");
    assert!(matches!(
        parked,
        FlowOutcome::Waiting {
            step: RedisFlowStep::Confirm,
            ..
        }
    ));
    let before_restart = engine1
        .load(&flow, "bot-rd", "cs:-60:1")
        .await
        .expect("load u1")
        .expect("u1 active");

    // Sibling user 2 stays isolated at AskGuests.
    let _ = engine1
        .start(&flow, &(), "bot-rd", "cs:-60:2", RedisFlowData::default())
        .await
        .expect("start user 2");
    let _ = engine1
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:2",
            "upd:10",
            WaitInput::Text(String::from("Boris")),
        )
        .await
        .expect("name user 2");
    drop(engine1);

    // Client 2 (fresh Redis/Valkey connection): recovers exact flow instance, deduplicates,
    // completes cleanly, and preserves sibling session until logical TTL expiry.
    let store2 = RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
        .await
        .expect("redis flow store 2");
    let kv_flow2 = KvFlowStore::new(store2);
    let listed = kv_flow2
        .list_for_session("bot-rd", "cs:-60:1")
        .await
        .expect("list_for_session");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, "s5_redis_booking");

    let engine2 = FlowEngine::new(kv_flow2, clock.clone());
    let after_restart = engine2
        .load(&flow, "bot-rd", "cs:-60:1")
        .await
        .expect("reload u1")
        .expect("u1 recovered");
    assert_eq!(after_restart.instance_id, before_restart.instance_id);
    assert_eq!(after_restart.step, "confirm");
    assert_eq!(
        after_restart.data,
        RedisFlowData {
            name: Some(String::from("Anya")),
            guests: Some(5),
        }
    );
    assert_eq!(after_restart.history, before_restart.history);

    let dup = engine2
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:1",
            "upd:4",
            WaitInput::Text(String::from("9")),
        )
        .await
        .expect("dedup replay");
    assert!(matches!(dup, FlowOutcome::Duplicate { .. }));

    let done = engine2
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:1",
            "upd:5",
            WaitInput::Callback {
                id: String::from("q2"),
                data: String::from("rd:ok"),
            },
        )
        .await
        .expect("confirm recovered flow");
    assert_eq!(
        done,
        FlowOutcome::Completed {
            instance_id: before_restart.instance_id.clone(),
            result: RedisFlowData {
                name: Some(String::from("Anya")),
                guests: Some(5),
            },
        }
    );
    assert!(
        engine2
            .load(&flow, "bot-rd", "cs:-60:1")
            .await
            .expect("post-complete load")
            .is_none()
    );

    let u2_state = engine2
        .load(&flow, "bot-rd", "cs:-60:2")
        .await
        .expect("reload u2")
        .expect("u2 still active");
    assert_eq!(u2_state.step, "ask_guests");
    assert_eq!(u2_state.data.name.as_deref(), Some("Boris"));

    // Advancing logical clock past TTL triggers `on_timeout` on a fresh client
    // because `KvFlowStore` keeps physical KV TTL unset.
    clock.advance(Duration::from_secs(121));
    let store3 = RedisKvStore::connect_with_config(RedisConfig::new(&url).with_key_prefix(&prefix))
        .await
        .expect("redis flow store 3");
    let engine3 = FlowEngine::new(KvFlowStore::new(store3), clock);
    let expired = engine3
        .resume(
            &flow,
            &(),
            "bot-rd",
            "cs:-60:2",
            "upd:11",
            WaitInput::Text(String::from("3")),
        )
        .await
        .expect("logical timeout");
    assert!(matches!(expired, FlowOutcome::TimedOut { .. }));
    assert_eq!(timeouts.load(Ordering::SeqCst), 1);
    assert!(
        engine3
            .load(&flow, "bot-rd", "cs:-60:2")
            .await
            .expect("post-timeout load")
            .is_none()
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies full DurableHost parity on live Redis/Valkey: Tx1/Tx2, fencing, outbox Unknown, receipt pruning, subscriptions, 3-phase CRC32 compaction, durable schedules, and diagnostics"
)]
#[tokio::test]
#[ignore = "requires live Redis or Valkey server (run via `cargo relega test backends`)"]
async fn redis_or_valkey_durable_host_full_parity() {
    let url = redis_url();
    let prefix = unique_prefix("durable");
    let clock = ManualClock::new(100_000);
    let host_a = RedisDurableHost::connect_with_clock(
        RedisConfig::new(&url).with_key_prefix(&prefix),
        clock.clone(),
    )
    .await
    .expect("connect host a");
    let host_b = RedisDurableHost::connect_with_clock(
        RedisConfig::new(&url).with_key_prefix(&prefix),
        clock.clone(),
    )
    .await
    .expect("connect host b");

    assert_eq!(host_a.ping().await.expect("ping"), "PONG");

    // 1. Owner claim & fencing + lexicographical list_actor_addresses.
    let actor_a1 = host_a
        .claim_owner("order:10", "worker-a", 1)
        .await
        .expect("initial claim");
    assert_eq!(actor_a1.owner_id, "worker-a");
    assert_eq!(actor_a1.owner_epoch, 1);
    assert_eq!(actor_a1.revision, 0);
    assert_eq!(
        host_b.claim_owner("order:10", "worker-b", 1).await,
        Err(DurableError::StaleOwner)
    );
    let actor_a2 = host_b
        .claim_owner("order:10", "worker-b", 2)
        .await
        .expect("advance epoch");
    assert_eq!(actor_a2.owner_id, "worker-b");
    assert_eq!(actor_a2.owner_epoch, 2);
    host_a
        .claim_owner("order:02", "worker-a", 1)
        .await
        .expect("claim order:02");
    host_a
        .claim_owner("user:1", "worker-a", 1)
        .await
        .expect("claim user:1");
    assert_eq!(
        host_a
            .list_actor_addresses("order:")
            .await
            .expect("list order prefix"),
        vec![String::from("order:02"), String::from("order:10")]
    );

    // 2. Tx1 Admission: BestEffort rejected, dedup, payload conflict, InboxFull.
    let bad_policy = AdmitRequest {
        address: String::from("order:10"),
        receipt_key: String::from("r:bad"),
        codec: String::from("json"),
        payload: b"{}".to_vec(),
        policy: DeliveryPolicy::BestEffort,
        source_id: None,
        source_stream: None,
        inbox_capacity: 2,
    };
    assert!(matches!(
        host_a.admit(&bad_policy).await,
        Err(DurableError::UnsupportedPolicy(DeliveryPolicy::BestEffort))
    ));

    let req1 = AdmitRequest {
        address: String::from("order:10"),
        receipt_key: String::from("tg:bot:100"),
        codec: String::from("json"),
        payload: b"{\"cmd\":\"create\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: Some(100),
        source_stream: Some(String::from("tg:bot")),
        inbox_capacity: 2,
    };
    assert_eq!(
        host_a.admit(&req1).await.expect("admit 1"),
        AdmitOutcome::Accepted {
            level: AdmissionLevel::Memory,
            seq: 1,
        }
    );
    let mut conflict = req1.clone();
    conflict.payload = b"{\"cmd\":\"tampered\"}".to_vec();
    assert_eq!(host_a.admit(&conflict).await, Err(DurableError::Conflict));

    let req2 = AdmitRequest {
        address: String::from("order:10"),
        receipt_key: String::from("tg:bot:101"),
        codec: String::from("json"),
        payload: b"{\"cmd\":\"reject-me\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: Some(101),
        source_stream: Some(String::from("tg:bot")),
        inbox_capacity: 2,
    };
    assert_eq!(
        host_a.admit(&req2).await.expect("admit 2"),
        AdmitOutcome::Accepted {
            level: AdmissionLevel::Memory,
            seq: 2,
        }
    );
    let req3 = AdmitRequest {
        address: String::from("order:10"),
        receipt_key: String::from("tg:bot:102"),
        codec: String::from("json"),
        payload: b"{\"cmd\":\"overflow\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: Some(102),
        source_stream: Some(String::from("tg:bot")),
        inbox_capacity: 2,
    };
    assert_eq!(host_a.admit(&req3).await, Err(DurableError::InboxFull));
    // Duplicate still succeeds even when inbox is full!
    assert_eq!(
        host_a.admit(&req1).await.expect("dup when full"),
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Accepted {
                level: AdmissionLevel::Memory,
                seq: 1,
            },
            cached_outcome: None,
        }
    );

    // 3. Turn failure + exhaustion + authorized manual retry.
    let failed = host_b
        .record_turn_failure(&TurnFailure {
            address: "order:10",
            expected_seq: 1,
            owner_id: "worker-b",
            owner_epoch: 2,
            safe_cause: "transient timeout",
            backoff: Duration::from_secs(5),
            max_attempts: 1,
        })
        .await
        .expect("record failure");
    assert!(failed.exhausted);
    assert_eq!(failed.attempts, 1);
    assert_eq!(
        host_b.manual_retry_head("order:10", false).await,
        Err(DurableError::Unauthorized)
    );
    let retried = host_b
        .manual_retry_head("order:10", true)
        .await
        .expect("authorized retry");
    assert!(!retried.exhausted);
    assert_eq!(retried.attempts, 0);
    assert_eq!(retried.last_error.as_deref(), Some("transient timeout"));

    // 4. Tx2 Complete turn guarded: stale owner, stream revision conflict, commit with facts + outbox + schedule.
    let stale_commit = TurnCommit {
        address: String::from("order:10"),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("worker-a"),
        owner_epoch: 1,
        kind: TurnCommitKind::Reject {
            cached_rejection: b"nope".to_vec(),
        },
        receipt_ttl: None,
    };
    assert_eq!(
        host_a.complete_turn(stale_commit).await,
        Err(DurableError::StaleOwner)
    );

    let wrong_stream_guard = StreamRevisionGuard::new("es:order:10", 5);
    let bad_rev_commit = TurnCommit {
        address: String::from("order:10"),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("worker-b"),
        owner_epoch: 2,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"v1".to_vec(),
            cached_reply: Some(b"ok-1".to_vec()),
            operation_key: Some((String::from("charge:10"), b"paid".to_vec())),
            facts: vec![FactSpec {
                stream_id: String::from("es:order:10"),
                schema_version: 1,
                payload: b"ev1".to_vec(),
            }],
            effects: vec![],
        },
        receipt_ttl: Some(Duration::from_secs(10)),
    };
    assert_eq!(
        host_b
            .complete_turn_guarded(bad_rev_commit, &[], Some(&wrong_stream_guard))
            .await,
        Err(DurableError::StreamRevisionConflict {
            expected: 5,
            actual: 0,
        })
    );

    let good_stream_guard = StreamRevisionGuard::new("es:order:10", 0);
    let commit1 = TurnCommit {
        address: String::from("order:10"),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("worker-b"),
        owner_epoch: 2,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"state-v1".to_vec(),
            cached_reply: Some(b"reply-1".to_vec()),
            operation_key: Some((String::from("charge:10"), b"paid".to_vec())),
            facts: vec![
                FactSpec {
                    stream_id: String::from("es:order:10"),
                    schema_version: 1,
                    payload: b"ev-1".to_vec(),
                },
                FactSpec {
                    stream_id: String::from("es:order:10"),
                    schema_version: 1,
                    payload: b"ev-2".to_vec(),
                },
                FactSpec {
                    stream_id: String::from("es:order:10"),
                    schema_version: 1,
                    payload: b"ev-3".to_vec(),
                },
            ],
            effects: vec![
                OutboxSpec {
                    target: String::from("pay-api"),
                    payload: b"debit-10".to_vec(),
                    idempotent: false,
                },
                OutboxSpec {
                    target: String::from("notify-api"),
                    payload: b"email-10".to_vec(),
                    idempotent: true,
                },
            ],
        },
        receipt_ttl: Some(Duration::from_secs(10)),
    };
    let sched_op = ScheduleOp::Upsert(ScheduleSpec::one_shot(
        "remind:10",
        "order:10",
        "send_reminder",
        b"hi".to_vec(),
        105_000,
    ));
    assert_eq!(
        host_b
            .complete_turn_guarded(commit1, &[sched_op], Some(&good_stream_guard))
            .await
            .expect("commit 1"),
        AckStatus::Committed { seq: 1 }
    );
    assert_eq!(host_a.stream_revision("es:order:10").await.expect("rev"), 3);

    // Duplicate operation key rejected on turn 2; then turn 2 Reject leaves revision unchanged.
    let dup_op_commit = TurnCommit {
        address: String::from("order:10"),
        expected_seq: 2,
        expected_revision: 1,
        owner_id: String::from("worker-b"),
        owner_epoch: 2,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"state-v2".to_vec(),
            cached_reply: None,
            operation_key: Some((String::from("charge:10"), b"dup".to_vec())),
            facts: vec![],
            effects: vec![],
        },
        receipt_ttl: None,
    };
    assert_eq!(
        host_b.complete_turn(dup_op_commit).await,
        Err(DurableError::DuplicateOperationKey)
    );
    let reject2 = TurnCommit {
        address: String::from("order:10"),
        expected_seq: 2,
        expected_revision: 1,
        owner_id: String::from("worker-b"),
        owner_epoch: 2,
        kind: TurnCommitKind::Reject {
            cached_rejection: b"invalid-promo".to_vec(),
        },
        receipt_ttl: Some(Duration::from_secs(10)),
    };
    assert_eq!(
        host_b.complete_turn(reject2).await.expect("reject 2"),
        AckStatus::Rejected { seq: 2 }
    );
    let updated_actor = host_a
        .actor("order:10")
        .await
        .expect("actor")
        .expect("exists");
    assert_eq!(updated_actor.revision, 1);
    assert_eq!(updated_actor.completed_seq, 2);
    assert_eq!(updated_actor.snapshot, b"state-v1");

    // Duplicate admit returns cached rejection bytes.
    assert_eq!(
        host_a.admit(&req2).await.expect("dup reject"),
        AdmitOutcome::Duplicate {
            seq: 2,
            status: AckStatus::Rejected { seq: 2 },
            cached_outcome: Some(b"invalid-promo".to_vec()),
        }
    );

    // 5. Outbox lifecycle: non-idempotent re-claim -> Unknown + BlockedByUnknown -> reconcile.
    let eff0 = host_b
        .claim_next_effect("order:10", "worker-b", 2)
        .await
        .expect("claim eff 0")
        .expect("effect present");
    assert_eq!(eff0.id.index, 0);
    assert_eq!(eff0.status, EffectStatus::Claimed);
    // Crash before acking non-idempotent effect -> second claim transitions to Unknown and blocks!
    assert_eq!(
        host_b.claim_next_effect("order:10", "worker-b", 2).await,
        Err(DurableError::BlockedByUnknown(eff0.id.clone()))
    );
    assert_eq!(
        host_b
            .reconcile_unknown(&eff0.id, ReconcileAction::ConfirmDelivered, false)
            .await,
        Err(DurableError::Unauthorized)
    );
    assert_eq!(
        host_b
            .reconcile_unknown(&eff0.id, ReconcileAction::ConfirmDelivered, true)
            .await
            .expect("reconcile"),
        EffectStatus::Delivered
    );

    // Now eff 1 (idempotent) is claimable; retry with backoff then deliver.
    let eff1 = host_b
        .claim_next_effect("order:10", "worker-b", 2)
        .await
        .expect("claim eff 1")
        .expect("effect 1");
    assert_eq!(eff1.id.index, 1);
    assert_eq!(
        host_b
            .mark_effect_retry_or_fail(
                &eff1.id,
                "worker-b",
                2,
                "rate-limit",
                Some(Duration::from_secs(3)),
                3,
            )
            .await
            .expect("retry eff 1"),
        EffectStatus::Pending
    );
    assert!(
        host_b
            .claim_next_effect("order:10", "worker-b", 2)
            .await
            .expect("backoff blocks early claim")
            .is_none()
    );
    clock.advance(Duration::from_secs(3));
    let eff1_retry = host_b
        .claim_next_effect("order:10", "worker-b", 2)
        .await
        .expect("reclaim eff 1")
        .expect("reclaimed");
    assert_eq!(eff1_retry.attempts, 2);
    host_b
        .mark_effect_delivered(&eff1.id, "worker-b", 2)
        .await
        .expect("deliver eff 1");
    assert!(
        host_b
            .claim_next_effect("order:10", "worker-b", 2)
            .await
            .expect("all delivered")
            .is_none()
    );
    assert_eq!(
        host_a.outbox_for("order:10").await.expect("outbox").len(),
        2
    );

    // 6. Receipt pruning respects source offset pinning.
    clock.advance(Duration::from_secs(20));
    // source_id 100 and 101 >= confirmed(0) -> pinned!
    assert_eq!(host_a.prune_completed_receipts().await.expect("prune 0"), 0);
    host_a
        .confirm_source_offset("tg:bot", 101)
        .await
        .expect("confirm 101");
    assert_eq!(
        host_a
            .confirmed_source_offset("tg:bot")
            .await
            .expect("offset"),
        101
    );
    // source_id 100 < 101 -> pruned; source_id 101 >= 101 -> pinned!
    assert_eq!(host_a.prune_completed_receipts().await.expect("prune 1"), 1);
    assert!(host_a.receipt("tg:bot:100").await.expect("r100").is_none());
    assert!(host_a.receipt("tg:bot:101").await.expect("r101").is_some());

    // 7. Subscriptions (max_in_flight + out-of-order contiguous ack) + 3-phase compaction + Gap resync.
    assert_eq!(
        host_a
            .register_subscription("proj-a", "es:order:10", 2)
            .await
            .expect("register sub"),
        0
    );
    let SubscriptionPoll::Events(batch) = host_a
        .poll_subscription("proj-a", "es:order:10", 5)
        .await
        .expect("poll 2")
    else {
        panic!("expected events");
    };
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].position, 1);
    assert_eq!(batch[1].position, 2);
    assert_eq!(
        host_a.poll_subscription("proj-a", "es:order:10", 1).await,
        Err(DurableError::InFlightLimit)
    );
    // Out-of-order ack of pos 2 buffers until pos 1 is acked.
    assert_eq!(
        host_a
            .ack_subscription("proj-a", "es:order:10", 2)
            .await
            .expect("ack 2"),
        0
    );
    assert_eq!(
        host_a
            .ack_subscription("proj-a", "es:order:10", 1)
            .await
            .expect("ack 1"),
        2
    );

    // Stage & promote checkpoint at pos 2, test BlockActive vs AllowResyncWithCheckpoint!
    let staged = host_a
        .install_staging_checkpoint("es:order:10", 2, 1, b"snap-at-2".to_vec())
        .await
        .expect("stage cp");
    assert_eq!(staged.state, CheckpointState::Staging);
    let active = host_a
        .verify_and_promote_checkpoint("es:order:10", staged.generation, |v, b| {
            if v == 1 && b == b"snap-at-2" {
                Ok(())
            } else {
                Err(String::from("bad snap"))
            }
        })
        .await
        .expect("promote cp");
    assert_eq!(active.state, CheckpointState::Active);

    // Register a lagging subscriber at pos 0 -> BlockActive prevents pruning!
    host_a
        .register_subscription("proj-slow", "es:order:10", 4)
        .await
        .expect("register slow sub");
    let blocked_rep = host_a
        .prune_stream_with_policy("es:order:10", 3, RetentionPolicy::default())
        .await
        .expect("prune blocked");
    assert_eq!(blocked_rep.pruned_events, 0);
    assert!(blocked_rep.retained_by_subscribers);

    // AllowResyncWithCheckpoint prunes pos 1..=2, leaving earliest_pos = 3.
    let resync_policy = RetentionPolicy {
        audit_retain_from: None,
        subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
        prune_batch_size: 1,
    };
    let pruned_rep = host_a
        .prune_stream_with_policy("es:order:10", 3, resync_policy)
        .await
        .expect("prune with resync");
    assert_eq!(pruned_rep.pruned_events, 2);
    assert_eq!(pruned_rep.earliest_pos, 3);

    // Lagging subscriber observes Gap with verified checkpoint, then resyncs and receives pos 3!
    let SubscriptionPoll::Gap { report, checkpoint } = host_a
        .poll_subscription("proj-slow", "es:order:10", 5)
        .await
        .expect("gap poll")
    else {
        panic!("expected Gap for slow sub");
    };
    assert_eq!(report.expected_next, 1);
    assert_eq!(report.earliest_available, 3);
    let cp = checkpoint.expect("active checkpoint provided");
    assert_eq!(cp.position, 2);
    assert_eq!(cp.snapshot, b"snap-at-2");
    host_a
        .resync_subscription("proj-slow", "es:order:10", cp.position)
        .await
        .expect("resync slow sub");
    let SubscriptionPoll::Events(after_resync) = host_a
        .poll_subscription("proj-slow", "es:order:10", 5)
        .await
        .expect("poll after resync")
    else {
        panic!("expected events after resync");
    };
    assert_eq!(after_resync.len(), 1);
    assert_eq!(after_resync[0].position, 3);

    let replay_snap = host_a
        .load_replay_snapshot("es:order:10")
        .await
        .expect("replay snapshot");
    assert_eq!(replay_snap.earliest_pos, 3);
    assert_eq!(replay_snap.latest_pos, 3);
    assert_eq!(replay_snap.events.len(), 1);
    assert_eq!(replay_snap.checkpoints.len(), 1);

    // 8. Schedules: competing claim_due_s4 & atomic admit_due_msg5 with InboxFull isolation + unknown handler preservation.
    let s_comp = host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "race:1",
            "user:1",
            "ping",
            b"race-body".to_vec(),
            125_000,
        ))
        .await
        .expect("upsert race");
    assert_eq!(s_comp.generation, 1);
    clock.set(130_000);
    let (c_a, c_b) = join!(
        host_a.claim_due_s4("race:1", 1, 125_000),
        host_b.claim_due_s4("race:1", 1, 125_000)
    );
    let mut winners = c_a.expect("claim a");
    winners.extend(c_b.expect("claim b"));
    assert_eq!(winners.len(), 1, "strictly one worker may win claim_due_s4");

    // Fill order:02 inbox to capacity 1, then run admit_due_msg5 with:
    // - remind:10 (known handler, order:10 inbox empty -> admits!)
    // - full:02 (known handler, order:02 inbox full -> deferred_full!)
    // - future_deploy:1 (unknown handler -> preserved with unknown_handler_preserved = true!)
    host_a
        .admit(&AdmitRequest {
            address: String::from("order:02"),
            receipt_key: String::from("fill:02"),
            codec: String::from("json"),
            payload: b"busy".to_vec(),
            policy: DeliveryPolicy::AtLeastOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 1,
        })
        .await
        .expect("fill order:02");
    host_a
        .upsert_schedule(
            &ScheduleSpec::one_shot(
                "full:02",
                "order:02",
                "send_reminder",
                b"wait".to_vec(),
                120_000,
            )
            .with_inbox_capacity(1),
        )
        .await
        .expect("upsert full:02");
    host_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "unknown:1",
            "user:1",
            "v2_handler",
            b"keep-me".to_vec(),
            120_000,
        ))
        .await
        .expect("upsert unknown:1");

    let known = BTreeSet::from([String::from("send_reminder")]);
    let report_msg5 = host_a
        .admit_due_msg5(Some(&known))
        .await
        .expect("admit_due_msg5");
    assert_eq!(report_msg5.admitted.len(), 1);
    assert_eq!(report_msg5.admitted[0].schedule_id, "remind:10");
    assert_eq!(report_msg5.deferred_full, vec![String::from("full:02")]);

    // Verify admitted ScheduledCommandEnvelope sits at head of order:10 inbox.
    let sched_head = host_a
        .peek_head("order:10")
        .await
        .expect("peek sched head")
        .expect("head exists");
    assert_eq!(sched_head.codec, SCHEDULE_INBOX_CODEC);
    let env = ScheduledCommandEnvelope::decode_bytes(&sched_head.payload).expect("decode env");
    assert_eq!(env.schedule_id, "remind:10");
    assert_eq!(env.handler_name, "send_reminder");
    assert_eq!(env.payload, b"hi");

    // Verify unknown handler schedule was preserved intact.
    let unk = host_a
        .schedule("unknown:1")
        .await
        .expect("get unknown")
        .expect("exists");
    assert!(unk.active);
    assert!(unk.unknown_handler_preserved);
    assert_eq!(unk.payload, b"keep-me");

    // 9. Unified diagnostics snapshot.
    let diag = host_a.durable_diagnostics().await.expect("diagnostics");
    assert_eq!(diag.actors_count, 3);
    assert_eq!(diag.pending_inbox_total, 2);
    assert_eq!(diag.active_schedules, 2); // full:02 + unknown:1
    assert_eq!(diag.subscriptions.len(), 2);
}

#[tokio::test]
#[ignore = "requires live Redis/Valkey (RELEGA_REDIS_URL); run via `cargo relega test backends`"]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Phase 4.2 Redis/Valkey hardening across shared multi-worker subs, ZSET receipt pruning, and outbox/domain/schedule pruning"
)]
async fn redis_v040_hardening_multi_worker_sub_zset_pruning_and_honest_admission() {
    let url = redis_url();
    let prefix = unique_prefix("rd_h42");
    let clock = ManualClock::new(20_000);

    let worker_a = RedisDurableHost::connect_with_clock(
        RedisConfig::new(&url).with_key_prefix(&prefix),
        clock.clone(),
    )
    .await
    .expect("worker_a")
    .with_subscription_lease(Duration::from_secs(30));
    let worker_b = RedisDurableHost::connect_with_clock(
        RedisConfig::new(&url).with_key_prefix(&prefix),
        clock.clone(),
    )
    .await
    .expect("worker_b")
    .with_subscription_lease(Duration::from_secs(30));

    // Honest configurable AdmissionLevel: default is Memory; LocalDisk is opt-in.
    let _ = worker_a.is_appendfsync_always().await.expect("config get");
    let worker_disk = worker_b
        .clone()
        .with_admission_level(AdmissionLevel::LocalDisk);
    let _ = worker_a.claim_owner("r:acct", "w", 1).await.expect("claim");
    let stream = String::from("stream:rd-multi");

    // Populate 600 completed receipts (> 512 batch size!) to verify ZRANGEBYLEX cursor pagination!
    for i in 1_u64..=600 {
        let out = worker_disk
            .admit(&AdmitRequest {
                address: String::from("r:acct"),
                receipt_key: format!("rz:{i:04}"),
                codec: String::from("bin"),
                payload: vec![(i & 0xFF) as u8],
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 4,
            })
            .await
            .expect("admit");
        assert_eq!(
            out,
            AdmitOutcome::Accepted {
                level: AdmissionLevel::LocalDisk,
                seq: i,
            }
        );
        let byte = u8::try_from(i & 0xFF).expect("byte");
        let facts = if i <= 3 {
            vec![FactSpec {
                stream_id: stream.clone(),
                schema_version: 1,
                payload: vec![byte],
            }]
        } else {
            Vec::new()
        };
        let effects = if i <= 3 {
            vec![OutboxSpec {
                target: String::from("sink"),
                payload: vec![byte],
                idempotent: true,
            }]
        } else {
            Vec::new()
        };
        let op_key = (i <= 3).then(|| (format!("rop:{i}"), vec![byte]));
        let _ = worker_a
            .complete_turn_guarded(
                TurnCommit {
                    address: String::from("r:acct"),
                    expected_seq: i,
                    expected_revision: i - 1,
                    owner_id: String::from("w"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: vec![byte],
                        cached_reply: None,
                        operation_key: op_key,
                        facts,
                        effects,
                    },
                    receipt_ttl: Some(Duration::from_secs(60)),
                },
                &[],
                None,
            )
            .await
            .expect("commit");
        if i <= 3 {
            let eff = worker_a
                .claim_next_effect("r:acct", "w", 1)
                .await
                .expect("claim eff")
                .expect("eff");
            worker_a
                .mark_effect_delivered(&eff.id, "w", 1)
                .await
                .expect("delivered");
        }
    }

    // Advance past 60s TTL -> ZSET-indexed prune removes all 600 receipts across 2 cursor batches!
    clock.advance(Duration::from_secs(61));
    assert_eq!(
        worker_a
            .prune_completed_receipts()
            .await
            .expect("prune 600"),
        600
    );
    assert_eq!(
        worker_a.prune_completed_receipts().await.expect("prune 0"),
        0
    );

    // Outbox, domain ops, and inactive schedule pruning.
    assert_eq!(worker_a.prune_delivered_outbox(2).await.expect("ob 1"), 2);
    assert_eq!(worker_a.prune_delivered_outbox(10).await.expect("ob 2"), 1);
    assert_eq!(worker_a.prune_domain_operations(2).await.expect("op 1"), 2);
    assert_eq!(worker_a.prune_domain_operations(10).await.expect("op 2"), 1);

    let _ = worker_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "rs:1",
            "r:acct",
            "h",
            Vec::new(),
            500_000,
        ))
        .await
        .expect("s1");
    let _ = worker_a
        .upsert_schedule(&ScheduleSpec::one_shot(
            "rs:2",
            "r:acct",
            "h",
            Vec::new(),
            500_000,
        ))
        .await
        .expect("s2");
    assert!(worker_a.cancel_schedule("rs:1").await.expect("cancel"));
    assert_eq!(
        worker_a
            .list_pending_schedules()
            .await
            .expect("pending")
            .len(),
        1
    );
    assert_eq!(
        worker_a
            .prune_inactive_schedules(10)
            .await
            .expect("prune sched"),
        1
    );
    assert!(
        worker_a
            .schedule("rs:1")
            .await
            .expect("rs:1 gone")
            .is_none()
    );
    assert!(
        worker_a
            .schedule("rs:2")
            .await
            .expect("rs:2 kept")
            .is_some()
    );

    // Redis-shared multi-worker SubInFlightTracker (max_in_flight = 2 across worker_a & worker_b)!
    assert_eq!(
        worker_a
            .register_subscription("rd-shared", &stream, 2)
            .await
            .expect("reg"),
        0
    );
    let SubscriptionPoll::Events(e1) = worker_a
        .poll_subscription("rd-shared", &stream, 1)
        .await
        .expect("poll a")
    else {
        panic!("expected events");
    };
    assert_eq!(e1[0].position, 1);

    let SubscriptionPoll::Events(e2) = worker_b
        .poll_subscription("rd-shared", &stream, 1)
        .await
        .expect("poll b")
    else {
        panic!("expected events");
    };
    assert_eq!(e2[0].position, 2);

    assert_eq!(
        worker_b.poll_subscription("rd-shared", &stream, 1).await,
        Err(DurableError::InFlightLimit)
    );
    // Out-of-order ack from worker_b (pos 2) + worker_a (pos 1) advances acked_pos to 2!
    assert_eq!(
        worker_b
            .ack_subscription("rd-shared", &stream, 2)
            .await
            .expect("ack 2"),
        0
    );
    assert_eq!(
        worker_a
            .ack_subscription("rd-shared", &stream, 1)
            .await
            .expect("ack 1"),
        2
    );
    let SubscriptionPoll::Events(e3) = worker_b
        .poll_subscription("rd-shared", &stream, 1)
        .await
        .expect("poll 3")
    else {
        panic!("expected events");
    };
    assert_eq!(e3[0].position, 3);
    // Lease expiry re-releases unacked pos 3 to worker_a!
    clock.advance(Duration::from_secs(31));
    let SubscriptionPoll::Events(e3_again) = worker_a
        .poll_subscription("rd-shared", &stream, 1)
        .await
        .expect("poll 3 retry")
    else {
        panic!("expected events");
    };
    assert_eq!(e3_again[0].position, 3);

    // Lightweight load_checkpoints succeeds without reading stream events.
    let cp = worker_a
        .install_staging_checkpoint(&stream, 2, 1, b"cp".to_vec())
        .await
        .expect("stage cp");
    let cps = worker_a
        .load_checkpoints(&stream)
        .await
        .expect("load_checkpoints");
    assert_eq!(cps.len(), 1);
    assert_eq!(cps[0].generation, cp.generation);
}
