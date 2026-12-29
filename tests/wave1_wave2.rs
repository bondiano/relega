//! Integration tests covering Wave 1 & Wave 2 features:
//! - Nested `StyledText`, `text![]`, HTML/MarkdownV2 parsing, `MessageTextExt`
//! - Bot API 10.x `RichMessage` builder and `RichMessageUploads`
//! - `ClientDefaults`
//! - `#[derive(CallbackData)]` and `router::callback_data`
//! - `CallbackAnswerTracker` and `CallbackAnswerLayer`
//! - Native draft streaming (`stream_draft`, `stream_draft_with_edit_fallback`, `stream_rich_draft`)
//! - `relega-testing` typed `expect_call`, `send_album`/`send_photos`, and `stateful_telegram`

#![cfg(feature = "std")]

use pretty_assertions::assert_eq;
use relega::bot::{Bot, Change, Outcome, Program};
use relega::scope::TurnScope;
use relega::telegram::client::middleware::{CallbackAnswerTracker, ClientDefaults};
use relega::telegram::client::requests::{
    AnswerCallbackQuery, DeleteMessage, EditMessageText, SendMessage, SendPhoto, SendRichMessage,
};
use relega::telegram::client::rich::RichMessageUploads;
use relega::telegram::client::stream::{
    DraftConfig, DraftStopReason, DraftTarget, IterChunkStream, ManualCancelSignal,
    ManualStreamClock, NeverCancel, StreamConfig, stream_draft, stream_draft_with_edit_fallback,
    stream_rich_draft,
};
use relega::telegram::client::{Execute, FileSource, InputFile};
use relega::telegram::format::{
    MessageTextExt, StyledText, blockquote, bold, date_time, html, italic, markdown_v2,
    mention_user,
};
use relega::telegram::keyboard::{
    CallbackData, InlineKeyboard, KeyboardError, inline_callback_data,
};
use relega::telegram::model::{LinkPreviewOptions, Message};
use relega::telegram::reply::{AnswerOnError, answer_toast_scoped, callback_answer_layer};
use relega::telegram::rich::{RichMessage, url_button};
use relega::telegram::router::{
    Callback, Photo, Router, State, Text, callback_data, photo, text as match_text,
};
use relega::telegram::{CallbackData as DeriveCallbackData, ParseMode, text};
use relega_testing::mock::{self, error_response, interactive_response, stateful_telegram};
use relega_testing::{AlbumPhoto, complete, conversation};
use serde_json::{from_value, json};

#[derive(Debug, Clone, PartialEq, Eq, DeriveCallbackData)]
#[callback(prefix = "ping")]
struct PingCb;

#[derive(Debug, Clone, PartialEq, Eq, DeriveCallbackData)]
#[callback(prefix = "pg")]
struct PageCb(u32);

#[derive(Debug, Clone, PartialEq, Eq, DeriveCallbackData)]
#[callback(prefix = "item", separator = "|")]
struct ItemCb {
    id: u64,
    tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, DeriveCallbackData)]
#[callback(prefix = "ord")]
enum OrderAction {
    Confirm,
    #[callback(rename = "rm")]
    Remove(u64),
    SetQty {
        sku: String,
        qty: u16,
    },
}

#[test]
fn styled_text_nesting_parsing_and_message_reverse_render() {
    let doc = text![
        bold(italic("Urgent")),
        " ",
        date_time("tomorrow", 1_735_689_600, Some("r")),
        " ",
        mention_user("Alice", 42),
        "\n",
        blockquote(bold("Quoted")),
    ];
    let rendered_html = doc.to_html();
    assert!(rendered_html.contains("<b><i>Urgent</i></b>"));
    assert!(rendered_html.contains(r#"<tg-time unix="1735689600" format="r">tomorrow</tg-time>"#));
    assert!(rendered_html.contains(r#"<a href="tg://user?id=42">Alice</a>"#));
    assert!(rendered_html.contains("<blockquote><b>Quoted</b></blockquote>"));

    let (plain, entities) = doc.to_entities();
    let msg: Message = from_value(json!({
        "message_id": 10,
        "date": 1_700_000_000,
        "chat": { "id": 1, "type": "private" },
        "text": plain,
        "entities": entities,
    }))
    .expect("message fixture");

    assert_eq!(msg.to_html(), rendered_html);
    let md2 = msg.to_markdown_v2();
    assert!(md2.contains("*_Urgent_*"));
    assert!(md2.contains("![tomorrow](tg://time?unix=1735689600&format=r)"));

    let parsed_html = html::parse("<b>Hello <i>world</i></b>").expect("parse html");
    assert_eq!(parsed_html.to_html(), "<b>Hello <i>world</i></b>");

    let parsed_md = markdown_v2::parse("*Bold _italic_* and `code`").expect("parse md2");
    assert_eq!(
        parsed_md.to_html(),
        "<b>Bold <i>italic</i></b> and <code>code</code>"
    );

    // Caption fallback when `text` is absent.
    let caption_msg: Message = from_value(json!({
        "message_id": 11,
        "date": 1_700_000_000,
        "chat": { "id": 1, "type": "private" },
        "caption": "Photo!",
        "caption_entities": [{ "type": "bold", "offset": 0, "length": 6 }]
    }))
    .expect("caption message");
    assert_eq!(caption_msg.to_html(), "<b>Photo!</b>");
}

#[test]
fn rich_message_builder_and_uploads_serialize_for_bot_api_10() {
    let mut uploads = RichMessageUploads::new();
    let photo_uri = uploads.add(InputFile::bytes("chart.png", vec![0x89, b'P', b'N', b'G']));
    assert_eq!(photo_uri, "attach://rich_media_0");

    let rich = RichMessage::new()
        .heading(bold("Quarterly Report"))
        .paragraph("All systems nominal.")
        .table(
            ["Metric", "Value"],
            [[StyledText::plain("Uptime"), bold("99.99%")]],
        )
        .checklist([(true, "Ship Bot API 10.5")])
        .quote_by(italic("Ship small, ship often"), "Team")
        .formula("E = mc^2")
        .details("Raw notes", RichMessage::new().code("ok"))
        .photo(photo_uri)
        .buttons([url_button("Dashboard", "https://example.com")])
        .build();

    complete(async {
        let (client, calls) = mock::interactive_client();
        let req = uploads.attach_to(SendRichMessage::new(55, rich));
        let sent = client.execute(req).await.expect("sendRichMessage");
        assert_eq!(sent.chat.id, 55);
        let snap = calls.snapshot();
        assert_eq!(snap[0].method, "sendRichMessage");
        assert!(snap[0].body["rich_message"]["blocks"].is_array());
        assert_eq!(snap[0].body["rich_media_0"]["filename"], "chart.png");
    });
}

#[test]
fn client_defaults_inject_across_methods() {
    complete(async {
        let (client, calls) = mock::interactive_client();
        let client = client.with_defaults(
            ClientDefaults::new()
                .parse_mode(ParseMode::Html)
                .link_preview_options(LinkPreviewOptions::new().is_disabled(true))
                .protect_content(true)
                .disable_notification(true)
                .allow_paid_broadcast(true),
        );
        let _ = client
            .execute(SendMessage::new(9, "<b>Hi</b>"))
            .await
            .expect("send");
        let sent: SendMessage = calls.expect_call();
        assert_eq!(sent.parse_mode.as_deref(), Some("HTML"));
        assert_eq!(sent.protect_content, Some(true));
        assert_eq!(sent.disable_notification, Some(true));
        assert_eq!(sent.allow_paid_broadcast, Some(true));
        assert_eq!(
            sent.link_preview_options.and_then(|o| o.is_disabled),
            Some(true)
        );
    });
}

#[test]
fn derive_callback_data_roundtrip_validation_and_router() {
    assert_eq!(PingCb.pack().expect("ping"), "ping");
    assert_eq!(PingCb::unpack("ping"), Ok(Some(PingCb)));
    assert_eq!(PingCb::unpack("ping2"), Ok(None));
    assert_eq!(
        PingCb::unpack("ping:extra"),
        Err(KeyboardError::InvalidPayload)
    );

    assert_eq!(PageCb(7).pack().expect("page"), "pg:7");
    assert_eq!(PageCb::unpack("pg:7"), Ok(Some(PageCb(7))));
    assert_eq!(PageCb::unpack("other:7"), Ok(None));

    let item = ItemCb {
        id: 42,
        tag: String::from("sale"),
    };
    assert_eq!(item.pack().expect("item"), "item|42|sale");
    assert_eq!(ItemCb::unpack("item|42|sale"), Ok(Some(item)));

    // Separator collision is rejected at pack time.
    let bad_sep = ItemCb {
        id: 1,
        tag: String::from("a|b"),
    };
    assert_eq!(bad_sep.pack(), Err(KeyboardError::InvalidPayload));

    // 64-byte UTF-8 overflow is rejected at pack time.
    let too_long = ItemCb {
        id: 1,
        tag: "x".repeat(60),
    };
    assert!(matches!(
        too_long.pack(),
        Err(KeyboardError::CallbackDataTooLong { .. })
    ));

    // Enum variants including `#[callback(rename = "rm")]`.
    let actions = [
        (OrderAction::Confirm, "ord:confirm"),
        (OrderAction::Remove(99), "ord:rm:99"),
        (
            OrderAction::SetQty {
                sku: String::from("latte"),
                qty: 2,
            },
            "ord:set_qty:latte:2",
        ),
    ];
    for (val, expected) in actions {
        let packed = val.pack().expect("pack enum");
        assert_eq!(packed, expected);
        assert_eq!(OrderAction::unpack(&packed), Ok(Some(val)));
    }

    // Inline button helper + Router `callback_data::<OrderAction>()` integration.
    let kb = InlineKeyboard::builder()
        .callback_data("Remove #99", &OrderAction::Remove(99))
        .button(inline_callback_data("Confirm", &OrderAction::Confirm).expect("confirm"))
        .build()
        .expect("valid keyboard");
    assert_eq!(
        kb.inline_keyboard[0][0].callback_data.as_deref(),
        Some("ord:rm:99")
    );

    conversation::<()>()
        .send_callback("ord:rm:99")
        .expect_reply("Removed 99")
        .send_callback("pg:5")
        .expect_reply("Page 5")
        .run(
            |api| {
                let api1 = api.clone();
                let api2 = api.clone();
                let router = Router::<(), String, _>::new()
                    .on(
                        callback_data::<OrderAction>(),
                        move |cb: Callback<OrderAction>| {
                            let api = api1.clone();
                            async move {
                                if let OrderAction::Remove(id) = cb.data {
                                    let _ = api
                                        .execute(SendMessage::new(
                                            123_456_789,
                                            format!("Removed {id}"),
                                        ))
                                        .await
                                        .map_err(|e| e.to_string())?;
                                }
                                Ok(Change::Handled)
                            }
                        },
                    )
                    .on(callback_data::<PageCb>(), move |cb: Callback<PageCb>| {
                        let api = api2.clone();
                        async move {
                            let _ = api
                                .execute(SendMessage::new(
                                    123_456_789,
                                    format!("Page {}", cb.data.0),
                                ))
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(Change::Handled)
                        }
                    });
                Bot::new(api).plugin(router)
            },
            || (),
        );
}

#[test]
fn callback_answer_layer_hybrid_tracker_and_scope() {
    let tracker = CallbackAnswerTracker::new();
    let (raw_client, calls) = mock::interactive_client();
    let client = raw_client.with_callback_answer_tracker(tracker.clone());

    let api_direct = client.clone();
    let api_scoped = client.clone();
    let router = Router::<(), String, ()>::new()
        .on(
            callback_data::<PingCb>(),
            |_cb: Callback<PingCb>| async move { Ok(Change::Handled) },
        )
        .on(
            callback_data::<PageCb>(),
            move |cb: Callback<PageCb>, scope: TurnScope| {
                let api_direct = api_direct.clone();
                let api_scoped = api_scoped.clone();
                async move {
                    match cb.data.0 {
                        // Direct client call observed by CallbackAnswerTracker!
                        1 => {
                            let _ = api_direct
                                .execute(AnswerCallbackQuery::new(cb.query.id).text("Direct"))
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(Change::Handled)
                        }
                        // Scoped helper observed by TurnScope!
                        2 => {
                            let _ =
                                answer_toast_scoped(&api_scoped, &scope, &cb.query.id, "Scoped")
                                    .await
                                    .map_err(|e| e.to_string())?;
                            Ok(Change::Handled)
                        }
                        // Pass does NOT trigger auto-answer.
                        3 => Ok(Change::Pass),
                        // Handler error still answers and preserves error.
                        _ => Err(String::from("boom")),
                    }
                }
            },
        )
        .layer(callback_answer_layer(client.clone()).with_tracker(tracker));

    let bot = Bot::new(()).plugin(router);

    // 1. Unanswered handler -> auto-answered once.
    let _ = conversation::<()>()
        .send_callback("ping")
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.text, None);
        })
        .expect_call_count(1)
        .run_with(&bot, || (), &calls);

    // 2. Direct AnswerCallbackQuery -> tracker suppresses duplicate auto-answer!
    let _ = conversation::<()>()
        .send_callback("pg:1")
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.text.as_deref(), Some("Direct"));
        })
        .expect_call_count(1)
        .run_with(&bot, || (), &calls);

    // 3. answer_toast_scoped -> TurnScope suppresses duplicate auto-answer!
    let _ = conversation::<()>()
        .send_callback("pg:2")
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.text.as_deref(), Some("Scoped"));
        })
        .expect_call_count(1)
        .run_with(&bot, || (), &calls);

    // 4. Change::Pass -> zero answers!
    let _ = conversation::<()>()
        .send_callback("pg:3")
        .expect_outcome(Outcome::Unmatched)
        .expect_no_calls()
        .run_with(&bot, || (), &calls);

    // 5. Handler Err -> auto-answers quietly AND preserves the exact Err("boom")!
    let before = calls.len();
    let err = complete(conversation::<()>().send_callback("pg:9").try_run_with(
        &bot,
        || (),
        &calls,
    ))
    .expect_err("handler error must surface");
    assert!(err.to_string().contains("boom"));
    assert_eq!(calls.since(before).len(), 1);
    assert_eq!(calls.since(before)[0].method, "answerCallbackQuery");

    // 6. AnswerOnError::Skip skips auto-answer on error.
    let (c2, calls2) = mock::interactive_client();
    let skip_bot = Bot::new(()).plugin(
        Router::<(), String, ()>::new()
            .on(callback_data::<PingCb>(), |_: Callback<PingCb>| async {
                Err(String::from("nope"))
            })
            .layer(callback_answer_layer(c2).on_error(AnswerOnError::Skip)),
    );
    let _ = complete(conversation::<()>().send_callback("ping").try_run_with(
        &skip_bot,
        || (),
        &calls2,
    ))
    .expect_err("error surfaces");
    assert!(calls2.is_empty());
}

#[test]
fn draft_streaming_native_stop_fallback_and_rich() {
    complete(async {
        let target = DraftTarget::new(77).thread_id(5);
        let clock = ManualStreamClock::new(0);

        // 1. Native draft streaming with thinking placeholder + overflow rollover.
        let (client, calls) = mock::interactive_client();
        let cfg = DraftConfig::with_draft_id(10)
            .throttle_ms(0)
            .max_utf16_units(10)
            .with_thinking_placeholder();
        let result = stream_draft(
            &client,
            target,
            IterChunkStream::new(["Hello ", "world ", "again"].into_iter()),
            &clock,
            &NeverCancel,
            &cfg,
        )
        .await
        .expect("draft stream");
        assert_eq!(result.stop_reason, DraftStopReason::Completed);
        assert_eq!(result.text, "Hello world again");
        assert_eq!(result.messages.len(), 3);
        let texts: Vec<_> = result
            .messages
            .iter()
            .filter_map(|m| m.text.as_deref())
            .collect();
        assert_eq!(texts, ["Hello ", "world ", "again"]);
        let snap = calls.snapshot();
        assert_eq!(snap[0].method, "sendMessageDraft");
        assert_eq!(snap[0].body["text"], "");
        assert_eq!(snap[0].body["message_thread_id"], 5);
        assert_eq!(snap[0].body["can_stop"], true);

        // 2. Explicit fallback to editMessageText on 400 Bad Request.
        let (fb_client, fb_calls) = mock::stateful_client(|call, idx| {
            if call.method == "sendMessageDraft" {
                return error_response(400, "Bad Request: drafts only supported in private chats");
            }
            interactive_response(call, idx)
        });
        let fb_res = stream_draft_with_edit_fallback(
            &fb_client,
            DraftTarget::new(-100),
            IterChunkStream::new(["One", " two"].into_iter()),
            &clock,
            &NeverCancel,
            &DraftConfig::default().throttle_ms(0),
            &StreamConfig::with_throttle_ms(0),
        )
        .await
        .expect("fallback succeeded");
        assert_eq!(fb_res.text, "One two");
        assert_eq!(fb_res.messages.len(), 1);
        assert_eq!(fb_res.messages[0].text.as_deref(), Some("One two"));
        assert!(
            fb_calls
                .snapshot()
                .iter()
                .any(|c| c.method == "editMessageText")
        );

        // 3. Native rich draft streaming (`sendRichMessageDraft` -> `sendRichMessage`).
        let (rich_client, rich_calls) = mock::interactive_client();
        let cancel = ManualCancelSignal::new();
        let rich_res = stream_rich_draft(
            &rich_client,
            DraftTarget::new(88),
            IterChunkStream::new(["Part 1", " + Part 2"].into_iter()),
            &clock,
            &cancel,
            &DraftConfig::with_draft_id(3).throttle_ms(0),
            |acc| RichMessage::new().paragraph(StyledText::plain(acc)).build(),
        )
        .await
        .expect("rich draft");
        assert_eq!(rich_res.stop_reason, DraftStopReason::Completed);
        assert_eq!(rich_res.messages.len(), 1);
        let rich_methods: Vec<_> = rich_calls.snapshot().iter().map(|c| c.method).collect();
        assert_eq!(
            rich_methods,
            [
                "sendRichMessageDraft",
                "sendRichMessageDraft",
                "sendRichMessage"
            ]
        );
    });
}

#[test]
fn testing_typed_decode_multipart_album_and_stateful_simulator() {
    complete(async {
        let (client, calls, world) = stateful_telegram();

        // Send a message, edit with different text -> OK, edit with identical text -> 400 not modified!
        let sent = client
            .execute(SendMessage::new(10, "Draft 1"))
            .await
            .expect("send");
        assert_eq!(
            world.message(10, sent.message_id).and_then(|m| m.text),
            Some(String::from("Draft 1"))
        );

        let not_mod = client
            .execute(
                EditMessageText::new()
                    .chat_id(10)
                    .message_id(sent.message_id)
                    .text("Draft 1"),
            )
            .await
            .expect_err("identical edit must fail with message is not modified");
        assert!(not_mod.to_string().contains("message is not modified"));

        let _ = client
            .execute(
                EditMessageText::new()
                    .chat_id(10)
                    .message_id(sent.message_id)
                    .text("Draft 2"),
            )
            .await
            .expect("changed edit succeeds");
        assert_eq!(
            world.message(10, sent.message_id).and_then(|m| m.text),
            Some(String::from("Draft 2"))
        );

        // Delete message -> editing deleted message fails with `message to edit not found`!
        let _ = client
            .execute(DeleteMessage::new(10, sent.message_id))
            .await
            .expect("delete");
        let missing = client
            .execute(
                EditMessageText::new()
                    .chat_id(10)
                    .message_id(sent.message_id)
                    .text("Draft 3"),
            )
            .await
            .expect_err("editing deleted message must fail");
        assert!(missing.to_string().contains("message to edit not found"));

        // Multipart upload decoded back with exact bytes via `Calls::expect_call::<SendPhoto>()`.
        let payload_bytes = vec![0x89, b'P', b'N', b'G', 42];
        let _ = client
            .execute(
                SendPhoto::new(10, InputFile::bytes("snap.png", payload_bytes.clone()))
                    .caption("Check"),
            )
            .await
            .expect("upload");
        let decoded_photo: SendPhoto = calls.expect_call();
        assert_eq!(decoded_photo.caption.as_deref(), Some("Check"));
        match decoded_photo.photo {
            FileSource::Upload(file) => {
                assert_eq!(file.filename, "snap.png");
                assert_eq!(file.as_bytes(), Some(payload_bytes.as_slice()));
            }
            FileSource::Reference(_) => panic!("expected FileSource::Upload"),
        }
    });
}

#[test]
fn testing_conversation_album_typed_expect_call_and_run_stateful() {
    let report = conversation::<usize>()
        .send_album(
            "g1",
            [AlbumPhoto::new("p1").caption("Cap"), AlbumPhoto::from("p2")],
        )
        .expect_state(|count| *count == 2)
        .send_photos(3)
        .expect_state(|count| *count == 5)
        .send("status")
        .expect_call::<SendMessage>(|req| {
            assert_eq!(req.text, "Received 5 photos");
        })
        .run_stateful(
            |api| {
                let api2 = api.clone();
                let router = Router::<usize, String, _>::new()
                    .on(
                        photo(),
                        |_p: Photo, State(count): State<usize>| async move {
                            Ok(Change::Set(count + 1))
                        },
                    )
                    .on(match_text(), move |_t: Text, State(count): State<usize>| {
                        let api = api2.clone();
                        async move {
                            let _ = api
                                .execute(SendMessage::new(
                                    123_456_789,
                                    format!("Received {count} photos"),
                                ))
                                .await
                                .map_err(|e| e.to_string())?;
                            Ok(Change::Handled)
                        }
                    });
                Bot::new(api).plugin(router)
            },
            || 0_usize,
        );
    let sent: SendMessage = report.expect_call();
    assert_eq!(sent.text, "Received 5 photos");
}
