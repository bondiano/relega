//! Axum HTTP + JSON + SSE admin server for [`InspectHost`].

use std::convert::Infallible;
use std::fmt::{self, Write as _};
#[cfg(unix)]
use std::fs::remove_file;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::serve;
use futures_core::Stream;
use relega_cluster_net::ClusterNode;
use relega_core::bot::Program;
use relega_storage::{DurableEffectId, DurableHost};
use relega_tokio::{ActorLifecycle, Initialize, Priority, TapLimits};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq as _;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::audit::AuditLog;
use crate::backend::{
    ActorBackend, AgentInspectBackend, BackendError, ChannelsInspectBackend, ClusterBackend,
    ClusterNodeBackend, DurableBackend, DurableHostBackend, RegistryActors, RegistryBackend,
    SupportDeliveryInspectBackend,
};
use crate::codec::{InspectCodec, InspectKey};
use crate::reproducer::export_cluster_reproducer;
use crate::wire::{
    AgentForkRequestWire, CaseDeliveryRetryRequestWire, CompactShardRequest, ErrorResponse,
    HitlDecisionRequestWire, InjectEventRequest, NodeSummaryResponse, PatchStateRequest,
    ReconcileEffectRequest, ReconfigureVotersRequest, ResetStateRequest, RetryHeadRequest,
    RuntimeEventWire, TapEventWire, TriggerSyncRequest,
};

const MAX_ADMIN_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Configuration for [`InspectHost`] and its HTTP/UDS admin server.
#[derive(Clone, Debug)]
pub struct InspectConfig {
    /// Human-readable node label returned in `/_relega/summary`.
    pub node_name: String,
    /// Default loopback TCP bind address (`127.0.0.1:9091`).
    pub bind_addr: SocketAddr,
    /// Optional Unix domain socket path for local-only administration.
    pub uds_path: Option<PathBuf>,
    /// Optional Bearer token verified in constant time against `Authorization: Bearer <token>`.
    pub bearer_token: Option<String>,
    /// Allow live mutating operations (`PATCH`/`POST`). Defaults to `false` (read-only).
    pub allow_mutations: bool,
    /// Per-actor Flight Recorder ring capacity automatically enabled on attached registries.
    pub flight_recorder_capacity: usize,
    /// Ring buffer size for recent runtime events replayed to `/_relega/events` subscribers.
    pub event_buffer_capacity: usize,
    /// Maximum number of entries retained in the in-memory admin audit ring buffer.
    pub audit_capacity: usize,
    /// Upper cap on `ttl_secs` accepted by `GET /_relega/actors/{key}/tap`.
    pub max_tap_ttl: Duration,
    /// Upper cap on `max_events` accepted by `GET /_relega/actors/{key}/tap`.
    pub max_tap_events: usize,
    /// Maximum unapplied `redb`/opaque slot lag permitted by `GET /readyz` (default `256`).
    pub max_ready_redb_lag_slots: u64,
}

impl Default for InspectConfig {
    fn default() -> Self {
        Self {
            node_name: String::from("local"),
            bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 9091)),
            uds_path: None,
            bearer_token: None,
            allow_mutations: false,
            flight_recorder_capacity: 32,
            event_buffer_capacity: 256,
            audit_capacity: 256,
            max_tap_ttl: Duration::from_secs(300),
            max_tap_events: 1_000,
            max_ready_redb_lag_slots: 256,
        }
    }
}

impl InspectConfig {
    /// Set the node label advertised in `/_relega/summary`.
    #[must_use]
    pub fn node_name(mut self, name: impl Into<String>) -> Self {
        self.node_name = name.into();
        self
    }

    /// Set the loopback TCP bind address.
    #[must_use]
    pub const fn bind_addr(mut self, addr: SocketAddr) -> Self {
        self.bind_addr = addr;
        self
    }

    /// Configure an optional Unix domain socket path.
    #[must_use]
    pub fn uds_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.uds_path = Some(path.into());
        self
    }

    /// Require `Authorization: Bearer <token>` on every admin endpoint.
    #[must_use]
    pub fn bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(token.into());
        self
    }

    /// Explicitly enable or disable live mutating admin actions (`false` by default).
    #[must_use]
    pub const fn allow_mutations(mut self, allow: bool) -> Self {
        self.allow_mutations = allow;
        self
    }

    /// Configure maximum `redb` slot lag tolerated by `GET /readyz`.
    #[must_use]
    pub const fn max_ready_redb_lag_slots(mut self, max_lag: u64) -> Self {
        self.max_ready_redb_lag_slots = max_lag;
        self
    }

    /// Configure per-actor Flight Recorder ring capacity (`0` disables auto-enabling).
    #[must_use]
    pub const fn flight_recorder_capacity(mut self, cap: usize) -> Self {
        self.flight_recorder_capacity = cap;
        self
    }
}

struct InspectState {
    config: InspectConfig,
    started_at: Instant,
    actors: Arc<dyn ActorBackend>,
    durable: Option<Arc<dyn DurableBackend>>,
    cluster: Option<Arc<dyn ClusterBackend>>,
    agent: Option<Arc<dyn AgentInspectBackend>>,
    channels: Option<Arc<dyn ChannelsInspectBackend>>,
    support_delivery: Option<Arc<dyn SupportDeliveryInspectBackend>>,
    audit: AuditLog,
}

/// Type-erased admin introspection host exposing HTTP+JSON+SSE routes over an
/// actor [`relega_tokio::Registry`], optional [`DurableHost`], and optional [`ClusterNode`].
#[derive(Clone)]
pub struct InspectHost {
    state: Arc<InspectState>,
}

impl fmt::Debug for InspectHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InspectHost")
            .field("node_name", &self.state.config.node_name)
            .field("allow_mutations", &self.state.config.allow_mutations)
            .finish_non_exhaustive()
    }
}

impl InspectHost {
    /// Attach an [`relega_tokio::Actors`] runtime with a [`InspectCodec`] and [`InspectConfig`].
    ///
    /// Automatically enables the live route heatmap and Flight Recorder (when
    /// `config.flight_recorder_capacity > 0`) on `actors`.
    #[must_use]
    pub fn new<P, I, R, L, K, S, E, D, M, Out, C>(
        actors: RegistryActors<P, I, R, L, K, S, E, D, M, Out>,
        codec: C,
        config: InspectConfig,
    ) -> Self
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
        let backend = RegistryBackend::new(
            actors,
            codec,
            config.flight_recorder_capacity,
            config.event_buffer_capacity,
        );
        let audit = AuditLog::new(config.audit_capacity);
        Self {
            state: Arc::new(InspectState {
                config,
                started_at: Instant::now(),
                actors: Arc::new(backend),
                durable: None,
                cluster: None,
                agent: None,
                channels: None,
                support_delivery: None,
                audit,
            }),
        }
    }

    /// Attach a [`DurableHost`] so `/_relega/durable/*` endpoints become active.
    #[must_use]
    pub fn with_durable<H: DurableHost + 'static>(mut self, host: Arc<H>) -> Self {
        let state = Arc::make_mut_or_clone(&mut self.state);
        state.durable = Some(Arc::new(DurableHostBackend::new(host)));
        self
    }

    /// Attach a [`ClusterNode`] so `/_relega/cluster/*` endpoints become active.
    #[must_use]
    pub fn with_cluster(mut self, node: ClusterNode) -> Self {
        let state = Arc::make_mut_or_clone(&mut self.state);
        state.cluster = Some(Arc::new(ClusterNodeBackend::new(node)));
        self
    }

    /// Attach a decoupled [`AgentInspectBackend`] so `/_relega/agents` and
    /// `/_relega/agents/{run_id}/hitl` become active for `relega-observer` `7:Agents`.
    #[must_use]
    pub fn with_agent(mut self, backend: Arc<dyn AgentInspectBackend>) -> Self {
        let state = Arc::make_mut_or_clone(&mut self.state);
        state.agent = Some(backend);
        self
    }

    /// Attach a decoupled [`ChannelsInspectBackend`] so `/_relega/channels` becomes active
    /// for `relega-observer` `8:Channels`.
    #[must_use]
    pub fn with_channels(mut self, backend: Arc<dyn ChannelsInspectBackend>) -> Self {
        let state = Arc::make_mut_or_clone(&mut self.state);
        state.channels = Some(backend);
        self
    }

    /// Attach a decoupled [`SupportDeliveryInspectBackend`] so `/_relega/support/*` routes
    /// expose per-case delivery status, role-filtered queues, PII-free metrics, and safe retries (`M11`).
    #[must_use]
    pub fn with_support_delivery(
        mut self,
        backend: Arc<dyn SupportDeliveryInspectBackend>,
    ) -> Self {
        let state = Arc::make_mut_or_clone(&mut self.state);
        state.support_delivery = Some(backend);
        self
    }

    /// Build the Axum [`Router`] serving all `/_relega/*`, `/livez`, `/readyz`, and `/metrics` endpoints.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/livez", get(handle_livez))
            .route("/readyz", get(handle_readyz))
            .route("/metrics", get(handle_prometheus_metrics))
            .route("/_relega/summary", get(handle_summary))
            .route("/_relega/routes", get(handle_routes))
            .route("/_relega/actors", get(handle_actors_list))
            .route("/_relega/actors/{key}", get(handle_actor_detail))
            .route("/_relega/actors/{key}/state", patch(handle_patch_state))
            .route(
                "/_relega/actors/{key}/state/reset",
                post(handle_reset_state),
            )
            .route("/_relega/actors/{key}/inject", post(handle_inject_event))
            .route("/_relega/actors/{key}/evict", post(handle_evict))
            .route(
                "/_relega/actors/{key}/unquarantine",
                post(handle_unquarantine),
            )
            .route(
                "/_relega/actors/{key}/cancel-wait",
                post(handle_cancel_wait),
            )
            .route("/_relega/actors/{key}/tap", get(handle_actor_tap))
            .route("/_relega/events", get(handle_runtime_events))
            .route("/_relega/audit", get(handle_audit_log))
            .route(
                "/_relega/durable/diagnostics",
                get(handle_durable_diagnostics),
            )
            .route("/_relega/durable/reconcile", post(handle_durable_reconcile))
            .route(
                "/_relega/durable/retry-head",
                post(handle_durable_retry_head),
            )
            .route("/_relega/cluster/topology", get(handle_cluster_topology))
            .route(
                "/_relega/cluster/reproducer",
                get(handle_cluster_reproducer),
            )
            .route("/_relega/cluster/compact", post(handle_cluster_compact))
            .route("/_relega/cluster/drain", post(handle_cluster_drain))
            .route("/_relega/cluster/undrain", post(handle_cluster_undrain))
            .route(
                "/_relega/cluster/reconfigure",
                post(handle_cluster_reconfigure),
            )
            .route("/_relega/cluster/sync", post(handle_cluster_sync))
            .route("/_relega/agents", get(handle_agents_snapshot))
            .route("/_relega/agents/{run_id}/hitl", post(handle_agent_hitl))
            .route("/_relega/agents/{run_id}/fork", post(handle_agent_fork))
            .route("/_relega/channels", get(handle_channels_snapshot))
            .route(
                "/_relega/support/cases/{org_id}/{case_id}",
                get(handle_support_case_snapshot),
            )
            .route("/_relega/support/metrics", get(handle_support_metrics))
            .route("/_relega/support/retry", post(handle_support_retry))
            .with_state(Arc::clone(&self.state))
    }

    /// Bind a loopback TCP listener on `addr` (use `127.0.0.1:0` for ephemeral port) and
    /// spawn the admin server in a background Tokio task.
    pub async fn spawn_tcp(&self, addr: SocketAddr) -> io::Result<InspectHandle> {
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        let app = self.router();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                })
                .await;
        });
        Ok(InspectHandle {
            local_addr: Some(local_addr),
            uds_path: None,
            stop_tx: Some(stop_tx),
            task: Some(task),
        })
    }

    /// Bind the TCP address configured in [`InspectConfig::bind_addr`] and spawn the server.
    pub async fn spawn(&self) -> io::Result<InspectHandle> {
        #[cfg(unix)]
        if let Some(path) = &self.state.config.uds_path {
            return self.spawn_uds(path.clone());
        }
        self.spawn_tcp(self.state.config.bind_addr).await
    }

    /// Bind a Unix domain socket at `path` and spawn the admin server in a background task.
    #[cfg(unix)]
    pub fn spawn_uds(&self, path: PathBuf) -> io::Result<InspectHandle> {
        if path.exists() {
            let _ = remove_file(&path);
        }
        let listener = UnixListener::bind(&path)?;
        let app = self.router();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                })
                .await;
        });
        Ok(InspectHandle {
            local_addr: None,
            uds_path: Some(path),
            stop_tx: Some(stop_tx),
            task: Some(task),
        })
    }
}

trait ArcMutHelper {
    fn make_mut_or_clone(arc: &mut Arc<InspectState>) -> &mut InspectState;
}

impl ArcMutHelper for Arc<InspectState> {
    fn make_mut_or_clone(arc: &mut Arc<InspectState>) -> &mut InspectState {
        if Arc::get_mut(arc).is_none() {
            let cloned = InspectState {
                config: arc.config.clone(),
                started_at: arc.started_at,
                actors: Arc::clone(&arc.actors),
                durable: arc.durable.clone(),
                cluster: arc.cluster.clone(),
                agent: arc.agent.clone(),
                channels: arc.channels.clone(),
                support_delivery: arc.support_delivery.clone(),
                audit: AuditLog::new(arc.config.audit_capacity),
            };
            *arc = Arc::new(cloned);
        }
        Arc::get_mut(arc).expect("uniquely owned after clone")
    }
}

/// Running background admin server handle returned by [`InspectHost::spawn_tcp`] or
/// [`InspectHost::spawn_uds`].
pub struct InspectHandle {
    local_addr: Option<SocketAddr>,
    uds_path: Option<PathBuf>,
    stop_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl fmt::Debug for InspectHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InspectHandle")
            .field("local_addr", &self.local_addr)
            .field("uds_path", &self.uds_path)
            .finish_non_exhaustive()
    }
}

impl InspectHandle {
    /// Bound TCP address, if spawned over TCP.
    #[must_use]
    pub const fn local_addr(&self) -> Option<SocketAddr> {
        self.local_addr
    }

    /// Base HTTP URL (`http://127.0.0.1:<port>`), if spawned over TCP.
    #[must_use]
    pub fn base_url(&self) -> Option<String> {
        self.local_addr.map(|addr| format!("http://{addr}"))
    }

    /// Bound Unix domain socket path, if spawned over UDS.
    #[must_use]
    pub fn uds_path(&self) -> Option<&PathBuf> {
        self.uds_path.as_ref()
    }

    /// Gracefully shut down the admin server and remove any bound UDS socket file.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        #[cfg(unix)]
        if let Some(path) = self.uds_path.take() {
            let _ = remove_file(path);
        }
    }
}

impl Drop for InspectHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

// ---------------------------------------------------------------------------
// Auth, mutation guard, and JSON response helpers
// ---------------------------------------------------------------------------

fn check_auth(state: &InspectState, headers: &HeaderMap) -> Result<(), Response> {
    let Some(expected) = &state.config.bearer_token else {
        return Ok(());
    };
    let provided = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let matched = provided.len() == expected.len()
        && bool::from(provided.as_bytes().ct_eq(expected.as_bytes()));
    if matched {
        Ok(())
    } else {
        Err(error_response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or invalid Bearer token",
        ))
    }
}

fn check_mutations_allowed(
    state: &InspectState,
    action: &str,
    target: &str,
) -> Result<(), Response> {
    if state.config.allow_mutations {
        Ok(())
    } else {
        state.audit.record(
            action,
            target,
            None,
            "denied",
            "mutations disabled (read-only mode)",
        );
        Err(error_response(
            StatusCode::FORBIDDEN,
            "mutations_disabled",
            "admin server is running in read-only mode (set allow_mutations = true to enable)",
        ))
    }
}

fn json_response<T: Serialize>(status: StatusCode, payload: &T) -> Response {
    match serde_json::to_vec(payload) {
        Ok(bytes) => (status, [(CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "serialize_error",
            &err.to_string(),
        ),
    }
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    let body = ErrorResponse {
        code: code.to_owned(),
        message: message.to_owned(),
    };
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    (status, [(CONTENT_TYPE, "application/json")], bytes).into_response()
}

fn map_backend_error(err: BackendError) -> Response {
    match err {
        BackendError::BadRequest(msg) => {
            error_response(StatusCode::BAD_REQUEST, "bad_request", &msg)
        }
        BackendError::NotFound(msg) => error_response(StatusCode::NOT_FOUND, "not_found", &msg),
        BackendError::Conflict(msg) => error_response(StatusCode::CONFLICT, "conflict", &msg),
        BackendError::Unprocessable(msg) => {
            error_response(StatusCode::UNPROCESSABLE_ENTITY, "unprocessable", &msg)
        }
        BackendError::Internal(msg) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", &msg)
        }
    }
}

fn parse_json_body<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, Response> {
    if bytes.len() > MAX_ADMIN_BODY_BYTES {
        return Err(error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "request body exceeds 2 MiB limit",
        ));
    }
    serde_json::from_slice(bytes).map_err(|err| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_json",
            &format!("invalid JSON body: {err}"),
        )
    })
}

// ---------------------------------------------------------------------------
// Kubernetes probes & Prometheus metrics
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct LivezResponse {
    status: &'static str,
    node_name: String,
    uptime_ms: u64,
}

#[derive(Serialize)]
struct ReadyzResponse {
    ready: bool,
    node_name: String,
    reason: Option<String>,
}

/// Process liveness probe (`GET /livez`). NEVER depends on Paxos quorum or external I/O.
async fn handle_livez(State(state): State<Arc<InspectState>>) -> Response {
    let uptime_ms = u64::try_from(state.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
    let payload = LivezResponse {
        status: "alive",
        node_name: state.config.node_name.clone(),
        uptime_ms,
    };
    json_response(StatusCode::OK, &payload)
}

/// Cluster & runtime readiness probe (`GET /readyz`). Checks actor runtime health plus
/// attached `ClusterNode` draining state, voter quorum reachability, and `redb` apply lag.
async fn handle_readyz(State(state): State<Arc<InspectState>>) -> Response {
    let actor_health = state.actors.health().await;
    if matches!(actor_health.status.as_str(), "draining" | "unavailable") {
        let payload = ReadyzResponse {
            ready: false,
            node_name: state.config.node_name.clone(),
            reason: Some(format!("actor runtime status is {}", actor_health.status)),
        };
        return json_response(StatusCode::SERVICE_UNAVAILABLE, &payload);
    }
    if let Some(ref cluster) = state.cluster
        && let Err(reason) = cluster.readiness(state.config.max_ready_redb_lag_slots)
    {
        let payload = ReadyzResponse {
            ready: false,
            node_name: state.config.node_name.clone(),
            reason: Some(reason),
        };
        return json_response(StatusCode::SERVICE_UNAVAILABLE, &payload);
    }
    let payload = ReadyzResponse {
        ready: true,
        node_name: state.config.node_name.clone(),
        reason: None,
    };
    json_response(StatusCode::OK, &payload)
}

/// Prometheus text exposition endpoint (`GET /metrics`) combining actor registry gauges with
/// attached [`ClusterNode`] + `RedbShardStore` histograms, counters, and gauges.
async fn handle_prometheus_metrics(State(state): State<Arc<InspectState>>) -> Response {
    let summary = state.actors.summary();
    let mut body = String::with_capacity(2048);
    let _ = writeln!(
        body,
        "# HELP relega_actors_active Active live actors in the registry."
    );
    let _ = writeln!(body, "# TYPE relega_actors_active gauge");
    let _ = writeln!(body, "relega_actors_active {}", summary.active_actors);
    let _ = writeln!(
        body,
        "# HELP relega_turns_in_flight Actor turns currently executing."
    );
    let _ = writeln!(body, "# TYPE relega_turns_in_flight gauge");
    let _ = writeln!(body, "relega_turns_in_flight {}", summary.in_flight);
    let _ = writeln!(
        body,
        "# HELP relega_actors_queued_turns Total queued turns across active actor mailboxes."
    );
    let _ = writeln!(body, "# TYPE relega_actors_queued_turns gauge");
    let _ = writeln!(
        body,
        "relega_actors_queued_turns {}",
        summary.total_queued_turns
    );
    if let Some(ref cluster) = state.cluster {
        body.push_str(&cluster.prometheus_metrics());
    }
    (
        StatusCode::OK,
        [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// HTTP Handlers
// ---------------------------------------------------------------------------

async fn handle_summary(State(state): State<Arc<InspectState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let health = state.actors.health().await;
    let registry = state.actors.summary();
    let uptime_ms = u64::try_from(state.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
    let payload = NodeSummaryResponse {
        node_name: state.config.node_name.clone(),
        allow_mutations: state.config.allow_mutations,
        uptime_ms,
        health,
        registry,
        has_durable: state.durable.is_some(),
        has_cluster: state.cluster.is_some(),
        has_agents: state.agent.is_some(),
        has_channels: state.channels.is_some(),
    };
    json_response(StatusCode::OK, &payload)
}

async fn handle_routes(State(state): State<Arc<InspectState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    json_response(StatusCode::OK, &state.actors.routes())
}

#[derive(Deserialize)]
struct ActorsQuery {
    #[serde(default)]
    stuck_ms: Option<u64>,
    #[serde(default)]
    min_queue: Option<usize>,
    #[serde(default)]
    quarantined: Option<bool>,
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn handle_actors_list(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Query(query): Query<ActorsQuery>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let mut list = state.actors.list_actors();
    list.actors.retain(|row| {
        if let Some(min_stuck) = query.stuck_ms
            && row.current_turn_elapsed_ms.unwrap_or(0) < min_stuck
        {
            return false;
        }
        if let Some(min_q) = query.min_queue
            && row.mailbox_len < min_q
        {
            return false;
        }
        if let Some(want_q) = query.quarantined {
            let is_q = row.quarantined_remaining_ms.is_some();
            if is_q != want_q {
                return false;
            }
        }
        if let Some(stage_filter) = &query.stage
            && row.stage_name.as_deref() != Some(stage_filter.as_str())
        {
            return false;
        }
        if let Some(needle) = &query.q {
            let needle_lc = needle.to_ascii_lowercase();
            let in_key = row.key.to_ascii_lowercase().contains(&needle_lc);
            let in_stage = row
                .stage_name
                .as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains(&needle_lc));
            let in_route = row
                .current_route
                .as_deref()
                .is_some_and(|r| r.to_ascii_lowercase().contains(&needle_lc));
            if !in_key && !in_stage && !in_route {
                return false;
            }
        }
        true
    });

    match query.sort.as_deref() {
        Some("queue") => list.actors.sort_by(|a, b| {
            b.mailbox_len
                .cmp(&a.mailbox_len)
                .then_with(|| a.key.cmp(&b.key))
        }),
        Some("turns") => list.actors.sort_by(|a, b| {
            b.turns_total
                .cmp(&a.turns_total)
                .then_with(|| a.key.cmp(&b.key))
        }),
        Some("errors") => list.actors.sort_by(|a, b| {
            (b.errors_total + b.panics_total)
                .cmp(&(a.errors_total + a.panics_total))
                .then_with(|| a.key.cmp(&b.key))
        }),
        Some("latency") => list.actors.sort_by(|a, b| {
            b.last_turn_us
                .cmp(&a.last_turn_us)
                .then_with(|| a.key.cmp(&b.key))
        }),
        Some("stuck") => list.actors.sort_by(|a, b| {
            b.current_turn_elapsed_ms
                .cmp(&a.current_turn_elapsed_ms)
                .then_with(|| a.key.cmp(&b.key))
        }),
        _ => list.actors.sort_by(|a, b| a.key.cmp(&b.key)),
    }

    list.total = list.actors.len();
    if let Some(limit) = query.limit {
        list.actors.truncate(limit);
    }
    json_response(StatusCode::OK, &list)
}

async fn handle_actor_detail(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    match state.actors.actor_detail(&key) {
        Ok(detail) => json_response(StatusCode::OK, &detail),
        Err(err) => map_backend_error(err),
    }
}

async fn handle_patch_state(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    if let Err(resp) = check_mutations_allowed(&state, "state_patch", &key) {
        return resp;
    }
    let req: PatchStateRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    match state
        .actors
        .patch_state(&key, req.expected_revision, req.mode, req.state)
        .await
    {
        Ok(resp) => {
            state.audit.record(
                "state_patch",
                &key,
                Some(resp.revision),
                "ok",
                format!("mode={:?} rev={}", req.mode, resp.revision),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            let outcome = if matches!(err, BackendError::Conflict(_)) {
                "conflict"
            } else {
                "error"
            };
            state.audit.record(
                "state_patch",
                &key,
                req.expected_revision,
                outcome,
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_reset_state(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    if let Err(resp) = check_mutations_allowed(&state, "state_reset", &key) {
        return resp;
    }
    let req: ResetStateRequest = if body.is_empty() {
        ResetStateRequest::default()
    } else {
        match parse_json_body(&body) {
            Ok(req) => req,
            Err(resp) => return resp,
        }
    };
    match state.actors.reset_state(&key, req.expected_revision).await {
        Ok(resp) => {
            state.audit.record(
                "state_reset",
                &key,
                Some(resp.revision),
                "ok",
                format!("reset rev={}", resp.revision),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "state_reset",
                &key,
                req.expected_revision,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_inject_event(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    if let Err(resp) = check_mutations_allowed(&state, "inject", &key) {
        return resp;
    }
    let req: InjectEventRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let priority = match req.priority.as_deref() {
        Some("high") => Priority::High,
        _ => Priority::Normal,
    };
    match state.actors.inject_event(&key, req.event, priority).await {
        Ok(resp) => {
            state
                .audit
                .record("inject", &key, None, "ok", resp.outcome.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state
                .audit
                .record("inject", &key, None, "error", format!("{err:?}"));
            map_backend_error(err)
        }
    }
}

async fn handle_evict(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    if let Err(resp) = check_mutations_allowed(&state, "evict", &key) {
        return resp;
    }
    match state.actors.evict(&key).await {
        Ok(resp) => {
            state
                .audit
                .record("evict", &key, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => map_backend_error(err),
    }
}

async fn handle_unquarantine(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    if let Err(resp) = check_mutations_allowed(&state, "unquarantine", &key) {
        return resp;
    }
    match state.actors.unquarantine(&key) {
        Ok(resp) => {
            state
                .audit
                .record("unquarantine", &key, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => map_backend_error(err),
    }
}

async fn handle_cancel_wait(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    if let Err(resp) = check_mutations_allowed(&state, "cancel_wait", &key) {
        return resp;
    }
    match state.actors.cancel_wait(&key).await {
        Ok(resp) => {
            state
                .audit
                .record("cancel_wait", &key, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => map_backend_error(err),
    }
}

#[derive(Deserialize)]
struct TapQuery {
    #[serde(default)]
    ttl_secs: Option<u64>,
    #[serde(default)]
    max_events: Option<usize>,
}

async fn handle_actor_tap(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Query(query): Query<TapQuery>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let ttl = query
        .ttl_secs
        .map_or_else(|| Duration::from_secs(60), Duration::from_secs)
        .min(state.config.max_tap_ttl);
    let max_events = query
        .max_events
        .unwrap_or(256)
        .min(state.config.max_tap_events)
        .max(1);
    let limits = TapLimits {
        ttl,
        max_events,
        buffer: 64,
    };
    let rx = match state.actors.subscribe_tap(&key, limits) {
        Ok(rx) => rx,
        Err(err) => return map_backend_error(err),
    };
    Sse::new(TapSseStream { rx })
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response()
}

async fn handle_runtime_events(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let backlog = state.actors.recent_events();
    let rx = state.actors.subscribe_events();
    let (tx, out_rx) = mpsc::channel::<RuntimeEventWire>(128);
    tokio::spawn(async move {
        let mut last_seq = 0_u64;
        for ev in backlog {
            last_seq = ev.seq;
            if tx.send(ev).await.is_err() {
                return;
            }
        }
        let mut live = rx;
        loop {
            match live.recv().await {
                Ok(ev) => {
                    if ev.seq <= last_seq {
                        continue;
                    }
                    last_seq = ev.seq;
                    if tx.send(ev).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Sse::new(EventsSseStream { rx: out_rx })
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response()
}

#[derive(Deserialize)]
struct AuditQuery {
    #[serde(default)]
    limit: Option<usize>,
}

async fn handle_audit_log(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Query(query): Query<AuditQuery>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let entries = state.audit.snapshot(query.limit.unwrap_or(100));
    json_response(StatusCode::OK, &entries)
}

async fn handle_durable_diagnostics(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(durable) = &state.durable else {
        return error_response(
            StatusCode::NOT_FOUND,
            "durable_not_configured",
            "no DurableHost attached to this InspectHost",
        );
    };
    match durable.diagnostics().await {
        Ok(diag) => json_response(StatusCode::OK, &diag),
        Err(err) => map_backend_error(err),
    }
}

async fn handle_durable_reconcile(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(durable) = &state.durable else {
        return error_response(
            StatusCode::NOT_FOUND,
            "durable_not_configured",
            "no DurableHost attached to this InspectHost",
        );
    };
    let req: ReconcileEffectRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let target = format!("{}:{}:{}", req.address, req.seq, req.index);
    if let Err(resp) = check_mutations_allowed(&state, "durable_reconcile", &target) {
        return resp;
    }
    let id = DurableEffectId {
        address: req.address,
        seq: req.seq,
        index: req.index,
    };
    match durable.reconcile_unknown(id, req.action).await {
        Ok(resp) => {
            state.audit.record(
                "durable_reconcile",
                &target,
                None,
                "ok",
                resp.detail.clone(),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "durable_reconcile",
                &target,
                None,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_durable_retry_head(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(durable) = &state.durable else {
        return error_response(
            StatusCode::NOT_FOUND,
            "durable_not_configured",
            "no DurableHost attached to this InspectHost",
        );
    };
    let req: RetryHeadRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    if let Err(resp) = check_mutations_allowed(&state, "durable_retry_head", &req.address) {
        return resp;
    }
    match durable.retry_head(&req.address).await {
        Ok(resp) => {
            state.audit.record(
                "durable_retry_head",
                &req.address,
                None,
                "ok",
                resp.detail.clone(),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "durable_retry_head",
                &req.address,
                None,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_cluster_topology(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    let topo = cluster.topology().await;
    json_response(StatusCode::OK, &topo)
}

#[derive(Deserialize)]
struct ReproducerQuery {
    #[serde(default)]
    shard: Option<usize>,
}

async fn handle_cluster_reproducer(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Query(query): Query<ReproducerQuery>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    let topo = cluster.topology().await;
    let code = export_cluster_reproducer(&topo, query.shard);
    (
        StatusCode::OK,
        [(CONTENT_TYPE, "text/plain; charset=utf-8")],
        code,
    )
        .into_response()
}

async fn handle_cluster_compact(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    let req: CompactShardRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let target = format!("shard:{}", req.shard);
    if let Err(resp) = check_mutations_allowed(&state, "cluster_compact", &target) {
        return resp;
    }
    match cluster.compact_shard(req.shard, req.up_to_slot).await {
        Ok(resp) => {
            state
                .audit
                .record("cluster_compact", &target, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "cluster_compact",
                &target,
                None,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_cluster_drain(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    if let Err(resp) = check_mutations_allowed(&state, "cluster_drain", "local_node") {
        return resp;
    }
    match cluster.drain_node().await {
        Ok(resp) => {
            state.audit.record(
                "cluster_drain",
                "local_node",
                None,
                "ok",
                resp.detail.clone(),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "cluster_drain",
                "local_node",
                None,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_cluster_undrain(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    if let Err(resp) = check_mutations_allowed(&state, "cluster_undrain", "local_node") {
        return resp;
    }
    match cluster.undrain_node().await {
        Ok(resp) => {
            state.audit.record(
                "cluster_undrain",
                "local_node",
                None,
                "ok",
                resp.detail.clone(),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "cluster_undrain",
                "local_node",
                None,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_cluster_reconfigure(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    let req: ReconfigureVotersRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let target = format!("shard:{}", req.shard);
    if let Err(resp) = check_mutations_allowed(&state, "cluster_reconfigure", &target) {
        return resp;
    }
    match cluster.reconfigure_voters(req.shard, req.new_voters).await {
        Ok(resp) => {
            state.audit.record(
                "cluster_reconfigure",
                &target,
                None,
                "ok",
                resp.detail.clone(),
            );
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state.audit.record(
                "cluster_reconfigure",
                &target,
                None,
                "error",
                format!("{err:?}"),
            );
            map_backend_error(err)
        }
    }
}

async fn handle_cluster_sync(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(cluster) = &state.cluster else {
        return error_response(
            StatusCode::NOT_FOUND,
            "cluster_not_configured",
            "no ClusterNode attached to this InspectHost",
        );
    };
    let req: TriggerSyncRequest = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let target = format!("shard:{}", req.shard);
    if let Err(resp) = check_mutations_allowed(&state, "cluster_sync", &target) {
        return resp;
    }
    match cluster.trigger_sync(req.shard).await {
        Ok(resp) => {
            state
                .audit
                .record("cluster_sync", &target, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state
                .audit
                .record("cluster_sync", &target, None, "error", format!("{err:?}"));
            map_backend_error(err)
        }
    }
}

async fn handle_agents_snapshot(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(agent) = &state.agent else {
        return error_response(
            StatusCode::NOT_FOUND,
            "agents_not_configured",
            "no AgentInspectBackend attached to this InspectHost",
        );
    };
    let snap = agent.snapshot().await;
    json_response(StatusCode::OK, &snap)
}

async fn handle_agent_hitl(
    State(state): State<Arc<InspectState>>,
    Path(run_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(agent) = &state.agent else {
        return error_response(
            StatusCode::NOT_FOUND,
            "agents_not_configured",
            "no AgentInspectBackend attached to this InspectHost",
        );
    };
    let req: HitlDecisionRequestWire = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let action = if req.approve {
        "hitl_approve"
    } else {
        "hitl_reject"
    };
    let target = format!("{run_id}:{}", req.approval_id);
    if let Err(resp) = check_mutations_allowed(&state, action, &target) {
        return resp;
    }
    match agent.decide_hitl(&run_id, req).await {
        Ok(resp) => {
            state
                .audit
                .record(action, &target, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state
                .audit
                .record(action, &target, None, "error", err.clone());
            error_response(StatusCode::BAD_REQUEST, "hitl_error", &err)
        }
    }
}

async fn handle_agent_fork(
    State(state): State<Arc<InspectState>>,
    Path(run_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(agent) = &state.agent else {
        return error_response(
            StatusCode::NOT_FOUND,
            "agents_not_configured",
            "no AgentInspectBackend attached to this InspectHost",
        );
    };
    let req: AgentForkRequestWire = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let target = format!("{run_id}@{}", req.up_to_step);
    if let Err(resp) = check_mutations_allowed(&state, "agent_fork", &target) {
        return resp;
    }
    match agent.fork_run(&run_id, req).await {
        Ok(resp) => {
            state
                .audit
                .record("agent_fork", &target, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state
                .audit
                .record("agent_fork", &target, None, "error", err.clone());
            error_response(StatusCode::BAD_REQUEST, "fork_error", &err)
        }
    }
}

async fn handle_channels_snapshot(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(channels) = &state.channels else {
        return error_response(
            StatusCode::NOT_FOUND,
            "channels_not_configured",
            "no ChannelsInspectBackend attached to this InspectHost",
        );
    };
    let snap = channels.snapshot().await;
    json_response(StatusCode::OK, &snap)
}

#[derive(Deserialize)]
struct SupportRoleQuery {
    #[serde(default)]
    role: Option<String>,
}

async fn handle_support_case_snapshot(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    Path((org_id, case_id)): Path<(String, String)>,
    Query(query): Query<SupportRoleQuery>,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(support) = &state.support_delivery else {
        return error_response(
            StatusCode::NOT_FOUND,
            "support_delivery_not_configured",
            "no SupportDeliveryInspectBackend attached to this InspectHost",
        );
    };
    let role = query.role.as_deref().unwrap_or("client");
    match support.case_snapshot(&org_id, &case_id, role).await {
        Ok(snap) => json_response(StatusCode::OK, &snap),
        Err(err) => error_response(StatusCode::NOT_FOUND, "support_case_error", &err),
    }
}

async fn handle_support_metrics(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(support) = &state.support_delivery else {
        return error_response(
            StatusCode::NOT_FOUND,
            "support_delivery_not_configured",
            "no SupportDeliveryInspectBackend attached to this InspectHost",
        );
    };
    let metrics = support.metrics().await;
    json_response(StatusCode::OK, &metrics)
}

async fn handle_support_retry(
    State(state): State<Arc<InspectState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return resp;
    }
    let Some(support) = &state.support_delivery else {
        return error_response(
            StatusCode::NOT_FOUND,
            "support_delivery_not_configured",
            "no SupportDeliveryInspectBackend attached to this InspectHost",
        );
    };
    let req: CaseDeliveryRetryRequestWire = match parse_json_body(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let target = format!("{}:{}:{}", req.org_id, req.case_id, req.binding_id);
    if let Err(resp) = check_mutations_allowed(&state, "support_retry", &target) {
        return resp;
    }
    match support.retry_or_reconcile(req).await {
        Ok(resp) => {
            state
                .audit
                .record("support_retry", &target, None, "ok", resp.detail.clone());
            json_response(StatusCode::OK, &resp)
        }
        Err(err) => {
            state
                .audit
                .record("support_retry", &target, None, "error", err.clone());
            let status = if err.contains("unauthorized") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            };
            error_response(status, "support_retry_error", &err)
        }
    }
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency SSE streams
// ---------------------------------------------------------------------------

struct TapSseStream {
    rx: mpsc::Receiver<TapEventWire>,
}

impl Stream for TapSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(ev)) => {
                let data = serde_json::to_string(&ev).unwrap_or_else(|_| String::from("{}"));
                Poll::Ready(Some(Ok(Event::default().event("tap").data(data))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

struct EventsSseStream {
    rx: mpsc::Receiver<RuntimeEventWire>,
}

impl Stream for EventsSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(ev)) => {
                let data = serde_json::to_string(&ev).unwrap_or_else(|_| String::from("{}"));
                Poll::Ready(Some(Ok(Event::default().event("runtime").data(data))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}
