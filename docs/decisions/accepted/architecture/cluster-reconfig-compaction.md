# Joint Consensus Reconfiguration and Consensus-Log Compaction

**Status — accepted and implemented in `relega-cluster` and `relega-cluster-net`.** [All decisions](../../README.md) · [Sans-I/O cluster core](cluster-core.md) · [Networked mode spec](../../proposed/architecture/distributed-chats.md) · [Cluster guide](../../../cluster.md)

## Problem

The initial replicated partition prototype fixed each partition to a static three-voter set and kept the entire consensus log in memory and on disk. Production clusters need two capabilities that a [domain event-sourcing checkpoint](../../../storage.md#8-event-sourcing-and-safe-two-phase-compaction) cannot provide on its own:

1. **Voter replacement and scaling (`Reconfigure`):** replacing a failed voter (`3 -> 3`), growing quorum size (`3 -> 5`), or shrinking (`5 -> 3`) without ever allowing two disjoint majorities to choose conflicting commands for the same slot.
2. **Bounded consensus-log compaction:** truncating decided log prefixes while preserving every protocol invariant — monotonic ballot `counter`, `promised` and `accepted` votes, active admission tickets, owner epochs, pending inboxes, and pending outbox intents — and catching up lagging or newly joining voters safely.

## Decision

### 1. Two-Commit Joint Consensus (`Single(old) -> Joint { old, new } -> Single(new)`)

Instead of single-commit Lamport Section 2.3 membership changes (which require external snapshot barrier orchestration before slot `s + 1`), voter membership transitions occur strictly through two ordered consensus slots in [`VoterConfig`](../../../../crates/cluster/src/protocol.rs):

1. **`Command::ReconfigureJoint { new_voters }`:** committed by a majority of `old`. Once applied, `config_version` increments and every subsequent slot requires a **dual majority** (a majority of `old` **and** a majority of `new`).
2. **`Command::ReconfigureFinalize`:** committed under the dual majority of `Joint { old, new }`. Once applied, `config_version` increments again and membership becomes `Single(new)`. Evicted `old \ new` members stop voting (`!can_vote()`) and reject proposal RPCs immediately with `"not_voter"` so workers fail over and refresh per-shard voter views propagated via SWIM gossip.

Because every `old` majority intersects every `Joint` quorum and every `Joint` quorum intersects every `new` majority, two disjoint majorities can never coexist across a transition. If the old majority is lost before `ReconfigureJoint` commits, the cluster refuses to auto-form a replacement quorum.

### 2. Separate Consensus-Log Compaction and Authenticated `InstallSnapshot`

Log compaction runs independently of [domain event-sourcing checkpoints](../../../storage.md#8-event-sourcing-and-safe-two-phase-compaction) via `Event::Compact(up_to_slot)` / `ClusterNode::compact_shard`:

- **Full `PartitionSnapshot`:** captures `base_slot`, `config_version`, `VoterConfig`, and the complete `Machine` state (active chat states, owner epochs, in-flight turn permits, inboxes, outbox intents, and retained admission tickets).
- **Voting metadata preserved:** `Replica::compact` and `Replica::install_snapshot` preserve the replica's local monotonic ballot `counter`, active `promised`, and active `accepted` slot votes on disk (`fsync` + atomic rename) before releasing replies.
- **Chunked wire transfer with strict bounds and authentication:** snapshots exceeding one wire frame are split into `WireFrame::ReplicaPacketChunk` frames sized strictly inside `max_frame_bytes` and reassembled under per-peer, aggregate-byte, and TTL caps with oldest-first eviction. Both the transport driver (`NodeRole::Worker` blocked from consensus packets) and `Replica::handle` / `Replica::install_snapshot` enforce voter membership (`self.machine.config().is_member(from)`), `snapshot.config.is_member(from)`, monotonic `config_version`, and `base_slot < u64::MAX`, preventing non-voting workers or evicted peers from forging snapshots.
- **Disk identity & version safety:** `IMAGE_VERSION`, `PACKET_VERSION`, and `WIRE_VERSION` are versioned together (`v2`). `DiskReplicaStore::open` enforces `ConfigMismatch` unless an actual reconfiguration is recorded in the persisted image, validates voter lists before bootstrap, and checks symmetric max-image size bounds on both persist and reopen.

## Alternatives Considered

**Lamport Section 2.3 single-commit `Reconfigure`.** Requires pausing slot `s + 1` until an out-of-band barrier proves a majority of `new` persisted the snapshot through `s`. Two-commit Joint Consensus reuses the existing multi-slot Paxos path and proves quorum overlap directly inside the log.

**Truncating the consensus log using domain event-sourcing checkpoints.** A domain checkpoint omits ballot promises, accepted votes, admission tickets, owner epochs, and pending outbox intents, so it cannot safely restore a voter.

**Allowing any mTLS peer to push higher-`config_version` `InstallSnapshot`.** Lets a compromised or misconfigured non-voting worker or evicted ex-voter hijack cluster membership with a single fabricated frame. Requiring membership in `self.machine.config()` (with joining nodes booting via `Durable::joining(node, old_voters)` and continuing voters serving catch-up) closes this attack surface cleanly.

## Verification

- **TLA+ / TLC (`cargo relega tla`):** [`RelegaReconfigCompaction.tla`](../../../../specs/tla/RelegaReconfigCompaction.tla) verified with 0 violations across `3 -> 3` (`RelegaReconfigCompaction.cfg`), `3 -> 5` (`RelegaReconfigCompaction3to5.cfg`), and `5 -> 3` (`RelegaReconfigCompaction5to3.cfg`) with `MaxSlot = 3` and `MaxBallot = 2` (covering post-finalization decisions, joining-voter proposals, competing ballots, compaction, `InstallSnapshot`, and crashes).
- **Simulator & Live TCP+mTLS:** [`crates/cluster/tests/reconfig_and_compaction.rs`](../../../../crates/cluster/tests/reconfig_and_compaction.rs) and [`crates/cluster-net/tests/reconfig_and_compaction.rs`](../../../../crates/cluster-net/tests/reconfig_and_compaction.rs) verify `3 -> 3`, `3 -> 5`, `5 -> 3`, live evicted-voter non-voting + worker failover, `Joint` dual-majority blocking & restart, chunked `InstallSnapshot` catch-up into a voting joiner, voting metadata (`counter`/`promised`/`accepted`) survival across compaction and OS child-process `abort()` crashes, and rejection of forged worker/evicted-voter `InstallSnapshot` frames.
