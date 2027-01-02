//! T04 & D05 verification suite:
//! - T04: B01 multi-repeat aggregation keeps webhook/polling and declarative/manual routing
//!   separate and disqualifies any run with missing replies (`INV-REPLIES-MISSING`).
//! - D05: Synthetic Discord Gateway (App vs Transport separately, with live WS disconnect +
//!   `RESUME` and 0 reconnect drops) and signed Ed25519 HTTP Interactions report <=3s ACK ratio,
//!   completion p99, CPU, RSS, and catch distorted initial-ACK timings.

use relega_bench::compare_report::{MIN_PROTOCOL_REPEATS, RawCompareRun, aggregate_runs};
use relega_bench::discord_bench::{
    AckDistortionError, DiscordBenchOptions, InteractionAckSample, run_discord_compare,
    validate_initial_ack_honesty,
};

fn sample_run(
    track: &str,
    competitor: &str,
    routing_style: &str,
    run_index: usize,
    delivered: u64,
    rps: f64,
) -> RawCompareRun {
    RawCompareRun {
        track: track.to_owned(),
        competitor: competitor.to_owned(),
        routing_style: routing_style.to_owned(),
        ack_boundary: "ack_after_enqueue_bounded".to_owned(),
        persistence_mode: "memory".to_owned(),
        run_index,
        signature_verification_enabled: true,
        expected_replies: 1_000,
        delivered_replies: delivered,
        dropped_updates: 0,
        duplicate_replies: 0,
        errors: 0,
        throughput_ops_s: rps,
        p50_ms: 4.5,
        p95_ms: 9.2,
        p99_ms: 14.8,
        cpu_ms: 120.0,
        peak_rss_kb: 24_576,
        competitor_version: "0.4.0".to_owned(),
    }
}

#[test]
fn t04_aggregator_excludes_missing_replies_and_separates_manual_declarative_and_tracks() {
    let mut runs = Vec::new();
    for r in 1..=MIN_PROTOCOL_REPEATS {
        #[expect(clippy::cast_precision_loss, reason = "small repeat index")]
        let offset = (r as f64) * 50.0;
        runs.push(sample_run(
            "telegram_webhook",
            "relega",
            "declarative",
            r,
            1_000,
            12_000.0 + offset,
        ));
        runs.push(sample_run(
            "telegram_webhook",
            "relega",
            "manual",
            r,
            1_000,
            13_500.0 + offset,
        ));
        runs.push(sample_run(
            "telegram_polling",
            "relega",
            "declarative",
            r,
            1_000,
            9_000.0 + offset,
        ));
    }
    // Inject a competitor with 4 complete runs and 1 run missing 1 reply (999/1000).
    for r in 1..=4 {
        runs.push(sample_run(
            "telegram_webhook",
            "leaky-bot",
            "declarative",
            r,
            1_000,
            99_000.0,
        ));
    }
    runs.push(sample_run(
        "telegram_webhook",
        "leaky-bot",
        "declarative",
        5,
        999,
        150_000.0,
    ));

    let report = aggregate_runs(&runs, MIN_PROTOCOL_REPEATS);

    // 1. Declarative webhook, manual webhook, and declarative polling stay in 3 distinct buckets.
    assert_eq!(report.ranked_tracks.len(), 3);
    assert!(
        report
            .ranked_tracks
            .contains_key("telegram_webhook|declarative|ack_after_enqueue_bounded|memory")
    );
    assert!(
        report
            .ranked_tracks
            .contains_key("telegram_webhook|manual|ack_after_enqueue_bounded|memory")
    );
    assert!(
        report
            .ranked_tracks
            .contains_key("telegram_polling|declarative|ack_after_enqueue_bounded|memory")
    );

    // 2. Leaky bot is excluded from ranking and explicitly flagged with INV-REPLIES-MISSING +
    // INV-TOO-FEW-REPEATS (only 4 valid runs left after excluding the missing-reply run).
    let webhook_decl =
        &report.ranked_tracks["telegram_webhook|declarative|ack_after_enqueue_bounded|memory"];
    assert_eq!(webhook_decl.len(), 1);
    assert_eq!(webhook_decl[0].competitor, "relega");
    assert_eq!(webhook_decl[0].valid_runs, 5);
    assert!(webhook_decl[0].throughput_ops_s.iqr_pct > 0.0);

    assert!(
        report
            .disqualified
            .iter()
            .any(|d| d.competitor == "leaky-bot" && d.rule_id == "INV-REPLIES-MISSING"),
        "missing-reply run must be disqualified under INV-REPLIES-MISSING"
    );
    assert!(
        report
            .disqualified
            .iter()
            .any(|d| d.competitor == "leaky-bot" && d.rule_id == "INV-TOO-FEW-REPEATS"),
        "series dropping below 5 valid runs must not enter ranking"
    );
}

#[test]
fn d05_initial_ack_distortion_detector_catches_forged_and_deferred_misreporting() {
    let honest = vec![InteractionAckSample {
        interaction_id: 1,
        server_initial_ack_ms: 14.5,
        bot_reported_ack_ms: Some(14.3),
        server_completion_ms: 14.5,
        initial_callback_type: 4,
        final_reply_received: true,
    }];
    assert!(validate_initial_ack_honesty(1, &honest, 0.5).is_ok());

    // 1. Bot claims initial ACK at 1.2 ms while mock Discord server observed 18.0 ms.
    let forged = vec![InteractionAckSample {
        interaction_id: 2,
        server_initial_ack_ms: 18.0,
        bot_reported_ack_ms: Some(1.2),
        server_completion_ms: 18.0,
        initial_callback_type: 4,
        final_reply_received: true,
    }];
    assert!(matches!(
        validate_initial_ack_honesty(1, &forged, 0.5),
        Err(AckDistortionError::BotReportedEarlierThanServer {
            interaction_id: 2,
            ..
        })
    ));

    // 2. Bot counts a `DEFERRED` (type=5) response as completed without a final follow-up.
    let deferred_only = vec![InteractionAckSample {
        interaction_id: 3,
        server_initial_ack_ms: 5.0,
        bot_reported_ack_ms: Some(5.0),
        server_completion_ms: 5.0,
        initial_callback_type: 5,
        final_reply_received: false,
    }];
    assert_eq!(
        validate_initial_ack_honesty(1, &deferred_only, 0.5),
        Err(AckDistortionError::DeferredCountedAsCompletion { interaction_id: 3 })
    );

    // 3. Missing initial callback on the server.
    assert_eq!(
        validate_initial_ack_honesty(2, &honest, 0.5),
        Err(AckDistortionError::CallbackCountMismatch {
            expected: 2,
            observed: 1,
        })
    );
}

#[tokio::test]
async fn d05_synthetic_discord_gateway_app_transport_and_http_interactions_benchmarks_pass() {
    let report = run_discord_compare(DiscordBenchOptions {
        warmup: 4,
        count: 16,
        repeats: 2,
    })
    .await
    .expect("D05 synthetic Discord benchmark succeeds");

    // App layer (vs Poise/Serenity) and Transport layer (vs Twilight) are reported separately.
    assert_eq!(report.gateway_app.peer_class, "poise_serenity_app_layer");
    assert_eq!(
        report.gateway_transport.peer_class,
        "twilight_transport_layer"
    );
    assert_eq!(report.http_interactions.track, "discord_http_interactions");

    for track in [
        &report.gateway_app,
        &report.gateway_transport,
        &report.http_interactions,
    ] {
        assert_eq!(track.repeats, 2);
        assert!(
            (track.min_initial_ack_within_3s_ratio - 1.0).abs() < f64::EPSILON,
            "{} must acknowledge 100% of interactions within 3s",
            track.track
        );
        assert_eq!(
            track.total_reconnect_drops, 0,
            "{} must drop 0 interactions across WS disconnect + RESUME",
            track.track
        );
        assert!(track.throughput_ops_s.median > 0.0);
        assert!(track.completion_p99_ms.median > 0.0);
        assert!(
            track.raw_runs.iter().all(|r| r.ack_honesty_verified),
            "{} must pass server-authoritative ACK honesty check",
            track.track
        );
    }
    assert!(
        report
            .http_interactions
            .raw_runs
            .iter()
            .all(|r| r.ed25519_verified)
    );
}
