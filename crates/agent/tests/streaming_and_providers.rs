//! End-to-end integration tests for incremental SSE streaming (`OpenAiCompatProvider`,
//! `AnthropicProvider`, `GeminiProvider`) and live coalesced `OmniReply::Stream` delivery in
//! `DurableAgentRunner` against local loopback HTTP/SSE mock servers (zero API keys required).

#![cfg(all(feature = "openai-compat", feature = "anthropic", feature = "gemini"))]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use relega_agent::{
    AgentConfig, AgentTurnOutcome, AnthropicProvider, ChannelStreamSink, ChatMessage,
    DurableAgentRunner, GeminiProvider, LlmProvider, LlmRequest, OpenAiCompatProvider,
    PromptCachePolicy, ToolOutput, ToolRegistry, ToolSchema,
};
use relega_omni::{
    ChannelOptions, ChannelPeer, OmniKey, OmniReply, OmniStreamConfig, OmniStreamFrame,
};
use relega_storage::{MemoryDurableHost, SystemClock};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use tokio::time::sleep;

#[derive(Clone)]
struct CapturedRequest {
    request_line: String,
    headers: String,
    body: String,
}

async fn spawn_mock_http_server(
    responses: Vec<(String, Vec<String>)>,
) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let captured = Arc::new(Mutex::new(Vec::new()));
    let hits_bg = Arc::clone(&hits);
    let captured_bg = Arc::clone(&captured);

    let _handle = tokio::spawn(async move {
        for (status_and_headers, body_chunks) in responses {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let _ = hits_bg.fetch_add(1, Ordering::SeqCst);

            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;

            while let Ok(n) = stream.read(&mut tmp).await {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let header_str = String::from_utf8_lossy(&buf[..pos]);
                    for line in header_str.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    break;
                }
            }

            let raw = String::from_utf8_lossy(&buf);
            let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
            let request_line = head.lines().next().unwrap_or("").to_owned();
            captured_bg.lock().await.push(CapturedRequest {
                request_line,
                headers: head.to_owned(),
                body: body.to_owned(),
            });

            let _ = stream.write_all(status_and_headers.as_bytes()).await;
            let _ = stream.flush().await;
            for chunk in body_chunks {
                sleep(Duration::from_millis(5)).await;
                let _ = stream.write_all(chunk.as_bytes()).await;
                let _ = stream.flush().await;
            }
            let _ = stream.shutdown().await;
        }
    });

    (format!("http://{addr}"), hits, captured)
}

#[tokio::test]
async fn openai_sse_streams_text_and_tool_calls_incrementally() {
    let sse_header = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
    );
    let sse_chunks = vec![
        String::from("data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n"),
        String::from("data: {\"choices\":[{\"delta\":{\"content\":\"Relega!\"}}]}\n\n"),
        String::from(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_42\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"id\\\":\"}}]}}]}\n\n",
        ),
        String::from(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"ord-9\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":120,\"completion_tokens\":30}}\n\ndata: [DONE]\n\n",
        ),
    ];

    let (base_url, hits, captured) = spawn_mock_http_server(vec![(sse_header, sse_chunks)]).await;
    let provider =
        OpenAiCompatProvider::new(format!("{base_url}/v1"), Some(String::from("sk-test")))
            .with_pricing_microdollars_per_1k(100, 200);

    let (tx, mut rx) = mpsc::unbounded_channel();
    let req = LlmRequest {
        model: String::from("gpt-4o-mini"),
        messages: vec![ChatMessage::user("check order 9")],
        tools: Vec::new(),
        temperature: Some(0.1),
        max_tokens: Some(256),
        traceparent: Some(String::from(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        )),
        cache_policy: PromptCachePolicy::Disabled,
        reasoning_budget_tokens: None,
    };

    let streamed = provider
        .stream_complete_to(req, Some(tx))
        .await
        .expect("openai sse succeeds");

    let mut live_deltas = Vec::new();
    while let Ok(d) = rx.try_recv() {
        live_deltas.push(d);
    }

    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(live_deltas, vec!["Hello ", "Relega!"]);
    assert_eq!(streamed.chunks, vec!["Hello ", "Relega!"]);
    assert_eq!(streamed.response.content.as_deref(), Some("Hello Relega!"));
    assert_eq!(
        streamed.response.finish_reason.as_deref(),
        Some("tool_calls")
    );
    assert_eq!(streamed.response.tool_calls.len(), 1);
    assert_eq!(streamed.response.tool_calls[0].id, "call_42");
    assert_eq!(streamed.response.tool_calls[0].name, "lookup");
    assert_eq!(
        streamed.response.tool_calls[0].arguments,
        json!({ "id": "ord-9" })
    );
    assert_eq!(streamed.response.usage.input_tokens, 120);
    assert_eq!(streamed.response.usage.output_tokens, 30);
    assert!(streamed.response.usage.estimated_cost_microdollars > 0);

    let reqs = captured.lock().await;
    assert!(reqs[0].request_line.contains("/v1/chat/completions"));
    assert!(
        reqs[0]
            .headers
            .to_ascii_lowercase()
            .contains("traceparent:")
    );
    assert!(reqs[0].body.contains("\"stream\":true"));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies both JSON complete and SSE streaming Anthropic paths in one end-to-end test"
)]
async fn anthropic_complete_and_sse_streaming_with_prompt_caching() {
    let json_body = json!({
        "id": "msg_01",
        "type": "message",
        "role": "assistant",
        "content": [
            { "type": "text", "text": "Checking status." },
            { "type": "tool_use", "id": "toolu_1", "name": "lookup", "input": { "id": "A1" } }
        ],
        "stop_reason": "tool_use",
        "usage": { "input_tokens": 50, "output_tokens": 25 }
    })
    .to_string();
    let complete_header = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        json_body.len()
    );

    let sse_header = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
    );
    let sse_chunks = vec![
        String::from(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":80,\"output_tokens\":1}}}\n\n",
        ),
        String::from(
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        ),
        String::from(
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Order \"}}\n\n",
        ),
        String::from(
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"shipped.\"}}\n\n",
        ),
        String::from(
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_2\",\"name\":\"notify\",\"input\":{}}}\n\n",
        ),
        String::from(
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"msg\\\":\\\"ok\\\"}\"}}\n\n",
        ),
        String::from(
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":18}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ),
    ];

    let (base_url, _hits, captured) = spawn_mock_http_server(vec![
        (complete_header, vec![json_body]),
        (sse_header, sse_chunks),
    ])
    .await;

    let provider = AnthropicProvider::new("ant-secret")
        .with_base_url(&base_url)
        .with_prompt_caching(true);

    let req = LlmRequest {
        model: String::from("claude-sonnet-4-5"),
        messages: vec![
            ChatMessage::system("You are concise."),
            ChatMessage::user("Status?"),
        ],
        tools: vec![ToolSchema::read_only(
            "lookup",
            "Look up order",
            json!({ "type": "object" }),
        )],
        temperature: Some(0.2),
        max_tokens: Some(512),
        traceparent: None,
        cache_policy: PromptCachePolicy::Disabled,
        reasoning_budget_tokens: None,
    };

    let resp = provider
        .complete(req.clone())
        .await
        .expect("anthropic complete");
    assert_eq!(resp.content.as_deref(), Some("Checking status."));
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "toolu_1");
    assert_eq!(resp.usage.input_tokens, 50);

    let (tx, mut rx) = mpsc::unbounded_channel();
    let streamed = provider
        .stream_complete_to(req, Some(tx))
        .await
        .expect("anthropic sse");
    let mut deltas = Vec::new();
    while let Ok(d) = rx.try_recv() {
        deltas.push(d);
    }
    assert_eq!(deltas, vec!["Order ", "shipped."]);
    assert_eq!(streamed.response.content.as_deref(), Some("Order shipped."));
    assert_eq!(streamed.response.tool_calls.len(), 1);
    assert_eq!(streamed.response.tool_calls[0].name, "notify");
    assert_eq!(
        streamed.response.tool_calls[0].arguments,
        json!({ "msg": "ok" })
    );
    assert_eq!(streamed.response.usage.input_tokens, 80);
    assert_eq!(streamed.response.usage.output_tokens, 18);

    let reqs = captured.lock().await;
    assert!(
        reqs[0]
            .headers
            .to_ascii_lowercase()
            .contains("x-api-key: ant-secret")
    );
    assert!(
        reqs[0]
            .body
            .contains("\"cache_control\":{\"type\":\"ephemeral\"}")
    );
    assert!(reqs[1].body.contains("\"stream\":true"));
}

#[tokio::test]
async fn gemini_complete_and_sse_streaming_keeps_api_key_in_header() {
    let complete_body = json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [
                    { "text": "Looking up." },
                    { "functionCall": { "name": "lookup", "args": { "id": "G7" } } }
                ]
            },
            "finishReason": "STOP"
        }],
        "usageMetadata": { "promptTokenCount": 40, "candidatesTokenCount": 12 }
    })
    .to_string();
    let complete_header = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        complete_body.len()
    );

    let sse_header = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
    );
    let sse_chunks = vec![
        String::from(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"All \"}]}}]}\n\n",
        ),
        String::from(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":60,\"candidatesTokenCount\":9}}\n\n",
        ),
    ];

    let (base_url, _hits, captured) = spawn_mock_http_server(vec![
        (complete_header, vec![complete_body]),
        (sse_header, sse_chunks),
    ])
    .await;

    let provider = GeminiProvider::new("gem-secret").with_base_url(&base_url);
    let req = LlmRequest {
        model: String::from("gemini-2.5-flash"),
        messages: vec![
            ChatMessage::system("Be brief."),
            ChatMessage::user("Check G7"),
        ],
        tools: Vec::new(),
        temperature: Some(0.0),
        max_tokens: Some(128),
        traceparent: None,
        cache_policy: PromptCachePolicy::Disabled,
        reasoning_budget_tokens: None,
    };

    let resp = provider
        .complete(req.clone())
        .await
        .expect("gemini complete");
    assert_eq!(resp.content.as_deref(), Some("Looking up."));
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].name, "lookup");
    assert_eq!(resp.tool_calls[0].arguments, json!({ "id": "G7" }));

    let (tx, mut rx) = mpsc::unbounded_channel();
    let streamed = provider
        .stream_complete_to(req, Some(tx))
        .await
        .expect("gemini sse");
    let mut deltas = Vec::new();
    while let Ok(d) = rx.try_recv() {
        deltas.push(d);
    }
    assert_eq!(deltas, vec!["All ", "done!"]);
    assert_eq!(streamed.response.content.as_deref(), Some("All done!"));
    assert_eq!(streamed.response.usage.input_tokens, 60);
    assert_eq!(streamed.response.usage.output_tokens, 9);

    let reqs = captured.lock().await;
    assert!(!reqs[0].request_line.contains("gem-secret"));
    assert!(!reqs[1].request_line.contains("gem-secret"));
    assert!(
        reqs[0]
            .headers
            .to_ascii_lowercase()
            .contains("x-goog-api-key: gem-secret")
    );
    assert!(
        reqs[1]
            .request_line
            .contains("streamGenerateContent?alt=sse")
    );
}

#[tokio::test]
async fn durable_agent_runner_streams_live_frames_and_replays_with_zero_http_calls() {
    let sse_header = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
    );
    // Iteration 0: requests a tool call via SSE
    let iter0_chunks = vec![String::from(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"get_price\",\"arguments\":\"{\\\"sku\\\":\\\"pro\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":30,\"completion_tokens\":10}}\n\ndata: [DONE]\n\n",
    )];
    // Iteration 1: streams the final answer in 3 incremental SSE chunks
    let iter1_chunks = vec![
        String::from("data: {\"choices\":[{\"delta\":{\"content\":\"Pro plan \"}}]}\n\n"),
        String::from("data: {\"choices\":[{\"delta\":{\"content\":\"costs $19 \"}}]}\n\n"),
        String::from(
            "data: {\"choices\":[{\"delta\":{\"content\":\"per month.\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":55,\"completion_tokens\":14}}\n\ndata: [DONE]\n\n",
        ),
    ];

    let (base_url, hits, _) = spawn_mock_http_server(vec![
        (sse_header.clone(), iter0_chunks),
        (sse_header, iter1_chunks),
    ])
    .await;

    let provider = Arc::new(OpenAiCompatProvider::new(format!("{base_url}/v1"), None));
    let tools = ToolRegistry::new().register_fn(
        ToolSchema::read_only(
            "get_price",
            "Return price for SKU",
            json!({ "type": "object", "properties": { "sku": { "type": "string" } } }),
        ),
        |_ctx, args: Value| async move {
            let sku = args["sku"].as_str().unwrap_or("unknown");
            Ok(ToolOutput::json(json!({ "sku": sku, "usd": 19 })))
        },
    );

    let host = MemoryDurableHost::new(SystemClock);
    let (frame_tx, mut frame_rx) = mpsc::unbounded_channel::<OmniStreamFrame>();
    let config = AgentConfig::new("pricing-agent", "gpt-4o-mini")
        .with_stream_config(OmniStreamConfig::new(Duration::from_millis(0), 1));
    let runner = DurableAgentRunner::new(config.clone(), provider, tools, host)
        .with_stream_sink(Arc::new(ChannelStreamSink::new(frame_tx)));

    let peer = ChannelPeer::telegram(1, 100);
    let key = OmniKey::per_channel(&peer);

    let outcome = runner
        .start_or_resume("run-stream-1", &key, peer.clone(), "How much is pro?", None)
        .await
        .expect("agent stream run succeeds");

    let AgentTurnOutcome::Completed {
        answer,
        chunks,
        usage,
        ..
    } = &outcome
    else {
        panic!("expected Completed, got {outcome:?}");
    };

    assert_eq!(answer, "Pro plan costs $19 per month.");
    assert_eq!(chunks, &vec!["Pro plan ", "costs $19 ", "per month."]);
    assert_eq!(usage.input_tokens, 85);
    assert_eq!(usage.output_tokens, 24);
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    // Live coalesced frames arrived in order with a final terminal frame
    let mut live_frames = Vec::new();
    while let Ok(f) = frame_rx.try_recv() {
        live_frames.push(f);
    }
    assert!(live_frames.len() >= 2);
    assert!(live_frames.last().is_some_and(|f| f.is_final));
    assert_eq!(
        live_frames.last().map(|f| f.accumulated.as_str()),
        Some("Pro plan costs $19 per month.")
    );

    // Convert outcome into OmniReply::Stream ready for Telegram sendMessageDraft / Discord edit / Web WS
    let reply = outcome
        .to_omni_reply(config.stream_config.clone(), ChannelOptions::default())
        .expect("stream reply");
    let OmniReply::Stream(spec) = reply else {
        panic!("expected OmniReply::Stream");
    };
    assert_eq!(spec.final_text(), "Pro plan costs $19 per month.");
    let tg_outbox = spec.to_outbox_specs("tg:1", true);
    assert!(tg_outbox.iter().all(|o| o.idempotent));
    let discord_outbox = spec.to_outbox_specs("dc:1", false);
    assert!(!discord_outbox[0].idempotent);
    assert!(discord_outbox[1..].iter().all(|o| o.idempotent));

    // Replaying the completed run hits StepJournal / snapshot with ZERO extra HTTP requests!
    let replayed = runner
        .start_or_resume("run-stream-1", &key, peer, "How much is pro?", None)
        .await
        .expect("replay succeeds");
    assert!(matches!(replayed, AgentTurnOutcome::Completed { .. }));
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}
