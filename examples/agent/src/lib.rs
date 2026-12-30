//! End-to-end Relega Agent showcase library wiring `relega-omni`, `CalmBridge`,
//! `DurableAgentRunner` + HITL approval, `RelegaMcpServer`, `relega-otel`, and
//! `relega-inspect` (`7:Agents` + `8:Channels`) over SQLite.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use relega_agent::{
    AgentConfig, AgentInspectAdapter, AgentTurnOutcome, ApprovalTarget, CalmBridge,
    CalmRouteOutcome, ChatMessage, DurableAgentRunner, LlmFuture, LlmProvider, LlmRequest,
    LlmResponse, OpenAiCompatProvider, ProviderError, TokenUsage, ToolApprovalPolicy, ToolCall,
    ToolOutput, ToolRegistry, ToolSchema,
};
use relega_core::bot::{Bot, Change, Program as _};
use relega_core::router::{Routable, Router as CoreRouter};
use relega_core::scope::TurnScope;
use relega_inspect::{InspectConfig, InspectHost, JsonInspectCodec};
use relega_mcp::{
    ActorInspectBridge, HumanBridge, HumanQuestionRequest, HumanQuestionResponse, McpError,
    McpFuture, McpServerConfig, OmniRuntimeNotifyBridge, RelegaMcpServer,
};
use relega_omni::OmniChannelsInspectAdapter;
use relega_omni::{
    ChannelPeer, OmniBot, OmniCommand as _, OmniCommands, OmniEvent, OmniKey, OmniRuntime,
};
use relega_otel::{OtelConfig, TraceCarrier, chat_span, invoke_agent_span, record_chat_usage};
use relega_sqlite::{SqliteDurableHost, SqliteStore};
use relega_storage::DynDurableHost;
use relega_tokio::Registry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::Instrument as _;

/// Provider enum supporting either live OpenAI-compatible HTTP endpoints (`OpenAI` / Ollama / vLLM)
/// or a deterministic zero-key demo LLM so `examples/agent` runs locally out of the box.
pub enum ExampleLlmProvider {
    /// Zero-key offline demo provider triggering a read-only lookup + HITL-gated refund.
    Demo,
    /// Live OpenAI-compatible endpoint (`OPENAI_API_KEY` or local Ollama `/v1`).
    OpenAiCompat(OpenAiCompatProvider),
}

impl LlmProvider for ExampleLlmProvider {
    fn provider_name(&self) -> &'static str {
        match self {
            Self::Demo => "demo-local",
            Self::OpenAiCompat(p) => p.provider_name(),
        }
    }

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        match self {
            Self::OpenAiCompat(p) => p.complete(request),
            Self::Demo => {
                // Inspect conversation history to produce realistic ReAct / CALM replies.
                let is_calm = request.messages.iter().any(|m| match m {
                    ChatMessage::System { content } => content.contains("CalmPlanner"),
                    _ => false,
                });
                let has_lookup = request.messages.iter().any(
                    |m| matches!(m, ChatMessage::Tool { name, .. } if name == "lookup_invoice"),
                );
                let has_refund = request.messages.iter().any(
                    |m| matches!(m, ChatMessage::Tool { name, .. } if name == "refund_invoice"),
                );
                let last_user = request
                    .messages
                    .iter()
                    .rev()
                    .find_map(|m| matches!(m, ChatMessage::User { .. }).then(|| m.text_content()))
                    .unwrap_or_default()
                    .to_ascii_lowercase();

                let resp = if is_calm {
                    let decision = if last_user.contains("refund") {
                        json!({
                            "decision": "run_agent_loop",
                            "goal": "Look up invoice INV-42 and issue a refund"
                        })
                    } else {
                        json!({
                            "decision": "answer_stream",
                            "chunks": ["Welcome to Relega Agent! Try `/status` (0 tokens) or say `refund INV-42` to trigger durable ReAct + HITL approval."]
                        })
                    };
                    LlmResponse {
                        content: Some(decision.to_string()),
                        tool_calls: Vec::new(),
                        usage: TokenUsage {
                            input_tokens: 48,
                            output_tokens: 24,
                            estimated_cost_microdollars: 0,
                            ..TokenUsage::default()
                        },
                        finish_reason: Some(String::from("stop")),
                        ..LlmResponse::default()
                    }
                } else if !has_lookup {
                    LlmResponse {
                        content: None,
                        tool_calls: vec![ToolCall {
                            id: String::from("demo-c1"),
                            name: String::from("lookup_invoice"),
                            arguments: json!({ "invoice_id": "INV-42" }),
                        }],
                        usage: TokenUsage {
                            input_tokens: 120,
                            output_tokens: 32,
                            estimated_cost_microdollars: 0,
                            ..TokenUsage::default()
                        },
                        finish_reason: Some(String::from("tool_calls")),
                        ..LlmResponse::default()
                    }
                } else if !has_refund {
                    LlmResponse {
                        content: None,
                        tool_calls: vec![ToolCall {
                            id: String::from("demo-c2"),
                            name: String::from("refund_invoice"),
                            arguments: json!({ "invoice_id": "INV-42", "amount_cents": 2500 }),
                        }],
                        usage: TokenUsage {
                            input_tokens: 165,
                            output_tokens: 38,
                            estimated_cost_microdollars: 0,
                            ..TokenUsage::default()
                        },
                        finish_reason: Some(String::from("tool_calls")),
                        ..LlmResponse::default()
                    }
                } else {
                    LlmResponse {
                        content: Some(String::from(
                            "Completed durable refund workflow for INV-42 after HITL decision.",
                        )),
                        tool_calls: Vec::new(),
                        usage: TokenUsage {
                            input_tokens: 190,
                            output_tokens: 28,
                            estimated_cost_microdollars: 0,
                            ..TokenUsage::default()
                        },
                        finish_reason: Some(String::from("stop")),
                        ..LlmResponse::default()
                    }
                };
                Box::pin(async move { Ok(resp) })
            }
        }
    }
}

/// Deterministic slash commands bypassing the LLM completely (0 tokens).
#[derive(Debug, OmniCommands)]
pub enum AgentCmd {
    /// Deterministic status check (0 LLM tokens)
    Status,
}

/// Omni session state persisted in SQLite for deterministic commands & cross-channel handoff.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionState {
    /// Total turns handled for this user/account.
    pub turns: u64,
    /// Last active durable agent `run_id`, if any.
    pub last_run_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct InspectActorState {
    stage: String,
    runs_started: u64,
    api_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct InspectActorEvent {
    actor: String,
    note: String,
}

impl Routable for InspectActorEvent {
    type Message = Self;

    fn message(&self) -> Option<&Self::Message> {
        Some(self)
    }
}

#[derive(Debug)]
struct InspectErr(String);

impl fmt::Display for InspectErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Assembled end-to-end showcase platform ready to bind HTTP, MCP, and `relega-inspect`.
pub struct AgentPlatform {
    /// Shared Omni-Channel runtime (Telegram + Discord + Web + `/link`).
    pub omni: Arc<OmniRuntime<OmniBot<AgentSessionState, AgentCmd>, SqliteStore>>,
    /// Durable `ReAct` + HITL agent runner over `SqliteDurableHost`.
    pub agent: Arc<DurableAgentRunner<ExampleLlmProvider, SqliteDurableHost>>,
    /// Rasa CALM deterministic-first router.
    pub calm: Arc<CalmBridge<ExampleLlmProvider>>,
    /// Bidirectional MCP server (`/mcp`).
    pub mcp_server: RelegaMcpServer,
    /// Live `relega-inspect` admin host exposing `7:Agents` and `8:Channels`.
    pub inspect_host: InspectHost,
    /// Active privacy-first OpenTelemetry configuration.
    pub otel_config: OtelConfig,
}

/// Build the complete Relega Agent platform backed by SQLite files in `db_dir`.
#[expect(
    clippy::too_many_lines,
    reason = "single-entry showcase platform wiring omni, durable agent, CALM, MCP, OTel, and inspect"
)]
pub fn build_agent_platform(
    db_dir: &Path,
    provider: ExampleLlmProvider,
    model: impl Into<String>,
    mcp_bearer_token: Option<String>,
    mcp_allow_mutations: bool,
) -> Result<AgentPlatform, String> {
    let model = model.into();
    let kv_path = db_dir.join("omni_kv.db");
    let durable_path = db_dir.join("durable_agent.db");

    let kv = SqliteStore::open(&kv_path).map_err(|e| e.to_string())?;
    let durable = SqliteDurableHost::open(&durable_path).map_err(|e| e.to_string())?;

    let bot = OmniBot::<AgentSessionState, AgentCmd>::new()
        .on_command(|mut state, ctx, cmd| async move {
            match cmd {
                AgentCmd::Status => {
                    state.turns = state.turns.saturating_add(1);
                    let run = state.last_run_id.as_deref().unwrap_or("none");
                    ctx.reply(format!(
                        "Status: {} deterministic turns handled (0 LLM tokens). Last agent run: {run}",
                        state.turns
                    ));
                }
            }
            state
        })
        .on_text(|mut state, ctx, text| async move {
            state.turns = state.turns.saturating_add(1);
            ctx.reply(format!("Recorded message: {text}"));
            state
        });

    let omni = Arc::new(OmniRuntime::new(bot, kv).with_durable_host(
        DynDurableHost::new(durable.clone()),
        "agent-showcase",
        1,
    ));

    let tools = ToolRegistry::new()
        .register_fn(
            ToolSchema::read_only(
                "lookup_invoice",
                "Fetch invoice details by ID (read-only)",
                json!({
                    "type": "object",
                    "properties": { "invoice_id": { "type": "string" } },
                    "required": ["invoice_id"]
                }),
            ),
            |_ctx, args| async move {
                Ok(ToolOutput::json(json!({
                    "invoice_id": args["invoice_id"],
                    "status": "paid",
                    "amount_cents": 2500
                })))
            },
        )
        .register_hitl(
            "refund_invoice",
            "Issue a customer refund (requires HITL approval)",
            json!({
                "type": "object",
                "properties": {
                    "invoice_id": { "type": "string" },
                    "amount_cents": { "type": "integer", "minimum": 1 }
                },
                "required": ["invoice_id", "amount_cents"]
            }),
            ToolApprovalPolicy::require(ApprovalTarget::SelfUser, 300),
            |ctx, args| async move {
                Ok(ToolOutput::json(json!({
                    "refunded": true,
                    "invoice_id": args["invoice_id"],
                    "amount_cents": args["amount_cents"],
                    "approved_by": ctx.approval_audit.as_ref().map(|a| a.approved_by.as_str()),
                })))
            },
        );

    let provider = Arc::new(provider);
    let agent = Arc::new(DurableAgentRunner::new(
        AgentConfig::new("relega-showcase-agent", model.clone())
            .with_system_prompt("You are a helpful durable billing assistant."),
        Arc::clone(&provider),
        tools,
        durable.clone(),
    ));

    let calm = Arc::new(
        CalmBridge::new(Arc::clone(&provider), model)
            .with_commands(AgentCmd::command_specs().to_vec()),
    );

    // MCP Server (read-only by default unless explicitly enabled)
    let mut mcp_cfg = McpServerConfig::default().allow_mutations(mcp_allow_mutations);
    if let Some(tok) = mcp_bearer_token {
        mcp_cfg = mcp_cfg.with_bearer_token(tok);
    }
    let mcp_server = RelegaMcpServer::new(mcp_cfg)
        .with_inspector(Arc::new(ShowcaseActorInspector))
        .with_human_bridge(Arc::new(ShowcaseHumanBridge))
        .with_notify_bridge(Arc::new(OmniRuntimeNotifyBridge::new(Arc::clone(&omni))));

    // Lightweight actor registry powering `relega-inspect` + attached Agents & Channels backends!
    let program = Bot::<InspectActorState, InspectErr, (), InspectActorEvent>::new(()).plugin(
        CoreRouter::for_event().on_named(
            "record_turn",
            |ev: &InspectActorEvent| Some(ev.note.clone()),
            |_note: String| async move { Ok(Change::Handled) },
        ),
    );
    let actors = Registry::keyed(
        program,
        || InspectActorState {
            stage: String::from("Ready"),
            runs_started: 0,
            api_token: String::from("tok_redacted_showcase"),
        },
        |ev: &InspectActorEvent| Some(ev.actor.clone()),
    )
    .start()
    .map_err(|e| e.to_string())?;

    let inspect_host = InspectHost::new(
        actors,
        JsonInspectCodec::<InspectActorState, InspectActorEvent>::new(),
        InspectConfig::default()
            .node_name("relega-agent-showcase")
            .allow_mutations(true),
    )
    .with_durable(Arc::new(durable))
    .with_agent(Arc::new(AgentInspectAdapter::new(Arc::clone(&agent))))
    .with_channels(Arc::new(OmniChannelsInspectAdapter::new(Arc::clone(&omni))));

    Ok(AgentPlatform {
        omni,
        agent,
        calm,
        mcp_server,
        inspect_host,
        otel_config: OtelConfig::new("relega-agent-example"),
    })
}

#[derive(Deserialize)]
struct ChatHttpRequest {
    user: String,
    text: String,
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Deserialize)]
struct HitlHttpRequest {
    run_id: String,
    approval_id: String,
    user: String,
    approve: bool,
    #[serde(default)]
    edited_args: Option<Value>,
}

/// Build the showcase Axum [`Router`] exposing Web chat UI, CALM/Agent API, HITL approval
/// endpoint, and the Streamable HTTP MCP server at `/mcp`.
pub fn build_http_router(platform: Arc<AgentPlatform>) -> Router {
    let mcp_router = platform.mcp_server.axum_router("/mcp");
    Router::new()
        .route("/", get(handle_index))
        .route("/api/chat", post(handle_chat))
        .route("/api/hitl", post(handle_hitl))
        .with_state(platform)
        .merge(mcp_router)
}

async fn handle_index() -> Html<&'static str> {
    Html(
        "<!doctype html><html><head><title>Relega Agent Showcase</title></head><body>\
         <h1>Relega Durable Multi-Channel Agent Showcase</h1>\
         <p>POST <code>/api/chat</code> with <code>{\"user\":\"alice\",\"text\":\"refund INV-42\"}</code> \
         or <code>{\"user\":\"alice\",\"text\":\"/status\"}</code>, approve via <code>/api/hitl</code>, \
         connect MCP clients to <code>/mcp</code>, or open <code>relega-observer</code> on port 9091.</p>\
         </body></html>",
    )
}

async fn handle_chat(
    State(platform): State<Arc<AgentPlatform>>,
    Json(req): Json<ChatHttpRequest>,
) -> impl IntoResponse {
    let peer = ChannelPeer::web("showcase", req.user.clone());
    let key = OmniKey::per_channel(&peer);
    let carrier = TraceCarrier::generate();
    let event = OmniEvent::from_text(req.text.clone());

    match platform
        .calm
        .route(&event, false, Some(carrier.traceparent.clone()))
        .await
    {
        Ok(CalmRouteOutcome::DeterministicBypass) => {
            let scope = TurnScope::new();
            carrier.attach_to_turn_scope(&scope);
            match platform
                .omni
                .dispatch_with_scope(peer, event, None, scope)
                .await
            {
                Ok(turn) => (
                    StatusCode::OK,
                    Json(json!({
                        "mode": "deterministic_bypass",
                        "trace_id": carrier.trace_id(),
                        "replies": turn.replies,
                    })),
                ),
                Err(err) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": err.to_string() })),
                ),
            }
        }
        Ok(CalmRouteOutcome::Planned { decision, .. }) => {
            let run_id = req
                .run_id
                .unwrap_or_else(|| format!("run-{}-{}", req.user, carrier.span_id()));
            let span = invoke_agent_span(
                "relega-showcase-agent",
                &run_id,
                &platform.agent.config().model,
                &key.storage_key(),
                Some(&carrier),
            );
            span.in_scope(|| {
                let chat_sp = chat_span(
                    "showcase",
                    &platform.agent.config().model,
                    "calm:plan",
                    None,
                    &platform.otel_config,
                );
                record_chat_usage(&chat_sp, 0, 0, 0, 0, None, &platform.otel_config);
            });

            match platform
                .agent
                .start_or_resume(
                    run_id,
                    &key,
                    peer,
                    req.text,
                    Some(carrier.traceparent.clone()),
                )
                .instrument(span)
                .await
            {
                Ok(outcome) => (
                    StatusCode::OK,
                    Json(json!({
                        "mode": "durable_agent",
                        "trace_id": carrier.trace_id(),
                        "calm_decision": decision,
                        "outcome": outcome_to_json(&outcome),
                    })),
                ),
                Err(err) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": err.to_string() })),
                ),
            }
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

fn outcome_to_json(outcome: &AgentTurnOutcome) -> Value {
    match outcome {
        AgentTurnOutcome::Completed {
            run_id,
            answer,
            chunks,
            usage,
        } => json!({
            "kind": "completed",
            "run_id": run_id,
            "answer": answer,
            "chunks": chunks,
            "usage": usage,
        }),
        AgentTurnOutcome::AwaitingApproval {
            run_id, approval, ..
        } => json!({
            "kind": "awaiting_approval",
            "run_id": run_id,
            "pending": approval,
        }),
        AgentTurnOutcome::BlockedByUnknown { run_id, step_id } => json!({
            "kind": "blocked_by_unknown",
            "run_id": run_id,
            "step_id": step_id,
        }),
        AgentTurnOutcome::BudgetExceeded {
            run_id,
            violation,
            usage,
        } => json!({
            "kind": "budget_exceeded",
            "run_id": run_id,
            "violation": violation,
            "usage": usage,
        }),
        AgentTurnOutcome::GuardrailBlocked {
            run_id,
            stage,
            category,
            reason,
            usage,
        } => json!({
            "kind": "guardrail_blocked",
            "run_id": run_id,
            "stage": stage,
            "category": category,
            "reason": reason,
            "usage": usage,
        }),
    }
}

async fn handle_hitl(
    State(platform): State<Arc<AgentPlatform>>,
    Json(req): Json<HitlHttpRequest>,
) -> impl IntoResponse {
    let peer = ChannelPeer::web("showcase", req.user);
    match platform
        .agent
        .decide_approval(
            &req.run_id,
            &req.approval_id,
            None,
            &peer,
            None,
            &[],
            req.approve,
            req.edited_args,
            None,
        )
        .await
    {
        Ok((ticket, outcome)) => (
            StatusCode::OK,
            Json(json!({ "ticket": ticket, "outcome": outcome_to_json(&outcome) })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": err.to_string() })),
        ),
    }
}

struct ShowcaseActorInspector;

impl ActorInspectBridge for ShowcaseActorInspector {
    fn read_actor_state<'a>(
        &'a self,
        actor_key: &'a str,
    ) -> McpFuture<'a, Result<Option<Value>, McpError>> {
        let key = actor_key.to_owned();
        Box::pin(async move {
            Ok(Some(json!({
                "actor_key": key,
                "status": "active",
                "api_secret": "must_be_redacted",
            })))
        })
    }
}

struct ShowcaseHumanBridge;

impl HumanBridge for ShowcaseHumanBridge {
    fn ask_human(
        &self,
        request: HumanQuestionRequest,
    ) -> McpFuture<'_, Result<HumanQuestionResponse, McpError>> {
        Box::pin(async move {
            Ok(HumanQuestionResponse {
                approved: true,
                answer: format!("Auto-demo approved: {}", request.prompt),
                answered_by: String::from("showcase:demo"),
            })
        })
    }
}
