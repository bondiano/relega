//! Stage 4A verification tests (`A05`, `A06`, `A07`):
//! - `A05`: Declarative per-entity storage tier selection (`EphemeralMemory`, `LocalSqlite`,
//!   `ServerPostgres`, `ServerRedis`, `ClusterQuorum`) running the unmodified `RoomReservation`
//!   aggregate across executors without touching `decide`/`evolve`, rejecting unsupported
//!   guarantees up front and forbidding silent fallback to memory.
//! - `A06`: Real persisted `ScheduleOp` timers and crash/handover across `admit`, `complete_turn`,
//!   and pre-ack external outbox send on a 3-node TCP+mTLS `ClusterDurableHost`.
//! - `A07`: Verifiable offline SQLite -> Cluster migration with pre-mutation format/CRC32 check,
//!   partial-import idempotent resume, exact data/position parity, and verified rollback to SQLite.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::{ClusterDurableHost, RedbShardStore, ShardRouter};
use relega_core::domain::Aggregate as _;
use relega_core::messaging::DeliveryPolicy;
use relega_room::reservation::{
    ReservationCommand, ReservationEvent, ReservationRejection, ReservationStatus, RoomReservation,
};
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, BackendErrorKind, DurableError, DurableHost, DynDurableHost,
    EffectStatus, FactSpec, ManualClock, MemoryDurableHost, OutboxSpec, ReconcileAction,
    ScheduleOp, ScheduleSpec, ScheduledCommandEnvelope, SubmitOutcome, TurnCommit, TurnCommitKind,
};
use relega_tokio::{
    EntityHostCatalog, EntityStorageKind, EntityStorageSpec, ExecutionPlacement,
    RequiredStorageGuarantees, StorageSelectionError, SystemComponent as _,
};
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];

fn generate_pki(cluster_id: &str, voters: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster_id}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in voters {
        let key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("relega-node-{id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{id}.{cluster_id}"));
        params.distinguished_name = dn;
        let cert = params.signed_by(&key, &issuer).expect("sign leaf");
        out.insert(
            id,
            NodeTlsMaterial {
                ca_cert_der: ca_der.clone(),
                node_cert_der: cert.der().to_vec(),
                node_key_der: key.serialize_der(),
                server_dns_name: String::from("localhost"),
            },
        );
    }
    out
}

async fn start_cluster(temp: &TempDir, cluster_id: &str, shards: &[usize]) -> Vec<ClusterNode> {
    let pki = generate_pki(cluster_id, &VOTERS);
    let mut nodes = Vec::with_capacity(VOTERS.len());
    for &id in &VOTERS {
        let dir = temp.path().join(format!("{cluster_id}-n{id}"));
        let store = Arc::new(
            RedbShardStore::open(dir.join("redb"), shards.iter().copied()).expect("open redb"),
        );
        let mut cfg = NodeConfig::voter(cluster_id, id, VOTERS, dir, pki[&id].clone())
            .with_opaque_engine(store as Arc<dyn OpaqueStateEngine>);
        cfg.shards = shards.to_vec();
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(pid, addr) in &addrs {
            if pid != node.node_id() {
                node.connect_peer(pid, addr).await.expect("connect peer");
            }
        }
    }
    nodes
}

async fn run_same_booking_script<E: relega_storage::EntityExecutor<RoomReservation>>(
    exec: &E,
) -> RoomReservation {
    let room = "room-parity-1";
    let hold = ReservationCommand::PlaceHold {
        tenant_id: String::from("tenant-1"),
        reservation_id: String::from("res-1"),
        slot_start_ms: 10_000,
        slot_end_ms: 20_000,
        expires_at_ms: 15_000,
    };
    let overlap = ReservationCommand::PlaceHold {
        tenant_id: String::from("tenant-2"),
        reservation_id: String::from("res-2"),
        slot_start_ms: 12_000,
        slot_end_ms: 18_000,
        expires_at_ms: 16_000,
    };
    let confirm = ReservationCommand::Confirm {
        tenant_id: String::from("tenant-1"),
        reservation_id: String::from("res-1"),
        expected_revision: 1,
    };

    assert!(matches!(
        exec.submit(room, "cmd-1", hold.clone())
            .await
            .expect("hold"),
        SubmitOutcome::Committed {
            event: Some(ReservationEvent::HoldPlaced { .. }),
            duplicate: false,
            ..
        }
    ));
    assert!(matches!(
        exec.submit(room, "cmd-1", hold).await.expect("dup"),
        SubmitOutcome::Committed {
            duplicate: true,
            ..
        }
    ));
    assert!(matches!(
        exec.submit(room, "cmd-2", overlap).await.expect("overlap"),
        SubmitOutcome::Rejected {
            rejection: ReservationRejection::OverlappingSlot { .. },
        }
    ));
    assert!(matches!(
        exec.submit(room, "cmd-3", confirm).await.expect("confirm"),
        SubmitOutcome::Committed {
            event: Some(ReservationEvent::Confirmed { revision: 2, .. }),
            ..
        }
    ));
    exec.read_state(room).await.expect("read state")
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies A05 negative validation matrix, no silent fallback, and parity across Memory, SQLite, and 3-node Cluster"
)]
async fn a05_entity_storage_selection_runs_same_aggregate_across_memory_sqlite_cluster_and_forbids_silent_fallback()
 {
    let temp = TempDir::new().expect("tempdir");
    let mem_host = MemoryDurableHost::new(ManualClock::new(1_000));
    let sqlite_host =
        SqliteDurableHost::open_with_clock(temp.path().join("a05.sqlite"), ManualClock::new(1_000))
            .expect("open sqlite");
    let nodes = start_cluster(&temp, "a05-cluster", &[0]).await;
    let cluster_host = ClusterDurableHost::new(nodes[0].clone(), ShardRouter::single(0));

    let catalog = EntityHostCatalog::new()
        .with_host(
            EntityStorageKind::EphemeralMemory,
            DynDurableHost::new(mem_host),
        )
        .with_host(
            EntityStorageKind::LocalSqlite,
            DynDurableHost::new(sqlite_host),
        )
        .with_host(
            EntityStorageKind::ClusterQuorum,
            DynDurableHost::new(cluster_host),
        );

    // 1. Unsupported guarantees MUST fail BEFORE any event is processed.
    let bad_mem_durable = EntityStorageSpec::new(
        "booking.room",
        ExecutionPlacement::InProcessTokio,
        EntityStorageKind::EphemeralMemory,
        RequiredStorageGuarantees::local_durable(),
    );
    assert!(matches!(
        catalog.build_durable_actors::<RoomReservation, _>(&bad_mem_durable, |_| Ok(RoomReservation::default())),
        Err(StorageSelectionError::UnsupportedGuarantee {
            storage: EntityStorageKind::EphemeralMemory,
            ref missing_guarantees,
            ..
        }) if missing_guarantees.contains(&"survives_restart")
            && missing_guarantees.contains(&"durable_outbox")
    ));

    let bad_redis = EntityStorageSpec::new(
        "booking.room",
        ExecutionPlacement::InProcessTokio,
        EntityStorageKind::ServerRedis,
        RequiredStorageGuarantees::local_durable(),
    );
    assert!(matches!(
        catalog.build_durable_actors::<RoomReservation, _>(&bad_redis, |_| Ok(RoomReservation::default())),
        Err(StorageSelectionError::UnsupportedGuarantee {
            storage: EntityStorageKind::ServerRedis,
            ref missing_guarantees,
            ..
        }) if missing_guarantees.contains(&"transactional_turns")
            && missing_guarantees.contains(&"durable_outbox")
    ));

    let bad_placement = EntityStorageSpec::new(
        "booking.room",
        ExecutionPlacement::ReplicatedCluster,
        EntityStorageKind::LocalSqlite,
        RequiredStorageGuarantees::local_durable(),
    );
    assert!(matches!(
        catalog.build_durable_actors::<RoomReservation, _>(&bad_placement, |_| Ok(
            RoomReservation::default()
        )),
        Err(StorageSelectionError::IncompatiblePlacement {
            placement: ExecutionPlacement::ReplicatedCluster,
            storage: EntityStorageKind::LocalSqlite,
            ..
        })
    ));

    // 2. Unconfigured backend MUST NOT silently fall back to EphemeralMemory even when memory is registered!
    let unconfigured_pg = EntityStorageSpec::new(
        "booking.room",
        ExecutionPlacement::InProcessTokio,
        EntityStorageKind::ServerPostgres,
        RequiredStorageGuarantees::local_durable(),
    );
    assert!(matches!(
        catalog.build_durable_actors::<RoomReservation, _>(&unconfigured_pg, |_| Ok(
            RoomReservation::default()
        )),
        Err(StorageSelectionError::BackendNotConfigured {
            storage: EntityStorageKind::ServerPostgres,
            ..
        })
    ));

    // 3. The exact same unmodified `RoomReservation` aggregate executes identically across
    //    EphemeralMemory, LocalSqlite, and 3-node ClusterQuorum!
    let specs = [
        EntityStorageSpec::new(
            "booking.mem",
            ExecutionPlacement::InProcessTokio,
            EntityStorageKind::EphemeralMemory,
            RequiredStorageGuarantees::ephemeral(),
        ),
        EntityStorageSpec::new(
            "booking.sqlite",
            ExecutionPlacement::InProcessTokio,
            EntityStorageKind::LocalSqlite,
            RequiredStorageGuarantees::local_durable(),
        ),
        EntityStorageSpec::new(
            "booking.cluster",
            ExecutionPlacement::ReplicatedCluster,
            EntityStorageKind::ClusterQuorum,
            RequiredStorageGuarantees::replicated_durable(),
        ),
    ];

    let mut states = Vec::new();
    for spec in &specs {
        let actors = catalog
            .build_durable_actors::<RoomReservation, _>(spec, |_| Ok(RoomReservation::default()))
            .expect("valid configured spec")
            .start()
            .expect("start durable actors");
        let final_state = run_same_booking_script(&actors).await;
        assert_eq!(
            final_state.reservations.get("res-1").map(|r| r.status),
            Some(ReservationStatus::Confirmed)
        );
        states.push(final_state);
        assert!(actors.shutdown(Duration::from_secs(2)).await);
    }
    assert_eq!(states[0], states[1], "memory vs sqlite parity");
    assert_eq!(states[1], states[2], "sqlite vs 3-node cluster parity");

    for node in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies A06 persisted timers and owner crashes after admit, after commit, and before external send ack on a 3-node cluster"
)]
async fn a06_cluster_durable_timer_and_crash_handover_across_admit_commit_and_ambiguous_outbox() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3]: [ClusterNode; 3] = start_cluster(&temp, "a06-cluster", &[0])
        .await
        .try_into()
        .expect("3 voters");
    let clock = ManualClock::new(10_000);

    let host_n1 = ClusterDurableHost::with_clock(n1.clone(), ShardRouter::single(0), clock.clone());
    let host_n2 = ClusterDurableHost::with_clock(n2.clone(), ShardRouter::single(0), clock.clone());
    let host_n3 = ClusterDurableHost::with_clock(n3.clone(), ShardRouter::single(0), clock.clone());

    let addr = "room:a06-1";
    let stream_id = "es:room:a06-1";
    let hold_cmd = ReservationCommand::PlaceHold {
        tenant_id: String::from("tenant-a"),
        reservation_id: String::from("res-timer-1"),
        slot_start_ms: 10_000,
        slot_end_ms: 20_000,
        expires_at_ms: 15_000,
    };
    let hold_bytes = serde_json::to_vec(&hold_cmd).expect("encode hold");

    // --- Crash point 1: owner crashes AFTER admit (Tx1) and BEFORE commit (Tx2) ---
    let claimed_1 = host_n1
        .claim_owner(addr, "worker-n1", 1)
        .await
        .expect("claim n1");
    assert_eq!(claimed_1.owner_epoch, 1);

    let admit = host_n1
        .admit(&AdmitRequest {
            address: String::from(addr),
            receipt_key: String::from("rcpt:a06:hold-1"),
            codec: String::from("json/v1"),
            payload: hold_bytes.clone(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await
        .expect("admit on n1");
    assert!(matches!(admit, AdmitOutcome::Accepted { seq: 1, .. }));

    // Crash n1 before Tx2!
    n1.shutdown().await;
    assert!(
        host_n1.actor(addr).await.is_err(),
        "stopped node n1 cannot serve linearizable reads or writes"
    );

    // Surviving node n2 takes ownership (epoch 2), sees receipt & inbox entry intact in order.
    let claimed_2 = host_n2
        .claim_owner(addr, "worker-n2", 2)
        .await
        .expect("claim n2");
    assert_eq!(claimed_2.owner_epoch, 2);
    let head = host_n2
        .peek_head(addr)
        .await
        .expect("peek")
        .expect("admitted entry survived n1 crash");
    assert_eq!(head.seq, 1);
    assert_eq!(head.receipt_key, "rcpt:a06:hold-1");

    // Stale epoch 1 commit is rejected with StaleOwner!
    let ev_hold = RoomReservation::default()
        .decide(&hold_cmd)
        .expect("decide");
    let state_after_hold = RoomReservation::default().evolve(&ev_hold);
    let expire_payload = serde_json::to_vec(&ReservationCommand::Expire {
        reservation_id: String::from("res-timer-1"),
        expected_revision: 1,
        now_ms: 15_000,
    })
    .expect("encode expire");

    let stale_err = host_n2
        .complete_turn(TurnCommit {
            address: String::from(addr),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("worker-n1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(&state_after_hold).expect("snap"),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .await
        .expect_err("stale owner epoch 1 must be rejected");
    assert_eq!(stale_err, DurableError::StaleOwner);

    // n2 commits Tx2 atomically with a REAL persisted ScheduleOp timer + 2 non-idempotent outbox effects!
    let expire_timer = ScheduleSpec::one_shot(
        "timer:a06:expire:res-timer-1",
        addr,
        "room.expire",
        expire_payload,
        15_000,
    );
    host_n2
        .complete_turn_guarded(
            TurnCommit {
                address: String::from(addr),
                expected_seq: 1,
                expected_revision: 0,
                owner_id: String::from("worker-n2"),
                owner_epoch: 2,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: serde_json::to_vec(&state_after_hold).expect("snap"),
                    cached_reply: Some(b"held".to_vec()),
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: String::from(stream_id),
                        schema_version: 1,
                        payload: serde_json::to_vec(&ev_hold).expect("ev"),
                    }],
                    effects: vec![
                        OutboxSpec {
                            target: String::from("webhook:confirm"),
                            payload: b"hold-placed".to_vec(),
                            idempotent: false,
                        },
                        OutboxSpec {
                            target: String::from("webhook:audit"),
                            payload: b"audit-hold".to_vec(),
                            idempotent: false,
                        },
                    ],
                },
                receipt_ttl: None,
            },
            &[ScheduleOp::Upsert(expire_timer)],
            None,
        )
        .await
        .expect("commit hold + timer + outbox");

    // --- Crash point 2: handover AFTER commit with persisted ScheduleOp timer ---
    let claimed_3 = host_n3
        .claim_owner(addr, "worker-n3", 3)
        .await
        .expect("claim n3");
    assert_eq!(claimed_3.owner_epoch, 3);
    assert_eq!(claimed_3.revision, 1);

    // Advance logical clock past due_at_ms=15_000 and admit due persisted timers on new owner n3!
    clock.advance(Duration::from_secs(6));
    let due_1 = host_n3
        .admit_due_msg5(None)
        .await
        .expect("admit due timers");
    assert_eq!(
        due_1.admitted.len(),
        1,
        "persisted timer must fire once after owner handover"
    );
    assert_eq!(due_1.admitted[0].admitted_seq, Some(2));

    // Re-running admit_due_msg5 within retry window fires ZERO duplicate occurrences!
    let due_2 = host_n3
        .admit_due_msg5(None)
        .await
        .expect("second admit due");
    assert!(
        due_2.admitted.is_empty(),
        "one-shot persisted timer must not fire twice"
    );

    // Stale owner n2 (epoch 2) is rejected when trying to execute the timer turn!
    let timer_head = host_n3
        .peek_head(addr)
        .await
        .expect("peek timer")
        .expect("timer inbox entry");
    assert_eq!(timer_head.seq, 2);
    let env = ScheduledCommandEnvelope::decode_bytes(&timer_head.payload).expect("decode env");
    let expire_cmd: ReservationCommand = serde_json::from_slice(&env.payload).expect("expire cmd");
    let ev_exp = state_after_hold
        .decide(&expire_cmd)
        .expect("expire allowed");
    let state_after_exp = state_after_hold.evolve(&ev_exp);

    assert_eq!(
        host_n2
            .complete_turn(TurnCommit {
                address: String::from(addr),
                expected_seq: 2,
                expected_revision: 1,
                owner_id: String::from("worker-n2"),
                owner_epoch: 2,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: serde_json::to_vec(&state_after_exp).expect("snap"),
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            })
            .await
            .expect_err("stale owner n2 must fail"),
        DurableError::StaleOwner
    );

    // Active owner n3 (epoch 3) commits Expire once.
    host_n3
        .complete_turn(TurnCommit {
            address: String::from(addr),
            expected_seq: 2,
            expected_revision: 1,
            owner_id: String::from("worker-n3"),
            owner_epoch: 3,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(&state_after_exp).expect("snap"),
                cached_reply: Some(b"expired".to_vec()),
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: String::from(stream_id),
                    schema_version: 1,
                    payload: serde_json::to_vec(&ev_exp).expect("ev"),
                }],
                effects: Vec::new(),
            },
            receipt_ttl: None,
        })
        .await
        .expect("n3 commits expire");

    let final_actor = host_n3.actor(addr).await.expect("actor").expect("exists");
    let final_state: RoomReservation =
        serde_json::from_slice(&final_actor.snapshot).expect("decode final");
    assert_eq!(
        final_state
            .reservations
            .get("res-timer-1")
            .map(|r| r.status),
        Some(ReservationStatus::Expired)
    );
    assert_eq!(
        host_n3.stream_revision(stream_id).await.expect("rev"),
        2,
        "HoldPlaced + Expired committed strictly in order"
    );

    // --- Crash point 3: failure BEFORE recording external send result (ambiguous Unknown outbox) ---
    let eff0 = host_n3
        .claim_next_effect(addr, "worker-n3", 3)
        .await
        .expect("claim eff0")
        .expect("eff0 present");
    assert_eq!(eff0.target, "webhook:confirm");

    // External webhook timed out after request left wire -> marked Unknown explicitly.
    host_n3
        .mark_effect_unknown(&eff0.id, "worker-n3", 3, "tcp reset before HTTP status")
        .await
        .expect("mark unknown");

    // Dependent effect #1 is strictly blocked (no blind resend of non-idempotent external call),
    // and operator diagnostics make the ambiguous outcome explicitly visible!
    let blocked = host_n3
        .claim_next_effect(addr, "worker-n3", 3)
        .await
        .expect_err("dependent effect must be blocked behind Unknown");
    assert_eq!(blocked, DurableError::BlockedByUnknown(eff0.id.clone()));
    let diag = host_n3.durable_diagnostics().await.expect("diag");
    assert_eq!(diag.unknown_effects.len(), 1);
    assert_eq!(diag.unknown_effects[0].id, eff0.id);
    assert_eq!(diag.unknown_effects[0].blocked_count, 1);

    // Operator reconciles after checking remote webhook log -> effect #1 now unblocks & delivers!
    let reconciled = host_n3
        .reconcile_unknown(&eff0.id, ReconcileAction::ConfirmDelivered, true)
        .await
        .expect("reconcile");
    assert_eq!(reconciled, EffectStatus::Delivered);
    let eff1 = host_n3
        .claim_next_effect(addr, "worker-n3", 3)
        .await
        .expect("claim eff1")
        .expect("eff1 unblocked");
    assert_eq!(eff1.target, "webhook:audit");
    host_n3
        .mark_effect_delivered(&eff1.id, "worker-n3", 3)
        .await
        .expect("deliver eff1");

    n2.shutdown().await;
    n3.shutdown().await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies A07 SQLite-to-cluster offline export/validation/partial-resume/parity/rollback end-to-end"
)]
async fn a07_offline_migration_sqlite_to_cluster_validates_format_supports_partial_resume_parity_and_rollback()
 {
    let temp = TempDir::new().expect("tempdir");
    let clock = ManualClock::new(50_000);
    let sqlite_path = temp.path().join("source.sqlite");
    let sqlite = SqliteDurableHost::open_with_clock(&sqlite_path, clock.clone()).expect("sqlite");

    // 1. Populate source SQLite with actors, pending inbox, receipts, outbox (Pending + Unknown),
    //    domain op key, streams + verified CRC32 checkpoint, subscription cursor, ingress offset,
    //    and an active persisted schedule.
    for (idx, addr) in ["room:101", "room:202"].iter().enumerate() {
        let stream_id = format!("es:{addr}");
        sqlite
            .claim_owner(addr, "sqlite-worker", 1)
            .expect("claim sqlite");
        sqlite
            .admit(&AdmitRequest {
                address: (*addr).to_owned(),
                receipt_key: format!("rcpt:{addr}:1"),
                codec: String::from("json/v1"),
                payload: format!(r#"{{"cmd":"hold","idx":{idx}}}"#).into_bytes(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: Some(i64::try_from(idx + 100).expect("i64")),
                source_stream: Some(String::from("ingress:bookings")),
                inbox_capacity: 16,
            })
            .expect("admit 1");
        sqlite
            .complete_turn_guarded(
                TurnCommit {
                    address: (*addr).to_owned(),
                    expected_seq: 1,
                    expected_revision: 0,
                    owner_id: String::from("sqlite-worker"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: format!(r#"{{"room":"{addr}","rev":1}}"#).into_bytes(),
                        cached_reply: Some(b"ok".to_vec()),
                        operation_key: Some((format!("op:{addr}:1"), b"done".to_vec())),
                        facts: vec![FactSpec {
                            stream_id: stream_id.clone(),
                            schema_version: 1,
                            payload: format!(r#"{{"ev":"HoldPlaced","room":"{addr}"}}"#)
                                .into_bytes(),
                        }],
                        effects: vec![OutboxSpec {
                            target: format!("notify:{addr}"),
                            payload: format!("hello-{addr}").into_bytes(),
                            idempotent: false,
                        }],
                    },
                    receipt_ttl: None,
                },
                &[ScheduleOp::Upsert(ScheduleSpec::one_shot(
                    format!("sched:{addr}:expire"),
                    *addr,
                    "room.expire",
                    b"{}".to_vec(),
                    65_000,
                ))],
                None,
            )
            .expect("commit 1");
        // Queue a second pending inbox entry (uncommitted at freeze point!).
        sqlite
            .admit(&AdmitRequest {
                address: (*addr).to_owned(),
                receipt_key: format!("rcpt:{addr}:2"),
                codec: String::from("json/v1"),
                payload: format!(r#"{{"cmd":"confirm","idx":{idx}}}"#).into_bytes(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 16,
            })
            .expect("admit pending 2");
        let staged = sqlite
            .install_staging_checkpoint(&stream_id, 1, 1, b"cp-snap".to_vec())
            .expect("stage cp");
        sqlite
            .verify_and_promote_checkpoint(&stream_id, staged.generation, |_, _| Ok(()))
            .expect("promote cp");
        sqlite
            .register_subscription("proj-availability", &stream_id, 8)
            .expect("reg sub");
    }
    sqlite
        .confirm_source_offset("ingress:bookings", 101)
        .expect("confirm offset");

    // Freeze source writes & export verifiable snapshot.
    let exported = sqlite.export_durable_snapshot().expect("export sqlite");
    exported.validate().expect("exported snapshot valid");
    assert_eq!(exported.actors.len(), 2);
    assert_eq!(exported.inbox.len(), 2);
    assert_eq!(exported.receipts.len(), 4);
    assert_eq!(exported.outbox.len(), 2);
    assert_eq!(exported.streams.len(), 2);
    assert_eq!(exported.schedules.len(), 2);

    // Start target 3-node multi-shard cluster (2 shards so entities split across shards!).
    let nodes = start_cluster(&temp, "a07-cluster", &[0, 1]).await;
    let cluster = ClusterDurableHost::with_clock(
        nodes[0].clone(),
        ShardRouter::new(vec![0, 1]),
        clock.clone(),
    );

    // 2. Format & CRC32 validation MUST reject bad snapshots BEFORE mutating target cluster!
    let mut bad_version = exported.clone();
    bad_version.format_version = 99;
    assert!(matches!(
        cluster.import_durable_snapshot(&bad_version).await,
        Err(DurableError::InvalidArgument(_))
    ));
    let mut corrupt_crc = exported.clone();
    corrupt_crc.actors[0].snapshot.push(0xAA);
    assert!(matches!(
        cluster.import_durable_snapshot(&corrupt_crc).await,
        Err(DurableError::Storage(ref se)) if se.backend_kind() == Some(BackendErrorKind::Corruption)
    ));
    assert_eq!(
        cluster
            .durable_diagnostics()
            .await
            .expect("empty diag")
            .actors_count,
        0,
        "failed validation must leave target cluster completely unmodified"
    );

    // 3. Partial import interrupted after 1 chunk, then safely resumed idempotently to completion!
    let partial = cluster
        .import_durable_snapshot_with_max_chunks(&exported, Some(1))
        .await
        .expect("partial import");
    assert!(!partial.completed);
    assert_eq!(partial.chunks_applied, 1);

    let full = cluster
        .import_durable_snapshot(&exported)
        .await
        .expect("resume full idempotent import");
    assert!(full.completed);
    assert!(full.chunks_applied >= 3);

    // 4. Compare before & after snapshots: exact data and stream position parity!
    let cluster_after = cluster
        .export_durable_snapshot()
        .await
        .expect("export cluster");
    let parity = exported.compare_parity(&cluster_after);
    assert!(
        parity.matches,
        "SQLite vs Cluster parity failed: {:?}",
        parity.differences
    );

    // Verify duplicate receipt deduplication & pending inbox execution work on migrated cluster!
    let dup = cluster
        .admit(&AdmitRequest {
            address: String::from("room:101"),
            receipt_key: String::from("rcpt:room:101:1"),
            codec: String::from("json/v1"),
            payload: br#"{"cmd":"hold","idx":0}"#.to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await
        .expect("dup on migrated cluster");
    assert!(matches!(dup, AdmitOutcome::Duplicate { seq: 1, .. }));
    assert_eq!(
        cluster.stream_revision("es:room:101").await.expect("rev"),
        1
    );

    // 5. Verified rollback BEFORE enabling writes on cluster: source SQLite remained untouched
    //    and can immediately reopen & resume serving turns if cutover is aborted!
    drop(sqlite);
    let reopened_sqlite =
        SqliteDurableHost::open_with_clock(&sqlite_path, clock).expect("reopen source sqlite");
    let source_check = reopened_sqlite
        .export_durable_snapshot()
        .expect("re-export source sqlite");
    assert!(
        exported.compare_parity(&source_check).matches,
        "source SQLite remained bit-identical for rollback"
    );
    let rollback_admit = reopened_sqlite
        .admit(&AdmitRequest {
            address: String::from("room:101"),
            receipt_key: String::from("rcpt:room:101:rollback-3"),
            codec: String::from("json/v1"),
            payload: b"rollback-write".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("rollback write succeeds on source SQLite");
    assert!(matches!(
        rollback_admit,
        AdmitOutcome::Accepted { seq: 3, .. }
    ));

    for node in nodes {
        node.shutdown().await;
    }
}
