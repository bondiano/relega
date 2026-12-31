# relega-cluster

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![no_std](https://img.shields.io/badge/no__std-alloc%20%7C%200%20deps-0f766e)](https://github.com/bondiano/relega/blob/main/crates/cluster/Cargo.toml)
[![Formal](https://img.shields.io/badge/TLA%2B-1.77B%2B%20states%20%7C%200%20errors-blueviolet)](https://github.com/bondiano/relega/blob/main/specs/tla/README.md)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Zero-dependency, `#![no_std]` + `alloc` Sans-I/O Paxos consensus, single-owner chat/entity state machine, Joint Consensus reconfiguration, log compaction, and deterministic fault simulator for [Relega](https://github.com/bondiano/relega/blob/main/README.md).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/cluster.png" alt="relega-cluster — three cosmic electrical relay coils arranged in an equilateral quorum triangle linked by synchronized consensus plasma arcs" width="220" />
  <br />
  <sub><em><code>relega-cluster</code> — zero-dependency <code>#![no_std]</code> Sans-I/O Paxos protocol and deterministic fault simulator.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-cluster">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#entity-partitions-and-delivery">Entity partitions &amp; delivery</a> ·
  <a href="#driver">Driver contract</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a>
</p>

## Why relega-cluster?

Consensus bugs almost never reproduce on a developer laptop — they strike during asymmetric partitions, torn disk writes, stale-owner races during failover, and membership changes. Testing a consensus engine welded directly to real sockets and clocks makes those races flaky and slow.

`relega-cluster` decouples protocol correctness from every I/O detail:

- **Pure synchronous Sans-I/O pipelined Multi-Paxos (`LogReplica` / `Replica::step`).** Supports a sliding pipeline window (`pipeline_window = 32`), unique `ProposalId(Worker, u64)` tracking, clock-free quorum `ReadIndex` (zero WAL writes, zero `fsync`) even with the legacy `leader_lease_ticks` setting, `TransferLeadership`, and non-blocking per-target liveness probes with zero Tokio, sockets, files, wall clocks, or external crate dependencies (`core` + `alloc` only, ESP32-clean).
- **Single-owner fencing, `AtomicBatch`, DLQ & consensus delivery claims.** Enforces `Command::is_batchable()` across `Replica`, `Machine`, and `codec`; supports all-or-nothing intra-shard `Command::AtomicBatch`, `ExhaustedPolicy::{Pause, AutoDeadLetter}` (`DeadLetterHead`/`ResetAttempts`/`ReplayDeadLetter`), and consensus-replicated non-idempotent delivery commands (`ClaimIntent`/`ReleaseIntentClaim`/`MarkIntentUnknown`/`ReconcileIntent`).
- **Two-commit Joint Consensus & verified compaction.** Reconfigures voter groups safely (`Single(old) -> Joint { old, new } -> Single(new)` for `3->3`, `3->5`, `5->3`) and compacts logs via `PartitionSnapshot` / `InstallSnapshot` while preserving monotonic voting metadata (`base_slot`, `max(counter)`, `max(promised)`), tickets, epochs, and outboxes.
- **VOPR-grade deterministic simulation + 1.77B-state TLA+ & NDJSON `TraceSpec` refinement.** [`sim::Network`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/sim.rs) simulates directional links, disk delays, crash-between-snap-and-wal, zero-filled torn WAL tails, ±15% clock drift, and 200-tick pauses across 10,000 VOPR seeds and a 6,001-state real-`Replica` BFS — paired with exhaustive TLC verification (`>1.77B` states, `WF_vars` liveness, `cargo relega tla --trace`) in [`specs/tla/`](https://github.com/bondiano/relega/blob/main/specs/tla/README.md).

Use `relega-cluster` for protocol integration, deterministic simulation, and `#![no_std]` replication; for live Tokio TCP+mTLS voters and `fsync` disks, use [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md).

## It provides

- **Sans-I/O replica state machine** ([`src/replica.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/replica.rs), [`src/protocol.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/protocol.rs)) — `Replica::open`, `Replica::step(Event) -> Vec<Action>`, `Durable`, `VoterConfig::{Single, Joint}`, `PartitionSnapshot`, `InstallSnapshot`, and liveness [`probes`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/replica/probes.rs)
- **Chat & entity state machine** ([`src/chat.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/chat.rs)) — Telegram (`ReceiptScope::Bot`) and entity (`ReceiptScope::Entity`) admission receipts, single-owner `Claim`/`Begin`/`Finish`/`Fail`/`Drain`/`Activate`/`Abort`/`Recover`, ordered outbound intents with `Command::Ack`, and deterministic `Command::PruneReceipts`
- **Deterministic network & fault simulator** ([`src/sim.rs`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/sim.rs)) — `Network::new`, `Network::partitioned`, `Network::for_entities`, packet tampering, network splits, disk write failures, node crash/restart with monotonic boot IDs, 64-seed DST, and BFS model checker

## Quick start

```rust
use relega_cluster::sim::Network;

// Start a 3-voter partition with chat queue limit 8 and max 2 attempts per event:
let mut net = Network::new([1, 2, 3], 8, 2);
net.crash(1); // node 1 crashes before seeing the message
// Nodes 2 and 3 persist & decide; after restart(1), node 1 syncs missed entries.
net.run(500);
```

### Deterministic fault-injection controls (`sim::Network`)

| Task | Call |
| --- | --- |
| Start one partition or overlapping trios | `Network::new([1, 2, 3], 8, 2)` or `Network::partitioned([[1, 2, 3], [2, 3, 4]], 8, 2)` (args: queue limit, max attempts) |
| Propose a command through node 2 in partition 0 | `net.propose(0, 2, command)` (partitions zero-indexed in config order) |
| Advance simulation | `step()`, `advance(5)`, or `run(500)` (`false` means timers/events remain) |
| Tamper with in-flight packets | `messages()`, `drop_next`, `duplicate_next`, `delay_next` |
| Sever or restore links | `isolate(1)`, `split(&[1, 2])`, `heal()` (checked at delivery time) |
| Fail writes or crash a machine | `fail_next_write(0, 1)`, `crash(1)`, `restart(1)` (shared new boot number across replicas on that node) |
| Inspect state & effects | `take_observations()`, `disk(0, 1)`, `replica(0, 1)` |

A virtual packet and a disk write each take one tick (earlier enqueuing breaks ties). Writing and write completion are separate steps; crashing wipes timers, in-flight writes, and RAM while already-sent packets may still arrive after restart.

## Architecture

Each voter executes `Replica::step` synchronously, persisting promises/accepts before replying to peers; `Finish` commits state, cursor, and outbound intents atomically in one log slot.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/04-paxos-consensus-disk.svg" alt="Multi-slot Paxos consensus with persist-before-reply and catch-up sync" width="560" />
  <br />
  <sub><em>Multi-slot Paxos consensus, persist-before-reply, and lag catch-up (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/04-paxos-consensus-disk.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/tla/consensus-protocol-graph.svg">TLC-verified Paxos protocol graph</a>).</em></sub>
</p>

```text
Event (Propose | Received | Persisted | StorageFailed | Timeout | Sync | Compact)
└── Replica::step(event) -> Vec<Action>    [#![no_std], zero deps, synchronous]
    ├── Persist(Durable)   -> atomic write BEFORE replying (halt on StorageFailed)
    ├── Send(peer, packet) -> Prepare / Promise / Accept / Accepted / Learn / Snapshot
    ├── Schedule(ticks)    -> retry & liveness-probe timers (boot-scoped)
    └── Applied(outcome)   -> Chat/Entity machine (Admit, Claim, Finish, Ack, Reconfigure)
```

<a id="entity-partitions-and-delivery"></a>

## Entity partitions and delivery

Use `Network::for_entities([1, 2, 3], 8, 2)`, `Durable::for_entities`, or `Machine::for_entities` for domain-entity partitions. The partition's receipt scope persists across restarts; all voters must share the same scope, membership, and limits.

| Partition | Address | Duplicate identity |
| --- | --- | --- |
| Telegram (default) | `ChatKey { bot, chat, scope }` | `(bot, update_id)` across every chat in the partition |
| Entity | `ChatKey::entity(namespace, id)` (`scope = ""`) | `(namespace, id, command_id)` |

- Allocate one `namespace` per tenant and entity kind; `Command::enqueue(key, command_id, payload)` preserves both integers exactly. Replaying the same ID and bytes returns the original sequence even after processing; changing bytes or destination under a bot-scoped receipt returns `ConflictingUpdate`.
- Route retries to the same partition. For independent producers submitting to one entity without pre-coordinating IDs, use multi-producer [`MessageEnvelope`](https://github.com/bondiano/relega/blob/main/crates/core/src/messaging.rs) ([envelope reference](https://bondiano.github.io/relega/docs/messaging/#envelope)).
- `Finish` commits snapshot, cursor, and ordered intents together. Publishers address the head pending intent by `(key, seq, index)` and propose `Command::Ack { key, owner, seq, index }` after confirmed delivery; only `Outcome::Acknowledged` pops the head (late, duplicate, or out-of-order acks leave the queue untouched). If delivery is uncertain, reconcile before retrying — fencing a former owner cannot undo an already-sent external call. Live disk pre-send claims (`DiskClaimLog`), `Unknown` blocking, and reconciliation live in [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md).

<a id="driver"></a>

## Driver contract

A driver feeds events sequentially into [`Replica::step(Event) -> Vec<Action>`](https://github.com/bondiano/relega/blob/main/crates/cluster/src/protocol.rs) and executes actions in order after validating cluster, partition, configuration version, and sender identity (timer and write IDs are scoped to partition + process boot):

| Action | Driver responsibility |
| --- | --- |
| `Send` | Deliver packet to recipient as `Received` (including self-sends); loss, delay, and duplication are safe |
| `Persist` | Atomically write `Durable`; return `Persisted(id)` on success or `StorageFailed(id)` on failure/uncertainty; throttle intake while a write is in flight |
| `Schedule` | Deliver `Timeout(id)` after the given tick count (late timers from finished rounds are safe) |
| `Applied` | Update local state; match `local: true` to answer your own proposal (`Admitted(seq)`, `Duplicate(seq)`, or rejection — rejections may occupy a log slot) |
| `Retry` | Command did not enter consensus (busy proposer or insufficient recovery evidence); re-check state before retrying |
| `Halted` | Stop the replica; restart via `Replica::open` with persisted image and new `boot` (**initializing an empty disk under a reused identity is forbidden**) |

`Sync` pulls peer decisions; if a majority voted without broadcasting `Learn`, the driver proposes `Command::Barrier` (the replica finishes the discovered slot first). On suspected owner failure, two distinct members must time out probing the exact process boot before `Recover` commits a new owner epoch and fences stale `Finish` attempts.

## Features & boundaries

- **Features:** none (`#![no_std]` + `alloc`).
- **Dependencies (`cargo relega graph`):** **zero dependencies** in every section (normal and dev). The simulator runs entirely in RAM; live multi-process TCP+mTLS, `fsync` disks, SWIM/HRW placement, auto-migration, and external delivery live in [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md), and Telegram ingress lives in [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md).

## Verification

```sh
cargo test --locked -p relega-cluster
cargo relega test cluster
cargo relega tla
```

Key suites: [driver persist-before-reply & halt](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/driver.rs) · [network fault matrix](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/network.rs) · [100-node topology & splits](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/topology.rs) · [Joint Consensus `3->3`/`3->5`/`5->3` & compaction](https://github.com/bondiano/relega/blob/main/crates/cluster/tests/reconfig_and_compaction.rs) · [distributed DSL chats](https://github.com/bondiano/relega/blob/main/tests/distributed_chats/main.rs).

## Related crates & docs

- [Cluster Guide](https://bondiano.github.io/relega/docs/cluster/) · [Architecture (Cluster)](https://bondiano.github.io/relega/docs/architecture/#cluster) · [Formal TLA+ Specs](https://github.com/bondiano/relega/blob/main/specs/tla/README.md) · [Reconfig & Compaction ADR](https://github.com/bondiano/relega/blob/main/docs/decisions/accepted/architecture/cluster-reconfig-compaction.md)
- Live runtime & bridge: [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md) · [`relega-cluster-telegram`](https://github.com/bondiano/relega/blob/main/crates/cluster-telegram/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
