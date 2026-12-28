//! Deterministic JSON transports for the real Telegram client, with a shared call log.

use std::error::Error as StdError;
use std::fmt;
use std::future::ready;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use relega_client::{Client, Multipart, Request, Transport, TransportErrorKind};
use serde_json::{Error, Value, json};

use crate::Gate;
use crate::render::format_calls_transcript;

/// One outbound Bot API request. No endpoint or credentials are recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// Case-sensitive Bot API method.
    pub method: &'static str,
    /// Decoded request parameters.
    pub body: Value,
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

#[derive(Default, Debug)]
struct CallsInner {
    calls: Vec<Call>,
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
        self.push_with_id_slot(call, false).0
    }

    fn push_with_id_slot(&self, call: Call, reserve_media_group: bool) -> (usize, usize) {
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
        inner.response_message_ids.push(None);
        inner.response_ok.push(None);
        (index, id_index)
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

fn multipart_body(form: &Multipart) -> Result<Value, Error> {
    let mut body: Value = serde_json::from_slice(&form.parameters)?;
    if let Value::Object(map) = &mut body {
        for (field, file) in &form.files {
            let mut meta = json!({ "filename": file.filename });
            if let Some(mime) = &file.mime_type {
                meta["mime_type"] = Value::String(mime.clone());
            }
            if let Some(bytes) = file.as_bytes() {
                meta["bytes_len"] = Value::from(bytes.len());
            }
            map.insert(field.clone(), meta);
        }
    }
    Ok(body)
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
pub fn interactive_response(call: &Call, index: usize) -> Value {
    let next_id = i64::try_from(index).unwrap_or(0).saturating_add(1);
    match call.method {
        "sendMessage" | "sendPhoto" | "sendVideo" | "sendAnimation" | "sendDocument"
        | "sendAudio" | "sendVoice" | "sendDice" | "sendPoll" | "sendSticker" | "sendLocation"
        | "sendVenue" | "sendContact" | "sendGame" | "sendInvoice" | "sendPaidMedia"
        | "sendWidget" | "sendSharedWidget" | "forwardMessage" => {
            mock_send_message_response(&call.body, next_id)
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
        "answerCallbackQuery"
        | "setMyCommands"
        | "deleteMyCommands"
        | "setWebhook"
        | "deleteWebhook"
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
    (Client::new(transport), calls)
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
    fn dispatch_body(&self, method: &'static str, body: Value) -> Result<Vec<u8>, Error> {
        let call = Call { method, body };
        // Release the lock before running user code, which may inspect this log.
        let (index, id_index) = self
            .calls
            .push_with_id_slot(call.clone(), self.reserve_media_group);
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
        ready(serde_json::from_slice(&body).and_then(|body| self.dispatch_body(method, body)))
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Error>> + Send> {
        Some(ready(
            multipart_body(&form).and_then(|body| self.dispatch_body(method, body)),
        ))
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
    (Client::new(transport), calls)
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
        (Client::new(transport), calls)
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
    fn resolve_body(&self, method: &'static str, body: Value) -> (usize, StubAction) {
        let call = Call { method, body };
        let index = self.calls.push(call.clone());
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
        Ok(self.resolve_body(method, body))
    }

    fn resolve_multipart(
        &self,
        method: &'static str,
        form: &Multipart,
    ) -> Result<(usize, StubAction), MockTransportError> {
        let body = multipart_body(form).map_err(MockTransportError::Json)?;
        Ok(self.resolve_body(method, body))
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

#[cfg(test)]
mod tests {
    use crate::complete;

    use relega_client::{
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
        use relega_client::{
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
