# Relega Architecture Decisions

[Project overview](../../README.md) · [Architecture](../architecture.md) · [Messaging](../messaging.md) · [Roadmap and acceptance criteria](../roadmap.md)

## Accepted decisions

Each ADR states the problem, the decision, the alternatives considered, and the consequences. Links to implementation and checks show where each guarantee holds. A record's status applies to its stated scope even when a roadmap phase is only partially complete.

| Decision | What is decided |
| --- | --- |
| [Bot API code generation](accepted/architecture/bot-api.md) | A single contract defines models, parameters, results, method classification, and incoming events |
| [Standalone client](accepted/architecture/client.md) | `Execute<R>`, `execute_sync`, and `execute_local` share validation and response decoding with no runtime dependency |
| [HTTP adapters](accepted/architecture/http-transports.md) | Default reqwest, optional ureq, shared HTTP rules, and independent features |
| [Static plugins and scenes](accepted/architecture/static-bot.md) | `Bot<S, E, D, M>` with Telegram defaults, static route groups, permission grants and shared scenes |
| [Domain commands](accepted/architecture/domain.md) | Addressed aggregates separate pure decisions from local or simulated receipt and delivery policies |
| [Session ownership](accepted/architecture/session-actors.md) | One key defines both the queue and the state. Limits, eviction, and shutdown apply within a single registry |
| [Long polling](accepted/architecture/polling.md) | Acknowledging the admitted batch prefix, backpressure and error behavior, webhook removal, and shutdown |
| [Testing DSL](accepted/testing/conversation.md) | Scenarios use the same program and key selection, with expectations scoped to the current turn |
| [ESP32 and `no_std`](accepted/architecture/esp32.md) | Portable library boundary and handler ownership on targets without atomic pointers |
| [Cluster protocol core](accepted/architecture/cluster-core.md) | Sans-I/O design and deterministic network simulation. Physical storage and a real network driver are outside this guarantee |
| [Joint Consensus reconfiguration and compaction](accepted/architecture/cluster-reconfig-compaction.md) | Two-commit Joint Consensus (`Single -> Joint -> Single`), separate consensus-log compaction preserving voting metadata/tickets/epochs, and authenticated chunked `InstallSnapshot` |

## Implemented design specs (retained under `proposed/` for stable links)

| Spec | Scope | Implementation & verification status |
| --- | --- | --- |
| [Durable turns](proposed/architecture/durable-turns.md) | Durable intake, atomic decision, outbox, ambiguous sends and replay | **Implemented** on SQLite (`SqliteDurableHost`, [`S7`](../roadmap/storage.md#s7), [`MSG2`–`MSG3`](../roadmap/messaging.md), [`MSG5`](../roadmap/messaging.md#msg5), [`S8`](../roadmap/storage.md#s8)) and PostgreSQL 17 (`PostgresDurableHost`, [`S5`](../roadmap/storage.md#s5)) with OS child-process crash suites; physical ESP32 flash power-loss runs (`H4`–`H5`) remain separate |
| [Leaderless distributed chats](proposed/architecture/distributed-chats.md) | Peer protocol, quorum admission, fenced ownership and cross-process migration | **Implemented & formally verified** in [`relega-cluster-net`](../../crates/cluster-net/src/lib.rs) (`S6`, `R5`, `R6`, `DM4`, Joint Consensus `Reconfigure`, chunked `InstallSnapshot`) and [`relega-cluster-telegram`](../../crates/cluster-telegram/README.md), checked by TLC (>105M states), 64-seed DST, BFS, and Jepsen linearizability |

Both specs share the same admission boundary. Direct `Registry` polling continues to follow the [in-memory rules](accepted/architecture/polling.md) unless opt-in durable (`S7`) or cluster (`S6`) ingress is configured.

## Rejected

[Initial DSL design](rejected/architecture/bot-dsl.md) preserves the Telega background and the type-erased handler design. It is superseded by [static composition](accepted/architecture/static-bot.md).
