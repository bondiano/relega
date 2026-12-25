//! Local ownership, bounded admission and actor lifetimes.

use std::{
    any::Any,
    collections::HashMap,
    error, fmt,
    future::ready,
    hash::Hash,
    marker::PhantomData,
    mem,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
    task::{Context, Poll},
    time::Duration,
};

#[cfg(feature = "telegram")]
use relega_client::model::Update;
use relega_core::bot::{Actor, DefaultEvent, Outcome, Program};
use thiserror::Error;
use tokio::{
    runtime::Handle,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::JoinSet,
    time::timeout,
};

#[cfg(feature = "telegram")]
use crate::{SessionKey, by_chat_and_sender};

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
    /// Intake has stopped.
    #[error("registry closed")]
    Closed,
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

type ResultOf<E> = Result<Outcome, TurnError<E>>;

/// Completion of one admitted turn. Dropping this handle only stops observing it.
#[must_use = "await the ticket to observe the turn, or explicitly drop it for fire-and-forget"]
pub struct Ticket<E>(oneshot::Receiver<ResultOf<E>>);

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
            event: PhantomData,
        }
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
    pub const fn turn_timeout(mut self, delay: Duration) -> Self {
        self.limits.turn = Some(delay);
        self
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
        D: 'static,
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
        ] {
            if value == Some(Duration::ZERO) {
                return Err(ConfigError::Timeout(name));
            }
        }
        Ok(Actors {
            runtime: Handle::try_current().map_err(|_| ConfigError::MissingRuntime)?,
            config: Arc::new(self),
            shared: Arc::new(Shared {
                slots: Mutex::new(Slots {
                    entries: HashMap::new(),
                    workers: JoinSet::new(),
                    closed: false,
                    #[cfg(feature = "telegram")]
                    polling: false,
                }),
                permits: Arc::new(Semaphore::new(limits.in_flight)),
                changed: watch::channel(()).0,
                shutdown: OnceLock::new(),
                close: Notify::new(),
            }),
            dependencies: PhantomData,
        })
    }
}

/// Cheaply cloned entry point for manual dispatch and polling.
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
            config: self.config.clone(),
            shared: self.shared.clone(),
            dependencies: PhantomData,
        }
    }
}

struct Shared<K, S, E, M> {
    slots: Mutex<Slots<K, S, E, M>>,
    shutdown: OnceLock<watch::Receiver<Option<bool>>>,
    close: Notify,
    permits: Arc<Semaphore>,
    changed: watch::Sender<()>,
}

struct Slots<K, S, E, M> {
    entries: HashMap<K, Entry<S, E, M>>,
    workers: JoinSet<()>,
    closed: bool,
    #[cfg(feature = "telegram")]
    polling: bool,
}

impl<K, S, E, M> Shared<K, S, E, M> {
    fn lock(&self) -> MutexGuard<'_, Slots<K, S, E, M>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Entry<S, E, M> {
    sender: mpsc::Sender<Command<S, E, M>>,
    owner: Arc<()>,
}

enum Command<S, E, M> {
    Turn(Box<M>, oneshot::Sender<ResultOf<E>>, Permit),
    Read(fn(&S) -> S, oneshot::Sender<S>),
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

struct Lease<K: Eq + Hash, S, E, M> {
    key: K,
    owner: Arc<()>,
    shared: Weak<Shared<K, S, E, M>>,
}

impl<K: Eq + Hash, S, E, M> Lease<K, S, E, M> {
    // Admission and idle eviction must see the same mailbox under the same lock.
    fn retire(&self, idle: bool) -> bool {
        let Some(shared) = self.shared.upgrade() else {
            return true;
        };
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
        true
    }
}

impl<K: Eq + Hash, S, E, M> Drop for Lease<K, S, E, M> {
    fn drop(&mut self) {
        self.retire(false);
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
    D: 'static,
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
        self.config.limits.in_flight - self.available()
    }

    /// Number of free admission slots across all keys.
    pub fn available(&self) -> usize {
        self.shared.permits.available_permits()
    }

    /// Whether intake has ended.
    pub fn is_closed(&self) -> bool {
        self.shared.lock().closed
    }

    /// Compute the configured key without creating an actor.
    pub fn key(&self, update: &M) -> Option<K> {
        (self.config.route)(update)
    }

    /// Admit without waiting for another handler or for any queue to drain.
    pub fn try_dispatch(&self, update: M) -> Result<Ticket<E>, Rejected<M>> {
        let Some(key) = self.key(&update) else {
            return Err(Rejected {
                update: Box::new(update),
                reason: RejectReason::NoKey,
            });
        };
        self.admit(key, Box::new(update))
    }

    pub(crate) fn admit(&self, key: K, update: Box<M>) -> Result<Ticket<E>, Rejected<M>> {
        let mut slots = self.shared.lock();
        if slots.closed {
            return Err(Rejected {
                update,
                reason: RejectReason::Closed,
            });
        }
        let turn = |update| {
            let Ok(slot) = self.shared.permits.clone().try_acquire_owned() else {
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
            Ok((Command::Turn(update, reply, permit), Ticket(result)))
        };
        if let Some(entry) = slots.entries.get(&key) {
            match entry.sender.try_reserve() {
                Ok(space) => {
                    let (command, ticket) = turn(update)?;
                    space.send(command);
                    return Ok(ticket);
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
        let (first, ticket) = turn(update)?;
        let (sender, receiver) = mpsc::channel(self.config.limits.mailbox);
        let owner = Arc::new(());
        let lease = Lease {
            key: key.clone(),
            owner: owner.clone(),
            shared: Arc::downgrade(&self.shared),
        };
        slots.entries.insert(key, Entry { sender, owner });
        // The first turn occupies the actor itself. The full queue is available
        // to followers even while the asynchronous loader is suspended.
        let config = self.config.clone();
        let changed = self.shared.changed.clone();
        slots.workers.spawn_on(
            async move {
                run_actor(&config, lease, first, receiver, &changed).await;
            },
            &self.runtime,
        );
        Ok(ticket)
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

    #[cfg(feature = "telegram")]
    pub(crate) fn claim_poller(&self) -> Result<(), ConfigError> {
        let mut slots = self.shared.lock();
        if slots.closed {
            return Err(ConfigError::Closed);
        }
        if slots.polling {
            return Err(ConfigError::AlreadyPolling);
        }
        slots.polling = true;
        Ok(())
    }

    #[cfg(feature = "telegram")]
    pub(crate) async fn closing(&self) {
        self.shared.close.notified().await;
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.shared.changed.subscribe()
    }

    /// Close all senders, then join workers. Returns false if the deadline forced cancellation.
    /// The first call sets the deadline. Cancelling a waiter never aborts draining.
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
            self.shared.close.notify_one();
            slots.entries.clear();
            self.shared.changed.send_replace(());
            mem::take(&mut slots.workers)
        };
        // The task owns the JoinSet so losing a select! race in the caller
        // cannot drop it and silently abort work accepted by another caller.
        let (finished, result) = watch::channel(None);
        self.runtime.spawn(async move {
            let drained = timeout(grace, async { while tasks.join_next().await.is_some() {} })
                .await
                .is_ok();
            if !drained {
                tasks.shutdown().await;
            }
            finished.send_replace(Some(drained));
        });
        result
    }
}

async fn run_actor<P, I, R, K, S, E, D, M: 'static>(
    config: &Registry<P, I, R, M>,
    lease: Lease<K, S, E, M>,
    first: Command<S, E, M>,
    mut queue: mpsc::Receiver<Command<S, E, M>>,
    changed: &watch::Sender<()>,
) where
    P: Program<S, E, D, M>,
    I: Initialize<K, S, E>,
    K: Eq + Hash + Clone,
{
    let loaded = timeout(
        config.limits.init,
        config.init.initialize(lease.key.clone()),
    )
    .await;
    let mut actor = match loaded
        .map_err(|_| TurnError::InitTimeout)
        .and_then(|r| r.map_err(TurnError::Initialize))
    {
        Ok(session) => Actor::new(session),
        Err(reason) => {
            lease.retire(false);
            if let Command::Turn(update, reply, permit) = first {
                tracing::error!(
                    update_id = update_id(update.as_ref()),
                    "session initialization failed"
                );
                drop(permit);
                let _ = reply.send(Err(reason));
            }
            return;
        }
    };
    let mut next = Some(first);
    loop {
        let command = if let Some(command) = next.take() {
            command
        } else {
            let command = match config.limits.idle {
                Some(delay) => match timeout(delay, queue.recv()).await {
                    Ok(message) => message,
                    Err(_) if lease.retire(true) => return,
                    Err(_) => continue,
                },
                None => queue.recv().await,
            };
            let Some(command) = command else { return };
            changed.send_replace(());
            command
        };
        match command {
            Command::Read(copy, tx) => {
                let _ = tx.send(copy(actor.session()));
            }
            Command::Turn(update, tx, permit) => {
                let turn = actor.receive(&config.program, &update);
                let result = match config.limits.turn {
                    Some(delay) => timeout(delay, turn)
                        .await
                        .map_err(|_| TurnError::Timeout)
                        .and_then(|r| r.map_err(TurnError::Handler)),
                    None => turn.await.map_err(TurnError::Handler),
                };
                if result.is_err() {
                    tracing::error!(
                        update_id = update_id(update.as_ref()),
                        "chat handler failed"
                    );
                }
                drop(permit);
                let _ = tx.send(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use relega_core::bot::Bot;

    use super::{Lease, Registry};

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
        let stale = Lease {
            owner: actors.shared.lock().entries[&key].owner.clone(),
            key,
            shared: Arc::downgrade(&actors.shared),
        };
        assert!(stale.retire(true));
        let ticket = actors.try_dispatch(update).expect("replace");
        drop(stale);
        ticket.await.expect("successor");
        assert_eq!(actors.session(&key).await.expect("snapshot"), Some(()));
        assert!(actors.shutdown(Duration::from_secs(1)).await);
    }
}
