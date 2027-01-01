------------------------- MODULE RelegaConsensusTrace -------------------------
(*
 * Strict Automated Trace Refinement validator verifying that multi-leader
 * NDJSON execution traces emitted by the real Rust `relega_cluster::Replica`
 * refine `RelegaConsensus!Next` step-for-step with FULL state equality:
 *   - exact log contents `diskLog'[v]` (not just lengths!),
 *   - full `diskPromised'[v]` `(counter, node)`,
 *   - full multi-slot `diskAccepted'[v]` counters,
 *   - volatile `steadyBallot'[v]` `(counter, node)` and `lastSteadySlot'[v]`.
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
    \/ /\ ev.action = "SendPrePrepare"
       /\ SendPrePrepare(ev.node, ev.ballot_c)
    \/ /\ ev.action = "HandlePrePrepare"
       /\ \E m \in msgs :
            /\ m.type = "PrePrepare"
            /\ m.b = [c |-> ev.ballot_c, n |-> ev.ballot_n]
            /\ HandlePrePrepare(ev.node, m)
    \/ /\ ev.action = "SendPrepare"
       /\ SendPrepare(ev.node, ev.ballot_c)
    \/ /\ ev.action = "HandlePrepare"
       /\ \E m \in msgs :
            /\ m.type = "Prepare"
            /\ m.slot = ev.slot
            /\ m.b = [c |-> ev.ballot_c, n |-> ev.ballot_n]
            /\ HandlePrepare(ev.node, m)
    \/ /\ ev.action = "HandleReject"
       /\ \E m \in msgs :
            /\ m.type = "Reject"
            /\ m.to = ev.node
            /\ HandleReject(ev.node, m)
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
    \/ /\ ev.action = "BufferDecide"
       /\ BufferDecide(ev.node, ev.slot, [c |-> ev.ballot_c, n |-> ev.ballot_n], ev.val)
    \/ /\ ev.action = "FlushDecidedBuffer"
       /\ FlushDecidedBuffer(ev.node)
    \/ /\ ev.action = "Decide"
       /\ Decide(ev.node, ev.slot, [c |-> ev.ballot_c, n |-> ev.ballot_n], ev.val)
    \/ /\ ev.action = "HandleLearn"
       /\ \E m \in msgs :
            /\ m.type = "Learn"
            /\ m.slot = ev.slot
            /\ HandleLearn(ev.node, m)
    \/ /\ ev.action = "SendReadHeartbeat"
       /\ SendReadHeartbeat(ev.node)
    \/ /\ ev.action = "HandleReadHeartbeat"
       /\ \E m \in msgs :
            /\ m.type = "ReadHeartbeat"
            /\ HandleReadHeartbeat(ev.node, m)
    \/ /\ ev.action = "CompleteReadIndex"
       /\ \E r \in pendingReads : r.node = ev.node /\ CompleteReadIndex(ev.node, r)
    \/ /\ ev.action = "StartColdRead"
       /\ StartColdRead(ev.node)
    \/ /\ ev.action = "CompleteColdRead"
       /\ \E r \in coldReads : r.node = ev.node /\ CompleteColdRead(ev.node, r)
    \/ /\ ev.action = "TransferLeadership"
       /\ TransferLeadership(ev.node, ev.target)
    \/ /\ ev.action = "Crash"
       /\ Crash(ev.node)
    \/ /\ ev.action = "Restart"
       /\ Restart(ev.node)

MatchesPostState(ev) ==
    /\ \A v \in Voters : diskLog'[v] = ev.logs[v]
    /\ \A v \in Voters : diskPromised'[v].c = ev.promised_c[v]
    /\ \A v \in Voters : diskPromised'[v].n = ev.promised_n[v]
    /\ \A v \in Voters :
        \A s \in 1..MaxSlot : diskAccepted'[v][s].b.c = ev.accepted_c[v][s]
    /\ \A v \in Voters : steadyBallot'[v].c = ev.steady_c[v]
    /\ \A v \in Voters : steadyBallot'[v].n = ev.steady_n[v]
    /\ \A v \in Voters : lastSteadySlot'[v] = ev.last_steady[v]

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
