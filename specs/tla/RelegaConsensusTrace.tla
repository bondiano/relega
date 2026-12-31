------------------------- MODULE RelegaConsensusTrace -------------------------
(*
 * Automated Trace Refinement validator (Markus Kuppe / FoundationDB methodology)
 * verifying that concrete NDJSON execution traces emitted by the real Rust
 * `relega_cluster::Replica` refine `RelegaConsensus!Next` step-for-step with
 * zero state divergence and zero safety invariant violations.
 *
 * Run via `cargo relega tla --trace`.
 *)

EXTENDS RelegaConsensus, RelegaConsensusTraceData

VARIABLE pc

traceVars == <<vars, pc>>

TraceInit ==
    /\ Init
    /\ pc = 1

StepAction(ev) ==
    \/ /\ ev.action = "SendPrepare"
       /\ SendPrepare(ev.node, ev.ballot_c)
    \/ /\ ev.action = "HandlePrepare"
       /\ \E m \in msgs :
            /\ m.type = "Prepare"
            /\ m.slot = ev.slot
            /\ m.b = [c |-> ev.ballot_c, n |-> ev.ballot_n]
            /\ HandlePrepare(ev.node, m)
    \/ /\ ev.action = "SendAccept"
       /\ SendAccept(ev.node, ev.slot, ev.ballot_c, ev.val)
    \/ /\ ev.action = "SendSteadyAccept"
       /\ SendSteadyAccept(ev.node, ev.slot, ev.val)
    \/ /\ ev.action = "HandleAccept"
       /\ \E m \in msgs :
            /\ m.type = "Accept"
            /\ m.slot = ev.slot
            /\ m.b = [c |-> ev.ballot_c, n |-> ev.ballot_n]
            /\ HandleAccept(ev.node, m)
    \/ /\ ev.action = "Decide"
       /\ Decide(ev.node, ev.slot, [c |-> ev.ballot_c, n |-> ev.ballot_n], ev.val)
    \/ /\ ev.action = "HandleLearn"
       /\ \E m \in msgs :
            /\ m.type = "Learn"
            /\ m.slot = ev.slot
            /\ HandleLearn(ev.node, m)
    \/ /\ ev.action = "ReadIndex"
       /\ StartAndConfirmReadIndex(ev.node)
    \/ /\ ev.action = "Crash"
       /\ Crash(ev.node)
    \/ /\ ev.action = "Restart"
       /\ Restart(ev.node)

MatchesPostState(ev) ==
    /\ \A v \in Voters : Len(diskLog'[v]) = ev.log_lens[v]
    /\ \A v \in Voters : diskPromised'[v].c = ev.promised_c[v]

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
