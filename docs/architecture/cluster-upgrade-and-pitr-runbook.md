# Cluster Upgrade, Rollback Boundary, and PITR Archive Recovery (`A09`)

This runbook documents the supported cluster upgrade workflow, the exact rollback boundary, Point-in-Time Recovery (PITR) from tiered archives, and expected failure behavior under single-node and quorum loss for Relega `0.5.0`.

Automated verification lives in [`crates/cluster-store/tests/upgrade_and_pitr_acceptance.rs`](../../crates/cluster-store/tests/upgrade_and_pitr_acceptance.rs) (`relega-cluster-store --features distributed-kv`).

## 1. Pre-Upgrade Checklist

Before upgrading any voter in a 3-node or 5-node cluster:

1. **Confirm full quorum health**: all voters report ready (`/readyz` = 200) and SWIM peers show `alive`.
2. **Capture a verified MVCC archive snapshot** on every active shard via `ArchiveManager::upload_shard_snapshot` (`LocalFsArchiveStore` or `relega-cluster-archive-s3`), recording `(base_slot, timestamp_ms, crc32, byte_len)` from `SnapshotManifest`.
3. **Verify archived WAL continuity**: confirm closed WAL segments (`WalSegmentManifest`) have no slot gaps after `base_slot`.
4. **Pause topology mutations**: avoid starting online `split_shard` / `merge_shards` operations during the rolling binary swap.

## 2. Supported Rolling Upgrade Procedure (Wire `v3 ↔ v4`)

Relega supports rolling voter upgrades one node at a time while preserving:

- Active persisted durable timers (`ScheduleOp::Upsert`);
- Pending and in-flight outbox effects (`OutboxRecord`);
- Admission/completion receipts (`DurableReceipt`);
- Distributed KV keys, strictly monotonic `Version` counters, and replicated logical-clock TTL floor (MVCC Tag `19`).

Steps per voter (followers first, leader last):

1. Mark the voter draining (`ClusterNode::begin_drain`) so readiness stops routing new external ingress to it.
2. Gracefully shut down the voter (`ClusterNode::shutdown`) so its local `redb` store and WAL flush cleanly without removing persisted directories.
3. Start the new binary pointing at the **same persisted data directory** (`WAL` + `redb` files).
4. Reconnect cluster mTLS mesh and wait until `applied_slot` catches up with the shard leader and `/readyz` returns `200`.
5. Proceed to the next voter only after the restarted voter is healthy in quorum.

## 3. Rollback Boundary

| Window | Allowed Action | Guarantee |
|---|---|---|
| **Pre-cutover (before any new `0.5.0`-only write / schema bump / Tag 18–19 KV write)** | In-place binary downgrade to `0.4.0` or cutback to the pre-upgrade SQLite database (`A07`) | **Safe & lossless.** No incompatible records exist in the log or `redb` tables. |
| **Mixed rolling window (`v3 ↔ v4` wire, no `0.5.0`-only schema upgrades committed)** | Stop rolling upgrade and restart upgraded voters back on `0.4.0` | **Safe** provided no `distributed-kv` (`Tag 18`/`19`) or `schema_version >= 2` records have been committed. |
| **Post-cutover (after new `0.5.0` writes, KV Tag 18–19 mutations, or schema-v2 turns commit)** | **Do NOT blindly downgrade binaries in place.** Restore a clean cluster copy from the pre-upgrade archive point using PITR (§4). | Prevents silent misinterpretation of new MVCC tags or incompatible actor schema versions (`UnsupportedSchemaVersion` fail-closed). |

## 4. Point-in-Time Recovery (PITR) Procedure

To restore a clean, isolated cluster copy to a chosen `target_slot` or `target_timestamp_ms`:

1. Provision fresh empty storage directories (`RedbShardStore::open(clean_dir, shards)`). Never overwrite a live production directory in place before verifying the restored copy.
2. Run `ArchiveManager::restore_shard_to_timestamp(&clean_store, shard_id, target_timestamp_ms)` or `ArchiveManager::restore_shard_to_slot(&clean_store, shard_id, target_slot)`.
   - `ArchiveManager` selects the newest `SnapshotManifest` at or before the target, verifies `byte_len` and IEEE `CRC32` (failing closed with `ArchiveError::Corrupt` on any bit-flip or truncation), installs the MVCC snapshot atomically, replays archived `ArchivedWalEntry` segments strictly up to the cutoff, and flushes an immediate `redb` checkpoint.
3. Audit the restored copy via `OpaqueStateEngine::query` (or a read-only diagnostic node) before exposing traffic:
   - Confirm target actor revisions and snapshots match expected history;
   - Confirm receipts at/before the cutoff exist and post-cutoff receipts are absent;
   - Confirm pending outbox effects and active `ScheduleRecord` timers are intact;
   - Confirm KV versions (`Version`) and TTL logical-clock expiration match the cutoff timestamp.
4. Boot the replacement voter quorum from the verified restored stores and reconcile any external `Unknown` effects surfaced by `durable_diagnostics()`.

## 5. Single-Node Failure vs. Quorum Loss

- **Single voter loss (2/3 or 4/5 alive)**:
  - Consensus elects or retains a leader automatically.
  - Actor turns, timers, outbox claims, and `ClusterKvStore` operations continue committing with linearizable guarantees.
- **Quorum loss (1/3 or 2/5 alive)**:
  - **All writes halt explicitly** (`ClusterDurableHost::admit`, `complete_turn`, `ClusterKvStore::set`/`compare_and_set`/`compare_and_delete` return `Err` once the request deadline elapses).
  - Relega **never** returns a false write confirmation or silently falls back to local un-replicated memory/disk when quorum is absent.
  - Restore at least a majority of persisted voters (`>= 2` of 3, `>= 3` of 5) to resume writes safely without split-brain.
