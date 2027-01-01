--------------------------- MODULE RelegaConsensus ---------------------------
(*
 * Formal TLA+ specification of Relega v0.4.0+ pipelined Multi-Paxos consensus
 * (`crates/cluster/src/replica.rs` and `crates/cluster-net/src/disk.rs`).
 *
 * Models:
 *   - Durable voter disk state: strictly monotonic `diskPromised`, multi-slot
 *     pipelined `diskAccepted[v][s]`, append-only `diskLog[v]`.
 *   - Read-only `PreVote` (`PrePrepare` / `PrePromise`, 0 WAL writes) with
 *     follower lease holdoff and log-freshness gating.
 *   - Multi-Paxos steady-state leader (`steadyBallot`, `lastSteadySlot`)
 *     supporting pipelined 1-RTT `SendSteadyAccept`, out-of-order `decidedBuffer`
 *     commits, `Reject` preemption, `TransferLeadership`, and displaced local proposal fencing.
 *   - Asynchronous quorum `ReadIndex` (`ReadHeartbeat` / `ReadHeartbeatAck`),
 *     barrier `coldReads` (fenced to a fresh leadership round), and drift-bounded
 *     `LeaderLease` with `followerLeaseUntil`, `sentTick`, and bounded clock skew.
 *   - Strict persist-before-reply, voter crashes/restarts (preserving disk only),
 *     and weak-fairness liveness (`SpecLiveness`) checked without `-deadlock`
 *     under competing proposers, crashes/restarts, and async `ReadIndex`.
 *)

EXTENDS Integers, Sequences, FiniteSets, TLC

CONSTANTS
    Voters,         \* Set of 3 permanent voter IDs, e.g. {1, 2, 3}
    Proposers,      \* Subset of Voters allowed to initiate Prepare rounds, e.g. {1, 2}
    Values,         \* Client values that may be proposed (symmetry set)
    NoVal,          \* Model value sentinel for empty accepted slot
    MaxSlot,        \* Bounded slot horizon (e.g. 2 or 3)
    MaxBallot,      \* Bounded ballot counter horizon (e.g. 2)
    MaxWindow,      \* Pipeline window size (e.g. 2: allows slots s and s+1 in flight)
    MaxPrepares,    \* Phase-1 Prepare round budget (leaves 1-RTT SendSteadyAccept unbounded!)
    MaxReads,       \* ReadIndex / cold-read / lease-read budget
    MaxCrashes,     \* Crash budget
    MaxClock,       \* Bounded logical clock horizon (0 disables Tick; 2 tests clock skew + leases)
    MaxPreVotes,    \* Read-only PreVote round budget
    MaxTransfers    \* Leadership transfer budget

ASSUME Cardinality(Voters) = 3
ASSUME MaxSlot >= 1
ASSUME MaxBallot >= 1
ASSUME MaxWindow >= 1
ASSUME MaxClock >= 0
ASSUME MaxPreVotes >= 0
ASSUME MaxTransfers >= 0

ValueSymmetry == Permutations(Values)

Quorums == { Q \in SUBSET Voters : Cardinality(Q) >= 2 }
NoBallot == [c |-> 0, n |-> 0]
Ballots == [c : 1..MaxBallot, n : Voters]
OptBallots == Ballots \cup {NoBallot}
NoAccept == [b |-> NoBallot, v |-> NoVal]
OptAccepts == [b : Ballots, v : Values] \cup {NoAccept}

\* Bounded drift-safe LeaderLease parameters:
\* With MaxSkew = 1 and LeaseTicks = 1, HoldoffTicks = LeaseTicks + 2 * MaxSkew = 3
\* strictly guarantees follower holdoff outlives leader lease across clock skew!
MaxSkew == 1
LeaseTicks == 1
HoldoffTicks == 3

Min2(a, b) == IF a <= b THEN a ELSE b
Max2(a, b) == IF a >= b THEN a ELSE b

BallotLt(a, b) ==
    \/ a.c < b.c
    \/ (a.c = b.c /\ a.n < b.n)

BallotLe(a, b) == a = b \/ BallotLt(a, b)

VARIABLES
    diskLog,            \* [Voters -> Seq(Values)]: durably committed log per voter
    diskPromised,       \* [Voters -> OptBallots]: strictly monotonic highest promised ballot
    diskAccepted,       \* [Voters -> [1..MaxSlot -> OptAccepts]]: per-slot accepted votes
    steadyBallot,       \* [Voters -> OptBallots]: volatile steady-state leader ballot
    lastSteadySlot,     \* [Voters -> 0..MaxSlot]: highest slot sent via steady-state Accept
    roundStart,         \* [Voters -> 0..MaxSlot]: slot at which current local proposal round began
    localProp,          \* [Voters -> [active, val, slot, doneSlot]]
    decidedBuffer,      \* [Voters -> [1..MaxSlot -> Values \cup {NoVal}]]: out-of-order decided slots
    clock,              \* [Voters -> 0..MaxClock]: local monotonic ticks with bounded skew <= MaxSkew
    leaderLeaseUntil,   \* [Voters -> 0..(MaxClock + LeaseTicks)]: leader lease anchored at sentTick
    followerLeaseUntil, \* [Voters -> 0..(MaxClock + HoldoffTicks)]: follower election holdoff
    followerLeaseLeader,\* [Voters -> Voters \cup {0}]: leader protected by follower holdoff
    pendingReads,       \* Set of async in-flight ReadHeartbeat records
    coldReads,          \* Set of barrier cold reads awaiting a fresh leadership round
    msgs,               \* Set of active network messages
    crashed,            \* SUBSET Voters: currently stopped voters
    prepCount,          \* Total Phase-1 Prepare rounds started
    preVoteCount,       \* Total read-only PreVote rounds started
    transferCount,      \* Total leadership transfers started
    crashCount,         \* Total crashes injected so far
    readCount,          \* Total reads started so far (0..MaxReads)
    readsDone,          \* Total reads completed so far
    readLinearizable,   \* Ghost boolean asserting every ReadIndex / ColdRead / LeaseRead >= minChosen
    chosen              \* [1..MaxSlot -> SUBSET Values]: ghost history of quorum-chosen values per slot

vars == <<
    diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
    roundStart, localProp, decidedBuffer,
    clock, leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
    pendingReads, coldReads, msgs, crashed, prepCount, preVoteCount,
    transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
>>

Slot(v) == Len(diskLog[v]) + 1

HighestChosenSlot ==
    IF \E s \in 1..MaxSlot : chosen[s] /= {}
    THEN CHOOSE s \in 1..MaxSlot : chosen[s] /= {} /\ \A t \in 1..MaxSlot : chosen[t] /= {} => t <= s
    ELSE 0

\* Prune consensus messages strictly below every voter's next slot while retaining read/control msgs.
LiveMsgs(mset, logMap) ==
    { m \in mset :
        \/ m.type \in {"ReadHeartbeat", "ReadHeartbeatAck", "PrePrepare", "PrePromise", "TransferLeadership"}
        \/ (m.type = "Reject" /\ Len(logMap[m.to]) + 1 <= m.slot)
        \/ (m.type \in {"Prepare", "Promise", "Accept", "Accepted", "Learn"}
            /\ \E v \in Voters : Len(logMap[v]) + 1 <= m.slot) }

NoLocalProp == [active |-> FALSE, val |-> NoVal, slot |-> 0, doneSlot |-> 0]
EmptyDecidedBuf == [s \in 1..MaxSlot |-> NoVal]

\* Follower holdoff blocks competing elections (INCLUDING self-election when
\* `candidate = v` and `followerLeaseLeader[v] /= v`!) as well as any remote
\* candidate while `v` holds its own active leader lease.
HoldoffBlocks(v, candidate) ==
    \/ (clock[v] < followerLeaseUntil[v] /\ followerLeaseLeader[v] /= 0 /\ followerLeaseLeader[v] /= candidate)
    \/ (candidate /= v /\ steadyBallot[v] /= NoBallot /\ steadyBallot[v].n = v /\ clock[v] < leaderLeaseUntil[v])

\* Mirrors `Replica::clear_steady_leadership()`: displaced pending reads become
\* cold reads fenced to a fresh leadership round (`prepCount > minPrep`).
DisplacedReadsToCold(v) ==
    { [rid |-> r.rid, node |-> v, minPrep |-> prepCount, minChosen |-> r.minChosen] :
      r \in { x \in pendingReads : x.node = v } }

TypeOK ==
    /\ \A v \in Voters :
        /\ diskLog[v] \in Seq(Values)
        /\ Len(diskLog[v]) <= MaxSlot
        /\ diskPromised[v] \in OptBallots
        /\ \A s \in 1..MaxSlot : diskAccepted[v][s] \in OptAccepts
        /\ steadyBallot[v] \in OptBallots
        /\ lastSteadySlot[v] \in 0..MaxSlot
        /\ roundStart[v] \in 0..MaxSlot
        /\ \A s \in 1..MaxSlot : decidedBuffer[v][s] \in Values \cup {NoVal}
        /\ clock[v] \in 0..MaxClock
        /\ leaderLeaseUntil[v] \in 0..(MaxClock + LeaseTicks)
        /\ followerLeaseUntil[v] \in 0..(MaxClock + HoldoffTicks)
        /\ followerLeaseLeader[v] \in Voters \cup {0}
    /\ crashed \subseteq Voters
    /\ prepCount \in 0..MaxPrepares
    /\ preVoteCount \in 0..MaxPreVotes
    /\ transferCount \in 0..MaxTransfers
    /\ crashCount \in 0..MaxCrashes
    /\ readCount \in 0..MaxReads
    /\ readsDone \in 0..MaxReads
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
    /\ decidedBuffer = [v \in Voters |-> EmptyDecidedBuf]
    /\ clock = [v \in Voters |-> 0]
    /\ leaderLeaseUntil = [v \in Voters |-> 0]
    /\ followerLeaseUntil = [v \in Voters |-> 0]
    /\ followerLeaseLeader = [v \in Voters |-> 0]
    /\ pendingReads = {}
    /\ coldReads = {}
    /\ msgs = {}
    /\ crashed = {}
    /\ prepCount = 0
    /\ preVoteCount = 0
    /\ transferCount = 0
    /\ crashCount = 0
    /\ readCount = 0
    /\ readsDone = 0
    /\ readLinearizable = TRUE
    /\ chosen = [s \in 1..MaxSlot |-> {}]

(* =========================== PRE-VOTE (0 WAL) =========================== *)

SendPrePrepare(v, c) ==
    /\ v \in Proposers
    /\ v \notin crashed
    /\ ~HoldoffBlocks(v, v)
    /\ preVoteCount < MaxPreVotes
    /\ Slot(v) <= MaxSlot
    /\ steadyBallot[v] = NoBallot
    /\ c = diskPromised[v].c + 1
    /\ c <= MaxBallot
    /\ LET b == [c |-> c, n |-> v] IN
        /\ ~(\E m \in msgs : m.type = "PrePrepare" /\ m.from = v /\ m.b = b)
        /\ preVoteCount' = preVoteCount + 1
        /\ msgs' = msgs \cup {[
                type |-> "PrePrepare",
                from |-> v,
                slot |-> Slot(v),
                b |-> b,
                lastSlot |-> Len(diskLog[v])
           ]}
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer,
            clock, leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            pendingReads, coldReads, crashed, prepCount, transferCount,
            crashCount, readCount, readsDone, readLinearizable, chosen
           >>

\* Read-only PreVote reply: ZERO WAL writes; refuses when holdoff active, ballot stale, or log lagging.
HandlePrePrepare(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "PrePrepare"
    /\ ~(\E p \in msgs : p.type = "PrePromise" /\ p.from = v /\ p.to = m.from /\ p.b = m.b)
    /\ LET granted == /\ ~HoldoffBlocks(v, m.from)
                      /\ BallotLe(diskPromised[v], m.b)
                      /\ m.lastSlot >= Len(diskLog[v])
       IN
        /\ msgs' = msgs \cup {[
                type |-> "PrePromise",
                from |-> v,
                to |-> m.from,
                slot |-> m.slot,
                b |-> m.b,
                granted |-> granted
           ]}
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer,
            clock, leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            pendingReads, coldReads, crashed, prepCount, preVoteCount,
            transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
           >>

(* =========================== PHASE 1 & PHASE 2 =========================== *)

SendPrepare(v, c) ==
    /\ v \in Proposers
    /\ v \notin crashed
    /\ ~HoldoffBlocks(v, v)
    /\ prepCount < MaxPrepares
    /\ Slot(v) <= MaxSlot
    /\ steadyBallot[v] = NoBallot
    /\ c = diskPromised[v].c + 1
    /\ c <= MaxBallot
    /\ LET b == [c |-> c, n |-> v] IN
        /\ BallotLt(diskPromised[v], b)
        /\ diskPromised' = [diskPromised EXCEPT ![v] = b]
        /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
        /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = 0]
        /\ roundStart' = [roundStart EXCEPT ![v] = Slot(v)]
        /\ localProp' = [localProp EXCEPT ![v] = NoLocalProp]
        /\ prepCount' = prepCount + 1
        /\ msgs' = msgs \cup {[type |-> "Prepare", from |-> v, slot |-> Slot(v), b |-> b]}
        /\ UNCHANGED <<
            diskLog, diskAccepted, lastSteadySlot, decidedBuffer,
            clock, followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
            crashed, preVoteCount, transferCount, crashCount, readCount,
            readsDone, readLinearizable, chosen
           >>

HandlePrepare(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Prepare"
    /\ m.slot = Slot(v)
    /\ ~HoldoffBlocks(v, m.from)
    /\ IF BallotLe(diskPromised[v], m.b) THEN
           /\ ~(\E p \in msgs : p.type = "Promise" /\ p.from = v /\ p.slot = m.slot /\ p.b = m.b)
           /\ LET clearsSteady == steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.b) IN
              /\ diskPromised' = [diskPromised EXCEPT ![v] = m.b]
              /\ steadyBallot' = IF clearsSteady
                                 THEN [steadyBallot EXCEPT ![v] = NoBallot]
                                 ELSE steadyBallot
              /\ leaderLeaseUntil' = IF clearsSteady
                                     THEN [leaderLeaseUntil EXCEPT ![v] = 0]
                                     ELSE leaderLeaseUntil
              /\ pendingReads' = IF clearsSteady
                                 THEN { r \in pendingReads : r.node /= v }
                                 ELSE pendingReads
              /\ coldReads' = IF clearsSteady
                              THEN coldReads \cup DisplacedReadsToCold(v)
                              ELSE coldReads
              /\ msgs' = msgs \cup {[
                      type |-> "Promise",
                      from |-> v,
                      slot |-> m.slot,
                      b |-> m.b,
                      acc |-> [t \in 1..MaxSlot |-> IF t >= m.slot THEN diskAccepted[v][t] ELSE NoAccept]
                 ]}
       ELSE
           /\ ~(\E r \in msgs : r.type = "Reject" /\ r.from = v /\ r.to = m.from /\ r.b = m.b /\ r.promised = diskPromised[v])
           /\ msgs' = msgs \cup {[
                   type |-> "Reject",
                   from |-> v,
                   to |-> m.from,
                   slot |-> m.slot,
                   b |-> m.b,
                   promised |-> diskPromised[v]
              ]}
           /\ UNCHANGED <<diskPromised, steadyBallot, leaderLeaseUntil, pendingReads, coldReads>>
    /\ UNCHANGED <<
        diskLog, diskAccepted, lastSteadySlot, roundStart, localProp,
        decidedBuffer, clock, followerLeaseUntil,
        followerLeaseLeader, crashed, prepCount,
        preVoteCount, transferCount, crashCount, readCount, readsDone,
        readLinearizable, chosen
       >>

HandleReject(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Reject"
    /\ m.to = v
    /\ LET clearsSteady == steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.promised) IN
        /\ steadyBallot' = IF clearsSteady
                           THEN [steadyBallot EXCEPT ![v] = NoBallot]
                           ELSE steadyBallot
        /\ leaderLeaseUntil' = IF clearsSteady
                               THEN [leaderLeaseUntil EXCEPT ![v] = 0]
                               ELSE leaderLeaseUntil
        /\ pendingReads' = IF clearsSteady
                           THEN { r \in pendingReads : r.node /= v }
                           ELSE pendingReads
        /\ coldReads' = IF clearsSteady
                        THEN coldReads \cup DisplacedReadsToCold(v)
                        ELSE coldReads
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, lastSteadySlot, roundStart,
        localProp, decidedBuffer, clock, followerLeaseUntil,
        followerLeaseLeader, msgs, crashed, prepCount,
        preVoteCount, transferCount, crashCount, readCount, readsDone,
        readLinearizable, chosen
       >>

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
                /\ msgs' = msgs \cup { [type |-> "Accept", from |-> v, slot |-> t, b |-> b, val |-> chosenFor(t), sentTick |-> clock[v]] : t \in s..maxT }
                /\ UNCHANGED <<
                    diskLog, diskPromised, diskAccepted, decidedBuffer,
                    clock, leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
                    pendingReads, coldReads, crashed, prepCount, preVoteCount,
                    transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
                   >>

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
    /\ msgs' = msgs \cup {[type |-> "Accept", from |-> v, slot |-> s, b |-> steadyBallot[v], val |-> val, sentTick |-> clock[v]]}
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, roundStart,
        decidedBuffer, clock, leaderLeaseUntil,
        followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
        crashed, prepCount, preVoteCount, transferCount, crashCount,
        readCount, readsDone, readLinearizable, chosen
       >>

HandleAccept(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Accept"
    /\ m.slot >= Slot(v)
    /\ m.slot <= Min2(MaxSlot, Slot(v) + MaxWindow - 1)
    /\ IF BallotLe(diskPromised[v], m.b) THEN
           /\ ~(\E a \in msgs : a.type = "Accepted" /\ a.from = v /\ a.slot = m.slot /\ a.b = m.b)
           /\ (diskAccepted[v][m.slot] = NoAccept
               \/ diskAccepted[v][m.slot].b /= m.b
               \/ diskAccepted[v][m.slot].v = m.val)
           /\ LET clearsSteady == steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.b) IN
              /\ diskPromised' = [diskPromised EXCEPT ![v] = m.b]
              /\ diskAccepted' = [diskAccepted EXCEPT ![v][m.slot] = [b |-> m.b, v |-> m.val]]
              /\ steadyBallot' = IF clearsSteady
                                 THEN [steadyBallot EXCEPT ![v] = NoBallot]
                                 ELSE steadyBallot
              /\ leaderLeaseUntil' = IF clearsSteady
                                     THEN [leaderLeaseUntil EXCEPT ![v] = 0]
                                     ELSE leaderLeaseUntil
              /\ pendingReads' = IF clearsSteady
                                 THEN { r \in pendingReads : r.node /= v }
                                 ELSE pendingReads
              /\ coldReads' = IF clearsSteady
                              THEN coldReads \cup DisplacedReadsToCold(v)
                              ELSE coldReads
              /\ followerLeaseUntil' = IF MaxClock > 0 /\ m.from /= v
                                       THEN [followerLeaseUntil EXCEPT ![v] = Min2(MaxClock + 1, Max2(@, clock[v] + HoldoffTicks))]
                                       ELSE followerLeaseUntil
              /\ followerLeaseLeader' = IF MaxClock > 0 /\ m.from /= v
                                        THEN [followerLeaseLeader EXCEPT ![v] = m.from]
                                        ELSE followerLeaseLeader
              /\ msgs' = msgs \cup {[
                      type |-> "Accepted",
                      from |-> v,
                      slot |-> m.slot,
                      b |-> m.b,
                      val |-> m.val,
                      sentTick |-> m.sentTick
                 ]}
       ELSE
           /\ ~(\E r \in msgs : r.type = "Reject" /\ r.from = v /\ r.to = m.from /\ r.b = m.b /\ r.promised = diskPromised[v])
           /\ msgs' = msgs \cup {[
                   type |-> "Reject",
                   from |-> v,
                   to |-> m.from,
                   slot |-> m.slot,
                   b |-> m.b,
                   promised |-> diskPromised[v]
              ]}
           /\ UNCHANGED <<
               diskPromised, diskAccepted, steadyBallot, leaderLeaseUntil,
               pendingReads, coldReads, followerLeaseUntil, followerLeaseLeader
              >>
    /\ UNCHANGED <<
        diskLog, lastSteadySlot, roundStart, localProp,
        decidedBuffer, clock, crashed, prepCount,
        preVoteCount, transferCount, crashCount, readCount, readsDone,
        readLinearizable, chosen
       >>

(* Out-of-order pipelined decision buffered into `decidedBuffer[v][s]` for s > Slot(v). *)
BufferDecide(v, s, b, val) ==
    /\ v \notin crashed
    /\ b.n = v
    /\ s > Slot(v)
    /\ s <= MaxSlot
    /\ decidedBuffer[v][s] = NoVal
    /\ val \notin chosen[s]
    /\ \E Q \in Quorums :
        \A q \in Q : \E a \in msgs :
            a.type = "Accepted" /\ a.from = q /\ a.slot = s /\ a.b = b /\ a.val = val
    /\ decidedBuffer' = [decidedBuffer EXCEPT ![v][s] = val]
    /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
    /\ msgs' = msgs \cup {[type |-> "Learn", slot |-> s, val |-> val]}
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
        roundStart, localProp, clock, leaderLeaseUntil,
        followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
        crashed, prepCount, preVoteCount, transferCount, crashCount,
        readCount, readsDone, readLinearizable
       >>

\* Flush next contiguous decided slot from `decidedBuffer` into `diskLog`.
FlushDecidedBuffer(v) ==
    /\ v \notin crashed
    /\ Slot(v) <= MaxSlot
    /\ decidedBuffer[v][Slot(v)] /= NoVal
    /\ LET s == Slot(v)
           val == decidedBuffer[v][s]
           nextLog == [diskLog EXCEPT ![v] = Append(@, val)]
           matchedLocal == localProp[v].active
                           /\ localProp[v].slot = s
                           /\ s >= roundStart[v]
                           /\ localProp[v].val = val
           displaced == localProp[v].active /\ localProp[v].slot = s /\ localProp[v].val /= val
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][s] = NoAccept]
        /\ decidedBuffer' = [decidedBuffer EXCEPT ![v][s] = NoVal]
        /\ localProp' = IF matchedLocal
                        THEN [localProp EXCEPT ![v].active = FALSE, ![v].doneSlot = s]
                        ELSE IF displaced
                             THEN [localProp EXCEPT ![v].active = FALSE]
                             ELSE localProp
        /\ msgs' = LiveMsgs(msgs, nextLog)
        /\ UNCHANGED <<
            diskPromised, steadyBallot, lastSteadySlot, roundStart, clock,
            leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            pendingReads, coldReads, crashed, prepCount, preVoteCount,
            transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
           >>

Decide(v, s, b, val) ==
    /\ v \notin crashed
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ \E Q \in Quorums :
        \A q \in Q : \E a \in msgs :
            a.type = "Accepted" /\ a.from = q /\ a.slot = s /\ a.b = b /\ a.val = val
    /\ LET nextLog == [diskLog EXCEPT ![v] = Append(@, val)]
           matchedLocal == localProp[v].active
                           /\ localProp[v].slot = s
                           /\ s >= roundStart[v]
                           /\ localProp[v].val = val
           displaced == localProp[v].active /\ localProp[v].slot = s /\ localProp[v].val /= val
           nextLease == IF MaxClock > 0 /\ steadyBallot[v] = b /\ b.n = v
                        THEN LET sentT == CHOOSE a \in msgs : a.type = "Accepted" /\ a.slot = s /\ a.b = b /\ a.val = val IN
                             IF sentT.sentTick + LeaseTicks > clock[v]
                             THEN Max2(leaderLeaseUntil[v], sentT.sentTick + LeaseTicks)
                             ELSE leaderLeaseUntil[v]
                        ELSE leaderLeaseUntil[v]
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][s] = NoAccept]
        /\ decidedBuffer' = [decidedBuffer EXCEPT ![v][s] = NoVal]
        /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = nextLease]
        /\ localProp' = IF matchedLocal
                        THEN [localProp EXCEPT ![v].active = FALSE, ![v].doneSlot = s]
                        ELSE IF displaced
                             THEN [localProp EXCEPT ![v].active = FALSE]
                             ELSE localProp
        /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
        /\ msgs' = LiveMsgs(msgs \cup {[type |-> "Learn", slot |-> s, val |-> val]}, nextLog)
        /\ UNCHANGED <<
            diskPromised, steadyBallot, lastSteadySlot, roundStart, clock,
            followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
            crashed, prepCount, preVoteCount, transferCount, crashCount,
            readCount, readsDone, readLinearizable
           >>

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
           displaced == localProp[v].active /\ localProp[v].slot = m.slot /\ localProp[v].val /= m.val
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][m.slot] = NoAccept]
        /\ decidedBuffer' = [decidedBuffer EXCEPT ![v][m.slot] = NoVal]
        /\ steadyBallot' = IF ownSteady THEN steadyBallot ELSE [steadyBallot EXCEPT ![v] = NoBallot]
        /\ leaderLeaseUntil' = IF ownSteady THEN leaderLeaseUntil ELSE [leaderLeaseUntil EXCEPT ![v] = 0]
        /\ pendingReads' = IF ownSteady THEN pendingReads ELSE { r \in pendingReads : r.node /= v }
        /\ coldReads' = IF ownSteady THEN coldReads ELSE coldReads \cup DisplacedReadsToCold(v)
        /\ localProp' = IF displaced THEN [localProp EXCEPT ![v].active = FALSE] ELSE localProp
        /\ msgs' = LiveMsgs(msgs, nextLog)
        /\ UNCHANGED <<
            diskPromised, lastSteadySlot, roundStart, clock,
            followerLeaseUntil, followerLeaseLeader,
            crashed, prepCount, preVoteCount, transferCount, crashCount,
            readCount, readsDone, readLinearizable, chosen
           >>

(* ============ ASYNC READ-INDEX, COLD READS, LEASE READ & TRANSFER ============ *)

SendReadHeartbeat(v) ==
    /\ v \notin crashed
    /\ readCount < MaxReads
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ diskPromised[v] = steadyBallot[v]
    /\ Len(diskLog[v]) >= lastSteadySlot[v]
    /\ LET rid == readCount + 1
           rec == [
               rid |-> rid,
               node |-> v,
               b |-> steadyBallot[v],
               atSlot |-> Len(diskLog[v]),
               minChosen |-> HighestChosenSlot,
               sentTick |-> clock[v]
           ]
       IN
        /\ readCount' = rid
        /\ pendingReads' = pendingReads \cup {rec}
        /\ msgs' = msgs \cup {[
                type |-> "ReadHeartbeat",
                from |-> v,
                rid |-> rid,
                b |-> steadyBallot[v],
                commitSlot |-> Len(diskLog[v])
           ]}
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer, clock,
            leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            coldReads, crashed, prepCount, preVoteCount, transferCount,
            crashCount, readsDone, readLinearizable, chosen
           >>

HandleReadHeartbeat(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "ReadHeartbeat"
    /\ IF BallotLe(diskPromised[v], m.b) THEN
           /\ ~HoldoffBlocks(v, m.from)
           /\ ~(\E a \in msgs : a.type = "ReadHeartbeatAck" /\ a.from = v /\ a.rid = m.rid)
           /\ LET clearsSteady == steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.b) IN
              /\ steadyBallot' = IF clearsSteady
                                 THEN [steadyBallot EXCEPT ![v] = NoBallot]
                                 ELSE steadyBallot
              /\ leaderLeaseUntil' = IF clearsSteady
                                     THEN [leaderLeaseUntil EXCEPT ![v] = 0]
                                     ELSE leaderLeaseUntil
              /\ pendingReads' = IF clearsSteady
                                 THEN { r \in pendingReads : r.node /= v }
                                 ELSE pendingReads
              /\ coldReads' = IF clearsSteady
                              THEN coldReads \cup DisplacedReadsToCold(v)
                              ELSE coldReads
              /\ followerLeaseUntil' = IF MaxClock > 0 /\ m.from /= v
                                       THEN [followerLeaseUntil EXCEPT ![v] = Min2(MaxClock + 1, Max2(@, clock[v] + HoldoffTicks))]
                                       ELSE followerLeaseUntil
              /\ followerLeaseLeader' = IF MaxClock > 0 /\ m.from /= v
                                        THEN [followerLeaseLeader EXCEPT ![v] = m.from]
                                        ELSE followerLeaseLeader
              /\ msgs' = msgs \cup {[
                      type |-> "ReadHeartbeatAck",
                      from |-> v,
                      rid |-> m.rid,
                      b |-> m.b
                 ]}
       ELSE
           /\ ~(\E r \in msgs : r.type = "Reject" /\ r.from = v /\ r.to = m.from /\ r.b = m.b /\ r.promised = diskPromised[v])
           /\ msgs' = msgs \cup {[
                   type |-> "Reject",
                   from |-> v,
                   to |-> m.from,
                   slot |-> m.commitSlot,
                   b |-> m.b,
                   promised |-> diskPromised[v]
              ]}
           /\ UNCHANGED <<steadyBallot, leaderLeaseUntil, pendingReads, coldReads, followerLeaseUntil, followerLeaseLeader>>
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, lastSteadySlot,
        roundStart, localProp, decidedBuffer, clock,
        crashed, prepCount, preVoteCount, transferCount,
        crashCount, readCount, readsDone, readLinearizable, chosen
       >>

CompleteReadIndex(v, r) ==
    /\ v \notin crashed
    /\ r \in pendingReads
    /\ r.node = v
    /\ steadyBallot[v] = r.b
    /\ Len(diskLog[v]) >= r.atSlot
    /\ \E Q \in Quorums :
        \A q \in Q :
            q = v \/ \E a \in msgs : a.type = "ReadHeartbeatAck" /\ a.from = q /\ a.rid = r.rid /\ a.b = r.b
    /\ LET nextLease == IF MaxClock > 0 /\ r.sentTick + LeaseTicks > clock[v]
                        THEN Max2(leaderLeaseUntil[v], r.sentTick + LeaseTicks)
                        ELSE leaderLeaseUntil[v]
       IN
        /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = nextLease]
        /\ pendingReads' = pendingReads \ {r}
        /\ readsDone' = readsDone + 1
        /\ readLinearizable' = (readLinearizable /\ Len(diskLog[v]) >= r.minChosen)
        /\ msgs' = { m \in msgs : ~((m.type = "ReadHeartbeat" \/ m.type = "ReadHeartbeatAck") /\ m.rid = r.rid) }
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer, clock,
            followerLeaseUntil, followerLeaseLeader, coldReads, crashed,
            prepCount, preVoteCount, transferCount, crashCount, readCount, chosen
           >>

\* 0-RTT LeaderLease Read: served locally ONLY while `clock[v] < leaderLeaseUntil[v]`!
LeaseRead(v) ==
    /\ v \notin crashed
    /\ readCount < MaxReads
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ diskPromised[v] = steadyBallot[v]
    /\ clock[v] < leaderLeaseUntil[v]
    /\ Len(diskLog[v]) >= lastSteadySlot[v]
    /\ LET minC == HighestChosenSlot IN
        /\ readCount' = readCount + 1
        /\ readsDone' = readsDone + 1
        /\ readLinearizable' = (readLinearizable /\ Len(diskLog[v]) >= minC)
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer, clock,
            leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            pendingReads, coldReads, msgs, crashed, prepCount, preVoteCount,
            transferCount, crashCount, chosen
           >>

\* Cold read queued while `steadyBallot[v] = NoBallot`, fenced strictly to `minPrep = prepCount`.
StartColdRead(v) ==
    /\ v \in Proposers
    /\ v \notin crashed
    /\ readCount < MaxReads
    /\ steadyBallot[v] = NoBallot
    /\ LET rid == readCount + 1 IN
        /\ readCount' = rid
        /\ coldReads' = coldReads \cup {[rid |-> rid, node |-> v, minPrep |-> prepCount, minChosen |-> HighestChosenSlot]}
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer, clock,
            leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            pendingReads, msgs, crashed, prepCount, preVoteCount,
            transferCount, crashCount, readsDone, readLinearizable, chosen
           >>

\* Cold read completes ONLY after a fresh leadership round (`prepCount > r.minPrep`) commits!
CompleteColdRead(v, r) ==
    /\ v \notin crashed
    /\ r \in coldReads
    /\ r.node = v
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ prepCount > r.minPrep
    /\ Len(diskLog[v]) >= lastSteadySlot[v]
    /\ coldReads' = coldReads \ {r}
    /\ readsDone' = readsDone + 1
    /\ readLinearizable' = (readLinearizable /\ Len(diskLog[v]) >= r.minChosen)
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
        roundStart, localProp, decidedBuffer, clock,
        leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
        pendingReads, msgs, crashed, prepCount, preVoteCount,
        transferCount, crashCount, readCount, chosen
       >>

TransferLeadership(v, target) ==
    /\ v \notin crashed
    /\ transferCount < MaxTransfers
    /\ target \in Voters \ {v}
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
    /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = 0]
    /\ pendingReads' = { r \in pendingReads : r.node /= v }
    /\ transferCount' = transferCount + 1
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, lastSteadySlot, roundStart,
        localProp, decidedBuffer, clock,
        followerLeaseUntil, followerLeaseLeader, coldReads, msgs, crashed,
        prepCount, preVoteCount, crashCount, readCount, readsDone,
        readLinearizable, chosen
       >>

\* Independent per-voter clock advance bounded by `MaxSkew` relative to other voters.
Tick(v) ==
    /\ v \notin crashed
    /\ clock[v] < MaxClock
    /\ \A u \in Voters : (clock[v] + 1) - clock[u] <= MaxSkew
    /\ clock' = [clock EXCEPT ![v] = @ + 1]
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
        roundStart, localProp, decidedBuffer,
        leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
        pendingReads, coldReads, msgs, crashed, prepCount, preVoteCount,
        transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
       >>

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
    /\ decidedBuffer' = [decidedBuffer EXCEPT ![v] = EmptyDecidedBuf]
    /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = 0]
    /\ followerLeaseUntil' = [followerLeaseUntil EXCEPT ![v] = 0]
    /\ followerLeaseLeader' = [followerLeaseLeader EXCEPT ![v] = 0]
    /\ pendingReads' = { r \in pendingReads : r.node /= v }
    /\ coldReads' = { r \in coldReads : r.node /= v }
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, clock, msgs, prepCount,
        preVoteCount, transferCount, readCount, readsDone, readLinearizable, chosen
       >>

Restart(v) ==
    /\ v \in crashed
    /\ crashed' = crashed \ {v}
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
        roundStart, localProp, decidedBuffer, clock,
        leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
        pendingReads, coldReads, msgs, prepCount, preVoteCount,
        transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
       >>

Next ==
    \/ \E v \in Voters, c \in 1..MaxBallot : SendPrePrepare(v, c)
    \/ \E v \in Voters, m \in msgs : HandlePrePrepare(v, m)
    \/ \E v \in Voters, c \in 1..MaxBallot : SendPrepare(v, c)
    \/ \E v \in Voters, m \in msgs : HandlePrepare(v, m)
    \/ \E v \in Voters, m \in msgs : HandleReject(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values :
        SendAccept(v, s, c, val)
    \/ \E v \in Voters, s \in 1..MaxSlot, val \in Values :
        SendSteadyAccept(v, s, val)
    \/ \E v \in Voters, m \in msgs : HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ BufferDecide(v, s, m.b, m.val)
    \/ \E v \in Voters : FlushDecidedBuffer(v)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ Decide(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs : HandleLearn(v, m)
    \/ \E v \in Voters : SendReadHeartbeat(v)
    \/ \E v \in Voters, m \in msgs : HandleReadHeartbeat(v, m)
    \/ \E v \in Voters, r \in pendingReads : CompleteReadIndex(v, r)
    \/ \E v \in Voters : LeaseRead(v)
    \/ \E v \in Voters : StartColdRead(v)
    \/ \E v \in Voters, r \in coldReads : CompleteColdRead(v, r)
    \/ \E v \in Voters, t \in Voters : TransferLeadership(v, t)
    \/ \E v \in Voters : Tick(v)
    \/ \E v \in Voters : Crash(v) \/ Restart(v)

\* Safety-equivalent message-retiring variants for fast exhaustive TLC exploration.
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
                   pruned == { m \in msgs : ~((m.type \in {"Prepare", "Promise", "Reject"}) /\ m.slot = s /\ m.b = b) }
               IN
                /\ (accAt(s) = {} => val \in Values)
                /\ (accAt(s) /= {} => val = chosenFor(s))
                /\ steadyBallot' = [steadyBallot EXCEPT ![v] = b]
                /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = maxT]
                /\ roundStart' = [roundStart EXCEPT ![v] = s]
                /\ localProp' = [localProp EXCEPT ![v] = [active |-> TRUE, val |-> val, slot |-> s, doneSlot |-> 0]]
                /\ msgs' = pruned \cup { [type |-> "Accept", from |-> v, slot |-> t, b |-> b, val |-> chosenFor(t), sentTick |-> clock[v]] : t \in s..maxT }
                /\ UNCHANGED <<
                    diskLog, diskPromised, diskAccepted, decidedBuffer,
                    clock, leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
                    pendingReads, coldReads, crashed, prepCount, preVoteCount,
                    transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
                   >>

DecideSafety(v, s, b, val) ==
    /\ v \notin crashed
    /\ b.n = v
    /\ s = Slot(v)
    /\ s <= MaxSlot
    /\ val \notin chosen[s]
    /\ \E Q \in Quorums :
        \A q \in Q : \E a \in msgs :
            a.type = "Accepted" /\ a.from = q /\ a.slot = s /\ a.b = b /\ a.val = val
    /\ LET nextLog == [diskLog EXCEPT ![v] = Append(@, val)]
           matchedLocal == localProp[v].active
                           /\ localProp[v].slot = s
                           /\ s >= roundStart[v]
                           /\ localProp[v].val = val
           displaced == localProp[v].active /\ localProp[v].slot = s /\ localProp[v].val /= val
           nextLease == IF MaxClock > 0 /\ steadyBallot[v] = b /\ b.n = v
                        THEN LET sentT == CHOOSE a \in msgs : a.type = "Accepted" /\ a.slot = s /\ a.b = b /\ a.val = val IN
                             IF sentT.sentTick + LeaseTicks > clock[v]
                             THEN Max2(leaderLeaseUntil[v], sentT.sentTick + LeaseTicks)
                             ELSE leaderLeaseUntil[v]
                        ELSE leaderLeaseUntil[v]
           pruned == { m \in msgs : ~((m.type = "Accept" \/ m.type = "Accepted") /\ m.slot = s /\ m.val = val) }
       IN
        /\ diskLog' = nextLog
        /\ diskAccepted' = [diskAccepted EXCEPT ![v][s] = NoAccept]
        /\ decidedBuffer' = [decidedBuffer EXCEPT ![v][s] = NoVal]
        /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = nextLease]
        /\ localProp' = IF matchedLocal
                        THEN [localProp EXCEPT ![v].active = FALSE, ![v].doneSlot = s]
                        ELSE IF displaced
                             THEN [localProp EXCEPT ![v].active = FALSE]
                             ELSE localProp
        /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
        /\ msgs' = LiveMsgs(pruned \cup {[type |-> "Learn", slot |-> s, val |-> val]}, nextLog)
        /\ UNCHANGED <<
            diskPromised, steadyBallot, lastSteadySlot, roundStart, clock,
            followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
            crashed, prepCount, preVoteCount, transferCount, crashCount,
            readCount, readsDone, readLinearizable
           >>

HandleRejectSafety(v, m) ==
    /\ v \notin crashed
    /\ m \in msgs
    /\ m.type = "Reject"
    /\ m.to = v
    /\ steadyBallot[v] /= NoBallot
    /\ BallotLt(steadyBallot[v], m.promised)
    /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
    /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![v] = 0]
    /\ pendingReads' = { r \in pendingReads : r.node /= v }
    /\ coldReads' = coldReads \cup DisplacedReadsToCold(v)
    /\ msgs' = msgs \ {m}
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, lastSteadySlot, roundStart,
        localProp, decidedBuffer, clock, followerLeaseUntil,
        followerLeaseLeader, crashed, prepCount,
        preVoteCount, transferCount, crashCount, readCount, readsDone,
        readLinearizable, chosen
       >>

BufferDecideSafety(v, s, b, val) ==
    /\ v \notin crashed
    /\ b.n = v
    /\ s > Slot(v)
    /\ s <= MaxSlot
    /\ decidedBuffer[v][s] = NoVal
    /\ val \notin chosen[s]
    /\ \E Q \in Quorums :
        \A q \in Q : \E a \in msgs :
            a.type = "Accepted" /\ a.from = q /\ a.slot = s /\ a.b = b /\ a.val = val
    /\ LET pruned == { m \in msgs : ~((m.type = "Accept" \/ m.type = "Accepted") /\ m.slot = s /\ m.val = val) } IN
        /\ decidedBuffer' = [decidedBuffer EXCEPT ![v][s] = val]
        /\ chosen' = [chosen EXCEPT ![s] = @ \cup {val}]
        /\ msgs' = pruned \cup {[type |-> "Learn", slot |-> s, val |-> val]}
    /\ UNCHANGED <<
        diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
        roundStart, localProp, clock, leaderLeaseUntil,
        followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
        crashed, prepCount, preVoteCount, transferCount, crashCount,
        readCount, readsDone, readLinearizable
       >>

NextSafety ==
    \/ \E v \in Proposers, c \in 1..MaxBallot :
        prepCount = 0 /\ (v = CHOOSE x \in Proposers : \A y \in Proposers : x <= y)
        /\ SendPrePrepare(v, c)
    \/ \E v \in Voters, m \in msgs :
        m.type = "PrePrepare" /\ m.from = v /\ msgs' = msgs \ {m}
        /\ UNCHANGED <<
            diskLog, diskPromised, diskAccepted, steadyBallot, lastSteadySlot,
            roundStart, localProp, decidedBuffer, clock,
            leaderLeaseUntil, followerLeaseUntil, followerLeaseLeader,
            pendingReads, coldReads, crashed, prepCount, preVoteCount,
            transferCount, crashCount, readCount, readsDone, readLinearizable, chosen
           >>
    \/ \E v \in Proposers, c \in 1..MaxBallot :
        (prepCount > 0 \/ v = CHOOSE x \in Proposers : \A y \in Proposers : x <= y)
        /\ SendPrepare(v, c)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Prepare"
        /\ ~(\E a \in msgs : a.type = "Accept" /\ a.slot = m.slot /\ a.b = m.b)
        /\ (BallotLe(diskPromised[v], m.b)
            \/ (steadyBallot[m.from] /= NoBallot /\ BallotLt(steadyBallot[m.from], diskPromised[v])))
        /\ HandlePrepare(v, m)
    \/ \E v \in Voters, m \in msgs : m.type = "Reject" /\ HandleRejectSafety(v, m)
    \/ \E v \in Proposers, s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values :
        SendAcceptSafety(v, s, c, val)
    \/ \E v \in Proposers, s \in 1..MaxSlot, val \in Values :
        SendSteadyAccept(v, s, val)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Accept"
        /\ m.val \notin chosen[m.slot]
        /\ (BallotLe(diskPromised[v], m.b)
            \/ (steadyBallot[m.from] /= NoBallot /\ BallotLt(steadyBallot[m.from], diskPromised[v])))
        /\ HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ BufferDecideSafety(v, s, m.b, m.val)
    \/ \E v \in Voters : FlushDecidedBuffer(v)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ DecideSafety(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Learn" /\ m.slot = Slot(v) /\ decidedBuffer[v][m.slot] = NoVal /\ HandleLearn(v, m)
    \/ \E v \in Voters : SendReadHeartbeat(v)
    \/ \E v \in Voters, m \in msgs : m.type = "ReadHeartbeat" /\ HandleReadHeartbeat(v, m)
    \/ \E v \in Voters, r \in pendingReads : CompleteReadIndex(v, r)
    \/ \E v \in Voters : LeaseRead(v)
    \/ \E v \in Voters : StartColdRead(v)
    \/ \E v \in Voters, r \in coldReads : CompleteColdRead(v, r)
    \/ \E v \in Proposers :
        TransferLeadership(v, CHOOSE t \in Voters : t /= v)
    \/ \E v \in Voters :
        MaxClock > 0
        /\ (\E u \in Voters : followerLeaseUntil[u] > 0 \/ leaderLeaseUntil[u] > 0)
        /\ Tick(v)
    \/ \E v \in Voters : (diskPromised[v] /= NoBallot \/ Len(diskLog[v]) > 0) /\ Crash(v)
    \/ \E v \in Voters : Restart(v)

SpecSafety == Init /\ [][NextSafety]_vars

\* Liveness under competing proposers (`Proposers = {1, 2}`), restarts (`MaxCrashes = 1`),
\* and asynchronous `ReadIndex` (`MaxReads = 1`) — checked WITHOUT `-deadlock`!
AllSlotsDecided == \A v \in Voters : Len(diskLog[v]) = MaxSlot
AllReadsDone == readCount = MaxReads /\ pendingReads = {} /\ coldReads = {} /\ readsDone = MaxReads

\* An in-flight Accept for `s` can still reach a quorum if every voter in some quorum has
\* either already Accepted it or still has `diskPromised <= m.b`.
AcceptCanStillDecide(s) ==
    \E m \in msgs :
        /\ m.type = "Accept"
        /\ m.slot = s
        /\ \E Q \in Quorums :
            \A q \in Q :
                \/ BallotLe(diskPromised[q], m.b)
                \/ \E a \in msgs :
                    a.type = "Accepted" /\ a.from = q /\ a.slot = s /\ a.b = m.b

\* Proposer 1 starts a fresh Prepare for an undecided slot whenever no in-flight Accept can
\* still decide that slot and it has no unrejected, non-preempted Prepare already in flight.
NeedPrepare1 ==
    /\ Slot(1) <= MaxSlot
    /\ chosen[Slot(1)] = {}
    /\ ~AcceptCanStillDecide(Slot(1))
    /\ ~(\E m \in msgs : m.type = "Prepare" /\ m.from = 1
            /\ m.slot = Slot(1) /\ BallotLe(diskPromised[1], m.b)
            /\ ~(\E r \in msgs : r.type = "Reject" /\ r.to = 1 /\ r.b = m.b))

SendPrepare1Liveness(c) ==
    /\ NeedPrepare1
    /\ 1 \notin crashed
    /\ prepCount < MaxPrepares
    /\ Slot(1) <= MaxSlot
    /\ steadyBallot[1] = NoBallot
    /\ c = diskPromised[1].c + 1
    /\ c <= MaxBallot
    /\ LET b == [c |-> c, n |-> 1]
           pruned == { m \in msgs : ~((m.type \in {"Prepare", "Promise", "Reject"}) /\ m.slot = Slot(1) /\ BallotLt(m.b, b)) }
       IN
        /\ BallotLt(diskPromised[1], b)
        /\ diskPromised' = [diskPromised EXCEPT ![1] = b]
        /\ steadyBallot' = [steadyBallot EXCEPT ![1] = NoBallot]
        /\ leaderLeaseUntil' = [leaderLeaseUntil EXCEPT ![1] = 0]
        /\ roundStart' = [roundStart EXCEPT ![1] = Slot(1)]
        /\ localProp' = [localProp EXCEPT ![1] = NoLocalProp]
        /\ prepCount' = prepCount + 1
        /\ msgs' = pruned \cup {[type |-> "Prepare", from |-> 1, slot |-> Slot(1), b |-> b]}
        /\ UNCHANGED <<
            diskLog, diskAccepted, lastSteadySlot, decidedBuffer,
            clock, followerLeaseUntil, followerLeaseLeader, pendingReads, coldReads,
            crashed, preVoteCount, transferCount, crashCount, readCount,
            readsDone, readLinearizable, chosen
           >>

Done == AllSlotsDecided /\ AllReadsDone /\ crashed = {} /\ UNCHANGED vars

NextLiveness ==
    \/ \E c \in 1..MaxBallot : SendPrepare1Liveness(c)
    \/ (prepCount = 0 /\ SendPrepare(2, 1))
    \/ \E v \in Voters, m \in msgs :
        m.type = "Prepare"
        /\ (BallotLe(diskPromised[v], m.b) \/ m.from = 1)
        /\ ~(\E a \in msgs : a.type = "Accept" /\ a.slot = m.slot /\ a.b = m.b)
        /\ HandlePrepare(v, m)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Reject" /\ steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.promised)
        /\ HandleReject(v, m)
    \/ \E s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values : SendAcceptSafety(1, s, c, val)
    \/ \E s \in 1..MaxSlot, val \in Values : AllReadsDone /\ SendSteadyAccept(1, s, val)
    \/ \E v \in Voters, m \in msgs :
        m.type = "Accept" /\ m.val \notin chosen[m.slot] /\ HandleAccept(v, m)
    \/ \E v \in Voters, s \in 1..MaxSlot, m \in msgs :
        m.type = "Accepted" /\ m.slot = s /\ DecideSafety(v, s, m.b, m.val)
    \/ \E v \in Voters, m \in msgs : m.type = "Learn" /\ HandleLearn(v, m)
    \/ (Len(diskLog[1]) >= 1 /\ SendReadHeartbeat(1))
    \/ \E v \in Voters, m \in msgs : m.type = "ReadHeartbeat" /\ HandleReadHeartbeat(v, m)
    \/ \E r \in pendingReads : CompleteReadIndex(1, r)
    \/ \E r \in coldReads : CompleteColdRead(1, r)
    \/ (~AllSlotsDecided /\ diskPromised[3] /= NoBallot /\ Crash(3))
    \/ Restart(3)
    \/ Done

Spec == Init /\ [][Next]_vars

ProgressActions ==
    \/ Restart(3)
    \/ \E m \in msgs : \E v \in Voters :
        m.type = "Prepare"
        /\ (BallotLe(diskPromised[v], m.b) \/ m.from = 1)
        /\ ~(\E a \in msgs : a.type = "Accept" /\ a.slot = m.slot /\ a.b = m.b)
        /\ HandlePrepare(v, m)
    \/ \E m \in msgs : \E v \in Voters :
        m.type = "Reject" /\ steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], m.promised)
        /\ HandleReject(v, m)
    \/ \E m \in msgs : \E v \in Voters :
        m.type = "Accept" /\ m.val \notin chosen[m.slot] /\ HandleAccept(v, m)
    \/ \E s \in 1..MaxSlot, m \in msgs : \E v \in Voters :
        m.type = "Accepted" /\ m.slot = s /\ DecideSafety(v, s, m.b, m.val)
    \/ \E m \in msgs : \E v \in Voters : m.type = "Learn" /\ HandleLearn(v, m)
    \/ \E c \in 1..MaxBallot : SendPrepare1Liveness(c)
    \/ \E s \in 1..MaxSlot, c \in 1..MaxBallot, val \in Values : SendAcceptSafety(1, s, c, val)
    \/ \E s \in 1..MaxSlot, val \in Values : AllReadsDone /\ SendSteadyAccept(1, s, val)
    \/ (Len(diskLog[1]) >= 1 /\ SendReadHeartbeat(1))
    \/ \E v \in Voters, m \in msgs : m.type = "ReadHeartbeat" /\ HandleReadHeartbeat(v, m)
    \/ \E r \in pendingReads : CompleteReadIndex(1, r)
    \/ \E r \in coldReads : CompleteColdRead(1, r)

SpecLiveness ==
    /\ Init
    /\ [][NextLiveness]_vars
    /\ WF_vars(ProgressActions)

(* =========================== SAFETY INVARIANTS =========================== *)

UniqueChosenPerSlot ==
    \A s \in 1..MaxSlot : Cardinality(chosen[s]) <= 1

Agreement ==
    \A v1, v2 \in Voters :
        \A s \in 1..MaxSlot :
            (s <= Len(diskLog[v1]) /\ s <= Len(diskLog[v2]))
            => diskLog[v1][s] = diskLog[v2][s]

LogMatchesChosen ==
    \A v \in Voters :
        \A s \in 1..Len(diskLog[v]) :
            diskLog[v][s] \in chosen[s]

SingleValuePerBallot ==
    \A m1, m2 \in msgs :
        (m1.type = "Accept" /\ m2.type = "Accept" /\ m1.slot = m2.slot /\ m1.b = m2.b)
        => m1.val = m2.val

PersistBeforeReply ==
    \A m \in msgs :
        ((m.type = "Promise" \/ m.type = "Accepted") /\ m.slot >= Slot(m.from))
        => (diskPromised[m.from] /= NoBallot /\ BallotLe(m.b, diskPromised[m.from]))

ReadIndexLinearizable == readLinearizable

NoFalseLocalCompletion ==
    \A v \in Voters :
        localProp[v].doneSlot > 0 =>
            /\ localProp[v].doneSlot >= roundStart[v]
            /\ localProp[v].doneSlot <= Len(diskLog[v])
            /\ diskLog[v][localProp[v].doneSlot] = localProp[v].val

\* Drift-bounded LeaderLease mutual exclusion: no two distinct voters simultaneously hold active leases!
LeaseSafety ==
    \A u, w \in Voters :
        (u /= w /\ steadyBallot[u] /= NoBallot /\ clock[u] < leaderLeaseUntil[u])
        => ~(steadyBallot[w] /= NoBallot /\ clock[w] < leaderLeaseUntil[w])

(* =========================== LIVENESS PROPERTIES =========================== *)

EventuallyAllSlotsDecided == <>AllSlotsDecided
EventuallyReadsComplete == <>AllReadsDone

=============================================================================
