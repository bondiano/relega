---
title: "Durable AI Agents (ReAct, HITL & CALM)"
description: "Journaled ReAct agent loops over DurableHost, cross-channel Human-in-the-Loop approval cards with !Sync Grant<ToolApproved>, Rasa CALM deterministic-first routing, budgets, and memory."
---

[`relega-agent`](https://github.com/bondiano/relega/blob/main/crates/agent/README.md) turns Relega's durable actor core into a crash-safe AI agent runtime across Telegram, Discord, and Web. Every LLM call, summarization compaction, and tool invocation is recorded in [`StepJournal`](https://github.com/bondiano/relega/blob/main/crates/storage/src/execution.rs) under a deterministic `step_id`, so process restarts never burn duplicate LLM tokens or re-execute non-idempotent side effects.

Enable the agent stack on the umbrella crate:

```toml
[dependencies]
relega = { version = "0.1", features = ["agent-providers"] }
# Or enable individual native HTTP+SSE providers:
# features = ["agent-openai"]    # OpenAI, Ollama, vLLM, llama.cpp
# features = ["agent-anthropic"] # Native Anthropic Messages API + prompt caching
# features = ["agent-gemini"]    # Native Google Gemini REST + SSE
# features = ["agent-rig"]       # rig-core adapter (20+ LLM providers)
```

## Architecture at a glance

1. **Deterministic-first (`CalmBridge`):** slash commands, buttons, and active strict dialogs execute deterministically at **0 LLM tokens**. Free-form user text is routed to `CalmPlanner`, which chooses among `DispatchCommand`, `StartDialog`, `AnswerStream`, `Clarify`, or `RunAgentLoop`.
2. **Durable ReAct loop (`DurableAgentRunner`):** runs over any [`DurableHost`](/relega/docs/storage/) (`SqliteDurableHost`, `PostgresDurableHost`, `MemoryDurableHost`). Completed `llm:<iter>`, `summary:<epoch>`, and `tool:<iter>:<idx>:<name>` entries replay straight from storage on restart.
3. **Human-in-the-Loop (`HITL`) approval gates:** risky tools declare `ToolApprovalPolicy::RequireApproval` and receive a `!Sync` [`Grant<ToolApproved>`](/relega/docs/dependency-injection/) capability proof only after authorized human approval.
4. **Budgets & durable hybrid memory:** [`AgentBudget`](https://github.com/bondiano/relega/blob/main/crates/agent/src/budget.rs) bounds steps, input/output tokens, microdollar cost, wall time, and repeated identical tool calls. [`AgentMemory`](https://github.com/bondiano/relega/blob/main/crates/agent/src/memory.rs) supports `SlidingWindow` and durable `WindowWithSummary` compaction, while long-term retrieval plugs into [`SqliteMemoryStore`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/memory.rs) (SQLite FTS5 + dense cosine / `sqlite-vec` `vec0` + RRF) or [`PostgresMemoryStore`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/memory.rs) (`tsvector` GIN + `pgvector` `<=>` / cosine fallback + RRF) with `OpenAiCompatEmbedder` or `GeminiEmbedder`.

## Registering tools & one-line HITL approval

Tools are registered on `ToolRegistry` via `register`, `register_fn`, or `register_hitl`:

```rust
use std::sync::Arc;
use relega::agent::{
    AgentConfig, ApprovalTarget, DurableAgentRunner, OpenAiCompatProvider,
    ToolApprovalPolicy, ToolOutput, ToolRegistry, ToolSchema,
};
use serde_json::json;

let tools = ToolRegistry::new()
    .register_fn(
        ToolSchema::read_only(
            "lookup_order",
            "Look up an order status by ID",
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
            "Issue a customer refund",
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
            // `_grant: Grant<ToolApproved>` proves an authorized human approved these exact args.
            Ok(ToolOutput::json(json!({ "refunded": args })))
        },
    );
```

### How HITL approval works end to end

- **Authorization at click time:** `ApprovalTarget` supports `SelfUser`, `ChannelPeer`, `LinkedAccount`, and `RoleGroup`. Unauthorized taps are rejected before mutating state.
- **`@rev`-fenced `OmniScreen` card:** the paused run renders `[Approve]`, `[Edit Args]`, and `[Reject]` across Telegram, Discord Components V2, and Web.
- **Argument editing with JSON Schema validation:** clicking **Edit Args** opens a native `OmniForm` (Discord Modal V2 or Telegram step-form), revalidates edited JSON against the tool's `ToolSchema`, records a structured `compute_args_diff` audit trail, and resumes execution with the validated payload.
- **Durable timeouts:** an atomic `ScheduleOp` timeout auto-rejects expired approvals and updates the card even across process restarts.
- **Fail-closed non-idempotent side effects:** if a process crashes mid-tool on an `idempotent = false` tool, the step stays `StepStatus::Unknown` until reconciled via `relega-inspect` / `relega-observer` instead of silently re-running.

## Rasa CALM deterministic-first routing (`CalmBridge`)

`CalmBridge` keeps structured UX fast, predictable, and free of LLM latency or hallucinations:

- Slash commands (`/status`, `/help`) and dialog button actions bypass the LLM completely (**0 tokens**).
- Free-form text passes through `CalmPlanner`, which returns a typed `CalmDecision`:
  - `DispatchCommand`: invoke a registered deterministic command.
  - `StartDialog`: launch a declared `CalmDialogSpec` live dialog.
  - `AnswerStream`: stream a read-only conversational answer (`OmniReply::Stream`).
  - `Clarify`: render disambiguation buttons when intent is ambiguous.
  - `RunAgentLoop`: escalate to `DurableAgentRunner` when multi-step tool reasoning is needed.

## LLM providers & live SSE streaming

`LlmProvider` supports both buffered `complete()` and incremental SSE streaming (`stream_complete_to`). `DurableAgentRunner` streams coalesced [`OmniStreamFrame`](https://github.com/bondiano/relega/blob/main/crates/omni/src/stream.rs) deltas live to any attached `AgentStreamSink` (`ChannelStreamSink`) while committing the full `LlmResponse` (text + `tool_calls` + token usage) atomically into `StepJournal` at stream completion before invoking tools. Convert completed turns directly into `OmniReply::Stream` via `outcome.to_omni_reply(...)` for Telegram `sendMessageDraft`, Discord edit-streams, and WebSockets.

| Adapter | Feature flag | Covers |
| --- | --- | --- |
| `OpenAiCompatProvider` | `openai-compat` (`agent-openai`) | OpenAI, Ollama (`OpenAiCompatProvider::ollama_local()`), vLLM, llama.cpp, LiteLLM, OpenRouter (JSON + real SSE streaming) |
| `AnthropicProvider` | `anthropic` (`agent-anthropic`) | Native Anthropic Messages API (`/v1/messages`), `tool_use`, incremental SSE (`content_block_delta`), optional ephemeral prompt caching |
| `GeminiProvider` | `gemini` (`agent-gemini`) | Native Google Gemini (`:generateContent` / `:streamGenerateContent?alt=sse`), `functionCall`, header-based `x-goog-api-key` auth |
| `RigCompletionProvider` | `rig` (`agent-rig`) | Any `rig-core` completion model (20+ providers) |

## Multi-agent handoffs, structured output & guardrails

- **In-session handoffs (`HandoffTarget`):** register specialist agents with `.with_handoff(HandoffTarget::new("billing", ...).with_model(...).with_tools(...))`. Relega synthesizes a `transfer_to_<specialist>` tool, journals each transfer (`handoff:<iter>:<id>`), switches system prompt, model, and tools while preserving memory, and guards against ping-pong loops via `max_handoffs`.
- **Durable sub-agent delegation (`SubAgentTool`):** wrap another `DurableAgentRunner` as an `AgentTool` running under its own deterministic child actor key (`<parent_run_id>:sub:<step_id>`) and `StepJournal` so crashes never duplicate child token spend.
- **Typed structured output (`run_structured<T>`):** derive JSON Schema automatically with `schemars::JsonSchema` (`StructuredOutputSpec::for_type::<T>(...)`). Malformed JSON or schema violations trigger journaled corrective retries up to `max_retries` before returning typed `AgentOutput<T>`.
- **Three-stage guardrails (`GuardrailPipeline`):** compose `InputGuardrail`, `ToolGuardrail`, and `OutputGuardrail` checks with built-in `PiiRedactionGuardrail` (emails, JWTs, API keys, phones, Luhn-checked cards), `PromptInjectionGuardrail`, and `ToolPolicyGuardrail` (allowlist/denylist/size cap). Blocked turns fail closed with `AgentTurnOutcome::GuardrailBlocked` and record audit traces in `StepJournal`.

## Offline testing, Agent Evals & Time-Travel Replay

- **Deterministic offline tests (`relega-testing`):** use `ScriptedLlm` and `agent_conversation()` (`crates/testing/src/agent.rs`) to script multi-step tool calls, HITL approve/edit/reject flows, budget violations, and restarts with zero API keys or network traffic.
- **Declarative Agent Evals (`EvalSuite`, `EvalDataset`, `LlmEvalJudge`):** load JSON evaluation datasets (`EvalDataset::from_json_str`), assert expected/forbidden tools, HITL triggers, guardrail blocks, answer substrings, step/token/cost budgets, and optionally score rubrics with `LlmEvalJudge` before exporting CI-ready JSON or Markdown scorecards (`EvalReport::to_json_pretty` / `to_markdown`).
- **Time-Travel Fork & Replay (`fork_from_step`):** clone any persisted run into a new immutable branch `run_id` preserving `StepJournal` entries `0..=up_to_step` (with optional prompt or tool-output overrides) and replay from `up_to_step + 1` with zero duplicate LLM or tool executions for kept steps. Available programmatically via `DurableAgentRunner::fork_from_step`, over HTTP (`POST /_relega/agents/{run_id}/fork` when `allow_mutations = true`), and directly from `relega-observer` (`7:Agents` -> `f`).
- **Real OS crash verification:** see [`examples/agent/tests/sqlite_os_crash_recovery.rs`](https://github.com/bondiano/relega/blob/main/examples/agent/tests/sqlite_os_crash_recovery.rs) for child-process `abort()` recovery tests proving zero duplicate token spend.
- **Live TUI screen `7:Agents`:** attach `AgentInspectAdapter` (`inspect` feature) via `InspectHost::with_agent(...)` to inspect active runs, ReAct step traces, budget gauges, MCP server health, approve/reject HITL gates (`a` / `x`), and trigger Time-Travel Fork/Replay (`f`) directly from `relega-observer`.

Run the full zero-key showcase locally:

```sh
cargo run -p relega-agent-example
# In a second terminal:
cargo run -p relega-observer -- --url http://127.0.0.1:9091 --screen agents
```

See also [Bidirectional MCP](/relega/docs/mcp/), [OpenTelemetry & `gen_ai.*`](/relega/docs/otel/), and [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md).
