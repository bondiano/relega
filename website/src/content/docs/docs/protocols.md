---
title: "Agent Protocols: AG-UI & A2A"
description: "Connect React, Next.js, or any AG-UI frontend via SSE streaming and interoperate across agent networks via the Agent2Agent (A2A) protocol."
---

Alongside [Bidirectional MCP](/relega/docs/mcp/), Relega supports two open 2026 agent interoperability standards:

- **AG-UI (`relega-agent` feature `agui` / `relega` feature `agui`):** streams live assistant text deltas, tool-call lifecycles, state snapshots, and HITL approval cards over Server-Sent Events (`text/event-stream`) to any React, Next.js, or AG-UI-compatible frontend.
- **A2A (`relega-a2a` / `relega` feature `a2a`):** publishes any `DurableAgentRunner` to the Agent2Agent network (`GET /.well-known/agent.json`, `POST /a2a` JSON-RPC 2.0 + SSE) and delegates to remote A2A agents as typed `AgentTool`s.

## AG-UI SSE adapter (`relega::agui`)

```toml
[dependencies]
relega = { version = "0.1", features = ["agent-openai", "agui"] }
```

Mount `agui_router` on any Axum server:

```rust
use std::sync::Arc;
use relega::agui::{AgUiConfig, agui_router};

let app = agui_router(
    Arc::new(durable_agent_runner),
    AgUiConfig::default()
        .with_base_path("/agui")
        .with_bearer_token(std::env::var("AGUI_BEARER_TOKEN")?),
);
```

### Wire contract

| Endpoint | Behavior |
| --- | --- |
| `POST /agui` | Accepts `AgUiRunInput` (`threadId`, `runId`, `messages`, `state`, `forwardedProps`) and streams `RUN_STARTED`, live `TEXT_MESSAGE_START`/`CONTENT`/`END`, `TOOL_CALL_START`/`ARGS`/`END`/`RESULT`, `STATE_SNAPSHOT`, `CUSTOM` (`relega.hitl_approval_required`), and `RUN_FINISHED`/`RUN_ERROR`. |
| `POST /agui/hitl` | Accepts `AgUiHitlDecisionInput` (`threadId`, `runId`, `approvalId`, `approve`, `expectedRev`, `editedArgs`) and streams the resumed agent run as AG-UI SSE frames. |

- Live tokens stream via `DurableAgentRunner::start_or_resume_with_sink` without blocking concurrent requests or duplicating `StepJournal` entries on crash recovery.
- Optional static Bearer auth is checked in constant time (`subtle::ConstantTimeEq`), returning `401 Unauthorized` on mismatch.

## Agent2Agent protocol (`relega-a2a`)

```toml
[dependencies]
relega = { version = "0.1", features = ["a2a-server", "a2a-client"] }
```

### Publishing a Relega actor as an A2A Server

```rust
use std::sync::Arc;
use relega::a2a::{A2aServer, A2aServerConfig, AgentCard, AgentSkill};

let card = AgentCard::new(
    "Billing Specialist",
    "Checks invoices and processes approved refunds",
    "https://agents.example.com/a2a",
    "1.0.0",
)
.with_skill(AgentSkill {
    id: "check_invoice".into(),
    name: "Check Invoice".into(),
    description: "Look up invoice status by ID".into(),
    tags: vec!["billing".into()],
    examples: vec!["Check invoice #77".into()],
});

let a2a = A2aServer::new(
    Arc::new(durable_agent_runner),
    card,
    A2aServerConfig::default().with_bearer_token(std::env::var("A2A_TOKEN")?),
);
let app = a2a.axum_router(); // GET /.well-known/agent.json + POST /a2a
```

- Every incoming A2A `task_id` maps deterministically to durable run ID `a2a:<task_id>` on Relega's `DurableHost`, so `tasks/get` survives crashes and restarts.
- `tasks/sendSubscribe` streams live JSON-RPC SSE `TaskStatusUpdateEvent` (`working` -> `completed` / `input-required` / `failed`) and coalesced `TaskArtifactUpdateEvent` chunks.
- HITL pauses map cleanly to `TaskState::InputRequired` with `approvalId`, `toolName`, and `@rev` metadata.

### Calling remote A2A agents (`A2aClient` & `A2aRemoteAgentTool`)

```rust
use relega::agent::{ToolApprovalPolicy, ToolRegistry};
use relega::a2a::A2aClient;

let client = A2aClient::new().with_bearer_token(token);
let billing_tool = client
    .discover_tool(
        "https://billing.example.com",
        "ask_billing_agent",
        ToolApprovalPolicy::AutoApprove,
    )
    .await?;

let tools = ToolRegistry::new().register(billing_tool);
```

`A2aRemoteAgentTool` derives a deterministic `task_id` (`<parent_run_id>:<step_id>`) per `StepJournal` step so restarts never duplicate remote A2A task execution.

See [`crates/agent/tests/agui_sse.rs`](https://github.com/bondiano/relega/blob/main/crates/agent/tests/agui_sse.rs) and [`crates/a2a/tests/a2a_roundtrip.rs`](https://github.com/bondiano/relega/blob/main/crates/a2a/tests/a2a_roundtrip.rs).
