//! The generated event view distinguishes routing errors from future update kinds.

use std::ptr;

use relega_telegram_types::model::Update;
use relega_telegram_types::update_info::{UpdateEvent, UpdateEventError, UpdateKind};
use serde_json::{Value, from_value, json, to_value};

fn message() -> Value {
    json!({"message_id": 7, "date": 123, "chat": {"id": 42, "type": "private"}})
}

#[test]
fn message_borrows_the_payload_and_preserves_extension_fields() {
    let source = json!({"update_id": 1, "message": message(), "future_flag": false});
    let update: Update = from_value(source.clone()).expect("message");
    let event = update.event().expect("single known event");
    assert_eq!(event.kind(), Some(UpdateKind::Message));
    let UpdateEvent::Message(payload) = event else {
        panic!("expected message");
    };
    assert!(ptr::eq(
        payload,
        update.message.as_deref().expect("payload")
    ));
    assert_eq!(to_value(&update).expect("round trip"), source);
}

#[test]
fn event_identity_follows_the_field_even_if_the_payload_type_is_shared() {
    let update: Update =
        from_value(json!({"update_id": 2, "edited_channel_post": message()})).expect("edited post");
    let event = update.event().expect("single edited post");
    assert_eq!(event.kind(), Some(UpdateKind::EditedChannelPost));
    assert!(matches!(event, UpdateEvent::EditedChannelPost(msg) if msg.message_id == 7));
}

#[test]
fn non_message_event_has_a_typed_payload() {
    let update: Update = from_value(json!({
        "update_id": 3,
        "stopped_message_generation": {"chat": {"id": 42, "type":"private"}, "draft_id": 8}
    }))
    .expect("stopped draft");
    let event = update.event().expect("single stopped draft");
    assert_eq!(event.kind(), Some(UpdateKind::StoppedMessageGeneration));
    assert!(matches!(event, UpdateEvent::StoppedMessageGeneration(stop) if stop.draft_id == 8));
}

#[test]
fn future_fields_survive_round_trip_and_are_distinct_from_an_empty_event() {
    let source = json!({"update_id": 4, "future_event": {"x": 7}});
    let update: Update = from_value(source.clone()).expect("future event");
    let event = update.event().expect("extension");
    assert_eq!(event.kind(), None);
    let UpdateEvent::Unknown(fields) = event else {
        panic!("expected unknown event");
    };
    assert!(ptr::eq(fields, &raw const update.extra));
    assert_eq!(fields["future_event"]["x"], 7);
    assert_eq!(to_value(&update).expect("round trip"), source);

    let empty: Update = from_value(json!({"update_id": 4})).expect("empty update");
    assert_eq!(empty.event(), Err(UpdateEventError::Empty));
}

#[test]
fn multiple_known_events_report_both_fields_in_spec_order() {
    let update: Update = from_value(json!({
        "update_id": 5, "channel_post": message(), "message": message(), "future_flag": true
    }))
    .expect("ambiguous update");
    assert_eq!(
        update.event(),
        Err(UpdateEventError::Multiple {
            first: UpdateKind::Message,
            second: UpdateKind::ChannelPost,
        })
    );
}
