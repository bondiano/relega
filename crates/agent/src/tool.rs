//! Typed [`AgentTool`] registry supporting auto-approved tools, non-idempotent mutating tools,
//! and HITL approval-gated tools that require a turn-scoped `!Sync Grant<ToolApproved>`.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use relega_core::router::Grant;
use relega_omni::{ChannelPeer, OmniKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hitl::{ApprovalAudit, ToolApprovalPolicy, ToolApproved};
use crate::provider::ToolSchema;

/// Boxed `Send` future returned by tool executions.
pub type ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Execution metadata passed into every [`AgentTool::execute`] invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolContext {
    /// Owning durable agent run ID.
    pub run_id: String,
    /// Deterministic `StepJournal` step ID for this tool invocation.
    pub step_id: String,
    /// Canonical omni-channel actor key (`PerChannel` or `LinkedAccount`).
    pub actor_key: OmniKey,
    /// Originating channel peer.
    pub peer: ChannelPeer,
    /// Optional W3C `traceparent` header for distributed tracing.
    pub traceparent: Option<String>,
    /// Verified HITL audit record when this invocation required human approval.
    pub approval_audit: Option<ApprovalAudit>,
}

/// Output returned by an [`AgentTool`] execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    /// Textual/JSON payload fed back into the LLM conversation.
    pub content: String,
    /// Optional structured JSON output stored in the durable `StepJournal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<Value>,
}

impl ToolOutput {
    /// Construct a plain textual tool output.
    #[must_use]
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            structured: None,
        }
    }

    /// Construct a structured JSON tool output (serializing `value` for the LLM prompt).
    #[must_use]
    pub fn json(value: Value) -> Self {
        Self {
            content: value.to_string(),
            structured: Some(value),
        }
    }
}

/// Failure returned by a tool execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolError {
    /// Human- and LLM-readable error message.
    pub message: String,
    /// When `true` on a non-idempotent tool, the durable runner transitions the step to
    /// fail-closed `StepStatus::Unknown` instead of returning the error to the LLM or retrying.
    pub ambiguous_effect: bool,
}

impl ToolError {
    /// Definite tool error (effect definitely did not occur; safe to report back to the LLM).
    #[must_use]
    pub fn definite(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ambiguous_effect: false,
        }
    }

    /// Ambiguous transport/timeout error after sending a mutating request (triggers fail-closed
    /// `StepStatus::Unknown` for non-idempotent tools until reconciled).
    #[must_use]
    pub fn ambiguous(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ambiguous_effect: true,
        }
    }
}

/// Trait implemented by any tool invokable by [`crate::DurableAgentRunner`].
pub trait AgentTool: Send + Sync {
    /// Tool schema, idempotency flag, and HITL [`ToolApprovalPolicy`].
    fn schema(&self) -> ToolSchema;

    /// Execute the tool with validated JSON `args`.
    ///
    /// For tools whose [`ToolSchema::approval`] is [`ToolApprovalPolicy::RequireApproval`],
    /// the runner verifies and mints a `!Sync Grant<ToolApproved>` before invoking
    /// [`Self::execute_approved`].
    fn execute<'a>(
        &'a self,
        ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>>;

    /// Execute an approval-gated tool proving a turn-scoped `!Sync Grant<ToolApproved>` was
    /// minted by the HITL runtime (defaults to stamping `audit` and calling [`Self::execute`]).
    fn execute_approved<'a>(
        &'a self,
        ctx: &'a ToolContext,
        args: Value,
        grant: Grant<ToolApproved>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        let audit = grant.get().audit().clone();
        drop(grant);
        let mut enriched = ctx.clone();
        enriched.approval_audit = Some(audit);
        Box::pin(async move { self.execute(&enriched, args).await })
    }
}

type ToolClosure = Arc<
    dyn Fn(ToolContext, Value) -> ToolFuture<'static, Result<ToolOutput, ToolError>> + Send + Sync,
>;

/// Ergonomic closure-backed [`AgentTool`] registered via [`ToolRegistry::register_fn`].
pub struct FnTool {
    schema: ToolSchema,
    func: ToolClosure,
}

impl fmt::Debug for FnTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FnTool")
            .field("name", &self.schema.name)
            .finish_non_exhaustive()
    }
}

impl FnTool {
    /// Wrap an async closure with `schema` into an [`AgentTool`].
    pub fn new<F, Fut>(schema: ToolSchema, func: F) -> Self
    where
        F: Fn(ToolContext, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        Self {
            schema,
            func: Arc::new(move |ctx, args| Box::pin(func(ctx, args))),
        }
    }
}

impl AgentTool for FnTool {
    fn schema(&self) -> ToolSchema {
        self.schema.clone()
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        (self.func)(ctx.clone(), args)
    }
}

/// Registry of tools exposed to [`crate::DurableAgentRunner`].
#[derive(Clone, Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn AgentTool>>,
}

impl fmt::Debug for ToolRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.tools.keys().map(String::as_str).collect();
        f.debug_struct("ToolRegistry")
            .field("tools", &names)
            .finish()
    }
}

impl ToolRegistry {
    /// Create an empty tool registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register any [`AgentTool`] implementation.
    #[must_use]
    pub fn register(mut self, tool: impl AgentTool + 'static) -> Self {
        let name = tool.schema().name;
        let _ = self.tools.insert(name, Arc::new(tool));
        self
    }

    /// Register an already `Arc`-wrapped dynamic [`AgentTool`] (e.g. an MCP client bridge tool).
    #[must_use]
    pub fn register_arc(mut self, tool: Arc<dyn AgentTool>) -> Self {
        let name = tool.schema().name;
        let _ = self.tools.insert(name, tool);
        self
    }

    /// Register a closure-backed tool with explicit [`ToolSchema`].
    #[must_use]
    pub fn register_fn<F, Fut>(self, schema: ToolSchema, func: F) -> Self
    where
        F: Fn(ToolContext, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        self.register(FnTool::new(schema, func))
    }

    /// One-line registration of a HITL-protected non-idempotent tool requiring human approval.
    #[must_use]
    pub fn register_hitl<F, Fut>(
        self,
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
        policy: ToolApprovalPolicy,
        func: F,
    ) -> Self
    where
        F: Fn(ToolContext, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let schema = ToolSchema::read_only(name, description, parameters)
            .non_idempotent()
            .require_approval(policy);
        self.register_fn(schema, func)
    }

    /// Look up a registered tool by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Arc<dyn AgentTool>> {
        self.tools.get(name)
    }

    /// Return all registered [`ToolSchema`] definitions in deterministic sorted order.
    #[must_use]
    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.tools.values().map(|t| t.schema()).collect()
    }

    /// Number of registered tools.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Returns `true` when no tools are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }
}
