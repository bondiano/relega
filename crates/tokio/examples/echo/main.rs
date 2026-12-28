//! Run with `BOT_TOKEN` set for a dedicated polling bot. Starting removes its webhook.

mod app;

use std::{env, error::Error};

use app::app;
use relega_telegram_client::update_info::UpdateKind;
use relega_telegram_reqwest::telegram;
use relega_tokio::{Polling, Registry};
use tokio::signal::ctrl_c;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let api = telegram(env::var("BOT_TOKEN")?)?;
    let actors = Registry::new(app(api.clone()), || ()).start()?;
    let mut running = Polling::new(api, actors)
        .allowed_updates([UpdateKind::Message])
        .on_start(|me| println!("Polling as {}", me.first_name))
        .start()?;

    tokio::select! {
        outcome = running.wait() => outcome?,
        signal = ctrl_c() => {
            running.stop();
            running.wait().await?;
            signal?;
        }
    }
    Ok(())
}
