# `relega-a2a`

**Agent2Agent (A2A)** open-protocol server and client for Relega durable agents:

- **A2A Server (`feature = "server"`):** exposes any `DurableAgentRunner` at `GET /.well-known/agent.json` (Agent Card discovery) and `POST /a2a` JSON-RPC 2.0 (`tasks/send`, `tasks/sendSubscribe` live SSE streaming, `tasks/get`, `tasks/cancel`). Each `task_id` maps deterministically to a durable Relega actor key (`a2a:<task_id>`) so task history and artifacts survive crashes and restarts.
- **A2A Client (`feature = "client"`):** discovers remote Agent Cards (`A2aClient::discover_agent_card`), invokes `tasks/send` and live SSE `tasks/sendSubscribe`, and wraps any remote A2A agent as a `relega_agent::AgentTool` (`A2aRemoteAgentTool`) with deterministic step-scoped `task_id`s and optional fail-closed HITL approval.
