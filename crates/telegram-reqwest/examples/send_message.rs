//! Send one message using only the standalone client and the Tokio adapter.

use std::{env, error::Error};

use relega_telegram_reqwest::client::Execute;
use relega_telegram_reqwest::client::requests::SendMessage;
use relega_telegram_reqwest::telegram;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let chat_id = env::var("CHAT_ID")?.parse::<i64>()?;
    let message = api.execute(SendMessage::new(chat_id, "Hello!")).await?;
    println!("Sent message {}", message.message_id);
    Ok(())
}
