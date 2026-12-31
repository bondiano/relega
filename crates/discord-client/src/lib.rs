//! Transport-independent `#![no_std]` + `alloc` Discord REST API v10 client.
//!
//! Mirrors `relega-telegram-client`: every generated REST operation implements
//! [`Request`] with its HTTP method, route template, rate-limit [`MajorParam`],
//! authentication requirement, idempotency flag, request body encoding, and
//! typed output. Plug in `relega-discord-reqwest`, `relega-discord-ureq`, or a
//! custom in-memory mock transport.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod cdn;
pub mod error;
pub mod files;
pub mod generated;

#[cfg(test)]
mod contract;

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::future::Future;

use relega_discord_types::{AuthMode, HttpMethod, MajorParamKind, Snowflake};
use serde::de::DeserializeOwned;

pub use error::{ClientError, DiscordApiError, DiscordErrorKind};
pub use files::DiscordFile;
pub use generated::requests;
pub use relega_discord_types as types;
pub use relega_discord_types::models;

/// Major parameter value used by `relega-discord-ratelimit` to shard per-route buckets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum MajorParam {
    /// Route has no major parameter (`global` per-route bucket).
    #[default]
    None,
    /// Sharded by channel Snowflake ID.
    Channel(Snowflake),
    /// Sharded by guild Snowflake ID.
    Guild(Snowflake),
    /// Sharded by webhook Snowflake ID (and optional webhook token).
    Webhook {
        /// Webhook ID.
        id: Snowflake,
        /// Optional webhook token segment.
        token: Option<String>,
    },
    /// Sharded by interaction token (not subject to standard global bucket).
    Interaction(String),
}

/// Serialized HTTP request body passed to a [`Transport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestBody {
    /// No HTTP body (e.g. `GET`, `DELETE`, or empty `POST`).
    Empty,
    /// `application/json` UTF-8 JSON bytes.
    Json(Vec<u8>),
    /// `application/x-www-form-urlencoded` key/value pairs.
    Form(Vec<(Cow<'static, str>, String)>),
    /// `multipart/form-data` carrying optional `payload_json` plus indexed `files[N]` parts.
    Multipart {
        /// Optional JSON metadata payload sent as `payload_json`.
        payload_json: Option<Vec<u8>>,
        /// Uploaded file attachments sent as `files[0]`, `files[1]`, ...
        files: Vec<DiscordFile>,
    },
}

/// Wire-ready Discord REST request produced by [`Request::prepare`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedRequest {
    /// Stable `OpenAPI` `operationId` (e.g. `"create_message"`).
    pub operation_id: &'static str,
    /// HTTP verb.
    pub method: HttpMethod,
    /// `OpenAPI` path template (used as the per-route rate-limit key).
    pub route_template: Cow<'static, str>,
    /// Concrete API v10 path relative to `https://discord.com/api/v10` (starts with `/`).
    pub path: String,
    /// Query string parameters.
    pub query: Vec<(Cow<'static, str>, String)>,
    /// Rate-limit major parameter value.
    pub major_param: MajorParam,
    /// Required authentication mode.
    pub auth: AuthMode,
    /// Whether replaying this operation on transient failure is safe.
    pub is_idempotent: bool,
    /// Optional `X-Audit-Log-Reason` header value.
    pub audit_log_reason: Option<String>,
    /// Serialized request body.
    pub body: RequestBody,
}

/// Raw HTTP response returned by a [`Transport`] to [`Client`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawResponse {
    /// HTTP status code (e.g. `200`, `201`, `204`, `429`).
    pub status: u16,
    /// Raw response body bytes.
    pub body: Vec<u8>,
}

/// Response decoding strategy for a typed [`Request`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseKind {
    /// JSON payload decoded via `serde_json`.
    Json,
    /// Empty body (`204 No Content` or ignored payload).
    Empty,
    /// Raw bytes (`image/png`, etc.).
    Bytes,
    /// UTF-8 plain text (`text/csv`, etc.).
    Text,
}

/// Typed Discord REST API v10 operation.
pub trait Request: Sized {
    /// `OpenAPI` `operationId`.
    const OPERATION_ID: &'static str;
    /// HTTP method (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`).
    const HTTP_METHOD: HttpMethod;
    /// `OpenAPI` path template (for per-route rate-limit bucketing).
    const ROUTE_TEMPLATE: &'static str;
    /// Major parameter category for per-route rate limiting.
    const MAJOR_PARAM_KIND: MajorParamKind;
    /// Required authentication mode.
    const AUTH: AuthMode;
    /// Whether retrying after a transient error is safe.
    const IS_IDEMPOTENT: bool;
    /// Expected response wire format.
    const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
    /// Decoded typed output returned by [`Client::execute`].
    type Output: DecodeResponse;

    /// Serialize this typed operation into a wire-ready [`PreparedRequest`].
    fn prepare(self) -> Result<PreparedRequest, serde_json::Error>;
}

/// Trait decoding a [`RawResponse`] into a typed request `Output`.
pub trait DecodeResponse: Sized {
    /// Decode a successful (`2xx`) HTTP response body.
    fn decode_response(raw: RawResponse) -> Result<Self, serde_json::Error>;
}

impl DecodeResponse for () {
    fn decode_response(_raw: RawResponse) -> Result<Self, serde_json::Error> {
        Ok(())
    }
}

/// Marker newtype for raw binary responses (e.g. `image/png` guild widget).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawBytes(pub Vec<u8>);

impl DecodeResponse for RawBytes {
    fn decode_response(raw: RawResponse) -> Result<Self, serde_json::Error> {
        Ok(Self(raw.body))
    }
}

/// Marker newtype for plain text responses (e.g. `text/csv` invite target users).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawText(pub String);

impl DecodeResponse for RawText {
    fn decode_response(raw: RawResponse) -> Result<Self, serde_json::Error> {
        match String::from_utf8(raw.body) {
            Ok(s) => Ok(Self(s)),
            Err(err) => Ok(Self(String::from_utf8_lossy(err.as_bytes()).into_owned())),
        }
    }
}

/// Wrapper implementing [`DecodeResponse`] for any `serde::de::DeserializeOwned` JSON output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonOutput<T>(pub T);

impl<T: DeserializeOwned> DecodeResponse for JsonOutput<T> {
    fn decode_response(raw: RawResponse) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(&raw.body).map(Self)
    }
}

/// Wrapper for Discord endpoints that return either `200`/`201` JSON or `204 No Content`
/// (such as `create_interaction_response`, `execute_webhook`, and `trigger_typing_indicator`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionalJsonOutput<T>(pub Option<T>);

impl<T: DeserializeOwned> DecodeResponse for OptionalJsonOutput<T> {
    fn decode_response(raw: RawResponse) -> Result<Self, serde_json::Error> {
        if raw.status == 204 || raw.body.is_empty() {
            return Ok(Self(None));
        }
        serde_json::from_slice(&raw.body).map(|v| Self(Some(v)))
    }
}

/// Decode a Discord HTTP response, turning non-2xx statuses into [`ClientError::Api`].
pub fn decode_raw_response<R: Request, E>(raw: RawResponse) -> Result<R::Output, ClientError<E>> {
    if !(200..300).contains(&raw.status) {
        let api_err = DiscordApiError::from_raw(raw.status, &raw.body);
        return Err(ClientError::Api(api_err));
    }
    R::Output::decode_response(raw).map_err(ClientError::Decode)
}

/// Async `Send` transport executing prepared Discord REST requests.
pub trait Transport: Send + Sync {
    /// Underlying HTTP/network error type.
    type Error: Send + Sync + 'static;

    /// Send one [`PreparedRequest`] and return the raw HTTP status and body.
    fn send(
        &self,
        request: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send;
}

/// Local (`!Send`) async transport for single-threaded executors and WASM targets.
pub trait LocalTransport {
    /// Underlying HTTP/network error type.
    type Error;

    /// Send one [`PreparedRequest`] on the current thread's executor.
    fn send_local(
        &self,
        request: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>>;
}

/// Blocking synchronous transport (no async runtime required, e.g. `ureq`).
pub trait SyncTransport {
    /// Underlying HTTP/network error type.
    type Error;

    /// Execute one [`PreparedRequest`] synchronously on the calling thread.
    fn send_sync(&self, request: PreparedRequest) -> Result<RawResponse, Self::Error>;
}

/// Capability trait for executing a specific typed Discord [`Request`].
pub trait Execute<R: Request>: Send + Sync {
    /// Error returned when preparation, transport, API, or decoding fails.
    type Error: Send + Sync + 'static;

    /// Execute `request` asynchronously.
    fn execute(&self, request: R) -> impl Future<Output = Result<R::Output, Self::Error>> + Send;
}

/// Transport-independent Discord REST API v10 client.
#[derive(Clone, Debug)]
pub struct Client<T> {
    transport: T,
}

impl<T> Client<T> {
    /// Wrap a transport implementation.
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Borrow the underlying transport.
    #[must_use]
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Unwrap and return the underlying transport.
    #[must_use]
    pub fn into_transport(self) -> T {
        self.transport
    }
}

impl<T: Transport> Client<T> {
    /// Execute any typed Discord [`Request`] asynchronously (`Send`).
    pub async fn execute<R: Request>(
        &self,
        request: R,
    ) -> Result<R::Output, ClientError<T::Error>> {
        let prepared = request.prepare().map_err(ClientError::Encode)?;
        let raw = self
            .transport
            .send(prepared)
            .await
            .map_err(ClientError::Transport)?;
        decode_raw_response::<R, T::Error>(raw)
    }
}

impl<T: LocalTransport> Client<T> {
    /// Execute any typed Discord [`Request`] on a `!Send` local executor.
    pub async fn execute_local<R: Request>(
        &self,
        request: R,
    ) -> Result<R::Output, ClientError<T::Error>> {
        let prepared = request.prepare().map_err(ClientError::Encode)?;
        let raw = self
            .transport
            .send_local(prepared)
            .await
            .map_err(ClientError::Transport)?;
        decode_raw_response::<R, T::Error>(raw)
    }
}

impl<T: SyncTransport> Client<T> {
    /// Execute any typed Discord [`Request`] synchronously on the calling thread.
    pub fn execute_sync<R: Request>(&self, request: R) -> Result<R::Output, ClientError<T::Error>> {
        let prepared = request.prepare().map_err(ClientError::Encode)?;
        let raw = self
            .transport
            .send_sync(prepared)
            .map_err(ClientError::Transport)?;
        decode_raw_response::<R, T::Error>(raw)
    }
}

impl<T, R> Execute<R> for Client<T>
where
    T: Transport,
    R: Request + Send,
{
    type Error = ClientError<T::Error>;

    fn execute(&self, request: R) -> impl Future<Output = Result<R::Output, Self::Error>> + Send {
        Self::execute(self, request)
    }
}

/// Percent-encode a single Discord URL path segment (e.g. emoji names, invite codes).
#[must_use]
pub fn encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(char::from(byte));
        } else {
            use core::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
