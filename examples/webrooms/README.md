# Authenticated WebSocket Rooms with a Bot Participant (A3)

[Project](../../README.md) · [Portable room model](../room/src/group.rs) · [A2 anonymous demo](../webchat/README.md)

Run `cargo run --locked -p relega-webrooms` and open `http://127.0.0.1:3001/` in two browser tabs or windows. Pre-seeded local users are `alice` (owner of `lobby`), `bob` (initial member of `lobby`), and `charlie` (non-member).

## Architecture

- **Two `Registry` instances** on `relega-tokio` (with R3 supervision, health probe, and graceful shutdown):
  - **Rooms** keyed by `Address { namespace: 1, id: room_id }`: own room membership, owner role, monotonic `seq`, `Room` visit counter, and a bounded public history ring buffer.
  - **Private bot dialogs** keyed by `Address { namespace: 2, id: (room_id, user_id) }`: run the shared `Profile` registration scene strictly isolated per participant.
- **Pre-upgrade auth & authorization:** `POST /auth/login` sets an `HttpOnly; SameSite=Strict` cookie and returns an opaque Bearer token. `GET /ws/rooms/{id}` verifies `Origin`, authentication (`401`), room existence (`404`), and membership (`403`) before upgrading, then atomically re-verifies membership inside the room actor on subscribe.
- **Revocation:** `DELETE /rooms/{id}/members/{user}` runs through the room actor, records a `member_revoked` system event, closes every open tab of the revoked user with WebSocket Close `4003`, blocks their private bot dialog, and rejects reconnects (`403`).
- **Bot participant:** reacts to committed human room messages without self-triggering loops (`Author::Bot` ignored structurally + `DuplicateBotReply` guard in `GroupRoom`).
- **Bounded outgoing queues & slow reader:** every connection gets a bounded `mpsc` channel and per-frame write timeout. Falling behind evicts the slow reader immediately (`Close 4008`) without stalling healthy readers.

## Verify

`cargo test --locked -p relega-webrooms` exercises authentication, revocation across two open tabs, concurrent ordering, bot loop prevention, private form isolation, slow-reader disconnection, reconnect snapshot/replay, `/healthz`, and graceful shutdown over real loopback HTTP and WebSockets.
