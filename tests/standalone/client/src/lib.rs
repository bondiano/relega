//! Standalone Bot API 10.5 client consumer with zero bot-core, reqwest, or Tokio dependencies.

use relega_telegram_client::model::{BotFullInfo, Message};
use relega_telegram_client::requests::{GetMe, SendMessage};
use relega_telegram_client::{Client, ClientError, SyncTransport};
use relega_telegram_ureq::{Telegram, TransportError, UreqTransport};

/// Build a blocking Bot API 10.5 client pointed at `base_url`.
pub fn build_client(token: &str, base_url: &str) -> Result<Telegram, TransportError> {
    let transport = UreqTransport::builder(token).base_url(base_url).build()?;
    Ok(Client::new(transport))
}

/// Fetch `BotFullInfo` (`getMe`) and send one greeting over any [`SyncTransport`].
pub fn greet_bot_sync<T: SyncTransport>(
    api: &Client<T>,
    chat_id: i64,
    text: &str,
) -> Result<(BotFullInfo, Message), ClientError<T::Error>> {
    let me = api.execute_sync(GetMe::new())?;
    let msg = api.execute_sync(SendMessage::new(chat_id, text))?;
    Ok((me, msg))
}

/// Type alias proving `ClientError<TransportError>` composes cleanly without `relega`.
pub type StandaloneClientError = ClientError<TransportError>;
