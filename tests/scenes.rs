//! An application built with the public API. The same plugins accept a real client or a fake.

extern crate alloc;

#[path = "../examples/shared/profile.rs"]
pub mod profile;

use std::future::ready;
use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context as TaskContext, Waker};

use profile::Profile;
use relega::bot::{Bot, Change, ChatActor, Context, Outcome, Plugin, Program, Provides};
use relega::scene::Transition::Stay;
use relega::telegram::ChatId;
use relega::telegram::client::{Execute, requests::SendMessage};
use relega::telegram::model::{Message, Update};
use relega::telegram::{text_scene, text_scene_with};
use relega_testing::{complete, conversation};
use serde_json::json;

#[derive(Default, Debug)]
struct Session {
    profile: Profile,
    visits: u32,
}

struct Services<A> {
    api: A,
    help: HelpText,
}

struct HelpText(&'static str);

impl<A> Provides<HelpText> for Services<A> {
    fn provide(&self) -> &HelpText {
        &self.help
    }
}

fn registration<A: Execute<SendMessage>>() -> impl Plugin<Session, A::Error, Services<A>> {
    text_scene_with(
        |services: &Services<A>| &services.api,
        |session: &Session, text| {
            session
                .profile
                .step(text.trim())
                .map_state(|profile| Session {
                    profile,
                    ..*session
                })
        },
    )
}

/// This plugin can be reused with any session type.
struct Help;

impl<S: Sync, A: Execute<SendMessage>> Plugin<S, A::Error, Services<A>> for Help {
    async fn handle(&self, ctx: Context<'_, S, Services<A>>) -> Result<Change<S>, A::Error> {
        let Some(msg) = ctx
            .update
            .message
            .as_deref()
            .filter(|m| m.text.as_deref() == Some("/help"))
        else {
            return Ok(Change::Pass);
        };
        let HelpText(text) = ctx.deps.provide();
        ctx.deps
            .api
            .execute(SendMessage::in_context(msg, *text))
            .await?;
        Ok(Change::Handled)
    }
}

fn app<A>(api: A) -> impl Program<Session, A::Error, Services<A>>
where
    A: Execute<SendMessage> + Send,
    A::Error: Send,
{
    Bot::new(Services {
        api,
        help: HelpText("Commands /name and /cancel"),
    })
    .plugin((registration(), Help))
}

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<SendMessage>>,
}

impl Execute<SendMessage> for Fake {
    type Error = &'static str;

    fn execute(&self, request: SendMessage) -> impl Future<Output = Result<Message, Self::Error>> {
        let response = json!({
            "message_id": 8, "date": 123,
            "chat": { "id": request.chat_id, "type": "private" }
        });
        self.calls.lock().expect("call log").push(request);
        ready(serde_json::from_value(response).map_err(|_| "invalid fake response"))
    }
}

struct Offline;

impl Execute<SendMessage> for Offline {
    type Error = &'static str;

    fn execute(&self, _: SendMessage) -> impl Future<Output = Result<Message, Self::Error>> {
        ready(Err("offline"))
    }
}

fn incoming(chat: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": 10, "message": {
            "message_id": 1, "date": 1,
            "chat": { "id": chat, "type": "private" }, "text": text
        }
    }))
    .expect("valid Telegram input")
}

#[test]
fn two_actors_share_the_plugins_but_have_independent_sessions() {
    let source = app(Fake::default());
    let mut ann = ChatActor::new(Session {
        visits: 7,
        ..Session::default()
    });
    let mut sam = ChatActor::new(Session::default());
    let start = incoming(1, "/name");
    assert_eq!(complete(ann.receive(&source, &start)), Ok(Outcome::Changed));
    assert_eq!(
        complete(ann.receive(&source, &incoming(1, "/help"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(sam.receive(&source, &incoming(2, "yes"))),
        Ok(Outcome::Unmatched)
    );
    assert_eq!(
        complete(sam.receive(&source, &incoming(2, "/name"))),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        complete(ann.receive(&source, &incoming(1, "Anya"))),
        Ok(Outcome::Changed)
    );

    let target = app(Fake::default());
    let mut restored = ChatActor::new(ann.into_session());
    assert_eq!(
        complete(restored.receive(&target, &incoming(1, "yes"))),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        restored.session().profile,
        Profile::Saved {
            name: "Anya".into()
        }
    );
    assert_eq!(restored.session().visits, 7);
    assert_eq!(sam.session().profile, Profile::Name);

    let calls = source.dependencies().api.calls.lock().expect("call log");
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[1].text, "Commands /name and /cancel");
    assert_eq!(calls[2].chat_id, Some(ChatId::Id(2)));
    assert_eq!(calls[3].text, "Save name Anya?");

    let replies = target.dependencies().api.calls.lock().expect("call log");
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].chat_id, Some(ChatId::Id(1)));
    assert_eq!(replies[0].text, "Done");
}

#[test]
fn failed_effect_does_not_commit_the_next_state() {
    let mut actor = ChatActor::new(Session::default());
    let result = complete(actor.receive(&app(Offline), &incoming(1, "/name")));
    assert_eq!(result, Err("offline"));
    assert_eq!(actor.session().profile, Profile::Idle);
}

#[test]
fn cancellation_and_validation_are_explicit_transitions() {
    let report = conversation()
        .send("/name")
        .expect_reply("What is your name?")
        .send(" ")
        .expect_reply("Enter your name")
        .send("Anya")
        .expect_reply("Save name Anya?")
        .send("no")
        .expect_reply("Let's try again")
        .send("Anna")
        .expect_reply("Save name Anna?")
        .send("/cancel")
        .expect_reply("Cancelled")
        .expect_state(|session: &Session| session.profile == Profile::Idle)
        .run(app, Session::default);
    assert_eq!(report.calls.len(), 6);
}

#[test]
fn plugin_maps_its_error_to_the_application_type() {
    #[derive(Debug, PartialEq, Eq)]
    enum AppError {
        Telegram(&'static str),
    }
    let program = Bot::new(Services {
        api: Offline,
        help: HelpText("help"),
    })
    .plugin(registration().map_error(AppError::Telegram))
    .plugin(Help.map_error(AppError::Telegram));
    let mut actor = ChatActor::new(Session::default());
    for text in ["/name", "/help"] {
        assert_eq!(
            complete(actor.receive(&program, &incoming(1, text))),
            Err(AppError::Telegram("offline"))
        );
    }
    assert_eq!(actor.session().profile, Profile::Idle);
}

#[test]
fn cancelling_a_pending_send_releases_the_actor_without_committing() {
    use std::future::pending;

    struct Slow;
    impl Execute<SendMessage> for Slow {
        type Error = &'static str;

        fn execute(&self, _: SendMessage) -> impl Future<Output = Result<Message, Self::Error>> {
            pending()
        }
    }

    let mut actor = ChatActor::new(Session::default());
    let update = incoming(1, "/name");
    let program = app(Slow);
    {
        let turn = pin!(actor.receive(&program, &update));
        assert!(
            turn.poll(&mut TaskContext::from_waker(Waker::noop()))
                .is_pending()
        );
    }
    assert_eq!(actor.session().profile, Profile::Idle);
    assert_eq!(
        complete(actor.receive(&app(Fake::default()), &update)),
        Ok(Outcome::Changed)
    );
}

#[test]
fn scene_sends_the_encoded_request_to_the_incoming_forum_topic() {
    use std::io;

    use relega::telegram::client::{Client, Transport};
    use serde_json::Value;

    struct Forum;
    impl Transport for Forum {
        type Error = io::Error;

        fn post_json(
            &self,
            method: &'static str,
            body: Vec<u8>,
        ) -> impl Future<Output = io::Result<Vec<u8>>> {
            assert_eq!(method, "sendMessage");
            assert_eq!(
                serde_json::from_slice::<Value>(&body).expect("encoded request"),
                json!({"chat_id": -42, "message_thread_id": 17, "text": "What is your name?"})
            );
            ready(Ok(json!({"ok": true, "result": {
                "message_id": 9, "date": 1, "chat": {"id": -42, "type": "supergroup"}
            }})
            .to_string()
            .into_bytes()))
        }
    }

    let update: Update = serde_json::from_value(json!({
        "update_id": 9, "message": {
            "message_id": 8, "date": 1, "text": "/name", "is_topic_message": true,
            "message_thread_id": 17, "chat": { "id": -42, "type": "supergroup" }
        }
    }))
    .expect("forum message");
    let mut actor = ChatActor::new(Session::default());
    let outcome = complete(actor.receive(&app(Client::new(Forum)), &update)).expect("send");
    assert_eq!(outcome, Outcome::Changed);
    assert_eq!(actor.session().profile, Profile::Name);
}

#[test]
fn infers_all_bot_types_and_stops_at_the_first_claim_in_a_group() {
    let program = Bot::new(Fake::default()).plugin((
        text_scene(Profile::step),
        text_scene(|_, _| Stay("fallback")),
    ));
    let mut actor = ChatActor::new(Profile::Idle);
    for (text, expected) in [
        ("/name", Outcome::Changed),
        ("", Outcome::Handled),
        ("/other", Outcome::Handled),
    ] {
        let result = complete(actor.receive(&program, &incoming(1, text)));
        assert_eq!(result, Ok(expected));
    }
    assert_eq!(actor.session(), &Profile::Name);
    let calls = program.dependencies().calls.lock().expect("call log");
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].text, "What is your name?");
    assert_eq!(calls[1].text, "Enter your name");
    assert_eq!(calls[2].text, "fallback");
}

#[test]
fn telegram_rejection_points_at_the_input_and_shows_the_failed_request() {
    use relega_testing::mock::{error_response, routed_client};

    let (client, calls) = routed_client([("sendMessage", error_response(429, "busy"))]);
    let program = app(client);
    let result = complete(conversation().send("/name").try_run_with(
        &program,
        Session::default,
        &calls,
    ));
    let error = result.expect_err("rejected reply").to_string();
    assert!(error.contains(file!()), "{error}");
    assert!(error.contains("Telegram error 429"), "{error}");
    assert!(error.contains("What is your name?"), "{error}");
}

#[cfg(feature = "std")]
#[test]
fn choice_prompt_answers_callback_and_does_not_arm_wait_when_send_fails() {
    use relega::telegram::ChoicePrompt;
    use relega::telegram::client::requests::AnswerCallbackQuery;
    use relega::wait::ChoiceSpec;
    use relega_testing::factory::Factory;
    use relega_testing::mock::{error_response, ok_response, routed_client};

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Zone {
        Terrace,
        Hall,
    }

    #[derive(Debug, Default, Clone, PartialEq, Eq)]
    struct ChoiceState {
        selected: Option<Zone>,
    }

    struct PickZone;

    impl<A> Plugin<ChoiceState, <A as Execute<SendMessage>>::Error, A> for PickZone
    where
        A: Execute<SendMessage> + Execute<AnswerCallbackQuery> + Sync + 'static,
        <A as Execute<SendMessage>>::Error: Send + 'static,
    {
        async fn handle(
            &self,
            ctx: Context<'_, ChoiceState, A>,
        ) -> Result<Change<ChoiceState>, <A as Execute<SendMessage>>::Error> {
            let Some(msg) = ctx
                .update
                .message
                .as_deref()
                .filter(|m| m.text.as_deref() == Some("/zone"))
            else {
                return Ok(Change::Pass);
            };
            let spec = ChoiceSpec::new([("Terrace", Zone::Terrace), ("Main Hall", Zone::Hall)]);
            ChoicePrompt::new(spec, "Choose a zone:")
                .send_and_wait(
                    &ctx,
                    msg,
                    |api| api,
                    |zone: Zone, _: Context<'_, ChoiceState, A>| {
                        ready(Ok::<_, <A as Execute<SendMessage>>::Error>(Change::Set(
                            ChoiceState {
                                selected: Some(zone),
                            },
                        )))
                    },
                )
                .await?;
            Ok(Change::Handled)
        }
    }

    // 1. Happy path: sends inline keyboard, ignores invalid index, resolves domain value & answers callback.
    let (client, calls) = routed_client([
        (
            "sendMessage",
            ok_response(json!({
                "message_id": 10, "date": 1,
                "chat": { "id": 1, "type": "private" }
            })),
        ),
        ("answerCallbackQuery", ok_response(json!(true))),
    ]);
    let program = Bot::new(client).plugin(PickZone);
    let mut actor = ChatActor::new(ChoiceState::default());
    let f = Factory::default();

    assert_eq!(
        complete(actor.receive(&program, &f.command(1, "/zone"))).expect("prompt sent"),
        Outcome::Handled
    );
    assert!(actor.has_active_wait());
    assert_eq!(
        complete(actor.receive(&program, &f.callback(2, "choice:99"))).expect("miss"),
        Outcome::Unmatched
    );
    assert!(actor.has_active_wait());
    assert_eq!(
        complete(actor.receive(&program, &f.callback(3, "choice:1"))).expect("picked"),
        Outcome::Changed
    );
    assert!(!actor.has_active_wait());
    assert_eq!(actor.session().selected, Some(Zone::Hall));
    let recorded = calls.since(0);
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].method, "sendMessage");
    assert_eq!(recorded[1].method, "answerCallbackQuery");

    // 2. Prompt send failure: returns Err and leaves zero armed wait.
    let (failing, _) = routed_client([("sendMessage", error_response(500, "down"))]);
    let failing_program = Bot::new(failing).plugin(PickZone);
    let mut failing_actor = ChatActor::new(ChoiceState::default());
    assert!(complete(failing_actor.receive(&failing_program, &f.command(4, "/zone"))).is_err());
    assert!(!failing_actor.has_active_wait());
}
