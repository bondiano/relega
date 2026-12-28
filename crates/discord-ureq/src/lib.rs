//! Blocking synchronous Discord REST API v10 client backed by `ureq` and
//! `relega-discord-ratelimit`, requiring zero async runtime.

use std::fmt;
use std::io::ErrorKind;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
pub use relega_discord_client as client;
use relega_discord_client::{Client, PreparedRequest, RawResponse, RequestBody, SyncTransport};
pub use relega_discord_http::{Config, DiscordAuth, TransportError};
use relega_discord_http::{
    Endpoint, encode_form_body, extract_ratelimit_headers, validate_multipart_filename,
};
use relega_discord_ratelimit::{
    DelayReason, PermitDecision, PermitTicket, RateLimiter, RateLimiterConfig, RateLimiterStats,
    RouteKey,
};
use relega_discord_types::HttpMethod;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::multipart::{Form, Part};
use ureq::{Agent, Error as HttpError};

/// Blocking synchronous Discord REST API v10 client.
pub type Discord = Client<UreqTransport>;

/// Create a pooled synchronous Discord client authenticating with a Bot token.
pub fn discord(token: impl Into<String>) -> Result<Discord, TransportError> {
    UreqTransport::builder(token).build().map(Client::new)
}

/// Create a pooled synchronous Discord client authenticating with an `OAuth2` Bearer token.
pub fn discord_bearer(token: impl Into<String>) -> Result<Discord, TransportError> {
    UreqTransport::bearer(token).build().map(Client::new)
}

/// Builder configuring a [`UreqTransport`].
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
    /// Override the Discord API base URL (HTTPS or loopback HTTP for tests).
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

    /// Validate configuration and build the blocking [`UreqTransport`].
    pub fn build(self) -> Result<UreqTransport, TransportError> {
        let endpoint = self.config.validate()?;
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .timeout_connect(Some(endpoint.connect_timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .new_agent();
        let limiter = Arc::new(Mutex::new(RateLimiter::new(endpoint.ratelimit)));
        Ok(UreqTransport {
            agent,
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

/// Synchronous Discord REST API transport with shared connection pool and rate-limit state.
#[derive(Clone)]
pub struct UreqTransport {
    agent: Agent,
    endpoint: Endpoint,
    limiter: Arc<Mutex<RateLimiter>>,
    epoch: Instant,
}

impl fmt::Debug for UreqTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UreqTransport").finish_non_exhaustive()
    }
}

fn network_error(error: &HttpError) -> TransportError {
    match error {
        HttpError::Timeout(_) => TransportError::Timeout,
        HttpError::HostNotFound | HttpError::ConnectionFailed => TransportError::Connect,
        HttpError::Io(e) if e.kind() == ErrorKind::TimedOut => TransportError::Timeout,
        HttpError::Io(e) if e.kind() == ErrorKind::ConnectionRefused => TransportError::Connect,
        HttpError::BadUri(_) | HttpError::Http(_) => TransportError::InvalidBaseUrl,
        _ => TransportError::Network,
    }
}

impl UreqTransport {
    /// Start configuring a bot-authenticated blocking Discord transport.
    pub fn builder(token: impl Into<String>) -> Builder {
        Builder {
            config: Config::bot(token),
        }
    }

    /// Start configuring an `OAuth2` bearer-authenticated blocking Discord transport.
    pub fn bearer(token: impl Into<String>) -> Builder {
        Builder {
            config: Config::bearer(token),
        }
    }

    /// Inspect current rate-limiter counters.
    #[must_use]
    pub fn ratelimit_stats(&self) -> RateLimiterStats {
        let now = self.now_ms();
        self.limiter.lock().stats(now)
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "synchronous ureq transport intentionally sleeps the calling thread for Discord rate-limit backoff"
    )]
    fn acquire_permit(&self, route: &RouteKey) -> Result<PermitTicket, TransportError> {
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
                    thread::sleep(Duration::from_millis(wait_ms));
                }
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles all HTTP methods and JSON/Form/Multipart encodings synchronously in ureq"
    )]
    fn execute_once(&self, request: &PreparedRequest) -> Result<RawHttpExchange, TransportError> {
        let resolved = self.endpoint.resolve(request)?;
        let url = resolved.url.as_str();
        let timeout = Some(self.endpoint.timeout);

        let mut response = match request.method {
            HttpMethod::Get => {
                let mut req = self
                    .agent
                    .get(url)
                    .config()
                    .timeout_global(timeout)
                    .build()
                    .header("User-Agent", &resolved.user_agent)
                    .header("X-RateLimit-Precision", "millisecond");
                if let Some(auth) = &resolved.authorization {
                    req = req.header("Authorization", auth);
                }
                req.call().map_err(|e| network_error(&e))?
            }
            HttpMethod::Delete => {
                let mut req = self
                    .agent
                    .delete(url)
                    .config()
                    .timeout_global(timeout)
                    .build()
                    .header("User-Agent", &resolved.user_agent)
                    .header("X-RateLimit-Precision", "millisecond");
                if let Some(auth) = &resolved.authorization {
                    req = req.header("Authorization", auth);
                }
                if let Some(reason) = &resolved.audit_log_reason {
                    req = req.header("X-Audit-Log-Reason", reason);
                }
                req.call().map_err(|e| network_error(&e))?
            }
            HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch => {
                let mut req = match request.method {
                    HttpMethod::Post => self.agent.post(url),
                    HttpMethod::Put => self.agent.put(url),
                    _ => self.agent.patch(url),
                }
                .config()
                .timeout_global(timeout)
                .build()
                .header("User-Agent", &resolved.user_agent)
                .header("X-RateLimit-Precision", "millisecond");
                if let Some(auth) = &resolved.authorization {
                    req = req.header("Authorization", auth);
                }
                if let Some(reason) = &resolved.audit_log_reason {
                    req = req.header("X-Audit-Log-Reason", reason);
                }
                match &request.body {
                    RequestBody::Empty => req.send_empty().map_err(|e| network_error(&e))?,
                    RequestBody::Json(bytes) => req
                        .content_type("application/json")
                        .send(bytes.as_slice())
                        .map_err(|e| network_error(&e))?,
                    RequestBody::Form(fields) => req
                        .content_type("application/x-www-form-urlencoded")
                        .send(encode_form_body(fields))
                        .map_err(|e| network_error(&e))?,
                    RequestBody::Multipart {
                        payload_json,
                        files,
                    } => {
                        let mut form = Form::new();
                        let json_text = match payload_json {
                            Some(bytes) => Some(
                                String::from_utf8(bytes.clone())
                                    .map_err(|_| TransportError::InvalidParameters)?,
                            ),
                            None => None,
                        };
                        if let Some(text) = &json_text {
                            let part = Part::text(text)
                                .mime_str("application/json")
                                .map_err(|_| TransportError::InvalidParameters)?;
                            form = form.part("payload_json", part);
                        }
                        let mut part_names = Vec::with_capacity(files.len());
                        for (idx, file) in files.iter().enumerate() {
                            validate_multipart_filename(
                                &file.filename,
                                file.content_type.as_deref(),
                            )?;
                            part_names.push(format!("files[{idx}]"));
                        }
                        for (file, name) in files.iter().zip(&part_names) {
                            let mut part = Part::bytes(&file.bytes).file_name(&file.filename);
                            if let Some(ct) = file.content_type.as_deref() {
                                part = part
                                    .mime_str(ct)
                                    .map_err(|_| TransportError::InvalidParameters)?;
                            }
                            form = form.part(name, part);
                        }
                        req.send(form).map_err(|e| network_error(&e))?
                    }
                }
            }
        };

        let status = response.status().as_u16();
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .filter_map(|(k, v)| {
                v.to_str()
                    .ok()
                    .map(|val| (k.as_str().to_owned(), val.to_owned()))
            })
            .collect();
        let limit = self.endpoint.max_response_bytes;
        if response
            .body()
            .content_length()
            .is_some_and(|len| len > limit as u64)
        {
            return Err(TransportError::ResponseTooLarge(limit));
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(limit as u64)
            .read_to_vec()
            .map_err(|err| match err {
                HttpError::BodyExceedsLimit(_) => TransportError::ResponseTooLarge(limit),
                _ => network_error(&err),
            })?;
        Ok(RawHttpExchange {
            status,
            headers,
            body,
        })
    }
}

impl SyncTransport for UreqTransport {
    type Error = TransportError;

    fn send_sync(&self, request: PreparedRequest) -> Result<RawResponse, Self::Error> {
        let route = RouteKey::from_prepared(&request);
        let mut retries_429 = 0_u8;
        loop {
            let ticket = self.acquire_permit(&route)?;
            match self.execute_once(&request) {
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
