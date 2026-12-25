# A pure aggregate with separate execution hosts

**Status — accepted for the portable aggregate, local entity and simulated worker.** [Decision index](../../README.md) · [Room](../../../../examples/room/README.md) · [Domain roadmap](../../../roadmap/domains.md)

## Problem

A room must reject an empty group, prevent overflow and count a visit the same way on a microcontroller and on a server. A browser socket is a temporary route back to a user. A worker can lose ownership. Neither identifies the counter. Embedding the queue, transport or receipt database in the arithmetic would couple the smallest device to every server requirement.

## Decision

An [address](../../../../crates/core/src/domain.rs) combines a namespace and a key. An envelope adds a command ID and typed payload. The application owns the meaning of its keys. An aggregate's `decide` produces one fact or a typed rejection. Its `evolve` applies a fact. Both operations are pure by contract. Rust's type system alone cannot enforce that rule.

The host owns serialization, admission, deduplication and pending publications. In the [local entity](../../../../examples/room/tests/portable.rs) one increasing command stream needs only the latest receipt and one pending fact per address. In the [simulated partition](../../../../examples/room/tests/replication.rs) a worker runs the aggregate and commits a snapshot and intents using its turn ticket. Voters apply that result without invoking the application.

A [scene](static-bot.md) can call the same aggregate directly. The browser's `/visit` does so once per line. It gets the same validation without adopting the device's receipt policy.

## Design influences

The [Rivet room](https://alchemy.run/rivet/tutorial/part-1/) gives the example a stable identity. [Effect Cluster entities](https://alchemy.run/cluster/entities/) motivate serial work per key. [Alchemy Domain](https://alchemy.run/domain/command/) separates decisions and recorded outcomes. [Watermill's forwarder](https://watermill.io/advanced/forwarder/) illustrates why sending an event belongs outside the state change. These are design references. The aggregate needs no service, broker or framework dependency.

## Alternatives considered

**Store the counter in the connection.** A reload creates a new connection and loses the choice of room.

**Put the cluster log inside every aggregate.** This forces serialization and growing history on a sensor that only needs the latest count and one unconfirmed publication.

**Deduplicate only successful changes.** A retry after the rules or state change could turn a previous refusal into an acceptance. The local host caches the latest refusal as well.

## Consequences

The [device entry points](../../../../examples/room/examples/device.rs) accept text or sensor input. The counter can use fixed-size values. A pending publication applies backpressure to the next command. A stale acknowledgment cannot retire a different fact.

The local entity loses its receipt on reset. An older command becomes stale as soon as a newer receipt replaces it. The simulated partition retains admission sequences and ordered intents, without a general cached reply API. Multiple independent producers, restart recovery and externally confirmed delivery need the [proposed durable turn](../../proposed/architecture/durable-turns.md) and [messaging work](../../../roadmap/messaging.md).
