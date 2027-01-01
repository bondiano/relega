//! Lock-free cluster observability counters, latency histograms, Prometheus text exposition,
//! and optional `metrics` (`0.25`) facade integration (`feature = "metrics"`).

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Standard latency histogram bucket upper bounds in seconds (0.5 ms .. 5 s).
pub const LATENCY_BUCKETS_SECS: [f64; 13] = [
    0.000_5, 0.001, 0.002_5, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0,
];

const LATENCY_BUCKETS_MICROS: [u64; 13] = [
    500, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000,
    2_500_000, 5_000_000,
];

/// Lock-free Prometheus-compatible latency histogram stored in integer microseconds.
#[derive(Debug, Default)]
pub struct AtomicLatencyHistogram {
    buckets: [AtomicU64; 13],
    count: AtomicU64,
    sum_micros: AtomicU64,
}

impl AtomicLatencyHistogram {
    /// Construct a zero-initialized histogram usable in `static` items.
    #[must_use]
    pub const fn default_const() -> Self {
        Self {
            buckets: [
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
            ],
            count: AtomicU64::new(0),
            sum_micros: AtomicU64::new(0),
        }
    }

    /// Record one duration sample into this histogram.
    pub fn observe(&self, duration: Duration) {
        let micros = u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_micros.fetch_add(micros, Ordering::Relaxed);
        for (idx, &bound) in LATENCY_BUCKETS_MICROS.iter().enumerate() {
            if micros <= bound {
                self.buckets[idx].fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Total number of recorded observations.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// Cumulative observed time in seconds.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "Prometheus exposition formats cumulative durations as f64 seconds"
    )]
    pub fn sum_secs(&self) -> f64 {
        (self.sum_micros.load(Ordering::Relaxed) as f64) / 1_000_000.0
    }

    /// Render this histogram in Prometheus text exposition format (`0.0.4`).
    pub fn render_prometheus(&self, out: &mut String, name: &str, help: &str) {
        let _ = writeln!(out, "# HELP {name} {help}");
        let _ = writeln!(out, "# TYPE {name} histogram");
        for (idx, &bound) in LATENCY_BUCKETS_SECS.iter().enumerate() {
            let c = self.buckets[idx].load(Ordering::Relaxed);
            let _ = writeln!(out, "{name}_bucket{{le=\"{bound}\"}} {c}");
        }
        let total = self.count();
        let _ = writeln!(out, "{name}_bucket{{le=\"+Inf\"}} {total}");
        let _ = writeln!(out, "{name}_sum {:.6}", self.sum_secs());
        let _ = writeln!(out, "{name}_count {total}");
    }
}

/// Process-wide WAL `fsync` histogram updated directly by [`crate::disk`] workers so
/// low-level disk writers need not depend on `NodeInner`.
static GLOBAL_WAL_FSYNC_HIST: AtomicLatencyHistogram = AtomicLatencyHistogram {
    buckets: [
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
    ],
    count: AtomicU64::new(0),
    sum_micros: AtomicU64::new(0),
};

/// Record one durable WAL `fsync`/`F_FULLFSYNC` latency sample.
pub(crate) fn record_wal_fsync(duration: Duration) {
    GLOBAL_WAL_FSYNC_HIST.observe(duration);
    #[cfg(feature = "metrics")]
    metrics::histogram!("relega_wal_fsync_duration_seconds").record(duration.as_secs_f64());
}

/// Per-node lock-free cluster telemetry registry powering [`crate::ClusterNode::metrics_snapshot`],
/// Prometheus `/metrics`, and optional `metrics` (`0.25`) facade emission.
#[derive(Debug, Default)]
pub struct ClusterTelemetry {
    /// End-to-end Multi-Paxos proposal commit latency histogram.
    pub paxos_commit: AtomicLatencyHistogram,
    /// Linearizable `ReadIndex` / follower-read latency histogram.
    pub read_index: AtomicLatencyHistogram,
    /// Total leader changes observed across hosted shards.
    pub leader_changes_total: AtomicU64,
    /// Total `PreVote` rounds started / messages processed.
    pub pre_votes_total: AtomicU64,
    /// Total proposals rejected by admission backpressure or byte budget limits.
    pub backpressure_rejected_total: AtomicU64,
    /// Total successful mTLS hot reloads.
    pub tls_reloads_ok_total: AtomicU64,
    /// Total failed mTLS hot reloads.
    pub tls_reloads_error_total: AtomicU64,
    /// Total SWIM peer state transitions (`Alive`/`Suspect`/`Draining`/`Dead`).
    pub swim_transitions_total: AtomicU64,
}

impl ClusterTelemetry {
    /// Record one committed Paxos proposal latency.
    pub fn record_paxos_commit(&self, duration: Duration) {
        self.paxos_commit.observe(duration);
        #[cfg(feature = "metrics")]
        metrics::histogram!("relega_paxos_commit_duration_seconds").record(duration.as_secs_f64());
    }

    /// Record one linearizable `ReadIndex` or true follower-read latency.
    pub fn record_read_index(&self, duration: Duration) {
        self.read_index.observe(duration);
        #[cfg(feature = "metrics")]
        metrics::histogram!("relega_read_index_duration_seconds").record(duration.as_secs_f64());
    }

    /// Record a shard leadership change.
    pub fn record_leader_change(&self) {
        self.leader_changes_total.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("relega_leader_changes_total").increment(1);
    }

    /// Record a `PreVote` round or vote outcome (`"started"`, `"granted"`, `"rejected"`).
    pub fn record_pre_vote(&self, outcome: &'static str) {
        self.pre_votes_total.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("relega_pre_votes_total", "outcome" => outcome).increment(1);
        let _ = outcome;
    }

    /// Record a backpressure or overload rejection (`"admission"`, `"bytes"`, `"applier"`, `"control"`).
    pub fn record_backpressure_rejected(&self, reason: &'static str) {
        self.backpressure_rejected_total
            .fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("relega_backpressure_rejected_total", "reason" => reason).increment(1);
        let _ = reason;
    }

    /// Record an mTLS hot-reload attempt (`ok = true` on success, `false` on error).
    pub fn record_tls_reload(&self, ok: bool) {
        if ok {
            self.tls_reloads_ok_total.fetch_add(1, Ordering::Relaxed);
        } else {
            self.tls_reloads_error_total.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "metrics")]
        {
            let result = if ok { "ok" } else { "error" };
            metrics::counter!("relega_tls_reloads_total", "result" => result).increment(1);
        }
    }

    /// Record a SWIM peer state transition (`"alive"`, `"suspect"`, `"draining"`, `"dead"`).
    pub fn record_swim_transition(&self, to_state: &'static str) {
        self.swim_transitions_total.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("relega_swim_transitions_total", "state" => to_state).increment(1);
        let _ = to_state;
    }
}

/// Point-in-time snapshot of live cluster node metrics for JSON inspection and Prometheus `/metrics`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClusterMetricsSnapshot {
    /// Total committed Paxos proposals observed on this node.
    pub paxos_commits_total: u64,
    /// Total durable WAL `fsync`/`F_FULLFSYNC` operations observed across this process.
    pub wal_fsyncs_total: u64,
    /// Total linearizable `ReadIndex` / follower reads observed on this node.
    pub read_index_total: u64,
    /// Total shard leader changes observed on this node.
    pub leader_changes_total: u64,
    /// Total `PreVote` events observed on this node.
    pub pre_votes_total: u64,
    /// Total requests rejected due to admission/overload backpressure.
    pub backpressure_rejected_total: u64,
    /// Total successful mTLS reloads.
    pub tls_reloads_ok_total: u64,
    /// Total failed mTLS reloads.
    pub tls_reloads_error_total: u64,
    /// Total SWIM membership transitions.
    pub swim_transitions_total: u64,
    /// Maximum unapplied `redb`/opaque lag in consensus slots across hosted shards.
    pub redb_lag_slots: u64,
    /// Total bytes occupied by live WAL segments on this node.
    pub wal_segment_bytes: u64,
    /// Count of SWIM peers in `Alive` state.
    pub swim_peers_alive: u64,
    /// Count of SWIM peers in `Suspect` state.
    pub swim_peers_suspect: u64,
    /// Count of SWIM peers in `Draining` state.
    pub swim_peers_draining: u64,
    /// Count of SWIM peers in `Dead` state.
    pub swim_peers_dead: u64,
    /// Total configured non-voting learners across hosted shards.
    pub learners_count: u64,
}

impl ClusterMetricsSnapshot {
    /// Push current gauge values into the `metrics` (`0.25`) facade when `feature = "metrics"` is active.
    pub fn emit_gauges(&self) {
        #[cfg(feature = "metrics")]
        {
            #[expect(
                clippy::cast_precision_loss,
                reason = "metrics::gauge! records f64 gauge values"
            )]
            {
                metrics::gauge!("relega_redb_lag_slots").set(self.redb_lag_slots as f64);
                metrics::gauge!("relega_wal_segment_bytes").set(self.wal_segment_bytes as f64);
                metrics::gauge!("relega_swim_peers_by_state", "state" => "alive")
                    .set(self.swim_peers_alive as f64);
                metrics::gauge!("relega_swim_peers_by_state", "state" => "suspect")
                    .set(self.swim_peers_suspect as f64);
                metrics::gauge!("relega_swim_peers_by_state", "state" => "draining")
                    .set(self.swim_peers_draining as f64);
                metrics::gauge!("relega_swim_peers_by_state", "state" => "dead")
                    .set(self.swim_peers_dead as f64);
                metrics::gauge!("relega_learners_count").set(self.learners_count as f64);
            }
        }
    }

    /// Render this snapshot + live histograms + optional opaque storage fragment as Prometheus text.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "declarative Prometheus 0.0.4 exposition rendering across all cluster histograms, counters, and gauges"
    )]
    pub fn render_prometheus(&self, telemetry: &ClusterTelemetry, opaque_fragment: &str) -> String {
        let mut out = String::with_capacity(2048);
        telemetry.paxos_commit.render_prometheus(
            &mut out,
            "relega_paxos_commit_duration_seconds",
            "End-to-end Multi-Paxos proposal commit latency in seconds.",
        );
        GLOBAL_WAL_FSYNC_HIST.render_prometheus(
            &mut out,
            "relega_wal_fsync_duration_seconds",
            "Durable Paxos WAL fsync/F_FULLFSYNC latency in seconds.",
        );
        telemetry.read_index.render_prometheus(
            &mut out,
            "relega_read_index_duration_seconds",
            "Linearizable ReadIndex and follower-read latency in seconds.",
        );

        let _ = writeln!(
            out,
            "# HELP relega_leader_changes_total Total shard leader changes observed."
        );
        let _ = writeln!(out, "# TYPE relega_leader_changes_total counter");
        let _ = writeln!(
            out,
            "relega_leader_changes_total {}",
            self.leader_changes_total
        );

        let _ = writeln!(
            out,
            "# HELP relega_pre_votes_total Total PreVote election events observed."
        );
        let _ = writeln!(out, "# TYPE relega_pre_votes_total counter");
        let _ = writeln!(out, "relega_pre_votes_total {}", self.pre_votes_total);

        let _ = writeln!(
            out,
            "# HELP relega_backpressure_rejected_total Total proposals rejected by backpressure or overload limits."
        );
        let _ = writeln!(out, "# TYPE relega_backpressure_rejected_total counter");
        let _ = writeln!(
            out,
            "relega_backpressure_rejected_total {}",
            self.backpressure_rejected_total
        );

        let _ = writeln!(
            out,
            "# HELP relega_tls_reloads_total Total mTLS hot-reload attempts by outcome."
        );
        let _ = writeln!(out, "# TYPE relega_tls_reloads_total counter");
        let _ = writeln!(
            out,
            "relega_tls_reloads_total{{result=\"ok\"}} {}",
            self.tls_reloads_ok_total
        );
        let _ = writeln!(
            out,
            "relega_tls_reloads_total{{result=\"error\"}} {}",
            self.tls_reloads_error_total
        );

        let _ = writeln!(
            out,
            "# HELP relega_swim_transitions_total Total SWIM membership peer state transitions."
        );
        let _ = writeln!(out, "# TYPE relega_swim_transitions_total counter");
        let _ = writeln!(
            out,
            "relega_swim_transitions_total {}",
            self.swim_transitions_total
        );

        let _ = writeln!(
            out,
            "# HELP relega_redb_lag_slots Maximum unapplied redb/opaque slot lag across hosted shards."
        );
        let _ = writeln!(out, "# TYPE relega_redb_lag_slots gauge");
        let _ = writeln!(out, "relega_redb_lag_slots {}", self.redb_lag_slots);

        let _ = writeln!(
            out,
            "# HELP relega_wal_segment_bytes Total live Paxos WAL bytes on this node."
        );
        let _ = writeln!(out, "# TYPE relega_wal_segment_bytes gauge");
        let _ = writeln!(out, "relega_wal_segment_bytes {}", self.wal_segment_bytes);

        let _ = writeln!(
            out,
            "# HELP relega_swim_peers_by_state Number of known SWIM peers grouped by liveness state."
        );
        let _ = writeln!(out, "# TYPE relega_swim_peers_by_state gauge");
        let _ = writeln!(
            out,
            "relega_swim_peers_by_state{{state=\"alive\"}} {}",
            self.swim_peers_alive
        );
        let _ = writeln!(
            out,
            "relega_swim_peers_by_state{{state=\"suspect\"}} {}",
            self.swim_peers_suspect
        );
        let _ = writeln!(
            out,
            "relega_swim_peers_by_state{{state=\"draining\"}} {}",
            self.swim_peers_draining
        );
        let _ = writeln!(
            out,
            "relega_swim_peers_by_state{{state=\"dead\"}} {}",
            self.swim_peers_dead
        );

        let _ = writeln!(
            out,
            "# HELP relega_learners_count Total non-voting learners attached to hosted shards."
        );
        let _ = writeln!(out, "# TYPE relega_learners_count gauge");
        let _ = writeln!(out, "relega_learners_count {}", self.learners_count);

        if !opaque_fragment.is_empty() {
            out.push_str(opaque_fragment);
            if !opaque_fragment.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }
}

/// Export process-wide WAL `fsync` sample count (for [`ClusterMetricsSnapshot`]).
pub(crate) fn global_wal_fsync_count() -> u64 {
    GLOBAL_WAL_FSYNC_HIST.count()
}
