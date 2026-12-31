----------------------- MODULE RelegaOwnershipHandoff -----------------------
(*
 * Formal TLA+ specification of Relega v0.4.0 single-owner actor lifecycle,
 * live handoff (`Drain`/`Activate`/`Abort`/`Recover`), epoch fencing,
 * consensus-replicated delivery claims (`ClaimIntent`, `ReleaseIntentClaim` on
 * `DeliveryOutcome::Rejected`, `MarkIntentUnknown`, `ReconcileIntent` across
 * failover), and `Exhausted` inbox unblocking (`DeadLetterHead`, `ResetAttempts`).
 *)

EXTENDS Integers, Sequences, FiniteSets

CONSTANTS
    Workers,        \* Set of worker IDs, e.g. {"A", "B"}
    MaxInputs,      \* Maximum number of admitted inputs, e.g. 2
    MaxEpoch,       \* Maximum owner epoch horizon, e.g. 4
    MaxAttempts     \* Retry cap before head inbox entry enters Exhausted, e.g. 2

NoWorker == "NONE"
NoOwner == [w |-> NoWorker, epoch |-> 0]
NoTicket == [owner |-> NoOwner, seq |-> 0]

VARIABLES
    owner,          \* NoOwner or [w \in Workers, epoch \in 1..MaxEpoch]
    drainingTo,     \* NoWorker or worker in Workers
    admitted,       \* Total number of admitted inputs (0..MaxInputs)
    done,           \* Completed OR dead-lettered head sequence (0..admitted)
    headAttempts,   \* Failed attempts on current inbox head (0..MaxAttempts)
    exhausted,      \* TRUE iff headAttempts >= MaxAttempts (blocks Begin until DeadLetterHead/ResetAttempts)
    deadLetters,    \* Sequence of dead-lettered sequence numbers
    running,        \* NoTicket or [owner, seq]
    inFlightWorkers,\* Set of tickets believed active by workers (including stale/paused!)
    committedCount, \* [1..MaxInputs -> Nat]: number of times each seq was committed via Finish
    outbox,         \* Sequence of pending effects [seq, idemp]
    \* Consensus-replicated intent claim status (shared across ALL workers and surviving failover!)
    claimStatus,    \* [1..MaxInputs -> {"None", "Claimed", "Delivered", "Unknown", "Failed"}]
    claimOwner,     \* [1..MaxInputs -> OptOwners]
    deliveredCount, \* [1..MaxInputs -> Nat]: number of external deliveries executed
    maxSeenEpoch    \* Ghost variable proving epoch never decreases

vars == <<
    owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
    running, inFlightWorkers, committedCount, outbox, claimStatus, claimOwner,
    deliveredCount, maxSeenEpoch
>>

TypeOK ==
    /\ (owner = NoOwner \/ (owner.w \in Workers /\ owner.epoch \in 1..MaxEpoch))
    /\ drainingTo \in Workers \cup {NoWorker}
    /\ admitted \in 0..MaxInputs
    /\ done \in 0..admitted
    /\ headAttempts \in 0..MaxAttempts
    /\ exhausted \in BOOLEAN
    /\ (running = NoTicket \/ (running.seq \in 1..MaxInputs /\ running.owner.epoch \in 1..MaxEpoch))
    /\ \A s \in 1..MaxInputs : committedCount[s] \in 0..2
    /\ \A s \in 1..MaxInputs : claimStatus[s] \in {"None", "Claimed", "Delivered", "Unknown", "Failed"}
    /\ maxSeenEpoch \in 0..MaxEpoch

Init ==
    /\ owner = NoOwner
    /\ drainingTo = NoWorker
    /\ admitted = 0
    /\ done = 0
    /\ headAttempts = 0
    /\ exhausted = FALSE
    /\ deadLetters = <<>>
    /\ running = NoTicket
    /\ inFlightWorkers = {}
    /\ committedCount = [s \in 1..MaxInputs |-> 0]
    /\ outbox = <<>>
    /\ claimStatus = [s \in 1..MaxInputs |-> "None"]
    /\ claimOwner = [s \in 1..MaxInputs |-> NoOwner]
    /\ deliveredCount = [s \in 1..MaxInputs |-> 0]
    /\ maxSeenEpoch = 0

\* Admit a new client input into the chat inbox.
Admit ==
    /\ admitted < MaxInputs
    /\ admitted' = admitted + 1
    /\ UNCHANGED <<
        owner, drainingTo, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, outbox, claimStatus, claimOwner,
        deliveredCount, maxSeenEpoch
       >>

\* First Claim assigns an unowned chat to worker `w` at epoch 1.
Claim(w) ==
    /\ owner = NoOwner
    /\ owner' = [w |-> w, epoch |-> 1]
    /\ maxSeenEpoch' = 1
    /\ UNCHANGED <<
        drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, outbox, claimStatus, claimOwner,
        deliveredCount
       >>

\* Current owner starts head turn `seq = done + 1` when idle, not draining, and NOT exhausted.
Begin ==
    /\ owner /= NoOwner
    /\ drainingTo = NoWorker
    /\ running = NoTicket
    /\ ~exhausted
    /\ done < admitted
    /\ LET ticket == [owner |-> owner, seq |-> done + 1] IN
        /\ running' = ticket
        /\ inFlightWorkers' = inFlightWorkers \cup {ticket}
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        committedCount, outbox, claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

\* Worker (current OR stale!) attempts Finish(ticket, idemp).
Finish(ticket, idemp) ==
    /\ ticket \in inFlightWorkers
    /\ IF running = ticket /\ owner = ticket.owner THEN
           /\ done' = ticket.seq
           /\ headAttempts' = 0
           /\ exhausted' = FALSE
           /\ running' = NoTicket
           /\ committedCount' = [committedCount EXCEPT ![ticket.seq] = @ + 1]
           /\ outbox' = Append(outbox, [seq |-> ticket.seq, idemp |-> idemp])
           /\ inFlightWorkers' = inFlightWorkers \ {ticket}
       ELSE
           \* Stale worker finish is strictly fenced (rejected without mutating state).
           /\ inFlightWorkers' = inFlightWorkers \ {ticket}
           /\ UNCHANGED <<done, headAttempts, exhausted, running, committedCount, outbox>>
    /\ UNCHANGED <<
        owner, drainingTo, admitted, deadLetters,
        claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

\* Handler Fail increments attempts, bumps epoch, and marks `exhausted` at MaxAttempts.
Fail(ticket) ==
    /\ ticket \in inFlightWorkers
    /\ running = ticket
    /\ owner = ticket.owner
    /\ owner.epoch < MaxEpoch
    /\ LET nextAttempts == IF headAttempts < MaxAttempts THEN headAttempts + 1 ELSE MaxAttempts IN
        /\ owner' = [w |-> owner.w, epoch |-> owner.epoch + 1]
        /\ maxSeenEpoch' = owner.epoch + 1
        /\ headAttempts' = nextAttempts
        /\ exhausted' = (nextAttempts >= MaxAttempts)
        /\ running' = NoTicket
        /\ drainingTo' = NoWorker
        /\ inFlightWorkers' = inFlightWorkers \ {ticket}
        /\ UNCHANGED <<
            admitted, done, deadLetters, committedCount, outbox,
            claimStatus, claimOwner, deliveredCount
           >>

\* Operator unblocks an Exhausted head by dead-lettering it with audit trail.
DeadLetterHead ==
    /\ owner /= NoOwner
    /\ running = NoTicket
    /\ exhausted
    /\ done < admitted
    /\ LET headSeq == done + 1 IN
        /\ done' = headSeq
        /\ headAttempts' = 0
        /\ exhausted' = FALSE
        /\ deadLetters' = Append(deadLetters, headSeq)
        /\ UNCHANGED <<
            owner, drainingTo, admitted, running, inFlightWorkers,
            committedCount, outbox, claimStatus, claimOwner, deliveredCount, maxSeenEpoch
           >>

\* Operator unblocks an Exhausted head by resetting its attempt counter for retry.
ResetAttempts ==
    /\ owner /= NoOwner
    /\ running = NoTicket
    /\ exhausted
    /\ headAttempts' = 0
    /\ exhausted' = FALSE
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, deadLetters, running, inFlightWorkers,
        committedCount, outbox, claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

\* Planned handoff step 1: Drain towards target worker `to /= owner.w`.
Drain(to) ==
    /\ owner /= NoOwner
    /\ drainingTo = NoWorker
    /\ to /= owner.w
    /\ drainingTo' = to
    /\ UNCHANGED <<
        owner, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, outbox,
        claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

\* Planned handoff step 2a: Activate transfers idle chat to `drainingTo` in epoch + 1.
\* Notice consensus-replicated `claimStatus` (including `Unknown`!) survives intact!
Activate ==
    /\ owner /= NoOwner
    /\ drainingTo /= NoWorker
    /\ running = NoTicket
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> drainingTo, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, headAttempts, exhausted, deadLetters, running, inFlightWorkers,
        committedCount, outbox, claimStatus, claimOwner, deliveredCount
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
        admitted, done, headAttempts, exhausted, deadLetters, running, inFlightWorkers,
        committedCount, outbox, claimStatus, claimOwner, deliveredCount
       >>

\* Quorum failure recovery fences old owner into epoch + 1 while preserving consensus `claimStatus`!
Recover(to) ==
    /\ owner /= NoOwner
    /\ to /= owner.w
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> to, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ running' = NoTicket
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, headAttempts, exhausted, deadLetters, inFlightWorkers,
        committedCount, outbox, claimStatus, claimOwner, deliveredCount
       >>

(* ------------ Consensus-Replicated External Delivery & Outbox ------------ *)

\* Step 1 (Command::ClaimIntent): Replicate pre-send claim into consensus before calling receiver.
\* If an earlier non-idempotent claim existed from a dead owner, new owner MUST mark it Unknown instead!
ClaimIntent ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ (claimStatus[h.seq] = "None"
            \/ (claimStatus[h.seq] = "Claimed" /\ h.idemp /\ claimOwner[h.seq] /= owner))
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Claimed"]
        /\ claimOwner' = [claimOwner EXCEPT ![h.seq] = owner]
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, outbox, deliveredCount, maxSeenEpoch
       >>

\* Step 2a (DeliveryOutcome::Delivered + Command::Ack): Confirmed send -> Delivered & pop head.
DeliverAndAckHead ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ claimOwner[h.seq] = owner
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Delivered"]
        /\ deliveredCount' = [deliveredCount EXCEPT ![h.seq] = @ + 1]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, claimOwner, maxSeenEpoch
       >>

\* Step 2b (DeliveryOutcome::Rejected -> Command::ReleaseIntentClaim):
\* Receiver explicitly rejected BEFORE side effect -> release claim back to None WITHOUT Unknown!
ReleaseRejectedIntent ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ claimOwner[h.seq] = owner
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "None"]
        /\ claimOwner' = [claimOwner EXCEPT ![h.seq] = NoOwner]
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, outbox, deliveredCount, maxSeenEpoch
       >>

\* Step 2c (DeliveryOutcome::Unknown or failover over non-idempotent Claimed -> Command::MarkIntentUnknown):
\* Ambiguous external send outcome: idempotent effects may retry; non-idempotent MUST enter
\* consensus `Unknown`, blocking ALL subsequent effects across ALL nodes & failovers!
DeliverAmbiguousOrFailover ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ deliveredCount[h.seq] < 2
        /\ IF h.idemp THEN
               /\ claimOwner[h.seq] = owner
               /\ deliveredCount' = [deliveredCount EXCEPT ![h.seq] = @ + 1]
               /\ UNCHANGED <<claimStatus, claimOwner>>
           ELSE
               /\ IF claimOwner[h.seq] = owner
                  THEN deliveredCount' = [deliveredCount EXCEPT ![h.seq] = @ + 1]
                  ELSE UNCHANGED deliveredCount
               /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Unknown"]
               /\ UNCHANGED claimOwner
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, outbox, maxSeenEpoch
       >>

\* Step 3 (Command::ReconcileIntent): Authorized operator resolves an Unknown head.
ReconcileUnknownConfirm ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Unknown"
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Delivered"]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, claimOwner, deliveredCount, maxSeenEpoch
       >>

ReconcileUnknownMarkFailed ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Unknown"
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Failed"]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        running, inFlightWorkers, committedCount, claimOwner, deliveredCount, maxSeenEpoch
       >>

Next ==
    \/ Admit
    \/ \E w \in Workers : Claim(w)
    \/ Begin
    \/ \E t \in inFlightWorkers, idemp \in BOOLEAN : Finish(t, idemp)
    \/ \E t \in inFlightWorkers : Fail(t)
    \/ DeadLetterHead
    \/ ResetAttempts
    \/ \E w \in Workers : Drain(w)
    \/ Activate
    \/ AbortHandoff
    \/ \E w \in Workers : Recover(w)
    \/ ClaimIntent
    \/ DeliverAndAckHead
    \/ ReleaseRejectedIntent
    \/ DeliverAmbiguousOrFailover
    \/ ReconcileUnknownConfirm
    \/ ReconcileUnknownMarkFailed

Spec == Init /\ [][Next]_vars

(* =========================== SAFETY INVARIANTS =========================== *)

\* Owner epoch is strictly monotonic and never regresses.
EpochMonotonic ==
    owner /= NoOwner => owner.epoch = maxSeenEpoch

\* Every admitted turn sequence commits at most ONCE (no split-brain double finish).
NoDuplicateTurnCommit ==
    \A s \in 1..MaxInputs : committedCount[s] <= 1

\* Exact accounting: every sequence <= done was either committed ONCE or dead-lettered ONCE (never both!).
DeadLetterSet == { deadLetters[i] : i \in 1..Len(deadLetters) }

DoneMatchesCommittedOrDeadLettered ==
    \A s \in 1..MaxInputs :
        /\ (s <= done) <=> (committedCount[s] = 1 \/ s \in DeadLetterSet)
        /\ ~(committedCount[s] = 1 /\ s \in DeadLetterSet)

\* An Exhausted head NEVER starts a new running turn until DeadLetterHead or ResetAttempts.
ExhaustedBlocksBegin ==
    exhausted => running = NoTicket

\* An active running turn ALWAYS belongs to the current owner and next contiguous seq.
InFlightMatchesCurrentOwner ==
    running /= NoTicket =>
        /\ owner /= NoOwner
        /\ running.owner = owner
        /\ running.seq = done + 1

\* Outbox entries are strictly ascending by sequence number (FIFO head Ack only).
OutboxStrictlyOrdered ==
    \A i \in 1..(Len(outbox) - 1) : outbox[i].seq < outbox[i + 1].seq

\* A non-idempotent effect is NEVER automatically delivered more than once, even across failover!
NonIdempotentAtMostOnceAutoSend ==
    \A i \in 1..Len(outbox) :
        (~outbox[i].idemp) => deliveredCount[outbox[i].seq] <= 1

\* An Unknown head effect blocks ALL later outbox entries across ALL workers & failovers!
UnknownHeadBlocksTail ==
    (Len(outbox) > 1 /\ claimStatus[Head(outbox).seq] = "Unknown")
    => \A i \in 2..Len(outbox) :
        claimStatus[outbox[i].seq] = "None" /\ deliveredCount[outbox[i].seq] = 0

=============================================================================
