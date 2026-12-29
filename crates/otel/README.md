# `relega-otel`

Isolated OpenTelemetry integration for Relega, kept completely outside `relega-core` and minimal builds (enforced by `cargo relega graph`).

## Capabilities

- **OTLP HTTP/Protobuf Exporter**: configures `SdkTracerProvider` and `SdkMeterProvider` using `opentelemetry-otlp` (`http-proto` + workspace `reqwest` with `native-tls`, zero C/C++ FFI or `tonic` bloat) and attaches a `tracing-opentelemetry` layer.
- **End-to-End W3C `traceparent` Propagation**: [`TraceCarrier`] parses, generates, extracts, and injects W3C `traceparent`/`tracestate` headers across `TurnScope`, `DurableHost` inbox/outbox (`TracedEnvelope<T>`), `ClusterNode` RPCs, `relega-agent` LLM/tool steps, and `relega-mcp` calls.
- **`gen_ai.*` Semantic Conventions**: structured spans for `invoke_agent`, `chat`, and `execute_tool` recording model, provider, token usage, cost microdollars, and latency. Prompt/completion text capture (`gen_ai.input.messages`, `gen_ai.output.messages`) is **disabled by default** (`capture_prompt_content = false`) and requires explicit opt-in.
