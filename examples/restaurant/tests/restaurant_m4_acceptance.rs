//! End-to-end `M4` restaurant acceptance suite (`parity.md#restaurant` steps 1–8,
//! `AC-D2.6`, `AC-D2.7`, `AC-D4`, `AC-D5`, `AC-E3.4`, and all 8 Telega restaurant snapshots).

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, abort};
use std::sync::{Arc, Mutex};

use insta::assert_snapshot;
use pretty_assertions::assert_eq;
use relega_core::messaging::AckStatus;
use relega_flow::dialog::engine::dialog_flow_name;
use relega_flow::dialog::render::format_callback_data;
use relega_flow::dialog::types::{DialogCtx, widget_store_key};
use relega_flow::dialog::widget::{multiselect_values, radio_value};
use relega_flow::{
    ConfirmAdmitOutcome, ConfirmCommand, DurableFlowDecision, DurableFlowDriver, FlowInstance,
    JsonCodec, KvFlowStore, WaitKind,
};
use relega_restaurant::db::{GuestProfile, RestaurantDb, Zone};
use relega_restaurant::dialogs::{
    AddressState, BookingState, CrashHook, RestaurantDeps, booking_dialog, booking_operation_key,
    menu_dialog, open_bookings_list, registration_dialog, registration_operation_key,
    render_address_street_frame, render_booking_confirm_frame, render_menu_categories_frame,
    render_menu_items_frame, switch_language,
};
use relega_restaurant::i18n::{
    Locale, commands_for_locale, load_catalog_from_dir, restaurant_catalog, startup_commands,
};
use relega_restaurant::menu::MenuCatalog;
use relega_sqlite::{CrashPoint, SqliteDurableHost, SqliteStore};
use relega_storage::{DurableError, EffectStatus, ManualClock, MemoryStore};
use relega_testing::dialog_driver::{DialogDriver, media_client, text_client};
use relega_testing::graph::{of_dialog, of_dialog_probing, to_mermaid};
use relega_testing::mock::{Call, interactive_client, interactive_response, stateful_client};
use relega_testing::render::window_frame;
use relega_types::target::ChatTarget;
use serde_json::Value;
use tempfile::tempdir;

const CHILD_TEST: &str = "restaurant_dialog_crash_child_entrypoint";
const BOT_KEY: &str = "test-bot";
const CHAT_ID: i64 = -100;
const USER_A: i64 = 1;
const USER_B: i64 = 2;

fn session_key(chat: i64, user: i64) -> String {
    format!("cs:{chat}:{user}")
}

fn last_edit_message_text(calls: &[Call]) -> Option<String> {
    calls
        .iter()
        .rev()
        .find(|c| c.method == "editMessageText")
        .and_then(|c| c.body.get("text").and_then(Value::as_str))
        .map(ToOwned::to_owned)
}

fn last_rendered_buttons(calls: &[Call]) -> Vec<(String, String)> {
    let Some(call) = calls.iter().rev().find(|c| {
        matches!(
            c.method,
            "editMessageText" | "sendMessage" | "sendPhoto" | "editMessageReplyMarkup"
        )
    }) else {
        return Vec::new();
    };
    let Some(rows) = call
        .body
        .get("reply_markup")
        .and_then(|rm| rm.get("inline_keyboard"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        if let Some(cols) = row.as_array() {
            for btn in cols {
                if let (Some(text), Some(data)) = (
                    btn.get("text").and_then(Value::as_str),
                    btn.get("callback_data").and_then(Value::as_str),
                ) {
                    out.push((text.to_owned(), data.to_owned()));
                }
            }
        }
    }
    out
}

fn assert_set_my_commands_called(calls: &[Call], expected_lang: &str, expected_book_substr: &str) {
    let cmd_call = calls
        .iter()
        .rev()
        .find(|c| c.method == "setMyCommands")
        .expect("switch_language must call setMyCommands");
    assert_eq!(
        cmd_call.body.get("language_code").and_then(Value::as_str),
        Some(expected_lang)
    );
    let commands = cmd_call
        .body
        .get("commands")
        .and_then(Value::as_array)
        .expect("setMyCommands commands array");
    assert!(
        commands.iter().any(|item| {
            item.get("command").and_then(Value::as_str) == Some("book")
                && item
                    .get("description")
                    .and_then(Value::as_str)
                    .is_some_and(|desc| desc.contains(expected_book_substr))
        }),
        "expected localized /book description containing `{expected_book_substr}`, got: {commands:?}"
    );
}

fn snapshot_sample_booking() -> BookingState {
    BookingState {
        booking_id: String::from("b-snap"),
        guest_name: String::from("Anya"),
        date: String::from("2024-12-25"),
        time_slot: String::from("19:30"),
        guests: 4,
        zone: Zone::Terrace,
        extras: vec![String::from("birthday_cake"), String::from("flowers")],
        delivery_address: Some(String::from("Springfield, Evergreen Terrace 742")),
        error_key: None,
    }
}

fn spawn_crash_child(db_path: &Path, scenario: &str, extra: &[(&str, &str)]) {
    let exe = env::current_exe().expect("current test exe");
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .env("RESTAURANT_CHILD_DB", db_path)
        .env("RESTAURANT_CHILD_SCENARIO", scenario)
        .arg("--exact")
        .arg(CHILD_TEST)
        .arg("--nocapture");
    for &(k, v) in extra {
        cmd.env(k, v);
    }
    let output = cmd.output().expect("spawn child process");
    assert!(
        !output.status.success(),
        "expected child process to abort in `{scenario}`, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[tokio::test]
async fn restaurant_dialog_crash_child_entrypoint() {
    let Ok(db_str) = env::var("RESTAURANT_CHILD_DB") else {
        return;
    };
    let scenario = env::var("RESTAURANT_CHILD_SCENARIO").expect("scenario");

    match scenario.as_str() {
        "mid_address_subdialog_crash" => run_mid_address_subdialog_crash(&db_str).await,
        "before_commit" => run_dialog_confirm_crash(&db_str, CrashHook::BeforeDomainCommit).await,
        "after_commit_before_delete" => {
            run_dialog_confirm_crash(&db_str, CrashHook::AfterDomainCommitBeforeFormDelete).await;
        }
        "after_delete_before_notify" => {
            run_dialog_confirm_crash(&db_str, CrashHook::AfterFormDeleteBeforeNotify).await;
        }
        "after_notify_lost_response" => run_durable_lost_notify_crash(&db_str),
        "msg5_confirm_wins_then_crash" => run_msg5_race_crash(&db_str).await,
        other => panic!("unknown child crash scenario: {other}"),
    }
}

async fn run_mid_address_subdialog_crash(db_path: &str) {
    let clock = ManualClock::new(10_000);
    let kv = SqliteStore::open_with_table_and_clock(db_path, "relega_kv", clock.clone())
        .expect("child open sqlite");
    let db = RestaurantDb::new(kv.clone());
    let deps = RestaurantDeps::new(db.clone());
    let (client, calls) = media_client();
    let mut driver = DialogDriver::with_store_and_client(
        booking_dialog(Arc::clone(&deps.i18n)),
        deps.clone(),
        client.clone(),
        calls,
        KvFlowStore::new(kv),
        clock,
    )
    .expect("child booking driver")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_locale("en");

    let sk_a = session_key(CHAT_ID, USER_A);
    driver.start().await.expect("start booking");
    driver.send_text("2026-12-25").await.expect("enter date");

    // Persist RU locale in SQLite, update bot commands, and refresh the active dialog.
    let lang_ctx =
        DialogCtx::background(client, deps, ChatTarget::new(CHAT_ID), "en", BOT_KEY, &sk_a);
    let refreshed = switch_language(driver.registry(), &lang_ctx, Locale::Ru)
        .await
        .expect("switch language to ru");
    assert_eq!(refreshed, 1);
    driver.set_locale("ru");
    assert!(driver.refresh().await.expect("sync ru keyboard"));

    driver.press("›").await.expect("page 2");
    driver.press("20:00").await.expect("slot 20:00");
    driver.press("+").await.expect("guests 3");
    driver.press("+").await.expect("guests 4");
    driver.press("Далее →").await.expect("to prefs");
    driver.press("● 🌿 Терраса").await.expect("pick terrace");
    driver
        .press("☐ 🎂 Праздничный торт")
        .await
        .expect("pick cake");
    driver
        .press("☐ 🪟 Столик у окна")
        .await
        .expect("pick window");
    driver.press("✓ Готово").await.expect("to confirm");
    driver
        .press("🏠 Указать адрес доставки")
        .await
        .expect("open address subdialog");
    assert_eq!(
        driver.active_window().await.expect("win").as_deref(),
        Some("delivery_address.city")
    );
    driver.send_text("Moscow").await.expect("enter city");
    assert_eq!(
        driver.active_window().await.expect("win").as_deref(),
        Some("delivery_address.street")
    );
    assert_eq!(
        db.locale_for(BOT_KEY, &sk_a).await.expect("locale"),
        Some(Locale::Ru)
    );
    abort();
}

async fn run_dialog_confirm_crash(db_path: &str, hook: CrashHook) {
    let sends_marker = env::var("RESTAURANT_CHILD_SENDS_FILE").ok();
    let clock = ManualClock::new(20_000);
    let kv = SqliteStore::open_with_table_and_clock(db_path, "relega_kv", clock.clone())
        .expect("child open sqlite");
    let deps = RestaurantDeps::new(RestaurantDb::new(kv.clone())).with_crash(Some(hook));
    let (client, calls) = stateful_client(move |call, idx| {
        if call.method == "sendMessage"
            && let Some(path) = &sends_marker
        {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .expect("open sends marker");
            let text = call.body.get("text").and_then(Value::as_str).unwrap_or("");
            writeln!(file, "{text}").expect("write sends marker");
        }
        interactive_response(call, idx)
    });
    let mut driver = DialogDriver::with_store_and_client(
        booking_dialog(Arc::clone(&deps.i18n)),
        deps,
        client,
        calls,
        KvFlowStore::new(kv),
        clock,
    )
    .expect("child driver")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_starting_update_id(500);

    let data = driver
        .instance_data()
        .await
        .expect("load data")
        .expect("active confirm dialog");
    let live_id = data.live_message.expect("live msg").message_id;
    let payload = format_callback_data("booking", "confirm", data.render_revision, "book", None);
    let _ = driver.press_data_on_message(live_id, payload).await;
}

fn run_durable_lost_notify_crash(db_path: &str) {
    let marker = env::var("RESTAURANT_SENT_MARKER").expect("sent marker path");
    let clock = ManualClock::new(30_000);
    let host = SqliteDurableHost::open_with_clock(db_path, clock).expect("child durable");
    let address = "flow:restaurant:notify:user-a";
    let actor = host
        .claim_owner(address, "worker-notify", 2)
        .expect("claim");
    let effect = host
        .claim_next_effect(address, "worker-notify", actor.owner_epoch)
        .expect("claim effect")
        .expect("pending notification effect");
    // Remote Telegram API accepted sendMessage, then process crashes BEFORE marking Delivered.
    fs::write(&marker, &effect.payload).expect("write sent marker");
    abort();
}

async fn run_msg5_race_crash(db_path: &str) {
    // At exact equality `20_000 == wait_timeout_at_ms`, strict `>` (`AC-D2.4`) means
    // the flow is still active so `confirm` wins the commit right before `abort()`.
    let clock = ManualClock::new(20_000);
    let host = SqliteDurableHost::open_with_clock(db_path, clock.clone()).expect("child durable");
    let address = "flow:restaurant:race:user-a";
    let codec = JsonCodec::<BookingState>::new();
    host.arm_crash_point(Some(CrashPoint::AfterCompletionCommit));
    let driver = DurableFlowDriver::new(host, clock);
    let _ = driver
        .process_next::<BookingState, _>(address, "worker-race-1", 1, &codec)
        .await;
}

/// Seed a registered guest profile and the Booking Dialog at `confirm` in a real SQLite file.
async fn seed_booking_dialog_to_confirm(db_path: &Path) -> (String, String, i64) {
    let clock = ManualClock::new(10_000);
    let kv = SqliteStore::open_with_table_and_clock(db_path, "relega_kv", clock.clone())
        .expect("open sqlite");
    let db = RestaurantDb::new(kv.clone());
    let sk_a = session_key(CHAT_ID, USER_A);
    let reg_id = format!("{BOT_KEY}:{sk_a}");
    let _ = db
        .commit_profile_once(&GuestProfile {
            bot_key: String::from(BOT_KEY),
            session_key: sk_a,
            operation_key: registration_operation_key(&reg_id),
            name: String::from("Anya"),
            phone: String::from("+15551234567"),
            email: String::from("anya@bistro.example"),
            locale: Locale::En,
        })
        .await
        .expect("seed guest profile");
    let deps = RestaurantDeps::new(db);
    let (client, calls) = interactive_client();

    let mut ui = DialogDriver::with_store_and_client(
        booking_dialog(Arc::clone(&deps.i18n)),
        deps,
        client,
        calls,
        KvFlowStore::new(kv),
        clock,
    )
    .expect("driver")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_locale("en");

    ui.start().await.expect("start booking");
    ui.send_text("2026-12-25").await.expect("date");
    ui.press("›").await.expect("page 2");
    ui.press("20:30").await.expect("slot 20:30");
    ui.press("+").await.expect("guests 3");
    ui.press("+").await.expect("guests 4");
    ui.press("Continue →").await.expect("to prefs");
    ui.press("☐ 🎂 Birthday cake").await.expect("toggle cake");
    ui.press("✓ Confirm").await.expect("to confirm");

    assert_eq!(
        ui.active_window().await.expect("win").as_deref(),
        Some("confirm")
    );
    let st = ui.state().await.expect("st").expect("active state");
    let op_key = booking_operation_key(&st.booking_id);
    let live_id = ui.message_id().await.expect("mid").expect("live");
    (st.booking_id, op_key, live_id)
}

// ===========================================================================
// 1. All 8 Restaurant UI & Graph Snapshots (Telega 06-restaurant-booking parity)
// ===========================================================================

#[tokio::test]
async fn restaurant_eight_ui_and_graph_snapshots() {
    let locales_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    let i18n = load_catalog_from_dir(&locales_dir).expect("load locales/ from disk");

    // Verify startup `setMyCommands` covers default + en + ru (`AC-E3.4`).
    let startup_cmds = startup_commands(&i18n);
    assert_eq!(startup_cmds.len(), 3);
    let ru_cmds = commands_for_locale(&i18n, "ru");
    assert_eq!(ru_cmds.language_code.as_deref(), Some("ru"));
    assert!(
        ru_cmds
            .commands
            .iter()
            .any(|c| c.command == "book" && c.description.contains("Забронировать"))
    );

    // 1-2. booking_confirm_frame_{en,ru}
    let sample_booking = snapshot_sample_booking();
    assert_snapshot!(
        "booking_confirm_frame_en",
        window_frame(&render_booking_confirm_frame(&sample_booking, "en", &i18n))
    );
    assert_snapshot!(
        "booking_confirm_frame_ru",
        window_frame(&render_booking_confirm_frame(&sample_booking, "ru", &i18n))
    );

    // 3-4. booking_address_street_frame_{en,ru}
    assert_snapshot!(
        "booking_address_street_frame_en",
        window_frame(&render_address_street_frame(
            &AddressState {
                city: String::from("Springfield"),
                ..AddressState::default()
            },
            "en",
            &i18n
        ))
    );
    assert_snapshot!(
        "booking_address_street_frame_ru",
        window_frame(&render_address_street_frame(
            &AddressState {
                city: String::from("Спрингфилд"),
                ..AddressState::default()
            },
            "ru",
            &i18n
        ))
    );

    // 5-6. menu_categories_frame_en & menu_items_frame_en
    let catalog = MenuCatalog::sample();
    assert_snapshot!(
        "menu_categories_frame_en",
        window_frame(&render_menu_categories_frame(
            &catalog.categories(),
            "en",
            &i18n
        ))
    );
    assert_snapshot!(
        "menu_items_frame_en",
        window_frame(&render_menu_items_frame("Appetizers", "en", &i18n))
    );

    // 7-8. booking_dialog_graph (probed for full connected graph) & menu_dialog_graph
    let clock = ManualClock::new(1_000);
    let mem = MemoryStore::new(clock);
    let deps = RestaurantDeps::new(RestaurantDb::new(mem));
    let graph_i18n = Arc::clone(&deps.i18n);
    let graph_menu = Arc::clone(&deps.menu);
    let (client, _calls) = text_client();
    let probe_ctx = DialogCtx::background(client, deps, ChatTarget::new(1), "en", BOT_KEY, "s");

    let seeded_confirm_state = BookingState {
        booking_id: String::from("b-graph"),
        guest_name: String::from("Anya"),
        date: String::from("2026-12-25"),
        time_slot: String::from("19:30"),
        guests: 4,
        zone: Zone::Terrace,
        ..BookingState::default()
    };
    let probe_texts = [
        String::from("2026-12-25"),
        String::from("Moscow"),
        String::from("Tverskaya 1"),
    ];
    let book_dlg = booking_dialog(Arc::clone(&graph_i18n));
    let book_graph = of_dialog_probing(
        &book_dlg,
        &probe_ctx,
        &[seeded_confirm_state],
        &probe_texts,
        1024,
    )
    .await;
    assert!(
        book_graph.unreached.is_empty(),
        "booking dialog graph must be fully connected, unreached: {:?}",
        book_graph.unreached
    );
    assert!(!book_graph.truncated);
    assert_snapshot!("booking_dialog_graph", to_mermaid(&book_graph));

    let menu_dlg = menu_dialog(graph_i18n, graph_menu);
    let menu_graph = of_dialog(&menu_dlg, &probe_ctx).await;
    assert_snapshot!("menu_dialog_graph", to_mermaid(&menu_graph));
}

// ===========================================================================
// 2. parity.md#restaurant Step 4 & M4 Step 3: Real OS Child-Process abort()
//    Mid-Address Subdialog + SQLite Locale Restore + Parent Confirm Render
// ===========================================================================

#[tokio::test]
async fn parity_restaurant_step_4_os_abort_mid_address_subdialog() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("mid_address_crash.sqlite");
    let sk_a = session_key(CHAT_ID, USER_A);

    spawn_crash_child(&db_path, "mid_address_subdialog_crash", &[]);

    let clock = ManualClock::new(20_000);
    let kv2 = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
        .expect("reopen sqlite after child abort");
    let db2 = RestaurantDb::new(kv2.clone());
    let persisted_locale = db2
        .locale_for(BOT_KEY, &sk_a)
        .await
        .expect("load persisted locale")
        .expect("child persisted RU locale in sqlite");
    assert_eq!(persisted_locale, Locale::Ru);

    let deps2 = RestaurantDeps::new(db2);
    let (client2, calls2) = media_client();
    let mut resumed_ui = DialogDriver::with_store_and_client(
        booking_dialog(Arc::clone(&deps2.i18n)),
        deps2,
        client2,
        calls2,
        KvFlowStore::new(kv2),
        clock,
    )
    .expect("resumed booking driver")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_locale(persisted_locale.code())
    .with_starting_update_id(500);

    assert_eq!(
        resumed_ui.active_window().await.expect("win").as_deref(),
        Some("delivery_address.street")
    );
    resumed_ui
        .send_text("Tverskaya 10")
        .await
        .expect("enter street to complete child subdialog");
    assert_eq!(
        resumed_ui.active_window().await.expect("win").as_deref(),
        Some("confirm")
    );

    let confirm_state = resumed_ui.state().await.expect("st").expect("active state");
    assert_eq!(confirm_state.date, "2026-12-25");
    assert_eq!(confirm_state.time_slot, "20:00");
    assert_eq!(confirm_state.guests, 4);
    assert_eq!(confirm_state.zone, Zone::Terrace);
    assert_eq!(confirm_state.extras, vec!["birthday_cake", "window_seat"]);
    assert_eq!(
        confirm_state.delivery_address.as_deref(),
        Some("Moscow, Tverskaya 10")
    );

    let edit_text = last_edit_message_text(&resumed_ui.last_turn_calls())
        .expect("returning from address subdialog must edit parent confirmation message");
    assert!(edit_text.contains("Подтвердите бронь:"), "got: {edit_text}");
    assert!(edit_text.contains("2026-12-25"), "got: {edit_text}");
    assert!(edit_text.contains("20:00"), "got: {edit_text}");
    assert!(edit_text.contains("Гостей: 4"), "got: {edit_text}");
    assert!(edit_text.contains("Терраса"), "got: {edit_text}");
    assert!(edit_text.contains("Праздничный торт"), "got: {edit_text}");
    assert!(edit_text.contains("Столик у окна"), "got: {edit_text}");
    assert!(
        edit_text.contains("Доставка торта: Moscow, Tverskaya 10"),
        "got: {edit_text}"
    );
}

// ===========================================================================
// 3. parity.md#restaurant Steps 1–5 & 8 (SQLite restart, live DB menu,
//    complete E3 AC 4 live language switch, stale/foreign guards, double
//    confirm, real `/cancel` from confirm, multi-booking uniqueness, clearing extras)
// ===========================================================================

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end sequential parity acceptance flow across steps 1-5 and 8"
)]
async fn parity_restaurant_steps_1_to_5_and_8_sqlite_restart_suite() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("restaurant_parity.sqlite");
    let clock = ManualClock::new(1_000);
    let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
        .expect("open sqlite");
    let db = RestaurantDb::new(kv.clone());
    let i18n = Arc::new(restaurant_catalog());
    let menu = Arc::new(Mutex::new(MenuCatalog::sample()));
    let deps = RestaurantDeps::with_catalog(db.clone(), Arc::clone(&menu), Arc::clone(&i18n));

    let sk_a = session_key(CHAT_ID, USER_A);
    let sk_b = session_key(CHAT_ID, USER_B);

    // ---- Step 1: Unregistered bookings prompt -> Registration retries -> 1 profile -> User B isolated ----
    let prompt = open_bookings_list(&db, &i18n, BOT_KEY, &sk_a, Locale::Ru)
        .await
        .expect("list");
    assert_eq!(prompt, i18n.translate("ru", "common.register_first", &[]));

    let (client, calls) = text_client();
    let mut reg_ui = DialogDriver::with_store_and_client(
        registration_dialog(Arc::clone(&i18n)),
        deps.clone(),
        client,
        calls,
        KvFlowStore::new(kv.clone()),
        clock.clone(),
    )
    .expect("reg ui")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_locale("ru");

    reg_ui.start().await.expect("start reg");
    reg_ui.send_text("А").await.expect("bad name");
    assert_eq!(
        reg_ui.active_window().await.expect("w").as_deref(),
        Some("name")
    );
    reg_ui.send_text("Анна").await.expect("good name");
    reg_ui.send_text("123").await.expect("bad phone");
    assert_eq!(
        reg_ui.active_window().await.expect("w").as_deref(),
        Some("phone")
    );
    reg_ui.send_text("+79991234567").await.expect("good phone");
    reg_ui.send_text("not-email").await.expect("bad email");
    assert_eq!(
        reg_ui.active_window().await.expect("w").as_deref(),
        Some("email")
    );
    reg_ui
        .send_text("anna@bistro.ru")
        .await
        .expect("good email");
    reg_ui
        .press("✅ Подтвердить регистрацию")
        .await
        .expect("confirm reg");
    assert!(reg_ui.state().await.expect("closed").is_none());

    let prof_a = db
        .profile_for(BOT_KEY, &sk_a)
        .await
        .expect("p")
        .expect("exists");
    assert_eq!(prof_a.name, "Анна");
    assert!(db.profile_for(BOT_KEY, &sk_b).await.expect("p").is_none());
    assert_eq!(
        open_bookings_list(&db, &i18n, BOT_KEY, &sk_b, Locale::Ru)
            .await
            .expect("list b"),
        i18n.translate("ru", "common.register_first", &[])
    );

    // ---- Step 2: Switch language (`ru`), Menu Dialog -> localized plural count -> delete dish in live DB ->
    //      refresh shows localized dish_not_found -> Back to `items` omits deleted dish! ----
    db.set_locale(BOT_KEY, &sk_a, Locale::Ru)
        .await
        .expect("set loc");
    let (m_client, m_calls) = text_client();
    let mut menu_ui = DialogDriver::with_store_and_client(
        menu_dialog(Arc::clone(&i18n), Arc::clone(&menu)),
        deps.clone(),
        m_client,
        m_calls,
        KvFlowStore::new(kv.clone()),
        clock.clone(),
    )
    .expect("menu ui")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_locale("ru");

    menu_ui.start().await.expect("start menu");
    menu_ui
        .press("🍖 Основные блюда (12 блюд)")
        .await
        .expect("pick mains with localized plural");
    menu_ui
        .press("Лосось на гриле ($24.00)")
        .await
        .expect("pick salmon");
    assert!(menu_ui.transcript().contains("Лосось на гриле — $24.00"));

    // Delete dish from live DB between renders and refresh!
    assert!(menu.lock().expect("menu lock").remove_dish("salmon"));
    assert!(menu_ui.refresh().await.expect("refresh deleted dish"));
    assert!(
        menu_ui
            .transcript()
            .contains(&i18n.translate("ru", "menu.dish_not_found", &[]))
    );
    menu_ui.press("‹ Назад").await.expect("back to category");
    assert_eq!(
        menu_ui.active_window().await.expect("w").as_deref(),
        Some("items")
    );
    let items_buttons = last_rendered_buttons(&menu_ui.last_turn_calls());
    assert!(
        !items_buttons
            .iter()
            .any(|(label, data)| label.contains("Лосось на гриле") || data.contains("salmon")),
        "deleted dish `salmon` must disappear from `items` keyboard, got: {items_buttons:?}"
    );
    assert!(
        items_buttons
            .iter()
            .any(|(label, data)| label == "Стейк Рибай ($32.00)" && data.contains("ribeye")),
        "remaining dish `ribeye` must stay visible in `items`, got: {items_buttons:?}"
    );
    assert!(
        menu_ui.press("Лосось на гриле ($24.00)").await.is_err(),
        "deleted dish button must no longer be pressable on `items`"
    );

    // ---- Steps 3 & 4 + Complete E3 AC 4 live language switch ----
    let (b_client, b_calls) = media_client();
    let old_msg_id: i64;
    let old_photo_btn;
    {
        let mut book_ui = DialogDriver::with_store_and_client(
            booking_dialog(Arc::clone(&i18n)),
            deps.clone(),
            b_client.clone(),
            b_calls.clone(),
            KvFlowStore::new(kv.clone()),
            clock.clone(),
        )
        .expect("book ui")
        .in_chat(CHAT_ID)
        .as_user(USER_A)
        .with_locale("en");

        book_ui.start().await.expect("start book");
        book_ui
            .send_text("2025-02-29")
            .await
            .expect("invalid non-leap date");
        assert_eq!(
            book_ui.active_window().await.expect("w").as_deref(),
            Some("date")
        );
        let en_err_text =
            last_edit_message_text(&book_ui.last_turn_calls()).expect("en validation banner");
        assert!(
            en_err_text.contains("Use format YYYY-MM-DD"),
            "got: {en_err_text}"
        );

        // E3 AC 4: switch EN -> RU while error banner is active on `date`!
        // Must persist locale, call `setMyCommands`, and translate the active error banner in place.
        let before_err_switch = b_calls.len();
        let err_lang_ctx = DialogCtx::background(
            b_client.clone(),
            deps.clone(),
            ChatTarget::new(CHAT_ID),
            "en",
            BOT_KEY,
            &sk_a,
        );
        assert_eq!(
            switch_language(book_ui.registry(), &err_lang_ctx, Locale::Ru)
                .await
                .expect("switch language on error banner"),
            1
        );
        let err_switch_calls = b_calls.since(before_err_switch);
        assert_set_my_commands_called(&err_switch_calls, "ru", "Забронировать");
        let ru_err_text = last_edit_message_text(&err_switch_calls)
            .expect("switch_language must refresh active date screen");
        assert!(
            ru_err_text.contains("Используйте формат ГГГГ-ММ-ДД"),
            "active error banner must switch to Russian, got: {ru_err_text}"
        );
        assert_eq!(
            book_ui
                .state()
                .await
                .expect("st")
                .expect("some")
                .error_key
                .as_deref(),
            Some("booking.invalid_date")
        );

        // Switch back to EN to verify EN stale toast and EN -> RU widget switch on `prefs`.
        let back_en_ctx = DialogCtx::background(
            b_client.clone(),
            deps.clone(),
            ChatTarget::new(CHAT_ID),
            "ru",
            BOT_KEY,
            &sk_a,
        );
        assert_eq!(
            switch_language(book_ui.registry(), &back_en_ctx, Locale::En)
                .await
                .expect("switch back to en"),
            1
        );
        book_ui.set_locale("en");
        assert!(book_ui.refresh().await.expect("sync en"));

        book_ui.send_text("2026-12-25").await.expect("valid date");
        assert_eq!(
            book_ui.active_window().await.expect("w").as_deref(),
            Some("time")
        );

        // E3 AC 4: capture page-1 button, move to page 2, verify localized EN stale toast!
        let stale_time_btn = book_ui.capture_button("17:00").await.expect("cap 17:00");
        book_ui.press("›").await.expect("time page 2");
        book_ui
            .press_handle(&stale_time_btn)
            .await
            .expect("stale press en");
        book_ui.expect_stale();
        assert_eq!(
            book_ui.last_callback_answer_text().as_deref(),
            Some("This button is no longer active.")
        );

        book_ui.press("20:30").await.expect("slot 20:30");
        book_ui.press("+").await.expect("3 guests");
        book_ui.press("+").await.expect("4 guests");
        book_ui.press("Continue →").await.expect("to prefs en");

        // E3 AC 4: pick `terrace` + `birthday_cake` in English, then switch EN -> RU on open `prefs`!
        book_ui
            .press("● 🌿 Terrace")
            .await
            .expect("pick terrace en");
        book_ui
            .press("☐ 🎂 Birthday cake")
            .await
            .expect("toggle cake en");

        let before_prefs_switch = b_calls.len();
        let prefs_lang_ctx = DialogCtx::background(
            b_client.clone(),
            deps.clone(),
            ChatTarget::new(CHAT_ID),
            "en",
            BOT_KEY,
            &sk_a,
        );
        assert_eq!(
            switch_language(book_ui.registry(), &prefs_lang_ctx, Locale::Ru)
                .await
                .expect("switch language on prefs"),
            1
        );
        let prefs_switch_calls = b_calls.since(before_prefs_switch);
        assert_set_my_commands_called(&prefs_switch_calls, "ru", "Забронировать");
        let prefs_ru_buttons = last_rendered_buttons(&prefs_switch_calls);
        assert!(
            prefs_ru_buttons
                .iter()
                .any(|(lbl, _)| lbl == "● 🌿 Терраса"),
            "selected terrace must render in Russian with checked mark, got: {prefs_ru_buttons:?}"
        );
        assert!(
            prefs_ru_buttons
                .iter()
                .any(|(lbl, _)| lbl == "☑ 🎂 Праздничный торт"),
            "selected cake must render in Russian with checked box, got: {prefs_ru_buttons:?}"
        );
        assert!(
            prefs_ru_buttons.iter().any(|(lbl, _)| lbl == "✓ Готово"),
            "multiselect done button must switch to Russian, got: {prefs_ru_buttons:?}"
        );

        book_ui.set_locale("ru");
        assert!(book_ui.refresh().await.expect("sync ru prefs keyboard"));

        // Verify entered date AND stable action IDs in persisted widget stores remained intact!
        assert_eq!(
            book_ui.state().await.expect("st").expect("some").date,
            "2026-12-25"
        );
        let inst_data = book_ui.instance_data().await.expect("d").expect("active");
        let zone_store = inst_data
            .widget_stores
            .get(&widget_store_key("prefs", "zone"))
            .expect("zone widget store");
        assert_eq!(radio_value(zone_store), Some("terrace"));
        let extras_store = inst_data
            .widget_stores
            .get(&widget_store_key("prefs", "extras"))
            .expect("extras widget store");
        assert_eq!(multiselect_values(extras_store), vec!["birthday_cake"]);

        // E3 AC 4: pressing the stale button now returns the Russian stale toast!
        book_ui
            .press_handle(&stale_time_btn)
            .await
            .expect("stale press ru");
        book_ui.expect_stale();
        assert_eq!(
            book_ui.last_callback_answer_text().as_deref(),
            Some("Кнопка устарела.")
        );

        book_ui
            .press("☐ 💐 Цветы на стол")
            .await
            .expect("toggle flowers");
        book_ui.press("✓ Готово").await.expect("to confirm");

        // Record old message ID and button handle BEFORE text -> media -> text replacement!
        old_msg_id = book_ui.message_id().await.expect("mid").expect("live");
        old_photo_btn = book_ui
            .capture_button("📷 Посмотреть зал")
            .await
            .expect("cap photo");

        // Navigate to hall photo (`text -> media`) and back (`media -> text`).
        book_ui
            .press("📷 Посмотреть зал")
            .await
            .expect("open hall photo");
        assert_eq!(
            book_ui.active_window().await.expect("w").as_deref(),
            Some("photo")
        );
        book_ui.press("‹ Назад").await.expect("back from photo");
        assert_eq!(
            book_ui.active_window().await.expect("w").as_deref(),
            Some("confirm")
        );
        assert_ne!(
            book_ui.message_id().await.expect("mid").expect("live"),
            old_msg_id,
            "text -> media -> text must allocate a fresh live message ID"
        );

        // Step 4: Enter address subdialog, enter city `"Спрингфилд"`, then drop process state!
        book_ui
            .press("🏠 Указать адрес доставки")
            .await
            .expect("open address sub");
        assert_eq!(
            book_ui.active_window().await.expect("w").as_deref(),
            Some("delivery_address.city")
        );
        book_ui.send_text("Спрингфилд").await.expect("city");
        assert_eq!(
            book_ui.active_window().await.expect("w").as_deref(),
            Some("delivery_address.street")
        );
    }

    // ---- Reopen the exact same SQLite file cleanly and restore locale FROM SQLite ----
    let kv2 = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
        .expect("reopen sqlite");
    let db2 = RestaurantDb::new(kv2.clone());
    let persisted_locale = db2
        .locale_for(BOT_KEY, &sk_a)
        .await
        .expect("load locale")
        .expect("persisted ru locale");
    assert_eq!(persisted_locale, Locale::Ru);
    let deps2 = RestaurantDeps::new(db2.clone());
    let mut resumed_ui = DialogDriver::with_store_and_client(
        booking_dialog(Arc::clone(&deps2.i18n)),
        deps2,
        b_client,
        b_calls.clone(),
        KvFlowStore::new(kv2),
        clock,
    )
    .expect("resumed ui")
    .in_chat(CHAT_ID)
    .as_user(USER_A)
    .with_locale(persisted_locale.code())
    .with_cancel_command("cancel")
    .with_starting_update_id(500);

    assert_eq!(
        resumed_ui.active_window().await.expect("w").as_deref(),
        Some("delivery_address.street")
    );
    resumed_ui
        .send_text("Вечнозелёная 742")
        .await
        .expect("street completes subdialog");
    assert_eq!(
        resumed_ui.active_window().await.expect("w").as_deref(),
        Some("confirm")
    );

    let confirm_state = resumed_ui.state().await.expect("st").expect("active");
    assert_eq!(confirm_state.date, "2026-12-25");
    assert_eq!(confirm_state.time_slot, "20:30");
    assert_eq!(confirm_state.guests, 4);
    assert_eq!(confirm_state.zone, Zone::Terrace);
    assert_eq!(confirm_state.extras, vec!["birthday_cake", "flowers"]);
    assert_eq!(
        confirm_state.delivery_address.as_deref(),
        Some("Спрингфилд, Вечнозелёная 742")
    );
    let confirm_edit_text = last_edit_message_text(&resumed_ui.last_turn_calls())
        .expect("confirm render editMessageText");
    assert!(
        confirm_edit_text.contains("Доставка торта: Спрингфилд, Вечнозелёная 742"),
        "got: {confirm_edit_text}"
    );

    // ---- Step 5: Old message press (stale), foreign user press (0 bookings), then double confirm (1 booking!) ----
    resumed_ui
        .press_handle(&old_photo_btn)
        .await
        .expect("old msg click");
    resumed_ui.expect_stale();
    assert!(
        db2.bookings_for(BOT_KEY, &sk_a)
            .await
            .expect("b")
            .is_empty()
    );

    let confirm_handle = resumed_ui
        .capture_button("✅ Подтвердить бронь")
        .await
        .expect("cap confirm");

    // Foreign user (USER_B) in same chat clicks USER_A's confirm button -> 0 bookings!
    resumed_ui.set_user(USER_B);
    resumed_ui
        .press_handle(&confirm_handle)
        .await
        .expect("foreign user click");
    resumed_ui.expect_stale();
    assert!(
        db2.bookings_for(BOT_KEY, &sk_a)
            .await
            .expect("b")
            .is_empty()
    );
    assert!(
        db2.bookings_for(BOT_KEY, &sk_b)
            .await
            .expect("b")
            .is_empty()
    );

    // Owner (USER_A) clicks confirm twice -> 1 booking in SQLite, 1 confirmation message!
    resumed_ui.set_user(USER_A);
    let before_confirm = b_calls.len();
    resumed_ui
        .press_handle(&confirm_handle)
        .await
        .expect("owner confirm 1");
    assert!(resumed_ui.state().await.expect("closed").is_none());
    let bookings = db2.bookings_for(BOT_KEY, &sk_a).await.expect("b");
    assert_eq!(bookings.len(), 1);
    assert_eq!(bookings[0].zone, Zone::Terrace);
    assert_eq!(bookings[0].extras, vec!["birthday_cake", "flowers"]);
    assert_eq!(
        bookings[0].delivery_address.as_deref(),
        Some("Спрингфилд, Вечнозелёная 742")
    );

    let confirm_sends: Vec<_> = b_calls
        .since(before_confirm)
        .into_iter()
        .filter(|c| {
            c.method == "sendMessage"
                && c.body
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.contains("Ваш столик забронирован!"))
        })
        .collect();
    assert_eq!(confirm_sends.len(), 1);

    // Second click on the closed confirm button -> stale toast, STILL 1 booking, 0 extra sends!
    resumed_ui
        .press_handle(&confirm_handle)
        .await
        .expect("owner confirm 2");
    resumed_ui.expect_stale();
    assert_eq!(db2.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(), 1);

    // ---- Step 8: Real `/cancel` from `confirm` -> 0 new bookings & closed-form Confirm button stale ----
    resumed_ui.start().await.expect("start booking 2");
    resumed_ui.send_text("2026-12-30").await.expect("date 2");
    resumed_ui.press("17:00").await.expect("slot 17:00");
    resumed_ui.press("Далее →").await.expect("to prefs 2");
    resumed_ui.press("✓ Готово").await.expect("to confirm 2");
    assert_eq!(
        resumed_ui.active_window().await.expect("w").as_deref(),
        Some("confirm")
    );
    let cancelled_confirm_btn = resumed_ui
        .capture_button("✅ Подтвердить бронь")
        .await
        .expect("cap confirm 2");
    resumed_ui
        .send_command("/cancel")
        .await
        .expect("dispatch /cancel from confirm");
    assert!(resumed_ui.state().await.expect("gone").is_none());
    resumed_ui
        .press_handle(&cancelled_confirm_btn)
        .await
        .expect("click confirm after /cancel");
    resumed_ui.expect_stale();
    assert_eq!(
        resumed_ui.last_callback_answer_text().as_deref(),
        Some("Кнопка устарела.")
    );
    assert_eq!(
        db2.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(),
        1,
        "/cancel from confirm must create zero new bookings"
    );

    // ---- Multi-booking uniqueness + clearing all extras after previous selection ----
    resumed_ui.start().await.expect("start booking 3");
    resumed_ui.send_text("2026-12-31").await.expect("date 3");
    resumed_ui.press("18:00").await.expect("slot 18:00");
    resumed_ui.press("Далее →").await.expect("to prefs 3");
    resumed_ui
        .press("☐ 🎂 Праздничный торт")
        .await
        .expect("select cake");
    resumed_ui.press("✓ Готово").await.expect("to confirm 3a");
    resumed_ui.press("‹ Назад").await.expect("back to prefs 3");
    resumed_ui
        .press("☑ 🎂 Праздничный торт")
        .await
        .expect("uncheck cake");
    resumed_ui.press("✓ Готово").await.expect("to confirm 3b");
    let cleared_confirm_text =
        last_edit_message_text(&resumed_ui.last_turn_calls()).expect("confirm 3b edit");
    assert!(
        !cleared_confirm_text.contains("Праздничный торт"),
        "unchecked extras must disappear from confirm screen, got: {cleared_confirm_text}"
    );
    resumed_ui
        .press("✅ Подтвердить бронь")
        .await
        .expect("confirm booking 3");
    assert!(resumed_ui.state().await.expect("closed 3").is_none());

    let all_bookings = db2.bookings_for(BOT_KEY, &sk_a).await.expect("b");
    assert_eq!(
        all_bookings.len(),
        2,
        "distinct bookings by the same user must mint unique booking_id and S3 operation_key"
    );
    assert_ne!(all_bookings[0].booking_id, all_bookings[1].booking_id);
    assert_ne!(all_bookings[0].operation_key, all_bookings[1].operation_key);
    let booking_3 = all_bookings
        .iter()
        .find(|b| b.date == "2026-12-31")
        .expect("booking 3 persisted");
    assert!(
        booking_3.extras.is_empty(),
        "unchecking all extras must commit empty extras, got: {:?}",
        booking_3.extras
    );
}

// ===========================================================================
// 4. parity.md#restaurant Steps 6 & 7: Real OS Child-Process Crash Matrix on
//    Booking Dialog Confirmation + S7 Lost Notify Unknown + MSG5 Race
// ===========================================================================

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "sequential crash-matrix acceptance suite spanning steps 6, 7a-c, and AC-D2.7"
)]
async fn parity_restaurant_steps_6_and_7_os_crash_matrix_and_msg5_race() {
    let sk_a = session_key(CHAT_ID, USER_A);

    // ---- Step 6 (Crash 1): OS abort BEFORE domain commit -> 0 sends, 0 bookings, confirm open -> retry -> 1 booking ----
    {
        let dir = tempdir().expect("td1");
        let db_path = dir.path().join("c1.sqlite");
        let sends_marker = dir.path().join("c1_sends.log");
        let (_bid, op_key, live_id) = seed_booking_dialog_to_confirm(&db_path).await;

        spawn_crash_child(
            &db_path,
            "before_commit",
            &[(
                "RESTAURANT_CHILD_SENDS_FILE",
                sends_marker.to_str().expect("utf8"),
            )],
        );
        assert!(
            !sends_marker.exists(),
            "zero confirmation messages may be sent before abort in before_commit"
        );

        let clock = ManualClock::new(20_000);
        let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
            .expect("reopen 1");
        let db = RestaurantDb::new(kv.clone());
        let deps = RestaurantDeps::new(db.clone());
        let (client, calls) = interactive_client();
        let mut ui = DialogDriver::with_store_and_client(
            booking_dialog(Arc::clone(&deps.i18n)),
            deps,
            client,
            calls.clone(),
            KvFlowStore::new(kv),
            clock,
        )
        .expect("ui 1")
        .in_chat(CHAT_ID)
        .as_user(USER_A)
        .with_starting_update_id(600);

        assert!(db.bookings_for(BOT_KEY, &sk_a).await.expect("b").is_empty());
        assert!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .is_none()
        );
        let data = ui
            .instance_data()
            .await
            .expect("d")
            .expect("confirm still open");

        let payload =
            format_callback_data("booking", "confirm", data.render_revision, "book", None);
        ui.press_data_on_message(live_id, payload)
            .await
            .expect("retry confirm");
        assert!(ui.state().await.expect("gone").is_none());
        assert_eq!(db.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(), 1);
        assert!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .is_some()
        );
        assert!(
            calls.snapshot().iter().any(|c| {
                c.method == "sendMessage"
                    && c.body
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|t| t.contains("Your table is booked!"))
            }),
            "retry after before_commit must emit confirmation message"
        );
    }

    // ---- Step 7a (Crash 2): OS abort AFTER domain commit, BEFORE form delete ->
    //      1 booking visible in bookings list & by op key, form still active ->
    //      retry hits S3 idempotently -> STILL 1 booking, form closed! ----
    {
        let dir = tempdir().expect("td2");
        let db_path = dir.path().join("c2.sqlite");
        let sends_marker = dir.path().join("c2_sends.log");
        let (_bid, op_key, live_id) = seed_booking_dialog_to_confirm(&db_path).await;

        spawn_crash_child(
            &db_path,
            "after_commit_before_delete",
            &[(
                "RESTAURANT_CHILD_SENDS_FILE",
                sends_marker.to_str().expect("utf8"),
            )],
        );
        assert!(
            !sends_marker.exists(),
            "zero confirmation messages may be sent before abort in after_commit_before_delete"
        );

        let clock = ManualClock::new(20_000);
        let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
            .expect("reopen 2");
        let db = RestaurantDb::new(kv.clone());
        let deps = RestaurantDeps::new(db.clone());
        let i18n = Arc::clone(&deps.i18n);
        let (client, calls) = interactive_client();
        let mut ui = DialogDriver::with_store_and_client(
            booking_dialog(Arc::clone(&i18n)),
            deps,
            client,
            calls,
            KvFlowStore::new(kv),
            clock,
        )
        .expect("ui 2")
        .in_chat(CHAT_ID)
        .as_user(USER_A)
        .with_starting_update_id(600);

        assert_eq!(db.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(), 1);
        assert_eq!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .expect("committed")
                .status,
            "confirmed"
        );
        let rendered_list = open_bookings_list(&db, &i18n, BOT_KEY, &sk_a, Locale::En)
            .await
            .expect("open bookings list after crash 7a");
        assert!(
            rendered_list.contains("2026-12-25 20:30") && rendered_list.contains("[confirmed]"),
            "booking must appear in rendered bookings list, got: {rendered_list}"
        );
        let data = ui
            .instance_data()
            .await
            .expect("d")
            .expect("form still open");

        let payload =
            format_callback_data("booking", "confirm", data.render_revision, "book", None);
        ui.press_data_on_message(live_id, payload)
            .await
            .expect("idempotent retry");
        assert!(ui.state().await.expect("closed").is_none());
        assert_eq!(db.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(), 1);
    }

    // ---- Step 7b (Crash 3): OS abort AFTER form delete, BEFORE notify ->
    //      1 booking visible in bookings list & by op key, form gone, replay confirm click stale! ----
    {
        let dir = tempdir().expect("td3");
        let db_path = dir.path().join("c3.sqlite");
        let sends_marker = dir.path().join("c3_sends.log");
        let (_bid, op_key, live_id) = seed_booking_dialog_to_confirm(&db_path).await;

        spawn_crash_child(
            &db_path,
            "after_delete_before_notify",
            &[(
                "RESTAURANT_CHILD_SENDS_FILE",
                sends_marker.to_str().expect("utf8"),
            )],
        );
        assert!(
            !sends_marker.exists(),
            "zero confirmation messages may be sent before abort in after_delete_before_notify"
        );

        let clock = ManualClock::new(20_000);
        let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
            .expect("reopen 3");
        let db = RestaurantDb::new(kv.clone());
        let deps = RestaurantDeps::new(db.clone());
        let i18n = Arc::clone(&deps.i18n);
        let (client, calls) = interactive_client();
        let mut ui = DialogDriver::with_store_and_client(
            booking_dialog(Arc::clone(&i18n)),
            deps,
            client,
            calls,
            KvFlowStore::new(kv),
            clock,
        )
        .expect("ui 3")
        .in_chat(CHAT_ID)
        .as_user(USER_A)
        .with_starting_update_id(600);

        assert_eq!(db.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(), 1);
        assert_eq!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .expect("present")
                .status,
            "confirmed"
        );
        let rendered_list = open_bookings_list(&db, &i18n, BOT_KEY, &sk_a, Locale::En)
            .await
            .expect("open bookings list after crash 7b");
        assert!(
            rendered_list.contains("2026-12-25 20:30") && rendered_list.contains("[confirmed]"),
            "booking must appear in rendered bookings list, got: {rendered_list}"
        );
        assert!(ui.instance_data().await.expect("d").is_none());

        let replay = format_callback_data("booking", "confirm", 9, "book", None);
        ui.press_data_on_message(live_id, replay)
            .await
            .expect("replay stale");
        ui.expect_stale();
        assert_eq!(db.bookings_for(BOT_KEY, &sk_a).await.expect("b").len(), 1);
    }

    // ---- Step 7c (Crash 4): S7 Lost response after notification send ->
    //      `EffectStatus::Unknown` / `BlockedByUnknown`, while booking receipt & operation remain `Committed` ----
    {
        let dir = tempdir().expect("td4");
        let durable_path = dir.path().join("c4_durable.sqlite");
        let marker = dir.path().join("remote_sent.txt");
        let clock = ManualClock::new(30_000);
        let codec = JsonCodec::<BookingState>::new();
        let address = "flow:restaurant:notify:user-a";

        let mut inst = FlowInstance::new(
            "book-notify-1",
            dialog_flow_name("booking"),
            BOT_KEY,
            &sk_a,
            1,
            "confirm",
            BookingState {
                booking_id: String::from("book-notify-1"),
                guest_name: String::from("Anya"),
                date: String::from("2026-12-25"),
                time_slot: String::from("20:30"),
                guests: 4,
                zone: Zone::Terrace,
                extras: vec![String::from("birthday_cake")],
                delivery_address: None,
                error_key: None,
            },
            25_000,
            Some(600_000),
        );
        inst.wait_kind = Some(WaitKind::callback_prefix("dlg:booking:"));
        let tok = inst.next_attempt_token();

        {
            let host =
                SqliteDurableHost::open_with_clock(&durable_path, clock.clone()).expect("open");
            let driver = DurableFlowDriver::new(host, clock.clone());
            let _ = driver
                .install_waiting_flow(address, "worker-1", 1, "inst-notify", &inst, &codec)
                .await
                .expect("install");
            let cmd = ConfirmCommand {
                instance_id: inst.instance_id.clone(),
                attempt_token: tok,
                operation_key: "booking_op:notify-1".into(),
                domain_payload: br#"{"guest":"Anya","zone":"terrace"}"#.to_vec(),
                notification_target: "telegram:sendMessage".into(),
                notification_payload: b"Your table is booked!".to_vec(),
                notification_idempotent: false,
            };
            let _ = driver
                .admit_confirm(address, "cmd-notify-1", &cmd)
                .await
                .expect("admit");
            let win = driver
                .process_next::<BookingState, _>(address, "worker-1", 1, &codec)
                .await
                .expect("commit");
            assert!(matches!(win, Some(DurableFlowDecision::Confirmed { .. })));
        }

        spawn_crash_child(
            &durable_path,
            "after_notify_lost_response",
            &[("RESTAURANT_SENT_MARKER", marker.to_str().expect("utf8"))],
        );
        assert_eq!(fs::read(&marker).expect("marker"), b"Your table is booked!");

        let host = SqliteDurableHost::open_with_clock(&durable_path, clock).expect("reopen");
        let _ = host
            .claim_owner(address, "worker-recover", 3)
            .expect("claim 3");
        let recovery = host.claim_next_effect(address, "worker-recover", 3);
        assert!(matches!(recovery, Err(DurableError::BlockedByUnknown(_))));
        assert_eq!(
            host.outbox_for(address).expect("outbox")[0].status,
            EffectStatus::Unknown
        );
        let receipt = host
            .receipt("cmd-notify-1")
            .expect("read receipt")
            .expect("confirm receipt must remain persisted");
        assert!(
            matches!(receipt.status, AckStatus::Committed { .. }),
            "booking confirm receipt must remain Committed, got: {:?}",
            receipt.status
        );
        let committed_op = host
            .domain_operation("booking_op:notify-1")
            .expect("read domain op")
            .expect("committed booking operation must survive lost notify response");
        assert_eq!(committed_op, br#"{"guest":"Anya","zone":"terrace"}"#);
    }

    // ---- AC-D2.7: MSG5 confirm vs timeout race with child-process crash,
    //      `race-book-2` non-interference, and `command_id` retry ----
    {
        let dir = tempdir().expect("td5");
        let durable_path = dir.path().join("msg5_race.sqlite");
        let clock = ManualClock::new(10_000);
        let codec = JsonCodec::<BookingState>::new();
        let address = "flow:restaurant:race:user-a";

        let mut inst1 = FlowInstance::new(
            "race-book-1",
            dialog_flow_name("booking"),
            BOT_KEY,
            &sk_a,
            1,
            "confirm",
            BookingState {
                booking_id: String::from("race-book-1"),
                date: String::from("2026-12-25"),
                time_slot: String::from("20:30"),
                guests: 4,
                zone: Zone::Vip,
                ..BookingState::default()
            },
            10_000,
            Some(600_000),
        );
        inst1.wait_kind = Some(WaitKind::callback_prefix("dlg:booking:"));
        let tok1 = inst1.next_attempt_token();
        inst1.wait_timeout_at_ms = Some(20_000);

        let confirm_cmd = ConfirmCommand {
            instance_id: inst1.instance_id.clone(),
            attempt_token: tok1.clone(),
            operation_key: "booking_op:race-book-1".into(),
            domain_payload: br#"{"guest":"Anya","zone":"vip"}"#.to_vec(),
            notification_target: "telegram:sendMessage".into(),
            notification_payload: b"Your table is booked!".to_vec(),
            notification_idempotent: false,
        };

        {
            let host =
                SqliteDurableHost::open_with_clock(&durable_path, clock.clone()).expect("open");
            let driver = DurableFlowDriver::new(host, clock.clone());
            let _ = driver
                .install_waiting_flow(
                    address,
                    "worker-race-1",
                    1,
                    "install-race-1",
                    &inst1,
                    &codec,
                )
                .await
                .expect("install");
            assert!(matches!(
                driver
                    .admit_confirm(address, "cmd-book-confirm-1", &confirm_cmd)
                    .await
                    .expect("admit"),
                ConfirmAdmitOutcome::Accepted { .. }
            ));
            clock.set(20_001);
            assert_eq!(driver.admit_due_timeouts().await.expect("admit due"), 1);
        }

        spawn_crash_child(&durable_path, "msg5_confirm_wins_then_crash", &[]);

        clock.set(25_000);
        let host =
            SqliteDurableHost::open_with_clock(&durable_path, clock.clone()).expect("reopen");
        let driver = DurableFlowDriver::new(host, clock);
        let _ = driver
            .host()
            .claim_owner(address, "worker-race-2", 2)
            .expect("claim 2");

        assert!(
            driver
                .active_flow::<BookingState, _>(address, &codec)
                .await
                .expect("active")
                .is_none()
        );
        let losing = driver
            .process_next::<BookingState, _>(address, "worker-race-2", 2, &codec)
            .await
            .expect("losing timeout");
        assert_eq!(
            losing,
            Some(DurableFlowDecision::StaleAttempt {
                expected_instance_id: "race-book-1".into(),
                expected_attempt_token: tok1,
                actual_instance_id: None,
                actual_attempt_token: None,
            })
        );

        // Install a brand-new waiting booking (`race-book-2`) on the same address.
        let mut inst2 = FlowInstance::new(
            "race-book-2",
            dialog_flow_name("booking"),
            BOT_KEY,
            &sk_a,
            1,
            "confirm",
            BookingState {
                booking_id: String::from("race-book-2"),
                ..BookingState::default()
            },
            25_000,
            Some(600_000),
        );
        inst2.wait_kind = Some(WaitKind::callback_prefix("dlg:booking:"));
        let tok2 = inst2.next_attempt_token();
        inst2.wait_timeout_at_ms = Some(60_000);
        let _ = driver
            .install_waiting_flow(
                address,
                "worker-race-2",
                3,
                "install-race-2",
                &inst2,
                &codec,
            )
            .await
            .expect("install inst2");

        // Replay the old winning confirm -> returns recorded `Confirmed` without double booking
        // and without disturbing the newly active `race-book-2`!
        let retry = driver
            .admit_confirm(address, "cmd-book-confirm-1", &confirm_cmd)
            .await
            .expect("retry by command_id");
        assert!(matches!(
            retry,
            ConfirmAdmitOutcome::AlreadyCompleted {
                decision: DurableFlowDecision::Confirmed {
                    ref instance_id,
                    ref operation_key,
                },
                ..
            } if instance_id == "race-book-1" && operation_key == "booking_op:race-book-1"
        ));
        assert_eq!(driver.host().outbox_for(address).expect("outbox").len(), 1);
        let still_active = driver
            .active_flow::<BookingState, _>(address, &codec)
            .await
            .expect("active 2")
            .expect("race-book-2 must remain active");
        assert_eq!(still_active.instance_id, "race-book-2");
        assert_eq!(still_active.attempt_token, tok2);
    }
}
