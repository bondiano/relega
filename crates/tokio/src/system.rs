//! Type-erased [`DynActors`] handles and multi-registry [`ActorSystem`] coordination
//! for combined health probing, graceful shutdown, and live actor inspection.

use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parking_lot::RwLock;
use relega_core::bot::Program;
#[cfg(feature = "serde")]
use serde::Serialize;
use tokio::sync::watch;

use crate::inspector::{ActorInspection, RegistrySummary, StageCount, TurnRecord};
use crate::lifecycle::{ActorLifecycle, AskError};
use crate::mailbox::Priority;
use crate::registry::{Actors, Initialize, Registry, Rejected, Ticket};
use crate::telemetry::{HealthReport, HealthStatus};

/// Boxed `Send` future alias used across erased runtime boundaries.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

trait ErasedActors<K, M, E, Out>: Send + Sync {
    fn try_dispatch(&self, update: M) -> Result<Ticket<E, Out>, Rejected<M>>;
    fn try_dispatch_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> Result<Ticket<E, Out>, Rejected<M>>;
    fn try_tell(&self, update: M) -> Result<(), Rejected<M>>;
    fn try_tell_with_priority(&self, update: M, priority: Priority) -> Result<(), Rejected<M>>;
    fn ask(&self, update: M) -> BoxFuture<'_, Result<Out, AskError<E>>>;
    fn ask_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> BoxFuture<'_, Result<Out, AskError<E>>>;
    fn health(&self, probe_timeout: Duration) -> BoxFuture<'_, HealthReport>;
    fn shutdown(&self, grace: Duration) -> BoxFuture<'_, bool>;
    fn len(&self) -> usize;
    fn active_len(&self) -> usize;
    fn in_flight(&self) -> usize;
    fn is_closed(&self) -> bool;
    fn summary(&self) -> RegistrySummary;
    fn stage_histogram(&self) -> Vec<StageCount>;
    fn top_by_queue(&self, limit: usize) -> Vec<ActorInspection<K>>;
    fn stuck_turns(&self, threshold: Duration) -> Vec<ActorInspection<K>>;
    fn inspect_actor(&self, key: &K) -> Option<ActorInspection<K>>;
    fn flight_recorder(&self, key: &K) -> Option<Vec<TurnRecord>>;
    fn admin_evict<'a>(&'a self, key: &'a K) -> BoxFuture<'a, bool>;
    fn admin_unquarantine(&self, key: &K) -> bool;
}

impl<P, I, R, L, K, S, E, D, M, Out> ErasedActors<K, M, E, Out>
    for Actors<Registry<P, I, R, M, Out, L>, K, S, E, D, M, Out>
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
    fn try_dispatch(&self, update: M) -> Result<Ticket<E, Out>, Rejected<M>> {
        Actors::try_dispatch(self, update)
    }

    fn try_dispatch_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> Result<Ticket<E, Out>, Rejected<M>> {
        Actors::try_dispatch_with_priority(self, update, priority)
    }

    fn try_tell(&self, update: M) -> Result<(), Rejected<M>> {
        Actors::try_tell(self, update)
    }

    fn try_tell_with_priority(&self, update: M, priority: Priority) -> Result<(), Rejected<M>> {
        Actors::try_tell_with_priority(self, update, priority)
    }

    fn ask(&self, update: M) -> BoxFuture<'_, Result<Out, AskError<E>>> {
        Box::pin(Actors::ask(self, update))
    }

    fn ask_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> BoxFuture<'_, Result<Out, AskError<E>>> {
        Box::pin(Actors::ask_with_priority(self, update, priority))
    }

    fn health(&self, probe_timeout: Duration) -> BoxFuture<'_, HealthReport> {
        Box::pin(Actors::health(self, probe_timeout))
    }

    fn shutdown(&self, grace: Duration) -> BoxFuture<'_, bool> {
        Box::pin(Actors::shutdown(self, grace))
    }

    fn len(&self) -> usize {
        Actors::len(self)
    }

    fn active_len(&self) -> usize {
        Actors::active_len(self)
    }

    fn in_flight(&self) -> usize {
        Actors::in_flight(self)
    }

    fn is_closed(&self) -> bool {
        Actors::is_closed(self)
    }

    fn summary(&self) -> RegistrySummary {
        Actors::summary(self)
    }

    fn stage_histogram(&self) -> Vec<StageCount> {
        Actors::stage_histogram(self)
    }

    fn top_by_queue(&self, limit: usize) -> Vec<ActorInspection<K>> {
        Actors::top_by_queue(self, limit)
    }

    fn stuck_turns(&self, threshold: Duration) -> Vec<ActorInspection<K>> {
        Actors::stuck_turns(self, threshold)
    }

    fn inspect_actor(&self, key: &K) -> Option<ActorInspection<K>> {
        Actors::inspect_actor(self, key)
    }

    fn flight_recorder(&self, key: &K) -> Option<Vec<TurnRecord>> {
        Actors::flight_recorder(self, key)
    }

    fn admin_evict<'a>(&'a self, key: &'a K) -> BoxFuture<'a, bool> {
        Box::pin(Actors::admin_evict(self, key))
    }

    fn admin_unquarantine(&self, key: &K) -> bool {
        Actors::admin_unquarantine(self, key)
    }
}

/// Cheaply cloneable, type-erased [`Actors`] handle hiding the concrete `Program`,
/// `Initialize`, routing closure, dependencies, and `ActorLifecycle` types.
///
/// Obtain one via [`Actors::erased`] so actor registries can be stored cleanly in
/// application structs and typed `#[actor]` client handles without custom wrapper traits.
pub struct DynActors<K, M, E, Out = ()> {
    inner: Arc<dyn ErasedActors<K, M, E, Out>>,
}

impl<K, M, E, Out> Clone for DynActors<K, M, E, Out> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<K, M, E, Out> fmt::Debug for DynActors<K, M, E, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynActors")
            .field("len", &self.len())
            .field("in_flight", &self.in_flight())
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl<K, M, E, Out> DynActors<K, M, E, Out> {
    #[expect(
        clippy::type_complexity,
        reason = "generic Registry<P, I, R, M, Out, L> parameters are forwarded from Actors"
    )]
    pub(crate) fn from_actors<P, I, R, L, S, D>(
        actors: Actors<Registry<P, I, R, M, Out, L>, K, S, E, D, M, Out>,
    ) -> Self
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
        Self {
            inner: Arc::new(actors),
        }
    }

    /// Admit without waiting for another handler or for any queue to drain.
    pub fn try_dispatch(&self, update: M) -> Result<Ticket<E, Out>, Rejected<M>> {
        self.inner.try_dispatch(update)
    }

    /// Admit with an explicit scheduling [`Priority`].
    pub fn try_dispatch_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> Result<Ticket<E, Out>, Rejected<M>> {
        self.inner.try_dispatch_with_priority(update, priority)
    }

    /// Fire-and-forget dispatch avoiding `oneshot` channel allocation.
    pub fn try_tell(&self, update: M) -> Result<(), Rejected<M>> {
        self.inner.try_tell(update)
    }

    /// Fire-and-forget dispatch with an explicit [`Priority`].
    pub fn try_tell_with_priority(&self, update: M, priority: Priority) -> Result<(), Rejected<M>> {
        self.inner.try_tell_with_priority(update, priority)
    }

    /// Dispatch `update` and await a typed reply `Out`.
    pub async fn ask(&self, update: M) -> Result<Out, AskError<E>> {
        self.inner.ask(update).await
    }

    /// Dispatch `update` at `priority` and await a typed reply `Out`.
    pub async fn ask_with_priority(
        &self,
        update: M,
        priority: Priority,
    ) -> Result<Out, AskError<E>> {
        self.inner.ask_with_priority(update, priority).await
    }

    /// Lock-free health probe against the underlying actor registry.
    pub async fn health(&self, probe_timeout: Duration) -> HealthReport {
        self.inner.health(probe_timeout).await
    }

    /// Gracefully stop and drain the underlying actor registry within `grace`.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        self.inner.shutdown(grace).await
    }

    /// Number of live owners, including initializing actors.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    /// Whether there are no live owners.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of currently live actors.
    #[must_use]
    pub fn active_len(&self) -> usize {
        self.inner.active_len()
    }

    /// Total admitted events currently in flight.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.inner.in_flight()
    }

    /// Whether intake has ended.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }

    /// Aggregated live summary of registry capacity, queues, quarantines, and stage funnel.
    #[must_use]
    pub fn summary(&self) -> RegistrySummary {
        self.inner.summary()
    }

    /// Count of live actors grouped by stage name.
    #[must_use]
    pub fn stage_histogram(&self) -> Vec<StageCount> {
        self.inner.stage_histogram()
    }

    /// Top `limit` actors ordered by descending mailbox queue depth.
    #[must_use]
    pub fn top_by_queue(&self, limit: usize) -> Vec<ActorInspection<K>> {
        self.inner.top_by_queue(limit)
    }

    /// Live actors whose currently executing turn has exceeded `threshold`.
    #[must_use]
    pub fn stuck_turns(&self, threshold: Duration) -> Vec<ActorInspection<K>> {
        self.inner.stuck_turns(threshold)
    }

    /// Point-in-time inspection snapshot for a single actor key.
    #[must_use]
    pub fn inspect_actor(&self, key: &K) -> Option<ActorInspection<K>> {
        self.inner.inspect_actor(key)
    }

    /// Snapshot the opt-in flight recorder ring buffer for `key`.
    #[must_use]
    pub fn flight_recorder(&self, key: &K) -> Option<Vec<TurnRecord>> {
        self.inner.flight_recorder(key)
    }

    /// Request immediate graceful eviction (`on_evict`) of `key`.
    pub async fn admin_evict(&self, key: &K) -> bool {
        self.inner.admin_evict(key).await
    }

    /// Immediately lift quarantine and reset restart history for `key`.
    pub fn admin_unquarantine(&self, key: &K) -> bool {
        self.inner.admin_unquarantine(key)
    }
}

/// Compact serializable view of one active actor returned in [`SystemInspectorSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct QueueActorSnapshot {
    /// Human-readable actor key.
    pub key: String,
    /// Pending turns waiting in this actor's mailbox.
    pub mailbox_len: usize,
    /// Configured mailbox capacity.
    pub mailbox_capacity: usize,
    /// Total completed turns on this actor.
    pub turns_total: u64,
    /// Total turn errors.
    pub errors_total: u64,
    /// Active `Scene` stage name, if configured.
    pub stage_name: Option<String>,
    /// Number of currently armed in-memory [`crate::ActorTimers`].
    pub active_timers: usize,
    /// Elapsed milliseconds of the currently running turn, if busy.
    pub current_turn_elapsed_ms: Option<u64>,
    /// Most recent flight-recorder turns captured for this actor.
    pub recent_turns: Vec<TurnRecord>,
}

/// Per-registry live diagnostic snapshot inside [`SystemInspectorSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct ComponentInspectorSnapshot {
    /// Component name registered in [`ActorSystem`].
    pub name: String,
    /// Registry capacity, queue, and stage funnel summary.
    pub summary: RegistrySummary,
    /// Top actors by queue depth (including recent flight-recorder turns).
    pub top_actors: Vec<QueueActorSnapshot>,
}

/// Combined live inspector payload across all components registered in [`ActorSystem`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct SystemInspectorSnapshot {
    /// Whether the system is currently draining for shutdown.
    pub draining: bool,
    /// Total active WebSocket / live topic subscriptions reported by hub components.
    pub live_subscribers: usize,
    /// Per-registry live summaries, stage histograms, top queues, and flight-recorder turns.
    pub registries: Vec<ComponentInspectorSnapshot>,
}

/// Lifecycle, health, and live introspection contract implemented by actor registries,
/// [`DynActors`], [`crate::hub::TopicHub`], and durable actor pools registered in [`ActorSystem`].
pub trait SystemComponent: Send + Sync {
    /// Probe the component's health; returning `None` excludes non-registry helpers from health totals.
    fn health(&self, probe_timeout: Duration) -> BoxFuture<'_, Option<HealthReport>>;

    /// Gracefully drain/stop the component within `grace`.
    fn shutdown(&self, grace: Duration) -> BoxFuture<'_, bool>;

    /// Optional live registry summary and top actors for [`ActorSystem::inspector_snapshot`].
    fn inspect(&self, _name: &str, _top_limit: usize) -> Option<ComponentInspectorSnapshot> {
        None
    }

    /// Optional live subscriber count (reported by [`crate::hub::TopicHub`]).
    fn live_subscribers(&self) -> usize {
        0
    }
}

impl<K, M, E, Out> SystemComponent for DynActors<K, M, E, Out>
where
    K: fmt::Debug + Send + Sync + 'static,
    M: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
{
    fn health(&self, probe_timeout: Duration) -> BoxFuture<'_, Option<HealthReport>> {
        Box::pin(async move { Some(DynActors::health(self, probe_timeout).await) })
    }

    fn shutdown(&self, grace: Duration) -> BoxFuture<'_, bool> {
        Box::pin(DynActors::shutdown(self, grace))
    }

    fn inspect(&self, name: &str, top_limit: usize) -> Option<ComponentInspectorSnapshot> {
        let summary = self.summary();
        let top_actors = self
            .top_by_queue(top_limit)
            .into_iter()
            .map(|a| {
                let recent_turns = self
                    .flight_recorder(&a.key)
                    .map(|mut turns| {
                        let keep = turns.len().saturating_sub(5);
                        turns.drain(..keep);
                        turns
                    })
                    .unwrap_or_default();
                QueueActorSnapshot {
                    key: format!("{:?}", a.key),
                    mailbox_len: a.mailbox_len,
                    mailbox_capacity: a.mailbox_capacity,
                    turns_total: a.turns_total,
                    errors_total: a.errors_total,
                    stage_name: a.stage_name,
                    active_timers: a.active_timers,
                    current_turn_elapsed_ms: a.current_turn_elapsed_ms,
                    recent_turns,
                }
            })
            .collect();
        Some(ComponentInspectorSnapshot {
            name: name.to_owned(),
            summary,
            top_actors,
        })
    }
}

struct RegisteredComponent {
    name: String,
    component: Arc<dyn SystemComponent>,
}

struct ActorSystemInner {
    components: RwLock<Vec<RegisteredComponent>>,
    draining: AtomicBool,
    shutdown_tx: watch::Sender<bool>,
}

/// Coordinates health probes, live introspection, and ordered graceful shutdown across
/// multiple actor registries and live subscriber hubs.
#[derive(Clone)]
pub struct ActorSystem {
    inner: Arc<ActorSystemInner>,
}

impl Default for ActorSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ActorSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActorSystem")
            .field("components", &self.inner.components.read().len())
            .field("draining", &self.is_draining())
            .finish()
    }
}

impl ActorSystem {
    /// Create a fresh empty [`ActorSystem`].
    #[must_use]
    pub fn new() -> Self {
        let (shutdown_tx, _) = watch::channel(false);
        Self {
            inner: Arc::new(ActorSystemInner {
                components: RwLock::new(Vec::new()),
                draining: AtomicBool::new(false),
                shutdown_tx,
            }),
        }
    }

    /// Register a named [`SystemComponent`] (for example a [`DynActors`], [`crate::hub::TopicHub`],
    /// or [`crate::DurableActors`]). Components shut down in registration order.
    pub fn register<C: SystemComponent + 'static>(
        &self,
        name: impl Into<String>,
        component: C,
    ) -> &Self {
        self.inner.components.write().push(RegisteredComponent {
            name: name.into(),
            component: Arc::new(component),
        });
        self
    }

    /// Subscribe to the system-wide graceful shutdown watch channel.
    #[must_use]
    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.inner.shutdown_tx.subscribe()
    }

    /// Whether graceful shutdown has started.
    #[must_use]
    pub fn is_draining(&self) -> bool {
        self.inner.draining.load(Ordering::Acquire)
    }

    /// Aggregate health across all registered actor registries.
    pub async fn health(&self, probe_timeout: Duration) -> HealthReport {
        let snapshot: Vec<Arc<dyn SystemComponent>> = self
            .inner
            .components
            .read()
            .iter()
            .map(|c| Arc::clone(&c.component))
            .collect();

        let mut worst = if self.is_draining() {
            HealthStatus::Draining
        } else {
            HealthStatus::Healthy
        };
        let mut sessions = 0;
        let mut in_flight = 0;
        let mut limit = 0;

        for comp in snapshot {
            if let Some(report) = comp.health(probe_timeout).await {
                worst = merge_health_status(worst, report.status);
                sessions += report.sessions;
                in_flight += report.in_flight;
                limit += report.limit;
            }
        }

        HealthReport {
            status: worst,
            sessions,
            in_flight,
            limit,
        }
    }

    /// Collect a combined live inspector snapshot across all registered registries and hubs.
    #[must_use]
    pub fn inspector_snapshot(&self, top_limit: usize) -> SystemInspectorSnapshot {
        let components = self.inner.components.read();
        let mut registries = Vec::new();
        let mut live_subscribers = 0;
        for entry in components.iter() {
            live_subscribers += entry.component.live_subscribers();
            if let Some(snap) = entry.component.inspect(&entry.name, top_limit) {
                registries.push(snap);
            }
        }
        SystemInspectorSnapshot {
            draining: self.is_draining(),
            live_subscribers,
            registries,
        }
    }

    /// Signal shutdown to all listeners and drain every registered component in order.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        self.inner.draining.store(true, Ordering::Release);
        self.inner.shutdown_tx.send_replace(true);

        let snapshot: Vec<Arc<dyn SystemComponent>> = self
            .inner
            .components
            .read()
            .iter()
            .map(|c| Arc::clone(&c.component))
            .collect();

        let mut all_clean = true;
        for comp in snapshot {
            if !comp.shutdown(grace).await {
                all_clean = false;
            }
        }
        all_clean
    }
}

const fn merge_health_status(a: HealthStatus, b: HealthStatus) -> HealthStatus {
    const fn rank(status: HealthStatus) -> u8 {
        match status {
            HealthStatus::Healthy => 0,
            HealthStatus::Overloaded => 1,
            HealthStatus::Draining => 2,
            HealthStatus::Unavailable => 3,
        }
    }
    if rank(b) > rank(a) { b } else { a }
}
