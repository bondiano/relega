//! Deterministic application of a partition's chosen commands.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

use crate::{NodeId, VoterConfig, Worker};

/// Stable identity of a dialogue within a bot, or an entity within a namespace.
///
/// The optional canonical `scope` sub-key losslessly distinguishes Telegram senders,
/// business connections, anonymous polls, and custom sub-addresses sharing `(bot, chat)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChatKey {
    /// Telegram bot identifier or entity namespace.
    pub bot: u64,
    /// Telegram chat identifier or entity ID.
    pub chat: i64,
    /// Canonical sub-key within `(bot, chat)` (empty for plain entities or chat-only keys).
    pub scope: String,
}

impl ChatKey {
    /// Address a plain chat within a bot without an extra sub-key.
    #[must_use]
    pub const fn new(bot: u64, chat: i64) -> Self {
        Self {
            bot,
            chat,
            scope: String::new(),
        }
    }

    /// Address a domain entity independently of its worker and transport.
    /// The partition configuration determines the command ID scope.
    #[must_use]
    pub const fn entity(namespace: u64, id: i64) -> Self {
        Self {
            bot: namespace,
            chat: id,
            scope: String::new(),
        }
    }

    /// Address a chat or entity with a canonical versioned sub-key (for example a
    /// Telegram `SessionKey` encoding sender, business connection, or poll ID).
    #[must_use]
    pub fn canonical(bot: u64, chat: i64, scope: impl Into<String>) -> Self {
        Self {
            bot,
            chat,
            scope: scope.into(),
        }
    }
}

/// A specific worker incarnation and its authority over a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    /// Process allowed to request turns.
    pub worker: Worker,
    /// Increases whenever the previous authority is revoked.
    pub epoch: u64,
}

/// Permission to commit the result of one turn within a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    key: ChatKey,
    owner: Owner,
    seq: u64,
}

impl Ticket {
    pub(crate) const fn from_parts(key: ChatKey, owner: Owner, seq: u64) -> Self {
        Self { key, owner, seq }
    }

    /// The chat whose turn this ticket completes.
    #[must_use]
    pub const fn key(&self) -> &ChatKey {
        &self.key
    }

    /// Authority at the time the turn started.
    #[must_use]
    pub const fn owner(&self) -> Owner {
        self.owner
    }

    /// One-based sequence in the chat's inbox.
    #[must_use]
    pub const fn seq(&self) -> u64 {
        self.seq
    }
}

/// One proposed operation. Drivers validate peer identity and readiness.
/// A replica checks liveness before proposing recovery and orders the preconditions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Confirm a prefix of the log without changing a chat.
    Barrier,
    /// Append one input or return the original admission receipt.
    Admit {
        /// Destination.
        key: ChatKey,
        /// Telegram update ID or application command ID, scoped by the partition.
        update_id: i64,
        /// Original serialized input.
        payload: Vec<u8>,
    },
    /// Assign an unowned chat.
    Claim {
        /// Destination.
        key: ChatKey,
        /// Candidate executor.
        worker: Worker,
    },
    /// Reserve the head of the inbox for execution.
    Begin {
        /// Destination.
        key: ChatKey,
        /// Expected authority.
        owner: Owner,
        /// Expected head sequence.
        seq: u64,
    },
    /// Commit the snapshot, cursor and pending effects atomically.
    Finish {
        /// Permission returned by a successful begin.
        ticket: Ticket,
        /// Application-defined serialized state.
        snapshot: Vec<u8>,
        /// Serialized effects in their original order.
        intents: Vec<Vec<u8>>,
    },
    /// Remove the oldest pending intent after the owner has confirmed delivery.
    Ack {
        /// Destination.
        key: ChatKey,
        /// Authority of the sender acknowledging this intent.
        owner: Owner,
        /// Completed turn that produced the intent.
        seq: u64,
        /// Zero-based index of the intent within the turn.
        index: usize,
    },
    /// Revoke a failed turn while preserving its input and attempt count.
    Fail {
        /// Expected running turn.
        ticket: Ticket,
        /// Diagnostic retained until success or another failure.
        reason: Vec<u8>,
    },
    /// Stop starting turns while preparing a handoff.
    Drain {
        /// Destination.
        key: ChatKey,
        /// Expected authority.
        owner: Owner,
        /// Reserved worker.
        to: Worker,
    },
    /// Transfer an idle chat to the prepared worker.
    Activate {
        /// Destination.
        key: ChatKey,
        /// Expected authority.
        owner: Owner,
        /// Worker that confirmed readiness.
        to: Worker,
        /// Cursor of the snapshot read by the new worker.
        done: u64,
    },
    /// Cancel an idle handoff, invalidating any delayed activation.
    Abort {
        /// Destination.
        key: ChatKey,
        /// Expected authority.
        owner: Owner,
        /// Expected snapshot cursor.
        done: u64,
    },
    /// Fence a suspected worker, including its unfinished turn.
    Recover {
        /// Destination.
        key: ChatKey,
        /// Expected authority.
        owner: Owner,
        /// Replacement worker.
        to: Worker,
        /// Cursor of the snapshot read by the replacement.
        done: u64,
    },
    /// Phase 1 of Joint Consensus reconfiguration: enter `Joint { old, new }` requiring
    /// strict majorities of both the outgoing and incoming voter groups.
    ReconfigureJoint {
        /// Target voter group after finalization (must be non-empty with unique IDs).
        new_voters: Vec<NodeId>,
    },
    /// Phase 2 of Joint Consensus reconfiguration: finalize `Joint { old, new }` into
    /// `Single(new)` once the joint configuration is committed.
    ReconfigureFinalize,
    /// Deterministically prune admission receipts strictly below `up_to_update_id_exclusive`,
    /// preserving any receipt still referenced by an unfinished inbox item.
    PruneReceipts {
        /// Bot or entity namespace.
        bot: u64,
        /// `None` for bot-wide receipts, or `Some((chat, scope))` for entity-scoped receipts.
        entity: Option<(i64, String)>,
        /// Exclusive update/command ID threshold below which completed receipts may be pruned.
        up_to_update_id_exclusive: i64,
    },
    /// Group-committed ordered batch of commands executed atomically in a single consensus slot.
    Batch(Vec<Self>),
    /// Deterministically prune acknowledged `committed` reply entries for `key` strictly below
    /// `up_to_seq_exclusive`, preserving any `seq` still referenced in `outbox`.
    PruneCommitted {
        /// Target chat or entity key.
        key: ChatKey,
        /// Exclusive turn sequence threshold below which acknowledged committed entries are pruned.
        up_to_seq_exclusive: u64,
    },
}

impl Command {
    /// Submit a serialized command to an entity partition. Retries must preserve
    /// the ID, destination and payload bytes.
    #[must_use]
    pub const fn enqueue(key: ChatKey, id: i64, payload: Vec<u8>) -> Self {
        Self::Admit {
            key,
            update_id: id,
            payload,
        }
    }

    /// Whether this command may be safely coalesced into a [`Self::Batch`] group commit.
    #[must_use]
    pub const fn is_batchable(&self) -> bool {
        matches!(
            self,
            Self::Admit { .. }
                | Self::Claim { .. }
                | Self::Begin { .. }
                | Self::Finish { .. }
                | Self::Ack { .. }
                | Self::Fail { .. }
                | Self::Drain { .. }
                | Self::Activate { .. }
                | Self::Abort { .. }
                | Self::PruneReceipts { .. }
                | Self::PruneCommitted { .. }
        )
    }

    /// True if this command alters shard voter membership.
    #[must_use]
    pub const fn is_reconfiguration(&self) -> bool {
        matches!(
            self,
            Self::ReconfigureJoint { .. } | Self::ReconfigureFinalize
        )
    }
}

/// Reason an ordered command did not alter the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// All available pending input slots are occupied.
    Full,
    /// This ID already names different data in its receipt scope.
    ConflictingUpdate,
    /// The command's preconditions no longer hold.
    Stale,
    /// The retry budget for the head of the inbox is exhausted.
    Exhausted,
}

/// Result at the point where a chosen command was applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All preceding commands have been applied.
    Barrier,
    /// Newly assigned chat sequence for a fresh input.
    Admitted(u64),
    /// Original chat sequence returned for a confirmed duplicate input (even if inbox is full).
    Duplicate(u64),
    /// Authority after assignment, transfer, cancellation or failure.
    Owned(Owner),
    /// Permission for the worker to execute the head input.
    Begun(Ticket),
    /// The turn and its intents are committed.
    Finished,
    /// The first pending intent was removed from the outbox.
    Acknowledged,
    /// A handoff is pending.
    Draining,
    /// Voter configuration transitioned via Joint Consensus.
    Reconfigured {
        /// New monotonic shard configuration version.
        config_version: u64,
    },
    /// Number of completed receipts deterministically pruned.
    ReceiptsPruned(u64),
    /// Per-command outcomes matching a [`Command::Batch`] in exact submission order.
    Batch(Vec<Self>),
    /// Number of acknowledged committed-reply entries pruned by [`Command::PruneCommitted`].
    CommittedPruned(u64),
    /// No state change.
    Rejected(Rejection),
}

impl Outcome {
    /// Sequence number for either a newly admitted or confirmed duplicate input.
    #[must_use]
    pub const fn admitted_seq(&self) -> Option<u64> {
        match *self {
            Self::Admitted(seq) | Self::Duplicate(seq) => Some(seq),
            _ => None,
        }
    }

    /// True if this outcome matched an existing receipt.
    #[must_use]
    pub const fn is_duplicate(&self) -> bool {
        matches!(self, Self::Duplicate(_))
    }
}

/// Outgoing effect identified by chat key, sequence and index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    /// Sequence of the completed turn.
    pub seq: u64,
    /// Zero-based index within that turn.
    pub index: usize,
    /// Serialized effect.
    pub payload: Vec<u8>,
}

/// Replicated state of one chat, including work in progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chat {
    /// Current authority, if assigned.
    pub owner: Option<Owner>,
    /// Reserved handoff target.
    pub draining_to: Option<Worker>,
    /// Permission held by the executing worker.
    pub running: Option<Ticket>,
    /// Number of starts of the current head.
    pub attempts: u32,
    /// Most recent explicit failure of the current head.
    pub last_failure: Option<Vec<u8>>,
    /// Last completed sequence, initially zero.
    pub done: u64,
    /// State after the last completed turn.
    pub snapshot: Vec<u8>,
    /// Unfinished inputs in admission order, including any running turn.
    pub inbox: VecDeque<(i64, Vec<u8>)>,
    /// Committed effects awaiting external dispatch in FIFO order (`O(1)` pop on `Ack`).
    pub outbox: VecDeque<Intent>,
    /// Committed effects indexed by completed `seq`, retained even after `Ack` until pruned
    /// by [`Command::PruneCommitted`] so authorized clients can fetch committed replies by sequence.
    pub committed: BTreeMap<u64, Vec<Vec<u8>>>,
}

impl Chat {
    fn apply_owned(&mut self, command: &Command, owner: Owner, max_attempts: u32) -> Outcome {
        let ready = self.running.is_none();
        match command {
            Command::Begin { key, seq, .. }
                if ready
                    && self.draining_to.is_none()
                    && !self.inbox.is_empty()
                    && *seq == self.done + 1 =>
            {
                if self.attempts >= max_attempts {
                    return Outcome::Rejected(Rejection::Exhausted);
                }
                let ticket = Ticket {
                    key: key.clone(),
                    owner,
                    seq: *seq,
                };
                self.attempts += 1;
                self.running = Some(ticket.clone());
                Outcome::Begun(ticket)
            }
            Command::Finish {
                ticket,
                snapshot,
                intents,
            } if self.running.as_ref() == Some(ticket) => {
                self.snapshot.clone_from(snapshot);
                self.outbox
                    .extend(intents.iter().enumerate().map(|(index, payload)| Intent {
                        seq: ticket.seq,
                        index,
                        payload: payload.clone(),
                    }));
                self.committed.insert(ticket.seq, intents.clone());
                self.inbox.pop_front();
                self.done = ticket.seq;
                self.attempts = 0;
                self.last_failure = None;
                self.running = None;
                Outcome::Finished
            }
            Command::Ack { seq, index, .. }
                if self
                    .outbox
                    .front()
                    .is_some_and(|intent| intent.seq == *seq && intent.index == *index) =>
            {
                let _ = self.outbox.pop_front();
                Outcome::Acknowledged
            }
            Command::Fail { ticket, reason } if self.running.as_ref() == Some(ticket) => {
                self.last_failure = Some(reason.clone());
                self.transfer(owner, owner.worker)
            }
            Command::Drain { to, .. } if self.draining_to.is_none() && owner.worker != *to => {
                self.draining_to = Some(*to);
                Outcome::Draining
            }
            Command::Activate { to, done, .. }
                if ready && self.done == *done && self.draining_to == Some(*to) =>
            {
                self.transfer(owner, *to)
            }
            Command::Abort { done, .. }
                if ready && self.done == *done && self.draining_to.is_some() =>
            {
                self.transfer(owner, owner.worker)
            }
            Command::Recover { to, done, .. } if self.done == *done && owner.worker != *to => {
                self.transfer(owner, *to)
            }
            _ => Outcome::Rejected(Rejection::Stale),
        }
    }

    fn transfer(&mut self, owner: Owner, worker: Worker) -> Outcome {
        let next = Owner {
            worker,
            epoch: owner.epoch + 1,
        };
        self.owner = Some(next);
        self.running = None;
        self.draining_to = None;
        Outcome::Owned(next)
    }
}

pub(crate) type ReceiptId = (u64, Option<(i64, String)>, i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Receipt {
    pub(crate) key: ChatKey,
    pub(crate) seq: u64,
    pub(crate) payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiptScope {
    Bot,
    Entity,
}

/// State of a single partition. All replicas must use identical limits and
/// receipt scopes. Receipts outlive both inbox processing and outbox delivery
/// until explicitly pruned by [`Command::PruneReceipts`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    capacity: usize,
    max_attempts: u32,
    scope: ReceiptScope,
    config_version: u64,
    config: VoterConfig,
    chats: BTreeMap<ChatKey, Chat>,
    receipts: BTreeMap<ReceiptId, Receipt>,
}

impl Machine {
    /// Configure a Telegram partition with update IDs shared across a bot.
    #[must_use]
    pub fn new(capacity: usize, max_attempts: u32) -> Self {
        Self::with_config(
            capacity,
            max_attempts,
            ReceiptScope::Bot,
            1,
            VoterConfig::Single(Vec::new()),
        )
    }

    /// Configure a Telegram partition initialized with an explicit starting voter group.
    #[must_use]
    pub fn with_voters(capacity: usize, max_attempts: u32, voters: impl Into<Vec<NodeId>>) -> Self {
        Self::with_config(
            capacity,
            max_attempts,
            ReceiptScope::Bot,
            1,
            VoterConfig::single(voters),
        )
    }

    /// Configure an entity partition with independent command IDs per address.
    #[must_use]
    pub fn for_entities(capacity: usize, max_attempts: u32) -> Self {
        Self::with_config(
            capacity,
            max_attempts,
            ReceiptScope::Entity,
            1,
            VoterConfig::Single(Vec::new()),
        )
    }

    /// Configure an entity partition initialized with an explicit starting voter group.
    #[must_use]
    pub fn for_entities_with_voters(
        capacity: usize,
        max_attempts: u32,
        voters: impl Into<Vec<NodeId>>,
    ) -> Self {
        Self::with_config(
            capacity,
            max_attempts,
            ReceiptScope::Entity,
            1,
            VoterConfig::single(voters),
        )
    }

    pub(crate) fn with_config(
        capacity: usize,
        max_attempts: u32,
        scope: ReceiptScope,
        config_version: u64,
        config: VoterConfig,
    ) -> Self {
        Self {
            capacity,
            max_attempts,
            scope,
            config_version,
            config,
            chats: BTreeMap::new(),
            receipts: BTreeMap::new(),
        }
    }

    pub(crate) const fn from_snapshot_parts(
        capacity: usize,
        max_attempts: u32,
        scope: ReceiptScope,
        config_version: u64,
        config: VoterConfig,
        chats: BTreeMap<ChatKey, Chat>,
        receipts: BTreeMap<ReceiptId, Receipt>,
    ) -> Self {
        Self {
            capacity,
            max_attempts,
            scope,
            config_version,
            config,
            chats,
            receipts,
        }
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

    pub(crate) const fn scope(&self) -> ReceiptScope {
        self.scope
    }

    /// Active monotonic shard configuration epoch.
    #[must_use]
    pub const fn config_version(&self) -> u64 {
        self.config_version
    }

    /// Active [`VoterConfig`] as of the last applied command.
    #[must_use]
    pub const fn config(&self) -> &VoterConfig {
        &self.config
    }

    /// Number of admission receipts currently retained in this partition.
    #[must_use]
    pub fn receipt_count(&self) -> usize {
        self.receipts.len()
    }

    pub(crate) const fn chats_map(&self) -> &BTreeMap<ChatKey, Chat> {
        &self.chats
    }

    pub(crate) const fn receipts_map(&self) -> &BTreeMap<ReceiptId, Receipt> {
        &self.receipts
    }

    /// Inspect local state as of the most recently applied slot.
    #[must_use]
    pub fn chat(&self, key: &ChatKey) -> Option<&Chat> {
        self.chats.get(key)
    }

    /// Iterate over all chats currently tracked in this partition.
    pub fn chats(&self) -> impl Iterator<Item = (&ChatKey, &Chat)> {
        self.chats.iter()
    }

    /// Apply one chosen command in log order. No user code runs during replay.
    pub fn apply(&mut self, command: &Command) -> Outcome {
        let (key, owner) = match command {
            Command::Barrier => return Outcome::Barrier,
            Command::Admit {
                key,
                update_id,
                payload,
            } => return self.admit(key, *update_id, payload),
            Command::Claim { key, worker } => {
                let chat = self.chats.entry(key.clone()).or_default();
                if chat.owner.is_some() {
                    return Outcome::Rejected(Rejection::Stale);
                }
                let owner = Owner {
                    worker: *worker,
                    epoch: 1,
                };
                chat.owner = Some(owner);
                return Outcome::Owned(owner);
            }
            Command::ReconfigureJoint { new_voters } => {
                return self.reconfigure_joint(new_voters);
            }
            Command::ReconfigureFinalize => return self.reconfigure_finalize(),
            Command::PruneReceipts {
                bot,
                entity,
                up_to_update_id_exclusive,
            } => return self.prune_receipts(*bot, entity.as_ref(), *up_to_update_id_exclusive),
            Command::Batch(commands) => {
                let mut outcomes = Vec::with_capacity(commands.len());
                for inner in commands {
                    outcomes.push(self.apply(inner));
                }
                return Outcome::Batch(outcomes);
            }
            Command::PruneCommitted {
                key,
                up_to_seq_exclusive,
            } => return self.prune_committed(key, *up_to_seq_exclusive),
            Command::Begin { key, owner, .. }
            | Command::Ack { key, owner, .. }
            | Command::Drain { key, owner, .. }
            | Command::Activate { key, owner, .. }
            | Command::Abort { key, owner, .. }
            | Command::Recover { key, owner, .. } => (key, *owner),
            Command::Finish { ticket, .. } | Command::Fail { ticket, .. } => {
                (&ticket.key, ticket.owner)
            }
        };
        match self.chats.get_mut(key) {
            Some(chat) if chat.owner == Some(owner) => {
                chat.apply_owned(command, owner, self.max_attempts)
            }
            _ => Outcome::Rejected(Rejection::Stale),
        }
    }

    fn reconfigure_joint(&mut self, new_voters: &[NodeId]) -> Outcome {
        if !VoterConfig::is_valid_group(new_voters) {
            return Outcome::Rejected(Rejection::Stale);
        }
        let VoterConfig::Single(old) = &self.config else {
            return Outcome::Rejected(Rejection::Stale);
        };
        self.config = VoterConfig::Joint {
            old: old.clone(),
            new: new_voters.to_vec(),
        };
        self.config_version = self.config_version.saturating_add(1);
        Outcome::Reconfigured {
            config_version: self.config_version,
        }
    }

    fn reconfigure_finalize(&mut self) -> Outcome {
        let VoterConfig::Joint { new, .. } = &self.config else {
            return Outcome::Rejected(Rejection::Stale);
        };
        self.config = VoterConfig::Single(new.clone());
        self.config_version = self.config_version.saturating_add(1);
        Outcome::Reconfigured {
            config_version: self.config_version,
        }
    }

    fn prune_receipts(
        &mut self,
        bot: u64,
        entity: Option<&(i64, String)>,
        up_to_update_id_exclusive: i64,
    ) -> Outcome {
        // Protect every receipt still present in any chat's unfinished inbox.
        let mut active_ids: BTreeSet<ReceiptId> = BTreeSet::new();
        for (chat_key, chat) in &self.chats {
            if chat_key.bot != bot {
                continue;
            }
            let scope_entity = match self.scope {
                ReceiptScope::Bot => None,
                ReceiptScope::Entity => Some((chat_key.chat, chat_key.scope.clone())),
            };
            for &(update_id, _) in &chat.inbox {
                active_ids.insert((bot, scope_entity.clone(), update_id));
            }
        }

        let target_entity = match self.scope {
            ReceiptScope::Bot => None,
            ReceiptScope::Entity => entity.cloned(),
        };

        let before = self.receipts.len();
        self.receipts.retain(|id, _| {
            if id.0 != bot || id.1 != target_entity || id.2 >= up_to_update_id_exclusive {
                return true;
            }
            active_ids.contains(id)
        });
        let removed = before.saturating_sub(self.receipts.len()) as u64;
        Outcome::ReceiptsPruned(removed)
    }

    fn prune_committed(&mut self, key: &ChatKey, up_to_seq_exclusive: u64) -> Outcome {
        let Some(chat) = self.chats.get_mut(key) else {
            return Outcome::CommittedPruned(0);
        };
        let pending_seqs: BTreeSet<u64> = chat.outbox.iter().map(|intent| intent.seq).collect();
        let before = chat.committed.len();
        chat.committed
            .retain(|seq, _| *seq >= up_to_seq_exclusive || pending_seqs.contains(seq));
        let removed = before.saturating_sub(chat.committed.len()) as u64;
        Outcome::CommittedPruned(removed)
    }

    fn admit(&mut self, key: &ChatKey, update_id: i64, payload: &[u8]) -> Outcome {
        let entity = match self.scope {
            ReceiptScope::Bot => None,
            ReceiptScope::Entity => Some((key.chat, key.scope.clone())),
        };
        let id = (key.bot, entity, update_id);
        if let Some(receipt) = self.receipts.get(&id) {
            return if receipt.key == *key && receipt.payload == payload {
                Outcome::Duplicate(receipt.seq)
            } else {
                Outcome::Rejected(Rejection::ConflictingUpdate)
            };
        }
        if self.chat(key).map_or(0, |chat| chat.inbox.len()) >= self.capacity {
            return Outcome::Rejected(Rejection::Full);
        }
        let chat = self.chats.entry(key.clone()).or_default();
        chat.inbox.push_back((update_id, payload.to_vec()));
        let seq = chat.done + chat.inbox.len() as u64;
        self.receipts.insert(
            id,
            Receipt {
                key: key.clone(),
                seq,
                payload: payload.to_vec(),
            },
        );
        Outcome::Admitted(seq)
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::{ChatKey, Command, Machine, Outcome, Owner, Rejection, Ticket, Worker};

    const KEY: ChatKey = ChatKey::new(1, 2);

    fn admit(key: ChatKey) -> Command {
        Command::Admit {
            key,
            update_id: 42,
            payload: vec![0],
        }
    }

    #[test]
    fn receipts_are_scoped_to_the_bot_and_bound_to_one_chat() {
        let mut machine = Machine::new(1, 1);
        assert_eq!(machine.apply(&admit(KEY)), Outcome::Admitted(1));
        let before = machine.clone();
        let other_chat = ChatKey::new(1, 3);
        assert_eq!(
            machine.apply(&admit(other_chat)),
            Outcome::Rejected(Rejection::ConflictingUpdate)
        );
        // Confirmed duplicate returns Outcome::Duplicate even when inbox is full (capacity == 1).
        assert_eq!(machine.apply(&admit(KEY)), Outcome::Duplicate(1));
        assert_eq!(machine, before);
        let other_bot = ChatKey::new(2, 2);
        assert_eq!(machine.apply(&admit(other_bot)), Outcome::Admitted(1));
    }

    #[test]
    fn two_chats_on_the_same_worker_cannot_share_a_turn_ticket() {
        let mut machine = Machine::new(1, 2);
        let worker = Worker { node: 1, boot: 1 };
        let other = ChatKey::new(1, 3);
        let [first, second] = [KEY, other.clone()].map(|key| {
            let Outcome::Owned(owner) = machine.apply(&Command::Claim {
                key: key.clone(),
                worker,
            }) else {
                panic!("new chat");
            };
            machine.apply(&Command::Admit {
                key: key.clone(),
                update_id: key.chat,
                payload: vec![1],
            });
            let Outcome::Begun(ticket) = machine.apply(&Command::Begin { key, owner, seq: 1 })
            else {
                panic!("first input");
            };
            ticket
        });
        assert_ne!(first, second);
        assert_eq!(first.key(), &KEY);
        assert_eq!(second.key(), &other);
        assert_eq!(
            machine.apply(&Command::Finish {
                ticket: first,
                snapshot: vec![42],
                intents: vec![],
            }),
            Outcome::Finished
        );
        assert_eq!(machine.chat(&KEY).expect("first").done, 1);
        let untouched = machine.chat(&other).expect("second");
        assert_eq!(untouched.done, 0);
        assert_eq!(untouched.running, Some(second));
    }

    #[test]
    fn restart_fences_old_result_and_the_retry_commits_intents_in_order() {
        let mut machine = Machine::new(1, 2);
        let worker = Worker { node: 1, boot: 1 };
        let owner = Owner { worker, epoch: 1 };
        let ticket = Ticket {
            key: KEY,
            owner,
            seq: 1,
        };
        assert_eq!(machine.apply(&admit(KEY)), Outcome::Admitted(1));
        assert_eq!(
            machine.apply(&Command::Claim { key: KEY, worker }),
            Outcome::Owned(owner)
        );
        assert_eq!(
            machine.apply(&Command::Begin {
                key: KEY,
                owner,
                seq: 1
            }),
            Outcome::Begun(ticket.clone())
        );
        let to = Worker { boot: 2, ..worker };
        let new = Owner {
            worker: to,
            epoch: 2,
        };
        assert_eq!(
            machine.apply(&Command::Recover {
                key: KEY,
                owner,
                to,
                done: 0
            }),
            Outcome::Owned(new)
        );
        let retry = Ticket {
            key: KEY,
            owner: new,
            seq: 1,
        };
        assert_eq!(
            machine.apply(&Command::Begin {
                key: KEY,
                owner: new,
                seq: 1
            }),
            Outcome::Begun(retry.clone())
        );
        let finish = |t| Command::Finish {
            ticket: t,
            snapshot: vec![1],
            intents: vec![vec![2], vec![3]],
        };
        let before = machine.clone();
        assert_eq!(
            machine.apply(&finish(ticket)),
            Outcome::Rejected(Rejection::Stale)
        );
        assert_eq!(machine, before);
        assert_eq!(machine.apply(&finish(retry.clone())), Outcome::Finished);
        assert_eq!(
            machine.apply(&finish(retry)),
            Outcome::Rejected(Rejection::Stale)
        );
        let chat = machine.chat(&KEY).expect("chat");
        assert!(chat.inbox.is_empty());
        assert_eq!(chat.snapshot, [1]);
        assert_eq!(chat.attempts, 0);
        assert_eq!(chat.outbox.len(), 2);
        for (index, payload) in [2, 3].into_iter().enumerate() {
            let effect = &chat.outbox[index];
            assert_eq!(effect.seq, 1);
            assert_eq!(effect.index, index);
            assert_eq!(effect.payload, [payload]);
        }
    }

    #[test]
    fn prune_receipts_preserves_unfinished_inbox_entries() {
        let mut machine = Machine::new(4, 2);
        assert_eq!(
            machine.apply(&Command::Admit {
                key: KEY,
                update_id: 10,
                payload: vec![1],
            }),
            Outcome::Admitted(1)
        );
        assert_eq!(
            machine.apply(&Command::Admit {
                key: KEY,
                update_id: 11,
                payload: vec![2],
            }),
            Outcome::Admitted(2)
        );
        let worker = Worker { node: 1, boot: 1 };
        let Outcome::Owned(owner) = machine.apply(&Command::Claim { key: KEY, worker }) else {
            panic!("claim");
        };
        let Outcome::Begun(ticket) = machine.apply(&Command::Begin {
            key: KEY,
            owner,
            seq: 1,
        }) else {
            panic!("begin");
        };
        assert_eq!(
            machine.apply(&Command::Finish {
                ticket,
                snapshot: vec![9],
                intents: vec![],
            }),
            Outcome::Finished
        );
        // Pruning < 12 removes finished receipt 10, but MUST keep unfinished inbox receipt 11.
        assert_eq!(
            machine.apply(&Command::PruneReceipts {
                bot: 1,
                entity: None,
                up_to_update_id_exclusive: 12,
            }),
            Outcome::ReceiptsPruned(1)
        );
        assert_eq!(machine.receipt_count(), 1);
        assert_eq!(
            machine.apply(&Command::Admit {
                key: KEY,
                update_id: 11,
                payload: vec![2],
            }),
            Outcome::Duplicate(2)
        );
    }
}
