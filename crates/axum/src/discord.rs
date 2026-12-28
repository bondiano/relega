//! Axum 0.8 adapters for Discord HTTP Interactions and Application Webhook Events.
//!
//! Security boundary enforced before any user handler runs:
//! - Streams request body up to `max_body_bytes`, rejecting oversized payloads with HTTP `413`
//!   before buffering them in memory.
//! - Verifies `X-Signature-Ed25519` and `X-Signature-Timestamp` using `ed25519-dalek` strict
//!   Ed25519 verification over `timestamp || raw_body`.
//! - Rejects any missing, malformed, or invalid signature with HTTP `401 Unauthorized` and a
//!   **zero-byte body** (required by Discord's automated endpoint security checks).
//! - Automatically answers Discord `PING` probes (`{"type":1}` for Interactions, `204 No Content`
//!   for Webhook Events).

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use axum::routing::post;
use ed25519_dalek::{Signature, VerifyingKey};
use http::{HeaderMap, StatusCode, header::CONTENT_TYPE};
use http_body_util::{BodyExt as _, Limited};
use relega_discord_types::webhook_events::WebhookEventPayload;
use serde_json::Value;

/// Default upper limit for incoming Discord HTTP Interaction / Webhook Event payloads (1 MiB).
pub const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;
/// Discord Ed25519 signature header name.
pub const HEADER_SIGNATURE: &str = "x-signature-ed25519";
/// Discord Ed25519 timestamp header name.
pub const HEADER_TIMESTAMP: &str = "x-signature-timestamp";

/// Failure returned when parsing a Discord Ed25519 public key or verifying a request signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscordSignatureError {
    /// Hex public key string is not 64 hex characters or not a valid Ed25519 point.
    InvalidPublicKey,
    /// Required `X-Signature-Ed25519` header is missing or non-ASCII.
    MissingSignatureHeader,
    /// Required `X-Signature-Timestamp` header is missing or non-ASCII.
    MissingTimestampHeader,
    /// `X-Signature-Ed25519` is not 128 valid hex characters (64 bytes).
    MalformedSignature,
    /// Cryptographic Ed25519 verification failed.
    VerificationFailed,
}

impl fmt::Display for DiscordSignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::InvalidPublicKey => "invalid Discord Ed25519 public key",
            Self::MissingSignatureHeader => "missing X-Signature-Ed25519 header",
            Self::MissingTimestampHeader => "missing X-Signature-Timestamp header",
            Self::MalformedSignature => "malformed X-Signature-Ed25519 hex signature",
            Self::VerificationFailed => "Discord Ed25519 signature verification failed",
        };
        f.write_str(msg)
    }
}

impl StdError for DiscordSignatureError {}

/// Validated 32-byte Discord Application Ed25519 public key.
#[derive(Clone)]
pub struct DiscordPublicKey {
    key: VerifyingKey,
}

impl fmt::Debug for DiscordPublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordPublicKey").finish_non_exhaustive()
    }
}

impl DiscordPublicKey {
    /// Parse a 64-character hex Discord public key from the Developer Portal.
    pub fn from_hex(hex_key: &str) -> Result<Self, DiscordSignatureError> {
        let bytes = decode_hex_array::<32>(hex_key.trim())
            .ok_or(DiscordSignatureError::InvalidPublicKey)?;
        Self::from_bytes(&bytes)
    }

    /// Construct from raw 32-byte compressed Ed25519 public key bytes.
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self, DiscordSignatureError> {
        let key =
            VerifyingKey::from_bytes(bytes).map_err(|_| DiscordSignatureError::InvalidPublicKey)?;
        Ok(Self { key })
    }

    /// Verify `signature_hex` over `timestamp.as_bytes() || raw_body`.
    pub fn verify(
        &self,
        signature_hex: &str,
        timestamp: &str,
        raw_body: &[u8],
    ) -> Result<(), DiscordSignatureError> {
        let sig_bytes = decode_hex_array::<64>(signature_hex.trim())
            .ok_or(DiscordSignatureError::MalformedSignature)?;
        let signature = Signature::from_bytes(&sig_bytes);
        let mut msg = Vec::with_capacity(timestamp.len().saturating_add(raw_body.len()));
        msg.extend_from_slice(timestamp.as_bytes());
        msg.extend_from_slice(raw_body);
        self.key
            .verify_strict(&msg, &signature)
            .map_err(|_| DiscordSignatureError::VerificationFailed)
    }
}

/// Verify Discord HTTP Ed25519 headers against `raw_body`.
pub fn verify_discord_signature(
    public_key: &DiscordPublicKey,
    headers: &HeaderMap,
    raw_body: &[u8],
) -> Result<(), DiscordSignatureError> {
    let sig = headers
        .get(HEADER_SIGNATURE)
        .and_then(|v| v.to_str().ok())
        .ok_or(DiscordSignatureError::MissingSignatureHeader)?;
    let ts = headers
        .get(HEADER_TIMESTAMP)
        .and_then(|v| v.to_str().ok())
        .ok_or(DiscordSignatureError::MissingTimestampHeader)?;
    public_key.verify(sig, ts, raw_body)
}

/// Configuration for Discord HTTP Interactions and Application Webhook Events routers.
#[derive(Clone, Debug)]
pub struct DiscordEndpointConfig {
    /// Application Ed25519 public key.
    pub public_key: DiscordPublicKey,
    /// Streaming body limit in bytes (default: 1 MiB). Oversized bodies receive HTTP `413`.
    pub max_body_bytes: usize,
}

impl DiscordEndpointConfig {
    /// Create an endpoint config with default 1 MiB streaming body cap.
    #[must_use]
    pub const fn new(public_key: DiscordPublicKey) -> Self {
        Self {
            public_key,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        }
    }

    /// Override the maximum accepted body size in bytes.
    #[must_use]
    pub const fn with_max_body_bytes(mut self, max_body_bytes: usize) -> Self {
        self.max_body_bytes = max_body_bytes;
        self
    }
}

/// Cryptographically verified Discord HTTP Interaction payload passed to user handlers.
#[derive(Clone, Debug, PartialEq)]
pub struct VerifiedDiscordInteraction {
    /// Raw JSON bytes (already verified against `X-Signature-Ed25519`).
    pub raw_body: Vec<u8>,
    /// Parsed JSON value of the interaction object.
    pub payload: Value,
}

/// Build an Axum [`Router`] serving Discord HTTP Interactions at `path`.
///
/// - Enforces streaming body limit (`413 Payload Too Large`).
/// - Verifies Ed25519 signature (`401 Unauthorized` with empty body on any mismatch).
/// - Automatically replies to `type == 1` (`PING`) with `200 OK` `{"type":1}`.
/// - Invokes `handler` for all other verified interaction payloads and returns its JSON value.
pub fn discord_interactions_router<H, Fut>(
    path: &str,
    config: DiscordEndpointConfig,
    handler: H,
) -> Router
where
    H: Fn(VerifiedDiscordInteraction) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Value> + Send + 'static,
{
    let cfg = Arc::new(config);
    Router::new().route(
        path,
        post(move |req: Request| {
            let cfg = Arc::clone(&cfg);
            let handler = handler.clone();
            async move { handle_interaction_request(req, &cfg, handler).await }
        }),
    )
}

/// Build an Axum [`Router`] serving Discord Application Webhook Events at `path`.
///
/// - Enforces streaming body limit (`413 Payload Too Large`).
/// - Verifies Ed25519 signature (`401 Unauthorized` with empty body on any mismatch).
/// - Automatically replies to `type == 0` (`PING`) with `204 No Content`.
/// - Invokes `handler` for verified `type == 1` (`EVENT`) payloads and returns `204 No Content`.
pub fn discord_webhook_events_router<H, Fut>(
    path: &str,
    config: DiscordEndpointConfig,
    handler: H,
) -> Router
where
    H: Fn(WebhookEventPayload) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let cfg = Arc::new(config);
    Router::new().route(
        path,
        post(move |req: Request| {
            let cfg = Arc::clone(&cfg);
            let handler = handler.clone();
            async move { handle_webhook_event_request(req, &cfg, handler).await }
        }),
    )
}

async fn read_bounded_body(
    req: Request,
    max_bytes: usize,
) -> Result<(HeaderMap, Vec<u8>), StatusCode> {
    let (parts, body) = req.into_parts();
    let limited = Limited::new(body, max_bytes);
    let collected = limited
        .collect()
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    Ok((parts.headers, collected.to_bytes().to_vec()))
}

fn empty_status(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn json_response(status: StatusCode, body: Vec<u8>) -> Response {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap_or_else(|_| empty_status(StatusCode::INTERNAL_SERVER_ERROR))
}

async fn handle_interaction_request<H, Fut>(
    req: Request,
    config: &DiscordEndpointConfig,
    handler: H,
) -> Response
where
    H: Fn(VerifiedDiscordInteraction) -> Fut,
    Fut: Future<Output = Value>,
{
    let (headers, raw_body) = match read_bounded_body(req, config.max_body_bytes).await {
        Ok(pair) => pair,
        Err(status) => return empty_status(status),
    };
    if verify_discord_signature(&config.public_key, &headers, &raw_body).is_err() {
        return empty_status(StatusCode::UNAUTHORIZED);
    }
    let Ok(payload) = serde_json::from_slice::<Value>(&raw_body) else {
        return empty_status(StatusCode::BAD_REQUEST);
    };
    // Discord InteractionType::Ping == 1 -> must answer with InteractionCallbackType::Pong == 1
    if payload.get("type").and_then(Value::as_u64) == Some(1) {
        return json_response(StatusCode::OK, br#"{"type":1}"#.to_vec());
    }
    let reply = handler(VerifiedDiscordInteraction { raw_body, payload }).await;
    match serde_json::to_vec(&reply) {
        Ok(bytes) => json_response(StatusCode::OK, bytes),
        Err(_) => empty_status(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn handle_webhook_event_request<H, Fut>(
    req: Request,
    config: &DiscordEndpointConfig,
    handler: H,
) -> Response
where
    H: Fn(WebhookEventPayload) -> Fut,
    Fut: Future<Output = ()>,
{
    let (headers, raw_body) = match read_bounded_body(req, config.max_body_bytes).await {
        Ok(pair) => pair,
        Err(status) => return empty_status(status),
    };
    if verify_discord_signature(&config.public_key, &headers, &raw_body).is_err() {
        return empty_status(StatusCode::UNAUTHORIZED);
    }
    let Ok(payload) = serde_json::from_slice::<WebhookEventPayload>(&raw_body) else {
        return empty_status(StatusCode::BAD_REQUEST);
    };
    if payload.is_ping() {
        return empty_status(StatusCode::NO_CONTENT);
    }
    handler(payload).await;
    empty_status(StatusCode::NO_CONTENT)
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_array<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let bytes = hex.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let mut out = [0_u8; N];
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = decode_hex_nibble(bytes[idx * 2])?;
        let lo = decode_hex_nibble(bytes[idx * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}
