//! Async Telegram Bot API client for an application with a Tokio runtime.
//!
//! The application owns the runtime. Enable its I/O and time drivers. Each clone
//! of the client shares the connection pool. No update loop or retries are started.
//!
//! ```no_run
//! use relega_telegram_reqwest::client::Execute;
//! use relega_telegram_reqwest::client::requests::GetMe;
//! use relega_telegram_reqwest::telegram;
//!
//! # async fn run(token: String) -> Result<(), Box<dyn std::error::Error>> {
//! let api = telegram(token)?;
//! let me = api.execute(GetMe::new()).await?;
//! println!("{}", me.first_name);
//! # Ok(()) }
//! ```

mod builder;

use std::fmt;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body as HttpBody, Frame};
use relega_telegram_client::download::{DownloadBody, DownloadOptions, FileDownload};
use relega_telegram_client::{
    ByteStream, Client, InputSource, Multipart, StreamError, Transport, TransportErrorKind,
};
use relega_telegram_http::Endpoint;
pub use relega_telegram_http::{TelegramEnvironment, TransportError};
use reqwest::header::CONTENT_TYPE;
use reqwest::multipart::{Form, Part};
use reqwest::{Body, Client as HttpClient, Error as HttpError, RequestBuilder, Response};
use tokio::fs::File as TokioFile;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::runtime::Handle;

pub use builder::Builder;
pub use relega_telegram_client as client;

const UPLOAD_CHUNK_SIZE: usize = 64 * 1024;

/// The standard client. For generic application code, depend on [`client::Execute`].
pub type Telegram = Client<ReqwestTransport>;

/// Create a pooled client for Telegram's public endpoint with automatic
/// `answerCallbackQuery` tracking enabled, without sending any request.
pub fn telegram(token: impl Into<String>) -> Result<Telegram, TransportError> {
    ReqwestTransport::builder(token)
        .build()
        .map(|transport| Client::new(transport).with_callback_answer_tracking())
}

/// A single bot's HTTP transport. Its URL contains credentials and is never formatted.
#[derive(Clone)]
pub struct ReqwestTransport {
    http: HttpClient,
    endpoint: Endpoint,
}

impl fmt::Debug for ReqwestTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReqwestTransport").finish_non_exhaustive()
    }
}

fn network_error(error: &HttpError) -> TransportError {
    // Even the source of a reqwest::Error can contain a credential-bearing URL.
    if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_connect() {
        TransportError::Connect
    } else {
        TransportError::Network
    }
}

/// Bridges a `Pin<Box<dyn ByteStream>>` into a `Send + Sync` `http_body::Body`
/// without buffering. Dropping the HTTP request immediately drops the stream.
struct StreamBody {
    stream: Mutex<Option<Pin<Box<dyn ByteStream>>>>,
}

impl HttpBody for StreamBody {
    type Data = Bytes;
    type Error = StreamError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let mut guard = self.stream.lock().expect("upload stream lock poisoned");
        let Some(stream) = guard.as_mut() else {
            return Poll::Ready(None);
        };
        match stream.as_mut().poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                *guard = None;
                Poll::Ready(None)
            }
            Poll::Ready(Some(Ok(chunk))) => Poll::Ready(Some(Ok(Frame::data(Bytes::from(chunk))))),
            Poll::Ready(Some(Err(err))) => {
                *guard = None;
                Poll::Ready(Some(Err(err)))
            }
        }
    }
}

/// Streams a `tokio::fs::File` in bounded 64 KiB chunks as a `Send + Sync` `http_body::Body`.
struct FileBody {
    file: Mutex<Option<Pin<Box<TokioFile>>>>,
}

impl HttpBody for FileBody {
    type Data = Bytes;
    type Error = StreamError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let mut guard = self.file.lock().expect("upload file lock poisoned");
        let Some(file) = guard.as_mut() else {
            return Poll::Ready(None);
        };
        let mut buf = vec![0_u8; UPLOAD_CHUNK_SIZE];
        let mut read_buf = ReadBuf::new(&mut buf);
        match file.as_mut().poll_read(cx, &mut read_buf) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(())) => {
                let n = read_buf.filled().len();
                if n == 0 {
                    *guard = None;
                    Poll::Ready(None)
                } else {
                    buf.truncate(n);
                    Poll::Ready(Some(Ok(Frame::data(Bytes::from(buf)))))
                }
            }
            Poll::Ready(Err(err)) => {
                *guard = None;
                Poll::Ready(Some(Err(StreamError::new(format!(
                    "upload file read error: {}",
                    err.kind()
                )))))
            }
        }
    }
}

type ChunkFuture =
    Pin<Box<dyn Future<Output = (Response, Result<Option<Bytes>, HttpError>)> + Send>>;

enum ResponseStreamState {
    Idle(Option<Response>),
    Reading(ChunkFuture),
    Done,
}

/// Streams a `reqwest::Response` chunk by chunk with bounded memory and no credential leaks.
struct ResponseByteStream {
    state: ResponseStreamState,
}

impl ResponseByteStream {
    fn new(response: Response) -> Self {
        Self {
            state: ResponseStreamState::Idle(Some(response)),
        }
    }
}

impl ByteStream for ResponseByteStream {
    fn poll_next(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, StreamError>>> {
        let this = self.get_mut();
        loop {
            match &mut this.state {
                ResponseStreamState::Done => return Poll::Ready(None),
                ResponseStreamState::Idle(slot) => {
                    let Some(mut response) = slot.take() else {
                        this.state = ResponseStreamState::Done;
                        return Poll::Ready(None);
                    };
                    let fut = Box::pin(async move {
                        let chunk = response.chunk().await;
                        (response, chunk)
                    });
                    this.state = ResponseStreamState::Reading(fut);
                }
                ResponseStreamState::Reading(fut) => match fut.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready((response, Ok(Some(bytes)))) => {
                        this.state = ResponseStreamState::Idle(Some(response));
                        if bytes.is_empty() {
                            continue;
                        }
                        return Poll::Ready(Some(Ok(bytes.to_vec())));
                    }
                    Poll::Ready((_, Ok(None))) => {
                        this.state = ResponseStreamState::Done;
                        return Poll::Ready(None);
                    }
                    Poll::Ready((_, Err(err))) => {
                        this.state = ResponseStreamState::Done;
                        let mapped = network_error(&err);
                        return Poll::Ready(Some(Err(StreamError::with_transient(
                            mapped.to_string(),
                            mapped.is_transient(),
                        ))));
                    }
                },
            }
        }
    }
}

impl ReqwestTransport {
    /// Customize the endpoint, deadlines or HTTP connection pool before use.
    pub fn builder(token: impl Into<String>) -> Builder {
        Builder::new(token.into())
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

    /// Create a transport for another bot `token` reusing the same pooled [`reqwest::Client`],
    /// base URL, environment, timeouts, and response limit.
    pub fn with_token(&self, token: impl Into<String>) -> Result<Self, TransportError> {
        let endpoint = self.endpoint.with_token(token)?;
        Ok(Self {
            http: self.http.clone(),
            endpoint,
        })
    }

    fn post(&self, method: &str, parameters: &[u8]) -> Result<RequestBuilder, TransportError> {
        let (url, deadline) = self.endpoint.request(method, parameters)?;
        Handle::try_current().map_err(|_| TransportError::MissingRuntime)?;
        Ok(self.http.post(url).timeout(deadline))
    }

    async fn send(&self, request: RequestBuilder) -> Result<Vec<u8>, TransportError> {
        let mut response = request.send().await.map_err(|e| network_error(&e))?;
        let status = response.status();
        let limit = self.endpoint.max_response_bytes;
        if response
            .content_length()
            .is_some_and(|len| len > limit as u64)
        {
            return Err(TransportError::ResponseTooLarge(limit));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| network_error(&e))? {
            if chunk.len() > limit - body.len() {
                return Err(TransportError::ResponseTooLarge(limit));
            }
            body.extend_from_slice(&chunk);
        }
        relega_telegram_http::response(status.as_u16(), body)
    }
}

impl Transport for ReqwestTransport {
    type Error = TransportError;

    /// Returns a diagnostic safe to include in logs.
    fn error_message(cause: &Self::Error) -> String {
        cause.to_string()
    }

    fn is_transient(cause: &Self::Error) -> bool {
        cause.is_transient()
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        cause.error_kind()
    }

    async fn post_json(&self, method: &'static str, body: Vec<u8>) -> Result<Vec<u8>, Self::Error> {
        let request = self
            .post(method, &body)?
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        self.send(request).await
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        Some(async move {
            let request = self.post(method, &form.parameters)?;
            let text_fields: Vec<_> = relega_telegram_http::text_fields(&form)?.collect();
            let mut parts = Form::new();
            for (name, text) in text_fields {
                parts = parts.text(name, text);
            }
            for (name, file) in form.files {
                let (filename, mime_type, source) = file.into_parts();
                let mut part = match source {
                    InputSource::Bytes(bytes) => Part::bytes(bytes),
                    InputSource::Path(path) => {
                        let opened = TokioFile::open(&path)
                            .await
                            .map_err(|_| TransportError::FileIo)?;
                        let meta = opened
                            .metadata()
                            .await
                            .map_err(|_| TransportError::FileIo)?;
                        if !meta.is_file() {
                            return Err(TransportError::FileIo);
                        }
                        let body = Body::wrap(FileBody {
                            file: Mutex::new(Some(Box::pin(opened))),
                        });
                        Part::stream_with_length(body, meta.len())
                    }
                    InputSource::Stream(once) => {
                        let stream = once.take().ok_or(TransportError::NonReplayable)?;
                        let body = Body::wrap(StreamBody {
                            stream: Mutex::new(Some(stream)),
                        });
                        Part::stream(body)
                    }
                    _ => return Err(TransportError::InvalidParameters),
                };
                part = part.file_name(filename);
                if let Some(mime) = mime_type {
                    part = part
                        .mime_str(&mime)
                        .map_err(|_| TransportError::InvalidParameters)?;
                }
                parts = parts.part(name, part);
            }
            self.send(request.multipart(parts)).await
        })
    }
}

impl FileDownload for ReqwestTransport {
    async fn download_file(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> Result<DownloadBody, Self::Error> {
        let (url, deadline) = self.endpoint.file_request(file_path)?;
        Handle::try_current().map_err(|_| TransportError::MissingRuntime)?;
        let response = self
            .http
            .get(url)
            .timeout(deadline)
            .send()
            .await
            .map_err(|e| network_error(&e))?;
        let status = response.status();
        if !status.is_success() {
            return Err(TransportError::Status(status.as_u16()));
        }
        let content_length = response.content_length();
        if let (Some(limit), Some(declared)) = (options.max_bytes, content_length)
            && declared > limit
        {
            return Err(TransportError::ResponseTooLarge(
                usize::try_from(limit).unwrap_or(usize::MAX),
            ));
        }
        Ok(DownloadBody::new(
            content_length,
            ResponseByteStream::new(response),
        ))
    }
}
