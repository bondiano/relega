//! Compact bounded priority mailbox with configurable overflow policies,
//! lock-free length/closed probes, batch drain, and an out-of-band control lane
//! backed by a single `parking_lot::Mutex`.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use parking_lot::Mutex;

const DEFAULT_CONTROL_CAPACITY: usize = 64;

/// Scheduling priority of an incoming actor turn within its key's mailbox.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Standard FIFO queue lane (default).
    #[default]
    Normal,
    /// Expedited lane drained strictly ahead of [`Self::Normal`] turns.
    High,
}

/// Callback invoked to merge an incoming event into the tail queued event in place.
pub type CoalesceFn<M> = Arc<dyn Fn(&mut M, M) + Send + Sync>;

/// Strategy applied when a key's mailbox reaches `mailbox_capacity`.
#[derive(Default)]
pub enum OverflowPolicy<M> {
    /// Reject the incoming event immediately with `RejectReason::Full` (default).
    #[default]
    Reject,
    /// Drop the oldest queued turn (preferring the `Normal` lane) to make room.
    DropOldest,
    /// Merge the incoming event into the tail turn of the same priority lane in place.
    Coalesce(CoalesceFn<M>),
}

impl<M> Clone for OverflowPolicy<M> {
    fn clone(&self) -> Self {
        match self {
            Self::Reject => Self::Reject,
            Self::DropOldest => Self::DropOldest,
            Self::Coalesce(merge) => Self::Coalesce(Arc::clone(merge)),
        }
    }
}

impl<M> fmt::Debug for OverflowPolicy<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reject => f.write_str("OverflowPolicy::Reject"),
            Self::DropOldest => f.write_str("OverflowPolicy::DropOldest"),
            Self::Coalesce(_) => f.write_str("OverflowPolicy::Coalesce(..)"),
        }
    }
}

pub(crate) enum PushOutcome<T> {
    Enqueued,
    DroppedOldest(T),
    Coalesced,
    Full(T),
    Closed(T),
}

pub(crate) enum DrainOutcome<C> {
    Control(C),
    Turns,
    Closed,
    Empty,
}

struct MailboxState<T, C> {
    control: VecDeque<C>,
    high: VecDeque<T>,
    normal: VecDeque<T>,
    closed: bool,
}

impl<T, C> MailboxState<T, C> {
    #[inline]
    fn turn_len(&self) -> usize {
        self.high.len() + self.normal.len()
    }

    #[inline]
    fn is_all_empty(&self) -> bool {
        self.control.is_empty() && self.high.is_empty() && self.normal.is_empty()
    }

    #[inline]
    fn pop_next_turn(&mut self) -> Option<T> {
        self.high.pop_front().or_else(|| self.normal.pop_front())
    }
}

/// Shared single-lock mailbox carrying control commands, high-priority turns,
/// and normal turns for one actor slot.
///
/// Wakeups are driven by the shared worker pool scheduler rather than per-actor
/// `Notify` primitives, minimizing idle per-actor memory footprint.
pub(crate) struct Mailbox<T, C> {
    capacity: usize,
    turn_len: AtomicUsize,
    closed: AtomicBool,
    state: Mutex<MailboxState<T, C>>,
}

impl<T, C> Mailbox<T, C> {
    pub(crate) fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            turn_len: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            state: Mutex::new(MailboxState {
                control: VecDeque::new(),
                high: VecDeque::new(),
                normal: VecDeque::new(),
                closed: false,
            }),
        }
    }

    /// Lock-free count of pending turns across both priority lanes (excludes control commands).
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.turn_len.load(Ordering::Acquire)
    }

    /// Whether zero turns are pending across both priority lanes (lock-free).
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Configured turn capacity across both priority lanes.
    #[inline]
    pub(crate) const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Lock-free estimate of remaining turn slots before overflow policy triggers.
    #[inline]
    pub(crate) fn free_capacity(&self) -> usize {
        if self.closed.load(Ordering::Acquire) {
            return 0;
        }
        self.capacity.saturating_sub(self.len())
    }

    /// Whether the mailbox has been closed for new turn admissions (lock-free).
    #[inline]
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Push a turn into `priority` lane in a single lock acquisition, applying `policy` on overflow.
    pub(crate) fn try_push_turn<F>(
        &self,
        item: T,
        priority: Priority,
        policy: OverflowPolicyKind,
        try_coalesce: F,
    ) -> PushOutcome<T>
    where
        F: FnOnce(&mut T, T) -> Result<(), T>,
    {
        let mut st = self.state.lock();
        if st.closed {
            return PushOutcome::Closed(item);
        }
        let cur_len = st.turn_len();
        if cur_len < self.capacity {
            match priority {
                Priority::High => st.high.push_back(item),
                Priority::Normal => st.normal.push_back(item),
            }
            self.turn_len.store(cur_len + 1, Ordering::Release);
            return PushOutcome::Enqueued;
        }
        match policy {
            OverflowPolicyKind::Reject => PushOutcome::Full(item),
            OverflowPolicyKind::DropOldest => {
                let evicted = match priority {
                    Priority::High => st.normal.pop_front().or_else(|| st.high.pop_front()),
                    Priority::Normal => st.normal.pop_front(),
                };
                if let Some(evicted) = evicted {
                    match priority {
                        Priority::High => st.high.push_back(item),
                        Priority::Normal => st.normal.push_back(item),
                    }
                    PushOutcome::DroppedOldest(evicted)
                } else {
                    PushOutcome::Full(item)
                }
            }
            OverflowPolicyKind::Coalesce => {
                let tail = match priority {
                    Priority::High => st.high.back_mut(),
                    Priority::Normal => st.normal.back_mut(),
                };
                if let Some(existing) = tail {
                    match try_coalesce(existing, item) {
                        Ok(()) => return PushOutcome::Coalesced,
                        Err(returned) => return PushOutcome::Full(returned),
                    }
                }
                PushOutcome::Full(item)
            }
        }
    }

    /// Push an out-of-band control or admin command (never blocked by a full turn queue).
    pub(crate) fn try_push_control(&self, cmd: C) -> Result<(), C> {
        let mut st = self.state.lock();
        if st.closed || st.control.len() >= DEFAULT_CONTROL_CAPACITY {
            return Err(cmd);
        }
        st.control.push_back(cmd);
        Ok(())
    }

    /// Pop one control command if present, else drain up to `max_turns` turns in priority order
    /// under a single mutex acquisition.
    pub(crate) fn drain_batch(&self, out: &mut VecDeque<T>, max_turns: usize) -> DrainOutcome<C> {
        let mut st = self.state.lock();
        if let Some(ctrl) = st.control.pop_front() {
            return DrainOutcome::Control(ctrl);
        }
        let limit = max_turns.max(1);
        let mut drained = 0_usize;
        while drained < limit {
            let Some(turn) = st.pop_next_turn() else {
                break;
            };
            out.push_back(turn);
            drained += 1;
        }
        if drained > 0 {
            self.turn_len.store(st.turn_len(), Ordering::Release);
            return DrainOutcome::Turns;
        }
        if st.closed {
            return DrainOutcome::Closed;
        }
        DrainOutcome::Empty
    }

    /// Non-blocking control-only pop so batch loops can interleave out-of-band control ops
    /// between buffered turns without losing strict priority.
    #[inline]
    pub(crate) fn try_pop_control(&self) -> Option<C> {
        let mut st = self.state.lock();
        st.control.pop_front()
    }

    /// True if any control command or turn is currently buffered (or mailbox is closed).
    #[inline]
    pub(crate) fn has_pending_work(&self) -> bool {
        let st = self.state.lock();
        !st.is_all_empty() || st.closed
    }

    /// Close the mailbox for new admissions.
    pub(crate) fn close(&self) {
        let mut st = self.state.lock();
        st.closed = true;
        self.closed.store(true, Ordering::Release);
    }

    /// Close and drain all remaining queued turns (high lane first, then normal lane).
    pub(crate) fn close_and_drain_turns(&self) -> Vec<T> {
        let mut st = self.state.lock();
        st.closed = true;
        self.closed.store(true, Ordering::Release);
        let mut drained = Vec::with_capacity(st.turn_len());
        drained.extend(st.high.drain(..));
        drained.extend(st.normal.drain(..));
        self.turn_len.store(0, Ordering::Release);
        drained
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverflowPolicyKind {
    Reject,
    DropOldest,
    Coalesce,
}

impl<M> OverflowPolicy<M> {
    pub(crate) const fn kind(&self) -> OverflowPolicyKind {
        match self {
            Self::Reject => OverflowPolicyKind::Reject,
            Self::DropOldest => OverflowPolicyKind::DropOldest,
            Self::Coalesce(_) => OverflowPolicyKind::Coalesce,
        }
    }
}
