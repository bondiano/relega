---
title: "Двунаправленный Model Context Protocol (MCP)"
description: "Подключение агентов Relega к внешним MCP-серверам с политикой fail-closed HITL и несериализуемыми секретами, а также публикация акторов Relega как MCP-сервера."
---

[`relega-mcp`](https://github.com/bondiano/relega/blob/main/crates/mcp/README.md) объединяет **MCP-клиент** (`McpClientPool`) и **MCP-сервер** (`RelegaMcpServer`) поверх официального Rust SDK [`rmcp`](https://crates.io/crates/rmcp) (`Apache-2.0`, `reqwest` + `native-tls`, без тяжёлого `tonic`).

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["mcp-client", "mcp-server"] }
axum = "0.8"
```

## MCP-клиент (`McpClientPool`)

Подключает агентов Relega к удалённым серверам по **Streamable HTTP**, локальным дочерним процессам по **stdio** или к in-memory duplex-транспорту (для оффлайн-тестов):

```rust
use std::sync::Arc;
use relega::agent::ToolRegistry;
use relega::mcp::{McpClientPool, McpClientServerConfig, McpError, PerUserCredentialStore};

async fn connect_tools(
    server_url: &str,
    local_program: &str,
    local_args: Vec<String>,
    creds: Arc<PerUserCredentialStore>,
) -> Result<ToolRegistry, McpError> {
    let pool = McpClientPool::new().with_credential_provider(creds);
    pool.connect(McpClientServerConfig::streamable_http("remote", server_url))
        .await?;
    pool.connect(McpClientServerConfig::stdio("local", local_program, local_args))
        .await?;
    Ok(pool.register_into(ToolRegistry::new()))
}
```

### Инварианты безопасности для внешних инструментов

- **Политика fail-closed по умолчанию (`McpToolPolicy::FailClosed`):** любой обнаруженный MCP-инструмент без `readOnlyHint = true` или с флагом `destructiveHint = true` автоматически получает `ToolApprovalPolicy::RequireApproval` и `idempotent = false`. Перед вызовом внешнего сервера человек одобряет или редактирует аргументы через карточку HITL.
- **Явные исключения на инструмент:** `.with_tool_override(name, policy)` позволяет перевести проверенный инструмент в автономный режим.
- **Секреты не попадают в хранилище:** `McpCredentials` хранит токены в `secrecy::SecretString`, намеренно **не реализует** `Serialize` и скрывает значения в `Debug`. `CredentialProvider` подставляет per-user Bearer/OAuth2-заголовки только в момент вызова инструмента, исключая утечку в `StepJournal`, снэпшоты и `relega-inspect`.
- **Живая телеметрия:** `pool.telemetry()` отдаёт состояние MCP-серверов, транспорт и число инструментов в экран `7:Agents` TUI `relega-observer`.

## MCP-сервер (`RelegaMcpServer`)

Позволяет внешним AI-клиентам (десктопным клиентам, IDE-агентам или внешним оркестраторам) безопасно взаимодействовать с акторами и людьми через **Axum Streamable HTTP** или **stdio**:

```rust
use std::sync::Arc;
use relega::mcp::{
    ActorInspectBridge, HumanBridge, McpServerConfig, NotifyBridge, RelegaMcpServer,
};

fn mcp_routes(
    inspector: Arc<dyn ActorInspectBridge>,
    human: Arc<dyn HumanBridge>,
    notifier: Arc<dyn NotifyBridge>,
) -> Result<axum::Router, std::env::VarError> {
    let config = McpServerConfig::default()
        .with_bearer_token(std::env::var("MCP_BEARER_TOKEN")?);
    let server = RelegaMcpServer::new(config)
        .with_inspector(inspector)
        .with_human_bridge(human)
        .with_notify_bridge(notifier);
    Ok(server.axum_router("/mcp"))
}
```

Для общего `Arc<OmniRuntime<_, _>>` передайте `Arc::new(OmniRuntimeNotifyBridge::new(omni_runtime))` в качестве `notifier`. В локальном процессе можно вызвать `server.serve_stdio().await?` вместо подключения HTTP-роутера.

### Встроенные инструменты сервера и защита по умолчанию

| Встроенный инструмент | Назначение | Политика по умолчанию |
| --- | --- | --- |
| `relega_inspect_actor` | Чтение снэпшота актора с автоматической очисткой секретов (`redact_sensitive_json`) | Только чтение, требуется `ActorInspectBridge` |
| `relega_ask_human` | Отправка HITL-вопроса пользователю в Telegram/Discord/Web с ожиданием ответа и таймаутом | Требует `HumanBridge` и один из флагов `allow_ask_human` или `allow_mutations` |
| `relega_notify` | Проактивное уведомление пользователя или связанного аккаунта через `OmniRuntime::push` | Требует `NotifyBridge` и `allow_mutations` |
| Кастомные инструменты акторов | Регистрируются через `register_tool(McpActorToolSpec, handler)` | Проверка флага мутаций на инструмент |

- **Только чтение по умолчанию (`allow_mutations = false`):** мутирующие вызовы отклоняются до явного включения оператором.
- **Проверка токенов и OAuth 2.1:** `McpServerAuth::bearer(...)` проверяет статические токены за константное время (`subtle::ConstantTimeEq`), а `McpServerAuth::oauth2_jwks(OAuth2JwksValidator)` валидирует JWT с подписью `EdDSA` (`Ed25519`) и `HS256` по статическому или удалённому JWKS с проверкой `exp`, `nbf`, `iss`, `aud` и `scope`. При передаче `McpServerConfig::with_oauth_metadata(OAuthProtectedResourceMetadata)` сервер публикует `GET /.well-known/oauth-protected-resource` (RFC 9728) и отдаёт заголовок `WWW-Authenticate: Bearer resource_metadata="..."` на `401 Unauthorized`. На стороне клиента генерацию PKCE `S256` и URL авторизации обеспечивает `PkceChallenge`.

## Полная спецификация MCP: Resources, Prompts, Sampling и Elicitation

- **Resources и шаблоны URI:** подключение `ActorInspectBridge` автоматически открывает read-only ресурс `relega://actors/{key}` с очисткой секретов, а также пользовательские ресурсы (`register_resource`, `register_resource_template`) и подписки. Клиент читает их через `pool.list_resources`, `pool.list_resource_templates`, `pool.read_resource` и `pool.read_resource_text`.
- **Prompts:** регистрируйте шаблоны промптов на сервере (`register_prompt`) и загружайте их прямо в `relega-agent` через `pool.get_prompt_messages(...) -> Vec<ChatMessage>`.
- **Опциональный Sampling с лимитом бюджета:** по умолчанию отключён в `McpClientPool::new()`. Включается точечно по белому списку серверов через `McpSamplingConfig::new(provider, model).allow_server("ops").with_max_requests(4).with_max_tokens(4096)`, чтобы сторонние MCP-серверы не могли бесконтрольно тратить токены.
- **Elicitation через HITL:** подключите `HumanBridgeElicitationAdapter` через `McpClientPool::with_elicitation_handler(...)`, чтобы серверные запросы структурированного ввода (`PeerToolContext::elicit_form`) проходили через карточки HITL с таймаутом и безопасным отказом `Decline`.

Полные тесты клиента, сервера и OAuth 2.1 смотрите в [`crates/mcp/tests/mcp_client_server.rs`](https://github.com/bondiano/relega/blob/main/crates/mcp/tests/mcp_client_server.rs), [`crates/mcp/tests/mcp_full_spec_oauth.rs`](https://github.com/bondiano/relega/blob/main/crates/mcp/tests/mcp_full_spec_oauth.rs) и рабочем примере [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md).
