----------------------- MODULE RelegaReconfigCompaction -----------------------
(*
 * Formal TLA+ specification of Relega v0.4.0 Joint Consensus voter reconfiguration
 * (`ReconfigureJoint` -> `ReconfigureFinalize`), monotonic `diskPromised`,
 * steady-state leader `steadyBallot` pipeline barrier across Joint Consensus,
 * live client `Ops` committing DURING `CfgJoint`, and snapshot-based compaction
 * (`Compact` + `InstallSnapshot` preserving `max(diskPromised)`).
 *)

EXTENDS Integers, Sequences, FiniteSets, TLC

CONSTANTS
    AllNodes,        \* Universe of node IDs, e.g. {1, 2, 3, 4} or {1, 2, 3, 4, 5}
    InitVoters,      \* Initial voting group, e.g. {1, 2, 3}
    TargetVoters,    \* Target voting group for ReconfigureJoint, e.g. {2, 3, 4} or {1..5}
    Proposers,       \* Proposers covering old, continuing, and joining nodes
    Ops,             \* Symmetry set of conflicting client commands, e.g. {op1, op2}
    NoVal,           \* Model value sentinel for empty accepted / lastOp
    MaxSlot,         \* Bounded slot horizon (4: ReconfJoint -> OpInJoint -> ReconfFinal -> OpInFinal)
    MaxBallot,       \* Bounded ballot counter horizon (2)
    MaxProposals,    \* Total proposal budget across the run
    MaxPerSlotProps, \* Per-slot proposal cap (2: allows competing ballots in any slot)
    MaxVotes,        \* Active undecided-slot vote set bound
    MaxCompactions,  \* Compaction event budget
    MaxCrashes       \* Crash event budget (2 for 5-voter configs!)

Compactors == {CHOOSE x \in (InitVoters \cap TargetVoters) : TRUE}

ASSUME InitVoters \subseteq AllNodes
ASSUME TargetVoters \subseteq AllNodes
ASSUME Proposers \subseteq AllNodes
ASSUME Cardinality(InitVoters) >= 1
ASSUME Cardinality(TargetVoters) >= 1
ASSUME MaxSlot >= 3
ASSUME MaxBallot >= 1
ASSUME MaxProposals >= 1
ASSUME MaxPerSlotProps >= 1

OpSymmetry == Permutations(Ops)

NoBallot == [c |-> 0, n |-> 0]
Ballots == [c : 1..MaxBallot, n : Proposers]
OptBallots == Ballots \cup {NoBallot}
Commands == Ops \cup {"ReconfJoint", "ReconfFinal"}

NoAccept == [b |-> NoBallot, v |-> NoVal]
OptAccepts == [b : Ballots, v : Commands] \cup {NoAccept}

BallotLt(a, b) ==
    \/ a.c < b.c
    \/ (a.c = b.c /\ a.n < b.n)

BallotLe(a, b) == a = b \/ BallotLt(a, b)

MaxBallotOf(a, b) == IF BallotLe(a, b) THEN b ELSE a

\* Dynamic voter configuration states.
CfgInit  == [kind |-> "Single", old |-> InitVoters, new |-> InitVoters]
CfgJoint == [kind |-> "Joint",  old |-> InitVoters, new |-> TargetVoters]
CfgFinal == [kind |-> "Single", old |-> TargetVoters, new |-> TargetVoters]
Configs  == {CfgInit, CfgJoint, CfgFinal}

\* Allow live client Ops DURING CfgJoint as well as under CfgFinal!
AllowedProposal(cfg, slot) ==
    IF cfg = CfgInit THEN {"ReconfJoint"}
    ELSE IF cfg = CfgJoint THEN
        IF slot = 2 THEN Ops \cup {"ReconfFinal"} ELSE {"ReconfFinal"}
    ELSE Ops

ConfigMembers(cfg) ==
    IF cfg.kind = "Single" THEN cfg.old ELSE cfg.old \cup cfg.new

IsQuorum(cfg, Q) ==
    IF cfg.kind = "Single" THEN
        2 * Cardinality(Q \cap cfg.old) > Cardinality(cfg.old)
    ELSE
        /\ 2 * Cardinality(Q \cap cfg.old) > Cardinality(cfg.old)
        /\ 2 * Cardinality(Q \cap cfg.new) > Cardinality(cfg.new)

MinQuorumsOf(cfg) ==
    { Q \in SUBSET ConfigMembers(cfg) :
        IsQuorum(cfg, Q) /\ \A x \in Q : ~IsQuorum(cfg, Q \ {x}) }

MinQuorumsInit  == MinQuorumsOf(CfgInit)
MinQuorumsJoint == MinQuorumsOf(CfgJoint)
MinQuorumsFinal == MinQuorumsOf(CfgFinal)

MinQuorumsFor(cfg) ==
    IF cfg = CfgInit THEN MinQuorumsInit
    ELSE IF cfg = CfgJoint THEN MinQuorumsJoint
    ELSE MinQuorumsFinal

\* Deterministic partition state capturing epochs, tickets, receipts, lastOp, and voter config.
InitMachine == [
    epoch    |-> 0,
    ticket   |-> 0,
    receipts |-> 0,
    lastOp   |-> NoVal,
    cfg      |-> CfgInit
]

ApplyOne(st, cmd) ==
    IF cmd \in Ops THEN
        [st EXCEPT !.epoch = @ + 1, !.ticket = @ + 1, !.receipts = @ + 1, !.lastOp = cmd]
    ELSE IF cmd = "ReconfJoint" /\ st.cfg = CfgInit THEN
        [st EXCEPT !.cfg = CfgJoint]
    ELSE IF cmd = "ReconfFinal" /\ st.cfg = CfgJoint THEN
        [st EXCEPT !.cfg = CfgFinal]
    ELSE
        st

ApplySeq(st, seq) ==
    IF Len(seq) = 0 THEN st
    ELSE IF Len(seq) = 1 THEN ApplyOne(st, seq[1])
    ELSE IF Len(seq) = 2 THEN ApplyOne(ApplyOne(st, seq[1]), seq[2])
    ELSE IF Len(seq) = 3 THEN ApplyOne(ApplyOne(ApplyOne(st, seq[1]), seq[2]), seq[3])
    ELSE ApplyOne(ApplyOne(ApplyOne(ApplyOne(st, seq[1]), seq[2]), seq[3]), seq[4])

VARIABLES
    diskBaseSlot,   \* [AllNodes -> 0..MaxSlot]
    diskBaseState,  \* [AllNodes -> MachineState]
    diskTail,       \* [AllNodes -> Seq(Commands)]
    diskPromised,   \* [AllNodes -> OptBallots]: STRICTLY MONOTONIC across slots & snapshots!
    diskAccepted,   \* [AllNodes -> OptAccepts]
    steadyBallot,   \* [AllNodes -> OptBallots]: volatile steady leader ballot (fenced on reconfig/crash)
    lastSteadySlot, \* [AllNodes -> 0..MaxSlot]: highest slot sent under steadyBallot (prevents slot reuse!)
    proposals,      \* Active Phase-2a Accept proposals [slot, b, val]
    votes,          \* Active durable Phase-2b Accepted confirmations [from, slot, b, val]
    propCount,      \* Total proposals emitted so far
    compactCount,   \* Total local compactions performed so far
    crashCount,     \* Total crashes injected so far
    crashed,        \* SUBSET AllNodes
    chosen,         \* [1..MaxSlot -> SUBSET Commands]
    maxPromisedEver \* Ghost variable proving diskPromised NEVER regresses on any node!

vars == <<
    diskBaseSlot, diskBaseState, diskTail,
    diskPromised, diskAccepted, steadyBallot, lastSteadySlot, proposals, votes,
    propCount, compactCount, crashCount, crashed, chosen, maxPromisedEver
>>

LastSlot(v) == diskBaseSlot[v] + Len(diskTail[v])
NextSlot(v) == LastSlot(v) + 1
CurrentState(v) == ApplySeq(diskBaseState[v], diskTail[v])
CurrentCfg(v) == CurrentState(v).cfg

CanVote(v) ==
    /\ v \in ConfigMembers(CurrentCfg(v))
    /\ (v \in InitVoters \/ LastSlot(v) > 0)

ActiveProps(base, tail, props) ==
    { p \in props : \E n \in AllNodes : base[n] + Len(tail[n]) + 1 <= p.slot }

ActiveVotes(base, tail, vs) ==
    { x \in vs : \E n \in AllNodes : base[n] + Len(tail[n]) + 1 <= x.slot }

ProposalBound ==
    /\ propCount <= MaxProposals
    /\ Cardinality(votes) <= MaxVotes
    /\ compactCount <= MaxCompactions
    /\ crashCount <= MaxCrashes

TypeOK ==
    /\ \A v \in AllNodes :
        /\ diskBaseSlot[v] \in 0..MaxSlot
        /\ diskTail[v] \in Seq(Commands)
        /\ LastSlot(v) <= MaxSlot
        /\ diskBaseState[v].cfg \in Configs
        /\ diskPromised[v] \in OptBallots
        /\ diskAccepted[v] \in OptAccepts
        /\ steadyBallot[v] \in OptBallots
        /\ lastSteadySlot[v] \in 0..MaxSlot
        /\ maxPromisedEver[v] \in OptBallots
    /\ propCount \in 0..MaxProposals
    /\ compactCount \in 0..MaxCompactions
    /\ crashCount \in 0..MaxCrashes
    /\ crashed \subseteq AllNodes
    /\ \A s \in 1..MaxSlot : chosen[s] \subseteq Commands

Init ==
    /\ diskBaseSlot    = [v \in AllNodes |-> 0]
    /\ diskBaseState   = [v \in AllNodes |-> InitMachine]
    /\ diskTail        = [v \in AllNodes |-> <<>>]
    /\ diskPromised    = [v \in AllNodes |-> NoBallot]
    /\ diskAccepted    = [v \in AllNodes |-> NoAccept]
    /\ steadyBallot    = [v \in AllNodes |-> NoBallot]
    /\ lastSteadySlot  = [v \in AllNodes |-> 0]
    /\ proposals       = {}
    /\ votes           = {}
    /\ propCount       = 0
    /\ compactCount    = 0
    /\ crashCount      = 0
    /\ crashed         = {}
    /\ chosen          = [s \in 1..MaxSlot |-> {}]
    /\ maxPromisedEver = [v \in AllNodes |-> NoBallot]

(*
 * Phase 1 + 2a: Proposer `v` obtains a minimal quorum `Q` of durable promises under
 * `CurrentCfg(v)` (Single majority or Joint dual-majority), persists monotonic
 * `diskPromised` across `Q`, establishes `steadyBallot[v] = b` (fenced if `val` is a
 * reconfiguration boundary command!), and emits proposal `[slot, b, val]`.
 *)
QuorumPropose(v, c, val) ==
    /\ propCount < MaxProposals
    /\ v \in Proposers
    /\ v \notin crashed
    /\ CanVote(v)
    /\ NextSlot(v) <= MaxSlot
    /\ LET s   == NextSlot(v)
           b   == [c |-> c, n |-> v]
           cfg == CurrentCfg(v)
           slotProps == { p \in proposals : p.slot = s }
           eligible == { q \in ConfigMembers(cfg) :
                q \notin crashed
                /\ CanVote(q)
                /\ NextSlot(q) = s
                /\ CurrentCfg(q) = cfg
                /\ BallotLe(diskPromised[q], b) }
           availQuorums == { Q \in MinQuorumsFor(cfg) : Q \subseteq eligible }
           firstProposers ==
               IF s < MaxSlot /\ slotProps = {}
               THEN {CHOOSE p \in (Proposers \cap ConfigMembers(cfg)) : TRUE}
               ELSE Proposers
           quorumPool ==
               IF slotProps = {} /\ (\A q \in eligible : diskAccepted[q] = NoAccept)
               THEN IF availQuorums = {} THEN {} ELSE {CHOOSE Q \in availQuorums : TRUE}
               ELSE availQuorums
       IN
        /\ v \in firstProposers
        /\ \A n \in AllNodes : n \in crashed \/ LastSlot(n) >= s - 1
        /\ Cardinality(slotProps) < MaxPerSlotProps
        /\ (chosen[s] = {} \/ \E alt \in AllowedProposal(cfg, s) : alt \notin chosen[s])
        /\ (c = 1 \/ \E p \in slotProps : p.b.c = c - 1)
        /\ ~(\E p \in slotProps : p.b = b)
        /\ \E Q \in quorumPool :
            /\ LET accs == { diskAccepted[q] : q \in { x \in Q : diskAccepted[x] /= NoAccept } } IN
                \/ (accs = {} /\ val \in AllowedProposal(cfg, s))
                \/ (\E best \in accs :
                        /\ val = best.v
                        /\ \A other \in accs : BallotLe(other.b, best.b))
            /\ LET nextProm == [n \in AllNodes |-> IF n \in Q THEN MaxBallotOf(diskPromised[n], b) ELSE diskPromised[n]] IN
                /\ diskPromised' = nextProm
                /\ maxPromisedEver' = [n \in AllNodes |-> MaxBallotOf(maxPromisedEver[n], nextProm[n])]
            \* Pipeline barrier across reconfiguration: clear steadyBallot when proposing ReconfJoint/ReconfFinal!
            /\ steadyBallot' = [n \in AllNodes |->
                    IF n = v THEN (IF val \in Ops THEN b ELSE NoBallot)
                    ELSE IF n \in Q /\ steadyBallot[n] /= NoBallot /\ BallotLt(steadyBallot[n], b) THEN NoBallot
                    ELSE steadyBallot[n]]
            /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = s]
            /\ proposals' = proposals \cup {[slot |-> s, b |-> b, val |-> val]}
            /\ propCount' = propCount + 1
            /\ UNCHANGED <<diskBaseSlot, diskBaseState, diskTail, diskAccepted, votes, compactCount, crashCount, crashed, chosen>>

(*
 * Steady-state 1-RTT fast path: live leader `v` with `steadyBallot[v] = b` and non-reconfig
 * command `val \in Ops` skips Phase 1 on the next slot under the SAME configuration!
 *)
SteadyPropose(v, val) ==
    /\ propCount < MaxProposals
    /\ v \in Proposers
    /\ v \notin crashed
    /\ CanVote(v)
    /\ NextSlot(v) <= MaxSlot
    /\ steadyBallot[v] /= NoBallot
    /\ steadyBallot[v].n = v
    /\ diskPromised[v] = steadyBallot[v]
    /\ diskAccepted[v] = NoAccept
    /\ LET s   == NextSlot(v)
           b   == steadyBallot[v]
           cfg == CurrentCfg(v)
           slotProps == { p \in proposals : p.slot = s }
       IN
        /\ s > lastSteadySlot[v]
        /\ val \in (AllowedProposal(cfg, s) \cap Ops)
        /\ \A n \in AllNodes : n \in crashed \/ LastSlot(n) >= s - 1
        /\ Cardinality(slotProps) < MaxPerSlotProps
        /\ ~(\E p \in slotProps : p.b = b)
        /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = s]
        /\ proposals' = proposals \cup {[slot |-> s, b |-> b, val |-> val]}
        /\ propCount' = propCount + 1
        /\ UNCHANGED <<
            diskBaseSlot, diskBaseState, diskTail, diskPromised, diskAccepted,
            steadyBallot, votes, compactCount, crashCount, crashed, chosen, maxPromisedEver
           >>

(*
 * Phase 2b: Individual active voter persists monotonic `diskPromised` and `diskAccepted` before voting.
 *)
HandleAccept(v, p) ==
    /\ Cardinality(votes) < MaxVotes
    /\ v \notin crashed
    /\ CanVote(v)
    /\ p \in proposals
    /\ p.slot = NextSlot(v)
    /\ p.val \notin chosen[p.slot]
    /\ p.b.n \in ConfigMembers(CurrentCfg(v))
    /\ BallotLe(diskPromised[v], p.b)
    /\ ~(\E x \in votes : x.from = v /\ x.slot = p.slot /\ x.b = p.b)
    /\ (diskAccepted[v] = NoAccept \/ diskAccepted[v].b /= p.b \/ diskAccepted[v].v = p.val)
    /\ diskPromised' = [diskPromised EXCEPT ![v] = MaxBallotOf(@, p.b)]
    /\ maxPromisedEver' = [maxPromisedEver EXCEPT ![v] = MaxBallotOf(@, p.b)]
    /\ diskAccepted' = [diskAccepted EXCEPT ![v] = [b |-> p.b, v |-> p.val]]
    /\ steadyBallot' = IF steadyBallot[v] /= NoBallot /\ BallotLt(steadyBallot[v], p.b)
                       THEN [steadyBallot EXCEPT ![v] = NoBallot]
                       ELSE steadyBallot
    /\ votes' = votes \cup {[from |-> v, slot |-> p.slot, b |-> p.b, val |-> p.val]}
    /\ UNCHANGED <<diskBaseSlot, diskBaseState, diskTail, lastSteadySlot, proposals, propCount, compactCount, crashCount, crashed, chosen>>

(*
 * Decision: Voter appends `p.val`, PRESERVES strictly monotonic `diskPromised` (NEVER resets!),
 * clears single-slot `diskAccepted`, and clears `steadyBallot` on any config change!
 *)
Decide(v, p) ==
    /\ v \notin crashed
    /\ CanVote(v)
    /\ p \in proposals
    /\ p.slot = NextSlot(v)
    /\ p.val \notin chosen[p.slot]
    /\ LET cfg == CurrentCfg(v)
           acceptedBy == { x.from : x \in { y \in votes :
                y.slot = p.slot /\ y.b = p.b /\ y.val = p.val } }
           deciders == { x \in AllNodes :
                x \notin crashed /\ CanVote(x) /\ NextSlot(x) = p.slot /\ CurrentCfg(x) = cfg }
           nextTail == [diskTail EXCEPT ![v] = Append(@, p.val)]
       IN
        /\ \A x \in deciders : v <= x
        /\ IsQuorum(cfg, acceptedBy)
        /\ diskTail' = nextTail
        /\ diskAccepted' = [diskAccepted EXCEPT ![v] = NoAccept]
        /\ steadyBallot' = IF p.val \notin Ops
                           THEN [steadyBallot EXCEPT ![v] = NoBallot]
                           ELSE steadyBallot
        /\ chosen' = [chosen EXCEPT ![p.slot] = @ \cup {p.val}]
        /\ proposals' = ActiveProps(diskBaseSlot, nextTail, { q \in proposals : q.slot /= p.slot \/ q.val /= p.val })
        /\ votes' = ActiveVotes(diskBaseSlot, nextTail, { x \in votes : x.slot /= p.slot \/ x.val /= p.val })
        /\ UNCHANGED <<diskBaseSlot, diskBaseState, diskPromised, lastSteadySlot, propCount, compactCount, crashCount, crashed, maxPromisedEver>>

(*
 * Catch-up via Learn: PRESERVES strictly monotonic `diskPromised`, clears `steadyBallot` and `diskAccepted`.
 *)
HandleLearn(v, val) ==
    /\ v \notin crashed
    /\ NextSlot(v) <= MaxSlot
    /\ val \in chosen[NextSlot(v)]
    /\ LET nextTail == [diskTail EXCEPT ![v] = Append(@, val)] IN
        /\ diskTail' = nextTail
        /\ diskAccepted' = [diskAccepted EXCEPT ![v] = NoAccept]
        /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
        /\ proposals' = ActiveProps(diskBaseSlot, nextTail, proposals)
        /\ votes' = ActiveVotes(diskBaseSlot, nextTail, votes)
        /\ UNCHANGED <<diskBaseSlot, diskBaseState, diskPromised, lastSteadySlot, propCount, compactCount, crashCount, crashed, chosen, maxPromisedEver>>

(*
 * Local atomic consensus-log compaction preserving monotonic `diskPromised` & active `diskAccepted`.
 *)
Compact(v) ==
    /\ compactCount < MaxCompactions
    /\ v \in Compactors
    /\ v \notin crashed
    /\ Len(diskTail[v]) > 0
    /\ diskBaseSlot'  = [diskBaseSlot  EXCEPT ![v] = LastSlot(v)]
    /\ diskBaseState' = [diskBaseState EXCEPT ![v] = CurrentState(v)]
    /\ diskTail'      = [diskTail      EXCEPT ![v] = <<>>]
    /\ compactCount'  = compactCount + 1
    /\ UNCHANGED <<diskPromised, diskAccepted, steadyBallot, lastSteadySlot, proposals, votes, propCount, crashCount, crashed, chosen, maxPromisedEver>>

(*
 * Authenticated snapshot catch-up (`InstallSnapshot`):
 * PRESERVES monotonic `diskPromised[dst] = max(diskPromised[dst], diskPromised[src])`
 * (matching Phase 1 `ReplaceImage` monotonicity invariant!) and clears volatile `steadyBallot`.
 *)
InstallSnapshot(src, dst) ==
    /\ src /= dst
    /\ src \notin crashed
    /\ dst \notin crashed
    /\ src \in ConfigMembers(CurrentCfg(dst))
    /\ src \in ConfigMembers(diskBaseState[src].cfg)
    /\ diskBaseSlot[dst] = 0
    /\ diskBaseSlot[src] > LastSlot(dst)
    /\ LET nextBase == [diskBaseSlot EXCEPT ![dst] = diskBaseSlot[src]]
           nextTail == [diskTail     EXCEPT ![dst] = <<>>]
           mergedProm == MaxBallotOf(diskPromised[dst], diskPromised[src])
       IN
        /\ diskBaseSlot'    = nextBase
        /\ diskBaseState'   = [diskBaseState   EXCEPT ![dst] = diskBaseState[src]]
        /\ diskTail'        = nextTail
        /\ diskPromised'    = [diskPromised    EXCEPT ![dst] = mergedProm]
        /\ maxPromisedEver' = [maxPromisedEver EXCEPT ![dst] = MaxBallotOf(@, mergedProm)]
        /\ diskAccepted'    = [diskAccepted    EXCEPT ![dst] = NoAccept]
        /\ steadyBallot'    = [steadyBallot    EXCEPT ![dst] = NoBallot]
        /\ lastSteadySlot'  = [lastSteadySlot  EXCEPT ![dst] = 0]
        /\ proposals'       = ActiveProps(nextBase, nextTail, proposals)
        /\ votes'           = ActiveVotes(nextBase, nextTail, votes)
        /\ UNCHANGED <<propCount, compactCount, crashCount, crashed, chosen>>

\* Allow up to 2 simultaneous crashes when active voter membership has >= 5 nodes, else 1.
MaxConcurrentCrashes(v) ==
    IF Cardinality(ConfigMembers(CurrentCfg(v))) >= 5 /\ CurrentCfg(v).kind = "Single"
    THEN 2
    ELSE 1

Crash(v) ==
    /\ crashCount < MaxCrashes
    /\ Cardinality(crashed) < MaxConcurrentCrashes(v)
    /\ v \notin crashed
    /\ CanVote(v)
    /\ LastSlot(v) < MaxSlot
    /\ (diskPromised[v] /= NoBallot \/ LastSlot(v) > 0)
    /\ crashed' = crashed \cup {v}
    /\ crashCount' = crashCount + 1
    /\ steadyBallot' = [steadyBallot EXCEPT ![v] = NoBallot]
    /\ lastSteadySlot' = [lastSteadySlot EXCEPT ![v] = 0]
    /\ UNCHANGED <<
        diskBaseSlot, diskBaseState, diskTail, diskPromised, diskAccepted,
        proposals, votes, propCount, compactCount, chosen, maxPromisedEver
       >>

Restart(v) ==
    /\ v \in crashed
    /\ crashed' = crashed \ {v}
    /\ UNCHANGED <<
        diskBaseSlot, diskBaseState, diskTail, diskPromised, diskAccepted,
        steadyBallot, lastSteadySlot, proposals, votes, propCount, compactCount, crashCount, chosen, maxPromisedEver
       >>

Next ==
    \/ \E v \in Proposers, c \in 1..MaxBallot, val \in Commands : QuorumPropose(v, c, val)
    \/ \E v \in Proposers, val \in Ops : SteadyPropose(v, val)
    \/ \E v \in AllNodes, p \in proposals : HandleAccept(v, p)
    \/ \E v \in AllNodes, p \in proposals : Decide(v, p)
    \/ \E v \in AllNodes, val \in Commands : HandleLearn(v, val)
    \/ \E v \in AllNodes : Compact(v)
    \/ \E src, dst \in AllNodes : InstallSnapshot(src, dst)
    \/ \E v \in AllNodes : Crash(v) \/ Restart(v)

Spec == Init /\ [][Next]_vars

(* =========================== SAFETY INVARIANTS =========================== *)

\* 1. At most one value can ever be chosen per slot, including Ops during CfgJoint!
UniqueChosenPerSlot ==
    \A s \in 1..MaxSlot : Cardinality(chosen[s]) <= 1

ChosenAt(s) == CHOOSE x \in chosen[s] : TRUE

RECURSIVE ChosenPrefixState(_)
ChosenPrefixState(k) ==
    IF k = 0 THEN InitMachine
    ELSE ApplyOne(ChosenPrefixState(k - 1), ChosenAt(k))

\* 2. Every voter's tail entries match the quorum-chosen command for those slots.
TailMatchesChosen ==
    \A v \in AllNodes :
        \A i \in 1..Len(diskTail[v]) :
            diskTail[v][i] \in chosen[diskBaseSlot[v] + i]

\* 3. State equivalence across compaction & InstallSnapshot.
StateEquivalence ==
    \A v \in AllNodes :
        (\A s \in 1..LastSlot(v) : chosen[s] /= {}) =>
            CurrentState(v) = ChosenPrefixState(LastSlot(v))

\* 4. Every compacted base snapshot matches the exact chosen prefix state.
BaseSnapshotMatchesChosen ==
    \A v \in AllNodes :
        diskBaseSlot[v] > 0 =>
            /\ (\A s \in 1..diskBaseSlot[v] : chosen[s] /= {})
            /\ diskBaseState[v] = ChosenPrefixState(diskBaseSlot[v])

\* 5. Single value per ballot across all dynamic configurations.
SingleValuePerBallot ==
    \A p1, p2 \in proposals :
        (p1.slot = p2.slot /\ p1.b = p2.b) => p1.val = p2.val

\* 6. Persist-before-reply survives crashes, compaction, and InstallSnapshot!
PersistBeforeReply ==
    \A x \in votes :
        x.slot = NextSlot(x.from) =>
            (diskPromised[x.from] /= NoBallot /\ BallotLe(x.b, diskPromised[x.from]))

\* 7. Strict monotonicity of diskPromised across slots, compactions, and snapshots!
PromisedMonotonic ==
    \A v \in AllNodes : diskPromised[v] = maxPromisedEver[v]

=============================================================================
