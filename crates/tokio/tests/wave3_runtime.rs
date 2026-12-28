//! Integration tests for Wave 3 runtime features:
//! - Auto-seeding `BotFullInfo` into `TurnScope` for `@bot` command filtering
//! - Automatic `paid_broadcast` (1000/s) lane in `RequestQueue`
//! - Checkpointed `Broadcast` + `broadcast_copy` + `KvBroadcastCheckpointStore` + `KvScheduleBackend`
//! - `resolve_managed_bot_token` + `MultiBotPolling`
//! - `MetricsSink` + client metrics + Grafana dashboard JSON parity

#![cfg(feature = "telegram")]

use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Program};
use relega_core::router::{Command, Router, Text, command, text};
use relega_core::session::by_chat;
use relega_telegram_client::managed_bot::{ManagedBotError, resolve_managed_bot_token};
use relega_telegram_client::model::{BotFullInfo, Update};
use relega_telegram_client::requests::SendMessage;
use relega_telegram_client::{ClientError, DynClient, Execute};
use relega_testing::factory::{Factory, bot as bot_fixture};
use relega_testing::mock::{self, error_response, ok_response};
use relega_tokio::broadcast::{
    BroadcastCheckpoint, BroadcastCheckpointError, BroadcastCheckpointStore, broadcast_copy,
    broadcast_text, fingerprint_recipients,
};
use relega_tokio::queue::{QueueConfig, RequestQueue};
use relega_tokio::{
    ActiveBot, BotId, MultiBotPolling, MultiBotPollingConfig, Registry, multi_bot_registry,
};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};

#[tokio::test]
async fn bot_full_info_auto_seeded_filters_group_commands_without_hardcoding() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_hook = Arc::clone(&hits);

    let router = Router::<(), String, ()>::new().on(command("ping"), move |_cmd: Command| {
        let hits = Arc::clone(&hits_hook);
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            Ok(Change::Handled)
        }
    });
    let program = Bot::new(()).plugin(router);
    let actors = Registry::new(program, || ()).start().expect("start");

    let mut info: BotFullInfo = bot_fixture(500);
    info.username = Some(String::from("my_bot"));
    info.active_usernames = Some(vec![String::from("my_bot"), String::from("my_alias_bot")]);
    actors.set_bot_info(info);

    let factory = Factory {
        chat_type: String::from("supergroup"),
        chat_id: -1001,
        ..Factory::default()
    };

    // Bare `/ping` -> matches
    let _ = actors
        .try_dispatch(factory.text(1, "/ping"))
        .expect("admit 1")
        .await;
    // `/ping@my_bot` -> matches automatically from seeded BotFullInfo!
    let _ = actors
        .try_dispatch(factory.text(2, "/ping@my_bot"))
        .expect("admit 2")
        .await;
    // `/ping@my_alias_bot` -> matches active_usernames!
    let _ = actors
        .try_dispatch(factory.text(3, "/ping@my_alias_bot"))
        .expect("admit 3")
        .await;
    // `/ping@other_bot` -> rejected!
    let _ = actors
        .try_dispatch(factory.text(4, "/ping@other_bot"))
        .expect("admit 4")
        .await;

    assert_eq!(hits.load(Ordering::SeqCst), 3);
}

#[tokio::test(start_paused = true)]
async fn request_queue_routes_paid_broadcast_to_high_throughput_lane() {
    let queue = RequestQueue::new(
        QueueConfig::telegram()
            .overall_rate(Some(2))
            .paid_broadcast_rate(1_000),
    );
    let (raw, calls) = mock::interactive_client();
    let client = raw.with_transformer(queue);

    // Send 10 paid broadcast messages to the SAME private chat; without the automatic
    // paid_broadcast lane, per-chat (1/s) and overall (2/s) caps would delay ~9 seconds.
    let started = Instant::now();
    for i in 0..10 {
        let _ = client
            .execute(SendMessage::new(42, format!("promo {i}")).allow_paid_broadcast(true))
            .await
            .expect("paid broadcast");
    }
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "paid broadcast unexpectedly throttled: {:?}",
        started.elapsed()
    );
    assert_eq!(calls.len(), 10);
}

#[derive(Clone, Default)]
struct MemCkptStore {
    lock: Arc<Mutex<Option<String>>>,
    ckpt: Arc<Mutex<Option<BroadcastCheckpoint>>>,
}

impl BroadcastCheckpointStore for MemCkptStore {
    fn try_lock<'a>(
        &'a self,
        _id: &'a str,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>> {
        let mut guard = self.lock.lock().expect("lock");
        let acquired = if guard.is_none() {
            *guard = Some(owner.to_owned());
            true
        } else {
            false
        };
        Box::pin(async move { Ok(acquired) })
    }

    fn load<'a>(
        &'a self,
        _id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<BroadcastCheckpoint>, String>> + Send + 'a>>
    {
        let ckpt = self.ckpt.lock().expect("ckpt").clone();
        Box::pin(async move { Ok(ckpt) })
    }

    fn save<'a>(
        &'a self,
        _id: &'a str,
        checkpoint: &'a BroadcastCheckpoint,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        *self.ckpt.lock().expect("ckpt") = Some(checkpoint.clone());
        Box::pin(async move { Ok(()) })
    }

    fn release<'a>(
        &'a self,
        _id: &'a str,
        owner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        let mut guard = self.lock.lock().expect("lock");
        if guard.as_deref() == Some(owner) {
            *guard = None;
        }
        Box::pin(async move { Ok(()) })
    }
}

#[tokio::test]
async fn checkpointed_broadcast_resumes_validates_fingerprint_and_copies() {
    let recipients = vec![10, 20, 30, 40];
    let store = MemCkptStore::default();
    // Pre-seed checkpoint as if a crash happened after delivering index 0 and 1.
    *store.ckpt.lock().expect("ckpt") = Some(BroadcastCheckpoint {
        fingerprint: fingerprint_recipients(&recipients),
        next_index: 2,
        sent: 2,
        blocked: Vec::new(),
        failed: 0,
        retried_429: 0,
    });

    // 1. Wrong recipient list fails with RecipientListMismatch!
    let (c_bad, _) = mock::interactive_client();
    let mismatch = broadcast_text(c_bad, [10, 20, 99], "hi")
        .checkpoint(store.clone(), "camp-1")
        .run_checked()
        .await
        .expect_err("fingerprint mismatch must fail");
    assert!(matches!(
        mismatch,
        BroadcastCheckpointError::RecipientListMismatch { .. }
    ));

    // 2. Concurrent lock held fails with AlreadyRunning!
    *store.lock.lock().expect("lock") = Some(String::from("other-worker"));
    let (c_locked, _) = mock::interactive_client();
    let locked = broadcast_text(c_locked, recipients.clone(), "hi")
        .checkpoint(store.clone(), "camp-1")
        .run_checked()
        .await
        .expect_err("locked broadcast must fail");
    assert!(matches!(
        locked,
        BroadcastCheckpointError::AlreadyRunning { .. }
    ));
    *store.lock.lock().expect("lock") = None;

    // 3. Matching list resumes from index 2 -> sends ONLY to 30 and 40!
    let (client, calls) = mock::interactive_client();
    let report = broadcast_text(client, recipients, "hello")
        .rate(100, Duration::from_secs(1))
        .checkpoint(store.clone(), "camp-1")
        .checkpoint_every(1)
        .run_checked()
        .await
        .expect("resume succeeds");
    assert_eq!(report.sent.len(), 2);
    let sent_chats: Vec<i64> = calls
        .snapshot()
        .iter()
        .filter_map(|c| c.body["chat_id"].as_i64())
        .collect();
    assert_eq!(sent_chats, [30, 40]);
    assert_eq!(
        store
            .ckpt
            .lock()
            .expect("ckpt")
            .as_ref()
            .map(|c| c.next_index),
        Some(4)
    );
    assert!(store.lock.lock().expect("lock").is_none());

    // 4. `broadcast_copy` shortcut uses `copyMessage`.
    let (copy_client, copy_calls) = mock::interactive_client();
    let copy_report = broadcast_copy(copy_client, [1, 2], -100, 77)
        .rate(100, Duration::from_secs(1))
        .run()
        .await;
    assert_eq!(copy_report.sent.len(), 2);
    assert!(
        copy_calls
            .snapshot()
            .iter()
            .all(|c| c.method == "copyMessage")
    );
    assert_eq!(copy_calls.snapshot()[0].body["from_chat_id"], -100);
    assert_eq!(copy_calls.snapshot()[0].body["message_id"], 77);
}

#[tokio::test]
async fn managed_bot_token_validation_and_multi_bot_polling() {
    let (client, _) = mock::interactive_client();
    let token = resolve_managed_bot_token(&client, 777)
        .await
        .expect("valid managed token");
    assert_eq!(token, "777:MOCK_MANAGED_BOT_TOKEN");

    // Mismatched bot ID in token must be rejected!
    let (bad_client, _) =
        mock::routed_client([("getManagedBotToken", ok_response(json!("999:WRONG_BOT_ID")))]);
    let err = resolve_managed_bot_token(&bad_client, 777)
        .await
        .expect_err("mismatched bot id");
    assert!(matches!(
        err,
        ManagedBotError::BotIdMismatch {
            expected: 777,
            actual: 999
        }
    ));

    // MultiBotPolling dynamically adds and removes a bot sharing one Registry.
    let delivered = Arc::new(AtomicUsize::new(0));
    let delivered_hook = Arc::clone(&delivered);
    let router =
        Router::<(), String, ()>::new().on(text(), move |msg: Text, bot: ActiveBot<DynClient>| {
            let delivered = Arc::clone(&delivered_hook);
            async move {
                assert_eq!(bot.bot_id(), BotId(88));
                let _ = bot
                    .execute(SendMessage::new(42, format!("echo:{}", msg.0)))
                    .await
                    .map_err(|err| err.to_string())?;
                delivered.fetch_add(1, Ordering::SeqCst);
                Ok(Change::Handled)
            }
        });
    let actors = multi_bot_registry(Bot::new(()).plugin(router), || ())
        .start()
        .expect("start");
    let polling = MultiBotPolling::new(
        actors,
        by_chat,
        MultiBotPollingConfig {
            timeout_secs: 0,
            interval: Duration::from_millis(5),
            ..MultiBotPollingConfig::default()
        },
    )
    .expect("polling");

    let sent_once = Arc::new(AtomicUsize::new(0));
    let sent_hook = Arc::clone(&sent_once);
    let (bot_client, bot_calls) = mock::stateful_client(move |call, idx| {
        if call.method == "getUpdates" {
            if sent_hook.fetch_add(1, Ordering::SeqCst) == 0 {
                let u: Update = Factory::default().text(1, "from polling");
                return ok_response(json!([u]));
            }
            return ok_response(json!([]));
        }
        mock::interactive_response(call, idx)
    });
    polling.add_bot(BotId(88), bot_client.into_dyn(), None);
    assert_eq!(polling.bot_ids(), [BotId(88)]);

    for _ in 0..100 {
        if delivered.load(Ordering::SeqCst) >= 1 {
            break;
        }
        sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(delivered.load(Ordering::SeqCst), 1);
    assert!(
        bot_calls
            .snapshot()
            .iter()
            .any(|c| c.method == "sendMessage" && c.body["text"] == "echo:from polling")
    );
    assert!(polling.remove_bot(BotId(88)));
    assert!(!polling.remove_bot(BotId(88)));
    assert!(polling.shutdown(Duration::from_secs(2)).await);
}

#[cfg(feature = "storage")]
#[tokio::test]
async fn storage_feature_kv_broadcast_checkpoint_and_schedule_backend() {
    use std::collections::BTreeSet;

    use relega_storage::{ManualClock, MemoryStore, SystemClock};
    use relega_tokio::jobs::ScheduleBackend;
    use relega_tokio::{KvBroadcastCheckpointStore, KvScheduleBackend};

    let kv = MemoryStore::new(SystemClock);
    let ckpt_store = KvBroadcastCheckpointStore::new(kv.clone());
    let (client, calls) = mock::interactive_client();

    let report = broadcast_text(client, [101, 102, 103], "kv-backed")
        .rate(100, Duration::from_secs(1))
        .checkpoint(ckpt_store.clone(), "kv-job-1")
        .run_checked()
        .await
        .expect("kv checkpoint broadcast");
    assert_eq!(report.sent.len(), 3);
    assert_eq!(calls.len(), 3);

    // Re-running with the same ID and list sends ZERO duplicates!
    let (client2, calls2) = mock::interactive_client();
    let report2 = broadcast_text(client2, [101, 102, 103], "kv-backed")
        .rate(100, Duration::from_secs(1))
        .checkpoint(ckpt_store, "kv-job-1")
        .run_checked()
        .await
        .expect("idempotent resume");
    assert!(report2.sent.is_empty());
    assert!(calls2.is_empty());

    // KvScheduleBackend round-trip.
    let clock = ManualClock::new(1_000);
    let sched = KvScheduleBackend::with_clock(MemoryStore::new(clock.clone()), clock.clone());
    let generation = sched
        .upsert_job("j1", "chat:1", "remind", b"payload", 2_000, None)
        .await
        .expect("upsert");
    assert_eq!(generation, 1);
    let pending = sched.list_pending().await.expect("list");
    assert_eq!(pending.len(), 1);
    clock.advance(Duration::from_millis(1_500));
    let known = BTreeSet::from([String::from("remind")]);
    let claimed = sched
        .claim_due("j1", 1, 2_000, &known)
        .await
        .expect("claim");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].payload, b"payload");
}

#[cfg(feature = "metrics")]
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises every RuntimeEvent variant against MetricsSink and validates every metric in relega.json"
)]
fn grafana_dashboard_metric_names_match_emitted_client_and_runtime_metrics() {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    use relega_telegram_client::metrics_hook::CLIENT_METRIC_NAMES;
    use relega_tokio::{
        ActorExitReason, JobOutcomeKind, RejectReason, ShutdownPhase, TurnOutcomeKind,
    };
    use relega_tokio::{MetricsSink, RUNTIME_METRIC_NAMES, RuntimeEvent, TelemetrySink};

    // Exercise MetricsSink across all RuntimeEvent variants (never panics).
    let sink = MetricsSink::new();
    for event in [
        RuntimeEvent::ActorSpawned { active_actors: 1 },
        RuntimeEvent::ActorExited {
            reason: ActorExitReason::Idle,
            active_actors: 0,
        },
        RuntimeEvent::ActorPanicked {
            restarts_in_window: 1,
            max_restarts: 3,
        },
        RuntimeEvent::ActorQuarantined {
            restarts_in_window: 4,
            max_restarts: 3,
            window: Duration::from_secs(60),
        },
        RuntimeEvent::AdmissionRejected {
            reason: RejectReason::Full,
            in_flight: 10,
            limit: 10,
        },
        RuntimeEvent::MailboxOverflow {
            dropped: true,
            coalesced: false,
        },
        RuntimeEvent::TurnStarted {
            in_flight: 1,
            queue_depth: 0,
            queue_wait: Duration::from_millis(1),
        },
        RuntimeEvent::TurnSlow {
            elapsed: Duration::from_secs(2),
            route: Some(String::from("cmd/slow")),
        },
        RuntimeEvent::TurnFinished {
            outcome: TurnOutcomeKind::Handled,
            duration: Duration::from_millis(5),
            queue_wait: Duration::from_millis(1),
            in_flight: 0,
        },
        RuntimeEvent::CommitHookFailed { rolled_back: true },
        RuntimeEvent::AdminMutation {
            action: "state_patch",
        },
        RuntimeEvent::InitFailed { timed_out: false },
        RuntimeEvent::Shutdown {
            phase: ShutdownPhase::Completed,
            remaining_in_flight: 0,
        },
        RuntimeEvent::JobStarted { active_jobs: 1 },
        RuntimeEvent::JobFinished {
            outcome: JobOutcomeKind::Succeeded,
            context_attempts: 1,
            duration: Duration::from_millis(2),
        },
        RuntimeEvent::WebhookOutcome {
            status_code: 200,
            duplicate: false,
            used_reply: false,
        },
        RuntimeEvent::WaitTimedOut,
        RuntimeEvent::WaitCancelled,
    ] {
        sink.on_event(&event);
    }

    // Parse `examples/grafana/relega.json` and assert 100% parity between emitted names and dashboard PromQL!
    let json_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("repo root")
        .join("examples/grafana/relega.json");
    let raw = fs::read_to_string(&json_path).expect("read grafana dashboard");
    let doc: Value = serde_json::from_str(&raw).expect("valid grafana json");

    let mut dashboard_metrics = BTreeSet::new();
    let panels = doc["panels"].as_array().expect("panels array");
    for panel in panels {
        for target in panel["targets"].as_array().expect("targets array") {
            let expr = target["expr"].as_str().expect("expr string");
            let mut rest = expr;
            while let Some(pos) = rest.find("relega_") {
                let tail = &rest[pos..];
                let end = tail
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(tail.len());
                let raw_name = &tail[..end];
                let base_name = raw_name.strip_suffix("_bucket").unwrap_or(raw_name);
                dashboard_metrics.insert(base_name.to_owned());
                rest = &tail[end..];
            }
        }
    }

    let expected_metrics: BTreeSet<String> = CLIENT_METRIC_NAMES
        .iter()
        .chain(RUNTIME_METRIC_NAMES.iter())
        .map(|s| (*s).to_owned())
        .collect();

    assert_eq!(dashboard_metrics, expected_metrics);
}

#[cfg(feature = "metrics")]
#[tokio::test]
async fn client_metrics_records_success_and_flood_wait_without_panicking() {
    let (ok_client, _) = mock::interactive_client();
    let _ = ok_client
        .execute(SendMessage::new(1, "ok"))
        .await
        .expect("send ok");

    let (flood_client, _) = mock::routed_client([(
        "sendMessage",
        json!({
            "ok": false,
            "error_code": 429,
            "description": "Too Many Requests: retry after 3",
            "parameters": { "retry_after": 3 }
        }),
    )]);
    let err = flood_client
        .execute(SendMessage::new(1, "throttled"))
        .await
        .expect_err("expected 429");
    assert!(matches!(err, ClientError::Telegram { code: 429, .. }));

    let _ = error_response(400, "unused helper check");
}
