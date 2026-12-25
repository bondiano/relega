//! Boundary between the single-partition protocol and its driver.

use alloc::vec::Vec;

use crate::chat::ReceiptScope;
use crate::{Command, NodeId, Outcome, Worker};

/// Totally ordered attempt. A proposer reserves its counter on disk before sending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ballot {
    /// Monotonic counter on the proposing machine.
    pub counter: u64,
    /// Breaks ties between concurrent proposers.
    pub node: NodeId,
}

/// Atomic image of one voter's persistent state. Only the next undecided
/// slot needs a promise and an accepted value. The prefix is retained for replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Durable {
    pub(crate) node: NodeId,
    pub(crate) voters: [NodeId; 3],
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
    /// All voters must agree on membership, receipt scope and limits. Panics for duplicate
    /// IDs or a local identity outside the group.
    pub fn new(node: NodeId, voters: [NodeId; 3], capacity: usize, max_attempts: u32) -> Self {
        let [a, b, c] = voters;
        assert!(a != b && b != c && a != c && voters.contains(&node));
        Self {
            node,
            voters,
            scope: ReceiptScope::Bot,
            capacity,
            max_attempts,
            log: Vec::new(),
            counter: 0,
            promised: None,
            accepted: None,
        }
    }

    /// Bootstrap a voter for commands identified within each entity. Use this
    /// constructor on every voter in the partition. Restart from its saved image.
    pub fn for_entities(
        node: NodeId,
        voters: [NodeId; 3],
        capacity: usize,
        max_attempts: u32,
    ) -> Self {
        Self {
            scope: ReceiptScope::Entity,
            ..Self::new(node, voters, capacity, max_attempts)
        }
    }

    /// Voter node ID that owns this durable disk image.
    pub const fn node(&self) -> NodeId {
        self.node
    }

    /// Fixed voting trio for this partition.
    pub const fn voters(&self) -> [NodeId; 3] {
        self.voters
    }

    /// Configured per-chat inbox capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Configured retry budget per inbox head.
    pub const fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    /// Whether this partition uses entity-scoped command IDs.
    pub const fn is_entity_scope(&self) -> bool {
        matches!(self.scope, ReceiptScope::Entity)
    }

    /// Contiguous learned prefix, excluding any unconfirmed vote.
    pub fn log(&self) -> &[Command] {
        &self.log
    }

    /// Highest promise for the next slot, if any.
    pub fn promised(&self) -> Option<Ballot> {
        self.promised
    }

    /// Last durable vote for the next slot. One vote alone is insufficient to apply it.
    pub fn accepted(&self) -> Option<(Ballot, &Command)> {
        self.accepted
            .as_ref()
            .map(|(ballot, value)| (*ballot, value))
    }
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
}

impl Message {
    pub(crate) fn slot(&self) -> Option<u64> {
        match *self {
            Self::Probe(_) => None,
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
    /// Atomically replace one local image, then return its completion token.
    Persist {
        /// Correlation token.
        id: WriteId,
        /// Prototype storage format, including the entire chosen prefix.
        state: Durable,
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
    /// Busy proposer or insufficient recovery evidence. No local round started.
    Retry(Command),
    /// Stop this process and recover from stable storage.
    Halted,
}
