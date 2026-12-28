# `relega-sqlite`

File-backed SQLite (`WAL` + verified `PRAGMA synchronous = FULL`) implementation of [`relega-storage`](../storage/README.md). See the [storage guide](../../docs/storage.md#backends) and [operations guide](../../docs/operations.md) for deployment topology and recovery procedures.

## What It Provides

- **[`SqliteStore`](src/kv.rs):** file-backed and in-memory `KeyValueStore` with `BEGIN IMMEDIATE` atomic compare-and-set, validated custom table names, idempotent schema migrations, boundary TTL expiry, and verified `PRAGMA synchronous = FULL`.
- **[`SqliteDurableHost`](src/durable.rs):** two-transaction durable turn host (`Tx1` atomic intake + receipt reservation; `Tx2` owner-epoch-fenced snapshot, cursor, outbox intent, fact stream, and schedule commit), resumable stream subscriptions, durable schedule admission, two-phase verified checkpoint promotion with safe history pruning, and [`CrashPoint`](src/durable.rs) hooks for OS child-process crash verification.

## Deployment Boundary

Intended for single-host, single-database deployments. For multi-worker shared databases use [`relega-postgres`](../postgres/README.md); for replicated fault-tolerant ownership use [`relega-cluster-net`](../cluster-net/README.md).

## Verification

```sh
cargo test --locked -p relega-sqlite
```
