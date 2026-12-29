//! Embedded Telegram webhook mounted alongside existing Axum routes, a
//! structured JSON `/healthz` probe, and graceful `SIGINT` actor drain.

use std::env;
use std::error::Error;
use std::future::{Future, ready};
use std::net::SocketAddr;
use std::pin::Pin;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use relega::axum::webhook_router;
use relega::bot::{Bot, Change, Context, Program, Provides};
use relega::runtime::{
    AckBoundary, Registry, SecretToken, WebhookConfig, WebhookHandle, WebhookReplyHub,
    WebhookResponder, by_chat_and_sender,
};
use relega::telegram::model::{Message, Update};
use relega::telegram::router::{FromContext, Res, Router as BotRouter, State, Text, text};
use relega::telegram::target::ChatTarget;
use relega_telegram_client::Execute;
use relega_telegram_client::requests::SendMessage;
use tokio::net::TcpListener;
use tokio::signal::ctrl_c;

/// Minimal per-chat session counting handled webhook messages.
#[derive(Clone, Debug, Default)]
pub struct CounterSession {
    /// Total text messages echoed for this session key.
    pub handled: u64,
}

#[derive(Clone)]
struct WebhookDeps<A> {
    responder: WebhookResponder<A>,
}

impl<A> Provides<WebhookResponder<A>> for WebhookDeps<A> {
    fn provide(&self) -> &WebhookResponder<A> {
        &self.responder
    }
}

struct UpdateId(i64);

impl<S, D: Sync> FromContext<S, D, Update> for UpdateId {
    fn from_context(ctx: &Context<'_, S, D, Update>, _update: &Update) -> Self {
        Self(ctx.update.update_id)
    }
}

async fn echo_webhook<A>(
    Text(body): Text,
    State(mut session): State<CounterSession>,
    Res(responder): Res<WebhookResponder<A>>,
    UpdateId(update_id): UpdateId,
    target: Option<ChatTarget>,
) -> Result<Change<CounterSession>, A::Error>
where
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: Send + 'static,
{
    let Some(chat) = target else {
        return Ok(Change::Pass);
    };
    session.handled += 1;
    let _ = responder
        .send_text_fire_and_forget(
            update_id,
            SendMessage::to_target(&chat, format!("echo #{}: {body}", session.handled)),
        )
        .await?;
    Ok(Change::Set(session))
}

/// Build an existing Axum application with its own `/status` endpoint and merged Relega webhook.
///
/// Constructs [`WebhookReplyHub`] before [`Registry::start`] and passes it into
/// [`WebhookConfig::reply_hub`] so handlers bind cleanly without deferred cells.
pub fn build_app<A>(
    api: A,
    config: WebhookConfig,
) -> Result<(Router, WebhookReplyHub, ShutdownFn), Box<dyn Error>>
where
    A: Execute<SendMessage> + Clone + Send + Sync + 'static,
    A::Error: Send + 'static,
{
    let hub = WebhookReplyHub::new();
    let deps = WebhookDeps {
        responder: WebhookResponder::new(api, hub.clone()),
    };
    let echo = BotRouter::new()
        .named("webhook_echo")
        .on(text, echo_webhook);
    let program = Bot::new(deps).plugin(echo);
    let actors = Registry::new(program, CounterSession::default)
        .session_key(by_chat_and_sender)
        .start()?;
    let handle = WebhookHandle::new(actors.clone(), config.reply_hub(hub.clone()))?;
    let app = Router::new()
        .route("/status", get(|| async { "app-ok" }))
        .merge(webhook_router(handle));
    let shutdown: ShutdownFn = Box::new(move |grace: Duration| -> ShutdownFut {
        Box::pin(async move {
            let _ = actors.shutdown(grace).await;
        })
    });
    Ok((app, hub, shutdown))
}

/// Boxed future returned by the graceful shutdown closure from [`build_app`].
pub type ShutdownFut = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Closure returned by [`build_app`] to gracefully drain webhook actors on shutdown.
pub type ShutdownFn = Box<dyn FnOnce(Duration) -> ShutdownFut + Send>;

/// Offline demo API client used when running the example binary without a live Telegram token.
#[derive(Clone, Default)]
struct LocalDemoApi;

impl Execute<SendMessage> for LocalDemoApi {
    type Error = String;

    fn execute(
        &self,
        _request: SendMessage,
    ) -> impl Future<Output = Result<Message, Self::Error>> + Send {
        ready(Err(String::from(
            "offline demo binary has no live Bot API transport configured",
        )))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let bind: SocketAddr = env::var("BIND_ADDR")
        .unwrap_or_else(|_| String::from("127.0.0.1:8080"))
        .parse()?;
    let public_url =
        env::var("WEBHOOK_PUBLIC_URL").unwrap_or_else(|_| String::from("https://bot.example.com"));
    let secret = SecretToken::try_new(
        env::var("WEBHOOK_SECRET").unwrap_or_else(|_| String::from("example-secret-token")),
    )?;

    let config = WebhookConfig::new(public_url, "/telegram/webhook")
        .health_path("/healthz")
        .secret_token(secret)
        .ack_boundary(AckBoundary::InMemory {
            allow_webhook_reply: true,
        });

    let (app, _hub, shutdown) = build_app(LocalDemoApi, config)?;
    let listener = TcpListener::bind(bind).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = ctrl_c().await;
            shutdown(Duration::from_secs(5)).await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use http::{Request, StatusCode};
    use http_body_util::BodyExt as _;
    use relega::runtime::WEBHOOK_SECRET_HEADER;
    use relega_testing::mock::message_client;
    use serde_json::Value;
    use tower::ServiceExt as _;

    use super::*;

    #[tokio::test]
    async fn embeds_webhook_alongside_app_routes() {
        let secret = SecretToken::try_new("top-secret-09").expect("valid secret");
        let config = WebhookConfig::new("https://bot.example.com", "/telegram/webhook")
            .health_path("/healthz")
            .secret_token(secret)
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            });
        let (api, calls) = message_client();
        let (app, _hub, shutdown) = build_app(api, config).expect("build embedded app");

        // 1. Existing app route passes through untouched.
        let res = app
            .clone()
            .oneshot(Request::get("/status").body(Body::empty()).expect("req"))
            .await
            .expect("status response");
        assert_eq!(res.status(), StatusCode::OK);
        let body = res.into_body().collect().await.expect("body").to_bytes();
        assert_eq!(&body[..], b"app-ok");

        // 2. Health probe responds with structured JSON status.
        let health = app
            .clone()
            .oneshot(Request::get("/healthz").body(Body::empty()).expect("req"))
            .await
            .expect("health response");
        assert_eq!(health.status(), StatusCode::OK);
        let health_json: Value =
            serde_json::from_slice(&health.into_body().collect().await.expect("b").to_bytes())
                .expect("json");
        assert_eq!(health_json["status"], "healthy");

        // 3. Valid update triggers fire-and-forget webhook reply in HTTP 200 JSON body!
        let update_json = serde_json::json!({
            "update_id": 9001,
            "message": {
                "message_id": 1,
                "date": 1_700_000_000,
                "chat": { "id": 77, "type": "private" },
                "from": { "id": 77, "is_bot": false, "first_name": "Anya" },
                "text": "hello webhook"
            }
        });
        let resp = app
            .oneshot(
                Request::post("/telegram/webhook")
                    .header(WEBHOOK_SECRET_HEADER, "top-secret-09")
                    .body(Body::from(update_json.to_string()))
                    .expect("req"),
            )
            .await
            .expect("webhook resp");
        assert_eq!(resp.status(), StatusCode::OK);
        let reply: Value =
            serde_json::from_slice(&resp.into_body().collect().await.expect("b").to_bytes())
                .expect("reply json");
        assert_eq!(reply["method"], "sendMessage");
        assert_eq!(reply["chat_id"], 77);
        assert_eq!(reply["text"], "echo #1: hello webhook");
        assert!(calls.is_empty());

        shutdown(Duration::from_secs(1)).await;
    }
}
