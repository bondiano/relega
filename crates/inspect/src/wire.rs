//! JSON wire data-transfer objects shared between `relega-inspect` servers and
//! clients such as the `relega-observer` TUI.

use relega_storage::ReconcileAction;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Health snapshot reported by `GET /_relega/summary`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthSnapshot {
    /// Health status label (`"healthy"`, `"draining"`, `"overloaded"`, `"unavailable"`).
    pub status: String,
    /// Total live sessions.
    pub sessions: usize,
    /// Admitted turns currently in flight.
    pub in_flight: usize,
    /// Configured `max_in_flight` cap.
    pub limit: usize,
}

/// Stage funnel bucket reported inside [`RegistrySummaryWire`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageCountWire {
    /// Stage label (e.g. `"Idle"`, `"ConfirmPayment"`, `"<none>"`).
    pub stage: String,
    /// Number of actors currently in this stage.
    pub count: usize,
}

/// Aggregated registry summary reported inside [`NodeSummaryResponse`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrySummaryWire {
    /// Live actors currently resident in memory.
    pub active_actors: usize,
    /// Busy actors currently executing a turn.
    pub busy_actors: usize,
    /// Keys currently quarantined by restart budget.
    pub quarantined_keys: usize,
    /// Total admitted turns currently in flight.
    pub in_flight: usize,
    /// Configured `max_in_flight` cap.
    pub max_in_flight: usize,
    /// Configured `max_actors` cap.
    pub max_actors: usize,
    /// Total queued turns across all active mailboxes.
    pub total_queued_turns: usize,
    /// Maximum single-actor mailbox depth observed.
    pub max_queue_depth: usize,
    /// Actors with an armed short `wait`.
    pub active_waits: usize,
    /// Total armed in-memory `send_after` timers.
    pub active_timers: usize,
    /// Live actor counts grouped by stage name.
    pub stages: Vec<StageCountWire>,
}

/// Response body for `GET /_relega/summary`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeSummaryResponse {
    /// Configured human-readable node label.
    pub node_name: String,
    /// Whether mutating admin endpoints are enabled on this node.
    pub allow_mutations: bool,
    /// Server uptime in milliseconds since `InspectHost` creation.
    pub uptime_ms: u64,
    /// Lock-free runtime health snapshot.
    pub health: HealthSnapshot,
    /// Aggregated actor registry telemetry.
    pub registry: RegistrySummaryWire,
    /// Whether a `DurableHost` diagnostics backend is attached.
    pub has_durable: bool,
    /// Whether a `ClusterNode` topology backend is attached.
    pub has_cluster: bool,
}

/// Static route entry reported by `GET /_relega/routes`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "flat wire DTO mirrors static route descriptor flags"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteInfoWire {
    /// Zero-based declaration / evaluation index.
    pub index: usize,
    /// Canonical `group/leaf` path.
    pub path: String,
    /// Enclosing named group segments.
    pub group_path: Vec<String>,
    /// Optional stage guard label.
    pub stage: Option<String>,
    /// Optional matcher / explicit leaf label.
    pub leaf: Option<String>,
    /// Handler type name.
    pub handler: String,
    /// Event-kind bitmask (`u64::MAX` when opaque).
    pub update_mask: u64,
    /// True when matcher is opaque.
    pub is_opaque: bool,
    /// True when guarded by `.run_if(...)`.
    pub has_guard: bool,
    /// True when guarded by `.authorize(...)`.
    pub has_auth: bool,
    /// Enclosing middleware layer count.
    pub layers: usize,
    /// True when matcher is a catch-all.
    pub is_catch_all: bool,
}

/// Static shadowed-route warning reported by `GET /_relega/routes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowWarningWire {
    /// Index of the broader earlier route.
    pub earlier_index: usize,
    /// Label of the earlier route.
    pub earlier_path: String,
    /// Index of the shadowed later route.
    pub shadowed_index: usize,
    /// Label of the shadowed route.
    pub shadowed_path: String,
    /// Short explanation of why shadowing occurs.
    pub reason: String,
}

/// Live route heatmap entry reported by `GET /_relega/routes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteHeatmapWire {
    /// Canonical matched route path.
    pub route: String,
    /// Total matched turns.
    pub hits: u64,
    /// Total errored, timed-out, or panicked turns.
    pub errors: u64,
    /// Cumulative handler execution microseconds.
    pub total_exec_us: u64,
    /// Maximum observed execution microseconds.
    pub max_exec_us: u64,
    /// Mean execution microseconds.
    pub avg_exec_us: u64,
}

/// Response body for `GET /_relega/routes`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutesResponse {
    /// Static routes in exact evaluation order.
    pub routes: Vec<RouteInfoWire>,
    /// Statically shadowed route warnings.
    pub shadowed: Vec<ShadowWarningWire>,
    /// Live per-route hit/error/latency heatmap.
    pub heatmap: Vec<RouteHeatmapWire>,
}

/// One actor row reported in `GET /_relega/actors` and `GET /_relega/actors/{key}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorRowWire {
    /// Canonical string-encoded routing key.
    pub key: String,
    /// Monotonic state revision incremented on every committed change or admin edit.
    pub revision: u64,
    /// Pending turns in the actor mailbox.
    pub mailbox_len: usize,
    /// Configured mailbox turn capacity.
    pub mailbox_capacity: usize,
    /// Total turns processed by this actor instance.
    pub turns_total: u64,
    /// Total handler or commit-hook errors.
    pub errors_total: u64,
    /// Total panics caught on this actor.
    pub panics_total: u64,
    /// Crash count inside the active restart-budget window.
    pub restarts_in_window: usize,
    /// Remaining quarantine milliseconds, if quarantined.
    pub quarantined_remaining_ms: Option<u64>,
    /// Elapsed milliseconds of the currently executing turn, if busy.
    pub current_turn_elapsed_ms: Option<u64>,
    /// Currently executing or most recently matched route.
    pub current_route: Option<String>,
    /// Current stage name, if projected.
    pub stage_name: Option<String>,
    /// Last completed turn execution time in microseconds.
    pub last_turn_us: u64,
    /// Last completed turn mailbox queue wait time in microseconds.
    pub last_queue_wait_us: u64,
    /// Actor creation UTC epoch milliseconds.
    pub created_at_ms: u64,
    /// Last activity UTC epoch milliseconds.
    pub last_active_ms: u64,
    /// Armed short `wait` attempt ID, if any.
    pub active_wait_attempt: Option<u64>,
    /// Armed in-memory `send_after` timer count.
    pub active_timers: usize,
}

/// Quarantined key summary inside [`ActorsListResponse`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantinedWire {
    /// Canonical string-encoded routing key.
    pub key: String,
    /// Remaining quarantine milliseconds (`None` if indefinite).
    pub remaining_ms: Option<u64>,
    /// Crash count recorded in the active sliding window.
    pub restarts_in_window: usize,
}

/// Response body for `GET /_relega/actors`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorsListResponse {
    /// Total matching actors before any `limit` truncation.
    pub total: usize,
    /// Filtered and sorted actor inspection rows.
    pub actors: Vec<ActorRowWire>,
    /// All currently quarantined keys.
    pub quarantined: Vec<QuarantinedWire>,
}

/// One Flight Recorder or live tap turn record on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecordWire {
    /// Monotonic per-actor sequence number.
    pub seq: u64,
    /// UTC epoch milliseconds when the turn completed.
    pub timestamp_ms: u64,
    /// Matched route path, if any.
    pub route_path: Option<String>,
    /// Low-cardinality outcome label.
    pub outcome: String,
    /// Active wait interaction label, if any.
    pub wait_step: Option<String>,
    /// Stage before turn.
    pub stage_before: Option<String>,
    /// Stage after turn.
    pub stage_after: Option<String>,
    /// Mailbox queue wait in microseconds.
    pub queue_wait_us: u64,
    /// Handler execution duration in microseconds.
    pub exec_us: u64,
    /// Redacted error or panic kind, if any.
    pub error_kind: Option<String>,
    /// True if injected through admin tooling.
    pub injected: bool,
    /// True if produced by an admin state edit or reset.
    pub admin_edit: bool,
}

/// Live tap SSE payload emitted by `GET /_relega/actors/{key}/tap`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TapEventWire {
    /// Canonical routing key being tapped.
    pub key: String,
    /// Emitted turn record.
    pub record: TurnRecordWire,
}

/// Response body for `GET /_relega/actors/{key}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorDetailResponse {
    /// Actor live inspection row.
    pub actor: ActorRowWire,
    /// Redacted JSON snapshot of the actor's current state.
    pub state: Value,
    /// Whether `PATCH /_relega/actors/{key}/state` is supported by the configured codec.
    pub state_editable: bool,
    /// Whether `POST /_relega/actors/{key}/inject` is supported by the configured codec.
    pub event_injectable: bool,
    /// Recent Flight Recorder turn records in chronological order.
    pub flight_recorder: Vec<TurnRecordWire>,
    /// Generated Rust deterministic reproducer test skeleton.
    pub reproducer_rust: String,
}

/// State update semantics for `PATCH /_relega/actors/{key}/state`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchMode {
    /// Replace the full serialized state JSON value with `state`.
    #[default]
    Replace,
    /// Apply RFC 7396 JSON Merge Patch onto the actor's current JSON snapshot.
    Merge,
}

/// Request body for `PATCH /_relega/actors/{key}/state`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchStateRequest {
    /// Optional optimistic concurrency revision; if mismatched, returns `409 Conflict`.
    #[serde(default)]
    pub expected_revision: Option<u64>,
    /// Full replacement (`replace`) or RFC 7396 merge patch (`merge`).
    #[serde(default)]
    pub mode: PatchMode,
    /// New state JSON value or merge patch object.
    pub state: Value,
}

/// Response body for `PATCH /_relega/actors/{key}/state` and `POST /_relega/actors/{key}/state/reset`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchStateResponse {
    /// Canonical key string.
    pub key: String,
    /// New committed revision after applying the edit/reset.
    pub revision: u64,
    /// Redacted JSON snapshot of the resulting state.
    pub state: Value,
}

/// Request body for `POST /_relega/actors/{key}/state/reset`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetStateRequest {
    /// Optional optimistic concurrency revision.
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

/// Request body for `POST /_relega/actors/{key}/inject`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InjectEventRequest {
    /// JSON event payload decoded by the configured `InspectCodec`.
    pub event: Value,
    /// Priority lane (`"normal"` or `"high"`). Defaults to `"normal"`.
    #[serde(default)]
    pub priority: Option<String>,
}

/// Response body for `POST /_relega/actors/{key}/inject`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InjectEventResponse {
    /// Target actor key string.
    pub key: String,
    /// True when event was accepted into the actor mailbox.
    pub accepted: bool,
    /// Summary of turn execution outcome.
    pub outcome: String,
}

/// Generic action response for evict, unquarantine, cancel-wait, reconcile, retry, and compact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionResultResponse {
    /// True when the requested action succeeded or took effect.
    pub ok: bool,
    /// Short operator-facing detail.
    pub detail: String,
}

/// Wire representation of one structured runtime event streamed by `GET /_relega/events`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeEventWire {
    /// Monotonic event sequence number inside this inspect host.
    pub seq: u64,
    /// UTC epoch milliseconds when the event was observed.
    pub timestamp_ms: u64,
    /// Low-cardinality event kind name.
    pub kind: String,
    /// Short human-readable summary.
    pub summary: String,
}

/// One entry in the admin mutation audit log (`GET /_relega/audit`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    /// Monotonic 1-based audit sequence number.
    pub seq: u64,
    /// UTC epoch milliseconds of the attempt.
    pub timestamp_ms: u64,
    /// Action label (e.g. `"state_patch"`, `"state_reset"`, `"inject"`, `"evict"`).
    pub action: String,
    /// Target actor key, durable address, or shard label.
    pub target: String,
    /// Resulting actor revision when applicable.
    pub actor_revision: Option<u64>,
    /// Outcome (`"ok"`, `"denied"`, `"conflict"`, `"error"`).
    pub outcome: String,
    /// Safe redacted diagnostic summary.
    pub detail: String,
}

/// Request body for `POST /_relega/durable/reconcile`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileEffectRequest {
    /// Target actor address.
    pub address: String,
    /// Admitted turn sequence number.
    pub seq: u64,
    /// Zero-based outbox effect index.
    pub index: usize,
    /// Reconciliation decision (`ConfirmDelivered`, `RequeuePending`, or `MarkFailed`).
    pub action: ReconcileAction,
}

/// Request body for `POST /_relega/durable/retry-head`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryHeadRequest {
    /// Target durable actor address whose exhausted head should be re-enabled.
    pub address: String,
}

/// Request body for `POST /_relega/cluster/compact`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactShardRequest {
    /// Shard index to compact.
    pub shard: usize,
    /// Optional target slot (`None` compacts up to the shard's current `last_slot`).
    #[serde(default)]
    pub up_to_slot: Option<u64>,
}

/// Structured error response returned on 4xx/5xx responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    /// Machine-readable error code.
    pub code: String,
    /// Safe operator-facing explanation.
    pub message: String,
}
