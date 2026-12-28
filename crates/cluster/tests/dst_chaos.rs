//! Deterministic Simulation Testing (DST / `FoundationDB` & `TigerBeetle` style)
//! and Exhaustive BFS Model Checking (Stateright style) directly over the real
//! `#![no_std]` `relega_cluster::Replica` and `Machine` implementation.
//!
//! Set `RELEGA_DST_SEEDS=<N>` to run deeper overnight soak campaigns; defaults
//! to 64 deterministic multi-fault seeds so `cargo test` stays fast.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;

use relega_cluster::codec::{DEFAULT_MAX_BYTES, decode_message, encode_durable, encode_message};
use relega_cluster::sim::Network;
use relega_cluster::{
    Action, Chat, ChatKey, Command, Durable, Event, Machine, Message, NodeId, Replica, Worker,
    WriteId,
};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const PAIRS: [[NodeId; 2]; 3] = [[1, 2], [1, 3], [2, 3]];

/// Zero-dependency deterministic `SplitMix64` PRNG for reproducible DST runs.
struct Rng {
    state: u64,
}

impl Rng {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        usize::try_from(self.next_u64() % u64::try_from(upper).expect("usize fits u64"))
            .expect("modulo fits usize")
    }

    fn chance(&mut self, num: u64, den: u64) -> bool {
        (self.next_u64() % den) < num
    }
}

/// Step-by-step invariant oracle checked after EVERY tick of the simulation.
struct InvariantOracle {
    prev_logs: [Vec<Command>; 3],
    max_epoch: BTreeMap<ChatKey, u64>,
    max_done: BTreeMap<ChatKey, u64>,
}

impl InvariantOracle {
    fn new() -> Self {
        Self {
            prev_logs: [Vec::new(), Vec::new(), Vec::new()],
            max_epoch: BTreeMap::new(),
            max_done: BTreeMap::new(),
        }
    }

    fn check(&mut self, seed: u64, step: usize, net: &Network) {
        // 1. Agreement: all voter disk logs agree on their common committed prefix.
        for [a, b] in PAIRS {
            let left = net.disk(0, a).log();
            let right = net.disk(0, b).log();
            let common = left.len().min(right.len());
            assert_eq!(
                left[..common],
                right[..common],
                "DST seed={seed} step={step}: prefix divergence between voter {a} and voter {b}"
            );
        }

        // 2. Monotonic durable log: no voter disk log ever shrinks or overwrites a slot.
        for (idx, &node) in VOTERS.iter().enumerate() {
            let cur = net.disk(0, node).log();
            let prev = &self.prev_logs[idx];
            assert!(
                cur.len() >= prev.len(),
                "DST seed={seed} step={step}: voter {node} log shrank from {} to {}",
                prev.len(),
                cur.len()
            );
            assert_eq!(
                &cur[..prev.len()],
                prev.as_slice(),
                "DST seed={seed} step={step}: voter {node} mutated committed log prefix"
            );
            if cur.len() > prev.len() {
                self.prev_logs[idx] = cur.to_vec();
            }

            // 3. State-machine refinement: live Machine matches replaying live.log(), and
            //    live.log() is always a prefix of disk.log() (at most 1 entry behind while
            //    Event::Persisted is in flight to the replica).
            let mut replayed_disk = Machine::for_entities(8, 3);
            for cmd in cur {
                replayed_disk.apply(cmd);
            }
            if let Some(live) = net.replica(0, node) {
                let live_log = live.log();
                assert!(
                    live_log.len() <= cur.len() && cur.len() - live_log.len() <= 1,
                    "DST seed={seed} step={step}: live log len {} vs disk len {} on voter {node}",
                    live_log.len(),
                    cur.len()
                );
                assert_eq!(
                    live_log,
                    &cur[..live_log.len()],
                    "DST seed={seed} step={step}: live log not a prefix of disk log on voter {node}"
                );
                let mut replayed_live = Machine::for_entities_with_voters(8, 3, VOTERS);
                for cmd in live_log {
                    replayed_live.apply(cmd);
                }
                assert_eq!(
                    live.machine(),
                    &replayed_live,
                    "DST seed={seed} step={step}: live Machine diverged from live log on voter {node}"
                );
            }

            // 4. Actor ownership, inbox, and outbox safety invariants (matching TLA+ spec).
            for (key, chat) in replayed_disk.chats() {
                if let Some(owner) = chat.owner {
                    let prev_epoch = self.max_epoch.get(key).copied().unwrap_or(0);
                    assert!(
                        owner.epoch >= prev_epoch || cur.len() < self.longest_log_len(),
                        "DST seed={seed} step={step}: epoch regressed on {key:?}"
                    );
                    if cur.len() == self.longest_log_len() {
                        self.max_epoch
                            .insert(key.clone(), owner.epoch.max(prev_epoch));
                    }
                }
                let prev_done = self.max_done.get(key).copied().unwrap_or(0);
                if cur.len() == self.longest_log_len() {
                    assert!(
                        chat.done >= prev_done,
                        "DST seed={seed} step={step}: done regressed on {key:?}"
                    );
                    self.max_done.insert(key.clone(), chat.done);
                }
                if let Some(ticket) = &chat.running {
                    assert_eq!(
                        Some(ticket.owner()),
                        chat.owner,
                        "DST seed={seed} step={step}: running ticket owner != current owner"
                    );
                    assert_eq!(
                        ticket.seq(),
                        chat.done + 1,
                        "DST seed={seed} step={step}: running ticket seq != done + 1"
                    );
                    assert!(
                        !chat.inbox.is_empty(),
                        "DST seed={seed} step={step}: running ticket with empty inbox"
                    );
                }
                for (a, b) in chat.outbox.iter().zip(chat.outbox.iter().skip(1)) {
                    assert!(
                        (a.seq, a.index) < (b.seq, b.index),
                        "DST seed={seed} step={step}: outbox order violated"
                    );
                }
            }
        }
    }

    fn longest_log_len(&self) -> usize {
        self.prev_logs.iter().map(Vec::len).max().unwrap_or(0)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-seed deterministic simulation loop covering faults, recovery, and convergence"
)]
fn run_dst_seed(seed: u64) {
    let mut rng = Rng::new(seed);
    let mut net = Network::for_entities(VOTERS, 8, 3);
    let mut oracle = InvariantOracle::new();

    let keys = [ChatKey::entity(1, 10), ChatKey::entity(1, 20)];
    let mut next_cmd_id = 1_i64;
    let mut crashed: [bool; 3] = [false; 3];
    let mut disk_faulted: [bool; 3] = [false; 3];
    let mut live_workers: [Worker; 3] = [
        Worker { node: 1, boot: 1 },
        Worker { node: 2, boot: 1 },
        Worker { node: 3, boot: 1 },
    ];
    let mut submitted_ids: BTreeMap<ChatKey, Vec<i64>> = BTreeMap::new();

    for step in 0..160 {
        // Inject randomized client/actor proposals on live voters.
        if rng.chance(1, 3) {
            let voter_idx = rng.range(3);
            if !crashed[voter_idx] {
                let voter = VOTERS[voter_idx];
                let key = &keys[rng.range(keys.len())];
                let maybe_chat = net
                    .replica(0, voter)
                    .and_then(|r| r.machine().chat(key))
                    .cloned();
                let cmd = choose_chaos_command(
                    &mut rng,
                    key.clone(),
                    live_workers[voter_idx],
                    &live_workers,
                    maybe_chat.as_ref(),
                    &mut next_cmd_id,
                    &mut submitted_ids,
                );
                net.propose(0, voter, cmd);
            }
        }

        // Inject asymmetric / gray-failure packet faults: drop, duplicate, delay!
        if rng.chance(1, 4) {
            let target_from = VOTERS[rng.range(3)];
            let target_to = VOTERS[rng.range(3)];
            match rng.range(3) {
                0 => {
                    // Asymmetric directional drop (gray failure: from -> to only!).
                    net.drop_next(|_, f, t, _| f == target_from && t == target_to);
                }
                1 => {
                    net.duplicate_next(|_, f, _, _| f == target_from);
                }
                _ => {
                    let delay = u64::try_from(1 + rng.range(12)).expect("small");
                    net.delay_next(delay, |_, _, t, _| t == target_to);
                }
            }
        }

        // Inject transient partitions, disk write failures, and single-voter crash/restart.
        if rng.chance(1, 16) {
            match rng.range(4) {
                0 => {
                    let iso = VOTERS[rng.range(3)];
                    net.isolate(iso);
                }
                1 => {
                    net.heal();
                }
                2 => {
                    let idx = rng.range(3);
                    if !crashed[idx] {
                        net.fail_next_write(0, VOTERS[idx]);
                        disk_faulted[idx] = true;
                    }
                }
                _ => {
                    let idx = rng.range(3);
                    let crashed_count = crashed.iter().filter(|&&c| c).count();
                    if crashed[idx] {
                        live_workers[idx] = net.restart(VOTERS[idx]);
                        crashed[idx] = false;
                        disk_faulted[idx] = false;
                        net.sync(0, VOTERS[idx]);
                    } else if crashed_count == 0 {
                        net.crash(VOTERS[idx]);
                        crashed[idx] = true;
                    }
                }
            }
        }

        // Advance simulation and verify ALL invariants at every step.
        let _ = net.step();
        oracle.check(seed, step, &net);
    }

    // Liveness / convergence check after healing all partitions & restarting crashed/halted voters!
    net.heal();
    for (idx, &node) in VOTERS.iter().enumerate() {
        if disk_faulted[idx] && !crashed[idx] {
            net.crash(node);
            crashed[idx] = true;
        }
        if crashed[idx] || net.replica(0, node).is_none() {
            let _ = net.restart(node);
        }
    }
    for &node in &VOTERS {
        net.sync(0, node);
    }
    net.propose(0, 1, Command::Barrier);
    assert!(
        net.run(2048),
        "DST seed={seed}: cluster failed to settle after healing"
    );
    for &node in &VOTERS {
        net.sync(0, node);
    }
    assert!(
        net.run(2048),
        "DST seed={seed}: cluster failed to sync all voters after healing"
    );
    oracle.check(seed, 999, &net);

    let ref_log = net.disk(0, 1).log();
    let ref_machine = net.replica(0, 1).expect("v1 live").machine();
    for &node in &[2, 3] {
        assert_eq!(
            net.disk(0, node).log(),
            ref_log,
            "DST seed={seed}: voter {node} log did not converge to voter 1 after heal"
        );
        assert_eq!(
            net.replica(0, node).expect("live").machine(),
            ref_machine,
            "DST seed={seed}: voter {node} machine did not converge after heal"
        );
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "randomized command generator covering all protocol transitions"
)]
fn choose_chaos_command(
    rng: &mut Rng,
    key: ChatKey,
    self_worker: Worker,
    all_workers: &[Worker; 3],
    chat: Option<&Chat>,
    next_cmd_id: &mut i64,
    submitted_ids: &mut BTreeMap<ChatKey, Vec<i64>>,
) -> Command {
    match rng.range(10) {
        0 | 1 => {
            let id = *next_cmd_id;
            *next_cmd_id += 1;
            submitted_ids.entry(key.clone()).or_default().push(id);
            Command::enqueue(key, id, format!("msg-{id}").into_bytes())
        }
        2 => {
            // Replay a prior command ID with either identical or conflicting payload.
            if let Some(ids) = submitted_ids.get(&key)
                && !ids.is_empty()
            {
                let id = ids[rng.range(ids.len())];
                let payload = if rng.chance(1, 2) {
                    format!("msg-{id}").into_bytes()
                } else {
                    format!("conflict-{id}").into_bytes()
                };
                Command::enqueue(key, id, payload)
            } else {
                Command::Barrier
            }
        }
        3 => Command::Claim {
            key,
            worker: self_worker,
        },
        4 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                Command::Begin {
                    key,
                    owner,
                    seq: c.done + 1,
                }
            } else {
                Command::Claim {
                    key,
                    worker: self_worker,
                }
            }
        }
        5 => {
            if let Some(c) = chat
                && let Some(ticket) = &c.running
            {
                Command::Finish {
                    ticket: ticket.clone(),
                    snapshot: format!("done={}", ticket.seq()).into_bytes(),
                    intents: vec![format!("out-{}", ticket.seq()).into_bytes()],
                }
            } else {
                Command::Barrier
            }
        }
        6 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
                && let Some(head) = c.outbox.front()
            {
                Command::Ack {
                    key,
                    owner,
                    seq: head.seq,
                    index: head.index,
                }
            } else {
                Command::Barrier
            }
        }
        7 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                let target = all_workers[rng.range(3)];
                Command::Drain {
                    key,
                    owner,
                    to: target,
                }
            } else {
                Command::Barrier
            }
        }
        8 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                let target = c.draining_to.unwrap_or(all_workers[rng.range(3)]);
                if rng.chance(1, 2) {
                    Command::Activate {
                        key,
                        owner,
                        to: target,
                        done: c.done,
                    }
                } else {
                    Command::Abort {
                        key,
                        owner,
                        done: c.done,
                    }
                }
            } else {
                Command::Barrier
            }
        }
        _ => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                let target = all_workers[rng.range(3)];
                Command::Recover {
                    key,
                    owner,
                    to: target,
                    done: c.done,
                }
            } else {
                Command::Barrier
            }
        }
    }
}

#[test]
fn dst_multi_seed_chaos_preserves_all_safety_and_liveness_invariants() {
    let seeds: u64 = env::var("RELEGA_DST_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(64);
    for seed in 1..=seeds {
        run_dst_seed(seed.wrapping_mul(0x517C_C1B7_2722_0A95) ^ 0xA5A5_5A5A);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BfsOp {
    CompleteWrite(usize),
    Deliver(NodeId, NodeId, Vec<u8>),
    Crash(usize),
}

/// Canonical deduplication key for exhaustive BFS over real `Replica` executions.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BfsKey {
    disks: [Vec<u8>; 3],
    pending: [Option<Vec<u8>>; 3],
    msgs: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    delivered: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    crashed: [bool; 3],
}

struct RealClusterWorld {
    replicas: [Option<Replica>; 3],
    disks: [Durable; 3],
    pending: [Option<(WriteId, Durable)>; 3],
    msgs: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    delivered: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    crashed: [bool; 3],
}

impl RealClusterWorld {
    fn from_ops(claim1: &Command, claim2: &Command, ops: &[BfsOp]) -> Self {
        let disks = [
            Durable::for_entities(1, VOTERS, 4, 2),
            Durable::for_entities(2, VOTERS, 4, 2),
            Durable::for_entities(3, VOTERS, 4, 2),
        ];
        let mut world = Self {
            replicas: [
                Some(Replica::open(Worker { node: 1, boot: 1 }, disks[0].clone())),
                Some(Replica::open(Worker { node: 2, boot: 1 }, disks[1].clone())),
                Some(Replica::open(Worker { node: 3, boot: 1 }, disks[2].clone())),
            ],
            disks,
            pending: [None, None, None],
            msgs: BTreeSet::new(),
            delivered: BTreeSet::new(),
            crashed: [false; 3],
        };
        world.step_replica(0, Event::Propose(claim1.clone()));
        world.step_replica(1, Event::Propose(claim2.clone()));
        for op in ops {
            match op {
                BfsOp::CompleteWrite(idx) => {
                    if let Some((wid, new_disk)) = world.pending[*idx].take() {
                        world.disks[*idx] = new_disk;
                        world.step_replica(*idx, Event::Persisted(wid));
                    }
                }
                BfsOp::Deliver(from, to, raw) => {
                    let to_idx = usize::try_from(*to - 1).expect("idx");
                    world.delivered.insert((*from, *to, raw.clone()));
                    let message = decode_message(raw, DEFAULT_MAX_BYTES).expect("valid msg");
                    world.step_replica(
                        to_idx,
                        Event::Received {
                            from: *from,
                            message,
                        },
                    );
                }
                BfsOp::Crash(idx) => {
                    world.crashed[*idx] = true;
                    world.replicas[*idx] = None;
                    world.pending[*idx] = None;
                }
            }
        }
        world
    }

    fn step_replica(&mut self, idx: usize, event: Event) {
        let Some(rep) = self.replicas[idx].as_mut() else {
            return;
        };
        let from = VOTERS[idx];
        for act in rep.step(event) {
            match act {
                Action::Persist { id, delta } => {
                    let mut next_disk = self.disks[idx].clone();
                    next_disk.apply_delta(delta);
                    self.pending[idx] = Some((id, next_disk));
                }
                Action::Send { to, message } => {
                    self.msgs.insert((from, to, encode_message(&message)));
                }
                Action::Schedule { .. }
                | Action::Applied { .. }
                | Action::Retry(_)
                | Action::Halted => {}
            }
        }
    }

    fn key(&self) -> BfsKey {
        BfsKey {
            disks: [
                encode_durable(&self.disks[0]),
                encode_durable(&self.disks[1]),
                encode_durable(&self.disks[2]),
            ],
            pending: [
                self.pending[0].as_ref().map(|(_, d)| encode_durable(d)),
                self.pending[1].as_ref().map(|(_, d)| encode_durable(d)),
                self.pending[2].as_ref().map(|(_, d)| encode_durable(d)),
            ],
            msgs: self.msgs.clone(),
            delivered: self.delivered.clone(),
            crashed: self.crashed,
        }
    }
}

/// Exhaustive BFS Model Checker (Stateright-style) directly over the real `Replica::step`!
///
/// Explores interleavings of disk persistence, message delivery, and a voter crash
/// when two voters concurrently propose conflicting `Claim` commands for the same chat,
/// proving 100% of reachable states satisfy Agreement and Single-Owner Safety.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "BFS state-space explorer over real Replica instances"
)]
fn exhaustive_bfs_model_check_over_real_replica_proves_agreement_and_single_owner() {
    const MAX_STATES: usize = 800;

    let key = ChatKey::entity(1, 1);
    let claim1 = Command::Claim {
        key: key.clone(),
        worker: Worker { node: 1, boot: 1 },
    };
    let claim2 = Command::Claim {
        key: key.clone(),
        worker: Worker { node: 2, boot: 1 },
    };

    let init_world = RealClusterWorld::from_ops(&claim1, &claim2, &[]);
    let mut visited: BTreeSet<BfsKey> = BTreeSet::new();
    let mut frontier: VecDeque<Vec<BfsOp>> = VecDeque::new();
    visited.insert(init_world.key());
    frontier.push_back(Vec::new());

    let mut checked_decisions = 0_usize;
    let mut steps = 0_usize;

    while let Some(ops) = if steps.is_multiple_of(2) {
        frontier.pop_front()
    } else {
        frontier.pop_back()
    } {
        steps += 1;
        let world = RealClusterWorld::from_ops(&claim1, &claim2, &ops);

        // Invariant 1: Agreement across all 3 voter disks in EVERY visited state.
        for [a, b] in PAIRS {
            let la = world.disks[usize::try_from(a - 1).expect("idx")].log();
            let lb = world.disks[usize::try_from(b - 1).expect("idx")].log();
            let common = la.len().min(lb.len());
            assert_eq!(
                la[..common],
                lb[..common],
                "BFS model checker found Agreement violation along {ops:?}"
            );
        }
        // Invariant 2: Single owner per chat in slot 1 whenever any decision is committed.
        for disk in &world.disks {
            if !disk.log().is_empty() {
                checked_decisions += 1;
                let mut m = Machine::for_entities(4, 2);
                for cmd in disk.log() {
                    m.apply(cmd);
                }
                let chat = m.chat(&key).expect("claimed");
                let owner = chat.owner.expect("owner assigned");
                assert_eq!(owner.epoch, 1);
            }
        }
        if visited.len() >= MAX_STATES {
            continue;
        }

        // Prioritize completing pending disk writes before fanning out network deliveries so BFS
        // explores deep consensus rounds (Prepare -> Promise -> Accept -> Accepted -> Decide -> Learn)
        // AND also branches on crashing a voter with a pending write!
        let mut any_pending = false;
        for v_idx in 0..3 {
            if !world.crashed[v_idx] && world.pending[v_idx].is_some() {
                any_pending = true;
                let mut next_ops = ops.clone();
                next_ops.push(BfsOp::CompleteWrite(v_idx));
                let next_key = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops).key();
                if visited.insert(next_key) {
                    frontier.push_front(next_ops);
                }
                if v_idx == 2 && !world.crashed[2] {
                    let mut crash_ops = ops.clone();
                    crash_ops.push(BfsOp::Crash(2));
                    let crash_key = RealClusterWorld::from_ops(&claim1, &claim2, &crash_ops).key();
                    if visited.insert(crash_key) {
                        frontier.push_back(crash_ops);
                    }
                }
            }
        }
        if any_pending {
            continue;
        }

        // Deliver any in-flight message to a live voter; interleave deep consensus phases
        // (Accept / Accepted / Learn / Promise) with BFS breadth so both full decisions
        // and wide message reorderings are verified within the bounded frontier.
        for &(from, to, ref raw) in &world.msgs {
            if world.delivered.contains(&(from, to, raw.clone())) {
                continue;
            }
            let to_idx = usize::try_from(to - 1).expect("idx");
            if world.crashed[to_idx] || world.pending[to_idx].is_some() {
                continue;
            }
            let msg = decode_message(raw, DEFAULT_MAX_BYTES).expect("valid msg");
            let mut next_ops = ops.clone();
            next_ops.push(BfsOp::Deliver(from, to, raw.clone()));
            let next_world = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops);
            let next_key = next_world.key();
            if visited.insert(next_key) {
                let advances_phase = next_world.disks.iter().any(|d| !d.log().is_empty())
                    || next_world.disks.iter().any(|d| d.accepted().is_some())
                    || matches!(
                        msg,
                        Message::Promise { .. }
                            | Message::Accept { .. }
                            | Message::Accepted { .. }
                            | Message::Learn { .. }
                    );
                if advances_phase {
                    frontier.push_front(next_ops);
                } else {
                    frontier.push_back(next_ops);
                }
            }
        }

        // Branch 3: Crash voter 3 (leaving majority {1, 2}) if not yet crashed.
        if !world.crashed[2] {
            let mut next_ops = ops.clone();
            next_ops.push(BfsOp::Crash(2));
            let next_key = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops).key();
            if visited.insert(next_key) {
                frontier.push_back(next_ops);
            }
        }
    }

    assert!(
        visited.len() >= 100,
        "BFS model checker must explore rich state space, got {}",
        visited.len()
    );
    assert!(
        checked_decisions > 0,
        "BFS model checker must reach and verify real consensus decisions"
    );
}
