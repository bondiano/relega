//! Standalone binary running Example 00 Echo against Telegram or a local Bot API URL.

use std::env;
use std::error::Error;

use relega::runtime::{Polling, Registry};
use relega::telegram::{ReqwestTransport, Telegram};
use relega_standalone_echo::app;
use tokio::select;
use tokio::signal;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN")?;
    let mut transport = ReqwestTransport::builder(token);
    if let Ok(base_url) = env::var("BOT_API_BASE_URL") {
        transport = transport.base_url(base_url);
    }
    let api = Telegram::new(transport.build()?);
    let actors = Registry::new(app(api.clone()), || ()).start()?;
    let mut running = Polling::new(api, actors)
        .on_start(|me| {
            let _ = (&me.first_name, me.can_join_groups);
        })
        .start()?;
    select! {
        result = running.wait() => result?,
        signal_res = signal::ctrl_c() => {
            signal_res?;
            running.stop();
            running.wait().await?;
        }
    }
    Ok(())
}
