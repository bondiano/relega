//! End-to-end verification of `relega-testing`'s Wave 3–4 DSLs:
//! `agent_conversation()` and fail-closed `mcp_mock()`.

use pretty_assertions::assert_eq;
use relega_agent::{AgentConfig, LlmResponse, TokenUsage, ToolCall, ToolOutput, ToolRegistry};
use relega_omni::ChannelPeer;
use relega_testing::{agent_conversation, mcp_mock};
use serde_json::json;

#[tokio::test]
async fn agent_conversation_and_mcp_mock_verify_hitl_and_zero_extra_tokens_on_restart() {
    let mock = mcp_mock("billing")
        .read_only_tool(
            "get_balance",
            "Read account balance",
            json!({ "type": "object", "properties": { "acct": { "type": "string" } } }),
            |args| async move {
                Ok(ToolOutput::json(
                    json!({ "acct": args["acct"], "usd": 120 }),
                ))
            },
        )
        .mutating_tool(
            "credit_account",
            "Apply credit to account",
            json!({
                "type": "object",
                "properties": {
                    "acct": { "type": "string" },
                    "usd": { "type": "integer" }
                },
                "required": ["acct", "usd"]
            }),
            |args| async move { Ok(ToolOutput::json(json!({ "credited_usd": args["usd"] }))) },
        );

    let tools = mock.register_into(ToolRegistry::new());
    let mut conv = agent_conversation(
        AgentConfig::new("test-billing", "gpt-4o-mini"),
        vec![
            LlmResponse {
                content: None,
                tool_calls: vec![ToolCall {
                    id: String::from("c1"),
                    name: String::from("billing.get_balance"),
                    arguments: json!({ "acct": "A-1" }),
                }],
                usage: TokenUsage {
                    input_tokens: 40,
                    output_tokens: 15,
                    estimated_cost_microdollars: 10,
                    ..TokenUsage::default()
                },
                finish_reason: Some(String::from("tool_calls")),
                ..LlmResponse::default()
            },
            LlmResponse {
                content: None,
                tool_calls: vec![ToolCall {
                    id: String::from("c2"),
                    name: String::from("billing.credit_account"),
                    arguments: json!({ "acct": "A-1", "usd": 50 }),
                }],
                usage: TokenUsage {
                    input_tokens: 60,
                    output_tokens: 20,
                    estimated_cost_microdollars: 15,
                    ..TokenUsage::default()
                },
                finish_reason: Some(String::from("tool_calls")),
                ..LlmResponse::default()
            },
            LlmResponse {
                content: Some(String::from("Credited $25 to A-1 after approval.")),
                tool_calls: Vec::new(),
                usage: TokenUsage {
                    input_tokens: 70,
                    output_tokens: 12,
                    estimated_cost_microdollars: 12,
                    ..TokenUsage::default()
                },
                finish_reason: Some(String::from("stop")),
                ..LlmResponse::default()
            },
        ],
        tools,
    );

    let user = ChannelPeer::web("test-room", "user-1");
    conv.with_peer(user.clone());

    conv.send("Check balance and credit $50 to A-1")
        .await
        .expect_awaiting_approval("billing.credit_account")
        .expect_llm_calls(2);

    // Simulate full worker crash/restart before human approval!
    conv.simulate_restart()
        .approve(&user, None, &[], Some(json!({ "acct": "A-1", "usd": 25 })))
        .await
        .expect_completed_contains("Credited $25")
        .expect_llm_calls(3);

    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "billing.get_balance");
    assert_eq!(calls[1].0, "billing.credit_account");
    assert_eq!(calls[1].1["usd"], 25);
}
