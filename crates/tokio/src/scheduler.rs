//! Zero-`unsafe` scheduled worker-pool building blocks: sharded work-stealing ready
//! queues ([`WorkerScheduler`]) and an `O(1)` wake-driven future multiplexor
//! ([`PendingTurnSet`]).

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Wake, Waker};

use parking_lot::Mutex;
use tokio::sync::Notify;

// ---------------------------------------------------------------------------
// 1. Sharded work-stealing scheduler queue (`WorkerScheduler`)
// ---------------------------------------------------------------------------

#[repr(align(64))]
struct WorkerQueue<T> {
    items: Mutex<VecDeque<T>>,
    busy: AtomicBool,
    notify: Arc<Notify>,
}

impl<T> WorkerQueue<T> {
    fn new() -> Self {
        Self {
            items: Mutex::new(VecDeque::new()),
            busy: AtomicBool::new(false),
            notify: Arc::new(Notify::new()),
        }
    }
}

/// Fixed-width sharded ready queue with shard-affinity submission and cross-worker stealing.
pub(crate) struct WorkerScheduler<T> {
    queues: Box<[WorkerQueue<T>]>,
    closed: AtomicBool,
    alive_workers: AtomicUsize,
    idle_workers: AtomicUsize,
}

impl<T> WorkerScheduler<T> {
    pub(crate) fn new(worker_count: usize) -> Self {
        let count = worker_count.max(1);
        let queues = (0..count)
            .map(|_| WorkerQueue::new())
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            queues,
            closed: AtomicBool::new(false),
            alive_workers: AtomicUsize::new(0),
            idle_workers: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub(crate) fn alive_workers(&self) -> usize {
        self.alive_workers.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn worker_started(&self) {
        self.alive_workers.fetch_add(1, Ordering::AcqRel);
    }

    #[inline]
    pub(crate) fn worker_stopped(&self) {
        self.alive_workers.fetch_sub(1, Ordering::AcqRel);
    }

    #[inline]
    pub(crate) fn enter_idle(&self, worker_idx: usize) {
        self.queues[worker_idx].busy.store(false, Ordering::SeqCst);
        self.idle_workers.fetch_add(1, Ordering::SeqCst);
    }

    #[inline]
    pub(crate) fn leave_idle(&self, worker_idx: usize) {
        self.idle_workers.fetch_sub(1, Ordering::SeqCst);
        self.queues[worker_idx].busy.store(true, Ordering::SeqCst);
    }

    #[inline]
    pub(crate) fn mark_busy(&self, worker_idx: usize) {
        self.queues[worker_idx].busy.store(true, Ordering::SeqCst);
    }

    /// Push a ready actor slot onto its affinity worker queue, waking that worker if idle
    /// or waking an idle sibling worker for immediate work-stealing when the affinity worker
    /// is currently busy.
    #[inline]
    pub(crate) fn push(&self, item: T, shard_idx: usize) {
        let n = self.queues.len();
        let idx = shard_idx % n;
        let queue = &self.queues[idx];
        {
            queue.items.lock().push_back(item);
        }
        if !queue.busy.load(Ordering::SeqCst) {
            queue.notify.notify_one();
            return;
        }
        if n > 1 && self.idle_workers.load(Ordering::SeqCst) > 0 {
            for offset in 1..n {
                let peer = (idx + offset) % n;
                if !self.queues[peer].busy.load(Ordering::Acquire) {
                    self.queues[peer].notify.notify_one();
                    return;
                }
            }
        }
        queue.notify.notify_one();
    }

    /// Pop a ready slot for `worker_idx`, checking its local queue first and stealing from peers.
    #[inline]
    pub(crate) fn try_pop(&self, worker_idx: usize) -> Option<T> {
        let n = self.queues.len();
        if let Some(item) = self.queues[worker_idx].items.lock().pop_front() {
            return Some(item);
        }
        // Steal from sibling workers when local queue is empty.
        for offset in 1..n {
            let peer = (worker_idx + offset) % n;
            if let Some(mut guard) = self.queues[peer].items.try_lock()
                && let Some(item) = guard.pop_back()
            {
                return Some(item);
            }
        }
        None
    }

    /// Shared `Arc<Notify>` for `worker_idx`, also passed into that worker's [`PendingTurnSet`]
    /// so both new ready actors and woken parked futures wake the worker through one `Notify`.
    #[inline]
    pub(crate) fn worker_notify_arc(&self, worker_idx: usize) -> Arc<Notify> {
        Arc::clone(&self.queues[worker_idx].notify)
    }

    #[inline]
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Signal all worker loops to terminate once idle and wake every parked worker.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        for q in &self.queues {
            q.notify.notify_waiters();
            q.notify.notify_one();
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Zero-`unsafe` O(1) wake-driven future multiplexor (`PendingTurnSet`)
// ---------------------------------------------------------------------------

struct ReadyQueue {
    indices: Mutex<VecDeque<usize>>,
    worker_wake: Arc<Notify>,
}

struct SlotWaker {
    slot_idx: usize,
    queued: AtomicBool,
    ready: Arc<ReadyQueue>,
}

impl Wake for SlotWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            let was_empty = {
                let mut q = self.ready.indices.lock();
                let empty = q.is_empty();
                q.push_back(self.slot_idx);
                empty
            };
            if was_empty {
                self.ready.worker_wake.notify_one();
            }
        }
    }
}

struct PendingSlot {
    future: Pin<Box<dyn Future<Output = ()> + Send>>,
    waker_state: Arc<SlotWaker>,
    waker: Waker,
}

/// Zero-`unsafe`, `O(1)`-per-wakeup multiplexor for `Poll::Pending` actor slice futures.
///
/// Each worker task owns one `PendingTurnSet` locally. When an actor slice completes
/// synchronously on its first poll, it never enters `PendingTurnSet`. When an actor awaits
/// async I/O or a timer, its future is parked here so the worker immediately continues
/// processing other ready actors.
pub(crate) struct PendingTurnSet {
    slots: Vec<Option<PendingSlot>>,
    free: Vec<usize>,
    live: usize,
    ready: Arc<ReadyQueue>,
}

impl PendingTurnSet {
    pub(crate) fn new(worker_wake: Arc<Notify>) -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
            ready: Arc::new(ReadyQueue {
                indices: Mutex::new(VecDeque::new()),
                worker_wake,
            }),
        }
    }

    #[inline]
    pub(crate) const fn is_empty(&self) -> bool {
        self.live == 0
    }

    #[inline]
    pub(crate) fn has_ready(&self) -> bool {
        !self.ready.indices.lock().is_empty()
    }

    /// Poll `future` once immediately; park it inside this set only if it returns `Poll::Pending`.
    ///
    /// Returns `true` if `future` completed synchronously on the first poll.
    pub(crate) fn drive_or_park(
        &mut self,
        mut future: Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> bool {
        let slot_idx = self.free.pop().unwrap_or_else(|| {
            let idx = self.slots.len();
            self.slots.push(None);
            idx
        });
        let waker_state = Arc::new(SlotWaker {
            slot_idx,
            queued: AtomicBool::new(false),
            ready: Arc::clone(&self.ready),
        });
        let waker = Waker::from(Arc::clone(&waker_state));
        let mut cx = Context::from_waker(&waker);

        if future.as_mut().poll(&mut cx).is_ready() {
            waker_state.queued.store(true, Ordering::Release);
            self.free.push(slot_idx);
            return true;
        }

        self.slots[slot_idx] = Some(PendingSlot {
            future,
            waker_state,
            waker,
        });
        self.live += 1;
        false
    }

    /// Poll up to `max_polls` woken pending futures in `O(1)` per wakeup.
    ///
    /// Returns the number of futures polled.
    pub(crate) fn poll_ready(&mut self, max_polls: usize) -> usize {
        let mut polled = 0_usize;
        while polled < max_polls {
            let next_idx = self.ready.indices.lock().pop_front();
            let Some(slot_idx) = next_idx else {
                break;
            };
            let Some(entry) = self.slots.get_mut(slot_idx).and_then(Option::as_mut) else {
                continue;
            };
            // Reset queued flag BEFORE polling so any concurrent wake during `poll()` re-enqueues.
            entry.waker_state.queued.store(false, Ordering::Release);
            let mut cx = Context::from_waker(&entry.waker);
            polled += 1;
            if entry.future.as_mut().poll(&mut cx).is_ready() {
                entry.waker_state.queued.store(true, Ordering::Release);
                self.slots[slot_idx] = None;
                self.free.push(slot_idx);
                self.live -= 1;
            }
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use tokio::sync::oneshot;

    use super::*;

    #[tokio::test]
    async fn pending_turn_set_completes_sync_inline_and_multiplexes_pending_futures() {
        let wake = Arc::new(Notify::new());
        let mut set = PendingTurnSet::new(Arc::clone(&wake));
        let done = Arc::new(AtomicUsize::new(0));

        let d1 = Arc::clone(&done);
        let sync_done = set.drive_or_park(Box::pin(async move {
            d1.fetch_add(1, Ordering::SeqCst);
        }));
        assert!(sync_done);
        assert!(set.is_empty());
        assert_eq!(done.load(Ordering::SeqCst), 1);

        let (tx_a, rx_a) = oneshot::channel::<u32>();
        let (tx_b, rx_b) = oneshot::channel::<u32>();
        let d_a = Arc::clone(&done);
        let d_b = Arc::clone(&done);
        assert!(!set.drive_or_park(Box::pin(async move {
            let v = rx_a.await.expect("a");
            d_a.fetch_add(v as usize, Ordering::SeqCst);
        })));
        assert!(!set.drive_or_park(Box::pin(async move {
            let v = rx_b.await.expect("b");
            d_b.fetch_add(v as usize, Ordering::SeqCst);
        })));
        assert!(!set.is_empty());

        tx_b.send(20).expect("send b");
        assert_eq!(set.poll_ready(8), 1);
        assert_eq!(done.load(Ordering::SeqCst), 21);

        tx_a.send(10).expect("send a");
        assert_eq!(set.poll_ready(8), 1);
        assert!(set.is_empty());
        assert_eq!(done.load(Ordering::SeqCst), 31);
    }

    #[test]
    fn worker_scheduler_steals_across_queues_and_closes_cleanly() {
        let sched = WorkerScheduler::new(4);
        sched.push(10_u32, 0);
        sched.push(20_u32, 0);
        assert_eq!(sched.try_pop(2), Some(20));
        assert_eq!(sched.try_pop(0), Some(10));
        assert_eq!(sched.try_pop(1), None);
        sched.close();
        assert!(sched.is_closed());
    }
}
