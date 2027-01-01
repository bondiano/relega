//! Boundary between the single-partition protocol and its driver.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::chat::{ExhaustedPolicy, ReceiptScope};
use crate::{Command, Machine, NodeId, Outcome, Worker};

/// Totally ordered attempt. A proposer reserves its counter on disk before sending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ballot {
    /// Monotonic counter on the proposing machine.
    pub counter: u64,
    /// Breaks ties between concurrent proposers.
    pub node: NodeId,
}

/// Unique identity of one client proposal originating on a specific process incarnation.
///
/// Carried alongside the proposed command through `Accept`, `Promise`, `Commit`, and `Learn`
/// so a lagging replica never falsely completes a newer local proposal against a historical
/// `Learn` entry with structurally identical command bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProposalId {
    /// Incarnation that originated this proposal.
    pub worker: Worker,
    /// Monotonic per-incarnation proposal sequence number.
    pub seq: u64,
}

impl ProposalId {
    /// Sentinel zero proposal ID for legacy/synthetic log entries.
    pub const ZERO: Self = Self {
        worker: Worker { node: 0, boot: 0 },
        seq: 0,
    };

    /// Construct a proposal identity from `(worker, seq)`.
    #[must_use]
    pub const fn new(worker: Worker, seq: u64) -> Self {
        Self { worker, seq }
    }
}

/// Opaque correlation token for a linearizable [`Event::ReadIndex`] request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReadId(pub(crate) Worker, pub(crate) u64);

impl ReadId {
    /// Construct a `ReadId` scoped to `worker` and monotonic sequence `seq`.
    #[must_use]
    pub const fn new(worker: Worker, seq: u64) -> Self {
        Self(worker, seq)
    }

    /// Incarnation that originated this read request.
    #[must_use]
    pub const fn worker(self) -> Worker {
        self.0
    }

    /// Monotonic sequence number within `worker`.
    #[must_use]
    pub const fn seq(self) -> u64 {
        self.1
    }
}

/// Tuning parameters for [`crate::Replica`] consensus pipelining, retries, leases, and probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplicaConfig {
    /// Maximum concurrent undecided consensus slots pipelined by a steady-state leader (`>= 1`).
    pub pipeline_window: usize,
    /// Base retry delay in driver ticks for consensus rounds.
    pub retry_base_ticks: u64,
    /// Per-voter rank stagger in driver ticks for consensus retries.
    pub retry_step_ticks: u64,
    /// Per-voter liveness ping timeout in driver ticks.
    pub probe_ping_ticks: u64,
    /// Overall owner-recovery probe timeout in driver ticks.
    pub probe_attempt_ticks: u64,
    /// Opt-in leader lease duration in monotonic driver ticks (`None` uses clock-free quorum
    /// `ReadIndex` for every read). When `Some(lease)`, followers enforce a strictly longer
    /// election holdoff (`effective_follower_holdoff_ticks`) and leaders anchor lease expiry
    /// to request send time (`sent_tick`), guaranteeing linearizable 0-RTT reads under bounded
    /// clock drift (`max_clock_drift_ppm`).
    pub leader_lease_ticks: Option<u64>,
    /// Explicit follower election-holdoff window in ticks (`0` auto-derives the drift-safe
    /// minimum from `leader_lease_ticks` and `max_clock_drift_ppm`).
    pub follower_holdoff_ticks: u64,
    /// Maximum tolerated relative clock drift between voters in parts per million (default 50,000 = 5%).
    pub max_clock_drift_ppm: u32,
    /// Maximum queued events buffered while a WAL write is in flight.
    pub max_waiting_events: usize,
    /// Maximum concurrent in-flight `ReadIndex` requests queued on this replica.
    pub max_pending_reads: usize,
    /// Maximum concurrent owner-recovery probe attempts tracked by this replica.
    pub max_probe_candidates: usize,
    /// Maximum displaced local proposals retained for automatic re-submission.
    pub max_displaced_local: usize,
    /// Enable read-only Phase 0 `PreVote` (`PrePrepare`/`PrePromise`, zero WAL writes) before
    /// reserving a higher ballot, preventing returning partitioned nodes from disrupting a live leader.
    pub enable_pre_vote: bool,
}

impl Default for ReplicaConfig {
    fn default() -> Self {
        Self {
            pipeline_window: 32,
            retry_base_ticks: 16,
            retry_step_ticks: 8,
            probe_ping_ticks: 6,
            probe_attempt_ticks: 16,
            leader_lease_ticks: None,
            follower_holdoff_ticks: 0,
            max_clock_drift_ppm: 50_000,
            max_waiting_events: 4096,
            max_pending_reads: 4096,
            max_probe_candidates: 256,
            max_displaced_local: 1024,
            enable_pre_vote: false,
        }
    }
}

impl ReplicaConfig {
    /// Enable or disable read-only `PreVote` before ballot reservation.
    #[must_use]
    pub const fn with_pre_vote(mut self, enabled: bool) -> Self {
        self.enable_pre_vote = enabled;
        self
    }
    /// Effective follower election-holdoff window in monotonic ticks when [`Self::leader_lease_ticks`]
    /// is enabled, strictly exceeding the leader's lease duration under `max_clock_drift_ppm`.
    #[must_use]
    pub fn effective_follower_holdoff_ticks(&self) -> Option<u64> {
        let lease = self.leader_lease_ticks?;
        if lease == 0 {
            return None;
        }
        let drift = u128::from(self.max_clock_drift_ppm.min(500_000));
        let num = 1_000_000_u128.saturating_add(drift);
        let den = 1_000_000_u128.saturating_sub(drift);
        let scaled = u128::from(lease).saturating_mul(num).div_ceil(den);
        let min_safe = u64::try_from(scaled).unwrap_or(u64::MAX).saturating_add(2);
        Some(self.follower_holdoff_ticks.max(min_safe))
    }
}

/// Dynamic voter membership for one partition, supporting two-phase Joint Consensus
/// (`Single(old)` -> `Joint { old, new }` -> `Single(new)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoterConfig {
    /// Single voting set; requires a strict majority (`> voters.len() / 2`).
    Single(Vec<NodeId>),
    /// Transitional joint configuration; requires strict majorities of BOTH `old` and `new`.
    Joint {
        /// Outgoing voting group.
        old: Vec<NodeId>,
        /// Incoming voting group.
        new: Vec<NodeId>,
    },
}

impl VoterConfig {
    /// Build a validated, canonically ordered single-group voter configuration.
    ///
    /// # Panics
    ///
    /// Panics if `voters` is empty or contains duplicate node IDs.
    pub fn single(voters: impl Into<Vec<NodeId>>) -> Self {
        let mut voters = voters.into();
        assert!(
            Self::is_valid_group(&voters),
            "voter group must be non-empty and contain unique node IDs"
        );
        voters.sort_unstable();
        Self::Single(voters)
    }

    /// Build a validated, canonically ordered joint voter configuration.
    ///
    /// # Panics
    ///
    /// Panics if either `old` or `new` is empty or contains duplicate node IDs.
    pub fn joint(old: impl Into<Vec<NodeId>>, new: impl Into<Vec<NodeId>>) -> Self {
        let mut old = old.into();
        let mut new = new.into();
        assert!(
            Self::is_valid_group(&old) && Self::is_valid_group(&new),
            "joint voter groups must be non-empty and contain unique node IDs"
        );
        old.sort_unstable();
        new.sort_unstable();
        Self::Joint { old, new }
    }

    /// Verify a candidate voter list is non-empty and has no duplicates.
    #[must_use]
    pub fn is_valid_group(voters: &[NodeId]) -> bool {
        if voters.is_empty() {
            return false;
        }
        let mut seen = BTreeSet::new();
        voters.iter().all(|&id| seen.insert(id))
    }

    /// Verify all voter groups inside this configuration are valid.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Single(voters) => Self::is_valid_group(voters),
            Self::Joint { old, new } => Self::is_valid_group(old) && Self::is_valid_group(new),
        }
    }

    /// Whether this configuration is currently in the transitional Joint Consensus phase.
    #[must_use]
    pub const fn is_joint(&self) -> bool {
        matches!(self, Self::Joint { .. })
    }

    /// Whether `node` has voting rights in this configuration.
    #[must_use]
    pub fn is_member(&self, node: NodeId) -> bool {
        match self {
            Self::Single(voters) => voters.contains(&node),
            Self::Joint { old, new } => old.contains(&node) || new.contains(&node),
        }
    }

    /// Deduplicated, sorted list of every voter participating in this configuration.
    #[must_use]
    pub fn all_voters(&self) -> Vec<NodeId> {
        match self {
            Self::Single(voters) => {
                let mut out = voters.clone();
                out.sort_unstable();
                out
            }
            Self::Joint { old, new } => {
                let mut set = BTreeSet::new();
                for &node in old.iter().chain(new.iter()) {
                    set.insert(node);
                }
                set.into_iter().collect()
            }
        }
    }

    /// Primary active voter slice (`voters` for `Single`, `new` for `Joint`).
    #[must_use]
    pub fn primary_voters(&self) -> &[NodeId] {
        match self {
            Self::Single(voters) | Self::Joint { new: voters, .. } => voters,
        }
    }

    /// Whether `responders` forms a quorum under this configuration.
    #[must_use]
    pub fn is_quorum(&self, responders: &BTreeSet<NodeId>) -> bool {
        match self {
            Self::Single(voters) => is_majority(voters, responders),
            Self::Joint { old, new } => {
                is_majority(old, responders) && is_majority(new, responders)
            }
        }
    }

    /// Deterministic rank of `node` within `all_voters()` for retry staggering.
    #[must_use]
    pub fn rank(&self, node: NodeId) -> Option<usize> {
        self.all_voters().iter().position(|&id| id == node)
    }
}

fn is_majority(group: &[NodeId], responders: &BTreeSet<NodeId>) -> bool {
    if group.is_empty() {
        return false;
    }
    let count = group.iter().filter(|id| responders.contains(id)).count();
    count.saturating_mul(2) > group.len()
}

/// Complete recoverable image of a compacted partition prefix for [`Message::InstallSnapshot`].
/// Preserves all active tickets, owner epochs, inboxes, outboxes, retained
/// receipts, and active voter configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionSnapshot {
    /// Highest committed slot folded into `machine`.
    pub base_slot: u64,
    /// Dynamic membership epoch at `base_slot`.
    pub config_version: u64,
    /// Active [`VoterConfig`] at `base_slot`.
    pub config: VoterConfig,
    /// Exact deterministic partition state at `base_slot`.
    pub machine: Machine,
}

/// One streamed chunk of a large external or MVCC snapshot transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotChunk {
    /// Sender-scoped unique snapshot transfer ID.
    pub snapshot_id: u64,
    /// Highest committed slot covered by this snapshot.
    pub base_slot: u64,
    /// Active configuration version at `base_slot`.
    pub config_version: u64,
    /// Active voter configuration at `base_slot`.
    pub config: VoterConfig,
    /// Byte offset of `data` within the serialized snapshot stream.
    pub offset: u64,
    /// Total byte length of the serialized snapshot stream.
    pub total_bytes: u64,
    /// Chunk payload bytes.
    pub data: Vec<u8>,
    /// True for the final chunk completing the snapshot transfer.
    pub is_last: bool,
}

/// Atomic image of one voter's persistent state.
///
/// Entries up to `base_slot` are folded into `base_snapshot` during compaction while
/// the remaining committed suffix lives in `log`. Undecided pipelined slot votes live
/// in `accepted_window`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Durable {
    pub(crate) node: NodeId,
    pub(crate) base_slot: u64,
    pub(crate) base_config_version: u64,
    pub(crate) base_config: VoterConfig,
    pub(crate) base_snapshot: Option<Box<Machine>>,
    pub(crate) scope: ReceiptScope,
    pub(crate) capacity: usize,
    pub(crate) max_attempts: u32,
    pub(crate) exhausted_policy: ExhaustedPolicy,
    pub(crate) log: Vec<Command>,
    pub(crate) log_proposals: Vec<ProposalId>,
    pub(crate) counter: u64,
    pub(crate) promised: Option<Ballot>,
    pub(crate) accepted_window: BTreeMap<u64, (Ballot, ProposalId, Command)>,
}

impl Durable {
    /// Bootstrap a Telegram voter once. Reopen its saved image on subsequent boots.
    ///
    /// All voters must agree on membership, receipt scope and limits.
    ///
    /// # Panics
    ///
    /// Panics if `voters` is empty, has duplicate IDs, or does not contain `node`.
    pub fn new(
        node: NodeId,
        voters: impl Into<Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        let voters = voters.into();
        assert!(
            VoterConfig::is_valid_group(&voters) && voters.contains(&node),
            "voter list must be non-empty, unique, and contain node {node}"
        );
        Self::from_parts(node, voters, ReceiptScope::Bot, capacity, max_attempts)
    }

    /// Bootstrap a voter for commands identified within each entity. Use this
    /// constructor on every voter in the partition. Restart from its saved image.
    ///
    /// # Panics
    ///
    /// Panics if `voters` is empty, has duplicate IDs, or does not contain `node`.
    pub fn for_entities(
        node: NodeId,
        voters: impl Into<Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        let voters = voters.into();
        assert!(
            VoterConfig::is_valid_group(&voters) && voters.contains(&node),
            "voter list must be non-empty, unique, and contain node {node}"
        );
        Self::from_parts(node, voters, ReceiptScope::Entity, capacity, max_attempts)
    }

    /// Bootstrap a joining node that is NOT yet in `initial_voters` so it can catch up
    /// via `Learn` / `InstallSnapshot` before `ReconfigureJoint` adds it to the quorum.
    ///
    /// # Panics
    ///
    /// Panics if `initial_voters` is empty or contains duplicate IDs.
    pub fn joining(
        node: NodeId,
        initial_voters: impl Into<Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        let voters = initial_voters.into();
        assert!(
            VoterConfig::is_valid_group(&voters),
            "initial voter list must be non-empty and unique"
        );
        Self::from_parts(node, voters, ReceiptScope::Bot, capacity, max_attempts)
    }

    /// Entity-scoped counterpart of [`Self::joining`].
    ///
    /// # Panics
    ///
    /// Panics if `initial_voters` is empty or contains duplicate IDs.
    pub fn joining_for_entities(
        node: NodeId,
        initial_voters: impl Into<Vec<NodeId>>,
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        let voters = initial_voters.into();
        assert!(
            VoterConfig::is_valid_group(&voters),
            "initial voter list must be non-empty and unique"
        );
        Self::from_parts(node, voters, ReceiptScope::Entity, capacity, max_attempts)
    }

    /// Override the partition's [`ExhaustedPolicy`] prior to bootstrapping.
    #[must_use]
    pub const fn with_exhausted_policy(mut self, policy: ExhaustedPolicy) -> Self {
        self.exhausted_policy = policy;
        self
    }

    fn from_parts(
        node: NodeId,
        voters: Vec<NodeId>,
        scope: ReceiptScope,
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        Self {
            node,
            base_slot: 0,
            base_config_version: 1,
            base_config: VoterConfig::single(voters),
            base_snapshot: None,
            scope,
            capacity,
            max_attempts,
            exhausted_policy: ExhaustedPolicy::Pause,
            log: Vec::new(),
            log_proposals: Vec::new(),
            counter: 0,
            promised: None,
            accepted_window: BTreeMap::new(),
        }
    }

    /// Voter node ID that owns this durable disk image.
    #[must_use]
    pub const fn node(&self) -> NodeId {
        self.node
    }

    /// Highest committed slot folded into [`Self::base_snapshot`] (zero before compaction).
    #[must_use]
    pub const fn base_slot(&self) -> u64 {
        self.base_slot
    }

    /// Dynamic configuration epoch at [`Self::base_slot`].
    #[must_use]
    pub const fn base_config_version(&self) -> u64 {
        self.base_config_version
    }

    /// Active voter configuration at [`Self::base_slot`].
    #[must_use]
    pub const fn base_config(&self) -> &VoterConfig {
        &self.base_config
    }

    /// Primary active voters at [`Self::base_slot`].
    #[must_use]
    pub fn voters(&self) -> &[NodeId] {
        self.base_config.primary_voters()
    }

    /// Compacted partition snapshot at [`Self::base_slot`], if any.
    #[must_use]
    pub fn base_snapshot(&self) -> Option<&Machine> {
        self.base_snapshot.as_deref()
    }

    /// Configured per-chat inbox capacity.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Configured retry budget per inbox head.
    #[must_use]
    pub const fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    /// Configured policy when an inbox head hits `max_attempts`.
    #[must_use]
    pub const fn exhausted_policy(&self) -> ExhaustedPolicy {
        self.exhausted_policy
    }

    /// Whether this partition uses entity-scoped command IDs.
    #[must_use]
    pub const fn is_entity_scope(&self) -> bool {
        matches!(self.scope, ReceiptScope::Entity)
    }

    /// Contiguous learned suffix after [`Self::base_slot`], excluding any unconfirmed vote.
    #[must_use]
    pub fn log(&self) -> &[Command] {
        &self.log
    }

    /// Originating [`ProposalId`]s aligned 1:1 with [`Self::log`].
    #[must_use]
    pub fn log_proposals(&self) -> &[ProposalId] {
        &self.log_proposals
    }

    /// Highest committed slot durable on this image (`base_slot + log.len()`).
    #[must_use]
    pub fn last_slot(&self) -> u64 {
        self.base_slot.saturating_add(self.log.len() as u64)
    }

    /// Monotonic local ballot counter reserved on disk across compaction and snapshot installs.
    #[must_use]
    pub const fn counter(&self) -> u64 {
        self.counter
    }

    /// Highest promise across all slots, if any.
    #[must_use]
    pub const fn promised(&self) -> Option<Ballot> {
        self.promised
    }

    /// Last durable vote for the next undecided slot (`last_slot() + 1`), if any.
    #[must_use]
    pub fn accepted(&self) -> Option<(Ballot, &Command)> {
        let next_slot = self.last_slot().saturating_add(1);
        self.accepted_window
            .get(&next_slot)
            .map(|(ballot, _, cmd)| (*ballot, cmd))
    }

    /// Durable accepted vote for a specific undecided `slot`, if present.
    #[must_use]
    pub fn accepted_for_slot(&self, slot: u64) -> Option<(Ballot, ProposalId, &Command)> {
        self.accepted_window
            .get(&slot)
            .map(|(ballot, prop_id, cmd)| (*ballot, *prop_id, cmd))
    }

    /// All undecided accepted slot votes currently persisted on disk.
    #[must_use]
    pub const fn accepted_window(&self) -> &BTreeMap<u64, (Ballot, ProposalId, Command)> {
        &self.accepted_window
    }

    pub(crate) fn base_machine(&self) -> Machine {
        if let Some(snap) = &self.base_snapshot {
            (**snap).clone()
        } else {
            Machine::with_config(
                self.capacity,
                self.max_attempts,
                self.exhausted_policy,
                self.scope,
                self.base_config_version,
                self.base_config.clone(),
            )
        }
    }

    /// Apply one incremental [`WalDelta`] in place without cloning the snapshot or log.
    ///
    /// Strictly idempotent and monotonic across WAL replay after crashes between
    /// snapshot replacement and WAL truncation: older snapshots can never regress
    /// `base_slot`, `last_slot()`, `counter`, or `promised`.
    pub fn apply_delta(&mut self, delta: WalDelta) {
        match delta {
            WalDelta::ReserveBallot {
                counter, promised, ..
            } => {
                if counter > self.counter {
                    self.counter = counter;
                }
                if self.promised.is_none_or(|p| promised > p) {
                    self.promised = Some(promised);
                }
            }
            WalDelta::Vote {
                slot,
                promised,
                accepted,
            } => {
                if self.promised.is_none_or(|p| promised > p) {
                    self.promised = Some(promised);
                }
                if slot > self.last_slot()
                    && let Some((acc_ballot, prop_id, cmd)) = accepted
                    && self
                        .accepted_window
                        .get(&slot)
                        .is_none_or(|(prev, _, _)| acc_ballot >= *prev)
                {
                    self.accepted_window
                        .insert(slot, (acc_ballot, prop_id, cmd));
                }
            }
            WalDelta::Commit {
                slot,
                proposal_id,
                command,
            } => {
                if slot == self.last_slot().saturating_add(1) {
                    self.log.push(command);
                    self.log_proposals.push(proposal_id);
                    // Preserve monotonic `promised` across slots for Multi-Paxos steady leader.
                    self.accepted_window.remove(&slot);
                }
            }
            WalDelta::ReplaceImage(mut image) => {
                let merged_counter = self.counter.max(image.counter);
                let merged_promised = match (self.promised, image.promised) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                if image.base_slot < self.base_slot || image.last_slot() < self.last_slot() {
                    // Reject stale snapshot regression during out-of-order WAL replay while
                    // preserving monotonic ballot metadata.
                    self.counter = merged_counter;
                    self.promised = merged_promised;
                    return;
                }
                image.counter = merged_counter;
                image.promised = merged_promised;
                let cutoff = image.last_slot();
                for (slot, entry) in &self.accepted_window {
                    if *slot > cutoff
                        && image
                            .accepted_window
                            .get(slot)
                            .is_none_or(|(b, _, _)| entry.0 > *b)
                    {
                        image.accepted_window.insert(*slot, entry.clone());
                    }
                }
                *self = image;
            }
        }
    }
}

/// Incremental durable mutation emitted by [`crate::Replica`] and appended to the
/// write-ahead log in `O(1)` without cloning or rewriting the full partition image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalDelta {
    /// Reserve a strictly higher local ballot counter and promise it for slots `>= slot`.
    ReserveBallot {
        /// First undecided log slot when the ballot was reserved.
        slot: u64,
        /// Newly reserved monotonic local ballot counter.
        counter: u64,
        /// Newly promised ballot (`(counter, node)`).
        promised: Ballot,
    },
    /// Persist a promise (and optional accepted vote) for `slot`.
    Vote {
        /// Target undecided log slot.
        slot: u64,
        /// Monotonic promised ballot for slots `>= slot`.
        promised: Ballot,
        /// Optional accepted vote `(ballot, proposal_id, command)` for `slot`.
        accepted: Option<(Ballot, ProposalId, Command)>,
    },
    /// Durably commit one chosen command at `slot` (clears `accepted_window[slot]`, keeps `promised`).
    Commit {
        /// One-based committed log slot.
        slot: u64,
        /// Originating proposal identity for exact `local: true` correlation.
        proposal_id: ProposalId,
        /// Chosen command for `slot`.
        command: Command,
    },
    /// Atomically replace the full durable base snapshot and log (compaction or `InstallSnapshot`).
    ReplaceImage(Durable),
}

/// Authenticated, partition-scoped traffic. Slot numbers start at one.
/// Drivers must check cluster, partition, configuration and sender before delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Ephemeral checks preceding a recovery proposal, independent of the log slot.
    Probe(Probe),
    /// Request a promise for `slots >= slot` in Phase 1.
    Prepare {
        /// First undecided log position.
        slot: u64,
        /// Attempt reserved by the sender.
        ballot: Ballot,
    },
    /// A durable promise, including any accepted votes for slots `>= slot`.
    Promise {
        /// First log position requested by `Prepare`.
        slot: u64,
        /// Attempt promised.
        ballot: Ballot,
        /// Earlier accepted votes `(slot, ballot, proposal_id, command)` at or above `slot`.
        accepted: Vec<(u64, Ballot, ProposalId, Command)>,
    },
    /// Request a vote on the value selected for `slot`.
    Accept {
        /// Log position.
        slot: u64,
        /// Current attempt.
        ballot: Ballot,
        /// Originating proposal identity.
        proposal_id: ProposalId,
        /// The single value for this attempt.
        command: Command,
    },
    /// Confirmation of a durable vote for a unique ballot.
    Accepted {
        /// Log position.
        slot: u64,
        /// Attempt accepted.
        ballot: Ballot,
    },
    /// A competing attempt already has a higher promise.
    Reject {
        /// Log position.
        slot: u64,
        /// Attempt rejected.
        ballot: Ballot,
        /// Lower bound for the next attempt.
        promised: Ballot,
    },
    /// Announce or retransmit a chosen entry. Voters are trusted to report only decisions.
    Learn {
        /// Log position.
        slot: u64,
        /// Originating proposal identity.
        proposal_id: ProposalId,
        /// Chosen value.
        command: Command,
    },
    /// Request the next missing decision.
    Sync {
        /// First missing log position.
        slot: u64,
    },
    /// Transfer a compacted partition snapshot to a lagging or joining replica.
    InstallSnapshot(PartitionSnapshot),
    /// Stream one chunk of a large external/MVCC snapshot.
    InstallSnapshotChunk(SnapshotChunk),
    /// Clock-free quorum `ReadIndex` leadership confirmation heartbeat (zero WAL/fsync).
    ReadHeartbeat {
        /// Steady-state leader ballot being confirmed.
        ballot: Ballot,
        /// Read correlation identifier.
        read_id: ReadId,
        /// Leader's committed slot at the time the read started.
        commit_slot: u64,
    },
    /// Voter confirmation that `disk.promised <= ballot` for `read_id` (in-memory only).
    ReadHeartbeatAck {
        /// Confirmed leader ballot.
        ballot: Ballot,
        /// Matching read correlation identifier.
        read_id: ReadId,
    },
    /// Advisory leadership transfer handoff during graceful drain.
    TransferLeadership {
        /// Outgoing steady leader stepping down.
        from: NodeId,
        /// Target voter invited to assume leadership immediately.
        target: NodeId,
    },
    /// Read-only Phase 0 `PreVote` probe (zero WAL writes on sender and receiver) verifying a
    /// candidate would win a Phase 1 quorum before bumping ballots and disrupting an active leader.
    PrePrepare {
        /// First undecided log position proposed by the candidate.
        slot: u64,
        /// Candidate ballot to check against voters' `promised` and lease holdoff.
        ballot: Ballot,
        /// Highest committed log slot currently durable on the candidate.
        last_slot: u64,
    },
    /// Read-only reply to [`Self::PrePrepare`] (zero WAL writes).
    PrePromise {
        /// Target log slot echoed from `PrePrepare`.
        slot: u64,
        /// Candidate ballot echoed from `PrePrepare`.
        ballot: Ballot,
        /// True iff the voter would currently promise `ballot` (not lease-held and log up to date).
        granted: bool,
    },
    /// Batched contiguous catch-up range of chosen log entries starting at `start_slot` (1 RTT).
    LearnRange {
        /// One-based starting slot of the first entry in `entries`.
        start_slot: u64,
        /// Contiguous chosen `(proposal_id, command)` entries for `start_slot..start_slot+entries.len()`.
        entries: Vec<(ProposalId, Command)>,
    },
}

impl Message {
    pub(crate) const fn slot(&self) -> Option<u64> {
        match *self {
            Self::Probe(_)
            | Self::InstallSnapshot(_)
            | Self::InstallSnapshotChunk(_)
            | Self::ReadHeartbeat { .. }
            | Self::ReadHeartbeatAck { .. }
            | Self::TransferLeadership { .. }
            | Self::PrePrepare { .. }
            | Self::PrePromise { .. }
            | Self::LearnRange { .. } => None,
            Self::Prepare { slot, .. }
            | Self::Promise { slot, .. }
            | Self::Accept { slot, .. }
            | Self::Accepted { slot, .. }
            | Self::Reject { slot, .. }
            | Self::Learn { slot, .. }
            | Self::Sync { slot } => Some(slot),
        }
    }
}

/// Liveness checks for a single recovery attempt. A timeout only supplies
/// evidence to the proposer. Authority changes through the replicated log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// Ask a voter to check the suspected process for this attempt.
    Check(TimerId, Worker),
    /// Challenge a particular boot using the checking voter's local timer.
    Ping(TimerId, Worker),
    /// The exact process answered the challenge.
    Pong(TimerId),
    /// One voter timed out on this recovery attempt.
    Miss(TimerId),
}

/// Opaque completion token scoped to one process incarnation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WriteId(pub(crate) Worker, pub(crate) u64);

/// Opaque one-shot timeout token scoped to one process incarnation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TimerId(pub(crate) Worker, pub(crate) u64);

/// One input to [`crate::Replica::step`]. No clock or I/O is read by the protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Attempt a local operation with an automatically allocated [`ProposalId`].
    Propose(Command),
    /// Attempt a local operation tagged with a caller-supplied [`ProposalId`] for pipelined
    /// `O(1)` completion correlation in multi-slot drivers.
    ProposeWithId {
        /// Unique per-incarnation proposal identifier (`ProposalId::worker == replica.worker()`).
        proposal_id: ProposalId,
        /// Command to propose.
        command: Command,
    },
    /// Request a linearizable read barrier at the current committed slot (zero WAL/fsync).
    ReadIndex(ReadId),
    /// Monotonic driver clock tick (used for opt-in `LeaderLease` and follower holdoff).
    Tick(u64),
    /// Authenticated delivery, including local loopback.
    Received {
        /// Stable sender identity.
        from: NodeId,
        /// Packet for this group.
        message: Message,
    },
    /// The emitted WAL mutation is now durable.
    Persisted(WriteId),
    /// Persistence failed or its outcome is uncertain. Stop until reopened.
    StorageFailed(WriteId),
    /// A previously scheduled timer fired.
    Timeout(TimerId),
    /// Request missing decisions from peers.
    Sync,
    /// Atomically fold committed log entries up to `up_to_slot` (inclusive) into the local
    /// durable snapshot without dropping active tickets, epochs, queues, receipts, or vote
    /// metadata.
    Compact(u64),
    /// Step down as steady leader and invite `target` to assume leadership.
    TransferLeadership(NodeId),
}

/// Work for a network, storage and timer driver. Handle actions in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Deliver to a peer or local node.
    Send {
        /// Destination.
        to: NodeId,
        /// Owned packet, safe to queue, duplicate or delay.
        message: Message,
    },
    /// Atomically persist one incremental WAL mutation (or compacted image), then return its token.
    Persist {
        /// Correlation token.
        id: WriteId,
        /// Incremental WAL delta or compacted image replacement.
        delta: WalDelta,
    },
    /// Arrange a one-shot timeout. Stale callbacks are harmless.
    Schedule {
        /// Correlation token.
        id: TimerId,
        /// Delay in driver ticks.
        after: u64,
    },
    /// One newly durable decision. Only the initiating voter reports `local: true`.
    Applied {
        /// One-based log position.
        slot: u64,
        /// Originating [`ProposalId`] recorded for this slot.
        proposal_id: ProposalId,
        /// Ordered operation.
        command: Command,
        /// Result, including ordered rejections.
        outcome: Outcome,
        /// True strictly for the completion of this process's originating proposal.
        local: bool,
    },
    /// Linearizable read request `read_id` is safe to serve from local state at `>= at_slot`.
    ReadReady {
        /// Correlation token from [`Event::ReadIndex`].
        read_id: ReadId,
        /// Committed slot confirmed by a quorum.
        at_slot: u64,
    },
    /// Snapshot installed on this replica, jumping `base_slot` to `base_slot`.
    /// External materialized engines (such as `RedbShardStore`) MUST synchronize their
    /// state up to `base_slot` from `from` before applying subsequent slots.
    SnapshotInstalled {
        /// New compacted base slot durable on this replica.
        base_slot: u64,
        /// Peer that supplied the consensus snapshot.
        from: NodeId,
        /// Active monotonic shard configuration version at `base_slot`.
        config_version: u64,
    },
    /// Steady-state leadership was transferred or stepped down toward `target`.
    LeadershipTransferred {
        /// Target voter invited to take leadership.
        target: NodeId,
    },
    /// Busy proposer, non-voting observer, or insufficient recovery evidence.
    Retry(Command),
    /// Stop this process and recover from stable storage.
    Halted,
}
