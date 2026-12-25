//! Exercise confirmation as a real second turn of the shared admin feature.

use relega::bot::{Bot, ChatActor, Outcome, Program};

use super::{Failure, Media, Services, app, incoming, receive, services};

fn asked() -> (impl Program<Media, Failure, Services>, ChatActor<Media>) {
    let bot = Bot::new(services()).plugin(app());
    let mut actor = ChatActor::new(Media::Idle);
    let prompt = incoming(7, 1, "private", "Remove all");
    assert_eq!(receive(&bot, &mut actor, &prompt).0, Ok(Outcome::Changed));
    assert!(matches!(
        actor.session(),
        Media::ConfirmClear { revision: 7, .. }
    ));
    (bot, actor)
}

#[test]
fn old_revision_wrong_user_and_unrelated_input_leave_the_prompt_open() {
    let (bot, mut actor) = asked();
    for (sender, text) in [
        (1, "/confirm 6"),
        (2, "/confirm 7"),
        (1, "hello"),
        (2, "/cancel"),
    ] {
        let (_, calls) = receive(&bot, &mut actor, &incoming(9, sender, "private", text));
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
    let (bot, mut actor) = asked();
    *bot.dependencies().collection.lock().expect("rights") = None;
    let confirm = incoming(9, 1, "private", "/confirm 7");
    let (_, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(calls, ["rights", "No media permissions"]);
    assert_eq!(actor.session(), &Media::Idle);
    let mut actor = ChatActor::new(Media::ConfirmClear {
        owner: 4,
        collection_id: 42,
        revision: 7,
        expires: 70,
    });
    let failed = incoming(10, 4, "private", "/confirm 7");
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
    let (bot, mut actor) = asked();
    let confirm = incoming(9, 1, "private", "/confirm 7");
    let (outcome, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(outcome, Ok(Outcome::Changed));
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "clear:42:7",
            "Collection cleared",
            "typing:stop"
        ]
    );
    assert_eq!(actor.session(), &Media::Idle);
    assert_eq!(
        receive(&bot, &mut actor, &confirm),
        (Ok(Outcome::Unmatched), vec![])
    );
}

#[test]
fn cancel_or_expiry_invalidates_confirmation() {
    let (bot, mut actor) = asked();
    *bot.dependencies().collection.lock().expect("rights") = None;
    let cancel = incoming(9, 1, "private", "/cancel");
    assert_eq!(receive(&bot, &mut actor, &cancel).1, ["Cancelled"]);
    let mut confirm = incoming(10, 1, "private", "/confirm 7");
    assert_eq!(
        receive(&bot, &mut actor, &confirm),
        (Ok(Outcome::Unmatched), vec![])
    );

    let (bot, mut actor) = asked();
    confirm.message.as_mut().expect("message").date = 70;
    let (_, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(calls, ["Confirmation expired"]);
    assert_eq!(actor.session(), &Media::Idle);
}

#[test]
fn permission_for_another_collection_does_not_authorize_this_one() {
    let (bot, mut actor) = asked();
    *bot.dependencies().collection.lock().expect("rights") = Some(99);
    let confirm = incoming(9, 1, "private", "/confirm 7");
    let (_, calls) = receive(&bot, &mut actor, &confirm);
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "Confirmation expired",
            "typing:stop"
        ]
    );
    assert_eq!(actor.session(), &Media::Idle);
}
