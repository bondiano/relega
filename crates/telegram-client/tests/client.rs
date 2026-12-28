//! Test both seams without an HTTP server, async runtime, or a token.

use std::error::Error;
use std::future::ready;
use std::io;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use relega_telegram_client::requests::{CopyMessage, SendMessage};
use relega_telegram_client::{Client, ClientError, Execute, Request, Transport};
use relega_telegram_types::ChatId;
use relega_telegram_types::method_info::is_method;
use relega_telegram_types::model::{Message, MessageId};
use serde_json::{Value, json};

fn complete<T>(future: impl Future<Output = T> + Send) -> T {
    let Poll::Ready(value) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("this mock must complete without scheduling I/O")
    };
    value
}

fn message() -> Value {
    json!({"message_id": 41, "date": 123, "chat": {"id": 7, "type": "private"}})
}

struct GreeterApi;

impl Execute<SendMessage> for GreeterApi {
    type Error = &'static str;

    fn execute(&self, request: SendMessage) -> impl Future<Output = Result<Message, Self::Error>> {
        assert_eq!(request.chat_id, Some(ChatId::Id(7)));
        assert_eq!(request.text, "Hello");
        ready(serde_json::from_value(message()).map_err(|_| "invalid message fixture"))
    }
}

async fn greet<A: Execute<SendMessage>>(api: &A) -> Result<Message, A::Error> {
    api.execute(SendMessage::new(7, "Hello")).await
}

#[test]
fn application_mock_can_support_a_single_method() {
    let sent = complete(greet(&GreeterApi)).expect("mocked send");
    assert_eq!(sent.message_id, 41);
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<(&'static str, Value)>>>);

impl Transport for Recorder {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> {
        let params = serde_json::from_slice(&body).expect("valid serialized request body");
        self.0
            .lock()
            .expect("call log poisoned")
            .push((method, params));
        let result = match method {
            "sendMessage" => message(),
            "copyMessage" => json!({"message_id": 42}),
            _ => panic!("unexpected method {method}"),
        };
        ready(Ok(json!({"ok": true, "result": result})
            .to_string()
            .into_bytes()))
    }
}

#[test]
fn request_types_determine_the_method_payload_and_output() {
    assert!(is_method(SendMessage::METHOD));
    assert!(is_method(CopyMessage::METHOD));
    let recorder = Recorder::default();
    let client = Client::new(recorder.clone());
    let sent: Message = complete(greet(&client)).expect("valid send response");
    let copy: MessageId =
        complete(client.execute(CopyMessage::new("@archive", 7, sent.message_id)))
            .expect("copy returns an identifier");
    assert_eq!(copy.message_id, 42);
    assert_eq!(
        *recorder.0.lock().expect("call log poisoned"),
        [
            ("sendMessage", json!({"chat_id": 7, "text": "Hello"})),
            (
                "copyMessage",
                json!({"chat_id":"@archive","from_chat_id":7,"message_id":41})
            ),
        ]
    );
}

struct Reply(Option<&'static str>);

impl Transport for Reply {
    type Error = io::Error;

    fn post_json(&self, _: &'static str, _: Vec<u8>) -> impl Future<Output = io::Result<Vec<u8>>> {
        ready(
            self.0
                .map(|s| s.as_bytes().to_vec())
                .ok_or_else(|| io::Error::other("private URL")),
        )
    }
}

#[test]
fn telegram_rejection_keeps_the_retry_hint() {
    let client = Client::new(Reply(Some(
        r#"{"ok":false,"error_code":429,"description":"Busy","parameters":{"retry_after":7}}"#,
    )));
    let error = complete(greet(&client)).expect_err("rate limit reached");
    let ClientError::Telegram {
        method,
        code,
        description,
        parameters,
    } = error
    else {
        panic!("expected Telegram error, got {error:?}");
    };
    assert_eq!(method, "sendMessage");
    assert_eq!(code, 429);
    assert_eq!(description, "Busy");
    assert_eq!(parameters.and_then(|p| p.retry_after), Some(7));
}

#[test]
fn incomplete_or_contradictory_envelopes_fail() {
    for invalid in [
        r#"{"ok":true}"#,
        r#"{"ok":false}"#,
        r#"{"ok":true,"result":{"message_id":4},"error_code":400}"#,
        r#"{"ok":false,"result":{"message_id":4},"error_code":400,"description":"Bad"}"#,
    ] {
        let client = Client::new(Reply(Some(invalid)));
        let result = complete(client.execute(CopyMessage::new(7, 8, 41)));
        assert!(
            matches!(result, Err(ClientError::InvalidEnvelope { .. })),
            "{invalid}"
        );
    }
}

#[test]
fn serialization_failure_never_reaches_the_transport() {
    use std::collections::BTreeMap;

    #[derive(serde::Serialize)]
    struct NonStringKeys(BTreeMap<(u8, u8), u8>);

    impl Request for NonStringKeys {
        const METHOD: &'static str = "customMethod";
        type Output = bool;
    }

    let recorder = Recorder::default();
    let api = Client::new(recorder.clone());
    let request = NonStringKeys(BTreeMap::from([((1, 2), 3)]));
    assert!(matches!(
        complete(api.execute(request)),
        Err(ClientError::Encode {
            method: "customMethod",
            ..
        })
    ));
    assert!(recorder.0.lock().expect("call log").is_empty());
}

#[test]
fn incompatible_json_and_transport_failures_are_distinct() {
    for invalid in [
        "{",
        r#"{"result":true}"#,
        r#"{"ok":true,"result":{"message_id":42}}"#,
    ] {
        let client = Client::new(Reply(Some(invalid)));
        assert!(
            matches!(complete(greet(&client)), Err(ClientError::Decode { .. })),
            "{invalid}"
        );
    }

    let client = Client::new(Reply(None));
    let error = complete(greet(&client)).expect_err("transport unavailable");
    assert!(matches!(error, ClientError::Transport { .. }));
    assert!(!error.to_string().contains("private URL"));
    assert!(!format!("{error:?}").contains("private URL"));
    assert!(error.source().is_none());
}

#[test]
fn destination_distinguishes_direct_topics_business_and_ordinary_threads() {
    let mut incoming = message();
    incoming["direct_messages_topic"] = json!({"topic_id": 123});
    let direct = SendMessage::in_context(
        &serde_json::from_value(incoming).expect("direct message"),
        "Hi",
    );
    assert_eq!(
        serde_json::to_value(direct).expect("request"),
        json!({"chat_id": 7, "direct_messages_topic_id": 123, "text": "Hi"})
    );

    let mut ordinary: Message = serde_json::from_value(message()).expect("message");
    ordinary.business_connection_id = Some("store".into());
    ordinary.message_thread_id = Some(42);
    assert_eq!(
        serde_json::to_value(SendMessage::in_context(&ordinary, "Hi")).expect("request"),
        json!({"chat_id": 7, "business_connection_id": "store", "text": "Hi"})
    );
}

#[test]
fn empty_requests_and_explicit_empty_values_have_distinct_payloads() {
    use relega_telegram_client::requests::{
        DeleteWebhook, GetMe, GetUpdates, SendPoll, SetMySettings,
    };
    use relega_telegram_types::model::BotFullInfo;

    let empty = serde_json::to_value(GetMe::new()).expect("no arguments");
    assert_eq!(empty, json!({}));
    let api = Client::new(Reply(Some(
        r#"{"ok":true,"result":{"id":7,"first_name":"Demo","is_bot":true,"can_join_groups":true,"can_read_all_group_messages":false,"supports_guest_queries":false,"supports_inline_queries":true,"needs_inline_query_location":false,"can_connect_to_business":false,"has_main_web_app":false,"has_topics_enabled":true,"allows_users_to_create_topics":false,"has_topic_sidebar":true,"can_manage_bots":false,"supports_join_request_queries":false}}"#,
    )));
    let me: BotFullInfo = complete(api.execute(GetMe::new())).expect("getMe");
    assert_eq!(me.first_name, "Demo");
    assert!(me.has_topic_sidebar);
    assert!(me.can_join_groups);

    let settings = SetMySettings::new()
        .has_topic_sidebar(true)
        .callback_query_mode("auto")
        .supports_inline_queries(true);
    assert_eq!(
        serde_json::to_value(&settings).expect("setMySettings"),
        json!({
            "supports_inline_queries": true,
            "has_topic_sidebar": true,
            "callback_query_mode": "auto"
        })
    );
    let ok_api = Client::new(Reply(Some(r#"{"ok":true,"result":true}"#)));
    assert!(complete(ok_api.execute(settings)).expect("setMySettings result"));
    assert_eq!(
        serde_json::to_value(
            GetUpdates::new()
                .offset(0)
                .timeout(0)
                .allowed_updates(vec![])
        )
        .expect("updates"),
        json!({"offset":0,"timeout":0,"allowed_updates":[]})
    );
    assert_eq!(
        serde_json::to_value(DeleteWebhook::new().drop_pending_updates(false)).expect("webhook"),
        json!({"drop_pending_updates":false})
    );
    let poll = SendPoll::new("@news", "Pick", vec![]).kind("quiz");
    assert_eq!(
        serde_json::to_value(poll).expect("type is a keyword"),
        json!({"chat_id":"@news","question":"Pick","options":[],"type":"quiz"})
    );
}

#[test]
fn get_updates_preserves_future_payloads_through_the_real_envelope_decoder() {
    use relega_telegram_client::requests::GetUpdates;
    use relega_telegram_types::update_info::{UpdateEvent, UpdateEventError};

    let api = Client::new(Reply(Some(
        r#"{"ok":true,"result":[{"update_id":1},{"update_id":2,"future_event":{"x":7}}]}"#,
    )));
    let updates = complete(api.execute(GetUpdates::new())).expect("updates");
    assert_eq!(updates[0].event(), Err(UpdateEventError::Empty));
    let Ok(UpdateEvent::Unknown(extra)) = updates[1].event() else {
        panic!("unknown payload lost")
    };
    assert_eq!(extra["future_event"]["x"], 7);
}

#[test]
fn callback_only_sends_are_addressed_without_a_chat() {
    use relega_telegram_client::requests::{
        SendAnimation, SendAudio, SendContact, SendDocument, SendLivePhoto, SendLocation,
        SendPhoto, SendRichMessage, SendSticker, SendVenue, SendVideo, SendVideoNote, SendVoice,
    };
    use relega_telegram_types::model::InputRichMessage;

    fn check(request: impl Request) {
        request.validate().expect("callback is sufficient");
        let body = serde_json::to_value(request).expect("callback parameters");
        assert!(body.get("chat_id").is_none());
        assert_eq!(
            body["ephemeral_message_parameters"],
            json!({"callback_query_id":"q"})
        );
    }

    check(SendMessage::for_callback("q", "hello"));
    check(SendAnimation::for_callback("q", "file"));
    check(SendAudio::for_callback("q", "file"));
    check(SendContact::for_callback("q", "123", "Ada"));
    check(SendDocument::for_callback("q", "file"));
    check(SendLivePhoto::for_callback("q", "clip", "still"));
    check(SendLocation::for_callback("q", 1.0, 2.0));
    check(SendPhoto::for_callback("q", "file"));
    check(SendRichMessage::for_callback(
        "q",
        InputRichMessage {
            html: Some("hello".into()),
            ..Default::default()
        },
    ));
    check(SendSticker::for_callback("q", "file"));
    check(SendVenue::for_callback("q", 1.0, 2.0, "title", "address"));
    check(SendVideo::for_callback("q", "file"));
    check(SendVideoNote::for_callback("q", "file"));
    check(SendVoice::for_callback("q", "file"));
}

#[test]
fn invalid_parameter_groups_do_not_reach_the_transport() {
    use relega_telegram_client::requests::{EditMessageText, SendGift};
    use relega_telegram_types::model::{EphemeralMessageParameters, InputRichMessage};

    fn rejected<R: Request>(request: R) {
        let recorder = Recorder::default();
        let client = Client::new(recorder.clone());
        assert!(
            matches!(complete(client.execute(request)), Err(ClientError::InvalidRequest { method, .. }) if method == R::METHOD)
        );
        assert!(recorder.0.lock().expect("call log").is_empty());
    }
    let mut missing = SendMessage::new(1, "Hello");
    missing.chat_id = None;
    rejected(missing);
    rejected(SendMessage::for_callback("", "Hello"));
    rejected(
        SendMessage::for_callback("q", "Hello").ephemeral_message_parameters(
            EphemeralMessageParameters {
                receiver_user_id: Some(12),
                ..Default::default()
            },
        ),
    );
    rejected(EditMessageText::new().text("Hello").chat_id(1));
    rejected(
        EditMessageText::new()
            .text("Hello")
            .chat_id(1)
            .message_id(3)
            .inline_message_id("dup"),
    );
    rejected(
        EditMessageText::new()
            .inline_message_id("id")
            .text("Hello")
            .rich_message(InputRichMessage::default()),
    );
    rejected(SendGift::new("gift"));
    rejected(SendGift::new("gift").user_id(1).chat_id(1));
    assert!(SendGift::new("gift").user_id(4).validate().is_ok());
    assert!(
        SendMessage::new(1, "hello")
            .ephemeral_message_parameters(EphemeralMessageParameters {
                receiver_user_id: Some(12),
                ..Default::default()
            })
            .validate()
            .is_ok()
    );
}

#[test]
fn inline_edits_decode_both_wire_results_and_reject_wrong_shapes() {
    use relega_telegram_client::requests::{EditMessageText, MessageOrBoolean};
    let inline = || EditMessageText::new().inline_message_id("i").text("fixed");
    let bool_client = Client::new(Reply(Some(r#"{"ok":true,"result":true}"#)));
    assert_eq!(
        complete(bool_client.execute(inline())).expect("inline result"),
        MessageOrBoolean::Boolean(true)
    );
    let edited = EditMessageText::new()
        .chat_id(7)
        .message_id(41)
        .text("fixed");
    let msg_client = Client::new(Reply(Some(
        r#"{"ok":true,"result":{"message_id":41,"chat":{"type":"private","id":7},"date":123}}"#,
    )));
    assert!(
        matches!(complete(msg_client.execute(edited)),Ok(MessageOrBoolean::Message(m)) if m.message_id == 41)
    );
    let bad = Client::new(Reply(Some(r#"{"ok":true,"result":{"message_id":41}}"#)));
    assert!(matches!(
        complete(bad.execute(inline())),
        Err(ClientError::Decode {
            method: "editMessageText",
            ..
        })
    ));
}

#[test]
fn tokens_are_omitted_from_request_debug_output() {
    use relega_telegram_client::requests::{CreateInvoiceLink, SetWebhook};
    let webhook = SetWebhook::new("https://example.org/hook").secret_token("webhook-secret");
    let invoice = CreateInvoiceLink::new("title", "description", "payload", "USD", vec![])
        .provider_token("private-token");
    assert!(!format!("{webhook:?}").contains("webhook-secret"));
    assert!(!format!("{invoice:?}").contains("private-token"));
}

#[test]
fn binary_fields_and_nested_album_parts_use_multipart_without_losing_types() {
    use relega_telegram_client::model::{InputMediaPhoto, InputMediaVideo};
    use relega_telegram_client::requests::{AlbumItem, SendMediaGroup, SendVideo, SetChatPhoto};
    use relega_telegram_client::{InputFile, Multipart};

    struct Upload;
    impl Transport for Upload {
        type Error = io::Error;

        fn post_json(
            &self,
            _: &'static str,
            _: Vec<u8>,
        ) -> impl Future<Output = io::Result<Vec<u8>>> {
            ready(Err(io::Error::other("unexpected JSON-only call")))
        }

        fn post_multipart(
            &self,
            method: &'static str,
            form: Multipart,
        ) -> Option<impl Future<Output = io::Result<Vec<u8>>>> {
            let body: Value = serde_json::from_slice(&form.parameters).expect("parameters");
            let result = match method {
                "sendVideo" => {
                    assert_eq!(
                        body,
                        json!({"chat_id":1,"caption":"attach://text","cover":"cached"})
                    );
                    assert_eq!(
                        form.files,
                        [("video".into(), file()), ("thumbnail".into(), file())]
                    );
                    message()
                }
                "setChatPhoto" => {
                    assert_eq!(body, json!({"chat_id":"@group"}));
                    assert_eq!(form.files, [("photo".into(), file())]);
                    json!(true)
                }
                "sendMediaGroup" => {
                    assert_eq!(
                        body,
                        json!({"chat_id":1,"media":[
                            {"type":"photo","media":"attach://first"},
                            {"type":"video","media":"cached","thumbnail":"attach://thumb"}
                        ]})
                    );
                    assert_eq!(
                        form.files,
                        [("first".into(), file()), ("thumb".into(), file())]
                    );
                    json!([message(), message()])
                }
                other => panic!("unexpected upload to {other}"),
            };
            Some(ready(Ok(json!({"ok":true,"result":result})
                .to_string()
                .into_bytes())))
        }
    }

    fn file() -> InputFile {
        InputFile::bytes("same.bin", [0, 255, 13, 10])
    }

    let client = Client::new(Upload);
    let video = SendVideo::new(1, file())
        .thumbnail(file())
        .cover("cached")
        .caption("attach://text");
    let sent: Message = complete(client.execute(video)).expect("binary video");
    assert_eq!(sent.message_id, 41);
    assert!(complete(client.execute(SetChatPhoto::new("@group", file()))).expect("chat photo"));

    let photo = InputMediaPhoto::new("attach://first");
    let video = InputMediaVideo::new("cached").thumbnail("attach://thumb");
    let album = SendMediaGroup::new(1, vec![AlbumItem::Photo(photo), AlbumItem::Video(video)])
        .attach("first", file())
        .attach("thumb", file());
    let sent: Vec<Message> = complete(client.execute(album)).expect("album");
    assert_eq!(sent.len(), 2);
}

#[test]
fn file_errors_do_not_fall_back_to_incomplete_json() {
    use relega_telegram_client::InputFile;
    use relega_telegram_client::requests::{SendPhoto, SetChatPhoto};
    let recorder = Recorder::default();
    let client = Client::new(recorder.clone());
    let file = || InputFile::bytes("ok.jpg", [0, 255]);
    assert!(matches!(
        complete(client.execute(SetChatPhoto::new(1, file()))),
        Err(ClientError::MultipartUnsupported {
            method: "setChatPhoto"
        })
    ));
    assert!(matches!(
        complete(client.execute(SendPhoto::new(1, "attach://missing"))),
        Err(ClientError::InvalidRequest { .. })
    ));
    let invalid = InputFile::bytes("bad\r\nheader", vec![]);
    assert!(matches!(
        complete(client.execute(SendPhoto::new(1, invalid))),
        Err(ClientError::InvalidRequest { .. })
    ));
    let duplicate = SendPhoto::new(1, "attach://upload")
        .attach("upload", file())
        .attach("upload", file());
    assert!(matches!(
        complete(client.execute(duplicate)),
        Err(ClientError::InvalidRequest { .. })
    ));
    let extra = SendMessage::new(1, "attach://extra").attach("extra", file());
    assert!(matches!(
        complete(client.execute(extra)),
        Err(ClientError::InvalidRequest { .. })
    ));
    assert!(recorder.0.lock().expect("call log").is_empty());
    let plain = SendMessage::new(1, "attach://this-is-only-text");
    assert!(complete(client.execute(plain)).is_ok());
}

#[test]
fn nested_input_builders_fill_only_the_specified_fields() {
    use relega_telegram_client::model::{
        InlineKeyboardButton, InlineKeyboardMarkup, InputMediaPhoto,
    };
    use relega_telegram_client::requests::SendMediaGroup;

    let button = InlineKeyboardButton::new("Open").callback_data("open:7");
    let keys = InlineKeyboardMarkup::new(vec![vec![button]]);
    let message = SendMessage::new(1, "Next").reply_markup(keys);
    assert_eq!(
        serde_json::to_value(message).expect("inline keyboard"),
        json!({
            "chat_id": 1, "text": "Next",
            "reply_markup": {"inline_keyboard":[[{"text":"Open","callback_data":"open:7"}]]}
        })
    );

    let album = SendMediaGroup::new(
        1,
        vec![
            InputMediaPhoto::new("a").caption("Summer").into(),
            InputMediaPhoto::new("b").into(),
        ],
    );
    assert_eq!(
        serde_json::to_value(album).expect("tagged album"),
        json!({
            "chat_id": 1, "media": [
                {"type":"photo","media":"a","caption":"Summer"},
                {"type":"photo","media":"b"}
            ]
        })
    );
}

#[test]
fn target_chat_id_and_rule_are_available_before_serialization_including_multipart() {
    use relega_telegram_client::requests::{GetMe, SendMediaGroup, SendPhoto};
    use relega_telegram_client::{Album, InputFile};

    assert_eq!(SendMessage::new(42, "hi").target_chat_id(), Some(42));
    assert_eq!(
        SendMessage::new(-100_999, "group").target_chat_id(),
        Some(-100_999)
    );
    assert_eq!(SendMessage::new("@channel", "pub").target_chat_id(), None);
    assert_eq!(GetMe::new().target_chat_id(), None);

    // Multipart direct upload exposes numeric chat_id before serialization.
    let photo = SendPhoto::new(77, InputFile::bytes("p.jpg", [1, 2, 3])).with_rule("bulk");
    assert_eq!(photo.target_chat_id(), Some(77));
    assert_eq!(photo.queue_rule(), Some("bulk"));

    // Multipart album exposes numeric chat_id before serialization.
    let album = Album::new()
        .photo(InputFile::bytes("a.jpg", [1]))
        .photo(InputFile::bytes("b.jpg", [2]))
        .build()
        .expect("album");
    let group = SendMediaGroup::new(-500, album).with_rule("media");
    assert_eq!(group.target_chat_id(), Some(-500));
    assert_eq!(group.queue_rule(), Some("media"));

    // Attached request preserves both target_chat_id and queue_rule.
    let attached = SendPhoto::new(88, "attach://p")
        .attach("p", InputFile::bytes("p.jpg", [9]))
        .with_rule("uploads");
    assert_eq!(attached.target_chat_id(), Some(88));
    assert_eq!(attached.queue_rule(), Some("uploads"));
}

#[cfg(feature = "std")]
mod dyn_client_tests {
    use super::*;
    use relega_telegram_client::requests::{SendPhoto, SetMyCommands};
    use relega_telegram_client::{
        DynClient, DynTransport, InputFile, Multipart, ParseMode, TransportErrorKind,
    };

    type RecordedCalls = Arc<Mutex<Vec<(&'static str, bool, Value)>>>;

    #[derive(Clone, Default)]
    struct MultipartOkTransport {
        seen: RecordedCalls,
    }

    impl Transport for MultipartOkTransport {
        type Error = io::Error;

        fn post_json(
            &self,
            method: &'static str,
            body: Vec<u8>,
        ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
            let parsed: Value = serde_json::from_slice(&body).expect("json body");
            self.seen
                .lock()
                .expect("seen")
                .push((method, false, parsed));
            let resp = if method == "setMyCommands" {
                json!({"ok": true, "result": true})
            } else {
                json!({"ok": true, "result": message()})
            };
            ready(Ok(resp.to_string().into_bytes()))
        }

        fn post_multipart(
            &self,
            method: &'static str,
            form: Multipart,
        ) -> Option<impl Future<Output = Result<Vec<u8>, Self::Error>> + Send> {
            let parsed: Value = serde_json::from_slice(&form.parameters).expect("multipart json");
            self.seen.lock().expect("seen").push((method, true, parsed));
            Some(ready(Ok(json!({"ok": true, "result": message()})
                .to_string()
                .into_bytes())))
        }
    }

    struct SecretFailingTransport;

    impl Transport for SecretFailingTransport {
        type Error = io::Error;

        fn error_message(_cause: &Self::Error) -> String {
            String::from("upstream 503")
        }

        fn is_transient(_cause: &Self::Error) -> bool {
            false
        }

        fn error_kind(_cause: &Self::Error) -> TransportErrorKind {
            TransportErrorKind::ServerError
        }

        fn post_json(
            &self,
            _method: &'static str,
            _body: Vec<u8>,
        ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
            ready(Err(io::Error::other(
                "https://api.telegram.org/botSECRET_TOKEN_999/sendMessage failed",
            )))
        }
    }

    #[test]
    fn dyn_client_preserves_pipeline_multipart_and_rewrap() {
        let raw = MultipartOkTransport::default();
        let seen = Arc::clone(&raw.seen);
        let dyn_client: DynClient = Client::new(raw)
            .with_default_parse_mode(ParseMode::Html)
            .into_dyn();
        let msg =
            complete(dyn_client.execute(SendMessage::new(7, "<b>hi</b>"))).expect("sendMessage");
        assert_eq!(msg.message_id, 41);
        assert!(
            complete(dyn_client.execute(SetMyCommands::new(Vec::new()))).expect("setMyCommands")
        );
        let _ = complete(dyn_client.execute(SendPhoto::new(7, InputFile::bytes("a.jpg", [1, 2]))))
            .expect("sendPhoto");

        let recorded = seen.lock().expect("seen");
        assert_eq!(recorded.len(), 3);
        assert_eq!(recorded[0].0, "sendMessage");
        assert!(!recorded[0].1);
        assert_eq!(recorded[0].2["parse_mode"], "HTML");
        assert_eq!(recorded[1].0, "setMyCommands");
        assert_eq!(recorded[2].0, "sendPhoto");
        assert!(recorded[2].1);

        let rewrapped = DynClient::new(DynTransport::new(DynTransport::new(
            MultipartOkTransport::default(),
        )));
        assert_eq!(
            complete(rewrapped.execute(SendMessage::new(7, "ok")))
                .expect("rewrapped")
                .message_id,
            41
        );
    }

    #[test]
    fn dyn_client_preserves_multipart_unsupported_and_redacted_transport_errors() {
        let json_only: DynClient = Client::new(SecretFailingTransport).into();
        let mp_err = complete(json_only.execute(SendPhoto::new(7, InputFile::bytes("a.jpg", [1]))))
            .expect_err("multipart unsupported");
        assert!(matches!(
            mp_err,
            ClientError::MultipartUnsupported {
                method: "sendPhoto"
            }
        ));

        let err =
            complete(json_only.execute(SendMessage::new(7, "hi"))).expect_err("transport err");
        let display = err.to_string();
        let debug = format!("{err:?}");
        assert!(
            !display.contains("SECRET_TOKEN_999"),
            "display leaked: {display}"
        );
        assert!(!debug.contains("SECRET_TOKEN_999"), "debug leaked: {debug}");
        match err {
            ClientError::Transport {
                message,
                transient,
                kind,
                cause,
                ..
            } => {
                assert_eq!(message, "upstream 503");
                assert!(!transient);
                assert_eq!(kind, TransportErrorKind::ServerError);
                assert_eq!(cause.message(), "upstream 503");
                assert!(!format!("{cause:?}").contains("SECRET_TOKEN_999"));
                assert!(cause.cause().to_string().contains("SECRET_TOKEN_999"));
            }
            other => panic!("expected transport error, got {other:?}"),
        }
    }
}
