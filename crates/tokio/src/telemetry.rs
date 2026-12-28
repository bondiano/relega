//! Structured runtime health reporting, lifecycle events, and pluggable sinks.
//!
//! Emitted events exclude tokens, message bodies, raw URLs, raw panic payloads,
//! and unbounded user or session identifiers so default logs and metric labels
//! stay safe and low-cardinality.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::RwLock;
#[cfg(feature = "serde")]
use serde::Serialize;
use tracing::{debug, error, info, trace, warn};

use crate::RejectReason;

/// Overall availability reported by [`crate::Actors::health`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum HealthStatus {
    /// Accepting work within configured capacity limits.
    Healthy,
    /// Graceful shutdown is in progress and new intake is closed.
    Draining,
    /// In-flight or active actor limits are currently saturated.
    Overloaded,
    /// Shutdown completed or the registry did not respond before the probe deadline.
    Unavailable,
}

impl HealthStatus {
    /// Whether the runtime is currently accepting work normally.
    pub const fn is_healthy(self) -> bool {
        matches!(self, Self::Healthy)
    }

    /// Standard HTTP status code for this probe status (`200` or `503`).
    pub const fn http_status_code(self) -> u16 {
        match self {
            Self::Healthy => 200,
            Self::Draining | Self::Overloaded | Self::Unavailable => 503,
        }
    }
}

/// Snapshot returned by a lock-free [`crate::Actors::health`] probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct HealthReport {
    /// Overall availability classification.
    pub status: HealthStatus,
    /// Currently live session owners, including initializing actors.
    pub sessions: usize,
    /// Admitted, unfinished turns across all keys.
    pub in_flight: usize,
    /// Configured global `max_in_flight` limit.
    pub limit: usize,
}

impl HealthReport {
    /// Whether the probe reported [`HealthStatus::Healthy`].
    pub const fn is_healthy(&self) -> bool {
        self.status.is_healthy()
    }

    /// Standard HTTP status code (`200` when healthy, `503` otherwise).
    pub const fn http_status_code(&self) -> u16 {
        self.status.http_status_code()
    }
}

/// Classification of one completed or terminated turn.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnOutcomeKind {
    /// No plugin matched the event.
    Unmatched,
    /// A plugin handled the event without replacing the session.
    Handled,
    /// A plugin committed a new session value.
    Changed,
    /// A plugin returned a typed reply without changing the session.
    Replied,
    /// A plugin committed a new session value and returned a typed reply.
    ChangedAndReplied,
    /// A plugin returned an application error without crashing the actor task.
    HandlerError,
    /// The write-through `on_commit` lifecycle hook failed and rolled back the state change.
    CommitHookError,
    /// The handler exceeded `turn_timeout`.
    Timeout,
    /// The turn panicked and was caught by supervision.
    Panicked,
}

impl TurnOutcomeKind {
    /// Stable low-cardinality string label for logs and metrics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unmatched => "unmatched",
            Self::Handled => "handled",
            Self::Changed => "changed",
            Self::Replied => "replied",
            Self::ChangedAndReplied => "changed_and_replied",
            Self::HandlerError => "handler_error",
            Self::CommitHookError => "commit_hook_error",
            Self::Timeout => "timeout",
            Self::Panicked => "panicked",
        }
    }
}

/// Why an actor worker task exited.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorExitReason {
    /// Evicted after remaining idle with an empty mailbox.
    Idle,
    /// Evicted explicitly by an operator or admin action.
    AdminEvicted,
    /// Session initialization failed, timed out, or panicked.
    InitFailed,
    /// Crash count exceeded the configured restart budget window.
    RestartBudgetExceeded,
    /// Stopped as part of registry shutdown.
    Shutdown,
    /// Mailbox sender closed with no remaining queued work.
    ChannelClosed,
}

impl ActorExitReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::AdminEvicted => "admin_evicted",
            Self::InitFailed => "init_failed",
            Self::RestartBudgetExceeded => "restart_budget_exceeded",
            Self::Shutdown => "shutdown",
            Self::ChannelClosed => "channel_closed",
        }
    }
}

/// Lifecycle phase of a graceful shutdown sequence.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownPhase {
    /// Intake closed and draining started.
    Started,
    /// All admitted turns finished within the grace deadline.
    Drained,
    /// The grace deadline expired before all admitted turns finished.
    TimedOut,
    /// Shutdown hooks ran and worker tasks finished or were aborted.
    Completed,
}

impl ShutdownPhase {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Drained => "drained",
            Self::TimedOut => "timed_out",
            Self::Completed => "completed",
        }
    }
}

/// Classification of one completed or terminated background job.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobOutcomeKind {
    /// Background handler finished without error.
    Succeeded,
    /// Background handler returned an application error.
    HandlerFailed,
    /// Background context creation failed across all retry attempts.
    ContextCreationFailed,
    /// Job was cancelled before or during execution (or aborted on shutdown timeout).
    Cancelled,
    /// Background handler panicked and was isolated.
    Panicked,
}

impl JobOutcomeKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::HandlerFailed => "handler_failed",
            Self::ContextCreationFailed => "context_creation_failed",
            Self::Cancelled => "cancelled",
            Self::Panicked => "panicked",
        }
    }
}

/// Low-cardinality structured lifecycle events emitted by the actor registry.
///
/// Events never carry credentials, message bodies, raw URLs, raw panic payloads,
/// or unbounded user/session identifiers.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeEvent {
    /// A new actor session was spawned for a key.
    ActorSpawned {
        /// Active actor count after spawning.
        active_actors: usize,
    },
    /// An actor exited.
    ActorExited {
        /// Why the actor exited.
        reason: ActorExitReason,
        /// Active actor count after removal.
        active_actors: usize,
    },
    /// A turn panicked inside a supervised actor (payload intentionally omitted to prevent secret leaks).
    ActorPanicked {
        /// Crash count observed for this key within the active window.
        restarts_in_window: usize,
        /// Configured restart limit for the window.
        max_restarts: usize,
    },
    /// A key exceeded its restart budget and entered quarantine.
    ActorQuarantined {
        /// Crash count observed for this key within the active window.
        restarts_in_window: usize,
        /// Configured restart limit for the window.
        max_restarts: usize,
        /// Duration of the sliding budget and quarantine window.
        window: Duration,
    },
    /// An incoming event was rejected before admission.
    AdmissionRejected {
        /// Why admission failed.
        reason: RejectReason,
        /// Admitted turns currently in flight.
        in_flight: usize,
        /// Configured global `max_in_flight` limit.
        limit: usize,
    },
    /// A mailbox overflow policy dropped an older turn or coalesced a new event.
    MailboxOverflow {
        /// True if an older queued turn was dropped (`DropOldest`).
        dropped: bool,
        /// True if the event was merged in place (`Coalesce`).
        coalesced: bool,
    },
    /// An admitted turn started executing.
    TurnStarted {
        /// Admitted turns currently in flight.
        in_flight: usize,
        /// Remaining turns waiting behind this one in the key's mailbox.
        queue_depth: usize,
        /// Time spent waiting in the mailbox before execution started.
        queue_wait: Duration,
    },
    /// A running turn crossed `slow_turn_threshold` before completing or timing out.
    TurnSlow {
        /// Elapsed execution duration when the slow-turn watchdog fired.
        elapsed: Duration,
        /// Static route label if a route had already been selected.
        route: Option<String>,
    },
    /// A turn completed, timed out, failed, or panicked.
    TurnFinished {
        /// Low-cardinality outcome classification.
        outcome: TurnOutcomeKind,
        /// Elapsed turn execution time.
        duration: Duration,
        /// Time spent waiting in the mailbox before execution started.
        queue_wait: Duration,
        /// Admitted turns remaining in flight after releasing this slot.
        in_flight: usize,
    },
    /// A lifecycle `on_commit` hook failed.
    CommitHookFailed {
        /// True when the failure rolled back in-memory state (`CommitMode::WriteThrough`).
        rolled_back: bool,
    },
    /// Session initialization failed or timed out.
    InitFailed {
        /// True when initialization exceeded `init_timeout`.
        timed_out: bool,
    },
    /// Graceful shutdown transitioned to a new phase.
    Shutdown {
        /// Current shutdown phase.
        phase: ShutdownPhase,
        /// Admitted turns still in flight at this phase transition.
        remaining_in_flight: usize,
    },
    /// A background job started executing.
    JobStarted {
        /// Currently running background jobs after starting this job.
        active_jobs: usize,
    },
    /// A background job finished, failed, cancelled, or panicked.
    JobFinished {
        /// Low-cardinality job outcome classification.
        outcome: JobOutcomeKind,
        /// Total context-creation attempts performed.
        context_attempts: u32,
        /// Elapsed wall/virtual execution duration.
        duration: Duration,
    },
    /// One HTTP webhook request completed with a low-cardinality outcome.
    WebhookOutcome {
        /// HTTP status code returned (`200`, `400`, `401`, `413`, `503`).
        status_code: u16,
        /// Whether the update matched a previously confirmed durable receipt.
        duplicate: bool,
        /// Whether the HTTP `200` body carried a single webhook-reply API call.
        used_reply: bool,
    },
    /// A short in-memory `wait` expired via timeout without receiving a matching reply.
    WaitTimedOut,
    /// A short in-memory `wait` was cancelled inside a handler or externally by key.
    WaitCancelled,
    /// An audited operator/admin mutation ran against the registry.
    AdminMutation {
        /// Low-cardinality action name (e.g. `"state_patch"`, `"evict"`, `"unquarantine"`).
        action: &'static str,
    },
}

/// Handle identifying a registered [`TelemetrySink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SinkId(u64);

/// Custom observer for structured [`RuntimeEvent`] notifications.
///
/// Sinks run synchronously outside registry locks. A panicking sink is isolated
/// so it cannot disrupt actor execution or prevent subsequent sinks from
/// observing the event.
pub trait TelemetrySink: Send + Sync + 'static {
    /// Observe one emitted runtime event.
    fn on_event(&self, event: &RuntimeEvent);
}

impl<F> TelemetrySink for F
where
    F: Fn(&RuntimeEvent) + Send + Sync + 'static,
{
    fn on_event(&self, event: &RuntimeEvent) {
        self(event);
    }
}

type SinkSlice = Arc<[(SinkId, Arc<dyn TelemetrySink>)]>;

pub(crate) struct Telemetry {
    next_id: AtomicU64,
    has_sinks: AtomicBool,
    sinks: RwLock<SinkSlice>,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            has_sinks: AtomicBool::new(false),
            sinks: RwLock::new(Arc::from([])),
        }
    }
}

impl Telemetry {
    pub(crate) fn add_sink(&self, sink: impl TelemetrySink) -> SinkId {
        let id = SinkId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let mut guard = self.sinks.write();
        let mut next: Vec<(SinkId, Arc<dyn TelemetrySink>)> = guard.iter().cloned().collect();
        next.push((id, Arc::new(sink)));
        *guard = Arc::from(next);
        self.has_sinks.store(true, Ordering::Release);
        id
    }

    pub(crate) fn remove_sink(&self, id: SinkId) -> bool {
        let mut guard = self.sinks.write();
        let before = guard.len();
        let next: Vec<(SinkId, Arc<dyn TelemetrySink>)> = guard
            .iter()
            .filter(|(existing, _)| *existing != id)
            .cloned()
            .collect();
        let removed = next.len() != before;
        if removed {
            self.has_sinks.store(!next.is_empty(), Ordering::Release);
            *guard = Arc::from(next);
        }
        removed
    }

    #[inline]
    pub(crate) fn has_sinks(&self) -> bool {
        self.has_sinks.load(Ordering::Relaxed)
    }

    #[inline]
    pub(crate) fn needs_turn_events(&self) -> bool {
        self.has_sinks.load(Ordering::Relaxed) || tracing::enabled!(tracing::Level::TRACE)
    }

    #[inline]
    pub(crate) fn emit(&self, event: &RuntimeEvent) {
        trace_event(event);
        if !self.has_sinks.load(Ordering::Acquire) {
            return;
        }
        let snapshot = Arc::clone(&*self.sinks.read());
        for (_, sink) in snapshot.iter() {
            if catch_unwind(AssertUnwindSafe(|| sink.on_event(event))).is_err() {
                warn!("custom telemetry sink panicked");
            }
        }
    }
}

const fn reject_reason_str(reason: RejectReason) -> &'static str {
    match reason {
        RejectReason::NoKey => "no_key",
        RejectReason::Full => "mailbox_full",
        RejectReason::Capacity => "capacity",
        RejectReason::ActorLimit => "actor_limit",
        RejectReason::RestartLimit => "restart_limit",
        RejectReason::HopLimit => "hop_limit",
        RejectReason::Closed => "closed",
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive flat match over every RuntimeEvent variant for structured tracing"
)]
fn trace_event(event: &RuntimeEvent) {
    match event {
        RuntimeEvent::ActorSpawned { active_actors } => {
            debug!(event = "actor_spawned", active_actors, "actor spawned");
        }
        RuntimeEvent::ActorExited {
            reason,
            active_actors,
        } => {
            debug!(
                event = "actor_exited",
                reason = reason.as_str(),
                active_actors,
                "actor exited"
            );
        }
        RuntimeEvent::ActorPanicked {
            restarts_in_window,
            max_restarts,
        } => {
            warn!(
                event = "actor_panicked",
                restarts_in_window, max_restarts, "actor turn panicked"
            );
        }
        RuntimeEvent::ActorQuarantined {
            restarts_in_window,
            max_restarts,
            window,
        } => {
            error!(
                event = "actor_quarantined",
                restarts_in_window,
                max_restarts,
                window_ms = window.as_millis(),
                "actor restart budget exceeded"
            );
        }
        RuntimeEvent::AdmissionRejected {
            reason,
            in_flight,
            limit,
        } => {
            warn!(
                event = "admission_rejected",
                reason = reject_reason_str(*reason),
                in_flight,
                limit,
                "admission rejected"
            );
        }
        RuntimeEvent::TurnStarted {
            in_flight,
            queue_depth,
            queue_wait,
        } => {
            trace!(
                event = "turn_started",
                in_flight,
                queue_depth,
                queue_wait_us = queue_wait.as_micros(),
                "turn started"
            );
        }
        RuntimeEvent::TurnSlow { elapsed, route } => {
            warn!(
                event = "turn_slow",
                elapsed_ms = elapsed.as_millis(),
                route = route.as_deref().unwrap_or("<unknown>"),
                "actor turn exceeded slow threshold"
            );
        }
        RuntimeEvent::TurnFinished {
            outcome,
            duration,
            queue_wait,
            in_flight,
        } => {
            debug!(
                event = "turn_finished",
                outcome = outcome.as_str(),
                duration_us = duration.as_micros(),
                queue_wait_us = queue_wait.as_micros(),
                in_flight,
                "turn finished"
            );
        }
        RuntimeEvent::InitFailed { timed_out } => {
            error!(
                event = "init_failed",
                timed_out, "session initialization failed"
            );
        }
        RuntimeEvent::Shutdown {
            phase,
            remaining_in_flight,
        } => {
            info!(
                event = "shutdown",
                phase = phase.as_str(),
                remaining_in_flight,
                "registry shutdown"
            );
        }
        other => trace_subsystem_event(other),
    }
}

fn trace_subsystem_event(event: &RuntimeEvent) {
    match event {
        RuntimeEvent::MailboxOverflow { dropped, coalesced } => {
            warn!(
                event = "mailbox_overflow",
                dropped, coalesced, "mailbox overflow policy triggered"
            );
        }
        RuntimeEvent::CommitHookFailed { rolled_back } => {
            error!(
                event = "commit_hook_failed",
                rolled_back, "actor on_commit hook failed"
            );
        }
        RuntimeEvent::JobStarted { active_jobs } => {
            debug!(event = "job_started", active_jobs, "background job started");
        }
        RuntimeEvent::JobFinished {
            outcome,
            context_attempts,
            duration,
        } => {
            debug!(
                event = "job_finished",
                outcome = outcome.as_str(),
                context_attempts,
                duration_us = duration.as_micros(),
                "background job finished"
            );
        }
        RuntimeEvent::WebhookOutcome {
            status_code,
            duplicate,
            used_reply,
        } => {
            debug!(
                event = "webhook_outcome",
                status_code, duplicate, used_reply, "webhook request completed"
            );
        }
        RuntimeEvent::WaitTimedOut => {
            debug!(event = "wait_timed_out", "short wait timed out");
        }
        RuntimeEvent::WaitCancelled => {
            debug!(event = "wait_cancelled", "short wait cancelled");
        }
        RuntimeEvent::AdminMutation { action } => {
            info!(event = "admin_mutation", action, "admin mutation executed");
        }
        _ => {}
    }
}
