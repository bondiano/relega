---
title: "Bidirectional Model Context Protocol (MCP)"
description: "Connect Relega agents to external MCP servers with fail-closed HITL policies and non-persisted credentials, or expose Relega actors as a read-only-by-default MCP server."
---

[`relega-mcp`](https://github.com/bondiano/relega/blob/main/crates/mcp/README.md) provides both an **MCP Client** (`McpClientPool`) and an **MCP Server** (`RelegaMcpServer`) built on the official Rust SDK [`rmcp`](https://crates.io/crates/rmcp) (`Apache-2.0`, pure-Rust `native-tls` without `tonic` bloat).

```toml
[dependencies]
relega = { version = "0.1", features = ["mcp-client", "mcp-server"] }
```

## MCP Client (`McpClientPool`)

Connect Relega durable agents to remote **Streamable HTTP** MCP servers, local **stdio** child processes, or in-memory duplex transports (for deterministic offline tests):

```rust
use std::sync::Arc;
use relega::agent::ToolRegistry;
use relega::mcp::{McpClientPool, McpClientServerConfig, PerUserCredentialStore};

let creds = Arc::new(PerUserCredentialStore::new());
let pool = McpClientPool::new().with_credential_provider(creds);

pool.connect(McpClientServerConfig::streamable_http(
    "github",
    "https://mcp.example.com/mcp",
))
.await?;

pool.connect(McpClientServerConfig::stdio(
    "local-fs",
    "npx",
    vec!["-y".into(), "@modelcontextprotocol/server-filesystem".into()],
))
.await?;

let tools = pool.register_into(ToolRegistry::new());
```

### Security invariants on remote tools

- **Fail-closed default (`McpToolPolicy::FailClosed`):** any discovered MCP tool that lacks `readOnlyHint = true` or sets `destructiveHint = true` is automatically wrapped with `ToolApprovalPolicy::RequireApproval` and marked `idempotent = false`. Humans approve or edit arguments through Relega's HITL cards before the remote server is invoked.
- **Explicit per-tool overrides:** use `.with_tool_override(name, policy)` when a specific remote tool is verified safe for autonomous invocation.
- **Credentials never touch durable storage:** `McpCredentials` holds `secrecy::SecretString` values, intentionally does **not** implement `Serialize`, and redacts `Debug`. `CredentialProvider` resolves per-user Bearer/OAuth2 headers strictly at tool-execution time, so tokens can never leak into `StepJournal`, actor snapshots, or `relega-inspect`.
- **Live telemetry:** `pool.telemetry()` feeds MCP server health, transport type, and discovered tool counts directly into `relega-observer` (`7:Agents`).

## MCP Server (`RelegaMcpServer`)

Expose Relega's operational and human-escalation capabilities to external AI clients (Claude Desktop, Cursor, IDE agents, or remote orchestrators) over **Axum Streamable HTTP** or **stdio**:

```rust
use std::sync::Arc;
use relega::mcp::{McpServerConfig, OmniRuntimeNotifyBridge, RelegaMcpServer};

let config = McpServerConfig::default()
    .with_bearer_token(std::env::var("MCP_BEARER_TOKEN")?);

let mcp_server = RelegaMcpServer::new(config)
    .with_inspector(actor_inspect_bridge)
    .with_human_bridge(human_hitl_bridge)
    .with_notify_bridge(Arc::new(OmniRuntimeNotifyBridge::new(omni_runtime)));

// Mount on an existing Axum router at POST /mcp:
let app = axum::Router::new().merge(mcp_server.axum_router("/mcp"));

// Or serve directly over stdin/stdout for local desktop clients:
// mcp_server.serve_stdio().await?;
```

### Built-in server tools & safety defaults

| Built-in tool | Purpose | Default policy |
| --- | --- | --- |
| `relega_inspect_actor` | Read live actor state snapshot with automatic `redact_sensitive_json` secret scrubbing | Read-only (enabled by default) |
| `relega_ask_human` | Push a HITL question card to a Telegram/Discord/Web user and await their reply with timeout | Requires `HumanBridge` |
| `relega_notify` | Proactively notify a user or linked account through `OmniRuntime::push` | Gated by `allow_mutations` |
| Custom actor tools | Registered via `register_tool(McpActorToolSpec, handler)` | Mutation flag checked per tool |

- **Read-only by default (`allow_mutations = false`):** mutating tools are denied unless the operator explicitly opts in.
- **Constant-time authentication & OAuth 2.1:** `McpServerAuth::bearer(...)` verifies static tokens with `subtle::ConstantTimeEq`; `McpServerAuth::oauth2_jwks(OAuth2JwksValidator)` verifies `EdDSA` (`Ed25519`) and `HS256` JWTs against static or refreshable remote JWKS (`exp`, `nbf`, `iss`, `aud`, `scope`). Configure `McpServerConfig::with_oauth_metadata(OAuthProtectedResourceMetadata)` to serve `GET /.well-known/oauth-protected-resource` (RFC 9728) and emit `WWW-Authenticate: Bearer resource_metadata="..."` on `401 Unauthorized`. Clients build OAuth 2.1 PKCE `S256` authorization URLs with `PkceChallenge`.

## Full MCP capabilities: Resources, Prompts, Sampling & Elicitation

- **Resources & Resource Templates:** attaching `ActorInspectBridge` automatically exposes `relega://actors/{key}` read-only, secret-redacted actor snapshots alongside custom resources (`register_resource` / `register_resource_template`) and subscriptions. On the client, call `pool.list_resources`, `pool.list_resource_templates`, `pool.read_resource`, or `pool.read_resource_text`.
- **Prompts:** register reusable prompt templates on the server (`register_prompt`) and bridge them straight into `relega-agent` conversations via `pool.get_prompt_messages(...) -> Vec<ChatMessage>`.
- **Strictly opt-in budget-capped Sampling:** disabled by default (`McpClientPool::new()`). Enable selectively per server with `McpSamplingConfig::new(provider, model).allow_server("ops").with_max_requests(4).with_max_tokens(4096)` so untrusted MCP servers can never spend LLM tokens.
- **HITL-routed Elicitation:** attach `HumanBridgeElicitationAdapter` via `McpClientPool::with_elicitation_handler(...)` so server-initiated MCP Elicitation requests (`PeerToolContext::elicit_form`) flow directly through Relega's HITL cards with explicit timeout and fail-closed `Decline` on rejection.

See [`crates/mcp/tests/mcp_client_server.rs`](https://github.com/bondiano/relega/blob/main/crates/mcp/tests/mcp_client_server.rs), [`crates/mcp/tests/mcp_full_spec_oauth.rs`](https://github.com/bondiano/relega/blob/main/crates/mcp/tests/mcp_full_spec_oauth.rs), and [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md) for working end-to-end setups.
