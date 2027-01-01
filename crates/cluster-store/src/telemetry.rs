//! Lock-free storage, online-split, and archive observability counters/histograms plus
//! optional `metrics` (`0.25`) facade integration (`feature = "metrics"`).

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use relega_cluster_net::AtomicLatencyHistogram;

static REDB_APPLY_HIST: AtomicLatencyHistogram = AtomicLatencyHistogram::default_const();
static SPLIT_PHASE_HIST: AtomicLatencyHistogram = AtomicLatencyHistogram::default_const();
static ARCHIVE_UPLOAD_HIST: AtomicLatencyHistogram = AtomicLatencyHistogram::default_const();
static REDB_CHECKPOINTS_TOTAL: AtomicU64 = AtomicU64::new(0);

/// Record one `redb` materialized batch-apply latency sample.
pub fn record_redb_apply(duration: Duration) {
    REDB_APPLY_HIST.observe(duration);
    #[cfg(feature = "metrics")]
    metrics::histogram!("relega_redb_apply_duration_seconds").record(duration.as_secs_f64());
}

/// Record one `redb` durable `Durability::Immediate` checkpoint completion.
pub fn record_redb_checkpoint() {
    REDB_CHECKPOINTS_TOTAL.fetch_add(1, Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("relega_redb_checkpoints_total").increment(1);
}

/// Record one online shard split/merge phase latency sample.
pub fn record_split_phase(phase: &'static str, duration: Duration) {
    SPLIT_PHASE_HIST.observe(duration);
    #[cfg(feature = "metrics")]
    metrics::histogram!("relega_split_phase_duration_seconds", "phase" => phase)
        .record(duration.as_secs_f64());
    let _ = phase;
}

/// Record one tiered snapshot or WAL segment archive upload latency sample.
pub fn record_archive_upload(kind: &'static str, duration: Duration) {
    ARCHIVE_UPLOAD_HIST.observe(duration);
    #[cfg(feature = "metrics")]
    metrics::histogram!("relega_archive_upload_duration_seconds", "kind" => kind)
        .record(duration.as_secs_f64());
    let _ = kind;
}

/// Snapshot of storage-layer counters for assertions and diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreMetricsSnapshot {
    /// Total `redb` batch applies recorded.
    pub redb_applies_total: u64,
    /// Total durable `redb` checkpoints recorded.
    pub redb_checkpoints_total: u64,
    /// Total online split/merge phase observations recorded.
    pub split_phases_total: u64,
    /// Total snapshot/WAL archive uploads recorded.
    pub archive_uploads_total: u64,
}

/// Capture current lock-free [`StoreMetricsSnapshot`].
#[must_use]
pub fn store_metrics_snapshot() -> StoreMetricsSnapshot {
    StoreMetricsSnapshot {
        redb_applies_total: REDB_APPLY_HIST.count(),
        redb_checkpoints_total: REDB_CHECKPOINTS_TOTAL.load(Ordering::Relaxed),
        split_phases_total: SPLIT_PHASE_HIST.count(),
        archive_uploads_total: ARCHIVE_UPLOAD_HIST.count(),
    }
}

/// Render all `relega-cluster-store` Prometheus metrics as a text exposition fragment.
#[must_use]
pub fn render_store_prometheus_metrics() -> String {
    let mut out = String::with_capacity(1024);
    REDB_APPLY_HIST.render_prometheus(
        &mut out,
        "relega_redb_apply_duration_seconds",
        "Materialized redb WriteTransaction apply latency in seconds.",
    );
    SPLIT_PHASE_HIST.render_prometheus(
        &mut out,
        "relega_split_phase_duration_seconds",
        "Online shard split/merge phase latency in seconds.",
    );
    ARCHIVE_UPLOAD_HIST.render_prometheus(
        &mut out,
        "relega_archive_upload_duration_seconds",
        "Tiered archive snapshot and WAL segment upload latency in seconds.",
    );
    let _ = writeln!(
        out,
        "# HELP relega_redb_checkpoints_total Total durable redb Immediate checkpoints flushed."
    );
    let _ = writeln!(out, "# TYPE relega_redb_checkpoints_total counter");
    let _ = writeln!(
        out,
        "relega_redb_checkpoints_total {}",
        REDB_CHECKPOINTS_TOTAL.load(Ordering::Relaxed)
    );
    out
}
