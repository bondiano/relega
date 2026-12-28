//! Realistic Bot API 10.5 JSON and typed `Update` fixtures for codecs and bot scenarios.

use relega_telegram_types::model::Update;
use serde_json::{Value, json};

/// Build a Bot API 10.5 `getMe` result payload matching [`relega_telegram_types::model::BotFullInfo`].
#[must_use]
pub fn bot_full_info_json(bot_id: i64, username: &str) -> Value {
    json!({
        "id": bot_id,
        "first_name": "RelegaBenchBot",
        "username": username,
        "is_bot": true,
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
    })
}

/// Build a raw JSON text or command `Update` for `chat_id` and `user_id`.
#[must_use]
pub fn text_update_json(
    update_id: i64,
    chat_id: i64,
    user_id: i64,
    chat_type: &str,
    text: &str,
) -> Value {
    let mut message = json!({
        "message_id": update_id,
        "date": 1_766_900_000_i64,
        "chat": {
            "id": chat_id,
            "type": chat_type,
            "first_name": "BenchUser"
        },
        "from": {
            "id": user_id,
            "is_bot": false,
            "first_name": "BenchUser",
            "username": format!("user_{user_id}"),
            "language_code": "ru"
        },
        "text": text
    });

    if text.starts_with('/')
        && let Some(token) = text.split_whitespace().next()
        && token.len() > 1
    {
        message["entities"] = json!([{
            "type": "bot_command",
            "offset": 0,
            "length": token.encode_utf16().count()
        }]);
    }

    json!({
        "update_id": update_id,
        "message": message
    })
}

/// Build a rich `Update` carrying reply context, multiple entities, and a forwarded origin.
#[must_use]
pub fn rich_message_update_json(update_id: i64, chat_id: i64, user_id: i64) -> Value {
    let body = "/order sku_42 3 https://example.com/item?id=42 #urgent @bench_support";
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_766_900_000_i64,
            "chat": {
                "id": chat_id,
                "type": "supergroup",
                "title": "Bench Supergroup",
                "username": "bench_supergroup"
            },
            "from": {
                "id": user_id,
                "is_bot": false,
                "first_name": "Aleksandr",
                "last_name": "Bench",
                "username": format!("user_{user_id}"),
                "language_code": "ru",
                "is_premium": true
            },
            "forward_origin": {
                "type": "user",
                "date": 1_766_899_900_i64,
                "sender_user": {
                    "id": 777,
                    "is_bot": false,
                    "first_name": "Forwarder"
                }
            },
            "reply_to_message": {
                "message_id": update_id.saturating_sub(1),
                "date": 1_766_899_950_i64,
                "chat": {
                    "id": chat_id,
                    "type": "supergroup",
                    "title": "Bench Supergroup"
                },
                "text": "Previous context message in the thread"
            },
            "text": body,
            "entities": [
                { "type": "bot_command", "offset": 0, "length": 6 },
                { "type": "url", "offset": 16, "length": 30 },
                { "type": "hashtag", "offset": 47, "length": 7 },
                { "type": "mention", "offset": 55, "length": 14 }
            ]
        }
    })
}

/// Build a `callback_query` `Update` carrying an inline keyboard button press.
#[must_use]
pub fn callback_update_json(
    update_id: i64,
    chat_id: i64,
    user_id: i64,
    chat_type: &str,
    callback_id: &str,
    data: &str,
) -> Value {
    json!({
        "update_id": update_id,
        "callback_query": {
            "id": callback_id,
            "from": {
                "id": user_id,
                "is_bot": false,
                "first_name": "BenchUser",
                "username": format!("user_{user_id}"),
                "language_code": "ru"
            },
            "message": {
                "message_id": update_id,
                "date": 1_766_900_000_i64,
                "chat": {
                    "id": chat_id,
                    "type": chat_type,
                    "first_name": "BenchUser"
                },
                "text": "Choose an action"
            },
            "chat_instance": format!("inst_{chat_id}"),
            "data": data
        }
    })
}

/// Build a Telegram Stars `pre_checkout_query` `Update` (subject to Telegram's 10 s deadline).
#[must_use]
pub fn pre_checkout_update_json(
    update_id: i64,
    user_id: i64,
    query_id: &str,
    payload: &str,
    total_amount: i64,
) -> Value {
    json!({
        "update_id": update_id,
        "pre_checkout_query": {
            "id": query_id,
            "from": {
                "id": user_id,
                "is_bot": false,
                "first_name": "Buyer",
                "username": format!("buyer_{user_id}"),
                "language_code": "en"
            },
            "currency": "XTR",
            "total_amount": total_amount,
            "invoice_payload": payload
        }
    })
}

/// Build a `chat_member` update exercising constant-tagged `ChatMember` variants.
#[must_use]
pub fn chat_member_update_json(update_id: i64, chat_id: i64, user_id: i64) -> Value {
    json!({
        "update_id": update_id,
        "chat_member": {
            "chat": {
                "id": chat_id,
                "type": "supergroup",
                "title": "Bench Group"
            },
            "from": {
                "id": 1,
                "is_bot": false,
                "first_name": "Owner"
            },
            "date": 1_766_900_000_i64,
            "old_chat_member": {
                "status": "member",
                "user": {
                    "id": user_id,
                    "is_bot": false,
                    "first_name": "Member"
                }
            },
            "new_chat_member": {
                "status": "administrator",
                "user": {
                    "id": user_id,
                    "is_bot": false,
                    "first_name": "Member"
                },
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
    })
}

/// Build an `inline_query` `Update`.
#[must_use]
pub fn inline_query_update_json(update_id: i64, user_id: i64, query: &str) -> Value {
    json!({
        "update_id": update_id,
        "inline_query": {
            "id": format!("iq_{update_id}"),
            "from": {
                "id": user_id,
                "is_bot": false,
                "first_name": "Searcher",
                "username": format!("user_{user_id}")
            },
            "query": query,
            "offset": ""
        }
    })
}

/// Deserialize a raw fixture [`Value`] into a typed [`Update`].
///
/// # Panics
///
/// Panics if the fixture does not match Bot API 10.5 schema.
#[must_use]
pub fn parse_fixture_update(value: &Value) -> Update {
    serde_json::from_value(value.clone()).expect("valid Bot API 10.5 update fixture")
}
