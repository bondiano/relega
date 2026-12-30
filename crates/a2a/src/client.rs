//! A2A protocol HTTP/JSON-RPC/SSE client ([`A2aClient`]) and [`A2aRemoteAgentTool`] adapter
//! allowing any Relega [`relega_agent::DurableAgentRunner`] to invoke external A2A agents
//! as typed tools with deterministic step-scoped task IDs and optional fail-closed HITL.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use relega_agent::{
    AgentTool, SseParser, ToolApprovalPolicy, ToolContext, ToolError, ToolFuture, ToolOutput,
    ToolSchema,
};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::{Value, json};

use crate::A2aError;
use crate::types::{
    A2aMessage, A2aStreamEvent, AgentCard, Artifact, JsonRpcRequest, JsonRpcResponse, Task,
    TaskCancelParams, TaskQueryParams, TaskSendParams, TaskState, TaskStatus,
};

/// Async HTTP/JSON-RPC/SSE client for discovering and calling remote A2A agents.
#[derive(Clone)]
pub struct A2aClient {
    http: reqwest::Client,
    bearer_token: Option<SecretString>,
    next_rpc_id: Arc<AtomicU64>,
}

impl Default for A2aClient {
    fn default() -> Self {
        Self::new()
    }
}

impl A2aClient {
    /// Create a default [`A2aClient`] with a 60s request timeout.
    #[must_use]
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            bearer_token: None,
            next_rpc_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Attach a static Bearer token sent as `Authorization: Bearer <token>`.
    #[must_use]
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(SecretString::from(token.into()));
        self
    }

    /// Discover a remote agent's [`AgentCard`] at `GET <base_url>/.well-known/agent.json`.
    pub async fn discover_agent_card(&self, base_url: &str) -> Result<AgentCard, A2aError> {
        let url = format!(
            "{}/.well-known/agent.json",
            base_url.trim_end_matches('/')
        );
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|err| A2aError::Transport(err.to_string()))?;
        let status = resp.status();
        let body = resp
            .bytes()
            .await
            .map_err(|err| A2aError::Transport(err.to_string()))?;
        if !status.is_success() {
            return Err(A2aError::Http {
                status: status.as_u16(),
                message: String::from_utf8_lossy(&body).into_owned(),
            });
        }
        serde_json::from_slice(&body).map_err(A2aError::Json)
    }

    /// Invoke JSON-RPC `tasks/send` on `endpoint_url` and return the resulting [`Task`].
    pub async fn send_task(
        &self,
        endpoint_url: &str,
        params: TaskSendParams,
    ) -> Result<Task, A2aError> {
        let val = self
            .rpc_call(endpoint_url, "tasks/send", serde_json::to_value(params)?)
            .await?;
        serde_json::from_value(val).map_err(A2aError::Json)
    }

    /// Invoke JSON-RPC `tasks/sendSubscribe` (SSE streaming) on `endpoint_url`, forwarding each
    /// [`A2aStreamEvent`] to `on_event` live and assembling the final [`Task`].
    #[expect(
        clippy::too_many_lines,
        reason = "streams incremental SSE chunks, decodes JSON-RPC frames, invokes callback, and assembles final Task"
    )]
    pub async fn send_task_subscribe<F>(
        &self,
        endpoint_url: &str,
        params: TaskSendParams,
        mut on_event: F,
    ) -> Result<Task, A2aError>
    where
        F: FnMut(&A2aStreamEvent),
    {
        let task_id = params.id.clone();
        let session_id = params.session_id.clone();
        let rpc_id = self.next_rpc_id.fetch_add(1, Ordering::Relaxed);
        let req_body = JsonRpcRequest {
            jsonrpc: String::from("2.0"),
            id: Value::Number(rpc_id.into()),
            method: String::from("tasks/sendSubscribe"),
            params: serde_json::to_value(params)?,
        };
        let payload = serde_json::to_vec(&req_body)?;
        let mut req = self
            .http
            .post(endpoint_url)
            .header("Accept", "text/event-stream")
            .header("Content-Type", "application/json")
            .body(payload);
        if let Some(tok) = &self.bearer_token {
            req = req.header("Authorization", format!("Bearer {}", tok.expose_secret()));
        }
        let mut resp = req
            .send()
            .await
            .map_err(|err| A2aError::Transport(err.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(A2aError::Http {
                status: status.as_u16(),
                message: body,
            });
        }

        let mut parser = SseParser::new();
        let mut final_status = TaskStatus {
            state: TaskState::Working,
            message: None,
            timestamp_ms: None,
        };
        let mut artifacts: Vec<Artifact> = Vec::new();
        let mut metadata: Option<Value> = None;

        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|err| A2aError::Transport(err.to_string()))?
        {
            for sse in parser.push(&chunk) {
                if sse.data.trim().is_empty() {
                    continue;
                }
                let env: JsonRpcResponse = serde_json::from_str(&sse.data)?;
                if let Some(err) = env.error {
                    return Err(A2aError::JsonRpc {
                        code: err.code,
                        message: err.message,
                    });
                }
                if let Some(result) = env.result
                    && let Ok(event) = serde_json::from_value::<A2aStreamEvent>(result)
                {
                    on_event(&event);
                    match event {
                        A2aStreamEvent::Status(st) => {
                            final_status = st.status;
                            if st.metadata.is_some() {
                                metadata = st.metadata;
                            }
                        }
                        A2aStreamEvent::Artifact(art) => {
                            artifacts.push(art.artifact);
                        }
                    }
                }
            }
        }
        if let Some(sse) = parser.finish()
            && let Ok(env) = serde_json::from_str::<JsonRpcResponse>(&sse.data)
            && let Some(result) = env.result
            && let Ok(event) = serde_json::from_value::<A2aStreamEvent>(result)
        {
            on_event(&event);
            match event {
                A2aStreamEvent::Status(st) => {
                    final_status = st.status;
                    if st.metadata.is_some() {
                        metadata = st.metadata;
                    }
                }
                A2aStreamEvent::Artifact(art) => {
                    artifacts.push(art.artifact);
                }
            }
        }

        Ok(Task {
            id: task_id,
            session_id,
            status: final_status,
            artifacts,
            history: Vec::new(),
            metadata,
        })
    }

    /// Invoke JSON-RPC `tasks/get` to fetch durable task state.
    pub async fn get_task(
        &self,
        endpoint_url: &str,
        params: TaskQueryParams,
    ) -> Result<Task, A2aError> {
        let val = self
            .rpc_call(endpoint_url, "tasks/get", serde_json::to_value(params)?)
            .await?;
        serde_json::from_value(val).map_err(A2aError::Json)
    }

    /// Invoke JSON-RPC `tasks/cancel` to cancel an active task.
    pub async fn cancel_task(
        &self,
        endpoint_url: &str,
        params: TaskCancelParams,
    ) -> Result<Task, A2aError> {
        let val = self
            .rpc_call(endpoint_url, "tasks/cancel", serde_json::to_value(params)?)
            .await?;
        serde_json::from_value(val).map_err(A2aError::Json)
    }

    /// Discover a remote agent card and wrap it immediately as an [`A2aRemoteAgentTool`].
    pub async fn discover_tool(
        &self,
        base_url: &str,
        tool_name: impl Into<String>,
        approval: ToolApprovalPolicy,
    ) -> Result<A2aRemoteAgentTool, A2aError> {
        let card = self.discover_agent_card(base_url).await?;
        Ok(A2aRemoteAgentTool::from_card(
            self.clone(),
            card,
            tool_name,
            approval,
        ))
    }

    async fn rpc_call(
        &self,
        endpoint_url: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, A2aError> {
        let rpc_id = self.next_rpc_id.fetch_add(1, Ordering::Relaxed);
        let body = JsonRpcRequest {
            jsonrpc: String::from("2.0"),
            id: Value::Number(rpc_id.into()),
            method: method.to_owned(),
            params,
        };
        let payload = serde_json::to_vec(&body)?;
        let mut req = self
            .http
            .post(endpoint_url)
            .header("Content-Type", "application/json")
            .body(payload);
        if let Some(tok) = &self.bearer_token {
            req = req.header("Authorization", format!("Bearer {}", tok.expose_secret()));
        }
        let resp = req
            .send()
            .await
            .map_err(|err| A2aError::Transport(err.to_string()))?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|err| A2aError::Transport(err.to_string()))?;
        if !status.is_success() {
            return Err(A2aError::Http {
                status: status.as_u16(),
                message: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        let rpc_resp: JsonRpcResponse = serde_json::from_slice(&bytes)?;
        if let Some(err) = rpc_resp.error {
            return Err(A2aError::JsonRpc {
                code: err.code,
                message: err.message,
            });
        }
        Ok(rpc_resp.result.unwrap_or(Value::Null))
    }
}

/// [`AgentTool`] adapter bridging a remote A2A agent directly into a local Relega
/// `DurableAgentRunner`'s `ToolRegistry` (or multi-agent delegation topology).
///
/// Uses a deterministic `task_id` (`<parent_run_id>:<step_id>`) so crash replays stay idempotent
/// against remote durable A2A agents.
pub struct A2aRemoteAgentTool {
    client: A2aClient,
    card: AgentCard,
    tool_name: String,
    approval: ToolApprovalPolicy,
    idempotent: bool,
}

impl A2aRemoteAgentTool {
    /// Wrap a discovered [`AgentCard`] as an [`AgentTool`].
    #[must_use]
    pub fn from_card(
        client: A2aClient,
        card: AgentCard,
        tool_name: impl Into<String>,
        approval: ToolApprovalPolicy,
    ) -> Self {
        Self {
            client,
            card,
            tool_name: tool_name.into(),
            approval,
            idempotent: true,
        }
    }

    /// Override whether remote A2A invocation is considered idempotent (default `true` because
    /// Relega sends a deterministic `task_id` per `StepJournal` step).
    #[must_use]
    pub const fn with_idempotent(mut self, idempotent: bool) -> Self {
        self.idempotent = idempotent;
        self
    }

    /// Borrow the discovered remote [`AgentCard`].
    #[must_use]
    pub const fn card(&self) -> &AgentCard {
        &self.card
    }
}

impl AgentTool for A2aRemoteAgentTool {
    fn schema(&self) -> ToolSchema {
        let skills_summary = if self.card.skills.is_empty() {
            String::new()
        } else {
            let names: Vec<&str> = self.card.skills.iter().map(|s| s.name.as_str()).collect();
            format!(" Skills: {}.", names.join(", "))
        };
        ToolSchema {
            name: self.tool_name.clone(),
            description: format!(
                "Delegate a task to remote A2A agent `{}`: {}.{}",
                self.card.name, self.card.description, skills_summary
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "task": {
                        "type": "string",
                        "description": "Natural-language task instruction for the remote A2A agent"
                    }
                },
                "required": ["task"]
            }),
            idempotent: self.idempotent,
            approval: self.approval.clone(),
        }
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let instruction = args
                .get("task")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::definite("missing required string field `task`"))?;
            let task_id = format!("{}:{}", ctx.run_id, ctx.step_id);
            let params = TaskSendParams {
                id: task_id,
                session_id: Some(ctx.actor_key.storage_key()),
                message: A2aMessage::user_text(instruction),
                metadata: None,
            };
            let task = self
                .client
                .send_task(&self.card.url, params)
                .await
                .map_err(|err| {
                    if !self.idempotent && matches!(err, A2aError::Transport(_)) {
                        ToolError::ambiguous(err.to_string())
                    } else {
                        ToolError::definite(err.to_string())
                    }
                })?;
            let text = task.primary_text();
            if task.status.state == TaskState::Failed || task.status.state == TaskState::Canceled {
                return Err(ToolError::definite(format!(
                    "remote A2A agent `{}` returned {:?}: {text}",
                    self.card.name, task.status.state
                )));
            }
            Ok(ToolOutput {
                content: text,
                structured: serde_json::to_value(task).ok(),
            })
        })
    }
}
