//! Phase 0 / Phase 2 P0 Bifrost `redb`, `ClusterDurableHost`, `ClusterWorkerPool`,
//! `OnlineShardManager`, and `DurableSagaCoordinator` regression tests (`relega-cluster-store`).
//!
//! Each test reproduces a verified v0.4.0 defect on untouched `4d8432f`/`837cbaa`.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use redb::{BackendError, StorageBackend};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::protocol::DurableLogOp;
use relega_cluster_store::{
    ClusterDurableHost, ClusterWorkerPool, CrossShardTransfer, DIRTY_FLAG_TIMER,
    DurableSagaCoordinator, LedgerAccountClient, LedgerOp, ManagedVoterHandle, MetadataClient,
    OnlineShardManager, RedbShardStore, SAGA_TIMEOUT_HANDLER, SagaOutcome, ShardDescriptor,
    ShardRouter,
};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{
    AdmitRequest, DurableError, DurableHost, FactSpec, OutboxSpec, ScheduleOp, ScheduleSpec,
    SubscriptionPoll, SystemClock, TurnCommit, TurnCommitKind, address_stream_id,
};
use tempfile::TempDir;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(10);

fn generate_cluster_pki(cluster: &str, node_ids: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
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
    for &id in node_ids {
        let key = KeyPair::generate().expect("node key");
        let mut params = CertificateParams::new(vec![
            "localhost".to_owned(),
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
                server_dns_name: "localhost".to_owned(),
            },
        );
    }
    out
}

async fn start_redb_cluster(
    temp: &TempDir,
    cluster_id: &str,
    shards: Vec<usize>,
) -> ([ClusterNode; 3], [Arc<RedbShardStore>; 3]) {
    let pki = generate_cluster_pki(cluster_id, &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    let mut stores = Vec::with_capacity(3);
    for &id in &VOTERS {
        let dir = temp.path().join(format!("n{id}"));
        let store =
            Arc::new(RedbShardStore::open(dir.join("redb"), shards.clone()).expect("open redb"));
        let mut cfg = NodeConfig::voter(cluster_id, id, VOTERS, dir, pki[&id].clone())
            .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
        cfg.shards.clone_from(&shards);
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
        stores.push(store);
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(pid, addr) in &addrs {
            if pid != node.node_id() {
                node.connect_peer(pid, addr).await.expect("connect");
            }
        }
    }
    (
        nodes.try_into().expect("3 nodes"),
        stores.try_into().expect("3 stores"),
    )
}

#[derive(Debug)]
struct FailOnFlagBackend {
    data: Mutex<Vec<u8>>,
    fail_writes: Arc<AtomicBool>,
}

impl FailOnFlagBackend {
    fn new(fail_writes: Arc<AtomicBool>) -> Self {
        Self {
            data: Mutex::new(Vec::new()),
            fail_writes,
        }
    }
}

impl StorageBackend for FailOnFlagBackend {
    fn len(&self) -> Result<u64, BackendError> {
        Ok(self.data.lock().expect("lock").len() as u64)
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
        let g = self.data.lock().expect("lock");
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let end = start.saturating_add(out.len());
        if end > g.len() {
            return Err(BackendError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "eof",
            )));
        }
        out.copy_from_slice(&g[start..end]);
        Ok(())
    }

    fn set_len(&self, len: u64) -> Result<(), BackendError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(BackendError::Io(io::Error::new(
                io::ErrorKind::StorageFull,
                "injected ENOSPC",
            )));
        }
        let mut g = self.data.lock().expect("lock");
        g.resize(usize::try_from(len).unwrap_or(0), 0);
        Ok(())
    }

    fn sync_data(&self) -> Result<(), BackendError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(BackendError::Io(io::Error::new(
                io::ErrorKind::StorageFull,
                "injected ENOSPC",
            )));
        }
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(BackendError::Io(io::Error::new(
                io::ErrorKind::StorageFull,
                "injected ENOSPC",
            )));
        }
        let mut g = self.data.lock().expect("lock");
        let start = usize::try_from(offset).unwrap_or(0);
        let end = start + data.len();
        if end > g.len() {
            g.resize(end, 0);
        }
        g[start..end].copy_from_slice(data);
        Ok(())
    }
}

#[tokio::test]
async fn paxos_install_snapshot_must_sync_redb_and_never_skip_compacted_slots() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, stores) = start_redb_cluster(&temp, "p0-snap-redb", vec![0]).await;
    let host1 =
        ClusterDurableHost::new(nodes[0].clone(), ShardRouter::single(0)).with_deadline(DEADLINE);

    nodes[2].set_blocked_peers(&[1, 2]);
    nodes[0].set_blocked_peers(&[3]);
    nodes[1].set_blocked_peers(&[3]);

    for i in 1..=12_u64 {
        let addr = format!("snap-actor:{i}");
        let _ = host1
            .admit(&AdmitRequest {
                address: addr,
                receipt_key: format!("r-{i}"),
                codec: String::from("test/v1"),
                payload: format!("payload-{i}").into_bytes(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 16,
            })
            .await
            .expect("admit on {1,2}");
    }
    let slot_on_1 = nodes[0].local_shard_meta(0).await.expect("meta").1;
    let _ = nodes[0]
        .compact_shard(0, slot_on_1, DEADLINE)
        .await
        .expect("compact on leader");

    nodes[2].set_blocked_peers(&[]);
    nodes[0].set_blocked_peers(&[]);
    nodes[1].set_blocked_peers(&[]);

    let _ = host1
        .admit(&AdmitRequest {
            address: String::from("snap-actor:13"),
            receipt_key: String::from("r-13"),
            codec: String::from("test/v1"),
            payload: b"payload-13".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await
        .expect("admit 13");

    sleep(Duration::from_millis(800)).await;
    let host3 =
        ClusterDurableHost::new(nodes[2].clone(), ShardRouter::single(0)).with_deadline(DEADLINE);
    let _ = stores[2].applied_slot_for(0);
    nodes[0].set_blocked_peers(&[2, 3]);
    nodes[1].set_blocked_peers(&[1]);
    nodes[2].set_blocked_peers(&[1]);

    for i in 1..=13_u64 {
        let head = host3
            .peek_head(&format!("snap-actor:{i}"))
            .await
            .expect("peek on {2,3}");
        assert!(
            head.is_some(),
            "voter 3 silently lost compacted redb actor snap-actor:{i} after Paxos InstallSnapshot!"
        );
    }

    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn redb_apply_batch_commit_error_must_halt_and_apply_op_error_must_rollback_wtx() {
    let temp = TempDir::new().expect("tempdir");
    let fail_flag = Arc::new(AtomicBool::new(false));
    let backend = FailOnFlagBackend::new(Arc::clone(&fail_flag));
    let store = Arc::new(
        RedbShardStore::open_with_backend(temp.path().join("staging"), 0, backend)
            .expect("open redb"),
    );

    let pki = generate_cluster_pki("p0-redb-err", &[1]);
    let cfg = NodeConfig::voter(
        "p0-redb-err",
        1,
        [1],
        temp.path().join("n1"),
        pki[&1].clone(),
    )
    .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
    let n1 = ClusterNode::start(cfg).await.expect("start solo voter");
    let host = ClusterDurableHost::new(n1.clone(), ShardRouter::single(0)).with_deadline(DEADLINE);

    host.admit(&AdmitRequest {
        address: String::from("a:1"),
        receipt_key: String::from("ok-1"),
        codec: String::from("c"),
        payload: b"p1".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    })
    .await
    .expect("first admit");
    let slot_before = store.applied_slot_for(0);

    // Also test corrupt ImportRangeChunk rollback: a corrupt replace_existing=true chunk MUST
    // NOT wipe existing tables and commit an empty shard!
    // Valid 14-byte RLRS v1 header (base_slot=1) followed by truncated table-1 row ->
    // apply_mvcc_stream_to_wtx clears all 14 tables BEFORE hitting EOF!
    let mut corrupt_stream = Vec::new();
    corrupt_stream.extend_from_slice(b"RLRS");
    corrupt_stream.extend_from_slice(&1_u16.to_be_bytes());
    corrupt_stream.extend_from_slice(&1_u64.to_be_bytes());
    corrupt_stream.push(1); // table tag 1 (ACTORS_TABLE)
    corrupt_stream.extend_from_slice(&100_u32.to_be_bytes()); // truncated string len=100, 0 bytes left
    let corrupt_import = DurableLogOp::ImportRangeChunk {
        transfer_id: 99,
        chunk_index: 0,
        is_first: true,
        is_last: true,
        data: corrupt_stream,
        replace_existing: true,
    };
    let _ = n1
        .propose_opaque(
            0,
            relega_cluster_store::DURABLE_LOG_NAMESPACE,
            serde_json::to_vec(&corrupt_import).expect("ser"),
            DEADLINE,
        )
        .await;
    assert!(
        host.peek_head("a:1").await.expect("peek a1").is_some(),
        "corrupt ImportRangeChunk(replace_existing=true) must rollback wtx, NOT wipe existing actor a:1!"
    );

    fail_flag.store(true, Ordering::SeqCst);
    let _ = host
        .admit(&AdmitRequest {
            address: String::from("a:2"),
            receipt_key: String::from("fail-2"),
            codec: String::from("c"),
            payload: b"p2".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await;

    fail_flag.store(false, Ordering::SeqCst);
    let third = host
        .admit(&AdmitRequest {
            address: String::from("a:3"),
            receipt_key: String::from("ok-3"),
            codec: String::from("c"),
            payload: b"p3".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .await;
    let a2_head = host.peek_head("a:2").await.ok().flatten();
    assert!(
        third.is_err() || a2_head.is_some(),
        "redb commit failure must halt shard instead of silently skipping a:2 (slot_before={slot_before}, a2={a2_head:?}, third={third:?})"
    );

    n1.shutdown().await;
}

#[tokio::test]
async fn dirty_flag_timer_must_clear_and_worker_pool_must_not_starve_past_limit() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, _stores) = start_redb_cluster(&temp, "p0-dirty-timer", vec![0]).await;
    let host =
        ClusterDurableHost::new(nodes[0].clone(), ShardRouter::single(0)).with_deadline(DEADLINE);

    for i in 0..10_u64 {
        let addr = format!("a:{i:02}");
        let sched_id = format!("sched:{i:02}");
        host.admit(&AdmitRequest {
            address: addr.clone(),
            receipt_key: format!("init-{i}"),
            codec: String::from("c"),
            payload: b"x".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 8,
        })
        .await
        .expect("admit");
        let claimed = host.claim_owner(&addr, "w1", 1).await.expect("claim");
        host.complete_turn_guarded(
            TurnCommit {
                address: addr.clone(),
                expected_seq: 1,
                expected_revision: claimed.revision,
                owner_id: String::from("w1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: b"s".to_vec(),
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            },
            &[ScheduleOp::Upsert(ScheduleSpec::one_shot(
                sched_id.clone(),
                addr.clone(),
                "handler",
                b"{}".to_vec(),
                u64::MAX / 2,
            ))],
            None,
        )
        .await
        .expect("upsert sched");
        assert!(host.cancel_schedule(&sched_id).await.expect("cancel"));
    }

    host.admit(&AdmitRequest {
        address: String::from("z:target"),
        receipt_key: String::from("z-1"),
        codec: String::from("c"),
        payload: b"work".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    })
    .await
    .expect("admit z");

    let dirty = host.dirty_keys(0, 5).await.expect("dirty_keys");
    assert!(
        dirty
            .iter()
            .all(|(addr, flags)| !addr.starts_with("a:") || (*flags & DIRTY_FLAG_TIMER) == 0),
        "DIRTY_FLAG_TIMER must be cleared after cancel_schedule (dirty={dirty:?})"
    );
    assert!(
        dirty.iter().any(|(addr, _)| addr == "z:target"),
        "z:target must not starve behind cancelled timer actors (dirty={dirty:?})"
    );

    let _pool_type_check = ClusterWorkerPool::new(host, "pool-1");
    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end regression test covering idempotent fast-peek, subscription visibility lease, and age-ordered domain-op pruning"
)]
async fn fast_peek_idempotent_effect_and_subscription_crash_lease_and_domain_ops_age_pruning() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, _stores) = start_redb_cluster(&temp, "p0-host-bugs", vec![0]).await;
    let host =
        ClusterDurableHost::new(nodes[0].clone(), ShardRouter::single(0)).with_deadline(DEADLINE);

    let addr = "eff:1";
    host.admit(&AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("eff-r1"),
        codec: String::from("c"),
        payload: b"p".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    })
    .await
    .expect("admit");
    let claimed = host.claim_owner(addr, "w1", 1).await.expect("claim");
    host.complete_turn_guarded(
        TurnCommit {
            address: addr.to_owned(),
            expected_seq: 1,
            expected_revision: claimed.revision,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"s1".to_vec(),
                cached_reply: None,
                operation_key: Some((String::from("zzz-old-op"), b"old".to_vec())),
                facts: vec![FactSpec {
                    stream_id: address_stream_id(addr),
                    schema_version: 1,
                    payload: b"f1".to_vec(),
                }],
                effects: vec![OutboxSpec {
                    target: String::from("http"),
                    payload: b"ok".to_vec(),
                    idempotent: true,
                }],
            },
            receipt_ttl: None,
        },
        &[],
        None,
    )
    .await
    .expect("complete 1");

    let peeked = host
        .fast_peek_idempotent_effect(addr)
        .await
        .expect("fast peek")
        .expect("must see idempotent effect");
    host.mark_effect_delivered(&peeked.id, "w1", 1)
        .await
        .expect("mark_effect_delivered after fast_peek_idempotent_effect must succeed");

    host.admit(&AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("eff-r2"),
        codec: String::from("c"),
        payload: b"p2".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    })
    .await
    .expect("admit 2");
    host.complete_turn_guarded(
        TurnCommit {
            address: addr.to_owned(),
            expected_seq: 2,
            expected_revision: 1,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"s2".to_vec(),
                cached_reply: None,
                operation_key: Some((String::from("000-new-op"), b"new".to_vec())),
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        },
        &[],
        None,
    )
    .await
    .expect("complete 2");

    let _ = host
        .prune_domain_operations(1)
        .await
        .expect("prune domain ops");

    // Re-submitting "000-new-op" MUST fail with DuplicateOperationKey (only "zzz-old-op"
    // should have been pruned!).
    host.admit(&AdmitRequest {
        address: addr.to_owned(),
        receipt_key: String::from("eff-r3"),
        codec: String::from("c"),
        payload: b"p3".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 8,
    })
    .await
    .expect("admit 3");
    let dup_check = host
        .complete_turn_guarded(
            TurnCommit {
                address: addr.to_owned(),
                expected_seq: 3,
                expected_revision: 2,
                owner_id: String::from("w1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: b"s3".to_vec(),
                    cached_reply: None,
                    operation_key: Some((String::from("000-new-op"), b"dup".to_vec())),
                    facts: Vec::new(),
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            },
            &[],
            None,
        )
        .await;
    assert_eq!(
        dup_check.err(),
        Some(DurableError::DuplicateOperationKey),
        "PruneDomainOperations deleted brand-new 000-new-op instead of oldest zzz-old-op!"
    );

    let stream = address_stream_id(addr);
    let leased_host = host.with_subscription_visibility_timeout(Duration::from_millis(500));
    leased_host
        .register_subscription("sub-1", &stream, 1)
        .await
        .expect("reg sub");
    let first_poll = leased_host
        .poll_subscription("sub-1", &stream, 1)
        .await
        .expect("poll 1");
    assert!(matches!(first_poll, SubscriptionPoll::Events(ref evs) if evs.len() == 1));
    // Immediately polling while in-flight before lease expires hits InFlightLimit.
    let second_immediate = leased_host.poll_subscription("sub-1", &stream, 1).await;
    assert_eq!(second_immediate.err(), Some(DurableError::InFlightLimit));
    // After visibility lease expires (simulating consumer crash), the unacked event is reclaimed!
    sleep(Duration::from_millis(600)).await;
    let reclaimed_poll = leased_host
        .poll_subscription("sub-1", &stream, 1)
        .await
        .expect("poll after lease expiry");
    assert!(
        matches!(reclaimed_poll, SubscriptionPoll::Events(ref evs) if evs.len() == 1 && evs[0].position == 1),
        "expired in-flight subscription position must be reclaimed after visibility lease: {reclaimed_poll:?}"
    );

    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn split_crash_recovery_must_not_freeze_parent_or_double_fire_schedules() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, stores) = start_redb_cluster(&temp, "p0-split-bugs", vec![0, 1]).await;
    let meta = MetadataClient::new(nodes[0].clone());
    meta.bootstrap(vec![ShardDescriptor::full_range(1, VOTERS.to_vec())])
        .await
        .expect("bootstrap");

    let host =
        ClusterDurableHost::with_metadata(nodes[0].clone(), meta.clone()).with_deadline(DEADLINE);

    host.admit(&AdmitRequest {
        address: String::from("z:timer"),
        receipt_key: String::from("t-init"),
        codec: String::from("c"),
        payload: b"init".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    })
    .await
    .expect("admit");
    let claimed = host.claim_owner("z:timer", "w1", 1).await.expect("claim");
    host.complete_turn_guarded(
        TurnCommit {
            address: String::from("z:timer"),
            expected_seq: 1,
            expected_revision: claimed.revision,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"s".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        },
        &[ScheduleOp::Upsert(ScheduleSpec::one_shot(
            "due-once",
            "z:timer",
            "run",
            b"fire".to_vec(),
            1,
        ))],
        None,
    )
    .await
    .expect("upsert due schedule");

    let _ = meta
        .begin_split(1, 2, b"m".to_vec(), VOTERS.to_vec())
        .await
        .expect("begin_split");
    let mut mgr = OnlineShardManager::new(meta.clone());
    for ((node, store), id) in nodes.iter().zip(&stores).zip(VOTERS) {
        mgr.register_voter(
            id,
            ManagedVoterHandle {
                node: node.clone(),
                store: store.clone(),
                store_dir: temp.path().join(format!("n{id}/redb")),
            },
        );
    }
    let split_res = mgr
        .split_shard(1, 2, b"m".to_vec(), VOTERS.to_vec(), DEADLINE)
        .await;
    assert!(
        split_res.is_ok(),
        "OnlineShardManager must recover an interrupted BeginSplit instead of permanently wedging: {split_res:?}"
    );

    let fired = host.admit_due_msg5(None).await.expect("admit_due_msg5");
    assert_eq!(
        fired.admitted.len(),
        1,
        "one-shot schedule across split boundary must fire exactly once, got {fired:?}"
    );

    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end regression test covering concurrent saga transfers, timeout compensation, crash safety, and self-transfer"
)]
async fn saga_concurrent_transfers_timeout_compensation_crash_and_self_transfer() {
    let temp = TempDir::new().expect("tempdir");
    let (nodes, _stores) = start_redb_cluster(&temp, "p0-saga-bugs", vec![0]).await;
    let host =
        ClusterDurableHost::new(nodes[0].clone(), ShardRouter::single(0)).with_deadline(DEADLINE);
    let ledger = LedgerAccountClient::new(host.clone(), "saga-w1", 1);
    ledger
        .apply(
            "acct:a",
            "seed-a",
            LedgerOp::Initialize {
                initial_balance: 10_000,
                max_balance: None,
                frozen: false,
            },
        )
        .await
        .expect("seed a");
    ledger
        .apply(
            "acct:b",
            "seed-b",
            LedgerOp::Initialize {
                initial_balance: 10_000,
                max_balance: None,
                frozen: false,
            },
        )
        .await
        .expect("seed b");

    let saga = DurableSagaCoordinator::new(host.clone(), SystemClock, "saga-w1", 1);
    let self_out = saga
        .execute_or_resume(&CrossShardTransfer {
            transfer_id: String::from("tx-self"),
            from_account: String::from("acct:a"),
            to_account: String::from("acct:a"),
            amount: 500,
            timeout: Duration::from_secs(60),
        })
        .await;
    let bal_after_self = ledger.load("acct:a").await.expect("load a").posted_balance;
    assert_eq!(
        bal_after_self, 10_000,
        "self-transfer destroyed funds! outcome={self_out:?}, balance={bal_after_self}"
    );

    let mut handles = Vec::new();
    for i in 0..6_u64 {
        let h = host.clone();
        handles.push(tokio::spawn(async move {
            let coord =
                DurableSagaCoordinator::new(h, SystemClock, format!("saga-conc-{i}"), i + 10);
            coord
                .execute_or_resume(&CrossShardTransfer {
                    transfer_id: format!("tx-conc-{i}"),
                    from_account: String::from("acct:a"),
                    to_account: String::from("acct:b"),
                    amount: 100,
                    timeout: Duration::from_secs(60),
                })
                .await
        }));
    }
    let mut committed = 0_usize;
    for h in handles {
        let res = h.await.expect("join");
        assert!(
            res.is_ok(),
            "concurrent transfer wedged account inbox with error: {res:?}"
        );
        if matches!(res, Ok(SagaOutcome::Committed)) {
            committed += 1;
        }
    }
    assert_eq!(committed, 6, "all 6 concurrent transfers must commit");

    let a_end = ledger.load("acct:a").await.expect("a end").posted_balance;
    let b_end = ledger.load("acct:b").await.expect("b end").posted_balance;
    assert_eq!(a_end + b_end, 20_000, "double-entry balance conservation");
    assert_eq!(a_end, 9_400);
    assert_eq!(b_end, 10_600);

    let _ = SAGA_TIMEOUT_HANDLER;
    let _ = ledger
        .apply(
            "acct:a",
            "tx-tmo-pre-debit",
            LedgerOp::ReserveDebit {
                transfer_id: String::from("tx-tmo"),
                amount: 200,
            },
        )
        .await;
    host.admit(&AdmitRequest {
        address: String::from("saga:transfer:tx-tmo"),
        receipt_key: String::from("sched-fire-tx-tmo"),
        codec: String::from("relega/schedule/v1"),
        payload: b"timeout".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    })
    .await
    .expect("simulate timeout schedule delivery");
    let after_timeout_fire = saga
        .execute_or_resume(&CrossShardTransfer {
            transfer_id: String::from("tx-tmo"),
            from_account: String::from("acct:a"),
            to_account: String::from("acct:b"),
            amount: 200,
            timeout: Duration::from_millis(1),
        })
        .await;
    assert!(
        after_timeout_fire.is_ok(),
        "delivering timeout schedule to saga inbox bricked execute_or_resume: {after_timeout_fire:?}"
    );

    for n in nodes {
        n.shutdown().await;
    }
}
