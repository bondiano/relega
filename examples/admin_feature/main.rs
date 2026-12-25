//! Run with `cargo run --example admin_feature`. All effects go to a local log.

mod admin;
mod support;

use relega::bot::{Bot, ChatActor, Program};
use relega::router::{Router, Text, text};

use admin::{Media, Turn, admin_feature};
use support::{Chat, Services, complete, incoming};

async fn echo(Text(body): Text, chat: Chat) -> Turn {
    chat.reply(body).await
}

fn main() {
    let services = Services::default();
    *services.collection.lock().expect("rights") = Some(42);
    let bot = Bot::new(services)
        .plugin(admin_feature())
        .plugin(Router::new().on(text, echo));
    for (sender, turns) in [
        (
            1,
            &[
                (7, "Remove all"),
                (8, "/confirm 7"),
                (9, "/media Summer"),
                (10, "/cancel"),
            ][..],
        ),
        (2, &[(11, "/media")][..]),
        (3, &[(12, "Remove all")][..]),
    ] {
        let mut actor = ChatActor::new(Media::Idle);
        for &(id, body) in turns {
            let update = incoming(id, sender, "private", body);
            complete(actor.receive(&bot, &update)).expect("local turn");
            println!(
                "user {sender} · {body} → {:?}  {:?}",
                actor.session(),
                bot.dependencies().api.take()
            );
        }
    }
}
