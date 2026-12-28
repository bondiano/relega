//! Async Discord REST API v10 client backed by `reqwest`, Tokio, and `relega-discord-ratelimit`.
//!
//! Clones of [`ReqwestTransport`] share both the underlying HTTP connection pool and the
//! dynamic per-route / global rate limiter state.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
pub use relega_discord_client as client;
use relega_discord_client::{Client, PreparedRequest, RawResponse, RequestBody, Transport};
pub use relega_discord_http::{Config, DiscordAuth, TransportError};
use relega_discord_http::{
    Endpoint, encode_form_body, extract_ratelimit_headers, validate_multipart_filename,
};
use relega_discord_ratelimit::{
    DelayReason, PermitDecision, PermitTicket, RateLimiter, RateLimiterConfig, RateLimiterStats,
    RouteKey,
};
use relega_discord_types::HttpMethod;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use reqwest::multipart::{Form, Part};
use reqwest::redirect::Policy as RedirectPolicy;
use reqwest::{Client as HttpClient, Error as HttpError, Method, RequestBuilder};
use tokio::runtime::Handle;
use tokio::time::sleep;

/// Pooled async Discord REST API v10 client.
pub type Discord = Client<ReqwestTransport>;

/// Create a pooled async Discord client authenticating with a Bot token.
pub fn discord(token: impl Into<String>) -> Result<Discord, TransportError> {
    ReqwestTransport::builder(token).build().map(Client::new)
}

/// Create a pooled async Discord client authenticating with an `OAuth2` Bearer token.
pub fn discord_bearer(token: impl Into<String>) -> Result<Discord, TransportError> {
    ReqwestTransport::bearer(token).build().map(Client::new)
}

/// Builder configuring a [`ReqwestTransport`].
#[must_use]
pub struct Builder {
    config: Config,
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder").finish_non_exhaustive()
    }
}

impl Builder {
    /// Override the Discord API base URL (HTTPS or loopback HTTP for local testing).
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.config.base_url = url.into();
        self
    }

    /// Customize the `User-Agent` header.
    pub fn user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.config.user_agent = user_agent.into();
        self
    }

    /// Set the TCP/TLS connection timeout (default: 10s).
    pub const fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.config.connect_timeout = timeout;
        self
    }

    /// Set the overall per-request HTTP timeout (default: 30s).
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = timeout;
        self
    }

    /// Limit buffered response size in bytes (default: 32 MiB).
    pub const fn max_response_bytes(mut self, limit: usize) -> Self {
        self.config.max_response_bytes = limit;
        self
    }

    /// Maximum automatic retries after receiving HTTP `429` (default: 3).
    pub const fn max_429_retries(mut self, retries: u8) -> Self {
        self.config.max_429_retries = retries;
        self
    }

    /// Override rate-limiter configuration.
    pub const fn ratelimit(mut self, ratelimit: RateLimiterConfig) -> Self {
        self.config.ratelimit = ratelimit;
        self
    }

    /// Validate configuration and construct the pooled [`ReqwestTransport`].
    pub fn build(self) -> Result<ReqwestTransport, TransportError> {
        let endpoint = self.config.validate()?;
        let http = HttpClient::builder()
            .connect_timeout(endpoint.connect_timeout)
            .redirect(RedirectPolicy::none())
            .no_proxy()
            .build()
            .map_err(|_| TransportError::Build)?;
        let limiter = Arc::new(Mutex::new(RateLimiter::new(endpoint.ratelimit)));
        Ok(ReqwestTransport {
            http,
            endpoint,
            limiter,
            epoch: Instant::now(),
        })
    }
}

struct RawHttpExchange {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// Async Discord REST API transport with shared connection pool and rate-limit state.
#[derive(Clone)]
pub struct ReqwestTransport {
    http: HttpClient,
    endpoint: Endpoint,
    limiter: Arc<Mutex<RateLimiter>>,
    epoch: Instant,
}

impl fmt::Debug for ReqwestTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReqwestTransport").finish_non_exhaustive()
    }
}

impl ReqwestTransport {
    /// Start configuring a bot-authenticated Discord transport.
    pub fn builder(token: impl Into<String>) -> Builder {
        Builder {
            config: Config::bot(token),
        }
    }

    /// Start configuring an `OAuth2` bearer-authenticated Discord transport.
    pub fn bearer(token: impl Into<String>) -> Builder {
        Builder {
            config: Config::bearer(token),
        }
    }

    /// Inspect current rate-limiter counters for observability.
    #[must_use]
    pub fn ratelimit_stats(&self) -> RateLimiterStats {
        let now = self.now_ms();
        self.limiter.lock().stats(now)
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    async fn acquire_permit(&self, route: &RouteKey) -> Result<PermitTicket, TransportError> {
        loop {
            let decision = {
                let now = self.now_ms();
                self.limiter.lock().acquire(route, now)
            };
            match decision {
                PermitDecision::Proceed(ticket) => return Ok(ticket),
                PermitDecision::Delay {
                    wait_ms,
                    reason: DelayReason::InvalidRequestCircuitBreaker,
                } => return Err(TransportError::RateLimitCircuitOpen { wait_ms }),
                PermitDecision::Delay { wait_ms, .. } => {
                    sleep(Duration::from_millis(wait_ms)).await;
                }
            }
        }
    }

    fn build_http_request(
        &self,
        request: &PreparedRequest,
    ) -> Result<RequestBuilder, TransportError> {
        let resolved = self.endpoint.resolve(request)?;
        let method = match request.method {
            HttpMethod::Get => Method::GET,
            HttpMethod::Post => Method::POST,
            HttpMethod::Put => Method::PUT,
            HttpMethod::Patch => Method::PATCH,
            HttpMethod::Delete => Method::DELETE,
        };
        let mut builder = self
            .http
            .request(method, resolved.url)
            .timeout(self.endpoint.timeout)
            .header(USER_AGENT, resolved.user_agent)
            .header("X-RateLimit-Precision", "millisecond");
        if let Some(auth) = resolved.authorization {
            builder = builder.header(AUTHORIZATION, auth);
        }
        if let Some(reason) = resolved.audit_log_reason {
            builder = builder.header("X-Audit-Log-Reason", reason);
        }

        match &request.body {
            RequestBody::Empty => Ok(builder),
            RequestBody::Json(bytes) => Ok(builder
                .header(CONTENT_TYPE, "application/json")
                .body(bytes.clone())),
            RequestBody::Form(fields) => Ok(builder
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(encode_form_body(fields))),
            RequestBody::Multipart {
                payload_json,
                files,
            } => {
                let mut form = Form::new();
                if let Some(json_bytes) = payload_json {
                    let json_str = String::from_utf8(json_bytes.clone())
                        .map_err(|_| TransportError::InvalidParameters)?;
                    let part = Part::text(json_str)
                        .mime_str("application/json")
                        .map_err(|_| TransportError::InvalidParameters)?;
                    form = form.part("payload_json", part);
                }
                for (idx, file) in files.iter().enumerate() {
                    validate_multipart_filename(&file.filename, file.content_type.as_deref())?;
                    let mut part = Part::bytes(file.bytes.clone()).file_name(file.filename.clone());
                    if let Some(ct) = &file.content_type {
                        part = part
                            .mime_str(ct)
                            .map_err(|_| TransportError::InvalidParameters)?;
                    }
                    form = form.part(format!("files[{idx}]"), part);
                }
                Ok(builder.multipart(form))
            }
        }
    }

    async fn execute_once(
        &self,
        request: &PreparedRequest,
    ) -> Result<RawHttpExchange, TransportError> {
        Handle::try_current().map_err(|_| TransportError::MissingRuntime)?;
        let http_req = self.build_http_request(request)?;
        let mut resp = http_req.send().await.map_err(|e| network_error(&e))?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| {
                v.to_str()
                    .ok()
                    .map(|val| (k.as_str().to_owned(), val.to_owned()))
            })
            .collect();
        let limit = self.endpoint.max_response_bytes;
        if resp.content_length().is_some_and(|len| len > limit as u64) {
            return Err(TransportError::ResponseTooLarge(limit));
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| network_error(&e))? {
            if chunk.len() > limit.saturating_sub(body.len()) {
                return Err(TransportError::ResponseTooLarge(limit));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(RawHttpExchange {
            status,
            headers,
            body,
        })
    }
}

fn network_error(error: &HttpError) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_connect() {
        TransportError::Connect
    } else {
        TransportError::Network
    }
}

impl Transport for ReqwestTransport {
    type Error = TransportError;

    async fn send(&self, request: PreparedRequest) -> Result<RawResponse, Self::Error> {
        let route = RouteKey::from_prepared(&request);
        let mut retries_429 = 0_u8;
        loop {
            let ticket = self.acquire_permit(&route).await?;
            match self.execute_once(&request).await {
                Ok(RawHttpExchange {
                    status,
                    headers: raw_headers,
                    body,
                }) => {
                    let parsed = extract_ratelimit_headers(
                        status,
                        raw_headers.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                        &body,
                    );
                    let now = self.now_ms();
                    self.limiter
                        .lock()
                        .record_response(&route, ticket, status, &parsed, now);
                    if status == 429 && retries_429 < self.endpoint.max_429_retries {
                        retries_429 = retries_429.saturating_add(1);
                        continue;
                    }
                    return Ok(RawResponse { status, body });
                }
                Err(err) => {
                    self.limiter.lock().abort(&route, ticket);
                    return Err(err);
                }
            }
        }
    }
}
