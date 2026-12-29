//! Lock-free per-actor telemetry, opt-in flight recorder, targeted live tapping,
//! live route heatmap, and safe admin mutation contracts.

use std::collections::VecDeque;
use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use relega_core::wait::WaitAttemptId;
use rustc_hash::FxHashMap;
#[cfg(feature = "serde")]
use serde::Serialize;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::telemetry::TurnOutcomeKind;

/// Monotonic wall-clock epoch milliseconds for diagnostic timestamps.
#[must_use]
pub(crate) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Compact per-turn diagnostic entry stored inside an actor's opt-in flight-recorder ring buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct TurnRecord {
    /// Monotonic 1-based sequence number of this turn on the actor.
    pub seq: u64,
    /// Wall-clock UTC epoch milliseconds when the turn finished.
    pub timestamp_ms: u64,
    /// Matched route path (`group/leaf`), if any.
    pub route_path: Option<String>,
    /// Low-cardinality outcome classification.
    pub outcome: String,
    /// Interaction with an active short `wait`, if any.
    pub wait_step: Option<String>,
    /// Stage name before the turn (when `Scene::stage_name()` or stage extractor is configured).
    pub stage_before: Option<String>,
    /// Stage name after the turn.
    pub stage_after: Option<String>,
    /// Time spent waiting in the actor mailbox before execution started (microseconds).
    pub queue_wait_us: u64,
    /// Handler execution duration (microseconds).
    pub exec_us: u64,
    /// Redacted error or panic category when the turn did not succeed.
    pub error_kind: Option<String>,
    /// True when this turn was injected via admin inspection/debug tooling.
    pub injected: bool,
    /// True when this entry records an admin state edit/reset rather than a normal event.
    pub admin_edit: bool,
    /// Optional W3C `trace_id` propagated from `TurnScope` / `relega-otel`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub trace_id: Option<String>,
}

/// Bounded ring buffer of recent [`TurnRecord`]s for one actor (`None` when disabled).
pub(crate) struct FlightRecorder {
    capacity: usize,
    entries: Mutex<VecDeque<TurnRecord>>,
}

impl FlightRecorder {
    pub(crate) fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: Mutex::new(VecDeque::with_capacity(cap.min(64))),
        }
    }

    pub(crate) fn push(&self, record: TurnRecord) {
        let mut guard = self.entries.lock();
        if guard.len() >= self.capacity {
            let _ = guard.pop_front();
        }
        guard.push_back(record);
    }

    pub(crate) fn snapshot(&self) -> Vec<TurnRecord> {
        self.entries.lock().iter().cloned().collect()
    }
}

/// Lock-free per-actor runtime counters and live execution state.
pub(crate) struct ActorTelemetry {
    pub(crate) created_at_ms: u64,
    pub(crate) last_active_ms: AtomicU64,
    pub(crate) last_active_mono_ms: AtomicU64,
    pub(crate) turns_total: AtomicU64,
    pub(crate) errors_total: AtomicU64,
    pub(crate) panics_total: AtomicU64,
    pub(crate) last_turn_us: AtomicU64,
    pub(crate) last_queue_wait_us: AtomicU64,
    pub(crate) current_turn_start_ms: AtomicU64,
    pub(crate) revision: AtomicU64,
    pub(crate) has_current_route: AtomicBool,
    pub(crate) active_wait: AtomicU64,
    pub(crate) active_timers: AtomicUsize,
    pub(crate) current_route: RwLock<Option<String>>,
    pub(crate) stage_name: RwLock<Option<String>>,
    recorder: OnceLock<FlightRecorder>,
}

impl ActorTelemetry {
    pub(crate) fn new_inline(now_ms: u64, mono_ms: u64, flight_recorder_capacity: usize) -> Self {
        let recorder = OnceLock::new();
        if flight_recorder_capacity > 0 {
            let _ = recorder.set(FlightRecorder::new(flight_recorder_capacity));
        }
        Self {
            created_at_ms: now_ms,
            last_active_ms: AtomicU64::new(now_ms),
            last_active_mono_ms: AtomicU64::new(mono_ms),
            turns_total: AtomicU64::new(0),
            errors_total: AtomicU64::new(0),
            panics_total: AtomicU64::new(0),
            last_turn_us: AtomicU64::new(0),
            last_queue_wait_us: AtomicU64::new(0),
            current_turn_start_ms: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            has_current_route: AtomicBool::new(false),
            active_wait: AtomicU64::new(0),
            active_timers: AtomicUsize::new(0),
            current_route: RwLock::new(None),
            stage_name: RwLock::new(None),
            recorder,
        }
    }

    pub(crate) fn enable_recorder(&self, capacity: usize) {
        if capacity > 0 {
            let _ = self.recorder.set(FlightRecorder::new(capacity));
        }
    }

    #[inline]
    pub(crate) fn recorder(&self) -> Option<&FlightRecorder> {
        self.recorder.get()
    }

    pub(crate) fn set_active_wait(&self, attempt: Option<WaitAttemptId>) {
        self.active_wait
            .store(attempt.map_or(0, WaitAttemptId::as_u64), Ordering::Relaxed);
    }

    pub(crate) fn active_wait(&self) -> Option<WaitAttemptId> {
        let raw = self.active_wait.load(Ordering::Relaxed);
        (raw != 0).then_some(WaitAttemptId(raw))
    }

    pub(crate) fn set_stage(&self, stage: Option<String>) {
        let mut guard = self.stage_name.write();
        if *guard != stage {
            *guard = stage;
        }
    }

    pub(crate) fn stage(&self) -> Option<String> {
        self.stage_name.read().clone()
    }

    #[inline]
    pub(crate) fn set_current_route(&self, route: Option<String>) {
        if route.is_none() && !self.has_current_route.load(Ordering::Relaxed) {
            return;
        }
        self.has_current_route
            .store(route.is_some(), Ordering::Relaxed);
        *self.current_route.write() = route;
    }

    pub(crate) fn current_turn_elapsed_ms(&self, now_ms: u64) -> Option<u64> {
        let start = self.current_turn_start_ms.load(Ordering::Relaxed);
        (start > 0).then(|| now_ms.saturating_sub(start))
    }
}

/// Point-in-time diagnostic snapshot of one live actor.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct ActorInspection<K> {
    /// Actor routing key.
    pub key: K,
    /// Current state revision incremented on every committed state change or admin edit.
    pub revision: u64,
    /// Pending turns in the mailbox.
    pub mailbox_len: usize,
    /// Configured mailbox turn capacity.
    pub mailbox_capacity: usize,
    /// Total completed/failed/panicked turns processed by this actor instance.
    pub turns_total: u64,
    /// Total handler errors and commit-hook errors.
    pub errors_total: u64,
    /// Total turn panics caught on this actor.
    pub panics_total: u64,
    /// Number of crashes inside the active restart-budget window.
    pub restarts_in_window: usize,
    /// Remaining quarantine milliseconds if the key is currently quarantined.
    pub quarantined_remaining_ms: Option<u64>,
    /// Elapsed milliseconds of the currently executing turn, if busy.
    pub current_turn_elapsed_ms: Option<u64>,
    /// Route currently executing or most recently matched.
    pub current_route: Option<String>,
    /// Current stage name (from `Scene::stage_name()` or custom stage projector).
    pub stage_name: Option<String>,
    /// Last completed turn execution time (microseconds).
    pub last_turn_us: u64,
    /// Last completed turn mailbox queue wait time (microseconds).
    pub last_queue_wait_us: u64,
    /// Creation timestamp (UTC epoch milliseconds).
    pub created_at_ms: u64,
    /// Last activity timestamp (UTC epoch milliseconds).
    pub last_active_ms: u64,
    /// Active short `wait` attempt ID, if armed.
    pub active_wait_attempt: Option<u64>,
    /// Number of currently armed in-memory `send_after` timers.
    pub active_timers: usize,
}

/// Quarantine status entry for one key.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct QuarantinedActor<K> {
    /// Quarantined routing key.
    pub key: K,
    /// Remaining quarantine milliseconds (`None` if indefinite).
    pub remaining_ms: Option<u64>,
    /// Crash count recorded in the active sliding window.
    pub restarts_in_window: usize,
}

/// Count of live actors grouped by stage name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct StageCount {
    /// Stage label (for example `"Idle"`, `"ConfirmPayment"`, or `"<none>"`).
    pub stage: String,
    /// Number of actors currently at this stage.
    pub count: usize,
}

/// Aggregated live summary of a [`crate::Registry`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct RegistrySummary {
    /// Live actors currently resident in memory.
    pub active_actors: usize,
    /// Busy actors currently executing a turn.
    pub busy_actors: usize,
    /// Keys currently quarantined by restart budget.
    pub quarantined_keys: usize,
    /// Total admitted turns currently in flight (running + queued).
    pub in_flight: usize,
    /// Configured `max_in_flight` cap.
    pub max_in_flight: usize,
    /// Configured `max_actors` cap.
    pub max_actors: usize,
    /// Total queued turns waiting across all active mailboxes.
    pub total_queued_turns: usize,
    /// Maximum single-actor mailbox queue depth currently observed.
    pub max_queue_depth: usize,
    /// Actors with an armed short `wait`.
    pub active_waits: usize,
    /// Total armed in-memory `send_after` timers across all actors.
    pub active_timers: usize,
    /// Live actor counts grouped by stage name.
    pub stages: Vec<StageCount>,
}

/// Aggregated runtime metrics for one matched route path (`RouteMatch::path()`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct RouteMetricSnapshot {
    /// Canonical route path (`group/leaf`).
    pub route: String,
    /// Total turns that matched this route.
    pub hits: u64,
    /// Turns ending in `HandlerError`, `Timeout`, or `Panicked`.
    pub errors: u64,
    /// Cumulative execution time in microseconds.
    pub total_exec_us: u64,
    /// Maximum observed execution time in microseconds.
    pub max_exec_us: u64,
    /// Average execution time in microseconds (`0` when `hits == 0`).
    pub avg_exec_us: u64,
}

#[derive(Default)]
struct RouteCounter {
    hits: u64,
    errors: u64,
    total_exec_us: u64,
    max_exec_us: u64,
}

/// Low-cardinality per-route live heatmap.
#[derive(Default)]
pub(crate) struct RouteHeatmap {
    enabled: AtomicBool,
    routes: RwLock<FxHashMap<String, RouteCounter>>,
}

impl RouteHeatmap {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            routes: RwLock::new(FxHashMap::default()),
        }
    }

    pub(crate) fn enable(&self) {
        self.enabled.store(true, Ordering::Release);
    }

    #[inline]
    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    #[inline]
    pub(crate) fn record(&self, route: &str, outcome: TurnOutcomeKind, exec_us: u64) {
        if !self.enabled.load(Ordering::Relaxed) || route.is_empty() {
            return;
        }
        let is_err = matches!(
            outcome,
            TurnOutcomeKind::HandlerError | TurnOutcomeKind::Timeout | TurnOutcomeKind::Panicked
        );
        let mut map = self.routes.write();
        let entry = map.entry(route.to_owned()).or_default();
        entry.hits = entry.hits.saturating_add(1);
        if is_err {
            entry.errors = entry.errors.saturating_add(1);
        }
        entry.total_exec_us = entry.total_exec_us.saturating_add(exec_us);
        if exec_us > entry.max_exec_us {
            entry.max_exec_us = exec_us;
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<RouteMetricSnapshot> {
        let map = self.routes.read();
        let mut rows: Vec<RouteMetricSnapshot> = map
            .iter()
            .map(|(route, c)| RouteMetricSnapshot {
                route: route.clone(),
                hits: c.hits,
                errors: c.errors,
                total_exec_us: c.total_exec_us,
                max_exec_us: c.max_exec_us,
                avg_exec_us: c.total_exec_us.checked_div(c.hits).unwrap_or(0),
            })
            .collect();
        rows.sort_by(|a, b| b.hits.cmp(&a.hits).then_with(|| a.route.cmp(&b.route)));
        rows
    }
}

/// Safety caps preventing a forgotten live `tap` from accumulating unbounded load in production.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapLimits {
    /// Maximum wall-clock duration before this tap automatically expires.
    pub ttl: Duration,
    /// Maximum number of events delivered before this tap closes automatically.
    pub max_events: usize,
    /// Internal bounded channel size for slow consumers (drops newest when full).
    pub buffer: usize,
}

impl Default for TapLimits {
    fn default() -> Self {
        Self {
            ttl: Duration::from_secs(60),
            max_events: 256,
            buffer: 64,
        }
    }
}

/// Live event emitted to a targeted actor tap (`actors.tap(&key, limits)`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct TapEvent<K> {
    /// Key being tapped.
    pub key: K,
    /// Turn or admin record emitted by the actor.
    pub record: TurnRecord,
}

struct ActiveTap<K> {
    id: u64,
    key: K,
    expires_at: Instant,
    remaining: usize,
    tx: mpsc::Sender<TapEvent<K>>,
}

/// Live subscription stream returned by `Actors::tap`. Dropping it unsubscribes automatically.
pub struct TapSubscription<K> {
    rx: mpsc::Receiver<TapEvent<K>>,
}

impl<K> fmt::Debug for TapSubscription<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TapSubscription").finish_non_exhaustive()
    }
}

impl<K> TapSubscription<K> {
    /// Receive the next live [`TapEvent`], or `None` once the tap TTL or event cap is reached.
    pub async fn recv(&mut self) -> Option<TapEvent<K>> {
        self.rx.recv().await
    }

    /// Non-blocking receive for polling/TUI loops.
    pub fn try_recv(&mut self) -> Result<TapEvent<K>, mpsc::error::TryRecvError> {
        self.rx.try_recv()
    }
}

/// Hub managing targeted per-key taps with an O(1) atomic fast-path when zero taps are active.
pub(crate) struct TapHub<K> {
    active_count: AtomicUsize,
    next_id: AtomicU64,
    taps: Mutex<Vec<ActiveTap<K>>>,
}

impl<K> Default for TapHub<K> {
    fn default() -> Self {
        Self {
            active_count: AtomicUsize::new(0),
            next_id: AtomicU64::new(1),
            taps: Mutex::new(Vec::new()),
        }
    }
}

impl<K: Clone + Eq> TapHub<K> {
    pub(crate) fn subscribe(&self, key: K, limits: TapLimits) -> TapSubscription<K> {
        let cap = limits.buffer.max(1);
        let (tx, rx) = mpsc::channel(cap);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let expires_at = Instant::now()
            .checked_add(limits.ttl.max(Duration::from_millis(1)))
            .unwrap_or_else(Instant::now);
        let mut taps = self.taps.lock();
        taps.push(ActiveTap {
            id,
            key,
            expires_at,
            remaining: limits.max_events.max(1),
            tx,
        });
        self.active_count.store(taps.len(), Ordering::Release);
        TapSubscription { rx }
    }

    #[inline]
    pub(crate) fn has_active_taps(&self) -> bool {
        self.active_count.load(Ordering::Relaxed) > 0
    }

    pub(crate) fn emit(&self, key: &K, record: &TurnRecord) {
        if !self.has_active_taps() {
            return;
        }
        let now = Instant::now();
        let mut taps = self.taps.lock();
        taps.retain_mut(|tap| {
            if tap.tx.is_closed() || now >= tap.expires_at || tap.remaining == 0 {
                return false;
            }
            if &tap.key == key {
                let _ = tap.tx.try_send(TapEvent {
                    key: key.clone(),
                    record: record.clone(),
                });
                tap.remaining = tap.remaining.saturating_sub(1);
                if tap.remaining == 0 {
                    return false;
                }
            }
            let _ = tap.id;
            true
        });
        self.active_count.store(taps.len(), Ordering::Release);
    }
}

/// Errors returned by optimistic-concurrency admin state mutations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AdminStateError<E> {
    /// Target actor is not currently live in the registry.
    #[error("actor not found")]
    NotFound,
    /// Caller supplied a stale optimistic `expected_revision`.
    #[error("state revision conflict: expected {expected}, actual {actual}")]
    RevisionConflict {
        /// Revision expected by the caller.
        expected: u64,
        /// Current live revision of the actor.
        actual: u64,
    },
    /// Actor stopped or registry closed before applying the admin edit.
    #[error("actor or registry closed")]
    Closed,
    /// Write-through `on_commit` hook or session loader rejected the mutation.
    #[error("admin state mutation failed: {0}")]
    Hook(E),
}
