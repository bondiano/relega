# Messaging, delivery and recovery

[Overview](../README.md) · [Architecture](architecture.md) · [Operations](#operations) · [Identity](#envelope) · [Transports](#transports) · [Delivery](#delivery) · [Acknowledgments](#acknowledgments) · [Recovery](#recovery) · [Roadmap](roadmap/messaging.md)

**What can I rely on today?** Direct in-memory actors serialize events per key in RAM, while opt-in durable hosts (`SqliteDurableHost` and `PostgresDurableHost`) and the live TCP+mTLS cluster (`relega-cluster-net`) persist admissions, completions, fact streams, schedules, and outbox `Unknown` records across real OS process crashes. Each row below states what a specific host proves and where its boundary ends.

| Current entry point | What success proves | What can still go wrong |
| --- | --- | --- |
| [Core actor](../crates/core/README.md) | The caller ran a turn against an in-memory session (`MSG1` `MessageHost` handles multi-producer identity in `no_std`) | A handler can perform I/O before returning a transition. A failure cannot undo that I/O |
| [Tokio registry](../crates/tokio/README.md) | Admission puts work under a key's local owner. Awaiting a ticket observes the turn outcome | Direct in-memory queues lose work on process exit; eviction removes idle RAM state |
| [Telegram polling](decisions/accepted/architecture/polling.md) (`R2`) & [Axum webhook](../crates/axum/README.md) (`R4`) | In memory mode, offset / HTTP 200 confirms local enqueue. In logged mode (`S7`/`S6`), offset / HTTP 200 confirms durable or quorum commit | In-memory mode loses admitted work on crash. Logged mode prevents silent loss; lost outbound replies still require `Unknown` reconciliation |
| [Web chat (`A2`)](../examples/webchat/README.md) & [WebRooms (`A3`/`A4`)](../examples/webrooms/README.md) | `webchat` resumes a live actor across reconnects; `webrooms` v2 authenticates, persists via SQLite or live cluster, and replays `MSG3` cursors (`Gap` on compaction) | `webchat` is anonymous RAM-only; `webrooms` requires `--features durable` (SQLite) or `ClusterNode` to survive process restarts |
| [Discord adapter (`A5`)](../examples/discord/README.md) | Offline fixtures verify key isolation, Gateway reconnect, and durable SQLite `Unknown` outbox tracking with zero Telegram deps | Opt-in live Discord smoke check (`ac_a5_5_live_discord_smoke`) awaits a real bot token run |
| [Local entity](decisions/accepted/architecture/domain.md) & [`relega-device`](../crates/device/README.md) | `Entity` applies a fact in RAM; `FlashStore` + MQTT 5 QoS 1 verify two-slot CRC32 recovery and `PUBACK` vs app-ack separation on host and cross-build for ESP32 | RAM-only `Entity` loses state on reset; `relega-device` awaits physical ESP32 power-loss runs (`H1`–`H5`) |
| [SQLite (`S7`/`S8`)](../crates/sqlite/src/durable.rs) & [PostgreSQL (`S5`/`S7`/`S8`)](../crates/postgres/README.md) durable hosts | Two-transaction intake (`Tx1`) and completion (`Tx2`) commit state, receipts, `MSG3` streams, `MSG5` schedules, and outbox effects atomically across OS crashes | External non-idempotent receivers can still lose a response after execution, leaving the effect `Unknown` until reconciled |
| [Cluster simulator](../crates/cluster/README.md) & [live TCP+mTLS cluster (`S6`/`R5`/`R6`/`DM4`)](../crates/cluster-net/src/lib.rs) | Quorum-ordered `fsync` disks (`DiskReplicaStore`), Joint Consensus `Reconfigure`, chunked `InstallSnapshot`, fenced handoff, and `DM4` external delivery claims | Minority partitions refuse new admissions (`Unknown` on timeout); non-idempotent receivers still require reconciliation on lost responses |

<a id="operations"></a>

## What is the caller asking for?

The operation contracts in [`relega_core::messaging`](../crates/core/src/messaging.rs) (`MSG1`) describe intent independently of sockets, brokers and storage. Use a typed application command for a change and a past-tense fact for something that has already happened.

| Operation | Example | Completion and retry rule |
| --- | --- | --- |
| `Tell` | Record a visit | Return at the requested admission boundary. No application reply is required. Retry uncertain admission with the same identity |
| `Ask` | Reserve a seat and return its number | Correlate a reply or typed rejection with the command. A timeout ends the wait. The turn may still commit. Recover the result by ID |
| `Query` | Read a room count | Request the current owner's committed view or an explicitly stale read. With a minimum version, wait within a deadline or report that the version is unavailable. Never run a mutation |
| `Publish` | Announce a recorded visit | Give the fact a stable stream position. Publication and each subscriber's processing progress are independent |
| `Subscribe` | Resume analytics from a cursor | Resume after the last processed position for this subscription and stream. Report a gap if retention has overtaken the cursor |
| `Signal` | Show typing or transient presence | Allow loss, coalescing and expiry. A stale signal must never create a durable business change |
| `Schedule` | Cancel an unpaid reservation when it expires | Persist the target, command and due time. Give each occurrence its own stable ID and route it through normal admission |

[`MessageHost`](../crates/core/src/messaging.rs) implements `Tell`, `Ask`, `Query`, `Signal`, and multi-producer deduplication in `no_std`; [`relega-storage`](../crates/storage/src/durable.rs), [`relega-sqlite`](../crates/sqlite/src/durable.rs), [`relega-postgres`](../crates/postgres/src/durable.rs), and [`relega-cluster-net`](../crates/cluster-net/src/lib.rs) implement durable `MSG2` outboxes, `MSG3` subscriptions/cursors, `S4`/`MSG5` schedules and workflows, and `S8` event-sourced replay. See [MSG1–MSG5](roadmap/messaging.md) for the acceptance criteria and remaining hardware certification (`MSG4`/`H5`).

<a id="envelope"></a>

## Identity and ordering

An address identifies the state that must change. A reply target identifies where to send the answer. A worker, an open socket and a broker packet ID can all change during one operation.

| Scope | Identity in use today | Limits |
| --- | --- | --- |
| Local `Envelope<K, T>` | `(Address { namespace, id }, command_id)` plus a typed payload | One increasing `i64` command stream per address. The last success or rejection is cached. Equal ID with changed command conflicts, older IDs are stale. A pending fact blocks a newer command |
| Multi-producer `MessageEnvelope` (`MSG1`) | `(target, producer_id, message_id)` with `ProducerCounter` and `AuthPrincipal` | Implemented in [`crates/core/src/messaging.rs`](../crates/core/src/messaging.rs) and durable hosts (`SqliteDurableHost`, `PostgresDurableHost`). Preserves legacy scopes via explicit `ReceiptScopeMigration` |
| Entity partition (`DM3`/`DM4`) | `(namespace, entity_id, command_id)` | [Cluster state machine](../crates/cluster/src/chat.rs) and [`relega-cluster-net`](../crates/cluster-net/src/lib.rs) compare destination and payload bytes; retries reuse their original sequence; completed receipts prune via `Command::PruneReceipts` |
| Telegram partition (`R2`/`R4`/`S6`/`S7`) | `(bot_id, update_id)` within the routing scope | Preserve the source ID even when two users share a chat. A changed destination or payload conflicts. Local in-memory polling has no durable receipt table; opt-in `S7` SQLite and `S6` cluster ingress persist receipts |
| Browser clients (`A2`/`A3`/`A4`) | `webchat`: conversation key only; `webrooms` v2: authenticated `(scope, command_id)` + `last_cursor` | `webchat` submits each line as a fresh event; `webrooms` v2 preserves `>2^53` integer string IDs and deduplicates across reconnects, restarts, and cluster handoff |

**Multi-producer envelope (`MSG1`).** Carries a format version, target address, authenticated source, message ID, operation, payload type and schema version, and payload. Optional correlation identifies a conversation or request. Causation identifies the immediate parent message. Keep reply routing and deadlines separate. Neither correlation nor a session key identifies a unique command.

Deduplicate by `(target, source, message_id)` within an application. Bind the operation and immutable content to the receipt. An identical retry observes the same sequence and stored outcome, including a business rejection. Reusing an ID with different content returns a conflict. An adapter with a stronger source-wide ID, such as Telegram, also checks the destination under that identity. Preserve existing ID scopes through a versioned migration before accepting multiple independent producers.

For a device, persist the next counter and any unsent command together before transmission. Reconnect with the same producer identity and retry the saved bytes. If the device loses its counter, provision a fresh producer identity and reconcile outstanding work before resuming. Never recycle IDs on overflow or reboot.

**Order** is the order of successful admission for one address. Parallel senders can race. Sequence numbers order turns, state versions identify committed state, and subscription cursors track readers. An entity's ID counter does not order other entities. No global ordering of rooms, notifications or network arrivals is promised.

<a id="transports"></a>

## Choosing a transport

| Link | Available today | Remaining certification / notes |
| --- | --- | --- |
| In process | Typed Rust values, direct execution, bounded Tokio queue per key, and `MemoryDurableHost` / `SqliteDurableHost` / `PostgresDurableHost` | Wire `D2` Flow backend recovery into `cargo relega test backends` and CI (`S5.3`) |
| Browser ↔ server | [Anonymous WebChat (`A2`)](../examples/webchat/README.md) and [authenticated WebRooms v2 (`A3`/`A4`)](../examples/webrooms/README.md) with `HttpOnly`/`Bearer`, `command_id`, `last_cursor`, `Gap`, SQLite, and live cluster handoff | **Certified (`AC-MSG4.1`).** [Ping and pong](https://www.rfc-editor.org/rfc/rfc6455.html#section-5.5.2) only probe the connection |
| Telegram ↔ host | Bot API 10.5 HTTP (`reqwest`/`ureq`), long polling (`R2`, incl. durable `S7` and cluster `S6`), and [Axum webhooks (`R4`)](../crates/axum/README.md) with explicit `AckBoundary` | [Telegram confirms updates](https://core.telegram.org/bots/api#getupdates) when called with a higher offset; logged webhook mode replies `200` only after commit |
| Other channels | [Standalone Discord adapter (`A5`)](../examples/discord/README.md) mapping channel/interaction `ReplyTarget`s separately from actor keys with optional SQLite `Unknown` outbox | Offline verified; opt-in live token smoke test (`ac_a5_5_live_discord_smoke`) awaits a real Discord bot token |
| Device ↔ gateway | Bounded canonical CBOR (`RLCB`, [`crates/core/src/cbor.rs`](../crates/core/src/cbor.rs)) and `#![no_std]` Sans-I/O MQTT 5 QoS 1 + `FlashStore` ([`crates/device`](../crates/device/README.md)) cross-built for ESP32-C3/C6/Xtensa | CBOR certified (`AC-MSG4.2`); MQTT 5 host-certified (`AC-MSG4.3`), pending physical ESP32 hardware runs (`H1`–`H5`). [MQTT `PUBACK`](https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html#_Toc3901234) covers only the broker hop |
| Peer ↔ peer | Deterministic simulator (`relega-cluster`) and live length-bounded TCP+mTLS voters ([`relega-cluster-net`](../crates/cluster-net/src/lib.rs)) with `fsync` disks and chunked `InstallSnapshot` | **Certified (`AC-MSG4.4`).** A socket write cannot replace a quorum decision |

JSON (`webrooms` v2) and canonical [CBOR](https://www.rfc-editor.org/rfc/rfc8949.html#section-4.2.1) (`RLCB` via `cbor4ii`, `no_std`) enforce integer ranges, pre-allocation byte limits, schema versioning, and fail-closed rejection of unknown versions (`AC-MSG4.5`). The [room simulation](../examples/room/tests/replication.rs) and [webchat](../examples/webchat/README.md) also retain small example formats.

A broker such as NATS JetStream, QUIC links or a UART/SPI bridge can be evaluated behind adapters when an application needs them. None is a prerequisite for the core, a selected dependency or a current backend.

<a id="delivery"></a>

## Choosing a delivery policy

Implemented in [`DeliveryPolicy`](../crates/core/src/messaging.rs) and enforced by [`DurableHost`](../crates/storage/src/durable.rs) (`SqliteDurableHost`, `PostgresDurableHost`) and [`relega-cluster-net`](../crates/cluster-net/src/delivery.rs):

| Policy | Suitable traffic | Cost and guarantee |
| --- | --- | --- |
| `BestEffort` | Presence, typing, replaceable telemetry | No automatic retry or recovery promise. A bounded queue may reject or drop the signal; durable backlogs reject `BestEffort` explicitly |
| `AtLeastOnce` | Retryable commands, publications and jobs | Retain work and retry until the required acknowledgment, subject to availability, retention and retry limits. Duplicates are possible. Exhausted work remains visible for repair |
| `EffectivelyOnce` | Default target for durable domain mutations | Combine redelivery, stable identity, an atomic state change and a saved outcome. The same command changes state at most once while its receipt is valid. Execution attempts can repeat |

Choose a policy **per boundary**. A durable mutation can emit one reliable audit fact and one expendable typing signal. A permanent failure, exceeded deadline or full store must have an explicit outcome. Publishing to a broker does not by itself protect an application database or guarantee that a person saw the result.

Receipt retention must cover the longest supported offline and retry interval. Keep active work and unresolved effects until resolution. After a receipt expires, the host must either reject an old identity using a retained lower bound or disclose that replay can repeat the change. The local entity uses the bounded stale-ID rule. There is no universal end-to-end exactly-once guarantee.

<a id="acknowledgments"></a>

## What does an acknowledgment mean?

Implemented in [`AckStatus`](../crates/core/src/messaging.rs) and tracked separately from per-effect [`EffectStatus`](../crates/storage/src/durable.rs) / [`ClaimState`](../crates/cluster-net/src/delivery.rs). A command can have one outcome and several effects with different outcomes.

| Status | Evidence | Caller action |
| --- | --- | --- |
| `Accepted` | The declared host owns the input at the stated level, such as memory, local disk or quorum | Keep the receipt and sequence. A durable caller requires the specified durable level |
| `Committed` | A successful decision, resulting state, reply and intended effects were recorded together | Recover the stored answer by ID. Individual effects can still be outstanding |
| `Rejected` | The application recorded a terminal business refusal | Show the reason. A new business attempt has a new ID |
| `Delivered` | A named receiver accepted one effect and its acknowledgment was recorded | Advance only that effect. End-user reading or further processing requires separate evidence |
| `Unknown` | A send may have reached the receiver, but its outcome cannot be established | Look up the result, retry with a supported idempotency key or reconcile before another non-idempotent send |

A full queue, failed authentication or malformed input can prevent admission altogether. If the admission reply is lost, the caller cannot infer refusal. Retry the original identity or look up its status. A storage error during processing leaves previously accepted work recoverable under the durable turn contract.

<a id="recovery"></a>

## What survives a restart?

| Requirement | Storage choice | Recovery rule |
| --- | --- | --- |
| A form during a live session | Direct in-memory actor (`Registry`) | A reconnect may reach the same owner. Eviction or shutdown starts a fresh session |
| A resumable form between turns | [`VersionedSessionStore`](../crates/storage/src/session.rs) (`S2`) and [`relega-flow`](../crates/flow/README.md) (`D2`–`D5`) | Restores application state, step, key, owner epoch, and schema version across SQLite, PostgreSQL, or Redis/Valkey. An input acknowledged only in RAM can still disappear |
| An acknowledged command must finish | [`SqliteDurableHost`](../crates/sqlite/src/durable.rs) (`S7`), [`PostgresDurableHost`](../crates/postgres/src/durable.rs) (`S5`), or [`relega-cluster-net`](../crates/cluster-net/src/lib.rs) (`S6`) | Records input before durable/quorum admission. Commits the decision separately with receipt, progress, schedules, and outbox. Resumes unfinished work in order across OS crashes |
| An audit trail or rebuildable projection | Optional [`S8` event sourcing](../crates/storage/src/event_sourcing.rs) with CRC32 checkpoints | Loads a verified checkpoint and applies the retained tail via `evolve` without resending effects. Keeps subscriber progress and pending effects independent |
| An offline device | [`relega-device` `FlashStore`](../crates/device/src/flash.rs) (`H4`/`H5`, host-verified; board power-cut tests open) | Restores the newest complete checksummed generation across alternating slots with identity, counter, state, receipt, and pending work |

**Example 1 — a lost reply.** In the anonymous `webchat` demo (`A2`), submitting `/visit` twice counts two visits. In the durable `webrooms` v2 profile (`A4`/`S7`/`MSG2`), the client persists `command_id` 42 and retries 42 after a disconnect or restart. If admission was recorded, the host returns the original sequence (`Accepted`); if the turn committed, it returns the recorded outcome (`Committed`). A new deliberate visit uses 43. The same distinction applies across a live cluster handoff (`R6`).

**Example 2 — a lost send response.** A booking commits once. A worker posts the confirmation and the connection drops. The [Telegram sendMessage contract](https://core.telegram.org/bots/api#sendmessage) has no general caller-supplied idempotency key. Keep the booking, mark that outbox effect `Unknown` (`EffectStatus::Unknown` / `ClaimState::Unknown`), block dependent sends (`BlockedByUnknown`), and require authorized reconciliation (`reconcile_unknown`). Both [`relega-client`](../crates/client/README.md#retry) (`Outcome::Unknown`) and the durable outboxes in `SqliteDurableHost`, `PostgresDurableHost`, `relega-cluster-net`, `examples/restaurant`, `examples/store`, and `examples/discord` enforce this separation.

For the exact writes, recovery points and limitations, see the [durable turn spec](decisions/proposed/architecture/durable-turns.md), [storage profiles](roadmap/storage.md#backends) and [device roles](roadmap/esp32.md#roles).
