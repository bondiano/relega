//! Offline deterministic testing DSLs for Wave 1–3:
//! - [`agent_conversation()`]: scripted `LlmProvider`, HITL approve/edit/reject/timeout,
//!   simulated worker restarts (proving 0 duplicate LLM tokens), and `Unknown` step reconciliation.
//! - [`mcp_mock()`]: fail-closed in-memory MCP mock server bridging read-only and HITL-gated
//!   tools directly into `relega_agent::ToolRegistry` without sockets or child processes.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use relega_agent::{
    AgentConfig, AgentError, AgentTool, AgentTurnOutcome, ApprovalTarget, DurableAgentRunner,
    LlmFuture, LlmProvider, LlmRequest, LlmResponse, PendingApproval, ProviderError,
    ToolApprovalPolicy, ToolContext, ToolError, ToolFuture, ToolOutput, ToolRegistry, ToolSchema,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::{DurableHost, MemoryDurableHost, StepReconcileAction, SystemClock};
use serde_json::Value;

/// Deterministic offline scripted [`LlmProvider`] counting exact LLM calls.
#[derive(Debug, Default)]
pub struct ScriptedLlm {
    responses: Mutex<VecDeque<LlmResponse>>,
    calls: AtomicUsize,
}

impl ScriptedLlm {
    /// Create a scripted provider returning `responses` in FIFO order.
    #[must_use]
    pub fn new(responses: impl IntoIterator<Item = LlmResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into_iter().collect()),
            calls: AtomicUsize::new(0),
        }
    }

    /// Push another scripted completion response onto the queue.
    pub fn push(&self, response: LlmResponse) {
        self.responses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(response);
    }

    /// Total number of live `complete()` invocations billed to this provider.
    #[must_use]
    pub fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl LlmProvider for ScriptedLlm {
    fn provider_name(&self) -> &'static str {
        "scripted-test"
    }

    fn complete(&self, _request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let next = self
            .responses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .ok_or_else(|| ProviderError::Api {
                status: 500,
                message: String::from("ScriptedLlm queue exhausted"),
                retry_after_ms: None,
            });
        Box::pin(async move { next })
    }
}

/// Fluent offline conversation harness for [`DurableAgentRunner`].
pub struct AgentConversation<H: DurableHost + Clone = MemoryDurableHost<SystemClock>> {
    config: AgentConfig,
    provider: Arc<ScriptedLlm>,
    tools: ToolRegistry,
    host: H,
    runner: DurableAgentRunner<ScriptedLlm, H>,
    peer: ChannelPeer,
    key: OmniKey,
    run_id: String,
    last_outcome: Option<AgentTurnOutcome>,
    last_approval: Option<PendingApproval>,
}

/// Start a new offline [`AgentConversation`] backed by an in-memory [`MemoryDurableHost`].
#[must_use]
pub fn agent_conversation(
    config: AgentConfig,
    responses: impl IntoIterator<Item = LlmResponse>,
    tools: ToolRegistry,
) -> AgentConversation<MemoryDurableHost<SystemClock>> {
    agent_conversation_with_host(
        config,
        responses,
        tools,
        MemoryDurableHost::new(SystemClock),
    )
}

/// Start an offline [`AgentConversation`] backed by any custom [`DurableHost`] (e.g. SQLite).
#[must_use]
pub fn agent_conversation_with_host<H: DurableHost + Clone>(
    config: AgentConfig,
    responses: impl IntoIterator<Item = LlmResponse>,
    tools: ToolRegistry,
    host: H,
) -> AgentConversation<H> {
    let provider = Arc::new(ScriptedLlm::new(responses));
    let runner = DurableAgentRunner::new(
        config.clone(),
        Arc::clone(&provider),
        tools.clone(),
        host.clone(),
    );
    let peer = ChannelPeer::web("test-room", "user-1");
    let key = OmniKey::per_channel(&peer);
    AgentConversation {
        config,
        provider,
        tools,
        host,
        runner,
        peer,
        key,
        run_id: String::from("test-run-1"),
        last_outcome: None,
        last_approval: None,
    }
}

impl<H: DurableHost + Clone> AgentConversation<H> {
    /// Override the durable `run_id`.
    pub fn with_run_id(&mut self, run_id: impl Into<String>) -> &mut Self {
        self.run_id = run_id.into();
        self
    }

    /// Override the active channel peer (and default per-channel key).
    pub fn with_peer(&mut self, peer: ChannelPeer) -> &mut Self {
        self.key = OmniKey::per_channel(&peer);
        self.peer = peer;
        self
    }

    /// Override the active [`OmniKey`] (e.g. `OmniKey::LinkedAccount`).
    pub fn with_key(&mut self, key: OmniKey) -> &mut Self {
        self.key = key;
        self
    }

    /// Simulate a full worker process crash/restart by constructing a fresh [`DurableAgentRunner`]
    /// over the same [`DurableHost`] with an incremented fencing epoch.
    pub fn simulate_restart(&mut self) -> &mut Self {
        let next_epoch = self.config.owner_epoch.saturating_add(1);
        self.config.owner_epoch = next_epoch;
        self.config.owner_id = format!("test-worker-{next_epoch}");
        self.runner = DurableAgentRunner::new(
            self.config.clone(),
            Arc::clone(&self.provider),
            self.tools.clone(),
            self.host.clone(),
        );
        self
    }

    /// Start or resume the durable agent run with `prompt`.
    pub async fn send(&mut self, prompt: impl Into<String>) -> &mut Self {
        let outcome = self
            .runner
            .start_or_resume(
                self.run_id.clone(),
                &self.key,
                self.peer.clone(),
                prompt,
                None,
            )
            .await
            .expect("agent start_or_resume failed");
        if let AgentTurnOutcome::AwaitingApproval { ref approval, .. } = outcome {
            self.last_approval = Some((**approval).clone());
        }
        self.last_outcome = Some(outcome);
        self
    }

    /// Approve the currently pending HITL tool call as `approver` (optionally with edited args).
    pub async fn approve(
        &mut self,
        approver: &ChannelPeer,
        linked_account: Option<&str>,
        roles: &[String],
        edited_args: Option<Value>,
    ) -> &mut Self {
        let approval = self
            .last_approval
            .clone()
            .expect("no pending HITL approval to approve");
        let (ticket, outcome) = self
            .runner
            .decide_approval(
                &self.run_id,
                &approval.approval_id,
                Some(approval.revision),
                approver,
                linked_account,
                roles,
                true,
                edited_args,
                None,
            )
            .await
            .expect("HITL approve failed");
        self.last_approval = Some(ticket);
        self.last_outcome = Some(outcome);
        self
    }

    /// Attempt an approval expected to fail (e.g. unauthorized approver or invalid schema edit).
    pub async fn try_approve(
        &mut self,
        approver: &ChannelPeer,
        linked_account: Option<&str>,
        roles: &[String],
        edited_args: Option<Value>,
    ) -> Result<(PendingApproval, AgentTurnOutcome), AgentError> {
        let approval = self
            .last_approval
            .clone()
            .expect("no pending HITL approval");
        self.runner
            .decide_approval(
                &self.run_id,
                &approval.approval_id,
                Some(approval.revision),
                approver,
                linked_account,
                roles,
                true,
                edited_args,
                None,
            )
            .await
    }

    /// Trigger the durable HITL timeout on the currently pending approval.
    pub async fn trigger_hitl_timeout(&mut self) -> &mut Self {
        let approval = self
            .last_approval
            .clone()
            .expect("no pending HITL approval to time out");
        let (ticket, outcome) = self
            .runner
            .handle_approval_timeout(&self.run_id, &approval.approval_id)
            .await
            .expect("HITL timeout failed");
        self.last_approval = Some(ticket);
        self.last_outcome = Some(outcome);
        self
    }

    /// Reconcile a non-idempotent tool step halted in `BlockedByUnknown`.
    pub async fn reconcile_step(
        &mut self,
        step_id: &str,
        action: StepReconcileAction,
    ) -> &mut Self {
        let outcome = self
            .runner
            .reconcile_tool_step(&self.run_id, step_id, action)
            .await
            .expect("reconcile_tool_step failed");
        self.last_outcome = Some(outcome);
        self
    }

    /// Assert that the last turn paused on HITL approval for `expected_tool`.
    #[track_caller]
    pub fn expect_awaiting_approval(&self, expected_tool: &str) -> &Self {
        match self.last_outcome.as_ref() {
            Some(AgentTurnOutcome::AwaitingApproval { approval, .. }) => {
                assert_eq!(approval.tool_name, expected_tool);
            }
            other => panic!("expected AwaitingApproval({expected_tool}), got {other:?}"),
        }
        self
    }

    /// Assert that the last turn completed with an answer containing `needle`.
    #[track_caller]
    pub fn expect_completed_contains(&self, needle: &str) -> &Self {
        match self.last_outcome.as_ref() {
            Some(AgentTurnOutcome::Completed { answer, .. }) => {
                assert!(
                    answer.contains(needle),
                    "expected completed answer containing `{needle}`, got `{answer}`"
                );
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        self
    }

    /// Assert exact total LLM calls billed to [`ScriptedLlm`].
    #[track_caller]
    pub fn expect_llm_calls(&self, expected: usize) -> &Self {
        assert_eq!(self.provider.call_count(), expected);
        self
    }

    /// Borrow the last [`AgentTurnOutcome`].
    #[must_use]
    pub const fn last_outcome(&self) -> Option<&AgentTurnOutcome> {
        self.last_outcome.as_ref()
    }
}

type MockToolHandler =
    Arc<dyn Fn(Value) -> ToolFuture<'static, Result<ToolOutput, ToolError>> + Send + Sync>;

#[derive(Clone)]
struct MockMcpEntry {
    schema: ToolSchema,
    handler: MockToolHandler,
}

/// Fail-closed in-memory MCP mock server (`mcp_mock()`) for offline agent tests.
///
/// Mirrors `relega-mcp`'s fail-closed defaults: read-only tools auto-approve, while mutating
/// or destructive tools require HITL approval and are marked non-idempotent.
#[derive(Clone)]
pub struct McpMock {
    server_name: String,
    approval_target: ApprovalTarget,
    tools: BTreeMap<String, MockMcpEntry>,
    invocations: Arc<Mutex<Vec<(String, Value)>>>,
}

/// Create a new fail-closed in-memory [`McpMock`] server named `server_name`.
#[must_use]
pub fn mcp_mock(server_name: impl Into<String>) -> McpMock {
    McpMock {
        server_name: server_name.into(),
        approval_target: ApprovalTarget::SelfUser,
        tools: BTreeMap::new(),
        invocations: Arc::new(Mutex::new(Vec::new())),
    }
}

impl McpMock {
    /// Override the HITL [`ApprovalTarget`] assigned to mutating/destructive mock tools.
    #[must_use]
    pub fn with_approval_target(mut self, target: ApprovalTarget) -> Self {
        self.approval_target = target;
        self
    }

    /// Register a read-only (`AutoApprove`, `idempotent = true`) mock MCP tool.
    #[must_use]
    pub fn read_only_tool<F, Fut>(
        mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
        handler: F,
    ) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let remote = name.into();
        let full = format!("{}.{remote}", self.server_name);
        let schema = ToolSchema::read_only(full.clone(), description, parameters);
        self.tools.insert(
            full,
            MockMcpEntry {
                schema,
                handler: Arc::new(move |args| Box::pin(handler(args))),
            },
        );
        self
    }

    /// Register a mutating / destructive (fail-closed `RequireApproval`, `idempotent = false`)
    /// mock MCP tool.
    #[must_use]
    pub fn mutating_tool<F, Fut>(
        mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
        handler: F,
    ) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let remote = name.into();
        let full = format!("{}.{remote}", self.server_name);
        let schema = ToolSchema {
            name: full.clone(),
            description: description.into(),
            parameters,
            idempotent: false,
            approval: ToolApprovalPolicy::require(self.approval_target.clone(), 120),
        };
        self.tools.insert(
            full,
            MockMcpEntry {
                schema,
                handler: Arc::new(move |args| Box::pin(handler(args))),
            },
        );
        self
    }

    /// Register all mock MCP tools into `registry`.
    #[must_use]
    pub fn register_into(&self, mut registry: ToolRegistry) -> ToolRegistry {
        for entry in self.tools.values() {
            registry = registry.register(McpMockTool {
                schema: entry.schema.clone(),
                handler: Arc::clone(&entry.handler),
                invocations: Arc::clone(&self.invocations),
            });
        }
        registry
    }

    /// Snapshot all `(qualified_tool_name, arguments)` calls recorded on this mock server.
    #[must_use]
    pub fn recorded_calls(&self) -> Vec<(String, Value)> {
        self.invocations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct McpMockTool {
    schema: ToolSchema,
    handler: MockToolHandler,
    invocations: Arc<Mutex<Vec<(String, Value)>>>,
}

impl AgentTool for McpMockTool {
    fn schema(&self) -> ToolSchema {
        self.schema.clone()
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        arguments: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        self.invocations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((self.schema.name.clone(), arguments.clone()));
        let fut = (self.handler)(arguments);
        Box::pin(fut)
    }
}
