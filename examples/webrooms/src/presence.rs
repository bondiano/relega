//! Ephemeral per-room typing & presence actor powered by `#[relega_macros::actor]`,
//! `relega_core::messaging::SignalQueue`, and `relega_tokio::ActorTimers`.
//!
//! Signals are strictly `BestEffort`: coalesced per user, bounded in memory,
//! auto-expired via keyed timers, and never written to durable storage.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use relega_core::bot::{Bot, Program};
use relega_core::messaging::SignalQueue;
use relega_macros::actor;
use relega_tokio::{ConfigError, Registry, TopicHub};

use crate::protocol::{ServerFrame, SignalKind};

const SIGNAL_CAPACITY: usize = 32;
const TYPING_AUTO_CLEAR: Duration = Duration::from_secs(5);

/// Per-room ephemeral presence state wrapping [`SignalQueue`].
#[derive(Clone, Debug)]
pub(crate) struct PresenceState {
    queue: SignalQueue<Arc<str>, bool>,
}

impl Default for PresenceState {
    fn default() -> Self {
        Self {
            queue: SignalQueue::new(SIGNAL_CAPACITY),
        }
    }
}

/// Shared dependencies for [`PresenceActor`].
#[derive(Clone)]
pub(crate) struct PresenceDeps {
    pub(crate) hub: TopicHub<Arc<str>, Arc<str>, ServerFrame>,
}

/// Per-room typing/presence actor generated via `#[relega_macros::actor]`.
pub(crate) struct PresenceActor;

#[actor(
    key = Arc<str>,
    state = PresenceState,
    deps = PresenceDeps,
    error = Infallible,
    vis = pub(crate)
)]
impl PresenceActor {
    /// Record a `BestEffort` typing signal in `SignalQueue`, broadcast it to the room,
    /// and arm/cancel an auto-clear timer so disconnected typers never stay stuck.
    #[tell]
    fn set_typing(
        &self,
        ctx: &PresenceActorCtx<'_>,
        state: &mut PresenceState,
        user: Arc<str>,
        active: bool,
    ) {
        state.queue.push(Arc::clone(&user), active);
        while let Some((who, is_typing)) = state.queue.pop() {
            let frame =
                ServerFrame::signal(ctx.key(), &who, SignalKind::Typing { active: is_typing });
            ctx.deps.hub.broadcast(ctx.key(), &frame);
        }
        if let Some(timers) = ctx.timers() {
            let timer_key = format!("typing:{user}");
            if active {
                let _ = timers.send_after(
                    timer_key,
                    TYPING_AUTO_CLEAR,
                    PresenceActorMsg {
                        key: Arc::clone(ctx.key()),
                        action: PresenceActorAction::SetTyping {
                            user,
                            active: false,
                        },
                    },
                );
            } else {
                let _ = timers.cancel(timer_key);
            }
        }
    }

    /// Return `(coalesced, dropped)` counters from the room's [`SignalQueue`].
    #[ask]
    fn stats(&self, state: &PresenceState) -> (u64, u64) {
        (state.queue.coalesced(), state.queue.dropped())
    }
}

/// Start the presence actor pool and return its typed [`PresenceActorRef`].
pub(crate) fn start_presence_actors(
    hub: TopicHub<Arc<str>, Arc<str>, ServerFrame>,
) -> Result<PresenceActorRef, ConfigError> {
    let program = Bot::new(PresenceDeps { hub }).plugin(PresenceActor);
    let actors = Registry::keyed(program, PresenceState::default, PresenceActor::route_key)
        .mailbox_capacity(32)
        .max_in_flight(128)
        .max_actors(256)
        .flight_recorder(16)
        .start()?
        .erased();
    Ok(PresenceActorRef::new(actors))
}
