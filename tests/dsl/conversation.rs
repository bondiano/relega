//! Telega-style scripts drive the example with real routes, gates, middleware and sessions.

use relega::bot::{Bot, Outcome, Program};
use relega::client::requests::{AnswerCallbackQuery, EditMessageReplyMarkup};
use relega::session::by_chat;
use relega_testing::mock::{self, MockClient};
use relega_testing::{ButtonSlot, conversation};

use super::admin::button::{AdminButtonMedia, admin_button_feature};
use super::support::Api;
use super::{Failure, Media, Services, admin_feature, services};

fn admin_bot(client: MockClient) -> impl Program<Media, Failure, Services> {
    let mut deps = services();
    deps.api = Api::new(client);
    Bot::new(deps).plugin(admin_feature())
}

fn admin_button_bot(client: MockClient) -> impl Program<AdminButtonMedia, Failure, Services> {
    let mut deps = services();
    deps.api = Api::new(client);
    Bot::new(deps).plugin(admin_button_feature())
}

#[test]
fn denial_in_another_session_leaves_the_upload_open() {
    conversation()
        .as_user(1)
        .send("/media Summer")
        .expect_reply_containing("\"Summer\"")
        .expect_state(|s| matches!(s, Media::Upload { album, .. } if album == "Summer"))
        .as_user(2)
        .send("/media")
        .expect_reply("No media permissions")
        .expect_call_count(1)
        .as_user(1)
        .send_photo()
        .expect_reply("Photo saved")
        .expect_state(|s| matches!(s, Media::Idle))
        .run(admin_bot, Media::default);
}

#[test]
fn only_a_fresh_confirmation_can_clear_the_collection() {
    let (client, calls) = mock::message_client();
    let bot = admin_bot(client);
    let report = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_containing("/confirm 1")
        .at(70)
        .send("/confirm 1")
        .expect_reply("Confirmation expired")
        .send("Remove all")
        .expect_reply_containing("/confirm 3")
        .send("/confirm 3")
        .expect_reply("Collection cleared")
        .send("/confirm 3")
        .expect_outcome(Outcome::Unmatched)
        .expect_no_calls()
        .run_with(&bot, Media::default, &calls);
    assert_eq!(report.session(20, 1), Some(&Media::Idle));
    let events = bot.dependencies().api.take();
    let cleared: Vec<_> = events.iter().filter(|e| e.starts_with("clear:")).collect();
    assert_eq!(cleared, ["clear:42:3"]);
}

#[test]
fn group_messages_and_unknown_users_do_not_enter_middleware() {
    let (client, calls) = mock::message_client();
    let bot = admin_bot(client);
    conversation()
        .as_user(1)
        .in_chat(-20, "group")
        .send("/media")
        .expect_no_calls()
        .as_user(3)
        .in_chat(20, "private")
        .send("Remove all")
        .expect_no_calls()
        .run_with(&bot, Media::default, &calls);
    assert!(bot.dependencies().api.take().is_empty());
    assert!(bot.dependencies().audit.0.lock().expect("audit").is_empty());
}

#[test]
fn button_confirmation_rejects_switched_user_without_clearing() {
    // Default per-(chat, sender) sessions: user 2 clicking user 1's button cannot clear.
    let (client, calls) = mock::interactive_client();
    let bot = admin_button_bot(client);
    let report = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_with_keyboard("Delete all media from collection #42?", ["Yes", "No"])
        .expect_state(|s| {
            matches!(
                s,
                AdminButtonMedia::ConfirmClear {
                    owner: 1,
                    message_id: 1,
                    revision: 1,
                    ..
                }
            )
        })
        .as_user(2)
        .at(15)
        .click("Yes")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_2")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::Idle))
        .run_with(&bot, AdminButtonMedia::default, &calls);
    assert!(matches!(
        report.session(20, 1),
        Some(AdminButtonMedia::ConfirmClear {
            owner: 1,
            message_id: 1,
            revision: 1,
            ..
        })
    ));
    assert_eq!(report.session(20, 2), Some(&AdminButtonMedia::Idle));
    assert!(
        !bot.dependencies()
            .api
            .take()
            .iter()
            .any(|e| e.starts_with("clear:"))
    );

    // Shared chat session key (`by_chat`): owner mismatch still rejects and preserves ConfirmClear.
    let (shared_client, shared_calls) = mock::interactive_client();
    let shared_bot = admin_button_bot(shared_client);
    let shared_report = conversation()
        .session_key(by_chat)
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_with_keyboard("Delete all media from collection #42?", ["Yes", "No"])
        .as_user(2)
        .at(15)
        .click("Yes")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_2")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::ConfirmClear { owner: 1, .. }))
        .run_with(&shared_bot, AdminButtonMedia::default, &shared_calls);
    assert!(matches!(
        shared_report.session_by_key(&20),
        Some(AdminButtonMedia::ConfirmClear { owner: 1, .. })
    ));
    assert!(
        !shared_bot
            .dependencies()
            .api
            .take()
            .iter()
            .any(|e| e.starts_with("clear:"))
    );
}

#[test]
fn button_confirmation_rejects_after_permission_revoked_post_display() {
    let (client, calls) = mock::interactive_client();
    let bot = admin_button_bot(client);
    let yes_btn = ButtonSlot::new();

    let report_prompt = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_with_keyboard("Delete all media from collection #42?", ["Yes", "No"])
        .capture_button("Yes", &yes_btn)
        .run_with(&bot, AdminButtonMedia::default, &calls);
    let pending = report_prompt
        .session(20, 1)
        .cloned()
        .expect("ConfirmClear session");
    assert!(matches!(
        pending,
        AdminButtonMedia::ConfirmClear {
            owner: 1,
            message_id: 1,
            revision: 1,
            ..
        }
    ));

    // Revoke permission AFTER showing the confirmation keyboard.
    *bot.dependencies().collection.lock().expect("rights") = None;

    let report_click = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(20)
        .click_captured(&yes_btn)
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_1")
                .text("No media permissions")
                .show_alert(true),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::Idle))
        .run_with(&bot, || pending.clone(), &calls);
    assert_eq!(report_click.session(20, 1), Some(&AdminButtonMedia::Idle));
    assert!(
        !bot.dependencies()
            .api
            .take()
            .iter()
            .any(|e| e.starts_with("clear:"))
    );
}

#[test]
fn button_confirmation_clears_once_and_rejects_replays_in_idle_and_upload() {
    let (client, calls) = mock::interactive_client();
    let bot = admin_button_bot(client);
    let old_yes = ButtonSlot::new();

    let report = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_with_keyboard("Delete all media from collection #42?", ["Yes", "No"])
        .capture_button("Yes", &old_yes)
        .at(20)
        .click("Yes")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_2")
                .text("Collection cleared")
                .show_alert(false),
        )
        .expect_request(EditMessageReplyMarkup::new().chat_id(20).message_id(1))
        .expect_call_count(2)
        .expect_state(|s| matches!(s, AdminButtonMedia::Idle))
        // Replay captured old button while Idle -> stale toast, zero extra clears.
        .at(21)
        .click_captured(&old_yes)
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_3")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::Idle))
        // Start a new Upload, exercise another session, then replay old button again.
        .at(22)
        .send("/media Summer")
        .expect_reply("Send a photo for album \"Summer\"")
        .expect_state(|s| matches!(s, AdminButtonMedia::Upload { album, .. } if album == "Summer"))
        .as_user(2)
        .at(22)
        .send("/media")
        .expect_reply("No media permissions")
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::Idle))
        .as_user(1)
        .at(23)
        .click_captured(&old_yes)
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_6")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::Upload { album, .. } if album == "Summer"))
        .run_with(&bot, AdminButtonMedia::default, &calls);

    assert!(matches!(
        report.session(20, 1),
        Some(AdminButtonMedia::Upload { album, .. }) if album == "Summer"
    ));
    assert_eq!(report.session(20, 2), Some(&AdminButtonMedia::Idle));

    let events = bot.dependencies().api.take();
    let cleared: Vec<_> = events.iter().filter(|e| e.starts_with("clear:")).collect();
    assert_eq!(cleared, ["clear:42:1"]);
}

#[test]
fn button_confirmation_rejects_expired_button() {
    let (exp_client, exp_calls) = mock::interactive_client();
    let exp_bot = admin_button_bot(exp_client);
    let exp_report = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_with_keyboard("Delete all media from collection #42?", ["Yes", "No"])
        .at(70)
        .click("Yes")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_2")
                .text("Confirmation expired")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| matches!(s, AdminButtonMedia::Idle))
        .run_with(&exp_bot, AdminButtonMedia::default, &exp_calls);
    assert_eq!(exp_report.session(20, 1), Some(&AdminButtonMedia::Idle));
    assert!(
        !exp_bot
            .dependencies()
            .api
            .take()
            .iter()
            .any(|e| e.starts_with("clear:"))
    );
}

#[test]
fn button_confirmation_rejects_wrong_revision_wrong_message_and_forged_callbacks() {
    let (client, calls) = mock::interactive_client();
    let bot = admin_button_bot(client);
    let report = conversation()
        .as_user(1)
        .in_chat(20, "private")
        .at(10)
        .send("Remove all")
        .expect_reply_with_keyboard("Delete all media from collection #42?", ["Yes", "No"])
        // Wrong revision (999 != 1).
        .at(15)
        .send_callback("clear:yes:999")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_2")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| {
            matches!(
                s,
                AdminButtonMedia::ConfirmClear {
                    revision: 1,
                    message_id: 1,
                    ..
                }
            )
        })
        // Right revision, forged message_id (update 3 != message_id 1).
        .at(16)
        .send_callback("clear:yes:1")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_3")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        .expect_state(|s| {
            matches!(
                s,
                AdminButtonMedia::ConfirmClear {
                    revision: 1,
                    message_id: 1,
                    ..
                }
            )
        })
        // Malformed payload under own `clear:` prefix.
        .at(17)
        .send_callback("clear:corrupt")
        .expect_request(
            AnswerCallbackQuery::new("test_callback_query_4")
                .text("Confirmation does not match")
                .show_alert(false),
        )
        .expect_call_count(1)
        // Forged callback from non-admin user without authority.
        .as_user(3)
        .at(18)
        .send_callback("clear:yes:1")
        .expect_outcome(Outcome::Unmatched)
        .expect_no_calls()
        .run_with(&bot, AdminButtonMedia::default, &calls);
    assert!(matches!(
        report.session(20, 1),
        Some(AdminButtonMedia::ConfirmClear {
            revision: 1,
            message_id: 1,
            ..
        })
    ));
    assert!(
        !bot.dependencies()
            .api
            .take()
            .iter()
            .any(|e| e.starts_with("clear:"))
    );
}
