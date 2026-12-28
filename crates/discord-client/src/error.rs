//! Structured Discord REST API error types and retry classification.

use alloc::format;
use alloc::string::{String, ToString as _};
use core::fmt::Display;

use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

/// High-level classification of a Discord REST API error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DiscordErrorKind {
    /// HTTP `401 Unauthorized` (invalid or revoked token).
    Unauthorized,
    /// HTTP `403 Forbidden` (missing permissions or role hierarchy).
    Forbidden,
    /// HTTP `404 Not Found` (unknown channel, guild, message, interaction, etc.).
    NotFound,
    /// HTTP `429 Too Many Requests` (rate limited).
    RateLimited,
    /// HTTP `400` / `405` / `409` / `422` client validation rejection.
    BadRequest,
    /// HTTP `5xx` upstream Discord server failure.
    ServerError,
    /// Other non-2xx HTTP status.
    Other,
}

/// Structured error envelope returned by Discord REST API on non-2xx responses.
#[derive(Clone, Debug, PartialEq, Error)]
#[error("Discord API HTTP {status} (code {code:?}): {message}")]
pub struct DiscordApiError {
    /// HTTP status code.
    pub status: u16,
    /// Discord JSON error code (e.g. `10008` Unknown Message, `50013` Missing Permissions).
    pub code: Option<i64>,
    /// Human-readable error message from Discord.
    pub message: String,
    /// Optional structured field validation error tree (`errors`).
    pub errors: Option<Value>,
    /// Optional `retry_after` duration in seconds (present on HTTP `429`).
    pub retry_after: Option<f64>,
    /// Whether an HTTP `429` hit the global rate limit.
    pub global: bool,
}

#[derive(Deserialize)]
struct RawDiscordError {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    errors: Option<Value>,
    #[serde(default)]
    retry_after: Option<f64>,
    #[serde(default)]
    global: Option<bool>,
}

impl DiscordApiError {
    /// Parse a non-2xx Discord HTTP response body into a [`DiscordApiError`].
    #[must_use]
    pub fn from_raw(status: u16, body: &[u8]) -> Self {
        if let Ok(parsed) = serde_json::from_slice::<RawDiscordError>(body) {
            return Self {
                status,
                code: parsed.code,
                message: parsed.message.unwrap_or_else(|| format!("HTTP {status}")),
                errors: parsed.errors,
                retry_after: parsed.retry_after,
                global: parsed.global.unwrap_or(false),
            };
        }
        let fallback = String::from_utf8_lossy(body);
        let trimmed = fallback.trim();
        let message = if trimmed.is_empty() {
            format!("HTTP {status}")
        } else {
            trimmed.chars().take(256).collect::<String>()
        };
        Self {
            status,
            code: None,
            message,
            errors: None,
            retry_after: None,
            global: false,
        }
    }

    /// Classify the HTTP status into a coarse [`DiscordErrorKind`].
    #[must_use]
    pub const fn kind(&self) -> DiscordErrorKind {
        match self.status {
            401 => DiscordErrorKind::Unauthorized,
            403 => DiscordErrorKind::Forbidden,
            404 => DiscordErrorKind::NotFound,
            429 => DiscordErrorKind::RateLimited,
            400 | 405 | 409 | 422 => DiscordErrorKind::BadRequest,
            500..=599 => DiscordErrorKind::ServerError,
            _ => DiscordErrorKind::Other,
        }
    }

    /// Returns `true` when this error is transient (HTTP 429 or 5xx).
    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        matches!(
            self.kind(),
            DiscordErrorKind::RateLimited | DiscordErrorKind::ServerError
        )
    }

    /// Returns `true` when this response counts toward Discord's 10,000/10min invalid-request limit.
    #[must_use]
    pub const fn counts_as_invalid_request(&self) -> bool {
        matches!(self.status, 401 | 403 | 429)
    }
}

/// Top-level error returned by [`crate::Client`] operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClientError<E> {
    /// Failed to serialize request payload into JSON.
    #[error("failed to encode Discord request: {0}")]
    Encode(serde_json::Error),
    /// Transport layer failure (connect, TLS, timeout, stream reset).
    #[error("Discord transport error: {0}")]
    Transport(E),
    /// Discord REST API returned a non-2xx error response.
    #[error(transparent)]
    Api(#[from] DiscordApiError),
    /// Failed to decode a `2xx` Discord response into the expected Rust model.
    #[error("failed to decode Discord response: {0}")]
    Decode(serde_json::Error),
}

impl<E> ClientError<E> {
    /// Map the underlying transport error type.
    pub fn map_transport<F>(self, f: impl FnOnce(E) -> F) -> ClientError<F> {
        match self {
            Self::Encode(err) => ClientError::Encode(err),
            Self::Transport(err) => ClientError::Transport(f(err)),
            Self::Api(err) => ClientError::Api(err),
            Self::Decode(err) => ClientError::Decode(err),
        }
    }

    /// Convert any transport error into its `Display` string for type-erased boundaries.
    pub fn erase_transport(self) -> ClientError<String>
    where
        E: Display,
    {
        self.map_transport(|err| err.to_string())
    }
}
