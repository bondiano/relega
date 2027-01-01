---
title: "Durable AI Agents (ReAct, Graphs, Multimodal, Sandbox & HITL)"
description: "Journaled ReAct loops and multi-agent graphs over DurableHost, resilient provider fallback & model routing, multimodal ContentPart + reasoning signatures, #[relega_tool] typed parallel tools, isolated sandboxes, 2-phase SKILL.md, provenance-aware memory, and HITL approval cards."
---

[`relega-agent`](https://github.com/bondiano/relega/blob/main/crates/agent/README.md) turns Relega's durable actor core into a crash-safe AI agent runtime across Telegram, Discord, Slack, and Web. Every LLM call, summarization compaction, tool invocation, handoff, and graph branch is recorded in [`StepJournal`](https://github.com/bondiano/relega/blob/main/crates/storage/src/execution.rs) under a deterministic `step_id`, so a restart can reuse completed steps. An interrupted provider call may still incur charges if its response was never committed.

Enable the agent stack on the umbrella crate:

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["agent-providers"] }
schemars = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
# Individual native HTTP+SSE providers & optional sandboxes:
# features = ["agent-openai"]    # OpenAI, Ollama, and OpenAI-compatible endpoints
# features = ["agent-anthropic"] # Native Anthropic Messages API + thinking + prompt caching
# features = ["agent-gemini"]    # Native Google Gemini REST + SSE + thinking + prompt caching
# features = ["agent-rig"]       # rig-core adapter (20+ LLM providers)
# features = ["sandbox"]         # relega-sandbox ContainerSandbox (Docker/Podman CLI)
# features = ["sandbox-wasm"]    # + WasmSandbox (wasmtime WASI preview1/preview2, Rust >= 1.98)
```

## Architecture at a glance

1. **Deterministic-first (`CalmBridge`):** slash commands, buttons, active strict dialogs, and 0-token `SKILL.md` triggers execute deterministically at **0 LLM tokens**. For free-form text, `CalmBridge` returns a `CalmDecision` (`DispatchCommand`, `StartDialog`, `ActivateSkill`, `AnswerStream`, `Clarify`, or `RunAgentLoop`).
2. **Resilient providers & role routing:** `HttpResilienceConfig` applies connect/request/stream-idle timeouts, jittered exponential backoff, and `Retry-After` handling (`408/429/500/502/503/504/529`) across all LLM, embedding, and voice clients, composed with `ResilientProvider`, `FallbackProvider` (with circuit breaker), and `ModelRouter` (`Primary`, `Summarizer`, `Calm`, `StructuredRetry`).
3. **Durable ReAct & parallel read-only tools (`DurableAgentRunner`):** runs over any [`DurableHost`](/relega/docs/storage/) (`SqliteDurableHost`, `PostgresDurableHost`, `RedisDurableHost`, `MemoryDurableHost`). Consecutive `idempotent && AutoApprove` tool calls execute concurrently via bounded `JoinSet` (`max_parallel_tools`), while mutating, HITL, and handoff calls act as strict ordering barriers and commits always replay in original index order.
4. **Human-in-the-Loop (`HITL`) approval gates:** risky tools declare `ToolApprovalPolicy::RequireApproval` and receive a `!Sync` [`Grant<ToolApproved>`](/relega/docs/dependency-injection/) capability proof only after authorized human approval.
5. **Multimodal, reasoning & prompt caching:** `ChatMessage` carries `Vec<ContentPart>` (`Text`, reference-first `Media { media }`, `Reasoning { text, signature }`). Raw attachments stay out of `StepJournal` via pluggable `BlobStore` + lazy `MediaResolver`. `AgentBudget` tracks `cached_input_tokens` and `reasoning_tokens` (`max_reasoning_tokens`).
6. **Sandboxes, 2-phase `SKILL.md` & provenance memory:** `relega-sandbox` isolates code execution in hardened containers or WASI; `SkillCatalog` injects only YAML frontmatter metadata into the system prompt and loads skill bodies lazily through `LoadSkillTool`; `MemoryProvenance` excludes `ExternalUntrusted` chunks from RAG by default and wraps opt-in untrusted recall in `<untrusted_memory>` filtered by `PromptInjectionGuardrail`.
7. **Durable multi-agent graphs (`relega_agent::graph`):** compose `Agent`, `RustFn`, `HumanGate`, `Parallel`, and `MapReduce` nodes with `Sequential`, `Conditional`, and memoized `LlmRouter` edges, including full HITL suspend/resume across parallel and map-reduce branches.

## Typed tools (`#[relega_tool]`), `register_typed` & parallel batching

Define tools directly from Rust types using the zero-dependency `#[relega_tool]` macro or `ToolRegistry::register_typed` / `register_typed_hitl` (`Args: DeserializeOwned + JsonSchema`):

```rust
use relega::agent::{ToolApproved, ToolContext, ToolError, ToolOutput, ToolRegistry, relega_tool};
use relega::core::router::Grant;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, JsonSchema)]
struct LookupArgs {
    order_id: String,
}

#[relega_tool(
    crate = relega::agent,
    name = "lookup_order",
    description = "Look up an order status by ID",
    idempotent = true,
    approval = "auto"
)]
async fn lookup_order(args: LookupArgs, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(json!({ "order_id": args.order_id, "status": "shipped" })))
}

#[derive(Deserialize, JsonSchema)]
struct RefundArgs {
    order_id: String,
    amount_cents: u64,
}

#[relega_tool(
    crate = relega::agent,
    name = "refund_order",
    description = "Issue a customer refund",
    idempotent = false,
    approval = "self_user",
    allow_edit_args = true
)]
async fn refund_order(
    args: RefundArgs,
    _ctx: &ToolContext,
    _grant: Grant<ToolApproved>,
) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(json!({ "refunded": args.order_id, "amount_cents": args.amount_cents })))
}

fn order_tools() -> ToolRegistry {
    ToolRegistry::new()
        .register(LookupOrderTool::new())
        .register(RefundOrderTool::new())
}
```

Stateful tools bind shared dependencies with `#[relega_tool(state = MyDeps, ...)]` (passing `Arc<MyDeps>`), and the macro rejects `approval = "auto"` combined with `Grant<ToolApproved>` at compile time.

When the LLM requests multiple tools in one turn, `DurableAgentRunner` partitions them into barrier batches: consecutive read-only (`idempotent && AutoApprove`) calls run concurrently through a `JoinSet` bounded by `max_parallel_tools` (default `8`) with per-tool `tool_timeout_ms` and isolated error capture (`ChatMessage::Tool { is_error: true }`), then commit to `StepJournal` and `AgentMemory` in deterministic index order.

### How HITL approval works end to end

- **Authorization at click time:** `ApprovalTarget` supports `SelfUser`, `ChannelPeer`, `LinkedAccount`, and `RoleGroup`. Unauthorized taps are rejected before mutating state.
- **`@rev`-fenced `OmniScreen` card:** the paused run renders `[Approve]`, `[Edit Args]`, and `[Reject]` across Telegram, Discord Components V2, Slack Block Kit, and Web.
- **Argument editing with JSON Schema validation:** clicking **Edit Args** opens a native `OmniForm` (Discord Modal V2, Slack `views.open` modal, or Telegram step-form), revalidates edited JSON against the tool's `ToolSchema`, records a structured `compute_args_diff` audit trail, and resumes execution with the validated payload.
- **Durable timeouts:** an atomic `ScheduleOp` timeout auto-rejects expired approvals and updates the card even across process restarts.
- **Fail-closed non-idempotent side effects:** if a process crashes mid-tool on an `idempotent = false` tool, the step stays `StepStatus::Unknown` until reconciled via `relega-inspect` / `relega-observer` instead of silently re-running.

## HTTP resilience, `FallbackProvider` & `ModelRouter`

Every HTTP client in `relega-agent` and `relega-voice` configures explicit `connect_timeout`, `request_timeout`, and `stream_idle_timeout` via `HttpResilienceConfig` plus bounded jittered exponential backoff with `Retry-After` parsing on transient errors (`408`, `429`, `500`, `502`, `503`, `504`, `529`):

- **`ResilientProvider`:** wraps any `LlmProvider` with retry policies; during SSE streaming (`stream_complete_to`), retries happen strictly **before the first emitted token**, returning `ProviderError::StreamInterrupted` after streaming starts so users never receive duplicated prefixes.
- **`FallbackProvider`:** chains ordered providers with a `CircuitBreakerConfig` (closed -> open -> half-open). Fails over on `429`, `5xx`, timeouts, and transport failures, while surfacing client/auth errors (`400`, `401`, `403`) immediately without masking misconfiguration.
- **`ModelRouter`:** selects distinct providers/models per `ModelRole` (`Primary`, `Summarizer`, `Calm`, `StructuredRetry`) so cheap fast models handle compaction and routing while frontier models handle complex tool reasoning.

## Multimodal `ChatMessage`, Thinking/Reasoning & Prompt Caching

`ChatMessage::User` stores `parts: Vec<ContentPart>`. `ChatMessage::Assistant` keeps `content: Option<String>` and `reasoning: Vec<ContentPart>` separately.

- `ContentPart::Text { text }`
- `ContentPart::Media { media }` with reference-first variants: `Url`, `BlobRef { kind, blob }`, `ChannelFile { kind, channel, file_id, mime_type }`, and bounded `InlineBase64` (default cap `256 KiB`).
- `ContentPart::Reasoning { text, signature }` preserving opaque provider thinking signatures across multi-turn Anthropic and Gemini tool loops.

To keep bot tokens and raw binary payloads out of `StepJournal`, incoming `OmniAttachment` items convert to `MediaRef::ChannelFile` / `BlobRef` via `start_or_resume_parts` or `start_or_resume_with_media`, and `MediaResolver` lazily fetches bytes (capped by `max_attachment_bytes`, default `20 MiB`) and caches them in a pluggable `BlobStore` (`MemoryBlobStore` or `KvBlobStore<S>` with SHA-256 verification) only when an actual LLM request runs.

Configure prompt caching uniformly across OpenAI, Anthropic, and Gemini via `PromptCachePolicy`, and bound token spend with `TokenUsage::{cached_input_tokens, reasoning_tokens}` and `AgentBudget::max_reasoning_tokens`.

## Isolated Sandboxes, 2-phase `SKILL.md` & Provenance-Aware Memory

- **`relega-sandbox`:** provides a unified `SandboxBackend` with `ContainerSandbox` (Docker/Podman CLI with `--network=none`, `--read-only`, CPU/RAM/PID/timeout caps, explicit RO/RW mounts, and forced cleanup on timeout) and `WasmSandbox` (`wasmtime` WASI preview1/preview2 CLI modules with fuel, memory limits, and preopened RO directories). `SandboxAgentTool` enforces fail-closed HITL (`Grant<ToolApproved>`) and `idempotent = false` whenever network access or writable mounts are requested.
- **2-phase `SKILL.md` loading (`SkillCatalog` + `LoadSkillTool`):** scans skill directories, injects only compact YAML frontmatter catalogs into the system prompt, and loads full skill bodies/reference files on demand via the read-only `load_skill` tool (with strict path-traversal guards and zero tool-privilege escalation) or 0-token `CalmBridge::with_skills` triggers.
- **`MemoryProvenance` against memory poisoning:** `MemoryEntry` records `MemoryProvenance::{System, Owner, User, ToolOutput, ExternalUntrusted}` in SQLite and PostgreSQL (`SqliteMemoryStore`, `PostgresMemoryStore`), filtering pre-RRF in SQL. By default, `ExternalUntrusted` chunks are excluded from RAG recall; opting in via `allow_untrusted = true` wraps untrusted fragments in `<untrusted_memory source="...">...</untrusted_memory>` and scrubs them through `PromptInjectionGuardrail`.

## Durable Multi-Agent Graphs (`relega_agent::graph`)

Build typed, crash-safe multi-agent pipelines over `DurableHost`, `StepJournal`, and `Awakeable` with `GraphBuilder<S>` and `GraphRunner<S, H>`:

- **Node types:** `Agent` (via `GraphAgentBridge`), `RustFn` (deterministic, 0 tokens), `HumanGate` (`Awakeable`), `Parallel` (true concurrent `JoinSet` fan-out with deterministic merge into `S`), and `MapReduce` (dynamic fan-out over a collection + deterministic reducer).
- **Edge routing:** `Sequential`, `Conditional` (Rust predicate), and memoized `LlmRouter`, protected against infinite loops by `max_node_visits`.
- **HITL inside `Parallel` & `MapReduce`:** completed branches persist immediately in `StepJournal` while blocked branches pause in `GraphOutcome::AwaitingApproval` with the exact list of per-branch `GraphPendingApproval` items. Once all approvals resolve, the graph replays completed branches from the journal without re-running them and merges all outputs deterministically into `S`.

## LLM providers & live SSE streaming

`LlmProvider` supports both buffered `complete()` and incremental SSE streaming (`stream_complete_to`). `DurableAgentRunner` streams coalesced [`OmniStreamFrame`](https://github.com/bondiano/relega/blob/main/crates/omni/src/stream.rs) deltas live to any attached `AgentStreamSink` (`ChannelStreamSink`) while committing the full `LlmResponse` (text + reasoning + `tool_calls` + token usage) atomically into `StepJournal` at stream completion before invoking tools.

| Adapter | Feature flag | Covers |
| --- | --- | --- |
| `OpenAiCompatProvider` | `openai-compat` (`agent-openai`) | OpenAI, Ollama (`OpenAiCompatProvider::ollama_local()`), and any OpenAI-compatible endpoint (multimodal, reasoning, prompt caching, JSON + SSE) |
| `AnthropicProvider` | `anthropic` (`agent-anthropic`) | Native Anthropic Messages API (`/v1/messages`), multimodal blocks, thinking + opaque signatures, `tool_use`, SSE, `PromptCachePolicy` |
| `GeminiProvider` | `gemini` (`agent-gemini`) | Native Google Gemini (`:generateContent` / `:streamGenerateContent?alt=sse`), multimodal parts, thought signatures, `functionCall`, `PromptCachePolicy`, `x-goog-api-key` |
| `RigCompletionProvider` | `rig` (`agent-rig`) | Any `rig-core` completion model (20+ providers) |

## Multi-agent handoffs, structured output & guardrails

- **In-session handoffs (`HandoffTarget`):** register specialist agents with `.with_handoff(HandoffTarget::new("billing", ...).with_model(...).with_tools(...))`. Relega synthesizes a `transfer_to_<specialist>` tool, journals each transfer (`handoff:<iter>:<id>`), switches system prompt, model, and tools while preserving memory, and guards against ping-pong loops via `max_handoffs`.
- **Durable sub-agent delegation (`SubAgentTool`):** wrap another `DurableAgentRunner` as an `AgentTool` running under its own deterministic child actor key (`<parent_run_id>:sub:<step_id>`) and `StepJournal` so completed child steps can be reused.
- **Typed structured output (`run_structured<T>`):** derive JSON Schema automatically with `schemars::JsonSchema` (`StructuredOutputSpec::for_type::<T>(...)`). Malformed JSON or schema violations trigger journaled corrective retries (optionally routed to `ModelRole::StructuredRetry`) up to `max_retries` before returning typed `AgentOutput<T>`.
- **Three-stage guardrails (`GuardrailPipeline`):** compose `InputGuardrail`, `ToolGuardrail`, and `OutputGuardrail` checks with built-in `PiiRedactionGuardrail`, `PromptInjectionGuardrail`, and `ToolPolicyGuardrail`. Blocked turns fail closed with `AgentTurnOutcome::GuardrailBlocked` and record audit traces in `StepJournal`.

## Offline testing, Agent Evals & Time-Travel Replay

- **Deterministic offline tests (`relega-testing`):** use `ScriptedLlm` and `agent_conversation()` (`crates/testing/src/agent.rs`) to script multi-step tool calls, HITL approve/edit/reject flows, budget violations, and restarts with zero API keys or network traffic.
- **Declarative Agent Evals (`EvalSuite`, `EvalDataset`, `LlmEvalJudge`):** load JSON evaluation datasets (`EvalDataset::from_json_str`), assert expected/forbidden tools, HITL triggers, guardrail blocks, answer substrings, step/token/cost budgets, and optionally score rubrics with `LlmEvalJudge` before exporting CI-ready JSON or Markdown scorecards.
- **Time-Travel Fork & Replay (`fork_from_step`):** clone any persisted run into a new immutable branch `run_id` preserving `StepJournal` entries `0..=up_to_step` (with optional prompt or tool-output overrides) and replay from `up_to_step + 1` with zero duplicate LLM or tool executions for kept steps.
- **Live TUI screen `7:Agents`:** attach `AgentInspectAdapter` (`inspect` feature) via `InspectHost::with_agent(...)` to inspect active runs, ReAct step traces, budget gauges, MCP server health, approve/reject HITL gates (`a` / `x`), and trigger Time-Travel Fork/Replay (`f`) directly from `relega-observer`.

Run the full zero-key showcase locally:

```sh
cargo run -p relega-agent-example
# In a second terminal:
cargo run -p relega-observer -- --url http://127.0.0.1:9091 --screen agents
```

See also [Bidirectional MCP](/relega/docs/mcp/), [OpenTelemetry & `gen_ai.*`](/relega/docs/otel/), and [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md).
