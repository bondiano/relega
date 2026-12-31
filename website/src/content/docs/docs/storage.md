---
title: "Storage, Persistence, and Scheduling"
description: "Relega separates portable storage contracts (relega-storage) from concrete drivers (relega-sqlite, relega-postgres, relega-redis, relega-device, and relega-cluster-net)…"
sidebar:
  label: "Storage, Sessions & Schedules"
---

Relega separates **portable storage contracts** ([`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md)) from **concrete drivers** ([`relega-sqlite`](https://github.com/bondiano/relega/blob/main/crates/sqlite/README.md), [`relega-postgres`](https://github.com/bondiano/relega/blob/main/crates/postgres/README.md), [`relega-redis`](https://github.com/bondiano/relega/blob/main/crates/redis/README.md), [`relega-device`](https://github.com/bondiano/relega/blob/main/crates/device/README.md), and [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md)). Application code depends on traits and contracts; database drivers stay out of minimal and portable builds.

## 1. Data ownership and lifetimes

![Storage ownership scopes, DurableHost two-transaction commits, and two-phase CRC32 compaction](/relega/diagrams/d2/14-storage-ownership-compaction.svg)

Before choosing a backend, decide who owns mutations for each piece of state. In a multi-user chat (see [`examples/group`](https://github.com/bondiano/relega/blob/main/examples/group/README.md)), a single user's personal counter, the group's shared counter, and a bot-wide global counter have different owners and cannot live in one session snapshot.

| Data | Mutation owner | Lifetime |
| --- | --- | --- |
| Auth grant, request locale, route metadata | Single turn (`TurnScope` / `Grant<T>`) | Until the handler returns |
| Local entity receipt and pending fact | Single `Entity` owner | One latest command outcome and at most one pending fact; lost on RAM reset |
| WebSocket connection and outbound writer | Channel adapter | Until disconnect; a reconnect attaches a new writer to the same actor key |
| Personal form step or per-user counter | Key owner (`Registry` / `VersionedSessionStore`) | Until eviction; if persisted, until TTL or explicit deletion |
| Chat counter, cross-chat profile, global flag | `SharedStore` with atomic CAS | Per key policy |
| Multi-step flow or live-message dialog | `relega-flow` (`FlowInstance` with wire step, schema versions, history) | Until completion, cancellation, or logical TTL expiry |
| Business domain records (bookings, orders, payments) | Application domain tables keyed by business operation ID | Permanent per domain rules; closing a dialog never erases them |

<a id="backends"></a>

## 2. Choosing a storage profile

| Profile | Crate | Recovery boundary | Notes |
| --- | --- | --- | --- |
| **Memory** | `relega-storage` (`MemoryStore`, `MemoryDurableHost`) | Live process RAM only; process exit drops queues and receipts | Deterministic clock (`ManualClock`) and fault injection for fast unit and integration tests |
| **SQLite (single host)** | `relega-sqlite` (`SqliteStore`, `SqliteDurableHost`) | One POSIX host, local file with WAL and verified `PRAGMA synchronous = FULL` | Supports key-value storage, versioned sessions, schedules, two-transaction durable turns, outbox `Unknown`, fact streams, and event sourcing. Verified across real OS child-process `abort()` crash suites |
| **PostgreSQL (multi-worker)** | `relega-postgres` (`PostgresKvStore`, `PostgresDurableHost`) | Multiple workers sharing PostgreSQL 17 with transactional CAS and `OwnerEpoch` fencing | Full parity for KV, sessions, schedules, flows, two-transaction durable turns, outbox, streams, and event sourcing. Verified in CI via `cargo relega test backends` |
| **Redis / Valkey (KV + DurableHost)** | `relega-redis` (`RedisKvStore`, `RedisDurableHost`) | Shared Redis 7.4+ / Valkey 8+ store with native `PX` TTL, atomic Lua 5.1 CAS, and full `DurableHost` parity | Verified separately against live Redis 7.4 and Valkey 8 in CI (`cargo relega test backends`) across KV, sessions, shared counters, two-transaction durable turns, outbox `Unknown`, subscriptions, CRC32 compaction, schedules, and `relega-flow` recovery |
| **Device flash** | `relega-device` (`FlashStore`) | Single `#![no_std]` device, alternating two-slot CRC32 records with write budgets | Host-verified with simulated power cuts and cross-built for ESP32-C3/C6/Xtensa; physical board power-cut runs remain separate (see [ESP32 guide](/relega/docs/esp32/)) |
| **Replicated cluster (`ClusterDurableHost`)** | `relega-cluster-store` (`RedbShardStore`, `ClusterDurableHost`) + `relega-cluster-net` | Three- or five-voter pipelined Multi-Paxos shards with `F_FULLFSYNC`/`fdatasync` WAL + ACID `redb` MVCC materialization | Full `DurableHost` parity (`OmniRuntime`, `relega-agent`, `GraphRunner`), clock-free `ReadIndex`, >500 MiB streaming MVCC snapshots, online shard split/merge, and cross-shard Durable Sagas (see [Cluster guide](/relega/docs/cluster/)) |

Passing key-value tests alone does not provide durable turn admission. Choose `SqliteDurableHost`, `PostgresDurableHost`, `RedisDurableHost` (backed by Redis/Valkey AOF persistence), or `ClusterNode` whenever an acknowledged input must survive a crash mid-turn.

## 3. Key-value contract and conformance

[`KeyValueStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs) defines the baseline storage operations checked across all backends by [`verify_kv_backend`](https://github.com/bondiano/relega/blob/main/crates/storage/src/conformance.rs):

- **`get` / `set` / `delete`:** `get` distinguishes missing keys from backend errors; `set` overwrites and may set or clear an explicit TTL; `delete` is idempotent. A key expiring at the exact timestamp boundary is absent from reads, scans, and CAS.
- **`compare_and_set(key, expected, next, ttl)`:** atomically creates when absent/expired, replaces an expected value, or rejects a stale value without extending TTL. Version conflicts are distinct from transport/disk errors so callers never spin in retry loops on storage outages.
- **`scan(prefix, cursor, limit)` / `scan_all`:** paginates live keys using opaque cursors, safely escaping literal wildcard characters (`_`, `%`, `*`, `?`) and Unicode prefixes.
- **Isolation:** [`NamespacedStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/kv.rs) scopes keys by tenant or bot ID so two bots sharing user IDs never collide.

## 4. Versioned sessions and shared stores

[`VersionedSessionStore`](https://github.com/bondiano/relega/blob/main/crates/storage/src/session.rs) wraps any `KeyValueStore` with schema evolution and ownership fencing:

- **Schema versioning (`SessionCodec`):** unwrapped legacy records decode as `v0`; wrapped records carry `{"v": N, "d": ...}`. Failed migrations and unknown future versions return `SessionError::Codec` and **preserve the stored raw bytes intact** so rolling back never destroys data.
- **Write policies:** `PersistOnChange` writes only on `Change::Set` (or retrying a prior dirty save); `PersistAlways` also refreshes TTL on no-op turns. Eviction never reports an unsaved dirty value as committed.
- **Read failure policies:** `FailUpdate` aborts the turn without overwriting state; `ReadOnly` and `UseDefault` are explicit opt-ins. Decode corruption is distinct from transient storage outages.
- **Owner fencing (`OwnerEpoch`):** validates write authority alongside data revision. If owner A pauses, owner B claims a newer epoch, and A resumes before or after B writes, A's stale write is rejected even if the data revision matches.
- **Shared counters (`SharedStore`):** provides cache-free atomic `update` loops keyed by `StoreKey::{Chat, User, Global, Custom}`. Keep update closures pure — they retry on CAS conflict and must never perform external I/O.

## 5. Deduplication, failure log, and manual replay

[`crates/storage/src/dedup.rs`](https://github.com/bondiano/relega/blob/main/crates/storage/src/dedup.rs) handles at-most-once turn admission and operator recovery:

- **`ReservationStore`:** acquires an atomic lease per scoped identity (`(bot_id, update_id)`, `(namespace, entity_id, command_id)`, or `(producer, conversation, command_id)`), rejects payload changes under an existing ID, renews leases during long turns, fences stale owners if a lease is taken over, and starts completed-ticket TTL at completion rather than intake.
- **`OperationLedger`:** keys domain mutations by a stable business operation ID so replaying a turn that crashed after committing to the domain database does not create duplicate bookings or charges.
- **`FailureLog` & `ManualReplayer`:** records timed-out or failed turns (such as unfinished turns handed off during graceful shutdown) with TTL, cause, timestamp, and attempt count. `ManualReplayer::replay_all` runs strictly outside user command routes, checks authorization before each replay (blocking actions whose role was revoked), deletes succeeded entries, and retains still-failing or corrupt entries with incremented attempt counts.

## 6. Two-transaction durable turns and outbox

[`DurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs) — implemented by [`MemoryDurableHost`](https://github.com/bondiano/relega/blob/main/crates/storage/src/durable.rs), [`SqliteDurableHost`](https://github.com/bondiano/relega/blob/main/crates/sqlite/src/durable.rs), [`PostgresDurableHost`](https://github.com/bondiano/relega/blob/main/crates/postgres/src/durable.rs), [`RedisDurableHost`](https://github.com/bondiano/relega/blob/main/crates/redis/src/durable.rs), and [`ClusterDurableHost`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/src/host.rs) — splits every recoverable turn into two atomic transactions (with unified `prune_retention` for completed receipts, delivered outbox, expired `domain_ops`, and inactive schedules, plus cross-worker shared `SubInFlightTracker` state):

1. **Transaction 1 (`admit`):** verifies the scoped identity, deduplicates identical retries (returning the original sequence or saved outcome), rejects payload conflicts, appends the input to the per-address inbox, and records the receipt. External admission (HTTP `200` or polling `offset` advancement) happens only after `Tx1` commits.
2. **Transaction 2 (`complete_turn`):** for the inbox head, atomically checks owner epoch, state revision, and optional expected stream revision, then commits the new state snapshot, finalized receipt (`Committed` or `Rejected`), dequeued inbox cursor, published fact-stream entries, schedule changes, and outbound outbox effects together.
3. **Outbox dispatch:** a worker claims the head outbox effect (`claim_next_effect`) *before* calling the external API. If a non-idempotent call loses its response, the host records `EffectStatus::Unknown` and blocks dependent sends (`BlockedByUnknown`) while keeping the committed domain state intact. Resuming requires explicit operator reconciliation (`reconcile_unknown`).

## 7. Schedules and durable workflows

- **Key-value scheduler (`KvScheduleStore` + `relega-tokio::Scheduler`):** persists one-shot (`run_after`) and recurring (`run_every`) jobs with handler name, target key, payload, and due time. Multiple scheduler instances contend safely via atomic CAS; unknown handler names are preserved intact for future deploys; recurring jobs follow explicit missed-run policies without burst-replaying missed intervals.
- **Atomic schedule admission (`DurableHost::fire_due_schedules`):** atomically admits a due timer command into the target actor's inbox and advances the schedule in a single transaction, eliminating the crash window between advancing next-run time and executing the command and serializing due-timer races cleanly against user cancellation.
- **Workflows (`WorkflowMachine` + `relega-flow::DurableFlowDriver`):** persist named steps and data so waits release worker threads completely and resume cleanly after crashes or cluster handoffs.

## 8. Event sourcing and safe two-phase compaction

[`EventSourcedReplayEngine`](https://github.com/bondiano/relega/blob/main/crates/storage/src/event_sourcing.rs) (backed by `SqliteDurableHost`, `PostgresDurableHost`, and `RedisDurableHost`) supports optional event-sourced state reconstruction:

- **Optimistic concurrency:** `complete_turn` guards against concurrent writers with an expected stream revision.
- **Deterministic replay:** loads the latest verified CRC32 checkpoint and replays only the retained fact tail via pure `evolve` without re-triggering external side effects. Unknown event versions fail closed; corrupt checkpoints fall back cleanly or surface explicit errors.
- **Two-phase crash-safe compaction:**
  1. Write a CRC32-protected staging checkpoint.
  2. Read back and verify the checksum, then promote the checkpoint atomically.
  3. Prune stream facts strictly below the promoted checkpoint in bounded batches while preserving active retention bounds and receipts.

Crash boundaries between every phase (before staging commit, after staging commit, after promotion, and mid-prune) are verified via real OS child-process `abort()` tests in [`crates/sqlite/tests/event_sourcing.rs`](https://github.com/bondiano/relega/blob/main/crates/sqlite/tests/event_sourcing.rs) and [`crates/postgres/tests/postgres_integration.rs`](https://github.com/bondiano/relega/blob/main/crates/postgres/tests/postgres_integration.rs).

## 9. Cross-channel media caching (`FileIdCache`)

Re-uploading identical images, PDFs, or audio files on every broadcast or dialog redraw wastes bandwidth and hits channel rate limits. [`FileIdCache`](https://github.com/bondiano/relega/blob/main/crates/storage/src/file_cache.rs) caches opaque platform file identifiers keyed by `(channel, bot_id, logical_key | sha256)`:

- **RAM + persistent `KeyValueStore` tiers:** pairs a bounded LRU in-memory layer with durable TTL-backed entries over SQLite, PostgreSQL, or Redis/Valkey.
- **Content-addressed or logical keys:** look up media by logical asset name (`MediaCacheKey::Logical("menu-banner")`) or raw byte SHA-256 (`FileIdCacheKey::from_bytes("telegram", bot_id, bytes)`).
- **Transparent stale-`file_id` recovery:** when a platform rejects an expired or invalid `file_id`, `FileIdCache` invalidates the stale entry, re-uploads once, and persists the refreshed handle automatically.
