//! Fail-closed MCP client pool (`Streamable HTTP` + `stdio` + generic `rmcp` transports)
//! bridging external MCP tools into `relega_agent::ToolRegistry` with per-user call-time
//! credential resolution and `McpServerTelemetry`.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::sync::{Arc, PoisonError, RwLock};

use relega_agent::{
    AgentTool, ApprovalTarget, McpServerTelemetry, ToolApprovalPolicy, ToolContext, ToolError,
    ToolFuture, ToolOutput, ToolRegistry, ToolSchema,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use rmcp::ServiceExt as _;
use rmcp::model::{CallToolRequestParams, ContentBlock, Tool as RmcpTool};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use rmcp::transport::{IntoTransport, TokioChildProcess};
use serde_json::{Map, Value, json};
use tokio::process::Command;
use tracing::{debug, info, warn};

use crate::McpError;
use crate::auth::{CredentialProvider, McpCredentials, NoCredentials};

/// Transport configuration for connecting [`McpClientPool`] to an external MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpTransportConfig {
    /// Remote MCP server speaking Streamable HTTP (`POST` + SSE).
    StreamableHttp {
        /// Base MCP endpoint URL (e.g. `"https://mcp.example.com/mcp"`).
        url: String,
        /// Optional non-secret static HTTP headers.
        extra_headers: BTreeMap<String, String>,
    },
    /// Local MCP server spawned as a stdio child process.
    Stdio {
        /// Executable name or path.
        command: String,
        /// Command-line arguments.
        args: Vec<String>,
        /// Optional extra environment variables passed to the child process.
        env: BTreeMap<String, String>,
    },
}

/// Fail-closed approval policy governing tools imported from an MCP server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpToolPolicy {
    /// Default fail-closed rule: any MCP tool NOT explicitly annotated with
    /// `read_only_hint == Some(true)` or annotated with `destructive_hint == Some(true)`
    /// automatically requires HITL approval and is marked `idempotent = false`.
    #[default]
    FailClosed,
    /// Require HITL approval for every tool exposed by this server, including read-only ones.
    RequireAll,
    /// Allow all tools without HITL approval (explicit opt-out for trusted read-only servers).
    AllowAll,
}

/// Configuration for one remote or local MCP server managed by [`McpClientPool`].
#[derive(Clone, Debug)]
pub struct McpClientServerConfig {
    /// Logical server name (used to namespace tools as `<server>.<tool>` and scope credentials).
    pub name: String,
    /// Transport endpoint (Streamable HTTP or stdio).
    pub transport: McpTransportConfig,
    /// Default fail-closed policy applied to discovered tools.
    pub policy: McpToolPolicy,
    /// Approver target used whenever a tool requires HITL approval.
    pub approval_target: ApprovalTarget,
    /// HITL approval card timeout in seconds.
    pub approval_timeout_secs: u64,
    /// Explicit per-tool overrides keyed by remote MCP tool name.
    pub tool_overrides: BTreeMap<String, ToolApprovalPolicy>,
}

impl McpClientServerConfig {
    /// Create a Streamable HTTP server configuration with fail-closed HITL defaults.
    #[must_use]
    pub fn streamable_http(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: McpTransportConfig::StreamableHttp {
                url: url.into(),
                extra_headers: BTreeMap::new(),
            },
            policy: McpToolPolicy::FailClosed,
            approval_target: ApprovalTarget::SelfUser,
            approval_timeout_secs: 300,
            tool_overrides: BTreeMap::new(),
        }
    }

    /// Create a stdio child-process server configuration with fail-closed HITL defaults.
    #[must_use]
    pub fn stdio(name: impl Into<String>, command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            name: name.into(),
            transport: McpTransportConfig::Stdio {
                command: command.into(),
                args,
                env: BTreeMap::new(),
            },
            policy: McpToolPolicy::FailClosed,
            approval_target: ApprovalTarget::SelfUser,
            approval_timeout_secs: 300,
            tool_overrides: BTreeMap::new(),
        }
    }

    /// Override the approval policy mode.
    #[must_use]
    pub const fn with_policy(mut self, policy: McpToolPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Override the HITL approver target.
    #[must_use]
    pub fn with_approval_target(mut self, target: ApprovalTarget) -> Self {
        self.approval_target = target;
        self
    }

    /// Override the HITL approval timeout in seconds.
    #[must_use]
    pub const fn with_approval_timeout_secs(mut self, secs: u64) -> Self {
        self.approval_timeout_secs = secs;
        self
    }

    /// Override policy for a specific remote tool name.
    #[must_use]
    pub fn with_tool_override(
        mut self,
        remote_tool: impl Into<String>,
        policy: ToolApprovalPolicy,
    ) -> Self {
        self.tool_overrides.insert(remote_tool.into(), policy);
        self
    }
}

/// Evaluate fail-closed HITL approval and idempotency classification for an MCP tool.
#[must_use]
pub fn classify_mcp_tool(
    cfg: &McpClientServerConfig,
    tool: &RmcpTool,
) -> (ToolApprovalPolicy, bool) {
    let remote_name = tool.name.as_ref();
    if let Some(override_policy) = cfg.tool_overrides.get(remote_name) {
        let is_read_only = tool
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        return (override_policy.clone(), is_read_only);
    }

    let read_only = tool
        .annotations
        .as_ref()
        .and_then(|a| a.read_only_hint)
        .unwrap_or(false);
    let destructive = tool
        .annotations
        .as_ref()
        .and_then(|a| a.destructive_hint)
        .unwrap_or(false);
    let idempotent_hint = tool
        .annotations
        .as_ref()
        .and_then(|a| a.idempotent_hint)
        .unwrap_or(false);

    match cfg.policy {
        McpToolPolicy::AllowAll => (
            ToolApprovalPolicy::AutoApprove,
            read_only || idempotent_hint,
        ),
        McpToolPolicy::RequireAll => (
            ToolApprovalPolicy::require(cfg.approval_target.clone(), cfg.approval_timeout_secs),
            read_only && !destructive,
        ),
        McpToolPolicy::FailClosed => {
            if read_only && !destructive {
                (ToolApprovalPolicy::AutoApprove, true)
            } else {
                (
                    ToolApprovalPolicy::require(
                        cfg.approval_target.clone(),
                        cfg.approval_timeout_secs,
                    ),
                    false,
                )
            }
        }
    }
}

struct ConnectedServer {
    config: McpClientServerConfig,
    transport_label: String,
    service: Option<Arc<RunningService<RoleClient, ()>>>,
    tools: Vec<RmcpTool>,
    healthy: bool,
    last_error: Option<String>,
}

/// Pool of connected external MCP servers bridging tools into `relega_agent::ToolRegistry`.
pub struct McpClientPool {
    servers: RwLock<BTreeMap<String, Arc<ConnectedServer>>>,
    credentials: Arc<dyn CredentialProvider>,
}

impl Default for McpClientPool {
    fn default() -> Self {
        Self::new()
    }
}

impl McpClientPool {
    /// Create an empty pool using [`NoCredentials`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            servers: RwLock::new(BTreeMap::new()),
            credentials: Arc::new(NoCredentials),
        }
    }

    /// Attach a per-user [`CredentialProvider`] resolved strictly at tool-execution time.
    #[must_use]
    pub fn with_credential_provider(mut self, provider: Arc<dyn CredentialProvider>) -> Self {
        self.credentials = provider;
        self
    }

    /// Connect to a configured Streamable HTTP or stdio MCP server, discover its tools, and
    /// register it in the pool.
    pub async fn connect(&self, config: McpClientServerConfig) -> Result<usize, McpError> {
        let name = config.name.clone();
        match &config.transport {
            McpTransportConfig::StreamableHttp { url, extra_headers } => {
                let http_client = build_reqwest_client(extra_headers, None)?;
                let transport_cfg = StreamableHttpClientTransportConfig::with_uri(url.clone());
                let transport =
                    StreamableHttpClientTransport::with_client(http_client, transport_cfg);
                self.connect_with_transport(config, "streamable-http", transport)
                    .await
            }
            McpTransportConfig::Stdio { command, args, env } => {
                let mut cmd = Command::new(command);
                cmd.args(args);
                for (k, v) in env {
                    cmd.env(k, v);
                }
                let transport = TokioChildProcess::new(cmd)
                    .map_err(|err| McpError::Transport(format!("spawn stdio `{name}`: {err}")))?;
                self.connect_with_transport(config, "stdio", transport)
                    .await
            }
        }
    }

    /// Connect using an arbitrary `rmcp` transport (e.g. `tokio::io::duplex` in tests or custom
    /// streams), list tools, and cache the connected server handle.
    pub async fn connect_with_transport<T, E, A>(
        &self,
        config: McpClientServerConfig,
        transport_label: impl Into<String>,
        transport: T,
    ) -> Result<usize, McpError>
    where
        T: IntoTransport<RoleClient, E, A>,
        E: StdError + Send + Sync + 'static,
    {
        let name = config.name.clone();
        let label = transport_label.into();
        let service = ()
            .serve(transport)
            .await
            .map_err(|err| McpError::Transport(format!("connect MCP `{name}`: {err}")))?;
        let tools = service
            .list_all_tools()
            .await
            .map_err(|err| McpError::Protocol(format!("list tools `{name}`: {err}")))?;
        let count = tools.len();
        info!(server = %name, transport = %label, tool_count = count, "connected MCP client");

        let entry = Arc::new(ConnectedServer {
            config,
            transport_label: label,
            service: Some(Arc::new(service)),
            tools,
            healthy: true,
            last_error: None,
        });
        let mut guard = self.servers.write().unwrap_or_else(PoisonError::into_inner);
        guard.insert(name, entry);
        Ok(count)
    }

    /// Register a failed/offline server entry so operators still see it in `7:Agents` telemetry.
    pub fn record_unhealthy(&self, config: McpClientServerConfig, error: impl Into<String>) {
        let label = match config.transport {
            McpTransportConfig::StreamableHttp { .. } => String::from("streamable-http"),
            McpTransportConfig::Stdio { .. } => String::from("stdio"),
        };
        let entry = Arc::new(ConnectedServer {
            config,
            transport_label: label,
            service: None,
            tools: Vec::new(),
            healthy: false,
            last_error: Some(error.into()),
        });
        let name = entry.config.name.clone();
        let mut guard = self.servers.write().unwrap_or_else(PoisonError::into_inner);
        guard.insert(name, entry);
    }

    /// Export all discovered MCP tools wrapped as fail-closed [`McpBridgedTool`] instances.
    #[must_use]
    pub fn bridged_tools(&self) -> Vec<Arc<dyn AgentTool>> {
        let guard = self.servers.read().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<Arc<dyn AgentTool>> = Vec::new();
        for server in guard.values() {
            for tool in &server.tools {
                let (approval, idempotent) = classify_mcp_tool(&server.config, tool);
                let qualified_name = format!("{}.{}", server.config.name, tool.name);
                let description = tool
                    .description
                    .as_deref()
                    .unwrap_or("External MCP tool")
                    .to_owned();
                let parameters = Value::Object(tool.input_schema.as_ref().clone());
                let schema = ToolSchema {
                    name: qualified_name,
                    description,
                    parameters,
                    idempotent,
                    approval,
                };
                out.push(Arc::new(McpBridgedTool {
                    server_name: server.config.name.clone(),
                    remote_name: tool.name.to_string(),
                    transport: server.config.transport.clone(),
                    shared_service: server.service.clone(),
                    credentials: Arc::clone(&self.credentials),
                    schema,
                }));
            }
        }
        out
    }

    /// Register all bridged MCP tools into a `relega_agent::ToolRegistry`.
    #[must_use]
    pub fn register_into(&self, mut registry: ToolRegistry) -> ToolRegistry {
        for tool in self.bridged_tools() {
            registry = registry.register_arc(tool);
        }
        registry
    }

    /// Snapshot live MCP server health and tool counts for `relega-inspect` (`7:Agents`).
    #[must_use]
    pub fn telemetry(&self) -> Vec<McpServerTelemetry> {
        let guard = self.servers.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .values()
            .map(|srv| {
                let hitl_gated_tools = srv
                    .tools
                    .iter()
                    .filter(|t| {
                        matches!(
                            classify_mcp_tool(&srv.config, t).0,
                            ToolApprovalPolicy::RequireApproval { .. }
                        )
                    })
                    .count();
                let status = if srv.healthy {
                    String::from("connected")
                } else if srv.last_error.is_some() {
                    String::from("degraded")
                } else {
                    String::from("disconnected")
                };
                McpServerTelemetry {
                    name: srv.config.name.clone(),
                    transport: srv.transport_label.clone(),
                    status,
                    tools_count: srv.tools.len(),
                    hitl_gated_tools,
                }
            })
            .collect()
    }
}

/// One external MCP tool bridged into `relega_agent::AgentTool` with fail-closed HITL policy
/// and call-time per-user credential resolution.
pub struct McpBridgedTool {
    server_name: String,
    remote_name: String,
    transport: McpTransportConfig,
    shared_service: Option<Arc<RunningService<RoleClient, ()>>>,
    credentials: Arc<dyn CredentialProvider>,
    schema: ToolSchema,
}

impl McpBridgedTool {
    async fn call_remote(
        &self,
        ctx: &ToolContext,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let creds = self
            .credentials
            .resolve(&ctx.actor_key, &self.server_name)
            .await
            .map_err(|err| ToolError::definite(format!("credential lookup failed: {err}")))?;

        let arg_map = match arguments {
            Value::Object(map) => Some(map),
            Value::Null => None,
            other => {
                let mut m = Map::new();
                m.insert(String::from("value"), other);
                Some(m)
            }
        };
        let mut params = CallToolRequestParams::new(self.remote_name.clone());
        if let Some(map) = arg_map {
            params = params.with_arguments(map);
        }

        // If per-user credentials or W3C traceparent exist on a Streamable HTTP endpoint, build
        // an ephemeral per-call transport so user tokens never cross sessions or enter journals!
        let call_result = if let McpTransportConfig::StreamableHttp { url, extra_headers } =
            &self.transport
            && (creds.is_some() || ctx.traceparent.is_some())
        {
            debug!(
                server = %self.server_name,
                tool = %self.remote_name,
                actor = %ctx.actor_key.storage_key(),
                "invoking MCP tool with ephemeral per-call transport"
            );
            let mut merged_headers = extra_headers.clone();
            if let Some(tp) = &ctx.traceparent {
                merged_headers.insert(String::from("traceparent"), tp.clone());
            }
            let client = build_reqwest_client(&merged_headers, creds.as_ref())
                .map_err(|err| ToolError::definite(err.to_string()))?;
            let mut cfg = StreamableHttpClientTransportConfig::with_uri(url.clone());
            if let Some(bearer) = creds.as_ref().and_then(McpCredentials::expose_bearer) {
                cfg = cfg.auth_header(bearer.to_owned());
            }
            let transport = StreamableHttpClientTransport::with_client(client, cfg);
            let svc = ()
                .serve(transport)
                .await
                .map_err(|err| ToolError::definite(format!("MCP connect failed: {err}")))?;
            let res = svc.call_tool(params).await;
            let _ = svc.cancel().await;
            // `creds` is dropped right here at scope exit and NEVER persisted.
            res.map_err(|err| map_mcp_call_error(&err.to_string(), !self.schema.idempotent))?
        } else {
            let Some(service) = &self.shared_service else {
                return Err(ToolError::definite(format!(
                    "MCP server `{}` is disconnected",
                    self.server_name
                )));
            };
            service
                .call_tool(params)
                .await
                .map_err(|err| map_mcp_call_error(&err.to_string(), !self.schema.idempotent))?
        };

        let is_error = call_result.is_error.unwrap_or(false);
        let text = render_mcp_content(&call_result.content);
        if is_error {
            warn!(
                server = %self.server_name,
                tool = %self.remote_name,
                "MCP tool returned error payload"
            );
            return Err(ToolError::definite(text));
        }

        let structured = call_result.structured_content.or_else(|| {
            if text.is_empty() {
                None
            } else {
                Some(json!({ "text": text }))
            }
        });
        Ok(ToolOutput {
            content: text,
            structured,
        })
    }
}

impl AgentTool for McpBridgedTool {
    fn schema(&self) -> ToolSchema {
        self.schema.clone()
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a ToolContext,
        arguments: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move { self.call_remote(ctx, arguments).await })
    }
}

fn map_mcp_call_error(msg: &str, non_idempotent: bool) -> ToolError {
    if non_idempotent
        && (msg.contains("timeout")
            || msg.contains("closed")
            || msg.contains("reset")
            || msg.contains("broken pipe"))
    {
        ToolError::ambiguous(format!("ambiguous MCP call failure: {msg}"))
    } else {
        ToolError::definite(format!("MCP call failed: {msg}"))
    }
}

fn render_mcp_content(items: &[ContentBlock]) -> String {
    let mut parts = Vec::new();
    for item in items {
        match item {
            ContentBlock::Text(t) => parts.push(t.text.clone()),
            ContentBlock::Image(img) => parts.push(format!("[image: {}]", img.mime_type)),
            ContentBlock::Audio(aud) => parts.push(format!("[audio: {}]", aud.mime_type)),
            ContentBlock::Resource(res) => parts.push(format!("[resource: {:?}]", res.resource)),
            ContentBlock::ResourceLink(link) => parts.push(format!("[link: {}]", link.uri)),
            _ => parts.push(String::from("[content]")),
        }
    }
    parts.join("\n")
}

fn build_reqwest_client(
    extra_headers: &BTreeMap<String, String>,
    creds: Option<&McpCredentials>,
) -> Result<reqwest::Client, McpError> {
    let mut header_map = HeaderMap::new();
    for (k, v) in extra_headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|err| McpError::InvalidArgs(format!("invalid header name `{k}`: {err}")))?;
        let val = HeaderValue::from_str(v)
            .map_err(|err| McpError::InvalidArgs(format!("invalid header value `{k}`: {err}")))?;
        header_map.insert(name, val);
    }
    if let Some(c) = creds {
        for (k, v) in c.expose_headers() {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|err| {
                McpError::InvalidArgs(format!("invalid header name `{k}`: {err}"))
            })?;
            let mut val = HeaderValue::from_str(v).map_err(|err| {
                McpError::InvalidArgs(format!("invalid header value `{k}`: {err}"))
            })?;
            val.set_sensitive(true);
            header_map.insert(name, val);
        }
    }
    reqwest::Client::builder()
        .default_headers(header_map)
        .build()
        .map_err(|err| McpError::Transport(format!("build reqwest client: {err}")))
}
