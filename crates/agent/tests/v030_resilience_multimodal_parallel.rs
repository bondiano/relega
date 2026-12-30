//! Integration tests covering v0.3.0 Tracks 2, 3, and 4:
//! - Track 2: `HttpResilienceConfig` timeouts/retries/`Retry-After`, pre-first-token vs
//!   post-first-token `ResilientProvider`, `FallbackProvider` circuit breaker & client-error
//!   pass-through, and `ModelRouter` role dispatch (`Summarizer`, `Calm`, `StructuredRetry`).
//! - Track 3: Multimodal `ChatMessage` + `MediaRef` + `BlobStore` + lazy `MediaResolver`,
//!   `ContentPart::Reasoning` signature preservation, `PromptCachePolicy`, and `cached_input_tokens`
//!   / `reasoning_tokens` budget accounting.
//! - Track 4: `#[relega_tool]` (stateless, stateful, HITL `Grant<ToolApproved>`),
//!   `ToolRegistry::register_typed` / `register_typed_hitl`, and barrier-batched parallel read-only
//!   tool execution with concurrency cap, per-tool timeout/error isolation, and ordering barriers.

#![cfg(all(feature = "openai-compat", feature = "anthropic", feature = "gemini"))]

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use relega_agent::{
    AgentBudget, AgentConfig, AgentTurnOutcome, AnthropicProvider, BlobStore, BudgetViolation,
    CalmBridge, ChannelFileFetcher, ChatMessage, CircuitBreakerConfig, ContentPart,
    DurableAgentRunner, EmbeddingProvider, FallbackEntry, FallbackProvider, FetchedMedia,
    GeminiEmbedder, GeminiProvider, HttpResilienceConfig, LlmFuture, LlmProvider, LlmRequest,
    LlmResponse, LlmStreamResponse, MediaError, MediaFuture, MediaKind, MediaRef, MediaResolver,
    MemoryBlobStore, MemoryPolicy, ModelRole, ModelRoute, ModelRouter, OpenAiCompatEmbedder,
    OpenAiCompatProvider, PromptCachePolicy, ProviderError, ResilientProvider,
    StructuredOutputSpec, StructuredTurnOutcome, ToolApprovalPolicy, ToolApproved, ToolCall,
    ToolContext, ToolError, ToolOutput, ToolRegistry, ToolSchema, relega_tool,
};
use relega_core::router::Grant;
use relega_omni::{
    ChannelId, ChannelPeer, OmniAttachment, OmniAttachmentKind, OmniEvent, OmniKey, OmniMediaSource,
};
use relega_storage::{MemoryDurableHost, SystemClock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::sleep;

struct MockHttpResponse {
    status_line: String,
    headers: Vec<(String, String)>,
    body: String,
    delay: Duration,
}

async fn spawn_http_script(
    responses: Vec<MockHttpResponse>,
) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));

    let hits_clone = Arc::clone(&hits);
    let bodies_clone = Arc::clone(&bodies);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let next = queue.lock().expect("lock").pop_front();
            let Some(resp) = next else {
                break;
            };
            hits_clone.fetch_add(1, Ordering::SeqCst);
            let mut buf = vec![0_u8; 64 * 1024];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body_part = raw.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
            bodies_clone.lock().expect("lock").push(body_part);
            if !resp.delay.is_zero() {
                sleep(resp.delay).await;
            }
            let mut raw_resp = format!("{}\r\n", resp.status_line);
            for (k, v) in &resp.headers {
                let _ = write!(raw_resp, "{k}: {v}\r\n");
            }
            let _ = write!(
                raw_resp,
                "content-length: {}\r\nconnection: close\r\n\r\n{}",
                resp.body.len(),
                resp.body
            );
            let _ = socket.write_all(raw_resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    (format!("http://{addr}"), hits, bodies)
}

fn simple_request(model: &str, text: &str, cache_policy: PromptCachePolicy) -> LlmRequest {
    LlmRequest {
        model: model.to_owned(),
        messages: vec![ChatMessage::user(text)],
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
        traceparent: None,
        cache_policy,
        reasoning_budget_tokens: None,
    }
}

#[tokio::test]
async fn http_resilience_retries_429_529_and_enforces_timeouts() {
    let ok_openai = json!({
        "choices": [{
            "message": { "role": "assistant", "content": "Recovered!" },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 20,
            "completion_tokens": 5,
            "prompt_tokens_details": { "cached_tokens": 12 },
            "completion_tokens_details": { "reasoning_tokens": 3 }
        }
    })
    .to_string();

    let (base, hits, _) = spawn_http_script(vec![
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 429 Too Many Requests"),
            headers: vec![(String::from("Retry-After"), String::from("0.01"))],
            body: String::from("rate limited"),
            delay: Duration::ZERO,
        },
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 529 Overloaded"),
            headers: Vec::new(),
            body: String::from("overloaded"),
            delay: Duration::ZERO,
        },
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 200 OK"),
            headers: vec![(
                String::from("content-type"),
                String::from("application/json"),
            )],
            body: ok_openai,
            delay: Duration::ZERO,
        },
    ])
    .await;

    let resilience = HttpResilienceConfig::default()
        .with_timeouts(
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_retries(3, Duration::from_millis(5), Duration::from_millis(30));

    let provider = OpenAiCompatProvider::new(format!("{base}/v1"), Some(String::from("k")))
        .with_resilience(resilience);
    let resp = provider
        .complete(simple_request("gpt-4o-mini", "hi", PromptCachePolicy::Auto))
        .await
        .expect("retries recover on 3rd attempt");

    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert_eq!(resp.content.as_deref(), Some("Recovered!"));
    assert_eq!(resp.usage.cached_input_tokens, 12);
    assert_eq!(resp.usage.reasoning_tokens, 3);

    // Timeout enforcement
    let (slow_base, _, _) = spawn_http_script(vec![MockHttpResponse {
        status_line: String::from("HTTP/1.1 200 OK"),
        headers: Vec::new(),
        body: String::from("{}"),
        delay: Duration::from_millis(250),
    }])
    .await;
    let fast_timeout = HttpResilienceConfig::no_retries().with_timeouts(
        Duration::from_secs(1),
        Duration::from_millis(40),
        Duration::from_millis(40),
    );
    let timeout_provider =
        OpenAiCompatProvider::new(format!("{slow_base}/v1"), None).with_resilience(fast_timeout);
    let err = timeout_provider
        .complete(simple_request(
            "gpt-4o-mini",
            "slow",
            PromptCachePolicy::Disabled,
        ))
        .await
        .expect_err("must time out");
    assert!(matches!(err, ProviderError::Timeout(_)), "got {err:?}");
}

#[tokio::test]
async fn embedder_clients_retry_503_and_429() {
    let resilience = HttpResilienceConfig::default()
        .with_timeouts(
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_retries(3, Duration::from_millis(5), Duration::from_millis(30));
    let (emb_base, emb_hits, _) = spawn_http_script(vec![
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 503 Service Unavailable"),
            headers: Vec::new(),
            body: String::from("busy"),
            delay: Duration::ZERO,
        },
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 200 OK"),
            headers: vec![(
                String::from("content-type"),
                String::from("application/json"),
            )],
            body: json!({ "data": [{ "embedding": [0.25, 0.75] }] }).to_string(),
            delay: Duration::ZERO,
        },
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 429 Too Many Requests"),
            headers: vec![(String::from("Retry-After"), String::from("0.01"))],
            body: String::from("quota"),
            delay: Duration::ZERO,
        },
        MockHttpResponse {
            status_line: String::from("HTTP/1.1 200 OK"),
            headers: vec![(
                String::from("content-type"),
                String::from("application/json"),
            )],
            body: json!({ "embedding": { "values": [1.0, 0.0] } }).to_string(),
            delay: Duration::ZERO,
        },
    ])
    .await;

    let oai_emb = OpenAiCompatEmbedder::new(format!("{emb_base}/v1"), None, "text-embedding-3")
        .with_resilience(resilience.clone());
    assert_eq!(
        oai_emb.embed("hello").await.expect("oai embed"),
        vec![0.25, 0.75]
    );

    let gem_emb = GeminiEmbedder::new("gem-key", "text-embedding-004")
        .with_base_url(&emb_base)
        .with_resilience(resilience);
    assert_eq!(
        gem_emb.embed("hello").await.expect("gem embed"),
        vec![1.0, 0.0]
    );
    assert_eq!(emb_hits.load(Ordering::SeqCst), 4);
}

enum StreamAction {
    FailBeforeToken(ProviderError),
    EmitThenFail(String, ProviderError),
    Succeed(Vec<String>, LlmResponse),
}

struct ScriptedStreamProvider {
    name: &'static str,
    calls: AtomicUsize,
    actions: Mutex<VecDeque<StreamAction>>,
    seen_models: Mutex<Vec<String>>,
}

impl ScriptedStreamProvider {
    fn new(name: &'static str, actions: Vec<StreamAction>) -> Self {
        Self {
            name,
            calls: AtomicUsize::new(0),
            actions: Mutex::new(VecDeque::from(actions)),
            seen_models: Mutex::new(Vec::new()),
        }
    }
}

impl LlmProvider for ScriptedStreamProvider {
    fn provider_name(&self) -> &'static str {
        self.name
    }

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen_models.lock().expect("lock").push(request.model);
        let action = self.actions.lock().expect("lock").pop_front();
        Box::pin(async move {
            match action {
                Some(StreamAction::FailBeforeToken(err) | StreamAction::EmitThenFail(_, err)) => {
                    Err(err)
                }
                Some(StreamAction::Succeed(_, resp)) => Ok(resp),
                None => Err(ProviderError::Transport(String::from("empty"))),
            }
        })
    }

    fn stream_complete_to(
        &self,
        request: LlmRequest,
        delta_tx: Option<UnboundedSender<String>>,
    ) -> LlmFuture<'_, Result<LlmStreamResponse, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen_models.lock().expect("lock").push(request.model);
        let action = self.actions.lock().expect("lock").pop_front();
        Box::pin(async move {
            match action {
                Some(StreamAction::FailBeforeToken(err)) => Err(err),
                Some(StreamAction::EmitThenFail(tok, err)) => {
                    if let Some(tx) = delta_tx {
                        let _ = tx.send(tok);
                    }
                    Err(err)
                }
                Some(StreamAction::Succeed(chunks, response)) => {
                    if let Some(tx) = delta_tx {
                        for c in &chunks {
                            let _ = tx.send(c.clone());
                        }
                    }
                    Ok(LlmStreamResponse { chunks, response })
                }
                None => Err(ProviderError::Transport(String::from("empty"))),
            }
        })
    }
}

#[tokio::test]
async fn resilient_stream_retries_only_before_first_token() {
    let cfg = HttpResilienceConfig::default().with_retries(
        2,
        Duration::from_millis(1),
        Duration::from_millis(5),
    );

    let pre_tok = ResilientProvider::new(
        ScriptedStreamProvider::new(
            "primary",
            vec![
                StreamAction::FailBeforeToken(ProviderError::Api {
                    status: 429,
                    message: String::from("rate limit"),
                    retry_after_ms: Some(1),
                }),
                StreamAction::Succeed(
                    vec![String::from("ok")],
                    LlmResponse {
                        content: Some(String::from("ok")),
                        ..LlmResponse::default()
                    },
                ),
            ],
        ),
        cfg.clone(),
    );
    let (tx, mut rx) = unbounded_channel();
    let res = pre_tok
        .stream_complete_to(
            simple_request("m1", "hi", PromptCachePolicy::Disabled),
            Some(tx),
        )
        .await
        .expect("pre-first-token retry succeeds");
    assert_eq!(res.response.content.as_deref(), Some("ok"));
    assert_eq!(rx.recv().await.as_deref(), Some("ok"));

    let post_tok = ResilientProvider::new(
        ScriptedStreamProvider::new(
            "primary",
            vec![
                StreamAction::EmitThenFail(
                    String::from("partial "),
                    ProviderError::Transport(String::from("tcp reset")),
                ),
                StreamAction::Succeed(vec![String::from("MUST NOT RUN")], LlmResponse::default()),
            ],
        ),
        cfg,
    );
    let (tx2, mut rx2) = unbounded_channel();
    let err = post_tok
        .stream_complete_to(
            simple_request("m1", "hi", PromptCachePolicy::Disabled),
            Some(tx2),
        )
        .await
        .expect_err("must not retry after first token");
    assert!(matches!(err, ProviderError::StreamInterrupted(_)));
    assert_eq!(rx2.recv().await.as_deref(), Some("partial "));
    assert!(rx2.try_recv().is_err());
}

fn api_err(status: u16, msg: &str) -> StreamAction {
    StreamAction::FailBeforeToken(ProviderError::Api {
        status,
        message: msg.to_owned(),
        retry_after_ms: None,
    })
}

#[tokio::test]
async fn fallback_provider_circuit_breaker_and_client_error_passthrough() {
    let p_bad = Arc::new(ScriptedStreamProvider::new(
        "anthropic",
        vec![api_err(503, "down"), api_err(503, "still down")],
    ));
    let mk_ok = |s: &str| {
        StreamAction::Succeed(
            vec![s.to_owned()],
            LlmResponse {
                content: Some(s.to_owned()),
                ..LlmResponse::default()
            },
        )
    };
    let p_good = Arc::new(ScriptedStreamProvider::new(
        "openai",
        vec![mk_ok("fb1"), mk_ok("fb2"), mk_ok("fb3")],
    ));
    let fallback = FallbackProvider::new(vec![
        FallbackEntry {
            provider: Arc::clone(&p_bad) as Arc<dyn LlmProvider>,
            model_override: None,
        },
        FallbackEntry {
            provider: Arc::clone(&p_good) as Arc<dyn LlmProvider>,
            model_override: Some(String::from("gpt-4o-mini")),
        },
    ])
    .with_circuit_breaker(CircuitBreakerConfig {
        failure_threshold: 2,
        open_cooldown: Duration::from_secs(60),
    });

    let base_req = simple_request("claude-sonnet-4-5", "hello", PromptCachePolicy::Disabled);
    for (idx, expected) in ["fb1", "fb2", "fb3"].iter().enumerate() {
        let out = fallback.complete(base_req.clone()).await.expect(expected);
        assert_eq!(out.content.as_deref(), Some(*expected));
        assert_eq!(fallback.is_circuit_open(0), idx >= 1);
    }
    assert_eq!(p_bad.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *p_good.seen_models.lock().expect("lock"),
        vec!["gpt-4o-mini", "gpt-4o-mini", "gpt-4o-mini"]
    );

    let p_auth = Arc::new(ScriptedStreamProvider::new(
        "auth-fail",
        vec![api_err(401, "bad api key")],
    ));
    let p_unused = Arc::new(ScriptedStreamProvider::new("unused", vec![]));
    let no_failover = FallbackProvider::new(vec![
        FallbackEntry {
            provider: p_auth,
            model_override: None,
        },
        FallbackEntry {
            provider: Arc::clone(&p_unused) as Arc<dyn LlmProvider>,
            model_override: None,
        },
    ]);
    let err = no_failover
        .complete(base_req)
        .await
        .expect_err("401 must not fail over");
    assert!(matches!(err, ProviderError::Api { status: 401, .. }));
    assert_eq!(p_unused.calls.load(Ordering::SeqCst), 0);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
struct Verdict {
    ok: bool,
}

fn single_text_provider(name: &'static str, text: &str) -> Arc<ScriptedStreamProvider> {
    Arc::new(ScriptedStreamProvider::new(
        name,
        vec![StreamAction::Succeed(
            vec![text.to_owned()],
            LlmResponse {
                content: Some(text.to_owned()),
                ..LlmResponse::default()
            },
        )],
    ))
}

#[tokio::test]
async fn model_router_dispatches_summarizer_calm_and_structured_retry_roles() {
    let primary = single_text_provider("frontier", "not valid json");
    let summarizer = single_text_provider("cheap-sum", "short summary");
    let calm_llm = single_text_provider(
        "fast-calm",
        &json!({ "decision": "answer_stream", "answer": "Routed via Calm role" }).to_string(),
    );
    let retry_llm = single_text_provider("schema-fixer", "{\"ok\":true}");

    let router = Arc::new(
        ModelRouter::new(ModelRoute::new(
            Arc::clone(&primary) as Arc<dyn LlmProvider>,
            "frontier-1",
        ))
        .with_role(
            ModelRole::Summarizer,
            ModelRoute::new(Arc::clone(&summarizer) as Arc<dyn LlmProvider>, "mini-sum"),
        )
        .with_role(
            ModelRole::Calm,
            ModelRoute::new(Arc::clone(&calm_llm) as Arc<dyn LlmProvider>, "mini-calm"),
        )
        .with_role(
            ModelRole::StructuredRetry,
            ModelRoute::new(Arc::clone(&retry_llm) as Arc<dyn LlmProvider>, "json-fixer"),
        ),
    );

    let bridge =
        CalmBridge::new(Arc::clone(&primary), "frontier-1").with_model_router(Arc::clone(&router));
    let _ = bridge
        .route(&OmniEvent::from_text("hello there"), false, None)
        .await
        .expect("calm route");
    assert_eq!(
        *calm_llm.seen_models.lock().expect("lock"),
        vec!["mini-calm"]
    );

    let runner = DurableAgentRunner::new(
        AgentConfig::new("router-agent", "frontier-1").with_streaming(false),
        Arc::clone(&primary),
        ToolRegistry::new(),
        MemoryDurableHost::new(SystemClock),
    )
    .with_model_router(Arc::clone(&router));
    let peer = ChannelPeer::web("chat-1", "u-1");
    let key = OmniKey::per_channel(&peer);
    let out = runner
        .run_structured::<Verdict>(
            "run-router-structured",
            &key,
            peer,
            "return verdict",
            StructuredOutputSpec::for_type::<Verdict>("Verdict").with_max_retries(1),
            None,
        )
        .await
        .expect("structured completes via retry role");
    let StructuredTurnOutcome::Completed(agent_out) = out else {
        panic!("expected Completed, got {out:?}");
    };
    assert!(agent_out.value.ok);
    assert_eq!(agent_out.attempts, 2);
    assert_eq!(
        *primary.seen_models.lock().expect("lock"),
        vec!["frontier-1"]
    );
    assert_eq!(
        *retry_llm.seen_models.lock().expect("lock"),
        vec!["json-fixer"]
    );

    let sum_resp = router
        .complete_role(
            ModelRole::Summarizer,
            simple_request("ignored", "compress", PromptCachePolicy::Disabled),
        )
        .await
        .expect("summary role");
    assert_eq!(sum_resp.content.as_deref(), Some("short summary"));
    assert_eq!(
        *summarizer.seen_models.lock().expect("lock"),
        vec!["mini-sum"]
    );
    let _ = MemoryPolicy::default();
}

struct MockChannelFetcher {
    fetches: AtomicUsize,
}

impl ChannelFileFetcher for MockChannelFetcher {
    fn fetch<'a>(
        &'a self,
        _channel: &'a ChannelId,
        file_id: &'a str,
        _max_bytes: usize,
    ) -> MediaFuture<'a, Result<FetchedMedia, MediaError>> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let payload = format!("PDF-BYTES:{file_id}").into_bytes();
        Box::pin(async move { Ok((payload, Some(String::from("application/pdf")))) })
    }
}

fn ok_json_response(body: &Value) -> MockHttpResponse {
    MockHttpResponse {
        status_line: String::from("HTTP/1.1 200 OK"),
        headers: vec![(
            String::from("content-type"),
            String::from("application/json"),
        )],
        body: body.to_string(),
        delay: Duration::ZERO,
    }
}

fn sample_multimodal_attachments() -> Vec<OmniAttachment> {
    vec![
        OmniAttachment {
            kind: OmniAttachmentKind::Photo,
            source: OmniMediaSource::Bytes {
                data: b"\x89PNG\r\nfake-png-bytes".to_vec(),
                mime_type: Some(String::from("image/png")),
                filename: String::from("receipt.png"),
                cache_key: None,
            },
            caption: None,
        },
        OmniAttachment {
            kind: OmniAttachmentKind::Document,
            source: OmniMediaSource::ChannelFileId {
                channel: ChannelId::SLACK,
                file_id: String::from("F_SLACK_DOC_1"),
            },
            caption: None,
        },
    ]
}

#[tokio::test]
async fn multimodal_anthropic_blob_store_channel_fetcher_and_reasoning_signature() {
    let blob_store = Arc::new(MemoryBlobStore::new());
    let fetcher = Arc::new(MockChannelFetcher {
        fetches: AtomicUsize::new(0),
    });
    let resolver = Arc::new(
        MediaResolver::new()
            .with_blob_store(Arc::clone(&blob_store) as Arc<dyn BlobStore>)
            .with_channel_fetcher(
                ChannelId::SLACK,
                Arc::clone(&fetcher) as Arc<dyn ChannelFileFetcher>,
            ),
    );
    let anthropic_resp = json!({
        "id": "msg_mm",
        "content": [
            { "type": "thinking", "thinking": "Step 1: inspect photo", "signature": "sig_opaque_99" },
            { "type": "text", "text": "Photo + PDF analyzed." }
        ],
        "stop_reason": "end_turn",
        "usage": { "input_tokens": 100, "cache_read_input_tokens": 60, "output_tokens": 40 }
    });
    let (base, _, bodies) = spawn_http_script(vec![ok_json_response(&anthropic_resp)]).await;
    let anth = Arc::new(
        AnthropicProvider::new("ant-key")
            .with_base_url(&base)
            .with_resilience(HttpResilienceConfig::no_retries()),
    );
    let runner = DurableAgentRunner::new(
        AgentConfig::new("vision-agent", "claude-sonnet-4-5")
            .with_system_prompt("Inspect attachments.")
            .with_streaming(false)
            .with_cache_policy(PromptCachePolicy::Auto)
            .with_reasoning_budget_tokens(2048),
        anth,
        ToolRegistry::new(),
        MemoryDurableHost::new(SystemClock),
    )
    .with_media_resolver(resolver);

    let peer = ChannelPeer::slack(None, "U1", "C1");
    let key = OmniKey::per_channel(&peer);
    let outcome = runner
        .start_or_resume_with_media(
            "run-mm-1",
            &key,
            peer,
            Some(String::from("Review these")),
            &sample_multimodal_attachments(),
            None,
        )
        .await
        .expect("multimodal run succeeds");
    let AgentTurnOutcome::Completed { answer, usage, .. } = outcome else {
        panic!("expected Completed, got {outcome:?}");
    };
    assert_eq!(answer, "Photo + PDF analyzed.");
    assert_eq!(usage.cached_input_tokens, 60);
    assert_eq!(fetcher.fetches.load(Ordering::SeqCst), 1);

    let saved = runner
        .inspect_run("run-mm-1")
        .await
        .expect("inspect")
        .expect("present");
    let ChatMessage::User { parts } = &saved.memory.messages[0] else {
        panic!("expected User message");
    };
    assert!(matches!(
        &parts[1],
        ContentPart::Media {
            media: MediaRef::BlobRef {
                kind: MediaKind::Image,
                ..
            }
        }
    ));
    assert!(matches!(
        &parts[2],
        ContentPart::Media {
            media: MediaRef::ChannelFile { file_id, .. }
        } if file_id == "F_SLACK_DOC_1"
    ));
    let ChatMessage::Assistant { reasoning, .. } = &saved.memory.messages[1] else {
        panic!("expected Assistant message");
    };
    assert_eq!(
        reasoning,
        &vec![ContentPart::reasoning(
            "Step 1: inspect photo",
            Some(String::from("sig_opaque_99")),
        )]
    );

    let sent_bodies = bodies.lock().expect("lock");
    for needle in [
        "\"type\":\"image\"",
        "\"type\":\"document\"",
        "\"cache_control\":{\"type\":\"ephemeral\"}",
        "\"budget_tokens\":2048",
    ] {
        assert!(sent_bodies[0].contains(needle), "missing {needle}");
    }
}

#[tokio::test]
async fn multimodal_gemini_wire_encoding_and_reasoning_budget_violation() {
    let gemini_resp = json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [
                    { "thought": true, "text": "Gemini thought", "thoughtSignature": "gem_sig_7" },
                    { "text": "Gemini saw image." }
                ]
            },
            "finishReason": "STOP"
        }],
        "usageMetadata": {
            "promptTokenCount": 90,
            "cachedContentTokenCount": 30,
            "candidatesTokenCount": 20,
            "thoughtsTokenCount": 50
        }
    });
    let (base, _, bodies) = spawn_http_script(vec![ok_json_response(&gemini_resp)]).await;
    let gem = Arc::new(
        GeminiProvider::new("gem-key")
            .with_base_url(&base)
            .with_resilience(HttpResilienceConfig::no_retries()),
    );
    let gem_budget = AgentBudget {
        max_reasoning_tokens: 10,
        ..AgentBudget::default()
    };
    let gem_runner = DurableAgentRunner::new(
        AgentConfig::new("gem-agent", "gemini-2.5-pro")
            .with_streaming(false)
            .with_budget(gem_budget)
            .with_reasoning_budget_tokens(1024),
        gem,
        ToolRegistry::new(),
        MemoryDurableHost::new(SystemClock),
    )
    .with_media_resolver(Arc::new(MediaResolver::new()));
    let peer = ChannelPeer::web("w1", "u2");
    let key = OmniKey::per_channel(&peer);
    let gem_out = gem_runner
        .start_or_resume_parts(
            "run-gem-budget",
            &key,
            peer,
            vec![
                ContentPart::text("analyze"),
                ContentPart::media(MediaRef::inline_bytes(
                    MediaKind::Image,
                    "image/png",
                    b"png",
                )),
            ],
            None,
        )
        .await
        .expect("gemini run returns budget violation");
    assert!(matches!(
        gem_out,
        AgentTurnOutcome::BudgetExceeded {
            violation: BudgetViolation::MaxReasoningTokensExceeded {
                used: 50,
                limit: 10
            },
            ..
        }
    ));
    let sent_bodies = bodies.lock().expect("lock");
    assert!(sent_bodies[0].contains("\"inlineData\""));
    assert!(sent_bodies[0].contains("\"thinkingBudget\":1024"));
}

#[derive(Deserialize, JsonSchema)]
struct LookupArgs {
    id: String,
}

struct AppDeps {
    prefix: String,
}

/// Stateless typed tool via `#[relega_tool]`.
#[relega_tool(name = "macro_echo", idempotent = true)]
async fn macro_echo(args: LookupArgs) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::text(format!("echo:{}", args.id)))
}

/// Stateful typed tool via `#[relega_tool(state = AppDeps)]`.
#[relega_tool(name = "stateful_lookup", state = AppDeps, idempotent = true)]
async fn stateful_lookup(
    deps: &AppDeps,
    ctx: &ToolContext,
    args: LookupArgs,
) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::text(format!(
        "{}:{}:{}",
        deps.prefix, ctx.run_id, args.id
    )))
}

/// HITL-protected typed tool via `#[relega_tool]` requiring `Grant<ToolApproved>`.
#[relega_tool(name = "macro_refund", idempotent = false, approval = "self_user")]
async fn macro_refund(
    args: LookupArgs,
    grant: Grant<ToolApproved>,
) -> Result<ToolOutput, ToolError> {
    let approver = grant.get().audit().approved_by.clone();
    Ok(ToolOutput::text(format!(
        "refunded:{} by {approver}",
        args.id
    )))
}

#[test]
fn typed_macro_and_register_typed_tools_build_json_schemas() {
    let deps = Arc::new(AppDeps {
        prefix: String::from("DB"),
    });
    let typed_tools = ToolRegistry::new()
        .register(MacroEchoTool::new())
        .register(StatefulLookupTool::new(deps))
        .register(MacroRefundTool::new())
        .register_typed::<LookupArgs, _, _>(
            "reg_typed",
            "Typed closure tool",
            true,
            |_ctx, args| async move { Ok(ToolOutput::text(format!("typed:{}", args.id))) },
        )
        .register_typed_hitl::<LookupArgs, _, _>(
            "reg_typed_hitl",
            "Typed HITL closure tool",
            ToolApprovalPolicy::require_self(),
            |_ctx, args, grant| async move {
                Ok(ToolOutput::text(format!(
                    "hitl:{}:{}",
                    args.id,
                    grant.get().audit().approved_by
                )))
            },
        );
    assert_eq!(typed_tools.len(), 5);
    assert!(
        typed_tools
            .get("macro_refund")
            .expect("refund")
            .schema()
            .parameters["properties"]["id"]
            .is_object()
    );
}

fn build_parallel_test_tools(peak: &Arc<AtomicUsize>) -> ToolRegistry {
    let active = Arc::new(AtomicUsize::new(0));
    let active_fast = Arc::clone(&active);
    let peak_fast = Arc::clone(peak);
    let active_mut = Arc::clone(&active);

    ToolRegistry::new()
        .register_fn(
            ToolSchema::read_only("read_fast", "Fast read", json!({})),
            move |_ctx, args| {
                let active = Arc::clone(&active_fast);
                let peak = Arc::clone(&peak_fast);
                async move {
                    let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(cur, Ordering::SeqCst);
                    sleep(Duration::from_millis(50)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    let tag = args["tag"].as_str().unwrap_or("");
                    Ok(ToolOutput::text(format!("read_fast:{tag}")))
                }
            },
        )
        .register_fn(
            ToolSchema::read_only("read_err", "Failing read", json!({})),
            |_ctx, _args| async move { Err(ToolError::definite("boom isolated")) },
        )
        .register_fn(
            ToolSchema::read_only("read_timeout", "Slow read", json!({})),
            |_ctx, _args| async move {
                sleep(Duration::from_millis(250)).await;
                Ok(ToolOutput::text("never"))
            },
        )
        .register_fn(
            ToolSchema::read_only("mutate_barrier", "Mutating barrier", json!({})).non_idempotent(),
            move |_ctx, _args| {
                let active_mut = Arc::clone(&active_mut);
                async move {
                    assert_eq!(
                        active_mut.load(Ordering::SeqCst),
                        0,
                        "barrier must not start while parallel reads are active"
                    );
                    Ok(ToolOutput::text("mutated"))
                }
            },
        )
        .register(MacroEchoTool::new())
}

#[tokio::test]
async fn barrier_batched_parallel_tool_execution_preserves_order_and_isolates_errors() {
    let peak = Arc::new(AtomicUsize::new(0));
    let tools = build_parallel_test_tools(&peak);
    let tc = |id: &str, name: &str, arguments: Value| ToolCall {
        id: id.to_owned(),
        name: name.to_owned(),
        arguments,
    };
    let llm = Arc::new(ScriptedStreamProvider::new(
        "parallel-mock",
        vec![
            StreamAction::Succeed(
                vec![],
                LlmResponse {
                    tool_calls: vec![
                        tc("c0", "read_fast", json!({ "tag": "0" })),
                        tc("c1", "read_fast", json!({ "tag": "1" })),
                        tc("c2", "read_err", json!({})),
                        tc("c3", "read_timeout", json!({})),
                        tc("c4", "mutate_barrier", json!({})),
                        tc("c5", "macro_echo", json!({ "id": "after-barrier" })),
                    ],
                    ..LlmResponse::default()
                },
            ),
            StreamAction::Succeed(
                vec![String::from("all done")],
                LlmResponse {
                    content: Some(String::from("all done")),
                    ..LlmResponse::default()
                },
            ),
        ],
    ));

    let runner = DurableAgentRunner::new(
        AgentConfig::new("par-agent", "mock")
            .with_streaming(false)
            .with_max_parallel_tools(2)
            .with_tool_timeout_ms(120),
        llm,
        tools,
        MemoryDurableHost::new(SystemClock),
    );
    let peer = ChannelPeer::web("room", "alice");
    let key = OmniKey::per_channel(&peer);
    let t0 = Instant::now();
    let outcome = runner
        .start_or_resume("run-par-1", &key, peer, "run batch", None)
        .await
        .expect("parallel batch completes");
    let elapsed = t0.elapsed();

    assert!(
        matches!(outcome, AgentTurnOutcome::Completed { ref answer, .. } if answer == "all done")
    );
    assert_eq!(peak.load(Ordering::SeqCst), 2, "expected concurrency cap 2");
    assert!(
        elapsed < Duration::from_millis(600),
        "unexpectedly slow: {elapsed:?}"
    );

    let saved = runner
        .inspect_run("run-par-1")
        .await
        .expect("inspect")
        .expect("present");
    let tool_msgs: Vec<(&str, &str, bool)> = saved
        .memory
        .messages
        .iter()
        .filter_map(|m| match m {
            ChatMessage::Tool {
                call_id,
                content,
                is_error,
                ..
            } => Some((call_id.as_str(), content.as_str(), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(tool_msgs.len(), 6);
    assert_eq!(tool_msgs[0], ("c0", "read_fast:0", false));
    assert_eq!(tool_msgs[1], ("c1", "read_fast:1", false));
    assert_eq!(tool_msgs[2], ("c2", "boom isolated", true));
    assert_eq!(tool_msgs[3].0, "c3");
    assert!(tool_msgs[3].1.contains("timed out"));
    assert!(tool_msgs[3].2);
    assert_eq!(tool_msgs[4], ("c4", "mutated", false));
    assert_eq!(tool_msgs[5], ("c5", "echo:after-barrier", false));
}
