//! Thin Axum 0.8 adapter for Relega's framework-agnostic Telegram webhook core.
//!
//! Mounts `POST {webhook.path()}` and `GET {webhook.health_path()}` as an
//! [`axum::Router`] that composes cleanly via [`Router::merge`] with an
//! application's existing routes (passing unmatched endpoints through untouched).
//!
//! Security & streaming guarantees:
//! - Verifies `X-Telegram-Bot-Api-Secret-Token` in constant time **before**
//!   reading a single byte from the incoming HTTP body stream (`401`, zero bytes read).
//! - Streams body frames incrementally and enforces [`WebhookHandle::max_body_bytes`]
//!   even when the request omits `Content-Length` (for example chunked transfer encoding),
//!   stopping immediately with `413 Payload Too Large`.

use std::hash::Hash;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use axum::routing::{get, post};
use http::{HeaderValue, StatusCode, header};
use http_body_util::BodyExt as _;
use relega_client::model::Update;
use relega_core::bot::Program;
use relega_tokio::{Initialize, WEBHOOK_SECRET_HEADER, WebhookHandle, WebhookResponse};

/// Build an [`axum::Router`] serving the Telegram webhook `POST` route and
/// configurable `GET /healthz` probe from `webhook`.
///
/// Merge the returned router into an existing application [`Router`] so all
/// unrelated paths continue to be handled by the application:
///
/// ```ignore
/// let app = Router::new()
///     .route("/ping", get(|| async { "pong" }))
///     .merge(relega_axum::webhook_router(webhook));
/// ```
pub fn webhook_router<P, I, R, K, S, E, D>(webhook: WebhookHandle<P, I, R, K, S, E, D>) -> Router
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    K: Clone + Eq + Hash + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    let post_handle = webhook.clone();
    let path = webhook.path().to_owned();
    let health_path = webhook.health_path().to_owned();
    Router::new()
        .route(
            &path,
            post(move |req: Request| {
                let handle = post_handle.clone();
                async move { handle_webhook_request(handle, req).await }
            }),
        )
        .route(
            &health_path,
            get(move || {
                let handle = webhook.clone();
                async move { into_axum_response(handle.health().await) }
            }),
        )
}

/// Process a single raw Axum HTTP [`Request`] against `webhook`.
///
/// Validates `X-Telegram-Bot-Api-Secret-Token` in constant time before polling
/// any body frame (`401` on mismatch), rejects oversized bodies both by
/// `Content-Length` header and incrementally while streaming chunks (`413`),
/// and forwards valid payloads to [`WebhookHandle::handle_body`].
///
/// Useful both behind [`webhook_router`] and when embedding directly into a
/// custom Axum handler or Tower service.
pub async fn handle_webhook_request<P, I, R, K, S, E, D>(
    webhook: WebhookHandle<P, I, R, K, S, E, D>,
    req: Request,
) -> Response
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    K: Clone + Eq + Hash + Send + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    // 1. Validate secret token BEFORE touching the body stream (`read_bytes == 0` on 401).
    let secret_header = req
        .headers()
        .get(WEBHOOK_SECRET_HEADER)
        .and_then(|v| v.to_str().ok());
    if !webhook.verify_secret(secret_header) {
        webhook.record_http_rejection(401);
        return into_axum_response(WebhookResponse::empty(401));
    }

    // 2. Reject declared oversized Content-Length before pulling any body frame.
    let max_bytes = webhook.max_body_bytes();
    if let Some(content_len) = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        && content_len > max_bytes
    {
        webhook.record_http_rejection(413);
        return into_axum_response(WebhookResponse::empty(413));
    }

    // 3. Stream frames incrementally so chunked bodies without Content-Length still trigger 413.
    let mut body = req.into_body();
    let mut collected = Vec::new();
    while let Some(frame_res) = body.frame().await {
        let Ok(frame) = frame_res else {
            webhook.record_http_rejection(400);
            return into_axum_response(WebhookResponse::empty(400));
        };
        if let Ok(chunk) = frame.into_data() {
            if collected.len().saturating_add(chunk.len()) > max_bytes {
                webhook.record_http_rejection(413);
                return into_axum_response(WebhookResponse::empty(413));
            }
            collected.extend_from_slice(&chunk);
        }
    }

    into_axum_response(webhook.handle_body(&collected).await)
}

fn into_axum_response(resp: WebhookResponse) -> Response {
    let status = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    if let Some(content_type) = resp.content_type {
        builder = builder.header(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    }
    builder
        .body(Body::from(resp.body))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}
