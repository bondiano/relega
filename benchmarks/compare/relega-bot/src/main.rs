use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use relega_axum::{WebhookConfig, webhook_router};
use relega_core::bot::{Bot, Change};
use relega_core::router::{CallbackData, Ctx, Router, Text, callback_query, text_message};
use relega_telegram_client::{AnswerCallbackQuery, SendMessage};
use relega_telegram_reqwest::telegram_with_base_url;
use relega_tokio::{Polling, PollingConfig, Registry, RegistryConfig};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct Session;

fn build_router() -> Router<Session, relega_telegram_client::Error<relega_telegram_reqwest::Error>, relega_telegram_reqwest::Telegram> {
    Router::new()
        .on(text_message(), |Text(_t), ctx: Ctx<relega_telegram_reqwest::Telegram>| async move {
            if let Some(chat_id) = ctx.chat_id() {
                let _ = ctx.api().execute(SendMessage::new(chat_id, "pong")).await?;
            }
            Ok(Change::Handled)
        })
        .on(callback_query(), |_cb: CallbackData, ctx: Ctx<relega_telegram_reqwest::Telegram>| async move {
            if let Some(cb) = ctx.update().callback_query() {
                let _ = ctx.api().execute(AnswerCallbackQuery::new(cb.id.clone())).await?;
            }
            Ok(Change::Handled)
        })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN").unwrap_or_else(|_| String::from("123456:relega_bench_token"));
    let api_base = env::var("API_BASE_URL").unwrap_or_else(|_| String::from("http://127.0.0.1:8081"));
    let mode = env::var("MODE").unwrap_or_else(|_| String::from("webhook"));
    let listen: SocketAddr = env::var("WEBHOOK_LISTEN")
        .unwrap_or_else(|_| String::from("127.0.0.1:8091"))
        .parse()?;

    let api = telegram_with_base_url(api_base, token)?;
    let bot = Bot::new(api.clone()).with_router(build_router());
    let registry = Arc::new(Registry::with_config(
        bot,
        RegistryConfig::default().with_mailbox_capacity(256),
    ));

    if mode == "polling" {
        let mut polling = Polling::with_config(
            api,
            PollingConfig::default()
                .with_timeout(1)
                .with_limit(100)
                .with_idle_backoff(Duration::from_millis(1)),
        );
        polling.run_registry(Arc::clone(&registry)).await?;
    } else {
        let app = webhook_router(
            registry,
            WebhookConfig::default().with_path("/webhook"),
        );
        let listener = TcpListener::bind(listen).await?;
        axum::serve(listener, app).await?;
    }
    Ok(())
}
