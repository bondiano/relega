//! Reusable statically-dispatched router middleware layers.
//!
//! Includes panic-catching (`catch_panic`), per-sender rate limiting (`rate_limit`),
//! error observation/recovery (`on_error`), post-match filtering (`filter_layer`),
//! and structured logging (`logging`). All layers run only after a route matches.

use core::any::Any;
use core::fmt;
use core::future::Future;
use core::marker::PhantomData;
#[cfg(feature = "std")]
use core::pin::{Pin, pin};
#[cfg(feature = "std")]
use core::task::{Context as TaskContext, Poll};

#[cfg(feature = "std")]
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(feature = "std")]
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(feature = "std")]
use std::time::Instant;

use alloc::string::String;

use crate::bot::Change;
#[cfg(feature = "std")]
use crate::rate_limit::{RateLimitConfig, RateLimitDecision, RateLimiter};
use crate::router::{FromContext, Middleware, Next, Routable};

/// Redacted information about a panic caught inside a middleware layer or actor turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanicInfo {
    /// Human-readable panic payload message when it was `&str` or `String`.
    pub message: String,
    /// Optional `file:line:col` source location when captured.
    pub location: Option<String>,
}

const MAX_PANIC_MESSAGE_BYTES: usize = 512;

impl PanicInfo {
    /// Build a [`PanicInfo`] from an opaque unwind payload.
    #[must_use]
    pub fn from_payload(payload: &(dyn Any + Send)) -> Self {
        let mut message = if let Some(text) = payload.downcast_ref::<&str>() {
            String::from(*text)
        } else if let Some(text) = payload.downcast_ref::<String>() {
            text.clone()
        } else {
            String::from("handler panicked with non-string payload")
        };
        if message.len() > MAX_PANIC_MESSAGE_BYTES {
            let mut end = MAX_PANIC_MESSAGE_BYTES;
            while end > 0 && !message.is_char_boundary(end) {
                end -= 1;
            }
            message.truncate(end);
            message.push_str("...");
        }
        Self {
            message,
            location: None,
        }
    }

    /// Attach a `file:line` location string when known.
    #[must_use]
    pub fn with_location(mut self, location: Option<String>) -> Self {
        self.location = location;
        self
    }
}

impl fmt::Display for PanicInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(loc) = &self.location {
            write!(f, "{} (at {loc})", self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

/// Future wrapper catching unwind panics during polling without external dependencies.
#[cfg(feature = "std")]
pub struct CatchUnwind<F> {
    inner: F,
}

#[cfg(feature = "std")]
impl<F> CatchUnwind<F> {
    /// Wrap a future so unwind panics during [`Future::poll`] resolve as `Err(PanicInfo)`.
    pub const fn new(inner: F) -> Self {
        Self { inner }
    }
}

#[cfg(feature = "std")]
impl<F: Future + Unpin> Future for CatchUnwind<F> {
    type Output = Result<F::Output, PanicInfo>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let inner = &mut self.inner;
        match catch_unwind(AssertUnwindSafe(|| Pin::new(inner).poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Err(payload) => Poll::Ready(Err(PanicInfo::from_payload(payload.as_ref()))),
        }
    }
}

/// Middleware layer catching panics from inner layers/handlers and converting them into `Err(E)`.
///
/// Inner `Drop` guards (such as typing indicators and rate-limit slots) run during unwind
/// before this layer converts the panic into `Err(E)` for outer audit/error layers.
#[cfg(feature = "std")]
#[derive(Clone)]
pub struct CatchPanicLayer<F> {
    on_panic: F,
}

#[cfg(feature = "std")]
impl<F> fmt::Debug for CatchPanicLayer<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatchPanicLayer").finish_non_exhaustive()
    }
}

/// Create a [`CatchPanicLayer`] converting inner panics into application errors `E`.
#[cfg(feature = "std")]
pub const fn catch_panic<E, F>(on_panic: F) -> CatchPanicLayer<F>
where
    F: Fn(PanicInfo) -> E + Send + Sync + Clone,
{
    CatchPanicLayer { on_panic }
}

#[cfg(feature = "std")]
impl<S, E, D, U, Out, F> Middleware<S, E, D, U, Out> for CatchPanicLayer<F>
where
    U: Routable,
    F: Fn(PanicInfo) -> E + Send + Sync,
{
    type Extracted = ();

    async fn call<N: Next<S, E, Out>>(&self, (): (), next: N) -> Result<Change<S, Out>, E> {
        let fut = match catch_unwind(AssertUnwindSafe(|| next.run())) {
            Ok(fut) => fut,
            Err(payload) => return Err((self.on_panic)(PanicInfo::from_payload(payload.as_ref()))),
        };
        match CatchUnwind::new(pin!(fut)).await {
            Ok(result) => result,
            Err(info) => Err((self.on_panic)(info)),
        }
    }
}

/// Post-match logging middleware emitting structured `tracing` events.
///
/// Emits `tracing::debug!` events on host builds with the `telegram` feature enabled;
/// on minimal `no_std`/portable builds without `tracing` it passes through directly.
#[derive(Clone, Copy, Debug)]
pub struct LoggingLayer {
    name: &'static str,
}

/// Create a [`LoggingLayer`] emitting `enter` and `leave` events for matched routes.
pub const fn logging(name: &'static str) -> LoggingLayer {
    LoggingLayer { name }
}

impl<S, E, D, U: Routable, Out> Middleware<S, E, D, U, Out> for LoggingLayer {
    type Extracted = ();

    async fn call<N: Next<S, E, Out>>(&self, (): (), next: N) -> Result<Change<S, Out>, E> {
        #[cfg(all(feature = "telegram", not(target_os = "none")))]
        tracing::debug!(layer = self.name, "route middleware enter");
        #[cfg(not(all(feature = "telegram", not(target_os = "none"))))]
        let _ = self.name;
        let outcome = next.run().await;
        #[cfg(all(feature = "telegram", not(target_os = "none")))]
        tracing::debug!(
            layer = self.name,
            ok = outcome.is_ok(),
            "route middleware leave"
        );
        outcome
    }
}

/// Middleware layer that runs an extracted predicate and short-circuits with `Change::Pass`
/// when rejected.
#[derive(Clone)]
pub struct FilterLayer<X, F> {
    check: F,
    _marker: PhantomData<fn(X)>,
}

/// Create a post-match filtering layer returning `Change::Pass` when `check` returns `false`.
pub const fn filter_layer<X, F>(check: F) -> FilterLayer<X, F>
where
    F: Fn(&X) -> bool + Send + Sync + Clone,
{
    FilterLayer {
        check,
        _marker: PhantomData,
    }
}

impl<S, E, D, U, Out, X, F> Middleware<S, E, D, U, Out> for FilterLayer<X, F>
where
    U: Routable,
    X: FromContext<S, D, U>,
    F: Fn(&X) -> bool + Send + Sync,
{
    type Extracted = X;

    async fn call<N: Next<S, E, Out>>(&self, extracted: X, next: N) -> Result<Change<S, Out>, E> {
        if (self.check)(&extracted) {
            next.run().await
        } else {
            Ok(Change::Pass)
        }
    }
}

/// Error-handling middleware inspecting or recovering `Err(E)` from inner routes.
#[derive(Clone)]
pub struct ErrorHandlerLayer<X, F> {
    handler: F,
    _marker: PhantomData<fn(X)>,
}

/// Create an error-handling layer invoked whenever an inner route returns `Err(E)`.
pub const fn on_error<S, E, Out, X, F, Fut>(handler: F) -> ErrorHandlerLayer<X, F>
where
    F: Fn(E, X) -> Fut + Send + Sync + Clone,
    Fut: Future<Output = Result<Change<S, Out>, E>> + Send,
{
    ErrorHandlerLayer {
        handler,
        _marker: PhantomData,
    }
}

impl<S, E, D, U, Out, X, F, Fut> Middleware<S, E, D, U, Out> for ErrorHandlerLayer<X, F>
where
    U: Routable,
    S: Send,
    E: Send,
    Out: Send,
    X: FromContext<S, D, U>,
    F: Fn(E, X) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Change<S, Out>, E>> + Send,
{
    type Extracted = X;

    async fn call<N: Next<S, E, Out>>(&self, extracted: X, next: N) -> Result<Change<S, Out>, E> {
        match next.run().await {
            Ok(change) => Ok(change),
            Err(err) => (self.handler)(err, extracted).await,
        }
    }
}

/// Clock source supplying millisecond timestamps for [`RateLimitLayer`] (`std`).
#[cfg(feature = "std")]
pub trait MillisClock: Send + Sync {
    /// Current monotonic millisecond timestamp.
    fn now_ms(&self) -> u64;
}

/// Default monotonic [`MillisClock`] backed by [`Instant`].
#[cfg(feature = "std")]
#[derive(Clone, Debug)]
pub struct MonotonicClock {
    origin: Instant,
}

#[cfg(feature = "std")]
impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "std")]
impl MonotonicClock {
    /// Start a monotonic clock anchored at the current instant.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

#[cfg(feature = "std")]
impl MillisClock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Deterministic manual clock for offline rate-limit and role-cache tests (`std`).
#[cfg(feature = "std")]
#[derive(Clone, Default, Debug)]
pub struct ManualMillisClock {
    now: Arc<Mutex<u64>>,
}

#[cfg(feature = "std")]
impl ManualMillisClock {
    /// Create a manual clock initialized to `start_ms`.
    #[must_use]
    pub fn new(start_ms: u64) -> Self {
        Self {
            now: Arc::new(Mutex::new(start_ms)),
        }
    }

    /// Set the current millisecond timestamp.
    pub fn set(&self, ms: u64) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = ms;
    }

    /// Advance the clock by `delta_ms` milliseconds.
    pub fn advance(&self, delta_ms: u64) {
        let mut guard = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = guard.saturating_add(delta_ms);
    }
}

#[cfg(feature = "std")]
impl MillisClock for ManualMillisClock {
    fn now_ms(&self) -> u64 {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(feature = "std")]
struct SlotReleaseGuard<K: Ord + Clone> {
    limiter: Arc<Mutex<RateLimiter<K>>>,
    key: K,
}

#[cfg(feature = "std")]
impl<K: Ord + Clone> Drop for SlotReleaseGuard<K> {
    fn drop(&mut self) {
        let mut limiter = self.limiter.lock().unwrap_or_else(PoisonError::into_inner);
        limiter.release_in_flight(&self.key);
    }
}

/// Shared handle to a per-sender [`RateLimiter`] usable with [`RateLimitLayer`].
#[cfg(feature = "std")]
#[derive(Clone, Debug)]
pub struct SharedRateLimiter<K = i64> {
    inner: Arc<Mutex<RateLimiter<K>>>,
}

#[cfg(feature = "std")]
impl<K: Ord + Clone> SharedRateLimiter<K> {
    /// Construct a shared rate limiter with `config`.
    #[must_use]
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(RateLimiter::new(config))),
        }
    }

    /// Current active in-flight slot count for `key`.
    #[must_use]
    pub fn in_flight(&self, key: &K) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .in_flight(key)
    }

    /// Number of currently tracked sender buckets.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether zero sender buckets are currently tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    /// Prune completely idle buckets whose recorded timestamps are older than the window.
    pub fn prune(&self, now_ms: u64) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .prune(now_ms);
    }
}

/// Per-sender rate limiting and in-flight slot middleware releasing slots via RAII `Drop`.
#[cfg(feature = "std")]
pub struct RateLimitLayer<K, X, C, F> {
    limiter: SharedRateLimiter<K>,
    clock: C,
    key_of: fn(&X) -> Option<K>,
    on_limited: F,
    _marker: PhantomData<fn(X)>,
}

#[cfg(feature = "std")]
impl<K, X, C: Clone, F: Clone> Clone for RateLimitLayer<K, X, C, F> {
    fn clone(&self) -> Self {
        Self {
            limiter: SharedRateLimiter {
                inner: Arc::clone(&self.limiter.inner),
            },
            clock: self.clock.clone(),
            key_of: self.key_of,
            on_limited: self.on_limited.clone(),
            _marker: PhantomData,
        }
    }
}

/// Build a [`RateLimitLayer`] keyed by a value projected from `X: FromContext`.
///
/// The in-flight slot guard is held across `next.run().await` and released automatically
/// on success, error, cancellation, timeout, or panic.
#[cfg(feature = "std")]
pub fn rate_limit<K, S, E, Out, X, C, F, Fut>(
    limiter: SharedRateLimiter<K>,
    clock: C,
    key_of: fn(&X) -> Option<K>,
    on_limited: F,
) -> RateLimitLayer<K, X, C, F>
where
    K: Ord + Clone + Send + Sync + 'static,
    C: MillisClock,
    F: Fn(RateLimitDecision, X) -> Fut + Send + Sync + Clone,
    Fut: Future<Output = Result<Change<S, Out>, E>> + Send,
{
    RateLimitLayer {
        limiter,
        clock,
        key_of,
        on_limited,
        _marker: PhantomData,
    }
}

#[cfg(feature = "std")]
impl<K, S, E, D, U, Out, X, C, F, Fut> Middleware<S, E, D, U, Out> for RateLimitLayer<K, X, C, F>
where
    U: Routable,
    K: Ord + Clone + Send + Sync + 'static,
    X: FromContext<S, D, U>,
    C: MillisClock,
    F: Fn(RateLimitDecision, X) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Change<S, Out>, E>> + Send,
{
    type Extracted = X;

    async fn call<N: Next<S, E, Out>>(&self, extracted: X, next: N) -> Result<Change<S, Out>, E> {
        let Some(key) = (self.key_of)(&extracted) else {
            return next.run().await;
        };
        let now_ms = self.clock.now_ms();
        let (decision, track_in_flight) = {
            let mut limiter = self
                .limiter
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let decision = limiter.try_acquire(key.clone(), now_ms);
            (decision, limiter.config().max_in_flight.is_some())
        };
        match decision {
            RateLimitDecision::Allowed => {
                let _slot = track_in_flight.then(|| SlotReleaseGuard {
                    limiter: Arc::clone(&self.limiter.inner),
                    key,
                });
                next.run().await
            }
            denied => (self.on_limited)(denied, extracted).await,
        }
    }
}
