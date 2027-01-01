---
title: "Надёжные AI-агенты (ReAct, графы, мультимодальность, песочница и HITL)"
description: "Журналируемый цикл ReAct и мультиагентные графы поверх DurableHost, отказоустойчивые HTTP-клиенты и ModelRouter, мультимодальные ContentPart и thinking-подписи, типизированные параллельные инструменты #[relega_tool], песочницы relega-sandbox, 2-фазные SKILL.md и provenance памяти."
---

[`relega-agent`](https://github.com/bondiano/relega/blob/main/crates/agent/README.md) превращает акторное ядро Relega в отказоустойчивый рантайм для AI-агентов в Telegram, Discord, Slack и Web. Каждый вызов LLM, сжатие истории, запуск инструмента, handoff и ветка графа записываются в [`StepJournal`](https://github.com/bondiano/relega/blob/main/crates/storage/src/execution.rs) под детерминированным `step_id`. После перезапуска агент читает завершённые шаги из журнала. Если ответ провайдера не успел сохраниться, повторный запрос может потребовать дополнительной оплаты.

Подключение через корневой крейт:

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["agent-providers"] }
schemars = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
# Отдельные нативные провайдеры и опциональные песочницы:
# features = ["agent-openai"]    # OpenAI, Ollama и OpenAI-совместимые эндпоинты
# features = ["agent-anthropic"] # Нативный Anthropic Messages API, thinking и prompt caching
# features = ["agent-gemini"]    # Нативный Google Gemini REST/SSE, thinking и prompt caching
# features = ["agent-rig"]       # Адаптер rig-core (20+ LLM-провайдеров)
# features = ["sandbox"]         # relega-sandbox ContainerSandbox (Docker/Podman CLI)
# features = ["sandbox-wasm"]    # + WasmSandbox (wasmtime WASI preview1/preview2, Rust >= 1.98)
```

## Как устроен конвейер

1. **Детерминированный слой первым (`CalmBridge`):** слэш-команды, кнопки, активные диалоги и триггеры `SKILL.md` выполняются за **0 токенов LLM**. Для свободного текста `CalmBridge` возвращает одно из решений `CalmDecision` — `DispatchCommand`, `StartDialog`, `ActivateSkill`, `AnswerStream`, `Clarify` или `RunAgentLoop`.
2. **Устойчивые провайдеры и маршрутизация по ролям:** `HttpResilienceConfig` задаёт таймауты (`connect`, `request`, `stream_idle`), экспоненциальный backoff с jitter и разбор `Retry-After` на `408/429/500/502/503/504/529` во всех клиентах LLM, эмбеддингов и голоса. Поверх `LlmProvider` собираются декораторы `ResilientProvider`, `FallbackProvider` (с circuit breaker) и `ModelRouter` (`Primary`, `Summarizer`, `Calm`, `StructuredRetry`).
3. **Отказоустойчивый цикл ReAct и параллельные read-only инструменты (`DurableAgentRunner`):** работает поверх любого [`DurableHost`](/relega/ru/docs/storage/) (`SqliteDurableHost`, `PostgresDurableHost`, `RedisDurableHost`, `MemoryDurableHost`). Подряд идущие `idempotent && AutoApprove` вызовы исполняются параллельно через ограниченный `JoinSet` (`max_parallel_tools`), а мутирующие, HITL и handoff вызовы служат барьерами порядка. Запись в журнал всегда идёт в исходном порядке индексов.
4. **Подтверждение человеком (`HITL`):** опасные инструменты объявляют `ToolApprovalPolicy::RequireApproval` и получают `!Sync`-доказательство [`Grant<ToolApproved>`](/relega/ru/docs/dependency-injection/) только после авторизованного подтверждения.
5. **Мультимодальность, рассуждения и кэш промптов:** `ChatMessage` хранит `Vec<ContentPart>` (`Text`, ссылочный `Media { media }`, `Reasoning { text, signature }`). Сырые вложения не попадают в `StepJournal` благодаря `BlobStore` и ленивому `MediaResolver`. `AgentBudget` учитывает `cached_input_tokens` и `reasoning_tokens` (`max_reasoning_tokens`).
6. **Песочницы, 2-фазные `SKILL.md` и provenance памяти:** `relega-sandbox` изолирует запуск кода в контейнерах или WASI; `SkillCatalog` передаёт в системный промпт только метаданные из YAML frontmatter и подгружает тело скилла по требованию через `LoadSkillTool`; `MemoryProvenance` исключает `ExternalUntrusted` из RAG по умолчанию и оборачивает явно разрешённые ненадёжные фрагменты в `<untrusted_memory>` с проверкой `PromptInjectionGuardrail`.
7. **Графовая композиция мультиагентов (`relega_agent::graph`):** узлы `Agent`, `RustFn`, `HumanGate`, `Parallel` и `MapReduce` с рёбрами `Sequential`, `Conditional` и кэшируемым `LlmRouter`, включая паузу и возобновление HITL внутри веток `Parallel` и `MapReduce`.

## Типизированные инструменты (`#[relega_tool]`), `register_typed` и параллельный батчинг

Инструменты объявляются прямо из Rust-типов через zero-dep макрос `#[relega_tool]` либо через `ToolRegistry::register_typed` и `register_typed_hitl` (`Args: DeserializeOwned + JsonSchema`):

```rust
use relega::agent::{ToolApproved, ToolContext, ToolError, ToolOutput, ToolRegistry, relega_tool};
use relega::core::router::Grant;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, JsonSchema)]
struct LookupArgs {
    order_id: String,
}

#[relega_tool(
    crate = relega::agent,
    name = "lookup_order",
    description = "Проверить статус заказа по ID",
    idempotent = true,
    approval = "auto"
)]
async fn lookup_order(args: LookupArgs, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(json!({ "order_id": args.order_id, "status": "shipped" })))
}

#[derive(Deserialize, JsonSchema)]
struct RefundArgs {
    order_id: String,
    amount_cents: u64,
}

#[relega_tool(
    crate = relega::agent,
    name = "refund_order",
    description = "Оформить возврат клиенту",
    idempotent = false,
    approval = "self_user",
    allow_edit_args = true
)]
async fn refund_order(
    args: RefundArgs,
    _ctx: &ToolContext,
    _grant: Grant<ToolApproved>,
) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(json!({ "refunded": args.order_id, "amount_cents": args.amount_cents })))
}

fn order_tools() -> ToolRegistry {
    ToolRegistry::new()
        .register(LookupOrderTool::new())
        .register(RefundOrderTool::new())
}
```

Для инструментов с общими зависимостями используйте `#[relega_tool(state = MyDeps, ...)]` (передаётся `Arc<MyDeps>`). Сочетание `approval = "auto"` и параметра `Grant<ToolApproved>` отклоняется на этапе компиляции.

Когда модель запрашивает несколько инструментов за один ход, `DurableAgentRunner` разбивает список на барьерные батчи: подряд идущие read-only вызовы (`idempotent && AutoApprove`) запускаются параллельно через `JoinSet` с ограничением `max_parallel_tools` (по умолчанию `8`), индивидуальным `tool_timeout_ms` и изоляцией ошибок (`ChatMessage::Tool { is_error: true }`), после чего результаты фиксируются в `StepJournal` и `AgentMemory` строго в исходном порядке `idx`.

### Сквозная работа HITL-подтверждения

- **Проверка прав в момент клика:** `ApprovalTarget` поддерживает режимы `SelfUser`, `ChannelPeer`, `LinkedAccount` и `RoleGroup`. Чужие нажатия отклоняются до изменения состояния.
- **Карточка `OmniScreen` с защитой `@rev`:** приостановленный запуск показывает кнопки `[Approve]`, `[Edit Args]` и `[Reject]` в Telegram, Discord Components V2, Slack Block Kit и Web.
- **Редактирование аргументов с проверкой JSON Schema:** кнопка **Edit Args** открывает нативную форму `OmniForm` (Discord Modal V2, модальное окно Slack `views.open` или пошаговую форму Telegram), повторно валидирует изменённый JSON по схеме инструмента, сохраняет аудит-дифф `compute_args_diff` и продолжает запуск с проверенными данными.
- **Отказоустойчивые таймауты:** атомарный `ScheduleOp` автоматически отклоняет просроченное ожидание и обновляет карточку даже после перезапуска сервера.
- **Безопасная остановка при сбое (`Unknown`):** если процесс упал во время вызова инструмента с `idempotent = false`, шаг переходит в `StepStatus::Unknown` до ручной сверки через `relega-inspect` / `relega-observer`, без тихого повторного запуска.

## Устойчивость HTTP, `FallbackProvider` и `ModelRouter`

Все HTTP-клиенты в `relega-agent` и `relega-voice` принимают `HttpResilienceConfig` (`connect_timeout`, `request_timeout`, `stream_idle_timeout`, экспоненциальный backoff с jitter и уважение заголовка `Retry-After` на `408`, `429`, `500`, `502`, `503`, `504`, `529`):

- **`ResilientProvider`:** оборачивает любой `LlmProvider` политикой повторов. В потоковом режиме (`stream_complete_to`) повторы разрешены строго **до первого отданного токена**; обрыв после старта стрима возвращает `ProviderError::StreamInterrupted`, чтобы текст у пользователя не дублировался.
- **`FallbackProvider`:** упорядоченная цепочка провайдеров с `CircuitBreakerConfig` (closed -> open -> half-open). Переключает на следующий провайдер при `429`, `5xx`, таймауте и сетевых сбоях, но сразу возвращает ошибки клиента и авторизации (`400`, `401`, `403`).
- **`ModelRouter`:** выбирает провайдер и модель по роли `ModelRole` (`Primary`, `Summarizer`, `Calm`, `StructuredRetry`), позволяя выносить сжатие контекста и маршрутизацию на быстрые дешёвые модели.

## Мультимодальный `ChatMessage`, Thinking и Prompt Caching

`ChatMessage::User` хранит `parts: Vec<ContentPart>`. В `ChatMessage::Assistant` текст `content: Option<String>` и рассуждения `reasoning: Vec<ContentPart>` хранятся отдельно.

- `ContentPart::Text { text }`
- `ContentPart::Media { media }` в ссылочной модели: `Url`, `BlobRef { kind, blob }`, `ChannelFile { kind, channel, file_id, mime_type }` и ограниченный `InlineBase64` (лимит по умолчанию `256 KiB`).
- `ContentPart::Reasoning { text, signature }` с сохранением непрозрачной подписи рассуждений в многоходовых циклах Anthropic и Gemini.

Чтобы токены ботов и сырые бинарные файлы не попадали в `StepJournal`, вложения `OmniAttachment` передаются через `start_or_resume_parts` или `start_or_resume_with_media` как ссылки `MediaRef::ChannelFile` или `BlobRef`, а `MediaResolver` скачивает байты (с лимитом `max_attachment_bytes`, по умолчанию `20 MiB`) и кэширует их в `BlobStore` (`MemoryBlobStore` или `KvBlobStore<S>` с проверкой SHA-256) только при фактическом вызове LLM.

Кэширование промптов настраивается единообразно через `PromptCachePolicy` для OpenAI, Anthropic и Gemini, а расход токенов учитывает `TokenUsage::{cached_input_tokens, reasoning_tokens}` и лимит `AgentBudget::max_reasoning_tokens`.

## Песочница `relega-sandbox`, 2-фазные `SKILL.md` и provenance памяти

- **`relega-sandbox`:** единый трейт `SandboxBackend` с двумя бэкендами: `ContainerSandbox` (Docker/Podman CLI с `--network=none`, `--read-only`, лимитами CPU/RAM/PID/timeout, явными RO/RW маунтами и принудительной очисткой контейнера при таймауте) и `WasmSandbox` (`wasmtime` WASI preview1/preview2 с лимитами fuel/памяти и виртуальными RO-каталогами). `SandboxAgentTool` автоматически требует HITL `Grant<ToolApproved>` и ставит `idempotent = false` при включении сети или RW-маунтов.
- **2-фазная загрузка `SKILL.md` (`SkillCatalog` + `LoadSkillTool`):** сканирует каталоги скиллов, добавляет в системный промпт только компактный каталог из YAML frontmatter и подгружает текст и файлы скилла по запросу через read-only инструмент `load_skill` (с защитой от обхода путей и без расширения прав реестра инструментов) либо через 0-токенный триггер `CalmBridge::with_skills`.
- **`MemoryProvenance` против отравления памяти:** `MemoryEntry` хранит источник `MemoryProvenance::{System, Owner, User, ToolOutput, ExternalUntrusted}` в SQLite и PostgreSQL (`SqliteMemoryStore`, `PostgresMemoryStore`) с SQL-фильтрацией до RRF. По умолчанию `ExternalUntrusted` исключён из RAG; при явном `allow_untrusted = true` фрагменты оборачиваются в `<untrusted_memory source="...">...</untrusted_memory>` и прогоняются через `PromptInjectionGuardrail`.

## Графовая композиция мультиагентов (`relega_agent::graph`)

Модуль `relega_agent::graph` собирает отказоустойчивые пайплайны поверх `DurableHost`, `StepJournal` и `Awakeable` через `GraphBuilder<S>` и `GraphRunner<S, H>`:

- **Узлы:** `Agent` (через `GraphAgentBridge`), `RustFn` (детерминированный шаг за 0 токенов), `HumanGate` (`Awakeable`), `Parallel` (параллельный fan-out в `JoinSet` с детерминированным слиянием в `S`) и `MapReduce` (динамический fan-out по коллекции и детерминированный редьюсер).
- **Переходы:** `Sequential`, `Conditional` (Rust-предикат) и мемоизированный `LlmRouter`, защищённые от бесконечных циклов через `max_node_visits`.
- **HITL внутри `Parallel` и `MapReduce`:** завершившиеся ветки сразу фиксируются в `StepJournal`, а граф переходит в `GraphOutcome::AwaitingApproval` со списком активных `GraphPendingApproval` по веткам. После резолюции всех одобрений завершённые ветки читаются из журнала без повторного запуска, а результаты сливаются в `S` детерминированно.

## Провайдеры LLM и живой SSE-стриминг

Трейт `LlmProvider` поддерживает буферизованный `complete()` и инкрементальный SSE-стриминг (`stream_complete_to`). `DurableAgentRunner` отдаёт коалесцированные дельты [`OmniStreamFrame`](https://github.com/bondiano/relega/blob/main/crates/omni/src/stream.rs) в подключённый `AgentStreamSink` (`ChannelStreamSink`) по мере прихода SSE, а финальный `LlmResponse` (текст, рассуждения, `tool_calls` и токены) коммитит атомарно в `StepJournal` до запуска инструментов.

| Адаптер | Фича | Поддержка |
| --- | --- | --- |
| `OpenAiCompatProvider` | `openai-compat` (`agent-openai`) | OpenAI, Ollama (`OpenAiCompatProvider::ollama_local()`) и любой OpenAI-совместимый эндпоинт (мультимодальность, reasoning, prompt caching, JSON + SSE) |
| `AnthropicProvider` | `anthropic` (`agent-anthropic`) | Нативный Anthropic Messages API (`/v1/messages`), мультимодальные блоки, thinking с подписью, `tool_use`, SSE, `PromptCachePolicy` |
| `GeminiProvider` | `gemini` (`agent-gemini`) | Нативный Google Gemini (`:generateContent` / `:streamGenerateContent?alt=sse`), мультимодальные части, подпись рассуждений, `functionCall`, `PromptCachePolicy`, заголовок `x-goog-api-key` |
| `RigCompletionProvider` | `rig` (`agent-rig`) | Любая модель из `rig-core` (20+ провайдеров) |

## Мультиагентные Handoffs, Structured Output и Guardrails

- **Внутрисессионные handoffs (`HandoffTarget`):** регистрируйте агентов-специалистов через `.with_handoff(HandoffTarget::new("billing", ...).with_model(...).with_tools(...))`. Relega синтезирует инструмент `transfer_to_<specialist>`, журналирует передачу (`handoff:<iter>:<id>`), переключает системный промпт, модель и набор инструментов с сохранением истории и ограничивает петли через `max_handoffs`.
- **Надёжное делегирование саб-агентам (`SubAgentTool`):** оборачивайте отдельный `DurableAgentRunner` как `AgentTool`, работающий под собственным детерминированным ключом дочернего актора (`<parent_run_id>:sub:<step_id>`) и собственным `StepJournal`.
- **Типизированный Structured Output (`run_structured<T>`):** схема JSON Schema выводится из Rust-типа через `schemars::JsonSchema` (`StructuredOutputSpec::for_type::<T>(...)`). Ошибки синтаксиса или схемы запускают журналируемые корректирующие повторы (при наличии `ModelRouter` через `ModelRole::StructuredRetry`) до `max_retries` с возвратом типизированного `AgentOutput<T>`.
- **Трёхэтапные guardrails (`GuardrailPipeline`):** проверяйте `InputGuardrail`, `ToolGuardrail` и `OutputGuardrail` со встроенными `PiiRedactionGuardrail`, `PromptInjectionGuardrail` и `ToolPolicyGuardrail`. Блокировки останавливают запуск fail-closed с `AgentTurnOutcome::GuardrailBlocked` и записью в `StepJournal`.

## Оффлайн-тесты, Agent Evals и Time-Travel Replay

- **Детерминированные оффлайн-тесты (`relega-testing`):** `ScriptedLlm` и `agent_conversation()` (`crates/testing/src/agent.rs`) прогоняют цепочки инструментов, сценарии HITL (одобрение, правка аргументов, отказ), лимиты бюджета и перезапуски без API-ключей и сети.
- **Декларативные прогоны Agent Evals (`EvalSuite`, `EvalDataset`, `LlmEvalJudge`):** загружайте JSON-датасеты (`EvalDataset::from_json_str`), проверяйте обязательные и запрещённые инструменты, паузы HITL, блокировки guardrails, подстроки ответа, бюджеты шагов/токенов/стоимости и выгружайте отчёты для CI в JSON и Markdown.
- **Time-Travel Fork и Replay (`fork_from_step`):** клонируйте любой сохранённый запуск в новую неизменяемую ветку `run_id`, сохраняя записи `StepJournal` для шагов `0..=up_to_step` (с опциональной подменой промпта или результатов инструментов), и воспроизводите с шага `up_to_step + 1` без повторных вызовов LLM и инструментов на сохранённом префиксе.
- **Живой экран `7:Agents` в `relega-observer`:** подключите `AgentInspectAdapter` (фича `inspect`) через `InspectHost::with_agent(...)`, чтобы видеть активные запуски, пошаговые трассы ReAct, счётчики бюджета, статус MCP-серверов, одобрять/отклонять HITL (`a` / `x`) и делать fork/replay (`f`) прямо из терминала.

Локальный запуск полного примера без внешних ключей:

```sh
cargo run -p relega-agent-example
# Во втором терминале:
cargo run -p relega-observer -- --url http://127.0.0.1:9091 --screen agents
```

Смотрите также [Двунаправленный MCP](/relega/ru/docs/mcp/), [OpenTelemetry и `gen_ai.*`](/relega/ru/docs/otel/) и [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md).
