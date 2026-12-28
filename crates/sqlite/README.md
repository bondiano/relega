# relega-sqlite

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](../../Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](../../LICENSE-MIT)
[![SQLite](https://img.shields.io/badge/SQLite-WAL%20%2B%20FULL-0f766e)](Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](../../Cargo.toml)

Single-file SQLite WAL (`PRAGMA synchronous = FULL`) backend implementing [`relega-storage`](../storage/README.md) — with atomic `BEGIN IMMEDIATE` KV persistence, crash-verified two-transaction durable turns, and opt-in Tokio group-commit batching.

<p align="center">
  <img src="../../docs/assets/crates/sqlite.png" alt="relega-sqlite — compact single-host cosmic electrical relay seated atop a feather-etched crystal vault cylinder wrapped in two glowing WAL rings" width="220" />
  <br />
  <sub><em><code>relega-sqlite</code> — single-file SQLite WAL (<code>synchronous = FULL</code>) storage and crash-verified durable turns.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-sqlite">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#durability--crash-guarantees">Durability &amp; crash guarantees</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="../../README.md">Workspace</a>
</p>

## Why relega-sqlite?

Single-host bots often either lose all in-progress state on restart or spin up an entire external database cluster just to persist sessions, schedules, and outboxes. Meanwhile, default SQLite settings (`synchronous = NORMAL`, missing write locks) silently drop committed transactions on power loss or fail with spurious `SQLITE_BUSY` errors under concurrency.

`relega-sqlite` ships a zero-external-service, OS-crash-verified SQLite engine built on bundled `rusqlite`:

- **Verified `WAL` + `PRAGMA synchronous = FULL`.** File-backed databases enforce Write-Ahead Logging and explicitly verify `synchronous = FULL` (`2`) so acknowledged commits survive OS crashes (`abort()`).
- **Atomic `BEGIN IMMEDIATE` KV & 11-table durable schema.** [`SqliteStore`](src/kv.rs) implements the full `KeyValueStore` conformance contract, while [`SqliteDurableHost`](src/durable.rs) executes two-transaction durable turns (`Tx1` intake + receipt; `Tx2` owner-epoch-fenced snapshot, cursor, outbox intent, fact stream, and schedule commit) across 11 idempotently migrated tables.
- **Opt-in Tokio group-commit batching (`feature = "tokio"`).** [`AsyncSqliteDurableHost`](src/async_durable.rs) coalesces concurrent writes onto a dedicated writer thread inside one `BEGIN IMMEDIATE ... COMMIT` transaction with per-operation `SAVEPOINT` rollback isolation, paired with a Semaphore-bounded read-only WAL `ReadPool`.
- **12 deterministic OS crash-injection points.** [`CrashPoint`](src/durable.rs) enables real child-process `abort()` crash matrices across admit, turn commit, outbox claim, schedule admission, and two-phase checkpoint compaction.

Use `relega-sqlite` for single-host deployments requiring zero external infrastructure; for shared multi-worker databases use [`relega-postgres`](../postgres/README.md), and for replicated multi-node fault tolerance use [`relega-cluster-net`](../cluster-net/README.md).

## It provides

- **Key-Value store (`SqliteStore`)** ([`src/kv.rs`](src/kv.rs)) — `open`, `open_in_memory`, `open_with_table_and_clock`, `migrate`, `verify_synchronous_full`, `journal_mode`; `BEGIN IMMEDIATE` atomic CAS/CAD, validated table names, and boundary TTL expiry
- **Two-transaction durable host (`SqliteDurableHost`)** ([`src/durable.rs`](src/durable.rs)) — 11 tables (`durable_actors`, `durable_inbox`, `durable_receipts`, `durable_outbox`, `durable_domain_ops`, `durable_stream`, `durable_stream_meta`, `durable_subscriptions`, `durable_ingress_cursor`, `durable_stream_checkpoints`, `durable_timers`), fenced outbox delivery, resumable subscriptions, durable schedules, two-phase CRC32 checkpoint promotion/pruning, and 12 `CrashPoint` hooks
- **Async group-commit host (`AsyncSqliteDurableHost`, `feature = "tokio"`)** ([`src/async_durable.rs`](src/async_durable.rs)) — `GroupCommitConfig` (`max_batch = 64`, `linger = 0`, `read_pool_size = 4`), single-transaction write coalescing with per-op `SAVEPOINT` isolation, concurrent `query_only = ON` WAL `ReadPool`, and batch/op counters

## Quick start

```toml
[dependencies]
relega-sqlite = { path = "../relega/crates/sqlite" }
relega-storage = { path = "../relega/crates/storage" }
```

```rust
use relega_sqlite::SqliteStore;
use relega_storage::session::{SessionScope, SharedStore, VersionedSessionStore};

let store = SqliteStore::open("bot.sqlite")?;
let sessions = VersionedSessionStore::new(
    store.clone(),
    SessionScope::new("my-bot", "session"),
    MySessionCodec,
);
let shared = SharedStore::new(store);
```

For high-concurrency async Tokio durable turns, enable `features = ["tokio"]` and construct `AsyncSqliteDurableHost::open("bot.sqlite")?`.

## Architecture

Writes serialize cleanly through `BEGIN IMMEDIATE` (with optional group-commit batching and per-operation `SAVEPOINT` isolation in async mode) while WAL allows concurrent snapshot readers.

<p align="center">
  <img src="../../docs/diagrams/d2/23-sqlite-wal-durable.svg" alt="SQLite WAL architecture with SqliteStore, SqliteDurableHost, AsyncSqliteDurableHost group-commit writer, WAL ReadPool, BEGIN IMMEDIATE SAVEPOINT, and 11 durable tables" width="540" />
  <br />
  <sub><em>SQLite WAL key-value, durable host, and Tokio group-commit topology (<a href="../../docs/diagrams/d2/23-sqlite-wal-durable.d2">D2 source</a> · see also <a href="../../docs/diagrams/d2/03-durable-turn-outbox-streams.svg">Tx1/Tx2 durable turns &amp; outbox</a>).</em></sub>
</p>

```text
Bot Handlers / Polling / Webhook / Flows / Schedules
├── SqliteStore              -> BEGIN IMMEDIATE atomic CAS / TTL / prefix scan
├── SqliteDurableHost        -> Sync Tx1 (admit) + Tx2 (fenced commit + outbox + streams)
└── AsyncSqliteDurableHost   -> Dedicated group-commit writer (SAVEPOINT per op, max_batch=64)
                             -> Concurrent WAL ReadPool (SQLITE_OPEN_READ_ONLY, query_only=ON)
                                └── Single file: SQLite WAL + verified PRAGMA synchronous = FULL
```

## Durability & crash guarantees

- **Single-host deployment boundary:** designed for one host owning one local SQLite file (bundled `rusqlite`, no external SQLite library required).
- **Verified crash matrices:** integration tests spawn real OS child processes aborted at every `CrashPoint` across durable turn admission/commit, logged Telegram outbox & album delivery, webhook `AckBoundary::Logged`, recurring schedules, and two-phase event-sourced checkpoint promotion/pruning.
- **SAVEPOINT batch isolation:** under `AsyncSqliteDurableHost`, a single rejected or conflicting operation inside a coalesced group-commit transaction rolls back strictly to its own `SAVEPOINT` without aborting sibling operations in the same `fsync`.

## Features & boundaries

| Feature | Default | Enables |
| --- | --- | --- |
| *(none)* | yes | `SqliteStore` and `SqliteDurableHost` — zero Tokio, HTTP, or Telegram deps |
| `tokio` | no | `AsyncSqliteDurableHost`, `GroupCommitConfig`, dedicated group-commit writer + WAL `ReadPool` |

Verified by [`cargo relega graph`](../../xtask/src/graph.rs) (`Build::Storage` for default build: depends strictly on `relega-core`, `relega-storage`, `rusqlite`, `serde`, `serde_json`, `thiserror`).

## Verification

```sh
cargo test --locked -p relega-sqlite
cargo test --locked -p relega-sqlite --features tokio
```

Key suites: [KV conformance](tests/sqlite_kv.rs) · [durable turns & crashes](tests/durable_turns.rs) · [event sourcing & compaction](tests/event_sourcing.rs) · [logged outbox effects](tests/logged_effects.rs) · [logged albums](tests/logged_albums.rs) · [durable schedules](tests/schedules.rs) · [durable webhooks](tests/webhook_durable.rs).

## Related crates & docs

- [Storage & Persistence Guide](../../docs/storage.md#backends) · [Operations Guide](../../docs/operations.md) · [Group Bot Example](../../examples/group/README.md) · [Restaurant Example](../../examples/restaurant/README.md)
- Sibling backends: [`relega-storage`](../storage/README.md) · [`relega-postgres`](../postgres/README.md) · [`relega-redis`](../redis/README.md)

## License

Dual-licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
