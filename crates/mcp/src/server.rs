//! Read-only-by-default MCP server (`RelegaMcpServer`) over Axum Streamable HTTP and stdio,
//! exposing:
//! - Tools: `relega_inspect_actor` (secret-redacted), `relega_ask_human` (HITL card + timeout),
//!   `relega_notify` (`OmniRuntime::push`), custom actor tools, and peer-aware tools able to
//!   invoke client-side MCP Elicitation and Sampling.
//! - Resources & Subscriptions: built-in `relega://actors/{key}` read-only secret-redacted
//!   actor snapshots plus custom static/template resources.
//! - Prompts: user-registered reusable MCP prompt templates (`prompts/list`, `prompts/get`).
//! - OAuth 2.1 RFC 9728: automatic `GET /.well-known/oauth-protected-resource` metadata and
//!   `WWW-Authenticate: Bearer resource_metadata="..."` challenges on `401 Unauthorized`.

#![expect(
    deprecated,
    reason = "rmcp 3.17 marks MCP 2025-11-25 Sampling and legacy resources/subscribe deprecated per SEP-2577 while still providing full support"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error as StdError;
use std::future::{Future, ready};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any_service, get};
use relega_omni::{
    ChannelOptions, OmniActor, OmniChannel, OmniKey, OmniReply, OmniRichText, OmniRuntime,
    PushTarget,
};
use relega_storage::KeyValueStore;
use rmcp::ErrorData as McpProtocolError;
use rmcp::ServerHandler;
use rmcp::ServiceExt as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    CreateMessageRequestParams, CreateMessageResult, ElicitRequestParams, ElicitResult,
    ElicitationSchema, GetPromptRequestParams, GetPromptResponse, GetPromptResult, Implementation,
    ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, Prompt, PromptArgument, PromptMessage, ProtocolVersion,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate, Role, ServerCapabilities, ServerConfig,
    SubscribeRequestParams, Tool, ToolAnnotations, UnsubscribeRequestParams,
};
use rmcp::service::{Peer, RequestContext, RoleServer, RunningService};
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
use crate::oauth::{OAuthProtectedResourceMetadata, WELL_KNOWN_OAUTH_PROTECTED_RESOURCE};

/// Built-in read-only tool reading redacted actor state.
pub const TOOL_INSPECT_ACTOR: &str = "relega_inspect_actor";
/// Built-in HITL tool dispatching an approval/question card to a human on Telegram/Discord/Web.
pub const TOOL_ASK_HUMAN: &str = "relega_ask_human";
/// Built-in notification tool sending a proactive push via `OmniRuntime::push`.
pub const TOOL_NOTIFY: &str = "relega_notify";
/// Built-in MCP URI template exposing read-only, secret-redacted actor snapshots.
pub const ACTOR_RESOURCE_URI_PREFIX: &str = "relega://actors/";
/// Built-in RFC 6570 URI template for actor state resources.
pub const ACTOR_RESOURCE_URI_TEMPLATE: &str = "relega://actors/{key}";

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

/// Bridge allowing `relega_ask_human` (and client elicitation adapters) to dispatch HITL cards
/// to real Relega channels and await a human response.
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
                "last_active" | "" => PushTarget::LastActive,
                channel_name => PushTarget::Specific {
                    channel: OmniChannel::new(channel_name),
                },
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

/// Read-only bridge allowing `relega_inspect_actor` and `relega://actors/{key}` MCP resources
/// to fetch raw JSON state for an actor key.
///
/// [`RelegaMcpServer`] ALWAYS runs [`redact_sensitive_json`] on the returned JSON before
/// transmitting it to any MCP client.
pub trait ActorInspectBridge: Send + Sync {
    /// Fetch the JSON state snapshot for `actor_key` (or `Ok(None)` if not found).
    fn read_actor_state<'a>(
        &'a self,
        actor_key: &'a str,
    ) -> McpFuture<'a, Result<Option<Value>, McpError>>;

    /// Optional listing of known actor keys advertised as `relega://actors/{key}` resources.
    fn list_actor_keys(&self) -> McpFuture<'_, Result<Vec<String>, McpError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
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

/// Active MCP session context passed to peer-aware server tools, enabling bidirectional
/// server->client MCP Elicitation and Sampling during a tool call.
#[derive(Clone)]
pub struct PeerToolContext {
    peer: Peer<RoleServer>,
}

impl PeerToolContext {
    /// Request structured user input from the connected MCP client via MCP Elicitation (form mode).
    pub async fn elicit_form(
        &self,
        message: impl Into<String>,
        requested_schema: ElicitationSchema,
    ) -> Result<ElicitResult, McpError> {
        let params = ElicitRequestParams::FormElicitationParams {
            meta: None,
            message: message.into(),
            requested_schema,
        };
        self.peer
            .create_elicitation(params)
            .await
            .map_err(|err| McpError::Protocol(format!("MCP elicitation failed: {err}")))
    }

    /// Request an LLM completion from the connected MCP client via MCP Sampling
    /// (`sampling/createMessage`). Only succeeds if the client explicitly enabled Sampling.
    pub async fn request_sampling(
        &self,
        params: CreateMessageRequestParams,
    ) -> Result<CreateMessageResult, McpError> {
        self.peer
            .create_message(params)
            .await
            .map_err(|err| McpError::Protocol(format!("MCP sampling failed: {err}")))
    }
}

/// Async handler type for custom actor tools registered on [`RelegaMcpServer`].
pub type McpActorToolHandler =
    Arc<dyn Fn(Value) -> McpFuture<'static, Result<Value, McpError>> + Send + Sync>;

/// Async handler type for peer-aware custom tools that can invoke Elicitation or Sampling.
pub type McpPeerToolHandler = Arc<
    dyn Fn(Value, PeerToolContext) -> McpFuture<'static, Result<Value, McpError>> + Send + Sync,
>;

/// Custom actor tool registered on [`RelegaMcpServer`].
#[derive(Clone)]
pub struct McpActorTool {
    /// Tool descriptor & read-only flag.
    pub spec: McpActorToolSpec,
    /// Execution callback.
    pub handler: McpActorToolHandler,
}

#[derive(Clone)]
struct McpPeerTool {
    spec: McpActorToolSpec,
    handler: McpPeerToolHandler,
}

/// Descriptor for a custom static MCP Resource registered on [`RelegaMcpServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpResourceSpec {
    /// Resource URI (e.g. `"relega://docs/runbook"`).
    pub uri: String,
    /// Programmatic resource name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Optional MIME type (defaults to `"text/plain"`).
    pub mime_type: Option<String>,
}

/// Descriptor for a custom RFC 6570 MCP Resource Template registered on [`RelegaMcpServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpResourceTemplateSpec {
    /// RFC 6570 URI template (e.g. `"relega://orders/{id}"`).
    pub uri_template: String,
    /// Programmatic template name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Optional uniform MIME type.
    pub mime_type: Option<String>,
}

/// Async handler resolving a resource URI to text content.
pub type McpResourceHandler =
    Arc<dyn Fn(String) -> McpFuture<'static, Result<String, McpError>> + Send + Sync>;

#[derive(Clone)]
struct RegisteredResource {
    spec: McpResourceSpec,
    handler: McpResourceHandler,
}

#[derive(Clone)]
struct RegisteredResourceTemplate {
    spec: McpResourceTemplateSpec,
    prefix: String,
    handler: McpResourceHandler,
}

/// Argument metadata for an MCP Prompt registered on [`RelegaMcpServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpPromptArgument {
    /// Argument key name.
    pub name: String,
    /// Optional human-readable description.
    pub description: Option<String>,
    /// Whether this argument is required.
    pub required: bool,
}

/// Descriptor for an MCP Prompt registered on [`RelegaMcpServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpPromptSpec {
    /// Unique prompt name.
    pub name: String,
    /// Optional description.
    pub description: Option<String>,
    /// Accepted prompt arguments.
    pub arguments: Vec<McpPromptArgument>,
}

/// Rendered message returned by an MCP Prompt handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpPromptMessage {
    /// Role (`"user"` or `"assistant"`).
    pub role: String,
    /// Message text body.
    pub content: String,
}

impl McpPromptMessage {
    /// Construct a user-role prompt message.
    #[must_use]
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: String::from("user"),
            content: content.into(),
        }
    }

    /// Construct an assistant-role prompt message.
    #[must_use]
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: String::from("assistant"),
            content: content.into(),
        }
    }
}

/// Async handler rendering an MCP Prompt from arguments into [`McpPromptMessage`]s.
pub type McpPromptHandler = Arc<
    dyn Fn(Map<String, Value>) -> McpFuture<'static, Result<Vec<McpPromptMessage>, McpError>>
        + Send
        + Sync,
>;

#[derive(Clone)]
struct RegisteredPrompt {
    spec: McpPromptSpec,
    handler: McpPromptHandler,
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
    /// Optional RFC 9728 OAuth 2.1 Protected Resource Metadata advertised at
    /// `GET /.well-known/oauth-protected-resource` and in `401 WWW-Authenticate`.
    pub oauth_metadata: Option<OAuthProtectedResourceMetadata>,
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
            oauth_metadata: None,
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

    /// Advertise RFC 9728 OAuth 2.1 Protected Resource Metadata on HTTP routers.
    #[must_use]
    pub fn with_oauth_metadata(mut self, metadata: OAuthProtectedResourceMetadata) -> Self {
        self.oauth_metadata = Some(metadata);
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
/// notifications, custom/peer-aware tools, Resources (`relega://actors/{key}`), Prompts,
/// and RFC 9728 OAuth 2.1 metadata over Streamable HTTP (Axum) and stdio.
#[derive(Clone)]
pub struct RelegaMcpServer {
    config: McpServerConfig,
    inspector: Option<Arc<dyn ActorInspectBridge>>,
    human: Option<Arc<dyn HumanBridge>>,
    notifier: Option<Arc<dyn NotifyBridge>>,
    custom_tools: Arc<BTreeMap<String, McpActorTool>>,
    peer_tools: Arc<BTreeMap<String, McpPeerTool>>,
    resources: Arc<BTreeMap<String, RegisteredResource>>,
    resource_templates: Arc<Vec<RegisteredResourceTemplate>>,
    prompts: Arc<BTreeMap<String, RegisteredPrompt>>,
    subscriptions: Arc<RwLock<BTreeSet<String>>>,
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
            peer_tools: Arc::new(BTreeMap::new()),
            resources: Arc::new(BTreeMap::new()),
            resource_templates: Arc::new(Vec::new()),
            prompts: Arc::new(BTreeMap::new()),
            subscriptions: Arc::new(RwLock::new(BTreeSet::new())),
        }
    }

    /// Attach an [`ActorInspectBridge`] powering `relega_inspect_actor` and `relega://actors/{key}`.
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

    /// Register a custom peer-aware tool that can invoke client-side MCP Elicitation or Sampling.
    #[must_use]
    pub fn register_peer_tool<F, Fut>(mut self, spec: McpActorToolSpec, handler: F) -> Self
    where
        F: Fn(Value, PeerToolContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, McpError>> + Send + 'static,
    {
        let mut map = (*self.peer_tools).clone();
        let name = spec.name.clone();
        map.insert(
            name,
            McpPeerTool {
                spec,
                handler: Arc::new(move |args, ctx| Box::pin(handler(args, ctx))),
            },
        );
        self.peer_tools = Arc::new(map);
        self
    }

    /// Register a custom static read-only MCP Resource served by `resources/list` & `resources/read`.
    #[must_use]
    pub fn register_resource<F, Fut>(mut self, spec: McpResourceSpec, handler: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String, McpError>> + Send + 'static,
    {
        let mut map = (*self.resources).clone();
        let uri = spec.uri.clone();
        map.insert(
            uri,
            RegisteredResource {
                spec,
                handler: Arc::new(move |u| Box::pin(handler(u))),
            },
        );
        self.resources = Arc::new(map);
        self
    }

    /// Register a custom RFC 6570 MCP Resource Template matched by URI prefix before `{`.
    #[must_use]
    pub fn register_resource_template<F, Fut>(
        mut self,
        spec: McpResourceTemplateSpec,
        handler: F,
    ) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String, McpError>> + Send + 'static,
    {
        let mut list = (*self.resource_templates).clone();
        let prefix = spec
            .uri_template
            .split('{')
            .next()
            .unwrap_or(&spec.uri_template)
            .to_owned();
        list.push(RegisteredResourceTemplate {
            spec,
            prefix,
            handler: Arc::new(move |u| Box::pin(handler(u))),
        });
        self.resource_templates = Arc::new(list);
        self
    }

    /// Register a reusable MCP Prompt served by `prompts/list` and `prompts/get`.
    #[must_use]
    pub fn register_prompt<F, Fut>(mut self, spec: McpPromptSpec, handler: F) -> Self
    where
        F: Fn(Map<String, Value>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<McpPromptMessage>, McpError>> + Send + 'static,
    {
        let mut map = (*self.prompts).clone();
        let name = spec.name.clone();
        map.insert(
            name,
            RegisteredPrompt {
                spec,
                handler: Arc::new(move |args| Box::pin(handler(args))),
            },
        );
        self.prompts = Arc::new(map);
        self
    }

    /// Snapshot the set of currently subscribed resource URIs (for tests & resource notifications).
    #[must_use]
    pub fn subscribed_resources(&self) -> Vec<String> {
        self.subscriptions
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Build an Axum [`Router`] serving Streamable HTTP MCP at `mount_path` (e.g. `"/mcp"`)
    /// behind constant-time Bearer / OAuth 2.1 JWKS authentication (`401 Unauthorized` on failure).
    ///
    /// When [`McpServerConfig::oauth_metadata`] is set, this router ALSO exposes the public
    /// RFC 9728 discovery route `GET /.well-known/oauth-protected-resource` (without Bearer auth)
    /// and attaches `WWW-Authenticate: Bearer resource_metadata="..."` on `401` challenges.
    pub fn axum_router(&self, mount_path: &str) -> Router {
        let server = self.clone();
        let auth = self.config.auth.clone();
        let oauth_meta = self.config.oauth_metadata.clone();
        let www_auth_header = oauth_meta.as_ref().map(|meta| {
            let meta_url = derive_metadata_url(&meta.resource);
            meta.www_authenticate_header(&meta_url)
        });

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

        let protected =
            Router::new()
                .route(&path, any_service(service))
                .layer(middleware::from_fn(
                    move |req: Request<Body>, next: Next| {
                        let auth = auth.clone();
                        let www_auth = www_auth_header.clone();
                        async move { bearer_auth_middleware(auth, www_auth, req, next).await }
                    },
                ));

        if let Some(meta) = oauth_meta {
            let meta_arc = Arc::new(meta);
            let discovery = Router::new().route(
                WELL_KNOWN_OAUTH_PROTECTED_RESOURCE,
                get(move || {
                    let meta = Arc::clone(&meta_arc);
                    async move { axum::Json((*meta).clone()) }
                }),
            );
            protected.merge(discovery)
        } else {
            protected
        }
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

    fn has_resources(&self) -> bool {
        self.inspector.is_some()
            || !self.resources.is_empty()
            || !self.resource_templates.is_empty()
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

        for peer_tool in self.peer_tools.values() {
            tools.push(make_tool(
                &peer_tool.spec.name,
                &peer_tool.spec.description,
                peer_tool.spec.input_schema.clone(),
                peer_tool.spec.read_only,
                !peer_tool.spec.read_only,
            ));
        }

        tools
    }

    #[expect(
        clippy::too_many_lines,
        reason = "centralized MCP tool dispatcher enforcing read-only mode, secret redaction, HITL timeouts, and peer-aware tools"
    )]
    async fn dispatch_tool(
        &self,
        name: &str,
        args: Value,
        peer: Peer<RoleServer>,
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
                if let Some(custom) = self.custom_tools.get(other) {
                    if !custom.spec.read_only && !self.config.allow_mutations {
                        warn!(tool = %other, "denied custom mutating tool: MCP server is read-only");
                        return Ok(CallToolResult::error(vec![ContentBlock::text(
                            McpError::ReadOnlyDenied(other.to_owned()).to_string(),
                        )]));
                    }
                    return match (custom.handler)(args).await {
                        Ok(mut val) => {
                            redact_sensitive_json(&mut val);
                            Ok(CallToolResult::success(vec![ContentBlock::text(
                                val.to_string(),
                            )]))
                        }
                        Err(err) => Ok(CallToolResult::error(vec![ContentBlock::text(
                            err.to_string(),
                        )])),
                    };
                }
                if let Some(peer_tool) = self.peer_tools.get(other) {
                    if !peer_tool.spec.read_only && !self.config.allow_mutations {
                        warn!(tool = %other, "denied peer mutating tool: MCP server is read-only");
                        return Ok(CallToolResult::error(vec![ContentBlock::text(
                            McpError::ReadOnlyDenied(other.to_owned()).to_string(),
                        )]));
                    }
                    let ctx = PeerToolContext { peer };
                    return match (peer_tool.handler)(args, ctx).await {
                        Ok(mut val) => {
                            redact_sensitive_json(&mut val);
                            Ok(CallToolResult::success(vec![ContentBlock::text(
                                val.to_string(),
                            )]))
                        }
                        Err(err) => Ok(CallToolResult::error(vec![ContentBlock::text(
                            err.to_string(),
                        )])),
                    };
                }
                Err(McpProtocolError::invalid_params(
                    format!("unknown MCP tool `{other}`"),
                    None,
                ))
            }
        }
    }
}

impl ServerHandler for RelegaMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default();
        info.protocol_version = ProtocolVersion::V_2025_11_25;
        info.server_info = Implementation::new(
            self.config.server_name.clone(),
            self.config.server_version.clone(),
        );
        info.capabilities = match (self.has_resources(), !self.prompts.is_empty()) {
            (true, true) => ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_resources_subscribe()
                .enable_prompts()
                .build(),
            (true, false) => ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_resources_subscribe()
                .build(),
            (false, true) => ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
            (false, false) => ServerCapabilities::builder().enable_tools().build(),
        };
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
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpProtocolError> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        info!(tool = %request.name, "MCP server call_tool");
        Ok(self
            .dispatch_tool(request.name.as_ref(), args, context.peer)
            .await?
            .into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpProtocolError> {
        let mut items = Vec::new();
        for res in self.resources.values() {
            let mut item = Resource::new(res.spec.uri.clone(), res.spec.name.clone());
            if let Some(desc) = &res.spec.description {
                item = item.with_description(desc.clone());
            }
            if let Some(mt) = &res.spec.mime_type {
                item = item.with_mime_type(mt.clone());
            }
            items.push(item);
        }
        if let Some(inspector) = &self.inspector {
            let keys = inspector
                .list_actor_keys()
                .await
                .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
            for key in keys {
                let uri = format!("{ACTOR_RESOURCE_URI_PREFIX}{key}");
                items.push(
                    Resource::new(uri, format!("actor:{key}"))
                        .with_description(format!(
                            "Secret-redacted live snapshot for Relega actor `{key}`"
                        ))
                        .with_mime_type("application/json"),
                );
            }
        }
        Ok(ListResourcesResult::with_all_items(items))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourceTemplatesResult, McpProtocolError>> + Send + '_
    {
        let mut templates = Vec::new();
        if self.inspector.is_some() {
            templates.push(
                ResourceTemplate::new(ACTOR_RESOURCE_URI_TEMPLATE, "relega_actor_state")
                    .with_description(
                        "Read-only, secret-redacted JSON state of any Relega actor by key",
                    )
                    .with_mime_type("application/json"),
            );
        }
        for tmpl in self.resource_templates.iter() {
            let mut item =
                ResourceTemplate::new(tmpl.spec.uri_template.clone(), tmpl.spec.name.clone());
            if let Some(desc) = &tmpl.spec.description {
                item = item.with_description(desc.clone());
            }
            if let Some(mt) = &tmpl.spec.mime_type {
                item = item.with_mime_type(mt.clone());
            }
            templates.push(item);
        }
        ready(Ok(ListResourceTemplatesResult::with_all_items(templates)))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpProtocolError> {
        let uri = request.uri;
        if let Some(actor_key) = uri.strip_prefix(ACTOR_RESOURCE_URI_PREFIX) {
            let Some(inspector) = &self.inspector else {
                return Err(McpProtocolError::resource_not_found(
                    "actor inspector is not attached",
                    None,
                ));
            };
            let Some(mut state) = inspector
                .read_actor_state(actor_key)
                .await
                .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?
            else {
                return Err(McpProtocolError::resource_not_found(
                    format!("actor `{actor_key}` not found"),
                    None,
                ));
            };
            redact_sensitive_json(&mut state);
            let contents =
                ResourceContents::text(state.to_string(), uri).with_mime_type("application/json");
            return Ok(ReadResourceResult::new(vec![contents]).into());
        }

        if let Some(res) = self.resources.get(&uri) {
            let body = (res.handler)(uri.clone())
                .await
                .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
            let mime = res
                .spec
                .mime_type
                .clone()
                .unwrap_or_else(|| String::from("text/plain"));
            let contents = ResourceContents::text(body, uri).with_mime_type(mime);
            return Ok(ReadResourceResult::new(vec![contents]).into());
        }

        for tmpl in self.resource_templates.iter() {
            if uri.starts_with(&tmpl.prefix) {
                let body = (tmpl.handler)(uri.clone())
                    .await
                    .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
                let mime = tmpl
                    .spec
                    .mime_type
                    .clone()
                    .unwrap_or_else(|| String::from("text/plain"));
                let contents = ResourceContents::text(body, uri).with_mime_type(mime);
                return Ok(ReadResourceResult::new(vec![contents]).into());
            }
        }

        Err(McpProtocolError::resource_not_found(
            format!("unknown MCP resource `{uri}`"),
            None,
        ))
    }

    fn subscribe(
        &self,
        request: SubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<(), McpProtocolError>> + Send + '_ {
        self.subscriptions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(request.uri);
        ready(Ok(()))
    }

    fn unsubscribe(
        &self,
        request: UnsubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<(), McpProtocolError>> + Send + '_ {
        self.subscriptions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&request.uri);
        ready(Ok(()))
    }

    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, McpProtocolError>> + Send + '_ {
        let items: Vec<Prompt> = self
            .prompts
            .values()
            .map(|p| {
                let args: Vec<PromptArgument> = p
                    .spec
                    .arguments
                    .iter()
                    .map(|a| {
                        let mut pa = PromptArgument::new(a.name.clone()).with_required(a.required);
                        if let Some(d) = &a.description {
                            pa = pa.with_description(d.clone());
                        }
                        pa
                    })
                    .collect();
                Prompt::new(
                    p.spec.name.clone(),
                    p.spec.description.clone(),
                    (!args.is_empty()).then_some(args),
                )
            })
            .collect();
        ready(Ok(ListPromptsResult::with_all_items(items)))
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, McpProtocolError> {
        let Some(prompt) = self.prompts.get(&request.name) else {
            return Err(McpProtocolError::invalid_params(
                format!("unknown MCP prompt `{}`", request.name),
                None,
            ));
        };
        let args = request.arguments.unwrap_or_default();
        for arg in &prompt.spec.arguments {
            if arg.required && !args.contains_key(&arg.name) {
                return Err(McpProtocolError::invalid_params(
                    format!("missing required prompt argument `{}`", arg.name),
                    None,
                ));
            }
        }
        let messages = (prompt.handler)(args)
            .await
            .map_err(|err| McpProtocolError::internal_error(err.to_string(), None))?;
        let rendered: Vec<PromptMessage> = messages
            .into_iter()
            .map(|m| {
                let role = if m.role.eq_ignore_ascii_case("assistant") {
                    Role::Assistant
                } else {
                    Role::User
                };
                PromptMessage::new_text(role, m.content)
            })
            .collect();
        let mut res = GetPromptResult::new(rendered);
        if let Some(desc) = &prompt.spec.description {
            res = res.with_description(desc.clone());
        }
        Ok(res.into())
    }
}

async fn bearer_auth_middleware(
    auth: McpServerAuth,
    www_authenticate: Option<String>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if let Err(err) = auth.verify_authorization(header).await {
        warn!(error = %err, "rejected unauthenticated MCP HTTP request");
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
        if let Some(www) = www_authenticate
            && let Ok(val) = HeaderValue::from_str(&www)
        {
            resp.headers_mut().insert(WWW_AUTHENTICATE, val);
        }
        return resp;
    }
    next.run(req).await
}

fn derive_metadata_url(resource: &str) -> String {
    let trimmed = resource.trim_end_matches('/');
    if let Some(scheme_pos) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_pos + 3..];
        let origin = after_scheme
            .find('/')
            .map_or(trimmed, |slash| &trimmed[..scheme_pos + 3 + slash]);
        format!("{origin}{WELL_KNOWN_OAUTH_PROTECTED_RESOURCE}")
    } else {
        String::from(WELL_KNOWN_OAUTH_PROTECTED_RESOURCE)
    }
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
            channel: OmniChannel::TELEGRAM,
            scope: rest.to_owned(),
        }
    } else if let Some(rest) = raw.strip_prefix("dc:") {
        OmniKey::PerChannel {
            channel: OmniChannel::DISCORD,
            scope: rest.to_owned(),
        }
    } else if let Some((prefix, rest)) = raw.split_once(':')
        && !prefix.is_empty()
        && !rest.is_empty()
    {
        OmniKey::PerChannel {
            channel: OmniChannel::new(prefix),
            scope: rest.to_owned(),
        }
    } else {
        OmniKey::LinkedAccount(raw.to_owned())
    }
}
