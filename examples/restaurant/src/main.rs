//! Runnable Bella Vista Restaurant Telegram bot using SQLite persistence,
//! RU/EN localization, `#[derive(BotCommands)]`, `DialogApp` live-message dialogs,
//! long polling, and an embedded `relega-inspect` admin server (`cargo relega inspect`).
//!
//! Live Telegram mode:
//! `BOT_TOKEN=<token> cargo run -p relega-restaurant`
//! (optional: `RESTAURANT_DB=bella-vista.sqlite`, `INSPECT_ADDR=127.0.0.1:9091` or `off`,
//! `INSPECT_UDS=/tmp/bella-vista.sock`, `INSPECT_TOKEN=<secret>`, `INSPECT_ALLOW_MUTATIONS=1`).
//!
//! Local Telegram-free demo mode (no `BOT_TOKEN` required):
//! `cargo run -p relega-restaurant -- --demo`
//! Then attach the interactive TUI in another terminal:
//! `cargo relega inspect`

use std::env;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use relega_inspect::InspectHandle;
use relega_restaurant::db::RestaurantDb;
use relega_restaurant::dialogs::RestaurantDeps;
use relega_restaurant::i18n::startup_commands;
use relega_restaurant::inspect::{
    InspectSettings, build_restaurant_program, demo_client, dispatch_demo_tick, seed_demo_durable,
    seed_demo_guests, start_restaurant_actors,
};
use relega_sqlite::{SqliteDurableHost, SqliteStore};
use relega_telegram_client::Execute;
use relega_telegram_reqwest::telegram;
use relega_telegram_types::update_info::UpdateKind;
use relega_tokio::Polling;
use tokio::signal::ctrl_c;
use tokio::time::interval;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_usage();
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--demo") {
        return run_demo().await;
    }
    run_telegram().await
}

async fn run_telegram() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN")?;
    let db_path = env::var("RESTAURANT_DB").unwrap_or_else(|_| String::from("bella-vista.sqlite"));
    let inspect_settings = InspectSettings::from_env(false)?;

    let api = telegram(token)?;
    let store = SqliteStore::open(&db_path)?;
    let db = RestaurantDb::new(store.clone());
    let restaurant = RestaurantDeps::new(db);

    for req in startup_commands(&restaurant.i18n) {
        let _ = api.execute(req).await?;
    }

    let program = build_restaurant_program(api.clone().into_dyn(), store, restaurant)?;
    let (actors, inspect_host) =
        start_restaurant_actors(program, inspect_settings.map(|s| s.config), None)?;

    let inspect_handle = match inspect_host {
        Some(host) => {
            let handle = host.spawn().await?;
            print_inspect_banner(&handle);
            Some(handle)
        }
        None => None,
    };

    let mut running = Polling::new(api, actors)
        .allowed_updates([UpdateKind::Message, UpdateKind::CallbackQuery])
        .on_start(|me| println!("Bella Vista Restaurant bot polling as {}", me.first_name))
        .start()?;

    let outcome = tokio::select! {
        res = running.wait() => res.map_err(Box::<dyn Error>::from),
        signal = ctrl_c() => {
            running.stop();
            running.wait().await?;
            signal.map_err(Box::<dyn Error>::from)
        }
    };

    if let Some(handle) = inspect_handle {
        handle.shutdown().await;
    }
    outcome
}

async fn run_demo() -> Result<(), Box<dyn Error>> {
    let inspect_settings = InspectSettings::from_env(true)?.ok_or_else(|| {
        String::from("--demo requires inspect to be enabled (unset INSPECT_ADDR=off)")
    })?;

    let store = SqliteStore::open_in_memory()?;
    let db = RestaurantDb::new(store.clone());
    let restaurant = RestaurantDeps::new(db);
    let durable = Arc::new(SqliteDurableHost::open_in_memory()?);
    seed_demo_durable(&durable);

    let program = build_restaurant_program(demo_client(), store, restaurant)?;
    let (actors, inspect_host) =
        start_restaurant_actors(program, Some(inspect_settings.config), Some(durable))?;
    let host = inspect_host.ok_or_else(|| String::from("inspect host missing in demo mode"))?;
    let inspect_handle = host.spawn().await?;

    seed_demo_guests(&actors).await;
    println!("Bella Vista Restaurant local demo running (no Telegram BOT_TOKEN required).");
    print_inspect_banner(&inspect_handle);
    println!("Press Ctrl+C to stop.");

    let mut ticker = interval(Duration::from_millis(900));
    let mut tick = 0_u64;
    loop {
        tokio::select! {
            _ = ctrl_c() => break,
            _ = ticker.tick() => {
                tick = tick.saturating_add(1);
                dispatch_demo_tick(&actors, tick);
            }
        }
    }

    let _ = actors.shutdown(Duration::from_secs(2)).await;
    inspect_handle.shutdown().await;
    Ok(())
}

fn print_inspect_banner(handle: &InspectHandle) {
    if let Some(addr) = handle.local_addr() {
        println!(
            "Inspect server listening on http://{addr}  (attach: cargo relega inspect --url http://{addr})"
        );
    } else if let Some(path) = handle.uds_path() {
        println!(
            "Inspect server listening on {}  (attach: cargo relega inspect --uds {})",
            path.display(),
            path.display()
        );
    }
}

fn print_usage() {
    println!(
        "\
Bella Vista Restaurant Bot

Usage:
  BOT_TOKEN=<token> cargo run -p relega-restaurant
  cargo run -p relega-restaurant -- --demo

Inspect environment variables:
  INSPECT_ADDR=127.0.0.1:9091   Loopback bind address (or `off` to disable)
  INSPECT_UDS=/tmp/inspect.sock Optional Unix domain socket path
  INSPECT_TOKEN=<secret>        Optional Bearer auth token
  INSPECT_ALLOW_MUTATIONS=1     Enable live state patching / event injection
  INSPECT_NODE_NAME=bella-vista Node label shown in `cargo relega inspect`"
    );
}
