//! Integration tests for Wave 3 & Wave 4 facade features:
//! - `relega::telegram::prelude::*` clash-free import ergonomics
//! - `UserExt`, `ChatExt`, `MessageExt` (`link`, `community_event`)
//! - `ChatMemberTransitions` (`JOIN | LEAVE | PROMOTED | DEMOTED | RESTRICTED | BANNED | UNBANNED`)
//! - `BusinessConnections`, `BusinessConnectionsPlugin`, `relega::telegram::business::{resolve, read_message, delete_messages}`

#![cfg(feature = "std")]

use pretty_assertions::assert_eq;
use relega::telegram::business::{delete_messages, read_message, resolve};
use relega::telegram::model::ChatMemberUpdated;
use relega::telegram::prelude::*;
use relega_testing::factory::{Factory, raw_update};
use relega_testing::{complete, conversation, mock};
use serde_json::{from_value, json};

#[test]
fn model_extensions_full_name_title_links_and_community_events() {
    let user: User = from_value(json!({
        "id": 7,
        "is_bot": false,
        "first_name": "Ada",
        "last_name": "Lovelace"
    }))
    .expect("user");
    assert_eq!(user.full_name(), "Ada Lovelace");
    assert_eq!(
        user.mention_html(),
        r#"<a href="tg://user?id=7">Ada Lovelace</a>"#
    );

    let public_msg: Message = from_value(json!({
        "message_id": 42,
        "date": 1_700_000_000,
        "chat": { "id": -1_001_234_567_890_i64, "type": "supergroup", "username": "rust_news", "title": "Rust News" },
        "is_topic_message": true,
        "message_thread_id": 9
    }))
    .expect("public topic msg");
    assert_eq!(public_msg.chat.title_or_name(), "Rust News");
    assert!(public_msg.chat.is_supergroup());
    assert_eq!(
        public_msg.link().as_deref(),
        Some("https://t.me/rust_news/9/42")
    );

    let private_supergroup_msg: Message = from_value(json!({
        "message_id": 55,
        "date": 1_700_000_000,
        "chat": { "id": -1_001_234_567_890_i64, "type": "supergroup", "title": "Private SG" }
    }))
    .expect("private sg msg");
    assert_eq!(
        private_supergroup_msg.link().as_deref(),
        Some("https://t.me/c/1234567890/55")
    );

    let dm_msg = Factory::default().message(1, "hi");
    assert!(dm_msg.chat.is_private());
    assert_eq!(dm_msg.link(), None);

    // Community events: ChatJoined vs ChatAdded vs ChatRemoved.
    let joined_msg: Message = from_value(json!({
        "message_id": 2,
        "date": 1_700_000_000,
        "from": { "id": 10, "is_bot": false, "first_name": "Bob" },
        "chat": { "id": -100, "type": "group", "title": "G" },
        "new_chat_members": [{ "id": 10, "is_bot": false, "first_name": "Bob" }]
    }))
    .expect("joined");
    assert!(matches!(
        joined_msg.community_event(),
        Some(CommunityEvent::ChatJoined { member }) if member.id == 10
    ));

    let added_msg: Message = from_value(json!({
        "message_id": 3,
        "date": 1_700_000_000,
        "from": { "id": 1, "is_bot": false, "first_name": "Admin" },
        "chat": { "id": -100, "type": "group", "title": "G" },
        "new_chat_members": [{ "id": 10, "is_bot": false, "first_name": "Bob" }]
    }))
    .expect("added");
    assert!(matches!(
        added_msg.community_event(),
        Some(CommunityEvent::ChatAdded { members }) if members.len() == 1
    ));

    let left_msg: Message = from_value(json!({
        "message_id": 4,
        "date": 1_700_000_000,
        "chat": { "id": -100, "type": "group", "title": "G" },
        "left_chat_member": { "id": 10, "is_bot": false, "first_name": "Bob" }
    }))
    .expect("left");
    assert!(matches!(
        left_msg.community_event(),
        Some(CommunityEvent::ChatRemoved { member }) if member.id == 10
    ));
}

#[test]
fn chat_member_transition_filter_matches_join_leave_and_promoted() {
    let join_update = raw_update(
        1,
        json!({
            "chat_member": {
                "chat": { "id": -100, "type": "supergroup", "title": "Team" },
                "from": { "id": 1, "is_bot": false, "first_name": "Owner" },
                "date": 1_700_000_000,
                "old_chat_member": { "status": "left", "user": { "id": 2, "is_bot": false, "first_name": "Eve" } },
                "new_chat_member": { "status": "member", "user": { "id": 2, "is_bot": false, "first_name": "Eve" } }
            }
        }),
    );
    let promote_update = raw_update(
        2,
        json!({
            "chat_member": {
                "chat": { "id": -100, "type": "supergroup", "title": "Team" },
                "from": { "id": 1, "is_bot": false, "first_name": "Owner" },
                "date": 1_700_000_001,
                "old_chat_member": { "status": "member", "user": { "id": 2, "is_bot": false, "first_name": "Eve" } },
                "new_chat_member": {
                    "status": "administrator",
                    "user": { "id": 2, "is_bot": false, "first_name": "Eve" },
                    "can_be_edited": true,
                    "is_anonymous": false,
                    "can_manage_chat": true,
                    "can_delete_messages": true,
                    "can_manage_video_chats": false,
                    "can_restrict_members": true,
                    "can_promote_members": false,
                    "can_change_info": false,
                    "can_invite_users": true,
                    "can_post_stories": false,
                    "can_edit_stories": false,
                    "can_delete_stories": false,
                    "can_send_welcome_messages": false
                }
            }
        }),
    );
    let leave_update = raw_update(
        3,
        json!({
            "chat_member": {
                "chat": { "id": -100, "type": "supergroup", "title": "Team" },
                "from": { "id": 2, "is_bot": false, "first_name": "Eve" },
                "date": 1_700_000_002,
                "old_chat_member": { "status": "member", "user": { "id": 2, "is_bot": false, "first_name": "Eve" } },
                "new_chat_member": { "status": "left", "user": { "id": 2, "is_bot": false, "first_name": "Eve" } }
            }
        }),
    );

    conversation::<usize>()
        .session_key(by_chat)
        .send_update(join_update)
        .expect_state(|n| *n == 1)
        .send_update(promote_update)
        .expect_state(|n| *n == 2)
        .send_update(leave_update)
        .expect_outcome(Outcome::Unmatched)
        .expect_state(|n| *n == 2)
        .run(
            |api| {
                let router =
                    Router::<usize, String, _>::new().on(
                        chat_member_transition(
                            ChatMemberTransitions::JOIN | ChatMemberTransitions::PROMOTED,
                        ),
                        |_: ChatMemberUpdated, State(n): State<usize>| async move {
                            Ok(Change::Set(n + 1))
                        },
                    );
                Bot::new(api).plugin(router)
            },
            || 0_usize,
        );
}

#[test]
fn business_connections_passive_cache_resolve_rights_and_actions() {
    let cache = BusinessConnections::new();
    let (client, calls) = mock::interactive_client();

    // 1. Passive plugin caches `business_connection` update and passes through.
    let conn_update = raw_update(
        1,
        json!({
            "business_connection": {
                "id": "bc_live_1",
                "user": { "id": 10, "is_bot": false, "first_name": "ShopOwner" },
                "user_chat_id": 10,
                "date": 1_700_000_000,
                "is_enabled": true,
                "rights": {
                    "can_reply": true,
                    "can_read_messages": true,
                    "can_delete_sent_messages": true
                }
            }
        }),
    );
    let _ = conversation::<()>()
        .session_key(by_user)
        .send_update(conn_update)
        .expect_outcome(Outcome::Unmatched)
        .run_with(
            &Bot::<(), String, ()>::new(()).plugin(BusinessConnectionsPlugin::new(cache.clone())),
            || (),
            &calls,
        );
    assert_eq!(cache.len(), 1);

    complete(async {
        // 2. Cached lookup makes ZERO API calls.
        let msg_cached = Factory::default().business_text(2, "bc_live_1", "Order?");
        let biz = resolve(&cache, &client, &msg_cached)
            .await
            .expect("resolve cached")
            .expect("business");
        assert!(biz.is_owner(10));
        assert!(biz.can_reply());
        assert!(biz.can_read_messages());
        assert!(biz.can_delete_sent_messages());
        assert!(!biz.can_delete_all_messages());
        assert!(calls.is_empty());

        // 3. Cache miss fetches via `getBusinessConnection` and populates cache.
        let msg_miss = Factory::default().business_text(3, "bc_remote_2", "Hi");
        let biz2 = resolve(&cache, &client, &msg_miss)
            .await
            .expect("resolve remote")
            .expect("business 2");
        assert_eq!(biz2.id(), "bc_remote_2");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls.snapshot()[0].method, "getBusinessConnection");

        // 4. Read and delete helpers execute properly.
        assert!(read_message(&client, &biz2, 42, 99).await.expect("read"));
        assert!(
            delete_messages(&client, &biz2, [99, 100])
                .await
                .expect("delete")
        );
        let methods: Vec<_> = calls.snapshot().iter().map(|c| c.method).collect();
        assert_eq!(
            methods,
            [
                "getBusinessConnection",
                "readBusinessMessage",
                "deleteBusinessMessages"
            ]
        );
    });
}
