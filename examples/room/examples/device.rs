//! Firmware supplies a single actor per active room, a frame decoder and an
//! outbound queue. The network driver owns handshakes, fragments and reconnects.
#![no_std]

extern crate alloc;

use alloc::string::String;
use relega_core::bot::{Actor, Bot, Outcome, Program};
use relega_core::domain::{Address, Entity, Envelope, Submission, SubmitError};
use relega_room::{Refusal, Room, RoomBot, Session, TextFrame, Visit};

/// A complete text frame and the board's nonblocking reply function.
pub struct Frame {
    /// UTF-8 payload bounded by the firmware decoder.
    pub text: String,
    /// Hand off the reply or return it if the device queue is full.
    pub send: fn(String) -> Result<(), String>,
}

impl TextFrame for Frame {
    type Error = String;

    fn text(&self) -> &str {
        &self.text
    }

    fn enqueue(&self, reply: String) -> Result<(), String> {
        (self.send)(reply)
    }
}

/// Keep the actor between frames, including across reconnects.
pub async fn on_text(actor: &mut Actor<Session, Frame>, frame: &Frame) -> Result<Outcome, String> {
    actor.receive(&Bot::new(()).plugin(RoomBot), frame).await
}

/// A fixed-size alternative for a sensor reporting a number of arrivals.
/// Retry the event from `room.pending()` until the receiver confirms its ID.
pub fn on_arrival(
    room: &mut Entity<i64, Room>,
    address: Address<i64>,
    command_id: i64,
    count: u16,
) -> Result<Submission, SubmitError<Refusal>> {
    room.submit(Envelope {
        address,
        command_id,
        payload: Visit(count),
    })
}

#[cfg(test)]
mod tests {
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use relega_core::scene::Transition::{Go, Stay};

    use super::*;

    #[test]
    fn device_preserves_confirmation_across_a_counter_command() {
        let mut actor = Actor::new(Session::default());
        let mut task = Context::from_waker(Waker::noop());
        for input in ["/name", "Аня", "/visit", "yes"] {
            let frame = Frame {
                text: input.into(),
                send: |_| Ok(()),
            };
            let result = pin!(on_text(&mut actor, &frame)).poll(&mut task);
            assert_eq!(result, Poll::Ready(Ok(Outcome::Changed)));
        }
        assert_eq!(
            actor.session().step("/name"),
            Stay("Your name is Аня".into())
        );
        assert!(matches!(
            actor.session().step("/visit"),
            Go(_, reply) if reply == "Room visits: 2"
        ));
    }

    #[test]
    fn queue_failure_keeps_the_pending_dialog_step() {
        let mut actor = Actor::new(Session::default());
        let mut frame = Frame {
            text: "/name".into(),
            send: Err,
        };
        let mut task = Context::from_waker(Waker::noop());
        let rejected = pin!(on_text(&mut actor, &frame)).poll(&mut task);
        assert_eq!(rejected, Poll::Ready(Err("What is your name?".into())));
        frame.send = |reply| {
            assert_eq!(reply, "What is your name?");
            Ok(())
        };
        let accepted = pin!(on_text(&mut actor, &frame)).poll(&mut task);
        assert_eq!(accepted, Poll::Ready(Ok(Outcome::Changed)));
    }

    #[test]
    fn sensor_does_not_count_an_unconfirmed_retry_twice() {
        let key = Address {
            namespace: 1,
            id: 8,
        };
        let mut room = Entity::new(key, Room::default());
        assert_eq!(on_arrival(&mut room, key, 1, 3), Ok(Submission::Committed));
        assert_eq!(on_arrival(&mut room, key, 1, 3), Ok(Submission::Duplicate));
        assert_eq!(room.state().visitors, 3);
        assert!(room.acknowledge(&key, 1));
    }
}
