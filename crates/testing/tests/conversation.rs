//! Test the public conversation API with a small plugin and the real JSON client.

use std::future::{poll_fn, ready};
use std::pin::pin;
use std::task::{Context as TaskContext, Poll, Waker};

use relega_client::{
    ClientError, Execute,
    requests::{CopyMessage, SendMessage},
};
use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::session::{SessionKey, by_chat, by_user};
use relega_testing::factory::{self, Factory};
use relega_testing::mock::{self, Calls, MockClient};
use relega_testing::{Conversation, complete, conversation};
use serde_json::{Error, json};

type Failure = ClientError<Error>;

#[derive(Debug, Default, PartialEq, Eq)]
enum Form {
    #[default]
    Idle,
    Waiting,
}

struct Menu;

impl Plugin<Form, Failure, MockClient> for Menu {
    async fn handle(&self, ctx: Context<'_, Form, MockClient>) -> Result<Change<Form>, Failure> {
        if let Some(query) = &ctx.update.callback_query
            && query.data.as_deref() == Some("yes")
            && *ctx.session == Form::Waiting
        {
            ctx.deps
                .execute(SendMessage::new(query.from.id, "Done"))
                .await?;
            return Ok(Change::Set(Form::Idle));
        }
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        match msg.text.as_deref() {
            Some("/menu" | "/copy") => {
                ctx.deps
                    .execute(CopyMessage::new("@log", msg.chat.id, msg.message_id))
                    .await?;
                if msg.text.as_deref() == Some("/copy") {
                    return Ok(Change::Handled);
                }
                let keyboard = serde_json::from_value(json!({"inline_keyboard": [
                    [{"text":"Yes","callback_data":"yes"}],
                    [{"text":"No","callback_data":"no"}]
                ]}))
                .expect("keyboard");
                let request = SendMessage::in_context(msg, "Continue?").keyboard(keyboard);
                let sent = ctx.deps.execute(request.clone()).await?;
                assert_eq!(sent.reply_markup.map(Into::into), request.reply_markup);
                Ok(Change::Set(Form::Waiting))
            }
            Some("/two") => {
                for text in ["one", "two"] {
                    ctx.deps.execute(SendMessage::in_context(msg, text)).await?;
                }
                Ok(Change::Handled)
            }
            _ => Ok(Change::Pass),
        }
    }
}

fn app(client: MockClient) -> impl Program<Form, Failure, MockClient> {
    Bot::new(client).plugin(Menu)
}

fn failure(script: Conversation<Form>) -> String {
    let (api, calls) = mock::message_client();
    complete(script.try_run_with(&app(api), Form::default, &calls))
        .expect_err("script should fail")
        .to_string()
}

#[test]
fn keyboard_and_callback_share_one_session_and_ordered_api_trace() {
    let report = conversation()
        .as_user(8)
        .in_chat(8, "private")
        .send("/menu")
        .expect_api_call("copyMessage", r#""from_chat_id":8"#)
        .expect_reply_with_keyboard("Continue", ["Yes", "No"])
        .expect_call_count(2)
        .expect_state(|s| matches!(s, Form::Waiting))
        .as_user(9)
        .send_callback("yes")
        .expect_outcome(Outcome::Unmatched)
        .expect_no_calls()
        .as_user(8)
        .send_callback("yes")
        .expect_reply_in(8, "Done")
        .send("/copy")
        .expect_no_reply()
        .expect_call_count(1)
        .run(app, Form::default);
    assert_eq!(report.session(8, 8), Some(&Form::Idle));
    assert_eq!(report.session(8, 9), Some(&Form::Idle));
    assert!(report.transcript().contains("3. sendMessage"));
    assert_eq!(report.calls.len(), 4);
}

#[test]
fn labels_are_matched_as_whole_button_text_only() {
    conversation()
        .send("/menu")
        .expect_keyboard(["No"])
        .run(app, Form::default);
    for label in ["Continue?", "yes", "Ye"] {
        let why = failure(conversation().send("/menu").expect_keyboard([label]));
        assert!(why.contains("missing keyboard button"), "{why}");
        assert!(why.contains(label), "{why}");
    }
    let why = failure(
        conversation()
            .send("/menu")
            .expect_reply_with_keyboard("wrong", ["Yes"]),
    );
    assert!(why.contains("expected reply containing"), "{why}");
}

#[test]
fn assertions_consume_in_order_and_point_to_the_test() {
    conversation()
        .send("/two")
        .expect_reply("one")
        .expect_reply("two")
        .expect_call_count(2)
        .run(app, Form::default);
    let why = failure(
        conversation()
            .in_chat(7, "private")
            .send("/two")
            .expect_reply_in(8, "one"),
    );
    assert!(why.contains("expected reply in chat 8, got 7"), "{why}");
    let why = failure(conversation().send("/two").expect_reply("two"));
    assert!(why.contains(file!()), "{why}");
    assert!(why.contains(r#"expected reply "two", got "one""#), "{why}");
    assert!(why.contains("2. sendMessage"), "{why}");
    let why = failure(
        conversation()
            .send("/two")
            .expect_api_call("sendMessage", "two"),
    );
    assert!(why.contains("body containing"), "{why}");
    let why = failure(
        conversation()
            .send("/menu")
            .expect_reply("Continue?")
            .expect_keyboard(["Yes"]),
    );
    assert!(why.contains("no further replies"), "{why}");
}

#[test]
fn old_calls_are_excluded_and_unused_replies_cannot_satisfy_the_next_turn() {
    let (api, calls) = mock::message_client();
    calls.record("sendMessage", json!({"text":"old"}));
    let report =
        conversation()
            .send("ignored")
            .expect_no_calls()
            .run_with(&app(api), Form::default, &calls);
    assert!(report.calls.is_empty());
    assert_eq!(calls.len(), 1);
    let why = failure(
        conversation()
            .send("/two")
            .expect_reply("one")
            .send("ignored")
            .expect_reply("two"),
    );
    assert!(why.contains("turn 2 (update 2"), "{why}");
    assert!(why.contains("no API calls"), "{why}");
}

#[test]
#[should_panic(expected = "send an update before expecting a result")]
fn a_check_needs_a_turn() {
    conversation().expect_no_calls().run(app, Form::default);
}

struct Counter;

impl Plugin<usize, (), Calls> for Counter {
    fn handle(
        &self,
        ctx: Context<'_, usize, Calls>,
    ) -> impl Future<Output = Result<Change<usize>, ()>> {
        let count = *ctx.session + 1;
        ctx.deps
            .record("editMessageText", json!({"text": count.to_string()}));
        ready(Ok(Change::Set(count)))
    }
}

#[test]
fn custom_updates_keep_their_keys_and_each_session_is_initialized_once() {
    let f = Factory {
        user_id: 7,
        chat_id: 70,
        ..Factory::default()
    };
    let bot = Bot::new(Calls::default()).plugin(Counter);
    let mut created = 0;
    let report = conversation()
        .as_user(7)
        .in_chat(71, "private")
        .send_message(f.message(10, "raw"))
        .expect_reply("1")
        .send_update(f.callback(11, "button"))
        .expect_reply("2")
        .send_inline_query("query")
        .expect_reply("1")
        .send_video()
        .send_audio()
        .send_voice()
        .send_photo_with(vec![factory::photo_size("image")])
        .expect_reply("4")
        .run_with(
            &bot,
            || {
                created += 1;
                0
            },
            bot.dependencies(),
        );
    assert_eq!(created, 3);
    assert_eq!(report.session(70, 7), Some(&2));
    assert_eq!(report.session(71, 7), Some(&4));
    assert_eq!(report.session(7, 7), Some(&1));
}

#[test]
fn chatless_queries_and_anonymous_posts_do_not_reuse_the_last_group_user() {
    let f = Factory {
        user_id: 5,
        chat_id: -42,
        chat_type: "group".into(),
        ..Factory::default()
    };
    let mut callback = f.callback(3, "inline");
    let query = callback.callback_query.as_mut().expect("query");
    query.message = None;
    query.inline_message_id = Some("inline-message".into());
    let mut anonymous = f.message(4, "anonymous");
    anonymous.from = None;
    let mut channel = f.message(5, "channel");
    channel.sender_chat =
        Some(serde_json::from_value(json!({"id": -99, "type":"channel"})).expect("channel"));
    let bot = Bot::new(Calls::default()).plugin(Counter);
    let report = conversation()
        .in_chat(-42, "group")
        .as_user(5)
        .send("group post")
        .send_inline_query("inline")
        .expect_reply("1")
        .send_update(callback)
        .expect_reply("2")
        .send_message(anonymous)
        .expect_reply("1")
        .send_message(channel)
        .expect_reply("1")
        .run_with(&bot, || 0, bot.dependencies());
    assert_eq!(report.session(-42, 5), Some(&1));
    assert_eq!(report.session(5, 5), Some(&2));
    assert_eq!(report.session(-42, -42), Some(&1));
    assert_eq!(report.session(-42, -99), Some(&1));
}

struct YieldOnce;

impl Plugin<(), (), ()> for YieldOnce {
    async fn handle(&self, _: Context<'_, (), ()>) -> Result<Change<()>, ()> {
        let mut first = true;
        poll_fn(|cx| {
            if first {
                first = false;
                cx.waker().wake_by_ref();
                Poll::Pending
            } else {
                Poll::Ready(Ok(Change::Handled))
            }
        })
        .await
    }
}

#[test]
fn async_runner_awaits_a_pending_turn_before_checking() {
    let bot = Bot::new(()).plugin(YieldOnce);
    let calls = Calls::default();
    let script = conversation().send("wait").expect_outcome(Outcome::Handled);
    let mut run = pin!(script.try_run_with(&bot, || (), &calls));
    let mut cx = TaskContext::from_waker(Waker::noop());
    assert!(run.as_mut().poll(&mut cx).is_pending());
    assert!(matches!(run.poll(&mut cx), Poll::Ready(Ok(_))));
}

#[test]
#[should_panic(expected = "try_run_with(...).await")]
fn synchronous_runner_reports_the_async_alternative() {
    let bot = Bot::new(()).plugin(YieldOnce);
    conversation()
        .send("wait")
        .run_with(&bot, || (), &Calls::default());
}

#[test]
fn private_messages_and_inline_queries_have_distinct_owners() {
    let bot = Bot::new(Calls::default()).plugin(Counter);
    let script = || {
        conversation()
            .as_user(7)
            .in_chat(7, "private")
            .send("private")
            .expect_reply("1")
            .send_inline_query("inline")
    };

    let report = script()
        .expect_reply("1")
        .run_with(&bot, || 0, bot.dependencies());
    assert_eq!(
        report.session_by_key(&SessionKey::ChatSender(7, 7)),
        Some(&1)
    );
    assert_eq!(report.session_by_key(&SessionKey::User(7)), Some(&1));
    assert_eq!(report.session(7, 7), Some(&1));

    let shared =
        script()
            .session_key(by_user)
            .expect_reply("2")
            .run_with(&bot, || 0, bot.dependencies());
    assert_eq!(shared.session_by_key(&7), Some(&2));
}

#[test]
fn missing_session_key_fails_before_initialization() {
    let bot = Bot::new(Calls::default()).plugin(Counter);
    let script = conversation()
        .session_key(by_chat)
        .send_inline_query("inline");
    let error =
        complete(script.try_run_with(&bot, || panic!("unexpected session"), bot.dependencies()))
            .expect_err("no chat for an inline query")
            .to_string();
    assert!(error.contains("no session key"));
    assert!(error.contains(file!()));
}

#[test]
fn malformed_updates_explain_the_missing_key() {
    let f = Factory::default();
    let mut empty = f.text(42, "empty");
    empty.message = None;
    let mut conflict = f.text(43, "ambiguous");
    conflict.edited_message = conflict.message.clone();
    for (update, reason) in [
        (empty, "no event payload"),
        (conflict, "conflicting event fields"),
    ] {
        let id = update.update_id;
        let error = failure(conversation().send_update(update));
        assert!(error.contains(&format!("turn 1 (update {id})")));
        assert!(error.contains(reason));
        assert!(error.contains(file!()));
    }
}
