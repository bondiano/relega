# `relega-postgres`

PostgreSQL backend for Relega providing both key-value parity ([`PostgresKvStore`](src/kv.rs)) and the multi-record transactional durable host ([`PostgresDurableHost`](src/durable.rs)). See the [storage guide](../../docs/storage.md#backends) and [messaging guide](../../docs/messaging.md) for deployment profiles and durability semantics.

## Guarantees & Design

- **Isolation from minimal builds:** opt-in crate verified by `cargo relega graph` (`Build::PostgresBackend`); neither `relega-postgres` nor `tokio-postgres` enters minimal facade, core, storage, or Redis builds.
- **Connection pool ([`PgPool`](src/pool.rs)):** bounded semaphore pool (`PgPoolConfig`) with connect and statement timeouts, idle-connection liveness verification (`SELECT 1`), optional TLS (`PgPool::connect_with_tls`), background connection error capture, and credential-redacted `Debug`.
- **Key-value parity ([`PostgresKvStore`](src/kv.rs)):** validates PostgreSQL's 63-byte identifier limit (`NAMEDATALEN`), idempotent table migration, atomic `compare_and_set` with per-key transaction advisory locks, boundary TTL expiry on read, and `COLLATE "C"` range-indexed prefix scans.
- **Multi-record durable turns ([`PostgresDurableHost`](src/durable.rs)):** enforces a single canonical transaction-scoped advisory lock order (`addr` → `rcpt` → sorted `stream` → sorted `sched`) so concurrent workers cannot deadlock. Runs two-transaction durable turns (`Tx1` intake + receipt reservation; `Tx2` fenced snapshot, cursor, outbox intent, fact stream, and schedule commit), `REPEATABLE READ` read-only replay snapshots, two-phase checkpoint staging/promotion/pruning with CRC32 verification on gap resync (fail-closed on corruption), and [`PgCrashPoint`](src/durable.rs) hooks for OS child-process `abort()` crash matrices.

## Verification

Unit tests run without a server; live PostgreSQL 17 tests (including key-value conformance, competing schedulers, persisted actor restarts, durable-turn and compaction child-process crash matrices, stale-owner fencing, subscriptions, and schedules) run via Docker with zero skips:

```sh
cargo test --locked -p relega-postgres
cargo relega test backends
```
