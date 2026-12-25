//! File-backed SQLite S1 conformance, S2 reopen/concurrency, S3, and R3->S3 replay tests.

use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_sqlite::SqliteStore;
use relega_storage::conformance::verify_kv_backend;
use relega_storage::{
    CasExpected, CasOutcome, CodecError, FailureLog, KeyValueStore, ManualClock, ManualReplayer,
    OwnerEpoch, ReplayOutcome, SessionCodec, SessionError, SessionScope, SharedStore, StorageError,
    StoreKey, VersionedSessionStore,
};
use relega_tokio::{Registry, TurnError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::tempdir;
use tokio::runtime::Builder;
use tokio::sync::Notify;
use tokio::task::spawn_blocking;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum RegStep {
    #[default]
    Idle,
    Name,
    Confirm {
        name: String,
    },
    Saved {
        name: String,
    },
}

#[derive(Clone, Copy, Debug, Default)]
struct RegCodec;

impl SessionCodec<RegStep> for RegCodec {
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, state: &RegStep) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|e| CodecError::Encode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: Value) -> Result<RegStep, CodecError> {
        match version {
            0 | 1 => {
                serde_json::from_value(raw).map_err(|e| CodecError::CorruptJson(e.to_string()))
            }
            other => Err(CodecError::UnsupportedFutureVersion {
                found: other,
                max_supported: Self::CURRENT_VERSION,
            }),
        }
    }
}

#[tokio::test]
async fn ac_s1_sqlite_passes_conformance_wal_synchronous_full_reopen_and_two_connections() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("kv.sqlite3");
    let clock = ManualClock::new(100_000);

    // Custom valid table name + reject invalid table name.
    assert_eq!(
        SqliteStore::open_with_table_and_clock(&db_path, "bad;table", clock.clone())
            .expect_err("invalid table rejected"),
        StorageError::InvalidTableName
    );
    let store = SqliteStore::open_with_table_and_clock(&db_path, "custom_kv_v1", clock.clone())
        .expect("open sqlite");
    assert!(store.verify_synchronous_full().expect("synchronous=FULL"));
    assert!(
        store
            .journal_mode()
            .expect("wal")
            .eq_ignore_ascii_case("wal")
    );
    store.migrate().expect("idempotent re-migration");

    // Full S1 conformance suite on file-backed SQLite.
    verify_kv_backend(&store, &clock).await;

    // Persist a value, drop store, reopen from disk -> value survives restart.
    store
        .set("persist:key", b"alive-after-restart", None)
        .await
        .expect("set");
    drop(store);

    let conn_a = SqliteStore::open_with_table_and_clock(&db_path, "custom_kv_v1", clock.clone())
        .expect("reopen conn A");
    let conn_b = SqliteStore::open_with_table_and_clock(&db_path, "custom_kv_v1", clock)
        .expect("open conn B");
    assert_eq!(
        conn_a.get("persist:key").await.expect("read after reopen"),
        Some(b"alive-after-restart".to_vec())
    );

    // Two independent SQLite connections race CAS on the same key -> exactly one wins.
    let CasOutcome::Applied(v1) = conn_a
        .compare_and_set("two_conn_cas", CasExpected::Absent, b"init", None)
        .await
        .expect("init")
    else {
        panic!("expected init applied");
    };
    let (r_a, r_b) = tokio::join!(
        spawn_blocking({
            let a = conn_a.clone();
            move || futures_block_cas(&a, v1, b"from-a")
        }),
        spawn_blocking({
            let b = conn_b.clone();
            move || futures_block_cas(&b, v1, b"from-b")
        })
    );
    let r_a = r_a.expect("join a").expect("cas a");
    let r_b = r_b.expect("join b").expect("cas b");
    let wins = usize::from(matches!(r_a, CasOutcome::Applied(_)))
        + usize::from(matches!(r_b, CasOutcome::Applied(_)));
    let conflicts = usize::from(matches!(r_a, CasOutcome::Conflict(_)))
        + usize::from(matches!(r_b, CasOutcome::Conflict(_)));
    assert_eq!(wins, 1);
    assert_eq!(conflicts, 1);

    // SharedStore across two separate SQLite connections: 100 + 100 == 200 (AC-S2.4).
    let shared_a = SharedStore::new(conn_a);
    let shared_b = SharedStore::new(conn_b);
    let ta = tokio::spawn(async move {
        for _ in 0..100 {
            shared_a
                .update::<u64>(&StoreKey::Chat(55), None, |n| n + 1)
                .await
                .expect("inc a");
        }
    });
    let tb = tokio::spawn(async move {
        for _ in 0..100 {
            shared_b
                .update::<u64>(&StoreKey::Chat(55), None, |n| n + 1)
                .await
                .expect("inc b");
        }
    });
    ta.await.expect("join shared a");
    tb.await.expect("join shared b");
    let verify_conn =
        SqliteStore::open_with_table_and_clock(&db_path, "custom_kv_v1", ManualClock::new(100_000))
            .expect("reopen verify");
    assert_eq!(
        SharedStore::new(verify_conn)
            .get_or_default::<u64>(&StoreKey::Chat(55))
            .await
            .expect("200"),
        200
    );
}

fn futures_block_cas(
    store: &SqliteStore<ManualClock>,
    expected_ver: relega_storage::Version,
    val: &[u8],
) -> Result<CasOutcome, StorageError> {
    let rt = Builder::new_current_thread().build().expect("rt");
    rt.block_on(store.compare_and_set(
        "two_conn_cas",
        CasExpected::Version(expected_ver),
        val,
        None,
    ))
}

#[tokio::test]
async fn ac_s2_sqlite_registration_survives_restart_and_fences_stale_owner() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("reg.sqlite3");

    // Process 1: enter name "Anya", persist Confirm step, then stop.
    {
        let store = SqliteStore::open(&db_path).expect("open p1");
        let sessions =
            VersionedSessionStore::new(store, SessionScope::new("reg-demo", "web"), RegCodec);
        let owner1 = OwnerEpoch::new("proc-1", 1);
        sessions
            .claim_owner("user-1", owner1.clone())
            .await
            .expect("claim 1");
        let mut h = sessions
            .load("user-1", Some(owner1), RegStep::default)
            .await
            .expect("load p1");
        h.apply_change(
            RegStep::Confirm {
                name: "Anya".into(),
            },
            1,
        );
        assert!(sessions.save(&mut h).await.expect("save confirm"));
    }

    // Process 2: reopen same file, claim epoch 2, confirm "yes" -> Saved { name: "Anya" }.
    {
        let store = SqliteStore::open(&db_path).expect("open p2");
        let sessions =
            VersionedSessionStore::new(store, SessionScope::new("reg-demo", "web"), RegCodec);
        let stale_owner = OwnerEpoch::new("proc-1", 1);
        let owner2 = OwnerEpoch::new("proc-2", 2);
        sessions
            .claim_owner("user-1", owner2.clone())
            .await
            .expect("claim 2");

        let mut stale_h = sessions
            .load("user-1", Some(stale_owner), RegStep::default)
            .await
            .expect("load stale");
        stale_h.apply_change(RegStep::Idle, 2);
        assert_eq!(
            sessions.save(&mut stale_h).await,
            Err(SessionError::StaleOwnerEpoch)
        );

        let mut h2 = sessions
            .load("user-1", Some(owner2), RegStep::default)
            .await
            .expect("load p2");
        assert_eq!(
            *h2.state(),
            RegStep::Confirm {
                name: "Anya".into()
            }
        );
        h2.apply_change(
            RegStep::Saved {
                name: "Anya".into(),
            },
            2,
        );
        assert!(sessions.save(&mut h2).await.expect("save final"));
    }

    // Process 3: verify Saved("Anya") persisted cleanly.
    let store = SqliteStore::open(&db_path).expect("open p3");
    let sessions =
        VersionedSessionStore::new(store, SessionScope::new("reg-demo", "web"), RegCodec);
    let h3 = sessions
        .load("user-1", None, RegStep::default)
        .await
        .expect("load p3");
    assert_eq!(
        *h3.state(),
        RegStep::Saved {
            name: "Anya".into()
        }
    );
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WorkEvent {
    id: u64,
    key: u16,
    block: bool,
}

struct BlockingPlugin;

impl Plugin<Vec<u64>, &'static str, Arc<Notify>, WorkEvent> for BlockingPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, Vec<u64>, Arc<Notify>, WorkEvent>,
    ) -> Result<Change<Vec<u64>>, &'static str> {
        if ctx.update.block {
            ctx.deps.notify_one();
            pending::<()>().await;
        }
        let mut next = ctx.session.clone();
        next.push(ctx.update.id);
        Ok(Change::Set(next))
    }
}

#[tokio::test]
async fn ac_r3_3_shutdown_timeout_hands_off_unfinished_to_s3_sqlite_and_replays_once_after_restart()
{
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("r3_s3.sqlite3");

    // Process 1: turn times out on shutdown -> on_unfinished records into SQLite S3 FailureLog.
    {
        let store = SqliteStore::open(&db_path).expect("open p1");
        let log = FailureLog::new(store, relega_storage::SystemClock);
        let entered = Arc::new(Notify::new());
        let recorded = Arc::new(Mutex::new(Vec::<(u64, Vec<u8>, String)>::new()));
        let rec_clone = Arc::clone(&recorded);
        let actors = Registry::keyed(
            Bot::new(Arc::clone(&entered)).plugin(BlockingPlugin),
            Vec::<u64>::new,
            |ev: &WorkEvent| Some(ev.key),
        )
        .on_unfinished(move |item| {
            let bytes = serde_json::to_vec(item.event.as_ref()).expect("serialize unfinished");
            rec_clone.lock().expect("lock").push((
                item.event.id,
                bytes,
                format!("{:?}", item.reason),
            ));
        })
        .start()
        .expect("start registry");

        let active = actors
            .try_dispatch(WorkEvent {
                id: 701,
                key: 1,
                block: true,
            })
            .expect("admit active");
        entered.notified().await;
        let queued = actors
            .try_dispatch(WorkEvent {
                id: 702,
                key: 1,
                block: false,
            })
            .expect("admit queued");

        assert!(!actors.shutdown(Duration::from_millis(20)).await);
        assert!(matches!(active.await, Err(TurnError::ActorStopped)));
        assert!(matches!(queued.await, Err(TurnError::ActorStopped)));

        let items = recorded.lock().expect("lock").clone();
        for (id, payload, cause) in items {
            log.record(id, format!("work:{id}"), payload, cause, None)
                .await
                .expect("persist failure record");
        }
    }

    // Process 2 (restarted): replay FailureLog once -> both events execute in order and clear log.
    {
        let store = SqliteStore::open(&db_path).expect("open p2");
        let log = FailureLog::new(store, relega_storage::SystemClock);
        let applied = Arc::new(Mutex::new(Vec::<u64>::new()));

        let first_report = ManualReplayer::replay_all(
            &log,
            10,
            |_| true,
            |rec| {
                let applied = Arc::clone(&applied);
                let payload = rec.raw_payload.clone();
                async move {
                    let ev: WorkEvent = serde_json::from_slice(&payload).expect("decode");
                    applied.lock().expect("lock").push(ev.id);
                    ReplayOutcome::Succeeded
                }
            },
        )
        .await
        .expect("replay 1");
        assert_eq!(first_report.succeeded, vec![701, 702]);
        assert_eq!(*applied.lock().expect("lock"), vec![701, 702]);

        // Second replay finds an empty log (single replay after restart).
        let second_report =
            ManualReplayer::replay_all(&log, 10, |_| true, |_| async { ReplayOutcome::Succeeded })
                .await
                .expect("replay 2");
        assert!(second_report.succeeded.is_empty());
    }
}
