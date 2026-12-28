//! Deterministic driver for overlapping groups of voters. All clocks, disks and links live in memory.
//!
//! Packets and writes take one tick. Equal deadlines run in insertion order.
//! A disk write and its completion notification are distinct steps at the same tick.
//! Use [`Network::step`] to crash a voter between them, or [`Network::run`] with
//! a finite budget when a proposer may keep retrying.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::mem;

use crate::{Action, Command, Durable, Event, Message, NodeId, Replica, WalDelta, Worker, WriteId};

/// Zero-based position of a group in [`Network::partitioned`].
pub type ShardId = usize;

struct Host {
    boot: u64,
    disks: BTreeMap<ShardId, Durable>,
    replicas: BTreeMap<ShardId, Replica>,
}

type Deadline = (u64, u64);

#[derive(Clone)]
enum Job {
    Packet(NodeId, NodeId, Message),
    Write(Worker, WriteId, WalDelta),
    Local(Worker, Event),
}

/// All shards share a virtual clock, a packet scheduler and a process per node.
///
/// Methods taking a node ID require a configured voter. Local requests require
/// a running process. Restart a crashed voter explicitly before submitting more.
pub struct Network {
    hosts: BTreeMap<NodeId, Host>,
    isolated: BTreeSet<NodeId>,
    cut: BTreeSet<NodeId>,
    now: u64,
    order: u64,
    queue: BTreeMap<Deadline, (ShardId, Job)>,
    observations: Vec<(ShardId, Worker, Action)>,
    capacity: usize,
    max_attempts: u32,
    entity_scope: bool,
}

impl Network {
    /// Start a connected voting group on boot 1, each with a fresh disk.
    pub fn new(voters: impl Into<Vec<NodeId>>, capacity: usize, max_attempts: u32) -> Self {
        Self::partitioned([voters.into()], capacity, max_attempts)
    }

    /// Start a partition with command IDs scoped to individual entity addresses.
    pub fn for_entities(
        voters: impl Into<Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        Self::bootstrap(
            [voters.into()],
            capacity,
            max_attempts,
            true,
            |node, members| Durable::for_entities(node, members, capacity, max_attempts),
        )
    }

    /// Create a network of voting groups. All replicas on one host share
    /// its boot ID and failure boundary, but each shard has a separate log.
    pub fn partitioned<G>(
        groups: impl IntoIterator<Item = G>,
        capacity: usize,
        max_attempts: u32,
    ) -> Self
    where
        G: Into<Vec<NodeId>>,
    {
        let groups: Vec<Vec<NodeId>> = groups.into_iter().map(Into::into).collect();
        Self::bootstrap(groups, capacity, max_attempts, false, |node, members| {
            Durable::new(node, members, capacity, max_attempts)
        })
    }

    fn bootstrap(
        groups: impl IntoIterator<Item = Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
        entity_scope: bool,
        create_disk: impl Fn(NodeId, Vec<NodeId>) -> Durable,
    ) -> Self {
        let mut hosts = BTreeMap::new();
        for (shard, voters) in groups.into_iter().enumerate() {
            for &node in &voters {
                let host = hosts.entry(node).or_insert_with(|| Host {
                    boot: 1,
                    disks: BTreeMap::new(),
                    replicas: BTreeMap::new(),
                });
                let disk = create_disk(node, voters.clone());
                let replica = Replica::open(
                    Worker {
                        node,
                        boot: host.boot,
                    },
                    disk.clone(),
                );
                host.disks.insert(shard, disk);
                host.replicas.insert(shard, replica);
            }
        }
        Self {
            hosts,
            isolated: BTreeSet::new(),
            cut: BTreeSet::new(),
            now: 0,
            order: 0,
            queue: BTreeMap::new(),
            observations: Vec::new(),
            capacity,
            max_attempts,
            entity_scope,
        }
    }

    /// Add a joining node to `shard` before proposing [`Command::ReconfigureJoint`].
    ///
    /// The joining node starts with an empty disk knowing `seed_voters` and catches up
    /// via `Learn` / `InstallSnapshot` when [`Self::sync`] is triggered.
    pub fn add_joining_node(
        &mut self,
        shard: ShardId,
        node: NodeId,
        seed_voters: impl Into<Vec<NodeId>>,
    ) -> Worker {
        let seed_voters = seed_voters.into();
        let disk = if self.entity_scope {
            Durable::joining_for_entities(node, seed_voters, self.capacity, self.max_attempts)
        } else {
            Durable::joining(node, seed_voters, self.capacity, self.max_attempts)
        };
        let host = self.hosts.entry(node).or_insert_with(|| Host {
            boot: 1,
            disks: BTreeMap::new(),
            replicas: BTreeMap::new(),
        });
        let worker = Worker {
            node,
            boot: host.boot,
        };
        let replica = Replica::open(worker, disk.clone());
        host.disks.insert(shard, disk);
        host.replicas.insert(shard, replica);
        worker
    }

    /// Trigger local consensus-log compaction on `(shard, node)` up to `up_to_slot` inclusive.
    pub fn compact(&mut self, shard: ShardId, node: NodeId, up_to_slot: u64) {
        self.dispatch(shard, node, Event::Compact(up_to_slot));
    }

    /// Current virtual tick.
    #[must_use]
    pub const fn now(&self) -> u64 {
        self.now
    }

    /// Inspect the running process, if any.
    #[must_use]
    pub fn replica(&self, shard: ShardId, node: NodeId) -> Option<&Replica> {
        self.hosts.get(&node)?.replicas.get(&shard)
    }

    /// Inspect the last completed write even if the process has crashed.
    #[must_use]
    pub fn disk(&self, shard: ShardId, node: NodeId) -> &Durable {
        &self.hosts[&node].disks[&shard]
    }

    /// Drain application-visible actions (`Applied`, `Retry` and `Halted`) in execution order.
    pub fn take_observations(&mut self) -> Vec<(ShardId, Worker, Action)> {
        mem::take(&mut self.observations)
    }

    /// Submit a local proposal. The proposer must persist its ballot counter
    /// before the first prepare packets enter the queue.
    pub fn propose(&mut self, shard: ShardId, node: NodeId, command: Command) {
        self.dispatch(shard, node, Event::Propose(command));
    }

    /// Ask a running replica to catch up with its peers.
    pub fn sync(&mut self, shard: ShardId, node: NodeId) {
        self.dispatch(shard, node, Event::Sync);
    }

    /// Drop packets crossing this node's boundary at delivery time, in both directions.
    /// Local loopback, timers and writes continue to work.
    pub fn isolate(&mut self, node: NodeId) {
        assert!(self.hosts.contains_key(&node));
        self.isolated.insert(node);
    }

    /// Replace the current cut. Only packets within the same side can pass.
    /// Individual [`Self::isolate`] restrictions still apply on both sides.
    pub fn split(&mut self, side: &[NodeId]) {
        assert!(side.iter().all(|node| self.hosts.contains_key(node)));
        self.cut = side.iter().copied().collect();
    }

    /// Restore all links. Previously discarded packets stay lost.
    pub fn heal(&mut self) {
        self.isolated.clear();
        self.cut.clear();
    }

    /// Lose the process, its pending writes, completion callbacks and timers.
    /// Packets in transit can still arrive after restart.
    pub fn crash(&mut self, node: NodeId) {
        self.hosts
            .get_mut(&node)
            .expect("configured voter")
            .replicas
            .clear();
        self.queue.retain(|_, (_, job)| match job {
            Job::Packet(..) => true,
            Job::Write(worker, ..) | Job::Local(worker, _) => worker.node != node,
        });
    }

    /// Reopen a crashed voter with a new boot ID and its own durable state.
    /// Call [`Self::sync`] separately to request missing entries.
    pub fn restart(&mut self, node: NodeId) -> Worker {
        let host = self.hosts.get_mut(&node).expect("configured voter");
        assert!(host.replicas.is_empty(), "crash before restart");
        host.boot = host.boot.checked_add(1).expect("boot ID exhausted");
        let worker = Worker {
            node,
            boot: host.boot,
        };
        for (&shard, disk) in &host.disks {
            host.replicas
                .insert(shard, Replica::open(worker, disk.clone()));
        }
        worker
    }

    /// Inspect pending packets in delivery order, including loopback packets.
    pub fn messages(&self) -> impl Iterator<Item = (ShardId, NodeId, NodeId, &Message)> {
        self.queue.values().filter_map(|(shard, job)| match job {
            Job::Packet(from, to, message) => Some((*shard, *from, *to, message)),
            _ => None,
        })
    }

    /// Discard the first queued packet matching `(shard, from, to, message)`.
    pub fn drop_next(
        &mut self,
        matches: impl FnMut(ShardId, NodeId, NodeId, &Message) -> bool,
    ) -> bool {
        self.packet(matches)
            .is_some_and(|key| self.queue.remove(&key).is_some())
    }

    /// Enqueue a second copy of the first matching packet at the same tick.
    pub fn duplicate_next(
        &mut self,
        matches: impl FnMut(ShardId, NodeId, NodeId, &Message) -> bool,
    ) -> bool {
        let Some(key) = self.packet(matches) else {
            return false;
        };
        self.enqueue(key.0, self.queue[&key].clone());
        true
    }

    /// Postpone the first matching queued packet by `ticks`, allowing others to pass it.
    pub fn delay_next(
        &mut self,
        ticks: u64,
        matches: impl FnMut(ShardId, NodeId, NodeId, &Message) -> bool,
    ) -> bool {
        let Some(key) = self.packet(matches) else {
            return false;
        };
        let packet = self.queue.remove(&key).expect("selected packet");
        self.enqueue(key.0.checked_add(ticks).expect("clock exhausted"), packet);
        true
    }

    fn packet(
        &self,
        mut matches: impl FnMut(ShardId, NodeId, NodeId, &Message) -> bool,
    ) -> Option<Deadline> {
        self.queue
            .iter()
            .find_map(|(&key, (shard, job))| match job {
                Job::Packet(from, to, message) if matches(*shard, *from, *to, message) => Some(key),
                _ => None,
            })
    }

    /// Replace the next queued write on this voter with a storage failure.
    pub fn fail_next_write(&mut self, shard: ShardId, node: NodeId) -> bool {
        for (target, job) in self.queue.values_mut() {
            if let Job::Write(worker, id, _) = job
                && *target == shard
                && worker.node == node
            {
                *job = Job::Local(*worker, Event::StorageFailed(*id));
                return true;
            }
        }
        false
    }

    /// Run at most `limit` events and report whether the queue is empty.
    pub fn run(&mut self, limit: usize) -> bool {
        for _ in 0..limit {
            if !self.step() {
                break;
            }
        }
        self.queue.is_empty()
    }

    /// Process events through the target tick inclusive, then stop at that tick.
    pub fn advance(&mut self, ticks: u64) {
        let end = self.now.checked_add(ticks).expect("clock exhausted");
        while self
            .queue
            .first_key_value()
            .is_some_and(|(key, _)| key.0 <= end)
        {
            self.step();
        }
        self.now = end;
    }

    /// Advance to the next event and process it. Return false on an empty queue.
    pub fn step(&mut self) -> bool {
        let Some(((at, _), (shard, job))) = self.queue.pop_first() else {
            return false;
        };
        self.now = at;
        match job {
            Job::Packet(from, to, message) => {
                let connected = from == to
                    || (!self.isolated.contains(&from)
                        && !self.isolated.contains(&to)
                        && self.cut.contains(&from) == self.cut.contains(&to));
                if connected && self.replica(shard, to).is_some() {
                    self.dispatch(shard, to, Event::Received { from, message });
                }
            }
            Job::Write(worker, id, delta) => {
                self.hosts
                    .get_mut(&worker.node)
                    .expect("configured voter")
                    .disks
                    .get_mut(&shard)
                    .expect("configured shard")
                    .apply_delta(delta);
                self.enqueue(at, (shard, Job::Local(worker, Event::Persisted(id))));
            }
            Job::Local(worker, event) => self.dispatch(shard, worker.node, event),
        }
        true
    }

    fn dispatch(&mut self, shard: ShardId, node: NodeId, event: Event) {
        let replica = self
            .hosts
            .get_mut(&node)
            .and_then(|host| host.replicas.get_mut(&shard))
            .expect("running voter");
        let worker = replica.worker();
        for action in replica.step(event) {
            let (after, job) = match action {
                Action::Send { to, message } => (1, Job::Packet(node, to, message)),
                Action::Persist { id, delta } => (1, Job::Write(worker, id, delta)),
                Action::Schedule { id, after } => (after, Job::Local(worker, Event::Timeout(id))),
                Action::Applied { .. } | Action::Retry(_) | Action::Halted => {
                    self.observations.push((shard, worker, action));
                    continue;
                }
            };
            self.enqueue(
                self.now.checked_add(after).expect("clock exhausted"),
                (shard, job),
            );
        }
    }

    fn enqueue(&mut self, at: u64, job: (ShardId, Job)) {
        self.order = self.order.checked_add(1).expect("event ID exhausted");
        self.queue.insert((at, self.order), job);
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Command, Job, Network};

    fn before_first_write() -> Network {
        let mut net = Network::new([1, 2, 3], 8, 2);
        net.propose(0, 1, Command::Barrier);
        for _ in 0..32 {
            if let Some((_, (_, Job::Write(worker, ..)))) = net.queue.first_key_value()
                && worker.node == 2
            {
                return net;
            }
            assert!(net.step());
        }
        panic!("no write scheduled on voter 2");
    }

    #[test]
    fn crash_keeps_only_completed_writes_and_discards_callbacks() {
        for complete in [false, true] {
            let mut net = before_first_write();
            let original = net.disk(0, 2).clone();
            if complete {
                assert!(net.step());
            }
            net.crash(2);
            assert_eq!(net.restart(2).boot, 2);
            assert_eq!(net.disk(0, 2) != &original, complete);
            assert!(!net.queue.values().any(|(_, job)| matches!(job,
                Job::Local(worker, _) | Job::Write(worker, ..) if worker.node == 2
            )));
            assert!(!net.messages().any(|(_, from, _, _)| from == 2));
        }
    }

    #[test]
    fn failed_write_leaves_disk_intact_and_reports_the_stopped_voter() {
        let mut net = before_first_write();
        let original = net.disk(0, 2).clone();
        assert!(net.fail_next_write(0, 2));
        assert!(net.step());
        assert_eq!(net.disk(0, 2), &original);
        assert!(
            net.take_observations()
                .iter()
                .any(|(_, worker, action)| worker.node == 2 && matches!(action, Action::Halted))
        );
    }
}
