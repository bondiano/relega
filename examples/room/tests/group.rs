//! Portable unit checks for multi-member room state, bot loop prevention, and private dialogs.

use relega_core::domain::Aggregate;
use relega_core::scene::Transition;
use relega_room::Profile;
use relega_room::group::{
    Author, BotReaction, DEFAULT_BOT_ID, EventKind, GroupCommand, GroupFact, GroupRefusal,
    GroupRoom, PrivateDialog, react_as_bot,
};

fn apply(room: &GroupRoom, command: &GroupCommand) -> (GroupRoom, GroupFact) {
    let fact = room.decide(command).expect("valid room command");
    let next = room.evolve(&fact);
    (next, fact)
}

#[test]
fn room_enforces_owner_membership_monotonic_seq_and_bounded_history() {
    let room = GroupRoom::new("alice".into(), DEFAULT_BOT_ID.into(), 3);
    assert!(room.is_owner("alice"));
    assert!(room.is_member("alice"));
    assert!(!room.is_member("bob"));

    // Non-member cannot send; non-owner cannot add members.
    assert_eq!(
        room.decide(&GroupCommand::SendMessage {
            sender: "bob".into(),
            text: "hi".into(),
        }),
        Err(GroupRefusal::NotMember)
    );
    assert_eq!(
        room.decide(&GroupCommand::AddMember {
            actor: "bob".into(),
            member: "charlie".into(),
        }),
        Err(GroupRefusal::NotOwner)
    );

    // Owner adds bob -> seq 1 system event.
    let (room, joined) = apply(
        &room,
        &GroupCommand::AddMember {
            actor: "alice".into(),
            member: "bob".into(),
        },
    );
    assert_eq!(joined.event.seq, 1);
    assert_eq!(joined.event.author, Author::System);
    assert!(room.is_member("bob"));

    // Owner cannot revoke self; bob cannot revoke alice.
    assert_eq!(
        room.decide(&GroupCommand::RevokeMember {
            actor: "alice".into(),
            member: "alice".into(),
        }),
        Err(GroupRefusal::CannotRevokeOwner)
    );
    assert_eq!(
        room.decide(&GroupCommand::RevokeMember {
            actor: "bob".into(),
            member: "alice".into(),
        }),
        Err(GroupRefusal::NotOwner)
    );

    // Three messages push seq to 4; bounded history of size 3 keeps [2, 3, 4] and reports gap.
    let (room, m1) = apply(
        &room,
        &GroupCommand::SendMessage {
            sender: "alice".into(),
            text: "one".into(),
        },
    );
    let (room, m2) = apply(
        &room,
        &GroupCommand::SendMessage {
            sender: "bob".into(),
            text: "two".into(),
        },
    );
    let (room, m3) = apply(
        &room,
        &GroupCommand::RevokeMember {
            actor: "alice".into(),
            member: "bob".into(),
        },
    );
    assert_eq!((m1.event.seq, m2.event.seq, m3.event.seq), (2, 3, 4));
    assert!(!room.is_member("bob"));
    assert!(room.history_gap());
    let seqs: Vec<u64> = room.history().iter().map(|ev| ev.seq).collect();
    assert_eq!(seqs, vec![2, 3, 4]);

    // Revoked member can no longer send.
    assert_eq!(
        room.decide(&GroupCommand::SendMessage {
            sender: "bob".into(),
            text: "still here?".into(),
        }),
        Err(GroupRefusal::NotMember)
    );
}

#[test]
fn bot_reacts_once_to_humans_updates_visits_and_never_loops_on_itself() {
    let room = GroupRoom::new("alice".into(), DEFAULT_BOT_ID.into(), 16);

    // Human sends /visit -> bot translates to BotVisit -> counter becomes 1 -> bot ignores own reply.
    let (room, visit_msg) = apply(
        &room,
        &GroupCommand::SendMessage {
            sender: "alice".into(),
            text: "/visit".into(),
        },
    );
    let BotReaction::Command(bot_cmd) = react_as_bot(DEFAULT_BOT_ID, &visit_msg.event) else {
        panic!("expected bot reaction to /visit");
    };
    let (room, bot_fact) = apply(&room, &bot_cmd);
    assert_eq!(room.visitors(), 1);
    assert_eq!(bot_fact.event.author, Author::Bot(DEFAULT_BOT_ID.into()));
    assert_eq!(
        bot_fact.event.kind,
        EventKind::Message {
            text: "Room visits: 1".into(),
            in_reply_to: Some(visit_msg.event.seq),
        }
    );

    // Feeding the bot's own committed event back to react_as_bot MUST be ignored.
    assert_eq!(
        react_as_bot(DEFAULT_BOT_ID, &bot_fact.event),
        BotReaction::Ignore
    );
    // Replaying the same bot command for the same trigger_seq is refused.
    assert_eq!(room.decide(&bot_cmd), Err(GroupRefusal::DuplicateBotReply));

    // Even if a human sends text containing `/visit` or bot name, bot replies once and ignores itself.
    let (room, text_msg) = apply(
        &room,
        &GroupCommand::SendMessage {
            sender: "alice".into(),
            text: "hello room-bot".into(),
        },
    );
    let BotReaction::Command(reply_cmd) = react_as_bot(DEFAULT_BOT_ID, &text_msg.event) else {
        panic!("expected bot reply to human text");
    };
    let (_room, reply_fact) = apply(&room, &reply_cmd);
    assert_eq!(
        react_as_bot(DEFAULT_BOT_ID, &reply_fact.event),
        BotReaction::Ignore
    );
}

#[test]
fn private_dialog_runs_profile_scene_independently_of_room() {
    let dialog = PrivateDialog::default();
    let Transition::Go(dialog, prompt) = dialog.step("/name") else {
        panic!("expected transition to Name");
    };
    assert_eq!(prompt, "What is your name?");
    let Transition::Go(dialog, confirm) = dialog.step("Аня") else {
        panic!("expected transition to Confirm");
    };
    assert_eq!(confirm, "Save name Аня?");
    let Transition::Go(dialog, done) = dialog.step("yes") else {
        panic!("expected transition to Saved");
    };
    assert_eq!(done, "Done");
    assert_eq!(
        dialog.profile(),
        &Profile::Saved {
            name: "Аня".into()
        }
    );
    assert_eq!(dialog.prompt(), "Your name is Аня");
}
