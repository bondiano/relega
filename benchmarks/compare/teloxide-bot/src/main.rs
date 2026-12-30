use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use teloxide::prelude::*;
use teloxide::types::{Update, UpdateKind};
use tokio::net::TcpListener;
use url::Url;

async fn handle_update(bot: Bot, update: Update) {
    if let UpdateKind::Message(msg) = update.kind {
        let _ = bot.send_message(msg.chat.id, "pong").await;
    } else if let UpdateKind::CallbackQuery(q) = update.kind {
        let _ = bot.answer_callback_query(q.id).await;
    }
}

async fn webhook_handler(
    State(bot): State<Arc<Bot>>,
    Json(update): Json<Update>,
) -> StatusCode {
    let b = (*bot).clone();
    tokio::spawn(async move {
        handle_update(b, update).await;
    });
    StatusCode::OK
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN").unwrap_or_else(|_| String::from("123456:relega_bench_token"));
    let api_base = env::var("API_BASE_URL").unwrap_or_else(|_| String::from("http://127.0.0.1:8081"));
    let mode = env::var("MODE").unwrap_or_else(|_| String::from("webhook"));
    let listen: SocketAddr = env::var("WEBHOOK_LISTEN")
        .unwrap_or_else(|_| String::from("127.0.0.1:8092"))
        .parse()?;

    let bot = Bot::new(token).set_api_url(Url::parse(&api_base)?);

    if mode == "polling" {
        let handler = dptree::endpoint(|bot: Bot, update: Update| async move {
            handle_update(bot, update).await;
            Ok::<(), std::convert::Infallible>(())
        });
        Dispatcher::builder(bot, handler)
            .enable_ctrlc_handler()
            .build()
            .dispatch()
            .await;
    } else {
        let app = Router::new()
            .route("/webhook", post(webhook_handler))
            .with_state(Arc::new(bot));
        let listener = TcpListener::bind(listen).await?;
        axum::serve(listener, app).await?;
    }
    Ok(())
}
