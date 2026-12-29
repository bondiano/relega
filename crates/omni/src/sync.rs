//! Zero-dependency async per-key FIFO mutex ensuring turns for the same [`crate::OmniKey`]
//! execute strictly sequentially across Telegram, Discord, and Web without extra crate dependencies.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

#[derive(Debug, Default)]
struct Slot {
    locked: bool,
    next_id: u64,
    waiters: VecDeque<(u64, Waker)>,
}

type SlotMap = Arc<Mutex<BTreeMap<String, Arc<Mutex<Slot>>>>>;

/// Async key-partitioned FIFO lock table.
#[derive(Debug, Default)]
pub(crate) struct KeyMutex {
    slots: SlotMap,
}

impl KeyMutex {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn lock(&self, key: impl Into<String>) -> KeyLockFuture {
        let key = key.into();
        let slot = {
            let mut map = self.slots.lock().expect("omni key mutex table poisoned");
            Arc::clone(map.entry(key.clone()).or_default())
        };
        KeyLockFuture {
            slots: Arc::clone(&self.slots),
            key,
            slot,
            waiter_id: None,
            acquired: false,
        }
    }
}

/// Future returned by [`KeyMutex::lock`].
pub(crate) struct KeyLockFuture {
    slots: SlotMap,
    key: String,
    slot: Arc<Mutex<Slot>>,
    waiter_id: Option<u64>,
    acquired: bool,
}

impl Future for KeyLockFuture {
    type Output = KeyMutexGuard;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.slot.lock().expect("omni key slot poisoned");
        let is_my_turn = !guard.locked
            && match (self.waiter_id, guard.waiters.front()) {
                (Some(my_id), Some((front_id, _))) => my_id == *front_id,
                (None | Some(_), None) => true,
                (None, Some(_)) => false,
            };

        if is_my_turn {
            if let Some(my_id) = self.waiter_id
                && guard.waiters.front().is_some_and(|(id, _)| *id == my_id)
            {
                let _ = guard.waiters.pop_front();
            }
            guard.locked = true;
            drop(guard);
            self.waiter_id = None;
            self.acquired = true;
            return Poll::Ready(KeyMutexGuard {
                slots: Arc::clone(&self.slots),
                key: self.key.clone(),
                slot: Arc::clone(&self.slot),
            });
        }

        if let Some(my_id) = self.waiter_id {
            if let Some((_, waker)) = guard.waiters.iter_mut().find(|(id, _)| *id == my_id) {
                waker.clone_from(cx.waker());
            } else {
                guard.waiters.push_back((my_id, cx.waker().clone()));
            }
        } else {
            guard.next_id = guard.next_id.wrapping_add(1);
            let id = guard.next_id;
            guard.waiters.push_back((id, cx.waker().clone()));
            drop(guard);
            self.waiter_id = Some(id);
        }

        Poll::Pending
    }
}

impl Drop for KeyLockFuture {
    fn drop(&mut self) {
        if self.acquired {
            return;
        }
        let Some(my_id) = self.waiter_id.take() else {
            return;
        };
        let next_waker = {
            let mut guard = self.slot.lock().expect("omni key slot poisoned");
            guard.waiters.retain(|(id, _)| *id != my_id);
            if guard.locked {
                None
            } else {
                guard.waiters.front().map(|(_, w)| w.clone())
            }
        };
        if let Some(waker) = next_waker {
            waker.wake();
        }
        try_gc_slot(&self.slots, &self.key, &self.slot);
    }
}

/// RAII guard holding exclusive access to one [`crate::OmniKey`] lane.
pub(crate) struct KeyMutexGuard {
    slots: SlotMap,
    key: String,
    slot: Arc<Mutex<Slot>>,
}

impl Drop for KeyMutexGuard {
    fn drop(&mut self) {
        let next_waker = {
            let mut guard = self.slot.lock().expect("omni key slot poisoned");
            guard.locked = false;
            guard.waiters.front().map(|(_, w)| w.clone())
        };
        if let Some(waker) = next_waker {
            waker.wake();
        }
        try_gc_slot(&self.slots, &self.key, &self.slot);
    }
}

fn try_gc_slot(slots: &SlotMap, key: &str, slot: &Arc<Mutex<Slot>>) {
    let mut map = slots.lock().expect("omni key mutex table poisoned");
    if let Some(entry) = map.get(key)
        && Arc::ptr_eq(entry, slot)
        && Arc::strong_count(entry) == 2
    {
        let idle = {
            let guard = entry.lock().expect("omni key slot poisoned");
            !guard.locked && guard.waiters.is_empty()
        };
        if idle {
            let _ = map.remove(key);
        }
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    const fn assert_send<T: Send>() {}
    assert_send_sync::<KeyMutex>();
    assert_send::<KeyLockFuture>();
    assert_send::<KeyMutexGuard>();
};
