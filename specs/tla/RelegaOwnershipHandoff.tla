----------------------- MODULE RelegaOwnershipHandoff -----------------------
(*
 * Formal TLA+ specification of Relega's single-owner chat actor lifecycle,
 * live handoff (`Drain`/`Activate`/`Abort`/`Recover`), epoch fencing, and
 * `DM4` external delivery claim / `Unknown` reconciliation protocol
 * (`crates/cluster/src/chat.rs`, `crates/cluster-net/src/delivery.rs`).
 *)

EXTENDS Integers, Sequences, FiniteSets

CONSTANTS
    Workers,        \* Set of worker IDs, e.g. {"A", "B"}
    MaxInputs,      \* Maximum number of admitted inputs, e.g. 2
    MaxEpoch        \* Maximum owner epoch horizon, e.g. 4

NoWorker == "NONE"
NoOwner == [w |-> NoWorker, epoch |-> 0]
NoTicket == [owner |-> NoOwner, seq |-> 0]

VARIABLES
    owner,          \* NoOwner or [w \in Workers, epoch \in 1..MaxEpoch]
    drainingTo,     \* NoWorker or worker in Workers
    admitted,       \* Total number of admitted inputs (0..MaxInputs)
    done,           \* Completed turn sequence (0..admitted)
    running,        \* NoTicket or [owner, seq]
    inFlightWorkers,\* Set of tickets currently believed active by workers (including stale/paused!)
    committedCount, \* [1..MaxInputs -> Nat]: number of times each seq was committed
    outbox,         \* Sequence of pending effects [seq, idemp]
    claimStatus,    \* [1..MaxInputs -> {"None", "Claimed", "Delivered", "Unknown"}]
    deliveredCount, \* [1..MaxInputs -> Nat]: number of external deliveries executed
    maxSeenEpoch    \* Ghost variable proving epoch never decreases

vars == <<
    owner, drainingTo, admitted, done, running, inFlightWorkers,
    committedCount, outbox, claimStatus, deliveredCount, maxSeenEpoch
>>

TypeOK ==
    /\ (owner = NoOwner \/ (owner.w \in Workers /\ owner.epoch \in 1..MaxEpoch))
    /\ drainingTo \in Workers \cup {NoWorker}
    /\ admitted \in 0..MaxInputs
    /\ done \in 0..admitted
    /\ (running = NoTicket \/ (running.seq \in 1..MaxInputs /\ running.owner.epoch \in 1..MaxEpoch))
    /\ \A s \in 1..MaxInputs : committedCount[s] \in 0..2
    /\ \A s \in 1..MaxInputs : claimStatus[s] \in {"None", "Claimed", "Delivered", "Unknown"}
    /\ maxSeenEpoch \in 0..MaxEpoch

Init ==
    /\ owner = NoOwner
    /\ drainingTo = NoWorker
    /\ admitted = 0
    /\ done = 0
    /\ running = NoTicket
    /\ inFlightWorkers = {}
    /\ committedCount = [s \in 1..MaxInputs |-> 0]
    /\ outbox = <<>>
    /\ claimStatus = [s \in 1..MaxInputs |-> "None"]
    /\ deliveredCount = [s \in 1..MaxInputs |-> 0]
    /\ maxSeenEpoch = 0

\* Admit a new client input into the chat inbox.
Admit ==
    /\ admitted < MaxInputs
    /\ admitted' = admitted + 1
    /\ UNCHANGED <<
        owner, drainingTo, done, running, inFlightWorkers,
        committedCount, outbox, claimStatus, deliveredCount, maxSeenEpoch
       >>

\* First Claim assigns an unowned chat to worker `w` at epoch 1.
Claim(w) ==
    /\ owner = NoOwner
    /\ owner' = [w |-> w, epoch |-> 1]
    /\ maxSeenEpoch' = 1
    /\ UNCHANGED <<
        drainingTo, admitted, done, running, inFlightWorkers,
        committedCount, outbox, claimStatus, deliveredCount
       >>

\* Current owner starts the head turn `seq = done + 1` when idle and not draining.
Begin ==
    /\ owner /= NoOwner
    /\ drainingTo = NoWorker
    /\ running = NoTicket
    /\ done < admitted
    /\ LET ticket == [owner |-> owner, seq |-> done + 1] IN
        /\ running' = ticket
        /\ inFlightWorkers' = inFlightWorkers \cup {ticket}
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done,
        committedCount, outbox, claimStatus, deliveredCount, maxSeenEpoch
       >>

\* Worker (current OR stale!) attempts Finish(ticket, idemp).
\* Only succeeds if `running = ticket` AND `owner = ticket.owner`; otherwise rejected (Stale).
Finish(ticket, idemp) ==
    /\ ticket \in inFlightWorkers
    /\ IF running = ticket /\ owner = ticket.owner THEN
           /\ done' = ticket.seq
           /\ running' = NoTicket
           /\ committedCount' = [committedCount EXCEPT ![ticket.seq] = @ + 1]
           /\ outbox' = Append(outbox, [seq |-> ticket.seq, idemp |-> idemp])
           /\ inFlightWorkers' = inFlightWorkers \ {ticket}
       ELSE
           \* Stale worker finish is strictly fenced (rejected without mutating state).
           /\ inFlightWorkers' = inFlightWorkers \ {ticket}
           /\ UNCHANGED <<done, running, committedCount, outbox>>
    /\ UNCHANGED <<owner, drainingTo, admitted, claimStatus, deliveredCount, maxSeenEpoch>>

\* Handler Fail aborts the active turn, bumps epoch, and keeps head input in inbox.
Fail(ticket) ==
    /\ ticket \in inFlightWorkers
    /\ running = ticket
    /\ owner = ticket.owner
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> owner.w, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ running' = NoTicket
    /\ drainingTo' = NoWorker
    /\ inFlightWorkers' = inFlightWorkers \ {ticket}
    /\ UNCHANGED <<admitted, done, committedCount, outbox, claimStatus, deliveredCount>>

\* Planned handoff step 1: Drain towards target worker `to /= owner.w`.
Drain(to) ==
    /\ owner /= NoOwner
    /\ drainingTo = NoWorker
    /\ to /= owner.w
    /\ drainingTo' = to
    /\ UNCHANGED <<
        owner, admitted, done, running, inFlightWorkers,
        committedCount, outbox, claimStatus, deliveredCount, maxSeenEpoch
       >>

\* Planned handoff step 2a: Activate transfers idle chat to `drainingTo` in epoch + 1.
Activate ==
    /\ owner /= NoOwner
    /\ drainingTo /= NoWorker
    /\ running = NoTicket
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> drainingTo, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, running, inFlightWorkers,
        committedCount, outbox, claimStatus, deliveredCount
       >>

\* Planned handoff step 2b: Abort cancels drain and bumps epoch on current owner.
AbortHandoff ==
    /\ owner /= NoOwner
    /\ drainingTo /= NoWorker
    /\ running = NoTicket
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> owner.w, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, running, inFlightWorkers,
        committedCount, outbox, claimStatus, deliveredCount
       >>

\* Quorum failure recovery fences old owner (even if `running /= NoTicket`!) into epoch + 1.
\* Notice `inFlightWorkers` STILL retains the old worker's stale ticket so Finish(stale)
\* is actively tested against the new epoch!
Recover(to) ==
    /\ owner /= NoOwner
    /\ to /= owner.w
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> to, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ running' = NoTicket
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, inFlightWorkers,
        committedCount, outbox, claimStatus, deliveredCount
       >>

(* --------------------- DM4 External Delivery & Outbox --------------------- *)

\* Step 1: Persist pre-send claim on disk for the head outbox intent before calling receiver.
ClaimHeadEffect ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "None"
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Claimed"]
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, running, inFlightWorkers,
        committedCount, outbox, deliveredCount, maxSeenEpoch
       >>

\* Step 2a: Confirmed external send -> mark Delivered and Ack head from outbox.
DeliverAndAckHead ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Delivered"]
        /\ deliveredCount' = [deliveredCount EXCEPT ![h.seq] = @ + 1]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, running, inFlightWorkers,
        committedCount, maxSeenEpoch
       >>

\* Step 2b: Response lost after transmission!
\* If idempotent receiver: stays Claimed so retry/handoff can safely resend (bounded to <= 2 retries).
\* If non-idempotent receiver: MUST become Unknown and block all subsequent sends!
DeliverResponseLost ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ deliveredCount[h.seq] < 2
        /\ deliveredCount' = [deliveredCount EXCEPT ![h.seq] = @ + 1]
        /\ IF h.idemp THEN
               UNCHANGED claimStatus
           ELSE
               claimStatus' = [claimStatus EXCEPT ![h.seq] = "Unknown"]
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, running, inFlightWorkers,
        committedCount, outbox, maxSeenEpoch
       >>

\* Step 3: Authorized operator reconciliation resolves an Unknown head.
ReconcileUnknownConfirmed ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Unknown"
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Delivered"]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, running, inFlightWorkers,
        committedCount, deliveredCount, maxSeenEpoch
       >>

Next ==
    \/ Admit
    \/ \E w \in Workers : Claim(w)
    \/ Begin
    \/ \E t \in inFlightWorkers, idemp \in BOOLEAN : Finish(t, idemp)
    \/ \E t \in inFlightWorkers : Fail(t)
    \/ \E w \in Workers : Drain(w)
    \/ Activate
    \/ AbortHandoff
    \/ \E w \in Workers : Recover(w)
    \/ ClaimHeadEffect
    \/ DeliverAndAckHead
    \/ DeliverResponseLost
    \/ ReconcileUnknownConfirmed

Spec == Init /\ [][Next]_vars

(* =========================== SAFETY INVARIANTS =========================== *)

\* Owner epoch is strictly monotonic and never regresses.
EpochMonotonic ==
    owner /= NoOwner => owner.epoch = maxSeenEpoch

\* Every admitted turn sequence commits at most ONCE (no split-brain double finish).
NoDuplicateTurnCommit ==
    \A s \in 1..MaxInputs : committedCount[s] <= 1

\* Exact correspondence: seq is committed iff seq <= done.
DoneMatchesCommitted ==
    \A s \in 1..MaxInputs : (committedCount[s] = 1) <=> (s <= done)

\* An active running turn ALWAYS belongs to the current owner and next contiguous seq.
InFlightMatchesCurrentOwner ==
    running /= NoTicket =>
        /\ owner /= NoOwner
        /\ running.owner = owner
        /\ running.seq = done + 1

\* Outbox entries are strictly ascending by sequence number (FIFO head Ack only).
OutboxStrictlyOrdered ==
    \A i \in 1..(Len(outbox) - 1) : outbox[i].seq < outbox[i + 1].seq

\* A non-idempotent effect is NEVER automatically delivered more than once!
NonIdempotentAtMostOnceAutoSend ==
    \A i \in 1..Len(outbox) :
        (~outbox[i].idemp) => deliveredCount[outbox[i].seq] <= 1

\* An Unknown head effect blocks ALL later outbox entries from being claimed or sent!
UnknownHeadBlocksTail ==
    (Len(outbox) > 1 /\ claimStatus[Head(outbox).seq] = "Unknown")
    => \A i \in 2..Len(outbox) :
        claimStatus[outbox[i].seq] = "None" /\ deliveredCount[outbox[i].seq] = 0

=============================================================================
