# Relega Process & Architecture Diagrams

[Architecture](../architecture.md) · [Formal Specs](../../specs/tla/README.md) · [Cluster](../cluster.md) · [Storage](../storage.md)

This directory contains two complementary sets of verified process diagrams:

1. **Formal TLA+ / TLC State-Machine & Trace Diagrams (`tla/`)** — extracted directly from TLC model-checking dumps (`tlc2.TLC -dump dot,actionlabels,colorize`) of [`specs/tla/RelegaConsensus.tla`](../../specs/tla/RelegaConsensus.tla) and [`specs/tla/RelegaOwnershipHandoff.tla`](../../specs/tla/RelegaOwnershipHandoff.tla) via [`specs/tla/export_diagrams.py`](../../specs/tla/export_diagrams.py). Every node count and transition edge corresponds to actual TLC-reachable states and actions. (See [`specs/tla/README.md`](../../specs/tla/README.md) for the full >105M-state TLC suite, which also includes [`RelegaReconfigCompaction.tla`](../../specs/tla/RelegaReconfigCompaction.tla) across `3->3`, `3->5`, and `5->3` Joint Consensus configs.)
2. **D2 Architecture & Process Sequence Diagrams (`d2/`)** — source-verified `.d2` diagrams rendered to both `.svg` and `.png` covering every runtime, storage, consensus, handoff, and channel process in Relega.

## 1. TLA+ / TLC Formal Process Diagrams (`tla/`)

| Diagram | Formal Spec & Config | What It Shows | Files |
| --- | --- | --- | --- |
| **Paxos Consensus Protocol (TLC Quotient)** | [`RelegaConsensus.tla`](../../specs/tla/RelegaConsensus.tla) (`RelegaConsensusViz.cfg`, 11,416 states / 61,384 transitions; full TLC: 96.4M states, 0 errors) | Every reachable Paxos phase (`Prepare -> Promise Quorum -> Accept -> Accepted Quorum -> Decided -> All 3 Voters Committed`), `fsync` persist-before-reply, `Crash`/`Restart` fault loops, and all 5 verified safety invariants | [SVG](tla/consensus-protocol-graph.svg) · [PNG](tla/consensus-protocol-graph.png) · [DOT](tla/consensus-protocol-graph.dot) |
| **Ownership, Handoff & External Delivery Outbox (TLC Quotient)** | [`RelegaOwnershipHandoff.tla`](../../specs/tla/RelegaOwnershipHandoff.tla) (`RelegaOwnershipHandoffViz.cfg`, 154 states / 439 transitions; full TLC: 12,403 states, 0 errors) | Single-owner lifecycle, `Drain`/`Activate`/`AbortHandoff`, `Fail`, `Recover` fencing, `StaleFinishFenced`, pre-send `ClaimHeadEffect`, `DeliverResponseLost -> Outbox Unknown`, `ReconcileUnknownConfirmed`, and all 7 verified safety invariants | [SVG](tla/ownership-handoff-graph.svg) · [PNG](tla/ownership-handoff-graph.png) · [DOT](tla/ownership-handoff-graph.dot) |
| **Concrete TLC Fault & Fencing Trace** | [`RelegaOwnershipHandoff.tla`](../../specs/tla/RelegaOwnershipHandoff.tla) (exact state path `S0..S11`) | Step-by-step reachable TLC execution trace through `Admit -> Claim -> Begin -> Drain -> Recover -> StaleFinishFenced -> Begin(e=2) -> Finish -> ClaimHeadEffect -> DeliverResponseLost(Unknown) -> ReconcileUnknownConfirmed` | [SVG](tla/ownership-tlc-trace.svg) · [PNG](tla/ownership-tlc-trace.png) · [DOT](tla/ownership-tlc-trace.dot) |

### Regenerating TLA+ diagrams from TLC

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar python3 specs/tla/export_diagrams.py
```

Requires Java + `tla2tools.jar` (or `tlc` on `PATH`) and Graphviz (`dot`).

## 2. D2 Process & Architecture Diagrams (`d2/`)

| # | Process | Scope | Files |
| --- | --- | --- | --- |
| 01 | **Workspace Architecture & Channel Topology** | All layers (`relega-core`, `relega-tokio`, `relega-sqlite`, `relega-cluster`, `relega-cluster-net`, Telegram facade, WebRooms, Discord, ESP32) with verified edges from `xtask/src/graph.rs` | [SVG](d2/01-architecture-layers.svg) · [PNG](d2/01-architecture-layers.png) · [D2](d2/01-architecture-layers.d2) |
| 02 | **Actor Lifecycle, Admission & Supervision** | Per-key FIFO mailbox, semaphore permits, `Actor::receive`, `TelemetrySink`, panic recovery + `RestartBudget` quarantine, `health()`, and graceful shutdown handoff to `FailureLog` | [SVG](d2/02-actor-lifecycle-supervision.svg) · [PNG](d2/02-actor-lifecycle-supervision.png) · [D2](d2/02-actor-lifecycle-supervision.d2) |
| 03 | **Durable Turns, Outbox & Fact Streams** | Tx1 `admit` dedup/conflict, Tx2 `complete_turn` atomic commit, pre-send `claim_next_effect`, `Delivered` vs `Unknown` (`BlockedByUnknown`), authorized `reconcile_unknown`, and `poll_subscription` + `Gap` | [SVG](d2/03-durable-turn-outbox-streams.svg) · [PNG](d2/03-durable-turn-outbox-streams.png) · [D2](d2/03-durable-turn-outbox-streams.d2) |
| 04 | **Multi-Slot Paxos & Real Disk `fsync`** | `ClusterNode` RPC to 3 TCP+mTLS voters, `DiskReplicaStore` atomic `fsync + rename` before `Promise`/`Accepted`/`Learn`, and `BackgroundBarrier` catch-up for a lagging voter | [SVG](d2/04-paxos-consensus-disk.svg) · [PNG](d2/04-paxos-consensus-disk.png) · [D2](d2/04-paxos-consensus-disk.d2) |
| 05 | **Live Handoff, Epoch Fencing & External Delivery** | `Drain` / `Activate` / `Abort` / `Recover`, `Rejected(Stale)` fencing on old epoch, `DiskClaimLog` pre-send claim, `DeliveryId(key, seq, idx)` delivery, `Ack` vs `Unknown` | [SVG](d2/05-handoff-fencing-delivery.svg) · [PNG](d2/05-handoff-fencing-delivery.png) · [D2](d2/05-handoff-fencing-delivery.d2) |
| 06 | **Authenticated WebRooms & Recovery** | `POST /auth/login` (`HttpOnly`), WS `v = 2` `last_cursor` replay before live, room vs private actor isolation, slow-consumer `Close 4008`, revocation `Close 4003`, and authorized `GET /rooms/{id}/events` | [SVG](d2/06-webrooms-recovery-flow.svg) · [PNG](d2/06-webrooms-recovery-flow.png) · [D2](d2/06-webrooms-recovery-flow.d2) |
| 07 | **Standalone Discord Adapter** | `twilight-gateway` -> `events.rs`/`key.rs` (`GuildMember`/`DirectMessage`/`SharedChannel`, `ReplyTarget`) -> `Profile::step` -> `SqliteDurableHost` outbox -> `twilight-http` (`Delivered` vs `Unknown`) | [SVG](d2/07-discord-adapter-flow.svg) · [PNG](d2/07-discord-adapter-flow.png) · [D2](d2/07-discord-adapter-flow.d2) |
| 08 | **Update Dispatch & Router Pipeline** | `early_filter` -> `WaitSlot` (`telegram_wait_bypass`) -> declaration-order `Router` -> `.authorize()` (`Grant<T>` vs terminal `Deny`) -> `FlowRegistry` -> `Change` | [SVG](d2/08-update-dispatch-router.svg) · [PNG](d2/08-update-dispatch-router.png) · [D2](d2/08-update-dispatch-router.d2) |
| 09 | **Client Middleware, Priority Queue & Retry** | `Execute<R>` -> `ClientDefaults` -> `Transformer`s -> `RequestQueue` priority lanes -> `reqwest`/`ureq` -> `Outcome::{Transient, Permanent, Unknown}` & durable outbox | [SVG](d2/09-client-transport-retry.svg) · [PNG](d2/09-client-transport-retry.png) · [D2](d2/09-client-transport-retry.d2) |
| 10 | **Bot API 10.5 Native Draft Streaming** | `stream_draft` (`sendMessageDraft` every 250 ms) with pre-mailbox `DraftRegistry` cancellation on `stopped_message_generation` preventing mailbox deadlock | [SVG](d2/10-draft-streaming.svg) · [PNG](d2/10-draft-streaming.png) · [D2](d2/10-draft-streaming.d2) |
| 11 | **Live-Message Dialog Render & `@rev` Fencing** | `FlowRegistryPlugin` -> `FlowStore` -> stale `@rev` toast check -> action/widget `Nav<Step, Sub>` -> async `load:` -> pure `view:` -> `EditLive`/media swap -> `@rev+1` | [SVG](d2/11-multistep-dialogs.svg) · [PNG](d2/11-multistep-dialogs.png) · [D2](d2/11-multistep-dialogs.d2) |
| 12 | **Persistent Flow Lifecycle & Dual Deadlines** | `FlowPlugin` -> `FlowEngine` -> versioned `KvFlowStore` + Dual Deadlines (`ttl` + wait timeout) -> `StepDecision` -> `DurableFlowDriver` + `OperationLedger` | [SVG](d2/12-flow-lifecycle.svg) · [PNG](d2/12-flow-lifecycle.png) · [D2](d2/12-flow-lifecycle.d2) |
| 13 | **Four Lifetimes & `Grant<T>` Boundary** | `Provides<T>` (`Res<T>`), `State<S>`, `TurnScope`, and `!Sync !Clone Grant<T>` prevented at compile time from escaping into `Sync` session state | [SVG](d2/13-di-lifetimes-grants.svg) · [PNG](d2/13-di-lifetimes-grants.png) · [D2](d2/13-di-lifetimes-grants.d2) |
| 14 | **Storage Scopes & Two-Phase Compaction** | Personal `VersionedSessionStore`, `SharedStore` CAS, `DurableHost` (`Tx1`/`Tx2`), and event-sourcing staging CRC32 -> atomic promote -> batch tail prune | [SVG](d2/14-storage-ownership-compaction.svg) · [PNG](d2/14-storage-ownership-compaction.png) · [D2](d2/14-storage-ownership-compaction.d2) |
| 15 | **Layered Testing Pyramid** | Unit/Aggregate -> Offline `conversation()`/`DialogDriver` -> `tokio rig` & loopback HTTP -> OS `abort()` SQLite crashes -> Docker PG17/Redis/Valkey -> DST/BFS/TLC | [SVG](d2/15-testing-tiers.svg) · [PNG](d2/15-testing-tiers.png) · [D2](d2/15-testing-tiers.d2) |
| 16 | **Webhook Edge Guards & `AckBoundary`** | Telegram HTTPS -> Reverse Proxy TLS -> `relega-axum` (`401` zero-byte, CIDR filter, `413` cap, `/healthz`) -> `AckBoundary::InMemory` vs `AckBoundary::Logged` | [SVG](d2/16-webhook-operations.svg) · [PNG](d2/16-webhook-operations.png) · [D2](d2/16-webhook-operations.d2) |
| 17 | **ESP32 Ownership Roles, `FlashStore` & MQTT 5** | `Standalone` / `Edge` / `Remote` -> 2-slot CRC32 `FlashStore` -> canonical CBOR (`RLCB`) -> Sans-I/O MQTT 5 (`PUBACK` broker hop vs `WireFrame::Ack` app commit) | [SVG](d2/17-esp32-roles-flash.svg) · [PNG](d2/17-esp32-roles-flash.png) · [D2](d2/17-esp32-roles-flash.d2) |

### Regenerating D2 diagrams

```sh
# Validate all D2 sources
for f in docs/diagrams/d2/*.d2; do d2 validate "$f"; done

# Render with the D2 CLI
d2 --theme=1 --layout=elk   docs/diagrams/d2/01-architecture-layers.d2 docs/diagrams/d2/01-architecture-layers.svg
d2 --theme=1 --layout=dagre docs/diagrams/d2/02-actor-lifecycle-supervision.d2 docs/diagrams/d2/02-actor-lifecycle-supervision.svg
```
