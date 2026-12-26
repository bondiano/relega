//! Statically dispatched message routes. Matching prepares one owned continuation.
//! Only the selected route can run a policy, middleware or an async handler.

mod handler;
#[cfg(feature = "telegram")]
mod message;

#[doc(hidden)]
pub mod plan;

use core::marker::PhantomData;

use plan::{At, Authorized, Chain, Empty, Filter, Layer, Route, Run, Select};

// Each selected plan owns its callbacks. Without pointer atomics, clone the
// callback itself (usually a zero-sized function item) instead of an Arc.
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc as Stored;
#[cfg(not(target_has_atomic = "ptr"))]
type Stored<T> = T;

use crate::bot::{Change, Context, DefaultEvent, Plugin};
use crate::scene::Scene;

#[cfg(feature = "std")]
pub use crate::wait::WaitHandle;
pub use handler::{Condition, FromContext, Grant, Handler, Res, State};
#[cfg(feature = "telegram")]
pub use message::{
    Caption, Command, Photo, Text, caption, command, command_for, exact, photo, private, text,
};

/// Borrow the payload exposed to matchers, policies and extractors.
/// Return `None` to pass the entire event to the next plugin. A plugin that
/// handles the full event directly doesn't need this trait.
pub trait Routable {
    /// Matchers can borrow a part of the event, including an unsized slice.
    type Message: ?Sized;

    /// Select the payload once for this group of routes.
    fn message(&self) -> Option<&Self::Message>;
}

impl Routable for () {
    type Message = ();
    fn message(&self) -> Option<&()> {
        Some(self)
    }
}

/// Authorization either issues a capability for one call or supplies a reason for denial.
#[derive(Debug)]
pub enum Access<G, R> {
    /// Pass this proof to the selected handler.
    Allow(G),
    /// Run only the denial handler.
    Deny(R),
}

type ResultOf<S, E> = Result<Change<S>, E>;
type Signature<S, E, D, G, U> = fn(S, D, G, U) -> E;

/// A middleware continuation. Calling `next.run().await` consumes it.
/// Returning early skips the handler.
///
/// ```compile_fail,E0382
/// use relega_core::router::Next;
/// async fn twice(next: impl Next<(), ()>) {
///     let _ = next.run().await;
///     let _ = next.run().await;
/// }
/// ```
pub trait Next<S, E>: Send {
    /// Invoke the inner layer or selected handler exactly once.
    fn run(self) -> impl Future<Output = ResultOf<S, E>> + Send;
}

/// Concrete continuation passed to a layer. Prefer `next: impl Next<S, E>`.
#[must_use = "call next.run().await to run the selected handler"]
pub struct Proceed<P, G>(P, G);

/// A message router is a single [`Plugin`] once all required grants are supplied.
/// Register specific routes before broad ones. Each wrapper scopes only the
/// routes registered so far. The last wrapper runs first. A selected handler's
/// [`Change::Pass`] resumes at the next plugin, not at another route in this group.
///
/// On targets without pointer atomics, handlers, layers and authorization
/// callbacks must implement `Clone`. They are cloned only for a matching route.
///
/// ```
/// use relega_core::bot::{Change, Plugin};
/// use relega_core::router::{Routable, Router};
/// struct Input(String);
/// impl Routable for Input {
///     type Message = str;
///     fn message(&self) -> Option<&str> { Some(&self.0) }
/// }
/// async fn ping(_: ()) -> Result<Change<()>, ()> { Ok(Change::Handled) }
/// fn feature() -> impl Plugin<(), (), (), Input> {
///     Router::for_event().on(|s: &str| (s == "ping").then_some(()), ping)
/// }
/// ```
///
/// A matcher and handler must agree on the type of the event.
///
/// ```compile_fail
/// use relega_core::bot::{Change, Plugin};
/// use relega_core::router::Router;
/// async fn upload(_: u32) -> Result<Change<()>, ()> { Ok(Change::Handled) }
/// fn invalid() -> impl Plugin<(), (), (), ()> {
///     Router::for_event().on(|_: &()| Some("hello"), upload)
/// }
/// ```
///
/// A protected handler cannot be installed without its authorization layer.
///
/// ```compile_fail
/// use relega_core::bot::{Change, Plugin};
/// use relega_core::router::{Grant, Router};
/// struct Admin;
/// async fn clear(_: (), _: Grant<Admin>) -> Result<Change<()>, ()> { Ok(Change::Handled) }
/// fn insecure() -> impl Plugin<(), (), (), ()> {
///     Router::for_event().on(|_: &()| Some(()), clear)
/// }
/// ```
#[must_use]
pub struct Router<S, E, D, G = (), R = Empty, U = DefaultEvent> {
    routes: R,
    signature: PhantomData<Signature<S, E, D, G, U>>,
}

impl<S, E, D, G, R, U> Router<S, E, D, G, R, U> {
    const fn wrap(routes: R) -> Self {
        Self {
            routes,
            signature: PhantomData,
        }
    }
}

impl<S, E, D, G> Router<S, E, D, G> {
    /// Start a group for the default event. Telegram matchers infer `&Message`
    /// even when the first matcher is an unannotated closure.
    pub const fn new() -> Self {
        Self::for_event()
    }
}

impl<S, E, D, G, U> Router<S, E, D, G, Empty, U> {
    /// Start a group for an application event implementing [Routable].
    /// The enclosing plugin can infer the event type.
    pub const fn for_event() -> Self {
        Self::wrap(Empty)
    }
}

impl<S, E, D, G> Default for Router<S, E, D, G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, E, D, G: Send, U: Routable, R: Select<S, E, D, G, U>> Router<S, E, D, G, R, U> {
    /// Append a nested group, preserving registration order and short-circuiting on a hit.
    pub fn mount<T: Select<S, E, D, G, U>>(
        self,
        other: Router<S, E, D, G, T, U>,
    ) -> Router<S, E, D, G, Chain<R, T>, U> {
        Router::wrap(Chain(self.routes, other.routes))
    }

    /// Append a matcher and an async function. The handler receives its matched
    /// event, an optional [`Grant`], then [`FromContext`] parameters.
    pub fn on<I, X, H, A, M>(
        self,
        extract: X,
        handler: H,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U>, U>
    where
        X: Fn(&U::Message) -> Option<I> + Send + Sync,
        I: Send,
        H: Handler<I, G, A, M, Task: Future<Output = ResultOf<S, E>>>,
        Stored<H>: Clone,
        A: FromContext<S, D, U>,
    {
        self.mount(Router::wrap(Route(
            extract,
            Stored::<H>::from(handler),
            PhantomData::<fn(I, A, M)>,
        )))
    }

    /// Test a cheap condition once for the entire group, before selecting a route.
    /// Conditions take `&U::Message` and optionally one [`FromContext`] parameter.
    pub fn run_if<C: Condition<S, D, M, U>, M>(
        self,
        condition: C,
    ) -> Router<S, E, D, G, Filter<R, C, M>, U> {
        Router::wrap(Filter(self.routes, condition, PhantomData))
    }

    /// Select this group only when the session is at the specified stage.
    pub fn in_stage(self, stage: S::Stage) -> Router<S, E, D, G, At<R, S::Stage>, U>
    where
        S: Scene,
    {
        Router::wrap(At(self.routes, stage))
    }

    /// Wrap a matched handler. The layer can inspect the result or return early.
    pub fn layer<X, L, F>(self, layer: L) -> Router<S, E, D, G, Layer<R, L, X>, U>
    where
        X: FromContext<S, D, U>,
        L: Fn(X, Proceed<R::Plan, G>) -> F + Send + Sync,
        Stored<L>: Clone,
        F: Future<Output = ResultOf<S, E>> + Send,
    {
        Router::wrap(Layer(self.routes, Stored::<L>::from(layer), PhantomData))
    }

    /// Issue the required grant only after matching. A denial is terminal, even
    /// if the denial handler returns [`Change::Pass`]. An error aborts dispatch.
    pub fn authorize<X, Reason: Send, C, F, H, A, M>(
        self,
        check: C,
        denied: H,
    ) -> Router<S, E, D, (), impl Select<S, E, D, (), U>, U>
    where
        X: FromContext<S, D, U>,
        C: Fn(X) -> F + Send + Sync,
        F: Future<Output = Result<Access<G, Reason>, E>> + Send,
        H: Handler<Reason, (), A, M, Task: Future<Output = ResultOf<S, E>>>,
        Stored<(C, H)>: Clone,
        A: FromContext<S, D, U>,
    {
        Router::wrap(Authorized(
            self.routes,
            Stored::<(C, H)>::from((check, denied)),
            PhantomData::<fn((G, X, Reason, A, M))>,
        ))
    }
}

impl<S: Sync, E, D: Sync, U: Routable + Sync, R: Select<S, E, D, (), U>> Plugin<S, E, D, U>
    for Router<S, E, D, (), R, U>
{
    async fn handle(&self, ctx: Context<'_, S, D, U>) -> ResultOf<S, E> {
        let Some(msg) = ctx.update.message() else {
            return Ok(Change::Pass);
        };
        match self.routes.select(&ctx, msg) {
            Some(plan) => plan.run(()).await,
            None => Ok(Change::Pass),
        }
    }
}
