---
title: "Bidirectional Model Context Protocol (MCP)"
description: "Connect Relega agents to external MCP servers with fail-closed HITL policies and non-persisted credentials, or expose Relega actors as a read-only-by-default MCP server."
---

[`relega-mcp`](https://github.com/bondiano/relega/blob/main/crates/mcp/README.md) provides both an **MCP Client** (`McpClientPool`) and an **MCP Server** (`RelegaMcpServer`) built on the official Rust SDK [`rmcp`](https://crates.io/crates/rmcp) (`Apache-2.0`, `reqwest` + `native-tls` without `tonic`).

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["mcp-client", "mcp-server"] }
axum = "0.8"
```

## MCP Client (`McpClientPool`)

Connect Relega durable agents to remote **Streamable HTTP** MCP servers, local **stdio** child processes, or in-memory duplex transports (for deterministic offline tests):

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

### Security invariants on remote tools

- **Fail-closed default (`McpToolPolicy::FailClosed`):** any discovered MCP tool that lacks `readOnlyHint = true` or sets `destructiveHint = true` is automatically wrapped with `ToolApprovalPolicy::RequireApproval` and marked `idempotent = false`. Humans approve or edit arguments through Relega's HITL cards before the remote server is invoked.
- **Explicit per-tool overrides:** use `.with_tool_override(name, policy)` when a specific remote tool is verified safe for autonomous invocation.
- **Credentials never touch durable storage:** `McpCredentials` holds `secrecy::SecretString` values, intentionally does **not** implement `Serialize`, and redacts `Debug`. `CredentialProvider` resolves per-user Bearer/OAuth2 headers strictly at tool-execution time, so tokens can never leak into `StepJournal`, actor snapshots, or `relega-inspect`.
- **Live telemetry:** `pool.telemetry()` feeds MCP server health, transport type, and discovered tool counts directly into `relega-observer` (`7:Agents`).

## MCP Server (`RelegaMcpServer`)

Expose Relega's operational and human-escalation capabilities to external AI clients (desktop assistants, IDE agents, or remote orchestrators) over **Axum Streamable HTTP** or **stdio**:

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

Pass `Arc::new(OmniRuntimeNotifyBridge::new(omni_runtime))` as the notifier for a shared `Arc<OmniRuntime<_, _>>`. For a local process, call `server.serve_stdio().await?` instead of mounting the HTTP router.

### Built-in server tools & safety defaults

| Built-in tool | Purpose | Default policy |
| --- | --- | --- |
| `relega_inspect_actor` | Read live actor state snapshot with automatic `redact_sensitive_json` secret scrubbing | Read-only, requires `ActorInspectBridge` |
| `relega_ask_human` | Push a HITL question card to a Telegram/Discord/Web user and await their reply with timeout | Requires `HumanBridge` and either `allow_ask_human` or `allow_mutations` |
| `relega_notify` | Proactively notify a user or linked account through `OmniRuntime::push` | Requires `NotifyBridge` and `allow_mutations` |
| Custom actor tools | Registered via `register_tool(McpActorToolSpec, handler)` | Mutation flag checked per tool |

- **Read-only by default (`allow_mutations = false`):** mutating tools are denied unless the operator explicitly opts in.
- **Constant-time authentication & OAuth 2.1:** `McpServerAuth::bearer(...)` verifies static tokens with `subtle::ConstantTimeEq`; `McpServerAuth::oauth2_jwks(OAuth2JwksValidator)` verifies `EdDSA` (`Ed25519`) and `HS256` JWTs against static or refreshable remote JWKS (`exp`, `nbf`, `iss`, `aud`, `scope`). Configure `McpServerConfig::with_oauth_metadata(OAuthProtectedResourceMetadata)` to serve `GET /.well-known/oauth-protected-resource` (RFC 9728) and emit `WWW-Authenticate: Bearer resource_metadata="..."` on `401 Unauthorized`. Clients build OAuth 2.1 PKCE `S256` authorization URLs with `PkceChallenge`.

## Full MCP capabilities: Resources, Prompts, Sampling & Elicitation

- **Resources & Resource Templates:** attaching `ActorInspectBridge` automatically exposes `relega://actors/{key}` read-only, secret-redacted actor snapshots alongside custom resources (`register_resource` / `register_resource_template`) and subscriptions. On the client, call `pool.list_resources`, `pool.list_resource_templates`, `pool.read_resource`, or `pool.read_resource_text`.
- **Prompts:** register reusable prompt templates on the server (`register_prompt`) and bridge them straight into `relega-agent` conversations via `pool.get_prompt_messages(...) -> Vec<ChatMessage>`.
- **Strictly opt-in budget-capped Sampling:** disabled by default (`McpClientPool::new()`). Enable selectively per server with `McpSamplingConfig::new(provider, model).allow_server("ops").with_max_requests(4).with_max_tokens(4096)` so untrusted MCP servers can never spend LLM tokens.
- **HITL-routed Elicitation:** attach `HumanBridgeElicitationAdapter` via `McpClientPool::with_elicitation_handler(...)` so server-initiated MCP Elicitation requests (`PeerToolContext::elicit_form`) flow directly through Relega's HITL cards with explicit timeout and fail-closed `Decline` on rejection.

See [`crates/mcp/tests/mcp_client_server.rs`](https://github.com/bondiano/relega/blob/main/crates/mcp/tests/mcp_client_server.rs), [`crates/mcp/tests/mcp_full_spec_oauth.rs`](https://github.com/bondiano/relega/blob/main/crates/mcp/tests/mcp_full_spec_oauth.rs), and [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md) for working end-to-end setups.
