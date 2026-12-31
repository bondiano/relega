# Relega v0.4.0 Execution Plan (`/goal`): Production Distributed Systems, Bifrost `relega-cluster-store`, and Five-Level Verification

> **Authoritative ADR:** [`docs/decisions/proposed/architecture/v040-bifrost-distributed-production.md`](../decisions/proposed/architecture/v040-bifrost-distributed-production.md)
> **Target release:** `0.4.0` (clean wire/disk format **v3** break, with `N`/`N-1` rolling-upgrade negotiation built in for `v3 <-> v4` onward).
> **Designed for:** Autonomous, multi-hour `/goal` execution with strict phase gates, zero skipped checks, and reproducible evidence at every boundary.

---

## 0. Non-Negotiable Workspace Invariants (Check at Every Phase Gate)

Every phase MUST leave the workspace strictly green against all repo guardrails:

1. **Zero `unsafe` across workspace:** `#![forbid(unsafe_code)]` in every crate.
2. **Zero dependencies in `relega-cluster`:** `relega-cluster` stays `#![no_std]` + `alloc` with `0` normal, dev, and build dependencies, and MUST compile for ESP32 targets (`riscv32imc-unknown-none-elf`, `riscv32imac-unknown-none-elf`).
3. **No `cfg(test)` behavioral branching (`xtask/src/style.rs`):** All simulation/fault seams (`PeerTransport`, `ClusterFs`, `Clock`, `HostResolver`, crash hooks) MUST use clean DI/IoC trait injection — NEVER `#[cfg(test)]` / `#[cfg(not(test))]` / `cfg!(test)` inside library logic. Also obey no-IIFE, no-two-arm-wildcard-`match`, `unwrap_used = "warn"`, `missing_docs = "warn"`, and `absolute_paths = "warn"`.
4. **License & dependency isolation:** `cargo deny check` passes without relaxing `deny.toml` (`MIT` / `Apache-2.0` / `BSD-2/3-Clause` / `ISC` / `Unicode-3.0` / `Zlib`). New crates (`redb` MIT/Apache-2.0, `turmoil` MIT) respect MSRV (`1.94.0` workspace) and `xtask/src/graph.rs` (`Build::ClusterNet` remains minimal; `redb` + `relega-storage` live in `crates/cluster-store`).
5. **Real evidence only:** Never fake benchmarks, mock away real `fsync`/TCP paths in SLO gates, or weaken invariants to make tests pass. When a test or TLC model fails, fix the root cause.

---

## Phase 0 — Baseline Measurement & P0 Bug-Reproducing Red Suite

**Objective:** Capture honest v0.3.0 baseline numbers (so Phase 6 proves `>= 3×` improvement objectively) and write failing regression tests proving every P0 bug before touching production code.

### Concrete Tasks
1. **Capture v0.3.0 real-cluster baseline** in a temporary benchmark/log (`target/v030-baseline.txt` or recorded in `docs/plans/v040-baseline-evidence.md` during execution):
   - 3-voter real TCP+mTLS + real `fsync` steady-state commit throughput (ops/sec) and latency (`p50`/`p95`/`p99`) on 1 shard and 8 shards.
   - 3-voter concurrent multi-voter write contention throughput (clients writing simultaneously to voters 1, 2, 3).
   - 90% read / 10% write latency (`read_chat_quorum` baseline with `Command::Barrier`).
2. **Add reproducing regression tests** (initially expected to fail or marked to drive Phase 1 fixes) covering:
   - `relega-cluster`:
     - `Command::Batch([ReconfigureJoint, ReconfigureFinalize])` bypasses `Joint`.
     - `Command::Batch([Recover])` bypasses 2-member liveness probes.
     - Lagging voter matches a newer `Claim`/`Admit`/`ReconfigureFinalize` against a historical `Learn` (`local: true` linearizability violation).
     - `WalDelta::ReplaceImage` regresses `base_slot`/`counter`/`promised` on out-of-order replay.
     - `Rejection::Exhausted` permanently wedges a `ChatKey`.
     - `probes.rs`: recovery stalls across `ReconfigureFinalize` and drops `Probe::Ping` from newly joined voter.
   - `relega-cluster-net`:
     - Crash between `set_len(0)` and `write_all(header)` leaves 0-byte `.wal` that bricks `DiskReplicaStore::open` and `DiskClaimLog::open`.
     - Corrupt `.boot` file resets `boot_id` to `1`.
     - Zero-filled torn WAL tail fails recovery with `ChecksumMismatch`.
     - `DeliveryOutcome::Rejected` (HTTP 429/4xx) leaves `Claimed` and wedges chat into `Unknown` on next `dispatch_head`.
     - Cross-node failover with two *separate* `claim_dir`s duplicates a non-idempotent send.
     - Concurrent `dispatch_head` calls on the same key corrupt live `Claimed` into `Unknown`.
     - `parse_node_id_from_der` misled by `relega-node-<wrong>.` inside Issuer DN before Subject CN.
     - Half-open/stalled peer hangs outbound `ensure_peer_connection` under `peer_dial_lock` forever.
     - Cross-peer `RpcResponse` spoofing via unverified `req_id`.
     - `BackgroundBarrier` self-cancels on `Action::Retry`.
     - `ClusterWorkerHost` ignores `Outcome::Rejected(Stale)` on `Finish`; `ClusterAggregate` returns `Committed` on domain `Err(rejection)`; `cluster-discord` hardcodes `route_template: "/cluster-intent"`.

### Phase 0 Exit Gate
- Baseline v0.3.0 throughput/latency numbers recorded with command output.
- Every P0 defect above has a deterministic test proving the failure mode before fixes begin.

---

## Phase 1 (Stage 1 / P0) — Consensus Safety, Atomic Disk, Replicated Delivery, Hardened mTLS & Full SWIM

**Objective:** Eliminate every safety, liveness, crash-recovery, delivery, network-DoS, and SWIM defect across `relega-cluster`, `relega-cluster-net`, `relega-cluster-telegram`, and `relega-cluster-discord`.

### 1.1 `relega-cluster` Protocol & State Machine Fixes
- **`crates/cluster/src/chat.rs`, `replica.rs`, `codec.rs`:**
  - Enforce `Command::is_batchable()` in ALL three layers: `Replica::handle` (reject non-batchable elements inside `Command::Batch` cleanly with `Outcome::Rejected(Rejection::InvalidCommand)` or refuse before consensus), `Machine::apply`, and `codec::decode_command_inner` (also reject nested `Batch` and enforce `MAX_BATCH_COMMANDS` and `MAX_INTENTS_PER_TURN` on both encode and decode — eliminate silent `.unwrap_or(u32::MAX)` length clamping).
  - Add **`ProposalId(Worker, u64)`** (monotonic per-replica sequence) carried alongside proposals in `Replica` and log entries (`SlotEntry { proposal_id, command }` in v3 codec): `Action::Applied { local: true, .. }` triggers **strictly** when `entry.proposal_id == active_round.proposal_id` (zero value-equality matching against historical `Learn` slots!).
  - Fix `Durable::apply_delta(WalDelta::ReplaceImage)` (`crates/cluster/src/protocol.rs`): enforce monotonicity (`image.base_slot >= self.base_slot`, preserve `self.counter = self.counter.max(image.counter)`, `self.promised = max(self.promised, image.promised)`, never regress committed prefix).
  - Add **`ExhaustedPolicy::{Pause, AutoDeadLetter}`** (default `Pause`, persisted in `Durable` header) + replicated commands:
    - `Command::DeadLetterHead { key, owner, seq, reason, operator }`
    - `Command::ResetAttempts { key, owner, seq, operator }`
    - `Command::ReplayDeadLetter { key, owner, dead_letter_id }`
    - Bounded `Chat::dead_letters: VecDeque<DeadLetterEntry>`.
  - Add **consensus-replicated delivery commands** for non-idempotent external sinks (`supports_dedup == false`):
    - `Command::ClaimIntent { key, owner, seq, index }` -> transitions head intent `Pending -> Claimed(owner_epoch)`; if already `Claimed` by a prior epoch (crash/failover mid-send!), transitions fail-closed to `IntentState::Unknown` and returns `Outcome::IntentUnknown`.
    - `Command::ReleaseIntentClaim { key, owner, seq, index, reason }` -> reverts `Claimed -> Pending` ONLY on explicit `DeliveryOutcome::Rejected` (e.g., HTTP 429/4xx before receiver applied it).
    - `Command::MarkIntentUnknown { key, owner, seq, index, cause }` -> transitions head intent to `IntentState::Unknown` (blocks tail until reconciled across ALL nodes!).
    - `Command::ReconcileIntent { key, owner, seq, index, decision: ConfirmedDelivered | NotDeliveredReset, audit_actor }` -> atomically pops head (`ConfirmedDelivered`) or resets to `Pending` (`NotDeliveredReset`).
    - Fast path for idempotent sinks (`supports_dedup == true`): `ExternalDeliveryWorker` skips `ClaimIntent` (0 extra Paxos RTT) and proposes `Command::Ack` once confirmed!
  - Fix `probes.rs` & `replica.rs` hygiene:
    - Re-evaluate / reset `probes.candidate` on `config_version` change; permit `Probe::Ping` from voters in `Join`/newer config or valid peer checks without silent drop; deduplicate duplicate `Probe::Check` by `(attempt, target)`; make probe/retry ticks configurable via `ReplicaConfig`; clear `steady_ballot = None` on `StorageFailed -> Halted`; use `checked_add`/`saturating_add` everywhere; add `waiting_len()`, `has_pending_write()`, `is_busy()`, `is_halted()` accessors; add CRC32 checksums to `encode_message`/`decode_message`; reject `base_slot == u64::MAX` in `decode_durable` and validate `receipt` scope / `inbox.len() <= capacity` in `decode_machine`; canonicalize `VoterConfig` order for rank/equality; avoid full replay on `compact(self.last_slot())`; prevent `Command::Fail` from silently clearing `draining_to`.
    - Fix `PruneReceipts` O(N²) scan and support non-monotonic entity command IDs via `PruneReceiptsBySlot` / explicit receipt timestamp/slot watermark + per-entity index.

### 1.2 `relega-cluster-net` Disk, Delivery, Network, mTLS & SWIM Fixes
- **`crates/cluster-net/src/disk.rs`:**
  - Fix atomic WAL reset in `DiskReplicaStore::replace_snapshot` and `DiskClaimLog::compact_locked`: write new header to `.wal.tmp.<pid>.<seq>`, `sync_all()`, `fs::rename` over `.wal`, `sync_dir(&dir)`, reopen handle.
  - Call `sync_dir(&dir)` after `init_empty_wal` and `init_empty_claim_wal`.
  - Clean up orphan `.tmp.*` files on `open()` and on error paths.
  - On partial `write_all` failure, rewind and `set_len(prev_offset)` before returning error.
  - In `replay_wal`: cleanly truncate BOTH `CodecError::Truncated` AND trailing all-zero padding blocks (common on ext4/XFS/APFS after crash before `fdatasync`) while still failing loud on non-zero mid-log CRC corruption!
  - Use platform-appropriate full durability (`sync_all()` on macOS so `F_FULLFSYNC` is guaranteed; `sync_data()` on Linux where `fdatasync` flushes size metadata on ext4/XFS).
  - Fix `next_boot_id`: return `Err(DiskError::CorruptBootFile)` on parse error (NEVER `.unwrap_or(0)`!).
- **`crates/cluster-net/src/delivery.rs`:**
  - Route non-idempotent pre-send claims and `Unknown` transitions through the replicated Paxos commands (`ClaimIntent`, `ReleaseIntentClaim`, `MarkIntentUnknown`, `ReconcileIntent`) so failover across nodes NEVER duplicates a non-idempotent send.
  - Keep local `DiskClaimLog` only as optional local audit/idempotent cache, and **delete `Delivered` records immediately after `Ack`** (fixing unbounded growth).
  - Add per-key `tokio::sync::Mutex` guarding `dispatch_head` so concurrent callers on the same key cannot race across `deliver().await`.
  - Fix `DeliveryOutcome::Rejected(_)` to invoke `ReleaseIntentClaim` (or return retryable backoff error) without poisoning the head into `Unknown`.
- **`crates/cluster-net/src/tls.rs`:**
  - Remove `tls12` feature from `rustls` / `tokio-rustls` in `crates/cluster-net/Cargo.toml`; enforce **TLS 1.3 only** (`&[&rustls::version::TLS13]`).
  - Replace raw byte-substring `parse_node_id_from_der` with a strict zero-dep pure-Rust ASN.1 DER parser that walks `Certificate -> tbsCertificate -> subject` (OID `2.5.4.3` CommonName) and `extensions -> subjectAltName` (OID `2.5.29.17` dNSName / URI), rejecting Issuer DN spoofing and adding unit tests with adversarial Issuer CN = `relega-node-999.relega`.
  - Support per-peer SNI derivation (`node-{peer_id}.{cluster_domain}` or configured pattern) alongside backwards-compatible `server_dns_name`.
- **`crates/cluster-net/src/node.rs` & `placement.rs`:**
  - Add explicit configurable timeouts on inbound TLS accept + `Hello` read, outbound TLS connect + `Hello`/`JoinAck` (never hold `peer_dial_lock` unboundedly!), frame write timeout, and idle keepalive timeout; bound max concurrent inbound handshakes and inbound `RpcRequest` handlers via `Semaphore`.
  - Enable `TcpStream::set_nodelay(true)` and TCP keepalive (`socket2` or Tokio `TcpSocket` keepalive if available; verify `deny.toml` — `socket2` is already a transitive dep of `tokio`, MIT/Apache-2.0!).
  - Bind `rpc_waiters` to `(peer_id, conn_id, req_id)` — verify `from == peer_id` on `RpcResponse` and fail all waiters for `(peer_id, conn_id)` immediately when `drive_peer_io` exits.
  - Signal `old.evict_tx.send(true)` in `register_peer_channel` when displacing an existing connection (use deterministic tie-break on simultaneous dial, e.g. higher `NodeId` keeps outbound or cleanly evicts older `conn_id`), and call `writer_task.abort()` if graceful drain times out.
  - Track all spawned node tasks cleanly for shutdown, bound `control_queue` / `persist` channels, and fix `BackgroundBarrier` (`is_cancelled` must NOT return `true` when `reply` is `None`!).
  - Complete **SWIM**:
    - Periodic randomized probe cycle (`SwimPing` -> wait `probe_timeout` -> indirect `SwimPingReq` to `k=3` random peers -> wait `indirect_timeout` -> `Suspect` -> wait `suspicion_timeout` -> **`PeerState::Dead`**).
    - Fix `SwimPingReq` handler to genuinely await `target`'s `SwimAck` before forwarding `SwimAck` back to requester; handle inbound `SwimAck` by completing pending probe waiters.
    - Exclude `PeerState::Dead` from `rank_candidates` (and optionally deprioritize `Suspect`).
    - Support `Dead` refutation on higher `boot_id` or higher `incarnation` when a partitioned node heals.
    - Replace O(N²) 100 ms full-mesh gossip with O(1) randomized fan-out (`k=3` peers per tick) + exponential backoff on unreachable peers + non-blocking per-peer dial.
    - Bump `incarnation` in `Membership::update_peer_addr` (or track monotonic `addr_epoch`) so stale gossip never reverts a DNS-refreshed pod IP.
- **`crates/cluster-net/src/worker.rs`, `entity.rs`, `crates/cluster-telegram/`, `crates/cluster-discord/`:**
  - Fix `ClusterWorkerHost::step_aggregate` / `step_program` to inspect `Command::Finish` and `Command::Fail` outcomes (return `Err(StaleOwner)` on `Rejected(Stale)`), issue `Command::Fail` on post-`Begin` codec error, preserve `Change::Reply` / `Change::SetAndReply`, and avoid panicking in `FromContext`.
  - Fix `ClusterAggregate` to distinguish committed domain rejections (`SubmitOutcome::Rejected`) from accepted events (`SubmitOutcome::Committed`), replace 63-bit FNV-1a collisions by utilizing `ChatKey.scope`, default shard routing to `shard_for_key`, and handle poison JSON via `Command::Fail`.
  - Fix `cluster-discord`: pass actual `self.route_template` (not hardcoded `"/cluster-intent"`), respect `intent.is_idempotent` in `DiscordRestReceiver::supports_dedup`, add `CatchUnwind` + async handler support, fix misleading "Raft" docstrings.
  - Fix `cluster-telegram`: add `CatchUnwind` + async handler support, persist polling `confirmed_offset`, probe all configured shards in `is_healthy` via `ReadIndex` (once Phase 2 lands).

### Phase 1 Exit Gate
- Every Phase 0 reproducing regression test now PASSES.
- `just check`, `cargo deny check`, `cargo relega graph`, and ESP32 cross-builds of `relega-cluster` pass with zero warnings.

---

## Phase 2 (Stage 2 / P1) — Pipelined Multi-Paxos, ReadIndex/Leases, Binary Wire v3 & Shared Disk Group-Commit

**Objective:** Remove every single-slot, JSON-bloat, leader-contention, read-fsync, and thread-per-shard bottleneck to unlock production throughput and tail latency.

### 2.1 `relega-cluster`: `LogReplica` Extraction + Pipelined Multi-Paxos + ReadIndex + Non-Blocking Probes
- **Extract `LogReplica`** (generic over opaque entry bytes or `LogPayload` trait, zero-dep `#![no_std]`):
  - **Sliding pipeline window (`window: usize`, default `32`, configurable `1..=256`):**
    - Steady-state leader (`steady_ballot`) can issue `Accept(slot, ballot, entry)` for slots `committed + 1 ..= committed + window` concurrently without waiting for slot `s` to commit before proposing `s + 1`.
    - `Durable` tracks `accepted_window: BTreeMap<u64, (Ballot, LogEntry)>` for undecided slots `> last_committed_slot`.
    - Reconfiguration commands (`ReconfigureJoint`, `ReconfigureFinalize`) act as **pipeline barriers**: leader drains all in-flight slots `< reconfig_slot` before issuing `Accept` for the reconfiguration slot, and waits for it to commit before opening the next pipeline window under the new `VoterConfig`.
    - Contention / ballot bump recovery: Phase 1 `Prepare { from_slot, ballot }` returns all accepted entries `>= from_slot` in one `Promise` (standard Multi-Paxos Phase 1b) so leader failover recovers the entire pipeline window in 1 RTT!
    - Randomized/jittered backoff (via driver-provided deterministic RNG seed / jitter hint) to eliminate deterministic `16 + 8*rank` livelock.
  - **Quorum `ReadIndex` (default linearizable read, 0 WAL writes, 0 `fsync`):**
    - Add `Event::ReadIndex(ReadId)` -> `Message::ReadHeartbeat { ballot, read_id, commit_index }` -> `Message::ReadHeartbeatAck { ballot, read_id }` -> `Action::ReadReady { read_id, at_slot }`.
    - Leader records `read_index = max(committed_slot, noop_slot_in_current_ballot)`, confirms leadership with a quorum of `ReadHeartbeatAck` (pure in-memory check `disk.promised <= ballot`, zero disk I/O!), waits until local state machine applies `at_slot`, and releases all batched read waiters!
    - Optional **`LeaderLease`** (`ReplicaConfig::leader_lease_ticks: Option<u64>`, default `None`): when enabled and `now < lease_valid_until`, leader serves `ReadReady` locally in 0 RTT (strictly bounded by `lease < probe_timeout / 2` and verified under clock skew + VM pause in Phase 6 DST).
  - **Non-blocking liveness probes:** decouple `probes` state from `Replica::busy()` so probing one dead owner never stalls consensus on other keys in the shard!
  - **Streaming snapshot protocol hooks:** replace monolithic `Message::InstallSnapshot(PartitionSnapshot)` with cursor/chunk-based `InstallSnapshotChunk { snapshot_id, base_slot, config_version, config, offset, data, is_last }` so `#![no_std]` core never requires cloning an entire multi-GB state machine into RAM.
  - **All-or-nothing intra-shard `Command::AtomicBatch(Vec<Command>)`:** validate preconditions across all sub-commands against a shadow/overlay or two-pass validator so either all commit or all reject atomically (supports strictly serializable multi-account double-entry transfers within a shard, verified by Elle in Phase 6).

### 2.2 `relega-cluster-net`: Binary Wire v3, Rolling-Upgrade Negotiation, Leader Forwarding & Shared Disk Pool
- **Binary Wire v3 (`crates/cluster-net/src/wire.rs`):**
  - Bump `WIRE_VERSION = 3` (alongside `IMAGE_VERSION = 3`, `WAL_VERSION = 3`, `PACKET_VERSION = 3`).
  - Replace `serde_json` in `encode_frame` / `read_frame` with compact binary encoding (length-prefixed raw bytes for payloads, fixed integer headers, CRC32 option on header/body) — eliminating 4× JSON `Vec<u8>` expansion.
  - Add **`min_supported_version`, `max_supported_version`, and `capabilities: u64` bitmask** to `WireFrame::Hello` and `WireFrame::JoinAck` so future `v3 <-> v4` rolling upgrades negotiate the common protocol version cleanly; decouple `Hello` acceptance from static `NodeConfig.config_version` (use `cluster_id` + protocol version range, and reconcile per-shard `config_version` monotonically via `JoinAck`/gossip).
  - **Priority peer lanes & write coalescing:** split per-peer outbound path into two bounded queues (`control_tx` for Paxos consensus + ReadIndex + SWIM, and `bulk_tx` for `InstallSnapshotChunk` + large RPCs) drained by a single `BufWriter`-coalesced peer writer that strictly prioritizes `control_tx` and batches multiple ready frames before a single `flush().await`.
  - Remove per-`Action::Send` `tokio::spawn` in `dispatch_send_action`: send directly into bounded non-blocking queues (or loopback `VecDeque` inside the shard task) to eliminate task churn and prevent same-peer frame reordering.
- **Leader forwarding & idle sync cleanup:**
  - Track `known_leader: Option<NodeId>` per shard (updated from `steady_leader`, `Learn`, `Accept`, and gossip hints).
  - `ClusterNode::propose` and `call_voter_rpc` forward directly to `known_leader` (falling back to local/other voters on timeout or `NotLeader(hint)` hint) — eliminating multi-voter dueling proposers!
  - Propagate caller `deadline_ms` inside `RpcBody::Propose` / `ReadChat` instead of hardcoding 3 seconds on the server, and apply `timeout(deadline, ...)` around channel sends too.
  - Replace idle `BackgroundBarrier` (which wrote useless WAL slots) with lightweight `Sync` / leader `ReadHeartbeat`.
  - Wire `read_chat_quorum` and `cluster-telegram` `/healthz` through `ReadIndex` (0 WAL writes, 0 `fsync`).
- **Shared Disk Group-Commit Pool (`crates/cluster-net/src/disk.rs`):**
  - Replace 1 permanent `spawn_blocking` thread per shard with a configurable **bounded I/O worker pool** (e.g., `disk_writer_threads = min(num_cpus, 4)`, mapping `shard % disk_writer_threads`) that drains all pending `PersistJob`s queued for a shard (and across shards on the same worker) into a single batched `write_all` + `fdatasync` group commit!
- **DI Abstractions for Level 3 DST (`PeerTransport` & `ClusterFs`):**
  - Extract clean trait seams `PeerTransport` (default `TokioTcpTransport`) and `ClusterFs` (default `StdClusterFs`) injected via `NodeConfig` builder methods with zero `cfg(test)` branching.

### Phase 2 Exit Gate
- Pipelined Multi-Paxos (`window = 32`), `ReadIndex`, opt-in `LeaderLease`, leader forwarding, binary wire v3, priority lanes, and shared disk group-commit pool all pass unit + live multi-voter tests.
- `read_chat_quorum` executes `0` WAL appends and `0` `fsync` calls (verified by disk counter assertions).
- Preliminary benchmark confirms `>= 3×` throughput uplift over Phase 0 baseline and `<= 15%` degradation under 3-voter concurrent writes.
- `just check`, `cargo relega graph`, `cargo deny check`, and ESP32 builds remain green.

---

## Phase 3 (Stage 2.4 + Stage 3.1) — Bifrost `relega-cluster-store` (`redb`), `ClusterDurableHost`, `OmniRuntime`/`relega-agent` & Durable Sagas

**Objective:** Unify Relega's two durability worlds via a new pure-Rust `crates/cluster-store` crate backed by `redb`, remove the 16 MiB shard ceiling, and connect `OmniRuntime`, `relega-agent`, `GraphRunner`, and cross-shard Sagas directly onto the replicated cluster.

### 3.1 New Crate: `crates/cluster-store` (`relega-cluster-store`)
- Add `crates/cluster-store` to workspace `Cargo.toml`, `xtask/src/graph.rs` (`Build::ClusterStore`, keeping `Build::ClusterNet` completely free of `redb` and `relega-storage`), and `scripts/publish.sh` (topological Tier 5, right after `relega-cluster-net` and `relega-storage`, total 46 publishable crates).
- Dependencies: `relega-cluster`, `relega-cluster-net`, `relega-core`, `relega-storage`, `redb` (pure Rust `MIT OR Apache-2.0`, `StorageBackend` trait enabled), `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`.
- **Materialized `redb` State Engine (`RedbShardStore`):**
  - Deterministically consumes committed `LogReplica` entries (`slot`, `DurableLogCommand`) and applies them in a single `redb::WriteTransaction` alongside `meta.applied_slot` (idempotent on restart: replay log tail from `applied_slot + 1`).
  - Tables in `redb`: `meta`, `actors`, `inbox`, `receipts` (+ secondary expiry/slot index for O(k) auto-pruning!), `outbox` (including replicated `Claimed`/`Unknown`/`Delivered` states), `dead_letters`, `streams`, `stream_meta`, `stream_checkpoints`, `subscriptions` (+ shared durable `sub_inflight` table!), `timers` (+ `(active, next_run_ms)` index), `domain_ops` (+ expiry index), `awakeables`, `dirty_keys` (indexed set of addresses with pending inbox, ready outbox, or due timers!).
  - **Streaming MVCC `InstallSnapshot`:** on compaction or lagging-follower catch-up, opens a `redb::ReadTransaction` MVCC snapshot at `applied_slot` and streams table key-value chunks directly over `InstallSnapshotChunk` — **zero RAM cloning, zero 16 MiB limit** (tested with >50 MiB shard state and 50,000+ keys!).
  - **Automatic background retention pruning:** proposes deterministic batched `PruneExpired` log entries for completed `receipts`, delivered `outbox`, `committed` replies, expired `domain_ops`, and inactive timers.
  - **Pluggable `StorageBackend`:** exposes `RedbShardStore::open_with_backend(Arc<dyn redb::StorageBackend>)` so Level 3 DST plugs in `ClusterFs` with page-cache crash injection seamlessly.

### 3.2 `ClusterDurableHost: DurableHost` & Dirty-Key Worker Discovery
- Implement all 37 `relega_storage::DurableHost` methods on `ClusterDurableHost`:
  - `Tx1` (`admit`): routes by `ShardRouter` -> proposes `DurableLogCommand::Admit` -> linearizable commit.
  - `Tx2` (`complete_turn` / `complete_turn_guarded`): proposes `DurableLogCommand::CompleteTurn` fenced by `owner_epoch` and optional `StreamRevisionGuard`, atomically updating actor snapshot, cursor, outbox, fact streams, `domain_ops`, and `ScheduleOp`s in one replicated slot + one `redb` write transaction.
  - Read queries (`load_actor`, `peek_inbox`, `poll_subscription`, `load_replay_snapshot`, `durable_diagnostics`): served via `ReadIndex` (or opt-in `LeaderLease`) straight from `redb` MVCC read transactions (0 WAL writes!).
  - Outbox claiming & reconciliation: non-idempotent (`idempotent == false`) claims go through consensus (`ClaimIntent`), idempotent (`idempotent == true`) claims use 0-RTT fast path, `Unknown` state is replicated cluster-wide, `Delivered` records are pruned on configurable retention.
  - **HRW Dirty-Key Discovery & Worker Loop (`ClusterWorkerPool`):** exposes `watch_dirty_keys(shard)` / `poll_dirty_keys(shard, hrw_filter)` so non-voting workers automatically claim, execute, and drain actors assigned to them by HRW without manual per-key orchestration.

### 3.3 Real Integration: `OmniRuntime`, `relega-agent`, `GraphRunner` & Cross-Shard Durable Sagas
- **`crates/omni/src/runtime.rs`:** Replace the no-op `OmniRuntime::with_cluster` stub with real `ClusterDurableHost` backing (canonical `OmniKey` routing, cross-node `/link <code>` migration, durable coalesced streaming, live failover).
- **`crates/agent/` (`DurableAgentRunner`, `GraphRunner`):** Add integration tests proving a multi-step `ReAct` + HITL approval + `Parallel`/`MapReduce` graph survives live voter crash & worker `SIGKILL` failover onto another node via `ClusterDurableHost` with zero duplicate LLM calls or non-idempotent tool invocations.
- **Cross-Shard Orchestrated Durable Saga (`relega_cluster_store::saga`):**
  - Built over `ClusterDurableHost` (`StepJournal` + `Awakeable` + deterministic idempotency keys + replicated timeout schedules).
  - Implements TigerBeetle-inspired **Two-Phase Holds (`Reserve -> Confirm / Compensate`)** for cross-shard workflows (e.g., double-entry ledger transfer between Account A on Shard 1 and Account B on Shard 2, with automatic compensation on rejection or timeout).
  - Pair with intra-shard `Command::AtomicBatch` example + test for same-shard double-entry transfers.

### Phase 3 Exit Gate
- `ClusterDurableHost` passes the full `relega-storage` `DurableHost` conformance & durability suite (plus streaming >50 MiB `InstallSnapshot` test).
- Real end-to-end tests pass for: `OmniRuntime` on 3-voter cluster, `DurableAgentRunner` + `GraphRunner` mid-turn failover, intra-shard `AtomicBatch` double-entry transfer, and cross-shard `DurableSaga` transfer + compensation under node crash.
- `just check`, `cargo relega graph`, `cargo deny check`, and ESP32 builds pass.

---

## Phase 4 (Stage 3.2 + DB Track) — Kubernetes Production Ops, Hot mTLS Rotation & `Postgres`/`Redis`/`SQLite` Hardening

**Objective:** Make the Kubernetes Helm kit genuinely bootable and operable with zero downtime, and close all production scalability defects found in the DB-backed `DurableHost` crates.

### 4.1 Production Cluster Bootstrap, Hot mTLS Rotation & Graceful Drain
- **Cluster Env & PEM Loader (`crates/cluster-net/src/config.rs`):**
  - Parse `RELEGA_CLUSTER_ID`, `RELEGA_CLUSTER_LISTEN`, `RELEGA_CLUSTER_SEEDS`, `RELEGA_CLUSTER_DNS_REFRESH_SECS`, `RELEGA_CLUSTER_STARTUP_RETRIES`, `RELEGA_TLS_CA_CERT`, `RELEGA_TLS_NODE_CERT`, `RELEGA_TLS_NODE_KEY`, and derive `NodeId` deterministically from `POD_NAME` ordinal (`<prefix>-0 -> 1`, `<prefix>-1 -> 2`, ...) when `RELEGA_NODE_ID` is unset.
  - Add PEM-to-DER loader (pure Rust, zero C/FFI via `rustls-pemfile` or tiny pure-Rust base64 PEM decoder).
- **Hot mTLS Cert & CA Rotation (`crates/cluster-net/src/tls.rs`):**
  - Implement `ReloadableTlsMaterial` backed by `Arc<RwLock<...>>` + `rustls::server::ResolvesServerCert` and `rustls::client::ResolvesClientCert` + dynamic client-cert verifier reloading CA bundle from disk on file mtime/SIGHUP/periodic refresh without restarting the process.
  - Test live cert & CA rotation with zero dropped consensus proposals.
- **Working Graceful Drain (`preStop`):**
  - Upgrade `POST /_relega/cluster/drain` (`relega-inspect` + `ClusterNode::graceful_drain`) to:
    1. Mark `self` as `PeerState::Draining` and flush SWIM gossip to peers.
    2. Transfer steady-state leadership off this node for hosted shards (`TransferLeadership` message).
    3. Await in-flight turns and execute live `handoff` for all actors owned by this node onto healthy HRW peers.
    4. Return HTTP `200 OK` only once owned active actors reach `0` (or bounded `drain_timeout` elapses with structured drain report).
- **Helm Chart & Docker Compose Fixes (`deploy/`):**
  - Update `deploy/helm/relega/templates/statefulset.yaml` and `values.yaml` for per-pod mTLS certificates (support cert-manager CSI driver / per-ordinal Secret template + initContainer or mounted cert directory, no shared `node.pem`!).
  - Add a real cluster-enabled reference binary / profile in `deploy/Dockerfile` and `deploy/docker-compose.yml` (fixing Valkey `--appendfsync always` option or documenting `appendfsync everysec` honestly).
  - Run `helm lint deploy/helm/relega` and `helm template` validation in tests/CI.

### 4.2 Dedicated Database `DurableHost` Hardening Track
- **`crates/postgres/src/durable.rs`:**
  - Add secondary indexes in `build_durable_ddl`: `{p}_receipts(status, expires_at_ms)`, `{p}_outbox(status, address, seq, idx)`, `{p}_timers(active, next_run_ms)`, `{p}_inbox(exhausted, address, seq)`.
  - Fix `list_actor_addresses` to use index-friendly `address >= $1 AND address < $2` (or `LIKE $1 || '%' ESCAPE '\'` with `text_pattern_ops`) instead of `left(address, ...)`.
  - Add `rcpt` advisory lock in `admit_due_msg5`.
  - Move `SubInFlightTracker` into a durable PostgreSQL table (`{p}_sub_inflight` with lease expiry) so multiple workers share `max_in_flight` limits safely.
  - Wrap `durable_diagnostics` in a single `REPEATABLE READ` read-only transaction with indexed queries; make connection pool size configurable (remove hardcoded `12`); replace silent `u64_to_i64` clamping with explicit overflow error.
  - Add outbox, `domain_ops`, and inactive-timer pruning methods to `DurableHost` trait (implemented across Memory, SQLite, Postgres, Redis, and Cluster!).
- **`crates/redis/src/durable.rs`:**
  - Replace global `HKEYS rcpt_exp` in `LUA_PRUNE_RECEIPTS` with a sorted set (`ZRANGEBYSCORE ... LIMIT 0 batch`) for bounded O(log N + batch) pruning.
  - Replace 6-RPC `load_schedule_inner` and 6N+1 `list_pending_schedules` with single atomic Lua scripts; fix `load_checkpoints` to NOT fetch the entire event stream; fix `outbox_addrs` cleanup + delivered-outbox pruning so `durable_diagnostics` stays O(active); move `SubInFlightTracker` into Redis hashes/ZSETs for multi-worker sharing; document/expose configurable `AdmissionLevel` matching actual `appendfsync` config (defaulting honestly to `AdmissionLevel::ReplicatedMemory` / configurable `LocalDisk` when `appendfsync always` is confirmed).
- **`crates/sqlite/src/durable.rs` & `async_durable.rs`:**
  - Add the same secondary indexes and pruning methods; cap `AsyncSqliteDurableHost::WriterQueue` with explicit `max_pending_writes` backpressure (`StorageError::Overloaded`); document/warn on sync `SqliteDurableHost` inside Tokio and recommend `AsyncSqliteDurableHost`.

### Phase 4 Exit Gate
- Hot mTLS rotation, `RELEGA_CLUSTER_*` env bootstrap, `preStop` real actor handoff drain, and `helm lint` all pass.
- Postgres 17 / Redis 7.4 / Valkey 8 / SQLite conformance + new multi-worker subscription, pruning, and index-plan (`EXPLAIN`) tests pass (`cargo relega test backends`).

---

## Phase 5 (Stage 4 / P2) — Metadata Control Plane, Online Shard Split/Merge & Cluster Auto-Migration

**Objective:** Remove static shard limits (`u8` fixed at boot) and local-only auto-migration thrashing so clusters scale horizontally online.

### 5.1 Metadata Shard (Shard 0) & Routing Epochs
- Upgrade `ShardId` from `usize`/`u8` to **`u32`** with **`ShardEpoch(u64)`** stored in a dedicated **Metadata Shard (Shard 0)** replicated via `LogReplica` + `RedbShardStore`.
- Metadata state machine tracks:
  - `ShardDescriptor { shard_id: u32, epoch: u64, key_range: (Vec<u8>, Vec<u8>), voters: Vec<NodeId>, state: Active | Splitting { child_id, split_key } | Migrating | Merging { sibling_id } }`.
  - Dynamic runtime shard lifecycle on `ClusterNode`: `add_shard_runtime(desc)` / `remove_shard_runtime(shard_id)` (no restart required).
  - Every data-shard `Propose` and `ReadIndex` checks `expected_shard_epoch`; stale clients receive `ClusterError::ShardMoved { shard, epoch, hint_voters }`, refresh metadata automatically, and retry cleanly.

### 5.2 Two-Phase Online Shard Split & Merge
- **Split (`Shard A [lo, hi)` -> `A [lo, mid)` + `B [mid, hi)`):**
  1. Metadata Shard commits `BeginSplit(A, B, mid)` -> bumps `A.epoch` to `Splitting`.
  2. Shard B boots as a new consensus group, receives streaming `redb` MVCC snapshot of `[mid, hi)` from A + tails A's log delta up to `cutover_slot`.
  3. Metadata Shard commits `CommitSplit(A, B, mid, cutover_slot)` -> A fences `[mid, hi)` with `ShardMoved(B)`, B begins serving `[mid, hi)`, and A asynchronously prunes `[mid, hi)` from its `redb`.
- **Merge (`A` + `B` -> `A`):** symmetric two-phase quiesce + MVCC transfer + metadata cutover.

### 5.3 Cluster-Coordinated `AutoMigrationController`
- Move migration cooldowns, active-migration leases, and HRW home tracking into replicated metadata / shard state (fixing multi-node ping-pong).
- Guard `run_reserved_transaction` with drop/abort safety: on `Command::Activate` failure or future cancellation after `Command::Drain`, spawn bounded background cleanup proposing `Command::Abort` and releasing the remote `HandoffReservation` so keys never stick in `Draining`.
- Tune production-safe defaults (`sustained_window = 5s`, `cooldown = 30s`, `move_back_calm_window = 15s`, configurable).

### Phase 5 Exit Gate
- Live 5-node test splits a busy shard under concurrent reads/writes and cross-shard Sagas with **0 lost updates, 0 duplicate receipts, and full Porcupine linearizability** across the split boundary!
- Multi-node `AutoMigrationController` cancellation & overload tests pass with zero ping-pong and zero chats stuck in `Draining`.

---

## Phase 6 (Verification Levels 1–5) — TLA+ Trace Refinement, VOPR DST, `turmoil` + `ClusterFs`, Multi-Process Jepsen/Elle & Honest Benchmarks

> Note: Levels 1, 2, and 3 SHOULD be built incrementally alongside Phases 1–5 (so bugs are caught immediately), and Phase 6 finalizes the complete five-level verification suite, CI workflows, and SLO sign-off!

### Level 1 — TLA+ Model Repair & Automated Trace Refinement (`specs/tla/`, `xtask/src/tla.rs`)
- Update `RelegaConsensus.tla` / `.cfg`: model pipelined `window > 1`, `SendSteadyAccept`, `ReadIndex`, `ProposalId`, and `MaxSlot = 3, MaxBallot = 2` without message starvation; verify both safety invariants AND `WF_vars` liveness (without `-deadlock`).
- Update `RelegaReconfigCompaction.tla`: keep monotonic `diskPromised`, include `steadyBallot` + pipeline barrier across Joint Consensus, allow client operations during `Joint`, and verify `MaxCrashes = 2` in 5-voter configs.
- Update `RelegaOwnershipHandoff.tla`: model consensus-replicated delivery claims, `DeliveryOutcome::Rejected` release, `Unknown` blocking across node failover, and `Exhausted` / `DeadLetterHead`.
- **Automated `TraceSpec` refinement:** add opt-in NDJSON transition tracing in `relega-cluster` tests and a `RelegaConsensusTrace.tla` / `RelegaOwnershipTrace.tla` validator run by `cargo relega tla --trace`.
- Upgrade `xtask/src/tla.rs` to auto-download/cache pinned `tla2tools.jar` (verified by SHA-256) when `TLA2TOOLS_JAR` is unset, so `cargo relega tla` works out of the box on macOS and in GitHub Actions.

### Level 2 — VOPR-Grade Protocol-Aware DST (`crates/cluster/tests/dst_chaos.rs` + `xtask` soak runner)
- Upgrade `crates/cluster/src/sim.rs`:
  - Directional link matrix `link_state[from][to]` (asymmetric drops, non-transitive partitions, per-link latency/jitter/reordering).
  - Storage fault controls: `delay_write(1..40 ticks)`, `corrupt_tail`, crash strictly between `.snap` replace and `.wal` reset, partial write failure.
  - Per-node independent clocks (`clock_drift_ppm`, clock jumps, 50–200 tick VM/GC freezes without crash).
- Upgrade workload generator & oracles:
  - Full mix: `Admit` (duplicates + conflicts), `Claim`/`Begin`/`Finish`/`Fail`/`Ack`, `ClaimIntent`/`ReleaseIntentClaim`/`MarkIntentUnknown`/`ReconcileIntent`, `DeadLetterHead`/`ResetAttempts`, `AtomicBatch`, `Drain`/`Activate`/`Abort`/`Recover`, `PruneReceipts`, `Compact`, `ReadIndex`, `LeaderLease` (with clock drift), and chained reconfigs `3->5->3->3` with 2-of-5 simultaneous crashes.
  - Incremental **Porcupine** linearizability oracle verifying EVERY `Action::Applied { local: true }` and `Action::ReadReady`.
  - Bounded-memory invariant (`waiting`, `probes.pings`, `receipts`, `outbox`, `dead_letters`) and post-heal finite-tick liveness/convergence assertion.
  - Fix the BFS model checker (remove 800-state truncation on core small-model checks, deliver messages while writes are pending, include timers and restarts).
  - Add deterministic **seed minimizer / shrinker** printing minimal repro commands on failure.
  - Budgets: `256` seeds in PR CI (`RELEGA_DST_SEEDS=256`), `10_000+` seeds in nightly CI.

### Level 3 — Deterministic Network & Crash-FS Simulation (`turmoil` + `ClusterFs`)
- Add `turmoil` (`MIT`, dev-dependency in `crates/cluster-net` & `crates/cluster-store`) + **`ClusterFs`** implementing `redb::StorageBackend` and `ClusterFs` WAL trait with an explicit **page-cache + `fsync` barrier model** (unflushed writes can be reordered, zero-filled, or dropped on simulated power loss!).
- Deterministic single-threaded seeded chaos tests exercising real `ClusterNode`, `RedbShardStore`, `ClusterDurableHost`, SWIM, mTLS, chunked `InstallSnapshot`, `ExternalDeliveryWorker`, `AutoMigrationController`, DNS IP churn, and online shard split — running identically on **macOS and Linux** in `cargo test`.

### Level 4 — Portable Multi-Process Jepsen / Vörtex Harness + Linux Netem/ENOSPC
- Build a dedicated multi-process chaos test harness (`crates/cluster-store/tests/jepsen_vortex.rs` + helper node binary):
  - Spawns **5 real OS voter/worker processes** + independent client driver + external **Mock HTTP/RPC Receiver** (configurable 429 bursts, post-apply response drops, latency spikes, and strict non-idempotent delivery audit ledger).
  - **Portable Nemesis (macOS + Linux):** `SIGKILL`, `SIGSTOP`/`SIGCONT` (2–15 s VM freeze), built-in Rust **TCP Fault Proxy** (5–20% packet loss, reorder, 50–300 ms jitter, one-way cuts, half-open slowloris stalls), and live shard reconfig / split / drain / mTLS cert rotation.
  - **Linux CI/Docker Nemesis extension (`scripts/jepsen-linux.sh`):** adds `tc netem`, `iptables` asymmetric drops, and small `tmpfs` `ENOSPC` disk-full injection verifying `StorageFailed -> Halted` safety and clean recovery after freeing space.
  - **Scalable Verifiers:** full **Porcupine** linearizability checker (component splitting + bitmask DP handling thousands of ops in milliseconds) + **Elle** transactional serializability checker (cycle detection on intra-shard `AtomicBatch` & double-entry ledger histories) + external mock-receiver audit asserting **0 duplicate non-idempotent deliveries** across `SIGKILL` failovers.

### Level 5 — Honest Production Benchmarks & Soak Suite (`crates/cluster-net/tests/cluster_bench.rs` + `cluster-store`)
Replace in-memory-only synthetic loops with real multi-node mTLS + `fsync` + `redb` benchmarks measuring:
1. **Steady-state throughput & tail latency** (`p50`/`p95`/`p99`/`p99.9`) for 3 and 5 voters across 1, 16, 64, and 256 shards.
2. **Multi-voter write contention** (clients writing concurrently to all 3 voters).
3. **Read-heavy 90% read / 10% write** (`ReadIndex` vs `LeaderLease` vs v0.3 `Barrier`, asserting 0 WAL writes & 0 `fsync` on reads).
4. **Compaction & streaming `InstallSnapshot` latency impact** (`p99` client latency while compacting and catching up a fresh voter with 50,000 keys / >50 MiB state).
5. **Soak test** (`RELEGA_SOAK_SECS=600` local 10-min gate; `RELEGA_SOAK_SECS=14400` 4-hour nightly gate) under background fault injection, tracking RSS, open FDs, `.wal`/`.snap`/`redb` disk bytes, and latency drift.

### Phase 6 SLO Acceptance Gates (Must ALL Pass)
| Metric | Required Gate |
| :--- | :--- |
| Steady-state 3-voter commit throughput vs v0.3 baseline | `>= 3.0×` |
| `ReadIndex` latency on loopback | `p99 < 5 ms`, `0` WAL writes, `0` `fsync` on reads |
| Multi-voter concurrent write degradation (3 voters vs 1 voter) | `<= 15%` |
| TLA+ safety, liveness & NDJSON `TraceSpec` | `0` violations |
| VOPR DST (`256` PR / `10,000` nightly seeds) | `0` failures, `0` unbounded queues |
| `turmoil` + `ClusterFs` deterministic suite | `0` failures on macOS & Linux |
| Multi-process Jepsen (Porcupine + Elle + mock receiver) | `0` linearizability, serializability, or non-idempotent duplicate violations |
| Soak test (10 min local / 4 hr nightly) | `0` unbounded RSS, FD, or disk growth |

---

## Phase 7 — Release Hygiene (`0.4.0`), CI Workflows, ADRs & Bilingual EN/RU Docs

1. Bump all workspace crates to `0.4.0` (46 publishable crates including `relega-cluster-store`); verify `./scripts/publish.sh --list` and `--dry-run`.
2. Update `.github/workflows/ci.yml` (add fast TLA+ check, 256-seed DST, `turmoil` suite, `helm lint`, and `relega-cluster-store` checks) and create `.github/workflows/distributed-nightly.yml` (deep TLA+ + TraceSpec, 10k-seed VOPR DST, Linux Docker multi-process Jepsen with `tc netem` + `tmpfs ENOSPC`, and 4-hour soak + honest benchmarks).
3. Promote `docs/decisions/proposed/architecture/v040-bifrost-distributed-production.md` to `docs/decisions/accepted/architecture/` in present tense per `decision-records`, updating `docs/decisions/README.md`.
4. Update `CHANGELOG.md`, `README.md`, `llms.txt`, crate `README.md`s (`cluster`, `cluster-net`, `cluster-store`, `storage`, `postgres`, `redis`, `sqlite`), and bilingual EN/RU Starlight documentation (`website/src/content/docs/`) + build verification (`just book`).
5. Final full workspace verification: `just check`, `cargo relega graph`, `cargo deny check`, `cargo relega tla`, ESP32 cross-builds, `helm lint`, and recorded Phase 6 benchmark/soak report.
