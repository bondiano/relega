//! **`Agent2Agent` (A2A)** protocol server and client for Relega durable agents.
//!
//! - [`types`]: standard A2A Agent Card (`/.well-known/agent.json`), `Task`, `TaskState`,
//!   `Artifact`, `A2aMessage`, `A2aPart`, and JSON-RPC 2.0 + SSE streaming event envelopes.
//! - [`server`] (`feature = "server"`): [`A2aServer`] Axum router bridging `tasks/send`,
//!   `tasks/sendSubscribe` (live SSE), `tasks/get`, and `tasks/cancel` directly onto a
//!   [`relega_agent::DurableAgentRunner`] where every `task_id` is a durable Relega actor.
//! - [`client`] (`feature = "client"`): [`A2aClient`] for discovering remote Agent Cards,
//!   calling `tasks/send` / `tasks/sendSubscribe`, and wrapping remote A2A agents as
//!   [`A2aRemoteAgentTool`] (`relega_agent::AgentTool`) inside local Relega agents.

#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "server")]
pub mod server;
pub mod types;

use thiserror::Error;

#[cfg(feature = "client")]
pub use client::{A2aClient, A2aRemoteAgentTool};
#[cfg(feature = "server")]
pub use server::{A2aServer, A2aServerConfig, WELL_KNOWN_AGENT_CARD};
pub use types::{
    A2aMessage, A2aPart, A2aStreamEvent, AgentAuthentication, AgentCapabilities, AgentCard,
    AgentProvider, AgentSkill, Artifact, JsonRpcError, JsonRpcRequest, JsonRpcResponse,
    Task, TaskArtifactUpdateEvent, TaskCancelParams, TaskQueryParams, TaskSendParams, TaskState,
    TaskStatus, TaskStatusUpdateEvent,
};

/// Errors produced by `relega-a2a` HTTP transport, JSON-RPC protocol, or remote agent calls.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum A2aError {
    /// Network or HTTP transport failure.
    #[error("A2A transport error: {0}")]
    Transport(String),
    /// Remote A2A server returned a non-success HTTP status.
    #[error("A2A HTTP error {status}: {message}")]
    Http {
        /// HTTP status code.
        status: u16,
        /// Safe error body preview.
        message: String,
    },
    /// JSON-RPC 2.0 error object returned by the A2A server.
    #[error("A2A JSON-RPC error {code}: {message}")]
    JsonRpc {
        /// Standard or application JSON-RPC error code.
        code: i64,
        /// Error message.
        message: String,
    },
    /// Underlying JSON serialization or deserialization error.
    #[error("A2A JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// Invalid configuration or input parameters.
    #[error("invalid A2A parameters: {0}")]
    InvalidParams(String),
}
