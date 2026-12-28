//! Latency percentiles, throughput calculations, RSS probing, and tabular/JSON reporting.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::{self, Command};
use std::time::Duration;

use serde::Serialize;

/// Aggregated latency distribution in microseconds for a measured stream of samples.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LatencySummary {
    /// Total number of recorded latency samples.
    pub count: usize,
    /// Minimum observed latency in microseconds.
    pub min_us: f64,
    /// Arithmetic mean latency in microseconds.
    pub mean_us: f64,
    /// Median (50th percentile) latency in microseconds.
    pub p50_us: f64,
    /// 95th percentile latency in microseconds.
    pub p95_us: f64,
    /// 99th percentile latency in microseconds.
    pub p99_us: f64,
    /// 99.9th percentile latency in microseconds.
    pub p999_us: f64,
    /// Maximum observed latency in microseconds.
    pub max_us: f64,
}

impl LatencySummary {
    /// Compute percentile summary statistics from raw [`Duration`] samples.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "latency summaries report floating-point microseconds"
    )]
    pub fn from_durations(samples: &[Duration]) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        let mut sorted: Vec<f64> = samples
            .iter()
            .map(|d| d.as_secs_f64() * 1_000_000.0)
            .collect();
        sorted.sort_by(f64::total_cmp);
        let sum: f64 = sorted.iter().copied().sum();
        Self {
            count: sorted.len(),
            min_us: sorted[0],
            mean_us: sum / (sorted.len() as f64),
            p50_us: percentile(&sorted, 0.50),
            p95_us: percentile(&sorted, 0.95),
            p99_us: percentile(&sorted, 0.99),
            p999_us: percentile(&sorted, 0.999),
            max_us: sorted[sorted.len() - 1],
        }
    }

    /// Format `p50 / p95 / p99` in human-readable units (`us` or `ms`).
    #[must_use]
    pub fn format_p50_p95_p99(&self) -> String {
        if self.count == 0 {
            return String::from("n/a");
        }
        format!(
            "{} / {} / {}",
            fmt_us(self.p50_us),
            fmt_us(self.p95_us),
            fmt_us(self.p99_us),
        )
    }
}

/// Single row produced by an internal Relega microbenchmark.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InternalBenchRow {
    /// Benchmark group (`I1..I9`).
    pub group: String,
    /// Specific benchmark case name.
    pub name: String,
    /// Number of measured iterations per series.
    pub iterations: usize,
    /// Median wall time per iteration in nanoseconds.
    pub ns_per_op: f64,
    /// Derived throughput in operations per second.
    pub ops_per_sec: f64,
    /// Optional supplementary diagnostic note (struct bytes, future bytes, RSS, etc.).
    pub detail: String,
}

impl InternalBenchRow {
    /// Build a row from a median per-operation duration in nanoseconds.
    #[must_use]
    pub fn new(
        group: impl Into<String>,
        name: impl Into<String>,
        iterations: usize,
        ns_per_op: f64,
        detail: impl Into<String>,
    ) -> Self {
        let ops_per_sec = if ns_per_op > 0.0 {
            1_000_000_000.0 / ns_per_op
        } else {
            0.0
        };
        Self {
            group: group.into(),
            name: name.into(),
            iterations,
            ns_per_op,
            ops_per_sec,
            detail: detail.into(),
        }
    }
}

/// Result report produced by an end-to-end Telegram bot scenario (`S1..S6`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScenarioReport {
    /// Scenario identifier (for example `S1-webhook-zero`).
    pub id: String,
    /// Short human-readable scenario title.
    pub title: String,
    /// Wall-clock duration of the measured window in milliseconds.
    pub elapsed_ms: f64,
    /// Total updates injected into the mock Bot API or webhook endpoint.
    pub updates_injected: u64,
    /// Total outbound Bot API replies correlated by the mock server.
    pub replies_received: u64,
    /// Sustained end-to-end reply throughput in replies per second.
    pub throughput_rps: f64,
    /// End-to-end latency for healthy/normal chats (inject -> Bot API reply).
    pub e2e_latency: LatencySummary,
    /// End-to-end latency for slow/noisy chats when applicable.
    pub noisy_latency: Option<LatencySummary>,
    /// End-to-end latency for priority `pre_checkout_query` updates when applicable.
    pub priority_latency: Option<LatencySummary>,
    /// Webhook HTTP `POST -> response` latency when running in webhook mode.
    pub webhook_ack_latency: Option<LatencySummary>,
    /// Process RSS measured after the scenario completed, in KiB.
    pub rss_kib: u64,
    /// Scenario-specific counters (status codes, rejections, 429s, duplicates, etc.).
    pub counters: BTreeMap<String, u64>,
    /// Concise verification note explaining what the scenario proved.
    pub note: String,
}

/// Format internal microbenchmark rows as a Markdown table.
#[must_use]
pub fn format_internal_markdown(rows: &[InternalBenchRow]) -> String {
    let mut out = String::from(
        "| Group | Benchmark | Time/op | Throughput | Details |\n\
         | --- | --- | ---: | ---: | --- |\n",
    );
    for row in rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            row.group,
            row.name,
            fmt_ns(row.ns_per_op),
            fmt_ops(row.ops_per_sec),
            row.detail,
        );
    }
    out
}

/// Format scenario benchmark reports as a Markdown table.
#[must_use]
pub fn format_scenarios_markdown(reports: &[ScenarioReport]) -> String {
    let mut out = String::from(
        "| Scenario | Updates / Replies | Throughput | Healthy E2E p50 / p95 / p99 | RSS | Notes |\n\
         | --- | ---: | ---: | ---: | ---: | --- |\n",
    );
    for r in reports {
        let _ = writeln!(
            out,
            "| {} | {} / {} | {:.0} rps | {} | {} MiB | {} |",
            r.id,
            r.updates_injected,
            r.replies_received,
            r.throughput_rps,
            r.e2e_latency.format_p50_p95_p99(),
            r.rss_kib / 1024,
            r.note,
        );
    }
    out
}

/// Read the current process resident set size (RSS) in KiB using `ps`.
///
/// Returns `0` if `ps` is unavailable on the host platform.
#[must_use]
pub fn current_rss_kib() -> u64 {
    let pid = process::id().to_string();
    let Ok(out) = Command::new("ps").args(["-o", "rss=", "-p", &pid]).output() else {
        return 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
}

/// Format a microsecond value with adaptive precision (`us` below 1 ms, `ms` above).
#[must_use]
pub fn fmt_us(us: f64) -> String {
    if us >= 1_000.0 {
        format!("{:.2} ms", us / 1_000.0)
    } else {
        format!("{us:.1} us")
    }
}

/// Format a nanosecond duration with adaptive units (`ns`, `us`, or `ms`).
#[must_use]
pub fn fmt_ns(ns: f64) -> String {
    if ns >= 1_000_000.0 {
        format!("{:.2} ms", ns / 1_000_000.0)
    } else if ns >= 1_000.0 {
        format!("{:.2} us", ns / 1_000.0)
    } else {
        format!("{ns:.1} ns")
    }
}

/// Format throughput in human-readable `ops/s`, `k ops/s`, or `M ops/s`.
#[must_use]
pub fn fmt_ops(ops: f64) -> String {
    if ops >= 1_000_000.0 {
        format!("{:.2} M/s", ops / 1_000_000.0)
    } else if ops >= 1_000.0 {
        format!("{:.1} k/s", ops / 1_000.0)
    } else {
        format!("{ops:.1} /s")
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile index is clamped to 0..=sorted.len()-1"
)]
fn percentile(sorted: &[f64], q: f64) -> f64 {
    let max_idx = sorted.len() - 1;
    let raw = (q * max_idx as f64).round();
    let idx = if raw <= 0.0 {
        0
    } else {
        (raw as usize).min(max_idx)
    };
    sorted[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_percentiles_accurately() {
        let samples: Vec<Duration> = (1..=100).map(Duration::from_micros).collect();
        let summary = LatencySummary::from_durations(&samples);
        assert_eq!(summary.count, 100);
        assert!((summary.min_us - 1.0).abs() < 1e-6);
        assert!((summary.max_us - 100.0).abs() < 1e-6);
        assert!((summary.p50_us - 51.0).abs() <= 1.0);
        assert!((summary.p95_us - 95.0).abs() <= 1.0);
        assert!((summary.p99_us - 99.0).abs() <= 1.0);
    }
}
