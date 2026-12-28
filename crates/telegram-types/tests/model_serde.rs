//! Integration tests for generated Bot API 10.5 models, union codecs, and spec tables.

use std::mem::size_of;

use pretty_assertions::assert_eq;
use serde_json::{Value, from_value, json, to_value};

use relega_telegram_types::method_info::{
    BOT_API_VERSION, METHOD_COUNT, METHODS, is_idempotent, is_method, lookup_idempotent,
};
use relega_telegram_types::model::{
    BotFullInfo, ChatMember, InlineQueryResult, InputMedia, InputMediaPhoto, InputMessageContent,
    InputRichBlock, InputRichBlockExpandableBlockQuotation, InputRichBlockParagraph,
    InputRichBlockPhoto, InputRichMessageMedia, InputRichMessageMediaItem,
    MaybeInaccessibleMessage, Message, MessageOrigin, RichBlock, RichBlockExpandableBlockQuotation,
    RichBlockParagraph, RichText, Update, User, WriteAccessAllowed,
};
use relega_telegram_types::update_info::{
    UPDATE_FIELDS, UPDATE_KIND_COUNT, UpdateKind, is_update_field, update_field_type,
};
use relega_telegram_types::{ChatId, TaggedVariant};

#[test]
fn method_info_table_matches_spec_invariants() {
    assert_eq!(BOT_API_VERSION, "Bot API 10.5");
    assert_eq!(METHOD_COUNT, METHODS.len());
    assert_eq!(METHOD_COUNT, 194);
    assert!(METHODS.windows(2).all(|pair| pair[0] < pair[1]));

    assert_eq!(lookup_idempotent("getUpdates"), Some(true));
    assert_eq!(lookup_idempotent("sendChatAction"), Some(true));
    assert_eq!(lookup_idempotent("setMySettings"), Some(true));
    assert_eq!(lookup_idempotent("sendMessage"), Some(false));
    assert_eq!(lookup_idempotent("answerWebAppQuery"), Some(false));
    assert_eq!(lookup_idempotent("answerGuestQuery"), Some(false));
    assert_eq!(lookup_idempotent("answerCallbackQuery"), Some(true));
    assert_eq!(lookup_idempotent("doesNotExist"), None);

    assert!(is_method("sendWidget"));
    assert!(is_method("sendSharedWidget"));
    assert!(is_method("setMySettings"));
    assert!(!is_method("doesNotExist"));
    assert!(!is_idempotent("doesNotExist"));
}

#[test]
fn update_info_table_covers_bot_api_10_4_fields() {
    assert_eq!(UPDATE_KIND_COUNT, UPDATE_FIELDS.len());
    for &field in UPDATE_FIELDS {
        assert!(is_update_field(field), "missing update field {field}");
        let kind = UpdateKind::from_field_name(field).expect("known field");
        assert_eq!(kind.as_str(), field);
        assert_eq!(kind.to_string(), field);
        assert!(
            update_field_type(field).is_some(),
            "missing type for {field}"
        );
    }
    assert_eq!(update_field_type("message"), Some("Message"));
    assert_eq!(update_field_type("widget_query"), Some("WidgetQuery"));
    assert_eq!(
        update_field_type("shared_widget_query"),
        Some("SharedWidgetQuery")
    );
    assert_eq!(
        update_field_type("stopped_message_generation"),
        Some("MessageGenerationStopped")
    );
    assert!(!is_update_field("update_id"));
    assert_eq!(update_field_type("unknown_update_kind"), None);
}

#[test]
fn tagged_unions_round_trip_without_duplicate_tags_and_reject_unknown_tags() {
    let raw_member = json!({
        "status": "creator",
        "user": {
            "id": 42,
            "is_bot": false,
            "first_name": "Alice"
        },
        "is_anonymous": false,
        "custom_title": "Founder"
    });
    let member: ChatMember = from_value(raw_member.clone()).expect("valid ChatMemberOwner");
    assert!(matches!(member, ChatMember::Owner(_)));
    assert_eq!(to_value(&member).expect("serialize member"), raw_member);

    let unknown_member = json!({
        "status": "future_status",
        "user": { "id": 1, "is_bot": false, "first_name": "Bob" }
    });
    assert!(from_value::<ChatMember>(unknown_member).is_err());

    let raw_origin = json!({
        "type": "hidden_user",
        "date": 1_700_000_000,
        "sender_user_name": "Anonymous"
    });
    let origin: MessageOrigin = from_value(raw_origin.clone()).expect("valid MessageOrigin");
    assert!(matches!(origin, MessageOrigin::HiddenUser(_)));
    assert_eq!(to_value(&origin).expect("serialize origin"), raw_origin);
}

#[test]
fn standalone_tagged_struct_field_preserves_wire_type_tag() {
    assert_eq!(InputMediaPhoto::TAG_KEY, "type");
    assert_eq!(InputMediaPhoto::TAG_VALUE, "photo");

    let block_json = json!({
        "type": "photo",
        "photo": {
            "type": "photo",
            "media": "file_id_123",
            "has_spoiler": true
        }
    });
    let block: InputRichBlock = from_value(block_json.clone()).expect("valid InputRichBlockPhoto");
    let InputRichBlock::Photo(photo_block) = &block else {
        panic!("expected InputRichBlock::Photo, got {block:?}");
    };
    assert_eq!(photo_block.photo.media, "file_id_123");
    assert_eq!(photo_block.photo.has_spoiler, Some(true));
    assert_eq!(to_value(&block).expect("serialize block"), block_json);

    // Wrong inner tag must fail cleanly instead of silently accepting invalid payloads.
    let bad_inner = json!({
        "photo": {
            "type": "video",
            "media": "file_id_123"
        }
    });
    assert!(from_value::<InputRichBlockPhoto>(bad_inner).is_err());

    // Same InputMediaPhoto also works cleanly inside InputMedia and InputRichMessageMedia.
    let media_json = json!({
        "type": "photo",
        "media": "https://example.com/cat.jpg"
    });
    let media: InputMedia = from_value(media_json.clone()).expect("valid InputMedia::Photo");
    assert_eq!(to_value(&media).expect("serialize media"), media_json);

    let rich_media_json = json!({
        "id": "hero",
        "media": {
            "type": "voice_note",
            "media": "voice_file_1",
            "duration": 7
        }
    });
    let rich_media: InputRichMessageMedia =
        from_value(rich_media_json.clone()).expect("valid InputRichMessageMedia");
    assert!(matches!(
        rich_media.media,
        InputRichMessageMediaItem::VoiceNote(_)
    ));
    assert_eq!(
        to_value(&rich_media).expect("serialize rich media"),
        rich_media_json
    );
}

#[test]
fn maybe_inaccessible_message_dispatches_on_date_zero() {
    let inaccessible_json = json!({
        "chat": { "id": 100, "type": "private" },
        "message_id": 5,
        "date": 0
    });
    let msg: MaybeInaccessibleMessage =
        from_value(inaccessible_json.clone()).expect("inaccessible message");
    assert!(matches!(msg, MaybeInaccessibleMessage::Inaccessible(_)));
    assert_eq!(
        to_value(&msg).expect("serialize inaccessible"),
        inaccessible_json
    );

    let accessible_json = json!({
        "chat": { "id": 100, "type": "private" },
        "message_id": 6,
        "date": 1_730_000_000,
        "text": "hello"
    });
    let msg: MaybeInaccessibleMessage =
        from_value(accessible_json.clone()).expect("accessible message");
    assert!(matches!(msg, MaybeInaccessibleMessage::Message(_)));
    assert_eq!(
        to_value(&msg).expect("serialize accessible"),
        accessible_json
    );
}

#[test]
fn rich_text_handles_plain_group_and_nested_tagged_nodes() {
    let raw = json!([
        "Hello ",
        { "type": "bold", "text": { "type": "italic", "text": "world" } },
        "!"
    ]);
    let rich: RichText = from_value(raw.clone()).expect("valid RichText");
    let RichText::Group(items) = &rich else {
        panic!("expected RichText::Group, got {rich:?}");
    };
    assert_eq!(items.len(), 3);
    assert_eq!(to_value(&rich).expect("serialize RichText"), raw);

    let bad = json!({ "type": "unknown_node", "text": "x" });
    assert!(from_value::<RichText>(bad).is_err());
}

#[test]
fn inline_query_result_distinguishes_cached_and_url_pairs() {
    let cached = json!({
        "type": "photo",
        "id": "1",
        "photo_file_id": "AgACAgIAAxk"
    });
    let parsed_cached: InlineQueryResult =
        from_value(cached.clone()).expect("cached photo inline result");
    assert!(matches!(parsed_cached, InlineQueryResult::CachedPhoto(_)));
    assert_eq!(
        to_value(&parsed_cached).expect("serialize cached photo"),
        cached
    );

    let uncached = json!({
        "type": "photo",
        "id": "2",
        "photo_url": "https://example.com/a.jpg",
        "thumbnail_url": "https://example.com/thumb.jpg"
    });
    let parsed_url: InlineQueryResult =
        from_value(uncached.clone()).expect("url photo inline result");
    assert!(matches!(parsed_url, InlineQueryResult::Photo(_)));
    assert_eq!(
        to_value(&parsed_url).expect("serialize url photo"),
        uncached
    );

    let unknown = json!({ "type": "hologram", "id": "3" });
    assert!(from_value::<InlineQueryResult>(unknown).is_err());
}

#[test]
fn input_message_content_dispatches_by_shape_without_tag() {
    let text = json!({ "message_text": "hi" });
    let parsed_text: InputMessageContent = from_value(text.clone()).expect("text content");
    assert!(matches!(parsed_text, InputMessageContent::Text(_)));
    assert_eq!(to_value(&parsed_text).expect("serialize text"), text);

    let venue = json!({
        "latitude": 52.52,
        "longitude": 13.405,
        "title": "Berlin",
        "address": "Alexanderplatz"
    });
    let parsed_venue: InputMessageContent = from_value(venue.clone()).expect("venue content");
    assert!(matches!(parsed_venue, InputMessageContent::Venue(_)));
    assert_eq!(to_value(&parsed_venue).expect("serialize venue"), venue);

    let location = json!({ "latitude": 52.52, "longitude": 13.405 });
    let parsed_loc: InputMessageContent = from_value(location.clone()).expect("location content");
    assert!(matches!(parsed_loc, InputMessageContent::Location(_)));
    assert_eq!(to_value(&parsed_loc).expect("serialize location"), location);

    assert!(from_value::<InputMessageContent>(json!({})).is_err());
}

#[test]
fn recursive_update_message_and_chat_id_round_trip() {
    let update_json = json!({
        "update_id": 999,
        "message": {
            "message_id": 10,
            "date": 1_730_000_001,
            "chat": { "id": -100_123_456, "type": "supergroup", "title": "Rust" },
            "text": "replying",
            "reply_to_message": {
                "message_id": 9,
                "date": 1_730_000_000,
                "chat": { "id": -100_123_456, "type": "supergroup", "title": "Rust" },
                "text": "original"
            }
        }
    });
    let update: Update = from_value(update_json.clone()).expect("valid nested update");
    let msg: &Message = update.message.as_deref().expect("message present");
    let replied = msg.reply_to_message.as_deref().expect("reply present");
    assert_eq!(replied.text.as_deref(), Some("original"));
    assert_eq!(to_value(&update).expect("serialize update"), update_json);

    // Keep core envelope types compact so async futures and debug stacks stay small.
    assert!(
        size_of::<Update>() <= 512,
        "Update grew too large: {} bytes",
        size_of::<Update>()
    );
    assert!(
        size_of::<Message>() <= 1536,
        "Message grew too large: {} bytes",
        size_of::<Message>()
    );

    let numeric: ChatId = from_value(Value::from(12345_i64)).expect("numeric chat id");
    assert_eq!(numeric, ChatId::Id(12345));
    let handle: ChatId = from_value(Value::from("@relega_bot")).expect("username chat id");
    assert_eq!(handle, ChatId::Username("@relega_bot".to_owned()));
}

#[test]
fn bot_api_10_5_bot_full_info_and_write_access_round_trip() {
    let bot_json = json!({
        "id": 77,
        "is_bot": true,
        "first_name": "Relega",
        "username": "relega_bot",
        "active_usernames": ["relega_bot", "relega_alt"],
        "can_join_groups": true,
        "can_read_all_group_messages": false,
        "supports_guest_queries": false,
        "supports_inline_queries": true,
        "inline_query_placeholder": "Search...",
        "needs_inline_query_location": false,
        "can_connect_to_business": true,
        "has_main_web_app": false,
        "has_topics_enabled": true,
        "allows_users_to_create_topics": false,
        "has_topic_sidebar": true,
        "can_manage_bots": false,
        "supports_join_request_queries": false
    });
    let info: BotFullInfo = from_value(bot_json.clone()).expect("BotFullInfo");
    assert_eq!(
        info.active_usernames.as_deref(),
        Some(&["relega_bot".to_owned(), "relega_alt".to_owned()][..])
    );
    assert!(info.has_topic_sidebar);
    assert_eq!(to_value(&info).expect("serialize BotFullInfo"), bot_json);

    // Legacy 10.4 getMe fixture (minimal User without BotFullInfo fields) produces migration hint.
    let legacy_get_me = json!({"id": 77, "is_bot": true, "first_name": "Relega"});
    let err = from_value::<BotFullInfo>(legacy_get_me)
        .expect_err("legacy User fixture must not decode as BotFullInfo")
        .to_string();
    assert!(
        err.contains("Bot API 10.5") && err.contains("BotFullInfo"),
        "expected migration guidance, got: {err}"
    );

    // Legacy 10.4 User JSON with removed getMe fields still deserializes cleanly into 10.5 User.
    let legacy_user = json!({
        "id": 42,
        "is_bot": true,
        "first_name": "OldBot",
        "can_join_groups": true,
        "has_topics_enabled": false
    });
    let user: User = from_value(legacy_user).expect("10.4 User remains readable in 10.5");
    assert_eq!(user.id, 42);
    assert_eq!(user.first_name, "OldBot");

    let access_json = json!({
        "inviter": {
            "id": 1001,
            "is_bot": false,
            "first_name": "Owner"
        }
    });
    let access: WriteAccessAllowed =
        from_value(access_json.clone()).expect("WriteAccessAllowed.inviter");
    assert_eq!(access.inviter.as_ref().map(|u| u.id), Some(1001));
    assert_eq!(to_value(&access).expect("serialize access"), access_json);
}

#[test]
fn bot_api_10_5_expandable_block_quotations_round_trip_and_diagnose_legacy_10_4() {
    let incoming_quote = json!({
        "type": "expandable_blockquote",
        "blocks": [{"type": "paragraph", "text": "Inside quote"}],
        "credit": "Author"
    });
    let block: RichBlock =
        from_value(incoming_quote.clone()).expect("RichBlock::ExpandableBlockQuotation");
    let RichBlock::ExpandableBlockQuotation(quote) = &block else {
        panic!("expected ExpandableBlockQuotation, got {block:?}");
    };
    assert_eq!(
        quote.blocks,
        vec![RichBlock::Paragraph(Box::new(RichBlockParagraph {
            text: RichText::Plain("Inside quote".to_owned()),
        }))]
    );
    assert_eq!(to_value(&block).expect("serialize quote"), incoming_quote);

    let input_quote =
        InputRichBlockExpandableBlockQuotation::new(vec![InputRichBlock::Paragraph(Box::new(
            InputRichBlockParagraph::new(RichText::Plain("Nested".to_owned())),
        ))]);
    let wrapped = InputRichBlock::ExpandableBlockQuotation(Box::new(input_quote));
    assert_eq!(
        to_value(&wrapped).expect("serialize input quote"),
        json!({
            "type": "expandable_blockquote",
            "blocks": [{"type": "paragraph", "text": "Nested"}]
        })
    );

    // Legacy 10.4 expandable block quotation with `text` instead of `blocks` gives migration hint.
    let legacy_quote = json!({"type": "expandable_blockquote", "text": "Old format"});
    for err in [
        from_value::<RichBlock>(legacy_quote.clone())
            .expect_err("legacy RichBlock quote must fail")
            .to_string(),
        from_value::<RichBlockExpandableBlockQuotation>(legacy_quote.clone())
            .expect_err("legacy RichBlockExpandableBlockQuotation must fail")
            .to_string(),
        from_value::<InputRichBlock>(legacy_quote.clone())
            .expect_err("legacy InputRichBlock quote must fail")
            .to_string(),
        from_value::<InputRichBlockExpandableBlockQuotation>(legacy_quote)
            .expect_err("legacy InputRichBlockExpandableBlockQuotation must fail")
            .to_string(),
    ] {
        assert!(
            err.contains("Bot API 10.5") && err.contains("blocks") && err.contains("text"),
            "expected migration guidance, got: {err}"
        );
    }
}

#[test]
fn streaming_tagged_deserializers_handle_out_of_order_json_keys() {
    // Tag key appears LAST on the wire (exercises ReplayingMapAccess prefix buffering).
    let member_raw = br#"{"user":{"id":7,"is_bot":false,"first_name":"Bob"},"is_anonymous":true,"status":"creator"}"#;
    let member: ChatMember = serde_json::from_slice(member_raw).expect("tag-last ChatMember");
    assert!(matches!(member, ChatMember::Owner(ref o) if o.user.id == 7 && o.is_anonymous));

    // InlineQueryResult unique tag last + InputMessageContent with `message_text` last.
    let article_raw = br#"{"id":"a1","title":"Tea","input_message_content":{"parse_mode":"HTML","message_text":"<b>Tea</b>"},"type":"article"}"#;
    let article: InlineQueryResult =
        serde_json::from_slice(article_raw).expect("tag-last InlineQueryResult::Article");
    assert!(matches!(article, InlineQueryResult::Article(ref a) if a.id == "a1"));

    // InlineQueryResult paired tag where `photo_file_id` precedes `type`.
    let cached_raw = br#"{"photo_file_id":"AgAC","id":"p1","type":"photo"}"#;
    let cached: InlineQueryResult =
        serde_json::from_slice(cached_raw).expect("file_id-before-type CachedPhoto");
    assert!(matches!(cached, InlineQueryResult::CachedPhoto(ref p) if p.photo_file_id == "AgAC"));

    // Standalone tagged field where `type` appears last.
    let photo_block_raw =
        br#"{"photo":{"media":"fid","has_spoiler":true,"type":"photo"},"type":"photo"}"#;
    let block: InputRichBlock =
        serde_json::from_slice(photo_block_raw).expect("tag-last InputRichBlock::Photo");
    assert!(matches!(block, InputRichBlock::Photo(ref p) if p.photo.media == "fid"));

    // MaybeInaccessibleMessage with `date: 0` appearing last.
    let inacc_raw = br#"{"chat":{"id":1,"type":"private"},"message_id":9,"date":0}"#;
    let inacc: MaybeInaccessibleMessage =
        serde_json::from_slice(inacc_raw).expect("date-last InaccessibleMessage");
    assert!(matches!(inacc, MaybeInaccessibleMessage::Inaccessible(_)));
}
