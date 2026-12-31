# Relega v0.3.0 Real-Cluster Baseline Evidence (Phase 0)

Captured on untouched `v0.3.0` (`HEAD 03ab59d`, `rustc 1.100.1`, macOS arm64, `--release` profile) via:

```sh
cargo test --locked --release -p relega-cluster-net --test real_cluster_bench -- --ignored --nocapture
```

## v0.3.0 Baseline Results (3 live TCP+mTLS voters, real `fsync` WAL disks)

| Scenario | Ops | Elapsed | Throughput | p50 | p95 | p99 | Disk / WAL Notes |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| **B1** `steady_1shard` (32 workers -> voter 1) | 320 | 431.57 ms | **741.5 ops/s** | 43.60 ms | 68.56 ms | 68.56 ms | `disk_v1 = 63,133 B` |
| **B2** `steady_8shards` (32 workers -> voter 1, 8 shards) | 640 | 3,389.98 ms | **188.8 ops/s** | 137.57 ms | 373.66 ms | 524.35 ms | Collapses 3.9x vs 1 shard |
| **B3** `multi_voter_3x` (18 workers -> all 3 voters concurrently) | 180 | 3,974.57 ms | **45.3 ops/s** | 167.81 ms | 1,216.17 ms | 1,362.75 ms | Collapses 16.4x vs B1 (dueling proposers) |
| **B4** `pure_reads_100` (`read_chat_quorum` on voter 1) | 100 | 3,568.82 ms | **28.0 ops/s** | 30.00 ms | 62.79 ms | 113.00 ms | `slots_written = 102`, `wal_bytes_delta = 7,532 B` |

## Phase 0 Red Regression Suite Verification (Untouched v0.3.0)

- `crates/cluster/tests/p0_safety_regressions.rs`: **0 passed / 4 failed** (all 4 P0 consensus/WAL bugs reproduced):
  - `batch_must_not_bypass_joint_consensus_reconfiguration` — jumped `Single([1,2,3]) -> Single([2,3,4])` in 1 slot.
  - `batch_must_not_bypass_two_member_liveness_probes_for_recover` — fenced healthy live owner on node 1.
  - `lagging_voter_must_not_complete_new_proposal_on_historical_learn` — voter 3 completed new `Claim` on historical slot 1.
  - `apply_delta_replace_image_must_not_regress_newer_snapshot_or_ballot` — regressed `base_slot` from 2 to 0.
- `crates/cluster-net/tests/p0_net_regressions.rs`: **0 passed / 5 failed** (all 5 P0 disk/mTLS/delivery bugs reproduced):
  - `corrupt_boot_file_must_error_instead_of_resetting_boot_id_to_one` — silently returned `Ok(1)`.
  - `zero_filled_torn_wal_tail_must_recover_cleanly` — failed startup with `Codec(Oversized)`.
  - `parse_node_id_must_ignore_spoofed_marker_in_issuer_dn` — extracted spoofed Issuer CN `999` instead of Subject CN `2`.
  - `rejected_429_delivery_must_not_wedge_chat_into_unknown` — wedged chat with `BlockedByUnknown` on retry after HTTP 429.
  - `cross_node_failover_with_separate_claim_dirs_must_not_duplicate_non_idempotent_send` — node 2 double-sent non-idempotent charge after handoff.

## v0.4.0 SLO Targets (Derived from Baseline)

- **B1 (`steady_1shard`):** `>= 2,225 ops/s` (`>= 3.0x` of 741.5 ops/s).
- **B2 (`steady_8shards`):** `>= 3.0x` scaling vs v0.3.0 (`>= 567 ops/s`; target scaling *above* B1!).
- **B3 (`multi_voter_3x`):** `<= 15%` degradation vs single-voter steady throughput (leader forwarding active).
- **B4 (`pure_reads_100` / `ReadIndex`):** `p99 < 5.0 ms`, `slots_written = 0`, `wal_bytes_delta = 0`.

## Phase 2 Real-Cluster Verification Results (Pipelined Multi-Paxos + Binary Wire v3 + Leader Forwarding + NodeGroupWal + ReadIndex)

Measured on the same machine (`rustc 1.100.1`, macOS arm64, `--release`, live TCP+mTLS 1.3, strict `F_FULLFSYNC` on macOS):

| Scenario | Ops | Elapsed | Throughput | vs v0.3.0 | p50 | p95 | p99 | Disk / WAL / Notes |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| **B1** `steady_1shard` | 320 | 117.90 ms | **2,714.2 ops/s** | **3.66x** | 13.33 ms | 14.70 ms | 14.70 ms | `slots = 11`, `syncs = 12` |
| **B2** `steady_8shards` | 640 | 300.50 ms | **2,129.8 ops/s** | **11.28x** | 13.68 ms | 22.07 ms | 25.01 ms | Shared `NodeGroupWal` coalescing |
| **B3a** `single_voter` (32 workers) | 320 | 125.55 ms | **2,548.7 ops/s** | — | 13.15 ms | 18.76 ms | 18.76 ms | `slots = 11`, `syncs = 12` |
| **B3b** `multi_voter_3x` (32 workers across 3 voters) | 320 | 127.88 ms | **2,502.4 ops/s** | **55.2x** | 13.37 ms | 16.89 ms | 17.04 ms | **1.8% degradation** vs B3a (`<= 15%` SLO passed) |
| **B4** `pure_reads_100` (`ReadIndex`) | 100 | 11.78 ms | **8,487.9 ops/s** | **303x** | 0.06 ms | 0.13 ms | **0.48 ms** | **`slots_written = 0`, `wal_bytes_delta = 0`, `0 fsync`** |
