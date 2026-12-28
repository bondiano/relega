//! Integration tests for Wave 3 Axum features:
//! - Opt-in Telegram CIDR IP filtering (`WebhookIpFilter::TelegramDirect` & `TelegramTrustedProxy`)
//! - `multi_bot_webhook_router` (`POST /telegram/webhook/{bot_id}` with per-bot secrets)

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use http::{Request, StatusCode};
use pretty_assertions::assert_eq;
use relega_axum::{
    WebhookRouterConfig, multi_bot_webhook_router_with_config, webhook_router_with_config,
};
use relega_core::bot::{Bot, Change, Program};
use relega_core::router::{Router, Text, text};
use relega_core::session::by_chat;
use relega_telegram_client::Execute;
use relega_telegram_client::requests::SendMessage;
use relega_testing::factory::Factory;
use relega_testing::mock::{self, MockClient};
use relega_tokio::{
    ActiveBot, BotId, MultiBotWebhook, MultiBotWebhookConfig, Registry, SecretToken,
    WEBHOOK_SECRET_HEADER, WebhookConfig, WebhookHandle, multi_bot_registry,
};
use tower::ServiceExt as _;

#[tokio::test]
async fn telegram_ip_filter_enforces_direct_and_trusted_proxy_and_ignores_spoofed_xff() {
    let actors = Registry::new(Bot::<(), (), _>::new(()), || ())
        .start()
        .expect("start");
    let secret = SecretToken::try_new("test_secret_123").expect("secret");
    let cfg = WebhookConfig::new("https://bot.example.com", "/wh").secret_token(secret.clone());
    let handle = WebhookHandle::new(actors, cfg).expect("webhook handle");

    // Direct mode: requires ConnectInfo<SocketAddr> in Telegram CIDR; ignores X-Forwarded-For!
    let app = webhook_router_with_config(
        handle.clone(),
        WebhookRouterConfig::new().telegram_ips_direct(),
    );
    let body = serde_json::to_vec(&Factory::default().text(1, "hi")).expect("json");

    // 1. Spoofed X-Forwarded-For with non-Telegram TCP peer -> 403 Forbidden!
    let mut req_spoof = Request::builder()
        .method("POST")
        .uri("/wh")
        .header(WEBHOOK_SECRET_HEADER, secret.as_str())
        .header("x-forwarded-for", "149.154.167.200")
        .body(Body::from(body.clone()))
        .expect("req");
    req_spoof
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 5], 12345))));
    let resp_spoof = app.clone().oneshot(req_spoof).await.expect("oneshot");
    assert_eq!(resp_spoof.status(), StatusCode::FORBIDDEN);

    // 2. Missing ConnectInfo -> 403 Forbidden!
    let req_no_peer = Request::builder()
        .method("POST")
        .uri("/wh")
        .header(WEBHOOK_SECRET_HEADER, secret.as_str())
        .body(Body::from(body.clone()))
        .expect("req");
    let resp_no_peer = app.clone().oneshot(req_no_peer).await.expect("oneshot");
    assert_eq!(resp_no_peer.status(), StatusCode::FORBIDDEN);

    // 3. Direct Telegram peer IP (149.154.167.200) -> 200 OK!
    let mut req_ok = Request::builder()
        .method("POST")
        .uri("/wh")
        .header(WEBHOOK_SECRET_HEADER, secret.as_str())
        .body(Body::from(body.clone()))
        .expect("req");
    req_ok
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([149, 154, 167, 200], 443))));
    let resp_ok = app.oneshot(req_ok).await.expect("oneshot");
    assert_eq!(resp_ok.status(), StatusCode::OK);

    // 4. Trusted proxy extractor verifying peer == 127.0.0.1 before reading X-Real-IP.
    let proxy_cfg = WebhookRouterConfig::new().telegram_ips_via_trusted_proxy(|headers, peer| {
        if peer.map(|p| p.ip()) != Some(IpAddr::V4(Ipv4Addr::LOCALHOST)) {
            return None;
        }
        headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<IpAddr>().ok())
    });
    let proxy_app = webhook_router_with_config(handle, proxy_cfg);
    let mut req_proxy = Request::builder()
        .method("POST")
        .uri("/wh")
        .header(WEBHOOK_SECRET_HEADER, secret.as_str())
        .header("x-real-ip", "91.108.5.12")
        .body(Body::from(body))
        .expect("req");
    req_proxy
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8080))));
    let resp_proxy = proxy_app.oneshot(req_proxy).await.expect("oneshot");
    assert_eq!(resp_proxy.status(), StatusCode::OK);
}

#[tokio::test]
async fn multi_bot_webhook_router_dispatches_per_bot_id_with_secret_isolation() {
    let (client_1, calls_1) = mock::interactive_client();
    let (client_2, calls_2) = mock::interactive_client();
    let handled = Arc::new(AtomicUsize::new(0));
    let handled_hook = Arc::clone(&handled);

    let router =
        Router::<(), String, ()>::new().on(text(), move |msg: Text, bot: ActiveBot<MockClient>| {
            let handled = Arc::clone(&handled_hook);
            async move {
                let _ = bot
                    .execute(SendMessage::new(7, format!("b{}:{}", bot.bot_id(), msg.0)))
                    .await
                    .map_err(|e| e.to_string())?;
                handled.fetch_add(1, Ordering::SeqCst);
                Ok(Change::Handled)
            }
        });
    let actors = multi_bot_registry(Bot::new(()).plugin(router), || ())
        .start()
        .expect("start");
    let wh = MultiBotWebhook::new(
        actors.clone(),
        by_chat,
        MultiBotWebhookConfig::new("/tg/bots"),
    )
    .expect("multi webhook");
    let sec1 = SecretToken::try_new("bot1_secret").expect("sec1");
    let sec2 = SecretToken::try_new("bot2_secret").expect("sec2");
    wh.add_bot(BotId(11), client_1, sec1.clone(), None);
    wh.add_bot(BotId(22), client_2, sec2.clone(), None);

    let app = multi_bot_webhook_router_with_config(wh, WebhookRouterConfig::default());
    let payload = serde_json::to_vec(&Factory::default().text(1, "ping")).expect("json");

    // Unknown bot -> 404
    let r404 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/tg/bots/999")
                .header(WEBHOOK_SECRET_HEADER, sec1.as_str())
                .body(Body::from(payload.clone()))
                .expect("req"),
        )
        .await
        .expect("oneshot");
    assert_eq!(r404.status(), StatusCode::NOT_FOUND);

    // Bot 11 called with Bot 22's secret -> 401
    let r401 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/tg/bots/11")
                .header(WEBHOOK_SECRET_HEADER, sec2.as_str())
                .body(Body::from(payload.clone()))
                .expect("req"),
        )
        .await
        .expect("oneshot");
    assert_eq!(r401.status(), StatusCode::UNAUTHORIZED);

    // Valid requests to Bot 11 and Bot 22 -> 200
    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/tg/bots/11")
                .header(WEBHOOK_SECRET_HEADER, sec1.as_str())
                .body(Body::from(payload.clone()))
                .expect("req"),
        )
        .await
        .expect("oneshot");
    assert_eq!(r1.status(), StatusCode::OK);

    let r2 = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/tg/bots/22")
                .header(WEBHOOK_SECRET_HEADER, sec2.as_str())
                .body(Body::from(payload))
                .expect("req"),
        )
        .await
        .expect("oneshot");
    assert_eq!(r2.status(), StatusCode::OK);

    assert!(actors.shutdown(Duration::from_secs(2)).await);
    assert_eq!(handled.load(Ordering::SeqCst), 2);
    assert_eq!(calls_1.snapshot()[0].body["text"], "b11:ping");
    assert_eq!(calls_2.snapshot()[0].body["text"], "b22:ping");
}
