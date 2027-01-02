//! Stage 4 T06 & D07 reproducible profiling harnesses for native Telegram and Discord SDKs.
//!
//! Measures each hot-path stage separately under identical durability and ACK guarantees:
//! - **T06 (Telegram)**:
//!   1. Durable SQLite polling ingress (`SqliteDurableHost` sync vs `AsyncSqliteDurableHost`
//!      group-commit under identical `WAL + PRAGMA synchronous = FULL` guarantees);
//!   2. Webhook JSON decode + routing + reply pipeline (`BotRouter` declarative vs `CommandTable`
//!      indexed vs `ManualPlugin`, verifying zero lost replies).
//! - **D07 (Discord)**:
//!   1. Gateway `INTERACTION_CREATE` decode (`InteractionEnvelope::from_json`);
//!   2. `DiscordRouter` matching + `WaitRegistry::try_fulfill` across 64 slash commands and
//!      component clicks over 4 concurrent shards;
//!   3. Multi-shard slow HTTP (`120ms` simulated callback RTT) with auto-defer watchdog,
//!      verifying `0` missed 3s deadlines, `0` duplicate initial callbacks, and separated
//!      Gateway/routing vs HTTP timings.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use relega_core::bot::{Bot, Change, Context, Plugin, Program as _, Provides};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{
    Command, Res, Router as BotRouter, Text, callback_prefix, command, text,
};
use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::client::{Client as DiscordClient, PreparedRequest, RawResponse, Transport};
use relega_discord::command::{CommandKind, CommandParseError, SlashCommandSpec, SlashCommands};
use relega_discord::custom_id::{CustomId, CustomIdError};
use relega_discord::prelude::*;
use relega_discord_types::{HttpMethod, Permissions};
use relega_sqlite::{AsyncSqliteDurableHost, GroupCommitConfig, SqliteDurableHost};
use relega_storage::{AdmitOutcome, AdmitRequest, DurableHost as _};
use relega_telegram_client::model::{CallbackQuery, Update};
use relega_telegram_client::requests::{AnswerCallbackQuery, SendMessage};
use relega_telegram_client::{
    Client as TgClient, ClientError as TgClientError, Execute as _, Transport as TgTransport,
};
use relega_telegram_types::target::ChatTarget;
use relega_tokio::{AckBoundary, Registry, SecretToken, WebhookConfig, WebhookHandle};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::task::yield_now;
use tokio::time::sleep;

// ---------------------------------------------------------------------------
// Statistics helper
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Percentiles {
    p50_us: f64,
    p99_us: f64,
    total_ms: f64,
    ops_per_sec: f64,
}

fn summarize_us(mut samples_us: Vec<f64>, total_elapsed: Duration) -> Percentiles {
    samples_us.sort_by(f64::total_cmp);
    let len = samples_us.len().max(1);
    let p50_idx = ((len - 1) * 50) / 100;
    let p99_idx = ((len - 1) * 99) / 100;
    let total_ms = total_elapsed.as_secs_f64() * 1_000.0;
    #[expect(clippy::cast_precision_loss, reason = "sample counts fit in f64")]
    let ops_per_sec = (samples_us.len() as f64) / total_elapsed.as_secs_f64().max(1e-9);
    Percentiles {
        p50_us: samples_us.get(p50_idx).copied().unwrap_or(0.0),
        p99_us: samples_us.get(p99_idx).copied().unwrap_or(0.0),
        total_ms,
        ops_per_sec,
    }
}

// ---------------------------------------------------------------------------
// T06: Telegram mock transport + durable polling & webhook profiling
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct BenchErr(&'static str);

impl fmt::Display for BenchErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Error for BenchErr {}

#[derive(Clone, Default)]
struct CountingTgTransport {
    sent: Arc<AtomicUsize>,
}

impl TgTransport for CountingTgTransport {
    type Error = BenchErr;

    fn post_json(
        &self,
        method: &str,
        _body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        self.sent.fetch_add(1, Ordering::Relaxed);
        ready(if method == "answerCallbackQuery" {
            Ok(br#"{"ok":true,"result":true}"#.to_vec())
        } else {
            Ok(
                br#"{"ok":true,"result":{"message_id":1,"date":1700000000,"chat":{"id":1,"type":"private"},"text":"pong"}}"#
                    .to_vec(),
            )
        })
    }
}

#[derive(Clone)]
struct TgDeps {
    api: TgClient<CountingTgTransport>,
}

impl Provides<TgClient<CountingTgTransport>> for TgDeps {
    fn provide(&self) -> &TgClient<CountingTgTransport> {
        &self.api
    }
}

async fn tg_on_cmd(
    _cmd: Command,
    Res(api): Res<TgClient<CountingTgTransport>>,
    target: Option<ChatTarget>,
) -> Result<Change<()>, TgClientError<BenchErr>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let _ = api.execute(SendMessage::to_target(&chat, "pong")).await?;
    Ok(Change::Handled)
}

async fn tg_on_text(
    _text: Text,
    Res(api): Res<TgClient<CountingTgTransport>>,
    target: Option<ChatTarget>,
) -> Result<Change<()>, TgClientError<BenchErr>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let _ = api.execute(SendMessage::to_target(&chat, "pong")).await?;
    Ok(Change::Handled)
}

async fn tg_on_callback(
    cb: CallbackQuery,
    Res(api): Res<TgClient<CountingTgTransport>>,
) -> Result<Change<()>, TgClientError<BenchErr>> {
    let _ = api.execute(AnswerCallbackQuery::new(cb.id)).await?;
    Ok(Change::Handled)
}

struct ManualTgPlugin;

impl Plugin<(), TgClientError<BenchErr>, TgDeps> for ManualTgPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, (), TgDeps>,
    ) -> Result<Change<()>, TgClientError<BenchErr>> {
        let api: &TgClient<CountingTgTransport> = ctx.deps.provide();
        if let Some(cb) = ctx.update.callback_query.as_deref() {
            if cb.data.as_deref().is_some_and(|d| d.starts_with("act:")) {
                let _ = api.execute(AnswerCallbackQuery::new(cb.id.clone())).await?;
                return Ok(Change::Handled);
            }
            return Ok(Change::Pass);
        }
        if let Some(msg) = ctx.update.message.as_deref()
            && msg.text.is_some()
        {
            let target = ChatTarget::new(msg.chat.id);
            let _ = api.execute(SendMessage::to_target(&target, "pong")).await?;
            return Ok(Change::Handled);
        }
        Ok(Change::Pass)
    }
}

fn sample_tg_update_bytes(update_id: i64, chat_id: i64, kind: usize) -> Vec<u8> {
    match kind % 3 {
        0 => serde_json::to_vec(&json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "date": 1_700_000_000,
                "chat": { "id": chat_id, "type": "private" },
                "from": { "id": chat_id, "is_bot": false, "first_name": "Ada" },
                "text": "/ping"
            }
        }))
        .expect("encode cmd"),
        1 => serde_json::to_vec(&json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "date": 1_700_000_000,
                "chat": { "id": chat_id, "type": "private" },
                "from": { "id": chat_id, "is_bot": false, "first_name": "Ada" },
                "text": "hello relega"
            }
        }))
        .expect("encode text"),
        _ => serde_json::to_vec(&json!({
            "update_id": update_id,
            "callback_query": {
                "id": format!("cb-{update_id}"),
                "from": { "id": chat_id, "is_bot": false, "first_name": "Ada" },
                "chat_instance": "bench",
                "data": format!("act:{update_id}")
            }
        }))
        .expect("encode callback"),
    }
}

async fn bench_sync_sqlite_polling_ingress(updates: usize, chats: i64) -> Percentiles {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("sync-polling.db");
    let host = Arc::new(SqliteDurableHost::open(&db_path).expect("open sqlite"));
    let payloads: Vec<(i64, i64, Vec<u8>)> = (1..=updates)
        .map(|i| {
            let uid = i64::try_from(i).expect("uid");
            let cid = (uid % chats) + 1;
            (uid, cid, sample_tg_update_bytes(uid, cid, i))
        })
        .collect();

    let started = Instant::now();
    let mut handles = Vec::with_capacity(updates);
    for (uid, cid, payload) in payloads {
        let host = Arc::clone(&host);
        handles.push(tokio::spawn(async move {
            let t0 = Instant::now();
            let outcome = host
                .admit(&AdmitRequest {
                    address: format!("tg:bench:{cid}"),
                    receipt_key: format!("tg:bench:{uid}"),
                    codec: String::from("telegram/update/v1"),
                    payload,
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: Some(uid),
                    source_stream: Some(String::from("bench:polling")),
                    inbox_capacity: 512,
                })
                .expect("sync admit");
            assert!(matches!(outcome, AdmitOutcome::Accepted { .. }));
            t0.elapsed().as_secs_f64() * 1_000_000.0
        }));
    }
    let mut samples = Vec::with_capacity(updates);
    for h in handles {
        samples.push(h.await.expect("join"));
    }
    host.confirm_source_offset("bench:polling", i64::try_from(updates + 1).expect("offset"))
        .expect("confirm offset");
    assert_eq!(
        host.confirmed_source_offset("bench:polling")
            .expect("read offset"),
        i64::try_from(updates + 1).expect("offset")
    );
    summarize_us(samples, started.elapsed())
}

async fn bench_async_sqlite_polling_ingress(updates: usize, chats: i64) -> Percentiles {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("async-polling.db");
    let host = Arc::new(
        AsyncSqliteDurableHost::open_with_config(
            &db_path,
            GroupCommitConfig::new().with_max_batch(64),
        )
        .expect("open async sqlite"),
    );
    let payloads: Vec<(i64, i64, Vec<u8>)> = (1..=updates)
        .map(|i| {
            let uid = i64::try_from(i).expect("uid");
            let cid = (uid % chats) + 1;
            (uid, cid, sample_tg_update_bytes(uid, cid, i))
        })
        .collect();

    let started = Instant::now();
    let mut handles = Vec::with_capacity(updates);
    for (uid, cid, payload) in payloads {
        let host = Arc::clone(&host);
        handles.push(tokio::spawn(async move {
            let t0 = Instant::now();
            let outcome = host
                .admit(&AdmitRequest {
                    address: format!("tg:bench:{cid}"),
                    receipt_key: format!("tg:bench:{uid}"),
                    codec: String::from("telegram/update/v1"),
                    payload,
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: Some(uid),
                    source_stream: Some(String::from("bench:polling")),
                    inbox_capacity: 512,
                })
                .await
                .expect("async admit");
            assert!(matches!(outcome, AdmitOutcome::Accepted { .. }));
            t0.elapsed().as_secs_f64() * 1_000_000.0
        }));
    }
    let mut samples = Vec::with_capacity(updates);
    for h in handles {
        samples.push(h.await.expect("join"));
    }
    host.confirm_source_offset("bench:polling", i64::try_from(updates + 1).expect("offset"))
        .await
        .expect("confirm offset");
    assert_eq!(
        host.confirmed_source_offset("bench:polling")
            .await
            .expect("read offset"),
        i64::try_from(updates + 1).expect("offset")
    );
    summarize_us(samples, started.elapsed())
}

async fn bench_webhook_plugin<P>(plugin: P, updates: usize, chats: i64) -> (Percentiles, usize)
where
    P: Plugin<(), TgClientError<BenchErr>, TgDeps> + Send + Sync + 'static,
{
    let transport = CountingTgTransport::default();
    let sent = Arc::clone(&transport.sent);
    let api = TgClient::new(transport);
    let program = Bot::new(TgDeps { api }).plugin(plugin);
    let actors = Registry::new(program, || ())
        .max_actors(256)
        .max_in_flight(1_024)
        .mailbox_capacity(1_024)
        .start()
        .expect("start registry");
    let config = WebhookConfig::new("https://bench.local", "/webhook")
        .secret_token(SecretToken::try_new("bench-secret-token").expect("secret"))
        .ack_boundary(AckBoundary::InMemory {
            allow_webhook_reply: false,
        });
    let handle = WebhookHandle::new(actors.clone(), config).expect("webhook handle");

    let payloads: Vec<Vec<u8>> = (1..=updates)
        .map(|i| {
            let uid = i64::try_from(i).expect("uid");
            let cid = (uid % chats) + 1;
            sample_tg_update_bytes(uid, cid, i)
        })
        .collect();

    let started = Instant::now();
    let mut samples = Vec::with_capacity(updates);
    for body in &payloads {
        let t0 = Instant::now();
        let resp = handle.handle_body(body).await;
        assert_eq!(resp.status, 200);
        samples.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    // Wait briefly until all background actor replies finish.
    let deadline = Instant::now() + Duration::from_secs(5);
    while sent.load(Ordering::Relaxed) < updates && Instant::now() < deadline {
        yield_now().await;
    }
    let elapsed = started.elapsed();
    let delivered = sent.load(Ordering::Relaxed);
    let _ = actors.shutdown(Duration::from_secs(2)).await;
    (summarize_us(samples, elapsed), delivered)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t06_profile_telegram_durable_polling_and_webhook_stages() {
    let updates = 256;
    let chats = 16;

    // 1. Durable SQLite polling ingress: BEFORE (sync SqliteDurableHost) vs AFTER (AsyncSqliteDurableHost group-commit).
    let mut sync_ops = Vec::new();
    let mut async_ops = Vec::new();
    for rep in 1..=3 {
        let before = bench_sync_sqlite_polling_ingress(updates, chats).await;
        let after = bench_async_sqlite_polling_ingress(updates, chats).await;
        sync_ops.push(before.ops_per_sec);
        async_ops.push(after.ops_per_sec);
        println!(
            "[T06 polling rep {rep}] sync_sqlite: {:.1} ops/s (p50={:.1}us, p99={:.1}us, total={:.2}ms) | async_group_commit: {:.1} ops/s (p50={:.1}us, p99={:.1}us, total={:.2}ms)",
            before.ops_per_sec,
            before.p50_us,
            before.p99_us,
            before.total_ms,
            after.ops_per_sec,
            after.p50_us,
            after.p99_us,
            after.total_ms,
        );
    }
    sync_ops.sort_by(f64::total_cmp);
    async_ops.sort_by(f64::total_cmp);
    let sync_med = sync_ops[1];
    let async_med = async_ops[1];
    println!(
        "[T06 polling MEDIAN] sync_sqlite={sync_med:.1} ops/s -> async_group_commit={async_med:.1} ops/s (speedup={:.2}x)",
        async_med / sync_med.max(1e-9)
    );
    assert!(
        async_med > sync_med,
        "group-commit AsyncSqliteDurableHost must beat blocking sync SqliteDurableHost under concurrent polling admission ({async_med:.1} vs {sync_med:.1} ops/s)"
    );

    // 2. Webhook hot path: declarative BotRouter vs CommandTable indexed vs ManualPlugin + pure JSON decode.
    let wh_updates = 600;
    let raw_updates: Vec<Vec<u8>> = (1..=wh_updates)
        .map(|i| {
            let uid = i64::try_from(i).expect("uid");
            sample_tg_update_bytes(uid, (uid % chats) + 1, i)
        })
        .collect();
    let t_parse = Instant::now();
    let mut parse_samples = Vec::with_capacity(wh_updates);
    for body in &raw_updates {
        let t0 = Instant::now();
        let u: Update = serde_json::from_slice(body).expect("parse update");
        assert!(u.update_id > 0);
        parse_samples.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    let parse_stats = summarize_us(parse_samples, t_parse.elapsed());
    println!(
        "[T06 webhook stage: json_decode] {:.1} ops/s (p50={:.2}us, p99={:.2}us, total={:.2}ms)",
        parse_stats.ops_per_sec, parse_stats.p50_us, parse_stats.p99_us, parse_stats.total_ms
    );

    for rep in 1..=3 {
        let decl_router = BotRouter::new()
            .on(command("ping"), tg_on_cmd)
            .on(text(), tg_on_text)
            .on(callback_prefix("act:"), tg_on_callback);
        let (decl_stats, decl_sent) = bench_webhook_plugin(decl_router, wh_updates, chats).await;
        assert_eq!(decl_sent, wh_updates, "zero lost webhook answers (decl)");

        let indexed_router = BotRouter::new()
            .on_commands(|t| t.on("ping", tg_on_cmd))
            .on(text(), tg_on_text)
            .on(callback_prefix("act:"), tg_on_callback);
        let (idx_stats, idx_sent) = bench_webhook_plugin(indexed_router, wh_updates, chats).await;
        assert_eq!(idx_sent, wh_updates, "zero lost webhook answers (indexed)");

        let (man_stats, man_sent) = bench_webhook_plugin(ManualTgPlugin, wh_updates, chats).await;
        assert_eq!(man_sent, wh_updates, "zero lost webhook answers (manual)");

        println!(
            "[T06 webhook rep {rep}] decl={:.1} ops/s (p99={:.1}us) | indexed={:.1} ops/s (p99={:.1}us) | manual={:.1} ops/s (p99={:.1}us)",
            decl_stats.ops_per_sec,
            decl_stats.p99_us,
            idx_stats.ops_per_sec,
            idx_stats.p99_us,
            man_stats.ops_per_sec,
            man_stats.p99_us,
        );
    }
}

// ---------------------------------------------------------------------------
// D07: Discord Gateway decode, 64-command router + WaitRegistry, slow HTTP
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct MockDiscordHttp {
    callback_delay: Duration,
    callbacks: Arc<AtomicUsize>,
    followups: Arc<AtomicUsize>,
}

impl MockDiscordHttp {
    fn new(callback_delay: Duration) -> Self {
        Self {
            callback_delay,
            callbacks: Arc::new(AtomicUsize::new(0)),
            followups: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Transport for MockDiscordHttp {
    type Error = BenchErr;

    async fn send(&self, request: PreparedRequest) -> Result<RawResponse, Self::Error> {
        let is_cb = request.path.contains("/interactions/") && request.path.ends_with("/callback");
        if is_cb {
            self.callbacks.fetch_add(1, Ordering::Relaxed);
            if !self.callback_delay.is_zero() {
                sleep(self.callback_delay).await;
            }
            return Ok(RawResponse {
                status: 204,
                body: Vec::new(),
            });
        }
        if request.path.contains("/webhooks/") && request.method != HttpMethod::Get {
            self.followups.fetch_add(1, Ordering::Relaxed);
            return Ok(RawResponse {
                status: 200,
                body: br#"{"id":"1","type":0,"content":"ok","channel_id":"888","author":{"id":"99999","username":"bot","discriminator":"0000","flags":0,"public_flags":0},"timestamp":"2026-12-25T12:00:00.000000+00:00","tts":false,"mention_everyone":false,"mentions":[],"mention_roles":[],"attachments":[],"embeds":[],"pinned":false,"flags":0,"components":[]}"#.to_vec(),
            });
        }
        Ok(RawResponse {
            status: 204,
            body: Vec::new(),
        })
    }
}

struct BenchSlash<const N: usize>;

impl<const N: usize> SlashCommands for BenchSlash<N> {
    fn command_specs() -> Vec<SlashCommandSpec> {
        vec![SlashCommandSpec {
            name: format!("cmd_{N}"),
            description: String::from("bench command"),
            kind: CommandKind::ChatInput,
            options: Vec::new(),
            default_member_permissions: None,
            integration_types: None,
            contexts: None,
            nsfw: false,
            name_localizations: BTreeMap::new(),
            description_localizations: BTreeMap::new(),
        }]
    }

    fn parse_interaction(
        _name: &str,
        _options: &[Value],
        _resolved: Option<&Value>,
    ) -> Result<Self, CommandParseError> {
        Ok(Self)
    }
}

struct BenchComp<const N: usize>;

impl<const N: usize> CustomId for BenchComp<N> {
    const PREFIX: &'static str = "btn";

    fn encode(&self) -> Result<String, CustomIdError> {
        Ok(format!("btn_{N}:1"))
    }

    fn decode(_raw: &str) -> Result<Self, CustomIdError> {
        Ok(Self)
    }

    fn matches(raw: &str) -> bool {
        raw.starts_with(&format!("btn_{N}:"))
    }
}

macro_rules! register_64_commands {
    ($router:ident, $($n:literal),+ $(,)?) => {
        $(
            let $router = $router.slash::<BenchSlash<$n>, _, _>(|ctx, _| async move {
                ctx.reply("ok").await
            });
        )+
    };
}

macro_rules! register_16_components {
    ($router:ident, $($n:literal),+ $(,)?) => {
        $(
            let $router = $router.component::<BenchComp<$n>, _, _>(|ctx, _| async move {
                ctx.reply("clicked").await
            });
        )+
    };
}

fn build_realistic_discord_router(auto_defer: Option<Duration>) -> DiscordRouter<MockDiscordHttp> {
    let router = DiscordRouter::<MockDiscordHttp>::new().auto_defer(auto_defer, false);
    register_64_commands!(
        router, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
        23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45,
        46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
    );
    register_16_components!(router, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
    router
}

fn slash_payload(id: u64, cmd_name: &str) -> Value {
    json!({
        "id": id.to_string(),
        "application_id": "99999",
        "type": 2,
        "token": format!("tok-{id}"),
        "guild_id": ((id % 4) + 1).to_string(),
        "channel_id": "888",
        "member": {
            "user": { "id": "42", "username": "nora", "bot": false },
            "permissions": Permissions::SEND_MESSAGES.bits().to_string(),
            "roles": []
        },
        "data": { "id": "1", "name": cmd_name, "type": 1 }
    })
}

fn component_payload(id: u64, custom_id: &str) -> Value {
    json!({
        "id": id.to_string(),
        "application_id": "99999",
        "type": 3,
        "token": format!("tok-{id}"),
        "guild_id": ((id % 4) + 1).to_string(),
        "channel_id": "888",
        "member": {
            "user": { "id": "42", "username": "nora", "bot": false },
            "permissions": Permissions::SEND_MESSAGES.bits().to_string(),
            "roles": []
        },
        "data": { "component_type": 2, "custom_id": custom_id }
    })
}

async fn run_d07_slow_http_multishard(shards: usize, slow_per_shard: usize) {
    let slow_total = shards * slow_per_shard;
    let router = Arc::new(build_realistic_discord_router(Some(Duration::from_millis(
        2_200,
    ))));
    let transport = MockDiscordHttp::new(Duration::from_millis(120));
    let callbacks = Arc::clone(&transport.callbacks);
    let client = Arc::new(DiscordClient::new(transport));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));

    let started = Instant::now();
    let mut shard_handles = Vec::with_capacity(shards);
    for shard_id in 0..shards {
        let router = Arc::clone(&router);
        let client = Arc::clone(&client);
        let cache = Arc::clone(&cache);
        shard_handles.push(tokio::spawn(async move {
            let mut futs = Vec::with_capacity(slow_per_shard);
            for i in 0..slow_per_shard {
                let id = u64::try_from(shard_id * 1_000 + i + 1).expect("id");
                let raw = slash_payload(id, "cmd_63");
                let router = Arc::clone(&router);
                let client = Arc::clone(&client);
                let cache = Arc::clone(&cache);
                futs.push(tokio::spawn(async move {
                    let t_gw = Instant::now();
                    let env = InteractionEnvelope::from_json(&raw).expect("decode");
                    let gw_us = t_gw.elapsed().as_secs_f64() * 1_000_000.0;

                    let t_http = Instant::now();
                    let out = router
                        .dispatch_interaction(client, cache, env)
                        .await
                        .expect("slow dispatch");
                    assert_eq!(out, RouteOutcome::Handled);
                    let http_ms = t_http.elapsed().as_secs_f64() * 1_000.0;
                    (gw_us, http_ms)
                }));
            }
            let mut res = Vec::with_capacity(slow_per_shard);
            for f in futs {
                res.push(f.await.expect("interaction join"));
            }
            res
        }));
    }
    let mut gw_samples = Vec::with_capacity(slow_total);
    let mut http_samples_us = Vec::with_capacity(slow_total);
    for sh in shard_handles {
        for (gw_us, http_ms) in sh.await.expect("shard join") {
            gw_samples.push(gw_us);
            http_samples_us.push(http_ms * 1_000.0);
        }
    }
    let wall = started.elapsed();
    let gw_stats = summarize_us(gw_samples, wall);
    let http_stats = summarize_us(http_samples_us, wall);
    let metrics = router.ack_metrics().snapshot();
    assert_eq!(
        callbacks.load(Ordering::Relaxed),
        slow_total,
        "exactly one initial callback per interaction across 4 shards (zero duplicates)"
    );
    assert_eq!(
        metrics.initial_responses_attempted,
        u64::try_from(slow_total).expect("u64")
    );
    assert_eq!(metrics.missed_deadlines, 0, "zero missed 3s deadlines");
    assert_eq!(metrics.unknown_acks, 0);
    println!(
        "[D07 stage C: 4-shard slow HTTP 120ms] gw_decode p99={:.2}us | http_ack p50={:.2}ms p99={:.2}ms | ack_within_3s=100% | missed_deadlines={} | duplicate_acks=0 | wall={:.2}ms",
        gw_stats.p99_us,
        http_stats.p50_us / 1_000.0,
        http_stats.p99_us / 1_000.0,
        metrics.missed_deadlines,
        wall.as_secs_f64() * 1_000.0,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d07_profile_discord_gateway_routing_and_slow_http_multishard() {
    let shards = 4usize;
    let per_shard = 1_000usize;
    let total = shards * per_shard;

    // 1. Stage A: Gateway INTERACTION_CREATE decode (tail slash command + component mix).
    let raw_head_slash: Vec<Value> = (0..total)
        .map(|i| slash_payload(u64::try_from(i + 1).expect("id"), "cmd_0"))
        .collect();
    let raw_slash: Vec<Value> = (0..total)
        .map(|i| slash_payload(u64::try_from(total + i + 1).expect("id"), "cmd_63"))
        .collect();
    let raw_comp: Vec<Value> = (0..total)
        .map(|i| component_payload(u64::try_from(total * 2 + i + 1).expect("id"), "btn_0:1"))
        .collect();

    let t_decode = Instant::now();
    let mut decode_us = Vec::with_capacity(total * 2);
    let head_slash_envs: Vec<InteractionEnvelope> = raw_head_slash
        .iter()
        .map(|raw| InteractionEnvelope::from_json(raw).expect("head slash decode"))
        .collect();
    let mut slash_envs = Vec::with_capacity(total);
    let mut comp_envs = Vec::with_capacity(total);
    for raw in &raw_slash {
        let t0 = Instant::now();
        slash_envs.push(InteractionEnvelope::from_json(raw).expect("slash decode"));
        decode_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    for raw in &raw_comp {
        let t0 = Instant::now();
        comp_envs.push(InteractionEnvelope::from_json(raw).expect("comp decode"));
        decode_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    let decode_stats = summarize_us(decode_us, t_decode.elapsed());
    println!(
        "[D07 stage A: gateway_decode] {:.1} ops/s (p50={:.2}us, p99={:.2}us, total={:.2}ms)",
        decode_stats.ops_per_sec, decode_stats.p50_us, decode_stats.p99_us, decode_stats.total_ms
    );

    // 2. Stage B: Router matching + WaitRegistry (fast zero-latency mock HTTP, 3 repeats).
    for rep in 1..=3 {
        let router = Arc::new(build_realistic_discord_router(None));
        let transport = MockDiscordHttp::new(Duration::ZERO);
        let callbacks = Arc::clone(&transport.callbacks);
        let client = Arc::new(DiscordClient::new(transport));
        let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));

        // Head slash command (cmd_0) vs Tail slash command (cmd_63) — proves O(1) lookup parity!
        let t_head = Instant::now();
        let mut head_us = Vec::with_capacity(total);
        for env in &head_slash_envs {
            let t0 = Instant::now();
            let out = router
                .dispatch_interaction(Arc::clone(&client), Arc::clone(&cache), env.clone())
                .await
                .expect("dispatch head slash");
            assert_eq!(out, RouteOutcome::Handled);
            head_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let head_stats = summarize_us(head_us, t_head.elapsed());

        // Tail slash command routing (cmd_63 is the 64th registered slash command!).
        let t_slash = Instant::now();
        let mut slash_us = Vec::with_capacity(total);
        for env in &slash_envs {
            let t0 = Instant::now();
            let out = router
                .dispatch_interaction(Arc::clone(&client), Arc::clone(&cache), env.clone())
                .await
                .expect("dispatch slash");
            assert_eq!(out, RouteOutcome::Handled);
            slash_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let slash_stats = summarize_us(slash_us, t_slash.elapsed());

        // Component routing hitting WaitRegistry::try_fulfill with 0 active waiters.
        let t_comp = Instant::now();
        let mut comp_us = Vec::with_capacity(total);
        for env in &comp_envs {
            let t0 = Instant::now();
            let out = router
                .dispatch_interaction(Arc::clone(&client), Arc::clone(&cache), env.clone())
                .await
                .expect("dispatch comp");
            assert_eq!(out, RouteOutcome::Handled);
            comp_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let comp_stats = summarize_us(comp_us, t_comp.elapsed());

        let metrics = router.ack_metrics().snapshot();
        assert_eq!(callbacks.load(Ordering::Relaxed), total * 3);
        assert_eq!(metrics.missed_deadlines, 0);
        assert_eq!(metrics.unknown_acks, 0);
        println!(
            "[D07 stage B rep {rep}] head_slash_0={:.1} ops/s (p50={:.2}us) | tail_slash_64={:.1} ops/s (p50={:.2}us, p99={:.2}us) | comp_wait_check={:.1} ops/s (p50={:.2}us, p99={:.2}us)",
            head_stats.ops_per_sec,
            head_stats.p50_us,
            slash_stats.ops_per_sec,
            slash_stats.p50_us,
            slash_stats.p99_us,
            comp_stats.ops_per_sec,
            comp_stats.p50_us,
            comp_stats.p99_us,
        );
    }

    // 3. Stage C: Multi-shard (4 shards) + Slow HTTP (120ms callback delay) with auto-defer watchdog.
    run_d07_slow_http_multishard(shards, 40).await;
}
