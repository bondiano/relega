//! Standard `Agent2Agent` (A2A) wire DTOs: Agent Card, Tasks, Messages, Artifacts,
//! JSON-RPC 2.0 envelopes, and SSE streaming update events.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Provider metadata embedded inside an [`AgentCard`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProvider {
    /// Organization name.
    pub organization: String,
    /// Optional organization homepage URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Feature flags advertised by an A2A agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    /// True when the agent supports `tasks/sendSubscribe` SSE streaming.
    #[serde(default)]
    pub streaming: bool,
    /// True when the agent supports webhook push notifications.
    #[serde(default)]
    pub push_notifications: bool,
    /// True when the agent persists durable state transition history.
    #[serde(default)]
    pub state_transition_history: bool,
}

impl Default for AgentCapabilities {
    fn default() -> Self {
        Self {
            streaming: true,
            push_notifications: false,
            state_transition_history: true,
        }
    }
}

/// Authentication schemes advertised by an [`AgentCard`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthentication {
    /// Supported schemes (e.g. `["Bearer"]`, `["OAuth2"]`).
    pub schemes: Vec<String>,
    /// Optional non-secret credentials hint / discovery metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials: Option<String>,
}

/// One discoverable capability / skill advertised by an [`AgentCard`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkill {
    /// Unique skill identifier.
    pub id: String,
    /// Human-readable skill name.
    pub name: String,
    /// Description of what this skill accomplishes.
    pub description: String,
    /// Searchable tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Example prompts demonstrating how to invoke this skill.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
}

/// Public A2A discovery document served at `GET /.well-known/agent.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCard {
    /// Display name of the agent.
    pub name: String,
    /// Human-readable description of the agent's purpose.
    pub description: String,
    /// Canonical JSON-RPC endpoint URL (e.g. `"https://agent.example.com/a2a"`).
    pub url: String,
    /// Semantic version of the agent.
    pub version: String,
    /// Optional provider organization metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<AgentProvider>,
    /// Advertised A2A capabilities.
    #[serde(default)]
    pub capabilities: AgentCapabilities,
    /// Supported MIME input modes (defaults to `["text"]`).
    #[serde(default = "default_modes")]
    pub default_input_modes: Vec<String>,
    /// Supported MIME output modes (defaults to `["text"]`).
    #[serde(default = "default_modes")]
    pub default_output_modes: Vec<String>,
    /// Advertised skills.
    #[serde(default)]
    pub skills: Vec<AgentSkill>,
    /// Optional authentication requirement descriptor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authentication: Option<AgentAuthentication>,
}

fn default_modes() -> Vec<String> {
    vec![String::from("text")]
}

impl AgentCard {
    /// Construct an [`AgentCard`] with streaming & durable history enabled.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        url: impl Into<String>,
        version: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            url: url.into(),
            version: version.into(),
            provider: None,
            capabilities: AgentCapabilities::default(),
            default_input_modes: default_modes(),
            default_output_modes: default_modes(),
            skills: Vec::new(),
            authentication: None,
        }
    }

    /// Attach a discoverable [`AgentSkill`].
    #[must_use]
    pub fn with_skill(mut self, skill: AgentSkill) -> Self {
        self.skills.push(skill);
        self
    }

    /// Attach provider metadata.
    #[must_use]
    pub fn with_provider(mut self, provider: AgentProvider) -> Self {
        self.provider = Some(provider);
        self
    }

    /// Attach authentication scheme metadata.
    #[must_use]
    pub fn with_authentication(mut self, auth: AgentAuthentication) -> Self {
        self.authentication = Some(auth);
        self
    }
}

/// Lifecycle state of an A2A [`Task`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskState {
    /// Task accepted and queued.
    Submitted,
    /// Agent is actively executing the task.
    Working,
    /// Agent paused awaiting human/caller input (maps to Relega HITL `AwaitingApproval`).
    InputRequired,
    /// Task completed successfully with final artifacts.
    Completed,
    /// Task was explicitly cancelled.
    Canceled,
    /// Task failed (guardrail block, budget exceeded, unknown step, or error).
    Failed,
}

/// One typed content part inside an [`A2aMessage`] or [`Artifact`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum A2aPart {
    /// Plain UTF-8 text block.
    Text {
        /// Text content.
        text: String,
    },
    /// Structured JSON data block.
    Data {
        /// Arbitrary JSON payload.
        data: Value,
    },
    /// File reference or inline base64 bytes.
    File {
        /// Optional filename.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Optional MIME type.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        /// Optional remote URI.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
        /// Optional base64-encoded bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bytes: Option<String>,
    },
}

impl A2aPart {
    /// Construct a text part.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// Construct a structured JSON data part.
    #[must_use]
    pub const fn data(data: Value) -> Self {
        Self::Data { data }
    }
}

/// One user or agent message exchanged over A2A.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct A2aMessage {
    /// Message role (`"user"` or `"agent"`).
    pub role: String,
    /// Ordered content parts.
    pub parts: Vec<A2aPart>,
    /// Optional metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

impl A2aMessage {
    /// Construct a single-text user message.
    #[must_use]
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: String::from("user"),
            parts: vec![A2aPart::text(text)],
            metadata: None,
        }
    }

    /// Construct a single-text agent message.
    #[must_use]
    pub fn agent_text(text: impl Into<String>) -> Self {
        Self {
            role: String::from("agent"),
            parts: vec![A2aPart::text(text)],
            metadata: None,
        }
    }

    /// Render all text and JSON data parts into a single prompt string.
    #[must_use]
    pub fn render_text(&self) -> String {
        let mut out = Vec::new();
        for part in &self.parts {
            match part {
                A2aPart::Text { text } => out.push(text.clone()),
                A2aPart::Data { data } => out.push(data.to_string()),
                A2aPart::File { name, uri, .. } => {
                    let label = name
                        .as_deref()
                        .or(uri.as_deref())
                        .unwrap_or("attachment");
                    out.push(format!("[file: {label}]"));
                }
            }
        }
        out.join("\n")
    }
}

/// Current status snapshot of an A2A [`Task`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatus {
    /// Lifecycle state.
    pub state: TaskState,
    /// Optional descriptive agent message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<A2aMessage>,
    /// Optional UTC epoch milliseconds timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<u64>,
}

/// Output artifact emitted by a task (either final or incremental streamed chunk).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    /// Optional artifact name (e.g. `"answer"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ordered content parts.
    pub parts: Vec<A2aPart>,
    /// Zero-based artifact index.
    #[serde(default)]
    pub index: u32,
    /// True when appending to an existing streaming artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<bool>,
    /// True on the final chunk of a streamed artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_chunk: Option<bool>,
}

/// Durable A2A Task state returned by `tasks/send`, `tasks/get`, and `tasks/cancel`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    /// Unique task identifier (mapped 1-to-1 to durable Relega actor key `a2a:<id>`).
    pub id: String,
    /// Optional logical session identifier grouping related tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Latest lifecycle status.
    pub status: TaskStatus,
    /// Produced output artifacts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<Artifact>,
    /// Optional conversation history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<A2aMessage>,
    /// Optional metadata (e.g. Relega HITL approval ticket fields).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

impl Task {
    /// Extract concatenated text from all artifacts or fallback status message.
    #[must_use]
    pub fn primary_text(&self) -> String {
        let mut parts = Vec::new();
        for artifact in &self.artifacts {
            for part in &artifact.parts {
                if let A2aPart::Text { text } = part {
                    parts.push(text.as_str());
                }
            }
        }
        if !parts.is_empty() {
            return parts.join("");
        }
        self.status
            .message
            .as_ref()
            .map(A2aMessage::render_text)
            .unwrap_or_default()
    }
}

/// Parameters for JSON-RPC `tasks/send` and `tasks/sendSubscribe`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSendParams {
    /// Unique task identifier.
    pub id: String,
    /// Optional grouping session identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Inbound user message.
    pub message: A2aMessage,
    /// Optional arbitrary metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Parameters for JSON-RPC `tasks/get`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskQueryParams {
    /// Target task identifier.
    pub id: String,
    /// Optional max history length to include.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_length: Option<usize>,
}

/// Parameters for JSON-RPC `tasks/cancel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCancelParams {
    /// Target task identifier to cancel.
    pub id: String,
}

/// SSE status transition frame emitted during `tasks/sendSubscribe`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatusUpdateEvent {
    /// Task identifier.
    pub id: String,
    /// Updated status.
    pub status: TaskStatus,
    /// True when this event terminates the SSE stream.
    #[serde(rename = "final")]
    pub is_final: bool,
    /// Optional metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// SSE artifact chunk frame emitted during `tasks/sendSubscribe`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskArtifactUpdateEvent {
    /// Task identifier.
    pub id: String,
    /// Incremental or final artifact chunk.
    pub artifact: Artifact,
}

/// Typed union of SSE events parsed from `tasks/sendSubscribe`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum A2aStreamEvent {
    /// Task status transition event.
    Status(TaskStatusUpdateEvent),
    /// Task artifact chunk event.
    Artifact(TaskArtifactUpdateEvent),
}

/// Standard JSON-RPC 2.0 request envelope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    /// Must be `"2.0"`.
    pub jsonrpc: String,
    /// Request correlation identifier.
    pub id: Value,
    /// Method name (`"tasks/send"`, `"tasks/sendSubscribe"`, `"tasks/get"`, `"tasks/cancel"`).
    pub method: String,
    /// Method parameters.
    #[serde(default)]
    pub params: Value,
}

/// Standard JSON-RPC 2.0 error object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcError {
    /// Numeric error code.
    pub code: i64,
    /// Human-readable error message.
    pub message: String,
    /// Optional structured error details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Standard JSON-RPC 2.0 response envelope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// Echoed request correlation identifier.
    pub id: Value,
    /// Result value on success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error object on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    /// Construct a JSON-RPC 2.0 success response.
    #[must_use]
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: String::from("2.0"),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// Construct a JSON-RPC 2.0 error response.
    #[must_use]
    pub fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: String::from("2.0"),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}
