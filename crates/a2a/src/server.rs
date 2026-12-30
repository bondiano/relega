//! Axum 0.8 A2A protocol server exposing any [`DurableAgentRunner`] at:
//! - `GET /.well-known/agent.json`: public [`AgentCard`] discovery document
//! - `POST <rpc_path>` (default `"/a2a"`): JSON-RPC 2.0 dispatcher supporting
//!   `tasks/send`, `tasks/sendSubscribe` (live SSE streaming), `tasks/get`, and `tasks/cancel`.
//!
//! Every A2A `task_id` maps deterministically to durable run ID `a2a:<task_id>` and actor key
//! `OmniKey::PerChannel { channel: ChannelId::WEB, scope: "a2a:<task_id>" }`, so task state,
//! artifacts, and crash recovery inherit Relega's full `DurableHost` guarantees.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use bytes::Bytes;
use futures_util::stream::unfold;
use relega_agent::{
    AgentRunState, AgentRunStatus, AgentTurnOutcome, ChannelStreamSink, ChatMessage,
    DurableAgentRunner, LlmProvider,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::DurableHost;
use secrecy::{ExposeSecret as _, SecretString};
use serde::Serialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq as _;
use tokio::sync::mpsc;
use tracing::info;

use crate::types::{
    A2aMessage, A2aPart, AgentCard, Artifact, JsonRpcRequest, JsonRpcResponse, Task,
    TaskArtifactUpdateEvent, TaskCancelParams, TaskQueryParams, TaskSendParams, TaskState,
    TaskStatus, TaskStatusUpdateEvent,
};

/// Well-known public HTTP path for A2A Agent Card discovery.
pub const WELL_KNOWN_AGENT_CARD: &str = "/.well-known/agent.json";

const ERR_INVALID_PARAMS: i64 = -32602;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_TASK_NOT_FOUND: i64 = -32001;
const ERR_INTERNAL: i64 = -32603;

/// Configuration for [`A2aServer`].
#[derive(Clone, Debug)]
pub struct A2aServerConfig {
    /// JSON-RPC HTTP endpoint path (default `"/a2a"`).
    pub rpc_path: String,
    /// Optional constant-time Bearer token protecting `POST <rpc_path>`.
    pub bearer_token: Option<SecretString>,
    /// Bounded SSE stream buffer capacity for `tasks/sendSubscribe` (default `128`).
    pub stream_buffer: usize,
}

impl Default for A2aServerConfig {
    fn default() -> Self {
        Self {
            rpc_path: String::from("/a2a"),
            bearer_token: None,
            stream_buffer: 128,
        }
    }
}

impl A2aServerConfig {
    /// Override the JSON-RPC mount path (e.g. `"/rpc"`).
    #[must_use]
    pub fn with_rpc_path(mut self, path: impl Into<String>) -> Self {
        let raw = path.into();
        self.rpc_path = if raw.starts_with('/') {
            raw
        } else {
            format!("/{raw}")
        };
        self
    }

    /// Require `Authorization: Bearer <token>` verified in constant time on JSON-RPC requests.
    #[must_use]
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(SecretString::from(token.into()));
        self
    }
}

struct A2aState<P, H> {
    runner: Arc<DurableAgentRunner<P, H>>,
    card: AgentCard,
    config: A2aServerConfig,
    canceled_tasks: RwLock<BTreeSet<String>>,
}

/// Durable A2A protocol server publishing a Relega [`DurableAgentRunner`] to the A2A network.
pub struct A2aServer<P, H> {
    state: Arc<A2aState<P, H>>,
}

impl<P, H> Clone for A2aServer<P, H> {
    fn clone(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
        }
    }
}

impl<P, H> A2aServer<P, H>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    /// Create a new [`A2aServer`] exposing `runner` under `card`.
    #[must_use]
    pub fn new(
        runner: Arc<DurableAgentRunner<P, H>>,
        card: AgentCard,
        config: A2aServerConfig,
    ) -> Self {
        Self {
            state: Arc::new(A2aState {
                runner,
                card,
                config,
                canceled_tasks: RwLock::new(BTreeSet::new()),
            }),
        }
    }

    /// Build an Axum [`Router`] serving `GET /.well-known/agent.json` and `POST <rpc_path>`.
    pub fn axum_router(&self) -> Router {
        let rpc_path = self.state.config.rpc_path.clone();
        Router::new()
            .route(WELL_KNOWN_AGENT_CARD, get(handle_agent_card::<P, H>))
            .route(&rpc_path, post(handle_rpc::<P, H>))
            .with_state(Arc::clone(&self.state))
    }
}

async fn handle_agent_card<P, H>(State(state): State<Arc<A2aState<P, H>>>) -> Json<AgentCard> {
    Json(state.card.clone())
}

async fn handle_rpc<P, H>(
    State(state): State<Arc<A2aState<P, H>>>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    if !verify_bearer(state.config.bearer_token.as_ref(), &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(JsonRpcResponse::err(
                req.id,
                -32000,
                "unauthorized A2A request",
            )),
        )
            .into_response();
    }

    let traceparent = headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    match req.method.as_str() {
        "tasks/send" => handle_tasks_send(&state, req.id, req.params, traceparent).await,
        "tasks/sendSubscribe" => {
            handle_tasks_send_subscribe(state, req.id, req.params, traceparent)
        }
        "tasks/get" => handle_tasks_get(&state, req.id, req.params).await,
        "tasks/cancel" => handle_tasks_cancel(&state, req.id, req.params).await,
        other => Json(JsonRpcResponse::err(
            req.id,
            ERR_METHOD_NOT_FOUND,
            format!("unknown A2A JSON-RPC method `{other}`"),
        ))
        .into_response(),
    }
}

fn task_run_id(task_id: &str) -> String {
    format!("a2a:{task_id}")
}

fn task_actor_peer(task_id: &str, session_id: Option<&str>) -> (OmniKey, ChannelPeer) {
    let scope = session_id.unwrap_or(task_id);
    let peer = ChannelPeer::web(format!("a2a:{scope}"), format!("a2a-client:{task_id}"));
    let key = OmniKey::per_channel(&peer);
    (key, peer)
}

async fn handle_tasks_send<P, H>(
    state: &Arc<A2aState<P, H>>,
    rpc_id: Value,
    params_val: Value,
    traceparent: Option<String>,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    let params: TaskSendParams = match serde_json::from_value(params_val) {
        Ok(p) => p,
        Err(err) => {
            return Json(JsonRpcResponse::err(
                rpc_id,
                ERR_INVALID_PARAMS,
                format!("invalid tasks/send params: {err}"),
            ))
            .into_response();
        }
    };
    let run_id = task_run_id(&params.id);
    let (key, peer) = task_actor_peer(&params.id, params.session_id.as_deref());
    let prompt = params.message.render_text();
    info!(task_id = %params.id, run_id = %run_id, "A2A tasks/send");

    match state
        .runner
        .start_or_resume(run_id.clone(), &key, peer, prompt, traceparent)
        .await
    {
        Ok(outcome) => {
            let run_state = state.runner.inspect_run(&run_id).await.ok().flatten();
            let task = build_task_from_outcome(
                &params.id,
                params.session_id,
                &outcome,
                run_state.as_ref(),
            );
            let result = serde_json::to_value(task).unwrap_or(Value::Null);
            Json(JsonRpcResponse::ok(rpc_id, result)).into_response()
        }
        Err(err) => {
            Json(JsonRpcResponse::err(rpc_id, ERR_INTERNAL, err.to_string())).into_response()
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "streams live SSE status transitions and coalesced artifact chunks for tasks/sendSubscribe"
)]
fn handle_tasks_send_subscribe<P, H>(
    state: Arc<A2aState<P, H>>,
    rpc_id: Value,
    params_val: Value,
    traceparent: Option<String>,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    let params: TaskSendParams = match serde_json::from_value(params_val) {
        Ok(p) => p,
        Err(err) => {
            return Json(JsonRpcResponse::err(
                rpc_id,
                ERR_INVALID_PARAMS,
                format!("invalid tasks/sendSubscribe params: {err}"),
            ))
            .into_response();
        }
    };

    let (tx, rx) = mpsc::channel::<Bytes>(state.config.stream_buffer.max(16));

    tokio::spawn(async move {
        let task_id = params.id.clone();
        let run_id = task_run_id(&task_id);
        let (key, peer) = task_actor_peer(&task_id, params.session_id.as_deref());
        let prompt = params.message.render_text();

        // 1. Emit initial `working` status event
        let working_ev = TaskStatusUpdateEvent {
            id: task_id.clone(),
            status: TaskStatus {
                state: TaskState::Working,
                message: None,
                timestamp_ms: Some(now_ms()),
            },
            is_final: false,
            metadata: None,
        };
        let _ = tx.send(sse_rpc_frame(&rpc_id, &working_ev)).await;

        let (frame_tx, mut frame_rx) = mpsc::unbounded_channel();
        let sink = Arc::new(ChannelStreamSink::new(frame_tx));

        let stream_tx = tx.clone();
        let stream_rpc_id = rpc_id.clone();
        let stream_task_id = task_id.clone();
        let forward_task = tokio::spawn(async move {
            let mut emitted_len = 0_usize;
            let mut chunk_idx = 0_u32;
            while let Some(frame) = frame_rx.recv().await {
                if frame.accumulated.len() > emitted_len {
                    let delta = frame.accumulated[emitted_len..].to_owned();
                    emitted_len = frame.accumulated.len();
                    let ev = TaskArtifactUpdateEvent {
                        id: stream_task_id.clone(),
                        artifact: Artifact {
                            name: Some(String::from("answer")),
                            description: None,
                            parts: vec![A2aPart::text(delta)],
                            index: 0,
                            append: Some(chunk_idx > 0),
                            last_chunk: Some(frame.is_final),
                        },
                    };
                    chunk_idx = chunk_idx.saturating_add(1);
                    let _ = stream_tx.send(sse_rpc_frame(&stream_rpc_id, &ev)).await;
                }
            }
            chunk_idx > 0
        });

        let outcome_res = state
            .runner
            .start_or_resume_with_sink(run_id, &key, peer, prompt, traceparent, Some(sink))
            .await;
        let streamed_any = forward_task.await.unwrap_or(false);

        match outcome_res {
            Ok(AgentTurnOutcome::Completed { answer, .. }) => {
                if !streamed_any && !answer.is_empty() {
                    let artifact_ev = TaskArtifactUpdateEvent {
                        id: task_id.clone(),
                        artifact: Artifact {
                            name: Some(String::from("answer")),
                            description: None,
                            parts: vec![A2aPart::text(answer.clone())],
                            index: 0,
                            append: Some(false),
                            last_chunk: Some(true),
                        },
                    };
                    let _ = tx.send(sse_rpc_frame(&rpc_id, &artifact_ev)).await;
                }
                let done_ev = TaskStatusUpdateEvent {
                    id: task_id,
                    status: TaskStatus {
                        state: TaskState::Completed,
                        message: Some(A2aMessage::agent_text(answer)),
                        timestamp_ms: Some(now_ms()),
                    },
                    is_final: true,
                    metadata: None,
                };
                let _ = tx.send(sse_rpc_frame(&rpc_id, &done_ev)).await;
            }
            Ok(AgentTurnOutcome::AwaitingApproval { approval, .. }) => {
                let pause_ev = TaskStatusUpdateEvent {
                    id: task_id,
                    status: TaskStatus {
                        state: TaskState::InputRequired,
                        message: Some(A2aMessage::agent_text(format!(
                            "HITL approval required for tool `{}`",
                            approval.tool_name
                        ))),
                        timestamp_ms: Some(now_ms()),
                    },
                    is_final: true,
                    metadata: Some(json!({
                        "approvalId": approval.approval_id,
                        "toolName": approval.tool_name,
                        "revision": approval.revision,
                    })),
                };
                let _ = tx.send(sse_rpc_frame(&rpc_id, &pause_ev)).await;
            }
            Ok(other) => {
                let fail_ev = TaskStatusUpdateEvent {
                    id: task_id,
                    status: TaskStatus {
                        state: TaskState::Failed,
                        message: Some(A2aMessage::agent_text(format!("{other:?}"))),
                        timestamp_ms: Some(now_ms()),
                    },
                    is_final: true,
                    metadata: None,
                };
                let _ = tx.send(sse_rpc_frame(&rpc_id, &fail_ev)).await;
            }
            Err(err) => {
                let fail_ev = TaskStatusUpdateEvent {
                    id: task_id,
                    status: TaskStatus {
                        state: TaskState::Failed,
                        message: Some(A2aMessage::agent_text(err.to_string())),
                        timestamp_ms: Some(now_ms()),
                    },
                    is_final: true,
                    metadata: None,
                };
                let _ = tx.send(sse_rpc_frame(&rpc_id, &fail_ev)).await;
            }
        }
    });

    sse_response(rx)
}

async fn handle_tasks_get<P, H>(
    state: &Arc<A2aState<P, H>>,
    rpc_id: Value,
    params_val: Value,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    let params: TaskQueryParams = match serde_json::from_value(params_val) {
        Ok(p) => p,
        Err(err) => {
            return Json(JsonRpcResponse::err(
                rpc_id,
                ERR_INVALID_PARAMS,
                format!("invalid tasks/get params: {err}"),
            ))
            .into_response();
        }
    };
    let run_id = task_run_id(&params.id);
    let canceled = state
        .canceled_tasks
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&params.id);

    match state.runner.inspect_run(&run_id).await {
        Ok(Some(run_state)) => {
            let mut task = build_task_from_state(&params.id, &run_state, canceled);
            if let Some(limit) = params.history_length
                && task.history.len() > limit
            {
                let start = task.history.len() - limit;
                task.history.drain(..start);
            }
            let result = serde_json::to_value(task).unwrap_or(Value::Null);
            Json(JsonRpcResponse::ok(rpc_id, result)).into_response()
        }
        Ok(None) => Json(JsonRpcResponse::err(
            rpc_id,
            ERR_TASK_NOT_FOUND,
            format!("task `{}` not found", params.id),
        ))
        .into_response(),
        Err(err) => {
            Json(JsonRpcResponse::err(rpc_id, ERR_INTERNAL, err.to_string())).into_response()
        }
    }
}

async fn handle_tasks_cancel<P, H>(
    state: &Arc<A2aState<P, H>>,
    rpc_id: Value,
    params_val: Value,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    let params: TaskCancelParams = match serde_json::from_value(params_val) {
        Ok(p) => p,
        Err(err) => {
            return Json(JsonRpcResponse::err(
                rpc_id,
                ERR_INVALID_PARAMS,
                format!("invalid tasks/cancel params: {err}"),
            ))
            .into_response();
        }
    };
    let run_id = task_run_id(&params.id);
    match state.runner.inspect_run(&run_id).await {
        Ok(Some(run_state)) => {
            state
                .canceled_tasks
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(params.id.clone());
            let task = build_task_from_state(&params.id, &run_state, true);
            let result = serde_json::to_value(task).unwrap_or(Value::Null);
            Json(JsonRpcResponse::ok(rpc_id, result)).into_response()
        }
        Ok(None) => Json(JsonRpcResponse::err(
            rpc_id,
            ERR_TASK_NOT_FOUND,
            format!("task `{}` not found", params.id),
        ))
        .into_response(),
        Err(err) => {
            Json(JsonRpcResponse::err(rpc_id, ERR_INTERNAL, err.to_string())).into_response()
        }
    }
}

fn build_task_from_outcome(
    task_id: &str,
    session_id: Option<String>,
    outcome: &AgentTurnOutcome,
    run_state: Option<&AgentRunState>,
) -> Task {
    let history = run_state.map(extract_history).unwrap_or_default();
    match outcome {
        AgentTurnOutcome::Completed { answer, .. } => Task {
            id: task_id.to_owned(),
            session_id,
            status: TaskStatus {
                state: TaskState::Completed,
                message: Some(A2aMessage::agent_text(answer.clone())),
                timestamp_ms: Some(now_ms()),
            },
            artifacts: vec![Artifact {
                name: Some(String::from("answer")),
                description: None,
                parts: vec![A2aPart::text(answer.clone())],
                index: 0,
                append: Some(false),
                last_chunk: Some(true),
            }],
            history,
            metadata: None,
        },
        AgentTurnOutcome::AwaitingApproval { approval, .. } => Task {
            id: task_id.to_owned(),
            session_id,
            status: TaskStatus {
                state: TaskState::InputRequired,
                message: Some(A2aMessage::agent_text(format!(
                    "Approval required for tool `{}`",
                    approval.tool_name
                ))),
                timestamp_ms: Some(now_ms()),
            },
            artifacts: Vec::new(),
            history,
            metadata: Some(json!({
                "approvalId": approval.approval_id,
                "toolName": approval.tool_name,
                "revision": approval.revision,
            })),
        },
        AgentTurnOutcome::GuardrailBlocked {
            category, reason, ..
        } => Task {
            id: task_id.to_owned(),
            session_id,
            status: TaskStatus {
                state: TaskState::Failed,
                message: Some(A2aMessage::agent_text(format!(
                    "Blocked by guardrail ({category}): {reason}"
                ))),
                timestamp_ms: Some(now_ms()),
            },
            artifacts: Vec::new(),
            history,
            metadata: None,
        },
        AgentTurnOutcome::BudgetExceeded { violation, .. } => Task {
            id: task_id.to_owned(),
            session_id,
            status: TaskStatus {
                state: TaskState::Failed,
                message: Some(A2aMessage::agent_text(violation.to_string())),
                timestamp_ms: Some(now_ms()),
            },
            artifacts: Vec::new(),
            history,
            metadata: None,
        },
        AgentTurnOutcome::BlockedByUnknown { step_id, .. } => Task {
            id: task_id.to_owned(),
            session_id,
            status: TaskStatus {
                state: TaskState::Failed,
                message: Some(A2aMessage::agent_text(format!(
                    "Blocked by unknown non-idempotent step `{step_id}`"
                ))),
                timestamp_ms: Some(now_ms()),
            },
            artifacts: Vec::new(),
            history,
            metadata: None,
        },
    }
}

fn build_task_from_state(task_id: &str, state: &AgentRunState, canceled: bool) -> Task {
    let task_state = if canceled {
        TaskState::Canceled
    } else {
        match state.status {
            AgentRunStatus::Running => TaskState::Working,
            AgentRunStatus::AwaitingApproval => TaskState::InputRequired,
            AgentRunStatus::Completed => TaskState::Completed,
            AgentRunStatus::BlockedByUnknown
            | AgentRunStatus::BudgetExceeded
            | AgentRunStatus::GuardrailBlocked
            | AgentRunStatus::Failed => TaskState::Failed,
        }
    };
    let artifacts = state
        .final_answer
        .as_ref()
        .map(|ans| {
            vec![Artifact {
                name: Some(String::from("answer")),
                description: None,
                parts: vec![A2aPart::text(ans.clone())],
                index: 0,
                append: Some(false),
                last_chunk: Some(true),
            }]
        })
        .unwrap_or_default();
    let msg = state
        .final_answer
        .as_ref()
        .or(state.last_error.as_ref())
        .map(A2aMessage::agent_text);
    Task {
        id: task_id.to_owned(),
        session_id: None,
        status: TaskStatus {
            state: task_state,
            message: msg,
            timestamp_ms: Some(now_ms()),
        },
        artifacts,
        history: extract_history(state),
        metadata: None,
    }
}

fn extract_history(state: &AgentRunState) -> Vec<A2aMessage> {
    let mut out = Vec::new();
    for msg in &state.memory.messages {
        if matches!(msg, ChatMessage::User { .. }) {
            out.push(A2aMessage::user_text(msg.text_content()));
        } else if let ChatMessage::Assistant {
            content: Some(text),
            ..
        } = msg
        {
            out.push(A2aMessage::agent_text(text.clone()));
        }
    }
    out
}

fn sse_rpc_frame<T: Serialize>(rpc_id: &Value, payload: &T) -> Bytes {
    let resp = JsonRpcResponse::ok(
        rpc_id.clone(),
        serde_json::to_value(payload).unwrap_or(Value::Null),
    );
    let json = serde_json::to_string(&resp).unwrap_or_else(|_| String::from("{}"));
    Bytes::from(format!("data: {json}\n\n"))
}

fn sse_response(rx: mpsc::Receiver<Bytes>) -> Response {
    let stream = unfold(rx, |mut receiver| async move {
        receiver
            .recv()
            .await
            .map(|bytes| (Ok::<Bytes, Infallible>(bytes), receiver))
    });
    let mut resp = Response::new(Body::from_stream(stream));
    let headers = resp.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp
}

fn verify_bearer(expected: Option<&SecretString>, headers: &HeaderMap) -> bool {
    let Some(secret) = expected else {
        return true;
    };
    let Some(raw) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(tok) = raw
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| raw.trim().strip_prefix("bearer "))
    else {
        return false;
    };
    let a = secret.expose_secret().as_bytes();
    let b = tok.trim().as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
