//! Telega-style scripts drive the example with real routes, gates, middleware and sessions.

use relega::bot::{Bot, Outcome, Program};
use relega_testing::conversation;
use relega_testing::mock::{self, MockClient};

use super::support::Api;
use super::{Failure, Media, Services, admin_feature, services};

fn admin_bot(client: MockClient) -> impl Program<Media, Failure, Services> {
    let mut deps = services();
    deps.api = Api::new(client);
    Bot::new(deps).plugin(admin_feature())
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
