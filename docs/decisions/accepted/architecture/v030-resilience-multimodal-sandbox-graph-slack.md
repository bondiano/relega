# v0.3.0 Pipelined Long Polling, LLM Resilience, Multimodal & Typed Parallel Tools, Sandboxed Execution, Multi-Agent Graphs, Open Omni Channels (`relega-slack`), and Deploy Kits

**Status — accepted.** [All decisions](../../README.md) · [Long polling](polling.md) · [Durable omni-channel & agent platform](durable-omni-agents-platform.md)

## Problem

Relega v0.2.0 established durable `ReAct` agents, bidirectional MCP, A2A, AG-UI, pure-Rust voice, and multi-channel Telegram/Discord/Web execution. Production deployments and head-to-head framework benchmarks exposed eight concrete gaps:

1. **Long-polling throughput ceiling:** `relega-tokio::Polling` always waited for the current batch to finish (plus a 10 ms inter-batch delay), yielding ~8k rps on loopback compared to 40k–53k rps in pipelined frameworks. Operators needed explicit opt-in pipelined modes with bounded in-flight windows and contiguous completion watermarks without sacrificing the safe default.
2. **Bare HTTP clients without timeouts, retries, or failover:** `OpenAiCompatProvider`, `AnthropicProvider`, `GeminiProvider`, embedders, and HTTP STT/TTS clients in `relega-voice` constructed bare `reqwest::Client::new()` instances without connect/request/stream-idle timeouts, exponential backoff + jitter + `Retry-After` handling on `429/500/502/503/529`, pre-first-token streaming retry safety, multi-provider circuit-breaking failover, or cost-aware role routing (`Summarizer`, `Calm`, `StructuredRetry`).
3. **Text-only `ChatMessage` and partial caching/reasoning support:** `ChatMessage::User` held only `String`, preventing direct image/PDF/audio inspection from Telegram/Discord/Slack/Web attachments; extended thinking/reasoning blocks (and their opaque signatures) were dropped; and prompt caching only covered Anthropic's system prompt without unified `cached_input_tokens` / `reasoning_tokens` budget tracking.
4. **Manual JSON tool plumbing and strictly sequential tool loops:** Writing `AgentTool` schemas and decoding `serde_json::Value` arguments by hand was error-prone, and `DurableAgentRunner` ran independent read-only tool calls strictly one by one.
5. **No isolated code execution sandbox, progressive `SKILL.md` playbooks, or memory provenance:** Autonomous agents lacked a hardened execution sandbox (Docker/Podman CLI or embedded WASI), 2-phase `SKILL.md` loading without prompt bloat, and trust-level metadata (`MemoryProvenance`) protecting RAG prompts from untrusted memory poisoning.
6. **No declarative multi-agent DAG/workflow composer:** Composing multi-agent pipelines (`Sequential`, concurrent `Parallel` fan-out/fan-in, `Conditional` / `LlmRouter`, `HumanGate`, `MapReduce`) with partial completion and HITL suspension inside parallel branches required manual glue over `DurableHost`.
7. **Closed `OmniChannel` enum prevented external channel adapters:** Adding Slack, WhatsApp, or Matrix required modifying `relega-omni`'s core enum rather than implementing an open channel contract in independent crates.
8. **Static IP-only cluster seeds and missing deployment kits:** `relega-cluster-net` accepted only `SocketAddr` seeds (breaking when Kubernetes StatefulSet pods restart with new IPs), and `relega new` did not emit production Docker, Docker Compose, or Helm/Kubernetes manifests.

## Decision

All eight capabilities ship together in **Relega v0.3.0** as one coordinated major-feature release (bumping the entire workspace to `0.3.0` and `AGENT_RUN_SCHEMA_VERSION` to `2` with clean breaking improvements where required), while preserving `#![forbid(unsafe_code)]`, `#![no_std]` in `relega-core`, zero dependencies in `relega-macros`, and strict profile isolation in `xtask/src/graph.rs`.

### 1. Explicit `PollingAckMode` (`crates/tokio/`)
- `PollingAckMode::{OnCompleteBarrier (default), DurablePipelined { max_in_flight }, InMemoryPipelined { max_in_flight }}` exposes exact crash-safety vs throughput tradeoffs.
- `CompletedPrefixTracker` tracks contiguous completion watermarks in `Progress::{completed_offset, in_flight}` and `Running::{completed_offset, in_flight}` while bounding overlapping batches via a `Semaphore(max_in_flight)` and removing the 10 ms default sleep on non-empty batches in pipelined modes.

### 2. Unified HTTP Resilience, `FallbackProvider`, and `ModelRouter` (`crates/agent/`, `crates/voice/`)
- `HttpResilienceConfig` configures connect, request, and stream-idle timeouts, retry counts, bounded jittered exponential backoff, and `Retry-After` parsing across all three native LLM providers, both embedders, and all four HTTP STT/TTS clients in `relega-voice`.
- `ResilientProvider` enforces **pre-first-token** streaming retry safety (post-first-token failures return `ProviderError::StreamInterrupted` immediately without duplicating streamed text).
- `FallbackProvider` adds per-provider circuit breakers failing over strictly on transient errors (`429/5xx/529/timeout/transport`) and never on `400/401/403`.
- `ModelRouter` dispatches `Primary`, `Summarizer`, `Calm`, and `StructuredRetry` roles to cost-appropriate models across `DurableAgentRunner` and `CalmBridge`.

### 3. Reference-First Multimodal `ChatMessage`, Thinking Blocks & Prompt Caching (`crates/storage/`, `crates/agent/`)
- `ChatMessage::User` carries `Vec<ContentPart>` (`Text`, `Media(MediaRef)`, `Reasoning { text, signature }`).
- `MediaRef` is reference-first (`Url`, `BlobRef`, `ChannelFile`, or inline base64 capped at 256 KiB). `relega-storage` adds object-safe `BlobStore` (`MemoryBlobStore`, `KvBlobStore<S>` with SHA-256 verification), and `MediaResolver` ingests `OmniAttachment` without storing raw bytes or channel tokens in `StepJournal`, materializing media lazily right before provider encoding.
- `PromptCachePolicy`, `ContentPart::Reasoning` (preserving Anthropic `signature` and Gemini `thoughtSignature`), and `TokenUsage` / `AgentBudget` (`cached_input_tokens`, `reasoning_tokens`, `max_reasoning_tokens`) work consistently across OpenAI, Anthropic, and Gemini.

### 4. Typed Tools (`#[relega_tool]` + `register_typed`) & Barrier-Batched Parallel Tool Calls (`crates/macros/`, `crates/agent/`)
- Zero-dep `#[relega_tool(...)]` in `relega-macros` (re-exported by `relega-agent`) generates `AgentTool` adapters for stateless, stateful (`state = MyDeps`), and HITL (`Grant<ToolApproved>`) async functions with compile-time rejection of `approval = "auto"` + `Grant`. `ToolRegistry::register_typed` and `register_typed_hitl` provide the closure equivalents.
- `DurableAgentRunner` groups consecutive `idempotent && AutoApprove` non-handoff tool calls into a bounded `JoinSet` (`max_parallel_tools = 8`, per-tool `tool_timeout_ms = 30_000`) with per-tool error isolation and deterministic index-ordered commits into `StepJournal` and `AgentMemory`. Any non-idempotent, HITL, or handoff call forms a strict ordering barrier.

### 5. Isolated Sandbox (`relega-sandbox`), 2-Phase `SKILL.md` & `MemoryProvenance` (`crates/sandbox/`, `crates/storage/`, `crates/sqlite/`, `crates/postgres/`, `crates/agent/`)
- New opt-in crate `relega-sandbox` defines `SandboxBackend` with feature-gated `ContainerSandbox` (hardened Docker/Podman CLI: `--network=none`, `--read-only`, `--cap-drop=ALL`, CPU/RAM/PID/timeout caps) and `WasmSandbox` (`wasmtime 47.0.4` + `wasmtime-wasi` WASI preview1/preview2 with fuel, `StoreLimits`, epoch timeout interruption, and virtual RO/RW mounts). `SandboxAgentTool` gates any network or RW policy fail-closed behind HITL `Grant<ToolApproved>` and `idempotent = false`.
- `SkillCatalog` + `LoadSkillTool` implement 2-phase `SKILL.md` loading (frontmatter catalog in Phase-1 prompt, full body + path-traversal-guarded companion files loaded via `load_skill` or deterministic `CalmBridge` triggers in Phase 2, with strict non-escalation).
- `MemoryProvenance` (`System`, `Owner`, `User`, `ToolOutput`, `ExternalUntrusted`) + `MemorySearchFilter` are enforced inside SQL `WHERE` clauses before RRF in `SqliteMemoryStore` and `PostgresMemoryStore`. `ExternalUntrusted` is excluded by default; opt-in retrieval wraps entries in `<untrusted_memory source="...">...</untrusted_memory>` and filters prompt-injection patterns via `PromptInjectionGuardrail`.

### 6. Declarative Durable Multi-Agent Graphs (`relega_agent::graph`)
- `GraphBuilder<S>` and `GraphRunner<S, H>` compose `Agent`, `RustFn`, `HumanGate`, `Parallel`, and `MapReduce` nodes with `Sequential`, `Conditional`, and memoized `LlmRouter` edges over `DurableHost` + `StepJournal` + `AwakeableRegistry`, guarded by `max_node_visits`.
- Completed branches inside `Parallel` and `MapReduce` persist immediately to `StepJournal` and never re-execute when sibling branches pause on HITL approval and later resume.

### 7. Open `OmniChannel` (`ChannelId`) & Native `relega-slack` (`crates/omni/`, `crates/slack/`)
- `ChannelId(Cow<'static, str>)` (`OmniChannel` alias), unified `ChannelUserId`, extensible `ChannelOptions` (`ChannelOptionExt`), and `OmniChannelAdapter` + `ChannelCapabilities` open `relega-omni` to external channel crates (including future `relega-whatsapp` and `relega-matrix`) with automatic screen degradation.
- New crate `relega-slack` delivers Slack Web API, Block Kit, Modals, Events API (Axum HMAC-SHA256 `X-Slack-Signature` + replay window), Socket Mode WebSocket runner, and `SlackChannelAdapter` with coalesced `chat.postMessage` + `chat.update` streaming and optional `assistant.threads.setStatus`.

### 8. Kubernetes DNS Seed Discovery & Deploy Kits (`crates/cluster-net/`, `deploy/`, `crates/cli/`)
- `SeedEndpoint::{Addr, HostPort}` + `HostResolver` / `TokioHostResolver` add startup retry resolution, periodic IP refresh, and stale peer-connection eviction when StatefulSet pod IPs rotate.
- `deploy/` provides reference multi-stage `Dockerfile`, `docker-compose.yml` (Postgres + Valkey + Jaeger OTLP + Prometheus + Grafana), and a linted Helm v3 chart (`deploy/helm/relega/`) with headless Service DNS discovery, `/healthz` + `/readyz` probes, and `preStop` `/_relega/cluster/drain`. `relega new --deploy docker|compose|k8s|all` scaffolds tailored kits directly.

## Alternatives Considered

- **Inline base64 inside `StepJournal` snapshots:** rejected because multi-megabyte photos/PDFs bloat durable actor snapshots and WAL logs, and embedding channel download URLs risks leaking bot credentials into durable storage. Reference-first `MediaRef` + `BlobStore` + lazy `MediaResolver` keeps snapshots compact and secret-free.
- **Separate `relega-flow-graph` crate instead of `relega_agent::graph`:** rejected because multi-agent DAG nodes directly bridge `DurableAgentRunner`, `LlmProvider`, `PendingApproval`, and `DurableHost`; keeping `graph` inside `relega-agent` avoids circular crates and extra boilerplate.
- **Adding `syn`/`quote` to `relega-macros` for `#[relega_tool]`:** rejected to preserve zero-dependency fast proc-macro compilation across the workspace.

## Consequences

- Clean `0.3.0` API surface across 45 publishable crates (`relega-slack` and `relega-sandbox` added; `xtask/src/graph.rs` guarantees zero leakage of `wasmtime` or Slack deps into minimal/Telegram/Discord/core builds).
- `deny.toml` allows `Apache-2.0 WITH LLVM-exception` solely for audited optional `wasmtime` dependencies while keeping `relega-core` `#![no_std]` and workspace `#![forbid(unsafe_code)]`.
- Long-polling deployments can opt into `InMemoryPipelined` or `DurablePipelined` for multi-x throughput while preserving crash-safe `OnCompleteBarrier` as the safe default.
