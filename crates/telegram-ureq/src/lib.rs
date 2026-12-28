//! Synchronous Telegram client with an application-owned connection pool.
//!
//! `execute_sync` blocks the calling thread. This adapter does not need Tokio.
//! Keep low-level HTTP logging disabled because the path contains the bot token.
//!
//! ```no_run
//! use relega_telegram_ureq::client::requests::GetMe;
//! use relega_telegram_ureq::telegram;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let api = telegram(std::env::var("BOT_TOKEN")?)?;
//! let me = api.execute_sync(GetMe::new())?;
//! println!("{}", me.first_name);
//! # Ok(()) }
//! ```

use std::fmt;
use std::io::{self, ErrorKind, Read};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

pub use relega_telegram_client as client;
use relega_telegram_client::download::{DownloadOptions, SyncDownloadBody, SyncFileDownload};
use relega_telegram_client::{
    ByteStream, Client, InputSource, Multipart, SyncTransport, TransportErrorKind,
};
use relega_telegram_http::{Config, Endpoint};
pub use relega_telegram_http::{TelegramEnvironment, TransportError};
use ureq::{
    Agent, AsSendBody, Error as HttpError, RequestBuilder,
    tls::{RootCerts, TlsConfig, TlsProvider},
    typestate::WithBody,
    unversioned::multipart::{Form, Part},
};

/// Typed client for blocking calls.
pub type Telegram = Client<UreqTransport>;

/// Create a pooled client without contacting the server.
pub fn telegram(token: impl Into<String>) -> Result<Telegram, TransportError> {
    UreqTransport::builder(token).build().map(Client::new)
}

/// HTTP settings for one bot. Credentials are excluded from diagnostics.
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
    /// Use a trusted HTTPS endpoint or loopback HTTP address, with an optional prefix.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.config.base_url = url.into();
        self
    }

    /// Select Telegram's production or test DC environment (`/bot<token>/test/<method>`).
    pub const fn environment(mut self, environment: TelegramEnvironment) -> Self {
        self.config.environment = environment;
        self
    }

    /// Limit connection establishment. Defaults to ten seconds.
    pub const fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.config.connect_timeout = timeout;
        self
    }

    /// Limit the exchange including reading the body. The automatic deadline
    /// is 30 seconds or the long poll timeout plus five seconds, whichever is longer.
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = Some(timeout);
        self
    }

    /// Limit buffered response bodies, including chunked responses. Defaults to 16 MiB.
    pub const fn max_response_bytes(mut self, limit: usize) -> Self {
        self.config.max_response_bytes = limit;
        self
    }

    /// Create a pool with platform TLS roots, no automatic proxy discovery or redirects.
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
        Ok(UreqTransport { agent, endpoint })
    }
}

/// Blocking HTTP transport. Clones reuse the same agent and connection pool.
#[derive(Clone)]
pub struct UreqTransport {
    agent: Agent,
    endpoint: Endpoint,
}

impl fmt::Debug for UreqTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UreqTransport").finish_non_exhaustive()
    }
}

// Never keep raw ureq errors. They can contain the bot URL and the request body.
fn network_error(error: &HttpError) -> TransportError {
    match error {
        HttpError::Timeout(_) => TransportError::Timeout,
        HttpError::HostNotFound | HttpError::ConnectionFailed => TransportError::Connect,
        HttpError::Io(e) if e.kind() == ErrorKind::TimedOut => TransportError::Timeout,
        HttpError::Io(e) if e.kind() == ErrorKind::ConnectionRefused => TransportError::Connect,
        HttpError::BadUri(_) | HttpError::Http(_) => TransportError::InvalidBaseUrl,
        HttpError::StatusCode(status) => TransportError::Status(*status),
        _ => TransportError::Network,
    }
}

/// Adapts a ready/blocking [`ByteStream`] (such as `InputFile::reader`) to `std::io::Read`.
struct SyncStreamReader {
    stream: Pin<Box<dyn ByteStream>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for SyncStreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                if self.pos == self.buf.len() {
                    self.buf.clear();
                    self.pos = 0;
                }
                return Ok(n);
            }
            let mut cx = Context::from_waker(Waker::noop());
            match self.stream.as_mut().poll_next(&mut cx) {
                Poll::Ready(None) => return Ok(0),
                Poll::Ready(Some(Ok(chunk))) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Poll::Ready(Some(Err(err))) => {
                    return Err(io::Error::other(err.message().to_owned()));
                }
                Poll::Pending => {
                    return Err(io::Error::new(
                        ErrorKind::WouldBlock,
                        "async-only upload stream cannot be polled synchronously; use InputFile::reader or an async transport",
                    ));
                }
            }
        }
    }
}

impl UreqTransport {
    /// Customize the address, timeouts and response limit.
    pub fn builder(token: impl Into<String>) -> Builder {
        Builder {
            config: Config::new(token.into()),
        }
    }

    /// Numeric bot ID parsed from this transport's bot token.
    #[must_use]
    pub const fn bot_id(&self) -> i64 {
        self.endpoint.bot_id()
    }

    /// Configured Telegram environment (`Production` or `Test`).
    #[must_use]
    pub const fn environment(&self) -> TelegramEnvironment {
        self.endpoint.environment()
    }

    /// Create a transport for another bot `token` reusing the same pooled [`ureq::Agent`],
    /// base URL, environment, timeouts, and response limit.
    pub fn with_token(&self, token: impl Into<String>) -> Result<Self, TransportError> {
        let endpoint = self.endpoint.with_token(token)?;
        Ok(Self {
            agent: self.agent.clone(),
            endpoint,
        })
    }

    fn post(
        &self,
        method: &str,
        parameters: &[u8],
    ) -> Result<RequestBuilder<WithBody>, TransportError> {
        let (url, deadline) = self.endpoint.request(method, parameters)?;
        Ok(self
            .agent
            .post(url.as_str())
            .config()
            .timeout_global(Some(deadline))
            .build())
    }

    fn send(
        &self,
        request: RequestBuilder<WithBody>,
        body: impl AsSendBody,
    ) -> Result<Vec<u8>, TransportError> {
        let mut response = request.send(body).map_err(|error| network_error(&error))?;
        let limit = self.endpoint.max_response_bytes;
        if response
            .body()
            .content_length()
            .is_some_and(|len| len > limit as u64)
        {
            return Err(TransportError::ResponseTooLarge(limit));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit as u64)
            .read_to_vec()
            .map_err(|error| match error {
                HttpError::BodyExceedsLimit(_) => TransportError::ResponseTooLarge(limit),
                _ => network_error(&error),
            })?;
        relega_telegram_http::response(response.status().as_u16(), bytes)
    }

    fn upload(&self, method: &str, form: Multipart) -> Result<Vec<u8>, TransportError> {
        let request = self.post(method, &form.parameters)?;
        let fields: Vec<_> = relega_telegram_http::text_fields(&form)?.collect();
        let mut owned_bytes = Vec::new();
        let mut specs = Vec::with_capacity(form.files.len());
        for (name, file) in form.files {
            let (filename, mime_type, source) = file.into_parts();
            let kind = match source {
                InputSource::Bytes(bytes) => {
                    let index = owned_bytes.len();
                    owned_bytes.push(bytes);
                    UploadPartKind::Bytes(index)
                }
                InputSource::Path(path) => {
                    let file_part = Part::file(&path).map_err(|_| TransportError::FileIo)?;
                    UploadPartKind::Ready(Some(Box::new(file_part)))
                }
                InputSource::Stream(once) => {
                    let stream = once.take().ok_or(TransportError::NonReplayable)?;
                    let reader = SyncStreamReader {
                        stream,
                        buf: Vec::new(),
                        pos: 0,
                    };
                    UploadPartKind::Ready(Some(Box::new(Part::owned_reader(reader))))
                }
                _ => return Err(TransportError::InvalidParameters),
            };
            specs.push(UploadSpec {
                name,
                filename,
                mime_type,
                kind,
            });
        }
        let mut parts = Form::new();
        for (name, value) in &fields {
            parts = parts.text(name, value);
        }
        for spec in &mut specs {
            let mut part = match &mut spec.kind {
                UploadPartKind::Bytes(idx) => Part::bytes(&owned_bytes[*idx]),
                UploadPartKind::Ready(slot) => {
                    *slot.take().ok_or(TransportError::InvalidParameters)?
                }
            };
            part = part.file_name(&spec.filename);
            if let Some(mime) = spec.mime_type.as_deref() {
                part = part
                    .mime_str(mime)
                    .map_err(|_| TransportError::InvalidParameters)?;
            }
            parts = parts.part(&spec.name, part);
        }
        self.send(request, parts)
    }
}

struct UploadSpec<'a> {
    name: String,
    filename: String,
    mime_type: Option<String>,
    kind: UploadPartKind<'a>,
}

enum UploadPartKind<'a> {
    Bytes(usize),
    Ready(Option<Box<Part<'a>>>),
}

impl SyncTransport for UreqTransport {
    type Error = TransportError;

    fn error_message(cause: &Self::Error) -> String {
        cause.to_string()
    }

    fn is_transient(cause: &Self::Error) -> bool {
        cause.is_transient()
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        cause.error_kind()
    }

    fn post_json(&self, method: &'static str, body: Vec<u8>) -> Result<Vec<u8>, Self::Error> {
        let request = self.post(method, &body)?.content_type("application/json");
        self.send(request, body)
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<Result<Vec<u8>, Self::Error>> {
        Some(self.upload(method, form))
    }
}

impl SyncFileDownload for UreqTransport {
    fn download_file_sync(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> Result<SyncDownloadBody, Self::Error> {
        let (url, deadline) = self.endpoint.file_request(file_path)?;
        let response = self
            .agent
            .get(url.as_str())
            .config()
            .timeout_global(Some(deadline))
            .build()
            .call()
            .map_err(|error| network_error(&error))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(TransportError::Status(status));
        }
        let content_length = response.body().content_length();
        if let (Some(limit), Some(declared)) = (options.max_bytes, content_length)
            && declared > limit
        {
            return Err(TransportError::ResponseTooLarge(
                usize::try_from(limit).unwrap_or(usize::MAX),
            ));
        }
        let reader = response.into_body().into_reader();
        Ok(SyncDownloadBody::new(content_length, reader))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_uses_verified_platform_tls_and_diagnostics_hide_credentials() {
        let token = "123:secret";
        let builder = UreqTransport::builder(token).base_url("https://example.org/private");
        let debug = format!("{builder:?}");
        let transport = builder.build().expect("verified TLS");
        let cfg = transport.agent.config();
        assert_eq!(cfg.tls_config().provider(), TlsProvider::NativeTls);
        assert!(matches!(
            cfg.tls_config().root_certs(),
            RootCerts::PlatformVerifier
        ));
        assert!(!cfg.tls_config().disable_verification());
        assert!(cfg.proxy().is_none());
        assert_eq!(cfg.max_redirects(), 0);
        let debug = format!("{debug} {transport:?}");
        assert!(!debug.contains(token) && !debug.contains("private"));
    }

    #[test]
    fn fails_before_io_for_invalid_credentials_urls_and_calls() {
        assert!(matches!(
            telegram("invalid"),
            Err(TransportError::InvalidToken)
        ));
        assert!(matches!(
            UreqTransport::builder("123:secret")
                .base_url("http://example.org")
                .build(),
            Err(TransportError::InvalidBaseUrl)
        ));
        let transport = UreqTransport::builder("123:secret")
            .build()
            .expect("transport");
        assert!(matches!(
            transport.post_json("../getMe", vec![]),
            Err(TransportError::InvalidMethod)
        ));
        assert!(matches!(
            transport.post_multipart(
                "sendPhoto",
                Multipart {
                    parameters: br#"{"text\r\nX-Test: value":1}"#.to_vec(),
                    files: vec![],
                }
            ),
            Some(Err(TransportError::InvalidParameters))
        ));
    }
}
