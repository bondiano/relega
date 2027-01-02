//! Deterministic driver for overlapping groups of voters. All clocks, disks and links live in memory.
//!
//! Supports directional asymmetric link cuts (`block_link`), per-link latency, per-node
//! storage latency & write failures, VM/GC pauses (`freeze` / `unfreeze`), independent
//! per-node clock offsets, quorum `ReadIndex` driving, and crashes.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

use crate::codec::{
    CodecError, DEFAULT_MAX_BYTES, decode_durable, decode_message, decode_wal_frame,
    encode_durable, encode_message, encode_wal_frame,
};
use crate::{
    Action, Command, Durable, Event, Message, NodeId, ReadId, Replica, ReplicaConfig, WalDelta,
    Worker, WriteId,
};

/// Zero-based position of a group in [`Network::partitioned`].
pub type ShardId = usize;

struct Host {
    boot: u64,
    frozen_until: u64,
    clock_offset: i64,
    clock_drift_ppm: i64,
    write_delay: u64,
    disks: BTreeMap<ShardId, Durable>,
    snap_bytes: BTreeMap<ShardId, Vec<u8>>,
    wal_bytes: BTreeMap<ShardId, Vec<u8>>,
    replicas: BTreeMap<ShardId, Replica>,
}

type Deadline = (u64, u64);

#[derive(Clone)]
enum Job {
    Packet(NodeId, NodeId, Message),
    // WriteId already identifies the worker. Keep the queue entry compact on Xtensa.
    Write(WriteId, WalDelta),
    Local(Worker, Event),
}

/// All shards share a deterministic discrete-event scheduler with optional directional
/// partitions, per-link latency, per-host disk latency, VM freezes, and clock skew.
pub struct Network {
    hosts: BTreeMap<NodeId, Host>,
    isolated: BTreeSet<NodeId>,
    cut: BTreeSet<NodeId>,
    blocked_links: BTreeSet<(NodeId, NodeId)>,
    link_delays: BTreeMap<(NodeId, NodeId), u64>,
    now: u64,
    order: u64,
    queue: BTreeMap<Deadline, (ShardId, Job)>,
    observations: Vec<(ShardId, Worker, Action)>,
    capacity: usize,
    max_attempts: u32,
    entity_scope: bool,
    replica_config: ReplicaConfig,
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
            ReplicaConfig::default(),
            |node, members| Durable::for_entities(node, members, capacity, max_attempts),
        )
    }

    /// Start an entity partition with explicit [`ReplicaConfig`] (pipeline window, retries, probes).
    pub fn for_entities_with_config(
        voters: impl Into<Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
        replica_config: ReplicaConfig,
    ) -> Self {
        Self::bootstrap(
            [voters.into()],
            capacity,
            max_attempts,
            true,
            replica_config,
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
        Self::bootstrap(
            groups,
            capacity,
            max_attempts,
            false,
            ReplicaConfig::default(),
            |node, members| Durable::new(node, members, capacity, max_attempts),
        )
    }

    /// Create a multi-shard entity-scoped network with explicit [`ReplicaConfig`].
    pub fn partitioned_for_entities_with_config<G>(
        groups: impl IntoIterator<Item = G>,
        capacity: usize,
        max_attempts: u32,
        replica_config: ReplicaConfig,
    ) -> Self
    where
        G: Into<Vec<NodeId>>,
    {
        let groups: Vec<Vec<NodeId>> = groups.into_iter().map(Into::into).collect();
        Self::bootstrap(
            groups,
            capacity,
            max_attempts,
            true,
            replica_config,
            |node, members| Durable::for_entities(node, members, capacity, max_attempts),
        )
    }

    fn bootstrap(
        groups: impl IntoIterator<Item = Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
        entity_scope: bool,
        replica_config: ReplicaConfig,
        create_disk: impl Fn(NodeId, Vec<NodeId>) -> Durable,
    ) -> Self {
        let mut hosts = BTreeMap::new();
        for (shard, voters) in groups.into_iter().enumerate() {
            for &node in &voters {
                let host = hosts.entry(node).or_insert_with(|| Host {
                    boot: 1,
                    frozen_until: 0,
                    clock_offset: 0,
                    clock_drift_ppm: 0,
                    write_delay: 1,
                    disks: BTreeMap::new(),
                    snap_bytes: BTreeMap::new(),
                    wal_bytes: BTreeMap::new(),
                    replicas: BTreeMap::new(),
                });
                let disk = create_disk(node, voters.clone());
                let replica = Replica::open_with_config(
                    Worker {
                        node,
                        boot: host.boot,
                    },
                    disk.clone(),
                    replica_config,
                );
                host.snap_bytes.insert(shard, encode_durable(&disk));
                host.wal_bytes.insert(shard, Vec::new());
                host.disks.insert(shard, disk);
                host.replicas.insert(shard, replica);
            }
        }
        Self {
            hosts,
            isolated: BTreeSet::new(),
            cut: BTreeSet::new(),
            blocked_links: BTreeSet::new(),
            link_delays: BTreeMap::new(),
            now: 0,
            order: 0,
            queue: BTreeMap::new(),
            observations: Vec::new(),
            capacity,
            max_attempts,
            entity_scope,
            replica_config,
        }
    }

    /// Add a joining node to `shard` before proposing [`Command::ReconfigureJoint`].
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
            frozen_until: 0,
            clock_offset: 0,
            clock_drift_ppm: 0,
            write_delay: 1,
            disks: BTreeMap::new(),
            snap_bytes: BTreeMap::new(),
            wal_bytes: BTreeMap::new(),
            replicas: BTreeMap::new(),
        });
        let worker = Worker {
            node,
            boot: host.boot,
        };
        let replica = Replica::open_with_config(worker, disk.clone(), self.replica_config);
        host.snap_bytes.insert(shard, encode_durable(&disk));
        host.wal_bytes.insert(shard, Vec::new());
        host.disks.insert(shard, disk);
        host.replicas.insert(shard, replica);
        worker
    }

    /// Trigger local consensus-log compaction on `(shard, node)` up to `up_to_slot` inclusive.
    pub fn compact(&mut self, shard: ShardId, node: NodeId, up_to_slot: u64) {
        self.dispatch(shard, node, Event::Compact(up_to_slot));
    }

    /// Request a linearizable `ReadIndex` barrier on `(shard, node)`.
    pub fn read_index(&mut self, shard: ShardId, node: NodeId, read_id: ReadId) {
        self.dispatch(shard, node, Event::ReadIndex(read_id));
    }

    /// Initiate advisory leadership transfer from `node` to `target` on `shard`.
    pub fn transfer_leadership(&mut self, shard: ShardId, node: NodeId, target: NodeId) {
        self.dispatch(shard, node, Event::TransferLeadership(target));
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

    /// Drain application-visible actions (`Applied`, `ReadReady`, `Retry` and `Halted`).
    pub fn take_observations(&mut self) -> Vec<(ShardId, Worker, Action)> {
        mem::take(&mut self.observations)
    }

    /// Submit a local proposal.
    pub fn propose(&mut self, shard: ShardId, node: NodeId, command: Command) {
        self.dispatch(shard, node, Event::Propose(command));
    }

    /// Ask a running replica to catch up with its peers.
    pub fn sync(&mut self, shard: ShardId, node: NodeId) {
        self.dispatch(shard, node, Event::Sync);
    }

    /// Drop packets crossing this node's boundary at delivery time, in both directions.
    pub fn isolate(&mut self, node: NodeId) {
        assert!(self.hosts.contains_key(&node));
        self.isolated.insert(node);
    }

    /// Block directional link `from -> to` (asymmetric gray failure!).
    pub fn block_link(&mut self, from: NodeId, to: NodeId) {
        self.blocked_links.insert((from, to));
    }

    /// Restore directional link `from -> to`.
    pub fn unblock_link(&mut self, from: NodeId, to: NodeId) {
        self.blocked_links.remove(&(from, to));
    }

    /// Configure sustained latency (in ticks, `>= 1`) on directional link `from -> to`.
    pub fn set_link_delay(&mut self, from: NodeId, to: NodeId, ticks: u64) {
        self.link_delays.insert((from, to), ticks.max(1));
    }

    /// Configure per-host disk write latency in ticks (`>= 1`) to simulate slow `fsync`.
    pub fn set_write_delay(&mut self, node: NodeId, ticks: u64) {
        if let Some(host) = self.hosts.get_mut(&node) {
            host.write_delay = ticks.max(1);
        }
    }

    /// Freeze a host until `self.now + ticks` (simulating a stop-the-world GC / VM pause).
    pub fn freeze(&mut self, node: NodeId, ticks: u64) {
        if let Some(host) = self.hosts.get_mut(&node) {
            host.frozen_until = self.now.saturating_add(ticks);
        }
    }

    /// Configure per-host signed clock offset in ticks for driver clock-skew testing.
    pub fn set_clock_offset(&mut self, node: NodeId, offset: i64) {
        if let Some(host) = self.hosts.get_mut(&node) {
            host.clock_offset = offset;
        }
    }

    /// Configure per-host continuous clock drift in parts-per-million (e.g. `150_000` = `+15%`,
    /// `-150_000` = `-15%`) relative to simulation ticks.
    pub fn set_clock_drift_ppm(&mut self, node: NodeId, drift_ppm: i64) {
        if let Some(host) = self.hosts.get_mut(&node) {
            host.clock_drift_ppm = drift_ppm.clamp(-500_000, 500_000);
        }
    }

    /// Apply a sudden signed clock jump (`delta` ticks) on `node`.
    pub fn jump_clock(&mut self, node: NodeId, delta: i64) {
        if let Some(host) = self.hosts.get_mut(&node) {
            host.clock_offset = host.clock_offset.saturating_add(delta);
        }
    }

    /// Simulate a crash strictly between atomic `.snap` replacement and `.wal` truncation
    /// on `(shard, node)`: persists the encoded `ReplaceImage` snapshot without truncating
    /// the binary `.wal` buffer, then crashes before `Event::Persisted`.
    pub fn crash_between_snap_and_wal(&mut self, shard: ShardId, node: NodeId) -> bool {
        let pending_snap = self
            .queue
            .iter()
            .find_map(|(&key, (target, job))| match job {
                Job::Write(WriteId(worker, _), delta @ WalDelta::ReplaceImage(_))
                    if *target == shard && worker.node == node =>
                {
                    Some((key, delta.clone()))
                }
                _ => None,
            });
        if let Some((_, delta)) = pending_snap {
            if let Some(host) = self.hosts.get_mut(&node)
                && let Some(disk) = host.disks.get_mut(&shard)
            {
                disk.apply_delta(delta);
                host.snap_bytes.insert(shard, encode_durable(disk));
            }
            self.crash(node);
            true
        } else {
            false
        }
    }

    /// Simulate a byte-torn WAL tail by writing only a truncated/zero-filled half-frame of the
    /// earliest uncommitted `Job::Write` into the binary WAL buffer and crashing the host.
    pub fn crash_with_torn_wal_tail(&mut self, shard: ShardId, node: NodeId) -> bool {
        let pending_delta = self.queue.values().find_map(|(target, job)| match job {
            Job::Write(WriteId(worker, _), delta) if *target == shard && worker.node == node => {
                Some(delta.clone())
            }
            _ => None,
        });
        if let Some(delta) = pending_delta {
            let mut frame = encode_wal_frame(&delta);
            let half = (frame.len() / 2).max(1);
            frame.truncate(half);
            if let Some(wal) = self
                .hosts
                .get_mut(&node)
                .and_then(|h| h.wal_bytes.get_mut(&shard))
            {
                wal.extend_from_slice(&frame);
            }
            self.crash(node);
            true
        } else {
            false
        }
    }

    /// Simulate a 1-bit storage flip on the tail WAL frame of `(shard, node)`, verify CRC32
    /// rejection (`decode_wal_frame` returns `Err`), append the corrupt frame, and crash.
    pub fn crash_with_wal_tail_bitflip(&mut self, shard: ShardId, node: NodeId) -> bool {
        let pending_delta = self.queue.values().find_map(|(target, job)| match job {
            Job::Write(WriteId(worker, _), delta) if *target == shard && worker.node == node => {
                Some(delta.clone())
            }
            _ => None,
        });
        if let Some(delta) = pending_delta {
            let mut frame = encode_wal_frame(&delta);
            let flip_idx = frame.len() / 2;
            frame[flip_idx] ^= 0x40;
            assert!(
                decode_wal_frame(&frame, DEFAULT_MAX_BYTES).is_err(),
                "bitflip in WAL frame must fail CRC32/framing validation"
            );
            if let Some(wal) = self
                .hosts
                .get_mut(&node)
                .and_then(|h| h.wal_bytes.get_mut(&shard))
            {
                wal.extend_from_slice(&frame);
            }
            self.crash(node);
            true
        } else {
            false
        }
    }

    /// Replace a crashed voter's disk image (simulating fresh-disk replacement before restart).
    pub fn replace_disk(&mut self, shard: ShardId, node: NodeId, disk: Durable) {
        let host = self.hosts.get_mut(&node).expect("configured voter");
        assert!(
            !host.replicas.contains_key(&shard),
            "crash voter before replacing disk"
        );
        host.snap_bytes.insert(shard, encode_durable(&disk));
        host.wal_bytes.insert(shard, Vec::new());
        host.disks.insert(shard, disk);
    }

    /// Replace the current cut. Only packets within the same side can pass.
    pub fn split(&mut self, side: &[NodeId]) {
        assert!(side.iter().all(|node| self.hosts.contains_key(node)));
        self.cut = side.iter().copied().collect();
    }

    /// Restore all links, cuts, directional blocks, and freezes.
    pub fn heal(&mut self) {
        self.isolated.clear();
        self.cut.clear();
        self.blocked_links.clear();
        for host in self.hosts.values_mut() {
            host.frozen_until = 0;
        }
    }

    /// Lose the process, its pending writes, completion callbacks and timers.
    pub fn crash(&mut self, node: NodeId) {
        self.hosts
            .get_mut(&node)
            .expect("configured voter")
            .replicas
            .clear();
        self.queue.retain(|_, (_, job)| match job {
            Job::Packet(..) => true,
            Job::Write(WriteId(worker, _), _) | Job::Local(worker, _) => worker.node != node,
        });
    }

    /// Reopen a crashed voter with a new boot ID by decoding its binary `.snap` + `.wal`
    /// buffers (discarding torn/corrupt WAL tails while verifying exact CRC32 recovery).
    pub fn restart(&mut self, node: NodeId) -> Worker {
        let host = self.hosts.get_mut(&node).expect("configured voter");
        assert!(host.replicas.is_empty(), "crash before restart");
        host.boot = host.boot.checked_add(1).expect("boot ID exhausted");
        host.frozen_until = 0;
        let worker = Worker {
            node,
            boot: host.boot,
        };
        let shard_ids: Vec<ShardId> = host.disks.keys().copied().collect();
        for shard in shard_ids {
            let snap = host
                .snap_bytes
                .get(&shard)
                .expect("encoded durable snapshot");
            let mut recovered =
                decode_durable(snap, DEFAULT_MAX_BYTES).expect("valid encoded snapshot");
            if let Some(wal) = host.wal_bytes.get_mut(&shard) {
                let mut offset = 0_usize;
                while offset < wal.len() {
                    match decode_wal_frame(&wal[offset..], DEFAULT_MAX_BYTES) {
                        Ok((delta, consumed)) => {
                            recovered.apply_delta(delta);
                            offset += consumed;
                        }
                        Err(
                            CodecError::Truncated
                            | CodecError::ChecksumMismatch
                            | CodecError::InvalidMagic
                            | CodecError::InvalidTag(_)
                            | CodecError::UnsupportedVersion(_)
                            | CodecError::Oversized
                            | CodecError::InvalidMembership
                            | CodecError::InvalidUtf8
                            | CodecError::TrailingBytes,
                        ) => {
                            // Truncate torn/corrupt uncommitted WAL tail back to last valid frame.
                            wal.truncate(offset);
                            break;
                        }
                    }
                }
            }
            assert_eq!(
                &recovered, &host.disks[&shard],
                "binary .snap+.wal codec replay diverged from in-memory Durable on shard {shard} node {node}"
            );
            host.disks.insert(shard, recovered.clone());
            host.replicas.insert(
                shard,
                Replica::open_with_config(worker, recovered, self.replica_config),
            );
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
            if let Job::Write(id, _) = job
                && *target == shard
                && id.0.node == node
            {
                *job = Job::Local(id.0, Event::StorageFailed(*id));
                return true;
            }
        }
        false
    }

    /// Delay the next queued write on `(shard, node)` by `ticks`.
    pub fn delay_next_write(&mut self, shard: ShardId, node: NodeId, ticks: u64) -> bool {
        let found = self
            .queue
            .iter()
            .find_map(|(&key, (target, job))| match job {
                Job::Write(WriteId(worker, _), _) if *target == shard && worker.node == node => {
                    Some(key)
                }
                _ => None,
            });
        let Some(key) = found else {
            return false;
        };
        let entry = self.queue.remove(&key).expect("selected write");
        self.enqueue(key.0.checked_add(ticks).expect("clock exhausted"), entry);
        true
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

    fn host_clock(&self, node: NodeId) -> u64 {
        let (offset, drift_ppm) = self
            .hosts
            .get(&node)
            .map_or((0, 0), |h| (h.clock_offset, h.clock_drift_ppm));
        let now_i128 = i128::from(self.now);
        let drifted = now_i128 + (now_i128 * i128::from(drift_ppm)) / 1_000_000;
        let adjusted = drifted.saturating_add(i128::from(offset));
        if adjusted <= 0 {
            0
        } else {
            u64::try_from(adjusted).unwrap_or(u64::MAX)
        }
    }

    /// Advance to the next event and process it. Return false on an empty queue.
    pub fn step(&mut self) -> bool {
        let Some(((at, _), (shard, job))) = self.queue.pop_first() else {
            return false;
        };
        self.now = at;
        match job {
            Job::Packet(from, to, message) => {
                if let Some(host) = self.hosts.get(&to)
                    && host.frozen_until > self.now
                {
                    let wake = host.frozen_until;
                    self.enqueue(wake, (shard, Job::Packet(from, to, message)));
                    return true;
                }
                let connected = from == to
                    || (!self.isolated.contains(&from)
                        && !self.isolated.contains(&to)
                        && !self.blocked_links.contains(&(from, to))
                        && self.cut.contains(&from) == self.cut.contains(&to));
                if connected && self.replica(shard, to).is_some() {
                    self.dispatch(shard, to, Event::Received { from, message });
                }
            }
            Job::Write(id @ WriteId(worker, _), delta) => {
                if let Some(host) = self.hosts.get(&worker.node)
                    && host.frozen_until > self.now
                {
                    let wake = host.frozen_until;
                    self.enqueue(wake, (shard, Job::Write(id, delta)));
                    return true;
                }
                let host = self.hosts.get_mut(&worker.node).expect("configured voter");
                let is_replace = matches!(delta, WalDelta::ReplaceImage(_));
                if !is_replace {
                    host.wal_bytes
                        .entry(shard)
                        .or_default()
                        .extend_from_slice(&encode_wal_frame(&delta));
                }
                let disk = host.disks.get_mut(&shard).expect("configured shard");
                disk.apply_delta(delta);
                if is_replace {
                    host.snap_bytes.insert(shard, encode_durable(disk));
                    if let Some(wal) = host.wal_bytes.get_mut(&shard) {
                        wal.clear();
                    }
                }
                self.enqueue(at, (shard, Job::Local(worker, Event::Persisted(id))));
            }
            Job::Local(worker, event) => {
                if let Some(host) = self.hosts.get(&worker.node)
                    && host.frozen_until > self.now
                {
                    let wake = host.frozen_until;
                    self.enqueue(wake, (shard, Job::Local(worker, event)));
                    return true;
                }
                if self.replica(shard, worker.node).is_some() {
                    self.dispatch(shard, worker.node, event);
                }
            }
        }
        true
    }

    fn dispatch(&mut self, shard: ShardId, node: NodeId, event: Event) {
        let local_tick = self.host_clock(node);
        let write_delay = self.hosts.get(&node).map_or(1, |h| h.write_delay);
        let replica = self
            .hosts
            .get_mut(&node)
            .and_then(|host| host.replicas.get_mut(&shard))
            .expect("running voter");
        let worker = replica.worker();
        let mut actions = Vec::new();
        if self.replica_config.leader_lease_ticks.is_some() {
            actions.extend(replica.step(Event::Tick(local_tick)));
        }
        actions.extend(replica.step(event));
        for action in actions {
            let (after, job) = match action {
                Action::Send { to, message } => {
                    // Round-trip every packet through the real binary CRC32 wire codec!
                    let encoded = encode_message(&message);
                    let decoded = decode_message(&encoded, DEFAULT_MAX_BYTES)
                        .expect("sim packet binary codec round-trip");
                    let delay = if to == node {
                        1
                    } else {
                        self.link_delays.get(&(node, to)).copied().unwrap_or(1)
                    };
                    (delay, Job::Packet(node, to, decoded))
                }
                Action::Persist { id, delta } => (write_delay, Job::Write(id, delta)),
                Action::Schedule { id, after } => (after, Job::Local(worker, Event::Timeout(id))),
                Action::Applied { .. }
                | Action::ReadReady { .. }
                | Action::SnapshotInstalled { .. }
                | Action::LeadershipTransferred { .. }
                | Action::Retry(_)
                | Action::Halted => {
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

// ---------------------------------------------------------------------------
// X09: Seeded application-level failure simulator (`#![no_std]` + `alloc`)
// ---------------------------------------------------------------------------

/// Deterministic 64-bit simulation seed driving reproducible fault injection (`X09`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AppSimSeed(pub u64);

impl AppSimSeed {
    /// Format a canonical hex seed token (`0x0123456789abcdef`).
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("0x{:016x}", self.0)
    }

    /// Format a copy-pasteable `cargo test` rerun command pinning this exact seed.
    #[must_use]
    pub fn rerun_command(self, test_filter: &str) -> String {
        format!(
            "RELEGA_SIM_SEED={} cargo test {test_filter} -- --nocapture",
            self.to_hex()
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    const fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const fn next_bps(&mut self) -> u16 {
        (self.next_u64() % 10_000) as u16
    }

    const fn next_inclusive(&mut self, min: u64, max: u64) -> u64 {
        if max <= min {
            return min;
        }
        let span = max - min;
        if span == u64::MAX {
            return self.next_u64();
        }
        min + (self.next_u64() % (span + 1))
    }
}

/// Fault injection probabilities and delay bounds for [`SeededAppSimulator`] (`X09`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppFaultSchedule {
    /// Basis points (`0..=10_000`) probability that a submitted request is delivered twice
    /// with independent seeded jitter.
    pub duplicate_bps: u16,
    /// Basis points (`0..=10_000`) probability that the handler's reply is lost in transit
    /// after execution (creating an ambiguous outcome for the caller).
    pub drop_reply_bps: u16,
    /// Minimum delivery delay in logical milliseconds.
    pub min_delay_ms: u64,
    /// Maximum delivery delay in logical milliseconds.
    pub max_delay_ms: u64,
}

impl Default for AppFaultSchedule {
    fn default() -> Self {
        Self {
            duplicate_bps: 0,
            drop_reply_bps: 0,
            min_delay_ms: 1,
            max_delay_ms: 1,
        }
    }
}

/// One scheduled delivery delivered to an application handler inside [`SeededAppSimulator`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDelivery<Req> {
    /// Monotonic delivery sequence number assigned by the simulator.
    pub delivery_seq: u64,
    /// Caller-supplied logical command ID (identical across injected duplicates).
    pub command_id: u64,
    /// Originating node ID.
    pub from_node: NodeId,
    /// Target owner node ID.
    pub to_node: NodeId,
    /// Logical clock timestamp (ms) at delivery time.
    pub clock_ms: u64,
    /// `true` when this delivery is an injected duplicate of an earlier submission.
    pub is_duplicate: bool,
    /// Application command payload.
    pub payload: Req,
}

/// Observed outcome of one simulated delivery (`X09`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppReplyOutcome<Rep> {
    /// Handler ran and its reply reached the caller.
    Delivered(Rep),
    /// Handler ran on the owner node, but the reply packet was dropped before reaching the caller.
    DroppedReply {
        /// Actual authoritative reply produced on the owner node before the wire drop.
        actual: Rep,
    },
    /// Delivery was blocked by an active node partition or directional link cut (handler did not run).
    Partitioned,
}

/// Trace entry recorded for every processed delivery in [`AppSimReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSimDecisionRecord<Req, Rep> {
    /// Exact delivery metadata and payload.
    pub delivery: AppDelivery<Req>,
    /// Observed outcome (delivered, dropped reply, or partitioned).
    pub outcome: AppReplyOutcome<Rep>,
}

/// Deterministic execution report emitted by [`SeededAppSimulator::drain_with`] (`X09`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSimReport<Req, Rep> {
    /// Seed that produced this exact execution trace.
    pub seed: AppSimSeed,
    /// Final logical clock timestamp (ms).
    pub final_clock_ms: u64,
    /// Ordered trace of every processed delivery and decision outcome.
    pub records: Vec<AppSimDecisionRecord<Req, Rep>>,
    /// Count of injected duplicate deliveries executed.
    pub duplicates_injected: usize,
    /// Count of replies dropped in transit after handler execution.
    pub replies_dropped: usize,
    /// Count of deliveries blocked by network partitions.
    pub partitioned_drops: usize,
}

impl<Req, Rep> AppSimReport<Req, Rep> {
    /// Format a reproducible rerun command with the exact seed for diagnostics and CI failure output.
    #[must_use]
    pub fn rerun_command(&self, test_filter: &str) -> String {
        self.seed.rerun_command(test_filter)
    }
}

#[derive(Clone, Debug)]
struct QueuedDelivery<Req> {
    command_id: u64,
    from_node: NodeId,
    to_node: NodeId,
    is_duplicate: bool,
    payload: Req,
}

/// Seeded discrete-event simulator for application-level failure scenarios (`X09`):
/// controls logical clocks, node partitions, directional link cuts, duplicate deliveries,
/// jittered message delays, and dropped replies with 100% deterministic replay for a given seed.
pub struct SeededAppSimulator<Req> {
    seed: AppSimSeed,
    rng: SplitMix64,
    schedule: AppFaultSchedule,
    now_ms: u64,
    next_order: u64,
    next_delivery_seq: u64,
    partitioned_nodes: BTreeSet<NodeId>,
    blocked_links: BTreeSet<(NodeId, NodeId)>,
    queue: BTreeMap<(u64, u64), QueuedDelivery<Req>>,
}

impl<Req: Clone> SeededAppSimulator<Req> {
    /// Construct a new simulator starting at `start_clock_ms` with `seed` and `schedule`.
    #[must_use]
    pub const fn new(seed: AppSimSeed, start_clock_ms: u64, schedule: AppFaultSchedule) -> Self {
        Self {
            seed,
            rng: SplitMix64::new(seed.0),
            schedule,
            now_ms: start_clock_ms,
            next_order: 0,
            next_delivery_seq: 0,
            partitioned_nodes: BTreeSet::new(),
            blocked_links: BTreeSet::new(),
            queue: BTreeMap::new(),
        }
    }

    /// Return the simulation seed.
    #[must_use]
    pub const fn seed(&self) -> AppSimSeed {
        self.seed
    }

    /// Current deterministic logical clock in milliseconds.
    #[must_use]
    pub const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// Advance the logical clock by `delta_ms`.
    pub const fn advance_clock_ms(&mut self, delta_ms: u64) -> u64 {
        self.now_ms = self.now_ms.saturating_add(delta_ms);
        self.now_ms
    }

    /// Isolate `node` from all peers until [`Self::heal_node`] is called.
    pub fn partition_node(&mut self, node: NodeId) {
        self.partitioned_nodes.insert(node);
    }

    /// Heal isolation of `node`.
    pub fn heal_node(&mut self, node: NodeId) {
        self.partitioned_nodes.remove(&node);
    }

    /// Cut directional traffic `from -> to` until [`Self::unblock_link`] is called.
    pub fn block_link(&mut self, from: NodeId, to: NodeId) {
        self.blocked_links.insert((from, to));
    }

    /// Restore directional traffic `from -> to`.
    pub fn unblock_link(&mut self, from: NodeId, to: NodeId) {
        self.blocked_links.remove(&(from, to));
    }

    /// Enqueue a request from `from_node` to `to_node` with seeded delay and optional duplicate.
    pub fn submit(&mut self, from_node: NodeId, to_node: NodeId, command_id: u64, payload: Req) {
        let delay = self
            .rng
            .next_inclusive(self.schedule.min_delay_ms, self.schedule.max_delay_ms);
        let at = self.now_ms.saturating_add(delay);
        self.enqueue_item(
            at,
            QueuedDelivery {
                command_id,
                from_node,
                to_node,
                is_duplicate: false,
                payload: payload.clone(),
            },
        );
        if self.rng.next_bps() < self.schedule.duplicate_bps {
            let dup_delay = self
                .rng
                .next_inclusive(self.schedule.min_delay_ms, self.schedule.max_delay_ms);
            let dup_at = self.now_ms.saturating_add(dup_delay);
            self.enqueue_item(
                dup_at,
                QueuedDelivery {
                    command_id,
                    from_node,
                    to_node,
                    is_duplicate: true,
                    payload,
                },
            );
        }
    }

    /// Enqueue a request scheduled for an exact future timestamp `deliver_at_ms` (e.g. a timer).
    pub fn schedule_at(
        &mut self,
        deliver_at_ms: u64,
        from_node: NodeId,
        to_node: NodeId,
        command_id: u64,
        payload: Req,
    ) {
        let at = deliver_at_ms.max(self.now_ms);
        self.enqueue_item(
            at,
            QueuedDelivery {
                command_id,
                from_node,
                to_node,
                is_duplicate: false,
                payload,
            },
        );
    }

    /// Drain all currently queued events in deterministic `(timestamp, order)` sequence,
    /// invoking `handler` for every non-partitioned delivery and recording every decision.
    pub fn drain_with<Rep, F>(&mut self, mut handler: F) -> AppSimReport<Req, Rep>
    where
        F: FnMut(&AppDelivery<Req>) -> Rep,
    {
        let mut records = Vec::new();
        let mut duplicates_injected = 0_usize;
        let mut replies_dropped = 0_usize;
        let mut partitioned_drops = 0_usize;

        while let Some(((deliver_at, _), queued)) = self.queue.pop_first() {
            if deliver_at > self.now_ms {
                self.now_ms = deliver_at;
            }
            self.next_delivery_seq = self.next_delivery_seq.saturating_add(1);
            let delivery = AppDelivery {
                delivery_seq: self.next_delivery_seq,
                command_id: queued.command_id,
                from_node: queued.from_node,
                to_node: queued.to_node,
                clock_ms: self.now_ms,
                is_duplicate: queued.is_duplicate,
                payload: queued.payload,
            };
            if delivery.is_duplicate {
                duplicates_injected = duplicates_injected.saturating_add(1);
            }

            let blocked = delivery.from_node != delivery.to_node
                && (self.partitioned_nodes.contains(&delivery.from_node)
                    || self.partitioned_nodes.contains(&delivery.to_node)
                    || self
                        .blocked_links
                        .contains(&(delivery.from_node, delivery.to_node)));

            let outcome = if blocked {
                partitioned_drops = partitioned_drops.saturating_add(1);
                AppReplyOutcome::Partitioned
            } else {
                let rep = handler(&delivery);
                if self.rng.next_bps() < self.schedule.drop_reply_bps {
                    replies_dropped = replies_dropped.saturating_add(1);
                    AppReplyOutcome::DroppedReply { actual: rep }
                } else {
                    AppReplyOutcome::Delivered(rep)
                }
            };
            records.push(AppSimDecisionRecord { delivery, outcome });
        }

        AppSimReport {
            seed: self.seed,
            final_clock_ms: self.now_ms,
            records,
            duplicates_injected,
            replies_dropped,
            partitioned_drops,
        }
    }

    fn enqueue_item(&mut self, at: u64, item: QueuedDelivery<Req>) {
        self.next_order = self.next_order.saturating_add(1);
        self.queue.insert((at, self.next_order), item);
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Command, Job, Network, WriteId};

    fn before_first_write() -> Network {
        let mut net = Network::new([1, 2, 3], 8, 2);
        net.propose(0, 1, Command::Barrier);
        for _ in 0..32 {
            if let Some((_, (_, Job::Write(WriteId(worker, _), _)))) = net.queue.first_key_value()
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
                Job::Local(worker, _) | Job::Write(WriteId(worker, _), _) if worker.node == 2
            )));
            assert!(!net.messages().any(|(_, from, _, _)| from == 2));
        }
    }

    #[test]
    fn frozen_write_retains_its_destination_when_delayed() {
        let mut net = before_first_write();
        let original = net.disk(0, 2).clone();
        let wake = net.now + 5;
        net.freeze(2, 5);
        assert!(net.step());
        assert!(net.delay_next_write(0, 2, 1));
        net.advance(wake - net.now);
        assert_eq!(net.disk(0, 2), &original);
        net.advance(1);
        assert_ne!(net.disk(0, 2), &original);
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
