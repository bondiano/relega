# `relega-postgres`

PostgreSQL backend for Relega providing both key-value parity ([`PostgresKvStore`](src/kv.rs), [`S1`](../../docs/roadmap/storage.md#s1)/[`S2`](../../docs/roadmap/storage.md#s2)/[`S4`](../../docs/roadmap/storage.md#s4)/[`S5`](../../docs/roadmap/storage.md#s5)) and the multi-record transactional durable host ([`PostgresDurableHost`](src/durable.rs), [`S7`](../../docs/roadmap/storage.md#s7)/[`MSG2`](../../docs/roadmap/messaging.md#msg2)/[`MSG3`](../../docs/roadmap/messaging.md#msg3)/[`MSG5`](../../docs/roadmap/messaging.md#msg5)/[`S8`](../../docs/roadmap/storage.md#s8)).

## Guarantees & Design

- **Isolation from minimal builds:** opt-in crate verified by `cargo relega graph` (`Build::PostgresBackend`); neither `relega-postgres` nor `tokio-postgres` enters minimal facade, core, storage, or Redis builds.
- **Connection pool ([`PgPool`](src/pool.rs)):** bounded semaphore pool (`PgPoolConfig`) with connect and statement timeouts, idle-connection liveness verification (`SELECT 1`), optional TLS (`PgPool::connect_with_tls`), and credential-redacted `Debug`.
- **Key-value parity ([`PostgresKvStore`](src/kv.rs)):** validates PostgreSQL's 63-byte identifier limit (`NAMEDATALEN`), idempotent table migration, atomic `compare_and_set` with per-key transaction advisory locks, boundary TTL expiry on read, and `COLLATE "C"` range-indexed prefix scans.
- **Multi-record durable turns ([`PostgresDurableHost`](src/durable.rs)):** enforces a single canonical advisory lock ordering (`addr` → `rcpt` → sorted `stream` → sorted `sched`), `REPEATABLE READ` read-only replay snapshots, fail-closed checkpoint decoding with CRC32 verification on `MSG3` gap resync, and `PgCrashPoint` hooks for real OS child-process `abort()` crash matrices.

## Verification

Unit tests run without a server; live PostgreSQL 17 tests (including the S7/S8.3 child-process crash matrix, stale-owner fencing, `T2`, `S2`, `S4`, `MSG2`/`MSG3`/`MSG5`/`S8`) run via Docker with zero skips:

```sh
cargo test --locked -p relega-postgres
cargo relega test backends
```
