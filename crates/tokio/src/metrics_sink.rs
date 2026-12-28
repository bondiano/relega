//! Opt-in `metrics` crate [`TelemetrySink`] adapter (`feature = "metrics"`).
//!
//! Exports every low-cardinality [`RuntimeEvent`] emitted by [`crate::Actors`],
//! [`crate::WebhookHandle`], and [`crate::JobRunner`] through the standard `metrics` facade
//! (compatible with `metrics-exporter-prometheus` and `examples/grafana/relega.json`).

use metrics::{counter, gauge, histogram};

use crate::RejectReason;
use crate::telemetry::{
    ActorExitReason, JobOutcomeKind, RuntimeEvent, ShutdownPhase, TelemetrySink, TurnOutcomeKind,
};

/// Metric names emitted by [`MetricsSink`] when `feature = "metrics"` is enabled.
///
/// Kept in sync with `examples/grafana/relega.json`.
pub const RUNTIME_METRIC_NAMES: &[&str] = &[
    "relega_actors_active",
    "relega_actors_spawned_total",
    "relega_actors_exited_total",
    "relega_actors_panicked_total",
    "relega_actors_quarantined_total",
    "relega_admission_rejected_total",
    "relega_turns_in_flight",
    "relega_turns_queue_depth",
    "relega_turns_total",
    "relega_turn_duration_seconds",
    "relega_init_failed_total",
    "relega_shutdown_phase_total",
    "relega_jobs_active",
    "relega_jobs_total",
    "relega_job_duration_seconds",
    "relega_webhook_outcomes_total",
    "relega_waits_timed_out_total",
    "relega_waits_cancelled_total",
];

/// [`TelemetrySink`] forwarding low-cardinality [`RuntimeEvent`] observations to the
/// `metrics` crate facade (for example Prometheus via `metrics-exporter-prometheus`).
///
/// Register via `actors.add_sink(MetricsSink::new())`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MetricsSink;

impl MetricsSink {
    /// Create a [`MetricsSink`] adapter.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "gauge counts fit well within f64 exact integer range for runtime actor/job totals"
)]
const fn usize_to_f64(value: usize) -> f64 {
    value as f64
}

const fn reject_reason_label(reason: RejectReason) -> &'static str {
    match reason {
        RejectReason::NoKey => "no_key",
        RejectReason::Full => "mailbox_full",
        RejectReason::Capacity => "capacity",
        RejectReason::ActorLimit => "actor_limit",
        RejectReason::RestartLimit => "restart_limit",
        RejectReason::Closed => "closed",
    }
}

const fn exit_reason_label(reason: ActorExitReason) -> &'static str {
    match reason {
        ActorExitReason::Idle => "idle",
        ActorExitReason::InitFailed => "init_failed",
        ActorExitReason::RestartBudgetExceeded => "restart_budget_exceeded",
        ActorExitReason::Shutdown => "shutdown",
        ActorExitReason::ChannelClosed => "channel_closed",
    }
}

const fn turn_outcome_label(outcome: TurnOutcomeKind) -> &'static str {
    match outcome {
        TurnOutcomeKind::Unmatched => "unmatched",
        TurnOutcomeKind::Handled => "handled",
        TurnOutcomeKind::Changed => "changed",
        TurnOutcomeKind::HandlerError => "handler_error",
        TurnOutcomeKind::Timeout => "timeout",
        TurnOutcomeKind::Panicked => "panicked",
    }
}

const fn shutdown_phase_label(phase: ShutdownPhase) -> &'static str {
    match phase {
        ShutdownPhase::Started => "started",
        ShutdownPhase::Drained => "drained",
        ShutdownPhase::TimedOut => "timed_out",
        ShutdownPhase::Completed => "completed",
    }
}

const fn job_outcome_label(outcome: JobOutcomeKind) -> &'static str {
    match outcome {
        JobOutcomeKind::Succeeded => "succeeded",
        JobOutcomeKind::HandlerFailed => "handler_failed",
        JobOutcomeKind::ContextCreationFailed => "context_creation_failed",
        JobOutcomeKind::Cancelled => "cancelled",
        JobOutcomeKind::Panicked => "panicked",
    }
}

const fn status_label(code: u16) -> &'static str {
    match code {
        200 => "200",
        400 => "400",
        401 => "401",
        403 => "403",
        404 => "404",
        413 => "413",
        503 => "503",
        _ => "other",
    }
}

const fn bool_label(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

impl TelemetrySink for MetricsSink {
    fn on_event(&self, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::ActorSpawned { active_actors } => {
                counter!("relega_actors_spawned_total").increment(1);
                gauge!("relega_actors_active").set(usize_to_f64(*active_actors));
            }
            RuntimeEvent::ActorExited {
                reason,
                active_actors,
            } => {
                counter!(
                    "relega_actors_exited_total",
                    "reason" => exit_reason_label(*reason)
                )
                .increment(1);
                gauge!("relega_actors_active").set(usize_to_f64(*active_actors));
            }
            RuntimeEvent::ActorPanicked { .. } => {
                counter!("relega_actors_panicked_total").increment(1);
            }
            RuntimeEvent::ActorQuarantined { .. } => {
                counter!("relega_actors_quarantined_total").increment(1);
            }
            RuntimeEvent::AdmissionRejected { reason, .. } => {
                counter!(
                    "relega_admission_rejected_total",
                    "reason" => reject_reason_label(*reason)
                )
                .increment(1);
            }
            RuntimeEvent::TurnStarted {
                in_flight,
                queue_depth,
            } => {
                gauge!("relega_turns_in_flight").set(usize_to_f64(*in_flight));
                histogram!("relega_turns_queue_depth").record(usize_to_f64(*queue_depth));
            }
            RuntimeEvent::TurnFinished {
                outcome,
                duration,
                in_flight,
            } => {
                let label = turn_outcome_label(*outcome);
                counter!("relega_turns_total", "outcome" => label).increment(1);
                histogram!("relega_turn_duration_seconds", "outcome" => label)
                    .record(duration.as_secs_f64());
                gauge!("relega_turns_in_flight").set(usize_to_f64(*in_flight));
            }
            RuntimeEvent::InitFailed { timed_out } => {
                counter!(
                    "relega_init_failed_total",
                    "timed_out" => bool_label(*timed_out)
                )
                .increment(1);
            }
            RuntimeEvent::Shutdown { phase, .. } => {
                counter!(
                    "relega_shutdown_phase_total",
                    "phase" => shutdown_phase_label(*phase)
                )
                .increment(1);
            }
            RuntimeEvent::JobStarted { active_jobs } => {
                gauge!("relega_jobs_active").set(usize_to_f64(*active_jobs));
            }
            RuntimeEvent::JobFinished {
                outcome, duration, ..
            } => {
                let label = job_outcome_label(*outcome);
                counter!("relega_jobs_total", "outcome" => label).increment(1);
                histogram!("relega_job_duration_seconds", "outcome" => label)
                    .record(duration.as_secs_f64());
            }
            RuntimeEvent::WebhookOutcome {
                status_code,
                duplicate,
                used_reply,
            } => {
                counter!(
                    "relega_webhook_outcomes_total",
                    "status" => status_label(*status_code),
                    "duplicate" => bool_label(*duplicate),
                    "used_reply" => bool_label(*used_reply)
                )
                .increment(1);
            }
            RuntimeEvent::WaitTimedOut => {
                counter!("relega_waits_timed_out_total").increment(1);
            }
            RuntimeEvent::WaitCancelled => {
                counter!("relega_waits_cancelled_total").increment(1);
            }
        }
    }
}
