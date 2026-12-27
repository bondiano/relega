# A WebSocket conversation with a Relega actor

[Project](../../README.md) · [Portable bot](../room/README.md) · [Session ownership](../../docs/decisions/accepted/architecture/session-actors.md)

From the repository root, run `cargo run --locked -p relega-webchat` and open [the local client](http://127.0.0.1:3000/). The server uses Axum and Tokio. The HTML client has no build step. No bot token or external service is needed.

1. Send `/name`, then a name. The bot asks for confirmation.
2. Select **Reconnect**. Send `/visit` and then `yes`. The visit increments the room counter and leaves the pending confirmation intact.
3. Send `/name` to see the saved name. A second `/visit` returns 2.
4. Select **New chat** and send `/visit`. This room starts at 1.

Use `no` to correct a name, `/cancel` to leave the form, `/reset` to clear the profile and count, or `/help` for the command list.

## One turn

The [client](index.html) stores an opaque conversation ID in session storage. The [server](src/main.rs) accepts `/ws?session=<id>` with 1 to 64 ASCII letters, digits, underscores or hyphens. It accepts UTF-8 text up to 1,024 bytes. Browser origins are restricted to the local server. **Treat IDs as public input.** The example trusts them and binds to loopback. A public deployment must authenticate the caller and authorize each room.

`Registry::keyed` selects the actor by `Address { namespace: 1, id: session }`. Each event carries its own reply queue. Two sockets with the same ID share the actor and each gets only its own replies. One socket has at most one turn in progress. A full registry rejects the event before it reaches the handler.

[RoomBot](../room/src/lib.rs) uses the [same registration rules](../shared/profile.rs) as the [Telegram test](../../tests/scenes.rs). The actor commits a transition when it can queue the reply. The socket writes that reply after the turn completes. A broken connection can lose a reply after a change was committed. The browser never automatically resends a message. Sending `/visit` manually a second time counts another visit.

## What survives a reconnect?

Up to 256 sessions live in RAM. The registry evicts idle actors after 30 minutes. Eviction or process exit discards the session. The [replication example](../room/tests/replication.rs) exercises a separate host with explicit command IDs.

Reconnect selects an existing actor if it is still alive. The ID carries no position in a reply history. If a visit reply disappears, the client has no way to fetch that reply or safely retry the visit. Authenticated rooms (`A3`) and full recovery across disconnects, process restarts, and cluster handoff (`A4`)—adding `command_id` deduplication, `last_cursor` replay, and `Gap` resync—are implemented in [`examples/webrooms`](../webrooms/README.md).

## Verify

`cargo test --locked -p relega-webchat` starts the same service on ephemeral ports and drives it through [real WebSocket clients](src/tests.rs). `cargo relega graph` checks the standalone build for accidental Telegram dependencies.
