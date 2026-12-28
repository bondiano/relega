//! Live actor host (`Registry::keyed`) for Discord.
//!
//! Runs the shared [`Profile::step`] state machine reused by Telegram
//! (`tests/scenes.rs`) and WebSocket (`examples/webchat/src/tests.rs`), while
//! keeping Gateway sessions, reply targeting, credentials, and HTTP delivery
//! outside `relega-core`.
//!
//! Enable the optional `durable` feature for `DurableDiscordAdapter` backed by
//! `relega-sqlite` with idempotent command receipts and `Unknown` outbox tracking.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::scene::Transition;
use relega_tokio::{Actors, Initialize, Registry, RejectReason, Rejected, Ticket, TurnError};
use thiserror::Error;

use crate::events::{DiscordEvent, OutboundReply, ReplyButtons};
use crate::key::DiscordSessionKey;
use crate::profile::Profile;
use crate::sender::{DiscordSender, SendError};

#[cfg(feature = "durable")]
pub use crate::durable::{
    DeliveryReport, DurableCommandOutcome, DurableDiscordAdapter, PROFILE_SCHEMA_VERSION,
};

const SHUTDOWN_DRAIN: Duration = Duration::from_secs(3);

/// Errors returned by live or durable Discord adapter operations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AdapterError {
    /// Outbound Discord send failed.
    #[error(transparent)]
    Send(#[from] SendError),
    /// Actor registry rejected submission (overloaded, shutting down, or quarantined).
    #[error("actor registry rejected event: {0:?}")]
    Rejected(RejectReason),
    /// Actor registry failed to deliver event outcome.
    #[error("actor dispatch failed: {0}")]
    Dispatch(String),
    /// Same Discord event ID was replayed with different content or target.
    #[cfg(feature = "durable")]
    #[error("conflicting payload for existing Discord event ID")]
    Conflict,
    /// Durable storage or outbox operation failed.
    #[cfg(feature = "durable")]
    #[error("durable host error: {0}")]
    Durable(String),
    /// Serialization or schema mismatch in persisted profile snapshot.
    #[cfg(feature = "durable")]
    #[error("invalid persisted profile snapshot: {0}")]
    Snapshot(String),
    /// Clean shutdown exceeded its drain budget.
    #[error("shutdown error: {0}")]
    Shutdown(String),
}

struct LiveDeps<S> {
    sender: Arc<S>,
}

struct DiscordProfilePlugin;

impl<S: DiscordSender> Plugin<Profile, SendError, LiveDeps<S>, DiscordEvent>
    for DiscordProfilePlugin
{
    async fn handle(
        &self,
        ctx: Context<'_, Profile, LiveDeps<S>, DiscordEvent>,
    ) -> Result<Change<Profile>, SendError> {
        let input = ctx.update.scene_input.trim();
        let (next_state, reply_text) = match ctx.session.step(input) {
            Transition::Go(next, text) => (Some(next), text),
            Transition::Stay(text) => (None, text),
            Transition::Pass => return Ok(Change::Pass),
        };
        let buttons = match next_state.as_ref().unwrap_or(ctx.session) {
            Profile::Confirm { .. } => ReplyButtons::ConfirmYesNo,
            Profile::Idle | Profile::Name | Profile::Saved { .. } => ReplyButtons::None,
        };
        let outbound = OutboundReply {
            target: ctx.update.reply_target.clone(),
            text: reply_text,
            buttons,
        };
        ctx.deps.sender.send(&outbound).await?;
        Ok(match next_state {
            Some(next) => Change::Set(next),
            None => Change::Handled,
        })
    }
}

type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

trait DiscordActorBus: Send + Sync {
    fn try_dispatch(
        &self,
        event: DiscordEvent,
    ) -> Result<Ticket<SendError>, Rejected<DiscordEvent>>;

    fn session<'a>(
        &'a self,
        key: &'a DiscordSessionKey,
    ) -> BoxedFuture<'a, Result<Option<Profile>, RejectReason>>;

    fn shutdown(&self, grace: Duration) -> BoxedFuture<'_, bool>;
}

impl<P, I, R, D> DiscordActorBus
    for Actors<
        Registry<P, I, R, DiscordEvent>,
        DiscordSessionKey,
        Profile,
        SendError,
        D,
        DiscordEvent,
    >
where
    P: Program<Profile, SendError, D, DiscordEvent> + 'static,
    I: Initialize<DiscordSessionKey, Profile, SendError> + 'static,
    R: Fn(&DiscordEvent) -> Option<DiscordSessionKey> + Send + Sync + 'static,
    D: Sync + 'static,
{
    fn try_dispatch(
        &self,
        event: DiscordEvent,
    ) -> Result<Ticket<SendError>, Rejected<DiscordEvent>> {
        Actors::try_dispatch(self, event)
    }

    fn session<'a>(
        &'a self,
        key: &'a DiscordSessionKey,
    ) -> BoxedFuture<'a, Result<Option<Profile>, RejectReason>> {
        Box::pin(Actors::session(self, key))
    }

    fn shutdown(&self, grace: Duration) -> BoxedFuture<'_, bool> {
        Box::pin(Actors::shutdown(self, grace))
    }
}

/// Live in-memory actor host backed by `relega_tokio::Registry::keyed`.
///
/// Maps each [`DiscordSessionKey`] to one isolated actor running [`Profile::step`],
/// preserving live state across [`GatewayConnection`] reconnects for the process lifetime.
#[derive(Clone)]
pub struct DiscordHost {
    bus: Arc<dyn DiscordActorBus>,
}

impl DiscordHost {
    /// Start a live `Registry::keyed` host executing [`Profile::step`] per [`DiscordSessionKey`].
    pub fn new<S: DiscordSender>(sender: Arc<S>) -> Result<Self, AdapterError> {
        let program = Bot::new(LiveDeps { sender }).plugin(DiscordProfilePlugin);
        let actors = Registry::keyed(program, Profile::default, |event: &DiscordEvent| {
            Some(event.key.clone())
        })
        .start()
        .map_err(|err| AdapterError::Dispatch(err.to_string()))?;
        Ok(Self {
            bus: Arc::new(actors),
        })
    }

    /// Open a Gateway adapter session attached to this live actor host.
    ///
    /// Dropping and recreating a [`GatewayConnection`] simulates a Discord Gateway
    /// reconnect while all live actors retain their in-memory state.
    pub fn connect_gateway(&self, session_tag: impl Into<String>) -> GatewayConnection {
        GatewayConnection {
            session_tag: session_tag.into(),
            bus: Arc::clone(&self.bus),
        }
    }

    /// Read the current committed [`Profile`] snapshot for `key` if active.
    pub async fn session(&self, key: &DiscordSessionKey) -> Option<Profile> {
        self.bus.session(key).await.ok().flatten()
    }

    /// Gracefully drain active turns and stop the actor registry.
    pub async fn shutdown(&self) -> Result<(), AdapterError> {
        if self.bus.shutdown(SHUTDOWN_DRAIN).await {
            Ok(())
        } else {
            Err(AdapterError::Shutdown(
                "actor registry did not finish draining before deadline".into(),
            ))
        }
    }
}

/// Ephemeral Gateway connection handle referencing a live [`DiscordHost`].
///
/// Connection drop does not terminate underlying actors in the host registry.
#[derive(Clone)]
pub struct GatewayConnection {
    session_tag: String,
    bus: Arc<dyn DiscordActorBus>,
}

impl GatewayConnection {
    /// Diagnostic label for this Gateway connection instance.
    pub fn session_tag(&self) -> &str {
        &self.session_tag
    }

    /// Dispatch one mapped [`DiscordEvent`] through the live keyed actor registry.
    pub async fn dispatch(&self, event: DiscordEvent) -> Result<Outcome, AdapterError> {
        let ticket = self
            .bus
            .try_dispatch(event)
            .map_err(|rejected| AdapterError::Rejected(rejected.reason))?;
        match ticket.await {
            Ok(outcome) => Ok(outcome),
            Err(TurnError::Handler(err)) => Err(AdapterError::Send(err)),
            Err(other) => Err(AdapterError::Dispatch(other.to_string())),
        }
    }
}
