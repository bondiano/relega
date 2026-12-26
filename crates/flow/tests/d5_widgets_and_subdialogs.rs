//! Comprehensive acceptance tests for `D5` managed keyboard widgets and nested subdialogs
//! (`AC-D5.1`–`AC-D5.5`).

#![cfg(feature = "dialog")]

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_client::{Client, Transport};
use relega_core::format::RichText;
use relega_core::scope::TurnScope;
use relega_flow::dialog::engine::{dialog_flow_name, take_fatal_render_error};
use relega_flow::dialog::render::{
    CallbackScope, RenderError, build_markup, build_markup_with_widgets, format_callback_data,
};
use relega_flow::dialog::types::{
    ActionEvent, DialogAction, DialogBuildError, DialogButton, DialogCtx, KeyboardWidget, Labels,
    RenderCtx, RenderedWindow, WidgetEventCtx, WidgetRenderCtx, WidgetResult, WidgetStore,
};
use relega_flow::dialog::widget::{
    CalendarDate, ItemAction, SelectItem, calendar, counter, counter_value, current_page,
    is_leap_year, list_group, multiselect, multiselect_values, multiselect_with_initial,
    paged_select, paged_select_with_initial, pager, pager_with_initial, radio, radio_value, select,
    weekday_index, widget_action_id,
};
use relega_flow::dialog::{
    Dialog, Window, attach, attach_on_command, refresh, restart, start, toast,
};
use relega_flow::{FlowEngine, FlowRegistry, FlowStore, KvFlowStore, WaitInput};
use relega_storage::{ManualClock, MemoryStore};
use relega_types::target::ChatTarget;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

type MemEngine = FlowEngine<KvFlowStore<MemoryStore<ManualClock>>, ManualClock>;
type TestReg = FlowRegistry<
    KvFlowStore<MemoryStore<ManualClock>>,
    ManualClock,
    DialogCtx<Client<MockBotApi>, ()>,
    String,
>;

#[derive(Clone, Debug)]
struct RecordedCall {
    method: &'static str,
    body: Value,
}

#[derive(Clone, Default)]
struct MockBotApi {
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    next_msg_id: Arc<AtomicI64>,
}

impl MockBotApi {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            next_msg_id: Arc::new(AtomicI64::new(500)),
        }
    }

    fn client(&self) -> Client<Self> {
        Client::new(self.clone())
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().expect("calls lock").clone()
    }

    fn clear_calls(&self) {
        self.calls.lock().expect("calls lock").clear();
    }

    fn last_markup_buttons(&self) -> Vec<Vec<(String, Option<String>)>> {
        let calls = self.calls();
        for call in calls.iter().rev() {
            if let Some(rows) = call
                .body
                .get("reply_markup")
                .and_then(|rm| rm.get("inline_keyboard"))
                .and_then(Value::as_array)
            {
                return rows
                    .iter()
                    .map(|row| {
                        row.as_array()
                            .into_iter()
                            .flatten()
                            .map(|btn| {
                                let text = btn
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_owned();
                                let data = btn
                                    .get("callback_data")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned);
                                (text, data)
                            })
                            .collect()
                    })
                    .collect();
            }
        }
        Vec::new()
    }

    fn find_button_data(&self, label_substring: &str) -> String {
        for row in self.last_markup_buttons() {
            for (text, data) in row {
                if text.contains(label_substring)
                    && let Some(cb) = data
                {
                    return cb;
                }
            }
        }
        panic!(
            "button containing `{label_substring}` not found in {:?}",
            self.last_markup_buttons()
        );
    }

    fn last_message_text(&self) -> String {
        for call in self.calls().iter().rev() {
            if matches!(call.method, "sendMessage" | "editMessageText")
                && let Some(text) = call.body.get("text").and_then(Value::as_str)
            {
                return text.to_owned();
            }
        }
        String::new()
    }
}

impl Transport for MockBotApi {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        self.calls.lock().expect("calls lock").push(RecordedCall {
            method,
            body: parsed.clone(),
        });

        let result = match method {
            "answerCallbackQuery" | "deleteMessage" => json!(true),
            "editMessageText" | "editMessageMedia" | "editMessageReplyMarkup" => {
                let mid = parsed
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .unwrap_or(500);
                let chat_id = parsed.get("chat_id").and_then(Value::as_i64).unwrap_or(100);
                json!({
                    "message_id": mid,
                    "date": 1_700_000_000_i64,
                    "chat": { "id": chat_id, "type": "private" }
                })
            }
            _ => {
                let mid = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
                let chat_id = parsed.get("chat_id").and_then(Value::as_i64).unwrap_or(100);
                json!({
                    "message_id": mid,
                    "date": 1_700_000_000_i64,
                    "chat": { "id": chat_id, "type": "private" }
                })
            }
        };

        let bytes = json!({"ok": true, "result": result})
            .to_string()
            .into_bytes();
        async move { Ok(bytes) }
    }
}

fn make_ctx(
    api: &MockBotApi,
    chat_id: i64,
    user_id: i64,
    locale: &str,
    cb_id: Option<&str>,
    pressed_msg_id: Option<i64>,
) -> DialogCtx<Client<MockBotApi>, ()> {
    DialogCtx {
        api: api.client(),
        deps: (),
        scope: TurnScope::new(),
        target: ChatTarget::new(chat_id),
        user_id: Some(user_id),
        callback_query_id: cb_id.map(ToOwned::to_owned),
        pressed_message_id: pressed_msg_id,
        incoming_is_user_message: cb_id.is_none(),
        locale: locale.to_owned(),
        bot_key: String::from("bot1"),
        session_key: format!("cs:{chat_id}:{user_id}"),
    }
}

async fn load_raw_json(engine: &MemEngine, session_key: &str, dialog_id: &str) -> Option<Value> {
    let raw = engine
        .store()
        .load_raw("bot1", session_key, &dialog_flow_name(dialog_id))
        .await
        .expect("store load")?;
    Some(serde_json::from_slice(&raw.bytes).expect("decode dialog instance"))
}

async fn cur_rev(engine: &MemEngine, session_key: &str, dialog_id: &str) -> u64 {
    load_raw_json(engine, session_key, dialog_id)
        .await
        .expect("active instance")["data"]["render_revision"]
        .as_u64()
        .expect("render_revision")
}

async fn cur_live_id(engine: &MemEngine, session_key: &str, dialog_id: &str) -> i64 {
    load_raw_json(engine, session_key, dialog_id)
        .await
        .expect("active instance")["data"]["live_message"]["message_id"]
        .as_i64()
        .expect("live_message.message_id")
}

async fn send_cmd(
    reg: &TestReg,
    api: &MockBotApi,
    chat_id: i64,
    user_id: i64,
    locale: &str,
    cmd: &str,
    uid: &str,
) {
    let ctx = make_ctx(api, chat_id, user_id, locale, None, None);
    let _ = reg
        .dispatch_input(
            &ctx,
            &ctx.session_key,
            uid,
            WaitInput::Command {
                name: cmd.to_owned(),
                args: String::new(),
            },
        )
        .await
        .expect("dispatch command");
}

#[expect(
    clippy::too_many_arguments,
    reason = "test helper matching callback dispatch fixture parameters"
)]
async fn send_cb(
    reg: &TestReg,
    api: &MockBotApi,
    chat_id: i64,
    user_id: i64,
    locale: &str,
    msg_id: i64,
    cb_id: &str,
    data: String,
) {
    let ctx = make_ctx(api, chat_id, user_id, locale, Some(cb_id), Some(msg_id));
    let _ = reg
        .dispatch_input(
            &ctx,
            &ctx.session_key,
            cb_id,
            WaitInput::Callback {
                id: cb_id.to_owned(),
                data,
            },
        )
        .await
        .expect("dispatch callback");
}

async fn send_txt(
    reg: &TestReg,
    api: &MockBotApi,
    chat_id: i64,
    user_id: i64,
    locale: &str,
    uid: &str,
    text: &str,
) {
    let ctx = make_ctx(api, chat_id, user_id, locale, None, None);
    let _ = reg
        .dispatch_input(
            &ctx,
            &ctx.session_key,
            uid,
            WaitInput::Text(text.to_owned()),
        )
        .await
        .expect("dispatch text");
}

// ---------------------------------------------------------------------------
// AC-D5.1: All 9 widget kinds + edge/boundary cases
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct WidgetLabState {
    selected: Option<String>,
    selected_count: usize,
    picked_slot: Option<String>,
    list_events: Vec<String>,
    picked_date: Option<String>,
    items_available: bool,
    slot_count: usize,
}

#[expect(
    clippy::too_many_lines,
    reason = "shared fixture assembling all 9 widget kinds for D5.1 tests"
)]
fn build_widget_lab() -> Dialog<WidgetLabState, Client<MockBotApi>, (), String> {
    let custom_star: KeyboardWidget<WidgetLabState, Client<MockBotApi>, (), String> =
        KeyboardWidget {
            id: String::from("star"),
            render: Arc::new(|wctx: &WidgetRenderCtx<'_, WidgetLabState>| {
                let starred = wctx.store.get("on") == Some("1");
                let label = if starred { "★ Starred" } else { "☆ Star" };
                vec![vec![DialogButton::action(
                    label,
                    widget_action_id("star", "flip"),
                )]]
            }),
            on_event: Arc::new(|wctx: WidgetEventCtx<'_, WidgetLabState, _, _>, cmd, _| {
                Box::pin(async move {
                    if cmd == "flip" {
                        let next = if wctx.store.get("on") == Some("1") {
                            "0"
                        } else {
                            "1"
                        };
                        Ok(WidgetResult::StoreUpdated(wctx.store.set("on", next)))
                    } else {
                        Ok(WidgetResult::StoreUpdated(wctx.store))
                    }
                })
            }),
            goto_targets: Vec::new(),
            static_actions: vec![widget_action_id("star", "flip")],
        };

    Dialog::<WidgetLabState, Client<MockBotApi>, (), String>::builder("lab", |_| WidgetLabState {
        items_available: true,
        slot_count: 12,
        ..WidgetLabState::default()
    })
    .window(
        Window::new(
            "main",
            |st: &WidgetLabState, rctx: &RenderCtx<'_>| {
                let pg_store = rctx.widget_store("main", "pg");
                let rad_store = rctx.widget_store("main", "rad");
                let cnt_store = rctx.widget_store("main", "cnt");
                let star_store = rctx.widget_store("main", "star");
                let page = current_page(&pg_store);
                let rad = radio_value(&rad_store).unwrap_or("none");
                let cnt = counter_value(&cnt_store, 2);
                let star = star_store.get("on").unwrap_or("0");
                let sel = st.selected.as_deref().unwrap_or("none");
                RenderedWindow::new(
                    RichText::plain(format!(
                        "page={page} sel={sel}({}) rad={rad} cnt={cnt} star={star}",
                        st.selected_count
                    )),
                    vec![vec![
                        DialogButton::action("GoSlots", "go_slots"),
                        DialogButton::action("GoMulti", "go_multi"),
                        DialogButton::action("GoList", "go_list"),
                        DialogButton::action("GoCal", "go_cal"),
                        DialogButton::action("ToggleEmpty", "toggle_empty"),
                    ]],
                )
            },
            |mut st: WidgetLabState, ev: ActionEvent, _ctx| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "go_slots" => Ok(DialogAction::goto("slots", st)),
                        "go_multi" => Ok(DialogAction::goto("multi", st)),
                        "go_list" => Ok(DialogAction::goto("list", st)),
                        "go_cal" => Ok(DialogAction::goto("cal", st)),
                        "toggle_empty" => {
                            st.items_available = !st.items_available;
                            Ok(DialogAction::stay(st))
                        }
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .widget(pager(
            "pg",
            2,
            |st: &WidgetLabState| {
                if st.items_available { 5 } else { 0 }
            },
        ))
        .widget(select(
            "sel",
            |st: &WidgetLabState, _| {
                if !st.items_available {
                    return Vec::new();
                }
                vec![
                    SelectItem::new("a", "Alpha"),
                    SelectItem::new("b", "Beta"),
                    SelectItem::new("c", "Gamma"),
                ]
            },
            2,
            |mut st: WidgetLabState, id, _| {
                Box::pin(async move {
                    st.selected = Some(id);
                    st.selected_count += 1;
                    Ok(DialogAction::stay(st))
                })
            },
        ))
        .widget(radio(
            "rad",
            |_: &WidgetLabState, _| {
                vec![
                    SelectItem::new("hall", "Hall"),
                    SelectItem::new("patio", "Patio"),
                ]
            },
            Some(String::from("hall")),
        ))
        .widget(counter("cnt", 1, 4, 2, 2))
        .widget(custom_star),
    )
    .window(
        Window::new(
            "slots",
            |st: &WidgetLabState, _| {
                let slot = st.picked_slot.as_deref().unwrap_or("none");
                RenderedWindow::new(
                    RichText::plain(format!("slot={slot} count={}", st.slot_count)),
                    vec![vec![
                        DialogButton::action("SevenSlots", "seven"),
                        DialogButton::action("Back", "back"),
                    ]],
                )
            },
            |mut st: WidgetLabState, ev, _| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "seven" => {
                            st.slot_count = 7;
                            Ok(DialogAction::stay(st))
                        }
                        "back" => Ok(DialogAction::back(st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .widget(paged_select(
            "tm",
            |st: &WidgetLabState, _| {
                (0..st.slot_count)
                    .map(|idx| {
                        let hour = 17 + idx / 2;
                        let min = if idx % 2 == 0 { "00" } else { "30" };
                        let label = format!("{hour:02}:{min}");
                        SelectItem::new(label.clone(), label)
                    })
                    .collect()
            },
            6,
            2,
            |mut st: WidgetLabState, id, _| {
                Box::pin(async move {
                    st.picked_slot = Some(id);
                    Ok(DialogAction::stay(st))
                })
            },
        )),
    )
    .window(
        Window::new(
            "multi",
            |_st: &WidgetLabState, rctx| {
                let picked = multiselect_values(&rctx.widget_store("multi", "ex")).join(",");
                RenderedWindow::new(RichText::plain(format!("multi=[{picked}]")), vec![])
            },
            |st: WidgetLabState, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
        .widget(multiselect(
            "ex",
            |_: &WidgetLabState, _| {
                vec![
                    SelectItem::new("baby", "High chair"),
                    SelectItem::new("cake", "Birthday cake"),
                    SelectItem::new("win", "Window seat"),
                ]
            },
            1,
            2,
            "summary",
        )),
    )
    .window(Window::new(
        "summary",
        |_st: &WidgetLabState, rctx| {
            let picked = multiselect_values(&rctx.widget_store("multi", "ex")).join(",");
            RenderedWindow::new(
                RichText::plain(format!("SUMMARY=[{picked}]")),
                vec![vec![DialogButton::action("Back", "back")]],
            )
        },
        |st: WidgetLabState, _, _| Box::pin(async move { Ok(DialogAction::back(st)) }),
    ))
    .window(
        Window::new(
            "list",
            |st: &WidgetLabState, _| {
                RenderedWindow::new(
                    RichText::plain(format!("list=[{}]", st.list_events.join(","))),
                    vec![],
                )
            },
            |st: WidgetLabState, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
        .widget(list_group(
            "lg",
            |st: &WidgetLabState, _| {
                if !st.items_available {
                    return Vec::new();
                }
                vec![
                    SelectItem::new("i1", "Item 1"),
                    SelectItem::new("i2", "Item 2"),
                ]
            },
            vec![
                ItemAction::new("open", |it| format!("Open {}", it.label)),
                ItemAction::new("del", |it| format!("Del {}", it.label)),
            ],
            |mut st: WidgetLabState, act, id, _| {
                Box::pin(async move {
                    st.list_events.push(format!("{act}:{id}"));
                    Ok(DialogAction::stay(st))
                })
            },
        )),
    )
    .window(
        Window::new(
            "cal",
            |st: &WidgetLabState, _| {
                let date = st.picked_date.as_deref().unwrap_or("none");
                RenderedWindow::new(RichText::plain(format!("date={date}")), vec![])
            },
            |st: WidgetLabState, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
        .widget(calendar(
            "dt",
            CalendarDate::new(2024, 2, 10).expect("valid"),
            CalendarDate::new(2024, 3, 5).expect("valid"),
            |mut st: WidgetLabState, date, _| {
                Box::pin(async move {
                    st.picked_date = Some(date.to_iso());
                    Ok(DialogAction::stay(st))
                })
            },
        )),
    )
    .initial("main")
    .build()
    .expect("build widget lab")
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end acceptance test exercising all 9 widget kinds"
)]
async fn ac_d5_1_all_nine_widget_kinds_and_boundary_cases() {
    assert!(is_leap_year(2024));
    assert!(!is_leap_year(2025));
    assert!(is_leap_year(2000));
    assert!(!is_leap_year(1900));
    assert!(CalendarDate::parse_iso("2024-02-29").is_some());
    assert!(CalendarDate::parse_iso("2025-02-29").is_none());
    assert!(CalendarDate::parse_iso("2000-02-29").is_some());
    assert!(CalendarDate::parse_iso("1900-02-29").is_none());

    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let lab = build_widget_lab();
    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "lab", &lab).expect("attach lab");

    let sk = "cs:100:1";
    send_cmd(&reg, &api, 100, 1, "en", "lab", "u0").await;
    assert_eq!(
        api.last_message_text(),
        "page=0 sel=none(0) rad=none cnt=2 star=0"
    );
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "● Hall")
    );
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "1/3")
    );

    // 1) Pager clamping (prev at 0, next beyond max).
    let prev_pg = api.find_button_data("‹");
    send_cb(&reg, &api, 100, 1, "en", 500, "cb1", prev_pg).await;
    assert!(api.last_message_text().starts_with("page=0"));
    for i in 0..4 {
        let next_pg = api.find_button_data("›");
        send_cb(&reg, &api, 100, 1, "en", 500, &format!("pgn{i}"), next_pg).await;
    }
    assert!(api.last_message_text().starts_with("page=2"));

    // 2) Select repeat + forged/removed ID ignored.
    let alpha1 = api.find_button_data("Alpha");
    send_cb(&reg, &api, 100, 1, "en", 500, "sel1", alpha1).await;
    let alpha2 = api.find_button_data("Alpha");
    send_cb(&reg, &api, 100, 1, "en", 500, "sel2", alpha2).await;
    assert_eq!(
        api.last_message_text(),
        "page=2 sel=a(2) rad=none cnt=2 star=0"
    );

    let r = cur_rev(&engine, sk, "lab").await;
    let forged_sel = format_callback_data("lab", "main", r, "w:sel:pick", Some("ghost"));
    send_cb(&reg, &api, 100, 1, "en", 500, "sel_bad", forged_sel).await;
    assert!(api.last_message_text().contains("sel=a(2)"));

    // 3) Radio forged ID ignored + valid pick persisted.
    let r = cur_rev(&engine, sk, "lab").await;
    let forged_rad = format_callback_data("lab", "main", r, "w:rad:pick", Some("vip"));
    send_cb(&reg, &api, 100, 1, "en", 500, "rad_bad", forged_rad).await;
    assert!(api.last_message_text().contains("rad=none"));
    let patio = api.find_button_data("Patio");
    send_cb(&reg, &api, 100, 1, "en", 500, "rad1", patio).await;
    assert!(api.last_message_text().contains("rad=patio"));

    // 4) Counter clamping [1..=4] step 2.
    let dec1 = api.find_button_data("−");
    send_cb(&reg, &api, 100, 1, "en", 500, "cd1", dec1).await;
    assert!(api.last_message_text().contains("cnt=1"));
    let dec2 = api.find_button_data("−");
    send_cb(&reg, &api, 100, 1, "en", 500, "cd2", dec2).await;
    assert!(api.last_message_text().contains("cnt=1"));
    for i in 0..3 {
        let inc = api.find_button_data("+");
        send_cb(&reg, &api, 100, 1, "en", 500, &format!("ci{i}"), inc).await;
    }
    assert!(api.last_message_text().contains("cnt=4"));

    // 5) 9th kind: custom KeyboardWidget.
    let star_btn = api.find_button_data("☆ Star");
    send_cb(&reg, &api, 100, 1, "en", 500, "st1", star_btn).await;
    assert!(api.last_message_text().contains("star=1"));
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "★ Starred")
    );

    // Empty lists hide pager and select rows cleanly.
    let toggle = api.find_button_data("ToggleEmpty");
    send_cb(&reg, &api, 100, 1, "en", 500, "emp1", toggle).await;
    assert!(
        !api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "Alpha" || t == "1/3")
    );
    let restore = api.find_button_data("ToggleEmpty");
    send_cb(&reg, &api, 100, 1, "en", 500, "emp2", restore).await;

    // 6) Paged select: 12 restaurant slots paged by 6 + partial final page (7 -> 1 item on p2).
    let go_slots = api.find_button_data("GoSlots");
    send_cb(&reg, &api, 100, 1, "en", 500, "gs", go_slots).await;
    let p1_btns = api.last_markup_buttons();
    assert!(p1_btns.iter().flatten().any(|(t, _)| t == "17:00"));
    assert!(p1_btns.iter().flatten().any(|(t, _)| t == "19:30"));
    assert!(!p1_btns.iter().flatten().any(|(t, _)| t == "20:00"));
    let next_sl = api.find_button_data("›");
    send_cb(&reg, &api, 100, 1, "en", 500, "slp2", next_sl).await;
    let pick_2230 = api.find_button_data("22:30");
    send_cb(&reg, &api, 100, 1, "en", 500, "slpk", pick_2230).await;
    assert!(api.last_message_text().contains("slot=22:30"));
    let seven = api.find_button_data("SevenSlots");
    send_cb(&reg, &api, 100, 1, "en", 500, "sl7", seven).await;
    let partial = api.last_markup_buttons();
    assert!(partial.iter().flatten().any(|(t, _)| t == "20:00"));
    assert!(!partial.iter().flatten().any(|(t, _)| t == "20:30"));

    // 7) Multiselect: min=1, max=2, forged done blocked, 3rd toggle ignored, valid done navigates.
    let back = api.find_button_data("Back");
    send_cb(&reg, &api, 100, 1, "en", 500, "bk1", back).await;
    let go_multi = api.find_button_data("GoMulti");
    send_cb(&reg, &api, 100, 1, "en", 500, "gm", go_multi).await;
    assert!(
        !api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "✓")
    );
    let r = cur_rev(&engine, sk, "lab").await;
    let forged_done = format_callback_data("lab", "multi", r, "w:ex:done", None);
    send_cb(&reg, &api, 100, 1, "en", 500, "md_bad", forged_done).await;
    assert_eq!(api.last_message_text(), "multi=[]");

    for (cid, lbl) in [
        ("m1", "High chair"),
        ("m2", "Birthday cake"),
        ("m3", "Window seat"),
    ] {
        let b = api.find_button_data(lbl);
        send_cb(&reg, &api, 100, 1, "en", 500, cid, b).await;
    }
    assert_eq!(api.last_message_text(), "multi=[baby,cake]");
    let done_btn = api.find_button_data("✓");
    send_cb(&reg, &api, 100, 1, "en", 500, "md_ok", done_btn).await;
    assert_eq!(api.last_message_text(), "SUMMARY=[baby,cake]");

    // 8) List group: valid action fires, forged/removed item ID ignored.
    restart(&reg, &make_ctx(&api, 100, 1, "en", None, None), "lab")
        .await
        .expect("restart for list");
    let lid = cur_live_id(&engine, sk, "lab").await;
    let go_list = api.find_button_data("GoList");
    send_cb(&reg, &api, 100, 1, "en", lid, "gl", go_list).await;
    let del_i2 = api.find_button_data("Del Item 2");
    send_cb(&reg, &api, 100, 1, "en", lid, "lg1", del_i2).await;
    assert_eq!(api.last_message_text(), "list=[del:i2]");
    let r = cur_rev(&engine, sk, "lab").await;
    let forged_lg = format_callback_data("lab", "list", r, "w:lg:del", Some("deleted_id"));
    send_cb(&reg, &api, 100, 1, "en", lid, "lg_bad", forged_lg).await;
    assert_eq!(api.last_message_text(), "list=[del:i2]");

    // 9) Calendar: forged non-leap / out-of-range dates ignored; leap day 2024-02-29 accepted!
    restart(&reg, &make_ctx(&api, 100, 1, "en", None, None), "lab")
        .await
        .expect("restart for cal");
    let lid = cur_live_id(&engine, sk, "lab").await;
    let go_cal = api.find_button_data("GoCal");
    send_cb(&reg, &api, 100, 1, "en", lid, "gc", go_cal).await;
    for (idx, bad_date) in ["2025-02-29", "2024-02-01", "2024-03-06", "bad-date"]
        .iter()
        .enumerate()
    {
        let r = cur_rev(&engine, sk, "lab").await;
        let forged = format_callback_data("lab", "cal", r, "w:dt:day", Some(bad_date));
        send_cb(&reg, &api, 100, 1, "en", lid, &format!("cbad{idx}"), forged).await;
        assert_eq!(api.last_message_text(), "date=none", "rejected {bad_date}");
    }
    let feb29 = api.find_button_data("29");
    send_cb(&reg, &api, 100, 1, "en", lid, "c29", feb29).await;
    assert_eq!(api.last_message_text(), "date=2024-02-29");
}

// ---------------------------------------------------------------------------
// AC-D5.2 & AC-D5.3: Widget store isolation + build/render validation
// ---------------------------------------------------------------------------

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end acceptance test exercising D5.2 isolation and D5.3 validations"
)]
async fn ac_d5_2_and_d5_3_widget_isolation_and_build_render_validation() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    // ---- AC-D5.3: Build-time validations ----
    assert_eq!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("empty", |_| 0_u32)
            .build()
            .err(),
        Some(DialogBuildError::NoWindows)
    );

    let dummy_win = |id: &str| {
        Window::<u32, Client<MockBotApi>, (), String>::new(
            id,
            |_, _| RenderedWindow::new(RichText::plain("ok"), vec![]),
            |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
    };

    for bad in ["bad:id", "bad.id", "bad@id", ""] {
        assert!(matches!(
            Dialog::<u32, Client<MockBotApi>, (), String>::builder(bad, |_| 0_u32)
                .window(dummy_win("w"))
                .initial("w")
                .build(),
            Err(DialogBuildError::ReservedIdCharacter { kind: "dialog", .. })
        ));
        assert!(matches!(
            Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
                .window(dummy_win(bad))
                .initial(bad)
                .build(),
            Err(DialogBuildError::ReservedIdCharacter { kind: "window", .. })
        ));
    }
    assert!(matches!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("w").widget(counter("w:bad", 0, 5, 1, 0)))
            .initial("w")
            .build(),
        Err(DialogBuildError::ReservedIdCharacter { kind: "widget", .. })
    ));

    assert_eq!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("dup"))
            .window(dummy_win("dup"))
            .initial("dup")
            .build()
            .err(),
        Some(DialogBuildError::DuplicateWindowId {
            id: String::from("dup"),
        })
    );
    assert_eq!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(
                dummy_win("w")
                    .widget(counter("c", 0, 5, 1, 0))
                    .widget(counter("c", 0, 5, 1, 0))
            )
            .initial("w")
            .build()
            .err(),
        Some(DialogBuildError::DuplicateWidgetId {
            window: String::from("w"),
            id: String::from("c"),
        })
    );
    assert!(matches!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("w"))
            .initial("missing")
            .build(),
        Err(DialogBuildError::UnknownInitialWindow { .. })
    ));
    assert!(matches!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("w").widget(multiselect("m", |_, _| vec![], 0, 1, "ghost")))
            .initial("w")
            .build(),
        Err(DialogBuildError::UnknownWindowReference { .. })
    ));
    assert!(matches!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("w").widget(multiselect("m", |_, _| vec![], 0, 1, "sub.win")))
            .initial("w")
            .build(),
        Err(DialogBuildError::CrossNamespaceJump { .. })
    ));

    let small_sub = Dialog::<u32, Client<MockBotApi>, (), String>::builder("sub", |_| 0_u32)
        .window(dummy_win("leaf"))
        .initial("leaf")
        .build()
        .expect("sub");
    assert!(matches!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("w"))
            .subdialog(&small_sub, |_, _| 0_u32)
            .subdialog(&small_sub, |_, _| 0_u32)
            .initial("w")
            .build(),
        Err(DialogBuildError::DuplicateSubDialogId { .. })
    ));
    assert!(matches!(
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("ok", |_| 0_u32)
            .window(dummy_win("w"))
            .on_sub_result("w", &small_sub, |st, _, _| Box::pin(async move {
                Ok(DialogAction::stay(st))
            }))
            .initial("w")
            .build(),
        Err(DialogBuildError::UnattachedSubDialog { .. })
    ));

    // Full 2-level nesting path + `@zzz` revision headroom exceeds 64 bytes -> rejected at build!
    let deep_inner =
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("inner_deep", |_| 0_u32)
            .window(dummy_win("very_long_leaf_win").widget(counter("cnt_x", 0, 5, 1, 0)))
            .initial("very_long_leaf_win")
            .build()
            .expect("inner alone fits");
    let deep_outer =
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("outer_deep", |_| 0_u32)
            .window(dummy_win("o"))
            .subdialog(&deep_inner, |_, _| 0_u32)
            .initial("o")
            .build()
            .expect("outer + inner fits");
    let overflow_root =
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("root_dialog_prefix", |_| 0_u32)
            .window(dummy_win("r"))
            .subdialog(&deep_outer, |_, _| 0_u32)
            .initial("r")
            .build();
    assert!(
        matches!(
            overflow_root,
            Err(DialogBuildError::CallbackDataTooLong { .. })
        ),
        "full 2-level nesting budget must be enforced at build time"
    );

    // Render-time dynamic argument overflow (> 64 bytes) reports BOTH window and button!
    let render_err = build_markup(
        "booking",
        "time_slot",
        1,
        &[vec![DialogButton::action_arg(
            "Pick Slot",
            "pick",
            "x".repeat(60),
        )]],
    )
    .expect_err("dynamic arg > 64 bytes must error");
    assert!(matches!(
        render_err,
        RenderError::CallbackDataTooLong {
            ref window,
            ref button,
            bytes,
            ..
        } if window == "time_slot" && button == "Pick Slot" && bytes > 64
    ));

    // ---- AC-D5.2: Widget store isolation across windows, users, and subdialog re-entry ----
    let child_sub = Dialog::<u32, Client<MockBotApi>, (), String>::builder("child", |_| 0_u32)
        .window(
            Window::new(
                "pick",
                |_, rctx| {
                    let s = rctx.widget_store("pick", "same");
                    let val = radio_value(&s).unwrap_or("unset");
                    RenderedWindow::new(
                        RichText::plain(format!("child_rad={val}")),
                        vec![vec![DialogButton::action("FinishChild", "done")]],
                    )
                },
                |st, ev, _| {
                    Box::pin(async move {
                        if ev.action_id == "done" {
                            Ok(DialogAction::done(st))
                        } else {
                            Ok(DialogAction::stay(st))
                        }
                    })
                },
            )
            .widget(radio(
                "same",
                |_, _| {
                    vec![
                        SelectItem::new("c1", "Child1"),
                        SelectItem::new("c2", "Child2"),
                    ]
                },
                None,
            )),
        )
        .initial("pick")
        .build()
        .expect("child sub");

    let parent = Dialog::<u32, Client<MockBotApi>, (), String>::builder("iso", |_| 0_u32)
        .window(
            Window::new(
                "pick",
                |_, rctx| {
                    let s1 = rctx.widget_store("pick", "same");
                    let s2 = rctx.widget_store("other", "same");
                    let w1 = radio_value(&s1).unwrap_or("unset");
                    let w2 = radio_value(&s2).unwrap_or("unset");
                    RenderedWindow::new(
                        RichText::plain(format!("w1={w1} w2={w2}")),
                        vec![vec![
                            DialogButton::action("Other", "other"),
                            DialogButton::action("OpenChild", "sub"),
                        ]],
                    )
                },
                |st, ev, _| {
                    Box::pin(async move {
                        match ev.action_id.as_str() {
                            "other" => Ok(DialogAction::goto("other", st)),
                            "sub" => Ok(DialogAction::start_sub("child", BTreeMap::new(), st)),
                            _ => Ok(DialogAction::stay(st)),
                        }
                    })
                },
            )
            .widget(radio(
                "same",
                |_, _| {
                    vec![
                        SelectItem::new("p1", "Parent1"),
                        SelectItem::new("p2", "Parent2"),
                    ]
                },
                None,
            )),
        )
        .window(
            Window::new(
                "other",
                |_, rctx| {
                    let s1 = rctx.widget_store("pick", "same");
                    let s2 = rctx.widget_store("other", "same");
                    let w1 = radio_value(&s1).unwrap_or("unset");
                    let w2 = radio_value(&s2).unwrap_or("unset");
                    RenderedWindow::new(
                        RichText::plain(format!("other w1={w1} w2={w2}")),
                        vec![vec![DialogButton::action("Back", "back")]],
                    )
                },
                |st, _, _| Box::pin(async move { Ok(DialogAction::back(st)) }),
            )
            .widget(radio(
                "same",
                |_, _| {
                    vec![
                        SelectItem::new("o1", "Other1"),
                        SelectItem::new("o2", "Other2"),
                    ]
                },
                None,
            )),
        )
        .subdialog(&child_sub, |_, _| 0_u32)
        .on_sub_result("pick", &child_sub, |st, _, _| {
            Box::pin(async move { Ok(DialogAction::stay(st)) })
        })
        .initial("pick")
        .build()
        .expect("parent");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "iso", &parent).expect("attach iso");

    send_cmd(&reg, &api, 10, 1, "en", "iso", "u1_0").await;
    let u1_msg = cur_live_id(&engine, "cs:10:1", "iso").await;
    let p1 = api.find_button_data("Parent1");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1p1", p1).await;
    assert_eq!(api.last_message_text(), "w1=p1 w2=unset");

    // Second user instance does NOT share state!
    send_cmd(&reg, &api, 10, 2, "en", "iso", "u2_0").await;
    assert_eq!(api.last_message_text(), "w1=unset w2=unset");

    // User 1 visits `other` -> isolated widget store even with identical widget name `"same"`.
    let _ = refresh(&reg, &make_ctx(&api, 10, 1, "en", None, None), "iso")
        .await
        .expect("refresh u1");
    let other = api.find_button_data("Other");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1o", other).await;
    let o2 = api.find_button_data("Other2");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1o2", o2).await;
    assert_eq!(api.last_message_text(), "other w1=p1 w2=o2");

    // Back -> enter child -> pick Child2 -> finish -> re-enter child: Child2 MUST be cleared!
    let bk = api.find_button_data("Back");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1b", bk).await;
    let sub1 = api.find_button_data("OpenChild");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1s1", sub1).await;
    assert_eq!(api.last_message_text(), "child_rad=unset");
    let c2 = api.find_button_data("Child2");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1c2", c2).await;
    assert_eq!(api.last_message_text(), "child_rad=c2");
    let fin = api.find_button_data("FinishChild");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1fin", fin).await;
    assert_eq!(api.last_message_text(), "w1=p1 w2=o2");
    let sub2 = api.find_button_data("OpenChild");
    send_cb(&reg, &api, 10, 1, "en", u1_msg, "u1s2", sub2).await;
    assert_eq!(api.last_message_text(), "child_rad=unset");
}

// ---------------------------------------------------------------------------
// AC-D5.4 & AC-D5.5: 2-level nested subdialogs, restart recovery, chaining,
// locale switching, missing handler, and toast suppression
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct InnerState {
    code: String,
    step2_note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct OuterState {
    city: String,
    postal: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RootState {
    address_summary: Option<String>,
    chain_summary: Option<String>,
    outer_result_calls: usize,
}

#[expect(
    clippy::too_many_lines,
    reason = "shared nested 2-level subdialog fixture for D5.4 and D5.5 tests"
)]
fn build_nested_dialogs(
    inner_result_counter: &Arc<AtomicUsize>,
    outer_result_counter: &Arc<AtomicUsize>,
) -> Dialog<RootState, Client<MockBotApi>, (), String> {
    let inner = Dialog::<InnerState, Client<MockBotApi>, (), String>::builder("in", |_| {
        InnerState::default()
    })
    .window(
        Window::new(
            "p1",
            |st: &InnerState, rctx| {
                let s = rctx.widget_store("p1", "z");
                let rad = radio_value(&s).unwrap_or("none");
                RenderedWindow::new(
                    RichText::plain(format!(
                        "INNER_P1({}): code={} z={rad}",
                        rctx.locale(),
                        st.code
                    )),
                    vec![vec![
                        DialogButton::action("NextInner", "next"),
                        DialogButton::action("BackInner", "back"),
                    ]],
                )
            },
            |mut st: InnerState, ev, ctx| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "next" => {
                            let s = ctx.widget_store("p1", "z");
                            let picked = radio_value(&s).unwrap_or("00000").to_owned();
                            st.code = picked;
                            Ok(DialogAction::goto("p2", st))
                        }
                        "back" => Ok(DialogAction::back(st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .widget(radio(
            "z",
            |_: &InnerState, locale| {
                if locale == "ru" {
                    vec![
                        SelectItem::new("101000", "Москва"),
                        SelectItem::new("190000", "СПб"),
                    ]
                } else {
                    vec![
                        SelectItem::new("101000", "Moscow"),
                        SelectItem::new("190000", "SPb"),
                    ]
                }
            },
            None,
        )),
    )
    .window(
        Window::new(
            "p2",
            |st: &InnerState, rctx| {
                RenderedWindow::new(
                    RichText::plain(format!(
                        "INNER_P2({}): code={} note={}",
                        rctx.locale(),
                        st.code,
                        st.step2_note
                    )),
                    vec![vec![
                        DialogButton::action("BackToP1", "back"),
                        DialogButton::action("FinishInner", "done"),
                    ]],
                )
            },
            |st: InnerState, ev, ctx| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "back" => Ok(DialogAction::back(st)),
                        "done" => {
                            let _ = toast(ctx, "INNER_TOAST").await;
                            Ok(DialogAction::done(st))
                        }
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .on_text(|mut st: InnerState, text, _| {
            Box::pin(async move {
                st.step2_note = text;
                Ok(DialogAction::stay(st))
            })
        }),
    )
    .initial("p1")
    .build()
    .expect("inner");

    let inner_cnt = Arc::clone(inner_result_counter);
    let outer =
        Dialog::<OuterState, Client<MockBotApi>, (), String>::builder("out", |_| OuterState {
            city: String::from("DefaultCity"),
            postal: None,
        })
        .window(Window::new(
            "o1",
            |st: &OuterState, rctx| {
                let postal = st.postal.as_deref().unwrap_or("none");
                RenderedWindow::new(
                    RichText::plain(format!(
                        "OUTER({}): city={} postal={postal}",
                        rctx.locale(),
                        st.city,
                    )),
                    vec![vec![
                        DialogButton::action("OpenInner", "open_in"),
                        DialogButton::action("BackOuter", "back"),
                        DialogButton::action("FinishOuter", "done"),
                    ]],
                )
            },
            |st: OuterState, ev, _| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "open_in" => Ok(DialogAction::start_sub("in", BTreeMap::new(), st)),
                        "back" => Ok(DialogAction::back(st)),
                        "done" => Ok(DialogAction::done(st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        ))
        .subdialog(&inner, |_, _| InnerState::default())
        .on_sub_result("o1", &inner, move |mut parent, res, _| {
            let inner_cnt = Arc::clone(&inner_cnt);
            Box::pin(async move {
                inner_cnt.fetch_add(1, Ordering::Relaxed);
                parent.postal = Some(format!("{}:{}", res.code, res.step2_note));
                Ok(DialogAction::stay(parent))
            })
        })
        .initial("o1")
        .build()
        .expect("outer");

    let chain_sub = Dialog::<String, Client<MockBotApi>, (), String>::builder("nxt", |_| {
        String::from("chained_ok")
    })
    .window(Window::new(
        "c1",
        |st: &String, _| {
            RenderedWindow::new(
                RichText::plain(format!("CHAIN_SUB: {st}")),
                vec![vec![DialogButton::action("DoneChain", "done")]],
            )
        },
        |st: String, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
    ))
    .initial("c1")
    .build()
    .expect("chain_sub");

    let silent_sub = Dialog::<String, Client<MockBotApi>, (), String>::builder("sil", |_| {
        String::from("ignored")
    })
    .window(Window::new(
        "s1",
        |_, _| {
            RenderedWindow::new(
                RichText::plain("SILENT_SUB"),
                vec![vec![DialogButton::action("DoneSilent", "done")]],
            )
        },
        |st: String, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
    ))
    .initial("s1")
    .build()
    .expect("silent_sub");

    let outer_cnt = Arc::clone(outer_result_counter);
    Dialog::<RootState, Client<MockBotApi>, (), String>::builder("root", |_| RootState::default())
        .ttl_ms(60_000)
        .labels(|ctx| {
            if ctx.locale == "ru" {
                Labels {
                    done: String::from("Готово"),
                    stale: String::from("Кнопка устарела"),
                    ..Labels::default_labels()
                }
            } else {
                Labels::default_labels()
            }
        })
        .window(Window::new(
            "home",
            |st: &RootState, rctx| {
                let addr = st.address_summary.as_deref().unwrap_or("none");
                let chain = st.chain_summary.as_deref().unwrap_or("none");
                RenderedWindow::new(
                    RichText::plain(format!(
                        "ROOT({}): addr={addr} chain={chain} calls={} done_lbl={}",
                        rctx.locale(),
                        st.outer_result_calls,
                        rctx.labels().done
                    )),
                    vec![vec![
                        DialogButton::action("StartOuter", "open_out"),
                        DialogButton::action("StartOuterChain", "open_chain"),
                        DialogButton::action("StartSilent", "open_sil"),
                        DialogButton::action("IllegalJump", "bad_jump"),
                    ]],
                )
            },
            |st: RootState, ev, _| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "open_out" => Ok(DialogAction::start_sub("out", BTreeMap::new(), st)),
                        "open_chain" => {
                            let mut args = BTreeMap::new();
                            args.insert(String::from("chain"), String::from("1"));
                            Ok(DialogAction::start_sub("out", args, st))
                        }
                        "open_sil" => Ok(DialogAction::start_sub("sil", BTreeMap::new(), st)),
                        "bad_jump" => Ok(DialogAction::goto("out.o1", st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        ))
        .subdialog(&outer, |_, args| OuterState {
            city: if args.contains_key("chain") {
                String::from("CHAIN_TRIGGER")
            } else {
                String::from("Moscow")
            },
            postal: None,
        })
        .subdialog(&chain_sub, |_, _| String::from("chained_ok"))
        .subdialog(&silent_sub, |_, _| String::from("ignored"))
        .on_sub_result("home", &outer, move |mut root, res, _| {
            let outer_cnt = Arc::clone(&outer_cnt);
            Box::pin(async move {
                outer_cnt.fetch_add(1, Ordering::Relaxed);
                root.outer_result_calls += 1;
                root.address_summary = Some(format!(
                    "{} / {}",
                    res.city,
                    res.postal.as_deref().unwrap_or("none")
                ));
                if res.city == "CHAIN_TRIGGER" {
                    Ok(DialogAction::start_sub("nxt", BTreeMap::new(), root))
                } else {
                    Ok(DialogAction::stay(root))
                }
            })
        })
        .on_sub_result("home", &chain_sub, |mut root, res, _| {
            Box::pin(async move {
                root.chain_summary = Some(res);
                Ok(DialogAction::stay(root))
            })
        })
        .initial("home")
        .build()
        .expect("root dialog")
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end acceptance test for 2-level nested subdialogs and restart recovery"
)]
async fn ac_d5_4_and_d5_5_two_level_nesting_restart_chaining_locale_and_toast() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(10_000);
    let shared_kv = MemoryStore::new(clock.clone());
    let inner_cnt = Arc::new(AtomicUsize::new(0));
    let outer_cnt = Arc::new(AtomicUsize::new(0));

    let sk = "cs:200:7";
    let root_msg_id: i64;

    // ---- Phase 1: Start root -> cross-ns guard -> cancel tests -> enter level 2 ----
    {
        let engine = Arc::new(FlowEngine::new(
            KvFlowStore::new(shared_kv.clone()),
            clock.clone(),
        ));
        let dialog = build_nested_dialogs(&inner_cnt, &outer_cnt);
        let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
        attach(&mut reg, &dialog).expect("attach root");

        start(&reg, &make_ctx(&api, 200, 7, "en", None, None), "root")
            .await
            .expect("start root");
        root_msg_id = cur_live_id(&engine, sk, "root").await;

        // Cross-namespace runtime jump `Goto("out.o1")` is blocked safely (`AC-D5.4`).
        let bad_jump = api.find_button_data("IllegalJump");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "j1", bad_jump).await;
        assert_eq!(
            load_raw_json(&engine, sk, "root").await.expect("r")["step"],
            "home"
        );

        // Enter `outer` -> enter `inner` -> `Back` cancels ONLY top level without calling `on_sub_result`!
        let open_out = api.find_button_data("StartOuter");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "o1", open_out).await;
        assert!(api.last_message_text().starts_with("OUTER(en):"));

        let open_in = api.find_button_data("OpenInner");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "i1", open_in).await;
        assert!(api.last_message_text().starts_with("INNER_P1(en):"));

        let back_in = api.find_button_data("BackInner");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "bi1", back_in).await;
        assert!(api.last_message_text().starts_with("OUTER(en):"));
        assert_eq!(inner_cnt.load(Ordering::Relaxed), 0);

        let back_out = api.find_button_data("BackOuter");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "bo1", back_out).await;
        assert!(api.last_message_text().starts_with("ROOT(en):"));
        assert_eq!(outer_cnt.load(Ordering::Relaxed), 0);

        // Re-enter `outer -> inner`, pick "SPb", switch locale live `en` -> `ru`, advance to `p2`, enter text!
        let open_out2 = api.find_button_data("StartOuter");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "o2", open_out2).await;
        let open_in2 = api.find_button_data("OpenInner");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "i2", open_in2).await;
        let spb = api.find_button_data("SPb");
        send_cb(&reg, &api, 200, 7, "en", root_msg_id, "zspb", spb).await;
        assert!(api.last_message_text().contains("z=190000"));

        let _ = refresh(&reg, &make_ctx(&api, 200, 7, "ru", None, None), "root")
            .await
            .expect("refresh ru");
        assert!(api.last_message_text().contains("INNER_P1(ru):"));
        assert!(api.last_message_text().contains("z=190000"));
        assert!(
            api.last_markup_buttons()
                .iter()
                .flatten()
                .any(|(t, _)| t == "● СПб")
        );

        let next_in = api.find_button_data("NextInner");
        send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "np2", next_in).await;
        send_txt(&reg, &api, 200, 7, "ru", "txt1", "apt 42").await;
        assert!(
            api.last_message_text()
                .contains("INNER_P2(ru): code=190000 note=apt 42")
        );
        assert_eq!(cur_live_id(&engine, sk, "root").await, root_msg_id);
    }

    // ---- Phase 2: Simulated process restart while parked at level 2 (`out.in.p2`)! ----
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(shared_kv.clone()),
        clock.clone(),
    ));
    let dialog = build_nested_dialogs(&inner_cnt, &outer_cnt);
    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &dialog).expect("re-attach root");

    let back_p1 = api.find_button_data("BackToP1");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "bp1", back_p1).await;
    assert!(api.last_message_text().contains("INNER_P1(ru):"));
    let next_again = api.find_button_data("NextInner");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "np2_2", next_again).await;

    // Finish `inner` -> toast suppresses duplicate P6 callback answer!
    let finish_in = api.find_button_data("FinishInner");
    api.clear_calls();
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "fin_in", finish_in).await;
    let answers: Vec<Option<String>> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .map(|c| {
            c.body
                .get("text")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .collect();
    assert_eq!(answers, vec![Some(String::from("INNER_TOAST"))]);
    assert_eq!(inner_cnt.load(Ordering::Relaxed), 1);
    assert_eq!(
        api.last_message_text(),
        "OUTER(ru): city=Moscow postal=190000:apt 42"
    );

    // Finish `outer` -> delivers typed result to `(home, outer)` on `root`, same single live message!
    let finish_out = api.find_button_data("FinishOuter");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "fin_out", finish_out).await;
    assert_eq!(outer_cnt.load(Ordering::Relaxed), 1);
    assert!(
        api.last_message_text()
            .contains("ROOT(ru): addr=Moscow / 190000:apt 42")
    );
    assert!(api.last_message_text().contains("done_lbl=Готово"));
    assert_eq!(cur_live_id(&engine, sk, "root").await, root_msg_id);

    // Localized stale-button click in `ru`.
    let stale_ru = format_callback_data("root", "home", 1, "open_out", None);
    api.clear_calls();
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "stale_ru", stale_ru).await;
    let stale_answers: Vec<Option<String>> = api
        .calls()
        .into_iter()
        .filter(|c| c.method == "answerCallbackQuery")
        .map(|c| {
            c.body
                .get("text")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .collect();
    assert_eq!(stale_answers, vec![Some(String::from("Кнопка устарела"))]);

    // Chaining next subdialog (`outer -> nxt`) directly from `on_sub_result` (`AC-D5.5`).
    let _ = refresh(&reg, &make_ctx(&api, 200, 7, "ru", None, None), "root")
        .await
        .expect("refresh home");
    let open_chain = api.find_button_data("StartOuterChain");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "oc1", open_chain).await;
    let fin_chain_out = api.find_button_data("FinishOuter");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "oc2", fin_chain_out).await;
    assert_eq!(api.last_message_text(), "CHAIN_SUB: chained_ok");
    let fin_chain_nxt = api.find_button_data("DoneChain");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "oc3", fin_chain_nxt).await;
    assert!(api.last_message_text().contains("chain=chained_ok"));

    // Return without registered `on_sub_result` (`silent_sub`) gracefully re-renders parent.
    let open_sil = api.find_button_data("StartSilent");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "os1", open_sil).await;
    assert_eq!(api.last_message_text(), "SILENT_SUB");
    let fin_sil = api.find_button_data("DoneSilent");
    send_cb(&reg, &api, 200, 7, "ru", root_msg_id, "os2", fin_sil).await;
    assert!(api.last_message_text().starts_with("ROOT(ru):"));

    // Parent TTL (`60_000 ms`) expires dialog even while parked at level 2!
    let open_out3 = api.find_button_data("StartOuter");
    send_cb(&reg, &api, 200, 7, "en", root_msg_id, "t1", open_out3).await;
    let open_in3 = api.find_button_data("OpenInner");
    send_cb(&reg, &api, 200, 7, "en", root_msg_id, "t2", open_in3).await;
    let next_before_ttl = api.find_button_data("NextInner");

    clock.set(70_001);
    send_cb(&reg, &api, 200, 7, "en", root_msg_id, "t3", next_before_ttl).await;
    assert!(
        load_raw_json(&engine, sk, "root").await.is_none(),
        "parent TTL must expire dialog even while parked at nesting level 2"
    );
}

// ---------------------------------------------------------------------------
// Wave 2B widget & validation hardening tests
// ---------------------------------------------------------------------------

fn build_scoped_sub_dialog() -> Dialog<u32, Client<MockBotApi>, (), String> {
    Dialog::<u32, Client<MockBotApi>, (), String>::builder("sub", |_| 0_u32)
        .window(
            Window::new(
                "pick",
                |_, rctx| {
                    let store = rctx.widget_store("pick", "r");
                    let v = radio_value(&store).unwrap_or("none");
                    RenderedWindow::new(
                        RichText::plain(format!("sub_r={v}")),
                        vec![vec![
                            DialogButton::action("ResetSub", "reset_sub"),
                            DialogButton::action("DoneSub", "done"),
                        ]],
                    )
                },
                |st, ev, ctx| {
                    Box::pin(async move {
                        match ev.action_id.as_str() {
                            "reset_sub" => {
                                ctx.reset_widget_store("pick", "r");
                                assert_eq!(radio_value(&ctx.widget_store("pick", "r")), None);
                                Ok(DialogAction::stay(st))
                            }
                            "done" => Ok(DialogAction::done(st)),
                            _ => Ok(DialogAction::stay(st)),
                        }
                    })
                },
            )
            .widget(radio(
                "r",
                |_, _| vec![SelectItem::new("s1", "Sub1"), SelectItem::new("s2", "Sub2")],
                None,
            )),
        )
        .initial("pick")
        .build()
        .expect("sub")
}

fn build_scoped_reset_dialog() -> Dialog<u32, Client<MockBotApi>, (), String> {
    let sub = build_scoped_sub_dialog();
    Dialog::<u32, Client<MockBotApi>, (), String>::builder("scoped", |_| 0_u32)
        .window(
            Window::new(
                "pick",
                |_, rctx| {
                    let r_store = rctx.widget_store("pick", "r");
                    let r = radio_value(&r_store).unwrap_or("none");
                    let c = counter_value(&rctx.widget_store("pick", "c"), 1);
                    let pg = current_page(&rctx.widget_store("pick", "pg"));
                    RenderedWindow::new(
                        RichText::plain(format!("r={r} c={c} pg={pg}")),
                        vec![vec![
                            DialogButton::action("Restore", "restore"),
                            DialogButton::action("ResetR", "reset_r"),
                            DialogButton::action("ResetWin", "reset_win"),
                            DialogButton::action("OpenSub", "open_sub"),
                        ]],
                    )
                },
                |st, ev, ctx| {
                    Box::pin(async move {
                        match ev.action_id.as_str() {
                            "restore" => {
                                ctx.set_widget_store(
                                    "pick",
                                    "r",
                                    WidgetStore::new().set("value", "p2"),
                                );
                                ctx.set_widget_store(
                                    "pick",
                                    "c",
                                    WidgetStore::new().set("count", "5"),
                                );
                                assert_eq!(radio_value(&ctx.widget_store("pick", "r")), Some("p2"));
                                Ok(DialogAction::stay(st))
                            }
                            "reset_r" => {
                                ctx.reset_widget_store("pick", "r");
                                Ok(DialogAction::stay(st))
                            }
                            "reset_win" => {
                                ctx.reset_window_widgets("pick");
                                Ok(DialogAction::stay(st))
                            }
                            "open_sub" => Ok(DialogAction::start_sub("sub", BTreeMap::new(), st)),
                            _ => Ok(DialogAction::stay(st)),
                        }
                    })
                },
            )
            .widget(radio(
                "r",
                |_, _| vec![SelectItem::new("p1", "P1"), SelectItem::new("p2", "P2")],
                None,
            ))
            .widget(counter("c", 1, 10, 1, 1))
            .widget(pager_with_initial("pg", 2, 1, |_| 6)),
        )
        .subdialog(&sub, |_, _| 0_u32)
        .initial("pick")
        .build()
        .expect("parent")
}

#[tokio::test]
async fn scoped_widget_reset_restore_and_initial_value_builders() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    let parent = build_scoped_reset_dialog();
    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "scoped", &parent).expect("attach");
    send_cmd(&reg, &api, 11, 1, "en", "scoped", "u0").await;
    // `pager_with_initial(..., initial_page = 1)` renders page 2/3 before any clicks!
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "2/3")
    );

    let mid = cur_live_id(&engine, "cs:11:1", "scoped").await;
    let restore = api.find_button_data("Restore");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb1", restore).await;
    assert_eq!(api.last_message_text(), "r=p2 c=5 pg=0");

    // Enter subdialog, pick Sub1, reset subdialog's `pick:r`, return -> parent's `pick:r` stays `p2`!
    let open_sub = api.find_button_data("OpenSub");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb2", open_sub).await;
    let sub1 = api.find_button_data("Sub1");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb3", sub1).await;
    assert_eq!(api.last_message_text(), "sub_r=s1");
    let reset_sub = api.find_button_data("ResetSub");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb4", reset_sub).await;
    assert_eq!(api.last_message_text(), "sub_r=none");
    let done_sub = api.find_button_data("DoneSub");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb5", done_sub).await;
    assert_eq!(api.last_message_text(), "r=p2 c=5 pg=0");

    // Reset only `r` on parent (`c` stays 5), then reset whole window (`c` resets to 1).
    let reset_r = api.find_button_data("ResetR");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb6", reset_r).await;
    assert_eq!(api.last_message_text(), "r=none c=5 pg=0");
    let reset_win = api.find_button_data("ResetWin");
    send_cb(&reg, &api, 11, 1, "en", mid, "cb7", reset_win).await;
    assert_eq!(api.last_message_text(), "r=none c=1 pg=0");
}

fn build_multiselect_cleanup_dialog() -> Dialog<bool, Client<MockBotApi>, (), String> {
    Dialog::<bool, Client<MockBotApi>, (), String>::builder("ms_clean", |_| true)
        .window(
            Window::new(
                "pick",
                |has_cake: &bool, rctx| {
                    let vals = multiselect_values(&rctx.widget_store("pick", "ex")).join(",");
                    RenderedWindow::new(
                        RichText::plain(format!("cake={has_cake} raw=[{vals}]")),
                        vec![vec![DialogButton::action("DropCake", "drop")]],
                    )
                },
                |_st, ev, _| {
                    Box::pin(async move { Ok(DialogAction::stay(ev.action_id != "drop")) })
                },
            )
            .widget(multiselect_with_initial(
                "ex",
                |has_cake: &bool, _| {
                    let mut items = vec![
                        SelectItem::new("baby", "Baby"),
                        SelectItem::new("win", "Win"),
                    ];
                    if *has_cake {
                        items.insert(1, SelectItem::new("cake", "Cake"));
                    }
                    items
                },
                1,
                2,
                vec![String::from("baby")],
                "done_win",
            )),
        )
        .window(Window::new(
            "done_win",
            |_, rctx| {
                let vals = multiselect_values(&rctx.widget_store("pick", "ex")).join(",");
                RenderedWindow::new(RichText::plain(format!("SUBMITTED=[{vals}]")), vec![])
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        ))
        .initial("pick")
        .build()
        .expect("ms_clean")
}

#[tokio::test]
async fn multiselect_removed_item_cleanup_and_initial_selection() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));

    let dlg = build_multiselect_cleanup_dialog();
    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "ms", &dlg).expect("attach");
    send_cmd(&reg, &api, 22, 1, "en", "ms", "u0").await;
    let mid = cur_live_id(&engine, "cs:22:1", "ms_clean").await;

    // Initial selection `"baby"` is checked and shows `✓` immediately.
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "☑ Baby")
    );
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "✓")
    );

    // Select `"cake"` (`["baby", "cake"]`), drop `"cake"` from catalog, press `✓` -> ONLY `["baby"]` submitted!
    let cake_btn = api.find_button_data("Cake");
    send_cb(&reg, &api, 22, 1, "en", mid, "c1", cake_btn).await;
    let drop_btn = api.find_button_data("DropCake");
    send_cb(&reg, &api, 22, 1, "en", mid, "c2", drop_btn).await;
    let done_btn = api.find_button_data("✓");
    send_cb(&reg, &api, 22, 1, "en", mid, "c3", done_btn).await;
    assert_eq!(api.last_message_text(), "SUBMITTED=[baby]");

    // Restart, select `["baby", "cake"]`, drop `"cake"`, toggle `"win"` -> must NOT be blocked by max=2!
    restart(&reg, &make_ctx(&api, 22, 1, "en", None, None), "ms_clean")
        .await
        .expect("restart");
    let mid2 = cur_live_id(&engine, "cs:22:1", "ms_clean").await;
    let cake_btn2 = api.find_button_data("Cake");
    send_cb(&reg, &api, 22, 1, "en", mid2, "c4", cake_btn2).await;
    let drop_btn2 = api.find_button_data("DropCake");
    send_cb(&reg, &api, 22, 1, "en", mid2, "c5", drop_btn2).await;
    let win_btn = api.find_button_data("Win");
    send_cb(&reg, &api, 22, 1, "en", mid2, "c6", win_btn).await;
    assert_eq!(api.last_message_text(), "cake=false raw=[baby,win]");
}

#[tokio::test]
async fn unchanged_and_forged_widget_clicks_do_zero_reloads_edits_or_rev_bumps() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let loader_calls = Arc::new(AtomicUsize::new(0));
    let loader_calls_w = Arc::clone(&loader_calls);

    let dlg = Dialog::<u32, Client<MockBotApi>, (), String>::builder("quiet", |_| 0_u32)
        .window(
            Window::with_data(
                "w",
                move |_, _| {
                    let loader_calls_w = Arc::clone(&loader_calls_w);
                    Box::pin(async move {
                        loader_calls_w.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                },
                |_, (), _| RenderedWindow::new(RichText::plain("quiet"), vec![]),
                |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
            )
            .widget(pager("pg", 2, |_| 4))
            .widget(counter("cnt", 1, 5, i64::MIN, 1))
            .widget(paged_select_with_initial(
                "ps",
                |_, _| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")],
                1,
                1,
                1,
                |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
            )),
        )
        .initial("w")
        .build()
        .expect("quiet");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "quiet", &dlg).expect("attach");
    send_cmd(&reg, &api, 33, 1, "en", "quiet", "u0").await;
    assert_eq!(loader_calls.load(Ordering::SeqCst), 1);

    // Counter inert value display has NO `callback_data` (`DialogButton::Noop`).
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, cb)| t == "1" && cb.is_none())
    );
    // `paged_select_with_initial(..., initial_page = 1)` renders item `B` on page 2/2.
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, _)| t == "B")
    );

    let mid = cur_live_id(&engine, "cs:33:1", "quiet").await;
    let rev_before = cur_rev(&engine, "cs:33:1", "quiet").await;
    let inc = api.find_button_data("+");

    // Clamped pager prev + clamped counter dec + forged paged_select item => 0 reloads, 0 edits, same rev!
    for (idx, data) in [
        api.find_button_data("‹"),
        api.find_button_data("−"),
        format_callback_data("quiet", "w", rev_before, "w:ps:pick", Some("ghost")),
    ]
    .into_iter()
    .enumerate()
    {
        api.clear_calls();
        send_cb(&reg, &api, 33, 1, "en", mid, &format!("noop_{idx}"), data).await;
        assert_eq!(loader_calls.load(Ordering::SeqCst), 1);
        assert_eq!(cur_rev(&engine, "cs:33:1", "quiet").await, rev_before);
        let methods: Vec<&str> = api.calls().iter().map(|c| c.method).collect();
        assert_eq!(methods, vec!["answerCallbackQuery"]);
    }

    // Counter with `i64::MIN` step saturates cleanly without panicking (`1 -> 5` on inc).
    send_cb(&reg, &api, 33, 1, "en", mid, "inc_min", inc).await;
    assert!(
        api.last_markup_buttons()
            .iter()
            .flatten()
            .any(|(t, cb)| t == "5" && cb.is_none())
    );
}

#[test]
fn strict_calendar_parse_extreme_years_and_calendar_noop_buttons() {
    assert_eq!(
        CalendarDate::parse_iso("2024-02-29"),
        CalendarDate::new(2024, 2, 29)
    );
    for bad in [
        "+2024-02-29",
        "+202-02-29",
        "2024-+2-29",
        "2024-2-9",
        "2024-02-9",
        "2024-2-09",
        "-2024-01-01",
        "2024-02-29 ",
        "2024/02/29",
    ] {
        assert_eq!(CalendarDate::parse_iso(bad), None, "must reject `{bad}`");
    }

    // Extreme years use `i64` arithmetic without overflowing `i32`.
    assert!(weekday_index(i32::MAX, 12, 31) < 7);
    assert!(weekday_index(i32::MIN + 1, 1, 1) < 7);
    assert!(weekday_index(200_000_000, 2, 28) < 7);

    // Calendar header title, weekday cells, and blank padding render as `DialogButton::Noop`.
    let cal_w = calendar::<u32, Client<MockBotApi>, (), String, _>(
        "cal",
        CalendarDate::new(2024, 2, 10).expect("from"),
        CalendarDate::new(2024, 2, 20).expect("to"),
        |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
    );
    let labels = Labels::default_labels();
    let store = WidgetStore::new();
    let rows = (cal_w.render)(&WidgetRenderCtx {
        state: &0_u32,
        store: &store,
        labels: &labels,
        locale: "en",
    });
    assert!(matches!(rows[0][1], DialogButton::Noop { .. }));
    assert!(
        rows[1]
            .iter()
            .all(|b| matches!(b, DialogButton::Noop { .. }))
    );
    assert!(matches!(rows[2][0], DialogButton::Noop { .. }));
}

#[test]
fn build_time_calendar_budget_list_group_and_duplicate_hooks() {
    let dummy_win = |id: &str| {
        Window::<u32, Client<MockBotApi>, (), String>::new(
            id,
            |_, _| RenderedWindow::new(RichText::plain("ok"), vec![]),
            |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
    };

    // Calendar build-time budget accounts for `:0000-00-00` (65 bytes > 64).
    let cal_overflow =
        Dialog::<u32, Client<MockBotApi>, (), String>::builder("d_twenty_chars_12345", |_| 0_u32)
            .window(dummy_win("w_fifteen_12345").widget(calendar(
                "cal",
                CalendarDate::new(2024, 1, 1).expect("from"),
                CalendarDate::new(2024, 1, 31).expect("to"),
                |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
            )))
            .initial("w_fifteen_12345")
            .build();
    assert!(matches!(
        cal_overflow,
        Err(DialogBuildError::CallbackDataTooLong { bytes: 65, .. })
    ));

    // `list_group` rejects `:`, `@`, empty, and duplicate `ItemAction.id` at build time.
    for bad_act in ["bad:act", "bad@act", ""] {
        let res = Dialog::<u32, Client<MockBotApi>, (), String>::builder("lg_bad", |_| 0_u32)
            .window(dummy_win("w").widget(list_group(
                "lg",
                |_, _| vec![],
                vec![ItemAction::new(bad_act, |_| String::from("X"))],
                |st, _, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
            )))
            .initial("w")
            .build();
        assert!(matches!(
            res,
            Err(DialogBuildError::ReservedIdCharacter {
                kind: "widget_action",
                ..
            })
        ));
    }
    let dup_lg = Dialog::<u32, Client<MockBotApi>, (), String>::builder("lg_dup", |_| 0_u32)
        .window(dummy_win("w").widget(list_group(
            "lg",
            |_, _| vec![],
            vec![
                ItemAction::new("open", |_| String::from("Open 1")),
                ItemAction::new("open", |_| String::from("Open 2")),
            ],
            |st, _, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )))
        .initial("w")
        .build();
    assert!(matches!(
        dup_lg,
        Err(DialogBuildError::DuplicateWidgetActionId { ref action, .. }) if action == "open"
    ));

    // Duplicate `(window_id, sub_id)` in `on_sub_result` is rejected at build time.
    let sub = Dialog::<u32, Client<MockBotApi>, (), String>::builder("s", |_| 0_u32)
        .window(dummy_win("a"))
        .initial("a")
        .build()
        .expect("sub");
    let dup_hook = Dialog::<u32, Client<MockBotApi>, (), String>::builder("p", |_| 0_u32)
        .window(dummy_win("w"))
        .subdialog(&sub, |_, _| 0_u32)
        .on_sub_result("w", &sub, |st, _, _| {
            Box::pin(async move { Ok(DialogAction::stay(st)) })
        })
        .on_sub_result("w", &sub, |st, _, _| {
            Box::pin(async move { Ok(DialogAction::stay(st)) })
        })
        .initial("w")
        .build();
    assert!(matches!(
        dup_hook,
        Err(DialogBuildError::DuplicateSubResultHandler {
            ref window,
            ref sub,
        }) if window == "w" && sub == "s"
    ));
}

#[test]
fn render_time_button_namespace_guards() {
    // Window buttons cannot forge `w`, `w:*`, `:`, or `@`; widget buttons must match `w:<id>:<cmd>`.
    for bad_win_act in ["", "w", "w:cnt:inc", "a:b", "a@b"] {
        assert!(matches!(
            build_markup("d", "w", 1, &[vec![DialogButton::action("X", bad_win_act)]]),
            Err(RenderError::InvalidButton { .. })
        ));
    }
    let scope = CallbackScope::new("d", "w", 1);
    for bad_w_act in [
        "",
        "plain",
        "w:",
        "w::cmd",
        "w:id:",
        "w:id:a:b",
        "w:i@d:cmd",
    ] {
        assert!(matches!(
            build_markup_with_widgets(scope, &[], &[vec![DialogButton::action("X", bad_w_act)]]),
            Err(RenderError::InvalidButton { .. })
        ));
    }
    assert!(
        build_markup_with_widgets(scope, &[], &[vec![DialogButton::action("OK", "w:cnt:inc")]])
            .is_ok()
    );
}

#[tokio::test]
async fn runtime_callback_data_too_long_surfaces_error_and_prevents_soft_lock() {
    let api = MockBotApi::new();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let overflow_win = || {
        Window::<u32, Client<MockBotApi>, (), String>::new(
            "overflow_win",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("bad"),
                    vec![vec![DialogButton::action_arg(
                        "Oversized Btn",
                        "pick",
                        "x".repeat(60),
                    )]],
                )
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
    };

    let bad_start = Dialog::<u32, Client<MockBotApi>, (), String>::builder("bad_rt", |_| 0_u32)
        .window(overflow_win())
        .initial("overflow_win")
        .build()
        .expect("builds statically");
    let bad_goto = Dialog::<u32, Client<MockBotApi>, (), String>::builder("bad_go", |_| 0_u32)
        .window(Window::new(
            "home",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("home"),
                    vec![vec![DialogButton::action("GoBad", "go_bad")]],
                )
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::goto("overflow_win", st)) }),
        ))
        .window(overflow_win())
        .initial("home")
        .build()
        .expect("builds statically");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach(&mut reg, &bad_start).expect("attach bad_start");
    attach(&mut reg, &bad_goto).expect("attach bad_goto");

    let ctx_s = make_ctx(&api, 44, 1, "en", None, None);
    let err = start(&reg, &ctx_s, "bad_rt")
        .await
        .expect_err("oversized dynamic button must error on start");
    let msg = err.to_string();
    assert!(msg.contains("overflow_win") && msg.contains("Oversized Btn"));
    assert!(load_raw_json(&engine, "cs:44:1", "bad_rt").await.is_none());

    start(&reg, &ctx_s, "bad_go").await.expect("start bad_go");
    let mid = cur_live_id(&engine, "cs:44:1", "bad_go").await;
    let go_btn = api.find_button_data("GoBad");
    let ctx_go = make_ctx(&api, 44, 1, "en", Some("cb_bg"), Some(mid));
    let err = reg
        .dispatch_input(
            &ctx_go,
            &ctx_go.session_key,
            "cb_bg",
            WaitInput::Callback {
                id: "cb_bg".into(),
                data: go_btn,
            },
        )
        .await
        .expect_err("oversized dynamic button on Goto must return FlowError::Render");
    let err_msg = err.to_string();
    assert!(err_msg.contains("overflow_win") && err_msg.contains("Oversized Btn"));
    let fatal = take_fatal_render_error(&ctx_go.scope).expect("fatal render error recorded");
    assert!(fatal.0.contains("overflow_win") && fatal.0.contains("Oversized Btn"));
    assert_eq!(
        load_raw_json(&engine, "cs:44:1", "bad_go")
            .await
            .expect("active")["step"],
        "home"
    );
}
