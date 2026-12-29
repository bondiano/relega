//! Single binary hosting ONE bilingual `SupportDesk` bot simultaneously on:
//! - **Web UI + WebSocket + HTTP** (always active out of the box)
//! - **Telegram Long Polling** (enabled automatically when `TELEGRAM_BOT_TOKEN` is set)
//! - **Discord Gateway** (enabled automatically when `DISCORD_BOT_TOKEN` is set)
//!
//! Optional env vars:
//! - `OMNI_DB_PATH` (default: `omnichannel.db`)
//! - `OMNI_BIND_ADDR` (default: `127.0.0.1:8088`)
//! - `TELEGRAM_BOT_TOKEN`
//! - `DISCORD_BOT_TOKEN`
//! - `DISCORD_GUILD_ID` (optional u64 for instant slash-command sync)
//! - `DISCORD_MESSAGE_CONTENT=1` (opt-in privileged intent for guild plain-text messages)

use std::env;
use std::error::Error;
use std::sync::Arc;

use relega_omni::runners::discord::{DiscordRunnerConfig, run_discord_gateway};
use relega_omni::runners::telegram::{TelegramRunnerConfig, run_telegram_polling};
use relega_omnichannel_example::{build_support_desk_runtime, web_router_with_channels};
use relega_sqlite::SqliteStore;
use tokio::net::TcpListener;
use tokio::signal;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{info, warn};

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn env_truthy(name: &str) -> bool {
    matches!(
        non_empty_env(name).as_deref(),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let db_path = non_empty_env("OMNI_DB_PATH").unwrap_or_else(|| String::from("omnichannel.db"));
    let bind_addr =
        non_empty_env("OMNI_BIND_ADDR").unwrap_or_else(|| String::from("127.0.0.1:8088"));
    let tg_token = non_empty_env("TELEGRAM_BOT_TOKEN");
    let dc_token = non_empty_env("DISCORD_BOT_TOKEN");
    let dc_guild_id = non_empty_env("DISCORD_GUILD_ID").and_then(|v| v.parse::<u64>().ok());
    let dc_msg_content = env_truthy("DISCORD_MESSAGE_CONTENT");

    let store = SqliteStore::open(&db_path)?;
    let runtime = Arc::new(build_support_desk_runtime(store));
    let commands = runtime.actor().command_specs();

    let mut active_channels = vec![String::from("web")];
    if tg_token.is_some() {
        active_channels.push(String::from("telegram"));
    }
    if dc_token.is_some() {
        active_channels.push(String::from("discord"));
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut tasks = JoinSet::new();

    if let Some(token) = tg_token {
        let rt = Arc::clone(&runtime);
        let cfg = TelegramRunnerConfig::new(token, commands.clone());
        let mut rx = shutdown_rx.clone();
        tasks.spawn(async move {
            let stop = async move {
                let _ = rx.wait_for(|v| *v).await;
            };
            if let Err(err) = run_telegram_polling(rt, cfg, stop).await {
                warn!(error = %err, "Telegram runner exited with error");
            }
        });
    }

    if let Some(token) = dc_token {
        let rt = Arc::clone(&runtime);
        let cfg = DiscordRunnerConfig::new(token, commands)
            .with_guild_id(dc_guild_id)
            .with_message_content(dc_msg_content);
        let mut rx = shutdown_rx.clone();
        tasks.spawn(async move {
            let stop = async move {
                let _ = rx.wait_for(|v| *v).await;
            };
            if let Err(err) = run_discord_gateway(rt, cfg, stop).await {
                warn!(error = %err, "Discord runner exited with error");
            }
        });
    }

    let app = web_router_with_channels(Arc::clone(&runtime), active_channels.clone());
    let listener = TcpListener::bind(&bind_addr).await?;
    let local_addr = listener.local_addr()?;

    println!("Relega Omni SupportDesk running on http://{local_addr}/");
    println!("  SQLite store : {db_path}");
    println!("  Active channels: {}", active_channels.join(", "));
    if !active_channels.iter().any(|c| c == "telegram") {
        println!("  Telegram     : disabled (set TELEGRAM_BOT_TOKEN to enable)");
    }
    if !active_channels.iter().any(|c| c == "discord") {
        println!(
            "  Discord      : disabled (set DISCORD_BOT_TOKEN [+ optional DISCORD_GUILD_ID] to enable)"
        );
    }
    info!(%local_addr, %db_path, channels = ?active_channels, "SupportDesk started");

    let mut web_shutdown = shutdown_rx.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        let _ = web_shutdown.wait_for(|v| *v).await;
    });

    tokio::select! {
        res = server => {
            res?;
        }
        _ = signal::ctrl_c() => {
            println!("\nShutting down active channels...");
            let _ = shutdown_tx.send(true);
        }
    }

    let _ = shutdown_tx.send(true);
    while tasks.join_next().await.is_some() {}
    Ok(())
}
