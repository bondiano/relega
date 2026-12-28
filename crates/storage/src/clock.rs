//! Deterministic and wall-clock time sources for TTL, leases, and replay windows.

use std::any::Any;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Monotonic millisecond clock used for TTL expiry and lease deadlines.
pub trait Clock: Send + Sync {
    /// Current timestamp in milliseconds since an epoch.
    fn now_ms(&self) -> u64;
}

/// Wall-clock [`Clock`] backed by [`SystemTime`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    }
}

/// Controlled virtual [`Clock`] for deterministic TTL and lease expiration tests.
///
/// Leaves zero background tasks or timers on drop.
#[derive(Clone, Debug)]
pub struct ManualClock {
    now_ms: Arc<AtomicU64>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new(1_000)
    }
}

impl ManualClock {
    /// Create a manual clock starting at `start_ms`.
    pub fn new(start_ms: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicU64::new(start_ms)),
        }
    }

    /// Advance the clock by `delta`.
    pub fn advance(&self, delta: Duration) -> u64 {
        let add = u64::try_from(delta.as_millis()).unwrap_or(u64::MAX);
        let mut cur = self.now_ms.load(Ordering::SeqCst);
        loop {
            let next = cur.saturating_add(add);
            match self
                .now_ms
                .compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return next,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Set the clock explicitly to `timestamp_ms`.
    pub fn set(&self, timestamp_ms: u64) {
        self.now_ms.store(timestamp_ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

/// Cheaply cloneable, type-erased [`Clock`] handle hiding the concrete clock type
/// (`SystemClock`, `ManualClock`, custom clocks) behind an internal [`Arc`].
#[derive(Clone)]
pub struct DynClock {
    inner: Arc<dyn Clock>,
}

impl DynClock {
    /// Erase any [`Clock`] behind a [`DynClock`].
    ///
    /// Passing an already-erased [`DynClock`] reuses its existing [`Arc`] without
    /// adding another layer of indirection.
    #[must_use]
    pub fn new<C: Clock + 'static>(clock: C) -> Self {
        let any: &dyn Any = &clock;
        if let Some(existing) = any.downcast_ref::<Self>() {
            return existing.clone();
        }
        Self {
            inner: Arc::new(clock),
        }
    }
}

impl fmt::Debug for DynClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynClock")
            .field("now_ms", &self.now_ms())
            .finish()
    }
}

impl Clock for DynClock {
    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<DynClock>();
};
