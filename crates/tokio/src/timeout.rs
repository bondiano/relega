//! Per-group async handler timeout middleware (`P3`: `AC-P3.2`).
//!
//! Dropping the inner continuation on deadline triggers all inner RAII destructors
//! (such as typing indicators and rate-limit slots) deterministically.

use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::time::Duration;

use relega_core::bot::Change;
use relega_core::router::{FromContext, Middleware, Next, Routable};
use tokio::time::timeout;

/// Router [`Middleware`] bounding execution of inner layers and the selected handler (`AC-P3.2`).
#[derive(Clone)]
pub struct TimeoutLayer<X, F> {
    duration: Duration,
    on_timeout: F,
    _marker: PhantomData<fn(X)>,
}

impl<X, F> fmt::Debug for TimeoutLayer<X, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeoutLayer")
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

/// Build a [`TimeoutLayer`] that cancels inner execution after `duration` and runs `on_timeout` (`AC-P3.2`).
pub const fn handler_timeout<S, E, X, F, Fut>(
    duration: Duration,
    on_timeout: F,
) -> TimeoutLayer<X, F>
where
    F: Fn(X) -> Fut + Send + Sync + Clone,
    Fut: Future<Output = Result<Change<S>, E>> + Send,
{
    TimeoutLayer {
        duration,
        on_timeout,
        _marker: PhantomData,
    }
}

impl<S, E, D, U, X, F, Fut> Middleware<S, E, D, U> for TimeoutLayer<X, F>
where
    U: Routable,
    S: Send,
    E: Send,
    X: FromContext<S, D, U>,
    F: Fn(X) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Change<S>, E>> + Send,
{
    type Extracted = X;

    async fn call<N: Next<S, E>>(&self, extracted: X, next: N) -> Result<Change<S>, E> {
        match timeout(self.duration, next.run()).await {
            Ok(outcome) => outcome,
            Err(_) => (self.on_timeout)(extracted).await,
        }
    }
}
