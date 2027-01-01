---
title: "OpenTelemetry & gen_ai.* Observability"
description: "Isolated OTLP HTTP/protobuf exporter, end-to-end W3C traceparent propagation across actors, outboxes, clusters, and MCP, and privacy-first gen_ai.* semantic spans."
---

[`relega-otel`](https://github.com/bondiano/relega/blob/main/crates/otel/README.md) brings OpenTelemetry tracing and metrics to Relega while staying **completely isolated** from `relega-core`, `relega-tokio`, and minimal builds (verified automatically by `cargo relega graph`).

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["otel"] }
tracing-subscriber = "0.3"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## OTLP HTTP/Protobuf setup

`init_otel_layer` configures `SdkTracerProvider` and `SdkMeterProvider` over `opentelemetry-otlp` (`http-proto` + workspace `reqwest` with `native-tls`, without a `tonic` transport):

```rust
use relega::otel::{OtelConfig, init_otel_layer};
use tracing_subscriber::prelude::*;

#[tokio::main]
async fn main() -> Result<(), relega::otel::OtelError> {
    let cfg = OtelConfig::new("support-agent")
        .with_endpoint("http://127.0.0.1:4318")
        .with_sample_ratio(1.0);
    // Privacy default: capture_prompt_content is `false`.

    let (otel_layer, otel_guard) = init_otel_layer(&cfg)?;
    tracing_subscriber::registry().with(otel_layer).init();

    // On graceful shutdown, flush pending spans and metrics:
    otel_guard.shutdown();
    Ok(())
}
```

## End-to-end W3C `traceparent` propagation

Minimal builds pay zero OpenTelemetry cost: `relega-core::scope::TurnScope` stores only a zero-dependency `traceparent` slot, and `relega-otel` bridges it across every runtime boundary via `TraceCarrier` and `TracedEnvelope<T>`:

- **Ingress HTTP / Webhooks / Axum:** extract `traceparent`/`tracestate` headers with `TraceCarrier::from_headers(&headers)` and attach them to `TurnScope` via `carrier.attach_to_turn_scope(&scope)`.
- **DurableHost inbox & outbox:** wrap serialized payloads in `TracedEnvelope::from_turn_scope(&scope, payload)` and restore context on worker/outbox replay with `env.restore_into_scope(&scope)`.
- **Cluster RPCs & MCP calls:** inject outgoing headers with `carrier.inject_headers(&mut headers)` so distributed actor turns, Paxos handoffs, LLM calls, and remote MCP server invocations appear in one unified trace.
- **`relega-observer` correlation:** Flight Recorder and Live Tap display `trace_id` and support OSC 52 clipboard copy so operators can jump straight from a stalled actor turn to any OTLP trace viewer.

## `gen_ai.*` semantic conventions

`relega-otel` emits spans following the OpenTelemetry `gen_ai.*` semantic conventions:

| Helper | Span / Operation | Recorded attributes |
| --- | --- | --- |
| `invoke_agent_span` | `invoke_agent` | `gen_ai.operation.name`, agent run & actor metadata |
| `chat_span` | `chat` | `gen_ai.provider.name`, `gen_ai.request.model`, optional prompt text |
| `record_chat_usage` | Usage update on `chat` span | `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, `gen_ai.relega.cost_microdollars`, `gen_ai.relega.latency_ms` |
| `execute_tool_span` | `execute_tool` | `gen_ai.tool.name`, `gen_ai.tool.call.id`, latency |

### Privacy-first defaults

`OtelConfig.capture_prompt_content` defaults to **`false`**. User prompts, model completions, and tool arguments (`gen_ai.input.messages`, `gen_ai.output.messages`) are never exported to external trace collectors unless explicitly opted into via `.capture_prompt_content(true)`.

See [`crates/otel/tests/otel_genai_traceparent.rs`](https://github.com/bondiano/relega/blob/main/crates/otel/tests/otel_genai_traceparent.rs) for verified trace propagation and redaction tests.
