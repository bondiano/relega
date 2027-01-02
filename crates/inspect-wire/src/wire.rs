//! JSON wire data-transfer objects shared between `relega-inspect` servers and
//! clients such as the `relega-observer` TUI and browser WASM builds.

use std::collections::BTreeMap;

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
#[expect(
    clippy::struct_excessive_bools,
    reason = "flat JSON wire capability flags for /_relega/summary"
)]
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
    /// Whether an `AgentInspectBackend` is attached (`/_relega/agents`).
    #[serde(default)]
    pub has_agents: bool,
    /// Whether a `ChannelsInspectBackend` is attached (`/_relega/channels`).
    #[serde(default)]
    pub has_channels: bool,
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
    /// Optional W3C `trace_id` propagated from `TurnScope` / `relega-otel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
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

/// Generic action response for evict, unquarantine, cancel-wait, reconcile, retry, and cluster ops.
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

/// Request body for `POST /_relega/cluster/reconfigure`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconfigureVotersRequest {
    /// Shard index whose voter group should be reconfigured via Joint Consensus.
    pub shard: usize,
    /// Non-empty list of target voter node IDs.
    pub new_voters: Vec<u64>,
}

/// Request body for `POST /_relega/cluster/sync`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerSyncRequest {
    /// Shard index to trigger catch-up sync on.
    pub shard: usize,
}

/// Structured error response returned on 4xx/5xx responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    /// Machine-readable error code.
    pub code: String,
    /// Safe operator-facing explanation.
    pub message: String,
}

// ---------------------------------------------------------------------------
// Decoupled Agent & Omni-Channel Inspection Wire DTOs (`7:Agents`, `8:Channels`)
// ---------------------------------------------------------------------------

/// One step in an agent run's structured `ReAct` trace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStepTraceWire {
    /// Deterministic durable step identifier (`llm:0`, `tool:0:0:refund`, `summary:1`).
    pub step_id: String,
    /// Step category (`"llm"`, `"tool"`, `"hitl"`, `"summary"`).
    pub kind: String,
    /// Concise human-readable summary.
    pub summary: String,
    /// Step status (`"completed"`, `"pending"`, `"unknown"`, `"failed"`, `"approved"`, `"rejected"`).
    pub status: String,
    /// Input tokens consumed by this step.
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens produced by this step.
    #[serde(default)]
    pub output_tokens: u64,
    /// Estimated cost in microdollars.
    #[serde(default)]
    pub cost_microdollars: u64,
    /// Observed execution latency in milliseconds.
    #[serde(default)]
    pub latency_ms: u64,
}

/// Pending HITL approval card attached to a paused agent run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HitlApprovalWire {
    /// Unique approval identifier.
    pub approval_id: String,
    /// Durable step awaiting approval.
    pub step_id: String,
    /// Tool name awaiting approval.
    pub tool_name: String,
    /// Current `@rev` fence.
    pub revision: u64,
    /// Approval target summary (`"self"`, `"role:admin"`, `"peer:tg:777"`).
    pub target: String,
    /// Redacted/pretty argument preview.
    pub args_preview: String,
    /// Expiration UTC epoch milliseconds.
    pub expires_at_ms: u64,
}

/// One live or recently finished durable agent run reported by `GET /_relega/agents`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRunSummaryWire {
    /// Unique durable run identifier.
    pub run_id: String,
    /// Logical agent name.
    pub agent_id: String,
    /// Active LLM model name.
    pub model: String,
    /// Owning canonical actor key.
    pub actor_key: String,
    /// Lifecycle status (`"running"`, `"awaiting_approval"`, `"blocked_by_unknown"`, `"completed"`, `"budget_exceeded"`, `"failed"`).
    pub status: String,
    /// Cumulative `ReAct` steps executed.
    pub steps: u32,
    /// Configured `max_steps` ceiling.
    pub max_steps: u32,
    /// Cumulative input tokens consumed.
    pub input_tokens: u64,
    /// Cumulative output tokens produced.
    pub output_tokens: u64,
    /// Configured total token budget cap.
    pub max_tokens: u64,
    /// Cumulative estimated cost in microdollars.
    pub cost_microdollars: u64,
    /// Configured cost cap in microdollars.
    pub max_cost_microdollars: u64,
    /// Optional W3C `trace_id` / `traceparent` for correlation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    /// Active pending HITL approval gate, if suspended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_hitl: Option<HitlApprovalWire>,
    /// Ordered step-by-step `ReAct` trace.
    #[serde(default)]
    pub trace: Vec<AgentStepTraceWire>,
    /// Last updated UTC epoch milliseconds.
    pub updated_at_ms: u64,
}

/// Connected MCP server status row reported inside [`AgentsSnapshotWire`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerWire {
    /// Logical server name.
    pub name: String,
    /// Transport (`"streamable-http"`, `"stdio"`, `"duplex"`).
    pub transport: String,
    /// Connection status (`"connected"`, `"degraded"`, `"disconnected"`).
    pub status: String,
    /// Total discovered tools.
    pub tools_count: usize,
    /// Number of tools gated behind fail-closed HITL approval.
    pub hitl_gated_tools: usize,
}

/// Response body for `GET /_relega/agents`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsSnapshotWire {
    /// Active, paused, and recently finished durable agent runs.
    pub runs: Vec<AgentRunSummaryWire>,
    /// Attached MCP client servers and health status.
    pub mcp_servers: Vec<McpServerWire>,
}

/// Request body for `POST /_relega/agents/{run_id}/hitl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HitlDecisionRequestWire {
    /// Pending approval identifier to settle.
    pub approval_id: String,
    /// `true` to approve, `false` to reject.
    pub approve: bool,
    /// Optional operator audit identifier (defaults to `"observer-tui"`).
    #[serde(default)]
    pub operator_id: Option<String>,
    /// Optional rejection or audit note.
    #[serde(default)]
    pub note: Option<String>,
}

/// Request body for `POST /_relega/agents/{run_id}/fork` (Time-Travel Fork & Replay).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentForkRequestWire {
    /// Inclusive trace step index (`0..=up_to_step`) to preserve from `source_run_id`.
    pub up_to_step: usize,
    /// Optional custom ID for the branched run (auto-generated when omitted).
    #[serde(default)]
    pub new_run_id: Option<String>,
    /// Optional prompt replacement/override injected after step `up_to_step`.
    #[serde(default)]
    pub replace_prompt: Option<String>,
    /// Optional tool-output override applied when step `up_to_step` is a tool call.
    #[serde(default)]
    pub replace_tool_output: Option<String>,
    /// Optional operator audit identifier (defaults to `"observer-tui"`).
    #[serde(default)]
    pub operator_id: Option<String>,
}

/// One Omni-Channel transport health row reported inside [`ChannelsSnapshotWire`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniChannelWire {
    /// Channel label (`"telegram"`, `"discord"`, `"web"`).
    pub channel: String,
    /// Status (`"healthy"`, `"degraded"`, `"idle"`).
    pub status: String,
    /// Total inbound turns processed.
    pub turns_total: u64,
    /// Total turn or push delivery errors.
    pub errors_total: u64,
    /// Total proactive pushes delivered.
    pub pushes_total: u64,
    /// Total coalesced durable stream frames emitted.
    pub stream_frames_total: u64,
    /// Observed queue lag / rate-limit wait in milliseconds (`0` when healthy).
    #[serde(default)]
    pub lag_ms: u64,
    /// Rate-limit throttle hits observed on this channel.
    #[serde(default)]
    pub rate_limit_hits: u64,
    /// Last activity UTC epoch milliseconds.
    pub last_activity_ms: u64,
}

/// One active or recent coalesced durable stream reported inside [`ChannelsSnapshotWire`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveStreamWire {
    /// Stream identifier.
    pub stream_id: String,
    /// Owning canonical actor key.
    pub key: String,
    /// Delivery channel.
    pub channel: String,
    /// Highest coalesced chunk sequence emitted.
    pub last_chunk_seq: u64,
    /// True once finalized.
    pub finalized: bool,
    /// True if cancelled mid-stream.
    pub cancelled: bool,
}

/// One cross-channel `/link` identity binding reported inside [`ChannelsSnapshotWire`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedAccountWire {
    /// Unified linked account identifier (`acc_...`).
    pub account_id: String,
    /// Canonical channel identities bound to this account (`tg:...`, `dc:...`, `web:...`).
    pub identities: Vec<String>,
}

/// Response body for `GET /_relega/channels`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelsSnapshotWire {
    /// Per-channel status, traffic, lag, and rate-limit metrics.
    pub channels: Vec<OmniChannelWire>,
    /// Active and recent coalesced durable streams.
    pub streams: Vec<ActiveStreamWire>,
    /// Cross-channel `/link` account bindings.
    pub linked_accounts: Vec<LinkedAccountWire>,
    /// True when backed by `DurableHost` outbox.
    pub durable_enabled: bool,
    /// True when backed by `ClusterNode`.
    pub cluster_enabled: bool,
}

/// Safe operator actions available for one support-case delivery queue entry (`M11`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseDeliveryActionWire {
    /// Re-run delivery for a failed/retryable binding entry.
    RetryFailed,
    /// Confirm an `Unknown` delivery landed on the remote platform.
    ReconcileConfirmDelivered,
    /// Re-queue an `Unknown` delivery after confirming absence on the remote platform.
    ReconcileRequeue,
    /// Mark an `Unknown` delivery permanently failed.
    ReconcileMarkFailed,
}

/// Per-recipient delivery status row displayed in Observer for one support case (`M11`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseDeliveryRowWire {
    /// Owning organization identifier.
    pub org_id: String,
    /// Support case identifier.
    pub case_id: String,
    /// Durable inbox/event sequence number.
    pub event_seq: u64,
    /// Outbox index within `event_seq`.
    pub effect_index: usize,
    /// Canonical case message ID.
    pub message_id: String,
    /// Target binding identifier.
    pub binding_id: String,
    /// Target platform channel (`telegram`, `discord`, `web`, `slack`, ...).
    pub channel: String,
    /// Outbox queue status (`pending`, `claimed`, `delivered`, `failed`, `unknown`).
    pub queue_status: String,
    /// Authoritative remote receipt / message ID when confirmed delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<String>,
    /// Number of unfinished events queued on this recipient binding.
    pub lag_events: u64,
    /// Delivery attempts recorded so far.
    pub attempts: u32,
    /// Redacted safe diagnostic error without message text or credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_error: Option<String>,
    /// Visibility scope (`external_client` or `internal_staff`).
    pub visibility: String,
    /// Actions allowed for the inspecting viewer's role.
    #[serde(default)]
    pub available_actions: Vec<CaseDeliveryActionWire>,
    /// Optional content preview strictly omitted (`None`) when hidden from the viewer's role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_redacted: Option<String>,
}

/// Aggregate support-delivery metrics strictly free of message text and personal IDs (`M11`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseDeliveryMetricsWire {
    /// Total inspected cases.
    pub total_cases: usize,
    /// Total pending/claimed delivery jobs.
    pub pending_deliveries: usize,
    /// Total confirmed deliveries.
    pub delivered_total: usize,
    /// Total failed deliveries.
    pub failed_total: usize,
    /// Total ambiguous `Unknown` deliveries awaiting reconciliation.
    pub unknown_total: usize,
    /// Maximum queue lag observed across recipient bindings.
    pub max_lag_events: u64,
    /// Count of failed/unknown deliveries grouped strictly by channel tag (zero text, zero personal IDs).
    #[serde(default)]
    pub per_channel_failed: BTreeMap<String, usize>,
}

/// Role-filtered delivery status snapshot for one support case (`M11`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseDeliverySnapshotWire {
    /// Organization ID.
    pub org_id: String,
    /// Case ID.
    pub case_id: String,
    /// Role used to filter visibility and actions (`client`, `operator`, `engineer`).
    pub viewer_role: String,
    /// Visible delivery rows for `viewer_role`.
    pub rows: Vec<CaseDeliveryRowWire>,
    /// Aggregate metrics (zero text, zero personal IDs).
    pub metrics: CaseDeliveryMetricsWire,
}

/// Request body for `POST /_relega/support/retry` (`M11`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseDeliveryRetryRequestWire {
    /// Owning organization ID.
    pub org_id: String,
    /// Support case ID.
    pub case_id: String,
    /// Calling operator role (`operator` or `system` required).
    pub viewer_role: String,
    /// Target binding ID to retry or reconcile.
    pub binding_id: String,
    /// Durable outbox effect sequence number.
    pub effect_seq: u64,
    /// Durable outbox effect index.
    pub effect_index: usize,
    /// Action to execute.
    pub action: CaseDeliveryActionWire,
    /// Optional authoritative remote message ID when confirming `Unknown` delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_message_id: Option<String>,
}
