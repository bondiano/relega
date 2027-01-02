//! B01/T04 comparative benchmark report validator and multi-repeat aggregator.
//!
//! Reads raw per-run benchmark JSON outputs, enforces B01 invalidation rules
//! (excluding any run with missing replies, drops, duplicates, transport errors,
//! disabled signature checks, or mismatched ACK/persistence modes), keeps
//! incomparable tracks and routing styles separate, and reports median + spread.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Minimum measured repeats mandated by `benchmarks/compare/protocol.json` (B01).
pub const MIN_PROTOCOL_REPEATS: usize = 5;

/// Raw per-run benchmark sample produced by `relega-bench mock` + runner metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawCompareRun {
    /// Track identifier (for example `telegram_webhook`, `telegram_polling`).
    pub track: String,
    /// Competitor label (for example `relega`, `teloxide`, `telers`).
    pub competitor: String,
    /// Routing discipline (`declarative` or `manual`), kept strictly separate in rankings.
    pub routing_style: String,
    /// Explicit ACK boundary (for example `ack_after_enqueue_bounded`, `on_complete_barrier`).
    pub ack_boundary: String,
    /// Persistence backend (`memory`, `sqlite_wal`).
    pub persistence_mode: String,
    /// 1-indexed repeat number.
    pub run_index: usize,
    /// Whether mandatory transport security verification was active.
    pub signature_verification_enabled: bool,
    /// Expected number of replies (= injected updates).
    pub expected_replies: u64,
    /// Delivered & correlated replies observed by the mock API server.
    pub delivered_replies: u64,
    /// Updates dropped before useful work completed.
    pub dropped_updates: u64,
    /// Duplicate outgoing replies observed by the mock API server.
    pub duplicate_replies: u64,
    /// Transport / HTTP / WS errors encountered.
    pub errors: u64,
    /// End-to-end throughput in ops/s.
    pub throughput_ops_s: f64,
    /// End-to-end latency percentiles in milliseconds.
    pub p50_ms: f64,
    /// 95th percentile end-to-end latency in milliseconds.
    pub p95_ms: f64,
    /// 99th percentile end-to-end latency in milliseconds.
    pub p99_ms: f64,
    /// Process CPU time in milliseconds (user + sys).
    pub cpu_ms: f64,
    /// Peak resident set size in KiB.
    pub peak_rss_kb: u64,
    /// Software version label recorded for reproducibility.
    #[serde(default)]
    pub competitor_version: String,
}

/// Reason a single run or competitor series was excluded from comparative ranking.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisqualifiedEntry {
    /// Track identifier.
    pub track: String,
    /// Competitor label.
    pub competitor: String,
    /// Routing style (`declarative` or `manual`).
    pub routing_style: String,
    /// 1-indexed run index (`0` for series-level disqualification such as `< 5` runs).
    pub run_index: usize,
    /// Protocol invalidation rule ID (`INV-REPLIES-MISSING`, `INV-TOO-FEW-REPEATS`, etc.).
    pub rule_id: String,
    /// Human-readable detail explaining why this run is excluded.
    pub reason: String,
}

/// Median and spread summary over a numeric series.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpreadStats {
    /// Median value across valid runs.
    pub median: f64,
    /// Minimum observed value.
    pub min: f64,
    /// Maximum observed value.
    pub max: f64,
    /// Interquartile range expressed as percentage of median (`(q75 - q25) / median * 100`).
    pub iqr_pct: f64,
}

/// Validated multi-repeat summary for one `(track, competitor, routing_style, ack_boundary, persistence_mode)` group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompetitorTrackSummary {
    /// Track identifier.
    pub track: String,
    /// Competitor label.
    pub competitor: String,
    /// Routing discipline (`declarative` or `manual`).
    pub routing_style: String,
    /// Explicit ACK boundary.
    pub ack_boundary: String,
    /// Persistence backend.
    pub persistence_mode: String,
    /// Number of valid measured runs included.
    pub valid_runs: usize,
    /// Throughput median and spread (ops/s).
    pub throughput_ops_s: SpreadStats,
    /// p50 latency median and spread (ms).
    pub p50_ms: SpreadStats,
    /// p95 latency median and spread (ms).
    pub p95_ms: SpreadStats,
    /// p99 latency median and spread (ms).
    pub p99_ms: SpreadStats,
    /// CPU time median and spread (ms).
    pub cpu_ms: SpreadStats,
    /// Peak RSS median (KiB).
    pub peak_rss_kb_median: u64,
    /// Raw runs preserved for auditability.
    pub raw_runs: Vec<RawCompareRun>,
}

/// Complete B01-validated report with strictly separated tracks and disqualified entries.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AggregatedCompareReport {
    /// Protocol identifier (`relega-compare-v1`).
    pub protocol_id: String,
    /// Minimum repeats required per ranked competitor.
    pub min_repeats: usize,
    /// Ranked summaries partitioned by `(track, routing_style, ack_boundary, persistence_mode)`.
    pub ranked_tracks: BTreeMap<String, Vec<CompetitorTrackSummary>>,
    /// Runs and groups disqualified from ranking under B01 invalidation rules.
    pub disqualified: Vec<DisqualifiedEntry>,
}

/// Validate one raw run against all B01 protocol invalidation rules.
#[must_use]
pub fn validate_raw_run(run: &RawCompareRun) -> Vec<DisqualifiedEntry> {
    let mut violations = Vec::new();
    let mut push = |rule_id: &str, reason: String| {
        violations.push(DisqualifiedEntry {
            track: run.track.clone(),
            competitor: run.competitor.clone(),
            routing_style: run.routing_style.clone(),
            run_index: run.run_index,
            rule_id: rule_id.to_owned(),
            reason,
        });
    };

    if run.delivered_replies < run.expected_replies {
        push(
            "INV-REPLIES-MISSING",
            format!(
                "delivered_replies ({}) < expected_replies ({})",
                run.delivered_replies, run.expected_replies
            ),
        );
    }
    if run.dropped_updates > 0 {
        push(
            "INV-DROPPED-UPDATES",
            format!("dropped_updates ({}) > 0", run.dropped_updates),
        );
    }
    if run.duplicate_replies > 0 {
        push(
            "INV-DUPLICATE-REPLIES",
            format!("duplicate_replies ({}) > 0", run.duplicate_replies),
        );
    }
    if run.errors > 0 {
        push("INV-ERRORS-NONZERO", format!("errors ({}) > 0", run.errors));
    }
    if (run.track == "telegram_webhook" || run.track == "discord_http_interactions")
        && !run.signature_verification_enabled
    {
        push(
            "INV-SIGNATURE-DISABLED",
            "mandatory webhook/HTTP signature verification disabled".to_owned(),
        );
    }
    violations
}

/// Compute median, min, max, and IQR% over a non-empty float slice.
#[must_use]
pub fn compute_spread(values: &[f64]) -> SpreadStats {
    assert!(!values.is_empty(), "compute_spread requires >= 1 value");
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        f64::midpoint(sorted[n / 2 - 1], sorted[n / 2])
    };
    let q25 = sorted[n / 4];
    let q75 = sorted[(n * 3) / 4];
    let iqr_pct = if median.abs() > f64::EPSILON {
        ((q75 - q25) / median) * 100.0
    } else {
        0.0
    };
    SpreadStats {
        median,
        min: sorted[0],
        max: sorted[n - 1],
        iqr_pct,
    }
}

/// Aggregate raw runs into strictly separated B01 tracks, disqualifying invalid samples and
/// series with fewer than `min_repeats` valid runs.
#[must_use]
pub fn aggregate_runs(runs: &[RawCompareRun], min_repeats: usize) -> AggregatedCompareReport {
    type GroupKey = (String, String, String, String, String);
    let mut disqualified = Vec::new();
    let mut grouped: BTreeMap<GroupKey, Vec<RawCompareRun>> = BTreeMap::new();

    for run in runs {
        let issues = validate_raw_run(run);
        if !issues.is_empty() {
            disqualified.extend(issues);
            continue;
        }
        let key = (
            run.track.clone(),
            run.routing_style.clone(),
            run.ack_boundary.clone(),
            run.persistence_mode.clone(),
            run.competitor.clone(),
        );
        grouped.entry(key).or_default().push(run.clone());
    }

    let mut ranked_tracks: BTreeMap<String, Vec<CompetitorTrackSummary>> = BTreeMap::new();
    for ((track, routing_style, ack_boundary, persistence_mode, competitor), group_runs) in grouped
    {
        if group_runs.len() < min_repeats {
            disqualified.push(DisqualifiedEntry {
                track,
                competitor,
                routing_style,
                run_index: 0,
                rule_id: "INV-TOO-FEW-REPEATS".to_owned(),
                reason: format!(
                    "only {} valid runs (< required {min_repeats})",
                    group_runs.len()
                ),
            });
            continue;
        }

        let rps: Vec<f64> = group_runs.iter().map(|r| r.throughput_ops_s).collect();
        let p50: Vec<f64> = group_runs.iter().map(|r| r.p50_ms).collect();
        let p95: Vec<f64> = group_runs.iter().map(|r| r.p95_ms).collect();
        let p99: Vec<f64> = group_runs.iter().map(|r| r.p99_ms).collect();
        let cpu: Vec<f64> = group_runs.iter().map(|r| r.cpu_ms).collect();
        let mut rss: Vec<u64> = group_runs.iter().map(|r| r.peak_rss_kb).collect();
        rss.sort_unstable();
        let peak_rss_kb_median = rss[rss.len() / 2];

        let bucket = format!("{track}|{routing_style}|{ack_boundary}|{persistence_mode}");
        ranked_tracks
            .entry(bucket)
            .or_default()
            .push(CompetitorTrackSummary {
                track,
                competitor,
                routing_style,
                ack_boundary,
                persistence_mode,
                valid_runs: group_runs.len(),
                throughput_ops_s: compute_spread(&rps),
                p50_ms: compute_spread(&p50),
                p95_ms: compute_spread(&p95),
                p99_ms: compute_spread(&p99),
                cpu_ms: compute_spread(&cpu),
                peak_rss_kb_median,
                raw_runs: group_runs,
            });
    }

    for entries in ranked_tracks.values_mut() {
        entries.sort_by(|a, b| {
            b.throughput_ops_s
                .median
                .total_cmp(&a.throughput_ops_s.median)
        });
    }

    AggregatedCompareReport {
        protocol_id: "relega-compare-v1".to_owned(),
        min_repeats,
        ranked_tracks,
        disqualified,
    }
}

/// Load all `*.run.json` raw sample files from `dir` and aggregate them under B01 rules.
pub fn aggregate_directory(
    dir: &Path,
    min_repeats: usize,
) -> Result<AggregatedCompareReport, String> {
    let mut runs = Vec::new();
    let entries = fs::read_dir(dir)
        .map_err(|err| format!("failed to read raw runs directory {}: {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("read_dir entry failed: {err}"))?;
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".run.json"))
        {
            let raw = fs::read_to_string(&path)
                .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
            let parsed: RawCompareRun = serde_json::from_str(&raw)
                .map_err(|err| format!("invalid raw compare JSON {}: {err}", path.display()))?;
            runs.push(parsed);
        }
    }
    runs.sort_by(|a, b| {
        (&a.track, &a.competitor, &a.routing_style, a.run_index).cmp(&(
            &b.track,
            &b.competitor,
            &b.routing_style,
            b.run_index,
        ))
    });
    Ok(aggregate_runs(&runs, min_repeats))
}
