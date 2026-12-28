//! Strict global in-flight budget backed by 32 cache-line-padded shard caches
//! with cross-shard token stealing.
//!
//! Guarantees that total live permits never exceed `max_in_flight` while keeping
//! the steady-state fast path to a single shard-local atomic operation with zero
//! global semaphore contention.

use std::array::from_fn;
#[cfg(feature = "telegram")]
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use tokio::sync::{Notify, watch};

pub(crate) const BUDGET_SHARDS: usize = 32;
const MAX_STEAL_CHUNK: usize = 16;

#[cfg(feature = "telegram")]
struct WaiterGuard<'a>(&'a AtomicUsize);

#[cfg(feature = "telegram")]
impl Drop for WaiterGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[repr(align(64))]
struct ShardTokens {
    available: AtomicUsize,
}

impl ShardTokens {
    const fn new(initial: usize) -> Self {
        Self {
            available: AtomicUsize::new(initial),
        }
    }
}

/// Strictly bounded global in-flight token pool with sharded fast-path counters,
/// cross-shard stealing, and change notification for polling/intake waiters.
pub(crate) struct InFlightBudget {
    limit: usize,
    shards: [ShardTokens; BUDGET_SHARDS],
    steal_epoch: AtomicU64,
    async_waiters: AtomicUsize,
    notify: Notify,
    changed: watch::Sender<()>,
    changed_waiters: AtomicUsize,
}

impl InFlightBudget {
    pub(crate) fn new(limit: usize) -> Arc<Self> {
        let base = limit / BUDGET_SHARDS;
        let rem = limit % BUDGET_SHARDS;
        let shards = from_fn(|idx| ShardTokens::new(base + usize::from(idx < rem)));
        let (changed, _) = watch::channel(());
        Arc::new(Self {
            limit,
            shards,
            steal_epoch: AtomicU64::new(0),
            async_waiters: AtomicUsize::new(0),
            notify: Notify::new(),
            changed,
            changed_waiters: AtomicUsize::new(0),
        })
    }

    /// Total free tokens summed across all 32 shards.
    #[inline]
    pub(crate) fn available(&self) -> usize {
        let mut total = 0_usize;
        for shard in &self.shards {
            total = total.saturating_add(shard.available.load(Ordering::Acquire));
        }
        total.min(self.limit)
    }

    /// Currently active in-flight permits (`limit - available`).
    #[inline]
    pub(crate) fn in_flight(&self) -> usize {
        self.limit.saturating_sub(self.available())
    }

    /// Subscribe to capacity/state changes (used by Telegram polling intake).
    #[cfg(feature = "telegram")]
    pub(crate) fn subscribe_changes(&self) -> watch::Receiver<()> {
        self.changed_waiters.fetch_add(1, Ordering::AcqRel);
        self.changed.subscribe()
    }

    /// Wake any subscribed capacity/change waiters.
    #[inline]
    pub(crate) fn notify_changed(&self) {
        if self.changed_waiters.load(Ordering::Acquire) > 0 || self.changed.receiver_count() > 0 {
            self.changed.send_replace(());
        }
    }

    /// Non-blocking strict permit acquisition favoring `shard_idx`.
    ///
    /// Fast path performs a single atomic decrement on `shards[shard_idx]`.
    /// When empty, steals a chunk from another non-empty shard while conserving
    /// the exact global token invariant (`sum(available) + live == limit`).
    #[inline]
    pub(crate) fn try_acquire(self: &Arc<Self>, shard_idx: usize) -> Option<BudgetPermit> {
        let home = shard_idx & (BUDGET_SHARDS - 1);
        if self.try_take_one(home) {
            return Some(BudgetPermit::new(Arc::clone(self), home));
        }
        if self.try_steal(home) {
            return Some(BudgetPermit::new(Arc::clone(self), home));
        }
        None
    }

    /// Async permit acquisition used when an actor flushes multi-message albums.
    #[cfg(feature = "telegram")]
    pub(crate) async fn acquire(self: &Arc<Self>, shard_idx: usize) -> BudgetPermit {
        if let Some(permit) = self.try_acquire(shard_idx) {
            return permit;
        }
        self.async_waiters.fetch_add(1, Ordering::AcqRel);
        let _guard = WaiterGuard(&self.async_waiters);
        loop {
            let mut notified = pin!(self.notify.notified());
            notified.as_mut().enable();
            if let Some(permit) = self.try_acquire(shard_idx) {
                return permit;
            }
            notified.await;
        }
    }

    #[inline]
    fn try_take_one(&self, idx: usize) -> bool {
        let counter = &self.shards[idx].available;
        let mut cur = counter.load(Ordering::Relaxed);
        while cur > 0 {
            match counter.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
        false
    }

    #[cold]
    fn try_steal(&self, home: usize) -> bool {
        for _attempt in 0..2 {
            let epoch_before = self.steal_epoch.load(Ordering::Acquire);
            for offset in 1..BUDGET_SHARDS {
                let victim = (home + offset) & (BUDGET_SHARDS - 1);
                let counter = &self.shards[victim].available;
                let mut cur = counter.load(Ordering::Relaxed);
                while cur > 0 {
                    let take = if cur >= 4 {
                        (cur / 2).min(MAX_STEAL_CHUNK)
                    } else {
                        1
                    };
                    match counter.compare_exchange_weak(
                        cur,
                        cur - take,
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => {
                            if take > 1 {
                                self.shards[home]
                                    .available
                                    .fetch_add(take - 1, Ordering::Release);
                                self.steal_epoch.fetch_add(1, Ordering::Release);
                            }
                            return true;
                        }
                        Err(actual) => cur = actual,
                    }
                }
            }
            // Retry once if a concurrent steal moved tokens into an already-scanned shard.
            if self.try_take_one(home) {
                return true;
            }
            if self.steal_epoch.load(Ordering::Acquire) == epoch_before {
                break;
            }
        }
        false
    }

    #[inline]
    fn release(&self, home: usize) {
        self.shards[home].available.fetch_add(1, Ordering::Release);
        if self.async_waiters.load(Ordering::Acquire) > 0 {
            self.notify.notify_one();
        }
        if self.changed_waiters.load(Ordering::Relaxed) > 0 && self.changed.receiver_count() > 0 {
            self.changed.send_replace(());
        }
    }
}

/// Owned in-flight slot permit returning its token to `home_shard` on drop.
pub(crate) struct BudgetPermit {
    budget: Arc<InFlightBudget>,
    home_shard: u8,
}

impl BudgetPermit {
    #[inline]
    const fn new(budget: Arc<InFlightBudget>, home_shard: usize) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "home_shard is strictly masked into 0..BUDGET_SHARDS (32)"
        )]
        Self {
            budget,
            home_shard: home_shard as u8,
        }
    }
}

impl Drop for BudgetPermit {
    #[inline]
    fn drop(&mut self) {
        self.budget.release(usize::from(self.home_shard));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::InFlightBudget;

    #[test]
    fn strict_limit_one_works_from_any_shard() {
        let budget = InFlightBudget::new(1);
        assert_eq!(budget.available(), 1);
        assert_eq!(budget.in_flight(), 0);

        let p1 = budget.try_acquire(17).expect("steal single token");
        assert_eq!(budget.available(), 0);
        assert_eq!(budget.in_flight(), 1);
        assert!(budget.try_acquire(0).is_none());
        assert!(budget.try_acquire(17).is_none());

        drop(p1);
        assert_eq!(budget.available(), 1);
        let p2 = budget.try_acquire(31).expect("reacquire token");
        assert_eq!(budget.in_flight(), 1);
        drop(p2);
        assert_eq!(budget.available(), 1);
    }

    #[test]
    fn concurrent_acquire_never_exceeds_limit() {
        const LIMIT: usize = 37;
        let budget = InFlightBudget::new(LIMIT);
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));

        let handles: Vec<_> = (0_usize..8)
            .map(|tid| {
                let budget = Arc::clone(&budget);
                let active = Arc::clone(&active);
                let max_seen = Arc::clone(&max_seen);
                thread::spawn(move || {
                    for iter in 0..2_000 {
                        if let Some(permit) = budget.try_acquire(tid.wrapping_mul(7) + iter) {
                            let cur = active.fetch_add(1, Ordering::AcqRel) + 1;
                            max_seen.fetch_max(cur, Ordering::AcqRel);
                            assert!(cur <= LIMIT, "exceeded strict budget: {cur} > {LIMIT}");
                            active.fetch_sub(1, Ordering::AcqRel);
                            drop(permit);
                        }
                    }
                })
            })
            .collect();

        for h in handles {
            h.join().expect("worker joined");
        }
        assert_eq!(budget.available(), LIMIT);
        assert_eq!(budget.in_flight(), 0);
        assert!(max_seen.load(Ordering::Acquire) <= LIMIT);
    }
}
