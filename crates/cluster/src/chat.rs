//! Deterministic application of a partition's chosen commands.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;

use crate::Worker;

/// Stable identity of a dialogue within a bot, or an entity within a namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChatKey {
    /// Telegram bot identifier or entity namespace.
    pub bot: u64,
    /// Telegram chat identifier or entity ID.
    pub chat: i64,
}

impl ChatKey {
    /// Address a domain entity independently of its worker and transport.
    /// The partition configuration determines the command ID scope.
    pub const fn entity(namespace: u64, id: i64) -> Self {
        Self {
            bot: namespace,
            chat: id,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub fn key(self) -> ChatKey {
        self.key
    }

    /// Authority at the time the turn started.
    pub fn owner(self) -> Owner {
        self.owner
    }

    /// One-based sequence in the chat's inbox.
    pub fn seq(self) -> u64 {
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
}

impl Command {
    /// Submit a serialized command to an entity partition. Retries must preserve
    /// the ID, destination and payload bytes.
    pub fn enqueue(key: ChatKey, id: i64, payload: Vec<u8>) -> Self {
        Self::Admit {
            key,
            update_id: id,
            payload,
        }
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All preceding commands have been applied.
    Barrier,
    /// Original or newly assigned chat sequence.
    Admitted(u64),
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
    /// No state change.
    Rejected(Rejection),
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
    /// Committed effects awaiting external dispatch.
    pub outbox: Vec<Intent>,
    /// Committed effects indexed by completed `seq`, retained even after `Ack` so
    /// authorized clients can fetch committed replies by sequence (`AC-A4.4`).
    pub committed: BTreeMap<u64, Vec<Vec<u8>>>,
}

impl Chat {
    fn apply_owned(&mut self, command: &Command, owner: Owner, max_attempts: u32) -> Outcome {
        let ready = self.running.is_none();
        match *command {
            Command::Begin { key, seq, .. }
                if ready
                    && self.draining_to.is_none()
                    && !self.inbox.is_empty()
                    && seq == self.done + 1 =>
            {
                if self.attempts >= max_attempts {
                    return Outcome::Rejected(Rejection::Exhausted);
                }
                let ticket = Ticket { key, owner, seq };
                self.attempts += 1;
                self.running = Some(ticket);
                Outcome::Begun(ticket)
            }
            Command::Finish {
                ticket,
                ref snapshot,
                ref intents,
            } if self.running == Some(ticket) => {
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
                    .first()
                    .is_some_and(|intent| intent.seq == seq && intent.index == index) =>
            {
                self.outbox.remove(0);
                Outcome::Acknowledged
            }
            Command::Fail { ticket, ref reason } if self.running == Some(ticket) => {
                self.last_failure = Some(reason.clone());
                self.transfer(owner, owner.worker)
            }
            Command::Drain { to, .. } if self.draining_to.is_none() && owner.worker != to => {
                self.draining_to = Some(to);
                Outcome::Draining
            }
            Command::Activate { to, done, .. }
                if ready && self.done == done && self.draining_to == Some(to) =>
            {
                self.transfer(owner, to)
            }
            Command::Abort { done, .. }
                if ready && self.done == done && self.draining_to.is_some() =>
            {
                self.transfer(owner, owner.worker)
            }
            Command::Recover { to, done, .. } if self.done == done && owner.worker != to => {
                self.transfer(owner, to)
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Receipt {
    key: ChatKey,
    seq: u64,
    payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiptScope {
    Bot,
    Entity,
}

/// State of a single partition. All replicas must use identical limits and
/// receipt scopes. Receipts outlive both inbox processing and outbox delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    capacity: usize,
    max_attempts: u32,
    chats: BTreeMap<ChatKey, Chat>,
    scope: ReceiptScope,
    receipts: BTreeMap<(u64, Option<i64>, i64), Receipt>,
}

impl Machine {
    /// Configure a Telegram partition with update IDs shared across a bot.
    pub fn new(capacity: usize, max_attempts: u32) -> Self {
        Self::with_scope(capacity, max_attempts, ReceiptScope::Bot)
    }

    /// Configure an entity partition with independent command IDs per address.
    pub fn for_entities(capacity: usize, max_attempts: u32) -> Self {
        Self::with_scope(capacity, max_attempts, ReceiptScope::Entity)
    }

    pub(crate) fn with_scope(capacity: usize, max_attempts: u32, scope: ReceiptScope) -> Self {
        Self {
            scope,
            capacity,
            max_attempts,
            chats: BTreeMap::new(),
            receipts: BTreeMap::new(),
        }
    }

    /// Inspect local state as of the most recently applied slot.
    pub fn chat(&self, key: ChatKey) -> Option<&Chat> {
        self.chats.get(&key)
    }

    /// Iterate over all chats currently tracked in this partition.
    pub fn chats(&self) -> impl Iterator<Item = (&ChatKey, &Chat)> {
        self.chats.iter()
    }

    /// Apply one chosen command in log order. No user code runs during replay.
    pub fn apply(&mut self, command: &Command) -> Outcome {
        let (key, owner) = match *command {
            Command::Barrier => return Outcome::Barrier,
            Command::Admit {
                key,
                update_id,
                ref payload,
            } => return self.admit(key, update_id, payload),
            Command::Claim { key, worker } => {
                let chat = self.chats.entry(key).or_default();
                if chat.owner.is_some() {
                    return Outcome::Rejected(Rejection::Stale);
                }
                let owner = Owner { worker, epoch: 1 };
                chat.owner = Some(owner);
                return Outcome::Owned(owner);
            }
            Command::Begin { key, owner, .. }
            | Command::Ack { key, owner, .. }
            | Command::Drain { key, owner, .. }
            | Command::Activate { key, owner, .. }
            | Command::Abort { key, owner, .. }
            | Command::Recover { key, owner, .. } => (key, owner),
            Command::Finish { ticket, .. } | Command::Fail { ticket, .. } => {
                (ticket.key, ticket.owner)
            }
        };
        match self.chats.get_mut(&key) {
            Some(chat) if chat.owner == Some(owner) => {
                chat.apply_owned(command, owner, self.max_attempts)
            }
            _ => Outcome::Rejected(Rejection::Stale),
        }
    }

    fn admit(&mut self, key: ChatKey, update_id: i64, payload: &[u8]) -> Outcome {
        let entity = match self.scope {
            ReceiptScope::Bot => None,
            ReceiptScope::Entity => Some(key.chat),
        };
        let id = (key.bot, entity, update_id);
        if let Some(receipt) = self.receipts.get(&id) {
            return if receipt.key == key && receipt.payload == payload {
                Outcome::Admitted(receipt.seq)
            } else {
                Outcome::Rejected(Rejection::ConflictingUpdate)
            };
        }
        if self.chat(key).map_or(0, |chat| chat.inbox.len()) >= self.capacity {
            return Outcome::Rejected(Rejection::Full);
        }
        let chat = self.chats.entry(key).or_default();
        chat.inbox.push_back((update_id, payload.to_vec()));
        let seq = chat.done + chat.inbox.len() as u64;
        self.receipts.insert(
            id,
            Receipt {
                key,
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

    const KEY: ChatKey = ChatKey { bot: 1, chat: 2 };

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
        let other_chat = ChatKey { chat: 3, ..KEY };
        assert_eq!(
            machine.apply(&admit(other_chat)),
            Outcome::Rejected(Rejection::ConflictingUpdate)
        );
        assert_eq!(machine.apply(&admit(KEY)), Outcome::Admitted(1));
        assert_eq!(machine, before);
        let other_bot = ChatKey { bot: 2, ..KEY };
        assert_eq!(machine.apply(&admit(other_bot)), Outcome::Admitted(1));
    }

    #[test]
    fn two_chats_on_the_same_worker_cannot_share_a_turn_ticket() {
        let mut machine = Machine::new(1, 2);
        let worker = Worker { node: 1, boot: 1 };
        let other = ChatKey { chat: 3, ..KEY };
        let [first, second] = [KEY, other].map(|key| {
            let Outcome::Owned(owner) = machine.apply(&Command::Claim { key, worker }) else {
                panic!("new chat");
            };
            machine.apply(&Command::Admit {
                key,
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
        assert_eq!(first.key(), KEY);
        assert_eq!(second.key(), other);
        assert_eq!(
            machine.apply(&Command::Finish {
                ticket: first,
                snapshot: vec![42],
                intents: vec![],
            }),
            Outcome::Finished
        );
        assert_eq!(machine.chat(KEY).expect("first").done, 1);
        let untouched = machine.chat(other).expect("second");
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
            Outcome::Begun(ticket)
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
            Outcome::Begun(retry)
        );
        let finish = |ticket| Command::Finish {
            ticket,
            snapshot: vec![1],
            intents: vec![vec![2], vec![3]],
        };
        let before = machine.clone();
        assert_eq!(
            machine.apply(&finish(ticket)),
            Outcome::Rejected(Rejection::Stale)
        );
        assert_eq!(machine, before);
        assert_eq!(machine.apply(&finish(retry)), Outcome::Finished);
        assert_eq!(
            machine.apply(&finish(retry)),
            Outcome::Rejected(Rejection::Stale)
        );
        let chat = machine.chat(KEY).expect("chat");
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
}
