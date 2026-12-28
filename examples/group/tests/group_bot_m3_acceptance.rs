//! End-to-end M3 acceptance tests for Example 08 (`08-group-bot`):
//! - Personal (`2`), group (`5`), and global (`9`) counters across chats and SQLite restart.
//! - `/remind <minutes> <what>` replacement by ID and real OS child-process restart delivery.
//! - Two independent SQLite worker schedulers racing CAS claim without double execution.
//! - Scoped command menus (`PrivateChats` vs `GroupChats`) and `v0 -> v1` session migration.

use std::env;
use std::path::Path;
use std::process::Command as OsCommand;
use std::sync::Arc;
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_client::model::{
    BotCommandScope, BotCommandScopeAllGroupChats, BotCommandScopeAllPrivateChats, Update,
};
use relega_core::bot::Program;
use relega_core::metadata::CommandSyncOp;
use relega_core::session::by_chat_and_sender;
use relega_group::{
    GroupDeps, GroupSession, GroupSessionCodec, build_group_bot, build_group_scheduler,
    group_command_sync_config, group_session_loader, parse_reminder_args,
};
use relega_sqlite::SqliteStore;
use relega_sqlite::kv::DEFAULT_KV_TABLE;
use relega_storage::{
    KeyValueStore, ManualClock, SessionError, SessionScope, VersionedSessionStore,
};
use relega_testing::factory::Factory;
use relega_testing::mock;
use relega_tokio::Registry;
use tempfile::tempdir;
use tokio::join;
use tokio::spawn;
use tokio::sync::Barrier;

const CHILD_ENV_MODE: &str = "RELEGA_GROUP_BOT_CHILD";
const CHILD_ENV_DB: &str = "RELEGA_GROUP_BOT_DB";
const CHILD_ENV_CLOCK_MS: &str = "RELEGA_GROUP_BOT_CLOCK_MS";

fn group_msg(chat_id: i64, user_id: i64, update_id: i64, text: &str) -> Update {
    let factory = Factory {
        chat_id,
        user_id,
        chat_type: String::from("supergroup"),
        ..Factory::default()
    };
    if text.starts_with('/') {
        factory.command(update_id, text)
    } else {
        factory.text(update_id, text)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end 2/5/9 counter scenario across two chats and SQLite restart"
)]
#[tokio::test]
async fn ac_example_08_personal_group_global_counters_2_5_9_and_sqlite_restart() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("group_counters.sqlite3");
    let clock = ManualClock::new(10_000);

    // Process 1:
    // - Member A (user 101) sends 2 messages in group -500.
    // - Member B (user 202) sends 3 messages in group -500.
    // - Member C (user 303) sends 4 messages in neighboring group -600.
    {
        let store =
            SqliteStore::open_with_table_and_clock(&db_path, DEFAULT_KV_TABLE, clock.clone())
                .expect("open p1");
        let (api, calls) = mock::message_client();
        let deps = GroupDeps::new(api, store, clock.clone());
        let actors = Registry::keyed_with_loader(
            build_group_bot(deps.clone()),
            group_session_loader(deps.sessions),
            by_chat_and_sender,
        )
        .start()
        .expect("start p1 actors");

        for (uid, chat, user, body) in [
            (1, -500, 101, "hi 1"),
            (2, -500, 101, "hi 2"),
            (3, -500, 202, "hey 1"),
            (4, -500, 202, "hey 2"),
            (5, -500, 202, "hey 3"),
            (6, -600, 303, "other 1"),
            (7, -600, 303, "other 2"),
            (8, -600, 303, "other 3"),
            (9, -600, 303, "other 4"),
        ] {
            actors
                .try_dispatch(group_msg(chat, user, uid, body))
                .expect("admit")
                .await
                .expect("turn ok");
        }
        assert!(
            calls.since(0).is_empty(),
            "counting messages sends no reply"
        );

        // Before handling `/stats`, Member A sees personal=2, group=5, global=9.
        actors
            .try_dispatch(group_msg(-500, 101, 10, "/stats"))
            .expect("admit stats A")
            .await
            .expect("stats A ok");
        actors
            .try_dispatch(group_msg(-500, 202, 11, "/stats"))
            .expect("admit stats B")
            .await
            .expect("stats B ok");
        actors
            .try_dispatch(group_msg(-600, 303, 12, "/stats"))
            .expect("admit stats C")
            .await
            .expect("stats C ok");
        // Calling `/stats` again confirms `/stats` itself did not mutate any counter.
        actors
            .try_dispatch(group_msg(-500, 101, 13, "/stats"))
            .expect("admit stats A repeat")
            .await
            .expect("stats A repeat ok");

        let sent = calls.since(0);
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].body["chat_id"], -500);
        assert_eq!(sent[0].body["text"], "you: 2\nthis chat: 5\neverywhere: 9");
        assert_eq!(sent[1].body["chat_id"], -500);
        assert_eq!(sent[1].body["text"], "you: 3\nthis chat: 5\neverywhere: 9");
        assert_eq!(sent[2].body["chat_id"], -600);
        assert_eq!(sent[2].body["text"], "you: 4\nthis chat: 4\neverywhere: 9");
        assert_eq!(sent[3].body["text"], "you: 2\nthis chat: 5\neverywhere: 9");

        assert!(actors.shutdown(Duration::from_secs(2)).await);
    }

    // Process 2 (fresh SQLite connection & empty in-memory actor table): reloads exact state.
    {
        let store =
            SqliteStore::open_with_table_and_clock(&db_path, DEFAULT_KV_TABLE, clock.clone())
                .expect("open p2");
        let (api, calls) = mock::message_client();
        let deps = GroupDeps::new(api, store, clock);
        let actors = Registry::keyed_with_loader(
            build_group_bot(deps.clone()),
            group_session_loader(deps.sessions),
            by_chat_and_sender,
        )
        .start()
        .expect("start p2 actors");

        actors
            .try_dispatch(group_msg(-500, 101, 20, "/stats"))
            .expect("admit stats after restart")
            .await
            .expect("stats after restart ok");
        actors
            .try_dispatch(group_msg(-500, 101, 21, "back online"))
            .expect("admit message after restart")
            .await
            .expect("message after restart ok");
        actors
            .try_dispatch(group_msg(-500, 101, 22, "/stats"))
            .expect("admit stats after increment")
            .await
            .expect("stats after increment ok");

        let sent = calls.since(0);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].body["text"], "you: 2\nthis chat: 5\neverywhere: 9");
        assert_eq!(sent[1].body["text"], "you: 3\nthis chat: 6\neverywhere: 10");

        assert!(actors.shutdown(Duration::from_secs(2)).await);
    }
}

#[tokio::test]
async fn ac_example_08_remind_survives_real_os_process_restart_and_replaces_by_id() {
    if let Ok(mode) = env::var(CHILD_ENV_MODE) {
        let db = env::var(CHILD_ENV_DB).expect("child db path");
        let now_ms: u64 = env::var(CHILD_ENV_CLOCK_MS)
            .expect("child clock ms")
            .parse()
            .expect("valid u64 clock");
        run_child_step(&mode, Path::new(&db), now_ms).await;
        return;
    }

    assert_eq!(parse_reminder_args(""), None);
    assert_eq!(parse_reminder_args("0 water"), None);
    assert_eq!(parse_reminder_args("2   "), None);
    assert_eq!(
        parse_reminder_args("2 water the plants"),
        Some((2, String::from("water the plants")))
    );

    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("group_remind_restart.sqlite3");
    let exe = env::current_exe().expect("current test executable");

    // Real OS child process #1: handles invalid `/remind`, schedules `/remind 2 water`,
    // then replaces it by ID with `/remind 2 stand up` and terminates.
    let status1 = OsCommand::new(&exe)
        .args([
            "--exact",
            "ac_example_08_remind_survives_real_os_process_restart_and_replaces_by_id",
            "--nocapture",
        ])
        .env(CHILD_ENV_MODE, "schedule")
        .env(CHILD_ENV_DB, &db_path)
        .env(CHILD_ENV_CLOCK_MS, "100000")
        .status()
        .expect("spawn child 1");
    assert!(status1.success(), "child process #1 must succeed");

    // Real OS child process #2: reopens the same SQLite file 2 minutes later (100_000 + 120_000)
    // and fires the persisted reminder once (never firing the replaced text).
    let status2 = OsCommand::new(&exe)
        .args([
            "--exact",
            "ac_example_08_remind_survives_real_os_process_restart_and_replaces_by_id",
            "--nocapture",
        ])
        .env(CHILD_ENV_MODE, "deliver")
        .env(CHILD_ENV_DB, &db_path)
        .env(CHILD_ENV_CLOCK_MS, "220000")
        .status()
        .expect("spawn child 2");
    assert!(status2.success(), "child process #2 must succeed");
}

async fn run_child_step(mode: &str, db_path: &Path, now_ms: u64) {
    let clock = ManualClock::new(now_ms);
    let store = SqliteStore::open_with_table_and_clock(db_path, DEFAULT_KV_TABLE, clock.clone())
        .expect("open child sqlite");
    if mode == "schedule" {
        let (api, calls) = mock::message_client();
        let deps = GroupDeps::new(api, store, clock);
        let actors = Registry::keyed_with_loader(
            build_group_bot(deps.clone()),
            group_session_loader(deps.sessions),
            by_chat_and_sender,
        )
        .start()
        .expect("start child 1 actors");

        actors
            .try_dispatch(group_msg(-700, 42, 1, "/remind 0 invalid"))
            .expect("admit invalid")
            .await
            .expect("invalid ok");
        actors
            .try_dispatch(group_msg(-700, 42, 2, "/remind 2 water"))
            .expect("admit first")
            .await
            .expect("first ok");
        actors
            .try_dispatch(group_msg(-700, 42, 3, "/remind 2 stand up"))
            .expect("admit replacement")
            .await
            .expect("replacement ok");

        let sent = calls.since(0);
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0].body["text"], "usage: /remind <minutes> <what>");
        assert_eq!(sent[1].body["text"], "ok, in 2 min");
        assert_eq!(sent[2].body["text"], "ok, in 2 min");
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    } else if mode == "deliver" {
        let (api, calls) = mock::message_client();
        let scheduler = build_group_scheduler(api, store, clock);

        let handles = scheduler.tick_once().await.expect("tick after restart");
        assert_eq!(handles.len(), 1, "exactly one reminder due after restart");
        for handle in handles {
            let outcome = handle.await.expect("join reminder");
            assert!(
                outcome.result.is_ok(),
                "reminder delivery failed: {outcome:?}"
            );
        }

        // Second tick sees zero remaining reminders.
        let second_tick = scheduler.tick_once().await.expect("second tick");
        assert!(second_tick.is_empty());

        let sent = calls.since(0);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body["chat_id"], -700);
        assert_eq!(sent[0].body["text"], "⏰ stand up");
        let report = scheduler.shutdown(Duration::from_secs(2)).await;
        assert!(!report.timed_out);
    } else {
        panic!("unknown child mode: {mode}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac_example_08_two_workers_never_claim_same_reminder_simultaneously() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("group_two_workers.sqlite3");
    let clock = ManualClock::new(50_000);

    let store_bot =
        SqliteStore::open_with_table_and_clock(&db_path, DEFAULT_KV_TABLE, clock.clone())
            .expect("open bot store");
    let store_worker_a =
        SqliteStore::open_with_table_and_clock(&db_path, DEFAULT_KV_TABLE, clock.clone())
            .expect("open worker A store");
    let store_worker_b =
        SqliteStore::open_with_table_and_clock(&db_path, DEFAULT_KV_TABLE, clock.clone())
            .expect("open worker B store");

    let (bot_api, _bot_calls) = mock::message_client();
    let (worker_api, worker_calls) = mock::message_client();
    let deps = GroupDeps::new(bot_api, store_bot, clock.clone());
    let actors = Registry::keyed_with_loader(
        build_group_bot(deps.clone()),
        group_session_loader(deps.sessions),
        by_chat_and_sender,
    )
    .start()
    .expect("actors");
    let worker_a = Arc::new(build_group_scheduler(
        worker_api.clone(),
        store_worker_a,
        clock.clone(),
    ));
    let worker_b = Arc::new(build_group_scheduler(
        worker_api,
        store_worker_b,
        clock.clone(),
    ));

    // Race two independent SQLite scheduler workers across 10 reminders.
    for round in 1_i64..=10 {
        let user_id = 1_000 + round;
        let cmd = format!("/remind 1 task-{round}");
        actors
            .try_dispatch(group_msg(-800, user_id, round, &cmd))
            .expect("admit remind")
            .await
            .expect("remind scheduled");

        clock.advance(Duration::from_secs(60));

        let barrier = Arc::new(Barrier::new(2));
        let task_a = spawn({
            let w = Arc::clone(&worker_a);
            let b = Arc::clone(&barrier);
            async move {
                b.wait().await;
                w.tick_once().await.expect("worker A tick")
            }
        });
        let task_b = spawn({
            let w = Arc::clone(&worker_b);
            let b = Arc::clone(&barrier);
            async move {
                b.wait().await;
                w.tick_once().await.expect("worker B tick")
            }
        });
        let (res_a, res_b) = join!(task_a, task_b);
        let mut claimed = res_a.expect("join A");
        claimed.extend(res_b.expect("join B"));
        assert_eq!(
            claimed.len(),
            1,
            "strictly one worker must claim reminder round {round}"
        );
        for handle in claimed {
            let outcome = handle.await.expect("join claimed job");
            assert!(outcome.result.is_ok(), "job failed: {outcome:?}");
        }
    }

    let sent = worker_calls.since(0);
    assert_eq!(sent.len(), 10, "each reminder must fire exactly once");
    for round in 1_usize..=10 {
        assert_eq!(sent[round - 1].body["chat_id"], -800);
        assert_eq!(sent[round - 1].body["text"], format!("⏰ task-{round}"));
    }

    assert!(actors.shutdown(Duration::from_secs(2)).await);
    assert!(!worker_a.shutdown(Duration::from_secs(2)).await.timed_out);
    assert!(!worker_b.shutdown(Duration::from_secs(2)).await.timed_out);
}

#[tokio::test]
async fn ac_example_08_scoped_command_menus_and_v0_session_migration() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("group_meta_v0.sqlite3");
    let clock = ManualClock::new(1_000);
    let store = SqliteStore::open_with_table_and_clock(&db_path, DEFAULT_KV_TABLE, clock.clone())
        .expect("open sqlite");

    // 1. Scoped menus: PrivateChats -> [remind, stats], GroupChats -> [stats].
    let (api, _) = mock::message_client();
    let program = build_group_bot(GroupDeps::new(api, store.clone(), clock));
    let meta = program.metadata();
    let catalog = meta.command_catalog();
    let ops = group_command_sync_config()
        .try_plan(&catalog, None)
        .expect("plan command scopes");
    assert_eq!(ops.len(), 2);
    match &ops[0] {
        CommandSyncOp::Set {
            commands,
            scope,
            language_code,
        } => {
            assert_eq!(
                *scope,
                Some(BotCommandScope::AllPrivateChats(
                    BotCommandScopeAllPrivateChats::new()
                ))
            );
            assert_eq!(*language_code, None);
            let names: Vec<&str> = commands.iter().map(|c| c.command.as_str()).collect();
            assert_eq!(names, vec!["remind", "stats"]);
        }
        other @ CommandSyncOp::Delete { .. } => {
            panic!("expected Set op for private chats, got {other:?}")
        }
    }
    match &ops[1] {
        CommandSyncOp::Set {
            commands,
            scope,
            language_code,
        } => {
            assert_eq!(
                *scope,
                Some(BotCommandScope::AllGroupChats(
                    BotCommandScopeAllGroupChats::new()
                ))
            );
            assert_eq!(*language_code, None);
            let names: Vec<&str> = commands.iter().map(|c| c.command.as_str()).collect();
            assert_eq!(names, vec!["stats"]);
        }
        other @ CommandSyncOp::Delete { .. } => {
            panic!("expected Set op for group chats, got {other:?}")
        }
    }

    // 2. Legacy v0 unversioned record migrates to v1 without resetting `sent`, while future v99 fails cleanly.
    let scope = SessionScope::new("group-bot", "session");
    let raw_key = "sess:9:group-bot:7:session:-500:77";
    store
        .set(raw_key, br#"{"sent":7}"#, None)
        .await
        .expect("seed v0 record");
    let sessions = VersionedSessionStore::new(store.clone(), scope, GroupSessionCodec);
    let loaded = sessions
        .load("-500:77", None, GroupSession::default)
        .await
        .expect("migrate v0");
    assert_eq!(*loaded.state(), GroupSession { sent: 7 });

    let future_key = "sess:9:group-bot:7:session:-500:88";
    let future_bytes = br#"{"v":99,"r":1,"s":0,"d":{"sent":99}}"#;
    store
        .set(future_key, future_bytes, None)
        .await
        .expect("seed future v99");
    let err = sessions
        .load("-500:88", None, GroupSession::default)
        .await
        .expect_err("future version must error");
    assert!(
        matches!(err, SessionError::Codec { .. }),
        "unexpected: {err:?}"
    );
    assert_eq!(
        store.get(future_key).await.expect("raw intact"),
        Some(future_bytes.to_vec()),
        "failed decode must preserve the original stored bytes intact"
    );
}
