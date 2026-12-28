# `relega-storage`

Portable storage contracts and deterministic in-memory backends for Relega (`S1`–`S4`, `S7`–`S8`, `MSG2`, `MSG3`, `MSG5`).

## What It Provides

- **Key-Value Contract (`S1`):** [`KeyValueStore`](src/kv.rs), [`ManualClock`](src/clock.rs), [`SystemClock`](src/clock.rs), [`MemoryStore`](src/kv.rs), [`NamespacedStore`](src/kv.rs), [`DynKeyValueStore`](src/kv.rs), fault-injection wrappers, and the [`conformance::verify_kv_backend`](src/conformance.rs) suite.
- **Versioned Sessions & Shared Store (`S2`):** [`VersionedSessionStore`](src/session.rs), [`SessionCodec`](src/session.rs), [`OwnerEpoch`](src/session.rs) fencing, and cache-free [`SharedStore`](src/session.rs) (`StoreKey::{Chat, User, Global, Custom}`).
- **Deduplication & Manual Replay (`S3`):** [`ReservationStore`](src/dedup.rs), [`FailureLog`](src/dedup.rs), [`ManualReplayer`](src/dedup.rs), and [`OperationLedger`](src/dedup.rs).
- **Schedules & Workflows (`S4`/`MSG5`):** [`KvScheduleStore`](src/schedule.rs), [`ScheduleSpec`](src/schedule.rs), missed-run policies, and [`WorkflowMachine`](src/workflow.rs).
- **Durable Host & Event Sourcing (`S7`/`S8`):** [`DurableHost`](src/durable.rs), [`MemoryDurableHost`](src/durable.rs), [`EventSourcedReplayEngine`](src/event_sourcing.rs), and two-phase checkpoint compaction helpers.

Zero database drivers, HTTP stacks, or Tokio dependencies enter this crate. Concrete backends (`relega-sqlite`, `relega-postgres`, `relega-redis`) live in separate crates.

## Verification

```sh
cargo test --locked -p relega-storage
```
