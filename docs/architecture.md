# Relega Architecture

[Project root](../README.md) · [Process Diagrams (TLA+ & D2)](diagrams/README.md) · [Messaging and recovery](messaging.md) · [Decisions](decisions/README.md) · [Development](dx.md) · [Roadmap](roadmap.md) · [Crate graph](#principles-and-workspace-layers)

The architecture separates **application decisions**, **state ownership** and **channel I/O**. The first is portable. The second determines which failures the application can recover from. The third translates between a typed event and a particular endpoint.

| When building… | Application | Owner and execution | What survives |
| --- | --- | --- | --- |
| A small sensor | [Room aggregate](../examples/room/src/lib.rs) | [Local entity](../crates/core/src/domain.rs), called synchronously | Latest receipt and one pending fact for the lifetime of the entity |
| A text bot | [Registration scene](../examples/shared/profile.rs) and application plugins | A direct actor, or one actor per key in a [Tokio registry](../crates/tokio/README.md) | State outlives one input and can outlive a connection. A process restart loses it |
| A single-host or SQL durable service | Pure decision and deferred effects ([`S7`](roadmap/storage.md#s7), [`MSG2`–`MSG3`](roadmap/messaging.md), [`MSG5`](roadmap/messaging.md#msg5), [`S8`](roadmap/storage.md#s8)) | [`SqliteDurableHost`](../crates/sqlite/src/durable.rs) (WAL, `synchronous=FULL`) or [`PostgresDurableHost`](../crates/postgres/README.md) (PostgreSQL 17) | Accepted inputs, receipts, versioned state, `MSG3` streams, `MSG5` schedules, `S8` checkpoints, and `Unknown` outbox effects across OS process crashes |
| A replicated multi-process service | Room, webrooms (`A4`), or registered chat | [`relega-cluster-net`](../crates/cluster-net/src/lib.rs) (3 TCP+mTLS voters + `DiskReplicaStore` `fsync`) | Quorum-ordered inputs, snapshots, fenced epochs, live handoff (`R5`/`R6`), and `DM4` external delivery claims |

The Rust call paths are separate. A local `Registry` does not transparently replicate its actors. A worker in a simulation explicitly loads a snapshot, runs application logic and proposes the result.

## Stateful agents and actor execution

An agent is a program with state that outlives a single event. The application defines the state type `S`, the event type `M` and the key `K` that identifies an instance. A shared [`Program<S, E, D, M>`](../crates/core/src/bot.rs) handles events using dependencies `D` and reports errors of type `E`. An [`Actor<S, M>`](../crates/core/src/bot.rs) owns one instance's state. It runs one turn at a time and replaces the state only on `Change::Set`.

**Local execution.** Applications can call `Actor::receive` directly, as in the [counter test](../crates/core/tests/agents.rs). For concurrent agents, [`Registry::keyed`](../crates/tokio/README.md#application-events) maps each event to a key, creates one owner per active key and feeds it from a bounded FIFO queue. The [ownership guarantee](decisions/accepted/architecture/session-actors.md) applies within that registry. Admission is in memory.

**Distributed execution (`S6`, `R5`, `R6`, `DM4`).** In [`relega-cluster`](#cluster) and its live Tokio TCP+mTLS driver [`relega-cluster-net`](../crates/cluster-net/src/lib.rs), a 3-voter replicated log orders inputs on real `fsync` disks (`DiskReplicaStore`) and records who can commit a turn. On [handoff](decisions/proposed/architecture/distributed-chats.md#handoff), a new worker takes over the same key, snapshot and pending inputs while fencing the previous owner's epoch.

![Actor Lifecycle, Admission and Supervision (D2)](diagrams/d2/02-actor-lifecycle-supervision.svg)
*(Source: [`02-actor-lifecycle-supervision.d2`](diagrams/d2/02-actor-lifecycle-supervision.d2) · [PNG](diagrams/d2/02-actor-lifecycle-supervision.png))*

## Channel adapters

The key determines which events share state. The adapter determines how to read an event and where to send a reply. The [stream test](../crates/tokio/tests/events.rs) needs only a stream ID and a value. For a conversational agent, the web service, device example and Telegram test use the same [registration scene](../examples/shared/profile.rs).

| Adapter | Incoming event | State key | Reply target |
| --- | --- | --- | --- |
| [WebSocket demo (`A2`)](../examples/webchat/src/main.rs) | Application-defined `Input` | Conversation ID, stable across reconnects | Current connection |
| [WebRooms (`A3`/`A4`)](../examples/webrooms/README.md) | Versioned WS `v = 2` frames | `Address(1, room)` and `Address(2, (room, user))` | Bounded per-connection queue + `MSG3` cursor replay / `GET /rooms/{id}/events` |
| [Device text](../examples/room/examples/device.rs) | Firmware-decoded text frame | Actor retained by the firmware | Nonblocking board queue |
| [Device sensor](../examples/room/examples/device.rs) | `Visit` with a command ID | Explicit room address | A fact held until acknowledged |
| [Telegram](../tests/scenes.rs) | Generated `Update` | [Chat and sender](roadmap/runtime.md#r1) by default | Message context |
| [Discord (`A5`)](../examples/discord/README.md) | `MESSAGE_CREATE` / `INTERACTION_CREATE` (`twilight-model`) | `(guild, channel, user)`, DM `(channel, user)`, or explicit `(guild, channel)` | Originating `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) |

![Authenticated WebRooms & Recovery Flow (D2)](diagrams/d2/06-webrooms-a3-a4-flow.svg)
*(Source: [`06-webrooms-a3-a4-flow.d2`](diagrams/d2/06-webrooms-a3-a4-flow.d2) · [PNG](diagrams/d2/06-webrooms-a3-a4-flow.png))*

![Standalone Discord Adapter Flow (D2)](diagrams/d2/07-discord-adapter-a5-flow.svg)
*(Source: [`07-discord-adapter-a5-flow.d2`](diagrams/d2/07-discord-adapter-a5-flow.d2) · [PNG](diagrams/d2/07-discord-adapter-a5-flow.png))*

The [room plugin](../examples/room/src/lib.rs) is shared by the device text input and the WebSocket server. The Telegram test shares the registration rules through [`text_scene_with`](../src/text_scene.rs). Only the adapter needs an HTTP client or a socket. A direct sensor command needs neither. For the proposed HTTP, WSS, MQTT and peer profiles, see [transport choices](messaging.md#transports).

The [decision records](decisions/README.md) cover [static composition](decisions/accepted/architecture/static-bot.md), [cluster simulation](decisions/accepted/architecture/cluster-core.md) and the Telegram-specific contracts for the client, polling and tests.

## Commands and delivery

An [address](../crates/core/src/domain.rs) identifies an entity within an application namespace. A worker can move while this address stays stable. The [room](../examples/room/README.md) implements [`Aggregate`](roadmap/domains.md#dm2). Its `decide` method accepts a `Visit` command or returns a rejection. Its `evolve` method applies the resulting `Visited` event. This calculation has no I/O. The WebSocket bot calls it as a dialog transition. The sensor and the simulator give commands explicit IDs.

* The local `Entity` keeps the latest receipt and at most one pending event in memory. The host rejects a new command while the previous event awaits acknowledgment. A reboot loses both records.
* An [entity partition](../crates/cluster/README.md#entity-partitions-and-delivery) orders commands and scopes receipts by namespace, entity ID and command ID. The default Telegram partition retains bot-wide update IDs. `Finish` records a snapshot and the ordered effects. The current owner can acknowledge the first effect. The machine checks ordering and authority. The caller must supply evidence of delivery.

The [same visits](../examples/room/tests/replication.rs) produce equal states on a local entity and three simulated replicas after a handoff. Retrying external delivery still needs an idempotent recipient or reconciliation.

A local `Ticket` observes an admitted turn. An entity's receipt remembers its last decision. A cluster ticket authorizes a particular sequence under one owner epoch. These have different lifetimes and purposes. The [messaging reference](messaging.md#envelope) maps the scopes, and the [domain decision](decisions/accepted/architecture/domain.md) explains the bounded local design.

<a id="durable-host"></a>

## Recoverable execution (`S7`, `MSG2`, `MSG3`)

Implemented in [`relega-storage`](../crates/storage/src/durable.rs) and [`relega-sqlite`](../crates/sqlite/src/durable.rs) (SQLite WAL with verified `PRAGMA synchronous = FULL`), and exercised by real OS child-process crash matrices, durable Telegram polling (`R2`), [`examples/webrooms`](../examples/webrooms/README.md) (`A4`), and [`examples/discord`](../examples/discord/README.md) (`A5`):

![Durable Two-Transaction Turns, Outbox Unknown and MSG3 Streams (D2)](diagrams/d2/03-durable-turn-outbox-msg3.svg)
*(Source: [`03-durable-turn-outbox-msg3.d2`](diagrams/d2/03-durable-turn-outbox-msg3.d2) · [PNG](diagrams/d2/03-durable-turn-outbox-msg3.png))*

The two outputs of completion belong to **one transaction**. A refusal keeps domain state unchanged and advances the input cursor. Optional event history and timer changes share the commit. The dispatcher sends only after completion. The [recovery tests](roadmap/storage.md#s7) cover both crash boundaries, including a lost send response.

Current plugins can call an external client or enqueue a reply before returning a transition. A transport error may therefore leave a remote action behind even though local state did not change. Wrapping that plugin in a database transaction cannot roll back a remote action. The existing direct API remains available.

[SQLite (`S7`)](../crates/sqlite/src/durable.rs), [PostgreSQL (`S5`/`S7`/`S8`)](../crates/postgres/README.md), and [replicated storage (`S6`)](../crates/cluster-net/src/lib.rs) each have independent crash suites; bounded [device flash (`FlashStore`)](../crates/device/README.md) is host-verified and awaits physical ESP32 power-loss runs (`H4`–`H5`). Pick one authority for each address. An offline device can own a local counter and publish facts to a remote projection while the server owns desired configuration. [Optional event replay](roadmap/storage.md#s8) calls only `evolve`. It cannot replace pending effects or a replica's voting metadata.

<a id="cluster"></a>

## Boundary between the protocol and Tokio

**[The cluster protocol is Sans-I/O](decisions/accepted/architecture/cluster-core.md).** [`Replica::step(&mut self, event: Event) -> Vec<Action>`](../crates/cluster/src/replica.rs) handles one input synchronously. A replica never reads a clock, spawns tasks, or touches the network or disk. Given the same initial state and event sequence, it produces identical actions. The [graph check](../xtask/src/graph.rs) forbids `relega-cluster` from having any dependencies across every build mode, including tests.

| Component | Ownership |
| --- | --- |
| [`Replica`](../crates/cluster/src/replica.rs) per node, per partition | Paxos promises and votes, committed log prefix, round retries, owner liveness checks |
| [`Machine`](../crates/cluster/src/chat.rs) inside a replica | Ordered command application, input queues, owner epochs, snapshots, cursors, and outbound intents |
| Driver | Message delivery, persistence, timers, and process boot ID. Deterministic simulations use [`sim::Network`](../crates/cluster/src/sim.rs); live multi-process TCP+mTLS execution uses [`relega-cluster-net`](../crates/cluster-net/src/lib.rs) (`DiskReplicaStore` + `ClusterNode` + `ExternalDeliveryWorker`) |
| Actor worker | After a committed `Begin`, reads the input and snapshot, runs the DSL transition, and proposes `Finish`. User code executes outside the replication loop |

The driver must return `Persisted(id)` only after the write completes. The replica buffers dependent replies until then and halts on write failure. On restart, the replica restores the log, promises and votes from disk. During handoff, the new worker resumes from the committed snapshot and queue under a new owner epoch. Tokio tasks, in-flight `Future`s and open connections stay local.

![Multi-Slot Paxos Consensus and Real Disk fsync (D2)](diagrams/d2/04-paxos-consensus-s6.svg)
*(Source: [`04-paxos-consensus-s6.d2`](diagrams/d2/04-paxos-consensus-s6.d2) · [PNG](diagrams/d2/04-paxos-consensus-s6.png))*

![Live Handoff, Epoch Fencing and DM4 External Delivery (D2)](diagrams/d2/05-handoff-fencing-dm4.svg)
*(Source: [`05-handoff-fencing-dm4.d2`](diagrams/d2/05-handoff-fencing-dm4.d2) · [PNG](diagrams/d2/05-handoff-fencing-dm4.png))*

<a id="formal-tla-diagrams"></a>

### Formal TLA+ / TLC process diagrams

The consensus, ownership, and Joint Consensus reconfiguration/compaction protocols are formally specified in [`specs/tla/`](../specs/tla/README.md) (`RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla`, and `RelegaReconfigCompaction.tla`) and exhaustively model-checked with TLC (`cargo relega tla`, 0 safety violations across >105M states). The state-machine and trace diagrams below are **extracted directly from TLC `-dump dot`** via [`specs/tla/export_diagrams.py`](../specs/tla/export_diagrams.py):

![RelegaConsensus.tla TLC Quotient Protocol Graph](diagrams/tla/consensus-protocol-graph.svg)
*(Source: [`RelegaConsensus.tla`](../specs/tla/RelegaConsensus.tla) · [`consensus-protocol-graph.dot`](diagrams/tla/consensus-protocol-graph.dot) · [PNG](diagrams/tla/consensus-protocol-graph.png))*

![RelegaOwnershipHandoff.tla TLC Quotient Process Graph](diagrams/tla/ownership-handoff-graph.svg)
*(Source: [`RelegaOwnershipHandoff.tla`](../specs/tla/RelegaOwnershipHandoff.tla) · [`ownership-handoff-graph.dot`](diagrams/tla/ownership-handoff-graph.dot) · [PNG](diagrams/tla/ownership-handoff-graph.png))*

![Concrete TLC-Verified Fault and Fencing Trace](diagrams/tla/ownership-tlc-trace.svg)
*(Source: [`RelegaOwnershipHandoff.tla`](../specs/tla/RelegaOwnershipHandoff.tla) · [`ownership-tlc-trace.dot`](diagrams/tla/ownership-tlc-trace.dot) · [PNG](diagrams/tla/ownership-tlc-trace.png))*

## Principles and workspace layers

Relega is built as a strictly layered Rust workspace (`unsafe_code = "forbid"`, `edition = "2024"`, `resolver = "3"`). Dependencies point strictly downward across layers and are enforced automatically by `cargo relega graph` ([`xtask/src/graph.rs`](../xtask/src/graph.rs)).

![Workspace Layers and Channel Topology (D2)](diagrams/d2/01-architecture-layers.svg)
*(Source: [`01-architecture-layers.d2`](diagrams/d2/01-architecture-layers.d2) · [PNG](diagrams/d2/01-architecture-layers.png) · [All diagrams](diagrams/README.md))*

Each arrow is a verified workspace or transport boundary. The shared [profile source](../examples/shared/profile.rs) is reused across Telegram, WebChat, WebRooms, and Discord without coupling neutral crates to Telegram.

### Current crates

| Layer | Crate | Responsibility | Constraints |
| --- | --- | --- | --- |
| Layer 0 | [`relega-types`](../crates/types/README.md) | Telegram Bot API types, deterministic serde codecs, `method_info`, `update_info`, `ChatId`, `TaggedVariant` | Runtime deps limited to `serde` and `serde_json`; totality lint forbids `panic!`/`todo!`/`unimplemented!`/`unreachable!`/`.unwrap(`/`.expect(` |
| Layer 0 | [`relega-cluster`](../crates/cluster/README.md) | Replication protocol, actor ownership, IEEE CRC32 codec, deterministic simulation, 64-seed DST, and BFS model checker | `no_std` with `alloc`, zero dependencies; linked by facade for tests only |
| Layer 1 | [`relega-client`](../crates/client/README.md) | Typed Telegram requests, results, JSON, binary parts, and Bot API errors | Workspace dep limited to `relega-types`; transport has no HTTP library coupling |
| Layer 1 | [`relega-core`](../crates/core/README.md) | Typed events, programs, actors, aggregates, `MSG1` contracts, routes, scenes, and optional deterministic CBOR (`cbor`) | No runtime dependencies without default features. `cbor` adds `cbor4ii` (`no_std`); `telegram` adds `relega-types` |
| Layer 2 | [`relega-device`](../crates/device/README.md) | `#![no_std]` two-slot CRC32 `FlashStore` (`AC-FLASH`) and Sans-I/O MQTT 5 `QoS` 1 session engine (`AC-MSG4.3`) | Depends only on `relega-core` (`cbor`); cross-compiles for ESP32-C3/C6/Xtensa |
| Layer 2 | [`relega-storage`](../crates/storage/src/lib.rs) | Portable `S1`–`S4`/`S7`/`S8`/`MSG2`/`MSG3`/`MSG5` contracts, `MemoryStore`, `MemoryDurableHost`, `EventSourcedReplayEngine`, `KvScheduleStore`, and pure `WorkflowMachine` | Depends only on `relega-core`; zero Tokio or Telegram deps |
| Layer 2 | [`relega-flow`](../crates/flow/README.md) | Persistent `Flow` (`D2`), multi-flow `FlowRegistry`/composition/subflows/fork-join (`D3`), `DurableFlowDriver` (`MSG5`), and opt-in live-message `Dialog` engine + 9 widget kinds + nested subdialogs (`D4`/`D5`) | Default (`Build::Storage`) depends only on `relega-core`, `relega-macros`, `relega-storage`, `serde`, `serde_json`, `thiserror` with zero Tokio or Telegram deps; optional `telegram` adds `relega-types` and `dialog` adds `relega-client` |
| Layer 2 | [`relega-i18n`](../crates/i18n/README.md) | Transport-agnostic localization catalogs (`E3`: memory/JSON/TOML/directory), BCP-47 fallback chains, East Slavic/English pluralization, `TurnScope` locale binding, and optional Telegram helpers | Default (`Build::Actors`) depends only on `relega-core`, `serde_json`, `thiserror`, `toml` with zero Telegram or Tokio deps; optional `telegram` adds `relega-types` and `relega-client` |
| Layer 2 | [`relega-webapp`](../crates/webapp/README.md) | Telegram Mini Apps `InitData` parsing and HMAC-SHA256 / Ed25519 verification (`E4`) with compile-time `VerifiedInitData` boundary and `answerWebAppQuery` | `Build::WebApp`; zero HTTP, Tokio, or SQLite deps (`cargo relega graph`) |
| Layer 2 | [`relega-sqlite`](../crates/sqlite/src/lib.rs) | File-backed SQLite WAL (`PRAGMA synchronous=FULL`) `SqliteStore` and `SqliteDurableHost` (`S7`/`S8`/`MSG2`/`MSG3`/`MSG5`) | Depends only on `relega-core`, `relega-storage`, `rusqlite`; zero Tokio or Telegram deps |
| Layer 2 | [`relega-postgres`](../crates/postgres/README.md) | PostgreSQL 17 `PostgresKvStore` (`S1`/`S2`/`S4`/`S5`) and multi-record `PostgresDurableHost` (`S7`/`S8`/`MSG2`/`MSG3`/`MSG5`) with bounded `PgPool` | Opt-in `Build::PostgresBackend`; excluded from minimal, core, storage, and Redis builds (`cargo relega graph`) |
| Layer 2 | [`relega-redis`](../crates/redis/README.md) | Redis 7.4 and Valkey 8 `RedisKvStore` (`S1`/`S2`/`S4`/`S5`) with atomic Lua 5.1 CAS and opaque-cursor `SCAN` | Opt-in `Build::RedisBackend`; excluded from minimal, core, storage, and PostgreSQL builds (`cargo relega graph`) |
| Layer 2 | [`relega-cluster-net`](../crates/cluster-net/src/lib.rs) | Live Tokio TCP+mTLS voters (`ClusterNode`), `DiskReplicaStore` (`fsync`), SWIM/HRW placement, Joint Consensus `Reconfigure`, chunked `InstallSnapshot`, opt-in `AutoMigrationController`, and `ExternalDeliveryWorker` | Depends only on `relega-cluster` at runtime; zero Telegram or SQLite deps |
| Adapter | [`relega-cluster-telegram`](../crates/cluster-telegram/README.md) | Opt-in Telegram webhook (`R4 + S6`), polling (`R2 + S6`), and non-idempotent outbox worker bridge over `ClusterNode` | Isolated in `Build::ClusterTelegram`; never leaks Telegram types into `relega-cluster-net` |
| Macros | [`relega-macros`](../crates/macros/README.md) | `#[derive(Scene)]` and `#[derive(FlowStep)]` implementations | Standard `proc_macro` only |
| HTTP | [`relega-http`](../crates/http/README.md) | Shared validation and adapter errors | No network I/O |
| Adapter | [`relega-reqwest`](../crates/reqwest/README.md) | Async HTTP, TLS, and multipart | `relega-client` and `relega-http`; runs on the application's Tokio runtime |
| Adapter | [`relega-ureq`](../crates/ureq/README.md) | Sync HTTP, TLS, and multipart | `relega-client` and `relega-http`; no Tokio |
| Adapter | [`relega-tokio`](../crates/tokio/README.md) | Per-key queues, supervision (`R3`), telemetry, health probe, `JobRunner`/`Scheduler` (`S4`), and optional Telegram polling (`R2`) & webhook core (`R4`) | Uses `relega-core`. Only the `telegram` feature adds `relega-client`, `serde_json`, `getrandom` |
| Adapter | [`relega-axum`](../crates/axum/README.md) | Thin Axum 0.8 HTTP webhook adapter (`R4`) with zero-byte `401` and streaming `413` | Opt-in behind `relega` feature `axum`; excluded from minimal/default facade builds |
| Example | [`relega-room`](../examples/room/README.md) | Shared registration scene, `GroupRoom`, visitor counter and ESP32 device adapter | Only core at runtime. Host tests use the cluster simulator |
| Example | [`relega-webchat`](../examples/webchat/README.md) | Anonymous WebSocket demo (`A2`) | Builds with `telegram` disabled on both core and registry |
| Example | [`relega-webrooms`](../examples/webrooms/README.md) | Authenticated rooms (`A3`) and v2 recovery (`A4`) on `MemoryDurableHost` / `ClusterNode`, plus optional SQLite WAL (`--features durable`) | Default build has zero Telegram and zero SQLite/rusqlite (`cargo relega graph`) |
| Example | [`relega-discord`](../examples/discord/README.md) | Standalone Discord adapter (`A5`) on `twilight` 0.18, plus optional SQLite outbox (`--features durable`) | Default build has zero Telegram and zero SQLite/rusqlite (`cargo relega graph`) |
| Example | [`relega-webhook-example`](../examples/webhook/README.md) | Embedded Telegram webhook inside an existing Axum HTTP app (Example 09, `R4`) | Uses `relega` with `default-features = false, features = ["axum"]` |
| Example | [`relega-restaurant`](../examples/restaurant/README.md) | M4 Bella Vista restaurant booking example (`D4`/`D5`/`E3`/`T3`) with live-message dialogs, 9 widgets, embedded address subdialog, RU/EN TOML catalogs, and SQLite OS child-process crash matrix | Example binary (`relega-restaurant`); uses `relega-flow` (`dialog`) and `relega-i18n` (`telegram`), with `relega-sqlite` and `relega-testing` (`dialog`) in dev-dependencies |
| Example | [`relega-store`](../examples/store/README.md) | M5 Store example (Example 10, `E1` deep links/inline pagination + `E2` Stars/fiat payments, `C6` pre-checkout priority, `S7` idempotent fulfillment, and paid media) | Example binary (`relega-store`); uses `relega` (`tokio`) and `relega-sqlite` |
| Facade | [`relega`](../src/lib.rs) | Actor APIs with Telegram bindings | `reqwest` and `flow` enabled by default; `dialog`, `i18n`, `webapp`, `regex`, `ureq`, `tokio`, and `axum` enabled independently |
| Testing | [`relega-testing`](../crates/testing/README.md) | Scenario execution through `Program`, call log, state assertions, concurrent `rig` (`tokio`), and `DialogDriver`/render/graph snapshots (`dialog`) | Default and `dialog` builds remain HTTP- and Tokio-free (`cargo relega graph`); linked by facade for tests and examples only |
| Harness | [`xtask`](../xtask/README.md) | `cargo relega`: `graph`, `codegen`, `api-check`, `style`, `lint`, `test` (incl. `backends`), `tla`, `bench`, `doc`, `check` | Internal dependencies `∅` |

<a id="bot-api-104-model-without-invalid-states"></a>

## Telegram Bot API model

Code generator [`xtask/src/codegen.rs`](../xtask/src/codegen.rs) reads [`codegen/api.json`](../codegen/api.json) and enforces five strict rules:

1. **Constant tags never leak into struct fields.** Across all 183 tagged subtypes (`MessageOriginUser`, `ChatMemberOwner`, `InputMediaPhoto`, `RichTextBold`, etc.), the constant discriminator field (`type`/`status`/`source`) is stripped from the struct and moved into [`TaggedVariant`](../crates/types/src/primitives.rs)—making it impossible to construct a `ChatMemberOwner` with status `"kicked"`.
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

The [request generator](../xtask/src/codegen/requests.rs) reads `fields` and `returns` for every method. Each request type defines `Request::METHOD` and `Request::Output`. Required fields go to the constructor, while optional fields get builder methods named after the parameters. Ephemeral replies also get a second constructor, `for_callback`. Field-combination constraints described only in the spec's prose are validated [separately](../crates/client/src/validate.rs) before sending.

`Client<T>` calls `Transport::post_json` or passes fields and files to `Transport::post_multipart`. The transport owns HTTP and the bot token. The [contract check](../crates/client/src/contract.rs) parses the spec independently of the generator. [Incoming event parsing](../xtask/src/codegen/updates.rs) returns a borrowed view of `Update`'s payload, preserving unknown fields while leaving session and handler selection to the framework.

## HTTP and runtime

**The Telegram facade defaults to reqwest on the application's Tokio runtime.** At the plugin level, a bound like `A: Execute<SendMessage>` is enough. When assembling the application, Rust substitutes the concrete type `A`: the networked client is `Client<ReqwestTransport>`, unit tests can pass a [single-method mock](../crates/client/tests/client.rs), and serialization checks can use [`Client<Mock>`](../crates/testing/src/mock.rs). There is no `dyn`, `BoxFuture`, or runtime type parameter at these boundaries.

| Use case | Application dependency | What executes the request |
| --- | --- | --- |
| Polling bot | `relega` with default features and `features = ["tokio"]` | `relega::telegram(token)?` and `relega::runtime::Polling` on the app's Tokio runtime |
| Custom update source with actors | `relega-tokio` or facade with `default-features = false, features = ["tokio"]` | `Polling::from_updates(api, actors, retry)` uses `Execute<GetUpdates>` and the supplied retry classifier on a prepared endpoint |
| Synchronous app | `relega-ureq` or facade with `default-features = false, features = ["ureq"]` | `telegram_sync(token)?.execute_sync(GetMe::new())?` on the calling thread |
| Standalone task without a bot | `relega-reqwest` | The [same adapter](../crates/reqwest/examples/send_message.rs) without `relega-core` |
| Custom HTTP client or executor | `relega-client` or `relega` with `default-features = false` | `Client::new(my_transport)`; the `Transport` implementation controls I/O |
| [ESP32, ESP32-C3, and ESP32-C6](decisions/accepted/architecture/esp32.md) | `relega` with `default-features = false`, `no_std`, and `alloc` | Firmware supplies the allocator, HTTPS transport, and executor for the [async bot](../examples/esp32.rs) |
| Offline scenario | `relega-testing` | Events are fed to the actor directly; requests are recorded in a log |
| Network with controlled faults | `relega-cluster` | `sim::Network` controls packet delivery, persistence, and virtual time |

The default choice lives in the facade. [Cargo unifies features](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification): if any dependency enables a crate's default features, turning them off in another dependency does not remove the adapter from the build. Portable plugins therefore depend directly on `relega-client` or `relega-core`, neither of which has an HTTP feature. The [graph check](../xtask/src/graph.rs) resolves and checks dependencies for those crates and the minimal facade separately.

### How much the client depends on a runtime

In [Frankenstein 0.54.0](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/Cargo.toml#L20-L48), default features expose only types without HTTP. `trait-sync` and `trait-async` enable traits for custom transports, while built-in implementations are pulled in via `client-ureq` and `client-reqwest`. Its [async trait](https://github.com/ayrat555/frankenstein/blob/c9453393148606e022346fa789064978a9ad5bac/src/trait_async.rs#L79-L87) uses `async-trait` and drops the `Send` bound on WASM.

In Relega, [models](../crates/types/README.md), the [client](../crates/client/README.md#choosing-an-execution-mode), transports, and the bot runtime are separate crates. All three client modes are available without feature flags: `execute_sync` runs on the calling thread, `execute_local` allows `Rc` and `!Send` futures on any platform, and `Execute<R>` returns `impl Future + Send`. In the [independence tests](../crates/client/tests/independent.rs), all three share the same request-preparation and response-parsing code. Built-in adapters cover reqwest and ureq; for browsers, the application supplies a transport. Running actor tasks requires `Send`.

### Why these transports

[Async reqwest](https://docs.rs/reqwest/0.13.5/reqwest/) provides connection pooling and multipart uploads. On native targets it requires Tokio. The transport accepts [HTTP client settings](../crates/reqwest/src/builder.rs) so redirects and retries can be configured before building the pool—for instance, after a dropped connection during `sendMessage`, it is unknown whether Telegram received the message. Error conversion [strips the URL](https://docs.rs/reqwest/0.13.5/reqwest/struct.Error.html) containing the bot token from diagnostics. Default TLS is [native-tls](https://docs.rs/native-tls/latest/native_tls/), which requires OpenSSL on Linux.

[Synchronous ureq](../crates/ureq/README.md) blocks the calling thread and needs no executor. Both clients share [common rules](../crates/http/README.md) and [HTTP integration checks](../crates/ureq/tests/http.rs). See [alternatives and trade-offs](decisions/accepted/architecture/http-transports.md).

### Where Tokio is needed

The async client and handlers return standard futures. An actor processes a single event via `receive`. Deciding when to poll futures and which tasks to cancel on shutdown belongs to the application. The HTTP adapter never creates a runtime or calls `block_on`. A [manually configured Tokio runtime](https://docs.rs/tokio/latest/tokio/runtime/struct.Builder.html#method.enable_all) must enable timers and I/O.

In the [registry](../crates/tokio/src/registry.rs), Tokio manages actor tasks, bounded queues, timers, and cancellation. In [polling](../crates/tokio/src/polling.rs), the same runtime interrupts in-flight requests and backpressure waits during shutdown. [Session keys](../crates/core/src/session.rs) and state transitions can be tested without spawning tasks. A generic `Runtime` trait would force us to design unified rules for `spawn`, cancellation, time, and channels from a single runtime. If a second driver arrives, we will first verify ordering, queue overflow, and shutdown on both.

## Telegram bot execution

With the `telegram` feature, [`Bot<S, E, D>`](../crates/core/src/bot.rs) defaults to `Update` events and `ChatActor<S>` aliases `Actor<S, Update>`. The Telegram call site in [`text_scene`](../src/text_scene.rs) lives in the facade; the client can also be used from background tasks without the core.

The [accepted ADR](decisions/accepted/architecture/static-bot.md) details plugin types, transition semantics, and benchmark results. The [end-to-end test](../tests/scenes.rs) exercises the public API. [`Router`](../crates/core/src/router.rs) implements `Plugin` once a route group no longer requires pending permission grants. Plain handler functions receive the event, an optional `Grant<G>`, and extracted parameters. In the [example](../examples/admin_feature/admin.rs), dispatch depends on the active step while guards and middleware wrap the entire group.

[Test scenarios](../tests/dsl/conversation.rs) create one `ChatActor` per key. `conversation()` and `Registry` share the same `session_key` setting and default. An [end-to-end test](../crates/tokio/tests/admission.rs) compares isolated and shared forms for group members. After each `receive`, scenarios can assert both session state and new `Client` calls.

## Next subsystems

Stages 1–4 and 6–7 of the [development order](roadmap.md#priorities) (`MSG1`–`MSG3`, `MSG5`, `S1`–`S4`, `S6`–`S8`, `R1`–`R6`, `DM1`–`DM4`, `D1`–`D5`) and Telegram milestones `M0`, `M1a`, `M1b`, `M2`, `M4`, and `E1`–`E5` are implemented on host and cluster. Remaining work is tracked in the [roadmap](roadmap.md): closing `M3` (`08-group-bot`, multi-member/`by_chat` registration restart, bot-level `C6`+`T2`), closing `M5` (`S5.3` `D2` backend recovery in CI and `T4` release checks), running the opt-in live Discord smoke check (`A5.5`), and hardware ESP32 runs (`H1`–`H5`).

Use the [behavior checks](dx.md#behavior) to select an existing test, and the [roadmap tracks](roadmap.md#tracks) to check open acceptance criteria.
