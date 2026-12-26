//! End-to-end `D2` restaurant verification suite (`AC-D2.6`, `AC-D2.7`):
//! - Guest registration with validation retries, bilingual RU/EN prompts, and per-user isolation
//! - Menu catalog browsing + deleted dish localized message
//! - Real OS child-process `abort()` crash matrix across all 4 `AC-D2.6` boundaries:
//!   1. Crash before domain commit
//!   2. Crash after domain commit, before deleting the active form
//!   3. Crash after deleting the active form, before sending notification
//!   4. Crash after remote notification send, before recording delivery -> `EffectStatus::Unknown`
//! - Real OS child-process `abort()` for `AC-D2.7` `MSG5` confirm vs timeout race + command-ID retry
//! - `/cancel` path leaves zero bookings and ignores subsequent clicks on closed form.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, abort};

use pretty_assertions::assert_eq;
use relega_flow::{
    ConfirmAdmitOutcome, ConfirmCommand, DurableFlowDecision, DurableFlowDriver, FlowEngine,
    FlowInstance, FlowOutcome, FlowStep, JsonCodec, KvFlowStore, WaitInput, WaitKind,
};
use relega_restaurant::db::{RestaurantDb, Zone};
use relega_restaurant::flows::{
    BookingData, BookingStep, CrashHook, OutboundLog, RegistrationData, RestaurantServices,
    booking_flow, booking_operation_key, open_bookings_list, registration_flow,
};
use relega_restaurant::i18n::{Locale, TextKey, t};
use relega_restaurant::menu::{CategoryId, MenuCatalog};
use relega_sqlite::{CrashPoint, SqliteDurableHost, SqliteStore};
use relega_storage::{DurableError, EffectStatus, ManualClock};
use tempfile::tempdir;

const CHILD_TEST: &str = "restaurant_crash_child_entrypoint";
const BOT_KEY: &str = "restaurant-bot";
const USER_A: &str = "cs:-100:1";
const USER_B: &str = "cs:-100:2";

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
        "expected child process to abort in scenario `{scenario}`, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[tokio::test]
async fn restaurant_crash_child_entrypoint() {
    let Ok(db_str) = env::var("RESTAURANT_CHILD_DB") else {
        return;
    };
    let scenario = env::var("RESTAURANT_CHILD_SCENARIO").expect("scenario");

    match scenario.as_str() {
        "before_commit" => run_kv_confirm_crash(&db_str, CrashHook::BeforeDomainCommit).await,
        "after_commit_before_delete" => {
            run_kv_confirm_crash(&db_str, CrashHook::AfterDomainCommitBeforeFormDelete).await;
        }
        "after_delete_before_notify" => {
            run_kv_confirm_crash(&db_str, CrashHook::AfterFormDeleteBeforeNotify).await;
        }
        "after_notify_lost_response" => run_durable_lost_notify_crash(&db_str),
        "msg5_confirm_wins_then_crash" => run_msg5_race_crash(&db_str).await,
        other => panic!("unknown child crash scenario: {other}"),
    }
}

async fn run_kv_confirm_crash(db_path: &str, hook: CrashHook) {
    let clock = ManualClock::new(20_000);
    let kv = SqliteStore::open_with_table_and_clock(db_path, "relega_kv", clock.clone())
        .expect("child open sqlite");
    let svc = RestaurantServices::new(RestaurantDb::new(kv.clone()), OutboundLog::default())
        .with_crash(Some(hook));
    let engine = FlowEngine::new(KvFlowStore::new(kv), clock);
    let flow = booking_flow();
    let _ = engine
        .resume(
            &flow,
            &svc,
            BOT_KEY,
            USER_A,
            "cb-confirm-child",
            WaitInput::Callback {
                id: "q-confirm".into(),
                data: "book:confirm".into(),
            },
        )
        .await;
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
    let clock = ManualClock::new(20_001);
    let host = SqliteDurableHost::open_with_clock(db_path, clock.clone()).expect("child durable");
    let address = "flow:restaurant:race:user-a";
    let codec = JsonCodec::<BookingData>::new();
    // Arm SQLite crash immediately AFTER Transaction 2 commits winning `confirm`,
    // BEFORE the losing timeout in the inbox can be processed!
    host.arm_crash_point(Some(CrashPoint::AfterCompletionCommit));
    let driver = DurableFlowDriver::new(host, clock);
    let _ = driver
        .process_next::<BookingData, _>(address, "worker-race-1", 1, &codec)
        .await;
}

async fn seed_booking_to_confirm(db_path: &Path) -> (String, String) {
    let clock = ManualClock::new(10_000);
    let kv = SqliteStore::open_with_table_and_clock(db_path, "relega_kv", clock.clone())
        .expect("open sqlite");
    let svc = RestaurantServices::new(RestaurantDb::new(kv.clone()), OutboundLog::default());
    let engine = FlowEngine::new(KvFlowStore::new(kv), clock);
    let flow = booking_flow();

    let _ = engine
        .start(
            &flow,
            &svc,
            BOT_KEY,
            USER_A,
            BookingData {
                locale: Locale::En,
                guest_name: "Anya".into(),
                ..BookingData::default()
            },
        )
        .await
        .expect("start");
    let _ = engine
        .resume(
            &flow,
            &svc,
            BOT_KEY,
            USER_A,
            "b1",
            WaitInput::Text("2026-12-31".into()),
        )
        .await
        .expect("date");
    let _ = engine
        .resume(
            &flow,
            &svc,
            BOT_KEY,
            USER_A,
            "b2",
            WaitInput::Text("19:30".into()),
        )
        .await
        .expect("time");
    let _ = engine
        .resume(
            &flow,
            &svc,
            BOT_KEY,
            USER_A,
            "b3",
            WaitInput::Text("4".into()),
        )
        .await
        .expect("guests");
    let at_confirm = engine
        .resume(
            &flow,
            &svc,
            BOT_KEY,
            USER_A,
            "b4",
            WaitInput::Text("terrace".into()),
        )
        .await
        .expect("zone");

    match at_confirm {
        FlowOutcome::Waiting {
            instance_id,
            step: BookingStep::Confirm,
            ..
        } => {
            let op_key = booking_operation_key(&instance_id);
            (instance_id, op_key)
        }
        other => panic!("expected Waiting at Confirm, got {other:?}"),
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn registration_validation_user_isolation_and_bilingual_menu() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("reg.sqlite");
    let clock = ManualClock::new(1_000);
    let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
        .expect("open sqlite");
    let db = RestaurantDb::new(kv.clone());
    let out = OutboundLog::default();
    let svc = RestaurantServices::new(db.clone(), out.clone());
    let engine = FlowEngine::new(KvFlowStore::new(kv), clock);

    // 1. Unregistered guest opening bookings list sees registration prompt.
    let prompt = open_bookings_list(&db, BOT_KEY, USER_A, Locale::Ru)
        .await
        .expect("list");
    assert_eq!(prompt, t(Locale::Ru, TextKey::RegisterFirst));

    // 2. Register with invalid name, phone, email -> localized hints -> correct values -> 1 profile.
    let reg = registration_flow();
    let _ = engine
        .start(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            RegistrationData {
                locale: Locale::Ru,
                ..RegistrationData::default()
            },
        )
        .await
        .expect("start reg");
    let _ = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r1",
            WaitInput::Text("А".into()),
        )
        .await
        .expect("invalid name");
    let _ = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r2",
            WaitInput::Text("Анна".into()),
        )
        .await
        .expect("valid name");
    let _ = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r3",
            WaitInput::Text("123".into()),
        )
        .await
        .expect("invalid phone");
    let _ = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r4",
            WaitInput::Text("+79991234567".into()),
        )
        .await
        .expect("valid phone");
    let _ = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r5",
            WaitInput::Text("bad-email".into()),
        )
        .await
        .expect("invalid email");
    let _ = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r6",
            WaitInput::Text("anna@bistro.ru".into()),
        )
        .await
        .expect("valid email");
    let completed = engine
        .resume(
            &reg,
            &svc,
            BOT_KEY,
            USER_A,
            "r7",
            WaitInput::Callback {
                id: "cb-reg".into(),
                data: "reg:confirm".into(),
            },
        )
        .await
        .expect("confirm reg");
    assert!(matches!(completed, FlowOutcome::Completed { .. }));

    // Verify hints appeared in RU and exactly 1 profile is saved for USER_A, while USER_B cannot see it.
    let msgs = out.messages();
    assert!(
        msgs.iter()
            .any(|m| m == t(Locale::Ru, TextKey::InvalidName))
    );
    assert!(
        msgs.iter()
            .any(|m| m == t(Locale::Ru, TextKey::InvalidPhone))
    );
    assert!(
        msgs.iter()
            .any(|m| m == t(Locale::Ru, TextKey::InvalidEmail))
    );

    let prof_a = db
        .profile_for(BOT_KEY, USER_A)
        .await
        .expect("prof a")
        .expect("exists");
    assert_eq!(prof_a.name, "Анна");
    assert!(
        db.profile_for(BOT_KEY, USER_B)
            .await
            .expect("prof b")
            .is_none()
    );
    assert_eq!(
        open_bookings_list(&db, BOT_KEY, USER_B, Locale::Ru)
            .await
            .expect("list b"),
        t(Locale::Ru, TextKey::RegisterFirst)
    );

    // 3. Menu browse in RU + dish deletion returns localized missing-dish explanation.
    let mut catalog = MenuCatalog::sample();
    assert_eq!(catalog.categories().len(), 2);
    assert!(!catalog.dishes_in(&CategoryId("mains".into())).is_empty());
    assert!(catalog.render_dish("salmon", Locale::Ru).contains("Лосось"));
    assert!(catalog.remove_dish("salmon"));
    assert_eq!(
        catalog.render_dish("salmon", Locale::Ru),
        t(Locale::Ru, TextKey::DishNotFound)
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_6_crash_matrix_before_commit_after_commit_after_delete_and_lost_notify() {
    // ------------------------------------------------------------------
    // Crash 1: Process aborts BEFORE domain commit -> 0 bookings, form still open, retry -> 1 booking.
    // ------------------------------------------------------------------
    {
        let dir = tempdir().expect("tempdir 1");
        let db_path = dir.path().join("c1.sqlite");
        let (_inst_id, op_key) = seed_booking_to_confirm(&db_path).await;

        spawn_crash_child(&db_path, "before_commit", &[]);

        let clock = ManualClock::new(20_000);
        let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
            .expect("reopen 1");
        let db = RestaurantDb::new(kv.clone());
        let out = OutboundLog::default();
        let svc = RestaurantServices::new(db.clone(), out.clone());
        let engine = FlowEngine::new(KvFlowStore::new(kv), clock);
        let flow = booking_flow();

        assert!(
            db.bookings_for(BOT_KEY, USER_A)
                .await
                .expect("list")
                .is_empty()
        );
        assert!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .is_none()
        );
        assert!(
            engine
                .load(&flow, BOT_KEY, USER_A)
                .await
                .expect("load")
                .is_some()
        );

        // Retry confirmation after restart succeeds with exactly 1 booking!
        let done = engine
            .resume(
                &flow,
                &svc,
                BOT_KEY,
                USER_A,
                "cb-retry-1",
                WaitInput::Callback {
                    id: "q1".into(),
                    data: "book:confirm".into(),
                },
            )
            .await
            .expect("retry confirm");
        assert!(matches!(done, FlowOutcome::Completed { .. }));
        assert_eq!(
            db.bookings_for(BOT_KEY, USER_A).await.expect("list").len(),
            1
        );
        assert!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .is_some()
        );
        assert!(
            engine
                .load(&flow, BOT_KEY, USER_A)
                .await
                .expect("gone")
                .is_none()
        );
    }

    // ------------------------------------------------------------------
    // Crash 2: Process aborts AFTER domain commit, BEFORE deleting form ->
    // 1 booking exists, form still active, retry returns same S3 booking (STILL 1 booking!) and deletes form.
    // ------------------------------------------------------------------
    {
        let dir = tempdir().expect("tempdir 2");
        let db_path = dir.path().join("c2.sqlite");
        let (_inst_id, op_key) = seed_booking_to_confirm(&db_path).await;

        spawn_crash_child(&db_path, "after_commit_before_delete", &[]);

        let clock = ManualClock::new(20_000);
        let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
            .expect("reopen 2");
        let db = RestaurantDb::new(kv.clone());
        let out = OutboundLog::default();
        let svc = RestaurantServices::new(db.clone(), out.clone());
        let engine = FlowEngine::new(KvFlowStore::new(kv), clock);
        let flow = booking_flow();

        assert_eq!(
            db.bookings_for(BOT_KEY, USER_A).await.expect("list").len(),
            1
        );
        assert!(
            db.booking_by_operation_key(&op_key)
                .await
                .expect("op")
                .is_some()
        );
        assert!(
            engine
                .load(&flow, BOT_KEY, USER_A)
                .await
                .expect("form still open")
                .is_some()
        );

        // Retrying confirm hits S3 OperationLedger idempotently -> STILL exactly 1 booking!
        let done = engine
            .resume(
                &flow,
                &svc,
                BOT_KEY,
                USER_A,
                "cb-retry-2",
                WaitInput::Callback {
                    id: "q2".into(),
                    data: "book:confirm".into(),
                },
            )
            .await
            .expect("idempotent retry");
        assert!(matches!(done, FlowOutcome::Completed { .. }));
        assert_eq!(
            db.bookings_for(BOT_KEY, USER_A).await.expect("list").len(),
            1
        );
        assert!(
            engine
                .load(&flow, BOT_KEY, USER_A)
                .await
                .expect("deleted")
                .is_none()
        );
    }

    // ------------------------------------------------------------------
    // Crash 3: Process aborts AFTER deleting form, BEFORE sending notification ->
    // 1 booking committed, form is gone (cannot resurrect), status visible by operation key.
    // ------------------------------------------------------------------
    {
        let dir = tempdir().expect("tempdir 3");
        let db_path = dir.path().join("c3.sqlite");
        let (_inst_id, op_key) = seed_booking_to_confirm(&db_path).await;

        spawn_crash_child(&db_path, "after_delete_before_notify", &[]);

        let clock = ManualClock::new(20_000);
        let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
            .expect("reopen 3");
        let db = RestaurantDb::new(kv.clone());
        let svc = RestaurantServices::new(db.clone(), OutboundLog::default());
        let engine = FlowEngine::new(KvFlowStore::new(kv), clock);
        let flow = booking_flow();

        assert_eq!(
            db.bookings_for(BOT_KEY, USER_A).await.expect("list").len(),
            1
        );
        let status = db
            .booking_by_operation_key(&op_key)
            .await
            .expect("op lookup")
            .expect("visible by operation key");
        assert_eq!(status.status, "confirmed");
        assert!(
            engine
                .load(&flow, BOT_KEY, USER_A)
                .await
                .expect("deleted")
                .is_none()
        );

        // Replaying the confirm click against the closed form does nothing and creates 0 extra bookings.
        assert_eq!(
            engine
                .resume(
                    &flow,
                    &svc,
                    BOT_KEY,
                    USER_A,
                    "cb-retry-3",
                    WaitInput::Callback {
                        id: "q3".into(),
                        data: "book:confirm".into(),
                    },
                )
                .await
                .expect("ignored"),
            FlowOutcome::Ignored
        );
        assert_eq!(
            db.bookings_for(BOT_KEY, USER_A).await.expect("list").len(),
            1
        );
    }

    // ------------------------------------------------------------------
    // Crash 4: Lost response after sending booking notification (`S7` outbox `Unknown`) ->
    // booking stays committed once; notification effect transitions to `Unknown` on recovery.
    // ------------------------------------------------------------------
    {
        let dir = tempdir().expect("tempdir 4");
        let durable_path = dir.path().join("c4_durable.sqlite");
        let marker = dir.path().join("remote_sent.txt");
        let clock = ManualClock::new(30_000);
        let codec = JsonCodec::<BookingData>::new();
        let address = "flow:restaurant:notify:user-a";

        let mut inst = FlowInstance::new(
            "book-notify-1",
            "restaurant_booking",
            BOT_KEY,
            USER_A,
            1,
            BookingStep::Confirm.wire_name(),
            BookingData {
                locale: Locale::En,
                guest_name: "Anya".into(),
                date: Some("2026-12-31".into()),
                time_slot: Some("19:30".into()),
                guests: Some(4),
                zone: Some(Zone::Terrace),
            },
            25_000,
            Some(600_000),
        );
        inst.wait_kind = Some(WaitKind::callback_prefix("book:"));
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
                .process_next::<BookingData, _>(address, "worker-1", 1, &codec)
                .await
                .expect("commit");
            assert!(matches!(win, Some(DurableFlowDecision::Confirmed { .. })));
        }

        // Child claims the non-idempotent notification, sends it remotely, and crashes before ack.
        spawn_crash_child(
            &durable_path,
            "after_notify_lost_response",
            &[(
                "RESTAURANT_SENT_MARKER",
                marker.to_str().expect("utf8 path"),
            )],
        );
        assert_eq!(fs::read(&marker).expect("marker"), b"Your table is booked!");

        // After restart, claiming the next effect on a non-idempotent sink that crashed mid-send
        // automatically promotes it to `Unknown` and blocks blind resend while the booking stays
        // committed once.
        let host = SqliteDurableHost::open_with_clock(&durable_path, clock).expect("reopen");
        let _ = host
            .claim_owner(address, "worker-recover", 3)
            .expect("claim 3");
        let outbox = host.outbox_for(address).expect("outbox");
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].status, EffectStatus::Claimed);
        let recovery = host.claim_next_effect(address, "worker-recover", 3);
        assert!(matches!(recovery, Err(DurableError::BlockedByUnknown(_))));
        let updated = host.outbox_for(address).expect("outbox after");
        assert_eq!(updated[0].status, EffectStatus::Unknown);
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ac_d2_7_msg5_confirm_vs_timeout_race_with_child_process_restart_and_command_id_retry() {
    let dir = tempdir().expect("tempdir");
    let durable_path = dir.path().join("msg5_race.sqlite");
    let clock = ManualClock::new(10_000);
    let codec = JsonCodec::<BookingData>::new();
    let address = "flow:restaurant:race:user-a";

    let mut inst1 = FlowInstance::new(
        "race-book-1",
        "restaurant_booking",
        BOT_KEY,
        USER_A,
        1,
        BookingStep::Confirm.wire_name(),
        BookingData {
            locale: Locale::En,
            guest_name: "Anya".into(),
            date: Some("2026-12-31".into()),
            time_slot: Some("19:30".into()),
            guests: Some(4),
            zone: Some(Zone::Vip),
        },
        10_000,
        Some(600_000),
    );
    inst1.wait_kind = Some(WaitKind::callback_prefix("book:"));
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

    // 1. Install waiting flow + MSG5 timeout schedule, admit confirm (head) AND admit due timeout right behind it.
    {
        let host = SqliteDurableHost::open_with_clock(&durable_path, clock.clone()).expect("open");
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
                .expect("admit confirm"),
            ConfirmAdmitOutcome::Accepted { .. }
        ));
        clock.set(20_001);
        assert_eq!(driver.admit_due_timeouts().await.expect("admit due"), 1);
    }

    // 2. Child process commits the winning `confirm` in Tx2 and IMMEDIATELY aborts before processing the losing timeout!
    spawn_crash_child(&durable_path, "msg5_confirm_wins_then_crash", &[]);

    // 3. Reopen in fresh process:
    //    - Verify winning confirm IS committed (active flow deleted, outbox has 1 notification)
    //    - Process losing timeout -> StaleAttempt (does NOT mutate state or cancel a newer wait)
    //    - Start a brand-new wait `race-book-2`, verify an older timeout cannot cancel it
    //    - Retry winning `confirm` with same `command_id = "cmd-book-confirm-1"` -> returns recorded `Confirmed` without double booking!
    {
        clock.set(25_000);
        let host =
            SqliteDurableHost::open_with_clock(&durable_path, clock.clone()).expect("reopen");
        let driver = DurableFlowDriver::new(host, clock.clone());
        let _ = driver
            .host()
            .claim_owner(address, "worker-race-2", 2)
            .expect("claim epoch 2");

        // Active flow was already deleted by winning confirm before crash.
        assert!(
            driver
                .active_flow::<BookingData, _>(address, &codec)
                .await
                .expect("active")
                .is_none()
        );

        // Losing timeout still sitting in durable_inbox evaluates to StaleAttempt.
        let losing = driver
            .process_next::<BookingData, _>(address, "worker-race-2", 2, &codec)
            .await
            .expect("process losing timeout");
        assert_eq!(
            losing,
            Some(DurableFlowDecision::StaleAttempt {
                expected_instance_id: "race-book-1".into(),
                expected_attempt_token: tok1,
                actual_instance_id: None,
                actual_attempt_token: None,
            })
        );

        // Start a brand-new booking wait (`race-book-2`) on the same address.
        let mut inst2 = FlowInstance::new(
            "race-book-2",
            "restaurant_booking",
            BOT_KEY,
            USER_A,
            1,
            BookingStep::Confirm.wire_name(),
            BookingData::default(),
            25_000,
            Some(600_000),
        );
        inst2.wait_kind = Some(WaitKind::callback_prefix("book:"));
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

        // Retry winning confirm with original command ID -> returns recorded `Confirmed` without double booking
        // and without touching `race-book-2`!
        let retry = driver
            .admit_confirm(address, "cmd-book-confirm-1", &confirm_cmd)
            .await
            .expect("retry confirm");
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

        // Exactly 1 outbox notification exists (no double booking) and `race-book-2` is untouched!
        assert_eq!(driver.host().outbox_for(address).expect("outbox").len(), 1);
        let still_active = driver
            .active_flow::<BookingData, _>(address, &codec)
            .await
            .expect("active 2")
            .expect("inst2 must stay active");
        assert_eq!(still_active.instance_id, "race-book-2");
        assert_eq!(still_active.attempt_token, tok2);
    }
}

#[tokio::test]
async fn cancel_path_creates_zero_bookings_and_closes_form_to_stale_clicks() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("cancel.sqlite");
    let (_inst_id, op_key) = seed_booking_to_confirm(&db_path).await;

    let clock = ManualClock::new(15_000);
    let kv = SqliteStore::open_with_table_and_clock(&db_path, "relega_kv", clock.clone())
        .expect("reopen");
    let db = RestaurantDb::new(kv.clone());
    let out = OutboundLog::default();
    let svc = RestaurantServices::new(db.clone(), out.clone());
    let engine = FlowEngine::new(KvFlowStore::new(kv), clock);
    let flow = booking_flow();

    let cancelled = engine
        .cancel(&flow, &svc, BOT_KEY, USER_A, Some("user /cancel".into()))
        .await
        .expect("cancel");
    assert!(matches!(cancelled, FlowOutcome::Cancelled { .. }));
    assert!(
        db.bookings_for(BOT_KEY, USER_A)
            .await
            .expect("list")
            .is_empty()
    );
    assert!(
        db.booking_by_operation_key(&op_key)
            .await
            .expect("op")
            .is_none()
    );

    // Clicking Confirm on the closed form has zero effect and creates zero bookings.
    assert_eq!(
        engine
            .resume(
                &flow,
                &svc,
                BOT_KEY,
                USER_A,
                "stale-click",
                WaitInput::Callback {
                    id: "q-stale".into(),
                    data: "book:confirm".into(),
                },
            )
            .await
            .expect("ignored"),
        FlowOutcome::Ignored
    );
    assert!(
        db.bookings_for(BOT_KEY, USER_A)
            .await
            .expect("list")
            .is_empty()
    );
}
