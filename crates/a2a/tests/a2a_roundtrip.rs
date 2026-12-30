//! End-to-end integration tests for `relega-a2a`:
//! - Public `GET /.well-known/agent.json` discovery
//! - Constant-time Bearer auth (`401 Unauthorized` on missing/wrong token)
//! - `tasks/send`, live SSE `tasks/sendSubscribe`, durable `tasks/get`, and `tasks/cancel`
//! - Local `DurableAgentRunner` delegating to a remote Relega A2A agent via `A2aRemoteAgentTool`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_a2a::{
    A2aClient, A2aMessage, A2aServer, A2aServerConfig, A2aStreamEvent, AgentAuthentication,
    AgentCard, AgentSkill, TaskCancelParams, TaskQueryParams, TaskSendParams, TaskState,
};
use relega_agent::{
    AgentConfig, AgentTurnOutcome, DurableAgentRunner, LlmFuture, LlmProvider, LlmRequest,
    LlmResponse, LlmStreamResponse, ProviderError, ToolApprovalPolicy, ToolCall, ToolRegistry,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::{ManualClock, MemoryDurableHost};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

struct StreamingLlm(Mutex<VecDeque<(Vec<String>, LlmResponse)>>);

impl LlmProvider for StreamingLlm {
    fn provider_name(&self) -> &'static str {
        "a2a-mock-llm"
    }

    fn complete(&self, _req: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        let next = self
            .0
            .lock()
            .expect("lock")
            .pop_front()
            .map(|(_, r)| r)
            .ok_or_else(|| ProviderError::Api {
                status: 500,
                message: String::from("queue empty"),
                retry_after_ms: None,
            });
        Box::pin(async move { next })
    }

    fn stream_complete_to(
        &self,
        _req: LlmRequest,
        delta_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> LlmFuture<'_, Result<LlmStreamResponse, ProviderError>> {
        let next = self.0.lock().expect("lock").pop_front();
        Box::pin(async move {
            let (chunks, response) = next.ok_or_else(|| ProviderError::Api {
                status: 500,
                message: String::from("queue empty"),
                retry_after_ms: None,
            })?;
            if let Some(tx) = delta_tx {
                for ch in &chunks {
                    let _ = tx.send(ch.clone());
                }
            }
            Ok(LlmStreamResponse { response, chunks })
        })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end A2A loopback test covering discovery, auth, tasks/send, SSE sendSubscribe, tasks/get, cancel, and A2aRemoteAgentTool delegation"
)]
async fn a2a_discovery_jsonrpc_sse_and_remote_agent_tool_delegation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let base_url = format!("http://{addr}");
    let rpc_url = format!("{base_url}/a2a");

    let remote_llm = Arc::new(StreamingLlm(Mutex::new(VecDeque::from([
        // 1. tasks/send
        (
            vec![String::from("Invoice #77 paid.")],
            LlmResponse {
                content: Some(String::from("Invoice #77 paid.")),
                ..LlmResponse::default()
            },
        ),
        // 2. tasks/sendSubscribe (streamed in 2 live chunks)
        (
            vec![String::from("Streamed "), String::from("analytics ready.")],
            LlmResponse {
                content: Some(String::from("Streamed analytics ready.")),
                ..LlmResponse::default()
            },
        ),
        // 3. Called via A2aRemoteAgentTool from parent DurableAgentRunner
        (
            vec![String::from("Billing balance is $1,250.00.")],
            LlmResponse {
                content: Some(String::from("Billing balance is $1,250.00.")),
                ..LlmResponse::default()
            },
        ),
    ]))));
    let mut remote_cfg = AgentConfig::new("billing-remote", "mock-llm");
    remote_cfg.stream_config.batch_interval_ms = 0;
    remote_cfg.stream_config.max_batch_bytes = 1;
    let remote_runner = Arc::new(DurableAgentRunner::new(
        remote_cfg,
        remote_llm,
        ToolRegistry::new(),
        MemoryDurableHost::new(ManualClock::new(1_000)),
    ));

    let card = AgentCard::new(
        "Billing Specialist",
        "Checks invoices and account balances",
        &rpc_url,
        "1.0.0",
    )
    .with_skill(AgentSkill {
        id: String::from("check_invoice"),
        name: String::from("Check Invoice"),
        description: String::from("Inspect invoice status"),
        tags: vec![String::from("billing")],
        examples: vec![String::from("Status of invoice #77")],
    })
    .with_authentication(AgentAuthentication {
        schemes: vec![String::from("Bearer")],
        credentials: None,
    });

    let server = A2aServer::new(
        remote_runner,
        card.clone(),
        A2aServerConfig::default().with_bearer_token("a2a-secret-key"),
    );
    let router = server.axum_router();
    let srv_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // 1. Discovery works publicly at /.well-known/agent.json
    let unauth_client = A2aClient::new();
    let discovered = unauth_client
        .discover_agent_card(&base_url)
        .await
        .expect("discover agent card");
    assert_eq!(discovered, card);

    // 2. Unauthenticated tasks/send fails with HTTP 401
    let denied = unauth_client
        .send_task(
            &rpc_url,
            TaskSendParams {
                id: String::from("t-denied"),
                session_id: None,
                message: A2aMessage::user_text("hi"),
                metadata: None,
            },
        )
        .await;
    assert!(denied.is_err());

    // 3. Authenticated tasks/send + durable tasks/get + tasks/cancel
    let client = A2aClient::new().with_bearer_token("a2a-secret-key");
    let sent = client
        .send_task(
            &rpc_url,
            TaskSendParams {
                id: String::from("t-1"),
                session_id: Some(String::from("sess-1")),
                message: A2aMessage::user_text("Check invoice #77"),
                metadata: None,
            },
        )
        .await
        .expect("tasks/send");
    assert_eq!(sent.status.state, TaskState::Completed);
    assert_eq!(sent.primary_text(), "Invoice #77 paid.");

    let fetched = client
        .get_task(
            &rpc_url,
            TaskQueryParams {
                id: String::from("t-1"),
                history_length: None,
            },
        )
        .await
        .expect("tasks/get");
    assert_eq!(fetched.status.state, TaskState::Completed);
    assert_eq!(fetched.primary_text(), "Invoice #77 paid.");

    let canceled = client
        .cancel_task(
            &rpc_url,
            TaskCancelParams {
                id: String::from("t-1"),
            },
        )
        .await
        .expect("tasks/cancel");
    assert_eq!(canceled.status.state, TaskState::Canceled);

    // 4. Live SSE streaming via tasks/sendSubscribe
    let mut seen_events = Vec::new();
    let streamed_task = client
        .send_task_subscribe(
            &rpc_url,
            TaskSendParams {
                id: String::from("t-stream"),
                session_id: None,
                message: A2aMessage::user_text("Run analytics"),
                metadata: None,
            },
            |ev| seen_events.push(ev.clone()),
        )
        .await
        .expect("tasks/sendSubscribe");
    assert_eq!(streamed_task.status.state, TaskState::Completed);
    assert_eq!(streamed_task.primary_text(), "Streamed analytics ready.");
    assert!(
        seen_events
            .iter()
            .any(|e| matches!(e, A2aStreamEvent::Artifact(_))),
        "expected streamed artifact SSE frames: {seen_events:?}"
    );
    assert!(seen_events.iter().any(|e| matches!(
        e,
        A2aStreamEvent::Status(s) if s.status.state == TaskState::Working && !s.is_final
    )));

    // 5. Parent DurableAgentRunner discovers remote A2A agent as a tool and delegates to it!
    let remote_tool = client
        .discover_tool(
            &base_url,
            "ask_billing_agent",
            ToolApprovalPolicy::AutoApprove,
        )
        .await
        .expect("discover tool");
    let parent_llm = Arc::new(StreamingLlm(Mutex::new(VecDeque::from([
        (
            vec![],
            LlmResponse {
                content: None,
                tool_calls: vec![ToolCall {
                    id: String::from("c1"),
                    name: String::from("ask_billing_agent"),
                    arguments: json!({ "task": "What is my balance?" }),
                }],
                ..LlmResponse::default()
            },
        ),
        (
            vec![String::from("Your current balance is $1,250.00.")],
            LlmResponse {
                content: Some(String::from("Your current balance is $1,250.00.")),
                ..LlmResponse::default()
            },
        ),
    ]))));
    let parent_runner = DurableAgentRunner::new(
        AgentConfig::new("orchestrator", "mock-llm"),
        parent_llm,
        ToolRegistry::new().register(remote_tool),
        MemoryDurableHost::new(ManualClock::new(2_000)),
    );
    let peer = ChannelPeer::web("chat", "alice");
    let key = OmniKey::per_channel(&peer);
    let outcome = parent_runner
        .start_or_resume("orch-1", &key, peer, "How much do I owe?", None)
        .await
        .expect("parent run");
    assert!(matches!(
        outcome,
        AgentTurnOutcome::Completed { ref answer, .. }
            if answer == "Your current balance is $1,250.00."
    ));

    srv_task.abort();
}
