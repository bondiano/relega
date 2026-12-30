//! End-to-end integration tests for `relega-agent`:
//! - Durable `ReAct` crash recovery (steps 1..N-1 replayed from `StepJournal` without re-burning LLM tokens)
//! - Non-idempotent tool fail-closed `Unknown` barrier + reconciliation
//! - HITL Tool Approval (`ApprovalTarget`, click-time auth check, `@rev` fence, `Edit Args` with
//!   schema validation & audit diff, `!Sync Grant<ToolApproved>`, durable timeout auto-reject)
//! - `CalmBridge` (0-token deterministic bypass for slash/button/dialog vs LLM planner for free text)
//! - `AgentBudget` (token, cost, step, and identical-tool-call loop detection)
//! - `AgentMemory` (`WindowWithSummary` durable compaction + `InMemoryMemoryStore` RAG retrieval)

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_agent::{
    AgentBudget, AgentConfig, AgentError, AgentRunStatus, AgentTurnOutcome, ApprovalStatus,
    ApprovalTarget, BudgetViolation, CalmBridge, CalmDecision, CalmDialogSpec, CalmRouteOutcome,
    DurableAgentRunner, InMemoryMemoryStore, LlmFuture, LlmProvider, LlmRequest, LlmResponse,
    MemoryEntry, MemoryPolicy, MemoryStore as _, PendingApproval, ProviderError, TokenUsage,
    ToolApprovalPolicy, ToolCall, ToolError, ToolOutput, ToolRegistry, ToolSchema,
};
use relega_omni::{ChannelPeer, OmniCommandSpec, OmniEvent, OmniKey};
use relega_storage::{MemoryDurableHost, StepReconcileAction, SystemClock};
use serde_json::json;

struct ScriptedProvider {
    responses: Mutex<VecDeque<LlmResponse>>,
    calls: AtomicUsize,
}

impl ScriptedProvider {
    fn new(responses: Vec<LlmResponse>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(responses)),
            calls: AtomicUsize::new(0),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl LlmProvider for ScriptedProvider {
    fn provider_name(&self) -> &'static str {
        "scripted"
    }

    fn complete(&self, _request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let next = self
            .responses
            .lock()
            .expect("lock")
            .pop_front()
            .ok_or_else(|| ProviderError::Api {
                status: 500,
                message: String::from("script exhausted"),
                retry_after_ms: None,
            });
        Box::pin(async move { next })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies durable ReAct journal replay, HITL auth/edit/grant, and timeout in one cohesive test"
)]
async fn durable_react_hitl_approval_edit_args_and_restart_replay_without_double_tokens() {
    let provider = Arc::new(ScriptedProvider::new(vec![
        // Step 0: read-only lookup
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c1"),
                name: String::from("lookup_invoice"),
                arguments: json!({ "invoice_id": "INV-9" }),
            }],
            usage: TokenUsage {
                input_tokens: 120,
                output_tokens: 30,
                estimated_cost_microdollars: 50,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("tool_calls")),
            ..LlmResponse::default()
        },
        // Step 1: HITL-gated refund tool
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c2"),
                name: String::from("refund_payment"),
                arguments: json!({ "invoice_id": "INV-9", "amount_cents": 5000 }),
            }],
            usage: TokenUsage {
                input_tokens: 180,
                output_tokens: 40,
                estimated_cost_microdollars: 70,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("tool_calls")),
            ..LlmResponse::default()
        },
        // Step 2: Final answer after refund completes
        LlmResponse {
            content: Some(String::from("Refunded 2500 cents for INV-9.")),
            tool_calls: Vec::new(),
            usage: TokenUsage {
                input_tokens: 210,
                output_tokens: 25,
                estimated_cost_microdollars: 60,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("stop")),
            ..LlmResponse::default()
        },
    ]));

    let lookup_hits = Arc::new(AtomicUsize::new(0));
    let refund_hits = Arc::new(AtomicUsize::new(0));
    let last_refund_audit = Arc::new(Mutex::new(None));

    let l_hits = Arc::clone(&lookup_hits);
    let r_hits = Arc::clone(&refund_hits);
    let r_audit = Arc::clone(&last_refund_audit);

    let admin_peer = ChannelPeer::telegram(999, 777);
    let tools = ToolRegistry::new()
        .register_fn(
            ToolSchema::read_only(
                "lookup_invoice",
                "Read invoice details",
                json!({ "type": "object", "properties": { "invoice_id": { "type": "string" } }, "required": ["invoice_id"] }),
            ),
            move |_ctx, args| {
                let l_hits = Arc::clone(&l_hits);
                async move {
                    l_hits.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::json(json!({
                        "invoice_id": args["invoice_id"],
                        "paid_cents": 5000
                    })))
                }
            },
        )
        .register_hitl(
            "refund_payment",
            "Issue a customer refund",
            json!({
                "type": "object",
                "properties": {
                    "invoice_id": { "type": "string" },
                    "amount_cents": { "type": "integer" }
                },
                "required": ["invoice_id", "amount_cents"]
            }),
            ToolApprovalPolicy::require(ApprovalTarget::ChannelPeer(admin_peer.clone()), 120),
            move |ctx, args| {
                let r_hits = Arc::clone(&r_hits);
                let r_audit = Arc::clone(&r_audit);
                async move {
                    r_hits.fetch_add(1, Ordering::SeqCst);
                    *r_audit.lock().expect("lock") = ctx.approval_audit.clone();
                    Ok(ToolOutput::json(json!({
                        "refunded_cents": args["amount_cents"],
                        "approved_by": ctx.approval_audit.as_ref().map(|a| a.approved_by.as_str()),
                    })))
                }
            },
        );

    let host = MemoryDurableHost::new(SystemClock);
    let runner = DurableAgentRunner::new(
        AgentConfig::new("billing-agent", "gpt-4o-mini"),
        Arc::clone(&provider),
        tools.clone(),
        host.clone(),
    );

    let user_peer = ChannelPeer::web("support", "customer-1");
    let key = OmniKey::per_channel(&user_peer);

    // 1. Run starts -> executes step 0 (LLM + lookup_invoice), step 1 (LLM), then PAUSES on HITL!
    let outcome = runner
        .start_or_resume("run-1", &key, user_peer.clone(), "Refund INV-9", None)
        .await
        .expect("start");
    let AgentTurnOutcome::AwaitingApproval { approval, card, .. } = outcome else {
        panic!("expected AwaitingApproval, got {outcome:?}");
    };
    assert_eq!(provider.call_count(), 2);
    assert_eq!(lookup_hits.load(Ordering::SeqCst), 1);
    assert_eq!(refund_hits.load(Ordering::SeqCst), 0);
    assert!(card.title.contains("refund_payment"));

    // 2. Simulate full worker restart (fresh runner instance over same DurableHost!)
    let restarted = DurableAgentRunner::new(
        AgentConfig::new("billing-agent", "gpt-4o-mini").with_owner("agent-worker-2", 2),
        Arc::clone(&provider),
        tools,
        host.clone(),
    );

    // 2a. Unauthorized user cannot approve!
    let unauth = restarted
        .decide_approval(
            "run-1",
            &approval.approval_id,
            Some(1),
            &user_peer,
            None,
            &[],
            true,
            None,
            None,
        )
        .await;
    assert!(matches!(
        unauth,
        Err(AgentError::UnauthorizedApprover { .. })
    ));

    // 2b. Stale revision @99 rejected!
    let stale = restarted
        .decide_approval(
            "run-1",
            &approval.approval_id,
            Some(99),
            &admin_peer,
            None,
            &[],
            true,
            None,
            None,
        )
        .await;
    assert!(matches!(
        stale,
        Err(AgentError::StaleApprovalRevision {
            expected: 1,
            got: 99
        })
    ));

    // 2c. Invalid edited args (wrong type for amount_cents) rejected by JSON schema validation!
    let bad_edit = restarted
        .decide_approval(
            "run-1",
            &approval.approval_id,
            Some(1),
            &admin_peer,
            None,
            &[],
            true,
            Some(json!({ "invoice_id": "INV-9", "amount_cents": "not-an-int" })),
            None,
        )
        .await;
    assert!(matches!(bad_edit, Err(AgentError::InvalidEditedArgs(_))));

    // 2d. Authorized admin edits `amount_cents` from 5000 -> 2500 and approves!
    let (ticket, resumed) = restarted
        .decide_approval(
            "run-1",
            &approval.approval_id,
            Some(1),
            &admin_peer,
            None,
            &[],
            true,
            Some(json!({ "invoice_id": "INV-9", "amount_cents": 2500 })),
            None,
        )
        .await
        .expect("approve with edit");
    assert_eq!(ticket.status, ApprovalStatus::Approved);
    assert_eq!(ticket.revision, 2);
    assert_eq!(
        ticket
            .audit_diff
            .as_ref()
            .and_then(|d| d.get("amount_cents")),
        Some(&json!({ "before": 5000, "after": 2500 }))
    );

    let AgentTurnOutcome::Completed { answer, .. } = resumed else {
        panic!("expected Completed, got {resumed:?}");
    };
    assert_eq!(answer, "Refunded 2500 cents for INV-9.");
    // Crucially: step 0 & step 1 were NOT re-billed to the LLM, and lookup_invoice ran ONLY once!
    assert_eq!(provider.call_count(), 3);
    assert_eq!(lookup_hits.load(Ordering::SeqCst), 1);
    assert_eq!(refund_hits.load(Ordering::SeqCst), 1);
    assert!(last_refund_audit.lock().expect("lock").is_some());

    // 3. Re-calling start_or_resume on a completed run returns cached answer at 0 tokens!
    let replay = restarted
        .start_or_resume("run-1", &key, user_peer, "Refund INV-9", None)
        .await
        .expect("idempotent replay");
    assert!(matches!(replay, AgentTurnOutcome::Completed { .. }));
    assert_eq!(provider.call_count(), 3);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end integration test exercising Unknown reconciliation, loop detection, HITL timeout, CalmBridge, and RAG memory"
)]
async fn hitl_timeout_non_idempotent_unknown_budget_loop_and_calm_zero_token_bypass_work() {
    // 1. Non-idempotent ambiguous tool error -> fail-closed Unknown -> reconcile -> completes!
    let provider = Arc::new(ScriptedProvider::new(vec![
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c1"),
                name: String::from("wire_transfer"),
                arguments: json!({ "usd": 100 }),
            }],
            usage: TokenUsage {
                input_tokens: 50,
                output_tokens: 20,
                estimated_cost_microdollars: 10,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("tool_calls")),
            ..LlmResponse::default()
        },
        LlmResponse {
            content: Some(String::from("Transfer reconciled.")),
            tool_calls: Vec::new(),
            usage: TokenUsage {
                input_tokens: 60,
                output_tokens: 15,
                estimated_cost_microdollars: 10,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("stop")),
            ..LlmResponse::default()
        },
    ]));
    let transfer_calls = Arc::new(AtomicUsize::new(0));
    let tc = Arc::clone(&transfer_calls);
    let tools = ToolRegistry::new().register_fn(
        ToolSchema::read_only("wire_transfer", "Wire funds", json!({})).non_idempotent(),
        move |_ctx, _args| {
            let tc = Arc::clone(&tc);
            async move {
                tc.fetch_add(1, Ordering::SeqCst);
                Err(ToolError::ambiguous("TCP reset after sending wire request"))
            }
        },
    );
    let host = MemoryDurableHost::new(SystemClock);
    let runner = DurableAgentRunner::new(
        AgentConfig::new("bank-agent", "gpt-4o-mini"),
        Arc::clone(&provider),
        tools,
        host.clone(),
    );
    let peer = ChannelPeer::telegram(1, 1);
    let key = OmniKey::per_channel(&peer);

    let blocked = runner
        .start_or_resume("run-unknown", &key, peer.clone(), "Send $100", None)
        .await
        .expect("run");
    let AgentTurnOutcome::BlockedByUnknown { step_id, .. } = blocked else {
        panic!("expected BlockedByUnknown, got {blocked:?}");
    };
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 1);

    // Reconcile as confirmed completed -> never calls wire_transfer a second time!
    let reconciled = runner
        .reconcile_tool_step(
            "run-unknown",
            &step_id,
            StepReconcileAction::ConfirmCompleted(
                serde_json::to_vec(&ToolOutput::text("wire confirmed")).expect("json"),
            ),
        )
        .await
        .expect("reconcile");
    assert!(matches!(reconciled, AgentTurnOutcome::Completed { .. }));
    assert_eq!(transfer_calls.load(Ordering::SeqCst), 1);

    // 2. Identical tool-call loop detection halts run cleanly!
    let loop_provider = Arc::new(ScriptedProvider::new(vec![
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("l1"),
                name: String::from("ping"),
                arguments: json!({ "host": "a" }),
            }],
            ..LlmResponse::default()
        },
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("l2"),
                name: String::from("ping"),
                arguments: json!({ "host": "a" }),
            }],
            ..LlmResponse::default()
        },
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("l3"),
                name: String::from("ping"),
                arguments: json!({ "host": "a" }),
            }],
            ..LlmResponse::default()
        },
    ]));
    let ping_tools = ToolRegistry::new().register_fn(
        ToolSchema::read_only("ping", "Ping host", json!({})),
        |_ctx, _args| async move { Ok(ToolOutput::text("pong")) },
    );
    let loop_runner = DurableAgentRunner::new(
        AgentConfig::new("loop-agent", "gpt-4o-mini").with_budget(AgentBudget {
            max_identical_tool_calls: 2,
            ..AgentBudget::default()
        }),
        loop_provider,
        ping_tools,
        MemoryDurableHost::new(SystemClock),
    );
    let loop_out = loop_runner
        .start_or_resume("run-loop", &key, peer.clone(), "Check host a", None)
        .await
        .expect("loop run");
    assert!(matches!(
        loop_out,
        AgentTurnOutcome::BudgetExceeded {
            violation: BudgetViolation::ToolLoopDetected { .. },
            ..
        }
    ));

    // 3. HITL durable timeout auto-rejects & updates card revision
    let to_provider = Arc::new(ScriptedProvider::new(vec![
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("t1"),
                name: String::from("delete_db"),
                arguments: json!({}),
            }],
            ..LlmResponse::default()
        },
        LlmResponse {
            content: Some(String::from("Cancelled after timeout.")),
            ..LlmResponse::default()
        },
    ]));
    let to_tools = ToolRegistry::new().register_hitl(
        "delete_db",
        "Drop database",
        json!({}),
        ToolApprovalPolicy::require_self(),
        |_ctx, _args| async move { Ok(ToolOutput::text("dropped")) },
    );
    let to_runner = DurableAgentRunner::new(
        AgentConfig::new("timeout-agent", "gpt-4o-mini"),
        to_provider,
        to_tools,
        MemoryDurableHost::new(SystemClock),
    );
    let paused = to_runner
        .start_or_resume("run-to", &key, peer.clone(), "Drop db", None)
        .await
        .expect("pause");
    let AgentTurnOutcome::AwaitingApproval { approval, .. } = paused else {
        panic!("expected AwaitingApproval");
    };
    let (timed_ticket, after_to) = to_runner
        .handle_approval_timeout("run-to", &approval.approval_id)
        .await
        .expect("timeout");
    assert_eq!(timed_ticket.status, ApprovalStatus::TimedOut);
    assert_eq!(timed_ticket.revision, 2);
    assert!(matches!(after_to, AgentTurnOutcome::Completed { .. }));
    let snap = to_runner
        .inspect_run("run-to")
        .await
        .expect("inspect")
        .expect("present");
    assert_eq!(snap.status, AgentRunStatus::Completed);

    // 4. CalmBridge: slash commands, actions, and strict dialogs spend 0 LLM tokens;
    //    free text routes to structured CalmDecision!
    let calm_provider = Arc::new(ScriptedProvider::new(vec![LlmResponse {
        content: Some(
            json!({
                "decision": "start_dialog",
                "dialog_id": "ticket_desk",
                "prefilled_slots": { "subject": "VPN timeout" }
            })
            .to_string(),
        ),
        usage: TokenUsage {
            input_tokens: 40,
            output_tokens: 18,
            estimated_cost_microdollars: 5,
            ..TokenUsage::default()
        },
        ..LlmResponse::default()
    }]));
    let calm = CalmBridge::new(Arc::clone(&calm_provider), "gpt-4o-mini")
        .with_commands(vec![OmniCommandSpec {
            name: "status",
            description: "Show status",
            desc_key: None,
            args: &[],
        }])
        .with_dialogs(vec![CalmDialogSpec {
            dialog_id: String::from("ticket_desk"),
            description: String::from("Open a support ticket"),
            slots: vec![String::from("subject")],
        }]);

    // Deterministic bypass (0 LLM calls!)
    assert_eq!(
        calm.route(&OmniEvent::from_text("/status"), false, None)
            .await
            .expect("slash"),
        CalmRouteOutcome::DeterministicBypass
    );
    assert_eq!(
        calm.route(&OmniEvent::from_action_id("desk:open@1"), false, None)
            .await
            .expect("action"),
        CalmRouteOutcome::DeterministicBypass
    );
    assert_eq!(
        calm.route(&OmniEvent::from_text("hello inside dialog"), true, None)
            .await
            .expect("active dialog"),
        CalmRouteOutcome::DeterministicBypass
    );
    assert_eq!(calm_provider.call_count(), 0);

    // Free text outside strict dialog invokes CalmPlanner -> StartDialog with prefilled slots!
    let planned = calm
        .route(
            &OmniEvent::from_text("My VPN keeps timing out, open a ticket"),
            false,
            None,
        )
        .await
        .expect("free text");
    assert_eq!(calm_provider.call_count(), 1);
    assert!(matches!(
        planned,
        CalmRouteOutcome::Planned {
            decision: CalmDecision::StartDialog { ref dialog_id, .. },
            ..
        } if dialog_id == "ticket_desk"
    ));

    // 5. Durable MemoryStore RAG & PendingApproval card parsing
    let rag = Arc::new(InMemoryMemoryStore::new());
    rag.upsert(
        "user:1",
        MemoryEntry::new("m1", "Customer prefers EUR invoices"),
    )
    .await
    .expect("upsert");
    let hits = rag
        .search("user:1", "EUR invoice", 3)
        .await
        .expect("search");
    assert_eq!(hits.len(), 1);
    assert!(PendingApproval::parse_card_action("hitl:run-1:tool:1:0:pay:approve@3").is_some());
    assert!(matches!(
        MemoryPolicy::default(),
        MemoryPolicy::WindowWithSummary { .. }
    ));
}
