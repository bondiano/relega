//! Comprehensive acceptance tests for `D4` live-message Dialogs (`AC-D4.1`–`AC-D4.5`).

#![cfg(feature = "dialog")]

use std::collections::VecDeque;
use std::future::{Future, ready};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_client::{Client, Transport};
use relega_core::bot::{Actor, Bot, Change, Context, Plugin, Program};
use relega_core::format::RichText;
use relega_core::scope::TurnScope;
use relega_flow::dialog::engine::{DialogInstanceData, MAX_RENDER_REVISION, dialog_flow_name};
use relega_flow::dialog::render::{
    RenderError, RenderOutcome, RenderStrategy, decode_base36, dialog_callback_prefix,
    encode_base36, format_callback_data, parse_callback_data, render_window,
};
use relega_flow::dialog::types::{
    ActionEvent, DialogAction, DialogButton, DialogCtx, DialogMedia, Labels, LiveMessage,
    MessageInput, RenderCtx, RenderedWindow, ShowMode,
};
use relega_flow::dialog::{
    Dialog, Window, alert, attach, attach_on_command, caller, refresh, restart, return_to_caller,
    start, toast,
};
use relega_flow::{
    DispatchOutcome, FlowEngine, FlowError, FlowRegistry, FlowRegistryPlugin, FlowStore,
    KvFlowStore, ReentryPolicy, WaitInput,
};
use relega_storage::{ManualClock, MemoryStore};
use relega_types::model::Update;
use relega_types::target::ChatTarget;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct ApiCall {
    method: &'static str,
    body: Value,
    webhook_bypassed: bool,
}

type CustomHandler =
    Box<dyn FnMut(&'static str, &Value) -> Option<Result<Vec<u8>, io::Error>> + Send>;

#[derive(Clone)]
struct MockBotApi {
    calls: Arc<Mutex<Vec<ApiCall>>>,
    next_msg_id: Arc<AtomicI64>,
    scripted: Arc<Mutex<VecDeque<CustomHandler>>>,
    observed_scope: Arc<Mutex<Option<TurnScope>>>,
}

impl MockBotApi {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            next_msg_id: Arc::new(AtomicI64::new(1)),
            scripted: Arc::new(Mutex::new(VecDeque::new())),
            observed_scope: Arc::new(Mutex::new(None)),
        }
    }

    fn client(&self) -> Client<Self> {
        Client::new(self.clone())
    }

    fn watch_scope(&self, scope: TurnScope) {
        *self.observed_scope.lock().expect("scope") = Some(scope);
    }

    fn push_rule<F>(&self, f: F)
    where
        F: FnMut(&'static str, &Value) -> Option<Result<Vec<u8>, io::Error>> + Send + 'static,
    {
        self.scripted
            .lock()
            .expect("scripted")
            .push_back(Box::new(f));
    }

    fn push_telegram_error(
        &self,
        target_method: &'static str,
        code: i64,
        description: &'static str,
    ) {
        self.push_rule(move |method, _| {
            if method == target_method {
                let bytes = json!({
                    "ok": false,
                    "error_code": code,
                    "description": description
                })
                .to_string()
                .into_bytes();
                Some(Ok(bytes))
            } else {
                None
            }
        });
    }

    fn calls(&self) -> Vec<ApiCall> {
        self.calls.lock().expect("calls").clone()
    }

    fn clear_calls(&self) {
        self.calls.lock().expect("calls").clear();
    }
}

impl Transport for MockBotApi {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> + Send {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let bypassed = self
            .observed_scope
            .lock()
            .expect("scope")
            .as_ref()
            .is_some_and(TurnScope::is_webhook_reply_bypassed);
        self.calls.lock().expect("calls").push(ApiCall {
            method,
            body: parsed.clone(),
            webhook_bypassed: bypassed,
        });

        let custom = {
            let mut q = self.scripted.lock().expect("scripted");
            if let Some(front) = q.front_mut() {
                if let Some(res) = (front)(method, &parsed) {
                    let _ = q.pop_front();
                    Some(res)
                } else {
                    None
                }
            } else {
                None
            }
        };

        let response = if let Some(res) = custom {
            res
        } else {
            let result = match method {
                "answerCallbackQuery" | "deleteMessage" => json!(true),
                "editMessageText" | "editMessageMedia" | "editMessageReplyMarkup" => {
                    let mid = parsed
                        .get("message_id")
                        .and_then(Value::as_i64)
                        .unwrap_or(1);
                    let chat_id = parsed.get("chat_id").and_then(Value::as_i64).unwrap_or(1);
                    json!({
                        "message_id": mid,
                        "date": 0,
                        "chat": {"id": chat_id, "type": "private"}
                    })
                }
                _ => {
                    let mid = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
                    let chat_id = parsed.get("chat_id").and_then(Value::as_i64).unwrap_or(1);
                    json!({
                        "message_id": mid,
                        "date": 0,
                        "chat": {"id": chat_id, "type": "private"}
                    })
                }
            };
            Ok(json!({"ok": true, "result": result})
                .to_string()
                .into_bytes())
        };

        async move { response }
    }
}

fn make_ctx<D>(
    api: &MockBotApi,
    deps: D,
    chat_id: i64,
    user_id: i64,
    cb_id: Option<&str>,
    pressed_msg_id: Option<i64>,
    incoming_is_user_message: bool,
) -> DialogCtx<Client<MockBotApi>, D> {
    let scope = TurnScope::new();
    api.watch_scope(scope.clone());
    DialogCtx {
        api: api.client(),
        deps,
        scope,
        target: ChatTarget::new(chat_id),
        user_id: Some(user_id),
        callback_query_id: cb_id.map(ToOwned::to_owned),
        pressed_message_id: pressed_msg_id,
        incoming_is_user_message,
        locale: String::from("en"),
        bot_key: String::from("bot1"),
        session_key: format!("cs:{chat_id}:{user_id}"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct FormState {
    name: String,
    tag: String,
    photo_id: Option<String>,
    location: Option<(i32, i32)>,
    validation_err: Option<String>,
}

#[derive(Clone, Default)]
struct DbDeps {
    banner: Arc<Mutex<String>>,
    fail_loader: Arc<AtomicBool>,
    done_count: Arc<AtomicUsize>,
    done_states: Arc<Mutex<Vec<FormState>>>,
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end acceptance test exercising full D4.1 dialog lifecycle in one sequence"
)]
async fn ac_d4_table_and_d4_1_lifecycle_inputs_buttons_db_reload_and_loader_failure() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let deps = DbDeps {
        banner: Arc::new(Mutex::new(String::from("v1-banner"))),
        fail_loader: Arc::new(AtomicBool::new(false)),
        done_count: Arc::new(AtomicUsize::new(0)),
        done_states: Arc::new(Mutex::new(Vec::new())),
    };

    let dialog = Dialog::<FormState, Client<MockBotApi>, DbDeps, String>::builder(
        "profile",
        |_| FormState::default(),
    )
    .window(
        Window::with_data(
            "menu",
            |_state: &FormState, ctx: &DialogCtx<Client<MockBotApi>, DbDeps>| {
                Box::pin(async move {
                    if ctx.deps.fail_loader.load(Ordering::SeqCst) {
                        return Err(String::from("db offline"));
                    }
                    Ok(ctx.deps.banner.lock().expect("banner").clone())
                })
            },
            |state: &FormState, banner: &String, _rctx: &RenderCtx<'_>| {
                let mut text = RichText::new()
                    .bold(format!("Profile [{banner}]"))
                    .text(format!("\nname={} tag={}", state.name, state.tag));
                if let Some(err) = &state.validation_err {
                    text = text.text(format!("\nERR: {err}"));
                }
                RenderedWindow::new(
                    text,
                    vec![
                        vec![
                            DialogButton::action_arg("Pick VIP", "tag", "vip:gold"),
                            DialogButton::action("Edit Name", "go_name"),
                        ],
                        vec![
                            DialogButton::url("Docs", "https://example.com"),
                            DialogButton::web_app("App", "https://app.example.com"),
                            DialogButton::noop("v1.0"),
                        ],
                        vec![
                            DialogButton::action("Back", "back"),
                            DialogButton::action("Done", "done"),
                        ],
                    ],
                )
            },
            |mut state: FormState, ev: ActionEvent, _ctx| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "tag" => {
                            state.tag = ev.arg.unwrap_or_default();
                            state.validation_err = Some("Tag updated".into());
                            Ok(DialogAction::stay(state))
                        }
                        "go_name" => Ok(DialogAction::goto("name", state)),
                        "back" => Ok(DialogAction::back(state)),
                        "done" => Ok(DialogAction::done(state)),
                        _ => Ok(DialogAction::stay(state)),
                    }
                })
            },
        )
        .on_message(|mut state: FormState, input: MessageInput, _ctx| {
            Box::pin(async move {
                if let MessageInput::Photo { file_id, .. } = input {
                    state.photo_id = Some(file_id);
                } else if let MessageInput::Location {
                    latitude,
                    longitude,
                } = input
                {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "test stores integer degree coordinates for exact equality checks"
                    )]
                    {
                        state.location = Some((latitude as i32, longitude as i32));
                    }
                }
                Ok(DialogAction::stay(state))
            })
        }),
    )
    .window(
        Window::new(
            "name",
            |state: &FormState, _rctx: &RenderCtx<'_>| {
                RenderedWindow::new(
                    RichText::plain(format!("Enter name (cur={}):", state.name)),
                    vec![vec![DialogButton::action("Back", "back")]],
                )
            },
            |state: FormState, ev: ActionEvent, _ctx| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(state))
                    } else {
                        Ok(DialogAction::stay(state))
                    }
                })
            },
        )
        .on_text(|mut state: FormState, txt: String, _ctx| {
            Box::pin(async move {
                if txt.len() < 2 {
                    state.validation_err = Some("too short".into());
                    Ok(DialogAction::stay(state))
                } else {
                    state.name = txt;
                    state.validation_err = None;
                    Ok(DialogAction::back(state))
                }
            })
        }),
    )
    .initial("menu")
    .on_done(
        |state: FormState, ctx: &DialogCtx<Client<MockBotApi>, DbDeps>| {
            Box::pin(async move {
                ctx.deps.done_count.fetch_add(1, Ordering::SeqCst);
                ctx.deps.done_states.lock().expect("done").push(state);
                Ok(())
            })
        },
    )
    .build()
    .expect("profile dialog");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "profile", &dialog).expect("attach");

    // 1. Start saves real message_id = 1 and bypasses webhook_reply (`AC-D4.3`).
    let ctx1 = make_ctx(&api, deps.clone(), 100, 10, None, None, true);
    let out = reg
        .dispatch_input(
            &ctx1,
            &ctx1.session_key,
            "u1",
            WaitInput::Command {
                name: "profile".into(),
                args: String::new(),
            },
        )
        .await
        .expect("start");
    assert!(matches!(out, DispatchOutcome::Consumed { .. }));
    let calls = api.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "sendMessage");
    assert!(
        calls[0].webhook_bypassed,
        "fresh send must bypass webhook reply"
    );
    assert_eq!(
        calls[0].body["text"],
        "<b>Profile [v1-banner]</b>\nname= tag="
    );
    // Check URL, WebApp, and Noop buttons rendered properly (`AC-D4.1`).
    let row1 = &calls[0].body["reply_markup"]["inline_keyboard"][1];
    assert_eq!(row1[0]["url"], "https://example.com");
    assert_eq!(row1[1]["web_app"]["url"], "https://app.example.com");
    assert_eq!(row1[2]["copy_text"]["text"], "v1.0");

    // 2. Click ActionArg button (`vip:gold` with colon in arg!) -> `Stay` updates in place, history stays empty!
    let ctx2 = make_ctx(&api, deps.clone(), 100, 10, Some("cb1"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx2,
            &ctx2.session_key,
            "u2",
            WaitInput::Callback {
                id: "cb1".into(),
                data: format_callback_data("profile", "menu", 1, "tag", Some("vip:gold")),
            },
        )
        .await
        .expect("stay");
    let raw = engine
        .store()
        .load_raw("bot1", "cs:100:10", &dialog_flow_name("profile"))
        .await
        .expect("load")
        .expect("active");
    let decoded: Value = serde_json::from_slice(&raw.bytes).expect("json");
    assert_eq!(decoded["history"], json!([]));
    assert_eq!(decoded["data"]["render_revision"], 2);
    assert_eq!(decoded["data"]["live_message"]["message_id"], 1);

    // 3. `Back` on first window does NOT corrupt state!
    let ctx3 = make_ctx(&api, deps.clone(), 100, 10, Some("cb2"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx3,
            &ctx3.session_key,
            "u3",
            WaitInput::Callback {
                id: "cb2".into(),
                data: format_callback_data("profile", "menu", 2, "back", None),
            },
        )
        .await
        .expect("back at root");

    // 4. `Goto("name")` -> enter text "Alice" -> `Back` returns to menu with both `tag` and `name` preserved!
    let ctx4 = make_ctx(&api, deps.clone(), 100, 10, Some("cb3"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx4,
            &ctx4.session_key,
            "u4",
            WaitInput::Callback {
                id: "cb3".into(),
                data: format_callback_data("profile", "menu", 3, "go_name", None),
            },
        )
        .await
        .expect("goto name");
    let ctx5 = make_ctx(&api, deps.clone(), 100, 10, None, None, true);
    let _ = reg
        .dispatch_input(
            &ctx5,
            &ctx5.session_key,
            "u5",
            WaitInput::Text("Alice".into()),
        )
        .await
        .expect("text alice");

    // 5. Photo and Location inputs work on window (`AC-D4.1`).
    let ctx6 = make_ctx(&api, deps.clone(), 100, 10, None, None, true);
    let _ = reg
        .dispatch_input(
            &ctx6,
            &ctx6.session_key,
            "u6",
            WaitInput::Photo {
                file_id: "ph42".into(),
                file_ids: vec!["ph42".into()],
            },
        )
        .await
        .expect("photo");
    let ctx7 = make_ctx(&api, deps.clone(), 100, 10, None, None, true);
    let _ = reg
        .dispatch_input(
            &ctx7,
            &ctx7.session_key,
            "u7",
            WaitInput::Location {
                latitude: 55.7,
                longitude: 37.6,
            },
        )
        .await
        .expect("location");

    // 6. DB change appears on `refresh` without resetting fields (`AC-D4.1`).
    *deps.banner.lock().expect("banner") = String::from("v2-live-db");
    let bg_ctx = DialogCtx::background(
        api.client(),
        deps.clone(),
        ChatTarget::new(100),
        "en",
        "bot1",
        "cs:100:10",
    );
    assert!(refresh(&reg, &bg_ctx, "profile").await.expect("refresh"));
    let last_edit = api
        .calls()
        .into_iter()
        .rev()
        .find(|c| c.method == "editMessageText")
        .expect("edit");
    assert!(
        last_edit.body["text"]
            .as_str()
            .expect("text")
            .contains("Profile [v2-live-db]")
    );
    assert!(
        last_edit.body["text"]
            .as_str()
            .expect("text")
            .contains("name=Alice tag=vip:gold")
    );

    // 7. Loader failure does NOT wipe entered fields (`AC-D4.1`).
    deps.fail_loader.store(true, Ordering::SeqCst);
    let _ = refresh(&reg, &bg_ctx, "profile")
        .await
        .expect("fail loader");
    deps.fail_loader.store(false, Ordering::SeqCst);
    assert!(refresh(&reg, &bg_ctx, "profile").await.expect("recover"));
    let recovered = engine
        .store()
        .load_raw("bot1", "cs:100:10", &dialog_flow_name("profile"))
        .await
        .expect("load")
        .expect("still active");
    let rec_json: Value = serde_json::from_slice(&recovered.bytes).expect("json");
    let cur_rev = rec_json["data"]["render_revision"].as_u64().expect("rev");
    let saved_form: FormState =
        serde_json::from_str(rec_json["data"]["state"].as_str().expect("state")).expect("form");
    assert_eq!(saved_form.name, "Alice");
    assert_eq!(saved_form.tag, "vip:gold");
    assert_eq!(saved_form.photo_id.as_deref(), Some("ph42"));
    assert_eq!(saved_form.location, Some((55, 37)));

    // 8. `Done` fires once, removes inline keyboard, and closes instance!
    api.clear_calls();
    let ctx_done = make_ctx(&api, deps.clone(), 100, 10, Some("cb_done"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_done,
            &ctx_done.session_key,
            "u_done",
            WaitInput::Callback {
                id: "cb_done".into(),
                data: format_callback_data("profile", "menu", cur_rev, "done", None),
            },
        )
        .await
        .expect("done");
    assert_eq!(deps.done_count.load(Ordering::SeqCst), 1);
    let done_calls = api.calls();
    assert!(
        done_calls
            .iter()
            .any(|c| c.method == "editMessageReplyMarkup")
    );
    assert!(
        engine
            .store()
            .load_raw("bot1", "cs:100:10", &dialog_flow_name("profile"))
            .await
            .expect("load")
            .is_none()
    );

    // 9. `restart` explicitly resets form back to empty defaults (`D4` table).
    let ctx_s = make_ctx(&api, deps.clone(), 100, 10, None, None, true);
    start(&reg, &ctx_s, "profile").await.expect("re-open");
    restart(&reg, &ctx_s, "profile").await.expect("restart");
    let restarted = engine
        .store()
        .load_raw("bot1", "cs:100:10", &dialog_flow_name("profile"))
        .await
        .expect("load")
        .expect("restarted");
    let rj: Value = serde_json::from_slice(&restarted.bytes).expect("json");
    let rform: FormState =
        serde_json::from_str(rj["data"]["state"].as_str().expect("state")).expect("form");
    assert_eq!(rform, FormState::default());
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end acceptance test covering show modes, media transitions, and error matrix"
)]
async fn ac_d4_2_and_d4_3_show_modes_media_transitions_and_telegram_error_matrix() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    // Dialog testing ShowMode precedence (`Shown` > window > dialog) and media transitions!
    let dlg = Dialog::<String, Client<MockBotApi>, (), String>::builder("media_dlg", |_| {
        String::from("text")
    })
    .show_mode(ShowMode::EditLive)
    .window(Window::new(
        "main",
        |state: &String, _rctx| {
            let media = match state.as_str() {
                "photo" => Some(DialogMedia::photo("photo_file_1")),
                "video" => Some(DialogMedia::video("https://example.com/v.mp4")),
                "anim" => Some(DialogMedia::animation("anim_id")),
                "doc" => Some(DialogMedia::document("doc_id")),
                _ => None,
            };
            let mut win = RenderedWindow::new(
                RichText::plain(format!("mode={state}")),
                vec![vec![
                    DialogButton::action("Photo", "to_photo"),
                    DialogButton::action("Video", "to_video"),
                    DialogButton::action("Text", "to_text"),
                    DialogButton::action("ForceResend", "force_resend"),
                ]],
            );
            if let Some(m) = media {
                win = win.with_media(m);
            }
            win
        },
        |_state, ev, _ctx| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "to_photo" => Ok(DialogAction::stay("photo".into())),
                    "to_video" => Ok(DialogAction::stay("video".into())),
                    "to_text" => Ok(DialogAction::stay("text".into())),
                    "force_resend" => Ok(DialogAction::shown(
                        ShowMode::AlwaysResend,
                        DialogAction::stay("text".into()),
                    )),
                    _ => Ok(DialogAction::goto("typed", "text".into())),
                }
            })
        },
    ))
    .window(
        Window::new(
            "typed",
            |s: &String, _rctx| RenderedWindow::new(RichText::plain(format!("typed={s}")), vec![]),
            |s, _, _| Box::pin(async move { Ok(DialogAction::stay(s)) }),
        )
        .on_text(|_, txt, _| Box::pin(async move { Ok(DialogAction::stay(txt)) }))
        .show_mode(ShowMode::ResendOnUserMessage),
    )
    .initial("main")
    .build()
    .expect("media_dlg");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");

    // Start (msg 1, text, rev 1).
    let ctx = make_ctx(&api, (), 200, 1, None, None, true);
    start(&reg, &ctx, "media_dlg").await.expect("start");

    // `text -> photo` with FAILED `deleteMessage`: still sends `sendPhoto` (msg 2),
    // and clicking old msg 1 MUST NOT mutate state (`AC-D4.2`)!
    api.clear_calls();
    api.push_telegram_error(
        "deleteMessage",
        400,
        "Bad Request: message can't be deleted",
    );
    let ctx_p = make_ctx(&api, (), 200, 1, Some("c1"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_p,
            &ctx_p.session_key,
            "m1",
            WaitInput::Callback {
                id: "c1".into(),
                data: format_callback_data("media_dlg", "main", 1, "to_photo", None),
            },
        )
        .await
        .expect("to_photo");
    let methods: Vec<&str> = api.calls().iter().map(|c| c.method).collect();
    assert_eq!(
        methods,
        vec!["deleteMessage", "sendPhoto", "answerCallbackQuery"]
    );

    // Attempt to click old message 1 with rev 2 -> rejected as stale, state stays "photo"!
    api.clear_calls();
    let ctx_old = make_ctx(&api, (), 200, 1, Some("c_old"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_old,
            &ctx_old.session_key,
            "m_old",
            WaitInput::Callback {
                id: "c_old".into(),
                data: format_callback_data("media_dlg", "main", 2, "to_text", None),
            },
        )
        .await
        .expect("old msg click");
    assert_eq!(api.calls().len(), 1);
    assert_eq!(api.calls()[0].method, "answerCallbackQuery");
    assert_eq!(api.calls()[0].body["text"], Labels::default_labels().stale);

    // `media -> media` (`photo -> video`) edits in place with `editMessageMedia`!
    api.clear_calls();
    let ctx_v = make_ctx(&api, (), 200, 1, Some("c2"), Some(2), false);
    let _ = reg
        .dispatch_input(
            &ctx_v,
            &ctx_v.session_key,
            "m2",
            WaitInput::Callback {
                id: "c2".into(),
                data: format_callback_data("media_dlg", "main", 2, "to_video", None),
            },
        )
        .await
        .expect("to_video");
    let methods_v: Vec<&str> = api.calls().iter().map(|c| c.method).collect();
    assert_eq!(methods_v, vec!["editMessageMedia", "answerCallbackQuery"]);

    // `media -> text` deletes best-effort + sends `sendMessage` (msg 3, rev 4).
    api.clear_calls();
    let ctx_t = make_ctx(&api, (), 200, 1, Some("c3"), Some(2), false);
    let _ = reg
        .dispatch_input(
            &ctx_t,
            &ctx_t.session_key,
            "m3",
            WaitInput::Callback {
                id: "c3".into(),
                data: format_callback_data("media_dlg", "main", 3, "to_text", None),
            },
        )
        .await
        .expect("to_text");
    let methods_t: Vec<&str> = api.calls().iter().map(|c| c.method).collect();
    assert_eq!(
        methods_t,
        vec!["deleteMessage", "sendMessage", "answerCallbackQuery"]
    );

    // `Shown(AlwaysResend)` beats dialog's `EditLive` (deletes msg 3, sends msg 4, rev 5).
    api.clear_calls();
    let ctx_r = make_ctx(&api, (), 200, 1, Some("c4"), Some(3), false);
    let _ = reg
        .dispatch_input(
            &ctx_r,
            &ctx_r.session_key,
            "m4",
            WaitInput::Callback {
                id: "c4".into(),
                data: format_callback_data("media_dlg", "main", 4, "force_resend", None),
            },
        )
        .await
        .expect("force_resend");
    let methods_r: Vec<&str> = api.calls().iter().map(|c| c.method).collect();
    assert_eq!(
        methods_r,
        vec!["deleteMessage", "sendMessage", "answerCallbackQuery"]
    );

    // `AC-D4.3` Telegram error matrix via direct `render_window`:
    // 1. `"message is not modified"` -> `Ok(RenderOutcome::NotModified)` (revision rolls back in engine!).
    api.clear_calls();
    api.push_telegram_error(
        "editMessageText",
        400,
        "Bad Request: message is not modified",
    );
    let win = RenderedWindow::new(RichText::plain("same"), vec![]);
    let live = LiveMessage::text(10);
    let res = render_window(
        &ctx,
        Some(live.clone()),
        "d",
        "w",
        2,
        &win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("not modified ok");
    assert_eq!(res, RenderOutcome::NotModified(live.clone()));

    // 2. `"message to edit not found"` -> ONE fallback `sendMessage`.
    api.clear_calls();
    api.push_telegram_error(
        "editMessageText",
        400,
        "Bad Request: message to edit not found",
    );
    let res2 = render_window(
        &ctx,
        Some(live.clone()),
        "d",
        "w",
        3,
        &win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("not found fallback");
    assert!(matches!(res2, RenderOutcome::Updated(_)));
    assert_eq!(
        api.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec!["editMessageText", "sendMessage"]
    );

    // 3. `"message can't be edited"` -> ONE fallback `sendMessage`.
    api.clear_calls();
    api.push_telegram_error(
        "editMessageText",
        400,
        "Bad Request: message can't be edited",
    );
    let _ = render_window(
        &ctx,
        Some(live.clone()),
        "d",
        "w",
        4,
        &win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("cant be edited fallback");
    assert_eq!(
        api.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec!["editMessageText", "sendMessage"]
    );

    // 4. Other 400 error -> Err without replacement loop, active_message preserved!
    api.clear_calls();
    api.push_telegram_error("editMessageText", 400, "Bad Request: can't parse entities");
    let err = render_window(
        &ctx,
        Some(live.clone()),
        "d",
        "w",
        5,
        &win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect_err("other 400");
    assert_eq!(
        api.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec!["editMessageText"]
    );
    assert!(matches!(
        err,
        RenderError::Api {
            active_message: Some(m),
            ..
        } if m == live
    ));

    // 5. Replacement failure records WHICH message remains active (`AC-D4.3`):
    //    - `deleteMessage` succeeds + `sendMessage` fails => `active_message: None`
    api.clear_calls();
    api.push_telegram_error("sendMessage", 500, "Internal Server Error");
    let err_del_ok = render_window(
        &ctx,
        Some(live.clone()),
        "d",
        "w",
        6,
        &win,
        RenderStrategy::ForceResend,
    )
    .await
    .expect_err("send failed after delete");
    assert!(matches!(
        err_del_ok,
        RenderError::Api {
            active_message: None,
            ..
        }
    ));

    //    - `deleteMessage` fails + `sendMessage` fails => `active_message: Some(live)`
    api.clear_calls();
    api.push_telegram_error(
        "deleteMessage",
        400,
        "Bad Request: message can't be deleted",
    );
    api.push_telegram_error("sendMessage", 500, "Internal Server Error");
    let err_del_fail = render_window(
        &ctx,
        Some(live.clone()),
        "d",
        "w",
        7,
        &win,
        RenderStrategy::ForceResend,
    )
    .await
    .expect_err("both failed");
    assert!(matches!(
        err_del_fail,
        RenderError::Api {
            active_message: Some(m),
            ..
        } if m == live
    ));
}

type TestDialogRegistry = FlowRegistry<
    KvFlowStore<MemoryStore<ManualClock>>,
    ManualClock,
    DialogCtx<Client<MockBotApi>, ()>,
    String,
>;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end acceptance test covering stale guards, toasts, and linked dialogs"
)]
async fn ac_d4_4_and_d4_5_stale_guards_toast_suppression_parallel_and_linked_dialogs() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    let reg_holder: Arc<Mutex<Option<Arc<TestDialogRegistry>>>> = Arc::new(Mutex::new(None));
    let reg_for_a = Arc::clone(&reg_holder);
    let reg_for_b = Arc::clone(&reg_holder);

    let dialog_a = Dialog::<u32, Client<MockBotApi>, (), String>::builder("alpha", |_| 0_u32)
        .labels(|_| Labels {
            stale: String::from("STALE_ALPHA"),
            ..Labels::default_labels()
        })
        .window(Window::new(
            "home",
            |n: &u32, _rctx| {
                RenderedWindow::new(
                    RichText::plain(format!("Alpha count={n}")),
                    vec![vec![
                        DialogButton::action("Inc+Toast", "inc"),
                        DialogButton::action("Open Beta", "open_beta"),
                        DialogButton::action("Next", "next"),
                    ]],
                )
            },
            move |n: u32, ev: ActionEvent, ctx| {
                let reg_for_a = Arc::clone(&reg_for_a);
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "inc" => {
                            let _ = toast(ctx, "Incremented!").await;
                            Ok(DialogAction::stay(n + 1))
                        }
                        "open_beta" => {
                            let reg = reg_for_a.lock().expect("reg").clone().expect("wired");
                            start(&reg, ctx, "beta").await.map_err(|e| e.to_string())?;
                            Ok(DialogAction::stay(n))
                        }
                        "next" => Ok(DialogAction::goto("step2", n)),
                        _ => Ok(DialogAction::done(n)),
                    }
                })
            },
        ))
        .window(Window::new(
            "step2",
            |n: &u32, _rctx| {
                RenderedWindow::new(
                    RichText::plain(format!("Alpha step2={n}")),
                    vec![vec![DialogButton::action("Finish", "finish")]],
                )
            },
            |n: u32, ev: ActionEvent, ctx| {
                Box::pin(async move {
                    if ev.action_id == "finish" {
                        let _ = alert(ctx, "All done!").await;
                        Ok(DialogAction::done(n))
                    } else {
                        Ok(DialogAction::stay(n))
                    }
                })
            },
        ))
        .initial("home")
        .build()
        .expect("alpha");

    let dialog_b =
        Dialog::<String, Client<MockBotApi>, (), String>::builder("beta", |_| String::from("b0"))
            .window(Window::new(
                "panel",
                |s: &String, _rctx| {
                    RenderedWindow::new(
                        RichText::plain(format!("Beta={s}")),
                        vec![vec![DialogButton::action("Close Beta", "done")]],
                    )
                },
                |s: String, ev: ActionEvent, _ctx| {
                    Box::pin(async move {
                        if ev.action_id == "done" {
                            Ok(DialogAction::done(s))
                        } else {
                            Ok(DialogAction::stay(s))
                        }
                    })
                },
            ))
            .initial("panel")
            .on_done(move |_s, ctx| {
                let reg_for_b = Arc::clone(&reg_for_b);
                Box::pin(async move {
                    assert_eq!(caller(ctx).as_deref(), Some("alpha"));
                    let reg = reg_for_b.lock().expect("reg").clone().expect("wired");
                    let returned = return_to_caller(&reg, ctx)
                        .await
                        .map_err(|e| e.to_string())?;
                    assert!(returned, "caller alpha must be refreshed on return");
                    Ok(())
                })
            })
            .build()
            .expect("beta");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dialog_a).expect("attach a");
    attach(&mut reg, &dialog_b).expect("attach b");
    let reg = Arc::new(reg);
    *reg_holder.lock().expect("reg") = Some(Arc::clone(&reg));

    // Start Alpha (msg 1, rev 1).
    let ctx1 = make_ctx(&api, (), -500, 1, None, None, true);
    start(&reg, &ctx1, "alpha").await.expect("start alpha");

    // User toast suppresses automatic duplicate answerCallbackQuery (`AC-D4.4`).
    api.clear_calls();
    let ctx_inc = make_ctx(&api, (), -500, 1, Some("cb_inc"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_inc,
            &ctx_inc.session_key,
            "d1",
            WaitInput::Callback {
                id: "cb_inc".into(),
                data: format_callback_data("alpha", "home", 1, "inc", None),
            },
        )
        .await
        .expect("inc");
    let cb_answers: Vec<_> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .collect();
    assert_eq!(cb_answers.len(), 1, "user toast must suppress auto answer");
    assert_eq!(cb_answers[0].body["text"], "Incremented!");

    // Stale revision click (`@1` after `@2`) -> localized STALE_ALPHA, NO state mutation!
    api.clear_calls();
    let ctx_srev = make_ctx(&api, (), -500, 1, Some("cb_srev"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_srev,
            &ctx_srev.session_key,
            "d2",
            WaitInput::Callback {
                id: "cb_srev".into(),
                data: format_callback_data("alpha", "home", 1, "inc", None),
            },
        )
        .await
        .expect("stale rev");
    assert_eq!(api.calls().len(), 1);
    assert_eq!(api.calls()[0].body["text"], "STALE_ALPHA");

    // Wrong user (user 2 in group chat -500) clicks user 1's Alpha button -> STALE_ALPHA, user 1 untouched!
    api.clear_calls();
    let ctx_wrong = make_ctx(&api, (), -500, 2, Some("cb_wrong"), Some(1), false);
    let out_wrong = reg
        .dispatch_input(
            &ctx_wrong,
            &ctx_wrong.session_key,
            "d3",
            WaitInput::Callback {
                id: "cb_wrong".into(),
                data: format_callback_data("alpha", "home", 2, "inc", None),
            },
        )
        .await
        .expect("wrong user");
    assert_eq!(out_wrong, DispatchOutcome::OrphanCallbackHandled);
    assert_eq!(api.calls().len(), 1);
    assert_eq!(api.calls()[0].body["text"], "STALE_ALPHA");

    // Foreign callback prefix passes straight through (`AC-D4.4`)!
    api.clear_calls();
    let ctx_foreign = make_ctx(&api, (), -500, 1, Some("cb_f"), Some(1), false);
    let out_foreign = reg
        .dispatch_input(
            &ctx_foreign,
            &ctx_foreign.session_key,
            "d4",
            WaitInput::Callback {
                id: "cb_f".into(),
                data: "custom:foreign:btn".into(),
            },
        )
        .await
        .expect("foreign");
    assert_eq!(out_foreign, DispatchOutcome::Ignored);
    assert!(api.calls().is_empty());

    // Open linked dialog Beta from Alpha (`AC-D4.5`): Beta owns separate msg 2 while Alpha keeps msg 1!
    api.clear_calls();
    let ctx_open_b = make_ctx(&api, (), -500, 1, Some("cb_ob"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_open_b,
            &ctx_open_b.session_key,
            "d5",
            WaitInput::Callback {
                id: "cb_ob".into(),
                data: format_callback_data("alpha", "home", 2, "open_beta", None),
            },
        )
        .await
        .expect("open beta");
    let beta_send = api
        .calls()
        .into_iter()
        .find(|c| c.method == "sendMessage")
        .expect("beta send");
    assert_eq!(beta_send.body["text"], "Beta=b0");

    // Closing Beta refreshes Alpha (msg 1) via `return_to_caller` and leaves Alpha usable (`AC-D4.5`)!
    api.clear_calls();
    let ctx_close_b = make_ctx(&api, (), -500, 1, Some("cb_cb"), Some(2), false);
    let _ = reg
        .dispatch_input(
            &ctx_close_b,
            &ctx_close_b.session_key,
            "d6",
            WaitInput::Callback {
                id: "cb_cb".into(),
                data: format_callback_data("beta", "panel", 1, "done", None),
            },
        )
        .await
        .expect("close beta");
    let close_calls = api.calls();
    assert!(
        close_calls
            .iter()
            .any(|c| c.method == "editMessageText" && c.body["message_id"] == 1),
        "closing beta must refresh alpha's live message 1"
    );
    assert!(
        close_calls
            .iter()
            .any(|c| c.method == "editMessageReplyMarkup" && c.body["message_id"] == 2),
        "closing beta must clear keyboard on beta's message 2"
    );

    // Alpha is still active at rev 4 (after refresh): move to step2, check stale window (`home`), then finish with alert!
    let alpha_raw = engine
        .store()
        .load_raw("bot1", "cs:-500:1", &dialog_flow_name("alpha"))
        .await
        .expect("load alpha")
        .expect("alpha active");
    let alpha_data: DialogInstanceData = serde_json::from_value(
        serde_json::from_slice::<Value>(&alpha_raw.bytes).expect("j")["data"].clone(),
    )
    .expect("data");
    assert_eq!(alpha_data.live_message.expect("live").message_id, 1);

    let ctx_next = make_ctx(&api, (), -500, 1, Some("cb_n"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_next,
            &ctx_next.session_key,
            "d7",
            WaitInput::Callback {
                id: "cb_n".into(),
                data: format_callback_data(
                    "alpha",
                    "home",
                    alpha_data.render_revision,
                    "next",
                    None,
                ),
            },
        )
        .await
        .expect("goto step2");

    // Stale window (`home` while on `step2`) -> STALE_ALPHA!
    api.clear_calls();
    let ctx_sw = make_ctx(&api, (), -500, 1, Some("cb_sw"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_sw,
            &ctx_sw.session_key,
            "d8",
            WaitInput::Callback {
                id: "cb_sw".into(),
                data: format_callback_data(
                    "alpha",
                    "home",
                    alpha_data.render_revision + 1,
                    "inc",
                    None,
                ),
            },
        )
        .await
        .expect("stale window");
    assert_eq!(api.calls().len(), 1);
    assert_eq!(api.calls()[0].body["text"], "STALE_ALPHA");

    // Finish Alpha with modal alert (single answer, then closed dialog click gets STALE_ALPHA!).
    api.clear_calls();
    let ctx_fin = make_ctx(&api, (), -500, 1, Some("cb_fin"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_fin,
            &ctx_fin.session_key,
            "d9",
            WaitInput::Callback {
                id: "cb_fin".into(),
                data: format_callback_data(
                    "alpha",
                    "step2",
                    alpha_data.render_revision + 1,
                    "finish",
                    None,
                ),
            },
        )
        .await
        .expect("finish");
    let fin_answers: Vec<_> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .collect();
    assert_eq!(fin_answers.len(), 1);
    assert_eq!(fin_answers[0].body["show_alert"], true);
    assert_eq!(fin_answers[0].body["text"], "All done!");

    // Click on already-closed Alpha -> orphan handler answers STALE_ALPHA!
    api.clear_calls();
    let ctx_closed = make_ctx(&api, (), -500, 1, Some("cb_cl"), Some(1), false);
    let closed_out = reg
        .dispatch_input(
            &ctx_closed,
            &ctx_closed.session_key,
            "d10",
            WaitInput::Callback {
                id: "cb_cl".into(),
                data: format!("{}step2@9:finish", dialog_callback_prefix("alpha")),
            },
        )
        .await
        .expect("closed click");
    assert_eq!(closed_out, DispatchOutcome::OrphanCallbackHandled);
    assert_eq!(api.calls().len(), 1);
    assert_eq!(api.calls()[0].body["text"], "STALE_ALPHA");
}

// ---------------------------------------------------------------------------
// Wave 2B security, lifecycle, media, ownership, and plugin tests
// ---------------------------------------------------------------------------

fn tg_cmd_update(uid: i64, chat_id: i64, user_id: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": uid,
        "message": {
            "message_id": uid,
            "date": 100,
            "chat": {"id": chat_id, "type": "private"},
            "from": {"id": user_id, "is_bot": false, "first_name": "Ada"},
            "text": text,
            "entities": [{"type": "bot_command", "offset": 0, "length": text.len()}]
        }
    }))
    .expect("cmd update")
}

fn tg_text_update(uid: i64, chat_id: i64, user_id: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": uid,
        "message": {
            "message_id": uid,
            "date": 100,
            "chat": {"id": chat_id, "type": "private"},
            "from": {"id": user_id, "is_bot": false, "first_name": "Ada"},
            "text": text
        }
    }))
    .expect("text update")
}

#[test]
fn strict_decode_base36_and_from_update_chatless_guard() {
    assert_eq!(decode_base36("1"), Some(1));
    assert_eq!(decode_base36("z"), Some(35));
    assert_eq!(decode_base36("10"), Some(36));
    assert_eq!(decode_base36("zzz"), Some(MAX_RENDER_REVISION));
    assert_eq!(encode_base36(MAX_RENDER_REVISION), "zzz");

    for bad in ["", "0", "00", "01", "001", "+1", "-1", "1A", "ZZZ", "1_0"] {
        assert_eq!(decode_base36(bad), None, "must reject `{bad}`");
        let payload = format!("dlg:d:w@{bad}:act");
        assert_eq!(
            parse_callback_data(&payload),
            None,
            "must reject `{payload}`"
        );
    }

    let api = MockBotApi::new();
    let msg_update = tg_text_update(1, 42, 7, "hello");
    let ctx_msg =
        DialogCtx::from_update(api.client(), (), &msg_update, TurnScope::new(), "en", "b")
            .expect("accessible message");
    assert_eq!(ctx_msg.target, ChatTarget::new(42));
    assert_eq!(ctx_msg.user_id, Some(7));
    assert!(ctx_msg.incoming_is_user_message);
    assert_eq!(ctx_msg.pressed_message_id, None);

    let cb_msg_update: Update = serde_json::from_value(json!({
        "update_id": 2,
        "callback_query": {
            "id": "cb_acc",
            "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
            "chat_instance": "ci",
            "data": "dlg:d:w@1:go",
            "message": {
                "message_id": 55,
                "date": 100,
                "chat": {"id": -100, "type": "supergroup"}
            }
        }
    }))
    .expect("cb update");
    let ctx_cb = DialogCtx::from_update(
        api.client(),
        (),
        &cb_msg_update,
        TurnScope::new(),
        "en",
        "b",
    )
    .expect("callback with message");
    assert_eq!(ctx_cb.target, ChatTarget::new(-100));
    assert_eq!(ctx_cb.user_id, Some(7));
    assert_eq!(ctx_cb.callback_query_id.as_deref(), Some("cb_acc"));
    assert_eq!(ctx_cb.pressed_message_id, Some(55));
    assert!(!ctx_cb.incoming_is_user_message);

    // Chatless/inline callback has no `message`: MUST return `None`, never fabricating `ChatTarget::new(from.id)`!
    let inline_cb_update: Update = serde_json::from_value(json!({
        "update_id": 3,
        "callback_query": {
            "id": "cb_inline",
            "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
            "inline_message_id": "inl_1",
            "chat_instance": "ci",
            "data": "dlg:d:w@1:go"
        }
    }))
    .expect("inline cb update");
    assert!(
        DialogCtx::from_update(
            api.client(),
            (),
            &inline_cb_update,
            TurnScope::new(),
            "en",
            "b"
        )
        .is_none(),
        "chatless callback must not fabricate a private chat target from cb.from.id"
    );
}

#[tokio::test]
async fn open_dialog_lets_slash_commands_pass_through_flow_registry_plugin() {
    struct HelpPlugin(Arc<AtomicUsize>);
    impl Plugin<(), FlowError<String>, (), Update> for HelpPlugin {
        fn handle(
            &self,
            ctx: Context<'_, (), (), Update>,
        ) -> impl Future<Output = Result<Change<()>, FlowError<String>>> {
            let is_help = ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
                .is_some_and(|t| t == "/help");
            if is_help {
                self.0.fetch_add(1, Ordering::SeqCst);
                return ready(Ok(Change::Handled));
            }
            ready(Ok(Change::Pass))
        }
    }

    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let dlg = Dialog::<String, Client<MockBotApi>, (), String>::builder("wizard", |_| {
        String::from("init")
    })
    .window(
        Window::new(
            "ask",
            |s: &String, _| RenderedWindow::new(RichText::plain(format!("val={s}")), vec![]),
            |s, _, _| Box::pin(async move { Ok(DialogAction::stay(s)) }),
        )
        .on_text(|_, txt, _| Box::pin(async move { Ok(DialogAction::stay(txt)) })),
    )
    .initial("ask")
    .build()
    .expect("wizard");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "wizard", &dlg).expect("attach");
    let reg = Arc::new(reg);

    let api_for_ctx = api.clone();
    let help_hits = Arc::new(AtomicUsize::new(0));
    let program = Bot::<(), FlowError<String>, ()>::new(())
        .plugin(FlowRegistryPlugin::new(
            Arc::clone(&reg),
            move |ctx: &Context<'_, (), (), Update>, bot_key: &str, _: &str| {
                DialogCtx::from_update(
                    api_for_ctx.client(),
                    (),
                    ctx.update,
                    ctx.scope(),
                    "en",
                    bot_key,
                )
                .expect("chat update")
            },
        ))
        .plugin(HelpPlugin(Arc::clone(&help_hits)));

    let mut actor = Actor::new(());
    let _ = actor
        .receive(&program, &tg_cmd_update(1, 50, 50, "/wizard"))
        .await
        .expect("start");
    let _ = actor
        .receive(&program, &tg_cmd_update(2, 50, 50, "/help"))
        .await
        .expect("help");
    assert_eq!(
        help_hits.load(Ordering::SeqCst),
        1,
        "open dialog must not hijack /help command"
    );

    let _ = actor
        .receive(&program, &tg_text_update(3, 50, 50, "Alice"))
        .await
        .expect("text");
    let last_edit = api
        .calls()
        .into_iter()
        .rev()
        .find(|c| c.method == "editMessageText")
        .expect("text updated open dialog");
    assert_eq!(last_edit.body["text"], "val=Alice");
}

#[tokio::test]
async fn animation_and_document_media_support_file_id_and_url() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    let dlg = Dialog::<String, Client<MockBotApi>, (), String>::builder("rich", |_| {
        String::from("anim_id")
    })
    .window(Window::new(
        "media",
        |st: &String, _| {
            let media = match st.as_str() {
                "anim_id" => DialogMedia::animation("gif_file_1"),
                "anim_url" => DialogMedia::animation("https://example.com/a.gif"),
                "doc_id" => DialogMedia::document("doc_file_1"),
                _ => DialogMedia::document("https://example.com/f.pdf"),
            };
            RenderedWindow::new(
                RichText::plain(format!("m={st}")),
                vec![vec![
                    DialogButton::action("AnimUrl", "anim_url"),
                    DialogButton::action("DocId", "doc_id"),
                    DialogButton::action("DocUrl", "doc_url"),
                ]],
            )
            .with_media(media)
        },
        |_st, ev, _| Box::pin(async move { Ok(DialogAction::stay(ev.action_id)) }),
    ))
    .initial("media")
    .build()
    .expect("rich");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");

    let ctx0 = make_ctx(&api, (), 300, 1, None, None, true);
    start(&reg, &ctx0, "rich").await.expect("start");
    assert_eq!(api.calls()[0].method, "sendAnimation");
    assert_eq!(api.calls()[0].body["animation"], "gif_file_1");

    for (idx, (act, expected_type, expected_media)) in [
        ("anim_url", "animation", "https://example.com/a.gif"),
        ("doc_id", "document", "doc_file_1"),
        ("doc_url", "document", "https://example.com/f.pdf"),
    ]
    .into_iter()
    .enumerate()
    {
        api.clear_calls();
        let cb_id = format!("m_{idx}");
        let rev = u64::try_from(idx).expect("rev") + 1;
        let ctx = make_ctx(&api, (), 300, 1, Some(&cb_id), Some(1), false);
        let _ = reg
            .dispatch_input(
                &ctx,
                &ctx.session_key,
                &cb_id,
                WaitInput::Callback {
                    id: cb_id.clone(),
                    data: format_callback_data("rich", "media", rev, act, None),
                },
            )
            .await
            .expect("media edit");
        assert_eq!(api.calls()[0].method, "editMessageMedia");
        assert_eq!(api.calls()[0].body["media"]["type"], expected_type);
        assert_eq!(api.calls()[0].body["media"]["media"], expected_media);
    }
}

fn build_show_modes_dialog() -> Dialog<String, Client<MockBotApi>, (), String> {
    Dialog::<String, Client<MockBotApi>, (), String>::builder("modes", |_| String::from("init"))
        .show_mode(ShowMode::EditLive)
        .window(
            Window::new(
                "prompt",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("prompt={st}")),
                        vec![vec![
                            DialogButton::action("Ping", "ping"),
                            DialogButton::action("GoAlways", "go_always"),
                        ]],
                    )
                },
                |st, ev, _| {
                    Box::pin(async move {
                        if ev.action_id == "go_always" {
                            Ok(DialogAction::goto("always", st))
                        } else {
                            Ok(DialogAction::stay(format!("{st}+ping")))
                        }
                    })
                },
            )
            .on_text(|_, txt, _| Box::pin(async move { Ok(DialogAction::stay(txt)) }))
            .show_mode(ShowMode::ResendOnUserMessage),
        )
        .window(
            Window::new(
                "always",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("always={st}")),
                        vec![vec![DialogButton::action("EditHere", "edit_here")]],
                    )
                },
                |st, _, _| {
                    Box::pin(async move {
                        // `Shown(EditLive)` overrides window-level `ShowMode::AlwaysResend`.
                        Ok(DialogAction::shown(
                            ShowMode::EditLive,
                            DialogAction::stay(format!("{st}+edited")),
                        ))
                    })
                },
            )
            .show_mode(ShowMode::AlwaysResend),
        )
        .initial("prompt")
        .build()
        .expect("modes")
}

#[tokio::test]
async fn show_mode_resend_on_user_message_shown_overrides_window_mode_and_restart_resets() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let dlg = build_show_modes_dialog();
    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");
    let ctx0 = make_ctx(&api, (), 301, 1, None, None, true);
    start(&reg, &ctx0, "modes").await.expect("start");

    // 1. `ResendOnUserMessage`: callback edits in place (msg 1, rev 2).
    api.clear_calls();
    let ctx_ping = make_ctx(&api, (), 301, 1, Some("pg"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_ping,
            &ctx_ping.session_key,
            "pg",
            WaitInput::Callback {
                id: "pg".into(),
                data: format_callback_data("modes", "prompt", 1, "ping", None),
            },
        )
        .await
        .expect("ping");
    assert_eq!(
        api.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec!["editMessageText", "answerCallbackQuery"]
    );

    // 2. `ResendOnUserMessage`: user text deletes and resends (msg 2, rev 3).
    api.clear_calls();
    let ctx_txt = make_ctx(&api, (), 301, 1, None, None, true);
    let _ = reg
        .dispatch_input(
            &ctx_txt,
            &ctx_txt.session_key,
            "txt1",
            WaitInput::Text("mutated".into()),
        )
        .await
        .expect("text");
    assert_eq!(
        api.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec!["deleteMessage", "sendMessage"]
    );

    // 3. Go to `always` (`AlwaysResend` sends msg 3, rev 4), then `Shown(EditLive)` edits msg 3 in place!
    let ctx_go = make_ctx(&api, (), 301, 1, Some("ga"), Some(2), false);
    let _ = reg
        .dispatch_input(
            &ctx_go,
            &ctx_go.session_key,
            "ga",
            WaitInput::Callback {
                id: "ga".into(),
                data: format_callback_data("modes", "prompt", 3, "go_always", None),
            },
        )
        .await
        .expect("goto always");
    api.clear_calls();
    let ctx_ed = make_ctx(&api, (), 301, 1, Some("ed"), Some(3), false);
    let _ = reg
        .dispatch_input(
            &ctx_ed,
            &ctx_ed.session_key,
            "ed",
            WaitInput::Callback {
                id: "ed".into(),
                data: format_callback_data("modes", "always", 4, "edit_here", None),
            },
        )
        .await
        .expect("shown edit_live");
    assert_eq!(
        api.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec!["editMessageText", "answerCallbackQuery"]
    );

    // 4. `restart` resets mutated state back to `"init"` on initial window `"prompt"`.
    restart(&reg, &ctx0, "modes").await.expect("restart");
    let raw = engine
        .store()
        .load_raw("bot1", "cs:301:1", &dialog_flow_name("modes"))
        .await
        .expect("load")
        .expect("active");
    let j: Value = serde_json::from_slice(&raw.bytes).expect("json");
    assert_eq!(j["step"], "prompt");
    assert_eq!(
        serde_json::from_str::<String>(j["data"]["state"].as_str().expect("s")).expect("str"),
        "init"
    );
}

#[tokio::test]
async fn render_window_delete_not_found_reports_no_active_message() {
    let api = MockBotApi::new();
    let ctx_direct = make_ctx(&api, (), 400, 1, None, None, true);
    api.push_telegram_error(
        "deleteMessage",
        400,
        "Bad Request: message to delete not found",
    );
    api.push_telegram_error("sendMessage", 500, "Internal Server Error");
    let err = render_window(
        &ctx_direct,
        Some(LiveMessage::text(10)),
        "d",
        "w",
        1,
        &RenderedWindow::new(RichText::plain("hi"), vec![]),
        RenderStrategy::ForceResend,
    )
    .await
    .expect_err("send failed");
    assert!(matches!(
        err,
        RenderError::Api {
            active_message: None,
            ..
        }
    ));
}

#[tokio::test]
async fn delete_not_found_sets_live_message_none_and_blocks_stale_clicks() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    let dlg = Dialog::<u32, Client<MockBotApi>, (), String>::builder("delnf", |_| 0_u32)
        .window(Window::new(
            "home",
            |n: &u32, _| {
                RenderedWindow::new(
                    RichText::plain(format!("n={n}")),
                    vec![vec![DialogButton::action("Resend", "resend")]],
                )
            },
            |n, _, _| {
                Box::pin(async move {
                    Ok(DialogAction::shown(
                        ShowMode::AlwaysResend,
                        DialogAction::stay(n + 1),
                    ))
                })
            },
        ))
        .initial("home")
        .build()
        .expect("delnf");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");
    let ctx_s = make_ctx(&api, (), 400, 1, None, None, true);
    start(&reg, &ctx_s, "delnf").await.expect("start");

    api.clear_calls();
    api.push_telegram_error(
        "deleteMessage",
        400,
        "Bad Request: message to delete not found",
    );
    api.push_telegram_error("sendMessage", 500, "Internal Server Error");
    let ctx_del = make_ctx(&api, (), 400, 1, Some("cb_del"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_del,
            &ctx_del.session_key,
            "cb_del",
            WaitInput::Callback {
                id: "cb_del".into(),
                data: format_callback_data("delnf", "home", 1, "resend", None),
            },
        )
        .await
        .expect("failed replacement");

    let raw = engine
        .store()
        .load_raw("bot1", "cs:400:1", &dialog_flow_name("delnf"))
        .await
        .expect("load")
        .expect("active");
    let data: DialogInstanceData = serde_json::from_value(
        serde_json::from_slice::<Value>(&raw.bytes).expect("j")["data"].clone(),
    )
    .expect("data");
    assert_eq!(data.live_message, None);

    // Subsequent click on deleted message 1 is rejected as stale!
    api.clear_calls();
    let ctx_ghost = make_ctx(&api, (), 400, 1, Some("cb_ghost"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_ghost,
            &ctx_ghost.session_key,
            "cb_ghost",
            WaitInput::Callback {
                id: "cb_ghost".into(),
                data: format_callback_data("delnf", "home", 1, "resend", None),
            },
        )
        .await
        .expect("deleted msg click");
    assert_eq!(api.calls().len(), 1);
    assert_eq!(api.calls()[0].method, "answerCallbackQuery");
    assert_eq!(api.calls()[0].body["text"], Labels::default_labels().stale);
}

#[tokio::test]
async fn render_revision_wraps_from_zzz_to_1_within_4_byte_budget() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    let dlg = Dialog::<u32, Client<MockBotApi>, (), String>::builder("wrap", |_| 0_u32)
        .window(Window::new(
            "home",
            |n: &u32, _| {
                RenderedWindow::new(
                    RichText::plain(format!("n={n}")),
                    vec![vec![DialogButton::action("Inc", "inc")]],
                )
            },
            |n, _, _| Box::pin(async move { Ok(DialogAction::stay(n + 1)) }),
        ))
        .initial("home")
        .build()
        .expect("wrap");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");
    let ctx_s = make_ctx(&api, (), 401, 1, None, None, true);
    start(&reg, &ctx_s, "wrap").await.expect("start");

    assert!(
        reg.mutate_active_flow("cs:401:1", &dialog_flow_name("wrap"), |data| {
            data["render_revision"] = json!(MAX_RENDER_REVISION);
        })
        .await
        .expect("patch")
    );

    api.clear_calls();
    let ctx_wrap = make_ctx(&api, (), 401, 1, Some("cb_z"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_wrap,
            &ctx_wrap.session_key,
            "cb_z",
            WaitInput::Callback {
                id: "cb_z".into(),
                data: format_callback_data("wrap", "home", MAX_RENDER_REVISION, "inc", None),
            },
        )
        .await
        .expect("wraparound click");
    let edit_call = api
        .calls()
        .into_iter()
        .find(|c| c.method == "editMessageText")
        .expect("edited");
    let btn_cb = edit_call.body["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .expect("cb")
        .to_owned();
    assert_eq!(btn_cb, "dlg:wrap:home@1:inc");
}

#[tokio::test]
async fn ownership_stale_guards_forged_rev0_wrong_owner_and_wrong_chat() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let dlg = Dialog::<u32, Client<MockBotApi>, (), String>::builder("guard", |_| 0_u32)
        .labels(|_| Labels {
            stale: String::from("STALE_GUARD"),
            ..Labels::default_labels()
        })
        .window(Window::new(
            "home",
            |n: &u32, _| {
                RenderedWindow::new(
                    RichText::plain(format!("count={n}")),
                    vec![vec![DialogButton::action("Inc", "inc")]],
                )
            },
            |n, _, _| Box::pin(async move { Ok(DialogAction::stay(n + 1)) }),
        ))
        .initial("home")
        .build()
        .expect("guard");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");

    // Start under `by_chat`-style shared session key `"c:-999"` as user 1 in chat -999.
    let mut ctx_u1 = make_ctx(&api, (), -999, 1, None, None, true);
    ctx_u1.session_key = String::from("c:-999");
    start(&reg, &ctx_u1, "guard").await.expect("start");

    let valid_cb = format_callback_data("guard", "home", 1, "inc", None);
    let bad_cases = [
        (
            "cb_r0",
            -999,
            1,
            Some(1),
            String::from("dlg:guard:home@0:inc"),
        ),
        ("cb_u2", -999, 2, Some(1), valid_cb.clone()),
        ("cb_wc", -888, 1, Some(1), valid_cb.clone()),
        ("cb_nm", -999, 1, None, valid_cb),
    ];
    for (cb_id, chat_id, user_id, msg_id, data) in bad_cases {
        api.clear_calls();
        let mut ctx = make_ctx(&api, (), chat_id, user_id, Some(cb_id), msg_id, false);
        ctx.session_key = String::from("c:-999");
        let _ = reg
            .dispatch_input(
                &ctx,
                "c:-999",
                cb_id,
                WaitInput::Callback {
                    id: cb_id.into(),
                    data,
                },
            )
            .await
            .expect("stale case");
        assert_eq!(api.calls().len(), 1, "case {cb_id}");
        assert_eq!(api.calls()[0].body["text"], "STALE_GUARD", "case {cb_id}");
    }

    let raw = engine
        .store()
        .load_raw("bot1", "c:-999", &dialog_flow_name("guard"))
        .await
        .expect("load")
        .expect("active");
    let j: Value = serde_json::from_slice(&raw.bytes).expect("json");
    assert_eq!(j["data"]["state"], "0");
}

type TestU32Dialog = Dialog<u32, Client<MockBotApi>, (), String>;

fn build_linked_alpha_beta(
    reg_slot: &Arc<Mutex<Option<Arc<TestDialogRegistry>>>>,
    caller_seen: &Arc<Mutex<Option<String>>>,
) -> (TestU32Dialog, TestU32Dialog) {
    let reg_a = Arc::clone(reg_slot);
    let reg_b = Arc::clone(reg_slot);
    let caller_seen_b = Arc::clone(caller_seen);

    let alpha = Dialog::<u32, Client<MockBotApi>, (), String>::builder("alpha", |_| 1_u32)
        .window(Window::new(
            "home",
            |n: &u32, _| {
                RenderedWindow::new(
                    RichText::plain(format!("alpha={n}")),
                    vec![vec![DialogButton::action("LaunchBeta", "launch")]],
                )
            },
            move |n, _, ctx| {
                let reg_a = Arc::clone(&reg_a);
                Box::pin(async move {
                    let reg = reg_a.lock().expect("reg").clone().expect("wired");
                    start(&reg, ctx, "beta").await.map_err(|e| e.to_string())?;
                    let claimed = toast(ctx, "OPENED_BETA").await.map_err(|e| e.to_string())?;
                    assert!(
                        claimed,
                        "nested dialog::start must not steal outer callback claim"
                    );
                    Ok(DialogAction::stay(n + 1))
                })
            },
        ))
        .initial("home")
        .build()
        .expect("alpha");

    let beta = Dialog::<u32, Client<MockBotApi>, (), String>::builder("beta", |_| 10_u32)
        .window(Window::new(
            "panel",
            |n: &u32, _| {
                RenderedWindow::new(
                    RichText::plain(format!("beta={n}")),
                    vec![vec![DialogButton::action("Done", "done")]],
                )
            },
            |n, _, _| Box::pin(async move { Ok(DialogAction::done(n)) }),
        ))
        .initial("panel")
        .on_done(move |_, ctx| {
            let reg_b = Arc::clone(&reg_b);
            let caller_seen_b = Arc::clone(&caller_seen_b);
            Box::pin(async move {
                *caller_seen_b.lock().expect("caller") = caller(ctx);
                let claimed = toast(ctx, "DONE_TOAST").await.map_err(|e| e.to_string())?;
                assert!(claimed, "on_done toast must win the single callback claim");
                let reg = reg_b.lock().expect("reg").clone().expect("wired");
                let refreshed = return_to_caller(&reg, ctx)
                    .await
                    .map_err(|e| e.to_string())?;
                assert!(
                    refreshed,
                    "return_to_caller must refresh alpha after ResumeExisting"
                );
                Ok(())
            })
        })
        .build()
        .expect("beta");

    (alpha, beta)
}

#[tokio::test]
async fn toast_in_on_done_nested_scope_restoration_and_resume_existing_caller() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let reg_slot: Arc<Mutex<Option<Arc<TestDialogRegistry>>>> = Arc::new(Mutex::new(None));
    let caller_seen = Arc::new(Mutex::new(None::<String>));
    let (alpha, beta) = build_linked_alpha_beta(&reg_slot, &caller_seen);

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &alpha).expect("attach a");
    attach(&mut reg, &beta).expect("attach b");
    reg.with_reentry(&dialog_flow_name("beta"), ReentryPolicy::ResumeExisting);
    let reg = Arc::new(reg);
    *reg_slot.lock().expect("slot") = Some(Arc::clone(&reg));

    // Pre-open `beta` WITHOUT a caller (msg 1), then open `alpha` (msg 2).
    let ctx_init = make_ctx(&api, (), 700, 1, None, None, true);
    start(&reg, &ctx_init, "beta").await.expect("pre-open beta");
    start(&reg, &ctx_init, "alpha").await.expect("open alpha");

    // Click LaunchBeta on alpha (msg 2) -> resumes existing beta (msg 1) AND records caller = "alpha"!
    api.clear_calls();
    let ctx_launch = make_ctx(&api, (), 700, 1, Some("cb_l"), Some(2), false);
    let _ = reg
        .dispatch_input(
            &ctx_launch,
            &ctx_launch.session_key,
            "cb_l",
            WaitInput::Callback {
                id: "cb_l".into(),
                data: format_callback_data("alpha", "home", 1, "launch", None),
            },
        )
        .await
        .expect("launch beta");
    let answers: Vec<_> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .collect();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].body["text"], "OPENED_BETA");

    // Finish beta (msg 1, rev 2 after resume) -> `on_done` sees `caller == Some("alpha")` AND wins `DONE_TOAST`!
    api.clear_calls();
    let ctx_done = make_ctx(&api, (), 700, 1, Some("cb_d"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_done,
            &ctx_done.session_key,
            "cb_d",
            WaitInput::Callback {
                id: "cb_d".into(),
                data: format_callback_data("beta", "panel", 2, "done", None),
            },
        )
        .await
        .expect("done beta");
    assert_eq!(
        caller_seen.lock().expect("caller").as_deref(),
        Some("alpha")
    );
    let done_answers: Vec<_> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .collect();
    assert_eq!(done_answers.len(), 1);
    assert_eq!(done_answers[0].body["text"], "DONE_TOAST");
}

fn build_recoverable_dialog(
    fail_a: &Arc<AtomicBool>,
    fail_b: &Arc<AtomicBool>,
) -> Dialog<String, Client<MockBotApi>, (), String> {
    let fail_first_loader = Arc::clone(fail_a);
    let fail_second_loader = Arc::clone(fail_b);

    Dialog::<String, Client<MockBotApi>, (), String>::builder("recover", |_| String::from("v0"))
        .window(
            Window::with_data(
                "a",
                move |_, _| {
                    let fail_first_loader = Arc::clone(&fail_first_loader);
                    Box::pin(async move {
                        if fail_first_loader.load(Ordering::SeqCst) {
                            Err(String::from("loader_a_down"))
                        } else {
                            Ok(())
                        }
                    })
                },
                |s: &String, (), _| {
                    RenderedWindow::new(
                        RichText::plain(format!("A={s}")),
                        vec![vec![
                            DialogButton::action("GoB", "go_b"),
                            DialogButton::action("SaveStay", "save"),
                        ]],
                    )
                },
                |s, ev, _| {
                    Box::pin(async move {
                        match ev.action_id.as_str() {
                            "go_b" => Ok(DialogAction::goto("b", s)),
                            "save" => Ok(DialogAction::stay(String::from("entered_on_stay"))),
                            _ => Ok(DialogAction::stay(s)),
                        }
                    })
                },
            )
            .on_message(|_, input, _| {
                Box::pin(async move {
                    let tag = match input {
                        MessageInput::Document { file_id } => format!("doc:{file_id}"),
                        MessageInput::Animation { file_id } => format!("anim:{file_id}"),
                        MessageInput::Sticker { file_id } => format!("stk:{file_id}"),
                        MessageInput::Other { kind, file_id } => {
                            format!("other:{kind}:{file_id:?}")
                        }
                        _ => String::from("known"),
                    };
                    Ok(DialogAction::stay(tag))
                })
            }),
        )
        .window(Window::with_data(
            "b",
            move |_, _| {
                let fail_second_loader = Arc::clone(&fail_second_loader);
                Box::pin(async move {
                    if fail_second_loader.load(Ordering::SeqCst) {
                        Err(String::from("loader_b_down"))
                    } else {
                        Ok(())
                    }
                })
            },
            |s: &String, (), _| RenderedWindow::new(RichText::plain(format!("B={s}")), vec![]),
            |s, _, _| Box::pin(async move { Ok(DialogAction::stay(s)) }),
        ))
        .initial("a")
        .build()
        .expect("recover")
}

#[tokio::test]
async fn initial_and_post_goto_loader_failures_avoid_ghosts_and_soft_locks() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let fail_a = Arc::new(AtomicBool::new(true));
    let fail_b = Arc::new(AtomicBool::new(true));
    let dlg = build_recoverable_dialog(&fail_a, &fail_b);

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");

    // 1. Initial start failure deletes ghost and returns Err.
    let ctx_init = make_ctx(&api, (), 800, 1, None, None, true);
    assert!(start(&reg, &ctx_init, "recover").await.is_err());
    assert!(
        engine
            .store()
            .load_raw("bot1", "cs:800:1", &dialog_flow_name("recover"))
            .await
            .expect("load")
            .is_none()
    );

    // 2. Start cleanly on window `a`, then `Goto("b")` while `b`'s loader fails -> stays on `a`!
    fail_a.store(false, Ordering::SeqCst);
    start(&reg, &ctx_init, "recover").await.expect("start ok");

    let ctx_gb = make_ctx(&api, (), 800, 1, Some("cb_gb"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_gb,
            &ctx_gb.session_key,
            "cb_gb",
            WaitInput::Callback {
                id: "cb_gb".into(),
                data: format_callback_data("recover", "a", 1, "go_b", None),
            },
        )
        .await
        .expect("goto b failed cleanly");
    let raw = engine
        .store()
        .load_raw("bot1", "cs:800:1", &dialog_flow_name("recover"))
        .await
        .expect("load")
        .expect("active");
    let j: Value = serde_json::from_slice(&raw.bytes).expect("j");
    assert_eq!(
        j["step"], "a",
        "must stay on window `a` when `b` loader fails"
    );

    // 3. Once `b`'s loader recovers, clicking `GoB` on `a` succeeds!
    fail_b.store(false, Ordering::SeqCst);
    let ctx_gb2 = make_ctx(&api, (), 800, 1, Some("cb_gb2"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_gb2,
            &ctx_gb2.session_key,
            "cb_gb2",
            WaitInput::Callback {
                id: "cb_gb2".into(),
                data: format_callback_data("recover", "a", 1, "go_b", None),
            },
        )
        .await
        .expect("goto b ok");
    let final_edit = api
        .calls()
        .into_iter()
        .rev()
        .find(|c| c.method == "editMessageText")
        .expect("b edit");
    assert_eq!(final_edit.body["text"], "B=v0");
}

#[tokio::test]
async fn stay_loader_failure_preserves_fields_and_other_messages_reach_on_message() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let fail_a = Arc::new(AtomicBool::new(false));
    let fail_b = Arc::new(AtomicBool::new(false));
    let dlg = build_recoverable_dialog(&fail_a, &fail_b);

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dlg).expect("attach");
    let ctx_init = make_ctx(&api, (), 801, 1, None, None, true);
    start(&reg, &ctx_init, "recover").await.expect("start ok");

    // `Stay` while `a`'s loader fails -> newly entered state `"entered_on_stay"` MUST survive!
    fail_a.store(true, Ordering::SeqCst);
    let ctx_st = make_ctx(&api, (), 801, 1, Some("cb_st"), Some(1), false);
    let _ = reg
        .dispatch_input(
            &ctx_st,
            &ctx_st.session_key,
            "cb_st",
            WaitInput::Callback {
                id: "cb_st".into(),
                data: format_callback_data("recover", "a", 1, "save", None),
            },
        )
        .await
        .expect("stay loader fail");
    fail_a.store(false, Ordering::SeqCst);
    let raw_stay = engine
        .store()
        .load_raw("bot1", "cs:801:1", &dialog_flow_name("recover"))
        .await
        .expect("load")
        .expect("active");
    let j_stay: Value = serde_json::from_slice(&raw_stay.bytes).expect("j");
    assert_eq!(
        serde_json::from_str::<String>(j_stay["data"]["state"].as_str().expect("s")).expect("str"),
        "entered_on_stay"
    );

    // `MessageInput::Document` & `Other` reach `Window::on_message`!
    for (uid, input, expected) in [
        (
            "u_doc",
            WaitInput::OtherMessage {
                kind: String::from("document"),
                file_id: Some(String::from("doc_77")),
            },
            "A=doc:doc_77",
        ),
        (
            "u_other",
            WaitInput::OtherMessage {
                kind: String::from("contact"),
                file_id: None,
            },
            "A=other:contact:None",
        ),
    ] {
        let ctx_m = make_ctx(&api, (), 801, 1, None, None, true);
        let _ = reg
            .dispatch_input(&ctx_m, &ctx_m.session_key, uid, input)
            .await
            .expect("other msg");
        let last = api
            .calls()
            .into_iter()
            .rev()
            .find(|c| c.method == "editMessageText")
            .expect("edit");
        assert_eq!(last.body["text"], expected);
    }
}

#[tokio::test]
async fn callback_answer_claim_rolls_back_on_definite_api_error() {
    let api = MockBotApi::new();
    api.push_telegram_error("answerCallbackQuery", 400, "Bad Request: MESSAGE_TOO_LONG");
    let ctx = make_ctx(&api, (), 900, 1, Some("cb_retry"), Some(1), false);
    assert!(toast(&ctx, "first attempt").await.is_err());
    // Claim was rolled back on definite 400 error, so fallback retry succeeds!
    assert!(toast(&ctx, "second attempt").await.expect("retry ok"));
    let answers: Vec<_> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .collect();
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[1].body["text"], "second attempt");
}
