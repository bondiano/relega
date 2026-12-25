# Messaging, delivery and recovery

[Overview](../README.md) · [Architecture](architecture.md) · [Operations](#operations) · [Identity](#envelope) · [Transports](#transports) · [Delivery](#delivery) · [Acknowledgments](#acknowledgments) · [Recovery](#recovery) · [Roadmap](roadmap/messaging.md)

**What can I rely on today?** A live registry serializes events by key. A local entity recognizes its most recent command. The cluster simulator can recover a chosen input after a virtual crash. No shipped host restores a conversation from disk. The operation names, delivery policies and wire acknowledgments below are design proposals. Each table identifies the existing behavior they build on.

| Current entry point | What success proves | What can still go wrong |
| --- | --- | --- |
| [Core actor](../crates/core/README.md) | The caller ran a turn against an in-memory session | A handler can perform I/O before returning a transition. A failure cannot undo that I/O |
| [Tokio registry](../crates/tokio/README.md) | Admission puts work under a key's local owner. Awaiting a ticket observes the turn outcome | A process exit loses queued work. Eviction removes idle state. A ticket is local to this process |
| [Telegram polling](decisions/accepted/architecture/polling.md) | The next offset reflects the prefix admitted locally | A crash after Telegram confirms the prefix can lose work that never finished |
| [Web chat](../examples/webchat/README.md) | A new socket with the same demo ID can reach a live conversation | Repeating a line submits another turn. Reloading the page gives no proof the last reply arrived |
| [Local entity](decisions/accepted/architecture/domain.md) | `Submission::Committed` applies a fact and keeps it pending in RAM | A reset loses the receipt and fact. Initializing a new entity from the count alone cannot recover them |
| [Cluster simulator](../crates/cluster/README.md) | `Outcome::Admitted` records a sequence in the simulated machine. `Finish` advances the snapshot and queues intents | Virtual disk and peer failures exercise the protocol. There is no live transport, physical disk or external delivery worker |

<a id="operations"></a>

## What is the caller asking for?

The proposed operations describe intent independently of sockets, brokers and storage. Use a typed application command for a change and a past-tense fact for something that has already happened.

| Operation | Example | Completion and retry rule |
| --- | --- | --- |
| `Tell` | Record a visit | Return at the requested admission boundary. No application reply is required. Retry uncertain admission with the same identity |
| `Ask` | Reserve a seat and return its number | Correlate a reply or typed rejection with the command. A timeout ends the wait. The turn may still commit. Recover the result by ID |
| `Query` | Read a room count | Request the current owner's committed view or an explicitly stale read. With a minimum version, wait within a deadline or report that the version is unavailable. Never run a mutation |
| `Publish` | Announce a recorded visit | Give the fact a stable stream position. Publication and each subscriber's processing progress are independent |
| `Subscribe` | Resume analytics from a cursor | Resume after the last processed position for this subscription and stream. Report a gap if retention has overtaken the cursor |
| `Signal` | Show typing or transient presence | Allow loss, coalescing and expiry. A stale signal must never create a durable business change |
| `Schedule` | Cancel an unpaid reservation when it expires | Persist the target, command and due time. Give each occurrence its own stable ID and route it through normal admission |

Today a [plugin](../crates/core/src/bot.rs) can handle an application event and an [aggregate](../crates/core/src/domain.rs) can decide a command. There is no common RPC client, subscription service or durable scheduler yet. See [MSG1–MSG5](roadmap/messaging.md) for the tests that would establish those contracts.

<a id="envelope"></a>

## Identity and ordering

An address identifies the state that must change. A reply target identifies where to send the answer. A worker, an open socket and a broker packet ID can all change during one operation.

| Scope | Identity in use today | Limits |
| --- | --- | --- |
| Local `Envelope<K, T>` | `(Address { namespace, id }, command_id)` plus a typed payload | One increasing `i64` command stream per address. The last success or rejection is cached. Equal ID with changed command conflicts, older IDs are stale. A pending fact blocks a newer command |
| Entity partition | `(namespace, entity_id, command_id)` | [Simulated admission](../crates/cluster/src/chat.rs) compares the original destination and payload bytes. Retries reuse their original sequence |
| Telegram partition | `(bot_id, update_id)` within the routing scope | Preserve the source ID even when two users share a chat. A changed destination or payload conflicts. Local polling has no durable receipt table |
| Browser demo | Conversation key only | A reconnect can reuse a key. Each submitted text line is a fresh event |

**Proposed multi-producer envelope.** Carry a format version, target address, authenticated source, message ID, operation, payload type and schema version, and payload. Optional correlation identifies a conversation or request. Causation identifies the immediate parent message. Keep reply routing and deadlines separate. Neither correlation nor a session key identifies a unique command.

Deduplicate by `(target, source, message_id)` within an application. Bind the operation and immutable content to the receipt. An identical retry observes the same sequence and stored outcome, including a business rejection. Reusing an ID with different content returns a conflict. An adapter with a stronger source-wide ID, such as Telegram, also checks the destination under that identity. Preserve existing ID scopes through a versioned migration before accepting multiple independent producers.

For a device, persist the next counter and any unsent command together before transmission. Reconnect with the same producer identity and retry the saved bytes. If the device loses its counter, provision a fresh producer identity and reconcile outstanding work before resuming. Never recycle IDs on overflow or reboot.

**Order** is the order of successful admission for one address. Parallel senders can race. Sequence numbers order turns, state versions identify committed state, and subscription cursors track readers. An entity's ID counter does not order other entities. No global ordering of rooms, notifications or network arrivals is promised.

<a id="transports"></a>

## Choosing a transport

| Link | Available today | Proposed next step |
| --- | --- | --- |
| In process | Typed Rust values, direct execution or a bounded Tokio queue per key | Reuse the same outcome tests against durable hosts |
| Browser ↔ server | [Axum WebSocket demo](../examples/webchat/) with UTF-8 text on loopback | Authenticated WSS, versioned JSON, event IDs, status lookup, resume and explicit limits. [Ping and pong](https://www.rfc-editor.org/rfc/rfc6455.html#section-5.5.2) only probe the connection |
| Telegram ↔ host | Bot API HTTP calls and long polling | Webhooks with an explicit admission rule, plus opt-in durable polling. [Telegram confirms updates](https://core.telegram.org/bots/api#getupdates) when called with a higher offset |
| HTTP clients and other channels | Application-specific adapters can call the local API | HTTP commands and queries with identity and deadlines. A [Discord adapter](roadmap/agents.md#a5) maps channel or interaction replies separately from actor keys |
| Device ↔ gateway | Host tests and cross-built room logic | WSS or MQTT 5 QoS 1 with a separate application receipt. [MQTT acknowledgments](https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html#_Toc3901234) cover a protocol hop. Duplicate publications are possible |
| Peer ↔ peer | Deterministic packets and virtual storage in the simulator | [Length-bounded frames over mutually authenticated TLS over TCP](decisions/proposed/architecture/distributed-chats.md#wire). A socket write cannot replace a quorum decision |

Use JSON for inspectable public messages and bounded [CBOR](https://www.rfc-editor.org/rfc/rfc8949.html#section-4.2.1) for compact frames in the proposed wire profiles. Specify integer ranges, byte limits, schema negotiation and deterministic encoding wherever bytes identify retries. The [room simulation](../examples/room/tests/replication.rs) has its own small byte format. Its bytes and the demo's text lines are local example formats.

A broker such as NATS JetStream, QUIC links or a UART/SPI bridge can be evaluated behind adapters when an application needs them. None is a prerequisite for the core, a selected dependency or a current backend.

<a id="delivery"></a>

## Choosing a delivery policy

| Proposed policy | Suitable traffic | Cost and guarantee |
| --- | --- | --- |
| `BestEffort` | Presence, typing, replaceable telemetry | No automatic retry or recovery promise. A bounded queue may reject or drop the signal |
| `AtLeastOnce` | Retryable commands, publications and jobs | Retain work and retry until the required acknowledgment, subject to availability, retention and retry limits. Duplicates are possible. Exhausted work remains visible for repair |
| `EffectivelyOnce` | Default target for durable domain mutations | Combine redelivery, stable identity, an atomic state change and a saved outcome. The same command changes state at most once while its receipt is valid. Execution attempts can repeat |

Choose a policy **per boundary**. A durable mutation can emit one reliable audit fact and one expendable typing signal. A permanent failure, exceeded deadline or full store must have an explicit outcome. Publishing to a broker does not by itself protect an application database or guarantee that a person saw the result.

Receipt retention must cover the longest supported offline and retry interval. Keep active work and unresolved effects until resolution. After a receipt expires, the host must either reject an old identity using a retained lower bound or disclose that replay can repeat the change. The local entity uses the bounded stale-ID rule. There is no universal end-to-end exactly-once guarantee.

<a id="acknowledgments"></a>

## What does an acknowledgment mean?

These are **proposed protocol terms**, separate from existing Rust enum variants. A command can have one outcome and several effects with different outcomes.

| Status | Evidence | Caller action |
| --- | --- | --- |
| `Accepted` | The declared host owns the input at the stated level, such as memory, local disk or quorum | Keep the receipt and sequence. A durable caller requires the specified durable level |
| `Committed` | A successful decision, resulting state, reply and intended effects were recorded together | Recover the stored answer by ID. Individual effects can still be outstanding |
| `Rejected` | The application recorded a terminal business refusal | Show the reason. A new business attempt has a new ID |
| `Delivered` | A named receiver accepted one effect and its acknowledgment was recorded | Advance only that effect. End-user reading or further processing requires separate evidence |
| `Unknown` | A send may have reached the receiver, but its outcome cannot be established | Look up the result, retry with a supported idempotency key or reconcile before another non-idempotent send |

A full queue, failed authentication or malformed input can prevent admission altogether. If the admission reply is lost, the caller cannot infer refusal. Retry the original identity or look up its status. A storage error during processing leaves previously accepted work recoverable under the proposed durable contract.

<a id="recovery"></a>

## What survives a restart?

| Requirement | Storage choice | Recovery rule |
| --- | --- | --- |
| A form during a live session | Current in-memory actor | A reconnect may reach the same owner. Eviction or shutdown starts a fresh session |
| A resumable form | Planned versioned snapshot | Restore application state, step, key and schema. An input acknowledged only in RAM can still disappear |
| An acknowledged command must finish | Planned SQLite first, then PostgreSQL or a replicated partition | Record input before durable admission. Commit the decision separately with receipt, progress and outbox. Resume unfinished work in order |
| An audit trail or rebuildable projection | Optional event history with snapshots | Load a checked snapshot and apply the retained tail via `evolve`. Keep subscriber progress and pending effects independent of state reconstruction |
| An offline device | Planned bounded flash record | Restore one complete generation with identity, counter, state, receipt and pending work. A remote client persists its unsent requests while the server owns authoritative state |

**Example 1 — a lost reply.** In today's demo, submitting `/visit` twice counts two visits. In the proposed durable profile the client persists command 42, then retries 42 after a disconnect. If admission was recorded, the host returns the original sequence. If the turn committed, it returns the recorded count. A new deliberate visit uses 43. The same distinction applies when a worker moves.

**Example 2 — a lost send response.** A booking commits once. A worker posts the confirmation and the connection drops. The [Telegram sendMessage contract](https://core.telegram.org/bots/api#sendmessage) has no general caller-supplied idempotency key. Keep the booking, mark that effect `Unknown` and reconcile. Blindly sending again can produce two messages. The current [client](../crates/client/README.md#retry) can already classify an ambiguous send as `Outcome::Unknown`. It has no persistent outbox to track reconciliation.

For the exact writes, recovery points and limitations, see the [durable turn proposal](decisions/proposed/architecture/durable-turns.md), [storage profiles](roadmap/storage.md#backends) and [device roles](roadmap/esp32.md#roles).
