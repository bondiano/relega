----------------------- MODULE RelegaOwnershipHandoff -----------------------
(*
 * Formal TLA+ specification of Relega v0.4.0+ single-owner actor lifecycle,
 * live handoff (`Drain`/`Activate`/`Abort`/`Recover`), epoch fencing,
 * consensus-replicated delivery claims (`ClaimIntent` + retries,
 * `ReleaseIntentClaim` on `Rejected`, `MarkIntentUnknown`, `ReconcileIntent`,
 * strict `owner_epoch` fencing on `Ack`), `Exhausted` unblocking
 * (`DeadLetterHead`, `AutoDeadLetter`, `ResetAttempts`, `ReplayDeadLetter`),
 * and safe `PruneReceipts` preserving unfinished inbox entries.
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
    exhausted,      \* TRUE iff headAttempts >= MaxAttempts
    deadLetters,    \* Sequence of dead-lettered sequence numbers
    replayedDls,    \* SUBSET (1..MaxInputs): dead-lettered entries replayed once
    prunedUpTo,     \* Receipt pruning high-water mark (MUST stay <= done!)
    running,        \* NoTicket or [owner, seq]
    inFlightWorkers,\* Set of tickets believed active by workers (including stale/paused!)
    committedCount, \* [1..MaxInputs -> Nat]: number of times each seq was committed via Finish
    outbox,         \* Sequence of pending effects [seq, idemp]
    claimStatus,    \* [1..MaxInputs -> {"None", "Claimed", "Delivered", "Unknown", "Failed"}]
    claimOwner,     \* [1..MaxInputs -> OptOwners]
    deliveredCount, \* [1..MaxInputs -> Nat]: number of external deliveries executed
    maxSeenEpoch    \* Ghost variable proving epoch never decreases

vars == <<
    owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
    replayedDls, prunedUpTo, running, inFlightWorkers, committedCount, outbox,
    claimStatus, claimOwner, deliveredCount, maxSeenEpoch
>>

TypeOK ==
    /\ (owner = NoOwner \/ (owner.w \in Workers /\ owner.epoch \in 1..MaxEpoch))
    /\ drainingTo \in Workers \cup {NoWorker}
    /\ admitted \in 0..MaxInputs
    /\ done \in 0..admitted
    /\ headAttempts \in 0..MaxAttempts
    /\ exhausted \in BOOLEAN
    /\ replayedDls \subseteq (1..MaxInputs)
    /\ prunedUpTo \in 0..admitted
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
    /\ replayedDls = {}
    /\ prunedUpTo = 0
    /\ running = NoTicket
    /\ inFlightWorkers = {}
    /\ committedCount = [s \in 1..MaxInputs |-> 0]
    /\ outbox = <<>>
    /\ claimStatus = [s \in 1..MaxInputs |-> "None"]
    /\ claimOwner = [s \in 1..MaxInputs |-> NoOwner]
    /\ deliveredCount = [s \in 1..MaxInputs |-> 0]
    /\ maxSeenEpoch = 0

Admit ==
    /\ admitted < MaxInputs
    /\ admitted' = admitted + 1
    /\ UNCHANGED <<
        owner, drainingTo, done, headAttempts, exhausted, deadLetters,
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        outbox, claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

Claim(w) ==
    /\ owner = NoOwner
    /\ owner' = [w |-> w, epoch |-> 1]
    /\ maxSeenEpoch' = 1
    /\ UNCHANGED <<
        drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        outbox, claimStatus, claimOwner, deliveredCount
       >>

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
        replayedDls, prunedUpTo, committedCount, outbox, claimStatus,
        claimOwner, deliveredCount, maxSeenEpoch
       >>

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
           /\ inFlightWorkers' = inFlightWorkers \ {ticket}
           /\ UNCHANGED <<done, headAttempts, exhausted, running, committedCount, outbox>>
    /\ UNCHANGED <<
        owner, drainingTo, admitted, deadLetters, replayedDls, prunedUpTo,
        claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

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
            admitted, done, deadLetters, replayedDls, prunedUpTo, committedCount,
            outbox, claimStatus, claimOwner, deliveredCount
           >>

\* Automatic dead-lettering policy when head reaches MaxAttempts on Fail!
AutoDeadLetter(ticket) ==
    /\ ticket \in inFlightWorkers
    /\ running = ticket
    /\ owner = ticket.owner
    /\ owner.epoch < MaxEpoch
    /\ headAttempts + 1 >= MaxAttempts
    /\ done < admitted
    /\ LET headSeq == done + 1 IN
        /\ owner' = [w |-> owner.w, epoch |-> owner.epoch + 1]
        /\ maxSeenEpoch' = owner.epoch + 1
        /\ done' = headSeq
        /\ headAttempts' = 0
        /\ exhausted' = FALSE
        /\ deadLetters' = Append(deadLetters, headSeq)
        /\ running' = NoTicket
        /\ drainingTo' = NoWorker
        /\ inFlightWorkers' = inFlightWorkers \ {ticket}
        /\ UNCHANGED <<
            admitted, replayedDls, prunedUpTo, committedCount,
            outbox, claimStatus, claimOwner, deliveredCount
           >>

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
            owner, drainingTo, admitted, replayedDls, prunedUpTo, running,
            inFlightWorkers, committedCount, outbox, claimStatus, claimOwner,
            deliveredCount, maxSeenEpoch
           >>

\* Replay a dead-lettered entry as a fresh inbox item (when capacity allows), marking it replayed.
ReplayDeadLetter ==
    /\ owner /= NoOwner
    /\ running = NoTicket
    /\ Len(deadLetters) > 0
    /\ admitted < MaxInputs
    /\ \E i \in 1..Len(deadLetters) :
        LET dlSeq == deadLetters[i] IN
            /\ dlSeq \notin replayedDls
            /\ replayedDls' = replayedDls \cup {dlSeq}
            /\ admitted' = admitted + 1
            /\ UNCHANGED <<
                owner, drainingTo, done, headAttempts, exhausted, deadLetters,
                prunedUpTo, running, inFlightWorkers, committedCount, outbox,
                claimStatus, claimOwner, deliveredCount, maxSeenEpoch
               >>

\* Prune historical receipts strictly <= done (NEVER prunes unfinished inbox entries!).
PruneReceipts ==
    /\ prunedUpTo < done
    /\ prunedUpTo' = done
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        replayedDls, running, inFlightWorkers, committedCount, outbox,
        claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

ResetAttempts ==
    /\ owner /= NoOwner
    /\ running = NoTicket
    /\ exhausted
    /\ headAttempts' = 0
    /\ exhausted' = FALSE
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, deadLetters, replayedDls, prunedUpTo,
        running, inFlightWorkers, committedCount, outbox, claimStatus,
        claimOwner, deliveredCount, maxSeenEpoch
       >>

Drain(to) ==
    /\ owner /= NoOwner
    /\ drainingTo = NoWorker
    /\ to /= owner.w
    /\ drainingTo' = to
    /\ UNCHANGED <<
        owner, admitted, done, headAttempts, exhausted, deadLetters,
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        outbox, claimStatus, claimOwner, deliveredCount, maxSeenEpoch
       >>

Activate ==
    /\ owner /= NoOwner
    /\ drainingTo /= NoWorker
    /\ running = NoTicket
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> drainingTo, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, headAttempts, exhausted, deadLetters, replayedDls,
        prunedUpTo, running, inFlightWorkers, committedCount, outbox,
        claimStatus, claimOwner, deliveredCount
       >>

AbortHandoff ==
    /\ owner /= NoOwner
    /\ drainingTo /= NoWorker
    /\ running = NoTicket
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> owner.w, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, headAttempts, exhausted, deadLetters, replayedDls,
        prunedUpTo, running, inFlightWorkers, committedCount, outbox,
        claimStatus, claimOwner, deliveredCount
       >>

Recover(to) ==
    /\ owner /= NoOwner
    /\ to /= owner.w
    /\ owner.epoch < MaxEpoch
    /\ owner' = [w |-> to, epoch |-> owner.epoch + 1]
    /\ maxSeenEpoch' = owner.epoch + 1
    /\ running' = NoTicket
    /\ drainingTo' = NoWorker
    /\ UNCHANGED <<
        admitted, done, headAttempts, exhausted, deadLetters, replayedDls,
        prunedUpTo, inFlightWorkers, committedCount, outbox, claimStatus,
        claimOwner, deliveredCount
       >>

(* ------------ Consensus-Replicated External Delivery & Outbox ------------ *)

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
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        outbox, deliveredCount, maxSeenEpoch
       >>

\* Strict owner_epoch fencing on Ack: ONLY the exact current owner epoch may Ack head!
DeliverAndAckHead ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ claimOwner[h.seq] = owner
        /\ claimOwner[h.seq].epoch = owner.epoch
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Delivered"]
        /\ deliveredCount' = [deliveredCount EXCEPT ![h.seq] = @ + 1]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        claimOwner, maxSeenEpoch
       >>

\* Stale-epoch Ack is strictly fenced (rejected without mutating outbox or claimStatus).
StaleAckFenced ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Claimed"
        /\ claimOwner[h.seq].epoch < owner.epoch
    /\ UNCHANGED vars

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
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        outbox, deliveredCount, maxSeenEpoch
       >>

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
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        outbox, maxSeenEpoch
       >>

ReconcileUnknownConfirm ==
    /\ owner /= NoOwner
    /\ Len(outbox) > 0
    /\ LET h == Head(outbox) IN
        /\ claimStatus[h.seq] = "Unknown"
        /\ claimStatus' = [claimStatus EXCEPT ![h.seq] = "Delivered"]
        /\ outbox' = Tail(outbox)
    /\ UNCHANGED <<
        owner, drainingTo, admitted, done, headAttempts, exhausted, deadLetters,
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        claimOwner, deliveredCount, maxSeenEpoch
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
        replayedDls, prunedUpTo, running, inFlightWorkers, committedCount,
        claimOwner, deliveredCount, maxSeenEpoch
       >>

Next ==
    \/ Admit
    \/ \E w \in Workers : Claim(w)
    \/ Begin
    \/ \E t \in inFlightWorkers, idemp \in BOOLEAN : Finish(t, idemp)
    \/ \E t \in inFlightWorkers : Fail(t)
    \/ \E t \in inFlightWorkers : AutoDeadLetter(t)
    \/ DeadLetterHead
    \/ ReplayDeadLetter
    \/ PruneReceipts
    \/ ResetAttempts
    \/ \E w \in Workers : Drain(w)
    \/ Activate
    \/ AbortHandoff
    \/ \E w \in Workers : Recover(w)
    \/ ClaimIntent
    \/ DeliverAndAckHead
    \/ StaleAckFenced
    \/ ReleaseRejectedIntent
    \/ DeliverAmbiguousOrFailover
    \/ ReconcileUnknownConfirm
    \/ ReconcileUnknownMarkFailed

Spec == Init /\ [][Next]_vars

(* =========================== SAFETY INVARIANTS =========================== *)

EpochMonotonic ==
    owner /= NoOwner => owner.epoch = maxSeenEpoch

NoDuplicateTurnCommit ==
    \A s \in 1..MaxInputs : committedCount[s] <= 1

DeadLetterSet == { deadLetters[i] : i \in 1..Len(deadLetters) }

DoneMatchesCommittedOrDeadLettered ==
    \A s \in 1..MaxInputs :
        /\ (s <= done) <=> (committedCount[s] = 1 \/ s \in DeadLetterSet)
        /\ ~(committedCount[s] = 1 /\ s \in DeadLetterSet)

ExhaustedBlocksBegin ==
    exhausted => running = NoTicket

InFlightMatchesCurrentOwner ==
    running /= NoTicket =>
        /\ owner /= NoOwner
        /\ running.owner = owner
        /\ running.seq = done + 1

OutboxStrictlyOrdered ==
    \A i \in 1..(Len(outbox) - 1) : outbox[i].seq < outbox[i + 1].seq

NonIdempotentAtMostOnceAutoSend ==
    \A i \in 1..Len(outbox) :
        (~outbox[i].idemp) => deliveredCount[outbox[i].seq] <= 1

UnknownHeadBlocksTail ==
    (Len(outbox) > 1 /\ claimStatus[Head(outbox).seq] = "Unknown")
    => \A i \in 2..Len(outbox) :
        claimStatus[outbox[i].seq] = "None" /\ deliveredCount[outbox[i].seq] = 0

PrunePreservesUnfinished ==
    prunedUpTo <= done

=============================================================================
