//! Typed [`AgentTool`] registry supporting auto-approved tools, non-idempotent mutating tools,
//! and HITL approval-gated tools that require a turn-scoped `!Sync Grant<ToolApproved>`.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use relega_core::router::Grant;
use relega_omni::{ChannelPeer, OmniKey};
use schemars::{JsonSchema, schema_for};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

    /// Register a strongly typed tool whose JSON Schema and argument decoding are derived
    /// automatically from `Args: DeserializeOwned + JsonSchema`.
    #[must_use]
    pub fn register_typed<Args, F, Fut>(
        self,
        name: impl Into<String>,
        description: impl Into<String>,
        idempotent: bool,
        func: F,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema + Send + 'static,
        F: Fn(ToolContext, Args) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let name_str = name.into();
        let params =
            serde_json::to_value(schema_for!(Args)).unwrap_or_else(|_| json!({ "type": "object" }));
        let mut schema = ToolSchema::read_only(name_str.clone(), description, params);
        schema.idempotent = idempotent;
        let func = Arc::new(func);
        self.register_fn(schema, move |ctx, raw_args| {
            let func = Arc::clone(&func);
            let tool_name = name_str.clone();
            async move {
                let parsed: Args = serde_json::from_value(raw_args).map_err(|err| {
                    ToolError::definite(format!("invalid arguments for tool `{tool_name}`: {err}"))
                })?;
                func(ctx, parsed).await
            }
        })
    }

    /// Register a strongly typed HITL-gated tool (`Args: DeserializeOwned + JsonSchema`)
    /// delivering a verified turn-scoped `!Sync Grant<ToolApproved>` to `func`.
    #[must_use]
    pub fn register_typed_hitl<Args, F, Fut>(
        self,
        name: impl Into<String>,
        description: impl Into<String>,
        policy: ToolApprovalPolicy,
        func: F,
    ) -> Self
    where
        Args: DeserializeOwned + JsonSchema + Send + 'static,
        F: Fn(ToolContext, Args, Grant<ToolApproved>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let name_str = name.into();
        let params =
            serde_json::to_value(schema_for!(Args)).unwrap_or_else(|_| json!({ "type": "object" }));
        let schema = ToolSchema::read_only(name_str, description, params)
            .non_idempotent()
            .require_approval(policy);
        self.register(TypedHitlTool::<Args, F, Fut> {
            schema,
            func: Arc::new(func),
            _marker: PhantomData,
        })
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

struct TypedHitlTool<Args, F, Fut> {
    schema: ToolSchema,
    func: Arc<F>,
    _marker: PhantomData<fn(Args) -> Fut>,
}

impl<Args, F, Fut> AgentTool for TypedHitlTool<Args, F, Fut>
where
    Args: DeserializeOwned + JsonSchema + Send + 'static,
    F: Fn(ToolContext, Args, Grant<ToolApproved>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
{
    fn schema(&self) -> ToolSchema {
        self.schema.clone()
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        _args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async {
            Err(ToolError::definite(
                "tool requires verified HITL Grant<ToolApproved>",
            ))
        })
    }

    fn execute_approved<'a>(
        &'a self,
        ctx: &'a ToolContext,
        args: Value,
        grant: Grant<ToolApproved>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        let func = Arc::clone(&self.func);
        let tool_name = self.schema.name.clone();
        let mut enriched = ctx.clone();
        enriched.approval_audit = Some(grant.get().audit().clone());
        Box::pin(async move {
            let parsed: Args = serde_json::from_value(args).map_err(|err| {
                ToolError::definite(format!("invalid arguments for tool `{tool_name}`: {err}"))
            })?;
            func(enriched, parsed, grant).await
        })
    }
}
