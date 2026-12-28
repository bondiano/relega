//! Local ownership, bounded admission, supervision, health probing, and actor lifetimes.

use std::{
    any::Any,
    collections::{HashMap, VecDeque},
    error, fmt,
    future::{pending, ready},
    hash::Hash,
    marker::PhantomData,
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError, Weak},
    task::{Context, Poll},
    time::Duration,
};

#[cfg(feature = "telegram")]
use relega_client::model::{BotFullInfo, Update};
#[cfg(feature = "telegram")]
use relega_client::update_info::UpdateKind;
#[cfg(feature = "telegram")]
use relega_core::album::{
    AlbumBuffer, AlbumConfig, AlbumKey, AlbumSender, AlbumShutdown, AlbumTimer, IncomingAlbum,
};
use relega_core::bot::{Change, DefaultEvent, Outcome, Program};
use relega_core::metadata::PluginMeta;
use relega_core::scope::TurnScope;
#[cfg(feature = "telegram")]
use relega_core::update::Initiator;
use relega_core::wait::{
    ActiveWait, WaitAttemptId, WaitSettlement, WaitSlot, WaitStepKind, run_turn_with_wait_in_scope,
};
#[cfg(feature = "telegram")]
use serde_json::{from_value, json};
#[cfg(feature = "telegram")]
use std::sync::RwLock;
use thiserror::Error;
use tokio::{
    runtime::Handle,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, sleep, sleep_until, timeout},
};
use tracing::{Instrument as _, error, info_span, warn};

#[cfg(feature = "telegram")]
use crate::draft::{DraftRegistry, DraftStopDispatch};
use crate::telemetry::{
    ActorExitReason, HealthReport, HealthStatus, RuntimeEvent, ShutdownPhase, SinkId, Telemetry,
    TelemetrySink, TurnOutcomeKind,
};
#[cfg(feature = "telegram")]
use crate::{SessionKey, by_chat_and_sender};

/// Default sliding-window restart budget applied to each actor key.
pub const DEFAULT_MAX_RESTARTS: usize = 3;
/// Default sliding window duration for restart budgeting and quarantine.
pub const DEFAULT_RESTART_WINDOW: Duration = Duration::from_secs(60);

const COOPERATIVE_ABORT_GRACE: Duration = Duration::from_millis(50);
const CONTROL_QUEUE_CAPACITY: usize = 64;

/// Startup failed before any tasks were launched.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    /// A channel or task limit is outside the supported range.
    #[error("{0} must be positive and within Tokio's semaphore limit")]
    Capacity(&'static str),
    /// A configured deadline cannot be zero.
    #[error("{0} must be positive")]
    Timeout(&'static str),
    /// The caller must provide a runtime with time enabled.
    #[error("start the registry inside a Tokio runtime with time enabled")]
    MissingRuntime,
    #[cfg(feature = "telegram")]
    /// A single registry has one intake cursor.
    #[error("this registry already has a polling loop")]
    AlreadyPolling,
    #[cfg(feature = "telegram")]
    /// Polling and webhook intake cannot both run on one registry.
    #[error("this registry already has a webhook handler")]
    AlreadyWebhook,
    #[cfg(feature = "telegram")]
    /// Webhook configuration failed validation before touching Telegram.
    #[error("invalid webhook configuration: {0}")]
    InvalidWebhook(&'static str),
    #[cfg(feature = "telegram")]
    /// Enabling webhook reply requires an explicit in-memory acknowledgment boundary.
    #[error("webhook reply cannot be enabled in logged/durable mode")]
    WebhookReplyRequiresInMemory,
    /// Intake cannot be restarted after draining.
    #[error("the actor registry has been shut down")]
    Closed,
    #[cfg(feature = "telegram")]
    /// Telegram limits the number of updates per request.
    #[error("getUpdates limit must be in 1..=100")]
    BatchSize,
    #[cfg(feature = "telegram")]
    /// A negative offset would silently discard older updates.
    #[error("initial offset must be nonnegative")]
    Offset,
}

/// Why an event was returned to its caller before being accepted.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum RejectReason {
    /// The selector could not assign a session to this update.
    #[error("no session key for this update")]
    NoKey,
    /// This session's waiting queue is full.
    #[error("session mailbox full")]
    Full,
    /// The total number of unfinished updates reached the configured limit.
    #[error("too many updates in flight")]
    Capacity,
    /// Opening a new session would exceed the actor budget.
    #[error("too many active sessions")]
    ActorLimit,
    /// This key exceeded its restart budget and is temporarily quarantined.
    #[error("session restart budget exceeded")]
    RestartLimit,
    /// Intake has stopped.
    #[error("registry closed")]
    Closed,
}

/// Sliding-window restart budget for an individual session key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestartBudget {
    /// Maximum crash recoveries allowed within [`Self::window`] before quarantining the key.
    pub max_restarts: usize,
    /// Sliding window over which crashes are counted and quarantine lasts.
    pub window: Duration,
}

impl Default for RestartBudget {
    fn default() -> Self {
        Self {
            max_restarts: DEFAULT_MAX_RESTARTS,
            window: DEFAULT_RESTART_WINDOW,
        }
    }
}

/// Why an admitted event could not finish before graceful shutdown ended.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnfinishedReason {
    /// The event was executing when the shutdown drain deadline expired.
    InFlightTimeout,
    /// The event was still queued in a session mailbox when shutdown aborted draining.
    QueuedAtShutdown,
}

/// An admitted event handed off when graceful shutdown exceeds its drain deadline.
pub struct Unfinished<M> {
    /// The original admitted event.
    pub event: Arc<M>,
    /// Whether the event was running or still queued when the deadline expired.
    pub reason: UnfinishedReason,
}

impl<M> fmt::Debug for Unfinished<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Unfinished")
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

/// A rejected event can be resubmitted without cloning its contents.
pub struct Rejected<M = DefaultEvent> {
    /// The original event, still owned by the caller.
    pub update: Box<M>,
    /// Reason admission failed.
    pub reason: RejectReason,
}

// Keep the Telegram diagnostic without requiring application events to
// implement Debug (which could also expose message bodies in logs).
#[cfg(feature = "telegram")]
fn update_id(event: &dyn Any) -> Option<i64> {
    event
        .downcast_ref::<Update>()
        .map(|update| update.update_id)
}

#[cfg(not(feature = "telegram"))]
fn update_id(_: &dyn Any) -> Option<i64> {
    None
}

impl<M: 'static> fmt::Display for Rejected<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(id) = update_id(self.update.as_ref()) {
            write!(f, "update {id}: ")?;
        }
        self.reason.fmt(f)
    }
}

impl<M: 'static> error::Error for Rejected<M> {}

impl<M: 'static> fmt::Debug for Rejected<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Failure of an accepted turn. A failed handler leaves the committed session intact.
#[derive(Debug, Error)]
pub enum TurnError<E> {
    /// The session loader returned an error.
    #[error("session initialization failed: {0}")]
    Initialize(E),
    /// Initialization did not finish in time.
    #[error("session initialization timed out")]
    InitTimeout,
    /// A plugin returned an error.
    #[error("handler failed: {0}")]
    Handler(E),
    /// The handler future was dropped before it returned.
    #[error("handler timed out")]
    Timeout,
    /// The owner panicked, was aborted or failed to start.
    #[error("actor stopped before completing the update")]
    ActorStopped,
}

/// Decision returned by a pre-actor early filter.
///
/// Early filters run before spawning an actor or loading a session. Returning
/// [`Self::Stop`] aborts all subsequent early filters and skips actor dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EarlyAction {
    /// Proceed to the next early filter and, if all continue, admit into the actor.
    Continue,
    /// Stop processing this update immediately without spawning an actor or loading a session.
    Stop,
}

type ResultOf<E> = Result<Outcome, TurnError<E>>;
type PreparedTurn<S, E, M> = (Command<S, E, M>, Ticket<E>);
type EarlyFilterFn<P, M> = Arc<dyn Fn(&M, &P, &mut TurnScope) -> EarlyAction + Send + Sync>;
type ShutdownFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
type ShutdownHookFn = Box<dyn FnOnce() -> ShutdownFuture + Send>;
type ShutdownHook = Mutex<Option<ShutdownHookFn>>;
type UnfinishedHook<M> = Arc<dyn Fn(Unfinished<M>) + Send + Sync>;

/// Completion of one admitted turn. Dropping this handle only stops observing it.
#[must_use = "await the ticket to observe the turn, or explicitly drop it for fire-and-forget"]
pub struct Ticket<E>(oneshot::Receiver<ResultOf<E>>);

impl<E> Ticket<E> {
    fn ready(result: ResultOf<E>) -> Self {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(result);
        Self(rx)
    }
}

impl<E> fmt::Debug for Ticket<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket").finish_non_exhaustive()
    }
}

impl<E> Future for Ticket<E> {
    type Output = ResultOf<E>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0)
            .poll(cx)
            .map(|result| result.unwrap_or(Err(TurnError::ActorStopped)))
    }
}

/// A session factory runs once per actor lifetime, outside the registry lock.
pub trait Initialize<K, S, E>: Send + Sync {
    /// Load the initial session for a key.
    fn initialize(&self, key: K) -> impl Future<Output = Result<S, E>> + Send;
}

#[doc(hidden)]
pub struct Fresh<I>(I);

impl<I: Fn() -> S + Send + Sync, K: Send, S: Send, E: Send> Initialize<K, S, E> for Fresh<I> {
    fn initialize(&self, _: K) -> impl Future<Output = Result<S, E>> + Send {
        ready(Ok((self.0)()))
    }
}

#[doc(hidden)]
pub struct Loader<I>(I);

impl<K, S, E, I, F> Initialize<K, S, E> for Loader<I>
where
    I: Fn(K) -> F + Send + Sync,
    F: Future<Output = Result<S, E>> + Send,
{
    fn initialize(&self, key: K) -> impl Future<Output = Result<S, E>> + Send {
        (self.0)(key)
    }
}

#[derive(Clone, Copy)]
struct Limits {
    mailbox: usize,
    in_flight: usize,
    actors: usize,
    init: Duration,
    idle: Option<Duration>,
    turn: Option<Duration>,
    restart: RestartBudget,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            mailbox: 32,
            in_flight: 100,
            actors: 10_000,
            init: Duration::from_secs(10),
            idle: Some(Duration::from_mins(30)),
            turn: None,
            restart: RestartBudget::default(),
        }
    }
}

#[cfg(feature = "telegram")]
type DefaultKey = fn(&Update) -> Option<SessionKey>;
#[cfg(not(feature = "telegram"))]
type DefaultKey = ();

/// Configure a registry before opening it for input. No task is created until
/// the first event for a key is accepted.
#[must_use]
pub struct Registry<P, I, R = DefaultKey, M = DefaultEvent> {
    program: P,
    init: I,
    route: R,
    limits: Limits,
    early_filters: Vec<EarlyFilterFn<P, M>>,
    extra_meta: PluginMeta,
    #[cfg(feature = "telegram")]
    media_groups: Option<AlbumConfig>,
    on_shutdown: ShutdownHook,
    on_unfinished: Option<UnfinishedHook<M>>,
    event: PhantomData<fn(&M)>,
}

#[cfg(feature = "telegram")]
impl<P, I> Registry<P, Fresh<I>> {
    /// Start a Telegram session for each chat and sender using a nonblocking factory.
    pub fn new(program: P, create: I) -> Self {
        Self::keyed(program, create, by_chat_and_sender)
    }
}

#[cfg(feature = "telegram")]
impl<P, I> Registry<P, Loader<I>> {
    /// Load a Telegram session asynchronously by key.
    pub fn with_loader(program: P, load: I) -> Self {
        Self::keyed_with_loader(program, load, by_chat_and_sender)
    }
}

impl<P, I, R, M> Registry<P, Fresh<I>, R, M> {
    /// Route application events to sessions initialized by a nonblocking factory.
    /// Returning `None` from the selector rejects the event without starting an actor.
    pub fn keyed<K>(program: P, create: I, route: R) -> Self
    where
        R: Fn(&M) -> Option<K>,
    {
        Self::build(program, Fresh(create), route)
    }
}

impl<P, I, R, M> Registry<P, Loader<I>, R, M> {
    /// Route application events to sessions loaded by `|key| async move { ... }`.
    /// The loader returns `Result<Session, Error>` once per actor lifetime.
    pub fn keyed_with_loader<K>(program: P, load: I, route: R) -> Self
    where
        R: Fn(&M) -> Option<K>,
    {
        Self::build(program, Loader(load), route)
    }
}

impl<P, I, R, M> Registry<P, I, R, M> {
    fn build(program: P, init: I, route: R) -> Self {
        Self {
            program,
            init,
            route,
            limits: Limits::default(),
            early_filters: Vec::new(),
            extra_meta: PluginMeta::empty(),
            #[cfg(feature = "telegram")]
            media_groups: None,
            on_shutdown: Mutex::new(None),
            on_unfinished: None,
            event: PhantomData,
        }
    }

    /// Select a user, chat, topic or application-defined session key.
    pub fn session_key<F, K>(self, route: F) -> Registry<P, I, F, M>
    where
        F: Fn(&M) -> Option<K>,
    {
        Registry {
            program: self.program,
            init: self.init,
            route,
            limits: self.limits,
            early_filters: self.early_filters,
            extra_meta: self.extra_meta,
            #[cfg(feature = "telegram")]
            media_groups: self.media_groups,
            on_shutdown: self.on_shutdown,
            on_unfinished: self.on_unfinished,
            event: PhantomData,
        }
    }

    /// Register a pre-actor early filter invoked before spawning an actor or loading a session.
    ///
    /// Filters run in registration order and share a fresh [`TurnScope`] that is passed
    /// into the actor turn on [`EarlyAction::Continue`]. Returning [`EarlyAction::Stop`]
    /// aborts all subsequent filters and skips actor dispatch.
    pub fn early_filter<S, E, D, F>(mut self, filter: F) -> Self
    where
        P: Program<S, E, D, M>,
        F: Fn(&M, &D, &mut TurnScope) -> EarlyAction + Send + Sync + 'static,
    {
        self.early_filters
            .push(Arc::new(move |event, program, scope| {
                filter(event, program.dependencies(), scope)
            }));
        self
    }

    /// Enable opt-in inbound Telegram media-group (`album`) assembly.
    ///
    /// Fragments sharing `(chat_id, media_group_id, sender)` are buffered inside the actor
    /// with a sliding debounce window and delivered via [`TurnScope`] to the `album` matcher.
    /// When a short single-item `wait` is active on the actor, photos bypass buffering and arrive
    /// individually.
    #[cfg(feature = "telegram")]
    pub const fn media_groups(mut self, config: AlbumConfig) -> Self {
        self.media_groups = Some(config);
        self
    }

    /// Hook a [`DraftRegistry`] into pre-actor ingress so `stopped_message_generation`
    /// updates immediately cancel active drafts before entering actor mailboxes.
    ///
    /// Also adds [`UpdateKind::StoppedMessageGeneration`] to [`Actors::program_metadata`]
    /// so automatic `allowed_updates` narrowing subscribes to stop events.
    #[cfg(feature = "telegram")]
    pub fn with_draft_registry(self, drafts: DraftRegistry) -> Self
    where
        M: 'static,
    {
        self.with_draft_registry_mode(drafts, DraftStopDispatch::ConsumeMatched)
    }

    /// Hook a [`DraftRegistry`] into pre-actor ingress with an explicit [`DraftStopDispatch`] mode.
    #[cfg(feature = "telegram")]
    pub fn with_draft_registry_mode(
        mut self,
        drafts: DraftRegistry,
        mode: DraftStopDispatch,
    ) -> Self
    where
        M: 'static,
    {
        self.extra_meta = self
            .extra_meta
            .union(PluginMeta::for_kind(UpdateKind::StoppedMessageGeneration));
        self.early_filters.insert(
            0,
            Arc::new(move |event, _program, _scope| {
                let Some(update) = (event as &dyn Any).downcast_ref::<Update>() else {
                    return EarlyAction::Continue;
                };
                if let Some(stopped) = update.stopped_message_generation.as_deref()
                    && drafts.stop(stopped)
                    && mode == DraftStopDispatch::ConsumeMatched
                {
                    return EarlyAction::Stop;
                }
                EarlyAction::Continue
            }),
        );
        self
    }

    /// Maximum pending turns per key, excluding the current turn. Default 32.
    pub const fn mailbox_capacity(mut self, count: usize) -> Self {
        self.limits.mailbox = count;
        self
    }

    /// Maximum number of admitted, unfinished turns overall. Default 100.
    pub const fn max_in_flight(mut self, count: usize) -> Self {
        self.limits.in_flight = count;
        self
    }

    /// Maximum live sessions, including idle actors. Default 10,000.
    pub const fn max_actors(mut self, count: usize) -> Self {
        self.limits.actors = count;
        self
    }

    /// Time allowed for the session factory. Default ten seconds.
    pub const fn init_timeout(mut self, delay: Duration) -> Self {
        self.limits.init = delay;
        self
    }

    /// Evict inactive sessions after this delay. Default 30 minutes, None disables eviction.
    pub const fn idle_timeout(mut self, delay: Option<Duration>) -> Self {
        self.limits.idle = delay;
        self
    }

    /// Limit a handler's execution time. Disabled by default.
    ///
    /// An async timeout cancels the turn future at an `.await` point; it cannot
    /// forcibly interrupt arbitrary synchronous blocking code running inside a
    /// handler.
    pub const fn turn_timeout(mut self, delay: Duration) -> Self {
        self.limits.turn = Some(delay);
        self
    }

    /// Limit per-key crash recoveries within a sliding window.
    ///
    /// Default is 3 recoveries per 60 seconds. Setting `max_restarts` to `0`
    /// quarantines a key on its first turn panic.
    pub const fn restart_budget(mut self, max_restarts: usize, window: Duration) -> Self {
        self.limits.restart = RestartBudget {
            max_restarts,
            window,
        };
        self
    }

    /// Register an async hook executed once during graceful shutdown after
    /// draining active turns and before shutdown completes.
    pub fn on_shutdown<F, Fut>(self, hook: F) -> Self
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let boxed: ShutdownHookFn = Box::new(move || Box::pin(hook()));
        *self
            .on_shutdown
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(boxed);
        self
    }

    /// Register a callback receiving admitted events that could not complete
    /// before the graceful shutdown deadline expired.
    pub fn on_unfinished<F>(mut self, handler: F) -> Self
    where
        F: Fn(Unfinished<M>) + Send + Sync + 'static,
    {
        self.on_unfinished = Some(Arc::new(handler));
        self
    }

    fn take_shutdown_hook(&self) -> Option<ShutdownHookFn> {
        self.on_shutdown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn notify_unfinished(&self, unfinished: Unfinished<M>) {
        if let Some(handler) = &self.on_unfinished
            && catch_unwind(AssertUnwindSafe(|| handler(unfinished))).is_err()
        {
            warn!("on_unfinished shutdown handler panicked");
        }
    }

    /// Bind to the current runtime without starting any background loop.
    pub fn start<K, S, E, D>(self) -> Result<Actors<Self, K, S, E, D, M>, ConfigError>
    where
        P: Program<S, E, D, M> + 'static,
        I: Initialize<K, S, E> + 'static,
        R: Fn(&M) -> Option<K> + Send + Sync + 'static,
        K: Clone + Eq + Hash + Send + 'static,
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        let limits = self.limits;
        for (name, value) in [
            ("mailbox_capacity", limits.mailbox),
            ("max_in_flight", limits.in_flight),
            ("max_actors", limits.actors),
        ] {
            if !(1..=Semaphore::MAX_PERMITS).contains(&value) {
                return Err(ConfigError::Capacity(name));
            }
        }
        for (name, value) in [
            ("init_timeout", Some(limits.init)),
            ("idle_timeout", limits.idle),
            ("turn_timeout", limits.turn),
            ("restart_window", Some(limits.restart.window)),
        ] {
            if value == Some(Duration::ZERO) {
                return Err(ConfigError::Timeout(name));
            }
        }
        let (force_stop, _) = watch::channel(false);
        Ok(Actors {
            runtime: Handle::try_current().map_err(|_| ConfigError::MissingRuntime)?,
            config: Arc::new(self),
            shared: Arc::new(Shared {
                slots: Mutex::new(Slots {
                    entries: HashMap::new(),
                    restarts: HashMap::new(),
                    quarantined: HashMap::new(),
                    workers: JoinSet::new(),
                    closed: false,
                    phase: LifecyclePhase::Running,
                    #[cfg(feature = "telegram")]
                    intake: IntakeMode::None,
                }),
                permits: Arc::new(Semaphore::new(limits.in_flight)),
                max_in_flight: limits.in_flight,
                changed: watch::channel(()).0,
                shutdown: OnceLock::new(),
                force_stop,
                close: Notify::new(),
                telemetry: Arc::new(Telemetry::default()),
                #[cfg(feature = "telegram")]
                bot_info: RwLock::new(None),
            }),
            dependencies: PhantomData,
        })
    }
}

/// Cheaply cloned entry point for manual dispatch, health probing, telemetry, and polling.
/// Its generic arguments are inferred by [`Registry::start`].
pub struct Actors<C, K, S, E, D, M = DefaultEvent> {
    runtime: Handle,
    config: Arc<C>,
    shared: Arc<Shared<K, S, E, M>>,
    dependencies: PhantomData<fn() -> D>,
}

impl<C, K, S, E, D, M> Clone for Actors<C, K, S, E, D, M> {
    fn clone(&self) -> Self {
        Self {
            runtime: self.runtime.clone(),
            config: Arc::clone(&self.config),
            shared: Arc::clone(&self.shared),
            dependencies: PhantomData,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifecyclePhase {
    Running,
    Draining,
    Stopped,
}

struct Shared<K, S, E, M> {
    slots: Mutex<Slots<K, S, E, M>>,
    shutdown: OnceLock<watch::Receiver<Option<bool>>>,
    force_stop: watch::Sender<bool>,
    close: Notify,
    permits: Arc<Semaphore>,
    max_in_flight: usize,
    changed: watch::Sender<()>,
    telemetry: Arc<Telemetry>,
    #[cfg(feature = "telegram")]
    bot_info: RwLock<Option<BotFullInfo>>,
}

#[cfg(feature = "telegram")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IntakeCapacity {
    Ready,
    NoKey,
    Full,
    Quarantined,
    Closed,
}

#[cfg(feature = "telegram")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum IntakeMode {
    #[default]
    None,
    Polling,
    Webhook,
}

#[derive(Clone, Copy, Debug)]
enum QuarantineUntil {
    Until(Instant),
    Forever,
}

impl QuarantineUntil {
    fn from_window(now: Instant, window: Duration) -> Self {
        now.checked_add(window).map_or(Self::Forever, Self::Until)
    }

    fn is_active(self, now: Instant) -> bool {
        match self {
            Self::Until(until) => now < until,
            Self::Forever => true,
        }
    }
}

struct Slots<K, S, E, M> {
    entries: HashMap<K, Entry<S, E, M>>,
    restarts: HashMap<K, VecDeque<Instant>>,
    quarantined: HashMap<K, QuarantineUntil>,
    workers: JoinSet<()>,
    closed: bool,
    phase: LifecyclePhase,
    #[cfg(feature = "telegram")]
    intake: IntakeMode,
}

impl<K, S, E, M> Shared<K, S, E, M> {
    fn lock(&self) -> MutexGuard<'_, Slots<K, S, E, M>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn in_flight(&self) -> usize {
        self.max_in_flight
            .saturating_sub(self.permits.available_permits())
    }
}

struct Entry<S, E, M> {
    sender: mpsc::Sender<Command<S, E, M>>,
    control: mpsc::Sender<ControlCommand>,
    owner: Arc<()>,
}

enum Command<S, E, M> {
    Turn(Arc<M>, TurnScope, oneshot::Sender<ResultOf<E>>, Permit),
    Read(fn(&S) -> S, oneshot::Sender<S>),
}

/// Out-of-band actor control messages that never block on a full turn mailbox.
enum ControlCommand {
    CancelWait(oneshot::Sender<bool>),
    CancelWaitAttempt(WaitAttemptId, oneshot::Sender<bool>),
    ActiveWait(oneshot::Sender<Option<WaitAttemptId>>),
    WaitTimeout(WaitAttemptId),
}

// The permit travels with the event. Queue closure, panic, cancellation and
// successful completion all release it through the same destructor.
struct Permit {
    slot: Option<OwnedSemaphorePermit>,
    changed: watch::Sender<()>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        drop(self.slot.take());
        self.changed.send_replace(());
    }
}

enum CrashDecision {
    Recover {
        restarts_in_window: usize,
    },
    Quarantined {
        restarts_in_window: usize,
        active_actors: usize,
    },
}

struct Lease<K: Eq + Hash + Clone, S, E, M> {
    key: K,
    owner: Arc<()>,
    shared: Weak<Shared<K, S, E, M>>,
    retired: bool,
}

impl<K: Eq + Hash + Clone, S, E, M> Lease<K, S, E, M> {
    // Admission and idle eviction must see the same mailbox under the same lock.
    fn retire_with(&mut self, idle: bool, reason: ActorExitReason) -> bool {
        if self.retired {
            return true;
        }
        let Some(shared) = self.shared.upgrade() else {
            self.retired = true;
            return true;
        };
        let active_actors = {
            let mut slots = shared.lock();
            if let Some(entry) = slots.entries.get(&self.key)
                && Arc::ptr_eq(&entry.owner, &self.owner)
            {
                if idle && entry.sender.capacity() != entry.sender.max_capacity() {
                    return false;
                }
                slots.entries.remove(&self.key);
                while slots.workers.try_join_next().is_some() {}
                shared.changed.send_replace(());
            }
            slots.entries.len()
        };
        self.retired = true;
        shared.telemetry.emit(&RuntimeEvent::ActorExited {
            reason,
            active_actors,
        });
        true
    }

    fn record_crash(&mut self, budget: RestartBudget) -> CrashDecision {
        let now = Instant::now();
        let Some(shared) = self.shared.upgrade() else {
            self.retired = true;
            return CrashDecision::Quarantined {
                restarts_in_window: 1,
                active_actors: 0,
            };
        };
        let mut slots = shared.lock();
        let history = slots.restarts.entry(self.key.clone()).or_default();
        while let Some(&oldest) = history.front() {
            if now.saturating_duration_since(oldest) >= budget.window {
                history.pop_front();
            } else {
                break;
            }
        }
        history.push_back(now);
        let restarts_in_window = history.len();
        if restarts_in_window > budget.max_restarts {
            slots.quarantined.insert(
                self.key.clone(),
                QuarantineUntil::from_window(now, budget.window),
            );
            if let Some(entry) = slots.entries.get(&self.key)
                && Arc::ptr_eq(&entry.owner, &self.owner)
            {
                slots.entries.remove(&self.key);
                shared.changed.send_replace(());
            }
            self.retired = true;
            CrashDecision::Quarantined {
                restarts_in_window,
                active_actors: slots.entries.len(),
            }
        } else {
            CrashDecision::Recover { restarts_in_window }
        }
    }
}

impl<K: Eq + Hash + Clone, S, E, M> Drop for Lease<K, S, E, M> {
    fn drop(&mut self) {
        if !self.retired {
            let reason = self
                .shared
                .upgrade()
                .map_or(ActorExitReason::Shutdown, |shared| {
                    if shared.lock().closed {
                        ActorExitReason::Shutdown
                    } else {
                        ActorExitReason::ChannelClosed
                    }
                });
            self.retire_with(false, reason);
        }
    }
}

impl<P, I, R, K, S, E, D, M> Actors<Registry<P, I, R, M>, K, S, E, D, M>
where
    P: Program<S, E, D, M> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    K: Clone + Eq + Hash + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
{
    /// Number of live owners, including sessions that are still loading.
    pub fn len(&self) -> usize {
        self.shared.lock().entries.len()
    }

    /// Whether there are no live owners.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of background actor tasks still tracked by the registry.
    ///
    /// Reaps any already-completed tasks before returning the live count.
    pub fn worker_tasks(&self) -> usize {
        let mut slots = self.shared.lock();
        while slots.workers.try_join_next().is_some() {}
        slots.workers.len()
    }

    /// Total admitted events, including queued turns and those awaiting initialization.
    pub fn in_flight(&self) -> usize {
        self.shared.in_flight()
    }

    /// Number of free admission slots across all keys.
    pub fn available(&self) -> usize {
        self.shared.permits.available_permits()
    }

    /// Whether intake has ended.
    pub fn is_closed(&self) -> bool {
        self.shared.lock().closed
    }

    /// Register a custom sink for structured [`RuntimeEvent`] observations.
    pub fn add_sink(&self, sink: impl TelemetrySink) -> SinkId {
        self.shared.telemetry.add_sink(sink)
    }

    /// Detach a previously registered telemetry sink. Returns `true` if removed.
    pub fn remove_sink(&self, id: SinkId) -> bool {
        self.shared.telemetry.remove_sink(id)
    }

    fn try_snapshot(&self) -> Option<(usize, LifecyclePhase)> {
        match self.shared.slots.try_lock() {
            Ok(guard) => Some((guard.entries.len(), guard.phase)),
            Err(TryLockError::Poisoned(poisoned)) => {
                let guard = poisoned.into_inner();
                Some((guard.entries.len(), guard.phase))
            }
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Run a time-bounded health probe against the registry.
    ///
    /// Returns [`HealthStatus::Unavailable`] if the registry does not respond
    /// within `probe_timeout` or has already completed shutdown,
    /// [`HealthStatus::Draining`] during shutdown, [`HealthStatus::Overloaded`]
    /// when admission limits are saturated, and [`HealthStatus::Healthy`]
    /// otherwise.
    pub async fn health(&self, probe_timeout: Duration) -> HealthReport {
        let limit = self.config.limits.in_flight;
        let max_actors = self.config.limits.actors;
        let snapshot = if probe_timeout.is_zero() {
            self.try_snapshot()
        } else {
            timeout(probe_timeout, async {
                loop {
                    if let Some(snap) = self.try_snapshot() {
                        return snap;
                    }
                    sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .ok()
        };
        let in_flight = self.in_flight();
        let Some((sessions, phase)) = snapshot else {
            return HealthReport {
                status: HealthStatus::Unavailable,
                sessions: 0,
                in_flight,
                limit,
            };
        };
        let status = match phase {
            LifecyclePhase::Stopped => HealthStatus::Unavailable,
            LifecyclePhase::Draining => HealthStatus::Draining,
            LifecyclePhase::Running if in_flight >= limit || sessions >= max_actors => {
                HealthStatus::Overloaded
            }
            LifecyclePhase::Running => HealthStatus::Healthy,
        };
        HealthReport {
            status,
            sessions,
            in_flight,
            limit,
        }
    }

    /// Static assembly-time metadata collected from the installed [`Program`] and
    /// runtime-level hooks (such as `Registry::with_draft_registry`).
    #[must_use]
    pub fn program_metadata(&self) -> PluginMeta {
        self.config
            .program
            .metadata()
            .union(self.config.extra_meta.clone())
    }

    /// Compute the configured key without creating an actor.
    pub fn key(&self, update: &M) -> Option<K> {
        (self.config.route)(update)
    }

    /// Seed the bot's [`BotFullInfo`] (from `getMe`) so every incoming turn automatically
    /// exposes it in [`TurnScope`] for `@bot_username` command filtering.
    #[cfg(feature = "telegram")]
    pub fn set_bot_info(&self, info: BotFullInfo) {
        *self
            .shared
            .bot_info
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(info);
    }

    /// Return the currently seeded [`BotFullInfo`], if any.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn bot_info(&self) -> Option<BotFullInfo> {
        self.shared
            .bot_info
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn run_early_filters(&self, update: &M) -> Option<TurnScope> {
        let mut scope = TurnScope::new();
        #[cfg(feature = "telegram")]
        if let Some(info) = self.bot_info() {
            scope.insert(info);
        }
        for filter in &self.config.early_filters {
            if filter(update, &self.config.program, &mut scope) == EarlyAction::Stop {
                return None;
            }
        }
        Some(scope)
    }

    /// Admit without waiting for another handler or for any queue to drain.
    pub fn try_dispatch(&self, update: M) -> Result<Ticket<E>, Rejected<M>> {
        if self.is_closed() {
            self.emit_rejection(RejectReason::Closed);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Closed,
            });
        }
        let Some(scope) = self.run_early_filters(&update) else {
            return Ok(Ticket::ready(Ok(Outcome::Unmatched)));
        };
        let Some(key) = self.key(&update) else {
            self.emit_rejection(RejectReason::NoKey);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::NoKey,
            });
        };
        self.admit_with_scope(key, Box::new(update), scope)
    }

    fn emit_rejection(&self, reason: RejectReason) {
        self.shared
            .telemetry
            .emit(&RuntimeEvent::AdmissionRejected {
                reason,
                in_flight: self.in_flight(),
                limit: self.config.limits.in_flight,
            });
    }

    fn prepare_turn(
        &self,
        update: Box<M>,
        scope: TurnScope,
    ) -> Result<PreparedTurn<S, E, M>, Rejected<M>> {
        let Ok(slot) = Arc::clone(&self.shared.permits).try_acquire_owned() else {
            return Err(Rejected {
                update,
                reason: RejectReason::Capacity,
            });
        };
        let permit = Permit {
            slot: Some(slot),
            changed: self.shared.changed.clone(),
        };
        let (reply, result) = oneshot::channel();
        Ok((
            Command::Turn(Arc::from(update), scope, reply, permit),
            Ticket(result),
        ))
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn admit_with_scope(
        &self,
        key: K,
        update: Box<M>,
        scope: TurnScope,
    ) -> Result<Ticket<E>, Rejected<M>> {
        self.admit_inner(key, update, scope)
    }

    #[cfg(not(feature = "telegram"))]
    fn admit_with_scope(
        &self,
        key: K,
        update: Box<M>,
        scope: TurnScope,
    ) -> Result<Ticket<E>, Rejected<M>> {
        self.admit_inner(key, update, scope)
    }

    fn admit_inner(
        &self,
        key: K,
        update: Box<M>,
        scope: TurnScope,
    ) -> Result<Ticket<E>, Rejected<M>> {
        let outcome = self.admit_locked(key, update, scope);
        match outcome {
            Ok((ticket, spawned_active)) => {
                if let Some(active_actors) = spawned_active {
                    self.shared
                        .telemetry
                        .emit(&RuntimeEvent::ActorSpawned { active_actors });
                }
                Ok(ticket)
            }
            Err(rejected) => {
                self.emit_rejection(rejected.reason);
                Err(rejected)
            }
        }
    }

    fn admit_locked(
        &self,
        key: K,
        update: Box<M>,
        scope: TurnScope,
    ) -> Result<(Ticket<E>, Option<usize>), Rejected<M>> {
        let mut slots = self.shared.lock();
        if slots.closed {
            return Err(Rejected {
                update,
                reason: RejectReason::Closed,
            });
        }
        let now = Instant::now();
        if let Some(&quarantine) = slots.quarantined.get(&key) {
            if quarantine.is_active(now) {
                return Err(Rejected {
                    update,
                    reason: RejectReason::RestartLimit,
                });
            }
            slots.quarantined.remove(&key);
            slots.restarts.remove(&key);
        }
        if let Some(entry) = slots.entries.get(&key) {
            match entry.sender.try_reserve() {
                Ok(space) => {
                    let (command, ticket) = self.prepare_turn(update, scope)?;
                    space.send(command);
                    return Ok((ticket, None));
                }
                Err(mpsc::error::TrySendError::Full(())) => {
                    return Err(Rejected {
                        update,
                        reason: RejectReason::Full,
                    });
                }
                Err(mpsc::error::TrySendError::Closed(())) => {}
            }
        }
        slots.entries.remove(&key);
        while slots.workers.try_join_next().is_some() {}
        if slots.entries.len() >= self.config.limits.actors {
            return Err(Rejected {
                update,
                reason: RejectReason::ActorLimit,
            });
        }
        let (first, ticket) = self.prepare_turn(update, scope)?;
        let (sender, receiver) = mpsc::channel(self.config.limits.mailbox);
        let (control_tx, control_rx) = mpsc::channel(CONTROL_QUEUE_CAPACITY);
        let self_control = control_tx.downgrade();
        let owner = Arc::new(());
        let lease = Lease {
            key: key.clone(),
            owner: Arc::clone(&owner),
            shared: Arc::downgrade(&self.shared),
            retired: false,
        };
        slots.entries.insert(
            key,
            Entry {
                sender,
                control: control_tx,
                owner,
            },
        );
        let active_actors = slots.entries.len();
        // The first turn occupies the actor itself. The full queue is available
        // to followers even while the asynchronous loader is suspended.
        let config = Arc::clone(&self.config);
        let runtime = self.runtime.clone();
        let changed = self.shared.changed.clone();
        let force_stop = self.shared.force_stop.subscribe();
        let telemetry = Arc::clone(&self.shared.telemetry);
        let shared = Arc::downgrade(&self.shared);
        slots.workers.spawn_on(
            async move {
                run_actor(
                    ActorTask {
                        config,
                        runtime,
                        lease,
                        queue: receiver,
                        control: control_rx,
                        self_control,
                        changed,
                        force_stop,
                        telemetry,
                        shared,
                    },
                    first,
                )
                .await;
            },
            &self.runtime,
        );
        Ok((ticket, Some(active_actors)))
    }

    /// Read a snapshot in FIFO order. Never starts an absent session.
    pub async fn session(&self, key: &K) -> Result<Option<S>, RejectReason>
    where
        S: Clone,
    {
        let (tx, rx) = oneshot::channel();
        {
            let slots = self.shared.lock();
            if slots.closed {
                return Err(RejectReason::Closed);
            }
            let Some(entry) = slots.entries.get(key) else {
                return Ok(None);
            };
            entry
                .sender
                .try_send(Command::Read(S::clone, tx))
                .map_err(|error| match error {
                    mpsc::error::TrySendError::Full(_) => RejectReason::Full,
                    mpsc::error::TrySendError::Closed(_) => RejectReason::Closed,
                })?;
        }
        rx.await.map(Some).map_err(|_| RejectReason::Closed)
    }

    fn lookup_control(
        &self,
        key: &K,
    ) -> Result<Option<mpsc::Sender<ControlCommand>>, RejectReason> {
        let slots = self.shared.lock();
        if slots.closed {
            return Err(RejectReason::Closed);
        }
        Ok(slots.entries.get(key).map(|entry| entry.control.clone()))
    }

    /// Externally cancel any active short `wait` owned by `key` through the actor's
    /// single-owner control channel without blocking on a full turn queue.
    ///
    /// Returns `Ok(true)` if an active wait was cancelled, or `Ok(false)` if the
    /// key has no live actor or no active wait.
    pub async fn cancel_wait(&self, key: &K) -> Result<bool, RejectReason> {
        let Some(control) = self.lookup_control(key)? else {
            return Ok(false);
        };
        let (tx, rx) = oneshot::channel();
        if control.send(ControlCommand::CancelWait(tx)).await.is_err() {
            return Ok(false);
        }
        Ok(rx.await.unwrap_or(false))
    }

    /// Cancel an active short `wait` owned by `key` only if its attempt ID matches
    /// `attempt_id`.
    pub async fn cancel_wait_attempt(
        &self,
        key: &K,
        attempt_id: WaitAttemptId,
    ) -> Result<bool, RejectReason> {
        let Some(control) = self.lookup_control(key)? else {
            return Ok(false);
        };
        let (tx, rx) = oneshot::channel();
        if control
            .send(ControlCommand::CancelWaitAttempt(attempt_id, tx))
            .await
            .is_err()
        {
            return Ok(false);
        }
        Ok(rx.await.unwrap_or(false))
    }

    /// Inspect the active short `wait` attempt ID for `key` through the actor control channel.
    pub async fn active_wait_attempt(
        &self,
        key: &K,
    ) -> Result<Option<WaitAttemptId>, RejectReason> {
        let Some(control) = self.lookup_control(key)? else {
            return Ok(None);
        };
        let (tx, rx) = oneshot::channel();
        if control.send(ControlCommand::ActiveWait(tx)).await.is_err() {
            return Ok(None);
        }
        Ok(rx.await.ok().flatten())
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn claim_poller(&self) -> Result<(), ConfigError> {
        let mut slots = self.shared.lock();
        if slots.closed {
            return Err(ConfigError::Closed);
        }
        match slots.intake {
            IntakeMode::None => {
                slots.intake = IntakeMode::Polling;
                Ok(())
            }
            IntakeMode::Polling => Err(ConfigError::AlreadyPolling),
            IntakeMode::Webhook => Err(ConfigError::AlreadyWebhook),
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn claim_webhook(&self) -> Result<(), ConfigError> {
        let mut slots = self.shared.lock();
        if slots.closed {
            return Err(ConfigError::Closed);
        }
        match slots.intake {
            IntakeMode::None => {
                slots.intake = IntakeMode::Webhook;
                Ok(())
            }
            IntakeMode::Polling => Err(ConfigError::AlreadyPolling),
            IntakeMode::Webhook => Err(ConfigError::AlreadyWebhook),
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn release_webhook(&self) {
        let mut slots = self.shared.lock();
        if slots.intake == IntakeMode::Webhook {
            slots.intake = IntakeMode::None;
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn intake_capacity_for(&self, event: &M) -> IntakeCapacity {
        let Some(key) = (self.config.route)(event) else {
            return IntakeCapacity::NoKey;
        };
        let slots = self.shared.lock();
        if slots.closed {
            return IntakeCapacity::Closed;
        }
        if slots
            .quarantined
            .get(&key)
            .is_some_and(|&quarantine| quarantine.is_active(Instant::now()))
        {
            return IntakeCapacity::Quarantined;
        }
        if self.shared.permits.available_permits() == 0 {
            return IntakeCapacity::Full;
        }
        if let Some(entry) = slots.entries.get(&key) {
            if !entry.sender.is_closed() && entry.sender.capacity() > 0 {
                IntakeCapacity::Ready
            } else {
                IntakeCapacity::Full
            }
        } else if slots.entries.len() < self.config.limits.actors {
            IntakeCapacity::Ready
        } else {
            IntakeCapacity::Full
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn emit_telemetry(&self, event: &RuntimeEvent) {
        self.shared.telemetry.emit(event);
    }

    #[cfg(feature = "telegram")]
    pub(crate) async fn closing(&self) {
        self.shared.close.notified().await;
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.shared.changed.subscribe()
    }

    /// Close all senders, drain active turns within `grace`, run `on_shutdown`,
    /// hand off any unfinished events on timeout, and join workers.
    ///
    /// Returns `false` if the deadline forced cancellation. The first call sets
    /// the deadline. Cancelling a waiter never aborts draining.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        let mut result = self
            .shared
            .shutdown
            .get_or_init(|| self.drain(grace))
            .clone();
        result
            .wait_for(Option::is_some)
            .await
            .is_ok_and(|value| *value == Some(true))
    }

    fn drain(&self, grace: Duration) -> watch::Receiver<Option<bool>> {
        let mut tasks = {
            let mut slots = self.shared.lock();
            slots.closed = true;
            slots.phase = LifecyclePhase::Draining;
            self.shared.close.notify_one();
            slots.entries.clear();
            self.shared.changed.send_replace(());
            mem::take(&mut slots.workers)
        };
        let telemetry = Arc::clone(&self.shared.telemetry);
        telemetry.emit(&RuntimeEvent::Shutdown {
            phase: ShutdownPhase::Started,
            remaining_in_flight: self.in_flight(),
        });
        // The task owns the JoinSet so losing a select! race in the caller
        // cannot drop it and silently abort work accepted by another caller.
        let (finished, result) = watch::channel(None);
        let config = Arc::clone(&self.config);
        let shared = Arc::downgrade(&self.shared);
        let force_stop = self.shared.force_stop.clone();
        let runtime = self.runtime.clone();
        self.runtime.spawn(async move {
            let drained = timeout(grace, async { while tasks.join_next().await.is_some() {} })
                .await
                .is_ok();
            if drained {
                telemetry.emit(&RuntimeEvent::Shutdown {
                    phase: ShutdownPhase::Drained,
                    remaining_in_flight: 0,
                });
            } else {
                let remaining = shared.upgrade().map_or(0, |s| s.in_flight());
                telemetry.emit(&RuntimeEvent::Shutdown {
                    phase: ShutdownPhase::TimedOut,
                    remaining_in_flight: remaining,
                });
                force_stop.send_replace(true);
                let _ = timeout(COOPERATIVE_ABORT_GRACE, async {
                    while tasks.join_next().await.is_some() {}
                })
                .await;
                tasks.shutdown().await;
            }
            if let Some(hook) = config.take_shutdown_hook() {
                let hook_task = runtime.spawn(hook());
                if hook_task.await.is_err() {
                    warn!("on_shutdown hook panicked or was cancelled");
                }
            }
            let remaining = if let Some(shared) = shared.upgrade() {
                shared.lock().phase = LifecyclePhase::Stopped;
                shared.in_flight()
            } else {
                0
            };
            telemetry.emit(&RuntimeEvent::Shutdown {
                phase: ShutdownPhase::Completed,
                remaining_in_flight: remaining,
            });
            finished.send_replace(Some(drained));
        });
        result
    }
}

struct ActorTask<P, I, R, K: Eq + Hash + Clone, S, E, M> {
    config: Arc<Registry<P, I, R, M>>,
    runtime: Handle,
    lease: Lease<K, S, E, M>,
    queue: mpsc::Receiver<Command<S, E, M>>,
    control: mpsc::Receiver<ControlCommand>,
    self_control: mpsc::WeakSender<ControlCommand>,
    changed: watch::Sender<()>,
    force_stop: watch::Receiver<bool>,
    telemetry: Arc<Telemetry>,
    shared: Weak<Shared<K, S, E, M>>,
}

struct WaitTimerGuard {
    handle: Option<JoinHandle<()>>,
    deadline: Option<(WaitAttemptId, Instant)>,
}

impl WaitTimerGuard {
    const fn new() -> Self {
        Self {
            handle: None,
            deadline: None,
        }
    }

    fn cancel(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
        self.deadline = None;
    }

    fn arm(
        &mut self,
        runtime: &Handle,
        weak_control: mpsc::WeakSender<ControlCommand>,
        attempt_id: WaitAttemptId,
        delay: Duration,
    ) {
        self.cancel();
        let Some(deadline) = Instant::now().checked_add(delay) else {
            // Delay overflows Instant: treat as effectively unbounded without panicking.
            return;
        };
        self.deadline = Some((attempt_id, deadline));
        let handle = runtime.spawn(async move {
            sleep_until(deadline).await;
            if let Some(tx) = weak_control.upgrade() {
                let _ = tx.send(ControlCommand::WaitTimeout(attempt_id)).await;
            }
        });
        self.handle = Some(handle);
    }

    fn expire_if_due(&mut self, wait_slot: &mut WaitSlot, telemetry: &Telemetry) {
        if let Some((attempt_id, deadline)) = self.deadline
            && Instant::now() >= deadline
        {
            self.cancel();
            if wait_slot.expire_attempt(attempt_id) {
                telemetry.emit(&RuntimeEvent::WaitTimedOut);
            }
        }
    }
}

impl Drop for WaitTimerGuard {
    fn drop(&mut self) {
        self.cancel();
    }
}

async fn wait_force_stop(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow_and_update() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow_and_update() {
            return;
        }
    }
    pending::<()>().await;
}

type TurnOutput<S, E> = (Result<Change<S>, E>, Option<ActiveWait>, WaitStepKind);

enum TurnStep<S, E> {
    Completed(TurnOutput<S, E>),
    TimedOut,
    Panicked,
    ForceStopped,
}

async fn await_turn<S: 'static, E: 'static>(
    turn_set: &mut JoinSet<TurnOutput<S, E>>,
    turn_limit: Option<Duration>,
    force_stop: &mut watch::Receiver<bool>,
) -> TurnStep<S, E> {
    match turn_limit {
        Some(delay) => {
            tokio::select! {
                biased;
                () = wait_force_stop(force_stop) => TurnStep::ForceStopped,
                outcome = timeout(delay, turn_set.join_next()) => match outcome {
                    Ok(Some(Ok(result))) => TurnStep::Completed(result),
                    Ok(Some(Err(_)) | None) => TurnStep::Panicked,
                    Err(_) => TurnStep::TimedOut,
                },
            }
        }
        None => {
            tokio::select! {
                biased;
                () = wait_force_stop(force_stop) => TurnStep::ForceStopped,
                outcome = turn_set.join_next() => match outcome {
                    Some(Ok(result)) => TurnStep::Completed(result),
                    Some(Err(_)) | None => TurnStep::Panicked,
                },
            }
        }
    }
}

fn fail_queued_commands<S, E, M>(queue: &mut mpsc::Receiver<Command<S, E, M>>) {
    queue.close();
    while let Ok(command) = queue.try_recv() {
        if let Command::Turn(_, _, tx, permit) = command {
            drop(permit);
            let _ = tx.send(Err(TurnError::ActorStopped));
        }
    }
}

fn handoff_queued_commands<P, I, R, S, E, M>(
    config: &Registry<P, I, R, M>,
    queue: &mut mpsc::Receiver<Command<S, E, M>>,
) {
    queue.close();
    while let Ok(command) = queue.try_recv() {
        if let Command::Turn(update, _, tx, permit) = command {
            config.notify_unfinished(Unfinished {
                event: update,
                reason: UnfinishedReason::QueuedAtShutdown,
            });
            drop(permit);
            let _ = tx.send(Err(TurnError::ActorStopped));
        }
    }
}

fn handoff_command<P, I, R, S, E, M>(
    config: &Registry<P, I, R, M>,
    command: Command<S, E, M>,
    reason: UnfinishedReason,
) {
    if let Command::Turn(update, _, tx, permit) = command {
        config.notify_unfinished(Unfinished {
            event: update,
            reason,
        });
        drop(permit);
        let _ = tx.send(Err(TurnError::ActorStopped));
    }
}

enum InitStep<S, E> {
    Loaded(S),
    Failed {
        error: TurnError<E>,
        timed_out: bool,
    },
    ForceStopped,
}

async fn run_init<P, I, R, K, S, E, M>(
    config: &Arc<Registry<P, I, R, M>>,
    runtime: &Handle,
    key: K,
    force_stop: &mut watch::Receiver<bool>,
) -> InitStep<S, E>
where
    P: Send + Sync + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Send + Sync + 'static,
    K: Send + 'static,
    S: Send + 'static,
    E: Send + 'static,
    M: Send + Sync + 'static,
{
    let mut init_set = JoinSet::new();
    let cfg = Arc::clone(config);
    init_set.spawn_on(async move { cfg.init.initialize(key).await }, runtime);
    tokio::select! {
        biased;
        () = wait_force_stop(force_stop) => {
            init_set.abort_all();
            InitStep::ForceStopped
        }
        outcome = timeout(config.limits.init, init_set.join_next()) => match outcome {
            Ok(Some(Ok(Ok(session)))) => InitStep::Loaded(session),
            Ok(Some(Ok(Err(error)))) => InitStep::Failed {
                error: TurnError::Initialize(error),
                timed_out: false,
            },
            Ok(Some(Err(_)) | None) => InitStep::Failed {
                error: TurnError::ActorStopped,
                timed_out: false,
            },
            Err(_) => {
                init_set.abort_all();
                InitStep::Failed {
                    error: TurnError::InitTimeout,
                    timed_out: true,
                }
            }
        },
    }
}

enum LoopControl {
    Continue,
    Stop,
}

enum ActorEvent<S, E, M> {
    Control(ControlCommand),
    Queue(Command<S, E, M>),
    QueueClosed,
    #[cfg(feature = "telegram")]
    AlbumFlush(AlbumTimer),
}

#[cfg(feature = "telegram")]
struct ActorAlbumState {
    buffer: AlbumBuffer,
    origin: Instant,
    scopes: HashMap<AlbumKey, TurnScope>,
}

#[cfg(feature = "telegram")]
impl ActorAlbumState {
    fn new(config: AlbumConfig) -> Self {
        Self {
            buffer: AlbumBuffer::new(config),
            origin: Instant::now(),
            scopes: HashMap::new(),
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn next_timer(&self) -> Option<(Instant, AlbumTimer)> {
        let timer = self.buffer.next_timer()?;
        let due = self
            .origin
            .checked_add(Duration::from_millis(timer.deadline_ms))?;
        Some((due, timer))
    }

    fn take_scope_for(&mut self, album: &IncomingAlbum) -> TurnScope {
        let sender = match album.sender {
            Initiator::User(id) => AlbumSender::User(id),
            Initiator::Chat(id) => AlbumSender::Chat(id),
        };
        let key = AlbumKey {
            chat_id: album.chat_id,
            media_group_id: album.media_group_id.clone(),
            sender,
        };
        self.scopes.remove(&key).unwrap_or_default()
    }

    fn fire_timer(&mut self, timer: &AlbumTimer) -> Option<(IncomingAlbum, TurnScope)> {
        let album = self.buffer.on_timer(&timer.key, timer.generation)?;
        let scope = self.scopes.remove(&timer.key).unwrap_or_default();
        Some((album, scope))
    }

    fn take_all(&mut self) -> Vec<(IncomingAlbum, TurnScope)> {
        let albums = self.buffer.drain_all();
        albums
            .into_iter()
            .map(|album| {
                let scope = self.take_scope_for(&album);
                (album, scope)
            })
            .collect()
    }
}

#[cfg(feature = "telegram")]
fn album_lead_event<M: 'static>(album: &IncomingAlbum) -> Option<Arc<M>> {
    let lead_msg = album.first()?.clone();
    let mut synthetic: Update = from_value(json!({ "update_id": album.lead_update_id })).ok()?;
    synthetic.message = Some(Box::new(lead_msg));
    let boxed: Box<dyn Any> = Box::new(synthetic);
    let concrete: Box<M> = boxed.downcast::<M>().ok()?;
    Some(Arc::from(concrete))
}

async fn drain_join_set<T: 'static>(set: &mut JoinSet<T>) {
    while set.join_next().await.is_some() {}
}

fn retire_closed_queue<P, I, R, K, S, E, M>(task: &mut ActorTask<P, I, R, K, S, E, M>)
where
    K: Eq + Hash + Clone,
{
    let reason = task
        .shared
        .upgrade()
        .map_or(ActorExitReason::Shutdown, |shared| {
            if shared.lock().closed {
                ActorExitReason::Shutdown
            } else {
                ActorExitReason::ChannelClosed
            }
        });
    task.lease.retire_with(false, reason);
}

fn retire_force_stopped<P, I, R, K, S, E, M>(task: &mut ActorTask<P, I, R, K, S, E, M>)
where
    K: Eq + Hash + Clone,
{
    handoff_queued_commands(&task.config, &mut task.queue);
    task.lease.retire_with(false, ActorExitReason::Shutdown);
}

#[cfg(feature = "telegram")]
async fn recv_with_album_deadline<P, I, R, K, S, E, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    album_due: Instant,
    timer: AlbumTimer,
) -> Option<ActorEvent<S, E, M>>
where
    K: Eq + Hash + Clone,
{
    let received = tokio::select! {
        biased;
        () = wait_force_stop(&mut task.force_stop) => {
            retire_force_stopped(task);
            return None;
        }
        () = sleep_until(album_due) => {
            return Some(ActorEvent::AlbumFlush(timer));
        }
        Some(ctrl) = task.control.recv() => {
            return Some(ActorEvent::Control(ctrl));
        }
        message = task.queue.recv() => message,
    };
    let Some(command) = received else {
        return Some(ActorEvent::QueueClosed);
    };
    task.changed.send_replace(());
    Some(ActorEvent::Queue(command))
}

async fn next_event<P, I, R, K, S, E, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    next: &mut Option<Command<S, E, M>>,
    idle_deadline: &mut Option<Instant>,
    #[cfg(feature = "telegram")] album_state: Option<&ActorAlbumState>,
) -> Option<ActorEvent<S, E, M>>
where
    K: Eq + Hash + Clone,
{
    if *task.force_stop.borrow() {
        if let Some(pending_cmd) = next.take() {
            handoff_command(
                &task.config,
                pending_cmd,
                UnfinishedReason::QueuedAtShutdown,
            );
        }
        retire_force_stopped(task);
        return None;
    }
    if idle_deadline.is_none_or(|deadline| Instant::now() < deadline)
        && let Ok(ctrl) = task.control.try_recv()
    {
        return Some(ActorEvent::Control(ctrl));
    }
    if let Some(command) = next.take() {
        return Some(ActorEvent::Queue(command));
    }
    loop {
        #[cfg(feature = "telegram")]
        if let Some((album_due, timer)) = album_state.and_then(ActorAlbumState::next_timer) {
            return recv_with_album_deadline(task, album_due, timer).await;
        }
        #[cfg(feature = "telegram")]
        let has_open_albums = album_state.is_some_and(|s| !s.buffer.is_empty());
        #[cfg(not(feature = "telegram"))]
        let has_open_albums = false;

        let deadline = if has_open_albums {
            None
        } else {
            task.config.limits.idle.and_then(|delay| {
                if let Some(existing) = *idle_deadline {
                    Some(existing)
                } else {
                    let computed = Instant::now().checked_add(delay);
                    *idle_deadline = computed;
                    computed
                }
            })
        };
        let received = match deadline {
            Some(deadline) => {
                tokio::select! {
                    biased;
                    () = wait_force_stop(&mut task.force_stop) => {
                        retire_force_stopped(task);
                        return None;
                    }
                    message = task.queue.recv() => message,
                    () = sleep_until(deadline) => {
                        if task.lease.retire_with(true, ActorExitReason::Idle) {
                            return None;
                        }
                        continue;
                    }
                    Some(ctrl) = task.control.recv() => {
                        return Some(ActorEvent::Control(ctrl));
                    }
                }
            }
            None => {
                tokio::select! {
                    biased;
                    () = wait_force_stop(&mut task.force_stop) => {
                        retire_force_stopped(task);
                        return None;
                    }
                    Some(ctrl) = task.control.recv() => {
                        return Some(ActorEvent::Control(ctrl));
                    }
                    message = task.queue.recv() => message,
                }
            }
        };
        let Some(command) = received else {
            return Some(ActorEvent::QueueClosed);
        };
        task.changed.send_replace(());
        return Some(ActorEvent::Queue(command));
    }
}

fn handle_turn_panic<P, I, R, K, S, E, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    reply: Option<oneshot::Sender<ResultOf<E>>>,
    permit: Permit,
    duration: Duration,
) -> LoopControl
where
    K: Eq + Hash + Clone,
{
    drop(permit);
    if let Some(tx) = reply {
        let _ = tx.send(Err(TurnError::ActorStopped));
    }
    let remaining = task.shared.upgrade().map_or(0, |shared| shared.in_flight());
    task.telemetry.emit(&RuntimeEvent::TurnFinished {
        outcome: TurnOutcomeKind::Panicked,
        duration,
        in_flight: remaining,
    });
    let budget = task.config.limits.restart;
    match task.lease.record_crash(budget) {
        CrashDecision::Recover { restarts_in_window } => {
            task.telemetry.emit(&RuntimeEvent::ActorPanicked {
                restarts_in_window,
                max_restarts: budget.max_restarts,
            });
            LoopControl::Continue
        }
        CrashDecision::Quarantined {
            restarts_in_window,
            active_actors,
        } => {
            task.telemetry.emit(&RuntimeEvent::ActorPanicked {
                restarts_in_window,
                max_restarts: budget.max_restarts,
            });
            task.telemetry.emit(&RuntimeEvent::ActorQuarantined {
                restarts_in_window,
                max_restarts: budget.max_restarts,
                window: budget.window,
            });
            fail_queued_commands(&mut task.queue);
            task.telemetry.emit(&RuntimeEvent::ActorExited {
                reason: ActorExitReason::RestartBudgetExceeded,
                active_actors,
            });
            LoopControl::Stop
        }
    }
}

type CompletedTurn<S, E> = (Result<Change<S>, E>, Option<ActiveWait>, WaitStepKind);

fn settle_completed_turn<P, I, R, K, S, E, M>(
    task: &ActorTask<P, I, R, K, S, E, M>,
    session: &mut Arc<S>,
    wait_slot: &mut WaitSlot,
    timer: &mut WaitTimerGuard,
    update: &M,
    prev_attempt: Option<WaitAttemptId>,
    completed: CompletedTurn<S, E>,
) -> (ResultOf<E>, TurnOutcomeKind)
where
    K: Eq + Hash + Clone,
    S: Send + Sync + 'static,
    E: Send + 'static,
    M: Send + Sync + 'static,
{
    let (result, returned_wait, step_kind) = completed;
    match result {
        Ok(change) => {
            match wait_slot.settle_turn(true, prev_attempt, returned_wait, step_kind) {
                WaitSettlement::Armed {
                    attempt_id,
                    timeout: Some(delay),
                } => {
                    timer.arm(&task.runtime, task.self_control.clone(), attempt_id, delay);
                }
                WaitSettlement::Armed { timeout: None, .. } | WaitSettlement::Completed { .. } => {
                    timer.cancel();
                }
                WaitSettlement::Cancelled { attempt_id } => {
                    timer.cancel();
                    if attempt_id.is_some() {
                        task.telemetry.emit(&RuntimeEvent::WaitCancelled);
                    }
                }
                WaitSettlement::Unchanged => {}
            }
            match change {
                Change::Pass => (Ok(Outcome::Unmatched), TurnOutcomeKind::Unmatched),
                Change::Handled => (Ok(Outcome::Handled), TurnOutcomeKind::Handled),
                Change::Set(next_session) => {
                    *session = Arc::new(next_session);
                    (Ok(Outcome::Changed), TurnOutcomeKind::Changed)
                }
            }
        }
        Err(err) => {
            let _ = wait_slot.settle_turn(false, prev_attempt, returned_wait, step_kind);
            if !wait_slot.is_active() {
                timer.cancel();
            }
            error!(update_id = update_id(update), "chat handler failed");
            (Err(TurnError::Handler(err)), TurnOutcomeKind::HandlerError)
        }
    }
}

fn emit_turn_finished<P, I, R, K, S, E, M>(
    task: &ActorTask<P, I, R, K, S, E, M>,
    outcome: TurnOutcomeKind,
    duration: Duration,
) where
    K: Eq + Hash + Clone,
{
    let remaining = task.shared.upgrade().map_or(0, |shared| shared.in_flight());
    task.telemetry.emit(&RuntimeEvent::TurnFinished {
        outcome,
        duration,
        in_flight: remaining,
    });
}

fn finish_force_stop<P, I, R, K, S, E, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    wait_slot: &mut WaitSlot,
    timer: &mut WaitTimerGuard,
    prev_attempt: Option<WaitAttemptId>,
    update: Arc<M>,
    reply: Option<oneshot::Sender<ResultOf<E>>>,
    permit: Permit,
) -> LoopControl
where
    K: Eq + Hash + Clone,
{
    let _ = wait_slot.settle_turn(false, prev_attempt, None, WaitStepKind::NoWait);
    timer.cancel();
    task.config.notify_unfinished(Unfinished {
        event: update,
        reason: UnfinishedReason::InFlightTimeout,
    });
    drop(permit);
    if let Some(tx) = reply {
        let _ = tx.send(Err(TurnError::ActorStopped));
    }
    handoff_queued_commands(&task.config, &mut task.queue);
    task.lease.retire_with(false, ActorExitReason::Shutdown);
    LoopControl::Stop
}

struct ActorState<S> {
    session: Arc<S>,
    wait_slot: WaitSlot,
    timer: WaitTimerGuard,
}

async fn run_turn<P, I, R, K, S, E, D, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    state: &mut ActorState<S>,
    update: Arc<M>,
    scope: TurnScope,
    reply: Option<oneshot::Sender<ResultOf<E>>>,
    permit: Permit,
) -> LoopControl
where
    P: Program<S, E, D, M> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
{
    let started_at = Instant::now();
    let in_flight = task.shared.upgrade().map_or(0, |shared| shared.in_flight());
    task.telemetry.emit(&RuntimeEvent::TurnStarted {
        in_flight,
        queue_depth: task.queue.len(),
    });

    state
        .timer
        .expire_if_due(&mut state.wait_slot, &task.telemetry);
    let (prev_attempt, cell, _expired) = state.wait_slot.prepare_turn(None);

    let mut turn_set = JoinSet::new();
    let cfg = Arc::clone(&task.config);
    let current = Arc::clone(&state.session);
    let event = Arc::clone(&update);
    let span = info_span!("relega.turn");
    turn_set.spawn_on(
        async move {
            run_turn_with_wait_in_scope(cell, current.as_ref(), &cfg.program, event.as_ref(), scope)
                .await
        }
        .instrument(span),
        &task.runtime,
    );

    match await_turn(&mut turn_set, task.config.limits.turn, &mut task.force_stop).await {
        TurnStep::ForceStopped => {
            turn_set.abort_all();
            finish_force_stop(
                task,
                &mut state.wait_slot,
                &mut state.timer,
                prev_attempt,
                update,
                reply,
                permit,
            )
        }
        TurnStep::TimedOut => {
            turn_set.abort_all();
            let force_stopped = tokio::select! {
                biased;
                () = wait_force_stop(&mut task.force_stop) => true,
                () = drain_join_set(&mut turn_set) => false,
            };
            if force_stopped {
                return finish_force_stop(
                    task,
                    &mut state.wait_slot,
                    &mut state.timer,
                    prev_attempt,
                    update,
                    reply,
                    permit,
                );
            }
            let _ = state
                .wait_slot
                .settle_turn(false, prev_attempt, None, WaitStepKind::NoWait);
            if !state.wait_slot.is_active() {
                state.timer.cancel();
            }
            drop(permit);
            if let Some(tx) = reply {
                let _ = tx.send(Err(TurnError::Timeout));
            }
            emit_turn_finished(task, TurnOutcomeKind::Timeout, started_at.elapsed());
            LoopControl::Continue
        }
        TurnStep::Completed(completed) => {
            let (outcome, kind) = settle_completed_turn(
                task,
                &mut state.session,
                &mut state.wait_slot,
                &mut state.timer,
                update.as_ref(),
                prev_attempt,
                completed,
            );
            drop(permit);
            if let Some(tx) = reply {
                let _ = tx.send(outcome);
            }
            emit_turn_finished(task, kind, started_at.elapsed());
            LoopControl::Continue
        }
        TurnStep::Panicked => {
            let _ = state
                .wait_slot
                .settle_turn(false, prev_attempt, None, WaitStepKind::NoWait);
            if !state.wait_slot.is_active() {
                state.timer.cancel();
            }
            handle_turn_panic(task, reply, permit, started_at.elapsed())
        }
    }
}

#[cfg(feature = "telegram")]
async fn acquire_album_permit<P, I, R, K, S, E, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
) -> Option<Permit>
where
    K: Eq + Hash + Clone,
{
    let shared = task.shared.upgrade()?;
    let slot = tokio::select! {
        biased;
        () = wait_force_stop(&mut task.force_stop) => return None,
        res = Arc::clone(&shared.permits).acquire_owned() => res.ok()?,
    };
    Some(Permit {
        slot: Some(slot),
        changed: task.changed.clone(),
    })
}

#[cfg(feature = "telegram")]
async fn dispatch_assembled_albums<P, I, R, K, S, E, D, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    state: &mut ActorState<S>,
    albums: Vec<(IncomingAlbum, TurnScope)>,
    mut initial_permit: Option<Permit>,
) -> LoopControl
where
    P: Program<S, E, D, M> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
{
    let mut iter = albums.into_iter();
    while let Some((album, scope)) = iter.next() {
        let Some(lead_event) = album_lead_event::<M>(&album) else {
            continue;
        };
        let permit = if let Some(permit) = initial_permit.take() {
            permit
        } else {
            let Some(permit) = acquire_album_permit(task).await else {
                task.config.notify_unfinished(Unfinished {
                    event: lead_event,
                    reason: UnfinishedReason::QueuedAtShutdown,
                });
                for (rest_album, _) in iter {
                    if let Some(ev) = album_lead_event::<M>(&rest_album) {
                        task.config.notify_unfinished(Unfinished {
                            event: ev,
                            reason: UnfinishedReason::QueuedAtShutdown,
                        });
                    }
                }
                retire_force_stopped(task);
                return LoopControl::Stop;
            };
            permit
        };
        scope.insert(album);
        if matches!(
            run_turn(task, state, lead_event, scope, None, permit).await,
            LoopControl::Stop
        ) {
            return LoopControl::Stop;
        }
    }
    LoopControl::Continue
}

fn handle_control_command<S>(
    ctrl: ControlCommand,
    state: &mut ActorState<S>,
    telemetry: &Telemetry,
) {
    match ctrl {
        ControlCommand::CancelWait(tx) => {
            state.timer.expire_if_due(&mut state.wait_slot, telemetry);
            let cancelled = state.wait_slot.cancel();
            if cancelled {
                state.timer.cancel();
                telemetry.emit(&RuntimeEvent::WaitCancelled);
            }
            let _ = tx.send(cancelled);
        }
        ControlCommand::CancelWaitAttempt(attempt_id, tx) => {
            state.timer.expire_if_due(&mut state.wait_slot, telemetry);
            let cancelled = state.wait_slot.expire_attempt(attempt_id);
            if cancelled {
                state.timer.cancel();
                telemetry.emit(&RuntimeEvent::WaitCancelled);
            }
            let _ = tx.send(cancelled);
        }
        ControlCommand::ActiveWait(tx) => {
            state.timer.expire_if_due(&mut state.wait_slot, telemetry);
            let _ = tx.send(state.wait_slot.active_attempt());
        }
        ControlCommand::WaitTimeout(attempt_id) => {
            if state.wait_slot.expire_attempt(attempt_id) {
                state.timer.cancel();
                telemetry.emit(&RuntimeEvent::WaitTimedOut);
            }
        }
    }
}

#[cfg(feature = "telegram")]
fn try_buffer_album_part<S, M: 'static>(
    album_state: &mut Option<ActorAlbumState>,
    state: &mut ActorState<S>,
    telemetry: &Telemetry,
    update: &M,
    scope: &mut Option<TurnScope>,
) -> Option<Vec<(IncomingAlbum, TurnScope)>> {
    let albums = album_state.as_mut()?;
    let tg_update = (update as &dyn Any).downcast_ref::<Update>()?;
    let msg = tg_update.message.as_deref()?;
    if msg.media_group_id.as_deref().is_none_or(str::is_empty) {
        return None;
    }
    state.timer.expire_if_due(&mut state.wait_slot, telemetry);
    // During an active single-item wait, media-group photos arrive individually.
    if state.wait_slot.is_active() {
        return None;
    }
    let outcome = albums
        .buffer
        .push(tg_update.update_id, msg.clone(), albums.now_ms())?;
    let lead_scope = scope.take().unwrap_or_default();
    if let Some(timer) = &outcome.timer {
        albums.scopes.entry(timer.key.clone()).or_insert(lead_scope);
    } else if outcome.flushed.len() == 1
        && outcome.flushed[0].media_group_id.as_str()
            == msg.media_group_id.as_deref().unwrap_or_default()
        && outcome.flushed[0].len() == 1
    {
        // Single-part immediate flush (max_parts_per_group == 1): keep the incoming scope directly.
        return Some(
            outcome
                .flushed
                .into_iter()
                .map(|album| (album, lead_scope.clone()))
                .collect(),
        );
    }
    let flushed = outcome
        .flushed
        .into_iter()
        .map(|album| {
            let saved = albums.take_scope_for(&album);
            (album, saved)
        })
        .collect();
    Some(flushed)
}

async fn load_initial_session<P, I, R, K, S, E, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    first: Command<S, E, M>,
) -> Option<(Arc<S>, Command<S, E, M>)>
where
    P: Send + Sync + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    M: Send + Sync + 'static,
{
    match run_init(
        &task.config,
        &task.runtime,
        task.lease.key.clone(),
        &mut task.force_stop,
    )
    .await
    {
        InitStep::Loaded(initial) => Some((Arc::new(initial), first)),
        InitStep::ForceStopped => {
            task.lease.retire_with(false, ActorExitReason::Shutdown);
            handoff_command(&task.config, first, UnfinishedReason::InFlightTimeout);
            handoff_queued_commands(&task.config, &mut task.queue);
            None
        }
        InitStep::Failed {
            error: init_err,
            timed_out,
        } => {
            task.lease.retire_with(false, ActorExitReason::InitFailed);
            task.telemetry.emit(&RuntimeEvent::InitFailed { timed_out });
            if let Command::Turn(update, _, reply, permit) = first {
                error!(
                    update_id = update_id(update.as_ref()),
                    "session initialization failed"
                );
                drop(permit);
                let _ = reply.send(Err(init_err));
            }
            fail_queued_commands(&mut task.queue);
            None
        }
    }
}

#[cfg(feature = "telegram")]
async fn flush_albums_on_close<P, I, R, K, S, E, D, M>(
    task: &mut ActorTask<P, I, R, K, S, E, M>,
    state: &mut ActorState<S>,
    album_state: &mut Option<ActorAlbumState>,
) -> LoopControl
where
    P: Program<S, E, D, M> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
{
    if *task.force_stop.borrow() {
        return LoopControl::Continue;
    }
    let Some(albums) = album_state.as_mut() else {
        return LoopControl::Continue;
    };
    if albums.buffer.config().shutdown == AlbumShutdown::Flush {
        let remaining = albums.take_all();
        dispatch_assembled_albums(task, state, remaining, None).await
    } else {
        let _ = albums.take_all();
        LoopControl::Continue
    }
}

async fn run_actor<P, I, R, K, S, E, D, M>(
    mut task: ActorTask<P, I, R, K, S, E, M>,
    first: Command<S, E, M>,
) where
    P: Program<S, E, D, M> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Send + Sync + 'static,
    K: Eq + Hash + Clone + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
{
    let Some((initial, first)) = load_initial_session(&mut task, first).await else {
        return;
    };

    let mut state = ActorState {
        session: initial,
        wait_slot: WaitSlot::new(),
        timer: WaitTimerGuard::new(),
    };
    #[cfg(feature = "telegram")]
    let mut album_state = task.config.media_groups.map(ActorAlbumState::new);
    let mut idle_deadline: Option<Instant> = None;
    let mut next = Some(first);
    while let Some(event) = next_event(
        &mut task,
        &mut next,
        &mut idle_deadline,
        #[cfg(feature = "telegram")]
        album_state.as_ref(),
    )
    .await
    {
        match event {
            ActorEvent::Control(ctrl) => handle_control_command(ctrl, &mut state, &task.telemetry),
            ActorEvent::QueueClosed => {
                #[cfg(feature = "telegram")]
                if matches!(
                    flush_albums_on_close(&mut task, &mut state, &mut album_state).await,
                    LoopControl::Stop
                ) {
                    return;
                }
                retire_closed_queue(&mut task);
                return;
            }
            #[cfg(feature = "telegram")]
            ActorEvent::AlbumFlush(timer) => {
                if let Some(albums) = album_state.as_mut()
                    && let Some(flushed) = albums.fire_timer(&timer)
                {
                    if matches!(
                        dispatch_assembled_albums(&mut task, &mut state, vec![flushed], None).await,
                        LoopControl::Stop
                    ) {
                        return;
                    }
                    idle_deadline = None;
                }
            }
            ActorEvent::Queue(Command::Read(copy, tx)) => {
                let _ = tx.send(copy(state.session.as_ref()));
            }
            ActorEvent::Queue(Command::Turn(update, scope, tx, permit)) => {
                #[cfg(feature = "telegram")]
                let mut scope_opt = Some(scope);
                #[cfg(feature = "telegram")]
                if let Some(flushed) = try_buffer_album_part(
                    &mut album_state,
                    &mut state,
                    &task.telemetry,
                    update.as_ref(),
                    &mut scope_opt,
                ) {
                    let _ = tx.send(Ok(Outcome::Handled));
                    if flushed.is_empty() {
                        drop(permit);
                    } else if matches!(
                        dispatch_assembled_albums(&mut task, &mut state, flushed, Some(permit))
                            .await,
                        LoopControl::Stop
                    ) {
                        return;
                    }
                    idle_deadline = None;
                    continue;
                }
                #[cfg(feature = "telegram")]
                let scope = scope_opt.unwrap_or_default();
                if matches!(
                    run_turn(&mut task, &mut state, update, scope, Some(tx), permit).await,
                    LoopControl::Stop
                ) {
                    return;
                }
                idle_deadline = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use relega_core::bot::Bot;
    use tokio::task::yield_now;
    use tokio::time::advance;

    use super::{ActorExitReason, HealthStatus, Lease, Registry};

    #[tokio::test]
    async fn stale_owner_cannot_retire_its_replacement() {
        let actors = Registry::keyed(Bot::<(), (), (), u8>::new(()), || (), |key: &u8| Some(*key))
            .start()
            .expect("registry");
        let update = 1;
        let key = actors.key(&update).expect("key");
        actors
            .try_dispatch(update)
            .expect("admit")
            .await
            .expect("turn");

        // Reproduce the gap between retiring an idle owner and dropping its lease.
        let mut stale = Lease {
            owner: Arc::clone(&actors.shared.lock().entries[&key].owner),
            key,
            shared: Arc::downgrade(&actors.shared),
            retired: false,
        };
        assert!(stale.retire_with(true, ActorExitReason::Idle));
        let ticket = actors.try_dispatch(update).expect("replace");
        drop(stale);
        ticket.await.expect("successor");
        assert_eq!(actors.session(&key).await.expect("snapshot"), Some(()));
        assert!(actors.shutdown(Duration::from_secs(1)).await);
    }

    #[tokio::test(start_paused = true)]
    #[expect(
        clippy::await_holding_lock,
        reason = "deliberately holds the registry mutex across health() to simulate a hung registry"
    )]
    async fn hung_registry_health_probe_returns_unavailable_within_deadline() {
        let actors = Registry::keyed(Bot::<(), (), (), u8>::new(()), || (), |key: &u8| Some(*key))
            .start()
            .expect("registry");
        assert_eq!(
            actors.health(Duration::from_secs(1)).await.status,
            HealthStatus::Healthy
        );

        let guard = actors.shared.lock();
        let report = actors.health(Duration::from_millis(20)).await;
        assert_eq!(report.status, HealthStatus::Unavailable);
        assert_eq!(report.http_status_code(), 503);
        drop(guard);

        let recovered = actors.health(Duration::from_secs(1)).await;
        assert_eq!(recovered.status, HealthStatus::Healthy);
        assert_eq!(recovered.http_status_code(), 200);
        assert!(actors.shutdown(Duration::from_secs(1)).await);
    }

    #[tokio::test(start_paused = true)]
    async fn control_queries_do_not_reset_idle_eviction_deadline() {
        let actors = Registry::keyed(Bot::<(), (), (), u8>::new(()), || (), |key: &u8| Some(*key))
            .idle_timeout(Some(Duration::from_secs(10)))
            .start()
            .expect("registry");

        actors.try_dispatch(7).expect("admit").await.expect("turn");
        yield_now().await;
        assert_eq!(actors.len(), 1);

        // Query control channel repeatedly across the 10-second idle window (at 3s, 6s, 9s).
        for _ in 0..3 {
            advance(Duration::from_secs(3)).await;
            yield_now().await;
            let _ = actors.active_wait_attempt(&7).await.expect("control query");
        }
        assert_eq!(actors.len(), 1, "actor should still be live at 9s < 10s");

        // Advancing 2s more reaches 11s > 10s; actor must evict despite prior control queries.
        advance(Duration::from_secs(2)).await;
        yield_now().await;
        assert_eq!(
            actors.len(),
            0,
            "control queries must not keep an idle actor alive past idle_timeout"
        );
        assert!(actors.shutdown(Duration::from_secs(1)).await);
    }
}
