//! Standalone Discord adapter running Relega's shared registration scene on Relega's
//! 100% native Discord API v10 stack (zero Telegram, zero `twilight`).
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

use relega_discord_gateway::{GatewayEvent, ShardConfig, ShardGroup, ShardGroupConfig, ShardPlan};
use relega_discord_reqwest::discord;
use relega_discord_types::GatewayIntents;
#[cfg(feature = "durable")]
use relega_sqlite::SqliteDurableHost;
use tokio::signal;
use tracing::{info, warn};

use crate::adapter::DiscordHost;
#[cfg(feature = "durable")]
use crate::adapter::DurableDiscordAdapter;
use crate::events::map_gateway_dispatch;
use crate::key::SessionKeyMode;
use crate::sender::NativeDiscordSender;

enum RuntimeBackend {
    Live(DiscordHost),
    #[cfg(feature = "durable")]
    Durable(DurableDiscordAdapter<NativeDiscordSender>),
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

fn build_backend(sender: Arc<NativeDiscordSender>) -> Result<RuntimeBackend, Box<dyn Error>> {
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
    let api = Arc::new(discord(token.clone())?);
    let sender = Arc::new(NativeDiscordSender::new(Arc::clone(&api)));
    let backend = build_backend(sender)?;

    let intents = GatewayIntents::GUILD_MESSAGES
        | GatewayIntents::DIRECT_MESSAGES
        | GatewayIntents::MESSAGE_CONTENT;
    let plan = ShardPlan {
        url: relega_discord_gateway::DEFAULT_GATEWAY_URL.to_owned(),
        total_shards: 1,
        max_concurrency: 1,
    };
    let mut group = ShardGroup::spawn(&ShardGroupConfig::new(
        ShardConfig::new(token, intents),
        plan,
    ));

    let ctrl_c = signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                info!("shutting down discord adapter");
                break;
            }
            item = group.events.recv() => {
                let Some((_shard, ev)) = item else {
                    break;
                };
                if let GatewayEvent::Ready(ready) = ev {
                    info!(user = %ready.user.username, "discord shard ready");
                } else if let GatewayEvent::Dispatch { kind, data, .. } = ev
                    && let Some(mapped) = map_gateway_dispatch(&kind, &data, mode)
                {
                    backend.handle_event(mapped).await;
                }
            }
        }
    }

    let _ = group.shutdown().await;
    backend.shutdown().await;
    Ok(())
}
