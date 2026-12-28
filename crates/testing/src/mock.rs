//! Deterministic JSON transports for the real Telegram client, with a shared call log.

use std::collections::{HashMap, HashSet};
use std::error::Error as StdError;
use std::fmt;
use std::future::ready;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use relega_telegram_client::{Client, Multipart, Request, Transport, TransportErrorKind};
use serde::de::DeserializeOwned;
use serde_json::{Error, Value, json};

use crate::Gate;
use crate::render::format_calls_transcript;

/// Error returned when decoding a recorded [`Call`] back into a typed Bot API [`Request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallDecodeError {
    message: String,
}

impl CallDecodeError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for CallDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for CallDecodeError {}

/// One outbound Bot API request. No endpoint or credentials are recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// Case-sensitive Bot API method.
    pub method: &'static str,
    /// Decoded request parameters.
    pub body: Value,
}

impl Call {
    /// Deserialize this recorded call back into a typed Bot API [`Request`].
    ///
    /// Works for both JSON and multipart requests (with uploaded fields restored as
    /// `FileSource::Upload(InputFile)`).
    ///
    /// # Errors
    /// Returns [`CallDecodeError`] if `self.method != R::METHOD` or if `self.body` cannot be
    /// deserialized as `R`.
    pub fn decode<R: Request + DeserializeOwned>(&self) -> Result<R, CallDecodeError> {
        if self.method != R::METHOD {
            return Err(CallDecodeError::new(format!(
                "expected method `{}`, got `{}`",
                R::METHOD,
                self.method
            )));
        }
        serde_json::from_value(self.body.clone()).map_err(|err| {
            CallDecodeError::new(format!(
                "failed to decode `{}` request from recorded body: {err}",
                R::METHOD
            ))
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RecordedCall {
    pub(crate) call: Call,
    pub(crate) response_message_id: Option<i64>,
    pub(crate) response_ok: Option<bool>,
}

impl RecordedCall {
    pub(crate) const fn succeeded(&self) -> bool {
        !matches!(self.response_ok, Some(false))
    }
}

type UploadedFields = Vec<(String, Vec<u8>)>;

#[derive(Default, Debug)]
struct CallsInner {
    calls: Vec<Call>,
    multipart_bytes: Vec<Option<UploadedFields>>,
    response_message_ids: Vec<Option<i64>>,
    response_ok: Vec<Option<bool>>,
    extra_message_ids: usize,
}

/// Clones share a single ordered log. Reading calls never consumes them.
#[derive(Clone, Default, Debug)]
pub struct Calls(Arc<Mutex<CallsInner>>);

impl Calls {
    /// Record a call from a custom test double.
    pub fn record(&self, method: &'static str, body: Value) {
        let _ = self.push(Call { method, body });
    }

    fn push(&self, call: Call) -> usize {
        self.push_with_id_slot(call, None, false).0
    }

    fn push_with_id_slot(
        &self,
        call: Call,
        multipart_bytes: Option<Vec<(String, Vec<u8>)>>,
        reserve_media_group: bool,
    ) -> (usize, usize) {
        let mut inner = self.0.lock().expect("call log poisoned");
        let index = inner.calls.len();
        let id_index = index.saturating_add(inner.extra_message_ids);
        if reserve_media_group && call.method == "sendMediaGroup" {
            let count = call
                .body
                .get("media")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            inner.extra_message_ids = inner
                .extra_message_ids
                .saturating_add(count.saturating_sub(1));
        }
        inner.calls.push(call);
        inner.multipart_bytes.push(multipart_bytes);
        inner.response_message_ids.push(None);
        inner.response_ok.push(None);
        (index, id_index)
    }

    fn decode_inner<R: Request + DeserializeOwned>(
        call: &Call,
        files: Option<&[(String, Vec<u8>)]>,
    ) -> Result<R, CallDecodeError> {
        if call.method != R::METHOD {
            return Err(CallDecodeError::new(format!(
                "expected method `{}`, got `{}`",
                R::METHOD,
                call.method
            )));
        }
        let mut body = call.body.clone();
        if let Some(files) = files
            && let Value::Object(map) = &mut body
        {
            for (field, bytes) in files {
                if let Some(Value::Object(meta)) = map.get_mut(field) {
                    meta.insert(
                        "bytes".to_owned(),
                        Value::Array(bytes.iter().copied().map(Value::from).collect()),
                    );
                }
            }
        }
        serde_json::from_value(body).map_err(|err| {
            CallDecodeError::new(format!(
                "failed to decode `{}` request from recorded body: {err}",
                R::METHOD
            ))
        })
    }

    /// Decode every recorded call matching `R::METHOD` back into `R` (restoring multipart bytes).
    ///
    /// # Errors
    /// Returns [`CallDecodeError`] if any matching call fails deserialization.
    pub fn calls_of<R: Request + DeserializeOwned>(&self) -> Result<Vec<R>, CallDecodeError> {
        let inner = self.0.lock().expect("call log poisoned");
        let mut out = Vec::new();
        for (call, files) in inner.calls.iter().zip(inner.multipart_bytes.iter()) {
            if call.method == R::METHOD {
                out.push(Self::decode_inner(call, files.as_deref())?);
            }
        }
        Ok(out)
    }

    /// Find and decode the first recorded call matching `R::METHOD` into a typed [`Request`].
    ///
    /// # Errors
    /// Returns [`CallDecodeError`] if no matching call exists or deserialization fails.
    pub fn try_expect_call<R: Request + DeserializeOwned>(&self) -> Result<R, CallDecodeError> {
        let inner = self.0.lock().expect("call log poisoned");
        for (call, files) in inner.calls.iter().zip(inner.multipart_bytes.iter()) {
            if call.method == R::METHOD {
                return Self::decode_inner(call, files.as_deref());
            }
        }
        Err(CallDecodeError::new(format!(
            "expected recorded call `{}`, found none",
            R::METHOD
        )))
    }

    /// Decode the first recorded call matching `R::METHOD`, panicking with context if absent.
    #[track_caller]
    #[must_use]
    pub fn expect_call<R: Request + DeserializeOwned>(&self) -> R {
        self.try_expect_call::<R>()
            .unwrap_or_else(|err| panic!("{err}\n{}", self.transcript()))
    }

    pub(crate) fn record_response_json(&self, index: usize, response: &Value) {
        let ok = response.get("ok").and_then(Value::as_bool) == Some(true);
        let msg_id = if ok {
            response
                .get("result")
                .and_then(|res| res.get("message_id"))
                .and_then(Value::as_i64)
        } else {
            None
        };
        let mut inner = self.0.lock().expect("call log poisoned");
        if let Some(slot) = inner.response_ok.get_mut(index) {
            *slot = Some(ok);
        }
        if let Some(id) = msg_id
            && let Some(slot) = inner.response_message_ids.get_mut(index)
        {
            *slot = Some(id);
        }
    }

    pub(crate) fn record_response_error(&self, index: usize) {
        let mut inner = self.0.lock().expect("call log poisoned");
        if let Some(slot) = inner.response_ok.get_mut(index) {
            *slot = Some(false);
        }
    }

    /// Observed Telegram `result.message_id` returned by the mock for call `index`, if any.
    #[must_use]
    pub fn response_message_id(&self, index: usize) -> Option<i64> {
        self.0
            .lock()
            .expect("call log poisoned")
            .response_message_ids
            .get(index)
            .copied()
            .flatten()
    }

    /// Whether the mock response for call `index` reported `"ok": true` (`Some(false)` on API or
    /// transport error, `None` when recorded manually via [`Self::record`]).
    #[must_use]
    pub fn response_ok(&self, index: usize) -> Option<bool> {
        self.0
            .lock()
            .expect("call log poisoned")
            .response_ok
            .get(index)
            .copied()
            .flatten()
    }

    /// The current cursor for [`Self::since`].
    pub fn len(&self) -> usize {
        self.0.lock().expect("call log poisoned").calls.len()
    }

    /// Whether the log is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// All calls so far, in request order.
    pub fn snapshot(&self) -> Vec<Call> {
        self.since(0)
    }

    /// Calls recorded after a prior [`Self::len`] reading.
    pub fn since(&self, offset: usize) -> Vec<Call> {
        self.0.lock().expect("call log poisoned").calls[offset..].to_vec()
    }

    /// Calls together with their recorded mock response `message_id`s starting at `offset`.
    #[must_use]
    pub fn since_with_ids(&self, offset: usize) -> Vec<(Call, Option<i64>)> {
        let inner = self.0.lock().expect("call log poisoned");
        inner.calls[offset..]
            .iter()
            .cloned()
            .zip(inner.response_message_ids[offset..].iter().copied())
            .collect()
    }

    pub(crate) fn since_with_outcomes(&self, offset: usize) -> Vec<RecordedCall> {
        let inner = self.0.lock().expect("call log poisoned");
        inner.calls[offset..]
            .iter()
            .cloned()
            .zip(inner.response_message_ids[offset..].iter().copied())
            .zip(inner.response_ok[offset..].iter().copied())
            .map(|((call, response_message_id), response_ok)| RecordedCall {
                call,
                response_message_id,
                response_ok,
            })
            .collect()
    }

    /// Render this log in Telega's snapshot format.
    pub fn transcript(&self) -> String {
        transcript(&self.snapshot())
    }
}

/// Number the requests and pretty-print their JSON with recursively sorted keys.
///
/// Unlike [`crate::render::calls_transcript`], this always prints the JSON body
/// (including `{}` for parameterless requests).
pub fn transcript(calls: &[Call]) -> String {
    format_calls_transcript(calls, false)
}

/// Wrap a successful Bot API result.
pub fn ok_response(result: Value) -> Value {
    let mut envelope = json!({"ok": true});
    envelope["result"] = result;
    envelope
}

/// A successful response for methods returning `true`.
pub fn bool_response() -> Value {
    ok_response(Value::Bool(true))
}

/// A rejected request in Bot API envelope format.
pub fn error_response(code: i64, description: &str) -> Value {
    json!({"ok": false, "error_code": code, "description": description})
}

/// Default message and copy responses for a recorded call. Unknown methods fail
/// with a Telegram 404 so that tests cannot accidentally accept an unscripted call.
pub fn message_response(call: &Call, index: usize) -> Value {
    match call.method {
        "sendMessage" => {
            let chat = match &call.body["chat_id"] {
                Value::Number(id) => json!({
                    "id": id, "type": if id.as_i64().is_some_and(|id| id < 0) { "group" } else { "private" }
                }),
                Value::String(name) => json!({
                    "id": -1, "type": "channel", "username": name.trim_start_matches('@')
                }),
                _ => return error_response(400, "missing chat_id"),
            };
            ok_response(json!({
                "message_id": index + 1, "date": 1, "chat": chat, "text": call.body["text"],
                "reply_markup": message_reply_markup(&call.body),
                "message_thread_id": call.body["message_thread_id"],
                "business_connection_id": call.body["business_connection_id"]
            }))
        }
        "copyMessage" => ok_response(json!({"message_id": index + 1})),
        _ => error_response(404, &format!("unscripted method {}", call.method)),
    }
}

fn message_reply_markup(body: &Value) -> Value {
    body.get("reply_markup")
        .filter(|markup| markup.get("inline_keyboard").is_some())
        .cloned()
        .unwrap_or(Value::Null)
}

fn chat_from_body(body: &Value) -> Result<Value, Value> {
    match body.get("chat_id") {
        Some(Value::Number(id)) => Ok(json!({
            "id": id,
            "type": if id.as_i64().is_some_and(|v| v < 0) { "group" } else { "private" }
        })),
        Some(Value::String(name)) if !name.is_empty() => Ok(json!({
            "id": -1,
            "type": "channel",
            "username": name.trim_start_matches('@')
        })),
        _ => Err(error_response(400, "Bad Request: chat_id is empty")),
    }
}

fn multipart_body_and_bytes(form: &Multipart) -> Result<(Value, UploadedFields), Error> {
    let mut body: Value = serde_json::from_slice(&form.parameters)?;
    let mut raw_bytes = Vec::new();
    if let Value::Object(map) = &mut body {
        for (field, file) in &form.files {
            let mut meta = json!({ "filename": file.filename });
            if let Some(mime) = &file.mime_type {
                meta["mime_type"] = Value::String(mime.clone());
            }
            if let Some(bytes) = file.as_bytes() {
                meta["bytes_len"] = Value::from(bytes.len());
                raw_bytes.push((field.clone(), bytes.to_vec()));
            }
            map.insert(field.clone(), meta);
        }
    }
    Ok((body, raw_bytes))
}

fn multipart_body(form: &Multipart) -> Result<Value, Error> {
    multipart_body_and_bytes(form).map(|(body, _)| body)
}

fn has_callback_reply_target(body: &Value) -> bool {
    body.get("callback_query_id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
        || body
            .get("ephemeral_message_parameters")
            .and_then(|ephem| ephem.get("callback_query_id"))
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
}

fn mock_send_message_response(body: &Value, next_id: i64) -> Value {
    let chat = match chat_from_body(body) {
        Ok(chat) => chat,
        Err(_) if has_callback_reply_target(body) => json!({ "id": 1, "type": "private" }),
        Err(err) => return err,
    };
    ok_response(json!({
        "message_id": next_id,
        "date": 1,
        "chat": chat,
        "text": body.get("text").cloned().unwrap_or(Value::Null),
        "caption": body.get("caption").cloned().unwrap_or(Value::Null),
        "reply_markup": message_reply_markup(body),
        "message_thread_id": body.get("message_thread_id").cloned().unwrap_or(Value::Null),
        "business_connection_id": body.get("business_connection_id").cloned().unwrap_or(Value::Null)
    }))
}

fn mock_edit_message_response(body: &Value, next_id: i64) -> Value {
    if body.get("inline_message_id").is_some() {
        return bool_response();
    }
    let chat = match chat_from_body(body) {
        Ok(chat) => chat,
        Err(err) => return err,
    };
    let message_id = body
        .get("message_id")
        .and_then(Value::as_i64)
        .unwrap_or(next_id);
    ok_response(json!({
        "message_id": message_id,
        "date": 1,
        "chat": chat,
        "text": body.get("text").cloned().unwrap_or(Value::Null),
        "caption": body.get("caption").cloned().unwrap_or(Value::Null),
        "reply_markup": message_reply_markup(body),
    }))
}

fn mock_get_me_response() -> Value {
    ok_response(json!({
        "id": 1,
        "is_bot": true,
        "first_name": "MockBot",
        "username": "mock_bot",
        "can_join_groups": true,
        "can_read_all_group_messages": false,
        "supports_guest_queries": false,
        "supports_inline_queries": true,
        "needs_inline_query_location": false,
        "can_connect_to_business": false,
        "has_main_web_app": false,
        "has_topics_enabled": false,
        "allows_users_to_create_topics": false,
        "has_topic_sidebar": false,
        "can_manage_bots": false,
        "supports_join_request_queries": false
    }))
}

/// Extended offline response handler covering text, media, edits, deletions,
/// callback answers, dice, polls, stickers, forwards, albums, payments, widgets,
/// themes, and Bot API 10.5 queries.
///
/// Methods requiring `chat_id` (when `inline_message_id` and callback ephemeral targets
/// are absent) return a Telegram 400 `"Bad Request: chat_id is empty"` envelope if
/// `chat_id` is missing; unknown methods return a Telegram 404 envelope.
#[expect(
    clippy::too_many_lines,
    reason = "single method dispatch table covering all Bot API mock responses"
)]
pub fn interactive_response(call: &Call, index: usize) -> Value {
    let next_id = i64::try_from(index).unwrap_or(0).saturating_add(1);
    match call.method {
        "sendMessage" | "sendPhoto" | "sendVideo" | "sendAnimation" | "sendDocument"
        | "sendAudio" | "sendVoice" | "sendDice" | "sendPoll" | "sendSticker" | "sendLocation"
        | "sendVenue" | "sendContact" | "sendGame" | "sendInvoice" | "sendPaidMedia"
        | "sendRichMessage" | "sendWidget" | "sendSharedWidget" | "forwardMessage" => {
            mock_send_message_response(&call.body, next_id)
        }
        "sendMessageDraft" | "sendRichMessageDraft" => {
            if let Err(err) = chat_from_body(&call.body) {
                return err;
            }
            if call.body.get("draft_id").and_then(Value::as_i64) == Some(0) {
                return error_response(400, "Bad Request: draft_id must be non-zero");
            }
            bool_response()
        }
        "editMessageText"
        | "editMessageMedia"
        | "editMessageReplyMarkup"
        | "editMessageCaption" => mock_edit_message_response(&call.body, next_id),
        "sendMediaGroup" => {
            let chat = match chat_from_body(&call.body) {
                Ok(chat) => chat,
                Err(err) => return err,
            };
            let count = call
                .body
                .get("media")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            let msgs: Vec<Value> = (0..count)
                .map(|offset| {
                    let mid = next_id.saturating_add(i64::try_from(offset).unwrap_or(0));
                    json!({ "message_id": mid, "date": 1, "chat": chat })
                })
                .collect();
            ok_response(Value::Array(msgs))
        }
        "copyMessage" => {
            if let Err(err) = chat_from_body(&call.body) {
                return err;
            }
            ok_response(json!({"message_id": next_id}))
        }
        "deleteMessage" | "sendChatAction" | "setMessageReaction" => {
            if let Err(err) = chat_from_body(&call.body) {
                return err;
            }
            bool_response()
        }
        "getMe" => mock_get_me_response(),
        "getChatMember" => {
            if let Err(err) = chat_from_body(&call.body) {
                return err;
            }
            let user_id = call
                .body
                .get("user_id")
                .and_then(Value::as_i64)
                .unwrap_or(1);
            ok_response(json!({
                "status": "member",
                "user": { "id": user_id, "is_bot": false, "first_name": "Member" }
            }))
        }
        "createInvoiceLink" => ok_response(json!(format!("https://t.me/$mock_invoice_{next_id}"))),
        "answerWebAppQuery" => {
            ok_response(json!({ "inline_message_id": format!("inline_{next_id}") }))
        }
        "getMyStarBalance" => ok_response(json!({ "amount": 1000, "nanostar_amount": 0 })),
        "getStarTransactions" => ok_response(json!({ "transactions": [] })),
        "getChatShareThemeBackdrops" => ok_response(json!({ "backdrops": [] })),
        "getMyCommands" => ok_response(json!([])),
        "getManagedBotToken" => {
            let user_id = call
                .body
                .get("user_id")
                .and_then(Value::as_i64)
                .unwrap_or(100);
            ok_response(json!(format!("{user_id}:MOCK_MANAGED_BOT_TOKEN")))
        }
        "getBusinessConnection" => {
            let conn_id = call
                .body
                .get("business_connection_id")
                .and_then(Value::as_str)
                .unwrap_or("conn_1");
            ok_response(json!({
                "id": conn_id,
                "user": { "id": 10, "is_bot": false, "first_name": "Owner" },
                "user_chat_id": 10,
                "date": 1,
                "is_enabled": true,
                "rights": { "can_reply": true, "can_read_messages": true }
            }))
        }
        "answerCallbackQuery"
        | "setMyCommands"
        | "deleteMyCommands"
        | "setMyName"
        | "setMyDescription"
        | "setMyShortDescription"
        | "setWebhook"
        | "deleteWebhook"
        | "deleteMessages"
        | "readBusinessMessage"
        | "deleteBusinessMessages"
        | "answerInlineQuery"
        | "answerShippingQuery"
        | "answerPreCheckoutQuery"
        | "refundStarPayment"
        | "editUserStarSubscription"
        | "answerWidgetQuery"
        | "editMessageWidgetData"
        | "editSharedWidgetData"
        | "deleteBusinessAccountGift" => bool_response(),
        _ => error_response(404, &format!("unscripted method {}", call.method)),
    }
}

/// Create a recording client supporting text, media, multipart uploads, edits,
/// deletions, albums without `message_id` collisions, and callback responses.
pub fn interactive_client() -> (Client<Mock>, Calls) {
    let calls = Calls::default();
    let transport = Mock {
        calls: calls.clone(),
        respond: Arc::new(interactive_response as fn(&Call, usize) -> Value),
        reserve_media_group: true,
    };
    (
        Client::new(transport).with_callback_answer_tracking(),
        calls,
    )
}

/// A recording transport that holds one concrete responder shared by client clones.
pub struct Mock<F = fn(&Call, usize) -> Value> {
    calls: Calls,
    respond: Arc<F>,
    reserve_media_group: bool,
}

impl<F> Clone for Mock<F> {
    fn clone(&self) -> Self {
        Self {
            calls: self.calls.clone(),
            respond: Arc::clone(&self.respond),
            reserve_media_group: self.reserve_media_group,
        }
    }
}

impl<F: Fn(&Call, usize) -> Value + Send + Sync> Mock<F> {
    fn dispatch_body(
        &self,
        method: &'static str,
        body: Value,
        multipart_bytes: Option<Vec<(String, Vec<u8>)>>,
    ) -> Result<Vec<u8>, Error> {
        let call = Call { method, body };
        // Release the lock before running user code, which may inspect this log.
        let (index, id_index) =
            self.calls
                .push_with_id_slot(call.clone(), multipart_bytes, self.reserve_media_group);
        let response = (self.respond)(&call, id_index);
        self.calls.record_response_json(index, &response);
        serde_json::to_vec(&response)
    }
}

impl<F: Fn(&Call, usize) -> Value + Send + Sync> Transport for Mock<F> {
    type Error = Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Error>> + Send {
        ready(serde_json::from_slice(&body).and_then(|body| self.dispatch_body(method, body, None)))
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Error>> + Send> {
        Some(ready(multipart_body_and_bytes(&form).and_then(
            |(body, bytes)| self.dispatch_body(method, body, Some(bytes)),
        )))
    }
}

/// A client with the default [`message_response`] behavior.
pub type MockClient = Client<Mock>;

/// Create a recording client for `sendMessage` and `copyMessage`.
pub fn message_client() -> (MockClient, Calls) {
    stateful_client(message_response)
}

/// Supply a complete response envelope for each request and its zero-based index.
pub fn stateful_client<F>(handler: F) -> (Client<Mock<F>>, Calls)
where
    F: Fn(&Call, usize) -> Value + Send + Sync,
{
    let calls = Calls::default();
    let transport = Mock {
        calls: calls.clone(),
        respond: Arc::new(handler),
        reserve_media_group: false,
    };
    (
        Client::new(transport).with_callback_answer_tracking(),
        calls,
    )
}

/// Override responses by exact method name. The first matching route wins.
/// Unmatched requests use [`message_response`].
pub fn routed_client(
    routes: impl IntoIterator<Item = (&'static str, Value)>,
) -> (Client<impl Transport<Error = Error> + Clone + Send>, Calls) {
    let routes: Vec<_> = routes.into_iter().collect();
    stateful_client(move |call, index| {
        routes
            .iter()
            .find(|(method, _)| *method == call.method)
            .map_or_else(|| message_response(call, index), |(_, body)| body.clone())
    })
}

/// Transport-level failure simulated by [`StubTransport`].
#[derive(Debug)]
#[non_exhaustive]
pub enum MockTransportError {
    /// Request parameters were not valid JSON.
    Json(Error),
    /// The server received the request and dropped the connection before responding.
    /// Non-idempotent requests such as `sendMessage` classify this as `Outcome::Unknown`.
    ConnectionDropped,
    /// Simulated HTTP 5xx server error without a Telegram JSON envelope.
    ServerStatus {
        /// HTTP status code (e.g. 502 or 503).
        status: u16,
        /// Safe diagnostic body.
        body: String,
    },
    /// Permanent non-retryable transport failure.
    Permanent(String),
}

impl fmt::Display for MockTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(err) => write!(f, "mock JSON error: {err}"),
            Self::ConnectionDropped => f.write_str("connection dropped after request was sent"),
            Self::ServerStatus { status, body } => write!(f, "HTTP {status}: {body}"),
            Self::Permanent(message) => f.write_str(message),
        }
    }
}

impl StdError for MockTransportError {}

/// Outcome produced by a matching rule in [`StubBuilder`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum StubAction {
    /// Return an immediate Bot API JSON envelope.
    Respond(Value),
    /// Record the call, then simulate a dropped connection before the response arrives.
    DropConnection,
    /// Record the call, then return a transient HTTP 5xx transport error.
    ServerError {
        /// HTTP status code.
        status: u16,
        /// Safe diagnostic text.
        body: String,
    },
    /// Record the call, then return a permanent transport error.
    PermanentError(String),
    /// Pause on `gate` before performing `then` (deterministic delayed response).
    Delayed {
        /// Barrier that suspends this response until released.
        gate: Gate,
        /// Action executed after the gate releases.
        then: Box<StubAction>,
    },
}

impl StubAction {
    /// Return an immediate JSON envelope.
    pub const fn respond(value: Value) -> Self {
        Self::Respond(value)
    }

    /// Delay this action until `gate` is released.
    #[must_use]
    pub fn delayed(self, gate: Gate) -> Self {
        Self::Delayed {
            gate,
            then: Box::new(self),
        }
    }
}

type MatchFn = Box<dyn Fn(&Call) -> bool + Send + Sync>;
type FallbackFn = Box<dyn Fn(&Call, usize) -> StubAction + Send + Sync>;

struct StubRule {
    matches: MatchFn,
    action: StubAction,
}

struct StubInner {
    rules: Vec<StubRule>,
    fallback: FallbackFn,
}

/// Configurable recording transport supporting method+body matching, delayed
/// responses via [`Gate`], dropped connections, and reusable [`Calls`] logs.
#[derive(Clone)]
pub struct StubTransport {
    calls: Calls,
    inner: Arc<StubInner>,
}

/// Client backed by [`StubTransport`].
pub type StubClient = Client<StubTransport>;

/// Builder for [`StubClient`] rules. First matching rule wins.
pub struct StubBuilder {
    calls: Calls,
    rules: Vec<StubRule>,
    fallback: FallbackFn,
}

/// Start configuring a [`StubClient`] with method+body matching, delays, and fault injection.
pub fn stub() -> StubBuilder {
    StubBuilder {
        calls: Calls::default(),
        rules: Vec::new(),
        fallback: Box::new(|call, index| StubAction::Respond(message_response(call, index))),
    }
}

impl StubBuilder {
    /// Reuse an existing [`Calls`] journal instead of creating a new one.
    #[must_use]
    pub fn with_calls(mut self, calls: Calls) -> Self {
        self.calls = calls;
        self
    }

    /// Match requests by exact Bot API method name.
    #[must_use]
    pub fn on_method(self, method: &'static str, action: StubAction) -> Self {
        self.on_match(move |call| call.method == method, action)
    }

    /// Match requests using an arbitrary predicate over both method and JSON body.
    #[must_use]
    pub fn on_match(
        mut self,
        predicate: impl Fn(&Call) -> bool + Send + Sync + 'static,
        action: StubAction,
    ) -> Self {
        self.rules.push(StubRule {
            matches: Box::new(predicate),
            action,
        });
        self
    }

    /// Match a specific typed [`Request`] by exact method name and serialized JSON body.
    #[must_use]
    pub fn on_request<R: Request>(self, request: R, action: StubAction) -> Self {
        let parameters = serde_json::to_vec(&request).expect("valid stub request");
        let files = request.into_files();
        let body = if files.is_empty() {
            serde_json::from_slice(&parameters).expect("valid stub request JSON")
        } else {
            multipart_body(&Multipart { parameters, files }).expect("valid stub multipart JSON")
        };
        self.on_match(
            move |call| call.method == R::METHOD && call.body == body,
            action,
        )
    }

    /// Override the fallback action used when no rule matches.
    #[must_use]
    pub fn fallback(
        mut self,
        handler: impl Fn(&Call, usize) -> StubAction + Send + Sync + 'static,
    ) -> Self {
        self.fallback = Box::new(handler);
        self
    }

    /// Build the [`StubClient`] and return its shared [`Calls`] log.
    pub fn build(self) -> (StubClient, Calls) {
        let calls = self.calls.clone();
        let transport = StubTransport {
            calls: self.calls,
            inner: Arc::new(StubInner {
                rules: self.rules,
                fallback: self.fallback,
            }),
        };
        (
            Client::new(transport).with_callback_answer_tracking(),
            calls,
        )
    }
}

fn execute_action(
    calls: Calls,
    index: usize,
    action: StubAction,
) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, MockTransportError>> + Send>> {
    Box::pin(async move {
        let mut current = action;
        loop {
            match current {
                StubAction::Delayed { gate, then } => {
                    gate.pause().await;
                    current = *then;
                }
                StubAction::Respond(value) => {
                    calls.record_response_json(index, &value);
                    return serde_json::to_vec(&value).map_err(MockTransportError::Json);
                }
                StubAction::DropConnection => {
                    calls.record_response_error(index);
                    return Err(MockTransportError::ConnectionDropped);
                }
                StubAction::ServerError { status, body } => {
                    calls.record_response_error(index);
                    return Err(MockTransportError::ServerStatus { status, body });
                }
                StubAction::PermanentError(message) => {
                    calls.record_response_error(index);
                    return Err(MockTransportError::Permanent(message));
                }
            }
        }
    })
}

impl StubTransport {
    fn resolve_body(
        &self,
        method: &'static str,
        body: Value,
        multipart_bytes: Option<Vec<(String, Vec<u8>)>>,
    ) -> (usize, StubAction) {
        let call = Call { method, body };
        let (index, _) = self
            .calls
            .push_with_id_slot(call.clone(), multipart_bytes, false);
        let action = self
            .inner
            .rules
            .iter()
            .find(|rule| (rule.matches)(&call))
            .map_or_else(
                || (self.inner.fallback)(&call, index),
                |rule| rule.action.clone(),
            );
        (index, action)
    }

    fn resolve(
        &self,
        method: &'static str,
        bytes: &[u8],
    ) -> Result<(usize, StubAction), MockTransportError> {
        let body: Value = serde_json::from_slice(bytes).map_err(MockTransportError::Json)?;
        Ok(self.resolve_body(method, body, None))
    }

    fn resolve_multipart(
        &self,
        method: &'static str,
        form: &Multipart,
    ) -> Result<(usize, StubAction), MockTransportError> {
        let (body, raw_bytes) = multipart_body_and_bytes(form).map_err(MockTransportError::Json)?;
        Ok(self.resolve_body(method, body, Some(raw_bytes)))
    }
}

impl Transport for StubTransport {
    type Error = MockTransportError;

    fn error_message(cause: &Self::Error) -> String {
        cause.to_string()
    }

    fn is_transient(cause: &Self::Error) -> bool {
        matches!(
            cause,
            MockTransportError::ConnectionDropped | MockTransportError::ServerStatus { .. }
        )
    }

    fn error_kind(cause: &Self::Error) -> TransportErrorKind {
        match cause {
            MockTransportError::ConnectionDropped => TransportErrorKind::Network,
            MockTransportError::ServerStatus { .. } => TransportErrorKind::ServerError,
            MockTransportError::Json(_) | MockTransportError::Permanent(_) => {
                TransportErrorKind::Permanent
            }
        }
    }

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let calls = self.calls.clone();
        let resolved = self.resolve(method, &body);
        async move {
            let (index, action) = resolved?;
            execute_action(calls, index, action).await
        }
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        let calls = self.calls.clone();
        let resolved = self.resolve_multipart(method, &form);
        Some(async move {
            let (index, action) = resolved?;
            execute_action(calls, index, action).await
        })
    }
}

// ---------------------------------------------------------------------------
// Stateful in-memory Telegram Bot API simulator
// ---------------------------------------------------------------------------

/// Snapshot of a message stored inside [`StatefulTelegram`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    /// Canonical chat identifier (`"123"` or `"@channel"`).
    pub chat_key: String,
    /// Telegram `message_id`.
    pub message_id: i64,
    /// Stored plain text, if any.
    pub text: Option<String>,
    /// Stored caption, if any.
    pub caption: Option<String>,
    /// Stored `entities` JSON array, if any.
    pub entities: Option<Value>,
    /// Stored `reply_markup` JSON object, if any.
    pub reply_markup: Option<Value>,
    /// Whether this message has been deleted via `deleteMessage` / `deleteMessages`.
    pub deleted: bool,
}

#[derive(Default, Debug)]
struct TelegramWorld {
    messages: HashMap<(String, i64), StoredMessage>,
    inline_messages: HashMap<String, StoredMessage>,
    drafts: HashMap<(i64, Option<i64>, i64), Value>,
    answered_callbacks: HashSet<String>,
    commands: Vec<Value>,
    bot_name: Option<String>,
    bot_description: Option<String>,
}

/// Inspectable handle to the in-memory Telegram world modeled by [`stateful_telegram`].
///
/// Tracks sent/edited/deleted messages, inline messages, active drafts, bot commands,
/// and answered callback queries, returning realistic Telegram errors such as
/// `"Bad Request: message to edit not found"` and `"Bad Request: message is not modified"`.
#[derive(Clone, Default, Debug)]
pub struct StatefulTelegram {
    world: Arc<Mutex<TelegramWorld>>,
}

impl StatefulTelegram {
    /// Fetch a stored message by numeric `chat_id` and `message_id`.
    #[must_use]
    pub fn message(&self, chat_id: i64, message_id: i64) -> Option<StoredMessage> {
        self.world
            .lock()
            .expect("stateful telegram poisoned")
            .messages
            .get(&(chat_id.to_string(), message_id))
            .cloned()
    }

    /// Return all non-deleted messages currently present in `chat_id`, ordered by `message_id`.
    #[must_use]
    pub fn live_messages(&self, chat_id: i64) -> Vec<StoredMessage> {
        let key = chat_id.to_string();
        let mut msgs: Vec<StoredMessage> = self
            .world
            .lock()
            .expect("stateful telegram poisoned")
            .messages
            .values()
            .filter(|m| m.chat_key == key && !m.deleted)
            .cloned()
            .collect();
        msgs.sort_by_key(|m| m.message_id);
        msgs
    }

    /// Returns `true` if `callback_query_id` has already been answered.
    #[must_use]
    pub fn is_callback_answered(&self, callback_query_id: &str) -> bool {
        self.world
            .lock()
            .expect("stateful telegram poisoned")
            .answered_callbacks
            .contains(callback_query_id)
    }

    /// Inspect the latest recorded draft payload for `(chat_id, message_thread_id, draft_id)`.
    #[must_use]
    pub fn draft(
        &self,
        chat_id: i64,
        message_thread_id: Option<i64>,
        draft_id: i64,
    ) -> Option<Value> {
        self.world
            .lock()
            .expect("stateful telegram poisoned")
            .drafts
            .get(&(chat_id, message_thread_id, draft_id))
            .cloned()
    }

    /// Return the currently registered `setMyCommands` menu items.
    #[must_use]
    pub fn commands(&self) -> Vec<Value> {
        self.world
            .lock()
            .expect("stateful telegram poisoned")
            .commands
            .clone()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "single method dispatch table for stateful Bot API simulation"
    )]
    fn handle_call(&self, call: &Call, id_index: usize) -> Value {
        let next_id = i64::try_from(id_index).unwrap_or(0).saturating_add(1);
        let mut world = self.world.lock().expect("stateful telegram poisoned");
        match call.method {
            "sendMessage" | "sendPhoto" | "sendVideo" | "sendAnimation" | "sendDocument"
            | "sendAudio" | "sendVoice" | "sendDice" | "sendPoll" | "sendSticker"
            | "sendLocation" | "sendVenue" | "sendContact" | "sendGame" | "sendInvoice"
            | "sendPaidMedia" | "sendRichMessage" | "sendWidget" | "sendSharedWidget"
            | "forwardMessage" => {
                let response = mock_send_message_response(&call.body, next_id);
                if response["ok"] == true {
                    let chat_key = chat_key_from_body(&call.body);
                    let stored = StoredMessage {
                        chat_key: chat_key.clone(),
                        message_id: next_id,
                        text: call
                            .body
                            .get("text")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        caption: call
                            .body
                            .get("caption")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        entities: call.body.get("entities").cloned(),
                        reply_markup: opt_inline_markup(&call.body),
                        deleted: false,
                    };
                    world.messages.insert((chat_key, next_id), stored);
                }
                response
            }
            "sendMediaGroup" => {
                let response = interactive_response(call, id_index);
                if response["ok"] == true {
                    let chat_key = chat_key_from_body(&call.body);
                    if let Some(items) = response["result"].as_array() {
                        for item in items {
                            if let Some(mid) = item.get("message_id").and_then(Value::as_i64) {
                                world.messages.insert(
                                    (chat_key.clone(), mid),
                                    StoredMessage {
                                        chat_key: chat_key.clone(),
                                        message_id: mid,
                                        text: None,
                                        caption: None,
                                        entities: None,
                                        reply_markup: None,
                                        deleted: false,
                                    },
                                );
                            }
                        }
                    }
                }
                response
            }
            "editMessageText" => edit_stored_text(&mut world, &call.body),
            "editMessageCaption" => edit_stored_caption(&mut world, &call.body),
            "editMessageReplyMarkup" => edit_stored_markup(&mut world, &call.body),
            "deleteMessage" => {
                if let Err(err) = chat_from_body(&call.body) {
                    return err;
                }
                let chat_key = chat_key_from_body(&call.body);
                let Some(mid) = call.body.get("message_id").and_then(Value::as_i64) else {
                    return error_response(400, "Bad Request: message_id is empty");
                };
                let Some(msg) = world.messages.get_mut(&(chat_key, mid)) else {
                    return error_response(400, "Bad Request: message to delete not found");
                };
                if msg.deleted {
                    return error_response(400, "Bad Request: message to delete not found");
                }
                msg.deleted = true;
                bool_response()
            }
            "deleteMessages" => {
                if let Err(err) = chat_from_body(&call.body) {
                    return err;
                }
                let chat_key = chat_key_from_body(&call.body);
                if let Some(ids) = call.body.get("message_ids").and_then(Value::as_array) {
                    for id in ids.iter().filter_map(Value::as_i64) {
                        if let Some(msg) = world.messages.get_mut(&(chat_key.clone(), id)) {
                            msg.deleted = true;
                        }
                    }
                }
                bool_response()
            }
            "answerCallbackQuery" => {
                let Some(id) = call.body.get("callback_query_id").and_then(Value::as_str) else {
                    return error_response(400, "Bad Request: callback_query_id is empty");
                };
                if !world.answered_callbacks.insert(id.to_owned()) {
                    return error_response(
                        400,
                        "Bad Request: query is too old and response timeout expired or query ID is invalid",
                    );
                }
                bool_response()
            }
            "sendMessageDraft" | "sendRichMessageDraft" => {
                let Some(chat_id) = call.body.get("chat_id").and_then(Value::as_i64) else {
                    return error_response(400, "Bad Request: chat_id is empty");
                };
                let draft_id = call
                    .body
                    .get("draft_id")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if draft_id == 0 {
                    return error_response(400, "Bad Request: draft_id must be non-zero");
                }
                let thread_id = call.body.get("message_thread_id").and_then(Value::as_i64);
                world
                    .drafts
                    .insert((chat_id, thread_id, draft_id), call.body.clone());
                bool_response()
            }
            "setMyCommands" => {
                world.commands = call
                    .body
                    .get("commands")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                bool_response()
            }
            "deleteMyCommands" => {
                world.commands.clear();
                bool_response()
            }
            "getMyCommands" => ok_response(Value::Array(world.commands.clone())),
            "setMyName" => {
                world.bot_name = call
                    .body
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                bool_response()
            }
            "setMyDescription" => {
                world.bot_description = call
                    .body
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                bool_response()
            }
            _ => interactive_response(call, id_index),
        }
    }
}

fn chat_key_from_body(body: &Value) -> String {
    match body.get("chat_id") {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => String::from("1"),
    }
}

fn opt_inline_markup(body: &Value) -> Option<Value> {
    body.get("reply_markup")
        .filter(|m| m.get("inline_keyboard").is_some())
        .cloned()
}

fn edit_stored_text(world: &mut TelegramWorld, body: &Value) -> Value {
    let new_text = body.get("text").and_then(Value::as_str).map(str::to_owned);
    let new_entities = body.get("entities").cloned();
    let new_markup = opt_inline_markup(body);

    if let Some(inline_id) = body.get("inline_message_id").and_then(Value::as_str) {
        let entry = world
            .inline_messages
            .entry(inline_id.to_owned())
            .or_insert_with(|| StoredMessage {
                chat_key: String::new(),
                message_id: 0,
                text: None,
                caption: None,
                entities: None,
                reply_markup: None,
                deleted: false,
            });
        if entry.text == new_text
            && entry.entities == new_entities
            && entry.reply_markup == new_markup
        {
            return error_response(
                400,
                "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
            );
        }
        entry.text = new_text;
        entry.entities = new_entities;
        entry.reply_markup = new_markup;
        return bool_response();
    }

    let chat = match chat_from_body(body) {
        Ok(chat) => chat,
        Err(err) => return err,
    };
    let chat_key = chat_key_from_body(body);
    let Some(mid) = body.get("message_id").and_then(Value::as_i64) else {
        return error_response(400, "Bad Request: message to edit not found");
    };
    let Some(msg) = world.messages.get_mut(&(chat_key, mid)) else {
        return error_response(400, "Bad Request: message to edit not found");
    };
    if msg.deleted {
        return error_response(400, "Bad Request: message to edit not found");
    }
    if msg.text == new_text && msg.entities == new_entities && msg.reply_markup == new_markup {
        return error_response(
            400,
            "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
        );
    }
    msg.text = new_text;
    msg.entities = new_entities;
    msg.reply_markup = new_markup;
    ok_response(json!({
        "message_id": mid,
        "date": 1,
        "chat": chat,
        "text": msg.text,
        "reply_markup": msg.reply_markup.clone().unwrap_or(Value::Null),
    }))
}

fn edit_stored_caption(world: &mut TelegramWorld, body: &Value) -> Value {
    let new_caption = body
        .get("caption")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let new_markup = opt_inline_markup(body);
    if body.get("inline_message_id").is_some() {
        return bool_response();
    }
    let chat = match chat_from_body(body) {
        Ok(chat) => chat,
        Err(err) => return err,
    };
    let chat_key = chat_key_from_body(body);
    let Some(mid) = body.get("message_id").and_then(Value::as_i64) else {
        return error_response(400, "Bad Request: message to edit not found");
    };
    let Some(msg) = world.messages.get_mut(&(chat_key, mid)) else {
        return error_response(400, "Bad Request: message to edit not found");
    };
    if msg.deleted {
        return error_response(400, "Bad Request: message to edit not found");
    }
    if msg.caption == new_caption && msg.reply_markup == new_markup {
        return error_response(
            400,
            "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
        );
    }
    msg.caption = new_caption;
    msg.reply_markup = new_markup;
    ok_response(json!({
        "message_id": mid,
        "date": 1,
        "chat": chat,
        "caption": msg.caption,
        "reply_markup": msg.reply_markup.clone().unwrap_or(Value::Null),
    }))
}

fn edit_stored_markup(world: &mut TelegramWorld, body: &Value) -> Value {
    let new_markup = opt_inline_markup(body);
    if body.get("inline_message_id").is_some() {
        return bool_response();
    }
    let chat = match chat_from_body(body) {
        Ok(chat) => chat,
        Err(err) => return err,
    };
    let chat_key = chat_key_from_body(body);
    let Some(mid) = body.get("message_id").and_then(Value::as_i64) else {
        return error_response(400, "Bad Request: message to edit not found");
    };
    let Some(msg) = world.messages.get_mut(&(chat_key, mid)) else {
        return error_response(400, "Bad Request: message to edit not found");
    };
    if msg.deleted {
        return error_response(400, "Bad Request: message to edit not found");
    }
    if msg.reply_markup == new_markup {
        return error_response(
            400,
            "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
        );
    }
    msg.reply_markup = new_markup;
    ok_response(json!({
        "message_id": mid,
        "date": 1,
        "chat": chat,
        "text": msg.text,
        "reply_markup": msg.reply_markup.clone().unwrap_or(Value::Null),
    }))
}

/// Transport backed by [`StatefulTelegram`].
#[derive(Clone)]
pub struct StatefulMock {
    calls: Calls,
    telegram: StatefulTelegram,
}

impl StatefulMock {
    fn dispatch(
        &self,
        method: &'static str,
        body: Value,
        multipart_bytes: Option<Vec<(String, Vec<u8>)>>,
    ) -> Result<Vec<u8>, Error> {
        let call = Call { method, body };
        let (index, id_index) = self
            .calls
            .push_with_id_slot(call.clone(), multipart_bytes, true);
        let response = self.telegram.handle_call(&call, id_index);
        self.calls.record_response_json(index, &response);
        serde_json::to_vec(&response)
    }
}

impl Transport for StatefulMock {
    type Error = Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Error>> + Send {
        ready(serde_json::from_slice(&body).and_then(|body| self.dispatch(method, body, None)))
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Error>> + Send> {
        Some(ready(multipart_body_and_bytes(&form).and_then(
            |(body, bytes)| self.dispatch(method, body, Some(bytes)),
        )))
    }
}

/// Client backed by [`StatefulMock`].
pub type StatefulClient = Client<StatefulMock>;

/// Create a stateful offline Telegram client together with its [`Calls`] log and
/// inspectable [`StatefulTelegram`] world handle.
#[must_use]
pub fn stateful_telegram() -> (StatefulClient, Calls, StatefulTelegram) {
    let calls = Calls::default();
    let telegram = StatefulTelegram::default();
    let transport = StatefulMock {
        calls: calls.clone(),
        telegram: telegram.clone(),
    };
    (
        Client::new(transport).with_callback_answer_tracking(),
        calls,
        telegram,
    )
}

/// Shorthand for [`stateful_telegram`] returning only `(client, calls)`.
#[must_use]
pub fn interactive_stateful_client() -> (StatefulClient, Calls) {
    let (client, calls, _) = stateful_telegram();
    (client, calls)
}

#[cfg(test)]
mod tests {
    use crate::complete;

    use relega_telegram_client::{
        ClientError, Execute,
        requests::{CopyMessage, SendMessage},
    };

    use super::*;

    #[test]
    fn client_clones_share_ordered_non_consuming_calls() {
        let (client, calls) = message_client();
        assert!(calls.is_empty());
        let reply = complete(client.execute(SendMessage::new(7, "Hello"))).expect("message");
        assert_eq!((reply.chat.id, reply.message_id), (7, 1));
        assert_eq!(reply.text.as_deref(), Some("Hello"));
        let cursor = calls.len();
        let copy =
            complete(client.clone().execute(CopyMessage::new("@channel", 7, 1))).expect("copy");
        assert_eq!(copy.message_id, 2);
        assert_eq!(calls.since(cursor), calls.snapshot()[1..]);
        assert_eq!(calls.since(cursor)[0].method, "copyMessage");
        assert_eq!(calls.len(), 2);
    }

    #[test]
    fn first_matching_route_wins_and_unmatched_messages_use_defaults() {
        let (client, calls) = routed_client([
            ("send", error_response(400, "partial name")),
            ("sendMessage", error_response(403, "denied")),
            ("sendMessage", error_response(500, "later")),
        ]);
        assert!(matches!(
            complete(client.execute(SendMessage::new(7, "test"))),
            Err(ClientError::Telegram { code: 403, .. })
        ));
        let copy = complete(client.execute(CopyMessage::new(7, 42, 1))).expect("copy");
        assert_eq!(copy.message_id, 2);
        assert_eq!(calls.len(), 2);
    }

    #[test]
    fn stateful_client_counts_errors_and_uses_real_message_decoding() {
        let (client, calls) = stateful_client(|call, n| match n {
            0 => error_response(429, "busy"),
            _ => message_response(call, n),
        });
        let send = || complete(client.execute(SendMessage::new("@news", "again")));
        assert!(matches!(
            send(),
            Err(ClientError::Telegram { code: 429, .. })
        ));
        let reply = send().expect("second request");
        assert_eq!(reply.chat.username.as_deref(), Some("news"));
        assert_eq!(reply.message_id, 2);
        assert_eq!(calls.len(), 2);
    }

    #[test]
    fn deterministic_transcripts_and_unscripted_methods() {
        let calls = Calls::default();
        calls.record("sendMessage", json!({"text":"Hi","chat_id":7}));
        calls.record("getMe", json!({}));
        assert_eq!(
            calls.transcript(),
            "1. sendMessage\n{\n  \"chat_id\": 7,\n  \"text\": \"Hi\"\n}\n\n2. getMe\n{}"
        );
        assert_eq!(message_response(&calls.snapshot()[1], 1)["error_code"], 404);
    }

    #[test]
    fn stub_records_response_ids_and_interactive_supports_multipart_and_albums() {
        use relega_telegram_client::{
            Album, InputFile,
            requests::{SendMediaGroup, SendPhoto},
        };

        let (stub_client, stub_calls) = stub()
            .on_method(
                "sendMessage",
                StubAction::respond(error_response(400, "bad")),
            )
            .fallback(|call, idx| StubAction::Respond(interactive_response(call, idx)))
            .build();
        assert!(complete(stub_client.execute(SendMessage::new(7, "fail"))).is_err());
        assert_eq!(stub_calls.response_ok(0), Some(false));
        assert_eq!(stub_calls.response_message_id(0), None);

        let copied = complete(stub_client.execute(CopyMessage::new(7, 7, 1))).expect("copy");
        assert_eq!(copied.message_id, 2);
        assert_eq!(stub_calls.response_ok(1), Some(true));
        assert_eq!(stub_calls.response_message_id(1), Some(2));

        let (client, calls) = interactive_client();
        let album = Album::new()
            .photo("https://example.com/a.jpg")
            .photo("https://example.com/b.jpg")
            .build()
            .expect("album");
        let sent_album = complete(client.execute(SendMediaGroup::new(7, album))).expect("album");
        assert_eq!(sent_album.len(), 2);
        assert_eq!((sent_album[0].message_id, sent_album[1].message_id), (1, 2));

        let after_album = complete(client.execute(SendMessage::new(7, "next"))).expect("next");
        assert_eq!(after_album.message_id, 3);
        assert_eq!(calls.response_message_id(1), Some(3));

        let uploaded =
            complete(client.execute(
                SendPhoto::new(7, InputFile::bytes("pic.png", vec![1, 2, 3])).caption("Raw"),
            ))
            .expect("multipart upload");
        assert_eq!(uploaded.message_id, 4);
        assert_eq!(calls.response_message_id(2), Some(4));
        assert_eq!(calls.snapshot()[2].body["photo"]["filename"], "pic.png");
        assert_eq!(calls.snapshot()[2].body["photo"]["bytes_len"], 3);

        let missing_chat = interactive_response(
            &Call {
                method: "sendMessage",
                body: json!({"text": "orphan"}),
            },
            0,
        );
        assert_eq!(missing_chat["ok"], false);
        assert_eq!(missing_chat["error_code"], 400);
    }
}
