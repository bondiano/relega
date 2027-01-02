//! A portable room model and text interface for a device or a WebSocket host.
#![no_std]

extern crate alloc;

#[path = "../../shared/profile.rs"]
mod profile;

pub mod group;
pub mod reservation;

use alloc::format;
use alloc::string::String;
use relega_core::bot::{Change, Context, Plugin};
use relega_core::domain::Aggregate;
use relega_core::scene::Transition::{self, Go, Pass, Stay};

pub use profile::Profile;

/// The room state also serves as a compact snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Room {
    /// Cumulative visitors since creation.
    pub visitors: u32,
}

/// Admit a group to this room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Visit(pub u16);

/// A committed change, suitable for a counter display or another subscriber.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Visited {
    /// New total after the change.
    pub total: u32,
}

/// A visit that cannot be recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Refusal {
    /// A group needs at least one member.
    EmptyGroup,
    /// The counter has reached its limit.
    Full,
}

impl Aggregate for Room {
    type Command = Visit;
    type Event = Visited;
    type Rejection = Refusal;

    fn decide(&self, command: &Visit) -> Result<Visited, Refusal> {
        if command.0 == 0 {
            return Err(Refusal::EmptyGroup);
        }
        self.visitors
            .checked_add(u32::from(command.0))
            .map(|total| Visited { total })
            .ok_or(Refusal::Full)
    }

    fn evolve(&self, event: &Visited) -> Self {
        Self {
            visitors: event.total,
        }
    }
}

/// A private room with one registration dialog. Firmware can call [`Self::step`]
/// on an incoming text frame, UART line or a button mapped to a command.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Session {
    profile: Profile,
    room: Room,
}

impl Session {
    /// Decide a reply without a runtime, socket or platform-specific client.
    pub fn step(&self, input: &str) -> Transition<Self, String> {
        let text = input.trim();
        match text {
            "/visit" => match self.room.decide(&Visit(1)) {
                Ok(event) => Go(
                    Self { profile: self.profile.clone(), room: self.room.evolve(&event) },
                    format!("Room visits: {}", event.total),
                ),
                Err(_) => Stay("Room counter full.".into()),
            },
            "/reset" => Go(Self::default(), "Profile cleared. Send /name to begin.".into()),
            "/help" => Stay("Use /name to register or check your name, /cancel to stop, /visit to count a visit, and /reset to clear the room.".into()),
            _ => match self.profile.step(text) {
                Pass => Stay(match &self.profile {
                    Profile::Confirm { name } => format!("Save name {name}? Reply yes or no."),
                    Profile::Name => "Enter your name or use /cancel.".into(),
                    _ => "Send /name to get started or /help for commands.".into(),
                }),
                matched => matched.map_state(|profile| Self { profile, room: self.room }),
            },
        }
    }
}

/// Only the adapter knows where a frame came from and how to queue a reply.
pub trait TextFrame: Sync {
    /// Failure to reserve space for one response.
    type Error;

    /// A complete, validated text frame.
    fn text(&self) -> &str;

    /// Queue the reply without blocking the actor. Delivery is a separate step.
    fn enqueue(&self, reply: String) -> Result<(), Self::Error>;
}

/// The same plugin runs inside a Tokio mailbox or in a firmware task.
pub struct RoomBot;

impl<M: TextFrame> Plugin<Session, M::Error, (), M> for RoomBot {
    async fn handle(&self, ctx: Context<'_, Session, (), M>) -> Result<Change<Session>, M::Error> {
        ctx.session
            .step(ctx.update.text())
            .apply(|reply| async move { ctx.update.enqueue(reply) })
            .await
    }
}
