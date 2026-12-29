# `relega-agent-example`

End-to-end showcase combining all four waves of the Relega platform in one binary:

- **Omni-Channel Runtime (`relega-omni` v2)**: unified Web UI + optional Telegram & Discord runners with `/link` account handoff and coalesced durable streaming.
- **Rasa CALM + Durable `ReAct` Agent (`relega-agent`)**: slash commands (`/status`, `/help`) bypass the LLM (0 tokens); free text runs through `CalmBridge` + `DurableAgentRunner` over `SqliteDurableHost` with `@rev`-protected HITL approval cards (`[Approve / Edit Args / Reject]`) for `refund_order`.
- **Bidirectional MCP (`relega-mcp`)**: mounts `RelegaMcpServer` at `POST /mcp` (read-only by default, constant-time Bearer auth) exposing `relega_inspect_actor`, `relega_ask_human`, and `relega_notify`.
- **OpenTelemetry (`relega-otel`)**: W3C `traceparent` + `gen_ai.*` spans (`capture_prompt_content = false` by default).
- **Live Admin & TUI v2 (`relega-inspect` + `relega-observer`)**: exposes `/_relega/agents` (`7:Agents` with live HITL Approve/Reject) and `/_relega/channels` (`8:Channels`).

## Run locally (zero API keys required)

```bash
cargo run -p relega-agent-example
```

In a second terminal, launch the TUI observer pointed at the live node:

```bash
cargo run -p relega-observer -- --url http://127.0.0.1:9091 --screen agents
```

Optional environment variables:
- `AGENT_DB_PATH` (default: `agent-example.db`)
- `AGENT_BIND_ADDR` (default: `127.0.0.1:8090`)
- `INSPECT_BIND_ADDR` (default: `127.0.0.1:9091`)
- `OPENAI_API_KEY` + `OPENAI_BASE_URL` + `OPENAI_MODEL` (defaults to built-in zero-token demo LLM)
- `MCP_BEARER_TOKEN` + `MCP_ALLOW_MUTATIONS=1`
- `OTEL_EXPORTER_OTLP_ENDPOINT` (optional OTLP HTTP endpoint)
- `TELEGRAM_BOT_TOKEN` / `DISCORD_BOT_TOKEN`
