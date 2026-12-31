# Relega Architecture Decisions

[Project overview](../../README.md) · [Architecture](https://bondiano.github.io/relega/docs/architecture/) · [Messaging](https://bondiano.github.io/relega/docs/messaging/) · [Storage](https://bondiano.github.io/relega/docs/storage/) · [Cluster](https://bondiano.github.io/relega/docs/cluster/)

## Accepted decisions

Each ADR states the problem, the decision, the alternatives considered, and the consequences. Links to implementation and tests show where each guarantee holds.

| Decision | What is decided |
| --- | --- |
| [Bot API code generation](accepted/architecture/bot-api.md) | A single contract defines models, parameters, results, method classification, and incoming events |
| [Standalone client](accepted/architecture/client.md) | `Execute<R>`, `execute_sync`, and `execute_local` share validation and response decoding with no runtime dependency |
| [HTTP adapters](accepted/architecture/http-transports.md) | Default reqwest, optional ureq, shared HTTP rules, and independent features |
| [Static plugins and scenes](accepted/architecture/static-bot.md) | `Bot<S, E, D, M>` with Telegram defaults, static route groups, permission grants, and shared scenes |
| [Domain commands](accepted/architecture/domain.md) | Addressed aggregates separate pure decisions from local or simulated receipt and delivery policies |
| [Session ownership](accepted/architecture/session-actors.md) | One key defines both the queue and the state. Limits, eviction, and shutdown apply within a single registry |
| [Long polling](accepted/architecture/polling.md) | Acknowledging the admitted batch prefix, backpressure and error behavior, webhook removal, and shutdown |
| [Testing DSL](accepted/testing/conversation.md) | Scenarios use the same program and key selection, with expectations scoped to the current turn |
| [ESP32 and `no_std`](accepted/architecture/esp32.md) | Portable library boundary and handler ownership on targets without atomic pointers |
| [Cluster protocol core](accepted/architecture/cluster-core.md) | Sans-I/O design and deterministic network simulation. Physical storage and a real network driver are outside this guarantee |
| [Joint Consensus reconfiguration and compaction](accepted/architecture/cluster-reconfig-compaction.md) | Two-commit Joint Consensus (`Single -> Joint -> Single`), separate consensus-log compaction preserving voting metadata/tickets/epochs, and authenticated chunked `InstallSnapshot` |
| [Durable omni-channel runtime, Discord parity, agent/MCP platform, and OTel/TUI v2](accepted/architecture/durable-omni-agents-platform.md) | Four-wave architecture shipping `DurableExecution` + `durable_flow!`, `relega-omni` v2, `BgManager` + `FileIdCache`, unified 9-widget `relega-flow` + Discord v10 parity + pure-Rust `openmls` DAVE E2EE, `relega-agent` + bidirectional `relega-mcp`, and isolated `relega-otel` + decoupled `relega-observer` TUI v2 (`7:Agents`, `8:Channels`) |
| [v0.3.0 Pipelined polling, LLM resilience, multimodal & parallel tools, sandbox, multi-agent graphs, open channels (`relega-slack`), and deploy kits](accepted/architecture/v030-resilience-multimodal-sandbox-graph-slack.md) | `PollingAckMode` pipelining, `HttpResilienceConfig`/`FallbackProvider`/`ModelRouter`, reference-first multimodal `ChatMessage` + `BlobStore` + `MediaResolver`, zero-dep `#[relega_tool]` + barrier-batched parallel tools, `relega-sandbox` (Container + WASI) + 2-phase `SKILL.md` + `MemoryProvenance`, durable `relega_agent::graph` with parallel HITL, open `ChannelId` + `relega-slack`, and Kubernetes DNS seed discovery + `deploy/` kits |
| [v0.4.0 Bifrost replicated log, `relega-cluster-store`, pipelined Multi-Paxos, production operations, and five-level verification](accepted/architecture/v040-bifrost-distributed-production.md) | Clean v3 binary wire (`0.4.0`) with `N`/`N-1` rolling-upgrade negotiation, zero-dep `#![no_std]` pipelined `LogReplica` + `ReadIndex`/opt-in `LeaderLease`, pure-Rust `redb` materialization & `ClusterDurableHost` in `crates/cluster-store`, hybrid `AtomicBatch` + cross-shard Durable Sagas, Metadata Shard 0 online split/merge, production K8s mTLS/drain & DB backend hardening, and TLA+/VOPR/`turmoil`/Jepsen/SLO verification ([report](../plans/v040-verification-report.md)) |

## Implemented design specs (retained under `proposed/` for stable links)

| Spec | Scope | Implementation & verification status |
| --- | --- | --- |
| [Durable turns](proposed/architecture/durable-turns.md) | Durable intake, atomic decision, outbox, ambiguous sends, and replay | **Implemented** on SQLite (`SqliteDurableHost`) and PostgreSQL 17 (`PostgresDurableHost`) with OS child-process crash matrices covering intake, completion, outbox `Unknown`, resumable streams, schedules, and two-phase event-sourcing compaction; physical ESP32 flash power-cut runs remain separate |
| [Leaderless distributed chats](proposed/architecture/distributed-chats.md) | Peer protocol, quorum admission, fenced ownership, and cross-process migration | **Implemented & formally verified** in [`relega-cluster-net`](../../crates/cluster-net/README.md) (TCP+mTLS voters, `DiskReplicaStore` `fsync`, SWIM/HRW placement, live handoff, Joint Consensus `Reconfigure`, chunked `InstallSnapshot`, external delivery) and [`relega-cluster-telegram`](../../crates/cluster-telegram/README.md), checked by TLC (>105M states), 64-seed DST, BFS, and Jepsen linearizability |

Both specs share the same admission boundary. Direct `Registry` polling continues to follow the [in-memory rules](accepted/architecture/polling.md) unless opt-in durable or cluster ingress is configured.

## Rejected

[Initial DSL design](rejected/architecture/bot-dsl.md) preserves the Telega background and the type-erased handler design. It is superseded by [static composition](accepted/architecture/static-bot.md).
