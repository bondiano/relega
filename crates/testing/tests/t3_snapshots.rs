//! Comprehensive `T3` acceptance & 56-snapshot parity suite (`AC-T3.1`–`AC-T3.4`).
//!
//! Covers:
//! - All 5 `format_*` snapshots (`HTML`, `Markdown`, `MarkdownV2`, UTF-16 `entities`)
//! - All 3 `render_*` snapshots (`canonical_json`, `calls_transcript`, `keyboard_grid`)
//! - All 3 `graph_*` snapshots (`booking_dialog` DOT/Mermaid, `checkout_flow` DOT) + cycle/unreached/limit checks
//! - All 45 `dialog_*` snapshots (frames, engine lifecycle, render error matrix, show modes, widgets, subdialogs)
//! - `DialogDriver` label/duplicate/old-message/stale ergonomics (`AC-T3.1`)
//! - `DialogDriver` vs real `Bot` + `FlowRegistryPlugin` + `ChatActor` parity (`AC-T3.2`)
//! - Level-2 nested subdialog restart recovery through `DialogDriver` (`AC-T3.2`)

#![cfg(feature = "dialog")]

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use insta::assert_snapshot;
use pretty_assertions::assert_eq;
use relega_client::requests::{AnswerCallbackQuery, SendMessage};
use relega_client::{Client, Execute};
use relega_core::bot::{Bot, Change, ChatActor, Context, Outcome, Plugin, Program};
use relega_core::format::{ParseMode, RichText};
use relega_core::keyboard::{
    InlineKeyboard, inline_copy_text, inline_raw_callback, inline_switch_query,
    inline_switch_query_current_chat, inline_url, inline_web_app,
};
use relega_core::scope::TurnScope;
use relega_core::update::{Initiator, UpdateView};
use relega_flow::dialog::engine::dialog_flow_name;
use relega_flow::dialog::render::{
    RenderError, RenderOutcome, RenderStrategy, format_callback_data, render_window,
};
use relega_flow::dialog::types::{
    ActionEvent, DialogAction, DialogButton, DialogCtx, DialogMedia, KeyboardWidget, Labels,
    LiveMessage, MessageInput, RenderedWindow, ShowMode, WidgetRenderCtx, WidgetStore,
};
use relega_flow::dialog::widget::{
    SelectItem, counter, counter_value, current_page, multiselect, multiselect_values,
    paged_select, pager, radio, radio_value, select,
};
use relega_flow::dialog::{
    Dialog, Window, alert, attach, attach_on_command, return_to_caller, start, toast,
};
use relega_flow::{
    DeclaredTarget, DeclaredTransition, DynStep, Flow, FlowEngine, FlowError, FlowFuture,
    FlowGraphMetadata, FlowInstance, FlowRegistry, FlowRegistryPlugin, FlowStore, KvFlowStore,
    StepDecision, WaitInput, WaitKind,
};
use relega_storage::{ManualClock, MemoryStore};
use relega_testing::dialog_driver::{
    DialogDriver, DriverDeps, DriverError, media_client, text_client,
};
use relega_testing::factory::Factory;
use relega_testing::graph::{
    Edge, EdgeKind, Graph, Node, NodeKind, default_texts, of_dialog, of_dialog_probing, of_flow,
    of_flow_metadata, to_dot, to_mermaid,
};
use relega_testing::mock::{
    Call, Calls, Mock, StubAction, StubClient, bool_response, error_response, interactive_response,
    stateful_client, stub,
};
use relega_testing::render::{
    calls_transcript, canonical_json, entities_frame, formatted_frame_as, keyboard_grid,
    window_frame,
};
use relega_types::model::Update;
use relega_types::target::ChatTarget;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// ===========================================================================
// 1. Format snapshots (5 / 56)
// ===========================================================================

fn daily_report() -> RichText {
    RichText::new()
        .bold("📊 Daily Report")
        .text("\n\n")
        .underline("Statistics:")
        .text("\n• Users: ")
        .code("1234")
        .text("\n• Messages: ")
        .code("5678")
        .text("\n\n")
        .spoiler("Secret data")
        .line_break()
        .link("Details & more", "https://example.com?a=1&b=2")
        .line_break()
        .pre("let x = 42", Some("gleam"))
}

#[test]
fn t3_format_snapshots() {
    let report = daily_report();
    assert_snapshot!(
        "format_daily_report_html",
        formatted_frame_as(&report, ParseMode::Html)
    );
    assert_snapshot!(
        "format_daily_report_markdown",
        formatted_frame_as(&report, ParseMode::Markdown)
    );
    assert_snapshot!(
        "format_daily_report_markdown_v2",
        formatted_frame_as(&report, ParseMode::MarkdownV2)
    );
    assert_snapshot!("format_daily_report_entities", entities_frame(&report));

    let user_input = RichText::new()
        .text("Search: ")
        .bold("*_[]()~`>#+-=|{}.!<b>&");
    assert_snapshot!("format_user_input_entities", entities_frame(&user_input));
}

// ===========================================================================
// 2. Render snapshots (3 / 56)
// ===========================================================================

#[test]
fn t3_render_snapshots() {
    let messy = r#"{"zebra":1,"alpha":{"nested_b":true,"nested_a":null},"list":[1.5,2.0],"empty_object":{},"empty_list":[],"text":"line\n\"quoted\""}"#;
    let canonical = canonical_json(messy).expect("canonical json");
    assert_snapshot!("render_canonical_json_all_value_kinds", canonical);

    let calls = vec![
        Call {
            method: "sendMessage",
            body: json!({
                "text": "Hello",
                "chat_id": 123,
                "reply_markup": {
                    "inline_keyboard": [[{ "text": "Ok", "callback_data": "ok" }]]
                }
            }),
        },
        Call {
            method: "answerCallbackQuery",
            body: json!({ "callback_query_id": "42" }),
        },
        Call {
            method: "getMe",
            body: json!({}),
        },
    ];
    assert_snapshot!(
        "render_calls_transcript_mixed_calls",
        calls_transcript(&calls)
    );

    let kb = InlineKeyboard::new(vec![
        vec![
            inline_raw_callback("○ English", "lang:en").expect("cb"),
            inline_raw_callback("● Русский", "lang:ru").expect("cb"),
        ],
        vec![
            inline_url("Docs", "https://example.com"),
            inline_web_app("App", "https://app.example.com"),
        ],
        vec![
            inline_copy_text("1/3", "1/3"),
            inline_switch_query("Share", "query"),
            inline_switch_query_current_chat("Here", "q2"),
        ],
    ])
    .to_markup();
    assert_snapshot!("render_keyboard_grid_all_button_kinds", keyboard_grid(&kb));
}

// ===========================================================================
// 3. Graph snapshots & AC-T3.4 guarantees (3 / 56)
// ===========================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct GraphBookingState {
    address: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct GraphAddressState {
    city: String,
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative booking dialog fixture shared across graph snapshots"
)]
fn build_graph_booking_dialog() -> Dialog<GraphBookingState, Client<Mock>, (), String> {
    let address = Dialog::<GraphAddressState, Client<Mock>, (), String>::builder("address", |_| {
        GraphAddressState::default()
    })
    .window(
        Window::new(
            "city",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("City?"),
                    vec![vec![
                        DialogButton::action("Pick", "pick"),
                        DialogButton::action("Back", "back"),
                    ]],
                )
            },
            |mut st: GraphAddressState, ev, _| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "pick" => {
                            st.city = String::from("Moscow");
                            Ok(DialogAction::goto("check", st))
                        }
                        "back" => Ok(DialogAction::back(st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .on_text(|mut st: GraphAddressState, text, _| {
            Box::pin(async move {
                st.city = text;
                Ok(DialogAction::goto("check", st))
            })
        }),
    )
    .window(Window::new(
        "check",
        |st: &GraphAddressState, _| {
            RenderedWindow::new(
                RichText::plain(format!("City: {}", st.city)),
                vec![vec![
                    DialogButton::action("OK", "ok"),
                    DialogButton::action("Back", "back"),
                ]],
            )
        },
        |st: GraphAddressState, ev, _| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "ok" => Ok(DialogAction::done(st)),
                    "back" => Ok(DialogAction::back(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .initial("city")
    .build()
    .expect("address subdialog");

    Dialog::<GraphBookingState, Client<Mock>, (), String>::builder("booking", |_| {
        GraphBookingState::default()
    })
    .window(
        Window::new(
            "menu",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("Booking menu"),
                    vec![vec![
                        DialogButton::action("Address", "addr"),
                        DialogButton::action("Next", "next"),
                    ]],
                )
            },
            |st: GraphBookingState, ev, _| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "addr" => Ok(DialogAction::start_sub("address", BTreeMap::new(), st)),
                        "next" => Ok(DialogAction::goto("confirm", st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .widget(counter("guests", 1, 8, 1, 2)),
    )
    .window(Window::new(
        "confirm",
        |_, _| {
            RenderedWindow::new(
                RichText::plain("Confirm booking"),
                vec![
                    vec![DialogButton::action("Book", "book")],
                    vec![DialogButton::url("Terms", "https://example.com/terms")],
                ],
            )
        },
        |st: GraphBookingState, ev, _| {
            Box::pin(async move {
                if ev.action_id == "book" {
                    Ok(DialogAction::done(st))
                } else {
                    Ok(DialogAction::stay(st))
                }
            })
        },
    ))
    .subdialog(&address, |_, _| GraphAddressState::default())
    .on_sub_result("menu", &address, |mut st, res, _| {
        Box::pin(async move {
            st.address = Some(res.city);
            Ok(DialogAction::goto("confirm", st))
        })
    })
    .initial("menu")
    .build()
    .expect("booking dialog")
}

type NoopStepHandler = Box<
    dyn for<'a> Fn(
            &'a (),
            FlowInstance<()>,
        ) -> FlowFuture<'a, Result<StepDecision<DynStep, (), ()>, String>>
        + Send
        + Sync,
>;

fn make_noop(ran: &Arc<AtomicBool>) -> NoopStepHandler {
    let ran = Arc::clone(ran);
    Box::new(move |_ctx, inst| {
        let ran = Arc::clone(&ran);
        Box::pin(async move {
            ran.store(true, Ordering::SeqCst);
            Ok(StepDecision::wait(inst, WaitKind::Any))
        })
    })
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "covers booking/checkout graph snapshots plus cycle, unreached, and probe-limit checks"
)]
async fn t3_graph_snapshots_and_ac_t3_4() {
    let (client, _calls) = text_client();
    let probe_ctx = DialogCtx::background(client.clone(), (), ChatTarget::new(1), "en", "b", "s");
    let booking = build_graph_booking_dialog();

    let graph = of_dialog(&booking, &probe_ctx).await;
    assert!(!graph.truncated);
    assert!(graph.unreached.is_empty());
    assert_snapshot!("graph_booking_dialog_dot", to_dot(&graph));
    assert_snapshot!("graph_booking_dialog_mermaid", to_mermaid(&graph));

    // Flow graph must NEVER execute step handlers (`AC-T3.4`)!
    let handler_ran = Arc::new(AtomicBool::new(false));

    let checkout = Flow::<DynStep, (), (), String, ()>::builder("checkout", DynStep::new("start"))
        .step(DynStep::new("start"), make_noop(&handler_ran))
        .conditional(
            DynStep::new("check"),
            |_| true,
            DynStep::new("fast"),
            DynStep::new("slow"),
        )
        .step(DynStep::new("fast"), make_noop(&handler_ran))
        .step(DynStep::new("slow"), make_noop(&handler_ran))
        .step(DynStep::new("branch_a"), make_noop(&handler_ran))
        .step(DynStep::new("branch_b"), make_noop(&handler_ran))
        .step(DynStep::new("join"), make_noop(&handler_ran))
        .step(DynStep::new("finish"), make_noop(&handler_ran))
        .step(DynStep::new("notify"), make_noop(&handler_ran))
        .parallel(
            DynStep::new("fan"),
            vec![DynStep::new("branch_a"), DynStep::new("branch_b")],
            DynStep::new("join"),
        )
        .declare_next(DynStep::new("start"), DynStep::new("check"))
        .declare_next(DynStep::new("fast"), DynStep::new("fan"))
        .declare_next(DynStep::new("slow"), DynStep::new("fan"))
        .declare_choice(
            DynStep::new("join"),
            vec![DynStep::new("finish"), DynStep::new("notify")],
        )
        .declare_complete(DynStep::new("finish"))
        .declare_cancel(DynStep::new("finish"))
        .build()
        .expect("checkout flow");

    let flow_graph = of_flow(&checkout);
    assert!(
        !handler_ran.load(Ordering::SeqCst),
        "of_flow must be purely declarative and never run step handlers"
    );
    assert!(
        flow_graph
            .nodes
            .iter()
            .any(|n| n.id == "notify" && n.kind == NodeKind::Opaque),
        "step with no declared outgoing edge must be marked Opaque"
    );
    assert_snapshot!("graph_checkout_flow_dot", to_dot(&flow_graph));

    // AC-T3.4: cycles, unreached branches, and max_probes traversal limit!
    let cyclic = Dialog::<bool, Client<Mock>, (), String>::builder("cyc", |_| false)
        .window(Window::new(
            "a",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("A"),
                    vec![vec![DialogButton::action("B", "b")]],
                )
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::goto("b", st)) }),
        ))
        .window(Window::new(
            "b",
            |st: &bool, _| {
                let mut row = vec![DialogButton::action("A", "a")];
                if *st {
                    row.push(DialogButton::action("Hidden", "h"));
                }
                RenderedWindow::new(RichText::plain("B"), vec![row])
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "h" {
                        Ok(DialogAction::goto("secret", st))
                    } else {
                        Ok(DialogAction::goto("a", st))
                    }
                })
            },
        ))
        .window(Window::new(
            "secret",
            |_, _| RenderedWindow::new(RichText::plain("Secret"), vec![]),
            |st, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
        ))
        .initial("a")
        .build()
        .expect("cyclic");

    // With default initial state (`false`), `secret` is unreached!
    let g_initial = of_dialog(&cyclic, &probe_ctx).await;
    assert_eq!(g_initial.unreached, vec![String::from("secret")]);
    assert!(
        g_initial
            .edges
            .iter()
            .any(|e| e.from == "a" && e.to == "b" && e.kind == EdgeKind::Probed)
    );
    assert!(
        g_initial
            .edges
            .iter()
            .any(|e| e.from == "b" && e.to == "a" && e.kind == EdgeKind::Probed)
    );

    // Probing with `states = [true]` reaches `secret` cleanly!
    let g_wide = of_dialog_probing(&cyclic, &probe_ctx, &[true], &default_texts(), 256).await;
    assert!(g_wide.unreached.is_empty());

    // Tight `max_probes = 2` triggers `truncated = true` cleanly without hanging!
    let g_limited = of_dialog_probing(&cyclic, &probe_ctx, &[true], &default_texts(), 2).await;
    assert!(g_limited.truncated);
}

// ===========================================================================
// 4. Shared Settings / Gallery / Widget / Subdialog fixtures for all 45 dialog snapshots
// ===========================================================================

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SettingsState {
    lang: String,
    name: String,
    photo: String,
    done_count: usize,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            lang: String::from("en"),
            name: String::new(),
            photo: String::from("file_a"),
            done_count: 0,
        }
    }
}

fn render_settings_menu(st: &SettingsState) -> RenderedWindow {
    RenderedWindow::new(
        RichText::new()
            .bold("Settings")
            .text(format!("\nlang: {}, name: {}", st.lang, st.name)),
        vec![
            vec![
                DialogButton::action_arg("EN", "lang", "en"),
                DialogButton::action_arg("RU", "lang", "ru"),
            ],
            vec![DialogButton::action("Name", "name")],
            vec![DialogButton::action("Done", "done")],
        ],
    )
}

fn render_settings_name(st: &SettingsState) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(format!("Enter your name (current: {})", st.name)),
        vec![vec![DialogButton::action("‹ Back", "back")]],
    )
}

fn render_settings_confirm(st: &SettingsState) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(format!("Confirm lang={}, name={}", st.lang, st.name)),
        vec![vec![
            DialogButton::action("Save", "save"),
            DialogButton::action("‹ Back", "back"),
        ]],
    )
}

fn render_gallery_photo(st: &SettingsState) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(format!("Photo {}", st.photo.trim_start_matches("file_"))),
        vec![
            vec![
                DialogButton::action_arg("A", "pick", "a"),
                DialogButton::action_arg("B", "pick", "b"),
            ],
            vec![DialogButton::action("‹ Back", "back")],
        ],
    )
    .with_media(DialogMedia::photo_spoiler(&st.photo))
}

fn build_settings_dialog(show_mode: ShowMode) -> Dialog<SettingsState, Client<Mock>, (), String> {
    Dialog::<SettingsState, Client<Mock>, (), String>::builder("settings", |_| {
        SettingsState::default()
    })
    .show_mode(show_mode)
    .window(Window::new(
        "menu",
        |st: &SettingsState, _| render_settings_menu(st),
        |mut st: SettingsState, ev: ActionEvent, ctx| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "lang" => {
                        if let Some(arg) = ev.arg {
                            st.lang = arg;
                        }
                        Ok(DialogAction::stay(st))
                    }
                    "name" => Ok(DialogAction::goto("name", st)),
                    "gallery" => Ok(DialogAction::goto("gallery", st)),
                    "shown_resend" => Ok(DialogAction::shown(
                        ShowMode::AlwaysResend,
                        DialogAction::goto("name", st),
                    )),
                    "toast_only" => {
                        let _ = toast(ctx, "Saved toast!").await;
                        Ok(DialogAction::stay(st))
                    }
                    "back" => Ok(DialogAction::back(st)),
                    "done" => Ok(DialogAction::done(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .window(
        Window::new(
            "name",
            |st: &SettingsState, _| render_settings_name(st),
            |st: SettingsState, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .on_text(|mut st: SettingsState, text, _| {
            Box::pin(async move {
                st.name = text;
                Ok(DialogAction::goto("confirm", st))
            })
        }),
    )
    .window(Window::new(
        "confirm",
        |st: &SettingsState, _| render_settings_confirm(st),
        |st: SettingsState, ev, _| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "save" => Ok(DialogAction::done(st)),
                    "back" => Ok(DialogAction::back(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .window(Window::new(
        "gallery",
        |st: &SettingsState, _| render_gallery_photo(st),
        |mut st: SettingsState, ev, _| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "pick" => {
                        if let Some(arg) = ev.arg {
                            st.photo = format!("file_{arg}");
                        }
                        Ok(DialogAction::stay(st))
                    }
                    "back" => Ok(DialogAction::back(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .initial("menu")
    .build()
    .expect("settings dialog")
}

// ===========================================================================
// 5. Pure window & widget frame snapshots (11 / 56)
// ===========================================================================

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies all 11 pure window and widget frame snapshots together"
)]
fn t3_dialog_pure_frame_snapshots() {
    let st = SettingsState::default();
    assert_snapshot!(
        "dialog_settings_menu_frame",
        window_frame(&render_settings_menu(&st))
    );
    assert_snapshot!(
        "dialog_settings_name_frame",
        window_frame(&render_settings_name(&st))
    );
    assert_snapshot!(
        "dialog_settings_confirm_frame",
        window_frame(&render_settings_confirm(&SettingsState {
            lang: String::from("ru"),
            name: String::from("Alice"),
            ..st.clone()
        }))
    );
    assert_snapshot!(
        "dialog_gallery_photo_frame",
        window_frame(&render_gallery_photo(&SettingsState {
            photo: String::from("file_b"),
            ..st
        }))
    );

    let labels = Labels::default_labels();

    // Widget frames (7 snapshots): pager, select, radio (default & picked),
    // multiselect (below min & valid), paged_select page 2.
    let render_w = |w: KeyboardWidget<(), (), (), ()>, store: WidgetStore, title: &str| {
        let wctx = WidgetRenderCtx {
            state: &(),
            store: &store,
            labels: &labels,
            locale: "en",
        };
        let rows = (w.render)(&wctx);
        window_frame(&RenderedWindow::new(RichText::plain(title), rows))
    };

    let pg_store = WidgetStore::new().set("page", "1");
    assert_snapshot!(
        "dialog_widget_pager_middle_page",
        render_w(pager("p", 3, |()| 9), pg_store, "Pager")
    );

    let sel_w = select(
        "s",
        |(), _| {
            vec![
                SelectItem::new("a", "Alpha"),
                SelectItem::new("b", "Beta"),
                SelectItem::new("c", "Gamma"),
            ]
        },
        2,
        |(), _, _| Box::pin(async { Ok(DialogAction::stay(())) }),
    );
    assert_snapshot!(
        "dialog_widget_select_frame",
        render_w(sel_w, WidgetStore::new(), "Select")
    );

    let rad_items = |(): &(), _: &str| {
        vec![
            SelectItem::new("en", "English"),
            SelectItem::new("ru", "Русский"),
        ]
    };
    assert_snapshot!(
        "dialog_widget_radio_default_frame",
        render_w(
            radio("r", rad_items, Some(String::from("en"))),
            WidgetStore::new(),
            "Radio default"
        )
    );
    assert_snapshot!(
        "dialog_widget_radio_picked_frame",
        render_w(
            radio("r", rad_items, Some(String::from("en"))),
            WidgetStore::new().set("value", "ru"),
            "Radio picked"
        )
    );

    let ms_items = |(): &(), _: &str| {
        vec![
            SelectItem::new("a", "Seat"),
            SelectItem::new("b", "Cake"),
            SelectItem::new("c", "Music"),
        ]
    };
    assert_snapshot!(
        "dialog_widget_multiselect_below_min_frame",
        render_w(
            multiselect("m", ms_items, 2, 3, "next"),
            WidgetStore::new().set("values", r#"["a"]"#),
            "Multiselect below min"
        )
    );
    assert_snapshot!(
        "dialog_widget_multiselect_valid_frame",
        render_w(
            multiselect("m", ms_items, 2, 3, "next"),
            WidgetStore::new().set("values", r#"["a","b"]"#),
            "Multiselect valid"
        )
    );

    let ps_w = paged_select(
        "ps",
        |(), _| {
            vec![
                SelectItem::new("17:00", "17:00"),
                SelectItem::new("17:30", "17:30"),
                SelectItem::new("18:00", "18:00"),
                SelectItem::new("18:30", "18:30"),
            ]
        },
        2,
        2,
        |(), _, _| Box::pin(async { Ok(DialogAction::stay(())) }),
    );
    assert_snapshot!(
        "dialog_widget_paged_select_page2_frame",
        render_w(ps_w, WidgetStore::new().set("page", "1"), "Paged select p2")
    );
}

// ===========================================================================
// 6. Dialog engine snapshots (16 / 56) + widget engine (3) + bg/with_data/caller (3)
// ===========================================================================

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies all 16 core dialog engine lifecycle snapshots together"
)]
async fn t3_dialog_engine_snapshots() {
    // 1. Happy path: start -> Name -> text "Alice" -> Save (Done)
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    d.press("Name").await.expect("name");
    d.send_text("Alice").await.expect("alice");
    d.press("Save").await.expect("save");
    assert_snapshot!("dialog_engine_happy_path", d.transcript());

    // 2. Stay updates lang
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    d.press("RU").await.expect("ru");
    assert_snapshot!("dialog_engine_stay_updates_lang", d.transcript());

    // 3. Back returns to previous window
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    d.press("Name").await.expect("name");
    d.press("‹ Back").await.expect("back");
    assert_snapshot!("dialog_engine_back", d.transcript());

    // 4. Back on empty history stays cleanly
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let rev = d
        .instance_data()
        .await
        .expect("data")
        .expect("some")
        .render_revision;
    let back_root = d.encode_callback("menu", rev, "back", None);
    d.press_data(back_root).await.expect("back root");
    assert_snapshot!("dialog_engine_back_empty_history_stays", d.transcript());

    // 5. Cancel removes inline keyboard
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    assert!(d.cancel().await.expect("cancel"));
    assert_snapshot!("dialog_engine_cancel_removes_keyboard", d.transcript());

    // 6. Stale button (wrong window / old revision)
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let old_ru = d.capture_button("RU").await.expect("cap");
    d.press("Name").await.expect("name");
    d.press_handle(&old_ru).await.expect("stale");
    d.expect_stale();
    assert_snapshot!("dialog_engine_stale_button", d.transcript());

    // 7. Stale message guard (click on older replaced message ID)
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::AlwaysResend), ()).expect("drv");
    d.start().await.expect("start");
    let old_msg = d.message_id().await.expect("mid").expect("some");
    d.press("RU").await.expect("resend");
    d.press_on_message(old_msg, "RU").await.expect("old msg");
    d.expect_stale();
    assert_snapshot!("dialog_engine_stale_message_guard", d.transcript());

    // 8. Orphan stale answer (button clicked after dialog completed)
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let old_ru = d.capture_button("RU").await.expect("cap");
    d.press("Done").await.expect("done");
    d.press_handle(&old_ru).await.expect("orphan");
    d.expect_stale();
    assert_snapshot!("dialog_engine_orphan_stale_answer", d.transcript());

    // 9. Foreign callback ignored cleanly
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    d.press_data("foreign:action:42").await.expect("foreign");
    assert_snapshot!("dialog_engine_foreign_callback", d.transcript());

    // 10. Toast skips automatic callback answer
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let rev = d
        .instance_data()
        .await
        .expect("d")
        .expect("s")
        .render_revision;
    let toast_cb = d.encode_callback("menu", rev, "toast_only", None);
    d.press_data(toast_cb).await.expect("toast");
    assert_snapshot!("dialog_engine_toast_skips_auto_answer", d.transcript());

    // 11. Text sent on window without `on_text` re-renders cleanly
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    d.send_text("unexpected").await.expect("unexpected");
    assert_snapshot!("dialog_engine_text_without_on_text", d.transcript());

    // 12. Text -> Media, Media -> Media edit, Media -> Text
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let rev = d
        .instance_data()
        .await
        .expect("d")
        .expect("s")
        .render_revision;
    let to_gal = d.encode_callback("menu", rev, "gallery", None);
    d.press_data(to_gal).await.expect("text->media");
    assert_snapshot!("dialog_engine_text_to_media", d.transcript());

    d.press("B").await.expect("media->media");
    assert_snapshot!("dialog_engine_media_to_media_edit", d.transcript());

    d.press("‹ Back").await.expect("media->text");
    assert_snapshot!("dialog_engine_media_to_text", d.transcript());

    // 13. Persistence resume across fresh DialogDriver sharing MemoryStore
    let clock = ManualClock::new(1_000);
    let shared_kv = MemoryStore::new(clock.clone());
    let (client, calls) = text_client();
    {
        let mut d1 = DialogDriver::with_store_and_client(
            build_settings_dialog(ShowMode::EditLive),
            (),
            client.clone(),
            calls.clone(),
            KvFlowStore::new(shared_kv.clone()),
            clock.clone(),
        )
        .expect("d1");
        d1.start().await.expect("start");
        d1.press("Name").await.expect("name");
    }
    let mut d2 = DialogDriver::with_store_and_client(
        build_settings_dialog(ShowMode::EditLive),
        (),
        client,
        calls,
        KvFlowStore::new(shared_kv),
        clock,
    )
    .expect("d2");
    d2.send_text("Bob").await.expect("resume text");
    assert_snapshot!("dialog_engine_persistence_resume", d2.transcript());

    // 14. Leftover callback answered cleanly when handler stays without explicit toast
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let rev = d
        .instance_data()
        .await
        .expect("d")
        .expect("s")
        .render_revision;
    let noop = d.encode_callback("menu", rev, "unknown_act", None);
    d.press_data(noop).await.expect("leftover");
    assert_snapshot!("dialog_engine_bool_leftover_answered", d.transcript());
}

// ===========================================================================
// 7. Render error matrix (5) + Show modes (4) + bg/with_data/caller (3) (12 / 56)
// ===========================================================================

type ResponderFn = Box<dyn Fn(&Call, usize) -> Value + Send + Sync>;
type CallerReg = FlowRegistry<
    KvFlowStore<MemoryStore<ManualClock>>,
    ManualClock,
    DialogCtx<Client<Mock>, ()>,
    String,
>;

fn scripted_client(responses: Vec<(&'static str, Value)>) -> (Client<Mock<ResponderFn>>, Calls) {
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    let responder: ResponderFn = Box::new(move |call, index| {
        let mut q = queue.lock().expect("q");
        if q.front().is_some_and(|(m, _)| *m == call.method) {
            q.pop_front()
                .map_or_else(|| interactive_response(call, index), |(_, v)| v)
        } else {
            interactive_response(call, index)
        }
    });
    stateful_client(responder)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies render error matrix, show modes, refresh, reload, and caller return snapshots"
)]
async fn t3_render_errors_show_modes_and_lifecycle_snapshots() {
    let text_win = RenderedWindow::new(RichText::plain("Hello"), vec![]);
    let media_win =
        RenderedWindow::new(RichText::plain("Pic"), vec![]).with_media(DialogMedia::photo("p1"));
    let live_text = LiveMessage::text(10);
    let live_media = LiveMessage::media(20);

    // 1. Not modified noop
    let (client, calls) = scripted_client(vec![(
        "editMessageText",
        error_response(400, "Bad Request: message is not modified"),
    )]);
    let ctx = DialogCtx::background(client, (), ChatTarget::new(1), "en", "b", "s");
    let out = render_window(
        &ctx,
        Some(live_text.clone()),
        "d",
        "w",
        2,
        &text_win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("not modified ok");
    assert_eq!(out, RenderOutcome::NotModified(live_text.clone()));
    assert_snapshot!("dialog_render_not_modified_noop", calls.transcript());

    // 2. Edit not found fallback
    let (client, calls) = scripted_client(vec![(
        "editMessageText",
        error_response(400, "Bad Request: message to edit not found"),
    )]);
    let ctx = DialogCtx::background(client, (), ChatTarget::new(1), "en", "b", "s");
    let _ = render_window(
        &ctx,
        Some(live_text.clone()),
        "d",
        "w",
        2,
        &text_win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("fallback");
    assert_snapshot!("dialog_render_edit_not_found_fallback", calls.transcript());

    // 3. Media edit not found fallback
    let (client, calls) = scripted_client(vec![(
        "editMessageMedia",
        error_response(400, "Bad Request: message to edit not found"),
    )]);
    let ctx = DialogCtx::background(client, (), ChatTarget::new(1), "en", "b", "s");
    let _ = render_window(
        &ctx,
        Some(live_media),
        "d",
        "w",
        2,
        &media_win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("media fallback");
    assert_snapshot!(
        "dialog_render_media_edit_not_found_fallback",
        calls.transcript()
    );

    // 4. Media delete failure still sends replacement
    let (client, calls) = scripted_client(vec![(
        "deleteMessage",
        error_response(400, "Bad Request: message can't be deleted"),
    )]);
    let ctx = DialogCtx::background(client, (), ChatTarget::new(1), "en", "b", "s");
    let _ = render_window(
        &ctx,
        Some(live_text.clone()),
        "d",
        "w",
        2,
        &media_win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect("delete fail still sends");
    assert_snapshot!(
        "dialog_render_media_delete_fail_still_sends",
        calls.transcript()
    );

    // 5. Unexpected 400 keeps waiting
    let (client, calls) = scripted_client(vec![(
        "editMessageText",
        error_response(400, "Bad Request: can't parse entities"),
    )]);
    let ctx = DialogCtx::background(client, (), ChatTarget::new(1), "en", "b", "s");
    let err = render_window(
        &ctx,
        Some(live_text),
        "d",
        "w",
        2,
        &text_win,
        RenderStrategy::EditWhenPossible,
    )
    .await
    .expect_err("unexpected 400");
    assert!(matches!(
        err,
        RenderError::Api {
            active_message: Some(_),
            ..
        }
    ));
    assert_snapshot!(
        "dialog_render_unexpected_400_keeps_waiting",
        calls.transcript()
    );

    // ---- ShowMode snapshots (4) ----
    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    d.press("Name").await.expect("name");
    d.send_text("Alice").await.expect("text");
    assert_snapshot!("dialog_show_mode_edit_live", d.transcript());

    let mut d =
        DialogDriver::new(build_settings_dialog(ShowMode::ResendOnUserMessage), ()).expect("drv");
    d.start().await.expect("start");
    d.press("Name").await.expect("name");
    d.send_text("Alice").await.expect("text");
    assert_snapshot!("dialog_show_mode_resend_on_user_message", d.transcript());

    let mut d = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ()).expect("drv");
    d.start().await.expect("start");
    let rev = d
        .instance_data()
        .await
        .expect("d")
        .expect("s")
        .render_revision;
    let shown_cb = d.encode_callback("menu", rev, "shown_resend", None);
    d.press_data(shown_cb).await.expect("shown");
    assert_snapshot!("dialog_show_mode_shown_action", d.transcript());

    let win_override = Dialog::<u32, Client<Mock>, (), String>::builder("ov", |_| 0_u32)
        .show_mode(ShowMode::EditLive)
        .window(
            Window::new(
                "w",
                |n: &u32, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("n={n}")),
                        vec![vec![DialogButton::action("+1", "inc")]],
                    )
                },
                |n, _, _| Box::pin(async move { Ok(DialogAction::stay(n + 1)) }),
            )
            .show_mode(ShowMode::AlwaysResend),
        )
        .initial("w")
        .build()
        .expect("ov");
    let mut d = DialogDriver::new(win_override, ()).expect("drv");
    d.start().await.expect("start");
    d.press("+1").await.expect("inc");
    assert_snapshot!("dialog_show_mode_window_override", d.transcript());

    // ---- bg_refresh, window_with_data_reload, caller_start_and_return (3) ----
    let counter_val = Arc::new(AtomicUsize::new(1));
    let reload_dlg =
        Dialog::<u32, Client<Mock>, Arc<AtomicUsize>, String>::builder("feed", |_| 0_u32)
            .window(Window::with_data(
                "home",
                |_, ctx: &DialogCtx<Client<Mock>, Arc<AtomicUsize>>| {
                    let v = ctx.deps.load(Ordering::SeqCst);
                    Box::pin(async move { Ok(v) })
                },
                |st: &u32, loaded: &usize, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("form={st} db={loaded}")),
                        vec![vec![DialogButton::action("BumpForm", "bump")]],
                    )
                },
                |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st + 1)) }),
            ))
            .initial("home")
            .build()
            .expect("feed");
    let mut d = DialogDriver::new(reload_dlg.clone(), Arc::clone(&counter_val)).expect("drv");
    d.start().await.expect("start");
    counter_val.store(2, Ordering::SeqCst);
    assert!(d.refresh().await.expect("refresh"));
    assert_snapshot!("dialog_bg_refresh", d.transcript());

    let mut d = DialogDriver::new(reload_dlg, Arc::clone(&counter_val)).expect("drv");
    d.start().await.expect("start");
    counter_val.store(9, Ordering::SeqCst);
    d.press("BumpForm").await.expect("bump");
    assert_snapshot!("dialog_window_with_data_reload", d.transcript());

    // Caller start & return
    let (client, calls) = media_client();
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let holder: Arc<Mutex<Option<Arc<CallerReg>>>> = Arc::new(Mutex::new(None));
    let h_a = Arc::clone(&holder);
    let h_b = Arc::clone(&holder);

    let alpha = Dialog::<u32, Client<Mock>, (), String>::builder("alpha", |_| 0_u32)
        .window(Window::new(
            "home",
            |n, _| {
                RenderedWindow::new(
                    RichText::plain(format!("Alpha {n}")),
                    vec![vec![DialogButton::action("OpenBeta", "beta")]],
                )
            },
            move |n, _, ctx| {
                let reg = h_a.lock().expect("h").clone().expect("reg");
                Box::pin(async move {
                    let _ = start(&reg, ctx, "beta").await;
                    Ok(DialogAction::stay(n + 1))
                })
            },
        ))
        .initial("home")
        .build()
        .expect("alpha");

    let beta = Dialog::<u32, Client<Mock>, (), String>::builder("beta", |_| 0_u32)
        .window(Window::new(
            "home",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("Beta"),
                    vec![vec![DialogButton::action("DoneBeta", "done")]],
                )
            },
            |n, _, _| Box::pin(async move { Ok(DialogAction::done(n)) }),
        ))
        .on_done(move |_, ctx| {
            let reg = h_b.lock().expect("h").clone().expect("reg");
            Box::pin(async move {
                let _ = return_to_caller(&reg, ctx).await;
                Ok(())
            })
        })
        .initial("home")
        .build()
        .expect("beta");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot");
    attach(&mut reg, &alpha).expect("attach alpha");
    attach(&mut reg, &beta).expect("attach beta");
    let reg = Arc::new(reg);
    *holder.lock().expect("h") = Some(Arc::clone(&reg));

    let ctx0 = DialogCtx::background(
        client.clone(),
        (),
        ChatTarget::new(1),
        "en",
        "bot",
        "cs:1:1",
    );
    start(&reg, &ctx0, "alpha").await.expect("start alpha");
    let cb1 = format_callback_data("alpha", "home", 1, "beta", None);
    let ctx1 = DialogCtx {
        api: client.clone(),
        deps: (),
        scope: TurnScope::new(),
        target: ChatTarget::new(1),
        user_id: Some(1),
        callback_query_id: Some("c1".into()),
        pressed_message_id: Some(1),
        incoming_is_user_message: false,
        locale: "en".into(),
        bot_key: "bot".into(),
        session_key: "cs:1:1".into(),
    };
    let _ = reg
        .dispatch_input(
            &ctx1,
            "cs:1:1",
            "u1",
            WaitInput::Callback {
                id: "c1".into(),
                data: cb1,
            },
        )
        .await
        .expect("open beta");
    let cb2 = format_callback_data("beta", "home", 1, "done", None);
    let ctx2 = DialogCtx {
        api: client,
        deps: (),
        scope: TurnScope::new(),
        target: ChatTarget::new(1),
        user_id: Some(1),
        callback_query_id: Some("c2".into()),
        pressed_message_id: Some(2),
        incoming_is_user_message: false,
        locale: "en".into(),
        bot_key: "bot".into(),
        session_key: "cs:1:1".into(),
    };
    let _ = reg
        .dispatch_input(
            &ctx2,
            "cs:1:1",
            "u2",
            WaitInput::Callback {
                id: "c2".into(),
                data: cb2,
            },
        )
        .await
        .expect("close beta & return to caller");
    assert_snapshot!("dialog_caller_start_and_return", calls.transcript());
}

// ===========================================================================
// 8. Subdialog (3) + Widget engine (3) snapshots (6 / 56)
// ===========================================================================

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies subdialog and managed widget engine snapshots"
)]
async fn t3_subdialog_and_widget_engine_snapshots() {
    let sub = Dialog::<String, Client<Mock>, (), String>::builder("addr", |_| String::new())
        .window(
            Window::new(
                "street",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("Street: {st}")),
                        vec![vec![
                            DialogButton::action("OK", "ok"),
                            DialogButton::action("Back", "back"),
                        ]],
                    )
                },
                |st, ev, _| {
                    Box::pin(async move {
                        if ev.action_id == "ok" {
                            Ok(DialogAction::done(st))
                        } else {
                            Ok(DialogAction::back(st))
                        }
                    })
                },
            )
            .on_text(|_, text, _| Box::pin(async move { Ok(DialogAction::stay(text)) })),
        )
        .initial("street")
        .build()
        .expect("sub");

    let parent = |emit_alert: bool| {
        Dialog::<String, Client<Mock>, (), String>::builder("order", |_| String::from("none"))
            .window(Window::new(
                "main",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("Order addr={st}")),
                        vec![vec![DialogButton::action("SetAddr", "addr")]],
                    )
                },
                |st, _, _| {
                    Box::pin(
                        async move { Ok(DialogAction::start_sub("addr", BTreeMap::new(), st)) },
                    )
                },
            ))
            .subdialog(&sub, |_, _| String::new())
            .on_sub_result("main", &sub, move |_, res, ctx| {
                Box::pin(async move {
                    if emit_alert {
                        let _ = alert(ctx, "Address updated!").await;
                    }
                    Ok(DialogAction::stay(res))
                })
            })
            .initial("main")
            .build()
            .expect("order")
    };

    // 1. Subdialog happy path
    let mut d = DialogDriver::new(parent(false), ()).expect("drv");
    d.start().await.expect("start");
    d.press("SetAddr").await.expect("enter sub");
    d.send_text("Main St 5").await.expect("street");
    d.press("OK").await.expect("done sub");
    assert_snapshot!("dialog_sub_happy_path", d.transcript());

    // 2. Subdialog Back boundary cancels cleanly
    let mut d = DialogDriver::new(parent(false), ()).expect("drv");
    d.start().await.expect("start");
    d.press("SetAddr").await.expect("enter sub");
    d.press("Back").await.expect("cancel sub");
    assert_snapshot!("dialog_sub_back_boundary_cancels", d.transcript());

    // 3. Subdialog alert from `on_sub_result`
    let mut d = DialogDriver::new(parent(true), ()).expect("drv");
    d.start().await.expect("start");
    d.press("SetAddr").await.expect("enter sub");
    d.send_text("Oak Ave").await.expect("street");
    d.press("OK").await.expect("done sub alert");
    assert_snapshot!("dialog_sub_alert_from_on_sub_result", d.transcript());

    // ---- Widget engine snapshots (3): radio pick, multiselect done, paged_select next+pick ----
    let w_radio = Dialog::<(), Client<Mock>, (), String>::builder("wr", |_| ())
        .window(
            Window::new(
                "w",
                |(), rctx| {
                    let s = rctx.widget_store("w", "r");
                    RenderedWindow::new(
                        RichText::plain(format!("picked={}", radio_value(&s).unwrap_or("none"))),
                        vec![],
                    )
                },
                |(), _, _| Box::pin(async { Ok(DialogAction::stay(())) }),
            )
            .widget(radio(
                "r",
                |(), _| vec![SelectItem::new("en", "EN"), SelectItem::new("ru", "RU")],
                None,
            )),
        )
        .initial("w")
        .build()
        .expect("wr");
    let mut d = DialogDriver::new(w_radio, ()).expect("drv");
    d.start().await.expect("start");
    d.press("○ RU").await.expect("pick ru");
    assert_snapshot!("dialog_widget_engine_radio_pick", d.transcript());

    let w_multi = Dialog::<(), Client<Mock>, (), String>::builder("wm", |_| ())
        .window(
            Window::new(
                "w",
                |(), _| RenderedWindow::new(RichText::plain("Pick"), vec![]),
                |(), _, _| Box::pin(async { Ok(DialogAction::stay(())) }),
            )
            .widget(multiselect(
                "m",
                |(), _| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")],
                1,
                2,
                "done_w",
            )),
        )
        .window(Window::new(
            "done_w",
            |(), rctx| {
                let vals = multiselect_values(&rctx.widget_store("w", "m")).join(",");
                RenderedWindow::new(RichText::plain(format!("Done:{vals}")), vec![])
            },
            |(), _, _| Box::pin(async { Ok(DialogAction::done(())) }),
        ))
        .initial("w")
        .build()
        .expect("wm");
    let mut d = DialogDriver::new(w_multi, ()).expect("drv");
    d.start().await.expect("start");
    d.press("☐ A").await.expect("tgl a");
    d.press("✓").await.expect("done multi");
    assert_snapshot!("dialog_widget_engine_multiselect_done", d.transcript());

    let w_ps = Dialog::<Option<String>, Client<Mock>, (), String>::builder("wp", |_| None)
        .window(
            Window::new(
                "w",
                |st: &Option<String>, rctx| {
                    let p = current_page(&rctx.widget_store("w", "ps"));
                    RenderedWindow::new(
                        RichText::plain(format!(
                            "page={p} picked={}",
                            st.as_deref().unwrap_or("none")
                        )),
                        vec![],
                    )
                },
                |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
            )
            .widget(paged_select(
                "ps",
                |_, _| {
                    vec![
                        SelectItem::new("17:00", "17:00"),
                        SelectItem::new("17:30", "17:30"),
                        SelectItem::new("18:00", "18:00"),
                    ]
                },
                2,
                2,
                |_, id, _| Box::pin(async move { Ok(DialogAction::stay(Some(id))) }),
            )),
        )
        .initial("w")
        .build()
        .expect("wp");
    let mut d = DialogDriver::new(w_ps, ()).expect("drv");
    d.start().await.expect("start");
    d.press("›").await.expect("next page");
    d.press("18:00").await.expect("pick 18:00");
    assert_snapshot!(
        "dialog_widget_engine_paged_select_next_and_pick",
        d.transcript()
    );
}

// ===========================================================================
// 9. AC-T3.1 & AC-T3.2: Duplicate label disambiguation, real Program parity,
//    and level-2 subdialog restart recovery through DialogDriver
// ===========================================================================

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies duplicate label disambiguation, Program parity, and level-2 restart recovery"
)]
async fn ac_t3_1_and_t3_2_driver_ergonomics_program_parity_and_level2_restart() {
    // 1. Duplicate visible label MUST error with `AmbiguousLabel`, disambiguated by `press_label_nth` & `press_action`!
    let dup_dlg = Dialog::<String, Client<Mock>, (), String>::builder("dup", |_| String::new())
        .window(Window::new(
            "w",
            |st: &String, _| {
                RenderedWindow::new(
                    RichText::plain(format!("picked={st}")),
                    vec![vec![
                        DialogButton::action("Select", "first"),
                        DialogButton::action("Select", "second"),
                    ]],
                )
            },
            |_, ev, _| Box::pin(async move { Ok(DialogAction::stay(ev.action_id)) }),
        ))
        .initial("w")
        .build()
        .expect("dup");

    let mut d = DialogDriver::new(dup_dlg, ())
        .expect("drv")
        .as_user(7)
        .in_chat(20);
    d.start().await.expect("start");
    assert!(d.instance_id().await.expect("id").is_some());
    let err = d
        .press("Select")
        .await
        .expect_err("duplicate label must error");
    assert!(matches!(err, DriverError::AmbiguousLabel { count: 2, .. }));

    d.press_label_nth("Select", 1).await.expect("second Select");
    assert_eq!(d.state().await.expect("st"), Some(String::from("second")));

    d.press_action("first", None).await.expect("by action_id");
    assert_eq!(d.state().await.expect("st"), Some(String::from("first")));

    // 2. Real `Bot` + `FlowRegistryPlugin` + `ChatActor` parity vs `DialogDriver` (`AC-T3.2`)!
    let mut drv = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ())
        .expect("drv")
        .as_user(77)
        .in_chat(88);
    drv.start_command("/settings").await.expect("drv start");
    drv.press("RU").await.expect("drv ru");
    drv.press("Name").await.expect("drv name");
    drv.send_text("Alice").await.expect("drv alice");
    let drv_state = drv.state().await.expect("drv state");
    let drv_history = drv.history().await.expect("drv hist");
    let drv_transcript = drv.transcript();

    // Feed the exact same Telegram `Update`s through a real `Bot` + `ChatActor`!
    let (bot_client, bot_calls) = text_client();
    let bot_clock = ManualClock::new(1_000);
    let bot_engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(bot_clock.clone())),
        bot_clock,
    ));
    let mut bot_reg = FlowRegistry::new(Arc::clone(&bot_engine), "test-bot");
    let settings_for_bot = build_settings_dialog(ShowMode::EditLive);
    attach_on_command(&mut bot_reg, "settings", &settings_for_bot).expect("attach");
    let bot_reg = Arc::new(bot_reg);

    let plugin = FlowRegistryPlugin::new(
        Arc::clone(&bot_reg),
        move |ctx: &Context<'_, (), Client<Mock>, Update>, _session_key: &str, _update_id: &str| {
            DialogCtx::from_update(
                ctx.deps.clone(),
                (),
                ctx.update,
                TurnScope::new(),
                "en",
                "test-bot",
            )
            .expect("dialog ctx")
        },
    );
    let program = Bot::<(), FlowError<String>, Client<Mock>>::new(bot_client).plugin(plugin);
    let mut actor = ChatActor::new(());
    let factory = Factory {
        user_id: 77,
        chat_id: 88,
        ..Factory::default()
    };

    let mut u_id = 1_i64;
    let r1 = actor
        .receive(&program, &factory.command(u_id, "/settings"))
        .await;
    assert_eq!(r1.expect("r1"), Outcome::Handled);
    u_id += 1;
    let ru_cb = format_callback_data("settings", "menu", 1, "lang", Some("ru"));
    let r2 = actor
        .receive(&program, &factory.callback_on_message(u_id, 1, &ru_cb))
        .await;
    assert_eq!(r2.expect("r2"), Outcome::Handled);
    u_id += 1;
    let name_cb = format_callback_data("settings", "menu", 2, "name", None);
    let r3 = actor
        .receive(&program, &factory.callback_on_message(u_id, 1, &name_cb))
        .await;
    assert_eq!(r3.expect("r3"), Outcome::Handled);
    u_id += 1;
    let r4 = actor.receive(&program, &factory.text(u_id, "Alice")).await;
    assert_eq!(r4.expect("r4"), Outcome::Handled);

    // Compare final state, history, and exact Bot API call transcript!
    let bot_raw = bot_engine
        .store()
        .load_raw("test-bot", "cs:88:77", &dialog_flow_name("settings"))
        .await
        .expect("load")
        .expect("active");
    let bot_json: Value = serde_json::from_slice(&bot_raw.bytes).expect("json");
    let bot_state: SettingsState =
        serde_json::from_str(bot_json["data"]["state"].as_str().expect("str")).expect("st");
    let bot_history: Vec<String> = bot_json["history"]
        .as_array()
        .expect("hist")
        .iter()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect();

    assert_eq!(
        drv_state,
        Some(bot_state),
        "driver and Program final state must match"
    );
    assert_eq!(
        drv_history, bot_history,
        "driver and Program history must match"
    );
    assert_eq!(
        drv_transcript,
        calls_transcript(&bot_calls.snapshot()),
        "driver and Program outbound Bot API transcripts must match byte-for-byte"
    );

    // 3. Level-2 nested subdialog restart recovery through DialogDriver (`AC-T3.2`)!
    let inner = Dialog::<String, Client<Mock>, (), String>::builder("in", |_| String::from("i0"))
        .window(
            Window::new(
                "leaf",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("Leaf:{st}")),
                        vec![vec![DialogButton::action("DoneLeaf", "done")]],
                    )
                },
                |st, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
            )
            .on_text(|_, t, _| Box::pin(async move { Ok(DialogAction::stay(t)) })),
        )
        .initial("leaf")
        .build()
        .expect("inner");
    let outer = Dialog::<String, Client<Mock>, (), String>::builder("out", |_| String::from("o0"))
        .window(Window::new(
            "mid",
            |st: &String, _| {
                RenderedWindow::new(
                    RichText::plain(format!("Mid:{st}")),
                    vec![vec![
                        DialogButton::action("GoLeaf", "in"),
                        DialogButton::action("DoneMid", "done"),
                    ]],
                )
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "in" {
                        Ok(DialogAction::start_sub("in", BTreeMap::new(), st))
                    } else {
                        Ok(DialogAction::done(st))
                    }
                })
            },
        ))
        .subdialog(&inner, |_, _| String::from("i0"))
        .on_sub_result("mid", &inner, |_, res, _| {
            Box::pin(async move { Ok(DialogAction::stay(format!("from_leaf:{res}"))) })
        })
        .initial("mid")
        .build()
        .expect("outer");
    let root = Dialog::<String, Client<Mock>, (), String>::builder("r", |_| String::from("r0"))
        .window(Window::new(
            "top",
            |st: &String, _| {
                RenderedWindow::new(
                    RichText::plain(format!("Top:{st}")),
                    vec![vec![DialogButton::action("GoMid", "out")]],
                )
            },
            |st, _, _| {
                Box::pin(async move { Ok(DialogAction::start_sub("out", BTreeMap::new(), st)) })
            },
        ))
        .subdialog(&outer, |_, _| String::from("o0"))
        .on_sub_result("top", &outer, |_, res, _| {
            Box::pin(async move { Ok(DialogAction::stay(format!("got:{res}"))) })
        })
        .initial("top")
        .build()
        .expect("root");

    let clock = ManualClock::new(1_000);
    let kv = MemoryStore::new(clock.clone());
    let (c, cl) = text_client();
    let msg_id: i64;
    let leaf_done_handle;
    {
        let mut d1 = DialogDriver::with_store_and_client(
            root.clone(),
            (),
            c.clone(),
            cl.clone(),
            KvFlowStore::new(kv.clone()),
            clock.clone(),
        )
        .expect("d1");
        d1.start().await.expect("start");
        d1.press("GoMid").await.expect("go mid");
        d1.press("GoLeaf").await.expect("go leaf");
        d1.send_text("deep_val").await.expect("text at level 2");
        assert_eq!(
            d1.active_window().await.expect("win").as_deref(),
            Some("out.in.leaf")
        );
        msg_id = d1.message_id().await.expect("m").expect("some");
        leaf_done_handle = d1.capture_button("DoneLeaf").await.expect("cap");
    }

    // Fresh driver after simulated process restart finishes level 2 -> level 1 -> root!
    let mut d2 = DialogDriver::with_store_and_client(root, (), c, cl, KvFlowStore::new(kv), clock)
        .expect("d2");
    assert_eq!(
        d2.active_window().await.expect("win").as_deref(),
        Some("out.in.leaf")
    );
    d2.press_handle(&leaf_done_handle)
        .await
        .expect("finish inner after restart");
    assert_eq!(
        d2.active_window().await.expect("win").as_deref(),
        Some("out.mid")
    );
    d2.press("DoneMid").await.expect("finish outer");
    assert_eq!(
        d2.active_window().await.expect("win").as_deref(),
        Some("top")
    );
    assert_eq!(
        d2.state().await.expect("st"),
        Some(String::from("got:from_leaf:deep_val"))
    );
    assert_eq!(d2.message_id().await.expect("m"), Some(msg_id));

    let _ = bool_response(); // verify mock export
}

// ===========================================================================
// 10. Wave 3A T3 & D5 AC 5 regression coverage (send_photo, EditLive stale,
//     StubClient IDs, permission guards, /cancel, subdialog chaining, graphs)
// ===========================================================================

#[tokio::test]
async fn t3_ac1_send_photo_end_to_end() {
    let photo_dlg =
        Dialog::<Vec<String>, Client<Mock>, (), String>::builder("photo_upload", |_| Vec::new())
            .window(
                Window::new(
                    "ask",
                    |_, _| RenderedWindow::new(RichText::plain("Send photo"), vec![]),
                    |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
                )
                .on_message(|st: Vec<String>, msg, _| {
                    Box::pin(async move {
                        if let MessageInput::Photo { file_ids, .. } = msg {
                            Ok(DialogAction::goto("done", file_ids))
                        } else {
                            Ok(DialogAction::stay(st))
                        }
                    })
                }),
            )
            .window(Window::new(
                "done",
                |st: &Vec<String>, _| {
                    RenderedWindow::new(RichText::plain(format!("Got {}", st.len())), vec![])
                },
                |st, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
            ))
            .initial("ask")
            .build()
            .expect("photo dialog");

    let mut photo_ui = DialogDriver::new(photo_dlg, ()).expect("photo driver");
    photo_ui.start().await.expect("start photo");
    photo_ui
        .send_photo(vec![String::from("small_1"), String::from("large_2")])
        .await
        .expect("send photo");
    assert_eq!(
        photo_ui.active_window().await.expect("win").as_deref(),
        Some("done")
    );
    assert_eq!(
        photo_ui.state().await.expect("st"),
        Some(vec![String::from("small_1"), String::from("large_2")])
    );
}

#[tokio::test]
async fn t3_ac1_press_on_message_across_edit_live_edits() {
    let slots_dlg = Dialog::<String, Client<Mock>, (), String>::builder("slots", |_| String::new())
        .show_mode(ShowMode::EditLive)
        .window(Window::new(
            "time",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("Pick time"),
                    vec![vec![
                        DialogButton::action_arg("17:00", "pick", "17:00"),
                        DialogButton::action_arg("18:30", "pick", "18:30"),
                    ]],
                )
            },
            |_, ev, _| {
                Box::pin(
                    async move { Ok(DialogAction::goto("confirm", ev.arg.unwrap_or_default())) },
                )
            },
        ))
        .window(Window::new(
            "confirm",
            |st: &String, _| {
                RenderedWindow::new(
                    RichText::plain(format!("Picked {st}")),
                    vec![vec![DialogButton::action("Confirm", "ok")]],
                )
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
        ))
        .initial("time")
        .build()
        .expect("slots");

    let mut ui = DialogDriver::new(slots_dlg, ()).expect("slots drv");
    ui.start().await.expect("start slots");
    let old = ui.message_id().await.expect("mid").expect("live");
    ui.press("17:00").await.expect("pick 17:00");
    assert_eq!(ui.message_id().await.expect("mid"), Some(old));
    assert!(matches!(
        ui.press("18:30").await,
        Err(DriverError::ButtonNotFound { .. })
    ));
    ui.press_on_message(old, "18:30")
        .await
        .expect("press historical label on EditLive message");
    ui.expect_stale();
    assert_eq!(ui.last_callback_answer_text().as_deref(), Some("⏳"));
}

#[tokio::test]
async fn t3_ac1_dialog_driver_with_stub_client_records_message_id() {
    let (stub_client, stub_calls) = stub()
        .fallback(|call, idx| StubAction::Respond(interactive_response(call, idx)))
        .build();
    let clock = ManualClock::new(1_000);
    let store = KvFlowStore::new(MemoryStore::new(clock.clone()));
    let stub_dlg =
        Dialog::<String, StubClient, (), String>::builder("stub_menu", |_| String::from("a"))
            .window(Window::new(
                "home",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("val={st}")),
                        vec![vec![DialogButton::action("Flip", "flip")]],
                    )
                },
                |_, _, _| Box::pin(async { Ok(DialogAction::stay(String::from("b"))) }),
            ))
            .initial("home")
            .build()
            .expect("stub dialog");
    let mut stub_ui = DialogDriver::with_store_and_client(
        stub_dlg,
        (),
        stub_client,
        stub_calls.clone(),
        store,
        clock,
    )
    .expect("stub driver");
    stub_ui.start().await.expect("stub start");
    assert_eq!(stub_calls.response_message_id(0), Some(1));
    assert_eq!(stub_calls.response_ok(0), Some(true));
    stub_ui.press("Flip").await.expect("stub flip");
    assert_eq!(stub_ui.state().await.expect("st"), Some(String::from("b")));
}

struct AllowOnlyUser(i64);

impl Plugin<(), FlowError<String>, DriverDeps<Client<Mock>, ()>, Update> for AllowOnlyUser {
    async fn handle(
        &self,
        ctx: Context<'_, (), DriverDeps<Client<Mock>, ()>, Update>,
    ) -> Result<Change<()>, FlowError<String>> {
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Ok(Change::Pass);
        };
        if view.initiator().and_then(Initiator::user_id) == Some(self.0) {
            return Ok(Change::Pass);
        }
        if let Some(cb) = view.callback_query() {
            let _ = ctx
                .deps
                .api
                .execute(AnswerCallbackQuery::new(cb.id.clone()).text("Forbidden"))
                .await;
            return Ok(Change::Handled);
        }
        if let Some(msg) = view.message() {
            let _ = ctx
                .deps
                .api
                .execute(SendMessage::new(msg.chat.id, "Forbidden"))
                .await;
            return Ok(Change::Handled);
        }
        Ok(Change::Pass)
    }
}

struct ProgramAllowOnlyUser(i64);

impl Plugin<(), FlowError<String>, Client<Mock>, Update> for ProgramAllowOnlyUser {
    async fn handle(
        &self,
        ctx: Context<'_, (), Client<Mock>, Update>,
    ) -> Result<Change<()>, FlowError<String>> {
        let Ok(view) = UpdateView::parse(ctx.update) else {
            return Ok(Change::Pass);
        };
        if view.initiator().and_then(Initiator::user_id) == Some(self.0) {
            return Ok(Change::Pass);
        }
        if let Some(msg) = view.message() {
            let _ = ctx
                .deps
                .execute(SendMessage::new(msg.chat.id, "Denied"))
                .await;
            return Ok(Change::Handled);
        }
        Ok(Change::Pass)
    }
}

#[tokio::test]
async fn t3_ac2_with_plugin_guard_cancel_command_and_session_isolation() {
    let mut ui = DialogDriver::new(build_settings_dialog(ShowMode::EditLive), ())
        .expect("drv")
        .with_plugin(AllowOnlyUser(10))
        .with_cancel_command("cancel")
        .in_chat(50)
        .as_user(10);

    ui.send_command("/settings").await.expect("user 10 start");
    let u10_mid = ui.message_id().await.expect("mid").expect("live");
    let u10_ru = ui.capture_button("RU").await.expect("cap ru");

    // Unauthorized user 99 in the same chat: no leaked `message_id`, guard intercepts!
    ui.set_user(99);
    assert_eq!(ui.message_id().await.expect("u99 mid"), None);
    assert!(matches!(
        ui.press("RU").await,
        Err(DriverError::NoLiveMessage { .. })
    ));
    ui.send_command("/settings").await.expect("u99 blocked");
    assert_eq!(ui.state().await.expect("u99 state"), None);
    assert_eq!(ui.last_turn_calls()[0].body["text"], "Forbidden");

    ui.press_handle(&u10_ru).await.expect("u99 cb blocked");
    assert_eq!(ui.last_callback_answer_text().as_deref(), Some("Forbidden"));

    // Different chat for user 10: isolated from chat 50!
    ui.set_user(10);
    ui.set_chat(51);
    assert_eq!(ui.message_id().await.expect("chat 51 mid"), None);

    // Back to chat 50 as user 10: dialog intact, `/cancel` closes it cleanly.
    ui.set_chat(50);
    assert_eq!(ui.message_id().await.expect("chat 50 mid"), Some(u10_mid));
    assert_eq!(
        ui.state().await.expect("u10 st").expect("active").lang,
        "en"
    );
    ui.send_command("/cancel").await.expect("slash cancel");
    assert_eq!(ui.state().await.expect("closed st"), None);
    assert_eq!(ui.message_id().await.expect("closed mid"), None);
}

#[tokio::test]
async fn t3_ac2_for_program_runs_production_bot_guard() {
    let (p_client, p_calls) = text_client();
    let p_clock = ManualClock::new(1_000);
    let p_engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(p_clock.clone())),
        p_clock,
    ));
    let dlg = build_settings_dialog(ShowMode::EditLive);
    let mut p_reg = FlowRegistry::new(Arc::clone(&p_engine), "prog-bot");
    attach_on_command(&mut p_reg, "settings", &dlg).expect("attach");
    p_reg.register_cancel_command("cancel");
    let p_reg = Arc::new(p_reg);
    let flow_plugin = FlowRegistryPlugin::new(
        Arc::clone(&p_reg),
        |ctx: &Context<'_, (), Client<Mock>, Update>, bot_key: &str, _sk: &str| {
            DialogCtx::from_update(ctx.deps.clone(), (), ctx.update, ctx.scope(), "en", bot_key)
                .expect("chat update")
        },
    );
    let program = Bot::<(), FlowError<String>, Client<Mock>>::new(p_client.clone())
        .plugin(ProgramAllowOnlyUser(10))
        .plugin(flow_plugin);
    let mut p_ui = DialogDriver::for_program(dlg, (), p_client, p_calls, p_reg, program, || ())
        .in_chat(60)
        .as_user(99);
    p_ui.send_command("/settings").await.expect("denied");
    assert_eq!(p_ui.state().await.expect("st"), None);
    assert_eq!(p_ui.last_turn_calls()[0].body["text"], "Denied");
    p_ui.set_user(10);
    p_ui.send_command("/settings").await.expect("allowed");
    assert!(p_ui.state().await.expect("st").is_some());
}

#[tokio::test]
async fn t3_ac1_press_action_parses_window_and_widget_callbacks_strictly() {
    let act_dlg =
        Dialog::<(String, i64), Client<Mock>, (), String>::builder("act", |_| (String::new(), 2))
            .window(
                Window::new(
                    "w",
                    |_, rctx| {
                        let n = counter_value(&rctx.widget_store("w", "guests"), 2);
                        RenderedWindow::new(
                            RichText::plain(format!("guests={n}")),
                            vec![vec![DialogButton::action_arg("Detail", "open", "bar:baz")]],
                        )
                    },
                    |mut st: (String, i64), ev, ctx| {
                        Box::pin(async move {
                            let n = counter_value(&ctx.widget_store("w", "guests"), 2);
                            st.0 = format!("{}:{:?}", ev.action_id, ev.arg);
                            st.1 = n;
                            Ok(DialogAction::stay(st))
                        })
                    },
                )
                .widget(counter("guests", 1, 8, 1, 2)),
            )
            .initial("w")
            .build()
            .expect("act dlg");

    let mut act_ui = DialogDriver::new(act_dlg, ()).expect("act drv");
    act_ui.start().await.expect("start act");
    assert!(matches!(
        act_ui.press_action("baz", None).await,
        Err(DriverError::ActionNotFound { .. })
    ));
    assert!(matches!(
        act_ui.press_action("bar:baz", None).await,
        Err(DriverError::ActionNotFound { .. })
    ));
    act_ui
        .press_action("guests:inc", None)
        .await
        .expect("short widget action");
    act_ui
        .press_action("w:guests:inc", None)
        .await
        .expect("full widget action");
    act_ui
        .press_action("open", Some("bar:baz"))
        .await
        .expect("window action with colon arg");
    assert_eq!(
        act_ui.state().await.expect("st"),
        Some((String::from("open:Some(\"bar:baz\")"), 4))
    );
}

fn build_text_child_dialog(
    id: &'static str,
    init_val: &'static str,
) -> Dialog<String, Client<Mock>, (), String> {
    Dialog::<String, Client<Mock>, (), String>::builder(id, move |_| String::from(init_val))
        .window(
            Window::new(
                "step",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("Child:{st}")),
                        vec![vec![DialogButton::action("Finish", "done")]],
                    )
                },
                |st, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
            )
            .on_text(|_, text, _| Box::pin(async move { Ok(DialogAction::stay(text)) })),
        )
        .initial("step")
        .build()
        .expect("child")
}

#[tokio::test]
async fn t3_d5_ac5_subdialog_chaining_and_unhandled_child_return() {
    let sub_a = build_text_child_dialog("sub_a", "a0");
    let sub_b = build_text_child_dialog("sub_b", "b0");
    let sub_plain = build_text_child_dialog("sub_plain", "p0");

    let parent =
        Dialog::<String, Client<Mock>, (), String>::builder("chain", |_| String::from("init"))
            .window(Window::new(
                "main",
                |st: &String, _| {
                    RenderedWindow::new(
                        RichText::plain(format!("Main:{st}")),
                        vec![vec![
                            DialogButton::action("Chain", "chain"),
                            DialogButton::action("Plain", "plain"),
                        ]],
                    )
                },
                |st, ev, _| {
                    Box::pin(async move {
                        match ev.action_id.as_str() {
                            "chain" => Ok(DialogAction::start_sub("sub_a", BTreeMap::new(), st)),
                            "plain" => {
                                Ok(DialogAction::start_sub("sub_plain", BTreeMap::new(), st))
                            }
                            _ => Ok(DialogAction::stay(st)),
                        }
                    })
                },
            ))
            .subdialog(&sub_a, |_, _| String::from("a0"))
            .subdialog(&sub_b, |_, _| String::from("b0"))
            .subdialog(&sub_plain, |_, _| String::from("p0"))
            .on_sub_result("main", &sub_a, |_, res_a, _| {
                Box::pin(
                    async move { Ok(DialogAction::start_sub("sub_b", BTreeMap::new(), res_a)) },
                )
            })
            .on_sub_result("main", &sub_b, |prev_a, res_b, _| {
                Box::pin(async move { Ok(DialogAction::stay(format!("{prev_a}+{res_b}"))) })
            })
            .initial("main")
            .build()
            .expect("parent");

    let mut ui = DialogDriver::new(parent, ()).expect("chain drv");
    ui.start().await.expect("start");

    // 1. Chain child form `sub_b` directly from `on_sub_result` of `sub_a`.
    ui.press("Chain").await.expect("open sub_a");
    assert_eq!(
        ui.active_window().await.expect("w").as_deref(),
        Some("sub_a.step")
    );
    ui.send_text("alpha").await.expect("alpha");
    ui.press("Finish")
        .await
        .expect("finish sub_a -> enter sub_b");
    assert_eq!(
        ui.active_window().await.expect("w").as_deref(),
        Some("sub_b.step")
    );
    ui.send_text("beta").await.expect("beta");
    ui.press("Finish").await.expect("finish sub_b -> main");
    assert_eq!(
        ui.active_window().await.expect("w").as_deref(),
        Some("main")
    );
    assert_eq!(
        ui.state().await.expect("st"),
        Some(String::from("alpha+beta"))
    );

    // 2. Return from child form `sub_plain` without any registered `on_sub_result` handler.
    ui.press("Plain").await.expect("open sub_plain");
    assert_eq!(
        ui.active_window().await.expect("w").as_deref(),
        Some("sub_plain.step")
    );
    ui.press("Finish").await.expect("finish sub_plain -> main");
    assert_eq!(
        ui.active_window().await.expect("w").as_deref(),
        Some("main")
    );
    assert_eq!(
        ui.state().await.expect("st"),
        Some(String::from("alpha+beta"))
    );
}

fn nested_subflow_meta(name: &str, child: Option<FlowGraphMetadata>) -> FlowGraphMetadata {
    let subflows = child
        .into_iter()
        .map(|sub| (String::from("s"), sub, String::from("s")))
        .collect();
    FlowGraphMetadata {
        name: name.to_owned(),
        initial_step: String::from("s"),
        steps: vec![String::from("s")],
        conditionals: vec![],
        parallels: vec![],
        subflows,
        declared_transitions: vec![],
    }
}

#[test]
fn t3_graph_of_flow_metadata_subflow_return_scoping_and_truncation() {
    let sub_meta = FlowGraphMetadata {
        name: String::from("verify"),
        initial_step: String::from("check"),
        steps: vec![String::from("check")],
        conditionals: vec![],
        parallels: vec![],
        subflows: vec![],
        declared_transitions: vec![DeclaredTransition {
            from: String::from("check"),
            targets: vec![DeclaredTarget::ToComplete],
        }],
    };
    let root_meta = FlowGraphMetadata {
        name: String::from("order"),
        initial_step: String::from("start"),
        steps: vec![
            String::from("start"),
            String::from("mid"),
            String::from("done"),
        ],
        conditionals: vec![],
        parallels: vec![],
        subflows: vec![
            (String::from("start"), sub_meta.clone(), String::from("mid")),
            (String::from("mid"), sub_meta.clone(), String::from("done")),
        ],
        declared_transitions: vec![DeclaredTransition {
            from: String::from("done"),
            targets: vec![DeclaredTarget::ToComplete],
        }],
    };
    let flow_graph = of_flow_metadata(&root_meta);
    assert!(!flow_graph.truncated);
    assert!(
        flow_graph.unreached.is_empty(),
        "subflow return steps must be reachable: {:?}",
        flow_graph.unreached
    );
    assert!(
        flow_graph
            .edges
            .iter()
            .any(|e| e.from == "verify@start.check" && e.to == "verify@start.__return")
    );
    assert!(
        flow_graph
            .edges
            .iter()
            .any(|e| e.from == "verify@mid.__return" && e.to == "done")
    );

    let l3 = nested_subflow_meta("l3", Some(sub_meta));
    let l2 = nested_subflow_meta("l2", Some(l3));
    let l1 = nested_subflow_meta("l1", Some(l2));
    let deep_root = nested_subflow_meta("root", Some(l1));
    assert!(of_flow_metadata(&deep_root).truncated);
}

#[test]
fn t3_graph_dot_and_mermaid_markers_escaping_and_dangling_ids() {
    let annotated = Graph {
        name: String::from("esc\r\npipe"),
        nodes: vec![
            Node {
                id: String::from("__entry"),
                label: String::from("entry"),
                kind: NodeKind::Entry,
                group: None,
            },
            Node {
                id: String::from("a"),
                label: String::from("A|B\r\nC"),
                kind: NodeKind::Step,
                group: None,
            },
            Node {
                id: String::from("dead"),
                label: String::from("Dead"),
                kind: NodeKind::Step,
                group: None,
            },
        ],
        edges: vec![
            Edge {
                from: String::from("__entry"),
                to: String::from("a"),
                label: String::from("go|now\r"),
                kind: EdgeKind::Declared,
            },
            Edge {
                from: String::from("a"),
                to: String::from("dangling:raw|id"),
                label: String::from("x"),
                kind: EdgeKind::Probed,
            },
        ],
        truncated: true,
        unreached: vec![String::from("dead")],
    };
    let dot = to_dot(&annotated);
    assert!(dot.contains("// unreached: dead"), "{dot}");
    assert!(dot.contains("// truncated: probe limit reached"), "{dot}");
    assert!(dot.contains("\\r"), "{dot}");
    assert!(
        dot.contains("style=\"rounded,dashed\", color=\"#cc4444\""),
        "{dot}"
    );

    let mermaid = to_mermaid(&annotated);
    assert!(mermaid.contains("%% unreached: dead"), "{mermaid}");
    assert!(mermaid.contains("classDef unreached"), "{mermaid}");
    assert!(mermaid.contains("class n2 unreached"), "{mermaid}");
    assert!(
        mermaid.contains("%% truncated: probe limit reached"),
        "{mermaid}"
    );
    assert!(mermaid.contains("A#124;B  C"), "{mermaid}");
    assert!(mermaid.contains("go#124;now "), "{mermaid}");
    assert!(
        !mermaid.contains("dangling:raw|id"),
        "dangling endpoint must receive safe n{{idx}} ID: {mermaid}"
    );
    assert!(mermaid.contains("n1 -->|\"x\"| n3"), "{mermaid}");
}

#[tokio::test]
async fn t3_graph_subdialog_probing_feeds_done_states_to_on_sub_result() {
    let child = Dialog::<String, Client<Mock>, (), String>::builder("ch", |_| String::new())
        .window(Window::new(
            "pick",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("Pick"),
                    vec![vec![DialogButton::action("Ready", "ready")]],
                )
            },
            |_, _, _| Box::pin(async { Ok(DialogAction::goto("finish", String::from("ready"))) }),
        ))
        .window(Window::new(
            "finish",
            |_, _| {
                RenderedWindow::new(
                    RichText::plain("Finish"),
                    vec![vec![DialogButton::action("Done", "done")]],
                )
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::done(st)) }),
        ))
        .initial("pick")
        .build()
        .expect("child");
    let parent = Dialog::<(), Client<Mock>, (), String>::builder("par", |_| ())
        .window(Window::new(
            "menu",
            |(), _| {
                RenderedWindow::new(
                    RichText::plain("Menu"),
                    vec![vec![DialogButton::action("Open", "open")]],
                )
            },
            |(), _, _| Box::pin(async { Ok(DialogAction::start_sub("ch", BTreeMap::new(), ())) }),
        ))
        .window(Window::new(
            "unlocked",
            |(), _| RenderedWindow::new(RichText::plain("Unlocked"), vec![]),
            |(), _, _| Box::pin(async { Ok(DialogAction::done(())) }),
        ))
        .subdialog(&child, |(), _| String::new())
        .on_sub_result("menu", &child, |(), res, _| {
            Box::pin(async move {
                if res == "ready" {
                    Ok(DialogAction::goto("unlocked", ()))
                } else {
                    Ok(DialogAction::stay(()))
                }
            })
        })
        .initial("menu")
        .build()
        .expect("parent");
    let (client, _calls) = text_client();
    let ctx = DialogCtx::background(client, (), ChatTarget::new(1), "en", "b", "s");
    let graph = of_dialog(&parent, &ctx).await;
    assert!(
        graph.unreached.is_empty(),
        "unlocked window should be reached via probed child Done state: {:?}",
        graph.unreached
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.from == "menu" && e.to == "unlocked")
    );
}
