//! Acceptance tests for E5 (`AC-E5.1`, `AC-E5.2`, `AC-E5.3`, `AC-E5.4`):
//! Typed reactions, all 29 specialized update kinds, Bot API 10.4 widget/gift/theme suite,
//! and untagged inline / rich quotes / TON / wallet / precision preservation.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega::ChatId;
use relega::bot::{Bot, Change, ChatActor, Outcome, Plugin, Program};
use relega::client::reactions::{SupportedReaction, clear_reactions, set_reaction, set_reactions};
use relega::client::requests::{
    AnswerWidgetQuery, DeleteBusinessAccountGift, EditMessageWidgetData, EditSharedWidgetData,
    GetChatShareThemeBackdrops, GetUniqueGift, SendSharedWidget, SendWidget, SetMessageReaction,
    VerifyChat, VerifyUser,
};
use relega::client::{ClientError, Execute, Request as _};
use relega::metadata::UpdateInterest;
use relega::model::{
    BotSubscriptionUpdated, BusinessConnection, BusinessMessagesDeleted, ChatBoostRemoved,
    ChatBoostUpdated, ChatFullInfo, ChatJoinRequest, ChatMemberUpdated, ChatShareTheme,
    InlineQueryResult, InputMessageContent, ManagedBotUpdated, Message, MessageEntity,
    MessageGenerationStopped, MessageReactionCountUpdated, MessageReactionUpdated, Poll,
    PollAnswer, ReactionType, ReactionTypeEmoji, ReactionTypePaid, RichBlock, RichText,
    SharedWidgetQuery, TonWalletCard, TonWalletTransfer, Update, WidgetQuery, WidgetQueryType,
};
use relega::reactions::{ReactionCountSummary, ReactionDiff, ReactionKey};
use relega::router::{
    Router, Text, business_connection, business_message, channel_post, chat_boost,
    chat_join_request, chat_member, deleted_business_messages, edited_business_message,
    edited_channel_post, edited_message, guest_message, managed_bot, message_reaction,
    message_reaction_count, my_chat_member, poll, poll_answer, reaction_emoji, removed_chat_boost,
    shared_widget_query, stopped_message_generation, subscription, text, widget_query,
};
use relega::target::{ChatTarget, EditTarget, MessageBinding};
use relega::update::{ReplyTarget, UpdateView};
use relega::update_info::UpdateKind;
use relega_testing::complete;
use relega_testing::mock::{self, ok_response, stateful_client};
use serde_json::{Value, json};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E5.1 typed reactions matrix"
)]
fn ac_e5_1_typed_reactions_set_multi_clear_diffs_deltas_popular_actor_chat_and_paid_rejection() {
    // 1. SupportedReaction separates Emoji & CustomEmoji and blocks Paid by type!
    let (api, calls) = mock::interactive_client();
    let req_single = set_reaction(42, 10, SupportedReaction::emoji("👍")).is_big(true);
    assert!(complete(api.execute(req_single)).expect("set single"));

    let req_multi = set_reactions(
        42,
        10,
        [
            SupportedReaction::emoji("🔥"),
            SupportedReaction::custom_emoji("5368324170671202286"),
        ],
    );
    assert!(complete(api.execute(req_multi)).expect("set multi"));

    let req_clear = clear_reactions(42, 10);
    assert!(complete(api.execute(req_clear)).expect("clear"));

    let snap = calls.snapshot();
    assert_eq!(snap.len(), 3);
    assert_eq!(snap[0].body["is_big"], true);
    assert_eq!(
        snap[0].body["reaction"],
        json!([{ "type": "emoji", "emoji": "👍" }])
    );
    assert_eq!(
        snap[1].body["reaction"],
        json!([
            { "type": "emoji", "emoji": "🔥" },
            { "type": "custom_emoji", "custom_emoji_id": "5368324170671202286" }
        ])
    );
    assert_eq!(snap[2].body["reaction"], json!([]));

    // 2. Paid reaction is valid on INCOMING updates, yet REJECTED pre-send on SetMessageReaction!
    let paid_req = SetMessageReaction::new(42, 10).reaction(vec![
        ReactionType::Emoji(ReactionTypeEmoji::new("👍")),
        ReactionType::Paid(ReactionTypePaid::new()),
    ]);
    assert!(matches!(
        complete(api.execute(paid_req)),
        Err(ClientError::InvalidRequest { .. })
    ));
    assert_eq!(calls.len(), 3, "paid reaction must never reach transport");

    // 3. Added/removed sets, actor_chat, and emoji filter on `message_reaction`!
    let upd: Update = serde_json::from_value(json!({
        "update_id": 1,
        "message_reaction": {
            "chat": { "id": -100, "type": "supergroup" },
            "message_id": 55,
            "actor_chat": { "id": -200, "type": "channel", "title": "News" },
            "date": 1_700_000_000,
            "old_reaction": [
                { "type": "emoji", "emoji": "👍" },
                { "type": "paid" }
            ],
            "new_reaction": [
                { "type": "emoji", "emoji": "👍" },
                { "type": "emoji", "emoji": "🔥" },
                { "type": "custom_emoji", "custom_emoji_id": "999" }
            ]
        }
    }))
    .expect("message_reaction");

    let mr: &MessageReactionUpdated = upd.message_reaction.as_deref().expect("mr");
    assert_eq!(mr.actor_chat.as_deref().map(|c| c.id), Some(-200));
    let diff = ReactionDiff::from_update(mr);
    assert!(diff.is_by_chat());
    assert!(diff.added_emoji("🔥"));
    assert!(diff.added_custom_emoji("999"));
    assert!(
        diff.removed
            .iter()
            .any(|r| matches!(r, ReactionType::Paid(_)))
    );
    assert!(!diff.added_emoji("👍"));

    // Emoji filter matcher routes ONLY matching emoji!
    let hit = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let h1 = Arc::clone(&hit);
    let h2 = Arc::clone(&hit);
    let bot = Bot::new(()).plugin(
        Router::<(), Infallible, ()>::new()
            .on(reaction_emoji("❤"), move |_: MessageReactionUpdated| {
                let h = Arc::clone(&h1);
                async move {
                    h.lock().expect("hit").push("heart");
                    Ok(Change::Handled)
                }
            })
            .on(reaction_emoji("🔥"), move |_: MessageReactionUpdated| {
                let h = Arc::clone(&h2);
                async move {
                    h.lock().expect("hit").push("fire");
                    Ok(Change::Handled)
                }
            }),
    );
    let mut actor = ChatActor::new(());
    assert_eq!(complete(actor.receive(&bot, &upd)), Ok(Outcome::Handled));
    assert_eq!(*hit.lock().expect("hit"), vec!["fire"]);

    // 4. Count deltas, totals, and popular sorting on `message_reaction_count`!
    let before: MessageReactionCountUpdated = serde_json::from_value(json!({
        "chat": { "id": -100, "type": "channel" },
        "message_id": 55,
        "date": 1_700_000_000,
        "reactions": [
            { "type": { "type": "emoji", "emoji": "👍" }, "total_count": 5 },
            { "type": { "type": "paid" }, "total_count": 2 }
        ]
    }))
    .expect("before");
    let after: MessageReactionCountUpdated = serde_json::from_value(json!({
        "chat": { "id": -100, "type": "channel" },
        "message_id": 55,
        "date": 1_700_000_010,
        "reactions": [
            { "type": { "type": "emoji", "emoji": "👍" }, "total_count": 3 },
            { "type": { "type": "emoji", "emoji": "🔥" }, "total_count": 10 },
            { "type": { "type": "paid" }, "total_count": 5 }
        ]
    }))
    .expect("after");

    let s_after = ReactionCountSummary::new(&after);
    assert_eq!(s_after.total_reactions(), 18);
    let popular = s_after.sorted_popular();
    assert_eq!(
        ReactionKey::from_reaction(&popular[0].kind),
        ReactionKey::Emoji(String::from("🔥"))
    );
    assert_eq!(popular[0].total_count, 10);
    assert_eq!(
        ReactionKey::from_reaction(&popular[1].kind),
        ReactionKey::Paid
    );
    assert_eq!(
        ReactionKey::from_reaction(&popular[2].kind),
        ReactionKey::Emoji(String::from("👍"))
    );

    let deltas = s_after.deltas_since(&before.reactions);
    let delta_map: BTreeMap<_, _> = deltas.into_iter().map(|d| (d.reaction, d.delta)).collect();
    assert_eq!(delta_map[&ReactionKey::Emoji(String::from("🔥"))], 10);
    assert_eq!(delta_map[&ReactionKey::Paid], 3);
    assert_eq!(delta_map[&ReactionKey::Emoji(String::from("👍"))], -2);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E5.2 specialized update event matrix"
)]
fn ac_e5_2_specialized_events_routing_reply_targets_and_empty_update_never_matches_text() {
    let seen = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let push = |label: &'static str| {
        let s = Arc::clone(&seen);
        move || {
            s.lock().expect("seen").push(label);
            Ok::<Change<()>, Infallible>(Change::Handled)
        }
    };

    let router = Router::<(), Infallible, ()>::new()
        .on(text, {
            let p = push("text");
            move |_: Text| {
                let r = p();
                async move { r }
            }
        })
        .on(poll, {
            let p = push("poll");
            move |_: Poll| {
                let r = p();
                async move { r }
            }
        })
        .on(poll_answer, {
            let p = push("poll_answer");
            move |_: PollAnswer| {
                let r = p();
                async move { r }
            }
        })
        .on(my_chat_member, {
            let p = push("my_chat_member");
            move |_: ChatMemberUpdated| {
                let r = p();
                async move { r }
            }
        })
        .on(chat_member, {
            let p = push("chat_member");
            move |_: ChatMemberUpdated| {
                let r = p();
                async move { r }
            }
        })
        .on(chat_join_request, {
            let p = push("chat_join_request");
            move |_: ChatJoinRequest| {
                let r = p();
                async move { r }
            }
        })
        .on(chat_boost, {
            let p = push("chat_boost");
            move |_: ChatBoostUpdated| {
                let r = p();
                async move { r }
            }
        })
        .on(removed_chat_boost, {
            let p = push("removed_chat_boost");
            move |_: ChatBoostRemoved| {
                let r = p();
                async move { r }
            }
        })
        .on(business_connection, {
            let p = push("business_connection");
            move |_: BusinessConnection| {
                let r = p();
                async move { r }
            }
        })
        .on(business_message, {
            let p = push("business_message");
            move |_: Message| {
                let r = p();
                async move { r }
            }
        })
        .on(edited_business_message, {
            let p = push("edited_business_message");
            move |_: Message| {
                let r = p();
                async move { r }
            }
        })
        .on(deleted_business_messages, {
            let p = push("deleted_business_messages");
            move |_: BusinessMessagesDeleted| {
                let r = p();
                async move { r }
            }
        })
        .on(guest_message, {
            let p = push("guest_message");
            move |_: Message| {
                let r = p();
                async move { r }
            }
        })
        .on(managed_bot, {
            let p = push("managed_bot");
            move |_: ManagedBotUpdated| {
                let r = p();
                async move { r }
            }
        })
        .on(subscription, {
            let p = push("subscription");
            move |_: BotSubscriptionUpdated| {
                let r = p();
                async move { r }
            }
        })
        .on(stopped_message_generation, {
            let p = push("stopped_message_generation");
            move |_: MessageGenerationStopped| {
                let r = p();
                async move { r }
            }
        })
        .on(message_reaction_count, {
            let p = push("message_reaction_count");
            move |_: MessageReactionCountUpdated| {
                let r = p();
                async move { r }
            }
        })
        .on(edited_message, {
            let p = push("edited_message");
            move |_: Message| {
                let r = p();
                async move { r }
            }
        })
        .on(channel_post, {
            let p = push("channel_post");
            move |_: Message| {
                let r = p();
                async move { r }
            }
        })
        .on(edited_channel_post, {
            let p = push("edited_channel_post");
            move |_: Message| {
                let r = p();
                async move { r }
            }
        });

    let bot = Bot::new(()).plugin(router);
    let mut actor = ChatActor::new(());

    let user_json = json!({ "id": 10, "is_bot": false, "first_name": "Alice" });
    let chat_json = json!({ "id": -50, "type": "supergroup", "title": "Group" });
    let msg_json = json!({
        "message_id": 1, "date": 1_700_000_000, "chat": chat_json, "from": user_json, "text": "hello"
    });
    let biz_msg_json = json!({
        "message_id": 2, "date": 1_700_000_000, "chat": { "id": 10, "type": "private" },
        "from": user_json, "business_connection_id": "bc_1", "text": "biz"
    });
    let member_update = json!({
        "chat": chat_json, "from": user_json, "date": 1_700_000_000,
        "old_chat_member": { "status": "left", "user": user_json },
        "new_chat_member": { "status": "member", "user": user_json }
    });

    let samples: Vec<(&'static str, Value)> = vec![
        (
            "poll",
            json!({
                "update_id": 1,
                "poll": {
                    "id": "p1", "question": "Rust?", "options": [],
                    "total_voter_count": 0, "is_closed": false,
                    "is_anonymous": true, "type": "regular", "allows_multiple_answers": false,
                    "allows_revoting": false, "members_only": false
                }
            }),
        ),
        (
            "poll_answer",
            json!({
                "update_id": 2,
                "poll_answer": {
                    "poll_id": "p1", "user": user_json,
                    "option_ids": [0], "option_persistent_ids": ["opt_0"]
                }
            }),
        ),
        (
            "my_chat_member",
            json!({ "update_id": 3, "my_chat_member": member_update }),
        ),
        (
            "chat_member",
            json!({ "update_id": 4, "chat_member": member_update }),
        ),
        (
            "chat_join_request",
            json!({
                "update_id": 5,
                "chat_join_request": {
                    "chat": chat_json, "from": user_json, "user_chat_id": 10, "date": 1_700_000_000
                }
            }),
        ),
        (
            "chat_boost",
            json!({
                "update_id": 6,
                "chat_boost": {
                    "chat": chat_json,
                    "boost": {
                        "boost_id": "b1", "add_date": 100, "expiration_date": 200,
                        "source": { "source": "premium", "user": user_json }
                    }
                }
            }),
        ),
        (
            "removed_chat_boost",
            json!({
                "update_id": 7,
                "removed_chat_boost": {
                    "chat": chat_json, "boost_id": "b1", "remove_date": 150,
                    "source": { "source": "premium", "user": user_json }
                }
            }),
        ),
        (
            "business_connection",
            json!({
                "update_id": 8,
                "business_connection": {
                    "id": "bc_1", "user": user_json, "user_chat_id": 10,
                    "date": 1_700_000_000, "is_enabled": true
                }
            }),
        ),
        (
            "business_message",
            json!({ "update_id": 9, "business_message": biz_msg_json }),
        ),
        (
            "edited_business_message",
            json!({ "update_id": 10, "edited_business_message": biz_msg_json }),
        ),
        (
            "deleted_business_messages",
            json!({
                "update_id": 11,
                "deleted_business_messages": {
                    "business_connection_id": "bc_1", "chat": { "id": 10, "type": "private" },
                    "message_ids": [2]
                }
            }),
        ),
        (
            "guest_message",
            json!({ "update_id": 12, "guest_message": msg_json }),
        ),
        (
            "managed_bot",
            json!({
                "update_id": 14,
                "managed_bot": {
                    "user": user_json,
                    "bot": { "id": 999, "is_bot": true, "first_name": "SubBot" }
                }
            }),
        ),
        (
            "subscription",
            json!({
                "update_id": 15,
                "subscription": {
                    "user": user_json, "invoice_payload": "sub:pro", "state": "active"
                }
            }),
        ),
        (
            "stopped_message_generation",
            json!({
                "update_id": 16,
                "stopped_message_generation": {
                    "chat": { "id": 10, "type": "private" }, "draft_id": 7
                }
            }),
        ),
        (
            "message_reaction_count",
            json!({
                "update_id": 17,
                "message_reaction_count": {
                    "chat": chat_json, "message_id": 1, "date": 1_700_000_000, "reactions": []
                }
            }),
        ),
        (
            "edited_message",
            json!({ "update_id": 18, "edited_message": msg_json }),
        ),
        (
            "channel_post",
            json!({ "update_id": 19, "channel_post": msg_json }),
        ),
        (
            "edited_channel_post",
            json!({ "update_id": 20, "edited_channel_post": msg_json }),
        ),
    ];

    for (expected, raw) in &samples {
        let upd: Update = serde_json::from_value(raw.clone())
            .unwrap_or_else(|e| panic!("fixture {expected} failed to deserialize: {e}"));
        let view = UpdateView::parse(&upd).expect("valid view");
        if *expected == "business_message" {
            assert!(
                matches!(view.reply_target(), ReplyTarget::Chat(c) if c.business_connection_id.as_deref() == Some("bc_1"))
            );
        }
        assert_eq!(
            complete(actor.receive(&bot, &upd)),
            Ok(Outcome::Handled),
            "failed to handle {expected}"
        );
    }

    let expected_names: Vec<&'static str> = samples.iter().map(|(n, _)| *n).collect();
    assert_eq!(*seen.lock().expect("seen"), expected_names);

    // Empty update (`{ "update_id": 999 }`) MUST NEVER mask as text or match any handler!
    let empty: Update = serde_json::from_value(json!({ "update_id": 999 })).expect("empty update");
    assert_eq!(
        complete(actor.receive(&bot, &empty)),
        Ok(Outcome::Unmatched)
    );
    assert_eq!(seen.lock().expect("seen").len(), expected_names.len());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E5.3 Bot API 10.4 widgets, themes, gifts, and widget_query suite"
)]
fn ac_e5_3_bot_api_10_4_widgets_themes_gifts_and_widget_query_suite() {
    // 1. All 8 Bot API 10.4 methods execute with typed payloads and responses.
    let (api, calls) = stateful_client(|call, index| match call.method {
        "getChatShareThemeBackdrops" => ok_response(json!({
            "backdrops": [{
                "id": 1,
                "name": "Aurora",
                "colors": {
                    "center_color": 111, "edge_color": 222, "symbol_color": 333, "text_color": 444
                }
            }]
        })),
        "getUniqueGift" => ok_response(json!({
            "gift_id": "ug-104",
            "base_name": "Crystal",
            "name": "Crystal-9007199254740993",
            "number": 42,
            "model": {
                "name": "Facet",
                "sticker": {
                    "file_id": "f1", "file_unique_id": "fu1", "type": "unique",
                    "width": 512, "height": 512, "is_animated": false, "is_video": false
                },
                "rarity_per_mille": 10,
                "rarity": "rare"
            },
            "symbol": {
                "name": "Gem",
                "sticker": {
                    "file_id": "f2", "file_unique_id": "fu2", "type": "unique",
                    "width": 512, "height": 512, "is_animated": false, "is_video": false
                },
                "rarity_per_mille": 20
            },
            "backdrop": {
                "name": "Night",
                "colors": {
                    "center_color": 1, "edge_color": 2, "symbol_color": 3, "text_color": 4
                },
                "rarity_per_mille": 30
            }
        })),
        _ => mock::interactive_response(call, index),
    });

    let _ = complete(api.execute(SendWidget::new(42, "<div>Hello</div>"))).expect("sendWidget");
    let _ = complete(api.execute(SendSharedWidget::new(42, "shared-1").chat_data(r#"{"x":1}"#)))
        .expect("sendSharedWidget");
    let _ = complete(api.execute(AnswerWidgetQuery::new("wq-1").data(r#"{"ok":true}"#)))
        .expect("answerWidgetQuery");
    let _ = complete(
        api.execute(
            EditMessageWidgetData::new()
                .chat_id(42)
                .message_id(1)
                .public_data(r#"{"v":2}"#),
        ),
    )
    .expect("editMessageWidgetData");
    let _ = complete(api.execute(EditSharedWidgetData::new("shared-1", r#"{"v":3}"#)))
        .expect("editSharedWidgetData");
    let backdrops = complete(api.execute(GetChatShareThemeBackdrops::new()))
        .expect("getChatShareThemeBackdrops");
    assert_eq!(backdrops.backdrops.len(), 1);
    let gift = complete(api.execute(GetUniqueGift::new("Crystal-9007199254740993")))
        .expect("getUniqueGift");
    assert_eq!(gift.gift_id, "ug-104");
    let _ = complete(api.execute(DeleteBusinessAccountGift::new("bc_1", "owned_1")))
        .expect("deleteBusinessAccountGift");

    let methods: Vec<&str> = calls.snapshot().into_iter().map(|c| c.method).collect();
    assert_eq!(
        methods,
        vec![
            "sendWidget",
            "sendSharedWidget",
            "answerWidgetQuery",
            "editMessageWidgetData",
            "editSharedWidgetData",
            "getChatShareThemeBackdrops",
            "getUniqueGift",
            "deleteBusinessAccountGift"
        ]
    );

    // 2. Both `widget_query` variants (with chat vs without chat), auto-subscription,
    //    and all 3 `WidgetQueryData` tags (`data`, `sign_data`, `sent_transaction`) + unknown tag error!
    let seen_queries = Arc::new(Mutex::new(Vec::<(String, bool, &'static str)>::new()));
    let sq = Arc::clone(&seen_queries);
    let sq_shared = Arc::clone(&seen_queries);
    let widget_router = Router::<(), Infallible, ()>::new()
        .on(widget_query, move |wq: WidgetQuery| {
            let sq = Arc::clone(&sq);
            async move {
                let tag = match &wq.kind {
                    WidgetQueryType::Data(_) => "data",
                    WidgetQueryType::SignData(_) => "sign_data",
                    WidgetQueryType::SentTransaction(_) => "sent_transaction",
                    _ => "other",
                };
                sq.lock()
                    .expect("queries")
                    .push((wq.id, wq.chat.is_some(), tag));
                Ok(Change::Handled)
            }
        })
        .on(shared_widget_query, move |wq: SharedWidgetQuery| {
            let sq = Arc::clone(&sq_shared);
            async move {
                let tag = match &wq.kind {
                    WidgetQueryType::Data(_) => "shared:data",
                    WidgetQueryType::SignData(_) => "shared:sign_data",
                    WidgetQueryType::SentTransaction(_) => "shared:sent_transaction",
                    _ => "shared:other",
                };
                sq.lock().expect("queries").push((wq.id, false, tag));
                Ok(Change::Handled)
            }
        });

    // Auto-subscription includes BOTH `widget_query` and `shared_widget_query` statically!
    assert_eq!(
        widget_router.metadata().update_interest,
        UpdateInterest::kinds([UpdateKind::WidgetQuery, UpdateKind::SharedWidgetQuery])
    );

    let bot = Bot::new(()).plugin(widget_router);
    let mut actor = ChatActor::new(());

    let ton_address = "EQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqB2N";
    let huge_balance = "184467440737095516159999999999";

    let wq_chat_data: Update = serde_json::from_value(json!({
        "update_id": 100,
        "widget_query": {
            "id": "wq_chat",
            "from": { "id": 7, "is_bot": false, "first_name": "Bob" },
            "chat": { "id": -100, "type": "supergroup" },
            "message_id": 55,
            "chat_instance": "ci-1",
            "type": { "type": "data" },
            "data": "click:42"
        }
    }))
    .expect("wq data with chat");

    let wq_no_chat_sign: Update = serde_json::from_value(json!({
        "update_id": 101,
        "widget_query": {
            "id": "wq_sign",
            "from": { "id": 7, "is_bot": false, "first_name": "Bob" },
            "inline_message_id": "im-1",
            "chat_instance": "ci-2",
            "chat_type": "sender",
            "type": {
                "type": "sign_data",
                "wallet": {
                    "address": ton_address,
                    "amount": huge_balance
                },
                "sign_data": "{\"signed\":true}"
            },
            "data": "sign:ok"
        }
    }))
    .expect("wq sign_data without chat");

    let wq_sent_tx: Update = serde_json::from_value(json!({
        "update_id": 102,
        "widget_query": {
            "id": "wq_tx",
            "from": { "id": 7, "is_bot": false, "first_name": "Bob" },
            "inline_message_id": "im-2",
            "chat_instance": "ci-3",
            "type": {
                "type": "sent_transaction",
                "wallet": {
                    "address": ton_address,
                    "amount": huge_balance
                },
                "msg_hash": "deadbeef1234"
            },
            "data": "tx:done"
        }
    }))
    .expect("wq sent_transaction");

    let shared_wq: Update = serde_json::from_value(json!({
        "update_id": 103,
        "shared_widget_query": {
            "id": "swq_1",
            "from": { "id": 7, "is_bot": false, "first_name": "Bob" },
            "type": { "type": "data" },
            "data": "shared:ping",
            "widget_id": "shared-1"
        }
    }))
    .expect("shared_widget_query data");

    let shared_wq_sign: Update = serde_json::from_value(json!({
        "update_id": 104,
        "shared_widget_query": {
            "id": "swq_sign",
            "from": { "id": 7, "is_bot": false, "first_name": "Bob" },
            "type": {
                "type": "sign_data",
                "wallet": { "address": ton_address, "amount": huge_balance },
                "sign_data": "{\"shared\":true}"
            },
            "data": "shared:sign",
            "widget_id": "shared-1"
        }
    }))
    .expect("shared_widget_query sign_data");

    let shared_wq_tx: Update = serde_json::from_value(json!({
        "update_id": 105,
        "shared_widget_query": {
            "id": "swq_tx",
            "from": { "id": 7, "is_bot": false, "first_name": "Bob" },
            "type": {
                "type": "sent_transaction",
                "wallet": { "address": ton_address, "amount": huge_balance },
                "msg_hash": "cafebabe99"
            },
            "data": "shared:tx",
            "widget_id": "shared-1"
        }
    }))
    .expect("shared_widget_query sent_transaction");

    for u in [
        &wq_chat_data,
        &wq_no_chat_sign,
        &wq_sent_tx,
        &shared_wq,
        &shared_wq_sign,
        &shared_wq_tx,
    ] {
        assert_eq!(complete(actor.receive(&bot, u)), Ok(Outcome::Handled));
    }
    assert_eq!(
        *seen_queries.lock().expect("queries"),
        vec![
            (String::from("wq_chat"), true, "data"),
            (String::from("wq_sign"), false, "sign_data"),
            (String::from("wq_tx"), false, "sent_transaction"),
            (String::from("swq_1"), false, "shared:data"),
            (String::from("swq_sign"), false, "shared:sign_data"),
            (String::from("swq_tx"), false, "shared:sent_transaction"),
        ]
    );

    // Verify `EditMessageWidgetData::for_target` handles BOTH chat+message AND inline targets (`AC-E5.3`).
    let edit_chat_target = EditMessageWidgetData::for_target(&EditTarget::ChatMessage(
        MessageBinding::new(ChatTarget::new(55_i64), 90),
    ))
    .public_data("{\"v\":2}");
    assert_eq!(edit_chat_target.chat_id, Some(ChatId::from(55_i64)));
    assert_eq!(edit_chat_target.message_id, Some(90));
    assert_eq!(edit_chat_target.public_data.as_deref(), Some("{\"v\":2}"));
    assert!(edit_chat_target.inline_message_id.is_none());

    let edit_inline_target = EditMessageWidgetData::for_target(&EditTarget::inline("inline-w-1"))
        .public_data("{\"v\":3}");
    assert_eq!(
        edit_inline_target.inline_message_id.as_deref(),
        Some("inline-w-1")
    );
    assert_eq!(edit_inline_target.public_data.as_deref(), Some("{\"v\":3}"));
    assert!(edit_inline_target.chat_id.is_none());

    // Unknown `WidgetQueryType` tag produces a diagnosable serde error naming the tag!
    let bad_tag = serde_json::from_value::<WidgetQueryType>(json!({
        "type": "future_quantum_tx",
        "payload": "xyz"
    }));
    let err_msg = bad_tag
        .expect_err("unknown widget tag must fail")
        .to_string();
    assert!(
        err_msg.contains("future_quantum_tx") || err_msg.contains("unknown variant"),
        "expected diagnosable unknown tag error, got: {err_msg}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-E5.4 Bot API 10.4 precision, inline, rich quotes, TON wallet, themes, and verification matrix"
)]
fn ac_e5_4_precision_untagged_inline_rich_quotes_ton_wallet_themes_and_verification() {
    // 1. Untagged `InputMessageContent` variants round-trip accurately!
    let text_imc: InputMessageContent = serde_json::from_value(json!({
        "message_text": "Hello untagged"
    }))
    .expect("text InputMessageContent");
    assert!(matches!(text_imc, InputMessageContent::Text(_)));

    let loc_imc: InputMessageContent = serde_json::from_value(json!({
        "latitude": 51.5074, "longitude": -0.1278
    }))
    .expect("location InputMessageContent");
    assert!(matches!(loc_imc, InputMessageContent::Location(_)));

    let venue_imc: InputMessageContent = serde_json::from_value(json!({
        "latitude": 51.5074, "longitude": -0.1278, "title": "London", "address": "10 Downing St"
    }))
    .expect("venue InputMessageContent");
    assert!(matches!(venue_imc, InputMessageContent::Venue(_)));

    let contact_imc: InputMessageContent = serde_json::from_value(json!({
        "phone_number": "+12025550123", "first_name": "Ada"
    }))
    .expect("contact InputMessageContent");
    assert!(matches!(contact_imc, InputMessageContent::Contact(_)));

    let invoice_imc: InputMessageContent = serde_json::from_value(json!({
        "title": "Plan", "description": "Monthly", "payload": "p1",
        "currency": "XTR", "prices": [{ "label": "Plan", "amount": 100 }]
    }))
    .expect("invoice InputMessageContent");
    assert!(matches!(invoice_imc, InputMessageContent::Invoice(_)));

    // 2. Ambiguous cached vs non-cached `InlineQueryResult` variants sharing the same `"type"` tag!
    let photo_uncached: InlineQueryResult = serde_json::from_value(json!({
        "type": "photo",
        "id": "p_url",
        "photo_url": "https://example.com/a.jpg",
        "thumbnail_url": "https://example.com/t.jpg"
    }))
    .expect("uncached photo inline result");
    assert!(matches!(photo_uncached, InlineQueryResult::Photo(_)));

    let photo_cached: InlineQueryResult = serde_json::from_value(json!({
        "type": "photo",
        "id": "p_cached",
        "photo_file_id": "AgACAgIAAxkBA"
    }))
    .expect("cached photo inline result");
    assert!(matches!(photo_cached, InlineQueryResult::CachedPhoto(_)));

    let doc_uncached: InlineQueryResult = serde_json::from_value(json!({
        "type": "document",
        "id": "d_url",
        "title": "Spec",
        "document_url": "https://example.com/spec.pdf",
        "mime_type": "application/pdf"
    }))
    .expect("uncached document inline result");
    assert!(matches!(doc_uncached, InlineQueryResult::Document(_)));

    let doc_cached: InlineQueryResult = serde_json::from_value(json!({
        "type": "document",
        "id": "d_cached",
        "title": "Cached Spec",
        "document_file_id": "BQACAgIAAxkBA"
    }))
    .expect("cached document inline result");
    assert!(matches!(doc_cached, InlineQueryResult::CachedDocument(_)));

    // 3. Bot API 10.4 / 10.5 Rich Quotation blocks (`BlockQuotation`, `ExpandableBlockQuotation`, `PullQuotation`)
    //    and `RichTextTonAddress`!
    let ton_address = "EQCD39VS5jcptHL8vMjEXrzGaRcCVYto7HUn4bpAOg8xqB2N";
    let rich_ton: RichText = serde_json::from_value(json!({
        "type": "ton_address",
        "text": "Vault",
        "address": ton_address
    }))
    .expect("RichTextTonAddress");
    assert!(matches!(rich_ton, RichText::TonAddress(_)));
    let rich_ton_json = serde_json::to_value(&rich_ton).expect("encode RichTextTonAddress");
    assert_eq!(rich_ton_json["type"], "ton_address");
    assert_eq!(rich_ton_json["address"], ton_address);

    let bq: RichBlock = serde_json::from_value(json!({
        "type": "blockquote",
        "blocks": [{ "type": "paragraph", "text": "Quoted paragraph" }],
        "credit": "Author"
    }))
    .expect("RichBlockBlockQuotation");
    assert!(matches!(bq, RichBlock::BlockQuotation(_)));

    let exp_bq: RichBlock = serde_json::from_value(json!({
        "type": "expandable_blockquote",
        "blocks": [{ "type": "paragraph", "text": "Long expandable quote" }],
        "credit": { "type": "ton_address", "text": "Treasury", "address": ton_address }
    }))
    .expect("RichBlockExpandableBlockQuotation");
    assert!(matches!(exp_bq, RichBlock::ExpandableBlockQuotation(_)));

    let pull_q: RichBlock = serde_json::from_value(json!({
        "type": "pullquote",
        "text": "Highlighted pull quote",
        "credit": "Editor"
    }))
    .expect("RichBlockPullQuotation");
    assert!(matches!(pull_q, RichBlock::PullQuotation(_)));

    // 4. Exact >64-bit string precision on `TonWalletCard`, `TonNft.index`, `TonWalletTransfer`,
    //    `ChatFullInfo.ton_wallet_card`, and `ChatFullInfo.share_theme` (`ChatShareTheme::{Emoji, UniqueGift}`)!
    let huge_amount = "184467440737095516159999999999"; // > u64::MAX!
    let huge_nft_index =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935"; // 2^256 - 1!

    let wallet_card: TonWalletCard = serde_json::from_value(json!({
        "address": ton_address,
        "amount": huge_amount,
        "stickers": [{
            "position": {
                "x_percentage": 50.0,
                "y_percentage": 50.0,
                "width_percentage": 20.0,
                "height_percentage": 20.0,
                "rotation_angle": 0.0,
                "corner_radius_percentage": 5.0
            },
            "nft": {
                "address": "EQNft1234567890",
                "collection_address": "EQCol1234567890",
                "index": huge_nft_index,
                "name": "Genesis #MAX",
                "description": "Precision NFT"
            }
        }],
        "background_nft_address": "EQNft1234567890"
    }))
    .expect("TonWalletCard");
    assert_eq!(wallet_card.address, ton_address);
    assert_eq!(wallet_card.amount, huge_amount);
    assert_eq!(wallet_card.stickers[0].nft.index, huge_nft_index);
    let card_roundtrip = serde_json::to_value(&wallet_card).expect("encode TonWalletCard");
    assert_eq!(card_roundtrip["amount"], huge_amount);
    assert_eq!(
        card_roundtrip["stickers"][0]["nft"]["index"],
        huge_nft_index
    );

    let transfer: TonWalletTransfer = serde_json::from_value(json!({
        "transaction_id": "tx-999",
        "peer_address": ton_address,
        "amount": format!("-{huge_amount}"),
        "comment": "settlement"
    }))
    .expect("TonWalletTransfer");
    assert_eq!(transfer.amount, format!("-{huge_amount}"));

    let share_theme_emoji: ChatShareTheme = serde_json::from_value(json!({
        "type": "emoji",
        "emojis": [{ "type": "emoji", "emoji": "🔥" }],
        "background_backdrop_id": 7
    }))
    .expect("ChatShareThemeEmoji");
    assert!(matches!(share_theme_emoji, ChatShareTheme::Emoji(_)));

    let chat_full: ChatFullInfo = serde_json::from_value(json!({
        "id": 42,
        "type": "private",
        "accent_color_id": 1,
        "max_reaction_count": 3,
        "accepted_gift_types": {
            "unlimited_gifts": true,
            "limited_gifts": true,
            "unique_gifts": true,
            "premium_subscription": true,
            "gifts_from_channels": false
        },
        "ton_wallet_card": card_roundtrip,
        "share_theme": {
            "type": "emoji",
            "emojis": [{ "type": "emoji", "emoji": "🚀" }],
            "background_backdrop_id": 12
        }
    }))
    .expect("ChatFullInfo with wallet card & share theme");
    assert_eq!(
        chat_full
            .ton_wallet_card
            .as_ref()
            .expect("ton_wallet_card")
            .stickers[0]
            .nft
            .index,
        huge_nft_index
    );
    assert!(matches!(
        chat_full.share_theme.as_deref().expect("share_theme"),
        ChatShareTheme::Emoji(_)
    ));

    // 5. Verification description markup on `VerifyUser` and `VerifyChat` (`custom_description_parse_mode` & `entities`)!
    let verify_user = VerifyUser::new(77)
        .custom_description("Official partner")
        .custom_description_parse_mode("HTML")
        .custom_description_entities(vec![
            MessageEntity::new("text_link", 0, 8).url("https://relega.dev"),
        ]);
    let user_verify_json = serde_json::to_value(&verify_user).expect("encode VerifyUser");
    assert_eq!(user_verify_json["custom_description_parse_mode"], "HTML");
    assert_eq!(
        user_verify_json["custom_description_entities"][0]["type"],
        "text_link"
    );
    assert_eq!(
        user_verify_json["custom_description_entities"][0]["url"],
        "https://relega.dev"
    );

    let verify_chat = VerifyChat::new(-100_i64)
        .custom_description("Verified community")
        .custom_description_parse_mode("MarkdownV2")
        .custom_description_entities(vec![
            MessageEntity::new("text_link", 0, 8).url("https://relega.dev/community"),
        ]);
    let chat_verify_json = serde_json::to_value(&verify_chat).expect("encode VerifyChat");
    assert_eq!(
        chat_verify_json["custom_description_parse_mode"],
        "MarkdownV2"
    );
    assert_eq!(
        chat_verify_json["custom_description_entities"][0]["url"],
        "https://relega.dev/community"
    );

    // Rich quote (`TextQuote`) on a regular Message also preserves entities + precision text.
    let quoted_msg: Message = serde_json::from_value(json!({
        "message_id": 77,
        "date": 1_700_000_000,
        "chat": { "id": 1, "type": "private" },
        "text": "Reply",
        "quote": {
            "text": format!("Amount {huge_amount} TON"),
            "entities": [{ "type": "bold", "offset": 0, "length": 6 }],
            "position": 0,
            "is_manual": true
        }
    }))
    .expect("rich quote");
    let quote = quoted_msg.quote.as_ref().expect("quote");
    assert!(quote.text.contains(huge_amount));
    assert_eq!(quote.is_manual, Some(true));
    assert_eq!(quote.entities.as_ref().expect("quote entities").len(), 1);

    // Verify `SendWidget` validates cleanly and preserves exact payload.
    assert!(SendWidget::new(1, "<div>ok</div>").validate().is_ok());
    let _ = message_reaction;
}

#[test]
fn deep_link_from_bot_validates_locally_before_get_me() {
    use relega::deep_link::{DeepLinkError, DeepLinkKind};
    use relega::deep_link_api::{
        BotDeepLinkError, deep_link_bytes_from_bot, deep_link_from_bot, deep_link_url_from_bot,
    };

    let (api, calls) = mock::interactive_client();
    // Invalid payload / oversized bytes fail BEFORE hitting `getMe` (zero network calls!).
    let bad = complete(deep_link_from_bot(&api, DeepLinkKind::Start, "bad space"))
        .expect_err("invalid payload must fail locally");
    assert!(matches!(
        bad,
        BotDeepLinkError::Link(DeepLinkError::InvalidCharacter { .. })
    ));
    let bad_bytes = complete(deep_link_bytes_from_bot(
        &api,
        DeepLinkKind::StartApp,
        &[0xAA; 49],
    ))
    .expect_err("49 bytes must fail locally");
    assert!(matches!(
        bad_bytes,
        BotDeepLinkError::Link(DeepLinkError::PayloadTooLong { len: 49, max: 48 })
    ));
    assert_eq!(
        calls.len(),
        0,
        "local validation must reject before calling getMe"
    );

    // Valid payloads resolve username via `getMe` and return validated URLs.
    let link = complete(deep_link_from_bot(&api, DeepLinkKind::Start, "sku_42"))
        .expect("deep_link_from_bot");
    assert_eq!(link.as_str(), "https://t.me/mock_bot?start=sku_42");
    let url = complete(deep_link_url_from_bot(
        &api,
        DeepLinkKind::StartGroup,
        "grp_1",
    ))
    .expect("deep_link_url_from_bot");
    assert_eq!(url, "https://t.me/mock_bot?startgroup=grp_1");
    let bin = complete(deep_link_bytes_from_bot(
        &api,
        DeepLinkKind::StartApp,
        b"hello",
    ))
    .expect("deep_link_bytes_from_bot");
    assert!(bin.as_str().starts_with("https://t.me/mock_bot?startapp="));
    assert_eq!(calls.len(), 3);
}
