//! Durable `ReAct` Agent Runner built over [`relega_storage::DurableHost`],
//! [`relega_storage::StepJournal`], [`relega_storage::AwakeableRegistry`], and [`ScheduleOp`].
//!
//! Guarantees:
//! - Every LLM call (`llm:<iter>`), memory compaction (`summary:<epoch>`), and tool execution
//!   (`tool:<iter>:<idx>:<name>`) receives a deterministic `step_id` stored in `StepJournal`
//!   inside a single durable `DurableHost` snapshot commit.
//! - Crash recovery at step N replays completed steps `1..N-1` from `StepJournal` with **0
//!   duplicate LLM token spend** and **0 duplicate non-idempotent tool invocations**.
//! - Non-idempotent tools flush `StepStatus::Pending` BEFORE invoking side effects; if the
//!   process crashes or receives an ambiguous transport error mid-call, the step transitions
//!   fail-closed to `StepStatus::Unknown` and blocks until reconciled via
//!   [`DurableAgentRunner::reconcile_tool_step`].
//! - HITL-gated tools suspend cleanly on a durable [`AwakeableId`] + [`ScheduleOp`] timeout,
//!   releasing the worker and returning an `@rev`-fenced `[Approve / Edit Args / Reject]`
//!   [`OmniScreen`]; approving mints a turn-scoped `!Sync Grant<ToolApproved>` and resumes the loop.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use relega_core::messaging::DeliveryPolicy;
use relega_omni::{
    ChannelOptions, ChannelPeer, OmniAttachment, OmniKey, OmniReply, OmniScreen,
    OmniStreamCollector, OmniStreamConfig, OmniStreamSpec,
};
use relega_storage::{
    AdmitOutcome, AdmitRequest, AwakeableId, DurableError, DurableExecutionEnvelope, DurableHost,
    ExecutionError, ExecutionStatus, ScheduleOp, ScheduleSpec, StepReconcileAction, StepStatus,
    TurnCommit, TurnCommitKind,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::budget::{AgentBudget, BudgetUsage, BudgetViolation};
use crate::guardrail::{
    GuardrailContext, GuardrailPipeline, GuardrailStage, PromptInjectionGuardrail, StageOutcome,
};
use crate::hitl::{
    ApprovalAudit, ApprovalStatus, PendingApproval, ToolApprovalPolicy, ToolApproved,
    compute_args_diff, validate_json_schema,
};
use crate::media::{ContentPart, MediaError, MediaResolver, PromptCachePolicy};
use crate::memory::{
    AgentMemory, MemoryPolicy, MemorySearchFilter, MemoryStore, filter_untrusted_rag_entries,
};
use crate::multi::{HANDOFF_TOOL_PREFIX, HandoffRecord, HandoffTarget};
use crate::provider::{
    AgentStreamSink, ChatMessage, LlmProvider, LlmRequest, LlmResponse, ProviderError, ToolCall,
    ToolSchema,
};
use crate::resilience::{ModelRole, ModelRouter};
use crate::skills::{LOAD_SKILL_TOOL_NAME, LoadSkillTool, SkillCatalog};
use crate::structured::{
    AgentOutput, StructuredOutputSpec, StructuredTurnOutcome, parse_and_validate_structured,
};
use crate::tool::{AgentTool, ToolContext, ToolError, ToolOutput, ToolRegistry};

/// Durable codec tag used for agent turn admissions on `DurableHost`.
pub const AGENT_TURN_CODEC: &str = "relega.agent.turn.v1";
/// Durable `ScheduleOp` handler name for HITL approval timeouts.
pub const AGENT_HITL_TIMEOUT_HANDLER: &str = "relega.agent.hitl_timeout";
/// Current schema version of persisted [`AgentRunState`] (bumped to `2` in v0.3.0 for multimodal
/// [`ChatMessage`] + reasoning + provenance).
pub const AGENT_RUN_SCHEMA_VERSION: u32 = 2;
/// Default maximum concurrent read-only auto-approved tools in a parallel barrier batch.
pub const DEFAULT_MAX_PARALLEL_TOOLS: usize = 8;
/// Default per-tool execution timeout in milliseconds (30 seconds).
pub const DEFAULT_TOOL_TIMEOUT_MS: u64 = 30_000;

/// Configuration for [`DurableAgentRunner`].
#[derive(Clone, Debug)]
pub struct AgentConfig {
    /// Logical agent identifier (e.g. `"support-agent"`).
    pub agent_id: String,
    /// Model identifier forwarded to [`LlmProvider`].
    pub model: String,
    /// Optional system prompt prepended on every LLM turn.
    pub system_prompt: Option<String>,
    /// Optional sampling temperature.
    pub temperature: Option<f32>,
    /// Optional per-call output token cap.
    pub max_tokens: Option<u32>,
    /// Safety budget & loop-detection limits.
    pub budget: AgentBudget,
    /// Conversation memory retention & durable summarization policy.
    pub memory_policy: MemoryPolicy,
    /// Number of long-term RAG entries fetched per run when a [`MemoryStore`] is attached.
    pub rag_top_k: usize,
    /// Durable `DurableHost` owner identifier.
    pub owner_id: String,
    /// Durable `DurableHost` fencing epoch.
    pub owner_epoch: u64,
    /// Bounded inbox capacity used on `DurableHost::admit`.
    pub inbox_capacity: usize,
    /// Enable live SSE streaming via [`LlmProvider::stream_complete_to`] during `ReAct` steps.
    pub stream_responses: bool,
    /// Coalescing policy applied when forwarding live token deltas to [`AgentStreamSink`] or
    /// building [`OmniReply::Stream`].
    pub stream_config: OmniStreamConfig,
    /// Maximum multi-agent handoffs permitted within one run (loop guard; default: `8`).
    pub max_handoffs: usize,
    /// Maximum concurrent idempotent auto-approved tools in a parallel batch (default: `8`).
    pub max_parallel_tools: usize,
    /// Per-tool execution timeout in milliseconds (default: `30_000`; `0` disables timeout).
    pub tool_timeout_ms: u64,
    /// Unified prompt cache policy applied to primary LLM calls.
    pub cache_policy: PromptCachePolicy,
    /// Optional thinking/reasoning token budget forwarded to reasoning-capable models.
    pub reasoning_budget_tokens: Option<u32>,
    /// Explicit opt-in required before [`crate::MemoryProvenance::ExternalUntrusted`] RAG entries
    /// are retrieved (wrapped in `<untrusted_memory>` and scanned by `PromptInjectionGuardrail`).
    pub allow_untrusted_memory: bool,
}

impl AgentConfig {
    /// Create a sensible default agent config targeting `model`.
    #[must_use]
    pub fn new(agent_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
            model: model.into(),
            system_prompt: None,
            temperature: Some(0.2),
            max_tokens: Some(1024),
            budget: AgentBudget::default(),
            memory_policy: MemoryPolicy::default(),
            rag_top_k: 4,
            owner_id: String::from("agent-worker-1"),
            owner_epoch: 1,
            inbox_capacity: 64,
            stream_responses: true,
            stream_config: OmniStreamConfig::default(),
            max_handoffs: 8,
            max_parallel_tools: DEFAULT_MAX_PARALLEL_TOOLS,
            tool_timeout_ms: DEFAULT_TOOL_TIMEOUT_MS,
            cache_policy: PromptCachePolicy::Disabled,
            reasoning_budget_tokens: None,
            allow_untrusted_memory: false,
        }
    }

    /// Cap concurrent idempotent auto-approved tool calls inside a parallel batch (default: `8`).
    #[must_use]
    pub const fn with_max_parallel_tools(mut self, max_parallel_tools: usize) -> Self {
        self.max_parallel_tools = max_parallel_tools;
        self
    }

    /// Set the per-tool execution timeout in milliseconds (`0` disables the timeout).
    #[must_use]
    pub const fn with_tool_timeout_ms(mut self, tool_timeout_ms: u64) -> Self {
        self.tool_timeout_ms = tool_timeout_ms;
        self
    }

    /// Set the unified [`PromptCachePolicy`] sent to `OpenAI`, Anthropic, and Gemini providers.
    #[must_use]
    pub fn with_cache_policy(mut self, policy: PromptCachePolicy) -> Self {
        self.cache_policy = policy;
        self
    }

    /// Enable extended thinking / reasoning with a per-call token budget.
    #[must_use]
    pub const fn with_reasoning_budget_tokens(mut self, budget_tokens: u32) -> Self {
        self.reasoning_budget_tokens = Some(budget_tokens);
        self
    }

    /// Opt in to retrieving [`crate::MemoryProvenance::ExternalUntrusted`] RAG entries.
    #[must_use]
    pub const fn with_allow_untrusted_memory(mut self, allow: bool) -> Self {
        self.allow_untrusted_memory = allow;
        self
    }

    /// Cap the number of in-session multi-agent handoffs permitted in one run.
    #[must_use]
    pub const fn with_max_handoffs(mut self, max_handoffs: usize) -> Self {
        self.max_handoffs = max_handoffs;
        self
    }

    /// Enable or disable incremental SSE streaming on LLM steps.
    #[must_use]
    pub const fn with_streaming(mut self, enabled: bool) -> Self {
        self.stream_responses = enabled;
        self
    }

    /// Override coalescing parameters for live [`relega_omni::OmniStreamFrame`] delivery.
    #[must_use]
    pub const fn with_stream_config(mut self, config: OmniStreamConfig) -> Self {
        self.stream_config = config;
        self
    }

    /// Attach a system prompt.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Override the safety budget.
    #[must_use]
    pub fn with_budget(mut self, budget: AgentBudget) -> Self {
        self.budget = budget;
        self
    }

    /// Override the memory retention & summarization policy.
    #[must_use]
    pub fn with_memory_policy(mut self, policy: MemoryPolicy) -> Self {
        self.memory_policy = policy;
        self
    }

    /// Set durable host owner identity and fencing epoch.
    #[must_use]
    pub fn with_owner(mut self, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        self.owner_id = owner_id.into();
        self.owner_epoch = owner_epoch;
        self
    }
}

/// High-level lifecycle status of an agent run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    /// Actively advancing through `ReAct` steps.
    Running,
    /// Suspended on an `Awakeable` awaiting HITL approval.
    AwaitingApproval,
    /// Halted fail-closed because a non-idempotent tool step is `Unknown`.
    BlockedByUnknown,
    /// Completed with a final assistant response.
    Completed,
    /// Halted due to budget or loop guard violation.
    BudgetExceeded,
    /// Halted fail-closed by an input, tool, or output guardrail.
    GuardrailBlocked,
    /// Failed with a terminal error.
    Failed,
}

/// One step entry in an agent run's structured `ReAct` trace (feeds `relega-observer` `7:Agents`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStepTrace {
    /// Deterministic `step_id` in `StepJournal`.
    pub step_id: String,
    /// Step category (`"llm"`, `"tool"`, `"summary"`, `"hitl"`).
    pub kind: String,
    /// Human-readable summary (model/tool name, status, truncated output — never raw secrets).
    pub summary: String,
    /// Step status (`"completed"`, `"pending"`, `"unknown"`, `"failed"`, `"replayed"`).
    pub status: String,
    /// Input tokens attributed to this step (0 for non-LLM steps).
    pub input_tokens: u64,
    /// Output tokens attributed to this step (0 for non-LLM steps).
    pub output_tokens: u64,
    /// Estimated cost in microdollars.
    pub cost_microdollars: u64,
    /// Execution latency in milliseconds.
    pub latency_ms: u64,
}

/// Durable persisted state of one agent run stored inside [`DurableExecutionEnvelope`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRunState {
    /// Unique durable run identifier.
    pub run_id: String,
    /// Agent identifier (`AgentConfig::agent_id`).
    pub agent_id: String,
    /// Target model identifier.
    pub model: String,
    /// Canonical omni-channel actor key.
    pub actor_key: String,
    /// Originating peer.
    pub peer: ChannelPeer,
    /// Current lifecycle status.
    pub status: AgentRunStatus,
    /// Current `ReAct` iteration index (`0`, `1`, ...).
    pub iteration: u32,
    /// Persisted conversation memory + running summary.
    pub memory: AgentMemory,
    /// Persisted budget usage & duplicate tool-call loop counters.
    pub usage: BudgetUsage,
    /// Currently pending HITL approval ticket, if suspended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<PendingApproval>,
    /// Final answer text once [`AgentRunStatus::Completed`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_answer: Option<String>,
    /// Last error or budget violation description, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Optional W3C `traceparent` propagating across durable resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    /// Ordered `ReAct` step trace for `relega-inspect` / `relega-observer` `7:Agents`.
    #[serde(default)]
    pub trace: Vec<AgentStepTrace>,
    /// Multi-agent handoffs executed during this run.
    #[serde(default)]
    pub handoffs: Vec<HandoffRecord>,
    /// Next step nonce for `DurableHost` receipts.
    #[serde(default)]
    pub receipt_seq: u64,
}

/// Result returned by [`DurableAgentRunner::start_or_resume`] or HITL resolution methods.
#[derive(Clone, Debug)]
pub enum AgentTurnOutcome {
    /// Agent completed cleanly and produced a final answer.
    Completed {
        /// Run identifier.
        run_id: String,
        /// Final assistant answer text.
        answer: String,
        /// Streamable chunks for `OmniReply::Stream`.
        chunks: Vec<String>,
        /// Cumulative budget usage.
        usage: BudgetUsage,
    },
    /// Agent suspended cleanly on a HITL `Awakeable`; worker is released until human decides
    /// or the durable timeout fires.
    AwaitingApproval {
        /// Run identifier.
        run_id: String,
        /// Persisted approval ticket.
        approval: Box<PendingApproval>,
        /// Portable `@rev`-fenced `[Approve / Edit Args / Reject]` card ready to send to `target`.
        card: OmniScreen,
    },
    /// Agent halted fail-closed because a non-idempotent tool step is `Unknown` until reconciled.
    BlockedByUnknown {
        /// Run identifier.
        run_id: String,
        /// Ambiguous non-idempotent tool `step_id`.
        step_id: String,
    },
    /// Agent halted because a budget ceiling or infinite tool-loop guard triggered.
    BudgetExceeded {
        /// Run identifier.
        run_id: String,
        /// Specific budget violation.
        violation: BudgetViolation,
        /// Usage recorded up to termination.
        usage: BudgetUsage,
    },
    /// Agent halted fail-closed by an input, tool, or output guardrail.
    GuardrailBlocked {
        /// Run identifier.
        run_id: String,
        /// Pipeline stage where the block occurred.
        stage: GuardrailStage,
        /// Machine-readable policy category.
        category: String,
        /// Safe diagnostic explanation.
        reason: String,
        /// Usage recorded up to termination.
        usage: BudgetUsage,
    },
}

impl AgentTurnOutcome {
    /// Build a coalesced durable [`OmniStreamSpec`] when this turn completed with an answer.
    #[must_use]
    pub fn to_omni_stream(
        &self,
        stream_id: impl Into<String>,
        config: OmniStreamConfig,
        options: ChannelOptions,
    ) -> Option<OmniStreamSpec> {
        let Self::Completed { chunks, answer, .. } = self else {
            return None;
        };
        let source = if chunks.is_empty() && !answer.is_empty() {
            vec![answer.clone()]
        } else {
            chunks.clone()
        };
        Some(OmniStreamSpec::from_chunks(
            stream_id, source, config, options,
        ))
    }

    /// Convert this outcome into an [`OmniReply`] ready for Telegram (`sendMessageDraft`),
    /// Discord edit-stream, or WebSocket delivery (`OmniReply::Stream` on completion,
    /// `OmniReply::Screen` on HITL pause).
    #[must_use]
    pub fn to_omni_reply(
        &self,
        config: OmniStreamConfig,
        options: ChannelOptions,
    ) -> Option<OmniReply> {
        match self {
            Self::Completed { run_id, .. } => self
                .to_omni_stream(format!("agent-stream:{run_id}"), config, options)
                .map(OmniReply::Stream),
            Self::AwaitingApproval { card, .. } => Some(OmniReply::Screen(card.clone())),
            Self::BlockedByUnknown { .. }
            | Self::BudgetExceeded { .. }
            | Self::GuardrailBlocked { .. } => None,
        }
    }
}

/// Errors produced by [`DurableAgentRunner`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AgentError {
    /// Durable storage backend error.
    #[error("durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Durable execution envelope / journal error.
    #[error("durable execution error: {0}")]
    Execution(#[from] ExecutionError),
    /// Underlying LLM provider failure.
    #[error("LLM provider error: {0}")]
    Provider(#[from] ProviderError),
    /// Referenced run ID does not exist in durable storage.
    #[error("agent run `{0}` not found")]
    RunNotFound(String),
    /// No pending HITL approval matched the supplied `approval_id`.
    #[error("pending HITL approval `{0}` not found")]
    ApprovalNotFound(String),
    /// Pending HITL approval deadline elapsed before a decision was recorded.
    #[error("HITL approval `{approval_id}` expired at {expires_at_ms} ms")]
    ApprovalExpired {
        /// Approval ID.
        approval_id: String,
        /// Expiration deadline (epoch ms).
        expires_at_ms: u64,
    },
    /// Approver was not authorized by `ApprovalTarget`.
    #[error("user `{actor}` is not authorized to decide HITL approval `{approval_id}`")]
    UnauthorizedApprover {
        /// Approval ID.
        approval_id: String,
        /// Unauthorized actor canonical ID.
        actor: String,
    },
    /// Clicked HITL card button carried a stale `@rev`.
    #[error("stale HITL approval card revision (expected @{expected}, got @{got})")]
    StaleApprovalRevision {
        /// Live card revision.
        expected: u64,
        /// Clicked button revision.
        got: u64,
    },
    /// Edited tool arguments failed JSON schema revalidation.
    #[error("edited tool arguments failed schema validation: {0}")]
    InvalidEditedArgs(String),
    /// Structured output failed JSON Schema validation across all allowed retry attempts.
    #[error(
        "structured output `{schema_name}` failed validation after {attempts} attempt(s): {last_error}"
    )]
    StructuredOutputFailed {
        /// Target schema name.
        schema_name: String,
        /// Number of attempts executed.
        attempts: usize,
        /// Latest validation/deserialization diagnostic.
        last_error: String,
    },
    /// Time-travel fork step index was out of range for the source run's trace.
    #[error("fork step index {requested} out of bounds for run `{run_id}` (trace len {trace_len})")]
    InvalidForkStep {
        /// Source run ID.
        run_id: String,
        /// Requested inclusive trace index.
        requested: usize,
        /// Available trace length.
        trace_len: usize,
    },
    /// Multimodal media ingestion or lazy resolution error.
    #[error("multimodal media error: {0}")]
    Media(#[from] MediaError),
    /// JSON serialization failure.
    #[error("agent JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Optional overrides applied when creating a Time-Travel fork via
/// [`DurableAgentRunner::fork_from_step`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForkOverride {
    /// Custom identifier for the forked branch run (defaults to `<source>#fork-<step>-<ts>`).
    pub new_run_id: Option<String>,
    /// Optional user prompt injected after the forked checkpoint.
    pub replace_prompt: Option<String>,
    /// Optional replacement tool output applied if step `up_to_step` is a `tool:*` step.
    pub replace_tool_output: Option<String>,
}

/// Result returned by [`DurableAgentRunner::fork_from_step`].
#[derive(Clone, Debug)]
pub struct ForkResult {
    /// Immutable source run identifier.
    pub source_run_id: String,
    /// Newly created forked run identifier.
    pub forked_run_id: String,
    /// Inclusive trace index where the fork branched.
    pub forked_from_step: usize,
    /// Number of journaled steps preserved from `source_run_id`.
    pub copied_steps: usize,
    /// Outcome produced by replaying/resuming the forked branch from step `forked_from_step + 1`.
    pub outcome: AgentTurnOutcome,
}

/// Lightweight telemetry snapshot of one agent run exposed to `relega-inspect` & `relega-observer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRunSnapshot {
    /// Durable run identifier.
    pub run_id: String,
    /// Agent identifier.
    pub agent_id: String,
    /// Model identifier.
    pub model: String,
    /// Owning canonical actor key.
    pub actor_key: String,
    /// Current lifecycle status.
    pub status: AgentRunStatus,
    /// Cumulative `ReAct` steps executed.
    pub steps: u32,
    /// Configured `max_steps` ceiling.
    pub max_steps: u32,
    /// Cumulative input tokens.
    pub input_tokens: u64,
    /// Cumulative output tokens.
    pub output_tokens: u64,
    /// Cumulative estimated cost in microdollars.
    pub cost_microdollars: u64,
    /// Configured `max_cost_microdollars` ceiling.
    pub max_cost_microdollars: u64,
    /// Pending HITL approval ticket if currently paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<PendingApproval>,
    /// Optional W3C `traceparent` / trace ID for correlation in Flight Recorder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    /// Ordered `ReAct` trace entries.
    #[serde(default)]
    pub trace: Vec<AgentStepTrace>,
    /// Last updated epoch ms.
    pub updated_at_ms: u64,
}

/// Status row for an attached MCP server mirrored into `relega-observer` `7:Agents`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerTelemetry {
    /// Server name.
    pub name: String,
    /// Transport (`"streamable_http"` or `"stdio"`).
    pub transport: String,
    /// Connection status (`"connected"`, `"degraded"`, `"disconnected"`).
    pub status: String,
    /// Total discovered tools.
    pub tools_count: usize,
    /// Number of tools gated behind fail-closed HITL approval.
    pub hitl_gated_tools: usize,
}

/// Shared in-memory live telemetry registry fed by [`DurableAgentRunner`] and consumed by
/// Wave 4's `relega-inspect` `AgentInspectBackend` & `relega-observer` `7:Agents`.
#[derive(Clone, Debug, Default)]
pub struct AgentTelemetryRegistry {
    runs: Arc<RwLock<BTreeMap<String, AgentRunSnapshot>>>,
    mcp_servers: Arc<RwLock<Vec<McpServerTelemetry>>>,
}

impl AgentTelemetryRegistry {
    /// Create an empty telemetry registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record or update a live run snapshot.
    pub fn record_run(&self, state: &AgentRunState, budget: &AgentBudget) {
        let snap = AgentRunSnapshot {
            run_id: state.run_id.clone(),
            agent_id: state.agent_id.clone(),
            model: state.model.clone(),
            actor_key: state.actor_key.clone(),
            status: state.status,
            steps: state.usage.steps,
            max_steps: budget.max_steps,
            input_tokens: state.usage.input_tokens,
            output_tokens: state.usage.output_tokens,
            cost_microdollars: state.usage.cost_microdollars,
            max_cost_microdollars: budget.max_cost_microdollars,
            pending_approval: state.pending_approval.clone(),
            traceparent: state.traceparent.clone(),
            trace: state.trace.clone(),
            updated_at_ms: now_epoch_ms(),
        };
        let mut guard = self.runs.write().unwrap_or_else(PoisonError::into_inner);
        let _ = guard.insert(state.run_id.clone(), snap);
    }

    /// Replace the advertised list of attached MCP servers.
    pub fn set_mcp_servers(&self, servers: Vec<McpServerTelemetry>) {
        let mut guard = self
            .mcp_servers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = servers;
    }

    /// List all tracked agent run snapshots.
    #[must_use]
    pub fn list_runs(&self) -> Vec<AgentRunSnapshot> {
        self.runs
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Look up one run snapshot by `run_id`.
    #[must_use]
    pub fn get_run(&self, run_id: &str) -> Option<AgentRunSnapshot> {
        self.runs
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()
    }

    /// List registered MCP server health rows.
    #[must_use]
    pub fn mcp_servers(&self) -> Vec<McpServerTelemetry> {
        self.mcp_servers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Durable `ReAct` agent execution engine backed by [`LlmProvider`], [`ToolRegistry`], and
/// [`DurableHost`].
pub struct DurableAgentRunner<P, H> {
    config: AgentConfig,
    provider: Arc<P>,
    tools: ToolRegistry,
    host: H,
    memory_store: Option<Arc<dyn MemoryStore>>,
    stream_sink: Option<Arc<dyn AgentStreamSink>>,
    model_router: Option<Arc<ModelRouter>>,
    media_resolver: Option<Arc<MediaResolver>>,
    skills: Option<Arc<SkillCatalog>>,
    guardrails: GuardrailPipeline,
    handoffs: BTreeMap<String, HandoffTarget>,
    telemetry: AgentTelemetryRegistry,
}

impl<P, H> DurableAgentRunner<P, H>
where
    P: LlmProvider,
    H: DurableHost,
{
    /// Construct a new durable agent runner.
    #[must_use]
    pub fn new(config: AgentConfig, provider: Arc<P>, tools: ToolRegistry, host: H) -> Self {
        Self {
            config,
            provider,
            tools,
            host,
            memory_store: None,
            stream_sink: None,
            model_router: None,
            media_resolver: None,
            skills: None,
            guardrails: GuardrailPipeline::new(),
            handoffs: BTreeMap::new(),
            telemetry: AgentTelemetryRegistry::new(),
        }
    }

    /// Attach a role-aware [`ModelRouter`] for routing `Summarizer` and `StructuredRetry` turns
    /// to specialized/lower-cost models.
    #[must_use]
    pub fn with_model_router(mut self, router: Arc<ModelRouter>) -> Self {
        self.model_router = Some(router);
        self
    }

    /// Attach a lazy [`MediaResolver`] backed by a [`crate::BlobStore`] and channel fetchers to
    /// ingest [`OmniAttachment`]s and resolve `BlobRef`/`ChannelFile` references before LLM calls.
    #[must_use]
    pub fn with_media_resolver(mut self, resolver: Arc<MediaResolver>) -> Self {
        self.media_resolver = Some(resolver);
        self
    }

    /// Attach a 2-phase `SKILL.md` [`SkillCatalog`]: appends the Phase-1 frontmatter catalog to
    /// the system prompt and registers the read-only `load_skill` tool if not already present.
    #[must_use]
    pub fn with_skills(mut self, catalog: Arc<SkillCatalog>) -> Self {
        if self.tools.get(LOAD_SKILL_TOOL_NAME).is_none() {
            self.tools = self
                .tools
                .register(LoadSkillTool::new(Arc::clone(&catalog)));
        }
        self.skills = Some(catalog);
        self
    }

    /// Attach an external RAG / vector [`MemoryStore`].
    #[must_use]
    pub fn with_memory_store(mut self, store: Arc<dyn MemoryStore>) -> Self {
        self.memory_store = Some(store);
        self
    }

    /// Attach a live [`AgentStreamSink`] to receive coalesced [`relega_omni::OmniStreamFrame`]
    /// deltas while SSE responses stream from the LLM provider.
    #[must_use]
    pub fn with_stream_sink(mut self, sink: Arc<dyn AgentStreamSink>) -> Self {
        self.stream_sink = Some(sink);
        self
    }

    /// Attach a three-stage (`Input` / `Tool` / `Output`) [`GuardrailPipeline`].
    #[must_use]
    pub fn with_guardrails(mut self, guardrails: GuardrailPipeline) -> Self {
        self.guardrails = guardrails;
        self
    }

    /// Register a specialist [`HandoffTarget`] reachable via `transfer_to_<target_agent_id>`.
    #[must_use]
    pub fn with_handoff(mut self, target: HandoffTarget) -> Self {
        let _ = self.handoffs.insert(target.target_agent_id.clone(), target);
        self
    }

    /// Attach a shared [`AgentTelemetryRegistry`] (e.g. wired into `relega-inspect`).
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: AgentTelemetryRegistry) -> Self {
        self.telemetry = telemetry;
        self
    }

    /// Borrow the live [`AgentTelemetryRegistry`].
    #[must_use]
    pub const fn telemetry(&self) -> &AgentTelemetryRegistry {
        &self.telemetry
    }

    /// Borrow the underlying [`DurableHost`].
    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Borrow the active [`AgentConfig`].
    #[must_use]
    pub const fn config(&self) -> &AgentConfig {
        &self.config
    }

    fn durable_address(run_id: &str) -> String {
        format!("agent:{run_id}")
    }

    /// Start a new durable `ReAct` run for `user_prompt` (or resume an existing `run_id` after
    /// crash/restart without re-burning tokens for completed steps or re-running non-idempotent tools).
    pub async fn start_or_resume(
        &self,
        run_id: impl Into<String>,
        actor_key: &OmniKey,
        peer: ChannelPeer,
        user_prompt: impl Into<String>,
        traceparent: Option<String>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        self.start_or_resume_with_sink(run_id, actor_key, peer, user_prompt, traceparent, None)
            .await
    }

    /// Start or resume a durable multimodal `ReAct` run from ordered [`ContentPart`]s.
    pub async fn start_or_resume_parts(
        &self,
        run_id: impl Into<String>,
        actor_key: &OmniKey,
        peer: ChannelPeer,
        parts: Vec<ContentPart>,
        traceparent: Option<String>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        self.start_or_resume_parts_with_sink(run_id, actor_key, peer, parts, traceparent, None)
            .await
    }

    /// Start or resume a durable multimodal `ReAct` run directly from optional user text plus
    /// channel [`OmniAttachment`]s (photos, PDFs, voice notes from Telegram/Discord/Slack/Web),
    /// offloading raw bytes into the configured [`MediaResolver`] / [`crate::BlobStore`] so
    /// `StepJournal` stays small and channel tokens never enter durable storage.
    pub async fn start_or_resume_with_media(
        &self,
        run_id: impl Into<String>,
        actor_key: &OmniKey,
        peer: ChannelPeer,
        text: Option<String>,
        attachments: &[OmniAttachment],
        traceparent: Option<String>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        let mut parts = Vec::with_capacity(attachments.len().saturating_add(1));
        if let Some(t) = text
            && !t.is_empty()
        {
            parts.push(ContentPart::text(t));
        }
        let fallback_resolver;
        let resolver = if let Some(r) = self.media_resolver.as_deref() {
            r
        } else {
            fallback_resolver = MediaResolver::new();
            &fallback_resolver
        };
        for att in attachments {
            let media_ref = resolver.ingest_omni_attachment(att).await?;
            parts.push(ContentPart::media(media_ref));
        }
        self.start_or_resume_parts_with_sink(run_id, actor_key, peer, parts, traceparent, None)
            .await
    }

    /// Variant of [`Self::start_or_resume`] attaching a per-request [`AgentStreamSink`] for live
    /// SSE adapters (such as AG-UI or A2A `tasks/sendSubscribe`) without mutating the shared runner.
    pub async fn start_or_resume_with_sink(
        &self,
        run_id: impl Into<String>,
        actor_key: &OmniKey,
        peer: ChannelPeer,
        user_prompt: impl Into<String>,
        traceparent: Option<String>,
        stream_sink: Option<Arc<dyn AgentStreamSink>>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        self.start_or_resume_parts_with_sink(
            run_id,
            actor_key,
            peer,
            vec![ContentPart::text(user_prompt)],
            traceparent,
            stream_sink,
        )
        .await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles crash fail-closed promotion, multimodal input guardrails, initial envelope creation, and durable loop entry"
    )]
    async fn start_or_resume_parts_with_sink(
        &self,
        run_id: impl Into<String>,
        actor_key: &OmniKey,
        peer: ChannelPeer,
        parts: Vec<ContentPart>,
        traceparent: Option<String>,
        stream_sink: Option<Arc<dyn AgentStreamSink>>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        let run_id = run_id.into();
        let address = Self::durable_address(&run_id);

        let mut env = if let Some(mut existing) = self.load_envelope(&address).await? {
            // Fail-closed: any non-idempotent tool step left `Pending` by an abrupt crash
            // immediately transitions to `StepStatus::Unknown` before resuming!
            let promoted = existing
                .journal
                .fail_closed_interrupted_non_idempotent(now_epoch_ms());
            if let Some(unknown_step) = promoted.into_iter().next() {
                let mut st: AgentRunState = serde_json::from_value(existing.state_json.clone())?;
                let reason = format!(
                    "non-idempotent step `{unknown_step}` interrupted by crash; reconciliation required"
                );
                st.status = AgentRunStatus::BlockedByUnknown;
                st.last_error = Some(reason.clone());
                st.trace.push(AgentStepTrace {
                    step_id: unknown_step.clone(),
                    kind: String::from("tool"),
                    summary: format!("interrupted non-idempotent step `{unknown_step}` -> Unknown"),
                    status: String::from("unknown"),
                    input_tokens: 0,
                    output_tokens: 0,
                    cost_microdollars: 0,
                    latency_ms: 0,
                });
                existing.status = ExecutionStatus::BlockedByUnknown {
                    step_id: unknown_step.clone(),
                    reason,
                };
                existing.save_state(&st)?;
                self.persist_envelope(&address, &mut st, &existing, Vec::new())
                    .await?;
                return Ok(AgentTurnOutcome::BlockedByUnknown {
                    run_id,
                    step_id: unknown_step,
                });
            }
            existing
        } else {
            let gctx = GuardrailContext {
                run_id: run_id.clone(),
                agent_id: self.config.agent_id.clone(),
                actor_key: actor_key.storage_key(),
                traceparent: traceparent.clone(),
            };
            let mut init_trace = Vec::new();
            let mut sanitized_parts = Vec::with_capacity(parts.len());
            for part in parts {
                match part {
                    ContentPart::Text { text } => {
                        match self.guardrails.run_input(&gctx, &text).await {
                            StageOutcome::Proceed {
                                content,
                                modifications,
                            } => {
                                if !modifications.is_empty() {
                                    init_trace.push(AgentStepTrace {
                                        step_id: String::from("guardrail:input"),
                                        kind: String::from("guardrail"),
                                        summary: format!(
                                            "input sanitized: {}",
                                            modifications.join(", ")
                                        ),
                                        status: String::from("modified"),
                                        input_tokens: 0,
                                        output_tokens: 0,
                                        cost_microdollars: 0,
                                        latency_ms: 0,
                                    });
                                }
                                sanitized_parts.push(ContentPart::Text { text: content });
                            }
                            StageOutcome::Blocked {
                                guardrail,
                                category,
                                reason,
                            } => {
                                warn!(
                                    run_id = %run_id,
                                    guardrail = %guardrail,
                                    category = %category,
                                    "input guardrail blocked agent run"
                                );
                                let mut blocked_state = AgentRunState {
                                    run_id: run_id.clone(),
                                    agent_id: self.config.agent_id.clone(),
                                    model: self.config.model.clone(),
                                    actor_key: actor_key.storage_key(),
                                    peer,
                                    status: AgentRunStatus::GuardrailBlocked,
                                    iteration: 0,
                                    memory: AgentMemory::default(),
                                    usage: BudgetUsage::start(now_epoch_ms()),
                                    pending_approval: None,
                                    final_answer: None,
                                    last_error: Some(format!(
                                        "input guardrail ({category}): {reason}"
                                    )),
                                    traceparent,
                                    trace: vec![AgentStepTrace {
                                        step_id: String::from("guardrail:input"),
                                        kind: String::from("guardrail"),
                                        summary: format!(
                                            "{guardrail} blocked ({category}): {reason}"
                                        ),
                                        status: String::from("blocked"),
                                        input_tokens: 0,
                                        output_tokens: 0,
                                        cost_microdollars: 0,
                                        latency_ms: 0,
                                    }],
                                    handoffs: Vec::new(),
                                    receipt_seq: 0,
                                };
                                let mut blocked_env = DurableExecutionEnvelope::new(
                                    run_id.clone(),
                                    self.config.agent_id.clone(),
                                    AGENT_RUN_SCHEMA_VERSION,
                                    &blocked_state,
                                )?;
                                blocked_env.journal.record_completed(
                                    String::from("guardrail:input"),
                                    true,
                                    &json!({ "stage": "input", "category": category, "reason": reason }),
                                    now_epoch_ms(),
                                )?;
                                blocked_env.status = ExecutionStatus::Failed(reason.clone());
                                blocked_env.save_state(&blocked_state)?;
                                self.persist_envelope(
                                    &address,
                                    &mut blocked_state,
                                    &blocked_env,
                                    Vec::new(),
                                )
                                .await?;
                                return Ok(AgentTurnOutcome::GuardrailBlocked {
                                    run_id,
                                    stage: GuardrailStage::Input,
                                    category,
                                    reason,
                                    usage: blocked_state.usage,
                                });
                            }
                        }
                    }
                    other => sanitized_parts.push(other),
                }
            }

            let mut memory = AgentMemory::default();
            memory.push(ChatMessage::user_parts(sanitized_parts));
            let init = AgentRunState {
                run_id: run_id.clone(),
                agent_id: self.config.agent_id.clone(),
                model: self.config.model.clone(),
                actor_key: actor_key.storage_key(),
                peer,
                status: AgentRunStatus::Running,
                iteration: 0,
                memory,
                usage: BudgetUsage::start(now_epoch_ms()),
                pending_approval: None,
                final_answer: None,
                last_error: None,
                traceparent,
                trace: init_trace,
                handoffs: Vec::new(),
                receipt_seq: 0,
            };
            DurableExecutionEnvelope::new(
                run_id.clone(),
                self.config.agent_id.clone(),
                AGENT_RUN_SCHEMA_VERSION,
                &init,
            )?
        };

        self.drive_loop_with_options(&address, &mut env, None, stream_sink, ModelRole::Primary)
            .await
    }

    /// Run the durable `ReAct` loop and parse/validate the final answer against a
    /// `schemars::JsonSchema`-derived [`StructuredOutputSpec`], automatically issuing
    /// journaled corrective retry turns when JSON parsing or schema validation fails.
    #[expect(
        clippy::too_many_lines,
        reason = "orchestrates structured schema prompt injection, durable validation retries, and typed outcome mapping"
    )]
    pub async fn run_structured<T: DeserializeOwned + JsonSchema>(
        &self,
        run_id: impl Into<String>,
        actor_key: &OmniKey,
        peer: ChannelPeer,
        user_prompt: impl Into<String>,
        spec: StructuredOutputSpec,
        traceparent: Option<String>,
    ) -> Result<StructuredTurnOutcome<T>, AgentError> {
        let run_id = run_id.into();
        let address = Self::durable_address(&run_id);
        let prompt_with_schema = format!("{}\n\n{}", user_prompt.into(), spec.system_instruction());
        let mut outcome = self
            .start_or_resume(
                run_id.clone(),
                actor_key,
                peer,
                prompt_with_schema,
                traceparent,
            )
            .await?;

        let mut attempts = 0_usize;
        loop {
            match outcome {
                AgentTurnOutcome::Completed {
                    run_id: rid,
                    answer,
                    usage,
                    ..
                } => {
                    attempts = attempts.saturating_add(1);
                    match parse_and_validate_structured::<T>(&answer, &spec.schema) {
                        Ok((value, raw_json)) => {
                            return Ok(StructuredTurnOutcome::Completed(AgentOutput {
                                run_id: rid,
                                value,
                                raw_json,
                                attempts,
                                usage,
                            }));
                        }
                        Err(err) => {
                            if attempts > spec.max_retries {
                                return Err(AgentError::StructuredOutputFailed {
                                    schema_name: spec.name,
                                    attempts,
                                    last_error: err,
                                });
                            }
                            let mut env = self
                                .load_envelope(&address)
                                .await?
                                .ok_or_else(|| AgentError::RunNotFound(rid.clone()))?;
                            let mut state: AgentRunState =
                                serde_json::from_value(env.state_json.clone())?;
                            let retry_step_id = format!("structured_retry:{attempts}");
                            env.journal.record_completed(
                                retry_step_id.clone(),
                                true,
                                &json!({ "error": err }),
                                now_epoch_ms(),
                            )?;
                            state.status = AgentRunStatus::Running;
                            state.final_answer = None;
                            state.iteration = state.iteration.saturating_add(1);
                            state.memory.push(ChatMessage::user(format!(
                                "Your previous output failed validation for `{}` ({err}). Return ONLY a valid JSON document matching the schema.",
                                spec.name
                            )));
                            state.trace.push(AgentStepTrace {
                                step_id: retry_step_id,
                                kind: String::from("structured_retry"),
                                summary: format!("schema `{}` retry {attempts}: {err}", spec.name),
                                status: String::from("retrying"),
                                input_tokens: 0,
                                output_tokens: 0,
                                cost_microdollars: 0,
                                latency_ms: 0,
                            });
                            env.status = ExecutionStatus::Running;
                            env.output_json = None;
                            env.save_state(&state)?;
                            self.persist_envelope(&address, &mut state, &env, Vec::new())
                                .await?;
                            outcome = self
                                .drive_loop_with_options(
                                    &address,
                                    &mut env,
                                    None,
                                    None,
                                    ModelRole::StructuredRetry,
                                )
                                .await?;
                        }
                    }
                }
                AgentTurnOutcome::AwaitingApproval {
                    run_id: rid,
                    approval,
                    card,
                } => {
                    return Ok(StructuredTurnOutcome::AwaitingApproval {
                        run_id: rid,
                        approval,
                        card,
                    });
                }
                AgentTurnOutcome::BlockedByUnknown {
                    run_id: rid,
                    step_id,
                } => {
                    return Ok(StructuredTurnOutcome::BlockedByUnknown {
                        run_id: rid,
                        step_id,
                    });
                }
                AgentTurnOutcome::BudgetExceeded {
                    run_id: rid,
                    violation,
                    usage,
                } => {
                    return Ok(StructuredTurnOutcome::BudgetExceeded {
                        run_id: rid,
                        violation,
                        usage,
                    });
                }
                AgentTurnOutcome::GuardrailBlocked {
                    run_id: rid,
                    stage,
                    category,
                    reason,
                    usage,
                } => {
                    return Ok(StructuredTurnOutcome::GuardrailBlocked {
                        run_id: rid,
                        stage,
                        category,
                        reason,
                        usage,
                    });
                }
            }
        }
    }

    /// Resume an existing run directly by `run_id` (e.g. after process restart or reconciliation).
    pub async fn resume(&self, run_id: &str) -> Result<AgentTurnOutcome, AgentError> {
        let address = Self::durable_address(run_id);
        let mut env = self
            .load_envelope(&address)
            .await?
            .ok_or_else(|| AgentError::RunNotFound(run_id.to_owned()))?;

        let promoted = env
            .journal
            .fail_closed_interrupted_non_idempotent(now_epoch_ms());
        if let Some(unknown_step) = promoted.into_iter().next() {
            let mut st: AgentRunState = serde_json::from_value(env.state_json.clone())?;
            let reason = format!(
                "non-idempotent step `{unknown_step}` interrupted by crash; reconciliation required"
            );
            st.status = AgentRunStatus::BlockedByUnknown;
            st.last_error = Some(reason.clone());
            env.status = ExecutionStatus::BlockedByUnknown {
                step_id: unknown_step.clone(),
                reason,
            };
            env.save_state(&st)?;
            self.persist_envelope(&address, &mut st, &env, Vec::new())
                .await?;
            return Ok(AgentTurnOutcome::BlockedByUnknown {
                run_id: run_id.to_owned(),
                step_id: unknown_step,
            });
        }

        self.drive_loop(&address, &mut env, None).await
    }

    /// Approve (optionally with edited arguments) a pending HITL approval card, verifying
    /// click-time authorization, `@rev` fence, and JSON schema, minting `!Sync Grant<ToolApproved>`,
    /// and resuming the durable `ReAct` loop immediately!
    #[expect(
        clippy::too_many_arguments,
        reason = "thin delegating wrapper over decide_approval_with_sink preserving stable public signature"
    )]
    pub async fn decide_approval(
        &self,
        run_id: &str,
        approval_id: &str,
        expected_rev: Option<u64>,
        actor_peer: &ChannelPeer,
        linked_account: Option<&str>,
        user_roles: &[String],
        approve: bool,
        edited_args: Option<Value>,
        rejection_note: Option<String>,
    ) -> Result<(PendingApproval, AgentTurnOutcome), AgentError> {
        self.decide_approval_with_sink(
            run_id,
            approval_id,
            expected_rev,
            actor_peer,
            linked_account,
            user_roles,
            approve,
            edited_args,
            rejection_note,
            None,
        )
        .await
    }

    /// Variant of [`Self::decide_approval`] attaching a per-request [`AgentStreamSink`] to stream
    /// resumed assistant deltas live over SSE (AG-UI / A2A).
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "verifies approver identity, linked account, roles, revision fence, schema validation, awakeable settlement, and timer cancel atomically"
    )]
    pub async fn decide_approval_with_sink(
        &self,
        run_id: &str,
        approval_id: &str,
        expected_rev: Option<u64>,
        actor_peer: &ChannelPeer,
        linked_account: Option<&str>,
        user_roles: &[String],
        approve: bool,
        edited_args: Option<Value>,
        rejection_note: Option<String>,
        stream_sink: Option<Arc<dyn AgentStreamSink>>,
    ) -> Result<(PendingApproval, AgentTurnOutcome), AgentError> {
        let address = Self::durable_address(run_id);
        let mut env = self
            .load_envelope(&address)
            .await?
            .ok_or_else(|| AgentError::RunNotFound(run_id.to_owned()))?;
        let mut state: AgentRunState = serde_json::from_value(env.state_json.clone())?;

        let Some(mut pending) = state.pending_approval.take() else {
            return Err(AgentError::ApprovalNotFound(approval_id.to_owned()));
        };
        if pending.approval_id != approval_id || pending.status != ApprovalStatus::Pending {
            state.pending_approval = Some(pending);
            return Err(AgentError::ApprovalNotFound(approval_id.to_owned()));
        }
        if let Some(rev) = expected_rev
            && rev != pending.revision
        {
            state.pending_approval = Some(pending.clone());
            return Err(AgentError::StaleApprovalRevision {
                expected: pending.revision,
                got: rev,
            });
        }
        if !pending.is_authorized(actor_peer, linked_account, user_roles) {
            state.pending_approval = Some(pending);
            return Err(AgentError::UnauthorizedApprover {
                approval_id: approval_id.to_owned(),
                actor: actor_peer.user.canonical_id(),
            });
        }

        let decider = actor_peer.user.canonical_id();
        let now = now_epoch_ms();
        if pending.expires_at_ms > 0 && now >= pending.expires_at_ms {
            let expires_at_ms = pending.expires_at_ms;
            let expired_id = pending.approval_id.clone();
            self.persist_expired_approval(&address, &mut env, &mut state, pending, now)
                .await?;
            return Err(AgentError::ApprovalExpired {
                approval_id: expired_id,
                expires_at_ms,
            });
        }
        let awk_id = AwakeableId::new(pending.awakeable_id.clone());
        pending.revision = pending.revision.saturating_add(1);
        pending.decided_by = Some(decider.clone());

        let mut granted_audit = None;
        if approve {
            let final_args = match edited_args {
                Some(new_args) => {
                    validate_json_schema(&pending.parameters_schema, &new_args)
                        .map_err(AgentError::InvalidEditedArgs)?;
                    pending.audit_diff = compute_args_diff(&pending.original_args, &new_args);
                    new_args
                }
                None => pending.effective_args.clone(),
            };
            pending.effective_args = final_args;
            pending.status = ApprovalStatus::Approved;
            let audit = ApprovalAudit {
                approval_id: pending.approval_id.clone(),
                tool_name: pending.tool_name.clone(),
                approved_by: decider.clone(),
                edited_args_diff: pending.audit_diff.clone(),
            };
            let _ = env.awakeables.resolve(
                &awk_id,
                serde_json::to_vec(&json!({
                    "approved": true,
                    "args": pending.effective_args,
                    "audit": audit,
                }))?,
                Some(decider),
                now,
            )?;
            granted_audit = Some(audit);
        } else {
            pending.status = ApprovalStatus::Rejected;
            pending.decision_note =
                rejection_note.or_else(|| Some(String::from("Rejected by human")));
            let _ = env.awakeables.reject(
                &awk_id,
                pending
                    .decision_note
                    .clone()
                    .unwrap_or_else(|| String::from("Rejected")),
                false,
                now,
            )?;
        }

        state.trace.push(AgentStepTrace {
            step_id: pending.step_id.clone(),
            kind: String::from("hitl"),
            summary: format!(
                "HITL {} -> {:?} by {}",
                pending.tool_name,
                pending.status,
                pending.decided_by.as_deref().unwrap_or("unknown")
            ),
            status: format!("{:?}", pending.status).to_ascii_lowercase(),
            input_tokens: 0,
            output_tokens: 0,
            cost_microdollars: 0,
            latency_ms: 0,
        });

        let updated_ticket = pending.clone();
        // Keep the resolved ticket attached briefly so drive_loop consumes the decision cleanly.
        state.pending_approval = Some(pending);
        state.status = AgentRunStatus::Running;
        env.status = ExecutionStatus::Running;
        env.active_schedule_id = None;
        env.save_state(&state)?;
        let cancel_timer = vec![ScheduleOp::Cancel {
            schedule_id: format!("hitl_timeout:{}", updated_ticket.approval_id),
        }];
        self.persist_envelope(&address, &mut state, &env, cancel_timer)
            .await?;

        let outcome = self
            .drive_loop_with_sink(&address, &mut env, granted_audit, stream_sink)
            .await?;
        Ok((updated_ticket, outcome))
    }

    /// Approve or reject directly from a privileged operator interface (such as `relega-observer`
    /// TUI when `allow_mutations = true`), bypassing end-user peer matching with an explicit
    /// operator audit label.
    pub async fn operator_decide_approval(
        &self,
        run_id: &str,
        approval_id: &str,
        operator_id: &str,
        approve: bool,
        note: Option<String>,
    ) -> Result<(PendingApproval, AgentTurnOutcome), AgentError> {
        let address = Self::durable_address(run_id);
        let mut env = self
            .load_envelope(&address)
            .await?
            .ok_or_else(|| AgentError::RunNotFound(run_id.to_owned()))?;
        let mut state: AgentRunState = serde_json::from_value(env.state_json.clone())?;
        let Some(mut pending) = state.pending_approval.take() else {
            return Err(AgentError::ApprovalNotFound(approval_id.to_owned()));
        };
        if pending.approval_id != approval_id || pending.status != ApprovalStatus::Pending {
            state.pending_approval = Some(pending);
            return Err(AgentError::ApprovalNotFound(approval_id.to_owned()));
        }
        let now = now_epoch_ms();
        if pending.expires_at_ms > 0 && now >= pending.expires_at_ms {
            let expires_at_ms = pending.expires_at_ms;
            let expired_id = pending.approval_id.clone();
            self.persist_expired_approval(&address, &mut env, &mut state, pending, now)
                .await?;
            return Err(AgentError::ApprovalExpired {
                approval_id: expired_id,
                expires_at_ms,
            });
        }
        let awk_id = AwakeableId::new(pending.awakeable_id.clone());
        pending.revision = pending.revision.saturating_add(1);
        pending.decided_by = Some(operator_id.to_owned());

        let granted_audit = if approve {
            pending.status = ApprovalStatus::Approved;
            let audit = ApprovalAudit {
                approval_id: pending.approval_id.clone(),
                tool_name: pending.tool_name.clone(),
                approved_by: operator_id.to_owned(),
                edited_args_diff: None,
            };
            let _ = env.awakeables.resolve(
                &awk_id,
                serde_json::to_vec(&json!({
                    "approved": true,
                    "args": pending.effective_args,
                    "audit": audit,
                }))?,
                Some(operator_id.to_owned()),
                now,
            )?;
            Some(audit)
        } else {
            pending.status = ApprovalStatus::Rejected;
            pending.decision_note = note.or_else(|| Some(String::from("Rejected by operator")));
            let _ = env.awakeables.reject(
                &awk_id,
                pending
                    .decision_note
                    .clone()
                    .unwrap_or_else(|| String::from("Rejected")),
                false,
                now,
            )?;
            None
        };

        let updated_ticket = pending.clone();
        state.pending_approval = Some(pending);
        state.status = AgentRunStatus::Running;
        env.status = ExecutionStatus::Running;
        env.active_schedule_id = None;
        env.save_state(&state)?;
        let cancel_timer = vec![ScheduleOp::Cancel {
            schedule_id: format!("hitl_timeout:{}", updated_ticket.approval_id),
        }];
        self.persist_envelope(&address, &mut state, &env, cancel_timer)
            .await?;

        let outcome = self.drive_loop(&address, &mut env, granted_audit).await?;
        Ok((updated_ticket, outcome))
    }

    /// Handle the durable `ScheduleOp` HITL timeout: auto-rejects the pending approval,
    /// bumps `@rev` so the old card buttons can no longer be clicked, returns the updated
    /// card for in-place edit, and resumes the `ReAct` loop informing the LLM of the timeout.
    pub async fn handle_approval_timeout(
        &self,
        run_id: &str,
        approval_id: &str,
    ) -> Result<(PendingApproval, AgentTurnOutcome), AgentError> {
        let address = Self::durable_address(run_id);
        let mut env = self
            .load_envelope(&address)
            .await?
            .ok_or_else(|| AgentError::RunNotFound(run_id.to_owned()))?;
        let mut state: AgentRunState = serde_json::from_value(env.state_json.clone())?;
        let Some(mut pending) = state.pending_approval.take() else {
            return Err(AgentError::ApprovalNotFound(approval_id.to_owned()));
        };
        if pending.approval_id != approval_id || pending.status != ApprovalStatus::Pending {
            state.pending_approval = Some(pending);
            return Err(AgentError::ApprovalNotFound(approval_id.to_owned()));
        }

        let now = now_epoch_ms();
        let awk_id = AwakeableId::new(pending.awakeable_id.clone());
        pending.revision = pending.revision.saturating_add(1);
        pending.status = ApprovalStatus::TimedOut;
        pending.decided_by = Some(String::from("system:timeout"));
        pending.decision_note = Some(String::from("Approval timed out and was auto-rejected"));
        let _ =
            env.awakeables
                .reject(&awk_id, String::from("HITL approval timed out"), true, now)?;

        let updated_ticket = pending.clone();
        state.pending_approval = Some(pending);
        state.status = AgentRunStatus::Running;
        env.status = ExecutionStatus::Running;
        env.active_schedule_id = None;
        env.save_state(&state)?;
        self.persist_envelope(&address, &mut state, &env, Vec::new())
            .await?;

        let outcome = self.drive_loop(&address, &mut env, None).await?;
        Ok((updated_ticket, outcome))
    }

    /// Reconcile a non-idempotent tool step stuck in fail-closed `StepStatus::Unknown` and
    /// resume the durable `ReAct` loop.
    pub async fn reconcile_tool_step(
        &self,
        run_id: &str,
        step_id: &str,
        action: StepReconcileAction,
    ) -> Result<AgentTurnOutcome, AgentError> {
        let address = Self::durable_address(run_id);
        let mut env = self
            .load_envelope(&address)
            .await?
            .ok_or_else(|| AgentError::RunNotFound(run_id.to_owned()))?;
        let mut state: AgentRunState = serde_json::from_value(env.state_json.clone())?;
        let _ = env
            .journal
            .reconcile_step(step_id, action, now_epoch_ms())?;
        state.status = AgentRunStatus::Running;
        state.last_error = None;
        env.status = ExecutionStatus::Running;
        env.save_state(&state)?;
        self.persist_envelope(&address, &mut state, &env, Vec::new())
            .await?;
        self.drive_loop(&address, &mut env, None).await
    }

    /// Load the latest persisted [`AgentRunState`] for `run_id`, if present.
    pub async fn inspect_run(&self, run_id: &str) -> Result<Option<AgentRunState>, AgentError> {
        let address = Self::durable_address(run_id);
        let Some(env) = self.load_envelope(&address).await? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_value(env.state_json)?))
    }

    /// Scan durable storage for persisted `agent:*` runs, expire any overdue pending HITL
    /// approvals without executing their gated tools, and hydrate [`AgentTelemetryRegistry`] so
    /// `relega-inspect` / `relega-observer` operators can discover suspended runs after restart
    /// without knowing `run_id`.
    pub async fn recover_persisted_runs(&self) -> Result<Vec<AgentRunSnapshot>, AgentError> {
        let addresses = self.host.list_actor_addresses("agent:").await?;
        let now = now_epoch_ms();
        let mut recovered = Vec::with_capacity(addresses.len());
        for address in addresses {
            let Some(mut env) = self.load_envelope(&address).await? else {
                continue;
            };
            let Ok(mut state) = serde_json::from_value::<AgentRunState>(env.state_json.clone())
            else {
                continue;
            };
            let mut expired_now = false;
            if let Some(pending) = state.pending_approval.take() {
                if pending.status == ApprovalStatus::Pending
                    && pending.expires_at_ms > 0
                    && now >= pending.expires_at_ms
                {
                    self.persist_expired_approval(&address, &mut env, &mut state, pending, now)
                        .await?;
                    expired_now = true;
                } else {
                    state.pending_approval = Some(pending);
                }
            }
            let existing = self.telemetry.get_run(&state.run_id);
            let should_record = match existing {
                None => true,
                Some(prev) => {
                    expired_now
                        || prev.status != AgentRunStatus::Running
                        || state.usage.steps > prev.steps
                }
            };
            if should_record {
                self.telemetry.record_run(&state, &self.config.budget);
            }
            if let Some(snap) = self.telemetry.get_run(&state.run_id) {
                recovered.push(snap);
            }
        }
        Ok(recovered)
    }

    async fn persist_expired_approval(
        &self,
        address: &str,
        env: &mut DurableExecutionEnvelope,
        state: &mut AgentRunState,
        mut pending: PendingApproval,
        now: u64,
    ) -> Result<PendingApproval, AgentError> {
        let awk_id = AwakeableId::new(pending.awakeable_id.clone());
        pending.revision = pending.revision.saturating_add(1);
        pending.status = ApprovalStatus::TimedOut;
        pending.decided_by = Some(String::from("system:timeout"));
        pending.decision_note = Some(String::from("Approval expired before operator decision"));
        let _ = env
            .awakeables
            .reject(&awk_id, String::from("HITL approval timed out"), true, now);
        state.trace.push(AgentStepTrace {
            step_id: pending.step_id.clone(),
            kind: String::from("hitl"),
            summary: format!("HITL {} -> TimedOut (expired)", pending.tool_name),
            status: String::from("timed_out"),
            input_tokens: 0,
            output_tokens: 0,
            cost_microdollars: 0,
            latency_ms: 0,
        });
        let updated = pending.clone();
        let reason = format!(
            "HITL approval `{}` expired before decision",
            updated.approval_id
        );
        state.pending_approval = Some(pending);
        state.status = AgentRunStatus::Failed;
        state.last_error = Some(reason.clone());
        env.status = ExecutionStatus::Failed(reason);
        env.active_schedule_id = None;
        env.save_state(state)?;
        let cancel_timer = vec![ScheduleOp::Cancel {
            schedule_id: format!("hitl_timeout:{}", updated.approval_id),
        }];
        self.persist_envelope(address, state, env, cancel_timer)
            .await?;
        Ok(updated)
    }

    /// Time-Travel Fork & Replay: create a brand-new immutable branch run preserving
    /// `StepJournal` steps `0..=up_to_step` from `source_run_id` (leaving the original audit trail
    /// untouched), optionally overriding the prompt or step `up_to_step`'s tool output, and
    /// resume execution from step `up_to_step + 1` with zero duplicate LLM calls for kept steps.
    #[expect(
        clippy::too_many_lines,
        reason = "reconstructs branched memory, filtered StepJournal, optional override, and executes resumed loop"
    )]
    pub async fn fork_from_step(
        &self,
        source_run_id: &str,
        up_to_step: usize,
        override_spec: ForkOverride,
    ) -> Result<ForkResult, AgentError> {
        let src_address = Self::durable_address(source_run_id);
        let src_env = self
            .load_envelope(&src_address)
            .await?
            .ok_or_else(|| AgentError::RunNotFound(source_run_id.to_owned()))?;
        let src_state: AgentRunState = serde_json::from_value(src_env.state_json.clone())?;

        if src_state.trace.is_empty() || up_to_step >= src_state.trace.len() {
            return Err(AgentError::InvalidForkStep {
                run_id: source_run_id.to_owned(),
                requested: up_to_step,
                trace_len: src_state.trace.len(),
            });
        }

        let kept_trace = src_state.trace[..=up_to_step].to_vec();
        let keep_ids: BTreeSet<String> = kept_trace.iter().map(|t| t.step_id.clone()).collect();
        let mut forked_journal = src_env.journal.clone_filtered(&keep_ids);
        let copied_steps = kept_trace.len();

        let forked_run_id = override_spec
            .new_run_id
            .unwrap_or_else(|| format!("{source_run_id}#fork-{up_to_step}-{}", now_epoch_ms()));
        let fork_address = Self::durable_address(&forked_run_id);

        // Apply optional tool-output override on the terminal kept step when it is a tool call.
        let last_step_id = kept_trace
            .last()
            .map(|t| t.step_id.clone())
            .unwrap_or_default();
        if let Some(new_tool_out) = &override_spec.replace_tool_output
            && last_step_id.starts_with("tool:")
        {
            let idempotent = forked_journal
                .get(&last_step_id)
                .is_none_or(|rec| rec.idempotent);
            forked_journal.record_completed(
                last_step_id.clone(),
                idempotent,
                &ToolOutput::text(new_tool_out.clone()),
                now_epoch_ms(),
            )?;
        }

        // Reconstruct conversation memory deterministically from initial user prompt + kept steps.
        let mut rebuilt_messages = Vec::new();
        if let Some(first_user) = src_state
            .memory
            .messages
            .iter()
            .find(|m| matches!(m, ChatMessage::User { .. }))
        {
            rebuilt_messages.push(first_user.clone());
        }

        let mut last_llm_calls: BTreeMap<u32, Vec<ToolCall>> = BTreeMap::new();
        let mut highest_iter: u32 = 0;
        let mut last_was_llm_with_pending_tools = false;

        for step in &kept_trace {
            if let Some(iter_str) = step.step_id.strip_prefix("llm:")
                && let Ok(iter_num) = iter_str.parse::<u32>()
                && let Some(resp) = forked_journal.get_completed::<LlmResponse>(&step.step_id)?
            {
                highest_iter = highest_iter.max(iter_num);
                last_was_llm_with_pending_tools = !resp.tool_calls.is_empty();
                let _ = last_llm_calls.insert(iter_num, resp.tool_calls.clone());
                rebuilt_messages.push(ChatMessage::Assistant {
                    content: resp.content,
                    reasoning: resp.reasoning,
                    tool_calls: resp.tool_calls,
                });
            } else if let Some(rest) = step.step_id.strip_prefix("tool:") {
                let mut parts = rest.splitn(3, ':');
                if let (Some(iter_s), Some(idx_s), Some(tool_name)) =
                    (parts.next(), parts.next(), parts.next())
                    && let (Ok(iter_num), Ok(idx_num)) =
                        (iter_s.parse::<u32>(), idx_s.parse::<usize>())
                {
                    highest_iter = highest_iter.max(iter_num);
                    let call_id = last_llm_calls
                        .get(&iter_num)
                        .and_then(|calls| calls.get(idx_num))
                        .map_or_else(
                            || format!("fork_call_{iter_num}_{idx_num}"),
                            |c| c.id.clone(),
                        );
                    let content = forked_journal
                        .get_completed::<ToolOutput>(&step.step_id)?
                        .map_or_else(String::new, |o| o.content);
                    rebuilt_messages
                        .push(ChatMessage::tool_result(call_id, tool_name, content, false));
                    let total_for_iter = last_llm_calls.get(&iter_num).map_or(0, Vec::len);
                    last_was_llm_with_pending_tools = idx_num.saturating_add(1) < total_for_iter;
                }
            }
        }

        if let Some(new_prompt) = override_spec.replace_prompt {
            rebuilt_messages.push(ChatMessage::user(new_prompt));
            last_was_llm_with_pending_tools = false;
        }

        let next_iteration = if last_was_llm_with_pending_tools {
            highest_iter
        } else {
            highest_iter.saturating_add(1)
        };

        let mut fork_memory = src_state.memory.clone();
        fork_memory.messages = rebuilt_messages;

        let mut fork_trace = kept_trace;
        fork_trace.push(AgentStepTrace {
            step_id: format!("fork:{source_run_id}@{up_to_step}"),
            kind: String::from("fork"),
            summary: format!("branched from `{source_run_id}` step #{up_to_step}"),
            status: String::from("completed"),
            input_tokens: 0,
            output_tokens: 0,
            cost_microdollars: 0,
            latency_ms: 0,
        });

        let mut fork_state = AgentRunState {
            run_id: forked_run_id.clone(),
            agent_id: src_state.agent_id,
            model: src_state.model,
            actor_key: src_state.actor_key,
            peer: src_state.peer,
            status: AgentRunStatus::Running,
            iteration: next_iteration,
            memory: fork_memory,
            usage: BudgetUsage::start(now_epoch_ms()),
            pending_approval: None,
            final_answer: None,
            last_error: None,
            traceparent: src_state.traceparent,
            trace: fork_trace,
            handoffs: src_state.handoffs,
            receipt_seq: 0,
        };

        let mut fork_env = DurableExecutionEnvelope::new(
            forked_run_id.clone(),
            fork_state.agent_id.clone(),
            AGENT_RUN_SCHEMA_VERSION,
            &fork_state,
        )?;
        fork_env.journal = forked_journal;
        fork_env.save_state(&fork_state)?;
        self.persist_envelope(&fork_address, &mut fork_state, &fork_env, Vec::new())
            .await?;

        let outcome = self.drive_loop(&fork_address, &mut fork_env, None).await?;
        Ok(ForkResult {
            source_run_id: source_run_id.to_owned(),
            forked_run_id,
            forked_from_step: up_to_step,
            copied_steps,
            outcome,
        })
    }

    async fn drive_loop(
        &self,
        address: &str,
        env: &mut DurableExecutionEnvelope,
        pending_grant_audit: Option<ApprovalAudit>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        self.drive_loop_with_options(address, env, pending_grant_audit, None, ModelRole::Primary)
            .await
    }

    async fn drive_loop_with_sink(
        &self,
        address: &str,
        env: &mut DurableExecutionEnvelope,
        pending_grant_audit: Option<ApprovalAudit>,
        override_sink: Option<Arc<dyn AgentStreamSink>>,
    ) -> Result<AgentTurnOutcome, AgentError> {
        self.drive_loop_with_options(
            address,
            env,
            pending_grant_audit,
            override_sink,
            ModelRole::Primary,
        )
        .await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "durable ReAct loop coordinating memory compaction, journaled LLM steps, HITL awakeables, and parallel/barrier tool batches"
    )]
    async fn drive_loop_with_options(
        &self,
        address: &str,
        env: &mut DurableExecutionEnvelope,
        mut pending_grant_audit: Option<ApprovalAudit>,
        override_sink: Option<Arc<dyn AgentStreamSink>>,
        llm_role: ModelRole,
    ) -> Result<AgentTurnOutcome, AgentError> {
        let mut state: AgentRunState = serde_json::from_value(env.state_json.clone())?;

        if state.status == AgentRunStatus::Completed
            && let Some(answer) = state.final_answer.clone()
        {
            return Ok(AgentTurnOutcome::Completed {
                run_id: state.run_id.clone(),
                chunks: vec![answer.clone()],
                answer,
                usage: state.usage.clone(),
            });
        }
        if state.status == AgentRunStatus::BlockedByUnknown
            && let Some(rec) = env.journal.first_unknown()
        {
            return Ok(AgentTurnOutcome::BlockedByUnknown {
                run_id: state.run_id.clone(),
                step_id: rec.step_id.clone(),
            });
        }
        if state.status == AgentRunStatus::GuardrailBlocked {
            return Ok(AgentTurnOutcome::GuardrailBlocked {
                run_id: state.run_id.clone(),
                stage: GuardrailStage::Input,
                category: String::from("guardrail_blocked"),
                reason: state
                    .last_error
                    .clone()
                    .unwrap_or_else(|| String::from("blocked by guardrail")),
                usage: state.usage.clone(),
            });
        }
        if state.status == AgentRunStatus::AwaitingApproval
            && let Some(pending) = state.pending_approval.clone()
            && pending.status == ApprovalStatus::Pending
        {
            let card = pending.render_omni_screen();
            return Ok(AgentTurnOutcome::AwaitingApproval {
                run_id: state.run_id.clone(),
                approval: Box::new(pending),
                card,
            });
        }

        loop {
            // 1. Optional durable memory summarization (`WindowWithSummary`)
            state.memory.trim_sliding_window(&self.config.memory_policy);
            if let Some((epoch, prompt, to_compress)) = state
                .memory
                .pending_summarization(&self.config.memory_policy)
            {
                let sum_step_id = format!("summary:{epoch}");
                let summary_text =
                    if let Some(cached) = env.journal.get_completed::<String>(&sum_step_id)? {
                        cached
                    } else {
                        let mut msgs = vec![ChatMessage::system(prompt)];
                        if let Some(prev) = &state.memory.running_summary {
                            msgs.push(ChatMessage::system(format!("Previous summary:\n{prev}")));
                        }
                        msgs.extend(to_compress);
                        let sum_req = LlmRequest {
                            model: self.config.model.clone(),
                            messages: msgs,
                            tools: Vec::new(),
                            temperature: Some(0.0),
                            max_tokens: Some(512),
                            traceparent: state.traceparent.clone(),
                            cache_policy: PromptCachePolicy::Disabled,
                            reasoning_budget_tokens: None,
                        };
                        let resp = if let Some(router) = &self.model_router {
                            router.complete_role(ModelRole::Summarizer, sum_req).await?
                        } else {
                            self.provider.complete(sum_req).await?
                        };
                        let text = resp.content.unwrap_or_default();
                        env.journal.record_completed(
                            sum_step_id.clone(),
                            true,
                            &text,
                            now_epoch_ms(),
                        )?;
                        state.trace.push(AgentStepTrace {
                            step_id: sum_step_id,
                            kind: String::from("summary"),
                            summary: format!("compacted memory epoch {epoch}"),
                            status: String::from("completed"),
                            input_tokens: resp.usage.input_tokens,
                            output_tokens: resp.usage.output_tokens,
                            cost_microdollars: resp.usage.estimated_cost_microdollars,
                            latency_ms: 0,
                        });
                        text
                    };
                if let MemoryPolicy::WindowWithSummary { keep_recent, .. } =
                    self.config.memory_policy
                {
                    state.memory.apply_summary(summary_text, keep_recent);
                    env.save_state(&state)?;
                    self.persist_envelope(address, &mut state, env, Vec::new())
                        .await?;
                }
            }

            // 2. Durable LLM step (`llm:<iteration>`) — replay from StepJournal if already done!
            let iter = state.iteration;
            let llm_step_id = format!("llm:{iter}");
            let (llm_resp, streamed_chunks, replayed) = if let Some(cached) =
                env.journal.get_completed::<LlmResponse>(&llm_step_id)?
            {
                debug!(run_id = %state.run_id, step_id = %llm_step_id, "replaying journaled LLM step");
                let chunks = cached
                    .content
                    .as_ref()
                    .filter(|c| !c.is_empty())
                    .map(|c| vec![c.clone()])
                    .unwrap_or_default();
                (cached, chunks, true)
            } else {
                if let Err(violation) = state
                    .usage
                    .check_before_step(&self.config.budget, now_epoch_ms())
                {
                    return self
                        .halt_budget_exceeded(address, &mut state, env, violation)
                        .await;
                }

                // Optional long-term RAG memory retrieval on iteration 0 (provenance-filtered + injection-guarded)
                let rag_entries = if iter == 0
                    && let Some(store) = &self.memory_store
                    && let Some(query) = latest_user_query(&state.memory)
                {
                    let filter = MemorySearchFilter {
                        allow_untrusted: self.config.allow_untrusted_memory,
                        allowed_provenances: None,
                    };
                    let fetched = store
                        .search_filtered(&state.actor_key, &query, self.config.rag_top_k, &filter)
                        .await
                        .unwrap_or_default();
                    if self.config.allow_untrusted_memory {
                        let (safe, dropped) =
                            filter_untrusted_rag_entries(fetched, &PromptInjectionGuardrail::new());
                        if dropped > 0 {
                            warn!(
                                run_id = %state.run_id,
                                dropped,
                                "filtered prompt-injection patterns from untrusted RAG memory"
                            );
                        }
                        safe
                    } else {
                        fetched
                    }
                } else {
                    Vec::new()
                };

                let active_prompt = self.active_system_prompt_rendered(&state);
                let active_model = self.active_model(&state);
                let mut prompt_messages = state
                    .memory
                    .build_prompt_messages(active_prompt.as_deref(), &rag_entries);
                if let Some(resolver) = &self.media_resolver {
                    prompt_messages = materialize_messages(resolver, prompt_messages).await?;
                }
                let started = now_epoch_ms();
                let llm_req = LlmRequest {
                    model: active_model.to_owned(),
                    messages: prompt_messages,
                    tools: self.active_tool_schemas(&state),
                    temperature: self.config.temperature,
                    max_tokens: self.config.max_tokens,
                    traceparent: state.traceparent.clone(),
                    cache_policy: self.config.cache_policy.clone(),
                    reasoning_budget_tokens: self.config.reasoning_budget_tokens,
                };
                let (resp, chunks) = if self.config.stream_responses {
                    let stream_id = format!("{}:llm:{iter}", state.run_id);
                    let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<String>();
                    let sink = override_sink.clone().or_else(|| self.stream_sink.clone());
                    let stream_cfg = self.config.stream_config.clone();

                    let forward_fut = async move {
                        let mut collector = OmniStreamCollector::new(stream_id, stream_cfg);
                        let mut emitted_any = false;
                        while let Some(delta) = delta_rx.recv().await {
                            if delta.is_empty() {
                                continue;
                            }
                            emitted_any = true;
                            if let Some(frame) = collector.push_delta(&delta, now_epoch_ms())
                                && let Some(active_sink) = &sink
                            {
                                active_sink.on_frame(frame.clone()).await;
                            }
                        }
                        if emitted_any && let Some(active_sink) = &sink {
                            let spec = collector.finish(false, ChannelOptions::default());
                            if let Some(final_frame) = spec.frames.last() {
                                active_sink.on_frame(final_frame.clone()).await;
                            }
                        }
                    };
                    let provider_fut = async {
                        if let Some(router) = &self.model_router
                            && llm_role != ModelRole::Primary
                        {
                            router.stream_role(llm_role, llm_req, Some(delta_tx)).await
                        } else {
                            self.provider
                                .stream_complete_to(llm_req, Some(delta_tx))
                                .await
                        }
                    };
                    let (stream_res, ()) = tokio::join!(provider_fut, forward_fut);
                    let streamed = stream_res?;
                    (streamed.response, streamed.chunks)
                } else {
                    let resp = if let Some(router) = &self.model_router
                        && llm_role != ModelRole::Primary
                    {
                        router.complete_role(llm_role, llm_req).await?
                    } else {
                        self.provider.complete(llm_req).await?
                    };
                    let chunks = resp
                        .content
                        .as_ref()
                        .filter(|c| !c.is_empty())
                        .map(|c| vec![c.clone()])
                        .unwrap_or_default();
                    (resp, chunks)
                };
                let latency_ms = now_epoch_ms().saturating_sub(started);

                if let Err(violation) = state.usage.record_llm_usage(
                    &self.config.budget,
                    resp.usage.input_tokens,
                    resp.usage.cached_input_tokens,
                    resp.usage.output_tokens,
                    resp.usage.reasoning_tokens,
                    resp.usage.estimated_cost_microdollars,
                ) {
                    return self
                        .halt_budget_exceeded(address, &mut state, env, violation)
                        .await;
                }

                env.journal
                    .record_completed(llm_step_id.clone(), true, &resp, now_epoch_ms())?;
                state.memory.push(ChatMessage::Assistant {
                    content: resp.content.clone(),
                    reasoning: resp.reasoning.clone(),
                    tool_calls: resp.tool_calls.clone(),
                });
                state.trace.push(AgentStepTrace {
                    step_id: llm_step_id.clone(),
                    kind: String::from("llm"),
                    summary: format!(
                        "{} -> {} tool_calls",
                        self.config.model,
                        resp.tool_calls.len()
                    ),
                    status: String::from("completed"),
                    input_tokens: resp.usage.input_tokens,
                    output_tokens: resp.usage.output_tokens,
                    cost_microdollars: resp.usage.estimated_cost_microdollars,
                    latency_ms,
                });
                env.save_state(&state)?;
                self.persist_envelope(address, &mut state, env, Vec::new())
                    .await?;
                (resp, chunks, false)
            };

            let _ = replayed;

            // 3. No tool calls -> evaluate output guardrails -> final answer!
            if llm_resp.tool_calls.is_empty() {
                let raw_answer = llm_resp.content.unwrap_or_default();
                let gctx = Self::guardrail_context(&state);
                let (answer, chunks) = match self.guardrails.run_output(&gctx, &raw_answer).await {
                    StageOutcome::Proceed {
                        content,
                        modifications,
                    } => {
                        let out_chunks = if !modifications.is_empty() {
                            state.trace.push(AgentStepTrace {
                                step_id: format!("guardrail:output:{iter}"),
                                kind: String::from("guardrail"),
                                summary: format!("output sanitized: {}", modifications.join(", ")),
                                status: String::from("modified"),
                                input_tokens: 0,
                                output_tokens: 0,
                                cost_microdollars: 0,
                                latency_ms: 0,
                            });
                            vec![content.clone()]
                        } else if streamed_chunks.is_empty() && !content.is_empty() {
                            vec![content.clone()]
                        } else {
                            streamed_chunks
                        };
                        (content, out_chunks)
                    }
                    StageOutcome::Blocked {
                        guardrail,
                        category,
                        reason,
                    } => {
                        let step_id = format!("guardrail:output:{iter}");
                        return self
                            .halt_guardrail_blocked(
                                address,
                                &mut state,
                                env,
                                GuardrailStage::Output,
                                &step_id,
                                &guardrail,
                                category,
                                reason,
                            )
                            .await;
                    }
                };
                state.status = AgentRunStatus::Completed;
                state.final_answer = Some(answer.clone());
                state.pending_approval = None;
                env.status = ExecutionStatus::Completed;
                env.output_json = Some(Value::String(answer.clone()));
                env.save_state(&state)?;
                self.persist_envelope(address, &mut state, env, Vec::new())
                    .await?;
                info!(
                    run_id = %state.run_id,
                    steps = state.usage.steps,
                    input_tokens = state.usage.input_tokens,
                    output_tokens = state.usage.output_tokens,
                    "durable agent run completed"
                );
                return Ok(AgentTurnOutcome::Completed {
                    run_id: state.run_id.clone(),
                    chunks,
                    answer,
                    usage: state.usage.clone(),
                });
            }

            // 4. Execute requested tool calls with barrier-batched concurrency:
            //    - Consecutive `idempotent && AutoApprove` non-handoff tools execute concurrently
            //      via `JoinSet` bounded by `max_parallel_tools` with per-tool `tool_timeout_ms`
            //      and error isolation, committing to `StepJournal` and `AgentMemory` strictly in
            //      original `idx` order.
            //    - Any non-idempotent tool, HITL tool, handoff (`transfer_to_*`), unknown tool, or
            //      already-journaled step acts as an ordering barrier.
            let mut cursor = 0_usize;
            while cursor < llm_resp.tool_calls.len() {
                if self.is_parallel_batch_eligible(
                    &state,
                    env,
                    iter,
                    cursor,
                    &llm_resp.tool_calls[cursor],
                ) {
                    let batch_start = cursor;
                    let mut batch_end = cursor + 1;
                    while batch_end < llm_resp.tool_calls.len()
                        && self.is_parallel_batch_eligible(
                            &state,
                            env,
                            iter,
                            batch_end,
                            &llm_resp.tool_calls[batch_end],
                        )
                    {
                        batch_end += 1;
                    }
                    if let Some(early_outcome) = self
                        .execute_parallel_tool_batch(
                            address,
                            &mut state,
                            env,
                            iter,
                            batch_start,
                            &llm_resp.tool_calls[batch_start..batch_end],
                        )
                        .await?
                    {
                        return Ok(early_outcome);
                    }
                    cursor = batch_end;
                    continue;
                }

                let idx = cursor;
                cursor += 1;
                let call = &llm_resp.tool_calls[idx];
                // 4.0 Multi-agent handoff (`transfer_to_<specialist>`)
                if let Some(target_id) = call.name.strip_prefix(HANDOFF_TOOL_PREFIX)
                    && let Some(target) = self.handoffs.get(target_id)
                {
                    let handoff_step_id = format!("handoff:{iter}:{target_id}");
                    if env.journal.get(&handoff_step_id).is_some() {
                        continue;
                    }
                    if state.handoffs.len() >= self.config.max_handoffs {
                        let msg = format!(
                            "handoff limit reached ({} max handoffs)",
                            self.config.max_handoffs
                        );
                        env.journal.record_completed(
                            handoff_step_id,
                            true,
                            &ToolOutput::text(&msg),
                            now_epoch_ms(),
                        )?;
                        state
                            .memory
                            .push(ChatMessage::tool_result(&call.id, &call.name, msg, true));
                        continue;
                    }
                    let reason = call
                        .arguments
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("specialist escalation")
                        .to_owned();
                    let record = HandoffRecord {
                        from_agent: state.agent_id.clone(),
                        to_agent: target.target_agent_id.clone(),
                        reason: reason.clone(),
                        at_iteration: iter,
                    };
                    env.journal.record_completed(
                        handoff_step_id.clone(),
                        true,
                        &record,
                        now_epoch_ms(),
                    )?;
                    state.agent_id.clone_from(&target.target_agent_id);
                    if let Some(model) = &target.model {
                        state.model.clone_from(model);
                    }
                    state.handoffs.push(record);
                    state.memory.push(ChatMessage::tool_result(
                        &call.id,
                        &call.name,
                        format!(
                            "Transferred control to specialist `{}` ({reason}).",
                            target.target_agent_id
                        ),
                        false,
                    ));
                    state.trace.push(AgentStepTrace {
                        step_id: handoff_step_id,
                        kind: String::from("handoff"),
                        summary: format!("-> {} ({reason})", target.target_agent_id),
                        status: String::from("completed"),
                        input_tokens: 0,
                        output_tokens: 0,
                        cost_microdollars: 0,
                        latency_ms: 0,
                    });
                    env.save_state(&state)?;
                    self.persist_envelope(address, &mut state, env, Vec::new())
                        .await?;
                    break;
                }

                let tool_step_id = format!("tool:{iter}:{idx}:{}", call.name);

                // Already finished before a restart? Skip cleanly without re-executing!
                if let Some(rec) = env.journal.get(&tool_step_id) {
                    match &rec.status {
                        StepStatus::Completed { .. } => continue,
                        StepStatus::Unknown { reason, .. } => {
                            state.status = AgentRunStatus::BlockedByUnknown;
                            env.status = ExecutionStatus::BlockedByUnknown {
                                step_id: tool_step_id.clone(),
                                reason: reason.clone(),
                            };
                            env.save_state(&state)?;
                            self.persist_envelope(address, &mut state, env, Vec::new())
                                .await?;
                            return Ok(AgentTurnOutcome::BlockedByUnknown {
                                run_id: state.run_id.clone(),
                                step_id: tool_step_id,
                            });
                        }
                        StepStatus::Pending | StepStatus::Failed { .. } => {}
                    }
                }

                // 4.1 Evaluate ToolGuardrail pipeline before HITL or tool execution
                let gctx = Self::guardrail_context(&state);
                if let StageOutcome::Blocked {
                    guardrail,
                    category,
                    reason,
                } = self
                    .guardrails
                    .run_tool(&gctx, &call.name, &call.arguments)
                    .await
                {
                    let step_id = format!("guardrail:tool:{iter}:{idx}");
                    return self
                        .halt_guardrail_blocked(
                            address,
                            &mut state,
                            env,
                            GuardrailStage::Tool,
                            &step_id,
                            &guardrail,
                            category,
                            reason,
                        )
                        .await;
                }

                let Some(tool) = self.resolve_active_tool(&state, &call.name) else {
                    let err_msg = format!("unknown tool `{}`", call.name);
                    env.journal.record_completed(
                        tool_step_id.clone(),
                        true,
                        &ToolOutput::text(&err_msg),
                        now_epoch_ms(),
                    )?;
                    state.memory.push(ChatMessage::tool_result(
                        &call.id, &call.name, err_msg, true,
                    ));
                    continue;
                };

                let schema = tool.schema();
                let mut effective_args = call.arguments.clone();
                let mut approved_audit: Option<ApprovalAudit> = None;

                // 4a. Check HITL ApprovalPolicy
                if let ToolApprovalPolicy::RequireApproval {
                    target,
                    timeout_secs,
                    allow_arg_edit,
                } = &schema.approval
                {
                    let existing_for_step = state
                        .pending_approval
                        .as_ref()
                        .filter(|p| p.step_id == tool_step_id)
                        .cloned();

                    match existing_for_step {
                        None => {
                            // Pause run, allocate Awakeable + ScheduleOp timeout, free worker!
                            let approval_id = format!("{}:{tool_step_id}", state.run_id);
                            let seq = env.next_seq();
                            let awk = AwakeableId::for_execution(address, &state.run_id, seq);
                            let now = now_epoch_ms();
                            let expires = now.saturating_add(timeout_secs.saturating_mul(1_000));
                            let schedule_id = format!("hitl_timeout:{approval_id}");
                            env.awakeables.register(
                                awk.clone(),
                                "hitl_approval",
                                now,
                                Some(expires),
                                Some(schedule_id.clone()),
                            )?;
                            let ticket = PendingApproval {
                                approval_id: approval_id.clone(),
                                run_id: state.run_id.clone(),
                                step_id: tool_step_id.clone(),
                                awakeable_id: awk.as_str().to_owned(),
                                tool_name: call.name.clone(),
                                tool_description: schema.description.clone(),
                                parameters_schema: schema.parameters.clone(),
                                original_args: call.arguments.clone(),
                                effective_args: call.arguments.clone(),
                                requester_user: state.peer.user.canonical_id(),
                                target: target.clone(),
                                allow_arg_edit: *allow_arg_edit,
                                revision: 1,
                                created_at_ms: now,
                                expires_at_ms: expires,
                                status: ApprovalStatus::Pending,
                                decided_by: None,
                                decision_note: None,
                                audit_diff: None,
                            };
                            let card = ticket.render_omni_screen();
                            state.pending_approval = Some(ticket.clone());
                            state.status = AgentRunStatus::AwaitingApproval;
                            env.status = ExecutionStatus::WaitingAwakeable {
                                id: awk,
                                tag: String::from("hitl_approval"),
                            };
                            env.active_schedule_id = Some(schedule_id.clone());
                            env.save_state(&state)?;

                            let timeout_payload = serde_json::to_vec(&json!({
                                "run_id": state.run_id,
                                "approval_id": approval_id,
                            }))?;
                            let schedule_ops = vec![ScheduleOp::Upsert(ScheduleSpec::one_shot(
                                schedule_id,
                                address,
                                AGENT_HITL_TIMEOUT_HANDLER,
                                timeout_payload,
                                expires.max(now.saturating_add(1_000)),
                            ))];
                            self.persist_envelope(address, &mut state, env, schedule_ops)
                                .await?;

                            return Ok(AgentTurnOutcome::AwaitingApproval {
                                run_id: state.run_id.clone(),
                                approval: Box::new(ticket),
                                card,
                            });
                        }
                        Some(ticket) if ticket.status == ApprovalStatus::Pending => {
                            let card = ticket.render_omni_screen();
                            return Ok(AgentTurnOutcome::AwaitingApproval {
                                run_id: state.run_id.clone(),
                                approval: Box::new(ticket),
                                card,
                            });
                        }
                        Some(ticket) if ticket.status == ApprovalStatus::Approved => {
                            effective_args = ticket.effective_args.clone();
                            approved_audit = pending_grant_audit.take().or_else(|| {
                                Some(ApprovalAudit {
                                    approval_id: ticket.approval_id.clone(),
                                    tool_name: ticket.tool_name.clone(),
                                    approved_by: ticket
                                        .decided_by
                                        .clone()
                                        .unwrap_or_else(|| String::from("approved")),
                                    edited_args_diff: ticket.audit_diff.clone(),
                                })
                            });
                            state.pending_approval = None;
                        }
                        Some(ticket) => {
                            // Rejected or TimedOut -> record deterministic tool error & continue ReAct!
                            let reason = ticket
                                .decision_note
                                .unwrap_or_else(|| format!("HITL status: {:?}", ticket.status));
                            state.pending_approval = None;
                            env.journal.record_completed(
                                tool_step_id.clone(),
                                true,
                                &ToolOutput::text(&reason),
                                now_epoch_ms(),
                            )?;
                            state
                                .memory
                                .push(ChatMessage::tool_result(&call.id, &call.name, reason, true));
                            env.save_state(&state)?;
                            self.persist_envelope(address, &mut state, env, Vec::new())
                                .await?;
                            continue;
                        }
                    }
                }

                // 4b. Duplicate tool-call loop guard
                let canonical_args = effective_args.to_string();
                if let Err(violation) =
                    state
                        .usage
                        .record_tool_call(&self.config.budget, &call.name, &canonical_args)
                {
                    return self
                        .halt_budget_exceeded(address, &mut state, env, violation)
                        .await;
                }

                // 4c. Pre-step barrier for non-idempotent tools: flush `Pending` BEFORE side effect!
                if !schema.idempotent {
                    env.journal
                        .record_pending(tool_step_id.clone(), false, now_epoch_ms());
                    env.save_state(&state)?;
                    self.persist_envelope(address, &mut state, env, Vec::new())
                        .await?;
                }

                // 4d. Invoke tool (minting `!Sync Grant<ToolApproved>` when HITL-approved)
                let tool_ctx = ToolContext {
                    run_id: state.run_id.clone(),
                    step_id: tool_step_id.clone(),
                    actor_key: parse_actor_key(&state.actor_key, &state.peer),
                    peer: state.peer.clone(),
                    traceparent: state.traceparent.clone(),
                    approval_audit: approved_audit.clone(),
                };
                let started = now_epoch_ms();
                let exec_fut = async {
                    if let Some(audit) = approved_audit {
                        let grant = ToolApproved::mint(audit);
                        tool.execute_approved(&tool_ctx, effective_args, grant)
                            .await
                    } else {
                        tool.execute(&tool_ctx, effective_args).await
                    }
                };
                let exec_res = if self.config.tool_timeout_ms > 0 {
                    if let Ok(res) =
                        timeout(Duration::from_millis(self.config.tool_timeout_ms), exec_fut).await
                    {
                        res
                    } else {
                        let msg = format!(
                            "tool `{}` timed out after {}ms",
                            call.name, self.config.tool_timeout_ms
                        );
                        if schema.idempotent {
                            Err(ToolError::definite(msg))
                        } else {
                            Err(ToolError::ambiguous(msg))
                        }
                    }
                } else {
                    exec_fut.await
                };
                let latency_ms = now_epoch_ms().saturating_sub(started);

                match exec_res {
                    Err(err) if !schema.idempotent && err.ambiguous_effect => {
                        warn!(
                            run_id = %state.run_id,
                            step_id = %tool_step_id,
                            error = %err.message,
                            "non-idempotent tool failed ambiguously; transitioning fail-closed to Unknown"
                        );
                        env.journal.record_unknown(
                            tool_step_id.clone(),
                            err.message.clone(),
                            None,
                            now_epoch_ms(),
                        );
                        state.status = AgentRunStatus::BlockedByUnknown;
                        state.last_error = Some(err.message.clone());
                        env.status = ExecutionStatus::BlockedByUnknown {
                            step_id: tool_step_id.clone(),
                            reason: err.message,
                        };
                        state.trace.push(AgentStepTrace {
                            step_id: tool_step_id.clone(),
                            kind: String::from("tool"),
                            summary: format!("{} -> Unknown (fail-closed)", call.name),
                            status: String::from("unknown"),
                            input_tokens: 0,
                            output_tokens: 0,
                            cost_microdollars: 0,
                            latency_ms,
                        });
                        env.save_state(&state)?;
                        self.persist_envelope(address, &mut state, env, Vec::new())
                            .await?;
                        return Ok(AgentTurnOutcome::BlockedByUnknown {
                            run_id: state.run_id.clone(),
                            step_id: tool_step_id,
                        });
                    }
                    other => {
                        record_tool_outcome(
                            &mut state,
                            env,
                            call,
                            tool_step_id,
                            schema.idempotent,
                            other,
                            latency_ms,
                        )?;
                    }
                }
                env.save_state(&state)?;
                self.persist_envelope(address, &mut state, env, Vec::new())
                    .await?;
            }

            // Advance to next ReAct iteration
            state.iteration = state.iteration.saturating_add(1);
            env.save_state(&state)?;
            self.persist_envelope(address, &mut state, env, Vec::new())
                .await?;
        }
    }

    fn is_parallel_batch_eligible(
        &self,
        state: &AgentRunState,
        env: &DurableExecutionEnvelope,
        iter: u32,
        idx: usize,
        call: &ToolCall,
    ) -> bool {
        if let Some(target_id) = call.name.strip_prefix(HANDOFF_TOOL_PREFIX)
            && self.handoffs.contains_key(target_id)
        {
            return false;
        }
        let step_id = format!("tool:{iter}:{idx}:{}", call.name);
        if env.journal.get(&step_id).is_some() {
            return false;
        }
        let Some(tool) = self.resolve_active_tool(state, &call.name) else {
            return false;
        };
        let schema = tool.schema();
        schema.idempotent && matches!(schema.approval, ToolApprovalPolicy::AutoApprove)
    }

    async fn preflight_parallel_tool_batch(
        &self,
        address: &str,
        state: &mut AgentRunState,
        env: &mut DurableExecutionEnvelope,
        iter: u32,
        batch_start: usize,
        batch_calls: &[ToolCall],
    ) -> Result<Option<AgentTurnOutcome>, AgentError> {
        let gctx = Self::guardrail_context(state);
        for (offset, call) in batch_calls.iter().enumerate() {
            let idx = batch_start + offset;
            if let StageOutcome::Blocked {
                guardrail,
                category,
                reason,
            } = self
                .guardrails
                .run_tool(&gctx, &call.name, &call.arguments)
                .await
            {
                let step_id = format!("guardrail:tool:{iter}:{idx}");
                let outcome = self
                    .halt_guardrail_blocked(
                        address,
                        state,
                        env,
                        GuardrailStage::Tool,
                        &step_id,
                        &guardrail,
                        category,
                        reason,
                    )
                    .await?;
                return Ok(Some(outcome));
            }
            let canonical_args = call.arguments.to_string();
            if let Err(violation) =
                state
                    .usage
                    .record_tool_call(&self.config.budget, &call.name, &canonical_args)
            {
                let outcome = self
                    .halt_budget_exceeded(address, state, env, violation)
                    .await?;
                return Ok(Some(outcome));
            }
        }
        Ok(None)
    }

    async fn execute_parallel_tool_batch(
        &self,
        address: &str,
        state: &mut AgentRunState,
        env: &mut DurableExecutionEnvelope,
        iter: u32,
        batch_start: usize,
        batch_calls: &[ToolCall],
    ) -> Result<Option<AgentTurnOutcome>, AgentError> {
        if let Some(outcome) = self
            .preflight_parallel_tool_batch(address, state, env, iter, batch_start, batch_calls)
            .await?
        {
            return Ok(Some(outcome));
        }

        let concurrency = self.config.max_parallel_tools.max(1);
        let timeout_ms = self.config.tool_timeout_ms;
        let semaphore = Arc::new(Semaphore::new(concurrency));
        let mut join_set = JoinSet::new();

        for (offset, call) in batch_calls.iter().enumerate() {
            let idx = batch_start + offset;
            let tool_step_id = format!("tool:{iter}:{idx}:{}", call.name);
            let Some(tool) = self.resolve_active_tool(state, &call.name).cloned() else {
                continue;
            };
            let tool_ctx = ToolContext {
                run_id: state.run_id.clone(),
                step_id: tool_step_id,
                actor_key: parse_actor_key(&state.actor_key, &state.peer),
                peer: state.peer.clone(),
                traceparent: state.traceparent.clone(),
                approval_audit: None,
            };
            let args = call.arguments.clone();
            let tool_name = call.name.clone();
            let sem = Arc::clone(&semaphore);

            join_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        offset,
                        Err(ToolError::definite("parallel tool semaphore closed")),
                        0_u64,
                    );
                };
                let started = now_epoch_ms();
                let res = if timeout_ms > 0 {
                    if let Ok(r) = timeout(
                        Duration::from_millis(timeout_ms),
                        tool.execute(&tool_ctx, args),
                    )
                    .await
                    {
                        r
                    } else {
                        Err(ToolError::definite(format!(
                            "tool `{tool_name}` timed out after {timeout_ms}ms"
                        )))
                    }
                } else {
                    tool.execute(&tool_ctx, args).await
                };
                let latency_ms = now_epoch_ms().saturating_sub(started);
                (offset, res, latency_ms)
            });
        }

        let mut results: BTreeMap<usize, (Result<ToolOutput, ToolError>, u64)> = BTreeMap::new();
        while let Some(joined) = join_set.join_next().await {
            if let Ok((offset, res, latency_ms)) = joined {
                let _ = results.insert(offset, (res, latency_ms));
            }
        }

        // Commit strictly in original call order `batch_start..batch_end` for deterministic replay.
        for (offset, call) in batch_calls.iter().enumerate() {
            let idx = batch_start + offset;
            let tool_step_id = format!("tool:{iter}:{idx}:{}", call.name);
            let (exec_res, latency_ms) = results.remove(&offset).unwrap_or_else(|| {
                (
                    Err(ToolError::definite(format!(
                        "parallel tool `{}` task panicked or was cancelled",
                        call.name
                    ))),
                    0,
                )
            });
            record_tool_outcome(state, env, call, tool_step_id, true, exec_res, latency_ms)?;
        }

        env.save_state(state)?;
        self.persist_envelope(address, state, env, Vec::new())
            .await?;
        Ok(None)
    }

    fn active_system_prompt<'a>(&'a self, state: &AgentRunState) -> Option<&'a str> {
        if let Some(target) = self.handoffs.get(&state.agent_id) {
            return Some(target.system_prompt.as_str());
        }
        self.config.system_prompt.as_deref()
    }

    fn active_system_prompt_rendered(&self, state: &AgentRunState) -> Option<String> {
        let base = self.active_system_prompt(state);
        let catalog = self
            .skills
            .as_deref()
            .and_then(SkillCatalog::render_catalog_prompt);
        match (base, catalog) {
            (Some(b), Some(c)) => Some(format!("{b}\n\n{c}")),
            (Some(b), None) => Some(b.to_owned()),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        }
    }

    fn active_model<'a>(&'a self, state: &'a AgentRunState) -> &'a str {
        if !state.model.is_empty() {
            return state.model.as_str();
        }
        self.config.model.as_str()
    }

    fn active_tool_schemas(&self, state: &AgentRunState) -> Vec<ToolSchema> {
        let mut schemas = self
            .handoffs
            .get(&state.agent_id)
            .map_or_else(|| self.tools.schemas(), |t| t.tools.schemas());
        for target in self.handoffs.values() {
            if target.target_agent_id != state.agent_id {
                schemas.push(target.tool_schema());
            }
        }
        schemas
    }

    fn resolve_active_tool(
        &self,
        state: &AgentRunState,
        name: &str,
    ) -> Option<&Arc<dyn AgentTool>> {
        if let Some(target) = self.handoffs.get(&state.agent_id) {
            return target.tools.get(name);
        }
        self.tools.get(name)
    }

    fn guardrail_context(state: &AgentRunState) -> GuardrailContext {
        GuardrailContext {
            run_id: state.run_id.clone(),
            agent_id: state.agent_id.clone(),
            actor_key: state.actor_key.clone(),
            traceparent: state.traceparent.clone(),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "commits terminal guardrail block to StepJournal, trace, and DurableHost atomically"
    )]
    async fn halt_guardrail_blocked(
        &self,
        address: &str,
        state: &mut AgentRunState,
        env: &mut DurableExecutionEnvelope,
        guardrail_stage: GuardrailStage,
        step_id: &str,
        guardrail: &str,
        category: String,
        reason: String,
    ) -> Result<AgentTurnOutcome, AgentError> {
        warn!(
            run_id = %state.run_id,
            stage = %guardrail_stage,
            guardrail = %guardrail,
            category = %category,
            "guardrail blocked agent run"
        );
        env.journal.record_completed(
            step_id.to_owned(),
            true,
            &json!({ "stage": guardrail_stage, "guardrail": guardrail, "category": category, "reason": reason }),
            now_epoch_ms(),
        )?;
        state.status = AgentRunStatus::GuardrailBlocked;
        state.last_error = Some(format!(
            "{guardrail_stage} guardrail ({category}): {reason}"
        ));
        state.trace.push(AgentStepTrace {
            step_id: step_id.to_owned(),
            kind: String::from("guardrail"),
            summary: format!("{guardrail} blocked {guardrail_stage} ({category}): {reason}"),
            status: String::from("blocked"),
            input_tokens: 0,
            output_tokens: 0,
            cost_microdollars: 0,
            latency_ms: 0,
        });
        env.status = ExecutionStatus::Failed(reason.clone());
        env.save_state(state)?;
        self.persist_envelope(address, state, env, Vec::new())
            .await?;
        Ok(AgentTurnOutcome::GuardrailBlocked {
            run_id: state.run_id.clone(),
            stage: guardrail_stage,
            category,
            reason,
            usage: state.usage.clone(),
        })
    }

    async fn halt_budget_exceeded(
        &self,
        address: &str,
        state: &mut AgentRunState,
        env: &mut DurableExecutionEnvelope,
        violation: BudgetViolation,
    ) -> Result<AgentTurnOutcome, AgentError> {
        let msg = violation.to_string();
        state.status = AgentRunStatus::BudgetExceeded;
        state.last_error = Some(msg.clone());
        env.status = ExecutionStatus::Failed(msg);
        env.save_state(state)?;
        self.persist_envelope(address, state, env, Vec::new())
            .await?;
        Ok(AgentTurnOutcome::BudgetExceeded {
            run_id: state.run_id.clone(),
            violation,
            usage: state.usage.clone(),
        })
    }

    async fn load_envelope(
        &self,
        address: &str,
    ) -> Result<Option<DurableExecutionEnvelope>, AgentError> {
        let Some(actor) = self.host.actor(address).await? else {
            return Ok(None);
        };
        if actor.snapshot.is_empty() {
            return Ok(None);
        }
        Ok(Some(DurableExecutionEnvelope::decode_bytes(
            &actor.snapshot,
        )?))
    }

    async fn persist_envelope(
        &self,
        address: &str,
        state: &mut AgentRunState,
        env: &DurableExecutionEnvelope,
        schedule_ops: Vec<ScheduleOp>,
    ) -> Result<(), AgentError> {
        let actor = match self.host.actor(address).await? {
            Some(existing)
                if existing.owner_id == self.config.owner_id
                    && existing.owner_epoch == self.config.owner_epoch =>
            {
                existing
            }
            _ => {
                self.host
                    .claim_owner(address, &self.config.owner_id, self.config.owner_epoch)
                    .await?
            }
        };
        state.receipt_seq = state.receipt_seq.saturating_add(1);
        let receipt_key = format!("agent:{address}:{}:{}", actor.revision, state.receipt_seq);
        let admit = self
            .host
            .admit(&AdmitRequest {
                address: address.to_owned(),
                receipt_key,
                codec: String::from(AGENT_TURN_CODEC),
                payload: Vec::new(),
                policy: DeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: self.config.inbox_capacity,
            })
            .await?;
        let seq = match admit {
            AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
        };
        let mut updated_env = env.clone();
        updated_env.save_state(state)?;
        let encoded = updated_env.encode_bytes()?;

        let _ = self
            .host
            .complete_turn_guarded(
                TurnCommit {
                    address: address.to_owned(),
                    expected_seq: seq,
                    expected_revision: actor.revision,
                    owner_id: self.config.owner_id.clone(),
                    owner_epoch: self.config.owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: AGENT_RUN_SCHEMA_VERSION,
                        next_snapshot: encoded,
                        cached_reply: None,
                        operation_key: None,
                        facts: Vec::new(),
                        effects: Vec::new(),
                    },
                    receipt_ttl: None,
                },
                &schedule_ops,
                None,
            )
            .await?;
        self.telemetry.record_run(state, &self.config.budget);
        Ok(())
    }
}

fn record_tool_outcome(
    state: &mut AgentRunState,
    env: &mut DurableExecutionEnvelope,
    call: &ToolCall,
    tool_step_id: String,
    idempotent: bool,
    exec_res: Result<ToolOutput, ToolError>,
    latency_ms: u64,
) -> Result<(), AgentError> {
    match exec_res {
        Ok(output) => {
            env.journal.record_completed(
                tool_step_id.clone(),
                idempotent,
                &output,
                now_epoch_ms(),
            )?;
            state.memory.push(ChatMessage::tool_result(
                &call.id,
                &call.name,
                &output.content,
                false,
            ));
            state.trace.push(AgentStepTrace {
                step_id: tool_step_id,
                kind: String::from("tool"),
                summary: format!("{} -> ok", call.name),
                status: String::from("completed"),
                input_tokens: 0,
                output_tokens: 0,
                cost_microdollars: 0,
                latency_ms,
            });
        }
        Err(err) => {
            env.journal.record_completed(
                tool_step_id.clone(),
                idempotent,
                &ToolOutput::text(&err.message),
                now_epoch_ms(),
            )?;
            state.memory.push(ChatMessage::tool_result(
                &call.id,
                &call.name,
                &err.message,
                true,
            ));
            state.trace.push(AgentStepTrace {
                step_id: tool_step_id,
                kind: String::from("tool"),
                summary: format!("{} -> err: {}", call.name, err.message),
                status: String::from("failed"),
                input_tokens: 0,
                output_tokens: 0,
                cost_microdollars: 0,
                latency_ms,
            });
        }
    }
    Ok(())
}

async fn materialize_messages(
    resolver: &MediaResolver,
    messages: Vec<ChatMessage>,
) -> Result<Vec<ChatMessage>, MediaError> {
    let mut out = Vec::with_capacity(messages.len());
    for msg in messages {
        match msg {
            ChatMessage::User { parts } => {
                let materialized = resolver.materialize_parts(&parts).await?;
                out.push(ChatMessage::User {
                    parts: materialized,
                });
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

fn latest_user_query(memory: &AgentMemory) -> Option<String> {
    memory.messages.iter().rev().find_map(|m| match m {
        ChatMessage::User { .. } => {
            let text = m.text_content();
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    })
}

fn parse_actor_key(raw: &str, peer: &ChannelPeer) -> OmniKey {
    if let Some(acc) = raw.strip_prefix("acc:") {
        OmniKey::LinkedAccount(acc.to_owned())
    } else {
        OmniKey::PerChannel {
            channel: peer.channel(),
            scope: format!("{}:{}", peer.conversation_id, peer.user.canonical_id()),
        }
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
