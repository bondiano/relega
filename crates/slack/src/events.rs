//! Slack HTTP Events API, Interactions, and Slash Commands verification + Axum routers.
//!
//! Enforces constant-time `X-Slack-Signature` (`v0=<hmac-sha256>`) verification and
//! `X-Slack-Request-Timestamp` replay-window protection (default 5 minutes).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;
use thiserror::Error;

use crate::types::{
    SlackEventsEnvelope, SlackInteractionPayload, SlackSigningSecret, SlackSlashCommand,
};

type HmacSha256 = Hmac<Sha256>;

/// Slack signature header (`v0=<hex>`).
pub const SLACK_SIGNATURE_HEADER: &str = "x-slack-signature";
/// Slack Unix timestamp header preventing replay attacks.
pub const SLACK_TIMESTAMP_HEADER: &str = "x-slack-request-timestamp";
/// Default maximum allowed request clock skew / replay window (5 minutes).
pub const DEFAULT_MAX_TIMESTAMP_SKEW: Duration = Duration::from_secs(300);

/// Signature verification error for inbound Slack webhooks.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SlackSignatureError {
    /// Required signature or timestamp header was missing or non-ASCII.
    #[error("missing Slack signature or timestamp header")]
    MissingHeaders,
    /// `X-Slack-Request-Timestamp` was not a valid Unix timestamp.
    #[error("invalid Slack request timestamp")]
    InvalidTimestamp,
    /// Timestamp fell outside the configured replay window.
    #[error("stale Slack request timestamp (skew {skew_secs}s > {max_secs}s)")]
    StaleTimestamp {
        /// Observed absolute skew in seconds.
        skew_secs: u64,
        /// Configured ceiling.
        max_secs: u64,
    },
    /// Signature did not start with `v0=` or did not decode as 32-byte hex.
    #[error("malformed Slack signature header")]
    MalformedSignature,
    /// Constant-time HMAC-SHA256 verification failed.
    #[error("Slack HMAC-SHA256 signature mismatch")]
    Mismatch,
}

/// Compute the canonical Slack `v0=<lowercase-hex>` signature for `(timestamp, raw_body)`.
#[must_use]
pub fn compute_slack_signature(
    secret: &SlackSigningSecret,
    timestamp: i64,
    raw_body: &[u8],
) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.expose_bytes()).expect("HMAC accepts any key size");
    mac.update(b"v0:");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b":");
    mac.update(raw_body);
    let tag = mac.finalize().into_bytes();
    let mut out = String::with_capacity(3 + tag.len() * 2);
    out.push_str("v0=");
    for b in tag {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    out
}

/// Verify `X-Slack-Signature` and `X-Slack-Request-Timestamp` in constant time against `now_unix`.
///
/// # Errors
/// Returns [`SlackSignatureError`] on missing/malformed headers, replay skew, or HMAC mismatch.
pub fn verify_slack_signature(
    secret: &SlackSigningSecret,
    timestamp_header: Option<&str>,
    signature_header: Option<&str>,
    raw_body: &[u8],
    now_unix: i64,
    max_skew: Duration,
) -> Result<(), SlackSignatureError> {
    let ts_raw = timestamp_header.ok_or(SlackSignatureError::MissingHeaders)?;
    let sig_raw = signature_header.ok_or(SlackSignatureError::MissingHeaders)?;
    let ts: i64 = ts_raw
        .trim()
        .parse()
        .map_err(|_| SlackSignatureError::InvalidTimestamp)?;
    let skew_secs = now_unix.abs_diff(ts);
    if skew_secs > max_skew.as_secs() {
        return Err(SlackSignatureError::StaleTimestamp {
            skew_secs,
            max_secs: max_skew.as_secs(),
        });
    }
    let hex_part = sig_raw
        .trim()
        .strip_prefix("v0=")
        .ok_or(SlackSignatureError::MalformedSignature)?;
    let provided = decode_hex_32(hex_part).ok_or(SlackSignatureError::MalformedSignature)?;

    let mut mac =
        HmacSha256::new_from_slice(secret.expose_bytes()).expect("HMAC accepts any key size");
    mac.update(b"v0:");
    mac.update(ts_raw.trim().as_bytes());
    mac.update(b":");
    mac.update(raw_body);
    let expected = mac.finalize().into_bytes();
    if bool::from(expected.as_slice().ct_eq(&provided)) {
        Ok(())
    } else {
        Err(SlackSignatureError::Mismatch)
    }
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0_u8; 32];
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[idx * 2])?;
        let lo = hex_nibble(bytes[idx * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Configuration for Slack Events API / Interactions Axum routers.
#[derive(Clone, Debug)]
pub struct SlackWebhookConfig {
    /// Signing secret used for constant-time HMAC-SHA256 verification.
    pub signing_secret: SlackSigningSecret,
    /// Maximum allowed clock skew for replay protection (default: 300s).
    pub max_timestamp_skew: Duration,
}

impl SlackWebhookConfig {
    /// Create a webhook verification config with default 5-minute replay window.
    #[must_use]
    pub const fn new(signing_secret: SlackSigningSecret) -> Self {
        Self {
            signing_secret,
            max_timestamp_skew: DEFAULT_MAX_TIMESTAMP_SKEW,
        }
    }
}

/// Normalized inbound Slack HTTP webhook dispatch passed to application callbacks.
#[derive(Clone, Debug, PartialEq)]
pub enum SlackWebhookDispatch {
    /// Verified Slack Events API callback (`event_callback`).
    Event {
        /// Parsed envelope.
        envelope: SlackEventsEnvelope,
        /// Raw JSON payload.
        raw: Value,
    },
    /// Verified Slack Block Kit / Modal interactive callback (`payload=<json>`).
    Interaction {
        /// Parsed interaction payload.
        payload: SlackInteractionPayload,
        /// Raw JSON payload.
        raw: Value,
    },
    /// Verified Slack Slash Command form submission (`/cmd ...`).
    SlashCommand {
        /// Parsed slash command.
        command: SlackSlashCommand,
        /// Raw form fields as JSON object.
        raw: Value,
    },
}

type DispatchHandler = Arc<
    dyn Fn(SlackWebhookDispatch) -> Pin<Box<dyn Future<Output = Option<Value>> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone)]
struct WebhookState {
    config: SlackWebhookConfig,
    handler: DispatchHandler,
}

/// Build an Axum [`Router`] serving Slack Events API (`events_path`), Interactions
/// (`interactions_path`), and Slash Commands (`commands_path`) with constant-time
/// HMAC-SHA256 signature verification and automatic `url_verification` challenge replies.
pub fn slack_webhook_router<F, Fut>(
    events_path: &str,
    interactions_path: &str,
    commands_path: &str,
    config: SlackWebhookConfig,
    handler: F,
) -> Router
where
    F: Fn(SlackWebhookDispatch) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Option<Value>> + Send + 'static,
{
    let state = WebhookState {
        config,
        handler: Arc::new(move |dispatch| Box::pin(handler(dispatch))),
    };
    Router::new()
        .route(events_path, post(handle_events))
        .route(interactions_path, post(handle_interaction))
        .route(commands_path, post(handle_slash_command))
        .with_state(state)
}

fn verify_headers(
    config: &SlackWebhookConfig,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(), Response> {
    let ts = headers
        .get(SLACK_TIMESTAMP_HEADER)
        .and_then(|v| v.to_str().ok());
    let sig = headers
        .get(SLACK_SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok());
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_i64, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    verify_slack_signature(
        &config.signing_secret,
        ts,
        sig,
        body,
        now_unix,
        config.max_timestamp_skew,
    )
    .map_err(|err| (StatusCode::UNAUTHORIZED, err.to_string()).into_response())
}

async fn handle_events(
    State(state): State<WebhookState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = verify_headers(&state.config, &headers, &body) {
        return resp;
    }
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    let envelope: SlackEventsEnvelope = match serde_json::from_value(raw.clone()) {
        Ok(e) => e,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid envelope: {err}")).into_response();
        }
    };
    if let SlackEventsEnvelope::UrlVerification { challenge } = envelope {
        return (StatusCode::OK, Json(json!({ "challenge": challenge }))).into_response();
    }
    let maybe_reply = (state.handler)(SlackWebhookDispatch::Event { envelope, raw }).await;
    if let Some(reply) = maybe_reply {
        (StatusCode::OK, Json(reply)).into_response()
    } else {
        StatusCode::OK.into_response()
    }
}

async fn handle_interaction(
    State(state): State<WebhookState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = verify_headers(&state.config, &headers, &body) {
        return resp;
    }
    let form = parse_form_urlencoded(&body);
    let Some(payload_str) = form.get("payload") else {
        return (StatusCode::BAD_REQUEST, "missing `payload` form field").into_response();
    };
    let raw: Value = match serde_json::from_str(payload_str) {
        Ok(v) => v,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("invalid interaction json: {err}"),
            )
                .into_response();
        }
    };
    let payload: SlackInteractionPayload = match serde_json::from_value(raw.clone()) {
        Ok(p) => p,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("invalid interaction payload: {err}"),
            )
                .into_response();
        }
    };
    let maybe_reply = (state.handler)(SlackWebhookDispatch::Interaction { payload, raw }).await;
    if let Some(reply) = maybe_reply {
        (StatusCode::OK, Json(reply)).into_response()
    } else {
        StatusCode::OK.into_response()
    }
}

async fn handle_slash_command(
    State(state): State<WebhookState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = verify_headers(&state.config, &headers, &body) {
        return resp;
    }
    let form = parse_form_urlencoded(&body);
    let raw = serde_json::to_value(&form).unwrap_or(Value::Null);
    let command: SlackSlashCommand = match serde_json::from_value(raw.clone()) {
        Ok(c) => c,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("invalid slash command form: {err}"),
            )
                .into_response();
        }
    };
    let maybe_reply = (state.handler)(SlackWebhookDispatch::SlashCommand { command, raw }).await;
    if let Some(reply) = maybe_reply {
        (StatusCode::OK, Json(reply)).into_response()
    } else {
        StatusCode::OK.into_response()
    }
}

/// Parse an `application/x-www-form-urlencoded` body into decoded key-value pairs.
#[must_use]
pub fn parse_form_urlencoded(body: &[u8]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let text = String::from_utf8_lossy(body);
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
