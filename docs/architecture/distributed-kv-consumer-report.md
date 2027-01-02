# Standalone Distributed KV Consumer Report (`K07`)

> Reproducible test & measurement harness: `crates/cluster-store/tests/kv_conformance_and_consumer.rs::k07_standalone_kv_consumer_swaps_memory_sqlite_cluster_with_zero_app_changes`
> Command: `cargo test --locked -p relega-cluster-store --features distributed-kv --test kv_conformance_and_consumer k07_ -- --nocapture`

## 1. Zero-Edit Backend Swap Without Business Actors

`VersionedConfigService<S: KeyValueStore>` implements a standalone versioned configuration service with:

- optimistic creation (`compare_and_set(CasExpected::Absent, ...)`),
- version-fenced updates (`compare_and_set(CasExpected::Version(v), ...)` + stale-version conflict verification),
- temporary feature flags with TTL expiration (`set(..., Some(Duration::from_millis(300)))`),
- ordered prefix listing (`scan_all("appcfg:", 2)`).

It depends **exclusively** on `relega_storage::KeyValueStore` — zero `DurableHost`, zero actor runtime, and zero chat SDK crates. Executing the exact same generic `run_standalone_consumer_scenario` function unmodified produced identical outputs across all three backends:

| Backend | Application Code Edits | Resulting Keys After TTL Expiry |
| --- | --- | --- |
| `MemoryStore` | 0 | `[("appcfg:rate_limit", "250"), ("appcfg:region", "eu-west")]` |
| `SqliteStore` (`WAL + FULL`) | 0 | `[("appcfg:rate_limit", "250"), ("appcfg:region", "eu-west")]` |
| 3-node TCP+mTLS `ClusterKvStore` | 0 | `[("appcfg:rate_limit", "250"), ("appcfg:region", "eu-west")]` |

## 2. Measured Throughput & Latency (3-Node Local TCP+mTLS Cluster)

Measured sequentially on a 3-voter cluster (Metadata Shard 0 + Data Shard 1, `RedbDurabilityMode::Immediate` with full fsync per consensus commit, loopback mTLS, debug test build):

| Operation | Throughput | p50 Latency | p99 Latency | Notes |
| --- | --- | --- | --- | --- |
| `set` (quorum write + fsync) | **30.0 ops/s** | **32.84 ms** | **47.06 ms** | Sequential single-client Multi-Paxos commit (`Immediate` fsync) |
| `compare_and_set` (quorum CAS + fsync) | **39.2 ops/s** | **25.04 ms** | **32.16 ms** | Single-key atomic CAS inside one shard slot |
| `get` (`ReadIndex`, 0 WAL writes) | **1,800.1 ops/s** | **0.48 ms** | **1.58 ms** | Quorum `ReadIndex` against non-blocking `redb` MVCC snapshot |
| `scan_all` (60 keys, 4 pages × 15) | ~6,486 keys/s | **9.25 ms total** | — | Ordered opaque cursor across linearizable shard reads |

## 3. Operational Limits & Separate Network KV Service Decision

- **Write cost**: Sequential single-client writes pay one full Multi-Paxos round + disk `fsync` (~25–33 ms locally; amortizes substantially under concurrent batching or `RedbDurabilityMode::GroupCommit`). Use `ClusterKvStore` for small/medium strongly consistent metadata, configuration, feature flags, and coordination locks — not for high-volume bulk analytical writes.
- **Tombstone retention**: Monotonic high-water versions (`VersionResetPolicy::MonotonicAcrossDelete`) keep a compact tombstone row per deleted key in `KV_DATA_TABLE` so stale CAS/CAD calls never succeed after delete + recreate; keyspaces with unbounded churn of unique keys should namespace or bound key cardinality.
- **Multi-key atomicity**: Cross-key atomic transactions are intentionally unsupported; cross-key invariants belong in single-aggregate actors or durable sagas (`X08`).
- **Standalone network KV daemon**: Not justified for `0.5.0`. Embedding `ClusterKvStore` directly over `ClusterNode` + `ClusterDurableHost` satisfies both actor apps and standalone Rust services without adding a separate server protocol to maintain; a dedicated network KV service should only be considered if concrete external demand arises after `0.5.0`.
