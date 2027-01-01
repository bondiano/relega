------------------------- MODULE RelegaOwnershipTrace -------------------------
(*
 * Automated Trace Refinement validator verifying that concrete NDJSON actor
 * lifecycle traces emitted by the real Rust `relega_cluster::Machine` refine
 * `RelegaOwnershipHandoff!Next` step-for-step with exact post-state agreement.
 *
 * Run via `cargo relega tla --trace`.
 *)

EXTENDS RelegaOwnershipHandoff, RelegaOwnershipTraceData

VARIABLE pc

traceVars == <<vars, pc>>

TraceInit ==
    /\ Init
    /\ pc = 1

StepAction(ev) ==
    \/ (ev.action = "Admit" /\ Admit)
    \/ (ev.action = "Claim" /\ Claim(ev.worker))
    \/ (ev.action = "Begin" /\ Begin)
    \/ (ev.action = "Finish" /\ \E t \in inFlightWorkers : t.seq = ev.seq /\ Finish(t, ev.idemp))
    \/ (ev.action = "Fail" /\ \E t \in inFlightWorkers : t.seq = ev.seq /\ Fail(t))
    \/ (ev.action = "DeadLetterHead" /\ DeadLetterHead)
    \/ (ev.action = "ReplayDeadLetter" /\ ReplayDeadLetter)
    \/ (ev.action = "PruneReceipts" /\ PruneReceipts)
    \/ (ev.action = "ResetAttempts" /\ ResetAttempts)
    \/ (ev.action = "Drain" /\ Drain(ev.worker))
    \/ (ev.action = "Activate" /\ Activate)
    \/ (ev.action = "AbortHandoff" /\ AbortHandoff)
    \/ (ev.action = "Recover" /\ Recover(ev.worker))
    \/ (ev.action = "ClaimIntent" /\ ClaimIntent)
    \/ (ev.action = "DeliverAndAckHead" /\ DeliverAndAckHead)
    \/ (ev.action = "ReleaseRejectedIntent" /\ ReleaseRejectedIntent)
    \/ (ev.action = "DeliverAmbiguousOrFailover" /\ DeliverAmbiguousOrFailover)
    \/ (ev.action = "ReconcileUnknownConfirm" /\ ReconcileUnknownConfirm)
    \/ (ev.action = "ReconcileUnknownMarkFailed" /\ ReconcileUnknownMarkFailed)

MatchesPostState(ev) ==
    /\ (IF owner' = NoOwner THEN "NONE" ELSE owner'.w) = ev.owner_w
    /\ (IF owner' = NoOwner THEN 0 ELSE owner'.epoch) = ev.owner_epoch
    /\ done' = ev.done
    /\ exhausted' = ev.exhausted
    /\ Len(deadLetters') = ev.dead_letters
    /\ Len(outbox') = ev.outbox_len

TraceStep ==
    /\ pc <= Len(Trace)
    /\ StepAction(Trace[pc])
    /\ MatchesPostState(Trace[pc])
    /\ pc' = pc + 1

TraceDone ==
    /\ pc = Len(Trace) + 1
    /\ UNCHANGED traceVars

TraceNext == TraceStep \/ TraceDone

TraceSpec ==
    /\ TraceInit
    /\ [][TraceNext]_traceVars
    /\ WF_traceVars(TraceStep)

TraceRefined == <>(pc = Len(Trace) + 1)

=============================================================================
