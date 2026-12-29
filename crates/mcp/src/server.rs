//! Read-only-by-default MCP server (`RelegaMcpServer`) over Axum Streamable HTTP and stdio,
//! exposing `relega_inspect_actor` (secret-redacted), `relega_ask_human` (HITL card + timeout),
//! `relega_notify` (`OmniRuntime::push`), and custom user-registered actor tools.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::future::{Future, ready};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::header::AUTHORIZATION;
use axum::http::{Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::any_service;
use relega_omni::{
    ChannelOptions, OmniActor, OmniChannel, OmniKey, OmniReply, OmniRichText, OmniRuntime,
    PushTarget,
};
use relega_storage::KeyValueStore;
use rmcp::ErrorData as McpProtocolError;
use rmcp::ServerHandler;
use rmcp::ServiceExt as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer, RunningService};
use rmcp::transport::IntoTransport;
use rmcp::transport::io::stdio;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::time::timeout;
use tracing::{info, warn};

use crate::McpError;
use crate::auth::{McpFuture, McpServerAuth, redact_sensitive_json};

/// Built-in read-only tool reading redacted actor state.
pub const TOOL_INSPECT_ACTOR: &str = "relega_inspect_actor";
/// Built-in HITL tool dispatching an approval/question card to a human on Telegram/Discord/Web.
pub const TOOL_ASK_HUMAN: &str = "relega_ask_human";
/// Built-in notification tool sending a proactive push via `OmniRuntime::push`.
pub const TOOL_NOTIFY: &str = "relega_notify";

/// Request payload forwarded to [`HumanBridge`] by `relega_ask_human`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanQuestionRequest {
    /// Target actor or account key (e.g. `"acc:alice"` or `"tg:123:456"`).
    pub target_key: String,
    /// Prompt or confirmation text displayed to the human.
    pub prompt: String,
    /// Optional button choices rendered on the HITL card (defaults to `["Approve", "Reject"]`).
    #[serde(default)]
    pub choices: Vec<String>,
    /// Maximum seconds to wait before timing out.
    pub timeout_secs: u64,
}

/// Response returned from [`HumanBridge`] once the human answers (or rejects).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanQuestionResponse {
    /// True when the human approved or answered positively.
    pub approved: bool,
    /// Selected button choice or free-text answer.
    pub answer: String,
    /// Identity of the responding human (e.g. `"tg:42"`).
    pub answered_by: String,
}

/// Bridge allowing `relega_ask_human` to dispatch HITL cards to real Relega channels and await
/// a human response.
pub trait HumanBridge: Send + Sync {
    /// Dispatch a HITL card/prompt to a human and await their response.
    fn ask_human(
        &self,
        request: HumanQuestionRequest,
    ) -> McpFuture<'_, Result<HumanQuestionResponse, McpError>>;
}

/// Request payload forwarded to [`NotifyBridge`] by `relega_notify`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyRequest {
    /// Target actor or linked account key.
    pub target_key: String,
    /// Plaintext / Markdown message body to send.
    pub message: String,
    /// Delivery policy (`"last_active"`, `"all_linked"`, `"telegram"`, `"discord"`, `"web"`).
    #[serde(default)]
    pub target: Option<String>,
}

/// Delivery receipt returned by [`NotifyBridge`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyResult {
    /// Number of channel peers notified.
    pub delivered_count: usize,
    /// Human-readable delivery summary.
    pub detail: String,
}

/// Bridge allowing `relega_notify` to send proactive push notifications into Relega channels.
pub trait NotifyBridge: Send + Sync {
    /// Deliver a proactive notification to the target user/channel.
    fn notify(&self, request: NotifyRequest) -> McpFuture<'_, Result<NotifyResult, McpError>>;
}

/// Ready-to-use [`NotifyBridge`] backed directly by an [`OmniRuntime`].
pub struct OmniRuntimeNotifyBridge<A, St> {
    runtime: Arc<OmniRuntime<A, St>>,
}

impl<A, St> OmniRuntimeNotifyBridge<A, St> {
    /// Wrap an [`OmniRuntime`] as a [`NotifyBridge`] for `relega_notify`.
    #[must_use]
    pub fn new(runtime: Arc<OmniRuntime<A, St>>) -> Self {
        Self { runtime }
    }
}

impl<A, St> NotifyBridge for OmniRuntimeNotifyBridge<A, St>
where
    A: OmniActor + 'static,
    St: KeyValueStore + Clone + 'static,
{
    fn notify(&self, request: NotifyRequest) -> McpFuture<'_, Result<NotifyResult, McpError>> {
        Box::pin(async move {
            let key = parse_omni_key(&request.target_key);
            let policy = match request.target.as_deref().unwrap_or("last_active") {
                "all_linked" => PushTarget::AllLinked,
                "telegram" => PushTarget::Specific {
                    channel: OmniChannel::Telegram,
                },
                "discord" => PushTarget::Specific {
                    channel: OmniChannel::Discord,
                },
                "web" => PushTarget::Specific {
                    channel: OmniChannel::Web,
                },
                _ => PushTarget::LastActive,
            };
            let reply = OmniReply::Text {
                text: OmniRichText::plain(request.message),
                options: ChannelOptions::default(),
            };
            let delivered = self
                .runtime
                .push(key, policy, vec![reply])
                .await
                .map_err(|err| McpError::Transport(err.to_string()))?;
            Ok(NotifyResult {
                delivered_count: delivered.len(),
                detail: format!("delivered to {} peer(s)", delivered.len()),
            })
        })
    }
}

/// Read-only bridge allowing `relega_inspect_actor` to fetch raw JSON state for an actor key.
///
/// [`RelegaMcpServer`] ALWAYS runs [`redact_sensitive_json`] on the returned JSON before
/// transmitting it to any MCP client.
pub trait ActorInspectBridge: Send + Sync {
    /// Fetch the JSON state snapshot for `actor_key` (or `Ok(None)` if not found).
    fn read_actor_state<'a>(
        &'a self,
        actor_key: &'a str,
    ) -> McpFuture<'a, Result<Option<Value>, McpError>>;
}

/// Metadata for a custom user-registered actor tool exposed by [`RelegaMcpServer`].
#[derive(Clone, Debug)]
pub struct McpActorToolSpec {
    /// Unique MCP tool name.
    pub name: String,
    /// Human-readable description shown to external LLM clients.
    pub description: String,
    /// JSON Schema (`type: "object"`) describing tool arguments.
    pub input_schema: Value,
    /// True when the tool is strictly read-only and allowed even when `allow_mutations == false`.
    pub read_only: bool,
}

/// Async handler type for custom actor tools registered on [`RelegaMcpServer`].
pub type McpActorToolHandler =
    Arc<dyn Fn(Value) -> McpFuture<'static, Result<Value, McpError>> + Send + Sync>;

/// Custom actor tool registered on [`RelegaMcpServer`].
#[derive(Clone)]
pub struct McpActorTool {
    /// Tool descriptor & read-only flag.
    pub spec: McpActorToolSpec,
    /// Execution callback.
    pub handler: McpActorToolHandler,
}

/// Configuration for [`RelegaMcpServer`].
#[derive(Clone, Debug)]
pub struct McpServerConfig {
    /// Advertised MCP server name.
    pub server_name: String,
    /// Advertised MCP server version.
    pub server_version: String,
    /// HTTP Bearer/OAuth authentication policy (required for Streamable HTTP).
    pub auth: McpServerAuth,
    /// Allow mutating/outbound tools (`relega_notify`, `relega_ask_human`, mutating custom tools).
    /// Defaults to **`false`** (read-only by default!).
    pub allow_mutations: bool,
    /// Optional override permitting `relega_ask_human` even when general mutations are disabled.
    pub allow_ask_human: bool,
    /// Default timeout in seconds for `relega_ask_human`.
    pub default_human_timeout_secs: u64,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            server_name: String::from("relega-mcp"),
            server_version: String::from(env!("CARGO_PKG_VERSION")),
            auth: McpServerAuth::AllowUnauthenticated,
            allow_mutations: false,
            allow_ask_human: false,
            default_human_timeout_secs: 120,
        }
    }
}

impl McpServerConfig {
    /// Configure constant-time static Bearer token authentication.
    #[must_use]
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.auth = McpServerAuth::bearer(token);
        self
    }

    /// Configure a custom `OAuth2` / JWT validator.
    #[must_use]
    pub fn with_auth(mut self, auth: McpServerAuth) -> Self {
        self.auth = auth;
        self
    }

    /// Explicitly enable or disable mutating tools (`false` by default).
    #[must_use]
    pub const fn allow_mutations(mut self, allow: bool) -> Self {
        self.allow_mutations = allow;
        self
    }

    /// Explicitly enable or disable `relega_ask_human` independently of `allow_mutations`.
    #[must_use]
    pub const fn allow_ask_human(mut self, allow: bool) -> Self {
        self.allow_ask_human = allow;
        self
    }
}

/// Relega MCP server exposing built-in actor inspection, HITL human prompts, proactive
/// notifications, and custom actor tools over Streamable HTTP (Axum) and stdio.
#[derive(Clone)]
pub struct RelegaMcpServer {
    config: McpServerConfig,
    inspector: Option<Arc<dyn ActorInspectBridge>>,
    human: Option<Arc<dyn HumanBridge>>,
    notifier: Option<Arc<dyn NotifyBridge>>,
    custom_tools: Arc<BTreeMap<String, McpActorTool>>,
}

impl RelegaMcpServer {
    /// Create a new read-only-by-default [`RelegaMcpServer`].
    #[must_use]
    pub fn new(config: McpServerConfig) -> Self {
        Self {
            config,
            inspector: None,
            human: None,
            notifier: None,
            custom_tools: Arc::new(BTreeMap::new()),
        }
    }

    /// Attach an [`ActorInspectBridge`] powering `relega_inspect_actor`.
    #[must_use]
    pub fn with_inspector(mut self, bridge: Arc<dyn ActorInspectBridge>) -> Self {
        self.inspector = Some(bridge);
        self
    }

    /// Attach a [`HumanBridge`] powering `relega_ask_human`.
    #[must_use]
    pub fn with_human_bridge(mut self, bridge: Arc<dyn HumanBridge>) -> Self {
        self.human = Some(bridge);
        self
    }

    /// Attach a [`NotifyBridge`] powering `relega_notify`.
    #[must_use]
    pub fn with_notify_bridge(mut self, bridge: Arc<dyn NotifyBridge>) -> Self {
        self.notifier = Some(bridge);
        self
    }

    /// Register a custom actor tool exposed to external MCP clients.
    #[must_use]
    pub fn register_tool<F, Fut>(mut self, spec: McpActorToolSpec, handler: F) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, McpError>> + Send + 'static,
    {
        let mut map = (*self.custom_tools).clone();
        let name = spec.name.clone();
        map.insert(
            name,
            McpActorTool {
                spec,
                handler: Arc::new(move |args| Box::pin(handler(args))),
            },
        );
        self.custom_tools = Arc::new(map);
        self
    }

    /// Build an Axum [`Router`] serving Streamable HTTP MCP at `mount_path` (e.g. `"/mcp"`)
    /// behind constant-time Bearer / `OAuth2` authentication (`401 Unauthorized` on failure).
    pub fn axum_router(&self, mount_path: &str) -> Router {
        let server = self.clone();
        let auth = self.config.auth.clone();
        let service = StreamableHttpService::new(
            move || Ok(server.clone()),
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default(),
        );
        let path = if mount_path.starts_with('/') {
            mount_path.to_owned()
        } else {
            format!("/{mount_path}")
        };
        Router::new()
            .route(&path, any_service(service))
            .layer(middleware::from_fn(
                move |req: Request<Body>, next: Next| {
                    let auth = auth.clone();
                    async move { bearer_auth_middleware(auth, req, next).await }
                },
            ))
    }

    /// Serve this MCP server over standard input/output (`stdio`).
    pub async fn serve_stdio(self) -> Result<(), McpError> {
        let service = self
            .serve(stdio())
            .await
            .map_err(|err| McpError::Transport(format!("serve stdio: {err}")))?;
        let _ = service
            .waiting()
            .await
            .map_err(|err| McpError::Transport(format!("stdio server wait: {err}")))?;
        Ok(())
    }

    /// Serve this MCP server over any custom `rmcp` transport (such as `tokio::io::duplex`).
    pub async fn serve_transport<T, E, A>(
        self,
        transport: T,
    ) -> Result<RunningService<RoleServer, Self>, McpError>
    where
        T: IntoTransport<RoleServer, E, A>,
        E: StdError + Send + Sync + 'static,
    {
        self.serve(transport)
            .await
            .map_err(|err| McpError::Transport(format!("serve transport: {err}")))
    }

    fn build_tool_list(&self) -> Vec<Tool> {
        let mut tools = Vec::new();

        if self.inspector.is_some() {
            tools.push(make_tool(
                TOOL_INSPECT_ACTOR,
                "Read the current state of a Relega actor with automatic secret redaction (read-only).",
                json!({
                    "type": "object",
                    "properties": {
                        "actor_key": { "type": "string", "description": "Canonical actor or linked account key" }
                    },
                    "required": ["actor_key"]
                }),
                true,
                false,
            ));
        }

        if self.human.is_some() {
            tools.push(make_tool(
                TOOL_ASK_HUMAN,
                "Send an @rev-protected HITL confirmation or question card to a human on Telegram/Discord/Web and wait for their answer.",
                json!({
                    "type": "object",
                    "properties": {
                        "target_key": { "type": "string" },
                        "prompt": { "type": "string" },
                        "choices": { "type": "array", "items": { "type": "string" } },
                        "timeout_secs": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["target_key", "prompt"]
                }),
                false,
                false,
            ));
        }

        if self.notifier.is_some() {
            tools.push(make_tool(
                TOOL_NOTIFY,
                "Send a proactive notification to a user's linked Telegram/Discord/Web channel via OmniRuntime::push.",
                json!({
                    "type": "object",
                    "properties": {
                        "target_key": { "type": "string" },
                        "message": { "type": "string" },
                        "target": { "type": "string", "enum": ["last_active", "all_linked", "telegram", "discord", "web"] }
                    },
                    "required": ["target_key", "message"]
                }),
                false,
                false,
            ));
        }

        for custom in self.custom_tools.values() {
            tools.push(make_tool(
                &custom.spec.name,
                &custom.spec.description,
                custom.spec.input_schema.clone(),
                custom.spec.read_only,
                !custom.spec.read_only,
            ));
        }

        tools
    }

    #[expect(
        clippy::too_many_lines,
        reason = "centralized MCP tool dispatcher enforcing read-only mode, secret redaction, and HITL timeouts"
    )]
    async fn dispatch_tool(
        &self,
        name: &str,
        args: Value,
    ) -> Result<CallToolResult, McpProtocolError> {
        match name {
            TOOL_INSPECT_ACTOR => {
                let Some(inspector) = &self.inspector else {
                    return Err(McpProtocolError::invalid_params(
                        "relega_inspect_actor is not configured",
                        None,
                    ));
                };
                let actor_key = args
                    .get("actor_key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        McpProtocolError::invalid_params("missing string `actor_key`", None)
                    })?;
                let mut state = inspector
                    .read_actor_state(actor_key)
                    .await
                    .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?
                    .unwrap_or(Value::Null);
                redact_sensitive_json(&mut state);
                let payload = json!({
                    "actor_key": actor_key,
                    "found": !state.is_null(),
                    "state": state,
                });
                Ok(CallToolResult::success(vec![ContentBlock::text(
                    payload.to_string(),
                )]))
            }
            TOOL_ASK_HUMAN => {
                if !self.config.allow_mutations && !self.config.allow_ask_human {
                    warn!("denied relega_ask_human: MCP server is read-only");
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        McpError::ReadOnlyDenied(String::from(TOOL_ASK_HUMAN)).to_string(),
                    )]));
                }
                let Some(human) = &self.human else {
                    return Err(McpProtocolError::invalid_params(
                        "relega_ask_human bridge is not configured",
                        None,
                    ));
                };
                let target_key = args
                    .get("target_key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        McpProtocolError::invalid_params("missing string `target_key`", None)
                    })?
                    .to_owned();
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        McpProtocolError::invalid_params("missing string `prompt`", None)
                    })?
                    .to_owned();
                let choices = args
                    .get("choices")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| vec![String::from("Approve"), String::from("Reject")]);
                let timeout_secs = args
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .unwrap_or(self.config.default_human_timeout_secs)
                    .max(1);
                let req = HumanQuestionRequest {
                    target_key,
                    prompt,
                    choices,
                    timeout_secs,
                };
                let resp =
                    match timeout(Duration::from_secs(timeout_secs), human.ask_human(req)).await {
                        Ok(Ok(ans)) => ans,
                        Ok(Err(err)) => {
                            return Ok(CallToolResult::error(vec![ContentBlock::text(
                                err.to_string(),
                            )]));
                        }
                        Err(_) => {
                            return Ok(CallToolResult::error(vec![ContentBlock::text(
                                McpError::TimedOut(format!("no response within {timeout_secs}s"))
                                    .to_string(),
                            )]));
                        }
                    };
                let body = serde_json::to_string(&resp)
                    .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
                Ok(CallToolResult::success(vec![ContentBlock::text(body)]))
            }
            TOOL_NOTIFY => {
                if !self.config.allow_mutations {
                    warn!("denied relega_notify: MCP server is read-only");
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        McpError::ReadOnlyDenied(String::from(TOOL_NOTIFY)).to_string(),
                    )]));
                }
                let Some(notifier) = &self.notifier else {
                    return Err(McpProtocolError::invalid_params(
                        "relega_notify bridge is not configured",
                        None,
                    ));
                };
                let req: NotifyRequest = serde_json::from_value(args).map_err(|err| {
                    McpProtocolError::invalid_params(format!("invalid notify args: {err}"), None)
                })?;
                let res = notifier
                    .notify(req)
                    .await
                    .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
                let body = serde_json::to_string(&res)
                    .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
                Ok(CallToolResult::success(vec![ContentBlock::text(body)]))
            }
            other => {
                let Some(custom) = self.custom_tools.get(other) else {
                    return Err(McpProtocolError::invalid_params(
                        format!("unknown MCP tool `{other}`"),
                        None,
                    ));
                };
                if !custom.spec.read_only && !self.config.allow_mutations {
                    warn!(tool = %other, "denied custom mutating tool: MCP server is read-only");
                    return Ok(CallToolResult::error(vec![ContentBlock::text(
                        McpError::ReadOnlyDenied(other.to_owned()).to_string(),
                    )]));
                }
                match (custom.handler)(args).await {
                    Ok(mut val) => {
                        redact_sensitive_json(&mut val);
                        Ok(CallToolResult::success(vec![ContentBlock::text(
                            val.to_string(),
                        )]))
                    }
                    Err(err) => Ok(CallToolResult::error(vec![ContentBlock::text(
                        err.to_string(),
                    )])),
                }
            }
        }
    }
}

impl ServerHandler for RelegaMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default();
        info.server_info = Implementation::new(
            self.config.server_name.clone(),
            self.config.server_version.clone(),
        );
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, McpProtocolError>> + Send + '_ {
        ready(Ok(ListToolsResult::with_all_items(self.build_tool_list())))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpProtocolError> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        info!(tool = %request.name, "MCP server call_tool");
        Ok(self
            .dispatch_tool(request.name.as_ref(), args)
            .await?
            .into())
    }
}

async fn bearer_auth_middleware(auth: McpServerAuth, req: Request<Body>, next: Next) -> Response {
    let header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if let Err(err) = auth.verify_authorization(header).await {
        warn!(error = %err, "rejected unauthenticated MCP HTTP request");
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    next.run(req).await
}

fn make_tool(
    name: &str,
    description: &str,
    schema: Value,
    read_only: bool,
    destructive: bool,
) -> Tool {
    let map: Map<String, Value> = match schema {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let mut tool = Tool::new(name.to_owned(), description.to_owned(), Arc::new(map));
    tool.annotations = Some(
        ToolAnnotations::new()
            .read_only(read_only)
            .destructive(destructive),
    );
    tool
}

fn parse_omni_key(raw: &str) -> OmniKey {
    if let Some(acc) = raw.strip_prefix("acc:") {
        OmniKey::LinkedAccount(acc.to_owned())
    } else if let Some(rest) = raw.strip_prefix("tg:") {
        OmniKey::PerChannel {
            channel: relega_omni::OmniChannel::Telegram,
            scope: rest.to_owned(),
        }
    } else if let Some(rest) = raw.strip_prefix("dc:") {
        OmniKey::PerChannel {
            channel: relega_omni::OmniChannel::Discord,
            scope: rest.to_owned(),
        }
    } else {
        OmniKey::LinkedAccount(raw.to_owned())
    }
}
