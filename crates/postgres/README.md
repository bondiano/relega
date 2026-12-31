# relega-postgres

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![PostgreSQL](https://img.shields.io/badge/PostgreSQL-17-336791)](https://github.com/bondiano/relega/blob/main/crates/postgres/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

PostgreSQL 17 backend for [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) — providing multi-worker key-value parity ([`PostgresKvStore`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/kv.rs)), deadlock-free transactional durable turns ([`PostgresDurableHost`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs)), and a statement-caching connection pool ([`PgPool`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/pool.rs)).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/postgres.png" alt="relega-postgres — cosmic electrical relay coil crowned with a faceted sapphire crystal elephant crest" width="220" />
  <br />
  <sub><em><code>relega-postgres</code> — shared multi-worker PostgreSQL 17 key-value store and transactional durable host.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-postgres">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#guarantees--design">Guarantees &amp; design</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-postgres?

When multiple bot workers share one PostgreSQL database, naive `SELECT ... UPDATE` loops race on sessions, competing transactions deadlock on opposite lock orders, idle pooled connections die silently behind load balancers, and un-fenced workers corrupt each other's outboxes.

`relega-postgres` enforces strict multi-worker correctness over PostgreSQL 17:

- **Single canonical advisory lock order.** [`PostgresDurableHost`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs) acquires transaction-scoped `pg_advisory_xact_lock` strictly in `addr -> rcpt -> sorted stream -> sorted sched` order so concurrent workers linearize multi-record commits without deadlocking.
- **Full KV & durable-host parity.** [`PostgresKvStore`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/kv.rs) passes the entire `relega-storage` conformance suite (`COLLATE "C"` index-friendly range scans, per-key advisory lock CAS, boundary TTL expiry), while `PostgresDurableHost` implements all 11 durable tables, `REPEATABLE READ` replay snapshots, and CRC32-verified two-phase compaction.
- **Health-checked, statement-caching `PgPool`.** [`PgPool`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/pool.rs) bounds concurrency with a semaphore, verifies idle connections with `SELECT 1` before checkout, redials severed sockets transparently, caches up to 256 prepared statements per connection, supports custom TLS (`connect_with_tls`), and redacts URL credentials from `Debug`.
- **Isolated opt-in dependency boundary.** Verified by `cargo relega graph` (`Build::PostgresBackend`) so neither `relega-postgres` nor `tokio-postgres` ever enters minimal facade, core, storage, SQLite, or Redis builds.

Use `relega-postgres` when multiple stateless worker processes share a managed PostgreSQL database; for single-host zero-ops files use [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), and for multi-node replicated quorum ownership without a central DB use [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md).

## It provides

- **Connection pool (`PgPool`)** ([`src/pool.rs`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/pool.rs)) — `PgPoolConfig` (`connect_timeout = 5s`, `query_timeout = 5s`, `max_connections = 8`), `connect`, `connect_with_config`, `connect_with_tls`, `checkout` (`SELECT 1` liveness + transparent redial), `dial_dedicated`, `StatementCache` (256 statements/conn), `last_driver_error`, and credential-redacted `Debug`
- **Key-value backend (`PostgresKvStore`)** ([`src/kv.rs`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/kv.rs)) — `DEFAULT_KV_TABLE = "relega_kv"`, 63-byte `NAMEDATALEN` validation, idempotent table migration, `COLLATE "C"` primary key for prefix scans, transaction advisory-lock CAS/CAD, and injectable `Clock` TTLs
- **Multi-record durable host (`PostgresDurableHost`)** ([`src/durable.rs`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs)) — `DEFAULT_DURABLE_PREFIX = "durable"` (prefix `<= 44` bytes), 11 prefixed tables (`{p}_actors`, `{p}_inbox`, `{p}_receipts`, `{p}_outbox`, `{p}_domain_ops`, `{p}_stream`, `{p}_stream_meta`, `{p}_stream_checkpoints`, `{p}_subscriptions`, `{p}_ingress_cursor`, `{p}_timers`) with secondary retention/timer indexes, `Tx1`/`Tx2` durable turns, `OwnerEpoch` fencing, cross-worker shared `SubInFlightTracker`, `prune_retention` (delivered outbox, expired receipts & `domain_ops`, inactive timers), `REPEATABLE READ` replay snapshots, CRC32 checkpoint staging/promotion/pruning, and 9 [`PgCrashPoint`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs) hooks

## Quick start

```toml
[dependencies]
relega-postgres = { path = "../relega/crates/postgres" }
relega-storage = { path = "../relega/crates/storage" }
```

```rust
use relega_postgres::{PostgresDurableHost, PostgresKvStore};

let kv = PostgresKvStore::connect(&database_url).await?;
let durable = PostgresDurableHost::connect(&database_url).await?;
// Wire `kv` into VersionedSessionStore / SharedStore / FlowStore / KvScheduleStore,
// and `durable` into two-transaction durable turns and outbox workers.
```

## Architecture

Multiple bot workers share PostgreSQL 17 through semaphore-bounded `PgPool` checkouts; all multi-record writes serialize through a deterministic advisory-lock ordering so concurrent workers never deadlock.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/24-postgres-shared-durable.svg" alt="Multi-process workers through PgPool to PostgresKvStore and PostgresDurableHost using canonical pg_advisory_xact_lock ordering on PostgreSQL 17" width="480" />
  <br />
  <sub><em>Multi-worker PostgreSQL 17 pool, KV CAS, and canonical advisory-lock durable host (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/24-postgres-shared-durable.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/03-durable-turn-outbox-streams.svg">Tx1/Tx2 durable turns &amp; outbox</a>).</em></sub>
</p>

```text
Worker 1 / Worker 2 / ... Worker N
└── PgPool (max_connections semaphore, SELECT 1 health check, 256-entry StatementCache)
    ├── PostgresKvStore      -> pg_advisory_xact_lock(key) -> COLLATE "C" KV table
    └── PostgresDurableHost  -> canonical pg_advisory_xact_lock (addr -> rcpt -> stream -> sched)
                                └── PostgreSQL 17 (11 durable tables, REPEATABLE READ replay)
```

## Guarantees & design

- **Identifier safety:** validates PostgreSQL's 63-byte `NAMEDATALEN` limit on custom KV table names and enforces durable table prefixes `<= 44` bytes before issuing DDL.
- **Prepared statement reuse:** `DurableSql` preformats all table-prefixed statements for zero-reparse reuse inside each pooled connection's `StatementCache`.
- **Fail-closed compaction:** gap resync verifies IEEE CRC32 over staged/active checkpoints and fails closed on corruption; 9 `PgCrashPoint` hooks verify real OS child-process `abort()` crash matrices against live PostgreSQL 17.

## Features & boundaries

- **Features:** none (`std`, `tokio`, `tokio-postgres`).
- **Dependencies (`cargo relega graph`, `Build::PostgresBackend`):** depends solely on `relega-core`, `relega-storage`, `tokio`, and `tokio-postgres`; never leaks into minimal facade, core, storage, SQLite, or Redis builds.

## Verification

Unit tests run without a server; live PostgreSQL 17 suites (KV conformance, competing schedulers, persisted actor restarts, durable-turn and compaction OS crash matrices, stale-owner fencing, subscriptions, and schedules) run via Docker with zero skips:

```sh
cargo test --locked -p relega-postgres
cargo relega test backends
# Or against an existing PostgreSQL 17 instance:
RELEGA_PG_URL="postgres://postgres:postgres@127.0.0.1:5432/relega" \
  cargo test --locked -p relega-postgres -- --ignored
```

Key suite: [live PostgreSQL 17 integration & crash matrix](https://github.com/bondiano/relega/blob/main/crates/postgres/tests/postgres_integration.rs).

## Related crates & docs

- [Storage & Persistence Guide](https://bondiano.github.io/relega/docs/storage/#backends) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/)
- Sibling backends: [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) · [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md) · [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
