//! **AG-UI (Agent-User Interaction)** HTTP + Server-Sent Events (SSE) adapter for
//! [`DurableAgentRunner`], enabling any React, Next.js, or `CopilotKit` frontend to connect
//! directly to a durable Relega agent with live streamed deltas, tool-call traces, state
//! snapshots, and `@rev`-fenced HITL approval cards.
//!
//! Endpoints mounted by [`agui_router`]:
//! - `POST <base_path>` (default `"/agui"`): accepts [`AgUiRunInput`] and streams AG-UI
//!   `text/event-stream` frames (`RUN_STARTED`, `TEXT_MESSAGE_START/CONTENT/END`,
//!   `TOOL_CALL_START/ARGS/END/RESULT`, `STATE_SNAPSHOT`, `CUSTOM` HITL approval card,
//!   `RUN_FINISHED`, `RUN_ERROR`).
//! - `POST <base_path>/hitl`: accepts [`AgUiHitlDecisionInput`] and resumes a paused HITL
//!   approval run while streaming the continuation as AG-UI SSE events.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use bytes::Bytes;
use futures_util::stream::unfold;
use crate::{
    AgentError, AgentRunState, AgentTurnOutcome, ChannelStreamSink, ChatMessage,
    DurableAgentRunner, LlmProvider,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::DurableHost;
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq as _;
use tokio::sync::mpsc;

/// Configuration for [`agui_router`].
#[derive(Clone, Debug)]
pub struct AgUiConfig {
    /// Base HTTP path where the AG-UI POST SSE endpoint is mounted (default `"/agui"`).
    pub base_path: String,
    /// Optional static Bearer token verified in constant time (`401 Unauthorized` on mismatch).
    pub bearer_token: Option<SecretString>,
    /// Bounded SSE event channel capacity per request (default `128`).
    pub stream_buffer: usize,
}

impl Default for AgUiConfig {
    fn default() -> Self {
        Self {
            base_path: String::from("/agui"),
            bearer_token: None,
            stream_buffer: 128,
        }
    }
}

impl AgUiConfig {
    /// Override the base mount path (e.g. `"/api/agui"`).
    #[must_use]
    pub fn with_base_path(mut self, path: impl Into<String>) -> Self {
        let raw = path.into();
        self.base_path = if raw.starts_with('/') {
            raw
        } else {
            format!("/{raw}")
        };
        self
    }

    /// Require `Authorization: Bearer <token>` verified in constant time.
    #[must_use]
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(SecretString::from(token.into()));
        self
    }
}

/// One AG-UI conversation message supplied inside [`AgUiRunInput`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgUiMessage {
    /// Optional client message identifier.
    #[serde(default)]
    pub id: Option<String>,
    /// Role (`"user"`, `"assistant"`, `"system"`, `"tool"`).
    pub role: String,
    /// Textual message content (string or structured parts rendered to string).
    #[serde(default)]
    pub content: Value,
}

impl AgUiMessage {
    /// Extract plain UTF-8 text from `content`.
    #[must_use]
    pub fn text_content(&self) -> String {
        match &self.content {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }
}

/// Request payload sent by AG-UI / `CopilotKit` clients to `POST /agui`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgUiRunInput {
    /// Stable conversation thread identifier (mapped to Relega actor key).
    pub thread_id: String,
    /// Unique execution run identifier (mapped to durable `run_id`).
    pub run_id: String,
    /// Conversation messages; the latest `"user"` message triggers the turn.
    #[serde(default)]
    pub messages: Vec<AgUiMessage>,
    /// Optional frontend-synchronized state object.
    #[serde(default)]
    pub state: Option<Value>,
    /// Optional client-declared frontend tool specs.
    #[serde(default)]
    pub tools: Vec<Value>,
    /// Optional extra frontend context entries.
    #[serde(default)]
    pub context: Vec<Value>,
    /// Optional forwarded properties (e.g. `userId`).
    #[serde(default)]
    pub forwarded_props: Option<Value>,
}

/// Request payload sent to `POST /agui/hitl` to approve or reject a paused HITL card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgUiHitlDecisionInput {
    /// Conversation thread identifier.
    pub thread_id: String,
    /// Paused durable agent run identifier.
    pub run_id: String,
    /// Pending approval ticket identifier.
    pub approval_id: String,
    /// `true` to approve (optionally with `edited_args`), `false` to reject.
    pub approve: bool,
    /// Optional optimistic `@rev` fence.
    #[serde(default)]
    pub expected_rev: Option<u64>,
    /// Optional edited tool JSON arguments when `approve == true`.
    #[serde(default)]
    pub edited_args: Option<Value>,
    /// Optional human rejection note.
    #[serde(default)]
    pub note: Option<String>,
    /// Optional authenticated user ID (defaults to `thread_id`).
    #[serde(default)]
    pub user_id: Option<String>,
}

/// Canonical AG-UI Server-Sent Event frame emitted as `data: <json>\n\n`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AgUiEvent {
    /// Marks the beginning of an agent run.
    #[serde(rename_all = "camelCase")]
    RunStarted {
        /// Thread identifier.
        thread_id: String,
        /// Run identifier.
        run_id: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Marks the completion of an agent run.
    #[serde(rename_all = "camelCase")]
    RunFinished {
        /// Thread identifier.
        thread_id: String,
        /// Run identifier.
        run_id: String,
        /// Optional terminal structured result payload.
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Signals a fatal or guardrail-blocked run error.
    #[serde(rename_all = "camelCase")]
    RunError {
        /// Safe error message.
        message: String,
        /// Machine-readable error category code.
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Opens an assistant text message stream.
    #[serde(rename_all = "camelCase")]
    TextMessageStart {
        /// Message identifier.
        message_id: String,
        /// Role (`"assistant"`).
        role: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Delivers one incremental assistant text delta.
    #[serde(rename_all = "camelCase")]
    TextMessageContent {
        /// Message identifier matching `TextMessageStart`.
        message_id: String,
        /// Incremental UTF-8 text chunk.
        delta: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Closes an assistant text message stream.
    #[serde(rename_all = "camelCase")]
    TextMessageEnd {
        /// Message identifier matching `TextMessageStart`.
        message_id: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Announces a tool call initiated by the agent.
    #[serde(rename_all = "camelCase")]
    ToolCallStart {
        /// Tool call identifier.
        tool_call_id: String,
        /// Invoked tool name.
        tool_call_name: String,
        /// Parent assistant message identifier.
        #[serde(skip_serializing_if = "Option::is_none")]
        parent_message_id: Option<String>,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Streams JSON arguments for an active tool call.
    #[serde(rename_all = "camelCase")]
    ToolCallArgs {
        /// Tool call identifier.
        tool_call_id: String,
        /// Serialized JSON argument chunk.
        delta: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Marks completion of tool call argument transmission.
    #[serde(rename_all = "camelCase")]
    ToolCallEnd {
        /// Tool call identifier.
        tool_call_id: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Reports the result returned by an executed tool call.
    #[serde(rename_all = "camelCase")]
    ToolCallResult {
        /// Result message identifier.
        message_id: String,
        /// Tool call identifier.
        tool_call_id: String,
        /// Result payload text.
        content: String,
        /// Always `"tool"`.
        role: String,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Synchronizes full shared agent state to the frontend.
    #[serde(rename_all = "camelCase")]
    StateSnapshot {
        /// Arbitrary JSON snapshot object.
        snapshot: Value,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
    /// Emits a protocol extension event (used by Relega for HITL approval cards).
    #[serde(rename_all = "camelCase")]
    Custom {
        /// Extension event name (e.g. `"relega.hitl_approval_required"`).
        name: String,
        /// Extension JSON payload.
        value: Value,
        /// UTC epoch milliseconds.
        timestamp: u64,
    },
}

impl AgUiEvent {
    /// Encode as a single SSE frame (`data: <json>\n\n`).
    #[must_use]
    pub fn to_sse_bytes(&self) -> Bytes {
        let json = serde_json::to_string(self).unwrap_or_else(|_| String::from("{}"));
        Bytes::from(format!("data: {json}\n\n"))
    }
}

struct AgUiState<P, H> {
    runner: Arc<DurableAgentRunner<P, H>>,
    config: AgUiConfig,
}

/// Mount AG-UI HTTP + SSE routes (`POST <base_path>` and `POST <base_path>/hitl`) backed by a
/// [`DurableAgentRunner`].
pub fn agui_router<P, H>(runner: Arc<DurableAgentRunner<P, H>>, config: AgUiConfig) -> Router
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    let base = config.base_path.trim_end_matches('/').to_owned();
    let run_path = if base.is_empty() {
        String::from("/agui")
    } else {
        base
    };
    let hitl_path = format!("{run_path}/hitl");
    let state = Arc::new(AgUiState { runner, config });
    Router::new()
        .route(&run_path, post(handle_agui_run::<P, H>))
        .route(&hitl_path, post(handle_agui_hitl::<P, H>))
        .with_state(state)
}

#[expect(
    clippy::too_many_lines,
    reason = "handles Bearer auth, live SSE channel forwarding, DurableAgentRunner launch, and terminal AG-UI event flush"
)]
async fn handle_agui_run<P, H>(
    State(state): State<Arc<AgUiState<P, H>>>,
    headers: HeaderMap,
    Json(input): Json<AgUiRunInput>,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    if !verify_bearer(state.config.bearer_token.as_ref(), &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }

    let prompt = input
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(AgUiMessage::text_content)
        .unwrap_or_default();
    let user_id = input
        .forwarded_props
        .as_ref()
        .and_then(|v| v.get("userId").and_then(Value::as_str))
        .unwrap_or(&input.thread_id)
        .to_owned();
    let traceparent = headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    let (tx, rx) = mpsc::channel::<Bytes>(state.config.stream_buffer.max(16));
    let runner = Arc::clone(&state.runner);

    tokio::spawn(async move {
        let thread_id = input.thread_id.clone();
        let run_id = input.run_id.clone();
        let msg_id = format!("msg:{run_id}");

        let _ = tx
            .send(
                AgUiEvent::RunStarted {
                    thread_id: thread_id.clone(),
                    run_id: run_id.clone(),
                    timestamp: now_ms(),
                }
                .to_sse_bytes(),
            )
            .await;

        let (frame_tx, mut frame_rx) = mpsc::unbounded_channel();
        let sink = Arc::new(ChannelStreamSink::new(frame_tx));

        let peer = ChannelPeer::web(&thread_id, &user_id);
        let key = OmniKey::per_channel(&peer);

        let stream_tx = tx.clone();
        let stream_msg_id = msg_id.clone();
        let forward_task = tokio::spawn(async move {
            let mut started = false;
            let mut emitted_len = 0_usize;
            while let Some(frame) = frame_rx.recv().await {
                if frame.accumulated.len() > emitted_len {
                    let delta = frame.accumulated[emitted_len..].to_owned();
                    emitted_len = frame.accumulated.len();
                    if !started {
                        started = true;
                        let _ = stream_tx
                            .send(
                                AgUiEvent::TextMessageStart {
                                    message_id: stream_msg_id.clone(),
                                    role: String::from("assistant"),
                                    timestamp: now_ms(),
                                }
                                .to_sse_bytes(),
                            )
                            .await;
                    }
                    let _ = stream_tx
                        .send(
                            AgUiEvent::TextMessageContent {
                                message_id: stream_msg_id.clone(),
                                delta,
                                timestamp: now_ms(),
                            }
                            .to_sse_bytes(),
                        )
                        .await;
                }
            }
            started
        });

        let outcome_res = runner
            .start_or_resume_with_sink(
                run_id.clone(),
                &key,
                peer,
                prompt,
                traceparent,
                Some(sink),
            )
            .await;

        // `sink` was moved into `start_or_resume_with_sink`, so `frame_rx` closes automatically.
        let streamed_text_started = forward_task.await.unwrap_or(false);
        let run_state = runner.inspect_run(&run_id).await.ok().flatten();
        emit_terminal_agui_events(
            &tx,
            &thread_id,
            &run_id,
            &msg_id,
            streamed_text_started,
            outcome_res,
            run_state.as_ref(),
        )
        .await;
    });

    sse_response(rx)
}

async fn handle_agui_hitl<P, H>(
    State(state): State<Arc<AgUiState<P, H>>>,
    headers: HeaderMap,
    Json(input): Json<AgUiHitlDecisionInput>,
) -> Response
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    if !verify_bearer(state.config.bearer_token.as_ref(), &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }

    let (tx, rx) = mpsc::channel::<Bytes>(state.config.stream_buffer.max(16));
    let runner = Arc::clone(&state.runner);

    tokio::spawn(async move {
        let thread_id = input.thread_id.clone();
        let run_id = input.run_id.clone();
        let msg_id = format!("msg:{run_id}:resumed");

        let _ = tx
            .send(
                AgUiEvent::RunStarted {
                    thread_id: thread_id.clone(),
                    run_id: run_id.clone(),
                    timestamp: now_ms(),
                }
                .to_sse_bytes(),
            )
            .await;

        let (frame_tx, mut frame_rx) = mpsc::unbounded_channel();
        let sink = Arc::new(ChannelStreamSink::new(frame_tx));

        let user_id = input
            .user_id
            .clone()
            .unwrap_or_else(|| input.thread_id.clone());
        let peer = ChannelPeer::web(&thread_id, &user_id);

        let stream_tx = tx.clone();
        let stream_msg_id = msg_id.clone();
        let forward_task = tokio::spawn(async move {
            let mut started = false;
            let mut emitted_len = 0_usize;
            while let Some(frame) = frame_rx.recv().await {
                if frame.accumulated.len() > emitted_len {
                    let delta = frame.accumulated[emitted_len..].to_owned();
                    emitted_len = frame.accumulated.len();
                    if !started {
                        started = true;
                        let _ = stream_tx
                            .send(
                                AgUiEvent::TextMessageStart {
                                    message_id: stream_msg_id.clone(),
                                    role: String::from("assistant"),
                                    timestamp: now_ms(),
                                }
                                .to_sse_bytes(),
                            )
                            .await;
                    }
                    let _ = stream_tx
                        .send(
                            AgUiEvent::TextMessageContent {
                                message_id: stream_msg_id.clone(),
                                delta,
                                timestamp: now_ms(),
                            }
                            .to_sse_bytes(),
                        )
                        .await;
                }
            }
            started
        });

        let outcome_res = runner
            .decide_approval_with_sink(
                &run_id,
                &input.approval_id,
                input.expected_rev,
                &peer,
                None,
                &[],
                input.approve,
                input.edited_args,
                input.note,
                Some(sink),
            )
            .await
            .map(|(_ticket, outcome)| outcome);

        let streamed_text_started = forward_task.await.unwrap_or(false);
        let run_state = runner.inspect_run(&run_id).await.ok().flatten();
        emit_terminal_agui_events(
            &tx,
            &thread_id,
            &run_id,
            &msg_id,
            streamed_text_started,
            outcome_res,
            run_state.as_ref(),
        )
        .await;
    });

    sse_response(rx)
}

#[expect(
    clippy::too_many_lines,
    reason = "maps every DurableAgentRunner outcome and tool history into standard AG-UI SSE events"
)]
async fn emit_terminal_agui_events(
    tx: &mpsc::Sender<Bytes>,
    thread_id: &str,
    run_id: &str,
    msg_id: &str,
    mut text_started: bool,
    outcome_res: Result<AgentTurnOutcome, AgentError>,
    run_state: Option<&AgentRunState>,
) {
    // Emit tool call trace events captured in durable memory so frontends render tool pills.
    if let Some(st) = run_state {
        for msg in &st.memory.messages {
            match msg {
                ChatMessage::Assistant { tool_calls, .. } => {
                    for call in tool_calls {
                        let _ = tx
                            .send(
                                AgUiEvent::ToolCallStart {
                                    tool_call_id: call.id.clone(),
                                    tool_call_name: call.name.clone(),
                                    parent_message_id: Some(msg_id.to_owned()),
                                    timestamp: now_ms(),
                                }
                                .to_sse_bytes(),
                            )
                            .await;
                        let _ = tx
                            .send(
                                AgUiEvent::ToolCallArgs {
                                    tool_call_id: call.id.clone(),
                                    delta: call.arguments.to_string(),
                                    timestamp: now_ms(),
                                }
                                .to_sse_bytes(),
                            )
                            .await;
                        let _ = tx
                            .send(
                                AgUiEvent::ToolCallEnd {
                                    tool_call_id: call.id.clone(),
                                    timestamp: now_ms(),
                                }
                                .to_sse_bytes(),
                            )
                            .await;
                    }
                }
                ChatMessage::Tool {
                    call_id, content, ..
                } => {
                    let _ = tx
                        .send(
                            AgUiEvent::ToolCallResult {
                                message_id: format!("toolres:{call_id}"),
                                tool_call_id: call_id.clone(),
                                content: content.clone(),
                                role: String::from("tool"),
                                timestamp: now_ms(),
                            }
                            .to_sse_bytes(),
                        )
                        .await;
                }
                ChatMessage::System { .. } | ChatMessage::User { .. } => {}
            }
        }
    }

    match outcome_res {
        Ok(AgentTurnOutcome::Completed { answer, usage, .. }) => {
            if !text_started && !answer.is_empty() {
                text_started = true;
                let _ = tx
                    .send(
                        AgUiEvent::TextMessageStart {
                            message_id: msg_id.to_owned(),
                            role: String::from("assistant"),
                            timestamp: now_ms(),
                        }
                        .to_sse_bytes(),
                    )
                    .await;
                let _ = tx
                    .send(
                        AgUiEvent::TextMessageContent {
                            message_id: msg_id.to_owned(),
                            delta: answer.clone(),
                            timestamp: now_ms(),
                        }
                        .to_sse_bytes(),
                    )
                    .await;
            }
            if text_started {
                let _ = tx
                    .send(
                        AgUiEvent::TextMessageEnd {
                            message_id: msg_id.to_owned(),
                            timestamp: now_ms(),
                        }
                        .to_sse_bytes(),
                    )
                    .await;
            }
            if let Some(st) = run_state {
                let _ = tx
                    .send(
                        AgUiEvent::StateSnapshot {
                            snapshot: json!({
                                "runId": st.run_id,
                                "agentId": st.agent_id,
                                "model": st.model,
                                "status": st.status,
                                "steps": st.usage.steps,
                                "inputTokens": st.usage.input_tokens,
                                "outputTokens": st.usage.output_tokens,
                            }),
                            timestamp: now_ms(),
                        }
                        .to_sse_bytes(),
                    )
                    .await;
            }
            let _ = tx
                .send(
                    AgUiEvent::RunFinished {
                        thread_id: thread_id.to_owned(),
                        run_id: run_id.to_owned(),
                        result: Some(json!({
                            "answer": answer,
                            "steps": usage.steps,
                            "inputTokens": usage.input_tokens,
                            "outputTokens": usage.output_tokens,
                        })),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
        }
        Ok(AgentTurnOutcome::AwaitingApproval { approval, card, .. }) => {
            if text_started {
                let _ = tx
                    .send(
                        AgUiEvent::TextMessageEnd {
                            message_id: msg_id.to_owned(),
                            timestamp: now_ms(),
                        }
                        .to_sse_bytes(),
                    )
                    .await;
            }
            let _ = tx
                .send(
                    AgUiEvent::Custom {
                        name: String::from("relega.hitl_approval_required"),
                        value: json!({
                            "approvalId": approval.approval_id,
                            "runId": approval.run_id,
                            "toolName": approval.tool_name,
                            "toolDescription": approval.tool_description,
                            "revision": approval.revision,
                            "args": approval.effective_args,
                            "allowArgEdit": approval.allow_arg_edit,
                            "card": card,
                        }),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
            let _ = tx
                .send(
                    AgUiEvent::RunFinished {
                        thread_id: thread_id.to_owned(),
                        run_id: run_id.to_owned(),
                        result: Some(json!({
                            "status": "awaiting_approval",
                            "approvalId": approval.approval_id,
                        })),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
        }
        Ok(AgentTurnOutcome::GuardrailBlocked {
            stage,
            category,
            reason,
            ..
        }) => {
            let _ = tx
                .send(
                    AgUiEvent::RunError {
                        message: format!("guardrail blocked ({stage:?}/{category}): {reason}"),
                        code: Some(String::from("GUARDRAIL_BLOCKED")),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
        }
        Ok(AgentTurnOutcome::BudgetExceeded { violation, .. }) => {
            let _ = tx
                .send(
                    AgUiEvent::RunError {
                        message: violation.to_string(),
                        code: Some(String::from("BUDGET_EXCEEDED")),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
        }
        Ok(AgentTurnOutcome::BlockedByUnknown { step_id, .. }) => {
            let _ = tx
                .send(
                    AgUiEvent::RunError {
                        message: format!("blocked by unknown non-idempotent step `{step_id}`"),
                        code: Some(String::from("BLOCKED_BY_UNKNOWN")),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
        }
        Err(err) => {
            let _ = tx
                .send(
                    AgUiEvent::RunError {
                        message: err.to_string(),
                        code: Some(String::from("AGENT_ERROR")),
                        timestamp: now_ms(),
                    }
                    .to_sse_bytes(),
                )
                .await;
        }
    }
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
