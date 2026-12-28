//! Standalone Discord adapter running Relega's shared registration scene.
//!
//! Builds without Telegram or SQLite dependencies by default (enforced by
//! `cargo relega graph`), runs the exact `examples/shared/profile.rs` state
//! machine reused by Telegram and WebSocket, and supports optional SQLite
//! durable receipts and outbox tracking via `--features durable`.

extern crate alloc;

#[path = "../../shared/profile.rs"]
pub mod profile;

pub mod adapter;
#[cfg(feature = "durable")]
pub mod durable;
pub mod events;
pub mod key;
pub mod sender;

#[cfg(test)]
mod tests;

use std::env;
use std::error::Error;
#[cfg(feature = "durable")]
use std::process;
use std::sync::Arc;

#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
use tokio::signal;
use tracing::{error, info, warn};
use twilight_gateway::{Event, EventTypeFlags, Intents, Shard, ShardId, StreamExt as _};
use twilight_http::Client;

use crate::adapter::DiscordHost;
#[cfg(feature = "durable")]
use crate::adapter::DurableDiscordAdapter;
use crate::events::map_gateway_event;
use crate::key::SessionKeyMode;
use crate::sender::TwilightHttpSender;

enum RuntimeBackend {
    Live(DiscordHost),
    #[cfg(feature = "durable")]
    Durable(DurableDiscordAdapter<TwilightHttpSender>),
}

impl RuntimeBackend {
    async fn handle_event(&self, event: events::DiscordEvent) {
        match self {
            Self::Live(host) => {
                let conn = host.connect_gateway("live-shard-0");
                if let Err(err) = conn.dispatch(event).await {
                    warn!(error = %err, "discord turn failed");
                }
            }
            #[cfg(feature = "durable")]
            Self::Durable(durable) => match durable.handle_event(&event).await {
                Ok(outcome) => info!(?outcome, "durable discord turn settled"),
                Err(err) => warn!(error = %err, "durable discord turn failed"),
            },
        }
    }

    async fn shutdown(&self) {
        #[allow(irrefutable_let_patterns)]
        if let Self::Live(host) = self
            && let Err(err) = host.shutdown().await
        {
            warn!(error = %err, "discord actor shutdown timed out");
        }
    }
}

fn parse_session_mode() -> SessionKeyMode {
    match env::var("DISCORD_SESSION_MODE").ok().as_deref() {
        Some("shared-channel") => SessionKeyMode::SharedChannel,
        _ => SessionKeyMode::PerMember,
    }
}

fn build_backend(sender: Arc<TwilightHttpSender>) -> Result<RuntimeBackend, Box<dyn Error>> {
    if let Ok(db_path) = env::var("RELEGA_DISCORD_DB")
        && !db_path.trim().is_empty()
    {
        #[cfg(feature = "durable")]
        {
            let durable_host = SqliteDurableHost::open(db_path)?;
            let owner_id = format!("discord-pid-{}", process::id());
            let epoch = u64::from(process::id()).max(1);
            return Ok(RuntimeBackend::Durable(DurableDiscordAdapter::new(
                durable_host,
                sender,
                owner_id,
                epoch,
            )));
        }
        #[cfg(not(feature = "durable"))]
        {
            return Err(
                "RELEGA_DISCORD_DB requires building relega-discord-example with `--features durable`"
                    .into(),
            );
        }
    }
    Ok(RuntimeBackend::Live(DiscordHost::new(sender)?))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let Ok(token) = env::var("DISCORD_BOT_TOKEN") else {
        eprintln!(
            "Set DISCORD_BOT_TOKEN to connect to Discord Gateway.\n\
             Optional env vars:\n\
             - DISCORD_SESSION_MODE=per-member|shared-channel (default: per-member)\n\
             - RELEGA_DISCORD_DB=/path/to/discord.sqlite (requires `--features durable`)\n\
             Run `cargo test --locked -p relega-discord-example` for offline fixture tests."
        );
        return Ok(());
    };

    let mode = parse_session_mode();
    let http = Arc::new(Client::new(token.clone()));
    let sender = Arc::new(TwilightHttpSender::new(http));
    let backend = build_backend(sender)?;

    let intents = Intents::GUILD_MESSAGES | Intents::DIRECT_MESSAGES | Intents::MESSAGE_CONTENT;
    let mut shard = Shard::new(ShardId::ONE, token, intents);
    let wanted =
        EventTypeFlags::READY | EventTypeFlags::MESSAGE_CREATE | EventTypeFlags::INTERACTION_CREATE;

    let ctrl_c = signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                info!("shutting down discord adapter");
                break;
            }
            item = shard.next_event(wanted) => {
                let Some(item) = item else {
                    break;
                };
                match item {
                    Ok(Event::Ready(ready)) => {
                        info!(user = %ready.user.name, "discord shard ready");
                    }
                    Ok(event) => {
                        if let Some(mapped) = map_gateway_event(&event, mode) {
                            backend.handle_event(mapped).await;
                        }
                    }
                    Err(err) => {
                        error!(error = %err, "discord gateway receive error");
                    }
                }
            }
        }
    }

    backend.shutdown().await;
    Ok(())
}
