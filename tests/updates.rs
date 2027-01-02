//! Update normalization tests: all 29 update kinds, initiator vs session key vs reply target,
//! forum/DM/business propagation, UTF-16 commands, captions, and Bot API 10.5 callback modes.

use std::future::ready;
use std::ptr;

use relega::bot::{Bot, Change, ChatActor, Context, Outcome, Plugin, Program};
use relega::telegram::client::requests::{
    AnswerCallbackQuery, EditMessageCaption, EditMessageReplyMarkup, EditMessageText,
    SendChatAction, SendMediaGroup, SendMessage, SendPhoto,
};
use relega::telegram::client::{Album, Execute, InputFile};
use relega::telegram::model::{Message, Update};
use relega::telegram::router::{
    Caption, Command, Router, State, Text, caption, command, command_for, text, unknown,
};
use relega::telegram::session::{Sender, SessionKey, by_chat_and_sender};
use relega::telegram::update::{
    ChatTarget, EditTarget, Initiator, MessageBinding, MissingChatTarget, ReplyTarget, UpdateView,
    parse_command, slice_utf16,
};
use relega::telegram::update_info::{
    UPDATE_FIELDS, UPDATE_KIND_COUNT, UpdateEventError, UpdateKind,
};
use relega_testing::complete;
use relega_testing::mock::{self, bool_response, ok_response, routed_client};
use serde_json::{Value, from_value, json};

fn user(id: i64) -> Value {
    json!({"id": id, "first_name": "Ada", "is_bot": false})
}

fn fixture(name: &str) -> Value {
    let from = user(7);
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
            json!({"id": "cb1", "from": user(9), "chat_instance": "c", "message": msg})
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
        "pre_checkout_query" => json!({
            "id": "pcq1", "from": from, "currency": "EUR", "total_amount": 1, "invoice_payload": "a"
        }),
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
            "old_chat_member": {"status": "left", "user": user(9)},
            "new_chat_member": {"status": "member", "user": user(9)}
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
        "managed_bot" => json!({"user": from, "bot": user(9)}),
        "subscription" => json!({"user": from, "state": "active", "invoice_payload": "a"}),
        "stopped_message_generation" => json!({"chat": chat, "draft_id": 7}),
        other => panic!("unhandled update kind {other}; add explicit normalization coverage"),
    }
}

#[test]
fn all_29_update_variants_separate_initiator_session_key_and_reply_target() {
    assert_eq!(
        UPDATE_KIND_COUNT, 29,
        "a new Bot API update variant requires explicit normalization coverage"
    );
    assert_eq!(UPDATE_FIELDS.len(), UPDATE_KIND_COUNT);

    for &name in UPDATE_FIELDS {
        let mut payload = fixture(name);
        // An extra unknown field inside a known event object must never break decoding.
        payload["future_inner_field"] = json!({"nested": true});
        let update: Update = from_value(json!({"update_id": 101, (name): payload}))
            .unwrap_or_else(|e| panic!("failed decoding {name}: {e}"));
        let view = UpdateView::parse(&update).expect("valid known update");

        assert_eq!(view.update_id(), 101);
        assert_eq!(view.kind().expect("known kind").as_str(), name);
        assert_eq!(
            Some(view.session_key()),
            by_chat_and_sender(&update),
            "session key mismatch for {name}"
        );
        assert_variant_expectations(name, &view);
    }
}

fn assert_variant_expectations(name: &str, view: &UpdateView<'_>) {
    let reply = view.reply_target();
    let initiator = view.initiator();
    match name {
        "message" | "edited_message" | "guest_message" => {
            assert_eq!(initiator, Some(Initiator::User(7)), "{name}");
            assert_eq!(reply, ReplyTarget::Chat(ChatTarget::new(42)), "{name}");
            assert!(view.message_binding().is_some(), "{name}");
        }
        "channel_post" | "edited_channel_post" => {
            assert_eq!(initiator, Some(Initiator::Chat(42)), "{name}");
            assert_eq!(reply, ReplyTarget::Chat(ChatTarget::new(42)), "{name}");
            assert!(view.message_binding().is_some(), "{name}");
        }
        "business_connection" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert_eq!(reply, ReplyTarget::Chat(ChatTarget::new(42)));
            assert_eq!(reply.chat().expect("chat").business_connection_id, None);
        }
        "business_message" | "edited_business_message" => {
            assert_eq!(initiator, Some(Initiator::User(7)), "{name}");
            assert_eq!(
                reply,
                ReplyTarget::Chat(ChatTarget::new(42).business_connection_id("shop")),
                "{name}"
            );
        }
        "deleted_business_messages" => {
            assert_eq!(initiator, Some(Initiator::Chat(42)));
            assert_eq!(
                reply,
                ReplyTarget::Chat(ChatTarget::new(42).business_connection_id("shop"))
            );
        }
        "message_reaction" | "my_chat_member" | "chat_member" | "chat_join_request" => {
            assert_eq!(initiator, Some(Initiator::User(7)), "{name}");
            assert_eq!(reply, ReplyTarget::Chat(ChatTarget::new(42)), "{name}");
        }
        "message_reaction_count"
        | "chat_boost"
        | "removed_chat_boost"
        | "stopped_message_generation" => {
            assert_eq!(initiator, None, "{name}");
            assert_eq!(reply, ReplyTarget::Chat(ChatTarget::new(42)), "{name}");
        }
        "callback_query" => {
            assert_eq!(initiator, Some(Initiator::User(9)));
            assert_eq!(reply.chat(), Some(&ChatTarget::new(42)));
            assert_eq!(
                view.message_binding(),
                Some(MessageBinding::new(ChatTarget::new(42), 10))
            );
        }
        "widget_query" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert_eq!(reply.chat(), Some(&ChatTarget::new(42)));
            assert_eq!(
                view.message_binding(),
                Some(MessageBinding::new(ChatTarget::new(42), 10))
            );
        }
        "inline_query" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert!(reply.is_chatless());
            assert!(matches!(reply, ReplyTarget::InlineQuery { .. }));
        }
        "chosen_inline_result" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert!(reply.is_chatless());
            assert_eq!(view.edit_target(), Some(EditTarget::inline("im1")));
            assert_eq!(view.message_binding(), None);
        }
        "shared_widget_query" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert!(reply.is_chatless());
            assert!(matches!(reply, ReplyTarget::SharedWidgetQuery { .. }));
        }
        "shipping_query" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert!(reply.is_chatless());
            assert!(matches!(reply, ReplyTarget::ShippingQuery { .. }));
        }
        "pre_checkout_query" => {
            assert_eq!(initiator, Some(Initiator::User(7)));
            assert!(reply.is_chatless());
            assert!(matches!(reply, ReplyTarget::PreCheckoutQuery { .. }));
        }
        "purchased_paid_media" | "poll_answer" | "managed_bot" | "subscription" => {
            assert_eq!(initiator, Some(Initiator::User(7)), "{name}");
            assert_eq!(reply, ReplyTarget::None, "{name}");
            assert!(reply.is_chatless(), "{name}");
        }
        "poll" => {
            assert_eq!(initiator, None);
            assert_eq!(view.session_key(), SessionKey::Poll("p1".into()));
            assert_eq!(reply, ReplyTarget::None);
        }
        other => panic!("missing assertion for {other}"),
    }
}

#[test]
fn empty_ambiguous_and_unknown_updates_follow_contract() {
    let empty: Update = from_value(json!({"update_id": 1})).expect("empty");
    assert_eq!(
        UpdateView::parse(&empty).expect_err("empty must fail"),
        UpdateEventError::Empty
    );

    let unknown: Update =
        from_value(json!({"update_id": 2, "future_event": {"x": 7}})).expect("unknown");
    let view = UpdateView::parse(&unknown).expect("unknown view");
    assert_eq!(view.kind(), None);
    assert_eq!(view.initiator(), None);
    assert_eq!(view.session_key(), SessionKey::Unknown(2));
    assert_eq!(view.reply_target(), ReplyTarget::None);
    assert_eq!(view.raw().extra["future_event"]["x"], 7);

    let ambiguous: Update = from_value(json!({
        "update_id": 3,
        "message": fixture("message"),
        "poll": fixture("poll"),
    }))
    .expect("ambiguous");
    assert_eq!(
        UpdateView::parse(&ambiguous).expect_err("ambiguous must fail"),
        UpdateEventError::Multiple {
            first: UpdateKind::Message,
            second: UpdateKind::Poll,
        }
    );
}

#[test]
fn message_author_precedence_and_inaccessible_callback_messages() {
    let by_sender_chat: Update = from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 10, "date": 100,
            "chat": {"id": -100, "type": "supergroup"},
            "sender_chat": {"id": -50, "type": "channel"},
            "from": user(7)
        }
    }))
    .expect("sender_chat message");
    let view = UpdateView::parse(&by_sender_chat).expect("view");
    assert_eq!(view.initiator(), Some(Initiator::Chat(-50)));
    assert_eq!(view.session_key(), SessionKey::SenderChat(-100, -50));
    assert_eq!(view.chat_target(), Some(ChatTarget::new(-100)));

    let by_from: Update = from_value(json!({
        "update_id": 2,
        "message": {
            "message_id": 11, "date": 100,
            "chat": {"id": -100, "type": "supergroup"},
            "from": user(7)
        }
    }))
    .expect("from message");
    assert_eq!(
        UpdateView::parse(&by_from).expect("view").initiator(),
        Some(Initiator::User(7))
    );

    let by_chat: Update = from_value(json!({
        "update_id": 3,
        "channel_post": {
            "message_id": 12, "date": 100,
            "chat": {"id": -200, "type": "channel"}
        }
    }))
    .expect("channel post");
    assert_eq!(
        UpdateView::parse(&by_chat).expect("view").initiator(),
        Some(Initiator::Chat(-200))
    );

    // Callback on an inaccessible message still yields the chat and clicker author.
    let inaccessible_cb: Update = from_value(json!({
        "update_id": 4,
        "callback_query": {
            "id": "cb-old",
            "from": user(99),
            "chat_instance": "ci",
            "message": {"chat": {"id": -300, "type": "group"}, "message_id": 55, "date": 0}
        }
    }))
    .expect("inaccessible callback");
    let view = UpdateView::parse(&inaccessible_cb).expect("view");
    assert_eq!(view.initiator(), Some(Initiator::User(99)));
    assert_eq!(view.session_key(), SessionKey::ChatSender(-300, 99));
    assert_eq!(view.chat_target(), Some(ChatTarget::new(-300)));
    assert_eq!(
        view.message_binding(),
        Some(MessageBinding::new(ChatTarget::new(-300), 55))
    );
}

#[test]
fn forum_dm_and_business_targets_propagate_and_regular_reply_threads_do_not() {
    let regular_reply: Update = from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 20, "date": 100,
            "chat": {"id": -10, "type": "supergroup"},
            "from": user(1),
            "message_thread_id": 999
        }
    }))
    .expect("regular reply");
    let regular_target = UpdateView::parse(&regular_reply)
        .expect("view")
        .require_chat_target()
        .expect("chat target");
    assert_eq!(regular_target.message_thread_id, None);
    let send = SendMessage::to_target(&regular_target, "hi");
    assert_eq!(send.message_thread_id, None);

    // Forum topic + direct-messages topic + business connection propagation.
    let rich_msg: Update = from_value(json!({
        "update_id": 2,
        "business_message": {
            "message_id": 21, "date": 100,
            "chat": {"id": -20, "type": "supergroup"},
            "from": user(2),
            "is_topic_message": true,
            "message_thread_id": 77,
            "direct_messages_topic": {"topic_id": 88},
            "business_connection_id": "biz-1"
        }
    }))
    .expect("rich business message");
    let view = UpdateView::parse(&rich_msg).expect("view");
    assert_eq!(
        view.session_key(),
        SessionKey::Business {
            connection: "biz-1".into(),
            chat: -20,
            sender: Some(Sender::User(2)),
        }
    );
    let target = view.require_chat_target().expect("chat target");
    assert_eq!(target.message_thread_id, Some(77));
    assert_eq!(target.direct_messages_topic_id, Some(88));
    assert_eq!(target.business_connection_id.as_deref(), Some("biz-1"));

    // Verify propagation across SendMessage, SendPhoto, SendMediaGroup, SendChatAction,
    // and after round-tripping the target as a persisted background job payload.
    let serialized = serde_json::to_string(&target).expect("serialize target");
    let background_target: ChatTarget = serde_json::from_str(&serialized).expect("deserialize");
    assert_eq!(background_target, target);

    let msg_req = SendMessage::to_target(&background_target, "reminder");
    assert_eq!(msg_req.message_thread_id, Some(77));
    assert_eq!(msg_req.direct_messages_topic_id, Some(88));
    assert_eq!(msg_req.business_connection_id.as_deref(), Some("biz-1"));

    let photo_req = SendPhoto::to_target(&background_target, InputFile::id("photo-id"));
    assert_eq!(photo_req.message_thread_id, Some(77));
    assert_eq!(photo_req.direct_messages_topic_id, Some(88));
    assert_eq!(photo_req.business_connection_id.as_deref(), Some("biz-1"));

    let album = Album::new()
        .photo(InputFile::id("p1"))
        .photo(InputFile::id("p2"))
        .build()
        .expect("album");
    let album_req = SendMediaGroup::to_target(&background_target, album);
    assert_eq!(album_req.message_thread_id, Some(77));
    assert_eq!(album_req.direct_messages_topic_id, Some(88));
    assert_eq!(album_req.business_connection_id.as_deref(), Some("biz-1"));

    let action_req = SendChatAction::to_target(&background_target, "typing");
    assert_eq!(action_req.message_thread_id, Some(77));
    assert_eq!(action_req.business_connection_id.as_deref(), Some("biz-1"));

    // Callback from a forum business message carries the exact same topic/business target.
    let cb_in_forum: Update = from_value(json!({
        "update_id": 3,
        "callback_query": {
            "id": "cb-forum",
            "from": user(5),
            "chat_instance": "ci",
            "message": rich_msg.business_message
        }
    }))
    .expect("forum callback");
    let cb_view = UpdateView::parse(&cb_in_forum).expect("view");
    assert_eq!(cb_view.chat_target(), Some(target));
}

#[test]
fn bot_api_10_5_callback_modes_and_chatless_guard_stop_before_http() {
    let (client, calls) = routed_client([
        ("answerCallbackQuery", bool_response()),
        ("editMessageText", bool_response()),
        ("editMessageCaption", bool_response()),
        ("editMessageReplyMarkup", bool_response()),
        (
            "sendMessage",
            ok_response(json!({
                "message_id": 99, "date": 1,
                "chat": {"id": 7, "type": "private"},
                "text": "Ephemeral"
            })),
        ),
    ]);

    // Mode 1: inline-only callback (inline_message_id present, no message/chat).
    let inline_cb: Update = from_value(json!({
        "update_id": 10,
        "callback_query": {
            "id": "cb-inline",
            "from": user(7),
            "chat_instance": "ci-inline",
            "inline_message_id": "inline-msg-42",
            "data": "confirm:1"
        }
    }))
    .expect("inline callback");
    let view = UpdateView::parse(&inline_cb).expect("view");
    assert_eq!(view.initiator(), Some(Initiator::User(7)));
    assert_eq!(view.session_key(), SessionKey::User(7));
    assert!(view.reply_target().is_chatless());

    // Trying to send a private-chat text stops before HTTP with zero network calls.
    assert_eq!(
        SendMessage::try_reply(&view.reply_target(), "Private?"),
        Err(MissingChatTarget)
    );
    assert!(calls.is_empty(), "chatless send must not touch transport");

    // Confirmation bound to a specific (chat, message_id) rejects an inline-only callback.
    assert_eq!(view.message_binding(), None);

    // Answering the callback, editing the inline message, and 10.5 ephemeral callback send all succeed.
    let cb = view.reply_target();
    let cb_target = cb.callback().expect("callback target");
    assert_eq!(cb_target.inline_message_id(), Some("inline-msg-42"));
    complete(client.execute(AnswerCallbackQuery::for_target(cb_target).text("Done")))
        .expect("answer callback");
    let edit = cb_target.edit().expect("inline edit target");
    complete(client.execute(EditMessageText::for_target(edit, "Updated")))
        .expect("edit inline text");
    complete(client.execute(EditMessageCaption::for_target(edit).caption("Cap")))
        .expect("edit inline caption");
    complete(client.execute(EditMessageReplyMarkup::for_target(edit))).expect("edit inline markup");
    complete(client.execute(SendMessage::for_callback(
        &cb_target.callback_query_id,
        "Ephemeral",
    )))
    .expect("10.5 callback-only ephemeral send");

    let recorded = calls.snapshot();
    assert_eq!(recorded.len(), 5);
    assert_eq!(recorded[0].method, "answerCallbackQuery");
    assert_eq!(recorded[0].body["callback_query_id"], "cb-inline");
    assert_eq!(recorded[1].method, "editMessageText");
    assert_eq!(recorded[1].body["inline_message_id"], "inline-msg-42");
    assert!(recorded[1].body.get("chat_id").is_none());
    assert_eq!(recorded[4].method, "sendMessage");
    assert!(recorded[4].body.get("chat_id").is_none());
    assert_eq!(
        recorded[4].body["ephemeral_message_parameters"]["callback_query_id"],
        "cb-inline"
    );

    // Mode 2: chat message button carries an explicit binding and permits chat reply & edit.
    let chat_cb: Update = from_value(json!({
        "update_id": 11,
        "callback_query": {
            "id": "cb-chat",
            "from": user(7),
            "chat_instance": "ci-chat",
            "message": {
                "message_id": 55, "date": 100,
                "chat": {"id": -88, "type": "supergroup"},
                "from": user(1)
            },
            "data": "confirm:1"
        }
    }))
    .expect("chat callback");
    let view = UpdateView::parse(&chat_cb).expect("view");
    let binding = view.message_binding().expect("chat message binding");
    assert!(binding.matches_chat_message(-88, 55));
    assert!(!binding.matches_chat_message(-88, 56));
    let send = SendMessage::try_reply(&view.reply_target(), "Confirmed").expect("chat target");
    assert_eq!(send.chat_id, Some((-88).into()));
    let edit_req = EditMessageText::for_target(&view.edit_target().expect("edit"), "Cleared");
    assert_eq!(edit_req.chat_id, Some((-88).into()));
    assert_eq!(edit_req.message_id, Some(55));
    assert_eq!(edit_req.inline_message_id, None);
}

#[test]
fn utf16_command_parsing_and_caption_separation() {
    // Valid UTF-16 slices including multi-unit emoji.
    assert_eq!(slice_utf16("a🌊b", 0, 1), Some("a"));
    assert_eq!(slice_utf16("a🌊b", 1, 2), Some("🌊"));
    assert_eq!(slice_utf16("a🌊b", 3, 1), Some("b"));
    // Surrogate-pair split returns None cleanly.
    assert_eq!(slice_utf16("a🌊b", 1, 1), None);
    assert_eq!(slice_utf16("a🌊b", 2, 1), None);
    assert_eq!(slice_utf16("a🌊b", -1, 1), None);
    assert_eq!(slice_utf16("a🌊b", 0, 99), None);

    // Command after another entity, with mixed case, tabs, newlines, and emoji arguments.
    let msg: Message = from_value(json!({
        "message_id": 1, "date": 10, "chat": {"id": 20, "type": "private"},
        "text": "/LiMiT@My_Bot\t\n5 🌊",
        "entities": [
            {"type": "bold", "offset": 0, "length": 19},
            {"type": "bot_command", "offset": 0, "length": 13}
        ]
    }))
    .expect("message");
    let parsed = parse_command(&msg).expect("parsed command");
    assert_eq!(parsed.name, "LiMiT");
    assert_eq!(parsed.bot_username, Some("My_Bot"));
    assert_eq!(parsed.args, "5 🌊");
    assert_eq!(parsed.raw_args, "\t\n5 🌊");
    assert!(parsed.matches_name("limit"));
    assert!(parsed.matches_name("/LIMIT"));
    assert!(parsed.matches_bot(Some("my_bot")));
    assert!(parsed.matches_bot(Some("@MY_BOT")));
    assert!(!parsed.matches_bot(Some("other_bot")));
    assert!(!parsed.matches_bot(None));

    assert_eq!(
        command_for("limit", "my_bot").match_message(&msg),
        Some(Command {
            args: "5 🌊".into()
        })
    );
    assert_eq!(command_for("limit", "other_bot").match_message(&msg), None);
    assert_eq!(command("limit").match_message(&msg), None);

    // Invalid UTF-16 boundary splitting an emoji inside a bot_command entity fails cleanly.
    let bad_utf16: Message = from_value(json!({
        "message_id": 2, "date": 10, "chat": {"id": 20, "type": "private"},
        "text": "/🌊 arg",
        "entities": [{"type": "bot_command", "offset": 0, "length": 2}]
    }))
    .expect("bad utf16");
    assert_eq!(parse_command(&bad_utf16), None);
    assert_eq!(command("🌊").match_message(&bad_utf16), None);

    // Out-of-bounds entity length fails cleanly.
    let oob: Message = from_value(json!({
        "message_id": 3, "date": 10, "chat": {"id": 20, "type": "private"},
        "text": "/start",
        "entities": [{"type": "bot_command", "offset": 0, "length": 99}]
    }))
    .expect("oob");
    assert_eq!(parse_command(&oob), None);

    // Captions and caption_entities remain completely separate from text and commands.
    let captioned_photo: Update = from_value(json!({
        "update_id": 50,
        "message": {
            "message_id": 4, "date": 10, "chat": {"id": 20, "type": "private"},
            "from": user(1),
            "photo": [{"file_id": "f1", "file_unique_id": "u1", "width": 10, "height": 10}],
            "caption": "/start bold 🌊",
            "caption_entities": [
                {"type": "bot_command", "offset": 0, "length": 6},
                {"type": "bold", "offset": 7, "length": 4}
            ]
        }
    }))
    .expect("captioned photo");
    let view = UpdateView::parse(&captioned_photo).expect("view");
    assert!(view.text().is_none());
    assert!(view.command().is_none());
    let cap_view = view.caption().expect("caption view");
    assert_eq!(cap_view.text, "/start bold 🌊");
    assert_eq!(cap_view.entities.len(), 2);
    assert_eq!(cap_view.entities[1].kind, "bold");

    let msg_ref = view.message().expect("message");
    assert_eq!(text().match_message(msg_ref), None);
    assert_eq!(command("start").match_message(msg_ref), None);
    let matched_caption = caption().match_message(msg_ref).expect("caption matcher");
    assert_eq!(matched_caption.text, "/start bold 🌊");
    assert_eq!(matched_caption.entities.len(), 2);

    // Verify FromContext extraction of ReplyTarget and caption routing in a real Bot.
    let bot = Bot::new(()).plugin(
        Router::new()
            .on(caption, handle_caption)
            .on(text, handle_text),
    );
    let mut actor = ChatActor::new(None);
    assert_eq!(
        complete(actor.receive(&bot, &captioned_photo)),
        Ok(Outcome::Changed)
    );
    assert_eq!(actor.session().as_deref(), Some("20:/start bold 🌊"));
}

async fn handle_caption(cap: Caption, target: ReplyTarget) -> Result<Change<Option<String>>, ()> {
    let chat = target.chat().expect("chat target");
    Ok(Change::Set(Some(format!("{}:{}", chat.chat_id, cap.text))))
}

async fn handle_text(Text(t): Text) -> Result<Change<Option<String>>, ()> {
    Ok(Change::Set(Some(format!("text:{t}"))))
}

#[test]
fn raw_update_remains_accessible_to_low_level_plugins() {
    struct InspectRaw;

    impl Plugin<i64, (), ()> for InspectRaw {
        fn handle(
            &self,
            ctx: Context<'_, i64, ()>,
        ) -> impl Future<Output = Result<Change<i64>, ()>> {
            let view = UpdateView::parse(ctx.update).expect("valid");
            assert!(ptr::eq(view.raw(), ctx.update));
            ready(Ok(Change::Set(view.raw().update_id)))
        }
    }

    let bot = Bot::new(()).plugin(InspectRaw);
    let (client, _) = mock::message_client();
    let _ = client;
    let update: Update =
        from_value(json!({"update_id": 777, "future_event": {"x": 7}})).expect("future update");
    let mut actor = ChatActor::new(0);
    assert_eq!(complete(actor.receive(&bot, &update)), Ok(Outcome::Changed));
    assert_eq!(*actor.session(), 777);
}

#[test]
fn t05_unknown_update_variant_does_not_interrupt_subsequent_known_updates() {
    async fn on_ping(_: Command, State(count): State<u32>) -> Result<Change<u32>, ()> {
        Ok(Change::Set(count + 1))
    }

    async fn on_unknown(update: Update, State(count): State<u32>) -> Result<Change<u32>, ()> {
        assert!(update.extra.contains_key("future_bot_api_11_event"));
        Ok(Change::Set(count + 100))
    }

    let ping_1: Update = from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 1,
            "date": 100,
            "chat": {"id": 42, "type": "private"},
            "from": user(7),
            "text": "/ping",
            "entities": [{"type": "bot_command", "offset": 0, "length": 5}]
        }
    }))
    .expect("ping 1");
    let future_unknown: Update = from_value(json!({
        "update_id": 2,
        "future_bot_api_11_event": {
            "chat": {"id": 42, "type": "private"},
            "payload": {"flag": true}
        }
    }))
    .expect("future unknown update");
    let ping_2: Update = from_value(json!({
        "update_id": 3,
        "message": {
            "message_id": 2,
            "date": 101,
            "chat": {"id": 42, "type": "private"},
            "from": user(7),
            "text": "/ping",
            "entities": [{"type": "bot_command", "offset": 0, "length": 5}]
        }
    }))
    .expect("ping 2");

    // 1. Without an explicit `unknown()` handler, unknown variants pass safely and never
    // interrupt subsequent known updates on the same actor.
    let bot_default = Bot::new(()).plugin(Router::new().on(command("ping"), on_ping));
    let mut actor = ChatActor::new(0_u32);
    assert_eq!(
        complete(actor.receive(&bot_default, &ping_1)),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        complete(actor.receive(&bot_default, &future_unknown)),
        Ok(Outcome::Unmatched)
    );
    assert_eq!(
        complete(actor.receive(&bot_default, &ping_2)),
        Ok(Outcome::Changed)
    );
    assert_eq!(*actor.session(), 2);

    // 2. With an explicit `unknown()` handler, unknown variants route cleanly and the
    // following known update is still processed normally.
    let bot_with_unknown = Bot::new(()).plugin(
        Router::new()
            .on(command("ping"), on_ping)
            .on(unknown(), on_unknown),
    );
    let mut actor2 = ChatActor::new(0_u32);
    assert_eq!(
        complete(actor2.receive(&bot_with_unknown, &ping_1)),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        complete(actor2.receive(&bot_with_unknown, &future_unknown)),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        complete(actor2.receive(&bot_with_unknown, &ping_2)),
        Ok(Outcome::Changed)
    );
    assert_eq!(*actor2.session(), 102);
}
