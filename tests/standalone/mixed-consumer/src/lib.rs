//! Mixed-feature consumer (feature-isolation check):
//! depends on BOTH default `relega` (activating `relega-core/telegram` via Cargo feature
//! unification) AND neutral `relega-core` + `relega-tokio` for an application-defined web
//! actor, proving Telegram defaults cannot alter the custom event type of a non-Telegram program.

use std::convert::Infallible;
use std::future::ready;
use std::time::Duration;

use relega::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega::telegram::model::Update;
use relega_core::bot::Actor;
use relega_tokio::Registry;

/// Application-defined web event (no Telegram types anywhere).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebEvent {
    /// Logical room identifier.
    pub room: u64,
    /// Text message sent over a web socket.
    pub body: String,
}

/// State owned by one web room actor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebRoomState {
    /// Received messages in arrival order.
    pub messages: Vec<String>,
}

struct WebRoomPlugin;

impl Plugin<WebRoomState, Infallible, (), WebEvent> for WebRoomPlugin {
    fn handle(
        &self,
        ctx: Context<'_, WebRoomState, (), WebEvent>,
    ) -> impl Future<Output = Result<Change<WebRoomState>, Infallible>> + Send {
        let mut next = ctx.session.clone();
        next.messages.push(ctx.update.body.clone());
        ready(Ok(Change::Set(next)))
    }
}

/// Separate Telegram plugin living in the same crate to verify coexistence.
struct TgPingPlugin;

impl Plugin<u32, Infallible, (), Update> for TgPingPlugin {
    fn handle(
        &self,
        ctx: Context<'_, u32, (), Update>,
    ) -> impl Future<Output = Result<Change<u32>, Infallible>> + Send {
        if ctx.update.message.is_some() {
            ready(Ok(Change::Set(*ctx.session + 1)))
        } else {
            ready(Ok(Change::Pass))
        }
    }
}

/// Run the web actor registry alongside a Telegram actor in one crate with unified features.
pub async fn exercise_mixed_web_and_telegram(tg_update: &Update) -> (Vec<String>, Outcome, u32) {
    let web_actors = Registry::keyed(
        Bot::new(()).plugin(WebRoomPlugin),
        WebRoomState::default,
        |ev: &WebEvent| Some(ev.room),
    )
    .start()
    .expect("start web actors");

    web_actors
        .try_dispatch(WebEvent {
            room: 42,
            body: String::from("hello web"),
        })
        .expect("admit web 1")
        .await
        .expect("turn 1");
    web_actors
        .try_dispatch(WebEvent {
            room: 42,
            body: String::from("still web"),
        })
        .expect("admit web 2")
        .await
        .expect("turn 2");

    let messages = web_actors
        .session(&42_u64)
        .await
        .expect("read web room")
        .expect("room exists")
        .messages;
    assert!(web_actors.shutdown(Duration::from_secs(2)).await);

    let tg_program = Bot::new(()).plugin(TgPingPlugin);
    let mut tg_actor = Actor::new(0_u32);
    let tg_outcome = tg_actor
        .receive(&tg_program, tg_update)
        .await
        .expect("tg turn");
    let tg_count = *tg_actor.session();

    (messages, tg_outcome, tg_count)
}
