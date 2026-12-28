//! Static bot composition. Each installed plugin retains its concrete Rust type.

#[cfg(feature = "std")]
use std::sync::Arc;

use core::future::ready;
use core::marker::PhantomData;

use crate::metadata::PluginMeta;
#[cfg(feature = "std")]
use crate::scope::TurnScope;
use crate::wait::WaitScope;
#[cfg(feature = "std")]
use crate::wait::{WaitAttemptId, WaitHandle, WaitSlot, WaitStepKind, run_turn_with_wait_in_scope};

/// Event assumed by the legacy bot API when the Telegram adapter is enabled.
/// Specify the event explicitly for a portable program.
#[cfg(feature = "telegram")]
pub use relega_types::model::Update as DefaultEvent;

/// Programs without an input payload may omit the event type.
#[cfg(not(feature = "telegram"))]
pub type DefaultEvent = ();

/// Starting point for an application with a session, an error and shared dependencies.
///
/// The fields are private. After the first [`Program::plugin`] the concrete pipeline
/// can be hidden behind `impl Program<S, E, D>` without erasing any handlers.
///
/// ```compile_fail,E0277
/// use relega_core::bot::{Bot, Program};
/// struct NotAPlugin;
/// let app = Bot::<(), (), _>::new(()).plugin(NotAPlugin);
/// ```
#[derive(Debug)]
pub struct Bot<S, E, D, M = DefaultEvent> {
    dependencies: D,
    signature: PhantomData<fn(S, M) -> E>,
}

impl<S, E, D, M> Bot<S, E, D, M> {
    /// Bind services before installing the first plugin. No runtime is started.
    pub const fn new(dependencies: D) -> Self {
        Self {
            dependencies,
            signature: PhantomData,
        }
    }
}

/// Read-only inputs to one turn. Only a successful turn can replace the session.
pub struct Context<'a, S, D, M = DefaultEvent> {
    /// Current session, owned by its actor.
    pub session: &'a S,
    /// Shared application services.
    pub deps: &'a D,
    /// The incoming application event.
    pub update: &'a M,
    #[cfg_attr(not(feature = "std"), allow(dead_code))]
    pub(crate) wait: WaitScope<'a>,
    #[cfg(feature = "std")]
    pub(crate) scope: TurnScope,
}

impl<'a, S, D, M> Context<'a, S, D, M> {
    /// Construct a standalone context not attached to an actor wait slot,
    /// backed by a live per-turn [`TurnScope`].
    #[cfg(feature = "std")]
    pub fn new(session: &'a S, deps: &'a D, update: &'a M) -> Self {
        Self {
            session,
            deps,
            update,
            wait: WaitScope::detached(),
            scope: TurnScope::new(),
        }
    }

    /// Construct a standalone context not attached to an actor wait slot.
    #[cfg(not(feature = "std"))]
    pub const fn new(session: &'a S, deps: &'a D, update: &'a M) -> Self {
        Self {
            session,
            deps,
            update,
            wait: WaitScope::detached(),
        }
    }

    /// Construct a standalone context attached to a live per-turn [`TurnScope`].
    #[cfg(feature = "std")]
    pub const fn with_scope(session: &'a S, deps: &'a D, update: &'a M, scope: TurnScope) -> Self {
        Self {
            session,
            deps,
            update,
            wait: WaitScope::detached(),
            scope,
        }
    }

    #[cfg(feature = "std")]
    pub(crate) const fn with_wait_and_scope(
        session: &'a S,
        deps: &'a D,
        update: &'a M,
        wait: WaitScope<'a>,
        scope: TurnScope,
    ) -> Self {
        Self {
            session,
            deps,
            update,
            wait,
            scope,
        }
    }

    /// Clone a handle to this turn's [`TurnScope`] (callback-answer flag, webhook-reply
    /// bypass, and typed per-update extensions).
    #[cfg(feature = "std")]
    #[must_use]
    pub fn scope(&self) -> TurnScope {
        self.scope.clone()
    }

    /// Obtain a handle for arming or cancelling a short in-memory `wait` on the
    /// current actor without blocking the receive loop.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn wait(&self) -> WaitHandle<S, D, M> {
        self.wait.handle_with_scope(&self.scope)
    }
}

/// The sole instruction a handler gives the session owner.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Change<S> {
    /// No match. Subsequent plugins receive the original session.
    Pass,
    /// Stop dispatch without writing the session.
    Handled,
    /// Stop dispatch and commit the new session.
    Set(S),
}

/// A plugin can require a particular component of the application's dependencies.
///
/// Implement once per service on a named dependency record. Use distinct newtypes
/// for distinct roles of an otherwise identical service.
///
/// ```compile_fail,E0277
/// use relega_core::bot::{Bot, Change, Context, Plugin, Program, Provides};
/// struct HelpText;
/// struct Help;
/// impl<D: Provides<HelpText> + Sync> Plugin<(), (), D> for Help {
///     async fn handle(&self, _: Context<'_, (), D>) -> Result<Change<()>, ()> {
///         Ok(Change::Pass)
///     }
/// }
/// let app = Bot::<(), (), _>::new(()).plugin(Help); // missing HelpText
/// ```
#[diagnostic::on_unimplemented(
    message = "the bot's dependencies `{Self}` do not provide `{T}`",
    note = "add the service to your dependencies and implement Provides<{T}>"
)]
pub trait Provides<T> {
    /// Borrow the service used by this plugin.
    fn provide(&self) -> &T;
}

impl<T> Provides<T> for T {
    fn provide(&self) -> &T {
        self
    }
}

/// A plugin for exactly the declared session, error and dependency types.
///
/// Group two to eight plugins in a tuple to make one reusable feature. Tuples
/// can nest. Members still run in order, and only a pass visits the next member.
#[diagnostic::on_unimplemented(
    message = "cannot install `{Self}` for this bot",
    note = "expected Plugin<{S}, {E}, {D}>. Check the session, error and required services"
)]
pub trait Plugin<S, E, D, M = DefaultEvent>: Send + Sync {
    /// Handle one event or return [`Change::Pass`] before performing effects.
    fn handle(
        &self,
        ctx: Context<'_, S, D, M>,
    ) -> impl Future<Output = Result<Change<S>, E>> + Send;

    /// Static assembly-time metadata (`allowed_updates` interest and command specs).
    ///
    /// Defaults to [`PluginMeta::opaque`] so custom hand-written plugins that inspect raw
    /// updates never suffer accidental `allowed_updates` narrowing.
    fn metadata(&self) -> PluginMeta {
        PluginMeta::opaque()
    }

    /// Convert a feature's own error to the application's common error.
    fn map_error<T>(self, map: impl Fn(E) -> T + Send + Sync + 'static) -> impl Plugin<S, T, D, M>
    where
        Self: Sized,
        S: Send + Sync + 'static,
        E: Send + 'static,
        T: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        #[cfg(feature = "std")]
        {
            MapError(self, Arc::new(map), PhantomData)
        }
        #[cfg(not(feature = "std"))]
        {
            MapError(self, map, PhantomData)
        }
    }
}

#[cfg(feature = "std")]
struct MapError<P, F, E>(P, Arc<F>, PhantomData<fn(E)>);

#[cfg(not(feature = "std"))]
struct MapError<P, F, E>(P, F, PhantomData<fn(E)>);

impl<
    S: Send + Sync + 'static,
    E: Send + 'static,
    T: Send + 'static,
    D: Sync + 'static,
    M: Send + Sync + 'static,
    P: Plugin<S, E, D, M>,
    F: Fn(E) -> T + Send + Sync + 'static,
> Plugin<S, T, D, M> for MapError<P, F, E>
{
    async fn handle(&self, ctx: Context<'_, S, D, M>) -> Result<Change<S>, T> {
        #[cfg(feature = "std")]
        let wait = ctx.wait;
        let result = self.0.handle(ctx).await.map_err(|err| (self.1)(err));
        #[cfg(feature = "std")]
        if result.is_ok() {
            wait.map_armed_error::<S, E, T, D, M, F>(&self.1);
        }
        result
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

// Keep sibling futures in alternate states of one async function. The frame
// needs space for the largest active member, even with heterogeneous plugins.
macro_rules! plugin_group {
    ($($index:tt $member:ident),+) => {
        impl<S: Sync, E, D: Sync, M: Sync, $($member: Plugin<S, E, D, M>),+> Plugin<S, E, D, M>
            for ($($member,)+)
        {
            async fn handle(&self, ctx: Context<'_, S, D, M>) -> Result<Change<S>, E> {
                $(
                    let branch_ctx = Context {
                        session: ctx.session,
                        deps: ctx.deps,
                        update: ctx.update,
                        wait: ctx.wait,
                        #[cfg(feature = "std")]
                        scope: ctx.scope.clone(),
                    };
                    match self.$index.handle(branch_ctx).await? {
                        Change::Pass => {}
                        claimed => return Ok(claimed),
                    }
                )+
                Ok(Change::Pass)
            }

            fn metadata(&self) -> PluginMeta {
                let mut meta = PluginMeta::empty();
                $(
                    meta = meta.union(self.$index.metadata());
                )+
                meta
            }
        }
    };
}

plugin_group!(0 A, 1 B);
plugin_group!(0 A, 1 B, 2 C);
plugin_group!(0 A, 1 B, 2 C, 3 F);
plugin_group!(0 A, 1 B, 2 C, 3 F, 4 G);
plugin_group!(0 A, 1 B, 2 C, 3 F, 4 G, 5 H);
plugin_group!(0 A, 1 B, 2 C, 3 F, 4 G, 5 H, 6 I);
plugin_group!(0 A, 1 B, 2 C, 3 F, 4 G, 5 H, 6 I, 7 J);

/// The opaque, fully assembled application. A plugin sees only its declared inputs.
///
/// The caller chooses whether to share a program across actors. Neither a thread
/// nor a task is started during composition.
pub trait Program<S, E, D, M = DefaultEvent>: Send + Sync {
    /// Borrow the installed services, including their concrete types.
    fn dependencies(&self) -> &D;

    /// Dispatch through the plugins in registration order. Stop on the first
    /// claimed update or error.
    fn dispatch(
        &self,
        session: &S,
        update: &M,
    ) -> impl Future<Output = Result<Change<S>, E>> + Send;

    /// Dispatch one turn using an actor-supplied [`Context`] (carrying turn-local
    /// `wait` control when `feature = "std"` is enabled).
    fn dispatch_in(
        &self,
        ctx: Context<'_, S, D, M>,
    ) -> impl Future<Output = Result<Change<S>, E>> + Send
    where
        S: Sync,
        D: Sync,
        M: Sync,
    {
        self.dispatch(ctx.session, ctx.update)
    }

    /// Static assembly-time metadata collected across all installed plugins.
    fn metadata(&self) -> PluginMeta {
        PluginMeta::opaque()
    }

    /// Attach a plugin. Its types are checked at the registration site.
    fn plugin<P: Plugin<S, E, D, M>>(self, plugin: P) -> impl Program<S, E, D, M>
    where
        Self: Sized,
        S: Sync,
        D: Sync,
        M: Sync,
    {
        Installed(self, plugin)
    }
}

impl<S: Send, E: Send, D: Send + Sync, M> Program<S, E, D, M> for Bot<S, E, D, M> {
    fn dependencies(&self) -> &D {
        &self.dependencies
    }

    fn dispatch(&self, _: &S, _: &M) -> impl Future<Output = Result<Change<S>, E>> + Send {
        ready(Ok(Change::Pass))
    }

    fn dispatch_in(
        &self,
        _: Context<'_, S, D, M>,
    ) -> impl Future<Output = Result<Change<S>, E>> + Send
    where
        S: Sync,
        D: Sync,
        M: Sync,
    {
        ready(Ok(Change::Pass))
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::empty()
    }
}

struct Installed<B, P>(B, P);

impl<S: Sync, E, D: Sync, M: Sync, B: Program<S, E, D, M>, P: Plugin<S, E, D, M>>
    Program<S, E, D, M> for Installed<B, P>
{
    fn dependencies(&self) -> &D {
        self.0.dependencies()
    }

    async fn dispatch(&self, session: &S, update: &M) -> Result<Change<S>, E> {
        #[cfg(feature = "std")]
        let ctx = Context::with_scope(session, self.dependencies(), update, TurnScope::new());
        #[cfg(not(feature = "std"))]
        let ctx = Context::new(session, self.dependencies(), update);
        self.dispatch_in(ctx).await
    }

    async fn dispatch_in(&self, ctx: Context<'_, S, D, M>) -> Result<Change<S>, E> {
        let first_ctx = Context {
            session: ctx.session,
            deps: ctx.deps,
            update: ctx.update,
            wait: ctx.wait,
            #[cfg(feature = "std")]
            scope: ctx.scope.clone(),
        };
        match self.0.dispatch_in(first_ctx).await? {
            Change::Pass => {}
            claimed => return Ok(claimed),
        }
        self.1.handle(ctx).await
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata().union(self.1.metadata())
    }
}

/// Sequential state owner for one session key. An adapter supplies the mailbox
/// and selects the actor. A pending scene is state, never a suspended receive.
#[derive(Debug)]
pub struct Actor<S, M> {
    session: S,
    #[cfg(feature = "std")]
    wait: WaitSlot,
    event: PhantomData<fn(M)>,
}

/// A session owner for incoming Telegram updates.
#[cfg(feature = "telegram")]
pub type ChatActor<S> = Actor<S, DefaultEvent>;

/// Observable result of one successful turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// No plugin matched.
    Unmatched,
    /// A plugin claimed the event without changing the session.
    Handled,
    /// A plugin supplied a new session.
    Changed,
}

impl<S, M> Actor<S, M> {
    /// Start with a new or restored session.
    pub const fn new(session: S) -> Self {
        Self {
            session,
            #[cfg(feature = "std")]
            wait: WaitSlot::new(),
            event: PhantomData,
        }
    }

    /// Borrow the most recently committed session.
    pub const fn session(&self) -> &S {
        &self.session
    }

    /// Stop processing and hand the session back to the application.
    pub fn into_session(self) -> S {
        self.session
    }

    /// Whether a short in-memory `wait` is currently armed on this actor.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn has_active_wait(&self) -> bool {
        self.wait.is_active()
    }

    /// Attempt ID of the currently armed short `wait`, if any.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn active_wait_attempt(&self) -> Option<WaitAttemptId> {
        self.wait.active_attempt()
    }

    /// Cancel any active short `wait` on this actor immediately.
    #[cfg(feature = "std")]
    pub fn cancel_wait(&mut self) -> bool {
        self.wait.cancel()
    }

    /// Expire an active short `wait` only if its attempt ID matches `attempt_id`.
    #[cfg(feature = "std")]
    pub fn expire_wait(&mut self, attempt_id: WaitAttemptId) -> bool {
        self.wait.expire_attempt(attempt_id)
    }

    /// Run exactly one turn. Exclusive access serializes turns for this actor.
    ///
    /// # Errors
    /// Returns a handler error without replacing the session. External effects
    /// that already completed are not rolled back.
    pub async fn receive<E, D>(
        &mut self,
        program: &impl Program<S, E, D, M>,
        update: &M,
    ) -> Result<Outcome, E>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        #[cfg(feature = "std")]
        {
            self.receive_inner(program, update, None, TurnScope::new())
                .await
        }
        #[cfg(not(feature = "std"))]
        {
            match program.dispatch(&self.session, update).await? {
                Change::Pass => Ok(Outcome::Unmatched),
                Change::Handled => Ok(Outcome::Handled),
                Change::Set(session) => {
                    self.session = session;
                    Ok(Outcome::Changed)
                }
            }
        }
    }

    /// Run one turn with an explicit millisecond timestamp for lazy deadline checks.
    #[cfg(feature = "std")]
    pub async fn receive_at<E, D>(
        &mut self,
        program: &impl Program<S, E, D, M>,
        update: &M,
        now_ms: u64,
    ) -> Result<Outcome, E>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        self.receive_inner(program, update, Some(now_ms), TurnScope::new())
            .await
    }

    /// Run one turn with a caller-supplied [`TurnScope`] (for early-filter facts or assembled albums).
    #[cfg(feature = "std")]
    pub async fn receive_with_scope<E, D>(
        &mut self,
        program: &impl Program<S, E, D, M>,
        update: &M,
        scope: TurnScope,
    ) -> Result<Outcome, E>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        self.receive_inner(program, update, None, scope).await
    }

    #[cfg(feature = "std")]
    async fn receive_inner<E, D>(
        &mut self,
        program: &impl Program<S, E, D, M>,
        update: &M,
        now_ms: Option<u64>,
        scope: TurnScope,
    ) -> Result<Outcome, E>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        M: Send + Sync + 'static,
    {
        let (prev_attempt, cell, _expired) = self.wait.prepare_turn(now_ms);
        let mut guard = WaitTurnGuard {
            slot: &mut self.wait,
            previous_attempt: prev_attempt,
            disarmed: false,
        };
        let (result, returned_wait, step_kind) =
            run_turn_with_wait_in_scope(cell, &self.session, program, update, scope).await;
        guard.disarmed = true;
        drop(guard);
        match result {
            Ok(change) => {
                let _ = self
                    .wait
                    .settle_turn(true, prev_attempt, returned_wait, step_kind);
                match change {
                    Change::Pass => Ok(Outcome::Unmatched),
                    Change::Handled => Ok(Outcome::Handled),
                    Change::Set(session) => {
                        self.session = session;
                        Ok(Outcome::Changed)
                    }
                }
            }
            Err(err) => {
                let _ = self
                    .wait
                    .settle_turn(false, prev_attempt, returned_wait, step_kind);
                Err(err)
            }
        }
    }
}

#[cfg(feature = "std")]
struct WaitTurnGuard<'a> {
    slot: &'a mut WaitSlot,
    previous_attempt: Option<WaitAttemptId>,
    disarmed: bool,
}

#[cfg(feature = "std")]
impl Drop for WaitTurnGuard<'_> {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = self
                .slot
                .settle_turn(false, self.previous_attempt, None, WaitStepKind::NoWait);
        }
    }
}
