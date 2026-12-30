//! Durable AI Agent Loop, Human-in-the-Loop (HITL) Tool Approval with `!Sync Grant<ToolApproved>`,
//! Rasa CALM deterministic-first bridge (`CalmBridge`), provider-agnostic [`LlmProvider`]
//! (`openai-compat` + opt-in `rig-core`), [`AgentBudget`], and [`AgentMemory`].

#[cfg(feature = "agui")]
pub mod agui;
pub mod budget;
pub mod calm;
pub mod guardrail;
pub mod hitl;
#[cfg(feature = "inspect")]
pub mod inspect_bridge;
pub mod memory;
pub mod multi;
pub mod provider;
pub mod runner;
pub mod sse;
pub mod structured;
pub mod tool;

#[cfg(feature = "agui")]
pub use agui::{
    AgUiConfig, AgUiEvent, AgUiHitlDecisionInput, AgUiMessage, AgUiRunInput, agui_router,
};
pub use budget::{AgentBudget, BudgetUsage, BudgetViolation};
pub use calm::{CalmBridge, CalmDecision, CalmDialogSpec, CalmRouteOutcome};
pub use guardrail::{
    GuardrailContext, GuardrailDecision, GuardrailFuture, GuardrailPipeline, GuardrailStage,
    InputGuardrail, OutputGuardrail, PiiRedactionGuardrail, PromptInjectionGuardrail, StageOutcome,
    ToolGuardrail, ToolPolicyGuardrail,
};
pub use hitl::{
    ApprovalAudit, ApprovalStatus, ApprovalTarget, HitlCardAction, PendingApproval,
    ToolApprovalPolicy, ToolApproved, compute_args_diff, validate_json_schema,
};
#[cfg(feature = "inspect")]
pub use inspect_bridge::AgentInspectAdapter;
#[cfg(feature = "gemini")]
pub use memory::GeminiEmbedder;
#[cfg(feature = "openai-compat")]
pub use memory::OpenAiCompatEmbedder;
pub use memory::{
    AgentMemory, EmbeddingProvider, HybridSearchConfig, InMemoryMemoryStore, MemoryEntry,
    MemoryPolicy, MemoryStore, NoEmbeddings,
};
pub use multi::{HANDOFF_TOOL_PREFIX, HandoffRecord, HandoffTarget, SubAgentTool};
#[cfg(feature = "anthropic")]
pub use provider::AnthropicProvider;
#[cfg(feature = "gemini")]
pub use provider::GeminiProvider;
#[cfg(feature = "openai-compat")]
pub use provider::OpenAiCompatProvider;
#[cfg(feature = "rig")]
pub use provider::RigCompletionProvider;
pub use provider::{
    AgentStreamSink, ChannelStreamSink, ChatMessage, LlmFuture, LlmProvider, LlmRequest,
    LlmResponse, LlmStreamResponse, ProviderError, TokenUsage, ToolCall, ToolSchema,
};
pub use runner::{
    AGENT_HITL_TIMEOUT_HANDLER, AGENT_RUN_SCHEMA_VERSION, AGENT_TURN_CODEC, AgentConfig,
    AgentError, AgentRunSnapshot, AgentRunState, AgentRunStatus, AgentStepTrace,
    AgentTelemetryRegistry, AgentTurnOutcome, DurableAgentRunner, ForkOverride, ForkResult,
    McpServerTelemetry,
};
pub use sse::{SseEvent, SseParser};
pub use structured::{
    AgentOutput, StructuredOutputSpec, StructuredTurnOutcome, extract_json_payload,
    parse_and_validate_structured,
};
pub use tool::{AgentTool, FnTool, ToolContext, ToolError, ToolFuture, ToolOutput, ToolRegistry};
