# Distributed Actor Execution

[Roadmap](../roadmap.md) · [Simulator](../../crates/cluster/README.md) · [Protocol Proposal](../decisions/proposed/architecture/distributed-chats.md) · [S6. Log](#disk) · [R5. Network](#owners) · [R6. Handoff](#handoff) · [Telegram Ingress](#telegram) · [Load](#load)

**Goal.** Move one stateful agent from machine A to B while it continues to receive events. Its key, state and queue order must survive the move. The application runs the same handlers on either machine. Actors with other keys can stay on A.

The [room counter](../../examples/room/tests/replication.rs) compares local execution with a simulated handoff, retry and replica restart. The [registration test](../../tests/distributed_chats/main.rs) adds a conversation. A asks "Save name Anya?". During handoff, "yes" arrives. On B, `/name` returns Anya. The test uses a local snapshot format and virtual disks, and checks send intents without HTTP calls.

## Scope of the simulator

The [local actor registry](runtime.md#r1) accepts application-defined keys. The [simulator](../../crates/cluster/README.md#entity-partitions-and-delivery) supports numeric entity addresses and Telegram chat addresses. Each partition tracks duplicate commands per entity or duplicate Telegram updates per bot. There is no global receipt lookup. The [WebSocket example](agents.md#a2) still runs in one process. Its reconnect behavior proves that a live owner can outlast a connection.

The [entity-mode test](domains.md#dm3) exercises ordered delivery in simulation. Commit an intent, hand off the room and attempt to acknowledge it from the previous owner. The old epoch is stale. Only the current owner can remove the head intent with its exact sequence and index. Checking a real receiver is a separate [DM4](domains.md#dm4) milestone.

For [A4](agents.md#a4), first version the partition key and receipt format. Route the same conversation through two gateways and retry a message after reconnecting. A matching retry finds the original ticket. Two independent conversations starting at event 1 must each get a turn. Keep the current connection at the gateway while the worker moves. Repeat with two producers using event 1 in the same room. The [producer identity](domains.md#dm1) must survive encoding, retries and routing. A gateway restart must never turn a retry into a new command.

## What Is Reproducible Today

From the repo root, run `cargo relega test cluster`. In `handoff_keeps_accepting_and_preserves_the_order_of_the_inbox`, the inbox holds two events. The sequence number `seq` is assigned by that chat's log.

| Event | Observed Result |
| --- | --- |
| Admit `41 = Anya`, assign A, start turn 1, and request handoff to B | `seq = 1`. Until turn 1 finishes, B cannot take ownership |
| During handoff, admit `55 = yes`, drop the reply, and retry via C | Both return `seq = 2`. Swapping "yes" for "no" under the same ID yields a conflict |
| Submit `13 = /name` before and after turn 1 completes | First the queue is full. Once a slot frees up, it gets `seq = 3`, even though 13 < 55 |
| Activate B with the snapshot after turn 1; drop the activation reply | A cannot abort the completed handoff or start turn 2. B processes 2, then 3 |
| Resubmit event 55 | Returns the original ticket. The log holds three intents in order, including a single "Done" |

Turn 1 completion is intentionally delayed here. On a real testbed, also verify the common case where the user already received the prompt before handoff begins. Count admitted events, committed transitions, and real HTTP calls separately.

<a id="disk"></a>

## S6. From Virtual Disk to Three Processes

**Implemented (`relega-cluster-net`, `s6_disk_and_quorum.rs`).** Three independent TCP+mTLS voters with real `fsync` disk images (`DiskReplicaStore` + CRC32 framing + `DiskCrashPoint` real OS child-process crash matrix). The public protocol API stays [synchronous Sans-I/O](../architecture.md#cluster). The driver owns networking, timers, and disk I/O. [SQLite for a local bot](storage.md#s7) is not required here.

| Order | What to Add | How to Verify |
| --- | --- | --- |
| 1. Data format | Version the [replica image and packets](../../crates/cluster/src/protocol.rs). Persist trio membership, identity, receipt scope, limits, log, counter, promise, and accepted value. Separate the protocol version from the agent state version | Kill a replica between accepting a value and announcing the decision. Reopen in a new process with a new `boot_id`. A corrupted or foreign image never turns into an empty voting replica |
| 2. Single real disk | Implement the [driver contract](../../crates/cluster/README.md#driver). Return `Persisted` only after durable write. On an indeterminate outcome, stop the replica and re-read from disk | Kill the process before write, after write, and before notification. Test a full disk, expired timer, and stale acknowledgment from a previous run |
| 3. Three processes | Implement [versioned frames over TCP with mutual TLS](../decisions/proposed/architecture/distributed-chats.md#wire) on Tokio. Check sender, partition and configuration. Each process has its own disk. Reach quorum on two replicas and stop the proposer before broadcasting the decision | Reproduce the [nine pair combinations](../../crates/cluster/tests/network.rs). Drop the owner notification. Without new traffic, sync and barrier recover the chosen command and wake the worker |
| 4. Recovery under load | Bound admission and reserve room for finishing turns and control commands. Bring back a lagging replica and compare output with an uninterrupted run | Record `Admit`, `Begin`, and `Finish` latency, bytes per event, and catch-up time. Overflowing one chat does not block another from finishing |

**Acceptance for [S6](storage.md#s6).** Admission success means a quorum committed the command with result `Admitted(seq)`. An applied rejection also occupies a log slot. A timeout while waiting for quorum gives the caller `Unknown` until the original request is resolved. After recovery, every admitted sequence number shows either a queued input or a completely committed result.

<a id="owners"></a>

## R5. Leaderless Network and Single Owner

**Implemented (`relega-cluster-net`, `r5_r6_network_and_handoff.rs`).** End-to-end verification covers [S6](#disk) and [R1](runtime.md#r1) over live TCP+mTLS with SWIM discovery, SHA-256 HRW placement, and non-voting worker probes.

1. **Agree on the key.** Give the application's actor key a stable namespace and encoding. Version the selection rule across all entry points. Submitting the same event through two nodes must yield one partition and ticket. Verify this with [stream IDs](../../crates/tokio/tests/events.rs) and WebSocket conversation IDs. For Telegram, scope the [session key](../../crates/core/src/session.rs) by bot and cover separate forms, a shared chat, a topic and two bots sharing identical chat IDs. Verify the reply target separately.
2. **Discover peers.** Test fragmented and coalesced frames, truncated bodies, oversize declarations and a sender whose certificate identifies a different node. Invalid input must never reach the replica. Walk through [peer discovery](../decisions/proposed/architecture/distributed-chats.md#discovery) via different seed addresses. Shut down A, join D through B, and discover C. If all seeds are unreachable, a new node waits. Foreign clusters, identity collisions, and incompatible versions are rejected.
3. **Assign the owner.** Verify [candidate ranking](../decisions/proposed/architecture/distributed-chats.md#placement) under differing peer lists. On concurrent first messages through B and C, the log commits a single `Claim`. While A is partitioned from the majority, it cannot gain rights to a new turn.
4. **Separate worker and replica roles.** Currently [liveness probes](../../crates/cluster/src/replica/probes.rs) assume the owner lives inside the trio. Let D execute a turn without voting rights, stop D, and recover the chat using A, B, and C. Bring D back with its old lease and a new boot ID; the stale write is rejected.

**Acceptance for [R5](runtime.md#r5).** Losing the first peer does not halt the rest. Membership changes alone leave an actor's owner and voting trio unchanged. Upon quorum loss, new acknowledgments in that partition wait until connectivity returns.

<a id="handoff"></a>

## R6. Handoff and Crash Recovery

**Implemented (`relega-cluster-net`, `r5_r6_network_and_handoff.rs`, `examples/webrooms/src/tests.rs`).** Live multi-process handoff (`Drain` / `Activate` / `Abort` / `Recover`) verified on both neutral streams and browser registration (`A4`). The new owner resumes from the committed snapshot and the queue stays in the same partition. For an in-memory wait without a persisted step, defer planned handoff.

First replay the [local stream test](../../crates/tokio/tests/events.rs) without a chat adapter. Append `a` to stream 1 on A, admit `b` during handoff and append `c` on B. In parallel, append `x` to stream 2 on A. The final states must match the local run (`abc` and `x`), even if the acknowledgment for `b` is lost and the sender retries with the same event ID. Then repeat with [registration](releases.md#registration) to check reply delivery separately.

| Test | Expected Result |
| --- | --- |
| Planned handoff A → B | After `Drain`, the in-flight turn can finish while new events keep arriving. B verifies key, schema, and last completed turn number. After `Activate`, it resumes from the next sequence number. A different actor stays on A |
| B cannot decode session version | `Abort` returns processing rights to A in a new owner epoch. A delayed acceptance from B has no effect even on a subsequent handoff attempt |
| Reply to `Activate` is lost | Reconcile state from the log. A does not resume on timeout alone. After A → B → A, the stale lease from A's first run remains invalid |
| Owner crashes mid-turn | If `Finish` commits first, the successor skips the completed turn. If `Recover` commits first, it replays the input and the stale `Finish` is rejected. Both orders commit exactly one transition |
| Handler fails while node is healthy | Verify `Fail`, retry exhaustion, and failure inspection. The event stays at the head of that actor's queue. Other actors remain available |
| Server accepted `sendMessage`, reply lost | The [send log](../decisions/proposed/architecture/distributed-chats.md#effects) shows one intent with outcome `Unknown`. Sender restart and owner change do not automatically resend the message |

**Acceptance for [R6](runtime.md#r6).** Repeat stopping A and B before and after each [protocol command](../decisions/proposed/architecture/distributed-chats.md#turn). Match the completed turn number, queue, state, and intent IDs against the simulation. Quorum does not guarantee exactly-once execution of an arbitrary external call.

<a id="formal"></a>

## Formal Verification and Distributed Systems Testing

Beyond unit and loopback tests, the consensus and ownership protocols are verified with formal methods and industry-standard distributed systems test suites (`cargo relega tla` and `cargo relega test cluster`):

| Method | Artifacts | What It Proves |
| --- | --- | --- |
| **TLA+ / TLC Model Checking** | [`specs/tla/RelegaConsensus.tla`](../../specs/tla/RelegaConsensus.tla), [`specs/tla/RelegaOwnershipHandoff.tla`](../../specs/tla/RelegaOwnershipHandoff.tla), [`specs/tla/RelegaReconfigCompaction.tla`](../../specs/tla/RelegaReconfigCompaction.tla), [`xtask/src/tla.rs`](../../xtask/src/tla.rs) | Exhaustive TLC model checking (0 errors across >105M states, including 8.82M states across dedicated `3->3`, `3->5`, and `5->3` configs with `MaxSlot=3`, `MaxBallot=2`): Paxos Agreement, LogConsistency, MonotonicBallot, PersistedVoteIntegrity, Ownership AtMostOneOwner/EpochMonotonicity/SequenceContiguity/AtMostOneDelivery/StaleEpochSafety, plus Joint Consensus `Reconfigure` (`3->3`/`3->5`/`5->3`) and Compaction/`InstallSnapshot` safety |
| **Deterministic Simulation Testing (DST)** | [`crates/cluster/tests/dst_chaos.rs`](../../crates/cluster/tests/dst_chaos.rs) | 64-seed FoundationDB/TigerBeetle-style fault injection (asymmetric/gray partitions, packet loss/duplication/reordering, disk write failures, crashes) with a per-step 6-invariant oracle and post-heal convergence |
| **Exhaustive BFS State-Space Checker** | [`crates/cluster/tests/dst_chaos.rs`](../../crates/cluster/tests/dst_chaos.rs) | Stateright-style breadth-first model checker driving the real Rust `Replica::step` across all message/crash interleavings |
| **Jepsen Linearizability & Trace Refinement** | [`crates/cluster-net/tests/distributed_verification.rs`](../../crates/cluster-net/tests/distributed_verification.rs) | Exact Wing–Gong linearizability solver on a live 3-voter TCP+mTLS cluster under active Nemesis partition+heal (plus negative stale-read control), TLA+ trace refinement, asymmetric gray-failure partitions (`1<->2<->3` with `1`/`3` severed), and adversarial disk bit-flip/truncation and wire frame fuzzing |

<a id="telegram"></a>

## Verifying Telegram Ingress

**Implemented (`relega-cluster-telegram`, `cluster_telegram.rs`).** Opt-in Telegram-to-cluster ingress bridge ([`crates/cluster-telegram`](../../crates/cluster-telegram/README.md)) maps all canonical `SessionKey` variants and configurable key modes (`ChatAndSender`, `Chat`, `User`, `ChatTopicAndSender`, custom) losslessly into versioned `ChatKey { bot, chat, scope }` values with SHA-256 partition routing (`shard_for_chat_key`), keeps `relega-cluster-net` completely Telegram-free (`xtask/src/graph.rs`), and verifies both modes over a live 3-voter TCP+mTLS cluster:

- **Webhook [R4](runtime.md#r4) + [S6](storage.md#s6).** `ClusterWebhookIngress` (`AckBoundary::ClusterLogged`, forbidding webhook replies regardless of builder order) verifies real TCP `401` (zero-byte read), `400`, `413` (`Content-Length` & chunked), pre-commit stall (`503`), post-commit dropped response failover (A drops learn/returns `503`, retry via B -> `200` with the exact original `seq`), confirmed duplicate `200` both when full and after turn completion, `ConflictingUpdate` (`503`), and `/healthz` probing real cluster health (`200` healthy / `503` on quorum loss or halt). All outbound Telegram calls go exclusively through the replicated intent log (`ClusterTelegramWorker` + `TelegramBotApiReceiver` with `supports_dedup() == false`, holding lost `sendMessage` responses in `Unknown` until explicit operator reconciliation).
- **Polling [R2](runtime.md#r2) + [S6](storage.md#s6).** `ClusterPollingIngress` + `Polling::cluster_ingress` (verified over a real loopback TCP HTTP/1.1 Bot API server via `Polling::new`) owns the bot's cursor without assigning chat owners (`Command::Claim` is never issued by the receiver), uses canonical ingress blocking keys in `Polling::admit_batch`, recovers from `IngressAdmission::Unknown` and lower `update_id`s after idle time, exits cleanly with `PollError::DurableIngress` if the backing shard halts, and on batch `[41, 43, 44]` with delayed `43` restarts without saved offset, discovers tickets `41`/`44`, admits `43`, and advances `offset` to `45`.

<a id="load"></a>

## After R6. Load Experiment, Opt-In Auto-Migration, Reconfigure, and Log Compaction

**Implemented and measured (`automigrate.rs`, `automigration_and_load.rs`, `post_r6_bench.rs`, `reconfig_and_compaction.rs`, [ADR](../decisions/accepted/architecture/cluster-reconfig-compaction.md)).** Automatic migration in [`AutoMigrationController`](../../crates/cluster-net/src/automigrate.rs) stays **disabled by default** (`enabled: false`); handoff remains manual or graceful-drain until explicitly opted in. Reproducible via `cargo relega bench` (release mode, macOS aarch64, using real bounded `relega_core::Actor` mailboxes):

- **T2 baseline (`20,000` keyed `relega_core::Actor` mailboxes populated, `1,000` active × 5 turns, `19,000` idle evicted, drained to `0` live tasks):** `81.69 ms` (`5,000` turns), queue wait `p50/p95/p99 = 57.47 / 69.40 / 70.34 ms`, peak queue depth `3,854`, active tasks `20,000 -> 1,000 -> 0`, RSS peak `60,320 KiB` / post-eviction `66,560 KiB`.
- **Queue wait and CPU vs external I/O separation (real `VideoPlugin` + `SiblingPlugin` bounded actor mailboxes):**

| Configuration | Heavy p50 / p95 / p99 | Sibling p50 / p95 / p99 | CPU (Node Load) | External I/O | RSS |
| --- | --- | --- | --- | --- | --- |
| Config 1: Shared Node (CPU video work) | `166.11 / 290.13 / 290.13 ms` | `168.44 / 313.34 / 326.84 ms` | `331.3 ms (99%)` | `0.0 ms` | `67,360 KiB` |
| Config 1b: Shared + External API wait | `106.79 / 189.02 / 189.02 ms` | `0.02 / 0.26 / 0.28 ms` | `15.1 ms (7%)` | `200.0 ms` | `67,424 KiB` |
| Config 2: Dedicated OS Thread | `143.52 / 251.27 / 251.27 ms` | `0.01 / 0.04 / 0.06 ms` | `287.8 ms (98%)` | `0.0 ms` | `67,504 KiB` |
| Isolation: Separate OS Worker Process (TCP+mTLS, `1,306.71 ms` wall) | `589.28 / 944.32 / 944.32 ms` (child) | `0.01 / 0.05 / 0.52 ms` (parent) | `212.94 ms` (child) | `0.0 ms` | Child `8,160 KiB` / Parent `79,248 KiB` |

- **Config 3: Live migration (short spike vs sustained overload on real `VideoPlugin` + `SiblingPlugin` actors):** short single-turn spike -> `NotTriggered(Idle)`; sustained CPU overload -> migrated to worker `node 4`, snapshot `65,536 B`, `Drain -> Activate = 1,169.56 ms`, `Drain -> first Begin = 1,450.97 ms`, `3` events admitted during handoff (all `Outcome::Admitted`, exact inbox order), reducing sibling queue wait from `88.12 / 156.68 / 164.17 ms` before migration to `0.02 / 1.98 / 4.48 ms` after migration.
- **Safety controls (`automigration_and_load.rs`):** candidate refusal (`CandidateRefused` without `Drain`), peer- and key-bound pre-`Drain` capacity reservation (`ReserveHandoff` / `VerifyReservation` / `ReleaseHandoff`) returning authoritative candidate `boot_id`, mid-handoff `Command::Abort` rollback on both schema mismatch and candidate restart/verification failure with mid-handoff admits preserved, per-chat + node-wide migration exclusivity and cooldown, `queue_wait`/`max_snapshot_bytes`/`select_heavy_chat` tracking, and true SHA-256 HRW calm-window move-back (`rank_candidates`).
- **Joint Consensus `Reconfigure` and Consensus-Log Compaction (`AC-S8.5`, [ADR](../decisions/accepted/architecture/cluster-reconfig-compaction.md)):** two-commit Joint Consensus (`Single(old) -> Joint{old,new} -> Single(new)` supporting `3->3`, `3->5`, `5->3` in both simulator and live TCP+mTLS, with live evicted-voter `"not_voter"` rejection, dynamic SWIM per-shard voter failover for workers, `Joint` dual-majority blocking/restart, and lost-old-majority refusal) and separate consensus-log compaction with authenticated wire-chunked `InstallSnapshot` catch-up (rejecting forged non-voter/evicted-voter snapshots and preserving voting metadata `counter`/`promised`/`accepted`, active tickets, owner epochs, queues, and outboxes), verified by TLC (`RelegaReconfigCompaction.tla`, 8.82M states across `3->3`/`3->5`/`5->3` with `MaxSlot=3`, `MaxBallot=2`, 0 errors) and real OS child-process crash tests (`reconfig_and_compaction.rs`).
