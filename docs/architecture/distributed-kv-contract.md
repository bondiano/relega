# Distributed Key-Value Store Contract (`K01`)

This specification defines the formal contract mapping `relega_storage::KeyValueStore` operations onto Relega's sharded Multi-Paxos cluster (`relega-cluster-store`), serving as the normative baseline for `K02`–`K07`.

## 1. Shard Mapping & Atomicity Boundary

- **Routing:** Every key `k` maps deterministically to a single authoritative key-range shard via `ShardRouter` (`range_lo <= k < range_hi`) fenced by `(shard_id, shard_epoch)`.
- **Single-key atomicity (`KvAtomicityScope::SingleKeyAtomic`):** `get`, `get_versioned`, `set`, `delete`, `compare_and_set`, and `compare_and_delete` are atomic and linearizable on the shard owning `k`.
- **Multi-key scan (`KvAtomicityScope::MultiKeyNonTransactionalScan`):** `scan(prefix, cursor, limit)` traverses ordered key-range shards matching `prefix`. It guarantees complete coverage of all live keys on an unchanged dataset and strictly forbids silent truncation during concurrent writes or `split`/`merge`, **without** claiming a global cross-shard snapshot transaction.
- **Multi-key transactions (`KvAtomicityScope::MultiKeyTransactionUnsupported`):** Cross-key atomic transactions are explicitly **not** part of `KeyValueStore`; cross-key business workflows must use single-aggregate partitioning or durable sagas (`X08`).

## 2. Consistency, Monotonic Versions After Delete, and Quorum Loss

| Property | Formal Rule | Counterexample Rejected by Tests |
| :--- | :--- | :--- |
| **Read/Write Consistency** | Linearizable quorum: writes commit through shard Multi-Paxos majority; reads use `ReadIndex` (never stale follower memory) | Deposed leader returning stale value after a committed write on the new leader (`K03`) |
| **Version After Delete** | Every key tracks a persisted high-water `Version` tombstone (`max_version`). Deleting key `k` at `Version(v)` and re-creating `k` assigns `Version(v + 1)` — **never resets to `Version(1)`** | Stale `compare_and_set(Version(1))` succeeding after delete + recreate (`K02`) |
| **Concurrent CAS** | Under concurrent `compare_and_set` with the same `CasExpected`, **at most one** succeeds; all others return `Ok(CasOutcome::Conflict)` | Forged history with two `Updated` CAS responses on the same version (`K03` negative control) |
| **Quorum Loss** | Minority partition / `< majority` voters alive MUST return `Err(StorageError::Backend { kind: Unavailable, .. })` or timeout; **never** returns `Ok(_)` | Client observing `Ok(Version(_))` or `Ok(CasOutcome::Updated(_))` while 2 of 3 voters are down (`K02`) |

## 3. TTL Clock Model (`K04`)

- **Model (`KvTtlClockModel::ReplicatedMonotonicLogicalMs`):** Every write/read/CAS operation evaluates expiration against a replicated monotonic logical timestamp `effective_now_ms = max(leader_wall_ms, shard_max_committed_ts_ms)` persisted inside every committed log entry.
- **Failover & PITR:** Once a key expires at `effective_now_ms >= expires_at_ms`, a new leader or archive PITR restore at or past that point never resurrects the expired value; recreating an expired key allocates `Version(prev + 1)`.
- **Clock skew handling:** Backward local wall-clock jumps are clamped by `shard_max_committed_ts_ms` and flagged explicitly when skew exceeds configured tolerance (`ClockSkewDetected` diagnostic / metric).

## 4. Opaque Prefix-Scan Cursor & Split/Merge Invalidation (`K05`)

- **Cursor choice (`KvCursorPolicy::OpaqueKeyAndEpochResumeOrInvalidate`):** Cursors are opaque serialized tokens containing `{ version: 1, prefix, last_returned_key, routing_epoch }`. Callers must never parse or fabricate cursors.
- **Empty pages & concurrent writes:** Pagination skips empty shard gaps internally and never terminates early (`next_cursor = None`) until the last shard overlapping `prefix` is exhausted.
- **Topology changes (`split` / `merge`):**
  - Because shards are ordered by contiguous key ranges, resuming strictly after `last_returned_key` across the refreshed `ShardRouter` seamlessly continues across a `split` or `merge` without skipping or duplicating already-emitted keys;
  - If a cursor token is malformed, mismatched to `prefix`, or references an incompatible cursor schema version, the store returns an explicit error (`StorageError::InvalidKey` / `CursorInvalidated`) requiring the caller to restart from `cursor = None` — **never** silently truncating the remaining keys.

## 5. Operation Contract Matrix

Verified programmatically against `relega_storage::DISTRIBUTED_KV_CONTRACT` in `crates/storage/tests/storage_provider_matrix.rs`, Porcupine single-key linearizability in `crates/cluster-store/tests/kv_linearizability.rs` (`K02`–`K03`), and full portable `KeyValueStore` conformance on a live 3-node TCP+mTLS cluster in `crates/cluster-store/tests/kv_conformance_and_consumer.rs` (`K04`–`K07`):

1. `get / get_versioned` (`SingleKeyAtomic`)
2. `set` with optional TTL (`SingleKeyAtomic`)
3. `delete / compare_and_delete` (`SingleKeyAtomic`)
4. `compare_and_set` (`SingleKeyAtomic`)
5. `scan` (`MultiKeyNonTransactionalScan`)
6. `multi_key_transaction` (`MultiKeyTransactionUnsupported`)

## 6. Verified Read Model & Scan Constraints (`K06`)

- **Linearizable single-key reads (`ReadIndex`)**: Every `get`, `get_versioned`, and per-shard `KvScanPrefix` RPC executes under a quorum `ReadIndex` barrier against a non-blocking `redb::ReadTransaction` MVCC snapshot (0 WAL writes, 0 fsyncs). Stale leader reads are blocked by quorum leases / heartbeat rounds.
- **Scan consistency boundary**: Each shard page is evaluated atomically at its local `ReadIndex` slot, and keys are merged strictly in ascending lexicographic order (`ScanOrder::Ordered`) across range-partitioned shards. Multi-page scans are **not** globally snapshot-isolated across concurrent writes to different shards (`KvAtomicityScope::MultiKeyNonTransactionalScan`), and concurrent writes strictly after `last_key` become visible on subsequent pages without ever causing duplicates or silent truncation.
- **TTL & clock-skew boundary**: `META_KV_LOGICAL_MS_KEY` is replicated on every KV mutation and persisted inside MVCC full snapshots, PITR archives, and range split/merge streams (MVCC Tag `19`). Setting `ClusterKvConfig::with_max_backward_clock_skew(bound)` turns clock-assumption violations into explicit `StorageError::Backend { kind: Unavailable }` errors instead of silently clamping arbitrarily stale node clocks.
- **Cursor topology policy**: `CursorTopologyPolicy::ResumeAcrossSplitMerge` (default) resumes strictly after `last_key` over refreshed contiguous key-range shards across `split_shard` and `merge_shards`; `CursorTopologyPolicy::InvalidateOnTopologyChange` explicitly rejects cursors whose `routing_version` changed with `StorageError::Backend { kind: Busy }` so strict callers restart from `cursor = None`.
- **Feature gate**: Enabled via `relega-cluster-store` feature `distributed-kv`. Version conformance uses `VersionResetPolicy::MonotonicAcrossDelete` (high-water tombstones never reset back to `Version(1)`).
