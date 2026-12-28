//! Boundary between the single-partition protocol and its driver.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use crate::chat::ReceiptScope;
use crate::{Command, Machine, NodeId, Outcome, Worker};

/// Totally ordered attempt. A proposer reserves its counter on disk before sending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ballot {
    /// Monotonic counter on the proposing machine.
    pub counter: u64,
    /// Breaks ties between concurrent proposers.
    pub node: NodeId,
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
    /// Build a validated single-group voter configuration.
    ///
    /// # Panics
    ///
    /// Panics if `voters` is empty or contains duplicate node IDs.
    pub fn single(voters: impl Into<Vec<NodeId>>) -> Self {
        let voters = voters.into();
        assert!(
            Self::is_valid_group(&voters),
            "voter group must be non-empty and contain unique node IDs"
        );
        Self::Single(voters)
    }

    /// Build a validated joint voter configuration.
    ///
    /// # Panics
    ///
    /// Panics if either `old` or `new` is empty or contains duplicate node IDs.
    pub fn joint(old: impl Into<Vec<NodeId>>, new: impl Into<Vec<NodeId>>) -> Self {
        let old = old.into();
        let new = new.into();
        assert!(
            Self::is_valid_group(&old) && Self::is_valid_group(&new),
            "joint voter groups must be non-empty and contain unique node IDs"
        );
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

    /// Deduplicated list of every voter participating in this configuration.
    #[must_use]
    pub fn all_voters(&self) -> Vec<NodeId> {
        match self {
            Self::Single(voters) => voters.clone(),
            Self::Joint { old, new } => {
                let mut out = old.clone();
                for &node in new {
                    if !out.contains(&node) {
                        out.push(node);
                    }
                }
                out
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

/// Atomic image of one voter's persistent state.
///
/// Only the next undecided slot needs a promise and an accepted value. Entries up to
/// `base_slot` are folded into `base_snapshot` during compaction while the remaining
/// suffix lives in `log`.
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
    pub(crate) log: Vec<Command>,
    pub(crate) counter: u64,
    pub(crate) promised: Option<Ballot>,
    pub(crate) accepted: Option<(Ballot, Command)>,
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
            base_config: VoterConfig::Single(voters),
            base_snapshot: None,
            scope,
            capacity,
            max_attempts,
            log: Vec::new(),
            counter: 0,
            promised: None,
            accepted: None,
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

    /// Highest promise for the next slot, if any.
    #[must_use]
    pub const fn promised(&self) -> Option<Ballot> {
        self.promised
    }

    /// Last durable vote for the next slot. One vote alone is insufficient to apply it.
    #[must_use]
    pub fn accepted(&self) -> Option<(Ballot, &Command)> {
        self.accepted
            .as_ref()
            .map(|(ballot, value)| (*ballot, value))
    }

    pub(crate) fn base_machine(&self) -> Machine {
        if let Some(snap) = &self.base_snapshot {
            (**snap).clone()
        } else {
            Machine::with_config(
                self.capacity,
                self.max_attempts,
                self.scope,
                self.base_config_version,
                self.base_config.clone(),
            )
        }
    }

    /// Apply one incremental [`WalDelta`] in place without cloning the snapshot or log.
    ///
    /// Idempotent across WAL replay after crashes between snapshot replacement and WAL truncation.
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
                if slot == self.last_slot().saturating_add(1)
                    && let Some((acc_ballot, cmd)) = accepted
                    && self
                        .accepted
                        .as_ref()
                        .is_none_or(|(prev, _)| acc_ballot >= *prev)
                {
                    self.accepted = Some((acc_ballot, cmd));
                }
            }
            WalDelta::Commit { slot, command } => {
                if slot == self.last_slot().saturating_add(1) {
                    self.log.push(command);
                    // Preserve monotonic `promised` across slots for Multi-Paxos steady-state leader.
                    self.accepted = None;
                }
            }
            WalDelta::ReplaceImage(image) => {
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
        /// Undecided log slot when the ballot was reserved.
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
        /// Optional accepted vote for `slot`.
        accepted: Option<(Ballot, Command)>,
    },
    /// Durably commit one chosen command at `slot` (clears `accepted`, keeps `promised`).
    Commit {
        /// One-based committed log slot.
        slot: u64,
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
    /// Request a promise for the first phase.
    Prepare {
        /// Log position.
        slot: u64,
        /// Attempt reserved by the sender.
        ballot: Ballot,
    },
    /// A durable promise, including any previous vote in this slot.
    Promise {
        /// Log position.
        slot: u64,
        /// Attempt promised.
        ballot: Ballot,
        /// Earlier vote, if present.
        accepted: Option<(Ballot, Command)>,
    },
    /// Request a vote on the value selected from a quorum of promises.
    Accept {
        /// Log position.
        slot: u64,
        /// Current attempt.
        ballot: Ballot,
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
}

impl Message {
    pub(crate) const fn slot(&self) -> Option<u64> {
        match *self {
            Self::Probe(_) | Self::InstallSnapshot(_) => None,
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
    /// Attempt a local operation. Only one proposal can be active per voter.
    Propose(Command),
    /// Authenticated delivery, including local loopback.
    Received {
        /// Stable sender identity.
        from: NodeId,
        /// Packet for this group.
        message: Message,
    },
    /// The complete image is now durable.
    Persisted(WriteId),
    /// Persistence failed or its outcome is uncertain. Stop until reopened.
    StorageFailed(WriteId),
    /// A previously scheduled timer fired.
    Timeout(TimerId),
    /// Request missing decisions from peers. Propose a barrier to recover unannounced votes.
    Sync,
    /// Atomically fold committed log entries up to `up_to_slot` (inclusive) into the local
    /// durable snapshot without dropping active tickets, epochs, queues, receipts, or vote
    /// metadata.
    Compact(u64),
}

/// Work for a network, storage and timer driver. Handle actions in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Deliver to a voter, including the local voter.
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
    /// One newly durable decision. Only the initiating voter reports a local result.
    Applied {
        /// One-based log position.
        slot: u64,
        /// Ordered operation.
        command: Command,
        /// Result, including ordered rejections.
        outcome: Outcome,
        /// True for the completion of this process's pending request.
        local: bool,
    },
    /// Busy proposer, non-voting observer, or insufficient recovery evidence.
    Retry(Command),
    /// Stop this process and recover from stable storage.
    Halted,
}
