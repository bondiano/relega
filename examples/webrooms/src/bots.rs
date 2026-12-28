//! Pluggable room bot participants reacting to committed room events via
//! `CommitContext::tell_command` (`SelfHandle::tell`) and `schedule_command` (`ActorTimers`).
//!
//! Adding a new bot participant requires only implementing [`RoomParticipant`] and
//! registering it in [`default_participants`] — zero extra background worker tasks.

use std::sync::Arc;
use std::time::Duration;

use relega_room::group::{
    BotReaction, DEFAULT_BOT_ID, GroupRoom, TIMER_BOT_ID, TimerBotReaction, react_as_bot,
    react_as_timer_bot,
};
use relega_tokio::CommitContext;

/// A bot participant attached to shared rooms.
pub(crate) trait RoomParticipant: Send + Sync {
    /// Registered bot participant identifier included in [`GroupRoom::bots`].
    fn id(&self) -> &'static str;

    /// React to a newly committed room fact using the room actor's `SelfHandle` and `ActorTimers`.
    fn on_committed(&self, ctx: &CommitContext<'_, GroupRoom>);
}

/// Primary conversational room bot (`/visit`, `/help`, `/name` redirect, echo).
pub(crate) struct RoomBotParticipant;

impl RoomParticipant for RoomBotParticipant {
    fn id(&self) -> &'static str {
        DEFAULT_BOT_ID
    }

    fn on_committed(&self, ctx: &CommitContext<'_, GroupRoom>) {
        if let BotReaction::Command(cmd) = react_as_bot(self.id(), &ctx.event().event) {
            ctx.tell_command(cmd);
        }
    }
}

/// Timer/reminder bot handling `/remind <seconds> <text>` via keyed [`relega_tokio::ActorTimers`].
pub(crate) struct TimerBotParticipant;

impl RoomParticipant for TimerBotParticipant {
    fn id(&self) -> &'static str {
        TIMER_BOT_ID
    }

    fn on_committed(&self, ctx: &CommitContext<'_, GroupRoom>) {
        match react_as_timer_bot(self.id(), &ctx.event().event) {
            TimerBotReaction::Ignore => {}
            TimerBotReaction::Reply(cmd) => ctx.tell_command(cmd),
            TimerBotReaction::Schedule {
                ack,
                delay_secs,
                fire,
            } => {
                ctx.tell_command(ack);
                ctx.schedule_command(
                    format!("remind-{}", ctx.event().event.seq),
                    Duration::from_secs(delay_secs),
                    fire,
                );
            }
        }
    }
}

/// Default pluggable bots installed in every room (`room-bot` + `timer-bot`).
pub(crate) fn default_participants() -> Arc<Vec<Box<dyn RoomParticipant>>> {
    Arc::new(vec![
        Box::new(RoomBotParticipant),
        Box::new(TimerBotParticipant),
    ])
}
