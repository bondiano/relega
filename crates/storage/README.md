# relega-storage

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![Drivers](https://img.shields.io/badge/DB%20drivers-0%20(portable)-0f766e)](https://github.com/bondiano/relega/blob/main/crates/storage/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Portable storage contracts, versioned sessions, atomic CAS `SharedStore`, deduplication & replay logs, persistent schedules, two-transaction `DurableHost`, event-sourced compaction, and deterministic in-memory backends for [Relega](https://github.com/bondiano/relega/blob/main/README.md).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/storage.png" alt="relega-storage — cosmic electrical relay mounted atop a stacked three-tier crystalline vault cylinder wrapped in interlocking lock rings" width="220" />
  <br />
  <sub><em><code>relega-storage</code> — portable key-value contracts, versioned sessions, durable turns, and event-sourced replay.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-storage">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#module-map">Module map</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-storage?

Binding sessions, flows, schedules, and outboxes directly to SQLite, PostgreSQL, or Redis SQL makes tests require Docker, hides CAS race conditions behind raw overwrites, and couples business logic to database client types.

`relega-storage` defines one clean persistence layer shared across every backend and subsystem:

- **One `KeyValueStore` contract, verified by a shared conformance suite.** [`conformance::verify_kv_backend`](https://github.com/bondiano/relega/blob/main/crates/storage/src/conformance.rs) enforces identical CAS (`Absent`, `Version`, `Exact`), boundary TTL expiry, and prefix scan semantics across `MemoryStore`, SQLite, PostgreSQL, and Redis/Valkey — strictly separating CAS conflicts (`Ok(CasOutcome::Conflict)`) from backend I/O errors (`Err(StorageError::Backend)`).
- **Versioned sessions & `OwnerEpoch` fencing.** [`VersionedSessionStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs) encodes explicit schema versions via `SessionCodec`, rejects stale writers via `OwnerEpoch`, and preserves corrupt payloads under configurable `Quarantine` policies.
- **Two-transaction durable turns & `Unknown` outbox gating.** [`DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) separates `Tx1` intake + receipt reservation from `Tx2` atomic snapshot, cursor, outbox intent, fact stream, and schedule commits — fencing external side effects and gating lost responses until explicit operator reconciliation.
- **Zero database drivers, HTTP stacks, or Tokio dependencies.** Deterministic `MemoryStore`, `MemoryDurableHost`, `ManualClock`, and `FaultyStore` let every crash, lease expiry, and compaction test run offline in milliseconds.

Depend on `relega-storage` to code against portable traits and in-memory test backends; plug in [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md), or [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md) at the application edge.

## It provides

- **Key-Value & deterministic clocks** — [`KeyValueStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs), [`DynKeyValueStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs), [`MemoryStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs), [`NamespacedStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs), [`FaultyStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs) + `FaultSchedule`, [`Clock`](https://github.com/bondiano/relega/blob/main/crates/storage/src/clock.rs) (`SystemClock`, `ManualClock`, `DynClock`), `validate_table_name`, and [`conformance`](https://github.com/bondiano/relega/blob/main/crates/storage/src/conformance.rs) (`verify_kv_backend`, `verify_kv_backend_realtime`)
- **Versioned sessions & shared counters** — [`VersionedSessionStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs), [`SessionCodec`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs), [`OwnerEpoch`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs), `PersistPolicy` / `ReadFailurePolicy` / `CorruptDataPolicy`, and cache-free [`SharedStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs) (`StoreKey::{Chat, User, Global, Custom}`)
- **Deduplication, failure logs & replay** — [`ReservationStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/dedup.rs) (lease takeover fencing, `FailClosed` / `FailOpenBestEffort`), [`FailureLog`](https://github.com/bondiano/relega/blob/main/crates/storage/src/dedup.rs), operator-only [`ManualReplayer`](https://github.com/bondiano/relega/blob/main/crates/storage/src/dedup.rs) (`DryRunReport` / `ReplayReport`), and [`OperationLedger`](https://github.com/bondiano/relega/blob/main/crates/storage/src/dedup.rs)
- **Schedules & pure workflows** — [`KvScheduleStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/schedule.rs), [`ScheduleSpec`](https://github.com/bondiano/relega/blob/main/crates/storage/src/schedule.rs), `Recurrence::{OneShot, Every}`, `LatePolicy`, `MissedRunPolicy::{Skip, CoalesceOne, CatchUpBounded, ShiftFromCompletion}`, and replay-safe [`WorkflowMachine`](https://github.com/bondiano/relega/blob/main/crates/storage/src/workflow.rs)
- **Durable host, entity executors & event sourcing** — 37-method [`DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) + `DynDurableHost` + `MemoryDurableHost` + `DurableDiagnostics`, [`EntityExecutor`](https://github.com/bondiano/relega/blob/main/crates/storage/src/executor.rs), and [`EventSourcedReplayEngine`](https://github.com/bondiano/relega/blob/main/crates/storage/src/event_sourcing.rs) with IEEE CRC32 (`crc32_ieee`) two-phase verified checkpoint compaction (`Staging -> Active -> Prune`)

## Quick start

```toml
[dependencies]
relega-storage = { path = "../relega/crates/storage" }
```

```rust
use relega_storage::{
    clock::ManualClock,
    kv::MemoryStore,
    session::{SharedStore, StoreKey},
};

let clock = ManualClock::new(1_700_000_000_000);
let kv = MemoryStore::with_clock(clock);
let shared = SharedStore::new(kv);

// Atomic compare-and-set update on a shared per-chat counter:
let next = shared
    .update::<u64>(&StoreKey::Chat(42), None, |current| current + 1)
    .await?;
assert_eq!(next, 1);
```

## Architecture

`relega-storage` spans both direct key-value scopes (sessions, `SharedStore`, schedules, flows) and two-transaction durable hosts with outbox delivery, resumable fact streams, and verified checkpoint compaction.

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/14-storage-ownership-compaction.svg" alt="Storage scopes for VersionedSessionStore, SharedStore CAS, DurableHost Tx1/Tx2, and two-phase CRC32 checkpoint compaction" width="540" />
  <br />
  <sub><em>Storage scopes, atomic CAS ownership, and two-phase verified compaction (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/14-storage-ownership-compaction.d2">D2 source</a> · see also <a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/03-durable-turn-outbox-streams.svg">durable turns, outbox &amp; fact streams</a>).</em></sub>
</p>

```text
Application / Flow / Scheduler / Runtime
├── KeyValueStore (get, CAS, CAD, scan, TTL)
│   ├── VersionedSessionStore (SessionCodec + OwnerEpoch fencing)
│   ├── SharedStore (Chat / User / Global / Custom atomic CAS)
│   ├── ReservationStore + FailureLog + OperationLedger + KvScheduleStore
│   └── Backends: MemoryStore | SqliteStore | PostgresKvStore | RedisKvStore
└── DurableHost (Tx1 admit -> Tx2 complete_turn -> outbox -> fact streams -> checkpoints -> prune_retention)
    └── Backends: MemoryDurableHost | SqliteDurableHost | PostgresDurableHost | RedisDurableHost | ClusterDurableHost (`relega-cluster-store`)
```

## Module map

| Module | Primary types | Responsibility |
| --- | --- | --- |
| [`clock`](https://github.com/bondiano/relega/blob/main/crates/storage/src/clock.rs) | `Clock`, `SystemClock`, `ManualClock`, `DynClock` | Injectable millisecond timestamps for deterministic TTL & deadline tests |
| [`kv`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs) | `KeyValueStore`, `MemoryStore`, `FaultyStore`, `CasExpected` | Portable KV contract, versioned CAS, namespacing, and fault injection |
| [`conformance`](https://github.com/bondiano/relega/blob/main/crates/storage/src/conformance.rs) | `verify_kv_backend`, `verify_kv_backend_realtime` | Shared backend conformance harness (`ScanOrder::{Ordered, Unordered}`) |
| [`session`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs) | `VersionedSessionStore`, `SessionCodec`, `SharedStore`, `OwnerEpoch` | Versioned per-actor persistence and cache-free shared CAS counters |
| [`dedup`](https://github.com/bondiano/relega/blob/main/crates/storage/src/dedup.rs) | `ReservationStore`, `FailureLog`, `ManualReplayer`, `OperationLedger` | Lease-fenced dedup, dead-letter capture, dry-run/manual replay |
| [`schedule`](https://github.com/bondiano/relega/blob/main/crates/storage/src/schedule.rs) | `KvScheduleStore`, `ScheduleSpec`, `MissedRunPolicy` | Deterministic one-shot/recurring schedules and occurrence IDs |
| [`workflow`](https://github.com/bondiano/relega/blob/main/crates/storage/src/workflow.rs) | `WorkflowMachine`, `WorkflowState<D>` | Pure serializable multi-step workflow/compensation state |
| [`durable`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) | `DurableHost`, `MemoryDurableHost`, `DurableDiagnostics` | Tx1/Tx2 durable turns, fenced outbox, streams, subscriptions, schedules |
| [`event_sourcing`](https://github.com/bondiano/relega/blob/main/crates/storage/src/event_sourcing.rs) | `EventSourcedReplayEngine`, `VerifiedCheckpoint`, `crc32_ieee` | Stream replay and two-phase CRC32 checkpoint promotion & pruning |
| [`executor`](https://github.com/bondiano/relega/blob/main/crates/storage/src/executor.rs) | `EntityExecutor<A>`, `DynEntityExecutor<A>` | Uniform aggregate submission trait across local, durable, and cluster hosts |

## Features & boundaries

- **Features:** none (`std`).
- **Dependencies (`cargo relega graph`, `Build::Storage`):** depends solely on `relega-core`, `serde`, `serde_json`, and `thiserror` — zero database drivers, HTTP clients, Tokio, or Telegram crates.

## Verification

```sh
cargo test --locked -p relega-storage
```

Key suites: [storage contracts, sessions, dedup & schedules](https://github.com/bondiano/relega/blob/main/crates/storage/tests/storage.rs) · [event-sourced replay & compaction](https://github.com/bondiano/relega/blob/main/crates/storage/tests/event_sourcing.rs).

## Related crates & docs

- [Storage & Persistence Guide](https://bondiano.github.io/relega/docs/storage/) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/)
- Concrete backends: [`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md) · [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md) · [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
