//! Pipelined Multi-Paxos voter, proposer, learner, and quorum `ReadIndex` engine.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;
use core::mem;

use crate::codec::{MAX_LEARN_RANGE_ENTRIES, is_worker_ping, is_worker_pong};
use crate::{
    Action, Ballot, Command, Durable, Event, Machine, Message, NodeId, Outcome, PartitionSnapshot,
    ProposalId, ReadId, Rejection, ReplicaConfig, TimerId, VoterConfig, WalDelta, Worker, WriteId,
};

mod probes;

const MAX_ACCEPT_AHEAD: u64 = 256;

enum RoundPhase {
    PreVoting {
        last_slot: u64,
        granted: BTreeSet<NodeId>,
    },
    Preparing {
        highest_by_slot: BTreeMap<u64, (Ballot, ProposalId, Command)>,
    },
    Voting {
        proposal_id: ProposalId,
        command: Command,
    },
}

struct SlotRound {
    slot: u64,
    original_id: ProposalId,
    original: Command,
    local_client: bool,
    ballot: Ballot,
    phase: RoundPhase,
    replies: BTreeSet<NodeId>,
    timer: TimerId,
    rejected_by: Option<Ballot>,
    /// Monotonic local sequence counter when this round was initiated (used to fence `cold_reads`).
    started_seq: u64,
    /// Monotonic local clock tick when `Accept` was transmitted (anchors opt-in `LeaderLease`).
    sent_tick: u64,
}

impl SlotRound {
    fn request(&self) -> Message {
        let ballot = self.ballot;
        match &self.phase {
            RoundPhase::PreVoting { last_slot, .. } => Message::PrePrepare {
                slot: self.slot,
                ballot,
                last_slot: *last_slot,
            },
            RoundPhase::Preparing { .. } => Message::Prepare {
                slot: self.slot,
                ballot,
            },
            RoundPhase::Voting {
                proposal_id,
                command,
            } => Message::Accept {
                slot: self.slot,
                ballot,
                proposal_id: *proposal_id,
                command: command.clone(),
            },
        }
    }

    fn promise(
        &mut self,
        from: NodeId,
        accepted: Vec<(u64, Ballot, ProposalId, Command)>,
        config: &VoterConfig,
    ) -> Option<BTreeMap<u64, (Ballot, ProposalId, Command)>> {
        let RoundPhase::Preparing { highest_by_slot } = &mut self.phase else {
            return None;
        };
        if !self.replies.insert(from) {
            return None;
        }
        for (slot, ballot, prop_id, cmd) in accepted {
            if slot < self.slot {
                continue;
            }
            if highest_by_slot
                .get(&slot)
                .is_none_or(|(prior, _, _)| ballot > *prior)
            {
                highest_by_slot.insert(slot, (ballot, prop_id, cmd));
            }
        }
        if !config.is_quorum(&self.replies) {
            return None;
        }
        let adopted = mem::take(highest_by_slot);
        Some(adopted)
    }
}

struct PendingRead {
    ballot: Ballot,
    at_slot: u64,
    acks: BTreeSet<NodeId>,
    sent_tick: u64,
}

struct ColdRead {
    read_id: ReadId,
    /// Local sequence watermark at read arrival; only a leadership round initiated strictly
    /// after `min_round_seq` may complete this cold read on commit.
    min_round_seq: u64,
}

/// No dependent action escapes until the write has completed.
enum AfterWrite {
    Start { slot: u64 },
    Reply(NodeId, Message),
    Chosen { learned_from: Option<NodeId> },
    Compacted,
    SnapshotInstalled { from: NodeId },
}

struct PendingWrite {
    id: WriteId,
    delta: WalDelta,
    after: AfterWrite,
}

/// Protocol state of one process for one partition with pipelined Multi-Paxos steady-state
/// leadership (1-RTT commits across a sliding window), clock-free quorum `ReadIndex`,
/// unique [`ProposalId`] tracking, non-blocking liveness probes,
/// dynamic Joint Consensus membership, incremental WAL persistence, and safe compaction.
///
/// A driver serializes calls to [`Self::step`]. While a write is in flight,
/// network events wait in FIFO order. Drivers should bound pending traffic.
pub struct Replica {
    worker: Worker,
    config: ReplicaConfig,
    disk: Durable,
    machine: Machine,
    pending: Option<PendingWrite>,
    waiting: VecDeque<Event>,
    /// Active consensus rounds keyed by log slot (size 1 during Phase 1 or reconfig;
    /// up to `config.pipeline_window` during steady-state Multi-Paxos).
    rounds: BTreeMap<u64, SlotRound>,
    /// Chosen slots awaiting contiguous `Commit` persistence (`slot == last_slot + 1`).
    decided_buffer: BTreeMap<u64, (ProposalId, Command, Option<NodeId>)>,
    /// Proposals whose `Accept` was already transmitted for a specific `slot`, parked when
    /// an earlier pipelined slot triggers Phase-1 recovery. Only promoted to `displaced_local`
    /// once `slot` itself commits with a *different* `ProposalId` (making double-commit across
    /// two slots mathematically impossible).
    pending_at_slot: BTreeMap<u64, (ProposalId, Command)>,
    /// Proposals proven displaced at their original slot, re-submitted automatically.
    displaced_local: VecDeque<(ProposalId, Command)>,
    /// Pending quorum `ReadIndex` heartbeats awaiting acks.
    pending_reads: BTreeMap<ReadId, PendingRead>,
    /// In-flight zero-WAL steady-leader lease keepalive heartbeat (`ReadId.seq == 0`),
    /// kept strictly separate from client `pending_reads` / `cold_reads`.
    lease_keepalive: Option<PendingRead>,
    /// Reads queued before a `steady_ballot` exists (released only by a fresh leadership round
    /// initiated strictly after the read arrived).
    cold_reads: Vec<ColdRead>,
    /// Confirmed reads waiting for local state machine to apply `at_slot`.
    ready_reads: Vec<(ReadId, u64)>,
    probes: probes::Checks,
    sequence: u64,
    proposal_seq: u64,
    halted: bool,
    /// Monotonic local clock tick fed by [`Event::Tick`] (zero until first tick).
    now_tick: u64,
    /// Last local clock tick when the steady leader broadcast an active lease heartbeat.
    last_lease_heartbeat_tick: u64,
    /// Leader lease expiration tick anchored strictly to request `sent_tick`.
    lease_until_tick: u64,
    /// Highest slot anchored under the active leader lease.
    lease_commit_slot: u64,
    /// Follower-side election holdoff expiration tick preventing competing `Prepare` promises
    /// while a steady leader's opt-in lease may still be active.
    follower_lease_until: u64,
    /// Leader node ID protected by `follower_lease_until`.
    follower_lease_leader: Option<NodeId>,
    /// Volatile Multi-Paxos steady-state ballot established by a Phase 1 `Promise` quorum
    /// in the current voter configuration (reset on restart, conflict, Learn, or reconfig).
    steady_ballot: Option<Ballot>,
    /// Highest slot at which this incarnation already transmitted `Accept` under `steady_ballot`.
    last_steady_slot: u64,
    /// Last known leader hint from peer `Accept`/`Learn` traffic (advisory for forwarding).
    known_leader_hint: Option<NodeId>,
}

impl Replica {
    /// Replay the durable snapshot plus suffix silently using default [`ReplicaConfig`].
    #[must_use]
    pub fn open(worker: Worker, disk: Durable) -> Self {
        Self::open_with_config(worker, disk, ReplicaConfig::default())
    }

    /// Replay the durable snapshot plus suffix silently with explicit [`ReplicaConfig`].
    #[must_use]
    pub fn open_with_config(worker: Worker, disk: Durable, mut config: ReplicaConfig) -> Self {
        assert_eq!(worker.node, disk.node, "wrong voter's disk");
        config.pipeline_window = config.pipeline_window.max(1);
        let mut machine = disk.base_machine();
        for command in disk.log() {
            machine.apply(command);
        }
        Self {
            worker,
            config,
            disk,
            machine,
            pending: None,
            waiting: VecDeque::new(),
            rounds: BTreeMap::new(),
            decided_buffer: BTreeMap::new(),
            pending_at_slot: BTreeMap::new(),
            displaced_local: VecDeque::new(),
            pending_reads: BTreeMap::new(),
            lease_keepalive: None,
            cold_reads: Vec::new(),
            ready_reads: Vec::new(),
            probes: probes::Checks::default(),
            sequence: 0,
            proposal_seq: 0,
            halted: false,
            now_tick: 0,
            last_lease_heartbeat_tick: 0,
            lease_until_tick: 0,
            lease_commit_slot: 0,
            follower_lease_until: 0,
            follower_lease_leader: None,
            steady_ballot: None,
            last_steady_slot: 0,
            known_leader_hint: None,
        }
    }

    /// Whether this local replica currently holds steady-state Multi-Paxos leadership.
    #[must_use]
    pub fn is_steady_leader(&self) -> bool {
        self.steady_ballot
            .is_some_and(|b| b.node == self.worker.node && self.disk.promised == Some(b))
    }

    /// Current volatile steady-state leader ballot, if any.
    #[must_use]
    pub const fn steady_ballot(&self) -> Option<Ballot> {
        self.steady_ballot
    }

    /// Highest slot at which this incarnation transmitted `Accept` under `steady_ballot`.
    #[must_use]
    pub const fn last_steady_slot(&self) -> u64 {
        self.last_steady_slot
    }

    /// Number of barrier `cold_reads` queued awaiting a fresh leadership round.
    #[must_use]
    pub fn cold_reads_len(&self) -> usize {
        self.cold_reads.len()
    }

    /// Sorted slot numbers currently buffered out-of-order in `decided_buffer`.
    #[must_use]
    pub fn decided_buffer_slots(&self) -> Vec<u64> {
        self.decided_buffer.keys().copied().collect()
    }

    /// Compact summary `(slot, ballot, phase_tag)` of all active in-flight consensus rounds
    /// (`0 = PreVoting`, `1 = Preparing`, `2 = Voting`).
    #[must_use]
    pub fn active_rounds_summary(&self) -> Vec<(u64, Ballot, u8)> {
        self.rounds
            .iter()
            .map(|(&slot, r)| {
                let tag = match r.phase {
                    RoundPhase::PreVoting { .. } => 0,
                    RoundPhase::Preparing { .. } => 1,
                    RoundPhase::Voting { .. } => 2,
                };
                (slot, r.ballot, tag)
            })
            .collect()
    }

    /// Allocate the next unique local [`ProposalId`] for use with [`Event::ProposeWithId`].
    pub fn allocate_proposal_id(&mut self) -> ProposalId {
        self.next_proposal_id()
    }

    /// True if `proposal_id` is currently tracked inside an active round, displaced queue, or
    /// pending recovery probe on this replica.
    #[must_use]
    pub fn has_proposal(&self, proposal_id: ProposalId) -> bool {
        self.rounds
            .values()
            .any(|r| r.local_client && r.original_id == proposal_id)
            || self
                .pending_at_slot
                .values()
                .any(|(pid, _)| *pid == proposal_id)
            || self
                .displaced_local
                .iter()
                .any(|(pid, _)| *pid == proposal_id)
            || self.probes.has_proposal(proposal_id)
            || self.waiting.iter().any(|ev| {
                matches!(
                    ev,
                    Event::ProposeWithId {
                        proposal_id: pid,
                        ..
                    } if *pid == proposal_id
                )
            })
    }

    /// True if this replica can accept another pipelined proposal right now without returning `Retry`.
    #[must_use]
    pub fn can_accept_pipeline(&self, is_reconfig: bool) -> bool {
        self.can_accept_proposal(is_reconfig)
    }

    /// Active tuning configuration for this replica.
    #[must_use]
    pub const fn replica_config(&self) -> ReplicaConfig {
        self.config
    }

    /// Volatile Multi-Paxos steady-state leader ballot, if this voter currently holds
    /// a ballot established by a Phase-1 quorum for 1-RTT pipelined commits.
    #[must_use]
    pub const fn steady_leader(&self) -> Option<Ballot> {
        self.steady_ballot
    }

    /// Advisory hint of the most recently observed steady-state leader node ID.
    #[must_use]
    pub const fn leader_hint(&self) -> Option<NodeId> {
        if let Some(b) = self.steady_ballot {
            return Some(b.node);
        }
        self.known_leader_hint
    }

    /// The current process incarnation.
    #[must_use]
    pub const fn worker(&self) -> Worker {
        self.worker
    }

    /// Local applied state. It may lag the quorum until a `ReadIndex` or barrier succeeds.
    #[must_use]
    pub const fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Active dynamic voter configuration as of the latest applied slot.
    #[must_use]
    pub const fn config(&self) -> &VoterConfig {
        self.machine.config()
    }

    /// Active monotonic shard configuration version.
    #[must_use]
    pub const fn config_version(&self) -> u64 {
        self.machine.config_version()
    }

    /// Highest slot folded into the compacted durable snapshot (zero before compaction).
    #[must_use]
    pub const fn base_slot(&self) -> u64 {
        self.disk.base_slot
    }

    /// Confirmed local suffix after [`Self::base_slot`]. Unacknowledged writes are invisible.
    #[must_use]
    pub fn log(&self) -> &[Command] {
        self.disk.log()
    }

    /// Highest committed slot durable on this replica (`base_slot + log.len()`).
    #[must_use]
    pub fn last_slot(&self) -> u64 {
        self.disk.last_slot()
    }

    /// Number of buffered events waiting behind an in-flight WAL write.
    #[must_use]
    pub fn waiting_len(&self) -> usize {
        self.waiting.len()
    }

    /// True if a durable WAL write is currently in flight.
    #[must_use]
    pub const fn has_pending_write(&self) -> bool {
        self.pending.is_some()
    }

    /// True if this replica has halted after a storage failure.
    #[must_use]
    pub const fn is_halted(&self) -> bool {
        self.halted
    }

    /// Number of active consensus rounds currently in flight in the pipeline window.
    #[must_use]
    pub fn in_flight_rounds(&self) -> usize {
        self.rounds.len()
    }

    /// Number of pending outbound liveness ping timers.
    #[must_use]
    pub fn pending_probe_pings(&self) -> usize {
        self.probes.pending_pings_len()
    }

    /// Number of active recovery probe attempts.
    #[must_use]
    pub fn pending_probe_candidates(&self) -> usize {
        self.probes.pending_candidates_len()
    }

    /// True if the proposal pipeline cannot accept an additional command right now.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        !self.can_accept_proposal(false)
    }

    fn slot(&self) -> u64 {
        self.last_slot().saturating_add(1)
    }

    fn next_proposal_id(&mut self) -> ProposalId {
        self.proposal_seq = self.proposal_seq.saturating_add(1);
        ProposalId::new(self.worker, self.proposal_seq)
    }

    fn has_reconfig_in_flight(&self) -> bool {
        self.rounds.values().any(|r| {
            r.original.is_reconfiguration()
                || matches!(
                    &r.phase,
                    RoundPhase::Voting { command, .. } if command.is_reconfiguration()
                )
        })
    }

    fn has_preparing_round(&self) -> bool {
        self.rounds.values().any(|r| {
            matches!(
                r.phase,
                RoundPhase::PreVoting { .. } | RoundPhase::Preparing { .. }
            )
        })
    }

    /// Active non-voting learner node IDs registered on this shard.
    #[must_use]
    pub fn learners(&self) -> &BTreeSet<NodeId> {
        self.machine.learners()
    }

    /// True if `node` is currently registered as a non-voting learner on this shard.
    #[must_use]
    pub fn is_learner(&self, node: NodeId) -> bool {
        self.machine.learners().contains(&node)
    }

    fn can_accept_proposal(&self, is_reconfig: bool) -> bool {
        if self.halted || !self.can_vote() || self.has_reconfig_in_flight() {
            return false;
        }
        if is_reconfig {
            return self.rounds.is_empty() && self.decided_buffer.is_empty();
        }
        if self.has_preparing_round() {
            return false;
        }
        if let Some(ballot) = self.steady_ballot
            && ballot.node == self.worker.node
            && self.disk.promised == Some(ballot)
        {
            return self.rounds.len() < self.config.pipeline_window;
        }
        self.rounds.is_empty()
    }

    fn is_missing_next_slot(&self) -> bool {
        let next = self.slot();
        if self.decided_buffer.contains_key(&next) {
            return false;
        }
        if let Some(pending) = &self.pending {
            match &pending.delta {
                WalDelta::Commit { slot, .. } | WalDelta::Vote { slot, .. } if *slot == next => {
                    return false;
                }
                _ => {}
            }
        }
        !self.disk.accepted_window.contains_key(&next)
    }

    fn needs_learn_for_next_slot(&self) -> bool {
        let next = self.slot();
        if self.decided_buffer.contains_key(&next) {
            return false;
        }
        if let Some(pending) = &self.pending
            && matches!(pending.delta, WalDelta::Commit { slot, .. } if slot == next)
        {
            return false;
        }
        true
    }

    fn next_pipeline_slot(&self) -> u64 {
        let floor = self.slot().max(self.last_steady_slot.saturating_add(1));
        let max_round = self
            .rounds
            .keys()
            .next_back()
            .copied()
            .map_or(0, |s| s.saturating_add(1));
        floor.max(max_round)
    }

    /// Advance the protocol without blocking. Delayed or duplicate completions
    /// for other operations are ignored, including callbacks from previous boots.
    pub fn step(&mut self, event: Event) -> Vec<Action> {
        let mut out = Vec::new();
        if self.halted {
            return out;
        }
        match event {
            Event::StorageFailed(id) | Event::Persisted(id) => {
                if self.pending.as_ref().is_none_or(|p| p.id != id) {
                    return out;
                }
                if matches!(event, Event::StorageFailed(_)) {
                    self.halted = true;
                    self.waiting.clear();
                    self.pending = None;
                    self.rounds.clear();
                    self.decided_buffer.clear();
                    self.pending_at_slot.clear();
                    self.displaced_local.clear();
                    self.pending_reads.clear();
                    self.lease_keepalive = None;
                    self.cold_reads.clear();
                    self.ready_reads.clear();
                    self.probes.clear();
                    self.steady_ballot = None;
                    self.lease_until_tick = 0;
                    self.follower_lease_until = 0;
                    self.follower_lease_leader = None;
                    out.push(Action::Halted);
                    return out;
                }
                let pending = self.pending.take().expect("checked write");
                self.disk.apply_delta(pending.delta);
                match pending.after {
                    AfterWrite::Start { slot } => self.transmit_slot(slot, &mut out),
                    AfterWrite::Reply(to, message) => out.push(Action::Send { to, message }),
                    AfterWrite::Chosen { learned_from } => self.apply(learned_from, &mut out),
                    AfterWrite::Compacted => {}
                    AfterWrite::SnapshotInstalled { from } => {
                        self.finish_install_snapshot(from, &mut out);
                    }
                }
                self.try_flush_commits(&mut out);
            }
            Event::Tick(now) => {
                self.on_tick(now, &mut out);
                return out;
            }
            Event::Propose(command) => {
                if !self.enqueue_proposal(None, command, &mut out) {
                    return out;
                }
            }
            Event::ProposeWithId {
                proposal_id,
                command,
            } => {
                if !self.enqueue_proposal(Some(proposal_id), command, &mut out) {
                    return out;
                }
            }
            other => {
                if self.waiting.len() < self.config.max_waiting_events.max(1) {
                    self.waiting.push_back(other);
                }
            }
        }
        while self.pending.is_none()
            && let Some(next) = self.waiting.pop_front()
        {
            self.handle(next, &mut out);
            if self.pending.is_none() {
                self.try_flush_commits(&mut out);
            }
        }
        self.flush_ready_reads(&mut out);
        out
    }

    /// Whether this local replica currently holds voting rights in the active configuration.
    #[must_use]
    pub fn can_vote(&self) -> bool {
        self.machine.config().is_member(self.worker.node)
    }

    fn enqueue_proposal(
        &mut self,
        proposal_id: Option<ProposalId>,
        command: Command,
        out: &mut Vec<Action>,
    ) -> bool {
        if let Some(pid) = proposal_id
            && (pid == ProposalId::ZERO || pid.worker != self.worker)
        {
            out.push(Action::Applied {
                slot: self.last_slot(),
                proposal_id: pid,
                command,
                outcome: Outcome::Rejected(Rejection::InvalidCommand),
                local: true,
            });
            return false;
        }
        if !command.is_valid_proposal() {
            out.push(Action::Applied {
                slot: self.last_slot(),
                proposal_id: proposal_id.unwrap_or(ProposalId::ZERO),
                command,
                outcome: Outcome::Rejected(Rejection::InvalidCommand),
                local: true,
            });
            return false;
        }
        if !self.can_vote()
            || self.waiting.len() >= self.config.max_waiting_events.max(1)
            || (!matches!(command, Command::Recover { .. })
                && !self.can_accept_proposal(command.is_reconfiguration()))
        {
            out.push(Action::Retry(command));
            return false;
        }
        if let Some(pid) = proposal_id {
            self.proposal_seq = self.proposal_seq.max(pid.seq);
        }
        let queued = match proposal_id {
            Some(proposal_id) => Event::ProposeWithId {
                proposal_id,
                command,
            },
            None => Event::Propose(command),
        };
        self.waiting.push_back(queued);
        true
    }

    fn handle(&mut self, event: Event, out: &mut Vec<Action>) {
        match event {
            Event::Propose(command) => {
                let prop_id = self.next_proposal_id();
                self.handle_propose_with_id(prop_id, command, out);
            }
            Event::ProposeWithId {
                proposal_id,
                command,
            } => {
                self.handle_propose_with_id(proposal_id, command, out);
            }
            Event::ReadIndex(read_id) => self.handle_read_index(read_id, out),
            Event::Timeout(id) => {
                self.probe_timeout(id, out);
                self.timeout(id, out);
            }
            Event::Received { from, message } => {
                let allowed = self.machine.config().is_member(from)
                    || is_worker_pong(&message)
                    || is_worker_ping(&message)
                    || matches!(message, Message::Sync { .. });
                if allowed {
                    self.receive(from, message, out);
                }
            }
            Event::Sync => {
                self.broadcast(&Message::Sync { slot: self.slot() }, false, out);
                // Re-broadcast any pending ReadIndex heartbeats in case a packet was dropped.
                if let Some(ballot) = self.steady_ballot
                    && !self.pending_reads.is_empty()
                {
                    let heartbeats: Vec<(ReadId, u64)> = self
                        .pending_reads
                        .iter()
                        .filter(|(_, pr)| pr.ballot == ballot)
                        .map(|(&rid, pr)| (rid, pr.at_slot))
                        .collect();
                    for (read_id, commit_slot) in heartbeats {
                        self.broadcast(
                            &Message::ReadHeartbeat {
                                ballot,
                                read_id,
                                commit_slot,
                            },
                            false,
                            out,
                        );
                    }
                }
                self.pump_cold_reads(out);
            }
            Event::Compact(up_to_slot) => self.compact(up_to_slot, out),
            Event::TransferLeadership(target) => {
                if self.steady_ballot.is_some()
                    && target != self.worker.node
                    && self.machine.config().is_member(target)
                {
                    self.clear_steady_leadership();
                    self.known_leader_hint = Some(target);
                    out.push(Action::Send {
                        to: target,
                        message: Message::TransferLeadership {
                            from: self.worker.node,
                            target,
                        },
                    });
                    out.push(Action::LeadershipTransferred { target });
                }
            }
            Event::Tick(_) | Event::Persisted(_) | Event::StorageFailed(_) => {}
        }
    }

    fn handle_propose_with_id(
        &mut self,
        prop_id: ProposalId,
        command: Command,
        out: &mut Vec<Action>,
    ) {
        if prop_id == ProposalId::ZERO || prop_id.worker != self.worker {
            out.push(Action::Applied {
                slot: self.last_slot(),
                proposal_id: prop_id,
                command,
                outcome: Outcome::Rejected(Rejection::InvalidCommand),
                local: true,
            });
            return;
        }
        self.proposal_seq = self.proposal_seq.max(prop_id.seq);
        if !command.is_valid_proposal() {
            out.push(Action::Applied {
                slot: self.last_slot(),
                proposal_id: prop_id,
                command,
                outcome: Outcome::Rejected(Rejection::InvalidCommand),
                local: true,
            });
            return;
        }
        if !self.can_vote() {
            out.push(Action::Retry(command));
            return;
        }
        if let Command::Recover { owner, .. } = command {
            self.check_owner(prop_id, command, owner.worker, out);
            return;
        }
        if !self.can_accept_proposal(command.is_reconfiguration()) {
            out.push(Action::Retry(command));
            return;
        }
        self.submit_verified_proposal(prop_id, command, true, 0, out);
    }

    fn handle_read_index(&mut self, read_id: ReadId, out: &mut Vec<Action>) {
        if !self.can_vote() {
            return;
        }
        if self
            .pending_reads
            .len()
            .saturating_add(self.cold_reads.len())
            >= self.config.max_pending_reads.max(1)
        {
            return;
        }
        if let Some(ballot) = self.steady_ballot
            && ballot.node == self.worker.node
            && self.disk.promised == Some(ballot)
        {
            // Linearizability invariant (proven in RelegaConsensus.tla): any slot already
            // broadcast under `steady_ballot` (`<= last_steady_slot`) could already have
            // formed a quorum on followers before our local log applies it. Pinning
            // `at_slot = max(last_slot, last_steady_slot)` guarantees `ReadReady` never
            // returns a stale slot behind a pipelined in-flight commit.
            let at_slot = self.last_slot().max(self.last_steady_slot);
            if self.config.effective_follower_holdoff_ticks().is_some()
                && self.now_tick > 0
                && self.now_tick < self.lease_until_tick
                && self.last_slot() >= at_slot
                && at_slot >= self.lease_commit_slot
            {
                self.ready_reads.push((read_id, at_slot));
                self.flush_ready_reads(out);
                return;
            }
            let mut acks = BTreeSet::new();
            acks.insert(self.worker.node);
            if self.machine.config().is_quorum(&acks) {
                self.refresh_lease(self.now_tick, at_slot);
                self.ready_reads.push((read_id, at_slot));
                self.flush_ready_reads(out);
                return;
            }
            self.pending_reads.insert(
                read_id,
                PendingRead {
                    ballot,
                    at_slot,
                    acks,
                    sent_tick: self.now_tick,
                },
            );
            self.broadcast(
                &Message::ReadHeartbeat {
                    ballot,
                    read_id,
                    commit_slot: at_slot,
                },
                false,
                out,
            );
            return;
        }
        // Cold voter without steady_ballot yet: record the current local sequence watermark
        // so ONLY a fresh leadership round initiated strictly after this read can release it.
        let min_round_seq = self.sequence;
        self.cold_reads.push(ColdRead {
            read_id,
            min_round_seq,
        });
        if self.rounds.is_empty() && self.decided_buffer.is_empty() {
            let prop_id = self.next_proposal_id();
            self.submit_verified_proposal(prop_id, Command::Barrier, false, 0, out);
        }
    }

    fn on_tick(&mut self, now: u64, out: &mut Vec<Action>) {
        if now < self.now_tick {
            // Non-monotonic clock jump: immediately revoke leader lease safety claim.
            self.lease_until_tick = 0;
            return;
        }
        if now == self.now_tick {
            return;
        }
        let delta = now - self.now_tick;
        let had_prior_tick = self.now_tick > 0;
        self.now_tick = now;
        // Guard against VM/GC pauses or sudden clock jumps invalidating leader lease bounds.
        // Conservative on the leader (immediately revoke own lease), NEVER shorten a
        // follower's `follower_lease_until` holdoff prematurely.
        if had_prior_tick
            && let Some(lease) = self.config.leader_lease_ticks
            && lease > 0
            && delta >= lease
        {
            self.lease_until_tick = 0;
        }
        if self.follower_lease_until > 0 && self.now_tick >= self.follower_lease_until {
            self.follower_lease_until = 0;
            self.follower_lease_leader = None;
        }
        // Steady-leader zero-WAL lease keepalive: refresh follower holdoff and leader lease
        // every `lease / 2` ticks while idle so returning partitioned followers cannot win
        // PreVote against a live leader.
        if !self.halted
            && self.can_vote()
            && let Some(lease) = self.config.leader_lease_ticks
            && lease > 0
            && let Some(ballot) = self.steady_ballot
            && ballot.node == self.worker.node
            && self.disk.promised == Some(ballot)
            && self.now_tick.saturating_sub(self.last_lease_heartbeat_tick) >= (lease / 2).max(1)
        {
            self.last_lease_heartbeat_tick = self.now_tick;
            let keepalive_id = ReadId::new(self.worker, 0);
            let commit_slot = self.last_slot();
            let mut acks = BTreeSet::new();
            acks.insert(self.worker.node);
            if self.machine.config().is_quorum(&acks) {
                self.refresh_lease(self.now_tick, commit_slot);
            } else {
                self.lease_keepalive = Some(PendingRead {
                    ballot,
                    at_slot: commit_slot,
                    acks,
                    sent_tick: self.now_tick,
                });
                self.broadcast(
                    &Message::ReadHeartbeat {
                        ballot,
                        read_id: keepalive_id,
                        commit_slot,
                    },
                    false,
                    out,
                );
            }
        }
    }

    fn refresh_lease(&mut self, sent_tick: u64, commit_slot: u64) {
        if self.now_tick == 0 || sent_tick == 0 {
            return;
        }
        if let Some(lease) = self.config.leader_lease_ticks
            && lease > 0
        {
            self.last_lease_heartbeat_tick = self.last_lease_heartbeat_tick.max(sent_tick);
            // Anchor strictly to request `sent_tick` (NOT ACK receipt time) so delayed ACKs
            // can never extend leadership past follower election-holdoff windows.
            let candidate_until = sent_tick.saturating_add(lease);
            if candidate_until > self.now_tick {
                self.lease_until_tick = self.lease_until_tick.max(candidate_until);
                self.lease_commit_slot = self.lease_commit_slot.max(commit_slot);
            }
        }
    }

    fn follower_holdoff_blocks(&self, candidate: NodeId) -> bool {
        self.config.effective_follower_holdoff_ticks().is_some()
            && self.now_tick > 0
            && ((self.now_tick < self.follower_lease_until
                && self
                    .follower_lease_leader
                    .is_some_and(|leader| leader != candidate))
                || (candidate != self.worker.node
                    && self.is_steady_leader()
                    && self.now_tick < self.lease_until_tick))
    }

    fn note_follower_leader_activity(&mut self, from: NodeId, ballot: Ballot) {
        if from != self.worker.node
            && self.can_vote()
            && self.now_tick > 0
            && self.machine.config().is_member(from)
            && ballot.node == from
            && let Some(holdoff) = self.config.effective_follower_holdoff_ticks()
        {
            self.follower_lease_until = self.now_tick.saturating_add(holdoff);
            self.follower_lease_leader = Some(from);
        }
    }

    fn clear_steady_leadership(&mut self) {
        self.steady_ballot = None;
        self.lease_until_tick = 0;
        self.lease_keepalive = None;
        if !self.pending_reads.is_empty() {
            let min_round_seq = self.sequence;
            let displaced = mem::take(&mut self.pending_reads);
            for read_id in displaced.into_keys() {
                if self.cold_reads.len() < self.config.max_pending_reads.max(1) {
                    self.cold_reads.push(ColdRead {
                        read_id,
                        min_round_seq,
                    });
                }
            }
        }
    }

    fn pump_cold_reads(&mut self, out: &mut Vec<Action>) {
        if self.cold_reads.is_empty() || !self.can_vote() || self.pending.is_some() {
            return;
        }
        if let Some(ballot) = self.steady_ballot
            && ballot.node == self.worker.node
            && self.disk.promised == Some(ballot)
        {
            let pending = mem::take(&mut self.cold_reads);
            for cold in pending {
                self.handle_read_index(cold.read_id, out);
            }
            return;
        }
        if self.rounds.is_empty() && self.decided_buffer.is_empty() {
            let prop_id = self.next_proposal_id();
            self.submit_verified_proposal(prop_id, Command::Barrier, false, 0, out);
        }
    }

    fn flush_ready_reads(&mut self, out: &mut Vec<Action>) {
        if self.ready_reads.is_empty() {
            return;
        }
        let applied = self.last_slot();
        let mut remaining = Vec::new();
        for (read_id, at_slot) in self.ready_reads.drain(..) {
            if applied >= at_slot {
                out.push(Action::ReadReady { read_id, at_slot });
            } else {
                remaining.push((read_id, at_slot));
            }
        }
        self.ready_reads = remaining;
    }

    fn persist(&mut self, delta: WalDelta, after: AfterWrite, out: &mut Vec<Action>) {
        debug_assert!(self.pending.is_none());
        self.sequence = self.sequence.saturating_add(1);
        let id = WriteId(self.worker, self.sequence);
        self.pending = Some(PendingWrite {
            id,
            delta: delta.clone(),
            after,
        });
        out.push(Action::Persist { id, delta });
    }

    fn broadcast(&self, message: &Message, loopback: bool, out: &mut Vec<Action>) {
        for to in self.machine.config().all_voters() {
            if loopback || to != self.worker.node {
                out.push(Action::Send {
                    to,
                    message: message.clone(),
                });
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "unified steady-state fast path, PreVote Phase 0, and Phase 1 Prepare starter"
    )]
    pub(super) fn submit_verified_proposal(
        &mut self,
        proposal_id: ProposalId,
        original: Command,
        local_client: bool,
        floor: u64,
        out: &mut Vec<Action>,
    ) {
        if !self.can_vote() || !self.can_accept_proposal(original.is_reconfiguration()) {
            if local_client {
                out.push(Action::Retry(original));
            }
            return;
        }
        // Multi-Paxos pipelined steady-state fast path (1 RTT, zero Prepare, zero ReserveBallot):
        // Safe when this live incarnation holds a Phase-1 Promise quorum at `ballot` under
        // the current VoterConfig, `disk.promised == Some(ballot)`, and `slot` has never been
        // proposed or accepted under `ballot`.
        if floor == 0
            && !original.is_reconfiguration()
            && let Some(ballot) = self.steady_ballot
            && ballot.node == self.worker.node
            && self.disk.promised == Some(ballot)
        {
            let slot = self.next_pipeline_slot();
            if !self.disk.accepted_window.contains_key(&slot) && slot > self.last_steady_slot {
                self.sequence = self.sequence.saturating_add(1);
                let started_seq = self.sequence;
                self.last_steady_slot = slot;
                self.rounds.insert(
                    slot,
                    SlotRound {
                        slot,
                        original_id: proposal_id,
                        original: original.clone(),
                        local_client,
                        ballot,
                        phase: RoundPhase::Voting {
                            proposal_id,
                            command: original,
                        },
                        replies: BTreeSet::new(),
                        timer: TimerId(self.worker, 0),
                        rejected_by: None,
                        started_seq,
                        sent_tick: self.now_tick,
                    },
                );
                self.transmit_slot(slot, out);
                return;
            }
        }

        // Standard Phase 1 Prepare: only starts when no other slots are active in `rounds`.
        // When LeaderLease holdoff is active for another live leader, a follower MUST NOT
        // self-elect (nor cast a self-promise) until `follower_lease_until` expires.
        if !self.rounds.is_empty() || self.follower_holdoff_blocks(self.worker.node) {
            if local_client {
                out.push(Action::Retry(original));
            }
            return;
        }
        let slot = self.slot();
        self.clear_steady_leadership();
        let seen = self.disk.promised.map_or(0, |b| b.counter);
        let Some(counter) = self.disk.counter.max(floor).max(seen).checked_add(1) else {
            if local_client {
                out.push(Action::Retry(original));
            }
            return;
        };
        let ballot = Ballot {
            counter,
            node: self.worker.node,
        };
        self.sequence = self.sequence.saturating_add(1);
        let started_seq = self.sequence;
        if self.config.enable_pre_vote {
            // Read-only Phase 0 PreVote (zero WAL writes): do NOT bump `disk.counter` or
            // `disk.promised` until a majority grants `PrePromise { granted: true }`.
            self.rounds.insert(
                slot,
                SlotRound {
                    slot,
                    original_id: proposal_id,
                    original,
                    local_client,
                    ballot,
                    phase: RoundPhase::PreVoting {
                        last_slot: self.last_slot(),
                        granted: BTreeSet::new(),
                    },
                    replies: BTreeSet::new(),
                    timer: TimerId(self.worker, 0),
                    rejected_by: None,
                    started_seq,
                    sent_tick: self.now_tick,
                },
            );
            self.transmit_slot(slot, out);
            return;
        }
        self.rounds.insert(
            slot,
            SlotRound {
                slot,
                original_id: proposal_id,
                original,
                local_client,
                ballot,
                phase: RoundPhase::Preparing {
                    highest_by_slot: BTreeMap::new(),
                },
                replies: BTreeSet::new(),
                timer: TimerId(self.worker, 0),
                rejected_by: None,
                started_seq,
                sent_tick: self.now_tick,
            },
        );
        self.persist(
            WalDelta::ReserveBallot {
                slot,
                counter,
                promised: ballot,
            },
            AfterWrite::Start { slot },
            out,
        );
    }

    fn transmit_slot(&mut self, slot: u64, out: &mut Vec<Action>) {
        let Some(round) = self.rounds.get_mut(&slot) else {
            return;
        };
        self.sequence = self.sequence.saturating_add(1);
        let id = TimerId(self.worker, self.sequence);
        round.timer = id;
        round.sent_tick = self.now_tick;
        let request = round.request();
        self.broadcast(&request, true, out);
        let rank = self.machine.config().rank(self.worker.node).unwrap_or(0) as u64;
        // Deterministic pseudo-jitter mixed with rank breaks LCM lockstep between proposers.
        let jitter = (self
            .sequence
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(self.worker.node))
            & 0x7;
        let delay = self
            .config
            .retry_base_ticks
            .saturating_add(self.config.retry_step_ticks.saturating_mul(rank))
            .saturating_add(jitter);
        out.push(Action::Schedule {
            id,
            after: delay.max(1),
        });
    }

    fn timeout(&mut self, id: TimerId, out: &mut Vec<Action>) {
        let Some(&slot) = self
            .rounds
            .iter()
            .find(|(_, r)| r.timer == id)
            .map(|(s, _)| s)
        else {
            return;
        };
        let is_election_round = self.rounds.get(&slot).is_some_and(|r| {
            matches!(
                r.phase,
                RoundPhase::PreVoting { .. } | RoundPhase::Preparing { .. }
            )
        });
        if !self.can_vote() || (is_election_round && self.follower_holdoff_blocks(self.worker.node))
        {
            if let Some(displaced) = self.rounds.remove(&slot)
                && displaced.local_client
            {
                out.push(Action::Retry(displaced.original));
            }
            return;
        }
        let rejected = self.rounds.get(&slot).and_then(|r| r.rejected_by);
        if let Some(higher) = rejected {
            // Drop the invalidated steady pipeline and re-run Phase 1 Prepare strictly for
            // `self.slot()`. NEVER pull a higher pipelined slot `k > self.slot()` down into
            // `self.slot()` — its `Accept(k)` may already be persisted in a peer's
            // `accepted_window[k]`, which would cause the same `ProposalId` to commit at both
            // `self.slot()` and `k`!
            let all_rounds: BTreeMap<u64, SlotRound> = mem::take(&mut self.rounds);
            let target_slot = self.slot();
            let mut driver_round = None;
            for (r_slot, r) in all_rounds {
                if r_slot == target_slot {
                    driver_round = Some(r);
                } else if r.local_client {
                    self.pending_at_slot
                        .entry(r_slot)
                        .or_insert((r.original_id, r.original));
                }
            }
            if let Some(round) = driver_round {
                self.submit_verified_proposal(
                    round.original_id,
                    round.original,
                    round.local_client,
                    higher.counter,
                    out,
                );
            } else {
                let prop_id = self.next_proposal_id();
                self.submit_verified_proposal(
                    prop_id,
                    Command::Barrier,
                    false,
                    higher.counter,
                    out,
                );
            }
        } else {
            // Refresh read-only PreVote candidate metadata on retry without bumping disk WAL.
            if let Some(round) = self.rounds.get_mut(&slot)
                && let RoundPhase::PreVoting {
                    ref mut last_slot,
                    ref mut granted,
                } = round.phase
            {
                *last_slot = self.disk.last_slot();
                granted.clear();
                if let Some(promised) = self.disk.promised
                    && round.ballot <= promised
                    && let Some(next_counter) = promised.counter.checked_add(1)
                {
                    round.ballot = Ballot {
                        counter: next_counter,
                        node: self.worker.node,
                    };
                }
            }
            self.transmit_slot(slot, out);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "protocol message router handling consensus, ReadIndex, snapshots, and leadership transfer"
    )]
    fn receive(&mut self, from: NodeId, message: Message, out: &mut Vec<Action>) {
        match &message {
            Message::Probe(probe) => {
                self.on_probe(from, *probe, out);
                return;
            }
            Message::InstallSnapshot(snapshot) => {
                self.install_snapshot(from, snapshot.clone(), out);
                return;
            }
            Message::InstallSnapshotChunk(_) => {
                // External chunk reassembly is orchestrated by the storage driver.
                return;
            }
            Message::ReadHeartbeat {
                ballot,
                read_id,
                commit_slot,
            } => {
                if self.can_vote() && self.machine.config().is_member(from) && ballot.node == from {
                    if let Some(promised) = self.disk.promised
                        && promised > *ballot
                    {
                        out.push(Action::Send {
                            to: from,
                            message: Message::Reject {
                                slot: *commit_slot,
                                ballot: *ballot,
                                promised,
                            },
                        });
                    } else if !self.follower_holdoff_blocks(from) {
                        if self.steady_ballot.is_some_and(|sb| *ballot > sb) {
                            self.clear_steady_leadership();
                        }
                        self.known_leader_hint = Some(from);
                        self.note_follower_leader_activity(from, *ballot);
                        // Step down any hopeless local PreVoting attempt now that a live leader
                        // renewed follower holdoff, preventing wasted PrePrepare retry storms.
                        if self.follower_holdoff_blocks(self.worker.node) {
                            let pre_slots: Vec<u64> = self
                                .rounds
                                .iter()
                                .filter(|(_, r)| matches!(r.phase, RoundPhase::PreVoting { .. }))
                                .map(|(&s, _)| s)
                                .collect();
                            for s in pre_slots {
                                if let Some(displaced) = self.rounds.remove(&s)
                                    && displaced.local_client
                                {
                                    out.push(Action::Retry(displaced.original));
                                }
                            }
                        }
                        out.push(Action::Send {
                            to: from,
                            message: Message::ReadHeartbeatAck {
                                ballot: *ballot,
                                read_id: *read_id,
                            },
                        });
                        if *commit_slot > self.last_slot() {
                            out.push(Action::Send {
                                to: from,
                                message: Message::Sync { slot: self.slot() },
                            });
                        }
                    }
                }
                return;
            }
            Message::ReadHeartbeatAck { ballot, read_id } => {
                if read_id.seq() == 0 {
                    let mut keepalive_done = None;
                    if let Some(ref mut pending) = self.lease_keepalive
                        && pending.ballot == *ballot
                        && self.steady_ballot == Some(*ballot)
                        && pending.acks.insert(from)
                        && self.machine.config().is_quorum(&pending.acks)
                    {
                        keepalive_done = self.lease_keepalive.take();
                    }
                    if let Some(done) = keepalive_done {
                        self.refresh_lease(done.sent_tick, done.at_slot);
                    }
                    return;
                }
                let mut completed = None;
                if let Some(pending) = self.pending_reads.get_mut(read_id)
                    && pending.ballot == *ballot
                    && self.steady_ballot == Some(*ballot)
                    && pending.acks.insert(from)
                    && self.machine.config().is_quorum(&pending.acks)
                {
                    completed = self.pending_reads.remove(read_id);
                }
                if let Some(done) = completed {
                    self.refresh_lease(done.sent_tick, done.at_slot);
                    self.ready_reads.push((*read_id, done.at_slot));
                    self.flush_ready_reads(out);
                }
                return;
            }
            Message::TransferLeadership {
                from: sender,
                target,
            } => {
                if *target == self.worker.node
                    && *sender == from
                    && self.machine.config().is_member(from)
                    && self.can_vote()
                    && self.rounds.is_empty()
                {
                    // Sender already revoked its own lease before transmitting TransferLeadership.
                    if self.follower_lease_leader == Some(from) {
                        self.follower_lease_until = 0;
                        self.follower_lease_leader = None;
                    }
                    let prop_id = self.next_proposal_id();
                    self.submit_verified_proposal(prop_id, Command::Barrier, false, 0, out);
                }
                return;
            }
            Message::PrePrepare {
                slot,
                ballot,
                last_slot,
            } => {
                self.vote_pre_prepare(from, *slot, *ballot, *last_slot, out);
                return;
            }
            Message::PrePromise {
                slot,
                ballot,
                granted,
            } => {
                self.handle_pre_promise(from, *slot, *ballot, *granted, out);
                return;
            }
            Message::LearnRange {
                start_slot,
                entries,
            } => {
                self.handle_learn_range(from, *start_slot, entries.clone(), out);
                return;
            }
            _ => {}
        }

        let Some(slot) = message.slot() else {
            return;
        };
        if slot == 0 {
            return;
        }
        // Historical slot handling (reconcile lagging peers).
        if slot <= self.last_slot() {
            self.reconcile_past(from, slot, &message, out);
            return;
        }
        // Handle future-slot messages cleanly for pipelining and catch-up.
        match message {
            Message::Prepare { slot, ballot } => {
                if slot > self.slot() {
                    out.push(Action::Send {
                        to: from,
                        message: Message::Sync { slot: self.slot() },
                    });
                    return;
                }
                self.vote_prepare(from, slot, ballot, out);
            }
            Message::Accept {
                slot,
                ballot,
                proposal_id,
                command,
            } => {
                if slot > self.last_slot().saturating_add(MAX_ACCEPT_AHEAD) {
                    out.push(Action::Send {
                        to: from,
                        message: Message::Sync { slot: self.slot() },
                    });
                    return;
                }
                self.vote_accept(from, slot, ballot, proposal_id, command, out);
                if slot > self.slot() && from != self.worker.node && self.is_missing_next_slot() {
                    out.push(Action::Send {
                        to: from,
                        message: Message::Sync { slot: self.slot() },
                    });
                }
            }
            Message::Learn {
                slot,
                proposal_id,
                command,
            } => {
                // Followers reply to `Sync` with `Learn`, so `Learn` must NOT overwrite
                // `known_leader_hint` (which can otherwise create stale redirect cycles) and
                // must only clear `steady_ballot` when a strictly newer slot is learned.
                if from != self.worker.node && slot > self.last_slot() {
                    self.clear_steady_leadership();
                }
                if slot <= self.last_slot().saturating_add(MAX_ACCEPT_AHEAD) {
                    self.decided_buffer
                        .entry(slot)
                        .or_insert((proposal_id, command, Some(from)));
                    self.try_flush_commits(out);
                }
                if slot > self.slot() && self.needs_learn_for_next_slot() {
                    out.push(Action::Send {
                        to: from,
                        message: Message::Sync { slot: self.slot() },
                    });
                }
            }
            Message::Sync { slot } => {
                if slot > self.slot() {
                    out.push(Action::Send {
                        to: from,
                        message: Message::Sync { slot: self.slot() },
                    });
                }
            }
            Message::Promise {
                slot,
                ballot,
                accepted,
            } => {
                let maybe_adopted = self.rounds.get_mut(&slot).and_then(|round| {
                    if round.ballot == ballot {
                        round.promise(from, accepted, self.machine.config())
                    } else {
                        None
                    }
                });
                if let Some(adopted) = maybe_adopted {
                    self.finish_prepare_quorum(slot, ballot, &adopted, out);
                }
            }
            Message::Accepted { slot, ballot } => {
                let mut chosen = None;
                if let Some(round) = self.rounds.get_mut(&slot)
                    && round.ballot == ballot
                    && let RoundPhase::Voting {
                        proposal_id,
                        command,
                    } = &round.phase
                {
                    let was_quorum = self.machine.config().is_quorum(&round.replies);
                    if round.replies.insert(from)
                        && !was_quorum
                        && self.machine.config().is_quorum(&round.replies)
                    {
                        chosen = Some((*proposal_id, command.clone(), round.sent_tick));
                    }
                }
                if let Some((prop_id, cmd, sent_tick)) = chosen {
                    if self.steady_ballot == Some(ballot) {
                        self.refresh_lease(sent_tick, slot);
                    }
                    self.decided_buffer
                        .entry(slot)
                        .or_insert((prop_id, cmd, None));
                    self.try_flush_commits(out);
                }
            }
            Message::Reject {
                slot,
                ballot,
                promised,
            } => {
                if promised.counter == u64::MAX {
                    return;
                }
                let mut invalidated = false;
                if let Some(round) = self.rounds.get_mut(&slot)
                    && round.ballot == ballot
                    && promised > ballot
                {
                    round.rejected_by = round.rejected_by.max(Some(promised));
                    invalidated = true;
                }
                if self.steady_ballot == Some(ballot) && promised > ballot {
                    invalidated = true;
                }
                if invalidated {
                    self.clear_steady_leadership();
                    self.known_leader_hint = Some(promised.node);
                    self.pump_cold_reads(out);
                }
            }
            Message::Probe(_)
            | Message::InstallSnapshot(_)
            | Message::InstallSnapshotChunk(_)
            | Message::ReadHeartbeat { .. }
            | Message::ReadHeartbeatAck { .. }
            | Message::TransferLeadership { .. }
            | Message::PrePrepare { .. }
            | Message::PrePromise { .. }
            | Message::LearnRange { .. } => {}
        }
    }

    fn finish_prepare_quorum(
        &mut self,
        first_slot: u64,
        ballot: Ballot,
        adopted: &BTreeMap<u64, (Ballot, ProposalId, Command)>,
        out: &mut Vec<Action>,
    ) {
        let Some(mut first_round) = self.rounds.remove(&first_slot) else {
            return;
        };
        if adopted.is_empty() {
            let prop_id = first_round.original_id;
            let cmd = first_round.original.clone();
            let is_reconfig = cmd.is_reconfiguration();
            first_round.phase = RoundPhase::Voting {
                proposal_id: prop_id,
                command: cmd,
            };
            first_round.replies.clear();
            self.rounds.insert(first_slot, first_round);
            if is_reconfig {
                self.steady_ballot = None;
            } else {
                self.steady_ballot = Some(ballot);
            }
            self.last_steady_slot = first_slot;
            self.transmit_slot(first_slot, out);
            return;
        }

        // Adopt previously accepted slots `>= first_slot`, filling intermediate holes with
        // `Command::Barrier`. Enforce a strict Joint Consensus pipeline barrier: stop
        // immediately after the first reconfiguration slot `r` so slots `> r` are never
        // voted or decided under the pre-reconfiguration `VoterConfig`.
        let max_slot = adopted.keys().next_back().copied().unwrap_or(first_slot);
        let original_id = first_round.original_id;
        let original_cmd = first_round.original;
        let original_is_local = first_round.local_client;
        let started_seq = first_round.started_seq;
        let mut original_matched = false;
        let mut saw_reconfig = false;
        let mut last_adopted_slot = first_slot;
        let mut slots_to_send = Vec::new();
        for s in first_slot..=max_slot {
            let (prop_id, cmd, slot_is_local) = if let Some((_, p_id, c)) = adopted.get(&s) {
                let matched_original = original_is_local && *p_id == original_id;
                if matched_original {
                    original_matched = true;
                }
                let matched_parked = !matched_original
                    && self
                        .pending_at_slot
                        .get(&s)
                        .is_some_and(|(parked_id, _)| parked_id == p_id)
                    && self.pending_at_slot.remove(&s).is_some();
                let matched_displaced = !matched_original
                    && !matched_parked
                    && p_id.worker == self.worker
                    && self.take_displaced_by_id(*p_id);
                (
                    *p_id,
                    c.clone(),
                    matched_original || matched_parked || matched_displaced,
                )
            } else {
                (self.next_proposal_id(), Command::Barrier, false)
            };
            let is_reconfig = cmd.is_reconfiguration();
            self.rounds.insert(
                s,
                SlotRound {
                    slot: s,
                    original_id: prop_id,
                    original: cmd.clone(),
                    local_client: slot_is_local,
                    ballot,
                    phase: RoundPhase::Voting {
                        proposal_id: prop_id,
                        command: cmd,
                    },
                    replies: BTreeSet::new(),
                    timer: TimerId(self.worker, 0),
                    rejected_by: None,
                    started_seq,
                    sent_tick: self.now_tick,
                },
            );
            slots_to_send.push(s);
            last_adopted_slot = s;
            if is_reconfig {
                saw_reconfig = true;
                break;
            }
        }
        if original_is_local && !original_matched {
            if self.displaced_local.len() < self.config.max_displaced_local.max(1) {
                self.displaced_local.push_back((original_id, original_cmd));
            } else {
                out.push(Action::Retry(original_cmd));
            }
        }
        if saw_reconfig {
            self.steady_ballot = None;
        } else {
            self.steady_ballot = Some(ballot);
        }
        self.last_steady_slot = last_adopted_slot;
        for s in slots_to_send {
            self.transmit_slot(s, out);
        }
    }

    fn try_flush_commits(&mut self, out: &mut Vec<Action>) {
        if self.pending.is_some() {
            return;
        }
        let next_slot = self.slot();
        if let Some((proposal_id, command, learned_from)) = self.decided_buffer.remove(&next_slot) {
            self.persist(
                WalDelta::Commit {
                    slot: next_slot,
                    proposal_id,
                    command,
                },
                AfterWrite::Chosen { learned_from },
                out,
            );
        }
    }

    fn vote_pre_prepare(
        &self,
        from: NodeId,
        slot: u64,
        ballot: Ballot,
        candidate_last_slot: u64,
        out: &mut Vec<Action>,
    ) {
        if !self.can_vote()
            || !self.machine.config().is_member(from)
            || ballot.node != from
            || ballot.counter == u64::MAX
        {
            return;
        }
        let holdoff_active = self.follower_holdoff_blocks(from);
        let ballot_ok = self.disk.promised.is_none_or(|p| ballot >= p);
        let log_ok = candidate_last_slot >= self.last_slot();
        let granted = !holdoff_active && ballot_ok && log_ok;
        // Zero WAL writes on PreVote!
        out.push(Action::Send {
            to: from,
            message: Message::PrePromise {
                slot,
                ballot,
                granted,
            },
        });
        if !holdoff_active
            && !ballot_ok
            && from != self.worker.node
            && let Some(promised) = self.disk.promised
        {
            // Inform the candidate of the cluster's existing higher promised ballot (still
            // zero WAL writes on both sides) so a returning candidate never livelocks retrying
            // a stale PrePrepare ballot against an idle higher-ballot quorum.
            out.push(Action::Send {
                to: from,
                message: Message::Reject {
                    slot,
                    ballot,
                    promised,
                },
            });
        }
        if !log_ok && from != self.worker.node {
            self.send_catchup_range(from, candidate_last_slot.saturating_add(1), out);
        }
    }

    fn handle_pre_promise(
        &mut self,
        from: NodeId,
        slot: u64,
        ballot: Ballot,
        granted: bool,
        out: &mut Vec<Action>,
    ) {
        if !granted
            || !self.machine.config().is_member(from)
            || self.pending.is_some()
            || self.follower_holdoff_blocks(self.worker.node)
        {
            return;
        }
        let promote = if let Some(round) = self.rounds.get_mut(&slot)
            && round.ballot == ballot
            && let RoundPhase::PreVoting {
                granted: ref mut voters,
                ..
            } = round.phase
        {
            voters.insert(from) && self.machine.config().is_quorum(voters)
        } else {
            false
        };
        if promote {
            if let Some(round) = self.rounds.get_mut(&slot) {
                round.phase = RoundPhase::Preparing {
                    highest_by_slot: BTreeMap::new(),
                };
                round.replies.clear();
            }
            self.persist(
                WalDelta::ReserveBallot {
                    slot,
                    counter: ballot.counter,
                    promised: ballot,
                },
                AfterWrite::Start { slot },
                out,
            );
        }
    }

    fn handle_learn_range(
        &mut self,
        from: NodeId,
        start_slot: u64,
        entries: Vec<(ProposalId, Command)>,
        out: &mut Vec<Action>,
    ) {
        if start_slot == 0 || entries.is_empty() || entries.len() > MAX_LEARN_RANGE_ENTRIES {
            return;
        }
        let end_slot = start_slot
            .saturating_add(entries.len() as u64)
            .saturating_sub(1);
        if from != self.worker.node && end_slot > self.last_slot() {
            self.clear_steady_leadership();
        }
        let max_slot = self.last_slot().saturating_add(MAX_ACCEPT_AHEAD);
        for (offset, (proposal_id, command)) in entries.into_iter().enumerate() {
            let slot = start_slot.saturating_add(offset as u64);
            if slot > self.last_slot() && slot <= max_slot {
                self.decided_buffer
                    .entry(slot)
                    .or_insert((proposal_id, command, Some(from)));
            }
        }
        self.try_flush_commits(out);
        if start_slot > self.slot() && self.needs_learn_for_next_slot() {
            out.push(Action::Send {
                to: from,
                message: Message::Sync { slot: self.slot() },
            });
        }
    }

    fn send_catchup_range(&self, to: NodeId, from_slot: u64, out: &mut Vec<Action>) {
        if from_slot == 0 || from_slot > self.last_slot() {
            return;
        }
        if from_slot <= self.disk.base_slot {
            out.push(Action::Send {
                to,
                message: Message::InstallSnapshot(PartitionSnapshot {
                    base_slot: self.disk.base_slot,
                    config_version: self.disk.base_config_version,
                    config: self.disk.base_config.clone(),
                    machine: self.disk.base_machine(),
                }),
            });
            return;
        }
        let start_offset = usize::try_from(from_slot - self.disk.base_slot - 1).unwrap_or(0);
        let available = self.log().len().saturating_sub(start_offset);
        if available == 0 {
            return;
        }
        let count = available.min(MAX_LEARN_RANGE_ENTRIES);
        if count == 1 {
            let proposal_id = self
                .disk
                .log_proposals
                .get(start_offset)
                .copied()
                .unwrap_or(ProposalId::ZERO);
            out.push(Action::Send {
                to,
                message: Message::Learn {
                    slot: from_slot,
                    proposal_id,
                    command: self.log()[start_offset].clone(),
                },
            });
        } else {
            let mut entries = Vec::with_capacity(count);
            for idx in start_offset..(start_offset + count) {
                let proposal_id = self
                    .disk
                    .log_proposals
                    .get(idx)
                    .copied()
                    .unwrap_or(ProposalId::ZERO);
                entries.push((proposal_id, self.log()[idx].clone()));
            }
            out.push(Action::Send {
                to,
                message: Message::LearnRange {
                    start_slot: from_slot,
                    entries,
                },
            });
        }
    }

    fn reconcile_past(&self, from: NodeId, slot: u64, message: &Message, out: &mut Vec<Action>) {
        if !matches!(
            message,
            Message::Prepare { .. } | Message::Accept { .. } | Message::Sync { .. }
        ) {
            return;
        }
        // Avoid pointless self-reconciliation when our own loopback Accept arrives late.
        if from == self.worker.node {
            return;
        }
        if matches!(message, Message::Sync { .. }) {
            self.send_catchup_range(from, slot, out);
            return;
        }
        let reply = if slot <= self.disk.base_slot {
            Message::InstallSnapshot(PartitionSnapshot {
                base_slot: self.disk.base_slot,
                config_version: self.disk.base_config_version,
                config: self.disk.base_config.clone(),
                machine: self.disk.base_machine(),
            })
        } else {
            let offset = slot - self.disk.base_slot - 1;
            let index = usize::try_from(offset).expect("inside suffix log");
            let proposal_id = self
                .disk
                .log_proposals
                .get(index)
                .copied()
                .unwrap_or(ProposalId::ZERO);
            Message::Learn {
                slot,
                proposal_id,
                command: self.log()[index].clone(),
            }
        };
        out.push(Action::Send {
            to: from,
            message: reply,
        });
    }

    fn vote_prepare(&mut self, from: NodeId, slot: u64, ballot: Ballot, out: &mut Vec<Action>) {
        if !self.can_vote()
            || !self.machine.config().is_member(from)
            || ballot.node != from
            || ballot.counter == u64::MAX
        {
            return;
        }
        // Opt-in LeaderLease follower election holdoff (and steady leader's own active lease):
        // refuse competing Prepare attempts (including self-election) while a drift-bounded lease
        // window may still be valid.
        if self.follower_holdoff_blocks(from) {
            return;
        }
        if let Some(promised) = self.disk.promised
            && promised > ballot
        {
            out.push(Action::Send {
                to: from,
                message: Message::Reject {
                    slot,
                    ballot,
                    promised,
                },
            });
            return;
        }
        if self.steady_ballot.is_some_and(|sb| ballot > sb) {
            self.clear_steady_leadership();
        }
        if from != self.worker.node {
            self.known_leader_hint = Some(from);
        }
        let accepted: Vec<(u64, Ballot, ProposalId, Command)> = self
            .disk
            .accepted_window
            .range(slot..)
            .map(|(&s, (b, p, c))| (s, *b, *p, c.clone()))
            .collect();
        let reply = Message::Promise {
            slot,
            ballot,
            accepted,
        };
        if self.disk.promised == Some(ballot) {
            out.push(Action::Send {
                to: from,
                message: reply,
            });
        } else {
            self.persist(
                WalDelta::Vote {
                    slot,
                    promised: ballot,
                    accepted: None,
                },
                AfterWrite::Reply(from, reply),
                out,
            );
        }
    }

    fn vote_accept(
        &mut self,
        from: NodeId,
        slot: u64,
        ballot: Ballot,
        proposal_id: ProposalId,
        command: Command,
        out: &mut Vec<Action>,
    ) {
        if !self.can_vote()
            || !self.machine.config().is_member(from)
            || ballot.node != from
            || ballot.counter == u64::MAX
        {
            return;
        }
        if let Some(promised) = self.disk.promised
            && promised > ballot
        {
            out.push(Action::Send {
                to: from,
                message: Message::Reject {
                    slot,
                    ballot,
                    promised,
                },
            });
            return;
        }
        self.note_follower_leader_activity(from, ballot);
        if from != self.worker.node {
            self.known_leader_hint = Some(from);
        }
        if self.steady_ballot.is_some_and(|sb| ballot > sb) {
            self.clear_steady_leadership();
        }
        if let Some((prior, prior_pid, previous)) = self.disk.accepted_window.get(&slot)
            && *prior == ballot
            && (*prior_pid != proposal_id || *previous != command)
        {
            return;
        }
        let already_persisted =
            self.disk.promised == Some(ballot)
                && self.disk.accepted_window.get(&slot).is_some_and(
                    |(prior, prior_pid, previous)| {
                        *prior == ballot && *prior_pid == proposal_id && *previous == command
                    },
                );
        let reply = Message::Accepted { slot, ballot };
        if already_persisted {
            out.push(Action::Send {
                to: from,
                message: reply,
            });
        } else {
            self.persist(
                WalDelta::Vote {
                    slot,
                    promised: ballot,
                    accepted: Some((ballot, proposal_id, command)),
                },
                AfterWrite::Reply(from, reply),
                out,
            );
        }
    }

    fn compact(&mut self, up_to_slot: u64, out: &mut Vec<Action>) {
        let target = up_to_slot.min(self.last_slot());
        if target <= self.disk.base_slot {
            return;
        }
        let drop_len = usize::try_from(target - self.disk.base_slot).expect("within suffix log");
        let snap_machine = if target == self.last_slot() {
            // Fast path: `self.machine` is already at `self.last_slot()` — zero log replay!
            self.machine.clone()
        } else {
            let mut rebuilt = self.disk.base_machine();
            for cmd in &self.disk.log[..drop_len] {
                rebuilt.apply(cmd);
            }
            rebuilt
        };
        let remaining = self.disk.log[drop_len..].to_vec();
        let remaining_proposals = if self.disk.log_proposals.len() >= drop_len {
            self.disk.log_proposals[drop_len..].to_vec()
        } else {
            Vec::new()
        };
        let state = Durable {
            node: self.disk.node,
            base_slot: target,
            base_config_version: snap_machine.config_version(),
            base_config: snap_machine.config().clone(),
            base_snapshot: Some(Box::new(snap_machine)),
            scope: self.disk.scope,
            capacity: self.disk.capacity,
            max_attempts: self.disk.max_attempts,
            exhausted_policy: self.disk.exhausted_policy,
            log: remaining,
            log_proposals: remaining_proposals,
            counter: self.disk.counter,
            promised: self.disk.promised,
            accepted_window: self.disk.accepted_window.clone(),
        };
        self.persist(WalDelta::ReplaceImage(state), AfterWrite::Compacted, out);
    }

    fn install_snapshot(
        &mut self,
        from: NodeId,
        snapshot: PartitionSnapshot,
        out: &mut Vec<Action>,
    ) {
        if from == self.disk.node
            || !self.machine.config().is_member(from)
            || snapshot.base_slot <= self.last_slot()
            || snapshot.base_slot == u64::MAX
            || snapshot.config_version < self.machine.config_version()
            || !snapshot.config.is_valid()
            || !snapshot.config.is_member(from)
            || snapshot.machine.capacity() != self.disk.capacity
            || snapshot.machine.max_attempts() != self.disk.max_attempts
            || snapshot.machine.exhausted_policy() != self.disk.exhausted_policy
            || snapshot.machine.scope() != self.disk.scope
            || snapshot.machine.config() != &snapshot.config
            || snapshot.machine.config_version() != snapshot.config_version
        {
            return;
        }
        self.clear_steady_leadership();
        // Preserve durable votes for future slots strictly above `snapshot.base_slot` so
        // persisting `ReplaceImage` + truncating `.wal` on disk can never erase a Paxos vote!
        let retained_window: BTreeMap<u64, (Ballot, ProposalId, Command)> = self
            .disk
            .accepted_window
            .iter()
            .filter(|(slot, _)| **slot > snapshot.base_slot)
            .map(|(slot, entry)| (*slot, entry.clone()))
            .collect();
        let state = Durable {
            node: self.disk.node,
            base_slot: snapshot.base_slot,
            base_config_version: snapshot.config_version,
            base_config: snapshot.config,
            base_snapshot: Some(Box::new(snapshot.machine)),
            scope: self.disk.scope,
            capacity: self.disk.capacity,
            max_attempts: self.disk.max_attempts,
            exhausted_policy: self.disk.exhausted_policy,
            log: Vec::new(),
            log_proposals: Vec::new(),
            counter: self.disk.counter,
            promised: self.disk.promised,
            accepted_window: retained_window,
        };
        self.persist(
            WalDelta::ReplaceImage(state),
            AfterWrite::SnapshotInstalled { from },
            out,
        );
    }

    fn finish_install_snapshot(&mut self, from: NodeId, out: &mut Vec<Action>) {
        self.machine = self.disk.base_machine();
        let cutoff = self.last_slot();
        self.decided_buffer.retain(|&s, _| s > cutoff);
        let displaced: Vec<SlotRound> = mem::take(&mut self.rounds).into_values().collect();
        out.push(Action::SnapshotInstalled {
            base_slot: cutoff,
            from,
            config_version: self.machine.config_version(),
        });
        out.push(Action::Send {
            to: from,
            message: Message::Sync { slot: self.slot() },
        });
        let skipped_slots: Vec<u64> = self
            .pending_at_slot
            .range(..=cutoff)
            .map(|(s, _)| *s)
            .collect();
        for s in skipped_slots {
            if let Some((pid, cmd)) = self.pending_at_slot.remove(&s)
                && cmd.is_idempotent_across_snapshot()
            {
                if self.can_vote()
                    && self.displaced_local.len() < self.config.max_displaced_local.max(1)
                {
                    self.displaced_local.push_back((pid, cmd));
                } else {
                    out.push(Action::Retry(cmd));
                }
            }
        }
        for round in displaced {
            if !round.local_client {
                continue;
            }
            // Non-idempotent commands (`OpaqueLog`) whose slot fell inside `<= cutoff` may
            // already be folded into the snapshot; do not blindly re-commit them!
            if round.slot <= cutoff && !round.original.is_idempotent_across_snapshot() {
                continue;
            }
            if self.can_vote()
                && self.displaced_local.len() < self.config.max_displaced_local.max(1)
            {
                self.displaced_local
                    .push_back((round.original_id, round.original));
            } else {
                out.push(Action::Retry(round.original));
            }
        }
        self.reevaluate_probes_after_reconfig(out);
        self.pump_displaced(out);
        self.pump_cold_reads(out);
    }

    fn apply(&mut self, learned_from: Option<NodeId>, out: &mut Vec<Action>) {
        let slot = self.last_slot();
        let command = self.disk.log.last().expect("newly persisted slot").clone();
        let entry_prop_id = self
            .disk
            .log_proposals
            .last()
            .copied()
            .unwrap_or(ProposalId::ZERO);
        let prev_cfg_ver = self.machine.config_version();
        let prev_voters = self.machine.config().all_voters();
        let outcome = self.machine.apply(&command);
        let cfg_changed = self.machine.config_version() != prev_cfg_ver;
        if cfg_changed {
            self.clear_steady_leadership();
        }

        let completed_round = self.rounds.remove(&slot);
        let parked_at_slot = self.pending_at_slot.remove(&slot);
        let matched_round = completed_round.as_ref().is_some_and(|r| {
            r.local_client && r.original_id == entry_prop_id && entry_prop_id != ProposalId::ZERO
        });
        let matched_parked = parked_at_slot
            .as_ref()
            .is_some_and(|(pid, _)| *pid == entry_prop_id && entry_prop_id != ProposalId::ZERO);
        let removed_displaced = entry_prop_id != ProposalId::ZERO
            && entry_prop_id.worker == self.worker
            && self.take_displaced_by_id(entry_prop_id);
        let local = matched_round || matched_parked || removed_displaced;

        out.push(Action::Applied {
            slot,
            proposal_id: entry_prop_id,
            command: command.clone(),
            outcome,
            local,
        });

        self.release_cold_reads_on_commit(slot, learned_from, completed_round.as_ref(), out);
        self.propagate_applied_slot(
            slot,
            entry_prop_id,
            &command,
            learned_from,
            prev_voters,
            out,
        );
        self.requeue_displaced_after_apply(
            parked_at_slot,
            matched_parked,
            completed_round,
            local,
            out,
        );

        if cfg_changed {
            self.handle_post_apply_reconfig(out);
        }

        self.pump_displaced(out);
        self.pump_cold_reads(out);
    }

    fn release_cold_reads_on_commit(
        &mut self,
        slot: u64,
        learned_from: Option<NodeId>,
        completed_round: Option<&SlotRound>,
        out: &mut Vec<Action>,
    ) {
        // Release ONLY cold reads whose arrival watermark predates a fresh steady leadership
        // round that just committed locally, pinned to `max(slot, last_steady_slot)` so any
        // higher slots adopted in Phase 1b MUST also commit before `ReadReady` fires!
        if !self.cold_reads.is_empty()
            && learned_from.is_none()
            && self
                .steady_ballot
                .is_some_and(|b| b.node == self.worker.node)
            && let Some(round) = completed_round
        {
            let round_seq = round.started_seq;
            let at_slot = slot.max(self.last_steady_slot);
            let mut still_cold = Vec::new();
            for cold in self.cold_reads.drain(..) {
                if round_seq > cold.min_round_seq {
                    self.ready_reads.push((cold.read_id, at_slot));
                } else {
                    still_cold.push(cold);
                }
            }
            self.cold_reads = still_cold;
        }
        self.flush_ready_reads(out);
    }

    fn propagate_applied_slot(
        &self,
        slot: u64,
        entry_prop_id: ProposalId,
        command: &Command,
        learned_from: Option<NodeId>,
        mut targets: Vec<NodeId>,
        out: &mut Vec<Action>,
    ) {
        if let Some(to) = learned_from {
            if !self.decided_buffer.contains_key(&self.slot()) {
                out.push(Action::Send {
                    to,
                    message: Message::Sync { slot: self.slot() },
                });
            }
        } else {
            for node in self.machine.config().all_voters() {
                if !targets.contains(&node) {
                    targets.push(node);
                }
            }
            for &learner in self.machine.learners() {
                if !targets.contains(&learner) {
                    targets.push(learner);
                }
            }
            for to in targets {
                if to != self.worker.node {
                    out.push(Action::Send {
                        to,
                        message: Message::Learn {
                            slot,
                            proposal_id: entry_prop_id,
                            command: command.clone(),
                        },
                    });
                }
            }
        }
    }

    fn requeue_displaced_after_apply(
        &mut self,
        parked_at_slot: Option<(ProposalId, Command)>,
        matched_parked: bool,
        completed_round: Option<SlotRound>,
        local: bool,
        out: &mut Vec<Action>,
    ) {
        if let Some((pid, cmd)) = parked_at_slot
            && !matched_parked
        {
            if self.can_vote()
                && self.displaced_local.len() < self.config.max_displaced_local.max(1)
            {
                self.displaced_local.push_back((pid, cmd));
            } else {
                out.push(Action::Retry(cmd));
            }
        }

        if let Some(round) = completed_round
            && !local
            && round.local_client
        {
            if self.can_vote()
                && self.displaced_local.len() < self.config.max_displaced_local.max(1)
            {
                self.displaced_local
                    .push_back((round.original_id, round.original));
            } else {
                out.push(Action::Retry(round.original));
            }
        }
    }

    fn handle_post_apply_reconfig(&mut self, out: &mut Vec<Action>) {
        self.reevaluate_probes_after_reconfig(out);
        // Any remaining round started under the old VoterConfig MUST be cleared so it
        // cannot collect votes across a configuration boundary.
        let stale_rounds: Vec<SlotRound> = mem::take(&mut self.rounds).into_values().collect();
        for r in stale_rounds {
            if r.local_client {
                if self.can_vote() {
                    self.pending_at_slot
                        .entry(r.slot)
                        .or_insert((r.original_id, r.original));
                } else {
                    out.push(Action::Retry(r.original));
                }
            }
        }
        if !self.can_vote() {
            for (_, (_, cmd)) in mem::take(&mut self.pending_at_slot) {
                out.push(Action::Retry(cmd));
            }
            while let Some((_, cmd)) = self.displaced_local.pop_front() {
                out.push(Action::Retry(cmd));
            }
            self.pending_reads.clear();
            self.cold_reads.clear();
        }
    }

    fn take_displaced_by_id(&mut self, id: ProposalId) -> bool {
        if let Some(pos) = self.displaced_local.iter().position(|(pid, _)| *pid == id) {
            let _ = self.displaced_local.remove(pos);
            true
        } else {
            false
        }
    }

    fn pump_displaced(&mut self, out: &mut Vec<Action>) {
        let mut deferred = VecDeque::new();
        while self.pending.is_none()
            && let Some((prop_id, cmd)) = self.displaced_local.pop_front()
        {
            if !self.can_vote() {
                out.push(Action::Retry(cmd));
                continue;
            }
            // If this ProposalId is already decided or actively voting in another slot,
            // keep it parked until that slot commits so we never commit the same ProposalId twice!
            let already_tracked = self.decided_buffer.values().any(|(p, _, _)| *p == prop_id)
                || self.rounds.values().any(|r| {
                    r.original_id == prop_id
                        || matches!(&r.phase, RoundPhase::Voting { proposal_id, .. } if *proposal_id == prop_id)
                });
            if already_tracked {
                deferred.push_back((prop_id, cmd));
                continue;
            }
            if !self.can_accept_proposal(cmd.is_reconfiguration()) {
                deferred.push_back((prop_id, cmd));
                break;
            }
            self.submit_verified_proposal(prop_id, cmd, true, 0, out);
        }
        while let Some(item) = deferred.pop_back() {
            self.displaced_local.push_front(item);
        }
        // Liveness for `pending_at_slot`: once `next_slot == self.slot()` becomes the
        // front undecided slot with no active rounds, drive it at its exact original slot!
        if self.pending.is_none()
            && self.rounds.is_empty()
            && self.decided_buffer.is_empty()
            && self.can_vote()
            && let Some(&parked_slot) = self.pending_at_slot.keys().next()
            && parked_slot == self.slot()
            && let Some((pid, cmd)) = self.pending_at_slot.remove(&parked_slot)
        {
            if self.last_steady_slot >= parked_slot {
                self.clear_steady_leadership();
            }
            self.submit_verified_proposal(pid, cmd, true, 0, out);
        }
    }
}
