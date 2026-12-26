//! Verification tests for `KvScheduleStore`, the unified async `DurableHost` trait,
//! `S1` unordered/realtime conformance, and optional event sourcing + safe compaction
//! (`AC-S8.1`..`AC-S8.4`) on `MemoryDurableHost`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::domain::Aggregate;
use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_storage::conformance::{ScanOrder, verify_kv_backend_realtime, verify_kv_backend_with};
use relega_storage::{
    AdmitOutcome, AdmitRequest, CheckpointState, DurableEffectId, DurableError, DurableHost,
    EffectStatus, EventSourcedReplayEngine, EventSourcingError, FactCodec, FactSpec,
    KeyValueStore as _, KvScheduleStore, ManualClock, MemoryDurableHost, MemoryStore, OutboxSpec,
    RetentionPolicy, ScheduleSpec, SnapshotCodec, StreamRevisionGuard, SubscriberRetentionMode,
    SubscriptionPoll, TurnCommit, TurnCommitKind, VerifiedCheckpoint, address_stream_id,
    replay_aggregate,
};
use serde::{Deserialize, Serialize};
use tokio::join;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CounterAgg {
    total: i64,
    tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CounterCmd {
    Add { delta: i64, tag: String },
    RejectNegative,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CounterFact {
    delta: i64,
    tag: String,
}

#[derive(Clone, Debug)]
struct TrackedAggregate {
    inner: CounterAgg,
    decide_calls: Arc<AtomicUsize>,
    evolve_calls: Arc<AtomicUsize>,
}

impl TrackedAggregate {
    fn new(decide_calls: Arc<AtomicUsize>, evolve_calls: Arc<AtomicUsize>) -> Self {
        Self {
            inner: CounterAgg::default(),
            decide_calls,
            evolve_calls,
        }
    }
}

impl Aggregate for TrackedAggregate {
    type Command = CounterCmd;
    type Event = CounterFact;
    type Rejection = &'static str;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        self.decide_calls.fetch_add(1, Ordering::SeqCst);
        match command {
            CounterCmd::Add { delta, tag } if *delta > 0 => Ok(CounterFact {
                delta: *delta,
                tag: tag.clone(),
            }),
            CounterCmd::Add { .. } | CounterCmd::RejectNegative => Err("negative_or_zero"),
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        self.evolve_calls.fetch_add(1, Ordering::SeqCst);
        let mut next = self.inner.clone();
        next.total += event.delta;
        next.tags.push(event.tag.clone());
        Self {
            inner: next,
            decide_calls: Arc::clone(&self.decide_calls),
            evolve_calls: Arc::clone(&self.evolve_calls),
        }
    }
}

/// Supports v1 (`{"delta": N}`) -> v2 (`{"delta": N, "tag": "..."}`) migration; rejects unknown versions.
struct CounterFactCodec;

impl FactCodec<CounterFact> for CounterFactCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, event: &CounterFact) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(event).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<CounterFact, EventSourcingError> {
        match version {
            1 => {
                #[derive(Deserialize)]
                struct V1 {
                    delta: i64,
                }
                let v1: V1 = serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                Ok(CounterFact {
                    delta: v1.delta,
                    tag: String::from("migrated-v1"),
                })
            }
            2 => serde_json::from_slice(raw).map_err(|e| EventSourcingError::Decode(e.to_string())),
            other => Err(EventSourcingError::UnknownFactSchema(other)),
        }
    }
}

struct CounterSnapshotCodec {
    decide_calls: Arc<AtomicUsize>,
    evolve_calls: Arc<AtomicUsize>,
}

impl SnapshotCodec<TrackedAggregate> for CounterSnapshotCodec {
    const CURRENT_VERSION: u32 = 2;

    fn encode(&self, state: &TrackedAggregate) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(&state.inner).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(
        &self,
        version: u32,
        raw: &[u8],
    ) -> Result<TrackedAggregate, EventSourcingError> {
        match version {
            1 => {
                #[derive(Deserialize)]
                struct V1Snap {
                    total: i64,
                }
                let v1: V1Snap = serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                Ok(TrackedAggregate {
                    inner: CounterAgg {
                        total: v1.total,
                        tags: vec![String::from("snap-v1")],
                    },
                    decide_calls: Arc::clone(&self.decide_calls),
                    evolve_calls: Arc::clone(&self.evolve_calls),
                })
            }
            2 => {
                let inner: CounterAgg = serde_json::from_slice(raw)
                    .map_err(|e| EventSourcingError::Decode(e.to_string()))?;
                Ok(TrackedAggregate {
                    inner,
                    decide_calls: Arc::clone(&self.decide_calls),
                    evolve_calls: Arc::clone(&self.evolve_calls),
                })
            }
            other => Err(EventSourcingError::UnknownSnapshotSchema(other)),
        }
    }
}

/// Snapshot codec that encodes with `CURRENT_VERSION = 99` so readback verification
/// fails with `EventSourcingError::UnknownSnapshotSchema(99)` inside `compact_verified`.
struct FailingDecodeSnapshotCodec;

impl SnapshotCodec<TrackedAggregate> for FailingDecodeSnapshotCodec {
    const CURRENT_VERSION: u32 = 99;

    fn encode(&self, state: &TrackedAggregate) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(&state.inner).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }

    fn decode_version(
        &self,
        version: u32,
        _raw: &[u8],
    ) -> Result<TrackedAggregate, EventSourcingError> {
        Err(EventSourcingError::UnknownSnapshotSchema(version))
    }
}

#[tokio::test]
async fn s1_conformance_unordered_and_realtime_modes_pass_on_memory_store() {
    let clock = ManualClock::new(10_000);
    let store = MemoryStore::new(clock.clone());
    verify_kv_backend_with(&store, &clock, ScanOrder::Unordered).await;

    let rt_clock = ManualClock::new(50_000);
    let rt_store = MemoryStore::new(rt_clock.clone());
    verify_kv_backend_realtime(
        &rt_store,
        ScanOrder::Ordered,
        Duration::from_millis(200),
        Duration::from_millis(250),
        |d| {
            let c = rt_clock.clone();
            async move {
                c.advance(d);
            }
        },
    )
    .await;
}

#[tokio::test]
async fn kv_schedule_store_cas_competition_and_unknown_handler_preservation() {
    let clock = ManualClock::new(1_000);
    let kv = MemoryStore::new(clock.clone());
    let s1 = KvScheduleStore::with_clock(kv.clone(), clock.clone());
    let s2 = KvScheduleStore::with_clock(kv.clone(), clock.clone());

    let rec1 = s1
        .upsert_schedule(&ScheduleSpec::recurring(
            "digest",
            "chat:1",
            "send_digest",
            b"v1".to_vec(),
            2_000,
            1_000,
        ))
        .await
        .expect("upsert v1");
    assert_eq!(rec1.generation, 1);

    let rec2 = s1
        .upsert_schedule(&ScheduleSpec::recurring(
            "digest",
            "chat:1",
            "send_digest",
            b"v2".to_vec(),
            2_000,
            1_000,
        ))
        .await
        .expect("replace v2");
    assert_eq!(rec2.generation, 2);

    // Unknown handler preserved intact.
    s1.upsert_schedule(&ScheduleSpec::one_shot(
        "future",
        "chat:2",
        "future_v2",
        b"keep".to_vec(),
        1_500,
    ))
    .await
    .expect("upsert future");

    clock.set(2_000);
    let known = BTreeSet::from([String::from("send_digest")]);
    assert!(
        s1.claim_due("future", 1, 1_500, &known)
            .await
            .expect("unknown")
            .is_empty()
    );
    let preserved = s1.schedule("future").await.expect("get").expect("row");
    assert!(preserved.active);
    assert!(preserved.unknown_handler_preserved);
    assert_eq!(preserved.payload, b"keep");

    // Two concurrent schedulers race via CAS: strictly one wins.
    let (a, b) = join!(
        s1.claim_due("digest", 2, 2_000, &known),
        s2.claim_due("digest", 2, 2_000, &known),
    );
    let a = a.expect("claim a");
    let b = b.expect("claim b");
    assert_eq!(usize::from(!a.is_empty()) + usize::from(!b.is_empty()), 1);

    // Cancel and verify list_pending excludes cancelled schedule.
    assert!(s1.cancel_schedule("digest").await.expect("cancel"));
    let pending = s1.list_pending_schedules().await.expect("pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].schedule_id, "future");
    assert!(kv.get("sched:job:digest").await.expect("exists").is_some());
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies AC-S8.1 concurrent Tx2 stream-revision race, mismatched stream guard rejection, retry idempotence before/after compaction, and refusal non-advance"
)]
#[tokio::test]
async fn ac_s8_1_memory_concurrent_tx2_race_retry_rejection_and_stream_guard_validation() {
    let clock = ManualClock::new(1_000);
    let host = MemoryDurableHost::new(clock);
    let addr_a = "acct:race-a";
    let addr_b = "acct:race-b";
    let shared_stream = address_stream_id("acct:shared");

    let _ = DurableHost::claim_owner(&host, addr_a, "owner-a", 1)
        .await
        .expect("claim a");
    let _ = DurableHost::claim_owner(&host, addr_b, "owner-b", 1)
        .await
        .expect("claim b");

    let req_a = AdmitRequest {
        address: addr_a.to_owned(),
        receipt_key: String::from("race:a:1"),
        codec: String::from("json"),
        payload: b"a-1".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let req_b = AdmitRequest {
        address: addr_b.to_owned(),
        receipt_key: String::from("race:b:1"),
        codec: String::from("json"),
        payload: b"b-1".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let _ = DurableHost::admit(&host, &req_a).await.expect("admit a");
    let _ = DurableHost::admit(&host, &req_b).await.expect("admit b");

    // 1. Mismatched fact.stream_id vs StreamRevisionGuard.stream_id MUST be rejected.
    let bad_guard = StreamRevisionGuard::new(&shared_stream, 0);
    let mismatch = DurableHost::complete_turn_guarded(
        &host,
        TurnCommit {
            address: addr_a.to_owned(),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("owner-a"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 2,
                next_snapshot: Vec::new(),
                cached_reply: None,
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: String::from("es:wrong-stream"),
                    schema_version: 2,
                    payload: br#"{"delta":1,"tag":"bad"}"#.to_vec(),
                }],
                effects: Vec::new(),
            },
            receipt_ttl: None,
        },
        &[],
        Some(&bad_guard),
    )
    .await
    .expect_err("mismatched fact stream_id must fail");
    assert!(matches!(mismatch, DurableError::InvalidArgument(_)));
    assert_eq!(
        DurableHost::stream_revision(&host, &shared_stream)
            .await
            .expect("rev"),
        0
    );
    assert!(
        DurableHost::peek_head(&host, addr_a)
            .await
            .expect("head a")
            .is_some()
    );

    // 2. Race TWO concurrent writers via complete_turn_guarded (Tx2) on expected stream_revision 0.
    let commit_a = TurnCommit {
        address: addr_a.to_owned(),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("owner-a"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 2,
            next_snapshot: Vec::new(),
            cached_reply: Some(b"ok-a".to_vec()),
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: shared_stream.clone(),
                schema_version: 2,
                payload: br#"{"delta":5,"tag":"a"}"#.to_vec(),
            }],
            effects: Vec::new(),
        },
        receipt_ttl: Some(Duration::from_secs(600)),
    };
    let commit_b = TurnCommit {
        address: addr_b.to_owned(),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("owner-b"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 2,
            next_snapshot: Vec::new(),
            cached_reply: Some(b"ok-b".to_vec()),
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: shared_stream.clone(),
                schema_version: 2,
                payload: br#"{"delta":7,"tag":"b"}"#.to_vec(),
            }],
            effects: Vec::new(),
        },
        receipt_ttl: Some(Duration::from_secs(600)),
    };
    let guard_a = StreamRevisionGuard::new(&shared_stream, 0);
    let guard_b = StreamRevisionGuard::new(&shared_stream, 0);
    let h_a = host.clone();
    let h_b = host.clone();
    let (outcome_a, outcome_b) = join!(
        tokio::spawn(async move {
            DurableHost::complete_turn_guarded(&h_a, commit_a, &[], Some(&guard_a)).await
        }),
        tokio::spawn(async move {
            DurableHost::complete_turn_guarded(&h_b, commit_b, &[], Some(&guard_b)).await
        })
    );
    let r_a = outcome_a.expect("join a");
    let r_b = outcome_b.expect("join b");
    let commits = usize::from(matches!(r_a, Ok(AckStatus::Committed { seq: 1 })))
        + usize::from(matches!(r_b, Ok(AckStatus::Committed { seq: 1 })));
    let conflicts = usize::from(matches!(
        r_a,
        Err(DurableError::StreamRevisionConflict {
            expected: 0,
            actual: 1
        })
    )) + usize::from(matches!(
        r_b,
        Err(DurableError::StreamRevisionConflict {
            expected: 0,
            actual: 1
        })
    ));
    assert_eq!(commits, 1, "strictly one Tx2 writer may win stream rev 0");
    assert_eq!(conflicts, 1, "loser must receive StreamRevisionConflict");
    assert_eq!(
        DurableHost::stream_revision(&host, &shared_stream)
            .await
            .expect("rev"),
        1
    );

    // 3. Identify winner, verify retry idempotence BEFORE compaction, and verify Reject non-advance.
    let (winner_addr, winner_owner, winner_req, winner_reply) = if r_a.is_ok() {
        (addr_a, "owner-a", &req_a, b"ok-a".to_vec())
    } else {
        (addr_b, "owner-b", &req_b, b"ok-b".to_vec())
    };
    assert_eq!(
        DurableHost::admit(&host, winner_req)
            .await
            .expect("retry before compaction"),
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            cached_outcome: Some(winner_reply.clone()),
        }
    );
    assert_eq!(
        DurableHost::stream_revision(&host, &shared_stream)
            .await
            .expect("rev unchanged"),
        1
    );

    // Recorded refusal advances inbox cursor without advancing stream revision.
    let reject_request = AdmitRequest {
        address: winner_addr.to_owned(),
        receipt_key: String::from("cmd:rej"),
        codec: String::from("json"),
        payload: b"bad".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    };
    let AdmitOutcome::Accepted {
        seq: reject_seq, ..
    } = DurableHost::admit(&host, &reject_request)
        .await
        .expect("admit rej")
    else {
        panic!("expected rej accept");
    };
    assert_eq!(reject_seq, 2);
    let rej_status = DurableHost::complete_turn_guarded(
        &host,
        TurnCommit {
            address: winner_addr.to_owned(),
            expected_seq: reject_seq,
            expected_revision: 1,
            owner_id: winner_owner.to_owned(),
            owner_epoch: 1,
            kind: TurnCommitKind::Reject {
                cached_rejection: b"negative_or_zero".to_vec(),
            },
            receipt_ttl: Some(Duration::from_secs(600)),
        },
        &[],
        Some(&StreamRevisionGuard::new(&shared_stream, 1)),
    )
    .await
    .expect("commit rej");
    assert_eq!(rej_status, AckStatus::Rejected { seq: 2 });
    assert_eq!(
        DurableHost::actor(&host, winner_addr)
            .await
            .expect("actor")
            .expect("exists")
            .completed_seq,
        2
    );
    assert_eq!(
        DurableHost::stream_revision(&host, &shared_stream)
            .await
            .expect("rev still 1"),
        1
    );
    assert_eq!(
        DurableHost::admit(&host, &reject_request)
            .await
            .expect("retry rej"),
        AdmitOutcome::Duplicate {
            seq: 2,
            status: AckStatus::Rejected { seq: 2 },
            cached_outcome: Some(b"negative_or_zero".to_vec()),
        }
    );

    // 4. Compact stream past pos 1, then confirm retried command STILL returns Duplicate and never appends twice!
    let staged = DurableHost::install_staging_checkpoint(
        &host,
        &shared_stream,
        1,
        2,
        br#"{"total":5,"tags":["a"]}"#.to_vec(),
    )
    .await
    .expect("stage");
    let _ = DurableHost::verify_and_promote_checkpoint(
        &host,
        &shared_stream,
        staged.generation,
        |_, _| Ok(()),
    )
    .await
    .expect("promote");
    let report = DurableHost::prune_stream_with_policy(
        &host,
        &shared_stream,
        2,
        RetentionPolicy {
            audit_retain_from: None,
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 10,
        },
    )
    .await
    .expect("prune");
    assert_eq!(report.pruned_events, 1);
    assert_eq!(
        DurableHost::admit(&host, winner_req)
            .await
            .expect("retry after compaction"),
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            cached_outcome: Some(winner_reply),
        }
    );
    assert_eq!(
        DurableHost::stream_revision(&host, &shared_stream)
            .await
            .expect("rev still 1 after post-compaction retry"),
        1
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies full AC-S8.2 memory lifecycle: 1,000 events, v1->v2 fact & snapshot migration, zero side effects during replay, unknown schemas, strict HistoryGap, corrupt fallback/fail-closed, and compact_verified"
)]
#[tokio::test]
async fn ac_s8_2_memory_1000_events_v1_v2_migration_no_side_effects_gap_and_compact_verified() {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock);
    let addr = "room:counter:1";
    let stream_id = address_stream_id(addr);
    let _ = DurableHost::claim_owner(&host, addr, "w1", 1)
        .await
        .expect("claim");

    let decide_calls = Arc::new(AtomicUsize::new(0));
    let evolve_calls = Arc::new(AtomicUsize::new(0));
    let mut live = TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls));
    assert!(live.decide(&CounterCmd::RejectNegative).is_err());
    assert!(
        live.decide(&CounterCmd::Add {
            delta: 1,
            tag: String::from("probe"),
        })
        .is_ok()
    );

    // Commit 1,000 facts strictly via fenced Tx2 (first 2 on legacy v1 schema, rest v2).
    let mut rev = 0_u64;
    let mut actor_rev = 0_u64;
    for i in 1_u64..=1_000 {
        let req = AdmitRequest {
            address: addr.to_owned(),
            receipt_key: format!("cmd:{i}"),
            codec: String::from("json"),
            payload: format!("{i}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        };
        let AdmitOutcome::Accepted { seq, .. } =
            DurableHost::admit(&host, &req).await.expect("admit")
        else {
            panic!("expected fresh admit");
        };
        let fact = CounterFact {
            delta: 1,
            tag: if i <= 2 {
                String::from("migrated-v1")
            } else {
                format!("e{i}")
            },
        };
        live = live.evolve(&fact);
        let (schema_ver, fact_bytes) = if i <= 2 {
            (1_u32, br#"{"delta":1}"#.to_vec())
        } else {
            (2_u32, CounterFactCodec.encode(&fact).expect("enc"))
        };
        let effects = if i == 500 {
            vec![OutboxSpec {
                target: String::from("webhook"),
                payload: b"important-500".to_vec(),
                idempotent: false,
            }]
        } else {
            Vec::new()
        };
        let guard = StreamRevisionGuard::new(&stream_id, rev);
        let status = DurableHost::complete_turn_guarded(
            &host,
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: actor_rev,
                owner_id: String::from("w1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(format!("ok-{i}").into_bytes()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: schema_ver,
                        payload: fact_bytes,
                    }],
                    effects,
                },
                receipt_ttl: Some(Duration::from_secs(3600)),
            },
            &[],
            Some(&guard),
        )
        .await
        .expect("commit");
        assert_eq!(status, AckStatus::Committed { seq });
        rev += 1;
        actor_rev += 1;
    }

    let snap_codec = CounterSnapshotCodec {
        decide_calls: Arc::clone(&decide_calls),
        evolve_calls: Arc::clone(&evolve_calls),
    };

    // 1. Snapshot schema v1 -> v2 migration: install & promote a v1 checkpoint at rev 500 and replay!
    let v1_staged = DurableHost::install_staging_checkpoint(
        &host,
        &stream_id,
        500,
        1,
        br#"{"total":500}"#.to_vec(),
    )
    .await
    .expect("stage v1");
    let _v1_active = DurableHost::verify_and_promote_checkpoint(
        &host,
        &stream_id,
        v1_staged.generation,
        |v, b| {
            snap_codec
                .decode_version(v, b)
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
    )
    .await
    .expect("promote v1");

    decide_calls.store(0, Ordering::SeqCst);
    evolve_calls.store(0, Ordering::SeqCst);
    let from_v1_snap = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &CounterFactCodec,
        &snap_codec,
    )
    .await
    .expect("replay from v1 snapshot");
    assert_eq!(decide_calls.load(Ordering::SeqCst), 0);
    assert_eq!(from_v1_snap.used_checkpoint_pos, Some(500));
    assert_eq!(from_v1_snap.replayed_events, 500);
    assert_eq!(from_v1_snap.state.inner.total, 1_000);
    assert_eq!(from_v1_snap.state.inner.tags[0], "snap-v1");

    // 2. Install & promote v2 checkpoint at rev 1,000, then append 5 suffix facts via Tx2 (1001..=1005).
    let staged = DurableHost::install_staging_checkpoint(
        &host,
        &stream_id,
        1_000,
        2,
        snap_codec.encode(&live).expect("enc snap"),
    )
    .await
    .expect("stage v2");
    assert_eq!(staged.state, CheckpointState::Staging);
    let active =
        DurableHost::verify_and_promote_checkpoint(&host, &stream_id, staged.generation, |v, b| {
            snap_codec
                .decode_version(v, b)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .expect("promote v2");
    assert_eq!(active.state, CheckpointState::Active);

    for i in 1_001_u64..=1_005 {
        let fact = CounterFact {
            delta: 2,
            tag: format!("s{i}"),
        };
        live = live.evolve(&fact);
        let req = AdmitRequest {
            address: addr.to_owned(),
            receipt_key: format!("cmd:{i}"),
            codec: String::from("json"),
            payload: format!("{i}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        };
        let AdmitOutcome::Accepted { seq, .. } =
            DurableHost::admit(&host, &req).await.expect("admit suffix")
        else {
            panic!("expected suffix admit");
        };
        let guard = StreamRevisionGuard::new(&stream_id, rev);
        DurableHost::complete_turn_guarded(
            &host,
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: actor_rev,
                owner_id: String::from("w1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 2,
                        payload: CounterFactCodec.encode(&fact).expect("enc"),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: Some(Duration::from_secs(3600)),
            },
            &[],
            Some(&guard),
        )
        .await
        .expect("commit suffix");
        rev += 1;
        actor_rev += 1;
    }

    // 3. Seed active timers/schedules, outbox entries, and subscriptions BEFORE replay,
    //    and empirically assert replay executes ZERO decisions, timer shifts, publications, or sends!
    let _ = DurableHost::upsert_schedule(
        &host,
        &ScheduleSpec::recurring("heartbeat", addr, "tick", b"hb".to_vec(), 20_000, 5_000),
    )
    .await
    .expect("seed timer");
    let _ = DurableHost::register_subscription(&host, "proj-side-effect", &stream_id, 10)
        .await
        .expect("seed sub");
    let timers_before = DurableHost::list_pending_schedules(&host)
        .await
        .expect("timers before");
    let outbox_before = DurableHost::outbox_for(&host, addr)
        .await
        .expect("outbox before");
    let range_before = DurableHost::load_stream_range(&host, &stream_id)
        .await
        .expect("range before");

    decide_calls.store(0, Ordering::SeqCst);
    evolve_calls.store(0, Ordering::SeqCst);
    let full = replay_aggregate(
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &[],
        &range_before.2,
        1,
        range_before.1,
        &CounterFactCodec,
        &snap_codec,
    )
    .expect("full replay");
    assert_eq!(decide_calls.load(Ordering::SeqCst), 0);
    assert_eq!(full.replayed_events, 1_005);
    assert_eq!(full.state.inner, live.inner);

    evolve_calls.store(0, Ordering::SeqCst);
    let via_cp = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &CounterFactCodec,
        &snap_codec,
    )
    .await
    .expect("checkpoint replay");
    assert_eq!(decide_calls.load(Ordering::SeqCst), 0);
    assert_eq!(via_cp.used_checkpoint_pos, Some(1_000));
    assert_eq!(via_cp.replayed_events, 5);
    assert_eq!(via_cp.state.inner, full.state.inner);
    assert_eq!(
        DurableHost::list_pending_schedules(&host)
            .await
            .expect("timers after"),
        timers_before
    );
    assert_eq!(
        DurableHost::outbox_for(&host, addr)
            .await
            .expect("outbox after"),
        outbox_before
    );
    assert_eq!(
        DurableHost::load_stream_range(&host, &stream_id)
            .await
            .expect("range after"),
        range_before
    );

    // 4. UnknownSnapshotSchema AND UnknownFactSchema BOTH fail closed (`AC-S8.2`).
    let unknown_cp = VerifiedCheckpoint::new(
        &stream_id,
        99,
        1_000,
        999,
        b"{}".to_vec(),
        CheckpointState::Active,
    );
    let snap_err = replay_aggregate(
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &[unknown_cp],
        &range_before.2,
        1,
        1_005,
        &CounterFactCodec,
        &snap_codec,
    )
    .expect_err("unknown snapshot schema");
    assert_eq!(snap_err, EventSourcingError::UnknownSnapshotSchema(999));

    let mut unknown_fact_events = range_before.2.clone();
    unknown_fact_events[1_004].schema_version = 77;
    let fact_err = replay_aggregate(
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &[],
        &unknown_fact_events,
        1,
        1_005,
        &CounterFactCodec,
        &snap_codec,
    )
    .expect_err("unknown fact schema");
    assert_eq!(fact_err, EventSourcingError::UnknownFactSchema(77));

    // 5. Strict HistoryGap detection (even when a corrupt newer checkpoint is also present).
    let mut tampered_cp2 = VerifiedCheckpoint::new(
        &stream_id,
        50,
        1_003,
        2,
        snap_codec.encode(&live).expect("enc"),
        CheckpointState::Active,
    );
    tampered_cp2.snapshot[0] ^= 0xFF;

    let mut gapped = range_before.2.clone();
    gapped.retain(|ev| ev.position != 1_002);
    let gap_err = replay_aggregate(
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &[active.clone(), tampered_cp2.clone()],
        &gapped,
        1,
        1_005,
        &CounterFactCodec,
        &snap_codec,
    )
    .expect_err("must strictly report HistoryGap");
    assert_eq!(
        gap_err,
        EventSourcingError::HistoryGap {
            expected: 1_002,
            found: Some(1_003),
        }
    );

    // 6. Corrupt checkpoint fallback (with valid prior checkpoint + complete suffix) AND
    //    CorruptCheckpointWithoutFallback (when prefix was pruned) tested directly via replay_aggregate.
    let fallback = replay_aggregate(
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &[active.clone(), tampered_cp2],
        &range_before.2,
        1,
        1_005,
        &CounterFactCodec,
        &snap_codec,
    )
    .expect("fallback to trusted active cp");
    assert!(fallback.fell_back_from_corrupt_checkpoint);
    assert_eq!(fallback.used_checkpoint_pos, Some(1_000));
    assert_eq!(fallback.state.inner, full.state.inner);

    let mut tampered_only = active.clone();
    tampered_only.snapshot[0] ^= 0xFF;
    let suffix_only: Vec<_> = range_before
        .2
        .iter()
        .filter(|e| e.position >= 1_001)
        .cloned()
        .collect();
    let no_fallback = replay_aggregate(
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &[tampered_only],
        &suffix_only,
        1_001,
        1_005,
        &CounterFactCodec,
        &snap_codec,
    )
    .expect_err("must fail closed without fallback");
    assert!(matches!(
        no_fallback,
        EventSourcingError::CorruptCheckpointWithoutFallback {
            position: 1_000,
            ..
        }
    ));

    // 7. End-to-end EventSourcedReplayEngine::compact_verified (happy path + structured error fidelity).
    let bad_compact_err = EventSourcedReplayEngine::compact_verified(
        &host,
        &stream_id,
        1_005,
        &live,
        &FailingDecodeSnapshotCodec,
        1_006,
        RetentionPolicy {
            audit_retain_from: None,
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 100,
        },
    )
    .await
    .expect_err("compact_verified must preserve structured snapshot codec error");
    assert_eq!(
        bad_compact_err,
        EventSourcingError::UnknownSnapshotSchema(99)
    );

    let compact_report = EventSourcedReplayEngine::compact_verified(
        &host,
        &stream_id,
        1_005,
        &live,
        &snap_codec,
        1_003,
        RetentionPolicy {
            audit_retain_from: None,
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 100,
        },
    )
    .await
    .expect("compact_verified happy path");
    assert_eq!(compact_report.checkpoint_position, 1_005);
    assert_eq!(compact_report.pruned_events, 1_002);
    assert_eq!(compact_report.earliest_pos, 1_003);

    let after_compact = EventSourcedReplayEngine::replay(
        &host,
        &stream_id,
        TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls)),
        &CounterFactCodec,
        &snap_codec,
    )
    .await
    .expect("replay after compact_verified");
    assert_eq!(after_compact.used_checkpoint_pos, Some(1_005));
    assert_eq!(after_compact.replayed_events, 0);
    assert_eq!(after_compact.state.inner, live.inner);
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies AC-S8.3 CheckpointInvalid guards, Memory audit_retain_from, BlockActive vs AllowResyncWithCheckpoint, full resync_subscription catch-up, and AC-S8.4 receipt/source-offset/outbox independence"
)]
#[tokio::test]
async fn ac_s8_3_and_s8_4_memory_retention_guards_checkpoint_invalid_resync_and_receipt_isolation()
{
    let clock = ManualClock::new(20_000);
    let host = MemoryDurableHost::new(clock.clone());
    let addr = "order:mem:42";
    let stream_id = address_stream_id(addr);
    let _ = DurableHost::claim_owner(&host, addr, "w1", 1)
        .await
        .expect("claim");

    let decide_calls = Arc::new(AtomicUsize::new(0));
    let evolve_calls = Arc::new(AtomicUsize::new(0));
    let mut live = TrackedAggregate::new(Arc::clone(&decide_calls), Arc::clone(&evolve_calls));
    let snap_codec = CounterSnapshotCodec {
        decide_calls: Arc::clone(&decide_calls),
        evolve_calls: Arc::clone(&evolve_calls),
    };

    // Commit 30 turns:
    // - turns 1, 2, 3 carry source_stream "tg:bot1" with source_ids 100, 101, 103 (gap at 102!) & short 60s TTL
    // - turn 5 carries an Unknown non-idempotent outbox effect & long 3600s TTL
    // - turn 10 carries a Pending non-idempotent outbox effect & long 3600s TTL
    let mut state_at_25: Option<TrackedAggregate> = None;
    for i in 1_u64..=30 {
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
        let AdmitOutcome::Accepted { seq, .. } =
            DurableHost::admit(&host, &req).await.expect("admit")
        else {
            panic!("expected fresh admit");
        };
        let fact = CounterFact {
            delta: 10,
            tag: format!("t{i}"),
        };
        live = live.evolve(&fact);
        if i == 25 {
            state_at_25 = Some(live.clone());
        }
        let effects = if i == 5 || i == 10 {
            vec![OutboxSpec {
                target: String::from("payment-gateway"),
                payload: format!("charge-{i}").into_bytes(),
                idempotent: false,
            }]
        } else {
            Vec::new()
        };
        let guard = StreamRevisionGuard::new(&stream_id, i - 1);
        DurableHost::complete_turn_guarded(
            &host,
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: seq,
                expected_revision: i - 1,
                owner_id: String::from("w1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 2,
                    next_snapshot: Vec::new(),
                    cached_reply: Some(format!("reply-{i}").into_bytes()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 2,
                        payload: CounterFactCodec.encode(&fact).expect("enc"),
                    }],
                    effects,
                },
                receipt_ttl,
            },
            &[],
            Some(&guard),
        )
        .await
        .expect("commit");
    }

    // Mark effect #5 as Unknown.
    let eff5 = DurableHost::claim_next_effect(&host, addr, "w1", 1)
        .await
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
    DurableHost::mark_effect_unknown(&host, &eff5.id, "w1", 1, "gateway timeout")
        .await
        .expect("mark unknown");

    // 1. DurableError::CheckpointInvalid invariants (`AC-S8.3`):
    //    (a) pruning without any checkpoint fails with CheckpointInvalid.
    assert!(matches!(
        DurableHost::prune_stream_with_policy(&host, &stream_id, 10, RetentionPolicy::default())
            .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    //    (b) pruning when ONLY a Staging checkpoint exists fails with CheckpointInvalid.
    let snap25_bytes = snap_codec
        .encode(state_at_25.as_ref().expect("state 25"))
        .expect("enc 25");
    let staging_only =
        DurableHost::install_staging_checkpoint(&host, &stream_id, 25, 2, snap25_bytes.clone())
            .await
            .expect("stage 25");
    assert!(matches!(
        DurableHost::prune_stream_with_policy(&host, &stream_id, 10, RetentionPolicy::default())
            .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    //    (c) rejecting corrupt/undecodeable staging checkpoint via verify_snapshot fails with CheckpointInvalid.
    let bad_staged =
        DurableHost::install_staging_checkpoint(&host, &stream_id, 25, 2, b"not-json".to_vec())
            .await
            .expect("stage bad");
    assert!(matches!(
        DurableHost::verify_and_promote_checkpoint(
            &host,
            &stream_id,
            bad_staged.generation,
            |v, b| {
                snap_codec
                    .decode_version(v, b)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
        )
        .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    // Promote valid checkpoint at 25.
    let active_25 = DurableHost::verify_and_promote_checkpoint(
        &host,
        &stream_id,
        staging_only.generation,
        |v, b| {
            snap_codec
                .decode_version(v, b)
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
    )
    .await
    .expect("promote 25");

    //    (d) promoting a non-Staging (already Active) checkpoint fails with CheckpointInvalid.
    assert!(matches!(
        DurableHost::verify_and_promote_checkpoint(
            &host,
            &stream_id,
            active_25.generation,
            |_, _| Ok(()),
        )
        .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    //    (e) promoting a regressed checkpoint (pos 20 < active pos 25) fails with CheckpointInvalid.
    let regressed = DurableHost::install_staging_checkpoint(&host, &stream_id, 20, 2, snap25_bytes)
        .await
        .expect("stage regressed");
    assert!(matches!(
        DurableHost::verify_and_promote_checkpoint(
            &host,
            &stream_id,
            regressed.generation,
            |_, _| { Ok(()) }
        )
        .await,
        Err(DurableError::CheckpointInvalid(_))
    ));

    // 2. Register subscriber, test BlockActive, then audit_retain_from under AllowResyncWithCheckpoint.
    let _ = DurableHost::register_subscription(&host, "proj-1", &stream_id, 10)
        .await
        .expect("reg sub");
    let blocked = DurableHost::prune_stream_with_policy(
        &host,
        &stream_id,
        26,
        RetentionPolicy {
            audit_retain_from: Some(15),
            subscriber_mode: SubscriberRetentionMode::BlockActive,
            prune_batch_size: 4,
        },
    )
    .await
    .expect("block active");
    assert!(blocked.retained_by_subscribers);
    assert_eq!(blocked.pruned_events, 0);
    assert_eq!(blocked.earliest_pos, 1);

    // Memory `audit_retain_from = Some(15)` caps pruning at 15 (prunes events 1..=14, including #10!).
    let audit_capped = DurableHost::prune_stream_with_policy(
        &host,
        &stream_id,
        26,
        RetentionPolicy {
            audit_retain_from: Some(15),
            subscriber_mode: SubscriberRetentionMode::AllowResyncWithCheckpoint,
            prune_batch_size: 4,
        },
    )
    .await
    .expect("audit capped prune");
    assert!(audit_capped.retained_by_audit);
    assert!(!audit_capped.retained_by_subscribers);
    assert_eq!(audit_capped.pruned_events, 14);
    assert_eq!(audit_capped.earliest_pos, 15);

    // 3. Full `resync_subscription` catch-up (`AC-S8.3`, `AC-MSG3.4`):
    //    observe Gap + Checkpoint -> apply checkpoint -> resync_subscription -> poll suffix gap-free!
    let poll_gap = DurableHost::poll_subscription(&host, "proj-1", &stream_id, 10)
        .await
        .expect("poll gap");
    let SubscriptionPoll::Gap {
        report,
        checkpoint: Some(cp),
    } = poll_gap
    else {
        panic!("expected Gap with verified checkpoint, got {poll_gap:?}");
    };
    assert_eq!(report.expected_next, 1);
    assert_eq!(report.earliest_available, 15);
    assert_eq!(report.latest_position, 30);
    assert_eq!(cp.position, 25);

    let mut proj_state = snap_codec
        .decode_version(cp.schema_version, &cp.snapshot)
        .expect("apply gap checkpoint");
    DurableHost::resync_subscription(&host, "proj-1", &stream_id, cp.position)
        .await
        .expect("resync subscription");
    let SubscriptionPoll::Events(suffix_events) =
        DurableHost::poll_subscription(&host, "proj-1", &stream_id, 10)
            .await
            .expect("poll post-resync suffix")
    else {
        panic!("expected gap-free suffix events after resync");
    };
    let positions: Vec<u64> = suffix_events.iter().map(|e| e.position).collect();
    assert_eq!(positions, vec![26, 27, 28, 29, 30]);
    for ev in &suffix_events {
        let fact = CounterFactCodec
            .decode_version(ev.schema_version, &ev.payload)
            .expect("decode suffix");
        proj_state = proj_state.evolve(&fact);
        let _ = DurableHost::ack_subscription(&host, "proj-1", &stream_id, ev.position)
            .await
            .expect("ack");
    }
    assert_eq!(proj_state.inner, live.inner);

    // 4. AC-S8.4: `prune_completed_receipts` + `confirm_source_offset` + outbox #10 exact DurableEffectId
    //    survives AFTER event #10 was pruned (`earliest_pos == 15 > 10`)!
    clock.advance(Duration::from_secs(120));
    DurableHost::confirm_source_offset(&host, "tg:bot1", 102)
        .await
        .expect("confirm 102");
    // Monotonic check: confirming lower offset 50 must not regress 102.
    DurableHost::confirm_source_offset(&host, "tg:bot1", 50)
        .await
        .expect("confirm 50");
    assert_eq!(
        DurableHost::confirmed_source_offset(&host, "tg:bot1")
            .await
            .expect("offset"),
        102
    );

    let pruned_1 = DurableHost::prune_completed_receipts(&host)
        .await
        .expect("prune receipts 1");
    assert_eq!(
        pruned_1, 2,
        "only source_id 100 and 101 (< 102) may be pruned"
    );
    assert!(
        DurableHost::receipt(&host, "order-cmd:1")
            .await
            .expect("r1")
            .is_none()
    );
    assert!(
        DurableHost::receipt(&host, "order-cmd:2")
            .await
            .expect("r2")
            .is_none()
    );
    assert!(
        DurableHost::receipt(&host, "order-cmd:3")
            .await
            .expect("r3")
            .is_some(),
        "source_id 103 pinned behind unconfirmed gap at 102 must be retained"
    );

    // Retry order-cmd:5 across compaction boundary returns cached outcome without appending facts.
    let retry5 = DurableHost::admit(
        &host,
        &AdmitRequest {
            address: addr.to_owned(),
            receipt_key: String::from("order-cmd:5"),
            codec: String::from("json"),
            payload: b"p-5".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        },
    )
    .await
    .expect("retry 5 across compaction");
    assert_eq!(
        retry5,
        AdmitOutcome::Duplicate {
            seq: 5,
            status: AckStatus::Committed { seq: 5 },
            cached_outcome: Some(b"reply-5".to_vec()),
        }
    );
    assert_eq!(
        DurableHost::stream_revision(&host, &stream_id)
            .await
            .expect("rev unchanged"),
        30
    );

    // Now confirm source offset past 103 -> order-cmd:3 can be pruned.
    DurableHost::confirm_source_offset(&host, "tg:bot1", 104)
        .await
        .expect("confirm 104");
    let pruned_2 = DurableHost::prune_completed_receipts(&host)
        .await
        .expect("prune receipts 2");
    assert_eq!(pruned_2, 1);
    assert!(
        DurableHost::receipt(&host, "order-cmd:3")
            .await
            .expect("r3 gone")
            .is_none()
    );

    // Outbox #5 remains Unknown blocking #10, and #10 keeps its EXACT DurableEffectId after event #10 was pruned!
    let outbox = DurableHost::outbox_for(&host, addr).await.expect("outbox");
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
    assert_eq!(
        DurableHost::claim_next_effect(&host, addr, "w1", 1).await,
        Err(DurableError::BlockedByUnknown(eff5.id))
    );
}
