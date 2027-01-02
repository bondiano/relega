//! Type-erased object-safe backends allowing [`crate::InspectHost`] to serve any
//! typed `Actors<Registry<...>>`, `DurableHost`, and `ClusterNode` without generics.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use relega_cluster_net::{ClusterNode, ClusterTopology};
use relega_core::bot::{Outcome, Program};
use relega_storage::{DurableDiagnostics, DurableEffectId, DurableHost, ReconcileAction};
use relega_tokio::{
    ActorInspection, ActorLifecycle, Actors, AdminStateError, HealthStatus, Initialize, Priority,
    Registry, RuntimeEvent, SinkId, TapLimits, TelemetrySink, TurnRecord,
};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};

use crate::audit::now_epoch_ms;
use crate::codec::{InspectCodec, InspectKey, apply_json_merge_patch};
use crate::reproducer::export_actor_reproducer;
use crate::wire::{
    ActionResultResponse, ActorDetailResponse, ActorRowWire, ActorsListResponse,
    AgentForkRequestWire, AgentsSnapshotWire, CaseDeliveryMetricsWire,
    CaseDeliveryRetryRequestWire, CaseDeliverySnapshotWire, ChannelsSnapshotWire, HealthSnapshot,
    HitlDecisionRequestWire, InjectEventResponse, PatchMode, PatchStateResponse, QuarantinedWire,
    RegistrySummaryWire, RouteHeatmapWire, RouteInfoWire, RoutesResponse, RuntimeEventWire,
    ShadowWarningWire, StageCountWire, TapEventWire, TurnRecordWire,
};

/// Boxed `Send` future returned by type-erased [`AgentInspectBackend`] and
/// [`ChannelsInspectBackend`] extension traits.
pub type InspectFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(crate) type BoxFuture<'a, T> = InspectFuture<'a, T>;

/// Decoupled, object-safe inspection backend for durable AI agents and MCP servers
/// (`GET /_relega/agents`, `POST /_relega/agents/{run_id}/hitl`).
///
/// Defined inside `relega-inspect` over wire DTOs so `relega-inspect` and `relega-observer`
/// stay completely isolated from `relega-agent` and `relega-mcp`.
pub trait AgentInspectBackend: Send + Sync {
    /// Snapshot active/paused agent runs, `ReAct` traces, budgets, and MCP server health.
    fn snapshot(&self) -> InspectFuture<'_, AgentsSnapshotWire>;

    /// Apply a direct operator HITL Approve/Reject decision when `allow_mutations = true`.
    fn decide_hitl<'a>(
        &'a self,
        run_id: &'a str,
        req: HitlDecisionRequestWire,
    ) -> InspectFuture<'a, Result<ActionResultResponse, String>>;

    /// Fork and replay an agent run from a chosen step index when `allow_mutations = true`.
    fn fork_run<'a>(
        &'a self,
        run_id: &'a str,
        req: AgentForkRequestWire,
    ) -> InspectFuture<'a, Result<ActionResultResponse, String>> {
        let _ = (run_id, req);
        Box::pin(async {
            Err(String::from(
                "attached AgentInspectBackend does not support time-travel fork/replay",
            ))
        })
    }
}

/// Decoupled, object-safe inspection backend for Omni-Channel runtimes (`GET /_relega/channels`).
///
/// Defined inside `relega-inspect` over wire DTOs so `relega-inspect` and `relega-observer`
/// stay completely isolated from `relega-omni`.
pub trait ChannelsInspectBackend: Send + Sync {
    /// Snapshot per-channel health/lag/rate-limits, active durable streams, and `/link` bindings.
    fn snapshot(&self) -> InspectFuture<'_, ChannelsSnapshotWire>;
}

/// Decoupled, object-safe inspection backend for support-case per-recipient delivery queues
/// (`GET /_relega/support/cases/{org_id}/{case_id}`, `GET /_relega/support/metrics`,
/// `POST /_relega/support/retry`) (`M11`).
pub trait SupportDeliveryInspectBackend: Send + Sync {
    /// Snapshot per-recipient delivery rows for `(org_id, case_id)` filtered by `viewer_role`.
    fn case_snapshot<'a>(
        &'a self,
        org_id: &'a str,
        case_id: &'a str,
        viewer_role: &'a str,
    ) -> InspectFuture<'a, Result<CaseDeliverySnapshotWire, String>>;

    /// Aggregate delivery metrics across cases strictly free of message text and personal IDs.
    fn metrics(&self) -> InspectFuture<'_, CaseDeliveryMetricsWire>;

    /// Retry or reconcile a single permitted problematic delivery entry.
    fn retry_or_reconcile(
        &self,
        req: CaseDeliveryRetryRequestWire,
    ) -> InspectFuture<'_, Result<ActionResultResponse, String>>;
}

/// Errors returned by type-erased inspector backends mapped to HTTP status codes.
#[derive(Debug)]
pub(crate) enum BackendError {
    BadRequest(String),
    NotFound(String),
    Conflict(String),
    Unprocessable(String),
    Internal(String),
}

/// Object-safe backend wrapping a concrete `Actors<Registry<...>>` and [`InspectCodec`].
pub(crate) trait ActorBackend: Send + Sync {
    fn health(&self) -> BoxFuture<'_, HealthSnapshot>;
    fn summary(&self) -> RegistrySummaryWire;
    fn routes(&self) -> RoutesResponse;
    fn list_actors(&self) -> ActorsListResponse;
    fn actor_detail(&self, key: &str) -> Result<ActorDetailResponse, BackendError>;
    fn patch_state<'a>(
        &'a self,
        key: &'a str,
        expected_revision: Option<u64>,
        mode: PatchMode,
        patch: Value,
    ) -> BoxFuture<'a, Result<PatchStateResponse, BackendError>>;
    fn reset_state<'a>(
        &'a self,
        key: &'a str,
        expected_revision: Option<u64>,
    ) -> BoxFuture<'a, Result<PatchStateResponse, BackendError>>;
    fn inject_event<'a>(
        &'a self,
        key: &'a str,
        event: Value,
        priority: Priority,
    ) -> BoxFuture<'a, Result<InjectEventResponse, BackendError>>;
    fn evict<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<ActionResultResponse, BackendError>>;
    fn unquarantine(&self, key: &str) -> Result<ActionResultResponse, BackendError>;
    fn cancel_wait<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<ActionResultResponse, BackendError>>;
    fn subscribe_tap(
        &self,
        key: &str,
        limits: TapLimits,
    ) -> Result<mpsc::Receiver<TapEventWire>, BackendError>;
    fn recent_events(&self) -> Vec<RuntimeEventWire>;
    fn subscribe_events(&self) -> broadcast::Receiver<RuntimeEventWire>;
}

/// Object-safe backend wrapping any [`DurableHost`].
pub(crate) trait DurableBackend: Send + Sync {
    fn diagnostics(&self) -> BoxFuture<'_, Result<DurableDiagnostics, BackendError>>;
    fn reconcile_unknown(
        &self,
        id: DurableEffectId,
        action: ReconcileAction,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>>;
    fn retry_head<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<ActionResultResponse, BackendError>>;
}

/// Object-safe backend wrapping [`ClusterNode`].
pub(crate) trait ClusterBackend: Send + Sync {
    fn topology(&self) -> BoxFuture<'_, ClusterTopology>;
    fn readiness(&self, max_redb_lag_slots: u64) -> Result<(), String>;
    fn prometheus_metrics(&self) -> String;
    fn compact_shard(
        &self,
        shard: usize,
        up_to_slot: Option<u64>,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>>;
    fn drain_node(&self) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>>;
    fn undrain_node(&self) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>>;
    fn reconfigure_voters(
        &self,
        shard: usize,
        new_voters: Vec<u64>,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>>;
    fn trigger_sync(
        &self,
        shard: usize,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>>;
}

struct EventBuffer {
    next_seq: AtomicU64,
    capacity: usize,
    recent: Mutex<VecDeque<RuntimeEventWire>>,
    tx: broadcast::Sender<RuntimeEventWire>,
}

impl EventBuffer {
    fn new(capacity: usize) -> Arc<Self> {
        let cap = capacity.max(16);
        let (tx, _) = broadcast::channel(cap);
        Arc::new(Self {
            next_seq: AtomicU64::new(1),
            capacity: cap,
            recent: Mutex::new(VecDeque::with_capacity(cap.min(256))),
            tx,
        })
    }

    fn push(&self, event: &RuntimeEvent) {
        let (kind, summary) = summarize_runtime_event(event);
        let wire = RuntimeEventWire {
            seq: self.next_seq.fetch_add(1, Ordering::Relaxed),
            timestamp_ms: now_epoch_ms(),
            kind: kind.to_owned(),
            summary,
        };
        {
            let mut guard = self.recent.lock();
            if guard.len() >= self.capacity {
                let _ = guard.pop_front();
            }
            guard.push_back(wire.clone());
        }
        let _ = self.tx.send(wire);
    }

    fn snapshot(&self) -> Vec<RuntimeEventWire> {
        self.recent.lock().iter().cloned().collect()
    }
}

struct BroadcastTelemetrySink {
    buffer: Arc<EventBuffer>,
}

impl TelemetrySink for BroadcastTelemetrySink {
    fn on_event(&self, event: &RuntimeEvent) {
        self.buffer.push(event);
    }
}

pub(crate) type RegistryActors<P, I, R, L, K, S, E, D, M, Out> =
    Actors<Registry<P, I, R, M, Out, L>, K, S, E, D, M, Out>;

pub(crate) struct RegistryBackend<P, I, R, L, K, S, E, D, M, Out, C>
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: InspectKey,
    S: Send + Sync + 'static,
    E: fmt::Display + Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
    C: InspectCodec<S, M>,
{
    actors: RegistryActors<P, I, R, L, K, S, E, D, M, Out>,
    codec: Arc<C>,
    events: Arc<EventBuffer>,
    sink_id: SinkId,
}

impl<P, I, R, L, K, S, E, D, M, Out, C> Drop for RegistryBackend<P, I, R, L, K, S, E, D, M, Out, C>
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: InspectKey,
    S: Send + Sync + 'static,
    E: fmt::Display + Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
    C: InspectCodec<S, M>,
{
    fn drop(&mut self) {
        let _ = self.actors.remove_sink(self.sink_id);
    }
}

impl<P, I, R, L, K, S, E, D, M, Out, C> RegistryBackend<P, I, R, L, K, S, E, D, M, Out, C>
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: InspectKey,
    S: Send + Sync + 'static,
    E: fmt::Display + Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
    C: InspectCodec<S, M>,
{
    pub(crate) fn new(
        actors: RegistryActors<P, I, R, L, K, S, E, D, M, Out>,
        codec: C,
        flight_recorder_capacity: usize,
        event_buffer_capacity: usize,
    ) -> Self {
        actors.enable_route_heatmap();
        if flight_recorder_capacity > 0 {
            actors.enable_flight_recorder(flight_recorder_capacity);
        }
        let events = EventBuffer::new(event_buffer_capacity);
        let sink_id = actors.add_sink(BroadcastTelemetrySink {
            buffer: Arc::clone(&events),
        });
        Self {
            actors,
            codec: Arc::new(codec),
            events,
            sink_id,
        }
    }
}

fn map_turn_record(r: TurnRecord) -> TurnRecordWire {
    TurnRecordWire {
        seq: r.seq,
        timestamp_ms: r.timestamp_ms,
        route_path: r.route_path,
        outcome: r.outcome,
        wait_step: r.wait_step,
        stage_before: r.stage_before,
        stage_after: r.stage_after,
        queue_wait_us: r.queue_wait_us,
        exec_us: r.exec_us,
        error_kind: r.error_kind,
        injected: r.injected,
        admin_edit: r.admin_edit,
        trace_id: r.trace_id,
    }
}

fn map_actor_row<K: InspectKey>(info: ActorInspection<K>) -> ActorRowWire {
    ActorRowWire {
        key: info.key.encode_key(),
        revision: info.revision,
        mailbox_len: info.mailbox_len,
        mailbox_capacity: info.mailbox_capacity,
        turns_total: info.turns_total,
        errors_total: info.errors_total,
        panics_total: info.panics_total,
        restarts_in_window: info.restarts_in_window,
        quarantined_remaining_ms: info.quarantined_remaining_ms,
        current_turn_elapsed_ms: info.current_turn_elapsed_ms,
        current_route: info.current_route,
        stage_name: info.stage_name,
        last_turn_us: info.last_turn_us,
        last_queue_wait_us: info.last_queue_wait_us,
        created_at_ms: info.created_at_ms,
        last_active_ms: info.last_active_ms,
        active_wait_attempt: info.active_wait_attempt,
        active_timers: info.active_timers,
    }
}

impl<P, I, R, L, K, S, E, D, M, Out, C> ActorBackend
    for RegistryBackend<P, I, R, L, K, S, E, D, M, Out, C>
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: InspectKey,
    S: Send + Sync + 'static,
    E: fmt::Display + Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
    C: InspectCodec<S, M>,
{
    fn health(&self) -> BoxFuture<'_, HealthSnapshot> {
        Box::pin(async move {
            let report = self.actors.health(Duration::from_millis(250)).await;
            let status = match report.status {
                HealthStatus::Healthy => "healthy",
                HealthStatus::Draining => "draining",
                HealthStatus::Overloaded => "overloaded",
                HealthStatus::Unavailable => "unavailable",
            };
            HealthSnapshot {
                status: status.to_owned(),
                sessions: report.sessions,
                in_flight: report.in_flight,
                limit: report.limit,
            }
        })
    }

    fn summary(&self) -> RegistrySummaryWire {
        let s = self.actors.summary();
        RegistrySummaryWire {
            active_actors: s.active_actors,
            busy_actors: s.busy_actors,
            quarantined_keys: s.quarantined_keys,
            in_flight: s.in_flight,
            max_in_flight: s.max_in_flight,
            max_actors: s.max_actors,
            total_queued_turns: s.total_queued_turns,
            max_queue_depth: s.max_queue_depth,
            active_waits: s.active_waits,
            active_timers: s.active_timers,
            stages: s
                .stages
                .into_iter()
                .map(|st| StageCountWire {
                    stage: st.stage,
                    count: st.count,
                })
                .collect(),
        }
    }

    fn routes(&self) -> RoutesResponse {
        let topology = self.actors.describe_routes();
        let shadowed = topology
            .shadowed_routes()
            .into_iter()
            .map(|w| ShadowWarningWire {
                earlier_index: w.earlier_index,
                earlier_path: w.earlier_path,
                shadowed_index: w.shadowed_index,
                shadowed_path: w.shadowed_path,
                reason: w.reason,
            })
            .collect();
        let routes = topology
            .routes
            .into_iter()
            .enumerate()
            .map(|(index, desc)| {
                let path = desc.path();
                RouteInfoWire {
                    index,
                    path,
                    group_path: desc.group_path,
                    stage: desc.stage,
                    leaf: desc.leaf,
                    handler: desc.handler.to_owned(),
                    update_mask: desc.update_mask,
                    is_opaque: desc.is_opaque,
                    has_guard: desc.has_guard,
                    has_auth: desc.has_auth,
                    layers: desc.layers,
                    is_catch_all: desc.is_catch_all,
                }
            })
            .collect();
        let heatmap = self
            .actors
            .route_heatmap()
            .into_iter()
            .map(|m| RouteHeatmapWire {
                route: m.route,
                hits: m.hits,
                errors: m.errors,
                total_exec_us: m.total_exec_us,
                max_exec_us: m.max_exec_us,
                avg_exec_us: m.avg_exec_us,
            })
            .collect();
        RoutesResponse {
            routes,
            shadowed,
            heatmap,
        }
    }

    fn list_actors(&self) -> ActorsListResponse {
        let actors: Vec<ActorRowWire> = self
            .actors
            .inspect_all()
            .into_iter()
            .map(map_actor_row)
            .collect();
        let quarantined: Vec<QuarantinedWire> = self
            .actors
            .quarantined()
            .into_iter()
            .map(|q| QuarantinedWire {
                key: q.key.encode_key(),
                remaining_ms: q.remaining_ms,
                restarts_in_window: q.restarts_in_window,
            })
            .collect();
        ActorsListResponse {
            total: actors.len(),
            actors,
            quarantined,
        }
    }

    fn actor_detail(&self, raw_key: &str) -> Result<ActorDetailResponse, BackendError> {
        let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
        let Some(info) = self.actors.inspect_actor(&key) else {
            return Err(BackendError::NotFound(format!(
                "actor `{raw_key}` not found"
            )));
        };
        let state = match self.actors.session_latest(&key) {
            Some(arc_state) => self
                .codec
                .encode_state(&arc_state)
                .map_err(BackendError::Internal)?,
            None => Value::Null,
        };
        let flight_recorder: Vec<TurnRecordWire> = self
            .actors
            .flight_recorder(&key)
            .unwrap_or_default()
            .into_iter()
            .map(map_turn_record)
            .collect();
        let reproducer_rust = export_actor_reproducer(raw_key, &state, &flight_recorder);
        Ok(ActorDetailResponse {
            actor: map_actor_row(info),
            state,
            state_editable: self.codec.supports_state_edit(),
            event_injectable: self.codec.supports_event_inject(),
            flight_recorder,
            reproducer_rust,
        })
    }

    fn patch_state<'a>(
        &'a self,
        raw_key: &'a str,
        expected_revision: Option<u64>,
        mode: PatchMode,
        patch: Value,
    ) -> BoxFuture<'a, Result<PatchStateResponse, BackendError>> {
        Box::pin(async move {
            if !self.codec.supports_state_edit() {
                return Err(BackendError::Unprocessable(String::from(
                    "configured InspectCodec is read-only and does not support state decoding",
                )));
            }
            let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
            let next_json = match mode {
                PatchMode::Replace => patch,
                PatchMode::Merge => {
                    let Some(current) = self.actors.session_latest(&key) else {
                        return Err(BackendError::NotFound(format!(
                            "actor `{raw_key}` not found"
                        )));
                    };
                    let mut merged = self
                        .codec
                        .encode_state_for_patch(&current)
                        .map_err(BackendError::Internal)?;
                    apply_json_merge_patch(&mut merged, patch);
                    merged
                }
            };
            let next_state = self
                .codec
                .decode_state(next_json)
                .map_err(BackendError::Unprocessable)?;
            let new_rev = self
                .actors
                .admin_patch_state(&key, expected_revision, next_state)
                .await
                .map_err(map_admin_state_error)?;
            let redacted = match self.actors.session_latest(&key) {
                Some(arc_state) => self
                    .codec
                    .encode_state(&arc_state)
                    .map_err(BackendError::Internal)?,
                None => Value::Null,
            };
            Ok(PatchStateResponse {
                key: raw_key.to_owned(),
                revision: new_rev,
                state: redacted,
            })
        })
    }

    fn reset_state<'a>(
        &'a self,
        raw_key: &'a str,
        expected_revision: Option<u64>,
    ) -> BoxFuture<'a, Result<PatchStateResponse, BackendError>> {
        Box::pin(async move {
            let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
            let new_rev = self
                .actors
                .admin_reset_state(&key, expected_revision)
                .await
                .map_err(map_admin_state_error)?;
            let redacted = match self.actors.session_latest(&key) {
                Some(arc_state) => self
                    .codec
                    .encode_state(&arc_state)
                    .map_err(BackendError::Internal)?,
                None => Value::Null,
            };
            Ok(PatchStateResponse {
                key: raw_key.to_owned(),
                revision: new_rev,
                state: redacted,
            })
        })
    }

    fn inject_event<'a>(
        &'a self,
        raw_key: &'a str,
        event_json: Value,
        priority: Priority,
    ) -> BoxFuture<'a, Result<InjectEventResponse, BackendError>> {
        Box::pin(async move {
            if !self.codec.supports_event_inject() {
                return Err(BackendError::Unprocessable(String::from(
                    "configured InspectCodec does not support event injection",
                )));
            }
            let expected_key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
            let event = self
                .codec
                .decode_event(raw_key, event_json)
                .map_err(BackendError::Unprocessable)?;
            if let Some(routed) = self.actors.key(&event)
                && routed != expected_key
            {
                return Err(BackendError::BadRequest(format!(
                    "decoded event routes to key `{}` instead of `{raw_key}`",
                    routed.encode_key()
                )));
            }
            let ticket = self
                .actors
                .admin_inject(event, priority)
                .map_err(|rej| BackendError::Conflict(format!("rejected: {:?}", rej.reason)))?;
            let outcome = match ticket.await {
                Ok(Outcome::Unmatched) => String::from("unmatched"),
                Ok(Outcome::Handled) => String::from("handled"),
                Ok(Outcome::Changed) => String::from("changed"),
                Ok(Outcome::Replied(_)) => String::from("replied"),
                Ok(Outcome::ChangedAndReplied(_)) => String::from("changed_and_replied"),
                Err(err) => format!("turn_error: {err}"),
            };
            Ok(InjectEventResponse {
                key: raw_key.to_owned(),
                accepted: true,
                outcome,
            })
        })
    }

    fn evict<'a>(
        &'a self,
        raw_key: &'a str,
    ) -> BoxFuture<'a, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
            let ok = self.actors.admin_evict(&key).await;
            let detail = if ok {
                format!("actor `{raw_key}` evicted")
            } else {
                format!("actor `{raw_key}` was not live")
            };
            Ok(ActionResultResponse { ok, detail })
        })
    }

    fn unquarantine(&self, raw_key: &str) -> Result<ActionResultResponse, BackendError> {
        let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
        let ok = self.actors.admin_unquarantine(&key);
        let detail = if ok {
            format!("actor `{raw_key}` unquarantined")
        } else {
            format!("actor `{raw_key}` was not quarantined")
        };
        Ok(ActionResultResponse { ok, detail })
    }

    fn cancel_wait<'a>(
        &'a self,
        raw_key: &'a str,
    ) -> BoxFuture<'a, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
            let ok = self
                .actors
                .cancel_wait(&key)
                .await
                .map_err(|r| BackendError::Conflict(format!("cancel_wait rejected: {r:?}")))?;
            let detail = if ok {
                format!("active wait cancelled for `{raw_key}`")
            } else {
                format!("no active wait armed for `{raw_key}`")
            };
            Ok(ActionResultResponse { ok, detail })
        })
    }

    fn subscribe_tap(
        &self,
        raw_key: &str,
        limits: TapLimits,
    ) -> Result<mpsc::Receiver<TapEventWire>, BackendError> {
        let key = K::decode_key(raw_key).map_err(BackendError::BadRequest)?;
        let mut sub = self.actors.tap(key, limits);
        let (tx, rx) = mpsc::channel(limits.buffer.max(1));
        tokio::spawn(async move {
            while let Some(ev) = sub.recv().await {
                let wire = TapEventWire {
                    key: ev.key.encode_key(),
                    record: map_turn_record(ev.record),
                };
                if tx.send(wire).await.is_err() {
                    break;
                }
            }
        });
        Ok(rx)
    }

    fn recent_events(&self) -> Vec<RuntimeEventWire> {
        self.events.snapshot()
    }

    fn subscribe_events(&self) -> broadcast::Receiver<RuntimeEventWire> {
        self.events.tx.subscribe()
    }
}

fn map_admin_state_error<E: fmt::Display>(err: AdminStateError<E>) -> BackendError {
    match err {
        AdminStateError::NotFound => BackendError::NotFound(err.to_string()),
        AdminStateError::RevisionConflict { .. } | AdminStateError::Closed => {
            BackendError::Conflict(err.to_string())
        }
        AdminStateError::Hook(inner) => {
            BackendError::Unprocessable(format!("commit hook rejected edit: {inner}"))
        }
    }
}

pub(crate) struct DurableHostBackend<H> {
    host: Arc<H>,
}

impl<H: DurableHost + 'static> DurableHostBackend<H> {
    pub(crate) const fn new(host: Arc<H>) -> Self {
        Self { host }
    }
}

impl<H: DurableHost + 'static> DurableBackend for DurableHostBackend<H> {
    fn diagnostics(&self) -> BoxFuture<'_, Result<DurableDiagnostics, BackendError>> {
        Box::pin(async move {
            self.host
                .durable_diagnostics()
                .await
                .map_err(|e| BackendError::Internal(e.to_string()))
        })
    }

    fn reconcile_unknown(
        &self,
        id: DurableEffectId,
        action: ReconcileAction,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let status = self
                .host
                .reconcile_unknown(&id, action, true)
                .await
                .map_err(|e| BackendError::Conflict(e.to_string()))?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!("effect reconciled -> {status:?}"),
            })
        })
    }

    fn retry_head<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFuture<'a, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let entry = self
                .host
                .manual_retry_head(address, true)
                .await
                .map_err(|e| BackendError::Conflict(e.to_string()))?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!("re-enabled head seq {} for `{address}`", entry.seq),
            })
        })
    }
}

pub(crate) struct ClusterNodeBackend {
    node: ClusterNode,
}

impl ClusterNodeBackend {
    pub(crate) const fn new(node: ClusterNode) -> Self {
        Self { node }
    }
}

impl ClusterBackend for ClusterNodeBackend {
    fn topology(&self) -> BoxFuture<'_, ClusterTopology> {
        Box::pin(async move { self.node.cluster_topology().await })
    }

    fn readiness(&self, max_redb_lag_slots: u64) -> Result<(), String> {
        self.node.readiness_check(max_redb_lag_slots)
    }

    fn prometheus_metrics(&self) -> String {
        self.node.render_prometheus_metrics()
    }

    fn compact_shard(
        &self,
        shard: usize,
        up_to_slot: Option<u64>,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let target = if let Some(slot) = up_to_slot {
                slot
            } else {
                let (_, last, _, _) = self
                    .node
                    .local_shard_meta(shard)
                    .await
                    .map_err(|e| BackendError::NotFound(e.to_string()))?;
                last
            };
            let base = self
                .node
                .compact_shard(shard, target, Duration::from_secs(5))
                .await
                .map_err(|e| BackendError::Conflict(e.to_string()))?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!("shard {shard} compacted to base_slot={base}"),
            })
        })
    }

    fn drain_node(&self) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let report = self.node.graceful_drain(Duration::from_secs(15)).await;
            let detail = format!(
                "node {} Draining (leaders_transferred={}, chats_handed_off={}, remaining_owned={}, elapsed_ms={})",
                report.node_id,
                report.leaders_transferred,
                report.chats_handed_off,
                report.remaining_owned_chats,
                report.elapsed_ms,
            );
            if report.remaining_owned_chats > 0 {
                return Err(BackendError::Conflict(detail));
            }
            Ok(ActionResultResponse { ok: true, detail })
        })
    }

    fn undrain_node(&self) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            let resumed = self.node.end_drain();
            let rec = self.node.self_record();
            let detail = if resumed {
                format!(
                    "node {} resumed Alive (capacity={})",
                    rec.node_id, rec.free_capacity
                )
            } else {
                format!(
                    "node {} was not Draining (state={:?})",
                    rec.node_id, rec.state
                )
            };
            Ok(ActionResultResponse {
                ok: resumed,
                detail,
            })
        })
    }

    fn reconfigure_voters(
        &self,
        shard: usize,
        new_voters: Vec<u64>,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            if new_voters.is_empty() {
                return Err(BackendError::BadRequest(String::from(
                    "new_voters must contain at least one voter node ID",
                )));
            }
            let mut deduped = new_voters.clone();
            deduped.sort_unstable();
            deduped.dedup();
            if deduped.len() != new_voters.len() {
                return Err(BackendError::BadRequest(String::from(
                    "new_voters must not contain duplicate node IDs",
                )));
            }
            let cfg_ver = self
                .node
                .reconfigure_voters(shard, deduped.clone(), Duration::from_secs(5))
                .await
                .map_err(|e| BackendError::Conflict(e.to_string()))?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!("shard {shard} voters={deduped:?} finalized at cfg v{cfg_ver}"),
            })
        })
    }

    fn trigger_sync(
        &self,
        shard: usize,
    ) -> BoxFuture<'_, Result<ActionResultResponse, BackendError>> {
        Box::pin(async move {
            self.node
                .trigger_sync(shard)
                .await
                .map_err(|e| BackendError::Conflict(e.to_string()))?;
            Ok(ActionResultResponse {
                ok: true,
                detail: format!("shard {shard} catch-up sync triggered"),
            })
        })
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive low-cardinality summary mapper across all RuntimeEvent variants"
)]
fn summarize_runtime_event(event: &RuntimeEvent) -> (&'static str, String) {
    match event {
        RuntimeEvent::ActorSpawned { active_actors } => {
            ("actor_spawned", format!("active={active_actors}"))
        }
        RuntimeEvent::ActorExited {
            reason,
            active_actors,
        } => (
            "actor_exited",
            format!("reason={reason:?} active={active_actors}"),
        ),
        RuntimeEvent::ActorPanicked {
            restarts_in_window,
            max_restarts,
        } => (
            "actor_panicked",
            format!("restarts={restarts_in_window}/{max_restarts}"),
        ),
        RuntimeEvent::ActorQuarantined {
            restarts_in_window,
            max_restarts,
            window,
        } => (
            "actor_quarantined",
            format!(
                "restarts={restarts_in_window}/{max_restarts} window={}s",
                window.as_secs()
            ),
        ),
        RuntimeEvent::AdmissionRejected {
            reason,
            in_flight,
            limit,
        } => (
            "admission_rejected",
            format!("reason={reason:?} in_flight={in_flight}/{limit}"),
        ),
        RuntimeEvent::MailboxOverflow { dropped, coalesced } => (
            "mailbox_overflow",
            format!("dropped={dropped} coalesced={coalesced}"),
        ),
        RuntimeEvent::TurnStarted {
            in_flight,
            queue_depth,
            queue_wait,
        } => (
            "turn_started",
            format!(
                "in_flight={in_flight} queue={queue_depth} wait={}us",
                queue_wait.as_micros()
            ),
        ),
        RuntimeEvent::TurnSlow { elapsed, route } => (
            "turn_slow",
            format!(
                "elapsed={}ms route={}",
                elapsed.as_millis(),
                route.as_deref().unwrap_or("-")
            ),
        ),
        RuntimeEvent::TurnFinished {
            outcome,
            duration,
            queue_wait,
            in_flight,
        } => (
            "turn_finished",
            format!(
                "outcome={} exec={}us wait={}us in_flight={in_flight}",
                outcome.as_str(),
                duration.as_micros(),
                queue_wait.as_micros()
            ),
        ),
        RuntimeEvent::CommitHookFailed { rolled_back } => {
            ("commit_hook_failed", format!("rolled_back={rolled_back}"))
        }
        RuntimeEvent::InitFailed { timed_out } => ("init_failed", format!("timed_out={timed_out}")),
        RuntimeEvent::Shutdown {
            phase,
            remaining_in_flight,
        } => (
            "shutdown",
            format!("phase={phase:?} remaining={remaining_in_flight}"),
        ),
        RuntimeEvent::JobStarted { active_jobs } => {
            ("job_started", format!("active_jobs={active_jobs}"))
        }
        RuntimeEvent::JobFinished {
            outcome,
            context_attempts,
            duration,
        } => (
            "job_finished",
            format!(
                "outcome={outcome:?} attempts={context_attempts} dur={}ms",
                duration.as_millis()
            ),
        ),
        RuntimeEvent::WebhookOutcome {
            status_code,
            duplicate,
            used_reply,
        } => (
            "webhook_outcome",
            format!("status={status_code} dup={duplicate} reply={used_reply}"),
        ),
        RuntimeEvent::WaitTimedOut => ("wait_timed_out", String::from("short wait timed out")),
        RuntimeEvent::WaitCancelled => ("wait_cancelled", String::from("short wait cancelled")),
        RuntimeEvent::AdminMutation { action } => ("admin_mutation", format!("action={action}")),
        _ => ("runtime_event", format!("{event:?}")),
    }
}
