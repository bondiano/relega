//! Minimal, transport-independent Telegram Bot API client.
//!
//! The crate root exposes the core execution boundary: [`Request`], [`Execute`],
//! [`Transport`], [`SyncTransport`], [`LocalTransport`], [`Client`], [`ClientError`],
//! and binary upload types ([`InputFile`], [`Album`]).
//!
//! Additional capabilities live in dedicated modules:
//! - [`requests`] — all generated Bot API request structs, constructors, and builders.
//! - `download` — streaming and bounded file downloads (`std`).
//! - `middleware` — composable request/response `Transformer` chains,
//!   `DefaultParseMode`, and `GetMeCache` (`std`).
//! - `retry` — explicit `RetryPolicy` and sync/async retry helpers (`std`).
//!
//! ```
//! use relega_telegram_client::{Execute, model::Message, requests::SendMessage};
//!
//! async fn greet<A: Execute<SendMessage>>(api: &A, id: i64) -> Result<Message, A::Error> {
//!     api.execute(SendMessage::new(id, "Hello").disable_notification(true)).await
//! }
//! ```

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

use alloc::borrow::ToOwned;
#[cfg(feature = "std")]
use alloc::boxed::Box;
use alloc::string::String;
#[cfg(feature = "std")]
use alloc::sync::Arc;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::error::Error;
use core::fmt;
use core::future::Ready;
#[cfg(feature = "metrics")]
use std::time::Instant;

mod album;
pub mod chat_action;
#[cfg(all(test, feature = "serde-deserialize"))]
mod contract;
#[cfg(feature = "std")]
pub mod download;
#[cfg(feature = "std")]
mod dyn_client;
mod error;
mod files;
mod independent;
pub mod inline;
pub mod managed_bot;
#[cfg(feature = "metrics")]
pub mod metrics_hook;
#[cfg(feature = "std")]
pub mod middleware;
pub mod payments;
pub mod reactions;
pub mod reply;
#[path = "generated.rs"]
pub mod requests;
#[cfg(feature = "std")]
pub mod retry;
pub mod rich;
pub mod stream;
mod validate;

pub use album::{Album, AlbumError, AlbumInput, BuiltAlbum};
#[cfg(feature = "std")]
pub use dyn_client::{DynClient, DynTransport, DynTransportError};
pub use error::{ApiErrorKind, Outcome, TransportErrorKind};
pub use files::{
    Attached, FileSource, InputFile, InputSource, Multipart, StreamError, WithRule,
    is_valid_mime_type,
};
#[cfg(feature = "std")]
pub use files::{ByteStream, OnceStream};
pub use independent::{LocalTransport, SyncTransport};
pub use relega_telegram_types::{
    ChatId, ParseMode, RenderedText, TelegramEnvironment, model, target, update_info,
};

#[cfg(feature = "std")]
use middleware::{
    CallbackAnswerTracker, ClientDefaults, DefaultParseMode, GetMeCache, HasCallbackAnswerTracker,
    Next, Payload, RawRequest, Transformer,
};
use relega_telegram_types::model::{InlineKeyboardMarkup, Message, ResponseParameters};
use relega_telegram_types::target::{
    CallbackTarget, ChatTarget, EditTarget, MissingChatTarget, ReplyTarget,
};
use requests::{
    AnswerCallbackQuery, EditMessageCaption, EditMessageReplyMarkup, EditMessageText,
    EditMessageWidgetData, GetUpdates, SendChatAction, SendMediaGroup, SendMessage, SendPhoto,
};
#[cfg(feature = "std")]
use retry::{Jitter, Pipeline, RetryPolicy, Sleeper, run_with_retry, unbox_error};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Serialize};
use serde_json::{Error as JsonError, Value};

/// A serializable Bot API request with a statically determined response type.
pub trait Request: Serialize + Send {
    /// Case-sensitive Bot API method name.
    const METHOD: &'static str;
    /// The successful response's `result` field.
    type Output: DeserializeOwned + Send;

    /// Parameter names accepting direct binary uploads.
    const FILE_FIELDS: &'static [&'static str] = &[];

    /// Check conditional parameter groups before any transport call.
    fn validate(&self) -> Result<(), &'static str> {
        Ok(())
    }

    /// Numeric chat destination extracted before serialization (including multipart requests).
    /// Returns `None` for `@username` targets and methods without a `chat_id`.
    fn target_chat_id(&self) -> Option<i64> {
        None
    }

    /// Explicit request queue rule name selected for this request, if any.
    fn queue_rule(&self) -> Option<&str> {
        None
    }

    /// Whether this request explicitly opts into Telegram's paid broadcast rate tier
    /// (`allow_paid_broadcast: true`).
    fn is_paid_broadcast(&self) -> bool {
        false
    }

    /// Take binary parts after serializing the non-binary fields with serde.
    fn into_files(self) -> Vec<(String, InputFile)>
    where
        Self: Sized,
    {
        Vec::new()
    }

    /// Supply a binary part for an explicit `attach://name` inside a nested model.
    /// Direct file fields accept [`InputFile`] without this wrapper.
    fn attach(self, name: impl Into<String>, file: InputFile) -> Attached<Self>
    where
        Self: Sized,
    {
        Attached {
            request: self,
            files: vec![(name.into(), file)],
        }
    }

    /// Select a named request-queue rule for this typed request without manual JSON.
    fn with_rule(self, rule: impl Into<String>) -> WithRule<Self>
    where
        Self: Sized,
    {
        WithRule {
            request: self,
            rule: rule.into(),
        }
    }
}

/// Ability to execute one request type. Test doubles can implement only the calls they expect.
#[diagnostic::on_unimplemented(
    message = "this Telegram client cannot execute `{R}`",
    note = "implement Execute<{R}> for your test double or provide a Client<T> with T: Transport"
)]
pub trait Execute<R: Request>: Sync {
    /// The application's or client's error type.
    type Error;

    /// Run one request and return its typed result.
    fn execute(&self, request: R) -> impl Future<Output = Result<R::Output, Self::Error>> + Send;
}

/// Delivers Bot API requests to Telegram. The adapter owns the endpoint and credentials.
/// Strip tokens and private URLs from errors before returning them.
pub trait Transport: Sync {
    /// Failure to exchange data with the endpoint.
    type Error: Error + Send + Sync + 'static;

    /// A diagnostic safe to include in logs. The default hides all raw transport data.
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

    /// Return the response body even for HTTP errors that contain a Bot API envelope.
    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send;

    /// Encode a multipart form and return the same response envelope as [`Self::post_json`].
    /// The default declines uploads. A JSON-only adapter never receives partial requests.
    fn post_multipart(
        &self,
        _method: &'static str,
        _form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        None::<Ready<Result<Vec<u8>, Self::Error>>>
    }
}

/// Typed Telegram Bot API client over a concrete transport.
///
/// By default, [`Client::new`] performs one attempt per call with no middleware
/// overhead. With the `std` feature enabled, attach transformers (such as
/// `DefaultParseMode`, `GetMeCache`, or an outbound request queue) and an
/// explicit `RetryPolicy` directly on the same `Client<T>` type.
#[derive(Clone)]
pub struct Client<T> {
    transport: T,
    #[cfg(feature = "std")]
    pipeline: Option<Arc<Pipeline>>,
    #[cfg(feature = "std")]
    callback_tracker: Option<CallbackAnswerTracker>,
}

impl<T> fmt::Debug for Client<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Client");
        #[cfg(feature = "std")]
        if let Some(pipeline) = &self.pipeline {
            s.field("transformers", &pipeline.transformers.len())
                .field("retry_policy", &pipeline.retry_policy);
        }
        s.finish_non_exhaustive()
    }
}

impl<T> Client<T> {
    /// Construct a single-attempt client without starting an update loop or performing I/O.
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            #[cfg(feature = "std")]
            pipeline: None,
            #[cfg(feature = "std")]
            callback_tracker: None,
        }
    }

    /// Access the underlying transport.
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Swap the underlying transport while preserving configured transformers and retry policy.
    #[must_use]
    pub fn map_transport<U>(self, map: impl FnOnce(T) -> U) -> Client<U> {
        Client {
            transport: map(self.transport),
            #[cfg(feature = "std")]
            pipeline: self.pipeline,
            #[cfg(feature = "std")]
            callback_tracker: self.callback_tracker,
        }
    }

    /// Build a sibling client with a different transport while cloning any configured
    /// transformers and retry policy.
    #[must_use]
    pub fn with_transport<U>(&self, transport: U) -> Client<U> {
        Client {
            transport,
            #[cfg(feature = "std")]
            pipeline: self.pipeline.clone(),
            #[cfg(feature = "std")]
            callback_tracker: self.callback_tracker.clone(),
        }
    }
}

#[cfg(feature = "std")]
impl<T> Client<T> {
    fn pipeline_mut(&mut self) -> &mut Pipeline {
        Arc::make_mut(
            self.pipeline
                .get_or_insert_with(|| Arc::new(Pipeline::new())),
        )
    }

    /// Append a request/response transformer.
    /// Registration order `A`, `B` runs `A -> B -> transport -> B -> A`.
    #[must_use]
    pub fn with_transformer(mut self, transformer: impl Transformer + 'static) -> Self {
        self.pipeline_mut().transformers.push(Arc::new(transformer));
        self
    }

    /// Inject a default `parse_mode` when no explicit mode or entities field is supplied.
    #[must_use]
    pub fn with_default_parse_mode(self, mode: ParseMode) -> Self {
        self.with_transformer(DefaultParseMode::new(mode))
    }

    /// Inject client-wide [`ClientDefaults`] (`parse_mode`, `link_preview_options`,
    /// `protect_content`, `disable_notification`, `allow_paid_broadcast`).
    #[must_use]
    pub fn with_defaults(self, defaults: ClientDefaults) -> Self {
        self.with_transformer(defaults)
    }

    /// Cache successful `getMe` responses in the supplied per-bot [`GetMeCache`].
    #[must_use]
    pub fn with_get_me_cache(self, cache: GetMeCache) -> Self {
        self.with_transformer(cache)
    }

    /// Observe successful direct `answerCallbackQuery` calls in the supplied
    /// [`CallbackAnswerTracker`] so `CallbackAnswerLayer` avoids duplicate answers.
    #[must_use]
    pub fn with_callback_answer_tracker(mut self, tracker: CallbackAnswerTracker) -> Self {
        self.callback_tracker = Some(tracker.clone());
        self.with_transformer(tracker)
    }

    /// Enable built-in observation of direct `answerCallbackQuery` calls on this client
    /// (and all clones derived from it), reusing an existing tracker if already enabled.
    #[must_use]
    pub fn with_callback_answer_tracking(self) -> Self {
        if self.callback_tracker.is_some() {
            return self;
        }
        self.with_callback_answer_tracker(CallbackAnswerTracker::new())
    }

    /// Borrow the attached [`CallbackAnswerTracker`], if callback tracking is enabled.
    #[must_use]
    pub const fn callback_answer_tracker(&self) -> Option<&CallbackAnswerTracker> {
        self.callback_tracker.as_ref()
    }

    /// Configure an explicit [`RetryPolicy`] and async [`Sleeper`].
    #[must_use]
    pub fn with_retry(mut self, policy: RetryPolicy, sleeper: impl Sleeper + 'static) -> Self {
        let pipeline = self.pipeline_mut();
        pipeline.retry_policy = policy;
        pipeline.sleeper = Arc::new(sleeper);
        self
    }

    /// Configure an explicit [`RetryPolicy`], async [`Sleeper`], and deterministic [`Jitter`].
    #[must_use]
    pub fn with_retry_with_jitter(
        mut self,
        policy: RetryPolicy,
        sleeper: impl Sleeper + 'static,
        jitter: impl Jitter + 'static,
    ) -> Self {
        let pipeline = self.pipeline_mut();
        pipeline.retry_policy = policy;
        pipeline.sleeper = Arc::new(sleeper);
        pipeline.jitter = Arc::new(jitter);
        self
    }

    /// Access the configured retry policy (`RetryPolicy::none()` by default).
    pub fn retry_policy(&self) -> RetryPolicy {
        self.pipeline
            .as_deref()
            .map_or_else(RetryPolicy::none, |p| p.retry_policy)
    }

    /// Erase this client's concrete transport behind [`DynClient`], preserving any
    /// configured transformers and retry policy.
    #[must_use]
    pub fn into_dyn(self) -> DynClient
    where
        T: Transport + Send + 'static,
    {
        DynClient::from_client(self)
    }
}

#[cfg(feature = "std")]
impl<T> HasCallbackAnswerTracker for Client<T> {
    fn callback_answer_tracker(&self) -> Option<CallbackAnswerTracker> {
        self.callback_tracker.clone()
    }
}

impl<T: Transport> Client<T> {
    /// Execute a typed request explicitly paced under `rule` without manual JSON.
    pub async fn execute_with_rule<R: Request>(
        &self,
        rule: impl Into<String>,
        request: R,
    ) -> Result<R::Output, ClientError<T::Error>> {
        self.execute(request.with_rule(rule)).await
    }
}

/// Failures of a single [`Client`] request.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum ClientError<E> {
    /// A conditional parameter group or binary part is invalid.
    #[error("{method}: {reason}")]
    InvalidRequest {
        /// Bot API method name.
        method: &'static str,
        /// Parameter-level explanation without credentials or user values.
        reason: &'static str,
    },
    /// A local upload path was missing, unreadable, or not a regular file before dispatch.
    #[error("{method}: {reason}")]
    FileIo {
        /// Bot API method name.
        method: &'static str,
        /// Safe file diagnostic without sensitive payloads.
        reason: &'static str,
    },
    /// A request containing a one-shot stream could not be re-opened or replayed.
    #[error("{method}: {reason}")]
    NonReplayable {
        /// Bot API method name.
        method: &'static str,
        /// Explanation of why the body could not be replayed.
        reason: &'static str,
    },
    /// A request contains binary files but the transport only supports JSON.
    #[error("{method}: the transport does not support multipart uploads")]
    MultipartUnsupported {
        /// Bot API method name.
        method: &'static str,
    },
    /// Request parameters could not be serialized.
    #[error("{method}: request encoding failed: {source}")]
    Encode {
        /// Bot API method name.
        method: &'static str,
        /// Serialization failure.
        source: JsonError,
    },
    /// A transformer explicitly cancelled or aborted the request.
    #[error("{method}: request aborted: {reason}")]
    Aborted {
        /// Bot API method name.
        method: &'static str,
        /// Human-readable reason provided by the transformer.
        reason: String,
    },
    /// The outbound request queue reached its configured capacity limit.
    #[error("{method}: outbound request queue is full")]
    QueueFull {
        /// Bot API method name.
        method: &'static str,
    },
    /// The outbound request queue was shut down before this request could be admitted.
    #[error("{method}: outbound request queue is closed")]
    QueueClosed {
        /// Bot API method name.
        method: &'static str,
    },
    /// The adapter could not complete the exchange.
    #[error("{method}: {message}")]
    Transport {
        /// Bot API method name.
        method: &'static str,
        /// A credential-free diagnostic supplied by [`Transport::error_message`].
        message: String,
        /// Transport hint for consumers such as long polling. Independent of idempotence.
        transient: bool,
        /// Coarse category distinguishing 5xx server errors from network disconnects.
        kind: TransportErrorKind,
        /// Explicit access only. Transport errors may contain credential-bearing URLs
        /// and are deliberately excluded from formatted errors and source chains.
        cause: E,
    },
    /// The response was malformed or incompatible with the request's output type.
    #[error("{method}: invalid response: {source}")]
    Decode {
        /// Bot API method name.
        method: &'static str,
        /// Deserialization failure.
        source: JsonError,
    },
    /// The response's fields contradict or do not satisfy the value of `ok`.
    #[error("{method}: incomplete or inconsistent Bot API response (ok={ok})")]
    InvalidEnvelope {
        /// Bot API method name.
        method: &'static str,
        /// Reported success indicator.
        ok: bool,
    },
    /// Telegram explicitly rejected the request.
    #[error("{method}: Telegram error {code}: {description}")]
    Telegram {
        /// Bot API method name.
        method: &'static str,
        /// Telegram error code.
        code: i64,
        /// Human-readable reason supplied by Telegram.
        description: String,
        /// Optional retry or chat migration information.
        parameters: Option<ResponseParameters>,
    },
}

impl<E> fmt::Debug for ClientError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Deserialize)]
struct Envelope<O> {
    ok: bool,
    result: Option<O>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<ResponseParameters>,
}

fn prepare<R: Request, E>(request: R) -> Result<Multipart, ClientError<E>> {
    let method = R::METHOD;
    let invalid = |reason| ClientError::InvalidRequest { method, reason };
    request.validate().map_err(invalid)?;
    let parameters =
        serde_json::to_vec(&request).map_err(|source| ClientError::Encode { method, source })?;
    let form = Multipart {
        parameters,
        files: request.into_files(),
    };
    form.validate(R::FILE_FIELDS).map_err(|err| match err {
        files::MultipartError::Invalid(reason) => ClientError::InvalidRequest { method, reason },
        #[cfg(feature = "std")]
        files::MultipartError::FileIo(reason) => ClientError::FileIo { method, reason },
        #[cfg(feature = "std")]
        files::MultipartError::NonReplayable(reason) => {
            ClientError::NonReplayable { method, reason }
        }
    })?;
    Ok(form)
}

// Only re-examine malformed batches. Successful calls decode directly to Vec<Update>.
// Serde's original error may echo a private field, so report the index and location.
fn decode_error(method: &'static str, bytes: &[u8], source: JsonError) -> JsonError {
    if method == GetUpdates::METHOD
        && let Ok(body) = serde_json::from_slice::<Value>(bytes)
        && body["ok"] == true
        && let Some(updates) = body["result"].as_array()
        && let Some(index) = updates
            .iter()
            .position(|item| model::Update::deserialize(item).is_err())
    {
        return JsonError::custom(format!(
            "result[{index}]: malformed Telegram update at line {} column {}",
            source.line(),
            source.column()
        ));
    }
    source
}

fn decode_with_kind<R: Request, E>(
    response: Result<Vec<u8>, E>,
    error_message: fn(&E) -> String,
    is_transient: fn(&E) -> bool,
    error_kind: fn(&E) -> TransportErrorKind,
) -> Result<R::Output, ClientError<E>> {
    let method = R::METHOD;
    let bytes = response.map_err(|cause| ClientError::Transport {
        method,
        message: error_message(&cause),
        transient: is_transient(&cause),
        kind: error_kind(&cause),
        cause,
    })?;
    let reply: Envelope<R::Output> =
        serde_json::from_slice(&bytes).map_err(|source| ClientError::Decode {
            method,
            source: decode_error(method, &bytes, source),
        })?;

    match (reply.ok, reply.result, reply.error_code, reply.description) {
        (true, Some(result), None, _) => Ok(result),
        (false, None, Some(code), Some(description)) => Err(ClientError::Telegram {
            method,
            code,
            description,
            parameters: reply.parameters,
        }),
        _ => Err(ClientError::InvalidEnvelope {
            method,
            ok: reply.ok,
        }),
    }
}

impl<R: Request, T: Transport> Execute<R> for Client<T> {
    type Error = ClientError<T::Error>;

    async fn execute(&self, request: R) -> Result<R::Output, Self::Error> {
        #[cfg(feature = "metrics")]
        let started = Instant::now();
        let result = self.execute_inner(request).await;
        #[cfg(feature = "metrics")]
        metrics_hook::record_request(R::METHOD, started.elapsed(), &result);
        result
    }
}

impl<T: Transport> Client<T> {
    async fn execute_inner<R: Request>(
        &self,
        request: R,
    ) -> Result<R::Output, ClientError<T::Error>> {
        let method = R::METHOD;
        #[cfg(feature = "std")]
        if let Some(pipeline) = &self.pipeline {
            let target_chat_id = request.target_chat_id();
            let rule = request.queue_rule().map(ToOwned::to_owned);
            let paid_broadcast = request.is_paid_broadcast();
            let form = prepare(request)?;
            let payload = if form.files.is_empty() {
                Payload::Json(form.parameters)
            } else {
                Payload::Multipart(form)
            };
            let raw = RawRequest {
                method,
                payload,
                target_chat_id,
                rule,
                paid_broadcast,
            };
            let transport = &self.transport;
            let pipeline_ref = pipeline.as_ref();
            let next = Next::new(
                &pipeline_ref.transformers,
                Box::new(move |req| {
                    Box::pin(async move {
                        run_with_retry(
                            transport,
                            pipeline_ref.retry_policy,
                            pipeline_ref.sleeper.as_ref(),
                            pipeline_ref.jitter.as_ref(),
                            req,
                        )
                        .await
                    })
                }),
            );
            let bytes = next.run(raw).await.map_err(unbox_error::<T::Error>)?;
            return decode_with_kind::<R, _>(
                Ok(bytes),
                T::error_message,
                T::is_transient,
                T::error_kind,
            );
        }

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

impl SendMessage {
    /// Attach an inline keyboard to the outgoing text.
    #[must_use]
    pub fn keyboard(self, markup: InlineKeyboardMarkup) -> Self {
        self.reply_markup(markup)
    }

    /// Address a normalized [`ChatTarget`], propagating forum topics, direct-messages
    /// topics, and business connections.
    pub fn to_target(target: &ChatTarget, text: impl Into<String>) -> Self {
        Self {
            message_thread_id: target.message_thread_id,
            direct_messages_topic_id: target.direct_messages_topic_id,
            business_connection_id: target.business_connection_id.clone(),
            ..Self::new(target.chat_id.clone(), text)
        }
    }

    /// Address a [`ReplyTarget`] only if it permits sending to a chat.
    ///
    /// Returns [`MissingChatTarget`] before any transport call for chatless events
    /// such as inline-only callbacks or inline queries.
    pub fn try_reply(
        target: &ReplyTarget,
        text: impl Into<String>,
    ) -> Result<Self, MissingChatTarget> {
        Ok(Self::to_target(target.require_chat()?, text))
    }

    /// Send to the same destination as an incoming message, without quoting it.
    /// Ordinary reply threads outside a forum are not valid forum destinations.
    pub fn in_context(message: &Message, text: impl Into<String>) -> Self {
        Self::to_target(&ChatTarget::from_message(message), text)
    }
}

impl SendPhoto {
    /// Address a normalized [`ChatTarget`], propagating topic and business fields.
    pub fn to_target(target: &ChatTarget, photo: impl Into<FileSource>) -> Self {
        Self {
            message_thread_id: target.message_thread_id,
            direct_messages_topic_id: target.direct_messages_topic_id,
            business_connection_id: target.business_connection_id.clone(),
            ..Self::new(target.chat_id.clone(), photo)
        }
    }

    /// Address a [`ReplyTarget`] only if it permits sending to a chat.
    pub fn try_reply(
        target: &ReplyTarget,
        photo: impl Into<FileSource>,
    ) -> Result<Self, MissingChatTarget> {
        Ok(Self::to_target(target.require_chat()?, photo))
    }
}

impl SendMediaGroup {
    /// Address a normalized [`ChatTarget`], propagating topic and business fields.
    pub fn to_target(target: &ChatTarget, media: impl Into<AlbumInput>) -> Self {
        Self {
            message_thread_id: target.message_thread_id,
            direct_messages_topic_id: target.direct_messages_topic_id,
            business_connection_id: target.business_connection_id.clone(),
            ..Self::new(target.chat_id.clone(), media)
        }
    }

    /// Address a [`ReplyTarget`] only if it permits sending to a chat.
    pub fn try_reply(
        target: &ReplyTarget,
        media: impl Into<AlbumInput>,
    ) -> Result<Self, MissingChatTarget> {
        Ok(Self::to_target(target.require_chat()?, media))
    }
}

impl SendChatAction {
    /// Address a normalized [`ChatTarget`], propagating forum topic and business fields.
    pub fn to_target(target: &ChatTarget, action: impl Into<String>) -> Self {
        Self {
            message_thread_id: target.message_thread_id,
            business_connection_id: target.business_connection_id.clone(),
            ..Self::new(target.chat_id.clone(), action)
        }
    }

    /// Address a [`ReplyTarget`] only if it permits sending to a chat.
    pub fn try_reply(
        target: &ReplyTarget,
        action: impl Into<String>,
    ) -> Result<Self, MissingChatTarget> {
        Ok(Self::to_target(target.require_chat()?, action))
    }
}

impl EditMessageText {
    /// Edit a chat message or an inline message from a normalized [`EditTarget`].
    pub fn for_target(target: &EditTarget, text: impl Into<String>) -> Self {
        match target {
            EditTarget::ChatMessage(binding) => Self {
                chat_id: Some(binding.chat.chat_id.clone()),
                message_id: Some(binding.message_id),
                business_connection_id: binding.chat.business_connection_id.clone(),
                text: Some(text.into()),
                ..Self::new()
            },
            EditTarget::Inline {
                inline_message_id,
                business_connection_id,
            } => Self {
                inline_message_id: Some(inline_message_id.clone()),
                business_connection_id: business_connection_id.clone(),
                text: Some(text.into()),
                ..Self::new()
            },
            _ => Self::new().text(text),
        }
    }
}

impl EditMessageCaption {
    /// Edit the caption of a chat message or an inline message from a normalized [`EditTarget`].
    pub fn for_target(target: &EditTarget) -> Self {
        match target {
            EditTarget::ChatMessage(binding) => Self {
                chat_id: Some(binding.chat.chat_id.clone()),
                message_id: Some(binding.message_id),
                business_connection_id: binding.chat.business_connection_id.clone(),
                ..Self::new()
            },
            EditTarget::Inline {
                inline_message_id,
                business_connection_id,
            } => Self {
                inline_message_id: Some(inline_message_id.clone()),
                business_connection_id: business_connection_id.clone(),
                ..Self::new()
            },
            _ => Self::new(),
        }
    }
}

impl EditMessageReplyMarkup {
    /// Edit the inline keyboard of a chat message or inline message from an [`EditTarget`].
    pub fn for_target(target: &EditTarget) -> Self {
        match target {
            EditTarget::ChatMessage(binding) => Self {
                chat_id: Some(binding.chat.chat_id.clone()),
                message_id: Some(binding.message_id),
                business_connection_id: binding.chat.business_connection_id.clone(),
                ..Self::new()
            },
            EditTarget::Inline {
                inline_message_id,
                business_connection_id,
            } => Self {
                inline_message_id: Some(inline_message_id.clone()),
                business_connection_id: business_connection_id.clone(),
                ..Self::new()
            },
            _ => Self::new(),
        }
    }
}

impl EditMessageWidgetData {
    /// Edit widget data on a chat message or an inline message from an [`EditTarget`].
    pub fn for_target(target: &EditTarget) -> Self {
        match target {
            EditTarget::ChatMessage(binding) => Self {
                chat_id: Some(binding.chat.chat_id.clone()),
                message_id: Some(binding.message_id),
                ..Self::new()
            },
            EditTarget::Inline {
                inline_message_id, ..
            } => Self {
                inline_message_id: Some(inline_message_id.clone()),
                ..Self::new()
            },
            _ => Self::new(),
        }
    }
}

impl AnswerCallbackQuery {
    /// Answer the callback query referenced by a [`CallbackTarget`].
    pub fn for_target(target: &CallbackTarget) -> Self {
        Self::new(target.callback_query_id.clone())
    }
}
