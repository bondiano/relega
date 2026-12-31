# Changelog

All notable changes to the Relega workspace are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and all publishable workspace crates follow a lockstep version (`0.4.0`).

## [0.4.0] - 2026-12-31

### Added

#### 1. Pipelined Multi-Paxos Core, `ReadIndex`, `AtomicBatch`, DLQ & Consensus Delivery Claims (`relega-cluster`)
- **Pipelined Multi-Paxos (`LogReplica` & `Replica`):** Sliding pipeline window (`ReplicaConfig::pipeline_window`, default `32`), unique `ProposalId(Worker, u64)` matching (eliminating historical-`Learn` false completions), steady-state leader tracking, `TransferLeadership`, and non-blocking per-target liveness probes.
- **Clock-free quorum `ReadIndex` & opt-in `LeaderLease`:** Linearizable quorum reads (`p99 = 0.48 ms` on loopback, `0` WAL writes, `0` `fsync`) plus opt-in `LeaderLease` (`p99 = 0.05 ms`, `44,360 ops/s`) anchored at `last_slot().max(last_steady_slot)`.
- **Safety, DLQ & replicated delivery claims:** Enforced `Command::is_batchable()` across `Replica`, `Machine`, and `codec`; added all-or-nothing intra-shard `Command::AtomicBatch`, `ExhaustedPolicy::{Pause, AutoDeadLetter}` with `DeadLetterHead`/`ResetAttempts`/`ReplayDeadLetter`, consensus-replicated non-idempotent delivery commands (`ClaimIntent`, `ReleaseIntentClaim`, `MarkIntentUnknown`, `ReconcileIntent`), and monotonic `WalDelta::ReplaceImage` guards — while keeping `#![no_std]` + `alloc`, **0 dependencies**, and ESP32 cross-compilation intact.

#### 2. Hardened Binary Wire v3, mTLS 1.3 Hot Rotation, Active SWIM & Group-Commit WAL (`relega-cluster-net`)
- **Compact binary Wire v3 (`RLNW` v3) & rolling upgrades:** Replaced JSON payload framing with fixed-layout binary v3 encoding, `N`/`N-1` wire version negotiation + capability bitmask in `Hello`/`JoinAck`, coalesced writes, and priority queues isolating consensus/SWIM from bulk `InstallSnapshot` chunks.
- **Strict mTLS 1.3 & zero-downtime certificate rotation:** Pure-Rust zero-dependency ASN.1 DER parser over X.509 `Subject CN` & `SAN`, TLS 1.3 only, `ReloadableTlsMaterial` hot certificate & CA rotation via `rustls` resolvers, handshake/read/write timeouts, `TCP_NODELAY`, `SO_KEEPALIVE`, `(peer_id, conn_id, req_id)` RPC waiter binding, and writer-task abort on eviction.
- **Active SWIM & leader forwarding:** Real `SwimPing`/`SwimPingReq`/`SwimAck` probing, `Suspect -> Dead` transitions excluding `Dead` from HRW `rank_candidates`, refutation on higher `boot_id`/incarnation, O(1) randomized fan-out gossip with backoff, incarnation bump on DNS IP refresh, steady-leader proposal forwarding (`11.8%` multi-voter degradation vs `16.4×` collapse in v0.3), and removal of idle `BackgroundBarrier` writes.
- **Durable disk group-commit & K8s production ops:** Shared `DiskWriterPool` + multiplexed `NodeGroupWal` (`F_FULLFSYNC` on macOS / `fdatasync` on Linux), atomic `.wal.tmp + fsync + rename + sync_dir` resets, fail-loud `DiskError::CorruptBootFile`, zero-filled torn WAL tail recovery, DI-injected `PeerTransport` + `ClusterFs` + `DiskWriterPool::inline`, `ClusterEnvConfig` (`RELEGA_CLUSTER_*`/`RELEGA_TLS_*` + `POD_NAME -> NodeId`), working `ClusterNode::graceful_drain` for Kubernetes `preStop`, and per-pod mTLS Helm StatefulSet charts (`deploy/helm/relega/`).

#### 3. Bifrost Materialized Shard Storage, `ClusterDurableHost`, Durable Sagas & Elastic Sharding (`relega-cluster-store`)
- **New crate `relega-cluster-store` (46th publishable crate):** Pure-Rust ACID `redb` materialized shard engine (`RedbShardStore`) removing the 16 MiB RAM snapshot ceiling and supporting >544 MiB / 50,000-key streaming MVCC snapshots over live mTLS bulk lanes.
- **Full `ClusterDurableHost: DurableHost` & platform wiring:** Tx1/Tx2 durable turns, replicated non-idempotent delivery claims with 0-RTT fast path for `supports_dedup`, resumable fact streams, shared subscriptions, replicated durable schedules, retention pruning, `ClusterWorkerPool` HRW dirty-key discovery, `OmniRuntime::with_cluster`, `relega-agent` integration, and cross-shard Two-Phase-Hold `DurableSagaCoordinator` (`LedgerAccountClient`).
- **Metadata Shard 0 & two-phase online split/merge:** Replicated control plane (`ShardId = u32`, `ShardEpoch`, `RoutingTable`), runtime `ClusterNode::{add_shard_runtime, remove_shard_runtime}`, linearizable `OnlineShardManager::{split_shard, merge_shards}` with `SetShardFence` / `ClusterError::ShardMoved`, and cluster-coordinated `AutoMigrationController` (`ClusterMigrationCoordinator` + drop-safe `MigrationCancelGuard`).

#### 4. Database Backend Hardening (`relega-storage`, `relega-postgres`, `relega-redis`, `relega-sqlite`)
- Added `DurableHost::prune_retention` (pruning completed receipts, delivered outbox, expired `domain_ops`, and inactive schedules), shared cross-worker `SubInFlightTracker` state, secondary indexes and index-friendly prefix scans across SQLite/PostgreSQL/Redis, bounded `AsyncSqliteDurableHost::WriterQueue` (`max_queue_depth`), and Redis Cluster hash-tagged Lua execution.

#### 5. Five-Level Distributed Verification & Honest SLO Benchmarks (`specs/tla/`, `scripts/jepsen-linux.sh`)
- **Level 1 (TLA+ & NDJSON `TraceSpec`):** Auto-cached SHA-256-verified `tla2tools-v1.8.0.jar`, 1.77B+ TLC states across 9 exhaustive runs (`0` violations; caught & fixed a pipelined `ReadIndex` bug in `replica.rs`), strict `WF_vars` liveness, 5-voter `MaxCrashes=2` Joint Consensus, and automated `cargo relega tla --trace`.
- **Level 2 (VOPR DST & BFS):** 10,000-seed VOPR DST (`54,986` slots, `79,149` verified reads, `29,740` local applies, `1,250` `3->5->3->3` 2-of-5 crash seeds, `0` failures), deterministic seed shrinker, and 6,001-state real-`Replica` BFS.
- **Level 3 (`turmoil` + Crash-FS):** Single-threaded deterministic `turmoil` suites with page-cache/`fsync` barrier `CrashModelingClusterFs` & `redb::StorageBackend`.
- **Level 4 (Multi-Process Jepsen/Vörtex + Linux Docker):** 5 real OS voter processes with directional TCP fault proxy, `SIGKILL`, `SIGSTOP`/`SIGCONT`, hot mTLS rotation, component-partitioned Porcupine, Elle DSG cycle detector, 0-duplicate Mock HTTP Receiver audit, plus `scripts/jepsen-linux.sh` (`tc netem`, `iptables`, 4 MiB `tmpfs ENOSPC`).
- **Level 5 (Honest Benchmarks & Soak):** Live mTLS + `F_FULLFSYNC` + `redb` benchmarks (`2,825–3,277 ops/s` = `3.8×–4.4×` vs v0.3, `ReadIndex` `p99 = 0.48 ms`, `11.8%` multi-voter degradation, 544 MiB snapshot stream at `36.6 MiB/s`, and 10-minute continuous soak with flat `26` FDs / `19.3 MiB` RSS / `11.8 MiB` disk).

### Changed (Breaking in v0.4.0)
- Synchronized all **46 publishable workspace crates** to `0.4.0` (including new `relega-cluster-store`).
- Switched `relega-cluster-net` wire framing and `relega-cluster` durable snapshot/WAL format cleanly to **v3** (pre-v0.4.0 v2 JSON wire peers and disk images are not backward-compatible; `v3 -> v4` onward uses built-in `N`/`N-1` handshake negotiation).
- `ExternalDeliveryWorker` now enforces consensus-replicated claims on non-idempotent receivers (`supports_dedup() == false`) and releases claims cleanly on `DeliveryOutcome::Rejected`.

## [0.3.0] - 2026-12-31

### Added

#### 1. Pipelined Long Polling (`relega-tokio`, `relega-testing`, `benchmarks/compare`)
- **`PollingAckMode`:** Added explicit polling offset acknowledgment modes in `relega_tokio::polling`: `OnCompleteBarrier` (default, unchanged safe barrier), `DurablePipelined { max_in_flight }` (advances offset immediately after `DurableIngress::admit` with bounded in-flight window and contiguous completed-prefix checkpoint `CompletedPrefixTracker`), and `InMemoryPipelined { max_in_flight }` (bounded mailbox backpressure without skipping, graceful `Ctrl+C` drain).
- Added `Progress::{completed_offset, in_flight}`, `Running::{completed_offset, in_flight}`, `ConfigError::DurablePipelinedRequiresIngress`, `start_polling_with_mode` in `relega-testing`, and pipelined benchmark modes in `benchmarks/compare/`.

#### 2. HTTP Resilience, `FallbackProvider` & `ModelRouter` (`relega-agent`, `relega-voice`)
- **`HttpResilienceConfig`:** Explicit `connect_timeout`, `request_timeout`, `stream_idle_timeout`, bounded jittered exponential backoff, and `Retry-After` parsing on transient statuses (`408`, `429`, `500`, `502`, `503`, `504`, `529`) wired into `OpenAiCompatProvider`, `AnthropicProvider`, `GeminiProvider`, `OpenAiCompatEmbedder`, `GeminiEmbedder`, and all 4 HTTP STT/TTS clients in `relega-voice` (`OpenAiWhisperStt`, `DeepgramStt`, `OpenAiTts`, `ElevenLabsTts`).
- **Composable provider decorators:** `ResilientProvider` (strictly pre-first-token retry on SSE streams; post-first-token returns `ProviderError::StreamInterrupted`), `FallbackProvider` + `CircuitBreakerConfig` (fails over on `429/5xx`/timeout/transport, never masks `400/401/403`), and `ModelRouter` with `ModelRole::{Primary, Summarizer, Calm, StructuredRetry}`.

#### 3. Multimodal `ChatMessage`, Thinking Signatures & Unified Prompt Caching (`relega-storage`, `relega-agent`)
- **`BlobStore` (`relega-storage`):** Object-safe `BlobStore` trait, `BlobRef`, `BlobData`, `MemoryBlobStore`, and `KvBlobStore<S>` with SHA-256 verification on read.
- **Reference-first multimodal content (`relega-agent`):** `ContentPart::{Text, Media(MediaRef), Reasoning { text, signature }}` and `MediaRef::{Url, BlobRef, ChannelFile, InlineBase64}` (default caps: `256 KiB` inline, `20 MiB` resolver). Lazy `MediaResolver` + `ChannelFileFetcher` keep raw bytes and channel tokens out of `StepJournal`.
- **Prompt caching & reasoning budgets:** Unified `PromptCachePolicy` across OpenAI, Anthropic, and Gemini; `cached_input_tokens` and `reasoning_tokens` in `TokenUsage` / `BudgetUsage` plus `AgentBudget::max_reasoning_tokens` (`MaxReasoningTokensExceeded`).

#### 4. Typed Tools (`#[relega_tool]`) & Barrier-Batched Parallel Tool Calls (`relega-macros`, `relega-agent`)
- **Zero-dep `#[relega_tool(...)]` macro (`relega-macros`) & `register_typed` / `register_typed_hitl` (`relega-agent`):** Derives tool JSON Schema and deserialization directly from `Args: DeserializeOwned + JsonSchema`, supports stateless functions, stateful tools (`state = MyDeps` with `Arc<MyDeps>`), and HITL `Grant<ToolApproved>` (rejecting `approval = "auto"` + `Grant` at compile time).
- **Barrier-batched parallel tool execution:** Consecutive `idempotent && AutoApprove` tool calls execute concurrently via `JoinSet` + `Semaphore(max_parallel_tools)` with per-tool `tool_timeout_ms`, isolated error capture, and deterministic index-ordered commits to `StepJournal` and `AgentMemory`; mutating, HITL, and handoff calls act as strict ordering barriers.

#### 5. Isolated Sandbox (`relega-sandbox`), 2-Phase `SKILL.md` & `MemoryProvenance` (`relega-sandbox`, `relega-storage`, `relega-sqlite`, `relega-postgres`, `relega-agent`)
- **New crate `relega-sandbox`:** Unified `SandboxBackend` with feature-gated `ContainerSandbox` (hardened Docker/Podman CLI: `--network=none`, `--read-only`, CPU/RAM/PID/timeout caps, forced timeout cleanup) and `WasmSandbox` (`wasmtime 52` WASI preview1/preview2 with fuel/memory caps and RO preopened dirs, `rust-version = "1.98"`). `SandboxAgentTool` enforces fail-closed HITL (`Grant<ToolApproved>`) and `idempotent = false` on network or RW mounts.
- **2-phase `SKILL.md` loading:** `SkillCatalog` + `LoadSkillTool` inject compact YAML frontmatter metadata into the system prompt and lazily load full bodies/files with path-traversal guards and non-escalation, plus 0-token `CalmBridge::with_skills` triggers (`CalmDecision::ActivateSkill`).
- **`MemoryProvenance` (`System`, `Owner`, `User`, `ToolOutput`, `ExternalUntrusted`):** Persisted in `SqliteMemoryStore` and `PostgresMemoryStore` with pre-RRF SQL filtering; excludes `ExternalUntrusted` by default and wraps explicit `allow_untrusted = true` recall in `<untrusted_memory>` scrubbed through `PromptInjectionGuardrail`.

#### 6. Durable Multi-Agent Graphs (`relega_agent::graph`)
- **`GraphBuilder<S>`, `CompiledGraph<S>`, `GraphRunner<S, H>`, `GraphAgentBridge`:** Declarative workflows over `DurableHost`, `StepJournal`, and `Awakeable` supporting `Agent`, `RustFn`, `HumanGate`, `Parallel`, and `MapReduce` nodes with `Sequential`, `Conditional`, and memoized `LlmRouter` edges (`max_node_visits` cycle guard).
- **Full HITL inside `Parallel` & `MapReduce`:** Completed branches persist immediately to `StepJournal` while blocked branches pause in `GraphOutcome::AwaitingApproval` and merge deterministically into `S` once all approvals resolve.

#### 7. Open `OmniChannel` & Native `relega-slack` (`relega-omni`, `relega-slack`)
- **Open channel model (`relega-omni`):** Extensible `ChannelId(Cow<'static, str>)` (`TELEGRAM`, `DISCORD`, `WEB`, `SLACK`, `WHATSAPP`, `MATRIX`, `from_static`/`try_new`), unified `ChannelUserId`, `ChannelOptionExt` on `ChannelOptions`, and `OmniChannelAdapter` + `ChannelCapabilities` graceful screen degradation.
- **New crate `relega-slack` (`slack` / `omni-slack` features):** Web API client with retry/backoff, Block Kit & Modals (`views.open`), Axum HMAC-SHA256 Events API (`slack_webhook_router`), WebSocket Socket Mode (`run_socket_mode`), and `SlackChannelAdapter` with coalesced `chat.postMessage` + `chat.update` streaming and `assistant.threads.setStatus`.

#### 8. Kubernetes DNS Seeds & Deploy Kits (`relega-cluster-net`, `deploy/`, `relega-cli`)
- **Dynamic DNS cluster seeds (`relega-cluster-net`):** `SeedEndpoint::{Addr, HostPort}`, `DnsDiscoveryConfig`, `HostResolver` / `TokioHostResolver` with boot-time retries, periodic IP refresh, and stale peer eviction on Kubernetes pod restarts.
- **Reference `deploy/` kits & `relega new --deploy`:** Multi-stage `deploy/Dockerfile` (`runtime-distroless` + `runtime-cluster`), `deploy/docker-compose.yml` (Postgres 17 `pgvector`, Valkey 8, Jaeger v2, Prometheus, Grafana with `examples/grafana/relega.json`), Helm v3 StatefulSet chart (`deploy/helm/relega/` with headless Service DNS, mTLS, `/healthz`/`/readyz`, and `preStop` `/_relega/cluster/drain`), and `relega new --deploy docker|compose|k8s|all --slack --sandbox`.

### Changed (Breaking in v0.3.0)
- Synchronized all **45 publishable workspace crates** to `0.3.0` and bumped `AGENT_RUN_SCHEMA_VERSION` from `1` to `2` (no v0.2 snapshot migrators).
- `ChatMessage::User` switched from `content: String` to multimodal `parts: Vec<ContentPart>` (`ChatMessage::user(...)` helper preserved for ergonomics); `ChatMessage::Assistant` gained `reasoning: Vec<ContentPart>`.
- `OmniChannel` is now a type alias for open `ChannelId(Cow<'static, str>)` and `ChannelUserId` is unified as `{ channel: ChannelId, id: String }`.
- `MemoryEntry` gained `provenance: MemoryProvenance` (SQLite/Postgres schemas updated accordingly).

## [0.2.0] - 2026-12-30

### Added

#### Durable AI Agents (`relega-agent`, `relega-testing`, `relega-observer`)
- **Real SSE streaming & native LLM providers:** Streaming SSE parser in `OpenAiCompatProvider::stream_complete`, native Anthropic Messages API (`AnthropicProvider`), and native Google Gemini (`GeminiProvider`), wired into `DurableAgentRunner` with coalesced `OmniReply::Stream` delivery (Telegram `sendMessageDraft`, Discord edit-streaming, and WebSocket chunks).
- **Persistent hybrid long-term memory:** `AgentMemoryStore` trait with durable `SqliteMemoryStore` (SQLite FTS5 BM25 + optional cosine embeddings) in `relega-sqlite` and `PostgresMemoryStore` (`tsvector` + optional `pgvector` embeddings) in `relega-postgres`.
- **Structured output, guardrails & multi-agent handoffs:** Typed `T: Deserialize + JsonSchema` structured output with automatic schema-guided retries; composable input/output guardrail pipeline (PII redaction, prompt-injection detection, and tool-policy gates); typed supervisor/sub-agent handoff and delegation over actor mailboxes and durable outbox.
- **Agent Evals & Time-Travel Replay:** Deterministic trajectory evaluation datasets (`EvalRunner`, tool-call assertions, optional LLM-as-judge) in `relega-testing`, plus `StepJournal` fork/replay from any recorded step exposed through `relega-inspect` and `relega-observer` (`7:Agents`).

#### Ecosystem Protocols 2026 (`relega-mcp`, `relega-agent`, `relega-a2a`)
- **Complete MCP 2025-11-25 specification:** Bidirectional client and server support for Tools, Resources (templates & subscriptions), Prompts, Sampling (`sampling/createMessage`), Elicitation (bridged directly to Relega HITL / `relega_ask_human`), and OAuth 2.1 (`PKCE` + Protected Resource Metadata).
- **AG-UI SSE adapter:** Built-in AG-UI protocol adapter (`agui` feature on `relega-agent` / `relega`) so React, Next.js, and CopilotKit frontends connect directly to durable Relega agents over SSE.
- **A2A (Agent-to-Agent) protocol (`relega-a2a`):** Agent Card discovery (`/.well-known/agent.json`), JSON-RPC 2.0 + SSE task server (`A2aServer`) publishing Relega actors to A2A networks, and `A2aClient` for calling external A2A agents as typed tools.

#### Pure-Rust Voice AI Pipeline (`relega-voice`)
- **Zero-C/FFI audio & codecs:** PCM16 `AudioFrame` / `AudioFormat`, linear resampler, RIFF WAV codec, pure-Rust RFC 6716 Opus (`opus-pure`), and RMS+ZCR `VoiceActivityDetector` + `BargeInController`.
- **Real-time transports:** `DiscordVoiceBridge` over AEAD RTP + DAVE MLS E2EE (`relega-discord-voice`) and pure-Rust Sans-I/O WebRTC (`str0m`) via `WebRtcVoiceBridge` (SDP offer/answer, ICE/DTLS/SRTP).
- **Voice pipelines & Realtime/Live APIs:** Turn-based STT (`OpenAiWhisperStt`, `DeepgramStt`) + `DurableAgentRunner` + TTS (`OpenAiTts`, `ElevenLabsTts`) pipeline alongside direct WebSocket PCM16 streaming clients (`OpenAiRealtimeClient`, `GeminiLiveClient`).

#### Storage, Discord DX, CLI & Benchmarks
- **Redis & Valkey full `DurableHost` parity (`relega-redis`):** Atomic Lua 5.1 durable turn admission, outbox, schedules, and deduplication verified against live Redis 7.4 and Valkey 8.
- **Discord hybrid commands & migration guides (`relega-discord`):** `DiscordRouter::hybrid` / `HybridCtx` supporting both `/slash` interactions and `!prefix` commands (with privileged `MESSAGE_CONTENT` intent checks), plus bilingual EN/RU migration guides from `serenity` / `poise` and `discord.js`.
- **Standalone scaffolding CLI (`relega-cli`, binary `relega`):** `relega new <name> --template telegram|discord|omni|agent --storage memory|sqlite|postgres|redis --ci` and `relega doctor`.
- **Reproducible 6-framework benchmarks (`benchmarks/compare/`):** Loopback comparison harness pitting `relega` against `teloxide`, `telers`, `paperplane-tg`, `grammY` (Bun), and `aiogram` (Python) over `relega-bench mock`, plus `S1..S6` isolation, backpressure, priority-lane, and SQLite durability scenarios.
- **Bilingual Starlight documentation & LSP symbol hover:** Complete EN/RU guides covering Wave 4 (`agents`, `mcp`, `protocols`, `voice`, `otel`, `benchmarks`, `migration-from-serenity`, `migration-from-discordjs`), updated `README.md` and `llms.txt`.

### Changed
- Synchronized all 43 publishable workspace crates to `0.2.0` and added topological release automation (`scripts/publish.sh` and `.github/workflows/release.yml`).
- Updated workspace dependencies (`sha2` 0.11, `chacha20poly1305` 0.11, `toml` 1.2, `tokio-tungstenite` 0.30, `metrics` 0.25) and GitHub Pages Actions (`configure-pages@v6`, `upload-pages-artifact@v5`, `deploy-pages@v5`).
- Restored MSRV `1.94.0` workspace lock compatibility (`relega-inspect-wire` `default-features = false`).

## [0.1.0] - 2026-12-25

### Added
- Initial release of Relega: `#![no_std]` actor core (`relega-core`), Telegram Bot API 10.5 stack, native Discord API v10 stack (Gateway v10, Components V2, Modals V2, Voice DAVE MLS, Lavalink v4, Activities), Omni-Channel runtime (`relega-omni`), persistent flows & live-message dialogs (`relega-flow`), i18n (`relega-i18n`), SQLite/PostgreSQL/Redis storage, ESP32 device crate (`relega-device`), replicated TCP+mTLS Paxos cluster (`relega-cluster` / `relega-cluster-net`), and `relega-observer` TUI/WASM dashboard.
