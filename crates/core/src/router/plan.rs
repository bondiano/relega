//! Internal building blocks. Each node stores one concrete child or a pair.
//! Keep the selected route's type separate from the entire selector tree.

use alloc::string::String;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use core::any::type_name;
use core::convert::Infallible;
use core::future::ready;
use core::marker::PhantomData;

use super::{
    Access, Condition, FromContext, Handler, MatchContext, Matcher, Next, Proceed, ResultOf,
    Routable, RouteLayer, Stored,
};
use crate::bot::{Change, Context, DefaultEvent};
use crate::metadata::PluginMeta;
use crate::scene::Scene;
#[cfg(feature = "std")]
use crate::scope::TurnScope;

/// Diagnostic trace of the selected route leaf and handler stored in `TurnScope`
/// when `std` is enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteMatch {
    /// Outermost-to-innermost named groups enclosing the matched route.
    pub group_path: Vec<String>,
    /// Optional matcher or explicit `.on_named(...)` leaf label.
    pub leaf: Option<String>,
    /// Rust type name of the selected handler function.
    pub handler: &'static str,
}

impl RouteMatch {
    /// Join outermost-to-innermost group names and optional leaf label with `/`.
    #[must_use]
    pub fn path(&self) -> String {
        let mut out = self.group_path.join("/");
        if let Some(leaf) = &self.leaf {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(leaf);
        }
        out
    }
}

#[cfg(feature = "std")]
#[derive(Clone, Default)]
struct ActiveGroupPath(Vec<String>);

#[cfg(feature = "std")]
struct ActiveGroupGuard<'a> {
    scope: &'a TurnScope,
    previous: Option<ActiveGroupPath>,
}

#[cfg(feature = "std")]
impl<'a> ActiveGroupGuard<'a> {
    fn push(scope: &'a TurnScope, group: &str) -> Self {
        use alloc::borrow::ToOwned;
        let previous = scope.get::<ActiveGroupPath>();
        let mut next = previous.clone().unwrap_or_default();
        next.0.push(group.to_owned());
        scope.insert(next);
        Self { scope, previous }
    }
}

#[cfg(feature = "std")]
impl Drop for ActiveGroupGuard<'_> {
    fn drop(&mut self) {
        if let Some(prev) = self.previous.take() {
            self.scope.insert(prev);
        } else {
            self.scope.remove::<ActiveGroupPath>();
        }
    }
}

#[cfg(feature = "std")]
fn record_leaf(
    ctx: &Context<'_, impl Sized, impl Sized, impl Sized>,
    leaf: Option<String>,
    handler: &'static str,
) {
    let group_path = ctx
        .scope
        .get::<ActiveGroupPath>()
        .map_or_else(Vec::new, |path| path.0);
    #[cfg(all(feature = "telegram", not(target_os = "none")))]
    if !group_path.is_empty() {
        tracing::debug!(
            route.group = %group_path.join("/"),
            route.leaf = leaf.as_deref().unwrap_or("<unnamed>"),
            route.handler = handler,
            "selected route in named group"
        );
    }
    ctx.scope.insert(RouteMatch {
        group_path,
        leaf,
        handler,
    });
}

pub trait Select<S, E, D, G, U: Routable = DefaultEvent>: Send + Sync {
    type Plan: Run<S, E, G>;
    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan>;

    fn metadata(&self) -> PluginMeta {
        PluginMeta::empty()
    }
}

pub trait Run<S, E, G>: Send {
    fn run(self, grant: G) -> impl Future<Output = ResultOf<S, E>> + Send;
}

pub struct Empty;

impl<U: Routable, S: Send, E: Send, D, G> Select<S, E, D, G, U> for Empty {
    type Plan = Infallible;

    fn select(&self, _: &Context<'_, S, D, U>, _: &U::Message) -> Option<Self::Plan> {
        None
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::empty()
    }
}

impl<S: Send, E: Send, G> Run<S, E, G> for Infallible {
    fn run(self, _: G) -> impl Future<Output = ResultOf<S, E>> + Send {
        ready(Ok(Change::Pass))
    }
}

pub struct Chain<L, R>(pub(super) L, pub(super) R);
pub enum Branch<L, R> {
    Left(L),
    Right(R),
}

impl<U: Routable, S, E, D, G: Send, L: Select<S, E, D, G, U>, R: Select<S, E, D, G, U>>
    Select<S, E, D, G, U> for Chain<L, R>
{
    type Plan = Branch<L::Plan, R::Plan>;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        self.0
            .select(ctx, msg)
            .map(Branch::Left)
            .or_else(|| self.1.select(ctx, msg).map(Branch::Right))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata().union(self.1.metadata())
    }
}

impl<S, E, G: Send, L: Run<S, E, G>, R: Run<S, E, G>> Run<S, E, G> for Branch<L, R> {
    async fn run(self, grant: G) -> ResultOf<S, E> {
        match self {
            Self::Left(left) => left.run(grant).await,
            Self::Right(right) => right.run(grant).await,
        }
    }
}

pub struct Route<X, H, I, A, M, XM>(
    pub(super) X,
    pub(super) Stored<H>,
    #[cfg_attr(not(feature = "std"), allow(dead_code))] pub(super) Option<String>,
    pub(super) PhantomData<fn(I, A, M, XM)>,
);
pub struct Call<H, I, A, M>(Stored<H>, I, A, PhantomData<fn(M)>);

impl<U: Routable, S, E, D, G, X, H, I, A, M, XM> Select<S, E, D, G, U> for Route<X, H, I, A, M, XM>
where
    X: Matcher<U, XM, Output = I>,
    I: Send,
    H: Handler<I, G, A, M, Output = ResultOf<S, E>>,
    Stored<H>: Clone,
    A: FromContext<S, D, U>,
{
    type Plan = Call<H, I, A, M>;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        #[cfg(feature = "std")]
        let match_ctx = MatchContext::new(msg, &ctx.scope);
        #[cfg(not(feature = "std"))]
        let match_ctx = MatchContext::new(msg);
        let event = self.0.extract(&match_ctx)?;
        #[cfg(feature = "std")]
        {
            let leaf = self.2.clone().or_else(|| self.0.label());
            record_leaf(ctx, leaf, type_name::<H>());
        }
        Some(Call(
            self.1.clone(),
            event,
            A::from_context(ctx, msg),
            PhantomData,
        ))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

impl<S, E, G, H, I: Send, A: Send, M> Run<S, E, G> for Call<H, I, A, M>
where
    H: Handler<I, G, A, M, Output = ResultOf<S, E>>,
{
    fn run(self, grant: G) -> impl Future<Output = ResultOf<S, E>> + Send {
        self.0.call(self.1, grant, self.2)
    }
}

type SplitMarker<T, Err, A1, A2, M1, M2, XM> = PhantomData<fn(T, Err, A1, A2, M1, M2, XM)>;

pub struct SplitRoute<X, H1, H2, T, Err, A1, A2, M1, M2, XM>(
    pub(super) X,
    pub(super) Stored<(H1, H2)>,
    #[cfg_attr(not(feature = "std"), allow(dead_code))] pub(super) Option<String>,
    pub(super) SplitMarker<T, Err, A1, A2, M1, M2, XM>,
);

pub enum SplitCall<H1, H2, T, Err, A1, A2, M1, M2> {
    Ok(Stored<(H1, H2)>, T, A1, PhantomData<fn(M1)>),
    Err(Stored<(H1, H2)>, Err, A2, PhantomData<fn(M2)>),
}

impl<U, S, E, D, G, X, H1, H2, T, Err, A1, A2, M1, M2, XM> Select<S, E, D, G, U>
    for SplitRoute<X, H1, H2, T, Err, A1, A2, M1, M2, XM>
where
    U: Routable,
    X: Matcher<U, XM, Output = Result<T, Err>>,
    T: Send,
    Err: Send,
    G: Send,
    H1: Handler<T, G, A1, M1, Output = ResultOf<S, E>>,
    H2: Handler<Err, (), A2, M2, Output = ResultOf<S, E>>,
    Stored<(H1, H2)>: Clone,
    A1: FromContext<S, D, U>,
    A2: FromContext<S, D, U>,
{
    type Plan = SplitCall<H1, H2, T, Err, A1, A2, M1, M2>;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        #[cfg(feature = "std")]
        let match_ctx = MatchContext::new(msg, &ctx.scope);
        #[cfg(not(feature = "std"))]
        let match_ctx = MatchContext::new(msg);
        match self.0.extract(&match_ctx)? {
            Ok(value) => {
                #[cfg(feature = "std")]
                {
                    let leaf = self.2.clone().or_else(|| self.0.label());
                    record_leaf(ctx, leaf, type_name::<H1>());
                }
                Some(SplitCall::Ok(
                    self.1.clone(),
                    value,
                    A1::from_context(ctx, msg),
                    PhantomData,
                ))
            }
            Err(err) => {
                #[cfg(feature = "std")]
                {
                    let leaf = self.2.clone().or_else(|| self.0.label());
                    record_leaf(ctx, leaf, type_name::<H2>());
                }
                Some(SplitCall::Err(
                    self.1.clone(),
                    err,
                    A2::from_context(ctx, msg),
                    PhantomData,
                ))
            }
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

impl<S, E, G, H1, H2, T, Err, A1, A2, M1, M2> Run<S, E, G>
    for SplitCall<H1, H2, T, Err, A1, A2, M1, M2>
where
    G: Send,
    T: Send,
    Err: Send,
    A1: Send,
    A2: Send,
    H1: Handler<T, G, A1, M1, Output = ResultOf<S, E>>,
    H2: Handler<Err, (), A2, M2, Output = ResultOf<S, E>>,
{
    async fn run(self, grant: G) -> ResultOf<S, E> {
        match self {
            Self::Ok(pair, value, args, _) => pair.0.call(value, grant, args).await,
            Self::Err(pair, err, args, _) => pair.1.call(err, (), args).await,
        }
    }
}

pub struct Named<R>(
    pub(super) R,
    #[cfg_attr(not(feature = "std"), allow(dead_code))] pub(super) String,
);

impl<U: Routable, S, E, D, G, R: Select<S, E, D, G, U>> Select<S, E, D, G, U> for Named<R> {
    type Plan = R::Plan;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        #[cfg(feature = "std")]
        let _guard = (!self.1.is_empty()).then(|| ActiveGroupGuard::push(&ctx.scope, &self.1));
        self.0.select(ctx, msg)
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

pub struct Filter<R, C, M>(pub(super) R, pub(super) C, pub(super) PhantomData<fn(M)>);

impl<U: Routable, S, E, D, G, R, C, M> Select<S, E, D, G, U> for Filter<R, C, M>
where
    R: Select<S, E, D, G, U>,
    C: Condition<S, D, M, U>,
{
    type Plan = R::Plan;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        if self.1.accepts(ctx, msg) {
            self.0.select(ctx, msg)
        } else {
            None
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

pub struct At<R, T>(pub(super) R, pub(super) T);

impl<U: Routable, S: Scene, E, D, G, R: Select<S, E, D, G, U>> Select<S, E, D, G, U>
    for At<R, S::Stage>
{
    type Plan = R::Plan;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        if ctx.session.stage() == self.1 {
            self.0.select(ctx, msg)
        } else {
            None
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

pub struct Layer<R, L, Marker>(
    pub(super) R,
    pub(super) Stored<L>,
    pub(super) PhantomData<fn(Marker)>,
);
pub struct Wrapped<P, L, X, D, U, Marker>(P, Stored<L>, X, PhantomData<fn(D, U, Marker)>);

impl<U: Routable, S, E, D, G: Send, R, L, Marker> Select<S, E, D, G, U> for Layer<R, L, Marker>
where
    R: Select<S, E, D, G, U>,
    L: RouteLayer<S, E, D, G, R::Plan, U, Marker>,
    Stored<L>: Clone,
{
    type Plan = Wrapped<R::Plan, L, L::Extracted, D, U, Marker>;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        let plan = self.0.select(ctx, msg)?;
        Some(Wrapped(
            plan,
            self.1.clone(),
            L::Extracted::from_context(ctx, msg),
            PhantomData,
        ))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

impl<S, E, D, G, P, U, L, X, Marker> Run<S, E, G> for Wrapped<P, L, X, D, U, Marker>
where
    U: Routable,
    G: Send,
    P: Send,
    X: Send,
    L: RouteLayer<S, E, D, G, P, U, Marker, Extracted = X>,
{
    async fn run(self, grant: G) -> ResultOf<S, E> {
        self.1.run(self.2, Proceed(self.0, grant)).await
    }
}

impl<S, E, G: Send, P: Run<S, E, G>> Next<S, E> for Proceed<P, G> {
    fn run(self) -> impl Future<Output = ResultOf<S, E>> + Send {
        self.0.run(self.1)
    }
}

pub struct Authorized<R, C, H, Params>(
    pub(super) R,
    pub(super) Stored<(C, H)>,
    pub(super) PhantomData<fn(Params)>,
);

pub struct Check<P, C, H, X, A, Types>(P, Stored<(C, H)>, X, A, PhantomData<fn(Types)>);

impl<U: Routable, S, E, D, G, R, C, X, Reason, F, H, A, M> Select<S, E, D, (), U>
    for Authorized<R, C, H, (G, X, Reason, A, M)>
where
    G: Send,
    R: Select<S, E, D, G, U>,
    X: FromContext<S, D, U>,
    Reason: Send,
    C: Fn(X) -> F + Send + Sync,
    F: Future<Output = Result<Access<G, Reason>, E>> + Send,
    H: Handler<Reason, (), A, M, Output = ResultOf<S, E>>,
    Stored<(C, H)>: Clone,
    A: FromContext<S, D, U>,
{
    type Plan = Check<R::Plan, C, H, X, A, (G, Reason, M)>;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        let plan = self.0.select(ctx, msg)?;
        Some(Check(
            plan,
            self.1.clone(),
            X::from_context(ctx, msg),
            A::from_context(ctx, msg),
            PhantomData,
        ))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

impl<S, E, G, P, C, H, X, A, Reason, M, F> Run<S, E, ()> for Check<P, C, H, X, A, (G, Reason, M)>
where
    G: Send,
    P: Run<S, E, G>,
    X: Send,
    A: Send,
    Reason: Send,
    C: Fn(X) -> F + Send + Sync,
    F: Future<Output = Result<Access<G, Reason>, E>> + Send,
    H: Handler<Reason, (), A, M, Output = ResultOf<S, E>>,
{
    async fn run(self, (): ()) -> ResultOf<S, E> {
        let (check, denied) = (&self.1.0, &self.1.1);
        let decision = check(self.2).await?;
        match decision {
            Access::Allow(grant) => self.0.run(grant).await,
            Access::Deny(reason) => match denied.call(reason, (), self.3).await? {
                Change::Pass => Ok(Change::Handled),
                outcome => Ok(outcome),
            },
        }
    }
}
