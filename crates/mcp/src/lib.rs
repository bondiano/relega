//! Bidirectional Model Context Protocol (MCP) client and server for Relega durable agents,
//! built on the official Rust [`rmcp`] SDK (Apache-2.0).
//!
//! - **Client (`feature = "client"`)**: [`McpClientPool`] connects to remote Streamable HTTP or
//!   local stdio MCP servers, bridges discovered tools into `relega_agent::ToolRegistry` with
//!   fail-closed HITL policies ([`McpToolPolicy::FailClosed`]), and resolves per-user
//!   `OAuth2`/Bearer [`McpCredentials`] strictly at execution time via [`CredentialProvider`].
//! - **Server (`feature = "server"`)**: [`RelegaMcpServer`] exposes Relega capabilities over
//!   Axum Streamable HTTP (with constant-time Bearer/OAuth auth) and stdio, read-only by default,
//!   including built-in `relega_inspect_actor` (secret-redacted), `relega_ask_human` (HITL card +
//!   timeout), `relega_notify` (`OmniRuntime::push`), and custom user actor tools.

pub mod auth;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "server")]
pub mod server;

use thiserror::Error;

pub use auth::{
    BearerTokenValidator, CredentialProvider, McpCredentials, McpFuture, McpServerAuth,
    NoCredentials, PerUserCredentialStore, redact_sensitive_json,
};
#[cfg(feature = "client")]
pub use client::{
    McpBridgedTool, McpClientPool, McpClientServerConfig, McpToolPolicy, McpTransportConfig,
};
#[cfg(feature = "server")]
pub use server::{
    ActorInspectBridge, HumanBridge, HumanQuestionRequest, HumanQuestionResponse, McpActorTool,
    McpActorToolSpec, McpServerConfig, NotifyBridge, NotifyRequest, NotifyResult,
    OmniRuntimeNotifyBridge, RelegaMcpServer,
};

/// Errors produced by `relega-mcp` client connections, auth checks, and server bridges.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum McpError {
    /// Missing or invalid authentication credentials.
    #[error("unauthorized MCP request: {0}")]
    Unauthorized(String),
    /// Requested mutating tool is disabled because the server runs in read-only mode.
    #[error("MCP server is read-only; mutation `{0}` denied")]
    ReadOnlyDenied(String),
    /// Remote MCP server connection or transport failure.
    #[error("MCP transport error: {0}")]
    Transport(String),
    /// MCP JSON-RPC protocol or tool execution error.
    #[error("MCP protocol error: {0}")]
    Protocol(String),
    /// Requested server or tool was not found.
    #[error("MCP resource not found: {0}")]
    NotFound(String),
    /// Invalid tool arguments or configuration.
    #[error("invalid MCP arguments: {0}")]
    InvalidArgs(String),
    /// External human-in-the-loop question timed out.
    #[error("MCP human prompt timed out: {0}")]
    TimedOut(String),
    /// Underlying JSON serialization/deserialization error.
    #[error("MCP JSON error: {0}")]
    Json(#[from] serde_json::Error),
}
