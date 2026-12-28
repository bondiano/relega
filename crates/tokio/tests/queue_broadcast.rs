//! Virtual-clock Tokio tests covering outbound request queuing, rate pacing, and broadcasts.

use std::future::ready;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_telegram_client::requests::{GetUpdates, SendMessage, SendPhoto};
use relega_telegram_client::retry::RetryPolicy;
use relega_telegram_client::{
    Client, ClientError, Execute, InputFile, Multipart, Request, Transport,
};
use relega_tokio::broadcast::{Broadcast, BroadcastHandle, broadcast_text};
use relega_tokio::queue::{Pacing, PerChatLimits, QueueConfig, QueueRule, RequestQueue};
use relega_tokio::{Registry, TokioSleeper};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::yield_now;
use tokio::time::{Instant, advance, sleep};

fn ok_message(id: i64) -> Vec<u8> {
    json!({
        "ok": true,
        "result": {"message_id": id, "date": 1, "chat": {"id": 1, "type": "private"}}
    })
    .to_string()
    .into_bytes()
}

fn tg_error(code: i64, description: &str, retry_after: Option<i64>) -> Vec<u8> {
    let mut body = json!({
        "ok": false,
        "error_code": code,
        "description": description
    });
    if let Some(secs) = retry_after {
        body["parameters"] = json!({"retry_after": secs});
    }
    body.to_string().into_bytes()
}

type RequestLog = Vec<(&'static str, Duration, Value)>;
type BoxResp = Pin<Box<dyn Future<Output = io::Result<Vec<u8>>> + Send>>;
type HandlerFn = dyn Fn(&'static str, Value) -> BoxResp + Send + Sync;

#[derive(Clone)]
struct TimedTransport {
    origin: Instant,
    log: Arc<Mutex<RequestLog>>,
    handler: Arc<HandlerFn>,
}

impl TimedTransport {
    fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(&'static str, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = io::Result<Vec<u8>>> + Send + 'static,
    {
        Self {
            origin: Instant::now(),
            log: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(move |method, value| Box::pin(handler(method, value))),
        }
    }

    fn log(&self) -> RequestLog {
        self.log.lock().expect("log").clone()
    }
}

impl Transport for TimedTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> + Send {
        let elapsed = self.origin.elapsed();
        let value: Value = serde_json::from_slice(&body).expect("json");
        self.log
            .lock()
            .expect("log")
            .push((method, elapsed, value.clone()));
        (self.handler)(method, value)
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = io::Result<Vec<u8>>> + Send> {
        let elapsed = self.origin.elapsed();
        let value: Value = serde_json::from_slice(&form.parameters).expect("params");
        self.log
            .lock()
            .expect("log")
            .push((method, elapsed, value.clone()));
        Some((self.handler)(method, value))
    }
}

#[tokio::test(start_paused = true)]
async fn enforces_30_per_sec_overall_100_concurrent_1_per_sec_private_20_per_min_group_and_idle_eviction()
 {
    // 1. 30/s overall across distinct private chats; 31st waits until 1000ms.
    let t = TimedTransport::new(|_: &'static str, _: Value| ready(Ok(ok_message(1))));
    let api = Client::new(t.clone()).with_transformer(RequestQueue::new(QueueConfig::telegram()));
    let mut handles = Vec::new();
    for i in 1..=31_i64 {
        let c = api.clone();
        handles.push(tokio::spawn(async move {
            c.execute(SendMessage::new(i, "burst")).await.expect("sent");
        }));
    }
    for h in handles {
        h.await.expect("join");
    }
    let log = t.log();
    assert_eq!(log.len(), 31);
    assert!(log[..30].iter().all(|(_, at, _)| *at == Duration::ZERO));
    assert!(log[30].1 >= Duration::from_secs(1));

    // 2. Private chat: 1/s (including multipart SendPhoto!); Group chat: 20/min; @username: global only.
    let t = TimedTransport::new(|_: &'static str, _: Value| ready(Ok(ok_message(1))));
    let queue = RequestQueue::new(QueueConfig::telegram());
    let api = Client::new(t.clone()).with_transformer(queue.clone());

    // Two messages to same private chat (one JSON, one multipart) -> 2nd waits 1s.
    let start = Instant::now();
    api.execute(SendPhoto::new(500, InputFile::bytes("a.jpg", [1, 2])))
        .await
        .expect("private 1");
    assert_eq!(start.elapsed(), Duration::ZERO);
    api.execute(SendMessage::new(500, "second"))
        .await
        .expect("private 2");
    assert!(start.elapsed() >= Duration::from_secs(1));

    // 21 messages to same group (-100) -> first 20 at t=1s, 21st waits 60s.
    let group_start = Instant::now();
    for i in 0..21 {
        api.execute(SendMessage::new(-100, format!("g{i}")))
            .await
            .expect("group msg");
    }
    assert!(group_start.elapsed() >= Duration::from_secs(60));

    // @username skips per-chat limits and sends 5 immediately under global limit.
    let rules_before = queue.active_chat_rules();
    let user_start = Instant::now();
    for i in 0..5 {
        api.execute(SendMessage::new("@public_channel", format!("u{i}")))
            .await
            .expect("username");
    }
    assert_eq!(user_start.elapsed(), Duration::ZERO);
    assert_eq!(queue.active_chat_rules(), rules_before);

    // Inactive per-chat rules are evicted after 60s.
    advance(Duration::from_secs(61)).await;
    assert_eq!(queue.active_chat_rules(), 0);
}

#[tokio::test(start_paused = true)]
async fn enforces_100_concurrent_in_flight_limit() {
    // Up to 100 concurrent in-flight; 101st waits until one releases.
    let release = Arc::new(Notify::new());
    let release_ref = release.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let active_ref = active.clone();
    let t_conc = TimedTransport::new(move |_: &'static str, _: Value| {
        let rel = release_ref.clone();
        let act = active_ref.clone();
        async move {
            act.fetch_add(1, Ordering::SeqCst);
            rel.notified().await;
            act.fetch_sub(1, Ordering::SeqCst);
            Ok(ok_message(1))
        }
    });
    let q_conc = RequestQueue::new(
        QueueConfig::telegram()
            .overall_rate(None)
            .per_chat(None)
            .rules([]),
    );
    let api_conc = Client::new(t_conc).with_transformer(q_conc.clone());
    let mut conc_handles = Vec::new();
    for i in 0..101 {
        let c = api_conc.clone();
        conc_handles.push(tokio::spawn(async move {
            c.execute(SendMessage::new(i, "conc")).await.expect("ok");
        }));
    }
    for _ in 0..10 {
        yield_now().await;
    }
    assert_eq!(q_conc.in_flight(), 100);
    assert_eq!(q_conc.len(), 1);
    assert!(q_conc.is_overheated());
    release.notify_waiters();
    for _ in 0..5 {
        yield_now().await;
    }
    release.notify_waiters();
    for h in conc_handles {
        h.await.expect("conc join");
    }
    assert_eq!(q_conc.in_flight(), 0);
    assert_eq!(q_conc.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn get_updates_bypasses_queue_slow_request_does_not_block_and_panic_or_shutdown_cleans_up() {
    let gate = Arc::new(Notify::new());
    let gate_ref = gate.clone();
    let t = TimedTransport::new(move |method: &'static str, body: Value| {
        let g = gate_ref.clone();
        async move {
            if method == "getUpdates" {
                return Ok(r#"{"ok":true,"result":[]}"#.as_bytes().to_vec());
            }
            if body["text"] == "slow" {
                g.notified().await;
            }
            Ok(ok_message(1))
        }
    });
    let config = QueueConfig::telegram()
        .max_concurrent(Some(2))
        .max_queue_size(Some(1))
        .overall_rate(Some(30));
    let queue = RequestQueue::new(config);
    let api = Client::new(t).with_transformer(queue.clone());

    // Start 1 slow request (holds 1 of 2 concurrency slots).
    let slow_api = api.clone();
    let slow_task =
        tokio::spawn(async move { slow_api.execute(SendMessage::new(1, "slow")).await });
    yield_now().await;
    assert_eq!(queue.in_flight(), 1);

    // Fast request succeeds immediately while slow request is in flight (scheduler not blocked!).
    let fast_start = Instant::now();
    api.execute(SendMessage::new(2, "fast"))
        .await
        .expect("fast ok");
    assert_eq!(fast_start.elapsed(), Duration::ZERO);

    // Occupy 2nd concurrency slot with another slow request + fill max_queue_size (1 waiter).
    let slow2 = tokio::spawn({
        let c = api.clone();
        async move { c.execute(SendMessage::new(3, "slow")).await }
    });
    yield_now().await;
    assert_eq!(queue.in_flight(), 2);

    let waiter = tokio::spawn({
        let c = api.clone();
        async move { c.execute(SendMessage::new(4, "queued")).await }
    });
    yield_now().await;
    assert_eq!(queue.len(), 1);

    // Next queued send is rejected immediately with QueueFull.
    let full_err = api
        .execute(SendMessage::new(5, "overflow"))
        .await
        .expect_err("queue full");
    assert!(matches!(
        full_err,
        ClientError::QueueFull {
            method: "sendMessage"
        }
    ));

    // `getUpdates` STILL bypasses the full, saturated queue immediately!
    let updates = api
        .execute(GetUpdates::new())
        .await
        .expect("getUpdates bypassed");
    assert!(updates.is_empty());

    // Shutdown wakes waiting request with QueueClosed!
    queue.shutdown();
    let closed_err = waiter.await.expect("waiter join").expect_err("closed");
    assert!(matches!(
        closed_err,
        ClientError::QueueClosed {
            method: "sendMessage"
        }
    ));

    gate.notify_waiters();
    slow_task.await.expect("slow1").expect("ok");
    slow2.await.expect("slow2").expect("ok");
}

#[tokio::test(start_paused = true)]
async fn panic_while_holding_permit_releases_concurrency_slot() {
    // Panic while holding a permit MUST release the concurrency slot!
    let panic_queue = RequestQueue::new(
        QueueConfig::telegram()
            .max_concurrent(Some(1))
            .overall_rate(None)
            .per_chat(None),
    );
    let pq = panic_queue.clone();
    let panicking = tokio::spawn(async move {
        let _permit = pq.acquire(None, None).await.expect("permit");
        panic!("intentional worker panic");
    });
    assert!(panicking.await.is_err());
    assert_eq!(
        panic_queue.in_flight(),
        0,
        "panic must release concurrency permit"
    );
    let _next = panic_queue
        .acquire(None, None)
        .await
        .expect("slot recovered");
}

#[tokio::test(start_paused = true)]
async fn two_priorities_preserve_interactive_reserve_and_queued_shares_retry_policy() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_ref = attempts.clone();
    let t = TimedTransport::new(move |method: &'static str, _: Value| {
        let count = attempts_ref.fetch_add(1, Ordering::SeqCst);
        if method == "sendMessage" && count == 0 {
            ready(Ok(tg_error(429, "Too Many Requests", Some(1))))
        } else {
            ready(Ok(ok_message(1)))
        }
    });
    let config = QueueConfig::telegram()
        .rules([
            QueueRule::new("interactive", 30, Duration::from_secs(1), 1),
            QueueRule::new("bulk", 30, Duration::from_secs(1), 10),
        ])
        .overall_rate(Some(30))
        .per_chat(None);
    let api = Client::new(t.clone())
        .with_retry(RetryPolicy::telega().with_jitter(false), TokioSleeper)
        .with_transformer(RequestQueue::new(config));

    // First call triggers shared RetryPolicy (429 retry_after=1s -> succeeds on attempt 2).
    api.execute_with_rule("interactive", SendMessage::new(1, "retry-test"))
        .await
        .expect("retried inside queue");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    // Advance past 1s window to start clean.
    advance(Duration::from_secs(2)).await;

    // Saturate bulk rule (can spend at most 30 - 6 = 24 slots in the current second).
    let base = Instant::now();
    let mut bulk_tasks = Vec::new();
    for i in 1..=26_i64 {
        let c = api.clone();
        bulk_tasks.push(tokio::spawn(async move {
            c.execute(SendMessage::new(i, "bulk").with_rule("bulk"))
                .await
                .expect("bulk");
            base.elapsed()
        }));
    }
    for _ in 0..5 {
        yield_now().await;
    }
    // While 2 bulk sends are waiting for the next second, an interactive reply uses the 6-slot reserve at 0ms!
    let interactive_start = Instant::now();
    api.execute_with_rule("interactive", SendMessage::new(999, "reply"))
        .await
        .expect("interactive");
    assert_eq!(
        interactive_start.elapsed(),
        Duration::ZERO,
        "interactive reserve must admit immediately under bulk saturation"
    );

    let mut times = Vec::new();
    for task in bulk_tasks {
        times.push(task.await.expect("bulk join"));
    }
    let immediate_bulk = times.iter().filter(|t| **t == Duration::ZERO).count();
    let delayed_bulk = times
        .iter()
        .filter(|t| **t >= Duration::from_secs(1))
        .count();
    assert_eq!(immediate_bulk, 24);
    assert_eq!(delayed_bulk, 2);
}

#[tokio::test(start_paused = true)]
async fn broadcast_profile_25_per_sec_cancel_lazy_source_and_bounded_single_429_retry() {
    // 1. Default 25/sec pacing + blocked/failed classification + single accounted 429 retry + upper bound!
    let attempts_429_once = Arc::new(AtomicUsize::new(0));
    let attempts_429_twice = Arc::new(AtomicUsize::new(0));
    let once_ref = attempts_429_once.clone();
    let twice_ref = attempts_429_twice.clone();

    let t = TimedTransport::new(move |_: &'static str, body: Value| {
        let chat = body["chat_id"].as_i64().expect("chat_id");
        let reply = match chat {
            2 => tg_error(403, "Forbidden: bot was blocked by the user", None),
            3 => tg_error(403, "Forbidden: user is deactivated", None),
            4 => tg_error(400, "Bad Request: chat not found", None),
            // Fails once with 429 (retry_after 120 > client max_retry_after 60 -> bubbles to broadcast!),
            // then succeeds on broadcast's single next-window retry.
            5 => {
                if once_ref.fetch_add(1, Ordering::SeqCst) == 0 {
                    tg_error(429, "Too Many Requests", Some(120))
                } else {
                    ok_message(5)
                }
            }
            // Repeated 429 on BOTH initial call and broadcast retry -> must stop after 1 retry and land in failed!
            6 => {
                twice_ref.fetch_add(1, Ordering::SeqCst);
                tg_error(429, "Too Many Requests", Some(120))
            }
            _ => ok_message(chat),
        };
        ready(Ok(reply))
    });
    let api = Client::new(t).with_retry(RetryPolicy::telega(), TokioSleeper);

    let recipients: Vec<i64> = (1..=30).collect();
    let report = broadcast_text(api.clone(), recipients, "News").run().await;

    assert!(!report.cancelled);
    assert_eq!(report.blocked, [2, 3, 4]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, 6);
    assert_eq!(report.sent.len(), 26); // 30 - 3 blocked - 1 failed (chat 5 succeeded on retry!)
    assert_eq!(report.retried_429, 2); // chat 5 retried once + chat 6 retried once
    assert_eq!(attempts_429_once.load(Ordering::SeqCst), 2);
    assert_eq!(
        attempts_429_twice.load(Ordering::SeqCst),
        2,
        "repeated 429 must be bounded to exactly 1 broadcast retry"
    );
    // 25/sec + two 1s 429 window waits + rollover for >25 sends -> >= 2s elapsed on virtual clock.
    assert!(report.duration >= Duration::from_secs(2));

    // 2. Managed background broadcast (`Broadcast::start` -> progress / cancel / wait) on lazy iterator.
    let pulled = Arc::new(AtomicUsize::new(0));
    let pulled_ref = pulled.clone();
    let t_bg = TimedTransport::new(|_: &'static str, _: Value| ready(Ok(ok_message(1))));
    let api_bg = Client::new(t_bg);
    let lazy_ids = (1..=1000_i64).inspect(move |_| {
        pulled_ref.fetch_add(1, Ordering::SeqCst);
    });
    let handle = Broadcast::from_iter(api_bg, lazy_ids, |c, id| async move {
        c.execute(SendMessage::new(id, "bg")).await
    })
    .start()
    .expect("start broadcast");

    // Let the first 25 burst complete, then broadcast sleeps waiting for next second window.
    for _ in 0..40 {
        yield_now().await;
    }
    let snap = handle.progress();
    assert_eq!(snap.total, None);
    assert_eq!(snap.done, snap.sent + snap.blocked + snap.failed);
    assert_eq!(snap.done, 25);

    handle.cancel();
    let final_report = handle.wait().await;
    assert!(final_report.cancelled);
    assert_eq!(final_report.sent.len(), 25);
    assert_eq!(
        pulled.load(Ordering::SeqCst),
        25,
        "cancelling must not pull any remaining recipients from the lazy iterator"
    );
}

#[tokio::test(start_paused = true)]
async fn broadcast_from_chunks_tracks_monotonic_progress_with_unknown_total() {
    let pulled = Arc::new(AtomicUsize::new(0));
    let pulled_ref = pulled.clone();
    let t = TimedTransport::new(|_: &'static str, _: Value| ready(Ok(ok_message(1))));
    let api = Client::new(t);

    let seen_progress = Arc::new(Mutex::new(Vec::new()));
    let prog_ref = seen_progress.clone();
    let report = Broadcast::from_chunks(
        api,
        move || {
            let n = i64::try_from(pulled_ref.fetch_add(1, Ordering::SeqCst)).expect("chunk idx");
            if n < 3 {
                Some(vec![n * 10 + 1, n * 10 + 2])
            } else {
                None
            }
        },
        |client, chat_id| async move { client.execute(SendMessage::new(chat_id, "hello")).await },
    )
    .pacing(Pacing::Burst)
    .on_progress(move |p| {
        assert_eq!(p.total, None, "lazy source has unknown upfront size");
        assert_eq!(p.done, p.sent + p.blocked + p.failed);
        prog_ref.lock().expect("progress").push(p);
    })
    .run()
    .await;

    assert!(!report.cancelled);
    assert_eq!(report.sent.len(), 6);
    assert!(report.blocked.is_empty());
    assert!(report.failed.is_empty());
    assert_eq!(pulled.load(Ordering::SeqCst), 4);
    let history = seen_progress.lock().expect("history");
    assert_eq!(history.len(), 6);
    assert!(history.windows(2).all(|w| w[1].done == w[0].done + 1));
}

#[tokio::test(start_paused = true)]
async fn compares_interactive_latency_control_vs_burst_vs_smooth_under_broadcast() {
    async fn measure_interactive_latency(
        run_broadcast: bool,
        queue_pacing: Pacing,
        broadcast_pacing: Pacing,
        use_reserve: bool,
    ) -> Duration {
        let t = TimedTransport::new(|_: &'static str, _: Value| ready(Ok(ok_message(1))));
        let rules = if use_reserve {
            vec![
                QueueRule::new("interactive", 30, Duration::from_secs(1), 1),
                QueueRule::new("bulk", 30, Duration::from_secs(1), 10),
            ]
        } else {
            vec![QueueRule::new("default", 30, Duration::from_secs(1), 5)]
        };
        let config = QueueConfig::telegram()
            .rules(rules)
            .overall_rate(Some(30))
            .per_chat(Some(PerChatLimits::telegram()))
            .pacing(queue_pacing);
        let api = Client::new(t).with_transformer(RequestQueue::new(config));

        let bg = if run_broadcast {
            let rule = if use_reserve { "bulk" } else { "default" };
            let b = Broadcast::new(api.clone(), 1..=35_i64, move |c, id| async move {
                c.execute_with_rule(rule, SendMessage::new(id, "promo"))
                    .await
            })
            .rate(30, Duration::from_secs(1))
            .pacing(broadcast_pacing);
            Some(b.start().expect("start"))
        } else {
            None
        };

        // Let the broadcast start and advance 100ms into the window, then send an interactive reply.
        if run_broadcast {
            sleep(Duration::from_millis(100)).await;
        }
        let started = Instant::now();
        let interactive_rule = if use_reserve {
            "interactive"
        } else {
            "default"
        };
        api.execute_with_rule(
            interactive_rule,
            SendMessage::new(9999, "interactive reply"),
        )
        .await
        .expect("interactive reply");
        let latency = started.elapsed();

        if let Some(handle) = bg {
            handle.cancel();
            let _ = handle.wait().await;
        }
        latency
    }

    // 1. Control run without broadcast: 0ms latency.
    let control = measure_interactive_latency(false, Pacing::Burst, Pacing::Burst, false).await;
    assert_eq!(control, Duration::ZERO);

    // 2. Burst broadcast without priority reserve saturates the entire 1s window at t=0 -> interactive waits ~900ms!
    let burst_no_reserve =
        measure_interactive_latency(true, Pacing::Burst, Pacing::Burst, false).await;
    assert!(
        burst_no_reserve >= Duration::from_millis(800),
        "expected burst saturation delay, got {burst_no_reserve:?}"
    );

    // 3. Same workload with Smooth pacing eliminates the 900ms spike (stays well under 100ms)!
    let smooth_no_reserve =
        measure_interactive_latency(true, Pacing::Smooth, Pacing::Smooth, false).await;
    assert!(
        smooth_no_reserve < Duration::from_millis(100),
        "smooth pacing must cut interactive tail latency sharply, got {smooth_no_reserve:?}"
    );

    // 4. Same workload with two-priority interactive reserve achieves 0ms interactive latency!
    let with_reserve = measure_interactive_latency(true, Pacing::Burst, Pacing::Burst, true).await;
    assert_eq!(with_reserve, Duration::ZERO);
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end bot-level virtual-clock comparison of burst vs smooth pacing, lazy cancellation, and report-drop memory release"
)]
#[tokio::test(start_paused = true)]
async fn bot_level_burst_vs_smooth_cancel_waiters_and_report_drop() {
    use relega_telegram_client::model::{Message, Update};

    struct DropCounter(Arc<AtomicUsize>);
    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct SourceDropGuard(Arc<AtomicUsize>);
    impl Drop for SourceDropGuard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct TrackedRecipient {
        _msg: Message,
        _guard: DropCounter,
    }

    type QueuedClient = Client<TimedTransport>;
    type ActiveHandle = BroadcastHandle<TrackedRecipient, io::Error>;

    #[derive(Clone)]
    struct BotDeps {
        api: QueuedClient,
        interactive_rule: &'static str,
        bulk_rule: &'static str,
        broadcast_pacing: Pacing,
        pulled: Arc<AtomicUsize>,
        live_recipients: Arc<AtomicUsize>,
        source_dropped: Arc<AtomicUsize>,
        active_broadcast: Arc<Mutex<Option<ActiveHandle>>>,
    }

    struct BroadcastBotPlugin;

    impl Plugin<(), ClientError<io::Error>, BotDeps, Update> for BroadcastBotPlugin {
        async fn handle(
            &self,
            ctx: Context<'_, (), BotDeps, Update>,
        ) -> Result<Change<()>, ClientError<io::Error>> {
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            let text = msg.text.as_deref().unwrap_or_default();
            if text == "/ping" {
                ctx.deps
                    .api
                    .execute_with_rule(
                        ctx.deps.interactive_rule,
                        SendMessage::in_context(msg, "pong"),
                    )
                    .await?;
                return Ok(Change::Handled);
            }
            if text == "/broadcast" {
                let pulled = Arc::clone(&ctx.deps.pulled);
                let live_recipients = Arc::clone(&ctx.deps.live_recipients);
                let source_guard = SourceDropGuard(Arc::clone(&ctx.deps.source_dropped));
                let bulk_rule = ctx.deps.bulk_rule;
                let lazy_ids = (1_i64..=1_000).inspect(move |_| {
                    let _keep = &source_guard;
                    pulled.fetch_add(1, Ordering::SeqCst);
                });
                let handle = Broadcast::from_iter(ctx.deps.api.clone(), lazy_ids, move |c, id| {
                    let live = Arc::clone(&live_recipients);
                    async move {
                        let sent = c
                            .execute_with_rule(bulk_rule, SendMessage::new(id, "announcement"))
                            .await?;
                        live.fetch_add(1, Ordering::SeqCst);
                        Ok(TrackedRecipient {
                            _msg: sent,
                            _guard: DropCounter(live),
                        })
                    }
                })
                .rate(30, Duration::from_secs(1))
                .pacing(ctx.deps.broadcast_pacing)
                .start()
                .expect("start bot broadcast");
                *ctx.deps.active_broadcast.lock().expect("active") = Some(handle);
                return Ok(Change::Handled);
            }
            Ok(Change::Pass)
        }
    }

    fn text_update(chat_id: i64, user_id: i64, update_id: i64, text: &str) -> Update {
        serde_json::from_value(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "date": 1,
                "chat": { "id": chat_id, "type": "private" },
                "from": { "id": user_id, "is_bot": false, "first_name": "U" },
                "text": text
            }
        }))
        .expect("update")
    }

    async fn run_bot_scenario(
        run_broadcast: bool,
        queue_pacing: Pacing,
        broadcast_pacing: Pacing,
        use_reserve: bool,
    ) -> Duration {
        let t = TimedTransport::new(|_: &'static str, _: Value| ready(Ok(ok_message(1))));
        let rules = if use_reserve {
            vec![
                QueueRule::new("interactive", 30, Duration::from_secs(1), 1),
                QueueRule::new("bulk", 30, Duration::from_secs(1), 10),
            ]
        } else {
            vec![QueueRule::new("default", 30, Duration::from_secs(1), 5)]
        };
        let queue = RequestQueue::new(
            QueueConfig::telegram()
                .rules(rules)
                .overall_rate(Some(30))
                .per_chat(Some(PerChatLimits::telegram()))
                .pacing(queue_pacing),
        );
        let deps = BotDeps {
            api: Client::new(t).with_transformer(queue),
            interactive_rule: if use_reserve {
                "interactive"
            } else {
                "default"
            },
            bulk_rule: if use_reserve { "bulk" } else { "default" },
            broadcast_pacing,
            pulled: Arc::new(AtomicUsize::new(0)),
            live_recipients: Arc::new(AtomicUsize::new(0)),
            source_dropped: Arc::new(AtomicUsize::new(0)),
            active_broadcast: Arc::new(Mutex::new(None)),
        };
        let actors = Registry::new(Bot::new(deps.clone()).plugin(BroadcastBotPlugin), || ())
            .start()
            .expect("start bot actors");

        if run_broadcast {
            actors
                .try_dispatch(text_update(10, 10, 1, "/broadcast"))
                .expect("admit /broadcast")
                .await
                .expect("/broadcast ok");
            // Let the broadcast advance 100ms into the first window.
            sleep(Duration::from_millis(100)).await;
        }

        let started = Instant::now();
        actors
            .try_dispatch(text_update(9_999, 9_999, 2, "/ping"))
            .expect("admit /ping")
            .await
            .expect("/ping ok");
        let latency = started.elapsed();

        let active = deps.active_broadcast.lock().expect("active").take();
        if let Some(handle) = active {
            handle.cancel();
            let report = handle.wait().await;
            assert!(
                report.cancelled,
                "broadcast must terminate cancelled (sent={}, blocked={}, failed={}, duration={:?}, pulled={}, queue_pacing={queue_pacing:?}, use_reserve={use_reserve})",
                report.sent.len(),
                report.blocked.len(),
                report.failed.len(),
                report.duration,
                deps.pulled.load(Ordering::SeqCst),
            );
            let pulled = deps.pulled.load(Ordering::SeqCst);
            assert!(
                pulled < 1_000,
                "cancelling must stop pulling remaining recipients (pulled={pulled})"
            );
            assert_eq!(
                deps.source_dropped.load(Ordering::SeqCst),
                1,
                "lazy recipient source must be dropped on cancellation"
            );
            assert_eq!(
                deps.live_recipients.load(Ordering::SeqCst),
                report.sent.len(),
                "report owns delivered recipient payloads until dropped"
            );
            drop(report);
            assert_eq!(
                deps.live_recipients.load(Ordering::SeqCst),
                0,
                "dropping BroadcastReport must release every recipient payload"
            );
        }

        assert!(
            actors.shutdown(Duration::from_secs(2)).await,
            "bot actors must drain cleanly"
        );
        latency
    }

    // 1. Baseline (no broadcast): 0ms interactive bot turn latency.
    let baseline = run_bot_scenario(false, Pacing::Burst, Pacing::Burst, false).await;
    assert_eq!(baseline, Duration::ZERO);

    // 2. Burst without reserve saturates the 1s window -> interactive bot turn waits >= 800ms.
    let burst = run_bot_scenario(true, Pacing::Burst, Pacing::Burst, false).await;
    assert!(
        burst >= Duration::from_millis(800),
        "expected burst saturation delay through bot, got {burst:?}"
    );

    // 3. Smooth pacing keeps interactive bot turn latency < 100ms without a reserve.
    let smooth = run_bot_scenario(true, Pacing::Smooth, Pacing::Smooth, false).await;
    assert!(
        smooth < Duration::from_millis(100),
        "smooth pacing must cut bot interactive latency sharply, got {smooth:?}"
    );

    // 4. Two-priority interactive reserve keeps interactive bot turns at 0ms under burst broadcast.
    let reserved = run_bot_scenario(true, Pacing::Burst, Pacing::Burst, true).await;
    assert_eq!(reserved, Duration::ZERO);
}
