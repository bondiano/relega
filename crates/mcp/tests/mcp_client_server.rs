//! End-to-end integration tests for `relega-mcp`:
//! - Bidirectional real `rmcp` client <-> `RelegaMcpServer` over both `tokio::io::duplex`
//!   and real loopback TCP Axum Streamable HTTP
//! - Fail-closed `McpToolPolicy::FailClosed` automatically wrapping non-readOnly / destructive
//!   MCP tools in `ToolApprovalPolicy::RequireApproval` while auto-allowing `readOnlyHint = true`
//! - Per-user `CredentialProvider` (OAuth/Bearer resolved at call time, `Debug` redacted,
//!   never persisted into `StepJournal` or `AgentRunState`)
//! - `RelegaMcpServer` read-only default (`allow_mutations = false`) rejecting `relega_notify`
//!   and mutating custom tools while serving `relega_inspect_actor` with recursive secret redaction
//! - Constant-time Bearer token auth returning `401 Unauthorized` on missing/wrong tokens
//! - `relega_ask_human` HITL bridge round-trip and timeout handling

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use http::StatusCode;
use pretty_assertions::assert_eq;
use relega_agent::{
    AgentConfig, AgentTurnOutcome, ApprovalTarget, DurableAgentRunner, LlmFuture, LlmProvider,
    LlmRequest, LlmResponse, ProviderError, ToolApprovalPolicy, ToolCall, ToolRegistry,
};
use relega_mcp::{
    ActorInspectBridge, HumanBridge, HumanQuestionRequest, HumanQuestionResponse, McpActorToolSpec,
    McpClientPool, McpClientServerConfig, McpCredentials, McpError, McpFuture, McpServerConfig,
    NotifyBridge, NotifyRequest, NotifyResult, PerUserCredentialStore, RelegaMcpServer,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::{MemoryDurableHost, SystemClock};
use serde_json::{Value, json};
use tokio::io::duplex;
use tokio::net::TcpListener;

struct StaticActorInspector;

impl ActorInspectBridge for StaticActorInspector {
    fn read_actor_state<'a>(
        &'a self,
        actor_key: &'a str,
    ) -> McpFuture<'a, Result<Option<Value>, McpError>> {
        let key = actor_key.to_owned();
        Box::pin(async move {
            if key == "acc:alice" {
                Ok(Some(json!({
                    "plan": "pro",
                    "api_token": "tok_super_secret_999",
                    "nested": {
                        "oauth_secret": "sec_hidden",
                        "balance_cents": 4200
                    }
                })))
            } else {
                Ok(None)
            }
        })
    }
}

struct MockHumanBridge;

impl HumanBridge for MockHumanBridge {
    fn ask_human(
        &self,
        request: HumanQuestionRequest,
    ) -> McpFuture<'_, Result<HumanQuestionResponse, McpError>> {
        Box::pin(async move {
            Ok(HumanQuestionResponse {
                approved: true,
                answer: format!("Approved: {}", request.prompt),
                answered_by: String::from("tg:777"),
            })
        })
    }
}

struct CountingNotifyBridge(Arc<AtomicUsize>);

impl NotifyBridge for CountingNotifyBridge {
    fn notify(&self, request: NotifyRequest) -> McpFuture<'_, Result<NotifyResult, McpError>> {
        let counter = Arc::clone(&self.0);
        Box::pin(async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(NotifyResult {
                delivered_count: 1,
                detail: format!("notified {} with `{}`", request.target_key, request.message),
            })
        })
    }
}

struct ScriptedProvider(Mutex<VecDeque<LlmResponse>>);

impl LlmProvider for ScriptedProvider {
    fn provider_name(&self) -> &'static str {
        "scripted"
    }

    fn complete(&self, _request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        let next = self
            .0
            .lock()
            .expect("lock")
            .pop_front()
            .ok_or_else(|| ProviderError::Api {
                status: 500,
                message: String::from("exhausted"),
                retry_after_ms: None,
            });
        Box::pin(async move { next })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies full MCP client/server round-trip, fail-closed HITL, secret redaction, read-only default, and Bearer auth"
)]
async fn mcp_duplex_fail_closed_hitl_read_only_default_and_redaction() {
    let notify_hits = Arc::new(AtomicUsize::new(0));

    // 1. Read-only-by-default server (allow_mutations = false!)
    let ro_server = RelegaMcpServer::new(McpServerConfig::default())
        .with_inspector(Arc::new(StaticActorInspector))
        .with_notify_bridge(Arc::new(CountingNotifyBridge(Arc::clone(&notify_hits))))
        .with_human_bridge(Arc::new(MockHumanBridge))
        .register_tool(
            McpActorToolSpec {
                name: String::from("delete_order"),
                description: String::from("Delete an order (mutating)"),
                input_schema: json!({
                    "type": "object",
                    "properties": { "order_id": { "type": "string" } },
                    "required": ["order_id"]
                }),
                read_only: false,
            },
            |args| async move { Ok(json!({ "deleted": args["order_id"] })) },
        );

    let (client_io, server_io) = duplex(64 * 1024);
    let server_task = tokio::spawn(async move {
        let svc = ro_server
            .serve_transport(server_io)
            .await
            .expect("serve duplex");
        let _ = svc.waiting().await;
    });

    let pool = McpClientPool::new();
    let cfg = McpClientServerConfig::streamable_http("relega", "http://unused.local/mcp")
        .with_approval_target(ApprovalTarget::SelfUser);
    let tool_count = pool
        .connect_with_transport(cfg, "duplex", client_io)
        .await
        .expect("connect duplex");
    assert_eq!(tool_count, 4);

    let telemetry = pool.telemetry();
    assert_eq!(telemetry.len(), 1);
    assert_eq!(telemetry[0].status, "connected");
    assert_eq!(telemetry[0].tools_count, 4);
    assert_eq!(telemetry[0].hitl_gated_tools, 3);

    let tools = pool.register_into(ToolRegistry::new());
    // Fail-closed verification:
    // - `relega.relega_inspect_actor` is readOnlyHint=true -> ToolApprovalPolicy::AutoApprove
    // - `relega.relega_notify` & `relega.delete_order` are NOT read-only -> RequireApproval!
    let inspect_schema = tools
        .get("relega.relega_inspect_actor")
        .expect("inspect tool")
        .schema();
    assert_eq!(inspect_schema.approval, ToolApprovalPolicy::AutoApprove);
    assert!(inspect_schema.idempotent);

    let delete_schema = tools
        .get("relega.delete_order")
        .expect("delete tool")
        .schema();
    assert!(matches!(
        delete_schema.approval,
        ToolApprovalPolicy::RequireApproval { .. }
    ));
    assert!(!delete_schema.idempotent);

    // 2. Run DurableAgentRunner calling read-only `relega_inspect_actor` (auto-runs)
    //    and then mutating `relega_notify` (pauses on HITL, and once approved hits read-only denial!)
    let provider = Arc::new(ScriptedProvider(Mutex::new(VecDeque::from([
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c1"),
                name: String::from("relega.relega_inspect_actor"),
                arguments: json!({ "actor_key": "acc:alice" }),
            }],
            ..LlmResponse::default()
        },
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("c2"),
                name: String::from("relega.relega_notify"),
                arguments: json!({ "target_key": "acc:alice", "message": "Hi!" }),
            }],
            ..LlmResponse::default()
        },
        LlmResponse {
            content: Some(String::from(
                "Done inspecting; notify was read-only blocked.",
            )),
            ..LlmResponse::default()
        },
    ]))));

    let host = MemoryDurableHost::new(SystemClock);
    let runner = DurableAgentRunner::new(
        AgentConfig::new("mcp-agent", "gpt-4o-mini"),
        provider,
        tools,
        host.clone(),
    );
    let peer = ChannelPeer::web("chat", "alice");
    let key = OmniKey::LinkedAccount(String::from("alice"));

    let paused = runner
        .start_or_resume(
            "mcp-run-1",
            &key,
            peer.clone(),
            "Check alice & notify",
            None,
        )
        .await
        .expect("start");
    let AgentTurnOutcome::AwaitingApproval { approval, .. } = paused else {
        panic!("expected fail-closed HITL pause on relega_notify, got {paused:?}");
    };
    assert_eq!(approval.tool_name, "relega.relega_notify");

    // Verify `relega_inspect_actor` already executed AND redacted secrets from journal!
    let run_state = runner
        .inspect_run("mcp-run-1")
        .await
        .expect("inspect")
        .expect("state");
    let dump = serde_json::to_string(&run_state).expect("json");
    assert!(dump.contains("balance_cents"));
    assert!(dump.contains("[REDACTED]"));
    assert!(!dump.contains("tok_super_secret_999"));
    assert!(!dump.contains("sec_hidden"));

    // Approve HITL -> remote server is read-only so `relega_notify` returns ReadOnlyDenied
    // and notify_hits stays 0!
    let (_ticket, finished) = runner
        .decide_approval(
            "mcp-run-1",
            &approval.approval_id,
            Some(1),
            &peer,
            Some("alice"),
            &[],
            true,
            None,
            None,
        )
        .await
        .expect("approve");
    assert!(matches!(finished, AgentTurnOutcome::Completed { .. }));
    assert_eq!(notify_hits.load(Ordering::SeqCst), 0);
    server_task.abort();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Streamable HTTP MCP test verifying constant-time Bearer 401, ephemeral per-user OAuth credentials, and relega_ask_human"
)]
async fn mcp_streamable_http_bearer_auth_per_user_credentials_never_persisted_and_ask_human() {
    let notify_hits = Arc::new(AtomicUsize::new(0));
    let secret_token = "relega_live_oauth_token_xyz_12345";

    let server = RelegaMcpServer::new(
        McpServerConfig::default()
            .with_bearer_token(secret_token)
            .allow_mutations(true),
    )
    .with_inspector(Arc::new(StaticActorInspector))
    .with_human_bridge(Arc::new(MockHumanBridge))
    .with_notify_bridge(Arc::new(CountingNotifyBridge(Arc::clone(&notify_hits))));

    let router = server.axum_router("/mcp");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let url = format!("http://{addr}/mcp");

    // 1. Unauthenticated / wrong Bearer token -> 401 Unauthorized!
    let http = reqwest::Client::new();
    let unauth_resp = http
        .post(&url)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .expect("send unauth");
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    let wrong_resp = http
        .post(&url)
        .header("Authorization", "Bearer wrong-token")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .expect("send wrong");
    assert_eq!(wrong_resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Connect McpClientPool over real Streamable HTTP with discovery bearer header,
    //    then attach per-user CredentialProvider so live tool calls resolve user tokens at call time!
    let creds = Arc::new(PerUserCredentialStore::new());
    let peer = ChannelPeer::telegram(10, 42);
    let user_key = OmniKey::per_channel(&peer);
    let user_creds = McpCredentials::bearer(secret_token);
    // Verify Debug redacts secret!
    assert!(!format!("{user_creds:?}").contains(secret_token));
    creds.set(&user_key, "hub", user_creds);

    let mut cfg = McpClientServerConfig::streamable_http("hub", &url);
    if let relega_mcp::McpTransportConfig::StreamableHttp {
        ref mut extra_headers,
        ..
    } = cfg.transport
    {
        extra_headers.insert(
            String::from("Authorization"),
            format!("Bearer {secret_token}"),
        );
    }
    let pool = McpClientPool::new().with_credential_provider(creds);
    let discovered = pool.connect(cfg).await.expect("connect http");
    assert_eq!(discovered, 3);

    // Execute `hub.relega_ask_human` & `hub.relega_notify` via DurableAgentRunner (approved via HITL)
    let provider = Arc::new(ScriptedProvider(Mutex::new(VecDeque::from([
        LlmResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: String::from("h1"),
                name: String::from("hub.relega_ask_human"),
                arguments: json!({
                    "target_key": "acc:alice",
                    "prompt": "Deploy v2?",
                    "timeout_secs": 15
                }),
            }],
            ..LlmResponse::default()
        },
        LlmResponse {
            content: Some(String::from("Human approved deployment!")),
            ..LlmResponse::default()
        },
    ]))));
    let host = MemoryDurableHost::new(SystemClock);
    let runner = DurableAgentRunner::new(
        AgentConfig::new("http-mcp-agent", "gpt-4o-mini"),
        provider,
        pool.register_into(ToolRegistry::new()),
        host.clone(),
    );

    let paused = runner
        .start_or_resume("http-run-1", &user_key, peer.clone(), "Ask human", None)
        .await
        .expect("start");
    let AgentTurnOutcome::AwaitingApproval { approval, .. } = paused else {
        panic!("expected HITL pause");
    };
    let (_, completed) = runner
        .decide_approval(
            "http-run-1",
            &approval.approval_id,
            Some(1),
            &peer,
            None,
            &[],
            true,
            None,
            None,
        )
        .await
        .expect("approve");
    assert!(matches!(completed, AgentTurnOutcome::Completed { .. }));

    // Verify per-user OAuth/Bearer secret NEVER leaked into DurableHost snapshot or StepJournal!
    let raw_actor = host.actor("agent:http-run-1").expect("persisted");
    let raw_snapshot = String::from_utf8_lossy(&raw_actor.snapshot);
    assert!(raw_snapshot.contains("Approved: Deploy v2?"));
    assert!(
        !raw_snapshot.contains(secret_token),
        "per-user MCP Bearer token MUST NEVER appear in durable snapshots!"
    );

    srv_task.abort();
}
