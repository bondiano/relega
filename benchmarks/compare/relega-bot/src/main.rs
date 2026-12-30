use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::time::Duration;

use relega_axum::webhook_router;
use relega_core::bot::{Bot, Change, Program, Provides};
use relega_core::router::{Command, Res, Router as BotRouter, Text, callback_prefix, command, text};
use relega_telegram_client::model::CallbackQuery;
use relega_telegram_client::requests::{AnswerCallbackQuery, SendMessage};
use relega_telegram_client::{Client, ClientError, Execute};
use relega_telegram_reqwest::{ReqwestTransport, Telegram, TransportError};
use relega_telegram_types::target::ChatTarget;
use relega_tokio::{AckBoundary, Polling, Registry, SecretToken, WebhookConfig, WebhookHandle};
use tokio::net::TcpListener;
use tokio::signal::ctrl_c;

#[derive(Clone)]
struct Deps {
    api: Telegram,
}

impl Provides<Telegram> for Deps {
    fn provide(&self) -> &Telegram {
        &self.api
    }
}

async fn on_cmd(
    _cmd: Command,
    Res(api): Res<Telegram>,
    target: Option<ChatTarget>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let _ = api.execute(SendMessage::to_target(&chat, "pong")).await?;
    Ok(Change::Handled)
}

async fn on_text(
    _text: Text,
    Res(api): Res<Telegram>,
    target: Option<ChatTarget>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    let _ = api.execute(SendMessage::to_target(&chat, "pong")).await?;
    Ok(Change::Handled)
}

async fn on_callback(
    cb: CallbackQuery,
    Res(api): Res<Telegram>,
) -> Result<Change<()>, ClientError<TransportError>> {
    let _ = api.execute(AnswerCallbackQuery::new(cb.id)).await?;
    Ok(Change::Handled)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN").unwrap_or_else(|_| String::from("123456:relega_bench_token"));
    let api_base =
        env::var("API_BASE_URL").unwrap_or_else(|_| String::from("http://127.0.0.1:8081"));
    let mode = env::var("MODE").unwrap_or_else(|_| String::from("webhook"));
    let secret =
        env::var("WEBHOOK_SECRET").unwrap_or_else(|_| String::from("relega-bench-secret-token"));
    let listen: SocketAddr = env::var("WEBHOOK_LISTEN")
        .unwrap_or_else(|_| String::from("127.0.0.1:8091"))
        .parse()?;

    let transport = ReqwestTransport::builder(token)
        .base_url(api_base)
        .timeout(Duration::from_secs(10))
        .build()?;
    let api: Telegram = Client::new(transport);

    let router = BotRouter::new()
        .on(command("ping"), on_cmd)
        .on(text(), on_text)
        .on(callback_prefix("act:"), on_callback);
    let program = Bot::new(Deps { api: api.clone() }).plugin(router);
    let actors = Registry::new(program, || ())
        .max_actors(2_048)
        .max_in_flight(512)
        .mailbox_capacity(256)
        .start()?;

    if mode == "polling" {
        let mut polling = Polling::new(api, actors).timeout(1).start()?;
        ctrl_c().await?;
        polling.stop();
        let _ = polling.wait().await;
    } else {
        let config = WebhookConfig::new("https://bench.local", "/webhook")
            .secret_token(SecretToken::try_new(secret)?)
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: false,
            });
        let handle = WebhookHandle::new(actors.clone(), config)?;
        let app = webhook_router(handle);
        let listener = TcpListener::bind(listen).await?;
        axum::serve(listener, app).await?;
    }
    Ok(())
}
