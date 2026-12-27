//! Exercise button confirmation as a real second turn of the shared M2 admin feature.

use relega::bot::{Bot, ChatActor, Outcome, Program};

use super::{Failure, Media, Services, app, callback_click, incoming, receive, services};

fn asked() -> (
    impl Program<Media, Failure, Services>,
    ChatActor<Media>,
    i64,
) {
    let bot = Bot::new(services()).plugin(app());
    let mut actor = ChatActor::new(Media::Idle);
    let prompt = incoming(7, 1, "private", "Remove all");
    assert_eq!(receive(&bot, &mut actor, &prompt).0, Ok(Outcome::Changed));
    let Media::ConfirmClear {
        revision: 7,
        message_id,
        ..
    } = *actor.session()
    else {
        panic!("expected ConfirmClear state, got {:?}", actor.session());
    };
    (bot, actor, message_id)
}

#[test]
fn old_revision_wrong_user_and_unrelated_input_leave_the_prompt_open() {
    let (bot, mut actor, message_id) = asked();
    for (id, sender, data) in [
        (8, 1, "clear:yes:6"),
        (9, 2, "clear:yes:7"),
        (10, 3, "clear:yes:7"),
    ] {
        let (_, calls) = receive(
            &bot,
            &mut actor,
            &callback_click(id, sender, message_id, 15, data),
        );
        assert!(
            !calls
                .iter()
                .any(|entry| entry.starts_with("clear:") || entry == "rights"),
            "unexpected privileged call for sender {sender} data {data}: {calls:?}"
        );
        assert_eq!(calls, ["answer:Confirmation does not match"]);
        assert!(matches!(
            actor.session(),
            Media::ConfirmClear { revision: 7, .. }
        ));
    }

    for (sender, text) in [(1, "hello"), (2, "/cancel")] {
        let (_, calls) = receive(&bot, &mut actor, &incoming(11, sender, "private", text));
        assert!(
            !calls
                .iter()
                .any(|entry| entry.starts_with("clear:") || entry == "rights")
        );
        assert!(matches!(
            actor.session(),
            Media::ConfirmClear { revision: 7, .. }
        ));
    }
}

#[test]
fn rights_are_checked_again_and_lookup_failure_keeps_the_prompt() {
    let (bot, mut actor, message_id) = asked();
    *bot.dependencies().collection.lock().expect("rights") = None;
    let confirm = callback_click(9, 1, message_id, 15, "clear:yes:7");
    let (_, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(calls, ["rights", "answer:No media permissions"]);
    assert_eq!(actor.session(), &Media::Idle);

    let mut actor = ChatActor::new(Media::ConfirmClear {
        owner: 4,
        collection_id: 42,
        message_id: 1,
        revision: 7,
        expires: 70,
    });
    let failed = callback_click(10, 4, 1, 15, "clear:yes:7");
    let (outcome, calls) = receive(&bot, &mut actor, &failed);
    assert_eq!(outcome, Err(Failure::RightsUnavailable));
    assert_eq!(calls, ["rights"]);
    assert!(matches!(
        actor.session(),
        Media::ConfirmClear { owner: 4, .. }
    ));
}

#[test]
fn repeated_confirmation_produces_one_intent() {
    let (bot, mut actor, message_id) = asked();
    let confirm = callback_click(9, 1, message_id, 15, "clear:yes:7");
    let (outcome, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(outcome, Ok(Outcome::Changed));
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "clear:42:7",
            "answer:Collection cleared",
            &format!("edit_markup:{message_id}"),
            "typing:stop"
        ]
    );
    assert_eq!(actor.session(), &Media::Idle);
    // Replaying the old click hits the outer `stale_clear` branch: neutral toast, zero clears, no Grant.
    let (replay_outcome, replay_calls) = receive(
        &bot,
        &mut actor,
        &callback_click(10, 1, message_id, 16, "clear:yes:7"),
    );
    assert_eq!(replay_outcome, Ok(Outcome::Handled));
    assert_eq!(replay_calls, ["answer:Confirmation does not match"]);
}

#[test]
fn cancel_or_expiry_invalidates_confirmation() {
    let (bot, mut actor, message_id) = asked();
    *bot.dependencies().collection.lock().expect("rights") = None;
    let cancel = incoming(9, 1, "private", "/cancel");
    assert_eq!(receive(&bot, &mut actor, &cancel).1, ["Cancelled"]);
    let stale = callback_click(10, 1, message_id, 15, "clear:yes:7");
    assert_eq!(
        receive(&bot, &mut actor, &stale),
        (
            Ok(Outcome::Handled),
            vec![String::from("answer:Confirmation does not match")]
        )
    );

    let (bot, mut actor, message_id) = asked();
    let expired = callback_click(10, 1, message_id, 70, "clear:yes:7");
    let (_, calls) = receive(&bot, &mut actor, &expired);
    assert_eq!(calls, ["answer:Confirmation expired"]);
    assert_eq!(actor.session(), &Media::Idle);
}

#[test]
fn permission_for_another_collection_does_not_authorize_this_one() {
    let (bot, mut actor, message_id) = asked();
    *bot.dependencies().collection.lock().expect("rights") = Some(99);
    let confirm = callback_click(9, 1, message_id, 15, "clear:yes:7");
    let (_, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "answer:Confirmation expired",
            "typing:stop"
        ]
    );
    assert_eq!(actor.session(), &Media::Idle);
}
