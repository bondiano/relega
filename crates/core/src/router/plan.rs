//! Internal building blocks. Each node stores one concrete child or a pair.
//! Keep the selected route's type separate from the entire selector tree.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use core::any::type_name;
use core::convert::Infallible;
use core::future::ready;
use core::marker::PhantomData;

use super::{
    Access, Condition, FromContext, Handler, MatchContext, Matcher, Next, Proceed, ResultOf,
    Routable, RouteHandler, RouteLayer, Stored,
};
use crate::bot::{Change, Context, DefaultEvent};
use crate::metadata::{ALL_UPDATE_MASK, PluginMeta, RouteDescriptor};
use crate::scene::Scene;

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

/// Zero-allocation stack buffer recording enclosing `.named(...)` groups during route selection.
///
/// Only copied into `RouteMatch` when a leaf route actually matches; unmatched named groups
/// perform zero heap allocations and zero mutex locks.
pub struct GroupStack<'a> {
    inline: [&'a str; 16],
    len: usize,
    overflow: Vec<&'a str>,
}

impl<'a> GroupStack<'a> {
    #[inline]
    pub(super) const fn new() -> Self {
        Self {
            inline: [""; 16],
            len: 0,
            overflow: Vec::new(),
        }
    }

    #[inline]
    fn push(&mut self, name: &'a str) {
        if self.len < self.inline.len() {
            self.inline[self.len] = name;
        } else {
            self.overflow.push(name);
        }
        self.len += 1;
    }

    #[inline]
    fn pop(&mut self) {
        if self.len > self.inline.len() {
            let _ = self.overflow.pop();
        }
        self.len = self.len.saturating_sub(1);
    }

    #[cfg(feature = "std")]
    pub(super) fn to_owned_path(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.len);
        let inline_count = self.len.min(self.inline.len());
        for &seg in &self.inline[..inline_count] {
            out.push(seg.to_owned());
        }
        for &seg in &self.overflow {
            out.push(seg.to_owned());
        }
        out
    }
}

#[cfg(feature = "std")]
fn record_leaf(
    ctx: &Context<'_, impl Sized, impl Sized, impl Sized>,
    groups: &GroupStack<'_>,
    leaf: Option<String>,
    handler: &'static str,
) {
    let group_path = groups.to_owned_path();
    #[cfg(all(feature = "telegram", not(target_os = "none")))]
    if !group_path.is_empty() {
        tracing::debug!(
            route.group = %group_path.join("/"),
            route.leaf = leaf.as_deref().unwrap_or("<unnamed>"),
            route.handler = handler,
            "selected route in named group"
        );
    }
    ctx.scope_ref().set_route_match(RouteMatch {
        group_path,
        leaf,
        handler,
    });
}

#[derive(Clone, Copy, Default)]
pub struct DescribeCtx<'a> {
    pub stage: Option<&'a str>,
    pub has_guard: bool,
    pub has_auth: bool,
    pub layers: usize,
}

pub trait Select<S, E, D, G, U: Routable = DefaultEvent, Out = ()>: Send + Sync {
    type Plan: Run<S, E, G, Out>;

    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan>;

    fn metadata(&self) -> PluginMeta {
        PluginMeta::empty()
    }

    fn interest_mask(&self) -> u64 {
        self.metadata().interest_mask()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let _ = (groups, dctx, out);
    }
}

pub trait Run<S, E, G, Out = ()>: Send {
    fn run(self, grant: G) -> impl Future<Output = ResultOf<S, E, Out>> + Send;
}

pub struct Empty;

impl<U: Routable, S: Send, E: Send, D, G, Out: Send> Select<S, E, D, G, U, Out> for Empty {
    type Plan = Infallible;

    fn select<'a>(
        &'a self,
        _: &Context<'_, S, D, U>,
        _: &MatchContext<'_, U>,
        _: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        None
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::empty()
    }

    fn interest_mask(&self) -> u64 {
        0
    }
}

impl<S: Send, E: Send, G, Out: Send> Run<S, E, G, Out> for Infallible {
    fn run(self, _: G) -> impl Future<Output = ResultOf<S, E, Out>> + Send {
        ready(Ok(Change::Pass))
    }
}

pub struct Chain<L, R>(pub(super) L, pub(super) R, pub(super) u64, pub(super) u64);

pub enum Branch<L, R> {
    Left(L),
    Right(R),
}

impl<
    U: Routable,
    S,
    E,
    D,
    G: Send,
    Out,
    L: Select<S, E, D, G, U, Out>,
    R: Select<S, E, D, G, U, Out>,
> Select<S, E, D, G, U, Out> for Chain<L, R>
{
    type Plan = Branch<L::Plan, R::Plan>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let mask = match_ctx.interest_mask();
        if (self.2 & mask) != 0
            && let Some(plan) = self.0.select(ctx, match_ctx, groups)
        {
            return Some(Branch::Left(plan));
        }
        if (self.3 & mask) != 0
            && let Some(plan) = self.1.select(ctx, match_ctx, groups)
        {
            return Some(Branch::Right(plan));
        }
        None
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata().union(self.1.metadata())
    }

    fn interest_mask(&self) -> u64 {
        self.2 | self.3
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        self.0.describe(groups, dctx, out);
        self.1.describe(groups, dctx, out);
    }
}

impl<S, E, G: Send, Out, L: Run<S, E, G, Out>, R: Run<S, E, G, Out>> Run<S, E, G, Out>
    for Branch<L, R>
{
    async fn run(self, grant: G) -> ResultOf<S, E, Out> {
        match self {
            Self::Left(left) => left.run(grant).await,
            Self::Right(right) => right.run(grant).await,
        }
    }
}

pub struct Route<X, H, I, A, M, XM>(
    pub(super) X,
    pub(super) Stored<H>,
    pub(super) Option<String>,
    pub(super) PhantomData<fn(I, A, M, XM)>,
);
pub struct Call<H, I, A, M>(Stored<H>, I, A, PhantomData<fn(M)>);

impl<U: Routable, S, E, D, G: Send, Out, X, H, I, A, M, XM> Select<S, E, D, G, U, Out>
    for Route<X, H, I, A, M, XM>
where
    X: Matcher<U, XM, Output = I>,
    I: Send,
    H: RouteHandler<I, G, A, M, S, E, Out>,
    Stored<H>: Clone,
    A: FromContext<S, D, U>,
{
    type Plan = Call<H, I, A, M>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let event = self.0.extract(match_ctx)?;
        #[cfg(feature = "std")]
        if ctx.scope_ref().tracks_routes() {
            let leaf = self.2.clone().or_else(|| self.0.label());
            record_leaf(ctx, groups, leaf, type_name::<H>());
        }
        #[cfg(not(feature = "std"))]
        let _ = groups;
        Some(Call(
            self.1.clone(),
            event,
            A::from_context(ctx, match_ctx.message),
            PhantomData,
        ))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let meta = self.0.metadata();
        let update_mask = meta.interest_mask();
        out.push(RouteDescriptor {
            group_path: groups.clone(),
            stage: dctx.stage.map(ToOwned::to_owned),
            leaf: self.2.clone().or_else(|| self.0.label()),
            handler: type_name::<H>(),
            update_mask,
            is_opaque: update_mask == ALL_UPDATE_MASK,
            has_guard: dctx.has_guard,
            has_auth: dctx.has_auth,
            layers: dctx.layers,
            is_catch_all: self.0.is_catch_all(),
        });
    }
}

impl<S, E, G: Send, Out, H, I: Send, A: Send, M> Run<S, E, G, Out> for Call<H, I, A, M>
where
    H: RouteHandler<I, G, A, M, S, E, Out>,
{
    async fn run(self, grant: G) -> ResultOf<S, E, Out> {
        self.0.call_route(self.1, grant, self.2).await
    }
}

type SplitMarker<T, Err, A1, A2, M1, M2, XM> = PhantomData<fn(T, Err, A1, A2, M1, M2, XM)>;

pub struct SplitRoute<X, H1, H2, T, Err, A1, A2, M1, M2, XM>(
    pub(super) X,
    pub(super) Stored<(H1, H2)>,
    pub(super) Option<String>,
    pub(super) SplitMarker<T, Err, A1, A2, M1, M2, XM>,
);

pub enum SplitCall<H1, H2, T, Err, A1, A2, M1, M2> {
    Ok(Stored<(H1, H2)>, T, A1, PhantomData<fn(M1)>),
    Err(Stored<(H1, H2)>, Err, A2, PhantomData<fn(M2)>),
}

impl<U, S, E, D, G, Out, X, H1, H2, T, Err, A1, A2, M1, M2, XM> Select<S, E, D, G, U, Out>
    for SplitRoute<X, H1, H2, T, Err, A1, A2, M1, M2, XM>
where
    U: Routable,
    X: Matcher<U, XM, Output = Result<T, Err>>,
    T: Send,
    Err: Send,
    G: Send,
    H1: Handler<T, G, A1, M1, Output = ResultOf<S, E, Out>>,
    H2: Handler<Err, (), A2, M2, Output = ResultOf<S, E, Out>>,
    Stored<(H1, H2)>: Clone,
    A1: FromContext<S, D, U>,
    A2: FromContext<S, D, U>,
{
    type Plan = SplitCall<H1, H2, T, Err, A1, A2, M1, M2>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        match self.0.extract(match_ctx)? {
            Ok(value) => {
                #[cfg(feature = "std")]
                if ctx.scope_ref().tracks_routes() {
                    let leaf = self.2.clone().or_else(|| self.0.label());
                    record_leaf(ctx, groups, leaf, type_name::<H1>());
                }
                #[cfg(not(feature = "std"))]
                let _ = groups;
                Some(SplitCall::Ok(
                    self.1.clone(),
                    value,
                    A1::from_context(ctx, match_ctx.message),
                    PhantomData,
                ))
            }
            Err(err) => {
                #[cfg(feature = "std")]
                if ctx.scope_ref().tracks_routes() {
                    let leaf = self.2.clone().or_else(|| self.0.label());
                    record_leaf(ctx, groups, leaf, type_name::<H2>());
                }
                #[cfg(not(feature = "std"))]
                let _ = groups;
                Some(SplitCall::Err(
                    self.1.clone(),
                    err,
                    A2::from_context(ctx, match_ctx.message),
                    PhantomData,
                ))
            }
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let meta = self.0.metadata();
        let update_mask = meta.interest_mask();
        out.push(RouteDescriptor {
            group_path: groups.clone(),
            stage: dctx.stage.map(ToOwned::to_owned),
            leaf: self.2.clone().or_else(|| self.0.label()),
            handler: type_name::<H1>(),
            update_mask,
            is_opaque: update_mask == ALL_UPDATE_MASK,
            has_guard: dctx.has_guard,
            has_auth: dctx.has_auth,
            layers: dctx.layers,
            is_catch_all: self.0.is_catch_all(),
        });
    }
}

impl<S, E, G, Out, H1, H2, T, Err, A1, A2, M1, M2> Run<S, E, G, Out>
    for SplitCall<H1, H2, T, Err, A1, A2, M1, M2>
where
    G: Send,
    T: Send,
    Err: Send,
    A1: Send,
    A2: Send,
    H1: Handler<T, G, A1, M1, Output = ResultOf<S, E, Out>>,
    H2: Handler<Err, (), A2, M2, Output = ResultOf<S, E, Out>>,
{
    async fn run(self, grant: G) -> ResultOf<S, E, Out> {
        match self {
            Self::Ok(pair, value, args, _) => pair.0.call(value, grant, args).await,
            Self::Err(pair, err, args, _) => pair.1.call(err, (), args).await,
        }
    }
}

pub struct Named<R>(pub(super) R, pub(super) String);

impl<U: Routable, S, E, D, G, Out, R: Select<S, E, D, G, U, Out>> Select<S, E, D, G, U, Out>
    for Named<R>
{
    type Plan = R::Plan;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let pushed = !self.1.is_empty();
        if pushed {
            groups.push(self.1.as_str());
        }
        let plan = self.0.select(ctx, match_ctx, groups);
        if pushed {
            groups.pop();
        }
        plan
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn interest_mask(&self) -> u64 {
        self.0.interest_mask()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let pushed = !self.1.is_empty();
        if pushed {
            groups.push(self.1.clone());
        }
        self.0.describe(groups, dctx, out);
        if pushed {
            let _ = groups.pop();
        }
    }
}

pub struct Filter<R, C, M>(pub(super) R, pub(super) C, pub(super) PhantomData<fn(M)>);

impl<U: Routable, S, E, D, G, Out, R, C, M> Select<S, E, D, G, U, Out> for Filter<R, C, M>
where
    R: Select<S, E, D, G, U, Out>,
    C: Condition<S, D, M, U>,
{
    type Plan = R::Plan;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        if self.1.accepts(ctx, match_ctx.message) {
            self.0.select(ctx, match_ctx, groups)
        } else {
            None
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn interest_mask(&self) -> u64 {
        self.0.interest_mask()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        mut dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        dctx.has_guard = true;
        self.0.describe(groups, dctx, out);
    }
}

pub struct At<R, T>(pub(super) R, pub(super) T);

impl<U: Routable, S: Scene, E, D, G, Out, R: Select<S, E, D, G, U, Out>> Select<S, E, D, G, U, Out>
    for At<R, S::Stage>
{
    type Plan = R::Plan;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        if ctx.session.stage() == self.1 {
            self.0.select(ctx, match_ctx, groups)
        } else {
            None
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn interest_mask(&self) -> u64 {
        self.0.interest_mask()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        mut dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        if dctx.stage.is_none() {
            dctx.stage = Some(type_name::<S::Stage>());
        }
        self.0.describe(groups, dctx, out);
    }
}

pub struct Layer<R, L, Marker>(
    pub(super) R,
    pub(super) Stored<L>,
    pub(super) PhantomData<fn(Marker)>,
);
pub struct Wrapped<P, L, X, D, U, Marker>(P, Stored<L>, X, PhantomData<fn(D, U, Marker)>);

impl<U: Routable, S, E, D, G: Send, Out, R, L, Marker> Select<S, E, D, G, U, Out>
    for Layer<R, L, Marker>
where
    R: Select<S, E, D, G, U, Out>,
    L: RouteLayer<S, E, D, G, R::Plan, U, Marker, Out>,
    Stored<L>: Clone,
{
    type Plan = Wrapped<R::Plan, L, L::Extracted, D, U, Marker>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let plan = self.0.select(ctx, match_ctx, groups)?;
        Some(Wrapped(
            plan,
            self.1.clone(),
            L::Extracted::from_context(ctx, match_ctx.message),
            PhantomData,
        ))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn interest_mask(&self) -> u64 {
        self.0.interest_mask()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        mut dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        dctx.layers = dctx.layers.saturating_add(1);
        self.0.describe(groups, dctx, out);
    }
}

impl<S, E, D, G, Out, P, U, L, X, Marker> Run<S, E, G, Out> for Wrapped<P, L, X, D, U, Marker>
where
    U: Routable,
    G: Send,
    P: Send,
    X: Send,
    L: RouteLayer<S, E, D, G, P, U, Marker, Out, Extracted = X>,
{
    async fn run(self, grant: G) -> ResultOf<S, E, Out> {
        self.1.run(self.2, Proceed(self.0, grant)).await
    }
}

impl<S, E, G: Send, Out, P: Run<S, E, G, Out>> Next<S, E, Out> for Proceed<P, G> {
    fn run(self) -> impl Future<Output = ResultOf<S, E, Out>> + Send {
        self.0.run(self.1)
    }
}

pub struct Authorized<R, C, H, Params>(
    pub(super) R,
    pub(super) Stored<(C, H)>,
    pub(super) PhantomData<fn(Params)>,
);

pub struct Check<P, C, H, X, A, Types>(P, Stored<(C, H)>, X, A, PhantomData<fn(Types)>);

impl<U: Routable, S, E, D, G, Out, R, C, X, Reason, F, H, A, M> Select<S, E, D, (), U, Out>
    for Authorized<R, C, H, (G, X, Reason, A, M)>
where
    G: Send,
    R: Select<S, E, D, G, U, Out>,
    X: FromContext<S, D, U>,
    Reason: Send,
    C: Fn(X) -> F + Send + Sync,
    F: Future<Output = Result<Access<G, Reason>, E>> + Send,
    H: Handler<Reason, (), A, M, Output = ResultOf<S, E, Out>>,
    Stored<(C, H)>: Clone,
    A: FromContext<S, D, U>,
{
    type Plan = Check<R::Plan, C, H, X, A, (G, Reason, M)>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let plan = self.0.select(ctx, match_ctx, groups)?;
        Some(Check(
            plan,
            self.1.clone(),
            X::from_context(ctx, match_ctx.message),
            A::from_context(ctx, match_ctx.message),
            PhantomData,
        ))
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }

    fn interest_mask(&self) -> u64 {
        self.0.interest_mask()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        mut dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        dctx.has_auth = true;
        self.0.describe(groups, dctx, out);
    }
}

impl<S, E, G, Out, P, C, H, X, A, Reason, M, F> Run<S, E, (), Out>
    for Check<P, C, H, X, A, (G, Reason, M)>
where
    G: Send,
    P: Run<S, E, G, Out>,
    X: Send,
    A: Send,
    Reason: Send,
    C: Fn(X) -> F + Send + Sync,
    F: Future<Output = Result<Access<G, Reason>, E>> + Send,
    H: Handler<Reason, (), A, M, Output = ResultOf<S, E, Out>>,
{
    async fn run(self, (): ()) -> ResultOf<S, E, Out> {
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
