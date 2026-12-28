//! Read the bot identity from Telegram using a plain synchronous entry point.

use std::{env, error::Error};

use relega_telegram_ureq::client::requests::GetMe;
use relega_telegram_ureq::telegram;

fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let me = api.execute_sync(GetMe::new())?;
    println!("{}", me.first_name);
    Ok(())
}
