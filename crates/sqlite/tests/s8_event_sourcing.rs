//! Real file-backed SQLite verification for `S8` optional event sourcing and
//! crash-safe compaction (`AC-S8.1`..`AC-S8.4`), including two-connection Tx2
//! `complete_turn_guarded` stream-revision CAS races, 1,000-event replay vs verified
//! checkpoints, v1->v2 fact & snapshot migration, unknown schemas, strict `HistoryGap`,
//! corrupt snapshot fallback/fail-closed, real OS child-process `abort()` crash matrix
//! with explicit per-phase DB invariants and live operational state survival, `BlockActive`
//! & `audit_retain_from` retention guards, full `resync_subscription` catch-up, and
//! `prune_completed_receipts` + `confirm_source_offset` + outbox independence.

use std::env;
use std::num::ParseIntError;
use std::path::Path;
use std::process::Command;
use std::str::from_utf8;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::domain::Aggregate;
use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_sqlite::{CrashPoint, SqliteDurableHost};
use relega_storage::{
    AdmitOutcome, AdmitRequest, CheckpointState, DurableEffectId, DurableError, EffectStatus,
    EventSourcedReplayEngine, EventSourcingError, FactCodec, FactSpec, ManualClock, OutboxSpec,
    RetentionPolicy, ScheduleSpec, SnapshotCodec, StreamRevisionGuard, SubscriberRetentionMode,
    SubscriptionPoll, TurnCommit, TurnCommitKind, VerifiedCheckpoint, address_stream_id,
    replay_aggregate,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tempfile::tempdir;
use tokio::join;
use tokio::task::spawn_blocking;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct LedgerState {
    balance: i64,
    events_seen: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LedgerFact {
    delta: i64,
}

#[derive(Clone, Debug)]
struct LedgerAgg {
    state: LedgerState,
    decide_count: Arc<AtomicUsize>,
    evolve_count: Arc<AtomicUsize>,
}

impl LedgerAgg {
    fn new(decide_count: Arc<AtomicUsize>, evolve_count: Arc<AtomicUsize>) -> Self {
        Self {
            state: LedgerState::default(),
            decide_count,
            evolve_count,
        }
    }
}

impl Aggregate for LedgerAgg {
    type Command = i64;
    type Event = LedgerFact;
    type Rejection = &'static str;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        self.decide_count.fetch_add(1, Ordering::SeqCst);
        if *command == 0 {
            Err("zero")
        } else {
            Ok(LedgerFact { delta: *command })
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        self.evolve_count.fetch_add(1, Ordering::SeqCst);
        Self {
            state: LedgerState {
                balance: self.state.balance + event.delta,
                events_seen: self.state.events_seen + 1,
            },
            decide_count: Arc::clone(&self.decide_count),
            evolve_count: Arc::clone(&self.evolve_count),
        }
    }
}

struct LedgerFactCodec;

impl FactCodec<LedgerFact> for LedgerFactCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, event: &LedgerFact) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(event).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<LedgerFact, EventSourcingError> {
        match version {
            1 => {
                // Legacy v1 stored raw decimal integer ASCII bytes.
                let text = from_utf8(raw).map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                let delta: i64 = text
                    .parse()
                    .map_err(|e: ParseIntError| EventSourcingError::Decode(e.to_string()))?;
                Ok(LedgerFact { delta })
            }
            2 => serde_json::from_slice(raw).map_err(|e| EventSourcingError::Decode(e.to_string())),
            other => Err(EventSourcingError::UnknownFactSchema(other)),
        }
    }
}

struct LedgerSnapCodec {
    decide_count: Arc<AtomicUsize>,
    evolve_count: Arc<AtomicUsize>,
}

impl SnapshotCodec<LedgerAgg> for LedgerSnapCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, state: &LedgerAgg) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(&state.state).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<LedgerAgg, EventSourcingError> {
        match version {
            1 => {
                #[derive(Deserialize)]
                struct V1 {
                    balance: i64,
                }
                let v1: V1 = serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                Ok(LedgerAgg {
                    state: LedgerState {
                        balance: v1.balance,
                        events_seen: 500,
                    },
                    decide_count: Arc::clone(&self.decide_count),
                    evolve_count: Arc::clone(&self.evolve_count),
                })
            }
            2 => {
                let state: LedgerState = serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                Ok(LedgerAgg {
                    state,
                    decide_count: Arc::clone(&self.decide_count),
                    evolve_count: Arc::clone(&self.evolve_count),
                })
            }
            other => Err(EventSourcingError::UnknownSnapshotSchema(other)),
        }
    }
}

struct FailingDecodeLedgerSnapCodec;

impl SnapshotCodec<LedgerAgg> for FailingDecodeLedgerSnapCodec {
    const CURRENT_VERSION: u32 = 88;

    fn encode(&self, state: &LedgerAgg) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(&state.state).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(&self, version: u32, _raw: &[u8]) -> Result<LedgerAgg, EventSourcingError> {
        Err(EventSourcingError::UnknownSnapshotSchema(version))
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies AC-S8.1 atomic Tx2 stream CAS, mismatched guard rejection, retry idempotence before/after compaction, rejection non-advance, and two-connection Tx2 race"
)]
#[tokio::test]
async fn ac_s8_1_atomic_stream_revision_cas_retry_rejection_and_two_writers() {
    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("s8_1.sqlite");
    let clock = ManualClock::new(1_000);
    let host_a = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open a");
    let host_b = SqliteDurableHost::open_with_clock(&db, clock).expect("open b");
    let addr = "acct:1";
    let stream_id = address_stream_id(addr);

    host_a.claim_owner(addr, "owner-a", 1).expect("claim");

    // 1. Atomic Tx2 commit with expected stream revision 0 -> 1.
    let req1 = AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("cmd-1"),
        codec: String::from("json"),
        payload: b"deposit:10".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let AdmitOutcome::Accepted { seq: seq1, .. } = host_a.admit(&req1).expect("admit 1") else {
        panic!("expected accepted");
    };

    // Reject a fact whose stream_id disagrees with StreamRevisionGuard.stream_id!
    let mismatch = host_a
        .complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq1,
                expected_revision: 0,
                owner_id: String::from("owner-a"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: String::from("es:other-stream"),
                        schema_version: 2,
                        payload: br#"{"delta":10}"#.to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_id, 0)),
        )
        .expect_err("mismatched fact stream_id must be rejected");
    assert!(matches!(mismatch, DurableError::InvalidArgument(_)));
    assert_eq!(host_a.stream_revision(&stream_id).expect("rev 0"), 0);

    let st1 = host_a
        .complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq1,
                expected_revision: 0,
                owner_id: String::from("owner-a"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(b"ok-1".to_vec()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 2,
                        payload: br#"{"delta":10}"#.to_vec(),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_id, 0)),
        )
        .expect("commit 1");
    assert_eq!(st1, AckStatus::Committed { seq: 1 });
    assert_eq!(host_a.stream_revision(&stream_id).expect("rev"), 1);

    // 2. Retrying cmd-1 BEFORE compaction returns Duplicate and NEVER appends a second fact.
    let dup = host_a.admit(&req1).expect("dup admit");
    assert_eq!(
        dup,
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            cached_outcome: Some(b"ok-1".to_vec()),
        }
    );
    assert_eq!(host_a.stream_revision(&stream_id).expect("rev"), 1);

    // 3. Rejection advances inbox cursor without advancing stream revision.
    let req2 = AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("cmd-2-reject"),
        codec: String::from("json"),
        payload: b"deposit:0".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let AdmitOutcome::Accepted { seq: seq2, .. } = host_a.admit(&req2).expect("admit 2") else {
        panic!("expected accepted");
    };
    let st2 = host_a
        .complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq2,
                expected_revision: 1,
                owner_id: String::from("owner-a"),
                owner_epoch: 1,
                kind: TurnCommitKind::Reject {
                    cached_rejection: b"zero".to_vec(),
                },
                receipt_ttl: Some(Duration::from_secs(600)),
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_id, 1)),
        )
        .expect("reject 2");
    assert_eq!(st2, AckStatus::Rejected { seq: 2 });
    assert_eq!(
        host_a
            .actor(addr)
            .expect("actor")
            .expect("exists")
            .completed_seq,
        2
    );
    assert_eq!(host_a.stream_revision(&stream_id).expect("rev"), 1);
    assert_eq!(
        host_a.admit(&req2).expect("dup reject"),
        AdmitOutcome::Duplicate {
            seq: 2,
            status: AckStatus::Rejected { seq: 2 },
            cached_outcome: Some(b"zero".to_vec()),
        }
    );

    // 4. Two independent SQLite connections race concurrently via `complete_turn_guarded` (Tx2)
    //    for the exact same stream revision `1` on `stream_id`!
    let addr_b = "acct:1-peer";
    host_b.claim_owner(addr_b, "owner-b", 1).expect("claim b");
    let req3_a = AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("cmd-3a"),
        codec: String::from("json"),
        payload: b"deposit:5".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let req3_b = AdmitRequest {
        address: addr_b.to_owned(),
        receipt_key: String::from("cmd-3b"),
        codec: String::from("json"),
        payload: b"deposit:7".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let AdmitOutcome::Accepted { seq: seq3_a, .. } = host_a.admit(&req3_a).expect("admit 3a")
    else {
        panic!("expected 3a");
    };
    let AdmitOutcome::Accepted { seq: seq3_b, .. } = host_b.admit(&req3_b).expect("admit 3b")
    else {
        panic!("expected 3b");
    };

    let commit_a = TurnCommit {
        address: addr.to_owned(),
        expected_seq: seq3_a,
        expected_revision: 1,
        owner_id: String::from("owner-a"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 2,
            next_snapshot: Vec::new(),
            cached_reply: Some(b"ok-3a".to_vec()),
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: stream_id.clone(),
                schema_version: 2,
                payload: br#"{"delta":5}"#.to_vec(),
            }],
            effects: Vec::new(),
        },
        receipt_ttl: Some(Duration::from_secs(600)),
    };
    let commit_b = TurnCommit {
        address: addr_b.to_owned(),
        expected_seq: seq3_b,
        expected_revision: 0,
        owner_id: String::from("owner-b"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 2,
            next_snapshot: Vec::new(),
            cached_reply: Some(b"ok-3b".to_vec()),
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: stream_id.clone(),
                schema_version: 2,
                payload: br#"{"delta":7}"#.to_vec(),
            }],
            effects: Vec::new(),
        },
        receipt_ttl: Some(Duration::from_secs(600)),
    };

    let (outcome_a, outcome_b) = join!(
        spawn_blocking({
            let h = host_a.clone();
            let s = stream_id.clone();
            move || h.complete_turn_guarded(commit_a, &[], Some(&StreamRevisionGuard::new(s, 1)))
        }),
        spawn_blocking({
            let h = host_b.clone();
            let s = stream_id.clone();
            move || h.complete_turn_guarded(commit_b, &[], Some(&StreamRevisionGuard::new(s, 1)))
        })
    );
    let r_a = outcome_a.expect("join a");
    let r_b = outcome_b.expect("join b");
    let wins = usize::from(matches!(r_a, Ok(AckStatus::Committed { .. })))
        + usize::from(matches!(r_b, Ok(AckStatus::Committed { .. })));
    let conflicts = usize::from(matches!(
        r_a,
        Err(DurableError::StreamRevisionConflict {
            expected: 1,
            actual: 2
        })
    )) + usize::from(matches!(
        r_b,
        Err(DurableError::StreamRevisionConflict {
            expected: 1,
            actual: 2
        })
    ));
    assert_eq!(wins, 1, "strictly one Tx2 writer may win stream revision 1");
    assert_eq!(conflicts, 1, "loser must receive StreamRevisionConflict");
    assert_eq!(host_a.stream_revision(&stream_id).expect("rev"), 2);

    // 5. Compact past pos 1, then retry cmd-1 AFTER compaction -> still Duplicate, rev stays 2!
    let staged = host_a
        .install_staging_checkpoint(
            &stream_id,
            2,
            2,
            br#"{"balance":15,"events_seen":2}"#.to_vec(),
        )
        .expect("stage");
    host_a
        .verify_and_promote_checkpoint(&stream_id, staged.generation, |_, _| Ok(()))
        .expect("promote");
    let pruned = host_a
        .prune_stream_with_policy(
            &stream_id,
            3,
            RetentionPolicy {
                audit_retain_from: None,
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 10,
            },
        )
        .expect("prune");
    assert_eq!(pruned.pruned_events, 2);
    assert_eq!(
        host_a.admit(&req1).expect("retry cmd-1 after compaction"),
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            cached_outcome: Some(b"ok-1".to_vec()),
        }
    );
    assert_eq!(host_a.stream_revision(&stream_id).expect("rev still 2"), 2);
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies AC-S8.2 full replay vs 1,000-event checkpoint, v1->v2 fact & snapshot migration, zero side effects during replay, unknown schemas, strict HistoryGap, corrupt fallback/fail-closed, and compact_verified"
)]
#[tokio::test]
async fn ac_s8_2_full_replay_vs_checkpoint_1000_migration_unknown_gap_and_corrupt_fallback() {
    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("s8_2.sqlite");
    let host = SqliteDurableHost::open_with_clock(&db, ManualClock::new(5_000)).expect("open");
    let addr = "acct:1000";
    let stream_id = address_stream_id(addr);
    host.claim_owner(addr, "owner-1000", 1).expect("claim");

    let decide_count = Arc::new(AtomicUsize::new(0));
    let evolve_count = Arc::new(AtomicUsize::new(0));
    let mut expected = LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count));
    let mut balance_at_500 = 0_i64;

    // Commit 1,000 facts via fenced Tx2 (`complete_turn_guarded`) in 20 turns x 50 facts
    // (first 10 facts in legacy v1 ASCII format, rest in v2 JSON).
    let mut stream_rev = 0_u64;
    let mut actor_rev = 0_u64;
    for chunk in 0_u64..20 {
        let mut facts = Vec::with_capacity(50);
        for offset in 1_u64..=50 {
            let i = chunk * 50 + offset;
            let delta = if i % 7 == 0 { -2 } else { 3 };
            expected = expected.evolve(&LedgerFact { delta });
            if i == 500 {
                balance_at_500 = expected.state.balance;
            }
            let (schema_version, payload) = if i <= 10 {
                (1_u32, delta.to_string().into_bytes())
            } else {
                (
                    2_u32,
                    LedgerFactCodec.encode(&LedgerFact { delta }).expect("enc"),
                )
            };
            facts.push(FactSpec {
                stream_id: stream_id.clone(),
                schema_version,
                payload,
            });
        }
        let req = AdmitRequest {
            address: addr.to_owned(),
            receipt_key: format!("chunk:{chunk}"),
            codec: String::from("json"),
            payload: format!("chunk-{chunk}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        };
        let AdmitOutcome::Accepted { seq, .. } = host.admit(&req).expect("admit chunk") else {
            panic!("accepted");
        };
        let effects = if chunk == 0 {
            vec![OutboxSpec {
                target: String::from("audit-sink"),
                payload: b"init".to_vec(),
                idempotent: true,
            }]
        } else {
            Vec::new()
        };
        let guard = StreamRevisionGuard::new(&stream_id, stream_rev);
        host.complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: actor_rev,
                owner_id: String::from("owner-1000"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts,
                    effects,
                },
                receipt_ttl: None,
            },
            &[],
            Some(&guard),
        )
        .expect("commit chunk");
        stream_rev += 50;
        actor_rev += 1;
    }
    assert_eq!(host.stream_revision(&stream_id).expect("rev 1000"), 1_000);

    let snap_codec = LedgerSnapCodec {
        decide_count: Arc::clone(&decide_count),
        evolve_count: Arc::clone(&evolve_count),
    };

    // 1. Snapshot schema v1 -> v2 migration: install & promote a v1 checkpoint at rev 500
    //    and verify EventSourcedReplayEngine::replay migrates v1 snapshot + replays 501..=1000!
    let v1_cp = host
        .install_staging_checkpoint(
            &stream_id,
            500,
            1,
            format!(r#"{{"balance":{balance_at_500}}}"#).into_bytes(),
        )
        .expect("stage v1 cp");
    host.verify_and_promote_checkpoint(&stream_id, v1_cp.generation, |v, b| {
        snap_codec
            .decode_version(v, b)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .expect("promote v1 cp");

    decide_count.store(0, Ordering::SeqCst);
    evolve_count.store(0, Ordering::SeqCst);
    let migrated_replay = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &LedgerFactCodec,
        &snap_codec,
    )
    .await
    .expect("v1 snapshot replay");
    assert_eq!(decide_count.load(Ordering::SeqCst), 0);
    assert_eq!(migrated_replay.used_checkpoint_pos, Some(500));
    assert_eq!(migrated_replay.replayed_events, 500);
    assert_eq!(migrated_replay.state.state, expected.state);

    // 2. Install verified v2 checkpoint #1 at rev 1,000, then append 12 suffix events via Tx2 (1001..=1012).
    let cp1 = host
        .install_staging_checkpoint(
            &stream_id,
            1_000,
            2,
            snap_codec.encode(&expected).expect("enc cp1"),
        )
        .expect("stage cp1");
    host.verify_and_promote_checkpoint(&stream_id, cp1.generation, |v, b| {
        snap_codec
            .decode_version(v, b)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .expect("promote cp1");

    let mut suffix_specs = Vec::new();
    for i in 1_001_u64..=1_012 {
        let delta = i64::try_from(i % 5).expect("mod") + 1;
        expected = expected.evolve(&LedgerFact { delta });
        suffix_specs.push(FactSpec {
            stream_id: stream_id.clone(),
            schema_version: 2,
            payload: LedgerFactCodec.encode(&LedgerFact { delta }).expect("enc"),
        });
    }
    let suffix_request = AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("suffix-batch"),
        codec: String::from("json"),
        payload: b"suffix".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 64,
    };
    let AdmitOutcome::Accepted {
        seq: suffix_seq, ..
    } = host.admit(&suffix_request).expect("admit suffix")
    else {
        panic!("accepted");
    };
    host.complete_turn_guarded(
        TurnCommit {
            address: addr.to_owned(),
            expected_seq: suffix_seq,
            expected_revision: actor_rev,
            owner_id: String::from("owner-1000"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 2,
                next_snapshot: Vec::new(),
                cached_reply: None,
                operation_key: None,
                facts: suffix_specs,
                effects: Vec::new(),
            },
            receipt_ttl: None,
        },
        &[],
        Some(&StreamRevisionGuard::new(&stream_id, 1_000)),
    )
    .expect("commit suffix");
    assert_eq!(host.stream_revision(&stream_id).expect("rev 1012"), 1_012);

    // 3. Seed active timers/schedules, outbox entries, and subscriptions BEFORE replay,
    //    and empirically verify replay causes ZERO decisions, timer shifts, publications, or sends!
    host.upsert_schedule(&ScheduleSpec::recurring(
        "s8-timer",
        addr,
        "tick",
        b"payload".to_vec(),
        10_000,
        5_000,
    ))
    .expect("seed timer");
    host.register_subscription("s8-sub", &stream_id, 10)
        .expect("seed sub");
    let timers_before = host.list_pending_schedules().expect("timers before");
    let outbox_before = host.outbox_for(addr).expect("outbox before");
    let range_before = host.load_stream_range(&stream_id).expect("range before");
    let sub_before = host
        .subscription_cursor("s8-sub", &stream_id)
        .expect("sub before");

    decide_count.store(0, Ordering::SeqCst);
    evolve_count.store(0, Ordering::SeqCst);
    let (earliest, latest, all_events) = range_before.clone();
    let full = replay_aggregate(
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &[],
        &all_events,
        earliest,
        latest,
        &LedgerFactCodec,
        &snap_codec,
    )
    .expect("full replay");
    assert_eq!(decide_count.load(Ordering::SeqCst), 0);
    assert_eq!(evolve_count.load(Ordering::SeqCst), 1_012);
    assert_eq!(full.state.state, expected.state);

    evolve_count.store(0, Ordering::SeqCst);
    let via_cp = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &LedgerFactCodec,
        &snap_codec,
    )
    .await
    .expect("cp replay");
    assert_eq!(decide_count.load(Ordering::SeqCst), 0);
    assert_eq!(evolve_count.load(Ordering::SeqCst), 12);
    assert_eq!(via_cp.used_checkpoint_pos, Some(1_000));
    assert_eq!(via_cp.state.state, full.state.state);
    assert_eq!(
        host.list_pending_schedules().expect("timers after"),
        timers_before
    );
    assert_eq!(host.outbox_for(addr).expect("outbox after"), outbox_before);
    assert_eq!(
        host.load_stream_range(&stream_id).expect("range after"),
        range_before
    );
    assert_eq!(
        host.subscription_cursor("s8-sub", &stream_id)
            .expect("sub after"),
        sub_before
    );

    // 4. Install checkpoint #2 at rev 1,010, then corrupt cp #2 on disk:
    //    because cp #1 (trusted) + full suffix 1001..=1012 remain intact, replay falls back to cp #1!
    let state_at_1010 = {
        let r = replay_aggregate(
            LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
            &[],
            &all_events,
            earliest,
            1_010,
            &LedgerFactCodec,
            &snap_codec,
        )
        .expect("at 1010");
        LedgerAgg {
            state: r.state.state,
            decide_count: Arc::clone(&decide_count),
            evolve_count: Arc::clone(&evolve_count),
        }
    };
    let cp2 = host
        .install_staging_checkpoint(
            &stream_id,
            1_010,
            2,
            snap_codec.encode(&state_at_1010).expect("enc cp2"),
        )
        .expect("stage cp2");
    host.verify_and_promote_checkpoint(&stream_id, cp2.generation, |v, b| {
        snap_codec
            .decode_version(v, b)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .expect("promote cp2");

    {
        let raw = Connection::open(&db).expect("raw sqlite");
        raw.execute(
            "UPDATE durable_stream_checkpoints SET snapshot = X'DEADBEEF'
             WHERE stream_id = ?1 AND generation = ?2",
            params![stream_id, i64::try_from(cp2.generation).expect("gen")],
        )
        .expect("corrupt cp2");
    }
    let recovered = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &LedgerFactCodec,
        &snap_codec,
    )
    .await
    .expect("fallback to trusted cp1");
    assert!(recovered.fell_back_from_corrupt_checkpoint);
    assert_eq!(recovered.used_checkpoint_pos, Some(1_000));
    assert_eq!(recovered.state.state, full.state.state);

    // 5. Delete event 1,005 to simulate a real gap in the unpruned suffix ->
    //    MUST fail strictly with EventSourcingError::HistoryGap (never masked!).
    let mut gapped = all_events.clone();
    gapped.retain(|ev| ev.position != 1_005);
    let gap_err = replay_aggregate(
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &host.load_checkpoints(&stream_id).expect("cps"),
        &gapped,
        earliest,
        latest,
        &LedgerFactCodec,
        &snap_codec,
    )
    .expect_err("must strictly detect HistoryGap");
    assert_eq!(
        gap_err,
        EventSourcingError::HistoryGap {
            expected: 1_005,
            found: Some(1_006),
        }
    );

    // 6. Unknown fact schema AND unknown snapshot schema BOTH fail closed (`AC-S8.2`).
    let mut unknown_events = all_events.clone();
    unknown_events[1_011].schema_version = 77;
    let unknown_fact_err = replay_aggregate(
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &[],
        &unknown_events,
        earliest,
        latest,
        &LedgerFactCodec,
        &snap_codec,
    )
    .expect_err("unknown fact schema");
    assert_eq!(unknown_fact_err, EventSourcingError::UnknownFactSchema(77));

    let unknown_snap = VerifiedCheckpoint::new(
        &stream_id,
        99,
        1_000,
        99,
        b"{}".to_vec(),
        CheckpointState::Active,
    );
    let unknown_snap_err = replay_aggregate(
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &[unknown_snap],
        &all_events,
        earliest,
        latest,
        &LedgerFactCodec,
        &snap_codec,
    )
    .expect_err("unknown snapshot schema");
    assert_eq!(
        unknown_snap_err,
        EventSourcingError::UnknownSnapshotSchema(99)
    );

    // 7. End-to-end EventSourcedReplayEngine::compact_verified on SQLite (error fidelity + happy path).
    let structured_err = EventSourcedReplayEngine::compact_verified(
        &host,
        &stream_id,
        1_012,
        &expected,
        &FailingDecodeLedgerSnapCodec,
        1_010,
        RetentionPolicy {
            audit_retain_from: None,
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 200,
        },
    )
    .await
    .expect_err("compact_verified must preserve UnknownSnapshotSchema");
    assert_eq!(
        structured_err,
        EventSourcingError::UnknownSnapshotSchema(88)
    );

    let report = EventSourcedReplayEngine::compact_verified(
        &host,
        &stream_id,
        1_012,
        &expected,
        &snap_codec,
        1_001,
        RetentionPolicy {
            audit_retain_from: None,
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 250,
        },
    )
    .await
    .expect("compact_verified happy path");
    assert_eq!(report.checkpoint_position, 1_012);
    assert_eq!(report.pruned_events, 1_000);
    assert_eq!(report.earliest_pos, 1_001);

    // 8. Corrupt all remaining checkpoints (now that 1..=1000 is pruned) -> MUST fail closed!
    {
        let raw = Connection::open(&db).expect("raw");
        raw.execute(
            "UPDATE durable_stream_checkpoints SET snapshot = X'BAD0' WHERE stream_id = ?1",
            params![stream_id],
        )
        .expect("corrupt all cps");
    }
    let no_fallback = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
        &LedgerFactCodec,
        &snap_codec,
    )
    .await
    .expect_err("no fallback");
    assert!(matches!(
        no_fallback,
        EventSourcingError::CorruptCheckpointWithoutFallback { .. }
    ));
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies full AC-S8.3 OS crash matrix with per-phase DB invariants and live operational state survival, CheckpointInvalid guards, BlockActive/audit_retain_from, resync_subscription catch-up, and AC-S8.4 receipt/source-offset/outbox independence"
)]
#[tokio::test]
async fn ac_s8_3_and_s8_4_crash_safe_compaction_retention_guards_and_receipt_outbox_independence() {
    if let Ok(mode) = env::var("RELEGA_S8_CRASH_CHILD") {
        let db = env::var("RELEGA_S8_CRASH_DB").expect("db");
        run_s8_crash_child(&mode, Path::new(&db));
        return;
    }

    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("s8_crash.sqlite");
    let clock = ManualClock::new(20_000);
    let host = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("open");
    let addr = "order:42";
    let stream_id = address_stream_id(addr);
    host.claim_owner(addr, "worker-1", 1).expect("claim");

    let decide_count = Arc::new(AtomicUsize::new(0));
    let evolve_count = Arc::new(AtomicUsize::new(0));
    let mut live = LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count));
    let snap_codec = LedgerSnapCodec {
        decide_count: Arc::clone(&decide_count),
        evolve_count: Arc::clone(&evolve_count),
    };

    // Commit 30 turns:
    // - turns 1, 2, 3 carry source_stream "tg:bot1" with source_ids 100, 101, 103 (gap at 102!) & short 60s TTL
    // - turn 5 records an Unknown non-idempotent outbox effect
    // - turn 10 records a Pending non-idempotent outbox effect (event #10 will be pruned!)
    for i in 1_u64..=30 {
        let rev = i - 1;
        let (source_stream, source_id, receipt_ttl) = match i {
            1 => (
                Some(String::from("tg:bot1")),
                Some(100_i64),
                Some(Duration::from_secs(60)),
            ),
            2 => (
                Some(String::from("tg:bot1")),
                Some(101_i64),
                Some(Duration::from_secs(60)),
            ),
            3 => (
                Some(String::from("tg:bot1")),
                Some(103_i64),
                Some(Duration::from_secs(60)),
            ),
            _ => (None, None, Some(Duration::from_secs(3600))),
        };
        let req = AdmitRequest {
            address: addr.to_owned(),
            receipt_key: format!("order-cmd:{i}"),
            codec: String::from("json"),
            payload: format!("p-{i}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id,
            source_stream,
            inbox_capacity: 64,
        };
        let AdmitOutcome::Accepted { seq, .. } = host.admit(&req).expect("admit") else {
            panic!("accepted");
        };
        let fact = LedgerFact { delta: 10 };
        live = live.evolve(&fact);
        let effects = if i == 5 || i == 10 {
            vec![OutboxSpec {
                target: String::from("payment-gateway"),
                payload: format!("charge-{i}").into_bytes(),
                idempotent: false,
            }]
        } else {
            Vec::new()
        };
        host.complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: i - 1,
                owner_id: String::from("worker-1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(format!("reply-{i}").into_bytes()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 2,
                        payload: LedgerFactCodec.encode(&fact).expect("enc"),
                    }],
                    effects,
                },
                receipt_ttl,
            },
            &[],
            Some(&StreamRevisionGuard::new(&stream_id, rev)),
        )
        .expect("commit");
    }

    // Seed ALL operational state that MUST survive untouched across every crash phase:
    // 1. Pending inbox turn #31 (admitted, not yet executed).
    let pending_turn = AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("order-cmd:31-pending"),
        codec: String::from("json"),
        payload: b"p-31".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 64,
    };
    let AdmitOutcome::Accepted { seq: 31, .. } =
        host.admit(&pending_turn).expect("admit pending turn 31")
    else {
        panic!("expected seq 31");
    };

    // 2. Pending schedule/timer.
    let seeded_timer = host
        .upsert_schedule(&ScheduleSpec::one_shot(
            "order-42-reminder",
            addr,
            "send_reminder",
            b"remind-42".to_vec(),
            99_000,
        ))
        .expect("seed timer");

    // 3. Unknown outbox effect #5 + Pending outbox effect #10.
    let eff5 = host
        .claim_next_effect(addr, "worker-1", 1)
        .expect("claim eff5")
        .expect("some eff5");
    assert_eq!(
        eff5.id,
        DurableEffectId {
            address: addr.to_owned(),
            seq: 5,
            index: 0,
        }
    );
    host.mark_effect_unknown(&eff5.id, "worker-1", 1, "gateway timeout")
        .expect("mark unknown");

    // 4. Active MSG3 subscriptions.
    host.register_subscription("sub-1", &stream_id, 10)
        .expect("reg sub-1");

    // Verify CheckpointInvalid BEFORE any active checkpoint exists (and with only Staging).
    assert!(matches!(
        host.prune_stream_with_policy(&stream_id, 10, RetentionPolicy::default()),
        Err(DurableError::CheckpointInvalid(_))
    ));

    let exe = env::current_exe().expect("exe");
    for crash_mode in [
        "before_install",
        "after_install_before_promote",
        "after_promote_before_prune",
        "during_prune",
    ] {
        let status = Command::new(&exe)
            .arg("--exact")
            .arg("ac_s8_3_and_s8_4_crash_safe_compaction_retention_guards_and_receipt_outbox_independence")
            .env("RELEGA_S8_CRASH_CHILD", crash_mode)
            .env("RELEGA_S8_CRASH_DB", &db)
            .status()
            .expect("spawn crash child");
        assert!(
            !status.success(),
            "child in mode {crash_mode} must abort at injected CrashPoint"
        );

        let reopened = SqliteDurableHost::open_with_clock(&db, ManualClock::new(20_000))
            .expect("reopen after crash");
        let replayed = EventSourcedReplayEngine::replay(
            &reopened,
            &stream_id,
            LedgerAgg::new(Arc::clone(&decide_count), Arc::clone(&evolve_count)),
            &LedgerFactCodec,
            &snap_codec,
        )
        .await
        .expect("replay after crash");
        assert_eq!(
            replayed.state.state, live.state,
            "state mismatch after crash mode {crash_mode}"
        );

        // Assert explicit per-phase DB invariants!
        let cps = reopened.load_checkpoints(&stream_id).expect("cps");
        let (earliest_pos, latest_pos, events) =
            reopened.load_stream_range(&stream_id).expect("range");
        assert_eq!(latest_pos, 30);
        match crash_mode {
            "before_install" => {
                assert!(
                    cps.is_empty(),
                    "uncommitted staging checkpoint must roll back"
                );
                assert_eq!(earliest_pos, 1);
                assert_eq!(replayed.used_checkpoint_pos, None);
            }
            "after_install_before_promote" => {
                assert_eq!(cps.len(), 1);
                assert_eq!(cps[0].state, CheckpointState::Staging);
                assert_eq!(cps[0].position, 25);
                assert_eq!(earliest_pos, 1);
                assert_eq!(
                    replayed.used_checkpoint_pos, None,
                    "staging checkpoint must never be used for replay"
                );
                // Pruning when ONLY a Staging checkpoint exists MUST fail with CheckpointInvalid!
                assert!(matches!(
                    reopened.prune_stream_with_policy(&stream_id, 10, RetentionPolicy::default()),
                    Err(DurableError::CheckpointInvalid(_))
                ));
            }
            "after_promote_before_prune" => {
                assert!(
                    cps.iter()
                        .any(|c| c.state == CheckpointState::Active && c.position == 25)
                );
                assert_eq!(earliest_pos, 1);
                assert_eq!(replayed.used_checkpoint_pos, Some(25));
                assert_eq!(replayed.replayed_events, 5);
            }
            "during_prune" => {
                assert!(
                    cps.iter()
                        .any(|c| c.state == CheckpointState::Active && c.position == 25)
                );
                assert_eq!(
                    earliest_pos, 4,
                    "first batch of 3 events (1..=3) must have committed"
                );
                assert_eq!(events.first().expect("first retained").position, 4);
                assert_eq!(replayed.used_checkpoint_pos, Some(25));
                assert_eq!(replayed.replayed_events, 5);
            }
            _ => unreachable!(),
        }

        // Assert ALL live operational state survived intact across every crash point!
        let head = reopened
            .peek_head(addr)
            .expect("peek head")
            .expect("pending turn 31 survived");
        assert_eq!(head.seq, 31);
        assert_eq!(head.receipt_key, "order-cmd:31-pending");
        assert_eq!(
            reopened.list_pending_schedules().expect("timers"),
            vec![seeded_timer.clone()]
        );
        let outbox = reopened.outbox_for(addr).expect("outbox");
        assert_eq!(outbox.len(), 2);
        assert_eq!(outbox[0].id, eff5.id);
        assert_eq!(outbox[0].status, EffectStatus::Unknown);
        assert_eq!(
            outbox[1].id,
            DurableEffectId {
                address: addr.to_owned(),
                seq: 10,
                index: 0,
            }
        );
        assert_eq!(outbox[1].status, EffectStatus::Pending);
        assert!(
            reopened
                .receipt("order-cmd:5")
                .expect("receipt 5")
                .is_some()
        );
        assert_eq!(
            reopened
                .subscription_cursor("sub-1", &stream_id)
                .expect("sub cursor"),
            0
        );
    }

    // Reopen with shared ManualClock for retention, CheckpointInvalid, resync, and AC-S8.4 checks.
    let reopened = SqliteDurableHost::open_with_clock(&db, clock.clone()).expect("reopen final");

    // Verify CheckpointInvalid on non-Staging promotion, regressed position promotion, and corrupt staging CRC32!
    let active_cp = reopened
        .load_checkpoints(&stream_id)
        .expect("cps")
        .into_iter()
        .find(|c| c.state == CheckpointState::Active)
        .expect("active cp");
    assert!(matches!(
        reopened.verify_and_promote_checkpoint(&stream_id, active_cp.generation, |_, _| Ok(())),
        Err(DurableError::CheckpointInvalid(_))
    ));
    let regressed = reopened
        .install_staging_checkpoint(
            &stream_id,
            20,
            2,
            br#"{"balance":200,"events_seen":20}"#.to_vec(),
        )
        .expect("stage regressed");
    assert!(matches!(
        reopened.verify_and_promote_checkpoint(&stream_id, regressed.generation, |_, _| Ok(())),
        Err(DurableError::CheckpointInvalid(_))
    ));
    let corrupt_staged = reopened
        .install_staging_checkpoint(
            &stream_id,
            25,
            2,
            br#"{"balance":250,"events_seen":25}"#.to_vec(),
        )
        .expect("stage to corrupt");
    {
        let raw = Connection::open(&db).expect("raw corrupt staging");
        raw.execute(
            "UPDATE durable_stream_checkpoints SET snapshot = X'DEAD'
             WHERE stream_id = ?1 AND generation = ?2",
            params![
                stream_id,
                i64::try_from(corrupt_staged.generation).expect("gen")
            ],
        )
        .expect("tamper staging");
    }
    assert!(matches!(
        reopened.verify_and_promote_checkpoint(
            &stream_id,
            corrupt_staged.generation,
            |_, _| Ok(())
        ),
        Err(DurableError::CheckpointInvalid(_))
    ));

    // Verify SQLite SubscriberRetentionMode::BlockActive blocks pruning past lagging sub-1!
    let blocked = reopened
        .prune_stream_with_policy(
            &stream_id,
            26,
            RetentionPolicy {
                audit_retain_from: Some(15),
                subscriber_mode: SubscriberRetentionMode::BlockActive,
                prune_batch_size: 4,
            },
        )
        .expect("block active");
    assert!(blocked.retained_by_subscribers);
    assert_eq!(blocked.pruned_events, 0);
    assert_eq!(blocked.earliest_pos, 4);

    // Complete prune cleanly with audit_retain_from = Some(15) under AllowResyncWithCheckpoint.
    // This prunes events 4..=14 (including event #10!).
    let report = reopened
        .prune_stream_with_policy(
            &stream_id,
            26,
            RetentionPolicy {
                audit_retain_from: Some(15),
                subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                prune_batch_size: 4,
            },
        )
        .expect("final prune");
    assert!(report.retained_by_audit);
    assert_eq!(report.earliest_pos, 15);

    // Full `resync_subscription` catch-up on SQLite (`AC-S8.3`, `AC-MSG3.4`):
    // observe Gap + Checkpoint -> apply checkpoint -> resync_subscription -> poll suffix gap-free!
    let poll = reopened
        .poll_subscription("sub-1", &stream_id, 10)
        .expect("poll gap");
    let SubscriptionPoll::Gap {
        report: gap_report,
        checkpoint: Some(cp),
    } = poll
    else {
        panic!("expected Gap with verified checkpoint, got {poll:?}");
    };
    assert_eq!(gap_report.expected_next, 1);
    assert_eq!(gap_report.earliest_available, 15);
    assert_eq!(gap_report.latest_position, 30);
    assert_eq!(cp.position, 25);

    let mut proj_state = snap_codec
        .decode_version(cp.schema_version, &cp.snapshot)
        .expect("decode gap cp");
    reopened
        .resync_subscription("sub-1", &stream_id, cp.position)
        .expect("resync sub-1");
    let SubscriptionPoll::Events(suffix_events) = reopened
        .poll_subscription("sub-1", &stream_id, 10)
        .expect("poll suffix after resync")
    else {
        panic!("expected gap-free events after resync");
    };
    let positions: Vec<u64> = suffix_events.iter().map(|e| e.position).collect();
    assert_eq!(positions, vec![26, 27, 28, 29, 30]);
    for ev in &suffix_events {
        let fact = LedgerFactCodec
            .decode_version(ev.schema_version, &ev.payload)
            .expect("decode suffix fact");
        proj_state = proj_state.evolve(&fact);
        reopened
            .ack_subscription("sub-1", &stream_id, ev.position)
            .expect("ack suffix");
    }
    assert_eq!(proj_state.state, live.state);
    assert_eq!(
        reopened
            .subscription_cursor("sub-1", &stream_id)
            .expect("cursor 30"),
        30
    );

    // AC-S8.4: `prune_completed_receipts` + `confirm_source_offset` alongside S8 compaction!
    clock.advance(Duration::from_secs(120));
    reopened
        .confirm_source_offset("tg:bot1", 102)
        .expect("confirm 102");
    reopened
        .confirm_source_offset("tg:bot1", 50)
        .expect("monotonic lower ignored");
    assert_eq!(
        reopened
            .confirmed_source_offset("tg:bot1")
            .expect("confirmed offset"),
        102
    );

    let pruned_r1 = reopened
        .prune_completed_receipts()
        .expect("prune receipts 1");
    assert_eq!(
        pruned_r1, 2,
        "only source_id 100 and 101 (< 102) may be pruned"
    );
    assert!(reopened.receipt("order-cmd:1").expect("r1").is_none());
    assert!(reopened.receipt("order-cmd:2").expect("r2").is_none());
    assert!(
        reopened.receipt("order-cmd:3").expect("r3").is_some(),
        "source_id 103 pinned behind unconfirmed gap at 102 must survive"
    );

    // Retry command #5 across compaction boundary -> returns cached outcome without new turn or fact (`AC-S8.4`).
    let retry5 = reopened
        .admit(&AdmitRequest {
            address: addr.to_owned(),
            receipt_key: String::from("order-cmd:5"),
            codec: String::from("json"),
            payload: b"p-5".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })
        .expect("retry across compaction");
    assert_eq!(
        retry5,
        AdmitOutcome::Duplicate {
            seq: 5,
            status: AckStatus::Committed { seq: 5 },
            cached_outcome: Some(b"reply-5".to_vec()),
        }
    );
    assert_eq!(reopened.stream_revision(&stream_id).expect("rev 30"), 30);

    // Confirm source offset past 103 -> order-cmd:3 can now be pruned.
    reopened
        .confirm_source_offset("tg:bot1", 104)
        .expect("confirm 104");
    let pruned_r2 = reopened
        .prune_completed_receipts()
        .expect("prune receipts 2");
    assert_eq!(pruned_r2, 1);
    assert!(reopened.receipt("order-cmd:3").expect("r3 gone").is_none());

    // Outbox #5 is STILL Unknown blocking #10, AND pending effect #10 retains its EXACT
    // DurableEffectId AFTER event #10 was pruned (`earliest_pos == 15 > 10`)!
    let final_outbox = reopened.outbox_for(addr).expect("final outbox");
    assert_eq!(final_outbox.len(), 2);
    assert_eq!(final_outbox[0].id, eff5.id);
    assert_eq!(final_outbox[0].status, EffectStatus::Unknown);
    assert_eq!(
        final_outbox[1].id,
        DurableEffectId {
            address: addr.to_owned(),
            seq: 10,
            index: 0,
        }
    );
    assert_eq!(final_outbox[1].status, EffectStatus::Pending);
    assert_eq!(
        reopened.claim_next_effect(addr, "worker-1", 1),
        Err(DurableError::BlockedByUnknown(eff5.id))
    );
}

fn run_s8_crash_child(mode: &str, db: &Path) {
    let host =
        SqliteDurableHost::open_with_clock(db, ManualClock::new(20_000)).expect("child open");
    let addr = "order:42";
    let stream_id = address_stream_id(addr);
    let snap_25 = serde_json::to_vec(&LedgerState {
        balance: 250,
        events_seen: 25,
    })
    .expect("snap25");

    match mode {
        "before_install" => {
            host.arm_crash_point(Some(CrashPoint::BeforeCheckpointInstall));
            let _ = host.install_staging_checkpoint(&stream_id, 25, 2, snap_25);
        }
        "after_install_before_promote" => {
            host.arm_crash_point(Some(CrashPoint::AfterCheckpointInstallBeforePromote));
            let _ = host.install_staging_checkpoint(&stream_id, 25, 2, snap_25);
        }
        "after_promote_before_prune" => {
            let staged = host
                .install_staging_checkpoint(&stream_id, 25, 2, snap_25)
                .expect("stage");
            host.arm_crash_point(Some(CrashPoint::AfterCheckpointPromoteBeforePrune));
            let _ =
                host.verify_and_promote_checkpoint(&stream_id, staged.generation, |_, _| Ok(()));
        }
        "during_prune" => {
            // Active checkpoint at 25 already promoted from previous step; prune in batches of 3 and crash mid-way!
            host.arm_crash_point(Some(CrashPoint::DuringPrune));
            let _ = host.prune_stream_with_policy(
                &stream_id,
                26,
                RetentionPolicy {
                    audit_retain_from: Some(15),
                    subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
                    prune_batch_size: 3,
                },
            );
        }
        other => panic!("unknown s8 crash child mode: {other}"),
    }
}
