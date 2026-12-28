//! Actor lifecycle hooks, panic policies, typed `ask` errors, actor-to-actor
//! `SelfHandle`, and keyed in-memory `ActorTimers`.

use std::fmt;
use std::future::{Future, ready};
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use relega_core::bot::Context;
use relega_core::middleware::PanicInfo;
use relega_core::router::{FromContext, Routable};
use relega_core::scope::TurnScope;
use thiserror::Error;

use crate::mailbox::Priority;
use crate::{RejectReason, Rejected, TurnError};

/// Default maximum actor-to-actor dispatch hop depth before rejecting with [`RejectReason::HopLimit`].
pub const DEFAULT_MAX_HOP_DEPTH: u16 = 16;

/// How [`ActorLifecycle::on_commit`] errors interact with in-memory session state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommitMode {
    /// Roll back the in-memory session change and return [`TurnError::CommitHook`] if
    /// `on_commit` returns `Err(e)` (default: RAM never diverges from backing storage).
    #[default]
    WriteThrough,
    /// Commit the new `Arc<S>` in memory and emit a low-cardinality telemetry event on hook error.
    WriteBehind,
}

/// Strategy applied after a turn panics inside a supervised actor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanicPolicy {
    /// Keep the last committed `Arc<S>` intact and consume one restart-budget slot (default).
    #[default]
    KeepState,
    /// Re-run [`crate::Initialize::initialize`] for this key before processing the next turn.
    ReloadFromLoader,
    /// Immediately quarantine this key on its first turn panic without waiting for `max_restarts`.
    QuarantineImmediately,
}

/// Async lifecycle and passivation hooks for virtual actors in a [`crate::Registry`].
///
/// Every method has a zero-cost default implementation so callers override only the
/// hooks they need. `on_evict` and `on_stop` execute under a per-key activation gate so
/// concurrent arrivals for the same key wait for flush completion before loading state.
pub trait ActorLifecycle<K, S, E: Send>: Send + Sync + 'static {
    /// Invoked whenever a turn proposes committing a new session state `session`.
    ///
    /// Under [`CommitMode::WriteThrough`] (default), returning `Err(err)` aborts the
    /// in-memory commit and resolves the turn with [`TurnError::CommitHook`].
    fn on_commit(&self, _key: &K, _session: &S) -> impl Future<Output = Result<(), E>> + Send {
        ready(Ok(()))
    }

    /// Invoked when an actor is evicted after `idle_timeout` or an explicit admin eviction.
    ///
    /// Receives the final committed `Arc<S>` so passivation flushes are never skipped even
    /// while a concurrent [`crate::Actors::session_latest`] reader holds a snapshot.
    fn on_evict(&self, _key: &K, _session: Arc<S>) -> impl Future<Output = ()> + Send {
        ready(())
    }

    /// Invoked when an actor stops during registry graceful shutdown.
    fn on_stop(&self, _key: &K, _session: Arc<S>) -> impl Future<Output = ()> + Send {
        ready(())
    }

    /// Invoked after a turn panic is caught, receiving the last committed session and [`PanicInfo`].
    fn on_panic(
        &self,
        _key: &K,
        _session: &S,
        _panic: &PanicInfo,
    ) -> impl Future<Output = ()> + Send {
        ready(())
    }
}

/// Zero-overhead default [`ActorLifecycle`] performing no extra work.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopLifecycle;

impl<K: Send + Sync, S: Send + Sync, E: Send> ActorLifecycle<K, S, E> for NoopLifecycle {}

/// Failure returned by [`crate::Actors::ask`] or [`SelfHandle::ask`].
#[derive(Debug, Error)]
pub enum AskError<E> {
    /// Admission failed before the turn entered the target mailbox.
    #[error("ask rejected: {0}")]
    Rejected(#[from] RejectReason),
    /// The admitted turn failed, timed out, panicked, or the actor stopped.
    #[error("ask turn failed: {0}")]
    Turn(#[from] TurnError<E>),
    /// The target actor handled or passed the event without returning `Change::Reply` / `Change::SetAndReply`.
    #[error("target actor completed the turn without returning a typed reply")]
    NoReply,
    /// Calling `ask` against the caller's own key would deadlock the sequential mailbox.
    #[error("cannot `ask` the currently executing actor key (would deadlock)")]
    SelfDeadlock,
}

pub(crate) type AskFuture<Out, E> = Pin<Box<dyn Future<Output = Result<Out, AskError<E>>> + Send>>;
pub(crate) type TellFn<M> = Arc<dyn Fn(M, Priority, u16) -> Result<(), Rejected<M>> + Send + Sync>;
pub(crate) type AskFn<K, M, E, Out> =
    Arc<dyn Fn(&K, M, Priority, u16) -> AskFuture<Out, E> + Send + Sync>;

/// Actor-local handle seeded lazily into [`TurnScope`] enabling actor-to-actor
/// `tell` and `ask` within the same [`crate::Registry`].
///
/// Tracks `hop_depth` automatically to prevent unbounded recursive fan-out and rejects
/// self-`ask` immediately with [`AskError::SelfDeadlock`].
pub struct SelfHandle<K, M, E, Out = ()> {
    key: K,
    hop_depth: u16,
    max_hop_depth: u16,
    tell_fn: TellFn<M>,
    ask_fn: AskFn<K, M, E, Out>,
}

impl<K: Clone, M, E, Out> Clone for SelfHandle<K, M, E, Out> {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            hop_depth: self.hop_depth,
            max_hop_depth: self.max_hop_depth,
            tell_fn: Arc::clone(&self.tell_fn),
            ask_fn: Arc::clone(&self.ask_fn),
        }
    }
}

impl<K: fmt::Debug, M, E, Out> fmt::Debug for SelfHandle<K, M, E, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelfHandle")
            .field("key", &self.key)
            .field("hop_depth", &self.hop_depth)
            .field("max_hop_depth", &self.max_hop_depth)
            .finish_non_exhaustive()
    }
}

impl<K, M, E, Out> SelfHandle<K, M, E, Out>
where
    K: Clone + Send + Sync + 'static,
    M: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
{
    pub(crate) fn new(
        key: K,
        hop_depth: u16,
        max_hop_depth: u16,
        tell_fn: TellFn<M>,
        ask_fn: AskFn<K, M, E, Out>,
    ) -> Self {
        Self {
            key,
            hop_depth,
            max_hop_depth,
            tell_fn,
            ask_fn,
        }
    }

    /// Borrow this actor's own routing key `K`.
    #[must_use]
    pub const fn key(&self) -> &K {
        &self.key
    }

    /// Current actor-to-actor hop depth (`0` for external ingress).
    #[must_use]
    pub const fn hop_depth(&self) -> u16 {
        self.hop_depth
    }

    /// Extract a [`SelfHandle`] from `scope` without panicking.
    #[must_use]
    pub fn from_scope(scope: &TurnScope) -> Option<Self> {
        scope.get::<Self>()
    }

    /// Fire-and-forget dispatch to any key routed by this registry at [`Priority::Normal`].
    pub fn tell(&self, event: M) -> Result<(), Rejected<M>> {
        self.tell_with_priority(event, Priority::Normal)
    }

    /// Fire-and-forget dispatch at [`Priority::High`].
    pub fn tell_high(&self, event: M) -> Result<(), Rejected<M>> {
        self.tell_with_priority(event, Priority::High)
    }

    /// Fire-and-forget dispatch with an explicit [`Priority`].
    pub fn tell_with_priority(&self, event: M, priority: Priority) -> Result<(), Rejected<M>> {
        let next_hop = self.hop_depth.saturating_add(1);
        if next_hop > self.max_hop_depth {
            return Err(Rejected {
                update: Box::new(event),
                reason: RejectReason::HopLimit,
            });
        }
        (self.tell_fn)(event, priority, next_hop)
    }

    /// Dispatch `event` to another actor in this registry and await its typed reply `Out`.
    ///
    /// Immediately returns [`AskError::SelfDeadlock`] if `event` routes to this actor's own key.
    pub async fn ask(&self, event: M) -> Result<Out, AskError<E>> {
        self.ask_with_priority(event, Priority::Normal).await
    }

    /// Dispatch `event` at `priority` and await its typed reply `Out`.
    pub async fn ask_with_priority(
        &self,
        event: M,
        priority: Priority,
    ) -> Result<Out, AskError<E>> {
        let next_hop = self.hop_depth.saturating_add(1);
        if next_hop > self.max_hop_depth {
            return Err(AskError::Rejected(RejectReason::HopLimit));
        }
        (self.ask_fn)(&self.key, event, priority, next_hop).await
    }
}

impl<S, D, U, K, E, Out> FromContext<S, D, U> for SelfHandle<K, U, E, Out>
where
    U: Routable + Send + Sync + 'static,
    K: Clone + Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
{
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.scope_ref()
            .get::<Self>()
            .expect("SelfHandle was not seeded in TurnScope; run inside relega_tokio::Registry")
    }
}

pub(crate) enum TimerDirective<M> {
    Schedule {
        key: String,
        delay: Duration,
        event: Box<M>,
        priority: Priority,
    },
    Cancel {
        key: String,
    },
    CancelAll,
}

type TimerSubmitFn<M> = Arc<dyn Fn(TimerDirective<M>) -> bool + Send + Sync>;
type TimerCountFn = Arc<dyn Fn() -> usize + Send + Sync>;

/// Lightweight keyed in-memory timer handle (`send_after`) seeded lazily into [`TurnScope`].
///
/// Timers are scoped to the owning actor:
/// - Scheduling under an existing `timer_key` replaces the previous timer (built-in debounce).
/// - Idle actors hold zero Tokio tasks automatically; `idle_timeout` and registry
///   shutdown cancel all remaining in-memory timers cleanly.
pub struct ActorTimers<M> {
    submit: TimerSubmitFn<M>,
    count: TimerCountFn,
}

impl<M> Clone for ActorTimers<M> {
    fn clone(&self) -> Self {
        Self {
            submit: Arc::clone(&self.submit),
            count: Arc::clone(&self.count),
        }
    }
}

impl<M> fmt::Debug for ActorTimers<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActorTimers")
            .field("active", &(self.count)())
            .finish_non_exhaustive()
    }
}

impl<M: Send + Sync + 'static> ActorTimers<M> {
    pub(crate) fn new(submit: TimerSubmitFn<M>, count: TimerCountFn) -> Self {
        Self { submit, count }
    }

    /// Extract [`ActorTimers<M>`] from `scope` without panicking.
    #[must_use]
    pub fn from_scope(scope: &TurnScope) -> Option<Self> {
        scope.get::<Self>()
    }

    /// Schedule `event` to be delivered back to this actor after `delay` at [`Priority::Normal`].
    ///
    /// Any previously scheduled timer with the same `timer_key` is cancelled and replaced.
    pub fn send_after(&self, timer_key: impl Into<String>, delay: Duration, event: M) -> bool {
        self.send_after_with_priority(timer_key, delay, event, Priority::Normal)
    }

    /// Schedule `event` with an explicit [`Priority`], replacing any existing timer under `timer_key`.
    pub fn send_after_with_priority(
        &self,
        timer_key: impl Into<String>,
        delay: Duration,
        event: M,
        priority: Priority,
    ) -> bool {
        (self.submit)(TimerDirective::Schedule {
            key: timer_key.into(),
            delay,
            event: Box::new(event),
            priority,
        })
    }

    /// Cancel the armed timer identified by `timer_key`, if present.
    pub fn cancel(&self, timer_key: impl Into<String>) -> bool {
        (self.submit)(TimerDirective::Cancel {
            key: timer_key.into(),
        })
    }

    /// Cancel every armed in-memory timer on this actor.
    pub fn cancel_all(&self) -> bool {
        (self.submit)(TimerDirective::CancelAll)
    }

    /// Number of currently armed in-memory timers on this actor.
    #[must_use]
    pub fn active_count(&self) -> usize {
        (self.count)()
    }
}

impl<S, D, U> FromContext<S, D, U> for ActorTimers<U>
where
    U: Routable + Send + Sync + 'static,
{
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.scope_ref()
            .get::<Self>()
            .expect("ActorTimers was not seeded in TurnScope; run inside relega_tokio::Registry")
    }
}

/// Ergonomic turn context passed to `#[actor]` methods, exposing the actor's routing
/// `key`, current immutable `session`, shared `deps`, [`TurnScope`], [`SelfHandle`],
/// and [`ActorTimers`] without manual turbofish annotations.
pub struct ActorCtx<'a, K, S, D, M, E, Out = ()> {
    /// Routing key of the currently executing actor.
    pub key: &'a K,
    /// Current committed state owned by this actor.
    pub session: &'a S,
    /// Shared application dependencies.
    pub deps: &'a D,
    scope: &'a TurnScope,
    marker: PhantomData<fn(M) -> (E, Out)>,
}

impl<K: fmt::Debug, S: fmt::Debug, D, M, E, Out> fmt::Debug for ActorCtx<'_, K, S, D, M, E, Out> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActorCtx")
            .field("key", &self.key)
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl<'a, K, S, D, M, E, Out> ActorCtx<'a, K, S, D, M, E, Out> {
    /// Construct an [`ActorCtx`] from a [`relega_core::bot::Context`] and routing key.
    #[must_use]
    pub const fn from_context(key: &'a K, ctx: &'a Context<'a, S, D, M>) -> Self {
        Self {
            key,
            session: ctx.session,
            deps: ctx.deps,
            scope: ctx.scope_ref(),
            marker: PhantomData,
        }
    }

    /// Borrow this actor's routing key.
    #[must_use]
    pub const fn key(&self) -> &'a K {
        self.key
    }

    /// Borrow this actor's current committed state.
    #[must_use]
    pub const fn session(&self) -> &'a S {
        self.session
    }

    /// Borrow shared application dependencies.
    #[must_use]
    pub const fn deps(&self) -> &'a D {
        self.deps
    }

    /// Borrow this turn's [`TurnScope`].
    #[must_use]
    pub const fn scope(&self) -> &'a TurnScope {
        self.scope
    }

    /// Obtain this actor's [`SelfHandle`] for actor-to-actor `tell` / `ask` within the same registry.
    #[must_use]
    pub fn self_handle(&self) -> Option<SelfHandle<K, M, E, Out>>
    where
        K: Clone + Send + Sync + 'static,
        M: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
    {
        SelfHandle::from_scope(self.scope)
    }

    /// Obtain this actor's [`ActorTimers`] handle for keyed `send_after` / `cancel`.
    #[must_use]
    pub fn timers(&self) -> Option<ActorTimers<M>>
    where
        M: Send + Sync + 'static,
    {
        ActorTimers::from_scope(self.scope)
    }
}
