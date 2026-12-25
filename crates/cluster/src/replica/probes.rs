//! Failure detector for workers colocated with the partition's voters.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use super::{QUORUM, Replica};
use crate::{Action, Command, Message, NodeId, Probe, TimerId, Worker};

struct Attempt {
    id: TimerId,
    command: Command,
    misses: BTreeSet<NodeId>,
}

#[derive(Default)]
pub(super) struct Checks {
    candidate: Option<Attempt>,
    // Each voter independently times a ping and reports to the requesting candidate.
    pings: BTreeMap<TimerId, (TimerId, Worker)>,
}

fn send(to: NodeId, probe: Probe) -> Action {
    Action::Send {
        to,
        message: Message::Probe(probe),
    }
}

impl Replica {
    pub(super) fn busy(&self) -> bool {
        self.round.is_some() || self.probes.candidate.is_some()
    }

    fn schedule(&mut self, after: u64, out: &mut Vec<Action>) -> TimerId {
        self.sequence += 1;
        let id = TimerId(self.worker, self.sequence);
        out.push(Action::Schedule { id, after });
        id
    }

    pub(super) fn check_owner(&mut self, command: Command, target: Worker, out: &mut Vec<Action>) {
        if !self.disk.voters.contains(&target.node) {
            out.push(Action::Retry(command));
            return;
        }
        let id = self.schedule(16, out);
        self.probes.candidate = Some(Attempt {
            id,
            command,
            misses: BTreeSet::new(),
        });
        self.broadcast(&Message::Probe(Probe::Check(id, target)), true, out);
    }

    pub(super) fn on_probe(&mut self, from: NodeId, probe: Probe, out: &mut Vec<Action>) {
        match probe {
            Probe::Check(attempt, target)
                if attempt.0.node == from && self.disk.voters.contains(&target.node) =>
            {
                let ping = self.schedule(6, out);
                self.probes.pings.insert(ping, (attempt, target));
                out.push(send(target.node, Probe::Ping(ping, target)));
            }
            Probe::Ping(ping, target) if target == self.worker && ping.0.node == from => {
                out.push(send(from, Probe::Pong(ping)));
            }
            Probe::Pong(ping) => {
                if self
                    .probes
                    .pings
                    .get(&ping)
                    .is_some_and(|(_, target)| target.node == from)
                {
                    self.probes.pings.remove(&ping);
                }
            }
            Probe::Miss(id) => {
                if let Some(attempt) = &mut self.probes.candidate
                    && attempt.id == id
                    && attempt.misses.insert(from)
                    && attempt.misses.len() == QUORUM
                {
                    let attempt = self.probes.candidate.take().expect("active recovery");
                    self.start(attempt.command, 0, out);
                }
            }
            Probe::Check(..) | Probe::Ping(..) => {}
        }
    }

    pub(super) fn probe_timeout(&mut self, id: TimerId, out: &mut Vec<Action>) {
        if let Some((attempt, _)) = self.probes.pings.remove(&id) {
            out.push(send(attempt.0.node, Probe::Miss(attempt)));
        }
        if self
            .probes
            .candidate
            .as_ref()
            .is_some_and(|attempt| attempt.id == id)
        {
            let attempt = self.probes.candidate.take().expect("expired recovery");
            out.push(Action::Retry(attempt.command));
        }
    }
}
