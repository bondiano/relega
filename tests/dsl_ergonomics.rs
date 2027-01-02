//! End-to-end integration tests for Relega's ergonomic everyday DSL:
//! - Default `::relega` / `::relega::telegram` macro paths on `#[derive(BotCommands)]` and `#[derive(CallbackData)]`
//! - Blanket `Provides<T> for T`, unified `Ctx`, lazy `IntoFuture` builders, `OutgoingText`, `BotError`/`BotResult`
//! - Bitwise `&`, `|`, `!` combinators on matchers and predicates + `text` alongside `text![]` in `prelude`
//! - Single-callback `.on(bot_commands::<Cmd>(), handler)` + `CommandUsageLayer`
//! - Deferred-validation `InlineKeyboard::builder()` with `.adjust([...])` and `.pagination(...)`
//! - Zero-wiring `auto_callback_answer` / `callback_answer_layer` hybrid tracking
//! - Per-route `with_typing_on` / `with_chat_action_on`
//! - High-level `PollingApp` builder with `.defaults(...)`, `.sync_commands()`, `.auto_answer_callbacks()`, and `.run_until(...)`

#![cfg(feature = "std")]

#[cfg(feature = "tokio")]
use std::sync::Arc;
#[cfg(feature = "tokio")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "tokio")]
use std::time::Duration;

use relega::telegram::prelude::*;
use relega::telegram::router::{is_reply, not};
use relega_testing::mock::{self, MockClient};
#[cfg(feature = "tokio")]
use relega_testing::mock::{Call, Calls, interactive_response, stateful_client};
use relega_testing::{complete, conversation};
#[cfg(feature = "tokio")]
use serde_json::{Value, json};
#[cfg(feature = "tokio")]
use tokio::sync::Notify;
#[cfg(feature = "tokio")]
use tokio::time::timeout;

#[derive(BotCommands, Debug, Clone, PartialEq, Eq)]
enum ErgonomicCmd {
    /// Start the bot
    Start,
    /// Set a numeric limit
    Limit(u32),
    /// Trigger an unrelated failure
    Boom,
}

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "nav")]
enum NavCb {
    Page(usize),
    Select(u64),
    Direct,
    Toast,
    Pass,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct UserState {
    limit: u32,
    selected: Option<u64>,
}

#[test]
fn ctx_answer_reply_edit_text_and_outgoing_text_respect_defaults() {
    let (client, calls) = mock::interactive_client();
    let client = client.with_defaults(ClientDefaults::new().parse_mode(ParseMode::Html));

    let router = Router::<UserState, BotError, MockClient>::new()
        .on(
            command("styled"),
            |cmd: Command, ctx: Ctx<MockClient>| async move {
                // StyledText sends escape-free UTF-16 entities (never corrupted by default HTML parse_mode).
                ctx.answer(text!["Hi, ", bold(cmd.args), "!"]).await?;
                Ok(Change::Handled)
            },
        )
        .on(
            command("plain"),
            |_cmd: Command, ctx: Ctx<MockClient>| async move {
                // Plain strings inherit ClientDefaults::parse_mode(ParseMode::Html).
                ctx.reply("<b>Bold via default</b>").await?;
                Ok(Change::Handled)
            },
        )
        .on(
            command("copy"),
            |_cmd: Command, ctx: Ctx<MockClient>| async move {
                ctx.copy_here().await?;
                ctx.delete().await?;
                Ok(Change::Handled)
            },
        )
        .on(
            callback_data::<NavCb>(),
            |cb: Callback<NavCb>, ctx: Ctx<MockClient>, State(mut st): State<UserState>| async move {
                if let NavCb::Select(id) = cb.data {
                    st.selected = Some(id);
                    let kb = InlineKeyboard::builder()
                        .callback_data("Next", &NavCb::Page(2))
                        .build()?;
                    ctx.edit_text(text!["Picked ", bold(format!("#{id}"))])
                        .keyboard(kb)
                        .await?;
                    return Ok(Change::Set(st));
                }
                Ok(Change::Handled)
            },
        )
        .layer(auto_callback_answer_on::<MockClient>());

    let bot = Bot::new(client).plugin(router);

    let _ = conversation::<UserState>()
        .send("/styled <Alice & Bob>")
        .expect_call::<SendMessage>(|req| {
            assert_eq!(req.text, "Hi, <Alice & Bob>!");
            assert_eq!(req.parse_mode, None);
            let entities = req.entities.as_ref().expect("entities must be present");
            assert_eq!(entities.len(), 1);
            assert_eq!(entities[0].kind, "bold");
        })
        .send("/plain")
        .expect_call::<SendMessage>(|req| {
            assert_eq!(req.text, "<b>Bold via default</b>");
            assert_eq!(req.parse_mode.as_deref(), Some("HTML"));
            assert!(req.reply_parameters.is_some());
        })
        .send("/copy")
        .expect_call::<CopyMessage>(|req| {
            assert_eq!(req.chat_id, req.from_chat_id);
        })
        .expect_call::<DeleteMessage>(|req| {
            assert_eq!(req.message_id, 3);
        })
        .send_callback("nav:select:42")
        .expect_call::<EditMessageText>(|req| {
            assert_eq!(req.text.as_deref(), Some("Picked #42"));
            assert_eq!(req.parse_mode, None);
            assert!(req.entities.is_some());
            assert!(req.reply_markup.is_some());
        })
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.text, None);
        })
        .expect_state(|st| st.selected == Some(42))
        .run_with(&bot, UserState::default, &calls);
}

#[test]
fn bitwise_operators_and_text_matcher_alongside_text_macro_in_prelude() {
    let (client, calls) = mock::interactive_client();
    let router = Router::<(), BotError, MockClient>::new()
        .on(
            (command("hi") | command("hello")) & private(),
            |_cmd: Command, ctx: Ctx<MockClient>| async move {
                ctx.answer(text!["Private ", bold("greeting")]).await?;
                Ok(Change::Handled)
            },
        )
        .on(
            text() & !is_reply() & (group() | supergroup()),
            |Text(body): Text, ctx: Ctx<MockClient>| async move {
                ctx.answer(format!("group:{body}")).await?;
                Ok(Change::Handled)
            },
        )
        .on(
            text() & private(),
            |Text(body): Text, ctx: Ctx<MockClient>| async move {
                ctx.answer(format!("dm:{body}")).await?;
                Ok(Change::Handled)
            },
        );

    let bot = Bot::new(client).plugin(router);

    let _ = conversation::<()>()
        .in_chat(10, "private")
        .send("/hello")
        .expect_reply("Private greeting")
        .send("ping")
        .expect_reply("dm:ping")
        .in_chat(-200, "supergroup")
        .send("/hello")
        .expect_no_calls()
        .send("crowd")
        .expect_reply("group:crowd")
        .run_with(&bot, || (), &calls);

    // Ensure `not` predicate helper composes with `&` and `|`.
    let _combined = not(private()) & (group() | supergroup());
}

#[test]
fn on_bot_commands_single_callback_and_command_usage_layer() {
    let (client, calls) = mock::interactive_client();
    let router = Router::<UserState, BotError, MockClient>::new()
        .on(
            bot_commands::<ErgonomicCmd>(),
            |cmd: ErgonomicCmd, ctx: Ctx<MockClient>, State(mut st): State<UserState>| async move {
                match cmd {
                    ErgonomicCmd::Start => {
                        ctx.answer("started").await?;
                        Ok(Change::Handled)
                    }
                    ErgonomicCmd::Limit(n) => {
                        st.limit = n;
                        ctx.answer(format!("limit={n}")).await?;
                        Ok(Change::Set(st))
                    }
                    ErgonomicCmd::Boom => Err(BotError::from("real handler error")),
                }
            },
        )
        .layer(default_command_usage_layer_on::<MockClient>());

    let bot = Bot::new(client).plugin(router);

    let _ = conversation::<UserState>()
        .send("/start")
        .expect_reply("started")
        .send("/limit 7")
        .expect_reply("limit=7")
        .expect_state(|st| st.limit == 7)
        // Invalid argument is caught by CommandUsageLayer and does not mutate state.
        .send("/limit oops")
        .expect_reply_containing("invalid argument")
        .expect_state(|st| st.limit == 7)
        .run_with(&bot, UserState::default, &calls);

    // Non-CommandArgsError errors are NOT swallowed by CommandUsageLayer.
    let err = complete(conversation::<UserState>().send("/boom").try_run_with(
        &bot,
        UserState::default,
        &calls,
    ))
    .expect_err("real handler error must propagate");
    assert!(err.to_string().contains("real handler error"));
}

#[test]
fn inline_keyboard_builder_adjust_pagination_and_deferred_errors() {
    let pag = Pagination::new(10, 4).page(2);
    assert_eq!(pag.pages(), 3);
    assert_eq!(pag.range(), 4..8);

    let kb = InlineKeyboard::builder()
        .callback_data("A", &NavCb::Select(1))
        .callback_data("B", &NavCb::Select(2))
        .callback_data("C", &NavCb::Select(3))
        .callback_data("D", &NavCb::Select(4))
        .adjust([2, 1])
        .pagination(pag, NavCb::Page)
        .build()
        .expect("valid keyboard");

    assert_eq!(kb.inline_keyboard.len(), 4);
    assert_eq!(kb.inline_keyboard[0].len(), 2);
    assert_eq!(kb.inline_keyboard[1].len(), 1);
    assert_eq!(kb.inline_keyboard[2].len(), 1);
    // Pagination row: ‹ 1 | 3 ›
    assert_eq!(kb.inline_keyboard[3].len(), 2);
    assert_eq!(kb.inline_keyboard[3][0].text, "‹ 1");
    assert_eq!(
        kb.inline_keyboard[3][0].callback_data.as_deref(),
        Some("nav:page:1")
    );
    assert_eq!(kb.inline_keyboard[3][1].text, "3 ›");
    assert_eq!(
        kb.inline_keyboard[3][1].callback_data.as_deref(),
        Some("nav:page:3")
    );

    // Deferred 64-byte budget error surfaces cleanly on `.build()`.
    let oversized = "x".repeat(65);
    let err = InlineKeyboard::builder()
        .raw_callback("Too big", oversized)
        .url("Still chained", "https://example.com")
        .adjust([1])
        .build()
        .expect_err("oversized payload must fail at build()");
    assert!(matches!(err, KeyboardError::CallbackDataTooLong { .. }));

    // Zero column width in `.adjust([0])` surfaces `ZeroColumns`.
    let zero_err = InlineKeyboard::builder()
        .url("A", "https://example.com")
        .adjust([0])
        .build()
        .expect_err("zero adjust width must fail");
    assert_eq!(zero_err, KeyboardError::ZeroColumns);
}

#[test]
fn auto_callback_answer_tracks_direct_and_ctx_answers_without_manual_tracker() {
    let (client, calls) = mock::interactive_client();

    let router = Router::<(), BotError, MockClient>::new()
        .on(
            callback_data::<NavCb>(),
            |cb: Callback<NavCb>, ctx: Ctx<MockClient>| async move {
                match cb.data {
                    NavCb::Page(_) | NavCb::Select(_) => Ok(Change::Handled),
                    NavCb::Direct => {
                        let _ = ctx
                            .api()
                            .execute(AnswerCallbackQuery::new(cb.query.id).text("Direct"))
                            .await?;
                        Ok(Change::Handled)
                    }
                    NavCb::Toast => {
                        ctx.answer_toast("Toasted").await?;
                        Ok(Change::Handled)
                    }
                    NavCb::Pass => Ok(Change::Pass),
                }
            },
        )
        .layer(auto_callback_answer_on::<MockClient>());

    let bot = Bot::new(client).plugin(router);

    // Unanswered -> auto-answered once.
    let _ = conversation::<()>()
        .send_callback("nav:page:1")
        .expect_call::<AnswerCallbackQuery>(|req| assert_eq!(req.text, None))
        .expect_call_count(1)
        // Direct client call -> tracked by Client's built-in tracker, NOT duplicated!
        .send_callback("nav:direct")
        .expect_call::<AnswerCallbackQuery>(|req| assert_eq!(req.text.as_deref(), Some("Direct")))
        .expect_call_count(1)
        // Ctx::answer_toast -> tracked via TurnScope, NOT duplicated!
        .send_callback("nav:toast")
        .expect_call::<AnswerCallbackQuery>(|req| assert_eq!(req.text.as_deref(), Some("Toasted")))
        .expect_call_count(1)
        // Change::Pass -> not auto-answered.
        .send_callback("nav:pass")
        .expect_no_calls()
        .run_with(&bot, || (), &calls);
}

#[cfg(feature = "tokio")]
#[tokio::test(flavor = "current_thread")]
async fn per_route_with_typing_sends_chat_action_only_for_wrapped_route() {
    let (client, calls) = mock::interactive_client();
    let router = Router::<(), BotError, MockClient>::new()
        .on(
            command("slow"),
            (|_cmd: Command, ctx: Ctx<MockClient>| async move {
                ctx.answer("done").await?;
                Ok(Change::Handled)
            })
            .with_typing_on::<MockClient>(),
        )
        .on(
            command("fast"),
            |_cmd: Command, ctx: Ctx<MockClient>| async move {
                ctx.answer("instant").await?;
                Ok(Change::Handled)
            },
        );

    let bot = Bot::new(client).plugin(router);
    let _ = conversation::<()>()
        .send("/slow")
        .expect_call::<SendChatAction>(|req| assert_eq!(req.action, "typing"))
        .expect_reply("done")
        .send("/fast")
        .expect_reply("instant")
        .expect_call_count(1)
        .try_run_with(&bot, || (), &calls)
        .await
        .expect("conversation passes");
}

#[cfg(feature = "tokio")]
fn polling_demo_response(
    call: &Call,
    index: usize,
    delivered: &AtomicBool,
    shutdown: &Notify,
) -> Value {
    match call.method {
        "getMe" => json!({
            "ok": true,
            "result": {
                "id": 99,
                "is_bot": true,
                "first_name": "DemoBot",
                "username": "demo_bot",
                "can_join_groups": true,
                "can_read_all_group_messages": false,
                "supports_guest_queries": false,
                "supports_inline_queries": false,
                "needs_inline_query_location": false,
                "can_connect_to_business": false,
                "has_main_web_app": false,
                "has_topics_enabled": false,
                "allows_users_to_create_topics": false,
                "has_topic_sidebar": false,
                "can_manage_bots": false,
                "supports_join_request_queries": false
            }
        }),
        "deleteWebhook" | "setMyCommands" | "answerCallbackQuery" => json!({
            "ok": true,
            "result": true
        }),
        "getUpdates" => {
            if delivered.swap(true, Ordering::SeqCst) {
                shutdown.notify_one();
                json!({ "ok": true, "result": [] })
            } else {
                json!({
                    "ok": true,
                    "result": [
                        {
                            "update_id": 1,
                            "message": {
                                "message_id": 10,
                                "date": 1_700_000_000,
                                "chat": { "id": 7, "type": "private" },
                                "from": { "id": 7, "is_bot": false, "first_name": "Ada" },
                                "text": "/start",
                                "entities": [{ "type": "bot_command", "offset": 0, "length": 6 }]
                            }
                        },
                        {
                            "update_id": 2,
                            "callback_query": {
                                "id": "cb-1",
                                "from": { "id": 7, "is_bot": false, "first_name": "Ada" },
                                "chat_instance": "inst",
                                "data": "nav:select:5",
                                "message": {
                                    "message_id": 11,
                                    "date": 1_700_000_001,
                                    "chat": { "id": 7, "type": "private" }
                                }
                            }
                        }
                    ]
                })
            }
        }
        _ => interactive_response(call, index),
    }
}

#[cfg(feature = "tokio")]
fn assert_polling_recorded_calls(calls: &Calls) {
    let recorded = calls.snapshot();
    assert!(recorded.iter().any(|c| c.method == "setMyCommands"));
    let send = recorded
        .iter()
        .find(|c| c.method == "sendMessage")
        .expect("sendMessage recorded");
    assert_eq!(send.body["text"], Value::from("<b>Welcome</b>"));
    assert_eq!(send.body["parse_mode"], Value::from("HTML"));
    assert!(recorded.iter().any(|c| c.method == "editMessageText"));
    let cb_answers: Vec<_> = recorded
        .iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .collect();
    assert_eq!(cb_answers.len(), 1);
    assert_eq!(cb_answers[0].body["callback_query_id"], Value::from("cb-1"));
}

#[cfg(feature = "tokio")]
#[tokio::test(flavor = "current_thread")]
async fn polling_app_runs_defaults_sync_commands_auto_callbacks_and_graceful_shutdown() {
    let shutdown = Arc::new(Notify::new());
    let shutdown_for_mock = Arc::clone(&shutdown);
    let delivered = Arc::new(AtomicBool::new(false));
    let delivered_for_mock = Arc::clone(&delivered);

    let (client, calls) = stateful_client(move |call, index| {
        polling_demo_response(call, index, &delivered_for_mock, &shutdown_for_mock)
    });

    let started = Arc::new(AtomicBool::new(false));
    let started_flag = Arc::clone(&started);

    let router = Router::<UserState, BotError, _>::new()
        .on(
            bot_commands::<ErgonomicCmd>(),
            |cmd: ErgonomicCmd, ctx: Ctx<Client<_>>| async move {
                if matches!(cmd, ErgonomicCmd::Start) {
                    ctx.answer("<b>Welcome</b>").await?;
                }
                Ok(Change::Handled)
            },
        )
        .on(
            callback_data::<NavCb>(),
            |cb: Callback<NavCb>, ctx: Ctx<Client<_>>, State(mut st): State<UserState>| async move {
                if let NavCb::Select(id) = cb.data {
                    st.selected = Some(id);
                    ctx.edit_text(format!("Selected {id}")).await?;
                    return Ok(Change::Set(st));
                }
                Ok(Change::Handled)
            },
        );

    let shutdown_wait = Arc::clone(&shutdown);
    timeout(
        Duration::from_secs(5),
        PollingApp::from_client(client, router, UserState::default)
            .defaults(ClientDefaults::new().parse_mode(ParseMode::Html))
            .sync_commands()
            .auto_answer_callbacks()
            .on_start(move |me| {
                assert_eq!(me.username.as_deref(), Some("demo_bot"));
                started_flag.store(true, Ordering::SeqCst);
            })
            .run_until(async move {
                shutdown_wait.notified().await;
            }),
    )
    .await
    .expect("polling app finishes cleanly")
    .expect("polling app succeeds");

    assert!(started.load(Ordering::SeqCst));
    assert_polling_recorded_calls(&calls);
}

#[cfg(all(feature = "tokio", feature = "reqwest"))]
#[test]
fn minimal_inline_echo_bot_infers_all_router_types_with_polling() {
    let router = Router::new()
        .on(text(), |Text(body): Text, ctx: Ctx| async move {
            ctx.answer(body).await?;
            Ok(Change::Handled)
        })
        .on(
            command("slow"),
            (|_cmd: Command, ctx: Ctx| async move {
                ctx.answer("done").await?;
                Ok(Change::Handled)
            })
            .with_typing(),
        );
    let _app = polling("123456:TEST_TOKEN", router).expect("valid token builds PollingApp");
}

#[derive(BotCommands, Debug, Clone, PartialEq, Eq)]
enum OrderCmd {
    /// Open an order confirmation card
    Order(u64),
}

#[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
#[callback(prefix = "ord")]
enum OrderAction {
    Confirm(u64, u32),
    Cancel(u64, u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OrderStatus {
    #[default]
    None,
    Pending,
    Confirmed,
    Cancelled,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct OrderWorkflowState {
    owner_id: i64,
    order_id: u64,
    version: u32,
    status: OrderStatus,
    mutations: usize,
}

impl OrderWorkflowState {
    fn render_card_text(&self) -> String {
        let label = match self.status {
            OrderStatus::None => "None",
            OrderStatus::Pending => "Pending",
            OrderStatus::Confirmed => "Confirmed",
            OrderStatus::Cancelled => "Cancelled",
        };
        format!("Order #{} (v{}): {label}", self.order_id, self.version)
    }

    fn build_keyboard(&self) -> Result<Option<InlineKeyboardMarkup>, BotError> {
        if self.status != OrderStatus::Pending {
            return Ok(None);
        }
        let kb = InlineKeyboard::builder()
            .callback_data(
                "Confirm",
                &OrderAction::Confirm(self.order_id, self.version),
            )
            .callback_data("Cancel", &OrderAction::Cancel(self.order_id, self.version))
            .build()?;
        Ok(Some(kb))
    }
}

/// Stage 2 T02: native Telegram order workflow combining `BotCommands`, `CallbackData`,
/// `InlineKeyboard`, and version/recipient checks guarding against double-clicks, foreign
/// users, and stale buttons (offering the up-to-date card on stale clicks).
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end T02 order workflow testing creation, foreign user refusal, confirmation, double-click, and stale button recovery"
)]
fn t02_native_order_workflow_guards_double_click_foreign_user_and_stale_card_version() {
    let (client, calls) = mock::interactive_client();

    let router = Router::<OrderWorkflowState, BotError, MockClient>::new()
        .on(
            bot_commands::<OrderCmd>(),
            |cmd: OrderCmd, ctx: Ctx<MockClient>, State(mut st): State<OrderWorkflowState>| async move {
                let OrderCmd::Order(order_id) = cmd;
                st.owner_id = ctx.sender_id().unwrap_or_default();
                st.order_id = order_id;
                st.version = st.version.saturating_add(1);
                st.status = OrderStatus::Pending;
                let mut send = ctx.answer(st.render_card_text());
                if let Some(kb) = st.build_keyboard()? {
                    send = send.keyboard(kb);
                }
                send.await?;
                Ok(Change::Set(st))
            },
        )
        .on(
            callback_data::<OrderAction>(),
            |cb: Callback<OrderAction>,
             ctx: Ctx<MockClient>,
             State(mut st): State<OrderWorkflowState>| async move {
                let (target_order, btn_version, next_status) = match cb.data {
                    OrderAction::Confirm(id, ver) => (id, ver, OrderStatus::Confirmed),
                    OrderAction::Cancel(id, ver) => (id, ver, OrderStatus::Cancelled),
                };

                // 1. Recipient guard: foreign users cannot mutate another user's order card.
                if ctx.sender_id() != Some(st.owner_id) {
                    ctx.answer_alert("Forbidden: only the order owner may update this order")
                        .await?;
                    return Ok(Change::Handled);
                }

                // 2. Version/status guard: stale button or double-click makes 0 changes and
                //    offers the up-to-date card.
                if target_order != st.order_id
                    || btn_version != st.version
                    || st.status != OrderStatus::Pending
                {
                    ctx.answer_alert("Outdated card; sending current order status")
                        .await?;
                    let mut send = ctx.answer(format!("Current card — {}", st.render_card_text()));
                    if let Some(kb) = st.build_keyboard()? {
                        send = send.keyboard(kb);
                    }
                    send.await?;
                    return Ok(Change::Handled);
                }

                // 3. Valid transition: advance card version so old buttons become stale.
                st.status = next_status;
                st.version = st.version.saturating_add(1);
                st.mutations = st.mutations.saturating_add(1);
                ctx.edit_text(st.render_card_text()).await?;
                ctx.answer_toast("Order updated").await?;
                Ok(Change::Set(st))
            },
        );

    let bot = Bot::new(client).plugin(router);

    let _ = conversation::<OrderWorkflowState>()
        .session_key(by_chat)
        .in_chat(500, "supergroup")
        // Owner (user 100) opens order #42 at v1.
        .as_user(100)
        .send("/order 42")
        .expect_call::<SendMessage>(|req| {
            assert_eq!(req.text, "Order #42 (v1): Pending");
            assert!(req.reply_markup.is_some());
        })
        // Foreign user (user 999) clicks Confirm(42, v1) -> denied, 0 mutations.
        .as_user(999)
        .send_callback("ord:confirm:42:1")
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.show_alert, Some(true));
            assert!(
                req.text
                    .as_deref()
                    .is_some_and(|t| t.contains("Forbidden"))
            );
        })
        .expect_state(|st| st.status == OrderStatus::Pending && st.mutations == 0 && st.version == 1)
        // Owner clicks Confirm(42, v1) -> single mutation to Confirmed (v2).
        .as_user(100)
        .send_callback("ord:confirm:42:1")
        .expect_call::<EditMessageText>(|req| {
            assert_eq!(req.text.as_deref(), Some("Order #42 (v2): Confirmed"));
        })
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.text.as_deref(), Some("Order updated"));
        })
        .expect_state(|st| {
            st.status == OrderStatus::Confirmed && st.mutations == 1 && st.version == 2
        })
        // Double-click Confirm(42, v1) -> rejected as stale, offers current card, still 1 mutation.
        .as_user(100)
        .send_callback("ord:confirm:42:1")
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.show_alert, Some(true));
        })
        .expect_call::<SendMessage>(|req| {
            assert_eq!(req.text, "Current card — Order #42 (v2): Confirmed");
        })
        .expect_state(|st| {
            st.status == OrderStatus::Confirmed && st.mutations == 1 && st.version == 2
        })
        // Stale Cancel(42, v1) -> rejected as stale, offers current card, order remains Confirmed.
        .as_user(100)
        .send_callback("ord:cancel:42:1")
        .expect_call::<AnswerCallbackQuery>(|req| {
            assert_eq!(req.show_alert, Some(true));
        })
        .expect_call::<SendMessage>(|req| {
            assert_eq!(req.text, "Current card — Order #42 (v2): Confirmed");
        })
        .expect_state(|st| {
            st.status == OrderStatus::Confirmed && st.mutations == 1 && st.version == 2
        })
        .run_with(&bot, OrderWorkflowState::default, &calls);
}
