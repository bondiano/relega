//! OpenTelemetry `gen_ai.*` semantic convention span builders with privacy-first defaults
//! (`capture_prompt_content = false`).

use tracing::field::Empty;
use tracing::{Span, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

use crate::OtelConfig;
use crate::propagation::TraceCarrier;

/// OpenTelemetry `gen_ai.*` attribute key constants.
pub mod attrs {
    /// Operation name (`"invoke_agent"`, `"chat"`, `"execute_tool"`).
    pub const OPERATION_NAME: &str = "gen_ai.operation.name";
    /// Provider name (`"openai_compat"`, `"ollama"`, `"rig"`, etc.).
    pub const PROVIDER_NAME: &str = "gen_ai.provider.name";
    /// Requested model identifier.
    pub const REQUEST_MODEL: &str = "gen_ai.request.model";
    /// Prompt / input token count.
    pub const USAGE_INPUT_TOKENS: &str = "gen_ai.usage.input_tokens";
    /// Completion / output token count.
    pub const USAGE_OUTPUT_TOKENS: &str = "gen_ai.usage.output_tokens";
    /// Estimated cost in microdollars (Relega extension attribute).
    pub const RELEGA_COST_MICRODOLLARS: &str = "gen_ai.relega.cost_microdollars";
    /// Latency in milliseconds (Relega extension attribute).
    pub const RELEGA_LATENCY_MS: &str = "gen_ai.relega.latency_ms";
    /// Tool name for `execute_tool`.
    pub const TOOL_NAME: &str = "gen_ai.tool.name";
    /// Tool call / durable step identifier.
    pub const TOOL_CALL_ID: &str = "gen_ai.tool.call.id";
    /// Opt-in prompt content attribute (NEVER recorded unless `capture_prompt_content = true`).
    pub const INPUT_MESSAGES: &str = "gen_ai.input.messages";
    /// Opt-in completion content attribute (NEVER recorded unless `capture_prompt_content = true`).
    pub const OUTPUT_MESSAGES: &str = "gen_ai.output.messages";
}

/// Start a `gen_ai.operation.name = "invoke_agent"` span, parenting it to `parent_trace` when
/// provided so all nested `chat` and `execute_tool` spans share the same W3C `trace_id`.
#[must_use]
pub fn invoke_agent_span(
    agent_id: &str,
    run_id: &str,
    model: &str,
    actor_key: &str,
    parent_trace: Option<&TraceCarrier>,
) -> Span {
    let span = info_span!(
        "gen_ai.invoke_agent",
        "gen_ai.operation.name" = "invoke_agent",
        "gen_ai.agent.name" = agent_id,
        "gen_ai.request.model" = model,
        "relega.run_id" = run_id,
        "relega.actor_key" = actor_key,
    );
    if let Some(carrier) = parent_trace {
        let _ = span.set_parent(carrier.to_otel_context());
    }
    span
}

/// Start a `gen_ai.operation.name = "chat"` span for one LLM completion call.
///
/// Prompt text (`prompt_content`) is recorded into `gen_ai.input.messages` **only** when
/// `config.capture_prompt_content == true` (off by default to protect PII and secrets).
#[must_use]
pub fn chat_span(
    provider: &str,
    model: &str,
    step_id: &str,
    prompt_content: Option<&str>,
    config: &OtelConfig,
) -> Span {
    let captured_input = if config.capture_prompt_content {
        prompt_content
    } else {
        None
    };
    info_span!(
        "gen_ai.chat",
        "gen_ai.operation.name" = "chat",
        "gen_ai.provider.name" = provider,
        "gen_ai.request.model" = model,
        "relega.step_id" = step_id,
        "gen_ai.usage.input_tokens" = Empty,
        "gen_ai.usage.output_tokens" = Empty,
        "gen_ai.relega.cost_microdollars" = Empty,
        "gen_ai.relega.latency_ms" = Empty,
        "gen_ai.input.messages" = captured_input,
        "gen_ai.output.messages" = Empty,
    )
}

/// Record token usage, cost, latency, and optional completion text (only when
/// `config.capture_prompt_content == true`) onto an active [`chat_span`].
pub fn record_chat_usage(
    span: &Span,
    input_tokens: u64,
    output_tokens: u64,
    cost_microdollars: u64,
    latency_ms: u64,
    output_content: Option<&str>,
    config: &OtelConfig,
) {
    span.record(attrs::USAGE_INPUT_TOKENS, input_tokens);
    span.record(attrs::USAGE_OUTPUT_TOKENS, output_tokens);
    span.record(attrs::RELEGA_COST_MICRODOLLARS, cost_microdollars);
    span.record(attrs::RELEGA_LATENCY_MS, latency_ms);
    if config.capture_prompt_content
        && let Some(text) = output_content
    {
        span.record(attrs::OUTPUT_MESSAGES, text);
    }
}

/// Start a `gen_ai.operation.name = "execute_tool"` span for one local or MCP tool invocation.
///
/// Tool arguments (`args_preview`) are omitted unless `config.capture_prompt_content == true`.
#[must_use]
pub fn execute_tool_span(
    tool_name: &str,
    step_id: &str,
    mcp_server: Option<&str>,
    hitl_approved: bool,
    args_preview: Option<&str>,
    config: &OtelConfig,
) -> Span {
    let captured_args = if config.capture_prompt_content {
        args_preview
    } else {
        None
    };
    info_span!(
        "gen_ai.execute_tool",
        "gen_ai.operation.name" = "execute_tool",
        "gen_ai.tool.name" = tool_name,
        "gen_ai.tool.call.id" = step_id,
        "relega.mcp.server" = mcp_server,
        "relega.hitl.approved" = hitl_approved,
        "gen_ai.input.messages" = captured_args,
    )
}
