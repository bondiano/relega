---
title: "Надёжные AI-агенты (ReAct, HITL и CALM)"
description: "Журналируемый цикл ReAct поверх DurableHost, кросс-канальные карточки подтверждения HITL с !Sync Grant<ToolApproved>, маршрутизация Rasa CALM, бюджеты и память."
---

[`relega-agent`](https://github.com/bondiano/relega/blob/main/crates/agent/README.md) превращает акторное ядро Relega в отказоустойчивый рантайм для AI-агентов в Telegram, Discord и Web. Каждый вызов LLM, сжатие истории и вызов инструмента записывается в [`StepJournal`](https://github.com/bondiano/relega/blob/main/crates/storage/src/execution.rs) под детерминированным `step_id`. При перезапуске процесса завершённые шаги воспроизводятся из хранилища, не сжигая токены повторно и не дублируя неидемпотентные действия.

Подключение через корневой крейт:

```toml
[dependencies]
relega = { version = "0.1", features = ["agent-providers"] }
# Или по отдельности:
# features = ["agent-openai"]    # OpenAI, Ollama, vLLM, llama.cpp
# features = ["agent-anthropic"] # Нативный Anthropic Messages API + prompt caching
# features = ["agent-gemini"]    # Нативный Google Gemini REST + SSE
# features = ["agent-rig"]       # Адаптер rig-core (20+ LLM-провайдеров)
```

## Как устроен конвейер

1. **Детерминированный слой первым (`CalmBridge`):** слэш-команды, кнопки и активные диалоги выполняются за **0 токенов LLM**. Свободный текст идёт в `CalmPlanner`, который выбирает действие: `DispatchCommand`, `StartDialog`, `AnswerStream`, `Clarify` или `RunAgentLoop`.
2. **Отказоустойчивый цикл ReAct (`DurableAgentRunner`):** работает поверх любого [`DurableHost`](/relega/ru/docs/storage/) (`SqliteDurableHost`, `PostgresDurableHost`, `MemoryDurableHost`). Шаги `llm:<iter>`, `summary:<epoch>` и `tool:<iter>:<idx>:<name>` после рестарта читаются из журнала.
3. **Подтверждение человеком (`HITL`):** опасные инструменты объявляют `ToolApprovalPolicy::RequireApproval` и получают `!Sync`-доказательство [`Grant<ToolApproved>`](/relega/ru/docs/dependency-injection/) только после авторизованного подтверждения.
4. **Бюджеты и гибридная долговременная память:** [`AgentBudget`](https://github.com/bondiano/relega/blob/main/crates/agent/src/budget.rs) ограничивает число шагов, входные/выходные токены, стоимость в микродолларах, время работы и зацикленные повторы одного инструмента. [`AgentMemory`](https://github.com/bondiano/relega/blob/main/crates/agent/src/memory.rs) поддерживает `SlidingWindow` и журналируемое сжатие `WindowWithSummary`, а для долговременного поиска доступны [`SqliteMemoryStore`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/memory.rs) (FTS5 + косинусный поиск / `sqlite-vec` `vec0` + RRF) и [`PostgresMemoryStore`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/memory.rs) (`tsvector` GIN + `pgvector` `<=>` / fallback на `BYTEA` cosine + RRF) с `OpenAiCompatEmbedder` и `GeminiEmbedder`.

## Регистрация инструментов и HITL в одну строку

Инструменты регистрируются в `ToolRegistry` через `register`, `register_fn` или `register_hitl`:

```rust
use relega::agent::{
    ApprovalTarget, ToolApprovalPolicy, ToolOutput, ToolRegistry, ToolSchema,
};
use serde_json::json;

let tools = ToolRegistry::new()
    .register_fn(
        ToolSchema::read_only(
            "lookup_order",
            "Проверить статус заказа по ID",
            json!({
                "type": "object",
                "properties": { "order_id": { "type": "string" } },
                "required": ["order_id"]
            }),
        ),
        |_ctx, args| async move {
            let id = args["order_id"].as_str().unwrap_or("unknown");
            Ok(ToolOutput::json(json!({ "order_id": id, "status": "shipped" })))
        },
    )
    .register_hitl(
        ToolSchema::read_only(
            "refund_order",
            "Оформить возврат клиенту",
            json!({
                "type": "object",
                "properties": {
                    "order_id": { "type": "string" },
                    "amount_cents": { "type": "integer", "minimum": 1 }
                },
                "required": ["order_id", "amount_cents"]
            }),
        ),
        ToolApprovalPolicy::RequireApproval {
            target: ApprovalTarget::SelfUser,
            timeout_ms: 300_000,
            allow_edit_args: true,
        },
        |_ctx, args, _grant| async move {
            // `_grant: Grant<ToolApproved>` доказывает, что человек одобрил именно эти аргументы.
            Ok(ToolOutput::json(json!({ "refunded": args })))
        },
    );
```

### Сквозная работа HITL-подтверждения

- **Проверка прав в момент клика:** `ApprovalTarget` поддерживает режимы `SelfUser`, `ChannelPeer`, `LinkedAccount` и `RoleGroup`. Чужие нажатия отклоняются до изменения состояния.
- **Карточка `OmniScreen` с защитой `@rev`:** приостановленный запуск показывает кнопки `[Approve]`, `[Edit Args]` и `[Reject]` в Telegram, Discord Components V2 и Web.
- **Редактирование аргументов с проверкой JSON Schema:** кнопка **Edit Args** открывает нативную форму `OmniForm` (Discord Modal V2 или пошаговую форму Telegram), повторно валидирует изменённый JSON по схеме инструмента, сохраняет аудит-дифф `compute_args_diff` и продолжает запуск с проверенными данными.
- **Отказоустойчивые таймауты:** атомарный `ScheduleOp` автоматически отклоняет просроченное ожидание и обновляет карточку даже после перезапуска сервера.
- **Безопасная остановка при сбое (`Unknown`):** если процесс упал во время вызова инструмента с `idempotent = false`, шаг переходит в `StepStatus::Unknown` до ручной сверки через `relega-inspect` / `relega-observer`, без тихого повторного запуска.

## Детерминированная маршрутизация `CalmBridge` (Rasa CALM)

`CalmBridge` держит структурированный интерфейс быстрым и предсказуемым:

- Слэш-команды (`/status`, `/help`) и кнопки диалогов работают полностью без LLM (**0 токенов**).
- Свободный текст разбирает `CalmPlanner`, возвращая типизированный `CalmDecision`:
  - `DispatchCommand`: вызов зарегистрированной команды.
  - `StartDialog`: запуск объявленного живого диалога (`CalmDialogSpec`).
  - `AnswerStream`: потоковый ответ на read-only вопрос (`OmniReply::Stream`).
  - `Clarify`: уточняющий вопрос с кнопками при неоднозначном намерении.
  - `RunAgentLoop`: переход в `DurableAgentRunner`, когда нужен многошаговый вызов инструментов.

## Провайдеры LLM и живой SSE-стриминг

Трейт `LlmProvider` поддерживает как буферизованный `complete()`, так и инкрементальный SSE-стриминг (`stream_complete_to`). `DurableAgentRunner` отдаёт коалесцированные дельты [`OmniStreamFrame`](https://github.com/bondiano/relega/blob/main/crates/omni/src/stream.rs) в подключённый `AgentStreamSink` (`ChannelStreamSink`) по мере прихода SSE, а финальный `LlmResponse` (текст, `tool_calls` и токены) коммитит атомарно в `StepJournal` до запуска инструментов. Готовый ответ переводится в `OmniReply::Stream` через `outcome.to_omni_reply(...)` для Telegram `sendMessageDraft`, Discord edit-stream и WebSocket.

| Адаптер | Фича | Поддержка |
| --- | --- | --- |
| `OpenAiCompatProvider` | `openai-compat` (`agent-openai`) | OpenAI, Ollama (`OpenAiCompatProvider::ollama_local()`), vLLM, llama.cpp, LiteLLM, OpenRouter (JSON + живой SSE) |
| `AnthropicProvider` | `anthropic` (`agent-anthropic`) | Нативный Anthropic Messages API (`/v1/messages`), `tool_use`, SSE (`content_block_delta`), опциональный prompt caching |
| `GeminiProvider` | `gemini` (`agent-gemini`) | Нативный Google Gemini (`:generateContent` / `:streamGenerateContent?alt=sse`), `functionCall`, передача ключа в заголовке `x-goog-api-key` |
| `RigCompletionProvider` | `rig` (`agent-rig`) | Любая модель из `rig-core` (20+ провайдеров) |

## Мультиагентные Handoffs, Structured Output и Guardrails

- **Внутрисессионные handoffs (`HandoffTarget`):** регистрируйте агентов-специалистов через `.with_handoff(HandoffTarget::new("billing", ...).with_model(...).with_tools(...))`. Relega синтезирует инструмент `transfer_to_<specialist>`, журналирует передачу (`handoff:<iter>:<id>`), переключает системный промпт, модель и набор инструментов с сохранением истории и ограничивает петли через `max_handoffs`.
- **Надёжное делегирование саб-агентам (`SubAgentTool`):** оборачивайте отдельный `DurableAgentRunner` как `AgentTool`, работающий под собственным детерминированным ключом дочернего актора (`<parent_run_id>:sub:<step_id>`) и собственным `StepJournal`.
- **Типизированный Structured Output (`run_structured<T>`):** схема JSON Schema выводится из Rust-типа через `schemars::JsonSchema` (`StructuredOutputSpec::for_type::<T>(...)`). Ошибки синтаксиса или схемы запускают журналируемые корректирующие повторы до `max_retries` с возвратом типизированного `AgentOutput<T>`.
- **Трёхэтапные guardrails (`GuardrailPipeline`):** проверяйте `InputGuardrail`, `ToolGuardrail` и `OutputGuardrail` с встроенными `PiiRedactionGuardrail` (email, JWT, API-ключи, телефоны, карты по алгоритму Луна), `PromptInjectionGuardrail` и `ToolPolicyGuardrail` (белый/чёрный список, лимит байтов аргументов). Блокировки останавливают запуск fail-closed с `AgentTurnOutcome::GuardrailBlocked` и записью в `StepJournal`.

## Оффлайн-тесты, Agent Evals и Time-Travel Replay

- **Детерминированные оффлайн-тесты (`relega-testing`):** `ScriptedLlm` и `agent_conversation()` (`crates/testing/src/agent.rs`) позволяют прогонять цепочки инструментов, сценарии HITL (одобрение, правка аргументов, отказ), лимиты бюджета и перезапуски без API-ключей и сети.
- **Декларативные прогоны Agent Evals (`EvalSuite`, `EvalDataset`, `LlmEvalJudge`):** загружайте JSON-датасеты (`EvalDataset::from_json_str`), проверяйте обязательные и запрещённые инструменты, паузы HITL, блокировки guardrails, подстроки ответа, бюджеты шагов/токенов/стоимости, подключайте `LlmEvalJudge` по рубрикам и выгружайте отчёты для CI в JSON и Markdown (`EvalReport::to_json_pretty`, `to_markdown`).
- **Time-Travel Fork и Replay (`fork_from_step`):** клонируйте любой сохранённый запуск в новую неизменяемую ветку `run_id`, сохраняя записи `StepJournal` для шагов `0..=up_to_step` (с опциональной подменой промпта или результатов инструментов), и воспроизводите с шага `up_to_step + 1` без повторных вызовов LLM и инструментов на сохранённом префиксе. Доступно из Rust (`DurableAgentRunner::fork_from_step`), по HTTP (`POST /_relega/agents/{run_id}/fork` при `allow_mutations = true`) и с экрана `7:Agents` в `relega-observer` по клавише `f`.
- **Проверка реальных падений процесса ОС:** в [`examples/agent/tests/sqlite_os_crash_recovery.rs`](https://github.com/bondiano/relega/blob/main/examples/agent/tests/sqlite_os_crash_recovery.rs) дочерний процесс падает по `abort()`, подтверждая отсутствие повторного списания токенов.
- **Живой экран `7:Agents` в `relega-observer`:** подключите `AgentInspectAdapter` (фича `inspect`) через `InspectHost::with_agent(...)`, чтобы видеть активные запуски, пошаговые трассы ReAct, счётчики бюджета, статус MCP-серверов, одобрять/отклонять HITL (`a` / `x`) и делать fork/replay (`f`) прямо из терминала.

Локальный запуск полного примера без внешних ключей:

```sh
cargo run -p relega-agent-example
# Во втором терминале:
cargo run -p relega-observer -- --url http://127.0.0.1:9091 --screen agents
```

Смотрите также [Двунаправленный MCP](/relega/ru/docs/mcp/), [OpenTelemetry и `gen_ai.*`](/relega/ru/docs/otel/) и [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md).
