# relega-cluster-store

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Engine](https://img.shields.io/badge/storage-redb%20MVCC%20%2B%20Paxos-0f766e)](https://github.com/bondiano/relega/blob/main/crates/cluster-store/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Bifrost-style ACID `redb` materialized shard storage engine, replicated [`relega_storage::DurableHost`] (`ClusterDurableHost`), Metadata Shard 0 online split/merge, HRW dirty-key worker discovery, and cross-shard Durable Sagas for [Relega](https://github.com/bondiano/relega/blob/main/README.md) clusters.

## What It Provides

- **`RedbShardStore`** ([`src/redb_engine.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/redb_engine.rs)): Deterministically materializes committed `Command::OpaqueLog` entries from [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) into per-shard ACID `redb` B-tree tables (supporting custom `redb::StorageBackend` injection for deterministic crash-FS simulation), eliminating the 16 MiB RAM snapshot wall.
- **Streaming MVCC snapshots**: Exports and installs multi-hundred-MiB shard snapshots (verified at 50,000 keys / 544 MiB) in bounded chunks directly from `redb::ReadTransaction` MVCC views without cloning state in memory.
- **`ClusterDurableHost`** ([`src/host.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/host.rs)): Full [`relega_storage::DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) parity (Tx1/Tx2 turns, consensus-replicated non-idempotent claims with 0-RTT fast path for `supports_dedup`, resumable fact streams, shared subscriptions, replicated durable schedules, verified compaction, and automatic retention pruning) over pipelined Multi-Paxos and clock-free `ReadIndex`, directly powering `OmniRuntime::with_cluster`, `relega-agent`, and `GraphRunner`.
- **`ClusterWorkerPool`** ([`src/host.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/host.rs)): Cursor-paginated HRW dirty-key discovery (`DIRTY_KEYS_TABLE`) with per-actor error isolation so non-voting workers automatically drain actors with pending inbox, ready outbox, or due timers.
- **`DurableSagaCoordinator` & `LedgerAccountClient`** ([`src/saga.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/saga.rs)): Crash-recoverable cross-shard Two-Phase-Hold (`Reserve -> Confirm / Compensate`) Sagas with head-drain concurrency, persisted `Compensating` transition, `SAGA_TIMEOUT_HANDLER` recovery, and self-transfer safety over `ClusterDurableHost`, `StepJournal`, and replicated schedules.
- **Metadata Shard 0 & online split/merge** ([`src/metadata.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/metadata.rs), [`src/split.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/split.rs)): Replicated routing control plane (`ShardId = u32`, `ShardEpoch`), two-phase linearizable `OnlineShardManager::{split_shard, merge_shards}` with `SetShardFence` / `ClusterError::ShardMoved`, and cluster-coordinated `ClusterMigrationCoordinator`.

## Actor stream routing

A turn appends facts on the actor shard. Reads, subscriptions and range migrations use the same routing key. `es:<address>` names an address explicitly. The default `stream:k` belongs to `actor:k` and `stream:ledger:k` belongs to `ledger:k`.

Use `DurableHost::actor_stream_id` for generated IDs. With hash or range partitioning, the default key `ledger:k` belongs to `actor:ledger:k` and resolves to `es:actor:ledger:k` to avoid colliding with the `ledger` namespace. A static single shard keeps existing IDs. Before upgrading a partitioned cluster or enabling sharding, check ambiguous IDs, checkpoints and subscription cursors for migration. There is no automatic data migration.

Receipt keys are independent of stream routing. When mixing compound default keys and namespaces, use distinct `DurableActorsConfig::receipt_prefix` values from the start. For example, `rcpt:actor:` for the default pool separates `ledger:k` from key `k` in the `ledger` namespace. Changing a live prefix without migrating retained receipts breaks deduplication.

Custom fact streams and revision guards must route to the actor shard. With range partitioning, their routing key must equal the actor address so a split keeps them together.

## Verification

```sh
cargo test --locked -p relega-cluster-store
./scripts/jepsen-linux.sh
cargo test --locked --release -p relega-cluster-store --test cluster_store_bench -- --ignored --nocapture
```

Key suites: [Bifrost conformance & 50k-key streaming snapshot](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/bifrost_cluster_durable.rs) · [5-node live online split/merge & zero-ping-pong auto-migration](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/online_split_and_automigrate.rs) · [deterministic `turmoil` + unified WAL/`redb` crash-FS](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/turmoil_crash_sim.rs) · [5-OS-process Jepsen/Vörtex (Porcupine + Elle + 0-duplicate audit + `tmpfs ENOSPC`)](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/jepsen_vortex.rs) · [honest production benchmarks & soak](https://github.com/bondiano/relega/blob/main/crates/cluster-store/tests/cluster_store_bench.rs).

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
