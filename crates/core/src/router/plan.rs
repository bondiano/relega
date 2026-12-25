//! Internal building blocks. Each node stores one concrete child or a pair.
//! Keep the selected route's type separate from the entire selector tree.

use core::convert::Infallible;
use core::future::ready;
use core::marker::PhantomData;

use super::{Access, Condition, FromContext, Handler, Next, Proceed, ResultOf, Routable, Stored};
use crate::bot::{Change, Context, DefaultEvent};
use crate::scene::Scene;

pub trait Select<S, E, D, G, U: Routable = DefaultEvent>: Send + Sync {
    type Plan: Run<S, E, G>;
    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan>;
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
}

impl<S, E, G: Send, L: Run<S, E, G>, R: Run<S, E, G>> Run<S, E, G> for Branch<L, R> {
    async fn run(self, grant: G) -> ResultOf<S, E> {
        match self {
            Self::Left(left) => left.run(grant).await,
            Self::Right(right) => right.run(grant).await,
        }
    }
}

pub struct Route<X, H, I, A, M>(
    pub(super) X,
    pub(super) Stored<H>,
    pub(super) PhantomData<fn(I, A, M)>,
);
pub struct Call<H, I, A, M>(Stored<H>, I, A, PhantomData<fn(M)>);

impl<U: Routable, S, E, D, G, X, H, I, A, M> Select<S, E, D, G, U> for Route<X, H, I, A, M>
where
    X: Fn(&U::Message) -> Option<I> + Send + Sync,
    I: Send,
    H: Handler<I, G, A, M, Task: Future<Output = ResultOf<S, E>>>,
    Stored<H>: Clone,
    A: FromContext<S, D, U>,
{
    type Plan = Call<H, I, A, M>;

    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        let event = (self.0)(msg)?;
        Some(Call(
            self.1.clone(),
            event,
            A::from_context(ctx, msg),
            PhantomData,
        ))
    }
}

impl<S, E, G, H, I: Send, A: Send, M> Run<S, E, G> for Call<H, I, A, M>
where
    H: Handler<I, G, A, M, Task: Future<Output = ResultOf<S, E>>>,
{
    fn run(self, grant: G) -> impl Future<Output = ResultOf<S, E>> + Send {
        self.0.call(self.1, grant, self.2)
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
}

pub struct Layer<R, L, X>(
    pub(super) R,
    pub(super) Stored<L>,
    pub(super) PhantomData<fn(X)>,
);
pub struct Wrapped<P, L, X>(P, Stored<L>, X);

impl<U: Routable, S, E, D, G, R, L, X, F> Select<S, E, D, G, U> for Layer<R, L, X>
where
    R: Select<S, E, D, G, U>,
    L: Fn(X, Proceed<R::Plan, G>) -> F + Send + Sync,
    Stored<L>: Clone,
    X: FromContext<S, D, U>,
    F: Future<Output = ResultOf<S, E>> + Send,
{
    type Plan = Wrapped<R::Plan, L, X>;
    fn select(&self, ctx: &Context<'_, S, D, U>, msg: &U::Message) -> Option<Self::Plan> {
        let plan = self.0.select(ctx, msg)?;
        Some(Wrapped(plan, self.1.clone(), X::from_context(ctx, msg)))
    }
}

impl<S, E, G, P: Send, L, X: Send, F> Run<S, E, G> for Wrapped<P, L, X>
where
    L: Fn(X, Proceed<P, G>) -> F + Send + Sync,
    F: Future<Output = ResultOf<S, E>> + Send,
{
    fn run(self, grant: G) -> impl Future<Output = ResultOf<S, E>> + Send {
        (self.1)(self.2, Proceed(self.0, grant))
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
    H: Handler<Reason, (), A, M, Task: Future<Output = ResultOf<S, E>>>,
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
    H: Handler<Reason, (), A, M, Task: Future<Output = ResultOf<S, E>>>,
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
