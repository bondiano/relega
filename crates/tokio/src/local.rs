//! Thread-per-core (`!Send`) actor runtime ([`LocalRegistry`]) running `N` dedicated
//! single-threaded Tokio [`LocalSet`] cores with zero-lock intra-core dispatch and
//! optional per-core network listener tasks (`SO_REUSEPORT` / `hyper`).
//!
//! Each key deterministically maps to core `hash(key) % N`. Messages arriving on the
//! owning core (for example from a per-core `SO_REUSEPORT` HTTP listener) execute via
//! `Rc<RefCell<_>>` with zero mutexes, zero atomics, and zero cross-thread hops.
//! Cross-core and external callers transparently bridge through per-core MPSC channels.

use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::future::{Future, poll_fn};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context as TaskContext, Poll, Waker};
use std::thread::{self, Builder as ThreadBuilder, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use relega_core::bot::{Change, Context, LocalProgram, LocalProgramAdapter, Outcome, Program};
use relega_core::middleware::PanicInfo;
use relega_core::scope::TurnScope;
use rustc_hash::{FxHashMap, FxHasher};
use tokio::runtime::Builder as RuntimeBuilder;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{LocalSet, spawn_blocking, spawn_local, yield_now};
use tokio::time::{interval, timeout};

use crate::lifecycle::AskError;
use crate::registry::{ConfigError, RejectReason, Rejected, Ticket, TurnError};

/// Local (`!Send`) future type returned by per-core listener hooks attached via
/// [`LocalRegistry::with_core_task`].
pub type LocalBoxFuture = Pin<Box<dyn Future<Output = ()>>>;

type CoreTaskFactory<K, S, E, M, Out> =
    Arc<dyn Fn(usize, LocalCoreHandle<K, S, E, M, Out>) -> LocalBoxFuture + Send + Sync>;

type ResultOf<E, Out> = Result<Outcome<Out>, TurnError<E>>;

type RegistryMarker<K, S, E, D, M, Out> = PhantomData<fn() -> (K, S, E, D, M, Out)>;
type RouteFn<M, K> = Arc<dyn Fn(&M) -> Option<K> + Send + Sync>;
type StateProjectFn = Box<dyn FnOnce(&dyn Any) -> Box<dyn Any + Send> + Send>;
type CoreSenderBox<K, E, M, Out> = Box<[mpsc::UnboundedSender<CoreMsg<K, E, M, Out>>]>;

/// Builder for a thread-per-core [`LocalActors`] runtime.
pub struct LocalRegistry<PF, SF, R, K, S, E, D, M, Out = ()> {
    make_program: PF,
    make_state: SF,
    route: R,
    cores: usize,
    mailbox_capacity: usize,
    max_actors_per_core: usize,
    idle_timeout: Option<Duration>,
    core_task: Option<CoreTaskFactory<K, S, E, M, Out>>,
    marker: RegistryMarker<K, S, E, D, M, Out>,
}

impl<PF, SF, R, K, S, E, D, M, Out> fmt::Debug for LocalRegistry<PF, SF, R, K, S, E, D, M, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalRegistry")
            .field("cores", &self.cores)
            .field("mailbox_capacity", &self.mailbox_capacity)
            .field("max_actors_per_core", &self.max_actors_per_core)
            .field("idle_timeout", &self.idle_timeout)
            .finish_non_exhaustive()
    }
}

fn default_core_count() -> usize {
    thread::available_parallelism()
        .map_or(2, NonZeroUsize::get)
        .clamp(1, 64)
}

/// Type alias for the boxed per-core factory created by [`LocalRegistry::from_program`].
pub type SharedProgramFactory<P> =
    Box<dyn Fn(usize) -> LocalProgramAdapter<ArcProgram<P>> + Send + Sync>;

impl<P, SF, R, K, S, E, D, M, Out> LocalRegistry<SharedProgramFactory<P>, SF, R, K, S, E, D, M, Out>
where
    P: Program<S, E, D, M, Out> + 'static,
    S: Sync + 'static,
    D: Sync + 'static,
    M: Sync + 'static,
{
    /// Build a thread-per-core [`LocalRegistry`] directly from any `Send + Sync` [`Program`].
    ///
    /// Automatically adapts `program` via [`LocalProgramAdapter`] so existing Relega
    /// programs run on a shared-nothing thread-per-core runtime with zero changes.
    pub fn from_program(program: P, make_state: SF, route: R) -> Self
    where
        SF: Fn(&K) -> S + Send + Sync + 'static,
        R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    {
        let shared = Arc::new(program);
        let factory: SharedProgramFactory<P> =
            Box::new(move |_| LocalProgramAdapter(ArcProgram(Arc::clone(&shared))));
        LocalRegistry::with_factory(factory, make_state, route)
    }
}

/// Thin `Arc<P>` wrapper implementing [`Program`] so [`LocalRegistry::from_program`] can share
/// one `Send + Sync` program across all core threads without requiring `P: Clone`.
#[doc(hidden)]
pub struct ArcProgram<P>(Arc<P>);

impl<P, S, E, D, M, Out> Program<S, E, D, M, Out> for ArcProgram<P>
where
    P: Program<S, E, D, M, Out>,
{
    #[inline]
    fn dependencies(&self) -> &D {
        self.0.dependencies()
    }

    #[inline]
    fn dispatch(
        &self,
        session: &S,
        update: &M,
    ) -> impl Future<Output = Result<Change<S, Out>, E>> + Send {
        self.0.dispatch(session, update)
    }

    #[inline]
    fn dispatch_in(
        &self,
        ctx: Context<'_, S, D, M>,
    ) -> impl Future<Output = Result<Change<S, Out>, E>> + Send
    where
        S: Sync,
        D: Sync,
        M: Sync,
    {
        self.0.dispatch_in(ctx)
    }
}

impl<PF, SF, R, K, S, E, D, M, Out> LocalRegistry<PF, SF, R, K, S, E, D, M, Out> {
    /// Build a thread-per-core [`LocalRegistry`] with a per-core factory creating a native
    /// `!Send` [`LocalProgram`] on each OS thread.
    pub fn with_factory<P>(make_program: PF, make_state: SF, route: R) -> Self
    where
        PF: Fn(usize) -> P + Send + Sync + 'static,
        P: LocalProgram<S, E, D, M, Out> + 'static,
        SF: Fn(&K) -> S + Send + Sync + 'static,
        R: Fn(&M) -> Option<K> + Send + Sync + 'static,
    {
        Self {
            make_program,
            make_state,
            route,
            cores: default_core_count(),
            mailbox_capacity: 64,
            max_actors_per_core: 250_000,
            idle_timeout: Some(Duration::from_mins(30)),
            core_task: None,
            marker: PhantomData,
        }
    }

    /// Number of dedicated single-threaded OS core runtimes (`1..=64`).
    #[must_use]
    pub fn cores(mut self, count: usize) -> Self {
        self.cores = count.clamp(1, 64);
        self
    }

    /// Maximum queued turns per actor key on its owning core. Default `64`.
    #[must_use]
    pub const fn mailbox_capacity(mut self, count: usize) -> Self {
        self.mailbox_capacity = count;
        self
    }

    /// Maximum live actor sessions stored per core. Default `250,000`.
    #[must_use]
    pub const fn max_actors_per_core(mut self, count: usize) -> Self {
        self.max_actors_per_core = count;
        self
    }

    /// Evict idle sessions on each core after this duration (`None` disables eviction).
    #[must_use]
    pub const fn idle_timeout(mut self, delay: Option<Duration>) -> Self {
        self.idle_timeout = delay;
        self
    }

    /// Attach a per-core `!Send` background task (such as a `SO_REUSEPORT` `hyper` HTTP
    /// listener) spawned directly inside each core's Tokio [`LocalSet`].
    #[must_use]
    pub fn with_core_task<F, Fut>(mut self, factory: F) -> Self
    where
        F: Fn(usize, LocalCoreHandle<K, S, E, M, Out>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + 'static,
        K: 'static,
        S: 'static,
        E: 'static,
        M: 'static,
        Out: 'static,
    {
        self.core_task = Some(Arc::new(move |core_id, handle| {
            Box::pin(factory(core_id, handle))
        }));
        self
    }

    /// Spawn all `N` dedicated core threads and return a thread-safe [`LocalActors`] handle.
    ///
    /// # Errors
    /// Returns [`ConfigError`] if capacity/timeout limits are zero or thread spawning fails.
    pub fn start<P>(self) -> Result<LocalActors<K, S, E, M, Out>, ConfigError>
    where
        PF: Fn(usize) -> P + Send + Sync + 'static,
        P: LocalProgram<S, E, D, M, Out> + 'static,
        SF: Fn(&K) -> S + Send + Sync + 'static,
        R: Fn(&M) -> Option<K> + Send + Sync + 'static,
        K: Clone + Eq + Hash + Send + Sync + 'static,
        S: 'static,
        E: Send + 'static,
        D: 'static,
        M: Send + 'static,
        Out: Send + 'static,
    {
        if self.mailbox_capacity == 0 {
            return Err(ConfigError::Capacity("mailbox_capacity"));
        }
        if self.max_actors_per_core == 0 {
            return Err(ConfigError::Capacity("max_actors_per_core"));
        }
        if self.idle_timeout == Some(Duration::ZERO) {
            return Err(ConfigError::Timeout("idle_timeout"));
        }

        let num_cores = self.cores.max(1);
        let make_program = Arc::new(self.make_program);
        let make_state = Arc::new(self.make_state);
        let route: RouteFn<M, K> = Arc::new(self.route);
        let closed = AtomicBool::new(false);
        let active_actors = AtomicUsize::new(0);
        let in_flight = AtomicUsize::new(0);

        let mut senders = Vec::with_capacity(num_cores);
        let mut receivers = Vec::with_capacity(num_cores);
        for _ in 0..num_cores {
            let (tx, rx) = mpsc::unbounded_channel();
            senders.push(tx);
            receivers.push(rx);
        }

        let bridge = Arc::new(LocalBridge {
            senders: senders.into_boxed_slice(),
            route,
            closed,
            active_actors,
            in_flight,
        });

        let mut joins = Vec::with_capacity(num_cores);
        for (core_id, rx) in receivers.into_iter().enumerate() {
            let bridge_clone = Arc::clone(&bridge);
            let prog_factory = Arc::clone(&make_program);
            let state_factory = Arc::clone(&make_state);
            let mailbox_cap = self.mailbox_capacity;
            let max_actors = self.max_actors_per_core;
            let idle_timeout = self.idle_timeout;
            let core_task = self.core_task.clone();

            let handle = ThreadBuilder::new()
                .name(format!("relega-core-{core_id}"))
                .spawn(move || {
                    run_core_thread(
                        core_id,
                        bridge_clone,
                        rx,
                        prog_factory,
                        state_factory,
                        mailbox_cap,
                        max_actors,
                        idle_timeout,
                        core_task,
                    );
                })
                .map_err(|_| ConfigError::MissingRuntime)?;
            joins.push(handle);
        }

        Ok(LocalActors {
            bridge,
            joins: Arc::new(Mutex::new(joins)),
            marker: PhantomData,
        })
    }
}

struct CoreEnvelope<K, E, M, Out> {
    key: K,
    event: M,
    reply: Option<oneshot::Sender<ResultOf<E, Out>>>,
    is_external: bool,
}

enum CoreMsg<K, E, M, Out> {
    Dispatch(CoreEnvelope<K, E, M, Out>),
    Read {
        key: K,
        project: StateProjectFn,
        reply: oneshot::Sender<Option<Box<dyn Any + Send>>>,
    },
    Shutdown {
        grace: Duration,
        done: oneshot::Sender<bool>,
    },
}

struct LocalBridge<K, E, M, Out> {
    senders: CoreSenderBox<K, E, M, Out>,
    route: RouteFn<M, K>,
    closed: AtomicBool,
    active_actors: AtomicUsize,
    in_flight: AtomicUsize,
}

impl<K: Hash, E, M, Out> LocalBridge<K, E, M, Out> {
    #[inline]
    fn core_for_key(&self, key: &K) -> usize {
        let mut hasher = FxHasher::default();
        key.hash(&mut hasher);
        usize::try_from(hasher.finish()).unwrap_or(0) % self.senders.len()
    }
}

/// Thread-safe handle to a running thread-per-core [`LocalRegistry`].
///
/// Can be cloned across threads and called from any Tokio runtime or blocking thread.
pub struct LocalActors<K, S, E, M, Out = ()> {
    bridge: Arc<LocalBridge<K, E, M, Out>>,
    joins: Arc<Mutex<Vec<JoinHandle<()>>>>,
    marker: PhantomData<fn() -> S>,
}

impl<K, S, E, M, Out> Clone for LocalActors<K, S, E, M, Out> {
    fn clone(&self) -> Self {
        Self {
            bridge: Arc::clone(&self.bridge),
            joins: Arc::clone(&self.joins),
            marker: PhantomData,
        }
    }
}

impl<K, S, E, M, Out> fmt::Debug for LocalActors<K, S, E, M, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalActors")
            .field("cores", &self.bridge.senders.len())
            .field(
                "active_actors",
                &self.bridge.active_actors.load(Ordering::Relaxed),
            )
            .field("in_flight", &self.bridge.in_flight.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl<
    K: Hash + Eq + Send + 'static,
    S: 'static,
    E: Send + 'static,
    M: Send + 'static,
    Out: Send + 'static,
> LocalActors<K, S, E, M, Out>
{
    /// Number of dedicated core threads backing this runtime.
    #[must_use]
    pub fn core_count(&self) -> usize {
        self.bridge.senders.len()
    }

    /// Total live actor sessions across all cores.
    #[must_use]
    pub fn active_len(&self) -> usize {
        self.bridge.active_actors.load(Ordering::Relaxed)
    }

    /// Total turns currently queued or running across all cores.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.bridge.in_flight.load(Ordering::Relaxed)
    }

    /// Extract the routing key for `event`.
    #[must_use]
    pub fn key(&self, event: &M) -> Option<K> {
        (self.bridge.route)(event)
    }

    /// Admit `event` to its owning core and return a [`Ticket`] for observing completion.
    pub fn try_dispatch(&self, event: M) -> Result<Ticket<E, Out>, Rejected<M>> {
        if self.bridge.closed.load(Ordering::Acquire) {
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::Closed,
            });
        }
        let Some(key) = (self.bridge.route)(&event) else {
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::NoKey,
            });
        };
        let core_idx = self.bridge.core_for_key(&key);
        let (tx, rx) = oneshot::channel();
        self.bridge.in_flight.fetch_add(1, Ordering::Relaxed);
        if let Err(send_err) = self.bridge.senders[core_idx].send(CoreMsg::Dispatch(CoreEnvelope {
            key,
            event,
            reply: Some(tx),
            is_external: true,
        })) {
            self.bridge.in_flight.fetch_sub(1, Ordering::Relaxed);
            let CoreMsg::Dispatch(env) = send_err.0 else {
                unreachable!("sent Dispatch");
            };
            return Err(Rejected {
                update: Box::new(env.event),
                reason: RejectReason::Closed,
            });
        }
        Ok(Ticket::from_receiver(rx))
    }

    /// Fire-and-forget dispatch avoiding `oneshot` allocation.
    pub fn try_tell(&self, event: M) -> Result<(), Rejected<M>> {
        if self.bridge.closed.load(Ordering::Acquire) {
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::Closed,
            });
        }
        let Some(key) = (self.bridge.route)(&event) else {
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::NoKey,
            });
        };
        let core_idx = self.bridge.core_for_key(&key);
        self.bridge.in_flight.fetch_add(1, Ordering::Relaxed);
        if let Err(send_err) = self.bridge.senders[core_idx].send(CoreMsg::Dispatch(CoreEnvelope {
            key,
            event,
            reply: None,
            is_external: true,
        })) {
            self.bridge.in_flight.fetch_sub(1, Ordering::Relaxed);
            let CoreMsg::Dispatch(env) = send_err.0 else {
                unreachable!("sent Dispatch");
            };
            return Err(Rejected {
                update: Box::new(env.event),
                reason: RejectReason::Closed,
            });
        }
        Ok(())
    }

    /// Dispatch `event` to its owning core and await a typed reply `Out`.
    pub async fn ask(&self, event: M) -> Result<Out, AskError<E>> {
        let ticket = self
            .try_dispatch(event)
            .map_err(|rej| AskError::Rejected(rej.reason))?;
        let outcome = ticket.await.map_err(AskError::Turn)?;
        outcome.into_reply().ok_or(AskError::NoReply)
    }

    /// Read a cloned snapshot of `key`'s state from its owning core (`None` if absent).
    pub async fn session(&self, key: &K) -> Result<Option<S>, RejectReason>
    where
        K: Clone,
        S: Clone + Send + 'static,
    {
        if self.bridge.closed.load(Ordering::Acquire) {
            return Err(RejectReason::Closed);
        }
        let core_idx = self.bridge.core_for_key(key);
        let (tx, rx) = oneshot::channel();
        let msg = CoreMsg::Read {
            key: key.clone(),
            project: Box::new(|any_state| {
                let s = any_state
                    .downcast_ref::<S>()
                    .expect("local actor state type matches");
                Box::new(s.clone()) as Box<dyn Any + Send>
            }),
            reply: tx,
        };
        if self.bridge.senders[core_idx].send(msg).is_err() {
            return Err(RejectReason::Closed);
        }
        match rx.await {
            Ok(Some(boxed)) => Ok(boxed.downcast::<S>().ok().map(|b| *b)),
            Ok(None) => Ok(None),
            Err(_) => Err(RejectReason::Closed),
        }
    }

    /// Gracefully stop all `N` cores, wait up to `grace` for in-flight work to drain, and
    /// join every core thread cleanly.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        self.bridge.closed.store(true, Ordering::Release);
        let mut acks = Vec::with_capacity(self.bridge.senders.len());
        for sender in &self.bridge.senders {
            let (tx, rx) = oneshot::channel();
            if sender.send(CoreMsg::Shutdown { grace, done: tx }).is_ok() {
                acks.push(rx);
            }
        }
        let mut all_drained = true;
        for rx in acks {
            if !rx.await.unwrap_or(false) {
                all_drained = false;
            }
        }
        let handles = mem::take(&mut *self.joins.lock());
        if !handles.is_empty() {
            let _ = spawn_blocking(move || {
                for handle in handles {
                    let _ = handle.join();
                }
            })
            .await;
        }
        all_drained
    }
}

type LocalDispatchFn<K, E, M, Out> = Rc<dyn Fn(K, M) -> LocalDispatchOutcome<E, Out>>;
type LocalInspectFn<K, S> = Rc<dyn Fn(&K, &mut dyn FnMut(&S)) -> bool>;

/// `!Send` handle passed to per-core background tasks (`with_core_task`) running inside a
/// core's [`LocalSet`].
///
/// Keys owned by this core (`core_for_key(k) == core_id`) bypass MPSC channels and execute
/// directly on core-local `Rc<RefCell<_>>` state with zero locks and zero atomics.
pub struct LocalCoreHandle<K, S, E, M, Out = ()> {
    core_id: usize,
    bridge: Arc<LocalBridge<K, E, M, Out>>,
    local_dispatch: LocalDispatchFn<K, E, M, Out>,
    local_inspect: LocalInspectFn<K, S>,
}

impl<K, S, E, M, Out> Clone for LocalCoreHandle<K, S, E, M, Out> {
    fn clone(&self) -> Self {
        Self {
            core_id: self.core_id,
            bridge: Arc::clone(&self.bridge),
            local_dispatch: Rc::clone(&self.local_dispatch),
            local_inspect: Rc::clone(&self.local_inspect),
        }
    }
}

impl<K, S, E, M, Out> fmt::Debug for LocalCoreHandle<K, S, E, M, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalCoreHandle")
            .field("core_id", &self.core_id)
            .field("cores", &self.bridge.senders.len())
            .finish_non_exhaustive()
    }
}

enum LocalDispatchOutcome<E, Out> {
    /// Completed inline synchronously on the local core with zero allocations/channels.
    Immediate(ResultOf<E, Out>),
    /// Parked on the local core's async queue/future; await `rx` for completion.
    Pending(oneshot::Receiver<ResultOf<E, Out>>),
    /// Rejected due to local mailbox/actor limit.
    Rejected(RejectReason),
}

impl<
    K: Hash + Eq + Send + 'static,
    S: 'static,
    E: Send + 'static,
    M: Send + 'static,
    Out: Send + 'static,
> LocalCoreHandle<K, S, E, M, Out>
{
    /// Zero-based index of this core thread (`0..core_count`).
    #[inline]
    #[must_use]
    pub const fn core_id(&self) -> usize {
        self.core_id
    }

    /// Total number of cores in this [`LocalRegistry`].
    #[inline]
    #[must_use]
    pub fn core_count(&self) -> usize {
        self.bridge.senders.len()
    }

    /// Returns `true` once graceful shutdown has begun.
    #[inline]
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.bridge.closed.load(Ordering::Acquire)
    }

    /// Zero-lock, zero-copy projection of a local actor's state when `key` belongs to this
    /// core and is currently idle; returns `None` otherwise.
    #[inline]
    #[must_use]
    pub fn with_session_local<T>(&self, key: &K, f: impl FnOnce(&S) -> T) -> Option<T> {
        if self.bridge.core_for_key(key) != self.core_id {
            return None;
        }
        let mut f = Some(f);
        let mut out = None;
        let _ = (self.local_inspect)(key, &mut |s| {
            if let Some(cb) = f.take() {
                out = Some(cb(s));
            }
        });
        out
    }

    /// Read a cloned snapshot of a local actor's state synchronously with zero locks when
    /// `key` belongs to this core; returns `None` if `key` belongs to another core or is absent.
    #[inline]
    #[must_use]
    pub fn session_local(&self, key: &K) -> Option<S>
    where
        S: Clone,
    {
        self.with_session_local(key, S::clone)
    }

    /// Dispatch `event` and await a typed reply `Out`.
    ///
    /// When `event`'s key hashes to this core and the actor is sync-ready, executes directly
    /// on the current thread with zero locks, zero atomics, and zero MPSC hops. Otherwise
    /// forwards transparently to the owning core.
    pub async fn ask(&self, event: M) -> Result<Out, AskError<E>> {
        if self.bridge.closed.load(Ordering::Acquire) {
            return Err(AskError::Rejected(RejectReason::Closed));
        }
        let Some(key) = (self.bridge.route)(&event) else {
            return Err(AskError::Rejected(RejectReason::NoKey));
        };
        let target_core = self.bridge.core_for_key(&key);
        if target_core == self.core_id {
            match (self.local_dispatch)(key, event) {
                LocalDispatchOutcome::Immediate(res) => {
                    let outcome = res.map_err(AskError::Turn)?;
                    return outcome.into_reply().ok_or(AskError::NoReply);
                }
                LocalDispatchOutcome::Pending(rx) => {
                    let outcome = rx
                        .await
                        .unwrap_or(Err(TurnError::ActorStopped))
                        .map_err(AskError::Turn)?;
                    return outcome.into_reply().ok_or(AskError::NoReply);
                }
                LocalDispatchOutcome::Rejected(reason) => {
                    return Err(AskError::Rejected(reason));
                }
            }
        }

        // Cross-core hop via owning core's MPSC channel.
        let (tx, rx) = oneshot::channel();
        self.bridge.in_flight.fetch_add(1, Ordering::Relaxed);
        if self.bridge.senders[target_core]
            .send(CoreMsg::Dispatch(CoreEnvelope {
                key,
                event,
                reply: Some(tx),
                is_external: true,
            }))
            .is_err()
        {
            self.bridge.in_flight.fetch_sub(1, Ordering::Relaxed);
            return Err(AskError::Rejected(RejectReason::Closed));
        }
        let outcome = rx
            .await
            .unwrap_or(Err(TurnError::ActorStopped))
            .map_err(AskError::Turn)?;
        outcome.into_reply().ok_or(AskError::NoReply)
    }
}

struct LocalActorEntry<S, E, M, Out> {
    session: Option<S>,
    queue: VecDeque<CoreEnvelope<(), E, M, Out>>,
    busy: bool,
    last_active: Instant,
}

struct CoreRuntime<P, SF, K, S, E, D, M, Out> {
    program: P,
    make_state: Arc<SF>,
    bridge: Arc<LocalBridge<K, E, M, Out>>,
    actors: RefCell<FxHashMap<K, LocalActorEntry<S, E, M, Out>>>,
    mailbox_capacity: usize,
    max_actors: usize,
    pending_tasks: RefCell<usize>,
    marker: PhantomData<fn() -> D>,
}

impl<P, SF, K, S, E, D, M, Out> CoreRuntime<P, SF, K, S, E, D, M, Out>
where
    P: LocalProgram<S, E, D, M, Out> + 'static,
    SF: Fn(&K) -> S + 'static,
    K: Clone + Eq + Hash + 'static,
    S: 'static,
    E: Send + 'static,
    D: 'static,
    M: 'static,
    Out: Send + 'static,
{
    fn dispatch_immediate_or_queue(
        self: &Rc<Self>,
        key: K,
        event: M,
        external_reply: Option<oneshot::Sender<ResultOf<E, Out>>>,
        is_external: bool,
    ) -> LocalDispatchOutcome<E, Out> {
        let (session, scope) = {
            let mut map = self.actors.borrow_mut();
            if let Some(entry) = map.get_mut(&key) {
                if entry.busy {
                    if entry.queue.len() >= self.mailbox_capacity {
                        if is_external {
                            self.bridge.in_flight.fetch_sub(1, Ordering::Relaxed);
                        }
                        if let Some(tx) = external_reply {
                            let _ = tx.send(Err(TurnError::ActorStopped));
                        }
                        return LocalDispatchOutcome::Rejected(RejectReason::Full);
                    }
                    let (reply_tx, reply_rx) = if let Some(tx) = external_reply {
                        (Some(tx), None)
                    } else {
                        let (tx, rx) = oneshot::channel();
                        (Some(tx), Some(rx))
                    };
                    entry.queue.push_back(CoreEnvelope {
                        key: (),
                        event,
                        reply: reply_tx,
                        is_external,
                    });
                    return match reply_rx {
                        Some(rx) => LocalDispatchOutcome::Pending(rx),
                        None => LocalDispatchOutcome::Immediate(Ok(Outcome::Handled)),
                    };
                }
                entry.busy = true;
                (
                    entry
                        .session
                        .take()
                        .expect("idle local actor holds session"),
                    TurnScope::with_route_tracking(false),
                )
            } else {
                if map.len() >= self.max_actors {
                    if is_external {
                        self.bridge.in_flight.fetch_sub(1, Ordering::Relaxed);
                    }
                    return LocalDispatchOutcome::Rejected(RejectReason::ActorLimit);
                }
                let initial = (self.make_state)(&key);
                map.insert(
                    key.clone(),
                    LocalActorEntry {
                        session: None,
                        queue: VecDeque::new(),
                        busy: true,
                        last_active: Instant::now(),
                    },
                );
                self.bridge.active_actors.fetch_add(1, Ordering::Relaxed);
                (initial, TurnScope::with_route_tracking(false))
            }
        };

        let mut fut = Box::pin(drive_local_turn(
            Rc::clone(self),
            key,
            session,
            event,
            scope,
            external_reply,
            is_external,
        ));
        let waker = Waker::noop();
        let mut cx = TaskContext::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(res) => LocalDispatchOutcome::Immediate(res),
            Poll::Pending => {
                let (local_tx, local_rx) = if is_external {
                    (None, None)
                } else {
                    let (tx, rx) = oneshot::channel();
                    (Some(tx), Some(rx))
                };
                *self.pending_tasks.borrow_mut() += 1;
                let core = Rc::clone(self);
                spawn_local(async move {
                    let res = fut.await;
                    if let Some(tx) = local_tx {
                        let _ = tx.send(res);
                    }
                    *core.pending_tasks.borrow_mut() -= 1;
                });
                match local_rx {
                    Some(rx) => LocalDispatchOutcome::Pending(rx),
                    None => LocalDispatchOutcome::Immediate(Ok(Outcome::Handled)),
                }
            }
        }
    }
}

#[expect(
    clippy::type_complexity,
    reason = "core runtime carries all per-core generic actor parameters"
)]
async fn drive_local_turn<P, SF, K, S, E, D, M, Out>(
    core: Rc<CoreRuntime<P, SF, K, S, E, D, M, Out>>,
    key: K,
    mut session: S,
    mut event: M,
    mut scope: TurnScope,
    mut reply: Option<oneshot::Sender<ResultOf<E, Out>>>,
    mut is_external: bool,
) -> ResultOf<E, Out>
where
    P: LocalProgram<S, E, D, M, Out> + 'static,
    SF: Fn(&K) -> S + 'static,
    K: Clone + Eq + Hash + 'static,
    S: 'static,
    E: Send + 'static,
    D: 'static,
    M: 'static,
    Out: Send + 'static,
{
    let mut first_outcome: Option<ResultOf<E, Out>> = None;
    loop {
        let step_result = {
            let ctx =
                Context::with_scope_ref(&session, core.program.dependencies(), &event, &scope);
            let fut = core.program.dispatch_in(ctx);
            let mut pinned = pin!(fut);
            poll_fn(
                |cx| match catch_unwind(AssertUnwindSafe(|| pinned.as_mut().poll(cx))) {
                    Ok(Poll::Ready(out)) => Poll::Ready(Ok(out)),
                    Ok(Poll::Pending) => Poll::Pending,
                    Err(payload) => Poll::Ready(Err(PanicInfo::from_payload(payload.as_ref()))),
                },
            )
            .await
        };

        let outcome: ResultOf<E, Out> = match step_result {
            Ok(Ok(change)) => match change {
                Change::Pass => Ok(Outcome::Unmatched),
                Change::Handled => Ok(Outcome::Handled),
                Change::Set(next) => {
                    session = next;
                    Ok(Outcome::Changed)
                }
                Change::Reply(r) => Ok(Outcome::Replied(r)),
                Change::SetAndReply(next, r) => {
                    session = next;
                    Ok(Outcome::ChangedAndReplied(r))
                }
            },
            Ok(Err(err)) => Err(TurnError::Handler(err)),
            Err(panic_info) => Err(TurnError::Panicked(panic_info)),
        };

        if is_external {
            core.bridge.in_flight.fetch_sub(1, Ordering::Relaxed);
        }
        if let Some(tx) = reply.take() {
            let _ = tx.send(outcome);
            if first_outcome.is_none() {
                first_outcome = Some(Ok(Outcome::Handled));
            }
        } else if first_outcome.is_none() {
            first_outcome = Some(outcome);
        }

        let next_env = {
            let mut map = core.actors.borrow_mut();
            if let Some(entry) = map.get_mut(&key) {
                if let Some(env) = entry.queue.pop_front() {
                    Some(env)
                } else {
                    entry.session = Some(session);
                    entry.busy = false;
                    entry.last_active = Instant::now();
                    return first_outcome.unwrap_or(Ok(Outcome::Handled));
                }
            } else {
                return first_outcome.unwrap_or(Ok(Outcome::Handled));
            }
        };

        let Some(env) = next_env else {
            return first_outcome.unwrap_or(Ok(Outcome::Handled));
        };
        event = env.event;
        reply = env.reply;
        scope = TurnScope::with_route_tracking(false);
        is_external = env.is_external;
    }
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "single-core OS thread entrypoint wiring program factory, state factory, channel, sweeper, and optional core task"
)]
fn run_core_thread<PF, P, SF, K, S, E, D, M, Out>(
    core_id: usize,
    bridge: Arc<LocalBridge<K, E, M, Out>>,
    mut rx: mpsc::UnboundedReceiver<CoreMsg<K, E, M, Out>>,
    make_program: Arc<PF>,
    make_state: Arc<SF>,
    mailbox_capacity: usize,
    max_actors: usize,
    idle_timeout: Option<Duration>,
    core_task: Option<CoreTaskFactory<K, S, E, M, Out>>,
) where
    PF: Fn(usize) -> P + Send + Sync + 'static,
    P: LocalProgram<S, E, D, M, Out> + 'static,
    SF: Fn(&K) -> S + Send + Sync + 'static,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: 'static,
    E: Send + 'static,
    D: 'static,
    M: Send + 'static,
    Out: Send + 'static,
{
    let Ok(rt) = RuntimeBuilder::new_current_thread().enable_all().build() else {
        return;
    };
    let local = LocalSet::new();

    local.block_on(&rt, async move {
        let program = make_program(core_id);
        let core = Rc::new(CoreRuntime {
            program,
            make_state,
            bridge: Arc::clone(&bridge),
            actors: RefCell::new(FxHashMap::default()),
            mailbox_capacity,
            max_actors,
            pending_tasks: RefCell::new(0),
            marker: PhantomData,
        });

        let core_task_handle = core_task.map(|factory| {
            let c_dispatch = Rc::clone(&core);
            let local_dispatch: LocalDispatchFn<K, E, M, Out> = Rc::new(move |key, event| {
                c_dispatch.dispatch_immediate_or_queue(key, event, None, false)
            });
            let c_inspect = Rc::clone(&core);
            let local_inspect: LocalInspectFn<K, S> = Rc::new(move |key, visitor| {
                let map = c_inspect.actors.borrow();
                if let Some(entry) = map.get(key)
                    && let Some(session) = entry.session.as_ref()
                {
                    visitor(session);
                    true
                } else {
                    false
                }
            });
            let handle = LocalCoreHandle {
                core_id,
                bridge: Arc::clone(&bridge),
                local_dispatch,
                local_inspect,
            };
            spawn_local(factory(core_id, handle))
        });

        let sweeper_handle = idle_timeout.map(|idle_limit| {
            let core_sweep = Rc::clone(&core);
            let sweep_period =
                (idle_limit / 4).clamp(Duration::from_millis(20), Duration::from_secs(5));
            spawn_local(async move {
                let mut ticker = interval(sweep_period);
                loop {
                    ticker.tick().await;
                    let now = Instant::now();
                    let mut map = core_sweep.actors.borrow_mut();
                    let before = map.len();
                    map.retain(|_, entry| {
                        entry.busy
                            || !entry.queue.is_empty()
                            || now.saturating_duration_since(entry.last_active) < idle_limit
                    });
                    let evicted = before.saturating_sub(map.len());
                    if evicted > 0 {
                        core_sweep
                            .bridge
                            .active_actors
                            .fetch_sub(evicted, Ordering::Relaxed);
                    }
                }
            })
        });

        let mut shutdown_req: Option<(Duration, oneshot::Sender<bool>)> = None;

        while let Some(msg) = rx.recv().await {
            if handle_core_msg(&core, msg, &mut shutdown_req) {
                break;
            }
            for _ in 0..64 {
                match rx.try_recv() {
                    Ok(next) => {
                        if handle_core_msg(&core, next, &mut shutdown_req) {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if shutdown_req.is_some() {
                break;
            }
        }

        if let Some(h) = core_task_handle {
            h.abort();
        }
        if let Some(h) = sweeper_handle {
            h.abort();
        }

        let drained = if let Some((grace, _)) = &shutdown_req {
            timeout(*grace, async {
                while *core.pending_tasks.borrow() > 0 {
                    yield_now().await;
                }
            })
            .await
            .is_ok()
        } else {
            true
        };

        let remaining_actors = core.actors.borrow().len();
        if remaining_actors > 0 {
            core.actors.borrow_mut().clear();
            core.bridge
                .active_actors
                .fetch_sub(remaining_actors, Ordering::Relaxed);
        }

        if let Some((_, done_tx)) = shutdown_req {
            let _ = done_tx.send(drained);
        }
    });
}

#[expect(
    clippy::type_complexity,
    reason = "core runtime carries all per-core generic actor parameters"
)]
fn handle_core_msg<P, SF, K, S, E, D, M, Out>(
    core: &Rc<CoreRuntime<P, SF, K, S, E, D, M, Out>>,
    msg: CoreMsg<K, E, M, Out>,
    shutdown_req: &mut Option<(Duration, oneshot::Sender<bool>)>,
) -> bool
where
    P: LocalProgram<S, E, D, M, Out> + 'static,
    SF: Fn(&K) -> S + 'static,
    K: Clone + Eq + Hash + 'static,
    S: 'static,
    E: Send + 'static,
    D: 'static,
    M: 'static,
    Out: Send + 'static,
{
    match msg {
        CoreMsg::Dispatch(env) => {
            let _ =
                core.dispatch_immediate_or_queue(env.key, env.event, env.reply, env.is_external);
            false
        }
        CoreMsg::Read {
            key,
            project,
            reply,
        } => {
            let val = core
                .actors
                .borrow()
                .get(&key)
                .and_then(|e| e.session.as_ref())
                .map(|s| project(s as &dyn Any));
            let _ = reply.send(val);
            false
        }
        CoreMsg::Shutdown { grace, done } => {
            *shutdown_req = Some((grace, done));
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::convert::Infallible;
    use std::future::ready;
    use std::rc::Rc;

    use relega_core::bot::{Bot, LocalBot, LocalPlugin, Plugin};
    use tokio::time::sleep;

    use super::*;

    struct NonSendDeps {
        // Rc<Cell<u64>> is deliberately `!Send` and `!Sync`!
        core_hits: Rc<Cell<u64>>,
    }

    struct LocalCounterPlugin;

    impl LocalPlugin<u64, Infallible, NonSendDeps, (u64, u64), u64> for LocalCounterPlugin {
        fn handle(
            &self,
            ctx: Context<'_, u64, NonSendDeps, (u64, u64)>,
        ) -> impl Future<Output = Result<Change<u64, u64>, Infallible>> {
            ctx.deps.core_hits.set(ctx.deps.core_hits.get() + 1);
            let next = ctx.session + ctx.update.1;
            ready(Ok(Change::SetAndReply(next, next)))
        }
    }

    #[tokio::test]
    async fn local_registry_runs_non_send_local_program_across_cores() {
        let actors = LocalRegistry::with_factory(
            |_core_id| {
                LocalBot::new(NonSendDeps {
                    core_hits: Rc::new(Cell::new(0)),
                })
                .plugin(LocalCounterPlugin)
            },
            |_key: &u64| 0_u64,
            |ev: &(u64, u64)| Some(ev.0),
        )
        .cores(2)
        .start()
        .expect("start local registry");

        assert_eq!(actors.core_count(), 2);
        for key in 0..32_u64 {
            assert_eq!(actors.ask((key, 10)).await.expect("ask 10"), 10);
            assert_eq!(actors.ask((key, 5)).await.expect("ask 5"), 15);
            assert_eq!(actors.session(&key).await, Ok(Some(15)));
        }
        assert_eq!(actors.active_len(), 32);
        assert!(actors.shutdown(Duration::from_secs(2)).await);
        assert_eq!(actors.active_len(), 0);
    }

    struct SendCounterPlugin;

    impl Plugin<u64, Infallible, (), (u64, u64), u64> for SendCounterPlugin {
        fn handle(
            &self,
            ctx: Context<'_, u64, (), (u64, u64)>,
        ) -> impl Future<Output = Result<Change<u64, u64>, Infallible>> + Send {
            let next = ctx.session + ctx.update.1;
            ready(Ok(Change::SetAndReply(next, next)))
        }
    }

    #[tokio::test]
    async fn local_registry_from_send_program_and_per_core_task_hook() {
        let program = Bot::new(()).plugin(SendCounterPlugin);
        let core_tasks_ran = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&core_tasks_ran);

        let actors =
            LocalRegistry::from_program(program, |_key: &u64| 1_u64, |ev: &(u64, u64)| Some(ev.0))
                .cores(2)
                .with_core_task(move |core_id, handle| {
                    let c = Arc::clone(&counter);
                    async move {
                        let k_first = core_id as u64;
                        let r1 = handle.ask((k_first, 4)).await.expect("ask 1");
                        let r2 = handle.ask((k_first + 100, 9)).await.expect("ask 2");
                        assert!(r1 >= 5);
                        assert!(r2 >= 10);
                        // Verify zero-lock local session read for at least one key owned by this core.
                        let mut found_local = false;
                        for probe in 0..16_u64 {
                            if handle.ask((probe, 1)).await.is_ok()
                                && handle.session_local(&probe).is_some()
                            {
                                found_local = true;
                                break;
                            }
                        }
                        assert!(
                            found_local,
                            "expected at least one local key on core {core_id}"
                        );
                        c.fetch_add(1, Ordering::SeqCst);
                    }
                })
                .start()
                .expect("start");

        for _ in 0..50 {
            if core_tasks_ran.load(Ordering::SeqCst) == 2 {
                break;
            }
            sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(core_tasks_ran.load(Ordering::SeqCst), 2);
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    }
}
