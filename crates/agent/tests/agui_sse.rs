//! End-to-end tests for the AG-UI SSE adapter (`POST /agui`, `POST /agui/hitl`) over
//! `relega-axum` + `relega-agent`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use relega_agent::{
    AgUiConfig, AgUiEvent, AgentConfig, AgentTool, ApprovalTarget, DurableAgentRunner, LlmFuture,
    LlmProvider, LlmRequest, LlmResponse, LlmStreamResponse, ProviderError, ToolApprovalPolicy,
    ToolCall, ToolContext, ToolError, ToolFuture, ToolOutput, ToolRegistry, ToolSchema,
    agui_router,
};
use relega_storage::{ManualClock, MemoryDurableHost};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tower::ServiceExt as _;

struct StreamingMockLlm(Mutex<VecDeque<(Vec<String>, LlmResponse)>>);

impl LlmProvider for StreamingMockLlm {
    fn provider_name(&self) -> &'static str {
        "streaming-mock"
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
                message: String::from("empty"),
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
                message: String::from("empty"),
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

struct WireTransferTool;

impl AgentTool for WireTransferTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: String::from("wire_transfer"),
            description: String::from("Send money (HITL-gated)"),
            parameters: json!({
                "type": "object",
                "properties": { "amount": { "type": "integer" } },
                "required": ["amount"]
            }),
            idempotent: false,
            approval: ToolApprovalPolicy::require(ApprovalTarget::SelfUser, 60),
        }
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move { Ok(ToolOutput::json(json!({ "sent": args["amount"] }))) })
    }
}

fn parse_sse_events(raw: &str) -> Vec<AgUiEvent> {
    raw.split("\n\n")
        .filter_map(|frame| frame.strip_prefix("data: "))
        .filter_map(|payload| serde_json::from_str::<AgUiEvent>(payload.trim()).ok())
        .collect()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies Bearer auth, live SSE streaming deltas, HITL CUSTOM card pause, and /agui/hitl resume"
)]
async fn agui_streams_live_deltas_emits_hitl_custom_event_and_resumes() {
    let llm = Arc::new(StreamingMockLlm(Mutex::new(VecDeque::from([
        (
            vec![],
            LlmResponse {
                content: None,
                tool_calls: vec![ToolCall {
                    id: String::from("tc_1"),
                    name: String::from("wire_transfer"),
                    arguments: json!({ "amount": 250 }),
                }],
                ..LlmResponse::default()
            },
        ),
        (
            vec![String::from("Transfer of "), String::from("$250 complete!")],
            LlmResponse {
                content: Some(String::from("Transfer of $250 complete!")),
                ..LlmResponse::default()
            },
        ),
    ]))));

    let tools = ToolRegistry::new().register(WireTransferTool);
    let host = MemoryDurableHost::new(ManualClock::new(1_000));
    let mut cfg = AgentConfig::new("bank-agent", "mock-llm");
    cfg.stream_config.batch_interval_ms = 0;
    cfg.stream_config.max_batch_bytes = 1;
    let runner = Arc::new(DurableAgentRunner::new(cfg, llm, tools, host));

    let app = agui_router(
        runner,
        AgUiConfig::default()
            .with_base_path("/agui")
            .with_bearer_token("agui-secret"),
    );

    // 1. Missing bearer token -> 401
    let unauth_req = Request::builder()
        .method(Method::POST)
        .uri("/agui")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "threadId": "th-1",
                "runId": "run-1",
                "messages": [{ "role": "user", "content": "Wire $250" }]
            })
            .to_string(),
        ))
        .expect("req");
    let unauth_resp = app.clone().oneshot(unauth_req).await.expect("oneshot");
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Start run -> pauses on HITL and emits CUSTOM `relega.hitl_approval_required`
    let run_req = Request::builder()
        .method(Method::POST)
        .uri("/agui")
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, "Bearer agui-secret")
        .body(Body::from(
            json!({
                "threadId": "th-1",
                "runId": "run-1",
                "messages": [{ "role": "user", "content": "Wire $250" }]
            })
            .to_string(),
        ))
        .expect("req");
    let run_resp = app.clone().oneshot(run_req).await.expect("oneshot");
    assert_eq!(run_resp.status(), StatusCode::OK);
    let ct = run_resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.starts_with("text/event-stream"), "content-type: {ct}");
    let raw_body = String::from_utf8(
        run_resp
            .into_body()
            .collect()
            .await
            .expect("collect")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");
    let events = parse_sse_events(&raw_body);
    assert!(matches!(events.first(), Some(AgUiEvent::RunStarted { .. })));

    let approval_id = events
        .iter()
        .find_map(|ev| match ev {
            AgUiEvent::Custom { name, value, .. } if name == "relega.hitl_approval_required" => {
                value
                    .get("approvalId")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            }
            _ => None,
        })
        .expect("expected relega.hitl_approval_required custom event");

    // 3. Approve via POST /agui/hitl -> streams TEXT_MESSAGE_START/CONTENT/END + TOOL_CALL_RESULT + STATE_SNAPSHOT + RUN_FINISHED!
    let hitl_req = Request::builder()
        .method(Method::POST)
        .uri("/agui/hitl")
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, "Bearer agui-secret")
        .body(Body::from(
            json!({
                "threadId": "th-1",
                "runId": "run-1",
                "approvalId": approval_id,
                "approve": true,
                "expectedRev": 1
            })
            .to_string(),
        ))
        .expect("req");
    let hitl_resp = app.oneshot(hitl_req).await.expect("oneshot");
    assert_eq!(hitl_resp.status(), StatusCode::OK);
    let resumed_raw = String::from_utf8(
        hitl_resp
            .into_body()
            .collect()
            .await
            .expect("collect")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8");
    let resumed = parse_sse_events(&resumed_raw);
    assert!(
        resumed
            .iter()
            .any(|e| matches!(e, AgUiEvent::TextMessageStart { .. })),
        "events: {resumed:?}"
    );
    let streamed_text: String = resumed
        .iter()
        .filter_map(|e| match e {
            AgUiEvent::TextMessageContent { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed_text, "Transfer of $250 complete!");
    assert!(
        resumed
            .iter()
            .any(|e| matches!(e, AgUiEvent::ToolCallResult { .. }))
    );
    assert!(
        resumed
            .iter()
            .any(|e| matches!(e, AgUiEvent::StateSnapshot { .. }))
    );
    assert!(matches!(
        resumed.last(),
        Some(AgUiEvent::RunFinished { .. })
    ));
}
