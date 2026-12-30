//! Multi-agent orchestration patterns for [`crate::DurableAgentRunner`]:
//!
//! 1. **Handoffs (`HandoffTarget` / `HandoffRecord`):** transfer active control of the current
//!    durable session to a specialist agent (swapping system prompt, optional model, and toolset
//!    while preserving conversation history and journaling the handoff under `handoff:<iter>:<id>`).
//! 2. **Durable Sub-Agent Delegation (`SubAgentTool`):** invoke an isolated specialist
//!    [`crate::DurableAgentRunner`] under its own child actor key, durable `AwakeableId`
//!    correlation, and independent budget, returning the specialist's answer to the parent loop.

use std::fmt;
use std::sync::Arc;

use relega_omni::OmniKey;
use relega_storage::DurableHost;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::provider::{LlmProvider, ToolSchema};
use crate::runner::{AgentTurnOutcome, DurableAgentRunner};
use crate::tool::{AgentTool, ToolContext, ToolError, ToolFuture, ToolOutput, ToolRegistry};

/// Prefix automatically applied to synthesized handoff tools (`transfer_to_<agent_id>`).
pub const HANDOFF_TOOL_PREFIX: &str = "transfer_to_";

/// Specialist agent target reachable via an in-session handoff from [`DurableAgentRunner`].
#[derive(Clone)]
pub struct HandoffTarget {
    /// Target specialist logical ID (e.g. `"billing"`, `"escalation"`).
    pub target_agent_id: String,
    /// Natural-language description exposed to the parent LLM so it knows when to hand off.
    pub description: String,
    /// System prompt adopted once control transfers to this specialist.
    pub system_prompt: String,
    /// Optional model override adopted by this specialist (`None` keeps runner's default model).
    pub model: Option<String>,
    /// Tool registry available after handing off to this specialist.
    pub tools: ToolRegistry,
}

impl fmt::Debug for HandoffTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandoffTarget")
            .field("target_agent_id", &self.target_agent_id)
            .field("model", &self.model)
            .field("tool_count", &self.tools.len())
            .finish_non_exhaustive()
    }
}

impl HandoffTarget {
    /// Declare a specialist agent handoff target.
    #[must_use]
    pub fn new(
        target_agent_id: impl Into<String>,
        description: impl Into<String>,
        system_prompt: impl Into<String>,
    ) -> Self {
        Self {
            target_agent_id: target_agent_id.into(),
            description: description.into(),
            system_prompt: system_prompt.into(),
            model: None,
            tools: ToolRegistry::new(),
        }
    }

    /// Override the LLM model used after handing off to this specialist.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Attach the specialist's dedicated [`ToolRegistry`].
    #[must_use]
    pub fn with_tools(mut self, tools: ToolRegistry) -> Self {
        self.tools = tools;
        self
    }

    /// Synthesized tool name exposed to the active LLM (`transfer_to_<target_agent_id>`).
    #[must_use]
    pub fn tool_name(&self) -> String {
        format!("{HANDOFF_TOOL_PREFIX}{}", self.target_agent_id)
    }

    /// Synthesized read-only [`ToolSchema`] advertised to the LLM for transferring control.
    #[must_use]
    pub fn tool_schema(&self) -> ToolSchema {
        ToolSchema::read_only(
            self.tool_name(),
            format!(
                "Transfer conversation control to specialist `{}`: {}",
                self.target_agent_id, self.description
            ),
            json!({
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "Concise reason and context for handing off to this specialist"
                    }
                },
                "required": ["reason"]
            }),
        )
    }
}

/// Persisted audit record of one multi-agent handoff inside an [`crate::AgentRunState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffRecord {
    /// Previous active logical agent ID.
    pub from_agent: String,
    /// New active specialist logical agent ID.
    pub to_agent: String,
    /// Reason supplied by the handing-off LLM.
    pub reason: String,
    /// `ReAct` iteration index at which the handoff committed.
    pub at_iteration: u32,
}

/// Durable sub-agent delegation [`AgentTool`] spawning/resuming an isolated child
/// [`DurableAgentRunner`] under a deterministic child `run_id` and actor key.
///
/// Because the child runner persists its own [`relega_storage::StepJournal`] on [`DurableHost`] keyed by
/// `format!("{parent_run_id}:sub:{parent_step_id}")`, restarting the parent replays or resumes
/// the exact child run without burning duplicate tokens.
pub struct SubAgentTool<P, H> {
    tool_name: String,
    description: String,
    specialist_id: String,
    runner: Arc<DurableAgentRunner<P, H>>,
}

impl<P, H> fmt::Debug for SubAgentTool<P, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubAgentTool")
            .field("tool_name", &self.tool_name)
            .field("specialist_id", &self.specialist_id)
            .finish_non_exhaustive()
    }
}

impl<P, H> SubAgentTool<P, H>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    /// Wrap a specialist [`DurableAgentRunner`] as a delegatable [`AgentTool`].
    #[must_use]
    pub fn new(
        tool_name: impl Into<String>,
        description: impl Into<String>,
        runner: Arc<DurableAgentRunner<P, H>>,
    ) -> Self {
        let specialist_id = runner.config().agent_id.clone();
        Self {
            tool_name: tool_name.into(),
            description: description.into(),
            specialist_id,
            runner,
        }
    }
}

impl<P, H> AgentTool for SubAgentTool<P, H>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
{
    fn schema(&self) -> ToolSchema {
        ToolSchema::read_only(
            self.tool_name.clone(),
            self.description.clone(),
            json!({
                "type": "object",
                "properties": {
                    "task": {
                        "type": "string",
                        "description": "Self-contained task delegated to the specialist sub-agent"
                    }
                },
                "required": ["task"]
            }),
        )
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let task = args
                .get("task")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ToolError::definite("missing non-empty string field `task`"))?
                .to_owned();

            let child_run_id = format!("{}:sub:{}", ctx.run_id, ctx.step_id);
            let child_key =
                OmniKey::LinkedAccount(format!("subagent:{}:{}", self.specialist_id, child_run_id));

            let outcome = self
                .runner
                .start_or_resume(
                    child_run_id.clone(),
                    &child_key,
                    ctx.peer.clone(),
                    task,
                    ctx.traceparent.clone(),
                )
                .await
                .map_err(|err| ToolError::definite(format!("sub-agent error: {err}")))?;

            match outcome {
                AgentTurnOutcome::Completed { answer, usage, .. } => Ok(ToolOutput::json(json!({
                    "specialist": self.specialist_id,
                    "child_run_id": child_run_id,
                    "answer": answer,
                    "input_tokens": usage.input_tokens,
                    "output_tokens": usage.output_tokens,
                }))),
                AgentTurnOutcome::AwaitingApproval { approval, .. } => {
                    Err(ToolError::definite(format!(
                        "sub-agent `{}` paused awaiting HITL approval `{}` (child_run_id=`{}`)",
                        self.specialist_id, approval.approval_id, child_run_id
                    )))
                }
                AgentTurnOutcome::BlockedByUnknown { step_id, .. } => {
                    Err(ToolError::ambiguous(format!(
                        "sub-agent `{}` blocked on unknown step `{step_id}` (child_run_id=`{child_run_id}`)",
                        self.specialist_id
                    )))
                }
                AgentTurnOutcome::BudgetExceeded { violation, .. } => {
                    Err(ToolError::definite(format!(
                        "sub-agent `{}` exceeded budget: {violation}",
                        self.specialist_id
                    )))
                }
                AgentTurnOutcome::GuardrailBlocked {
                    stage,
                    category,
                    reason,
                    ..
                } => Err(ToolError::definite(format!(
                    "sub-agent `{}` blocked by {stage} guardrail ({category}): {reason}",
                    self.specialist_id
                ))),
            }
        })
    }
}
