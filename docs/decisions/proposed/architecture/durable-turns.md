# Durable admission, turn completion and external effects

**Status — implemented design spec.** [Decision index](../../README.md) · [Delivery semantics](../../../messaging.md) · [Storage guide](../../../storage.md) · [Distributed host](distributed-chats.md)

## Problem

A user confirms a reservation. The host can fail after confirming intake to the source, after writing the reservation, or after the receiver accepts the confirmation but before answering. A session snapshot alone cannot distinguish these failures. Retrying everything risks duplicate reservations and duplicate sends.

The [local registry](../../accepted/architecture/session-actors.md) owns work in memory. An existing handler may send a reply before returning its transition. The [replica simulator](../../accepted/architecture/cluster-core.md) models atomic application of ordered commands. Neither implementation provides the on-disk contract described here.

## Proposal

Offer an **opt-in durable host** with two independently recoverable writes. First persist the input. Then persist the result, including anything that must happen later. A dispatcher contacts external systems after completion. Preserve the existing direct handler API and its in-memory semantics.

A durable application supplies a deterministic decision over state and input. Its output describes the next state or refusal, any facts, a result, ordered effects and timer changes. This is a proposed host contract. Today's [aggregate](../../accepted/architecture/domain.md) covers the single-fact case. An arbitrary asynchronous plugin can perform irreversible work during evaluation and cannot acquire these guarantees just by changing stores.

| Boundary | Persistent evidence | Crash recovery |
| --- | --- | --- |
| Before admission commits | No positive receipt | Resolve uncertain writes by the same identity. Allow redelivery if absent |
| After admission commits | Original input, address, sequence and receipt | Return the existing sequence and resume the head even if the source never retries |
| After completion commits | Final outcome, progress, state and pending effects | Return the stored outcome. Dispatch only unresolved work |
| During an external send | Durable claim and possibly an external side effect | Resolve the claim using receiver evidence or report `Unknown` |
| After a recorded acknowledgment | Delivery evidence for one effect | Do not send it again when rebuilding state |

<a id="admission"></a>

## First transaction — admission

1. Authenticate the source and authorize its target. Validate the version, size and [identity scope](../../../messaging.md#envelope) before allocating unbounded resources. Route every retry into the same receipt scope, even during handoff.
2. Within one transaction look up the receipt before consuming capacity. Compare immutable operation, target and content. A match returns the existing sequence and any visible terminal result. A mismatch fails as a conflict. Enforce uniqueness under concurrent insertions.
3. For a new input, check quotas, assign the next per-address sequence, reserve the identity and store replayable input with its codec. Update any durable ingress progress covered by this write. A recovered head must be executable without another network delivery.
4. Commit at the advertised level before reporting `Accepted`. Disk failure, missing quorum or saturation cannot generate a new positive receipt. If the commit reply itself is lost, query by identity before assuming failure.

For [polling](../../../telegram-guide.md#ack), advance only the admitted prefix. A later update can finish before a gap closes. Keep its receipt until the source has confirmed that range and the retry horizon has passed. A webhook's HTTP success means intake at the configured level. Neither response promises that a handler has run.

<a id="commit"></a>

## Second transaction — the decision

Read the next unfinished input, snapshot and schema version. Acquire a fenced turn for that address. Evaluate against immutable data outside the write transaction. Capture necessary time, random values or external lookup results as inputs if a retry must reuse them. Recheck permissions before executing unfinished privileged work.

Inside one atomic write, verify the expected head sequence, current owner and epoch, active attempt, state revision and readable schema. Fence stale writers even when the new owner has the same process name. On a conflict, discard the computed result and reread the head. A backend failure is a separate error.

- On success, store the new versioned state and result, optional facts, ordered outbox entries and timer changes.
- On a domain refusal, store the typed rejection with the original identity. Leave domain state and the fact stream unchanged.
- In both cases advance the completed sequence, finish the inbox entry and finalize its receipt. A caller can now observe `Committed` or `Rejected`.

A transient execution error retains the input, bounded diagnostic information and retry state. Exhausted work remains visible for repair. Stop later turns on that address until a retry or an explicit recorded terminal disposition resolves the head. Other addresses can proceed. A manual retry uses the original identity. A new business attempt needs a new one.

All writes in a transaction share **one atomic storage boundary**. A separate application database needs a unique operation key, a recoverable protocol, or compensation. A sequence of independent key-value writes cannot uphold this decision. See [Storage & Persistence](../../../storage.md#6-two-transaction-durable-turns-and-outbox).

<a id="effects"></a>

## Dispatch and uncertainty

Give each effect a permanent ID `(address, admitted_sequence, index)`. Record its destination and payload at completion. Preserve the ID, including across worker moves. Track delivery attempts separately. The [Watermill forwarder](https://watermill.io/advanced/forwarder/) illustrates the separation between recording a change and forwarding it.

1. Claim the first unresolved effect in the ordered stream with a checked owner and attempt. Persist the claim **before** the call. A claim authorizes an attempt and cannot prove that the call happened.
2. Send with the same effect ID when the receiver supports deduplication. Record `Delivered` only for a matching acknowledgment under current authority. Late acknowledgments cannot discard another effect. A known refusal follows its documented retry or terminal policy.
3. After a crash or a lost response, consult the receiver. Retry safely if it durably deduplicates that key or absence is established. Otherwise keep `Unknown` and pause dependent effects until reconciliation. Record the evidence and operator decision for any manual resend.

Fencing prevents stale storage writes. It cannot retract a packet already sent. In particular, [Telegram sendMessage](https://core.telegram.org/bots/api#sendmessage) does not expose a general idempotency key. A dispatcher that crashes just before sending and one that crashes just after remote acceptance can leave identical local evidence.

<a id="replay"></a>

## Recovery, retention and migrations

Use versioned snapshots by default. Persist application data, the step and the completed sequence. Reconstruct handlers and connection bindings locally. Validate schema and identity before use. Migrate with a checked revision and preserve the prior readable generation until the replacement is verified. Quarantine an unsupported schema or corrupted record instead of starting from empty state.

Optional event sourcing records versioned domain facts at completion. Rebuild through `evolve` from the start or from a verified checkpoint plus a contiguous suffix. Never rerun decisions, reschedule jobs, or send messages during replay. Restore the inbox, receipts, pending effects, schedule, and subscription cursors separately. A replica's consensus log also orders ownership and protocol operations and needs its own [compaction rules](../../accepted/architecture/cluster-reconfig-compaction.md).

Bound successful receipts by an advertised retry window and source progress. Keep active reservations, unresolved effects and unconfirmed source gaps. Size retention for offline producers. If a reader falls behind retained history, report the gap and provide a snapshot resynchronization path. A reset of a producer's sequence space requires a new producer identity.

## Storage profiles

Start with [SQLite](../../../storage.md#backends) on one host. Certify the same atomic writes separately on PostgreSQL. A [replicated partition](distributed-chats.md#admission) uses ordered quorum decisions for corresponding boundaries. A [device](../../../esp32.md#flash) can use a bounded, recoverable generation for a single writer. A device deciding synchronously may combine intake and completion in one atomic installation if it never acknowledges earlier. An in-memory implementation exercises the API without promising restart recovery.

## Alternatives considered

**Save state only on eviction.** Cheap for live forms. It loses acknowledged inputs on process failure and provides no evidence of sends.

**Hold a database transaction open across the handler and the network call.** The receiver can act before a local rollback. Long waits also monopolize the writer.

**Require event sourcing for every application.** Audit trails and projections benefit from a history. A small form or single-counter device can recover from a snapshot with bounded pending work at much lower cost.

**Treat a broker acknowledgment as completion.** A broker can retain the input while the application still has no committed result. Receipt ownership must be explicit at each hop.

## Verification

- Kill the host on both sides of each transaction in [SQLite](../../../../crates/sqlite/tests/durable_turns.rs) and [PostgreSQL](../../../../crates/postgres/tests/postgres_integration.rs). Retry concurrently, including when full. Verify one sequence and one committed outcome per command, even when evaluation runs more than once. Return the original success or refusal.
- Race two epochs and two dispatchers. Only the current turn commits. Test lost acknowledgments against deduplicating and non-idempotent receivers. Recover the same unresolved effect across a handoff.
- Rebuild from snapshots, migrate an old schema, simulate damaged records, and exercise [two-phase compaction](../../../storage.md#8-event-sourcing-and-safe-two-phase-compaction). Power-cut tests and multi-process tests qualify their own profiles independently.

## Risks

Long offline periods increase storage pressure. Strict ordering can stall a key behind unresolved work. Limiting retention narrows the retry guarantee. Operators need bounded inspection, redaction and reconciliation procedures before enabling durable external effects. Cross-service workflows require explicit compensation for actions outside the host transaction.
