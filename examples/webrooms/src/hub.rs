//! Two-registry room orchestration: room actors (`room_id`), isolated private
//! bot actors (`(room_id, user_id)`), non-blocking bounded fan-out hub,
//! optional SQLite WAL durable persistence, and optional live 3-voter cluster gateway.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;
use std::future::ready;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

use relega_cluster::Rejection;
use relega_cluster_net::ClusterNode;
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::domain::{Address, Aggregate};
use relega_core::scene::Transition;
use relega_room::group::{
    Author, BotReaction, DEFAULT_BOT_ID, DEFAULT_HISTORY_LIMIT, EventKind, GroupCommand, GroupFact,
    GroupRefusal, GroupRoom, PrivateDialog, RoomEvent, react_as_bot,
};
use relega_tokio::{
    Actors, HealthReport, HealthStatus, Initialize, Loader, Registry, RejectReason, Ticket,
    TurnError,
};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tracing::warn;

use crate::auth::AuthStore;
use crate::persistence::{
    ClusterPrivateBackend, DurableCommandAdmission, DurableStore, StreamReplayPlan,
};
use crate::protocol::{
    CLOSE_GOING_AWAY, CLOSE_REVOKED, CLOSE_SLOW_CONSUMER, CommittedReply, PrivateRole, RoomSummary,
    Scope, ServerFrame, WireReceiptStatus,
};

const ROOM_NS: u64 = 1;
const PRIVATE_NS: u64 = 2;
const BOT_QUEUE_CAPACITY: usize = 256;

/// Runtime configuration for [`RoomService`] and the WebSocket server.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub(crate) outgoing_queue_capacity: usize,
    pub(crate) write_timeout: Duration,
    pub(crate) history_limit: usize,
    pub(crate) room_mailbox_capacity: usize,
    pub(crate) max_in_flight: usize,
    pub(crate) shutdown_grace: Duration,
    /// Optional SQLite database file path enabling restart-safe snapshots, receipts, and replay.
    pub(crate) db_path: Option<PathBuf>,
    /// Optional live cluster node routing private dialogs across multi-gateway handoff.
    pub(crate) cluster_node: Option<ClusterNode>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            outgoing_queue_capacity: 32,
            write_timeout: Duration::from_secs(5),
            history_limit: DEFAULT_HISTORY_LIMIT,
            room_mailbox_capacity: 64,
            max_in_flight: 256,
            shutdown_grace: Duration::from_secs(5),
            db_path: None,
            cluster_node: None,
        }
    }
}

/// Terminal reason pushed to a WebSocket writer task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseReason {
    Revoked,
    SlowConsumer,
    Shutdown,
}

impl CloseReason {
    pub(crate) const fn code(self) -> u16 {
        match self {
            Self::Revoked => CLOSE_REVOKED,
            Self::SlowConsumer => CLOSE_SLOW_CONSUMER,
            Self::Shutdown => CLOSE_GOING_AWAY,
        }
    }

    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Revoked => "membership_revoked",
            Self::SlowConsumer => "slow_consumer",
            Self::Shutdown => "server_shutting_down",
        }
    }
}

/// One live WebSocket subscriber handle registered inside [`SubscriberHub`].
pub(crate) struct Subscriber {
    pub(crate) conn_id: u64,
    pub(crate) user: Arc<str>,
    pub(crate) tx: mpsc::Sender<ServerFrame>,
    pub(crate) close_tx: watch::Sender<Option<CloseReason>>,
}

/// Bounded non-blocking subscriber registry shared across rooms and private bot turns.
#[derive(Default)]
pub(crate) struct SubscriberHub {
    next_conn_id: AtomicU64,
    rooms: Mutex<HashMap<Arc<str>, Vec<Subscriber>>>,
    drained: Notify,
}

impl SubscriberHub {
    pub(crate) fn next_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) fn insert(&self, room_id: &Arc<str>, subscriber: Subscriber) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        rooms
            .entry(Arc::clone(room_id))
            .or_default()
            .push(subscriber);
    }

    pub(crate) fn remove(&self, room_id: &str, conn_id: u64) {
        let empty = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(subs) = rooms.get_mut(room_id) {
                subs.retain(|sub| sub.conn_id != conn_id);
                if subs.is_empty() {
                    rooms.remove(room_id);
                }
            }
            rooms.is_empty()
        };
        if empty {
            self.drained.notify_waiters();
        }
    }

    #[cfg(test)]
    pub(crate) fn active_in_room(&self, room_id: &str) -> usize {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(room_id)
            .map_or(0, Vec::len)
    }

    pub(crate) fn total_active(&self) -> usize {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(Vec::len)
            .sum()
    }

    /// Immediately evict every open tab belonging to `user` in `room_id`.
    pub(crate) fn revoke_user(&self, room_id: &str, user: &str) {
        let mut evicted = Vec::new();
        let empty = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(subs) = rooms.get_mut(room_id) {
                let mut kept = Vec::with_capacity(subs.len());
                for sub in subs.drain(..) {
                    if sub.user.as_ref() == user {
                        evicted.push(sub.close_tx);
                    } else {
                        kept.push(sub);
                    }
                }
                if kept.is_empty() {
                    rooms.remove(room_id);
                } else {
                    *subs = kept;
                }
            }
            rooms.is_empty()
        };
        for close_tx in evicted {
            close_tx.send_replace(Some(CloseReason::Revoked));
        }
        if empty {
            self.drained.notify_waiters();
        }
    }

    /// Fan out a public room frame without blocking; evict slow readers immediately.
    pub(crate) fn broadcast_room(&self, room_id: &str, frame: &ServerFrame) {
        let mut slow = Vec::new();
        let empty = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(subs) = rooms.get_mut(room_id) {
                let mut kept = Vec::with_capacity(subs.len());
                for sub in subs.drain(..) {
                    match sub.tx.try_send(frame.clone()) {
                        Ok(()) => kept.push(sub),
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            slow.push(sub.close_tx);
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                    }
                }
                if kept.is_empty() {
                    rooms.remove(room_id);
                } else {
                    *subs = kept;
                }
            }
            rooms.is_empty()
        };
        for close_tx in slow {
            close_tx.send_replace(Some(CloseReason::SlowConsumer));
        }
        if empty {
            self.drained.notify_waiters();
        }
    }

    /// Deliver private bot dialog frames strictly to `user`'s tabs in `room_id`.
    pub(crate) fn send_private(&self, room_id: &str, user: &str, frames: &[ServerFrame]) {
        let mut slow = Vec::new();
        let empty = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(subs) = rooms.get_mut(room_id) {
                let mut kept = Vec::with_capacity(subs.len());
                for sub in subs.drain(..) {
                    if sub.user.as_ref() != user {
                        kept.push(sub);
                        continue;
                    }
                    let mut status = DeliveryStatus::Ok;
                    for frame in frames {
                        match sub.tx.try_send(frame.clone()) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                status = DeliveryStatus::Full;
                                break;
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => {
                                status = DeliveryStatus::Closed;
                                break;
                            }
                        }
                    }
                    match status {
                        DeliveryStatus::Ok => kept.push(sub),
                        DeliveryStatus::Full => slow.push(sub.close_tx),
                        DeliveryStatus::Closed => {}
                    }
                }
                if kept.is_empty() {
                    rooms.remove(room_id);
                } else {
                    *subs = kept;
                }
            }
            rooms.is_empty()
        };
        for close_tx in slow {
            close_tx.send_replace(Some(CloseReason::SlowConsumer));
        }
        if empty {
            self.drained.notify_waiters();
        }
    }

    /// Signal every live subscriber to close cleanly on server shutdown.
    pub(crate) fn close_all(&self, reason: CloseReason) {
        let closers: Vec<watch::Sender<Option<CloseReason>>> = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            rooms
                .values()
                .flat_map(|subs| subs.iter().map(|s| s.close_tx.clone()))
                .collect()
        };
        for close_tx in closers {
            close_tx.send_replace(Some(reason));
        }
    }

    pub(crate) async fn wait_drained(&self, limit: Duration) -> bool {
        timeout(limit, async {
            loop {
                let notified = self.drained.notified();
                if self.total_active() == 0 {
                    return;
                }
                notified.await;
            }
        })
        .await
        .is_ok()
    }
}

enum DeliveryStatus {
    Ok,
    Full,
    Closed,
}

#[derive(Clone)]
struct RoomSeed {
    owner: String,
    bot: String,
    history_limit: usize,
}

#[derive(Default)]
struct RoomDirectory {
    seeds: Mutex<BTreeMap<Arc<str>, RoomSeed>>,
}

impl RoomDirectory {
    fn create(&self, room_id: Arc<str>, owner: String, history_limit: usize) -> bool {
        let mut seeds = self.seeds.lock().unwrap_or_else(PoisonError::into_inner);
        if seeds.contains_key(&room_id) {
            return false;
        }
        seeds.insert(
            room_id,
            RoomSeed {
                owner,
                bot: DEFAULT_BOT_ID.to_owned(),
                history_limit,
            },
        );
        true
    }

    fn insert_restored(&self, room_id: Arc<str>, room: &GroupRoom) {
        let mut seeds = self.seeds.lock().unwrap_or_else(PoisonError::into_inner);
        seeds.insert(
            room_id,
            RoomSeed {
                owner: room.owner().to_owned(),
                bot: room
                    .bots()
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_BOT_ID.to_owned()),
                history_limit: room.history_limit(),
            },
        );
    }

    fn exists(&self, room_id: &str) -> bool {
        self.seeds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(room_id)
    }

    fn load(&self, room_id: &str, durable: &DurableStore) -> Option<GroupRoom> {
        if let Ok(Some(restored)) = durable.load_room(room_id) {
            return Some(restored);
        }
        let seed = self
            .seeds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(room_id)
            .cloned()?;
        Some(GroupRoom::new(seed.owner, seed.bot, seed.history_limit))
    }

    fn ids(&self) -> Vec<Arc<str>> {
        self.seeds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RoomTurnError {
    NotFound,
    Refusal(GroupRefusal),
    Overloaded(RejectReason),
    Stopped,
    Storage(String),
}

impl fmt::Display for RoomTurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("room not found"),
            Self::Refusal(refusal) => write!(f, "room refused command: {refusal:?}"),
            Self::Overloaded(reason) => write!(f, "room overloaded: {reason}"),
            Self::Stopped => f.write_str("room actor stopped"),
            Self::Storage(msg) => write!(f, "storage error: {msg}"),
        }
    }
}

impl Error for RoomTurnError {}

/// Durable command receipt returned by `RoomService` for caller-identified commands.
///
/// Reflects durable admission (`Accepted`), completed execution (`Committed`),
/// conflicting payload reuse (`Conflict`), or domain rejection (`Rejected`).
#[derive(Clone, Debug)]
pub(crate) struct CommandReceipt {
    pub(crate) status: WireReceiptStatus,
    pub(crate) seq: Option<u64>,
    pub(crate) reply: Option<String>,
    pub(crate) detail: Option<String>,
}

struct RoomDeps {
    hub: Arc<SubscriberHub>,
    durable: Arc<DurableStore>,
    bot_tx: mpsc::Sender<(Arc<str>, RoomEvent)>,
}

struct RoomInput {
    room_id: Arc<str>,
    action: RoomAction,
}

type RoomCommandReply =
    Mutex<Option<oneshot::Sender<Result<(GroupFact, Option<CommandReceipt>), RoomTurnError>>>>;

enum RoomAction {
    CheckMember {
        user: Arc<str>,
        reply: Mutex<Option<oneshot::Sender<bool>>>,
    },
    Summary {
        reply: Mutex<Option<oneshot::Sender<RoomSummary>>>,
    },
    #[cfg(test)]
    Compact {
        retain_from_pos: u64,
        reply: Mutex<Option<oneshot::Sender<Result<(), RoomTurnError>>>>,
    },
    Subscribe {
        subscriber: Mutex<Option<Subscriber>>,
        private_prompt: String,
        sub_id: String,
        last_cursor: Option<u64>,
        reply: Mutex<Option<oneshot::Sender<Result<(), RoomTurnError>>>>,
    },
    Command {
        command: GroupCommand,
        command_id: Option<String>,
        reply: RoomCommandReply,
    },
}

enum RoomReceiptDecision {
    AlreadyHandled,
    ProceedAuto,
    ProceedAdmitted(u64),
}

struct RoomPlugin;

impl RoomPlugin {
    fn handle_sync(ctx: &Context<'_, GroupRoom, RoomDeps, RoomInput>) -> Change<GroupRoom> {
        match &ctx.update.action {
            RoomAction::CheckMember { user, reply } => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(ctx.session.is_member(user));
                }
                Change::Handled
            }
            RoomAction::Summary { reply } => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(summary_of(&ctx.update.room_id, ctx.session));
                }
                Change::Handled
            }
            #[cfg(test)]
            RoomAction::Compact {
                retain_from_pos,
                reply,
            } => {
                let res = ctx
                    .deps
                    .durable
                    .compact_room_stream(&ctx.update.room_id, *retain_from_pos, ctx.session)
                    .map_err(|e| RoomTurnError::Storage(e.to_string()));
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(res);
                }
                Change::Handled
            }
            RoomAction::Subscribe {
                subscriber,
                private_prompt,
                sub_id,
                last_cursor,
                reply,
            } => {
                Self::handle_subscribe(ctx, subscriber, private_prompt, sub_id, *last_cursor, reply)
            }
            RoomAction::Command {
                command,
                command_id,
                reply,
            } => Self::handle_command(ctx, command, command_id.as_deref(), reply),
        }
    }

    fn handle_subscribe(
        ctx: &Context<'_, GroupRoom, RoomDeps, RoomInput>,
        subscriber: &Mutex<Option<Subscriber>>,
        private_prompt: &str,
        sub_id: &str,
        last_cursor: Option<u64>,
        reply: &Mutex<Option<oneshot::Sender<Result<(), RoomTurnError>>>>,
    ) -> Change<GroupRoom> {
        let Some(sub) = take_slot(subscriber) else {
            return Change::Handled;
        };
        if !ctx.session.is_member(&sub.user) {
            if let Some(tx) = take_slot(reply) {
                let _ = tx.send(Err(RoomTurnError::Refusal(GroupRefusal::NotMember)));
            }
            return Change::Handled;
        }
        let plan = match ctx
            .deps
            .durable
            .plan_room_replay(sub_id, &ctx.update.room_id, last_cursor)
        {
            Ok(plan) => plan,
            Err(err) => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Err(RoomTurnError::Storage(err.to_string())));
                }
                return Change::Handled;
            }
        };
        let (stream_cursor, gap, missed) = match plan {
            StreamReplayPlan::LiveOnly { current_cursor } => (current_cursor, None, Vec::new()),
            StreamReplayPlan::Gap {
                gap,
                current_cursor,
            } => (current_cursor, Some(gap), Vec::new()),
            StreamReplayPlan::Replay {
                events,
                current_cursor,
            } => (current_cursor, None, events),
        };
        let joined = ServerFrame::joined(
            &ctx.update.room_id,
            &sub.user,
            ctx.session,
            private_prompt.to_owned(),
            stream_cursor,
            gap,
        );
        if sub.tx.try_send(joined).is_err() {
            if let Some(tx) = take_slot(reply) {
                let _ = tx.send(Err(RoomTurnError::Overloaded(RejectReason::Full)));
            }
            return Change::Handled;
        }
        // Replay missed stream events strictly BEFORE registering for live fan-out.
        for (pos, wire_ev) in missed {
            let frame =
                ServerFrame::room_event(&ctx.update.room_id, &wire_ev.to_domain(), pos, true);
            if sub.tx.try_send(frame).is_err() {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Err(RoomTurnError::Overloaded(RejectReason::Full)));
                }
                return Change::Handled;
            }
        }
        ctx.deps.hub.insert(&ctx.update.room_id, sub);
        if let Some(tx) = take_slot(reply) {
            let _ = tx.send(Ok(()));
        }
        Change::Handled
    }

    fn resolve_room_receipt(
        ctx: &Context<'_, GroupRoom, RoomDeps, RoomInput>,
        command: &GroupCommand,
        command_id: Option<&str>,
        reply: &RoomCommandReply,
    ) -> RoomReceiptDecision {
        let (GroupCommand::SendMessage { sender, text }, Some(cid)) = (command, command_id) else {
            return RoomReceiptDecision::ProceedAuto;
        };
        match ctx
            .deps
            .durable
            .check_room_command_receipt(&ctx.update.room_id, sender, cid, text)
        {
            Ok(DurableCommandAdmission::Fresh { seq }) => RoomReceiptDecision::ProceedAdmitted(seq),
            Ok(DurableCommandAdmission::Pending { seq }) => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Ok((
                        placeholder_fact(ctx.session.seq()),
                        Some(CommandReceipt {
                            status: WireReceiptStatus::Accepted,
                            seq: Some(seq),
                            reply: None,
                            detail: None,
                        }),
                    )));
                }
                RoomReceiptDecision::AlreadyHandled
            }
            Ok(DurableCommandAdmission::Committed { seq, reply: saved }) => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Ok((
                        placeholder_fact(seq),
                        Some(CommandReceipt {
                            status: WireReceiptStatus::Committed,
                            seq: Some(seq),
                            reply: saved,
                            detail: None,
                        }),
                    )));
                }
                RoomReceiptDecision::AlreadyHandled
            }
            Ok(DurableCommandAdmission::Conflict) => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Ok((
                        placeholder_fact(ctx.session.seq()),
                        Some(CommandReceipt {
                            status: WireReceiptStatus::Conflict,
                            seq: None,
                            reply: None,
                            detail: Some("mutated payload for existing command_id".into()),
                        }),
                    )));
                }
                RoomReceiptDecision::AlreadyHandled
            }
            Err(err) => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Err(RoomTurnError::Storage(err.to_string())));
                }
                RoomReceiptDecision::AlreadyHandled
            }
        }
    }

    fn handle_command(
        ctx: &Context<'_, GroupRoom, RoomDeps, RoomInput>,
        command: &GroupCommand,
        command_id: Option<&str>,
        reply: &RoomCommandReply,
    ) -> Change<GroupRoom> {
        let admitted_seq = match Self::resolve_room_receipt(ctx, command, command_id, reply) {
            RoomReceiptDecision::AlreadyHandled => return Change::Handled,
            RoomReceiptDecision::ProceedAuto => None,
            RoomReceiptDecision::ProceedAdmitted(seq) => Some(seq),
        };

        match ctx.session.decide(command) {
            Ok(fact) => {
                let next = ctx.session.evolve(&fact);
                let cursor_res = if let Some(expected_seq) = admitted_seq {
                    ctx.deps.durable.complete_room_command(
                        &ctx.update.room_id,
                        expected_seq,
                        &next,
                        &fact.event,
                    )
                } else {
                    let auto_id = ctx.deps.durable.next_auto_command_id("sys");
                    ctx.deps
                        .durable
                        .persist_room_transition(
                            &ctx.update.room_id,
                            &auto_id,
                            format!("{command:?}").as_bytes(),
                            &next,
                            Some(&fact.event),
                        )
                        .map(|(_, cursor)| cursor)
                };
                let cursor = match cursor_res {
                    Ok(c) => c,
                    Err(err) => {
                        if let Some(tx) = take_slot(reply) {
                            let _ = tx.send(Err(RoomTurnError::Storage(err.to_string())));
                        }
                        return Change::Handled;
                    }
                };
                if let EventKind::MemberRevoked { user } = &fact.event.kind {
                    ctx.deps.hub.revoke_user(&ctx.update.room_id, user);
                }
                let frame =
                    ServerFrame::room_event(&ctx.update.room_id, &fact.event, cursor, false);
                ctx.deps.hub.broadcast_room(&ctx.update.room_id, &frame);
                if ctx
                    .deps
                    .bot_tx
                    .try_send((Arc::clone(&ctx.update.room_id), fact.event.clone()))
                    .is_err()
                {
                    warn!("bot participant event queue full or closed");
                }
                let receipt = command_id.map(|_| CommandReceipt {
                    status: WireReceiptStatus::Committed,
                    seq: Some(fact.event.seq),
                    reply: None,
                    detail: None,
                });
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Ok((fact, receipt)));
                }
                Change::Set(next)
            }
            Err(refusal) => {
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Err(RoomTurnError::Refusal(refusal)));
                }
                Change::Handled
            }
        }
    }
}

fn placeholder_fact(seq: u64) -> GroupFact {
    GroupFact {
        event: RoomEvent {
            seq,
            author: Author::System,
            kind: EventKind::Message {
                text: String::new(),
                in_reply_to: None,
            },
        },
        visited: None,
    }
}

impl Plugin<GroupRoom, RoomTurnError, RoomDeps, RoomInput> for RoomPlugin {
    fn handle(
        &self,
        ctx: Context<'_, GroupRoom, RoomDeps, RoomInput>,
    ) -> impl Future<Output = Result<Change<GroupRoom>, RoomTurnError>> + Send {
        ready(Ok(Self::handle_sync(&ctx)))
    }
}

struct PrivateDeps {
    hub: Arc<SubscriberHub>,
    durable: Arc<DurableStore>,
}

struct PrivateInput {
    room_id: Arc<str>,
    user: Arc<str>,
    seq: u64,
    command_id: Option<String>,
    text: String,
    reply_tx: Mutex<Option<oneshot::Sender<Result<String, String>>>>,
}

#[derive(Clone, Debug)]
struct PrivateTurnError(String);

impl fmt::Display for PrivateTurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for PrivateTurnError {}

struct PrivatePlugin;

impl Plugin<PrivateDialog, PrivateTurnError, PrivateDeps, PrivateInput> for PrivatePlugin {
    async fn handle(
        &self,
        ctx: Context<'_, PrivateDialog, PrivateDeps, PrivateInput>,
    ) -> Result<Change<PrivateDialog>, PrivateTurnError> {
        // Optional test pause hook right AFTER durable admission and before turn completion.
        ctx.deps.durable.maybe_pause_after_admit().await;

        let trimmed = ctx.update.text.trim();
        let (next_dialog, change, reply_text, next_prompt) = match ctx.session.step(trimmed) {
            Transition::Go(next, reply) => {
                let prompt = next.prompt();
                (next.clone(), Change::Set(next), reply, prompt)
            }
            Transition::Stay(reply) => (
                ctx.session.clone(),
                Change::Handled,
                reply,
                ctx.session.prompt(),
            ),
            Transition::Pass => (
                ctx.session.clone(),
                Change::Handled,
                String::from("Send /name to get started or /help for commands."),
                ctx.session.prompt(),
            ),
        };

        if let Err(err) = ctx.deps.durable.complete_private_command(
            &ctx.update.room_id,
            &ctx.update.user,
            ctx.update.seq,
            &next_dialog,
            trimmed,
            &reply_text,
        ) {
            if let Some(tx) = take_slot(&ctx.update.reply_tx) {
                let _ = tx.send(Err(err.to_string()));
            }
            return Err(PrivateTurnError(err.to_string()));
        }

        let frames = [
            ServerFrame::private(
                &ctx.update.room_id,
                PrivateRole::User,
                trimmed.to_owned(),
                next_prompt.clone(),
                ctx.update.seq,
                ctx.update.command_id.clone(),
                false,
            ),
            ServerFrame::private(
                &ctx.update.room_id,
                PrivateRole::Bot,
                reply_text.clone(),
                next_prompt,
                ctx.update.seq,
                ctx.update.command_id.clone(),
                false,
            ),
        ];
        ctx.deps
            .hub
            .send_private(&ctx.update.room_id, &ctx.update.user, &frames);
        if let Some(tx) = take_slot(&ctx.update.reply_tx) {
            let _ = tx.send(Ok(reply_text));
        }
        Ok(change)
    }
}

fn take_slot<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

fn summary_of(room_id: &str, room: &GroupRoom) -> RoomSummary {
    RoomSummary {
        room_id: room_id.to_owned(),
        owner: room.owner().to_owned(),
        members: room.members().iter().cloned().collect(),
        bots: room.bots().iter().cloned().collect(),
        visitors: room.visitors(),
        seq: room.seq(),
    }
}

type RoomKey = Address<Arc<str>>;
type PrivateKey = Address<(Arc<str>, Arc<str>)>;
type RoomRoute = fn(&RoomInput) -> Option<RoomKey>;
type PrivateRoute = fn(&PrivateInput) -> Option<PrivateKey>;

#[expect(
    clippy::unnecessary_wraps,
    reason = "Registry::keyed selector requires fn(&M) -> Option<K>"
)]
fn route_room(input: &RoomInput) -> Option<RoomKey> {
    Some(Address {
        namespace: ROOM_NS,
        id: Arc::clone(&input.room_id),
    })
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Registry::keyed selector requires fn(&M) -> Option<K>"
)]
fn route_private(input: &PrivateInput) -> Option<PrivateKey> {
    Some(Address {
        namespace: PRIVATE_NS,
        id: (Arc::clone(&input.room_id), Arc::clone(&input.user)),
    })
}

struct RoomLoader {
    directory: Arc<RoomDirectory>,
    durable: Arc<DurableStore>,
}

impl Initialize<RoomKey, GroupRoom, RoomTurnError> for RoomLoader {
    fn initialize(
        &self,
        key: RoomKey,
    ) -> impl Future<Output = Result<GroupRoom, RoomTurnError>> + Send {
        ready(
            self.directory
                .load(&key.id, &self.durable)
                .ok_or(RoomTurnError::NotFound),
        )
    }
}

struct PrivateLoader {
    durable: Arc<DurableStore>,
}

impl Initialize<PrivateKey, PrivateDialog, PrivateTurnError> for PrivateLoader {
    fn initialize(
        &self,
        key: PrivateKey,
    ) -> impl Future<Output = Result<PrivateDialog, PrivateTurnError>> + Send {
        ready(
            self.durable
                .load_private(&key.id.0, &key.id.1)
                .map_err(|e| PrivateTurnError(e.to_string())),
        )
    }
}

type RoomActors<P> = Actors<
    Registry<P, Loader<RoomLoadFn>, RoomRoute, RoomInput>,
    RoomKey,
    GroupRoom,
    RoomTurnError,
    RoomDeps,
    RoomInput,
>;

type PrivateActors<P> = Actors<
    Registry<P, Loader<PrivateLoadFn>, PrivateRoute, PrivateInput>,
    PrivateKey,
    PrivateDialog,
    PrivateTurnError,
    PrivateDeps,
    PrivateInput,
>;

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type RoomLoadFn = Box<dyn Fn(RoomKey) -> BoxFuture<Result<GroupRoom, RoomTurnError>> + Send + Sync>;
type PrivateLoadFn =
    Box<dyn Fn(PrivateKey) -> BoxFuture<Result<PrivateDialog, PrivateTurnError>> + Send + Sync>;

/// Application service coordinating authentication, durable SQLite/cluster persistence,
/// room actors, private bot actors, bounded subscriptions, and the bot participant worker.
pub(crate) struct RoomService {
    config: Config,
    auth: Arc<AuthStore>,
    directory: Arc<RoomDirectory>,
    durable: Arc<DurableStore>,
    cluster: Option<ClusterPrivateBackend>,
    hub: Arc<SubscriberHub>,
    rooms: RoomDispatch,
    private_dialogs: PrivateDispatch,
    shutdown_tx: watch::Sender<bool>,
    draining: AtomicBool,
    bot_worker: Mutex<Option<JoinHandle<()>>>,
}

struct RoomDispatch {
    inner: Arc<dyn RoomRuntime>,
}

struct PrivateDispatch {
    inner: Arc<dyn PrivateRuntime>,
}

trait RoomRuntime: Send + Sync {
    fn dispatch_raw(&self, input: RoomInput) -> Result<Ticket<RoomTurnError>, RejectReason>;
    fn health_box(&self, probe: Duration) -> BoxedFuture<'_, HealthReport>;
    fn shutdown_box(&self, grace: Duration) -> BoxedFuture<'_, bool>;
}

trait PrivateRuntime: Send + Sync {
    fn dispatch_raw(&self, input: PrivateInput) -> Result<Ticket<PrivateTurnError>, RejectReason>;
    fn health_box(&self, probe: Duration) -> BoxedFuture<'_, HealthReport>;
    fn shutdown_box(&self, grace: Duration) -> BoxedFuture<'_, bool>;
}

impl<P> RoomRuntime for RoomActors<P>
where
    P: Program<GroupRoom, RoomTurnError, RoomDeps, RoomInput> + 'static,
{
    fn dispatch_raw(&self, input: RoomInput) -> Result<Ticket<RoomTurnError>, RejectReason> {
        self.try_dispatch(input).map_err(|rej| rej.reason)
    }

    fn health_box(&self, probe: Duration) -> BoxedFuture<'_, HealthReport> {
        Box::pin(self.health(probe))
    }

    fn shutdown_box(&self, grace: Duration) -> BoxedFuture<'_, bool> {
        Box::pin(self.shutdown(grace))
    }
}

impl<P> PrivateRuntime for PrivateActors<P>
where
    P: Program<PrivateDialog, PrivateTurnError, PrivateDeps, PrivateInput> + 'static,
{
    fn dispatch_raw(&self, input: PrivateInput) -> Result<Ticket<PrivateTurnError>, RejectReason> {
        self.try_dispatch(input).map_err(|rej| rej.reason)
    }

    fn health_box(&self, probe: Duration) -> BoxedFuture<'_, HealthReport> {
        Box::pin(self.health(probe))
    }

    fn shutdown_box(&self, grace: Duration) -> BoxedFuture<'_, bool> {
        Box::pin(self.shutdown(grace))
    }
}

impl RoomService {
    /// Start both actor registries, restore any persisted rooms/dialogs from SQLite,
    /// start the bot participant task, and seed the default `"lobby"` room on first boot.
    pub(crate) async fn start(config: Config) -> Result<Arc<Self>, Box<dyn Error + Send + Sync>> {
        let auth = Arc::new(AuthStore::with_users(&["alice", "bob", "charlie"]));
        let directory = Arc::new(RoomDirectory::default());
        let durable = DurableStore::open(config.db_path.as_deref())?;
        let cluster = config.cluster_node.clone().map(ClusterPrivateBackend::new);
        let hub = Arc::new(SubscriberHub::default());
        let (bot_tx, bot_rx) = mpsc::channel(BOT_QUEUE_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        // Restore previously created rooms from durable storage across process restarts.
        for room_id in durable.load_room_ids()? {
            if let Some(restored) = durable.load_room(&room_id)? {
                directory.insert_restored(Arc::from(room_id), &restored);
            }
        }

        let room_program = Bot::new(RoomDeps {
            hub: Arc::clone(&hub),
            durable: Arc::clone(&durable),
            bot_tx,
        })
        .plugin(RoomPlugin);

        let loader_dir = Arc::clone(&directory);
        let loader_durable = Arc::clone(&durable);
        let load_room: RoomLoadFn = Box::new(move |key: RoomKey| {
            let loader = RoomLoader {
                directory: Arc::clone(&loader_dir),
                durable: Arc::clone(&loader_durable),
            };
            Box::pin(async move { loader.initialize(key).await })
        });
        let room_actors =
            Registry::keyed_with_loader(room_program, load_room, route_room as RoomRoute)
                .mailbox_capacity(config.room_mailbox_capacity)
                .max_in_flight(config.max_in_flight)
                .max_actors(256)
                .idle_timeout(None)
                .start()?;

        let private_program = Bot::new(PrivateDeps {
            hub: Arc::clone(&hub),
            durable: Arc::clone(&durable),
        })
        .plugin(PrivatePlugin);
        let priv_durable = Arc::clone(&durable);
        let load_private: PrivateLoadFn = Box::new(move |key: PrivateKey| {
            let loader = PrivateLoader {
                durable: Arc::clone(&priv_durable),
            };
            Box::pin(async move { loader.initialize(key).await })
        });
        let private_actors = Registry::keyed_with_loader(
            private_program,
            load_private,
            route_private as PrivateRoute,
        )
        .mailbox_capacity(32)
        .max_in_flight(config.max_in_flight)
        .max_actors(1024)
        .idle_timeout(None)
        .start()?;

        let rooms = RoomDispatch {
            inner: Arc::new(room_actors),
        };
        let private_dialogs = PrivateDispatch {
            inner: Arc::new(private_actors),
        };

        let bot_rooms = Arc::clone(&rooms.inner);
        let bot_worker = tokio::spawn(run_bot_participant(bot_rooms, bot_rx, shutdown_rx));

        let service = Arc::new(Self {
            config,
            auth,
            directory,
            durable,
            cluster,
            hub,
            rooms,
            private_dialogs,
            shutdown_tx,
            draining: AtomicBool::new(false),
            bot_worker: Mutex::new(Some(bot_worker)),
        });

        // Pre-seed "lobby" only on first boot (never overwrite restored state after restart!).
        if !service.room_exists("lobby") {
            let _ = service.create_room("lobby", "alice").await?;
            let _ = service.add_member("lobby", "alice", "bob").await?;
        }

        Ok(service)
    }

    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    pub(crate) fn auth(&self) -> &AuthStore {
        &self.auth
    }

    pub(crate) fn hub(&self) -> &Arc<SubscriberHub> {
        &self.hub
    }

    #[cfg(test)]
    pub(crate) fn durable(&self) -> &Arc<DurableStore> {
        &self.durable
    }

    #[cfg(test)]
    pub(crate) fn cluster(&self) -> Option<&ClusterPrivateBackend> {
        self.cluster.as_ref()
    }

    pub(crate) fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub(crate) fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub(crate) fn room_exists(&self, room_id: &str) -> bool {
        self.directory.exists(room_id)
    }

    /// Create a room owned by `owner`, persist its initial snapshot, and initialize its actor.
    pub(crate) async fn create_room(
        &self,
        room_id: &str,
        owner: &str,
    ) -> Result<RoomSummary, RoomTurnError> {
        let key: Arc<str> = Arc::from(room_id);
        if !self.directory.create(
            Arc::clone(&key),
            owner.to_owned(),
            self.config.history_limit,
        ) {
            return Err(RoomTurnError::Refusal(GroupRefusal::AlreadyMember));
        }
        let initial = GroupRoom::new(
            owner.to_owned(),
            DEFAULT_BOT_ID.to_owned(),
            self.config.history_limit,
        );
        self.durable
            .register_room_id(room_id)
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?;
        let init_id = self.durable.next_auto_command_id("create");
        let _ = self
            .durable
            .persist_room_transition(room_id, &init_id, b"create", &initial, None)
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?;
        self.room_summary(&key).await
    }

    /// List all rooms that `user` is currently a member of.
    pub(crate) async fn list_rooms_for(&self, user: &str) -> Vec<RoomSummary> {
        let mut visible = Vec::new();
        for room_id in self.directory.ids() {
            if let Ok(summary) = self.room_summary(&room_id).await
                && summary.members.iter().any(|member| member == user)
            {
                visible.push(summary);
            }
        }
        visible
    }

    pub(crate) async fn room_summary(
        &self,
        room_id: &Arc<str>,
    ) -> Result<RoomSummary, RoomTurnError> {
        if !self.directory.exists(room_id) {
            return Err(RoomTurnError::NotFound);
        }
        let (tx, rx) = oneshot::channel();
        let ticket = self
            .rooms
            .inner
            .dispatch_raw(RoomInput {
                room_id: Arc::clone(room_id),
                action: RoomAction::Summary {
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)
    }

    /// Authoritative membership check executed through the room actor.
    pub(crate) async fn check_member(
        &self,
        room_id: &Arc<str>,
        user: &Arc<str>,
    ) -> Result<bool, RoomTurnError> {
        if !self.directory.exists(room_id) {
            return Err(RoomTurnError::NotFound);
        }
        let (tx, rx) = oneshot::channel();
        let ticket = self
            .rooms
            .inner
            .dispatch_raw(RoomInput {
                room_id: Arc::clone(room_id),
                action: RoomAction::CheckMember {
                    user: Arc::clone(user),
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)
    }

    pub(crate) async fn subscribe_socket(
        &self,
        room_id: &Arc<str>,
        subscriber: Subscriber,
        sub_id: String,
        last_cursor: Option<u64>,
    ) -> Result<(), RoomTurnError> {
        if !self.directory.exists(room_id) {
            return Err(RoomTurnError::NotFound);
        }
        let private_prompt = self.private_prompt(room_id, &subscriber.user).await;
        let (tx, rx) = oneshot::channel();
        let ticket = self
            .rooms
            .inner
            .dispatch_raw(RoomInput {
                room_id: Arc::clone(room_id),
                action: RoomAction::Subscribe {
                    subscriber: Mutex::new(Some(subscriber)),
                    private_prompt,
                    sub_id,
                    last_cursor,
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)?
    }

    async fn private_prompt(&self, room_id: &Arc<str>, user: &Arc<str>) -> String {
        if let Some(cluster) = &self.cluster {
            return cluster.prompt(room_id, user).await;
        }
        // Read the committed durable snapshot directly so WebSocket reconnects
        // never stall behind a currently executing or paused private actor turn.
        self.durable
            .load_private(room_id, user)
            .map_or_else(|_| PrivateDialog::default().prompt(), |d| d.prompt())
    }

    pub(crate) fn ack_cursor(
        &self,
        sub_id: &str,
        room_id: &str,
        cursor: u64,
    ) -> Result<u64, RoomTurnError> {
        self.durable
            .ack_room_cursor(sub_id, room_id, cursor)
            .map_err(|e| RoomTurnError::Storage(e.to_string()))
    }

    #[cfg(test)]
    pub(crate) async fn compact_room_stream(
        &self,
        room_id: &str,
        retain_from_pos: u64,
    ) -> Result<(), RoomTurnError> {
        let key: Arc<str> = Arc::from(room_id);
        let (tx, rx) = oneshot::channel();
        let ticket = self
            .rooms
            .inner
            .dispatch_raw(RoomInput {
                room_id: key,
                action: RoomAction::Compact {
                    retain_from_pos,
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)?
    }

    /// Fetch committed room events or private bot replies for an authorized member starting at `from_seq`.
    ///
    /// Rejects non-members and revoked members with [`GroupRefusal::NotMember`].
    pub(crate) async fn committed_events_for(
        &self,
        room_id: &Arc<str>,
        user: &Arc<str>,
        scope: Scope,
        from_seq: u64,
    ) -> Result<Vec<CommittedReply>, RoomTurnError> {
        if !self.check_member(room_id, user).await? {
            return Err(RoomTurnError::Refusal(GroupRefusal::NotMember));
        }
        match scope {
            Scope::Room => self
                .durable
                .committed_room_events_from(room_id, from_seq)
                .map_err(|e| RoomTurnError::Storage(e.to_string())),
            Scope::Private => {
                if let Some(cluster) = &self.cluster {
                    cluster
                        .committed_replies_from(room_id, user, from_seq)
                        .await
                        .map_err(|e| RoomTurnError::Storage(e.to_string()))
                } else {
                    self.durable
                        .committed_private_replies_from(room_id, user, from_seq)
                        .map_err(|e| RoomTurnError::Storage(e.to_string()))
                }
            }
        }
    }

    pub(crate) async fn add_member(
        &self,
        room_id: &str,
        actor: &str,
        member: &str,
    ) -> Result<GroupFact, RoomTurnError> {
        self.dispatch_room_command(
            &Arc::from(room_id),
            GroupCommand::AddMember {
                actor: actor.to_owned(),
                member: member.to_owned(),
            },
            None,
        )
        .await
        .map(|(fact, _)| fact)
    }

    pub(crate) async fn revoke_member(
        &self,
        room_id: &str,
        actor: &str,
        member: &str,
    ) -> Result<GroupFact, RoomTurnError> {
        self.dispatch_room_command(
            &Arc::from(room_id),
            GroupCommand::RevokeMember {
                actor: actor.to_owned(),
                member: member.to_owned(),
            },
            None,
        )
        .await
        .map(|(fact, _)| fact)
    }

    pub(crate) async fn send_room_message(
        &self,
        room_id: &Arc<str>,
        sender: &Arc<str>,
        command_id: Option<String>,
        text: String,
    ) -> Result<(GroupFact, Option<CommandReceipt>), RoomTurnError> {
        self.dispatch_room_command(
            room_id,
            GroupCommand::SendMessage {
                sender: sender.to_string(),
                text,
            },
            command_id,
        )
        .await
    }

    /// Authorize room membership before admitting & executing on the isolated `(room_id, user_id)` dialog.
    pub(crate) async fn send_private_message(
        &self,
        room_id: &Arc<str>,
        user: &Arc<str>,
        command_id: Option<String>,
        text: String,
    ) -> Result<Option<CommandReceipt>, RoomTurnError> {
        if !self.check_member(room_id, user).await? {
            return Err(RoomTurnError::Refusal(GroupRefusal::NotMember));
        }

        // Multi-gateway replicated cluster path for private dialogs.
        if let Some(cluster) = &self.cluster {
            return self
                .send_private_cluster(cluster, room_id, user, command_id, text)
                .await;
        }

        // Single-node durable turn path (in-memory or SQLite WAL).
        let explicit_id = command_id.is_some();
        let effective_id = command_id
            .clone()
            .unwrap_or_else(|| self.durable.next_auto_command_id("priv"));

        match self
            .durable
            .admit_private_command(room_id, user, &effective_id, &text)
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?
        {
            DurableCommandAdmission::Conflict => Ok(Some(CommandReceipt {
                status: WireReceiptStatus::Conflict,
                seq: None,
                reply: None,
                detail: Some("mutated payload for existing command_id".into()),
            })),
            DurableCommandAdmission::Pending { seq } => Ok(Some(CommandReceipt {
                status: WireReceiptStatus::Accepted,
                seq: Some(seq),
                reply: None,
                detail: Some("joined pending turn".into()),
            })),
            DurableCommandAdmission::Committed { seq, reply } => Ok(Some(CommandReceipt {
                status: WireReceiptStatus::Committed,
                seq: Some(seq),
                reply,
                detail: None,
            })),
            DurableCommandAdmission::Fresh { seq } => {
                let (reply_tx, reply_rx) = oneshot::channel();
                let ticket = self
                    .private_dialogs
                    .inner
                    .dispatch_raw(PrivateInput {
                        room_id: Arc::clone(room_id),
                        user: Arc::clone(user),
                        seq,
                        command_id,
                        text,
                        reply_tx: Mutex::new(Some(reply_tx)),
                    })
                    .map_err(RoomTurnError::Overloaded)?;
                ticket.await.map_err(|_| RoomTurnError::Stopped)?;
                let reply = reply_rx
                    .await
                    .map_err(|_| RoomTurnError::Stopped)?
                    .map_err(RoomTurnError::Storage)?;
                if explicit_id {
                    Ok(Some(CommandReceipt {
                        status: WireReceiptStatus::Committed,
                        seq: Some(seq),
                        reply: Some(reply),
                        detail: None,
                    }))
                } else {
                    Ok(None)
                }
            }
        }
    }

    async fn send_private_cluster(
        &self,
        cluster: &ClusterPrivateBackend,
        room_id: &Arc<str>,
        user: &Arc<str>,
        command_id: Option<String>,
        text: String,
    ) -> Result<Option<CommandReceipt>, RoomTurnError> {
        let effective_id = command_id
            .clone()
            .unwrap_or_else(|| self.durable.next_auto_command_id("cpriv"));
        let seq = match cluster
            .admit(room_id, user, &effective_id, &text)
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?
        {
            Ok(seq) => seq,
            Err(Rejection::ConflictingUpdate) => {
                return Ok(Some(CommandReceipt {
                    status: WireReceiptStatus::Conflict,
                    seq: None,
                    reply: None,
                    detail: Some(
                        "conflicting payload for existing command_id in entity receipt scope"
                            .into(),
                    ),
                }));
            }
            Err(other) => {
                return Ok(Some(CommandReceipt {
                    status: WireReceiptStatus::Rejected,
                    seq: None,
                    reply: None,
                    detail: Some(format!("{other:?}")),
                }));
            }
        };
        let executed = cluster
            .execute_pending_turns(room_id, user)
            .await
            .map_err(|e| RoomTurnError::Storage(e.to_string()))?;
        let mut matched_reply = None;
        for (turn_seq, user_text, bot_reply, prompt) in executed {
            if turn_seq == seq {
                matched_reply = Some(bot_reply.clone());
            }
            let frames = [
                ServerFrame::private(
                    room_id,
                    PrivateRole::User,
                    user_text,
                    prompt.clone(),
                    turn_seq,
                    command_id.clone(),
                    false,
                ),
                ServerFrame::private(
                    room_id,
                    PrivateRole::Bot,
                    bot_reply,
                    prompt,
                    turn_seq,
                    command_id.clone(),
                    false,
                ),
            ];
            self.hub.send_private(room_id, user, &frames);
        }
        if matched_reply.is_none()
            && let Ok(committed) = cluster.committed_replies_from(room_id, user, seq).await
            && let Some(found) = committed.into_iter().find(|c| c.seq == seq)
        {
            matched_reply = found.payloads.into_iter().next();
        }
        let status = if matched_reply.is_some() {
            WireReceiptStatus::Committed
        } else {
            WireReceiptStatus::Accepted
        };
        Ok(command_id.map(|_| CommandReceipt {
            status,
            seq: Some(seq),
            reply: matched_reply,
            detail: None,
        }))
    }

    async fn dispatch_room_command(
        &self,
        room_id: &Arc<str>,
        command: GroupCommand,
        command_id: Option<String>,
    ) -> Result<(GroupFact, Option<CommandReceipt>), RoomTurnError> {
        if !self.directory.exists(room_id) {
            return Err(RoomTurnError::NotFound);
        }
        let (tx, rx) = oneshot::channel();
        let ticket = self
            .rooms
            .inner
            .dispatch_raw(RoomInput {
                room_id: Arc::clone(room_id),
                action: RoomAction::Command {
                    command,
                    command_id,
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)?
    }

    /// Combined health report across both room and private-dialog actor registries.
    pub(crate) async fn health(&self, probe_timeout: Duration) -> HealthReport {
        let rooms = self.rooms.inner.health_box(probe_timeout).await;
        let private = self.private_dialogs.inner.health_box(probe_timeout).await;
        let status = if rooms.status == HealthStatus::Unavailable
            || private.status == HealthStatus::Unavailable
        {
            HealthStatus::Unavailable
        } else if self.is_draining()
            || rooms.status == HealthStatus::Draining
            || private.status == HealthStatus::Draining
        {
            HealthStatus::Draining
        } else if rooms.status == HealthStatus::Overloaded
            || private.status == HealthStatus::Overloaded
        {
            HealthStatus::Overloaded
        } else {
            HealthStatus::Healthy
        };
        HealthReport {
            status,
            sessions: rooms.sessions + private.sessions,
            in_flight: rooms.in_flight + private.in_flight,
            limit: rooms.limit + private.limit,
        }
    }

    /// Gracefully close WebSocket connections, stop the bot worker, and drain both registries.
    pub(crate) async fn shutdown(&self) -> bool {
        self.draining.store(true, Ordering::Release);
        self.shutdown_tx.send_replace(true);
        self.hub.close_all(CloseReason::Shutdown);

        let grace = self.config.shutdown_grace;
        let sockets_drained = self.hub.wait_drained(grace).await;
        let rooms_drained = self.rooms.inner.shutdown_box(grace).await;
        let private_drained = self.private_dialogs.inner.shutdown_box(grace).await;

        let worker = self
            .bot_worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = worker {
            let _ = timeout(grace, handle).await;
        }
        sockets_drained && rooms_drained && private_drained
    }
}

async fn await_room_ticket(ticket: Ticket<RoomTurnError>) -> Result<(), RoomTurnError> {
    match ticket.await {
        Ok(_) => Ok(()),
        Err(TurnError::Initialize(err) | TurnError::Handler(err)) => Err(err),
        Err(TurnError::InitTimeout | TurnError::Timeout | TurnError::ActorStopped) => {
            Err(RoomTurnError::Stopped)
        }
    }
}

async fn run_bot_participant(
    rooms: Arc<dyn RoomRuntime>,
    mut rx: mpsc::Receiver<(Arc<str>, RoomEvent)>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        let item = tokio::select! {
            biased;
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    return;
                }
                continue;
            }
            next = rx.recv() => next,
        };
        let Some((room_id, event)) = item else {
            return;
        };
        let BotReaction::Command(command) = react_as_bot(DEFAULT_BOT_ID, &event) else {
            continue;
        };
        let mut attempts = 0_u8;
        loop {
            if *shutdown.borrow() {
                return;
            }
            let input = RoomInput {
                room_id: Arc::clone(&room_id),
                action: RoomAction::Command {
                    command: command.clone(),
                    command_id: None,
                    reply: Mutex::new(None),
                },
            };
            match rooms.dispatch_raw(input) {
                Ok(ticket) => {
                    drop(ticket);
                    break;
                }
                Err(RejectReason::Full | RejectReason::Capacity) if attempts < 10 => {
                    attempts += 1;
                    sleep(Duration::from_millis(10)).await;
                }
                Err(RejectReason::Closed) => return,
                Err(_) => break,
            }
        }
    }
}
