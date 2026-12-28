//! Exercise the core selectors against the generated API without starting a runtime.

use relega_core::session::{Sender, SessionKey, by_chat, by_chat_and_sender, by_user};
use relega_telegram_client::{model::Update, update_info::UPDATE_FIELDS};
use relega_testing::factory::Factory;
use serde_json::{Value, from_value, json};

fn update(value: Value) -> Update {
    from_value(value).expect("valid Telegram fixture")
}

fn user(id: i64) -> Value {
    json!({"id": id, "first_name":"Ada","is_bot":false})
}

fn business(sender: Option<Sender>) -> SessionKey {
    SessionKey::Business {
        connection: "shop".into(),
        chat: 42,
        sender,
    }
}

fn fixture(name: &str) -> (Value, SessionKey) {
    use SessionKey::{Chat, ChatSender, User};

    let from = user(7);
    let chat = json!({"id":42,"type":"private"});
    let msg = json!({"message_id":10,"date":100,"chat":chat,"from":from});
    let source = json!({"source":"premium","user":from});
    match name {
        "message" | "edited_message" | "guest_message" => (msg, ChatSender(42, 7)),
        "channel_post" | "edited_channel_post" => {
            (json!({"message_id":10,"date":100,"chat":chat}), Chat(42))
        }
        "business_connection" => (
            json!({"id":"shop","user":from,"user_chat_id":42,"date":100,"is_enabled":true}),
            business(Some(Sender::User(7))),
        ),
        "business_message" | "edited_business_message" => {
            let mut msg = msg;
            msg["business_connection_id"] = json!("shop");
            (msg, business(Some(Sender::User(7))))
        }
        "deleted_business_messages" => (
            json!({"business_connection_id":"shop","chat":chat,"message_ids":[1]}),
            business(None),
        ),
        "message_reaction" => (
            json!({"chat":chat,"user":from,"message_id":10,"date":100,
                    "old_reaction":[],"new_reaction":[]}),
            ChatSender(42, 7),
        ),
        "message_reaction_count" => (
            json!({"chat":chat,"message_id":10,"date":100,"reactions":[]}),
            Chat(42),
        ),
        "inline_query" => (
            json!({"id":"q","from":from,"query":"x","offset":""}),
            User(7),
        ),
        "chosen_inline_result" => (json!({"result_id":"r","from":from,"query":"x"}), User(7)),
        "callback_query" => (
            json!({"id":"q","from":user(9),"chat_instance":"c","message":msg}),
            ChatSender(42, 9),
        ),
        "widget_query" => (
            json!({"id":"q","from":from,"chat":chat,"chat_instance":"c","data":"x",
                    "type":{"type":"data"}}),
            ChatSender(42, 7),
        ),
        "shared_widget_query" => (
            json!({"id":"q","from":from,"widget_id":"w","data":"x","type":{"type":"data"}}),
            User(7),
        ),
        "shipping_query" => (
            json!({"id":"q","from":from,"invoice_payload":"a","shipping_address":{
                "country_code":"BE","state":"","city":"Brussels","street_line1":"A",
                "street_line2":"","post_code":"1000"}}),
            User(7),
        ),
        "pre_checkout_query" => (
            json!({"id":"q","from":from,"currency":"EUR","total_amount":1,"invoice_payload":"a"}),
            User(7),
        ),
        "purchased_paid_media" => (json!({"from":from,"paid_media_payload":"p"}), User(7)),
        "poll" => (
            json!({"id":"p","question":"?","options":[],"total_voter_count":0,"is_closed":false,
                    "is_anonymous":true,"type":"regular","allows_multiple_answers":false,
                    "allows_revoting":false,"members_only":false}),
            SessionKey::Poll("p".into()),
        ),
        "poll_answer" => (
            json!({"poll_id":"p","user":from,"option_ids":[],"option_persistent_ids":[]}),
            User(7),
        ),
        "my_chat_member" | "chat_member" => (
            json!({"chat":chat,"from":from,"date":100,"old_chat_member":{"status":"left","user":user(9)},
                   "new_chat_member":{"status":"member","user":user(9)}}),
            ChatSender(42, 7),
        ),
        "chat_join_request" => (
            json!({"chat":chat,"from":from,"user_chat_id":999,"date":100}),
            ChatSender(42, 7),
        ),
        "chat_boost" => (
            json!({"chat":chat,"boost":{"boost_id":"a","source":source,
                    "add_date":100,"expiration_date":101}}),
            Chat(42),
        ),
        "removed_chat_boost" => (
            json!({"chat":chat,"boost_id":"a","remove_date":101,"source":source}),
            Chat(42),
        ),
        "managed_bot" => (json!({"user":from,"bot":user(9)}), User(7)),
        "subscription" => (
            json!({"user":from,"state":"active","invoice_payload":"a"}),
            User(7),
        ),
        "stopped_message_generation" => (json!({"chat":chat,"draft_id":7}), Chat(42)),
        _ => panic!("missing session fixture for {name}"),
    }
}

#[test]
fn every_generated_update_kind_has_a_deliberate_session_key() {
    for &name in UPDATE_FIELDS {
        let (payload, expected) = fixture(name);
        let event: Update = from_value(json!({"update_id":1, (name): payload}))
            .unwrap_or_else(|e| panic!("invalid {name} fixture: {e}"));
        let kind = event.event().expect("single event").kind().expect("known");
        assert_eq!(kind.as_str(), name);
        assert_eq!(by_chat_and_sender(&event), Some(expected), "{name}");
    }
}

#[test]
fn chat_and_user_policies_share_only_the_requested_scope() {
    let member = |chat_id, user_id| {
        Factory {
            chat_id,
            user_id,
            chat_type: "group".into(),
            ..Factory::default()
        }
        .text(1, "name")
    };
    let a = member(-1, 7);
    let b = member(-1, 8);
    let c = member(-2, 7);
    assert_ne!(by_chat_and_sender(&a), by_chat_and_sender(&b));
    assert_ne!(by_chat_and_sender(&a), by_chat_and_sender(&c));
    assert_eq!(by_chat(&a), Some(-1));
    assert_eq!(by_chat(&a), by_chat(&b));
    assert_eq!(by_user(&a), Some(7));
    assert_eq!(by_user(&a), by_user(&c));

    let inline = update(json!({"update_id":1,"inline_query":fixture("inline_query").0}));
    assert_eq!(by_chat(&inline), None);
    assert_eq!(by_user(&inline), Some(7));
}

#[test]
fn sender_chat_takes_precedence_over_the_synthetic_user() {
    let mut message = fixture("message").0;
    message["sender_chat"] = json!({"id":-3,"type":"channel"});
    let mut reaction = fixture("message_reaction").0;
    reaction["actor_chat"] = message["sender_chat"].clone();
    for event in [
        update(json!({"update_id":1,"message":message})),
        update(json!({"update_id":2,"message_reaction":reaction})),
    ] {
        assert_eq!(
            by_chat_and_sender(&event),
            Some(SessionKey::SenderChat(42, -3))
        );
        assert_eq!(by_chat(&event), Some(42));
        assert_eq!(by_user(&event), None);
    }
}

#[test]
fn callback_uses_the_clicker_even_if_the_message_is_gone_or_in_a_business_chat() {
    let mut query = fixture("callback_query").0;
    let callback = |q: &Value| update(json!({"update_id":1,"callback_query": q}));
    query["message"]["business_connection_id"] = json!("shop");
    assert_eq!(
        by_chat_and_sender(&callback(&query)),
        Some(business(Some(Sender::User(9))))
    );
    query["message"] = json!({"message_id":10,"date":0,"chat":{"id":42,"type":"private"}});
    assert_eq!(
        by_chat_and_sender(&callback(&query)),
        Some(SessionKey::ChatSender(42, 9))
    );
    query["message"] = Value::Null;
    assert_eq!(
        by_chat_and_sender(&callback(&query)),
        Some(SessionKey::User(9))
    );
    assert_eq!(by_chat(&callback(&query)), None);
}

#[test]
fn polls_and_extensions_have_no_synthetic_user_or_shared_fallback_key() {
    let mut poll = fixture("poll").0;
    let a = update(json!({"update_id":1,"poll":poll}));
    poll["id"] = json!("second");
    let b = update(json!({"update_id":2,"poll":poll}));
    assert_ne!(by_chat_and_sender(&a), by_chat_and_sender(&b));
    assert_eq!(by_user(&a), None);
    assert_eq!(by_chat(&a), None);
    let vote = update(json!({"update_id":3,"poll_answer":{
        "poll_id":"p","voter_chat":{"id":-3,"type":"channel"},
        "option_ids":[],"option_persistent_ids":[]
    }}));
    assert_eq!(by_chat_and_sender(&vote), Some(SessionKey::Chat(-3)));
    assert_eq!(by_user(&vote), None);
    for id in [4, 5] {
        let future = update(json!({"update_id":id,"new_event":{"a":1}}));
        assert_eq!(by_chat_and_sender(&future), Some(SessionKey::Unknown(id)));
        assert_eq!(by_chat(&future), None);
        assert_eq!(by_user(&future), None);
    }
    let empty = update(json!({"update_id":6}));
    let multiple = update(json!({"update_id":7,"message":fixture("message").0,"poll":poll}));
    for invalid in [empty, multiple] {
        assert_eq!(by_chat_and_sender(&invalid), None);
        assert_eq!(by_chat(&invalid), None);
        assert_eq!(by_user(&invalid), None);
    }
}
