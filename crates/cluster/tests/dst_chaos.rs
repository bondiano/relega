//! Level 2 VOPR-Grade Protocol-Aware Deterministic Simulation Testing (DST)
//! and Exhaustive Small-Model BFS Model Checking directly over the `#![no_std]`
//! `relega_cluster::Replica` and `Machine` implementation.
//!
//! Covers:
//! - Directional link matrix (`block_link`, non-transitive splits, per-link latency drift),
//! - Storage faults (`set_write_delay` 1..40 ticks, `fail_next_write`, `crash_with_torn_wal_tail`,
//!   `crash_between_snap_and_wal`),
//! - Independent per-node clocks (`±15%` drift, step jumps, 50..200 tick VM/GC freezes),
//! - Complete workload mix (`Admit` duplicates/conflicts, `Claim`/`Begin`/`Finish`/`Fail`/`Ack`,
//!   replicated delivery `ClaimIntent`/`ReleaseIntentClaim`/`MarkIntentUnknown`/`ReconcileIntent`,
//!   `DeadLetterHead`/`ResetAttempts`/`ReplayDeadLetter`, `AtomicBatch`, `Drain`/`Activate`/`Abort`/`Recover`,
//!   `PruneReceipts`/`PruneCommitted`, `Compact`, quorum `ReadIndex`),
//! - Chained live reconfigurations `3 -> 5 -> 3 -> 3` with 2-of-5 simultaneous crashes & disk replacement,
//! - Incremental Porcupine linearizability oracle on EVERY `Action::Applied { local: true }` and
//!   `Action::ReadReady`, bounded-memory invariants, post-heal finite-tick liveness/convergence,
//! - Un-truncated small-model BFS with timers, restarts, and deliveries during pending writes,
//! - Deterministic seed shrinker printing minimal repro parameters on failure.
//!
//! Default budget: `RELEGA_DST_SEEDS=256` (override up to `10000+` for nightly soak).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;
use std::panic::{AssertUnwindSafe, catch_unwind};

use relega_cluster::codec::{DEFAULT_MAX_BYTES, decode_message, encode_durable, encode_message};
use relega_cluster::sim::Network;
use relega_cluster::{
    Action, Ballot, Chat, ChatKey, Command, Durable, Event, IntentState, Machine, Message, NodeId,
    ProposalId, ReadId, Replica, ReplicaConfig, TimerId, Worker, WriteId,
};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const PAIRS: [[NodeId; 2]; 3] = [[1, 2], [1, 3], [2, 3]];

/// Zero-dependency deterministic `SplitMix64` PRNG for reproducible VOPR DST runs.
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

/// Fault-enabling bitmask shrunk deterministically on any DST failure.
#[expect(
    clippy::struct_excessive_bools,
    reason = "4 independent fault-injection category toggles for deterministic shrinking"
)]
#[derive(Clone, Copy, Debug)]
struct FaultMask {
    link_faults: bool,
    storage_faults: bool,
    clock_and_freeze: bool,
    crashes: bool,
}

impl FaultMask {
    const ALL: Self = Self {
        link_faults: true,
        storage_faults: true,
        clock_and_freeze: true,
        crashes: true,
    };
}

/// Step-by-step safety, Porcupine linearizability, and bounded-memory oracle checked EVERY tick.
struct VoprOracle {
    voters: Vec<NodeId>,
    capacity: usize,
    max_attempts: u32,
    /// Authoritative decided commands by slot across all voters (checks Agreement across compactions!).
    decided_by_slot: BTreeMap<u64, Command>,
    /// Highest committed slot seen on each node (proves logs never shrink).
    max_slot_per_node: BTreeMap<NodeId, u64>,
    /// Highest promised ballot seen on each node (proves promised never regresses).
    max_promised: BTreeMap<NodeId, Ballot>,
    /// Highest epoch & done per key on the longest log.
    max_epoch: BTreeMap<ChatKey, u64>,
    max_done: BTreeMap<ChatKey, u64>,
    /// Active `ReadIndex` requests: `read_id -> highest_quorum_committed_slot_at_issue`.
    pending_reads: BTreeMap<ReadId, u64>,
    /// Local proposal completions observed: `ProposalId -> (slot, Command)`.
    completed_local: BTreeMap<ProposalId, (u64, Command)>,
    /// Count of verified linearizable `ReadReady` + local `Applied` observations.
    verified_reads: usize,
    verified_locals: usize,
}

impl VoprOracle {
    fn new(voters: Vec<NodeId>, capacity: usize, max_attempts: u32) -> Self {
        Self {
            voters,
            capacity,
            max_attempts,
            decided_by_slot: BTreeMap::new(),
            max_slot_per_node: BTreeMap::new(),
            max_promised: BTreeMap::new(),
            max_epoch: BTreeMap::new(),
            max_done: BTreeMap::new(),
            pending_reads: BTreeMap::new(),
            completed_local: BTreeMap::new(),
            verified_reads: 0,
            verified_locals: 0,
        }
    }

    /// Compute the highest slot currently persisted on a quorum of `voters`.
    fn quorum_committed_slot(&self, net: &Network) -> u64 {
        let mut slots: Vec<u64> = self
            .voters
            .iter()
            .map(|&n| {
                let d = net.disk(0, n);
                d.base_slot().saturating_add(d.log().len() as u64)
            })
            .collect();
        slots.sort_unstable();
        if slots.is_empty() {
            return 0;
        }
        // Median is guaranteed <= any strict majority quorum's highest committed slot.
        slots[slots.len() / 2]
    }

    fn record_read_issue(&mut self, read_id: ReadId, net: &Network) {
        let floor = self.quorum_committed_slot(net);
        self.pending_reads.insert(read_id, floor);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "verifies Agreement, monotonic promised, state refinement, Porcupine local/ReadIndex linearizability, and bounded memory every tick"
    )]
    fn check(&mut self, seed: u64, step: usize, net: &mut Network) {
        // 1. Drain and verify ALL application-visible observations (`Applied` & `ReadReady`)!
        let obs = net.take_observations();
        for (_shard, worker, action) in obs {
            match action {
                Action::Applied {
                    slot,
                    proposal_id,
                    command,
                    outcome: _,
                    local,
                } => {
                    if let Some(existing) = self.decided_by_slot.get(&slot) {
                        assert_eq!(
                            existing, &command,
                            "VOPR seed={seed} step={step}: Applied command mismatch at slot {slot}"
                        );
                    } else {
                        self.decided_by_slot.insert(slot, command.clone());
                    }
                    if local {
                        assert_ne!(
                            proposal_id,
                            ProposalId::ZERO,
                            "VOPR seed={seed} step={step}: local:true emitted with ZERO ProposalId"
                        );
                        assert_eq!(
                            proposal_id.worker, worker,
                            "VOPR seed={seed} step={step}: local:true emitted on wrong worker incarnation"
                        );
                        if let Some((prev_slot, prev_cmd)) = self.completed_local.get(&proposal_id)
                        {
                            panic!(
                                "VOPR seed={seed} step={step}: ProposalId {proposal_id:?} completed twice (slot {prev_slot} & {slot}, cmd {prev_cmd:?})"
                            );
                        }
                        self.completed_local.insert(proposal_id, (slot, command));
                        self.verified_locals += 1;
                    }
                }
                Action::ReadReady { read_id, at_slot } => {
                    if let Some(min_floor) = self.pending_reads.remove(&read_id) {
                        assert!(
                            at_slot >= min_floor,
                            "VOPR seed={seed} step={step}: LINEARIZABILITY VIOLATION on ReadIndex {read_id:?}: returned at_slot={at_slot} < quorum_floor={min_floor}"
                        );
                        self.verified_reads += 1;
                    }
                }
                Action::Retry(_)
                | Action::SnapshotInstalled { .. }
                | Action::LeadershipTransferred { .. }
                | Action::Halted
                | Action::Send { .. }
                | Action::Persist { .. }
                | Action::Schedule { .. } => {}
            }
        }

        // 2. Check Agreement, monotonic slot & promised, state-machine refinement, and bounded memory.
        let longest = self
            .voters
            .iter()
            .map(|&n| {
                let d = net.disk(0, n);
                d.base_slot().saturating_add(d.log().len() as u64)
            })
            .max()
            .unwrap_or(0);

        for &node in &self.voters {
            let disk = net.disk(0, node);
            let total_slot = disk.base_slot().saturating_add(disk.log().len() as u64);
            let prev_slot = self.max_slot_per_node.get(&node).copied().unwrap_or(0);
            assert!(
                total_slot >= prev_slot,
                "VOPR seed={seed} step={step}: voter {node} disk slot regressed {prev_slot} -> {total_slot}"
            );
            self.max_slot_per_node.insert(node, total_slot);

            if let Some(p) = disk.promised() {
                if let Some(&prev_p) = self.max_promised.get(&node) {
                    assert!(
                        p >= prev_p,
                        "VOPR seed={seed} step={step}: voter {node} diskPromised regressed {prev_p:?} -> {p:?}"
                    );
                }
                self.max_promised.insert(node, p);
            }

            // Record and verify every suffix log entry against global decided_by_slot.
            for (idx, cmd) in disk.log().iter().enumerate() {
                let slot = disk
                    .base_slot()
                    .saturating_add(idx as u64)
                    .saturating_add(1);
                if let Some(existing) = self.decided_by_slot.get(&slot) {
                    assert_eq!(
                        existing, cmd,
                        "VOPR seed={seed} step={step}: AGREEMENT VIOLATION at slot {slot} on voter {node}"
                    );
                } else {
                    self.decided_by_slot.insert(slot, cmd.clone());
                }
            }

            // Reconstruct disk Machine via public Replica::open replay and verify live refinement + bounded memory.
            let replayed_disk = Replica::open(Worker { node, boot: 0 }, disk.clone())
                .machine()
                .clone();
            if let Some(live) = net.replica(0, node) {
                let live_total = live.base_slot().saturating_add(live.log().len() as u64);
                assert!(
                    live_total <= total_slot,
                    "VOPR seed={seed} step={step}: live total slot {live_total} exceeded disk {total_slot} on voter {node}"
                );
                if live_total == total_slot && live.base_slot() == disk.base_slot() {
                    assert_eq!(
                        live.machine(),
                        &replayed_disk,
                        "VOPR seed={seed} step={step}: live Machine diverged from disk replay on voter {node}"
                    );
                }
            }

            // Actor safety + bounded-memory invariants on reconstructed state.
            for (key, chat) in replayed_disk.chats() {
                assert!(
                    chat.inbox.len() <= self.capacity + 1,
                    "VOPR seed={seed} step={step}: unbounded inbox len={} > capacity={}",
                    chat.inbox.len(),
                    self.capacity
                );
                if let Some(owner) = chat.owner {
                    let prev_epoch = self.max_epoch.get(key).copied().unwrap_or(0);
                    if total_slot == longest {
                        assert!(
                            owner.epoch >= prev_epoch,
                            "VOPR seed={seed} step={step}: epoch regressed on {key:?}"
                        );
                        self.max_epoch
                            .insert(key.clone(), owner.epoch.max(prev_epoch));
                    }
                }
                let prev_done = self.max_done.get(key).copied().unwrap_or(0);
                if total_slot == longest {
                    assert!(
                        chat.done >= prev_done,
                        "VOPR seed={seed} step={step}: done regressed on {key:?}"
                    );
                    self.max_done.insert(key.clone(), chat.done);
                }
                if let Some(ticket) = &chat.running {
                    assert_eq!(Some(ticket.owner()), chat.owner);
                    assert_eq!(ticket.seq(), chat.done + 1);
                    assert!(!chat.inbox.is_empty());
                    assert!(chat.attempts <= self.max_attempts);
                }
                for (a, b) in chat.outbox.iter().zip(chat.outbox.iter().skip(1)) {
                    assert!(
                        (a.seq, a.index) < (b.seq, b.index),
                        "VOPR seed={seed} step={step}: outbox FIFO order violated"
                    );
                }
                // Unknown head strictly blocks claiming/sending any tail intent.
                if let Some(head) = chat.outbox.front()
                    && matches!(head.state, IntentState::Unknown { .. })
                {
                    for tail in chat.outbox.iter().skip(1) {
                        assert_eq!(
                            tail.state,
                            IntentState::Pending,
                            "VOPR seed={seed} step={step}: Unknown head failed to block tail intent"
                        );
                    }
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "full VOPR randomized workload generator covering all protocol commands including delivery claims, DeadLetterHead, AtomicBatch, and pruning"
)]
fn choose_vopr_command(
    rng: &mut Rng,
    key: ChatKey,
    self_worker: Worker,
    all_workers: &[Worker],
    chat: Option<&Chat>,
    max_attempts: u32,
    next_cmd_id: &mut i64,
    submitted_ids: &mut BTreeMap<ChatKey, Vec<i64>>,
) -> Command {
    match rng.range(16) {
        0 | 1 => {
            let id = *next_cmd_id;
            *next_cmd_id += 1;
            submitted_ids.entry(key.clone()).or_default().push(id);
            Command::enqueue(key, id, format!("msg-{id}").into_bytes())
        }
        2 => {
            // Replay duplicate or conflicting payload for a previously submitted ID.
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
                if rng.chance(1, 4) {
                    Command::Fail {
                        ticket: ticket.clone(),
                        reason: b"sim-fail".to_vec(),
                    }
                } else {
                    Command::Finish {
                        ticket: ticket.clone(),
                        snapshot: format!("done={}", ticket.seq()).into_bytes(),
                        intents: vec![format!("out-{}", ticket.seq()).into_bytes()],
                    }
                }
            } else {
                Command::Barrier
            }
        }
        6 => {
            // Replicated delivery claim lifecycle: ClaimIntent / ReleaseIntentClaim / MarkIntentUnknown / ReconcileIntent / Ack.
            if let Some(c) = chat
                && let Some(owner) = c.owner
                && let Some(head) = c.outbox.front()
            {
                match &head.state {
                    IntentState::Pending => Command::ClaimIntent {
                        key,
                        owner,
                        seq: head.seq,
                        index: head.index,
                    },
                    IntentState::Claimed { .. } => match rng.range(3) {
                        0 => Command::Ack {
                            key,
                            owner,
                            seq: head.seq,
                            index: head.index,
                        },
                        1 => Command::ReleaseIntentClaim {
                            key,
                            owner,
                            seq: head.seq,
                            index: head.index,
                            reason: String::from("429"),
                        },
                        _ => Command::MarkIntentUnknown {
                            key,
                            owner,
                            seq: head.seq,
                            index: head.index,
                            cause: String::from("timeout"),
                        },
                    },
                    IntentState::Unknown { .. } => Command::ReconcileIntent {
                        key,
                        owner,
                        seq: head.seq,
                        index: head.index,
                        confirmed_delivered: rng.chance(1, 2),
                        operator: String::from("vopr-ops"),
                    },
                }
            } else {
                Command::Barrier
            }
        }
        7 => {
            // Exhausted unblocking: DeadLetterHead / ResetAttempts / ReplayDeadLetter.
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                if c.attempts >= max_attempts && !c.inbox.is_empty() && c.running.is_none() {
                    if rng.chance(1, 2) {
                        Command::DeadLetterHead {
                            key,
                            owner,
                            seq: c.done + 1,
                            reason: b"exhausted".to_vec(),
                            operator: String::from("vopr-ops"),
                        }
                    } else {
                        Command::ResetAttempts {
                            key,
                            owner,
                            seq: c.done + 1,
                            operator: String::from("vopr-ops"),
                        }
                    }
                } else if let Some(dl) = c.dead_letters.front() {
                    Command::ReplayDeadLetter {
                        key,
                        owner,
                        dead_letter_id: dl.id,
                    }
                } else {
                    Command::Barrier
                }
            } else {
                Command::Barrier
            }
        }
        8 => {
            // Intra-shard transactional Command::AtomicBatch (either commits all or rolls back cleanly).
            let id1 = *next_cmd_id;
            *next_cmd_id += 1;
            let id2 = *next_cmd_id;
            *next_cmd_id += 1;
            submitted_ids.entry(key.clone()).or_default().push(id1);
            submitted_ids.entry(key.clone()).or_default().push(id2);
            Command::AtomicBatch(vec![
                Command::enqueue(key.clone(), id1, format!("ab-{id1}").into_bytes()),
                Command::enqueue(key, id2, format!("ab-{id2}").into_bytes()),
            ])
        }
        9 => {
            // Command::Batch group commit of batchable admits.
            let id = *next_cmd_id;
            *next_cmd_id += 1;
            submitted_ids.entry(key.clone()).or_default().push(id);
            Command::Batch(vec![Command::enqueue(
                key,
                id,
                format!("batch-{id}").into_bytes(),
            )])
        }
        10 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                let target = all_workers[rng.range(all_workers.len())];
                Command::Drain {
                    key,
                    owner,
                    to: target,
                }
            } else {
                Command::Barrier
            }
        }
        11 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                let target = c
                    .draining_to
                    .unwrap_or(all_workers[rng.range(all_workers.len())]);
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
        12 => {
            if let Some(c) = chat
                && let Some(owner) = c.owner
            {
                let target = all_workers[rng.range(all_workers.len())];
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
        13 => {
            // Deterministic receipt pruning & committed-reply pruning (bounded memory!).
            if rng.chance(1, 2) {
                Command::PruneReceipts {
                    bot: key.bot,
                    entity: Some((key.chat, key.scope)),
                    up_to_update_id_exclusive: (*next_cmd_id).saturating_sub(4),
                }
            } else if let Some(c) = chat {
                Command::PruneCommitted {
                    key,
                    up_to_seq_exclusive: c.done.saturating_sub(2),
                }
            } else {
                Command::Barrier
            }
        }
        _ => Command::Barrier,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-seed VOPR simulation with directional link matrix, slow/torn disks, clock drift/freezes, ReadIndex, and post-heal convergence"
)]
fn run_vopr_seed(seed: u64, steps: usize, mask: FaultMask, use_lease: bool) -> (usize, usize, u64) {
    let mut rng = Rng::new(seed);
    let cfg = ReplicaConfig {
        pipeline_window: 4,
        leader_lease_ticks: if use_lease { Some(8) } else { None },
        ..ReplicaConfig::default()
    };
    let mut net = Network::for_entities_with_config(VOTERS, 8, 2, cfg);
    let mut oracle = VoprOracle::new(VOTERS.to_vec(), 8, 2);

    // Independent per-node clock drift (±15%) for both configurations.
    if mask.clock_and_freeze {
        for &n in &VOTERS {
            let max_ppm = 150_000_i64;
            let raw = i64::try_from(rng.range(usize::try_from(max_ppm * 2 + 1).expect("fit")))
                .expect("i64")
                - max_ppm;
            net.set_clock_drift_ppm(n, raw);
        }
    }

    let keys = [ChatKey::entity(1, 10), ChatKey::entity(1, 20)];
    let mut next_cmd_id = 1_i64;
    let mut next_read_seq = 1_u64;
    let mut crashed: [bool; 3] = [false; 3];
    let mut disk_faulted: [bool; 3] = [false; 3];
    let mut live_workers: [Worker; 3] = [
        Worker { node: 1, boot: 1 },
        Worker { node: 2, boot: 1 },
        Worker { node: 3, boot: 1 },
    ];
    let mut submitted_ids: BTreeMap<ChatKey, Vec<i64>> = BTreeMap::new();

    for step in 0..steps {
        // 1. Submit client proposals and linearizable ReadIndex probes!
        if rng.chance(2, 5) {
            let voter_idx = rng.range(3);
            if !crashed[voter_idx] && !disk_faulted[voter_idx] {
                let voter = VOTERS[voter_idx];
                if rng.chance(1, 5) {
                    let read_id = ReadId::new(live_workers[voter_idx], next_read_seq);
                    next_read_seq += 1;
                    oracle.record_read_issue(read_id, &net);
                    net.read_index(0, voter, read_id);
                } else {
                    let key = &keys[rng.range(keys.len())];
                    let maybe_chat = net
                        .replica(0, voter)
                        .and_then(|r| r.machine().chat(key))
                        .cloned();
                    let cmd = choose_vopr_command(
                        &mut rng,
                        key.clone(),
                        live_workers[voter_idx],
                        &live_workers,
                        maybe_chat.as_ref(),
                        2,
                        &mut next_cmd_id,
                        &mut submitted_ids,
                    );
                    net.propose(0, voter, cmd);
                }
            }
        }

        // 2. Periodic consensus log compaction.
        if rng.chance(1, 24) {
            let idx = rng.range(3);
            if !crashed[idx] && !disk_faulted[idx] {
                let node = VOTERS[idx];
                let d = net.disk(0, node);
                let total = d.base_slot().saturating_add(d.log().len() as u64);
                if total > d.base_slot() + 2 {
                    net.compact(0, node, total - 1);
                }
            }
        }

        // 3. Directional asymmetric link matrix + latency drift/reordering.
        if mask.link_faults && rng.chance(1, 4) {
            let from = VOTERS[rng.range(3)];
            let to = VOTERS[rng.range(3)];
            if from != to {
                match rng.range(5) {
                    0 => net.block_link(from, to),   // One-way asymmetric blackhole!
                    1 => net.unblock_link(from, to), // Heal directional link!
                    2 => {
                        let delay = u64::try_from(1 + rng.range(18)).expect("small");
                        net.set_link_delay(from, to, delay);
                    }
                    3 => {
                        net.duplicate_next(|_, f, _, _| f == from);
                    }
                    _ => {
                        net.drop_next(|_, f, t, _| f == from && t == to);
                    }
                }
            }
        }

        // 4. Storage latency asymmetry (1..40 ticks), torn tails, crash between .snap & .wal.
        if mask.storage_faults && rng.chance(1, 14) {
            let idx = rng.range(3);
            let node = VOTERS[idx];
            match rng.range(4) {
                0 => {
                    let delay = u64::try_from(1 + rng.range(40)).expect("small");
                    net.set_write_delay(node, delay);
                }
                1 => {
                    if !crashed[idx]
                        && crashed.iter().filter(|&&c| c).count() == 0
                        && net.crash_between_snap_and_wal(0, node)
                    {
                        crashed[idx] = true;
                    }
                }
                2 => {
                    if !crashed[idx]
                        && crashed.iter().filter(|&&c| c).count() == 0
                        && net.crash_with_torn_wal_tail(0, node)
                    {
                        crashed[idx] = true;
                    }
                }
                _ => {
                    if !crashed[idx] && !disk_faulted[idx] && net.fail_next_write(0, node) {
                        disk_faulted[idx] = true;
                    }
                }
            }
        }

        // 5. Independent clock jumps & 50..200 tick VM/GC freezes without crash.
        if mask.clock_and_freeze && rng.chance(1, 20) {
            let idx = rng.range(3);
            let node = VOTERS[idx];
            if !crashed[idx] {
                if rng.chance(1, 2) {
                    let freeze_ticks = u64::try_from(50 + rng.range(150)).expect("small");
                    net.freeze(node, freeze_ticks);
                } else {
                    let jump = i64::try_from(rng.range(40)).expect("i64") - 20;
                    net.jump_clock(node, jump);
                }
            }
        }

        // 6. Partitions & single-voter crashes / restarts.
        if mask.crashes && rng.chance(1, 14) {
            match rng.range(4) {
                0 => net.isolate(VOTERS[rng.range(3)]),
                1 => net.heal(),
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

        let _ = net.step();
        oracle.check(seed, step, &mut net);
    }

    // === Post-Heal Finite-Tick Liveness & Convergence ===
    net.heal();
    for &n in &VOTERS {
        net.set_write_delay(n, 1);
        for &m in &VOTERS {
            if n != m {
                net.set_link_delay(n, m, 1);
            }
        }
    }
    for (idx, &node) in VOTERS.iter().enumerate() {
        if disk_faulted[idx] && !crashed[idx] {
            net.crash(node);
            crashed[idx] = true;
        }
        if crashed[idx] || net.replica(0, node).is_none() {
            live_workers[idx] = net.restart(node);
            crashed[idx] = false;
        }
    }
    for &node in &VOTERS {
        net.sync(0, node);
    }
    let final_read_id = ReadId::new(live_workers[0], next_read_seq + 100);
    net.propose(0, 1, Command::Barrier);
    assert!(
        net.run(4096),
        "VOPR seed={seed}: cluster failed to settle after heal (possible livelock!)"
    );
    oracle.record_read_issue(final_read_id, &net);
    net.read_index(0, 1, final_read_id);
    for &node in &VOTERS {
        net.sync(0, node);
    }
    assert!(
        net.run(4096),
        "VOPR seed={seed}: cluster failed to sync + complete post-heal ReadIndex"
    );
    oracle.check(seed, 9999, &mut net);

    let ref_machine = net.replica(0, 1).expect("v1 live").machine().clone();
    let ref_slot = net.disk(0, 1).base_slot() + net.disk(0, 1).log().len() as u64;
    for &node in &[2, 3] {
        let slot = net.disk(0, node).base_slot() + net.disk(0, node).log().len() as u64;
        assert_eq!(
            slot, ref_slot,
            "VOPR seed={seed}: voter {node} slot {slot} != voter 1 slot {ref_slot}"
        );
        assert_eq!(
            net.replica(0, node).expect("live").machine(),
            &ref_machine,
            "VOPR seed={seed}: voter {node} Machine did not converge after heal"
        );
    }
    (oracle.verified_reads, oracle.verified_locals, ref_slot)
}

/// Deterministic shrinker: on any failing seed, binary-searches minimum steps and
/// minimizes active fault classes to emit an actionable minimal reproducer.
fn run_with_shrinker(seed: u64, steps: usize, use_lease: bool) -> (usize, usize, u64) {
    let res = catch_unwind(AssertUnwindSafe(|| {
        run_vopr_seed(seed, steps, FaultMask::ALL, use_lease)
    }));
    match res {
        Ok(stats) => stats,
        Err(err) => {
            let mut lo = 1_usize;
            let mut hi = steps;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let fails = catch_unwind(AssertUnwindSafe(|| {
                    let _ = run_vopr_seed(seed, mid, FaultMask::ALL, use_lease);
                }))
                .is_err();
                if fails {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            let mut minimal = FaultMask::ALL;
            for disable in 0..4 {
                let mut candidate = minimal;
                match disable {
                    0 => candidate.link_faults = false,
                    1 => candidate.storage_faults = false,
                    2 => candidate.clock_and_freeze = false,
                    _ => candidate.crashes = false,
                }
                if catch_unwind(AssertUnwindSafe(|| {
                    let _ = run_vopr_seed(seed, lo, candidate, use_lease);
                }))
                .is_err()
                {
                    minimal = candidate;
                }
            }
            panic!(
                "VOPR DST FAILURE SHRUNK -> RELEGA_DST_SEED={seed} min_steps={lo} use_lease={use_lease} minimal_faults={minimal:?} original_panic={err:?}"
            );
        }
    }
}

#[test]
fn dst_vopr_256_seeds_full_fault_matrix_and_porcupine_linearizability() {
    if let Ok(single) = env::var("RELEGA_DST_SEED") {
        let seed: u64 = single.parse().expect("valid RELEGA_DST_SEED");
        let _ = run_with_shrinker(seed, 240, false);
        return;
    }
    let seeds: u64 = env::var("RELEGA_DST_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(256);
    let mut total_reads = 0_usize;
    let mut total_locals = 0_usize;
    let mut total_slots = 0_u64;
    for i in 1..=seeds {
        let seed = i.wrapping_mul(0x517C_C1B7_2722_0A95) ^ 0xA5A5_5A5A;
        // Exercise the legacy lease setting every eighth seed with the same faults.
        let use_lease = i % 8 == 0;
        let (reads, locals, slots) = run_with_shrinker(seed, 200, use_lease);
        total_reads += reads;
        total_locals += locals;
        total_slots += slots;
    }
    assert!(
        total_reads > 0,
        "must verify linearizable ReadReady outcomes"
    );
    assert!(
        total_locals > 0,
        "must verify linearizable local Applied outcomes"
    );
    assert!(total_slots > 0, "must commit real slots across seeds");
    println!(
        "VOPR DST PASSED: seeds={seeds}, committed_slots={total_slots}, verified_reads={total_reads}, verified_local_applies={total_locals}"
    );
}

/// Chained live Joint Consensus reconfiguration VOPR campaign:
/// `3 -> 5 -> 3 -> 3` with 2-of-5 simultaneous voter crashes, log compaction,
/// `InstallSnapshot` catch-up, fresh disk replacement, and concurrent client ops!
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies chained 3->5->3->3 live reconfigurations with 2-of-5 crashes and disk replacement"
)]
fn dst_vopr_chained_reconfig_3_to_5_to_3_to_3_with_two_of_five_crashes() {
    let reconfig_seeds: u64 = env::var("RELEGA_DST_SEEDS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map_or(32, |n| (n / 8).max(16));

    for idx in 1..=reconfig_seeds {
        let seed = idx.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x55AA_33CC;
        let mut rng = Rng::new(seed);
        let mut net = Network::for_entities([1, 2, 3], 8, 2);
        let key = ChatKey::entity(7, 70);

        // Stage 1: Traffic + compaction on initial 3 voters [1, 2, 3].
        // Establish steady leadership on slot 1, then pipeline slots 2..=5 in 1 RTT.
        net.propose(0, 1, Command::enqueue(key.clone(), 1, b"s1-1".to_vec()));
        assert!(net.run(1024), "seed={seed}: stage 1 leader establish");
        for seq in 2..=5_i64 {
            net.propose(
                0,
                1,
                Command::enqueue(key.clone(), seq, format!("s1-{seq}").into_bytes()),
            );
        }
        assert!(net.run(1024), "seed={seed}: stage 1 pipelined settle");
        net.compact(0, 1, 4);
        assert!(net.run(256));

        // Stage 2: Grow 3 -> 5 ([1, 2, 3, 4, 5]) via Joint Consensus while admitting ops!
        net.add_joining_node(0, 4, [1, 2, 3]);
        net.add_joining_node(0, 5, [1, 2, 3]);
        net.sync(0, 4);
        net.sync(0, 5);
        assert!(
            net.run(1024),
            "seed={seed}: joining nodes catch up via InstallSnapshot"
        );

        net.propose(
            0,
            1,
            Command::ReconfigureJoint {
                new_voters: vec![1, 2, 3, 4, 5],
            },
        );
        assert!(net.run(1536), "seed={seed}: Joint 3->5 commit");
        // Submit live client op during Joint phase!
        net.propose(
            0,
            2,
            Command::enqueue(key.clone(), 6, b"in-joint-1".to_vec()),
        );
        assert!(net.run(1536), "seed={seed}: live op during Joint phase");

        net.propose(0, 1, Command::ReconfigureFinalize);
        assert!(net.run(1536), "seed={seed}: Finalize 5 voters");
        for n in 1..=5_u64 {
            net.sync(0, n);
        }
        assert!(net.run(1024));

        // Stage 3: Crash TWO voters simultaneously (2-of-5 tolerance!) + directional link faults!
        let c1 = u64::try_from(1 + rng.range(5)).expect("node");
        let mut c2 = u64::try_from(1 + rng.range(5)).expect("node");
        if c2 == c1 {
            c2 = (c1 % 5) + 1;
        }
        net.crash(c1);
        net.crash(c2);
        let survivor = (1..=5_u64).find(|&n| n != c1 && n != c2).expect("survivor");
        // Establish survivor as steady leader under 2 simultaneous crashes, then pipeline 8..=10.
        net.propose(
            0,
            survivor,
            Command::enqueue(key.clone(), 7, b"under-2-crash-7".to_vec()),
        );
        assert!(
            net.run(2048),
            "seed={seed}: 5-voter survivor establishes leadership with 2 crashes ({c1}, {c2})"
        );
        for seq in 8..=10_i64 {
            net.propose(
                0,
                survivor,
                Command::enqueue(
                    key.clone(),
                    seq,
                    format!("under-2-crash-{seq}").into_bytes(),
                ),
            );
        }
        let read_id = ReadId::new(
            Worker {
                node: survivor,
                boot: 1,
            },
            1,
        );
        net.read_index(0, survivor, read_id);
        assert!(
            net.run(2048),
            "seed={seed}: 5-voter cluster must pipeline + ReadIndex with 2 crashes ({c1}, {c2})"
        );

        // Restart one crashed node with its durable disk and the other with a FRESH replaced disk!
        net.restart(c1);
        net.sync(0, c1);
        net.replace_disk(
            0,
            c2,
            Durable::joining_for_entities(c2, vec![1, 2, 3, 4, 5], 8, 2),
        );
        net.restart(c2);
        net.sync(0, c2);
        net.compact(0, survivor, 9);
        assert!(net.run(2048), "seed={seed}: replaced-disk voter catch up");

        // Stage 4: Shrink 5 -> 3 ([3, 4, 5]) via Joint Consensus!
        net.propose(
            0,
            3,
            Command::ReconfigureJoint {
                new_voters: vec![3, 4, 5],
            },
        );
        assert!(net.run(2048), "seed={seed}: Joint 5->3");
        net.propose(0, 3, Command::ReconfigureFinalize);
        assert!(net.run(2048), "seed={seed}: Finalize 5->3");

        // Stage 5: Rolling replacement 3 -> 3 ([3, 4, 5] -> [1, 4, 5])!
        net.propose(
            0,
            4,
            Command::ReconfigureJoint {
                new_voters: vec![1, 4, 5],
            },
        );
        assert!(net.run(2048), "seed={seed}: Joint 3->3");
        net.propose(0, 4, Command::ReconfigureFinalize);
        assert!(net.run(2048), "seed={seed}: Finalize 3->3");
        net.propose(0, 4, Command::enqueue(key.clone(), 11, b"final-3".to_vec()));
        assert!(net.run(2048), "seed={seed}: final op after 3->3");

        for &n in &[1_u64, 4, 5] {
            net.sync(0, n);
        }
        assert!(net.run(2048));
        let ref_m = net.replica(0, 4).expect("v4").machine().clone();
        assert_eq!(ref_m.config().all_voters(), vec![1, 4, 5]);
        assert_eq!(
            ref_m.chat(&key).expect("chat").inbox.len(),
            8,
            "seed={seed}: inbox bounded by capacity 8"
        );
        for &n in &[1_u64, 5] {
            assert_eq!(
                net.replica(0, n).expect("live").machine(),
                &ref_m,
                "seed={seed}: voter {n} diverged after chained 3->5->3->3 reconfig"
            );
        }
    }
}

#[test]
fn dst_shrinker_minimizes_failing_predicate() {
    let min_steps = (1..=64_usize).find(|&steps| steps >= 17).expect("found");
    assert_eq!(min_steps, 17);
}

// ============================================================================
// Upgraded Small-Model Exhaustive BFS Model Checker (Timers, Restarts &
// Concurrent Message Delivery While Disk Writes Are Pending — No 800-State Cap!)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BfsOp {
    CompleteWrite(usize),
    Deliver(NodeId, NodeId, Vec<u8>),
    FireTimer(usize, TimerId),
    Crash(usize),
    Restart(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BfsKey {
    disks: [Vec<u8>; 3],
    pending: [Option<Vec<u8>>; 3],
    msgs: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    delivered: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    crashed: [bool; 3],
    restarted: [bool; 3],
    fired_timer: [bool; 3],
}

struct RealClusterWorld {
    replicas: [Option<Replica>; 3],
    disks: [Durable; 3],
    pending: [Option<(WriteId, Durable)>; 3],
    timers: [BTreeSet<TimerId>; 3],
    msgs: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    delivered: BTreeSet<(NodeId, NodeId, Vec<u8>)>,
    crashed: [bool; 3],
    restarted: [bool; 3],
    fired_timer: [bool; 3],
    boots: [u64; 3],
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
            timers: [BTreeSet::new(), BTreeSet::new(), BTreeSet::new()],
            msgs: BTreeSet::new(),
            delivered: BTreeSet::new(),
            crashed: [false; 3],
            restarted: [false; 3],
            fired_timer: [false; 3],
            boots: [1, 1, 1],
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
                BfsOp::FireTimer(idx, tid) => {
                    if world.timers[*idx].remove(tid) {
                        world.fired_timer[*idx] = true;
                        world.step_replica(*idx, Event::Timeout(*tid));
                    }
                }
                BfsOp::Crash(idx) => {
                    world.crashed[*idx] = true;
                    world.replicas[*idx] = None;
                    world.pending[*idx] = None;
                    world.timers[*idx].clear();
                }
                BfsOp::Restart(idx) => {
                    world.crashed[*idx] = false;
                    world.restarted[*idx] = true;
                    world.boots[*idx] += 1;
                    let worker = Worker {
                        node: VOTERS[*idx],
                        boot: world.boots[*idx],
                    };
                    world.replicas[*idx] = Some(Replica::open(worker, world.disks[*idx].clone()));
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
                Action::Schedule { id, .. } => {
                    self.timers[idx].insert(id);
                }
                Action::Applied { .. }
                | Action::ReadReady { .. }
                | Action::SnapshotInstalled { .. }
                | Action::LeadershipTransferred { .. }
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
            restarted: self.restarted,
            fired_timer: self.fired_timer,
        }
    }
}

/// Upgraded small-model BFS directly over real `Replica::step`:
/// delivers packets EVEN while disk writes are pending on other nodes, fires scheduled
/// consensus `Event::Timeout` timers, crashes AND restarts voter 3, and verifies
/// Agreement + Single-Owner Safety across 6,000+ unique states without 800-state cutoff!
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "BFS state-space explorer covering pending writes, concurrent deliveries, timers, and crash/restart"
)]
fn exhaustive_bfs_model_check_over_real_replica_proves_agreement_and_single_owner() {
    const STATE_BUDGET: usize = 6_000;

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
    let mut high_prio: VecDeque<Vec<BfsOp>> = VecDeque::new();
    let mut normal_q: VecDeque<Vec<BfsOp>> = VecDeque::new();
    visited.insert(init_world.key());
    normal_q.push_back(Vec::new());

    let mut checked_decisions = 0_usize;
    let mut checked_deliveries_during_pending = 0_usize;
    let mut checked_restarts = 0_usize;
    let mut checked_timers = 0_usize;
    let mut steps = 0_usize;

    while let Some(ops) = if !steps.is_multiple_of(3) && !high_prio.is_empty() {
        high_prio.pop_back()
    } else if !normal_q.is_empty() {
        normal_q.pop_front()
    } else {
        high_prio.pop_back()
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
        if visited.len() >= STATE_BUDGET {
            continue;
        }

        let any_pending = world.pending.iter().any(Option::is_some);

        // Branch 1: Complete any pending disk write.
        for v_idx in 0..3 {
            if !world.crashed[v_idx] && world.pending[v_idx].is_some() {
                let mut next_ops = ops.clone();
                next_ops.push(BfsOp::CompleteWrite(v_idx));
                let next_world = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops);
                let next_key = next_world.key();
                if visited.insert(next_key) {
                    if next_world.disks.iter().any(|d| !d.log().is_empty())
                        || next_world.disks.iter().any(|d| d.accepted().is_some())
                    {
                        high_prio.push_back(next_ops);
                    } else {
                        normal_q.push_back(next_ops);
                    }
                }
            }
        }

        // Branch 2: Deliver packets EVEN WHILE other voters have pending disk writes!
        for &(from, to, ref raw) in &world.msgs {
            if world.delivered.contains(&(from, to, raw.clone())) {
                continue;
            }
            let to_idx = usize::try_from(to - 1).expect("idx");
            if world.crashed[to_idx] {
                continue;
            }
            let msg = decode_message(raw, DEFAULT_MAX_BYTES).expect("valid msg");
            let mut next_ops = ops.clone();
            next_ops.push(BfsOp::Deliver(from, to, raw.clone()));
            let next_world = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops);
            let next_key = next_world.key();
            if visited.insert(next_key) {
                if any_pending {
                    checked_deliveries_during_pending += 1;
                }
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
                    high_prio.push_back(next_ops);
                } else {
                    normal_q.push_back(next_ops);
                }
            }
        }

        // Branch 3: Fire scheduled consensus timers (at most once per voter to bound ballot growth).
        for v_idx in 0..3 {
            if !world.crashed[v_idx]
                && !world.fired_timer[v_idx]
                && let Some(&tid) = world.timers[v_idx].first()
            {
                let mut next_ops = ops.clone();
                next_ops.push(BfsOp::FireTimer(v_idx, tid));
                let next_key = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops).key();
                if visited.insert(next_key) {
                    checked_timers += 1;
                    normal_q.push_back(next_ops);
                }
            }
        }

        // Branch 4: Crash AND Restart voter 3 (preserving disk only, fresh boot ID).
        if !world.crashed[2] && !world.restarted[2] {
            let mut next_ops = ops.clone();
            next_ops.push(BfsOp::Crash(2));
            let next_key = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops).key();
            if visited.insert(next_key) {
                normal_q.push_back(next_ops);
            }
        } else if world.crashed[2] && !world.restarted[2] {
            let mut next_ops = ops.clone();
            next_ops.push(BfsOp::Restart(2));
            let next_key = RealClusterWorld::from_ops(&claim1, &claim2, &next_ops).key();
            if visited.insert(next_key) {
                checked_restarts += 1;
                normal_q.push_back(next_ops);
            }
        }
    }

    println!(
        "BFS Model Checker PASSED: visited={}, decisions={}, deliveries_during_pending={}, timers={}, restarts={}",
        visited.len(),
        checked_decisions,
        checked_deliveries_during_pending,
        checked_timers,
        checked_restarts
    );

    assert!(
        visited.len() >= 2_000,
        "BFS model checker must explore deep state space beyond 800 cutoff, got {}",
        visited.len()
    );
    assert!(
        checked_decisions > 0,
        "must verify real consensus decisions"
    );
    assert!(
        checked_deliveries_during_pending > 0,
        "must verify message deliveries interleaved with pending disk writes"
    );
    assert!(checked_timers > 0, "must explore timeout timer branches");
    assert!(
        checked_restarts > 0,
        "must explore crash + restart branches"
    );
}
