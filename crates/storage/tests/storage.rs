//! In-memory conformance and contract tests for key-value storage, versioned sessions,
//! shared stores, deduplication leases, failure logs, and manual replay.

use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use relega_storage::conformance::verify_kv_backend;
use relega_storage::{
    BackendErrorKind, CasExpected, CasOutcome, Clock, CodecError, CorruptDataPolicy, DedupError,
    DedupScope, DynClock, DynKeyValueStore, EvictStatus, FailureLog, FailureMode, FaultSchedule,
    FaultyStore, KeyValueStore, ManualClock, ManualReplayer, MemoryStore, NamespacedStore,
    OperationLedger, OwnerEpoch, PersistPolicy, ReadFailurePolicy, ReplayOutcome, ReservationStore,
    ReserveOutcome, ScanPage, SessionCodec, SessionError, SessionScope, SharedStore, StorageError,
    StoreKey, StoredValue, Version, VersionedSessionStore, validate_table_name,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ProfileV2 {
    name: String,
    step: String,
}

#[derive(Clone, Copy, Debug, Default)]
struct ProfileCodec {
    fail_v1_migration: bool,
}

impl SessionCodec<ProfileV2> for ProfileCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, state: &ProfileV2) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|e| CodecError::Encode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: Value) -> Result<ProfileV2, CodecError> {
        match version {
            0 => {
                let name = raw
                    .get("legacy_name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CodecError::CorruptJson("missing legacy_name".into()))?;
                Ok(ProfileV2 {
                    name: name.to_owned(),
                    step: "confirm".into(),
                })
            }
            1 => {
                if self.fail_v1_migration {
                    return Err(CodecError::MigrationFailed {
                        from: 1,
                        reason: "simulated migration error".into(),
                    });
                }
                let name = raw
                    .get("user_name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CodecError::MigrationFailed {
                        from: 1,
                        reason: "missing user_name".into(),
                    })?;
                Ok(ProfileV2 {
                    name: name.to_owned(),
                    step: "saved".into(),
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

#[tokio::test]
async fn memory_passes_full_conformance_suite_and_table_validation() {
    let clock = ManualClock::new(10_000);
    let store = MemoryStore::new(clock.clone());
    verify_kv_backend(&store, &clock).await;

    assert!(validate_table_name("relega_kv_v1").is_ok());
    assert!(validate_table_name("").is_err());
    assert!(validate_table_name("123_bad").is_err());
    assert!(validate_table_name("kv; DROP TABLE x").is_err());
}

#[tokio::test]
async fn persist_policies_dirty_retry_and_eviction_honesty() {
    let clock = ManualClock::new(1_000);
    let mem = MemoryStore::new(clock.clone());
    let faulty = FaultyStore::new(mem.clone(), FaultSchedule::default());
    let sessions = VersionedSessionStore::new(
        faulty.clone(),
        SessionScope::new("demo", "web"),
        ProfileCodec::default(),
    )
    .persist_policy(PersistPolicy::PersistOnChange)
    .ttl(Some(Duration::from_secs(10)));

    let mut handle = sessions
        .load("42", None, ProfileV2::default)
        .await
        .expect("load");
    assert!(!sessions.save(&mut handle).await.expect("clean save no-op"));
    assert_eq!(sessions.raw_bytes("42").await.expect("raw"), None);

    handle.apply_change(
        ProfileV2 {
            name: "Anya".into(),
            step: "confirm".into(),
        },
        1,
    );
    faulty.set_schedule(FaultSchedule {
        fail_all: true,
        kind: Some(BackendErrorKind::Io),
        ..FaultSchedule::default()
    });
    assert!(matches!(
        sessions.save(&mut handle).await,
        Err(SessionError::Storage(_))
    ));
    assert!(handle.is_dirty());

    faulty.set_schedule(FaultSchedule::default());
    let mut ephemeral = sessions
        .load("99", None, ProfileV2::default)
        .await
        .expect("load 99");
    ephemeral.apply_change(ProfileV2::default(), 1);
    assert_eq!(ephemeral.evict(), EvictStatus::LostDirtyState);

    assert!(sessions.save(&mut handle).await.expect("retry save"));
    assert!(!handle.is_dirty());
    assert_eq!(handle.evict(), EvictStatus::Clean);

    let always = VersionedSessionStore::new(
        mem,
        SessionScope::new("demo", "web"),
        ProfileCodec::default(),
    )
    .persist_policy(PersistPolicy::PersistAlways)
    .ttl(Some(Duration::from_secs(10)));
    let mut refreshed = always
        .load("42", None, ProfileV2::default)
        .await
        .expect("reload");
    clock.advance(Duration::from_secs(8));
    assert!(always.save(&mut refreshed).await.expect("refresh ttl"));
    clock.advance(Duration::from_secs(8));
    let still_alive = always
        .load("42", None, ProfileV2::default)
        .await
        .expect("still alive");
    assert_eq!(still_alive.state().name, "Anya");
}

#[tokio::test]
async fn read_failure_policies_channel_isolation_and_corrupt_quarantine() {
    let mem = MemoryStore::new(ManualClock::new(1_000));
    let faulty = FaultyStore::new(mem.clone(), FaultSchedule::default());
    let scope_web = SessionScope::new("reg", "web");
    let scope_tg = SessionScope::new("reg", "telegram");

    let web_store =
        VersionedSessionStore::new(mem.clone(), scope_web.clone(), ProfileCodec::default());
    let tg_store = VersionedSessionStore::new(mem, scope_tg, ProfileCodec::default());
    let mut tg_h = tg_store
        .load("7", None, ProfileV2::default)
        .await
        .expect("tg");
    tg_h.apply_change(
        ProfileV2 {
            name: "TgUser".into(),
            step: "saved".into(),
        },
        1,
    );
    tg_store.save(&mut tg_h).await.expect("save tg");
    assert_eq!(
        web_store
            .load("7", None, ProfileV2::default)
            .await
            .expect("web")
            .state()
            .name,
        ""
    );

    faulty.set_schedule(FaultSchedule {
        fail_all: true,
        kind: Some(BackendErrorKind::Unavailable),
        ..FaultSchedule::default()
    });
    let fail_update =
        VersionedSessionStore::new(faulty.clone(), scope_web.clone(), ProfileCodec::default())
            .read_failure_policy(ReadFailurePolicy::FailUpdate);
    assert!(matches!(
        fail_update.load("7", None, ProfileV2::default).await,
        Err(SessionError::Storage(_))
    ));

    let read_only =
        VersionedSessionStore::new(faulty.clone(), scope_web.clone(), ProfileCodec::default())
            .read_failure_policy(ReadFailurePolicy::ReadOnly);
    let mut ro = read_only
        .load("7", None, ProfileV2::default)
        .await
        .expect("ro");
    assert!(ro.is_read_only());
    ro.apply_change(ProfileV2::default(), 1);
    assert_eq!(read_only.save(&mut ro).await, Err(SessionError::ReadOnly));

    let use_default =
        VersionedSessionStore::new(faulty.clone(), scope_web, ProfileCodec::default())
            .read_failure_policy(ReadFailurePolicy::UseDefault);
    assert!(
        !use_default
            .load("7", None, ProfileV2::default)
            .await
            .expect("use default")
            .is_read_only()
    );

    faulty.set_schedule(FaultSchedule::default());
    web_store
        .seed_raw("corrupt", b"{not-json")
        .await
        .expect("seed corrupt");
    let err = web_store
        .load("corrupt", None, ProfileV2::default)
        .await
        .expect_err("quarantined");
    assert!(matches!(
        err,
        SessionError::Codec {
            source: CodecError::CorruptJson(_),
            raw_payload: Some(ref raw),
        } if raw == b"{not-json"
    ));
    assert_eq!(
        web_store.raw_bytes("corrupt").await.expect("raw preserved"),
        Some(b"{not-json".to_vec())
    );

    let resettable = web_store.corrupt_data_policy(CorruptDataPolicy::ResetToDefault);
    let mut reset_h = resettable
        .load("corrupt", None, ProfileV2::default)
        .await
        .expect("reset load");
    assert!(resettable.save(&mut reset_h).await.expect("reset save"));
}

#[tokio::test]
async fn versioned_migrations_preserve_raw_bytes_on_failure_and_reject_future() {
    let mem = MemoryStore::new(ManualClock::new(1_000));
    let scope = SessionScope::new("reg", "web");
    let web_store = VersionedSessionStore::new(mem.clone(), scope.clone(), ProfileCodec::default());

    web_store
        .seed_raw("v0_user", br#"{"legacy_name":"Oleg"}"#)
        .await
        .expect("seed v0");
    let mut h0 = web_store
        .load("v0_user", None, ProfileV2::default)
        .await
        .expect("load v0");
    assert_eq!(h0.state().name, "Oleg");
    assert!(web_store.save(&mut h0).await.expect("upgrade v0->v2"));

    let v1_raw = serde_json::to_vec(&json!({"v": 1, "d": {"user_name": "Anya"}})).expect("v1");
    web_store
        .seed_raw("v1_user", &v1_raw)
        .await
        .expect("seed v1");
    let failing_codec = VersionedSessionStore::new(
        mem,
        scope,
        ProfileCodec {
            fail_v1_migration: true,
        },
    );
    assert!(matches!(
        failing_codec
            .load("v1_user", None, ProfileV2::default)
            .await,
        Err(SessionError::Codec {
            source: CodecError::MigrationFailed { from: 1, .. },
            ..
        })
    ));
    assert_eq!(
        web_store.raw_bytes("v1_user").await.expect("intact"),
        Some(v1_raw)
    );

    let mut h1 = web_store
        .load("v1_user", None, ProfileV2::default)
        .await
        .expect("migrate v1->v2");
    assert_eq!(h1.state().name, "Anya");
    assert!(web_store.save(&mut h1).await.expect("persist v2"));
    assert_eq!(
        web_store
            .load("v1_user", None, ProfileV2::default)
            .await
            .expect("reread v2")
            .state()
            .name,
        "Anya"
    );

    let future_raw = serde_json::to_vec(&json!({"v": 99, "d": {}})).expect("v99");
    web_store
        .seed_raw("v99_user", &future_raw)
        .await
        .expect("seed v99");
    assert!(matches!(
        web_store.load("v99_user", None, ProfileV2::default).await,
        Err(SessionError::Codec {
            source: CodecError::UnsupportedFutureVersion {
                found: 99,
                max_supported: 2
            },
            ..
        })
    ));
}

#[tokio::test]
async fn shared_store_concurrent_200_and_backend_errors_do_not_loop() {
    let mem = MemoryStore::new(ManualClock::new(1_000));
    let shared = SharedStore::new(mem.clone());

    let s1 = shared.clone();
    let s2 = shared.clone();
    let t1 = tokio::spawn(async move {
        for _ in 0..100 {
            s1.update::<u64>(&StoreKey::Chat(10), None, |n| n + 1)
                .await
                .expect("inc 1");
        }
    });
    let t2 = tokio::spawn(async move {
        for _ in 0..100 {
            s2.update::<u64>(&StoreKey::Chat(10), None, |n| n + 1)
                .await
                .expect("inc 2");
        }
    });
    t1.await.expect("join 1");
    t2.await.expect("join 2");
    assert_eq!(
        shared
            .get_or_default::<u64>(&StoreKey::Chat(10))
            .await
            .expect("total"),
        200
    );

    shared
        .set(&StoreKey::User(1), &5_u32, None)
        .await
        .expect("user");
    shared
        .set(&StoreKey::Global("flag".into()), &true, None)
        .await
        .expect("global");
    shared
        .set(&StoreKey::Custom("k".into()), &"v", None)
        .await
        .expect("custom");
    assert!(shared.delete(&StoreKey::User(1)).await.expect("del"));
    assert_eq!(
        shared
            .get_or_default::<u32>(&StoreKey::User(1))
            .await
            .expect("def"),
        0
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let faulty = FaultyStore::new(
        mem,
        FaultSchedule {
            fail_cas_on: Some(1),
            kind: Some(BackendErrorKind::Io),
            ..FaultSchedule::default()
        },
    );
    let c = Arc::clone(&calls);
    let err = SharedStore::new(faulty)
        .update::<u64>(&StoreKey::Global("io".into()), None, move |n| {
            c.fetch_add(1, Ordering::SeqCst);
            n + 1
        })
        .await
        .expect_err("io fails immediately");
    assert!(matches!(err, SessionError::Storage(_)));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn owner_epoch_fencing_blocks_stale_writer_before_and_after_new_owner_write() {
    let mem = MemoryStore::new(ManualClock::new(1_000));
    let sessions = VersionedSessionStore::new(
        mem,
        SessionScope::new("fenced", "web"),
        ProfileCodec::default(),
    );
    let epoch_a = OwnerEpoch::new("node-a", 1);
    let epoch_b = OwnerEpoch::new("node-b", 2);
    sessions
        .claim_owner("room-1", epoch_a.clone())
        .await
        .expect("claim A");

    let mut handle_a = sessions
        .load("room-1", Some(epoch_a), ProfileV2::default)
        .await
        .expect("load A");
    handle_a.apply_change(
        ProfileV2 {
            name: "FromA".into(),
            step: "confirm".into(),
        },
        1,
    );

    // Pause A, grant epoch 2 to B, resume A BEFORE B writes (matching data revision 0).
    sessions
        .claim_owner("room-1", epoch_b.clone())
        .await
        .expect("claim B");
    assert_eq!(
        sessions.save(&mut handle_a).await,
        Err(SessionError::StaleOwnerEpoch)
    );

    let mut handle_b = sessions
        .load("room-1", Some(epoch_b), ProfileV2::default)
        .await
        .expect("load B");
    handle_b.apply_change(
        ProfileV2 {
            name: "FromB".into(),
            step: "saved".into(),
        },
        1,
    );
    assert!(sessions.save(&mut handle_b).await.expect("save B"));
    assert_eq!(
        sessions.save(&mut handle_a).await,
        Err(SessionError::StaleOwnerEpoch)
    );
}

#[tokio::test]
async fn atomic_reservations_conflict_completion_ttl_and_release() {
    let clock = ManualClock::new(5_000);
    let mem = MemoryStore::new(clock.clone());
    let reservations = ReservationStore::new(mem, clock.clone());
    let web_scope = DedupScope::Web {
        conversation_id: "lobby".into(),
        producer_id: "alice".into(),
        event_id: 42,
    };

    let ReserveOutcome::Acquired(tok_a) = reservations
        .reserve(
            web_scope.clone(),
            b"payload-1",
            "worker-a",
            Duration::from_secs(5),
            FailureMode::FailClosed,
        )
        .await
        .expect("reserve a")
    else {
        panic!("expected acquired");
    };
    assert_eq!(
        reservations
            .reserve(
                web_scope.clone(),
                b"payload-1",
                "worker-b",
                Duration::from_secs(5),
                FailureMode::FailClosed,
            )
            .await
            .expect("second sees in progress"),
        ReserveOutcome::InProgress {
            owner: "worker-a".into(),
            lease_epoch: 1,
        }
    );
    assert_eq!(
        reservations
            .reserve(
                web_scope.clone(),
                b"payload-mutated",
                "worker-a",
                Duration::from_secs(5),
                FailureMode::FailClosed,
            )
            .await
            .expect("conflict"),
        ReserveOutcome::Conflict
    );

    reservations
        .complete(&tok_a, Some(b"ok".to_vec()), Some(Duration::from_secs(10)))
        .await
        .expect("complete a");
    assert_eq!(
        reservations
            .reserve(
                web_scope.clone(),
                b"payload-1",
                "worker-c",
                Duration::from_secs(5),
                FailureMode::FailClosed,
            )
            .await
            .expect("completed dup"),
        ReserveOutcome::Completed {
            result: Some(b"ok".to_vec())
        }
    );
    assert!(
        reservations
            .delete_ticket(&web_scope)
            .await
            .expect("delete")
    );
    let ReserveOutcome::Acquired(tok_rel) = reservations
        .reserve(
            web_scope,
            b"payload-1",
            "worker-c",
            Duration::from_secs(5),
            FailureMode::FailClosed,
        )
        .await
        .expect("re-acquire")
    else {
        panic!("expected re-acquire");
    };
    reservations.release(&tok_rel).await.expect("release");
}

#[tokio::test]
async fn lease_takeover_fencing_and_outage_modes() {
    let clock = ManualClock::new(5_000);
    let mem = MemoryStore::new(clock.clone());
    let reservations = ReservationStore::new(mem.clone(), clock.clone());
    let scope = DedupScope::Entity {
        namespace: 1,
        entity_id: "room-7".into(),
        command_id: 9,
    };

    let ReserveOutcome::Acquired(tok_a) = reservations
        .reserve(
            scope.clone(),
            b"cmd",
            "worker-a",
            Duration::from_secs(5),
            FailureMode::FailClosed,
        )
        .await
        .expect("reserve a")
    else {
        panic!("expected acquired");
    };
    clock.advance(Duration::from_secs(4));
    reservations
        .renew_lease(&tok_a, Duration::from_secs(5))
        .await
        .expect("renew");
    clock.advance(Duration::from_secs(10));

    let ReserveOutcome::Acquired(tok_b) = reservations
        .reserve(
            scope.clone(),
            b"cmd",
            "worker-b",
            Duration::from_secs(5),
            FailureMode::FailClosed,
        )
        .await
        .expect("takeover b")
    else {
        panic!("expected takeover");
    };
    assert_eq!(tok_b.lease_epoch, 2);
    assert_eq!(
        reservations
            .complete(&tok_a, Some(b"stale".to_vec()), None)
            .await,
        Err(DedupError::StaleLease)
    );
    assert_eq!(
        reservations.release(&tok_a).await,
        Err(DedupError::StaleLease)
    );

    let faulty = FaultyStore::new(
        mem,
        FaultSchedule {
            fail_all: true,
            kind: Some(BackendErrorKind::Unavailable),
            ..FaultSchedule::default()
        },
    );
    let faulty_res = ReservationStore::new(faulty, clock);
    assert!(matches!(
        faulty_res
            .reserve(
                scope.clone(),
                b"x",
                "w",
                Duration::from_secs(5),
                FailureMode::FailClosed,
            )
            .await,
        Err(DedupError::Storage(_))
    ));
    assert_eq!(
        faulty_res
            .reserve(
                scope,
                b"x",
                "w",
                Duration::from_secs(5),
                FailureMode::FailOpenBestEffort,
            )
            .await
            .expect("fail open"),
        ReserveOutcome::FailedOpenBestEffort
    );
}

#[tokio::test]
async fn failure_log_manual_replay_and_operation_key() {
    let clock = ManualClock::new(5_000);
    let mem = MemoryStore::new(clock.clone());
    let log = FailureLog::new(mem.clone(), clock.clone());

    log.record(1, "ev:1", br#"{"ok":true}"#.to_vec(), "timeout", None)
        .await
        .expect("rec 1");
    let updated = log
        .record(1, "ev:1", br#"{"ok":true}"#.to_vec(), "timeout-2", None)
        .await
        .expect("update 1");
    assert_eq!(updated.attempts, 2);
    log.record(2, "ev:2", br#"{"fail":true}"#.to_vec(), "downstream", None)
        .await
        .expect("rec 2");
    log.record(3, "ev:3", b"not-json".to_vec(), "corrupt", None)
        .await
        .expect("rec 3");
    log.record(4, "ev:4", br#"{"admin":true}"#.to_vec(), "timeout", None)
        .await
        .expect("rec 4");

    let faulty = FaultyStore::new(
        mem.clone(),
        FaultSchedule {
            fail_all: true,
            kind: Some(BackendErrorKind::Io),
            ..FaultSchedule::default()
        },
    );
    assert!(
        FailureLog::new(faulty, clock)
            .record(99, "ev:99", vec![], "err", None)
            .await
            .is_err()
    );

    let report = ManualReplayer::replay_all(
        &log,
        2,
        |rec| rec.id != 4,
        |rec| {
            let payload = rec.raw_payload.clone();
            async move {
                let Ok(val) = serde_json::from_slice::<Value>(&payload) else {
                    return ReplayOutcome::Unreadable("bad json".into());
                };
                if val.get("ok").and_then(Value::as_bool) == Some(true) {
                    ReplayOutcome::Succeeded
                } else {
                    ReplayOutcome::Failed("still failing".into())
                }
            }
        },
    )
    .await
    .expect("replay report");
    assert_eq!(report.succeeded, vec![1]);
    assert_eq!(report.failed, vec![(2, "still failing".into())]);
    assert_eq!(report.unreadable, vec![(3, "bad json".into())]);
    assert_eq!(report.unauthorized, vec![4]);
    assert!(log.get(1).await.expect("1 deleted").is_none());
    assert!(log.get(2).await.expect("2 kept").is_some());
    assert!(log.get(3).await.expect("3 kept").is_some());
    assert!(log.get(4).await.expect("4 kept").is_some());

    let ledger = OperationLedger::new(mem);
    let (res1, dup1) = ledger
        .commit_once("booking:chat-7:cmd-99", b"reservation-42")
        .await
        .expect("first commit");
    let (res2, dup2) = ledger
        .commit_once("booking:chat-7:cmd-99", b"reservation-999")
        .await
        .expect("replay commit");
    assert!(!dup1 && dup2);
    assert_eq!(res1, b"reservation-42");
    assert_eq!(res2, b"reservation-42");
}

#[derive(Clone)]
struct OpaqueCursorStore;

impl KeyValueStore for OpaqueCursorStore {
    fn get(&self, _key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> {
        ready(Ok(None))
    }

    fn get_versioned(
        &self,
        _key: &str,
    ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> {
        ready(Ok(None))
    }

    fn set(
        &self,
        _key: &str,
        _value: &[u8],
        _ttl: Option<Duration>,
    ) -> impl Future<Output = Result<Version, StorageError>> {
        ready(Ok(Version(1)))
    }

    fn delete(&self, _key: &str) -> impl Future<Output = Result<bool, StorageError>> {
        ready(Ok(false))
    }

    fn compare_and_delete(
        &self,
        _key: &str,
        _expected: Version,
    ) -> impl Future<Output = Result<bool, StorageError>> {
        ready(Ok(false))
    }

    fn compare_and_set(
        &self,
        _key: &str,
        _expected: CasExpected,
        _next: &[u8],
        _ttl: Option<Duration>,
    ) -> impl Future<Output = Result<CasOutcome, StorageError>> {
        ready(Ok(CasOutcome::Applied(Version(1))))
    }

    fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        _limit: usize,
    ) -> impl Future<Output = Result<ScanPage, StorageError>> {
        ready(match cursor {
            None => Ok(ScanPage {
                entries: Vec::new(),
                next_cursor: Some(String::from("128")),
            }),
            Some("128") => Ok(ScanPage {
                entries: vec![(format!("{prefix}42"), b"alice".to_vec())],
                next_cursor: None,
            }),
            Some(other) => panic!("NamespacedStore mutated opaque cursor: {other}"),
        })
    }
}

#[tokio::test]
async fn namespaced_store_preserves_opaque_backend_cursors_across_empty_pages() {
    let ns = NamespacedStore::new(OpaqueCursorStore, "bot:1").expect("ns");
    let entries = ns.scan_all("user:", 10).await.expect("scan_all");
    assert_eq!(entries, vec![(String::from("user:42"), b"alice".to_vec())]);
}

#[tokio::test]
async fn dyn_kv_store_passes_full_kv_conformance_and_dyn_clock_tracks_advances() {
    let clock = ManualClock::new(10_000);
    let dyn_clock = DynClock::new(clock.clone());
    assert_eq!(dyn_clock.now_ms(), 10_000);
    clock.advance(Duration::from_millis(500));
    assert_eq!(dyn_clock.now_ms(), 10_500);
    let dyn_clock_rewrapped = DynClock::new(dyn_clock);
    assert_eq!(dyn_clock_rewrapped.now_ms(), 10_500);

    let store = DynKeyValueStore::new(MemoryStore::new(clock.clone()));
    verify_kv_backend(&store, &clock).await;

    // Re-wrapping an already-erased DynKeyValueStore preserves shared state.
    let rewrapped = DynKeyValueStore::new(store.clone());
    let _ = rewrapped.set("k", b"v", None).await.expect("set");
    assert_eq!(store.get("k").await.expect("get"), Some(b"v".to_vec()));
}
