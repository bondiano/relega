//! Zero-dependency async barrier for pausing handlers and mock responses deterministically.

use std::fmt;
use std::future::Future;
use std::mem;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

#[derive(Default)]
struct State {
    entries: usize,
    total_entered: usize,
    releases: usize,
    open: bool,
    enter_waiters: Vec<Waker>,
    release_waiters: Vec<Waker>,
}

/// Deterministic async gate for coordinating concurrent handlers and delayed responses.
///
/// Clones share the same underlying state. Call [`Self::pause`] inside a handler or
/// stubbed response, await [`Self::wait_until_entered`] in the test to prove execution
/// reached that point, then call [`Self::release`] or [`Self::release_all`] to resume.
#[derive(Clone, Default)]
pub struct Gate(Arc<Mutex<State>>);

impl fmt::Debug for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.0.lock().expect("gate lock poisoned");
        f.debug_struct("Gate")
            .field("total_entered", &state.total_entered)
            .field("open", &state.open)
            .finish()
    }
}

impl Gate {
    /// Create a closed gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record entry and suspend until [`Self::release`] or [`Self::release_all`].
    pub fn pause(&self) -> Pause {
        Pause {
            gate: self.clone(),
            recorded: false,
        }
    }

    /// Wait until a caller enters [`Self::pause`].
    ///
    /// If a caller has already entered since the last wait, resolves immediately.
    pub fn wait_until_entered(&self) -> WaitEntered {
        WaitEntered { gate: self.clone() }
    }

    /// Release one paused caller (or permit the next caller to pass without suspending).
    pub fn release(&self) {
        let waiter = {
            let mut state = self.0.lock().expect("gate lock poisoned");
            state.releases = state.releases.saturating_add(1);
            state.release_waiters.pop()
        };
        if let Some(waker) = waiter {
            waker.wake();
        }
    }

    /// Release every currently paused caller and allow subsequent callers through immediately.
    pub fn release_all(&self) {
        let waiters = {
            let mut state = self.0.lock().expect("gate lock poisoned");
            state.open = true;
            mem::take(&mut state.release_waiters)
        };
        for waker in waiters {
            waker.wake();
        }
    }

    /// Total number of times [`Self::pause`] has been entered.
    pub fn entered_count(&self) -> usize {
        self.0.lock().expect("gate lock poisoned").total_entered
    }
}

/// Future returned by [`Gate::pause`].
pub struct Pause {
    gate: Gate,
    recorded: bool,
}

impl Future for Pause {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        let enter_waiters = {
            let mut state = this.gate.0.lock().expect("gate lock poisoned");
            let to_wake = if this.recorded {
                Vec::new()
            } else {
                this.recorded = true;
                state.entries = state.entries.saturating_add(1);
                state.total_entered = state.total_entered.saturating_add(1);
                mem::take(&mut state.enter_waiters)
            };
            if state.open {
                drop(state);
                for waker in to_wake {
                    waker.wake();
                }
                return Poll::Ready(());
            }
            if state.releases > 0 {
                state.releases -= 1;
                drop(state);
                for waker in to_wake {
                    waker.wake();
                }
                return Poll::Ready(());
            }
            state.release_waiters.push(cx.waker().clone());
            to_wake
        };
        for waker in enter_waiters {
            waker.wake();
        }
        Poll::Pending
    }
}

/// Future returned by [`Gate::wait_until_entered`].
pub struct WaitEntered {
    gate: Gate,
}

impl Future for WaitEntered {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.gate.0.lock().expect("gate lock poisoned");
        if state.entries > 0 {
            state.entries -= 1;
            return Poll::Ready(());
        }
        state.enter_waiters.push(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::Gate;

    #[test]
    fn pause_notifies_waiter_and_resumes_on_release() {
        let gate = Gate::new();
        let mut cx = Context::from_waker(Waker::noop());
        let mut wait = pin!(gate.wait_until_entered());
        assert!(wait.as_mut().poll(&mut cx).is_pending());

        let mut paused = pin!(gate.pause());
        assert!(paused.as_mut().poll(&mut cx).is_pending());
        assert_eq!(gate.entered_count(), 1);
        assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(()));

        assert!(paused.as_mut().poll(&mut cx).is_pending());
        gate.release();
        assert_eq!(paused.as_mut().poll(&mut cx), Poll::Ready(()));
    }

    #[test]
    fn release_before_pause_does_not_lose_wakeup() {
        let gate = Gate::new();
        let mut cx = Context::from_waker(Waker::noop());
        gate.release();
        let mut paused = pin!(gate.pause());
        assert_eq!(paused.as_mut().poll(&mut cx), Poll::Ready(()));
        assert_eq!(gate.entered_count(), 1);
    }
}
