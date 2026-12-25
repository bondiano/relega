# Stateful Agents and Channel Adapters

[Roadmap](../roadmap.md) · [Core](../../crates/core/README.md) · [Tokio](../../crates/tokio/README.md) · [Example sources](../../examples/webchat/) · [Run the example](#a2)

A stateful agent keeps its identity across events. The [room example](domains.md) counts visits and tracks a pending name confirmation. Its WebSocket adapter can replace a connection while the actor keeps both values. The [cluster track](cluster.md) exercises owner changes in a separate simulation.

<a id="a1"></a>

## A1. Typed events and one state owner

**Implemented locally.** [The program](../../crates/core/src/bot.rs) chooses the event type `M`. One `Actor<S, M>` processes one turn at a time. The [counter test](../../crates/core/tests/agents.rs) drives an actor directly without Tokio. A route borrows text from one event and checks permission before changing the counter. A separate plugin handles expiration.

A [Tokio registry](../../crates/tokio/src/registry.rs) adds a bounded FIFO queue per active key and a global limit on unfinished work. The [stream test](../../crates/tokio/tests/events.rs) uses a numbered stream as its key and appends values in arrival order, with no chat model involved.

| Choice | Telegram | Web chat |
| --- | --- | --- |
| Event | Generated `Update` | Application event carrying incoming text |
| Key | `by_chat_and_sender` by default, configurable via `session_key` | Conversation ID selected by `Registry::keyed` |
| Decision | [Shared registration rules](../../examples/shared/profile.rs) | The same `impl_scene!` rules |
| Reply | `SendMessage` addressed from the incoming message | Text frame for the requesting connection |

Applications using `relega` keep their imports and Telegram defaults. To build without Telegram, depend directly on `relega-core` and, for queued execution, `relega-tokio` with `default-features = false` on both. Specify the event type in public program and plugin signatures. Cargo can unify features when another dependency enables Telegram, and an explicit `M` keeps those signatures stable.

**Regression checks**

1. Run `cargo relega graph` and `cargo relega test agents`. Inspect normal and build dependencies for each consumer independently. The portable core builds without Tokio. The neutral runtime and web example build without the Telegram types or client.
2. Run `cargo relega test runtime` and `cargo test --locked -p relega --test scenes --test dsl`. Existing Telegram plugins, routing, polling and actor calls must still work with their original signatures.
3. Exercise [R1](runtime.md#r1) with a custom event. A rejected event remains available to its caller. For accepted turns, preserve per-key ordering, isolation and the previous session on failure.

<a id="a2"></a>

## A2. A browser agent on the same DSL

**Implemented as a local example · requires [A1](#a1).** Follow the [WebSocket walkthrough](../../examples/webchat/README.md) to start the server and exercise the browser controls without a Telegram token.

| Check | Expected outcome |
| --- | --- |
| Send `/visit` twice, reconnect, then send it again | The [room counter](domains.md#dm2) advances from 2 to 3. **New chat** starts a separate counter at zero until its first visit |
| Use two distinct session IDs and start registration with `/name` | Both enter the name step independently |
| Enter `Anya` in the first conversation, wait for the prompt, click **Reconnect**, and send `yes` | The bot replies `Done`. Sending `/name` shows `Your name is Anya` |
| Enter a different name in the second conversation | Its confirmation prompt contains only the second name |
| Decline with `no`, try again, then send `/cancel` | The second conversation leaves the form. The first retains its saved name |

The [portable room library](../../examples/room/src/lib.rs) supplies both the shared scene and the visitor counter. The [device example](../../examples/room/examples/device.rs) and WebSocket host run the same `RoomBot` plugin by implementing `TextFrame`. The Telegram plugin reuses just the registration scene. The counter records `/visit` commands per conversation. It does not track distinct people, browser tabs or connected sockets. The web server runs locally without the replica simulator.

The [loopback tests](../../examples/webchat/src/tests.rs) check two sessions, visit counts, reconnect, cancellation and reset over real WebSockets. Two sockets sharing a session get replies on the requesting socket. Binary and oversized messages never reach the actor. Invalid session IDs and requests with a foreign browser origin fail before upgrade. Keep the example on loopback. It trusts caller-supplied IDs, so anyone who knows an ID can access that conversation.

The plugin queues its reply before committing the new state. The connection writes the frame after the turn completes. The actor can therefore advance while the caller misses the reply. The client reconnects without automatically resending the last message. Idle eviction or process exit discards the in-memory state.

<a id="a3"></a>

## A3. Authenticated rooms and bot participants

**Implemented · requires [A2](#a2) and [R3](runtime.md#r3).** [Portable room state](../../examples/room/src/group.rs) and the [authenticated WebSocket host](../../examples/webrooms/README.md) extend the [addressed room](domains.md#dm1) to multiple authenticated humans and a bot participant. Each room owns key `Address(1, room_id)` for membership, visits, and shared timeline ordering; each participant's private bot dialog owns key `Address(2, (room_id, user_id))`.

Verified over real loopback HTTP and WebSockets in [`examples/webrooms/src/tests.rs`](../../examples/webrooms/src/tests.rs) and [`examples/room/tests/group.rs`](../../examples/room/tests/group.rs):

1. Every connection authenticates (`HttpOnly` cookie or `Bearer`) and authorizes room membership before upgrade (`401`/`404`/`403`) and atomically on subscribe inside the room actor. Revoking membership while two tabs are open terminates both immediately (`Close 4003`), blocks the private dialog, and rejects reconnects (`403`).
2. Concurrent messages from two members commit in one shared contiguous `seq` order observed identically by all subscribers. Bot replies appear once without self-triggering loops (`Author::Bot` ignored structurally plus `DuplicateBotReply` guard), while private registration forms stay strictly isolated.
3. Bounded per-connection outgoing queues and write timeouts evict slow readers (`Close 4008`) without stalling healthy readers, clean up subscriptions, support reconnect snapshot/gap resync, and shut down cleanly (`Close 1001`, `/healthz` transitioning to `503`).

<a id="a4"></a>

## A4. Recovery beyond a live connection

**Planned · starts with [A2](#a2) and [S2](storage.md#s2).** Use distinct tests for restoring state, retrying an event, and delivering a reply.

1. Restore the pending name on a fresh process. A new connection resumes the correct conversation using its stable key and versioned state. Never persist a socket handle.
2. With [S7](storage.md#s7) and [MSG2](messaging.md#msg2), close the socket after durable admission and again after commit. Retry each command with its original ID and payload. The first retry joins the pending turn and the second returns its receipt. A changed payload conflicts. A separate conversation has its own ID scope.
3. With [MSG3](messaging.md#msg3), reconnect using an authorized subscription and the last applied cursor. Replay missed replies before switching to live delivery. Drop a cursor acknowledgment and verify that the client suppresses duplicates. A cursor older than retention requires an explicit gap and resynchronization. Revoke membership and verify that neither replay nor live delivery exposes private data.
4. After [R5 and R6](cluster.md#owners), repeat the browser case across an owner change using the [entity receipt scope](domains.md#dm3). Recover queued events and pending effects. A disconnected browser can fetch committed replies by sequence number, subject to current authorization.

<a id="a5"></a>

## A5. Discord adapter

**Planned · requires [A1](#a1) and the [A2](#a2) registration scenario.** Start with a separate Discord example that runs the same `Profile::step` as Telegram and web chat. The application owns the Discord client. Keep Gateway connections, interaction handling, credentials and reply delivery outside `relega-core` and the registry.

1. Map incoming Discord messages or interactions to a typed event. Extract only the scene input for registration. Preserve the reply context for the adapter so it can choose the correct response mechanism for that event.
2. Use `Registry::keyed` with a server conversation key of `(guild, channel, user)`. Give direct messages a distinct `(channel, user)` namespace. Offer a shared channel key explicitly when several people should operate one form. Test two users in one channel and the same user in two channels.
3. Run start, name entry, decline, correction and confirmation against local fixtures. Compare the decisions with [Telegram](../../tests/scenes.rs) and [WebSocket](../../examples/webchat/src/tests.rs). Assert the originating reply target for each turn. Reconnect the adapter while the actor remains alive and finish the same form.
4. For a future [durable adapter](../messaging.md#delivery), replay a source event after a reconnect and check the recorded command outcome. Lose a response after the remote send and verify that an uncertain effect remains visible independently of the command receipt.
5. Verify the Discord consumer builds without Telegram dependencies. Run a separate live smoke test before advertising supported Discord entry points. Track this adapter independently of the [Telega parity matrix](parity.md).
