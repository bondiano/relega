//! Phase 0 / Phase 3 P0 networking, disk/`NodeGroupWal`, SWIM, wire priority, `graceful_drain`,
//! delivery, and automigration regression tests (`relega-cluster-net`).
//!
//! Each test reproduces a verified v0.4.0 defect on untouched `4d8432f`/`837cbaa`.

mod common;

use std::fs;
use std::future::{Future, ready};
use std::path::Path;
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome, Owner};
use relega_cluster_net::{
    AutoMigrationConfig, AutoMigrationController, ClusterError, ClusterNode, DeliveryId,
    DeliveryOutcome, DiskClaimLog, DiskReplicaStore, EffectReceiver, ExternalDeliveryWorker,
    Membership, MigrationCoordinatorFuture, MigrationLeaseCoordinator, MigrationLeaseOutcome,
    NodeConfig, NodeRole, PeerRecord, PeerState, ReconcileRequest, Reconciliation,
    ReconciliationAuth, RpcBody, RpcResult, TurnSample, WireFrame,
};
use tempfile::TempDir;
use tokio::time::{Instant as TokioInstant, sleep};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(5);

struct AlwaysFailLeaseCoordinator;

impl MigrationLeaseCoordinator for AlwaysFailLeaseCoordinator {
    fn acquire_lease<'a>(
        &'a self,
        _chat_key: &'a str,
        _source_node: NodeId,
        _target_node: NodeId,
        _home_node: NodeId,
        _lease_ttl: Duration,
        _cooldown: Duration,
    ) -> MigrationCoordinatorFuture<'a, Result<MigrationLeaseOutcome, ClusterError>> {
        Box::pin(async { Err(ClusterError::Unknown) })
    }

    fn finish_lease<'a>(
        &'a self,
        _chat_key: &'a str,
        _source_node: NodeId,
        _cooldown: Duration,
    ) -> MigrationCoordinatorFuture<'a, Result<(), ClusterError>> {
        Box::pin(async { Ok(()) })
    }
}

struct LoseOnceNonDedupReceiver;

impl EffectReceiver for LoseOnceNonDedupReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(&self, _id: DeliveryId, _payload: &[u8]) -> impl Future<Output = DeliveryOutcome> {
        ready(DeliveryOutcome::ResponseLost(String::from(
            "dropped after apply",
        )))
    }
}

async fn start_voters(temp: &TempDir, cluster_id: &str, shards: Vec<usize>) -> [ClusterNode; 3] {
    let pki = generate_cluster_pki(cluster_id, &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            cluster_id,
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.shards.clone_from(&shards);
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
    nodes.try_into().expect("3 voters")
}

fn dir_wal_bytes(dir: &Path) -> u64 {
    let mut total = 0_u64;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.contains("group") && s.ends_with(".wal") {
                total = total.saturating_add(entry.metadata().map_or(0, |m| m.len()));
            }
        }
    }
    total
}

#[tokio::test]
async fn node_group_wal_must_compact_and_replay_on_runtime_reattach_and_reconfig() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_voters(&temp, "p0-groupwal", vec![0, 1]).await;

    for i in 1..=20_i64 {
        let key = ChatKey::entity(55, i);
        let out = n1
            .propose(1, Command::enqueue(key, i, vec![0xAA; 128]), DEADLINE)
            .await
            .expect("admit");
        assert!(matches!(out, Outcome::Admitted(_)));
    }
    let before_compact_wal = dir_wal_bytes(&temp.path().join("n1"));
    assert!(
        before_compact_wal > 0,
        "multi-shard node must write group WAL"
    );

    let slot_before = n1.local_shard_meta(1).await.expect("meta").1;
    assert!(n1.remove_shard_runtime(1));
    n1.add_shard_runtime(1, VOTERS.to_vec())
        .await
        .expect("re-attach shard 1");
    let slot_after = n1.local_shard_meta(1).await.expect("meta after reattach").1;
    assert!(
        slot_after >= slot_before,
        "add_shard_runtime lost uncompacted NodeGroupWal slots: before={slot_before}, after={slot_after}"
    );

    for round in 0..3_i64 {
        for i in 1..=30_i64 {
            let seq = 1000 + round * 100 + i;
            let key = ChatKey::entity(56, seq);
            let _ = n1
                .propose(
                    usize::try_from(i % 2).expect("shard"),
                    Command::enqueue(key, seq, vec![0xBB; 512]),
                    DEADLINE,
                )
                .await
                .expect("write");
        }
        let s0 = n1.local_shard_meta(0).await.expect("s0").1;
        let s1 = n1.local_shard_meta(1).await.expect("s1").1;
        let _ = n1.compact_shard(0, s0, DEADLINE).await.expect("compact 0");
        let _ = n1.compact_shard(1, s1, DEADLINE).await.expect("compact 1");
    }
    let wal_after_compact = dir_wal_bytes(&temp.path().join("n1"));
    assert!(
        wal_after_compact < 24 * 1024,
        "NodeGroupWal never compacted/rotated after compacting all shards (size={wal_after_compact} bytes)"
    );

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[test]
fn cleanup_orphan_temps_must_not_delete_active_temp_of_live_process() {
    let temp = TempDir::new().expect("tempdir");
    let live_tmp = temp
        .path()
        .join(format!(".shard_0_node_1.snap.tmp.{}.99", process::id()));
    fs::write(&live_tmp, b"active-compaction-in-progress").expect("write active tmp");

    let _ = DiskReplicaStore::open(temp.path(), 1, 1, VOTERS, true, 16, 3, false).expect("open");
    assert!(
        live_tmp.exists(),
        "cleanup_orphan_temps deleted active .tmp file belonging to live PID!"
    );
}

#[tokio::test]
async fn swim_gossip_enqueue_must_not_wipe_suspicion_and_prevent_dead_promotion() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p0-swim", &VOTERS);
    let mut nodes = Vec::new();
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            "p0-swim",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.swim_probe_interval = Duration::from_millis(40);
        cfg.swim_probe_timeout = Duration::from_millis(60);
        cfg.swim_suspicion_timeout = Duration::from_millis(320);
        cfg.swim_gossip_fanout = 3;
        nodes.push(ClusterNode::start(cfg).await.expect("start"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for n in &nodes {
        for &(pid, addr) in &addrs {
            if pid != n.node_id() {
                n.connect_peer(pid, addr).await.expect("connect");
            }
        }
    }

    // Also verify the Membership state machine permits Draining -> Dead promotion.
    let m = Membership::new(
        PeerRecord {
            node_id: 1,
            boot_id: 1,
            addr: "127.0.0.1:7001".parse().expect("addr"),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 100,
            capabilities: vec![],
            zone: String::new(),
            addr_epoch: 0,
        },
        vec![1, 2, 3],
    );
    m.merge_peer(PeerRecord {
        node_id: 3,
        boot_id: 1,
        addr: "127.0.0.1:7003".parse().expect("addr"),
        role: NodeRole::Voter,
        state: PeerState::Draining,
        incarnation: 1,
        free_capacity: 0,
        capabilities: vec![],
        zone: String::new(),
        addr_epoch: 0,
    });
    let dead_rec = m
        .mark_dead(3)
        .expect("draining peer must transition to Dead");
    assert_eq!(dead_rec.state, PeerState::Dead);

    nodes[2].set_blocked_peers(&[1, 2]);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut promoted_dead = false;
    while Instant::now() < deadline {
        if nodes[0]
            .peers()
            .into_iter()
            .any(|p| p.node_id == 3 && p.state == PeerState::Dead)
        {
            promoted_dead = true;
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(
        promoted_dead,
        "unresponsive peer 3 must transition Alive -> Suspect -> Dead (swim gossip enqueue must not wipe swim_suspect_since)"
    );

    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn swim_remote_reconnect_must_not_bump_peer_incarnation_and_reject_draining() {
    // Deterministic unit check for the v0.4.0 bug where `Membership::mark_alive(remote)`
    // incremented a remote peer's `incarnation`, causing subsequent `PeerState::Draining`
    // announcements at the remote peer's real incarnation to be dropped as stale.
    let m = Membership::new(
        PeerRecord {
            node_id: 1,
            boot_id: 1,
            addr: "127.0.0.1:7101".parse().expect("addr"),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 100,
            capabilities: vec![],
            zone: String::new(),
            addr_epoch: 0,
        },
        vec![1, 2, 3],
    );
    let remote = PeerRecord {
        node_id: 3,
        boot_id: 1,
        addr: "127.0.0.1:7103".parse().expect("addr"),
        role: NodeRole::Voter,
        state: PeerState::Alive,
        incarnation: 1,
        free_capacity: 100,
        capabilities: vec![],
        zone: String::new(),
        addr_epoch: 0,
    };
    m.merge_peer(remote.clone());
    for _ in 0..4 {
        let _ = m.mark_suspect(3);
        let alive = m.mark_alive(3).expect("mark alive");
        assert_eq!(
            alive.incarnation, 1,
            "mark_alive must never bump a remote peer's SWIM incarnation"
        );
    }
    let mut draining = remote;
    draining.state = PeerState::Draining;
    draining.free_capacity = 0;
    assert!(
        m.merge_peer(draining),
        "remote peer's Draining announcement at incarnation 1 must be accepted"
    );
    assert!(
        m.snapshot()
            .into_iter()
            .any(|p| p.node_id == 3 && p.state == PeerState::Draining)
    );

    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_voters(&temp, "p0-inc", vec![0]).await;

    for _ in 0..4 {
        n1.connect_peer(3, n3.listen_addr())
            .await
            .expect("reconnect");
        sleep(Duration::from_millis(40)).await;
    }
    let inc_before_drain = n1
        .peers()
        .into_iter()
        .find(|p| p.node_id == 3)
        .map_or(0, |p| p.incarnation);
    assert_eq!(
        inc_before_drain, 1,
        "remote reconnects must not inflate peer 3 incarnation on peer 1"
    );
    let _ = n3.graceful_drain(Duration::from_millis(500)).await;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_draining = false;
    while Instant::now() < deadline {
        if n1
            .peers()
            .into_iter()
            .any(|p| p.node_id == 3 && p.state == PeerState::Draining)
        {
            saw_draining = true;
            break;
        }
        sleep(Duration::from_millis(40)).await;
    }
    assert!(
        saw_draining,
        "peer 1 must accept peer 3's Draining gossip after reconnect cycles"
    );

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[test]
fn snapshot_chunk_rpc_must_route_to_bulk_lane_not_control_lane() {
    let req = WireFrame::RpcRequest {
        req_id: 1,
        shard: 0,
        body: RpcBody::FetchSnapshotChunk {
            snapshot_id: 7,
            offset: 0,
            max_bytes: 256 * 1024,
        },
    };
    let resp = WireFrame::RpcResponse {
        req_id: 1,
        result: RpcResult::SnapshotChunk {
            snapshot_id: 7,
            base_slot: 42,
            offset: 0,
            total_bytes: 1024,
            data: vec![0_u8; 64],
            is_last: true,
        },
    };
    assert!(
        !req.is_control_priority(),
        "FetchSnapshotChunk must travel on bulk_tx, not control_tx"
    );
    assert!(
        !resp.is_control_priority(),
        "SnapshotChunk response must travel on bulk_tx, not control_tx"
    );
}

#[tokio::test]
async fn graceful_drain_must_handoff_owned_chats_on_worker_role() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p0-drain-worker", &[1, 2, 3, 4, 5]);
    let mut voters = Vec::new();
    for &id in &VOTERS {
        let cfg = NodeConfig::voter(
            "p0-drain-worker",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        voters.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let w4 = ClusterNode::start(NodeConfig::worker(
        "p0-drain-worker",
        4,
        VOTERS,
        temp.path().join("n4"),
        pki[&4].clone(),
    ))
    .await
    .expect("start w4");
    let w5 = ClusterNode::start(NodeConfig::worker(
        "p0-drain-worker",
        5,
        VOTERS,
        temp.path().join("n5"),
        pki[&5].clone(),
    ))
    .await
    .expect("start w5");

    let all = vec![
        voters[0].clone(),
        voters[1].clone(),
        voters[2].clone(),
        w4.clone(),
        w5.clone(),
    ];
    for a in &all {
        for b in &all {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect");
            }
        }
    }

    let key = ChatKey::entity(77, 1);
    let _ = w4
        .propose(
            0,
            Command::enqueue(key.clone(), 1, b"hi".to_vec()),
            DEADLINE,
        )
        .await
        .expect("admit");
    let Outcome::Owned(owner_w4) = w4
        .propose(
            0,
            Command::Claim {
                key: key.clone(),
                worker: w4.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    assert_eq!(owner_w4.worker.node, 4);

    let report = w4.graceful_drain(DEADLINE).await;
    let view = voters[0]
        .read_chat_quorum(0, key, DEADLINE)
        .await
        .expect("read after drain")
        .expect("chat view");
    assert_ne!(
        view.owner.map(|o| o.0),
        Some(4),
        "NodeRole::Worker graceful_drain MUST hand off owned chats (report={report:?})"
    );
    assert!(
        report.chats_handed_off >= 1,
        "report must count handed-off chats on worker role (report={report:?})"
    );

    for n in all {
        n.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end delivery reconcile and automigration lease failure regression test"
)]
async fn delivery_reconcile_unknown_must_not_swallow_stale_owner_and_automigrate_must_release_reservation_on_lease_err()
 {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_voters(&temp, "p0-deliv-mig", vec![0]).await;

    let key = ChatKey::entity(88, 1);
    let _ = n1
        .propose(0, Command::enqueue(key.clone(), 1, b"x".to_vec()), DEADLINE)
        .await
        .expect("admit");
    let Outcome::Owned(o1) = n1
        .propose(
            0,
            Command::Claim {
                key: key.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    let Outcome::Begun(ticket) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner: o1,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin")
    else {
        panic!("begin");
    };
    let _ = n1
        .propose(
            0,
            Command::Finish {
                ticket,
                snapshot: b"s".to_vec(),
                intents: vec![b"charge-1".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish");

    let worker = ExternalDeliveryWorker::new(
        DiskClaimLog::open(temp.path().join("claims_reconcile")).expect("claims"),
    );
    let _ = worker
        .dispatch_head(&n1, 0, key.clone(), o1, &LoseOnceNonDedupReceiver, DEADLINE)
        .await;

    let stale_owner = Owner {
        worker: n1.worker(),
        epoch: o1.epoch + 99,
    };
    let rec_res = worker
        .reconcile_unknown(
            &n1,
            ReconcileRequest {
                shard: 0,
                id: DeliveryId {
                    key: key.clone(),
                    seq: 1,
                    index: 0,
                },
                owner: stale_owner,
                decision: Reconciliation::NotDeliveredReset,
                auth: ReconciliationAuth::Authorized,
            },
            DEADLINE,
        )
        .await;
    assert!(
        rec_res.is_err(),
        "reconcile_unknown with stale owner MUST return Err instead of swallowing Outcome::Rejected(Stale)"
    );

    let key2 = ChatKey::entity(88, 2);
    let _ = n1
        .propose(
            0,
            Command::enqueue(key2.clone(), 1, b"y".to_vec()),
            DEADLINE,
        )
        .await
        .expect("admit2");
    let Outcome::Owned(o2) = n1
        .propose(
            0,
            Command::Claim {
                key: key2.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim2")
    else {
        panic!("claim2");
    };
    let cfg = AutoMigrationConfig {
        sustained_window: Duration::ZERO,
        cooldown: Duration::ZERO,
        reservation_ttl: Duration::from_secs(30),
        ..Default::default()
    };
    let ctrl =
        AutoMigrationController::new(cfg).with_coordinator(Arc::new(AlwaysFailLeaseCoordinator));
    let now = TokioInstant::now();
    ctrl.record_turn(
        &key2,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(500),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::from_millis(500),
            snapshot_bytes: 64,
            observed_at: now,
        },
    );
    let _ = ctrl
        .try_migrate(&n1, 0, key2.clone(), o2, "k2", |_| true)
        .await;
    let leaked_reservations = n2.active_reservations() + n3.active_reservations();
    assert_eq!(
        leaked_reservations, 0,
        "AutoMigrationController must release remote HandoffReservation when acquire_lease fails"
    );

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn wire_v3_and_v4_mixed_cluster_negotiates_cleanly_and_activates_v4_on_upgrade() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p0-wire-v3-v4", &VOTERS);

    // Node 1 pinned to strict Wire v3 (`3..=3`), Nodes 2 & 3 run Wire v4 (`3..=4`) with zones.
    let c1 = NodeConfig::voter(
        "p0-wire-v3-v4",
        1,
        VOTERS,
        temp.path().join("n1"),
        pki[&1].clone(),
    )
    .with_wire_version_range(3, 3);
    let c2 = NodeConfig::voter(
        "p0-wire-v3-v4",
        2,
        VOTERS,
        temp.path().join("n2"),
        pki[&2].clone(),
    )
    .with_wire_version_range(3, 4)
    .with_zone("az-a");
    let c3 = NodeConfig::voter(
        "p0-wire-v3-v4",
        3,
        VOTERS,
        temp.path().join("n3"),
        pki[&3].clone(),
    )
    .with_wire_version_range(3, 4)
    .with_zone("az-b");

    let n1 = ClusterNode::start(c1).await.expect("start n1 v3");
    let n2 = ClusterNode::start(c2).await.expect("start n2 v4");
    let n3 = ClusterNode::start(c3).await.expect("start n3 v4");

    n1.connect_peer(2, n2.listen_addr()).await.expect("1->2");
    n1.connect_peer(3, n3.listen_addr()).await.expect("1->3");
    n2.connect_peer(3, n3.listen_addr()).await.expect("2->3");
    n2.connect_peer(1, n1.listen_addr()).await.expect("2->1");
    n3.connect_peer(1, n1.listen_addr()).await.expect("3->1");
    n3.connect_peer(2, n2.listen_addr()).await.expect("3->2");

    assert_eq!(n1.peer_wire_version(2), Some(3));
    assert_eq!(n1.peer_wire_version(3), Some(3));
    assert_eq!(n2.peer_wire_version(1), Some(3));
    assert_eq!(n2.peer_wire_version(3), Some(4));
    assert_eq!(n3.peer_wire_version(2), Some(4));

    // Consensus writes and linearizable reads succeed across mixed v3 <-> v4 quorum!
    for i in 1..=10_i64 {
        let key = ChatKey::entity(91, i);
        let out = n1
            .propose(
                0,
                Command::enqueue(key.clone(), i, b"mixed-v3-v4".to_vec()),
                DEADLINE,
            )
            .await
            .expect("propose on v3");
        assert!(matches!(out, Outcome::Admitted(_)));
        let view = n3
            .read_chat_quorum(0, key, DEADLINE)
            .await
            .expect("read on v4")
            .expect("chat present");
        assert_eq!(view.inbox.len(), 1);
    }

    // Upgrade node 1 from v3 -> v4 cleanly in place (reboot on same disk) -> all links become v4!
    n1.shutdown().await;
    let c1_v4 = NodeConfig::voter(
        "p0-wire-v3-v4",
        1,
        VOTERS,
        temp.path().join("n1"),
        pki[&1].clone(),
    )
    .with_wire_version_range(3, 4)
    .with_zone("az-c");
    let n1_up = ClusterNode::start(c1_v4).await.expect("start n1 v4");
    n1_up
        .connect_peer(2, n2.listen_addr())
        .await
        .expect("1up->2");
    n1_up
        .connect_peer(3, n3.listen_addr())
        .await
        .expect("1up->3");
    assert_eq!(n1_up.peer_wire_version(2), Some(4));
    assert_eq!(n1_up.peer_wire_version(3), Some(4));
    let view = n1_up
        .read_chat_quorum(0, ChatKey::entity(91, 10), DEADLINE)
        .await
        .expect("read after upgrade")
        .expect("preserved after upgrade");
    assert_eq!(view.inbox.len(), 1);

    for n in [n1_up, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn leader_reboot_and_follower_sync_must_not_create_redirect_cycle() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p0-redirect-cycle", &[1, 2, 3, 99]);
    let mut voters = Vec::new();
    for &id in &VOTERS {
        let cfg = NodeConfig::voter(
            "p0-redirect-cycle",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        voters.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let worker = ClusterNode::start(NodeConfig::worker(
        "p0-redirect-cycle",
        99,
        VOTERS,
        temp.path().join("n99"),
        pki[&99].clone(),
    ))
    .await
    .expect("start worker");

    let [n1, n2, n3]: [ClusterNode; 3] = voters.try_into().expect("3 voters");
    let peers = [n1.clone(), n2.clone(), n3.clone(), worker.clone()];
    for a in &peers {
        for b in &peers {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect");
            }
        }
    }

    // Establish node 1 as steady leader of shard 0 so nodes 2 & 3 learn leader_hint = Some(1).
    let key = ChatKey::entity(99, 1);
    let _ = n1
        .propose(
            0,
            Command::enqueue(key.clone(), 1, b"seed".to_vec()),
            DEADLINE,
        )
        .await
        .expect("seed on leader 1");
    let _ = n1
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("warm read");

    // Shut down leader 1, advance log on {2, 3}, then reboot node 1 on the same disk so node 1
    // catches up via `Sync` -> `Learn`/`LearnRange` from a follower.
    n1.shutdown().await;
    let _ = n2
        .propose(
            0,
            Command::enqueue(key.clone(), 2, b"after".to_vec()),
            DEADLINE,
        )
        .await
        .expect("commit on {2, 3}");

    let n1_reborn = ClusterNode::start(NodeConfig::voter(
        "p0-redirect-cycle",
        1,
        VOTERS,
        temp.path().join("n1"),
        pki[&1].clone(),
    ))
    .await
    .expect("reboot n1");
    for peer in [&n2, &n3, &worker] {
        n1_reborn
            .connect_peer(peer.node_id(), peer.listen_addr())
            .await
            .expect("reborn->peer");
        peer.connect_peer(1, n1_reborn.listen_addr())
            .await
            .expect("peer->reborn");
    }
    sleep(Duration::from_millis(150)).await;

    // Worker RPCs must NEVER wedge in a NotLeader redirect cycle after leader reboot + Sync/Learn!
    let view = worker
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("worker quorum read after leader reboot")
        .expect("chat present");
    assert_eq!(view.inbox.len(), 2);

    let out = worker
        .propose(
            0,
            Command::enqueue(key, 3, b"post-reboot".to_vec()),
            DEADLINE,
        )
        .await
        .expect("worker propose after leader reboot");
    assert!(matches!(out, Outcome::Admitted(_)));

    for n in [n1_reborn, n2, n3, worker] {
        n.shutdown().await;
    }
}
