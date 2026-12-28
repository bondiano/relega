//! Alternative delivery modes for the same typed requests and wire protocol.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use core::{error::Error, future::Ready};

use crate::{
    Client, ClientError, Multipart, Request, TransportErrorKind, decode_with_kind, prepare,
};

/// A synchronous transport, suitable for a blocking HTTP client or a local test.
/// The caller controls the thread that performs the exchange.
pub trait SyncTransport {
    /// Failure to exchange data with the endpoint.
    type Error: Error + 'static;

    /// A safe diagnostic that must exclude credentials and private URLs.
    fn error_message(_cause: &Self::Error) -> String {
        "transport failed".to_owned()
    }

    /// Whether a later attempt could succeed without changing the request.
    /// This hint alone never triggers a retry or guarantees safe replay.
    fn is_transient(_cause: &Self::Error) -> bool {
        true
    }

    /// Classify a transport error to separate HTTP 5xx server errors from network disconnects.
    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        if Self::is_transient(cause) {
            TransportErrorKind::Network
        } else {
            TransportErrorKind::Permanent
        }
    }

    /// Return the response body even for HTTP errors with a Telegram envelope.
    fn post_json(&self, method: &'static str, body: Vec<u8>) -> Result<Vec<u8>, Self::Error>;

    /// Return `None` if binary uploads are unsupported.
    fn post_multipart(
        &self,
        _method: &'static str,
        _form: Multipart,
    ) -> Option<Result<Vec<u8>, Self::Error>> {
        None
    }
}

/// A transport for a single-threaded executor. Both the transport and its futures
/// may hold local state such as [`Rc`](alloc::rc::Rc) across await points.
pub trait LocalTransport {
    /// Failure to exchange data with the endpoint.
    type Error: Error + 'static;

    /// A safe diagnostic that must exclude credentials and private URLs.
    fn error_message(_cause: &Self::Error) -> String {
        "transport failed".to_owned()
    }

    /// Whether a later attempt could succeed without changing the request.
    /// This hint alone never triggers a retry or guarantees safe replay.
    fn is_transient(_cause: &Self::Error) -> bool {
        true
    }

    /// Classify a transport error to separate HTTP 5xx server errors from network disconnects.
    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        if Self::is_transient(cause) {
            TransportErrorKind::Network
        } else {
            TransportErrorKind::Permanent
        }
    }

    /// Return the response body even for HTTP errors with a Telegram envelope.
    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>>;

    /// Return `None` if binary uploads are unsupported.
    fn post_multipart(
        &self,
        _method: &'static str,
        _form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>>> {
        None::<Ready<Result<Vec<u8>, Self::Error>>>
    }
}

impl<T: SyncTransport> Client<T> {
    /// Execute a request synchronously on the calling thread without an executor.
    pub fn execute_sync<R: Request>(&self, request: R) -> Result<R::Output, ClientError<T::Error>> {
        let method = R::METHOD;
        let form = prepare(request)?;
        let response = if form.files.is_empty() {
            self.transport.post_json(method, form.parameters)
        } else {
            self.transport
                .post_multipart(method, form)
                .ok_or(ClientError::MultipartUnsupported { method })?
        };
        decode_with_kind::<R, _>(response, T::error_message, T::is_transient, T::error_kind)
    }
}

impl<T: LocalTransport> Client<T> {
    /// Execute a request on a local executor, without requiring a `Send` future.
    pub async fn execute_local<R: Request>(
        &self,
        request: R,
    ) -> Result<R::Output, ClientError<T::Error>> {
        let method = R::METHOD;
        let form = prepare(request)?;
        let response = if form.files.is_empty() {
            self.transport.post_json(method, form.parameters).await
        } else {
            self.transport
                .post_multipart(method, form)
                .ok_or(ClientError::MultipartUnsupported { method })?
                .await
        };
        decode_with_kind::<R, _>(response, T::error_message, T::is_transient, T::error_kind)
    }
}
