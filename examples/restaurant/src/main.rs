//! Runnable offline demo exercising the `D4`/`D5` restaurant registration, menu, and booking dialogs.

use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use relega_client::{Client, Transport};
use relega_core::scope::TurnScope;
use relega_flow::dialog::types::DialogCtx;
use relega_flow::dialog::{attach_on_command, start};
use relega_flow::{FlowEngine, FlowRegistry, KvFlowStore, WaitInput};
use relega_restaurant::db::RestaurantDb;
use relega_restaurant::dialogs::{
    RestaurantDeps, booking_dialog, menu_dialog, open_bookings_list, registration_dialog,
    switch_language,
};
use relega_restaurant::i18n::Locale;
use relega_storage::{ManualClock, MemoryStore};
use relega_types::target::ChatTarget;
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct DemoBotApi {
    next_id: Arc<AtomicI64>,
    sent_texts: Arc<Mutex<Vec<String>>>,
}

impl Transport for DemoBotApi {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if let Some(txt) = parsed.get("text").and_then(Value::as_str)
            && matches!(method, "sendMessage" | "editMessageText")
        {
            self.sent_texts
                .lock()
                .expect("sent_texts")
                .push(format!("[{method}] {txt}"));
        }
        let result = match method {
            "answerCallbackQuery" | "deleteMessage" | "setMyCommands" => json!(true),
            _ => {
                let id = parsed
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
                json!({"message_id": id, "date": 1, "chat": {"id": 100, "type": "private"}})
            }
        };
        let bytes = json!({"ok": true, "result": result})
            .to_string()
            .into_bytes();
        async move { Ok(bytes) }
    }
}

#[tokio::main]
async fn main() {
    let api = DemoBotApi::default();
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let db = RestaurantDb::new(store.clone());
    let deps = RestaurantDeps::new(db.clone());
    let engine = Arc::new(FlowEngine::new(KvFlowStore::new(store), clock));
    let mut reg = FlowRegistry::new(engine, "bella-vista");

    let reg_dlg =
        registration_dialog::<Client<DemoBotApi>, MemoryStore<ManualClock>>(Arc::clone(&deps.i18n));
    let menu_dlg = menu_dialog::<Client<DemoBotApi>, MemoryStore<ManualClock>>(
        Arc::clone(&deps.i18n),
        Arc::clone(&deps.menu),
    );
    let book_dlg =
        booking_dialog::<Client<DemoBotApi>, MemoryStore<ManualClock>>(Arc::clone(&deps.i18n));
    attach_on_command(&mut reg, "register", &reg_dlg).expect("attach register");
    attach_on_command(&mut reg, "menu", &menu_dlg).expect("attach menu");
    attach_on_command(&mut reg, "book", &book_dlg).expect("attach book");
    reg.register_cancel_command("cancel");

    let make_ctx = |locale: &str| DialogCtx {
        api: Client::new(api.clone()),
        deps: deps.clone(),
        scope: TurnScope::new(),
        target: ChatTarget::new(100),
        user_id: Some(42),
        callback_query_id: None,
        pressed_message_id: None,
        incoming_is_user_message: true,
        locale: locale.to_owned(),
        bot_key: String::from("bella-vista"),
        session_key: String::from("cs:100:42"),
    };

    start(&reg, &make_ctx("en"), "menu")
        .await
        .expect("open menu");
    let _ = switch_language(&reg, &make_ctx("en"), Locale::from_code("ru"))
        .await
        .expect("switch language to ru");
    let _ = reg
        .dispatch_input(
            &make_ctx("ru"),
            "cs:100:42",
            "u1",
            WaitInput::Command {
                name: String::from("cancel"),
                args: String::new(),
            },
        )
        .await
        .expect("cancel active menu");
    let _ = reg
        .dispatch_input(
            &make_ctx("ru"),
            "cs:100:42",
            "u2",
            WaitInput::Command {
                name: String::from("register"),
                args: String::new(),
            },
        )
        .await
        .expect("register");

    let list = open_bookings_list(&db, &deps.i18n, "bella-vista", "cs:100:42", Locale::Ru)
        .await
        .expect("bookings list");
    println!("Bookings status (RU): {list}");
    println!(
        "Rendered {} live dialog frames.",
        api.sent_texts.lock().expect("lock").len()
    );
}
