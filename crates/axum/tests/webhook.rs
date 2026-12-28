//! End-to-end HTTP, update normalization, webhook-reply race, cancellation,
//! and runtime telemetry verification for the Axum webhook adapter.

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, pending, ready};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::routing::get;
use bytes::Bytes;
use http::{Request, StatusCode};
use http_body::{Body as HttpBody, Frame};
use http_body_util::BodyExt as _;
use pretty_assertions::assert_eq;
use relega_axum::{handle_webhook_request, webhook_router};
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_core::update::{MessageBinding, ReplyTarget, UpdateView};
use relega_storage::{AdmitOutcome, AdmitRequest, DurableError, ManualClock, MemoryDurableHost};
use relega_telegram_client::model::Update;
use relega_telegram_client::requests::{
    AnswerCallbackQuery, DeleteMessage, SendChatAction, SendDocument, SendMessage,
    SetMessageReaction,
};
use relega_telegram_client::update_info::{
    UPDATE_FIELDS, UPDATE_KIND_COUNT, UpdateEvent, UpdateKind,
};
use relega_telegram_client::{Client, InputFile, Multipart, Transport};
use relega_testing::mock::{Call, bool_response, message_response, ok_response};
use relega_tokio::{
    AckBoundary, ConfigError, IngressAdmission, IngressFuture, Polling, Registry, RuntimeEvent,
    SecretToken, WEBHOOK_SECRET_HEADER, WebhookConfig, WebhookHandle, WebhookIngress,
    WebhookReplyHub, WebhookResponder, WebhookSendOutcome, by_chat_and_sender,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Barrier;
use tokio::time::{sleep, timeout};
use tower::ServiceExt as _;

#[derive(Clone, Debug)]
struct RecordedCall {
    method: &'static str,
    body: Value,
    file_fields: Vec<String>,
}

#[derive(Clone, Default)]
struct RecordingTransport {
    calls: Arc<Mutex<Vec<RecordedCall>>>,
}

impl RecordingTransport {
    fn client() -> (Client<Self>, Arc<Mutex<Vec<RecordedCall>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let transport = Self {
            calls: Arc::clone(&calls),
        };
        (Client::new(transport), calls)
    }

    fn respond(method: &'static str, body: &Value, index: usize) -> Vec<u8> {
        let val = match method {
            "getMe" => ok_response(json!({
                "id": 777,
                "is_bot": true,
                "first_name": "RelegaWebhookBot",
                "username": "relega_wh_bot",
                "can_join_groups": true,
                "can_read_all_group_messages": false,
                "supports_guest_queries": false,
                "supports_inline_queries": false,
                "needs_inline_query_location": false,
                "can_connect_to_business": false,
                "has_main_web_app": false,
                "has_topics_enabled": true,
                "allows_users_to_create_topics": false,
                "has_topic_sidebar": true,
                "can_manage_bots": false,
                "supports_join_request_queries": false
            })),
            "setWebhook"
            | "deleteWebhook"
            | "answerCallbackQuery"
            | "deleteMessage"
            | "setMessageReaction"
            | "sendChatAction" => bool_response(),
            "sendDocument" => ok_response(json!({
                "message_id": index + 1,
                "date": 1_700_000_000,
                "chat": { "id": 7, "type": "private" }
            })),
            _ => message_response(
                &Call {
                    method,
                    body: body.clone(),
                },
                index,
            ),
        };
        serde_json::to_vec(&val).expect("serialize mock response")
    }
}

impl Transport for RecordingTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let idx = {
            let mut log = self.calls.lock().expect("calls");
            let idx = log.len();
            log.push(RecordedCall {
                method,
                body: parsed.clone(),
                file_fields: Vec::new(),
            });
            idx
        };
        ready(Ok(Self::respond(method, &parsed, idx)))
    }

    fn post_multipart(
        &self,
        method: &'static str,
        form: Multipart,
    ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
        let calls = Arc::clone(&self.calls);
        Some(async move {
            let parsed: Value = serde_json::from_slice(&form.parameters).unwrap_or(Value::Null);
            let file_fields = form.files.into_iter().map(|(field, _)| field).collect();
            let idx = {
                let mut log = calls.lock().expect("calls");
                let idx = log.len();
                log.push(RecordedCall {
                    method,
                    body: parsed.clone(),
                    file_fields,
                });
                idx
            };
            Ok(Self::respond(method, &parsed, idx))
        })
    }
}

#[derive(Clone, Default)]
struct HangingTransport;

impl Transport for HangingTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        _method: &'static str,
        _body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        pending()
    }
}

fn user_json(id: i64) -> Value {
    json!({"id": id, "first_name": "Ada", "is_bot": false})
}

fn update_fixture(name: &str) -> Value {
    let from = user_json(7);
    let chat = json!({"id": 42, "type": "private"});
    let msg = json!({"message_id": 10, "date": 100, "chat": chat, "from": from});
    let source = json!({"source": "premium", "user": from});
    match name {
        "message" | "edited_message" | "guest_message" => msg,
        "channel_post" | "edited_channel_post" => {
            json!({"message_id": 10, "date": 100, "chat": chat})
        }
        "business_connection" => {
            json!({"id": "shop", "user": from, "user_chat_id": 42, "date": 100, "is_enabled": true})
        }
        "business_message" | "edited_business_message" => {
            let mut msg = msg;
            msg["business_connection_id"] = json!("shop");
            msg
        }
        "deleted_business_messages" => {
            json!({"business_connection_id": "shop", "chat": chat, "message_ids": [1, 2]})
        }
        "message_reaction" => json!({
            "chat": chat, "user": from, "message_id": 10, "date": 100,
            "old_reaction": [], "new_reaction": []
        }),
        "message_reaction_count" => {
            json!({"chat": chat, "message_id": 10, "date": 100, "reactions": []})
        }
        "inline_query" => json!({"id": "iq1", "from": from, "query": "rust", "offset": ""}),
        "chosen_inline_result" => {
            json!({"result_id": "r1", "from": from, "query": "rust", "inline_message_id": "im1"})
        }
        "callback_query" => {
            json!({"id": "cb1", "from": user_json(9), "chat_instance": "c", "message": msg})
        }
        "widget_query" => json!({
            "id": "wq1", "from": from, "chat": chat, "message_id": 10,
            "chat_instance": "c", "data": "x", "type": {"type": "data"}
        }),
        "shared_widget_query" => {
            json!({"id": "swq1", "from": from, "widget_id": "w1", "data": "x", "type": {"type": "data"}})
        }
        "shipping_query" => json!({
            "id": "sq1", "from": from, "invoice_payload": "a",
            "shipping_address": {
                "country_code": "BE", "state": "", "city": "Brussels",
                "street_line1": "A", "street_line2": "", "post_code": "1000"
            }
        }),
        "pre_checkout_query" => {
            json!({"id": "pcq1", "from": from, "currency": "EUR", "total_amount": 1, "invoice_payload": "a"})
        }
        "purchased_paid_media" => json!({"from": from, "paid_media_payload": "p"}),
        "poll" => json!({
            "id": "p1", "question": "?", "options": [], "total_voter_count": 0,
            "is_closed": false, "is_anonymous": true, "type": "regular",
            "allows_multiple_answers": false, "allows_revoting": false, "members_only": false
        }),
        "poll_answer" => {
            json!({"poll_id": "p1", "user": from, "option_ids": [], "option_persistent_ids": []})
        }
        "my_chat_member" | "chat_member" => json!({
            "chat": chat, "from": from, "date": 100,
            "old_chat_member": {"status": "left", "user": user_json(9)},
            "new_chat_member": {"status": "member", "user": user_json(9)}
        }),
        "chat_join_request" => {
            json!({"chat": chat, "from": from, "user_chat_id": 999, "date": 100})
        }
        "chat_boost" => json!({
            "chat": chat, "boost": {
                "boost_id": "a", "source": source, "add_date": 100, "expiration_date": 101
            }
        }),
        "removed_chat_boost" => {
            json!({"chat": chat, "boost_id": "a", "remove_date": 101, "source": source})
        }
        "managed_bot" => json!({"user": from, "bot": user_json(9)}),
        "subscription" => json!({"user": from, "state": "active", "invoice_payload": "a"}),
        "stopped_message_generation" => json!({"chat": chat, "draft_id": 7}),
        other => panic!("unhandled update kind {other}; update webhook coverage explicitly"),
    }
}

fn text_update_json(update_id: i64, chat_id: i64, text: &str) -> String {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "private" },
            "from": { "id": chat_id, "is_bot": false, "first_name": "Anya" },
            "text": text
        }
    })
    .to_string()
}

struct CountingBody {
    chunks: Vec<Bytes>,
    read_bytes: Arc<AtomicUsize>,
}

impl HttpBody for CountingBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.chunks.is_empty() {
            return Poll::Ready(None);
        }
        let next = self.chunks.remove(0);
        self.read_bytes.fetch_add(next.len(), Ordering::SeqCst);
        Poll::Ready(Some(Ok(Frame::data(next))))
    }
}

struct UpdateNormalizePlugin {
    seen_kinds: Arc<Mutex<BTreeSet<String>>>,
    seen_unknown_x: Arc<Mutex<Vec<i64>>>,
    reply_checks: Arc<AtomicUsize>,
}

impl Plugin<(), (), (), Update> for UpdateNormalizePlugin {
    fn handle(
        &self,
        ctx: Context<'_, (), (), Update>,
    ) -> impl Future<Output = Result<Change<()>, ()>> {
        let view = UpdateView::parse(ctx.update).expect("webhook only admits valid updates");
        assert_eq!(Some(view.session_key()), by_chat_and_sender(ctx.update));
        if let Some(kind) = view.kind() {
            self.seen_kinds
                .lock()
                .expect("kinds")
                .insert(String::from(kind.as_str()));
            let reply_target = view.reply_target();
            if kind == UpdateKind::BusinessMessage {
                let chat = reply_target.chat().expect("business chat target");
                assert_eq!(chat.business_connection_id.as_deref(), Some("shop"));
            }
            if kind == UpdateKind::CallbackQuery {
                assert!(matches!(reply_target, ReplyTarget::Callback(_)));
            }
            self.reply_checks.fetch_add(1, Ordering::SeqCst);
        } else if let UpdateEvent::Unknown(raw) = view.event()
            && let Some(x) = raw
                .get("future_event")
                .and_then(|v| v.get("x"))
                .and_then(Value::as_i64)
        {
            self.seen_unknown_x.lock().expect("unknown").push(x);
        }
        ready(Ok(Change::Handled))
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies setup cancellation safety, setWebhook fields, secret redaction, and all 29 update kinds over Axum"
)]
#[tokio::test]
async fn set_webhook_registration_cancel_safety_secret_redaction_and_all_29_update_kinds() {
    let seen_kinds = Arc::new(Mutex::new(BTreeSet::new()));
    let seen_unknown_x = Arc::new(Mutex::new(Vec::new()));
    let reply_checks = Arc::new(AtomicUsize::new(0));
    let program = Bot::new(()).plugin(UpdateNormalizePlugin {
        seen_kinds: Arc::clone(&seen_kinds),
        seen_unknown_x: Arc::clone(&seen_unknown_x),
        reply_checks: Arc::clone(&reply_checks),
    });
    let actors = Registry::new(program, || ())
        .session_key(by_chat_and_sender)
        .start()
        .expect("start actors");

    // 0. Cancelling `WebhookHandle::setup` mid-await releases the intake claim cleanly!
    let hanging = Client::new(HangingTransport);
    let cancelled = timeout(
        Duration::from_millis(15),
        WebhookHandle::setup(
            &hanging,
            actors.clone(),
            WebhookConfig::new("https://bot.example.com", "/cancelled"),
            |_| ready(()),
        ),
    )
    .await;
    assert!(cancelled.is_err(), "setup future timed out and dropped");

    let (mock, calls_log) = RecordingTransport::client();
    let bot_seen = Arc::new(AtomicBool::new(false));
    let bot_seen_cb = Arc::clone(&bot_seen);

    // 1. Setup with auto-generated CSPRNG secret, IP, certificate, max_connections, allowed_updates,
    //    and explicit drop_pending_updates.
    let config = WebhookConfig::new("https://bot.example.com/", "/tg/hook")
        .ip_address("203.0.113.10")
        .certificate(InputFile::bytes("cert.pem", b"CERT-BYTES".to_vec()))
        .max_connections(40)
        .allowed_updates([UpdateKind::Message, UpdateKind::CallbackQuery])
        .drop_pending_updates(true);

    let handle = WebhookHandle::setup(&mock, actors.clone(), config, move |me| {
        let flag = Arc::clone(&bot_seen_cb);
        let id = me.id;
        async move {
            assert!(id > 0);
            flag.store(true, Ordering::SeqCst);
        }
    })
    .await
    .expect("setup webhook succeeds after cancelled attempt released claim");

    assert!(bot_seen.load(Ordering::SeqCst));
    assert_eq!(handle.webhook_url(), "https://bot.example.com/tg/hook");
    let raw_secret = handle.secret_token().as_str().to_owned();
    assert_eq!(raw_secret.len(), 64);

    // Secret must NEVER leak in Debug or Display!
    assert!(!format!("{:?}", handle.secret_token()).contains(&raw_secret));
    assert!(!format!("{}", handle.secret_token()).contains(&raw_secret));
    assert!(!format!("{handle:?}").contains(&raw_secret));

    let calls = calls_log.lock().expect("calls").clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].method, "getMe");
    assert_eq!(calls[1].method, "setWebhook");
    assert_eq!(calls[1].body["url"], "https://bot.example.com/tg/hook");
    assert_eq!(calls[1].body["secret_token"], raw_secret);
    assert_eq!(calls[1].body["ip_address"], "203.0.113.10");
    assert_eq!(calls[1].body["max_connections"], 40);
    assert_eq!(calls[1].body["drop_pending_updates"], true);
    assert_eq!(
        calls[1].body["allowed_updates"],
        json!(["callback_query", "message"])
    );
    assert_eq!(calls[1].file_fields, vec!["certificate"]);

    // 2. Polling and a second webhook cannot both start on the same registry.
    assert!(matches!(
        Polling::new(mock.clone(), actors.clone()).start(),
        Err(ConfigError::AlreadyWebhook)
    ));
    assert!(matches!(
        WebhookHandle::new(
            actors.clone(),
            WebhookConfig::new("https://bot.example.com", "/other")
        ),
        Err(ConfigError::AlreadyWebhook)
    ));

    // 3. Real Axum HTTP ingress normalization parity across all 29 update kinds + empty/ambiguous/unknown!
    assert_eq!(UPDATE_KIND_COUNT, 29);
    let app = webhook_router(handle);

    // Empty update -> 400.
    let resp_empty = app
        .clone()
        .oneshot(
            Request::post("/tg/hook")
                .header(WEBHOOK_SECRET_HEADER, &raw_secret)
                .body(Body::from(r#"{"update_id":1}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp_empty.status(), StatusCode::BAD_REQUEST);

    // Two-known-field ambiguity -> 400.
    let ambiguous = json!({
        "update_id": 2,
        "message": update_fixture("message"),
        "callback_query": update_fixture("callback_query"),
    });
    let resp_ambig = app
        .clone()
        .oneshot(
            Request::post("/tg/hook")
                .header(WEBHOOK_SECRET_HEADER, &raw_secret)
                .body(Body::from(ambiguous.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp_ambig.status(), StatusCode::BAD_REQUEST);

    // Unknown event preserving `future_event.x = 7` -> 200.
    let resp_unk = app
        .clone()
        .oneshot(
            Request::post("/tg/hook")
                .header(WEBHOOK_SECRET_HEADER, &raw_secret)
                .body(Body::from(r#"{"update_id":3,"future_event":{"x":7}}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp_unk.status(), StatusCode::OK);

    // All 29 update variants with an extra unknown field inside each known event object -> 200.
    for (idx, &field_name) in UPDATE_FIELDS.iter().enumerate() {
        let mut payload = update_fixture(field_name);
        payload["future_inner_field"] = json!({"nested": true});
        let update_id = i64::try_from(100 + idx).expect("uid");
        let body = json!({"update_id": update_id, (field_name): payload}).to_string();
        let resp = app
            .clone()
            .oneshot(
                Request::post("/tg/hook")
                    .header(WEBHOOK_SECRET_HEADER, &raw_secret)
                    .body(Body::from(body))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK, "variant={field_name}");
    }

    assert!(actors.shutdown(Duration::from_secs(3)).await);
    assert_eq!(*seen_unknown_x.lock().expect("unknown"), vec![7]);
    assert_eq!(seen_kinds.lock().expect("kinds").len(), 29);
    assert_eq!(reply_checks.load(Ordering::SeqCst), 29);
}

struct CountPlugin {
    handled: Arc<AtomicUsize>,
    seen_ids: Arc<Mutex<Vec<i64>>>,
    gate: Option<Arc<Barrier>>,
}

impl Plugin<(), (), (), Update> for CountPlugin {
    async fn handle(&self, ctx: Context<'_, (), (), Update>) -> Result<Change<()>, ()> {
        if let Some(gate) = &self.gate {
            let _ = gate.wait().await;
        }
        self.handled.fetch_add(1, Ordering::SeqCst);
        self.seen_ids
            .lock()
            .expect("seen_ids")
            .push(ctx.update.update_id);
        Ok(Change::Handled)
    }
}

struct MemoryWebhookIngress {
    host: MemoryDurableHost<ManualClock>,
    inbox_cap: usize,
    bot_id: i64,
    seen_payloads: Arc<Mutex<BTreeMap<i64, Vec<u8>>>>,
}

impl WebhookIngress for MemoryWebhookIngress {
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            let receipt_key = format!("tg:{}:{}", self.bot_id, update.update_id);
            let address = format!("chat:{}", update.update_id % 1000);
            let payload = serde_json::to_vec(update).map_err(|e| e.to_string())?;

            // Check confirmed duplicate + payload equality BEFORE rejecting for RAM capacity.
            if let Some(existing) = self.host.receipt(&receipt_key) {
                if let Some(prev) = self.seen_payloads.lock().expect("p").get(&update.update_id)
                    && prev != &payload
                {
                    return Err(String::from("payload conflict for duplicate update_id"));
                }
                return Ok(IngressAdmission::DuplicateSeq(existing.seq));
            }

            if !has_ram_capacity {
                return Ok(IngressAdmission::Full);
            }

            match self.host.admit(&AdmitRequest {
                address,
                receipt_key,
                codec: String::from("telegram-json"),
                payload: payload.clone(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: Some(update.update_id),
                source_stream: Some(String::from("tg:webhook")),
                inbox_capacity: self.inbox_cap,
            }) {
                Ok(AdmitOutcome::Accepted { .. }) => {
                    self.seen_payloads
                        .lock()
                        .expect("p")
                        .insert(update.update_id, payload);
                    Ok(IngressAdmission::Accepted)
                }
                Ok(AdmitOutcome::Duplicate { seq, .. }) => Ok(IngressAdmission::DuplicateSeq(seq)),
                Err(DurableError::InboxFull) => Ok(IngressAdmission::Full),
                Err(err) => Err(err.to_string()),
            }
        })
    }
}

async fn send_raw_http(addr: SocketAddr, request: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write raw http");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read response");
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .expect("valid HTTP status line");
    let body = text
        .split_once("\r\n\r\n")
        .map_or_else(String::new, |(_, b)| b.to_owned());
    (status, body)
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies every HTTP table row, missing+invalid 401, chunked 413, NoKey 200 in logged mode, dup 200 vs new 503, and telemetry"
)]
#[tokio::test]
async fn real_http_table_zero_bytes_on_401_chunked_413_and_full_queue_dup_vs_new() {
    let handled = Arc::new(AtomicUsize::new(0));
    let seen_ids = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(Barrier::new(2));
    let program = Bot::new(()).plugin(CountPlugin {
        handled: Arc::clone(&handled),
        seen_ids: Arc::clone(&seen_ids),
        gate: Some(Arc::clone(&gate)),
    });
    // Custom route returns None for update_id == 999 (to test NoKey -> 200 in logged mode!).
    let actors = Registry::new(program, || ())
        .session_key(|u: &Update| {
            if u.update_id == 999 {
                None
            } else {
                by_chat_and_sender(u)
            }
        })
        .max_in_flight(1)
        .mailbox_capacity(1)
        .start()
        .expect("start actors");

    let telemetry_events = Arc::new(Mutex::new(Vec::<RuntimeEvent>::new()));
    let telemetry_sink = Arc::clone(&telemetry_events);
    let _ = actors.add_sink(move |ev: &RuntimeEvent| {
        telemetry_sink.lock().expect("tel").push(ev.clone());
    });

    let host = MemoryDurableHost::new(ManualClock::new(100));
    let ingress = MemoryWebhookIngress {
        host,
        inbox_cap: 8,
        bot_id: 42,
        seen_payloads: Arc::new(Mutex::new(BTreeMap::new())),
    };
    let secret = SecretToken::try_new("r4-secret-token").expect("secret");
    let config = WebhookConfig::new("https://bot.example.com", "/webhook")
        .health_path("/readyz")
        .secret_token(secret)
        .max_body_bytes(256)
        .durable_ingress(ingress);
    let handle = WebhookHandle::new(actors.clone(), config).expect("webhook handle");

    // 1. Verify 0 bytes read from stream on 401 for BOTH missing header AND invalid header!
    for req_builder in [
        Request::post("/webhook"),
        Request::post("/webhook").header(WEBHOOK_SECRET_HEADER, "wrong-secret"),
    ] {
        let read_bytes = Arc::new(AtomicUsize::new(0));
        let counting_body = CountingBody {
            chunks: vec![Bytes::from(text_update_json(99, 1, "secret-check"))],
            read_bytes: Arc::clone(&read_bytes),
        };
        let req = req_builder.body(Body::new(counting_body)).expect("req");
        let resp = handle_webhook_request(handle.clone(), req).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(read_bytes.load(Ordering::SeqCst), 0);
        assert_eq!(actors.len(), 0);
    }

    // 2. Mount inside an existing Axum app over real TCP loopback (`axum::serve`).
    let app = Router::new()
        .route("/app/hello", get(|| async { "hello-from-app" }))
        .merge(webhook_router(handle.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Different endpoint passes through to app handler.
    let (st, body) = send_raw_http(
        addr,
        "GET /app/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(body, "hello-from-app");

    // Missing and invalid secret over real TCP -> 401.
    let (st_missing, _) = send_raw_http(
        addr,
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    assert_eq!(st_missing, 401);
    let (st_bad, _) = send_raw_http(
        addr,
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: nope\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    assert_eq!(st_bad, 401);

    // Health check passes (200 + JSON health payload).
    let (st, body) = send_raw_http(
        addr,
        "GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st, 200);
    let health_json: Value = serde_json::from_str(&body).expect("health json");
    assert_eq!(health_json["status"], "healthy");
    assert_eq!(health_json["limit"], 1);

    // Unroutable update (`NoKey`) in logged mode returns 200 (matching polling & in-memory, not 503!).
    let u_nokey = text_update_json(999, 5, "nokey");
    let req_nokey = format!(
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: r4-secret-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{u_nokey}",
        u_nokey.len()
    );
    let (st_nokey, _) = send_raw_http(addr, &req_nokey).await;
    assert_eq!(st_nokey, 200);

    // Malformed JSON -> 400.
    let (st, _) = send_raw_http(
        addr,
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: r4-secret-token\r\nContent-Length: 5\r\nConnection: close\r\n\r\n{bad!",
    )
    .await;
    assert_eq!(st, 400);

    // Chunked body WITHOUT Content-Length exceeding 256 bytes -> 413!
    let big_chunk = "x".repeat(300);
    let chunked_req = format!(
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: r4-secret-token\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{big_chunk}\r\n0\r\n\r\n",
        big_chunk.len()
    );
    let (st, _) = send_raw_http(addr, &chunked_req).await;
    assert_eq!(st, 413);

    // Admit valid update 101 -> blocks on barrier, saturating max_in_flight = 1!
    let u101 = text_update_json(101, 5, "first");
    let req_101 = format!(
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: r4-secret-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{u101}",
        u101.len()
    );
    let (st, _) = send_raw_http(addr, &req_101).await;
    assert_eq!(st, 200);

    // Health check now sees Overloaded (503).
    let (st, body) = send_raw_http(
        addr,
        "GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st, 503);
    let health_over: Value = serde_json::from_str(&body).expect("overloaded json");
    assert_eq!(health_over["status"], "overloaded");

    // While queue is saturated: NEW event 102 -> 503; CONFIRMED DUPLICATE 101 -> 200 without 2nd turn!
    let u102 = text_update_json(102, 6, "second");
    let req_102 = format!(
        "POST /webhook HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: r4-secret-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{u102}",
        u102.len()
    );
    let (st_new, _) = send_raw_http(addr, &req_102).await;
    assert_eq!(st_new, 503);

    let (st_dup, _) = send_raw_http(addr, &req_101).await;
    assert_eq!(st_dup, 200);

    // Release barrier so turn 101 finishes cleanly; shutdown -> subsequent requests get 503.
    let _ = gate.wait().await;
    assert!(actors.shutdown(Duration::from_secs(2)).await);
    assert_eq!(handled.load(Ordering::SeqCst), 1);

    let (st_down, _) = send_raw_http(addr, &req_102).await;
    assert_eq!(st_down, 503);
    server.abort();

    // Verify structured runtime telemetry events recorded for webhook outcomes!
    let events = telemetry_events.lock().expect("tel");
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::WebhookOutcome {
            status_code: 401,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::WebhookOutcome {
            status_code: 413,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::WebhookOutcome {
            status_code: 200,
            duplicate: true,
            ..
        }
    )));
}

struct ReplyModePlugin {
    responder: WebhookResponder<Client<RecordingTransport>>,
    outcomes: Arc<Mutex<Vec<String>>>,
}

impl Plugin<(), String, (), Update> for ReplyModePlugin {
    async fn handle(&self, ctx: Context<'_, (), (), Update>) -> Result<Change<()>, String> {
        let uid = ctx.update.update_id;
        let text = ctx
            .update
            .message
            .as_ref()
            .and_then(|m| m.text.as_deref())
            .unwrap_or("");
        let mut log = Vec::new();
        match text {
            "cb" => {
                let first = self
                    .responder
                    .answer_callback_query(uid, AnswerCallbackQuery::new("cb-42").text("ok"))
                    .await
                    .map_err(|e| e.to_string())?;
                let second = self
                    .responder
                    .delete_message(uid, DeleteMessage::new(7, 11))
                    .await
                    .map_err(|e| e.to_string())?;
                log.push(format!("first:{first:?},second:{second:?}"));
            }
            "del" => {
                let r = self
                    .responder
                    .delete_message(uid, DeleteMessage::new(7, 12))
                    .await
                    .map_err(|e| e.to_string())?;
                log.push(format!("del:{r:?}"));
            }
            "react" => {
                let r = self
                    .responder
                    .set_message_reaction(uid, SetMessageReaction::new(7, 13))
                    .await
                    .map_err(|e| e.to_string())?;
                log.push(format!("react:{r:?}"));
            }
            "action" => {
                let r = self
                    .responder
                    .send_chat_action(uid, SendChatAction::new(7, "typing"))
                    .await
                    .map_err(|e| e.to_string())?;
                log.push(format!("action:{r:?}"));
            }
            "faf" => {
                let r = self
                    .responder
                    .send_text_fire_and_forget(uid, SendMessage::new(7, "quick"))
                    .await
                    .map_err(|e| e.to_string())?;
                let is_unconfirmed = matches!(r, WebhookSendOutcome::UnconfirmedInResponse);
                log.push(format!("faf_unconfirmed:{is_unconfirmed}"));
            }
            "need_result" => {
                let msg = self
                    .responder
                    .execute(SendMessage::new(7, "confirmed-window"))
                    .await
                    .map_err(|e| e.to_string())?;
                assert!(msg.message_id > 0);
                let _binding = MessageBinding::from_message(&msg);
                log.push(format!("confirmed_id:{}", msg.message_id));
            }
            "file" => {
                let _ = self
                    .responder
                    .execute(SendDocument::new(
                        7,
                        InputFile::bytes("note.txt", b"hi".to_vec()),
                    ))
                    .await
                    .map_err(|e| e.to_string())?;
                log.push(String::from("file_via_client"));
            }
            _ => {}
        }
        self.outcomes.lock().expect("outcomes").extend(log);
        Ok(Change::Handled)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies default-off client path and explicit InMemory webhook reply for all five methods"
)]
#[tokio::test]
async fn webhook_reply_default_off_five_eligible_methods_and_fallback_rules() {
    // 1. By default (without explicit `AckBoundary::InMemory { allow_webhook_reply: true }`),
    //    outbound calls go through the regular Bot API client and HTTP 200 body stays empty!
    {
        let (mock_default, default_calls) = RecordingTransport::client();
        let hub_default = WebhookReplyHub::new();
        let actors_default = Registry::new(
            Bot::new(()).plugin(ReplyModePlugin {
                responder: WebhookResponder::new(mock_default, hub_default.clone()),
                outcomes: Arc::new(Mutex::new(Vec::new())),
            }),
            || (),
        )
        .session_key(by_chat_and_sender)
        .start()
        .expect("default actors");
        let handle_default = WebhookHandle::new(
            actors_default.clone(),
            WebhookConfig::new("https://bot.example.com", "/wh")
                .secret_token(SecretToken::try_new("def-secret").expect("secret"))
                .reply_hub(hub_default),
        )
        .expect("default handle");
        let resp = handle_default
            .handle_body(text_update_json(1, 7, "del").as_bytes())
            .await;
        assert_eq!(resp.status, 200);
        assert!(
            resp.body.is_empty(),
            "webhook reply MUST be disabled by default"
        );
        assert!(actors_default.shutdown(Duration::from_secs(2)).await);
        let calls = default_calls.lock().expect("calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "deleteMessage");
    }

    // 2. With explicit `AckBoundary::InMemory { allow_webhook_reply: true }`, pre-constructed hub:
    let (mock, calls_log) = RecordingTransport::client();
    let hub = WebhookReplyHub::new();
    let outcomes = Arc::new(Mutex::new(Vec::new()));
    let actors = Registry::new(
        Bot::new(()).plugin(ReplyModePlugin {
            responder: WebhookResponder::new(mock, hub.clone()),
            outcomes: Arc::clone(&outcomes),
        }),
        || (),
    )
    .session_key(by_chat_and_sender)
    .start()
    .expect("actors");

    let secret = SecretToken::try_new("reply-secret").expect("secret");
    let handle = WebhookHandle::new(
        actors.clone(),
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(secret)
            .reply_hub(hub)
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            }),
    )
    .expect("handle");
    let app = webhook_router(handle);

    for (idx, (cmd, expected_method)) in [
        ("cb", "answerCallbackQuery"),
        ("del", "deleteMessage"),
        ("react", "setMessageReaction"),
        ("action", "sendChatAction"),
        ("faf", "sendMessage"),
    ]
    .into_iter()
    .enumerate()
    {
        let uid = i64::try_from(idx + 1).expect("uid");
        let resp = app
            .clone()
            .oneshot(
                Request::post("/wh")
                    .header(WEBHOOK_SECRET_HEADER, "reply-secret")
                    .body(Body::from(text_update_json(uid, 7, cmd)))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.expect("b").to_bytes();
        let json: Value = serde_json::from_slice(&body).expect("json body");
        assert_eq!(json["method"], expected_method, "cmd={cmd}");
    }

    // Result-requiring SendMessage & file upload MUST take regular HTTP client (empty 200 on webhook).
    for (uid, cmd) in [(10, "need_result"), (11, "file")] {
        let resp = app
            .clone()
            .oneshot(
                Request::post("/wh")
                    .header(WEBHOOK_SECRET_HEADER, "reply-secret")
                    .body(Body::from(text_update_json(uid, 7, cmd)))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.expect("b").to_bytes();
        assert!(body.is_empty(), "cmd={cmd} must not use webhook reply");
    }

    let _ = actors.shutdown(Duration::from_secs(2)).await;
    let methods: Vec<&'static str> = calls_log
        .lock()
        .expect("calls")
        .iter()
        .map(|c| c.method)
        .collect();
    assert_eq!(
        methods,
        vec!["deleteMessage", "sendMessage", "sendDocument"]
    );
    let log = outcomes.lock().expect("outcomes").clone();
    assert!(log.iter().any(|l| l == "faf_unconfirmed:true"));
}

struct RacePlugin {
    responder: WebhookResponder<Client<RecordingTransport>>,
    delay: Duration,
    outcomes: Arc<Mutex<Vec<bool>>>,
}

impl Plugin<(), String, (), Update> for RacePlugin {
    async fn handle(&self, ctx: Context<'_, (), (), Update>) -> Result<Change<()>, String> {
        sleep(self.delay).await;
        let outcome = self
            .responder
            .send_text_fire_and_forget(ctx.update.update_id, SendMessage::new(9, "race"))
            .await
            .map_err(|e| e.to_string())?;
        let via_webhook = matches!(outcome, WebhookSendOutcome::UnconfirmedInResponse);
        self.outcomes.lock().expect("outcomes").push(via_webhook);
        Ok(Change::Handled)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies timeout fallback, 24-iteration deadline race, and concurrent duplicate update_id slot isolation"
)]
#[tokio::test]
async fn deadline_race_concurrent_dup_and_timeout_continues_in_background() {
    let (mock, calls_log) = RecordingTransport::client();
    let hub = WebhookReplyHub::new();
    let outcomes = Arc::new(Mutex::new(Vec::new()));
    let actors = Registry::new(
        Bot::new(()).plugin(RacePlugin {
            responder: WebhookResponder::new(mock, hub.clone()),
            delay: Duration::from_millis(25),
            outcomes: Arc::clone(&outcomes),
        }),
        || (),
    )
    .session_key(by_chat_and_sender)
    .start()
    .expect("actors");

    // 1. Deterministic timeout case: reply_timeout (5ms) < handler delay (25ms).
    let handle = WebhookHandle::new(
        actors.clone(),
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(SecretToken::try_new("race-secret").expect("secret"))
            .reply_hub(hub)
            .reply_timeout(Duration::from_millis(5))
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            }),
    )
    .expect("handle");

    let resp = handle
        .handle_body(text_update_json(500, 9, "slow").as_bytes())
        .await;
    assert_eq!(resp.status, 200);
    assert!(resp.body.is_empty(), "timeout returns empty 200");
    assert!(actors.shutdown(Duration::from_secs(2)).await);
    {
        let calls = calls_log.lock().expect("calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "sendMessage");
    }
    assert_eq!(*outcomes.lock().expect("outcomes"), vec![false]);

    // 2. Concurrent duplicate `update_id` in InMemory reply mode must NOT overwrite Request 1's slot!
    let (dup_mock, dup_calls) = RecordingTransport::client();
    let dup_hub = WebhookReplyHub::new();
    let dup_actors = Registry::new(
        Bot::new(()).plugin(RacePlugin {
            responder: WebhookResponder::new(dup_mock, dup_hub.clone()),
            delay: Duration::from_millis(20),
            outcomes: Arc::new(Mutex::new(Vec::new())),
        }),
        || (),
    )
    .session_key(by_chat_and_sender)
    .start()
    .expect("dup actors");
    let dup_handle = WebhookHandle::new(
        dup_actors.clone(),
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(SecretToken::try_new("dup-secret").expect("secret"))
            .reply_hub(dup_hub)
            .reply_timeout(Duration::from_millis(200))
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            }),
    )
    .expect("dup handle");
    let body_same_id = text_update_json(777, 9, "dup-concurrent");
    let h1 = dup_handle.clone();
    let b1 = body_same_id.clone();
    let t1 = tokio::spawn(async move { h1.handle_body(b1.as_bytes()).await });
    sleep(Duration::from_millis(5)).await;
    // Request 2 arrives while Request 1 owns update_id=777's reply slot: returns empty 200 immediately
    // without overwriting Request 1's slot!
    let r2 = dup_handle.handle_body(body_same_id.as_bytes()).await;
    let r1 = t1.await.expect("join r1");
    assert_eq!(r1.status, 200);
    assert_eq!(r2.status, 200);
    assert!(!r1.body.is_empty(), "Request 1 keeps its own reply slot");
    assert!(
        r2.body.is_empty(),
        "Request 2 does not steal Request 1's slot"
    );
    assert!(dup_actors.shutdown(Duration::from_secs(2)).await);
    assert_eq!(dup_calls.lock().expect("dup calls").len(), 1);

    // 3. Tight race across 24 iterations: handler delay ~ deadline.
    let (race_mock, race_calls) = RecordingTransport::client();
    let race_hub = WebhookReplyHub::new();
    let race_outcomes = Arc::new(Mutex::new(Vec::new()));
    let race_actors = Registry::new(
        Bot::new(()).plugin(RacePlugin {
            responder: WebhookResponder::new(race_mock, race_hub.clone()),
            delay: Duration::from_millis(4),
            outcomes: Arc::clone(&race_outcomes),
        }),
        || (),
    )
    .session_key(by_chat_and_sender)
    .start()
    .expect("race actors");
    let race_handle = WebhookHandle::new(
        race_actors.clone(),
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(SecretToken::try_new("race-secret-2").expect("secret"))
            .reply_hub(race_hub)
            .reply_timeout(Duration::from_millis(4))
            .ack_boundary(AckBoundary::InMemory {
                allow_webhook_reply: true,
            }),
    )
    .expect("race handle");

    let mut http_captured = 0usize;
    for i in 1..=24_i64 {
        let r = race_handle
            .handle_body(text_update_json(600 + i, 100 + i, "r").as_bytes())
            .await;
        assert_eq!(r.status, 200);
        if !r.body.is_empty() {
            http_captured += 1;
        }
    }
    assert!(race_actors.shutdown(Duration::from_secs(2)).await);
    let client_sent = race_calls.lock().expect("race calls").len();
    assert_eq!(
        http_captured + client_sent,
        24,
        "every call must take exactly one path (http={http_captured}, client={client_sent})"
    );
}

struct ToggleHealthClusterIngress {
    healthy: Arc<AtomicBool>,
}

impl WebhookIngress for ToggleHealthClusterIngress {
    fn admit_webhook<'a>(
        &'a self,
        _update: &'a Update,
        _has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async { Ok(IngressAdmission::Accepted) })
    }

    fn is_healthy(&self) -> IngressFuture<'_, bool> {
        let ok = self.healthy.load(Ordering::SeqCst);
        Box::pin(async move { ok })
    }
}

#[tokio::test]
async fn builder_order_invariance_and_cluster_logged_healthz_probe() {
    let secret = SecretToken::try_new("r4-order-secret").expect("secret");
    let healthy = Arc::new(AtomicBool::new(true));

    // Order A: ack_boundary(InMemory { allow_webhook_reply: true }) then durable_ingress / cluster_ingress.
    let actors_a = Registry::new(Bot::<(), (), _>::new(()), || ())
        .start()
        .expect("actors");
    assert!(matches!(
        WebhookHandle::new(
            actors_a.clone(),
            WebhookConfig::new("https://bot.example.com", "/wh")
                .secret_token(secret.clone())
                .ack_boundary(AckBoundary::InMemory {
                    allow_webhook_reply: true,
                })
                .cluster_ingress(ToggleHealthClusterIngress {
                    healthy: Arc::clone(&healthy),
                }),
        ),
        Err(ConfigError::WebhookReplyRequiresInMemory)
    ));

    // Order B: cluster_ingress / durable_ingress then ack_boundary(InMemory { allow_webhook_reply: true }).
    assert!(matches!(
        WebhookHandle::new(
            actors_a.clone(),
            WebhookConfig::new("https://bot.example.com", "/wh")
                .secret_token(secret.clone())
                .cluster_ingress(ToggleHealthClusterIngress {
                    healthy: Arc::clone(&healthy),
                })
                .ack_boundary(AckBoundary::InMemory {
                    allow_webhook_reply: true,
                }),
        ),
        Err(ConfigError::WebhookReplyRequiresInMemory)
    ));
    assert!(matches!(
        WebhookHandle::new(
            actors_a.clone(),
            WebhookConfig::new("https://bot.example.com", "/wh")
                .secret_token(secret.clone())
                .durable_ingress(ToggleHealthClusterIngress {
                    healthy: Arc::clone(&healthy),
                })
                .ack_boundary(AckBoundary::InMemory {
                    allow_webhook_reply: true,
                }),
        ),
        Err(ConfigError::WebhookReplyRequiresInMemory)
    ));

    // ClusterLogged /healthz over Axum probes the backing WebhookIngress::is_healthy.
    let handle = WebhookHandle::new(
        actors_a.clone(),
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(secret)
            .cluster_ingress(ToggleHealthClusterIngress {
                healthy: Arc::clone(&healthy),
            }),
    )
    .expect("valid cluster handle");
    let app = webhook_router(handle);

    let ok_resp = app
        .clone()
        .oneshot(Request::get("/healthz").body(Body::empty()).expect("req"))
        .await
        .expect("resp");
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_body: Value =
        serde_json::from_slice(&ok_resp.into_body().collect().await.expect("b").to_bytes())
            .expect("json");
    assert_eq!(ok_body["status"], "healthy");

    healthy.store(false, Ordering::SeqCst);
    let unavail_resp = app
        .oneshot(Request::get("/healthz").body(Body::empty()).expect("req"))
        .await
        .expect("resp");
    assert_eq!(unavail_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let unavail_body: Value = serde_json::from_slice(
        &unavail_resp
            .into_body()
            .collect()
            .await
            .expect("b")
            .to_bytes(),
    )
    .expect("json");
    assert_eq!(unavail_body["status"], "unavailable");

    assert!(actors_a.shutdown(Duration::from_secs(2)).await);
}
