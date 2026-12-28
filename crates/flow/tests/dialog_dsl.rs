//! Tests for the ergonomic dialog API: typed `FlowStep` windows, built-in forge-proof
//! navigation buttons, `FormDialog`, `dialog!` macro, state-bound widgets, `DialogApp`,
//! and `RenderCtx` translation + validation banners.

#![cfg(feature = "dialog")]

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_core::bot::{Actor, Bot, Change, Outcome, Plugin, Program};
use relega_core::command::CommandArgsError;
use relega_core::format::StyledText;
use relega_core::router::{Router, bot_commands, bot_commands_for, command};
use relega_core::scope::TurnScope;
use relega_core::translate::Translator;
use relega_flow::dialog::render::format_callback_data;
use relega_flow::dialog::types::{DialogBuildError, DialogCtx, RenderedWindow};
use relega_flow::dialog::widget::SelectItem;
use relega_flow::dialog::{
    ConfirmOutcome, Dialog, DialogApp, DialogEnv, DialogHandle, DialogSpec, EmailInput, FormDialog,
    FormDialogOf, Nav, NonEmptyText, PhoneInput, Window,
};
use relega_flow::{
    BotCommands, CommandOutcome, DialogForm, FlowError, FlowStep, RadioChoice, WaitInput, dialog,
};
use relega_storage::{ManualClock, MemoryStore};
use relega_telegram_client::{Client, DynClient, Transport};
use relega_telegram_types::model::Update;
use relega_telegram_types::target::ChatTarget;
use relega_telegram_types::update_info::UpdateKind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct FakeApi {
    next_id: Arc<AtomicI64>,
    calls: Arc<Mutex<Vec<(&'static str, Value)>>>,
}

impl FakeApi {
    fn client(&self) -> Client<Self> {
        Client::new(self.clone())
    }

    fn calls(&self) -> Vec<(&'static str, Value)> {
        self.calls.lock().expect("calls").clone()
    }

    fn last_text(&self) -> Option<String> {
        self.calls()
            .into_iter()
            .rev()
            .find(|(m, _)| matches!(*m, "sendMessage" | "editMessageText"))
            .and_then(|(_, b)| b.get("text").and_then(Value::as_str).map(ToOwned::to_owned))
    }

    fn last_answer_text(&self) -> Option<String> {
        self.calls()
            .into_iter()
            .rev()
            .find(|(m, _)| *m == "answerCallbackQuery")
            .and_then(|(_, b)| b.get("text").and_then(Value::as_str).map(ToOwned::to_owned))
    }

    fn button_data_by_label(&self, label: &str) -> Option<String> {
        for (method, body) in self.calls().into_iter().rev() {
            if !matches!(method, "sendMessage" | "editMessageText") {
                continue;
            }
            let Some(rows) = body
                .get("reply_markup")
                .and_then(|rm| rm.get("inline_keyboard"))
                .and_then(Value::as_array)
            else {
                continue;
            };
            for row in rows {
                for btn in row.as_array().into_iter().flatten() {
                    if btn.get("text").and_then(Value::as_str) == Some(label) {
                        return btn
                            .get("callback_data")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                    }
                }
            }
            return None;
        }
        None
    }
}

impl Transport for FakeApi {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        self.calls
            .lock()
            .expect("calls")
            .push((method, parsed.clone()));
        let result = match method {
            "answerCallbackQuery" | "deleteMessage" => json!(true),
            _ => {
                let id = parsed
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
                json!({"message_id": id, "date": 1, "chat": {"id": 10, "type": "private"}})
            }
        };
        let bytes = json!({"ok": true, "result": result})
            .to_string()
            .into_bytes();
        async move { Ok(bytes) }
    }
}

#[derive(Clone, Default)]
struct MapTranslator(BTreeMap<(&'static str, &'static str), &'static str>);

impl Translator for MapTranslator {
    fn lookup(&self, locale: &str, key: &str) -> Option<&str> {
        self.0
            .get(&(locale, key))
            .or_else(|| self.0.get(&("en", key)))
            .copied()
    }

    fn translate(&self, locale: &str, key: &str, _args: &[(&str, &str)]) -> String {
        self.lookup(locale, key).unwrap_or(key).to_owned()
    }

    fn translate_count(
        &self,
        locale: &str,
        key: &str,
        count: i64,
        _args: &[(&str, &str)],
    ) -> String {
        format!("{}:{count}", self.translate(locale, key, &[]))
    }
}

fn make_ctx(
    api: &FakeApi,
    locale: &str,
    cb_id: Option<&str>,
    msg_id: Option<i64>,
) -> DialogCtx<Client<FakeApi>, ()> {
    DialogCtx {
        api: api.client(),
        deps: (),
        scope: TurnScope::new(),
        target: ChatTarget::new(10),
        user_id: Some(1),
        callback_query_id: cb_id.map(ToOwned::to_owned),
        pressed_message_id: msg_id,
        incoming_is_user_message: cb_id.is_none(),
        locale: locale.to_owned(),
        bot_key: String::from("bot"),
        session_key: String::from("cs:10:1"),
    }
}

#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TwoStep {
    #[step("first")]
    First,
    #[step("second")]
    Second,
}

#[test]
fn typed_dialog_rejects_missing_flow_step_window() {
    let err = Dialog::<u32, Client<FakeApi>, (), String>::typed("two", TwoStep::First, |_| 0)
        .window(Window::view(TwoStep::First, |_, _| {
            RenderedWindow::new(StyledText::plain("only first"), vec![])
        }))
        .build()
        .err()
        .expect("missing Second step must fail build");

    assert_eq!(
        err,
        DialogBuildError::MissingWindow {
            id: String::from("second")
        }
    );
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct WizardState {
    name: String,
    count: i64,
    tier: String,
    tags: Vec<String>,
}

#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WizardStep {
    #[step("name")]
    Name,
    #[step("options")]
    Options,
    #[step("confirm")]
    Confirm,
}

fn wizard_translator() -> MapTranslator {
    let mut dict = BTreeMap::new();
    dict.insert(("en", "ask_name"), "Enter name:");
    dict.insert(("en", "bad_name"), "Too short");
    dict.insert(("ru", "ask_name"), "Введите имя:");
    dict.insert(("ru", "bad_name"), "Слишком коротко");
    dict.insert(("en", "labels.stale"), "Stale!");
    dict.insert(("ru", "labels.stale"), "Устарело!");
    MapTranslator(dict)
}

dialog! {
    fn build_test_wizard(api: Client<FakeApi>, err: String) -> WizardState (
        id = "wiz",
        spec = TestWizard,
        mod_name = test_wiz,
        step = WizardStep,
        initial = Name,
        init = |_| WizardState {
            count: 2,
            tier: String::from("pro"),
            ..WizardState::default()
        },
        i18n = wizard_translator(),
    ) {
        prompt Name {
            ask: "ask_name",
            parse: |raw| {
                let s = raw.trim();
                (s.len() >= 2).then(|| s.to_owned())
            },
            err: "bad_name",
            bind: state.name,
            next: Options,
        }

        window Options {
            text_fn: |st, _| format!("Options for {} (count={})", st.name, st.count);
            back;
            widget counter("cnt", 1..=5, step = 1, bind = state.count);
            widget radio(
                "tier",
                items = |_| vec![SelectItem::new("basic", "Basic"), SelectItem::new("pro", "Pro")],
                bind = state.tier,
            );
            widget multiselect(
                "tags",
                0..=2,
                items = |_| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")],
                bind = state.tags,
                next = Confirm,
            );
        }

        window Confirm {
            text_fn: |st, _| format!(
                "Confirm: {} {} {} [{}]",
                st.name,
                st.count,
                st.tier,
                st.tags.join(",")
            );
            buttons: [
                done("Finish"),
                back,
            ];
        }
    }
}

type TestHandle = DialogHandle<Client<FakeApi>, (), String>;

async fn send_cb(app: &TestHandle, api: &FakeApi, locale: &str, id: &str, data: String) {
    let _ = app
        .registry()
        .dispatch_input(
            &make_ctx(api, locale, Some(id), Some(1)),
            "cs:10:1",
            format!("u-{id}"),
            WaitInput::Callback {
                id: id.to_owned(),
                data,
            },
        )
        .await
        .expect("dispatch callback");
}

async fn send_text(app: &TestHandle, api: &FakeApi, locale: &str, id: &str, text: &str) {
    let _ = app
        .registry()
        .dispatch_input(
            &make_ctx(api, locale, None, None),
            "cs:10:1",
            id,
            WaitInput::Text(text.to_owned()),
        )
        .await
        .expect("dispatch text");
}

#[tokio::test]
async fn dialog_macro_state_bound_widgets_and_forged_nav_rejection() {
    let dlg = build_test_wizard();
    let api = FakeApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let app = DialogApp::with_kv(store, clock, "bot")
        .on_command("wiz", &dlg)
        .expect("attach wiz")
        .cancel_command("cancel")
        .build();

    app.start(&make_ctx(&api, "en", None, None), "wiz")
        .await
        .expect("start");
    assert_eq!(api.last_text().as_deref(), Some("Enter name:"));

    // Forged `n:to:confirm` and `n:done` on `name` window MUST be rejected as stale!
    let forged_jump = format_callback_data("wiz", "name", 1, "n", Some("to:confirm"));
    send_cb(&app, &api, "en", "forge-1", forged_jump).await;
    assert_eq!(api.last_answer_text().as_deref(), Some("Stale!"));

    let forged_done = format_callback_data("wiz", "name", 1, "n", Some("done"));
    send_cb(&app, &api, "en", "forge-2", forged_done).await;
    assert_eq!(api.last_answer_text().as_deref(), Some("Stale!"));

    // Validation rejection + live language switch via `refresh_all` re-translates error banner.
    send_text(&app, &api, "en", "u-bad", "x").await;
    assert_eq!(api.last_text().as_deref(), Some("Enter name:\nToo short"));

    assert_eq!(
        app.refresh_all(&make_ctx(&api, "ru", None, None))
            .await
            .expect("refresh ru"),
        1
    );
    assert_eq!(
        api.last_text().as_deref(),
        Some("Введите имя:\nСлишком коротко")
    );

    // Valid name advances to `options`, state-bound widgets update `WizardState` directly.
    send_text(&app, &api, "en", "u-ok", "Ada").await;
    assert_eq!(
        api.last_text().as_deref(),
        Some("Options for Ada (count=2)")
    );

    for (idx, label) in ["+", "○ Basic", "☐ A", "✓"].into_iter().enumerate() {
        let data = api.button_data_by_label(label).expect("button exists");
        send_cb(&app, &api, "en", &format!("btn-{idx}"), data).await;
    }
    assert_eq!(api.last_text().as_deref(), Some("Confirm: Ada 3 basic [a]"));

    let finish = api.button_data_by_label("Finish").expect("finish btn");
    send_cb(&app, &api, "en", "done", finish).await;
}

#[tokio::test]
async fn form_dialog_chains_fields_and_back_navigation() {
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct Pair {
        a: String,
        b: String,
    }

    let form = FormDialog::<Pair, Client<FakeApi>, (), String>::new("pair", |_| Pair::default())
        .back_key("Back")
        .field(
            "a",
            "Enter A",
            |s| (!s.trim().is_empty()).then(|| s.trim().to_owned()),
            "A required",
            |st, v| st.a = v,
        )
        .field(
            "b",
            "Enter B",
            |s| (!s.trim().is_empty()).then(|| s.trim().to_owned()),
            "B required",
            |st, v| st.b = v,
        )
        .build()
        .expect("build form");

    let api = FakeApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let app = DialogApp::with_kv(store, clock, "bot")
        .callable(&form)
        .expect("attach")
        .build();

    app.start(&make_ctx(&api, "en", None, None), "pair")
        .await
        .expect("start");
    assert_eq!(api.last_text().as_deref(), Some("Enter A"));
    assert!(api.button_data_by_label("Back").is_none());

    let _ = app
        .registry()
        .dispatch_input(
            &make_ctx(&api, "en", None, None),
            "cs:10:1",
            "u-1",
            WaitInput::Text(String::from("hello")),
        )
        .await
        .expect("enter a");
    assert_eq!(api.last_text().as_deref(), Some("Enter B"));
    let back = api.button_data_by_label("Back").expect("back on step 2");
    let _ = app
        .registry()
        .dispatch_input(
            &make_ctx(&api, "en", Some("cb-back"), Some(1)),
            "cs:10:1",
            "u-2",
            WaitInput::Callback {
                id: String::from("cb-back"),
                data: back,
            },
        )
        .await
        .expect("back to a");
    assert_eq!(api.last_text().as_deref(), Some("Enter A"));
}

fn command_update(update_id: i64, text: &str) -> Update {
    let cmd_len = text.split_whitespace().next().map_or(0, |tok| {
        i64::try_from(tok.encode_utf16().count()).expect("len")
    });
    serde_json::from_value(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1,
            "chat": { "id": 10, "type": "private" },
            "from": { "id": 1, "is_bot": false, "first_name": "Ada" },
            "text": text,
            "entities": [{ "type": "bot_command", "offset": 0, "length": cmd_len }]
        }
    }))
    .expect("valid command update")
}

#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
enum DemoCmd {
    /// Start the wizard
    #[command(alias = "s")]
    Start,
    /// Open wizard directly
    Wiz,
    /// Set count with optional tag
    SetCount(u32, Option<String>),
    /// Echo the rest of the line
    #[command(rest)]
    Say(String),
    /// Internal debug command
    #[command(hide)]
    DebugDump,
}

#[test]
fn derive_bot_commands_parses_all_shapes_and_exports_descriptions() {
    assert_eq!(
        DemoCmd::DESCRIPTIONS,
        &[
            ("start", "Start the wizard"),
            ("wiz", "Open wizard directly"),
            ("set_count", "Set count with optional tag"),
            ("say", "Echo the rest of the line"),
        ]
    );
    assert_eq!(DemoCmd::Start.command_name(), "start");
    assert_eq!(DemoCmd::Start.command_names(), &["start", "s"]);
    assert_eq!(DemoCmd::Wiz.command_name(), "wiz");
    assert_eq!(DemoCmd::SetCount(1, None).command_name(), "set_count");
    assert_eq!(DemoCmd::DebugDump.command_name(), "debug_dump");
    assert_eq!(
        DemoCmd::parse_command("START", ""),
        Some(Ok(DemoCmd::Start))
    );
    assert_eq!(
        DemoCmd::parse_command("/s", "ignored"),
        Some(Ok(DemoCmd::Start))
    );
    assert_eq!(
        DemoCmd::parse_command("set_count", "42"),
        Some(Ok(DemoCmd::SetCount(42, None)))
    );
    assert_eq!(
        DemoCmd::parse_command("set_count", "7 vip"),
        Some(Ok(DemoCmd::SetCount(7, Some(String::from("vip")))))
    );
    assert_eq!(
        DemoCmd::parse_command("set_count", ""),
        Some(Err(CommandArgsError::MissingArgument {
            command: String::from("set_count")
        }))
    );
    assert!(matches!(
        DemoCmd::parse_command("set_count", "nope"),
        Some(Err(CommandArgsError::InvalidArgument { command, raw, .. }))
            if command == "set_count" && raw == "nope"
    ));
    assert_eq!(
        DemoCmd::parse_command("set_count", "1 a extra"),
        Some(Err(CommandArgsError::UnexpectedExtraArgs {
            command: String::from("set_count"),
            extra: String::from("extra"),
        }))
    );
    assert_eq!(
        DemoCmd::parse_command("say", "hello   world"),
        Some(Ok(DemoCmd::Say(String::from("hello   world"))))
    );
    assert_eq!(
        DemoCmd::parse_command("debug_dump", ""),
        Some(Ok(DemoCmd::DebugDump))
    );
    assert_eq!(DemoCmd::parse_command("unknown", ""), None);
}

#[tokio::test]
async fn router_bot_commands_matcher_exports_metadata_and_handles_bot_targeting() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_ok = Arc::clone(&seen);
    let seen_err = Arc::clone(&seen);

    let router = Router::<(), (), (), ()>::new().on_result(
        bot_commands_for::<DemoCmd>("my_bot"),
        move |cmd: DemoCmd| {
            let seen_ok = Arc::clone(&seen_ok);
            async move {
                seen_ok.lock().expect("seen").push(format!("ok:{cmd:?}"));
                Ok(Change::Handled)
            }
        },
        move |err: CommandArgsError| {
            let seen_err = Arc::clone(&seen_err);
            async move {
                seen_err.lock().expect("seen").push(format!("err:{err}"));
                Ok(Change::Handled)
            }
        },
    );

    let meta = router.metadata();
    assert_eq!(
        meta.update_interest.narrowed(),
        Some(vec![UpdateKind::Message])
    );
    assert_eq!(meta.normalized_commands().len(), 4);

    let default_meta = Router::<(), (), (), ()>::new()
        .on(
            bot_commands::<DemoCmd>(),
            |_: Result<DemoCmd, CommandArgsError>| async { Ok(Change::Handled) },
        )
        .metadata();
    assert_eq!(default_meta.normalized_commands().len(), 4);

    let program = Bot::new(()).plugin(router);
    let mut actor = Actor::new(());
    assert_eq!(
        actor
            .receive(&program, &command_update(1, "/start@other_bot"))
            .await
            .expect("other bot"),
        Outcome::Unmatched
    );
    assert_eq!(
        actor
            .receive(&program, &command_update(2, "/start@my_bot"))
            .await
            .expect("my bot"),
        Outcome::Handled
    );
    assert_eq!(
        actor
            .receive(&program, &command_update(3, "/set_count nope"))
            .await
            .expect("invalid"),
        Outcome::Handled
    );
    assert_eq!(
        actor
            .receive(&program, &command_update(4, "/say hi there"))
            .await
            .expect("say"),
        Outcome::Handled
    );

    let log = seen.lock().expect("seen").clone();
    assert_eq!(log.len(), 3);
    assert_eq!(log[0], "ok:Start");
    assert!(log[1].starts_with("err:invalid argument `nope` for `/set_count`"));
    assert_eq!(log[2], "ok:Say(\"hi there\")");
}

#[tokio::test]
async fn dialog_plugin_on_commands_builds_ctx_once_and_falls_through_on_pass() {
    let dlg = build_test_wizard();
    let api = FakeApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let dialogs = DialogApp::with_kv(store, clock, "bot")
        .on_command("wiz", &dlg)
        .expect("attach wiz")
        .build();

    let ctx_builds = Arc::new(AtomicUsize::new(0));
    let ctx_builds_plugin = Arc::clone(&ctx_builds);
    let plugin = dialogs
        .plugin(move |api: FakeApi, update, scope, bot_key, _sk| {
            let ctx_builds = Arc::clone(&ctx_builds_plugin);
            async move {
                ctx_builds.fetch_add(1, Ordering::Relaxed);
                DialogCtx::from_update(api.client(), (), &update, scope, "en", bot_key)
            }
        })
        .on_commands_with_error(
            |cmd: DemoCmd, ctx, dialogs: TestHandle| async move {
                match cmd {
                    DemoCmd::Start => {
                        dialogs.start(&ctx, "wiz").await?;
                        Ok(CommandOutcome::Handled)
                    }
                    DemoCmd::Say(msg) => {
                        let _ = ctx
                            .send_text(format!("echo:{msg}"))
                            .await
                            .map_err(|e| FlowError::Step(e.to_string()))?;
                        Ok(CommandOutcome::Handled)
                    }
                    DemoCmd::Wiz | DemoCmd::SetCount(_, _) | DemoCmd::DebugDump => {
                        Ok(CommandOutcome::Pass)
                    }
                }
            },
            |err: CommandArgsError, ctx, _dialogs: TestHandle| async move {
                let _ = ctx
                    .send_text(format!("bad:{err}"))
                    .await
                    .map_err(|e| FlowError::Step(e.to_string()))?;
                Ok(CommandOutcome::Handled)
            },
        );

    let meta = plugin.metadata();
    assert_eq!(
        meta.update_interest.narrowed(),
        Some(vec![UpdateKind::Message, UpdateKind::CallbackQuery])
    );
    assert_eq!(meta.normalized_commands().len(), 4);

    let program = Bot::new(api.clone()).plugin(plugin);
    let mut actor = Actor::new(());

    // 1. `/say hello world` handled directly in `on_commands` (1 ctx build).
    assert_eq!(
        actor
            .receive(&program, &command_update(10, "/say hello world"))
            .await
            .expect("say"),
        Outcome::Handled
    );
    assert_eq!(api.last_text().as_deref(), Some("echo:hello world"));
    assert_eq!(ctx_builds.load(Ordering::Relaxed), 1);

    // 2. `/set_count bad` routed to `on_error` (1 ctx build).
    assert_eq!(
        actor
            .receive(&program, &command_update(11, "/set_count bad"))
            .await
            .expect("bad args"),
        Outcome::Handled
    );
    assert!(
        api.last_text()
            .as_deref()
            .is_some_and(|t| t.starts_with("bad:invalid argument `bad` for `/set_count`"))
    );
    assert_eq!(ctx_builds.load(Ordering::Relaxed), 2);

    // 3. `/wiz` returns `CommandOutcome::Pass` and falls straight through to `DialogApp::on_command("wiz")`
    //    WITHOUT calling `make_ctx` a second time!
    assert_eq!(
        actor
            .receive(&program, &command_update(12, "/wiz"))
            .await
            .expect("wiz"),
        Outcome::Handled
    );
    assert_eq!(api.last_text().as_deref(), Some("Enter name:"));
    assert_eq!(ctx_builds.load(Ordering::Relaxed), 3);
}

#[derive(BotCommands, Clone, Copy, Debug, PartialEq, Eq)]
#[command(crate = relega_core)]
enum AppCmd {
    /// Open wizard
    #[command(alias = "w")]
    Wiz,
    /// Cancel active dialog
    #[command(alias = "stop")]
    Cancel,
}

#[tokio::test]
async fn dialog_app_accepts_typed_bot_commands_aliases_and_matchers() {
    let dlg = build_test_wizard();
    let api = FakeApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let dialogs = DialogApp::with_kv(store, clock, "bot")
        .on_command(AppCmd::Wiz, &dlg)
        .expect("attach typed cmd")
        .cancel_command(AppCmd::Cancel)
        .build();

    let plugin = dialogs.plugin(|api: FakeApi, update, scope, bot_key, _sk| async move {
        DialogCtx::from_update(api.client(), (), &update, scope, "en", bot_key)
    });
    let program = Bot::new(api.clone()).plugin(plugin);
    let mut actor = Actor::new(());

    // Alias `/w` starts `wiz` dialog; alias `/stop` cancels it cleanly.
    assert_eq!(
        actor
            .receive(&program, &command_update(1, "/w"))
            .await
            .expect("alias start"),
        Outcome::Handled
    );
    assert_eq!(api.last_text().as_deref(), Some("Enter name:"));
    assert_eq!(
        actor
            .receive(&program, &command_update(2, "/stop"))
            .await
            .expect("alias cancel"),
        Outcome::Handled
    );

    // `CommandMatcher` (`command("wiz")`) also works directly in `DialogApp::on_command`.
    let clock_m = ManualClock::new(1_000);
    let store_m = MemoryStore::new(clock_m.clone());
    let dialogs_m = DialogApp::with_kv(store_m, clock_m, "bot")
        .on_command(command("wiz"), &dlg)
        .expect("attach matcher")
        .build();
    let plugin_m = dialogs_m.plugin(|api: FakeApi, update, scope, bot_key, _sk| async move {
        DialogCtx::from_update(api.client(), (), &update, scope, "en", bot_key)
    });
    let program_m = Bot::new(api.clone()).plugin(plugin_m);
    let mut actor_m = Actor::new(());
    assert_eq!(
        actor_m
            .receive(&program_m, &command_update(3, "/wiz"))
            .await
            .expect("matcher start"),
        Outcome::Handled
    );
}

dialog! {
    fn dyn_wizard_dialog(api: DynClient, err: String) -> WizardState (
        id = "wiz",
        spec = DynWizard,
        mod_name = dyn_wiz,
        step = WizardStep,
        initial = Name,
        i18n = MapTranslator(BTreeMap::from([
            (("en", "ask_name"), "Enter name:"),
            (("en", "bad_name"), "Too short"),
        ])),
    ) {
        prompt Name {
            ask: "ask_name",
            parse: |raw| (raw.trim().len() >= 2).then(|| raw.trim().to_owned()),
            err: "bad_name",
            bind: state.name,
            next: Options,
        }
        window Options {
            text: "opts";
        }
        window Confirm {
            text: "ok";
        }
    }
}

#[tokio::test]
async fn dialog_app_unified_bot_commands_with_dyn_client_and_cancel_all() {
    let dyn_dlg = dyn_wizard_dialog();

    let clock = ManualClock::new(1_000);
    let store = relega_storage::DynKeyValueStore::new(MemoryStore::new(clock.clone()));
    let dialogs: DialogHandle<DynClient, (), String> = DialogApp::with_kv(store, clock, "bot")
        .dialog(&dyn_dlg)
        .expect("register dialog")
        .build();
    let plugin = dialogs
        .plugin(|api: FakeApi, update, scope, bot_key, _sk| async move {
            DialogCtx::from_update(api.client().into_dyn(), (), &update, scope, "en", bot_key)
        })
        .on_commands(
            |cmd: AppCmd, ctx, dialogs: DialogHandle<DynClient, (), String>| async move {
                match cmd {
                    AppCmd::Wiz => dialogs.start_spec::<DynWizard>(&ctx).await?,
                    AppCmd::Cancel => {
                        let _ = dialogs.cancel_all(&ctx).await?;
                    }
                }
                Ok(CommandOutcome::Handled)
            },
        );
    let api = FakeApi::default();
    let program = Bot::new(api.clone()).plugin(plugin);
    let mut actor = Actor::new(());
    assert_eq!(
        actor
            .receive(&program, &command_update(10, "/w"))
            .await
            .expect("unified start"),
        Outcome::Handled
    );
    assert_eq!(api.last_text().as_deref(), Some("Enter name:"));
    assert_eq!(
        actor
            .receive(&program, &command_update(11, "/stop"))
            .await
            .expect("unified cancel"),
        Outcome::Handled
    );
    let plain_update: Update = serde_json::from_value(json!({
        "update_id": 12,
        "message": {
            "message_id": 12,
            "date": 1,
            "chat": { "id": 10, "type": "private" },
            "from": { "id": 1, "is_bot": false, "first_name": "Ada" },
            "text": "Ada"
        }
    }))
    .expect("plain update");
    assert_eq!(
        actor
            .receive(&program, &plain_update)
            .await
            .expect("after cancel"),
        Outcome::Unmatched
    );
}

// ---------------------------------------------------------------------------
// `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`, `DialogEnv`, typed `dialog!`
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct DemoEnv {
    i18n: MapTranslator,
    reject_once: Arc<AtomicUsize>,
    committed: Arc<Mutex<Vec<ContactForm>>>,
    notified: Arc<Mutex<Vec<String>>>,
}

impl DialogEnv for DemoEnv {
    type Translator = MapTranslator;

    const BACK_KEY: &'static str = "back";

    fn translator(&self) -> &MapTranslator {
        &self.i18n
    }
}

#[derive(DialogForm, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[form(
    id = "contact",
    env = DemoEnv,
    confirm(step = "confirm", btn = "confirm_btn")
)]
struct ContactForm {
    #[form(init = |ctx| format!("{}:{}", ctx.bot_key, ctx.session_key))]
    op_id: String,
    #[step("name", ask = "ask_name", err = "bad_name")]
    name: NonEmptyText,
    #[step("phone", ask = "ask_phone", args(name), err = "bad_phone")]
    phone: PhoneInput,
    #[step("email", ask = "ask_email", err = "bad_email")]
    email: EmailInput,
}

fn contact_dialog() -> FormDialogOf<ContactForm, Client<FakeApi>, DemoEnv, String> {
    ContactForm::dialog()
        .summary(|c, _| format!("Check: {} | {} | {}", c.name, c.phone, c.email))
        .on_confirm(|c, ctx| async move {
            if ctx.deps.reject_once.fetch_add(1, Ordering::Relaxed) == 0 {
                return Ok(ConfirmOutcome::Reject(String::from("retry_confirm")));
            }
            ctx.deps.committed.lock().expect("committed").push(c);
            Ok(ConfirmOutcome::Done)
        })
        .on_done(|c, ctx| async move {
            ctx.deps
                .notified
                .lock()
                .expect("notified")
                .push(format!("{}@{}", c.name, c.op_id));
            Ok(())
        })
        .finish()
}

fn demo_env() -> DemoEnv {
    DemoEnv {
        i18n: MapTranslator(BTreeMap::from([
            (("en", "ask_name"), "Name?"),
            (("en", "bad_name"), "Empty name"),
            (("en", "ask_phone"), "Phone?"),
            (("en", "bad_phone"), "Bad phone"),
            (("en", "ask_email"), "Email?"),
            (("en", "bad_email"), "Bad email"),
            (("en", "confirm_btn"), "Confirm!"),
            (("en", "retry_confirm"), "Try confirming once more"),
            (("en", "back"), "Back"),
        ])),
        reject_once: Arc::new(AtomicUsize::new(0)),
        committed: Arc::new(Mutex::new(Vec::new())),
        notified: Arc::new(Mutex::new(Vec::new())),
    }
}

fn demo_ctx(
    api: &FakeApi,
    env: &DemoEnv,
    cb_id: Option<&str>,
    msg_id: Option<i64>,
) -> DialogCtx<Client<FakeApi>, DemoEnv> {
    DialogCtx {
        api: api.client(),
        deps: env.clone(),
        scope: TurnScope::new(),
        target: ChatTarget::new(10),
        user_id: Some(1),
        callback_query_id: cb_id.map(ToOwned::to_owned),
        pressed_message_id: msg_id,
        incoming_is_user_message: cb_id.is_none(),
        locale: String::from("en"),
        bot_key: String::from("bot"),
        session_key: String::from("cs:10:1"),
    }
}

#[tokio::test]
async fn derive_dialog_form_validates_inputs_soft_rejects_and_delivers_complete_struct() {
    let env = demo_env();
    let dlg = contact_dialog();
    assert_eq!(ContactForm::ID, "contact");

    let api = FakeApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let app = DialogApp::with_kv(store, clock, "bot")
        .dialog(&dlg)
        .expect("attach contact")
        .build();

    app.start_spec::<ContactForm>(&demo_ctx(&api, &env, None, None))
        .await
        .expect("start contact");
    assert_eq!(api.last_text().as_deref(), Some("Name?"));

    // Invalid empty name -> rejected
    let _ = app
        .registry()
        .dispatch_input(
            &demo_ctx(&api, &env, None, None),
            "cs:10:1",
            "u1",
            WaitInput::Text(String::from("   ")),
        )
        .await
        .expect("blank name");
    assert_eq!(api.last_text().as_deref(), Some("Name?\nEmpty name"));

    // Valid name -> phone -> invalid phone -> valid phone -> email -> confirm
    for (uid, txt) in [
        ("u2", "Ada"),
        ("u3", "not-a-phone"),
        ("u4", "+15551234567"),
        ("u5", "ada@example.com"),
    ] {
        let _ = app
            .registry()
            .dispatch_input(
                &demo_ctx(&api, &env, None, None),
                "cs:10:1",
                uid,
                WaitInput::Text(txt.to_owned()),
            )
            .await
            .expect(uid);
    }
    assert_eq!(
        api.last_text().as_deref(),
        Some("Check: Ada | +15551234567 | ada@example.com")
    );

    // First confirm soft-rejects with localized banner
    let confirm_btn = api.button_data_by_label("Confirm!").expect("confirm btn");
    let _ = app
        .registry()
        .dispatch_input(
            &demo_ctx(&api, &env, Some("cb1"), Some(1)),
            "cs:10:1",
            "u6",
            WaitInput::Callback {
                id: String::from("cb1"),
                data: confirm_btn,
            },
        )
        .await
        .expect("soft reject");
    assert_eq!(
        api.last_text().as_deref(),
        Some("Check: Ada | +15551234567 | ada@example.com\nTry confirming once more")
    );
    assert!(env.committed.lock().expect("committed").is_empty());

    // Second confirm commits complete `ContactForm` and fires `on_done`
    let confirm_btn2 = api.button_data_by_label("Confirm!").expect("confirm btn 2");
    let _ = app
        .registry()
        .dispatch_input(
            &demo_ctx(&api, &env, Some("cb2"), Some(1)),
            "cs:10:1",
            "u7",
            WaitInput::Callback {
                id: String::from("cb2"),
                data: confirm_btn2,
            },
        )
        .await
        .expect("commit");

    let committed = env.committed.lock().expect("committed").clone();
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].name.as_str(), "Ada");
    assert_eq!(committed[0].phone.as_str(), "+15551234567");
    assert_eq!(committed[0].email.as_str(), "ada@example.com");
    assert_eq!(committed[0].op_id, "bot:cs:10:1");
    assert_eq!(
        env.notified.lock().expect("notified").as_slice(),
        &[String::from("Ada@bot:cs:10:1")]
    );
}

#[derive(RadioChoice, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum PlanTier {
    #[default]
    #[choice("free", label = "Free")]
    Free,
    #[choice("pro", label = "Pro")]
    Pro,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PlanState {
    tier: PlanTier,
    picked_code: Option<u32>,
}

dialog! {
    fn plan_dialog(api: Client<FakeApi>, err: String) -> PlanState (
        id = "plan",
        spec = PlanDialogSpec,
        mod_name = plan_ui,
        step = enum PlanStep,
        initial = Choose,
    ) {
        window Choose("choose") {
            view: |st, ui| {
                ui.text(format!("Plan: {:?} ({:?})", st.tier, st.picked_code));
                ui.btn_action("Pick 42", plan_ui::ChooseAct::Pick(42));
            };
            widget radio("tier", bind = state.tier);
            on sync pick(code: u32) => |st, code| {
                st.picked_code = Some(code);
                Nav::goto(PlanStep::Done)
            };
        }

        window Done("done") {
            text_fn: |st, _| format!("Final: {:?} #{}", st.tier, st.picked_code.unwrap_or(0));
            back;
        }
    }
}

#[tokio::test]
async fn radio_choice_derive_and_typed_action_arg_work_end_to_end() {
    let dlg = plan_dialog();
    let api = FakeApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let app = DialogApp::with_kv(store, clock, "bot")
        .dialog(&dlg)
        .expect("attach plan")
        .build();

    app.start_spec::<PlanDialogSpec>(&make_ctx(&api, "en", None, None))
        .await
        .expect("start plan");

    let pro_btn = api.button_data_by_label("○ Pro").expect("pro radio");
    send_cb(&app, &api, "en", "cb-pro", pro_btn).await;
    assert_eq!(api.last_text().as_deref(), Some("Plan: Pro (None)"));

    let pick_btn = api.button_data_by_label("Pick 42").expect("pick 42");
    send_cb(&app, &api, "en", "cb-pick", pick_btn).await;
    assert_eq!(api.last_text().as_deref(), Some("Final: Pro #42"));
}
