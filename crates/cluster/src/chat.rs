//! Deterministic application of a partition's chosen commands.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{MAX_BATCH_COMMANDS, MAX_INTENTS_PER_TURN};
use crate::{NodeId, VoterConfig, Worker};

/// Maximum number of dead-letter entries retained per chat before oldest entries are evicted.
pub const MAX_DEAD_LETTERS_PER_CHAT: usize = 256;

/// Policy applied when an inbox head exhausts its retry budget (`attempts >= max_attempts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExhaustedPolicy {
    /// Pause the chat head (`Rejection::Exhausted`) until an operator invokes
    /// [`Command::DeadLetterHead`] or [`Command::ResetAttempts`].
    #[default]
    Pause,
    /// Automatically move the exhausted head into [`Chat::dead_letters`] when a turn fails
    /// at `attempts >= max_attempts`, advancing `done` so subsequent messages proceed.
    AutoDeadLetter,
}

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

/// Replicated delivery lifecycle state of one pending outbox [`Intent`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum IntentState {
    /// Committed at turn completion and ready to be claimed or dispatched.
    #[default]
    Pending,
    /// Durably claimed in consensus prior to invoking a non-idempotent external sink.
    Claimed {
        /// Owner epoch that recorded the pre-send claim.
        owner_epoch: u64,
        /// Number of delivery attempts recorded.
        attempts: u32,
    },
    /// Ambiguous outcome on a non-idempotent sink; blocks tail until [`Command::ReconcileIntent`].
    Unknown {
        /// Redacted diagnostic cause.
        cause: String,
    },
}

/// One dead-lettered inbox entry removed from the active head with audit metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeadLetterEntry {
    /// Monotonic per-chat dead-letter identifier.
    pub id: u64,
    /// Original admitted update or command ID.
    pub update_id: i64,
    /// Original per-chat inbox sequence number.
    pub seq: u64,
    /// Original serialized input payload.
    pub payload: Vec<u8>,
    /// Safe diagnostic reason recorded when dead-lettered.
    pub reason: Vec<u8>,
    /// Operator or policy identifier that authorized dead-lettering.
    pub operator: String,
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
    /// Group-committed ordered batch of batchable commands executed in a single consensus slot.
    Batch(Vec<Self>),
    /// Deterministically prune acknowledged `committed` reply entries for `key` strictly below
    /// `up_to_seq_exclusive`, preserving any `seq` still referenced in `outbox`.
    PruneCommitted {
        /// Target chat or entity key.
        key: ChatKey,
        /// Exclusive turn sequence threshold below which acknowledged committed entries are pruned.
        up_to_seq_exclusive: u64,
    },
    /// Durably claim the head outbox intent in consensus prior to invoking a non-idempotent sink.
    ///
    /// If the head intent was already claimed (for example before a crash/failover), transitions
    /// fail-closed into [`IntentState::Unknown`] and returns [`Outcome::IntentUnknown`].
    ClaimIntent {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Completed turn sequence of the head intent.
        seq: u64,
        /// Zero-based intent index within the turn.
        index: usize,
    },
    /// Release a live pre-send claim back to [`IntentState::Pending`] after an explicit
    /// pre-application receiver rejection (such as HTTP 429 or 4xx).
    ReleaseIntentClaim {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority matching the active claim epoch.
        owner: Owner,
        /// Completed turn sequence of the head intent.
        seq: u64,
        /// Zero-based intent index within the turn.
        index: usize,
        /// Diagnostic rejection reason.
        reason: String,
    },
    /// Record an ambiguous non-idempotent delivery outcome in consensus, blocking dependent
    /// deliveries across all nodes until [`Self::ReconcileIntent`].
    MarkIntentUnknown {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Completed turn sequence of the head intent.
        seq: u64,
        /// Zero-based intent index within the turn.
        index: usize,
        /// Diagnostic cause.
        cause: String,
    },
    /// Reconcile an `Unknown` or unresolved `Claimed` head intent after operator verification.
    ReconcileIntent {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Completed turn sequence of the head intent.
        seq: u64,
        /// Zero-based intent index within the turn.
        index: usize,
        /// True if external receiver applied the effect (pops head); false resets to `Pending`.
        confirmed_delivered: bool,
        /// Operator identity for audit logging.
        operator: String,
    },
    /// Move the head inbox entry into [`Chat::dead_letters`] and advance `done` so the chat
    /// can resume after a poison-pill or exhausted retry budget.
    DeadLetterHead {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Expected head sequence (`done + 1`).
        seq: u64,
        /// Diagnostic reason for dead-lettering.
        reason: Vec<u8>,
        /// Operator identity authorizing the action.
        operator: String,
    },
    /// Reset retry `attempts` on an idle head inbox entry so execution can retry.
    ResetAttempts {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Expected head sequence (`done + 1`).
        seq: u64,
        /// Operator identity authorizing the reset.
        operator: String,
    },
    /// Re-enqueue a previously dead-lettered entry at the tail of the chat's inbox.
    ReplayDeadLetter {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Dead-letter entry identifier from [`DeadLetterEntry::id`].
        dead_letter_id: u64,
    },
    /// All-or-nothing transactional batch of batchable commands within a single shard:
    /// if any inner command returns [`Outcome::Rejected`], all mutations are rolled back.
    AtomicBatch(Vec<Self>),
    /// Opaque replicated log entry consumed by an external Bifrost materialized state engine
    /// (such as `relega-cluster-store` on `redb`) without modifying the built-in `Chat` map.
    OpaqueLog {
        /// Application or store namespace discriminator.
        namespace: u64,
        /// Opaque deterministic command bytes.
        payload: Vec<u8>,
    },
    /// Deterministically purge dead-letter entries strictly below `up_to_id_exclusive`.
    PurgeDeadLetters {
        /// Destination chat/entity key.
        key: ChatKey,
        /// Current owner authority.
        owner: Owner,
        /// Exclusive dead-letter ID threshold below which entries are removed.
        up_to_id_exclusive: u64,
    },
    /// Register a non-voting Learner replica that receives active `Learn`/`LearnRange` replication
    /// without counting toward consensus quorums until promoted via `ReconfigureJoint`.
    AddLearner {
        /// Non-zero node ID to add as a non-voting learner.
        node: NodeId,
    },
    /// Remove a previously registered non-voting Learner replica.
    RemoveLearner {
        /// Node ID to remove from the learner set.
        node: NodeId,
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

    /// Whether this command may be safely coalesced into a [`Self::Batch`] or
    /// [`Self::AtomicBatch`] group commit.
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
                | Self::ClaimIntent { .. }
                | Self::ReleaseIntentClaim { .. }
                | Self::MarkIntentUnknown { .. }
                | Self::ReconcileIntent { .. }
                | Self::DeadLetterHead { .. }
                | Self::ResetAttempts { .. }
                | Self::ReplayDeadLetter { .. }
                | Self::PurgeDeadLetters { .. }
                | Self::OpaqueLog { .. }
        )
    }

    /// Validate structural invariants required before proposing or applying a command.
    #[must_use]
    pub fn is_valid_proposal(&self) -> bool {
        match self {
            Self::Batch(items) | Self::AtomicBatch(items) => {
                !items.is_empty()
                    && items.len() <= MAX_BATCH_COMMANDS
                    && items.iter().all(Self::is_batchable)
                    && items.iter().all(Self::is_valid_proposal)
            }
            Self::Finish { intents, .. } => intents.len() <= MAX_INTENTS_PER_TURN,
            Self::ReconfigureJoint { new_voters } => VoterConfig::is_valid_group(new_voters),
            _ => true,
        }
    }

    /// True if this command is safe to re-propose if displaced across an `InstallSnapshot`
    /// boundary (idempotent or epoch-fenced operations; excludes `OpaqueLog`).
    #[must_use]
    pub fn is_idempotent_across_snapshot(&self) -> bool {
        match self {
            Self::OpaqueLog { .. } => false,
            Self::Batch(items) | Self::AtomicBatch(items) => {
                items.iter().all(Self::is_idempotent_across_snapshot)
            }
            _ => true,
        }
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
    /// Command violated structural safety rules (such as non-batchable items inside `Batch`).
    InvalidCommand,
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
    /// Per-command outcomes matching a [`Command::Batch`] or [`Command::AtomicBatch`] in order.
    Batch(Vec<Self>),
    /// Number of acknowledged committed-reply entries pruned by [`Command::PruneCommitted`].
    CommittedPruned(u64),
    /// Pre-send delivery claim recorded durably in consensus.
    IntentClaimed,
    /// Pre-send delivery claim released back to `Pending` (safe to retry).
    IntentReleased,
    /// Head intent is in `Unknown` state and blocks dependent deliveries until reconciled.
    IntentUnknown {
        /// Diagnostic cause.
        cause: String,
    },
    /// Head inbox entry was moved into [`Chat::dead_letters`] under `id`.
    DeadLettered {
        /// Assigned per-chat dead-letter entry ID.
        id: u64,
    },
    /// Head inbox entry retry attempts were reset to zero.
    AttemptsReset,
    /// Dead-letter entry was re-enqueued into the inbox at the returned sequence.
    DeadLetterReplayed(u64),
    /// [`Command::AtomicBatch`] rolled back completely because item `failed_index` rejected.
    AtomicAborted {
        /// Zero-based index of the first rejecting command inside the atomic batch.
        failed_index: usize,
        /// Rejection returned by that command.
        rejection: Rejection,
    },
    /// [`Command::OpaqueLog`] committed at this consensus slot.
    OpaqueApplied,
    /// Number of dead-letter entries removed by [`Command::PurgeDeadLetters`].
    DeadLettersPurged(u64),
    /// Non-voting learner `NodeId` was added to active log replication.
    LearnerAdded(NodeId),
    /// Non-voting learner `NodeId` was removed from active log replication.
    LearnerRemoved(NodeId),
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
    /// Replicated delivery claim / `Unknown` state across retries and cross-node failovers.
    pub state: IntentState,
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
    /// Dead-lettered inbox entries moved out of the head after exhaustion or operator action.
    pub dead_letters: VecDeque<DeadLetterEntry>,
    /// Next monotonic dead-letter identifier for this chat.
    pub next_dead_letter_id: u64,
}

impl Chat {
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive owner-fenced transition table for one chat"
    )]
    fn apply_owned(
        &mut self,
        command: &Command,
        owner: Owner,
        capacity: usize,
        max_attempts: u32,
        exhausted_policy: ExhaustedPolicy,
    ) -> Outcome {
        let ready = self.running.is_none();
        match command {
            Command::Begin { key, seq, .. }
                if ready
                    && self.draining_to.is_none()
                    && !self.inbox.is_empty()
                    && *seq == self.done.saturating_add(1) =>
            {
                if max_attempts == 0 || self.attempts >= max_attempts {
                    if exhausted_policy == ExhaustedPolicy::AutoDeadLetter
                        && let Some((update_id, payload)) = self.inbox.pop_front()
                    {
                        let dl_id = self.push_dead_letter(
                            update_id,
                            *seq,
                            payload,
                            b"max_attempts_exhausted".to_vec(),
                            String::from("auto_dead_letter"),
                        );
                        self.done = *seq;
                        self.attempts = 0;
                        self.last_failure = None;
                        return Outcome::DeadLettered { id: dl_id };
                    }
                    return Outcome::Rejected(Rejection::Exhausted);
                }
                let ticket = Ticket {
                    key: key.clone(),
                    owner,
                    seq: *seq,
                };
                self.attempts = self.attempts.saturating_add(1);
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
                        state: IntentState::Pending,
                    }));
                if !intents.is_empty() {
                    self.committed.insert(ticket.seq, intents.clone());
                }
                self.inbox.pop_front();
                self.done = ticket.seq;
                self.attempts = 0;
                self.last_failure = None;
                self.running = None;
                Outcome::Finished
            }
            Command::Ack { seq, index, .. }
                if self.outbox.front().is_some_and(|intent| {
                    intent.seq == *seq
                        && intent.index == *index
                        && match intent.state {
                            IntentState::Pending => true,
                            IntentState::Claimed { owner_epoch, .. } => owner_epoch == owner.epoch,
                            IntentState::Unknown { .. } => false,
                        }
                }) =>
            {
                let _ = self.outbox.pop_front();
                Outcome::Acknowledged
            }
            Command::ClaimIntent { seq, index, .. } => {
                let Some(head) = self.outbox.front_mut() else {
                    return Outcome::Rejected(Rejection::Stale);
                };
                if head.seq != *seq || head.index != *index {
                    return Outcome::Rejected(Rejection::Stale);
                }
                match &mut head.state {
                    IntentState::Pending => {
                        head.state = IntentState::Claimed {
                            owner_epoch: owner.epoch,
                            attempts: 1,
                        };
                        Outcome::IntentClaimed
                    }
                    IntentState::Claimed {
                        owner_epoch,
                        attempts,
                    } if *owner_epoch == owner.epoch => {
                        // Idempotent same-owner retry (e.g., lost consensus reply before send).
                        *attempts = attempts.saturating_add(1);
                        Outcome::IntentClaimed
                    }
                    IntentState::Claimed { .. } => {
                        let cause = String::from(
                            "unresolved pre-send delivery claim on non-idempotent sink",
                        );
                        head.state = IntentState::Unknown {
                            cause: cause.clone(),
                        };
                        Outcome::IntentUnknown { cause }
                    }
                    IntentState::Unknown { cause } => Outcome::IntentUnknown {
                        cause: cause.clone(),
                    },
                }
            }
            Command::ReleaseIntentClaim { seq, index, .. } => {
                let Some(head) = self.outbox.front_mut() else {
                    return Outcome::Rejected(Rejection::Stale);
                };
                if head.seq != *seq || head.index != *index {
                    return Outcome::Rejected(Rejection::Stale);
                }
                if let IntentState::Claimed { owner_epoch, .. } = head.state
                    && owner_epoch == owner.epoch
                {
                    head.state = IntentState::Pending;
                    Outcome::IntentReleased
                } else {
                    Outcome::Rejected(Rejection::Stale)
                }
            }
            Command::MarkIntentUnknown {
                seq, index, cause, ..
            } => {
                let Some(head) = self.outbox.front_mut() else {
                    return Outcome::Rejected(Rejection::Stale);
                };
                if head.seq != *seq || head.index != *index {
                    return Outcome::Rejected(Rejection::Stale);
                }
                head.state = IntentState::Unknown {
                    cause: cause.clone(),
                };
                Outcome::IntentUnknown {
                    cause: cause.clone(),
                }
            }
            Command::ReconcileIntent {
                seq,
                index,
                confirmed_delivered,
                ..
            } => {
                let Some(head) = self.outbox.front_mut() else {
                    return Outcome::Rejected(Rejection::Stale);
                };
                if head.seq != *seq || head.index != *index {
                    return Outcome::Rejected(Rejection::Stale);
                }
                if !matches!(
                    head.state,
                    IntentState::Unknown { .. } | IntentState::Claimed { .. }
                ) {
                    return Outcome::Rejected(Rejection::Stale);
                }
                if *confirmed_delivered {
                    let _ = self.outbox.pop_front();
                    Outcome::Acknowledged
                } else {
                    head.state = IntentState::Pending;
                    Outcome::IntentReleased
                }
            }
            Command::Fail { ticket, reason } if self.running.as_ref() == Some(ticket) => {
                self.last_failure = Some(reason.clone());
                let outcome = self.transfer(owner, owner.worker);
                if exhausted_policy == ExhaustedPolicy::AutoDeadLetter
                    && self.attempts >= max_attempts
                    && let Some((update_id, payload)) = self.inbox.pop_front()
                {
                    let dl_id = self.push_dead_letter(
                        update_id,
                        ticket.seq,
                        payload,
                        reason.clone(),
                        String::from("auto_dead_letter"),
                    );
                    self.done = ticket.seq;
                    self.attempts = 0;
                    self.last_failure = None;
                    return Outcome::DeadLettered { id: dl_id };
                }
                outcome
            }
            Command::DeadLetterHead {
                seq,
                reason,
                operator,
                ..
            } if ready && !self.inbox.is_empty() && *seq == self.done.saturating_add(1) => {
                let Some((update_id, payload)) = self.inbox.pop_front() else {
                    return Outcome::Rejected(Rejection::Stale);
                };
                let dl_id = self.push_dead_letter(
                    update_id,
                    *seq,
                    payload,
                    reason.clone(),
                    operator.clone(),
                );
                self.done = *seq;
                self.attempts = 0;
                self.last_failure = None;
                Outcome::DeadLettered { id: dl_id }
            }
            Command::PurgeDeadLetters {
                up_to_id_exclusive, ..
            } => {
                let before = self.dead_letters.len();
                self.dead_letters
                    .retain(|entry| entry.id >= *up_to_id_exclusive);
                let removed = before.saturating_sub(self.dead_letters.len()) as u64;
                Outcome::DeadLettersPurged(removed)
            }
            Command::ResetAttempts { seq, .. }
                if ready && !self.inbox.is_empty() && *seq == self.done.saturating_add(1) =>
            {
                self.attempts = 0;
                self.last_failure = None;
                Outcome::AttemptsReset
            }
            Command::ReplayDeadLetter { dead_letter_id, .. } => {
                if self.inbox.len() >= capacity {
                    return Outcome::Rejected(Rejection::Full);
                }
                let Some(pos) = self
                    .dead_letters
                    .iter()
                    .position(|entry| entry.id == *dead_letter_id)
                else {
                    return Outcome::Rejected(Rejection::Stale);
                };
                let entry = self
                    .dead_letters
                    .remove(pos)
                    .expect("position validated above");
                self.inbox.push_back((entry.update_id, entry.payload));
                let seq = self.done.saturating_add(self.inbox.len() as u64);
                Outcome::DeadLetterReplayed(seq)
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

    fn push_dead_letter(
        &mut self,
        update_id: i64,
        seq: u64,
        payload: Vec<u8>,
        reason: Vec<u8>,
        operator: String,
    ) -> u64 {
        let dl_id = self.next_dead_letter_id.saturating_add(1);
        self.next_dead_letter_id = dl_id;
        while self.dead_letters.len() >= MAX_DEAD_LETTERS_PER_CHAT {
            let _ = self.dead_letters.pop_front();
        }
        self.dead_letters.push_back(DeadLetterEntry {
            id: dl_id,
            update_id,
            seq,
            payload,
            reason,
            operator,
        });
        dl_id
    }

    fn transfer(&mut self, owner: Owner, worker: Worker) -> Outcome {
        let next = Owner {
            worker,
            epoch: owner.epoch.saturating_add(1),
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
    exhausted_policy: ExhaustedPolicy,
    scope: ReceiptScope,
    config_version: u64,
    config: VoterConfig,
    learners: BTreeSet<NodeId>,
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
            ExhaustedPolicy::Pause,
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
            ExhaustedPolicy::Pause,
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
            ExhaustedPolicy::Pause,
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
            ExhaustedPolicy::Pause,
            ReceiptScope::Entity,
            1,
            VoterConfig::single(voters),
        )
    }

    pub(crate) fn with_config(
        capacity: usize,
        max_attempts: u32,
        exhausted_policy: ExhaustedPolicy,
        scope: ReceiptScope,
        config_version: u64,
        config: VoterConfig,
    ) -> Self {
        Self {
            capacity,
            max_attempts,
            exhausted_policy,
            scope,
            config_version,
            config,
            learners: BTreeSet::new(),
            chats: BTreeMap::new(),
            receipts: BTreeMap::new(),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal snapshot constructor restoring all validated partition fields"
    )]
    pub(crate) const fn from_snapshot_parts(
        capacity: usize,
        max_attempts: u32,
        exhausted_policy: ExhaustedPolicy,
        scope: ReceiptScope,
        config_version: u64,
        config: VoterConfig,
        learners: BTreeSet<NodeId>,
        chats: BTreeMap<ChatKey, Chat>,
        receipts: BTreeMap<ReceiptId, Receipt>,
    ) -> Self {
        Self {
            capacity,
            max_attempts,
            exhausted_policy,
            scope,
            config_version,
            config,
            learners,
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

    /// Configured policy when an inbox head hits `max_attempts`.
    #[must_use]
    pub const fn exhausted_policy(&self) -> ExhaustedPolicy {
        self.exhausted_policy
    }

    /// Override the [`ExhaustedPolicy`] used when an inbox head hits `max_attempts`.
    #[must_use]
    pub const fn with_exhausted_policy(mut self, policy: ExhaustedPolicy) -> Self {
        self.exhausted_policy = policy;
        self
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

    /// Active non-voting learner node IDs receiving active log replication.
    #[must_use]
    pub const fn learners(&self) -> &BTreeSet<NodeId> {
        &self.learners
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
    #[expect(
        clippy::too_many_lines,
        reason = "single exhaustive deterministic transition table over all Command variants"
    )]
    pub fn apply(&mut self, command: &Command) -> Outcome {
        let (key, owner) = match command {
            Command::Barrier => return Outcome::Barrier,
            Command::OpaqueLog { .. } => return Outcome::OpaqueApplied,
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
            Command::AddLearner { node } => {
                if *node == 0 || self.config.is_member(*node) {
                    return Outcome::Rejected(Rejection::Stale);
                }
                self.learners.insert(*node);
                return Outcome::LearnerAdded(*node);
            }
            Command::RemoveLearner { node } => {
                if self.learners.remove(node) {
                    return Outcome::LearnerRemoved(*node);
                }
                return Outcome::Rejected(Rejection::Stale);
            }
            Command::PruneReceipts {
                bot,
                entity,
                up_to_update_id_exclusive,
            } => return self.prune_receipts(*bot, entity.as_ref(), *up_to_update_id_exclusive),
            Command::Batch(commands) => {
                if !command.is_valid_proposal() {
                    return Outcome::Rejected(Rejection::InvalidCommand);
                }
                let mut outcomes = Vec::with_capacity(commands.len());
                for inner in commands {
                    outcomes.push(self.apply(inner));
                }
                return Outcome::Batch(outcomes);
            }
            Command::AtomicBatch(commands) => {
                if !command.is_valid_proposal() {
                    return Outcome::Rejected(Rejection::InvalidCommand);
                }
                return self.apply_atomic_batch(commands);
            }
            Command::PruneCommitted {
                key,
                up_to_seq_exclusive,
            } => return self.prune_committed(key, *up_to_seq_exclusive),
            Command::Begin { key, owner, .. }
            | Command::Ack { key, owner, .. }
            | Command::ClaimIntent { key, owner, .. }
            | Command::ReleaseIntentClaim { key, owner, .. }
            | Command::MarkIntentUnknown { key, owner, .. }
            | Command::ReconcileIntent { key, owner, .. }
            | Command::DeadLetterHead { key, owner, .. }
            | Command::ResetAttempts { key, owner, .. }
            | Command::ReplayDeadLetter { key, owner, .. }
            | Command::PurgeDeadLetters { key, owner, .. }
            | Command::Drain { key, owner, .. }
            | Command::Activate { key, owner, .. }
            | Command::Abort { key, owner, .. }
            | Command::Recover { key, owner, .. } => (key, *owner),
            Command::Finish { ticket, .. } | Command::Fail { ticket, .. } => {
                (&ticket.key, ticket.owner)
            }
        };
        if let Command::Finish { intents, .. } = command
            && intents.len() > MAX_INTENTS_PER_TURN
        {
            return Outcome::Rejected(Rejection::InvalidCommand);
        }
        let outcome = match self.chats.get_mut(key) {
            Some(chat) if chat.owner == Some(owner) => chat.apply_owned(
                command,
                owner,
                self.capacity,
                self.max_attempts,
                self.exhausted_policy,
            ),
            _ => Outcome::Rejected(Rejection::Stale),
        };
        // Keep receipt `seq` synchronized when a dead-lettered update is replayed into the inbox.
        if let (Command::ReplayDeadLetter { .. }, Outcome::DeadLetterReplayed(new_seq)) =
            (command, &outcome)
            && let Some(chat) = self.chats.get(key)
            && let Some((update_id, _)) = chat.inbox.back()
        {
            let entity = match self.scope {
                ReceiptScope::Bot => None,
                ReceiptScope::Entity => Some((key.chat, key.scope.clone())),
            };
            if let Some(receipt) = self.receipts.get_mut(&(key.bot, entity, *update_id)) {
                receipt.seq = *new_seq;
            }
        }
        outcome
    }

    /// Execute an all-or-nothing intra-shard batch using O(touched-keys) copy-on-write
    /// rollback instead of deep-cloning the entire partition `Machine`.
    fn apply_atomic_batch(&mut self, commands: &[Command]) -> Outcome {
        // If any command performs a multi-key receipt prune, fall back to full snapshot backup.
        let touches_global_receipts = commands
            .iter()
            .any(|c| matches!(c, Command::PruneReceipts { .. }));
        if touches_global_receipts {
            let mut shadow = self.clone();
            let mut outcomes = Vec::with_capacity(commands.len());
            for (failed_index, inner) in commands.iter().enumerate() {
                let out = shadow.apply(inner);
                if let Outcome::Rejected(rejection) = out {
                    return Outcome::AtomicAborted {
                        failed_index,
                        rejection,
                    };
                }
                outcomes.push(out);
            }
            *self = shadow;
            return Outcome::Batch(outcomes);
        }

        let mut saved_chats: BTreeMap<ChatKey, Option<Chat>> = BTreeMap::new();
        let mut saved_receipts: BTreeMap<ReceiptId, Option<Receipt>> = BTreeMap::new();
        let mut outcomes = Vec::with_capacity(commands.len());

        for (failed_index, inner) in commands.iter().enumerate() {
            if let Some(key) = Self::command_chat_key(inner)
                && !saved_chats.contains_key(key)
            {
                saved_chats.insert(key.clone(), self.chats.get(key).cloned());
            }
            if let Command::Admit { key, update_id, .. } = inner {
                let entity = match self.scope {
                    ReceiptScope::Bot => None,
                    ReceiptScope::Entity => Some((key.chat, key.scope.clone())),
                };
                let rid = (key.bot, entity, *update_id);
                if !saved_receipts.contains_key(&rid) {
                    saved_receipts.insert(rid.clone(), self.receipts.get(&rid).cloned());
                }
            }
            if let Command::ReplayDeadLetter {
                key,
                dead_letter_id,
                ..
            } = inner
                && let Some(chat) = self.chats.get(key)
                && let Some(entry) = chat.dead_letters.iter().find(|e| e.id == *dead_letter_id)
            {
                let entity = match self.scope {
                    ReceiptScope::Bot => None,
                    ReceiptScope::Entity => Some((key.chat, key.scope.clone())),
                };
                let rid = (key.bot, entity, entry.update_id);
                if !saved_receipts.contains_key(&rid) {
                    saved_receipts.insert(rid.clone(), self.receipts.get(&rid).cloned());
                }
            }

            let out = self.apply(inner);
            if let Outcome::Rejected(rejection) = out {
                for (key, orig) in saved_chats {
                    match orig {
                        Some(chat) => {
                            self.chats.insert(key, chat);
                        }
                        None => {
                            self.chats.remove(&key);
                        }
                    }
                }
                for (rid, orig) in saved_receipts {
                    match orig {
                        Some(receipt) => {
                            self.receipts.insert(rid, receipt);
                        }
                        None => {
                            self.receipts.remove(&rid);
                        }
                    }
                }
                return Outcome::AtomicAborted {
                    failed_index,
                    rejection,
                };
            }
            outcomes.push(out);
        }
        Outcome::Batch(outcomes)
    }

    const fn command_chat_key(command: &Command) -> Option<&ChatKey> {
        match command {
            Command::Admit { key, .. }
            | Command::Claim { key, .. }
            | Command::Begin { key, .. }
            | Command::Ack { key, .. }
            | Command::Drain { key, .. }
            | Command::Activate { key, .. }
            | Command::Abort { key, .. }
            | Command::Recover { key, .. }
            | Command::PruneCommitted { key, .. }
            | Command::ClaimIntent { key, .. }
            | Command::ReleaseIntentClaim { key, .. }
            | Command::MarkIntentUnknown { key, .. }
            | Command::ReconcileIntent { key, .. }
            | Command::DeadLetterHead { key, .. }
            | Command::ResetAttempts { key, .. }
            | Command::ReplayDeadLetter { key, .. }
            | Command::PurgeDeadLetters { key, .. } => Some(key),
            Command::Finish { ticket, .. } | Command::Fail { ticket, .. } => Some(&ticket.key),
            Command::Barrier
            | Command::ReconfigureJoint { .. }
            | Command::ReconfigureFinalize
            | Command::AddLearner { .. }
            | Command::RemoveLearner { .. }
            | Command::PruneReceipts { .. }
            | Command::Batch(_)
            | Command::AtomicBatch(_)
            | Command::OpaqueLog { .. } => None,
        }
    }

    fn reconfigure_joint(&mut self, new_voters: &[NodeId]) -> Outcome {
        if !VoterConfig::is_valid_group(new_voters) {
            return Outcome::Rejected(Rejection::Stale);
        }
        let VoterConfig::Single(old) = &self.config else {
            return Outcome::Rejected(Rejection::Stale);
        };
        for &voter in new_voters {
            self.learners.remove(&voter);
        }
        self.config = VoterConfig::joint(old.clone(), new_voters.to_vec());
        self.config_version = self.config_version.saturating_add(1);
        Outcome::Reconfigured {
            config_version: self.config_version,
        }
    }

    fn reconfigure_finalize(&mut self) -> Outcome {
        let VoterConfig::Joint { new, .. } = &self.config else {
            return Outcome::Rejected(Rejection::Stale);
        };
        for &voter in new {
            self.learners.remove(&voter);
        }
        self.config = VoterConfig::single(new.clone());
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
        // Protect every receipt still present in any targeted chat's unfinished inbox
        // OR dead_letters (so ReplayDeadLetter can never reopen duplicate admission!).
        let mut active_ids: BTreeSet<ReceiptId> = BTreeSet::new();
        match (self.scope, entity) {
            (ReceiptScope::Entity, Some((chat_id, scope_str))) => {
                let target_key = ChatKey::canonical(bot, *chat_id, scope_str.clone());
                if let Some(chat) = self.chats.get(&target_key) {
                    let scope_entity = Some((*chat_id, scope_str.clone()));
                    for &(update_id, _) in &chat.inbox {
                        active_ids.insert((bot, scope_entity.clone(), update_id));
                    }
                    for entry in &chat.dead_letters {
                        active_ids.insert((bot, scope_entity.clone(), entry.update_id));
                    }
                }
            }
            (ReceiptScope::Entity, None) => {
                // Prune across all entities in `bot` when `entity` is `None`.
                for (chat_key, chat) in &self.chats {
                    if chat_key.bot != bot {
                        continue;
                    }
                    let scope_entity = Some((chat_key.chat, chat_key.scope.clone()));
                    for &(update_id, _) in &chat.inbox {
                        active_ids.insert((bot, scope_entity.clone(), update_id));
                    }
                    for entry in &chat.dead_letters {
                        active_ids.insert((bot, scope_entity.clone(), entry.update_id));
                    }
                }
            }
            (ReceiptScope::Bot, _) => {
                for (chat_key, chat) in &self.chats {
                    if chat_key.bot != bot {
                        continue;
                    }
                    for &(update_id, _) in &chat.inbox {
                        active_ids.insert((bot, None, update_id));
                    }
                    for entry in &chat.dead_letters {
                        active_ids.insert((bot, None, entry.update_id));
                    }
                }
            }
        }

        let before = self.receipts.len();
        match (self.scope, entity) {
            (ReceiptScope::Entity, Some(target_entity)) => {
                let target = Some(target_entity.clone());
                self.receipts.retain(|id, _| {
                    if id.0 != bot || id.1 != target || id.2 >= up_to_update_id_exclusive {
                        return true;
                    }
                    active_ids.contains(id)
                });
            }
            (ReceiptScope::Entity, None) => {
                self.receipts.retain(|id, _| {
                    if id.0 != bot || id.2 >= up_to_update_id_exclusive {
                        return true;
                    }
                    active_ids.contains(id)
                });
            }
            (ReceiptScope::Bot, _) => {
                self.receipts.retain(|id, _| {
                    if id.0 != bot || id.1.is_some() || id.2 >= up_to_update_id_exclusive {
                        return true;
                    }
                    active_ids.contains(id)
                });
            }
        }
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
        let seq = chat.done.saturating_add(chat.inbox.len() as u64);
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
    use alloc::string::String;
    use alloc::vec;

    use super::{
        ChatKey, Command, ExhaustedPolicy, IntentState, Machine, Outcome, Owner, Rejection, Ticket,
        Worker,
    };
    use crate::VoterConfig;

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
            assert_eq!(effect.state, IntentState::Pending);
        }
    }

    #[test]
    fn exhausted_head_recovers_via_dead_letter_reset_replay_and_auto_policy() {
        let mut machine = Machine::for_entities(4, 1);
        let key = ChatKey::entity(5, 1);
        let w = Worker { node: 1, boot: 1 };
        let Outcome::Owned(owner) = machine.apply(&Command::Claim {
            key: key.clone(),
            worker: w,
        }) else {
            panic!("claim");
        };
        assert_eq!(
            machine.apply(&Command::enqueue(key.clone(), 1, b"poison".to_vec())),
            Outcome::Admitted(1)
        );
        assert_eq!(
            machine.apply(&Command::enqueue(key.clone(), 2, b"good".to_vec())),
            Outcome::Admitted(2)
        );
        let Outcome::Begun(t1) = machine.apply(&Command::Begin {
            key: key.clone(),
            owner,
            seq: 1,
        }) else {
            panic!("begin");
        };
        let Outcome::Owned(owner2) = machine.apply(&Command::Fail {
            ticket: t1,
            reason: b"boom".to_vec(),
        }) else {
            panic!("fail");
        };
        assert_eq!(
            machine.apply(&Command::Begin {
                key: key.clone(),
                owner: owner2,
                seq: 1,
            }),
            Outcome::Rejected(Rejection::Exhausted)
        );
        // ResetAttempts unblocks retry, or DeadLetterHead advances to seq 2!
        assert_eq!(
            machine.apply(&Command::DeadLetterHead {
                key: key.clone(),
                owner: owner2,
                seq: 1,
                reason: b"poison-pill".to_vec(),
                operator: String::from("ops"),
            }),
            Outcome::DeadLettered { id: 1 }
        );
        let chat = machine.chat(&key).expect("chat");
        assert_eq!(chat.done, 1);
        assert_eq!(chat.dead_letters.len(), 1);
        assert_eq!(chat.inbox.len(), 1);
        assert_eq!(
            machine.apply(&Command::ReplayDeadLetter {
                key: key.clone(),
                owner: owner2,
                dead_letter_id: 1,
            }),
            Outcome::DeadLetterReplayed(3)
        );

        // AutoDeadLetter policy moves exhausted item automatically on Fail.
        let mut auto = Machine::with_config(
            4,
            1,
            ExhaustedPolicy::AutoDeadLetter,
            super::ReceiptScope::Entity,
            1,
            VoterConfig::single([1, 2, 3]),
        );
        let Outcome::Owned(ao) = auto.apply(&Command::Claim {
            key: key.clone(),
            worker: w,
        }) else {
            panic!("claim auto");
        };
        let _ = auto.apply(&Command::enqueue(key.clone(), 1, b"bad".to_vec()));
        let Outcome::Begun(at) = auto.apply(&Command::Begin {
            key: key.clone(),
            owner: ao,
            seq: 1,
        }) else {
            panic!("begin auto");
        };
        let _ = auto.apply(&Command::Fail {
            ticket: at,
            reason: b"crash".to_vec(),
        });
        let achat = auto.chat(&key).expect("auto chat");
        assert_eq!(achat.done, 1);
        assert!(achat.inbox.is_empty());
        assert_eq!(achat.dead_letters.len(), 1);
    }

    #[test]
    fn atomic_batch_rolls_back_all_mutations_when_any_subcommand_rejects() {
        let mut machine = Machine::for_entities(1, 2);
        let k1 = ChatKey::entity(1, 1);
        let k2 = ChatKey::entity(1, 2);
        assert_eq!(
            machine.apply(&Command::enqueue(k2.clone(), 1, b"fill".to_vec())),
            Outcome::Admitted(1)
        );
        let snapshot_before = machine.clone();
        let res = machine.apply(&Command::AtomicBatch(vec![
            Command::enqueue(k1.clone(), 1, b"debit".to_vec()),
            Command::enqueue(k2, 2, b"credit-fails-full".to_vec()),
        ]));
        assert_eq!(
            res,
            Outcome::AtomicAborted {
                failed_index: 1,
                rejection: Rejection::Full,
            }
        );
        assert_eq!(
            machine, snapshot_before,
            "AtomicBatch must leave state untouched on abort"
        );
        assert!(machine.chat(&k1).is_none());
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
