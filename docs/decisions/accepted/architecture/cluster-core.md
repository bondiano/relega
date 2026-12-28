# Sans-I/O Boundary in the Distributed Chats Protocol

**Status — accepted and implemented in the protocol core and simulator.** [All decisions](../../README.md) · [Networked mode proposal](../../proposed/architecture/distributed-chats.md)

## Problem

During chat migration, a stale reply from the previous owner, a dropped packet, and a crash mid-write produce different outcomes. Reproducing failures in tests requires control over delivery order, write acknowledgments, and time. A test scheduler easily drifts from the production protocol if the algorithm is written twice.

## Decision

[`relega-cluster`](../../../../crates/cluster/README.md) uses `core` and `alloc` with no external dependencies. A single [`Replica::step(Event) -> Vec<Action>`](../../../../crates/cluster/src/replica.rs) call mutates replica state synchronously and emits actions in execution order. The replica receives operation results as separate events. Network connections, timers, instance IDs, and persistence belong to the [driver](../../../../crates/cluster/README.md#driver).

Commands are applied by [`Machine`](../../../../crates/cluster/src/chat.rs). Consensus state, the log, and the owner epoch are separated from application code. Actions that depend on durability wait for a `Persisted` confirmation. Conversation transition results are handed to the protocol as data; Tokio tasks and pending futures remain local.

The implemented driver is [`sim::Network`](../../../../crates/cluster/src/sim.rs) with virtual disks and ticks. [Network tests](../../../../crates/cluster/tests/network.rs) control delays, packet drops, and restarts. The [end-to-end scenario](../../../../tests/distributed_chats/main.rs) verifies conversation state migration.

## Alternatives considered

**Embed I/O directly in the replica.** Reduces the number of event types, but real sockets, timers, and the filesystem dictate transition order, making it hard to reproduce a drop strictly between two actions.

**Maintain a separate simplified model for tests.** Useful for exploring the protocol, but passing tests on the model do not prove the behavior of the executable algorithm.

**Migrate a live actor task.** Stacks, borrows, and open connections are bound to a process. Ownership handoff transfers session data and the queue instead.

## Consequences

Event-ordering bugs reproduce without wall-clock waits. The driver is responsible for truthful persistence acknowledgments and executing emitted actions. Simulation does not prove physical disk durability or real-network resilience. [Local polling](polling.md) acknowledges admission into memory; quorum admission and multi-process operation remain in the [proposal](../../proposed/architecture/distributed-chats.md#admission).

The [peer framing design](../../proposed/architecture/distributed-chats.md#wire) belongs to a driver. [Entity-partition acknowledgment](../../../cluster.md#1-addressed-domains-and-pure-aggregates) tests ordering and ownership without contacting an external recipient.
