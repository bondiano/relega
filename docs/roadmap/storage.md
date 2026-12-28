# Storage, Recovery, and Background Jobs

[Roadmap](../roadmap.md) · [Parity with Telega](parity.md)

[Telega contract](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/storage.gleam) · [v4 migration](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/migration-v4.md) · [Group bot 08](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/08-group-bot)

In example 08, one member sent two messages, another sent three, and a neighboring chat had four more. Before handling `/stats` itself, the first member sees a personal count of 2, a group count of 5, and a global count of 9. These values cannot live in a single session copy.

| Data | Who owns mutations | Lifetime |
| --- | --- | --- |
| Auth fact, current request locale | Single event [P3](plugins.md#p3) | Until handler returns |
| [Local entity receipt and pending fact](domains.md#dm2) | Single entity owner | One latest command result and at most one pending publication. Both are lost on device reset |
| WebSocket connection, pending writer | [Web adapter](agents.md#a2) | Until disconnect. A reconnect uses a new writer for the same live conversation |
| Current step of a personal form, personal counter | Key owner [R1](runtime.md#r1) | Until eviction; if persisted, until TTL or deletion |
| Chat counter, cross-chat user profile, global flag | `Store` and atomic storage operation | Per value policy |
| In-progress booking | [D2](dialogs.md#d2) instance with name, key, version, and history | Until completion or cleanup |
| Completed booking, payment, delivered item | Application domain DB with operation key | Per app requirements; deleting the scene does not erase them |

<a id="backends"></a>

## Choosing a storage profile

| Profile | Recovery boundary | Status and test |
| --- | --- | --- |
| Memory | Live owner only. Process loss drops pending work and receipts | Current registry and local entity. Exercise queue limits and eviction without a disk |
| SQLite | One host and one database for the [two transactions](#s7) | First durable target. Enable WAL on a local file, set and verify [`synchronous=FULL`](https://www.sqlite.org/pragma.html#pragma_synchronous) on every writer, and check errors at commit. Test process restart separately from power loss on the target filesystem |
| PostgreSQL | Multiple workers sharing one transactional database | Implemented (`relega-postgres`, `cargo relega test backends`). Covers both `PostgresKvStore` (`S1`/`S2`/`S4`/`S5`) and multi-record `PostgresDurableHost` (`S7`/`MSG2`/`MSG3`/`MSG5`/`S8`) against live PostgreSQL 17 with independent connections, stale-owner fencing, and real OS child-process `abort()` `S7`/`S8.3` crash matrices |
| Redis / Valkey | Key-value parity store with native TTL and atomic Lua CAS | Implemented (`relega-redis`, `cargo relega test backends`). Verified against live Redis 7.4 and separately against live Valkey 8 with zero skips; excluded from minimal and PostgreSQL dependency graphs |
| Flash | One device, bounded local state and pending work | Planned [board tests](esp32.md#flash). Recover a complete versioned record after power loss, bound write amplification and refuse new work if no safe slot remains |
| Replicated | One partition with three independent voters and a two-vote quorum | [S6](#s6) is implemented (`relega-cluster-net`, TCP+mTLS, `fsync`). A local database backup cannot recover a missing voter's authority |

The [delivery policy](../messaging.md#delivery) depends on what the adapter commits. Passing the key-value tests below alone gives no durable turn guarantee.

<a id="s1"></a>

## S1. Unified contract, in-memory, and SQLite

**Implemented · M3.** Portable `KeyValueStore` contract, `ManualClock`, `MemoryStore`, `NamespacedStore`, and `verify_kv_backend` conformance suite live in [`crates/storage`](../../crates/storage/src/kv.rs); file-backed SQLite (`WAL`, verified `PRAGMA synchronous=FULL`, `BEGIN IMMEDIATE`) lives in [`crates/sqlite`](../../crates/sqlite/src/kv.rs) and passes the full conformance and multi-connection suite in [`crates/sqlite/tests/sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs).

**AC**

1. `get` distinguishes missing from error, `set` overwrites, and `delete` is idempotent. TTL is explicit and can be cleared by overwriting. A key expiring at the exact boundary is absent from `get`, scans, and compare-and-set. Backend errors convert to application errors without losing their category.
2. `compare_and_set(key, expected, next, ttl)` compares and writes atomically. Verify creation when absent or expired, replacing an expected value, and rejecting a stale value. Only one of two concurrent writes on the same version succeeds; the loser does not extend TTL. Following [Telorite Storage V2](https://docs.rs/crate/telorite-storage/0.1.0/source/src/v2.rs), distinguish version conflict from backend error. Disk failures must not trigger a recompute loop.
3. `scan(prefix, cursor, limit)` walks live keys in pages; `scan_all` runs to completion. On a static set, collect every matching key including literal `_ % * ?` and Unicode. Cover partial pages, exact-size pages, empty pages with continuation, and errors on page two. Termination is driven by the cursor.
4. SQLite reopens after restart, supports idempotent re-migration, and accepts a valid custom table name. Two connections pass the same concurrency test. In-memory storage leaves zero timers after test namespace teardown. Verify isolation of two bots sharing identical user IDs.

<a id="s2"></a>

## S2. Session versioning and shared Store

**Implemented · M3 · requires [S1](#s1), [R1](runtime.md#r1).** `VersionedSessionStore`, `SessionCodec`, `OwnerEpoch` fencing, and cache-free `SharedStore` live in [`crates/storage/src/session.rs`](../../crates/storage/src/session.rs) and are verified on both memory and SQLite restart/concurrency tests in [`crates/storage/tests/storage.rs`](../../crates/storage/tests/storage.rs) and [`crates/sqlite/tests/sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs).

**First persistence test.** [Verify restart between turns](releases.md#registration). Persist the confirmation step of [registration](../../tests/scenes.rs) in SQLite. Stop the process after the write succeeds and "Save name Anya?" is sent. In a new process, replying "yes" finishes the same form. Repeat the [two-member check](runtime.md#r1) with the same key selector. The first test needs a session codec and the read and compare-and-set operations from S1. Scanning and the shared `Store` can follow. [S7](#s7) covers crashes during a turn.

A session snapshot contains the stable key, codec version, state revision and serialized state. In logged mode it also identifies the completed sequence covered by that state. Validate write authority separately from the data revision. A dirty in-memory value after a failed save cannot count as a committed turn.

**Sketch.** Two calls to one counter API from a handler and a background job:

```rust
let count = totals.update(chat_id, |n| n + 1).await?;
let visible = totals.get(chat_id).await?;
```

The update closure may be retried on conflict. Sending messages or issuing invoices inside it is forbidden.

**AC**

1. Under `PersistOnChange`, reads and `Handled` on a clean session do not write; `Set` does. `PersistAlways` refreshes TTL. After a failed write, the new version stays dirty and the caller sees the error; retry works even on a subsequent no-op turn. Eviction never reports a lost version as saved.
2. On read failure, `FailUpdate` skips the handler and does not overwrite data. Test explicit `ReadOnly` and `UseDefault` modes, including the next successful read. Separate storage failure from corrupt JSON. In Telega, decode errors can look like missing records; Relega preserves the raw payload and requires an explicit reset policy.
3. Unwrapped records are treated as v0. For `{"v":1,"d":...}`, test migration to v2, re-reading, unknown future versions, and failed migration. A failed migration does not corrupt the prior record. Compatibility with a real Gleam database is claimed only by importing real anonymized fixtures.
4. `Store` works by chat, user, global, and custom keys inside and outside handlers. Verify defaults, reads after deletion, expiration, decode errors, and conflicts. Two independent owners increment a shared counter 100 times each and reach 200. No stale per-actor cache.
5. For ownership handoff, check write authority together with version. Pause A, issue a new owner epoch to B, and resume A before B's first write. Even with a matching data version, A's write is rejected. Repeat after B writes. Without epoch checks, allow only one owner for the entire lifetime. In cluster mode, the [partition log](#s6) enforces this.

<a id="s3"></a>

## S3. Duplicates, failure log, and manual replay

**Implemented · M3 · requires [S1](#s1), [R1](runtime.md#r1), [P3](plugins.md#p3).** Atomic `ReservationStore` (with lease renewal, fenced takeover, and completion-time TTL), `FailureLog`, `ManualReplayer`, and `OperationLedger` live in [`crates/storage/src/dedup.rs`](../../crates/storage/src/dedup.rs) and are verified on memory and SQLite (including `R3` shutdown timeout handoff and post-restart single replay).

**AC**

1. Telegram receipts use bot ID and `update_id` within a stable routing scope. [Entity partitions](domains.md#dm3) scope each command ID by namespace and entity ID. For [web receipts](agents.md#a4), scope a stable event ID to the sender and conversation so reconnects can retry independently of socket identity. Two concurrent deliveries acquire a single reservation. Persist the [producer scope](../messaging.md#envelope) across restarts. Reject reuse with a changed payload. Start the completed-ticket TTL at completion. An active reservation must never expire merely because enough time has passed since intake. Deleting a completed ticket ends deduplication for that ID. Queue rejection releases the reservation or lets it expire safely.
2. When deduplication storage is unavailable, test explicit fail-open and fail-closed modes (only best-effort processing can fail open). Cover crashes between reservation and handler start. Separately reproduce [lock expiration during a long turn](../rust-telegram-bots.md#core) by moving the lease to B. Verify that stale handler A can neither complete the turn nor release B's lease. Cross-check with [session writes](#s2). External side effects require their own idempotency.
3. For lost unfinished turns, the failure log stores a TTL-bounded raw update, cause, timestamp, and attempt count. Support pagination, lookup, deletion, and replay ordered by ID. Updating the cause does not create a duplicate. Failure of the log itself is observable and never reported as saved.
4. Seed three entries: one that succeeds, one that fails again, and one with an unreadable body. After replay, only the succeeded entry is cleared; the report shows all three outcomes. Revoking a role between the first attempt and replay blocks the clear action. Log inspection and replay are separated from regular user commands.
5. Kill the example right after a committed domain-DB mutation, before recording turn completion. Replay does not create a second booking thanks to a unique operation key. Outbound messages with unknown outcomes surface a distinct status. The failure log alone cannot recover an event lost before it was written.

<a id="s4"></a>

## S4. One-shot and recurring jobs

**Implemented · M3 · requires [S1](#s1), [S2](#s2), [R1](runtime.md#r1).** Implemented in [`crates/storage/src/schedule.rs`](../../crates/storage/src/schedule.rs), [`crates/sqlite/src/durable.rs`](../../crates/sqlite/src/durable.rs), and [`crates/tokio/src/jobs.rs`](../../crates/tokio/src/jobs.rs), verified in [`s4_msg5_schedules.rs`](../../crates/sqlite/tests/s4_msg5_schedules.rs). Persisted jobs store handler name, target key, payload, due time, and optional interval.

**AC**

1. With a controlled clock, verify `run_after`, `run_every`, cancellation before and during execution, listing pending jobs, registering handlers by name, and replacing by ID. An old timer never fires a replaced job.
2. `/remind 2 water` survives closing SQLite and starting a new process. Overdue jobs fire immediately. Unknown handlers preserve job data for a later deploy. Resuming a recurring job does not burst-replay missed intervals.
3. Two scheduler instances see the same job and use CAS to pick one worker per interval. In the Telega profile, the next run time is written before executing the action. Test a crash between claim and execution and document the possibility of skipping that run. Panics do not automatically reschedule side effects.
4. Transient context-creation failures are tested with a bounded retry budget (Telega baseline: five attempts including the first, spaced one minute apart). Background jobs see services and reply target, and route session mutations through the key owner. Waiting for the next message from a background job is rejected. Shutdown returns an explicit result for unfinished jobs.

**After S4.** [MSG5](messaging.md#msg5) adds atomic admission of a due command and advancement of its schedule. The four baseline checks above can close S4 independently. A scheduler that passes only S4 can still skip an occurrence between claim and execution.

<a id="s5"></a>

## S5. PostgreSQL, Redis, and compatible servers

**Implemented · M5 · requires [S1](#s1).** Opt-in crates [`crates/postgres`](../../crates/postgres/README.md) (`tokio-postgres`) and [`crates/redis`](../../crates/redis/README.md) (`redis` with Lua 5.1 CAS) are isolated in mutually exclusive `Build::PostgresBackend` / `Build::RedisBackend` checks via [`xtask/src/graph.rs`](../../xtask/src/graph.rs) and verified without silent skips via `cargo relega test backends` (and the CI `backends` job in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)) against live PostgreSQL 17, Redis 7.4, and a dedicated Valkey 8 run.

**AC**

1. PostgreSQL passes migration on empty and existing DBs, 63-byte identifier bounds (`NAMEDATALEN`), custom table names, idempotent re-migration, and CAS across two connections, plus transaction rollback, TTL expiration on read, index-backed prefix `scan`, and full multi-record `PostgresDurableHost` parity (`S7` OS child-process crash suite, stale-owner fencing, `MSG2`, `MSG3`, `MSG5` schedule/cancel concurrency, and `S8` event sourcing + compaction crashes).
2. Redis passes native `PX` TTL (including `Duration::MAX` clamping and `Duration::ZERO` delete), atomic Lua CAS, opaque-cursor multi-page `SCAN` with glob-escaped special prefix characters and rehash deduplication, dropped connections, generation-checked reconnect, and timeouts. Valkey 8 compatibility is verified in its own separate container run.
3. For every claimed backend (PostgreSQL 17, Redis 7.4, Valkey 8), `cargo relega test backends` (also wired into the [CI `backends` job](../../.github/workflows/ci.yml)) passes [S1](#s1), real backend-backed [T2](testing.md#t2) (`Registry::keyed_with_loader`, shared-key order, mailbox backpressure, restart reload, `FailureLog`/`ManualReplayer`), the concurrent counter [S2](#s2), two competing schedulers [S4](#s4) (both one-shot `run_after` and recurring `run_every`), persistent `MSG5` `WorkflowMachine` step recovery over `VersionedSessionStore`, and full [D2](dialogs.md#d2) `relega-flow` (`FlowEngine` + `KvFlowStore`) recovery across fresh connections with back-navigation, duplicate delivery suppression, session isolation, and `AC-D2.4` logical TTL expiration (`ac_s5_3_postgres_d2_persistent_flow_recovery_back_dedup_and_ttl`, `ac_s5_3_redis_or_valkey_d2_persistent_flow_recovery_back_dedup_and_ttl`). Zero skips when a server is unreachable; neither driver enters minimal or cross-backend dependency graphs.

<a id="s6"></a>

## S6. Replicated partition log

[Rollout order from on-disk format to three processes](cluster.md#disk)

**Implemented · required for [R5](runtime.md#r5) · requires [B0](../roadmap.md#b0).** Versioned CRC32 disk images (`crates/cluster/src/codec.rs`), atomic `fsync` + rename persistence (`crates/cluster-net/src/disk.rs`), and the live Tokio TCP+mTLS driver (`crates/cluster-net/src/node.rs`) verify all nine quorum pair recoveries, child-process crash boundaries, `EmptyDiskRejoin`/`ConfigMismatch` refusal, entity receipt reopen, and control headroom in [`s6_disk_and_quorum.rs`](../../crates/cluster-net/tests/s6_disk_and_quorum.rs).

**AC**

1. Kill a process before and after writing a promise, an accepted value, and a reply in every phase. After restart, no replica forgets a promise it issued. For all nine pair combinations, recover the chosen command when the proposer crashes before announcing the decision. Also kill the proposer right after replying to Telegram. With zero new events, periodic partition probing recovers the latest entry and wakes the owner. A single replica never commits even if its vote is delivered twice.
2. When crashing after logging an event but before replying, retry intake through another node and get the same queue sequence number. Repeat with a full partition, a dropped owner notification, and simultaneous duplicates. On disk error, out-of-space, or lost quorum, never report unverified success. If the decision may already have been chosen, return `Unknown` and resolve the original identity through quorum recovery.
3. Interrupt turn completion at every boundary across state, cursor, and outbound intents. After recovery, either all outputs are visible or the prior state and original event remain at the queue head. Compare the recovered snapshot and log against an uninterrupted run, including owner epochs, unfinished turns, and tickets.
4. Verify catch-up of a lagging replica and refusal to vote with an empty disk under a reused identity. Changes to live peers do not alter voting membership; reject mismatched configs until membership reconfiguration is supported.
5. Reopen each partition with the original [receipt scope](domains.md#dm3). Replay an acknowledged visit after recovery and verify the receipt still exists. Reject acknowledgments from an old owner or for a later intent. Crash between external delivery and acknowledgment and run the [receiver checks](domains.md#dm4).
6. Measure intake and turn-commit latency, log size per event, and catch-up time for a lagging node. Verify separately that one saturated chat cannot exhaust headroom reserved for turn completions and control commands.

<a id="s7"></a>

## S7. Single-process intake and recovery with SQLite

**Implemented · early M3 · requires [R2](runtime.md#r2), SQLite from [S1](#s1), codec from [S2](#s2), ticket rules from [S3](#s3).** Opt-in two-transaction SQLite WAL (`PRAGMA synchronous=FULL`) host lives in [`crates/sqlite/src/durable.rs`](../../crates/sqlite/src/durable.rs) with opt-in `DurableIngress` in [`crates/tokio/src/polling.rs`](../../crates/tokio/src/polling.rs), verified by all four child-process crash rows and the `[43, 44]` gap retention test in [`durable_s7_msg2_msg3.rs`](../../crates/sqlite/tests/durable_s7_msg2_msg3.rs).

<a id="records"></a>

### Recovery records

These are logical records for the proposed SQL store. A backend can combine rows if it preserves the transaction boundaries. Keep credentials and live handles out of serialized state.

| Record | Data to recover | Retention rule |
| --- | --- | --- |
| Actor | Address, schema, revision, owner epoch, snapshot and completed sequence | Keep until explicit retirement or a safe replacement. Session TTL alone cannot remove pending work |
| Inbox | Address, admission sequence, input bytes and codec, identity, attempts and next retry | Keep the head until completion or an explicit terminal decision |
| Receipt | Scoped identity, payload comparison data, original sequence, status and any cached reply or typed rejection | Keep through the advertised retry window and unresolved source gaps. Never expire an active reservation |
| Outbox | Stable effect ID, target, payload, order, claim, attempts and outcome | Retain pending and `Unknown` entries through reconciliation. Keep completed evidence through the receiver's retry window |
| Timer | Schedule ID, target, command, due time, recurrence and occurrence ID | Persist until cancellation or atomic admission of the occurrence |
| Failure log | Input reference or retained payload, reason, attempts and timestamps | Apply an explicit inspection and replay window. Preserve unresolved work independently |
| Optional event stream and subscriptions | Ordered versioned facts per address and each subscriber's acknowledged cursor | Apply [S8](#s8) before removing history needed for recovery or catch-up |

### Crash tests

| Where to kill the process | What must be visible after restarting with the same file |
| --- | --- |
| Before intake commit | Intake is unconfirmed; redelivery may enter the queue |
| After intake commit, before reply or before handler start | Event is available without redelivery; duplicate finds the existing queue sequence number |
| Inside the completion transaction | Either the event stays queued and the form waits for "yes", or the name is saved, the turn is complete, and one intent to send "Done" is recorded |
| After the server receives `sendMessage`, before recording the outcome | Name is saved once; log shows `Unknown`; redelivery and restart trigger no second automatic send |

**AC**

1. [Admission](../decisions/proposed/architecture/durable-turns.md#admission) atomically writes the raw event, session key, sequence number and `(bot_id, update_id)` ticket. Only then report `Accepted`. [Polling](runtime.md#r2) advances the offset after commit. A [webhook](runtime.md#r4) returns 200 under the same rule. Never confirm a new event on overflow or disk failure. A duplicate with the same payload finds its ticket even when the queue is full. On startup, read unfinished turns in order per key.
2. [Completion](../decisions/proposed/architecture/durable-turns.md#commit) checks the expected head, revision and owner epoch inside the transaction. Save the new snapshot, completed cursor, result receipt, optional facts, timer changes and ordered intents together. Consume the head in that same commit. Report `Committed` for an applied transition or `Rejected` for a recorded domain refusal that leaves domain state unchanged. A stale writer changes nothing. Profile insertion in the example is guarded by a unique operation key. Separate `compare_and_set` calls from S1 cannot provide a shared transaction. An external application database or HTTP call needs its own recovery protocol.
3. Persist the [effect claim](../decisions/proposed/architecture/durable-turns.md#effects) before the network call. Crash both before the call and after remote acceptance. An unresolved claim can mean either outcome. Report `Delivered` only against the documented receiver acknowledgment. On a lost response, follow the [send rules](../decisions/proposed/architecture/distributed-chats.md#effects) and [C5](client.md#c5). Execute every row of the table in [T2](testing.md#t2), plus known rejection and successful send. Define retention for completed records and reconciliation for `Unknown`. Routine pruning never deletes unfinished turns.
4. Retain tickets for already-admitted events past a gap in a batch until polling confirms them to Telegram. In the [R2](runtime.md#r2) scenario, delay admitting 43 past completed-ticket retention, restart, and receive `[43, 44]`. Ticket 44 is still present, so no second turn for 44 runs before the next poll with `offset=45`. Verify pruning only after both offset confirmation and the retry window permit it.

<a id="s8"></a>

## S8. Optional event sourcing and safe compaction

**Implemented · requires [DM2](domains.md#dm2) and a transactional host such as [S7](#s7).** Shared contracts (`DurableHost`, `RetentionPolicy`, `EventSourcingError`, `VerifiedCheckpoint`, `ReplaySnapshot`, `replay_aggregate`, `EventSourcedReplayEngine`) live in [`crates/storage/src/event_sourcing.rs`](../../crates/storage/src/event_sourcing.rs) and [`crates/storage/src/durable.rs`](../../crates/storage/src/durable.rs), implemented on in-memory, SQLite ([`crates/sqlite/src/durable.rs`](../../crates/sqlite/src/durable.rs)), and PostgreSQL ([`crates/postgres/src/durable.rs`](../../crates/postgres/src/durable.rs)), and verified across [`event_sourcing.rs`](../../crates/storage/tests/event_sourcing.rs), [`s8_event_sourcing.rs`](../../crates/sqlite/tests/s8_event_sourcing.rs), and [`postgres_s5.rs`](../../crates/postgres/tests/postgres_s5.rs). Separate consensus-log compaction (`AC-S8.5`) lives in [`crates/cluster`](../../crates/cluster/src/replica.rs) and [`crates/cluster-net`](../../crates/cluster-net/src/node.rs) (`reconfig_and_compaction.rs`).

**AC**

1. Per-address `stream_revision` CAS is enforced strictly inside the fenced Tx2 completion transaction (`complete_turn_guarded`, validating `StreamRevisionGuard` against appended `FactSpec::stream_id`). Retried commands never append twice; recorded refusals advance the inbox cursor without advancing `stream_revision`; two competing writers racing `complete_turn_guarded` on the same revision yield one commit and one `StreamRevisionConflict` across Memory, SQLite, and PostgreSQL.
2. Full replay matches a verified CRC32 checkpoint at revision 1,000 plus suffix via `Aggregate::evolve` alone (empirically verified zero re-decision, timer shift, publication, or outbound send), read from an atomic `ReplaySnapshot`. Fact and snapshot schema migrations (`v1 -> v2`), unknown fact/snapshot schema rejection, strict `EventSourcingError::HistoryGap` detection, and corrupt-snapshot fallback (only when a trusted checkpoint and complete suffix remain) are verified.
3. Two-phase monotonic checkpoint install-and-verify (`Staging -> Active -> Superseded`, rejecting non-`Staging`, regressed, or corrupt staging checkpoints with `DurableError::CheckpointInvalid`) precedes pruning. Real OS child-process `abort()` crashes before install, after install before promote, after promote before prune, and during pruning reconstruct identical state and pending work (inbox, schedules, outbox, receipts, subscriptions) on both SQLite and PostgreSQL. Audit retention (`audit_retain_from`), [subscriber cursors](messaging.md#msg3) (`BlockActive`), and projection cursors block pruning unless `AllowResyncWithCheckpoint` is configured; full `resync_subscription` catch-up delivers the remaining suffix without silently skipping gaps.
4. Receipts prune independently under retry-window and source-confirmation rules (`prune_completed_receipts` + `confirm_source_offset` / `Command::PruneReceipts`). Retries across compaction return the stored result and pending effects retain their `DurableEffectId` after their originating events are pruned.
5. [Replica log compaction](cluster.md#load) runs separately with a full [`PartitionSnapshot`](../../crates/cluster/src/protocol.rs) preserving voting metadata (`promised`, `accepted`, monotonic `counter`), retained tickets, owner epochs, inboxes, and outboxes, plus authenticated wire-chunked `InstallSnapshot` catch-up for lagging voters.
