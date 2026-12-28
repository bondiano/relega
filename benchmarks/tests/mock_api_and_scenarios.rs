//! Fast deterministic integration tests verifying the local mock Bot API server,
//! polling/webhook correlation, fault injection, and smoke runs of internal (`I1..I9`)
//! and end-to-end (`S1..S6`) benchmarks.

use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_bench::fixtures::{callback_update_json, pre_checkout_update_json, text_update_json};
use relega_bench::internal::run_internal_suite;
use relega_bench::mock_api::{MockApiConfig, MockBotApiServer, NetworkProfile, TrafficClass};
use relega_bench::scenarios::{ScenarioOptions, ScenarioSelect, TransportMode, run_scenarios};
use relega_telegram_client::requests::{
    AnswerCallbackQuery, AnswerPreCheckoutQuery, GetMe, GetUpdates, SendMessage,
};
use relega_telegram_client::{Client, Execute};
use relega_telegram_reqwest::ReqwestTransport;

#[tokio::test]
async fn mock_bot_api_supports_polling_offset_ack_and_reply_correlation() {
    let mock = MockBotApiServer::start(MockApiConfig::default())
        .await
        .expect("start mock");
    let transport = ReqwestTransport::builder(mock.bot_token())
        .base_url(mock.base_url())
        .build()
        .expect("transport");
    let client = Client::new(transport);

    let me = client.execute(GetMe::new()).await.expect("getMe");
    assert_eq!(me.username.as_deref(), Some("relega_bench_bot"));

    mock.enqueue_polling_batch([
        (
            text_update_json(10, 77, 77, "private", "/ping"),
            TrafficClass::Healthy,
        ),
        (
            callback_update_json(11, 77, 77, "private", "cb_11", "act:ok"),
            TrafficClass::Healthy,
        ),
        (
            pre_checkout_update_json(12, 77, "pcq_12", "sku:1", 100),
            TrafficClass::Priority,
        ),
    ]);

    let first_batch = client
        .execute(GetUpdates::new().offset(0).limit(10).timeout(1))
        .await
        .expect("getUpdates");
    assert_eq!(first_batch.len(), 3);

    let _ = client
        .execute(SendMessage::new(77, "pong [#10]"))
        .await
        .expect("sendMessage");
    let _ = client
        .execute(AnswerCallbackQuery::new("cb_11"))
        .await
        .expect("answerCallbackQuery");
    let _ = client
        .execute(AnswerPreCheckoutQuery::new("pcq_12", true))
        .await
        .expect("answerPreCheckoutQuery");

    // Advance offset past 12 -> queue drains cleanly.
    let second_batch = client
        .execute(GetUpdates::new().offset(13).limit(10).timeout(0))
        .await
        .expect("getUpdates ack");
    assert!(second_batch.is_empty());

    let stats = mock.stats();
    assert_eq!(stats.updates_injected, 3);
    assert_eq!(stats.max_acked_offset, 13);
    assert_eq!(stats.replies_correlated, 3);
    assert_eq!(stats.healthy_e2e.count, 2);
    assert_eq!(stats.priority_e2e.count, 1);
    assert_eq!(stats.duplicate_replies, 0);
    assert_eq!(stats.pre_checkout_expired, 0);

    mock.shutdown().await;
}

#[tokio::test]
async fn mock_bot_api_wan_profile_injects_deterministic_429_errors() {
    let mock = MockBotApiServer::start(MockApiConfig {
        profile: NetworkProfile::Wan {
            base_delay: Duration::from_millis(2),
            max_jitter: Duration::from_millis(2),
            rate_limit_429_every: Some(2),
            retry_after_secs: 1,
            transient_502_every: None,
        },
        ..MockApiConfig::default()
    })
    .await
    .expect("start wan mock");

    let transport = ReqwestTransport::builder(mock.bot_token())
        .base_url(mock.base_url())
        .build()
        .expect("transport");
    let client = Client::new(transport);

    let first = client.execute(SendMessage::new(1, "one")).await;
    let second = client.execute(SendMessage::new(1, "two")).await;
    assert!(first.is_ok(), "first call must succeed: {first:?}");
    assert!(second.is_err(), "second call must hit injected 429");

    let stats = mock.stats();
    assert_eq!(stats.injected_429, 1);

    mock.shutdown().await;
}

#[tokio::test]
async fn internal_microbenchmark_suite_quick_smoke_passes() {
    let rows = run_internal_suite(true, None).await;
    assert!(
        rows.len() >= 20,
        "expected full I1..I9 coverage, got {} rows",
        rows.len()
    );
    for row in &rows {
        assert!(row.ns_per_op > 0.0, "row {} had zero timing", row.name);
    }
}

#[tokio::test]
async fn end_to_end_bot_scenarios_s1_through_s6_quick_smoke_pass() {
    let reports = run_scenarios(ScenarioOptions {
        select: ScenarioSelect::All,
        transport: TransportMode::Both,
        profile: NetworkProfile::ZeroLatency,
        quick: true,
    })
    .await;

    assert_eq!(reports.len(), 12, "expected all S1..S6 sub-scenarios");

    let by_id = |id: &str| {
        reports
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("missing scenario report {id}"))
    };

    // S1 webhook & polling deliver every injected update.
    let s1_wh = by_id("S1-webhook-zero");
    assert_eq!(s1_wh.replies_received, s1_wh.updates_injected);
    let s1_poll = by_id("S1-polling-zero");
    assert_eq!(s1_poll.replies_received, s1_poll.updates_injected);

    // S2 memory & sqlite complete every 3-step FSM wave.
    let s2_mem = by_id("S2a-fsm-memory");
    assert_eq!(s2_mem.replies_received, s2_mem.updates_injected);
    let s2_sql = by_id("S2b-fsm-sqlite");
    assert_eq!(s2_sql.replies_received, s2_sql.updates_injected);

    // S3b: `by_chat_and_sender` isolates User B from User A's 80 ms slow handler,
    // whereas `by_chat` forces User B to wait behind User A.
    let isolated = by_id("S3b-group-by-chat-sender");
    let blocked = by_id("S3b-group-by-chat-only");
    assert!(
        isolated.e2e_latency.p50_us < blocked.e2e_latency.p50_us,
        "expected by_chat_and_sender p50 ({:.1} us) < by_chat p50 ({:.1} us)",
        isolated.e2e_latency.p50_us,
        blocked.e2e_latency.p50_us,
    );

    // S4: edge rejects 401/413 and sheds overload with explicit 503.
    let s4 = by_id("S4-overload-backpressure");
    assert_eq!(s4.counters["edge_401"], 20);
    assert_eq!(s4.counters["edge_413"], 10);
    assert!(
        s4.counters["storm_503"] > 0,
        "expected overload storm to trigger explicit 503 backpressure"
    );

    // S5: priority reserve answers pre-checkout without exceeding 10s deadline.
    let s5_prio = by_id("S5a-priority-reserve");
    assert_eq!(s5_prio.counters["pre_checkout_expired"], 0);
    assert_eq!(s5_prio.replies_received, s5_prio.updates_injected);

    // S6: logged SQLite webhook deduplicates all 5 redelivered webhooks cleanly.
    let s6_logged = by_id("S6b-ack-logged-sqlite");
    assert_eq!(s6_logged.counters["extra_dup_turns"], 0);
    assert_eq!(s6_logged.replies_received, s6_logged.updates_injected);
}
