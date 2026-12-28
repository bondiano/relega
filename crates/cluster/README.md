# relega-cluster

Relega's replicated protocol and network simulator for chat and domain actors. One process can host replicas for multiple partitions. Each partition begins with a configured voter group (`VoterConfig::Single`) and supports two-commit Joint Consensus reconfiguration (`Single(old) -> Joint { old, new } -> Single(new)` for `3->3`, `3->5`, `5->3`) as well as separate consensus-log compaction with `PartitionSnapshot` / `InstallSnapshot`. Each chat has one owner authorized to finish a turn, and any voting member of a partition can propose commands.

[`Replica::step`](src/replica.rs) runs synchronously. The crate depends only on `core` and `alloc`. Simulation requires no Tokio, sockets, files, or wall-clock waiting. See the [execution boundaries](../../docs/architecture.md#cluster) and the [distributed chats protocol](../../docs/decisions/proposed/architecture/distributed-chats.md).

## Running

From the repository root, run `cargo relega test cluster`. This executes the network protocol tests and a [real-DSL conversation](../../tests/distributed_chats/main.rs) with the facade's default features disabled. To test the protocol crate alone, `cargo test --locked -p relega-cluster` is enough.

In the [example](src/lib.rs), node 1 crashes before receiving a message. Nodes 2 and 3 persist the message, and after restarting, node 1 requests the missed entries. To reproduce another failure mode, reorder events through [`sim::Network`](src/sim.rs).

| Task | Call |
| --- | --- |
| Start one partition or several overlapping trios | `Network::new([1, 2, 3], 8, 2)` or `Network::partitioned([[1, 2, 3], [2, 3, 4]], 8, 2)`. The last two arguments set the chat queue limit and max attempts per event |
| Propose a command through node 2 in partition 0 | `net.propose(0, 2, command)`. Partitions are zero-indexed in configuration order |
| Process one event, advance 5 ticks, or run up to 500 events | `step()`, `advance(5)`, `run(500)`. Returning `false` from `run` means events remain—for example, an isolated proposer's timer keeps firing |
| Tamper with in-flight packets | `messages()`, `drop_next`, `duplicate_next`, `delay_next`. The predicate receives the partition, sender, recipient, and message |
| Sever or restore links | `isolate(1)`, `split(&[1, 2])`, `heal()`. Connectivity is checked at delivery time |
| Abort a write or crash an entire machine | `fail_next_write(0, 1)`, `crash(1)`, `restart(1)`. All replicas on a node share one new boot number |
| Inspect results | `take_observations()` returns application actions in emission order. `disk(0, 1)` shows the last persisted state; `replica(0, 1)` shows the live process if present |

A virtual packet and a disk write each take one tick. On equal timestamps, earlier enqueuing wins. Writing and write completion notifications occur as separate steps. A crash wipes timers, in-flight writes, and process memory. Packets already sent may still arrive after restart.

## Entity partitions and delivery

Use `Network::for_entities([1, 2, 3], 8, 2)` for the simulator, `Durable::for_entities` to bootstrap each voter in a partition, or `Machine::for_entities` for direct ordered replay. The partition's receipt scope survives a restart. All voters must use the same scope, membership and limits.

| Partition | Address | Duplicate identity |
| --- | --- | --- |
| Telegram (default) | `ChatKey { bot, chat, scope }` | `(bot, update_id)` across every chat in the partition |
| Entity | `ChatKey::entity(namespace, id)` (`scope = ""`) | `(namespace, id, command_id)` |

Allocate a namespace per tenant and entity kind. The two integer fields are preserved exactly. `Command::enqueue(key, command_id, payload)` builds an admission command. Repeating the same ID and bytes returns the original sequence, even after processing. Changed bytes or a changed destination under a bot-scoped receipt produce `ConflictingUpdate`. An admission receipt is separate from the result of a turn.

Route retries to the same partition. The simulator has no cross-partition lookup or producer field. If two devices both use command 1 for the same entity, the second submission is a duplicate or conflict. Coordinate IDs across devices before calling `enqueue`, or use the multi-producer [`MessageEnvelope`](../core/src/messaging.rs) ([envelope reference](../../docs/messaging.md#envelope)) for independent producers.

`Finish` commits the snapshot, cursor and ordered intents together. To integrate your own publisher, read the first pending intent and use `(key, seq, index)` as its stable delivery ID. After confirmed delivery, the current owner proposes `Command::Ack { key, owner, seq, index }`. Only `Outcome::Acknowledged` removes the head. Late, duplicate and out-of-order acknowledgments leave the queue untouched. On a failed publish leave the intent pending. When a send might have succeeded, reconcile the external outcome or use an idempotent recipient before retrying. Fencing a former owner's acknowledgment cannot undo a send. The simulator itself does not implement a sender or persistent send claims; live pre-send claims (`DiskClaimLog`), `Unknown` blocking, and reconciliation live in [`relega-cluster-net`](../cluster-net/src/delivery.rs).

[Network tests](tests/network.rs) and [reconfiguration/compaction tests](tests/reconfig_and_compaction.rs) exercise lost admission responses, independent ID sequences, replay, acknowledgment across ownership transfer, consensus-log compaction (`Event::Compact` / `PartitionSnapshot` / `InstallSnapshot`), and deterministic completed-receipt pruning (`Command::PruneReceipts`). The protocol is `no_std + alloc`; a firmware integration supplies its own I/O driver and explicit pruning/storage budgets.

<a id="driver"></a>

## Driver contract

A single call to [`Replica::step(Event) -> Vec<Action>`](src/protocol.rs) targets one local replica. The driver feeds inputs sequentially and executes returned actions in order. It validates the cluster, partition, configuration version, and sender identity. Timer and write IDs are scoped to a partition and process boot.

| Action | Driver responsibility |
| --- | --- |
| `Send` | Deliver the packet to the recipient as `Received`, including self-sends. Loss, delay, and duplication are allowed |
| `Persist` | Atomically write the `Durable` image. Return `Persisted(id)` on success, or `StorageFailed(id)` on failure or uncertain outcome. Throttle incoming traffic while a write is in flight |
| `Schedule` | Deliver `Timeout(id)` after the specified number of ticks. Late timers from finished rounds are safe |
| `Applied` | Update local state. To answer your own command, wait for `local: true` and inspect `outcome`. `Admitted(seq)` confirms new admission and `Duplicate(seq)` confirms an already-committed duplicate. A rejection may also occupy a log slot |
| `Retry` | The command did not enter consensus. Either the proposer is busy or recovery lacks sufficient evidence. Re-check state before retrying |
| `Halted` | Stop the replica. On restart, call `Replica::open` with the persisted image and a new `boot`. Initializing an empty disk under an old identity is forbidden |

`Sync` fetches decisions already known to peers. If a majority voted but nobody announced the outcome, the driver proposes `Command::Barrier`. The replica finishes the discovered command first, then proceeds with the barrier. The driver controls how often these checks run, so tests can freeze time at any point.

When an owner failure is suspected, the driver proposes `Recover`. The [replica](src/replica/probes.rs) probes the exact process boot. Two distinct members must report a timeout on the same attempt. The owner epoch changes only when the command applies in the log. The [chat state machine](src/chat.rs) rejects a stale result from the previous owner.

## What is verified

- [Driver events](tests/driver.rs) verify persist-before-reply, stale acknowledgments, and halting on disk errors.
- [Network simulation](tests/network.rs) verifies all nine combinations of initial and replacement replica pairs, competing assignments, liveness probing, and failure reproducibility.
- [Topology](tests/topology.rs) covers 100 nodes, correlated machine crashes across multiple partitions, and divergent majorities on opposite sides of a network split.
- [Registration scenarios](../../tests/distributed_chats/main.rs) verify DSL transitions, input during handoff, attempt exhaustion, and both race orderings between `Finish` and `Recover`. Crashing at every step of `Finish` verifies input durability and output integrity.

- [Reconfiguration and compaction](tests/reconfig_and_compaction.rs) verify Joint Consensus (`3->3`, `3->5`, `5->3`), `PartitionSnapshot` log compaction preserving voting metadata (`counter`, `promised`, `accepted`), tickets, epochs, and outboxes, and authenticated `InstallSnapshot` catch-up.

## Scope boundaries

The simulator keeps virtual disks and logs in memory and runs without Tokio, sockets, or clocks. Live multi-process TCP+mTLS execution, `fsync` disk persistence, SWIM/HRW placement, chunked `InstallSnapshot`, opt-in auto-migration, and external delivery live in [`relega-cluster-net`](../cluster-net/src/lib.rs); Telegram webhook/polling cluster ingress lives in [`relega-cluster-telegram`](../cluster-telegram/README.md). See the [cluster guide](../../docs/cluster.md) and the [Joint Consensus & compaction ADR](../../docs/decisions/accepted/architecture/cluster-reconfig-compaction.md).
