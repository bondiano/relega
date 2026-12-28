//! File-backed SQLite S1 conformance, S2 reopen/concurrency, S3, and R3->S3 replay tests.

use std::env;
use std::future::{Future, pending, ready};
use std::mem;
use std::path::Path;
use std::process::Command as OsCommand;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use relega_client::model::{Message, Update};
use relega_client::requests::SendMessage;
use relega_client::{ChatId, Execute};
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::scene::Transition;
use relega_core::session::{SessionKey, by_chat, by_chat_and_sender};
use relega_sqlite::SqliteStore;
use relega_storage::conformance::verify_kv_backend;
use relega_storage::{
    BackendErrorKind, CasExpected, CasOutcome, CodecError, FailureLog, KeyValueStore, ManualClock,
    ManualReplayer, OwnerEpoch, ReplayOutcome, ScanPage, SessionCodec, SessionError, SessionScope,
    SharedStore, StorageError, StoreKey, StoredValue, Version, VersionedSessionStore,
};
use relega_tokio::{Registry, TurnError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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

// ============================================================================
// Registration persistence check after R1 (`docs/roadmap/releases.md#registration`)
// ============================================================================

const REG_CHILD_MODE: &str = "RELEGA_REG_RESTART_MODE";
const REG_CHILD_DB: &str = "RELEGA_REG_RESTART_DB";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum RegProfileV2 {
    #[default]
    Idle,
    Name,
    Confirm {
        name: String,
    },
    Saved {
        name: String,
        confirmed_via: String,
    },
}

impl RegProfileV2 {
    fn step(&self, input: &str, actor_tag: &str) -> Transition<Self, String> {
        let trimmed = input.trim();
        match self {
            Self::Idle if trimmed == "/name" => {
                Transition::Go(Self::Name, String::from("What is your name?"))
            }
            Self::Name | Self::Confirm { .. } if trimmed == "/cancel" => {
                Transition::Go(Self::Idle, String::from("Cancelled"))
            }
            Self::Name if trimmed.is_empty() => Transition::Stay(String::from("Enter your name")),
            Self::Name if !trimmed.starts_with('/') => Transition::Go(
                Self::Confirm {
                    name: trimmed.to_owned(),
                },
                format!("Save name {trimmed}?"),
            ),
            Self::Confirm { name } if trimmed == "yes" => Transition::Go(
                Self::Saved {
                    name: name.clone(),
                    confirmed_via: actor_tag.to_owned(),
                },
                String::from("Done"),
            ),
            Self::Confirm { .. } if trimmed == "no" => {
                Transition::Go(Self::Name, String::from("Let's try again"))
            }
            Self::Saved { name, .. } if trimmed == "/name" => {
                Transition::Stay(format!("Your name is {name}"))
            }
            _ => Transition::Pass,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct RegProfileV2Codec;

impl SessionCodec<RegProfileV2> for RegProfileV2Codec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, state: &RegProfileV2) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|e| CodecError::Encode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: Value) -> Result<RegProfileV2, CodecError> {
        match version {
            0 | 1 => {
                let legacy: RegStep =
                    serde_json::from_value(raw).map_err(|e| CodecError::MigrationFailed {
                        from: version,
                        reason: e.to_string(),
                    })?;
                Ok(match legacy {
                    RegStep::Idle => RegProfileV2::Idle,
                    RegStep::Name => RegProfileV2::Name,
                    RegStep::Confirm { name } => RegProfileV2::Confirm { name },
                    RegStep::Saved { name } => RegProfileV2::Saved {
                        name,
                        confirmed_via: String::from("migrated"),
                    },
                })
            }
            2 => serde_json::from_value(raw).map_err(|e| CodecError::CorruptJson(e.to_string())),
            other => Err(CodecError::UnsupportedFutureVersion {
                found: other,
                max_supported: Self::CURRENT_VERSION,
            }),
        }
    }
}

#[derive(Clone, Default)]
struct RecordingSender {
    sent: Arc<Mutex<Vec<(i64, String)>>>,
}

impl RecordingSender {
    fn take(&self) -> Vec<(i64, String)> {
        mem::take(&mut *self.sent.lock().expect("sent"))
    }
}

impl Execute<SendMessage> for RecordingSender {
    type Error = String;

    fn execute(&self, request: SendMessage) -> impl Future<Output = Result<Message, Self::Error>> {
        let chat_id = match request.chat_id {
            Some(ChatId::Id(id)) => id,
            _ => 0,
        };
        self.sent
            .lock()
            .expect("sent")
            .push((chat_id, request.text));
        ready(
            serde_json::from_value(json!({
                "message_id": 1,
                "date": 1,
                "chat": { "id": chat_id, "type": "supergroup" }
            }))
            .map_err(|e| e.to_string()),
        )
    }
}

#[derive(Clone)]
struct RegBotDeps {
    api: RecordingSender,
    sessions: VersionedSessionStore<SqliteStore, RegProfileV2Codec>,
    owner: OwnerEpoch,
    key_mode: RegKeyMode,
}

#[derive(Clone, Copy, Debug)]
enum RegKeyMode {
    PerMember,
    SharedByChat,
}

fn reg_storage_key(mode: RegKeyMode, update: &Update) -> String {
    match mode {
        RegKeyMode::PerMember => match by_chat_and_sender(update) {
            Some(SessionKey::ChatSender(chat, user)) => format!("cs:{chat}:{user}"),
            other => format!("other:{other:?}"),
        },
        RegKeyMode::SharedByChat => match by_chat(update) {
            Some(chat) => format!("chat:{chat}"),
            None => String::from("chat:none"),
        },
    }
}

struct PersistedRegPlugin;

impl Plugin<RegProfileV2, String, RegBotDeps, Update> for PersistedRegPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, RegProfileV2, RegBotDeps, Update>,
    ) -> Result<Change<RegProfileV2>, String> {
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let Some(text) = msg.text.as_deref() else {
            return Ok(Change::Pass);
        };
        let actor_tag = msg
            .from
            .as_ref()
            .map_or_else(|| String::from("anon"), |u| format!("user:{}", u.id));
        match ctx.session.step(text, &actor_tag) {
            Transition::Pass => Ok(Change::Pass),
            Transition::Stay(reply) => {
                ctx.deps
                    .api
                    .execute(SendMessage::in_context(msg, reply))
                    .await?;
                Ok(Change::Handled)
            }
            Transition::Go(next, reply) => {
                let storage_key = reg_storage_key(ctx.deps.key_mode, ctx.update);
                let mut handle = ctx
                    .deps
                    .sessions
                    .load(
                        &storage_key,
                        Some(ctx.deps.owner.clone()),
                        RegProfileV2::default,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                handle.apply_change(
                    next.clone(),
                    u64::try_from(ctx.update.update_id).unwrap_or(0),
                );
                ctx.deps
                    .sessions
                    .save(&mut handle)
                    .await
                    .map_err(|e| e.to_string())?;
                ctx.deps
                    .api
                    .execute(SendMessage::in_context(msg, reply))
                    .await?;
                Ok(Change::Set(next))
            }
        }
    }
}

fn group_text_update(chat_id: i64, user_id: i64, update_id: i64, text: &str) -> Update {
    serde_json::from_value(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000_i64 + update_id,
            "chat": { "id": chat_id, "type": "supergroup" },
            "from": { "id": user_id, "is_bot": false, "first_name": format!("User{user_id}") },
            "text": text
        }
    }))
    .expect("valid group update")
}

#[derive(Clone)]
struct FailingKvStore;

impl KeyValueStore for FailingKvStore {
    fn get(&self, _key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }

    fn get_versioned(
        &self,
        _key: &str,
    ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }

    fn set(
        &self,
        _key: &str,
        _value: &[u8],
        _ttl: Option<Duration>,
    ) -> impl Future<Output = Result<Version, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }

    fn delete(&self, _key: &str) -> impl Future<Output = Result<bool, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }

    fn compare_and_delete(
        &self,
        _key: &str,
        _expected: Version,
    ) -> impl Future<Output = Result<bool, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }

    fn compare_and_set(
        &self,
        _key: &str,
        _expected: CasExpected,
        _next: &[u8],
        _ttl: Option<Duration>,
    ) -> impl Future<Output = Result<CasOutcome, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }

    fn scan(
        &self,
        _prefix: &str,
        _cursor: Option<&str>,
        _limit: usize,
    ) -> impl Future<Output = Result<ScanPage, StorageError>> {
        ready(Err(StorageError::backend(
            BackendErrorKind::Io,
            "simulated disk I/O error",
        )))
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies per-member and by-chat SQLite restarts plus v0/v99 migration and error taxonomy"
)]
#[tokio::test]
async fn ac_m3_registration_two_member_group_isolation_by_chat_restart_and_error_taxonomy() {
    if let Ok(mode) = env::var(REG_CHILD_MODE) {
        let db = env::var(REG_CHILD_DB).expect("reg child db");
        run_reg_child(&mode, Path::new(&db)).await;
        return;
    }

    let dir = tempdir().expect("tempdir");
    let exe = env::current_exe().expect("test exe");

    // 1. Two members in one group (`by_chat_and_sender`):
    //    Process 1: Member 1 enters "Anya" (Confirm); Member 2 starts `/name` (Name).
    //    Process 2: Reopens same SQLite file; Member 1 confirms "yes" -> "Done" & Saved("Anya"),
    //    while Member 2 remains untouched at Name and finishes independently with "Boris".
    let per_member_db = dir.path().join("reg_per_member.sqlite3");
    for mode in ["per_member_p1", "per_member_p2"] {
        let st = OsCommand::new(&exe)
            .args([
                "--exact",
                "ac_m3_registration_two_member_group_isolation_by_chat_restart_and_error_taxonomy",
                "--nocapture",
            ])
            .env(REG_CHILD_MODE, mode)
            .env(REG_CHILD_DB, &per_member_db)
            .status()
            .expect("spawn per-member child");
        assert!(st.success(), "child {mode} failed");
    }

    // 2. Shared group mode (`by_chat`):
    //    Process 1: Member 1 enters "Anya" (Confirm).
    //    Process 2: Reopens same SQLite file; Member 2 confirms "yes" -> "Done";
    //    both members read the same saved result ("Your name is Anya").
    let by_chat_db = dir.path().join("reg_by_chat.sqlite3");
    for mode in ["by_chat_p1", "by_chat_p2"] {
        let st = OsCommand::new(&exe)
            .args([
                "--exact",
                "ac_m3_registration_two_member_group_isolation_by_chat_restart_and_error_taxonomy",
                "--nocapture",
            ])
            .env(REG_CHILD_MODE, mode)
            .env(REG_CHILD_DB, &by_chat_db)
            .status()
            .expect("spawn by-chat child");
        assert!(st.success(), "child {mode} failed");
    }

    // 3. Version migration (v0 -> v2), failed migration preserving prior bytes, unknown future
    //    version preserving prior bytes, and distinct concurrent-write failure modes:
    //    VersionConflict vs StaleOwnerEpoch vs disk/storage failure.
    let err_db = dir.path().join("reg_errors.sqlite3");
    let store = SqliteStore::open(&err_db).expect("open err db");
    let scope = SessionScope::new("reg-m3", "tg");
    let sessions = VersionedSessionStore::new(store.clone(), scope, RegProfileV2Codec);

    // v0 migration succeeds.
    store
        .set(
            "sess:6:reg-m3:2:tg:v0-ok",
            br#"{"Confirm":{"name":"Legacy"}}"#,
            None,
        )
        .await
        .expect("seed v0");
    let migrated = sessions
        .load("v0-ok", None, RegProfileV2::default)
        .await
        .expect("migrate v0 -> v2");
    assert_eq!(
        *migrated.state(),
        RegProfileV2::Confirm {
            name: String::from("Legacy"),
        }
    );

    // Failed migration preserves exact stored bytes.
    let bad_v0 = br#"{"unexpected_field":123}"#;
    store
        .set("sess:6:reg-m3:2:tg:v0-bad", bad_v0, None)
        .await
        .expect("seed bad v0");
    let mig_err = sessions
        .load("v0-bad", None, RegProfileV2::default)
        .await
        .expect_err("bad v0 must fail");
    assert!(matches!(
        mig_err,
        SessionError::Codec {
            source: CodecError::MigrationFailed { from: 0, .. },
            ..
        }
    ));
    assert_eq!(
        store.get("sess:6:reg-m3:2:tg:v0-bad").await.expect("raw"),
        Some(bad_v0.to_vec())
    );

    // Unknown future version preserves exact stored bytes.
    let future_raw = br#"{"v":99,"r":1,"s":1,"d":{"Idle":null}}"#;
    store
        .set("sess:6:reg-m3:2:tg:v99", future_raw, None)
        .await
        .expect("seed v99");
    let fut_err = sessions
        .load("v99", None, RegProfileV2::default)
        .await
        .expect_err("future v99 must fail");
    assert!(matches!(
        fut_err,
        SessionError::Codec {
            source: CodecError::UnsupportedFutureVersion {
                found: 99,
                max_supported: 2,
            },
            ..
        }
    ));
    assert_eq!(
        store.get("sess:6:reg-m3:2:tg:v99").await.expect("raw"),
        Some(future_raw.to_vec())
    );

    // Distinct concurrent-write errors: VersionConflict vs StaleOwnerEpoch vs Storage.
    let ep1 = OwnerEpoch::new("owner-a", 1);
    sessions
        .claim_owner("race-key", ep1.clone())
        .await
        .expect("claim ep1");
    let mut h_a = sessions
        .load("race-key", Some(ep1.clone()), RegProfileV2::default)
        .await
        .expect("load a");
    let mut h_b = sessions
        .load("race-key", Some(ep1), RegProfileV2::default)
        .await
        .expect("load b");
    h_a.apply_change(RegProfileV2::Name, 1);
    assert!(sessions.save(&mut h_a).await.expect("winner saves"));
    h_b.apply_change(
        RegProfileV2::Confirm {
            name: String::from("Stale"),
        },
        1,
    );
    assert_eq!(
        sessions.save(&mut h_b).await,
        Err(SessionError::RevisionConflict)
    );

    let ep2 = OwnerEpoch::new("owner-b", 2);
    sessions
        .claim_owner("race-key", ep2)
        .await
        .expect("claim ep2");
    h_a.apply_change(
        RegProfileV2::Confirm {
            name: String::from("OldOwner"),
        },
        2,
    );
    assert_eq!(
        sessions.save(&mut h_a).await,
        Err(SessionError::StaleOwnerEpoch)
    );

    let failing_sessions = VersionedSessionStore::new(
        FailingKvStore,
        SessionScope::new("reg-m3", "tg"),
        RegProfileV2Codec,
    );
    let disk_err = failing_sessions
        .load("disk-key", None, RegProfileV2::default)
        .await
        .expect_err("disk failure must surface");
    assert!(matches!(disk_err, SessionError::Storage(_)));
}

#[expect(
    clippy::too_many_lines,
    reason = "sequential child-process steps verifying per-member and by-chat SQLite restarts"
)]
async fn run_reg_child(mode: &str, db_path: &Path) {
    let store = SqliteStore::open(db_path).expect("open child sqlite");
    let scope = SessionScope::new("reg-m3", "telegram");
    let sessions = VersionedSessionStore::new(store, scope, RegProfileV2Codec);
    let api = RecordingSender::default();

    if mode == "per_member_p1" {
        let owner = OwnerEpoch::new("proc-1", 1);
        let deps = RegBotDeps {
            api: api.clone(),
            sessions: sessions.clone(),
            owner: owner.clone(),
            key_mode: RegKeyMode::PerMember,
        };
        let loader = sessions.clone();
        let loader_owner = owner.clone();
        let actors = Registry::keyed_with_loader(
            Bot::new(deps).plugin(PersistedRegPlugin),
            move |key: SessionKey| {
                let s = loader.clone();
                let ep = loader_owner.clone();
                async move {
                    let raw = match key {
                        SessionKey::ChatSender(c, u) => format!("cs:{c}:{u}"),
                        other => format!("other:{other:?}"),
                    };
                    s.claim_owner(&raw, ep.clone())
                        .await
                        .map_err(|e| e.to_string())?;
                    let h = s
                        .load(&raw, Some(ep), RegProfileV2::default)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(h.state().clone())
                }
            },
            by_chat_and_sender,
        )
        .start()
        .expect("start p1");

        // Member 1 enters "Anya" -> Confirm("Anya"); Member 2 starts `/name` -> Name.
        actors
            .try_dispatch(group_text_update(-500, 1, 1, "/name"))
            .expect("u1 /name")
            .await
            .expect("ok");
        actors
            .try_dispatch(group_text_update(-500, 2, 2, "/name"))
            .expect("u2 /name")
            .await
            .expect("ok");
        actors
            .try_dispatch(group_text_update(-500, 1, 3, "Anya"))
            .expect("u1 Anya")
            .await
            .expect("ok");

        assert_eq!(
            api.take(),
            vec![
                (-500, String::from("What is your name?")),
                (-500, String::from("What is your name?")),
                (-500, String::from("Save name Anya?")),
            ]
        );
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    } else if mode == "per_member_p2" {
        let owner = OwnerEpoch::new("proc-2", 2);
        let deps = RegBotDeps {
            api: api.clone(),
            sessions: sessions.clone(),
            owner: owner.clone(),
            key_mode: RegKeyMode::PerMember,
        };
        let loader = sessions.clone();
        let loader_owner = owner.clone();
        let actors = Registry::keyed_with_loader(
            Bot::new(deps).plugin(PersistedRegPlugin),
            move |key: SessionKey| {
                let s = loader.clone();
                let ep = loader_owner.clone();
                async move {
                    let raw = match key {
                        SessionKey::ChatSender(c, u) => format!("cs:{c}:{u}"),
                        other => format!("other:{other:?}"),
                    };
                    s.claim_owner(&raw, ep.clone())
                        .await
                        .map_err(|e| e.to_string())?;
                    let h = s
                        .load(&raw, Some(ep), RegProfileV2::default)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(h.state().clone())
                }
            },
            by_chat_and_sender,
        )
        .start()
        .expect("start p2");

        // Member 1 confirms "yes" -> Saved("Anya"); Member 2 stays at Name and finishes independently.
        actors
            .try_dispatch(group_text_update(-500, 1, 4, "yes"))
            .expect("u1 yes")
            .await
            .expect("ok");
        assert_eq!(
            actors
                .session(&SessionKey::ChatSender(-500, 1))
                .await
                .expect("u1 session"),
            Some(RegProfileV2::Saved {
                name: String::from("Anya"),
                confirmed_via: String::from("user:1"),
            })
        );
        // Member 2 is still on `Name` in SQLite before receiving any turn after restart.
        let m2_before = sessions
            .load("cs:-500:2", None, RegProfileV2::default)
            .await
            .expect("load m2");
        assert_eq!(*m2_before.state(), RegProfileV2::Name);

        actors
            .try_dispatch(group_text_update(-500, 2, 5, "Boris"))
            .expect("u2 Boris")
            .await
            .expect("ok");
        actors
            .try_dispatch(group_text_update(-500, 2, 6, "yes"))
            .expect("u2 yes")
            .await
            .expect("ok");
        assert_eq!(
            api.take(),
            vec![
                (-500, String::from("Done")),
                (-500, String::from("Save name Boris?")),
                (-500, String::from("Done")),
            ]
        );
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    } else if mode == "by_chat_p1" {
        let owner = OwnerEpoch::new("proc-1", 1);
        let deps = RegBotDeps {
            api: api.clone(),
            sessions: sessions.clone(),
            owner: owner.clone(),
            key_mode: RegKeyMode::SharedByChat,
        };
        let loader = sessions.clone();
        let loader_owner = owner.clone();
        let actors = Registry::keyed_with_loader(
            Bot::new(deps).plugin(PersistedRegPlugin),
            move |chat: i64| {
                let s = loader.clone();
                let ep = loader_owner.clone();
                async move {
                    let raw = format!("chat:{chat}");
                    s.claim_owner(&raw, ep.clone())
                        .await
                        .map_err(|e| e.to_string())?;
                    let h = s
                        .load(&raw, Some(ep), RegProfileV2::default)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(h.state().clone())
                }
            },
            by_chat,
        )
        .start()
        .expect("start by_chat p1");

        actors
            .try_dispatch(group_text_update(-600, 1, 1, "/name"))
            .expect("u1 /name")
            .await
            .expect("ok");
        actors
            .try_dispatch(group_text_update(-600, 1, 2, "Anya"))
            .expect("u1 Anya")
            .await
            .expect("ok");
        assert_eq!(
            api.take(),
            vec![
                (-600, String::from("What is your name?")),
                (-600, String::from("Save name Anya?")),
            ]
        );
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    } else if mode == "by_chat_p2" {
        let owner = OwnerEpoch::new("proc-2", 2);
        let deps = RegBotDeps {
            api: api.clone(),
            sessions: sessions.clone(),
            owner: owner.clone(),
            key_mode: RegKeyMode::SharedByChat,
        };
        let loader = sessions.clone();
        let loader_owner = owner.clone();
        let actors = Registry::keyed_with_loader(
            Bot::new(deps).plugin(PersistedRegPlugin),
            move |chat: i64| {
                let s = loader.clone();
                let ep = loader_owner.clone();
                async move {
                    let raw = format!("chat:{chat}");
                    s.claim_owner(&raw, ep.clone())
                        .await
                        .map_err(|e| e.to_string())?;
                    let h = s
                        .load(&raw, Some(ep), RegProfileV2::default)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(h.state().clone())
                }
            },
            by_chat,
        )
        .start()
        .expect("start by_chat p2");

        // Second member confirms after restart; both members read the same saved name.
        actors
            .try_dispatch(group_text_update(-600, 2, 3, "yes"))
            .expect("u2 yes")
            .await
            .expect("ok");
        actors
            .try_dispatch(group_text_update(-600, 1, 4, "/name"))
            .expect("u1 /name")
            .await
            .expect("ok");
        actors
            .try_dispatch(group_text_update(-600, 2, 5, "/name"))
            .expect("u2 /name")
            .await
            .expect("ok");
        assert_eq!(
            api.take(),
            vec![
                (-600, String::from("Done")),
                (-600, String::from("Your name is Anya")),
                (-600, String::from("Your name is Anya")),
            ]
        );
        assert_eq!(
            actors.session(&-600_i64).await.expect("shared session"),
            Some(RegProfileV2::Saved {
                name: String::from("Anya"),
                confirmed_via: String::from("user:2"),
            })
        );
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    } else {
        panic!("unknown child mode: {mode}");
    }
}
