//! Local ownership, sharded bounded admission, priority mailboxes, scheduled worker pool,
//! lifecycle hooks, supervision, lock-free health probing, and live actor inspection.

use std::any::Any;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::error;
use std::fmt;
use std::future::{Future, pending, poll_fn, ready};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
#[cfg(feature = "telegram")]
use relega_core::album::{
    AlbumBuffer, AlbumConfig, AlbumKey, AlbumSender, AlbumShutdown, AlbumTimer, IncomingAlbum,
};
use relega_core::bot::{Change, DefaultEvent, Outcome, Program};
use relega_core::metadata::{PluginMeta, ProgramTopology};
use relega_core::middleware::{CatchUnwind, PanicInfo};
use relega_core::scene::Scene;
use relega_core::scope::TurnScope;
#[cfg(feature = "telegram")]
use relega_core::update::Initiator;
use relega_core::wait::{
    ActiveWait, WaitAttemptId, WaitSettlement, WaitSlot, WaitStepKind, run_turn_with_wait_in_scope,
};
#[cfg(feature = "telegram")]
use relega_telegram_client::model::{BotFullInfo, Update};
#[cfg(feature = "telegram")]
use relega_telegram_client::update_info::UpdateKind;
use rustc_hash::{FxHashMap, FxHasher};
#[cfg(feature = "telegram")]
use serde_json::{from_value, json};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Notify, Semaphore, oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle, yield_now};
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tracing::{Instrument as _, error, info_span, warn};

use crate::budget::{BudgetPermit, InFlightBudget};
#[cfg(feature = "telegram")]
use crate::draft::{DraftRegistry, DraftStopDispatch};
use crate::inspector::{
    ActorInspection, ActorTelemetry, AdminStateError, FlightRecorder, QuarantinedActor,
    RegistrySummary, RouteHeatmap, RouteMetricSnapshot, StageCount, TapHub, TapLimits,
    TapSubscription, TurnRecord, now_epoch_ms,
};
use crate::lifecycle::{
    ActorLifecycle, ActorTimers, AskError, AskFn, AskFuture, CommitMode, DEFAULT_MAX_HOP_DEPTH,
    NoopLifecycle, PanicPolicy, SelfHandle, TellFn, TimerDirective,
};
use crate::mailbox::{
    DrainOutcome, Mailbox, OverflowPolicy, OverflowPolicyKind, Priority, PushOutcome,
};
use crate::scheduler::{PendingTurnSet, WorkerScheduler};
use crate::system::DynActors;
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

const SHARD_COUNT: usize = 32;
const ACTOR_BATCH_LIMIT: usize = 16;
const WORKER_YIELD_BUDGET: usize = 32;
const COOPERATIVE_ABORT_GRACE: Duration = Duration::from_millis(50);

const PHASE_RUNNING: u8 = 0;
const PHASE_DRAINING: u8 = 1;
const PHASE_STOPPED: u8 = 2;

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
    #[cfg(feature = "telegram")]
    /// Pipelined durable polling requires configuring durable or cluster ingress.
    #[error("durable pipelined polling requires durable_ingress or cluster_ingress")]
    DurablePipelinedRequiresIngress,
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
    /// Actor-to-actor dispatch exceeded the configured `max_hop_depth`.
    #[error("actor-to-actor hop depth limit exceeded")]
    HopLimit,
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
    /// The write-through `on_commit` lifecycle hook rejected the state change.
    #[error("commit hook failed: {0}")]
    CommitHook(E),
    /// The handler future was dropped before it returned.
    #[error("handler timed out")]
    Timeout,
    /// The turn panicked and was caught by supervision.
    #[error("handler panicked: {0}")]
    Panicked(PanicInfo),
    /// The owner stopped, was aborted, dropped the turn on overflow, or failed to start.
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

type ResultOf<E, Out = ()> = Result<Outcome<Out>, TurnError<E>>;
type EarlyFilterFn<P, M> = Arc<dyn Fn(&M, &P, &mut TurnScope) -> EarlyAction + Send + Sync>;
type PriorityFn<M> = Arc<dyn Fn(&M) -> Priority + Send + Sync>;
type StageFn<S> = Arc<dyn Fn(&S) -> Option<String> + Send + Sync>;
type ShutdownFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
type ShutdownHookFn = Box<dyn FnOnce() -> ShutdownFuture + Send>;
type ShutdownHook = Mutex<Option<ShutdownHookFn>>;
type UnfinishedHook<M> = Arc<dyn Fn(Unfinished<M>) + Send + Sync>;

enum TicketInner<E, Out> {
    Pending(oneshot::Receiver<ResultOf<E, Out>>),
    UnmatchedReady,
    Consumed,
}

/// Completion of one admitted turn. Dropping this handle only stops observing it.
#[must_use = "await the ticket to observe the turn, or explicitly drop it for fire-and-forget"]
pub struct Ticket<E, Out = ()>(TicketInner<E, Out>);

impl<E, Out> Ticket<E, Out> {
    #[inline]
    pub(crate) const fn from_receiver(rx: oneshot::Receiver<ResultOf<E, Out>>) -> Self {
        Self(TicketInner::Pending(rx))
    }

    #[inline]
    const fn unmatched() -> Self {
        Self(TicketInner::UnmatchedReady)
    }
}

impl<E, Out> fmt::Debug for Ticket<E, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket").finish_non_exhaustive()
    }
}

impl<E, Out> Future for Ticket<E, Out> {
    type Output = ResultOf<E, Out>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.0 {
            TicketInner::Pending(rx) => Pin::new(rx)
                .poll(cx)
                .map(|result| result.unwrap_or(Err(TurnError::ActorStopped))),
            TicketInner::UnmatchedReady => {
                self.0 = TicketInner::Consumed;
                Poll::Ready(Ok(Outcome::Unmatched))
            }
            TicketInner::Consumed => Poll::Ready(Err(TurnError::ActorStopped)),
        }
    }
}

/// A session factory runs once per actor lifetime, outside shard locks.
pub trait Initialize<K, S, E>: Send + Sync {
    /// Optional synchronous fast-path avoiding async future polling and init timers.
    fn try_initialize_sync(&self, _key: &K) -> Option<Result<S, E>> {
        None
    }

    /// Load the initial session for a key asynchronously.
    fn initialize(&self, key: K) -> impl Future<Output = Result<S, E>> + Send;
}

#[doc(hidden)]
pub struct Fresh<I>(I);

impl<I: Fn() -> S + Send + Sync, K: Send, S: Send, E: Send> Initialize<K, S, E> for Fresh<I> {
    fn try_initialize_sync(&self, _: &K) -> Option<Result<S, E>> {
        Some(Ok((self.0)()))
    }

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
    worker_pool_size: Option<usize>,
    init: Duration,
    idle: Option<Duration>,
    turn: Option<Duration>,
    slow_turn: Option<Duration>,
    restart: RestartBudget,
    panic_policy: PanicPolicy,
    commit_mode: CommitMode,
    max_hop_depth: u16,
    flight_recorder_capacity: usize,
    route_heatmap: bool,
    track_routes: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            mailbox: 32,
            in_flight: 100,
            actors: 10_000,
            worker_pool_size: None,
            init: Duration::from_secs(10),
            idle: Some(Duration::from_mins(30)),
            turn: None,
            slow_turn: None,
            restart: RestartBudget::default(),
            panic_policy: PanicPolicy::KeepState,
            commit_mode: CommitMode::WriteThrough,
            max_hop_depth: DEFAULT_MAX_HOP_DEPTH,
            flight_recorder_capacity: 0,
            route_heatmap: false,
            track_routes: false,
        }
    }
}

fn default_worker_pool_size() -> usize {
    thread::available_parallelism()
        .map_or(2, NonZeroUsize::get)
        .saturating_mul(2)
        .clamp(4, 64)
}

#[cfg(feature = "telegram")]
type DefaultKey = fn(&Update) -> Option<SessionKey>;
#[cfg(not(feature = "telegram"))]
type DefaultKey = ();

/// Configure a registry before opening it for input. No task is created until
/// the first event for a key is accepted.
#[must_use]
pub struct Registry<P, I, R = DefaultKey, M = DefaultEvent, Out = (), L = NoopLifecycle> {
    program: P,
    init: I,
    route: R,
    lifecycle: L,
    limits: Limits,
    overflow: OverflowPolicy<M>,
    priority_fn: Option<PriorityFn<M>>,
    stage_fn: Option<Arc<dyn Any + Send + Sync>>,
    early_filters: Vec<EarlyFilterFn<P, M>>,
    extra_meta: PluginMeta,
    #[cfg(feature = "telegram")]
    media_groups: Option<AlbumConfig>,
    on_shutdown: ShutdownHook,
    on_unfinished: Option<UnfinishedHook<M>>,
    marker: PhantomData<fn(&M) -> Out>,
}

#[cfg(feature = "telegram")]
impl<P, I> Registry<P, Fresh<I>, DefaultKey, Update, (), NoopLifecycle> {
    /// Start a Telegram session for each chat and sender using a nonblocking factory.
    pub fn new(program: P, create: I) -> Self {
        Self::keyed(program, create, by_chat_and_sender)
    }
}

#[cfg(feature = "telegram")]
impl<P, I> Registry<P, Loader<I>, DefaultKey, Update, (), NoopLifecycle> {
    /// Load a Telegram session asynchronously by key.
    pub fn with_loader(program: P, load: I) -> Self {
        Self::keyed_with_loader(program, load, by_chat_and_sender)
    }
}

impl<P, I, R, M, Out> Registry<P, Fresh<I>, R, M, Out, NoopLifecycle> {
    /// Route application events to sessions initialized by a nonblocking factory.
    /// Returning `None` from the selector rejects the event without starting an actor.
    pub fn keyed<K>(program: P, create: I, route: R) -> Self
    where
        R: Fn(&M) -> Option<K>,
    {
        Self::build(program, Fresh(create), route, NoopLifecycle)
    }
}

impl<P, I, R, M, Out> Registry<P, Loader<I>, R, M, Out, NoopLifecycle> {
    /// Route application events to sessions loaded by `|key| async move { ... }`.
    /// The loader returns `Result<Session, Error>` once per actor lifetime.
    pub fn keyed_with_loader<K>(program: P, load: I, route: R) -> Self
    where
        R: Fn(&M) -> Option<K>,
    {
        Self::build(program, Loader(load), route, NoopLifecycle)
    }
}

impl<P, I, R, M, Out> Registry<P, I, R, M, Out, NoopLifecycle> {
    /// Route application events to sessions initialized by a custom [`Initialize`] implementation.
    pub fn keyed_with_init<K>(program: P, init: I, route: R) -> Self
    where
        R: Fn(&M) -> Option<K>,
    {
        Self::build(program, init, route, NoopLifecycle)
    }
}

impl<P, I, R, M, Out, L> Registry<P, I, R, M, Out, L> {
    fn build(program: P, init: I, route: R, lifecycle: L) -> Self {
        Self {
            program,
            init,
            route,
            lifecycle,
            limits: Limits::default(),
            overflow: OverflowPolicy::Reject,
            priority_fn: None,
            stage_fn: None,
            early_filters: Vec::new(),
            extra_meta: PluginMeta::empty(),
            #[cfg(feature = "telegram")]
            media_groups: None,
            on_shutdown: Mutex::new(None),
            on_unfinished: None,
            marker: PhantomData,
        }
    }

    /// Select a user, chat, topic or application-defined session key.
    pub fn session_key<F, K>(self, route: F) -> Registry<P, I, F, M, Out, L>
    where
        F: Fn(&M) -> Option<K>,
    {
        Registry {
            program: self.program,
            init: self.init,
            route,
            lifecycle: self.lifecycle,
            limits: self.limits,
            overflow: self.overflow,
            priority_fn: self.priority_fn,
            stage_fn: self.stage_fn,
            early_filters: self.early_filters,
            extra_meta: self.extra_meta,
            #[cfg(feature = "telegram")]
            media_groups: self.media_groups,
            on_shutdown: self.on_shutdown,
            on_unfinished: self.on_unfinished,
            marker: PhantomData,
        }
    }

    /// Attach async lifecycle and passivation hooks (`on_commit`, `on_evict`, `on_stop`, `on_panic`).
    pub fn lifecycle<NL>(self, lifecycle: NL) -> Registry<P, I, R, M, Out, NL> {
        Registry {
            program: self.program,
            init: self.init,
            route: self.route,
            lifecycle,
            limits: self.limits,
            overflow: self.overflow,
            priority_fn: self.priority_fn,
            stage_fn: self.stage_fn,
            early_filters: self.early_filters,
            extra_meta: self.extra_meta,
            #[cfg(feature = "telegram")]
            media_groups: self.media_groups,
            on_shutdown: self.on_shutdown,
            on_unfinished: self.on_unfinished,
            marker: PhantomData,
        }
    }

    /// Choose how [`ActorLifecycle::on_commit`] errors interact with in-memory state.
    pub const fn commit_mode(mut self, mode: CommitMode) -> Self {
        self.limits.commit_mode = mode;
        self
    }

    /// Choose how supervision reacts when a turn panics.
    pub const fn panic_policy(mut self, policy: PanicPolicy) -> Self {
        self.limits.panic_policy = policy;
        self
    }

    /// Configure the overflow policy applied when a key's mailbox is full.
    pub fn overflow_policy(mut self, policy: OverflowPolicy<M>) -> Self {
        self.overflow = policy;
        self
    }

    /// Register a declarative priority classifier for incoming events.
    pub fn priority<F>(mut self, classify: F) -> Self
    where
        F: Fn(&M) -> Priority + Send + Sync + 'static,
    {
        self.priority_fn = Some(Arc::new(classify));
        self
    }

    /// Extract a diagnostic stage name from session `S` for live stage funnels and Flight Recorder.
    pub fn stage_projector<S, F>(mut self, project: F) -> Self
    where
        S: Send + Sync + 'static,
        F: Fn(&S) -> Option<String> + Send + Sync + 'static,
    {
        let boxed: StageFn<S> = Arc::new(project);
        self.stage_fn = Some(Arc::new(boxed));
        self
    }

    /// Automatically project `Scene::stage_name()` for live stage funnels and Flight Recorder.
    pub fn track_scene_stage<S>(self) -> Self
    where
        S: Scene + Send + Sync + 'static,
    {
        self.stage_projector::<S, _>(|session| {
            let name = session.stage_name();
            (!name.is_empty()).then(|| name.to_owned())
        })
    }

    /// Register a pre-actor early filter invoked before spawning an actor or loading a session.
    pub fn early_filter<S, E, D, F>(mut self, filter: F) -> Self
    where
        P: Program<S, E, D, M, Out>,
        F: Fn(&M, &D, &mut TurnScope) -> EarlyAction + Send + Sync + 'static,
    {
        self.early_filters
            .push(Arc::new(move |event, program, scope| {
                filter(event, program.dependencies(), scope)
            }));
        self
    }

    /// Enable opt-in inbound Telegram media-group (`album`) assembly.
    #[cfg(feature = "telegram")]
    pub const fn media_groups(mut self, config: AlbumConfig) -> Self {
        self.media_groups = Some(config);
        self
    }

    /// Hook a [`DraftRegistry`] into pre-actor ingress so `stopped_message_generation`
    /// updates immediately cancel active drafts before entering actor mailboxes.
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

    /// Maximum live sessions resident in memory. Idle actors hold zero Tokio tasks. Default 10,000.
    pub const fn max_actors(mut self, count: usize) -> Self {
        self.limits.actors = count;
        self
    }

    /// Number of shared worker-pool tasks multiplexing actor slices (`1..=256`).
    /// Defaults to `(available_parallelism * 2).clamp(4, 64)`.
    pub const fn worker_pool_size(mut self, count: usize) -> Self {
        self.limits.worker_pool_size = Some(count);
        self
    }

    /// Time allowed for the session factory. Default ten seconds.
    pub const fn init_timeout(mut self, delay: Duration) -> Self {
        self.limits.init = delay;
        self
    }

    /// Evict inactive sessions (invoking `on_evict` and releasing `S`) after this delay.
    /// Default 30 minutes, `None` disables eviction.
    pub const fn idle_timeout(mut self, delay: Option<Duration>) -> Self {
        self.limits.idle = delay;
        self
    }

    /// Limit a handler's execution time. Disabled by default.
    pub const fn turn_timeout(mut self, delay: Duration) -> Self {
        self.limits.turn = Some(delay);
        self
    }

    /// Emit a soft [`RuntimeEvent::TurnSlow`] warning if a turn runs longer than `delay`
    /// without cancelling the turn.
    pub const fn slow_turn_threshold(mut self, delay: Duration) -> Self {
        self.limits.slow_turn = Some(delay);
        self
    }

    /// Limit per-key crash recoveries within a sliding window. Default is 3 per 60 seconds.
    pub const fn restart_budget(mut self, max_restarts: usize, window: Duration) -> Self {
        self.limits.restart = RestartBudget {
            max_restarts,
            window,
        };
        self
    }

    /// Maximum actor-to-actor dispatch hop depth (`SelfHandle::tell` / `ask`). Default 16.
    pub const fn max_hop_depth(mut self, depth: u16) -> Self {
        self.limits.max_hop_depth = depth;
        self
    }

    /// Enable an opt-in per-actor ring buffer recording the last `capacity` turns (`0` disables).
    pub const fn flight_recorder(mut self, capacity: usize) -> Self {
        self.limits.flight_recorder_capacity = capacity;
        self
    }

    /// Enable live per-route hit/error/latency heatmap aggregation.
    pub const fn route_heatmap(mut self, enabled: bool) -> Self {
        self.limits.route_heatmap = enabled;
        self
    }

    /// Force recording [`relega_core::router::RouteMatch`] and `ActorInspection::current_route`
    /// even when `route_heatmap`, `flight_recorder`, `taps`, and `DEBUG` tracing are disabled.
    pub const fn track_routes(mut self, enabled: bool) -> Self {
        self.limits.track_routes = enabled;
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
        *self.on_shutdown.lock() = Some(boxed);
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
        self.on_shutdown.lock().take()
    }

    fn notify_unfinished(&self, unfinished: Unfinished<M>) {
        if let Some(handler) = &self.on_unfinished
            && catch_unwind(AssertUnwindSafe(|| handler(unfinished))).is_err()
        {
            warn!("on_unfinished shutdown handler panicked");
        }
    }

    fn project_stage<S: 'static>(&self, session: &S) -> Option<String> {
        let raw = self.stage_fn.as_ref()?;
        let projector = raw.downcast_ref::<StageFn<S>>()?;
        projector(session)
    }

    /// Bind to the current runtime without starting any actor tasks.
    #[expect(
        clippy::too_many_lines,
        clippy::type_complexity,
        reason = "validates limits, builds sharded worker-pool state, and spawns pool workers plus sweeper"
    )]
    pub fn start<K, S, E, D>(self) -> Result<Actors<Self, K, S, E, D, M, Out>, ConfigError>
    where
        P: Program<S, E, D, M, Out> + 'static,
        I: Initialize<K, S, E> + 'static,
        R: Fn(&M) -> Option<K> + Send + Sync + 'static,
        L: ActorLifecycle<K, S, E>,
        K: Clone + Eq + Hash + Send + Sync + 'static,
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
        Out: Send + 'static,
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
        if let Some(pool_size) = limits.worker_pool_size
            && !(1..=256).contains(&pool_size)
        {
            return Err(ConfigError::Capacity("worker_pool_size"));
        }
        for (name, value) in [
            ("init_timeout", Some(limits.init)),
            ("idle_timeout", limits.idle),
            ("turn_timeout", limits.turn),
            ("slow_turn_threshold", limits.slow_turn),
            ("restart_window", Some(limits.restart.window)),
        ] {
            if value == Some(Duration::ZERO) {
                return Err(ConfigError::Timeout(name));
            }
        }
        let runtime = Handle::try_current().map_err(|_| ConfigError::MissingRuntime)?;
        let pool_size = limits
            .worker_pool_size
            .unwrap_or_else(default_worker_pool_size);
        let (force_stop, _) = watch::channel(false);
        let shards: Vec<ShardLock<K, S, E, M, Out>> = (0..SHARD_COUNT)
            .map(|_| RwLock::new(Shard::default()))
            .collect();
        let scheduler = Arc::new(WorkerScheduler::new(pool_size));
        let config = Arc::new(self);
        let shared = Arc::new(Shared {
            origin: Instant::now(),
            origin_epoch_ms: now_epoch_ms(),
            shards: shards.into_boxed_slice(),
            scheduler: Arc::clone(&scheduler),
            pool_handles: Mutex::new(Vec::with_capacity(pool_size)),
            pool_aborts: Mutex::new(Vec::with_capacity(pool_size)),
            all_retired: Notify::new(),
            active_actors: AtomicUsize::new(0),
            quarantined_keys: AtomicUsize::new(0),
            phase: AtomicU8::new(PHASE_RUNNING),
            closed: AtomicBool::new(false),
            force_stopped: AtomicBool::new(false),
            budget: InFlightBudget::new(limits.in_flight),
            shutdown: OnceLock::new(),
            force_stop,
            close: Notify::new(),
            telemetry: Arc::new(Telemetry::default()),
            heatmap: Arc::new(RouteHeatmap::new(limits.route_heatmap)),
            track_routes: AtomicBool::new(limits.track_routes),
            flight_recorder_capacity: AtomicUsize::new(limits.flight_recorder_capacity),
            taps: Arc::new(TapHub::default()),
            sweeper_stop: Notify::new(),
            sweeper_abort: OnceLock::new(),
            #[cfg(feature = "telegram")]
            intake: Mutex::new(IntakeMode::None),
            #[cfg(feature = "telegram")]
            has_bot_info: AtomicBool::new(false),
            #[cfg(feature = "telegram")]
            bot_info: RwLock::new(None),
        });

        let actors = Actors {
            runtime: runtime.clone(),
            config: Arc::clone(&config),
            shared: Arc::clone(&shared),
            dependencies: PhantomData,
        };

        // Spawn the fixed-size scheduled worker pool holding only Weak<Shared> + Arc<WorkerScheduler>.
        {
            let mut handles = shared.pool_handles.lock();
            let mut aborts = shared.pool_aborts.lock();
            for worker_idx in 0..pool_size {
                scheduler.worker_started();
                let weak_shared = Arc::downgrade(&shared);
                let worker_sched = Arc::clone(&scheduler);
                let worker_config = Arc::clone(&config);
                let worker_rt = runtime.clone();
                let join = runtime.spawn(async move {
                    run_pool_worker(
                        worker_idx,
                        worker_sched,
                        weak_shared,
                        worker_config,
                        worker_rt,
                    )
                    .await;
                });
                aborts.push(join.abort_handle());
                handles.push(join);
            }
        }

        // Spawn one shared background sweeper holding only a Weak<Shared> so dropping all
        // Actors handles terminates it cleanly without reference cycles.
        let sweep_interval = compute_sweep_interval(limits.idle, limits.restart.window);
        let weak_shared = Arc::downgrade(&shared);
        let sweeper_config = Arc::clone(&config);
        let sweeper_handle = runtime.spawn(async move {
            run_background_sweeper(weak_shared, sweeper_config, sweep_interval).await;
        });
        let _ = shared.sweeper_abort.set(sweeper_handle.abort_handle());

        Ok(actors)
    }
}

fn compute_sweep_interval(idle: Option<Duration>, restart_window: Duration) -> Duration {
    let mut base = restart_window;
    if let Some(d) = idle {
        base = base.min(d);
    }
    (base / 10).clamp(Duration::from_millis(5), Duration::from_secs(5))
}

/// Cheaply cloned entry point for dispatch, typed `ask`, health probing, telemetry,
/// inspection, and polling/webhook intake.
pub struct Actors<C, K, S, E, D, M = DefaultEvent, Out = ()> {
    runtime: Handle,
    config: Arc<C>,
    shared: Arc<Shared<K, S, E, M, Out>>,
    dependencies: PhantomData<fn() -> D>,
}

impl<C, K, S, E, D, M, Out> Clone for Actors<C, K, S, E, D, M, Out> {
    fn clone(&self) -> Self {
        Self {
            runtime: self.runtime.clone(),
            config: Arc::clone(&self.config),
            shared: Arc::clone(&self.shared),
            dependencies: PhantomData,
        }
    }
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

    fn remaining_ms(self, now: Instant) -> Option<u64> {
        match self {
            Self::Until(until) => Some(
                u64::try_from(until.saturating_duration_since(now).as_millis()).unwrap_or(u64::MAX),
            ),
            Self::Forever => None,
        }
    }
}

struct PassivationGate {
    done: AtomicBool,
    notify: Notify,
}

impl PassivationGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: AtomicBool::new(false),
            notify: Notify::new(),
        })
    }

    fn mark_done(&self) {
        self.done.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.done.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }
}

type SlotArc<K, S, E, M, Out> = Arc<ActorSlot<K, S, E, M, Out>>;
type ShardLock<K, S, E, M, Out> = RwLock<Shard<K, S, E, M, Out>>;
type ShardTable<K, S, E, M, Out> = Box<[ShardLock<K, S, E, M, Out>]>;
type SlotLookup<K, S, E, M, Out> = Result<Option<SlotArc<K, S, E, M, Out>>, RejectReason>;
type ActorMailbox<S, E, M, Out> = Mailbox<Command<S, E, M, Out>, ControlCommand<S, E, M>>;
type ScopeSeederFn = Arc<dyn Fn(&TurnScope) + Send + Sync>;
type SharedScheduler<K, S, E, M, Out> = WorkerScheduler<SlotArc<K, S, E, M, Out>>;
type PreparedTurn<S, E, M, Out> = (Command<S, E, M, Out>, Option<Ticket<E, Out>>);
type AdmitParts<E, Out> = (Option<Ticket<E, Out>>, Option<RuntimeEvent>);
type RegistryActors<P, I, R, L, K, S, E, D, M, Out> =
    Actors<Registry<P, I, R, M, Out, L>, K, S, E, D, M, Out>;

struct Shared<K, S, E, M, Out> {
    origin: Instant,
    origin_epoch_ms: u64,
    shards: ShardTable<K, S, E, M, Out>,
    scheduler: Arc<SharedScheduler<K, S, E, M, Out>>,
    pool_handles: Mutex<Vec<JoinHandle<()>>>,
    pool_aborts: Mutex<Vec<AbortHandle>>,
    all_retired: Notify,
    active_actors: AtomicUsize,
    quarantined_keys: AtomicUsize,
    phase: AtomicU8,
    closed: AtomicBool,
    force_stopped: AtomicBool,
    shutdown: OnceLock<watch::Receiver<Option<bool>>>,
    force_stop: watch::Sender<bool>,
    close: Notify,
    budget: Arc<InFlightBudget>,
    telemetry: Arc<Telemetry>,
    heatmap: Arc<RouteHeatmap>,
    track_routes: AtomicBool,
    flight_recorder_capacity: AtomicUsize,
    taps: Arc<TapHub<K>>,
    sweeper_stop: Notify,
    sweeper_abort: OnceLock<AbortHandle>,
    #[cfg(feature = "telegram")]
    intake: Mutex<IntakeMode>,
    #[cfg(feature = "telegram")]
    has_bot_info: AtomicBool,
    #[cfg(feature = "telegram")]
    bot_info: RwLock<Option<BotFullInfo>>,
}

impl<K, S, E, M, Out> Drop for Shared<K, S, E, M, Out> {
    fn drop(&mut self) {
        self.scheduler.close();
        if let Some(handle) = self.sweeper_abort.get() {
            handle.abort();
        }
        for abort in self.pool_aborts.lock().drain(..) {
            abort.abort();
        }
    }
}

struct Shard<K, S, E, M, Out> {
    entries: FxHashMap<K, SlotState<K, S, E, M, Out>>,
    restarts: FxHashMap<K, VecDeque<Instant>>,
    quarantined: FxHashMap<K, QuarantineUntil>,
}

impl<K, S, E, M, Out> Default for Shard<K, S, E, M, Out> {
    fn default() -> Self {
        Self {
            entries: FxHashMap::default(),
            restarts: FxHashMap::default(),
            quarantined: FxHashMap::default(),
        }
    }
}

enum SlotState<K, S, E, M, Out> {
    Active(Arc<ActorSlot<K, S, E, M, Out>>),
    Passivating(Arc<PassivationGate>),
}

enum ActorInitState<S, E, M, Out> {
    Pending {
        first: Option<Command<S, E, M, Out>>,
        wait_evict: Option<Arc<PassivationGate>>,
    },
    Ready(ActorState<S>),
}

#[cfg(feature = "telegram")]
struct ArmedAlbumTimer {
    due: Instant,
    key: AlbumKey,
    generation: u64,
    handle: JoinHandle<()>,
}

#[cfg(feature = "telegram")]
impl Drop for ArmedAlbumTimer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

struct ActorRuntimeState<S, E, M, Out> {
    init: ActorInitState<S, E, M, Out>,
    timers: Option<Box<KeyedTimers>>,
    #[cfg(feature = "telegram")]
    album_state: Option<Box<ActorAlbumState>>,
    #[cfg(feature = "telegram")]
    album_timer: Option<ArmedAlbumTimer>,
    scope_seeder: Option<ScopeSeederFn>,
}

/// Compact per-actor runtime slot unifying key, scheduling latch, mailbox, latest committed
/// session snapshot, inline telemetry, and idle actor runtime state in one heap allocation.
struct ActorSlot<K, S, E, M, Out> {
    key: K,
    shard_idx: usize,
    scheduled: AtomicBool,
    mailbox: ActorMailbox<S, E, M, Out>,
    latest_session: RwLock<Option<Arc<S>>>,
    telemetry: ActorTelemetry,
    runtime_state: Mutex<Option<ActorRuntimeState<S, E, M, Out>>>,
}

impl<K: Hash, S, E, M, Out> Shared<K, S, E, M, Out> {
    #[inline]
    fn shard_index(key: &K) -> usize {
        let mut hasher = FxHasher::default();
        key.hash(&mut hasher);
        usize::try_from(hasher.finish()).unwrap_or(0) & (SHARD_COUNT - 1)
    }

    #[inline]
    fn shard(&self, key: &K) -> &ShardLock<K, S, E, M, Out> {
        &self.shards[Self::shard_index(key)]
    }

    #[inline]
    fn schedule_slot(&self, slot: &SlotArc<K, S, E, M, Out>) {
        if !slot.scheduled.swap(true, Ordering::SeqCst) {
            self.scheduler.push(Arc::clone(slot), slot.shard_idx);
        }
    }

    #[inline]
    fn decrement_active(&self) -> usize {
        let next = self
            .active_actors
            .fetch_sub(1, Ordering::AcqRel)
            .saturating_sub(1);
        if next == 0 {
            self.all_retired.notify_waiters();
        }
        next
    }

    async fn wait_all_retired(&self) {
        loop {
            let mut notified = pin!(self.all_retired.notified());
            notified.as_mut().enable();
            if self.active_actors.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }

    #[inline]
    fn in_flight(&self) -> usize {
        self.budget.in_flight()
    }

    #[inline]
    fn total_sessions(&self) -> usize {
        self.active_actors.load(Ordering::Acquire)
    }

    #[inline]
    fn notify_changed(&self) {
        self.budget.notify_changed();
    }

    #[inline]
    fn mono_ms_at(&self, now: Instant) -> u64 {
        u64::try_from(now.saturating_duration_since(self.origin).as_millis()).unwrap_or(u64::MAX)
    }

    #[inline]
    fn epoch_ms_at(&self, now: Instant) -> u64 {
        self.origin_epoch_ms.saturating_add(self.mono_ms_at(now))
    }
}

struct TurnPayload<E, M, Out> {
    update: M,
    scope: TurnScope,
    reply: Option<oneshot::Sender<ResultOf<E, Out>>>,
    permit: BudgetPermit,
    enqueued_at: Instant,
    injected: bool,
}

enum Command<S, E, M, Out> {
    Turn(Box<TurnPayload<E, M, Out>>),
    Read(fn(&S) -> S, oneshot::Sender<S>),
}

enum ControlCommand<S, E, M> {
    CancelWait(oneshot::Sender<bool>),
    CancelWaitAttempt(WaitAttemptId, oneshot::Sender<bool>),
    ActiveWait(oneshot::Sender<Option<WaitAttemptId>>),
    WaitTimeout(WaitAttemptId),
    IdleEvict,
    #[cfg(feature = "telegram")]
    AlbumFlush(AlbumTimer),
    Timer(TimerDirective<M>),
    TimerFired {
        key: String,
        generation: u64,
        event: Box<M>,
        priority: Priority,
    },
    AdminEvict(oneshot::Sender<bool>),
    AdminPatchState {
        expected_revision: Option<u64>,
        next_state: S,
        reply: oneshot::Sender<Result<u64, AdminStateError<E>>>,
    },
    AdminResetState {
        expected_revision: Option<u64>,
        reply: oneshot::Sender<Result<u64, AdminStateError<E>>>,
    },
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

struct Lease<K: Eq + Hash + Clone, S, E, M, Out> {
    key: K,
    slot: Arc<ActorSlot<K, S, E, M, Out>>,
    shared: Weak<Shared<K, S, E, M, Out>>,
    retired: bool,
}

impl<K: Eq + Hash + Clone, S, E, M, Out> Lease<K, S, E, M, Out> {
    #[inline]
    fn disarm(&mut self) {
        self.retired = true;
    }

    fn begin_passivation(&mut self, check_idle: bool) -> Option<Arc<PassivationGate>> {
        if self.retired {
            return None;
        }
        let Some(shared) = self.shared.upgrade() else {
            self.retired = true;
            return None;
        };
        let mut table = shared.shard(&self.key).write();
        let Some(SlotState::Active(entry)) = table.entries.get(&self.key) else {
            return None;
        };
        if !Arc::ptr_eq(entry, &self.slot) {
            return None;
        }
        if check_idle && !entry.mailbox.is_empty() {
            return None;
        }
        entry.mailbox.close();
        let gate = PassivationGate::new();
        table
            .entries
            .insert(self.key.clone(), SlotState::Passivating(Arc::clone(&gate)));
        Some(gate)
    }

    fn finish_passivation(&mut self, gate: &Arc<PassivationGate>, reason: ActorExitReason) {
        if self.retired {
            gate.mark_done();
            return;
        }
        if let Some(shared) = self.shared.upgrade() {
            let active = {
                let mut table = shared.shard(&self.key).write();
                if let Some(SlotState::Passivating(existing)) = table.entries.get(&self.key)
                    && Arc::ptr_eq(existing, gate)
                {
                    table.entries.remove(&self.key);
                }
                shared.notify_changed();
                shared.decrement_active()
            };
            gate.mark_done();
            shared.telemetry.emit(&RuntimeEvent::ActorExited {
                reason,
                active_actors: active,
            });
        } else {
            gate.mark_done();
        }
        self.retired = true;
    }

    fn retire_with(&mut self, idle: bool, reason: ActorExitReason) -> bool {
        if self.retired {
            return true;
        }
        let Some(shared) = self.shared.upgrade() else {
            self.retired = true;
            return true;
        };
        let active_actors = {
            let mut table = shared.shard(&self.key).write();
            if let Some(SlotState::Active(entry)) = table.entries.get(&self.key)
                && Arc::ptr_eq(entry, &self.slot)
            {
                if idle && !entry.mailbox.is_empty() {
                    return false;
                }
                entry.mailbox.close();
                table.entries.remove(&self.key);
                shared.notify_changed();
                shared.decrement_active()
            } else {
                shared.active_actors.load(Ordering::Acquire)
            }
        };
        self.retired = true;
        shared.telemetry.emit(&RuntimeEvent::ActorExited {
            reason,
            active_actors,
        });
        true
    }

    fn record_crash(&mut self, budget: RestartBudget, policy: PanicPolicy) -> CrashDecision {
        let now = Instant::now();
        let Some(shared) = self.shared.upgrade() else {
            self.retired = true;
            return CrashDecision::Quarantined {
                restarts_in_window: 1,
                active_actors: 0,
            };
        };
        let mut table = shared.shard(&self.key).write();
        let history = table.restarts.entry(self.key.clone()).or_default();
        while let Some(&oldest) = history.front() {
            if now.saturating_duration_since(oldest) >= budget.window {
                history.pop_front();
            } else {
                break;
            }
        }
        history.push_back(now);
        let restarts_in_window = history.len();
        let should_quarantine = matches!(policy, PanicPolicy::QuarantineImmediately)
            || restarts_in_window > budget.max_restarts;
        if should_quarantine {
            let inserted = table
                .quarantined
                .insert(
                    self.key.clone(),
                    QuarantineUntil::from_window(now, budget.window),
                )
                .is_none();
            if inserted {
                shared.quarantined_keys.fetch_add(1, Ordering::AcqRel);
            }
            let active = if let Some(SlotState::Active(entry)) = table.entries.get(&self.key)
                && Arc::ptr_eq(entry, &self.slot)
            {
                entry.mailbox.close();
                table.entries.remove(&self.key);
                shared.notify_changed();
                shared.decrement_active()
            } else {
                shared.active_actors.load(Ordering::Acquire)
            };
            self.retired = true;
            CrashDecision::Quarantined {
                restarts_in_window,
                active_actors: active,
            }
        } else {
            CrashDecision::Recover { restarts_in_window }
        }
    }
}

impl<K: Eq + Hash + Clone, S, E, M, Out> Drop for Lease<K, S, E, M, Out> {
    fn drop(&mut self) {
        if !self.retired {
            let reason = self
                .shared
                .upgrade()
                .map_or(ActorExitReason::Shutdown, |shared| {
                    if shared.closed.load(Ordering::Acquire) {
                        ActorExitReason::Shutdown
                    } else {
                        ActorExitReason::ChannelClosed
                    }
                });
            self.retire_with(false, reason);
        }
    }
}

impl<P, I, R, L, K, S, E, D, M, Out> Actors<Registry<P, I, R, M, Out, L>, K, S, E, D, M, Out>
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    /// Number of live owners, including initializing actors.
    #[inline]
    pub fn len(&self) -> usize {
        self.shared.total_sessions()
    }

    /// Number of currently live actors resident in memory.
    #[inline]
    pub fn active_len(&self) -> usize {
        self.shared.active_actors.load(Ordering::Acquire)
    }

    /// Whether there are no live owners.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of live pool worker tasks currently running for this registry (`0` after shutdown).
    #[inline]
    pub fn worker_tasks(&self) -> usize {
        self.shared.scheduler.alive_workers()
    }

    /// Total admitted events, including queued turns and those awaiting initialization.
    #[inline]
    pub fn in_flight(&self) -> usize {
        self.shared.in_flight()
    }

    /// Number of free admission slots across all keys.
    #[inline]
    pub fn available(&self) -> usize {
        self.shared.budget.available()
    }

    /// Whether intake has ended.
    #[inline]
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    /// Register a custom sink for structured [`RuntimeEvent`] observations.
    pub fn add_sink(&self, sink: impl TelemetrySink) -> SinkId {
        self.shared.telemetry.add_sink(sink)
    }

    /// Detach a previously registered telemetry sink. Returns `true` if removed.
    pub fn remove_sink(&self, id: SinkId) -> bool {
        self.shared.telemetry.remove_sink(id)
    }

    /// Lock-free health probe against the registry.
    pub fn health(
        &self,
        _probe_timeout: Duration,
    ) -> impl Future<Output = HealthReport> + Send + 'static {
        let limit = self.config.limits.in_flight;
        let max_actors = self.config.limits.actors;
        let sessions = self.len();
        let in_flight = self.in_flight();
        let phase = self.shared.phase.load(Ordering::Acquire);
        let status = match phase {
            PHASE_STOPPED => HealthStatus::Unavailable,
            PHASE_DRAINING => HealthStatus::Draining,
            _ if in_flight >= limit || sessions >= max_actors => HealthStatus::Overloaded,
            _ => HealthStatus::Healthy,
        };
        ready(HealthReport {
            status,
            sessions,
            in_flight,
            limit,
        })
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

    /// Static declaration-order route topology collected from the installed [`Program`].
    #[must_use]
    pub fn describe_routes(&self) -> ProgramTopology {
        self.config.program.describe_routes()
    }

    /// Enable live route heatmap aggregation at runtime.
    pub fn enable_route_heatmap(&self) {
        self.shared.heatmap.enable();
    }

    /// Enable explicit route-match diagnostic recording at runtime.
    pub fn enable_route_tracking(&self) {
        self.shared.track_routes.store(true, Ordering::Release);
    }

    #[inline]
    fn needs_route_tracking(&self) -> bool {
        self.shared.track_routes.load(Ordering::Relaxed)
            || self.shared.heatmap.is_enabled()
            || self.shared.flight_recorder_capacity.load(Ordering::Relaxed) > 0
            || self.shared.taps.has_active_taps()
            || self.config.limits.slow_turn.is_some()
            || tracing::enabled!(tracing::Level::DEBUG)
    }

    /// Snapshot live hit/error/latency metrics per matched route path.
    #[must_use]
    pub fn route_heatmap(&self) -> Vec<RouteMetricSnapshot> {
        self.shared.heatmap.snapshot()
    }

    /// Enable per-actor flight recording for both currently live and newly spawned actors (`0` disables for future actors).
    pub fn enable_flight_recorder(&self, capacity: usize) {
        self.shared
            .flight_recorder_capacity
            .store(capacity, Ordering::Release);
        if capacity > 0 {
            for shard_lock in &self.shared.shards {
                let shard = shard_lock.read();
                for slot in shard.entries.values() {
                    if let SlotState::Active(entry) = slot {
                        entry.telemetry.enable_recorder(capacity);
                    }
                }
            }
        }
    }

    /// Compute the configured key without creating an actor.
    pub fn key(&self, update: &M) -> Option<K> {
        (self.config.route)(update)
    }

    /// Seed the bot's [`BotFullInfo`] (from `getMe`) so every incoming turn automatically
    /// exposes it in [`TurnScope`] for `@bot_username` command filtering.
    #[cfg(feature = "telegram")]
    pub fn set_bot_info(&self, info: BotFullInfo) {
        *self.shared.bot_info.write() = Some(info);
        self.shared.has_bot_info.store(true, Ordering::Release);
    }

    /// Return the currently seeded [`BotFullInfo`], if any.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn bot_info(&self) -> Option<BotFullInfo> {
        if !self.shared.has_bot_info.load(Ordering::Acquire) {
            return None;
        }
        self.shared.bot_info.read().clone()
    }

    pub(crate) fn run_early_filters(&self, update: &M) -> Option<TurnScope> {
        let mut scope = TurnScope::with_route_tracking(self.needs_route_tracking());
        #[cfg(feature = "telegram")]
        if self.shared.has_bot_info.load(Ordering::Acquire)
            && let Some(info) = self.shared.bot_info.read().clone()
        {
            scope.insert(info);
        }
        for filter in &self.config.early_filters {
            if filter(update, &self.config.program, &mut scope) == EarlyAction::Stop {
                return None;
            }
        }
        Some(scope)
    }

    fn classify_priority(&self, update: &M) -> Priority {
        self.config
            .priority_fn
            .as_ref()
            .map_or(Priority::Normal, |f| f(update))
    }

    /// Admit without waiting for another handler or for any queue to drain.
    pub fn try_dispatch(&self, update: M) -> Result<Ticket<E, Out>, Rejected<M>> {
        let priority = self.classify_priority(&update);
        self.try_dispatch_with_priority(update, priority)
    }

    /// Admit with an explicit scheduling [`Priority`].
    pub fn try_dispatch_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> Result<Ticket<E, Out>, Rejected<M>> {
        if self.is_closed() {
            self.emit_rejection(RejectReason::Closed);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Closed,
            });
        }
        let Some(scope) = self.run_early_filters(&update) else {
            return Ok(Ticket::unmatched());
        };
        let Some(key) = self.key(&update) else {
            self.emit_rejection(RejectReason::NoKey);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::NoKey,
            });
        };
        self.admit_inner(key, update, scope, priority, true, false)
            .map(|ticket| ticket.expect("ticket requested"))
    }

    /// Fire-and-forget dispatch avoiding `oneshot` channel allocation.
    pub fn try_tell(&self, update: M) -> Result<(), Rejected<M>> {
        let priority = self.classify_priority(&update);
        self.try_tell_with_priority(update, priority)
    }

    /// Fire-and-forget dispatch with an explicit [`Priority`].
    pub fn try_tell_with_priority(&self, update: M, priority: Priority) -> Result<(), Rejected<M>> {
        if self.is_closed() {
            self.emit_rejection(RejectReason::Closed);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Closed,
            });
        }
        let Some(scope) = self.run_early_filters(&update) else {
            return Ok(());
        };
        let Some(key) = self.key(&update) else {
            self.emit_rejection(RejectReason::NoKey);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::NoKey,
            });
        };
        let _ = self.admit_inner(key, update, scope, priority, false, false)?;
        Ok(())
    }

    /// Dispatch `update` and await a typed reply `Out` (`Change::Reply` or `Change::SetAndReply`).
    pub async fn ask(&self, update: M) -> Result<Out, AskError<E>> {
        let priority = self.classify_priority(&update);
        self.ask_with_priority(update, priority).await
    }

    /// Dispatch `update` at `priority` and await a typed reply `Out`.
    pub async fn ask_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> Result<Out, AskError<E>> {
        let ticket = self
            .try_dispatch_with_priority(update, priority)
            .map_err(|rej| AskError::Rejected(rej.reason))?;
        let outcome = ticket.await.map_err(AskError::Turn)?;
        outcome.into_reply().ok_or(AskError::NoReply)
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
        shard_idx: usize,
        update: M,
        scope: TurnScope,
        with_ticket: bool,
        injected: bool,
    ) -> Result<PreparedTurn<S, E, M, Out>, Rejected<M>> {
        let Some(permit) = self.shared.budget.try_acquire(shard_idx) else {
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Capacity,
            });
        };
        let (reply, ticket) = if with_ticket {
            let (tx, rx) = oneshot::channel();
            (Some(tx), Some(Ticket(TicketInner::Pending(rx))))
        } else {
            (None, None)
        };
        Ok((
            Command::Turn(Box::new(TurnPayload {
                update,
                scope,
                reply,
                permit,
                enqueued_at: Instant::now(),
                injected,
            })),
            ticket,
        ))
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn admit_with_scope(
        &self,
        key: K,
        update: Box<M>,
        scope: TurnScope,
    ) -> Result<Ticket<E, Out>, Rejected<M>> {
        let priority = self.classify_priority(update.as_ref());
        self.admit_inner(key, *update, scope, priority, true, false)
            .map(|t| t.expect("ticket requested"))
    }

    fn admit_with_hop(
        &self,
        update: M,
        priority: Priority,
        hop_depth: u16,
        with_ticket: bool,
    ) -> Result<Option<Ticket<E, Out>>, Rejected<M>> {
        if self.is_closed() {
            self.emit_rejection(RejectReason::Closed);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Closed,
            });
        }
        let Some(scope) = self.run_early_filters(&update) else {
            return Ok(with_ticket.then(|| Ticket::unmatched()));
        };
        scope.set_hop_depth(hop_depth);
        let Some(key) = self.key(&update) else {
            self.emit_rejection(RejectReason::NoKey);
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::NoKey,
            });
        };
        self.admit_inner(key, update, scope, priority, with_ticket, false)
    }

    fn admit_inner(
        &self,
        key: K,
        update: M,
        scope: TurnScope,
        priority: Priority,
        with_ticket: bool,
        injected: bool,
    ) -> Result<Option<Ticket<E, Out>>, Rejected<M>> {
        match self.admit_locked(key, update, scope, priority, with_ticket, injected) {
            Ok((ticket, event)) => {
                if let Some(ev) = event {
                    self.shared.telemetry.emit(&ev);
                }
                Ok(ticket)
            }
            Err(rejected) => {
                self.emit_rejection(rejected.reason);
                Err(rejected)
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::type_complexity,
        reason = "internal push helper separates closed-mailbox recovery from normal rejection"
    )]
    fn push_into_active_slot(
        &self,
        shard_idx: usize,
        slot: &SlotArc<K, S, E, M, Out>,
        update: M,
        scope: TurnScope,
        priority: Priority,
        with_ticket: bool,
        injected: bool,
    ) -> Result<Result<AdmitParts<E, Out>, Rejected<M>>, (M, TurnScope)> {
        if slot.mailbox.is_closed() {
            return Err((update, scope));
        }
        if slot.mailbox.free_capacity() == 0
            && matches!(self.config.overflow, OverflowPolicy::Reject)
        {
            return Ok(Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Full,
            }));
        }
        let (cmd, ticket) = match self.prepare_turn(shard_idx, update, scope, with_ticket, injected)
        {
            Ok(pair) => pair,
            Err(rejected) => return Ok(Err(rejected)),
        };
        let push_res = match &self.config.overflow {
            OverflowPolicy::Coalesce(merge) => slot.mailbox.try_push_turn(
                cmd,
                priority,
                OverflowPolicyKind::Coalesce,
                |existing, incoming| match (existing, incoming) {
                    (Command::Turn(existing_turn), Command::Turn(incoming_turn)) => {
                        merge(&mut existing_turn.update, incoming_turn.update);
                        if let Some(tx) = incoming_turn.reply {
                            let _ = tx.send(Ok(Outcome::Handled));
                        }
                        drop(incoming_turn.permit);
                        Ok(())
                    }
                    (_, other) => Err(other),
                },
            ),
            other => slot
                .mailbox
                .try_push_turn(cmd, priority, other.kind(), |_, incoming| Err(incoming)),
        };
        match push_res {
            PushOutcome::Enqueued => {
                self.shared.schedule_slot(slot);
                Ok(Ok((ticket, None)))
            }
            PushOutcome::Coalesced => {
                self.shared.schedule_slot(slot);
                Ok(Ok((
                    ticket,
                    Some(RuntimeEvent::MailboxOverflow {
                        dropped: false,
                        coalesced: true,
                    }),
                )))
            }
            PushOutcome::DroppedOldest(evicted) => {
                if let Command::Turn(evicted_turn) = evicted {
                    drop(evicted_turn.permit);
                    if let Some(tx) = evicted_turn.reply {
                        let _ = tx.send(Err(TurnError::ActorStopped));
                    }
                }
                self.shared.schedule_slot(slot);
                Ok(Ok((
                    ticket,
                    Some(RuntimeEvent::MailboxOverflow {
                        dropped: true,
                        coalesced: false,
                    }),
                )))
            }
            PushOutcome::Full(cmd) => {
                if let Command::Turn(turn) = cmd {
                    drop(turn.permit);
                    return Ok(Err(Rejected {
                        update: Box::new(turn.update),
                        reason: RejectReason::Full,
                    }));
                }
                unreachable!("only Command::Turn is submitted here");
            }
            PushOutcome::Closed(cmd) => {
                let Command::Turn(turn) = cmd else {
                    unreachable!("only Command::Turn is submitted here");
                };
                drop(turn.permit);
                Err((turn.update, turn.scope))
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "read-lock fast path for active actors plus atomic write-lock spawn and quarantine transitions"
    )]
    fn admit_locked(
        &self,
        key: K,
        mut update: M,
        mut scope: TurnScope,
        priority: Priority,
        with_ticket: bool,
        injected: bool,
    ) -> Result<AdmitParts<E, Out>, Rejected<M>> {
        let shard_idx = Shared::<K, S, E, M, Out>::shard_index(&key);

        let active_slot = {
            let shard = self.shared.shards[shard_idx].read();
            if self.shared.closed.load(Ordering::Acquire) {
                return Err(Rejected {
                    update: Box::new(update),
                    reason: RejectReason::Closed,
                });
            }
            let mut has_expired_quarantine = false;
            if self.shared.quarantined_keys.load(Ordering::Relaxed) > 0
                && let Some(&quarantine) = shard.quarantined.get(&key)
            {
                if quarantine.is_active(Instant::now()) {
                    return Err(Rejected {
                        update: Box::new(update),
                        reason: RejectReason::RestartLimit,
                    });
                }
                has_expired_quarantine = true;
            }
            if has_expired_quarantine {
                None
            } else if let Some(SlotState::Active(slot)) = shard.entries.get(&key)
                && !slot.mailbox.is_closed()
            {
                Some(Arc::clone(slot))
            } else {
                None
            }
        };

        if let Some(slot) = active_slot {
            match self.push_into_active_slot(
                shard_idx,
                &slot,
                update,
                scope,
                priority,
                with_ticket,
                injected,
            ) {
                Ok(result) => return result,
                Err((recovered_update, recovered_scope)) => {
                    update = recovered_update;
                    scope = recovered_scope;
                }
            }
        }

        let mut shard = self.shared.shards[shard_idx].write();
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::Closed,
            });
        }
        if self.shared.quarantined_keys.load(Ordering::Relaxed) > 0
            && let Some(&quarantine) = shard.quarantined.get(&key)
        {
            let now = Instant::now();
            if quarantine.is_active(now) {
                return Err(Rejected {
                    update: Box::new(update),
                    reason: RejectReason::RestartLimit,
                });
            }
            shard.quarantined.remove(&key);
            shard.restarts.remove(&key);
            self.shared.quarantined_keys.fetch_sub(1, Ordering::AcqRel);
        }

        if let Some(SlotState::Active(slot)) = shard.entries.get(&key)
            && !slot.mailbox.is_closed()
        {
            let slot = Arc::clone(slot);
            drop(shard);
            match self.push_into_active_slot(
                shard_idx,
                &slot,
                update,
                scope,
                priority,
                with_ticket,
                injected,
            ) {
                Ok(result) => return result,
                Err((recovered_update, recovered_scope)) => {
                    return self.admit_locked(
                        key,
                        recovered_update,
                        recovered_scope,
                        priority,
                        with_ticket,
                        injected,
                    );
                }
            }
        }

        let wait_evict = match shard.entries.remove(&key) {
            Some(SlotState::Passivating(gate)) => Some(gate),
            Some(SlotState::Active(_)) | None => None,
        };

        if self.shared.total_sessions() >= self.config.limits.actors {
            if let Some(gate) = wait_evict {
                shard.entries.insert(key, SlotState::Passivating(gate));
            }
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::ActorLimit,
            });
        }

        let (first, ticket) = self.prepare_turn(shard_idx, update, scope, with_ticket, injected)?;
        let recorder_cap = self.shared.flight_recorder_capacity.load(Ordering::Relaxed);
        let now = Instant::now();
        let telemetry = ActorTelemetry::new_inline(
            self.shared.epoch_ms_at(now),
            self.shared.mono_ms_at(now),
            recorder_cap,
        );
        let runtime_state = ActorRuntimeState {
            init: ActorInitState::Pending {
                first: Some(first),
                wait_evict,
            },
            timers: None,
            #[cfg(feature = "telegram")]
            album_state: self
                .config
                .media_groups
                .map(|cfg| Box::new(ActorAlbumState::new(cfg))),
            #[cfg(feature = "telegram")]
            album_timer: None,
            scope_seeder: None,
        };
        let slot = Arc::new(ActorSlot {
            key: key.clone(),
            shard_idx,
            scheduled: AtomicBool::new(false),
            mailbox: Mailbox::new(self.config.limits.mailbox),
            latest_session: RwLock::new(None),
            telemetry,
            runtime_state: Mutex::new(Some(runtime_state)),
        });

        shard
            .entries
            .insert(key, SlotState::Active(Arc::clone(&slot)));
        let active_actors = self.shared.active_actors.fetch_add(1, Ordering::AcqRel) + 1;
        drop(shard);

        self.shared.schedule_slot(&slot);

        let event = if self.shared.telemetry.has_sinks() || tracing::enabled!(tracing::Level::DEBUG)
        {
            Some(RuntimeEvent::ActorSpawned { active_actors })
        } else {
            None
        };
        Ok((ticket, event))
    }

    /// O(1), non-blocking snapshot of the latest committed `Arc<S>` for `key`.
    ///
    /// Never blocks on slow turns or fails with `RejectReason::Full`. Returns `None` while
    /// an actor is still initializing or absent.
    #[must_use]
    pub fn session_latest(&self, key: &K) -> Option<Arc<S>> {
        let shard = self.shared.shard(key).read();
        match shard.entries.get(key) {
            Some(SlotState::Active(entry)) => entry.latest_session.read().clone(),
            Some(SlotState::Passivating(_)) | None => None,
        }
    }

    /// Read a FIFO-ordered consistent snapshot through the actor mailbox. Never starts an absent session.
    pub async fn session_consistent(&self, key: &K) -> Result<Option<S>, RejectReason>
    where
        S: Clone,
    {
        self.session(key).await
    }

    /// Read a snapshot in FIFO order. Never starts an absent session.
    pub async fn session(&self, key: &K) -> Result<Option<S>, RejectReason>
    where
        S: Clone,
    {
        let (tx, rx) = oneshot::channel();
        let active_slot = {
            let shard = self.shared.shard(key).read();
            if self.shared.closed.load(Ordering::Acquire) {
                return Err(RejectReason::Closed);
            }
            match shard.entries.get(key) {
                Some(SlotState::Active(entry)) => Arc::clone(entry),
                Some(SlotState::Passivating(_)) | None => return Ok(None),
            }
        };
        let res = active_slot.mailbox.try_push_turn(
            Command::Read(S::clone, tx),
            Priority::Normal,
            OverflowPolicyKind::Reject,
            |_, cmd| Err(cmd),
        );
        match res {
            PushOutcome::Enqueued | PushOutcome::DroppedOldest(_) | PushOutcome::Coalesced => {
                self.shared.schedule_slot(&active_slot);
            }
            PushOutcome::Full(_) => return Err(RejectReason::Full),
            PushOutcome::Closed(_) => return Err(RejectReason::Closed),
        }
        rx.await.map(Some).map_err(|_| RejectReason::Closed)
    }

    fn lookup_slot(&self, key: &K) -> SlotLookup<K, S, E, M, Out> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(RejectReason::Closed);
        }
        let shard = self.shared.shard(key).read();
        match shard.entries.get(key) {
            Some(SlotState::Active(entry)) => Ok(Some(Arc::clone(entry))),
            _ => Ok(None),
        }
    }

    /// Externally cancel any active short `wait` owned by `key` through the actor's
    /// out-of-band control lane without blocking on a full turn queue.
    pub async fn cancel_wait(&self, key: &K) -> Result<bool, RejectReason> {
        let Some(slot) = self.lookup_slot(key)? else {
            return Ok(false);
        };
        let (tx, rx) = oneshot::channel();
        if slot
            .mailbox
            .try_push_control(ControlCommand::CancelWait(tx))
            .is_err()
        {
            return Ok(false);
        }
        self.shared.schedule_slot(&slot);
        Ok(rx.await.unwrap_or(false))
    }

    /// Cancel an active short `wait` owned by `key` only if its attempt ID matches `attempt_id`.
    pub async fn cancel_wait_attempt(
        &self,
        key: &K,
        attempt_id: WaitAttemptId,
    ) -> Result<bool, RejectReason> {
        let Some(slot) = self.lookup_slot(key)? else {
            return Ok(false);
        };
        let (tx, rx) = oneshot::channel();
        if slot
            .mailbox
            .try_push_control(ControlCommand::CancelWaitAttempt(attempt_id, tx))
            .is_err()
        {
            return Ok(false);
        }
        self.shared.schedule_slot(&slot);
        Ok(rx.await.unwrap_or(false))
    }

    /// Inspect the active short `wait` attempt ID for `key`.
    pub async fn active_wait_attempt(
        &self,
        key: &K,
    ) -> Result<Option<WaitAttemptId>, RejectReason> {
        let Some(slot) = self.lookup_slot(key)? else {
            return Ok(None);
        };
        let (tx, rx) = oneshot::channel();
        if slot
            .mailbox
            .try_push_control(ControlCommand::ActiveWait(tx))
            .is_err()
        {
            return Ok(None);
        }
        self.shared.schedule_slot(&slot);
        Ok(rx.await.ok().flatten())
    }

    // -----------------------------------------------------------------------
    // Live Introspection & Admin Operations
    // -----------------------------------------------------------------------

    /// Point-in-time inspection snapshot for a single actor key.
    #[must_use]
    pub fn inspect_actor(&self, key: &K) -> Option<ActorInspection<K>> {
        let now_ms = now_epoch_ms();
        let now = Instant::now();
        let shard = self.shared.shard(key).read();
        let restarts = shard.restarts.get(key).map_or(0, VecDeque::len);
        let q_rem = shard
            .quarantined
            .get(key)
            .filter(|q| q.is_active(now))
            .and_then(|q| q.remaining_ms(now));
        match shard.entries.get(key)? {
            SlotState::Active(entry) => Some(build_inspection(
                key.clone(),
                &entry.telemetry,
                entry.mailbox.len(),
                entry.mailbox.capacity(),
                restarts,
                q_rem,
                now_ms,
            )),
            SlotState::Passivating(_) => None,
        }
    }

    /// Snapshot all currently live actors across all shards.
    #[must_use]
    pub fn inspect_all(&self) -> Vec<ActorInspection<K>> {
        let now_ms = now_epoch_ms();
        let now = Instant::now();
        let mut out = Vec::with_capacity(self.len());
        for shard_lock in &self.shared.shards {
            let shard = shard_lock.read();
            for (key, slot) in &shard.entries {
                let restarts = shard.restarts.get(key).map_or(0, VecDeque::len);
                let q_rem = shard
                    .quarantined
                    .get(key)
                    .filter(|q| q.is_active(now))
                    .and_then(|q| q.remaining_ms(now));
                if let SlotState::Active(entry) = slot {
                    out.push(build_inspection(
                        key.clone(),
                        &entry.telemetry,
                        entry.mailbox.len(),
                        entry.mailbox.capacity(),
                        restarts,
                        q_rem,
                        now_ms,
                    ));
                }
            }
        }
        out
    }

    /// Top `limit` actors ordered by descending mailbox queue depth (noisy-neighbor detector).
    #[must_use]
    pub fn top_by_queue(&self, limit: usize) -> Vec<ActorInspection<K>> {
        let mut all = self.inspect_all();
        all.sort_by(|a, b| {
            b.mailbox_len
                .cmp(&a.mailbox_len)
                .then_with(|| b.turns_total.cmp(&a.turns_total))
        });
        all.truncate(limit);
        all
    }

    /// Live actors whose currently executing turn has exceeded `threshold`.
    #[must_use]
    pub fn stuck_turns(&self, threshold: Duration) -> Vec<ActorInspection<K>> {
        let min_ms = u64::try_from(threshold.as_millis()).unwrap_or(u64::MAX);
        let mut stuck: Vec<ActorInspection<K>> = self
            .inspect_all()
            .into_iter()
            .filter(|a| a.current_turn_elapsed_ms.is_some_and(|e| e >= min_ms))
            .collect();
        stuck.sort_by_key(|a| Reverse(a.current_turn_elapsed_ms));
        stuck
    }

    /// All keys currently quarantined by their restart budget.
    #[must_use]
    pub fn quarantined(&self) -> Vec<QuarantinedActor<K>> {
        let now = Instant::now();
        let mut out = Vec::new();
        for shard_lock in &self.shared.shards {
            let shard = shard_lock.read();
            for (key, &q) in &shard.quarantined {
                if q.is_active(now) {
                    out.push(QuarantinedActor {
                        key: key.clone(),
                        remaining_ms: q.remaining_ms(now),
                        restarts_in_window: shard.restarts.get(key).map_or(0, VecDeque::len),
                    });
                }
            }
        }
        out
    }

    /// Count of live actors grouped by stage name.
    #[must_use]
    pub fn stage_histogram(&self) -> Vec<StageCount> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for actor in self.inspect_all() {
            let label = actor.stage_name.unwrap_or_else(|| String::from("<none>"));
            *counts.entry(label).or_insert(0) += 1;
        }
        let mut out: Vec<StageCount> = counts
            .into_iter()
            .map(|(stage, count)| StageCount { stage, count })
            .collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.stage.cmp(&b.stage)));
        out
    }

    /// Aggregated live summary of registry capacity, queues, quarantines, and stage funnel.
    #[must_use]
    pub fn summary(&self) -> RegistrySummary {
        let all = self.inspect_all();
        let mut busy_actors = 0;
        let mut total_queued_turns = 0;
        let mut max_queue_depth = 0;
        let mut active_waits = 0;
        let mut active_timers = 0;
        let mut stage_map: BTreeMap<String, usize> = BTreeMap::new();
        for a in &all {
            if a.current_turn_elapsed_ms.is_some() {
                busy_actors += 1;
            }
            total_queued_turns += a.mailbox_len;
            if a.mailbox_len > max_queue_depth {
                max_queue_depth = a.mailbox_len;
            }
            if a.active_wait_attempt.is_some() {
                active_waits += 1;
            }
            active_timers += a.active_timers;
            let label = a
                .stage_name
                .clone()
                .unwrap_or_else(|| String::from("<none>"));
            *stage_map.entry(label).or_insert(0) += 1;
        }
        let mut stages: Vec<StageCount> = stage_map
            .into_iter()
            .map(|(stage, count)| StageCount { stage, count })
            .collect();
        stages.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.stage.cmp(&b.stage)));

        RegistrySummary {
            active_actors: self.active_len(),
            busy_actors,
            quarantined_keys: self.quarantined().len(),
            in_flight: self.in_flight(),
            max_in_flight: self.config.limits.in_flight,
            max_actors: self.config.limits.actors,
            total_queued_turns,
            max_queue_depth,
            active_waits,
            active_timers,
            stages,
        }
    }

    /// Snapshot the opt-in flight-recorder ring buffer for `key`.
    #[must_use]
    pub fn flight_recorder(&self, key: &K) -> Option<Vec<TurnRecord>> {
        let shard = self.shared.shard(key).read();
        let telemetry = match shard.entries.get(key)? {
            SlotState::Active(entry) => &entry.telemetry,
            SlotState::Passivating(_) => return None,
        };
        Some(
            telemetry
                .recorder()
                .map_or_else(Vec::new, FlightRecorder::snapshot),
        )
    }

    /// Subscribe to live turns for `key` with mandatory TTL and max-event safety caps.
    #[must_use]
    pub fn tap(&self, key: K, limits: TapLimits) -> TapSubscription<K> {
        self.shared.taps.subscribe(key, limits)
    }

    /// Immediately lift quarantine and reset restart history for `key`.
    pub fn admin_unquarantine(&self, key: &K) -> bool {
        let mut shard = self.shared.shard(key).write();
        let removed_q = shard.quarantined.remove(key).is_some();
        let removed_r = shard.restarts.remove(key).is_some();
        if removed_q {
            self.shared.quarantined_keys.fetch_sub(1, Ordering::AcqRel);
        }
        drop(shard);
        if removed_q || removed_r {
            self.shared.telemetry.emit(&RuntimeEvent::AdminMutation {
                action: "unquarantine",
            });
            true
        } else {
            false
        }
    }

    /// Request immediate graceful eviction (`on_evict`) of `key`.
    pub async fn admin_evict(&self, key: &K) -> bool {
        let slot = {
            let shard = self.shared.shard(key).read();
            match shard.entries.get(key) {
                Some(SlotState::Active(entry)) => Some(Arc::clone(entry)),
                _ => None,
            }
        };
        let evicted = if let Some(slot) = slot {
            let (tx, rx) = oneshot::channel();
            if slot
                .mailbox
                .try_push_control(ControlCommand::AdminEvict(tx))
                .is_err()
            {
                false
            } else {
                self.shared.schedule_slot(&slot);
                rx.await.unwrap_or(false)
            }
        } else {
            false
        };
        if evicted {
            self.shared
                .telemetry
                .emit(&RuntimeEvent::AdminMutation { action: "evict" });
        }
        evicted
    }

    /// Replace an actor's state strictly through its own actor control lane with optimistic
    /// `expected_revision` verification, `on_commit` hook enforcement, and Flight Recorder logging.
    pub async fn admin_patch_state(
        &self,
        key: &K,
        expected_revision: Option<u64>,
        next_state: S,
    ) -> Result<u64, AdminStateError<E>> {
        let slot = {
            let shard = self.shared.shard(key).read();
            match shard.entries.get(key) {
                Some(SlotState::Active(entry)) => Some(Arc::clone(entry)),
                _ => None,
            }
        };
        let Some(slot) = slot else {
            return Err(AdminStateError::NotFound);
        };
        let (tx, rx) = oneshot::channel();
        slot.mailbox
            .try_push_control(ControlCommand::AdminPatchState {
                expected_revision,
                next_state,
                reply: tx,
            })
            .map_err(|_| AdminStateError::Closed)?;
        self.shared.schedule_slot(&slot);
        let rev = rx.await.map_err(|_| AdminStateError::Closed)??;
        self.shared.telemetry.emit(&RuntimeEvent::AdminMutation {
            action: "state_patch",
        });
        Ok(rev)
    }

    /// Reset an actor's state by re-running `Initialize::initialize(key)` through the actor.
    pub async fn admin_reset_state(
        &self,
        key: &K,
        expected_revision: Option<u64>,
    ) -> Result<u64, AdminStateError<E>> {
        let slot = {
            let shard = self.shared.shard(key).read();
            match shard.entries.get(key) {
                Some(SlotState::Active(entry)) => Some(Arc::clone(entry)),
                _ => return Err(AdminStateError::NotFound),
            }
        };
        let Some(slot) = slot else {
            return Err(AdminStateError::NotFound);
        };
        let (tx, rx) = oneshot::channel();
        slot.mailbox
            .try_push_control(ControlCommand::AdminResetState {
                expected_revision,
                reply: tx,
            })
            .map_err(|_| AdminStateError::Closed)?;
        self.shared.schedule_slot(&slot);
        let rev = rx.await.map_err(|_| AdminStateError::Closed)??;
        self.shared.telemetry.emit(&RuntimeEvent::AdminMutation {
            action: "state_reset",
        });
        Ok(rev)
    }

    /// Inject a synthetic debug/test event flagged as `injected: true` in the Flight Recorder.
    pub fn admin_inject(
        &self,
        event: M,
        priority: Priority,
    ) -> Result<Ticket<E, Out>, Rejected<M>> {
        if self.is_closed() {
            self.emit_rejection(RejectReason::Closed);
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::Closed,
            });
        }
        let Some(scope) = self.run_early_filters(&event) else {
            return Ok(Ticket::unmatched());
        };
        let Some(key) = self.key(&event) else {
            self.emit_rejection(RejectReason::NoKey);
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::NoKey,
            });
        };
        let ticket = self
            .admit_inner(key, event, scope, priority, true, true)?
            .expect("ticket requested");
        self.shared
            .telemetry
            .emit(&RuntimeEvent::AdminMutation { action: "inject" });
        Ok(ticket)
    }

    // -----------------------------------------------------------------------
    // Internal Telegram Intake Hooks
    // -----------------------------------------------------------------------

    #[cfg(feature = "telegram")]
    pub(crate) fn claim_poller(&self) -> Result<(), ConfigError> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(ConfigError::Closed);
        }
        let mut intake = self.shared.intake.lock();
        match *intake {
            IntakeMode::None => {
                *intake = IntakeMode::Polling;
                Ok(())
            }
            IntakeMode::Polling => Err(ConfigError::AlreadyPolling),
            IntakeMode::Webhook => Err(ConfigError::AlreadyWebhook),
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn claim_webhook(&self) -> Result<(), ConfigError> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(ConfigError::Closed);
        }
        let mut intake = self.shared.intake.lock();
        match *intake {
            IntakeMode::None => {
                *intake = IntakeMode::Webhook;
                Ok(())
            }
            IntakeMode::Polling => Err(ConfigError::AlreadyPolling),
            IntakeMode::Webhook => Err(ConfigError::AlreadyWebhook),
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn release_webhook(&self) {
        let mut intake = self.shared.intake.lock();
        if *intake == IntakeMode::Webhook {
            *intake = IntakeMode::None;
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn intake_capacity_for(&self, event: &M) -> IntakeCapacity {
        let Some(key) = (self.config.route)(event) else {
            return IntakeCapacity::NoKey;
        };
        if self.shared.closed.load(Ordering::Acquire) {
            return IntakeCapacity::Closed;
        }
        let shard = self.shared.shard(&key).read();
        if self.shared.quarantined_keys.load(Ordering::Relaxed) > 0
            && shard
                .quarantined
                .get(&key)
                .is_some_and(|&q| q.is_active(Instant::now()))
        {
            return IntakeCapacity::Quarantined;
        }
        if self.shared.budget.available() == 0 {
            return IntakeCapacity::Full;
        }
        match shard.entries.get(&key) {
            Some(SlotState::Active(entry)) => {
                if !entry.mailbox.is_closed() && entry.mailbox.free_capacity() > 0 {
                    IntakeCapacity::Ready
                } else {
                    IntakeCapacity::Full
                }
            }
            Some(SlotState::Passivating(_)) | None => {
                if self.shared.total_sessions() < self.config.limits.actors {
                    IntakeCapacity::Ready
                } else {
                    IntakeCapacity::Full
                }
            }
        }
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn mailbox_is_full(&self, key: &K) -> bool {
        if !matches!(self.config.overflow, OverflowPolicy::Reject) {
            return false;
        }
        let shard = self.shared.shard(key).read();
        matches!(
            shard.entries.get(key),
            Some(SlotState::Active(entry))
                if !entry.mailbox.is_closed() && entry.mailbox.free_capacity() == 0
        )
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
        self.shared.budget.subscribe_changes()
    }

    /// Erase concrete `Program`, `Initialize`, route, and `ActorLifecycle` types behind a
    /// cheaply cloneable [`DynActors`] handle suitable for storing in structs.
    #[must_use]
    pub fn erased(&self) -> DynActors<K, M, E, Out> {
        DynActors::from_actors(self.clone())
    }

    /// Close intake, drain active turns within `grace`, run `on_stop` and `on_shutdown`,
    /// hand off any unfinished events on timeout, and join workers.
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

    #[expect(
        clippy::too_many_lines,
        reason = "orchestrates graceful drain, timeout force-stop, worker join, unfinished handoff, and shutdown hook"
    )]
    fn drain(&self, grace: Duration) -> watch::Receiver<Option<bool>> {
        self.shared.closed.store(true, Ordering::Release);
        self.shared.phase.store(PHASE_DRAINING, Ordering::Release);
        self.shared.close.notify_one();
        self.shared.sweeper_stop.notify_waiters();

        let mut to_wake = Vec::with_capacity(self.active_len());
        for shard_lock in &self.shared.shards {
            let shard = shard_lock.read();
            for slot in shard.entries.values() {
                if let SlotState::Active(entry) = slot {
                    entry.mailbox.close();
                    to_wake.push(Arc::clone(entry));
                }
            }
        }
        for slot in to_wake {
            self.shared.schedule_slot(&slot);
        }
        self.shared.notify_changed();

        let telemetry = Arc::clone(&self.shared.telemetry);
        telemetry.emit(&RuntimeEvent::Shutdown {
            phase: ShutdownPhase::Started,
            remaining_in_flight: self.in_flight(),
        });

        let (finished, result) = watch::channel(None);
        let config = Arc::clone(&self.config);
        let shared = Arc::downgrade(&self.shared);
        let force_stop = self.shared.force_stop.clone();
        let runtime = self.runtime.clone();
        self.runtime.spawn(async move {
            let drained = if let Some(s) = shared.upgrade() {
                timeout(grace, s.wait_all_retired()).await.is_ok()
            } else {
                true
            };

            if drained {
                telemetry.emit(&RuntimeEvent::Shutdown {
                    phase: ShutdownPhase::Drained,
                    remaining_in_flight: 0,
                });
                if let Some(shared) = shared.upgrade() {
                    shared.scheduler.close();
                    let handles = mem::take(&mut *shared.pool_handles.lock());
                    for handle in handles {
                        let _ = handle.await;
                    }
                    shared.pool_aborts.lock().clear();
                }
            } else {
                let remaining = shared.upgrade().map_or(0, |s| s.in_flight());
                telemetry.emit(&RuntimeEvent::Shutdown {
                    phase: ShutdownPhase::TimedOut,
                    remaining_in_flight: remaining,
                });
                if let Some(shared) = shared.upgrade() {
                    shared.force_stopped.store(true, Ordering::Release);
                }
                force_stop.send_replace(true);
                if let Some(s) = shared.upgrade() {
                    let _ = timeout(COOPERATIVE_ABORT_GRACE, s.wait_all_retired()).await;
                    s.scheduler.close();
                    let handles = mem::take(&mut *s.pool_handles.lock());
                    for abort in s.pool_aborts.lock().drain(..) {
                        abort.abort();
                    }
                    for handle in handles {
                        let _ = handle.await;
                    }
                    for shard_lock in &s.shards {
                        let mut table = shard_lock.write();
                        for (_, slot) in table.entries.drain() {
                            match slot {
                                SlotState::Active(entry) => {
                                    handoff_queued_commands(&config, &entry.mailbox);
                                    if let Some(mut rt) = entry.runtime_state.lock().take()
                                        && let ActorInitState::Pending {
                                            first: Some(first), ..
                                        } = &mut rt.init
                                    {
                                        handoff_command(
                                            &config,
                                            mem::replace(
                                                first,
                                                Command::Read(
                                                    |_| unreachable!(),
                                                    oneshot::channel().0,
                                                ),
                                            ),
                                            UnfinishedReason::QueuedAtShutdown,
                                        );
                                    }
                                }
                                SlotState::Passivating(gate) => {
                                    gate.mark_done();
                                }
                            }
                        }
                    }
                    s.active_actors.store(0, Ordering::Release);
                    s.all_retired.notify_waiters();
                }
            }
            if let Some(hook) = config.take_shutdown_hook() {
                let hook_task = runtime.spawn(hook());
                if hook_task.await.is_err() {
                    warn!("on_shutdown hook panicked or was cancelled");
                }
            }
            let remaining = if let Some(shared) = shared.upgrade() {
                shared.phase.store(PHASE_STOPPED, Ordering::Release);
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

fn build_inspection<K>(
    key: K,
    t: &ActorTelemetry,
    mailbox_len: usize,
    mailbox_capacity: usize,
    restarts_in_window: usize,
    quarantined_remaining_ms: Option<u64>,
    now_ms: u64,
) -> ActorInspection<K> {
    ActorInspection {
        key,
        revision: t.revision.load(Ordering::Acquire),
        mailbox_len,
        mailbox_capacity,
        turns_total: t.turns_total.load(Ordering::Relaxed),
        errors_total: t.errors_total.load(Ordering::Relaxed),
        panics_total: t.panics_total.load(Ordering::Relaxed),
        restarts_in_window,
        quarantined_remaining_ms,
        current_turn_elapsed_ms: t.current_turn_elapsed_ms(now_ms),
        current_route: t.current_route.read().clone(),
        stage_name: t.stage(),
        last_turn_us: t.last_turn_us.load(Ordering::Relaxed),
        last_queue_wait_us: t.last_queue_wait_us.load(Ordering::Relaxed),
        created_at_ms: t.created_at_ms,
        last_active_ms: t.last_active_ms.load(Ordering::Relaxed),
        active_wait_attempt: t.active_wait().map(WaitAttemptId::as_u64),
        active_timers: t.active_timers.load(Ordering::Relaxed),
    }
}

async fn run_background_sweeper<P, I, R, L, K, S, E, D, M, Out>(
    weak_shared: Weak<Shared<K, S, E, M, Out>>,
    config: Arc<Registry<P, I, R, M, Out, L>>,
    interval: Duration,
) where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    loop {
        let Some(shared) = weak_shared.upgrade() else {
            return;
        };
        let stopped = tokio::select! {
            biased;
            () = shared.sweeper_stop.notified() => true,
            () = sleep(interval) => false,
        };
        if stopped || shared.closed.load(Ordering::Acquire) {
            return;
        }
        let now = Instant::now();
        let now_mono_ms = shared.mono_ms_at(now);
        let idle_ms = config
            .limits
            .idle
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let restart_window = config.limits.restart.window;
        let mut to_schedule: Vec<SlotArc<K, S, E, M, Out>> = Vec::new();

        for (shard_idx, shard_lock) in shared.shards.iter().enumerate() {
            // Fast read-lock scan when there are no quarantines/restarts to prune.
            let (needs_write, shard_len) = {
                let table = shard_lock.read();
                if let Some(idle_limit_ms) = idle_ms {
                    for slot in table.entries.values() {
                        if let SlotState::Active(entry) = slot
                            && !entry.scheduled.load(Ordering::Acquire)
                            && entry.mailbox.is_empty()
                            && entry
                                .telemetry
                                .current_turn_start_ms
                                .load(Ordering::Relaxed)
                                == 0
                        {
                            let last = entry.telemetry.last_active_mono_ms.load(Ordering::Relaxed);
                            if now_mono_ms.saturating_sub(last) >= idle_limit_ms
                                && entry
                                    .mailbox
                                    .try_push_control(ControlCommand::IdleEvict)
                                    .is_ok()
                            {
                                to_schedule.push(Arc::clone(entry));
                            }
                        }
                    }
                }
                (
                    !table.quarantined.is_empty() || !table.restarts.is_empty(),
                    table.entries.len(),
                )
            };

            if needs_write {
                let mut table = shard_lock.write();
                if !table.quarantined.is_empty() {
                    let mut removed_q = 0_usize;
                    table.quarantined.retain(|_, q| {
                        let keep = q.is_active(now);
                        if !keep {
                            removed_q += 1;
                        }
                        keep
                    });
                    if removed_q > 0 {
                        shared
                            .quarantined_keys
                            .fetch_sub(removed_q, Ordering::AcqRel);
                    }
                }
                if !table.restarts.is_empty() {
                    table.restarts.retain(|_, history| {
                        while let Some(&oldest) = history.front() {
                            if now.saturating_duration_since(oldest) >= restart_window {
                                history.pop_front();
                            } else {
                                break;
                            }
                        }
                        !history.is_empty()
                    });
                }
            }

            // Cooperatively yield between large shards to avoid tail latency spikes at 100k+ actors.
            if shard_len > 1_024 && (shard_idx + 1) % 8 == 0 {
                yield_now().await;
            }
        }

        for slot in to_schedule {
            shared.schedule_slot(&slot);
        }
    }
}

struct ActorTask<P, I, R, L, K: Eq + Hash + Clone, S, E, D, M, Out> {
    config: Arc<Registry<P, I, R, M, Out, L>>,
    runtime: Handle,
    lease: Lease<K, S, E, M, Out>,
    slot: Arc<ActorSlot<K, S, E, M, Out>>,
    #[cfg(feature = "telegram")]
    shard_idx: usize,
    force_stop: watch::Receiver<bool>,
    telemetry: Arc<Telemetry>,
    heatmap: Arc<RouteHeatmap>,
    taps: Arc<TapHub<K>>,
    shared: Weak<Shared<K, S, E, M, Out>>,
    actors_handle: RegistryActors<P, I, R, L, K, S, E, D, M, Out>,
}

impl<P, I, R, L, K: Eq + Hash + Clone, S, E, D, M, Out> ActorTask<P, I, R, L, K, S, E, D, M, Out> {
    #[inline]
    fn is_force_stopped(&self) -> bool {
        self.shared
            .upgrade()
            .is_some_and(|s| s.force_stopped.load(Ordering::Acquire))
    }

    #[inline]
    fn mailbox(&self) -> &ActorMailbox<S, E, M, Out> {
        &self.slot.mailbox
    }

    #[inline]
    fn actor_telemetry(&self) -> &ActorTelemetry {
        &self.slot.telemetry
    }

    #[inline]
    fn set_latest_session(&self, session: Option<Arc<S>>) {
        *self.slot.latest_session.write() = session;
    }

    #[inline]
    fn epoch_and_mono_ms(&self, now: Instant) -> (u64, u64) {
        if let Some(shared) = self.shared.upgrade() {
            let mono = shared.mono_ms_at(now);
            (shared.origin_epoch_ms.saturating_add(mono), mono)
        } else {
            (now_epoch_ms(), 0)
        }
    }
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

    fn arm<K, S, E, M, Out>(
        &mut self,
        runtime: &Handle,
        slot: &Arc<ActorSlot<K, S, E, M, Out>>,
        weak_shared: &Weak<Shared<K, S, E, M, Out>>,
        attempt_id: WaitAttemptId,
        delay: Duration,
    ) where
        K: Hash + Send + Sync + 'static,
        S: Send + Sync + 'static,
        E: Send + 'static,
        M: Send + Sync + 'static,
        Out: Send + 'static,
    {
        self.cancel();
        let Some(deadline) = Instant::now().checked_add(delay) else {
            return;
        };
        self.deadline = Some((attempt_id, deadline));
        let weak_slot = Arc::downgrade(slot);
        let weak_shared = weak_shared.clone();
        let handle = runtime.spawn(async move {
            sleep_until(deadline).await;
            if let (Some(s), Some(sh)) = (weak_slot.upgrade(), weak_shared.upgrade())
                && s.mailbox
                    .try_push_control(ControlCommand::WaitTimeout(attempt_id))
                    .is_ok()
            {
                sh.schedule_slot(&s);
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

struct KeyedTimers {
    next_gen: u64,
    armed: HashMap<String, (u64, JoinHandle<()>)>,
}

impl KeyedTimers {
    fn new() -> Self {
        Self {
            next_gen: 0,
            armed: HashMap::new(),
        }
    }

    fn apply<K, S, E, M, Out>(
        &mut self,
        directive: TimerDirective<M>,
        runtime: &Handle,
        slot: &Arc<ActorSlot<K, S, E, M, Out>>,
        weak_shared: &Weak<Shared<K, S, E, M, Out>>,
    ) where
        K: Hash + Send + Sync + 'static,
        S: Send + Sync + 'static,
        E: Send + 'static,
        M: Send + Sync + 'static,
        Out: Send + 'static,
    {
        match directive {
            TimerDirective::Schedule {
                key,
                delay,
                event,
                priority,
            } => {
                if let Some((_, old)) = self.armed.remove(&key) {
                    old.abort();
                }
                self.next_gen = self.next_gen.saturating_add(1);
                let generation = self.next_gen;
                let weak_slot = Arc::downgrade(slot);
                let weak_shared = weak_shared.clone();
                let timer_key = key.clone();
                let handle = runtime.spawn(async move {
                    sleep(delay).await;
                    if let (Some(s), Some(sh)) = (weak_slot.upgrade(), weak_shared.upgrade())
                        && s.mailbox
                            .try_push_control(ControlCommand::TimerFired {
                                key: timer_key,
                                generation,
                                event,
                                priority,
                            })
                            .is_ok()
                    {
                        sh.schedule_slot(&s);
                    }
                });
                self.armed.insert(key, (generation, handle));
            }
            TimerDirective::Cancel { key } => {
                if let Some((_, handle)) = self.armed.remove(&key) {
                    handle.abort();
                }
            }
            TimerDirective::CancelAll => {
                self.cancel_all();
            }
        }
        slot.telemetry
            .active_timers
            .store(self.armed.len(), Ordering::Relaxed);
    }

    fn accept_fired(
        &mut self,
        key: &str,
        generation: u64,
        actor_telemetry: &ActorTelemetry,
    ) -> bool {
        if let Some((current_gen, _)) = self.armed.get(key)
            && *current_gen == generation
        {
            self.armed.remove(key);
            actor_telemetry
                .active_timers
                .store(self.armed.len(), Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    fn cancel_all(&mut self) {
        for (_, (_, handle)) in self.armed.drain() {
            handle.abort();
        }
    }
}

impl Drop for KeyedTimers {
    fn drop(&mut self) {
        self.cancel_all();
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

fn fail_queued_commands<S, E, M, Out>(mailbox: &ActorMailbox<S, E, M, Out>) {
    for command in mailbox.close_and_drain_turns() {
        if let Command::Turn(turn) = command {
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(Err(TurnError::ActorStopped));
            }
        }
    }
}

fn handoff_queued_commands<P, I, R, L, S, E, M, Out>(
    config: &Registry<P, I, R, M, Out, L>,
    mailbox: &ActorMailbox<S, E, M, Out>,
) {
    for command in mailbox.close_and_drain_turns() {
        if let Command::Turn(turn) = command {
            config.notify_unfinished(Unfinished {
                event: Arc::new(turn.update),
                reason: UnfinishedReason::QueuedAtShutdown,
            });
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(Err(TurnError::ActorStopped));
            }
        }
    }
}

fn handoff_command<P, I, R, L, S, E, M, Out>(
    config: &Registry<P, I, R, M, Out, L>,
    command: Command<S, E, M, Out>,
    reason: UnfinishedReason,
) {
    if let Command::Turn(turn) = command {
        config.notify_unfinished(Unfinished {
            event: Arc::new(turn.update),
            reason,
        });
        drop(turn.permit);
        if let Some(tx) = turn.reply {
            let _ = tx.send(Err(TurnError::ActorStopped));
        }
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

async fn run_init<P, I, R, L, K, S, E, M, Out>(
    config: &Registry<P, I, R, M, Out, L>,
    key: K,
    force_stop: &mut watch::Receiver<bool>,
) -> InitStep<S, E>
where
    I: Initialize<K, S, E> + 'static,
    K: Send + 'static,
    S: Send + 'static,
    E: Send + 'static,
{
    // Synchronous fast-path for `Fresh<I>`: zero extra task spawn, zero timeout registration!
    match catch_unwind(AssertUnwindSafe(|| config.init.try_initialize_sync(&key))) {
        Ok(Some(Ok(session))) => return InitStep::Loaded(session),
        Ok(Some(Err(err))) => {
            return InitStep::Failed {
                error: TurnError::Initialize(err),
                timed_out: false,
            };
        }
        Err(payload) => {
            return InitStep::Failed {
                error: TurnError::Panicked(PanicInfo::from_payload(payload.as_ref())),
                timed_out: false,
            };
        }
        Ok(None) => {}
    }

    let init_fut = match catch_unwind(AssertUnwindSafe(|| config.init.initialize(key))) {
        Ok(fut) => fut,
        Err(payload) => {
            return InitStep::Failed {
                error: TurnError::Panicked(PanicInfo::from_payload(payload.as_ref())),
                timed_out: false,
            };
        }
    };
    let mut pinned = pin!(init_fut);
    tokio::select! {
        biased;
        () = wait_force_stop(force_stop) => InitStep::ForceStopped,
        outcome = timeout(config.limits.init, CatchUnwind::new(pinned.as_mut())) => match outcome {
            Ok(Ok(Ok(session))) => InitStep::Loaded(session),
            Ok(Ok(Err(error))) => InitStep::Failed {
                error: TurnError::Initialize(error),
                timed_out: false,
            },
            Ok(Err(panic_info)) => InitStep::Failed {
                error: TurnError::Panicked(panic_info),
                timed_out: false,
            },
            Err(_) => InitStep::Failed {
                error: TurnError::InitTimeout,
                timed_out: true,
            },
        },
    }
}

enum LoopControl {
    Continue,
    Stop,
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
fn album_lead_event<M: 'static>(album: &IncomingAlbum) -> Option<M> {
    let lead_msg = album.first()?.clone();
    let mut synthetic: Update = from_value(json!({ "update_id": album.lead_update_id })).ok()?;
    synthetic.message = Some(Box::new(lead_msg));
    let boxed: Box<dyn Any> = Box::new(synthetic);
    let concrete: Box<M> = boxed.downcast::<M>().ok()?;
    Some(*concrete)
}

fn retire_force_stopped<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
) where
    K: Eq + Hash + Clone,
{
    handoff_queued_commands(&task.config, task.mailbox());
    task.lease.retire_with(false, ActorExitReason::Shutdown);
}

async fn passivate_actor<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    session: Arc<S>,
    check_idle: bool,
    reason: ActorExitReason,
    is_stop: bool,
) -> bool
where
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
{
    let Some(gate) = task.lease.begin_passivation(check_idle) else {
        return false;
    };
    task.set_latest_session(None);
    if is_stop {
        task.config
            .lifecycle
            .on_stop(&task.lease.key, session)
            .await;
    } else {
        task.config
            .lifecycle
            .on_evict(&task.lease.key, session)
            .await;
    }
    task.lease.finish_passivation(&gate, reason);
    true
}

async fn poll_once<F: Future + Unpin>(mut fut: F) -> Option<F::Output> {
    poll_fn(|cx| match Pin::new(&mut fut).poll(cx) {
        Poll::Ready(out) => Poll::Ready(Some(out)),
        Poll::Pending => Poll::Ready(None),
    })
    .await
}

struct ActorState<S> {
    session: Arc<S>,
    wait_slot: WaitSlot,
    timer: WaitTimerGuard,
    needs_reload: bool,
}

type CompletedTurn<S, E, Out> = (Result<Change<S, Out>, E>, Option<ActiveWait>, WaitStepKind);

enum TurnExecOutcome<S, E, Out> {
    Completed(CompletedTurn<S, E, Out>),
    TimedOut,
    Panicked(PanicInfo),
    ForceStopped,
}

async fn execute_turn_inline<S, E, Out, F>(
    fut: F,
    turn_limit: Option<Duration>,
    slow_threshold: Option<Duration>,
    force_stop: &mut watch::Receiver<bool>,
    telemetry: &Telemetry,
    turn_scope: &TurnScope,
    started_at: Instant,
) -> TurnExecOutcome<S, E, Out>
where
    F: Future<Output = CompletedTurn<S, E, Out>> + Send,
{
    let mut inner_fut = pin!(fut);
    let mut pinned = pin!(CatchUnwind::new(inner_fut.as_mut()));
    if let Some(res) = poll_once(pinned.as_mut()).await {
        return match res {
            Ok(completed) => TurnExecOutcome::Completed(completed),
            Err(info) => TurnExecOutcome::Panicked(info),
        };
    }
    let deadline = turn_limit.and_then(|d| started_at.checked_add(d));
    let mut slow_due = slow_threshold.and_then(|d| started_at.checked_add(d));

    loop {
        match (deadline, slow_due) {
            (Some(dl), Some(slow)) if slow < dl => {
                tokio::select! {
                    biased;
                    () = wait_force_stop(force_stop) => return TurnExecOutcome::ForceStopped,
                    res = pinned.as_mut() => {
                        return match res {
                            Ok(completed) => TurnExecOutcome::Completed(completed),
                            Err(info) => TurnExecOutcome::Panicked(info),
                        };
                    }
                    () = sleep_until(slow) => {
                        slow_due = None;
                        let route = turn_scope.route_match().map(|rm| rm.path());
                        telemetry.emit(&RuntimeEvent::TurnSlow {
                            elapsed: started_at.elapsed(),
                            route,
                        });
                    }
                }
            }
            (Some(dl), _) => {
                tokio::select! {
                    biased;
                    () = wait_force_stop(force_stop) => return TurnExecOutcome::ForceStopped,
                    res = pinned.as_mut() => {
                        return match res {
                            Ok(completed) => TurnExecOutcome::Completed(completed),
                            Err(info) => TurnExecOutcome::Panicked(info),
                        };
                    }
                    () = sleep_until(dl) => return TurnExecOutcome::TimedOut,
                }
            }
            (None, Some(slow)) => {
                tokio::select! {
                    biased;
                    () = wait_force_stop(force_stop) => return TurnExecOutcome::ForceStopped,
                    res = pinned.as_mut() => {
                        return match res {
                            Ok(completed) => TurnExecOutcome::Completed(completed),
                            Err(info) => TurnExecOutcome::Panicked(info),
                        };
                    }
                    () = sleep_until(slow) => {
                        slow_due = None;
                        let route = turn_scope.route_match().map(|rm| rm.path());
                        telemetry.emit(&RuntimeEvent::TurnSlow {
                            elapsed: started_at.elapsed(),
                            route,
                        });
                    }
                }
            }
            (None, None) => {
                tokio::select! {
                    biased;
                    () = wait_force_stop(force_stop) => return TurnExecOutcome::ForceStopped,
                    res = pinned.as_mut() => {
                        return match res {
                            Ok(completed) => TurnExecOutcome::Completed(completed),
                            Err(info) => TurnExecOutcome::Panicked(info),
                        };
                    }
                }
            }
        }
    }
}

fn wait_step_label(kind: WaitStepKind) -> Option<String> {
    match kind {
        WaitStepKind::NoWait => None,
        WaitStepKind::Matched => Some(String::from("matched")),
        WaitStepKind::Bypassed => Some(String::from("bypassed")),
        WaitStepKind::MissedHandled => Some(String::from("missed_handled")),
        WaitStepKind::MissedUnhandled => Some(String::from("missed_unhandled")),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-turn execution, commit hook, panic policy, and flight recorder settlement share state"
)]
async fn run_turn<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    state: &mut ActorState<S>,
    mut turn: Box<TurnPayload<E, M, Out>>,
    scope_seeder: &Arc<dyn Fn(&TurnScope) + Send + Sync>,
) -> LoopControl
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    // If previous panic requested ReloadFromLoader, reload session before running this turn.
    if state.needs_reload {
        match run_init(&task.config, task.lease.key.clone(), &mut task.force_stop).await {
            InitStep::Loaded(fresh) => {
                state.session = Arc::new(fresh);
                state.needs_reload = false;
                task.set_latest_session(Some(Arc::clone(&state.session)));
                if task.config.stage_fn.is_some() {
                    task.actor_telemetry()
                        .set_stage(task.config.project_stage(state.session.as_ref()));
                }
            }
            InitStep::ForceStopped => {
                task.config.notify_unfinished(Unfinished {
                    event: Arc::new(turn.update),
                    reason: UnfinishedReason::InFlightTimeout,
                });
                drop(turn.permit);
                if let Some(tx) = turn.reply {
                    let _ = tx.send(Err(TurnError::ActorStopped));
                }
                retire_force_stopped(task);
                return LoopControl::Stop;
            }
            InitStep::Failed { error, timed_out } => {
                task.telemetry.emit(&RuntimeEvent::InitFailed { timed_out });
                drop(turn.permit);
                if let Some(tx) = turn.reply {
                    let _ = tx.send(Err(error));
                }
                return LoopControl::Continue;
            }
        }
    }

    let started_at = Instant::now();
    let queue_wait = started_at.saturating_duration_since(turn.enqueued_at);
    let queue_wait_us = u64::try_from(queue_wait.as_micros()).unwrap_or(u64::MAX);
    let (start_epoch_ms, _) = task.epoch_and_mono_ms(started_at);
    task.actor_telemetry()
        .current_turn_start_ms
        .store(start_epoch_ms, Ordering::Relaxed);
    task.actor_telemetry()
        .last_queue_wait_us
        .store(queue_wait_us, Ordering::Relaxed);

    if task.telemetry.needs_turn_events() {
        let in_flight = task.shared.upgrade().map_or(0, |s| s.in_flight());
        task.telemetry.emit(&RuntimeEvent::TurnStarted {
            in_flight,
            queue_depth: task.mailbox().len(),
            queue_wait,
        });
    }

    state
        .timer
        .expire_if_due(&mut state.wait_slot, &task.telemetry);
    let (prev_attempt, cell, _expired) = state.wait_slot.prepare_turn(None);
    let track_diag = task.actor_telemetry().recorder().is_some() || task.taps.has_active_taps();
    let track_routes = turn.scope.tracks_routes()
        || track_diag
        || task.heatmap.is_enabled()
        || task.config.limits.slow_turn.is_some();
    if track_routes && !turn.scope.tracks_routes() {
        turn.scope.set_track_routes(true);
    }
    let stage_before = if track_diag {
        task.actor_telemetry().stage()
    } else {
        None
    };

    turn.scope.set_lazy_seeder(Arc::clone(scope_seeder));

    let turn_fut = run_turn_with_wait_in_scope(
        cell,
        state.session.as_ref(),
        &task.config.program,
        &turn.update,
        &turn.scope,
    );

    let exec_outcome = if tracing::enabled!(tracing::Level::INFO) {
        let span = info_span!("relega.turn");
        execute_turn_inline(
            turn_fut.instrument(span),
            task.config.limits.turn,
            task.config.limits.slow_turn,
            &mut task.force_stop,
            &task.telemetry,
            &turn.scope,
            started_at,
        )
        .await
    } else {
        execute_turn_inline(
            turn_fut,
            task.config.limits.turn,
            task.config.limits.slow_turn,
            &mut task.force_stop,
            &task.telemetry,
            &turn.scope,
            started_at,
        )
        .await
    };

    let finished_at = Instant::now();
    let elapsed = finished_at.saturating_duration_since(started_at);
    let exec_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    let route_path = if track_routes {
        let path = turn.scope.route_match().map(|rm| rm.path());
        task.actor_telemetry().set_current_route(path.clone());
        path
    } else {
        None
    };
    let trace_id = turn.scope.trace_id();
    task.actor_telemetry()
        .current_turn_start_ms
        .store(0, Ordering::Relaxed);
    task.actor_telemetry()
        .last_turn_us
        .store(exec_us, Ordering::Relaxed);
    let (end_epoch_ms, end_mono_ms) = task.epoch_and_mono_ms(finished_at);
    task.actor_telemetry()
        .last_active_ms
        .store(end_epoch_ms, Ordering::Relaxed);
    task.actor_telemetry()
        .last_active_mono_ms
        .store(end_mono_ms, Ordering::Relaxed);
    let seq = task
        .actor_telemetry()
        .turns_total
        .fetch_add(1, Ordering::Relaxed)
        + 1;

    match exec_outcome {
        TurnExecOutcome::ForceStopped => {
            let _ = state
                .wait_slot
                .settle_turn(false, prev_attempt, None, WaitStepKind::NoWait);
            state.timer.cancel();
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            task.config.notify_unfinished(Unfinished {
                event: Arc::new(turn.update),
                reason: UnfinishedReason::InFlightTimeout,
            });
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(Err(TurnError::ActorStopped));
            }
            retire_force_stopped(task);
            LoopControl::Stop
        }
        TurnExecOutcome::TimedOut => {
            let _ = state
                .wait_slot
                .settle_turn(false, prev_attempt, None, WaitStepKind::NoWait);
            if !state.wait_slot.is_active() {
                state.timer.cancel();
            }
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            task.actor_telemetry()
                .errors_total
                .fetch_add(1, Ordering::Relaxed);
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(Err(TurnError::Timeout));
            }
            record_turn_diagnostics(
                task,
                seq,
                route_path,
                TurnOutcomeKind::Timeout,
                None,
                stage_before,
                end_epoch_ms,
                queue_wait,
                elapsed,
                Some(String::from("timeout")),
                turn.injected,
                trace_id,
            );
            LoopControl::Continue
        }
        TurnExecOutcome::Completed((result, returned_wait, step_kind)) => {
            let (outcome, kind, err_kind) = match result {
                Ok(change) => {
                    let (maybe_next, maybe_reply, ok_kind) = match change {
                        Change::Pass => (None, None, TurnOutcomeKind::Unmatched),
                        Change::Handled => (None, None, TurnOutcomeKind::Handled),
                        Change::Set(s) => (Some(s), None, TurnOutcomeKind::Changed),
                        Change::Reply(r) => (None, Some(r), TurnOutcomeKind::Replied),
                        Change::SetAndReply(s, r) => {
                            (Some(s), Some(r), TurnOutcomeKind::ChangedAndReplied)
                        }
                    };
                    let mut commit_failed: Option<E> = None;
                    if let Some(next_session) = maybe_next {
                        match task
                            .config
                            .lifecycle
                            .on_commit(&task.lease.key, &next_session)
                            .await
                        {
                            Ok(()) => {
                                let next_stage = if task.config.stage_fn.is_some() {
                                    task.config.project_stage(&next_session)
                                } else {
                                    None
                                };
                                state.session = Arc::new(next_session);
                                task.set_latest_session(Some(Arc::clone(&state.session)));
                                task.actor_telemetry()
                                    .revision
                                    .fetch_add(1, Ordering::AcqRel);
                                if task.config.stage_fn.is_some() {
                                    task.actor_telemetry().set_stage(next_stage);
                                }
                            }
                            Err(err) => {
                                let rolled_back =
                                    task.config.limits.commit_mode == CommitMode::WriteThrough;
                                task.telemetry
                                    .emit(&RuntimeEvent::CommitHookFailed { rolled_back });
                                if rolled_back {
                                    commit_failed = Some(err);
                                } else {
                                    let next_stage = if task.config.stage_fn.is_some() {
                                        task.config.project_stage(&next_session)
                                    } else {
                                        None
                                    };
                                    state.session = Arc::new(next_session);
                                    task.set_latest_session(Some(Arc::clone(&state.session)));
                                    task.actor_telemetry()
                                        .revision
                                        .fetch_add(1, Ordering::AcqRel);
                                    if task.config.stage_fn.is_some() {
                                        task.actor_telemetry().set_stage(next_stage);
                                    }
                                }
                            }
                        }
                    }

                    if let Some(err) = commit_failed {
                        let _ = state.wait_slot.settle_turn(
                            false,
                            prev_attempt,
                            returned_wait,
                            step_kind,
                        );
                        if !state.wait_slot.is_active() {
                            state.timer.cancel();
                        }
                        task.actor_telemetry()
                            .errors_total
                            .fetch_add(1, Ordering::Relaxed);
                        (
                            Err(TurnError::CommitHook(err)),
                            TurnOutcomeKind::CommitHookError,
                            Some(String::from("commit_hook_error")),
                        )
                    } else {
                        match state.wait_slot.settle_turn(
                            true,
                            prev_attempt,
                            returned_wait,
                            step_kind,
                        ) {
                            WaitSettlement::Armed {
                                attempt_id,
                                timeout: Some(delay),
                            } => {
                                state.timer.arm(
                                    &task.runtime,
                                    &task.slot,
                                    &task.shared,
                                    attempt_id,
                                    delay,
                                );
                            }
                            WaitSettlement::Armed { timeout: None, .. }
                            | WaitSettlement::Completed { .. } => {
                                state.timer.cancel();
                            }
                            WaitSettlement::Cancelled { attempt_id } => {
                                state.timer.cancel();
                                if attempt_id.is_some() {
                                    task.telemetry.emit(&RuntimeEvent::WaitCancelled);
                                }
                            }
                            WaitSettlement::Unchanged => {}
                        }
                        let out = match (ok_kind, maybe_reply) {
                            (TurnOutcomeKind::Unmatched, _) => Outcome::Unmatched,
                            (TurnOutcomeKind::Changed, _) => Outcome::Changed,
                            (TurnOutcomeKind::Replied, Some(r)) => Outcome::Replied(r),
                            (TurnOutcomeKind::ChangedAndReplied, Some(r)) => {
                                Outcome::ChangedAndReplied(r)
                            }
                            _ => Outcome::Handled,
                        };
                        (Ok(out), ok_kind, None)
                    }
                }
                Err(err) => {
                    let _ =
                        state
                            .wait_slot
                            .settle_turn(false, prev_attempt, returned_wait, step_kind);
                    if !state.wait_slot.is_active() {
                        state.timer.cancel();
                    }
                    task.actor_telemetry()
                        .errors_total
                        .fetch_add(1, Ordering::Relaxed);
                    error!(update_id = update_id(&turn.update), "chat handler failed");
                    (
                        Err(TurnError::Handler(err)),
                        TurnOutcomeKind::HandlerError,
                        Some(String::from("handler_error")),
                    )
                }
            };
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(outcome);
            }
            record_turn_diagnostics(
                task,
                seq,
                route_path,
                kind,
                wait_step_label(step_kind),
                stage_before,
                end_epoch_ms,
                queue_wait,
                elapsed,
                err_kind,
                turn.injected,
                trace_id,
            );
            LoopControl::Continue
        }
        TurnExecOutcome::Panicked(panic_info) => {
            let _ = state
                .wait_slot
                .settle_turn(false, prev_attempt, None, WaitStepKind::NoWait);
            if !state.wait_slot.is_active() {
                state.timer.cancel();
            }
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            task.actor_telemetry()
                .panics_total
                .fetch_add(1, Ordering::Relaxed);
            task.config
                .lifecycle
                .on_panic(&task.lease.key, state.session.as_ref(), &panic_info)
                .await;
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(Err(TurnError::Panicked(panic_info)));
            }
            record_turn_diagnostics(
                task,
                seq,
                route_path,
                TurnOutcomeKind::Panicked,
                None,
                stage_before,
                end_epoch_ms,
                queue_wait,
                elapsed,
                Some(String::from("panicked")),
                turn.injected,
                trace_id,
            );
            let budget = task.config.limits.restart;
            let policy = task.config.limits.panic_policy;
            match task.lease.record_crash(budget, policy) {
                CrashDecision::Recover { restarts_in_window } => {
                    if policy == PanicPolicy::ReloadFromLoader {
                        state.needs_reload = true;
                    }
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
                    fail_queued_commands(task.mailbox());
                    task.telemetry.emit(&RuntimeEvent::ActorExited {
                        reason: ActorExitReason::RestartBudgetExceeded,
                        active_actors,
                    });
                    LoopControl::Stop
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single structured telemetry, heatmap, flight recorder, and tap emission site"
)]
fn record_turn_diagnostics<P, I, R, L, K, S, E, D, M, Out>(
    task: &ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    seq: u64,
    route_path: Option<String>,
    outcome: TurnOutcomeKind,
    wait_step: Option<String>,
    stage_before: Option<String>,
    end_epoch_ms: u64,
    queue_wait: Duration,
    duration: Duration,
    error_kind: Option<String>,
    injected: bool,
    trace_id: Option<String>,
) where
    K: Eq + Hash + Clone,
{
    let exec_us = u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
    if let Some(route) = &route_path {
        task.heatmap.record(route, outcome, exec_us);
    }
    if task.telemetry.needs_turn_events() {
        let remaining = task.shared.upgrade().map_or(0, |s| s.in_flight());
        task.telemetry.emit(&RuntimeEvent::TurnFinished {
            outcome,
            duration,
            queue_wait,
            in_flight: remaining,
        });
    }
    if task.actor_telemetry().recorder().is_some() || task.taps.has_active_taps() {
        let queue_wait_us = u64::try_from(queue_wait.as_micros()).unwrap_or(u64::MAX);
        let stage_after = task.actor_telemetry().stage();
        let record = TurnRecord {
            seq,
            timestamp_ms: end_epoch_ms,
            route_path,
            outcome: String::from(outcome.as_str()),
            wait_step,
            stage_before,
            stage_after,
            queue_wait_us,
            exec_us,
            error_kind,
            injected,
            admin_edit: false,
            trace_id,
        };
        if let Some(rec) = task.actor_telemetry().recorder() {
            rec.push(record.clone());
        }
        task.taps.emit(&task.lease.key, &record);
    }
}

#[cfg(feature = "telegram")]
async fn acquire_album_permit<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
) -> Option<BudgetPermit>
where
    K: Eq + Hash + Clone,
{
    let shared = task.shared.upgrade()?;
    let shard_idx = task.shard_idx;
    tokio::select! {
        biased;
        () = wait_force_stop(&mut task.force_stop) => None,
        permit = shared.budget.acquire(shard_idx) => Some(permit),
    }
}

#[cfg(feature = "telegram")]
async fn dispatch_assembled_albums<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    state: &mut ActorState<S>,
    albums: Vec<(IncomingAlbum, TurnScope)>,
    mut initial_permit: Option<BudgetPermit>,
    scope_seeder: &Arc<dyn Fn(&TurnScope) + Send + Sync>,
) -> LoopControl
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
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
                    event: Arc::new(lead_event),
                    reason: UnfinishedReason::QueuedAtShutdown,
                });
                for (rest_album, _) in iter {
                    if let Some(ev) = album_lead_event::<M>(&rest_album) {
                        task.config.notify_unfinished(Unfinished {
                            event: Arc::new(ev),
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
        let turn = Box::new(TurnPayload {
            update: lead_event,
            scope,
            reply: None,
            permit,
            enqueued_at: Instant::now(),
            injected: false,
        });
        if matches!(
            run_turn(task, state, turn, scope_seeder).await,
            LoopControl::Stop
        ) {
            return LoopControl::Stop;
        }
    }
    LoopControl::Continue
}

#[cfg(feature = "telegram")]
fn try_buffer_album_part<S, M: 'static>(
    album_state: Option<&mut ActorAlbumState>,
    state: &mut ActorState<S>,
    telemetry: &Telemetry,
    update: &M,
    scope: &mut Option<TurnScope>,
) -> Option<Vec<(IncomingAlbum, TurnScope)>> {
    let albums = album_state?;
    let tg_update = (update as &dyn Any).downcast_ref::<Update>()?;
    let msg = tg_update.message.as_deref()?;
    if msg.media_group_id.as_deref().is_none_or(str::is_empty) {
        return None;
    }
    state.timer.expire_if_due(&mut state.wait_slot, telemetry);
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

async fn load_initial_session<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    first: Command<S, E, M, Out>,
    wait_evict: Option<Arc<PassivationGate>>,
) -> Option<(Arc<S>, Command<S, E, M, Out>)>
where
    I: Initialize<K, S, E> + 'static,
    K: Eq + Hash + Clone + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    if let Some(gate) = wait_evict {
        tokio::select! {
            biased;
            () = wait_force_stop(&mut task.force_stop) => {
                task.lease.retire_with(false, ActorExitReason::Shutdown);
                handoff_command(&task.config, first, UnfinishedReason::InFlightTimeout);
                handoff_queued_commands(&task.config, task.mailbox());
                return None;
            }
            () = gate.wait() => {}
        }
    }
    match run_init(&task.config, task.lease.key.clone(), &mut task.force_stop).await {
        InitStep::Loaded(initial) => {
            let stage = if task.config.stage_fn.is_some() {
                task.config.project_stage(&initial)
            } else {
                None
            };
            let arc = Arc::new(initial);
            task.set_latest_session(Some(Arc::clone(&arc)));
            if task.config.stage_fn.is_some() {
                task.actor_telemetry().set_stage(stage);
            }
            Some((arc, first))
        }
        InitStep::ForceStopped => {
            task.lease.retire_with(false, ActorExitReason::Shutdown);
            handoff_command(&task.config, first, UnfinishedReason::InFlightTimeout);
            handoff_queued_commands(&task.config, task.mailbox());
            None
        }
        InitStep::Failed {
            error: init_err,
            timed_out,
        } => {
            task.lease.retire_with(false, ActorExitReason::InitFailed);
            task.telemetry.emit(&RuntimeEvent::InitFailed { timed_out });
            if let Command::Turn(turn) = first {
                error!(
                    update_id = update_id(&turn.update),
                    "session initialization failed"
                );
                drop(turn.permit);
                if let Some(reply) = turn.reply {
                    let _ = reply.send(Err(init_err));
                }
            }
            fail_queued_commands(task.mailbox());
            None
        }
    }
}

#[cfg(feature = "telegram")]
async fn flush_albums_on_close<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    state: &mut ActorState<S>,
    album_state: Option<&mut ActorAlbumState>,
    scope_seeder: &Arc<dyn Fn(&TurnScope) + Send + Sync>,
) -> LoopControl
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    if *task.force_stop.borrow() {
        return LoopControl::Continue;
    }
    let Some(albums) = album_state else {
        return LoopControl::Continue;
    };
    if albums.buffer.config().shutdown == AlbumShutdown::Flush {
        let remaining = albums.take_all();
        dispatch_assembled_albums(task, state, remaining, None, scope_seeder).await
    } else {
        let _ = albums.take_all();
        LoopControl::Continue
    }
}

fn build_scope_seeder<P, I, R, L, K, S, E, D, M, Out>(
    task: &ActorTask<P, I, R, L, K, S, E, D, M, Out>,
) -> Arc<dyn Fn(&TurnScope) + Send + Sync>
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    let self_key = task.lease.key.clone();
    let max_hop = task.config.limits.max_hop_depth;
    let weak_shared = task.shared.clone();
    let config = Arc::clone(&task.config);
    let runtime = task.runtime.clone();
    let weak_slot = Arc::downgrade(&task.slot);

    // Lazily materialize SelfHandle & ActorTimers ONLY if a turn looks them up in TurnScope.
    // Captures Weak<Shared> rather than Arc<Shared> so idle ActorSlots never form reference cycles.
    Arc::new(move |scope: &TurnScope| {
        let hop = scope.hop_depth();
        let ws_tell = weak_shared.clone();
        let cfg_tell = Arc::clone(&config);
        let rt_tell = runtime.clone();
        let tell_fn: TellFn<M> = Arc::new(move |event: M, priority: Priority, hop: u16| {
            let Some(shared) = ws_tell.upgrade() else {
                return Err(Rejected {
                    update: Box::new(event),
                    reason: RejectReason::Closed,
                });
            };
            let actors: RegistryActors<P, I, R, L, K, S, E, D, M, Out> = Actors {
                runtime: rt_tell.clone(),
                config: Arc::clone(&cfg_tell),
                shared,
                dependencies: PhantomData,
            };
            actors
                .admit_with_hop(event, priority, hop, false)
                .map(|_| ())
        });
        let ws_ask = weak_shared.clone();
        let cfg_ask = Arc::clone(&config);
        let rt_ask = runtime.clone();
        let ask_fn: AskFn<K, M, E, Out> = Arc::new(
            move |origin_key: &K, event: M, priority: Priority, hop: u16| {
                let ws = ws_ask.clone();
                let cfg = Arc::clone(&cfg_ask);
                let rt = rt_ask.clone();
                let origin = origin_key.clone();
                Box::pin(async move {
                    let Some(shared) = ws.upgrade() else {
                        return Err(AskError::Rejected(RejectReason::Closed));
                    };
                    let actors: RegistryActors<P, I, R, L, K, S, E, D, M, Out> = Actors {
                        runtime: rt,
                        config: cfg,
                        shared,
                        dependencies: PhantomData,
                    };
                    if actors.key(&event).as_ref() == Some(&origin) {
                        return Err(AskError::SelfDeadlock);
                    }
                    let ticket = actors
                        .admit_with_hop(event, priority, hop, true)
                        .map_err(|rej| AskError::Rejected(rej.reason))?
                        .expect("ask ticket");
                    let outcome = ticket.await.map_err(AskError::Turn)?;
                    outcome.into_reply().ok_or(AskError::NoReply)
                }) as AskFuture<Out, E>
            },
        );
        let slot_for_submit = weak_slot.clone();
        let shared_for_submit = weak_shared.clone();
        let timer_submit = Arc::new(move |directive: TimerDirective<M>| {
            if let (Some(s), Some(sh)) = (slot_for_submit.upgrade(), shared_for_submit.upgrade())
                && s.mailbox
                    .try_push_control(ControlCommand::Timer(directive))
                    .is_ok()
            {
                sh.schedule_slot(&s);
                true
            } else {
                false
            }
        });
        let slot_for_count = weak_slot.clone();
        let timer_count = Arc::new(move || {
            slot_for_count
                .upgrade()
                .map_or(0, |s| s.telemetry.active_timers.load(Ordering::Relaxed))
        });
        scope.insert(SelfHandle::new(
            self_key.clone(),
            hop,
            max_hop,
            tell_fn,
            ask_fn,
        ));
        scope.insert(ActorTimers::new(timer_submit, timer_count));
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "central control-lane dispatcher covering waits, eviction, timers, albums, and admin mutations"
)]
async fn handle_control_command<P, I, R, L, K, S, E, D, M, Out>(
    ctrl: ControlCommand<S, E, M>,
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    state: &mut ActorState<S>,
    timers: &mut Option<Box<KeyedTimers>>,
    #[cfg(feature = "telegram")] album_state: Option<&mut ActorAlbumState>,
    #[cfg(feature = "telegram")] scope_seeder: &Arc<dyn Fn(&TurnScope) + Send + Sync>,
) -> LoopControl
where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    #[cfg(feature = "telegram")]
    let has_open_albums = album_state.as_ref().is_some_and(|s| !s.buffer.is_empty());
    #[cfg(not(feature = "telegram"))]
    let has_open_albums = false;

    match ctrl {
        ControlCommand::CancelWait(tx) => {
            state
                .timer
                .expire_if_due(&mut state.wait_slot, &task.telemetry);
            let cancelled = state.wait_slot.cancel();
            if cancelled {
                state.timer.cancel();
                task.telemetry.emit(&RuntimeEvent::WaitCancelled);
            }
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            let _ = tx.send(cancelled);
            LoopControl::Continue
        }
        ControlCommand::CancelWaitAttempt(attempt_id, tx) => {
            state
                .timer
                .expire_if_due(&mut state.wait_slot, &task.telemetry);
            let cancelled = state.wait_slot.expire_attempt(attempt_id);
            if cancelled {
                state.timer.cancel();
                task.telemetry.emit(&RuntimeEvent::WaitCancelled);
            }
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            let _ = tx.send(cancelled);
            LoopControl::Continue
        }
        ControlCommand::ActiveWait(tx) => {
            state
                .timer
                .expire_if_due(&mut state.wait_slot, &task.telemetry);
            let active = state.wait_slot.active_attempt();
            task.actor_telemetry().set_active_wait(active);
            let _ = tx.send(active);
            LoopControl::Continue
        }
        ControlCommand::WaitTimeout(attempt_id) => {
            if state.wait_slot.expire_attempt(attempt_id) {
                state.timer.cancel();
                task.telemetry.emit(&RuntimeEvent::WaitTimedOut);
            }
            task.actor_telemetry()
                .set_active_wait(state.wait_slot.active_attempt());
            LoopControl::Continue
        }
        ControlCommand::IdleEvict => {
            if !has_open_albums
                && task.mailbox().is_empty()
                && let Some(idle_limit) = task.config.limits.idle
                && let Some(shared) = task.shared.upgrade()
            {
                let idle_ms = u64::try_from(idle_limit.as_millis()).unwrap_or(u64::MAX);
                let elapsed_ms = shared.mono_ms_at(Instant::now()).saturating_sub(
                    task.actor_telemetry()
                        .last_active_mono_ms
                        .load(Ordering::Relaxed),
                );
                if elapsed_ms >= idle_ms {
                    if let Some(t) = timers.as_mut() {
                        t.cancel_all();
                    }
                    state.timer.cancel();
                    if passivate_actor(
                        task,
                        Arc::clone(&state.session),
                        true,
                        ActorExitReason::Idle,
                        false,
                    )
                    .await
                    {
                        return LoopControl::Stop;
                    }
                }
            }
            LoopControl::Continue
        }
        #[cfg(feature = "telegram")]
        ControlCommand::AlbumFlush(timer) => {
            if let Some(albums) = album_state
                && let Some(flushed) = albums.fire_timer(&timer)
            {
                return dispatch_assembled_albums(task, state, vec![flushed], None, scope_seeder)
                    .await;
            }
            LoopControl::Continue
        }
        ControlCommand::Timer(directive) => {
            match directive {
                TimerDirective::Schedule { .. } => {
                    let t = timers.get_or_insert_with(|| Box::new(KeyedTimers::new()));
                    t.apply(directive, &task.runtime, &task.slot, &task.shared);
                }
                TimerDirective::Cancel { .. } | TimerDirective::CancelAll => {
                    if let Some(t) = timers.as_mut() {
                        t.apply(directive, &task.runtime, &task.slot, &task.shared);
                    }
                }
            }
            LoopControl::Continue
        }
        ControlCommand::TimerFired {
            key,
            generation,
            event,
            priority,
        } => {
            if let Some(t) = timers.as_mut()
                && t.accept_fired(&key, generation, &task.slot.telemetry)
                && let Some(scope) = task.actors_handle.run_early_filters(event.as_ref())
            {
                let _ = task.actors_handle.admit_inner(
                    task.lease.key.clone(),
                    *event,
                    scope,
                    priority,
                    false,
                    false,
                );
            }
            LoopControl::Continue
        }
        ControlCommand::AdminEvict(tx) => {
            if let Some(t) = timers.as_mut() {
                t.cancel_all();
            }
            state.timer.cancel();
            fail_queued_commands(task.mailbox());
            let evicted = passivate_actor(
                task,
                Arc::clone(&state.session),
                false,
                ActorExitReason::AdminEvicted,
                false,
            )
            .await;
            let _ = tx.send(evicted);
            LoopControl::Stop
        }
        ControlCommand::AdminPatchState {
            expected_revision,
            next_state,
            reply,
        } => {
            let current_rev = task.actor_telemetry().revision.load(Ordering::Acquire);
            if let Some(exp) = expected_revision
                && exp != current_rev
            {
                let _ = reply.send(Err(AdminStateError::RevisionConflict {
                    expected: exp,
                    actual: current_rev,
                }));
                return LoopControl::Continue;
            }
            if let Err(err) = task
                .config
                .lifecycle
                .on_commit(&task.lease.key, &next_state)
                .await
            {
                let rolled_back = task.config.limits.commit_mode == CommitMode::WriteThrough;
                task.telemetry
                    .emit(&RuntimeEvent::CommitHookFailed { rolled_back });
                if rolled_back {
                    let _ = reply.send(Err(AdminStateError::Hook(err)));
                    return LoopControl::Continue;
                }
            }
            let prev_stage = task.actor_telemetry().stage();
            let next_stage = task.config.project_stage(&next_state);
            state.session = Arc::new(next_state);
            task.set_latest_session(Some(Arc::clone(&state.session)));
            let new_rev = task
                .actor_telemetry()
                .revision
                .fetch_add(1, Ordering::AcqRel)
                + 1;
            task.actor_telemetry().set_stage(next_stage.clone());
            let record = TurnRecord {
                seq: new_rev,
                timestamp_ms: now_epoch_ms(),
                route_path: Some(String::from("<admin:state_patch>")),
                outcome: String::from("admin_state_edit"),
                wait_step: None,
                stage_before: prev_stage,
                stage_after: next_stage,
                queue_wait_us: 0,
                exec_us: 0,
                error_kind: None,
                injected: false,
                admin_edit: true,
                trace_id: None,
            };
            if let Some(rec) = task.actor_telemetry().recorder() {
                rec.push(record.clone());
            }
            task.taps.emit(&task.lease.key, &record);
            let _ = reply.send(Ok(new_rev));
            LoopControl::Continue
        }
        ControlCommand::AdminResetState {
            expected_revision,
            reply,
        } => {
            let current_rev = task.actor_telemetry().revision.load(Ordering::Acquire);
            if let Some(exp) = expected_revision
                && exp != current_rev
            {
                let _ = reply.send(Err(AdminStateError::RevisionConflict {
                    expected: exp,
                    actual: current_rev,
                }));
                return LoopControl::Continue;
            }
            match run_init(&task.config, task.lease.key.clone(), &mut task.force_stop).await {
                InitStep::Loaded(fresh) => {
                    if let Err(err) = task
                        .config
                        .lifecycle
                        .on_commit(&task.lease.key, &fresh)
                        .await
                    {
                        let rolled_back =
                            task.config.limits.commit_mode == CommitMode::WriteThrough;
                        task.telemetry
                            .emit(&RuntimeEvent::CommitHookFailed { rolled_back });
                        if rolled_back {
                            let _ = reply.send(Err(AdminStateError::Hook(err)));
                            return LoopControl::Continue;
                        }
                    }
                    let prev_stage = task.actor_telemetry().stage();
                    let next_stage = task.config.project_stage(&fresh);
                    state.session = Arc::new(fresh);
                    task.set_latest_session(Some(Arc::clone(&state.session)));
                    let new_rev = task
                        .actor_telemetry()
                        .revision
                        .fetch_add(1, Ordering::AcqRel)
                        + 1;
                    task.actor_telemetry().set_stage(next_stage.clone());
                    let record = TurnRecord {
                        seq: new_rev,
                        timestamp_ms: now_epoch_ms(),
                        route_path: Some(String::from("<admin:state_reset>")),
                        outcome: String::from("admin_state_reset"),
                        wait_step: None,
                        stage_before: prev_stage,
                        stage_after: next_stage,
                        queue_wait_us: 0,
                        exec_us: 0,
                        error_kind: None,
                        injected: false,
                        admin_edit: true,
                        trace_id: None,
                    };
                    if let Some(rec) = task.actor_telemetry().recorder() {
                        rec.push(record.clone());
                    }
                    task.taps.emit(&task.lease.key, &record);
                    let _ = reply.send(Ok(new_rev));
                    LoopControl::Continue
                }
                InitStep::Failed {
                    error: TurnError::Initialize(err),
                    ..
                } => {
                    let _ = reply.send(Err(AdminStateError::Hook(err)));
                    LoopControl::Continue
                }
                _ => {
                    let _ = reply.send(Err(AdminStateError::Closed));
                    LoopControl::Continue
                }
            }
        }
    }
}

fn cleanup_remaining_batch<P, I, R, L, K, S, E, D, M, Out>(
    task: &ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    batch: &mut VecDeque<Command<S, E, M, Out>>,
) where
    K: Eq + Hash + Clone,
{
    let force_stopped = task.is_force_stopped();
    while let Some(cmd) = batch.pop_front() {
        if force_stopped {
            handoff_command(&task.config, cmd, UnfinishedReason::QueuedAtShutdown);
        } else if let Command::Turn(turn) = cmd {
            drop(turn.permit);
            if let Some(tx) = turn.reply {
                let _ = tx.send(Err(TurnError::ActorStopped));
            }
        }
    }
}

#[cfg(feature = "telegram")]
fn sync_album_timer<K, S, E, M, Out>(
    rt: &mut ActorRuntimeState<S, E, M, Out>,
    runtime: &Handle,
    slot: &Arc<ActorSlot<K, S, E, M, Out>>,
    shared: &Arc<Shared<K, S, E, M, Out>>,
) where
    K: Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    let next = rt
        .album_state
        .as_deref()
        .and_then(ActorAlbumState::next_timer);
    match next {
        None => {
            rt.album_timer = None;
        }
        Some((due, timer)) => {
            let already_armed = rt.album_timer.as_ref().is_some_and(|armed| {
                armed.due == due && armed.generation == timer.generation && armed.key == timer.key
            });
            if already_armed {
                return;
            }
            let weak_slot = Arc::downgrade(slot);
            let weak_shared = Arc::downgrade(shared);
            let key = timer.key.clone();
            let generation = timer.generation;
            let handle = runtime.spawn(async move {
                sleep_until(due).await;
                if let (Some(s), Some(sh)) = (weak_slot.upgrade(), weak_shared.upgrade())
                    && s.mailbox
                        .try_push_control(ControlCommand::AlbumFlush(timer))
                        .is_ok()
                {
                    sh.schedule_slot(&s);
                }
            });
            rt.album_timer = Some(ArmedAlbumTimer {
                due,
                key,
                generation,
                handle,
            });
        }
    }
}

async fn retire_on_mailbox_closed<P, I, R, L, K, S, E, D, M, Out>(
    task: &mut ActorTask<P, I, R, L, K, S, E, D, M, Out>,
    state: &mut ActorState<S>,
    rt_timers: &mut Option<Box<KeyedTimers>>,
    #[cfg(feature = "telegram")] album_state: Option<&mut ActorAlbumState>,
    #[cfg(feature = "telegram")] album_timer: &mut Option<ArmedAlbumTimer>,
    #[cfg(feature = "telegram")] scope_seeder: &Arc<dyn Fn(&TurnScope) + Send + Sync>,
) where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    #[cfg(feature = "telegram")]
    {
        *album_timer = None;
        if matches!(
            flush_albums_on_close(task, state, album_state, scope_seeder).await,
            LoopControl::Stop
        ) {
            return;
        }
    }
    if let Some(t) = rt_timers.as_mut() {
        t.cancel_all();
    }
    state.timer.cancel();
    let is_shutdown = task
        .shared
        .upgrade()
        .is_none_or(|s| s.closed.load(Ordering::Acquire));
    let reason = if is_shutdown {
        ActorExitReason::Shutdown
    } else {
        ActorExitReason::ChannelClosed
    };
    if !passivate_actor(task, Arc::clone(&state.session), false, reason, is_shutdown).await {
        task.set_latest_session(None);
        if is_shutdown {
            task.config
                .lifecycle
                .on_stop(&task.lease.key, Arc::clone(&state.session))
                .await;
        } else {
            task.config
                .lifecycle
                .on_evict(&task.lease.key, Arc::clone(&state.session))
                .await;
        }
        task.lease.retire_with(false, reason);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single actor execution slice covering init, bounded turn batch, control lane, and race-free unschedule"
)]
async fn drive_actor_slice<P, I, R, L, K, S, E, D, M, Out>(
    slot: Arc<ActorSlot<K, S, E, M, Out>>,
    shared: Arc<Shared<K, S, E, M, Out>>,
    config: Arc<Registry<P, I, R, M, Out, L>>,
    runtime: Handle,
) where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    let Some(mut rt) = slot.runtime_state.lock().take() else {
        // Actor already permanently retired; leave scheduled=true so late wakes are ignored.
        return;
    };

    let actors_handle: RegistryActors<P, I, R, L, K, S, E, D, M, Out> = Actors {
        runtime: runtime.clone(),
        config: Arc::clone(&config),
        shared: Arc::clone(&shared),
        dependencies: PhantomData,
    };
    let mut task = ActorTask {
        config,
        runtime: runtime.clone(),
        lease: Lease {
            key: slot.key.clone(),
            slot: Arc::clone(&slot),
            shared: Arc::downgrade(&shared),
            retired: false,
        },
        slot: Arc::clone(&slot),
        #[cfg(feature = "telegram")]
        shard_idx: slot.shard_idx,
        force_stop: shared.force_stop.subscribe(),
        telemetry: Arc::clone(&shared.telemetry),
        heatmap: Arc::clone(&shared.heatmap),
        taps: Arc::clone(&shared.taps),
        shared: Arc::downgrade(&shared),
        actors_handle,
    };

    let mut batch = VecDeque::with_capacity(ACTOR_BATCH_LIMIT);

    // 1. Run one-time initialization if this is the actor's first scheduled slice.
    if let ActorInitState::Pending { first, wait_evict } = &mut rt.init {
        let first_cmd = first.take().expect("pending actor holds initial command");
        let gate = wait_evict.take();
        let Some((initial, first_ready)) = load_initial_session(&mut task, first_cmd, gate).await
        else {
            return;
        };
        rt.init = ActorInitState::Ready(ActorState {
            session: initial,
            wait_slot: WaitSlot::new(),
            timer: WaitTimerGuard::new(),
            needs_reload: false,
        });
        batch.push_back(first_ready);
    }

    let scope_seeder = rt
        .scope_seeder
        .get_or_insert_with(|| build_scope_seeder(&task))
        .clone();

    let ActorInitState::Ready(state) = &mut rt.init else {
        unreachable!("actor initialized above");
    };

    // 2. Drain up to ACTOR_BATCH_LIMIT turns plus all ready control commands in this slice.
    let mut turns_in_slice = 0_usize;
    while turns_in_slice < ACTOR_BATCH_LIMIT {
        if task.is_force_stopped() {
            cleanup_remaining_batch(&task, &mut batch);
            retire_force_stopped(&mut task);
            return;
        }
        while let Some(ctrl) = task.mailbox().try_pop_control() {
            if matches!(
                handle_control_command(
                    ctrl,
                    &mut task,
                    state,
                    &mut rt.timers,
                    #[cfg(feature = "telegram")]
                    rt.album_state.as_deref_mut(),
                    #[cfg(feature = "telegram")]
                    &scope_seeder,
                )
                .await,
                LoopControl::Stop
            ) {
                cleanup_remaining_batch(&task, &mut batch);
                return;
            }
        }

        let next_cmd = if let Some(cmd) = batch.pop_front() {
            cmd
        } else {
            let max_drain = ACTOR_BATCH_LIMIT - turns_in_slice;
            match task.mailbox().drain_batch(&mut batch, max_drain) {
                DrainOutcome::Control(ctrl) => {
                    if matches!(
                        handle_control_command(
                            ctrl,
                            &mut task,
                            state,
                            &mut rt.timers,
                            #[cfg(feature = "telegram")]
                            rt.album_state.as_deref_mut(),
                            #[cfg(feature = "telegram")]
                            &scope_seeder,
                        )
                        .await,
                        LoopControl::Stop
                    ) {
                        cleanup_remaining_batch(&task, &mut batch);
                        return;
                    }
                    continue;
                }
                DrainOutcome::Turns => {
                    shared.notify_changed();
                    let Some(cmd) = batch.pop_front() else {
                        continue;
                    };
                    cmd
                }
                DrainOutcome::Closed => {
                    retire_on_mailbox_closed(
                        &mut task,
                        state,
                        &mut rt.timers,
                        #[cfg(feature = "telegram")]
                        rt.album_state.as_deref_mut(),
                        #[cfg(feature = "telegram")]
                        &mut rt.album_timer,
                        #[cfg(feature = "telegram")]
                        &scope_seeder,
                    )
                    .await;
                    return;
                }
                DrainOutcome::Empty => break,
            }
        };

        match next_cmd {
            Command::Read(copy, tx) => {
                let _ = tx.send(copy(state.session.as_ref()));
            }
            #[cfg_attr(not(feature = "telegram"), allow(unused_mut))]
            Command::Turn(mut turn) => {
                turns_in_slice += 1;
                #[cfg(feature = "telegram")]
                {
                    let mut scope_opt = Some(mem::take(&mut turn.scope));
                    if let Some(flushed) = try_buffer_album_part(
                        rt.album_state.as_deref_mut(),
                        state,
                        &task.telemetry,
                        &turn.update,
                        &mut scope_opt,
                    ) {
                        if let Some(tx) = turn.reply {
                            let _ = tx.send(Ok(Outcome::Handled));
                        }
                        if flushed.is_empty() {
                            drop(turn.permit);
                        } else if matches!(
                            dispatch_assembled_albums(
                                &mut task,
                                state,
                                flushed,
                                Some(turn.permit),
                                &scope_seeder,
                            )
                            .await,
                            LoopControl::Stop
                        ) {
                            cleanup_remaining_batch(&task, &mut batch);
                            return;
                        }
                        continue;
                    }
                    turn.scope = scope_opt.unwrap_or_default();
                }
                if matches!(
                    run_turn(&mut task, state, turn, &scope_seeder).await,
                    LoopControl::Stop
                ) {
                    cleanup_remaining_batch(&task, &mut batch);
                    return;
                }
            }
        }
    }

    // Drain any control directives enqueued by the final turn in this slice (e.g., ActorTimers).
    while let Some(ctrl) = task.mailbox().try_pop_control() {
        if matches!(
            handle_control_command(
                ctrl,
                &mut task,
                state,
                &mut rt.timers,
                #[cfg(feature = "telegram")]
                rt.album_state.as_deref_mut(),
                #[cfg(feature = "telegram")]
                &scope_seeder,
            )
            .await,
            LoopControl::Stop
        ) {
            return;
        }
    }

    #[cfg(feature = "telegram")]
    sync_album_timer(&mut rt, &runtime, &slot, &shared);

    // 3. Return idle runtime state to ActorSlot and unschedule with a race-free SeqCst recheck.
    task.lease.disarm();
    *slot.runtime_state.lock() = Some(rt);
    slot.scheduled.store(false, Ordering::SeqCst);
    if slot.mailbox.has_pending_work() && !slot.scheduled.swap(true, Ordering::SeqCst) {
        shared.scheduler.push(Arc::clone(&slot), slot.shard_idx);
    }
}

struct WorkerAliveGuard<K, S, E, M, Out>(Arc<SharedScheduler<K, S, E, M, Out>>);

impl<K, S, E, M, Out> Drop for WorkerAliveGuard<K, S, E, M, Out> {
    fn drop(&mut self) {
        self.0.worker_stopped();
    }
}

async fn run_pool_worker<P, I, R, L, K, S, E, D, M, Out>(
    worker_idx: usize,
    scheduler: Arc<SharedScheduler<K, S, E, M, Out>>,
    weak_shared: Weak<Shared<K, S, E, M, Out>>,
    config: Arc<Registry<P, I, R, M, Out, L>>,
    runtime: Handle,
) where
    P: Program<S, E, D, M, Out> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Eq + Hash + Clone + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    Out: Send + 'static,
{
    let _alive = WorkerAliveGuard(Arc::clone(&scheduler));
    let worker_notify = scheduler.worker_notify_arc(worker_idx);
    let mut pending = PendingTurnSet::new(Arc::clone(&worker_notify));
    let mut burst = 0_usize;

    loop {
        let mut progressed = false;

        if pending.has_ready() {
            scheduler.mark_busy(worker_idx);
            let polled = pending.poll_ready(64);
            if polled > 0 {
                progressed = true;
                burst += polled;
            }
        }

        for _ in 0..16 {
            let Some(slot) = scheduler.try_pop(worker_idx) else {
                break;
            };
            scheduler.mark_busy(worker_idx);
            progressed = true;
            burst += 1;
            if let Some(shared) = weak_shared.upgrade() {
                let fut = Box::pin(drive_actor_slice(
                    slot,
                    shared,
                    Arc::clone(&config),
                    runtime.clone(),
                ));
                let _ = pending.drive_or_park(fut);
            }
            if pending.has_ready() {
                burst += pending.poll_ready(16);
            }
        }

        if progressed {
            if burst >= WORKER_YIELD_BUDGET {
                burst = 0;
                yield_now().await;
            }
            continue;
        }

        burst = 0;
        if (scheduler.is_closed() || weak_shared.upgrade().is_none()) && pending.is_empty() {
            break;
        }

        scheduler.enter_idle(worker_idx);
        let mut notified = pin!(worker_notify.notified());
        notified.as_mut().enable();

        if pending.has_ready() {
            scheduler.leave_idle(worker_idx);
            continue;
        }
        if let Some(slot) = scheduler.try_pop(worker_idx) {
            scheduler.leave_idle(worker_idx);
            if let Some(shared) = weak_shared.upgrade() {
                let fut = Box::pin(drive_actor_slice(
                    slot,
                    shared,
                    Arc::clone(&config),
                    runtime.clone(),
                ));
                let _ = pending.drive_or_park(fut);
            }
            continue;
        }
        if (scheduler.is_closed() || weak_shared.upgrade().is_none()) && pending.is_empty() {
            scheduler.leave_idle(worker_idx);
            break;
        }

        notified.await;
        scheduler.leave_idle(worker_idx);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use relega_core::bot::Bot;
    use tokio::task::yield_now;
    use tokio::time::advance;

    use super::{ActorExitReason, HealthStatus, Lease, Registry, SlotState};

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

        let slot = {
            let shard = actors.shared.shard(&key).read();
            let Some(SlotState::Active(entry)) = shard.entries.get(&key) else {
                panic!("active entry");
            };
            Arc::clone(entry)
        };
        let mut stale = Lease {
            slot,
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
        reason = "deliberately holds shard write lock across health() to verify it stays lock-free"
    )]
    async fn health_probe_is_lock_free_even_while_shard_locked() {
        let actors = Registry::keyed(Bot::<(), (), (), u8>::new(()), || (), |key: &u8| Some(*key))
            .start()
            .expect("registry");
        assert_eq!(
            actors.health(Duration::from_secs(1)).await.status,
            HealthStatus::Healthy
        );

        let guard = actors.shared.shard(&1_u8).write();
        let report = actors.health(Duration::from_millis(20)).await;
        assert_eq!(report.status, HealthStatus::Healthy);
        assert_eq!(report.http_status_code(), 200);
        drop(guard);

        assert!(actors.shutdown(Duration::from_secs(1)).await);
        let stopped = actors.health(Duration::from_secs(1)).await;
        assert_eq!(stopped.status, HealthStatus::Unavailable);
        assert_eq!(stopped.http_status_code(), 503);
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

        for _ in 0..3 {
            advance(Duration::from_secs(3)).await;
            yield_now().await;
            let _ = actors.active_wait_attempt(&7).await.expect("control query");
        }
        assert_eq!(actors.len(), 1, "actor should still be live at 9s < 10s");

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
