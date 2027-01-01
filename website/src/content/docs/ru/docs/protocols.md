---
title: "Протоколы агентов: AG-UI и A2A"
description: "Подключение фронтендов React, Next.js и любых AG-UI клиентов через SSE-поток AG-UI и межагентное взаимодействие по протоколу Agent2Agent (A2A)."
---

Наряду с [двунаправленным MCP](/relega/ru/docs/mcp/) Relega поддерживает два открытых протокола взаимодействия агентов:

- **AG-UI (`relega-agent` с фичей `agui` / `relega` с фичей `agui`):** передаёт живые текстовые дельты, вызовы инструментов, снэпшоты состояния и карточки HITL по Server-Sent Events (`text/event-stream`) в любой интерфейс на React, Next.js или с поддержкой AG-UI.
- **A2A (`relega-a2a` / `relega` с фичами `a2a-server` и `a2a-client`):** публикует любой `DurableAgentRunner` в сети Agent2Agent (`GET /.well-known/agent.json`, `POST /a2a` JSON-RPC 2.0 и SSE) и подключает внешние A2A-агенты как типизированные инструменты `AgentTool`.

## Адаптер AG-UI SSE (`relega::agui`)

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["agent-openai", "agui"] }
relega-storage = { git = "https://github.com/bondiano/relega.git" }
axum = "0.8"
```

Подключение `agui_router` к Axum:

```rust
use std::sync::Arc;
use relega::agent::{DurableAgentRunner, LlmProvider};
use relega::agui::{AgUiConfig, agui_router};
use relega_storage::DurableHost;

fn agui_routes<P: LlmProvider + 'static, H: DurableHost + 'static>(
    runner: Arc<DurableAgentRunner<P, H>>,
) -> Result<axum::Router, std::env::VarError> {
    let config = AgUiConfig::default()
        .with_base_path("/agui")
        .with_bearer_token(std::env::var("AGUI_BEARER_TOKEN")?);
    Ok(agui_router(runner, config))
}
```

### Контракт эндпоинтов

| Эндпоинт | Поведение |
| --- | --- |
| `POST /agui` | Принимает `AgUiRunInput` (`threadId`, `runId`, `messages`, `state`, `forwardedProps`) и отдаёт SSE-события `RUN_STARTED`, `TEXT_MESSAGE_START`/`CONTENT`/`END`, `TOOL_CALL_START`/`ARGS`/`END`/`RESULT`, `STATE_SNAPSHOT`, `CUSTOM` (`relega.hitl_approval_required`) и `RUN_FINISHED`/`RUN_ERROR`. |
| `POST /agui/hitl` | Принимает `AgUiHitlDecisionInput` (`threadId`, `runId`, `approvalId`, `approve`, `expectedRev`, `editedArgs`) и продолжает запуск в виде потока AG-UI SSE. |

- Потоковые токены идут через `DurableAgentRunner::start_or_resume_with_sink` без блокировки параллельных запросов и без повторных записей в `StepJournal` при перезапуске.
- Опциональный Bearer-токен проверяется за константное время (`subtle::ConstantTimeEq`) с ответом `401 Unauthorized` при ошибке.

## Протокол Agent2Agent (`relega-a2a`)

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["a2a-server", "a2a-client"] }
relega-storage = { git = "https://github.com/bondiano/relega.git" }
axum = "0.8"
```

### Публикация актора Relega как A2A-сервера

```rust
use std::sync::Arc;
use relega::a2a::{A2aServer, A2aServerConfig, AgentCard, AgentSkill};
use relega::agent::{DurableAgentRunner, LlmProvider};
use relega_storage::DurableHost;

fn a2a_routes<P: LlmProvider + 'static, H: DurableHost + 'static>(
    runner: Arc<DurableAgentRunner<P, H>>,
    rpc_url: &str,
) -> Result<axum::Router, std::env::VarError> {
    let card = AgentCard::new(
        "Billing Specialist",
        "Проверяет счета и проводит одобренные возвраты",
        rpc_url,
        "1.0.0",
    )
    .with_skill(AgentSkill {
        id: "check_invoice".into(),
        name: "Check Invoice".into(),
        description: "Проверка статуса счёта по номеру".into(),
        tags: vec!["billing".into()],
        examples: vec!["Проверь счёт #77".into()],
    });
    let config = A2aServerConfig::default().with_bearer_token(std::env::var("A2A_TOKEN")?);
    Ok(A2aServer::new(runner, card, config).axum_router())
}
```

- Каждый входящий `task_id` отображается на детерминированный `run_id` вида `a2a:<task_id>` поверх `DurableHost`, поэтому состояние и артефакты для `tasks/get` переживают перезапуски.
- `tasks/sendSubscribe` передаёт по SSE события `TaskStatusUpdateEvent` (`working` -> `completed` / `input-required` / `failed`) и чанки `TaskArtifactUpdateEvent`.
- Пауза HITL транслируется в `TaskState::InputRequired` с метаданными `approvalId`, `toolName` и ревизией `@rev`.

В `rpc_url` передайте публичный URL с путём `/a2a`. Для обнаружения передайте в `base_url` адрес сервера без пути, чтобы клиент запросил `/.well-known/agent.json`.

### Вызов внешних A2A-агентов (`A2aClient` и `A2aRemoteAgentTool`)

```rust
use relega::agent::{ApprovalTarget, ToolApprovalPolicy, ToolRegistry};
use relega::a2a::{A2aClient, A2aError};

async fn billing_tools(base_url: &str, token: String) -> Result<ToolRegistry, A2aError> {
    let client = A2aClient::new().with_bearer_token(token);
    let billing_tool = client
        .discover_tool(
            base_url,
            "ask_billing_agent",
            ToolApprovalPolicy::require(ApprovalTarget::SelfUser, 300),
        )
        .await?;
    Ok(ToolRegistry::new().register(billing_tool))
}
```

`A2aRemoteAgentTool` формирует детерминированный `task_id` (`<parent_run_id>:<step_id>`) для каждого шага `StepJournal`, защищая внешние A2A-вызовы от дублирования при рестарте.

Полные тесты смотрите в [`crates/agent/tests/agui_sse.rs`](https://github.com/bondiano/relega/blob/main/crates/agent/tests/agui_sse.rs) и [`crates/a2a/tests/a2a_roundtrip.rs`](https://github.com/bondiano/relega/blob/main/crates/a2a/tests/a2a_roundtrip.rs).
