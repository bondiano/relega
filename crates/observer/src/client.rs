//! Async HTTP/1.1 + Unix domain socket + SSE client for `relega-inspect`.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST};
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use relega_cluster_net::ClusterTopology;
use relega_inspect::wire::{
    ActionResultResponse, ActorDetailResponse, ActorsListResponse, AuditEntry, CompactShardRequest,
    ErrorResponse, InjectEventRequest, InjectEventResponse, NodeSummaryResponse, PatchStateRequest,
    PatchStateResponse, ReconcileEffectRequest, ResetStateRequest, RetryHeadRequest,
    RoutesResponse, RuntimeEventWire, TapEventWire,
};
use relega_storage::DurableDiagnostics;
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Transport endpoint for a single `relega-inspect` node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// HTTP/1.1 over TCP (typically loopback `127.0.0.1:9091`).
    Tcp {
        /// Target hostname or IP literal.
        host: String,
        /// Target TCP port.
        port: u16,
    },
    /// HTTP/1.1 over a local Unix domain socket.
    #[cfg(unix)]
    Uds {
        /// Filesystem path to the bound socket.
        path: PathBuf,
    },
}

impl Endpoint {
    /// Parse an HTTP URL such as `http://127.0.0.1:9091` or `127.0.0.1:9091`.
    pub fn parse_http_url(raw: &str) -> Result<Self, ClientError> {
        let stripped = raw
            .trim()
            .strip_prefix("http://")
            .unwrap_or_else(|| raw.trim());
        let authority = stripped.split('/').next().unwrap_or("");
        if authority.is_empty() {
            return Err(ClientError::InvalidUrl(raw.to_owned()));
        }
        let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
            let Some((h, p_part)) = rest.split_once("]:") else {
                return Err(ClientError::InvalidUrl(raw.to_owned()));
            };
            let port = p_part
                .parse::<u16>()
                .map_err(|_| ClientError::InvalidUrl(raw.to_owned()))?;
            (h.to_owned(), port)
        } else if let Some((h, p_str)) = authority.rsplit_once(':') {
            let port = p_str
                .parse::<u16>()
                .map_err(|_| ClientError::InvalidUrl(raw.to_owned()))?;
            (h.to_owned(), port)
        } else {
            (authority.to_owned(), 9091)
        };
        if host.is_empty() {
            return Err(ClientError::InvalidUrl(raw.to_owned()));
        }
        Ok(Self::Tcp { host, port })
    }

    fn host_header(&self) -> String {
        match self {
            Self::Tcp { host, port } => format!("{host}:{port}"),
            #[cfg(unix)]
            Self::Uds { .. } => String::from("localhost"),
        }
    }

    /// Short display label for the node switcher bar.
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Tcp { host, port } => format!("{host}:{port}"),
            #[cfg(unix)]
            Self::Uds { path } => path
                .file_name()
                .and_then(|s| s.to_str())
                .map_or_else(|| path.display().to_string(), ToOwned::to_owned),
        }
    }
}

/// Configured target node for the multi-node switcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeTarget {
    /// Display label in the switcher bar.
    pub label: String,
    /// Network or Unix socket endpoint.
    pub endpoint: Endpoint,
    /// Optional Bearer authentication token.
    pub token: Option<String>,
}

/// Errors produced by [`InspectClient`].
#[derive(Debug, Error)]
pub enum ClientError {
    /// Malformed target URL.
    #[error("invalid inspect URL `{0}`")]
    InvalidUrl(String),
    /// Network connection or timeout failure.
    #[error("connection failed: {0}")]
    Connect(String),
    /// HTTP protocol error.
    #[error("HTTP error: {0}")]
    Http(String),
    /// Non-2xx status returned by the inspect server.
    #[error("server returned HTTP {status} ({code}): {message}")]
    Server {
        /// HTTP status code.
        status: u16,
        /// Machine-readable error code.
        code: String,
        /// Safe server message.
        message: String,
    },
    /// JSON decoding error.
    #[error("JSON decode error: {0}")]
    Json(String),
}

/// Filter parameters for `GET /_relega/actors`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActorsQueryParams {
    /// Minimum stuck turn duration in milliseconds.
    pub stuck_ms: Option<u64>,
    /// Minimum mailbox depth.
    pub min_queue: Option<usize>,
    /// Filter by quarantined state.
    pub quarantined: Option<bool>,
    /// Substring search query.
    pub search: String,
    /// Sort column (`"key"`, `"queue"`, `"turns"`, `"errors"`, `"latency"`, `"stuck"`).
    pub sort: &'static str,
}

impl ActorsQueryParams {
    fn to_query_string(&self) -> String {
        let mut qs = String::new();
        let push_sep = |buf: &mut String| {
            if buf.is_empty() {
                buf.push('?');
            } else {
                buf.push('&');
            }
        };
        if let Some(ms) = self.stuck_ms {
            push_sep(&mut qs);
            let _ = write!(qs, "stuck_ms={ms}");
        }
        if let Some(min_q) = self.min_queue {
            push_sep(&mut qs);
            let _ = write!(qs, "min_queue={min_q}");
        }
        if let Some(q) = self.quarantined {
            push_sep(&mut qs);
            let _ = write!(qs, "quarantined={q}");
        }
        if !self.search.trim().is_empty() {
            push_sep(&mut qs);
            let _ = write!(qs, "q={}", percent_encode(self.search.trim()));
        }
        if !self.sort.is_empty() {
            push_sep(&mut qs);
            let _ = write!(qs, "sort={}", self.sort);
        }
        qs
    }
}

/// Decoded Server-Sent Event pushed from a live `/_relega/events` or `/_relega/actors/{key}/tap` stream.
#[derive(Clone, Debug)]
pub enum SseMessage {
    /// Live turn record from a targeted actor tap.
    Tap(TapEventWire),
    /// Structured runtime event from `/_relega/events`.
    Runtime(RuntimeEventWire),
    /// Connection status or error notice.
    Notice(String),
}

/// Lightweight HTTP/1.1 + UDS client for `relega-inspect`.
#[derive(Clone, Debug)]
pub struct InspectClient {
    target: NodeTarget,
}

impl InspectClient {
    /// Construct a client targeting `target`.
    #[must_use]
    pub const fn new(target: NodeTarget) -> Self {
        Self { target }
    }

    /// Borrow the target descriptor.
    #[must_use]
    pub const fn target(&self) -> &NodeTarget {
        &self.target
    }

    /// Fetch `GET /_relega/summary`.
    pub async fn summary(&self) -> Result<NodeSummaryResponse, ClientError> {
        self.get_json("/_relega/summary").await
    }

    /// Fetch `GET /_relega/routes`.
    pub async fn routes(&self) -> Result<RoutesResponse, ClientError> {
        self.get_json("/_relega/routes").await
    }

    /// Fetch `GET /_relega/actors` with filtering and sorting.
    pub async fn actors(
        &self,
        params: &ActorsQueryParams,
    ) -> Result<ActorsListResponse, ClientError> {
        let path = format!("/_relega/actors{}", params.to_query_string());
        self.get_json(&path).await
    }

    /// Fetch `GET /_relega/actors/{key}`.
    pub async fn actor_detail(&self, key: &str) -> Result<ActorDetailResponse, ClientError> {
        let path = format!("/_relega/actors/{}", percent_encode(key));
        self.get_json(&path).await
    }

    /// Call `PATCH /_relega/actors/{key}/state`.
    pub async fn patch_state(
        &self,
        key: &str,
        req: &PatchStateRequest,
    ) -> Result<PatchStateResponse, ClientError> {
        let path = format!("/_relega/actors/{}/state", percent_encode(key));
        self.send_json(Method::PATCH, &path, req).await
    }

    /// Call `POST /_relega/actors/{key}/state/reset`.
    pub async fn reset_state(
        &self,
        key: &str,
        expected_revision: Option<u64>,
    ) -> Result<PatchStateResponse, ClientError> {
        let path = format!("/_relega/actors/{}/state/reset", percent_encode(key));
        self.send_json(
            Method::POST,
            &path,
            &ResetStateRequest { expected_revision },
        )
        .await
    }

    /// Call `POST /_relega/actors/{key}/inject`.
    pub async fn inject_event(
        &self,
        key: &str,
        req: &InjectEventRequest,
    ) -> Result<InjectEventResponse, ClientError> {
        let path = format!("/_relega/actors/{}/inject", percent_encode(key));
        self.send_json(Method::POST, &path, req).await
    }

    /// Call `POST /_relega/actors/{key}/evict`.
    pub async fn evict(&self, key: &str) -> Result<ActionResultResponse, ClientError> {
        let path = format!("/_relega/actors/{}/evict", percent_encode(key));
        self.post_empty(&path).await
    }

    /// Call `POST /_relega/actors/{key}/unquarantine`.
    pub async fn unquarantine(&self, key: &str) -> Result<ActionResultResponse, ClientError> {
        let path = format!("/_relega/actors/{}/unquarantine", percent_encode(key));
        self.post_empty(&path).await
    }

    /// Call `POST /_relega/actors/{key}/cancel-wait`.
    pub async fn cancel_wait(&self, key: &str) -> Result<ActionResultResponse, ClientError> {
        let path = format!("/_relega/actors/{}/cancel-wait", percent_encode(key));
        self.post_empty(&path).await
    }

    /// Fetch `GET /_relega/audit`.
    pub async fn audit(&self, limit: usize) -> Result<Vec<AuditEntry>, ClientError> {
        let path = format!("/_relega/audit?limit={limit}");
        self.get_json(&path).await
    }

    /// Fetch `GET /_relega/durable/diagnostics`.
    pub async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, ClientError> {
        self.get_json("/_relega/durable/diagnostics").await
    }

    /// Call `POST /_relega/durable/reconcile`.
    pub async fn durable_reconcile(
        &self,
        req: &ReconcileEffectRequest,
    ) -> Result<ActionResultResponse, ClientError> {
        self.send_json(Method::POST, "/_relega/durable/reconcile", req)
            .await
    }

    /// Call `POST /_relega/durable/retry-head`.
    pub async fn durable_retry_head(
        &self,
        address: &str,
    ) -> Result<ActionResultResponse, ClientError> {
        self.send_json(
            Method::POST,
            "/_relega/durable/retry-head",
            &RetryHeadRequest {
                address: address.to_owned(),
            },
        )
        .await
    }

    /// Fetch `GET /_relega/cluster/topology`.
    pub async fn cluster_topology(&self) -> Result<ClusterTopology, ClientError> {
        self.get_json("/_relega/cluster/topology").await
    }

    /// Call `POST /_relega/cluster/compact`.
    pub async fn cluster_compact(
        &self,
        req: &CompactShardRequest,
    ) -> Result<ActionResultResponse, ClientError> {
        self.send_json(Method::POST, "/_relega/cluster/compact", req)
            .await
    }

    /// Spawn a background SSE reader task streaming `/_relega/events` or `/_relega/actors/{key}/tap`.
    #[must_use]
    pub fn spawn_sse(&self, path: String, tx: mpsc::Sender<SseMessage>) -> JoinHandle<()> {
        let client = self.clone();
        tokio::spawn(async move {
            if let Err(err) = client.run_sse_loop(&path, &tx).await {
                let _ = tx
                    .send(SseMessage::Notice(format!("SSE ended: {err}")))
                    .await;
            }
        })
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let (status, bytes) = self.request_raw(Method::GET, path, None).await?;
        decode_response(status, &bytes)
    }

    async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let (status, bytes) = self.request_raw(Method::POST, path, None).await?;
        decode_response(status, &bytes)
    }

    async fn send_json<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &Req,
    ) -> Result<Resp, ClientError> {
        let payload = serde_json::to_vec(body).map_err(|e| ClientError::Json(e.to_string()))?;
        let (status, bytes) = self.request_raw(method, path, Some(payload)).await?;
        decode_response(status, &bytes)
    }

    async fn request_raw(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<(StatusCode, Bytes), ClientError> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, self.target.endpoint.host_header());
        if let Some(tok) = &self.target.token {
            builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
        }
        let req = if let Some(bytes) = body {
            builder
                .header(CONTENT_TYPE, "application/json")
                .body(Full::new(Bytes::from(bytes)))
                .map_err(|e| ClientError::Http(e.to_string()))?
        } else {
            builder
                .body(Full::new(Bytes::new()))
                .map_err(|e| ClientError::Http(e.to_string()))?
        };

        let mut sender = self.connect_http1().await?;
        let resp = timeout(REQUEST_TIMEOUT, sender.send_request(req))
            .await
            .map_err(|_| ClientError::Connect(String::from("request timed out")))?
            .map_err(|e| ClientError::Http(e.to_string()))?;
        let status = resp.status();
        let collected = timeout(REQUEST_TIMEOUT, resp.into_body().collect())
            .await
            .map_err(|_| ClientError::Connect(String::from("body read timed out")))?
            .map_err(|e| ClientError::Http(e.to_string()))?;
        Ok((status, collected.to_bytes()))
    }

    async fn run_sse_loop(
        &self,
        path: &str,
        tx: &mpsc::Sender<SseMessage>,
    ) -> Result<(), ClientError> {
        let mut builder = Request::builder()
            .method(Method::GET)
            .uri(path)
            .header(HOST, self.target.endpoint.host_header())
            .header(ACCEPT, "text/event-stream");
        if let Some(tok) = &self.target.token {
            builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
        }
        let req = builder
            .body(Full::new(Bytes::new()))
            .map_err(|e| ClientError::Http(e.to_string()))?;
        let mut sender = self.connect_http1().await?;
        let resp = timeout(REQUEST_TIMEOUT, sender.send_request(req))
            .await
            .map_err(|_| ClientError::Connect(String::from("SSE connect timed out")))?
            .map_err(|e| ClientError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ClientError::Server {
                status: resp.status().as_u16(),
                code: String::from("sse_error"),
                message: format!("SSE stream rejected with {}", resp.status()),
            });
        }
        let _ = tx
            .send(SseMessage::Notice(format!("Connected to {path}")))
            .await;

        let mut body = resp.into_body();
        let mut buf = String::new();
        let mut event_name = String::new();
        let mut data_buf = String::new();

        while let Some(frame_res) = body.frame().await {
            let frame = frame_res.map_err(|e| ClientError::Http(e.to_string()))?;
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(nl) = buf.find('\n') {
                let raw_line = buf[..nl].trim_end_matches('\r').to_owned();
                buf.drain(..=nl);
                if raw_line.is_empty() {
                    if !data_buf.is_empty() {
                        if let Some(msg) = parse_sse_frame(&event_name, &data_buf)
                            && tx.send(msg).await.is_err()
                        {
                            return Ok(());
                        }
                        event_name.clear();
                        data_buf.clear();
                    }
                    continue;
                }
                if let Some(ev) = raw_line.strip_prefix("event:") {
                    event_name = ev.trim().to_owned();
                } else if let Some(data) = raw_line.strip_prefix("data:") {
                    if !data_buf.is_empty() {
                        data_buf.push('\n');
                    }
                    data_buf.push_str(data.trim_start());
                }
            }
        }
        Ok(())
    }

    async fn connect_http1(&self) -> Result<http1::SendRequest<Full<Bytes>>, ClientError> {
        match &self.target.endpoint {
            Endpoint::Tcp { host, port } => {
                let addr = format!("{host}:{port}");
                let stream = timeout(REQUEST_TIMEOUT, TcpStream::connect(&addr))
                    .await
                    .map_err(|_| ClientError::Connect(format!("timeout connecting to {addr}")))?
                    .map_err(|e| ClientError::Connect(e.to_string()))?;
                let (sender, conn) = http1::handshake(TokioIo::new(stream))
                    .await
                    .map_err(|e| ClientError::Http(e.to_string()))?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(sender)
            }
            #[cfg(unix)]
            Endpoint::Uds { path } => {
                let stream = timeout(REQUEST_TIMEOUT, UnixStream::connect(path))
                    .await
                    .map_err(|_| {
                        ClientError::Connect(format!("timeout connecting to {}", path.display()))
                    })?
                    .map_err(|e| ClientError::Connect(e.to_string()))?;
                let (sender, conn) = http1::handshake(TokioIo::new(stream))
                    .await
                    .map_err(|e| ClientError::Http(e.to_string()))?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(sender)
            }
        }
    }
}

fn decode_response<T: DeserializeOwned>(
    status: StatusCode,
    bytes: &[u8],
) -> Result<T, ClientError> {
    if !status.is_success() {
        let (code, message) = serde_json::from_slice::<ErrorResponse>(bytes).map_or_else(
            |_| {
                (
                    status.canonical_reason().unwrap_or("error").to_owned(),
                    String::from_utf8_lossy(bytes).into_owned(),
                )
            },
            |e| (e.code, e.message),
        );
        return Err(ClientError::Server {
            status: status.as_u16(),
            code,
            message,
        });
    }
    serde_json::from_slice(bytes).map_err(|e| ClientError::Json(e.to_string()))
}

fn parse_sse_frame(event_name: &str, data: &str) -> Option<SseMessage> {
    match event_name {
        "tap" => serde_json::from_str::<TapEventWire>(data)
            .ok()
            .map(SseMessage::Tap),
        "runtime" => serde_json::from_str::<RuntimeEventWire>(data)
            .ok()
            .map(SseMessage::Runtime),
        _ => serde_json::from_str::<TapEventWire>(data)
            .map(SseMessage::Tap)
            .or_else(|_| serde_json::from_str::<RuntimeEventWire>(data).map(SseMessage::Runtime))
            .ok(),
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
