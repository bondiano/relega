//! Run with `cargo run --example admin_feature`. All effects go to a local log.

mod admin;
mod support;

use relega::bot::{Bot, ChatActor, Program};
use relega::telegram::router::{Router, Text, text};

use admin::{Media, Turn, admin_feature};
use support::{Chat, Services, callback_click, complete, incoming};

async fn echo(Text(body): Text, chat: Chat) -> Turn {
    chat.reply(body).await
}

fn main() {
    let services = Services::default();
    *services.collection.lock().expect("rights") = Some(42);
    let bot = Bot::new(services)
        .plugin(admin_feature())
        .plugin(Router::new().on(text, echo));

    let mut admin_actor = ChatActor::new(Media::Idle);
    let ask = incoming(7, 1, "private", "Remove all");
    complete(admin_actor.receive(&bot, &ask)).expect("ask");
    println!(
        "user 1 · Remove all → {:?}  {:?}",
        admin_actor.session(),
        bot.dependencies().api.take()
    );
    if let Media::ConfirmClear {
        message_id,
        revision,
        ..
    } = *admin_actor.session()
    {
        let click = callback_click(8, 1, message_id, 15, &format!("clear:yes:{revision}"));
        complete(admin_actor.receive(&bot, &click)).expect("confirm");
        println!(
            "user 1 · [Yes] → {:?}  {:?}",
            admin_actor.session(),
            bot.dependencies().api.take()
        );
    }
    for (id, body) in [(9, "/media Summer"), (10, "/cancel")] {
        let update = incoming(id, 1, "private", body);
        complete(admin_actor.receive(&bot, &update)).expect("turn");
        println!(
            "user 1 · {body} → {:?}  {:?}",
            admin_actor.session(),
            bot.dependencies().api.take()
        );
    }

    for (sender, id, body) in [(2, 11, "/media"), (3, 12, "Remove all")] {
        let mut actor = ChatActor::new(Media::Idle);
        let update = incoming(id, sender, "private", body);
        complete(actor.receive(&bot, &update)).expect("local turn");
        println!(
            "user {sender} · {body} → {:?}  {:?}",
            actor.session(),
            bot.dependencies().api.take()
        );
    }
}
