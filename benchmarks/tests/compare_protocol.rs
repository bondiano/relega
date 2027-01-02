//! Stage 1 B01 verification: validates the machine-readable comparative benchmark protocol
//! (`benchmarks/compare/protocol.json`) and its sample invalidation rules.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Protocol {
    schema_version: u32,
    #[serde(rename = "protocol_id")]
    id: String,
    warmup: WarmupSpec,
    repeats: RepeatSpec,
    required_version_metadata: Vec<String>,
    required_metrics: RequiredMetrics,
    invalidation_rules: Vec<InvalidationRule>,
    tracks: Vec<TrackSpec>,
}

#[derive(Debug, Deserialize)]
struct WarmupSpec {
    enabled: bool,
    warmup_requests: u64,
    discard_warmup_metrics: bool,
}

#[derive(Debug, Deserialize)]
struct RepeatSpec {
    min_runs: usize,
    report_raw_runs: bool,
    summary_statistics: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RequiredMetrics {
    throughput: Vec<String>,
    latency_ms: Vec<String>,
    resources: Vec<String>,
    integrity: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct InvalidationRule {
    id: String,
    condition: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
struct TrackSpec {
    id: String,
    channel: String,
    transport: String,
    comparable_with: Vec<String>,
    useful_work: String,
    security_verification: String,
    ack_boundaries: Vec<String>,
    persistence_modes: Vec<String>,
    competitors: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SignatureCheck {
    NotRequired,
    Verified,
    Disabled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PairingMatch {
    Matched,
    Mismatched,
}

struct SampleCheck {
    track_id: &'static str,
    other_track_id: &'static str,
    runs: usize,
    expected_replies: u64,
    delivered_replies: u64,
    dropped_updates: u64,
    duplicate_replies: u64,
    errors: u64,
    signature: SignatureCheck,
    ack_boundary: PairingMatch,
    persistence_mode: PairingMatch,
}

fn validate_sample(protocol: &Protocol, sample: &SampleCheck) -> Result<(), Vec<&'static str>> {
    let mut violations = Vec::new();
    if sample.track_id != sample.other_track_id {
        violations.push("INCOMPARABLE_TRACKS");
    }
    if sample.runs < protocol.repeats.min_runs {
        violations.push("INV-TOO-FEW-REPEATS");
    }
    if sample.delivered_replies < sample.expected_replies {
        violations.push("INV-REPLIES-MISSING");
    }
    if sample.dropped_updates > 0 {
        violations.push("INV-DROPPED-UPDATES");
    }
    if sample.duplicate_replies > 0 {
        violations.push("INV-DUPLICATE-REPLIES");
    }
    if sample.errors > 0 {
        violations.push("INV-ERRORS-NONZERO");
    }
    if sample.signature == SignatureCheck::Disabled {
        violations.push("INV-SIGNATURE-DISABLED");
    }
    if sample.ack_boundary == PairingMatch::Mismatched
        || sample.persistence_mode == PairingMatch::Mismatched
    {
        violations.push("INV-MISMATCHED-ACK-OR-PERSISTENCE");
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

fn load_protocol() -> Protocol {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("compare/protocol.json");
    let raw = fs::read_to_string(&path).expect("benchmarks/compare/protocol.json must exist");
    serde_json::from_str(&raw).expect("benchmarks/compare/protocol.json must parse cleanly")
}

#[test]
fn b01_protocol_separates_four_tracks_and_requires_all_mandatory_fields() {
    let protocol = load_protocol();
    assert_eq!(protocol.schema_version, 1);
    assert_eq!(protocol.id, "relega-compare-v1");
    assert!(protocol.warmup.enabled);
    assert!(protocol.warmup.warmup_requests > 0);
    assert!(protocol.warmup.discard_warmup_metrics);
    assert!(protocol.repeats.min_runs >= 5);
    assert!(protocol.repeats.report_raw_runs);
    assert!(
        protocol
            .repeats
            .summary_statistics
            .iter()
            .any(|s| s == "median")
    );

    let track_ids: BTreeSet<&str> = protocol.tracks.iter().map(|t| t.id.as_str()).collect();
    for expected in [
        "telegram_webhook",
        "telegram_polling",
        "discord_gateway",
        "discord_http_interactions",
    ] {
        assert!(
            track_ids.contains(expected),
            "missing required track {expected}"
        );
    }

    for track in &protocol.tracks {
        assert!(
            track.comparable_with.is_empty(),
            "incomparable track {} must not declare cross-track comparability",
            track.id
        );
        assert!(!track.channel.is_empty());
        assert!(!track.transport.is_empty());
        assert!(!track.useful_work.is_empty());
        assert!(!track.security_verification.is_empty());
        assert!(!track.ack_boundaries.is_empty());
        assert!(
            track.persistence_modes.iter().any(|m| m == "memory")
                && track.persistence_modes.iter().any(|m| m == "sqlite_wal"),
            "track {} must separate memory and sqlite_wal persistence modes",
            track.id
        );
        assert!(!track.competitors.is_empty());
    }

    for metric in ["p50", "p95", "p99"] {
        assert!(
            protocol
                .required_metrics
                .latency_ms
                .iter()
                .any(|m| m == metric),
            "missing latency metric {metric}"
        );
    }
    for metric in ["cpu_user_ms", "cpu_sys_ms", "peak_rss_kb"] {
        assert!(
            protocol
                .required_metrics
                .resources
                .iter()
                .any(|m| m == metric),
            "missing resource metric {metric}"
        );
    }
    for metric in [
        "expected_replies",
        "delivered_replies",
        "dropped_updates",
        "duplicate_replies",
    ] {
        assert!(
            protocol
                .required_metrics
                .integrity
                .iter()
                .any(|m| m == metric),
            "missing integrity metric {metric}"
        );
    }
    for meta in ["relega_version", "competitor_version", "rustc_version"] {
        assert!(
            protocol.required_version_metadata.iter().any(|m| m == meta),
            "missing version metadata {meta}"
        );
    }
    assert!(protocol.invalidation_rules.len() >= 6);
    for rule in &protocol.invalidation_rules {
        assert!(!rule.id.is_empty() && !rule.condition.is_empty() && !rule.reason.is_empty());
    }
    assert!(!protocol.required_metrics.throughput.is_empty());
}

#[test]
fn b01_invalidation_rules_reject_missing_replies_few_repeats_and_cross_track_pairs() {
    let protocol = load_protocol();

    let valid = SampleCheck {
        track_id: "telegram_webhook",
        other_track_id: "telegram_webhook",
        runs: 5,
        expected_replies: 5000,
        delivered_replies: 5000,
        dropped_updates: 0,
        duplicate_replies: 0,
        errors: 0,
        signature: SignatureCheck::Verified,
        ack_boundary: PairingMatch::Matched,
        persistence_mode: PairingMatch::Matched,
    };
    assert_eq!(validate_sample(&protocol, &valid), Ok(()));
    let valid_polling = SampleCheck {
        track_id: "telegram_polling",
        other_track_id: "telegram_polling",
        signature: SignatureCheck::NotRequired,
        ..valid
    };
    assert_eq!(validate_sample(&protocol, &valid_polling), Ok(()));

    let invalid = SampleCheck {
        track_id: "telegram_webhook",
        other_track_id: "telegram_polling",
        runs: 3,
        expected_replies: 5000,
        delivered_replies: 4990,
        dropped_updates: 10,
        duplicate_replies: 2,
        errors: 1,
        signature: SignatureCheck::Disabled,
        ack_boundary: PairingMatch::Mismatched,
        persistence_mode: PairingMatch::Mismatched,
    };
    let errs = validate_sample(&protocol, &invalid).expect_err("must reject invalid sample");
    assert_eq!(
        errs,
        vec![
            "INCOMPARABLE_TRACKS",
            "INV-TOO-FEW-REPEATS",
            "INV-REPLIES-MISSING",
            "INV-DROPPED-UPDATES",
            "INV-DUPLICATE-REPLIES",
            "INV-ERRORS-NONZERO",
            "INV-SIGNATURE-DISABLED",
            "INV-MISMATCHED-ACK-OR-PERSISTENCE",
        ]
    );
}
