//! Request/response transformers (`A -> B -> transport -> B -> A`), default parse mode,
//! and per-bot `getMe` caching.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::pin::Pin;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use serde_json::{Error as JsonError, Value};

use crate::requests::{
    ALLOW_PAID_BROADCAST_METHODS, AnswerCallbackQuery, DISABLE_NOTIFICATION_METHODS, GetMe,
    LINK_PREVIEW_METHODS, PARSE_MODE_FIELDS, PROTECT_CONTENT_METHODS,
};
use crate::{ClientError, Multipart, Request};
use relega_telegram_types::model::LinkPreviewOptions;

/// Type-erased transport error carried through a [`Transformer`] chain without
/// coupling middleware to a concrete [`Transport::Error`](crate::Transport::Error).
///
/// Formatting never reveals the wrapped cause so credentials cannot leak into logs.
pub struct OpaqueError {
    inner: Box<dyn Error + Send + Sync + 'static>,
}

impl OpaqueError {
    pub(crate) fn new<E: Error + Send + Sync + 'static>(cause: E) -> Self {
        Self {
            inner: Box::new(cause),
        }
    }

    pub(crate) fn downcast<E: Error + 'static>(self) -> Result<E, Self> {
        self.inner
            .downcast::<E>()
            .map(|boxed| *boxed)
            .map_err(|inner| Self { inner })
    }
}

impl fmt::Debug for OpaqueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpaqueError(..)")
    }
}

impl fmt::Display for OpaqueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("transport error")
    }
}

impl Error for OpaqueError {}

/// Outgoing request payload passed through the transformer chain.
#[derive(Clone, Debug)]
pub enum Payload {
    /// Pure JSON body.
    Json(Vec<u8>),
    /// Multipart parameters JSON plus binary/file/stream parts.
    Multipart(Multipart),
}

impl Payload {
    /// Raw JSON parameter bytes (for both JSON and multipart requests).
    pub fn parameters(&self) -> &[u8] {
        match self {
            Self::Json(bytes) => bytes.as_slice(),
            Self::Multipart(form) => form.parameters.as_slice(),
        }
    }

    /// Replace the serialized JSON parameter object.
    pub fn set_parameters(&mut self, bytes: Vec<u8>) {
        match self {
            Self::Json(buf) => *buf = bytes,
            Self::Multipart(form) => form.parameters = bytes,
        }
    }

    /// Whether the body can be transmitted again on a retry attempt.
    pub fn is_replayable(&self) -> bool {
        match self {
            Self::Json(_) => true,
            Self::Multipart(form) => form.is_replayable(),
        }
    }
}

/// Serialized outgoing Bot API call visible to [`Transformer`] implementations.
#[derive(Clone, Debug)]
pub struct RawRequest {
    /// Case-sensitive Bot API method name.
    pub method: &'static str,
    /// JSON or multipart request payload.
    pub payload: Payload,
    /// Numeric chat destination extracted prior to serialization, if known.
    pub target_chat_id: Option<i64>,
    /// Explicit queue rule selected on the typed request, if any.
    pub rule: Option<String>,
    /// Whether this request explicitly enables Telegram paid broadcast (`allow_paid_broadcast: true`).
    pub paid_broadcast: bool,
}

impl RawRequest {
    /// Parse the JSON parameter object, mutate it in place, and re-serialize it.
    pub fn modify_json(&mut self, mutate: impl FnOnce(&mut Value)) -> Result<(), JsonError> {
        let mut value: Value = serde_json::from_slice(self.payload.parameters())?;
        mutate(&mut value);
        let encoded = serde_json::to_vec(&value)?;
        self.payload.set_parameters(encoded);
        Ok(())
    }

    /// Whether this request can be safely re-sent across retry attempts.
    pub fn is_replayable(&self) -> bool {
        self.payload.is_replayable()
    }
}

/// Boxed future returned by an async [`Transformer`].
pub type TransformFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<u8>, ClientError<OpaqueError>>> + Send + 'a>>;

/// Terminal execution closure invoked at the end of the transformer chain.
pub(crate) type Terminal<'a> = Box<dyn FnOnce(RawRequest) -> TransformFuture<'a> + Send + 'a>;

/// Continuation representing the remaining transformers and the underlying transport.
pub struct Next<'a> {
    rest: &'a [Arc<dyn Transformer>],
    terminal: Terminal<'a>,
}

impl fmt::Debug for Next<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Next")
            .field("remaining", &self.rest.len())
            .finish()
    }
}

impl<'a> Next<'a> {
    pub(crate) fn new(rest: &'a [Arc<dyn Transformer>], terminal: Terminal<'a>) -> Self {
        Self { rest, terminal }
    }

    /// Forward `request` to the next transformer or the transport.
    pub fn run(self, request: RawRequest) -> TransformFuture<'a> {
        if let Some((first, tail)) = self.rest.split_first() {
            let next = Next {
                rest: tail,
                terminal: self.terminal,
            };
            first.transform(request, next)
        } else {
            (self.terminal)(request)
        }
    }
}

/// Middleware around an outgoing Bot API call.
///
/// Transformers execute in registration order: adding `A` then `B` runs
/// `A -> B -> transport -> B -> A`. A transformer can modify the payload,
/// short-circuit with a cached response, cancel with [`ClientError::Aborted`],
/// pace execution with an outbound queue, or forward unchanged.
pub trait Transformer: Send + Sync {
    /// Intercept one request and optionally call `next.run(request)`.
    fn transform<'a>(&'a self, request: RawRequest, next: Next<'a>) -> TransformFuture<'a>;
}

/// Wrap an async closure as a [`Transformer`].
pub struct FnTransformer<F>(F);

impl<F> fmt::Debug for FnTransformer<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FnTransformer").finish_non_exhaustive()
    }
}

/// Build a [`Transformer`] from a closure `Fn(RawRequest, Next<'_>) -> TransformFuture<'_>`.
pub fn transformer_fn<F>(f: F) -> FnTransformer<F>
where
    F: for<'a> Fn(RawRequest, Next<'a>) -> TransformFuture<'a> + Send + Sync,
{
    FnTransformer(f)
}

impl<F> Transformer for FnTransformer<F>
where
    F: for<'a> Fn(RawRequest, Next<'a>) -> TransformFuture<'a> + Send + Sync,
{
    fn transform<'a>(&'a self, request: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        (self.0)(request, next)
    }
}

pub use relega_telegram_types::ParseMode;

/// Client-wide default parameters injected into outgoing Bot API requests whenever
/// a method supports the field and the caller did not specify it explicitly.
///
/// Mirrors Bot API defaults cleanly across all generated methods:
/// - `parse_mode` (skipped when `parse_mode` or `entities` / `caption_entities` is set)
/// - `link_preview_options`
/// - `protect_content`
/// - `disable_notification`
/// - `allow_paid_broadcast` (also marks [`RawRequest::paid_broadcast`] for queue pacing)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientDefaults {
    /// Default parse mode applied when no explicit `parse_mode` or entities are set.
    pub parse_mode: Option<ParseMode>,
    /// Default link preview behavior for methods accepting `link_preview_options`.
    pub link_preview_options: Option<LinkPreviewOptions>,
    /// Default content protection flag for methods accepting `protect_content`.
    pub protect_content: Option<bool>,
    /// Default silent delivery flag for methods accepting `disable_notification`.
    pub disable_notification: Option<bool>,
    /// Default paid broadcast flag for methods accepting `allow_paid_broadcast`.
    pub allow_paid_broadcast: Option<bool>,
}

impl ClientDefaults {
    /// Create empty defaults (injects nothing until fields are configured).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a default [`ParseMode`].
    #[must_use]
    pub const fn parse_mode(mut self, mode: ParseMode) -> Self {
        self.parse_mode = Some(mode);
        self
    }

    /// Set default [`LinkPreviewOptions`].
    #[must_use]
    pub fn link_preview_options(mut self, options: LinkPreviewOptions) -> Self {
        self.link_preview_options = Some(options);
        self
    }

    /// Set default `protect_content`.
    #[must_use]
    pub const fn protect_content(mut self, enabled: bool) -> Self {
        self.protect_content = Some(enabled);
        self
    }

    /// Set default `disable_notification`.
    #[must_use]
    pub const fn disable_notification(mut self, enabled: bool) -> Self {
        self.disable_notification = Some(enabled);
        self
    }

    /// Set default `allow_paid_broadcast`.
    #[must_use]
    pub const fn allow_paid_broadcast(mut self, enabled: bool) -> Self {
        self.allow_paid_broadcast = Some(enabled);
        self
    }

    /// Apply configured defaults directly to a [`RawRequest`].
    pub fn apply(&self, request: &mut RawRequest) -> Result<(), JsonError> {
        if let Some(mode) = self.parse_mode {
            DefaultParseMode::new(mode).apply(request)?;
        }
        let method = request.method;
        let apply_preview =
            self.link_preview_options.is_some() && LINK_PREVIEW_METHODS.contains(&method);
        let apply_protect =
            self.protect_content.is_some() && PROTECT_CONTENT_METHODS.contains(&method);
        let apply_silent =
            self.disable_notification.is_some() && DISABLE_NOTIFICATION_METHODS.contains(&method);
        let apply_paid =
            self.allow_paid_broadcast.is_some() && ALLOW_PAID_BROADCAST_METHODS.contains(&method);

        if !(apply_preview || apply_protect || apply_silent || apply_paid) {
            return Ok(());
        }

        let preview_value = if apply_preview {
            self.link_preview_options
                .as_ref()
                .map(serde_json::to_value)
                .transpose()?
        } else {
            None
        };
        let mut injected_paid = false;

        request.modify_json(|value| {
            let Some(obj) = value.as_object_mut() else {
                return;
            };
            if let Some(preview) = preview_value
                && obj.get("link_preview_options").is_none_or(Value::is_null)
            {
                obj.insert("link_preview_options".to_owned(), preview);
            }
            if apply_protect
                && let Some(protect) = self.protect_content
                && obj.get("protect_content").is_none_or(Value::is_null)
            {
                obj.insert("protect_content".to_owned(), Value::Bool(protect));
            }
            if apply_silent
                && let Some(silent) = self.disable_notification
                && obj.get("disable_notification").is_none_or(Value::is_null)
            {
                obj.insert("disable_notification".to_owned(), Value::Bool(silent));
            }
            if apply_paid
                && let Some(paid) = self.allow_paid_broadcast
                && obj.get("allow_paid_broadcast").is_none_or(Value::is_null)
            {
                obj.insert("allow_paid_broadcast".to_owned(), Value::Bool(paid));
                if paid {
                    injected_paid = true;
                }
            }
        })?;

        if injected_paid {
            request.paid_broadcast = true;
        }
        Ok(())
    }
}

impl Transformer for ClientDefaults {
    fn transform<'a>(&'a self, mut request: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        let method = request.method;
        if let Err(source) = self.apply(&mut request) {
            return Box::pin(async move { Err(ClientError::Encode { method, source }) });
        }
        next.run(request)
    }
}

/// Transformer that injects a default `parse_mode` when none is explicitly set
/// and no `entities` / `caption_entities` field is supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultParseMode {
    mode: ParseMode,
}

impl DefaultParseMode {
    /// Create a default parse-mode transformer.
    pub const fn new(mode: ParseMode) -> Self {
        Self { mode }
    }

    /// Configured parse mode.
    pub const fn mode(&self) -> ParseMode {
        self.mode
    }

    /// Apply the default parse mode directly to a [`RawRequest`].
    pub fn apply(&self, request: &mut RawRequest) -> Result<(), JsonError> {
        let method = request.method;
        let top_pairs: Vec<_> = PARSE_MODE_FIELDS
            .iter()
            .filter(|&&(m, _, _)| m == method)
            .copied()
            .collect();
        let has_nested_media = matches!(
            method,
            "sendMediaGroup" | "editMessageMedia" | "sendPaidMedia"
        );
        if top_pairs.is_empty() && !has_nested_media {
            return Ok(());
        }
        let mode_str = self.mode.as_str();
        request.modify_json(|value| {
            let Some(obj) = value.as_object_mut() else {
                return;
            };
            for (_, pm_key, entities_key) in &top_pairs {
                let has_explicit = obj.get(*pm_key).is_some_and(|v| !v.is_null());
                let has_entities = obj.get(*entities_key).is_some_and(|v| !v.is_null());
                let has_content = match *pm_key {
                    "parse_mode" if *entities_key == "caption_entities" => {
                        obj.get("caption").is_some_and(|v| !v.is_null())
                    }
                    "text_parse_mode" => obj.get("text").is_some_and(|v| !v.is_null()),
                    "question_parse_mode" => obj.get("question").is_some_and(|v| !v.is_null()),
                    "explanation_parse_mode" => {
                        obj.get("explanation").is_some_and(|v| !v.is_null())
                    }
                    "description_parse_mode" => {
                        obj.get("description").is_some_and(|v| !v.is_null())
                    }
                    "custom_description_parse_mode" => {
                        obj.get("custom_description").is_some_and(|v| !v.is_null())
                    }
                    _ => true,
                };
                if has_content && !has_explicit && !has_entities {
                    obj.insert((*pm_key).to_owned(), Value::String(mode_str.to_owned()));
                }
            }
            if has_nested_media && let Some(media) = obj.get_mut("media") {
                apply_nested_media_parse_mode(media, mode_str);
            }
        })
    }
}

fn apply_nested_media_parse_mode(media: &mut Value, mode_str: &str) {
    if let Value::Array(items) = media {
        for item in items {
            apply_nested_media_parse_mode(item, mode_str);
        }
    } else if let Value::Object(map) = media {
        let has_caption = map.get("caption").is_some_and(|v| !v.is_null());
        let has_explicit = map.get("parse_mode").is_some_and(|v| !v.is_null());
        let has_entities = map.get("caption_entities").is_some_and(|v| !v.is_null());
        if has_caption && !has_explicit && !has_entities {
            map.insert("parse_mode".to_owned(), Value::String(mode_str.to_owned()));
        }
    }
}

impl Transformer for DefaultParseMode {
    fn transform<'a>(&'a self, mut request: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        let method = request.method;
        if let Err(source) = self.apply(&mut request) {
            return Box::pin(async move { Err(ClientError::Encode { method, source }) });
        }
        next.run(request)
    }
}

/// Per-bot `getMe` response cache with explicit invalidation.
///
/// Each [`GetMeCache::new`] instance is isolated to one bot. Cloning a cache shares
/// the same bot's entry; separate bots create separate `GetMeCache` instances.
/// Failed responses (`Err(...)` or Telegram `ok: false` envelopes) are never cached.
#[derive(Clone, Default)]
pub struct GetMeCache {
    cached: Arc<RwLock<Option<Vec<u8>>>>,
}

impl fmt::Debug for GetMeCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GetMeCache")
            .field("cached", &self.is_cached())
            .finish()
    }
}

impl GetMeCache {
    /// Create an empty cache isolated to one bot client.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear the cached `getMe` response so the next call reaches the transport.
    pub fn invalidate(&self) {
        *self.cached.write().expect("getMe cache lock poisoned") = None;
    }

    /// Returns `true` if a successful `getMe` response is currently cached.
    pub fn is_cached(&self) -> bool {
        self.cached
            .read()
            .expect("getMe cache lock poisoned")
            .is_some()
    }

    fn get(&self) -> Option<Vec<u8>> {
        self.cached
            .read()
            .expect("getMe cache lock poisoned")
            .clone()
    }

    fn store_if_ok(&self, bytes: &[u8]) {
        if let Ok(value) = serde_json::from_slice::<Value>(bytes)
            && value["ok"] == true
            && !value["result"].is_null()
        {
            *self.cached.write().expect("getMe cache lock poisoned") = Some(bytes.to_vec());
        }
    }
}

impl Transformer for GetMeCache {
    fn transform<'a>(&'a self, request: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        if request.method != GetMe::METHOD {
            return next.run(request);
        }
        if let Some(hit) = self.get() {
            return Box::pin(async move { Ok(hit) });
        }
        let cache = self.clone();
        Box::pin(async move {
            let result = next.run(request).await;
            if let Ok(ref bytes) = result {
                cache.store_if_ok(bytes);
            }
            result
        })
    }
}

/// Request-level observer tracking successful direct `answerCallbackQuery` calls
/// for currently active callback turns.
///
/// Install this transformer on [`Client`](crate::Client) via
/// [`Client::with_callback_answer_tracker`](crate::Client::with_callback_answer_tracker)
/// and pass a clone into `relega::telegram::reply::CallbackAnswerLayer::with_tracker`.
/// Only actively watched `callback_query_id`s are retained in memory; dropping
/// [`CallbackAnswerWatch`] releases its entry immediately.
#[derive(Clone, Default)]
pub struct CallbackAnswerTracker {
    active: Arc<Mutex<HashMap<String, Vec<Arc<AtomicBool>>>>>,
}

impl fmt::Debug for CallbackAnswerTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let watched = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("CallbackAnswerTracker")
            .field("watched", &watched)
            .finish()
    }
}

/// Active observation guard returned by [`CallbackAnswerTracker::watch`].
///
/// Automatically unregisters from the tracker on [`Drop`].
pub struct CallbackAnswerWatch {
    active: Arc<Mutex<HashMap<String, Vec<Arc<AtomicBool>>>>>,
    callback_query_id: String,
    answered: Arc<AtomicBool>,
}

impl fmt::Debug for CallbackAnswerWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallbackAnswerWatch")
            .field("callback_query_id", &self.callback_query_id)
            .field("answered", &self.is_answered())
            .finish_non_exhaustive()
    }
}

impl CallbackAnswerWatch {
    /// Returns `true` if a successful `answerCallbackQuery` for this query was observed
    /// through the tracked client while this watch was active.
    #[must_use]
    pub fn is_answered(&self) -> bool {
        self.answered.load(Ordering::Acquire)
    }
}

impl Drop for CallbackAnswerWatch {
    fn drop(&mut self) {
        let mut map = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entries) = map.get_mut(&self.callback_query_id) {
            entries.retain(|flag| !Arc::ptr_eq(flag, &self.answered));
            if entries.is_empty() {
                map.remove(&self.callback_query_id);
            }
        }
    }
}

impl CallbackAnswerTracker {
    /// Create a fresh callback-answer tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Begin watching for a successful `answerCallbackQuery` matching `callback_query_id`.
    #[must_use]
    pub fn watch(&self, callback_query_id: impl Into<String>) -> CallbackAnswerWatch {
        let id = callback_query_id.into();
        let answered = Arc::new(AtomicBool::new(false));
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.clone())
            .or_default()
            .push(Arc::clone(&answered));
        CallbackAnswerWatch {
            active: Arc::clone(&self.active),
            callback_query_id: id,
            answered,
        }
    }

    fn record_answered(&self, callback_query_id: &str) {
        let map = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entries) = map.get(callback_query_id) {
            for flag in entries {
                flag.store(true, Ordering::Release);
            }
        }
    }
}

fn extract_callback_query_id(parameters: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(parameters).ok()?;
    value
        .get("callback_query_id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

/// Capability trait exposing a client's built-in [`CallbackAnswerTracker`], if configured.
///
/// Implemented automatically for [`Client<T>`](crate::Client) and
/// [`DynClient`](crate::DynClient) so `CallbackAnswerLayer` can observe direct
/// `answerCallbackQuery` calls without requiring manual double-wiring.
pub trait HasCallbackAnswerTracker {
    /// Return a clone of the attached [`CallbackAnswerTracker`], if any.
    fn callback_answer_tracker(&self) -> Option<CallbackAnswerTracker> {
        None
    }
}

fn response_is_ok(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes).is_ok_and(|v| v["ok"] == true && v["result"] == true)
}

impl Transformer for CallbackAnswerTracker {
    fn transform<'a>(&'a self, request: RawRequest, next: Next<'a>) -> TransformFuture<'a> {
        if request.method != AnswerCallbackQuery::METHOD {
            return next.run(request);
        }
        let query_id = extract_callback_query_id(request.payload.parameters());
        let tracker = self.clone();
        Box::pin(async move {
            let result = next.run(request).await;
            if let Some(id) = query_id
                && let Ok(ref bytes) = result
                && response_is_ok(bytes)
            {
                tracker.record_answered(&id);
            }
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn client_defaults_injects_missing_fields_and_respects_explicit_overrides() {
        let defaults = ClientDefaults::new()
            .parse_mode(ParseMode::Html)
            .link_preview_options(LinkPreviewOptions::new().is_disabled(true))
            .protect_content(true)
            .disable_notification(true)
            .allow_paid_broadcast(true);

        let mut req = RawRequest {
            method: "sendMessage",
            payload: Payload::Json(
                serde_json::to_vec(&json!({
                    "chat_id": 1,
                    "text": "hi",
                    "protect_content": false
                }))
                .expect("json"),
            ),
            target_chat_id: Some(1),
            rule: None,
            paid_broadcast: false,
        };
        defaults.apply(&mut req).expect("apply defaults");
        assert!(req.paid_broadcast);
        let body: Value = serde_json::from_slice(req.payload.parameters()).expect("parse");
        assert_eq!(body["parse_mode"], "HTML");
        assert_eq!(body["link_preview_options"]["is_disabled"], true);
        assert_eq!(body["protect_content"], false);
        assert_eq!(body["disable_notification"], true);
        assert_eq!(body["allow_paid_broadcast"], true);

        // Method that doesn't accept those fields stays untouched.
        let mut get_me = RawRequest {
            method: "getMe",
            payload: Payload::Json(b"{}".to_vec()),
            target_chat_id: None,
            rule: None,
            paid_broadcast: false,
        };
        defaults.apply(&mut get_me).expect("apply on getMe");
        assert!(!get_me.paid_broadcast);
        assert_eq!(get_me.payload.parameters(), b"{}");
    }
}
