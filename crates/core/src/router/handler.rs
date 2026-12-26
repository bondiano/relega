//! Typed handler parameters. Extraction is synchronous and side-effect free.

use super::Routable;

use crate::bot::{Context, DefaultEvent, Provides};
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
#[derive(Debug)]
pub struct Grant<G>(pub G);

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

/// A group condition can inspect the message and optionally request a typed
/// parameter. The marker is inferred from the function signature.
pub trait Condition<S, D, Marker, U: Routable = DefaultEvent>: Send + Sync {
    /// Return false to skip the entire group before matching routes.
    fn accepts(&self, ctx: &Context<'_, S, D, U>, message: &U::Message) -> bool;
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

/// A function converted to a typed route. The marker distinguishes functions
/// with a grant from plain functions. Its type is inferred at registration.
#[diagnostic::on_unimplemented(
    message = "invalid handler for event `{I}`",
    note = "expected an async function taking the event, an optional Grant<G>, then extracted parameters"
)]
pub trait Handler<I, G, Args, Marker>: Send + Sync {
    /// The concrete future returned by this function.
    type Task: Future + Send;

    /// Invoke the handler once, after selection and authorization.
    fn call(&self, input: I, grant: G, args: Args) -> Self::Task;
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
            type Task = F::IntoFuture;

            fn call(&self, input: I, grant: G, ($($param,)*): ($($arg,)*)) -> Self::Task {
                self(input, Grant(grant), $( $param ),*).into_future()
            }
        }
    };
}

handler!();
handler!(A a);
handler!(A a, B b);
handler!(A a, B b, C c);
handler!(A a, B b, C c, T t);
