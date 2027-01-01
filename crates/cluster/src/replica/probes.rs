//! Non-blocking liveness failure detector for actor owners.
//!
//! Runs independently of the consensus proposal pipeline so probing a suspected owner
//! for one key never stalls proposals for unrelated keys in the same shard.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use super::Replica;
use crate::{Action, Command, Message, NodeId, Probe, ProposalId, TimerId, Worker};

struct Attempt {
    proposal_id: ProposalId,
    command: Command,
    misses: BTreeSet<NodeId>,
}

#[derive(Default)]
pub(super) struct Checks {
    /// Active recovery probes keyed by attempt timer ID (non-blocking w.r.t. consensus).
    candidates: BTreeMap<TimerId, Attempt>,
    /// Active outbound pings keyed by local ping timer ID -> `(attempt_id, target)`.
    pings: BTreeMap<TimerId, (TimerId, Worker)>,
    /// Deduplication set of active `(attempt_id, target)` pairs to stop duplicate `Check` storms.
    dedup_targets: BTreeSet<(TimerId, Worker)>,
}

fn send(to: NodeId, probe: Probe) -> Action {
    Action::Send {
        to,
        message: Message::Probe(probe),
    }
}

impl Checks {
    pub(super) fn clear(&mut self) {
        self.candidates.clear();
        self.pings.clear();
        self.dedup_targets.clear();
    }

    pub(super) fn pending_pings_len(&self) -> usize {
        self.pings.len()
    }

    pub(super) fn pending_candidates_len(&self) -> usize {
        self.candidates.len()
    }

    pub(super) fn has_proposal(&self, id: ProposalId) -> bool {
        self.candidates
            .values()
            .any(|attempt| attempt.proposal_id == id)
    }
}

impl Replica {
    fn schedule_probe_timer(&mut self, after: u64, out: &mut Vec<Action>) -> TimerId {
        self.sequence = self.sequence.saturating_add(1);
        let id = TimerId(self.worker, self.sequence);
        out.push(Action::Schedule { id, after });
        id
    }

    pub(super) fn check_owner(
        &mut self,
        proposal_id: ProposalId,
        command: Command,
        target: Worker,
        out: &mut Vec<Action>,
    ) {
        if self.probes.candidates.len() >= self.config.max_probe_candidates {
            out.push(Action::Retry(command));
            return;
        }
        let attempt_ticks = self.config.probe_attempt_ticks.max(1);
        let id = self.schedule_probe_timer(attempt_ticks, out);
        self.probes.candidates.insert(
            id,
            Attempt {
                proposal_id,
                command,
                misses: BTreeSet::new(),
            },
        );
        self.broadcast(&Message::Probe(Probe::Check(id, target)), true, out);
    }

    pub(super) fn on_probe(&mut self, from: NodeId, probe: Probe, out: &mut Vec<Action>) {
        match probe {
            Probe::Check(attempt, target) if attempt.0.node == from => {
                if self.probes.pings.len() >= self.config.max_probe_candidates
                    || !self.probes.dedup_targets.insert((attempt, target))
                {
                    return;
                }
                let ping_ticks = self.config.probe_ping_ticks.max(1);
                let ping = self.schedule_probe_timer(ping_ticks, out);
                self.probes.pings.insert(ping, (attempt, target));
                out.push(send(target.node, Probe::Ping(ping, target)));
            }
            Probe::Ping(ping, target) if target == self.worker && ping.0.node == from => {
                out.push(send(from, Probe::Pong(ping)));
            }
            Probe::Pong(ping) => {
                if let Some((attempt, target)) = self.probes.pings.get(&ping).copied()
                    && target.node == from
                {
                    self.probes.pings.remove(&ping);
                    self.probes.dedup_targets.remove(&(attempt, target));
                }
            }
            Probe::Miss(id) => {
                let mut ready_attempt = None;
                if let Some(attempt) = self.probes.candidates.get_mut(&id) {
                    let was_quorum = self.machine.config().is_quorum(&attempt.misses);
                    if attempt.misses.insert(from)
                        && !was_quorum
                        && self.machine.config().is_quorum(&attempt.misses)
                    {
                        ready_attempt = self.probes.candidates.remove(&id);
                    }
                }
                if let Some(attempt) = ready_attempt {
                    self.submit_verified_proposal(
                        attempt.proposal_id,
                        attempt.command,
                        true,
                        0,
                        out,
                    );
                }
            }
            Probe::Check(..) | Probe::Ping(..) => {}
        }
    }

    /// Re-evaluate active recovery probes after a `VoterConfig` transition so a probe that
    /// already holds a quorum under the newly finalized configuration fires immediately.
    pub(super) fn reevaluate_probes_after_reconfig(&mut self, out: &mut Vec<Action>) {
        let ready_ids: Vec<TimerId> = self
            .probes
            .candidates
            .iter()
            .filter(|(_, attempt)| self.machine.config().is_quorum(&attempt.misses))
            .map(|(id, _)| *id)
            .collect();
        for id in ready_ids {
            if let Some(attempt) = self.probes.candidates.remove(&id) {
                if self.can_vote() {
                    self.submit_verified_proposal(
                        attempt.proposal_id,
                        attempt.command,
                        true,
                        0,
                        out,
                    );
                } else {
                    out.push(Action::Retry(attempt.command));
                }
            }
        }
    }

    pub(super) fn probe_timeout(&mut self, id: TimerId, out: &mut Vec<Action>) {
        if let Some((attempt, target)) = self.probes.pings.remove(&id) {
            self.probes.dedup_targets.remove(&(attempt, target));
            out.push(send(attempt.0.node, Probe::Miss(attempt)));
        }
        if let Some(attempt) = self.probes.candidates.remove(&id) {
            out.push(Action::Retry(attempt.command));
        }
    }
}
