//! R07 verification: pending HITL approvals survive process restart in `relega-inspect`
//! without knowing `run_id`, can be confirmed exactly once, and expired approvals never execute.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use relega_agent::{
    AgentConfig, AgentError, AgentInspectAdapter, AgentRunStatus, AgentTurnOutcome, ApprovalStatus,
    ApprovalTarget, ChatMessage, DurableAgentRunner, LlmFuture, LlmProvider, LlmRequest,
    LlmResponse, ProviderError, TokenUsage, ToolApprovalPolicy, ToolCall, ToolOutput, ToolRegistry,
};
use relega_agent_example::{ExampleLlmProvider, build_agent_platform};
use relega_inspect::AgentInspectBackend;
use relega_inspect::wire::HitlDecisionRequestWire;
use relega_omni::{ChannelPeer, OmniKey};
use relega_sqlite::SqliteDurableHost;
use serde_json::json;
use tempfile::tempdir;
use tokio::time::sleep;

struct SingleRefundLlm;

impl LlmProvider for SingleRefundLlm {
    fn provider_name(&self) -> &'static str {
        "single-refund-test"
    }

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        let has_tool_result = request
            .messages
            .iter()
            .any(|m| matches!(m, ChatMessage::Tool { .. }));
        Box::pin(async move {
            if has_tool_result {
                Ok(LlmResponse {
                    content: Some(String::from("Refund completed.")),
                    reasoning: Vec::new(),
                    tool_calls: Vec::new(),
                    usage: TokenUsage::default(),
                    finish_reason: Some(String::from("stop")),
                })
            } else {
                Ok(LlmResponse {
                    content: None,
                    reasoning: Vec::new(),
                    tool_calls: vec![ToolCall {
                        id: String::from("call_refund_1"),
                        name: String::from("refund_invoice"),
                        arguments: json!({ "invoice_id": "inv-42", "amount_cents": 2500 }),
                    }],
                    usage: TokenUsage::default(),
                    finish_reason: Some(String::from("tool_calls")),
                })
            }
        })
    }
}

#[tokio::test]
async fn inspect_restores_pending_hitl_after_restart_without_knowing_run_id_and_approves_once() {
    let dir = tempdir().expect("tempdir");
    let peer = ChannelPeer::web("support-chat", "alice");
    let key = OmniKey::per_channel(&peer);

    // Phase 1: run pauses on HITL approval, then the process shuts down cleanly.
    {
        let platform =
            build_agent_platform(dir.path(), ExampleLlmProvider::Demo, "demo", None, false)
                .expect("build platform");
        let outcome = platform
            .agent
            .start_or_resume(
                "run-opaque-id-77",
                &key,
                peer,
                "Please refund invoice inv-99 for 2500 cents",
                None,
            )
            .await
            .expect("start run");
        assert!(
            matches!(outcome, AgentTurnOutcome::AwaitingApproval { .. }),
            "expected HITL pause, got {outcome:?}"
        );
    }

    // Phase 2: fresh platform instance (empty in-memory telemetry) discovers the pending
    // approval through `AgentInspectAdapter::snapshot()` without prior knowledge of `run_id`.
    let restarted = build_agent_platform(dir.path(), ExampleLlmProvider::Demo, "demo", None, false)
        .expect("rebuild platform after restart");
    let adapter = AgentInspectAdapter::new(Arc::clone(&restarted.agent));
    let snap = adapter.snapshot().await;

    let discovered = snap
        .runs
        .iter()
        .find(|r| r.status == "awaiting_approval" && r.pending_hitl.is_some())
        .expect("operator must discover pending approval in Inspect without knowing run_id");
    let discovered_run_id = discovered.run_id.clone();
    let approval_id = discovered
        .pending_hitl
        .as_ref()
        .expect("pending_hitl")
        .approval_id
        .clone();

    // Operator confirms once via Inspect.
    let approved = adapter
        .decide_hitl(
            &discovered_run_id,
            HitlDecisionRequestWire {
                approval_id: approval_id.clone(),
                approve: true,
                operator_id: Some(String::from("ops-oncall")),
                note: None,
            },
        )
        .await
        .expect("first approval succeeds");
    assert!(approved.ok);

    // Duplicate confirmation is rejected so the gated tool cannot execute twice.
    let dup = adapter
        .decide_hitl(
            &discovered_run_id,
            HitlDecisionRequestWire {
                approval_id,
                approve: true,
                operator_id: Some(String::from("ops-oncall")),
                note: None,
            },
        )
        .await;
    assert!(dup.is_err(), "duplicate approval must be rejected");

    let final_state = restarted
        .agent
        .inspect_run(&discovered_run_id)
        .await
        .expect("inspect run")
        .expect("run present");
    assert_eq!(final_state.status, AgentRunStatus::Completed);
}

#[tokio::test]
async fn expired_hitl_approval_is_rejected_and_never_executes_tool_after_restart() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("expired_hitl.db");
    let peer = ChannelPeer::web("support-chat", "bob");
    let key = OmniKey::per_channel(&peer);
    let executions = Arc::new(AtomicUsize::new(0));

    let make_runner = |execs: Arc<AtomicUsize>| {
        let host = SqliteDurableHost::open(&db_path).expect("open sqlite");
        let tools = ToolRegistry::new().register_hitl(
            "refund_invoice",
            "Issue a customer refund",
            json!({
                "type": "object",
                "properties": {
                    "invoice_id": { "type": "string" },
                    "amount_cents": { "type": "integer" }
                },
                "required": ["invoice_id", "amount_cents"]
            }),
            ToolApprovalPolicy::require(ApprovalTarget::SelfUser, 1),
            move |_ctx, _args| {
                let execs = Arc::clone(&execs);
                async move {
                    execs.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::json(json!({ "refunded": true })))
                }
            },
        );
        Arc::new(DurableAgentRunner::new(
            AgentConfig::new("expiry-agent", "test"),
            Arc::new(SingleRefundLlm),
            tools,
            host,
        ))
    };

    let approval_id = {
        let runner = make_runner(Arc::clone(&executions));
        let outcome = runner
            .start_or_resume("run-expiring", &key, peer, "Refund inv-42", None)
            .await
            .expect("start expiring run");
        match outcome {
            AgentTurnOutcome::AwaitingApproval { approval, .. } => approval.approval_id,
            other => panic!("expected AwaitingApproval, got {other:?}"),
        }
    };

    // Wait past the 1-second HITL approval deadline, then restart from SQLite.
    sleep(Duration::from_millis(1_150)).await;

    let restarted = make_runner(Arc::clone(&executions));
    let adapter = AgentInspectAdapter::new(Arc::clone(&restarted));

    // Direct operator approval attempt after expiry must fail and NEVER execute the tool.
    let direct = restarted
        .operator_decide_approval("run-expiring", &approval_id, "ops-late", true, None)
        .await;
    assert!(
        matches!(direct, Err(AgentError::ApprovalExpired { .. })),
        "expected ApprovalExpired, got {direct:?}"
    );
    assert_eq!(
        executions.load(Ordering::SeqCst),
        0,
        "expired HITL tool must never execute"
    );

    // Inspect snapshot shows the run without a live pending approval.
    let snap = adapter.snapshot().await;
    let row = snap
        .runs
        .iter()
        .find(|r| r.run_id == "run-expiring")
        .expect("expired run visible in Inspect history");
    assert!(
        row.pending_hitl.is_none(),
        "expired approval must not appear as actionable pending_hitl"
    );

    let persisted = restarted
        .inspect_run("run-expiring")
        .await
        .expect("inspect run")
        .expect("persisted state");
    assert_eq!(
        persisted.pending_approval.as_ref().map(|p| p.status),
        Some(ApprovalStatus::TimedOut)
    );
    assert_eq!(executions.load(Ordering::SeqCst), 0);
}
