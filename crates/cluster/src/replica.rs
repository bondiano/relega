//! One voter, proposer and learner. Only the current slot can be in flight.

use alloc::boxed::Box;
use alloc::collections::{BTreeSet, VecDeque};
use alloc::vec::Vec;

use crate::codec::is_worker_pong;
use crate::{
    Action, Ballot, Command, Durable, Event, Machine, Message, NodeId, PartitionSnapshot, TimerId,
    VoterConfig, WalDelta, Worker, WriteId,
};

mod probes;

enum Phase {
    Preparing { highest: Option<(Ballot, Command)> },
    Voting(Command),
}

struct Round {
    original: Command,
    ballot: Ballot,
    phase: Phase,
    replies: BTreeSet<NodeId>,
    timer: TimerId,
    rejected_by: Option<Ballot>,
}

impl Round {
    fn request(&self, slot: u64) -> Message {
        let ballot = self.ballot;
        match &self.phase {
            Phase::Preparing { .. } => Message::Prepare { slot, ballot },
            Phase::Voting(command) => Message::Accept {
                slot,
                ballot,
                command: command.clone(),
            },
        }
    }

    fn promise(
        &mut self,
        from: NodeId,
        accepted: Option<(Ballot, Command)>,
        config: &VoterConfig,
    ) -> bool {
        let Phase::Preparing { highest } = &mut self.phase else {
            return false;
        };
        if !self.replies.insert(from) {
            return false;
        }
        if let Some((ballot, command)) = accepted
            && highest.as_ref().is_none_or(|(prior, _)| ballot > *prior)
        {
            *highest = Some((ballot, command));
        }
        if !config.is_quorum(&self.replies) {
            return false;
        }
        // Freeze this value for the entire ballot, including timer retries.
        let value = highest
            .take()
            .map_or_else(|| self.original.clone(), |(_, value)| value);
        self.phase = Phase::Voting(value);
        self.replies.clear();
        true
    }
}

/// No dependent action escapes until the write has completed.
enum AfterWrite {
    Start,
    Reply(NodeId, Message),
    Chosen { learned_from: Option<NodeId> },
    Compacted,
    SnapshotInstalled { from: NodeId },
}

struct Pending {
    id: WriteId,
    delta: WalDelta,
    after: AfterWrite,
}

/// Protocol state of one process for one partition with Multi-Paxos steady-state
/// leader optimization (1-RTT commits), dynamic Joint Consensus membership,
/// incremental WAL persistence, and safe snapshot-based log compaction.
///
/// A driver serializes calls to [`Self::step`]. While a write is in flight,
/// network events wait in FIFO order. Drivers should bound pending traffic.
pub struct Replica {
    worker: Worker,
    disk: Durable,
    machine: Machine,
    pending: Option<Pending>,
    waiting: VecDeque<Event>,
    round: Option<Round>,
    probes: probes::Checks,
    sequence: u64,
    halted: bool,
    /// Volatile Multi-Paxos steady-state ballot established by a Phase 1 `Promise` quorum
    /// in the current voter configuration (always reset on restart, conflict, Learn, or reconfig).
    steady_ballot: Option<Ballot>,
    /// Highest slot at which this incarnation already transmitted `Accept` under `steady_ballot`.
    last_steady_slot: u64,
}

impl Replica {
    /// Replay the durable snapshot plus suffix silently. Running turns remain fenced
    /// by the previous incarnation until a new owner is agreed. Never reuse a boot ID.
    #[must_use]
    pub fn open(worker: Worker, disk: Durable) -> Self {
        assert_eq!(worker.node, disk.node, "wrong voter's disk");
        let mut machine = disk.base_machine();
        for command in disk.log() {
            machine.apply(command);
        }
        Self {
            worker,
            disk,
            machine,
            pending: None,
            waiting: VecDeque::new(),
            round: None,
            probes: probes::Checks::default(),
            sequence: 0,
            halted: false,
            steady_ballot: None,
            last_steady_slot: 0,
        }
    }

    /// Volatile Multi-Paxos steady-state leader ballot, if this voter currently holds
    /// a Phase-1 quorum lease for 1-RTT commits.
    #[must_use]
    pub const fn steady_leader(&self) -> Option<Ballot> {
        self.steady_ballot
    }

    /// The current process incarnation.
    #[must_use]
    pub const fn worker(&self) -> Worker {
        self.worker
    }

    /// Local applied state. It may lag the quorum until a barrier succeeds.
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

    fn slot(&self) -> u64 {
        self.last_slot().saturating_add(1)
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
                    self.round = None;
                    out.push(Action::Halted);
                    return out;
                }
                let pending = self.pending.take().expect("checked write");
                self.disk.apply_delta(pending.delta);
                match pending.after {
                    AfterWrite::Start => self.transmit(&mut out),
                    AfterWrite::Reply(to, message) => out.push(Action::Send { to, message }),
                    AfterWrite::Chosen { learned_from } => self.apply(learned_from, &mut out),
                    AfterWrite::Compacted => {}
                    AfterWrite::SnapshotInstalled { from } => {
                        self.finish_install_snapshot(from, &mut out);
                    }
                }
            }
            Event::Propose(command) if self.busy() || !self.can_vote() => {
                out.push(Action::Retry(command));
            }
            other => self.waiting.push_back(other),
        }
        while self.pending.is_none()
            && let Some(next) = self.waiting.pop_front()
        {
            self.handle(next, &mut out);
        }
        out
    }

    /// Whether this local replica currently holds voting rights in the active configuration.
    #[must_use]
    pub fn can_vote(&self) -> bool {
        self.machine.config().is_member(self.worker.node)
    }

    fn handle(&mut self, event: Event, out: &mut Vec<Action>) {
        match event {
            Event::Propose(command) if self.busy() || !self.can_vote() => {
                out.push(Action::Retry(command));
            }
            Event::Propose(command @ Command::Recover { owner, .. }) => {
                self.check_owner(command, owner.worker, out);
            }
            Event::Propose(command) => self.start(command, 0, out),
            Event::Timeout(id) => {
                self.probe_timeout(id, out);
                self.timeout(id, out);
            }
            Event::Received { from, message } => {
                let allowed = self.machine.config().is_member(from)
                    || is_worker_pong(&message)
                    || matches!(message, Message::Sync { .. });
                if allowed {
                    self.receive(from, message, out);
                }
            }
            Event::Sync => self.broadcast(&Message::Sync { slot: self.slot() }, false, out),
            Event::Compact(up_to_slot) => self.compact(up_to_slot, out),
            Event::Persisted(_) | Event::StorageFailed(_) => {}
        }
    }

    fn persist(&mut self, delta: WalDelta, after: AfterWrite, out: &mut Vec<Action>) {
        debug_assert!(self.pending.is_none());
        self.sequence += 1;
        let id = WriteId(self.worker, self.sequence);
        self.pending = Some(Pending {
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

    fn start(&mut self, original: Command, floor: u64, out: &mut Vec<Action>) {
        if !self.can_vote() {
            out.push(Action::Retry(original));
            return;
        }
        let slot = self.slot();
        // Multi-Paxos steady-state fast path (1 RTT, zero Prepare, zero ReserveBallot fsync):
        // Safe when this live incarnation already holds a Phase 1 Promise quorum at `ballot`
        // under the current unchanged VoterConfig, `disk.promised == Some(ballot)` is intact,
        // and we have never sent an Accept for `slot` under `ballot`.
        if floor == 0
            && !original.is_reconfiguration()
            && let Some(ballot) = self.steady_ballot
            && ballot.node == self.worker.node
            && self.disk.promised == Some(ballot)
            && self.disk.accepted.is_none()
            && slot > self.last_steady_slot
        {
            self.last_steady_slot = slot;
            let value = original.clone();
            self.round = Some(Round {
                original,
                ballot,
                phase: Phase::Voting(value),
                replies: BTreeSet::new(),
                timer: TimerId(self.worker, 0),
                rejected_by: None,
            });
            self.transmit(out);
            return;
        }

        // Standard Phase 1 Prepare: reserve a strictly higher ballot on disk before sending.
        self.steady_ballot = None;
        let seen = self.disk.promised.map_or(0, |b| b.counter);
        let counter = self
            .disk
            .counter
            .max(floor)
            .max(seen)
            .checked_add(1)
            .expect("ballot exhausted");
        let ballot = Ballot {
            counter,
            node: self.worker.node,
        };
        self.round = Some(Round {
            original,
            ballot,
            phase: Phase::Preparing { highest: None },
            replies: BTreeSet::new(),
            timer: TimerId(self.worker, 0),
            rejected_by: None,
        });
        self.persist(
            WalDelta::ReserveBallot {
                slot,
                counter,
                promised: ballot,
            },
            AfterWrite::Start,
            out,
        );
    }

    fn transmit(&mut self, out: &mut Vec<Action>) {
        let slot = self.slot();
        let round = self.round.as_mut().expect("active proposal");
        self.sequence += 1;
        let id = TimerId(self.worker, self.sequence);
        round.timer = id;
        let request = round.request(slot);
        self.broadcast(&request, true, out);
        // Stagger retries by voter rank so contending proposers do not run in lockstep.
        let rank = self.machine.config().rank(self.worker.node).unwrap_or(0);
        out.push(Action::Schedule {
            id,
            after: 16 + 8 * rank as u64,
        });
    }

    fn timeout(&mut self, id: TimerId, out: &mut Vec<Action>) {
        let Some(round) = self.round.as_ref().filter(|r| r.timer == id) else {
            return;
        };
        if !self.can_vote() {
            let displaced = self.round.take().expect("active round");
            out.push(Action::Retry(displaced.original));
            return;
        }
        if let Some(higher) = round.rejected_by {
            self.start(round.original.clone(), higher.counter, out);
        } else {
            self.transmit(out);
        }
    }

    fn receive(&mut self, from: NodeId, message: Message, out: &mut Vec<Action>) {
        if let Some(slot) = message.slot()
            && slot != self.slot()
        {
            self.reconcile(from, slot, &message, out);
            return;
        }
        match message {
            Message::Probe(probe) => self.on_probe(from, probe, out),
            Message::InstallSnapshot(snapshot) => self.install_snapshot(from, snapshot, out),
            Message::Prepare { ballot, .. } => self.vote(from, ballot, None, out),
            Message::Accept {
                ballot, command, ..
            } => self.vote(from, ballot, Some(command), out),
            Message::Learn { command, .. } => self.record(command, Some(from), out),
            Message::Sync { .. } => {}
            Message::Promise {
                ballot, accepted, ..
            } => {
                if let Some(round) = &mut self.round
                    && round.ballot == ballot
                    && round.promise(from, accepted, self.machine.config())
                {
                    let slot = self.slot();
                    self.steady_ballot = Some(ballot);
                    self.last_steady_slot = slot;
                    self.transmit(out);
                }
            }
            Message::Accepted { ballot, .. } => {
                if let Some(round) = &mut self.round
                    && round.ballot == ballot
                    && let Phase::Voting(command) = &round.phase
                {
                    let was_quorum = self.machine.config().is_quorum(&round.replies);
                    if round.replies.insert(from)
                        && !was_quorum
                        && self.machine.config().is_quorum(&round.replies)
                    {
                        let chosen = command.clone();
                        self.record(chosen, None, out);
                    }
                }
            }
            Message::Reject {
                ballot, promised, ..
            } => {
                if let Some(round) = &mut self.round
                    && round.ballot == ballot
                    && promised > ballot
                {
                    self.steady_ballot = None;
                    round.rejected_by = round.rejected_by.max(Some(promised));
                }
            }
        }
    }

    fn reconcile(&self, from: NodeId, slot: u64, message: &Message, out: &mut Vec<Action>) {
        if slot == 0 {
            return;
        }
        let reply = if slot < self.slot() {
            if !matches!(
                message,
                Message::Prepare { .. } | Message::Accept { .. } | Message::Sync { .. }
            ) {
                return;
            }
            if slot <= self.disk.base_slot {
                Message::InstallSnapshot(PartitionSnapshot {
                    base_slot: self.disk.base_slot,
                    config_version: self.disk.base_config_version,
                    config: self.disk.base_config.clone(),
                    machine: self.disk.base_machine(),
                })
            } else {
                let offset = slot - self.disk.base_slot - 1;
                let index = usize::try_from(offset).expect("inside suffix log");
                Message::Learn {
                    slot,
                    command: self.log()[index].clone(),
                }
            }
        } else {
            Message::Sync { slot: self.slot() }
        };
        out.push(Action::Send {
            to: from,
            message: reply,
        });
    }

    fn vote(
        &mut self,
        from: NodeId,
        ballot: Ballot,
        value: Option<Command>,
        out: &mut Vec<Action>,
    ) {
        let slot = self.slot();
        if !self.can_vote() || !self.machine.config().is_member(from) || ballot.node != from {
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
            self.steady_ballot = None;
        }
        let mut next_accepted = self.disk.accepted.clone();
        let mut changed = self.disk.promised != Some(ballot);
        let reply = if let Some(command) = value {
            if let Some((prior, previous)) = &self.disk.accepted
                && *prior == ballot
                && *previous != command
            {
                return;
            }
            if self
                .disk
                .accepted
                .as_ref()
                .is_none_or(|(prior, previous)| *prior != ballot || *previous != command)
            {
                next_accepted = Some((ballot, command));
                changed = true;
            }
            Message::Accepted { slot, ballot }
        } else {
            Message::Promise {
                slot,
                ballot,
                accepted: self.disk.accepted.clone(),
            }
        };
        if changed {
            self.persist(
                WalDelta::Vote {
                    slot,
                    promised: ballot,
                    accepted: next_accepted,
                },
                AfterWrite::Reply(from, reply),
                out,
            );
        } else {
            out.push(Action::Send {
                to: from,
                message: reply,
            });
        }
    }

    fn record(&mut self, command: Command, learned_from: Option<NodeId>, out: &mut Vec<Action>) {
        if learned_from.is_some() {
            self.steady_ballot = None;
        }
        let slot = self.slot();
        self.persist(
            WalDelta::Commit { slot, command },
            AfterWrite::Chosen { learned_from },
            out,
        );
    }

    fn compact(&mut self, up_to_slot: u64, out: &mut Vec<Action>) {
        let target = up_to_slot.min(self.last_slot());
        if target <= self.disk.base_slot {
            return;
        }
        let drop_len = usize::try_from(target - self.disk.base_slot).expect("within suffix log");
        let mut snap_machine = self.disk.base_machine();
        for cmd in &self.disk.log[..drop_len] {
            snap_machine.apply(cmd);
        }
        let remaining = self.disk.log[drop_len..].to_vec();
        let state = Durable {
            node: self.disk.node,
            base_slot: target,
            base_config_version: snap_machine.config_version(),
            base_config: snap_machine.config().clone(),
            base_snapshot: Some(Box::new(snap_machine)),
            scope: self.disk.scope,
            capacity: self.disk.capacity,
            max_attempts: self.disk.max_attempts,
            log: remaining,
            // Preserve ballot counter, promised, and accepted for the active next slot.
            counter: self.disk.counter,
            promised: self.disk.promised,
            accepted: self.disk.accepted.clone(),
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
            || snapshot.machine.scope() != self.disk.scope
            || snapshot.machine.config() != &snapshot.config
            || snapshot.machine.config_version() != snapshot.config_version
        {
            return;
        }
        self.steady_ballot = None;
        let state = Durable {
            node: self.disk.node,
            base_slot: snapshot.base_slot,
            base_config_version: snapshot.config_version,
            base_config: snapshot.config,
            base_snapshot: Some(Box::new(snapshot.machine)),
            scope: self.disk.scope,
            capacity: self.disk.capacity,
            max_attempts: self.disk.max_attempts,
            log: Vec::new(),
            // Preserve both monotonic ballot counter AND monotonic promised ballot across snapshots!
            counter: self.disk.counter,
            promised: self.disk.promised,
            accepted: None,
        };
        self.persist(
            WalDelta::ReplaceImage(state),
            AfterWrite::SnapshotInstalled { from },
            out,
        );
    }

    fn finish_install_snapshot(&mut self, from: NodeId, out: &mut Vec<Action>) {
        self.machine = self.disk.base_machine();
        let displaced = self.round.take().map(|r| r.original);
        out.push(Action::Send {
            to: from,
            message: Message::Sync { slot: self.slot() },
        });
        if let Some(original) = displaced {
            if self.can_vote() {
                self.start(original, 0, out);
            } else {
                out.push(Action::Retry(original));
            }
        }
    }

    fn apply(&mut self, learned_from: Option<NodeId>, out: &mut Vec<Action>) {
        let slot = self.slot() - 1;
        let command = self.disk.log.last().expect("newly persisted slot").clone();
        let prev_cfg_ver = self.machine.config_version();
        let prev_voters = self.machine.config().all_voters();
        let outcome = self.machine.apply(&command);
        if self.machine.config_version() != prev_cfg_ver {
            // Voter configuration changed: require fresh Phase 1 Prepare under the new quorum.
            self.steady_ballot = None;
        }
        let request = self.round.take().map(|r| r.original);
        // A non-Barrier command adopted and learned from a peer has already committed
        // with its exact outcome; re-proposing it would create a duplicate slot (and a
        // spurious Stale rejection for non-idempotent transitions like Claim/Begin/Finish).
        // Barrier still requires a local round so a lagging replica never finishes on a
        // historical Barrier slot before catching up to newer committed entries.
        let local = request.as_ref() == Some(&command)
            && (learned_from.is_none() || !matches!(command, Command::Barrier));
        out.push(Action::Applied {
            slot,
            command: command.clone(),
            outcome,
            local,
        });
        if let Some(to) = learned_from {
            out.push(Action::Send {
                to,
                message: Message::Sync { slot: self.slot() },
            });
        } else {
            // Broadcast Learn to union of previous and new voters so newly added or
            // outgoing voters observe ReconfigureJoint / ReconfigureFinalize promptly.
            let mut targets = prev_voters;
            for node in self.machine.config().all_voters() {
                if !targets.contains(&node) {
                    targets.push(node);
                }
            }
            for to in targets {
                if to != self.worker.node {
                    out.push(Action::Send {
                        to,
                        message: Message::Learn {
                            slot,
                            command: command.clone(),
                        },
                    });
                }
            }
        }
        // Preserve a displaced request across recovery and lagging-prefix replay.
        if let Some(original) = request
            && !local
        {
            if self.can_vote() {
                self.start(original, 0, out);
            } else {
                out.push(Action::Retry(original));
            }
        }
    }
}
