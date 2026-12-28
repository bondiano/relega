# `relega-sqlite`

File-backed SQLite (`WAL` + verified `PRAGMA synchronous = FULL`) implementation of `relega-storage` (`S1`–`S4`, `S7`–`S8`, `MSG2`, `MSG3`, `MSG5`).

## What It Provides

- **[`SqliteStore`](src/kv.rs):** file-backed and in-memory `KeyValueStore` with `BEGIN IMMEDIATE` atomic compare-and-set, validated custom table names, idempotent migrations, and verified `PRAGMA synchronous = FULL`.
- **[`SqliteDurableHost`](src/durable.rs):** two-transaction durable turn host (`Tx1` atomic intake + receipt reservation; `Tx2` fenced snapshot, cursor, outbox intent, fact stream, and schedule commit), plus `S8` two-phase checkpoint promotion and safe history pruning.

Intended for single-host, single-database deployments. For multi-worker shared databases use `relega-postgres`; for replicated fault-tolerant ownership use `relega-cluster-net`.

## Verification

```sh
cargo test --locked -p relega-sqlite
```
