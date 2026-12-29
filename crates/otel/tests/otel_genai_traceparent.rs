//! End-to-end verification of `relega-otel`:
//! - W3C `traceparent` propagation through `TurnScope` and `TracedEnvelope` (`DurableHost`/`ClusterNode`)
//! - `gen_ai.*` semantic-convention spans (`invoke_agent`, `chat`, `execute_tool`)
//! - Privacy-first default: prompt/completion/tool-arg text is OMITTED when
//!   `capture_prompt_content = false` and INCLUDED only when explicitly opted in.

use std::collections::BTreeMap;

use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use pretty_assertions::assert_eq;
use relega_core::scope::TurnScope;
use relega_otel::{
    OtelConfig, TraceCarrier, TracedEnvelope, attrs, chat_span, execute_tool_span,
    invoke_agent_span, layer_from_provider, record_chat_usage,
};
use tracing::subscriber::with_default;
use tracing_subscriber::layer::SubscriberExt as _;

#[test]
fn w3c_traceparent_roundtrips_through_turn_scope_headers_and_durable_envelope() {
    let incoming = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let carrier = TraceCarrier::parse(incoming, Some(String::from("vendor=relega")))
        .expect("valid traceparent");
    assert_eq!(carrier.trace_id(), "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(carrier.span_id(), "00f067aa0ba902b7");

    // 1. Attach to TurnScope (zero OTel dependency inside relega-core!)
    let scope = TurnScope::new();
    carrier.attach_to_turn_scope(&scope);
    assert_eq!(
        scope.trace_id().as_deref(),
        Some("4bf92f3577b34da6a3ce929d0e0e4736")
    );

    // 2. Serialize across DurableHost / ClusterNode boundary via TracedEnvelope
    let env = TracedEnvelope::from_turn_scope(&scope, String::from("payload-bytes"));
    let wire = serde_json::to_vec(&env).expect("serialize envelope");
    let decoded: TracedEnvelope<String> = serde_json::from_slice(&wire).expect("decode envelope");
    let worker_scope = TurnScope::new();
    decoded.restore_into_scope(&worker_scope);
    assert_eq!(
        worker_scope.trace_id().as_deref(),
        Some("4bf92f3577b34da6a3ce929d0e0e4736")
    );

    // 3. Inject/extract across HTTP/MCP headers
    let mut headers = BTreeMap::new();
    carrier.inject_headers(&mut headers);
    let extracted = TraceCarrier::from_headers(&headers).expect("extract headers");
    assert_eq!(extracted, carrier);

    // 4. Reject malformed traceparent
    assert!(TraceCarrier::parse("not-a-traceparent", None).is_err());
    let generated = TraceCarrier::generate();
    assert_eq!(generated.trace_id().len(), 32);
}

#[test]
fn genai_spans_propagate_trace_id_and_omit_prompts_by_default() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let layer = layer_from_provider(&provider, "relega-test");
    let subscriber = tracing_subscriber::registry().with(layer);

    let parent = TraceCarrier::parse(
        "00-abcdef0123456789abcdef0123456789-1122334455667788-01",
        None,
    )
    .expect("parent");
    let default_cfg = OtelConfig::new("relega-test");
    assert!(!default_cfg.capture_prompt_content);

    let opt_in_cfg = OtelConfig::new("relega-test").capture_prompt_content(true);

    with_default(subscriber, || {
        let root = invoke_agent_span(
            "billing",
            "run-7",
            "gpt-4o-mini",
            "acc:alice",
            Some(&parent),
        );
        let _root_guard = root.enter();

        // Default config: prompt & answer MUST NOT be recorded!
        let chat = chat_span(
            "openai_compat",
            "gpt-4o-mini",
            "llm:0",
            Some("SECRET USER PROMPT"),
            &default_cfg,
        );
        {
            let _g = chat.enter();
            record_chat_usage(
                &chat,
                150,
                42,
                85,
                210,
                Some("SECRET ASSISTANT ANSWER"),
                &default_cfg,
            );
        }

        // Opt-in config: tool args recorded explicitly when requested!
        let tool = execute_tool_span(
            "refund_payment",
            "tool:0:0:refund_payment",
            Some("billing-mcp"),
            true,
            Some("{\"amount\":2500}"),
            &opt_in_cfg,
        );
        let _tg = tool.enter();
    });

    let _ = provider.force_flush();
    let spans = exporter.get_finished_spans().expect("exported spans");
    assert_eq!(spans.len(), 3);

    // Every exported span must share the propagated W3C trace_id!
    for s in &spans {
        assert_eq!(
            s.span_context.trace_id().to_string(),
            "abcdef0123456789abcdef0123456789"
        );
    }

    let chat_exported = spans
        .iter()
        .find(|s| s.name == "gen_ai.chat")
        .expect("chat span");
    let chat_attrs: BTreeMap<String, String> = chat_exported
        .attributes
        .iter()
        .map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
        .collect();
    assert_eq!(
        chat_attrs.get(attrs::OPERATION_NAME).map(String::as_str),
        Some("chat")
    );
    assert_eq!(
        chat_attrs
            .get(attrs::USAGE_INPUT_TOKENS)
            .map(String::as_str),
        Some("150")
    );
    assert_eq!(
        chat_attrs
            .get(attrs::RELEGA_COST_MICRODOLLARS)
            .map(String::as_str),
        Some("85")
    );
    // Privacy invariant: prompt & completion omitted by default!
    assert!(!chat_attrs.contains_key(attrs::INPUT_MESSAGES));
    assert!(!chat_attrs.contains_key(attrs::OUTPUT_MESSAGES));

    // Opt-in tool span captured arguments explicitly
    let tool_exported = spans
        .iter()
        .find(|s| s.name == "gen_ai.execute_tool")
        .expect("tool span");
    let tool_attrs: BTreeMap<String, String> = tool_exported
        .attributes
        .iter()
        .map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
        .collect();
    assert_eq!(
        tool_attrs.get(attrs::TOOL_NAME).map(String::as_str),
        Some("refund_payment")
    );
    assert_eq!(
        tool_attrs.get(attrs::INPUT_MESSAGES).map(String::as_str),
        Some("{\"amount\":2500}")
    );
}
