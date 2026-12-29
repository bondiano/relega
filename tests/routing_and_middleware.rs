//! Integration tests for declaration-order routing, nested groups, matchers, static
//! dependency injection, typed command arguments, middleware ordering, panic recovery,
//! rate limiting, authorization grants, and role caching.

use std::convert::Infallible;
use std::future::Ready;
use std::mem;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega::bot::{Actor, Bot, Change, ChatActor, Context, Outcome, Program, Provides};
use relega::middleware::{
    ManualMillisClock, PanicInfo, SharedRateLimiter, catch_panic, filter_layer, logging, on_error,
    rate_limit,
};
use relega::rate_limit::RateLimitConfig;
use relega::scope::TurnScope;
use relega::telegram::client::ClientError;
use relega::telegram::command_args::usage_reply;
use relega::telegram::model::{CallbackQuery, Update};
use relega::telegram::roles::{Role, RoleCache, RoleCacheKey, RoleFreshness};
#[cfg(feature = "regex")]
use relega::telegram::router::regex;
use relega::telegram::router::{
    Access, Callback, Command, FromContext, Grant, MatchContext, Matcher as _, MatcherExt as _,
    Next, Photo, Predicate as _, PredicateExt as _, Res, Routable, RouteMatch, Router, State, Text,
    allow_chats, allow_users, and, callback, callback_prefix, channel, channel_post, chat_type,
    command, command_args, command_args_for, commands, edited_message, exact, group,
    has_caption_entity, has_entity, has_media, has_spoiler, in_topic, is_auto_forward, is_forward,
    is_reply, is_topic, is_via_bot, not, or, photo, predicate, prefix, private, substring, suffix,
    supergroup, text, via_bot, web_app_data,
};
use relega::telegram::update::Initiator;
use relega_testing::complete;
use relega_testing::factory::Factory;
use relega_testing::mock::{self, MockClient};
use serde_json::json;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn push(&self, item: impl Into<String>) {
        self.0.lock().expect("log").push(item.into());
    }

    fn take(&self) -> Vec<String> {
        mem::take(&mut *self.0.lock().expect("log"))
    }
}

#[derive(Clone, Default)]
struct Deps {
    log: Log,
    collection: Arc<Mutex<i64>>,
    extra_service_flag: bool,
}

impl Provides<Log> for Deps {
    fn provide(&self) -> &Log {
        &self.log
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Session {
    limit: u32,
    stage: &'static str,
}

#[test]
fn declaration_order_broad_vs_exact_in_both_orders() {
    let f = Factory::default();
    let upd = f.text(1, "ping");

    // Order A: broad `text` declared BEFORE `exact("ping")` -> broad wins (declaration order, NOT Telega reverse!).
    let broad_first = Bot::new(Deps::default()).plugin(
        Router::<(), Infallible, Deps>::new()
            .on(text, |_: Text, Res(log): Res<Log>| async move {
                log.push("broad");
                Ok(Change::Handled)
            })
            .on(exact("ping"), |_: Text, Res(log): Res<Log>| async move {
                log.push("exact");
                Ok(Change::Handled)
            }),
    );
    let mut actor = ChatActor::new(());
    assert_eq!(
        complete(actor.receive(&broad_first, &upd)),
        Ok(Outcome::Handled)
    );
    assert_eq!(broad_first.dependencies().log.take(), vec!["broad"]);

    // Order B: `exact("ping")` BEFORE explicit fallback `text` -> exact wins for "ping", fallback for "other".
    let exact_first = Bot::new(Deps::default()).plugin(
        Router::<(), Infallible, Deps>::new()
            .on(exact("ping"), |_: Text, Res(log): Res<Log>| async move {
                log.push("exact");
                Ok(Change::Handled)
            })
            .on(text, |_: Text, Res(log): Res<Log>| async move {
                log.push("fallback");
                Ok(Change::Handled)
            }),
    );
    let mut actor2 = ChatActor::new(());
    assert_eq!(
        complete(actor2.receive(&exact_first, &upd)),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(actor2.receive(&exact_first, &f.text(2, "other"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        exact_first.dependencies().log.take(),
        vec!["exact", "fallback"]
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end nested groups, Pass/Handled/Set/Err, and terminal denial"
)]
fn nested_groups_pass_handled_set_err_session_preservation_and_terminal_denial() {
    struct DenyToken;

    let f = Factory::default();

    // Inner group 1 has guard `private` (passes!), routes `exact("set")`, `exact("handled")`,
    // `exact("err")`, `exact("pass")` (returns Pass!).
    // Inner group 2 runs via `.scope("secondary", ...)` and observes the ORIGINAL session when group 1 misses!
    let group1 = Router::<Session, &'static str, Deps>::new()
        .named("primary")
        .on(exact("set"), |_: Text, Res(log): Res<Log>| async move {
            log.push("g1:set");
            Ok(Change::Set(Session {
                limit: 10,
                stage: "g1",
            }))
        })
        .on(exact("handled"), |_: Text, Res(log): Res<Log>| async move {
            log.push("g1:handled");
            Ok(Change::Handled)
        })
        .on(exact("err"), |_: Text, Res(log): Res<Log>| async move {
            log.push("g1:err");
            Err("boom")
        })
        .on(exact("pass"), |_: Text, Res(log): Res<Log>| async move {
            log.push("g1:pass");
            Ok(Change::Pass)
        })
        .run_if(private);

    // Combine via `.mount`, `.scope`, and tuple composition (`compose / merge / append / branch / scope`).
    // Inside a single Router, a missed route in `group1` falls through to `.scope("secondary", ...)`.
    // A selected handler returning `Change::Pass` resumes at the next sibling plugin (`pass_receiver`).
    let bot = Bot::new(Deps::default()).plugin((
        Router::<Session, &'static str, Deps>::new()
            .mount(group1)
            .scope("secondary", |r| {
                r.on(
                    text,
                    |Text(t): Text, State(s): State<Session>, Res(log): Res<Log>| async move {
                        log.push(format!("g2:{t}:limit={}", s.limit));
                        Ok(Change::Handled)
                    },
                )
            }),
        Router::<Session, &'static str, Deps>::new().on(
            exact("pass"),
            |Text(t): Text, State(s): State<Session>, Res(log): Res<Log>| async move {
                log.push(format!("g2:{t}:limit={}", s.limit));
                Ok(Change::Handled)
            },
        ),
        Router::<Session, &'static str, Deps, DenyToken>::new()
            .on(exact("deny"), |_: Text, _: Grant<DenyToken>| async {
                Ok(Change::Handled)
            })
            .authorize(
                |(): ()| async {
                    Ok::<Access<DenyToken, &'static str>, &'static str>(Access::Deny("forbidden"))
                },
                |reason: &'static str, Res(log): Res<Log>| async move {
                    log.push(format!("denied:{reason}"));
                    Ok(Change::Handled)
                },
            ),
    ));

    let mut actor = ChatActor::new(Session {
        limit: 7,
        stage: "init",
    });

    // Guard of group1 passed, route missed -> group2 sees ORIGINAL session (limit=7).
    assert_eq!(
        complete(actor.receive(&bot, &f.text(1, "hello"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(bot.dependencies().log.take(), vec!["g2:hello:limit=7"]);
    assert_eq!(actor.session().limit, 7);

    // `Pass` in group1 falls through to group2 with original session!
    assert_eq!(
        complete(actor.receive(&bot, &f.text(2, "pass"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        bot.dependencies().log.take(),
        vec!["g1:pass", "g2:pass:limit=7"]
    );

    // `Handled` stops propagation.
    assert_eq!(
        complete(actor.receive(&bot, &f.text(3, "handled"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(bot.dependencies().log.take(), vec!["g1:handled"]);

    // `Set` commits new session.
    assert_eq!(
        complete(actor.receive(&bot, &f.text(4, "set"))),
        Ok(Outcome::Changed)
    );
    assert_eq!(actor.session().limit, 10);
    assert_eq!(bot.dependencies().log.take(), vec!["g1:set"]);

    // `Err` propagates without mutating session.
    assert_eq!(
        complete(actor.receive(&bot, &f.text(5, "err"))),
        Err("boom")
    );
    assert_eq!(actor.session().limit, 10);
    assert_eq!(bot.dependencies().log.take(), vec!["g1:err"]);

    // Denial with response is terminal (does NOT fall through to fallback).
    let deny_bot = Bot::new(Deps::default()).plugin(
        Router::<Session, &'static str, Deps>::new()
            .mount(
                Router::<Session, &'static str, Deps, DenyToken>::new()
                    .on(exact("secret"), |_: Text, _: Grant<DenyToken>| async {
                        Ok(Change::Handled)
                    })
                    .authorize(
                        |(): ()| async {
                            Ok::<Access<DenyToken, &'static str>, &'static str>(Access::Deny(
                                "no_access",
                            ))
                        },
                        |r: &'static str, Res(log): Res<Log>| async move {
                            log.push(format!("deny:{r}"));
                            Ok(Change::Handled)
                        },
                    ),
            )
            .on(text, |_: Text, Res(log): Res<Log>| async move {
                log.push("fallback_must_not_run");
                Ok(Change::Handled)
            }),
    );
    let mut actor_deny = ChatActor::new(Session::default());
    assert_eq!(
        complete(actor_deny.receive(&deny_bot, &f.text(6, "secret"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(deny_bot.dependencies().log.take(), vec!["deny:no_access"]);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end full matcher, combinator, and named route diagnostic matrix"
)]
fn full_matcher_combinator_matrix_and_named_route_diagnostics() {
    struct Ctx(TurnScope);
    impl Ctx {
        fn of<'a>(&'a self, u: &'a Update) -> MatchContext<'a> {
            MatchContext::new(u, &self.0)
        }
    }
    struct RouteSpy(Option<RouteMatch>);
    impl FromContext<(), Deps, Update> for RouteSpy {
        fn from_context(ctx: &Context<'_, (), Deps, Update>, _: &Update) -> Self {
            Self(ctx.scope().get::<RouteMatch>())
        }
    }
    async fn handle_named_leaf(
        _: CallbackQuery,
        RouteSpy(rm): RouteSpy,
        Res(log): Res<Log>,
    ) -> Result<Change<()>, Infallible> {
        let rm = rm.expect("RouteMatch present in TurnScope");
        log.push(format!(
            "{}|{}|{}",
            rm.path(),
            rm.leaf.as_deref().unwrap_or(""),
            rm.handler
        ));
        Ok(Change::Handled)
    }

    let f = Factory {
        chat_id: -100,
        user_id: 42,
        chat_type: "supergroup".into(),
        date: 1000,
    };

    let ctx = Ctx(TurnScope::new());

    // 1. Command aliases, exact, prefix, suffix, substring, regex, custom matcher.
    assert!(
        commands(["help", "h", "?"])
            .extract(&ctx.of(&f.text(1, "/h arg")))
            .is_some()
    );
    assert_eq!(
        commands(["help", "h"])
            .extract(&ctx.of(&f.text(2, "/help topic")))
            .expect("help command")
            .args,
        "topic"
    );
    assert!(
        prefix("hi ")
            .extract(&ctx.of(&f.text(3, "hi world")))
            .is_some()
    );
    assert!(
        suffix(" world")
            .extract(&ctx.of(&f.text(4, "hi world")))
            .is_some()
    );
    assert!(
        substring("wor")
            .extract(&ctx.of(&f.text(5, "hi world")))
            .is_some()
    );
    #[cfg(feature = "regex")]
    {
        let re = regex(r"^order-(\d+)$").expect("valid regex");
        assert!(re.extract(&ctx.of(&f.text(6, "order-42"))).is_some());
        assert!(re.extract(&ctx.of(&f.text(7, "nope"))).is_none());
    }
    let custom = |u: &Update| {
        u.message
            .as_deref()
            .and_then(|m| m.text.as_deref())
            .filter(|t| t.len() == 4)
            .map(str::to_owned)
    };
    assert_eq!(
        custom.extract(&ctx.of(&f.text(8, "rust"))),
        Some(String::from("rust"))
    );
    assert_eq!(custom.extract(&ctx.of(&f.text(9, "rs"))), None);

    // 2. Short-circuiting AND / OR / NOT (prove RHS does NOT evaluate when LHS short-circuits!).
    let rhs_calls = Arc::new(Mutex::new(0_usize));
    let rhs_and = Arc::clone(&rhs_calls);
    let pred_and = and(
        predicate(|_: &Update| false),
        predicate(move |_: &Update| {
            *rhs_and.lock().expect("rhs") += 1;
            true
        }),
    );
    assert!(!pred_and.matches(&ctx.of(&f.text(10, "x"))));
    assert_eq!(*rhs_calls.lock().expect("rhs"), 0, "AND must short-circuit");

    let rhs_or = Arc::clone(&rhs_calls);
    let pred_or = or(
        predicate(|_: &Update| true),
        predicate(move |_: &Update| {
            *rhs_or.lock().expect("rhs") += 1;
            false
        }),
    );
    assert!(pred_or.matches(&ctx.of(&f.text(11, "x"))));
    assert_eq!(*rhs_calls.lock().expect("rhs"), 0, "OR must short-circuit");
    assert!(not(private).matches(&ctx.of(&f.text(12, "x"))));

    // Combinators on matchers (`MatcherExt::when`, `or_else_match`) and predicates (`PredicateExt`).
    let ends_z = predicate(|u: &Update| {
        u.message
            .as_deref()
            .and_then(|m| m.text.as_deref())
            .is_some_and(|t| t.ends_with('z'))
    });
    let m_and = prefix("a").when(ends_z);
    assert!(m_and.extract(&ctx.of(&f.text(13, "abcz"))).is_some());
    assert!(m_and.extract(&ctx.of(&f.text(14, "abc"))).is_none());
    let m_or = exact("yes").or_else_match(exact("ok"));
    assert!(m_or.extract(&ctx.of(&f.text(15, "ok"))).is_some());
    let is_banned = predicate(|u: &Update| {
        u.message.as_deref().and_then(|m| m.text.as_deref()) == Some("banned")
    });
    let m_not = text.when(is_banned.not());
    assert!(m_not.extract(&ctx.of(&f.text(16, "allowed"))).is_some());
    assert!(m_not.extract(&ctx.of(&f.text(17, "banned"))).is_none());
    assert!(
        private
            .not()
            .and(supergroup)
            .matches(&ctx.of(&f.text(18, "ok")))
    );

    // 3. Allowlists, chat type, topic, reply, forward, auto-forward, spoiler, via_bot, media, entities, callback.
    let rich: Update = serde_json::from_value(json!({
        "update_id": 20,
        "message": {
            "message_id": 20,
            "date": 1000,
            "chat": { "id": -100, "type": "supergroup" },
            "from": { "id": 42, "is_bot": false, "first_name": "Alice" },
            "is_topic_message": true,
            "message_thread_id": 77,
            "is_automatic_forward": true,
            "has_media_spoiler": true,
            "via_bot": { "id": 999, "is_bot": true, "first_name": "InlineBot" },
            "forward_origin": { "type": "hidden_user", "date": 900, "sender_user_name": "Bob" },
            "reply_to_message": {
                "message_id": 1, "date": 999,
                "chat": { "id": -100, "type": "supergroup" },
                "text": "orig"
            },
            "photo": [{ "file_id": "p1", "file_unique_id": "pu1", "width": 100, "height": 100 }],
            "caption": "Check #rust",
            "caption_entities": [{ "type": "hashtag", "offset": 6, "length": 5 }]
        }
    }))
    .expect("rich message");

    assert!(allow_chats([-100]).matches(&ctx.of(&rich)));
    assert!(!allow_chats([-999]).matches(&ctx.of(&rich)));
    assert!(allow_users([42]).matches(&ctx.of(&rich)));
    assert!(!allow_users([99]).matches(&ctx.of(&rich)));
    assert!(chat_type("supergroup").matches(&ctx.of(&rich)));
    assert!(!chat_type("private").matches(&ctx.of(&rich)));
    assert!(supergroup().matches(&ctx.of(&rich)));
    assert!(!private().matches(&ctx.of(&rich)));
    assert!(!group().matches(&ctx.of(&rich)));
    assert!(!channel().matches(&ctx.of(&rich)));
    assert!(is_topic().matches(&ctx.of(&rich)));
    assert!(in_topic(77).matches(&ctx.of(&rich)));
    assert!(!in_topic(88).matches(&ctx.of(&rich)));
    assert!(is_reply().matches(&ctx.of(&rich)));
    assert!(is_forward().matches(&ctx.of(&rich)));
    assert!(is_auto_forward().matches(&ctx.of(&rich)));
    assert!(has_spoiler().matches(&ctx.of(&rich)));
    assert!(is_via_bot().matches(&ctx.of(&rich)));
    assert!(via_bot(999).matches(&ctx.of(&rich)));
    assert!(!via_bot(111).matches(&ctx.of(&rich)));
    assert!(has_media().matches(&ctx.of(&rich)));
    assert!(has_caption_entity("hashtag").matches(&ctx.of(&rich)));
    assert!(!has_caption_entity("url").matches(&ctx.of(&rich)));
    assert!(
        !has_entity("hashtag").matches(&ctx.of(&rich)),
        "has_entity must not inspect caption_entities"
    );

    // Negative assertions on a plain message without media/topic/reply/forward/spoiler/via_bot/entities.
    let plain = Factory {
        chat_id: 55,
        user_id: 55,
        chat_type: "private".into(),
        ..Factory::default()
    }
    .text(21, "plain text");
    assert!(private().matches(&ctx.of(&plain)));
    assert!(!supergroup().matches(&ctx.of(&plain)));
    assert!(!is_topic().matches(&ctx.of(&plain)));
    assert!(!in_topic(77).matches(&ctx.of(&plain)));
    assert!(!is_reply().matches(&ctx.of(&plain)));
    assert!(!is_forward().matches(&ctx.of(&plain)));
    assert!(!is_auto_forward().matches(&ctx.of(&plain)));
    assert!(!has_spoiler().matches(&ctx.of(&plain)));
    assert!(!is_via_bot().matches(&ctx.of(&plain)));
    assert!(!has_media().matches(&ctx.of(&plain)));
    assert!(!has_entity("url").matches(&ctx.of(&plain)));
    assert!(!has_caption_entity("hashtag").matches(&ctx.of(&plain)));

    // Message predicates MUST work on `edited_message`, `channel_post`, etc. (not only `update.message`).
    let edited_media: Update = serde_json::from_value(json!({
        "update_id": 22,
        "edited_message": {
            "message_id": 22,
            "date": 1000,
            "edit_date": 1005,
            "chat": { "id": -100, "type": "supergroup" },
            "from": { "id": 42, "is_bot": false, "first_name": "Alice" },
            "photo": [{ "file_id": "ep1", "file_unique_id": "epu1", "width": 50, "height": 50 }],
            "has_media_spoiler": true
        }
    }))
    .expect("edited media");
    assert!(
        edited_message
            .when(has_media)
            .when(has_spoiler)
            .extract(&ctx.of(&edited_media))
            .is_some()
    );
    let ch_post: Update = serde_json::from_value(json!({
        "update_id": 23,
        "channel_post": {
            "message_id": 23,
            "date": 1000,
            "chat": { "id": -200, "type": "channel" },
            "text": "Breaking https://example.com",
            "entities": [{ "type": "url", "offset": 9, "length": 19 }],
            "reply_to_message": {
                "message_id": 1, "date": 900,
                "chat": { "id": -200, "type": "channel" },
                "text": "root"
            }
        }
    }))
    .expect("channel post");
    assert!(
        channel_post
            .when(is_reply)
            .when(has_entity("url"))
            .extract(&ctx.of(&ch_post))
            .is_some()
    );

    // Also verify `relega::telegram::router::web_app_data` matcher routes `message.web_app_data` cleanly.
    let wad_update: Update = serde_json::from_value(json!({
        "update_id": 24,
        "message": {
            "message_id": 24,
            "date": 1000,
            "chat": { "id": 42, "type": "private" },
            "from": { "id": 42, "is_bot": false, "first_name": "Alice" },
            "web_app_data": { "data": "{\"sku\":\"pro\"}", "button_text": "Buy" }
        }
    }))
    .expect("web_app_data");
    let extracted_wad = web_app_data
        .extract(&ctx.of(&wad_update))
        .expect("web_app_data matched");
    assert_eq!(extracted_wad.button_text, "Buy");
    assert_eq!(extracted_wad.data, r#"{"sku":"pro"}"#);
    assert!(web_app_data.extract(&ctx.of(&plain)).is_none());
    assert!(via_bot(999).matches(&ctx.of(&rich)));
    assert!(has_media().matches(&ctx.of(&rich)));
    assert!(has_caption_entity("hashtag").matches(&ctx.of(&rich)));

    let entity_upd: Update = serde_json::from_value(json!({
        "update_id": 21,
        "message": {
            "message_id": 21,
            "date": 1000,
            "chat": { "id": 1, "type": "private" },
            "text": "Visit https://relega.dev",
            "entities": [{ "type": "url", "offset": 6, "length": 18 }]
        }
    }))
    .expect("entity msg");
    assert!(has_entity("url").matches(&ctx.of(&entity_upd)));

    let cb_upd = f.callback(22, "pay:order_77");
    let matched_cb = callback_prefix("pay:")
        .extract(&ctx.of(&cb_upd))
        .expect("prefix");
    assert_eq!(matched_cb.data.as_deref(), Some("pay:order_77"));
    let decoded: Callback<String> = callback(|raw| raw.strip_prefix("pay:").map(str::to_owned))
        .extract(&ctx.of(&cb_upd))
        .expect("decode");
    assert_eq!(decoded.data, "order_77");

    // 4. Named group diagnostics record RouteMatch (group path + leaf + handler name) in TurnScope!
    let named_bot = Bot::new(Deps::default()).plugin(
        Router::<(), Infallible, Deps>::new().scope("billing", |r| {
            r.on_named("pay_cb", callback_prefix("pay:"), handle_named_leaf)
        }),
    );
    let scope = TurnScope::new();
    let mut actor = ChatActor::new(());
    assert_eq!(
        complete(actor.receive_with_scope(&named_bot, &cb_upd, scope.clone())),
        Ok(Outcome::Handled)
    );
    let recorded = named_bot.dependencies().log.take();
    assert_eq!(recorded.len(), 1);
    assert!(
        recorded[0].starts_with("billing/pay_cb|pay_cb|"),
        "{}",
        recorded[0]
    );
    assert!(recorded[0].contains("handle_named_leaf"), "{}", recorded[0]);
}

#[test]
fn static_injection_and_coexisting_telegram_and_app_events_in_one_graph() {
    #[derive(Clone, Debug)]
    struct AppEvent {
        topic: &'static str,
        value: i64,
    }

    impl Routable for AppEvent {
        type Message = Self;

        fn message(&self) -> Option<&Self> {
            Some(self)
        }
    }

    // Both Telegram handlers and custom AppEvent handlers share the exact same `Deps`
    // (including `extra_service_flag` added without touching handler signatures!).
    let shared = Deps {
        log: Log::default(),
        collection: Arc::new(Mutex::new(1)),
        extra_service_flag: true,
    };
    let _ = shared.extra_service_flag;

    let tg_bot = Bot::new(shared.clone()).plugin((
        Router::<(), Infallible, Deps>::new().on(
            command("ping"),
            |_: Command, Res(log): Res<Log>| async move {
                log.push("tg:ping");
                Ok(Change::Handled)
            },
        ),
        Router::<(), Infallible, Deps>::new().on(
            photo,
            |p: Photo, Res(log): Res<Log>| async move {
                log.push(format!("tg:photo:{}", p.file_id));
                Ok(Change::Handled)
            },
        ),
    ));

    let app_bot =
        Bot::<(), Infallible, Deps, AppEvent>::new(shared.clone()).plugin(Router::for_event().on(
            |ev: &AppEvent| (ev.topic == "cron").then_some(ev.value),
            |v: i64, Res(log): Res<Log>| async move {
                log.push(format!("app:cron:{v}"));
                Ok(Change::Handled)
            },
        ));

    let mut tg_actor = ChatActor::new(());
    let mut app_actor = Actor::<(), AppEvent>::new(());
    let f = Factory::default();
    assert_eq!(
        complete(tg_actor.receive(&tg_bot, &f.text(1, "/ping"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        complete(app_actor.receive(
            &app_bot,
            &AppEvent {
                topic: "cron",
                value: 9
            }
        )),
        Ok(Outcome::Handled)
    );
    assert_eq!(shared.log.take(), vec!["tg:ping", "app:cron:9"]);
}

#[test]
fn typed_command_args_from_str_usage_reply_and_other_bot_bypass() {
    #[derive(Clone)]
    struct BotDeps {
        api: MockClient,
    }
    impl Provides<MockClient> for BotDeps {
        fn provide(&self) -> &MockClient {
            &self.api
        }
    }

    let (api, calls) = mock::interactive_client();
    let bot = Bot::new(BotDeps { api }).plugin(
        Router::<Session, ClientError<serde_json::Error>, BotDeps>::new().on_result(
            command_args_for::<u32>("limit", "my_bot"),
            |value: u32, State(mut s): State<Session>| async move {
                s.limit = value;
                Ok(Change::Set(s))
            },
            usage_reply::<_, MockClient, _>(|err| format!("Usage: /limit <number> ({err})")),
        ),
    );

    let f = Factory::default();
    let mut actor = ChatActor::new(Session {
        limit: 1,
        stage: "idle",
    });

    // 1. `/limit 5` parses `5u32` and updates session.
    assert_eq!(
        complete(actor.receive(&bot, &f.text(1, "/limit 5"))).expect("limit 5"),
        Outcome::Changed
    );
    assert_eq!(actor.session().limit, 5);
    assert_eq!(calls.len(), 0);

    // 2. `/limit`, `/limit abc`, and `/limit 5 extra` reply with usage hint WITHOUT mutating session!
    for (id, text_cmd) in [(2, "/limit"), (3, "/limit abc"), (4, "/limit 5 extra")] {
        assert_eq!(
            complete(actor.receive(&bot, &f.text(id, text_cmd))).expect("usage reply"),
            Outcome::Handled
        );
        assert_eq!(actor.session().limit, 5, "session mutated on {text_cmd}");
    }
    assert_eq!(calls.len(), 3);
    for call in calls.snapshot() {
        assert_eq!(call.method, "sendMessage");
        assert!(
            call.body["text"]
                .as_str()
                .unwrap_or("")
                .starts_with("Usage: /limit <number>")
        );
    }

    // 3. `/limit@other_bot 5` passes through untouched (no reply, no session mutation)!
    assert_eq!(
        complete(actor.receive(&bot, &f.text(5, "/limit@other_bot 5"))).expect("other bot"),
        Outcome::Unmatched
    );
    assert_eq!(actor.session().limit, 5);
    assert_eq!(calls.len(), 3);

    // Also verify plain `command_args::<u32>("limit")` works directly.
    let scope = TurnScope::new();
    assert_eq!(
        command_args::<u32>("limit").extract(&MatchContext::new(&f.text(6, "/limit 99"), &scope)),
        Some(Ok(99))
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end middleware order, panic recovery, rate limit, and collection switch"
)]
fn middleware_order_panic_recovery_rate_limit_and_collection_switch() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct LayerErr(&'static str);

    struct ScopedTyping(Log);
    impl Drop for ScopedTyping {
        fn drop(&mut self) {
            self.0.push("typing.stop");
        }
    }

    async fn audit_layer(
        Res(log): Res<Log>,
        next: impl Next<Session, LayerErr>,
    ) -> Result<Change<Session>, LayerErr> {
        log.push("audit.enter");
        let res = next.run().await;
        log.push("audit.leave");
        res
    }

    async fn typing_layer(
        Res(log): Res<Log>,
        next: impl Next<Session, LayerErr>,
    ) -> Result<Change<Session>, LayerErr> {
        log.push("typing.start");
        let _guard = ScopedTyping(log);
        next.run().await
    }

    let f = Factory::default();

    let clock = ManualMillisClock::new(1_000);
    let limiter = SharedRateLimiter::new(
        RateLimitConfig::new(2, Duration::from_secs(10))
            .max_in_flight(1)
            .max_buckets(64),
    );
    let limiter_spy = limiter.clone();

    let router = Router::<Session, LayerErr, Deps, i64>::new()
        .on(
            exact("ok"),
            |_: Text, grant: Grant<i64>, Res(log): Res<Log>| async move {
                log.push(format!("handler:col={}", grant.get()));
                Ok(Change::Handled)
            },
        )
        .on(exact("err"), |_: Text, _: Grant<i64>| async {
            Err(LayerErr("handler_err"))
        })
        .on(exact("panic"), |_: Text, _: Grant<i64>| async {
            panic!("boom inside handler");
        })
        .on(
            exact("sync_panic"),
            |_: Text, _: Grant<i64>| -> Ready<Result<Change<Session>, LayerErr>> {
                panic!("sync boom before future");
            },
        )
        .layer(typing_layer)
        .layer(catch_panic(|info: PanicInfo| {
            assert!(info.message.contains("boom"));
            LayerErr("caught_panic")
        }))
        .authorize(
            |Res(log): Res<Log>| async move {
                log.push("permissions");
                Ok::<Access<i64, LayerErr>, LayerErr>(Access::Allow(42))
            },
            |_: LayerErr| async { Ok(Change::Handled) },
        )
        .layer(rate_limit(
            limiter,
            clock.clone(),
            |who: &Option<Initiator>| who.and_then(Initiator::user_id),
            |_, _: Option<Initiator>| async { Ok(Change::Handled) },
        ))
        .layer(filter_layer(|(): &()| true))
        .layer(logging("middleware_test"))
        .layer(on_error(|_: LayerErr, (): ()| async {
            Ok(Change::Handled)
        }))
        .layer(audit_layer);

    let bot = Bot::new(Deps::default()).plugin(router);
    let mut actor = ChatActor::new(Session::default());

    // 1. Exact layer order on match: audit.enter -> permissions -> typing.start -> handler -> typing.stop -> audit.leave
    assert_eq!(
        complete(actor.receive(&bot, &f.text(1, "ok"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        bot.dependencies().log.take(),
        vec![
            "audit.enter",
            "permissions",
            "typing.start",
            "handler:col=42",
            "typing.stop",
            "audit.leave",
        ]
    );
    assert_eq!(limiter_spy.in_flight(&f.user_id), 0);

    // 2. Miss: NO layer runs!
    assert_eq!(
        complete(actor.receive(&bot, &f.text(2, "miss"))),
        Ok(Outcome::Unmatched)
    );
    assert!(bot.dependencies().log.take().is_empty());

    // 3. Panic inside handler: caught cleanly by catch_panic, typing.stop & audit.leave STILL run!
    assert_eq!(
        complete(actor.receive(&bot, &f.text(3, "panic"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        limiter_spy.in_flight(&f.user_id),
        0,
        "in-flight slot released on panic"
    );
    let panic_trace = bot.dependencies().log.take();
    assert_eq!(
        panic_trace,
        vec![
            "audit.enter",
            "permissions",
            "typing.start",
            "typing.stop",
            "audit.leave",
        ]
    );

    // 4. Third request inside the 10s rate-limit window (limit=2) is rejected by rate_limit!
    assert_eq!(
        complete(actor.receive(&bot, &f.text(4, "ok"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        bot.dependencies().log.take(),
        vec!["audit.enter", "audit.leave"],
        "3rd request in 10s window must be rate-limited before permissions/typing/handler"
    );

    // Advance manual clock past window -> next request succeeds!
    clock.advance(10_001);
    assert_eq!(
        complete(actor.receive(&bot, &f.text(5, "err"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        limiter_spy.in_flight(&f.user_id),
        0,
        "in-flight slot released on error"
    );
    assert_eq!(
        bot.dependencies().log.take(),
        vec![
            "audit.enter",
            "permissions",
            "typing.start",
            "typing.stop",
            "audit.leave",
        ]
    );

    // 5. Synchronous panic inside `next.run()` is caught cleanly by `catch_panic` AND releases slots!
    clock.advance(10_001);
    assert_eq!(
        complete(actor.receive(&bot, &f.text(6, "sync_panic"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(limiter_spy.in_flight(&f.user_id), 0);
    assert_eq!(
        bot.dependencies().log.take(),
        vec![
            "audit.enter",
            "permissions",
            "typing.start",
            "typing.stop",
            "audit.leave",
        ]
    );

    // 6. `filter_layer(|()| false)` returns `Change::Pass` without running inner handler.
    let filter_bot = Bot::new(()).plugin(
        Router::<(), LayerErr, ()>::new()
            .on(exact("blocked"), |_: Text| async {
                panic!("filtered handler must not run");
            })
            .layer(filter_layer(|(): &()| false)),
    );
    let mut filter_actor = ChatActor::new(());
    assert_eq!(
        complete(filter_actor.receive(&filter_bot, &f.text(7, "blocked"))),
        Ok(Outcome::Unmatched)
    );

    // 7. Collection switch rejects stale grant.
    let deps = Deps::default();
    *deps.collection.lock().expect("col") = 10;
    let col_ref = Arc::clone(&deps.collection);
    let col_bot =
        Bot::new(deps).plugin(
            Router::<i64, Infallible, Deps, i64>::new()
                .on(
                    exact("commit"),
                    |_: Text,
                     grant: Grant<i64>,
                     State(expected): State<i64>,
                     Res(log): Res<Log>| async move {
                        if *grant.get() == expected {
                            log.push("committed");
                        } else {
                            log.push("stale_collection_rejected");
                        }
                        Ok(Change::Handled)
                    },
                )
                .authorize(
                    move |(): ()| {
                        let current = *col_ref.lock().expect("col");
                        async move { Ok::<Access<i64, ()>, Infallible>(Access::Allow(current)) }
                    },
                    |()| async { Ok(Change::Handled) },
                ),
        );
    let mut col_actor = ChatActor::new(10_i64);
    assert_eq!(
        complete(col_actor.receive(&col_bot, &f.text(6, "commit"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(col_bot.dependencies().log.take(), vec!["committed"]);
    *col_bot.dependencies().collection.lock().expect("col") = 99;
    assert_eq!(
        complete(col_actor.receive(&col_bot, &f.text(7, "commit"))),
        Ok(Outcome::Handled)
    );
    assert_eq!(
        col_bot.dependencies().log.take(),
        vec!["stale_collection_rejected"]
    );
}

#[test]
fn role_hierarchy_and_cache_ttl_zero_and_freshness() {
    // Owner implies Admin, reverse is false.
    assert!(Role::Owner.satisfies(Role::Admin));
    assert!(Role::Owner.satisfies(Role::Member));
    assert!(!Role::Admin.satisfies(Role::Owner));
    assert!(Role::Admin.satisfies(Role::Admin));
    assert!(!Role::Member.satisfies(Role::Admin));

    // Cache key (bot, chat, user) isolates bots/chats/users.
    let mut cache = RoleCache::new(Duration::from_secs(60)).max_entries(100);
    let k1 = RoleCacheKey::new(1, -100, 42);
    let k2 = RoleCacheKey::new(2, -100, 42);
    cache.insert(k1, Role::Owner, 1_000);
    assert_eq!(cache.get(k1, 10_000), Some(Role::Owner));
    assert_eq!(cache.get(k2, 10_000), None);
    assert_ne!(RoleFreshness::Cached, RoleFreshness::Fresh);
    // Expired entry returns None.
    assert_eq!(cache.get(k1, 61_001), None);

    // TTL = 0 disables caching entirely.
    let mut no_cache = RoleCache::new(Duration::ZERO).max_entries(100);
    no_cache.insert(k1, Role::Admin, 1_000);
    assert_eq!(no_cache.get(k1, 1_000), None);
}
