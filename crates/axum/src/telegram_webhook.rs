//! Thin Axum 0.8 adapter for Relega's framework-agnostic Telegram webhook core.
//!
//! Mounts `POST {webhook.path()}` and `GET {webhook.health_path()}` (or
//! `POST {base_path}/{bot_id}` for [`multi_bot_webhook_router`]) as an
//! [`axum::Router`] that composes cleanly via [`Router::merge`] with an
//! application's existing routes (passing unmatched endpoints through untouched).
//!
//! Security & streaming guarantees:
//! - Optional Telegram CIDR validation (`149.154.160.0/20`, `91.108.4.0/22`) via
//!   [`WebhookIpFilter`] **never** trusts raw `X-Forwarded-For` headers unless you
//!   supply an explicit [`TrustedProxyIpExtractor`].
//! - Verifies `X-Telegram-Bot-Api-Secret-Token` in constant time **before**
//!   reading a single byte from the incoming HTTP body stream (`401`, zero bytes read).
//! - Streams body frames incrementally and enforces [`WebhookHandle::max_body_bytes`]
//!   even when the request omits `Content-Length` (for example chunked transfer encoding),
//!   stopping immediately with `413 Payload Too Large`.

use std::fmt;
use std::hash::Hash;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Request};
use axum::response::Response;
use axum::routing::{get, post};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use http_body_util::BodyExt as _;
use relega_core::bot::Program;
use relega_telegram_client::model::Update;
use relega_tokio::{
    ActorLifecycle, BotId, Initialize, MultiBotWebhook, WEBHOOK_SECRET_HEADER, WebhookHandle,
    WebhookResponse,
};

/// Official Telegram Bot API webhook IPv4 CIDR `149.154.160.0/20`.
const TELEGRAM_CIDR_1_NET: u32 = u32::from_be_bytes([149, 154, 160, 0]);
const TELEGRAM_CIDR_1_MASK: u32 = !((1_u32 << 12) - 1);

/// Official Telegram Bot API webhook IPv4 CIDR `91.108.4.0/22`.
const TELEGRAM_CIDR_2_NET: u32 = u32::from_be_bytes([91, 108, 4, 0]);
const TELEGRAM_CIDR_2_MASK: u32 = !((1_u32 << 10) - 1);

/// Check whether `ip` belongs to Telegram's official webhook delivery ranges
/// (`149.154.160.0/20` or `91.108.4.0/22`), including IPv4-mapped IPv6 addresses
/// (`::ffff:149.154.160.x`).
#[must_use]
pub const fn is_telegram_webhook_ip(ip: IpAddr) -> bool {
    let v4 = match ip {
        IpAddr::V4(addr) => addr,
        IpAddr::V6(addr) => match addr.to_ipv4_mapped() {
            Some(mapped) => mapped,
            None => return false,
        },
    };
    is_telegram_ipv4(v4)
}

const fn is_telegram_ipv4(ip: Ipv4Addr) -> bool {
    let bits = u32::from_be_bytes(ip.octets());
    ((bits & TELEGRAM_CIDR_1_MASK) == TELEGRAM_CIDR_1_NET)
        || ((bits & TELEGRAM_CIDR_2_MASK) == TELEGRAM_CIDR_2_NET)
}

/// Explicit peer-IP extractor used when running behind a trusted reverse proxy.
///
/// Receives the request headers and optional TCP peer [`SocketAddr`] (from Axum's
/// `ConnectInfo<SocketAddr>`) and returns the verified client [`IpAddr`].
pub type TrustedProxyIpExtractor =
    Arc<dyn Fn(&HeaderMap, Option<SocketAddr>) -> Option<IpAddr> + Send + Sync>;

/// Opt-in source-IP allowlist policy applied before reading webhook request bodies.
#[derive(Clone, Default)]
#[non_exhaustive]
pub enum WebhookIpFilter {
    /// Accept webhook requests from any source IP (relying on `X-Telegram-Bot-Api-Secret-Token`
    /// and/or an external WAF). Default.
    #[default]
    AllowAll,
    /// Require the direct TCP peer IP (`ConnectInfo<SocketAddr>`) to fall inside Telegram's
    /// official webhook CIDRs (`149.154.160.0/20`, `91.108.4.0/22`).
    ///
    /// Rejects requests with `403 Forbidden` when `ConnectInfo<SocketAddr>` is missing or
    /// outside Telegram's ranges. Never trusts `X-Forwarded-For`.
    TelegramDirect,
    /// Extract the client IP using a caller-supplied [`TrustedProxyIpExtractor`] and require
    /// it to fall inside Telegram's official webhook CIDRs (`403 Forbidden` otherwise).
    TelegramTrustedProxy(TrustedProxyIpExtractor),
}

impl fmt::Debug for WebhookIpFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AllowAll => f.write_str("WebhookIpFilter::AllowAll"),
            Self::TelegramDirect => f.write_str("WebhookIpFilter::TelegramDirect"),
            Self::TelegramTrustedProxy(_) => {
                f.write_str("WebhookIpFilter::TelegramTrustedProxy(..)")
            }
        }
    }
}

impl WebhookIpFilter {
    /// Evaluate whether an incoming request's peer/headers satisfy this IP policy.
    #[must_use]
    pub fn allows(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        match self {
            Self::AllowAll => true,
            Self::TelegramDirect => peer.is_some_and(|addr| is_telegram_webhook_ip(addr.ip())),
            Self::TelegramTrustedProxy(extract) => {
                extract(headers, peer).is_some_and(is_telegram_webhook_ip)
            }
        }
    }
}

/// Additional HTTP-adapter options for [`webhook_router_with_config`] and
/// [`multi_bot_webhook_router_with_config`].
#[derive(Clone, Debug, Default)]
pub struct WebhookRouterConfig {
    /// Optional source-IP CIDR policy (defaults to [`WebhookIpFilter::AllowAll`]).
    pub ip_filter: WebhookIpFilter,
}

impl WebhookRouterConfig {
    /// Construct a default configuration ([`WebhookIpFilter::AllowAll`]).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Restrict webhook POSTs to direct TCP peers in Telegram's official CIDR ranges
    /// (`149.154.160.0/20`, `91.108.4.0/22`). Requires Axum `into_make_service_with_connect_info`.
    #[must_use]
    pub fn telegram_ips_direct(mut self) -> Self {
        self.ip_filter = WebhookIpFilter::TelegramDirect;
        self
    }

    /// Restrict webhook POSTs to Telegram's official CIDR ranges using a caller-supplied
    /// trusted-proxy extractor (for example verifying the TCP peer is your load balancer
    /// before reading `X-Real-IP` or the rightmost untrusted `X-Forwarded-For` hop).
    #[must_use]
    pub fn telegram_ips_via_trusted_proxy<F>(mut self, extractor: F) -> Self
    where
        F: Fn(&HeaderMap, Option<SocketAddr>) -> Option<IpAddr> + Send + Sync + 'static,
    {
        self.ip_filter = WebhookIpFilter::TelegramTrustedProxy(Arc::new(extractor));
        self
    }
}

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
pub fn webhook_router<P, I, R, K, S, E, D, L>(
    webhook: WebhookHandle<P, I, R, K, S, E, D, L>,
) -> Router
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    webhook_router_with_config(webhook, WebhookRouterConfig::default())
}

/// Build an [`axum::Router`] serving `webhook` with explicit [`WebhookRouterConfig`]
/// (such as opt-in Telegram CIDR filtering).
pub fn webhook_router_with_config<P, I, R, K, S, E, D, L>(
    webhook: WebhookHandle<P, I, R, K, S, E, D, L>,
    config: WebhookRouterConfig,
) -> Router
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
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
                let cfg = config.clone();
                async move { handle_webhook_request_with_config(handle, req, &cfg).await }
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

/// Process a single raw Axum HTTP [`Request`] against `webhook` using default router config.
pub async fn handle_webhook_request<P, I, R, K, S, E, D, L>(
    webhook: WebhookHandle<P, I, R, K, S, E, D, L>,
    req: Request,
) -> Response
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    handle_webhook_request_with_config(webhook, req, &WebhookRouterConfig::default()).await
}

/// Process a single raw Axum HTTP [`Request`] against `webhook` with explicit
/// [`WebhookRouterConfig`] (optional CIDR allowlist, constant-time secret check,
/// streaming `413` body cap).
pub async fn handle_webhook_request_with_config<P, I, R, K, S, E, D, L>(
    webhook: WebhookHandle<P, I, R, K, S, E, D, L>,
    req: Request,
    config: &WebhookRouterConfig,
) -> Response
where
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<K, S, E> + 'static,
    R: Fn(&Update) -> Option<K> + Send + Sync + 'static,
    L: ActorLifecycle<K, S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
{
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    if !config.ip_filter.allows(req.headers(), peer) {
        webhook.record_http_rejection(403);
        return into_axum_response(WebhookResponse::empty(403));
    }

    // 1. Validate secret token BEFORE touching the body stream (`read_bytes == 0` on 401).
    let secret_header = req
        .headers()
        .get(WEBHOOK_SECRET_HEADER)
        .and_then(|v| v.to_str().ok());
    if !webhook.verify_secret(secret_header) {
        webhook.record_http_rejection(401);
        return into_axum_response(WebhookResponse::empty(401));
    }

    match read_bounded_body(req, webhook.max_body_bytes()).await {
        Ok(collected) => into_axum_response(webhook.handle_body(&collected).await),
        Err(status) => {
            webhook.record_http_rejection(status);
            into_axum_response(WebhookResponse::empty(status))
        }
    }
}

/// Build an [`axum::Router`] serving a [`MultiBotWebhook`] at `POST {base_path}/{bot_id}`
/// and `GET {health_path}`.
pub fn multi_bot_webhook_router<A, P, I, R, K, S, E, D, FK, L>(
    webhook: MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L>,
) -> Router
where
    A: Clone + Send + Sync + 'static,
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<(BotId, K), S, E> + 'static,
    R: Fn(&Update) -> Option<(BotId, K)> + Send + Sync + 'static,
    L: ActorLifecycle<(BotId, K), S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    FK: Fn(&Update) -> Option<K> + Send + Sync + 'static,
{
    multi_bot_webhook_router_with_config(webhook, WebhookRouterConfig::default())
}

/// Build an [`axum::Router`] serving a [`MultiBotWebhook`] at `POST {base_path}/{bot_id}`
/// and `GET {health_path}` with explicit [`WebhookRouterConfig`].
pub fn multi_bot_webhook_router_with_config<A, P, I, R, K, S, E, D, FK, L>(
    webhook: MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L>,
    config: WebhookRouterConfig,
) -> Router
where
    A: Clone + Send + Sync + 'static,
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<(BotId, K), S, E> + 'static,
    R: Fn(&Update) -> Option<(BotId, K)> + Send + Sync + 'static,
    L: ActorLifecycle<(BotId, K), S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    FK: Fn(&Update) -> Option<K> + Send + Sync + 'static,
{
    let post_handle = webhook.clone();
    let route_path = format!("{}/{{bot_id}}", webhook.base_path());
    let health_path = webhook.health_path().to_owned();
    Router::new()
        .route(
            &route_path,
            post(move |Path(raw_bot_id): Path<String>, req: Request| {
                let handle = post_handle.clone();
                let cfg = config.clone();
                async move {
                    let Ok(parsed_id) = raw_bot_id.parse::<i64>() else {
                        handle.record_http_rejection(404);
                        return into_axum_response(WebhookResponse::empty(404));
                    };
                    handle_multi_bot_webhook_request_with_config(
                        handle,
                        BotId(parsed_id),
                        req,
                        &cfg,
                    )
                    .await
                }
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

/// Process a single Axum HTTP [`Request`] for `bot_id` against [`MultiBotWebhook`].
///
/// Enforces optional [`WebhookIpFilter`] (`403`), unknown-bot rejection (`404`),
/// per-bot constant-time secret verification (`401`, zero body bytes read), and
/// streaming body cap (`413`).
pub async fn handle_multi_bot_webhook_request_with_config<A, P, I, R, K, S, E, D, FK, L>(
    webhook: MultiBotWebhook<A, P, I, R, K, S, E, D, FK, L>,
    bot_id: BotId,
    req: Request,
    config: &WebhookRouterConfig,
) -> Response
where
    A: Clone + Send + Sync + 'static,
    P: Program<S, E, D, Update> + 'static,
    I: Initialize<(BotId, K), S, E> + 'static,
    R: Fn(&Update) -> Option<(BotId, K)> + Send + Sync + 'static,
    L: ActorLifecycle<(BotId, K), S, E>,
    K: Clone + Eq + Hash + Send + Sync + 'static,
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    FK: Fn(&Update) -> Option<K> + Send + Sync + 'static,
{
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    if !config.ip_filter.allows(req.headers(), peer) {
        webhook.record_http_rejection(403);
        return into_axum_response(WebhookResponse::empty(403));
    }

    let secret_header = req
        .headers()
        .get(WEBHOOK_SECRET_HEADER)
        .and_then(|v| v.to_str().ok());
    match webhook.verify_secret(bot_id, secret_header) {
        None => {
            webhook.record_http_rejection(404);
            return into_axum_response(WebhookResponse::empty(404));
        }
        Some(false) => {
            webhook.record_http_rejection(401);
            return into_axum_response(WebhookResponse::empty(401));
        }
        Some(true) => {}
    }

    match read_bounded_body(req, webhook.max_body_bytes()).await {
        Ok(collected) => into_axum_response(webhook.handle_body(bot_id, &collected)),
        Err(status) => {
            webhook.record_http_rejection(status);
            into_axum_response(WebhookResponse::empty(status))
        }
    }
}

async fn read_bounded_body(req: Request, max_bytes: usize) -> Result<Vec<u8>, u16> {
    if let Some(content_len) = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        && content_len > max_bytes
    {
        return Err(413);
    }

    let mut body = req.into_body();
    let mut collected = Vec::new();
    while let Some(frame_res) = body.frame().await {
        let Ok(frame) = frame_res else {
            return Err(400);
        };
        if let Ok(chunk) = frame.into_data() {
            if collected.len().saturating_add(chunk.len()) > max_bytes {
                return Err(413);
            }
            collected.extend_from_slice(&chunk);
        }
    }
    Ok(collected)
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

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    #[test]
    fn telegram_webhook_cidr_ranges_match_ipv4_and_ipv4_mapped_ipv6() {
        // 149.154.160.0/20: 149.154.160.0 ..= 149.154.175.255
        assert!(is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            149, 154, 160, 1
        ))));
        assert!(is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            149, 154, 175, 254
        ))));
        assert!(!is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            149, 154, 176, 0
        ))));
        assert!(!is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            149, 154, 159, 255
        ))));

        // 91.108.4.0/22: 91.108.4.0 ..= 91.108.7.255
        assert!(is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            91, 108, 4, 1
        ))));
        assert!(is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            91, 108, 7, 255
        ))));
        assert!(!is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::new(
            91, 108, 8, 0
        ))));

        // IPv4-mapped IPv6 `::ffff:91.108.5.10`
        let mapped = Ipv4Addr::new(91, 108, 5, 10).to_ipv6_mapped();
        assert!(is_telegram_webhook_ip(IpAddr::V6(mapped)));

        // Non-mapped IPv6 and loopback rejected
        assert!(!is_telegram_webhook_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!is_telegram_webhook_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    }
}
