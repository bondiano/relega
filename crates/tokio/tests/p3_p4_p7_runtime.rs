//! Runtime acceptance tests for P3 (`AC-P3.1`, `AC-P3.2` timeout, `AC-P3.4` `RoleChecker`),
//! P4 (`AC-P4.1`–`AC-P4.3` command sync & `allowed_updates` on Polling and Webhook),
//! and P7 (`AC-P7.1`–`AC-P7.4` outbound/inbound albums & chat actions).

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::ready;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_client::chat_action::{ChatAction, DEFAULT_CHAT_ACTION_INTERVAL};
use relega_client::model::{
    BotCommandScope, BotCommandScopeAllGroupChats, BotCommandScopeDefault, CallbackQuery,
    InputMediaPhoto, MessageReactionUpdated, Update,
};
use relega_client::requests::{AlbumItem, SendMediaGroup};
use relega_client::target::ChatTarget;
use relega_client::update_info::UpdateKind;
use relega_client::{Album, AlbumError, ClientError, Execute, InputFile};
use relega_core::album::{AlbumConfig, AlbumShutdown, IncomingAlbum};
use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program, Provides};
use relega_core::metadata::{
    CommandLocalizer, CommandScopeConfig, CommandSpec, CommandSyncConfig, UpdateInterest,
};
use relega_core::roles::{Role, RoleFreshness};
use relega_core::router::{
    Command, FromContext, Grant, Photo, Res, Router, Text, album, callback_prefix, command, exact,
    fallback, filtered, message_reaction, on_message, photo, private, text, unknown,
};
use relega_core::scope::TurnScope;
use relega_core::session::by_chat;
use relega_core::wait::{PhotoInput, wait_photo};
use relega_testing::factory::Factory;
use relega_testing::mock::{
    self, MockClient, error_response, interactive_response, ok_response, stateful_client,
};
use relega_tokio::{
    ActorExitReason, ChatActionGuard, CommandSyncError, EarlyAction, PollError, Polling, Registry,
    RejectReason, Retry, RoleChecker, RoleDenied, RoleGrant, RoleTarget, RuntimeEvent, Status,
    TelemetrySink, TurnOutcomeKind, WebhookConfig, WebhookHandle, WebhookSetupError,
    handler_timeout, typing_layer,
};
use serde_json::json;
use tokio::sync::Notify;
use tokio::task::yield_now;
use tokio::time::{advance, sleep};

// ---------------------------------------------------------------------------
// P3.1: Early pre-actor filters & TurnScope per-update typed isolation
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct TraceTag(&'static str);

struct ReadTraceTag(Option<TraceTag>);

impl<D: Sync> FromContext<(), D, Update> for ReadTraceTag {
    fn from_context(ctx: &Context<'_, (), D, Update>, _: &Update) -> Self {
        Self(ctx.scope().get::<TraceTag>())
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-P3.1 early-filter and TurnScope isolation scenario"
)]
async fn ac_p3_1_early_filters_stop_before_actor_spawn_and_turn_scope_is_isolated() {
    type SeenTags = Arc<Mutex<Vec<(i64, Option<&'static str>)>>>;

    #[derive(Clone)]
    struct Deps {
        blocked_user: i64,
        seen: SeenTags,
    }
    impl Provides<Deps> for Deps {
        fn provide(&self) -> &Deps {
            self
        }
    }

    let loader_calls = Arc::new(AtomicUsize::new(0));
    let seen_tags: SeenTags = Arc::new(Mutex::new(Vec::new()));

    let deps = Deps {
        blocked_user: 666,
        seen: Arc::clone(&seen_tags),
    };
    let bot = Bot::new(deps).plugin(Router::<(), &'static str, Deps>::new().on(
        text,
        |Text(body): Text, ReadTraceTag(tag): ReadTraceTag, Res(d): Res<Deps>| async move {
            let uid = if body == "err" {
                d.seen.lock().expect("seen").push((0, tag.map(|t| t.0)));
                return Err("boom");
            } else {
                body.parse::<i64>().unwrap_or(0)
            };
            d.seen.lock().expect("seen").push((uid, tag.map(|t| t.0)));
            Ok(Change::Handled)
        },
    ));

    let loads = Arc::clone(&loader_calls);
    let actors = Registry::new(bot, move || {
        loads.fetch_add(1, Ordering::SeqCst);
    })
    .early_filter(|update: &Update, deps: &Deps, scope: &mut TurnScope| {
        let uid = update
            .message
            .as_deref()
            .and_then(|m| m.from.as_deref())
            .map_or(0, |u| u.id);
        if uid == deps.blocked_user {
            return EarlyAction::Stop;
        }
        // Repeated write to the same typed key keeps the LAST value!
        scope.insert(TraceTag("first"));
        if uid == 1 {
            scope.insert(TraceTag("last_for_1"));
        } else {
            scope.remove::<TraceTag>();
        }
        EarlyAction::Continue
    })
    .start()
    .expect("actors");

    // 1. Blocked user stopped BEFORE actor spawn & session load!
    let blocked = Factory {
        user_id: 666,
        chat_id: 666,
        ..Factory::default()
    };
    assert_eq!(
        actors
            .try_dispatch(blocked.text(1, "blocked"))
            .expect("admit")
            .await
            .expect("ok"),
        Outcome::Unmatched
    );
    assert_eq!(
        loader_calls.load(Ordering::SeqCst),
        0,
        "Stop early filter must prevent actor spawn & session load"
    );
    assert_eq!(actors.worker_tasks(), 0);

    // 2. User 1 sees last-write-wins `TraceTag("last_for_1")`.
    let u1 = Factory {
        user_id: 1,
        chat_id: 1,
        ..Factory::default()
    };
    assert_eq!(
        actors
            .try_dispatch(u1.text(2, "101"))
            .expect("admit")
            .await
            .expect("ok"),
        Outcome::Handled
    );

    // 3. Error turn for user 1 fails; sibling user 2 & next update never see stale TurnScope data!
    let err_res = actors.try_dispatch(u1.text(3, "err")).expect("admit").await;
    assert!(err_res.is_err());

    let u2 = Factory {
        user_id: 2,
        chat_id: 2,
        ..Factory::default()
    };
    assert_eq!(
        actors
            .try_dispatch(u2.text(4, "202"))
            .expect("admit")
            .await
            .expect("ok"),
        Outcome::Handled
    );

    let recorded = seen_tags.lock().expect("seen").clone();
    assert_eq!(
        recorded,
        vec![
            (101, Some("last_for_1")),
            (0, Some("last_for_1")),
            (202, None)
        ]
    );

    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// P3.2 (timeout) + P7.4 (ChatActionGuard / typing_layer)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ApiDeps(MockClient);

impl Provides<MockClient> for ApiDeps {
    fn provide(&self) -> &MockClient {
        &self.0
    }
}

#[tokio::test(start_paused = true)]
async fn ac_p3_2_and_p7_4_chat_action_immediate_4s_repeat_topic_and_timeout_cleanup() {
    let (api, calls) = mock::interactive_client();
    let bot = Bot::new(ApiDeps(api.clone())).plugin(
        Router::<(), &'static str, ApiDeps>::new()
            .on(exact("slow"), |_: Text| async {
                sleep(Duration::from_secs(10)).await;
                Ok(Change::Handled)
            })
            .on(exact("err"), |_: Text| async {
                sleep(Duration::from_millis(100)).await;
                Err("boom")
            })
            .layer(handler_timeout(Duration::from_secs(5), |(): ()| async {
                Err("timed_out")
            }))
            .layer(typing_layer::<MockClient>()),
    );
    let actors = Registry::new(bot, || ()).start().expect("actors");

    // 1. Slow handler times out at 5s -> typing fires at t=0s and t=4s, then STOPS cleanly on timeout!
    //    Forum topic targeting (`message_thread_id`) is preserved on every sendChatAction!
    let f = Factory {
        chat_id: -77,
        user_id: 10,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };
    let slow_ticket = actors
        .try_dispatch(f.forum_text(1, 555, "slow"))
        .expect("admit slow");
    yield_now().await;
    advance(Duration::from_secs(6)).await;
    yield_now().await;
    assert!(slow_ticket.await.is_err());

    // Advance 12 more seconds: NO extra typing calls after timeout drop!
    let count_after_timeout = calls.len();
    assert_eq!(
        count_after_timeout, 2,
        "expected immediate (t=0s) + repeat (t=4s) sendChatAction before 5s timeout"
    );
    for call in calls.snapshot() {
        assert_eq!(call.method, "sendChatAction");
        assert_eq!(call.body["chat_id"], -77);
        assert_eq!(call.body["action"], "typing");
        assert_eq!(call.body["message_thread_id"], 555);
    }
    advance(Duration::from_secs(12)).await;
    yield_now().await;
    assert_eq!(
        calls.len(),
        count_after_timeout,
        "typing timer must stop after timeout"
    );

    // 2. Direct ChatActionGuard with custom action (`UploadPhoto`), business targeting, and drop cleanup.
    let before = calls.len();
    assert_eq!(DEFAULT_CHAT_ACTION_INTERVAL, Duration::from_secs(4));
    let target = ChatTarget::new(88).business_connection_id("biz-99");
    let guard = ChatActionGuard::start(
        api.clone(),
        target,
        ChatAction::UploadPhoto,
        DEFAULT_CHAT_ACTION_INTERVAL,
    )
    .await;
    yield_now().await;
    advance(Duration::from_secs(4)).await;
    yield_now().await;
    advance(Duration::from_secs(4)).await;
    yield_now().await;
    drop(guard);
    let after_drop = calls.len();
    assert_eq!(
        after_drop - before,
        3,
        "t=0, t=4, t=8 => 3 upload_photo actions"
    );
    assert_eq!(
        calls.snapshot().last().expect("chat action call").body["action"],
        "upload_photo"
    );
    assert_eq!(
        calls.snapshot().last().expect("chat action call").body["business_connection_id"],
        "biz-99"
    );
    advance(Duration::from_secs(10)).await;
    yield_now().await;
    assert_eq!(
        calls.len(),
        after_drop,
        "guard drop must stop background loop"
    );

    // 3. Error stops typing immediately too.
    let err_before = calls.len();
    let err_ticket = actors.try_dispatch(f.text(2, "err")).expect("admit err");
    yield_now().await;
    advance(Duration::from_millis(200)).await;
    yield_now().await;
    assert!(err_ticket.await.is_err());
    let err_after = calls.len();
    assert_eq!(err_after - err_before, 1);
    advance(Duration::from_secs(10)).await;
    yield_now().await;
    assert_eq!(calls.len(), err_after);

    assert!(actors.shutdown(Duration::from_secs(1)).await);
}

// ---------------------------------------------------------------------------
// P3.4: RoleChecker live getChatMember + TTL cache + errors never cached + fresh check
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ac_p3_4_role_checker_get_chat_member_cache_ttl_zero_errors_and_fresh() {
    let mode = Arc::new(Mutex::new("creator"));
    let mode_clone = Arc::clone(&mode);
    let (api, calls) = stateful_client(move |call, _| {
        assert_eq!(call.method, "getChatMember");
        let status = *mode_clone.lock().expect("mode");
        if status == "error" {
            return error_response(500, "telegram temporary failure");
        }
        ok_response(json!({
            "status": status,
            "user": { "id": call.body["user_id"], "is_bot": false, "first_name": "U" },
            "is_anonymous": false,
            "can_be_edited": false,
            "can_manage_chat": true,
            "can_delete_messages": true,
            "can_manage_video_chats": false,
            "can_restrict_members": false,
            "can_promote_members": false,
            "can_change_info": false,
            "can_invite_users": false,
            "can_post_stories": false,
            "can_edit_stories": false,
            "can_delete_stories": false,
            "can_send_welcome_messages": false
        }))
    });

    let checker = RoleChecker::new(1, api.clone(), Duration::from_secs(60));

    // 1. Creator (`Owner`) satisfies both `Owner` and `Admin`; second call hits cache!
    assert!(
        checker
            .has_role(-10, 42, Role::Admin, RoleFreshness::Cached)
            .await
            .expect("admin role")
    );
    assert!(
        checker
            .has_role(-10, 42, Role::Owner, RoleFreshness::Cached)
            .await
            .expect("owner role")
    );
    assert_eq!(
        calls.len(),
        1,
        "second role check within TTL must use cache"
    );

    // 2. Irreversible action forces fresh check (`RoleFreshness::Fresh`) and sees demotion to Admin!
    *mode.lock().expect("mode") = "administrator";
    assert!(
        checker
            .has_role(-10, 42, Role::Admin, RoleFreshness::Fresh)
            .await
            .expect("fresh admin")
    );
    assert!(
        !checker
            .has_role(-10, 42, Role::Owner, RoleFreshness::Cached)
            .await
            .expect("demoted owner")
    );
    assert_eq!(calls.len(), 2);

    // 3. Telegram errors are NEVER cached and NEVER grant access!
    *mode.lock().expect("mode") = "error";
    assert!(
        checker
            .has_role(-10, 99, Role::Member, RoleFreshness::Cached)
            .await
            .is_err()
    );
    *mode.lock().expect("mode") = "member";
    assert!(
        checker
            .has_role(-10, 99, Role::Member, RoleFreshness::Cached)
            .await
            .expect("member role")
    );
    assert_eq!(calls.len(), 4, "failed lookup must not be cached");

    // 4. TTL = 0 disables cache completely!
    let uncached = RoleChecker::new(1, api, Duration::ZERO);
    assert!(
        uncached
            .has_role(-10, 99, Role::Member, RoleFreshness::Cached)
            .await
            .expect("uncached 1")
    );
    assert!(
        uncached
            .has_role(-10, 99, Role::Member, RoleFreshness::Cached)
            .await
            .expect("uncached 2")
    );
    assert_eq!(calls.len(), 6, "TTL = 0 must bypass cache on every call");
}

// ---------------------------------------------------------------------------
// P4.1, P4.2, P4.3: Command sync (2 locales × 2 scopes + errors before on_start)
//                   and static `allowed_updates` inference on Polling & Webhook
// ---------------------------------------------------------------------------

struct MapLocalizer {
    entries: BTreeMap<(&'static str, &'static str), &'static str>,
}

impl CommandLocalizer for MapLocalizer {
    fn translate(&self, locale: &str, command: &str) -> Option<String> {
        self.entries
            .get(&(locale, command))
            .map(|s| (*s).to_owned())
    }
}

fn make_command_plugin() -> impl Plugin<(), Infallible, ()> {
    let nested = Router::<(), Infallible, ()>::new()
        .on(
            command("Help").description("Second help description (ignored by first-wins)"),
            |_: Command| async { Ok(Change::Handled) },
        )
        .on(
            command("admin").description("Admin tools"),
            |_: Command| async { Ok(Change::Handled) },
        );
    Router::<(), Infallible, ()>::new()
        .on(
            command("/start").description("Start the bot"),
            |_: Command| async { Ok(Change::Handled) },
        )
        .on(
            command("help").description("Show help"),
            |_: Command| async { Ok(Change::Handled) },
        )
        .mount(nested)
        .on(callback_prefix("go:"), |_: CallbackQuery| async {
            Ok(Change::Handled)
        })
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-P4.1/AC-P4.2 command sync across locales, scopes, empty guard, and startup failure"
)]
async fn ac_p4_1_and_p4_2_command_sync_locales_scopes_empty_guard_and_error_before_on_start() {
    let mut entries = BTreeMap::new();
    entries.insert(("ru", "start"), "Запустить бота");
    entries.insert(("ru", "help"), "Показать справку");
    // Notice: `"missing_cmd"` is in translations, NOT registered -> MUST NOT be fabricated!
    entries.insert(("ru", "missing_cmd"), "Несуществующая команда");
    // Notice: `"admin"` has no `ru` translation -> falls back to registered description!
    let localizer = MapLocalizer { entries };

    let sync_cfg = CommandSyncConfig::new()
        .locales([Some(String::from("en")), Some(String::from("ru"))])
        .scopes([
            CommandScopeConfig::for_scope(BotCommandScope::Default(BotCommandScopeDefault::new())),
            CommandScopeConfig::for_scope(BotCommandScope::AllGroupChats(
                BotCommandScopeAllGroupChats::new(),
            ))
            .exclude(["admin"]),
        ]);

    let (api, calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => ok_response(json!([])),
        _ => interactive_response(call, index),
    });

    let bot = Bot::new(()).plugin(make_command_plugin());
    let actors = Registry::new(bot, || ()).start().expect("actors");
    let started = Arc::new(AtomicBool::new(false));
    let started_flag = Arc::clone(&started);

    let mut running = Polling::new(api.clone(), actors)
        .sync_commands(sync_cfg)
        .command_localizer(localizer)
        .on_start(move |_| started_flag.store(true, Ordering::SeqCst))
        .start()
        .expect("polling start with command sync");
    let mut progress = running.subscribe();
    let _ = progress.wait_for(|p| p.status == Status::Running).await;
    assert!(started.load(Ordering::SeqCst));
    running.stop();
    let _ = running.wait().await;

    // 2 scopes × 2 locales = 4 `setMyCommands` calls!
    let set_calls: Vec<_> = calls
        .snapshot()
        .into_iter()
        .filter(|c| c.method == "setMyCommands")
        .collect();
    assert_eq!(set_calls.len(), 4);

    // Default scope + "en": normalized, sorted, deduped ("admin", "help" with FIRST desc, "start").
    assert_eq!(set_calls[0].body["language_code"], "en");
    assert_eq!(set_calls[0].body["scope"]["type"], "default");
    assert_eq!(
        set_calls[0].body["commands"],
        json!([
            { "command": "admin", "description": "Admin tools" },
            { "command": "help", "description": "Show help" },
            { "command": "start", "description": "Start the bot" }
        ])
    );

    // Default scope + "ru": translated start/help, fallback "Admin tools" for admin, NO fabricated "missing_cmd"!
    assert_eq!(set_calls[1].body["language_code"], "ru");
    assert_eq!(
        set_calls[1].body["commands"],
        json!([
            { "command": "admin", "description": "Admin tools" },
            { "command": "help", "description": "Показать справку" },
            { "command": "start", "description": "Запустить бота" }
        ])
    );

    // Group scope excludes `"admin"` in both locales!
    assert_eq!(set_calls[2].body["scope"]["type"], "all_group_chats");
    assert_eq!(set_calls[2].body["language_code"], "en");
    assert_eq!(
        set_calls[2].body["commands"]
            .as_array()
            .expect("commands array")
            .len(),
        2
    );
    assert_eq!(set_calls[3].body["scope"]["type"], "all_group_chats");
    assert_eq!(set_calls[3].body["language_code"], "ru");
    assert_eq!(
        set_calls[3].body["commands"]
            .as_array()
            .expect("commands array")
            .len(),
        2
    );

    // Empty menu NEVER deletes existing commands unless `.clear_empty(true)` is requested!
    let (empty_api, empty_calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => ok_response(json!([])),
        _ => interactive_response(call, index),
    });
    let empty_actors = Registry::new(Bot::<(), Infallible, _>::new(()), || ())
        .start()
        .expect("empty actors");
    let mut r_no_del = Polling::new(empty_api.clone(), empty_actors)
        .sync_commands(CommandSyncConfig::new())
        .start()
        .expect("start");
    let mut p_no_del = r_no_del.subscribe();
    let _ = p_no_del.wait_for(|p| p.status == Status::Running).await;
    r_no_del.stop();
    let _ = r_no_del.wait().await;
    assert!(
        !empty_calls
            .snapshot()
            .iter()
            .any(|c| c.method == "deleteMyCommands" || c.method == "setMyCommands"),
        "empty menu must not wipe existing commands without explicit opt-in"
    );

    let empty_actors2 = Registry::new(Bot::<(), Infallible, _>::new(()), || ())
        .start()
        .expect("empty actors 2");
    let mut r_del = Polling::new(empty_api, empty_actors2)
        .sync_commands(CommandSyncConfig::new().clear_empty(true))
        .start()
        .expect("start");
    let mut p_del = r_del.subscribe();
    let _ = p_del.wait_for(|p| p.status == Status::Running).await;
    r_del.stop();
    let _ = r_del.wait().await;
    assert!(
        empty_calls
            .snapshot()
            .iter()
            .any(|c| c.method == "deleteMyCommands"),
        "clear_empty(true) must call deleteMyCommands"
    );

    // AC-P4.2: `setMyCommands` failure surfaces at startup BEFORE `on_start` on BOTH Polling & Webhook,
    // and Polling closes actors + reports Status::Failed via on_stop (`R2`).
    let (fail_api, _) = stateful_client(|call, index| {
        if call.method == "setMyCommands" {
            error_response(400, "BOT_COMMAND_INVALID")
        } else {
            interactive_response(call, index)
        }
    });
    let on_start_called = Arc::new(AtomicBool::new(false));
    let on_stop_status = Arc::new(Mutex::new(None));
    let flag = Arc::clone(&on_start_called);
    let stop_spy = Arc::clone(&on_stop_status);
    let actors_fail_poll = Registry::new(Bot::new(()).plugin(make_command_plugin()), || ())
        .start()
        .expect("actors");
    let mut running_fail = Polling::new(fail_api.clone(), actors_fail_poll.clone())
        .sync_commands(CommandSyncConfig::new())
        .on_start(move |_| flag.store(true, Ordering::SeqCst))
        .on_stop(move |st| *stop_spy.lock().expect("stop") = Some(st))
        .start()
        .expect("sync start returns Running handle");
    let poll_err = running_fail.wait().await;
    assert!(matches!(
        poll_err,
        Err(PollError::Commands(CommandSyncError::Api(_)))
    ));
    assert!(!on_start_called.load(Ordering::SeqCst));
    assert!(actors_fail_poll.is_closed());
    assert_eq!(*on_stop_status.lock().expect("stop"), Some(Status::Failed));

    let flag2 = Arc::clone(&on_start_called);
    let actors_fail_wh = Registry::new(Bot::new(()).plugin(make_command_plugin()), || ())
        .start()
        .expect("actors");
    let wh_err = WebhookHandle::setup_with_commands(
        &fail_api,
        actors_fail_wh,
        WebhookConfig::new("https://bot.example.com", "/wh")
            .sync_commands(CommandSyncConfig::new()),
        move |_| {
            flag2.store(true, Ordering::SeqCst);
            ready(())
        },
    )
    .await;
    assert!(matches!(
        wh_err,
        Err(WebhookSetupError::Commands(CommandSyncError::Api(_)))
    ));
    assert!(!on_start_called.load(Ordering::SeqCst));

    // Also verify `fallback_locale`, `InvalidPlan` validation, and `Polling::from_updates().sync_commands()`.
    let mut fb_entries = BTreeMap::new();
    fb_entries.insert(("en", "start"), "English fallback start");
    fb_entries.insert(("de", "help"), "Hilfe");
    let fb_localizer = MapLocalizer {
        entries: fb_entries,
    };
    let fb_cfg = CommandSyncConfig::new()
        .locales([Some(String::from("de"))])
        .fallback_locale("en");
    let (fb_api, fb_calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => error_response(401, "stop"),
        _ => interactive_response(call, index),
    });
    let fb_actors = Registry::new(Bot::new(()).plugin(make_command_plugin()), || ())
        .start()
        .expect("fb actors");
    let mut fb_running = Polling::from_updates(fb_api, fb_actors, |_| Retry::Stop)
        .sync_commands(fb_cfg)
        .command_localizer(fb_localizer)
        .start()
        .expect("from_updates with sync_commands");
    let _ = fb_running.wait().await;
    let fb_set = fb_calls
        .snapshot()
        .into_iter()
        .find(|c| c.method == "setMyCommands")
        .expect("from_updates must publish commands");
    assert_eq!(
        fb_set.body["commands"],
        json!([
            { "command": "admin", "description": "Admin tools" },
            { "command": "help", "description": "Hilfe" },
            { "command": "start", "description": "English fallback start" }
        ])
    );

    // Invalid scope command name fails startup with `CommandSyncError::InvalidPlan` before any API call!
    let (inv_api, inv_calls) = mock::interactive_client();
    let inv_actors = Registry::new(Bot::new(()).plugin(make_command_plugin()), || ())
        .start()
        .expect("inv actors");
    let inv_err = WebhookHandle::setup_with_commands(
        &inv_api,
        inv_actors,
        WebhookConfig::new("https://bot.example.com", "/wh-bad").sync_commands(
            CommandSyncConfig::new()
                .clear_empty(true)
                .scopes([CommandScopeConfig::default_scope().only(["bad-cmd"])]),
        ),
        |_| ready(()),
    )
    .await;
    assert!(matches!(
        inv_err,
        Err(WebhookSetupError::Commands(CommandSyncError::InvalidPlan(
            _
        )))
    ));
    assert!(
        !inv_calls
            .snapshot()
            .iter()
            .any(|c| c.method == "deleteMyCommands" || c.method == "setMyCommands")
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-P4.3 allowed_updates matrix on Polling and Webhook"
)]
async fn ac_p4_3_static_allowed_updates_polling_and_webhook_override_opaque_and_restart_reset() {
    // 1. Narrowed program (empty router + command/callback plugin) + extra UpdateKind::MessageReaction.
    let narrow_bot = Bot::new(())
        .plugin(Router::<(), Infallible, ()>::new()) // empty branch -> neutral!
        .plugin(make_command_plugin());
    assert_eq!(
        narrow_bot.metadata().update_interest,
        UpdateInterest::kinds([UpdateKind::Message, UpdateKind::CallbackQuery])
    );

    let (api_poll, poll_calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => error_response(401, "stop after first poll"),
        _ => interactive_response(call, index),
    });
    let actors_narrow = Registry::new(narrow_bot, || ()).start().expect("actors");
    let mut running = Polling::new(api_poll, actors_narrow)
        .extra_allowed_updates([UpdateKind::MessageReaction])
        .start()
        .expect("start");
    let _ = running.wait().await;
    let first_get_updates = poll_calls
        .snapshot()
        .into_iter()
        .find(|c| c.method == "getUpdates")
        .expect("getUpdates");
    assert_eq!(
        first_get_updates.body["allowed_updates"],
        json!(["callback_query", "message", "message_reaction"])
    );

    // 2. Opaque branches (`on_message`, `fallback`, `filtered`, `unknown`) disable narrowing!
    assert_eq!(
        Bot::new(())
            .plugin(
                Router::<(), Infallible, ()>::new()
                    .on(fallback(), |_: Update| async { Ok(Change::Handled) })
            )
            .metadata()
            .update_interest,
        UpdateInterest::Opaque
    );
    assert_eq!(
        Bot::new(())
            .plugin(
                Router::<(), Infallible, ()>::new().on(filtered(private()), |_: Update| async {
                    Ok(Change::Handled)
                })
            )
            .metadata()
            .update_interest,
        UpdateInterest::Opaque
    );
    assert_eq!(
        Bot::new(())
            .plugin(
                Router::<(), Infallible, ()>::new()
                    .on(unknown(), |_: Update| async { Ok(Change::Handled) })
            )
            .metadata()
            .update_interest,
        UpdateInterest::Opaque
    );

    let opaque_bot = Bot::new(()).plugin(make_command_plugin()).plugin(
        Router::<(), Infallible, ()>::new().on(on_message(|m| m.text.clone()), |_: String| async {
            Ok(Change::Handled)
        }),
    );
    assert_eq!(
        opaque_bot.metadata().update_interest,
        UpdateInterest::Opaque
    );

    let (api_restart, restart_calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => error_response(401, "stop"),
        _ => interactive_response(call, index),
    });
    let actors_opaque = Registry::new(opaque_bot, || ()).start().expect("actors");
    let mut running_opaque = Polling::new(api_restart, actors_opaque)
        .extra_allowed_updates([UpdateKind::Poll])
        .start()
        .expect("start");
    let _ = running_opaque.wait().await;
    let reset_get_updates = restart_calls
        .snapshot()
        .into_iter()
        .find(|c| c.method == "getUpdates")
        .expect("getUpdates");
    assert_eq!(
        reset_get_updates.body["allowed_updates"],
        json!([]),
        "restart with opaque branch (and no opt-in kinds) must send empty allowed_updates to reset Telegram filter"
    );

    // 2b. Opaque branch + opt-in Telegram update (`message_reaction`) MUST preserve `message_reaction`
    //     without re-enabling narrowing (never drops opt-in updates via `[]`)!
    let opaque_plus_reaction = Bot::new(()).plugin(
        Router::<(), Infallible, ()>::new()
            .on(message_reaction, |_: MessageReactionUpdated| async {
                Ok(Change::Handled)
            })
            .on(fallback(), |_: Update| async { Ok(Change::Handled) }),
    );
    let (api_opt, opt_calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => error_response(401, "stop"),
        _ => interactive_response(call, index),
    });
    let actors_opt = Registry::new(opaque_plus_reaction, || ())
        .start()
        .expect("actors");
    let mut running_opt = Polling::new(api_opt, actors_opt).start().expect("start");
    let _ = running_opt.wait().await;
    let opt_allowed: Vec<String> = serde_json::from_value(
        opt_calls
            .snapshot()
            .into_iter()
            .find(|c| c.method == "getUpdates")
            .expect("getUpdates")
            .body["allowed_updates"]
            .clone(),
    )
    .expect("allowed_updates list");
    assert!(opt_allowed.contains(&String::from("message")));
    assert!(opt_allowed.contains(&String::from("message_reaction")));
    assert!(
        opt_allowed.len() > 20,
        "must stay un-narrowed while keeping opt-in kind"
    );

    // 3. Explicit override wins even over opaque router!
    let (api_ovr, ovr_calls) = stateful_client(|call, index| match call.method {
        "getUpdates" => error_response(401, "stop"),
        _ => interactive_response(call, index),
    });
    let actors_ovr = Registry::new(
        Bot::new(()).plugin(
            Router::<(), Infallible, ()>::new()
                .on(on_message(|m| m.text.clone()), |_: String| async {
                    Ok(Change::Handled)
                }),
        ),
        || (),
    )
    .start()
    .expect("actors");
    let mut running_ovr = Polling::new(api_ovr, actors_ovr)
        .allowed_updates_override([UpdateKind::Message])
        .start()
        .expect("start");
    let _ = running_ovr.wait().await;
    let ovr_get_updates = ovr_calls
        .snapshot()
        .into_iter()
        .find(|c| c.method == "getUpdates")
        .expect("getUpdates");
    assert_eq!(ovr_get_updates.body["allowed_updates"], json!(["message"]));

    // 4. Repeat static inference, opaque reset, and explicit override on `WebhookHandle::setup` (`R4`)!
    let (api_wh, wh_calls) = mock::interactive_client();
    let actors_wh_narrow = Registry::new(Bot::new(()).plugin(make_command_plugin()), || ())
        .start()
        .expect("actors");
    let _h1 = WebhookHandle::setup(
        &api_wh,
        actors_wh_narrow,
        WebhookConfig::new("https://bot.example.com", "/wh1")
            .extra_allowed_updates([UpdateKind::WidgetQuery]),
        |_| ready(()),
    )
    .await
    .expect("wh narrow");

    let actors_wh_opaque = Registry::new(
        Bot::new(()).plugin(
            Router::<(), Infallible, ()>::new()
                .on(on_message(|m| m.text.clone()), |_: String| async {
                    Ok(Change::Handled)
                }),
        ),
        || (),
    )
    .start()
    .expect("actors");
    let _h2 = WebhookHandle::setup(
        &api_wh,
        actors_wh_opaque,
        WebhookConfig::new("https://bot.example.com", "/wh2")
            .extra_allowed_updates([UpdateKind::Poll]),
        |_| ready(()),
    )
    .await
    .expect("wh opaque");

    let set_whs: Vec<_> = wh_calls
        .snapshot()
        .into_iter()
        .filter(|c| c.method == "setWebhook")
        .collect();
    assert_eq!(set_whs.len(), 2);
    assert_eq!(
        set_whs[0].body["allowed_updates"],
        json!(["callback_query", "message", "widget_query"])
    );
    assert_eq!(set_whs[1].body["allowed_updates"], json!([]));

    // Smoke-check CommandSpec normalization directly.
    assert_eq!(CommandSpec::from_raw("/Start", "hi").command, "start");
}

// ---------------------------------------------------------------------------
// P7.1 (outbound albums) + P7.2 & P7.3 (inbound album assembly & D1 wait bypass)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ac_p7_1_outbound_albums_validate_count_and_mix_before_reading_files() {
    let (api, calls) = mock::interactive_client();
    let missing = InputFile::path(PathBuf::from("/nonexistent/must_not_be_read.jpg"));

    // 1 item rejected before reading missing file!
    assert_eq!(
        Album::new()
            .photo(missing.clone())
            .build()
            .expect_err("1 item must fail"),
        AlbumError::InvalidCount(1)
    );

    // 11 items rejected before reading missing file!
    let mut eleven = Album::new();
    for _ in 0..11 {
        eleven = eleven.photo(missing.clone());
    }
    assert_eq!(
        eleven.build().expect_err("11 items must fail"),
        AlbumError::InvalidCount(11)
    );

    // Incompatible mix (photo + document, audio + document) rejected before reading files!
    assert_eq!(
        Album::new()
            .photo(missing.clone())
            .document(missing.clone())
            .build()
            .expect_err("photo+doc must fail"),
        AlbumError::IncompatibleMediaTypes
    );
    assert_eq!(
        Album::new()
            .audio(missing.clone())
            .document(missing.clone())
            .build()
            .expect_err("audio+doc must fail"),
        AlbumError::IncompatibleMediaTypes
    );

    // Raw `SendMediaGroup` validation also blocks invalid 1-item group pre-send!
    let raw_invalid = SendMediaGroup::new(1, vec![AlbumItem::Photo(InputMediaPhoto::new("p1"))]);
    assert!(matches!(
        api.execute(raw_invalid).await,
        Err(ClientError::InvalidRequest { .. })
    ));
    assert!(
        calls.is_empty(),
        "invalid albums must fail before reading files or transport"
    );

    // Valid mixed photo + video album preserves order & captions!
    let valid_mix = Album::new()
        .photo_with("photo_1", |p| p.caption("First caption"))
        .video_with("video_2", |v| v.caption("Second"))
        .build()
        .expect("valid photo+video album");
    let sent = api
        .execute(SendMediaGroup::new(42, valid_mix))
        .await
        .expect("send photo+video");
    assert_eq!(sent.len(), 2);
    let req_body = &calls.snapshot()[0].body;
    assert_eq!(req_body["media"][0]["type"], "photo");
    assert_eq!(req_body["media"][0]["caption"], "First caption");
    assert_eq!(req_body["media"][1]["type"], "video");
    assert_eq!(req_body["media"][1]["caption"], "Second");

    // Homogeneous document & audio groups succeed!
    let docs = Album::new()
        .document("doc_1")
        .document("doc_2")
        .build()
        .expect("docs");
    assert_eq!(
        api.execute(SendMediaGroup::new(42, docs))
            .await
            .expect("send docs")
            .len(),
        2
    );
    let audios = Album::new()
        .audio("aud_1")
        .audio("aud_2")
        .build()
        .expect("audios");
    assert_eq!(
        api.execute(SendMediaGroup::new(42, audios))
            .await
            .expect("send audios")
            .len(),
        2
    );
}

#[tokio::test(start_paused = true)]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-P7.2/AC-P7.3 inbound album assembly, cross-chat isolation, shutdown, and D1 wait bypass"
)]
async fn ac_p7_2_and_p7_3_inbound_albums_cross_chat_sliding_window_switch_shutdown_and_d1_wait() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct SeenAlbum {
        chat_id: i64,
        sender_id: Option<i64>,
        group_id: String,
        file_ids: Vec<String>,
        caption: Option<String>,
    }

    #[derive(Clone, Default)]
    struct AlbumDeps {
        albums: Arc<Mutex<Vec<SeenAlbum>>>,
        single_wait_photos: Arc<Mutex<Vec<String>>>,
        allowed_senders: Arc<Mutex<Vec<i64>>>,
    }
    impl Provides<AlbumDeps> for AlbumDeps {
        fn provide(&self) -> &AlbumDeps {
            self
        }
    }

    struct WaitPhotoPlugin;
    impl Plugin<(), Infallible, AlbumDeps, Update> for WaitPhotoPlugin {
        fn handle(
            &self,
            ctx: Context<'_, (), AlbumDeps, Update>,
        ) -> impl Future<Output = Result<Change<()>, Infallible>> + Send {
            if ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
                == Some("/wait_one_photo")
            {
                ctx.wait().arm::<Infallible>(wait_photo().then(
                    |photo_input: PhotoInput, next_ctx: Context<'_, (), AlbumDeps, Update>| {
                        next_ctx
                            .deps
                            .single_wait_photos
                            .lock()
                            .expect("single")
                            .push(photo_input.file_id);
                        ready(Ok(Change::Handled))
                    },
                ));
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let deps = AlbumDeps {
        albums: Arc::new(Mutex::new(Vec::new())),
        single_wait_photos: Arc::new(Mutex::new(Vec::new())),
        allowed_senders: Arc::new(Mutex::new(vec![10, 20])),
    };

    let album_router = Router::<(), Infallible, AlbumDeps>::new().on(
        album,
        |incoming: IncomingAlbum, Res(d): Res<AlbumDeps>| async move {
            // Re-check permissions on the assembled album action (`AC-P7.3`)!
            let sender_id = incoming
                .first()
                .and_then(|m| m.from.as_deref())
                .map(|u| u.id);
            let permitted = sender_id
                .is_some_and(|uid| d.allowed_senders.lock().expect("allow").contains(&uid));
            if !permitted {
                return Ok(Change::Handled);
            }
            let file_ids = incoming
                .photo_file_ids()
                .into_iter()
                .map(str::to_owned)
                .collect();
            d.albums.lock().expect("albums").push(SeenAlbum {
                chat_id: incoming.chat_id,
                sender_id,
                group_id: incoming.media_group_id.clone(),
                file_ids,
                caption: incoming.caption().map(str::to_owned),
            });
            Ok(Change::Handled)
        },
    );

    let bot = Bot::new(deps.clone()).plugin((WaitPhotoPlugin, album_router));
    let actors = Registry::new(bot, || ())
        .session_key(by_chat)
        .media_groups(
            AlbumConfig::default()
                .debounce(Duration::from_millis(300))
                .shutdown(AlbumShutdown::Flush),
        )
        .start()
        .expect("actors");

    // 1. Cross-chat isolation: SAME `media_group_id = "mg-shared"` in chat -10 and chat -20 MUST NOT merge!
    let c1 = Factory {
        chat_id: -10,
        user_id: 10,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };
    let c2 = Factory {
        chat_id: -20,
        user_id: 20,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };

    let _ = actors
        .try_dispatch(c1.media_group_photo(1, "mg-shared", "c1_p1", Some("Chat1")))
        .expect("dispatch c1_p1")
        .await;
    let _ = actors
        .try_dispatch(c2.media_group_photo(2, "mg-shared", "c2_p1", Some("Chat2")))
        .expect("dispatch c2_p1")
        .await;

    // 2. Sliding window refresh: at t=200ms, part 2 arrives for chat -10 extending deadline to t=500ms.
    //    At t=350ms (past original 300ms deadline!), chat -20 flushes, while chat -10 STILL waits!
    advance(Duration::from_millis(200)).await;
    yield_now().await;
    let _ = actors
        .try_dispatch(c1.media_group_photo(3, "mg-shared", "c1_p2", None))
        .expect("dispatch c1_p2")
        .await;

    advance(Duration::from_millis(150)).await; // t = 350ms
    yield_now().await;
    {
        let seen = deps.albums.lock().expect("albums").clone();
        assert_eq!(seen.len(), 1, "only chat -20 should have flushed at 350ms");
        assert_eq!(seen[0].chat_id, -20);
        assert_eq!(seen[0].file_ids, vec!["c2_p1"]);
    }

    // 3. Same-sender group switch: before 500ms, user 10 sends new `media_group_id = "mg-next"`,
    //    which immediately flushes `"mg-shared"` and buffers `"mg-next"`!
    //    And a DIFFERENT sender (user 99, unpermitted) in the SAME chat -10 with `"mg-next"`
    //    is isolated from user 10's fragments AND fails permission re-check (`AC-P7.3`)!
    let _ = actors
        .try_dispatch(c1.media_group_photo(4, "mg-next", "c1_next_1", None))
        .expect("dispatch c1_next_1")
        .await;
    let intruder = Factory {
        chat_id: -10,
        user_id: 99,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };
    let _ = actors
        .try_dispatch(intruder.media_group_photo(5, "mg-next", "intruder_p1", Some("Spoof")))
        .expect("dispatch intruder")
        .await;

    // Advance past debounce -> `"mg-next"` flushes for user 10 (without intruder's photo or caption!),
    // while intruder's album is dropped by permission re-check.
    advance(Duration::from_millis(400)).await;
    yield_now().await;
    {
        let seen = deps.albums.lock().expect("albums").clone();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1].chat_id, -10);
        assert_eq!(seen[1].group_id, "mg-shared");
        assert_eq!(seen[1].file_ids, vec!["c1_p1", "c1_p2"]);
        assert_eq!(seen[1].caption.as_deref(), Some("Chat1"));
        assert_eq!(seen[2].chat_id, -10);
        assert_eq!(seen[2].sender_id, Some(10));
        assert_eq!(seen[2].group_id, "mg-next");
        assert_eq!(seen[2].file_ids, vec!["c1_next_1"]);
        assert_eq!(
            seen[2].caption, None,
            "intruder caption must not leak into user 10's album"
        );
    }

    // 4. During an active single-item D1 wait (`wait_photo`), media_group photos arrive ONE BY ONE
    //    without waiting for album debounce (`AC-P7.2`)!
    assert_eq!(
        actors
            .try_dispatch(c1.text(10, "/wait_one_photo"))
            .expect("start wait")
            .await
            .expect("armed"),
        Outcome::Handled
    );
    assert_eq!(
        actors
            .try_dispatch(c1.media_group_photo(11, "mg-during-wait", "direct_wait_photo", None))
            .expect("dispatch direct wait photo")
            .await
            .expect("delivered directly to wait"),
        Outcome::Handled
    );
    assert_eq!(
        *deps.single_wait_photos.lock().expect("single"),
        vec!["direct_wait_photo"]
    );

    // 5. Pending album flushes cleanly on graceful shutdown (`AlbumShutdown::Flush`)!
    let _ = actors
        .try_dispatch(c1.media_group_photo(12, "mg-shutdown", "shut_p1", Some("BeforeStop")))
        .expect("dispatch shutdown part")
        .await;
    assert!(actors.shutdown(Duration::from_secs(2)).await);
    let final_seen = deps.albums.lock().expect("albums").clone();
    assert_eq!(
        final_seen.last().expect("flushed album").group_id,
        "mg-shutdown"
    );
    assert_eq!(
        final_seen.last().expect("flushed album").file_ids,
        vec!["shut_p1"]
    );
}

// ---------------------------------------------------------------------------
// Regression & completeness tests for hardened P3/P7 runtime contracts
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn early_filters_stack_closed_registry_and_polling_nokey() {
    // 1. Stacked early filters: first `Stop` skips second filter; closed registry returns `Closed` before filter!
    let second_ran = Arc::new(AtomicUsize::new(0));
    let second_spy = Arc::clone(&second_ran);
    let actors = Registry::new(Bot::<(), Infallible, _>::new(()), || ())
        .early_filter(|u: &Update, (): &(), _: &mut TurnScope| {
            if u.update_id == 1 {
                EarlyAction::Stop
            } else {
                EarlyAction::Continue
            }
        })
        .early_filter(move |_: &Update, (): &(), _: &mut TurnScope| {
            second_spy.fetch_add(1, Ordering::SeqCst);
            EarlyAction::Continue
        })
        .start()
        .expect("actors");
    let f = Factory::default();
    assert_eq!(
        actors
            .try_dispatch(f.text(1, "stopped"))
            .expect("stopped")
            .await
            .expect("ok"),
        Outcome::Unmatched
    );
    assert_eq!(
        second_ran.load(Ordering::SeqCst),
        0,
        "Stop from first early_filter must prevent second early_filter"
    );

    // Polling early filter drops keyless update before `NoKey` error!
    let keyless: Update = serde_json::from_value(json!({ "update_id": 1 })).expect("keyless");
    let (poll_api, _) = stateful_client(move |call, n| match (call.method, n) {
        ("getUpdates", 0) => ok_response(json!([keyless])),
        ("getUpdates", _) => error_response(401, "done"),
        _ => interactive_response(call, n),
    });
    let mut running = Polling::from_updates(poll_api, actors.clone(), |_| Retry::Stop)
        .start()
        .expect("start");
    let res = running.wait().await;
    assert!(
        matches!(res, Err(PollError::Api(_))),
        "keyless stopped by early_filter must NOT fail with NoKey, got: {res:?}"
    );
    // Registry is now closed -> try_dispatch MUST return Closed, NOT Ok(Unmatched) from early_filter!
    let err = actors
        .try_dispatch(f.text(1, "after close"))
        .expect_err("closed registry must reject");
    assert_eq!(err.reason, RejectReason::Closed);
}

#[tokio::test(start_paused = true)]
#[expect(
    clippy::too_many_lines,
    reason = "verifies RoleGuardLayer, Router::authorize, and cache invalidation end-to-end"
)]
async fn role_checker_router_group_guards_and_invalidation() {
    let role_mode = Arc::new(Mutex::new("administrator"));
    let rm = Arc::clone(&role_mode);

    let (role_api, _) = stateful_client(move |call, _| {
        assert_eq!(call.method, "getChatMember");
        let status = *rm.lock().expect("mode");
        ok_response(json!({
            "status": status,
            "user": { "id": call.body["user_id"], "is_bot": false, "first_name": "U" },
            "is_anonymous": false, "can_be_edited": false, "can_manage_chat": true,
            "can_delete_messages": true, "can_manage_video_chats": false,
            "can_restrict_members": false, "can_promote_members": false,
            "can_change_info": false, "can_invite_users": false,
            "can_post_stories": false, "can_edit_stories": false,
            "can_delete_stories": false, "can_send_welcome_messages": false
        }))
    });

    let checker = RoleChecker::new(1, role_api.clone(), Duration::from_secs(60));
    let allowed_hits = Arc::new(AtomicUsize::new(0));
    let denied_hits = Arc::new(AtomicUsize::new(0));
    let ah = Arc::clone(&allowed_hits);
    let dh = Arc::clone(&denied_hits);

    let guarded_router = Router::<(), ClientError<serde_json::Error>, ()>::new()
        .on(command("mod"), move |_: Command| {
            let ah = Arc::clone(&ah);
            async move {
                ah.fetch_add(1, Ordering::SeqCst);
                Ok(Change::Handled)
            }
        })
        .layer(
            checker.guard_layer(Role::Admin, RoleFreshness::Cached, move |_d: RoleDenied| {
                let dh = Arc::clone(&dh);
                async move {
                    dh.fetch_add(1, Ordering::SeqCst);
                    Ok(Change::Handled)
                }
            }),
        );

    let checker_auth = checker.clone();
    let auth_hits = Arc::new(AtomicUsize::new(0));
    let auh = Arc::clone(&auth_hits);
    let auth_router = Router::<(), ClientError<serde_json::Error>, (), RoleGrant>::new()
        .on(
            command("owner"),
            move |_: Command, grant: Grant<RoleGrant>| {
                let auh = Arc::clone(&auh);
                async move {
                    assert!(grant.role.is_owner());
                    auh.fetch_add(1, Ordering::SeqCst);
                    Ok(Change::Handled)
                }
            },
        )
        .authorize(
            move |target: Option<RoleTarget>| {
                let c = checker_auth.clone();
                async move {
                    c.check_access(target, Role::Owner, RoleFreshness::Fresh)
                        .await
                }
            },
            |_d: RoleDenied| async { Ok(Change::Handled) },
        );

    let role_bot = Bot::new(()).plugin((guarded_router, auth_router));
    let role_actors = Registry::new(role_bot, || ()).start().expect("role actors");
    let gf = Factory {
        chat_id: -50,
        user_id: 7,
        chat_type: "supergroup".into(),
        ..Factory::default()
    };

    // Admin allowed by `RoleGuardLayer`, denied by `Owner` `.authorize`!
    assert_eq!(
        role_actors
            .try_dispatch(gf.text(1, "/mod"))
            .expect("admit")
            .await
            .expect("ok"),
        Outcome::Handled
    );
    assert_eq!(allowed_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        role_actors
            .try_dispatch(gf.text(2, "/owner"))
            .expect("admit")
            .await
            .expect("ok"),
        Outcome::Handled
    );
    assert_eq!(auth_hits.load(Ordering::SeqCst), 0);

    // Demote user + invalidate cache -> `RoleGuardLayer` now denies!
    *role_mode.lock().expect("mode") = "member";
    checker.invalidate(-50, 7);
    assert_eq!(
        role_actors
            .try_dispatch(gf.text(3, "/mod"))
            .expect("admit")
            .await
            .expect("ok"),
        Outcome::Handled
    );
    assert_eq!(allowed_hits.load(Ordering::SeqCst), 1);
    assert_eq!(denied_hits.load(Ordering::SeqCst), 1);
    assert!(role_actors.shutdown(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn role_checker_fences_stale_in_flight_lookup_on_invalidate() {
    use relega_client::model::ChatMember;
    use relega_client::requests::GetChatMember;

    #[derive(Clone)]
    struct GatedRoleApi {
        entered: Arc<Notify>,
        release: Arc<Notify>,
        calls: Arc<AtomicUsize>,
    }

    impl Execute<GetChatMember> for GatedRoleApi {
        type Error = Infallible;

        async fn execute(&self, request: GetChatMember) -> Result<ChatMember, Self::Error> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let status = if call == 0 {
                self.entered.notify_one();
                self.release.notified().await;
                "administrator"
            } else {
                "member"
            };
            let member: ChatMember = serde_json::from_value(json!({
                "status": status,
                "user": { "id": request.user_id, "is_bot": false, "first_name": "U" },
                "is_anonymous": false, "can_be_edited": false, "can_manage_chat": true,
                "can_delete_messages": true, "can_manage_video_chats": false,
                "can_restrict_members": false, "can_promote_members": false,
                "can_change_info": false, "can_invite_users": false,
                "can_post_stories": false, "can_edit_stories": false,
                "can_delete_stories": false, "can_send_welcome_messages": false
            }))
            .expect("chat member");
            Ok(member)
        }
    }

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let api = GatedRoleApi {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        calls: Arc::clone(&calls),
    };
    let checker = RoleChecker::new(1, api, Duration::from_secs(60));

    let stale_checker = checker.clone();
    let stale_task =
        tokio::spawn(async move { stale_checker.role_cached(-50, 7).await.expect("stale") });
    entered.notified().await;

    // Invalidate while the first getChatMember RPC is still in flight.
    checker.invalidate(-50, 7);
    release.notify_one();
    assert_eq!(stale_task.await.expect("join"), Role::Admin);

    // Subsequent cached lookup must NOT read the fenced stale Admin result!
    assert_eq!(
        checker
            .role_cached(-50, 7)
            .await
            .expect("fresh after fence"),
        Role::Member
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn typing_stops_on_success_cancellation_and_owner_exit() {
    let (api, calls) = mock::interactive_client();
    let bot = Bot::new(ApiDeps(api.clone())).plugin(
        Router::<(), Infallible, ApiDeps>::new()
            .on(exact("fast"), |_: Text| async { Ok(Change::Handled) })
            .on(exact("hang"), |_: Text| async {
                sleep(Duration::from_secs(60)).await;
                Ok(Change::Handled)
            })
            .layer(typing_layer::<MockClient>()),
    );
    let actors = Registry::new(bot, || ()).start().expect("actors");
    let f = Factory::default();

    // 1. Success stops typing cleanly (and reaches quiescence).
    assert_eq!(
        actors
            .try_dispatch(f.text(1, "fast"))
            .expect("fast")
            .await
            .expect("ok"),
        Outcome::Handled
    );
    let after_ok = calls.len();
    assert_eq!(after_ok, 1);
    advance(Duration::from_secs(10)).await;
    yield_now().await;
    assert_eq!(calls.len(), after_ok, "typing must stop on normal success");

    // 2. Owner exit (force-stop via short shutdown grace) stops typing cleanly.
    let _hang_ticket = actors.try_dispatch(f.text(2, "hang")).expect("hang");
    yield_now().await;
    advance(Duration::from_millis(50)).await;
    yield_now().await;
    let before_force = calls.len();
    assert!(before_force > after_ok);
    assert!(!actors.shutdown(Duration::from_millis(10)).await);
    let after_force = calls.len();
    advance(Duration::from_secs(12)).await;
    yield_now().await;
    assert_eq!(
        calls.len(),
        after_force,
        "typing must stop on actor owner exit"
    );

    // 3. Direct task cancellation (abort) stops ChatActionGuard via Drop.
    let cancel_before = calls.len();
    let api_c = api.clone();
    let handle = tokio::spawn(async move {
        let _g = ChatActionGuard::typing(api_c, ChatTarget::new(9)).await;
        sleep(Duration::from_secs(30)).await;
    });
    yield_now().await;
    handle.abort();
    let _ = handle.await;
    let cancel_after = calls.len();
    assert_eq!(cancel_after - cancel_before, 1);
    advance(Duration::from_secs(12)).await;
    yield_now().await;
    assert_eq!(
        calls.len(),
        cancel_after,
        "typing must stop on task cancellation"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end album opt-in, shutdown flush/drop, revocation, and panic quarantine scenario"
)]
#[tokio::test(start_paused = true)]
async fn album_opt_in_default_off_drop_shutdown_exit_order_revocation_and_panic_quarantine() {
    #[derive(Clone, Default)]
    struct TelemetryRecorder(Arc<Mutex<Vec<String>>>);
    impl TelemetrySink for TelemetryRecorder {
        fn on_event(&self, event: &RuntimeEvent) {
            let label = match event {
                RuntimeEvent::TurnStarted { .. } => "TurnStarted",
                RuntimeEvent::TurnFinished { outcome, .. } => match outcome {
                    TurnOutcomeKind::Panicked => "TurnFinished:Panicked",
                    _ => "TurnFinished",
                },
                RuntimeEvent::ActorPanicked { .. } => "ActorPanicked",
                RuntimeEvent::ActorQuarantined { .. } => "ActorQuarantined",
                RuntimeEvent::ActorExited { reason, .. } => match reason {
                    ActorExitReason::RestartBudgetExceeded => "ActorExited:Quarantined",
                    ActorExitReason::Shutdown => "ActorExited:Shutdown",
                    _ => "ActorExited",
                },
                _ => return,
            };
            self.0.lock().expect("tel").push(label.to_owned());
        }
    }

    // 1. Default-off (no `.media_groups(...)`): photos with media_group_id arrive individually!
    let singles = Arc::new(AtomicUsize::new(0));
    let sp = Arc::clone(&singles);
    let default_bot = Bot::new(()).plugin(Router::<(), Infallible, ()>::new().on(
        photo,
        move |_: Photo| {
            let sp = Arc::clone(&sp);
            async move {
                sp.fetch_add(1, Ordering::SeqCst);
                Ok(Change::Handled)
            }
        },
    ));
    let default_actors = Registry::new(default_bot, || ()).start().expect("actors");
    let f = Factory::default();
    let _ = default_actors
        .try_dispatch(f.media_group_photo(1, "g1", "f1", None))
        .expect("p1")
        .await;
    let _ = default_actors
        .try_dispatch(f.media_group_photo(2, "g1", "f2", None))
        .expect("p2")
        .await;
    assert_eq!(singles.load(Ordering::SeqCst), 2);
    assert!(default_actors.shutdown(Duration::from_secs(1)).await);

    // 2. `AlbumShutdown::Flush`: `TurnFinished` MUST strictly precede `ActorExited:Shutdown`!
    //    AND mid-album permission revocation + idle timeout pause while album open!
    let tel = TelemetryRecorder::default();
    let allowed = Arc::new(AtomicBool::new(true));
    let al = Arc::clone(&allowed);
    let saved = Arc::new(AtomicUsize::new(0));
    let sv = Arc::clone(&saved);
    let flush_bot = Bot::new(()).plugin(Router::<(), Infallible, ()>::new().on(
        album,
        move |_: IncomingAlbum| {
            let al = Arc::clone(&al);
            let sv = Arc::clone(&sv);
            async move {
                if al.load(Ordering::SeqCst) {
                    sv.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Change::Handled)
            }
        },
    ));
    let flush_actors = Registry::new(flush_bot, || ())
        .idle_timeout(Some(Duration::from_millis(100)))
        .media_groups(
            AlbumConfig::new()
                .debounce(Duration::from_millis(500))
                .shutdown(AlbumShutdown::Flush),
        )
        .start()
        .expect("flush actors");
    let _ = flush_actors.add_sink(tel.clone());

    // Push part 1, advance 200ms (> idle_timeout 100ms, < debounce 500ms): actor stays alive!
    let _ = flush_actors
        .try_dispatch(f.media_group_photo(10, "g-open", "f1", None))
        .expect("p1")
        .await;
    advance(Duration::from_millis(200)).await;
    yield_now().await;
    assert_eq!(
        flush_actors.worker_tasks(),
        1,
        "idle eviction must not kill actor with an open album"
    );
    // Revoke permission mid-album before shutdown flush -> flushed turn sees revoked state!
    allowed.store(false, Ordering::SeqCst);
    assert!(flush_actors.shutdown(Duration::from_secs(2)).await);
    assert_eq!(
        saved.load(Ordering::SeqCst),
        0,
        "mid-album revocation must block save on flush"
    );
    let events = tel.0.lock().expect("tel").clone();
    let last_finished = events
        .iter()
        .rposition(|e| e == "TurnFinished")
        .expect("TurnFinished recorded");
    let exited = events
        .iter()
        .position(|e| e == "ActorExited:Shutdown")
        .expect("ActorExited recorded");
    assert!(
        last_finished < exited,
        "AlbumShutdown::Flush turn must finish BEFORE ActorExited: {events:?}"
    );

    // 3. `AlbumShutdown::Drop` discards buffered album on shutdown without dispatching!
    let drop_hits = Arc::new(AtomicUsize::new(0));
    let dh = Arc::clone(&drop_hits);
    let drop_bot = Bot::new(()).plugin(Router::<(), Infallible, ()>::new().on(
        album,
        move |_: IncomingAlbum| {
            let dh = Arc::clone(&dh);
            async move {
                dh.fetch_add(1, Ordering::SeqCst);
                Ok(Change::Handled)
            }
        },
    ));
    let drop_actors = Registry::new(drop_bot, || ())
        .media_groups(
            AlbumConfig::new()
                .debounce(Duration::from_secs(5))
                .shutdown(AlbumShutdown::Drop),
        )
        .start()
        .expect("drop actors");
    let _ = drop_actors
        .try_dispatch(f.media_group_photo(20, "g-drop", "f1", None))
        .expect("p1")
        .await;
    assert!(drop_actors.shutdown(Duration::from_secs(1)).await);
    assert_eq!(drop_hits.load(Ordering::SeqCst), 0);

    // 4. Panicking assembled album turn counts against `RestartBudget` and quarantines the key!
    let panic_tel = TelemetryRecorder::default();
    let panic_bot = Bot::new(()).plugin(Router::<(), Infallible, ()>::new().on(
        album,
        |_: IncomingAlbum| async {
            panic!("album handler boom");
        },
    ));
    let panic_actors = Registry::new(panic_bot, || ())
        .restart_budget(1, Duration::from_secs(60))
        .media_groups(
            AlbumConfig::new()
                .debounce(Duration::from_millis(50))
                .max_parts_per_group(1),
        )
        .start()
        .expect("panic actors");
    let _ = panic_actors.add_sink(panic_tel.clone());
    let _ = panic_actors
        .try_dispatch(f.media_group_photo(30, "g-boom-1", "f1", None))
        .expect("p1")
        .await;
    for _ in 0..5 {
        yield_now().await;
    }
    let _ = panic_actors
        .try_dispatch(f.media_group_photo(31, "g-boom-2", "f2", None))
        .expect("p2")
        .await;
    for _ in 0..5 {
        yield_now().await;
    }
    let pe = panic_tel.0.lock().expect("tel").clone();
    assert!(
        pe.iter().any(|e| e == "ActorQuarantined"),
        "panicking assembled album turns must obey RestartBudget and quarantine: {pe:?}"
    );
    assert!(panic_actors.shutdown(Duration::from_secs(1)).await);
}

#[test]
fn album_buffer_stale_timer_limits_late_fragments_and_snapshot_restore() {
    use relega_core::album::AlbumBuffer;
    use relega_core::update::Initiator;

    let media_msg = |chat_id: i64, user_id: i64, msg_id: i64, group: &str| {
        let f = Factory {
            chat_id,
            user_id,
            chat_type: "supergroup".into(),
            ..Factory::default()
        };
        *f.media_group_photo(msg_id, group, "file_id", None)
            .message
            .expect("message")
    };

    // 1. Stale generation timer must NOT flush a refreshed album.
    let mut buf = AlbumBuffer::new(AlbumConfig::new().debounce(Duration::from_millis(500)));
    let first = buf
        .push(1, media_msg(10, 1, 100, "g1"), 0)
        .expect("buffered");
    let stale_timer = first.timer.expect("timer 1");
    assert_eq!(stale_timer.deadline_ms, 500);

    let second = buf
        .push(2, media_msg(10, 1, 101, "g1"), 300)
        .expect("refreshed");
    let fresh_timer = second.timer.expect("timer 2");
    assert_eq!(fresh_timer.deadline_ms, 800);
    assert_ne!(stale_timer.generation, fresh_timer.generation);
    assert!(
        buf.on_timer(&stale_timer.key, stale_timer.generation)
            .is_none()
    );
    assert_eq!(buf.len(), 1);
    let flushed = buf
        .on_timer(&fresh_timer.key, fresh_timer.generation)
        .expect("flushed by fresh timer");
    assert_eq!(flushed.len(), 2);
    assert!(buf.is_empty());

    // 2. max_parts_per_group, max_buffered_groups, late fragments, and sender isolation.
    let cfg = AlbumConfig::new()
        .debounce(Duration::from_millis(500))
        .max_parts_per_group(3)
        .max_buffered_groups(2);
    let mut bounded = AlbumBuffer::new(cfg);
    assert!(
        bounded
            .push(1, media_msg(1, 10, 1, "gA"), 0)
            .expect("p1")
            .flushed
            .is_empty()
    );
    assert!(
        bounded
            .push(2, media_msg(1, 10, 2, "gA"), 100)
            .expect("p2")
            .flushed
            .is_empty()
    );
    let third = bounded.push(3, media_msg(1, 10, 3, "gA"), 200).expect("p3");
    assert_eq!(third.flushed.len(), 1);
    assert_eq!(third.flushed[0].len(), 3);
    assert!(third.timer.is_none());

    let late = bounded
        .push(4, media_msg(1, 10, 4, "gA"), 900)
        .expect("late");
    assert!(late.flushed.is_empty());
    assert_eq!(bounded.len(), 1);

    assert!(
        bounded
            .push(5, media_msg(2, 20, 5, "gA"), 950)
            .expect("other chat")
            .flushed
            .is_empty()
    );
    let overflow = bounded
        .push(6, media_msg(3, 30, 6, "gA"), 960)
        .expect("overflow");
    assert_eq!(overflow.flushed.len(), 1);
    assert_eq!(overflow.flushed[0].chat_id, 1);
    assert_eq!(overflow.flushed[0].len(), 1);
    assert_eq!(bounded.len(), 2);

    // 3. Snapshot/restore preserves order, sender isolation, and earliest timer.
    let snap_cfg = AlbumConfig::new().debounce(Duration::from_millis(400));
    let mut snap_buf = AlbumBuffer::new(snap_cfg);
    let _ = snap_buf.push(10, media_msg(7, 1, 1, "g1"), 100);
    let _ = snap_buf.push(11, media_msg(7, 2, 2, "g1"), 120);
    let snap = snap_buf.snapshot();
    let mut restored = AlbumBuffer::restore(snap_cfg, snap);
    assert_eq!(restored.len(), 2);
    assert_eq!(restored.next_timer().expect("timer").deadline_ms, 500);
    let drained = restored.drain_all();
    assert_eq!(drained[0].sender, Initiator::User(1));
    assert_eq!(drained[1].sender, Initiator::User(2));
}
