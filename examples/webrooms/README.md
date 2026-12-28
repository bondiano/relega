# Authenticated WebSocket Rooms with Recovery

[Project](../../README.md) · [Examples](../README.md) · [Messaging & Recovery](../../docs/messaging.md) · [Storage](../../docs/storage.md) · [Cluster](../../docs/cluster.md)

Multi-user authenticated WebSocket rooms with a registered bot participant, isolated per-user private registration forms, a versioned `v = 2` JSON wire protocol, resumable cursor replay with explicit compaction gaps, optional SQLite WAL restart recovery, and live 3-voter TCP+mTLS cluster handoff — built with zero Telegram dependencies.

## Architecture and Modules

- **HTTP server & routes (`src/main.rs`):** Serves the static browser client (`index.html`), cookie/bearer authentication, room CRUD and membership management, `/rooms/{room_id}/events` sequence fetch, `/ws/rooms/{room_id}` upgrades, and `/healthz` JSON health probes.
- **Authentication & origin checks (`src/auth.rs`):** Issues opaque tokens (redacted in `Debug`) via `HttpOnly; SameSite=Strict` cookies and `Authorization: Bearer`. Rejects query-string tokens and cross-site browser origins before upgrade or mutation.
- **Two-registry actor orchestration (`src/hub.rs`):** Isolates shared room actors (`GroupRoom`, keyed by `room_id`) from private registration actors (`PrivateDialog`, keyed by `(room_id, user_id)`). Runs a non-blocking `SubscriberHub` that evicts slow readers without stalling healthy peers, plus an asynchronous bot participant loop powered by `relega_room::group::react_as_bot`.
- **WebSocket session driver (`src/ws.rs`):** Performs atomic membership authorization, cursor replay, and live subscription inside the room actor; drives bounded per-socket writer tasks with slow-consumer teardown and guaranteed cleanup on drop.
- **Persistence & live cluster gateway (`src/persistence.rs`):** Pure-Rust `MemoryDurableHost` by default, or SQLite WAL (`SqliteDurableHost`) under `--features durable` persisting only versioned pure domain snapshots (`SNAPSHOT_SCHEMA_VERSION = 1`), command receipts, and committed event streams (zero sockets or task handles). Optional `ClusterPrivateBackend` routes private dialog turns through a live `relega-cluster-net` 3-voter cluster.
- **Versioned wire protocol (`src/protocol.rs`):** Enforces `v = 2` frames (`ClientFrame`, `ServerFrame`, `WireGap`, `WireReceiptStatus`) and dedicated close codes (`4003` membership revoked, `4008` slow consumer, `1001` server shutting down).

## Endpoints and Wire Protocol (`v = 2`)

- `POST /auth/login` / `POST /auth/logout` / `GET /auth/me` — `HttpOnly; SameSite=Strict` cookie and `Authorization: Bearer` tokens (never accepted in URL query parameters).
- `GET /rooms` / `POST /rooms` — list rooms the caller belongs to and create new rooms.
- `POST /rooms/{room_id}/members` / `DELETE /rooms/{room_id}/members/{member}` — owner-only membership management; revoking immediately evicts all active tabs with WebSocket close `4003` and blocks private dialogs.
- `GET /rooms/{room_id}/events?from_seq=1&scope=room|private` — authorized sequence fetch for disconnected browsers, rejected with `403` after membership revocation.
- `GET /ws/rooms/{room_id}?last_cursor=N&sub=ID` — upgrades only after auth, origin, and membership checks; replays missed committed stream events (`replayed: true`) strictly before switching to live delivery, or emits an explicit `gap` (`resync_required: true`) when older than the compacted window.
- Client frames (`v = 2`):
  - Command: `{"v":2,"scope":"room"|"private","command_id":"...","text":"..."}`
  - Cursor ack: `{"v":2,"ack_cursor":42}`
- Server frames (`v = 2`): `joined`, `room_event`, `private`, `receipt` (`accepted` | `committed` | `conflict` | `rejected`), `error`.
- `GET /healthz` — combined actor registry health probe (`200` healthy / `503` draining or unavailable).

## Guarantees and Failure Boundaries

- **Shared total order & loop-proof bot:** All room members observe the exact same contiguous sequence numbers; the bot replies once per human message and structurally ignores bot and system events.
- **Private form isolation:** Private `/name` registration dialogs stay strictly scoped to `(room_id, user_id)` and never appear in public room history or other members' frames.
- **Idempotent command retries & conflict detection:** Retrying a caller-assigned `command_id` after durable admission returns `accepted` (joining the pending turn); retrying after commit returns the saved `committed` reply without re-executing; mutating the payload for an existing `command_id` returns `conflict`. Large >2^53 string IDs stay lossless across JSON.
- **Resumable replay & compaction gaps:** Missed events replay in order before live events; dropped cursor acks deduplicate cleanly by cursor; stale cursors behind compaction receive `gap.resync_required = true`; unsupported protocol versions (such as `v = 1` or `v = 3`) return `unsupported_version` before mutating room state.
- **Restart & handoff recovery:** Under `--features durable`, real OS process restarts restore rooms and pending private dialogs with zero persisted sockets. With a live `ClusterNode`, private turns queued during planned `Drain -> Activate` ownership transfer execute on the successor gateway and remain fetchable via `/rooms/{room_id}/events`.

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
# Default build (auth, revocation, shared order, slow reader eviction, in-memory retries/replay, live 3-voter cluster handoff)
cargo test --locked -p relega-webrooms

# With optional SQLite WAL persistence (adds real OS process restart recovery)
cargo test --locked -p relega-webrooms --features durable
```
