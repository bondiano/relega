//! HTTP policy shared by the blocking and asynchronous Telegram transports.
//! This crate performs no I/O. Both transports use the same endpoint, timeout,
//! multipart text fields and interpretation of non-success status codes.

pub use relega_telegram_client::TelegramEnvironment;
use relega_telegram_client::requests::GetUpdates;
use relega_telegram_client::{Multipart, Request, TransportErrorKind, is_valid_mime_type};
use serde_json::Value;
use std::{
    fmt,
    net::IpAddr,
    time::{Duration, Instant},
};
use url::Url;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_MARGIN: Duration = Duration::from_secs(5);

/// Diagnostics contain no request URL, response body, or raw HTTP error.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// A bot token must have a numeric bot ID followed by a colon and a secret.
    #[error("invalid Telegram bot token, expected <bot_id>:<secret>")]
    InvalidToken,
    /// Credentials, queries, fragments and insecure remote endpoints are rejected.
    #[error("invalid Telegram base URL, use HTTPS or a loopback HTTP address")]
    InvalidBaseUrl,
    /// Only a single alphanumeric path segment is allowed.
    #[error("invalid Telegram method name")]
    InvalidMethod,
    /// A Telegram `file_path` is empty, traverses directories, or contains invalid characters.
    #[error("invalid Telegram file path")]
    InvalidFilePath,
    /// A local upload path could not be opened or read.
    #[error("local upload file I/O failed")]
    FileIo,
    /// A streaming upload body failed while producing chunks.
    #[error("upload stream failed")]
    Stream,
    /// A one-shot upload stream was already consumed and cannot be replayed.
    #[error("upload stream was already consumed and cannot be replayed")]
    NonReplayable,
    /// No Tokio runtime has been entered on this thread.
    #[error("run the reqwest transport inside Tokio with I/O and time enabled")]
    MissingRuntime,
    /// The HTTP client could not be initialized.
    #[error("failed to initialize the HTTP client")]
    Build,
    /// A timeout is zero, negative or cannot be represented.
    #[error("invalid HTTP or long polling timeout")]
    InvalidTimeout,
    /// The user-specified request deadline would interrupt the poll.
    #[error("HTTP timeout {configured:?} is too short for getUpdates, use at least {minimum:?}")]
    PollTimeout {
        /// Explicit overall HTTP deadline.
        configured: Duration,
        /// Telegram timeout plus a network margin.
        minimum: Duration,
    },
    /// A raw transport call supplied invalid parameters.
    #[error("expected a JSON object of Telegram parameters")]
    InvalidParameters,
    /// No connection could be established.
    #[error("could not connect to the Telegram endpoint")]
    Connect,
    /// A connection or request deadline elapsed.
    #[error("Telegram HTTP request timed out")]
    Timeout,
    /// The request or response stream failed.
    #[error("Telegram HTTP exchange failed")]
    Network,
    /// The server rejected the request without a Telegram error envelope.
    #[error("HTTP {0} without a Telegram error response")]
    Status(u16),
    /// The response exceeded the configured in-memory bound.
    #[error("Telegram response exceeds the configured limit of {0} bytes")]
    ResponseTooLarge(usize),
}

impl TransportError {
    /// A retry hint for a caller that knows the operation is safe to retry.
    pub const fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Network | Self::Timeout | Self::Connect | Self::Status(408 | 429 | 500..=599)
        )
    }

    /// Classify this transport error for independent 5xx vs network retry policies.
    pub const fn error_kind(&self) -> TransportErrorKind {
        match self {
            Self::Status(500..=599) => TransportErrorKind::ServerError,
            Self::Status(429) => TransportErrorKind::RateLimited,
            Self::Network | Self::Timeout | Self::Connect | Self::Status(408) => {
                TransportErrorKind::Network
            }
            _ => TransportErrorKind::Permanent,
        }
    }
}

/// Common HTTP configuration. The token and base URL are excluded from diagnostics.
pub struct Config {
    token: String,
    /// Trusted Telegram server, including any path prefix.
    pub base_url: String,
    /// Telegram server environment (`Production` or `Test` DC).
    pub environment: TelegramEnvironment,
    /// Time allowed for connection establishment.
    pub connect_timeout: Duration,
    /// Optional deadline for the entire request, including the response.
    pub timeout: Option<Duration>,
    /// Maximum number of bytes accepted in a response.
    pub max_response_bytes: usize,
}

impl Config {
    /// Configure access to the public Telegram endpoint.
    pub fn new(token: String) -> Self {
        Self {
            token,
            base_url: "https://api.telegram.org".to_owned(),
            environment: TelegramEnvironment::Production,
            connect_timeout: Duration::from_secs(10),
            timeout: None,
            max_response_bytes: 16 * 1024 * 1024,
        }
    }

    /// Check credentials, base URL and timeouts before opening any sockets.
    pub fn validate(self) -> Result<Endpoint, TransportError> {
        let (bot_id, url, file_url) = endpoints(&self.base_url, &self.token, self.environment)?;
        check_timeout(self.connect_timeout)?;
        if let Some(timeout) = self.timeout {
            check_timeout(timeout)?;
        }
        Ok(Endpoint {
            bot_id,
            base_url: self.base_url,
            environment: self.environment,
            url,
            file_url,
            connect_timeout: self.connect_timeout,
            timeout: self.timeout,
            max_response_bytes: self.max_response_bytes,
        })
    }
}

/// Validated endpoint for a single bot.
#[derive(Clone)]
pub struct Endpoint {
    bot_id: i64,
    base_url: String,
    environment: TelegramEnvironment,
    url: Url,
    file_url: Url,
    /// Connection deadline.
    pub connect_timeout: Duration,
    timeout: Option<Duration>,
    /// Limit for declared and streamed response sizes.
    pub max_response_bytes: usize,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint").finish_non_exhaustive()
    }
}

impl Endpoint {
    /// Numeric bot ID parsed from the validated `<bot_id>:<secret>` token.
    #[must_use]
    pub const fn bot_id(&self) -> i64 {
        self.bot_id
    }

    /// Configured Telegram environment (`Production` or `Test`).
    #[must_use]
    pub const fn environment(&self) -> TelegramEnvironment {
        self.environment
    }

    /// Build a validated sibling endpoint for `token` preserving base URL, environment,
    /// timeouts, and response size limit.
    pub fn with_token(&self, token: impl Into<String>) -> Result<Self, TransportError> {
        let token = token.into();
        let (bot_id, url, file_url) = endpoints(&self.base_url, &token, self.environment)?;
        Ok(Self {
            bot_id,
            base_url: self.base_url.clone(),
            environment: self.environment,
            url,
            file_url,
            connect_timeout: self.connect_timeout,
            timeout: self.timeout,
            max_response_bytes: self.max_response_bytes,
        })
    }
    /// Prepare one Bot API RPC request. The returned URL contains credentials and must never be logged.
    pub fn request(
        &self,
        method: &str,
        parameters: &[u8],
    ) -> Result<(Url, Duration), TransportError> {
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(TransportError::InvalidMethod);
        }
        let deadline = deadline(self.timeout, method, parameters)?;
        let mut url = self.url.clone();
        url.path_segments_mut()
            .map_err(|()| TransportError::InvalidBaseUrl)?
            .push(method);
        Ok((url, deadline))
    }

    /// Prepare a file download URL (`/file/bot<token>/<file_path>`).
    /// The returned URL contains credentials and must never be logged.
    pub fn file_request(&self, file_path: &str) -> Result<(Url, Duration), TransportError> {
        if file_path.is_empty()
            || file_path.starts_with('/')
            || file_path.ends_with('/')
            || file_path.contains(['\\', '?', '#'])
            || file_path.chars().any(char::is_control)
        {
            return Err(TransportError::InvalidFilePath);
        }
        let mut url = self.file_url.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| TransportError::InvalidBaseUrl)?;
            for segment in file_path.split('/') {
                if segment.is_empty() || segment == "." || segment == ".." {
                    return Err(TransportError::InvalidFilePath);
                }
                segments.push(segment);
            }
        }
        let deadline = self.timeout.unwrap_or(DEFAULT_TIMEOUT);
        Ok((url, deadline))
    }
}

/// Keep Telegram error envelopes intact even on HTTP 4xx or 5xx.
pub fn response(status: u16, body: Vec<u8>) -> Result<Vec<u8>, TransportError> {
    if !(200..300).contains(&status)
        && !serde_json::from_slice::<Value>(&body).is_ok_and(|v| v["ok"] == false)
    {
        return Err(TransportError::Status(status));
    }
    Ok(body)
}

/// Plain strings are sent verbatim, structured multipart fields are encoded as JSON.
pub fn text_fields(
    form: &Multipart,
) -> Result<impl Iterator<Item = (String, String)> + use<>, TransportError> {
    let Ok(Value::Object(fields)) = serde_json::from_slice(&form.parameters) else {
        return Err(TransportError::InvalidParameters);
    };
    // Both names and filenames are interpolated into Content-Disposition.
    // Raw multipart calls and custom Request types can bypass generated field names.
    let invalid = |s: &str| s.is_empty() || s.contains(['"', '\\']) || s.contains(char::is_control);
    if fields.keys().any(|name| invalid(name))
        || form.files.iter().any(|(name, file)| {
            invalid(name)
                || invalid(&file.filename)
                || file
                    .mime_type
                    .as_deref()
                    .is_some_and(|mime| !is_valid_mime_type(mime))
        })
    {
        return Err(TransportError::InvalidParameters);
    }
    Ok(fields.into_iter().map(|(name, value)| {
        let text = match value {
            Value::String(s) => s,
            value => value.to_string(),
        };
        (name, text)
    }))
}

fn endpoints(
    base: &str,
    token: &str,
    environment: TelegramEnvironment,
) -> Result<(i64, Url, Url), TransportError> {
    let (id, secret) = token.split_once(':').ok_or(TransportError::InvalidToken)?;
    if id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
        || secret.is_empty()
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(TransportError::InvalidToken);
    }
    let bot_id = id
        .parse::<i64>()
        .map_err(|_| TransportError::InvalidToken)?;
    if bot_id <= 0 {
        return Err(TransportError::InvalidToken);
    }
    let mut base_url = Url::parse(base).map_err(|_| TransportError::InvalidBaseUrl)?;
    let host = base_url.host_str().ok_or(TransportError::InvalidBaseUrl)?;
    let local = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !(base_url.scheme() == "https" || (base_url.scheme() == "http" && local))
        || !base_url.username().is_empty()
        || base_url.password().is_some()
        || base_url.query().is_some()
        || base_url.fragment().is_some()
    {
        return Err(TransportError::InvalidBaseUrl);
    }
    base_url
        .path_segments_mut()
        .map_err(|()| TransportError::InvalidBaseUrl)?
        .pop_if_empty();
    let bot_segment = format!("bot{token}");
    let mut api_url = base_url.clone();
    {
        let mut segments = api_url
            .path_segments_mut()
            .map_err(|()| TransportError::InvalidBaseUrl)?;
        segments.push(&bot_segment);
        if environment.is_test() {
            segments.push("test");
        }
    }
    let mut file_url = base_url;
    {
        let mut segments = file_url
            .path_segments_mut()
            .map_err(|()| TransportError::InvalidBaseUrl)?;
        segments.push("file").push(&bot_segment);
        if environment.is_test() {
            segments.push("test");
        }
    }
    Ok((bot_id, api_url, file_url))
}

fn check_timeout(timeout: Duration) -> Result<(), TransportError> {
    if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
        return Err(TransportError::InvalidTimeout);
    }
    Ok(())
}

fn deadline(
    configured: Option<Duration>,
    method: &str,
    parameters: &[u8],
) -> Result<Duration, TransportError> {
    let default = configured.unwrap_or(DEFAULT_TIMEOUT);
    if method != GetUpdates::METHOD {
        return Ok(default);
    }
    let Ok(Value::Object(fields)) = serde_json::from_slice(parameters) else {
        return Err(TransportError::InvalidParameters);
    };
    let Some(seconds) = fields.get("timeout") else {
        return Ok(default);
    };
    let seconds = seconds.as_u64().ok_or(TransportError::InvalidTimeout)?;
    if seconds == 0 {
        return Ok(default);
    }
    let minimum = Duration::from_secs(seconds)
        .checked_add(POLL_MARGIN)
        .ok_or(TransportError::InvalidTimeout)?;
    check_timeout(minimum)?;
    if let Some(configured) = configured
        && configured < minimum
    {
        return Err(TransportError::PollTimeout {
            configured,
            minimum,
        });
    }
    Ok(default.max(minimum))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadlines_cover_polling_and_allow_short_requests() {
        let short = Duration::from_secs(2);
        let poll = br#"{"timeout":60}"#;
        let expected = Duration::from_secs(65);
        assert_eq!(
            deadline(None, "getUpdates", poll).expect("automatic margin"),
            expected
        );
        assert_eq!(
            deadline(Some(expected), "getUpdates", poll).expect("exact margin"),
            expected
        );
        assert_eq!(
            deadline(None, "getUpdates", b"{}").expect("short poll"),
            DEFAULT_TIMEOUT
        );
        assert_eq!(
            deadline(Some(short), "getUpdates", br#"{"timeout":0}"#).expect("short poll"),
            short
        );
        assert_eq!(
            deadline(Some(short), "sendMessage", poll).expect("unrelated field"),
            short
        );
        for bad in [
            br#"{"timeout":-1}"#.as_slice(),
            br#"{"timeout":18446744073709551615}"#,
        ] {
            assert!(matches!(
                deadline(None, "getUpdates", bad),
                Err(TransportError::InvalidTimeout)
            ));
        }
    }

    #[test]
    fn test_environment_and_with_token_route_to_expected_urls() {
        let mut cfg = Config::new("42:secret_a".to_owned());
        cfg.environment = TelegramEnvironment::Test;
        let ep = cfg.validate().expect("valid test endpoint");
        assert_eq!(ep.bot_id(), 42);
        assert_eq!(ep.environment(), TelegramEnvironment::Test);
        let (rpc, _) = ep.request("getMe", b"{}").expect("rpc");
        assert_eq!(
            rpc.as_str(),
            "https://api.telegram.org/bot42:secret_a/test/getMe"
        );
        let (file, _) = ep.file_request("photos/a.jpg").expect("file");
        assert_eq!(
            file.as_str(),
            "https://api.telegram.org/file/bot42:secret_a/test/photos/a.jpg"
        );

        let sibling = ep.with_token("99:secret_b").expect("sibling endpoint");
        assert_eq!(sibling.bot_id(), 99);
        assert_eq!(sibling.environment(), TelegramEnvironment::Test);
        let (rpc2, _) = sibling.request("sendMessage", b"{}").expect("rpc2");
        assert_eq!(
            rpc2.as_str(),
            "https://api.telegram.org/bot99:secret_b/test/sendMessage"
        );
    }
}
