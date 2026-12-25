# Authenticated WebSocket Rooms with Recovery (`A3` + `A4`)

Multi-user authenticated rooms with a registered bot participant, isolated private registration forms, unified `v = 2` wire protocol, durable SQLite `S7`/`MSG2`/`MSG3` recovery, and live cluster handoff (`R5`/`R6`/`DM3`) — built with zero Telegram dependencies.

## Run

```bash
# Default build: pure Rust in-memory store (zero Telegram, zero SQLite/libsqlite3)
cargo run --locked -p relega-webrooms

# Durable SQLite WAL + synchronous=FULL (opt-in `--features durable`, survives process restarts)
RELEGA_WEBROOMS_DB=/tmp/webrooms.sqlite cargo run --locked -p relega-webrooms --features durable
```

Open `http://127.0.0.1:3001/` in two browser profiles (for example `alice` and `bob`).

## Endpoints and Wire Protocol (`v = 2`)

- `POST /auth/login` / `POST /auth/logout` / `GET /auth/me` — `HttpOnly; SameSite=Strict` cookie and `Authorization: Bearer` tokens (never accepted in URL query parameters).
- `GET /rooms` / `POST /rooms` — list authorized rooms and create rooms.
- `POST /rooms/{room_id}/members` / `DELETE /rooms/{room_id}/members/{member}` — owner-only membership management; revoking immediately evicts all active tabs with WebSocket close `4003`.
- `GET /rooms/{room_id}/events?from_seq=1&scope=room|private` — authorized sequence fetch for disconnected browsers (`AC-A4.4`), rejected with `403` after membership revocation.
- `GET /ws/rooms/{room_id}?last_cursor=N&sub=ID` — upgrades only after auth, origin, and membership checks; replays missed `MSG3` stream events (`replayed: true`) strictly before switching to live delivery, or reports an explicit `gap` (`resync_required: true`) when older than the compacted window.
- Client frames (`v = 2`):
  - Command: `{"v":2,"scope":"room"|"private","command_id":"...","text":"..."}`
  - Cursor ack: `{"v":2,"ack_cursor":42}`
- Server frames (`v = 2`): `joined`, `room_event`, `private`, `receipt` (`accepted` | `committed` | `conflict` | `rejected`), `error`.
- `GET /healthz` — R3 health probe (`200` healthy / `503` draining or unavailable).

## Tests

```bash
# Without SQLite (A3 + in-memory A4.2/A4.3 + live cluster handoff A4.4)
cargo test --locked -p relega-webrooms

# With optional SQLite WAL persistence (adds AC-A4.1 real OS process restart)
cargo test --locked -p relega-webrooms --features durable
```

Covers `AC-A3.1..A3.3` (authentication, revocation, shared order, bot isolation, slow reader eviction) and `AC-A4.1..A4.4` (real OS process restart recovery with zero persisted sockets, retries after durable admission and after commit, cursor replay + compaction gap + revocation, and live 3-voter TCP+mTLS handoff across two gateways).
