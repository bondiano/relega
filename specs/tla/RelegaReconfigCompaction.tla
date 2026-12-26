----------------------- MODULE RelegaReconfigCompaction -----------------------
(*
 * Formal TLA+ specification of Relega's Joint Consensus voter reconfiguration
 * (`ReconfigureJoint` -> `ReconfigureFinalize`) and snapshot-based consensus-log
 * compaction (`Compact` + `InstallSnapshot`) (`AC-S8.5` and Post-`R6`).
 *
 * Model abstraction:
 * - Phase 1 + 2a (`QuorumPropose`) atomically gathers a minimal quorum `Q` of
 *   durable promises under `CurrentCfg(v)` (Single majority or Joint dual-majority),
 *   persists `diskPromised` across `Q`, and locks either the highest-ballot
 *   durable `diskAccepted` in `Q` or a fresh valid command. Ballot counter `c > 1`
 *   fires only as a genuine ballot bump once a `c - 1` proposal exists in the slot.
 * - Phase 2b (`HandleAccept`), `Decide`, `HandleLearn`, local atomic `Compact`,
 *   authenticated `InstallSnapshot`, `Crash`, and `Restart` execute as distinct
 *   interleaved actions, modeling partial accepts, competing ballots, ballot-bump
 *   recovery, mid-round crashes, and snapshot catch-up across dynamic quorums.
 * - Across `MaxSlot = 3`, slot 1 transitions `CfgInit -> CfgJoint` (`ReconfJoint`),
 *   slot 2 transitions `CfgJoint -> CfgFinal` (`ReconfFinal`), and slot 3 exercises
 *   conflicting client operations (`Ops`) under `CfgFinal` (proposed and voted on
 *   by both continuing and newly joined voters).
 * - Non-crashed nodes catch up to `s - 1` (via `HandleLearn` or `InstallSnapshot`)
 *   before `QuorumPropose` opens slot `s`, while crashed nodes may lag arbitrarily
 *   across slots and catch up via `InstallSnapshot` upon `Restart`. `Decide`
 *   canonicalizes the first deciding voter per `(proposal, cfg)` while all other
 *   nodes learn via `HandleLearn` or `InstallSnapshot`, and retires decided
 *   `(slot, val)` proposals/votes while keeping conflicting unchosen proposals
 *   active. Together with precomputed minimal quorums, `OpSymmetry`, and explicit
 *   scenario bounds (`MaxProposals`, `MaxPerSlotProps`, `MaxVotes`, `MaxCompactions`,
 *   `MaxCrashes`), exhaustive BFS completes rapidly across `3 -> 3`, `3 -> 5`, and
 *   `5 -> 3` topologies.
 *
 * Complements `RelegaConsensus.tla`, which exhaustively checks message-level
 * Prepare/Promise/Accept/Accepted/Reject/Learn permutations.
 *)

EXTENDS Integers, Sequences, FiniteSets, TLC

CONSTANTS
    AllNodes,        \* Universe of node IDs, e.g. {1, 2, 3, 4} or {1, 2, 3, 4, 5}
    InitVoters,      \* Initial voting group, e.g. {1, 2, 3}
    TargetVoters,    \* Target voting group for ReconfigureJoint, e.g. {2, 3, 4}
    Proposers,       \* Proposers covering old, continuing, and joining nodes
    Ops,             \* Symmetry set of conflicting post-finalization commands, e.g. {op1, op2}
    NoVal,           \* Model value sentinel for empty accepted / lastOp
    MaxSlot,         \* Bounded slot horizon (3: ReconfJoint -> ReconfFinal -> Ops under CfgFinal)
    MaxBallot,       \* Bounded ballot counter horizon (2: competing ballots & ballot-bump recovery)
    MaxProposals,    \* Total proposal budget across the run (e.g. 4: 3 slots + competing ballot)
    MaxPerSlotProps, \* Per-slot proposal cap (e.g. 2: allows competing ballots in any slot)
    MaxVotes,        \* Active undecided-slot vote set bound
    MaxCompactions,  \* Compaction event budget
    MaxCrashes       \* Crash event budget

Compactors == {CHOOSE x \in (InitVoters \cap TargetVoters) : TRUE}

ASSUME InitVoters \subseteq AllNodes
ASSUME TargetVoters \subseteq AllNodes
ASSUME Proposers \subseteq AllNodes
ASSUME Cardinality(InitVoters) >= 1
ASSUME Cardinality(TargetVoters) >= 1
ASSUME MaxSlot >= 1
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

\* Dynamic voter configuration states.
CfgInit  == [kind |-> "Single", old |-> InitVoters, new |-> InitVoters]
CfgJoint == [kind |-> "Joint",  old |-> InitVoters, new |-> TargetVoters]
CfgFinal == [kind |-> "Single", old |-> TargetVoters, new |-> TargetVoters]
Configs  == {CfgInit, CfgJoint, CfgFinal}

\* Slot 1 initiates Joint Consensus, slot 2 finalizes, slot 3 competes on Ops under CfgFinal.
AllowedProposal(cfg) ==
    IF cfg = CfgInit THEN {"ReconfJoint"}
    ELSE IF cfg = CfgJoint THEN {"ReconfFinal"}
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

\* Deterministic partition state capturing active tickets, owner epoch, retained
\* receipts, last applied op, and active voter configuration.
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
    ELSE ApplyOne(ApplyOne(ApplyOne(st, seq[1]), seq[2]), seq[3])

VARIABLES
    diskBaseSlot,   \* [AllNodes -> 0..MaxSlot]
    diskBaseState,  \* [AllNodes -> MachineState]
    diskTail,       \* [AllNodes -> Seq(Commands)]
    diskPromised,   \* [AllNodes -> OptBallots]
    diskAccepted,   \* [AllNodes -> OptAccepts]
    proposals,      \* Active Phase-2a Accept proposals [slot, b, val]
    votes,          \* Active durable Phase-2b Accepted confirmations [from, slot, b, val]
    propCount,      \* Total proposals emitted so far (bounded by MaxProposals)
    compactCount,   \* Total local compactions performed so far (bounded by MaxCompactions)
    crashCount,     \* Total crashes injected so far (bounded by MaxCrashes)
    crashed,        \* SUBSET AllNodes
    chosen          \* [1..MaxSlot -> SUBSET Commands]

vars == <<
    diskBaseSlot, diskBaseState, diskTail,
    diskPromised, diskAccepted, proposals, votes,
    propCount, compactCount, crashCount, crashed, chosen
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
    /\ propCount \in 0..MaxProposals
    /\ compactCount \in 0..MaxCompactions
    /\ crashCount \in 0..MaxCrashes
    /\ crashed \subseteq AllNodes
    /\ \A s \in 1..MaxSlot : chosen[s] \subseteq Commands

Init ==
    /\ diskBaseSlot  = [v \in AllNodes |-> 0]
    /\ diskBaseState = [v \in AllNodes |-> InitMachine]
    /\ diskTail      = [v \in AllNodes |-> <<>>]
    /\ diskPromised  = [v \in AllNodes |-> NoBallot]
    /\ diskAccepted  = [v \in AllNodes |-> NoAccept]
    /\ proposals     = {}
    /\ votes         = {}
    /\ propCount     = 0
    /\ compactCount  = 0
    /\ crashCount    = 0
    /\ crashed       = {}
    /\ chosen        = [s \in 1..MaxSlot |-> {}]

(*
 * Phase 1 + 2a: Proposer `v` obtains a minimal quorum `Q` of durable promises under
 * `CurrentCfg(v)` (Single majority or Joint dual-majority), persists `diskPromised`
 * across `Q`, and selects either the highest-ballot durable `diskAccepted` in `Q` or
 * a fresh valid command. Higher ballot `c > 1` fires only as a ballot bump once a
 * `c - 1` proposal exists in slot `s`.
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
        /\ (chosen[s] = {} \/ \E alt \in AllowedProposal(cfg) : alt \notin chosen[s])
        /\ (c = 1 \/ \E p \in slotProps : p.b.c = c - 1)
        /\ ~(\E p \in slotProps : p.b = b)
        /\ \E Q \in quorumPool :
            /\ LET accs == { diskAccepted[q] : q \in { x \in Q : diskAccepted[x] /= NoAccept } } IN
                \/ (accs = {} /\ val \in AllowedProposal(cfg))
                \/ (\E best \in accs :
                        /\ val = best.v
                        /\ \A other \in accs : BallotLe(other.b, best.b))
            /\ diskPromised' = [n \in AllNodes |-> IF n \in Q THEN b ELSE diskPromised[n]]
            /\ proposals' = proposals \cup {[slot |-> s, b |-> b, val |-> val]}
            /\ propCount' = propCount + 1
            /\ UNCHANGED <<diskBaseSlot, diskBaseState, diskTail, diskAccepted, votes, compactCount, crashCount, crashed, chosen>>

(*
 * Phase 2b: Individual active voter `v` persists (diskPromised, diskAccepted) before emitting vote.
 * Allowing individual accepts models partial quorums, crashes mid-round, and higher-ballot recovery.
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
    /\ diskPromised' = [diskPromised EXCEPT ![v] = p.b]
    /\ diskAccepted' = [diskAccepted EXCEPT ![v] = [b |-> p.b, v |-> p.val]]
    /\ votes' = votes \cup {[from |-> v, slot |-> p.slot, b |-> p.b, val |-> p.val]}
    /\ UNCHANGED <<diskBaseSlot, diskBaseState, diskTail, proposals, propCount, compactCount, crashCount, crashed, chosen>>

(*
 * Decision: Once a quorum of durable votes exists for proposal `p` under `CurrentCfg(v)`,
 * voter `v` appends `p.val`, clears single-slot vote metadata, and records `chosen[p.slot]`.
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
        /\ diskPromised' = [diskPromised EXCEPT ![v] = NoBallot]
        /\ diskAccepted' = [diskAccepted EXCEPT ![v] = NoAccept]
        /\ chosen' = [chosen EXCEPT ![p.slot] = @ \cup {p.val}]
        /\ proposals' = ActiveProps(diskBaseSlot, nextTail, { q \in proposals : q.slot /= p.slot \/ q.val /= p.val })
        /\ votes' = ActiveVotes(diskBaseSlot, nextTail, { x \in votes : x.slot /= p.slot \/ x.val /= p.val })
        /\ UNCHANGED <<diskBaseSlot, diskBaseState, propCount, compactCount, crashCount, crashed>>

(*
 * Catch-up via Learn (including newly added node catching up to ReconfJoint!).
 *)
HandleLearn(v, val) ==
    /\ v \notin crashed
    /\ NextSlot(v) <= MaxSlot
    /\ val \in chosen[NextSlot(v)]
    /\ LET nextTail == [diskTail EXCEPT ![v] = Append(@, val)] IN
        /\ diskTail' = nextTail
        /\ diskPromised' = [diskPromised EXCEPT ![v] = NoBallot]
        /\ diskAccepted' = [diskAccepted EXCEPT ![v] = NoAccept]
        /\ proposals' = ActiveProps(diskBaseSlot, nextTail, proposals)
        /\ votes' = ActiveVotes(diskBaseSlot, nextTail, votes)
        /\ UNCHANGED <<diskBaseSlot, diskBaseState, propCount, compactCount, crashCount, crashed, chosen>>

(*
 * Local atomic consensus-log compaction (`AC-S8.5`):
 * Folds committed tail into `diskBaseState[v]`, preserving exact epochs, active tickets,
 * receipts, voter config, AND active `diskPromised`/`diskAccepted` for `NextSlot(v)`.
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
    /\ UNCHANGED <<diskPromised, diskAccepted, proposals, votes, propCount, crashCount, crashed, chosen>>

(*
 * Authenticated snapshot catch-up (`InstallSnapshot`):
 * Lagging or newly joining node `dst` installs a compacted snapshot ONLY from a member `src`
 * of both `CurrentCfg(dst)` and `diskBaseState[src].cfg`, strictly advancing `LastSlot(dst)`
 * and clearing obsolete per-slot vote state for the earlier slot.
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
       IN
        /\ diskBaseSlot'  = nextBase
        /\ diskBaseState' = [diskBaseState EXCEPT ![dst] = diskBaseState[src]]
        /\ diskTail'      = nextTail
        /\ diskPromised'  = [diskPromised  EXCEPT ![dst] = NoBallot]
        /\ diskAccepted'  = [diskAccepted  EXCEPT ![dst] = NoAccept]
        /\ proposals'     = ActiveProps(nextBase, nextTail, proposals)
        /\ votes'         = ActiveVotes(nextBase, nextTail, votes)
        /\ UNCHANGED <<propCount, compactCount, crashCount, crashed, chosen>>

Crash(v) ==
    /\ crashCount < MaxCrashes
    /\ Cardinality(crashed) < 1
    /\ v \notin crashed
    /\ CanVote(v)
    /\ LastSlot(v) < MaxSlot
    /\ (diskPromised[v] /= NoBallot \/ LastSlot(v) > 0)
    /\ crashed' = crashed \cup {v}
    /\ crashCount' = crashCount + 1
    /\ UNCHANGED <<
        diskBaseSlot, diskBaseState, diskTail, diskPromised, diskAccepted,
        proposals, votes, propCount, compactCount, chosen
       >>

Restart(v) ==
    /\ v \in crashed
    /\ crashed' = crashed \ {v}
    /\ UNCHANGED <<
        diskBaseSlot, diskBaseState, diskTail, diskPromised, diskAccepted,
        proposals, votes, propCount, compactCount, crashCount, chosen
       >>

Next ==
    \/ \E v \in Proposers, c \in 1..MaxBallot, val \in Commands : QuorumPropose(v, c, val)
    \/ \E v \in AllNodes, p \in proposals : HandleAccept(v, p)
    \/ \E v \in AllNodes, p \in proposals : Decide(v, p)
    \/ \E v \in AllNodes, val \in Commands : HandleLearn(v, val)
    \/ \E v \in AllNodes : Compact(v)
    \/ \E src, dst \in AllNodes : InstallSnapshot(src, dst)
    \/ \E v \in AllNodes : Crash(v) \/ Restart(v)

Spec == Init /\ [][Next]_vars

(* =========================== SAFETY INVARIANTS =========================== *)

\* 1. At most one value can ever be chosen per slot, even across Joint Consensus reconfig!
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

\* 3. State equivalence across compaction & InstallSnapshot (`AC-S8.5`):
\*    Reconstructed state (base snapshot + tail) equals exact replay of chosen[1..LastSlot(v)].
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

\* 6. Persist-before-reply survives crashes and local log compaction!
PersistBeforeReply ==
    \A x \in votes :
        x.slot = NextSlot(x.from) =>
            (diskPromised[x.from] /= NoBallot /\ BallotLe(x.b, diskPromised[x.from]))

=============================================================================
