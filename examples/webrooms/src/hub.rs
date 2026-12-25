//! Two-registry room orchestration: room actors (`room_id`), isolated private
//! bot actors (`(room_id, user_id)`), bounded fan-out hub, and bot participant.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;
use std::future::ready;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::domain::{Address, Aggregate};
use relega_core::scene::Transition;
use relega_room::group::{
    BotReaction, DEFAULT_BOT_ID, DEFAULT_HISTORY_LIMIT, EventKind, GroupCommand, GroupFact,
    GroupRefusal, GroupRoom, PrivateDialog, RoomEvent, react_as_bot,
};
use relega_tokio::{
    Actors, Fresh, HealthReport, HealthStatus, Initialize, Loader, Registry, RejectReason, Ticket,
    TurnError,
};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tracing::warn;

use crate::auth::AuthStore;
use crate::protocol::{
    CLOSE_GOING_AWAY, CLOSE_REVOKED, CLOSE_SLOW_CONSUMER, PrivateRole, RoomSummary, ServerFrame,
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

    fn exists(&self, room_id: &str) -> bool {
        self.seeds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(room_id)
    }

    fn load(&self, room_id: &str) -> Option<GroupRoom> {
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
}

impl fmt::Display for RoomTurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("room not found"),
            Self::Refusal(refusal) => write!(f, "room refused command: {refusal:?}"),
            Self::Overloaded(reason) => write!(f, "room overloaded: {reason}"),
            Self::Stopped => f.write_str("room actor stopped"),
        }
    }
}

impl Error for RoomTurnError {}

struct RoomDeps {
    hub: Arc<SubscriberHub>,
    bot_tx: mpsc::Sender<(Arc<str>, RoomEvent)>,
}

struct RoomInput {
    room_id: Arc<str>,
    action: RoomAction,
}

enum RoomAction {
    CheckMember {
        user: Arc<str>,
        reply: Mutex<Option<oneshot::Sender<bool>>>,
    },
    Summary {
        reply: Mutex<Option<oneshot::Sender<RoomSummary>>>,
    },
    Subscribe {
        subscriber: Mutex<Option<Subscriber>>,
        private_prompt: String,
        reply: Mutex<Option<oneshot::Sender<Result<(), RoomTurnError>>>>,
    },
    Command {
        command: GroupCommand,
        reply: Mutex<Option<oneshot::Sender<Result<GroupFact, RoomTurnError>>>>,
    },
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
            RoomAction::Subscribe {
                subscriber,
                private_prompt,
                reply,
            } => {
                let Some(sub) = take_slot(subscriber) else {
                    return Change::Handled;
                };
                if !ctx.session.is_member(&sub.user) {
                    if let Some(tx) = take_slot(reply) {
                        let _ = tx.send(Err(RoomTurnError::Refusal(GroupRefusal::NotMember)));
                    }
                    return Change::Handled;
                }
                let joined = ServerFrame::joined(
                    &ctx.update.room_id,
                    &sub.user,
                    ctx.session,
                    private_prompt.clone(),
                );
                if sub.tx.try_send(joined).is_err() {
                    if let Some(tx) = take_slot(reply) {
                        let _ = tx.send(Err(RoomTurnError::Overloaded(RejectReason::Full)));
                    }
                    return Change::Handled;
                }
                ctx.deps.hub.insert(&ctx.update.room_id, sub);
                if let Some(tx) = take_slot(reply) {
                    let _ = tx.send(Ok(()));
                }
                Change::Handled
            }
            RoomAction::Command { command, reply } => match ctx.session.decide(command) {
                Ok(fact) => {
                    let next = ctx.session.evolve(&fact);
                    if let EventKind::MemberRevoked { user } = &fact.event.kind {
                        ctx.deps.hub.revoke_user(&ctx.update.room_id, user);
                    }
                    let frame = ServerFrame::room_event(&ctx.update.room_id, &fact.event);
                    ctx.deps.hub.broadcast_room(&ctx.update.room_id, &frame);
                    if ctx
                        .deps
                        .bot_tx
                        .try_send((Arc::clone(&ctx.update.room_id), fact.event.clone()))
                        .is_err()
                    {
                        warn!("bot participant event queue full or closed");
                    }
                    if let Some(tx) = take_slot(reply) {
                        let _ = tx.send(Ok(fact));
                    }
                    Change::Set(next)
                }
                Err(refusal) => {
                    if let Some(tx) = take_slot(reply) {
                        let _ = tx.send(Err(RoomTurnError::Refusal(refusal)));
                    }
                    Change::Handled
                }
            },
        }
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
}

struct PrivateInput {
    room_id: Arc<str>,
    user: Arc<str>,
    text: String,
}

#[derive(Clone, Debug)]
struct PrivateTurnError;

impl fmt::Display for PrivateTurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("private dialog turn failed")
    }
}

impl Error for PrivateTurnError {}

struct PrivatePlugin;

impl Plugin<PrivateDialog, PrivateTurnError, PrivateDeps, PrivateInput> for PrivatePlugin {
    fn handle(
        &self,
        ctx: Context<'_, PrivateDialog, PrivateDeps, PrivateInput>,
    ) -> impl Future<Output = Result<Change<PrivateDialog>, PrivateTurnError>> + Send {
        let trimmed = ctx.update.text.trim();
        let (change, reply_text, next_prompt) = match ctx.session.step(trimmed) {
            Transition::Go(next, reply) => {
                let prompt = next.prompt();
                (Change::Set(next), reply, prompt)
            }
            Transition::Stay(reply) => (Change::Handled, reply, ctx.session.prompt()),
            Transition::Pass => (
                Change::Handled,
                String::from("Send /name to get started or /help for commands."),
                ctx.session.prompt(),
            ),
        };
        let frames = [
            ServerFrame::private(
                &ctx.update.room_id,
                PrivateRole::User,
                trimmed.to_owned(),
                next_prompt.clone(),
            ),
            ServerFrame::private(
                &ctx.update.room_id,
                PrivateRole::Bot,
                reply_text,
                next_prompt,
            ),
        ];
        ctx.deps
            .hub
            .send_private(&ctx.update.room_id, &ctx.update.user, &frames);
        ready(Ok(change))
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

struct RoomLoader(Arc<RoomDirectory>);

impl Initialize<RoomKey, GroupRoom, RoomTurnError> for RoomLoader {
    fn initialize(
        &self,
        key: RoomKey,
    ) -> impl Future<Output = Result<GroupRoom, RoomTurnError>> + Send {
        ready(self.0.load(&key.id).ok_or(RoomTurnError::NotFound))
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
    Registry<P, Fresh<fn() -> PrivateDialog>, PrivateRoute, PrivateInput>,
    PrivateKey,
    PrivateDialog,
    PrivateTurnError,
    PrivateDeps,
    PrivateInput,
>;

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type RoomLoadFn = Box<dyn Fn(RoomKey) -> BoxFuture<Result<GroupRoom, RoomTurnError>> + Send + Sync>;

/// Application service coordinating authentication, room actors, private bot
/// actors, bounded subscriptions, and the bot participant worker.
pub(crate) struct RoomService {
    config: Config,
    auth: Arc<AuthStore>,
    directory: Arc<RoomDirectory>,
    hub: Arc<SubscriberHub>,
    rooms: RoomDispatch,
    private_dialogs: PrivateDispatch,
    shutdown_tx: watch::Sender<bool>,
    draining: AtomicBool,
    bot_worker: Mutex<Option<JoinHandle<()>>>,
}

// Erase the opaque `impl Program` return type of `Bot::plugin` behind a thin
// internal enum-free wrapper using `Box<dyn ...>`? Wait — we can store concrete
// `Actors` via trait methods without touching any public API!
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
    fn session_prompt_box(&self, key: PrivateKey) -> BoxedFuture<'_, String>;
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

    fn session_prompt_box(&self, key: PrivateKey) -> BoxedFuture<'_, String> {
        Box::pin(async move {
            match self.session(&key).await {
                Ok(Some(dialog)) => dialog.prompt(),
                _ => PrivateDialog::default().prompt(),
            }
        })
    }

    fn health_box(&self, probe: Duration) -> BoxedFuture<'_, HealthReport> {
        Box::pin(self.health(probe))
    }

    fn shutdown_box(&self, grace: Duration) -> BoxedFuture<'_, bool> {
        Box::pin(self.shutdown(grace))
    }
}

impl RoomService {
    /// Start both actor registries, the bot participant task, and seed demo users & room.
    pub(crate) async fn start(config: Config) -> Result<Arc<Self>, Box<dyn Error + Send + Sync>> {
        let auth = Arc::new(AuthStore::with_users(&["alice", "bob", "charlie"]));
        let directory = Arc::new(RoomDirectory::default());
        let hub = Arc::new(SubscriberHub::default());
        let (bot_tx, bot_rx) = mpsc::channel(BOT_QUEUE_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let room_program = Bot::new(RoomDeps {
            hub: Arc::clone(&hub),
            bot_tx,
        })
        .plugin(RoomPlugin);

        let loader_dir = Arc::clone(&directory);
        let load_room: RoomLoadFn = Box::new(move |key: RoomKey| {
            let loader = RoomLoader(Arc::clone(&loader_dir));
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
        })
        .plugin(PrivatePlugin);
        let private_actors = Registry::keyed(
            private_program,
            PrivateDialog::default as fn() -> PrivateDialog,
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
            hub,
            rooms,
            private_dialogs,
            shutdown_tx,
            draining: AtomicBool::new(false),
            bot_worker: Mutex::new(Some(bot_worker)),
        });

        // Pre-seed the default demo room ("lobby") owned by alice with bob already invited.
        let _ = service.create_room("lobby", "alice").await?;
        let _ = service.add_member("lobby", "alice", "bob").await?;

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

    pub(crate) fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub(crate) fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub(crate) fn room_exists(&self, room_id: &str) -> bool {
        self.directory.exists(room_id)
    }

    /// Create a room owned by `owner` and initialize its room actor.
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
    ) -> Result<(), RoomTurnError> {
        if !self.directory.exists(room_id) {
            return Err(RoomTurnError::NotFound);
        }
        let private_key = Address {
            namespace: PRIVATE_NS,
            id: (Arc::clone(room_id), Arc::clone(&subscriber.user)),
        };
        let private_prompt = self
            .private_dialogs
            .inner
            .session_prompt_box(private_key)
            .await;
        let (tx, rx) = oneshot::channel();
        let ticket = self
            .rooms
            .inner
            .dispatch_raw(RoomInput {
                room_id: Arc::clone(room_id),
                action: RoomAction::Subscribe {
                    subscriber: Mutex::new(Some(subscriber)),
                    private_prompt,
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)?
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
        )
        .await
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
        )
        .await
    }

    pub(crate) async fn send_room_message(
        &self,
        room_id: &Arc<str>,
        sender: &Arc<str>,
        text: String,
    ) -> Result<GroupFact, RoomTurnError> {
        self.dispatch_room_command(
            room_id,
            GroupCommand::SendMessage {
                sender: sender.to_string(),
                text,
            },
        )
        .await
    }

    /// Authorize room membership before dispatching to the isolated `(room_id, user_id)` bot dialog.
    pub(crate) async fn send_private_message(
        &self,
        room_id: &Arc<str>,
        user: &Arc<str>,
        text: String,
    ) -> Result<(), RoomTurnError> {
        if !self.check_member(room_id, user).await? {
            return Err(RoomTurnError::Refusal(GroupRefusal::NotMember));
        }
        let ticket = self
            .private_dialogs
            .inner
            .dispatch_raw(PrivateInput {
                room_id: Arc::clone(room_id),
                user: Arc::clone(user),
                text,
            })
            .map_err(RoomTurnError::Overloaded)?;
        ticket.await.map(|_| ()).map_err(|_| RoomTurnError::Stopped)
    }

    async fn dispatch_room_command(
        &self,
        room_id: &Arc<str>,
        command: GroupCommand,
    ) -> Result<GroupFact, RoomTurnError> {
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
                    reply: Mutex::new(Some(tx)),
                },
            })
            .map_err(RoomTurnError::Overloaded)?;
        await_room_ticket(ticket).await?;
        rx.await.map_err(|_| RoomTurnError::Stopped)?
    }

    /// Combined R3 health report across both actor registries.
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
