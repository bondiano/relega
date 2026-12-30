//! Durable AI Agent Loop, Human-in-the-Loop (HITL) Tool Approval with `!Sync Grant<ToolApproved>`,
//! Rasa CALM deterministic-first bridge (`CalmBridge`), HTTP resilience (`ResilientProvider`,
//! `FallbackProvider`, `ModelRouter`), multimodal content + lazy `MediaResolver`, 2-phase
//! `SKILL.md` playbooks, declarative durable multi-agent DAG workflows (`graph`), budgets, and
//! provenance-aware [`AgentMemory`].

#[cfg(feature = "agui")]
pub mod agui;
pub mod budget;
pub mod calm;
pub mod graph;
pub mod guardrail;
pub mod hitl;
#[cfg(feature = "inspect")]
pub mod inspect_bridge;
pub mod media;
pub mod memory;
pub mod multi;
pub mod provider;
pub mod resilience;
pub mod runner;
pub mod skills;
pub mod sse;
pub mod structured;
pub mod tool;

#[cfg(feature = "agui")]
pub use agui::{
    AgUiConfig, AgUiEvent, AgUiHitlDecisionInput, AgUiMessage, AgUiRunInput, agui_router,
};
pub use budget::{AgentBudget, BudgetUsage, BudgetViolation};
pub use calm::{CalmBridge, CalmDecision, CalmDialogSpec, CalmRouteOutcome};
pub use graph::{
    AgentNodeSpec, ApprovalScope, BranchExecOutcome, CompiledGraph, DEFAULT_GRAPH_CONCURRENCY,
    DEFAULT_MAX_NODE_VISITS, GRAPH_SCHEMA_VERSION, GRAPH_TURN_CODEC, GraphAgentBridge,
    GraphBuilder, GraphError, GraphFuture, GraphNodeTrace, GraphOutcome, GraphPendingApproval,
    GraphRunState, GraphRunStatus, GraphRunner, HumanGateSpec, LlmRouterEdgeSpec,
    MapReduceNodeSpec, MapWorkerKind, ParallelBranch, ParallelBranchKind, ParallelNodeSpec,
};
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
pub use media::{
    ChannelFileFetcher, ContentPart, DEFAULT_MAX_ATTACHMENT_BYTES, DEFAULT_MAX_INLINE_BASE64_BYTES,
    FetchedMedia, MediaError, MediaFuture, MediaKind, MediaRef, MediaResolver, PromptCachePolicy,
    ResolvedMedia, decode_base64, encode_base64,
};
#[cfg(feature = "gemini")]
pub use memory::GeminiEmbedder;
#[cfg(feature = "openai-compat")]
pub use memory::OpenAiCompatEmbedder;
pub use memory::{
    AgentMemory, BlobData, BlobFuture, BlobRef, BlobStore, BlobStoreError, EmbeddingProvider,
    HybridSearchConfig, InMemoryMemoryStore, KvBlobStore, MemoryBlobStore, MemoryEntry,
    MemoryPolicy, MemoryProvenance, MemorySearchFilter, MemoryStore, NoEmbeddings,
    filter_untrusted_rag_entries, format_untrusted_memory_entry,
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
pub use relega_macros::relega_tool;
pub use resilience::{
    CircuitBreakerConfig, DEFAULT_BASE_BACKOFF, DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_BACKOFF,
    DEFAULT_MAX_RETRIES, DEFAULT_REQUEST_TIMEOUT, DEFAULT_STREAM_IDLE_TIMEOUT, FallbackEntry,
    FallbackProvider, HttpResilienceConfig, ModelRole, ModelRoute, ModelRouter, ResilientProvider,
    is_retryable_http_status, is_retryable_provider_error, parse_retry_after,
    provider_error_retry_after,
};
pub use runner::{
    AGENT_HITL_TIMEOUT_HANDLER, AGENT_RUN_SCHEMA_VERSION, AGENT_TURN_CODEC, AgentConfig,
    AgentError, AgentRunSnapshot, AgentRunState, AgentRunStatus, AgentStepTrace,
    AgentTelemetryRegistry, AgentTurnOutcome, DEFAULT_MAX_PARALLEL_TOOLS, DEFAULT_TOOL_TIMEOUT_MS,
    DurableAgentRunner, ForkOverride, ForkResult, McpServerTelemetry,
};
pub use skills::{
    LOAD_SKILL_TOOL_NAME, LoadSkillTool, SkillCatalog, SkillDefinition, SkillError, SkillMetadata,
};
pub use sse::{SseEvent, SseParser};
pub use structured::{
    AgentOutput, StructuredOutputSpec, StructuredTurnOutcome, extract_json_payload,
    parse_and_validate_structured,
};
pub use tool::{AgentTool, FnTool, ToolContext, ToolError, ToolFuture, ToolOutput, ToolRegistry};
