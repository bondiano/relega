# `relega-storage`

Portable storage contracts and deterministic in-memory backends for Relega. See the [storage guide](../../docs/storage.md) and [messaging guide](../../docs/messaging.md) for deployment profiles and durability semantics.

## What It Provides

- **Key-Value Contract:** [`KeyValueStore`](src/kv.rs), [`ManualClock`](src/clock.rs), [`SystemClock`](src/clock.rs), [`MemoryStore`](src/kv.rs), [`NamespacedStore`](src/kv.rs), [`DynKeyValueStore`](src/kv.rs), fault-injection wrappers ([`FaultyStore`](src/kv.rs)), and the [`conformance::verify_kv_backend`](src/conformance.rs) suite.
- **Versioned Sessions & Shared Store:** [`VersionedSessionStore`](src/session.rs), [`SessionCodec`](src/session.rs), [`OwnerEpoch`](src/session.rs) fencing, configurable persistence/read/corruption policies, and cache-free [`SharedStore`](src/session.rs) (`StoreKey::{Chat, User, Global, Custom}`).
- **Deduplication & Manual Replay:** [`ReservationStore`](src/dedup.rs) with lease takeover fencing and fail-closed/fail-open outage modes, [`FailureLog`](src/dedup.rs), operator-only [`ManualReplayer`](src/dedup.rs), and [`OperationLedger`](src/dedup.rs).
- **Schedules & Workflows:** [`KvScheduleStore`](src/schedule.rs), [`ScheduleSpec`](src/schedule.rs), late and missed-run policies, deterministic occurrence advancement, and pure replay-safe [`WorkflowMachine`](src/workflow.rs) snapshots.
- **Durable Host & Event Sourcing:** [`DurableHost`](src/durable.rs) (two-transaction durable turns, fenced outbox delivery, resumable stream subscriptions, atomic schedule admission), [`MemoryDurableHost`](src/durable.rs), [`EventSourcedReplayEngine`](src/event_sourcing.rs), and two-phase verified checkpoint compaction helpers.

## Dependency Boundary

Zero database drivers, HTTP stacks, or Tokio dependencies enter this crate. Concrete backends live in separate crates ([`relega-sqlite`](../sqlite/README.md), [`relega-postgres`](../postgres/README.md), [`relega-redis`](../redis/README.md)) and run against the shared conformance suite.

## Verification

```sh
cargo test --locked -p relega-storage
```
