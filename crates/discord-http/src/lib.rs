//! Shared Discord REST API v10 HTTP policy used by both async (`relega-discord-reqwest`)
//! and blocking (`relega-discord-ureq`) transports.
//!
//! Performs no network I/O: validates credentials and HTTPS/loopback base URLs, formats
//! `Authorization`, `User-Agent`, `X-Audit-Log-Reason`, and `X-RateLimit-Precision` headers,
//! encodes `application/x-www-form-urlencoded` bodies, and parses Discord rate-limit headers.

use std::borrow::Cow;
use std::fmt;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use relega_discord_client::{PreparedRequest, encode_path_segment};
use relega_discord_ratelimit::{RateLimitHeaders, RateLimiterConfig, parse_seconds_to_ms};
use relega_discord_types::AuthMode;
use serde_json::Value;
use thiserror::Error;
use url::Url;

/// Default Discord REST API v10 base URL.
pub const DEFAULT_BASE_URL: &str = "https://discord.com/api/v10";
/// Default Discord-compliant `User-Agent` header value.
pub const DEFAULT_USER_AGENT: &str = concat!(
    "DiscordBot (https://github.com/bondiano/relega, ",
    env!("CARGO_PKG_VERSION"),
    ")"
);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_MAX_429_RETRIES: u8 = 3;

/// Authentication credential for Discord REST API v10.
///
/// Never exposes the underlying token through `Debug` or error diagnostics.
#[derive(Clone)]
pub enum DiscordAuth {
    /// Bot token (`Authorization: Bot <token>`).
    Bot(String),
    /// `OAuth2` bearer token (`Authorization: Bearer <token>`).
    Bearer(String),
}

impl fmt::Debug for DiscordAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bot(_) => f.write_str("DiscordAuth::Bot([REDACTED])"),
            Self::Bearer(_) => f.write_str("DiscordAuth::Bearer([REDACTED])"),
        }
    }
}

impl DiscordAuth {
    fn raw_token(&self) -> &str {
        match self {
            Self::Bot(t) | Self::Bearer(t) => t,
        }
    }

    fn header_value(&self) -> String {
        match self {
            Self::Bot(t) => format!("Bot {t}"),
            Self::Bearer(t) => format!("Bearer {t}"),
        }
    }

    fn accepts(&self, mode: AuthMode) -> bool {
        match (self, mode) {
            (_, AuthMode::None | AuthMode::BotOrOAuth2)
            | (Self::Bot(_), AuthMode::Bot)
            | (Self::Bearer(_), AuthMode::OAuth2) => true,
            (Self::Bot(_), AuthMode::OAuth2) | (Self::Bearer(_), AuthMode::Bot) => false,
        }
    }
}

/// Transport error shared by Discord HTTP adapters.
///
/// Diagnostics intentionally omit tokens, full URLs, headers, and raw HTTP error strings.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TransportError {
    /// Bot or bearer token is empty or contains whitespace/control characters.
    #[error("invalid Discord authentication token")]
    InvalidToken,
    /// Credentials, queries, fragments, or insecure non-loopback HTTP URLs are rejected.
    #[error("invalid Discord base URL; use HTTPS or a loopback HTTP address")]
    InvalidBaseUrl,
    /// Prepared request path is malformed or contains control characters.
    #[error("invalid Discord request path")]
    InvalidPath,
    /// Supplied credential kind does not match the endpoint's required authentication mode.
    #[error("incompatible Discord authentication mode for this endpoint")]
    IncompatibleAuth,
    /// Request parameters or multipart metadata contain invalid characters.
    #[error("invalid Discord request parameters or multipart filename")]
    InvalidParameters,
    /// A timeout is zero or cannot be represented.
    #[error("invalid HTTP timeout")]
    InvalidTimeout,
    /// Async transport was called outside a Tokio runtime.
    #[error("run the reqwest transport inside Tokio with I/O and time enabled")]
    MissingRuntime,
    /// Underlying HTTP client failed to initialize.
    #[error("failed to initialize the Discord HTTP client")]
    Build,
    /// Could not connect to Discord API endpoint.
    #[error("could not connect to the Discord API endpoint")]
    Connect,
    /// Connection or request deadline elapsed.
    #[error("Discord HTTP request timed out")]
    Timeout,
    /// Network or HTTP stream failure.
    #[error("Discord HTTP exchange failed")]
    Network,
    /// Response body exceeded the configured memory cap.
    #[error("Discord response exceeds the configured limit of {0} bytes")]
    ResponseTooLarge(usize),
    /// Local 10k/10min invalid-request circuit breaker is open.
    #[error("Discord invalid-request circuit breaker is open (retry after {wait_ms} ms)")]
    RateLimitCircuitOpen {
        /// Milliseconds until the invalid-request window opens a slot.
        wait_ms: u64,
    },
    /// Exhausted automatic `429 Retry-After` retries.
    #[error("Discord HTTP 429 retry budget exhausted")]
    RateLimitRetriesExhausted,
}

impl TransportError {
    /// Returns `true` when retrying an idempotent request may succeed.
    #[must_use]
    pub const fn is_transient(&self) -> bool {
        matches!(self, Self::Connect | Self::Timeout | Self::Network)
    }
}

/// Shared configuration for Discord HTTP transports.
pub struct Config {
    /// Bot or `OAuth2` credential.
    pub auth: DiscordAuth,
    /// Discord REST API base URL (defaults to `https://discord.com/api/v10`).
    pub base_url: String,
    /// `User-Agent` header value sent on every request.
    pub user_agent: String,
    /// Connection establishment deadline.
    pub connect_timeout: Duration,
    /// Per-request overall HTTP deadline.
    pub timeout: Duration,
    /// Maximum response payload size in bytes.
    pub max_response_bytes: usize,
    /// Maximum automatic retries after receiving HTTP `429`.
    pub max_429_retries: u8,
    /// Sans-I/O rate-limiter configuration.
    pub ratelimit: RateLimiterConfig,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("auth", &self.auth)
            .field("connect_timeout", &self.connect_timeout)
            .field("timeout", &self.timeout)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("max_429_retries", &self.max_429_retries)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Create a configuration authenticating with a Discord Bot token.
    #[must_use]
    pub fn bot(token: impl Into<String>) -> Self {
        Self::with_auth(DiscordAuth::Bot(token.into()))
    }

    /// Create a configuration authenticating with an `OAuth2` Bearer token.
    #[must_use]
    pub fn bearer(token: impl Into<String>) -> Self {
        Self::with_auth(DiscordAuth::Bearer(token.into()))
    }

    /// Create a configuration with explicit [`DiscordAuth`].
    #[must_use]
    pub fn with_auth(auth: DiscordAuth) -> Self {
        Self {
            auth,
            base_url: DEFAULT_BASE_URL.to_owned(),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            timeout: DEFAULT_TIMEOUT,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_429_retries: DEFAULT_MAX_429_RETRIES,
            ratelimit: RateLimiterConfig::default(),
        }
    }

    /// Validate credentials, base URL, and timeouts before creating sockets.
    pub fn validate(self) -> Result<Endpoint, TransportError> {
        let token = self.auth.raw_token();
        if token.is_empty()
            || token
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(TransportError::InvalidToken);
        }
        let base_url = validate_base_url(&self.base_url)?;
        check_timeout(self.connect_timeout)?;
        check_timeout(self.timeout)?;
        if self.user_agent.is_empty() || self.user_agent.chars().any(char::is_control) {
            return Err(TransportError::InvalidParameters);
        }
        Ok(Endpoint {
            auth: self.auth,
            base_url,
            user_agent: self.user_agent,
            connect_timeout: self.connect_timeout,
            timeout: self.timeout,
            max_response_bytes: self.max_response_bytes,
            max_429_retries: self.max_429_retries,
            ratelimit: self.ratelimit,
        })
    }
}

/// Validated Discord REST API v10 endpoint and security policy.
#[derive(Clone)]
pub struct Endpoint {
    auth: DiscordAuth,
    base_url: Url,
    user_agent: String,
    /// Connection timeout.
    pub connect_timeout: Duration,
    /// Per-request overall timeout.
    pub timeout: Duration,
    /// Maximum response size in bytes.
    pub max_response_bytes: usize,
    /// Maximum automatic `429` retry attempts.
    pub max_429_retries: u8,
    /// Rate-limiter configuration.
    pub ratelimit: RateLimiterConfig,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("auth", &self.auth)
            .finish_non_exhaustive()
    }
}

/// Ready-to-send HTTP wire details produced by [`Endpoint::resolve`].
pub struct ResolvedRequest {
    /// Concrete request URL including query string.
    pub url: Url,
    /// Optional `Authorization` header value (omitted on `AuthMode::None` endpoints).
    pub authorization: Option<String>,
    /// `User-Agent` header value.
    pub user_agent: String,
    /// Optional percent-encoded `X-Audit-Log-Reason` header value.
    pub audit_log_reason: Option<String>,
}

impl fmt::Debug for ResolvedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedRequest")
            .field("has_authorization", &self.authorization.is_some())
            .finish_non_exhaustive()
    }
}

impl Endpoint {
    /// Resolve a [`PreparedRequest`] into its validated URL and headers.
    pub fn resolve(&self, request: &PreparedRequest) -> Result<ResolvedRequest, TransportError> {
        if !self.auth.accepts(request.auth) {
            return Err(TransportError::IncompatibleAuth);
        }
        if !request.path.starts_with('/')
            || request.path.contains(['?', '#', '\\'])
            || request.path.chars().any(char::is_control)
        {
            return Err(TransportError::InvalidPath);
        }

        let mut url = self.base_url.clone();
        let trimmed_base = url.path().trim_end_matches('/');
        let joined = format!("{trimmed_base}{}", request.path);
        url.set_path(&joined);
        if !request.query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in &request.query {
                pairs.append_pair(k.as_ref(), v);
            }
        }

        let authorization = match request.auth {
            AuthMode::None => None,
            AuthMode::Bot | AuthMode::OAuth2 | AuthMode::BotOrOAuth2 => {
                Some(self.auth.header_value())
            }
        };

        let audit_log_reason = match &request.audit_log_reason {
            Some(reason) => {
                if reason.chars().any(char::is_control) {
                    return Err(TransportError::InvalidParameters);
                }
                Some(encode_path_segment(reason))
            }
            None => None,
        };

        Ok(ResolvedRequest {
            url,
            authorization,
            user_agent: self.user_agent.clone(),
            audit_log_reason,
        })
    }
}

/// Validate multipart filenames and optional MIME types to prevent header injection.
pub fn validate_multipart_filename(
    filename: &str,
    content_type: Option<&str>,
) -> Result<(), TransportError> {
    let bad = |s: &str| s.is_empty() || s.contains(['"', '\\']) || s.chars().any(char::is_control);
    if bad(filename) {
        return Err(TransportError::InvalidParameters);
    }
    if let Some(ct) = content_type
        && (bad(ct) || !ct.contains('/'))
    {
        return Err(TransportError::InvalidParameters);
    }
    Ok(())
}

/// Encode `application/x-www-form-urlencoded` key/value pairs.
#[must_use]
pub fn encode_form_body(fields: &[(Cow<'static, str>, String)]) -> String {
    let mut out = String::new();
    for (idx, (k, v)) in fields.iter().enumerate() {
        if idx > 0 {
            out.push('&');
        }
        push_form_encoded(&mut out, k.as_ref());
        out.push('=');
        push_form_encoded(&mut out, v);
    }
    out
}

fn push_form_encoded(out: &mut String, raw: &str) {
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'*') {
            out.push(char::from(b));
        } else if b == b' ' {
            out.push('+');
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

/// Parse rate-limit headers and enrich with JSON `retry_after` / `global` fields on HTTP `429`.
#[must_use]
pub fn extract_ratelimit_headers<'a>(
    status: u16,
    header_pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    body: &[u8],
) -> RateLimitHeaders {
    let mut parsed = RateLimitHeaders::from_pairs(header_pairs);
    if status == 429
        && let Ok(val) = serde_json::from_slice::<Value>(body)
    {
        if parsed.retry_after_ms.is_none()
            && let Some(secs) = val.get("retry_after").and_then(Value::as_f64)
            && secs.is_finite()
            && secs >= 0.0
        {
            let formatted = format!("{secs:.3}");
            parsed.retry_after_ms = parse_seconds_to_ms(&formatted);
        }
        if !parsed.global && val.get("global").and_then(Value::as_bool) == Some(true) {
            parsed.global = true;
        }
    }
    parsed
}

fn validate_base_url(raw: &str) -> Result<Url, TransportError> {
    let mut url = Url::parse(raw).map_err(|_| TransportError::InvalidBaseUrl)?;
    let host = url.host_str().ok_or(TransportError::InvalidBaseUrl)?;
    let local = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(TransportError::InvalidBaseUrl);
    }
    let trimmed = url.path().trim_end_matches('/').to_owned();
    url.set_path(&trimmed);
    Ok(url)
}

fn check_timeout(timeout: Duration) -> Result<(), TransportError> {
    if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
        return Err(TransportError::InvalidTimeout);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use relega_discord_client::{MajorParam, RequestBody};
    use relega_discord_types::HttpMethod;

    #[test]
    fn validates_urls_redacts_tokens_and_handles_auth_modes() {
        let mut cfg = Config::bot("super_secret_token");
        assert!(!format!("{cfg:?}").contains("super_secret_token"));
        cfg.base_url = "http://example.com/api/v10".to_owned();
        assert!(matches!(
            cfg.validate(),
            Err(TransportError::InvalidBaseUrl)
        ));

        let ep = Config::bot("super_secret_token")
            .validate()
            .expect("valid production endpoint");
        assert!(!format!("{ep:?}").contains("super_secret_token"));

        let req = PreparedRequest {
            operation_id: "create_message",
            method: HttpMethod::Post,
            route_template: Cow::Borrowed("/channels/{channel_id}/messages"),
            path: "/channels/42/messages".to_owned(),
            query: vec![(Cow::Borrowed("limit"), "10".to_owned())],
            major_param: MajorParam::None,
            auth: AuthMode::Bot,
            is_idempotent: false,
            audit_log_reason: Some("hello world".to_owned()),
            body: RequestBody::Empty,
        };
        let resolved = ep.resolve(&req).expect("resolve");
        assert_eq!(
            resolved.url.as_str(),
            "https://discord.com/api/v10/channels/42/messages?limit=10"
        );
        assert_eq!(
            resolved.authorization.as_deref(),
            Some("Bot super_secret_token")
        );
        assert_eq!(resolved.audit_log_reason.as_deref(), Some("hello%20world"));

        // AuthMode::None never forwards Authorization header
        let mut unauth = req;
        unauth.auth = AuthMode::None;
        let res_unauth = ep.resolve(&unauth).expect("resolve unauth");
        assert_eq!(res_unauth.authorization, None);
    }

    #[test]
    fn encodes_form_and_extracts_429_json_fallback() {
        assert_eq!(
            encode_form_body(&[
                (Cow::Borrowed("grant_type"), "authorization_code".to_owned()),
                (Cow::Borrowed("scope"), "identify guilds".to_owned()),
            ]),
            "grant_type=authorization_code&scope=identify+guilds"
        );
        let parsed = extract_ratelimit_headers(
            429,
            [],
            br#"{"message":"rate limited","retry_after":1.25,"global":true}"#,
        );
        assert_eq!(parsed.retry_after_ms, Some(1_250));
        assert!(parsed.global);
    }
}
