//! Exercise the same static feature as the runnable example, through `Plugin` and `ChatActor`.

#[path = "../../examples/admin_feature/admin.rs"]
mod admin;
mod confirmation;
mod conversation;
#[path = "../../examples/admin_feature/support.rs"]
mod support;

use relega::bot::{Bot, ChatActor, Outcome, Plugin, Program};
use relega::telegram::model::{Message, Update};
use relega::telegram::router::{Router, Text, command, exact, on_message, text};
use serde_json::json;

use admin::{Media, Turn, admin_feature, typing};
use support::{Chat, Failure, Services, callback_click, complete, incoming};

fn services() -> Services {
    let services = Services::default();
    *services.collection.lock().expect("rights") = Some(42);
    services
}

async fn echo(Text(body): Text, chat: Chat) -> Turn {
    chat.reply(body).await
}

fn app() -> impl Plugin<Media, Failure, Services> {
    (admin_feature(), Router::new().on(text, echo))
}

fn receive(
    program: &impl Program<Media, Failure, Services>,
    actor: &mut ChatActor<Media>,
    update: &Update,
) -> (Result<Outcome, Failure>, Vec<String>) {
    let result = complete(actor.receive(program, update));
    (result, program.dependencies().api.take())
}

fn run(
    plugin: impl Plugin<Media, Failure, Services>,
    sender: i64,
    kind: &str,
    body: &str,
) -> (Result<(), Failure>, Vec<String>) {
    let program = Bot::new(services()).plugin(plugin);
    let mut actor = ChatActor::new(Media::Idle);
    let (result, calls) = receive(&program, &mut actor, &incoming(10, sender, kind, body));
    (result.map(|_| ()), calls)
}

#[test]
fn command_has_typed_arguments_and_runs_inside_middleware_once() {
    let (result, calls) = run(app(), 1, "private", "/media@Demo_Bot\nSummer");
    assert_eq!(result, Ok(()));
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "Send a photo for album \"Summer\"",
            "typing:stop"
        ]
    );
}

#[test]
fn exact_text_is_an_alternative_to_the_command_and_requires_confirmation() {
    let (result, calls) = run(app(), 1, "private", "Remove all");
    assert_eq!(result, Ok(()));
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "Delete all media from collection #42?",
            "typing:stop"
        ]
    );
}

#[test]
fn deny_is_terminal_and_does_not_run_typing_or_echo() {
    for input in ["/media", "Remove all"] {
        let (result, calls) = run(app(), 2, "private", input);
        assert_eq!(result, Ok(()));
        assert_eq!(calls, ["rights", "No media permissions"], "input {input}");
    }
}

#[test]
fn scope_miss_and_unrelated_input_fall_through_without_effects_in_media() {
    for (sender, kind, body) in [
        (3, "private", "Remove all"),
        (1, "group", "Remove all"),
        (2, "private", "Hello"),
    ] {
        let (result, calls) = run(app(), sender, kind, body);
        assert_eq!(result, Ok(()));
        assert_eq!(calls, [body], "sender {sender}, chat {kind}");
    }
    assert_eq!(
        run(app(), 1, "private", "/media@else_bot"),
        (Ok(()), vec![])
    );
}

#[test]
fn unavailable_policy_is_an_error_and_never_grants_access() {
    let (result, calls) = run(app(), 4, "private", "Remove all");
    assert_eq!(result, Err(Failure::RightsUnavailable));
    assert_eq!(calls, ["rights"]);
}

#[test]
fn middleware_sees_handler_failure_without_falling_through() {
    let router = Router::new()
        .on(exact("fail"), echo)
        .layer(typing)
        .on(text, echo);
    let (result, calls) = run(router, 1, "private", "fail");
    assert_eq!(result, Err(Failure::SendFailed));
    assert_eq!(calls, ["typing:start", "fail", "typing:stop"]);
}

#[test]
fn earlier_broad_handler_shadows_a_mount() {
    let router = Router::new()
        .on(text, echo)
        .mount(Router::new().on(exact("Remove all"), echo).layer(typing));
    assert_eq!(run(router, 1, "private", "Remove all").1, ["Remove all"]);
}

#[test]
fn a_handler_can_capture_owned_configuration_and_run_more_than_once() {
    let title = String::from("Bot");
    let router = Router::new().on(text, move |Text(body): Text, chat: Chat| {
        chat.reply(format!("{title} · {body}"))
    });
    let bot = Bot::new(services()).plugin(router);
    let mut actor = ChatActor::new(Media::Idle);
    for input in ["A", "B"] {
        let (_, calls) = receive(&bot, &mut actor, &incoming(11, 1, "private", input));
        assert_eq!(calls, [format!("Bot · {input}")]);
    }
}

#[test]
fn returning_a_reply_sends_only_the_selected_draft() {
    let router = Router::new().on(text, |Text(body): Text, chat: Chat| async move {
        let draft = chat.send("discard");
        drop(draft);
        chat.reply(body).await
    });
    let (result, calls) = run(router, 1, "private", "Hello");
    assert_eq!(result, Ok(()));
    assert_eq!(calls, ["Hello"]);
}

#[test]
fn command_entity_can_follow_formatting_and_must_end_at_a_boundary() {
    let mut msg: Message = serde_json::from_value(json!({
        "message_id": 1, "date": 10, "chat": {"id": 20, "type": "private"},
        "text": "/media 🌊",
        "entities": [
            {"type": "bold", "offset": 0, "length": 9},
            {"type": "bot_command", "offset": 0, "length": 6}
        ]
    }))
    .expect("formatted command");
    let payload = command("media")
        .match_message(&msg)
        .expect("command under formatting");
    assert_eq!(payload.args, "🌊");
    assert!(text().match_message(&msg).is_none());
    msg.text = Some("/media_extra".into());
    assert!(command("media").match_message(&msg).is_none());
}

#[test]
fn upload_accepts_a_photo_only_at_the_right_stage_and_passes_unrelated_text() {
    let bot = Bot::new(services()).plugin(app());
    let mut actor = ChatActor::new(Media::Idle);
    let photo: Update = serde_json::from_value(json!({
        "update_id": 13, "message": {
            "message_id": 4, "date": 12, "chat": {"id": 20, "type": "private"},
            "from": {"id": 1, "is_bot": false, "first_name": "A"},
            "photo": [
                {"file_id": "thumb", "file_unique_id": "a", "width": 20, "height": 20},
                {"file_id": "large", "file_unique_id": "b", "width": 500, "height": 500}
            ]
        }
    }))
    .expect("photo");
    assert_eq!(
        receive(&bot, &mut actor, &photo),
        (Ok(Outcome::Unmatched), vec![])
    );
    let ask = incoming(11, 1, "private", "/media Summer");
    assert_eq!(receive(&bot, &mut actor, &ask).0, Ok(Outcome::Changed));
    let other = incoming(12, 1, "private", "Hello");
    assert_eq!(receive(&bot, &mut actor, &other).1, ["Hello"]);
    assert!(matches!(actor.session(), Media::Upload { album, .. } if album == "Summer"));
    let (result, calls) = receive(&bot, &mut actor, &photo);
    assert_eq!(result, Ok(Outcome::Changed));
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "save:42:Summer:large",
            "Photo saved",
            "typing:stop"
        ]
    );
    assert_eq!(actor.session(), &Media::Idle);
    assert_eq!(
        *bot.dependencies().audit.0.lock().expect("audit"),
        [true, true]
    );
}

#[test]
fn upload_accepts_assembled_album_and_saves_every_photo() {
    use relega::scope::TurnScope;
    use relega::telegram::album::IncomingAlbum;
    use relega::telegram::update::Initiator;

    let bot = Bot::new(services()).plugin(app());
    let mut actor = ChatActor::new(Media::Idle);
    assert_eq!(
        receive(&bot, &mut actor, &incoming(11, 1, "private", "/media Trip")).0,
        Ok(Outcome::Changed)
    );
    let msg1: Message = serde_json::from_value(json!({
        "message_id": 20, "date": 12, "chat": {"id": 20, "type": "private"},
        "from": {"id": 1, "is_bot": false, "first_name": "A"},
        "media_group_id": "mg-trip",
        "photo": [{"file_id": "p1", "file_unique_id": "u1", "width": 100, "height": 100}]
    }))
    .expect("p1");
    let msg2: Message = serde_json::from_value(json!({
        "message_id": 21, "date": 12, "chat": {"id": 20, "type": "private"},
        "from": {"id": 1, "is_bot": false, "first_name": "A"},
        "media_group_id": "mg-trip",
        "photo": [{"file_id": "p2", "file_unique_id": "u2", "width": 100, "height": 100}]
    }))
    .expect("p2");
    let lead_update: Update = serde_json::from_value(json!({
        "update_id": 14,
        "message": msg1,
    }))
    .expect("lead update");
    let scope = TurnScope::new();
    scope.insert(IncomingAlbum {
        media_group_id: String::from("mg-trip"),
        chat_id: 20,
        sender: Initiator::User(1),
        message_thread_id: None,
        business_connection_id: None,
        lead_update_id: 14,
        messages: vec![msg1, msg2],
    });
    let outcome = complete(actor.receive_with_scope(&bot, &lead_update, scope));
    let calls = bot.dependencies().api.take();
    assert_eq!(outcome, Ok(Outcome::Changed));
    assert_eq!(
        calls,
        [
            "rights",
            "typing:start",
            "save:42:Trip:p1",
            "save:42:Trip:p2",
            "Album saved (2 photos)",
            "typing:stop"
        ]
    );
    assert_eq!(actor.session(), &Media::Idle);
}

#[test]
fn outer_layer_observes_denial_and_errors_but_never_a_miss() {
    let bot = Bot::new(services()).plugin(app());
    let mut actor = ChatActor::new(Media::Idle);
    for (sender, body) in [(1, "other"), (2, "/media"), (4, "/media")] {
        let _ = receive(&bot, &mut actor, &incoming(10, sender, "private", body));
    }
    assert_eq!(
        *bot.dependencies().audit.0.lock().expect("audit"),
        [true, false]
    );
    assert_eq!(actor.session(), &Media::Idle);
}

#[test]
fn scene_matching_needs_no_session_clone_or_explicit_bot_types() {
    use std::convert::Infallible;
    use std::sync::Mutex;

    use relega::bot::Change;
    use relega::{Scene, impl_scene};

    #[derive(Scene)]
    enum Form {
        Waiting(Mutex<String>),
    }

    async fn accept(_: Text) -> Result<Change<Form>, Infallible> {
        Ok(Change::Handled)
    }

    let bot = Bot::new(()).plugin(impl_scene! {
        Form { Waiting => { text => accept } }
    });
    let mut actor = ChatActor::new(Form::Waiting(Mutex::new("payload".into())));
    let update = incoming(13, 1, "private", "ready");
    assert_eq!(complete(actor.receive(&bot, &update)), Ok(Outcome::Handled));
    let Form::Waiting(value) = actor.into_session();
    assert_eq!(value.into_inner().expect("data"), "payload");
}

#[test]
fn typed_condition_uses_the_installed_admin_list() {
    let mut deps = services();
    deps.admins.0 = [2].into();
    let bot = Bot::new(deps).plugin(app());
    let mut actor = ChatActor::new(Media::Idle);
    let update = incoming(14, 1, "private", "Remove all");
    assert_eq!(receive(&bot, &mut actor, &update).1, ["Remove all"]);
    assert!(bot.dependencies().audit.0.lock().expect("audit").is_empty());
}

#[test]
fn telegram_matchers_infer_message_fields_without_type_annotations() {
    use relega::bot::Change;
    use relega::impl_scene;

    fn direct() -> impl Plugin<Media, Failure, Services> {
        Router::new().on(on_message(|msg| msg.text.clone()), |_: String| async {
            Ok(Change::Handled)
        })
    }

    fn staged() -> impl Plugin<Media, Failure, Services> {
        impl_scene! {
            Media { Idle => { on_message(|msg| msg.text.clone()) => |_: String| async { Ok(Change::Handled) } } }
        }
    }

    let mut actor = ChatActor::new(Media::Idle);
    let update = incoming(13, 1, "private", "ready");
    let direct = Bot::new(services()).plugin(direct());
    let staged = Bot::new(services()).plugin(staged());
    assert_eq!(
        receive(&direct, &mut actor, &update).0,
        Ok(Outcome::Handled)
    );
    assert_eq!(
        receive(&staged, &mut actor, &update).0,
        Ok(Outcome::Handled)
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end verification of #[scene(name)], automatic stage RouteMatch paths, inline `as` override, wildcard `_`, and `on_result` arms"
)]
fn scene_derive_name_stage_paths_inline_override_wildcard_and_on_result() {
    use std::convert::Infallible;
    use std::sync::{Arc, Mutex};

    use relega::bot::{Change, Context, Provides};
    use relega::scope::TurnScope;
    use relega::telegram::router::{
        Access, Command, CommandArgsError, FromContext, Grant, Res, RouteMatch, command,
        command_args,
    };
    use relega::{Scene, impl_scene};

    type RouteLog = Arc<Mutex<Vec<(Vec<String>, String)>>>;

    #[derive(Scene, Default, Debug, PartialEq, Eq)]
    enum Wizard {
        #[default]
        StepOne,
        StepTwo,
    }

    struct Spy(Option<RouteMatch>);
    impl<D: Sync> FromContext<Wizard, D> for Spy {
        fn from_context(ctx: &Context<'_, Wizard, D>, _: &Update) -> Self {
            Self(ctx.scope().get::<RouteMatch>())
        }
    }

    #[derive(Clone)]
    struct LogDeps(RouteLog);
    impl Provides<RouteLog> for LogDeps {
        fn provide(&self) -> &RouteLog {
            &self.0
        }
    }

    async fn on_limit(
        val: u32,
        grant: Grant<i64>,
        Spy(rm): Spy,
        Res(log): Res<RouteLog>,
    ) -> Result<Change<Wizard>, Infallible> {
        log.lock().expect("log").push((
            rm.expect("rm").group_path,
            format!("limit={val}:g={}", grant.get()),
        ));
        Ok(Change::Set(Wizard::StepTwo))
    }

    // 1. `#[scene(name = "admin_media")]` sets `Media::NAME` and records `admin_media/<Stage>` in `RouteMatch`!
    assert_eq!(Media::NAME, "admin_media");
    let bot = Bot::new(services()).plugin(app());
    let mut media_actor = ChatActor::new(Media::Idle);
    let scope = TurnScope::new();
    let outcome = complete(media_actor.receive_with_scope(
        &bot,
        &incoming(1, 1, "private", "/media Trip"),
        scope.clone(),
    ));
    assert_eq!(outcome, Ok(Outcome::Changed));
    let route = scope
        .get::<RouteMatch>()
        .expect("RouteMatch recorded for admin_feature");
    assert_eq!(route.group_path, vec!["admin_media", "Idle"]);

    // 2. Default `#[derive(Scene)]` uses enum name; `impl_scene! { ... as "override" }` overrides it;
    //    `_ => { ... }` shares `Grant` across stages without pushing a stage segment;
    //    `matcher => ok else err` and `matcher => { Ok => ..., Err => ... }` both expand to `.on_result`.
    assert_eq!(Wizard::NAME, "Wizard");

    let seen: RouteLog = Arc::new(Mutex::new(Vec::new()));
    let s1 = Arc::clone(&seen);
    let s2 = Arc::clone(&seen);
    let s3 = Arc::clone(&seen);
    let s4 = Arc::clone(&seen);
    let s5 = Arc::clone(&seen);

    let scene_router = impl_scene! {
        Wizard as "wizard_v2" {
            StepOne => {
                command_args::<u32>("limit") => on_limit else move |err: CommandArgsError, Spy(rm): Spy| {
                    let s = Arc::clone(&s1);
                    async move {
                        s.lock().expect("log").push((rm.expect("rm").group_path, format!("err:{err}")));
                        Ok(Change::Handled)
                    }
                },
            },
            StepTwo => {
                command_args::<u32>("cap") => {
                    Ok => move |val: u32, grant: Grant<i64>, Spy(rm): Spy| {
                        let s = Arc::clone(&s2);
                        async move {
                            s.lock().expect("log").push((rm.expect("rm").group_path, format!("cap={val}:g={}", grant.get())));
                            Ok(Change::Handled)
                        }
                    },
                    Err => move |_: CommandArgsError, Spy(rm): Spy| {
                        let s = Arc::clone(&s3);
                        async move {
                            s.lock().expect("log").push((rm.expect("rm").group_path, String::from("cap_err")));
                            Ok(Change::Handled)
                        }
                    },
                },
            },
            _ => {
                command("ping") => move |_: Command, grant: Grant<i64>, Spy(rm): Spy| {
                    let s = Arc::clone(&s4);
                    async move {
                        s.lock().expect("log").push((rm.expect("rm").group_path, format!("ping:g={}", grant.get())));
                        Ok(Change::Handled)
                    }
                },
            },
        }
    }
    .authorize(
        |()| async { Ok::<Access<i64, ()>, Infallible>(Access::Allow(99)) },
        |()| async { Ok(Change::Handled) },
    );

    let wiz_bot = Bot::new(LogDeps(Arc::clone(&s5))).plugin(scene_router);
    let mut wiz = ChatActor::new(Wizard::StepOne);
    assert_eq!(
        complete(wiz.receive(&wiz_bot, &incoming(1, 1, "private", "/limit nope"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(wiz.receive(&wiz_bot, &incoming(2, 1, "private", "/limit 7"))),
        Ok(Outcome::Changed)
    );
    assert_eq!(
        complete(wiz.receive(&wiz_bot, &incoming(3, 1, "private", "/ping"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(wiz.receive(&wiz_bot, &incoming(4, 1, "private", "/cap bad"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(wiz.receive(&wiz_bot, &incoming(5, 1, "private", "/cap 12"))),
        Ok(Outcome::Handled)
    );

    let entries = seen.lock().expect("log").clone();
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[0].0, vec!["wizard_v2", "StepOne"]);
    assert!(entries[0].1.starts_with("err:"));
    assert_eq!(
        entries[1],
        (
            vec!["wizard_v2".into(), "StepOne".into()],
            "limit=7:g=99".into()
        )
    );
    assert_eq!(
        entries[2],
        (vec!["wizard_v2".into()], "ping:g=99".into()),
        "wildcard `_ =>` shares Grant and omits stage segment"
    );
    assert_eq!(
        entries[3],
        (vec!["wizard_v2".into(), "StepTwo".into()], "cap_err".into())
    );
    assert_eq!(
        entries[4],
        (
            vec!["wizard_v2".into(), "StepTwo".into()],
            "cap=12:g=99".into()
        )
    );
}
