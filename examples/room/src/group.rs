//! Portable multi-member room state, bot-participant rules, and private dialog.
//!
//! Runs under `#![no_std]` with `alloc` and zero transport or runtime coupling.
//! A host assigns one actor key to each [`GroupRoom`] (for membership, shared
//! ordering, and room visits) and a separate actor key to each participant's
//! [`PrivateDialog`].

use alloc::collections::{BTreeSet, VecDeque};
use alloc::format;
use alloc::string::String;
use relega_core::domain::Aggregate;
use relega_core::scene::Transition::{self, Go, Pass, Stay};

use crate::{Profile, Refusal, Room, Visit, Visited};

/// Default number of recent public room events retained in memory for reconnects.
pub const DEFAULT_HISTORY_LIMIT: usize = 64;

/// Default bot participant identifier in a room.
pub const DEFAULT_BOT_ID: &str = "room-bot";

const MIN_REPLIED_WINDOW: usize = 64;

/// Who authored a public event in a room timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Author {
    /// An authenticated human member.
    User(String),
    /// A registered bot participant in the room.
    Bot(String),
    /// Room membership transition emitted by the room owner.
    System,
}

/// Public event payload recorded in a room's ordered timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// A chat message posted by a human member or bot participant.
    Message {
        /// Validated message text.
        text: String,
        /// Triggering sequence number when authored as a bot reply.
        in_reply_to: Option<u64>,
    },
    /// A member was granted access to the room.
    MemberJoined {
        /// Identifier of the added member.
        user: String,
    },
    /// A member's access to the room was revoked.
    MemberRevoked {
        /// Identifier of the revoked member.
        user: String,
    },
}

/// One public event committed in a room's single total order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomEvent {
    /// Monotonic 1-based sequence number assigned by the room actor.
    pub seq: u64,
    /// Author of the event.
    pub author: Author,
    /// Public event payload.
    pub kind: EventKind,
}

/// Commands decided exclusively by a [`GroupRoom`] state owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupCommand {
    /// Room owner adds a human member.
    AddMember {
        /// Caller requesting the change (must be the owner).
        actor: String,
        /// User identifier to add.
        member: String,
    },
    /// Room owner revokes a human member's access.
    RevokeMember {
        /// Caller requesting the change (must be the owner).
        actor: String,
        /// User identifier to revoke.
        member: String,
    },
    /// Authorized human member posts a message to the shared room timeline.
    SendMessage {
        /// Authenticated sender identifier.
        sender: String,
        /// Message body.
        text: String,
    },
    /// Registered bot participant posts a reply referencing `in_reply_to`.
    BotReply {
        /// Bot participant identifier.
        bot: String,
        /// Human message sequence number that triggered this reply.
        in_reply_to: u64,
        /// Reply body.
        text: String,
    },
    /// Registered bot participant applies a `/visit` against the room counter
    /// and posts the updated total.
    BotVisit {
        /// Bot participant identifier.
        bot: String,
        /// Human message sequence number that triggered this visit.
        in_reply_to: u64,
        /// Visitors to admit.
        count: u16,
    },
}

/// Committed fact produced by [`GroupRoom::decide`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupFact {
    /// Ordered public room event.
    pub event: RoomEvent,
    /// Updated visit counter when a `/visit` command succeeded.
    pub visited: Option<Visited>,
}

/// Domain rejection that leaves [`GroupRoom`] state unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupRefusal {
    /// The caller is not currently a member of the room.
    NotMember,
    /// Only the room owner can change membership.
    NotOwner,
    /// The room owner cannot be removed from their own room.
    CannotRevokeOwner,
    /// The target user is already a member.
    AlreadyMember,
    /// The target user is not currently a member.
    MemberAbsent,
    /// The bot identifier is not registered in this room.
    UnknownBot,
    /// A bot reply was already committed for this trigger sequence number.
    DuplicateBotReply,
    /// Message text is empty after trimming.
    EmptyMessage,
    /// Room sequence counter reached `u64::MAX`.
    SequenceOverflow,
    /// The embedded [`Room`] aggregate rejected the visit.
    Visit(Refusal),
}

/// Shared room state owned by one room key.
///
/// Owns room membership, bot registration, the shared [`Room`] visit counter,
/// monotonic timeline sequence numbers, and a bounded in-memory ring buffer of
/// recent public events. Private dialog state lives on a separate key via
/// [`PrivateDialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupRoom {
    owner: String,
    members: BTreeSet<String>,
    bots: BTreeSet<String>,
    visits: Room,
    seq: u64,
    history_limit: usize,
    history: VecDeque<RoomEvent>,
    replied_seqs: VecDeque<u64>,
}

impl GroupRoom {
    /// Create a room owned by `owner` with one registered bot participant and a
    /// bounded public history buffer of at most `history_limit` events.
    pub fn new(owner: String, bot: String, history_limit: usize) -> Self {
        let mut members = BTreeSet::new();
        members.insert(owner.clone());
        let mut bots = BTreeSet::new();
        bots.insert(bot);
        Self {
            owner,
            members,
            bots,
            visits: Room::default(),
            seq: 0,
            history_limit,
            history: VecDeque::new(),
            replied_seqs: VecDeque::new(),
        }
    }

    /// Restore a [`GroupRoom`] from persisted domain snapshot fields without replaying side effects.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit domain snapshot fields keep no_std GroupRoom independent of serde"
    )]
    pub fn from_restored(
        owner: String,
        members: BTreeSet<String>,
        bots: BTreeSet<String>,
        visitors: u32,
        seq: u64,
        history_limit: usize,
        history: VecDeque<RoomEvent>,
        replied_seqs: VecDeque<u64>,
    ) -> Self {
        Self {
            owner,
            members,
            bots,
            visits: Room { visitors },
            seq,
            history_limit,
            history,
            replied_seqs,
        }
    }

    /// Trigger sequences already answered by a bot participant.
    pub const fn replied_seqs(&self) -> &VecDeque<u64> {
        &self.replied_seqs
    }

    /// Identifier of the room owner.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Whether `user` currently holds room membership.
    pub fn is_member(&self, user: &str) -> bool {
        self.members.contains(user)
    }

    /// Whether `user` is the room owner.
    pub fn is_owner(&self, user: &str) -> bool {
        self.owner == user
    }

    /// Whether `bot` is a registered participant in this room.
    pub fn has_bot(&self, bot: &str) -> bool {
        self.bots.contains(bot)
    }

    /// Current room members in deterministic lexicographical order.
    pub const fn members(&self) -> &BTreeSet<String> {
        &self.members
    }

    /// Registered bot participants in deterministic lexicographical order.
    pub const fn bots(&self) -> &BTreeSet<String> {
        &self.bots
    }

    /// Cumulative recorded visits from the embedded [`Room`] aggregate.
    pub const fn visitors(&self) -> u32 {
        self.visits.visitors
    }

    /// Sequence number of the latest committed public room event (`0` if empty).
    pub const fn seq(&self) -> u64 {
        self.seq
    }

    /// Maximum number of public events retained in the in-memory ring buffer.
    pub const fn history_limit(&self) -> usize {
        self.history_limit
    }

    /// Retained tail of recent public room events in strictly ascending `seq` order.
    pub const fn history(&self) -> &VecDeque<RoomEvent> {
        &self.history
    }

    /// Whether older committed public events have already been evicted from memory.
    pub fn history_gap(&self) -> bool {
        self.history
            .front()
            .map_or(self.seq > 0, |first| first.seq > 1)
    }

    fn next_seq(&self) -> Result<u64, GroupRefusal> {
        self.seq
            .checked_add(1)
            .ok_or(GroupRefusal::SequenceOverflow)
    }

    fn already_replied(&self, trigger_seq: u64) -> bool {
        self.replied_seqs.contains(&trigger_seq)
    }

    fn check_bot(&self, bot: &str, trigger_seq: u64) -> Result<(), GroupRefusal> {
        if !self.has_bot(bot) {
            return Err(GroupRefusal::UnknownBot);
        }
        if self.already_replied(trigger_seq) {
            return Err(GroupRefusal::DuplicateBotReply);
        }
        Ok(())
    }

    fn decide_membership(
        &self,
        seq: u64,
        actor: &str,
        member: &str,
        adding: bool,
    ) -> Result<GroupFact, GroupRefusal> {
        if !self.is_owner(actor) {
            return Err(GroupRefusal::NotOwner);
        }
        if adding {
            if member.trim().is_empty() {
                return Err(GroupRefusal::EmptyMessage);
            }
            if self.members.contains(member) {
                return Err(GroupRefusal::AlreadyMember);
            }
            return Ok(GroupFact {
                event: RoomEvent {
                    seq,
                    author: Author::System,
                    kind: EventKind::MemberJoined {
                        user: String::from(member),
                    },
                },
                visited: None,
            });
        }
        if self.owner == member {
            return Err(GroupRefusal::CannotRevokeOwner);
        }
        if !self.members.contains(member) {
            return Err(GroupRefusal::MemberAbsent);
        }
        Ok(GroupFact {
            event: RoomEvent {
                seq,
                author: Author::System,
                kind: EventKind::MemberRevoked {
                    user: String::from(member),
                },
            },
            visited: None,
        })
    }
}

impl Aggregate for GroupRoom {
    type Command = GroupCommand;
    type Event = GroupFact;
    type Rejection = GroupRefusal;

    fn decide(&self, command: &GroupCommand) -> Result<GroupFact, GroupRefusal> {
        let seq = self.next_seq()?;
        match command {
            GroupCommand::AddMember { actor, member } => {
                self.decide_membership(seq, actor, member, true)
            }
            GroupCommand::RevokeMember { actor, member } => {
                self.decide_membership(seq, actor, member, false)
            }
            GroupCommand::SendMessage { sender, text } => {
                if !self.is_member(sender) {
                    return Err(GroupRefusal::NotMember);
                }
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err(GroupRefusal::EmptyMessage);
                }
                Ok(GroupFact {
                    event: RoomEvent {
                        seq,
                        author: Author::User(sender.clone()),
                        kind: EventKind::Message {
                            text: String::from(trimmed),
                            in_reply_to: None,
                        },
                    },
                    visited: None,
                })
            }
            GroupCommand::BotReply {
                bot,
                in_reply_to,
                text,
            } => {
                self.check_bot(bot, *in_reply_to)?;
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err(GroupRefusal::EmptyMessage);
                }
                Ok(GroupFact {
                    event: RoomEvent {
                        seq,
                        author: Author::Bot(bot.clone()),
                        kind: EventKind::Message {
                            text: String::from(trimmed),
                            in_reply_to: Some(*in_reply_to),
                        },
                    },
                    visited: None,
                })
            }
            GroupCommand::BotVisit {
                bot,
                in_reply_to,
                count,
            } => {
                self.check_bot(bot, *in_reply_to)?;
                let visited = self
                    .visits
                    .decide(&Visit(*count))
                    .map_err(GroupRefusal::Visit)?;
                Ok(GroupFact {
                    event: RoomEvent {
                        seq,
                        author: Author::Bot(bot.clone()),
                        kind: EventKind::Message {
                            text: format!("Room visits: {}", visited.total),
                            in_reply_to: Some(*in_reply_to),
                        },
                    },
                    visited: Some(visited),
                })
            }
        }
    }

    fn evolve(&self, fact: &GroupFact) -> Self {
        let mut next = self.clone();
        next.seq = fact.event.seq;
        if let Some(visited) = fact.visited {
            next.visits = next.visits.evolve(&visited);
        }
        match &fact.event.kind {
            EventKind::MemberJoined { user } => {
                next.members.insert(user.clone());
            }
            EventKind::MemberRevoked { user } => {
                next.members.remove(user);
            }
            EventKind::Message {
                in_reply_to: Some(trigger),
                ..
            } if matches!(fact.event.author, Author::Bot(_)) => {
                let cap = next.history_limit.max(MIN_REPLIED_WINDOW);
                if next.replied_seqs.len() >= cap {
                    next.replied_seqs.pop_front();
                }
                next.replied_seqs.push_back(*trigger);
            }
            EventKind::Message { .. } => {}
        }
        if next.history_limit > 0 {
            if next.history.len() >= next.history_limit {
                next.history.pop_front();
            }
            next.history.push_back(fact.event.clone());
        }
        next
    }
}

/// Reaction decided by a bot participant upon observing a committed [`RoomEvent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotReaction {
    /// Do not respond (always returned for bot-authored and system events).
    Ignore,
    /// Submit a follow-up [`GroupCommand`] to the room actor.
    Command(GroupCommand),
}

/// Pure bot-participant reaction function for one committed room event.
///
/// Structurally prevents self-triggering loops by ignoring [`Author::Bot`] and
/// [`Author::System`] events before inspecting any text.
pub fn react_as_bot(bot: &str, event: &RoomEvent) -> BotReaction {
    let Author::User(sender) = &event.author else {
        return BotReaction::Ignore;
    };
    let EventKind::Message { text, .. } = &event.kind else {
        return BotReaction::Ignore;
    };
    let trimmed = text.trim();
    let command = match trimmed {
        "/visit" => GroupCommand::BotVisit {
            bot: String::from(bot),
            in_reply_to: event.seq,
            count: 1,
        },
        "/help" => GroupCommand::BotReply {
            bot: String::from(bot),
            in_reply_to: event.seq,
            text: String::from(
                "Room commands: /visit, /help, or any message. Use the Private Bot panel for /name registration.",
            ),
        },
        "/name" => GroupCommand::BotReply {
            bot: String::from(bot),
            in_reply_to: event.seq,
            text: format!(
                "@{sender}: /name is private — switch to the Private Bot panel to register."
            ),
        },
        _ => GroupCommand::BotReply {
            bot: String::from(bot),
            in_reply_to: event.seq,
            text: format!("@{sender} heard: {trimmed}"),
        },
    };
    BotReaction::Command(command)
}

/// Private per-user registration dialog keyed separately from [`GroupRoom`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivateDialog {
    profile: Profile,
}

impl PrivateDialog {
    /// Restore a [`PrivateDialog`] from a persisted [`Profile`] state.
    pub const fn from_profile(profile: Profile) -> Self {
        Self { profile }
    }

    /// Current underlying registration state.
    pub const fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Human-readable status hint for UI reconnection snapshots.
    pub fn prompt(&self) -> String {
        match &self.profile {
            Profile::Idle => String::from("Send /name to register privately."),
            Profile::Name => String::from("What is your name?"),
            Profile::Confirm { name } => format!("Save name {name}?"),
            Profile::Saved { name } => format!("Your name is {name}"),
        }
    }

    /// Advance the private registration form without touching shared room state.
    pub fn step(&self, input: &str) -> Transition<Self, String> {
        let text = input.trim();
        match text {
            "/reset" => Go(
                Self::default(),
                String::from("Profile cleared. Send /name to begin."),
            ),
            "/help" => Stay(String::from(
                "Private commands: /name, /cancel, /reset, /help.",
            )),
            _ => match self.profile.step(text) {
                Pass => Stay(match &self.profile {
                    Profile::Confirm { name } => format!("Save name {name}? Reply yes or no."),
                    Profile::Name => String::from("Enter your name or use /cancel."),
                    _ => String::from("Send /name to get started or /help for commands."),
                }),
                matched => matched.map_state(|profile| Self { profile }),
            },
        }
    }
}
