# Local WebSocket Chat with a Relega Actor

[Project](../../README.md) · [Examples](../README.md) · [Portable Room](../room/README.md) · [Session Ownership](../../docs/decisions/accepted/architecture/session-actors.md) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/)

From the repository root, run `cargo run --locked -p relega-webchat` and open [the local client](http://127.0.0.1:3000/). The server uses Axum and Tokio with zero Telegram dependencies. The HTML client has no build step and requires no bot token or external service.

1. Send `/name`, then a name. The bot asks for confirmation.
2. Select **Reconnect**. Send `/visit` and then `yes`. The visit increments the room counter and leaves the pending confirmation intact.
3. Send `/name` to see the saved name. A second `/visit` returns 2.
4. Select **New chat** and send `/visit`. This room starts at 1.

Use `no` to correct a name, `/cancel` to leave the form, `/reset` to clear the profile and count, or `/help` for the command list.

## Architecture and Turn Execution

- **Client (`index.html`):** Stores an opaque conversation ID in browser session storage and connects to `/ws?session=<id>`.
- **Server (`src/main.rs`):** Accepts session IDs of 1 to 64 ASCII letters, digits, underscores, or hyphens and UTF-8 text frames up to 1,024 bytes. Browser `Origin` headers are restricted to loopback. **Treat IDs as public input:** this local demo trusts the query ID and binds to `127.0.0.1`; a deployed application must authenticate the caller and authorize each room.
- **Actor routing:** `Registry::keyed` selects the actor by `Address { namespace: 1, id: session }`. Each incoming frame carries its own reply channel, so two sockets sharing a session ID serialize through one actor and receive only their own replies. Each socket keeps at most one turn in flight. A full registry rejects the turn before it reaches the handler.
- **Shared scene (`relega_room::RoomBot`):** Runs the exact [registration rules](../shared/profile.rs) shared with Telegram ([`tests/scenes.rs`](../../tests/scenes.rs)) and Discord ([`examples/discord`](../discord/README.md)).

## Guarantees and Failure Boundaries

- **In-memory lifetime:** Up to 256 sessions live in RAM, and idle actors are evicted after 30 minutes. Eviction or process exit discards all state.
- **Delivery boundary:** The actor commits a state transition as soon as it enqueues the reply onto the turn's channel; the socket writes that frame afterward. A dropped socket can lose a reply after state already committed. Because session IDs carry no command ID or reply cursor, the browser never auto-resends, and manually re-sending `/visit` counts another visit.
- **Full auth and recovery:** For authenticated multi-user rooms, `command_id` deduplication, `last_cursor` replay, retention `Gap` resync, SQLite WAL restart recovery, and live cluster handoff, see [`examples/webrooms`](../webrooms/README.md) and the [replication example](../room/tests/replication.rs).

## Run and Test

```sh
# Start the local WebSocket server on http://127.0.0.1:3000/
cargo run --locked -p relega-webchat

# Loopback WebSocket integration tests (src/tests.rs)
cargo test --locked -p relega-webchat

# Verify zero accidental Telegram dependencies
cargo relega graph
```
