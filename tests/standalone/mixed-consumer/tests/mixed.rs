//! Verifies that Cargo feature unification with default `relega` does not affect
//! a custom-event web actor in the same consumer crate.

use relega::bot::Outcome;
use relega::telegram::model::Update;
use relega_standalone_mixed_consumer::exercise_mixed_web_and_telegram;
use serde_json::json;

#[tokio::test]
async fn telegram_defaults_do_not_change_web_program_event_type() {
    let update: Update = serde_json::from_value(json!({
        "update_id": 1,
        "message": {
            "message_id": 1,
            "date": 1,
            "chat": { "id": 7, "type": "private" },
            "text": "ping"
        }
    }))
    .expect("valid update");

    let (web_messages, tg_outcome, tg_count) = exercise_mixed_web_and_telegram(&update).await;
    assert_eq!(web_messages, vec!["hello web", "still web"]);
    assert_eq!(tg_outcome, Outcome::Changed);
    assert_eq!(tg_count, 1);
}
