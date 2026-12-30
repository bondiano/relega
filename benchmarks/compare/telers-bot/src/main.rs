use std::borrow::Cow;
use std::env;
use std::error::Error;
use std::net::SocketAddr;

use telers::client::Reqwest;
use telers::client::telegram::{APIServer, BareFilesPathWrapper};
use telers::methods::{AnswerCallbackQuery, SendMessage};
use telers::prelude::*;
use telers::types::{CallbackQuery, Message};
use telers::webhooks::axum::{UpdatesHandler, get_updates_router};
use tokio::net::TcpListener;

async fn on_message(bot: Bot, msg: Message) -> HandlerResult<()> {
    let _ = bot.send(SendMessage::new("pong").chat_id(msg.chat().id())).await?;
    Ok(())
}

async fn on_callback(bot: Bot, cb: CallbackQuery) -> HandlerResult<()> {
    let _ = bot.send(AnswerCallbackQuery::new(cb.id)).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN").unwrap_or_else(|_| String::from("123456:relega_bench_token"));
    let api_base = env::var("API_BASE_URL")
        .unwrap_or_else(|_| String::from("http://127.0.0.1:8081"))
        .trim_end_matches('/')
        .to_owned();
    let mode = env::var("MODE").unwrap_or_else(|_| String::from("webhook"));
    let secret =
        env::var("WEBHOOK_SECRET").unwrap_or_else(|_| String::from("relega-bench-secret-token"));
    let listen: SocketAddr = env::var("WEBHOOK_LISTEN")
        .unwrap_or_else(|_| String::from("127.0.0.1:8093"))
        .parse()?;

    let api_server = APIServer::new(
        &format!("{api_base}/bot{{token}}/{{method_name}}"),
        &format!("{api_base}/file/bot{{token}}/{{path}}"),
        true,
        BareFilesPathWrapper,
    );
    let session = Reqwest::default().with_api_server(Cow::Owned(api_server));
    let bot = Bot::with_client(token, session);

    let router = Router::new("bench")
        .on_message(|obs| obs.register(Handler::new(on_message)))
        .on_callback_query(|obs| obs.register(Handler::new(on_callback)));

    if mode == "polling" {
        Dispatcher::from_router(bot, router).run_polling().await?;
    } else {
        let dispatcher = Dispatcher::from_router(bot.clone(), router);
        let handler = UpdatesHandler::new(bot, dispatcher).secret_token(secret);
        let app = axum::Router::new().route("/webhook", get_updates_router(handler));
        let listener = TcpListener::bind(listen).await?;
        axum::serve(listener, app).await?;
    }
    Ok(())
}
