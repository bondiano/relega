# Authenticated WebSocket Rooms with Recovery

[Project](../../README.md) · [Examples](../README.md) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/) · [Storage](https://bondiano.github.io/relega/docs/storage/) · [Cluster](https://bondiano.github.io/relega/docs/cluster/)

Multi-user authenticated WebSocket rooms built on Relega's portable actor stack (`#[actor]`, `DynActors`, `ActorSystem`, `DurableActors`, `DynDurableHost`, `EntityExecutor` / `ClusterAggregate`, `TopicHub`, and `relega-axum::ws`) — with **zero Telegram dependencies**.

## Architecture and Modules

- **HTTP server & WebSocket entry (`src/main.rs`):** Thin Axum 0.8 router using `AuthUser` + `SameOrigin` extractors, `relega_axum::ws::health_router` (`/healthz`), `relega_axum::ws::inspector_router` (`/debug/actors`), and `relega_axum::ws::serve_topic_ws` for two-phase replay-before-live WebSocket delivery.
- **Service & actor wiring (`src/service.rs`):** Composes `DurableActors<GroupRoom>` (Memory or SQLite WAL via `DynDurableHost`), `DynEntityExecutor<PrivateDialog>` (seamlessly switching between local `DurableActors` with `ActorTimers` inactivity auto-timeout and live 3-voter `ClusterAggregate`), `TopicHub` fan-out, and `ActorSystem` unified health/inspection/shutdown.
- **Pluggable bot participants (`src/bots.rs`):** `RoomParticipant` trait registering `room-bot` (`/visit`, `/help`, `/name` redirect) and `timer-bot` (`/remind <sec> <text>`) directly on the room actor's `SelfHandle::tell` and `ActorTimers` — zero extra background worker tasks.
- **Ephemeral typing & presence (`src/presence.rs`):** `#[relega_macros::actor]` driving a per-room `SignalQueue` (`BestEffort`, coalesced, auto-cleared by `ActorTimers`, never written to durable storage).
- **Authentication (`src/auth.rs`):** Opaque redacted session tokens via `HttpOnly; SameSite=Strict` cookies and `Authorization: Bearer` (query-string tokens rejected before upgrade).
- **Versioned tagged wire protocol (`src/protocol.rs`):** Explicit `#[serde(tag = "type")]` `v = 2` frames (`ClientFrame` / `ServerFrame`) reusing `relega_room::group::RoomEvent` directly with zero DTO mirroring, and dedicated close codes (`4003` revoked, `4008` slow consumer, `1001` shutdown).

## Endpoints and Wire Protocol (`v = 2`)

- `POST /auth/login` / `POST /auth/logout` / `GET /auth/me` — `HttpOnly; SameSite=Strict` cookie and `Authorization: Bearer` tokens.
- `GET /rooms` / `POST /rooms` — list rooms the caller belongs to and create new rooms.
- `POST /rooms/{room_id}/members` / `DELETE /rooms/{room_id}/members/{member}` — owner-only membership management; revoking evicts all active tabs with close `4003` and blocks private dialogs.
- `GET /rooms/{room_id}/events?from_seq=1&scope=room|private` — authorized sequence fetch for disconnected browsers (`403` after revocation).
- `GET /ws/rooms/{room_id}?last_cursor=N&sub=ID` — two-phase replay-before-live: flushes `joined` + all missed committed events (`replayed: true`) directly before switching to the bounded live channel with cursor deduplication, or reports `gap` (`resync_required: true`) when behind compaction.
- Client frames (`v = 2`, tagged by `"type"`):
  - Command: `{"type":"command","v":2,"scope":"room"|"private","command_id":"...","text":"..."}`
  - Cursor ack: `{"type":"ack_cursor","v":2,"ack_cursor":42}`
  - Typing signal: `{"type":"signal","v":2,"signal":"typing","active":true}`
- Server frames (`v = 2`, tagged by `"type"`): `joined`, `room_event`, `private`, `receipt` (`accepted` | `committed` | `conflict` | `rejected`), `signal`, `error`.
- `GET /healthz` — combined `ActorSystem` health probe (`200` healthy / `503` draining or unavailable).
- `GET /debug/actors` — live `ActorSystem` inspector snapshot (`live_subscribers`, per-registry summaries, `PrivateDialog` stage histogram, active timers, top queues, and flight-recorder turns).

## Run

```sh
# Default build: pure-Rust in-memory durable host (zero Telegram, zero SQLite/libsqlite3)
cargo run --locked -p relega-webrooms

# Durable SQLite WAL + synchronous=FULL (opt-in `--features durable`, survives process restarts)
RELEGA_WEBROOMS_DB=/tmp/webrooms.sqlite cargo run --locked -p relega-webrooms --features durable
```

Open `http://127.0.0.1:3001/` in two browser profiles (for example `alice` and `bob`).

## Tests

```sh
# Default build (auth, revocation, order, pluggable bots, typing signals, inactivity timeout, inspector, replay > queue cap, live 3-voter cluster handoff)
cargo test --locked -p relega-webrooms

# With optional SQLite WAL persistence (adds real OS process restart recovery)
cargo test --locked -p relega-webrooms --features durable
```
