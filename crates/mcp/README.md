# `relega-mcp`

Bidirectional **Model Context Protocol (MCP)** integration for Relega built on the official Rust SDK [`rmcp`](https://crates.io/crates/rmcp) (Apache-2.0).

## Capabilities

- **MCP Client (`McpClientPool`)**:
  - Connects to remote MCP servers over **Streamable HTTP** or local **stdio** child processes (plus in-memory duplex transports for deterministic testing).
  - Bridges discovered MCP tools directly into `relega_agent::ToolRegistry` with a **fail-closed** default policy (`McpToolPolicy::FailClosed`): any tool without `readOnlyHint = true` or flagged `destructiveHint = true` automatically requires Human-in-the-Loop (HITL) approval via `ToolApprovalPolicy::RequireApproval` and marks `idempotent = false`.
  - Per-user **`CredentialProvider`** resolves Bearer/OAuth2 headers strictly at tool-execution time using `secrecy::SecretString` (`McpCredentials` does not implement `Serialize`, preventing credentials from ever leaking into `StepJournal`, snapshots, or `relega-inspect`).
- **MCP Server (`RelegaMcpServer`)**:
  - Exposes Relega capabilities over **Axum Streamable HTTP** and **stdio**.
  - **Read-only by default** (`allow_mutations = false`) with constant-time Bearer token / custom OAuth2 validation (`401 Unauthorized` on invalid tokens).
  - Built-in tools: `relega_inspect_actor` (automatic secret redaction), `relega_ask_human` (HITL card + timeout), `relega_notify` (`OmniRuntime::push`), plus user-registered custom actor tools.
