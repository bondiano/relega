//! Runnable entry point for the Omni-Channel Relega example (Telegram + Discord + Web over SQLite).

use std::env;
use std::error::Error;
use std::sync::Arc;

use relega_omni::OmniRuntime;
use relega_omnichannel_example::{SupportDeskActor, web_router};
use relega_sqlite::SqliteStore;
use tokio::net::TcpListener;
use tracing::info;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let db_path = env::var("OMNI_DB_PATH").unwrap_or_else(|_| String::from("omnichannel.db"));
    let bind_addr = env::var("OMNI_BIND_ADDR").unwrap_or_else(|_| String::from("127.0.0.1:8088"));

    let store = SqliteStore::open(&db_path)?;
    let runtime = Arc::new(OmniRuntime::new(SupportDeskActor, store));
    let app = web_router(runtime);

    let listener = TcpListener::bind(&bind_addr).await?;
    info!(%bind_addr, %db_path, "Omni-Channel Relega SupportDesk listening");
    axum::serve(listener, app).await?;
    Ok(())
}
