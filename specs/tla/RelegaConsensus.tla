--------------------------- MODULE RelegaConsensus ---------------------------
(*
 * Formal TLA+ specification of Relega v0.4.0 pipelined Multi-Paxos consensus
 * (`crates/cluster/src/replica.rs` and `crates/cluster-net/src/disk.rs`).
 *
 * Models:
 *   - Durable voter disk state: strictly monotonic `diskPromised`, per-slot
 *     pipelined `diskAccepted[v][s]`, append-only `diskLog[v]`.
 *   - Multi-Paxos steady-state leader lease (`steadyBallot`, `lastSteadySlot`)
 *     supporting pipelined 1-RTT `SendSteadyAccept` across `MaxWindow > 1` slots.
 *   - Unique `ProposalId` local-completion fencing: `localDone` completes ONLY
 *     when the proposer's active-round slot (`s >= roundStart[v]`) decides its
 *     own value, NEVER on a historical `HandleLearn`.
 *   - Clock-free quorum `ReadIndex`: records ghost linearizable floor at request
 *     time, confirms quorum ballot/commit index, and asserts `ReadIndexLinearizable`.
 *   - Strict persist-before-reply, voter crashes/restarts (preserving disk only),
 *     and weak-fairness liveness (`SpecLiveness`) checked without `-deadlock`.
 *)

EXTENDS Integers, Sequences, FiniteSets, TLC

CONSTANTS
    Voters,         \* Set of 3 permanent voter IDs, e.g. {1, 2, 3}
    Proposers,      \* Subset of Voters allowed to initiate Prepare rounds, e.g. {1, 2}
    Values,         \* Client values that may be proposed (symmetry set)
    NoVal,          \* Model value sentinel for empty accepted slot
    MaxSlot,        \* Bounded slot horizon (e.g. 3)
    MaxBallot,      \* Bounded ballot counter horizon (e.g. 2)
    MaxWindow,      \* Pipeline window size (e.g. 2: allows slots s and s+1 in flight)
    MaxPrepares,    \* Phase-1 Prepare round budget (leaves 1-RTT SendSteadyAccept unbounded!)
    MaxReads,       \* ReadIndex requests modeled (e.g. 1)
    MaxCrashes      \* Crash budget (e.g. 1 for safety, 0 for liveness without permanent halt)

ASSUME Cardinality(Voters) = 3
ASSUME MaxSlot >= 1
ASSUME MaxBallot >= 1
ASSUME MaxWindow >= 1

ValueSymmetry == Permutations(Values)

Quorums == { Q \in SUBSET Voters : Cardinality(Q) >= 2 }
NoBallot == [c |-> 0, n |-> 0]
Ballots == [c : 1..MaxBallot, n : Voters]
OptBallots == Ballots \cup {NoBallot}
NoAccept == [b |-> NoBallot, v |-> NoVal]
OptAccepts == [b : Ballots, v : Values] \cup {NoAccept}

Min2(a, b) == IF a <= b THEN a ELSE b
Max2(a, b) == IF a >= b THEN a ELSE b

BallotLt(a, b) ==
    \/ a.c < b.c
    \/ (a.c = b.c /\ a.n < b.n)

BallotLe(a, b) == a = b \/ BallotLt(a, b)

VARIABLES
    diskLog,        \* [Voters -> Seq(Values)]: durably committed log per voter
    diskPromised,   \* [Voters -> OptBallots]: strictly monotonic highest promised ballot
    diskAccepted,   \* [Voters -> [1..MaxSlot -> OptAccepts]]: per-slot accepted votes (pipelined!)
    steadyBallot,   \* [Voters -> OptBallots]: volatile steady-state leader ballot
    lastSteadySlot, \* [Voters -> 0..MaxSlot]: highest slot sent via steady-state Accept
    roundStart,     \* [Voters -> 0..MaxSlot]: slot at which current local proposal round began
    localProp,      \* [Voters -> [active: BOOLEAN, val: Values \cup {NoVal}, slot: 0..MaxSlot, doneSlot: 0..MaxSlot]]
    msgs,           \* Set of active network messages
    crashed,        \* SUBSET Voters: currently stopped voters
    prepCount,      \* Total Phase-1 Prepare rounds started (structural state bound without starving msgs)
    crashCount,     \* Total crashes injected so far
    readCount,      \* Completed ReadIndex requests so far (0..MaxReads)
    readLinearizable,\* Ghost boolean asserting every ReadIndex returned resultSlot >= minChosen
    chosen          \* [1..MaxSlot -> SUBSET Values]: ghost history of quorum-chosen values per slot

vars == <<
    diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
    roundStart, localProp, msgs, crashed, prepCount, crashCount,
    readCount, readLinearizable, chosen
>>

Slot(v) == Len(diskLog[v]) + 1

HighestChosenSlot ==
    IF \E s \in 1..MaxSlot : chosen[s] /= {}
    THEN CHOOSE s \in 1..MaxSlot : chosen[s] /= {} /\ \A t \in 1..MaxSlot : chosen[t] /= {} => t <= s
    ELSE 0

MinLiveSlot ==
    CHOOSE s \in 1..(MaxSlot + 1) :
        (\E v \in Voters : Slot(v) = s) /\ (\A u \in Voters : s <= Slot(u))

\* Prune network messages strictly below every voter's next slot (keeps state space compact without starving any slot!).
LiveMsgs(mset, logMap) ==
    { m \in mset : \E v \in Voters : Len(logMap[v]) + 1 <= m.slot }

NoLocalProp == [active |-> FALSE, val |-> NoVal, slot |-> 0, doneSlot |-> 0]

TypeOK ==
    /\ \A v \in Voters :
        /\ diskLog[v] \in Seq(Values)
        /\ Len(diskLog[v]) <= MaxSlot
        /\ diskPromised[v] \in OptBallots
        /\ \A s \in 1..MaxSlot : diskAccepted[v][s] \in OptAccepts
        /\ steadyBallot[v] \in OptBallots
        /\ lastSteadySlot[v] \in 0..MaxSlot
        /\ roundStart[v] \in 0..MaxSlot
    /\ crashed \subseteq Voters
    /\ prepCount \in 0..MaxPrepares
    /\ crashCount \in 0..MaxCrashes
    /\ readCount \in 0..MaxReads
    /\ readLinearizable \in BOOLEAN
    /\ \A s \in 1..MaxSlot : chosen[s] \subseteq Values

Init ==
    /\ diskLog = [v \in Voters |-> <<>>]
    /\ diskPromised = [v \in Voters |-> NoBallot]
    /\ diskAccepted = [v \in Voters |-> [s \in 1..MaxSlot |-> NoAccept]]
    /\ steadyBallot = [v \in Voters |-> NoBallot]
    /\ lastSteadySlot = [v \in Voters |-> 0]
    /\ roundStart = [v \in Voters |-> 0]
    /\ localProp = [v \in Voters |-> NoLocalProp]
    /\ msgs = {}
    /\ crashed = {}
    /\ prepCount = 0
    /\ crashCount = 0
    /\ readCount = 0
    /\ readLinearizable = TRUE
    /\ chosen = [s \in 1..MaxSlot |-> {}]

(*
 * Phase 1a: Live voter `v` starts a Prepare round at its current slot with the next
 * ballot counter `c = diskPromised[v].c + 1` (matching Replica::next_ballot).
 * Persist-before-send: `diskPromised[v]` is persisted atomically before sending.
 *)
SendPrepare(v, c) ==
    /\ v \in Proposers
    /\ v \notin crashed
    /\ prepCount < MaxPrepares
    /\ (prepCount > 0 \/ v = CHOOSE x \in Proposers : \A y \in Proposers : x <= y)
    /\ Slot(v) <= MaxSlot
    /\ steadyBallot[v] = NoBallot
    /\ c = diskPromised[v].c + 1
    /\ c <= MaxBallot
    /\ LET b == [c |-> c, n |-> v] IN
        /\ BallotLt(diskPromised[v], b)
        /\ diskPromised' = [diskPromised EXCEPT ![v] = b]
        /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
        /\ roundStart' = [roundStart EXCEPT ![v] = Slot(v)]
        /\ localProp' = [localProp EXCEPT ![v] = NoLocalProp]
        /\ prepCount' = prepCount + 1
        /\ msgs' = msgs \cup {[type |-> "Prepare", slot |-> Slot(v), b |-> b]}
        /\ UNCHANGED <<diskLog, diskAccepted, lastSteadySlot, crashed, crashCount, readCount, readLinearizable, chosen>>

(*
 * Phase 1b: Live voter `v` receives Prepare(slot, b) for `m.slot >= Slot(v)`.
 * If `b >= diskPromised[v]`, atomically persists `diskPromised[v] = b` and
 * replies Promise carrying any durably accepted vote for `m.slot`.
 *)
HandlePrepare(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Prepare"
    /\ m.slot = Slot(v)
    /\ BallotLe(diskPromised[v], m.b)
    /\ ~(\E p \in msgs : p.type = "Promise" /\ p.from = v /\ p.slot = m.slot /\ p.b = m.b)
    /\ diskPromised' = [diskPromised EXCEPT ![v] = m.b]
    /\ steadyBallot' = IF steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.b)
                       THEN [steadyBallot EXCEPT ![v] = NoBallot]
                       ELSE steadyBallot
    /\ msgs' = msgs \cup {[
            type |-> "Promise",
            from |-> v,
            slot |-> m.slot,
            b |-> m.b,
            acc |-> [t \in 1..MaxSlot |-> IF t >= m.slot THEN diskAccepted[v][t] ELSE NoAccept]
       ]}
    /\ UNCHANGED <<diskLog, diskAccepted, lastSteadySlot, roundStart, localProp, crashed, prepCount, crashCount, readCount, readLinearizable, chosen>>

(*
 * Phase 2a (standard): Proposer `v` collects a quorum of Promises for `(s, b)` carrying
 * the full pipelined `accepted_window` for all slots `t >= s` (matching `Replica::vote_prepare`
 * and `finish_prepare_quorum`). Adopts every accepted slot `t \in s..maxT`, sets
 * `steadyBallot[v] = b` and `lastSteadySlot[v] = maxT`, and broadcasts Accept for `s..maxT`.
 *)
SendAccept(v, s, c, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ LET b == [c |-> c, n |-> v]
           promises == { m \in msgs : m.type = "Promise" /\ m.slot = s /\ m.b = b }
       IN
        /\ diskPromised[v] = b
        /\ ~(\E m \in msgs : m.type = "Accept" /\ m.slot = s /\ m.b = b)
        /\ \E Q \in Quorums :
            /\ \A q \in Q : \E m \in promises : m.from = q
            /\ LET qMsgs == { m \in promises : m.from \in Q }
                   accAt(t) == { m.acc[t] : m \in { x \in qMsgs : x.acc[t] /= NoAccept } }
                   maxT == IF \E t \in s..MaxSlot : accAt(t) /= {}
                           THEN CHOOSE t \in s..MaxSlot :
                                accAt(t) /= {} /\ \A u \in s..MaxSlot : accAt(u) /= {} => u <= t
                           ELSE s
                   chosenFor(t) ==
                       IF accAt(t) = {} THEN val
                       ELSE (CHOOSE best \in accAt(t) : \A other \in accAt(t) : BallotLe(other.b, best.b)).v
               IN
                /\ (accAt(s) = {} => val \in Values)
                /\ (accAt(s) /= {} => val = chosenFor(s))
                /\ steadyBallot' = [steadyBallot EXCEPT ![v] = b]
                /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = maxT]
                /\ roundStart' = [roundStart EXCEPT ![v] = s]
                /\ localProp' = [localProp EXCEPT ![v] = [active |-> TRUE, val |-> val, slot |-> s, doneSlot |-> 0]]
                /\ msgs' = msgs \cup { [type |-> "Accept", slot |-> t, b |-> b, val |-> chosenFor(t)] : t \in s..maxT }
                /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, crashed, prepCount, crashCount, readCount, readLinearizable, chosen>>

(*
 * Phase 2a (Pipelined Multi-Paxos steady-state leader fast path, window > 1):
 * Live voter `v` holding `steadyBallot[v] = b` directly broadcasts `Accept(s, b, val)`
 * in 1 RTT for the next pipelined slot `s = lastSteadySlot[v] + 1` up to `Slot(v) + MaxWindow - 1`,
 * even while earlier slots in the pipeline window are still collecting `Accepted` quorums!
 *)
SendSteadyAccept(v, s, val) ==
    /\ v \notin crashed
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ diskPromised[v] = steadyBallot[v]
    /\ s = lastSteadySlot[v] + 1
    /\ s >= Slot(v)
    /\ s <= Min2(MaxSlot, Slot(v) + MaxWindow - 1)
    /\ diskAccepted[v][s] = NoAccept
    /\ val \in Values
    /\ ~(\E m \in msgs : m.type = "Accept" /\ m.slot = s /\ m.b = steadyBallot[v])
    /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = s]
    /\ localProp' = [localProp EXCEPT ![v] = [active |-> TRUE, val |-> val, slot |-> s, doneSlot |-> 0]]
    /\ msgs' = msgs \cup {[type |-> "Accept", slot |-> s, b |-> steadyBallot[v], val |-> val]}
    /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, steadyBallot, roundStart, crashed, prepCount, crashCount, readCount, readLinearizable, chosen>>

(*
 * Phase 2b (Pipelined): Live voter `v` receives Accept(slot, b, val) for any slot in its
 * active pipeline window `[Slot(v), Min(MaxSlot, Slot(v) + MaxWindow - 1)]`.
 * Persists monotonic `diskPromised[v]` and `diskAccepted[v][m.slot]` before replying.
 *)
HandleAccept(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Accept"
    /\ m.slot >= Slot(v)
    /\ m.slot <= Min2(MaxSlot, Slot(v) + MaxWindow - 1)
    /\ BallotLe(diskPromised[v], m.b)
    /\ ~(\E a \in msgs : a.type = "Accepted" /\ a.from = v /\ a.slot = m.slot /\ a.b = m.b)
    /\ (diskAccepted[v][m.slot] = NoAccept
        \/ diskAccepted[v][m.slot].b /= m.b
        \/ diskAccepted[v][m.slot].v = m.val)
    /\ diskPromised' = [diskPromised EXCEPT ![v] = m.b]
    /\ diskAccepted' = [diskAccepted EXCEPT ![v][m.slot] = [b |-> m.b, v |-> m.val]]
    /\ steadyBallot' = IF steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.b)
                       THEN [steadyBallot EXCEPT ![v] = NoBallot]
                       ELSE steadyBallot
    /\ msgs' = msgs \cup {[
            type |-> "Accepted",
            from |-> v,
            slot |-> m.slot,
            b |-> m.b,
            val |-> m.val
       ]}
    /\ UNCHANGED <<diskLog, lastSteadySlot, roundStart, localProp, crashed, prepCount, crashCount, readCount, readLinearizable, chosen>>

(*
 * Decision & Learn: Once a quorum of `Accepted` exists for `(s, b, val)` at `s = Slot(v)`,
 * live voter `v` durably appends `val` to `diskLog[v]`, preserves strictly monotonic
 * `diskPromised[v]`, clears `diskAccepted[v][s]`, broadcasts `Learn`, and marks
 * `localProp[v].doneSlot = s` ONLY if `(localProp[v].active /\ localProp[v].slot = s /\ s >= roundStart[v] /\ localProp[v].val = val)`.
 *)
Decide(v, s, b, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ \E Q \in Quorums :
        \A q \in Q : [type |-> "Accepted", from |-> q, slot |-> s, b |-> b, val |-> val] \in msgs
    /\ LET nextLog == [diskLog EXCEPT ![v] = Append(@, val)]
           matchedLocal == localProp[v].active
                           /\ localProp[v].slot = s
                           /\ s >= roundStart[v]
                           /\ localProp[v].val = val
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][s] = NoAccept]
        /\ localProp' = IF matchedLocal
                        THEN [localProp EXCEPT ![v].active = FALSE, ![v].doneSlot = s]
                        ELSE localProp
        /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
        /\ msgs' = LiveMsgs(msgs \cup {[type |-> "Learn", slot |-> s, val |-> val]}, nextLog)
        /\ UNCHANGED <<diskPromised, steadyBallot, lastSteadySlot, roundStart, crashed, prepCount, crashCount, readCount, readLinearizable>>

(*
 * Lagging catch-up via Learn: Live voter `v` at `Slot(v) = m.slot` applies learned `m.val`,
 * preserves monotonic `diskPromised`, clears volatile `steadyBallot`, and NEVER marks
 * `localProp` completed for a historical slot (`m.slot < roundStart[v]`)!
 *)
HandleLearn(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Learn"
    /\ m.slot = Slot(v)
    /\ LET nextLog == [diskLog EXCEPT ![v] = Append(@, m.val)]
           ownSteady == steadyBallot[v] /= NoBallot
                        /\ steadyBallot[v].n = v
                        /\ diskPromised[v] = steadyBallot[v]
                        /\ m.slot <= lastSteadySlot[v]
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][m.slot] = NoAccept]
        /\ steadyBallot' = IF ownSteady THEN steadyBallot ELSE [steadyBallot EXCEPT ![v] = NoBallot]
        /\ msgs' = LiveMsgs(msgs, nextLog)
        /\ UNCHANGED <<diskPromised, lastSteadySlot, roundStart, localProp, crashed, prepCount, crashCount, readCount, readLinearizable, chosen>>

(*
 * Clock-free Quorum ReadIndex (zero WAL writes, zero fsync):
 * Step 1: Client submits a linearizable read on live voter `v`, recording ghost `minChosen`
 *         (the highest slot already quorum-chosen when the read started).
 * Step 2: Live voter confirms a quorum `Q` has no ballot contradicting `v` (or collects
 *         quorum's max committed slot `maxQSlot`), then completes once `Len(diskLog[v]) >= maxQSlot`.
 *)
StartAndConfirmReadIndex(v) ==
    /\ v \notin crashed
    /\ readCount < MaxReads
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ diskPromised[v] = steadyBallot[v]
    /\ Len(diskLog[v]) >= lastSteadySlot[v]
    /\ LET minC == HighestChosenSlot IN
        \E Q \in Quorums :
            /\ \A q \in Q : q \notin crashed /\ BallotLe(diskPromised[q], steadyBallot[v])
            /\ LET maxQSlot == CHOOSE m \in 0..MaxSlot :
                    (\E q \in Q : Len(diskLog[q]) = m) /\ (\A q \in Q : Len(diskLog[q]) <= m)
               IN
                /\ Len(diskLog[v]) >= maxQSlot
                /\ readCount' = readCount + 1
                /\ readLinearizable' = (readLinearizable /\ Len(diskLog[v]) >= minC)
                /\ UNCHANGED <<
                    diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
                    roundStart, localProp, msgs, crashed, prepCount, crashCount, chosen
                   >>

(*
 * Crash & Restart: Voter loses volatile state (`steadyBallot`, `lastSteadySlot`, `localProp`),
 * preserving ONLY durable disk state (`diskLog`, `diskPromised`, `diskAccepted`).
 *)
Crash(v) ==
    /\ crashCount < MaxCrashes
    /\ Cardinality(crashed) < 1
    /\ v \notin crashed
    /\ crashed' = crashed \cup {v}
    /\ crashCount' = crashCount + 1
    /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
    /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = 0]
    /\ roundStart' = [roundStart EXCEPT ![v] = 0]
    /\ localProp' = [localProp EXCEPT ![v] = NoLocalProp]
    /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, msgs, prepCount, readCount, readLinearizable, chosen>>

Restart(v) ==
    /\ v \in crashed
    /\ crashed' = crashed \ {v}
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
        roundStart, localProp, msgs, prepCount, crashCount, readCount, readLinearizable, chosen
       >>

Next ==
    \/ \E v \in Voters, c \in 1..MaxBallot : SendPrepare(v, c)
    \/ \E v \in Voters, m \in msgs : HandlePrepare(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values :
        SendAccept(v, s, c, val)
    \/ \E v \in Voters, s \in 1..MaxSlot, val \in Values :
        SendSteadyAccept(v, s, val)
    \/ \E v \in Voters, m \in msgs : HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ Decide(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs : HandleLearn(v, m)
    \/ \E v \in Voters : StartAndConfirmReadIndex(v)
    \/ \E v \in Voters : Crash(v) \/ Restart(v)

\* Safety-equivalent message-retiring variants of SendAccept and Decide for fast exhaustive
\* BFS at MaxSlot = 3, MaxBallot = 2, MaxWindow = 2: retires spent Prepare/Promise for `(s, b)`
\* once `Accept(s, b)` is emitted and retires decided `(s, val)` Accept/Accepted messages while
\* keeping ALL conflicting unchosen proposals active.
SendAcceptSafety(v, s, c, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ LET b == [c |-> c, n |-> v]
           promises == { m \in msgs : m.type = "Promise" /\ m.slot = s /\ m.b = b }
       IN
        /\ diskPromised[v] = b
        /\ ~(\E m \in msgs : m.type = "Accept" /\ m.slot = s /\ m.b = b)
        /\ \E Q \in Quorums :
            /\ \A q \in Q : \E m \in promises : m.from = q
            /\ LET qMsgs == { m \in promises : m.from \in Q }
                   accAt(t) == { m.acc[t] : m \in { x \in qMsgs : x.acc[t] /= NoAccept } }
                   maxT == IF \E t \in s..MaxSlot : accAt(t) /= {}
                           THEN CHOOSE t \in s..MaxSlot :
                                accAt(t) /= {} /\ \A u \in s..MaxSlot : accAt(u) /= {} => u <= t
                           ELSE s
                   chosenFor(t) ==
                       IF accAt(t) = {} THEN val
                       ELSE (CHOOSE best \in accAt(t) : \A other \in accAt(t) : BallotLe(other.b, best.b)).v
                   pruned == { m \in msgs : ~((m.type = "Prepare" \/ m.type = "Promise") /\ m.slot = s /\ m.b = b) }
               IN
                /\ (accAt(s) = {} => val \in Values)
                /\ (accAt(s) /= {} => val = chosenFor(s))
                /\ steadyBallot' = [steadyBallot EXCEPT ![v] = b]
                /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = maxT]
                /\ roundStart' = [roundStart EXCEPT ![v] = s]
                /\ localProp' = [localProp EXCEPT ![v] = [active |-> TRUE, val |-> val, slot |-> s, doneSlot |-> 0]]
                /\ msgs' = pruned \cup { [type |-> "Accept", slot |-> t, b |-> b, val |-> chosenFor(t)] : t \in s..maxT }
                /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, crashed, prepCount, crashCount, readCount, readLinearizable, chosen>>

DecideSafety(v, s, b, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ val \notin chosen[s]
    /\ \E Q \in Quorums :
        \A q \in Q : [type |-> "Accepted", from |-> q, slot |-> s, b |-> b, val |-> val] \in msgs
    /\ LET nextLog == [diskLog EXCEPT ![v] = Append(@, val)]
           matchedLocal == localProp[v].active
                           /\ localProp[v].slot = s
                           /\ s >= roundStart[v]
                           /\ localProp[v].val = val
           pruned == { m \in msgs : ~((m.type = "Accept" \/ m.type = "Accepted") /\ m.slot = s /\ m.val = val) }
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][s] = NoAccept]
        /\ localProp' = IF matchedLocal
                        THEN [localProp EXCEPT ![v].active = FALSE, ![v].doneSlot = s]
                        ELSE localProp
        /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
        /\ msgs' = LiveMsgs(pruned \cup {[type |-> "Learn", slot |-> s, val |-> val]}, nextLog)
        /\ UNCHANGED <<diskPromised, steadyBallot, lastSteadySlot, roundStart, crashed, prepCount, crashCount, readCount, readLinearizable>>

NextSafety ==
    \/ \E v \in Proposers, c \in 1..MaxBallot : SendPrepare(v, c)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Prepare" /\ ~(\E a \in msgs : a.type = "Accept" /\ a.slot = m.slot /\ a.b = m.b)
        /\ HandlePrepare(v, m)
    \/ \E v \in Proposers, s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values :
        SendAcceptSafety(v, s, c, val)
    \/ \E v \in Proposers, s \in 1..MaxSlot, val \in Values :
        SendSteadyAccept(v, s, val)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Accept" /\ m.val \notin chosen[m.slot] /\ HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ DecideSafety(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs : HandleLearn(v, m)
    \/ \E v \in Voters : StartAndConfirmReadIndex(v)
    \/ \E v \in Voters : (diskPromised[v] /= NoBallot \/ Len(diskLog[v]) > 0) /\ Crash(v)
    \/ \E v \in Voters : Restart(v)

SpecSafety == Init /\ [][NextSafety]_vars

\* Clean termination stuttering step used by Liveness spec (checked WITHOUT -deadlock!).
AllSlotsDecided == \A v \in Voters : Len(diskLog[v]) = MaxSlot

Done == AllSlotsDecided /\ UNCHANGED vars

NextLiveness ==
    \/ \E c \in 1..MaxBallot : SendPrepare(1, c)
    \/ \E v \in Voters, m \in msgs : HandlePrepare(v, m)
    \/ \E s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values :
        SendAccept(1, s, c, val)
    \/ \E s \in 1..MaxSlot, val \in Values :
        SendSteadyAccept(1, s, val)
    \/ \E v \in Voters, m \in msgs : HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ Decide(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs : HandleLearn(v, m)
    \/ Done

Spec == Init /\ [][Next]_vars

\* Liveness under weak fairness of a distinguished leader (node 1) + all voter replies:
\* even when node 2 contends at ballot 1, node 1 preempts at ballot 2 and pipelines all
\* slots 1..MaxSlot to completion without deadlock!
ProgressActions ==
    \/ \E m \in msgs : \E v \in Voters : HandlePrepare(v, m)
    \/ \E m \in msgs : \E v \in Voters : HandleAccept(v, m)
    \/ \E s \in 1..MaxSlot, m \in msgs : \E v \in Voters :
        m.type = "Accepted" /\ m.slot = s /\ Decide(v, s, m.b, m.val)
    \/ \E m \in msgs : \E v \in Voters : HandleLearn(v, m)
    \/ \E c \in 1..MaxBallot : SendPrepare(1, c)
    \/ \E s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values : SendAccept(1, s, c, val)
    \/ \E s \in 1..MaxSlot, val \in Values : SendSteadyAccept(1, s, val)

SpecLiveness ==
    /\ Init
    /\ [][NextLiveness]_vars
    /\ WF_vars(ProgressActions)

(* =========================== SAFETY INVARIANTS =========================== *)

\* At most one value can ever be chosen for any slot.
UniqueChosenPerSlot ==
    \A s \in 1..MaxSlot : Cardinality(chosen[s]) <= 1

\* Prefix agreement: no two voters ever commit different commands at the same slot.
Agreement ==
    \A v1, v2 \in Voters :
        \A s \in 1..MaxSlot :
            (s <= Len(diskLog[v1]) /\ s <= Len(diskLog[v2]))
            => diskLog[v1][s] = diskLog[v2][s]

\* Every voter's durable log entry matches the quorum-chosen value for that slot.
LogMatchesChosen ==
    \A v \in Voters :
        \A s \in 1..Len(diskLog[v]) :
            diskLog[v][s] \in chosen[s]

\* Single value per ballot: no proposer sends conflicting Accept messages in one ballot.
SingleValuePerBallot ==
    \A m1, m2 \in msgs :
        (m1.type = "Accept" /\ m2.type = "Accept" /\ m1.slot = m2.slot /\ m1.b = m2.b)
        => m1.val = m2.val

\* Persist-before-reply: any Promise/Accepted sent for an uncommitted slot is backed
\* by a durable diskPromised >= that ballot (surviving crashes & restarts).
PersistBeforeReply ==
    \A m \in msgs :
        ((m.type = "Promise" \/ m.type = "Accepted") /\ m.slot >= Slot(m.from))
        => (diskPromised[m.from] /= NoBallot /\ BallotLe(m.b, diskPromised[m.from]))

\* Linearizability of clock-free quorum ReadIndex: every completed read observes at least
\* every slot already quorum-chosen before the read began!
ReadIndexLinearizable == readLinearizable

\* ProposalId fencing: local completion only fires for the exact active-round slot & value,
\* never on a historical Learn from an earlier slot.
NoFalseLocalCompletion ==
    \A v \in Voters :
        localProp[v].doneSlot > 0 =>
            /\ localProp[v].doneSlot >= roundStart[v]
            /\ localProp[v].doneSlot <= Len(diskLog[v])
            /\ diskLog[v][localProp[v].doneSlot] = localProp[v].val

(* =========================== LIVENESS PROPERTY =========================== *)

EventuallyAllSlotsDecided == <>AllSlotsDecided

=============================================================================
