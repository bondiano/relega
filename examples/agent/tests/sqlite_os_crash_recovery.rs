//! Real OS child-process (`env::current_exe()` + `std::process::abort()`) SQLite crash-recovery
//! integration suite covering all 4 durable surfaces:
//! 1. `durable_flow!` non-idempotent `step!` interrupted by OS abort -> reopened process halts
//!    fail-closed on `StepStatus::Unknown` -> operator reconciliation resumes cleanly.
//! 2. Coalesced durable `OmniReply::Stream` outbox frames -> child aborts mid-stream -> reopened
//!    process resumes from the last unacked `chunk_seq` (`idempotent = true` draft/edit frames)
//!    without triggering a spurious `Unknown` deadlock.
//! 3. `OmniRuntime` `/link <code>` migration + SQLite state & outbox recovery across OS crash.
//! 4. `DurableAgentRunner` `ReAct` + HITL crash recovery across killed OS process -> steps
//!    `0..N-1` replay from SQLite `StepJournal` with 0 duplicate LLM calls and 0 duplicate tools.

use std::collections::VecDeque;
use std::env;
use std::fmt;
use std::path::Path;
use std::process::{Command, abort};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use http::{Request, StatusCode};
use http_body_util::BodyExt as _;
use pretty_assertions::assert_eq;
use relega_agent::{
    AgentConfig, AgentTurnOutcome, DurableAgentRunner, LlmFuture, LlmProvider, LlmRequest,
    LlmResponse, ProviderError, TokenUsage, ToolApprovalPolicy, ToolCall, ToolOutput, ToolRegistry,
    ToolSchema,
};
use relega_agent_example::{AgentCmd, ExampleLlmProvider, build_agent_platform, build_http_router};
use relega_core::messaging::DeliveryPolicy;
use relega_flow::{DurableMachineError, durable_flow};
use relega_omni::{
    ChannelOptions, ChannelPeer, OmniBot, OmniEvent, OmniKey, OmniReply, OmniRuntime,
    OmniStreamCollector, OmniStreamConfig, OmniStreamFrame,
};
use relega_sqlite::{SqliteDurableHost, SqliteStore};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableExecutionEnvelope, DynDurableHost, EffectStatus,
    ExecutionError, ExecutionStatus, StepReconcileAction, TurnCommit, TurnCommitKind,
};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::runtime::Builder;
use tower::ServiceExt as _;

const CHILD_TEST: &str = "os_crash_child_worker";

fn spawn_aborting_child(dir: &Path, scenario: &str) {
    let exe = env::current_exe().expect("current test binary");
    let output = Command::new(exe)
        .env_clear()
        .env("RELEGA_WAVE_CRASH_DIR", dir)
        .env("RELEGA_WAVE_CRASH_SCENARIO", scenario)
        .arg("--exact")
        .arg(CHILD_TEST)
        .arg("--nocapture")
        .output()
        .expect("spawn crash child");
    assert!(
        !output.status.success(),
        "expected child process to abort for scenario `{scenario}`, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[derive(Debug)]
struct FlowErr(String);

impl fmt::Display for FlowErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ExecutionError> for FlowErr {
    fn from(value: ExecutionError) -> Self {
        Self(value.to_string())
    }
}

impl From<DurableMachineError> for FlowErr {
    fn from(value: DurableMachineError) -> Self {
        Self(value.to_string())
    }
}

durable_flow! {
    async fn charge_flow(
        ctx: &mut DurableMachineCtx<'_, ()>,
    ) -> Result<String, FlowErr> [
        name = "charge_flow",
        version = 1,
    ] {
        let _ = ctx.now_ms();
        let tx_id: String = step!("charge_card", idempotent = false, {
            Ok::<String, FlowErr>(String::from("tx_live"))
        });
        return Ok(tx_id);
    }
}

struct ChildScriptedLlm {
    responses: Mutex<VecDeque<LlmResponse>>,
    calls: AtomicUsize,
}

impl ChildScriptedLlm {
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

impl LlmProvider for ChildScriptedLlm {
    fn provider_name(&self) -> &'static str {
        "crash-scripted"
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

#[test]
fn os_crash_child_worker() {
    let Ok(dir_str) = env::var("RELEGA_WAVE_CRASH_DIR") else {
        return;
    };
    let scenario = env::var("RELEGA_WAVE_CRASH_SCENARIO").expect("scenario");
    let dir = Path::new(&dir_str);
    let rt = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");

    match scenario.as_str() {
        "durable_flow_unknown" => child_durable_flow_crash(dir),
        "stream_resume" => child_stream_mid_delivery_crash(dir),
        "omni_link_recovery" => rt.block_on(child_omni_link_crash(dir)),
        "agent_hitl_crash" => rt.block_on(child_agent_hitl_crash(dir)),
        other => panic!("unknown crash scenario `{other}`"),
    }
}

fn child_durable_flow_crash(dir: &Path) {
    let host = SqliteDurableHost::open(dir.join("flow.db")).expect("open sqlite");
    let actor = host
        .claim_owner("flow:charge-1", "child-1", 1)
        .expect("claim");
    let admit = host
        .admit(&AdmitRequest {
            address: String::from("flow:charge-1"),
            receipt_key: String::from("flow:charge-1:init"),
            codec: String::from("json"),
            payload: Vec::new(),
            policy: DeliveryPolicy::AtLeastOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit");
    let seq = match admit {
        AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
    };

    let machine = ChargeFlowState::default();
    let mut env =
        DurableExecutionEnvelope::new("charge-1", "charge_flow", 1, &machine).expect("envelope");
    // Flush non-idempotent step `Pending` right before side effect, then crash hard!
    env.journal.record_pending("charge_card", false, 1_000);
    let _ = host
        .complete_turn(TurnCommit {
            address: String::from("flow:charge-1"),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: String::from("child-1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: env.encode_bytes().expect("encode"),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .expect("commit");
    abort();
}

fn child_stream_mid_delivery_crash(dir: &Path) {
    let host = SqliteDurableHost::open(dir.join("stream.db")).expect("open sqlite");
    let actor = host
        .claim_owner("omni:stream-1", "child-1", 1)
        .expect("claim");
    let admit = host
        .admit(&AdmitRequest {
            address: String::from("omni:stream-1"),
            receipt_key: String::from("stream:1"),
            codec: String::from("json"),
            payload: Vec::new(),
            policy: DeliveryPolicy::AtLeastOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit");
    let seq = match admit {
        AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
    };

    let mut collector = OmniStreamCollector::new(
        "str-crash-1",
        OmniStreamConfig {
            batch_interval_ms: 0,
            max_batch_bytes: 5,
            initial_create_non_idempotent: true,
        },
    );
    collector.push_delta("Hello ", 100);
    collector.push_delta("durable ", 200);
    collector.push_delta("world!", 300);
    let spec = collector.finish(false, ChannelOptions::default());
    assert!(spec.frames.len() >= 3);

    let effects = spec.to_outbox_specs("discord:ch:1", false);
    assert!(!effects[0].idempotent, "initial send is non-idempotent");
    assert!(
        effects[1].idempotent,
        "subsequent draft/edit frames are idempotent"
    );

    let _ = host
        .complete_turn(TurnCommit {
            address: String::from("omni:stream-1"),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: String::from("child-1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"{}".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects,
            },
            receipt_ttl: None,
        })
        .expect("commit");

    // Deliver chunk 1 cleanly, claim chunk 2 (idempotent draft edit), then crash hard!
    let eff1 = host
        .claim_next_effect("omni:stream-1", "child-1", 1)
        .expect("claim 1")
        .expect("eff 1");
    host.mark_effect_delivered(&eff1.id, "child-1", 1)
        .expect("deliver 1");
    let _eff2 = host
        .claim_next_effect("omni:stream-1", "child-1", 1)
        .expect("claim 2")
        .expect("eff 2");
    abort();
}

async fn child_omni_link_crash(dir: &Path) {
    let kv = SqliteStore::open(dir.join("omni_kv.db")).expect("kv");
    let durable = SqliteDurableHost::open(dir.join("omni_dur.db")).expect("dur");
    let bot = OmniBot::<u64, AgentCmd>::new().on_text(|mut count, ctx, _txt| async move {
        count += 1;
        ctx.reply(format!("count={count}"));
        count
    });
    let rt =
        OmniRuntime::new(bot, kv).with_durable_host(DynDurableHost::new(durable), "child-1", 1);
    let tg = ChannelPeer::telegram(10, 42);
    let dc = ChannelPeer::discord(Some(1), 20, 99);

    let _ = rt
        .dispatch(tg.clone(), OmniEvent::from_text("hi"), None)
        .await
        .expect("tg 1");
    let link = rt
        .dispatch(tg, OmniEvent::from_text("/link"), None)
        .await
        .expect("link");
    let code = link
        .replies
        .iter()
        .find_map(|r| match r {
            OmniReply::Text { text, .. } => text
                .to_plain_text()
                .split_whitespace()
                .find(|w| w.starts_with("RLG-"))
                .map(str::to_owned),
            _ => None,
        })
        .expect("link code");
    let _ = rt
        .dispatch(dc, OmniEvent::from_text(format!("/link {code}")), None)
        .await
        .expect("redeem");
    abort();
}

async fn child_agent_hitl_crash(dir: &Path) {
    let durable = SqliteDurableHost::open(dir.join("agent.db")).expect("open sqlite");
    let provider = Arc::new(ChildScriptedLlm::new(vec![
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c1"),
                name: String::from("lookup"),
                arguments: json!({ "id": "INV-1" }),
            }],
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 20,
                estimated_cost_microdollars: 15,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("tool_calls")),
            ..LlmResponse::default()
        },
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c2"),
                name: String::from("refund"),
                arguments: json!({ "id": "INV-1", "cents": 500 }),
            }],
            usage: TokenUsage {
                input_tokens: 140,
                output_tokens: 25,
                estimated_cost_microdollars: 20,
                ..TokenUsage::default()
            },
            finish_reason: Some(String::from("tool_calls")),
            ..LlmResponse::default()
        },
    ]));
    let tools = ToolRegistry::new()
        .register_fn(
            ToolSchema::read_only("lookup", "Lookup", json!({})),
            |_ctx, _args| async move { Ok(ToolOutput::text("paid:500")) },
        )
        .register_hitl(
            "refund",
            "Refund",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" }, "cents": { "type": "integer" } },
                "required": ["id", "cents"]
            }),
            ToolApprovalPolicy::require_self(),
            |_ctx, args| async move { Ok(ToolOutput::json(args)) },
        );

    let runner = DurableAgentRunner::new(
        AgentConfig::new("crash-agent", "gpt-4o-mini").with_owner("child-1", 1),
        provider,
        tools,
        durable,
    );
    let peer = ChannelPeer::web("desk", "u1");
    let key = OmniKey::per_channel(&peer);
    let paused = runner
        .start_or_resume("os-run-1", &key, peer, "Refund INV-1", None)
        .await
        .expect("pause");
    assert!(matches!(paused, AgentTurnOutcome::AwaitingApproval { .. }));
    // Hard OS crash immediately after pausing on HITL!
    abort();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end OS child-process crash matrix covering durable_flow, coalesced streams, OmniRuntime /link, and DurableAgentRunner HITL"
)]
async fn real_os_child_process_sqlite_crash_matrix() {
    let dir = tempdir().expect("tempdir");

    // 1. durable_flow! non-idempotent crash -> fail-closed Unknown -> reconcile
    spawn_aborting_child(dir.path(), "durable_flow_unknown");
    let flow_host = SqliteDurableHost::open(dir.path().join("flow.db")).expect("reopen flow");
    let flow_actor = flow_host
        .actor("flow:charge-1")
        .expect("load")
        .expect("exists");
    let mut flow_env =
        DurableExecutionEnvelope::decode_bytes(&flow_actor.snapshot).expect("decode");
    let promoted = flow_env
        .journal
        .fail_closed_interrupted_non_idempotent(2_000);
    assert_eq!(promoted, vec![String::from("charge_card")]);
    assert!(
        flow_env
            .journal
            .get_completed::<String>("charge_card")
            .is_err()
    );
    let _ = flow_env
        .journal
        .reconcile_step(
            "charge_card",
            StepReconcileAction::ConfirmCompleted(b"\"tx_reconciled_99\"".to_vec()),
            2_100,
        )
        .expect("reconcile");
    assert_eq!(
        flow_env
            .journal
            .get_completed::<String>("charge_card")
            .expect("completed"),
        Some(String::from("tx_reconciled_99"))
    );
    assert_eq!(flow_env.status, ExecutionStatus::Running);

    // 2. Coalesced durable stream outbox crash -> resumes from last unacked chunk_seq!
    spawn_aborting_child(dir.path(), "stream_resume");
    let stream_host = SqliteDurableHost::open(dir.path().join("stream.db")).expect("reopen stream");
    let _ = stream_host
        .claim_owner("omni:stream-1", "parent-2", 2)
        .expect("reclaim owner");
    let recovered = stream_host
        .claim_next_effect("omni:stream-1", "parent-2", 2)
        .expect("reclaim idempotent chunk 2")
        .expect("chunk 2 must be automatically retryable without Unknown deadlock!");
    assert!(recovered.idempotent);
    assert_eq!(recovered.status, EffectStatus::Claimed);
    let recovered_frame: OmniStreamFrame =
        serde_json::from_slice(&recovered.payload).expect("decode recovered stream frame");
    assert_eq!(recovered_frame.chunk_seq, 1);
    stream_host
        .mark_effect_delivered(&recovered.id, "parent-2", 2)
        .expect("deliver 2");
    let mut last_seq = recovered_frame.chunk_seq;
    let mut last_frame = recovered_frame;
    while let Some(next_eff) = stream_host
        .claim_next_effect("omni:stream-1", "parent-2", 2)
        .expect("claim remaining stream frame")
    {
        assert!(next_eff.idempotent);
        let frame: OmniStreamFrame =
            serde_json::from_slice(&next_eff.payload).expect("decode stream frame");
        assert_eq!(frame.chunk_seq, last_seq + 1);
        last_seq = frame.chunk_seq;
        last_frame = frame;
        stream_host
            .mark_effect_delivered(&next_eff.id, "parent-2", 2)
            .expect("deliver remaining");
    }
    assert!(last_frame.is_final);
    assert_eq!(last_frame.accumulated, "Hello durable world!");

    // 3. OmniRuntime /link migration + SQLite persistence across OS abort
    spawn_aborting_child(dir.path(), "omni_link_recovery");
    let kv2 = SqliteStore::open(dir.path().join("omni_kv.db")).expect("reopen kv");
    let dur2 = SqliteDurableHost::open(dir.path().join("omni_dur.db")).expect("reopen dur");
    let bot2 = OmniBot::<u64, AgentCmd>::new().on_text(|mut count, ctx, _txt| async move {
        count += 1;
        ctx.reply(format!("count={count}"));
        count
    });
    let rt2 =
        OmniRuntime::new(bot2, kv2).with_durable_host(DynDurableHost::new(dur2), "parent-2", 2);
    let dc_after = rt2
        .dispatch(
            ChannelPeer::discord(Some(1), 20, 99),
            OmniEvent::from_text("after crash"),
            None,
        )
        .await
        .expect("dc after crash");
    assert!(matches!(dc_after.key, OmniKey::LinkedAccount(_)));
    assert_eq!(dc_after.state.state, 2);

    // 4. DurableAgentRunner ReAct + HITL crash recovery across killed OS process -> 0 extra LLM calls!
    spawn_aborting_child(dir.path(), "agent_hitl_crash");
    let agent_db = SqliteDurableHost::open(dir.path().join("agent.db")).expect("reopen agent");
    let lookup_hits = Arc::new(AtomicUsize::new(0));
    let refund_hits = Arc::new(AtomicUsize::new(0));
    let lh = Arc::clone(&lookup_hits);
    let rh = Arc::clone(&refund_hits);

    // Notice: provider ONLY holds step 2's final response! If steps 0 or 1 were re-executed,
    // this provider would exhaust and fail the test immediately!
    let parent_provider = Arc::new(ChildScriptedLlm::new(vec![LlmResponse {
        content: Some(String::from("Refunded 250 cents after OS crash recovery.")),
        tool_calls: Vec::new(),
        usage: TokenUsage {
            input_tokens: 180,
            output_tokens: 20,
            estimated_cost_microdollars: 15,
            ..TokenUsage::default()
        },
        finish_reason: Some(String::from("stop")),
        ..LlmResponse::default()
    }]));
    let tools = ToolRegistry::new()
        .register_fn(
            ToolSchema::read_only("lookup", "Lookup", json!({})),
            move |_ctx, _args| {
                let lh = Arc::clone(&lh);
                async move {
                    lh.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::text("paid:500"))
                }
            },
        )
        .register_hitl(
            "refund",
            "Refund",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" }, "cents": { "type": "integer" } },
                "required": ["id", "cents"]
            }),
            ToolApprovalPolicy::require_self(),
            move |_ctx, args| {
                let rh = Arc::clone(&rh);
                async move {
                    rh.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::json(args))
                }
            },
        );
    let parent_runner = DurableAgentRunner::new(
        AgentConfig::new("crash-agent", "gpt-4o-mini").with_owner("parent-2", 2),
        Arc::clone(&parent_provider),
        tools,
        agent_db,
    );
    let persisted = parent_runner
        .inspect_run("os-run-1")
        .await
        .expect("inspect")
        .expect("persisted across abort");
    let pending = persisted.pending_approval.expect("pending hitl");
    let peer = ChannelPeer::web("desk", "u1");
    let (_ticket, completed) = parent_runner
        .decide_approval(
            "os-run-1",
            &pending.approval_id,
            Some(1),
            &peer,
            None,
            &[],
            true,
            Some(json!({ "id": "INV-1", "cents": 250 })),
            None,
        )
        .await
        .expect("approve after crash");
    match completed {
        AgentTurnOutcome::Completed { answer, .. } => {
            assert_eq!(answer, "Refunded 250 cents after OS crash recovery.");
        }
        other => panic!("expected Completed, got {other:?}"),
    }
    assert_eq!(
        parent_provider.call_count(),
        1,
        "steps 0..1 must NOT re-burn tokens"
    );
    assert_eq!(
        lookup_hits.load(Ordering::SeqCst),
        0,
        "step 0 tool must NOT re-run"
    );
    assert_eq!(
        refund_hits.load(Ordering::SeqCst),
        1,
        "HITL tool runs exactly once"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end showcase HTTP, CALM, HITL, and relega-inspect verification"
)]
async fn showcase_http_calm_hitl_and_inspect_endpoints() {
    let dir = tempdir().expect("tempdir");
    let platform = Arc::new(
        build_agent_platform(
            dir.path(),
            ExampleLlmProvider::Demo,
            "demo-model",
            None,
            false,
        )
        .expect("build platform"),
    );
    let app = build_http_router(Arc::clone(&platform));
    let inspect_app = platform.inspect_host.router();

    // 1. Deterministic `/status` bypasses LLM completely (0 tokens)
    let status_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/chat")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "user": "alice", "text": "/status" }).to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("status");
    assert_eq!(status_res.status(), StatusCode::OK);
    let status_json: Value = serde_json::from_slice(
        &status_res
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(status_json["mode"], "deterministic_bypass");

    // 2. Free text triggers CALM -> DurableAgentRunner -> pauses on HITL approval
    let chat_res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/chat")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "user": "alice", "text": "please refund INV-42", "run_id": "showcase-run-1" })
                        .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("chat");
    assert_eq!(chat_res.status(), StatusCode::OK);
    let chat_json: Value = serde_json::from_slice(
        &chat_res
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(chat_json["mode"], "durable_agent");
    let approval_id = chat_json["outcome"]["pending"]["approval_id"]
        .as_str()
        .expect("pending approval_id")
        .to_owned();

    // 3. `relega-inspect` `/_relega/agents` exposes the live paused HITL run
    let agents_res = inspect_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/_relega/agents")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("agents");
    assert_eq!(agents_res.status(), StatusCode::OK);
    let agents_json: Value = serde_json::from_slice(
        &agents_res
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(agents_json["runs"][0]["run_id"], "showcase-run-1");
    assert_eq!(agents_json["runs"][0]["status"], "awaiting_approval");

    // 4. Direct HITL Approve via `relega-inspect` (same path used by `relega-observer` TUI `7:Agents`)
    let hitl_res = inspect_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/_relega/agents/showcase-run-1/hitl")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "approval_id": approval_id,
                        "approve": true,
                        "operator_id": "tui:admin"
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("hitl");
    assert_eq!(hitl_res.status(), StatusCode::OK);

    // 5. `relega-inspect` `/_relega/channels` exposes live Omni channel stats
    let ch_res = inspect_app
        .oneshot(
            Request::builder()
                .uri("/_relega/channels")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("channels");
    assert_eq!(ch_res.status(), StatusCode::OK);
    let ch_json: Value =
        serde_json::from_slice(&ch_res.into_body().collect().await.expect("body").to_bytes())
            .expect("json");
    assert!(ch_json["channels"].is_array());
}
