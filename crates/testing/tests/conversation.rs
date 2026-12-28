//! Test the public conversation API with a small plugin and the real JSON client.

use std::future::{poll_fn, ready};
use std::pin::pin;
use std::task::{Context as TaskContext, Poll, Waker};

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::session::{SessionKey, by_chat, by_user};
use relega_telegram_client::{
    ClientError, Execute,
    requests::{CopyMessage, SendMessage},
};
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
                assert_eq!(
                    sent.reply_markup.map(|kb| (*kb).into()),
                    request.reply_markup
                );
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

#[test]
fn expect_request_verifies_exact_method_and_fields() {
    use relega_telegram_client::requests::SendMessageDraft;
    use relega_telegram_types::model::{InlineKeyboardButton, InlineKeyboardMarkup};

    struct DraftOrReply;

    impl Plugin<(), Failure, MockClient> for DraftOrReply {
        async fn handle(&self, ctx: Context<'_, (), MockClient>) -> Result<Change<()>, Failure> {
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            match msg.text.as_deref() {
                Some("/yes") => {
                    ctx.deps.execute(SendMessage::new(12, "Yes")).await?;
                }
                Some("/wrong_chat") => {
                    ctx.deps.execute(SendMessage::new(123, "Yes")).await?;
                }
                Some("/draft") => {
                    let _ = ctx
                        .deps
                        .execute(SendMessageDraft::new(12, 1).text("Yes"))
                        .await;
                }
                Some("/callback_only") => {
                    let markup = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::new("Confirm").callback_data("Yes"),
                    ]]);
                    ctx.deps
                        .execute(SendMessage::new(12, "Pick").keyboard(markup))
                        .await?;
                }
                _ => return Ok(Change::Pass),
            }
            Ok(Change::Handled)
        }
    }

    let build = |api: MockClient| Bot::new(api).plugin(DraftOrReply);

    // Exact method and fields match.
    conversation()
        .send("/yes")
        .expect_request(SendMessage::new(12, "Yes"))
        .run(build, || ());

    // Fails when recipient differs and reports exact differing field.
    let (api, calls) = mock::message_client();
    let err = complete(
        conversation()
            .send("/wrong_chat")
            .expect_request(SendMessage::new(12, "Yes"))
            .try_run_with(&build(api), || (), &calls),
    )
    .expect_err("wrong chat_id")
    .to_string();
    assert!(err.contains("chat_id: expected 12, got 123"), "{err}");

    // Fails when method differs (sendMessageDraft instead of sendMessage).
    let (api, calls) = mock::message_client();
    let err = complete(
        conversation()
            .send("/draft")
            .expect_request(SendMessage::new(12, "Yes"))
            .try_run_with(&build(api), || (), &calls),
    )
    .expect_err("wrong method")
    .to_string();
    assert!(err.contains("expected request `sendMessage`"), "{err}");
    assert!(err.contains("sendMessageDraft"), "{err}");

    // Fails when "Yes" appears only inside callback_data.
    let (api, calls) = mock::message_client();
    let err = complete(
        conversation()
            .send("/callback_only")
            .expect_request(SendMessage::new(12, "Yes"))
            .try_run_with(&build(api), || (), &calls),
    )
    .expect_err("text mismatch")
    .to_string();
    assert!(
        err.contains("text: expected \"Yes\", got \"Pick\""),
        "{err}"
    );

    // Cannot match a call from an earlier turn.
    let (api, calls) = mock::message_client();
    let err = complete(
        conversation()
            .send("/yes")
            .send("ignored")
            .expect_request(SendMessage::new(12, "Yes"))
            .try_run_with(&build(api), || (), &calls),
    )
    .expect_err("earlier turn call")
    .to_string();
    assert!(err.contains("turn 2"), "{err}");
    assert!(err.contains("no API calls"), "{err}");
}

#[test]
fn isolated_plugin_and_stub_client_cover_body_matching_delays_and_drops() {
    use relega_telegram_client::Outcome as ClientOutcome;
    use relega_telegram_client::requests::GetUpdates;
    use relega_testing::{Gate, mock::StubAction, mock::stub, run_plugin};

    // 1. Isolated plugin without dependencies or Bot wrapper.
    struct EchoCount;
    impl Plugin<u32, (), ()> for EchoCount {
        fn handle(
            &self,
            ctx: Context<'_, u32, ()>,
        ) -> impl Future<Output = Result<Change<u32>, ()>> {
            let outcome = match ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
            {
                Some("/inc") => Change::Set(ctx.session + 1),
                _ => Change::Pass,
            };
            ready(Ok(outcome))
        }
    }
    let f = Factory::default();
    assert_eq!(
        run_plugin(&EchoCount, &4, &(), &f.command(1, "inc")),
        Ok(Change::Set(5))
    );
    assert_eq!(
        run_plugin(&EchoCount, &4, &(), &f.text(2, "noop")),
        Ok(Change::Pass)
    );

    // 2. Stub client matching by method+body, delayed response via Gate, dropped connection,
    // and reusable Calls journal.
    let shared_calls = Calls::default();
    let gate = Gate::new();
    let (client, calls) = stub()
        .with_calls(shared_calls.clone())
        .on_request(SendMessage::new(7, "drop"), StubAction::DropConnection)
        .on_match(
            |call| call.method == "sendMessage" && call.body["text"] == "slow",
            StubAction::respond(mock::ok_response(json!({
                "message_id": 50, "date": 1,
                "chat": {"id": 7, "type": "private"},
                "text": "slow"
            })))
            .delayed(gate.clone()),
        )
        .on_method("getUpdates", StubAction::DropConnection)
        .build();

    // Dropped sendMessage -> Outcome::Unknown after recording the attempt.
    let err = complete(client.execute(SendMessage::new(7, "drop"))).expect_err("dropped");
    assert_eq!(err.outcome(), ClientOutcome::Unknown);

    // Dropped getUpdates -> Outcome::Transient.
    let err = complete(client.execute(GetUpdates::new())).expect_err("dropped poll");
    assert_eq!(err.outcome(), ClientOutcome::Transient);

    // Delayed response suspends until Gate releases.
    let mut delayed = pin!(client.execute(SendMessage::new(7, "slow")));
    let mut cx = TaskContext::from_waker(Waker::noop());
    assert!(delayed.as_mut().poll(&mut cx).is_pending());
    assert_eq!(gate.entered_count(), 1);
    gate.release();
    let msg = match delayed.as_mut().poll(&mut cx) {
        Poll::Ready(Ok(msg)) => msg,
        other => panic!("expected delayed response after release, got {other:?}"),
    };
    assert_eq!(msg.message_id, 50);

    // Reusable Calls journal captured all three attempts in order.
    assert_eq!(shared_calls.len(), 3);
    assert_eq!(calls.len(), 3);
    assert!(factory::bot(1).is_bot);
    assert_eq!(factory::user(9).id, 9);
    assert_eq!(factory::chat(-10, "supergroup").id, -10);
    assert_eq!(
        factory::raw_update(77, json!({"future_event": {"x": 7}})).update_id,
        77
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end test covering click, click_nth, capture, edit replay, as_user, and diagnostics"
)]
fn label_clicks_disambiguation_capture_replay_as_user_and_forged_callbacks() {
    use std::sync::{Arc, Mutex};

    use relega_telegram_client::requests::{AnswerCallbackQuery, EditMessageText};
    use relega_telegram_types::model::{
        InlineKeyboardButton, InlineKeyboardMarkup, MaybeInaccessibleMessage,
    };
    use relega_testing::ButtonSlot;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct SeenClick {
        query_id: String,
        chat_id: Option<i64>,
        user_id: i64,
        message_id: Option<i64>,
        data: String,
    }

    struct ClickBot {
        api: MockClient,
        seen: Arc<Mutex<Vec<SeenClick>>>,
    }

    impl Plugin<(), Failure, ClickBot> for ClickBot {
        async fn handle(&self, ctx: Context<'_, (), ClickBot>) -> Result<Change<()>, Failure> {
            if let Some(cb) = &ctx.update.callback_query {
                let data = cb.data.clone().unwrap_or_default();
                let mid = cb.message.as_deref().map(|m| match m {
                    MaybeInaccessibleMessage::Message(msg) => msg.message_id,
                    MaybeInaccessibleMessage::Inaccessible(msg) => msg.message_id,
                    _ => 0,
                });
                ctx.deps.seen.lock().expect("seen").push(SeenClick {
                    query_id: cb.id.clone(),
                    chat_id: by_chat(ctx.update),
                    user_id: cb.from.id,
                    message_id: mid,
                    data: data.clone(),
                });
                ctx.deps
                    .api
                    .execute(AnswerCallbackQuery::new(cb.id.clone()).text(data.clone()))
                    .await?;
                if data == "yes:v1"
                    && let Some(message_id) = mid
                {
                    let kb_v2 = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::new("Confirm").callback_data("confirm:v2"),
                    ]]);
                    let chat_id = by_chat(ctx.update).unwrap_or(cb.from.id);
                    ctx.deps
                        .api
                        .execute(
                            EditMessageText::new()
                                .text("Edited")
                                .chat_id(chat_id)
                                .message_id(message_id)
                                .reply_markup(kb_v2),
                        )
                        .await?;
                }
                return Ok(Change::Handled);
            }
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            match msg.text.as_deref() {
                Some("/ask") => {
                    let kb = InlineKeyboardMarkup::new(vec![
                        vec![
                            InlineKeyboardButton::new("Yes").callback_data("yes:v1"),
                            InlineKeyboardButton::new("No").callback_data("no:v1"),
                        ],
                        vec![
                            InlineKeyboardButton::new("Pick").callback_data("pick:0"),
                            InlineKeyboardButton::new("Pick").callback_data("pick:1"),
                        ],
                    ]);
                    ctx.deps
                        .api
                        .execute(SendMessage::in_context(msg, "Choose").keyboard(kb))
                        .await?;
                    Ok(Change::Handled)
                }
                _ => Ok(Change::Pass),
            }
        }
    }

    let seen = Arc::new(Mutex::new(Vec::new()));
    let (api, calls) = mock::interactive_client();
    let bot = Bot::new(ClickBot {
        api: api.clone(),
        seen: Arc::clone(&seen),
    })
    .plugin(ClickBot {
        api,
        seen: Arc::clone(&seen),
    });

    let old_yes = ButtonSlot::new();
    let second_pick = ButtonSlot::new();
    conversation()
        .in_chat(-50, "supergroup")
        .as_user(101)
        .send("/ask")
        .capture_button("Yes", &old_yes)
        .capture_button_nth("Pick", 1, &second_pick)
        // Disambiguate duplicate label via click_nth
        .click_nth("Pick", 1)
        .expect_api_call("answerCallbackQuery", "pick:1")
        // Switch author via as_user and click unique label -> edits keyboard to v2
        .as_user(202)
        .click("Yes")
        .expect_api_call("answerCallbackQuery", "yes:v1")
        .expect_api_call("editMessageText", "Edited")
        // Click the new edited button
        .click("Confirm")
        .expect_api_call("answerCallbackQuery", "confirm:v2")
        // Replay captured old button after edit with fresh query_id and another author
        .as_user(303)
        .click_captured(&old_yes)
        .expect_api_call("answerCallbackQuery", "yes:v1")
        .click_captured(&second_pick)
        .expect_api_call("answerCallbackQuery", "pick:1")
        // Raw forged callback payload still works via send_callback
        .send_callback("forged:payload")
        .expect_api_call("answerCallbackQuery", "forged:payload")
        .run_with(&bot, || (), &calls);

    let captured_yes = old_yes.get().expect("captured Yes");
    assert_eq!(captured_yes.chat_id, -50);
    assert_eq!(captured_yes.message_id, 1);
    assert_eq!(captured_yes.callback_data, "yes:v1");

    let recorded = seen.lock().expect("seen").clone();
    assert_eq!(recorded.len(), 6);
    assert_eq!(recorded[0].user_id, 101);
    assert_eq!(recorded[0].data, "pick:1");
    assert_eq!(recorded[1].user_id, 202);
    assert_eq!(recorded[1].message_id, Some(1));
    assert_eq!(recorded[3].user_id, 303);
    assert_eq!(recorded[3].message_id, Some(1));
    assert_ne!(
        recorded[1].query_id, recorded[3].query_id,
        "replayed captured button click must carry a fresh query_id"
    );
    assert_eq!(recorded[5].data, "forged:payload");

    // 0 matches diagnostic lists available labels.
    let (api_miss, calls_miss) = mock::interactive_client();
    let bot_miss = Bot::new(ClickBot {
        api: api_miss.clone(),
        seen: Arc::new(Mutex::new(Vec::new())),
    })
    .plugin(ClickBot {
        api: api_miss,
        seen: Arc::new(Mutex::new(Vec::new())),
    });
    let err_zero = complete(conversation().send("/ask").click("Missing").try_run_with(
        &bot_miss,
        || (),
        &calls_miss,
    ))
    .expect_err("0 matches must fail")
    .to_string();
    assert!(
        err_zero.contains("no button with label \"Missing\""),
        "{err_zero}"
    );
    assert!(err_zero.contains("\"Yes\""), "{err_zero}");
    assert!(err_zero.contains("\"Pick\""), "{err_zero}");

    // >=2 matches diagnostic lists available labels and suggests click_nth.
    let err_ambig = complete(conversation().send("/ask").click("Pick").try_run_with(
        &bot_miss,
        || (),
        &calls_miss,
    ))
    .expect_err("ambiguous label must fail")
    .to_string();
    assert!(
        err_ambig.contains("ambiguous button label \"Pick\" matched 2 buttons"),
        "{err_ambig}"
    );
    assert!(err_ambig.contains("click_nth"), "{err_ambig}");
    assert!(err_ambig.contains("\"Yes\""), "{err_ambig}");

    // Out-of-range click_nth diagnostic lists count and available labels.
    let err_oob = complete(
        conversation()
            .send("/ask")
            .click_nth("Pick", 2)
            .try_run_with(&bot_miss, || (), &calls_miss),
    )
    .expect_err("out-of-range occurrence must fail")
    .to_string();
    assert!(
        err_oob.contains("occurrence 2 not found (matched 2"),
        "{err_oob}"
    );
    assert!(err_oob.contains("\"Pick\""), "{err_oob}");

    // `click_captured` preserves the captured button's original `chat_id` even after `in_chat` changes.
    let (api_chat, calls_chat) = mock::interactive_client();
    let seen_chats = Arc::new(Mutex::new(Vec::new()));
    let bot_chat = Bot::new(ClickBot {
        api: api_chat.clone(),
        seen: Arc::clone(&seen_chats),
    })
    .plugin(ClickBot {
        api: api_chat,
        seen: Arc::clone(&seen_chats),
    });
    let captured_in_10 = ButtonSlot::new();
    conversation()
        .in_chat(10, "private")
        .as_user(101)
        .send("/ask")
        .capture_button("Yes", &captured_in_10)
        .in_chat(99, "supergroup")
        .click_captured(&captured_in_10)
        .run_with(&bot_chat, || (), &calls_chat);
    let captured_click = seen_chats
        .lock()
        .expect("seen")
        .last()
        .cloned()
        .expect("captured click");
    assert_eq!(captured_click.chat_id, Some(10));
    assert_eq!(captured_click.message_id, Some(1));
    assert_eq!(captured_click.data, "yes:v1");
    // Verify the captured handle itself records chat 10 (not chat 99).
    assert_eq!(captured_in_10.get().expect("handle").chat_id, 10);
}
