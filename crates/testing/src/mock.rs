//! Deterministic JSON transports for the real Telegram client, with a shared call log.

use std::error::Error as StdError;
use std::fmt;
use std::future::ready;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use relega_client::{Client, Multipart, Request, Transport, TransportErrorKind};
use serde_json::{Error, Value, json};

use crate::Gate;

/// One outbound Bot API request. No endpoint or credentials are recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// Case-sensitive Bot API method.
    pub method: &'static str,
    /// Decoded request parameters.
    pub body: Value,
}

/// Clones share a single ordered log. Reading calls never consumes them.
#[derive(Clone, Default, Debug)]
pub struct Calls(Arc<Mutex<Vec<Call>>>);

impl Calls {
    /// Record a call from a custom test double.
    pub fn record(&self, method: &'static str, body: Value) {
        self.push(Call { method, body });
    }

    fn push(&self, call: Call) -> usize {
        let mut calls = self.0.lock().expect("call log poisoned");
        let index = calls.len();
        calls.push(call);
        index
    }

    /// The current cursor for [`Self::since`].
    pub fn len(&self) -> usize {
        self.0.lock().expect("call log poisoned").len()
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
        self.0.lock().expect("call log poisoned")[offset..].to_vec()
    }

    /// Render this log in Telega's snapshot format.
    pub fn transcript(&self) -> String {
        transcript(&self.snapshot())
    }
}

/// Number the requests and pretty-print their JSON with recursively sorted keys.
pub fn transcript(calls: &[Call]) -> String {
    calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            let mut body = call.body.clone();
            body.sort_all_objects();
            format!("{}. {}\n{body:#}", index + 1, call.method)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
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
                "reply_markup": call.body["reply_markup"],
                "message_thread_id": call.body["message_thread_id"],
                "business_connection_id": call.body["business_connection_id"]
            }))
        }
        "copyMessage" => ok_response(json!({"message_id": index + 1})),
        _ => error_response(404, &format!("unscripted method {}", call.method)),
    }
}

/// A recording transport that holds one concrete responder shared by client clones.
pub struct Mock<F = fn(&Call, usize) -> Value> {
    calls: Calls,
    respond: Arc<F>,
}

impl<F> Clone for Mock<F> {
    fn clone(&self) -> Self {
        Self {
            calls: self.calls.clone(),
            respond: self.respond.clone(),
        }
    }
}

impl<F: Fn(&Call, usize) -> Value + Send + Sync> Transport for Mock<F> {
    type Error = Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Error>> + Send {
        ready(serde_json::from_slice(&body).and_then(|body| {
            let call = Call { method, body };
            // Release the lock before running user code, which may inspect this log.
            let index = self.calls.push(call.clone());
            serde_json::to_vec(&(self.respond)(&call, index))
        }))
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
    #[expect(
        clippy::needless_pass_by_value,
        reason = "ergonomic builder call site: on_request(SendMessage::new(...), action)"
    )]
    pub fn on_request<R: Request>(self, request: R, action: StubAction) -> Self {
        let body = serde_json::to_value(&request).expect("valid stub request");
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
                    return serde_json::to_vec(&value).map_err(MockTransportError::Json);
                }
                StubAction::DropConnection => {
                    return Err(MockTransportError::ConnectionDropped);
                }
                StubAction::ServerError { status, body } => {
                    return Err(MockTransportError::ServerStatus { status, body });
                }
                StubAction::PermanentError(message) => {
                    return Err(MockTransportError::Permanent(message));
                }
            }
        }
    })
}

impl StubTransport {
    fn resolve(
        &self,
        method: &'static str,
        bytes: &[u8],
    ) -> Result<StubAction, MockTransportError> {
        let body: Value = serde_json::from_slice(bytes).map_err(MockTransportError::Json)?;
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
        Ok(action)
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
        let resolved = self.resolve(method, &body);
        async move { execute_action(resolved?).await }
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        let resolved = self.resolve(method, &form.parameters);
        Some(async move { execute_action(resolved?).await })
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
}
