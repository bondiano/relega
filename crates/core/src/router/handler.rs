//! Typed handler parameters, conditions, and middleware contracts.
//! Extraction is synchronous and side-effect free.

use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{BitAnd, BitOr, Deref, Not};

#[cfg(feature = "telegram")]
use relega_telegram_types::model::Update;

use super::{Next, Proceed, ResultOf, Routable};

use crate::bot::{Context, DefaultEvent, Provides};
use crate::metadata::ALL_UPDATE_MASK;
#[cfg(feature = "std")]
use crate::scope::TurnScope;
#[cfg(feature = "telegram")]
use crate::update::{ParsedCommand, parse_command};
#[cfg(feature = "std")]
use crate::wait::WaitHandle;

/// A dependency projected from the application services. Use cheap handles such as
/// `Arc<T>` for shared resources. Only requested handles are cloned.
#[derive(Debug, Clone, Copy)]
pub struct Res<T>(pub T);

/// An owned snapshot of the current session. Extract only when the handler needs it.
#[derive(Debug, Clone, Copy)]
pub struct State<S>(pub S);

/// Proof supplied by the successful authorization of this particular update.
///
/// `Grant<G>` is `Send` (so handlers can own it across `.await` points) and deliberately
/// `!Sync`, `!Clone`, and non-serializable with a private inner value. Attempting to store
/// a `Grant<G>` inside any session `S: Sync` or service container `D: Sync` fails at compile
/// time. Borrow the proof via [`Self::get`] or [`Deref`].
pub struct Grant<G> {
    proof: G,
    _not_sync: PhantomData<Cell<()>>,
}

impl<G> Grant<G> {
    pub(crate) const fn new(proof: G) -> Self {
        Self {
            proof,
            _not_sync: PhantomData,
        }
    }

    /// Wrap an unforgeable authorization proof type `G` in a turn-scoped `!Sync` [`Grant`].
    ///
    /// Callers owning private proof types (such as Discord SKU entitlements, Omni roles, or
    /// HITL tool approvals) use this constructor to mint `!Sync` capability tokens that cannot
    /// escape into `Sync` sessions or global services.
    #[must_use]
    pub const fn from_proof(proof: G) -> Self {
        Self::new(proof)
    }

    /// Borrow the authorization proof carried by this grant.
    #[must_use]
    pub const fn get(&self) -> &G {
        &self.proof
    }
}

impl<G> Deref for Grant<G> {
    type Target = G;

    fn deref(&self) -> &Self::Target {
        &self.proof
    }
}

impl<G> AsRef<G> for Grant<G> {
    fn as_ref(&self) -> &G {
        &self.proof
    }
}

impl<G: fmt::Debug> fmt::Debug for Grant<G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Grant").field(&self.proof).finish()
    }
}

/// Prepare a parameter for a selected route. Implementations must not perform
/// effects. Authorization follows selection and may still reject this request.
///
/// The event is the first argument of a handler. An optional [`Grant`] comes
/// next, followed by up to four extracted parameters.
#[diagnostic::on_unimplemented(
    message = "cannot extract `{Self}` for this route",
    note = "for Grant<G>, add .authorize(check, denied) to this group and put the grant directly after the event",
    note = "for other parameters, use State<Session>, Res<Service>, or implement FromContext<{S}, {D}>"
)]
pub trait FromContext<S, D, U: Routable = DefaultEvent>: Sized + Send {
    /// Copy the minimal information needed for one invocation.
    fn from_context(ctx: &Context<'_, S, D, U>, message: &U::Message) -> Self;
}

impl<U: Routable, S, D: Provides<T>, T: Clone + Send> FromContext<S, D, U> for Res<T> {
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        Self(ctx.deps.provide().clone())
    }
}

impl<U: Routable, S: Clone + Send, D> FromContext<S, D, U> for State<S> {
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        Self(ctx.session.clone())
    }
}

#[cfg(feature = "std")]
impl<U: Routable, S, D> FromContext<S, D, U> for WaitHandle<S, D, U> {
    fn from_context(ctx: &Context<'_, S, D, U>, _: &U::Message) -> Self {
        ctx.wait()
    }
}

#[cfg(feature = "telegram")]
#[derive(Clone, Copy)]
enum CachedCommand<'a> {
    Unparsed,
    None,
    Some(ParsedCommand<'a>),
}

/// Context borrowed by a [`Predicate`] or [`super::Matcher`] during route selection.
pub struct MatchContext<'a, U: Routable + ?Sized = DefaultEvent> {
    /// Borrowed routable payload (the full `&Update` for Telegram, or `&U::Message` for custom events).
    pub message: &'a U::Message,
    /// Per-turn scope carrying assembled albums and early-filter facts (`std`).
    #[cfg(feature = "std")]
    pub scope: &'a TurnScope,
    interest_mask: u64,
    #[cfg(feature = "telegram")]
    parsed_command: Cell<CachedCommand<'a>>,
}

impl<'a, U: Routable> MatchContext<'a, U> {
    /// Construct a [`MatchContext`] for evaluating matchers and predicates.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn new(message: &'a U::Message, scope: &'a TurnScope) -> Self {
        Self::with_mask(message, scope, ALL_UPDATE_MASK)
    }

    /// Construct a [`MatchContext`] carrying a precomputed event-kind bitmask (`std`).
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn with_mask(
        message: &'a U::Message,
        scope: &'a TurnScope,
        interest_mask: u64,
    ) -> Self {
        Self {
            message,
            scope,
            interest_mask,
            #[cfg(feature = "telegram")]
            parsed_command: Cell::new(CachedCommand::Unparsed),
        }
    }

    /// Construct a [`MatchContext`] for evaluating matchers and predicates (`no_std`).
    #[cfg(not(feature = "std"))]
    #[must_use]
    pub const fn new(message: &'a U::Message) -> Self {
        Self::with_mask(message, ALL_UPDATE_MASK)
    }

    /// Construct a [`MatchContext`] carrying a precomputed event-kind bitmask (`no_std`).
    #[cfg(not(feature = "std"))]
    #[must_use]
    pub const fn with_mask(message: &'a U::Message, interest_mask: u64) -> Self {
        Self {
            message,
            interest_mask,
            #[cfg(feature = "telegram")]
            parsed_command: Cell::new(CachedCommand::Unparsed),
        }
    }

    /// Precomputed 64-bit event-kind mask for O(1) subtree pruning.
    #[inline]
    #[must_use]
    pub const fn interest_mask(&self) -> u64 {
        self.interest_mask
    }
}

#[cfg(feature = "telegram")]
impl<'a> MatchContext<'a, Update> {
    /// Lazily parse and cache the leading `/command` entity once per router match pass.
    #[inline]
    pub(crate) fn parsed_command(&self) -> Option<ParsedCommand<'a>> {
        match self.parsed_command.get() {
            CachedCommand::Some(cmd) => Some(cmd),
            CachedCommand::None => None,
            CachedCommand::Unparsed => {
                let parsed = self.message.message.as_deref().and_then(parse_command);
                self.parsed_command
                    .set(parsed.map_or(CachedCommand::None, CachedCommand::Some));
                parsed
            }
        }
    }
}

/// Marker distinguishing zero-arg function predicates (such as `private`, `is_reply`) from predicate structs.
#[doc(hidden)]
pub struct ZeroArgPredicateMarker;

/// Composable boolean predicate over a routable payload with short-circuiting
/// [`and`](PredicateExt::and), [`or`](PredicateExt::or), and [`not`](PredicateExt::not).
pub trait Predicate<U: Routable = DefaultEvent, Marker = ()>: Send + Sync {
    /// Evaluate whether the incoming payload satisfies this condition.
    fn matches(&self, ctx: &MatchContext<'_, U>) -> bool;
}

impl<U: Routable, P: Predicate<U, ()>, F> Predicate<U, ZeroArgPredicateMarker> for F
where
    F: Fn() -> P + Send + Sync,
{
    fn matches(&self, ctx: &MatchContext<'_, U>) -> bool {
        self().matches(ctx)
    }
}

/// Short-circuiting logical conjunction of two [`Predicate`]s.
#[derive(Debug, Clone, Copy)]
pub struct AndPredicate<A, B, U = DefaultEvent, MA = (), MB = ()>(
    pub A,
    pub B,
    PhantomData<fn(U, MA, MB)>,
);

impl<U: Routable, MA, MB, A: Predicate<U, MA>, B: Predicate<U, MB>> Predicate<U, ()>
    for AndPredicate<A, B, U, MA, MB>
{
    fn matches(&self, ctx: &MatchContext<'_, U>) -> bool {
        self.0.matches(ctx) && self.1.matches(ctx)
    }
}

/// Short-circuiting logical disjunction of two [`Predicate`]s.
#[derive(Debug, Clone, Copy)]
pub struct OrPredicate<A, B, U = DefaultEvent, MA = (), MB = ()>(
    pub A,
    pub B,
    PhantomData<fn(U, MA, MB)>,
);

impl<U: Routable, MA, MB, A: Predicate<U, MA>, B: Predicate<U, MB>> Predicate<U, ()>
    for OrPredicate<A, B, U, MA, MB>
{
    fn matches(&self, ctx: &MatchContext<'_, U>) -> bool {
        self.0.matches(ctx) || self.1.matches(ctx)
    }
}

/// Logical negation of a [`Predicate`].
#[derive(Debug, Clone, Copy)]
pub struct NotPredicate<A, U = DefaultEvent, MA = ()>(pub A, PhantomData<fn(U, MA)>);

impl<U: Routable, MA, A: Predicate<U, MA>> Predicate<U, ()> for NotPredicate<A, U, MA> {
    fn matches(&self, ctx: &MatchContext<'_, U>) -> bool {
        !self.0.matches(ctx)
    }
}

/// Wrap any plain closure `Fn(&U::Message) -> bool` as a composable [`Predicate`].
#[derive(Debug, Clone, Copy)]
pub struct FnPredicate<F>(pub F);

impl<U: Routable, F: Fn(&U::Message) -> bool + Send + Sync> Predicate<U, ()> for FnPredicate<F> {
    fn matches(&self, ctx: &MatchContext<'_, U>) -> bool {
        (self.0)(ctx.message)
    }
}

impl<U: Routable, MA, MB, A, B, Rhs> BitAnd<Rhs> for AndPredicate<A, B, U, MA, MB>
where
    A: Predicate<U, MA>,
    B: Predicate<U, MB>,
    Rhs: Predicate<U>,
{
    type Output = AndPredicate<Self, Rhs, U>;

    fn bitand(self, rhs: Rhs) -> Self::Output {
        AndPredicate(self, rhs, PhantomData)
    }
}

impl<U: Routable, MA, MB, A, B, Rhs> BitOr<Rhs> for AndPredicate<A, B, U, MA, MB>
where
    A: Predicate<U, MA>,
    B: Predicate<U, MB>,
    Rhs: Predicate<U>,
{
    type Output = OrPredicate<Self, Rhs, U>;

    fn bitor(self, rhs: Rhs) -> Self::Output {
        OrPredicate(self, rhs, PhantomData)
    }
}

impl<U: Routable, MA, MB, A, B> Not for AndPredicate<A, B, U, MA, MB>
where
    A: Predicate<U, MA>,
    B: Predicate<U, MB>,
{
    type Output = NotPredicate<Self, U>;

    fn not(self) -> Self::Output {
        NotPredicate(self, PhantomData)
    }
}

impl<U: Routable, MA, MB, A, B, Rhs> BitAnd<Rhs> for OrPredicate<A, B, U, MA, MB>
where
    A: Predicate<U, MA>,
    B: Predicate<U, MB>,
    Rhs: Predicate<U>,
{
    type Output = AndPredicate<Self, Rhs, U>;

    fn bitand(self, rhs: Rhs) -> Self::Output {
        AndPredicate(self, rhs, PhantomData)
    }
}

impl<U: Routable, MA, MB, A, B, Rhs> BitOr<Rhs> for OrPredicate<A, B, U, MA, MB>
where
    A: Predicate<U, MA>,
    B: Predicate<U, MB>,
    Rhs: Predicate<U>,
{
    type Output = OrPredicate<Self, Rhs, U>;

    fn bitor(self, rhs: Rhs) -> Self::Output {
        OrPredicate(self, rhs, PhantomData)
    }
}

impl<U: Routable, MA, MB, A, B> Not for OrPredicate<A, B, U, MA, MB>
where
    A: Predicate<U, MA>,
    B: Predicate<U, MB>,
{
    type Output = NotPredicate<Self, U>;

    fn not(self) -> Self::Output {
        NotPredicate(self, PhantomData)
    }
}

impl<U: Routable, MA, A, Rhs> BitAnd<Rhs> for NotPredicate<A, U, MA>
where
    A: Predicate<U, MA>,
    Rhs: Predicate<U>,
{
    type Output = AndPredicate<Self, Rhs, U>;

    fn bitand(self, rhs: Rhs) -> Self::Output {
        AndPredicate(self, rhs, PhantomData)
    }
}

impl<U: Routable, MA, A, Rhs> BitOr<Rhs> for NotPredicate<A, U, MA>
where
    A: Predicate<U, MA>,
    Rhs: Predicate<U>,
{
    type Output = OrPredicate<Self, Rhs, U>;

    fn bitor(self, rhs: Rhs) -> Self::Output {
        OrPredicate(self, rhs, PhantomData)
    }
}

impl<U: Routable, MA, A> Not for NotPredicate<A, U, MA>
where
    A: Predicate<U, MA>,
{
    type Output = NotPredicate<Self, U>;

    fn not(self) -> Self::Output {
        NotPredicate(self, PhantomData)
    }
}

impl<F, Rhs> BitAnd<Rhs> for FnPredicate<F>
where
    F: Fn(&<DefaultEvent as Routable>::Message) -> bool + Send + Sync,
    Rhs: Predicate<DefaultEvent>,
{
    type Output = AndPredicate<Self, Rhs>;

    fn bitand(self, rhs: Rhs) -> Self::Output {
        AndPredicate(self, rhs, PhantomData)
    }
}

impl<F, Rhs> BitOr<Rhs> for FnPredicate<F>
where
    F: Fn(&<DefaultEvent as Routable>::Message) -> bool + Send + Sync,
    Rhs: Predicate<DefaultEvent>,
{
    type Output = OrPredicate<Self, Rhs>;

    fn bitor(self, rhs: Rhs) -> Self::Output {
        OrPredicate(self, rhs, PhantomData)
    }
}

impl<F> Not for FnPredicate<F>
where
    F: Fn(&<DefaultEvent as Routable>::Message) -> bool + Send + Sync,
{
    type Output = NotPredicate<Self>;

    fn not(self) -> Self::Output {
        NotPredicate(self, PhantomData)
    }
}

/// Extension combinators for [`Predicate`] types.
pub trait PredicateExt<U: Routable, MA>: Predicate<U, MA> + Sized {
    /// Combine two predicates with short-circuiting `AND`.
    fn and<MB, B: Predicate<U, MB>>(self, other: B) -> AndPredicate<Self, B, U, MA, MB> {
        AndPredicate(self, other, PhantomData)
    }

    /// Combine two predicates with short-circuiting `OR`.
    fn or<MB, B: Predicate<U, MB>>(self, other: B) -> OrPredicate<Self, B, U, MA, MB> {
        OrPredicate(self, other, PhantomData)
    }

    /// Negate this predicate.
    fn not(self) -> NotPredicate<Self, U, MA> {
        NotPredicate(self, PhantomData)
    }
}

impl<U: Routable, MA, P: Predicate<U, MA> + Sized> PredicateExt<U, MA> for P {}

/// Combine two predicates with short-circuiting `AND`.
pub const fn and<U: Routable, MA, MB, A: Predicate<U, MA>, B: Predicate<U, MB>>(
    left: A,
    right: B,
) -> AndPredicate<A, B, U, MA, MB> {
    AndPredicate(left, right, PhantomData)
}

/// Combine two predicates with short-circuiting `OR`.
pub const fn or<U: Routable, MA, MB, A: Predicate<U, MA>, B: Predicate<U, MB>>(
    left: A,
    right: B,
) -> OrPredicate<A, B, U, MA, MB> {
    OrPredicate(left, right, PhantomData)
}

/// Negate a [`Predicate`].
pub const fn not<U: Routable, MA, A: Predicate<U, MA>>(predicate: A) -> NotPredicate<A, U, MA> {
    NotPredicate(predicate, PhantomData)
}

/// Wrap a custom predicate closure so it composes with [`and`], [`or`], [`not`], and [`super::MatcherExt::when`].
pub const fn predicate<M: ?Sized, F: Fn(&M) -> bool + Send + Sync>(check: F) -> FnPredicate<F> {
    FnPredicate(check)
}

/// Marker distinguishing [`Predicate`] implementations from closure [`Condition`]s.
#[doc(hidden)]
pub struct PredicateMarker<M>(PhantomData<fn(M)>);

/// A group condition can inspect the payload (or be a [`Predicate`]) and optionally
/// request a typed parameter. The marker is inferred from the function signature.
pub trait Condition<S, D, Marker, U: Routable = DefaultEvent>: Send + Sync {
    /// Return false to skip the entire group before matching routes.
    fn accepts(&self, ctx: &Context<'_, S, D, U>, message: &U::Message) -> bool;
}

impl<U: Routable, S, D, PM, P: Predicate<U, PM>> Condition<S, D, PredicateMarker<PM>, U> for P {
    fn accepts(&self, ctx: &Context<'_, S, D, U>, message: &U::Message) -> bool {
        #[cfg(feature = "std")]
        let match_ctx = MatchContext::new(message, ctx.scope_ref());
        #[cfg(not(feature = "std"))]
        let match_ctx = {
            let _ = ctx;
            MatchContext::new(message)
        };
        self.matches(&match_ctx)
    }
}

impl<U: Routable, S, D, C> Condition<S, D, (), U> for C
where
    C: Fn(&U::Message) -> bool + Send + Sync,
{
    fn accepts(&self, _: &Context<'_, S, D, U>, message: &U::Message) -> bool {
        self(message)
    }
}

impl<U: Routable, S, D, C, X: FromContext<S, D, U>> Condition<S, D, (X,), U> for C
where
    C: Fn(&U::Message, X) -> bool + Send + Sync,
{
    fn accepts(&self, ctx: &Context<'_, S, D, U>, message: &U::Message) -> bool {
        self(message, X::from_context(ctx, message))
    }
}

/// Reusable, statically dispatched middleware layer compatible with [`super::Router::layer`].
///
/// Unlike bare closures, struct types implementing `Middleware` work polymorphically across
/// any selected route plan and grant type with zero dynamic dispatch or future boxing.
pub trait Middleware<S, E, D, U: Routable = DefaultEvent, Out = ()>: Send + Sync {
    /// Parameters extracted synchronously once a route in the wrapped group matches.
    type Extracted: FromContext<S, D, U>;

    /// Wrap execution of the matched continuation `next`.
    fn call<N: Next<S, E, Out>>(
        &self,
        extracted: Self::Extracted,
        next: N,
    ) -> impl Future<Output = ResultOf<S, E, Out>> + Send;
}

/// Marker distinguishing [`Middleware`] structs from closure/function layers.
#[doc(hidden)]
pub struct MiddlewareMarker;

/// Unified adapter trait accepting either an `async fn(X, impl Next<S, E, Out>)` or a [`Middleware`]
/// struct in [`super::Router::layer`].
pub trait RouteLayer<S, E, D, G, P, U: Routable, Marker, Out = ()>: Send + Sync {
    /// Synchronous context parameters extracted after a route matches.
    type Extracted: FromContext<S, D, U>;

    /// Invoke the layer around `next`.
    fn run(
        &self,
        extracted: Self::Extracted,
        next: Proceed<P, G>,
    ) -> impl Future<Output = ResultOf<S, E, Out>> + Send;
}

impl<S, E, D, G, P, U, Out, X, L, F> RouteLayer<S, E, D, G, P, U, (X,), Out> for L
where
    U: Routable,
    X: FromContext<S, D, U>,
    L: Fn(X, Proceed<P, G>) -> F + Send + Sync,
    F: Future<Output = ResultOf<S, E, Out>> + Send,
{
    type Extracted = X;

    fn run(
        &self,
        extracted: X,
        next: Proceed<P, G>,
    ) -> impl Future<Output = ResultOf<S, E, Out>> + Send {
        self(extracted, next)
    }
}

impl<S, E, D, G, P, U, Out, M> RouteLayer<S, E, D, G, P, U, MiddlewareMarker, Out> for M
where
    U: Routable,
    G: Send,
    P: super::plan::Run<S, E, G, Out>,
    M: Middleware<S, E, D, U, Out>,
{
    type Extracted = M::Extracted;

    fn run(
        &self,
        extracted: M::Extracted,
        next: Proceed<P, G>,
    ) -> impl Future<Output = ResultOf<S, E, Out>> + Send {
        self.call(extracted, next)
    }
}

/// A function converted to a typed route. The marker distinguishes functions
/// with a grant from plain functions. Its type is inferred at registration.
#[diagnostic::on_unimplemented(
    message = "invalid handler for event `{I}`",
    note = "expected an async function taking the event, an optional Grant<G>, then extracted parameters"
)]
pub trait Handler<I, G, Args, Marker>: Send + Sync {
    /// Output produced when [`Self::Task`] completes.
    type Output;
    /// The concrete future returned by this function.
    type Task: Future<Output = Self::Output> + Send;

    /// Invoke the handler once, after selection and authorization.
    fn call(&self, input: I, grant: G, args: Args) -> Self::Task;
}

/// Marker selecting direct invocation of [`Handler`] on a matcher's raw output `I`.
#[doc(hidden)]
pub struct DirectHandler<M>(PhantomData<fn(M)>);

/// Marker selecting fallible unwrapping of `Result<T, Err>` matcher outputs (such as
/// `bot_commands::<Cmd>()` or `command_args::<T>(...)`), propagating `Err` via `Into<E>`.
#[doc(hidden)]
pub struct UnwrapHandler<M>(PhantomData<fn(M)>);

/// Adapter allowing [`super::Router::on`] to accept both direct handlers (`I`) and
/// fallible-matcher ok-handlers (`T` when the matcher outputs `Result<T, Err>` with `Err: Into<E>`).
#[diagnostic::on_unimplemented(
    message = "invalid handler for event `{Raw}`",
    note = "expected an async function taking the event (or `T` for fallible `Result<T, Err>` matchers), an optional Grant<G> (with .authorize(...) on the router), then extracted parameters"
)]
pub trait RouteHandler<Raw, G, Args, Marker, S, E, Out = ()>: Send + Sync {
    /// Invoke the route handler on the matcher's raw output.
    fn call_route(
        &self,
        input: Raw,
        grant: G,
        args: Args,
    ) -> impl Future<Output = ResultOf<S, E, Out>> + Send;
}

impl<I, G, Args, M, H, S, E, Out> RouteHandler<I, G, Args, DirectHandler<M>, S, E, Out> for H
where
    I: Send,
    G: Send,
    Args: Send,
    H: Handler<I, G, Args, M, Output = ResultOf<S, E, Out>>,
{
    fn call_route(
        &self,
        input: I,
        grant: G,
        args: Args,
    ) -> impl Future<Output = ResultOf<S, E, Out>> + Send {
        self.call(input, grant, args)
    }
}

impl<T, Err, G, Args, M, H, S, E, Out>
    RouteHandler<Result<T, Err>, G, Args, UnwrapHandler<M>, S, E, Out> for H
where
    T: Send,
    Err: Into<E> + Send,
    G: Send,
    Args: Send,
    S: Send,
    E: Send,
    Out: Send,
    H: Handler<T, G, Args, M, Output = ResultOf<S, E, Out>>,
{
    async fn call_route(&self, input: Result<T, Err>, grant: G, args: Args) -> ResultOf<S, E, Out> {
        match input {
            Ok(value) => self.call(value, grant, args).await,
            Err(err) => Err(err.into()),
        }
    }
}

impl<U: Routable, S, D> FromContext<S, D, U> for () {
    fn from_context(_: &Context<'_, S, D, U>, _: &U::Message) -> Self {}
}

macro_rules! handler {
    (@extract) => {};
    (@extract $($arg:ident),+) => {
        impl<U: Routable, S, D, $($arg: FromContext<S, D, U>),+> FromContext<S, D, U> for ($($arg,)+) {
            fn from_context(ctx: &Context<'_, S, D, U>, message: &U::Message) -> Self {
                ($($arg::from_context(ctx, message),)+)
            }
        }
    };
    ($($arg:ident $param:ident),*) => {
        handler!(@extract $($arg),*);

        impl<I, H, F, $($arg),*> Handler<I, (), ($($arg,)*), ()> for H
        where
            H: Fn(I, $($arg),*) -> F + Send + Sync,
            F: IntoFuture<IntoFuture: Send>,
        {
            type Output = F::Output;
            type Task = F::IntoFuture;

            fn call(&self, input: I, (): (), ($($param,)*): ($($arg,)*)) -> Self::Task {
                self(input, $( $param ),*).into_future()
            }
        }

        impl<I, G, H, F, $($arg),*> Handler<I, G, ($($arg,)*), Grant<G>> for H
        where
            H: Fn(I, Grant<G>, $($arg),*) -> F + Send + Sync,
            F: IntoFuture<IntoFuture: Send>,
        {
            type Output = F::Output;
            type Task = F::IntoFuture;

            fn call(&self, input: I, grant: G, ($($param,)*): ($($arg,)*)) -> Self::Task {
                self(input, Grant::new(grant), $( $param ),*).into_future()
            }
        }
    };
}

handler!();
handler!(A a);
handler!(A a, B b);
handler!(A a, B b, C c);
handler!(A a, B b, C c, T t);
