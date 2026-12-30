//! Fail-closed MCP client pool (`Streamable HTTP` + `stdio` + generic `rmcp` transports)
//! supporting Tools, Resources, Prompts (bridged into `relega_agent::ChatMessage`), strictly
//! opt-in budget-capped Sampling, HITL-routed Elicitation, per-user call-time credentials,
//! and `McpServerTelemetry`.

#![expect(
    deprecated,
    reason = "rmcp 3.17 marks MCP 2025-11-25 Sampling types deprecated per SEP-2577 while still providing full protocol support"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error as StdError;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use relega_agent::{
    AgentTool, ApprovalTarget, ChatMessage, LlmProvider, LlmRequest, McpServerTelemetry,
    PromptCachePolicy, ToolApprovalPolicy, ToolContext, ToolError, ToolFuture, ToolOutput,
    ToolRegistry, ToolSchema,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use rmcp::ErrorData as McpProtocolError;
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, ContentBlock,
    CreateMessageRequestParams, CreateMessageResult, ElicitRequestParams, ElicitResult,
    ElicitationAction, ElicitationCapability, FormElicitationCapability, GetPromptRequestParams,
    GetPromptResult, Implementation, Prompt, ProtocolVersion, ReadResourceRequestParams,
    ReadResourceResult, Resource, ResourceContents, ResourceTemplate, Role, SamplingCapability,
    SamplingContent, SamplingMessage, SamplingMessageContentBlock, Tool as RmcpTool,
};
use rmcp::service::{RequestContext, RoleClient, RunningService};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use rmcp::transport::{IntoTransport, TokioChildProcess};
use rmcp::{ClientHandler, ServiceExt as _};
use serde_json::{Map, Value, json};
use tokio::process::Command;
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::McpError;
use crate::auth::{CredentialProvider, McpCredentials, McpFuture, NoCredentials};
#[cfg(feature = "server")]
use crate::server::{HumanBridge, HumanQuestionRequest};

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

/// Strictly opt-in, allowlist- and budget-capped MCP Sampling (`sampling/createMessage`) policy.
///
/// Sampling is **disabled by default** on [`McpClientPool`]. Even when attached, only servers
/// explicitly listed in `allowed_servers` receive the `sampling` client capability, and every
/// server-initiated LLM call is bounded by `max_requests`, `max_tokens`, and
/// `max_cost_microdollars`.
pub struct McpSamplingConfig {
    provider: Arc<dyn LlmProvider>,
    default_model: String,
    allowed_servers: BTreeSet<String>,
    max_requests: u32,
    max_tokens: u64,
    max_cost_microdollars: u64,
    requests_used: AtomicU32,
    tokens_used: AtomicU64,
    cost_microdollars_used: AtomicU64,
}

/// Snapshot of consumed MCP Sampling budget counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct McpSamplingUsage {
    /// Total sampling requests served so far.
    pub requests_used: u32,
    /// Total input + output tokens consumed across sampling calls.
    pub tokens_used: u64,
    /// Total estimated cost in microdollars consumed across sampling calls.
    pub cost_microdollars_used: u64,
}

impl McpSamplingConfig {
    /// Construct an opt-in sampling policy backed by `provider` and `default_model`.
    ///
    /// Starts with an **empty** `allowed_servers` allowlist; call [`Self::allow_server`] for each
    /// trusted server permitted to initiate sampling requests.
    #[must_use]
    pub fn new(provider: Arc<dyn LlmProvider>, default_model: impl Into<String>) -> Self {
        Self {
            provider,
            default_model: default_model.into(),
            allowed_servers: BTreeSet::new(),
            max_requests: 4,
            max_tokens: 4_096,
            max_cost_microdollars: 250_000,
            requests_used: AtomicU32::new(0),
            tokens_used: AtomicU64::new(0),
            cost_microdollars_used: AtomicU64::new(0),
        }
    }

    /// Allow `server_name` to initiate MCP Sampling requests.
    #[must_use]
    pub fn allow_server(mut self, server_name: impl Into<String>) -> Self {
        self.allowed_servers.insert(server_name.into());
        self
    }

    /// Cap total sampling requests across the client pool.
    #[must_use]
    pub const fn with_max_requests(mut self, max_requests: u32) -> Self {
        self.max_requests = max_requests;
        self
    }

    /// Cap total sampling tokens (input + output) across the client pool.
    #[must_use]
    pub const fn with_max_tokens(mut self, max_tokens: u64) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// Cap total estimated sampling cost in microdollars.
    #[must_use]
    pub const fn with_max_cost_microdollars(mut self, max_cost_microdollars: u64) -> Self {
        self.max_cost_microdollars = max_cost_microdollars;
        self
    }

    /// Check whether `server_name` is explicitly allowlisted for Sampling.
    #[must_use]
    pub fn is_server_allowed(&self, server_name: &str) -> bool {
        self.allowed_servers.contains(server_name)
    }

    /// Read current sampling budget consumption.
    #[must_use]
    pub fn usage(&self) -> McpSamplingUsage {
        McpSamplingUsage {
            requests_used: self.requests_used.load(Ordering::SeqCst),
            tokens_used: self.tokens_used.load(Ordering::SeqCst),
            cost_microdollars_used: self.cost_microdollars_used.load(Ordering::SeqCst),
        }
    }
}

/// Incoming MCP Elicitation request delivered by a server asking for human input.
#[derive(Clone, Debug, PartialEq)]
pub struct ElicitationRequest {
    /// Logical MCP server name originating the request.
    pub server_name: String,
    /// Prompt text explaining what input is needed.
    pub message: String,
    /// Optional serialized JSON schema describing requested form fields.
    pub requested_schema: Option<Value>,
    /// Optional out-of-band URL for URL-mode elicitation.
    pub url: Option<String>,
}

/// Client response returned to a server's MCP Elicitation request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElicitationResponse {
    /// User accepted and supplied structured form fields matching `requested_schema`.
    Accept(Option<Value>),
    /// User explicitly declined the request.
    Decline,
    /// User cancelled or the HITL prompt timed out.
    Cancel,
}

/// Async handler resolving server-initiated MCP Elicitation requests (typically routed to a
/// human via HITL cards).
pub trait McpElicitationHandler: Send + Sync {
    /// Present `request` to the user and return their structured response.
    fn elicit(&self, request: ElicitationRequest) -> McpFuture<'_, ElicitationResponse>;
}

/// Ready-to-use [`McpElicitationHandler`] routing MCP Elicitation directly through Relega's
/// [`HumanBridge`] HITL cards with explicit timeout and fail-closed `Decline` on rejection.
#[cfg(feature = "server")]
pub struct HumanBridgeElicitationAdapter {
    bridge: Arc<dyn HumanBridge>,
    target_key: String,
    timeout_secs: u64,
}

#[cfg(feature = "server")]
impl HumanBridgeElicitationAdapter {
    /// Route MCP Elicitation requests to `target_key` via `bridge` with `timeout_secs` timeout.
    #[must_use]
    pub fn new(
        bridge: Arc<dyn HumanBridge>,
        target_key: impl Into<String>,
        timeout_secs: u64,
    ) -> Self {
        Self {
            bridge,
            target_key: target_key.into(),
            timeout_secs: timeout_secs.max(1),
        }
    }
}

#[cfg(feature = "server")]
impl McpElicitationHandler for HumanBridgeElicitationAdapter {
    fn elicit(&self, request: ElicitationRequest) -> McpFuture<'_, ElicitationResponse> {
        let bridge = Arc::clone(&self.bridge);
        let target_key = self.target_key.clone();
        let timeout_secs = self.timeout_secs;
        Box::pin(async move {
            let prompt = format!("[MCP {}] {}", request.server_name, request.message);
            let req = HumanQuestionRequest {
                target_key,
                prompt,
                choices: vec![String::from("Approve"), String::from("Decline")],
                timeout_secs,
            };
            match timeout(Duration::from_secs(timeout_secs), bridge.ask_human(req)).await {
                Ok(Ok(resp)) if resp.approved => {
                    let parsed = serde_json::from_str::<Value>(&resp.answer)
                        .ok()
                        .filter(Value::is_object)
                        .unwrap_or_else(|| {
                            json!({
                                "answer": resp.answer,
                                "answered_by": resp.answered_by,
                            })
                        });
                    ElicitationResponse::Accept(Some(parsed))
                }
                Ok(Ok(_)) => ElicitationResponse::Decline,
                Ok(Err(err)) => {
                    warn!(error = %err, "HITL elicitation bridge returned error; declining");
                    ElicitationResponse::Decline
                }
                Err(_) => {
                    warn!(timeout_secs, "HITL elicitation timed out; cancelling");
                    ElicitationResponse::Cancel
                }
            }
        })
    }
}

#[derive(Clone)]
struct RelegaMcpClientHandler {
    server_name: String,
    sampling: Option<Arc<McpSamplingConfig>>,
    elicitation: Option<Arc<dyn McpElicitationHandler>>,
}

impl RelegaMcpClientHandler {
    fn sampling_allowed(&self) -> bool {
        self.sampling
            .as_ref()
            .is_some_and(|cfg| cfg.is_server_allowed(&self.server_name))
    }
}

impl ClientHandler for RelegaMcpClientHandler {
    fn get_info(&self) -> ClientConfig {
        let mut caps = ClientCapabilities::default();
        if self.sampling_allowed() {
            caps.sampling = Some(SamplingCapability::default());
        }
        if self.elicitation.is_some() {
            caps.elicitation =
                Some(ElicitationCapability::new().with_form(FormElicitationCapability::new()));
        }
        let mut cfg = ClientConfig::default();
        cfg.protocol_version = ProtocolVersion::V_2025_11_25;
        cfg.capabilities = caps;
        cfg.client_info = Implementation::new("relega-mcp-client", env!("CARGO_PKG_VERSION"));
        cfg
    }

    async fn create_message(
        &self,
        params: CreateMessageRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateMessageResult, McpProtocolError> {
        let Some(cfg) = &self.sampling else {
            return Err(McpProtocolError::invalid_params(
                "MCP sampling is disabled on this client",
                None,
            ));
        };
        if !cfg.is_server_allowed(&self.server_name) {
            return Err(McpProtocolError::invalid_params(
                format!(
                    "MCP server `{}` is not allowlisted for sampling",
                    self.server_name
                ),
                None,
            ));
        }

        // Enforce request & budget caps atomically BEFORE invoking the LLM provider.
        let prev_reqs = cfg.requests_used.fetch_add(1, Ordering::SeqCst);
        if prev_reqs >= cfg.max_requests {
            cfg.requests_used.fetch_sub(1, Ordering::SeqCst);
            return Err(McpProtocolError::invalid_params(
                format!("MCP sampling request cap ({}) exceeded", cfg.max_requests),
                None,
            ));
        }
        let used_tokens = cfg.tokens_used.load(Ordering::SeqCst);
        if used_tokens >= cfg.max_tokens {
            return Err(McpProtocolError::invalid_params(
                format!("MCP sampling token cap ({}) exceeded", cfg.max_tokens),
                None,
            ));
        }
        let used_cost = cfg.cost_microdollars_used.load(Ordering::SeqCst);
        if used_cost >= cfg.max_cost_microdollars {
            return Err(McpProtocolError::invalid_params(
                format!(
                    "MCP sampling cost cap ({} microdollars) exceeded",
                    cfg.max_cost_microdollars
                ),
                None,
            ));
        }

        let mut messages = Vec::with_capacity(params.messages.len() + 1);
        if let Some(sys) = params.system_prompt {
            messages.push(ChatMessage::system(sys));
        }
        for msg in params.messages {
            let text = render_sampling_content(&msg.content);
            match msg.role {
                Role::User => messages.push(ChatMessage::user(text)),
                Role::Assistant => messages.push(ChatMessage::assistant_text(text)),
            }
        }

        let remaining_tokens = cfg.max_tokens.saturating_sub(used_tokens);
        let requested_max =
            u32::try_from(u64::from(params.max_tokens).min(remaining_tokens.max(1)))
                .unwrap_or(params.max_tokens);

        let llm_req = LlmRequest {
            model: cfg.default_model.clone(),
            messages,
            tools: Vec::new(),
            temperature: params.temperature,
            max_tokens: Some(requested_max),
            traceparent: None,
            cache_policy: PromptCachePolicy::Disabled,
            reasoning_budget_tokens: None,
        };
        let resp = cfg
            .provider
            .complete(llm_req)
            .await
            .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;

        let spent_tokens = resp
            .usage
            .input_tokens
            .saturating_add(resp.usage.output_tokens);
        cfg.tokens_used.fetch_add(spent_tokens, Ordering::SeqCst);
        cfg.cost_microdollars_used
            .fetch_add(resp.usage.estimated_cost_microdollars, Ordering::SeqCst);

        let text = resp.content.unwrap_or_default();
        let mut out = CreateMessageResult::new(
            SamplingMessage::assistant_text(text),
            cfg.default_model.clone(),
        );
        out.stop_reason = Some(String::from(CreateMessageResult::STOP_REASON_END_TURN));
        Ok(out)
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, McpProtocolError> {
        let Some(handler) = &self.elicitation else {
            return Ok(ElicitResult::new(ElicitationAction::Decline));
        };
        let req = match request {
            ElicitRequestParams::FormElicitationParams {
                message,
                requested_schema,
                ..
            } => ElicitationRequest {
                server_name: self.server_name.clone(),
                message,
                requested_schema: serde_json::to_value(requested_schema).ok(),
                url: None,
            },
            ElicitRequestParams::UrlElicitationParams { message, url, .. } => ElicitationRequest {
                server_name: self.server_name.clone(),
                message,
                requested_schema: None,
                url: Some(url),
            },
            _ => {
                return Ok(ElicitResult::new(ElicitationAction::Decline));
            }
        };
        let decision = handler.elicit(req).await;
        match decision {
            ElicitationResponse::Accept(Some(content)) => {
                Ok(ElicitResult::new(ElicitationAction::Accept).with_content(content))
            }
            ElicitationResponse::Accept(None) => Ok(ElicitResult::new(ElicitationAction::Accept)),
            ElicitationResponse::Decline => Ok(ElicitResult::new(ElicitationAction::Decline)),
            ElicitationResponse::Cancel => Ok(ElicitResult::new(ElicitationAction::Cancel)),
        }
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
    service: Option<Arc<RunningService<RoleClient, RelegaMcpClientHandler>>>,
    tools: Vec<RmcpTool>,
    healthy: bool,
    last_error: Option<String>,
}

/// Pool of connected external MCP servers bridging Tools, Resources, Prompts, opt-in Sampling,
/// and HITL Elicitation into `relega_agent`.
pub struct McpClientPool {
    servers: RwLock<BTreeMap<String, Arc<ConnectedServer>>>,
    credentials: Arc<dyn CredentialProvider>,
    sampling: Option<Arc<McpSamplingConfig>>,
    elicitation: Option<Arc<dyn McpElicitationHandler>>,
}

impl Default for McpClientPool {
    fn default() -> Self {
        Self::new()
    }
}

impl McpClientPool {
    /// Create an empty pool using [`NoCredentials`] with Sampling and Elicitation disabled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            servers: RwLock::new(BTreeMap::new()),
            credentials: Arc::new(NoCredentials),
            sampling: None,
            elicitation: None,
        }
    }

    /// Attach a per-user [`CredentialProvider`] resolved strictly at tool-execution time.
    #[must_use]
    pub fn with_credential_provider(mut self, provider: Arc<dyn CredentialProvider>) -> Self {
        self.credentials = provider;
        self
    }

    /// Opt in to allowlist- and budget-capped MCP Sampling (`sampling/createMessage`).
    #[must_use]
    pub fn with_sampling(mut self, sampling: Arc<McpSamplingConfig>) -> Self {
        self.sampling = Some(sampling);
        self
    }

    /// Attach an [`McpElicitationHandler`] (for example [`HumanBridgeElicitationAdapter`])
    /// to resolve server-initiated MCP Elicitation requests via HITL cards.
    #[must_use]
    pub fn with_elicitation_handler(mut self, handler: Arc<dyn McpElicitationHandler>) -> Self {
        self.elicitation = Some(handler);
        self
    }

    fn handler_for(&self, server_name: &str) -> RelegaMcpClientHandler {
        RelegaMcpClientHandler {
            server_name: server_name.to_owned(),
            sampling: self.sampling.clone(),
            elicitation: self.elicitation.clone(),
        }
    }

    fn connected_service(
        &self,
        server_name: &str,
    ) -> Result<Arc<RunningService<RoleClient, RelegaMcpClientHandler>>, McpError> {
        let guard = self.servers.read().unwrap_or_else(PoisonError::into_inner);
        let Some(srv) = guard.get(server_name) else {
            return Err(McpError::NotFound(format!(
                "MCP server `{server_name}` is not registered"
            )));
        };
        srv.service.clone().ok_or_else(|| {
            McpError::Transport(format!("MCP server `{server_name}` is disconnected"))
        })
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
        let handler = self.handler_for(&name);
        let service = handler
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

    /// List all MCP Resources advertised by `server_name`.
    pub async fn list_resources(&self, server_name: &str) -> Result<Vec<Resource>, McpError> {
        let svc = self.connected_service(server_name)?;
        svc.list_all_resources()
            .await
            .map_err(|err| McpError::Protocol(format!("list resources `{server_name}`: {err}")))
    }

    /// List all RFC 6570 MCP Resource Templates advertised by `server_name`.
    pub async fn list_resource_templates(
        &self,
        server_name: &str,
    ) -> Result<Vec<ResourceTemplate>, McpError> {
        let svc = self.connected_service(server_name)?;
        let res = svc.list_resource_templates(None).await.map_err(|err| {
            McpError::Protocol(format!("list resource templates `{server_name}`: {err}"))
        })?;
        Ok(res.resource_templates)
    }

    /// Read an MCP Resource by `uri` from `server_name`.
    pub async fn read_resource(
        &self,
        server_name: &str,
        uri: &str,
    ) -> Result<ReadResourceResult, McpError> {
        let svc = self.connected_service(server_name)?;
        svc.read_resource(ReadResourceRequestParams::new(uri))
            .await
            .map_err(|err| McpError::Protocol(format!("read resource `{uri}`: {err}")))
    }

    /// Read an MCP Resource and concatenate its textual content blocks.
    pub async fn read_resource_text(
        &self,
        server_name: &str,
        uri: &str,
    ) -> Result<String, McpError> {
        let result = self.read_resource(server_name, uri).await?;
        let mut parts = Vec::new();
        for content in result.contents {
            match content {
                ResourceContents::TextResourceContents { text, .. } => parts.push(text),
                ResourceContents::BlobResourceContents { blob, .. } => {
                    parts.push(format!("[blob: {} bytes base64]", blob.len()));
                }
                _ => parts.push(String::from("[resource]")),
            }
        }
        Ok(parts.join("\n"))
    }

    /// List all MCP Prompts advertised by `server_name`.
    pub async fn list_prompts(&self, server_name: &str) -> Result<Vec<Prompt>, McpError> {
        let svc = self.connected_service(server_name)?;
        svc.list_all_prompts()
            .await
            .map_err(|err| McpError::Protocol(format!("list prompts `{server_name}`: {err}")))
    }

    /// Render an MCP Prompt by name and arguments from `server_name`.
    pub async fn get_prompt(
        &self,
        server_name: &str,
        prompt_name: &str,
        arguments: Option<Map<String, Value>>,
    ) -> Result<GetPromptResult, McpError> {
        let svc = self.connected_service(server_name)?;
        let mut params = GetPromptRequestParams::new(prompt_name);
        params.arguments = arguments;
        svc.get_prompt(params)
            .await
            .map_err(|err| McpError::Protocol(format!("get prompt `{prompt_name}`: {err}")))
    }

    /// Fetch an MCP Prompt and convert its messages directly into `relega_agent::ChatMessage`s.
    pub async fn get_prompt_messages(
        &self,
        server_name: &str,
        prompt_name: &str,
        arguments: Option<Map<String, Value>>,
    ) -> Result<Vec<ChatMessage>, McpError> {
        let prompt = self.get_prompt(server_name, prompt_name, arguments).await?;
        let mut out = Vec::with_capacity(prompt.messages.len());
        for msg in prompt.messages {
            let text = render_mcp_content(&[msg.content]);
            match msg.role {
                Role::User => out.push(ChatMessage::user(text)),
                Role::Assistant => out.push(ChatMessage::assistant_text(text)),
            }
        }
        Ok(out)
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
                    handler_template: self.handler_for(&server.config.name),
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
    shared_service: Option<Arc<RunningService<RoleClient, RelegaMcpClientHandler>>>,
    credentials: Arc<dyn CredentialProvider>,
    handler_template: RelegaMcpClientHandler,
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
            let svc = self
                .handler_template
                .clone()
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

fn render_sampling_content(content: &SamplingContent<SamplingMessageContentBlock>) -> String {
    match content {
        SamplingContent::Single(block) => render_sampling_block(block),
        SamplingContent::Multiple(blocks) => blocks
            .iter()
            .map(render_sampling_block)
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn render_sampling_block(block: &SamplingMessageContentBlock) -> String {
    match block {
        SamplingMessageContentBlock::Text(t) => t.text.clone(),
        SamplingMessageContentBlock::Image(img) => format!("[image: {}]", img.mime_type),
        SamplingMessageContentBlock::Audio(aud) => format!("[audio: {}]", aud.mime_type),
        SamplingMessageContentBlock::ToolUse(tu) => format!("[tool_use: {}]", tu.name),
        SamplingMessageContentBlock::ToolResult(tr) => {
            format!("[tool_result: {}]", tr.tool_use_id)
        }
        _ => String::from("[content]"),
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
