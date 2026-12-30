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

- **`Replica::step(&mut self, event: Event) -> Vec<Action>`** handles one protocol input synchronously without touching clocks, sockets, files, or Tokio.
- **Multi-slot Paxos consensus:** prepares ballots, collects `Promise` and `Accepted` quorums, buffers dependent network replies until the driver confirms `Persisted(id)`, and halts on persistence errors.
- **Replicated actor state machine (`Machine`):** orders commands per partition, manages per-key input queues, owner epochs, committed snapshots, execution tickets, and ordered outbound intents.
- **Deterministic simulation (`sim::Network`):** controls message delivery, drops, reorders, partitions, crashes, virtual disks, and virtual time in one process. Paired with 64-seed Deterministic Simulation Testing (DST) and an in-Rust exhaustive BFS model checker in [`crates/cluster/tests/dst_chaos.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/dst_chaos.rs).

See [the cluster core ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-core.md) for the protocol/driver boundary.

## 3. Live TCP+mTLS cluster (`relega-cluster-net`)

![Multi-slot Paxos consensus across TCP+mTLS voters and fsync DiskReplicaStore](/relega/diagrams/d2/04-paxos-consensus-disk.svg)

![Live ownership handoff, epoch fencing, and external delivery claims](/relega/diagrams/d2/05-handoff-fencing-delivery.svg)

[`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) drives `relega-cluster` across real OS processes over Tokio:

- **Atomic `fsync` persistence (`DiskReplicaStore`):** stores versioned CRC32 replica state using write-to-temp, `fsync`, and atomic directory rename before returning `Persisted` to the replica. Empty or corrupted disks are rejected rather than rejoining with blank voting promises.
- **Authenticated peer transport (`tls`, `wire`):** length-bounded RPC frames over mutual TLS 1.3 with fail-closed framing limits and handshake validation.
- **Discovery, DNS seeds & placement (`discovery`, `placement`):** peer seeds accept both fixed socket addresses (`SeedEndpoint::Addr`) and dynamic DNS `host:port` records (`SeedEndpoint::HostPort`, e.g. Kubernetes `StatefulSet` headless Service pod FQDNs). `DnsDiscoveryConfig` and `HostResolver` (`TokioHostResolver`) retry unresolved peers during boot, periodically refresh pod IPs in the background, and evict stale peer connections on IP rotation without dropping quorum. SWIM peer membership tracks reachability while SHA-256 Highest Random Weight (HRW) ranks candidate owners deterministically. Only a quorum-committed `Claim` grants execution authority — reachability alone never authorizes a write.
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

## 5. External delivery beyond the cluster

[`ExternalDeliveryWorker`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/delivery.rs) and [`DiskClaimLog`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/src/disk.rs) handle side effects leaving the cluster:

- Every outbound intent carries a stable `DeliveryId(key, seq, effect_index)` that survives ownership handoffs and gateway reconnects.
- Before contacting a remote endpoint, the worker persists a pre-send claim on disk.
- If a deduplicating receiver confirms delivery, the worker records `Ack` and advances the intent head.
- If a non-idempotent receiver loses its response, the claim remains persisted as `Unknown`, blocking dependent sends for that key until explicit operator reconciliation.

## 6. Cluster Telegram bridge (`relega-cluster-telegram`)

[`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md) bridges Telegram webhooks, single-receiver long polling, and outbound Bot API delivery onto `ClusterNode` while keeping Telegram types strictly isolated from `relega-cluster-net` (verified by `cargo relega graph`).

## 7. Formal verification and benchmarks

- **TLA+ / TLC (`specs/tla/`):** [`RelegaConsensus.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaConsensus.tla), [`RelegaOwnershipHandoff.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaOwnershipHandoff.tla), and [`RelegaReconfigCompaction.tla`](https://github.com/bondiano/relega/blob/main/specs/tla/RelegaReconfigCompaction.tla) are model-checked with TLC (0 safety violations across >105M states; run with `cargo relega tla`).
- **Executable verification:** 64-seed DST + exhaustive BFS ([`crates/cluster/tests/dst_chaos.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/dst_chaos.rs)), Wing–Gong Jepsen linearizability, TLA+ trace validation, asymmetric partitions, and wire/disk fuzzing ([`crates/cluster-net/tests/distributed_verification.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/distributed_verification.rs)).
- **Benchmarks:** release-mode actor load, 100k-key scale, isolation, and auto-migration suites run via `cargo relega bench` ([`crates/cluster-net/tests/cluster_bench.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/tests/cluster_bench.rs)).
