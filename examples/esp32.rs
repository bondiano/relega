//! A status command for one configured chat. Firmware supplies the Telegram
//! transport and drives `bot.dispatch(&(), &update).await` on its executor.

#![no_std]

use relega::BotCommands;
use relega::bot::{Bot, Change, Program};
use relega::client::{Execute, requests::SendMessage};
use relega::router::{CommandArgsError, Router, allow_chats, bot_commands};

#[derive(BotCommands, Debug, PartialEq, Eq)]
#[command(crate = relega)]
enum DeviceCommand {
    /// Report device status
    Status,
}

/// Build once after initializing the heap and the network.
pub fn status_bot<A>(api: &A, chat_id: i64) -> impl Program<(), A::Error, ()> + '_
where
    A: Execute<SendMessage>,
    A::Error: Send,
{
    let status = Router::new()
        .on_result(
            bot_commands::<DeviceCommand>(),
            move |DeviceCommand::Status| async move {
                api.execute(SendMessage::new(chat_id, "ESP32 online"))
                    .await?;
                Ok(Change::Handled)
            },
            |_: CommandArgsError| async { Ok(Change::Pass) },
        )
        .run_if(allow_chats([chat_id]));
    Bot::new(()).plugin(status)
}

#[test]
fn responds_only_in_the_configured_chat() {
    use relega_testing::{complete, factory::Factory, mock::message_client};

    let (api, calls) = message_client();
    let mut chat = Factory::default();
    let chat_id = chat.chat_id;
    let bot = status_bot(&api, chat_id);
    let dispatch = |update| complete(bot.dispatch(&(), &update)).expect("mock delivery");

    assert_eq!(dispatch(chat.text(1, "/status")), Change::Handled);
    assert_eq!(dispatch(chat.text(2, "/other")), Change::Pass);
    chat.chat_id += 1;
    assert_eq!(dispatch(chat.text(3, "/status")), Change::Pass);

    let sent = calls.snapshot();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body["chat_id"], chat_id);
    assert_eq!(sent[0].body["text"], "ESP32 online");
}
