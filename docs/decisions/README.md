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

## Proposed

| Proposal | Boundary under review | Evidence needed |
| --- | --- | --- |
| [Durable turns](proposed/architecture/durable-turns.md) | Durable intake, atomic decision, outbox, ambiguous sends and replay | [SQLite crash suite](../roadmap/storage.md#s7), [delivery tests](../roadmap/messaging.md#msg2) and separate certification per host |
| [Leaderless distributed chats](proposed/architecture/distributed-chats.md) | Peer protocol, quorum admission, fenced ownership and cross-process migration | [Three real processes](../roadmap/cluster.md#disk), partitions and lost acknowledgments during handoff |

The two proposals share an admission boundary. Single-host recovery can be implemented before live replication. Current polling follows the [in-memory rules](accepted/architecture/polling.md).

## Rejected

[Initial DSL design](rejected/architecture/bot-dsl.md) preserves the Telega background and the type-erased handler design. It is superseded by [static composition](accepted/architecture/static-bot.md).
