# Relega v0.4.0 Five-Level Distributed Verification & SLO Sign-Off Report (Phase 6)

Captured on `rustc 1.100.1` (`aarch64-apple-darwin` host + Linux `rust:1.100.1-bookworm` Docker container for kernel `tc netem` / `iptables` / `tmpfs ENOSPC`, `--release` profile for all benchmarks, VOPR DST, Jepsen Linux, and soak runs).

## Phase 6 SLO Acceptance Gate Summary

| Metric / Verification Gate | Required Gate | Measured v0.4.0 Result | Verdict |
| :--- | :--- | :--- | :---: |
| Steady-state 3-voter commit throughput vs v0.3 baseline (`741.5 ops/s`) | `>= 3.0×` (`>= 2,225 ops/s`) | **`2,825.0 ops/s` (`3.81×`)** in S1 (`3v_1shard_wal`), **`2,696.1 ops/s` (`3.64×`)** with `redb`, **`3,276.8 ops/s` (`4.42×`)** in S2 single-voter control | **PASS** |
| `ReadIndex` latency on loopback | `p99 < 5.0 ms`, `0` WAL writes, `0` `fsync` | **`p99 = 0.48 ms`** (`p50 = 0.13 ms`, `p99.9 = 0.59 ms`, `6,036.8 ops/s`), **`0` slots, `0` WAL writes, `0` `fsync`** | **PASS** |
| Opt-in `LeaderLease` latency on loopback | `0` WAL writes, `0` `fsync` | **`p99 = 0.05 ms`** (`p50 = 0.02 ms`, **`44,360.2 ops/s`**), **`0` WAL writes, `0` `fsync`** | **PASS** |
| Multi-voter concurrent write degradation (3 voters vs 1 voter) | `<= 15%` | **`11.8%`** (`3,276.8 -> 2,889.9 ops/s`, leader forwarding active; `63.8×` faster than v0.3 `45.3 ops/s`) | **PASS** |
| Level 1 — TLA+ safety, `WF_vars` liveness & NDJSON `TraceSpec` | `0` violations | **1,772,147,177 states** across 9 exhaustive TLC runs + PR fast suite (`2m 07s`) + both NDJSON `TraceSpec` refinements: **`0` violations** (caught & fixed a real pipelined `ReadIndex` linearizability bug in `crates/cluster/src/replica.rs`) | **PASS** |
| Level 2 — VOPR DST (`256` PR / `10,000` nightly seeds) + BFS | `0` failures, `0` unbounded queues | **`10,000` seeds** (`54,986` committed slots, `79,149` verified reads, `29,740` local applies, `1,250` chained `3->5->3->3` 2-of-5 crash seeds) + `6,001`-state BFS (`9,294` decisions): **`0` failures** in `2.08 s` | **PASS** |
| Level 3 — `turmoil` + `ClusterFs` + `redb::StorageBackend` | `0` failures on macOS & Linux | **3/3 deterministic single-threaded suites** (`turmoil_chaos` 4 seeds + delivery/migration/DNS churn + `turmoil_crash_sim` Bifrost `redb` split & power-cut): **`0` failures** in `0.65 s` | **PASS** |
| Level 4 — Multi-process Jepsen/Vörtex (macOS + Linux Docker `tc netem`/`tmpfs ENOSPC`) | `0` Porcupine, Elle, or non-idempotent duplicate violations | **5 real OS processes** (`SIGKILL`, `SIGSTOP`/`SIGCONT`, TCP fault proxy, mTLS hot rotation, Linux `tc netem` + `iptables` + 4 MiB `tmpfs ENOSPC`): **`0` Porcupine violations, `0` Elle DSG cycles, `0` non-idempotent duplicates** | **PASS** |
| Level 5 — 10-minute real-cluster soak (`RELEGA_SOAK_SECS=600`) | `0` unbounded RSS, FD, or disk growth | **`601.57 s` / `22,009` ops** under rotating partitions + compaction + pruning: **FDs flat `26 -> 26`**, **RSS `22.4 -> 25.6 -> 19.3 MiB`**, **disk `10.86 -> 11.77 MiB`** | **PASS** |

---

## Level 1 — TLA+ / TLC Exhaustive Verification & NDJSON `TraceSpec` Refinement

Verified via pinned `tla2tools-v1.8.0.jar` (`SHA-256: 660e7b331afbf57249801377f8352d12d953c838bf94e1dedd6b4c42bc6766c8`) managed automatically by `cargo relega tla` / `cargo relega tla --trace` / `cargo relega tla --deep`.

| Spec / Config | Scope | States Generated | Distinct States | Wall Time | Result |
| :--- | :--- | ---: | ---: | ---: | :---: |
| `RelegaConsensusTrace.cfg` | Real Rust NDJSON trace refinement (`--trace`) | 41 | 27 | 0s | **PASS** |
| `RelegaOwnershipTrace.cfg` | Real Rust NDJSON trace refinement (`--trace`) | 25 | 24 | 0s | **PASS** |
| `RelegaOwnershipHandoff.cfg` | Consensus delivery claims, `Rejected`, `Unknown`, `Exhausted`, `DeadLetterHead`, `ResetAttempts` | 423,495 | 89,143 | 0s | **PASS** |
| `RelegaConsensusLiveness.cfg` | Strict deadlock-freedom (no `-deadlock`) + `WF_vars` temporal liveness | 1,746,220 | 125,549 | 8s | **PASS** |
| `RelegaConsensus.cfg` | Pipelined `window=2`, `SendSteadyAccept`, `ReadIndexLinearizable`, `NoFalseLocalCompletion` | 11,575,614 | 1,349,664 | 18s | **PASS** |
| `RelegaConsensusMultiSlot.cfg` | Multi-slot contention (`MaxSlot=3, MaxBallot=2`) | 20,782,062 | 2,256,540 | 30s | **PASS** |
| `RelegaReconfigCompaction.cfg` | `3 -> 3` Joint Consensus + `Ops` in Joint + monotonic `diskPromised` + compaction | 13,918,709 | 2,209,117 | 1m 22s | **PASS** |
| `RelegaReconfigCompaction3to5Fast.cfg` | PR fast `3 -> 5` (`MaxSlot=3, MaxCrashes=2`) | 175,149 | 22,833 | 1s | **PASS** |
| `RelegaReconfigCompaction5to3Fast.cfg` | PR fast `5 -> 3` (`MaxSlot=3, MaxCrashes=2`) | 1,395 | 318 | 0s | **PASS** |
| `RelegaReconfigCompaction3to5.cfg` | Deep exhaustive `3 -> 5` (`MaxSlot=3, MaxBallot=2, MaxCrashes=2, Ops={op1,op2}`) | 1,295,888,304 | 163,247,429 | 2h 47m | **PASS** |
| `RelegaReconfigCompaction5to3.cfg` | Deep exhaustive `5 -> 3` (`MaxSlot=3, MaxBallot=2, MaxCrashes=2, Ops={op1,op2}`) | 427,785,707 | 51,444,853 | 1h 14m | **PASS** |

- **Real defect caught by TLC during Level 1:** `RelegaConsensus.tla` (`ReadIndexLinearizable`) caught a stale-read window in `crates/cluster/src/replica.rs` where `handle_read_index` anchored `at_slot = self.last_slot()` instead of `self.last_slot().max(self.last_steady_slot)` under pipelining (`window > 1`). Fixed in `replica.rs` and verified across all 1.77B states and 10,000 VOPR seeds.

---

## Level 2 — VOPR-Grade Protocol-Aware DST (`crates/cluster/tests/dst_chaos.rs`)

Executed in `--release` with `RELEGA_DST_SEEDS=10000` (full nightly budget) + ESP32 `--release` cross-builds (`riscv32imc-unknown-none-elf`, `riscv32imac-unknown-none-elf`):

- **10,000-seed VOPR Chaos Campaign:** `seeds=10000, committed_slots=54986, verified_reads=79149, verified_local_applies=29740` in **`2.08 s`** (`0` failures; exercises asymmetric directional links, 1–40 tick disk write delays, crash-between-snap-and-wal, zero-filled torn WAL tails, ±15% clock drift, 50–200 tick VM pauses, `ReadIndex` + `LeaderLease`, `ClaimIntent`/`ReleaseIntentClaim`/`MarkIntentUnknown`/`ReconcileIntent`, `DeadLetterHead`/`ResetAttempts`/`ReplayDeadLetter`, `AtomicBatch`, `PruneReceipts`, `Compact`, and post-heal convergence).
- **Chained Joint Consensus Reconfig (`3 -> 5 -> 3 -> 3`):** `1,250` seeds with 2-of-5 simultaneous crashes, `InstallSnapshot` catch-up, and fresh disk replacement — **PASS**.
- **Upgraded Small-Model BFS (`RealClusterWorld`):** `visited=6001, decisions=9294, deliveries_during_pending=927, timers=2078, restarts=413` — **PASS** (0 Agreement or Single-Owner violations).
- **Deterministic Seed Shrinker:** verified binary-search step & fault-mask minimization — **PASS**.
- **ESP32 `#![no_std]` + `alloc` (`0` deps):** `riscv32imc-unknown-none-elf` and `riscv32imac-unknown-none-elf` `--release` builds — **PASS**.

---

## Level 3 — Deterministic `turmoil` + Page-Cache Crash-FS (`ClusterFs` & `redb::StorageBackend`)

Single-threaded deterministic simulations with zero `cfg(test)` hooks (injected via `PeerTransport`, `ClusterFs`, `DiskWriterPool::inline`, and `redb::StorageBackend`):

- `crates/cluster-net/tests/turmoil_chaos.rs` (**2/2 PASS in `0.23 s`**):
  - `turmoil_3_voter_mtls_swim_partitions_and_crash_fs_power_cut`: 4 seeds exercising live mTLS 1.3, one-way & full partitions, SWIM `Suspect -> Dead -> Alive` refutation, log compaction + chunked `InstallSnapshot`, `sim.crash` + `CrashModelingClusterFs::power_cut` (dropping/tearing/zero-filling unflushed page-cache tails), and monotonic `boot_id` recovery with `require_existing_disk = true`.
  - `turmoil_delivery_worker_automigration_and_dns_ip_churn`: `ExternalDeliveryWorker` HTTP 429 retry + `0` duplicate non-idempotent deliveries, `AutoMigrationController` live handoff to capability-matched worker, and `HostResolver` DNS IP churn (`node3a -> node3b`) with stale-connection eviction & reconnect.
- `crates/cluster-store/tests/turmoil_crash_sim.rs` (**1/1 PASS in `0.42 s`**):
  - `turmoil_bifrost_redb_durable_host_split_and_power_cut_recovery`: unified `UnifiedCrashFs` backing BOTH Paxos WAL (`ClusterFs`) and per-shard ACID `redb` (`redb::StorageBackend`), running live `ClusterDurableHost` turns + two-phase linearizable online shard split (`Shard 1 -> Shard 1 + Shard 2`) + `sim.crash` + unified WAL/`redb` `power_cut` + zero-corruption reopen & replay convergence.

---

## Level 4 — Multi-Process Jepsen / Vörtex (`crates/cluster-store/tests/jepsen_vortex.rs` & `scripts/jepsen-linux.sh`)

Spawns **5 real OS voter processes** + **2 client processes** + built-in directional **TCP Fault Proxy** + independent loopback **Mock HTTP Receiver**, verified on BOTH macOS arm64 AND Linux Docker (`rust:1.100.1-bookworm`, `--cap-add=NET_ADMIN`, `--tmpfs /tmp/relega-enospc:size=4m`):

- **macOS Host Run (`cargo test -p relega-cluster-store --test jepsen_vortex`):**
  - `porcupine_events=94 (0.30 ms)`, `elle_txns=16 / elle_edges=15 (0.68 ms)`, `proxy_frames=4441 / faults=327`, `non_idempotent_applied=2/2 (0 duplicates, 429=1, drop=1)`, exact double-entry balance conservation (`30,000`), live `SIGKILL` + `require_existing_disk = true` reboot, `SIGSTOP`/`SIGCONT` VM freeze, and live mTLS PEM hot certificate rotation — **4/4 PASS (`7.01 s`)**.
- **Linux Docker Kernel Nemesis Run (`./scripts/jepsen-linux.sh`):**
  - **4 MiB `tmpfs` Kernel `ENOSPC`:** `JEPSEN ENOSPC PASSED: tmpfs disk-full -> Halted safety -> free space -> clean reopen & 12-entry catch-up` (**PASS in `0.26 s`**).
  - **`tc qdisc netem` (`delay 8ms 4ms loss 1% reorder 5% 50%`) + `iptables` + 5-OS-Process Chaos:** `porcupine_events=64 (0.01 ms)`, `elle_txns=16 / elle_edges=15 (0.03 ms)`, `proxy_frames=4666 / faults=181`, `non_idempotent_applied=2/2 (0 duplicates, 429=1, drop=1)` (**PASS in `11.77 s`**).
  - **Porcupine & Elle Negative Controls:** stale read and G2-item write-skew cycle both rejected — **PASS**.

---

## Level 5 — Honest Production Benchmarks & 10-Minute Soak (`crates/cluster-store/tests/cluster_store_bench.rs`)

All measurements executed in `--release` over live TCP + mTLS 1.3 with strict `F_FULLFSYNC` and ACID `redb`.

### Scenario 1 — Steady-State Throughput & Tail Latency (3 & 5 Voters × 1 / 16 / 64 / 256 Shards)

| Config | Voters | Shards | `redb` | Ops | Throughput | p50 | p95 | p99 | p99.9 |
| :--- | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `3v_1shard_wal` | 3 | 1 | no | 640 | **2,825.0 ops/s** (`3.81×` v0.3) | 13.88 ms | 15.12 ms | 16.70 ms | 16.73 ms |
| `3v_1shard_redb` | 3 | 1 | yes | 640 | **2,696.1 ops/s** (`3.64×` v0.3) | 12.74 ms | 15.11 ms | 17.31 ms | 17.36 ms |
| `3v_16shards_redb` | 3 | 16 | yes | 640 | 575.4 ops/s | 52.24 ms | 93.95 ms | 112.69 ms | 122.91 ms |
| `3v_64shards_redb` | 3 | 64 | yes | 640 | **1,163.4 ops/s** | 26.63 ms | 45.27 ms | 52.43 ms | 52.85 ms |
| `3v_256shards_wal` | 3 | 256 | no | 768 | **1,238.4 ops/s** | 25.74 ms | 39.02 ms | 46.54 ms | 51.16 ms |
| `5v_1shard_redb` | 5 | 1 | yes | 640 | **1,720.6 ops/s** | 18.86 ms | 23.07 ms | 23.22 ms | 23.32 ms |
| `5v_16shards_redb` | 5 | 16 | yes | 640 | 440.1 ops/s | 70.50 ms | 111.86 ms | 137.72 ms | 150.32 ms |
| `5v_64shards_wal` | 5 | 64 | no | 640 | 888.6 ops/s | 35.03 ms | 48.69 ms | 64.20 ms | 65.20 ms |
| `5v_256shards_wal` | 5 | 256 | no | 768 | 578.2 ops/s | 55.07 ms | 67.23 ms | 70.74 ms | 70.92 ms |

### Scenario 2 — Multi-Voter Write Contention (32 Workers, `redb` + mTLS 1.3 + `F_FULLFSYNC`)

| Mode | Ops | Throughput | p50 | p95 | p99 | p99.9 | Degradation |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `single_voter` (leader) | 480 | **3,276.8 ops/s** | 9.36 ms | 13.00 ms | 13.04 ms | 13.08 ms | baseline |
| `multi_voter_3x` (all 3 voters) | 480 | **2,889.9 ops/s** (`63.8×` v0.3) | 10.65 ms | 16.43 ms | 16.68 ms | 16.74 ms | **11.8%** (`<= 15%` PASS) |

### Scenario 3 — Read-Heavy 90/10 (`ReadIndex` vs `LeaderLease` vs v0.3 `Barrier`)

| Mode | Ops | Throughput | p50 | p95 | p99 | p99.9 | Slots | WAL Writes | `fsync`s |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `ReadIndex` pure reads | 200 | **6,036.8 ops/s** | 0.13 ms | 0.39 ms | **0.48 ms** | 0.59 ms | **0** | **0** | **0** |
| `ReadIndex` 90/10 mixed | 500 | 750.1 ops/s | 0.19 ms | 11.41 ms | 13.25 ms | 17.63 ms | writes only | writes only | writes only |
| `LeaderLease` pure reads | 200 | **44,360.2 ops/s** | 0.02 ms | 0.03 ms | **0.05 ms** | 0.06 ms | **0** | **0** | **0** |
| `Barrier` (v0.3 legacy) | 100 | 85.5 ops/s | 12.50 ms | 14.28 ms | 15.28 ms | 16.82 ms | 100 | 200 | 100 |

### Scenario 4 — Compaction & 50,000-Key (`544.00 MiB` `redb`) Streaming `InstallSnapshot` Latency Impact

- Seeded **50,000 keys** (`544.00 MiB` materialized `redb` database) in `3.63 s`.
- Streamed full **544.00 MiB** MVCC snapshot in `256 KiB` bulk-lane chunks to fresh Node 4 while compacting shard 0 (`compacted_slot = 108`) and serving **938 live writes + 938 live `ReadIndex` reads**:
  - Snapshot transfer time: **`14.85 s` (`36.6 MiB/s`)**.
  - Client write latency: baseline `p50/p95/p99 = 11.87 / 13.72 / 14.37 ms` -> during 544 MiB snapshot `13.24 / 17.40 / 21.43 ms`.
  - Client `ReadIndex` latency: baseline `p50/p95/p99 = 0.55 / 4.09 / 4.60 ms` -> during 544 MiB snapshot `0.46 / 4.90 / 5.40 ms`.

### Scenario 5 — 10-Minute Continuous Soak (`RELEGA_SOAK_SECS=600`, Rotating Partitions + Compaction + Pruning)

| Elapsed | Window Ops | Cumulative Errs | p50 | p99 | RSS | Open FDs | Total Disk (3 voters) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 30s | 1,724 | 0 | 68.26 ms | 107.20 ms | 22,384 KiB | 26 | 10.86 MiB |
| 121s | 1,095 | 0 | 103.06 ms | 205.11 ms | 24,256 KiB | 26 | 10.92 MiB |
| 211s | 990 | 3 | 114.31 ms | 352.19 ms | 24,704 KiB | 26 | 12.28 MiB |
| 303s | 737 | 3 | 130.34 ms | 473.57 ms | 25,152 KiB | 26 | 11.59 MiB |
| 424s | 1,282 | 3 | 81.76 ms | 195.71 ms | 25,456 KiB | 26 | 12.57 MiB |
| 516s | 1,042 | 3 | 111.46 ms | 357.80 ms | 25,568 KiB | 26 | 12.08 MiB |
| 601s | 641 | 3 | 135.87 ms | 829.84 ms | **19,296 KiB** | **26** | **11.77 MiB** |

Total completed operations: **`22,009`** across `601.57 s`, **0 FD leaks (`26` constant)**, **0 RSS leaks (`19.3 MiB` final)**, **0 unbounded disk growth (`11.77 MiB` final)**.
