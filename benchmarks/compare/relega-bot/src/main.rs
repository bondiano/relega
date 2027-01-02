use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use relega_axum::webhook_router;
use relega_core::bot::{Bot, Change, Context, Plugin, Program as _, Provides};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{
    Command, Res, Router as BotRouter, Text, callback_prefix, command, text,
};
use relega_sqlite::{AsyncSqliteDurableHost, GroupCommitConfig};
use relega_storage::{AdmitOutcome, AdmitRequest, DurableError, DurableHost as _, SystemClock};
use relega_telegram_client::model::{CallbackQuery, MaybeInaccessibleMessage, Update};
use relega_telegram_client::requests::{AnswerCallbackQuery, SendMessage};
use relega_telegram_client::{Client, ClientError, Execute};
use relega_telegram_reqwest::{ReqwestTransport, Telegram, TransportError};
use relega_telegram_types::target::ChatTarget;
use relega_tokio::{
    AckBoundary, DurableIngress, IngressAdmission, IngressFuture, Polling, PollingAckMode,
    Registry, SecretToken, WebhookConfig, WebhookHandle,
};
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

struct SqlitePollingIngress {
    host: Arc<AsyncSqliteDurableHost<SystemClock>>,
    stream: String,
}

impl DurableIngress for SqlitePollingIngress {
    fn admit<'a>(
        &'a self,
        update: &'a Update,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            let payload = serde_json::to_vec(update).map_err(|e| e.to_string())?;
            let chat_id = update
                .message
                .as_ref()
                .map(|m| m.chat.id)
                .or_else(|| {
                    update
                        .callback_query
                        .as_ref()
                        .and_then(|c| c.message.as_deref())
                        .map(|m| match m {
                            MaybeInaccessibleMessage::Message(msg) => msg.chat.id,
                            MaybeInaccessibleMessage::Inaccessible(msg) => msg.chat.id,
                            _ => 0,
                        })
                })
                .unwrap_or(0);
            match self
                .host
                .admit(&AdmitRequest {
                    address: format!("tg:bench:{chat_id}"),
                    receipt_key: format!("tg:bench:{}", update.update_id),
                    codec: String::from("telegram/update/v1"),
                    payload,
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: Some(update.update_id),
                    source_stream: Some(self.stream.clone()),
                    inbox_capacity: 512,
                })
                .await
            {
                Ok(AdmitOutcome::Accepted { .. }) => Ok(IngressAdmission::Accepted),
                Ok(AdmitOutcome::Duplicate { .. }) => Ok(IngressAdmission::Duplicate),
                Err(DurableError::InboxFull) => Ok(IngressAdmission::Full),
                Err(err) => Err(err.to_string()),
            }
        })
    }

    fn confirm_offset(&self, next_offset: i64) -> IngressFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.host
                .confirm_source_offset(&self.stream, next_offset)
                .await
                .map_err(|e| e.to_string())
        })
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

struct ManualBenchPlugin;

impl Plugin<(), ClientError<TransportError>, Deps> for ManualBenchPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, (), Deps>,
    ) -> Result<Change<()>, ClientError<TransportError>> {
        let api: &Telegram = ctx.deps.provide();
        if let Some(cb) = ctx.update.callback_query.as_deref() {
            if cb.data.as_deref().is_some_and(|d| d.starts_with("act:")) {
                let _ = api.execute(AnswerCallbackQuery::new(cb.id.clone())).await?;
                return Ok(Change::Handled);
            }
            return Ok(Change::Pass);
        }
        if let Some(msg) = ctx.update.message.as_deref()
            && msg.text.is_some()
        {
            let target = ChatTarget::new(msg.chat.id);
            let _ = api.execute(SendMessage::to_target(&target, "pong")).await?;
            return Ok(Change::Handled);
        }
        Ok(Change::Pass)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = env::var("BOT_TOKEN").unwrap_or_else(|_| String::from("123456:relega_bench_token"));
    let api_base =
        env::var("API_BASE_URL").unwrap_or_else(|_| String::from("http://127.0.0.1:8081"));
    let mode = env::var("MODE").unwrap_or_else(|_| String::from("webhook"));
    let routing_style = env::var("ROUTING_STYLE").unwrap_or_else(|_| String::from("declarative"));
    let secret =
        env::var("WEBHOOK_SECRET").unwrap_or_else(|_| String::from("relega-bench-secret-token"));
    let listen: SocketAddr = env::var("WEBHOOK_LISTEN")
        .unwrap_or_else(|_| String::from("127.0.0.1:8091"))
        .parse()?;
    let max_in_flight: usize = env::var("POLLING_MAX_IN_FLIGHT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(512);

    let transport = ReqwestTransport::builder(token)
        .base_url(api_base)
        .timeout(Duration::from_secs(10))
        .build()?;
    let api: Telegram = Client::new(transport);

    if routing_style == "manual" {
        run_server(mode, api, ManualBenchPlugin, secret, listen, max_in_flight).await
    } else {
        let router = BotRouter::new()
            .on(command("ping"), on_cmd)
            .on(text(), on_text)
            .on(callback_prefix("act:"), on_callback);
        run_server(mode, api, router, secret, listen, max_in_flight).await
    }
}

async fn run_server<P>(
    mode: String,
    api: Telegram,
    plugin: P,
    secret: String,
    listen: SocketAddr,
    max_in_flight: usize,
) -> Result<(), Box<dyn Error>>
where
    P: Plugin<(), ClientError<TransportError>, Deps> + Send + Sync + 'static,
{
    let program = Bot::new(Deps { api: api.clone() }).plugin(plugin);
    let actors = Registry::new(program, || ())
        .max_actors(2_048)
        .max_in_flight(max_in_flight)
        .mailbox_capacity(256)
        .start()?;
    match mode.as_str() {
        "polling" => {
            let mut polling = Polling::new(api, actors)
                .timeout(1)
                .ack_mode(PollingAckMode::OnCompleteBarrier)
                .start()?;
            ctrl_c().await?;
            polling.stop();
            let _ = polling.wait().await;
        }
        "polling-inmemory-pipelined" => {
            let mut polling = Polling::new(api, actors)
                .timeout(1)
                .ack_mode(PollingAckMode::InMemoryPipelined { max_in_flight })
                .start()?;
            ctrl_c().await?;
            polling.stop();
            let _ = polling.wait().await;
        }
        "polling-durable-pipelined" => {
            let db_path: PathBuf = env::var("POLLING_SQLITE_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|_| {
                    env::temp_dir().join(format!("relega-bench-polling-{}.db", std::process::id()))
                });
            let _ = std::fs::remove_file(&db_path);
            let host = Arc::new(AsyncSqliteDurableHost::open_with_config(
                &db_path,
                GroupCommitConfig::new().with_max_batch(64),
            )?);
            let ingress = SqlitePollingIngress {
                host,
                stream: String::from("bench:polling"),
            };
            let mut polling = Polling::new(api, actors)
                .timeout(1)
                .durable_ingress(ingress)
                .ack_mode(PollingAckMode::DurablePipelined { max_in_flight })
                .start()?;
            ctrl_c().await?;
            polling.stop();
            let _ = polling.wait().await;
            let _ = std::fs::remove_file(&db_path);
        }
        _ => {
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
    }
    Ok(())
}
