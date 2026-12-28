//! Type-erased [`DynTransport`] and [`DynClient`] handles erasing the concrete
//! [`Transport`] type behind an internal [`Arc`].

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::error::Error;
use core::fmt;
use core::pin::Pin;

use crate::middleware::{CallbackAnswerTracker, GetMeCache, HasCallbackAnswerTracker, Transformer};
use crate::retry::{Jitter, RetryPolicy, Sleeper};
use crate::{
    Client, ClientError, Execute, Multipart, ParseMode, Request, Transport, TransportErrorKind,
};

type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<u8>, DynTransportError>> + Send + 'a>>;

/// Credential-safe erased transport failure returned by [`DynTransport`].
///
/// Preserves the underlying transport's safe diagnostic summary, transience hint,
/// and coarse [`TransportErrorKind`] without exposing raw transport errors in
/// [`fmt::Display`] or [`fmt::Debug`].
pub struct DynTransportError {
    message: String,
    transient: bool,
    kind: TransportErrorKind,
    cause: Box<dyn Error + Send + Sync + 'static>,
}

impl DynTransportError {
    fn from_transport<T: Transport>(cause: T::Error) -> Self {
        Self {
            message: T::error_message(&cause),
            transient: T::is_transient(&cause),
            kind: T::error_kind(&cause),
            cause: Box::new(cause),
        }
    }

    /// Credential-free diagnostic summary supplied by the wrapped transport.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether the wrapped transport marked this error as transient.
    #[must_use]
    pub const fn is_transient(&self) -> bool {
        self.transient
    }

    /// Coarse transport failure category supplied by the wrapped transport.
    #[must_use]
    pub const fn kind(&self) -> TransportErrorKind {
        self.kind
    }

    /// Explicit access to the underlying transport error cause.
    ///
    /// Excluded from [`fmt::Display`], [`fmt::Debug`], and [`Error::source`] so
    /// credential-bearing URLs cannot leak into logs.
    #[must_use]
    pub fn cause(&self) -> &(dyn Error + Send + Sync + 'static) {
        self.cause.as_ref()
    }
}

impl fmt::Display for DynTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl fmt::Debug for DynTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynTransportError")
            .field("message", &self.message)
            .field("transient", &self.transient)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Error for DynTransportError {}

trait ErasedTransport: Send + Sync {
    fn post_json<'a>(&'a self, method: &'static str, body: Vec<u8>) -> TransportFuture<'a>;

    fn post_multipart<'a>(
        &'a self,
        method: &'static str,
        form: Multipart,
    ) -> Option<TransportFuture<'a>>;
}

impl<T: Transport + Send + 'static> ErasedTransport for T {
    fn post_json<'a>(&'a self, method: &'static str, body: Vec<u8>) -> TransportFuture<'a> {
        Box::pin(async move {
            Transport::post_json(self, method, body)
                .await
                .map_err(DynTransportError::from_transport::<T>)
        })
    }

    fn post_multipart<'a>(
        &'a self,
        method: &'static str,
        form: Multipart,
    ) -> Option<TransportFuture<'a>> {
        let fut = Transport::post_multipart(self, method, form)?;
        Some(Box::pin(async move {
            fut.await.map_err(DynTransportError::from_transport::<T>)
        }))
    }
}

/// Cheaply cloneable, type-erased [`Transport`] backed by an internal [`Arc`].
#[derive(Clone)]
pub struct DynTransport {
    inner: Arc<dyn ErasedTransport>,
}

impl DynTransport {
    /// Erase any [`Transport`] into a [`DynTransport`].
    ///
    /// Passing an already-erased [`DynTransport`] reuses its existing [`Arc`] without
    /// adding another layer of indirection.
    #[must_use]
    pub fn new<T: Transport + Send + 'static>(transport: T) -> Self {
        let any: &dyn Any = &transport;
        if let Some(existing) = any.downcast_ref::<Self>() {
            return existing.clone();
        }
        Self {
            inner: Arc::new(transport),
        }
    }
}

impl fmt::Debug for DynTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynTransport").finish_non_exhaustive()
    }
}

impl Transport for DynTransport {
    type Error = DynTransportError;

    fn error_message(cause: &Self::Error) -> String {
        cause.message.clone()
    }

    fn is_transient(cause: &Self::Error) -> bool {
        cause.transient
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        cause.kind
    }

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        self.inner.post_json(method, body)
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        self.inner.post_multipart(method, form)
    }
}

/// Cheaply cloneable, transport-erased Telegram Bot API client.
///
/// Wraps any [`Client<T>`] (`Telegram`, mock clients, custom transports) behind an
/// internal [`Arc`] so application types and dialog builders avoid transport generics
/// while still supporting [`Execute<R>`] for every Bot API request.
#[derive(Clone, Debug)]
pub struct DynClient(Client<DynTransport>);

impl DynClient {
    /// Construct a [`DynClient`] directly from any [`Transport`].
    #[must_use]
    pub fn new<T: Transport + Send + 'static>(transport: T) -> Self {
        Self(Client::new(DynTransport::new(transport)))
    }

    /// Erase a [`Client<T>`], preserving any configured transformers and retry policy.
    #[must_use]
    pub fn from_client<T: Transport + Send + 'static>(client: Client<T>) -> Self {
        Self(Client {
            transport: DynTransport::new(client.transport),
            pipeline: client.pipeline,
            callback_tracker: client.callback_tracker,
        })
    }

    /// Borrow the underlying [`Client<DynTransport>`].
    #[must_use]
    pub const fn as_client(&self) -> &Client<DynTransport> {
        &self.0
    }

    /// Execute a typed request explicitly paced under `rule` without manual JSON.
    pub async fn execute_with_rule<R: Request>(
        &self,
        rule: impl Into<String>,
        request: R,
    ) -> Result<R::Output, ClientError<DynTransportError>> {
        self.0.execute_with_rule(rule, request).await
    }

    /// Append a request/response transformer.
    #[must_use]
    pub fn with_transformer(self, transformer: impl Transformer + 'static) -> Self {
        Self(self.0.with_transformer(transformer))
    }

    /// Inject a default `parse_mode` when no explicit mode or entities field is supplied.
    #[must_use]
    pub fn with_default_parse_mode(self, mode: ParseMode) -> Self {
        Self(self.0.with_default_parse_mode(mode))
    }

    /// Cache successful `getMe` responses in the supplied per-bot [`GetMeCache`].
    #[must_use]
    pub fn with_get_me_cache(self, cache: GetMeCache) -> Self {
        Self(self.0.with_get_me_cache(cache))
    }

    /// Observe successful direct `answerCallbackQuery` calls in the supplied
    /// [`CallbackAnswerTracker`].
    #[must_use]
    pub fn with_callback_answer_tracker(self, tracker: CallbackAnswerTracker) -> Self {
        Self(self.0.with_callback_answer_tracker(tracker))
    }

    /// Enable built-in observation of direct `answerCallbackQuery` calls on this client.
    #[must_use]
    pub fn with_callback_answer_tracking(self) -> Self {
        Self(self.0.with_callback_answer_tracking())
    }

    /// Borrow the attached [`CallbackAnswerTracker`], if callback tracking is enabled.
    #[must_use]
    pub const fn callback_answer_tracker(&self) -> Option<&CallbackAnswerTracker> {
        self.0.callback_answer_tracker()
    }

    /// Configure an explicit [`RetryPolicy`] and async [`Sleeper`].
    #[must_use]
    pub fn with_retry(self, policy: RetryPolicy, sleeper: impl Sleeper + 'static) -> Self {
        Self(self.0.with_retry(policy, sleeper))
    }

    /// Configure an explicit [`RetryPolicy`], async [`Sleeper`], and deterministic [`Jitter`].
    #[must_use]
    pub fn with_retry_with_jitter(
        self,
        policy: RetryPolicy,
        sleeper: impl Sleeper + 'static,
        jitter: impl Jitter + 'static,
    ) -> Self {
        Self(self.0.with_retry_with_jitter(policy, sleeper, jitter))
    }

    /// Access the configured retry policy (`RetryPolicy::none()` by default).
    #[must_use]
    pub fn retry_policy(&self) -> RetryPolicy {
        self.0.retry_policy()
    }
}

impl<T: Transport + Send + 'static> From<Client<T>> for DynClient {
    fn from(client: Client<T>) -> Self {
        Self::from_client(client)
    }
}

impl<R: Request> Execute<R> for DynClient {
    type Error = ClientError<DynTransportError>;

    async fn execute(&self, request: R) -> Result<R::Output, Self::Error> {
        self.0.execute(request).await
    }
}

impl HasCallbackAnswerTracker for DynClient {
    fn callback_answer_tracker(&self) -> Option<CallbackAnswerTracker> {
        self.0.callback_answer_tracker().cloned()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<DynTransportError>();
    assert_send_sync::<DynTransport>();
    assert_send_sync::<DynClient>();
};
