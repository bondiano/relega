---
title: "OpenTelemetry и семантика gen_ai.*"
description: "Изолированный OTLP HTTP/protobuf экспортёр, сквозная передача W3C traceparent через акторы, outbox, кластер и MCP, и приватные по умолчанию спаны gen_ai.*."
---

[`relega-otel`](https://github.com/bondiano/relega/blob/main/crates/otel/README.md) добавляет трассировку и метрики OpenTelemetry, оставаясь **полностью изолированным** от `relega-core`, `relega-tokio` и минимальных сборок (изоляция проверяется автоматически командой `cargo relega graph`).

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["otel"] }
tracing-subscriber = "0.3"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## Настройка OTLP HTTP/Protobuf

`init_otel_layer` поднимает `SdkTracerProvider` и `SdkMeterProvider` поверх `opentelemetry-otlp` (`http-proto` + `reqwest` с `native-tls`, без транспорта `tonic`):

```rust
use relega::otel::{OtelConfig, init_otel_layer};
use tracing_subscriber::prelude::*;

#[tokio::main]
async fn main() -> Result<(), relega::otel::OtelError> {
    let cfg = OtelConfig::new("support-agent")
        .with_endpoint("http://127.0.0.1:4318")
        .with_sample_ratio(1.0);
    // По умолчанию capture_prompt_content = false.

    let (otel_layer, otel_guard) = init_otel_layer(&cfg)?;
    tracing_subscriber::registry().with(otel_layer).init();

    // При корректной остановке сбрасываем буфер спанов и метрик:
    otel_guard.shutdown();
    Ok(())
}
```

## Сквозная передача W3C `traceparent`

Минимальные сборки не несут зависимостей OpenTelemetry: `relega-core::scope::TurnScope` хранит только строковый слот `traceparent`, а `relega-otel` связывает его между всеми слоями через `TraceCarrier` и `TracedEnvelope<T>`:

- **HTTP / вебхуки / Axum:** извлекайте `traceparent`/`tracestate` через `TraceCarrier::from_headers(&headers)` и прикрепляйте к `TurnScope` через `carrier.attach_to_turn_scope(&scope)`.
- **Очереди и outbox `DurableHost`:** оборачивайте полезную нагрузку в `TracedEnvelope::from_turn_scope(&scope, payload)` и восстанавливайте контекст на стороне воркера через `env.restore_into_scope(&scope)`.
- **Кластерные RPC и MCP-вызовы:** передавайте заголовки наружу через `carrier.inject_headers(&mut headers)`, чтобы ход актора, передача владения Paxos, запрос к LLM и вызов внешнего MCP-сервера собирались в одну трассу.
- **Связка с `relega-observer`:** экраны Flight Recorder и Live Tap показывают `trace_id` и копируют его в буфер обмена по OSC 52 для мгновенного перехода в любой OTLP-просмотрщик трасс.

## Семантические соглашения `gen_ai.*`

`relega-otel` формирует спаны по стандарту OpenTelemetry `gen_ai.*`:

| Хелпер | Спан / операция | Записываемые атрибуты |
| --- | --- | --- |
| `invoke_agent_span` | `invoke_agent` | `gen_ai.operation.name`, метаданные запуска и актора |
| `chat_span` | `chat` | `gen_ai.provider.name`, `gen_ai.request.model`, опциональный текст промпта |
| `record_chat_usage` | Запись расхода на спане `chat` | `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, `gen_ai.relega.cost_microdollars`, `gen_ai.relega.latency_ms` |
| `execute_tool_span` | `execute_tool` | `gen_ai.tool.name`, `gen_ai.tool.call.id`, задержка |

### Приватность по умолчанию

Флаг `OtelConfig.capture_prompt_content` выключен (`false`). Тексты промптов, ответов модели и аргументы инструментов (`gen_ai.input.messages`, `gen_ai.output.messages`) не попадают во внешние коллекторы трасс без явного вызова `.capture_prompt_content(true)`.

Тесты передачи контекста и защиты промптов смотрите в [`crates/otel/tests/otel_genai_traceparent.rs`](https://github.com/bondiano/relega/blob/main/crates/otel/tests/otel_genai_traceparent.rs).
