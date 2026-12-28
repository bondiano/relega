//! Portable multi-member room state, bot-participant rules, and private dialog.
//!
//! Runs under `#![no_std]` with `alloc` and zero transport or runtime coupling.
//! A host assigns one actor key to each [`GroupRoom`] (for membership, shared
//! ordering, and room visits) and a separate actor key to each participant's
//! [`PrivateDialog`].

use alloc::collections::{BTreeSet, VecDeque};
use alloc::format;
use alloc::string::String;
use core::fmt;
use core::str::FromStr;

use relega_core::command::{BotCommands as _, CommandArgsError};
use relega_core::domain::Aggregate;
use relega_core::scene::{
    Scene,
    Transition::{self, Go, Pass, Stay},
};
use relega_macros::BotCommands;
#[cfg(feature = "serde")]
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Profile, Refusal, Room, Visit, Visited};

/// Default number of recent public room events retained in memory for reconnects.
pub const DEFAULT_HISTORY_LIMIT: usize = 64;

/// Default bot participant identifier in a room.
pub const DEFAULT_BOT_ID: &str = "room-bot";

/// Timer/reminder bot participant identifier in a room.
pub const TIMER_BOT_ID: &str = "timer-bot";

/// Snapshot schema version embedded in serialized room and private dialog snapshots.
pub const DOMAIN_SCHEMA_VERSION: u32 = 1;

const MIN_REPLIED_WINDOW: usize = 64;
const MAX_REMINDER_SECS: u64 = 3600;

/// Who authored a public event in a room timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", content = "id", rename_all = "snake_case")
)]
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
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum EventKind {
    /// A chat message posted by a human member or bot participant.
    Message {
        /// Validated message text.
        text: String,
        /// Triggering sequence number when authored as a bot reply.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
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
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct RoomEvent {
    /// Monotonic 1-based sequence number assigned by the room actor.
    pub seq: u64,
    /// Author of the event.
    pub author: Author,
    /// Public event payload.
    #[cfg_attr(feature = "serde", serde(rename = "event"))]
    pub kind: EventKind,
}

/// Commands decided exclusively by a [`GroupRoom`] state owner.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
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
    /// Registered bot participant posts an asynchronous announcement (for example
    /// when a scheduled `/remind` timer fires).
    BotAnnouncement {
        /// Bot participant identifier.
        bot: String,
        /// Announcement body.
        text: String,
    },
}

/// Committed fact produced by [`GroupRoom::decide`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct GroupFact {
    /// Ordered public room event.
    pub event: RoomEvent,
    /// Updated visit counter when a `/visit` command succeeded.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub visited: Option<Visited>,
}

/// Domain rejection that leaves [`GroupRoom`] state unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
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

impl fmt::Display for GroupRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Parsed `/remind <seconds> <text>` arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderSpec {
    /// Delay in seconds (`1..=3600`).
    pub seconds: u64,
    /// Non-empty reminder text.
    pub text: String,
}

impl FromStr for ReminderSpec {
    type Err = &'static str;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let trimmed = raw.trim();
        let Some((secs_raw, text_raw)) = trimmed.split_once(char::is_whitespace) else {
            return Err("usage: /remind <seconds> <text>");
        };
        let secs: u64 = secs_raw
            .trim_end_matches('s')
            .parse()
            .map_err(|_| "seconds must be a positive integer")?;
        if secs == 0 || secs > MAX_REMINDER_SECS {
            return Err("seconds must be between 1 and 3600");
        }
        let text = text_raw.trim();
        if text.is_empty() {
            return Err("reminder text cannot be empty");
        }
        Ok(Self {
            seconds: secs,
            text: String::from(text),
        })
    }
}

/// Transport-agnostic slash commands supported inside shared rooms.
#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
pub enum RoomSlashCommand {
    /// Record one room visit.
    Visit,
    /// Show available room commands.
    Help,
    /// Redirect `/name` to the private dialog panel.
    Name,
    /// Schedule a timed room reminder: `/remind <seconds> <text>`.
    #[command(
        description = "Schedule a room reminder: /remind <seconds> <text>",
        rest
    )]
    Remind(ReminderSpec),
}

/// Transport-agnostic slash commands supported inside isolated private dialogs.
#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
pub enum PrivateSlashCommand {
    /// Start or inspect private name registration.
    Name,
    /// Cancel an in-progress registration step.
    Cancel,
    /// Clear the saved private profile.
    Reset,
    /// Show private dialog commands.
    Help,
}

#[cfg(feature = "serde")]
const fn default_schema_version() -> u32 {
    DOMAIN_SCHEMA_VERSION
}

/// Shared room state owned by one room key.
///
/// Owns room membership, bot registration, the shared [`Room`] visit counter,
/// monotonic timeline sequence numbers, and a bounded in-memory ring buffer of
/// recent public events. Private dialog state lives on a separate key via
/// [`PrivateDialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct GroupRoom {
    #[cfg_attr(feature = "serde", serde(default = "default_schema_version"))]
    schema_version: u32,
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
        Self::with_bots(owner, [bot], history_limit)
    }

    /// Create a room owned by `owner` with multiple registered bot participants.
    pub fn with_bots(
        owner: String,
        bots: impl IntoIterator<Item = String>,
        history_limit: usize,
    ) -> Self {
        let mut members = BTreeSet::new();
        members.insert(owner.clone());
        let bots: BTreeSet<String> = bots.into_iter().collect();
        Self {
            schema_version: DOMAIN_SCHEMA_VERSION,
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
            GroupCommand::BotAnnouncement { bot, text } => {
                if !self.has_bot(bot) {
                    return Err(GroupRefusal::UnknownBot);
                }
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
                            in_reply_to: None,
                        },
                    },
                    visited: None,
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

/// Pure bot-participant reaction function for the primary room bot (`room-bot`).
///
/// Structurally prevents self-triggering loops by ignoring [`Author::Bot`] and
/// [`Author::System`] events before inspecting any text. Ignores `/remind` so
/// [`react_as_timer_bot`] owns timer reminders without duplicate replies.
pub fn react_as_bot(bot: &str, event: &RoomEvent) -> BotReaction {
    let Author::User(sender) = &event.author else {
        return BotReaction::Ignore;
    };
    let EventKind::Message { text, .. } = &event.kind else {
        return BotReaction::Ignore;
    };
    let trimmed = text.trim();
    match RoomSlashCommand::parse_text(trimmed) {
        Some(Ok(RoomSlashCommand::Visit)) => BotReaction::Command(GroupCommand::BotVisit {
            bot: String::from(bot),
            in_reply_to: event.seq,
            count: 1,
        }),
        Some(Ok(RoomSlashCommand::Help)) => BotReaction::Command(GroupCommand::BotReply {
            bot: String::from(bot),
            in_reply_to: event.seq,
            text: String::from(
                "Room commands: /visit, /help, /remind <sec> <text>, or any message. Use the Private Bot panel for /name registration.",
            ),
        }),
        Some(Ok(RoomSlashCommand::Name)) => BotReaction::Command(GroupCommand::BotReply {
            bot: String::from(bot),
            in_reply_to: event.seq,
            text: format!(
                "@{sender}: /name is private — switch to the Private Bot panel to register."
            ),
        }),
        Some(Ok(RoomSlashCommand::Remind(_))) => BotReaction::Ignore,
        Some(Err(
            CommandArgsError::MissingArgument { command }
            | CommandArgsError::InvalidArgument { command, .. }
            | CommandArgsError::UnexpectedExtraArgs { command, .. },
        )) if command == "remind" => BotReaction::Ignore,
        _ => BotReaction::Command(GroupCommand::BotReply {
            bot: String::from(bot),
            in_reply_to: event.seq,
            text: format!("@{sender} heard: {trimmed}"),
        }),
    }
}

/// Reaction decided by `timer-bot` upon observing a committed [`RoomEvent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimerBotReaction {
    /// Event is not a `/remind` command from a human member.
    Ignore,
    /// Post an immediate acknowledgement and schedule a delayed announcement.
    Schedule {
        /// Immediate reply confirming the timer.
        ack: GroupCommand,
        /// Delay in seconds before firing the announcement.
        delay_secs: u64,
        /// Delayed announcement command to dispatch when the timer fires.
        fire: GroupCommand,
    },
    /// Invalid `/remind` usage reply.
    Reply(GroupCommand),
}

/// Pure reaction function for `timer-bot`, parsing `/remind <seconds> <text>`.
pub fn react_as_timer_bot(bot: &str, event: &RoomEvent) -> TimerBotReaction {
    let Author::User(sender) = &event.author else {
        return TimerBotReaction::Ignore;
    };
    let EventKind::Message { text, .. } = &event.kind else {
        return TimerBotReaction::Ignore;
    };
    match RoomSlashCommand::parse_text(text.trim()) {
        Some(Ok(RoomSlashCommand::Remind(spec))) => TimerBotReaction::Schedule {
            ack: GroupCommand::BotReply {
                bot: String::from(bot),
                in_reply_to: event.seq,
                text: format!(
                    "@{sender}: reminder armed for {}s — {}",
                    spec.seconds, spec.text
                ),
            },
            delay_secs: spec.seconds,
            fire: GroupCommand::BotAnnouncement {
                bot: String::from(bot),
                text: format!("⏰ @{sender}: {}", spec.text),
            },
        },
        Some(Err(err))
            if matches!(
                &err,
                CommandArgsError::MissingArgument { command }
                    | CommandArgsError::InvalidArgument { command, .. }
                    | CommandArgsError::UnexpectedExtraArgs { command, .. }
                    if command == "remind"
            ) =>
        {
            TimerBotReaction::Reply(GroupCommand::BotReply {
                bot: String::from(bot),
                in_reply_to: event.seq,
                text: format!("@{sender}: {err}"),
            })
        }
        _ => TimerBotReaction::Ignore,
    }
}

/// Fieldless stage enum for [`PrivateDialog`] enabling automatic stage funnels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrivateStage {
    /// Waiting for `/name`.
    Idle,
    /// Awaiting user name input.
    Name,
    /// Awaiting `yes`/`no` confirmation.
    Confirm,
    /// Registration completed.
    Saved,
}

/// Commands accepted by [`PrivateDialog`] as a pure [`Aggregate`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum PrivateCommand {
    /// User-entered private message or slash command.
    Input {
        /// Raw message text.
        text: String,
    },
    /// Inactivity timeout firing when an unfinished `/name` dialog expires.
    Timeout,
}

/// Committed turn fact produced by [`PrivateDialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PrivateFact {
    /// Trimmed user text (or `"[timeout]"` for timer expiry).
    pub user_text: String,
    /// Bot reply text for this turn.
    pub reply_text: String,
    /// Updated UI status prompt after applying this turn.
    pub prompt: String,
    /// Next committed private dialog state.
    pub next_dialog: PrivateDialog,
}

/// Domain refusal for [`PrivateDialog`] turns that should not mutate state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PrivateRefusal {
    /// Timeout fired while the dialog was already idle or saved.
    NotInProgress,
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

    /// Whether the dialog is mid-flow (`Name` or `Confirm`) and eligible for inactivity timeout.
    #[must_use]
    pub const fn is_in_progress(&self) -> bool {
        matches!(self.profile, Profile::Name | Profile::Confirm { .. })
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
        match PrivateSlashCommand::parse_text(text) {
            Some(Ok(PrivateSlashCommand::Reset)) => Go(
                Self::default(),
                String::from("Profile cleared. Send /name to begin."),
            ),
            Some(Ok(PrivateSlashCommand::Help)) => Stay(String::from(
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

impl Scene for PrivateDialog {
    const NAME: &'static str = "private_dialog";
    type Stage = PrivateStage;

    fn stage(&self) -> Self::Stage {
        match self.profile {
            Profile::Idle => PrivateStage::Idle,
            Profile::Name => PrivateStage::Name,
            Profile::Confirm { .. } => PrivateStage::Confirm,
            Profile::Saved { .. } => PrivateStage::Saved,
        }
    }

    fn stage_name(&self) -> &'static str {
        match self.profile {
            Profile::Idle => "Idle",
            Profile::Name => "Name",
            Profile::Confirm { .. } => "Confirm",
            Profile::Saved { .. } => "Saved",
        }
    }
}

impl Aggregate for PrivateDialog {
    type Command = PrivateCommand;
    type Event = PrivateFact;
    type Rejection = PrivateRefusal;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        match command {
            PrivateCommand::Timeout => {
                if !self.is_in_progress() {
                    return Err(PrivateRefusal::NotInProgress);
                }
                let next_dialog = Self::default();
                let prompt = next_dialog.prompt();
                Ok(PrivateFact {
                    user_text: String::from("[timeout]"),
                    reply_text: String::from(
                        "Private registration timed out after inactivity. Send /name to start again.",
                    ),
                    prompt,
                    next_dialog,
                })
            }
            PrivateCommand::Input { text } => {
                let trimmed = text.trim();
                let (next_dialog, reply_text) = match self.step(trimmed) {
                    Go(next, reply) => (next, reply),
                    Stay(reply) => (self.clone(), reply),
                    Pass => (
                        self.clone(),
                        String::from("Send /name to get started or /help for commands."),
                    ),
                };
                let prompt = next_dialog.prompt();
                Ok(PrivateFact {
                    user_text: String::from(trimmed),
                    reply_text,
                    prompt,
                    next_dialog,
                })
            }
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        event.next_dialog.clone()
    }
}

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum SerdeProfile {
    Idle,
    Name,
    Confirm { name: String },
    Saved { name: String },
}

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
struct SerdePrivateDialog {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(flatten)]
    profile: SerdeProfile,
}

#[cfg(feature = "serde")]
impl Serialize for PrivateDialog {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let profile = match &self.profile {
            Profile::Idle => SerdeProfile::Idle,
            Profile::Name => SerdeProfile::Name,
            Profile::Confirm { name } => SerdeProfile::Confirm { name: name.clone() },
            Profile::Saved { name } => SerdeProfile::Saved { name: name.clone() },
        };
        SerdePrivateDialog {
            schema_version: DOMAIN_SCHEMA_VERSION,
            profile,
        }
        .serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for PrivateDialog {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = SerdePrivateDialog::deserialize(deserializer)?;
        let profile = match raw.profile {
            SerdeProfile::Idle => Profile::Idle,
            SerdeProfile::Name => Profile::Name,
            SerdeProfile::Confirm { name } => Profile::Confirm { name },
            SerdeProfile::Saved { name } => Profile::Saved { name },
        };
        Ok(Self { profile })
    }
}
