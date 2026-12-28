# Leaderless distributed chats

**Status — proposed, with a working prototype.** The [Sans-I/O boundary](../../accepted/architecture/cluster-core.md) is already accepted for the core and simulator. [`relega-cluster`](../../../../crates/cluster/README.md) runs the consensus protocol, owner checks, and chat handoff over a virtual network. Automatic peer discovery, the network driver, and physical storage remain to be built.

## Problem

A bot handles thousands of dialogs. One user starts sending video for processing, so their chat needs a dedicated machine. While the chat migrates from A to B, the user replies "yes" to the previous question. Where does that reply go if A crashes and Telegram redelivers it through C?

## Proposal

**A chat has a durable queue and a replaceable worker.** Any Relega instance can accept a message. It first appends the message to a replicated log. The actor pulls the next event from the log and writes the result back there. Migration changes who holds authority to run turns—there is no single live queue to copy over the network from A to B.

| Question | Source of truth | What can go wrong |
| --- | --- | --- |
| Which machines are available? | SWIM-style peer membership gossip | Two nodes temporarily see different lists |
| Who gets offered a new chat? | Ranking available workers by chat key (rendezvous hashing) | The candidate is busy or has left by the time assignment happens |
| Who is allowed to process a message? | Owner and epoch record in the partition log | Losing quorum pauses new turns |

The cluster has no leader, external coordinator, or required shared database. The same instances can receive updates, host replicas, and run actors. In practice, one node serves many chats. A single actor can be isolated to its own thread, process, or machine. Local execution without a cluster remains available.

**Target guarantee.** Once admission is acknowledged, an event survives a planned handoff, the loss of one of three nodes, and redelivery. Until a turn commits, the event stays in the inbox. Handler code may re-run after a failure. The guarantee covers chat state and recorded send intents. Delivery to Telegram has [separate limitations](#effects).

## Running the protocol without a runtime

Each node runs its own [`Replica`](../../../../crates/cluster/src/replica.rs) per partition. Inputs and actions are [plain Rust values](../../../../crates/cluster/src/protocol.rs). As an example of one voting step: on `Received(Prepare)`, the replica requests `Persist`. Only after `Persisted` with the matching ID does it emit `Promise`. While the write is in flight, subsequent packets wait. A stale disk completion from an earlier incarnation has no effect.

In the [simulator](../../../../crates/cluster/src/sim.rs), a single scheduler delivers packets, completes disk writes, and fires timers across all nodes. It can crash a machine after the write lands on disk but before `Persisted` is delivered. In that case, the restarted process reads back the persisted promise even though the proposer never got a reply. The Tokio driver will execute the same [actions](../../../../crates/cluster/README.md#driver) on a real network.

In the prototype, replica triples are configured statically, workers subject to liveness checks belong to the triple, and the caller supplies the partition index. Test scenarios trigger `Recover` probes, synchronization, and barriers explicitly. Proposers retry rounds using timers with staggered delays. The sections below also specify the target rules for discovery, candidate selection, and background checks.

<a id="discovery"></a>

## How nodes find each other

Suppose A, B, and C start with the same configuration, and DNS publishes their addresses under `peers.relega.internal`. Later, D starts with the same service name, connects to a reachable B, learns the addresses of A and C, and advertises its free capacity. Nobody has to add D to a worker list by hand.

1. Bootstrapping a network specifies a single initial replica set, a `cluster_id`, a trusted certificate authority, and seed addresses. One reachable member is enough for the first connection. Multiple peer addresses may be listed instead of DNS. After a restart, a node also retries previously saved addresses. If nobody responds, it backs off and retries. Automatically forming a second cluster under the same name is forbidden.
2. Peers open a [mutually authenticated TLS connection](https://www.rfc-editor.org/rfc/rfc8446#section-4.4) and exchange `Hello(cluster_id, node_id, boot_id, address, protocol, capabilities)`. The persistent `node_id` is verified against the certificate. `boot_id` changes on every process start. Mismatched clusters, incompatible protocols, and identity conflicts are rejected. Capabilities advertise available bot programs and codec versions. Tokens and message bodies are never included in announcements.
3. In reply to `Join`, the new node receives peer addresses and the partition configuration version. It verifies that the initial configuration matches its deployment config and that all subsequent changes are committed in the log. Any mismatch denies admission. Members periodically reconcile full membership lists and exchange only deltas in between. Ongoing operation does not depend on the initial contact peer.
4. Following [SWIM, sections 3–4](https://www.cs.cornell.edu/projects/Quicksilver/public_pdfs/SWIM.pdf), each node periodically picks a random peer, sends `Ping`, and on timeout asks other peers to probe it via `PingReq`. If there is still no reply, it disseminates `Suspect`. A live node refutes suspicion with an announcement carrying a higher incarnation version. For graceful shutdown, a node announces `Draining`, stops taking new chats, and hands off existing ones.

Even if every peer marks A unreachable, that is only a trigger to begin recovery. Replica membership, chat ownership, and queues change strictly through the log. After a restart, a process with the same `node_id` and a new `boot_id` must re-acquire authority to run a chat.

<a id="wire"></a>

### Peer transport

The proposed driver uses TCP with mutual TLS. Frame each packet with a bounded length, protocol version and message kind. Reject unsupported versions and excessive lengths before allocating the body. Handle short reads and multiple frames in one read. Discard partial frames on disconnect. Bind the sender to the authenticated peer and check cluster, partition and configuration before passing votes to `Replica::step`. A node certificate authenticates a peer. It does not identify the application producer.

The [transport guide](../../../messaging.md#transports) covers encoding, framing limits, and cross-version compatibility. Keep packet versions independent of the disk image, application payload, and session schema. A successful socket write proves neither a persisted vote nor admission. After reconnect, resolve pending operations with their original identities.

<a id="placement"></a>

## How we pick a worker

Key `K` consists of the bot ID and the [session key](../../../../crates/core/src/session.rs). In a private chat this is a single dialog; in a group it may be per-member forms, a shared queue, or forum topics. The [reply target](../../../telegram-guide.md#1-updates-routing-and-commands) is computed separately. The key-extraction rule version must stay fixed across the entire redelivery window—changing the rule on only a subset of nodes is dangerous because the same `Update` could route to different partitions.

For the first prototype, we propose 256 logical partitions. The partition index depends only on the key. One partition holds many chats, each independently migratable. In the initial configuration, each partition has three replicas on distinct machines. On a minimal setup, A, B, and C host every partition; in a larger cluster, different partitions can use different triples.

For a new chat, we exclude draining nodes, nodes with no free capacity, and nodes lacking the required program version. The remaining candidates are ranked with [HRW hashing](https://www.cs.kent.edu/~javed/DL/web/p1-thaler.pdf). The highest-scoring node gets the first offer; on refusal, we try the next. Example for `(chat, sender)` mode with decimal numeric IDs and no leading zeros. All strings are UTF-8, `\0` is a single NUL byte, and components cannot contain that byte.

```text
K             = "7/pair/42/42"
shard(K)      = SHA256("shard\0" + K)[0]                 = 244
score(K,node) = SHA256("owner\0" + K + "\0" + node)
A             = 62a824ef77cfa4fc…
C             = 3ad83416c5d3a732…
B             = 227fafdb27acea23…
```

Compare all digest bytes in descending order, breaking ties by `node_id` ascending. In the example, A receives the first offer. If C cannot see A and also claims the chat, the log orders both `Claim` commands: the first command for an unowned key wins, and the loser receives the winner's address. When a higher-scoring D joins, it affects only new assignments.

An active chat moves only through explicit handoff or recovery. First, we will validate manual migration and node-drain handoffs. For automatic load shedding, we propose tracking queue wait times and per-chat resource usage. Under sustained overload, the owner picks a heavy chat and requests a reservation from the next compatible candidate. Further load-driven migration is blocked until the handoff finishes and a cooldown elapses. Thresholds will be tuned from measurements.

<a id="agreement"></a>

## How three replicas reach agreement

For the first prototype, we choose [classic Paxos, sections 2–3](https://lamport.azurewebsites.net/pubs/paxos-simple.pdf). Each position in a partition log (a slot) holds one chosen command or ordered batch. Replicas apply a partition's commands in the exact same order. Application handlers execute outside this loop, so slow video processing never stalls the log.

1. Any replica may propose a command. For `(cluster_id, shard, config_version, slot)`, it picks a unique, strictly increasing ballot `ballot = (counter, node_id)`. The counter is persisted before sending `Prepare`. A replica raises its promise only for a strictly higher ballot and reports any previously accepted ballot and value for that slot. A duplicate `Prepare` with the same ballot lets the replica resend its reply; a lower ballot is rejected.
2. Once it gathers promises from two distinct replicas, the proposer must adopt the value with the highest accepted ballot among the replies. Only when no reply contains an accepted value may it propose its own command. On `Accept`, a replica checks its promise and persists the ballot and full value. In both phases, the reply is sent only after the write is flushed to disk.
3. As soon as two replicas accept the same `(ballot, value)` pair, that value is chosen. If the proposer crashes before broadcasting the outcome, the next proposer recovers the decision through `Prepare`. Any two pairs out of three overlap, and adopting the highest accepted value preserves the decision across quorums. The proposer retries its displaced command in the next slot.
4. In v1, the next slot opens only after the previous one is decided. The caller receives the result of applying its command to the committed prefix. A stale command may still occupy a slot and be rejected without mutating the chat. If a reply is lost, the caller either retries with the same ID or reads state after a committed `Barrier` command. Any local cache is strictly a routing hint.

**How the last message is found.** Suppose A and B persist a command, A acknowledges receipt to Telegram, and A crashes before broadcasting the decision. B remembers its vote, while C lags behind. Both local queues may look empty. To cover this, even without traffic, replicas in each partition periodically propose `Barrier` at the first undecided slot. Through `Prepare`, they recover any accepted values until the barrier itself commits. After applying the committed prefix, they check the index of unfinished chats, including handoffs with empty queues. If the proposer drops out, another replica continues the check.

**Who runs a round.** The preferred proposer rotates across the three replicas by slot number. If the first is unreachable, the next tries a higher ballot after a jittered delay. This role grants no cluster-wide authority. Progress requires a window long enough for one proposer to complete a round with a majority without contention. Under a `2 + 1` network partition, the minority neither acknowledges admission nor issues turn permits. Two machines requiring two votes can keep running, but losing one halts writes.

**Who votes.** The simulator uses fixed triples by default, and live clusters separate voting replicas from non-voting workers (see [Cluster Guide](../../../cluster.md#3-live-tcpmtls-cluster-relega-cluster-net)). Replica replacement and scaling (`3 -> 3`, `3 -> 5`, `5 -> 3`) and consensus-log compaction are defined in the accepted [Joint Consensus reconfiguration and compaction ADR](../../accepted/architecture/cluster-reconfig-compaction.md): membership transitions through two ordered commits (`Single(old) -> Joint { old, new } -> Single(new)`), lagging or joining voters catch up via authenticated chunked `InstallSnapshot` preserving voting metadata, tickets, epochs, and queues, and evicted members stop voting immediately upon finalization. If the old majority is gone, the cluster never auto-forms a replacement quorum from visible peers, and a replica that loses its disk refuses to rejoin under its old identity with empty promises.

<a id="admission"></a>

## When a message is admitted

For Telegram, any node computes `K` including the bot identity and submits `Admit(K, update_id, payload)` to `K`'s partition, even if the chat owner is unknown or changing. Admission is acknowledged only after the quorum-committed entry is applied. Replicas store the full incoming `Update`. The worker's transient queue holds references to entries ready to run.

- **Duplicate.** First, look up the ticket `(bot_id, update_id) → (K, seq)` in the partition. A duplicate returns the original `seq`, even when the queue is full or the turn has already finished. A key or payload conflict within the same partition flags a diagnostic error. There is no cross-partition index, so every ingress must compute `K` identically.
- **New message.** If space is available, a single command stores the payload, the ticket, and the chat's next `seq`. When the queue is full, it returns `Full` without reserving space. `seq` reflects log admission order—concurrent webhook deliveries may arrive out of the order the user sent them, and [`update_id`](https://core.telegram.org/bots/api#update) can have gaps or jump randomly after a week of inactivity.
- **Lost reply.** A timeout means an unknown outcome: retry `Admit` with the same identifier. If a work notification is lost, the partition sweep finds chats with `done < tail`, wakes their owners again, and triggers assignment for unowned keys.

The [entity partition](../../../cluster.md#1-addressed-domains-and-pure-aggregates) instead scopes IDs to an address. Both modes use a single numeric input ID and compare the original bytes. Neither stores an independent producer ID. A multi-producer adapter needs a stable mapping that assigns a distinct number to each producer and command pair across restarts or a versioned receipt format carrying the [full identity](../../../messaging.md#envelope). Never discard a source ID or substitute a worker incarnation for it. Keep routing stable across deployment changes until receipt migration is complete.

| Ingress | Success or confirmed duplicate | No quorum, full queue, or unknown outcome |
| --- | --- | --- |
| [Webhook](https://core.telegram.org/bots/api#setwebhook) | Respond `200` after commit | `503`, allowing Telegram to retry |
| [Long polling](https://core.telegram.org/bots/api#getupdates) | Next `offset` is the last admitted ID plus one in the contiguous admitted prefix of the batch | Stop at the first unconfirmed item. After restart, poll without `offset` and check recorded tickets |

For v1, we prefer webhooks. Under polling, a single receiver owns a given bot's cursor without assigning chat owners. A batch `[41, 43, 44]` failing at `43` permits the next request to use `offset=42`. After extended downtime, never replay a historical max ID. [Telegram retains updates for at most 24 hours](https://core.telegram.org/bots/api#getting-updates) and caps webhook retry attempts, so Relega's guarantee begins once the entry is committed to the log.

<a id="turn"></a>

## One actor turn

A single partition stores the owner `(node_id, boot_id, epoch)`, schema version and session data, the last completed turn number `done`, queued events up to `tail`, the in-flight turn, and outbound intents. `epoch` increases monotonically whenever authority changes hands. The schema version describes the data format and evolves independently.

| Command | Precondition at apply time | Atomic state change |
| --- | --- | --- |
| `Claim(A)` | No owner assigned yet | Grants the first epoch to this incarnation of A |
| `Begin(A, e, n)` | A owns epoch `e`, no handoff or active turn, retries remain, `n = done + 1 ≤ tail` | Stores turn permit `(K, A, e, n)` and increments the attempt counter. Only after commit does A invoke the handler |
| `Finish(A, e, n, state, effects)` | Permit matches the active turn exactly | Persists state, `done = n`, and reply intents. Releases the permit, dequeues the event, and resets the attempt counter |
| `Ack(A, e, n, index)` | A owns epoch `e` and the head intent matches both `n` and `index` | Removes only that intent. Does not remove the admission receipt |
| `Fail(A, e, n, reason)` | Supervisor on A reports an error, cancellation, or timeout for this exact active turn | Records the reason and clears the permit and any pending `Drain`. A moves to `e+1`. Cursor, queue, and attempt count remain intact |
| `Drain(A, e, B)` | A owns the chat and is not already handing it off | Disallows new `Begin` calls. An in-flight `Finish` and any `Admit` remain allowed |
| `Activate(A, e, B, done)` | This exact `Drain` is committed, no turn is active, and B confirmed reading the current snapshot | B becomes owner at `e+1`; handoff completes |
| `Abort(A, e, done)` | Handoff is still in progress, no turn is active, snapshot is current | A continues at `e+1`. Any delayed `Activate` from B carrying the old epoch is invalidated |
| `Recover(A, e, C, done)` | Recovery probe succeeded; owner, epoch, and the cursor C read all match | C takes `e+1`. Clears any active permit and pending handoff. Queue and `done` remain intact |

Every command in the table carries the chat key. In `Finish` and `Fail`, it rides inside the [turn permit](../../../../crates/cluster/src/chat.rs) so two chats on the same node at the same turn number cannot cross-commit each other's results. A, B, and C denote specific process incarnations including `boot_id`. Preconditions are checked when applying commands in log order. After a lost reply, state is verified via a barrier—A must never assume `Activate` failed and resume work on timeout. Evicting an idle actor from memory preserves its epoch and cursor. Until the head message is resolved, later messages never overtake it.

`Admit` and `Finish` implement the two atomic boundaries of [durable turns](durable-turns.md#commit) in the simulator. The prototype stores no cached application reply, timer changes, or domain event stream. Replaying a consensus slot applies a protocol command. Rebuilding domain state from facts is a separate [event-sourcing option](../../../storage.md#8-event-sourcing-and-safe-two-phase-compaction).

<a id="handoff"></a>

## How to hand off a chat from A to B

In the [local registration test](../../../../tests/scenes.rs), one program instance asks for a name and another handles "yes". Over the network, A selects a compatible B with free capacity, and B pre-reserves a slot. In the diagram below, A already holds the permit to process the name, and the user replies while the handoff is underway.

```mermaid
sequenceDiagram
    participant In as Any ingress
    participant J as Partition replicas
    participant A as Actor on A
    participant B as Actor on B
    A->>J: Drain(A, 7, B)
    A->>J: Finish(A, 7, 1, Confirm("Anna"), prompt)
    In->>J: Admit(55, "yes")
    J-->>In: Admitted, seq = 2
    B->>J: Read committed snapshot
    J-->>B: Confirm("Anna"), done = 1
    B->>J: Activate(A, 7, B, 1)
    J-->>B: Owner B, epoch 8
    B->>J: Begin(B, 8, 2)
    J-->>B: Permitted, "yes"
    B->>J: Finish(B, 8, 2, Saved("Anna"), "Done")
```

The snapshot can be pre-shipped directly from A; B validates it against the committed record, including key, schema version, and `done`. If A disappears, B fetches the data from the replicas. Events admitted during the read advance `tail` without invalidating a snapshot at the same `done`. If B rejects the schema version, A runs `Abort`. For a local wait without [durable flow state](../../../telegram-guide.md#4-choosing-a-multi-step-conversation-mechanism), planned handoff waits until the wait finishes. Crash recovery requires durable steps—thread stacks, sockets, and in-flight `Future`s do not migrate.

### If A crashes or the link drops

After suspicion is raised, candidate C asks partition replicas for independent owner liveness checks. In v1, two failed probes from the same attempt for `(K, A, boot_id, e)` authorize proposing `Recover`. C reads a compatible snapshot. Only a committed revocation command grants C authority to run. A false suspicion may trigger an unnecessary handoff, but two competing candidates targeting the same old epoch cannot both replace A.

- If `Finish` lands in the log before `Recover`, the cursor has already advanced. C re-reads the snapshot and continues from the next event.
- If `Recover` commits first, C retries the unfinished event `done + 1`. A late `Finish` from A is rejected. The partitioned process may still be computing, but its output can no longer mutate the session.
- If B disappears before `Activate`, A aborts the handoff. If B disappears after `Activate`, recovery targets B at the new epoch. If quorum is unreachable, wait until it returns.
- If a handler fails while A is alive, the supervisor submits `Fail`. Even if a `Begin` reply was lost, the supervisor reconciles the active permit against actually running tasks and revokes any orphaned permit. Exhausting retries pauses only that chat, preserving its state and failure reason [for inspection](../../../storage.md#5-deduplication-failure-log-and-manual-replay). Manual retry requires a committed counter reset for that specific event while no turn is active.

<a id="effects"></a>

## What the user receives

Reliable mode uses pure transitions from [`impl_scene!`](../../../../crates/core/src/scene.rs). `Finish` commits both the new state and the list of outbound commands (the outbox). Each command has a stable ID `(K, seq, index)`. Even `Pass` and `Handled` advance `done` when the event is processed cleanly. Re-committing the same turn never creates a duplicate intent.

The proposed [sender](durable-turns.md#effects) first commits a claim on the outbound command, then executes the request, and finally records the outcome. Known failures follow the method's retry policy. If the process stops after claiming a command without recording the outcome, its status becomes `Unknown`—the request may never have left the host or may already have reached the user. [`sendMessage`](https://core.telegram.org/bots/api#sendmessage) has no general idempotency key, so retrying risks sending a duplicate message. The default policy holds these sends for reconciliation. For a booking or payment, use a domain operation key. [Replying in the webhook response](https://core.telegram.org/bots/faq#how-can-i-make-requests-in-response-to-updates) returns no API result, so we do not use it in this mode.

Today, `Claim` assigns an actor owner. The simulator has no persisted send claim, external sender or reconciliation worker. `Ack` trusts the current owner to have confirmed delivery. Fencing a stale owner prevents deleting an intent but cannot retract a request it already sent. Preserve the same delivery ID across epochs.

[`text_scene`](../../../../src/text_scene.rs) calls Telegram before returning `Change`. The local API keeps that behavior. Networked mode needs an adapter that collects intents from transitions. An arbitrary handler calling an external service directly is responsible for its own retry safety—quorum cannot undo a request that has already executed.

## Alternatives considered

**Embed Tokio tasks and clocks directly in the protocol.** Packet ordering and crash points between write and reply would depend on the scheduler. With Sans-I/O, tests observe those boundaries as explicit events. The trade-off is that the driver must explicitly correlate completions by ID.

**Treat the HRW winner as the immediate owner.** Divergent peer lists would give one chat two simultaneous workers.

**Run a single coordinator.** It simplifies assignment, but needs its own failover and becomes a shared dependency for every chat.

**Forward a local queue during migration.** If A acknowledges receipt and vanishes before transferring the sole copy, B never sees the message. Replicating before acknowledgment closes that window.

## Verification

[Driver tests](../../../../crates/cluster/tests/driver.rs) cover the persistence boundary. [Network simulation](../../../../crates/cluster/tests/network.rs) covers all nine combinations of initial and replacement voting pairs, recovery of unannounced chosen commands, duplicate packets, and deterministic crash replay at different steps. [Topology tests](../../../../crates/cluster/tests/topology.rs) run 100 nodes with overlapping triples.

[Registration over the DSL](../../../../tests/distributed_chats/main.rs) runs through the same protocol, covering duplicates, full queues, stale permits, aborted handoffs, and both orderings of the `Finish` vs. `Recover` race. After the former owner restarts, its state must match the other replicas.

```sh
cargo relega test cluster
```

On-disk `fsync` replication, SWIM/HRW placement, live cross-process handoff, Joint Consensus reconfiguration, and external delivery are implemented and verified in [`relega-cluster-net`](../../../../crates/cluster-net/README.md) (see the [Cluster Guide](../../../cluster.md)).

## Risks and open questions

- Two consensus phases per slot are expensive. Measure `Admit`, `Begin`, and `Finish` latency, behavior under contention, and batching gains. Partition count and probe timings are prototype parameters.
- The design assumes trusted nodes that preserve promises across restarts and independent replica disks. Simultaneous loss of a majority of disks, corruption of all copies, and Byzantine nodes are outside the guarantee.
- Until log compaction is implemented, we retain tickets and epochs. Pruning old entries requires fixing the duplicate-detection window and snapshot recovery rules. Running out of space halts new admissions; TTL eviction of unacknowledged events is forbidden.
