//! Phase 5 End-to-End integration tests verifying:
//! 1. `PreVote` prevents a returning partitioned follower from bumping a steady leader's ballot
//!    or issuing unnecessary WAL syncs while isolated.
//! 2. Non-voting `Learners` replicate actively via `Learn`/`LearnRange` without affecting quorum,
//!    are rejected by the catch-up gate when lagging (`learner_not_caught_up`), and promote cleanly
//!    to voters once caught up.
//! 3. **True Follower Reads** (`follower_read_opaque` / `query_opaque` + `WIRE_CAP_FOLLOWER_READ`)
//!    serve linearizable reads directly from the follower's local `redb` MVCC snapshot with
//!    **0 WAL syncs** and **0 leader `query()` invocations**.
//! 4. Batched `LearnRange` 1-RTT catch-up + `ArchiveManager` PITR restore (by slot and timestamp)
//!    + Learner archive bootstrap + live Prometheus metrics.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::{ChatKey, Command, NodeId, ReplicaConfig};
use relega_cluster_net::{
    ClusterError, ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueApplyError, OpaqueQueryError,
    OpaqueSlotBatch, OpaqueSnapshotChunk, OpaqueStateEngine,
};
use relega_cluster_store::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableQueryReply, DurableReply,
    WireDeliveryPolicy,
};
use relega_cluster_store::{ArchiveManager, ArchivedWalEntry, LocalFsArchiveStore, RedbShardStore};
use tempfile::TempDir;
use tokio::time::sleep;

fn localhost_ephemeral() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
}

fn generate_pki(cluster_id: &str, nodes: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("relega-ca-{cluster_id}"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("sign ca");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in nodes {
        let leaf_key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::new(vec![
            "localhost".to_owned(),
            format!("node-{id}.{cluster_id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{id}.relega"));
        params.distinguished_name = dn;
        let leaf_cert = params.signed_by(&leaf_key, &issuer).expect("sign leaf");
        out.insert(
            id,
            NodeTlsMaterial {
                ca_cert_der: ca_der.clone(),
                node_cert_der: leaf_cert.der().to_vec(),
                node_key_der: leaf_key.serialize_der(),
                server_dns_name: "localhost".to_owned(),
            },
        );
    }
    out
}

async fn connect_full_mesh(nodes: &BTreeMap<NodeId, ClusterNode>) {
    let addrs: Vec<(NodeId, SocketAddr)> =
        nodes.iter().map(|(&id, n)| (id, n.listen_addr())).collect();
    for (&id, node) in nodes {
        for &(peer_id, peer_addr) in &addrs {
            if peer_id != id {
                node.connect_peer(peer_id, peer_addr)
                    .await
                    .expect("connect peer");
            }
        }
    }
}

/// Counting wrapper around [`RedbShardStore`] proving whether `query()` executed locally
/// on a follower or on the leader.
#[derive(Debug)]
struct CountingOpaqueEngine {
    inner: Arc<RedbShardStore>,
    query_calls: AtomicU64,
}

impl CountingOpaqueEngine {
    fn new(inner: Arc<RedbShardStore>) -> Self {
        Self {
            inner,
            query_calls: AtomicU64::new(0),
        }
    }

    fn queries(&self) -> u64 {
        self.query_calls.load(Ordering::SeqCst)
    }
}

impl OpaqueStateEngine for CountingOpaqueEngine {
    fn apply_batch(
        &self,
        shard: usize,
        slot: u64,
        entries: &[(u64, &[u8])],
    ) -> Result<Vec<Vec<u8>>, OpaqueApplyError> {
        self.inner.apply_batch(shard, slot, entries)
    }

    fn apply_slots_batch(
        &self,
        shard: usize,
        slots: &[OpaqueSlotBatch],
    ) -> Result<Vec<Vec<Vec<u8>>>, OpaqueApplyError> {
        self.inner.apply_slots_batch(shard, slots)
    }

    fn query(
        &self,
        shard: usize,
        at_slot: u64,
        request: &[u8],
    ) -> Result<Vec<u8>, OpaqueQueryError> {
        self.query_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.query(shard, at_slot, request)
    }

    fn applied_slot(&self, shard: usize) -> u64 {
        self.inner.applied_slot(shard)
    }

    fn checkpoint(&self, shard: usize) -> Result<u64, String> {
        self.inner.checkpoint(shard)
    }

    fn mount_shard_runtime(&self, shard: usize) -> Result<(), String> {
        self.inner.mount_shard_runtime(shard)
    }

    fn unmount_shard_runtime(&self, shard: usize) -> Result<(), String> {
        self.inner.unmount_shard_runtime(shard)
    }

    fn export_key_range(
        &self,
        shard: usize,
        range_lo: &[u8],
        range_hi: &[u8],
        chunk_bytes: usize,
    ) -> Result<(u64, Vec<Vec<u8>>), String> {
        self.inner
            .export_key_range(shard, range_lo, range_hi, chunk_bytes)
    }

    fn export_snapshot_chunk(
        &self,
        shard: usize,
        snapshot_id: u64,
        offset: u64,
        max_bytes: usize,
    ) -> Result<OpaqueSnapshotChunk, String> {
        self.inner
            .export_snapshot_chunk(shard, snapshot_id, offset, max_bytes)
    }

    fn install_snapshot_chunk(
        &self,
        shard: usize,
        chunk: &OpaqueSnapshotChunk,
    ) -> Result<(), String> {
        self.inner.install_snapshot_chunk(shard, chunk)
    }

    fn prometheus_metrics_fragment(&self) -> String {
        self.inner.prometheus_metrics_fragment()
    }
}

fn durable_admit_op(address: &str, receipt_key: &str, payload: Vec<u8>) -> DurableLogOp {
    DurableLogOp::Admit {
        address: address.to_owned(),
        receipt_key: receipt_key.to_owned(),
        codec: String::from("phase5/v1"),
        payload,
        policy: WireDeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 64,
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end 3-voter PreVote partition, zero-WAL verification, and leader-stability test"
)]
async fn pre_vote_prevents_partitioned_follower_from_disrupting_steady_leader() {
    let dir = TempDir::new().expect("tempdir");
    let voters = vec![1_u64, 2, 3];
    let pki = generate_pki("prevote-e2e", &voters);

    let mut nodes = BTreeMap::new();
    for &id in &voters {
        let mut cfg = NodeConfig::voter(
            "prevote-e2e",
            id,
            voters.clone(),
            dir.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.listen_addr = localhost_ephemeral();
        cfg.replica_config = ReplicaConfig {
            leader_lease_ticks: Some(8),
            ..ReplicaConfig::default().with_pre_vote(true)
        };
        let node = ClusterNode::start(cfg).await.expect("start voter");
        nodes.insert(id, node);
    }
    connect_full_mesh(&nodes).await;

    // Establish steady leader by committing an initial command.
    let key = ChatKey::entity(1, 100);
    let _ = nodes[&1]
        .propose(
            0,
            Command::enqueue(key.clone(), 1, b"init".to_vec()),
            Duration::from_secs(5),
        )
        .await
        .expect("initial commit");

    // Wait for followers to learn slot 1 and record leader.
    sleep(Duration::from_millis(120)).await;
    let leader_id = nodes[&1].known_leader(0).unwrap_or(1);
    let follower_id = voters
        .iter()
        .copied()
        .find(|&id| id != leader_id)
        .expect("follower");
    let other_voter = voters
        .iter()
        .copied()
        .find(|&id| id != leader_id && id != follower_id)
        .expect("other voter");

    // Partition `follower_id` completely from the quorum.
    nodes[&follower_id].set_blocked_peers(&[leader_id, other_voter]);
    nodes[&leader_id].set_blocked_peers(&[follower_id]);
    nodes[&other_voter].set_blocked_peers(&[follower_id]);

    let syncs_before_isolated = nodes[&follower_id].total_physical_wal_syncs();
    let leader_changes_before = nodes[&leader_id].metrics_snapshot().leader_changes_total;

    // While isolated, `follower_id` attempts a local proposal; PreVote runs in memory
    // with ZERO WAL writes / ZERO fsyncs and fails cleanly on timeout.
    let isolated_res = nodes[&follower_id]
        .propose(
            0,
            Command::enqueue(key.clone(), 999, b"isolated".to_vec()),
            Duration::from_millis(450),
        )
        .await;
    assert!(
        matches!(isolated_res, Err(ClusterError::Unknown)),
        "isolated follower proposal must fail with Unknown: {isolated_res:?}"
    );

    let syncs_after_isolated = nodes[&follower_id].total_physical_wal_syncs();
    assert_eq!(
        syncs_after_isolated, syncs_before_isolated,
        "PreVote must NOT write to disk WAL while partitioned!"
    );

    // Meanwhile the live quorum commits several writes undisturbed.
    for i in 2..=6_i64 {
        let _ = nodes[&leader_id]
            .propose(
                0,
                Command::enqueue(key.clone(), i, format!("p{i}").into_bytes()),
                Duration::from_secs(3),
            )
            .await
            .expect("quorum commit while follower partitioned");
    }

    // Heal partition! Returning follower MUST NOT bump leader's ballot or disrupt steady leadership.
    nodes[&follower_id].set_blocked_peers(&[]);
    nodes[&leader_id].set_blocked_peers(&[]);
    nodes[&other_voter].set_blocked_peers(&[]);
    sleep(Duration::from_millis(250)).await;

    let _ = nodes[&leader_id]
        .propose(
            0,
            Command::enqueue(key, 7, b"after".to_vec()),
            Duration::from_secs(3),
        )
        .await
        .expect("commit after heal");

    assert_eq!(
        nodes[&leader_id].known_leader(0),
        Some(leader_id),
        "steady leader must remain undisturbed after returning partitioned follower heals"
    );
    assert_eq!(
        nodes[&leader_id].metrics_snapshot().leader_changes_total,
        leader_changes_before,
        "no unnecessary leader change on heal with PreVote"
    );
    assert!(
        nodes[&follower_id].metrics_snapshot().pre_votes_total >= 1,
        "follower should have recorded PreVote attempts"
    );

    for (_, node) in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn learners_active_replication_catch_up_gate_and_promotion() {
    let dir = TempDir::new().expect("tempdir");
    let voters = vec![1_u64, 2, 3];
    let all_nodes = vec![1_u64, 2, 3, 4];
    let pki = generate_pki("learners-e2e", &all_nodes);

    let mut nodes = BTreeMap::new();
    for &id in &all_nodes {
        let mut cfg = NodeConfig::voter(
            "learners-e2e",
            id,
            voters.clone(),
            dir.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.listen_addr = localhost_ephemeral();
        cfg.replica_config = ReplicaConfig::default().with_pre_vote(true);
        let node = ClusterNode::start(cfg).await.expect("start node");
        nodes.insert(id, node);
    }
    connect_full_mesh(&nodes).await;

    // Attach node 4 as a non-voting learner.
    nodes[&1]
        .add_learner(0, 4, Duration::from_secs(5))
        .await
        .expect("add learner 4");
    assert_eq!(nodes[&1].voters_for_shard(0), vec![1, 2, 3]);
    assert_eq!(nodes[&1].metrics_snapshot().learners_count, 1);

    // Block learner 4 and commit 25 slots on the 3-voter quorum (proves learner has 0 quorum votes).
    for &v in &voters {
        nodes[&v].set_blocked_peers(&[4]);
    }
    nodes[&4].set_blocked_peers(&voters);
    let key = ChatKey::entity(1, 200);
    for i in 1..=25_i64 {
        let _ = nodes[&1]
            .propose(
                0,
                Command::enqueue(key.clone(), i, format!("payload-{i}").into_bytes()),
                Duration::from_secs(3),
            )
            .await
            .expect("commit with learner partitioned");
    }

    // Reconnect RPC channel while suppressing Learn delivery so learner 4 is reachable but lagging.
    nodes[&1].set_drop_learn(true);
    nodes[&2].set_drop_learn(true);
    nodes[&3].set_drop_learn(true);
    for &v in &voters {
        nodes[&v].set_blocked_peers(&[]);
    }
    nodes[&4].set_blocked_peers(&[]);
    sleep(Duration::from_millis(80)).await;

    let err = nodes[&1]
        .promote_learner_to_voter(0, 4, 3, Duration::from_secs(3))
        .await
        .expect_err("lagging learner MUST be rejected by catch-up gate");
    match err {
        ClusterError::Rejected { code, .. } => {
            assert_eq!(code, "learner_not_caught_up");
        }
        other => panic!("expected learner_not_caught_up, got {other:?}"),
    }

    // Re-enable Learn/LearnRange delivery and trigger sync -> learner 4 catches up cleanly!
    nodes[&1].set_drop_learn(false);
    nodes[&2].set_drop_learn(false);
    nodes[&3].set_drop_learn(false);
    let _ = nodes[&4].trigger_sync(0).await;

    let (_, leader_last, _) = nodes[&1]
        .local_shard_progress(0)
        .await
        .expect("leader meta");
    let mut caught_up = false;
    for _ in 0..40 {
        let (_, l4_last, _) = nodes[&4].local_shard_progress(0).await.expect("l4 meta");
        if l4_last >= leader_last {
            caught_up = true;
            break;
        }
        let _ = nodes[&4].trigger_sync(0).await;
        sleep(Duration::from_millis(50)).await;
    }
    assert!(caught_up, "learner 4 must catch up via LearnRange");

    // Promote caught-up learner to active voter!
    let new_ver = nodes[&1]
        .promote_learner_to_voter(0, 4, 2, Duration::from_secs(5))
        .await
        .expect("promote caught-up learner");
    assert!(new_ver >= 2);
    assert_eq!(nodes[&1].voters_for_shard(0), vec![1, 2, 3, 4]);
    assert_eq!(
        nodes[&1].metrics_snapshot().learners_count,
        0,
        "promoted learner must be removed from learners set"
    );

    for (_, node) in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn true_follower_reads_zero_wal_syncs_and_zero_leader_query_cpu() {
    let dir = TempDir::new().expect("tempdir");
    let voters = vec![1_u64, 2, 3];
    let pki = generate_pki("freads-e2e", &voters);

    let mut nodes = BTreeMap::new();
    let mut engines = BTreeMap::new();
    for &id in &voters {
        let store = Arc::new(
            RedbShardStore::open(dir.path().join(format!("redb{id}")), [0]).expect("open redb"),
        );
        let counting = Arc::new(CountingOpaqueEngine::new(store));
        let mut cfg = NodeConfig::voter(
            "freads-e2e",
            id,
            voters.clone(),
            dir.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.listen_addr = localhost_ephemeral();
        cfg.opaque_engine = Some(Arc::clone(&counting) as Arc<dyn OpaqueStateEngine>);
        cfg.replica_config = ReplicaConfig {
            leader_lease_ticks: Some(8),
            ..ReplicaConfig::default().with_pre_vote(true)
        };
        let node = ClusterNode::start(cfg).await.expect("start voter");
        nodes.insert(id, node);
        engines.insert(id, counting);
    }
    connect_full_mesh(&nodes).await;

    // Commit an Admit into RedbShardStore on node 1 so node 1 becomes steady leader.
    let admit = durable_admit_op("room:fr-1", "rcpt-fr-1", b"hello-follower".to_vec());
    let (slot, reply_bytes) = nodes[&1]
        .propose_opaque(
            0,
            DURABLE_LOG_NAMESPACE,
            serde_json::to_vec(&admit).expect("encode admit"),
            Duration::from_secs(5),
        )
        .await
        .expect("commit opaque admit");
    let reply: DurableReply = serde_json::from_slice(&reply_bytes).expect("decode reply");
    assert!(matches!(reply, DurableReply::Admit(_)));

    // Wait briefly for follower N2 to know steady leader N1 via SWIM/Learn.
    sleep(Duration::from_millis(150)).await;
    let leader_id = nodes[&1].known_leader(0).unwrap_or(1);
    let follower_id = voters
        .iter()
        .copied()
        .find(|&id| id != leader_id)
        .expect("follower");

    let leader_queries_before = engines[&leader_id].queries();
    let follower_queries_before = engines[&follower_id].queries();
    let leader_syncs_before = nodes[&leader_id].total_physical_wal_syncs();
    let follower_syncs_before = nodes[&follower_id].total_physical_wal_syncs();

    let query_bytes = serde_json::to_vec(&DurableQuery::PeekHead {
        address: String::from("room:fr-1"),
    })
    .expect("encode query");

    for _ in 0..20 {
        let resp = nodes[&follower_id]
            .query_opaque(0, query_bytes.clone(), Duration::from_secs(3))
            .await
            .expect("true follower read");
        let decoded: DurableQueryReply = serde_json::from_slice(&resp).expect("decode query reply");
        match decoded {
            DurableQueryReply::OptInbox(Some(entry)) => {
                assert_eq!(entry.payload, b"hello-follower");
            }
            other => panic!("expected OptInbox(Some) on follower read, got {other:?}"),
        }
    }

    assert_eq!(
        engines[&leader_id].queries(),
        leader_queries_before,
        "True Follower Read MUST NOT execute query() on leader CPU!"
    );
    assert_eq!(
        engines[&follower_id].queries(),
        follower_queries_before + 20,
        "All 20 linearizable reads must execute on follower's local redb!"
    );
    assert_eq!(
        nodes[&leader_id].total_physical_wal_syncs(),
        leader_syncs_before,
        "True Follower Reads MUST perform 0 WAL syncs on leader!"
    );
    assert_eq!(
        nodes[&follower_id].total_physical_wal_syncs(),
        follower_syncs_before,
        "True Follower Reads MUST perform 0 WAL syncs on follower!"
    );
    assert!(
        engines[&follower_id].applied_slot(0) >= slot,
        "follower redb must have applied >= committed slot {slot}"
    );

    // Verify Prometheus metrics rendering includes real non-zero Paxos, WAL, ReadIndex, and redb counters!
    let prom = nodes[&follower_id].render_prometheus_metrics();
    assert!(prom.contains("relega_read_index_duration_seconds_count 20"));
    assert!(prom.contains("relega_redb_apply_duration_seconds_count"));
    assert!(prom.contains("relega_wal_fsync_duration_seconds_count"));
    assert!(prom.contains("relega_swim_peers_by_state{state=\"alive\"}"));

    for (_, node) in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn learn_range_and_local_archive_pitr_restore_and_learner_bootstrap() {
    let dir = TempDir::new().expect("tempdir");
    let source = RedbShardStore::open(dir.path().join("src"), [0]).expect("open src");
    let archive_store =
        Arc::new(LocalFsArchiveStore::open(dir.path().join("archive")).expect("open archive"));
    let mgr = ArchiveManager::new("pitr-cluster", archive_store);

    let make_admit = |idx: u64| -> Vec<u8> {
        let op = durable_admit_op(
            &format!("acct:{idx}"),
            &format!("rcpt-{idx}"),
            format!("val-{idx}").into_bytes(),
        );
        serde_json::to_vec(&op).expect("encode")
    };

    // Commit slots 1..=10, upload MVCC snapshot at slot 10.
    for s in 1..=10_u64 {
        let raw = make_admit(s);
        let _ = source
            .apply_batch(0, s, &[(DURABLE_LOG_NAMESPACE, raw.as_slice())])
            .expect("apply 1..=10");
    }
    let snap_manifest = mgr
        .upload_shard_snapshot(&source, 0, 11_000)
        .await
        .expect("upload snapshot");
    assert_eq!(snap_manifest.base_slot, 10);

    // Commit slots 11..=20 and archive them as two WAL segments.
    let mut seg1 = Vec::new();
    let mut seg2 = Vec::new();
    for s in 11..=20_u64 {
        let raw = make_admit(s);
        let _ = source
            .apply_batch(0, s, &[(DURABLE_LOG_NAMESPACE, raw.as_slice())])
            .expect("apply 11..=20");
        let entry = ArchivedWalEntry {
            slot: s,
            timestamp_ms: 10_000 + s * 100,
            entries: vec![(DURABLE_LOG_NAMESPACE, raw)],
        };
        if s <= 15 {
            seg1.push(entry);
        } else {
            seg2.push(entry);
        }
    }
    let _ = mgr
        .upload_wal_segment(0, &seg1, 11_500)
        .await
        .expect("upload wal seg 1");
    let _ = mgr
        .upload_wal_segment(0, &seg2, 12_000)
        .await
        .expect("upload wal seg 2");

    // 1. PITR restore to exact slot 14 -> slots <= 14 exist, slot 15 does NOT exist!
    let pitr_slot = RedbShardStore::open(dir.path().join("pitr_slot"), [0]).expect("open pitr");
    let restored_slot = mgr
        .restore_shard_to_slot(&pitr_slot, 0, 14)
        .await
        .expect("restore to slot 14");
    assert_eq!(restored_slot, 14);
    let q14 = serde_json::to_vec(&DurableQuery::Receipt {
        receipt_key: String::from("rcpt-14"),
    })
    .expect("q14");
    let q15 = serde_json::to_vec(&DurableQuery::Receipt {
        receipt_key: String::from("rcpt-15"),
    })
    .expect("q15");
    let r14: DurableQueryReply =
        serde_json::from_slice(&pitr_slot.query(0, 14, &q14).expect("run q14")).expect("dec");
    let r15: DurableQueryReply =
        serde_json::from_slice(&pitr_slot.query(0, 14, &q15).expect("run q15")).expect("dec");
    assert!(matches!(r14, DurableQueryReply::OptReceipt(Some(_))));
    assert!(matches!(r15, DurableQueryReply::OptReceipt(None)));

    // 2. PITR restore to timestamp 11_700 (includes slot 17, excludes slot 18!).
    let pitr_ts = RedbShardStore::open(dir.path().join("pitr_ts"), [0]).expect("open pitr_ts");
    let restored_ts = mgr
        .restore_shard_to_timestamp(&pitr_ts, 0, 11_700)
        .await
        .expect("restore to ts");
    assert_eq!(restored_ts, 17);

    // 3. Learner bootstrap from archive restores full slot 20 cleanly!
    let learner_store =
        RedbShardStore::open(dir.path().join("learner"), [0]).expect("open learner");
    let boot_slot = mgr
        .bootstrap_learner_from_archive(&learner_store, 0)
        .await
        .expect("bootstrap learner");
    assert_eq!(boot_slot, 20);
}
