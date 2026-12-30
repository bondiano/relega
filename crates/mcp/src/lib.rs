//! Bidirectional Model Context Protocol (MCP) client and server for Relega durable agents,
//! built on the official Rust [`rmcp`] SDK (Apache-2.0).
//!
//! - **Client (`feature = "client"`)**: [`McpClientPool`] connects to remote Streamable HTTP or
//!   local stdio MCP servers, bridges discovered tools into `relega_agent::ToolRegistry` with
//!   fail-closed HITL policies ([`McpToolPolicy::FailClosed`]), reads MCP Resources and Prompts
//!   (converting prompts directly into `relega_agent::ChatMessage`), handles strictly opt-in
//!   budget-capped Sampling ([`McpSamplingConfig`]), routes Elicitation through HITL
//!   ([`McpElicitationHandler`], [`HumanBridgeElicitationAdapter`]), and resolves per-user
//!   `OAuth2`/Bearer [`McpCredentials`] strictly at execution time via [`CredentialProvider`].
//! - **Server (`feature = "server"`)**: [`RelegaMcpServer`] exposes Relega capabilities over
//!   Axum Streamable HTTP (with constant-time Bearer or OAuth 2.1 JWKS auth + RFC 9728
//!   `/.well-known/oauth-protected-resource`) and stdio, read-only by default, including
//!   `relega_inspect_actor`, `relega_ask_human`, `relega_notify`, `relega://actors/{key}`
//!   resources, registered prompts, and peer-aware elicitation/sampling tools.

pub mod auth;
#[cfg(feature = "client")]
pub mod client;
pub mod oauth;
#[cfg(feature = "server")]
pub mod server;

use thiserror::Error;

pub use auth::{
    BearerTokenValidator, CredentialProvider, McpCredentials, McpFuture, McpServerAuth,
    NoCredentials, PerUserCredentialStore, redact_sensitive_json,
};
#[cfg(all(feature = "client", feature = "server"))]
pub use client::HumanBridgeElicitationAdapter;
#[cfg(feature = "client")]
pub use client::{
    ElicitationRequest, ElicitationResponse, McpBridgedTool, McpClientPool, McpClientServerConfig,
    McpElicitationHandler, McpSamplingConfig, McpSamplingUsage, McpToolPolicy, McpTransportConfig,
};
pub use oauth::{
    Jwk, JwkSet, JwtClaims, OAuth2JwksConfig, OAuth2JwksValidator, OAuthProtectedResourceMetadata,
    PkceChallenge, WELL_KNOWN_OAUTH_PROTECTED_RESOURCE, base64url_decode, base64url_encode,
    sign_eddsa_jwt, sign_hs256_jwt,
};
#[cfg(feature = "server")]
pub use server::{
    ActorInspectBridge, HumanBridge, HumanQuestionRequest, HumanQuestionResponse, McpActorTool,
    McpActorToolSpec, McpPromptArgument, McpPromptMessage, McpPromptSpec, McpResourceSpec,
    McpResourceTemplateSpec, McpServerConfig, NotifyBridge, NotifyRequest, NotifyResult,
    OmniRuntimeNotifyBridge, PeerToolContext, RelegaMcpServer,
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
