---
title: "Distributed Execution and Replicated Clusters"
description: "Relega runs the same typed domain logic in a single process, in a deterministic in-memory simulator, or across a live multi-process TCP+mTLS cluster. A local Registry does not…"
sidebar:
  label: "Distributed Clusters"
---

Relega runs the same typed domain logic in a single process, in a deterministic in-memory simulator, or across a live multi-process TCP+mTLS cluster. A local `Registry` does not replicate actors behind the scenes; distributed execution is an explicit host choice with clear quorum, fencing, and delivery boundaries.

## 1. Addressed domains and pure aggregates

[`relega_core::domain`](https://github.com/bondiano/relega/blob/main/crates/core/src/domain.rs) models state independently of host location:

- **`Address { namespace, id }`** names an entity across process restarts and worker moves.
- **`Aggregate::decide(&state, &command)`** validates a command and returns a past-tense fact or typed business refusal with zero I/O.
- **`Aggregate::evolve(&mut state, &event)`** applies a fact deterministically.
- **Local `Entity`** keeps the latest receipt and at most one pending fact in RAM — identical retries return `Duplicate`, changed payloads return `Conflict`, older IDs return `Stale`, and a second command while a fact awaits acknowledgment returns `Pending` (see [`examples/room`](https://github.com/bondiano/relega/blob/main/examples/room/README.md)).
- **Entity partitions** in [`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) scope receipts by `(namespace, entity_id, command_id)` (comparing destination and payload bytes) and prune retired receipts via `Command::PruneReceipts`.

## 2. Sans-I/O protocol core (`relega-cluster`)

[`relega-cluster`](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) is `#![no_std]` with `alloc` and **zero external dependencies** (enforced by `cargo relega graph`, including in tests).

- **`Replica::step(&mut self, event: Event) -> Vec<Action>`** & **`LogReplica`** handle pipelined Multi-Paxos (`pipeline_window = 32`), unique `ProposalId(Worker, u64)` local-completion tracking, clock-free quorum **`ReadIndex`** (zero WAL writes, zero `fsync`) even with the legacy `leader_lease_ticks` setting, `TransferLeadership`, and non-blocking per-target liveness probes without touching clocks, sockets, files, or Tokio.
- **Replicated actor state machine (`Machine`):** orders commands per partition, enforces `Command::is_batchable()` across `Replica`/`Machine`/`codec`, supports all-or-nothing intra-shard `Command::AtomicBatch`, `ExhaustedPolicy::{Pause, AutoDeadLetter}` (`DeadLetterHead`/`ResetAttempts`/`ReplayDeadLetter`), and consensus-replicated non-idempotent delivery claims (`ClaimIntent`/`ReleaseIntentClaim`/`MarkIntentUnknown`/`ReconcileIntent`).
- **VOPR-grade deterministic simulation (`sim::Network`):** controls directional links, disk write delays, crash-between-snap-and-wal, zero-filled torn WAL tails, ±15% clock drift, and 200-tick VM pauses — verified across **10,000 VOPR seeds** (`54,986` committed slots, `79,149` linearizable reads) and a **6,001-state real-`Replica` BFS** in [`crates/cluster/tests/dst_chaos.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/dst_chaos.rs).

See [the cluster core ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md) for the protocol/driver boundary.

## 3. Live TCP+mTLS cluster (`relega-cluster-net`)

![Multi-slot Paxos consensus across TCP+mTLS voters and fsync DiskReplicaStore](/relega/diagrams/d2/04-paxos-consensus-disk.svg)

![Live ownership handoff, epoch fencing, and external delivery claims](/relega/diagrams/d2/05-handoff-fencing-delivery.svg)

[`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) drives `relega-cluster` across real OS processes over Tokio:

- **Group-commit WAL & atomic `fsync` persistence (`DiskReplicaStore` / `NodeGroupWal`):** coalesces multi-shard writes into a single `F_FULLFSYNC` (macOS) / `fdatasync` (Linux) barrier, atomically replaces `.wal` via `.wal.tmp + fsync + rename + sync_dir`, fails loud on corrupt `.boot`, recovers zero-filled torn WAL tails cleanly, and rejects empty-disk rejoins under reused voter IDs.
- **Authenticated mTLS 1.3 transport, hot cert rotation & binary Wire v3 (`tls`, `wire`):** enforces TLS 1.3 only, validates `NodeId` with a pure-Rust ASN.1 DER X.509 parser (`Subject CN` / `SAN`), rotates leaf certificates and CA bundles live without restart (`ReloadableTlsMaterial`), negotiates `N`/`N-1` wire versions in `Hello`/`JoinAck`, and separates consensus/SWIM frames from bulk `InstallSnapshot` chunks across priority lanes.
- **Active SWIM, leader forwarding, DNS seeds & Kubernetes ops (`discovery`, `placement`, `config`):** drives direct/indirect `SwimPing`/`SwimPingReq`/`SwimAck` probes with `Suspect -> Dead` eviction, randomized O(1) fan-out gossip, incarnation bumps on DNS IP refresh, steady-leader proposal forwarding, `RELEGA_CLUSTER_*`/`RELEGA_TLS_*` env bootstrap, and real `ClusterNode::graceful_drain` (`preStop` owned-actor handoff + leadership transfer).
- **DI test seams (`PeerTransport`, `ClusterFs`):** zero `cfg(test)` hooks — production and single-threaded deterministic `turmoil` crash-FS simulations share the exact same driver code.
- **Voters vs. non-voting workers:** three-voter and five-voter quorums commit consensus slots while non-voting worker nodes execute application handlers outside the consensus loop.
- **Live ownership handoff and epoch fencing:**
  - Planned handoff: `Drain` stops new turns on the old owner while admission continues, then `Activate` transfers ownership to the successor under a higher epoch (or `Abort` cancels if the target rejects the schema version).
  - Unplanned failover: `Recover` fences the previous owner's epoch and invalidates in-flight tickets so late `Finish` proposals return `Rejected(Stale)`.
  - Snapshots and queues migrate via the log; open sockets, Tokio tasks, and in-flight `Future`s remain local to each process.
- **Opt-in auto-migration (`AutoMigrationController`):** disabled by default; when explicitly enabled with tuned thresholds and cooldowns, triggers planned handoffs across workers while respecting anti-ping-pong hysteresis.

## 4. Joint Consensus reconfiguration and log compaction

Defined in [the reconfiguration and compaction ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-reconfig-compaction.md) and verified across `3 -> 3`, `3 -> 5`, and `5 -> 3` topologies:

- **Two-commit Joint Consensus:** membership transitions through `Single(old) -> Joint { old, new } -> Single(new)`. During `Joint`, every decision requires dual majorities in both configurations. Once finalized, evicted voters stop voting immediately. If the old majority is permanently lost, remaining peers never fabricate a replacement quorum.
- **Consensus-log compaction:** `Event::Compact(up_to_slot)` / `ClusterNode::compact_shard` compacts committed consensus slots atomically while preserving active ballot promises, tickets, owner epochs, and receipts.
- **Authenticated chunked `InstallSnapshot`:** lagging or newly joining voters catch up from a peer's compacted snapshot in authenticated chunks. Forged `InstallSnapshot` frames from non-voting workers or evicted voters are rejected.

## 5. Bifrost Materialized Store, `ClusterDurableHost`, Online Split/Merge & Sagas (`relega-cluster-store`)

[`relega-cluster-store`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/README.md) layers an ACID `redb` materialized shard engine over `relega-cluster-net`, eliminating the 16 MiB RAM snapshot ceiling and giving `OmniRuntime`, `relega-agent`, and `GraphRunner` native replicated durability:

- **`RedbShardStore` & streaming MVCC snapshots:** deterministically materializes committed `Command::OpaqueLog` entries into per-shard `redb` B-tree tables and streams >500 MiB / 50,000-key MVCC snapshots in bounded bulk-lane chunks with zero in-memory state cloning.
- **`ClusterDurableHost` & `ClusterWorkerPool`:** full [`DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) parity (Tx1/Tx2 turns, consensus-replicated non-idempotent claims with 0-RTT fast path for `supports_dedup`, resumable fact streams, shared subscriptions, replicated durable schedules, automatic retention pruning, and HRW dirty-key discovery).
- **Metadata Shard 0 & two-phase online split/merge:** manages `ShardId: u32` and `ShardEpoch` routing tables, executes linearizable `OnlineShardManager::{split_shard, merge_shards}` with `SetShardFence` / `ClusterError::ShardMoved`, and coordinates `AutoMigrationController` cluster-wide via `ClusterMigrationCoordinator` with drop-safe `MigrationCancelGuard` cleanup.
- **Cross-shard Durable Sagas:** `DurableSagaCoordinator` and `LedgerAccountClient` implement Two-Phase-Hold (`Reserve -> Confirm / Compensate`) transfers across shards on top of `StepJournal` and `AwakeableRegistry`.

## 6. External delivery beyond the cluster

[`ExternalDeliveryWorker`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/delivery.rs) handles side effects leaving the cluster:

- Every outbound intent carries a stable `DeliveryId(key, seq, effect_index)` that survives ownership handoffs and worker failover.
- For non-idempotent receivers (`supports_dedup() == false`), the worker commits consensus `ClaimIntent` before contacting the remote endpoint (deduplicating receivers take a 0-RTT fast path).
- Explicit `DeliveryOutcome::Rejected` (such as HTTP 429) releases the claim cleanly so retries succeed without wedging into `Unknown`.
- If a non-idempotent receiver loses its response after transmission, the intent moves to consensus `Unknown`, blocking dependent sends even after cross-node failover until explicit authorized `reconcile_unknown`.

## 7. Cluster Telegram bridge (`relega-cluster-telegram`)

[`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) bridges Telegram webhooks, single-receiver long polling, and outbound Bot API delivery onto `ClusterNode` while keeping Telegram types strictly isolated from `relega-cluster-net` (verified by `cargo relega graph`).

## 8. Five-level verification and benchmarks

See [the v0.4.0 accepted ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/v040-bifrost-distributed-production.md) and [verification & SLO report](https://github.com/bondiano/relega/blob/main/docs/plans/v040-verification-report.md):

1. **Level 1 — TLA+ / TLC & NDJSON `TraceSpec`:** `>1.77B` TLC states across 9 exhaustive runs (`0` violations), strict `WF_vars` liveness without `-deadlock`, 5-voter `MaxCrashes = 2` Joint Consensus, and automated Rust-to-TLC trace refinement (`cargo relega tla && cargo relega tla --trace`).
2. **Level 2 — VOPR DST & BFS:** `10,000` VOPR seeds (`54,986` slots, `79,149` verified reads, `1,250` chained `3->5->3->3` 2-of-5 crash seeds) + `6,001`-state real-`Replica` BFS (`crates/cluster/tests/dst_chaos.rs`).
3. **Level 3 — `turmoil` + Crash-FS:** single-threaded deterministic `turmoil` simulations with page-cache/`fsync` barrier `CrashModelingClusterFs` & `redb::StorageBackend` (`turmoil_chaos.rs`, `turmoil_crash_sim.rs`).
4. **Level 4 — Multi-process Jepsen/Vörtex + Linux Kernel Nemesis:** 5 real OS voter processes + directional TCP fault proxy + `SIGKILL`/`SIGSTOP`/`SIGCONT` + live mTLS rotation + Porcupine + Elle DSG cycle checker + 0-duplicate mock receiver (`jepsen_vortex.rs`), plus Linux Docker `tc netem`, `iptables`, and 4 MiB `tmpfs ENOSPC` (`scripts/jepsen-linux.sh`).
5. **Level 5 — Honest Benchmarks & Soak:** live mTLS + `F_FULLFSYNC` + `redb` throughput (`2,825–3,277 ops/s` = `3.8×–4.4×` vs v0.3), `ReadIndex` `p99 = 0.48 ms` (`0` WAL/fsync), `11.8%` multi-voter degradation, 544 MiB snapshot stream at `36.6 MiB/s`, and 10-minute continuous soak (`26` flat FDs, `19.3 MiB` RSS, `11.8 MiB` disk).
