--------------------------- MODULE RelegaConsensus ---------------------------
(*
 * Formal TLA+ specification of Relega's 3-voter multi-slot Paxos consensus
 * (`crates/cluster/src/replica.rs` and `crates/cluster-net/src/disk.rs`).
 *
 * Models:
 *   - Durable voter disk state: promised ballot, accepted (ballot, value), log.
 *   - Strict persist-before-reply: a voter records disk state atomically
 *     before emitting Promise, Accepted, or Learn messages.
 *   - Asynchronous, lossy, duplicating, reordering network (`msgs`).
 *   - Voter crashes & restarts that preserve ONLY durable disk state.
 *   - Single-slot-at-a-time multi-slot advancement with quorum recovery.
 *)

EXTENDS Integers, Sequences, FiniteSets, TLC

CONSTANTS
    Voters,         \* Set of 3 permanent voter IDs, e.g. {1, 2, 3}
    Values,         \* Client commands that may be proposed (model values for symmetry)
    NoVal,          \* Model value sentinel for empty accepted slot
    MaxSlot,        \* Bounded slot horizon for finite TLC model checking
    MaxBallot,      \* Bounded ballot counter horizon for finite TLC model checking
    MaxMsgs         \* State-space bound on distinct network messages for fast exhaustive TLC

ASSUME Cardinality(Voters) = 3

ValueSymmetry == Permutations(Values)

Quorums == { Q \in SUBSET Voters : Cardinality(Q) >= 2 }
NoBallot == [c |-> 0, n |-> 0]
Ballots == [c : 1..MaxBallot, n : Voters]
OptBallots == Ballots \cup {NoBallot}
NoAccept == [b |-> NoBallot, v |-> NoVal]
OptAccepts == [b : Ballots, v : Values] \cup {NoAccept}

BallotLt(a, b) ==
    \/ a.c < b.c
    \/ (a.c = b.c /\ a.n < b.n)

BallotLe(a, b) == a = b \/ BallotLt(a, b)

VARIABLES
    diskLog,        \* [Voters -> Seq(Values)]: durably committed log per voter
    diskPromised,   \* [Voters -> OptBallots]: highest promised ballot for current slot
    diskAccepted,   \* [Voters -> OptAccepts]: accepted vote for current slot
    msgs,           \* Set of all sent network messages (loss/reorder/duplication modeled by subset reads)
    crashed,        \* SUBSET Voters: currently stopped voters
    chosen          \* [1..MaxSlot -> SUBSET Values]: ghost history of quorum-chosen values per slot

vars == <<diskLog, diskPromised, diskAccepted, msgs, crashed, chosen>>

MsgBound == Cardinality(msgs) <= MaxMsgs

Slot(v) == Len(diskLog[v]) + 1

TypeOK ==
    /\ \A v \in Voters :
        /\ diskLog[v] \in Seq(Values)
        /\ Len(diskLog[v]) <= MaxSlot
        /\ diskPromised[v] \in OptBallots
        /\ diskAccepted[v] \in OptAccepts
    /\ crashed \subseteq Voters
    /\ \A s \in 1..MaxSlot : chosen[s] \subseteq Values

Init ==
    /\ diskLog = [v \in Voters |-> <<>>]
    /\ diskPromised = [v \in Voters |-> NoBallot]
    /\ diskAccepted = [v \in Voters |-> NoAccept]
    /\ msgs = {}
    /\ crashed = {}
    /\ chosen = [s \in 1..MaxSlot |-> {}]

(*
 * Phase 1a: Live voter `v` starts a Prepare round at its current slot with a
 * fresh ballot strictly higher than any ballot it previously promised.
 * Persist-before-send: `diskPromised[v]` is updated atomically before sending.
 *)
SendPrepare(v, c) ==
    /\ v \notin crashed
    /\ Slot(v) <= MaxSlot
    /\ LET b == [c |-> c, n |-> v] IN
        /\ BallotLt(diskPromised[v], b)
        /\ diskPromised' = [diskPromised EXCEPT ![v] = b]
        /\ msgs' = msgs \cup {[type |-> "Prepare", slot |-> Slot(v), b |-> b]}
        /\ UNCHANGED <<diskLog, diskAccepted, crashed, chosen>>

(*
 * Phase 1b: Live voter `v` receives Prepare(slot, b) for its current slot.
 * If `b >= diskPromised[v]`, atomically persists `diskPromised[v] = b` and
 * replies Promise carrying any durably accepted vote for that slot.
 *)
HandlePrepare(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Prepare"
    /\ m.slot = Slot(v)
    /\ BallotLe(diskPromised[v], m.b)
    /\ diskPromised' = [diskPromised EXCEPT ![v] = m.b]
    /\ msgs' = msgs \cup {[
            type |-> "Promise",
            from |-> v,
            slot |-> m.slot,
            b |-> m.b,
            acc |-> diskAccepted[v]
       ]}
    /\ UNCHANGED <<diskLog, diskAccepted, crashed, chosen>>

(*
 * Phase 2a: Proposer `v` collects a quorum of Promises for `(slot, b)` and
 * proposes either the value with the highest accepted ballot in that quorum,
 * or any client value `val \in Values` if all Promises reported NoAccept.
 * Enforces SingleValuePerBallot: at most one Accept per `(slot, b)`.
 *)
SendAccept(v, s, c, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ LET b == [c |-> c, n |-> v]
           promises == { m \in msgs : m.type = "Promise" /\ m.slot = s /\ m.b = b }
       IN
        /\ ~(\E m \in msgs : m.type = "Accept" /\ m.slot = s /\ m.b = b)
        /\ \E Q \in Quorums :
            /\ \A q \in Q : \E m \in promises : m.from = q
            /\ LET qMsgs == { m \in promises : m.from \in Q }
                   accMsgs == { m \in qMsgs : m.acc /= NoAccept }
               IN
                \/ (accMsgs = {} /\ val \in Values)
                \/ (\E best \in accMsgs :
                        /\ val = best.acc.v
                        /\ \A other \in accMsgs : BallotLe(other.acc.b, best.acc.b))
        /\ msgs' = msgs \cup {[type |-> "Accept", slot |-> s, b |-> b, val |-> val]}
        /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, crashed, chosen>>

(*
 * Phase 2b: Live voter `v` receives Accept(slot, b, val) for its current slot.
 * If `b >= diskPromised[v]` and it has not already accepted a conflicting value
 * at ballot `b`, atomically persists `(diskPromised, diskAccepted)` before replying.
 *)
HandleAccept(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Accept"
    /\ m.slot = Slot(v)
    /\ BallotLe(diskPromised[v], m.b)
    /\ (diskAccepted[v] = NoAccept \/ diskAccepted[v].b /= m.b \/ diskAccepted[v].v = m.val)
    /\ diskPromised' = [diskPromised EXCEPT ![v] = m.b]
    /\ diskAccepted' = [diskAccepted EXCEPT ![v] = [b |-> m.b, v |-> m.val]]
    /\ msgs' = msgs \cup {[
            type |-> "Accepted",
            from |-> v,
            slot |-> m.slot,
            b |-> m.b,
            val |-> m.val
       ]}
    /\ UNCHANGED <<diskLog, crashed, chosen>>

(*
 * Decision & Learn: Once a quorum of Accepted messages exists for `(s, b, val)`,
 * live voter `v` at `Slot(v) = s` durably appends `val` to `diskLog[v]`, clears
 * single-slot `diskPromised`/`diskAccepted`, broadcasts Learn, and records `chosen[s]`.
 *)
Decide(v, s, b, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ \E Q \in Quorums :
        \A q \in Q : [type |-> "Accepted", from |-> q, slot |-> s, b |-> b, val |-> val] \in msgs
    /\ diskLog' = [diskLog EXCEPT ![v] = Append(@, val)]
    /\ diskPromised' = [diskPromised EXCEPT ![v] = NoBallot]
    /\ diskAccepted' = [diskAccepted EXCEPT ![v] = NoAccept]
    /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
    /\ msgs' = msgs \cup {[type |-> "Learn", slot |-> s, val |-> val]}
    /\ UNCHANGED crashed

(*
 * Lagging catch-up via Learn / Sync: A live voter `v` at `Slot(v) = m.slot`
 * applies a learned decision directly to disk and advances to `Slot(v) + 1`.
 *)
HandleLearn(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Learn"
    /\ m.slot = Slot(v)
    /\ diskLog' = [diskLog EXCEPT ![v] = Append(@, m.val)]
    /\ diskPromised' = [diskPromised EXCEPT ![v] = NoBallot]
    /\ diskAccepted' = [diskAccepted EXCEPT ![v] = NoAccept]
    /\ UNCHANGED <<msgs, crashed, chosen>>

(*
 * Crash & Restart: A voter crashes and later restarts from its durable disk.
 * In-flight volatile state is lost, but `diskLog`, `diskPromised`, `diskAccepted`
 * MUST remain completely intact across crashes and restarts.
 *)
Crash(v) ==
    /\ v \notin crashed
    /\ crashed' = crashed \cup {v}
    /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, msgs, chosen>>

Restart(v) ==
    /\ v \in crashed
    /\ crashed' = crashed \ {v}
    /\ UNCHANGED <<diskLog, diskPromised, diskAccepted, msgs, chosen>>

Next ==
    \/ \E v \in Voters, c \in 1..MaxBallot : SendPrepare(v, c)
    \/ \E v \in Voters, m \in msgs : HandlePrepare(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values :
        SendAccept(v, s, c, val)
    \/ \E v \in Voters, m \in msgs : HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ Decide(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs : HandleLearn(v, m)
    \/ \E v \in Voters : Crash(v) \/ Restart(v)

Spec == Init /\ [][Next]_vars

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

\* Persist-before-reply: any Promise/Accepted sent for a voter's current slot is backed
\* by a durable diskPromised >= that ballot (surviving crashes & restarts).
PersistBeforeReply ==
    \A m \in msgs :
        ((m.type = "Promise" \/ m.type = "Accepted") /\ m.slot = Slot(m.from))
        => (diskPromised[m.from] /= NoBallot /\ BallotLe(m.b, diskPromised[m.from]))

=============================================================================
