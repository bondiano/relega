//! One voter, proposer and learner. Only the current slot can be in flight.

use alloc::collections::{BTreeSet, VecDeque};
use alloc::vec::Vec;

use crate::codec::is_worker_pong;
use crate::{
    Action, Ballot, Command, Durable, Event, Machine, Message, NodeId, TimerId, Worker, WriteId,
};

mod probes;

const QUORUM: usize = 2;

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

    fn promise(&mut self, from: NodeId, accepted: Option<(Ballot, Command)>) -> bool {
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
        if self.replies.len() < QUORUM {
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
}

struct Pending {
    id: WriteId,
    state: Durable,
    after: AfterWrite,
}

/// Protocol state of one process for one fixed group of voters.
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
}

impl Replica {
    /// Replay the durable prefix silently. Running turns remain fenced by the
    /// previous incarnation until a new owner is agreed. Never reuse a boot ID.
    pub fn open(worker: Worker, disk: Durable) -> Self {
        assert_eq!(worker.node, disk.node, "wrong voter's disk");
        let mut machine = Machine::with_scope(disk.capacity, disk.max_attempts, disk.scope);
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
        }
    }

    /// The current process incarnation.
    pub fn worker(&self) -> Worker {
        self.worker
    }

    /// Local applied state. It may lag the quorum until a barrier succeeds.
    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Confirmed local prefix. Unacknowledged writes are invisible.
    pub fn log(&self) -> &[Command] {
        self.disk.log()
    }

    fn slot(&self) -> u64 {
        self.log().len() as u64 + 1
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
                self.disk = pending.state;
                match pending.after {
                    AfterWrite::Start => self.transmit(&mut out),
                    AfterWrite::Reply(to, message) => out.push(Action::Send { to, message }),
                    AfterWrite::Chosen { learned_from } => self.apply(learned_from, &mut out),
                }
            }
            Event::Propose(command) if self.busy() => {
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

    fn handle(&mut self, event: Event, out: &mut Vec<Action>) {
        match event {
            Event::Propose(command) if self.busy() => out.push(Action::Retry(command)),
            Event::Propose(command @ Command::Recover { owner, .. }) => {
                self.check_owner(command, owner.worker, out);
            }
            Event::Propose(command) => self.start(command, 0, out),
            Event::Timeout(id) => {
                self.probe_timeout(id, out);
                self.timeout(id, out);
            }
            Event::Received { from, message }
                if self.disk.voters.contains(&from) || is_worker_pong(&message) =>
            {
                self.receive(from, message, out);
            }
            Event::Sync => self.broadcast(&Message::Sync { slot: self.slot() }, false, out),
            Event::Received { .. } | Event::Persisted(_) | Event::StorageFailed(_) => {}
        }
    }

    fn persist(&mut self, state: Durable, after: AfterWrite, out: &mut Vec<Action>) {
        debug_assert!(self.pending.is_none());
        self.sequence += 1;
        let id = WriteId(self.worker, self.sequence);
        self.pending = Some(Pending {
            id,
            state: state.clone(),
            after,
        });
        out.push(Action::Persist { id, state });
    }

    fn broadcast(&self, message: &Message, loopback: bool, out: &mut Vec<Action>) {
        for to in self.disk.voters {
            if loopback || to != self.worker.node {
                out.push(Action::Send {
                    to,
                    message: message.clone(),
                });
            }
        }
    }

    fn start(&mut self, original: Command, floor: u64, out: &mut Vec<Action>) {
        let mut state = self.disk.clone();
        let seen = state.promised.map_or(0, |b| b.counter);
        state.counter = state
            .counter
            .max(floor)
            .max(seen)
            .checked_add(1)
            .expect("ballot exhausted");
        let ballot = Ballot {
            counter: state.counter,
            node: self.worker.node,
        };
        state.promised = Some(ballot);
        self.round = Some(Round {
            original,
            ballot,
            phase: Phase::Preparing { highest: None },
            replies: BTreeSet::new(),
            timer: TimerId(self.worker, 0),
            rejected_by: None,
        });
        self.persist(state, AfterWrite::Start, out);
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
        let rank = self
            .disk
            .voters
            .iter()
            .position(|&n| n == self.worker.node)
            .expect("voter");
        out.push(Action::Schedule {
            id,
            after: 16 + 8 * rank as u64,
        });
    }

    fn timeout(&mut self, id: TimerId, out: &mut Vec<Action>) {
        let Some(round) = self.round.as_ref().filter(|r| r.timer == id) else {
            return;
        };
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
                    && round.promise(from, accepted)
                {
                    self.transmit(out);
                }
            }
            Message::Accepted { ballot, .. } => {
                if let Some(round) = &mut self.round
                    && round.ballot == ballot
                    && let Phase::Voting(command) = &round.phase
                    && round.replies.insert(from)
                    && round.replies.len() == QUORUM
                {
                    let chosen = command.clone();
                    self.record(chosen, None, out);
                }
            }
            Message::Reject {
                ballot, promised, ..
            } => {
                if let Some(round) = &mut self.round
                    && round.ballot == ballot
                    && promised > ballot
                {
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
            let index = usize::try_from(slot - 1).expect("inside log");
            Message::Learn {
                slot,
                command: self.log()[index].clone(),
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
        if ballot.node != from {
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
        let mut state = self.disk.clone();
        state.promised = Some(ballot);
        let reply = if let Some(command) = value {
            if let Some((prior, previous)) = &state.accepted
                && *prior == ballot
                && *previous != command
            {
                return;
            }
            state.accepted = Some((ballot, command));
            Message::Accepted { slot, ballot }
        } else {
            Message::Promise {
                slot,
                ballot,
                accepted: state.accepted.clone(),
            }
        };
        if state == self.disk {
            out.push(Action::Send {
                to: from,
                message: reply,
            });
        } else {
            self.persist(state, AfterWrite::Reply(from, reply), out);
        }
    }

    fn record(&mut self, command: Command, learned_from: Option<NodeId>, out: &mut Vec<Action>) {
        let mut state = self.disk.clone();
        state.log.push(command);
        state.promised = None;
        state.accepted = None;
        self.persist(state, AfterWrite::Chosen { learned_from }, out);
    }

    fn apply(&mut self, learned_from: Option<NodeId>, out: &mut Vec<Action>) {
        let slot = self.slot() - 1;
        let command = self.disk.log.last().expect("newly persisted slot").clone();
        let outcome = self.machine.apply(&command);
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
            self.broadcast(&Message::Learn { slot, command }, false, out);
        }
        // Preserve a displaced request across recovery and lagging-prefix replay.
        if let Some(original) = request
            && !local
        {
            self.start(original, 0, out);
        }
    }
}
