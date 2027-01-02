//! Stage 6B (`A09`) Cluster upgrade, PITR archive restore, and node/quorum-loss acceptance:
//! 1. Rolling voter restart/upgrade with active persisted timers (`ScheduleOp`), pending outbox,
//!    receipts, and distributed KV logical-clock TTL;
//! 2. Deploying a clean brand-new `RedbShardStore` from `LocalFsArchiveStore` via
//!    `ArchiveManager::restore_shard_to_timestamp`, matching actor state, receipts, outbox,
//!    timers, and KV versions/TTLs against the recorded reference history at the chosen point,
//!    plus rejecting corrupted archive payloads (`ArchiveError::Corrupt`);
//! 3. Verifying single-voter loss keeps committing on surviving quorum (2/3) while quorum loss
//!    (1/3) halts actor and KV writes with explicit errors and zero false confirmation.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableQueryReply, WireDeliveryPolicy,
};
use relega_cluster_store::{
    ArchiveError, ArchiveManager, ArchivedWalEntry, ClusterDurableHost, ClusterKvStore,
    LocalFsArchiveStore, RedbShardStore, ShardRouter,
};
use relega_core::domain::Aggregate as _;
use relega_core::messaging::DeliveryPolicy;
use relega_room::reservation::{ReservationCommand, ReservationStatus, RoomReservation};
use relega_storage::{
    AdmitOutcome, AdmitRequest, CasExpected, CasOutcome, DurableHost as _, EffectStatus, FactSpec,
    KeyValueStore as _, ManualClock, OutboxSpec, ScheduleOp, ScheduleSpec,
    ScheduledCommandEnvelope, TurnCommit, TurnCommitKind, Version,
};
use tempfile::{TempDir, tempdir};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const SHARD_ID: usize = 1;

fn generate_cluster_pki(cluster: &str, voters: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("self-signed ca");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in voters {
        let key = KeyPair::generate().expect("node key");
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("relega-node-{id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{id}.{cluster}"));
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

struct PersistentVoter {
    node: ClusterNode,
    store: Arc<RedbShardStore>,
    dir: PathBuf,
}

struct UpgradeCluster {
    _root: TempDir,
    cluster_id: String,
    pki: BTreeMap<NodeId, NodeTlsMaterial>,
    voters: BTreeMap<NodeId, PersistentVoter>,
}

impl UpgradeCluster {
    async fn start(cluster_id: &str) -> Self {
        let pki = generate_cluster_pki(cluster_id, &VOTERS);
        let root = tempdir().expect("tempdir");
        let mut voters = BTreeMap::new();
        for &id in &VOTERS {
            let dir = root.path().join(format!("n{id}"));
            let voter = Self::boot_voter(cluster_id, id, &dir, &pki[&id]).await;
            voters.insert(id, voter);
        }
        let cluster = Self {
            _root: root,
            cluster_id: cluster_id.to_owned(),
            pki,
            voters,
        };
        cluster.connect_all().await;
        cluster
    }

    async fn boot_voter(
        cluster_id: &str,
        id: NodeId,
        dir: &Path,
        tls: &NodeTlsMaterial,
    ) -> PersistentVoter {
        let store_dir = dir.join("redb");
        let store =
            Arc::new(RedbShardStore::open(&store_dir, [SHARD_ID]).expect("open redb store"));
        let mut cfg = NodeConfig::voter(cluster_id, id, VOTERS, dir.to_path_buf(), tls.clone())
            .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
        cfg.shards = vec![SHARD_ID];
        let node = ClusterNode::start(cfg).await.expect("start voter");
        PersistentVoter {
            node,
            store,
            dir: dir.to_path_buf(),
        }
    }

    async fn connect_all(&self) {
        let addrs: Vec<_> = self
            .voters
            .iter()
            .map(|(&id, v)| (id, v.node.listen_addr()))
            .collect();
        for (&id, voter) in &self.voters {
            for &(pid, addr) in &addrs {
                if pid != id {
                    voter
                        .node
                        .connect_peer(pid, addr)
                        .await
                        .expect("connect peer");
                }
            }
        }
    }

    async fn rolling_restart_voter(&mut self, id: NodeId) {
        let old = self.voters.remove(&id).expect("voter exists");
        let dir = old.dir.clone();
        old.node.shutdown().await;
        drop(old.store);

        let restarted = Self::boot_voter(&self.cluster_id, id, &dir, &self.pki[&id]).await;
        self.voters.insert(id, restarted);
        self.connect_all().await;
    }

    async fn kill_voter(&mut self, id: NodeId) {
        if let Some(old) = self.voters.remove(&id) {
            old.node.shutdown().await;
        }
    }

    fn host(
        &self,
        id: NodeId,
        clock: ManualClock,
        deadline: Duration,
    ) -> ClusterDurableHost<ManualClock> {
        ClusterDurableHost::with_clock(
            self.voters[&id].node.clone(),
            ShardRouter::single(SHARD_ID),
            clock,
        )
        .with_deadline(deadline)
    }

    async fn shutdown(self) {
        for (_, voter) in self.voters {
            voter.node.shutdown().await;
        }
    }
}

async fn seed_reservation_and_kv(
    host: &ClusterDurableHost<ManualClock>,
    kv: &ClusterKvStore<ManualClock>,
    addr: &str,
    receipt_key: &str,
    timer_id: &str,
    outbox_target: &str,
) -> RoomReservation {
    let hold_cmd = ReservationCommand::PlaceHold {
        tenant_id: String::from("tenant-a09"),
        reservation_id: String::from("res-a09-1"),
        slot_start_ms: 10_000,
        slot_end_ms: 25_000,
        expires_at_ms: 20_000,
    };
    let ev_hold = RoomReservation::default()
        .decide(&hold_cmd)
        .expect("decide hold");
    let state_after_hold = RoomReservation::default().evolve(&ev_hold);

    let _ = host.claim_owner(addr, "node-1", 1).await.expect("claim");
    let admitted = host
        .admit(&AdmitRequest {
            address: addr.to_owned(),
            receipt_key: receipt_key.to_owned(),
            codec: String::from("json/v1"),
            payload: serde_json::to_vec(&hold_cmd).expect("encode hold"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await
        .expect("admit hold");
    assert!(matches!(admitted, AdmitOutcome::Accepted { seq: 1, .. }));

    let expire_payload = serde_json::to_vec(&ReservationCommand::Expire {
        reservation_id: String::from("res-a09-1"),
        expected_revision: 1,
        now_ms: 20_000,
    })
    .expect("encode expire");
    let timer = ScheduleSpec::one_shot(timer_id, addr, "room.expire", expire_payload, 20_000);

    host.complete_turn_guarded(
        TurnCommit {
            address: addr.to_owned(),
            expected_seq: 1,
            expected_revision: 0,
            owner_id: String::from("node-1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(&state_after_hold).expect("snap"),
                cached_reply: Some(b"held-a09".to_vec()),
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: format!("es:{addr}"),
                    schema_version: 1,
                    payload: serde_json::to_vec(&ev_hold).expect("ev"),
                }],
                effects: vec![OutboxSpec {
                    target: outbox_target.to_owned(),
                    payload: b"notify-hold".to_vec(),
                    idempotent: false,
                }],
            },
            receipt_ttl: None,
        },
        &[ScheduleOp::Upsert(timer)],
        None,
    )
    .await
    .expect("commit hold + timer + outbox");

    assert_eq!(
        kv.set("cfg:permanent", b"v1", None)
            .await
            .expect("set perm"),
        Version(1)
    );
    assert_eq!(
        kv.set(
            "cfg:ephemeral",
            b"live-until-18s",
            Some(Duration::from_millis(8_000))
        )
        .await
        .expect("set ttl"),
        Version(1)
    );
    let v1 = kv
        .set("cfg:counter", b"10", None)
        .await
        .expect("set counter");
    let CasOutcome::Applied(v2) = kv
        .compare_and_set("cfg:counter", CasExpected::Version(v1), b"20", None)
        .await
        .expect("cas counter")
    else {
        panic!("expected CAS to apply");
    };
    assert_eq!(v2, Version(2));
    state_after_hold
}

fn query_store(store: &RedbShardStore, slot: u64, query: &DurableQuery) -> DurableQueryReply {
    let raw = serde_json::to_vec(query).expect("encode query");
    let bytes = store.query(SHARD_ID, slot, &raw).expect("execute query");
    serde_json::from_slice(&bytes).expect("decode query reply")
}

async fn commit_expire_timer_turn(
    host: &ClusterDurableHost<ManualClock>,
    addr: &str,
    owner_id: &str,
    owner_epoch: u64,
    state_after_hold: &RoomReservation,
) {
    let head = host
        .peek_head(addr)
        .await
        .expect("peek")
        .expect("timer entry");
    let env = ScheduledCommandEnvelope::decode_bytes(&head.payload).expect("decode envelope");
    let expire_cmd: ReservationCommand = serde_json::from_slice(&env.payload).expect("expire cmd");
    let ev_exp = state_after_hold.decide(&expire_cmd).expect("decide expire");
    let state_after_exp = state_after_hold.evolve(&ev_exp);
    host.complete_turn(TurnCommit {
        address: addr.to_owned(),
        expected_seq: 2,
        expected_revision: 1,
        owner_id: owner_id.to_owned(),
        owner_epoch,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: serde_json::to_vec(&state_after_exp).expect("snap"),
            cached_reply: Some(b"expired-a09".to_vec()),
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: format!("es:{addr}"),
                schema_version: 1,
                payload: serde_json::to_vec(&ev_exp).expect("ev"),
            }],
            effects: Vec::new(),
        },
        receipt_ttl: None,
    })
    .await
    .expect("commit expire");
}

fn build_pitr_wal_entries(base: u64) -> Vec<ArchivedWalEntry> {
    let op_mid_kv = serde_json::to_vec(&DurableLogOp::KvPut {
        key: String::from("cfg:pitr_mid"),
        value: b"at-15s".to_vec(),
        ttl_ms: None,
        now_ms: 15_000,
        max_backward_skew_ms: None,
    })
    .expect("encode mid kv");
    let op_mid_rcpt = serde_json::to_vec(&DurableLogOp::Admit {
        address: String::from("room:pitr-mid"),
        receipt_key: String::from("rcpt:pitr:mid"),
        codec: String::from("json/v1"),
        payload: b"mid".to_vec(),
        policy: WireDeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    })
    .expect("encode mid rcpt");
    let op_late_kv = serde_json::to_vec(&DurableLogOp::KvPut {
        key: String::from("cfg:pitr_late"),
        value: b"at-22s".to_vec(),
        ttl_ms: None,
        now_ms: 22_000,
        max_backward_skew_ms: None,
    })
    .expect("encode late kv");
    let op_late_rcpt = serde_json::to_vec(&DurableLogOp::Admit {
        address: String::from("room:pitr-late"),
        receipt_key: String::from("rcpt:pitr:late"),
        codec: String::from("json/v1"),
        payload: b"late".to_vec(),
        policy: WireDeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    })
    .expect("encode late rcpt");

    vec![
        ArchivedWalEntry {
            slot: base + 1,
            timestamp_ms: 15_000,
            entries: vec![
                (DURABLE_LOG_NAMESPACE, op_mid_kv),
                (DURABLE_LOG_NAMESPACE, op_mid_rcpt),
            ],
        },
        ArchivedWalEntry {
            slot: base + 2,
            timestamp_ms: 22_000,
            entries: vec![
                (DURABLE_LOG_NAMESPACE, op_late_kv),
                (DURABLE_LOG_NAMESPACE, op_late_rcpt),
            ],
        },
    ]
}

fn assert_pitr_actor_and_receipts_at_15s(
    store: &RedbShardStore,
    slot: u64,
    addr: &str,
    expected_state: &RoomReservation,
) {
    let DurableQueryReply::OptActor(Some(actor)) = query_store(
        store,
        slot,
        &DurableQuery::Actor {
            address: addr.to_owned(),
        },
    ) else {
        panic!("expected restored actor {addr}");
    };
    assert_eq!(actor.revision, 1);
    let restored_room: RoomReservation =
        serde_json::from_slice(&actor.snapshot).expect("decode restored room");
    assert_eq!(&restored_room, expected_state);

    for (key, should_exist) in [
        ("rcpt:pitr:hold-1", true),
        ("rcpt:pitr:mid", true),
        ("rcpt:pitr:late", false),
    ] {
        let reply = query_store(
            store,
            slot,
            &DurableQuery::Receipt {
                receipt_key: String::from(key),
            },
        );
        assert_eq!(
            matches!(reply, DurableQueryReply::OptReceipt(Some(_))),
            should_exist,
            "receipt {key} presence mismatch"
        );
    }

    let DurableQueryReply::Outbox(outbox) = query_store(
        store,
        slot,
        &DurableQuery::OutboxFor {
            address: addr.to_owned(),
        },
    ) else {
        panic!("expected outbox list");
    };
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].target, "webhook:pitr-hold");
    assert_eq!(outbox[0].status, EffectStatus::Pending);

    assert!(matches!(
        query_store(
            store,
            slot,
            &DurableQuery::Schedule {
                schedule_id: String::from("timer:pitr:expire"),
            }
        ),
        DurableQueryReply::OptSchedule(Some(s)) if s.active && s.next_run_ms == 20_000
    ));
}

fn assert_pitr_kv_at_15s(store: &RedbShardStore, slot: u64) {
    assert!(matches!(
        query_store(
            store,
            slot,
            &DurableQuery::KvGet {
                key: String::from("cfg:counter"),
                now_ms: 15_000,
                max_backward_skew_ms: None,
            }
        ),
        DurableQueryReply::OptKvValue(Some(v)) if v.version == 2 && v.value == b"20"
    ));
    assert!(matches!(
        query_store(
            store,
            slot,
            &DurableQuery::KvGet {
                key: String::from("cfg:pitr_mid"),
                now_ms: 15_000,
                max_backward_skew_ms: None,
            }
        ),
        DurableQueryReply::OptKvValue(Some(v)) if v.version == 1 && v.value == b"at-15s"
    ));
    assert!(matches!(
        query_store(
            store,
            slot,
            &DurableQuery::KvGet {
                key: String::from("cfg:pitr_late"),
                now_ms: 15_000,
                max_backward_skew_ms: None,
            }
        ),
        DurableQueryReply::OptKvValue(None)
    ));
    assert!(matches!(
        query_store(
            store,
            slot,
            &DurableQuery::KvGet {
                key: String::from("cfg:ephemeral"),
                now_ms: 15_000,
                max_backward_skew_ms: None,
            }
        ),
        DurableQueryReply::OptKvValue(Some(v)) if v.value == b"live-until-18s"
    ));
    assert!(matches!(
        query_store(
            store,
            slot,
            &DurableQuery::KvGet {
                key: String::from("cfg:ephemeral"),
                now_ms: 18_000,
                max_backward_skew_ms: None,
            }
        ),
        DurableQueryReply::OptKvValue(None)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a09_rolling_cluster_upgrade_preserves_timers_outbox_receipts_and_kv_ttl() {
    let mut cluster = UpgradeCluster::start("relega-a09-upgrade").await;
    let clock = ManualClock::new(10_000);
    let addr = "room:a09-upgrade";

    let host_n1 = cluster.host(1, clock.clone(), Duration::from_secs(5));
    let kv_n1 = ClusterKvStore::new(host_n1.clone());
    let state_after_hold = seed_reservation_and_kv(
        &host_n1,
        &kv_n1,
        addr,
        "rcpt:a09:hold-1",
        "timer:a09:expire",
        "webhook:a09-hold",
    )
    .await;

    cluster.rolling_restart_voter(1).await;
    cluster.rolling_restart_voter(2).await;

    let host_n3 = cluster.host(3, clock.clone(), Duration::from_secs(5));
    let kv_n3 = ClusterKvStore::new(host_n3.clone());
    let _ = host_n3
        .claim_owner(addr, "node-3", 2)
        .await
        .expect("claim n3");

    let rcpt = host_n3
        .receipt("rcpt:a09:hold-1")
        .await
        .expect("receipt query")
        .expect("receipt present after rolling upgrade");
    assert_eq!(rcpt.seq, 1);

    let eff = host_n3
        .claim_next_effect(addr, "node-3", 2)
        .await
        .expect("claim outbox")
        .expect("outbox present after rolling upgrade");
    assert_eq!(eff.target, "webhook:a09-hold");
    host_n3
        .mark_effect_delivered(&eff.id, "node-3", 2)
        .await
        .expect("deliver outbox");

    clock.set(19_000);
    let CasOutcome::Applied(v3) = kv_n3
        .compare_and_set("cfg:counter", CasExpected::Version(Version(2)), b"30", None)
        .await
        .expect("cas after upgrade")
    else {
        panic!("expected version 2 CAS to succeed after rolling upgrade");
    };
    assert_eq!(v3, Version(3));
    assert_eq!(kv_n3.get("cfg:ephemeral").await.expect("expired kv"), None);
    let perm = kv_n3
        .get_versioned("cfg:permanent")
        .await
        .expect("perm kv")
        .expect("perm exists");
    assert_eq!(perm.version, Version(1));
    assert_eq!(perm.value, b"v1");

    clock.set(21_000);
    let due_1 = host_n3.admit_due_msg5(None).await.expect("admit due");
    assert_eq!(due_1.admitted.len(), 1);
    assert_eq!(due_1.admitted[0].admitted_seq, Some(2));
    assert!(
        host_n3
            .admit_due_msg5(None)
            .await
            .expect("second admit due")
            .admitted
            .is_empty(),
        "one-shot timer must not fire twice after rolling upgrade"
    );

    commit_expire_timer_turn(&host_n3, addr, "node-3", 2, &state_after_hold).await;
    let actor = host_n3.actor(addr).await.expect("actor").expect("exists");
    let decoded: RoomReservation = serde_json::from_slice(&actor.snapshot).expect("decode");
    assert_eq!(
        decoded.reservations.get("res-a09-1").map(|r| r.status),
        Some(ReservationStatus::Expired)
    );

    cluster.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a09_pitr_archive_restore_matches_reference_history_and_rejects_corruption() {
    let cluster = UpgradeCluster::start("relega-a09-pitr").await;
    let clock = ManualClock::new(10_000);
    let addr = "room:a09-pitr";
    let host_n1 = cluster.host(1, clock.clone(), Duration::from_secs(5));
    let kv_n1 = ClusterKvStore::new(host_n1.clone());

    let expected_state = seed_reservation_and_kv(
        &host_n1,
        &kv_n1,
        addr,
        "rcpt:pitr:hold-1",
        "timer:pitr:expire",
        "webhook:pitr-hold",
    )
    .await;

    // Capture MVCC snapshot from the authoritative shard leader (guaranteed to have applied all committed slots).
    let leader_id = cluster.voters[&1].node.known_leader(SHARD_ID).unwrap_or(1);
    let kv_leader =
        ClusterKvStore::new(cluster.host(leader_id, clock.clone(), Duration::from_secs(5)));
    let synced = kv_leader
        .get_versioned("cfg:counter")
        .await
        .expect("read cfg:counter from shard leader before snapshot")
        .expect("cfg:counter present on shard leader");
    assert_eq!(synced.version, Version(2));

    let archive_root = tempdir().expect("archive dir");
    let archive_store =
        Arc::new(LocalFsArchiveStore::open(archive_root.path()).expect("open local fs archive"));
    let mgr = ArchiveManager::new("relega-a09-pitr", archive_store);
    let snap_manifest = mgr
        .upload_shard_snapshot(cluster.voters[&leader_id].store.as_ref(), SHARD_ID, 12_000)
        .await
        .expect("upload base snapshot");
    let base = snap_manifest.base_slot;

    let wal_entries = build_pitr_wal_entries(base);
    let _ = mgr
        .upload_wal_segment(SHARD_ID, &wal_entries, 22_000)
        .await
        .expect("upload wal segment");

    let clean_dir = tempdir().expect("clean restore dir");
    let clean_store = RedbShardStore::open(clean_dir.path(), [SHARD_ID]).expect("open clean");
    let restored_slot = mgr
        .restore_shard_to_timestamp(&clean_store, SHARD_ID, 15_000)
        .await
        .expect("pitr restore to 15_000ms");
    assert_eq!(restored_slot, base + 1);

    assert_pitr_actor_and_receipts_at_15s(&clean_store, restored_slot, addr, &expected_state);
    assert_pitr_kv_at_15s(&clean_store, restored_slot);

    let snap_file = archive_root
        .path()
        .join("relega-a09-pitr")
        .join(format!("shard_{SHARD_ID}"))
        .join(format!("snap_{base:020}.bin"));
    let mut corrupted = fs::read(&snap_file).expect("read snap bin");
    corrupted[0] ^= 0xFF;
    fs::write(&snap_file, corrupted).expect("write corrupted snap");

    let bad_dir = tempdir().expect("bad restore dir");
    let bad_store = RedbShardStore::open(bad_dir.path(), [SHARD_ID]).expect("open bad");
    let err = mgr
        .restore_shard_to_timestamp(&bad_store, SHARD_ID, 15_000)
        .await
        .expect_err("corrupted snapshot must fail PITR restore");
    assert!(
        matches!(err, ArchiveError::Corrupt(_)),
        "expected ArchiveError::Corrupt, got: {err:?}"
    );

    cluster.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a09_single_node_loss_continues_and_quorum_loss_halts_writes_without_false_ack() {
    let mut cluster = UpgradeCluster::start("relega-a09-quorum").await;
    let clock = ManualClock::new(30_000);

    // Baseline commit on 3/3 healthy voters.
    let kv_n1 = ClusterKvStore::new(cluster.host(1, clock.clone(), Duration::from_secs(5)));
    assert_eq!(
        kv_n1
            .set("cfg:quorum", b"three-alive", None)
            .await
            .expect("3/3 write"),
        Version(1)
    );

    // 1. Kill voter 1 -> surviving quorum (2/3) keeps committing KV and actor turns cleanly!
    cluster.kill_voter(1).await;
    let host_n2 = cluster.host(2, clock.clone(), Duration::from_secs(5));
    let kv_n2 = ClusterKvStore::new(host_n2.clone());
    let CasOutcome::Applied(v2) = kv_n2
        .compare_and_set(
            "cfg:quorum",
            CasExpected::Version(Version(1)),
            b"two-alive",
            None,
        )
        .await
        .expect("2/3 cas must succeed")
    else {
        panic!("expected CAS to apply on surviving 2/3 quorum");
    };
    assert_eq!(v2, Version(2));
    assert!(matches!(
        host_n2
            .admit(&AdmitRequest {
                address: String::from("room:quorum-check"),
                receipt_key: String::from("rcpt:quorum:alive"),
                codec: String::from("json/v1"),
                payload: b"ok".to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 8,
            })
            .await
            .expect("2/3 admit must succeed"),
        AdmitOutcome::Accepted { seq: 1, .. }
    ));

    // 2. Kill voter 2 -> 1/3 alive (NO QUORUM!): writes MUST fail explicitly with zero false ack!
    cluster.kill_voter(2).await;
    let host_n3 = cluster.host(3, clock.clone(), Duration::from_millis(700));
    let kv_n3 = ClusterKvStore::new(host_n3.clone());

    let kv_err = kv_n3
        .set("cfg:quorum", b"unacked-no-quorum", None)
        .await
        .expect_err("1/3 minority voter MUST refuse KV writes without quorum");
    let actor_err = host_n3
        .admit(&AdmitRequest {
            address: String::from("room:quorum-check"),
            receipt_key: String::from("rcpt:quorum:no-quorum"),
            codec: String::from("json/v1"),
            payload: b"must-not-ack".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .await
        .expect_err("1/3 minority voter MUST refuse actor admit without quorum");

    assert!(!kv_err.to_string().is_empty());
    assert!(!actor_err.to_string().is_empty());

    cluster.shutdown().await;
}
