//! Static bot composition. Each installed plugin retains its concrete Rust type.

use core::future::ready;
use core::marker::PhantomData;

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

    /// Convert a feature's own error to the application's common error.
    fn map_error<T>(self, map: impl Fn(E) -> T + Send + Sync) -> impl Plugin<S, T, D, M>
    where
        Self: Sized,
        S: Sync,
        D: Sync,
        M: Sync,
    {
        MapError(self, map, PhantomData)
    }
}

struct MapError<P, F, E>(P, F, PhantomData<fn(E)>);

impl<S: Sync, E, T, D: Sync, M: Sync, P: Plugin<S, E, D, M>, F: Fn(E) -> T + Send + Sync>
    Plugin<S, T, D, M> for MapError<P, F, E>
{
    async fn handle(&self, ctx: Context<'_, S, D, M>) -> Result<Change<S>, T> {
        self.0.handle(ctx).await.map_err(&self.1)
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
                    match self.$index.handle(Context { ..ctx }).await? {
                        Change::Pass => {}
                        claimed => return Ok(claimed),
                    }
                )+
                Ok(Change::Pass)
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
}

struct Installed<B, P>(B, P);

impl<S: Sync, E, D: Sync, M: Sync, B: Program<S, E, D, M>, P: Plugin<S, E, D, M>>
    Program<S, E, D, M> for Installed<B, P>
{
    fn dependencies(&self) -> &D {
        self.0.dependencies()
    }

    async fn dispatch(&self, session: &S, update: &M) -> Result<Change<S>, E> {
        match self.0.dispatch(session, update).await? {
            Change::Pass => {}
            claimed => return Ok(claimed),
        }
        self.1
            .handle(Context {
                session,
                deps: self.dependencies(),
                update,
            })
            .await
    }
}

/// Sequential state owner for one session key. An adapter supplies the mailbox
/// and selects the actor. A pending scene is state, never a suspended receive.
#[derive(Debug)]
pub struct Actor<S, M> {
    session: S,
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

    /// Run exactly one turn. Exclusive access serializes turns for this actor.
    ///
    /// # Errors
    /// Returns a handler error without replacing the session. External effects
    /// that already completed are not rolled back.
    pub async fn receive<E, D>(
        &mut self,
        program: &impl Program<S, E, D, M>,
        update: &M,
    ) -> Result<Outcome, E> {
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
