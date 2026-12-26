//! Runnable offline demo exercising the `D2` restaurant registration, menu, and booking flows.

use relega_flow::{FlowEngine, KvFlowStore, WaitInput};
use relega_restaurant::db::RestaurantDb;
use relega_restaurant::flows::{
    BookingData, OutboundLog, RegistrationData, RestaurantServices, booking_flow,
    open_bookings_list, registration_flow,
};
use relega_restaurant::i18n::Locale;
use relega_restaurant::menu::{CategoryId, MenuCatalog};
use relega_storage::{ManualClock, MemoryStore};

async fn run_registration(
    engine: &FlowEngine<KvFlowStore<MemoryStore<ManualClock>>, ManualClock>,
    svc: &RestaurantServices<MemoryStore<ManualClock>>,
    bot: &str,
    guest: &str,
) {
    let reg = registration_flow();
    let _ = engine
        .start(
            &reg,
            svc,
            bot,
            guest,
            RegistrationData {
                locale: Locale::Ru,
                ..RegistrationData::default()
            },
        )
        .await
        .expect("start registration");
    for (id, input) in [
        ("u1", WaitInput::Text("Анна".into())),
        ("u2", WaitInput::Text("+79991234567".into())),
        ("u3", WaitInput::Text("anna@bistro.ru".into())),
        (
            "u4",
            WaitInput::Callback {
                id: "cb1".into(),
                data: "reg:confirm".into(),
            },
        ),
    ] {
        let _ = engine
            .resume(&reg, svc, bot, guest, id, input)
            .await
            .expect("registration step");
    }
}

async fn run_booking(
    engine: &FlowEngine<KvFlowStore<MemoryStore<ManualClock>>, ManualClock>,
    svc: &RestaurantServices<MemoryStore<ManualClock>>,
    bot: &str,
    guest: &str,
) {
    let book = booking_flow();
    let _ = engine
        .start(
            &book,
            svc,
            bot,
            guest,
            BookingData {
                locale: Locale::Ru,
                guest_name: "Анна".into(),
                ..BookingData::default()
            },
        )
        .await
        .expect("start booking");
    for (id, input) in [
        ("b1", WaitInput::Text("2026-12-31".into())),
        ("b2", WaitInput::Text("19:30".into())),
        ("b3", WaitInput::Text("4".into())),
        ("b4", WaitInput::Text("terrace".into())),
        (
            "b5",
            WaitInput::Callback {
                id: "cb2".into(),
                data: "book:confirm".into(),
            },
        ),
    ] {
        let _ = engine
            .resume(&book, svc, bot, guest, id, input)
            .await
            .expect("booking step");
    }
}

#[tokio::main]
async fn main() {
    let clock = ManualClock::new(1_000);
    let store = MemoryStore::new(clock.clone());
    let db = RestaurantDb::new(store.clone());
    let out = OutboundLog::default();
    let svc = RestaurantServices::new(db.clone(), out.clone());
    let engine = FlowEngine::new(KvFlowStore::new(store), clock);

    let bot = "bistro-bot";
    let guest = "cs:100:42";

    run_registration(&engine, &svc, bot, guest).await;

    let catalog = MenuCatalog::sample();
    let mains = catalog.dishes_in(&CategoryId("mains".into()));
    println!(
        "Menu mains (RU): {}",
        mains
            .iter()
            .map(|d| d.name(Locale::Ru))
            .collect::<Vec<_>>()
            .join(", ")
    );

    run_booking(&engine, &svc, bot, guest).await;

    let summary = open_bookings_list(&db, bot, guest, Locale::Ru)
        .await
        .expect("bookings list");
    println!(
        "Transcript ({} replies): {:?}",
        out.messages().len(),
        out.messages()
    );
    println!("Bookings:\n{summary}");
}
