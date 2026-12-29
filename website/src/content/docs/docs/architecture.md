---
title: "Relega Architecture"
description: "The architecture separates application decisions, state ownership, and channel I/O. Application decisions are portable across channels and runtimes. State ownership determines…"
sidebar:
  label: "Architecture"
---

The architecture separates **application decisions**, **state ownership**, and **channel I/O**. Application decisions are portable across channels and runtimes. State ownership determines which failures the application can recover from. Channel adapters translate between typed events and external endpoints.

| When building… | Application | Owner and execution | What survives |
| --- | --- | --- | --- |
| A small sensor | [Room aggregate](https://github.com/bondiano/relega/blob/main/examples/room/src/lib.rs) | [Local entity](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs), called synchronously | Latest receipt and one pending fact for the lifetime of the entity |
| A text bot | [Registration scene](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) and application plugins | A direct actor, or one actor per key in a [Tokio registry](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) | State outlives one input and can outlive a connection; a process restart loses in-memory state |
| A single-host or SQL durable service | Pure decision and deferred effects ([Storage](/relega/docs/storage/), [Messaging](/relega/docs/messaging/)) | [`SqliteDurableHost`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/durable.rs) (WAL, `synchronous=FULL`) or [`PostgresDurableHost`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) (PostgreSQL 17) | Accepted inputs, receipts, versioned state, resumable fact streams, atomic schedules, CRC32 checkpoints, and `Unknown` outbox effects across OS process crashes |
| A replicated multi-process service | Room, authenticated WebRooms, or registered chat | [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) (3- or 5-voter TCP+mTLS + `DiskReplicaStore` `fsync`) | Quorum-ordered inputs, snapshots, fenced epochs, live handoff, Joint Consensus reconfiguration, and external delivery claims |

The Rust call paths are separate. A local `Registry` does not transparently replicate its actors. A cluster worker explicitly loads a committed snapshot, runs application logic outside the consensus loop, and proposes the result.

## Stateful agents and actor execution

An agent is a program with state that outlives a single event. The application defines the state type `S`, the event type `M`, and the key `K` that identifies an instance. A shared [`Program<S, E, D, M>`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) handles events using dependencies `D` and reports errors of type `E`. An [`Actor<S, M>`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) owns one instance's state. It runs one turn at a time and replaces the state only on `Change::Set`.

**Local execution.** Applications can call `Actor::receive` directly, as in the [counter test](https://github.com/bondiano/relega/blob/main/crates/core/tests/agents.rs). For concurrent agents, [`Registry::keyed`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md#application-events) maps each event to a key, creates one owner per active key, and feeds it from a bounded FIFO queue. The [ownership guarantee](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/session-actors.md) applies within that registry. Admission is in memory unless durable or cluster ingress is configured.

**Distributed execution.** In [`relega-cluster`](#cluster) and its live Tokio TCP+mTLS driver [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md), a replicated log orders inputs on real `fsync` disks (`DiskReplicaStore`) and records which worker epoch can commit a turn. On [handoff](/relega/docs/cluster/#3-live-tcpmtls-cluster-relega-cluster-net), a new worker takes over the same key, snapshot, and pending inputs while fencing the previous owner's epoch.

![Actor Lifecycle, Admission and Supervision (D2)](/relega/diagrams/d2/02-actor-lifecycle-supervision.svg)
*(Source: [`02-actor-lifecycle-supervision.d2`](/relega/diagrams/d2/02-actor-lifecycle-supervision.d2) · [PNG](/relega/diagrams/d2/02-actor-lifecycle-supervision.png))*

## Channel adapters

The key determines which events share state. The adapter determines how to read an event and where to send a reply. The [stream test](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/events.rs) needs only a stream ID and a value. For a conversational agent, the web services, device example, Discord adapter, and Telegram tests share the same [registration scene](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs).

| Adapter | Incoming event | State key | Reply target |
| --- | --- | --- | --- |
| [WebSocket demo](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) | Application-defined `Input` | Conversation ID, stable across reconnects | Current connection |
| [WebRooms](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) | Versioned WS `v = 2` frames | `Address(1, room)` and `Address(2, (room, user))` | Bounded per-connection queue + resumable cursor replay / `GET /rooms/{id}/events` |
| [Device text](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs) | Firmware-decoded text frame | Actor retained by the firmware | Nonblocking board queue |
| [Device sensor](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs) | `Visit` with a command ID | Explicit room address | A fact held until acknowledged |
| [Telegram](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) | Generated `Update` | `(chat_id, sender_id)` by default (`by_chat_and_sender`) | `ChatTarget` (including forum thread IDs) |
| [Discord](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) | `MESSAGE_CREATE` / `INTERACTION_CREATE` (`relega-discord` + `relega-discord-types`) | `(guild, channel, user)`, DM `(channel, user)`, or explicit `(guild, channel)` | Originating `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) |
| [Omni-Channel](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) | Normalized `OmniEvent` across Telegram, Discord, and Web | `OmniKey::PerChannel` or shared `OmniKey::LinkedAccount` via `/link <code>` | Rendered Telegram HTML+Keyboard, Discord Components V2/Modals V2, or Web JSON |

![Authenticated WebRooms & Recovery Flow (D2)](/relega/diagrams/d2/06-webrooms-recovery-flow.svg)
*(Source: [`06-webrooms-recovery-flow.d2`](/relega/diagrams/d2/06-webrooms-recovery-flow.d2) · [PNG](/relega/diagrams/d2/06-webrooms-recovery-flow.png))*

![Standalone Discord Adapter Flow (D2)](/relega/diagrams/d2/07-discord-adapter-flow.svg)
*(Source: [`07-discord-adapter-flow.d2`](/relega/diagrams/d2/07-discord-adapter-flow.d2) · [PNG](/relega/diagrams/d2/07-discord-adapter-flow.png))*

The [room plugin](https://github.com/bondiano/relega/blob/main/examples/room/src/lib.rs) is shared by the device text input and the WebSocket server. The Telegram test shares the registration rules through [`text_scene_with`](https://github.com/bondiano/relega/blob/main/src/telegram/text_scene.rs). Only the adapter needs an HTTP client or a socket. A direct sensor command needs neither. For HTTP, WebSocket, CBOR, MQTT, and peer transport rules, see [transport choices](/relega/docs/messaging/#transports).

The [decision records](/relega/docs/decisions/) cover [static composition](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md), [cluster simulation](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md), and the Telegram-specific contracts for the client, polling, and tests.

## Commands and delivery

An [address](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs) identifies an entity within an application namespace. A worker can move while this address stays stable. The [room](https://github.com/bondiano/relega/blob/main/examples/room/README.md) implements [`Aggregate`](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs). Its `decide` method accepts a `Visit` command or returns a rejection. Its `evolve` method applies the resulting `Visited` event with no I/O. The WebSocket bot calls it as a dialog transition, while the sensor and cluster simulator assign commands explicit IDs.

* The local `Entity` keeps the latest receipt and at most one pending event in memory. The host rejects a new command while the previous event awaits acknowledgment. A reboot loses both records.
* An [entity partition](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md#entity-partitions-and-delivery) orders commands and scopes receipts by namespace, entity ID, and command ID. The default Telegram partition retains bot-wide update IDs. `Finish` records a snapshot and ordered outbound intents. The current owner can acknowledge the head intent. The state machine enforces ordering and authority; the caller supplies evidence of delivery.

The [replication test](https://github.com/bondiano/relega/blob/main/examples/room/tests/replication.rs) verifies that identical visits produce equal state on a local entity and three simulated replicas after a handoff. Retrying external delivery still needs an idempotent recipient or explicit reconciliation.

A local `Ticket` observes an admitted turn. An entity's receipt remembers its last decision. A cluster ticket authorizes a particular sequence under one owner epoch. These have distinct lifetimes and purposes. The [messaging reference](/relega/docs/messaging/#envelope) maps their scopes, and the [domain decision](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/domain.md) explains the bounded local design.

<a id="durable-host"></a>

## Recoverable execution

Implemented in [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs), [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/durable.rs) (SQLite WAL with verified `PRAGMA synchronous = FULL`), and [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs), and exercised by real OS child-process crash matrices, durable Telegram polling and webhooks, [`examples/webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md), and [`examples/discord`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md):

![Durable Two-Transaction Turns, Outbox Unknown and Fact Streams (D2)](/relega/diagrams/d2/03-durable-turn-outbox-streams.svg)
*(Source: [`03-durable-turn-outbox-streams.d2`](/relega/diagrams/d2/03-durable-turn-outbox-streams.d2) · [PNG](/relega/diagrams/d2/03-durable-turn-outbox-streams.png))*

Completion commits state, finalized receipt, dequeued inbox cursor, optional event stream entries, schedule updates, and deferred outbox effects in **one transaction**. A business refusal keeps domain state unchanged while advancing the input cursor. The outbox dispatcher sends only after completion. See [Storage & Persistence](/relega/docs/storage/) for the exact two-transaction flow and crash boundaries.

Direct plugins can still call an external client or enqueue a reply before returning a transition. A transport error may therefore leave a remote action behind even though local state did not change; wrapping a direct plugin in a database transaction cannot roll back an already-sent HTTP call.

SQLite (`SqliteDurableHost`), PostgreSQL (`PostgresDurableHost`), and replicated cluster disks (`relega-cluster-net`) each have independent crash suites; bounded device flash (`relega-device::FlashStore`) is host-verified and cross-built for ESP32, with physical board power-cut tests tracked separately (see [Embedded & ESP32 Guide](/relega/docs/esp32/)). Pick one authority for each address. Optional [event-sourced replay](/relega/docs/storage/#8-event-sourcing-and-safe-two-phase-compaction) calls only pure `evolve` and cannot replace pending outbox effects or a replica's voting metadata.

<a id="cluster"></a>

## Boundary between the protocol and Tokio

**[The cluster protocol is Sans-I/O](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md).** [`Replica::step(&mut self, event: Event) -> Vec<Action>`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/replica.rs) handles one input synchronously. A replica never reads a clock, spawns tasks, or touches the network or disk. Given the same initial state and event sequence, it produces identical actions. The [graph check](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) forbids `relega-cluster` from having any dependencies across every build mode, including tests.

| Component | Ownership |
| --- | --- |
| [`Replica`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/replica.rs) per node, per partition | Paxos promises and votes, committed log prefix, round retries, owner liveness checks, Joint Consensus reconfiguration, and compaction |
| [`Machine`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/chat.rs) inside a replica | Ordered command application, input queues, owner epochs, snapshots, cursors, and outbound intents |
| Driver | Message delivery, persistence, timers, and process boot ID. Deterministic simulations use [`sim::Network`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/sim.rs); live multi-process TCP+mTLS execution uses [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) (`DiskReplicaStore` + `ClusterNode` + `ExternalDeliveryWorker`) |
| Actor worker | After a committed `Begin`, reads the input and snapshot, runs the application transition, and proposes `Finish`. User code executes outside the consensus loop |

The driver must return `Persisted(id)` only after the write completes on disk. The replica buffers dependent replies until then and halts on write failure. On restart, the replica restores its log, promises, and votes from disk. During handoff, the new worker resumes from the committed snapshot and queue under a higher owner epoch. Tokio tasks, in-flight `Future`s, and open connections remain local to their process.

![Multi-Slot Paxos Consensus and Real Disk fsync (D2)](/relega/diagrams/d2/04-paxos-consensus-disk.svg)
*(Source: [`04-paxos-consensus-disk.d2`](/relega/diagrams/d2/04-paxos-consensus-disk.d2) · [PNG](/relega/diagrams/d2/04-paxos-consensus-disk.png))*

![Live Handoff, Epoch Fencing and External Delivery (D2)](/relega/diagrams/d2/05-handoff-fencing-delivery.svg)
*(Source: [`05-handoff-fencing-delivery.d2`](/relega/diagrams/d2/05-handoff-fencing-delivery.d2) · [PNG](/relega/diagrams/d2/05-handoff-fencing-delivery.png))*

<a id="formal-tla-diagrams"></a>

### Formal TLA+ / TLC process diagrams

The consensus, ownership, and Joint Consensus reconfiguration/compaction protocols are formally specified in [`specs/tla/`](https://github.com/bondiano/relega/blob/main/specs/tla/README.md) (`RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla`, and `RelegaReconfigCompaction.tla`) and exhaustively model-checked with TLC (`cargo relega tla`, 0 safety violations across >105M states). The state-machine and trace diagrams below are **extracted directly from TLC `-dump dot`** via [`specs/tla/export_diagrams.py`](https://github.com/bondiano/relega/blob/main/specs/tla/export_diagrams.py):

![RelegaConsensus.tla TLC Quotient Protocol Graph](/relega/diagrams/tla/consensus-protocol-graph.svg)
*(Source: [`RelegaConsensus.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaConsensus.tla) · [`consensus-protocol-graph.dot`](/relega/diagrams/tla/consensus-protocol-graph.dot) · [PNG](/relega/diagrams/tla/consensus-protocol-graph.png))*

![RelegaOwnershipHandoff.tla TLC Quotient Process Graph](/relega/diagrams/tla/ownership-handoff-graph.svg)
*(Source: [`RelegaOwnershipHandoff.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaOwnershipHandoff.tla) · [`ownership-handoff-graph.dot`](/relega/diagrams/tla/ownership-handoff-graph.dot) · [PNG](/relega/diagrams/tla/ownership-handoff-graph.png))*

![Concrete TLC-Verified Fault and Fencing Trace](/relega/diagrams/tla/ownership-tlc-trace.svg)
*(Source: [`RelegaOwnershipHandoff.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaOwnershipHandoff.tla) · [`ownership-tlc-trace.dot`](/relega/diagrams/tla/ownership-tlc-trace.dot) · [PNG](/relega/diagrams/tla/ownership-tlc-trace.png))*

## Principles and workspace layers

Relega is built as a strictly layered Rust workspace (`unsafe_code = "forbid"`, `edition = "2024"`, `resolver = "3"`). Dependencies point strictly downward across layers and are enforced automatically by `cargo relega graph` ([`xtask/src/graph.rs`](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs)).

![Workspace Layers and Channel Topology (D2)](/relega/diagrams/d2/01-architecture-layers.svg)
*(Source: [`01-architecture-layers.d2`](/relega/diagrams/d2/01-architecture-layers.d2) · [PNG](/relega/diagrams/d2/01-architecture-layers.png) · [All diagrams](/relega/docs/diagrams/))*

Each arrow is a verified workspace or transport boundary. The shared [profile source](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) is reused across Telegram, WebChat, WebRooms, Discord, and the ESP32 device example without coupling neutral crates to Telegram.

### Workspace crates

| Layer | Crate | Responsibility | Constraints |
| --- | --- | --- | --- |
| Layer 0 | [`relega-telegram-types`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md) | Telegram Bot API types, deterministic serde codecs, `method_info`, `update_info`, `ChatId`, `TaggedVariant` | Runtime deps limited to `serde` and `serde_json`; totality lint forbids `panic!`/`todo!`/`unimplemented!`/`unreachable!`/`.unwrap(`/`.expect(` |
| Layer 0 | [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) | Replication protocol, actor ownership, IEEE CRC32 codec, deterministic simulation, 64-seed DST, and BFS model checker | `no_std` with `alloc`, zero dependencies; linked by facade for tests only |
| Layer 1 | [`relega-telegram-client`](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md) | Typed Telegram requests, results, JSON, binary parts, inline/payments/reactions, transforms, retries, and Bot API errors | Workspace dep limited to `relega-telegram-types`; transport has no HTTP library coupling |
| Layer 1 | [`relega-core`](https://github.com/bondiano/relega/blob/main/crates/core/README.md) | Typed events, programs, actors, aggregates, messaging contracts, plugins, routes, short waits, scenes, and optional deterministic CBOR (`cbor`) | No runtime dependencies without default features. `cbor` adds `cbor4ii` (`no_std`); `telegram` adds `relega-telegram-types` |
| Layer 2 | [`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md) | `#![no_std]` two-slot CRC32 `FlashStore` and Sans-I/O MQTT 5 `QoS` 1 session engine | Depends only on `relega-core` (`cbor`); cross-compiles for ESP32-C3/C6/Xtensa |
| Layer 2 | [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) | Portable KV, versioned sessions, shared store, deduplication, failure log, schedules, durable host, workflows, and event-sourced replay | Depends only on `relega-core`; zero Tokio or Telegram deps |
| Layer 2 | [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) | Persistent `Flow`, multi-flow `FlowRegistry`/composition/subflows/fork-join, `DurableFlowDriver`, and opt-in live-message `Dialog` engine + 9 widget kinds + nested subdialogs | Default (`Build::Storage`) depends only on `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json`, `thiserror` with zero Tokio or Telegram deps; optional `telegram` adds `relega-telegram-types` and `dialog` adds `relega-telegram-client` |
| Layer 2 | [`relega-i18n`](https://github.com/bondiano/relega/blob/main/crates/i18n/README.md) | Transport-agnostic localization catalogs (memory/JSON/TOML/directory), BCP-47 fallback chains, East Slavic/English pluralization, `TurnScope` locale binding, and optional Telegram helpers | Default (`Build::Actors`) depends only on `relega-core`, `serde_json`, `thiserror`, `toml` with zero Telegram or Tokio deps; optional `telegram` adds `relega-telegram-types` and `relega-telegram-client` |
| Layer 2 | [`relega-telegram-webapp`](https://github.com/bondiano/relega/blob/main/crates/telegram-webapp/README.md) | Telegram Mini Apps `InitData` parsing and HMAC-SHA256 / Ed25519 verification with compile-time `VerifiedInitData` boundary and `answerWebAppQuery` | `Build::WebApp`; zero HTTP, Tokio, or SQLite deps (`cargo relega graph`) |
| Layer 2 | [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md) | File-backed SQLite WAL (`PRAGMA synchronous=FULL`) `SqliteStore` and `SqliteDurableHost` | Depends only on `relega-core`, `relega-storage`, `rusqlite`; zero Tokio or Telegram deps |
| Layer 2 | [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) | PostgreSQL 17 `PostgresKvStore` and multi-record `PostgresDurableHost` with bounded `PgPool` | Opt-in `Build::PostgresBackend`; excluded from minimal, core, storage, and Redis builds (`cargo relega graph`) |
| Layer 2 | [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md) | Redis 7.4 and Valkey 8 `RedisKvStore` with atomic Lua 5.1 CAS and opaque-cursor `SCAN` | Opt-in `Build::RedisBackend`; excluded from minimal, core, storage, and PostgreSQL builds (`cargo relega graph`) |
| Layer 2 | [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) | Live Tokio TCP+mTLS voters (`ClusterNode`), `DiskReplicaStore` (`fsync`), SWIM/HRW placement, Joint Consensus `Reconfigure`, chunked `InstallSnapshot`, opt-in `AutoMigrationController`, and `ExternalDeliveryWorker` | Depends only on `relega-cluster` at runtime; zero Telegram or SQLite deps |
| Adapter | [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) | Opt-in Telegram webhook, single-receiver polling, and non-idempotent outbox worker bridge over `ClusterNode` | Isolated in `Build::ClusterTelegram`; never leaks Telegram types into `relega-cluster-net` |
| Macros | [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) | `#[derive(BotCommands)]`, `#[derive(Scene)]`, `#[derive(FlowStep)]`, `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, and `dialog!` | Standard `proc_macro` only |
| HTTP | [`relega-telegram-http`](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) | Shared validation and adapter errors | No network I/O |
| Adapter | [`relega-telegram-reqwest`](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/README.md) | Async HTTP, TLS, and multipart | `relega-telegram-client` and `relega-telegram-http`; runs on the application's Tokio runtime |
| Adapter | [`relega-telegram-ureq`](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) | Sync HTTP, TLS, and multipart | `relega-telegram-client` and `relega-telegram-http`; no Tokio |
| Adapter | [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) | Per-key queues, supervision, telemetry, health probe, `JobRunner`/`Scheduler`, and optional Telegram polling, webhook core, outbound request queue, roles, commands, and albums | Uses `relega-core`. Only the `telegram` feature adds `relega-telegram-client`, `serde_json`, `getrandom` |
| Adapter | [`relega-axum`](https://github.com/bondiano/relega/blob/main/crates/axum/README.md) | Thin Axum 0.8 HTTP webhook adapter with zero-byte `401` and streaming `413` | Opt-in behind `relega` feature `axum`; excluded from minimal/default facade builds |
| Example | [`relega-room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md) | Shared registration scene, `GroupRoom`, visitor counter, and ESP32 device adapter | Only core at runtime. Host tests use the cluster simulator |
| Example | [`relega-webchat`](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) | Anonymous WebSocket demo | Builds with `telegram` disabled on both core and registry |
| Example | [`relega-webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) | Authenticated rooms and `v = 2` recovery on `MemoryDurableHost` / `ClusterNode`, plus optional SQLite WAL (`--features durable`) | Default build has zero Telegram and zero SQLite/rusqlite (`cargo relega graph`) |
| Example | [`relega-discord-example`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) | Standalone native Discord API v10 adapter (`relega-discord`, zero `twilight`), plus optional SQLite outbox (`--features durable`) | Default build has zero Telegram, zero `twilight`, and zero SQLite/rusqlite (`cargo relega graph`) |
| Example | [`relega-omnichannel-example`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) | Single `SupportDeskActor` running simultaneously on Telegram, Discord, and Web (Axum) over SQLite with `/link <code>` handoff | Uses `relega-omni` (`all-channels`), `relega-sqlite`, and Axum |
| Example | [`relega-group`](https://github.com/bondiano/relega/blob/main/examples/group/README.md) | Group bot with personal/group/global SQLite counters, persisted `/remind` jobs, and scoped menus | Uses `relega-sqlite`, `relega-storage`, and `relega-tokio` |
| Example | [`relega-webhook-example`](https://github.com/bondiano/relega/blob/main/examples/webhook/README.md) | Embedded Telegram webhook inside an existing Axum HTTP app | Uses `relega` with `default-features = false, features = ["axum"]` |
| Example | [`relega-restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) | Bella Vista restaurant booking example with live-message dialogs, widgets, embedded address subdialog, RU/EN TOML catalogs, and SQLite OS crash matrix | Uses `relega-flow` (`dialog`) and `relega-i18n` (`telegram`), with `relega-sqlite` and `relega-testing` (`dialog`) in dev-dependencies |
| Example | [`relega-store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md) | Store example with deep links, inline pagination, Stars/fiat payments, pre-checkout priority, idempotent fulfillment, and paid media | Uses `relega` (`tokio`) and `relega-sqlite` |
| Facade | [`relega`](https://github.com/bondiano/relega/blob/main/src/lib.rs) | Actor APIs with Telegram bindings | `reqwest` and `flow` enabled by default; `dialog`, `i18n`, `webapp`, `regex`, `ureq`, `tokio`, and `axum` enabled independently |
| Testing | [`relega-testing`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) | Scenario execution through `Program`, call log, state assertions, concurrent `rig` (`tokio`), and `DialogDriver`/render/graph snapshots (`dialog`) | Default and `dialog` builds remain HTTP- and Tokio-free (`cargo relega graph`); linked by facade for tests and examples only |
| Harness | [`xtask`](https://github.com/bondiano/relega/blob/main/xtask/README.md) | `cargo relega`: `graph`, `codegen`, `api-check`, `style`, `lint`, `test` (incl. `backends`), `tla`, `bench`, `doc`, `check` | Internal dependencies `∅` |

<a id="bot-api-model-without-invalid-states"></a>

## Telegram Bot API model

Code generator [`xtask/src/codegen.rs`](https://github.com/bondiano/relega/blob/main/xtask/src/codegen.rs) reads [`codegen/telegram/api.json`](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) and enforces five strict rules:

1. **Constant tags never leak into struct fields.** Across all 183 tagged subtypes (`MessageOriginUser`, `ChatMemberOwner`, `InputMediaPhoto`, `RichTextBold`, etc.), the constant discriminator field (`type`/`status`/`source`) is stripped from the struct and moved into [`TaggedVariant`](https://github.com/bondiano/relega/blob/main/crates/telegram-types/src/primitives.rs) — making it impossible to construct a `ChatMemberOwner` with status `"kicked"`.
2. **Standalone uses of tagged subtypes keep their tag.** Fields such as `InputRichBlockPhoto.photo: InputMediaPhoto` automatically receive `#[serde(with = "crate::codec::tagged")]`, so `"type": "photo"` is emitted exactly once on serialization and validated on deserialization.
3. **Deterministic codecs instead of blind `#[serde(untagged)]`.**
   - 26 standard unions use `#[serde(tag = "...")]`.
   - `MaybeInaccessibleMessage` discriminates variants using the official `date == 0` invariant.
   - `RichText` dispatches on JSON type (`String`, `Array`, `Object["type"]`).
   - `InlineQueryResult` distinguishes 7 cached/uncached pairs by their `*_file_id` field.
   - `InputMessageContent` dispatches by unique required keys.
4. **Acyclicity verified during codegen.** Tarjan SCC detects recursive cycles (`Message` ↔ `MaybeInaccessibleMessage`, `RichText` ↔ `RichText*`), inserts `Box<T>` surgically, and re-verifies the graph to ensure no unbroken cycles remain.
5. **Fail-closed method and update tables.** Any new method added in a future Bot API release must be classified in the idempotency table, or `cargo relega codegen` fails with the method name; all 29 `Update` fields compile into `#[non_exhaustive] pub enum UpdateKind`.

## Client contract

The [request generator](https://github.com/bondiano/relega/blob/main/xtask/src/codegen/requests.rs) reads `fields` and `returns` for every method. Each request type defines `Request::METHOD` and `Request::Output`. Required fields go to the constructor, while optional fields get builder methods named after the parameters. Ephemeral replies also get a second constructor, `for_callback`. Field-combination constraints described only in the spec's prose are validated [separately](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/validate.rs) before sending.

`Client<T>` calls `Transport::post_json` or passes fields and files to `Transport::post_multipart`. The transport owns HTTP and the bot token. The [contract check](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/contract.rs) parses the spec independently of the generator. [Incoming event parsing](https://github.com/bondiano/relega/blob/main/xtask/src/codegen/updates.rs) returns a borrowed view of `Update`'s payload, preserving unknown fields while leaving session and handler selection to the framework.

## HTTP and runtime

**The Telegram facade defaults to reqwest on the application's Tokio runtime.** At the plugin level, a bound like `A: Execute<SendMessage>` is enough. When assembling the application, Rust substitutes the concrete type `A`: the networked client is `Client<ReqwestTransport>`, unit tests can pass a [single-method mock](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/client.rs), and serialization checks can use [`Client<Mock>`](https://github.com/bondiano/relega/blob/main/crates/testing/src/mock.rs). There is no `dyn`, `BoxFuture`, or runtime type parameter at these boundaries.

| Use case | Application dependency | What executes the request |
| --- | --- | --- |
| Polling bot | `relega` with default features and `features = ["tokio"]` | `relega::telegram(token)?` and `relega::runtime::Polling` on the app's Tokio runtime |
| Custom update source with actors | `relega-tokio` or facade with `default-features = false, features = ["tokio"]` | `Polling::from_updates(api, actors, retry)` uses `Execute<GetUpdates>` and the supplied retry classifier on a prepared endpoint |
| Synchronous app | `relega-telegram-ureq` or facade with `default-features = false, features = ["ureq"]` | `telegram_sync(token)?.execute_sync(GetMe::new())?` on the calling thread |
| Standalone task without a bot | `relega-telegram-reqwest` | The [same adapter](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/examples/send_message.rs) without `relega-core` |
| Custom HTTP client or executor | `relega-telegram-client` or `relega` with `default-features = false` | `Client::new(my_transport)`; the `Transport` implementation controls I/O |
| [ESP32, ESP32-C3, and ESP32-C6](/relega/docs/esp32/) | `relega` with `default-features = false`, `no_std`, and `alloc` | Firmware supplies the allocator, HTTPS transport, and executor for the [async bot](https://github.com/bondiano/relega/blob/main/examples/esp32.rs) |
| Offline scenario | `relega-testing` | Events are fed to the actor directly; requests are recorded in a log |
| Network with controlled faults | `relega-cluster` | `sim::Network` controls packet delivery, persistence, and virtual time |

The default choice lives in the facade. [Cargo unifies features](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification): if any dependency enables a crate's default features, turning them off in another dependency does not remove the adapter from the build. Portable plugins therefore depend directly on `relega-telegram-client` or `relega-core`, neither of which has an HTTP feature. The [graph check](https://github.com/bondiano/relega/blob/main/xtask/src/graph.rs) resolves and checks dependencies for those crates and the minimal facade separately.

### How much the client depends on a runtime

In [Frankenstein 0.54.0](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/Cargo.toml#L20-L48), default features expose only types without HTTP. `trait-sync` and `trait-async` enable traits for custom transports, while built-in implementations are pulled in via `client-ureq` and `client-reqwest`. Its [async trait](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/src/trait_async.rs#L79-L87) uses `async-trait` and drops the `Send` bound on WASM.

In Relega, [models](https://github.com/bondiano/relega/blob/main/crates/telegram-types/README.md), the [client](https://github.com/bondiano/relega/blob/main/crates/telegram-client/README.md#choosing-an-execution-mode), transports, and the bot runtime are separate crates. All three client modes are available without feature flags: `execute_sync` runs on the calling thread, `execute_local` allows `Rc` and `!Send` futures on any platform, and `Execute<R>` returns `impl Future + Send`. In the [independence tests](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/independent.rs), all three share the same request-preparation and response-parsing code. Built-in adapters cover reqwest and ureq; for browsers, the application supplies a transport. Running actor tasks requires `Send`.

### Why these transports

[Async reqwest](https://docs.rs/reqwest/0.13.5/reqwest/) provides connection pooling and multipart uploads. On native targets it requires Tokio. The transport accepts [HTTP client settings](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/src/builder.rs) so redirects and retries can be configured before building the pool — for instance, after a dropped connection during `sendMessage`, it is unknown whether Telegram received the message. Error conversion [strips the URL](https://docs.rs/reqwest/0.13.5/reqwest/struct.Error.html) containing the bot token from diagnostics. Default TLS is [native-tls](https://docs.rs/native-tls/latest/native_tls/), which requires OpenSSL on Linux.

[Synchronous ureq](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/README.md) blocks the calling thread and needs no executor. Both clients share [common rules](https://github.com/bondiano/relega/blob/main/crates/telegram-http/README.md) and [HTTP integration checks](https://github.com/bondiano/relega/blob/main/crates/telegram-ureq/tests/http.rs). See [alternatives and trade-offs](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/http-transports.md).

### Where Tokio is needed

The async client and handlers return standard futures. An actor processes a single event via `receive`. Deciding when to poll futures and which tasks to cancel on shutdown belongs to the application. The HTTP adapter never creates a runtime or calls `block_on`. A [manually configured Tokio runtime](https://docs.rs/tokio/latest/tokio/runtime/struct.Builder.html#method.enable_all) must enable timers and I/O.

In the [registry](https://github.com/bondiano/relega/blob/main/crates/tokio/src/registry.rs), Tokio manages actor tasks, bounded queues, timers, and cancellation. In [polling](https://github.com/bondiano/relega/blob/main/crates/tokio/src/polling.rs), the same runtime interrupts in-flight requests and backpressure waits during shutdown. [Session keys](https://github.com/bondiano/relega/blob/main/crates/core/src/session.rs) and state transitions can be tested without spawning tasks. A generic `Runtime` trait would force unified rules for `spawn`, cancellation, time, and channels from a single runtime.

## Telegram bot execution

With the `telegram` feature, [`Bot<S, E, D>`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) defaults to `Update` events and `ChatActor<S>` aliases `Actor<S, Update>`. The Telegram call site in [`text_scene`](https://github.com/bondiano/relega/blob/main/src/telegram/text_scene.rs) lives in the facade; the client can also be used from background tasks without the core.

The [accepted ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/static-bot.md) details plugin types, transition semantics, and benchmark results. The [end-to-end test](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) exercises the public API. [`Router`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) implements `Plugin` once a route group no longer requires pending permission grants. Plain handler functions receive the event, an optional `Grant<G>`, and extracted parameters. In the [admin example](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs), dispatch depends on the active step while guards and middleware wrap the entire group.

[Test scenarios](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) create one `ChatActor` per key. `conversation()` and `Registry` share the same `session_key` setting and default. An [end-to-end test](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/admission.rs) compares isolated and shared forms for group members. After each `receive`, scenarios can assert both session state and new `Client` calls.

Use the [behavior checks](/relega/docs/dx/#behavior) and [Testing Guide](/relega/docs/testing/) to select the smallest verification suite for any subsystem.
