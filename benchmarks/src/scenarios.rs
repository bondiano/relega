//! End-to-end Telegram bot benchmark scenarios (`S1..S6`) over loopback HTTP against
//! [`MockBotApiServer`].
//!
//! Exercises real `relega-telegram-reqwest`, `relega-tokio` (polling, `Registry`, `RequestQueue`,
//! `WebhookHandle`), `relega-axum`, and `relega-sqlite` (`SqliteStore`, `SqliteDurableHost`).

use std::collections::BTreeMap;
use std::future::Future;
use std::hash::Hash;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use relega_axum::webhook_router;
use relega_core::bot::{Bot, Change, Context, Plugin, Program, Provides};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{
    Command, FromContext, Next, Res, Router as BotRouter, State, Text, callback_prefix, command,
    pre_checkout_query, text,
};
use relega_sqlite::{SqliteDurableHost, SqliteStore};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, KeyValueStore, OutboxSpec, TurnCommit, TurnCommitKind,
};
use relega_telegram_client::model::{CallbackQuery, PreCheckoutQuery, Update};
use relega_telegram_client::requests::{AnswerCallbackQuery, AnswerPreCheckoutQuery, SendMessage};
use relega_telegram_client::retry::RetryPolicy;
use relega_telegram_client::{Client, ClientError, Execute, Request as _};
use relega_telegram_reqwest::{ReqwestTransport, Telegram, TransportError};
use relega_telegram_types::target::ChatTarget;
use relega_tokio::queue::{Pacing, QueueConfig, QueueRule, RequestQueue};
use relega_tokio::{
    AckBoundary, IngressAdmission, IngressFuture, LoggedWebhookResponder, OutboundIntentSink,
    Polling, Registry, SecretToken, TokioSleeper, WebhookConfig, WebhookHandle, WebhookIngress,
    by_chat, by_chat_and_sender,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::tempdir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::{sleep, timeout};

use crate::fixtures::{callback_update_json, pre_checkout_update_json, text_update_json};
use crate::mock_api::{MockApiConfig, MockBotApiServer, NetworkProfile, TrafficClass};
use crate::stats::{ScenarioReport, current_rss_kib, fmt_us};

const BENCH_TOKEN: &str = "123456:relega_bench_token";
const WEBHOOK_SECRET: &str = "relega-bench-secret-token";
const WEBHOOK_PATH: &str = "/telegram/webhook";

/// Transport selection for scenarios that support both webhook and long polling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportMode {
    /// Deliver updates via HTTP `POST` to `relega-axum` webhook.
    Webhook,
    /// Deliver updates via `relega-tokio::Polling` calling `getUpdates`.
    Polling,
    /// Run both webhook and polling passes.
    Both,
}

/// Scenario selection selector for [`run_scenarios`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScenarioSelect {
    /// Run all scenarios `S1..S6`.
    All,
    /// Stateless routing + JSON floor.
    S1,
    /// Multi-step FSM + in-memory vs SQLite storage.
    S2,
    /// Noisy neighbor & group-chat head-of-line isolation.
    S3,
    /// Overload, edge rejections (`401`/`413`), and backpressure (`503`).
    S4,
    /// Priority `pre_checkout_query` lane vs bulk broadcast saturation.
    S5,
    /// `AckBoundary::InMemory` vs `AckBoundary::Logged` SQLite WAL+FULL + dedup.
    S6,
}

/// Runtime options controlling scenario scale, transport, and simulated network profile.
#[derive(Clone, Copy, Debug)]
pub struct ScenarioOptions {
    /// Which scenario(s) to execute.
    pub select: ScenarioSelect,
    /// Delivery mode for `S1`.
    pub transport: TransportMode,
    /// Simulated Bot API network/fault profile.
    pub profile: NetworkProfile,
    /// Fast low-volume mode intended for automated tests.
    pub quick: bool,
}

impl Default for ScenarioOptions {
    fn default() -> Self {
        Self {
            select: ScenarioSelect::All,
            transport: TransportMode::Both,
            profile: NetworkProfile::ZeroLatency,
            quick: false,
        }
    }
}

/// Run the selected end-to-end Telegram bot scenarios and return structured reports.
pub async fn run_scenarios(options: ScenarioOptions) -> Vec<ScenarioReport> {
    let mut reports = Vec::new();
    let run_one =
        |target: ScenarioSelect| options.select == ScenarioSelect::All || options.select == target;

    if run_one(ScenarioSelect::S1) {
        if matches!(
            options.transport,
            TransportMode::Webhook | TransportMode::Both
        ) {
            reports.push(run_s1_webhook(options.profile, options.quick).await);
        }
        if matches!(
            options.transport,
            TransportMode::Polling | TransportMode::Both
        ) {
            reports.push(run_s1_polling(options.profile, options.quick).await);
        }
    }
    if run_one(ScenarioSelect::S2) {
        reports.push(run_s2_fsm(false, options.quick).await);
        reports.push(run_s2_fsm(true, options.quick).await);
    }
    if run_one(ScenarioSelect::S3) {
        reports.push(run_s3_cross_chat_hol(options.quick).await);
        reports.push(run_s3_same_group_hol(true, options.quick).await);
        reports.push(run_s3_same_group_hol(false, options.quick).await);
    }
    if run_one(ScenarioSelect::S4) {
        reports.push(run_s4_overload_and_edge(options.quick).await);
    }
    if run_one(ScenarioSelect::S5) {
        reports.push(run_s5_priority_vs_broadcast(true, options.quick).await);
        reports.push(run_s5_priority_vs_broadcast(false, options.quick).await);
    }
    if run_one(ScenarioSelect::S6) {
        reports.push(run_s6_inmemory_webhook(options.quick).await);
        reports.push(run_s6_logged_sqlite_webhook(options.quick).await);
    }
    reports
}

/// Build an outbound Relega [`Telegram`] client pointing at the local mock Bot API server.
fn make_telegram_client(base_url: &str, with_retries: bool) -> Telegram {
    let transport = ReqwestTransport::builder(BENCH_TOKEN)
        .base_url(base_url)
        .timeout(Duration::from_secs(10))
        .build()
        .expect("build reqwest transport");
    let client = Client::new(transport);
    if with_retries {
        client.with_retry(RetryPolicy::telega(), TokioSleeper)
    } else {
        client
    }
}

struct RunningWebhookServer {
    addr: SocketAddr,
    shutdown_tx: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RunningWebhookServer {
    async fn start(router: axum::Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind webhook listener");
        let addr = listener.local_addr().expect("webhook addr");
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Self {
            addr,
            shutdown_tx,
            task,
        }
    }

    fn webhook_url(&self) -> String {
        format!("http://{}{WEBHOOK_PATH}", self.addr)
    }

    async fn shutdown(self) {
        let _ = self.shutdown_tx.send(());
        let _ = timeout(Duration::from_secs(2), self.task).await;
    }
}

fn make_webhook_config(max_body_bytes: usize) -> WebhookConfig {
    WebhookConfig::new("https://bench.local", WEBHOOK_PATH)
        .secret_token(SecretToken::try_new(WEBHOOK_SECRET).expect("valid secret"))
        .max_body_bytes(max_body_bytes)
        .ack_boundary(AckBoundary::InMemory {
            allow_webhook_reply: false,
        })
}

// ============================================================================
// S1. Stateless Floor (32 commands + callback route + audit middleware)
// ============================================================================

const S1_CMDS: [&str; 32] = [
    "c00", "c01", "c02", "c03", "c04", "c05", "c06", "c07", "c08", "c09", "c10", "c11", "c12",
    "c13", "c14", "c15", "c16", "c17", "c18", "c19", "c20", "c21", "c22", "c23", "c24", "c25",
    "c26", "c27", "c28", "c29", "c30", "c31",
];

#[derive(Clone)]
struct S1Deps {
    api: Telegram,
    audit: Arc<AtomicU64>,
}

impl Provides<Telegram> for S1Deps {
    fn provide(&self) -> &Telegram {
        &self.api
    }
}

impl Provides<Arc<AtomicU64>> for S1Deps {
    fn provide(&self) -> &Arc<AtomicU64> {
        &self.audit
    }
}

struct ExtractedUpdateId(i64);

impl<S, D: Sync> FromContext<S, D, Update> for ExtractedUpdateId {
    fn from_context(ctx: &Context<'_, S, D, Update>, _update: &Update) -> Self {
        Self(ctx.update.update_id)
    }
}

async fn s1_audit_layer(
    Res(audit): Res<Arc<AtomicU64>>,
    next: impl Next<(), ClientError<TransportError>>,
) -> Result<Change<()>, ClientError<TransportError>> {
    audit.fetch_add(1, Ordering::Relaxed);
    next.run().await
}

async fn s1_cmd_handler(
    Command { args }: Command,
    Res(api): Res<Telegram>,
    ExtractedUpdateId(uid): ExtractedUpdateId,
    target: Option<ChatTarget>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let reply = format!("ok [#{uid}] {args}");
    let _ = api.execute(SendMessage::to_target(&chat, reply)).await?;
    Ok(Change::Handled)
}

async fn s1_cb_handler(
    cb: CallbackQuery,
    Res(api): Res<Telegram>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let _ = api.execute(AnswerCallbackQuery::new(cb.id)).await?;
    Ok(Change::Handled)
}

fn s1_group_8(offset: usize) -> impl Plugin<(), ClientError<TransportError>, S1Deps> {
    BotRouter::new()
        .on(command(S1_CMDS[offset]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 1]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 2]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 3]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 4]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 5]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 6]), s1_cmd_handler)
        .on(command(S1_CMDS[offset + 7]), s1_cmd_handler)
        .layer(s1_audit_layer)
}

fn build_s1_program(
    api: Telegram,
    audit: Arc<AtomicU64>,
) -> impl Program<(), ClientError<TransportError>, S1Deps> {
    let cb_router = BotRouter::new()
        .on(callback_prefix("act:"), s1_cb_handler)
        .layer(s1_audit_layer);
    Bot::new(S1Deps { api, audit }).plugin((
        s1_group_8(0),
        s1_group_8(8),
        s1_group_8(16),
        s1_group_8(24),
        cb_router,
    ))
}

fn build_s1_updates(count: usize, num_chats: i64, start_id: i64) -> Vec<(Value, TrafficClass)> {
    (0..count)
        .map(|i| {
            let uid = start_id + i64::try_from(i).expect("i64");
            let chat_id = (uid % num_chats) + 1;
            let payload = if i % 10 < 7 {
                let cmd = S1_CMDS[i % S1_CMDS.len()];
                text_update_json(uid, chat_id, chat_id, "private", &format!("/{cmd} p{i}"))
            } else {
                callback_update_json(
                    uid,
                    chat_id,
                    chat_id,
                    "private",
                    &format!("cb_{uid}"),
                    &format!("act:item:{i}"),
                )
            };
            (payload, TrafficClass::Healthy)
        })
        .collect()
}

async fn run_s1_webhook(profile: NetworkProfile, quick: bool) -> ScenarioReport {
    let total = if quick { 60 } else { 1_000 };
    let warmup = if quick { 10 } else { 80 };
    let num_chats = if quick { 20 } else { 200 };
    let is_wan = !matches!(profile, NetworkProfile::ZeroLatency);

    let mock = MockBotApiServer::start(MockApiConfig {
        profile,
        ..MockApiConfig::default()
    })
    .await
    .expect("start mock");

    let api = make_telegram_client(&mock.base_url(), is_wan);
    let audit = Arc::new(AtomicU64::new(0));
    let program = build_s1_program(api, Arc::clone(&audit));
    let actors = Registry::new(program, || ())
        .max_actors(2_048)
        .max_in_flight(512)
        .mailbox_capacity(64)
        .start()
        .expect("start registry");
    let handle =
        WebhookHandle::new(actors.clone(), make_webhook_config(1_000_000)).expect("webhook handle");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 40)
        .expect("driver");

    // Warm-up connection pools
    driver
        .push_open_loop(build_s1_updates(warmup, num_chats, 1), 0.0)
        .await;
    let _ = mock
        .wait_for_replies(u64::try_from(warmup).expect("u64"), Duration::from_secs(5))
        .await;
    mock.reset_stats();

    let updates = build_s1_updates(total, num_chats, 100_000);
    let started = Instant::now();
    driver.push_open_loop(updates, 0.0).await;
    let target = u64::try_from(total).expect("u64");
    let _ = mock.wait_for_replies(target, Duration::from_secs(20)).await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    let label = if is_wan {
        "S1-webhook-wan"
    } else {
        "S1-webhook-zero"
    };
    let mut counters = BTreeMap::new();
    counters.insert(
        String::from("http_200"),
        stats.webhook_status_counts.get(&200).copied().unwrap_or(0),
    );
    counters.insert(String::from("injected_429"), stats.injected_429);
    counters.insert(String::from("audit_hits"), audit.load(Ordering::Relaxed));

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    ScenarioReport {
        id: String::from(label),
        title: String::from("Stateless routing floor (32 cmds + callback + audit, webhook)"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: None,
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http.clone()),
        rss_kib,
        counters,
        note: format!(
            "HTTP 200 ack p50/p99={}/{}, 429={}",
            fmt_us(stats.webhook_http.p50_us),
            fmt_us(stats.webhook_http.p99_us),
            stats.injected_429
        ),
    }
}

async fn run_s1_polling(profile: NetworkProfile, quick: bool) -> ScenarioReport {
    let total = if quick { 60 } else { 1_000 };
    let num_chats = if quick { 20 } else { 200 };
    let is_wan = !matches!(profile, NetworkProfile::ZeroLatency);

    let mock = MockBotApiServer::start(MockApiConfig {
        profile,
        ..MockApiConfig::default()
    })
    .await
    .expect("start mock");

    let api = make_telegram_client(&mock.base_url(), is_wan);
    let audit = Arc::new(AtomicU64::new(0));
    let program = build_s1_program(api.clone(), Arc::clone(&audit));
    let actors = Registry::new(program, || ())
        .max_actors(2_048)
        .max_in_flight(512)
        .mailbox_capacity(64)
        .start()
        .expect("start registry");
    let mut running = Polling::new(api, actors.clone())
        .timeout(1)
        .start()
        .expect("start polling");

    // Wait for initial `getUpdates` poll so startup (`getMe` + `deleteWebhook`) is excluded.
    let _ = mock
        .wait_for_method_calls("getUpdates", 1, Duration::from_secs(3))
        .await;

    let updates = build_s1_updates(total, num_chats, 1);
    let started = Instant::now();
    mock.enqueue_polling_batch(updates);
    let target = u64::try_from(total).expect("u64");
    let _ = mock.wait_for_replies(target, Duration::from_secs(20)).await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    running.stop();
    let _ = running.wait().await;
    mock.shutdown().await;

    let label = if is_wan {
        "S1-polling-wan"
    } else {
        "S1-polling-zero"
    };
    let mut counters = BTreeMap::new();
    counters.insert(
        String::from("max_acked_offset"),
        u64::try_from(stats.max_acked_offset.max(0)).unwrap_or(0),
    );
    counters.insert(String::from("injected_429"), stats.injected_429);

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    ScenarioReport {
        id: String::from(label),
        title: String::from("Stateless routing floor (32 cmds + callback + audit, polling)"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: None,
        priority_latency: None,
        webhook_ack_latency: None,
        rss_kib,
        counters,
        note: format!(
            "getUpdates calls={}, max_offset={}",
            stats.method_counts.get("getUpdates").copied().unwrap_or(0),
            stats.max_acked_offset
        ),
    }
}

// ============================================================================
// S2. Multi-Step FSM (In-Memory vs SQLite WAL+FULL persistence)
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
enum RegStep {
    #[default]
    Idle,
    AwaitingName,
    AwaitingCity {
        name: String,
    },
    Done {
        name: String,
        city: String,
    },
}

#[derive(Clone)]
struct S2Deps {
    api: Telegram,
    sqlite: Option<SqliteStore>,
}

async fn s2_register_handler(
    _cmd: Command,
    State(session): State<RegStep>,
    Res(deps): Res<S2Deps>,
    ExtractedUpdateId(uid): ExtractedUpdateId,
    target: Option<ChatTarget>,
) -> Result<Change<RegStep>, ClientError<TransportError>> {
    s2_apply_turn(String::from("/register"), session, deps, uid, target).await
}

async fn s2_step_handler(
    Text(body): Text,
    State(session): State<RegStep>,
    Res(deps): Res<S2Deps>,
    ExtractedUpdateId(uid): ExtractedUpdateId,
    target: Option<ChatTarget>,
) -> Result<Change<RegStep>, ClientError<TransportError>> {
    s2_apply_turn(body, session, deps, uid, target).await
}

async fn s2_apply_turn(
    body: String,
    session: RegStep,
    deps: S2Deps,
    uid: i64,
    target: Option<ChatTarget>,
) -> Result<Change<RegStep>, ClientError<TransportError>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let key = format!("fsm:{}", chat.chat_id);
    let current = if let Some(sql) = &deps.sqlite {
        if let Ok(Some(raw)) = sql.get(&key).await {
            serde_json::from_slice(&raw).unwrap_or(session)
        } else {
            session
        }
    } else {
        session
    };

    let (next_state, reply) = match current {
        RegStep::Idle if body == "/register" => (RegStep::AwaitingName, format!("Name? [#{uid}]")),
        RegStep::AwaitingName => (
            RegStep::AwaitingCity { name: body },
            format!("City? [#{uid}]"),
        ),
        RegStep::AwaitingCity { name } => (
            RegStep::Done {
                name: name.clone(),
                city: body.clone(),
            },
            format!("Saved {name} / {body} [#{uid}]"),
        ),
        other => (other, format!("Ready [#{uid}]")),
    };

    if let Some(sql) = &deps.sqlite
        && let Ok(bytes) = serde_json::to_vec(&next_state)
    {
        let _ = sql.set(&key, &bytes, None).await;
    }

    let _ = deps
        .api
        .execute(SendMessage::to_target(&chat, reply))
        .await?;
    Ok(Change::Set(next_state))
}

async fn run_s2_fsm(use_sqlite: bool, quick: bool) -> ScenarioReport {
    let users: i64 = if quick {
        if use_sqlite { 15 } else { 40 }
    } else if use_sqlite {
        60
    } else {
        500
    };
    let dir = tempdir().expect("tempdir");
    let sqlite = if use_sqlite {
        Some(SqliteStore::open(dir.path().join("s2_fsm.db")).expect("open sqlite"))
    } else {
        None
    };

    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let api = make_telegram_client(&mock.base_url(), false);
    let program = Bot::new(S2Deps { api, sqlite }).plugin(
        BotRouter::new()
            .on(command("register"), s2_register_handler)
            .on(text, s2_step_handler),
    );
    let actors = Registry::new(program, RegStep::default)
        .max_actors(4_096)
        .max_in_flight(512)
        .mailbox_capacity(32)
        .start()
        .expect("start s2 registry");
    let handle =
        WebhookHandle::new(actors.clone(), make_webhook_config(1_000_000)).expect("s2 webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 40)
        .expect("driver");

    let started = Instant::now();
    // 3 sequential conversation waves across `users` concurrent sessions
    let mut uid = 1_i64;
    for wave in ["/register", "Anya", "Moscow"] {
        let mut batch = Vec::with_capacity(usize::try_from(users).expect("usize"));
        for chat_id in 1..=users {
            batch.push((
                text_update_json(uid, chat_id, chat_id, "private", wave),
                TrafficClass::Healthy,
            ));
            uid += 1;
        }
        driver.push_open_loop(batch, 0.0).await;
    }

    let total_turns = u64::try_from(users * 3).expect("u64");
    let _ = mock
        .wait_for_replies(total_turns, Duration::from_secs(30))
        .await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    let id = if use_sqlite {
        "S2b-fsm-sqlite"
    } else {
        "S2a-fsm-memory"
    };
    ScenarioReport {
        id: String::from(id),
        title: String::from("3-step FSM conversation across concurrent users"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: None,
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http),
        rss_kib,
        counters: BTreeMap::from([(String::from("users"), u64::try_from(users).unwrap_or(0))]),
        note: if use_sqlite {
            format!("{users} users x 3 steps, SQLite WAL+FULL get+set per turn")
        } else {
            format!("{users} users x 3 steps, in-memory actors")
        },
    }
}

// ============================================================================
// S3. Noisy Neighbor & Group-Chat Head-of-Line Isolation
// ============================================================================

#[derive(Clone)]
struct S3Deps {
    api: Telegram,
    slow_delay: Duration,
}

impl Provides<Telegram> for S3Deps {
    fn provide(&self) -> &Telegram {
        &self.api
    }
}

impl Provides<Duration> for S3Deps {
    fn provide(&self) -> &Duration {
        &self.slow_delay
    }
}

async fn s3_slow_handler(
    _cmd: Command,
    Res(api): Res<Telegram>,
    Res(delay): Res<Duration>,
    ExtractedUpdateId(uid): ExtractedUpdateId,
    target: Option<ChatTarget>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    sleep(delay).await;
    let _ = api
        .execute(SendMessage::to_target(&chat, format!("slow [#{uid}]")))
        .await?;
    Ok(Change::Handled)
}

async fn s3_fast_handler(
    _cmd: Command,
    Res(api): Res<Telegram>,
    ExtractedUpdateId(uid): ExtractedUpdateId,
    target: Option<ChatTarget>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let _ = api
        .execute(SendMessage::to_target(&chat, format!("fast [#{uid}]")))
        .await?;
    Ok(Change::Handled)
}

async fn run_s3_cross_chat_hol(quick: bool) -> ScenarioReport {
    let slow_turns = if quick { 3 } else { 6 };
    let healthy_turns = if quick { 40 } else { 200 };
    let slow_delay = Duration::from_millis(if quick { 60 } else { 90 });

    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let api = make_telegram_client(&mock.base_url(), false);
    let program = Bot::new(S3Deps { api, slow_delay }).plugin(
        BotRouter::new()
            .on(command("slow"), s3_slow_handler)
            .on(command("fast"), s3_fast_handler),
    );
    let actors = Registry::new(program, || ())
        .max_actors(1_024)
        .max_in_flight(256)
        .mailbox_capacity(16)
        .start()
        .expect("start s3 registry");
    let handle =
        WebhookHandle::new(actors.clone(), make_webhook_config(1_000_000)).expect("s3 webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 40)
        .expect("driver");

    let started = Instant::now();
    // Saturate noisy chat 9999 with slow turns, then concurrently fire healthy chats 1..=50.
    let noisy_driver = driver.clone();
    let noisy_task = tokio::spawn(async move {
        let updates: Vec<_> = (1..=i64::from(slow_turns))
            .map(|uid| {
                (
                    text_update_json(uid, 9_999, 9_999, "private", "/slow"),
                    TrafficClass::Noisy,
                )
            })
            .collect();
        noisy_driver.push_open_loop(updates, 0.0).await;
    });

    sleep(Duration::from_millis(15)).await;
    let healthy_updates: Vec<_> = (0..healthy_turns)
        .map(|i| {
            let uid = 10_000 + i64::from(i);
            let chat_id = (uid % 50) + 1;
            (
                text_update_json(uid, chat_id, chat_id, "private", "/fast"),
                TrafficClass::Healthy,
            )
        })
        .collect();
    driver.push_open_loop(healthy_updates, 0.0).await;
    noisy_task.await.expect("noisy task");

    let expected = u64::try_from(slow_turns + healthy_turns).expect("u64");
    let _ = mock
        .wait_for_replies(expected, Duration::from_secs(15))
        .await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    ScenarioReport {
        id: String::from("S3a-hol-cross-chat"),
        title: String::from("Noisy neighbor chat vs 50 healthy chats"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: Some(stats.noisy_e2e.clone()),
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http),
        rss_kib,
        counters: BTreeMap::new(),
        note: format!("noisy p50={}", fmt_us(stats.noisy_e2e.p50_us)),
    }
}

async fn run_s3_same_group_hol(isolate_sender: bool, quick: bool) -> ScenarioReport {
    if isolate_sender {
        run_s3_group_with_key(
            "S3b-group-by-chat-sender",
            "by_chat_and_sender isolates User B from User A",
            by_chat_and_sender,
            quick,
        )
        .await
    } else {
        run_s3_group_with_key(
            "S3b-group-by-chat-only",
            "by_chat suffers head-of-line block behind User A",
            by_chat,
            quick,
        )
        .await
    }
}

async fn run_s3_group_with_key<F, K>(
    id: &str,
    note: &str,
    key_selector: F,
    quick: bool,
) -> ScenarioReport
where
    F: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    K: Clone + Eq + Hash + Send + Sync + 'static,
{
    let slow_delay = Duration::from_millis(if quick { 80 } else { 140 });
    let fast_count = if quick { 12 } else { 40 };
    let group_chat_id = -100_123_456_i64;

    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let api = make_telegram_client(&mock.base_url(), false);
    let program = Bot::new(S3Deps { api, slow_delay }).plugin(
        BotRouter::new()
            .on(command("slow"), s3_slow_handler)
            .on(command("fast"), s3_fast_handler),
    );
    let actors = Registry::new(program, || ())
        .max_actors(256)
        .max_in_flight(128)
        .mailbox_capacity(64)
        .session_key(key_selector)
        .start()
        .expect("start s3 group registry");
    let handle = WebhookHandle::new(actors.clone(), make_webhook_config(1_000_000))
        .expect("s3 group webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 40)
        .expect("driver");

    let started = Instant::now();
    // User A (user_id=10) starts a slow handler in supergroup `-100_123_456`.
    let slow_driver = driver.clone();
    let slow_task = tokio::spawn(async move {
        let _ = slow_driver
            .push_update(
                text_update_json(1, group_chat_id, 10, "supergroup", "/slow"),
                TrafficClass::Noisy,
            )
            .await;
    });
    sleep(Duration::from_millis(15)).await;

    // User B (user_id=20) sends fast commands in the EXACT SAME group while User A is blocked.
    let fast_updates: Vec<_> = (0..fast_count)
        .map(|i| {
            let uid = 100 + i64::from(i);
            (
                text_update_json(uid, group_chat_id, 20, "supergroup", "/fast"),
                TrafficClass::Healthy,
            )
        })
        .collect();
    driver.push_open_loop(fast_updates, 0.0).await;
    slow_task.await.expect("slow task");

    let expected = u64::try_from(1 + fast_count).expect("u64");
    let _ = mock
        .wait_for_replies(expected, Duration::from_secs(10))
        .await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    ScenarioReport {
        id: String::from(id),
        title: String::from("Same group chat: User A slow vs User B fast"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: Some(stats.noisy_e2e.clone()),
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http),
        rss_kib,
        counters: BTreeMap::new(),
        note: String::from(note),
    }
}

// ============================================================================
// S4. Overload, Edge Rejections (401/413), and Backpressure (503) + Recovery
// ============================================================================

#[expect(
    clippy::too_many_lines,
    reason = "sequential 3-phase overload benchmark (edge 401/413, storm 503, recovery)"
)]
async fn run_s4_overload_and_edge(quick: bool) -> ScenarioReport {
    let storm_size = if quick { 60 } else { 180 };
    let recovery_size = if quick { 20 } else { 50 };
    let handler_delay = Duration::from_millis(if quick { 25 } else { 35 });

    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let api = make_telegram_client(&mock.base_url(), false);
    let program = Bot::new(S3Deps {
        api,
        slow_delay: handler_delay,
    })
    .plugin(
        BotRouter::new()
            .on(command("work"), s3_slow_handler)
            .on(command("fast"), s3_fast_handler),
    );
    let actors = Registry::new(program, || ())
        .max_actors(128)
        .max_in_flight(16)
        .mailbox_capacity(4)
        .start()
        .expect("start s4 registry");
    let handle =
        WebhookHandle::new(actors.clone(), make_webhook_config(2_048)).expect("s4 webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 64)
        .expect("driver");

    let started = Instant::now();

    // Phase 1: Edge security rejections (`401` wrong secret + `413` oversized body).
    let mut bad_secret_401 = 0_u64;
    let sample_body =
        serde_json::to_vec(&text_update_json(1, 1, 1, "private", "/fast")).expect("serialize");
    for _ in 0..20 {
        if driver
            .push_raw(sample_body.clone(), Some("wrong-secret"))
            .await
            == Some(401)
        {
            bad_secret_401 += 1;
        }
    }
    let oversized = vec![b'x'; 4_096];
    let mut oversized_413 = 0_u64;
    for _ in 0..10 {
        if driver
            .push_raw(oversized.clone(), Some(WEBHOOK_SECRET))
            .await
            == Some(413)
        {
            oversized_413 += 1;
        }
    }

    // Phase 2: Overload burst against `max_in_flight = 16` -> expect bounded 200 + explicit 503.
    let storm: Vec<_> = (0..storm_size)
        .map(|i| {
            let uid = 1_000 + i64::from(i);
            let chat_id = (uid % 32) + 1;
            (
                text_update_json(uid, chat_id, chat_id, "private", "/work"),
                TrafficClass::Noisy,
            )
        })
        .collect();
    driver.push_open_loop(storm, 0.0).await;

    // Wait for admitted storm turns to drain before measuring recovery latency.
    let storm_stats = mock.stats();
    let storm_200 = storm_stats
        .webhook_status_counts
        .get(&200)
        .copied()
        .unwrap_or(0);
    let storm_503 = storm_stats
        .webhook_status_counts
        .get(&503)
        .copied()
        .unwrap_or(0);
    let _ = mock
        .wait_for_replies(storm_200, Duration::from_secs(10))
        .await;
    sleep(Duration::from_millis(25)).await;

    // Phase 3: Healthy recovery wave paced within sustainable capacity (`max_in_flight = 16`).
    let recovery_driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 8)
        .expect("recovery driver");
    let recovery: Vec<_> = (0..recovery_size)
        .map(|i| {
            let uid = 50_000 + i64::from(i);
            let chat_id = (uid % 20) + 1;
            (
                text_update_json(uid, chat_id, chat_id, "private", "/fast"),
                TrafficClass::Healthy,
            )
        })
        .collect();
    recovery_driver.push_open_loop(recovery, 0.0).await;
    let total_expected = storm_200 + u64::try_from(recovery_size).expect("u64");
    let _ = mock
        .wait_for_replies(total_expected, Duration::from_secs(10))
        .await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    let mut counters = BTreeMap::new();
    counters.insert(String::from("edge_401"), bad_secret_401);
    counters.insert(String::from("edge_413"), oversized_413);
    counters.insert(String::from("storm_200"), storm_200);
    counters.insert(String::from("storm_503"), storm_503);

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    ScenarioReport {
        id: String::from("S4-overload-backpressure"),
        title: String::from("Edge 401/413, overload 503 backpressure, and recovery"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: Some(stats.noisy_e2e),
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http),
        rss_kib,
        counters,
        note: format!(
            "401={bad_secret_401}, 413={oversized_413}, storm 200/503={storm_200}/{storm_503}"
        ),
    }
}

// ============================================================================
// S5. Priority `pre_checkout_query` vs Bulk Broadcast Saturation (`RequestQueue`)
// ============================================================================

#[derive(Clone)]
struct S5Deps {
    api: Telegram,
    use_priority_rule: bool,
}

impl Provides<Telegram> for S5Deps {
    fn provide(&self) -> &Telegram {
        &self.api
    }
}

impl Provides<bool> for S5Deps {
    fn provide(&self) -> &bool {
        &self.use_priority_rule
    }
}

async fn s5_pre_checkout_handler(
    query: PreCheckoutQuery,
    Res(api): Res<Telegram>,
    Res(use_priority): Res<bool>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let req = AnswerPreCheckoutQuery::new(query.id, true);
    if use_priority {
        let _ = api.execute(req.with_rule("priority")).await?;
    } else {
        let _ = api.execute(req.with_rule("bulk")).await?;
    }
    Ok(Change::Handled)
}

#[expect(
    clippy::too_many_lines,
    reason = "co-schedules RequestQueue bulk saturation and concurrent priority pre-checkout probes"
)]
async fn run_s5_priority_vs_broadcast(use_priority: bool, quick: bool) -> ScenarioReport {
    let bulk_count = if quick { 45 } else { 150 };
    let checkout_count = if quick { 8 } else { 20 };
    let rate_limit = if quick { 40_u32 } else { 60_u32 };

    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");

    let mut cfg = QueueConfig::default()
        .overall_rate(Some(rate_limit))
        .overall_window(Duration::from_millis(500))
        .max_concurrent(Some(32))
        .per_chat(None)
        .pacing(Pacing::Burst);
    cfg = if use_priority {
        cfg.rules([
            QueueRule::new("priority", rate_limit, Duration::from_millis(500), 0),
            QueueRule::new("bulk", rate_limit, Duration::from_millis(500), 9),
        ])
        .reserve(Some((rate_limit / 3).max(4)))
    } else {
        cfg.rules([QueueRule::new(
            "bulk",
            rate_limit,
            Duration::from_millis(500),
            5,
        )])
        .reserve(None)
    };
    let queue = RequestQueue::new(cfg);

    let transport = ReqwestTransport::builder(BENCH_TOKEN)
        .base_url(mock.base_url())
        .timeout(Duration::from_secs(15))
        .build()
        .expect("transport");
    let api: Telegram = Client::new(transport).with_transformer(queue.clone());

    let program = Bot::new(S5Deps {
        api: api.clone(),
        use_priority_rule: use_priority,
    })
    .plugin(BotRouter::new().on(pre_checkout_query, s5_pre_checkout_handler));
    let actors = Registry::new(program, || ())
        .max_actors(256)
        .max_in_flight(128)
        .start()
        .expect("s5 registry");
    let handle =
        WebhookHandle::new(actors.clone(), make_webhook_config(1_000_000)).expect("s5 webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 32)
        .expect("driver");

    let started = Instant::now();
    // Flood the outbound queue with bulk broadcast sends across distinct chats.
    let mut bulk_tasks = JoinSet::new();
    for i in 0..bulk_count {
        let client = api.clone();
        let chat_id = 10_000 + i64::from(i);
        bulk_tasks.spawn(async move {
            let _ = client
                .execute(SendMessage::new(chat_id, "Promo broadcast").with_rule("bulk"))
                .await;
        });
    }

    // Immediately after bulk saturates the window, push deadline-sensitive `pre_checkout_query` updates.
    sleep(Duration::from_millis(20)).await;
    let checkouts: Vec<_> = (0..checkout_count)
        .map(|i| {
            let uid = 1 + i64::from(i);
            (
                pre_checkout_update_json(uid, uid, &format!("pcq_{uid}"), "sku_pro", 500),
                TrafficClass::Priority,
            )
        })
        .collect();
    driver.push_open_loop(checkouts, 0.0).await;

    let expected_priority = u64::try_from(checkout_count).expect("u64");
    let _ = mock
        .wait_for_replies(expected_priority, Duration::from_secs(15))
        .await;
    let elapsed = started.elapsed();

    // Stop remaining bulk background sends cleanly.
    queue.shutdown();
    while bulk_tasks.join_next().await.is_some() {}

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    let id = if use_priority {
        "S5a-priority-reserve"
    } else {
        "S5b-flat-queue"
    };
    let mut counters = BTreeMap::new();
    counters.insert(
        String::from("pre_checkout_expired"),
        stats.pre_checkout_expired,
    );
    counters.insert(
        String::from("bulk_sent"),
        stats.method_counts.get("sendMessage").copied().unwrap_or(0),
    );

    ScenarioReport {
        id: String::from(id),
        title: String::from("Pre-checkout priority latency under bulk broadcast saturation"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.priority_e2e.clone(),
        noisy_latency: None,
        priority_latency: Some(stats.priority_e2e),
        webhook_ack_latency: Some(stats.webhook_http),
        rss_kib,
        counters,
        note: format!(
            "expired(>10s)={}, bulk_sent={}",
            stats.pre_checkout_expired,
            stats.method_counts.get("sendMessage").copied().unwrap_or(0)
        ),
    }
}

// ============================================================================
// S6. Durability Price: `AckBoundary::InMemory` vs `AckBoundary::Logged` (SQLite)
// ============================================================================

async fn run_s6_inmemory_webhook(quick: bool) -> ScenarioReport {
    let total = if quick { 25 } else { 80 };
    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let api = make_telegram_client(&mock.base_url(), false);
    let program = Bot::new(S1Deps {
        api,
        audit: Arc::new(AtomicU64::new(0)),
    })
    .plugin(BotRouter::new().on(command("pay"), s1_cmd_handler));
    let actors = Registry::new(program, || ())
        .max_actors(256)
        .max_in_flight(64)
        .start()
        .expect("s6 mem registry");
    let handle =
        WebhookHandle::new(actors.clone(), make_webhook_config(1_000_000)).expect("s6 mem webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 16)
        .expect("driver");

    let started = Instant::now();
    let updates: Vec<_> = (1..=i64::from(total))
        .map(|uid| {
            let chat_id = (uid % 16) + 1;
            (
                text_update_json(uid, chat_id, chat_id, "private", "/pay order"),
                TrafficClass::Healthy,
            )
        })
        .collect();
    driver.push_open_loop(updates, 0.0).await;
    let _ = mock
        .wait_for_replies(u64::try_from(total).expect("u64"), Duration::from_secs(10))
        .await;
    let elapsed = started.elapsed();

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    ScenarioReport {
        id: String::from("S6a-ack-inmemory"),
        title: String::from("Webhook AckBoundary::InMemory baseline"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: None,
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http.clone()),
        rss_kib,
        counters: BTreeMap::new(),
        note: format!(
            "HTTP 200 ack p50/p99={}/{}",
            fmt_us(stats.webhook_http.p50_us),
            fmt_us(stats.webhook_http.p99_us)
        ),
    }
}

struct BenchSqliteIngress {
    host: SqliteDurableHost,
}

impl WebhookIngress for BenchSqliteIngress {
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        let uid = update.update_id;
        let chat_id = update.message.as_ref().map_or(1, |m| m.chat.id);
        let address = format!("chat:{chat_id}");
        let receipt_key = format!("tg:bench:{uid}");
        let payload = serde_json::to_vec(update).expect("serialize update");
        let host = self.host.clone();
        Box::pin(async move {
            spawn_blocking(move || {
                let already = host
                    .receipt(&receipt_key)
                    .map_err(|e| e.to_string())?
                    .is_some();
                if !already && !has_ram_capacity {
                    return Ok(IngressAdmission::Full);
                }
                match host.admit(&AdmitRequest {
                    address,
                    receipt_key,
                    codec: String::from("telegram-json"),
                    payload,
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: Some(uid),
                    source_stream: Some(String::from("tg:webhook")),
                    inbox_capacity: 64,
                }) {
                    Ok(AdmitOutcome::Accepted { .. }) => Ok(IngressAdmission::Accepted),
                    Ok(AdmitOutcome::Duplicate { seq, .. }) => {
                        Ok(IngressAdmission::DuplicateSeq(seq))
                    }
                    Err(DurableError::InboxFull) => Ok(IngressAdmission::Full),
                    Err(err) => Err(err.to_string()),
                }
            })
            .await
            .map_err(|e| e.to_string())?
        })
    }
}

struct BenchOutboxSink {
    pending: Arc<Mutex<BTreeMap<i64, Vec<OutboxSpec>>>>,
}

impl OutboundIntentSink for BenchOutboxSink {
    fn record_intent(
        &self,
        update_id: i64,
        method: &'static str,
        payload_json: Vec<u8>,
    ) -> Result<(), String> {
        self.pending
            .lock()
            .expect("pending intents")
            .entry(update_id)
            .or_default()
            .push(OutboxSpec {
                target: format!("telegram:{method}"),
                payload: payload_json,
                idempotent: false,
            });
        Ok(())
    }
}

struct LoggedBenchPlugin {
    host: SqliteDurableHost,
    responder: LoggedWebhookResponder,
    pending: Arc<Mutex<BTreeMap<i64, Vec<OutboxSpec>>>>,
    turns_executed: Arc<AtomicU64>,
}

impl Plugin<(), String, (), Update> for LoggedBenchPlugin {
    fn handle(
        &self,
        ctx: Context<'_, (), (), Update>,
    ) -> impl Future<Output = Result<Change<()>, String>> + Send {
        let uid = ctx.update.update_id;
        let chat_id = ctx.update.message.as_ref().map_or(1, |m| m.chat.id);
        let address = format!("chat:{chat_id}");
        let host = self.host.clone();
        let responder = self.responder.clone();
        let pending = Arc::clone(&self.pending);
        let turns = Arc::clone(&self.turns_executed);
        async move {
            spawn_blocking(move || {
                let Some(head) = host.peek_head(&address).map_err(|e| e.to_string())? else {
                    return Ok(Change::Handled);
                };
                let actor = host
                    .actor(&address)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| String::from("missing actor"))?;
                responder
                    .record_request(uid, &SendMessage::new(chat_id, format!("paid [#{uid}]")))?;
                let effects = pending
                    .lock()
                    .expect("pending")
                    .remove(&uid)
                    .unwrap_or_default();
                let _ = host
                    .complete_turn(TurnCommit {
                        address,
                        expected_seq: head.seq,
                        expected_revision: actor.revision,
                        owner_id: String::from("bench-worker"),
                        owner_epoch: 1,
                        kind: TurnCommitKind::Commit {
                            schema_version: 1,
                            next_snapshot: format!(r#"{{"last_uid":{uid}}}"#).into_bytes(),
                            cached_reply: None,
                            operation_key: None,
                            facts: Vec::new(),
                            effects,
                        },
                        receipt_ttl: Some(Duration::from_secs(60)),
                    })
                    .map_err(|e| e.to_string())?;
                turns.fetch_add(1, Ordering::Relaxed);
                Ok(Change::Handled)
            })
            .await
            .map_err(|e| e.to_string())?
        }
    }
}

fn spawn_outbox_dispatcher(
    host: SqliteDurableHost,
    api: Telegram,
    num_chats: i64,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let addresses: Vec<String> = (1..=num_chats).map(|c| format!("chat:{c}")).collect();
        while !stop.load(Ordering::Relaxed) {
            let mut progressed = false;
            for addr in &addresses {
                let h = host.clone();
                let a = addr.clone();
                let claimed = spawn_blocking(move || h.claim_next_effect(&a, "bench-worker", 1))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten();
                if let Some(effect) = claimed {
                    progressed = true;
                    let body: Value = serde_json::from_slice(&effect.payload).expect("intent json");
                    let chat_id = body["chat_id"].as_i64().unwrap_or(1);
                    let text = body["text"].as_str().unwrap_or("ok").to_owned();
                    let _ = api.execute(SendMessage::new(chat_id, text)).await;
                    let h2 = host.clone();
                    let eid = effect.id.clone();
                    let _ = spawn_blocking(move || {
                        let _ = h2.mark_effect_delivered(&eid, "bench-worker", 1);
                    })
                    .await;
                }
            }
            if !progressed {
                sleep(Duration::from_millis(2)).await;
            }
        }
    })
}

fn open_claimed_sqlite_host(path: &Path, num_chats: i64) -> SqliteDurableHost {
    let host = SqliteDurableHost::open(path).expect("open sqlite");
    for c in 1..=num_chats {
        let _ = host
            .claim_owner(&format!("chat:{c}"), "bench-worker", 1)
            .expect("claim owner once at worker boot");
    }
    host
}

async fn run_s6_logged_sqlite_webhook(quick: bool) -> ScenarioReport {
    let total = if quick { 15 } else { 40 };
    let num_chats = 8_i64;
    let dir = tempdir().expect("tempdir");
    let host = open_claimed_sqlite_host(&dir.path().join("s6_durable.db"), num_chats);

    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let api = make_telegram_client(&mock.base_url(), false);

    let pending = Arc::new(Mutex::new(BTreeMap::new()));
    let responder = LoggedWebhookResponder::new(BenchOutboxSink {
        pending: Arc::clone(&pending),
    });
    let turns_executed = Arc::new(AtomicU64::new(0));
    let program = Bot::new(()).plugin(LoggedBenchPlugin {
        host: host.clone(),
        responder,
        pending,
        turns_executed: Arc::clone(&turns_executed),
    });

    let actors = Registry::new(program, || ())
        .max_actors(128)
        .max_in_flight(64)
        .start()
        .expect("s6 logged registry");
    let ingress = Arc::new(BenchSqliteIngress { host: host.clone() });
    let cfg = WebhookConfig::new("https://bench.local", WEBHOOK_PATH)
        .secret_token(SecretToken::try_new(WEBHOOK_SECRET).expect("secret"))
        .ack_boundary(AckBoundary::Logged(ingress));
    let handle = WebhookHandle::new(actors.clone(), cfg).expect("s6 logged webhook");
    let server = RunningWebhookServer::start(webhook_router(handle)).await;
    let driver = mock
        .webhook_driver(server.webhook_url(), Some(WEBHOOK_SECRET.into()), 16)
        .expect("driver");

    let stop_outbox = Arc::new(AtomicBool::new(false));
    let outbox_task = spawn_outbox_dispatcher(host, api, num_chats, Arc::clone(&stop_outbox));

    let started = Instant::now();
    let updates: Vec<_> = (1..=i64::from(total))
        .map(|uid| {
            let chat_id = ((uid - 1) % num_chats) + 1;
            (
                text_update_json(uid, chat_id, chat_id, "private", "/pay order"),
                TrafficClass::Healthy,
            )
        })
        .collect();
    let dups: Vec<_> = updates
        .iter()
        .take(5)
        .map(|(v, _)| (v.clone(), TrafficClass::Background))
        .collect();
    driver.push_open_loop(updates, 0.0).await;
    let _ = mock
        .wait_for_replies(u64::try_from(total).expect("u64"), Duration::from_secs(20))
        .await;
    let elapsed = started.elapsed();

    let turns_before_dups = turns_executed.load(Ordering::Relaxed);
    for (dup_val, _) in dups {
        let body = serde_json::to_vec(&dup_val).expect("dup json");
        let status = driver.push_raw(body, Some(WEBHOOK_SECRET)).await;
        assert_eq!(status, Some(200));
    }
    sleep(Duration::from_millis(30)).await;
    let extra_dup_turns = turns_executed
        .load(Ordering::Relaxed)
        .saturating_sub(turns_before_dups);

    stop_outbox.store(true, Ordering::Relaxed);
    let _ = outbox_task.await;

    let stats = mock.stats();
    let rss_kib = current_rss_kib();
    server.shutdown().await;
    let _ = actors.shutdown(Duration::from_secs(3)).await;
    mock.shutdown().await;

    #[expect(clippy::cast_precision_loss, reason = "throughput rps")]
    let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);

    let mut counters = BTreeMap::new();
    counters.insert(String::from("extra_dup_turns"), extra_dup_turns);
    counters.insert(String::from("duplicate_replies"), stats.duplicate_replies);

    ScenarioReport {
        id: String::from("S6b-ack-logged-sqlite"),
        title: String::from("Webhook AckBoundary::Logged (SQLite WAL+FULL Tx1+Tx2+outbox)"),
        elapsed_ms: elapsed.as_secs_f64() * 1_000.0,
        updates_injected: stats.updates_injected,
        replies_received: stats.replies_correlated,
        throughput_rps: rps,
        e2e_latency: stats.healthy_e2e,
        noisy_latency: None,
        priority_latency: None,
        webhook_ack_latency: Some(stats.webhook_http.clone()),
        rss_kib,
        counters,
        note: format!(
            "HTTP 200 ack p50/p99={}/{}, dup_turns={extra_dup_turns}",
            fmt_us(stats.webhook_http.p50_us),
            fmt_us(stats.webhook_http.p99_us)
        ),
    }
}
