//! Request/response transformers (`A -> B -> transport -> B -> A`), default parse mode,
//! and per-bot `getMe` caching.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::pin::Pin;
use std::sync::{Arc, RwLock};

use serde_json::{Error as JsonError, Value};

use crate::requests::{GetMe, PARSE_MODE_FIELDS};
use crate::{ClientError, Multipart, Request};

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

/// Telegram formatting mode injected by [`DefaultParseMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParseMode {
    /// Telegram HTML formatting (`"HTML"`).
    Html,
    /// Telegram `MarkdownV2` formatting (`"MarkdownV2"`).
    MarkdownV2,
    /// Legacy Telegram Markdown formatting (`"Markdown"`).
    Markdown,
}

impl ParseMode {
    /// Exact Bot API wire string for this parse mode.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Html => "HTML",
            Self::MarkdownV2 => "MarkdownV2",
            Self::Markdown => "Markdown",
        }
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
    match media {
        Value::Array(items) => {
            for item in items {
                apply_nested_media_parse_mode(item, mode_str);
            }
        }
        Value::Object(map) => {
            let has_caption = map.get("caption").is_some_and(|v| !v.is_null());
            let has_explicit = map.get("parse_mode").is_some_and(|v| !v.is_null());
            let has_entities = map.get("caption_entities").is_some_and(|v| !v.is_null());
            if has_caption && !has_explicit && !has_entities {
                map.insert("parse_mode".to_owned(), Value::String(mode_str.to_owned()));
            }
        }
        _ => {}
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
