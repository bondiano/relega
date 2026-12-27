# Domain Commands, Room State, and Delivery

[Roadmap](../roadmap.md) · [Actor and WebSocket example](agents.md) · [Room library](../../examples/room/src/lib.rs) · [Replication](cluster.md) · [Board builds](esp32.md)

Send `/visit` twice in one web conversation and once in a new one. The first counter reaches 2 and the second reaches 1. Each visit is an explicit command. Opening a socket or reconnecting leaves the count unchanged. This gives us a small state transition to exercise on a host, in a replica simulation, and eventually on a physical board.

<a id="dm1"></a>

## DM1. Address a room independently of its owner

**Implemented in the core.** The [Rivet room tutorial](https://alchemy.run/rivet/tutorial/part-1/) illustrates a counter per named room. Relega uses [`Address<K>`](../../crates/core/src/domain.rs) with a `u64` namespace and an application key. The address stays the same when a socket closes or ownership moves. An `Envelope<K, T>` carries that address, an `i64` command ID and the typed input.

[Effect Cluster](https://alchemy.run/cluster/) illustrates serial handling by an entity identified by key. In Relega, [R1](runtime.md#r1) gives each active key one bounded mailbox within a registry. A caller on an embedded target can drive an entity directly and supply its own scheduling. Neither path requires a network control plane.

**Acceptance.** Use the same ID in two namespaces, then use two IDs in one namespace. Each address has a separate counter. Retrying a command against the wrong address must leave the original state unchanged. Never use a worker ID, socket handle or queue address as the room's identity.

**Multi-producer identity (`MSG1`).** Implemented in [`crates/core/src/messaging.rs`](../../crates/core/src/messaging.rs) and verified in [`crates/core/tests/messaging.rs`](../../crates/core/tests/messaging.rs): two producers both submit command `1` to the same room with independent receipts across retries, while `ProducerCounter` rejects counter exhaustion instead of recycling IDs.

<a id="dm2"></a>

## DM2. Decide a command and apply its fact

**Implemented locally · requires [DM1](#dm1).** The [Alchemy Domain example](https://alchemy.run/domain/) separates a request from the fact it produces. In Relega, an `Aggregate` implements `decide` to return a fact or a typed rejection. Its `evolve` method applies a fact to state. The [room](../../examples/room/src/lib.rs) can make that decision without a Telegram update, a browser or Tokio.

The [portable test](../../examples/room/tests/portable.rs) submits `Visit(3)` with ID 42. A fresh room emits `Visited { total: 3 }`. A zero-sized group yields `Refusal::EmptyGroup`, and overflow yields `Refusal::Full`. A rejection leaves the count unchanged and emits no fact.

A local `Entity<K, A>` keeps one pending fact and the last command receipt. New IDs must increase within the entity. An identical retry of the latest command returns `Duplicate` or repeats a cached rejection. Changing the payload under the same ID yields `Conflict`. An older ID yields `Stale`. While a fact is pending, a new command returns `Pending` immediately. Retry it after `acknowledge` succeeds for the exact address and command ID. Losing the entity loses its in-memory receipt.

A [scene](dialogs.md#d1) answers a different question. It decides how the current dialog should respond to input. In the [web example](agents.md#a2), the name form and the counter share a conversation. A visit must leave the pending name confirmation intact. The browser path calls the aggregate directly for each `/visit`. To test command-ID deduplication, use the [device input](../../examples/room/examples/device.rs) or the replicated path.

Calling `evolve` does not keep a history. [S8](storage.md#s8) verifies that rebuilding the room from committed facts matches loading a verified CRC32 checkpoint and applying only later facts without resending greetings or effects.

<a id="dm3"></a>

## DM3. Replicate commands and acknowledge pending effects

**Simulated · requires [DM1](#dm1) and [DM2](#dm2).** The [cluster machine](../../crates/cluster/src/chat.rs) accepts serialized commands. The worker runs domain code. Replicas apply the recorded result without running the application or sending a message during replay.

| Step | Check |
| --- | --- |
| Select the partition | Use `Network::for_entities` in simulation, `Machine::for_entities` for direct application or `Durable::for_entities` when bootstrapping each voter. All replicas must agree on receipt scope |
| Enqueue | `ChatKey::entity(namespace, id)` maps numeric addresses to the existing pair. `Command::enqueue` supplies the command ID and bytes. Two rooms can both start at ID 1. A matching retry returns the original sequence. Conflicting bytes for that receipt are rejected |
| Commit | `Finish` records the snapshot, completed sequence and ordered intents together. Recover either the pending input or the whole result |
| Acknowledge | Only the current owner can remove the first pending intent with `Command::Ack` for its sequence and index. After handoff, an old owner or an out-of-order acknowledgment cannot discard pending work |

The [replication test](../../examples/room/tests/replication.rs) applies visits of 3 and 2, moves the room between workers and restarts a simulated voter. The final count is 5 on each replica. Run `cargo relega test agents` for the room and adapters, then `cargo relega test cluster` for the underlying protocol.

Within a partition, the default constructors preserve Telegram's bot-wide `(bot, update_id)` receipt scope. In entity mode the scope is `(namespace, entity_id, command_id)`. The stored receipt identifies the admission sequence; it survives intent acknowledgment until explicitly pruned and does not cache application replies. Replica log compaction (`Event::Compact` / `PartitionSnapshot` / `InstallSnapshot`), deterministic completed-receipt pruning (`Command::PruneReceipts`, preserving every unfinished inbox entry), and snapshot entry caps (`MAX_SNAPSHOT_ENTRIES`) are implemented and verified in [S8.5](storage.md#s8) ([`reconfig_and_compaction.rs`](../../crates/cluster/tests/reconfig_and_compaction.rs) and [`cluster-net/tests/reconfig_and_compaction.rs`](../../crates/cluster-net/tests/reconfig_and_compaction.rs)). Tune explicit pruning and memory budgets before deploying a voter to a constrained host. The bounded local receipt in [DM2](#dm2) has a shorter lifetime.

<a id="dm4"></a>

## DM4. Deliver beyond the simulator

**Implemented · requires [DM3](#dm3), [S6](storage.md#s6) and [R5](runtime.md#r5).** Real-disk pre-send claims (`DiskClaimLog`), permanent `DeliveryId(key, seq, index)` preservation across handoffs, deduplicating-receiver retry vs non-idempotent `Unknown` + authorized `reconcile_unknown`, two non-voting gateways over three live TCP+mTLS voters, and the `MSG3` `EffectivelyOnce` projection boundary live in [`crates/cluster-net/src/delivery.rs`](../../crates/cluster-net/src/delivery.rs) and [`dm4_external_delivery.rs`](../../crates/cluster-net/tests/dm4_external_delivery.rs).

1. With real disks, crash after committing an intent and before sending. A fresh worker must find the same intent ID and payload. Interrupt acknowledgment and check the queue again after restart.
2. Use a test receiver that records the stable delivery ID `(key, seq, index)`. An ownership change leaves this ID intact. Drop the response after acceptance, move ownership and retry only where the receiver can deduplicate. For an ambiguous non-idempotent send, record `Unknown` and reconcile before any manual resend.
3. Run two gateways against [three independent processes](cluster.md#disk). Reconnect through the second gateway and replay the same command ID. Check one committed visit, a stable sequence, and the reply observed by the receiving application. Record the scope of any delivery guarantee separately from the commit guarantee.
4. For [subscriptions](messaging.md#msg3), stop one consumer after its local commit and before acknowledgment. A repeat with the same fact ID must leave its projection unchanged. Another consumer retains its own cursor. Show where [`EffectivelyOnce`](../messaging.md#delivery) ends if the receiver calls a non-idempotent external API.
