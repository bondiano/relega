---
title: "Relega Architecture Decisions"
description: "Each ADR states the problem, the decision, the alternatives considered, and the consequences. Links to implementation and tests show where each guarantee holds."
sidebar:
  label: "Architecture Decisions (ADRs)"
---

## Accepted decisions

Each ADR states the problem, the decision, the alternatives considered, and the consequences. Links to implementation and tests show where each guarantee holds.

| Decision | What is decided |
| --- | --- |
| [Bot API code generation](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/bot-api.md) | A single contract defines models, parameters, results, method classification, and incoming events |
| [Standalone client](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/client.md) | `Execute<R>`, `execute_sync`, and `execute_local` share validation and response decoding with no runtime dependency |
| [HTTP adapters](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md) | Default reqwest, optional ureq, shared HTTP rules, and independent features |
| [Static plugins and scenes](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md) | `Bot<S, E, D, M>` with Telegram defaults, static route groups, permission grants, and shared scenes |
| [Domain commands](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/domain.md) | Addressed aggregates separate pure decisions from local or simulated receipt and delivery policies |
| [Session ownership](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/session-actors.md) | One key defines both the queue and the state. Limits, eviction, and shutdown apply within a single registry |
| [Long polling](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/polling.md) | Acknowledging the admitted batch prefix, backpressure and error behavior, webhook removal, and shutdown |
| [Testing DSL](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/testing/conversation.md) | Scenarios use the same program and key selection, with expectations scoped to the current turn |
| [ESP32 and `no_std`](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/esp32.md) | Portable library boundary and handler ownership on targets without atomic pointers |
| [Cluster protocol core](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md) | Sans-I/O design and deterministic network simulation. Physical storage and a real network driver are outside this guarantee |
| [Joint Consensus reconfiguration and compaction](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-reconfig-compaction.md) | Two-commit Joint Consensus (`Single -> Joint -> Single`), separate consensus-log compaction preserving voting metadata/tickets/epochs, and authenticated chunked `InstallSnapshot` |
| [Durable channels and agents](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/durable-omni-agents-platform.md) | Omni sessions, Discord dialogs, agent execution, MCP and telemetry |
| [v0.3.0 Resilience, Multimodal, Parallel Tools, Sandbox, Graphs, Open Channels & Deploy Kits](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/v030-resilience-multimodal-sandbox-graph-slack.md) | Pipelined long polling (`PollingAckMode`), unified HTTP resilience & `ModelRouter`, reference-first multimodal `ChatMessage`, zero-dep `#[relega_tool]` & barrier-batched parallelism, `relega-sandbox`, 2-phase `SKILL.md`, `MemoryProvenance`, `relega_agent::graph`, open `ChannelId` + `relega-slack`, and Kubernetes DNS seeds + Deploy Kits |
| [v0.4.0 replicated storage](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/v040-bifrost-distributed-production.md) | Bifrost log, `relega-cluster-store`, pipelined Multi-Paxos and failure testing |

## Implemented design specs (retained under `proposed/` for stable links)

| Spec | Scope | Implementation & verification status |
| --- | --- | --- |
| [Durable turns](https://github.com/bondiano/relega/blob/main/docs/decisions/proposed/architecture/durable-turns.md) | Durable intake, atomic decision, outbox, ambiguous sends, and replay | **Implemented** on SQLite (`SqliteDurableHost`) and PostgreSQL 17 (`PostgresDurableHost`) with OS child-process crash matrices covering intake, completion, outbox `Unknown`, resumable streams, schedules, and two-phase event-sourcing compaction; physical ESP32 flash power-cut runs remain separate |
| [Leaderless distributed chats](https://github.com/bondiano/relega/blob/main/docs/decisions/proposed/architecture/distributed-chats.md) | Peer protocol, quorum admission, fenced ownership, and cross-process migration | **Implemented & formally verified** in [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) (TCP+mTLS voters, `DiskReplicaStore` `fsync`, SWIM/HRW placement, live handoff, Joint Consensus `Reconfigure`, chunked `InstallSnapshot`, external delivery) and [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md), checked by TLC (>105M states), 256-seed DST, BFS, and multi-process linearizability tests |

Both specs share the same admission boundary. Direct `Registry` polling continues to follow the [in-memory rules](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/polling.md) unless opt-in durable or cluster ingress is configured.

## Rejected

[Initial DSL design](https://github.com/bondiano/relega/blob/main/docs/decisions/rejected/architecture/bot-dsl.md) preserves the Telega background and the type-erased handler design. It is superseded by [static composition](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md).
