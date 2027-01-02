//! Transport-independent Slack Web API client (`SlackClient<T>`) and `reqwest` HTTP adapter
//! with timeouts and `429 Retry-After` handling.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
#[cfg(feature = "client")]
use std::time::Duration;

#[cfg(feature = "client")]
use reqwest::Client;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thiserror::Error;
#[cfg(feature = "client")]
use tokio::time::sleep;

#[cfg(feature = "client")]
use crate::types::SlackBotToken;
use crate::types::{
    AssistantSetStatusRequest, AuthTestResponse, OpenViewRequest, PostEphemeralRequest,
    PostMessageRequest, SlackApiEnvelope, SlackAppToken, SlackMessageReceipt,
    SocketModeOpenResponse, UpdateMessageRequest,
};

/// Default Slack Web API base URL.
pub const DEFAULT_SLACK_API_BASE: &str = "https://slack.com/api";
/// Default maximum bytes allowed when downloading a private Slack file (20 MiB).
pub const DEFAULT_MAX_FILE_BYTES: usize = 20 * 1024 * 1024;

/// Boxed `Send` future returned by [`SlackTransport`].
pub type SlackFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors returned by [`SlackClient`] and [`SlackTransport`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SlackError {
    /// Underlying HTTP or transport failure.
    #[error("slack transport error: {0}")]
    Transport(String),
    /// Slack returned HTTP 429 rate-limited response.
    #[error("slack rate limited (retry after {retry_after_secs}s)")]
    RateLimited {
        /// Suggested backoff duration from `Retry-After` header.
        retry_after_secs: u64,
    },
    /// Slack Web API returned `{ "ok": false, "error": "..." }`.
    #[error("slack api error `{code}` on `{method}`")]
    Api {
        /// Slack Web API method name (e.g. `"chat.postMessage"`).
        method: String,
        /// Slack error identifier (e.g. `"channel_not_found"`).
        code: String,
    },
    /// Downloaded file exceeded configured `max_bytes` cap.
    #[error("slack file too large ({size} bytes > {limit} bytes limit)")]
    FileTooLarge {
        /// Observed size.
        size: usize,
        /// Configured cap.
        limit: usize,
    },
    /// JSON encoding or decoding failure.
    #[error("slack json codec error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Pluggable Slack Web API transport enabling deterministic offline tests without live HTTP.
pub trait SlackTransport: Send + Sync {
    /// Call a Slack Web API POST JSON method (e.g. `"chat.postMessage"`) using the bot token.
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>>;

    /// Call `apps.connections.open` using an app-level `xapp-` token.
    fn open_socket_mode<'a>(
        &'a self,
        app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>>;

    /// Download a private Slack file URL authenticated with the bot token, enforcing `max_bytes`.
    fn download_file<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>>;
}

impl<T: SlackTransport> SlackTransport for Arc<T> {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        (**self).post_json(method, body)
    }

    fn open_socket_mode<'a>(
        &'a self,
        app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        (**self).open_socket_mode(app_token)
    }

    fn download_file<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>> {
        (**self).download_file(url, max_bytes)
    }
}

/// Configuration for [`ReqwestSlackTransport`].
#[cfg(feature = "client")]
#[derive(Clone, Debug)]
pub struct SlackHttpConfig {
    /// Base URL for Slack Web API (`https://slack.com/api`).
    pub api_base: String,
    /// TCP/TLS connect timeout (default: 10s).
    pub connect_timeout: Duration,
    /// Total request timeout (default: 30s).
    pub request_timeout: Duration,
    /// Maximum automatic retry attempts on HTTP 429 or transient 5xx responses (default: 3).
    pub max_retries: u32,
}

#[cfg(feature = "client")]
impl Default for SlackHttpConfig {
    fn default() -> Self {
        Self {
            api_base: String::from(DEFAULT_SLACK_API_BASE),
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            max_retries: 3,
        }
    }
}

/// Production `reqwest`-backed [`SlackTransport`] with timeouts and `Retry-After` backoff.
#[cfg(feature = "client")]
#[derive(Clone, Debug)]
pub struct ReqwestSlackTransport {
    client: Client,
    bot_token: SlackBotToken,
    config: SlackHttpConfig,
}

#[cfg(feature = "client")]
impl ReqwestSlackTransport {
    /// Build a [`ReqwestSlackTransport`] with default timeouts and retry policy.
    ///
    /// # Errors
    /// Returns [`SlackError::Transport`] if the underlying HTTP client fails to initialize.
    pub fn new(bot_token: SlackBotToken) -> Result<Self, SlackError> {
        Self::with_config(bot_token, SlackHttpConfig::default())
    }

    /// Build a [`ReqwestSlackTransport`] with explicit [`SlackHttpConfig`].
    ///
    /// # Errors
    /// Returns [`SlackError::Transport`] if the underlying HTTP client fails to initialize.
    pub fn with_config(
        bot_token: SlackBotToken,
        config: SlackHttpConfig,
    ) -> Result<Self, SlackError> {
        let client = Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .build()
            .map_err(|e| SlackError::Transport(e.to_string()))?;
        Ok(Self {
            client,
            bot_token,
            config,
        })
    }

    async fn send_with_retry(
        &self,
        url: &str,
        bearer: &str,
        body: &Value,
    ) -> Result<Value, SlackError> {
        let mut attempt = 0_u32;
        loop {
            let resp = match self
                .client
                .post(url)
                .bearer_auth(bearer)
                .json(body)
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(_err) if attempt < self.config.max_retries => {
                    attempt += 1;
                    let backoff_ms = 200_u64.saturating_mul(1_u64 << attempt.min(5));
                    sleep(Duration::from_millis(backoff_ms)).await;
                    continue;
                }
                Err(err) => return Err(SlackError::Transport(err.to_string())),
            };

            let status = resp.status();
            if status.as_u16() == 429 {
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .unwrap_or(1)
                    .max(1);
                if attempt < self.config.max_retries {
                    attempt += 1;
                    sleep(Duration::from_secs(retry_after.min(30))).await;
                    continue;
                }
                return Err(SlackError::RateLimited {
                    retry_after_secs: retry_after,
                });
            }
            if status.is_server_error() && attempt < self.config.max_retries {
                attempt += 1;
                let backoff_ms = 200_u64.saturating_mul(1_u64 << attempt.min(5));
                sleep(Duration::from_millis(backoff_ms)).await;
                continue;
            }
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| SlackError::Transport(e.to_string()))?;
            if !status.is_success() {
                return Err(SlackError::Transport(format!(
                    "HTTP {status}: {}",
                    String::from_utf8_lossy(&bytes)
                )));
            }
            return Ok(serde_json::from_slice(&bytes)?);
        }
    }
}

#[cfg(feature = "client")]
impl SlackTransport for ReqwestSlackTransport {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        let base = self.config.api_base.trim_end_matches('/');
        let url = format!("{base}/{method}");
        Box::pin(async move {
            self.send_with_retry(&url, self.bot_token.expose(), body)
                .await
        })
    }

    fn open_socket_mode<'a>(
        &'a self,
        app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        let base = self.config.api_base.trim_end_matches('/');
        let url = format!("{base}/apps.connections.open");
        let empty = json!({});
        Box::pin(async move { self.send_with_retry(&url, app_token.expose(), &empty).await })
    }

    fn download_file<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>> {
        Box::pin(async move {
            let mut resp = self
                .client
                .get(url)
                .bearer_auth(self.bot_token.expose())
                .send()
                .await
                .map_err(|e| SlackError::Transport(e.to_string()))?;
            if !resp.status().is_success() {
                return Err(SlackError::Transport(format!(
                    "file download failed with HTTP {}",
                    resp.status()
                )));
            }
            if let Some(len) = resp.content_length()
                && usize::try_from(len).unwrap_or(usize::MAX) > max_bytes
            {
                return Err(SlackError::FileTooLarge {
                    size: usize::try_from(len).unwrap_or(usize::MAX),
                    limit: max_bytes,
                });
            }
            let mut out = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| SlackError::Transport(e.to_string()))?
            {
                let next_len = out.len().saturating_add(chunk.len());
                if next_len > max_bytes {
                    return Err(SlackError::FileTooLarge {
                        size: next_len,
                        limit: max_bytes,
                    });
                }
                out.extend_from_slice(&chunk);
            }
            Ok(out)
        })
    }
}

/// Typed high-level Slack Web API client generic over any [`SlackTransport`].
#[derive(Clone, Debug)]
pub struct SlackClient<T> {
    transport: T,
}

impl<T: SlackTransport> SlackClient<T> {
    /// Wrap a [`SlackTransport`] implementation.
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Borrow the underlying transport.
    #[must_use]
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Execute a typed Slack Web API method and decode its response envelope.
    pub async fn call<Req, Resp>(&self, method: &str, request: &Req) -> Result<Resp, SlackError>
    where
        Req: Serialize + Sync,
        Resp: DeserializeOwned,
    {
        let body = serde_json::to_value(request)?;
        let raw = self.transport.post_json(method, &body).await?;
        decode_slack_response(method, raw)
    }

    /// Call `auth.test` to verify credentials and inspect bot/workspace IDs.
    pub async fn auth_test(&self) -> Result<AuthTestResponse, SlackError> {
        self.call("auth.test", &json!({})).await
    }

    /// Post a message (`chat.postMessage`).
    pub async fn post_message(
        &self,
        req: &PostMessageRequest,
    ) -> Result<SlackMessageReceipt, SlackError> {
        self.call("chat.postMessage", req).await
    }

    /// Update an existing message in place (`chat.update`).
    pub async fn update_message(
        &self,
        req: &UpdateMessageRequest,
    ) -> Result<SlackMessageReceipt, SlackError> {
        self.call("chat.update", req).await
    }

    /// Post a private ephemeral message (`chat.postEphemeral`).
    pub async fn post_ephemeral(&self, req: &PostEphemeralRequest) -> Result<Value, SlackError> {
        self.call("chat.postEphemeral", req).await
    }

    /// Open a native Slack Modal (`views.open`).
    pub async fn open_view(&self, req: &OpenViewRequest) -> Result<Value, SlackError> {
        self.call("views.open", req).await
    }

    /// Add an emoji reaction (`reactions.add`).
    pub async fn add_reaction(
        &self,
        channel: &str,
        timestamp: &str,
        name: &str,
    ) -> Result<Value, SlackError> {
        self.call(
            "reactions.add",
            &json!({
                "channel": channel,
                "timestamp": timestamp,
                "name": name,
            }),
        )
        .await
    }

    /// Set or clear an AI Assistant thread status (`assistant.threads.setStatus`).
    pub async fn assistant_set_status(
        &self,
        req: &AssistantSetStatusRequest,
    ) -> Result<Value, SlackError> {
        self.call("assistant.threads.setStatus", req).await
    }

    /// Request a short-lived Socket Mode WebSocket URL (`apps.connections.open`).
    pub async fn apps_connections_open(
        &self,
        app_token: &SlackAppToken,
    ) -> Result<SocketModeOpenResponse, SlackError> {
        let raw = self.transport.open_socket_mode(app_token).await?;
        decode_slack_response("apps.connections.open", raw)
    }

    /// Download a private Slack file URL authenticated with the bot token.
    pub async fn download_private_file(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, SlackError> {
        self.transport.download_file(url, max_bytes).await
    }
}

fn decode_slack_response<Resp: DeserializeOwned>(
    method: &str,
    raw: Value,
) -> Result<Resp, SlackError> {
    let env: SlackApiEnvelope<Resp> = serde_json::from_value(raw)?;
    if !env.ok {
        return Err(SlackError::Api {
            method: method.to_owned(),
            code: env.error.unwrap_or_else(|| String::from("unknown_error")),
        });
    }
    env.data.ok_or_else(|| SlackError::Api {
        method: method.to_owned(),
        code: String::from("empty_payload"),
    })
}
