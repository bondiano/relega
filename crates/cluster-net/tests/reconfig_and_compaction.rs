//! Live TCP+mTLS + real-disk tests for Joint Consensus voter reconfiguration
//! (`3 -> 3` replacement, `3 -> 5` scaling, `5 -> 3` shrinking), alive evicted-voter
//! `"not_voter"` + worker failover, `Joint` dual-majority blocking & restart, consensus-log
//! compaction with wire-chunked `InstallSnapshot` catch-up, real OS process crash boundaries
//! preserving voting metadata (`counter`, `promised`, `accepted`), and forged `InstallSnapshot` security rejections.

mod common;

use std::collections::VecDeque;
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command as OsCommand;
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::codec::{DEFAULT_MAX_BYTES, decode_durable, encode_command, encode_message};
use relega_cluster::{
    Action, Ballot, ChatKey, Command, Event, Machine, Message, NodeId, Outcome, Owner,
    PartitionSnapshot, ProposalId, Rejection, Replica, VoterConfig, Worker,
};
use relega_cluster_net::tls::{build_client_config, peer_server_name};
use relega_cluster_net::wire::{
    DEFAULT_MAX_FRAME_BYTES, DEFAULT_WIRE_CAPABILITIES, MAX_SUPPORTED_WIRE_VERSION,
    MIN_SUPPORTED_WIRE_VERSION, RpcBody, RpcResult, WIRE_VERSION, WireFrame, read_frame,
    write_frame,
};
use relega_cluster_net::{
    ClusterError, ClusterNode, DiskCrashPoint, DiskReplicaStore, NodeConfig, NodeRole,
    NodeTlsMaterial, PeerState,
};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio::time::sleep;
use tokio_rustls::TlsConnector;

const DEADLINE: Duration = Duration::from_secs(5);

async fn wait_for_slot(node: &ClusterNode, shard: usize, min_slot: u64) {
    for _ in 0..80 {
        let _ = node.trigger_sync(shard).await;
        if let Ok((_, last, _, _)) = node.local_shard_meta(shard).await
            && last >= min_slot
        {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "node {} did not catch up to slot {min_slot} within timeout",
        node.node_id()
    );
}

async fn wait_for_voters(node: &ClusterNode, expected: &[NodeId]) {
    for _ in 0..60 {
        if node.voters() == expected {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "node {} voters {:?} did not converge to {expected:?}",
        node.node_id(),
        node.voters()
    );
}

async fn connect_mesh(nodes: &[&ClusterNode]) {
    for a in nodes {
        for b in nodes {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect mesh");
            }
        }
    }
}

/// Establish a raw authenticated mTLS peer link, complete `Hello`/`JoinAck`, send `frames`,
/// and optionally wait for one `RpcResponse` frame (skipping any preceding `SwimGossip`).
async fn send_raw_mtls_frames(
    cluster_id: &str,
    node_id: NodeId,
    role: NodeRole,
    tls: &NodeTlsMaterial,
    target_addr: SocketAddr,
    frames: Vec<WireFrame>,
    expect_rpc_response: bool,
) -> Option<RpcResult> {
    let client_cfg = build_client_config(tls).expect("client tls");
    let connector = TlsConnector::from(client_cfg);
    let tcp = TcpStream::connect(target_addr).await.expect("tcp connect");
    let sni = peer_server_name(&tls.server_dns_name).expect("sni");
    let mut stream = connector.connect(sni, tcp).await.expect("tls connect");
    let hello = WireFrame::Hello {
        cluster_id: cluster_id.to_owned(),
        node_id,
        boot_id: 99,
        listen_addr: "127.0.0.1:0".parse().expect("addr"),
        protocol_version: WIRE_VERSION,
        min_supported_version: MIN_SUPPORTED_WIRE_VERSION,
        max_supported_version: MAX_SUPPORTED_WIRE_VERSION,
        capabilities_bits: DEFAULT_WIRE_CAPABILITIES,
        config_version: 1,
        role,
        free_capacity: 10,
        capabilities: Vec::new(),
        incarnation: 1,
        state: PeerState::Alive,
        zone: String::new(),
    };
    write_frame(&mut stream, &hello, DEFAULT_MAX_FRAME_BYTES)
        .await
        .expect("write hello");
    let ack = read_frame(&mut stream, DEFAULT_MAX_FRAME_BYTES)
        .await
        .expect("read join ack");
    assert!(matches!(ack, WireFrame::JoinAck { .. }), "got {ack:?}");
    for frame in frames {
        write_frame(&mut stream, &frame, DEFAULT_MAX_FRAME_BYTES)
            .await
            .expect("write frame");
    }
    if expect_rpc_response {
        for _ in 0..8 {
            match read_frame(&mut stream, DEFAULT_MAX_FRAME_BYTES)
                .await
                .expect("read reply")
            {
                WireFrame::RpcResponse { result, .. } => return Some(result),
                WireFrame::SwimGossip { .. } => {}
                other => panic!("unexpected reply frame {other:?}"),
            }
        }
        panic!("did not receive RpcResponse");
    }
    None
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end live TCP+mTLS Joint Consensus 3->3, 3->5, and 5->3 with alive evicted voter and worker failover"
)]
async fn live_joint_consensus_three_to_three_three_to_five_and_five_to_three_with_worker_failover()
{
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("reconf-cluster", &[1, 2, 3, 4, 5, 6, 7, 8]);
    let init_voters = vec![1_u64, 2, 3];

    let mut nodes = Vec::new();
    for &id in &init_voters {
        let cfg = NodeConfig::voter(
            "reconf-cluster",
            id,
            init_voters.clone(),
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3 voters");
    connect_mesh(&[&n1, &n2, &n3]).await;

    // Initial config mismatch (`config_version == 1` with wrong initial voters) MUST be rejected!
    let mismatch_cfg = NodeConfig::worker(
        "reconf-cluster",
        8,
        vec![9, 10, 11],
        temp.path().join("mismatch"),
        pki[&8].clone(),
    );
    let mismatch = ClusterNode::start(mismatch_cfg)
        .await
        .expect("start mismatch");
    let err = mismatch
        .connect_peer(1, n1.listen_addr())
        .await
        .expect_err("initial voter mismatch must reject");
    assert!(matches!(err, ClusterError::Rejected { ref code, .. } if code == "config_mismatch"));
    mismatch.shutdown().await;

    // Start connected non-voting worker 7 knowing initial voters {1, 2, 3} (with n1 first!).
    let mut w7_cfg = NodeConfig::worker(
        "reconf-cluster",
        7,
        init_voters.clone(),
        temp.path().join("w7"),
        pki[&7].clone(),
    );
    w7_cfg.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    let w7 = ClusterNode::start(w7_cfg).await.expect("start worker 7");

    let key = ChatKey::entity(42, 1);
    assert_eq!(
        w7.propose(
            0,
            Command::enqueue(key.clone(), 1, b"before-reconf".to_vec()),
            DEADLINE
        )
        .await
        .expect("worker admit 1"),
        Outcome::Admitted(1)
    );
    let (_, slot_before, _, _) = n1.local_shard_meta(0).await.expect("meta");

    // Start joining voter 4 knowing initial voters {1, 2, 3}; let it catch up via Sync/Learn.
    let mut cfg4 = NodeConfig::voter(
        "reconf-cluster",
        4,
        init_voters.clone(),
        temp.path().join("v4"),
        pki[&4].clone(),
    );
    cfg4.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    let n4 = ClusterNode::start(cfg4).await.expect("start joining n4");
    connect_mesh(&[&n1, &n2, &n3, &n4]).await;
    wait_for_slot(&n4, 0, slot_before).await;

    // Live 3 -> 3 Joint Consensus replacement: {1, 2, 3} -> {2, 3, 4}.
    let cfg_ver = n1
        .reconfigure_voters(0, vec![2, 3, 4], DEADLINE)
        .await
        .expect("reconfigure 3->3");
    assert_eq!(cfg_ver, 3);

    let (_, slot_after_swap, _, _) = n1.local_shard_meta(0).await.expect("meta");
    for node in [&n1, &n2, &n3, &n4] {
        wait_for_slot(node, 0, slot_after_swap).await;
        let (_, _, ver, cfg) = node.local_shard_meta(0).await.expect("meta");
        assert_eq!(ver, 3);
        assert_eq!(cfg, VoterConfig::single([2, 3, 4]));
    }

    // Keep evicted voter n1 ALIVE! Verify direct RPC immediately returns "not_voter" (no 3s spin!).
    let rpc_t0 = Instant::now();
    let rpc_reply = send_raw_mtls_frames(
        "reconf-cluster",
        7,
        NodeRole::Worker,
        &pki[&7],
        n1.listen_addr(),
        vec![WireFrame::RpcRequest {
            req_id: 77,
            shard: 0,
            body: RpcBody::Propose {
                command: encode_command(&Command::Barrier),
                deadline_ms: 3000,
            },
        }],
        true,
    )
    .await
    .expect("rpc reply");
    assert!(
        rpc_t0.elapsed() < Duration::from_millis(500),
        "evicted voter must return not_voter immediately, took {:?}",
        rpc_t0.elapsed()
    );
    assert!(
        matches!(rpc_reply, RpcResult::Error { ref code, .. } if code == "not_voter"),
        "expected not_voter from evicted n1, got {rpc_reply:?}"
    );

    // Calling propose() directly on alive evicted n1 forwards cleanly to active voters {2, 3, 4}!
    assert_eq!(
        n1.propose(0, Command::Barrier, DEADLINE)
            .await
            .expect("evicted n1 forwards Barrier"),
        Outcome::Barrier
    );

    // Connected worker w7 seamlessly fails over past alive evicted n1 and learns {2, 3, 4}!
    assert_eq!(
        w7.propose(
            0,
            Command::enqueue(key.clone(), 2, b"via-worker-after-3-to-3".to_vec()),
            DEADLINE
        )
        .await
        .expect("worker admit after 3->3"),
        Outcome::Admitted(2)
    );
    wait_for_voters(&w7, &[2, 3, 4]).await;

    // Shut down voter 2 while evicted n1 is STILL alive -> {3, 4} MUST form majority of {2, 3, 4}!
    n2.shutdown().await;
    assert_eq!(
        w7.propose(
            0,
            Command::enqueue(key.clone(), 3, b"n3-n4-majority".to_vec()),
            DEADLINE
        )
        .await
        .expect("w7 commits via n3+n4"),
        Outcome::Admitted(3)
    );
    // Now retire evicted n1 cleanly.
    n1.shutdown().await;

    // Restart voter 2 from disk (persisted reconfigured membership!), plus join voters 5 & 6.
    let mut cfg2 = NodeConfig::voter(
        "reconf-cluster",
        2,
        vec![2, 3, 4],
        temp.path().join("v2"),
        pki[&2].clone(),
    );
    cfg2.require_existing_disk = true;
    cfg2.seeds = vec![(3, n3.listen_addr()), (4, n4.listen_addr())];
    let n2 = ClusterNode::start(cfg2).await.expect("restart n2");

    let mut cfg5 = NodeConfig::voter(
        "reconf-cluster",
        5,
        vec![2, 3, 4],
        temp.path().join("v5"),
        pki[&5].clone(),
    );
    cfg5.seeds = vec![
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
        (4, n4.listen_addr()),
    ];
    let n5 = ClusterNode::start(cfg5).await.expect("start n5");

    let mut cfg6 = NodeConfig::voter(
        "reconf-cluster",
        6,
        vec![2, 3, 4],
        temp.path().join("v6"),
        pki[&6].clone(),
    );
    cfg6.seeds = vec![
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
        (4, n4.listen_addr()),
    ];
    let n6 = ClusterNode::start(cfg6).await.expect("start n6");

    connect_mesh(&[&n2, &n3, &n4, &n5, &n6]).await;
    let (_, cur_slot, _, _) = n4.local_shard_meta(0).await.expect("meta");
    for node in [&n2, &n5, &n6] {
        wait_for_slot(node, 0, cur_slot).await;
    }

    // Live 3 -> 5 scaling: {2, 3, 4} -> {2, 3, 4, 5, 6}.
    let cfg_ver_5 = n3
        .reconfigure_voters(0, vec![2, 3, 4, 5, 6], DEADLINE)
        .await
        .expect("scale 3->5");
    assert_eq!(cfg_ver_5, 5);
    let (_, slot5, _, _) = n3.local_shard_meta(0).await.expect("meta");
    for node in [&n2, &n4, &n5, &n6] {
        wait_for_slot(node, 0, slot5).await;
    }
    wait_for_voters(&w7, &[2, 3, 4, 5, 6]).await;

    // Live 5 -> 3 shrinking: {2, 3, 4, 5, 6} -> {4, 5, 6} keeping evicted n2 & n3 ALIVE!
    let cfg_ver_3 = n4
        .reconfigure_voters(0, vec![4, 5, 6], DEADLINE)
        .await
        .expect("shrink 5->3");
    assert_eq!(cfg_ver_3, 7);
    let (_, slot_after_shrink, _, _) = n4.local_shard_meta(0).await.expect("meta");
    for node in [&n2, &n3, &n5, &n6] {
        wait_for_slot(node, 0, slot_after_shrink).await;
        let (_, _, ver, cfg) = node.local_shard_meta(0).await.expect("meta");
        assert_eq!(ver, 7);
        assert_eq!(cfg, VoterConfig::single([4, 5, 6]));
    }
    wait_for_voters(&w7, &[4, 5, 6]).await;

    // Evicted n2 (still alive!) immediately replies "not_voter", while worker w7 commits via {5, 6}
    // even after n4 is ALSO stopped (proving 2-of-3 quorum on {4, 5, 6})!
    let n2_reply = send_raw_mtls_frames(
        "reconf-cluster",
        7,
        NodeRole::Worker,
        &pki[&7],
        n2.listen_addr(),
        vec![WireFrame::RpcRequest {
            req_id: 88,
            shard: 0,
            body: RpcBody::Propose {
                command: encode_command(&Command::Barrier),
                deadline_ms: 3000,
            },
        }],
        true,
    )
    .await
    .expect("n2 reply");
    assert!(matches!(n2_reply, RpcResult::Error { ref code, .. } if code == "not_voter"));

    n4.shutdown().await;
    assert_eq!(
        w7.propose(
            0,
            Command::enqueue(key.clone(), 4, b"after-5-to-3".to_vec()),
            DEADLINE
        )
        .await
        .expect("worker commits on 2-of-3 {5,6} after 5->3"),
        Outcome::Admitted(4)
    );
    let view = w7
        .read_chat_quorum(0, key, DEADLINE)
        .await
        .expect("worker quorum read")
        .expect("chat");
    assert_eq!(view.inbox.len(), 4);

    for node in [w7, n2, n3, n5, n6] {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies Joint dual-majority blocking, crash/restart during Joint, and lost-old-majority non-reconfiguration"
)]
async fn live_joint_dual_majority_blocking_restart_during_joint_and_lost_old_majority() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("joint-safety", &[1, 2, 3, 4, 5]);
    let init = vec![1_u64, 2, 3];

    let mut nodes = Vec::new();
    for &id in &init {
        let cfg = NodeConfig::voter(
            "joint-safety",
            id,
            init.clone(),
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3 voters");

    let mut cfg4 = NodeConfig::voter(
        "joint-safety",
        4,
        init.clone(),
        temp.path().join("v4"),
        pki[&4].clone(),
    );
    cfg4.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    let n4 = ClusterNode::start(cfg4).await.expect("start n4");
    connect_mesh(&[&n1, &n2, &n3, &n4]).await;

    // Enter Joint({1,2,3}, {2,3,4}).
    assert_eq!(
        n1.propose(
            0,
            Command::ReconfigureJoint {
                new_voters: vec![2, 3, 4],
            },
            DEADLINE
        )
        .await
        .expect("enter joint"),
        Outcome::Reconfigured { config_version: 2 }
    );
    let (_, joint_slot, _, _) = n1.local_shard_meta(0).await.expect("meta");
    for node in [&n2, &n3, &n4] {
        wait_for_slot(node, 0, joint_slot).await;
    }

    // Dual-majority blocking: {1,2} has old majority ONLY; {3,4} has new majority ONLY!
    n1.set_blocked_peers(&[3, 4]);
    n2.set_blocked_peers(&[3, 4]);
    n3.set_blocked_peers(&[1, 2]);
    n4.set_blocked_peers(&[1, 2]);

    let key = ChatKey::entity(77, 1);
    let old_only = n1
        .propose(
            0,
            Command::enqueue(key.clone(), 1, b"old-only".to_vec()),
            Duration::from_millis(350),
        )
        .await;
    assert!(
        matches!(old_only, Err(ClusterError::Unknown)),
        "old majority alone must block in Joint, got {old_only:?}"
    );
    let new_only = n4
        .propose(
            0,
            Command::enqueue(key.clone(), 2, b"new-only".to_vec()),
            Duration::from_millis(350),
        )
        .await;
    assert!(
        matches!(new_only, Err(ClusterError::Unknown)),
        "new majority alone must block in Joint, got {new_only:?}"
    );

    // Heal, then crash/restart n2 DURING Joint and verify persisted Joint state + finalize!
    for node in [&n1, &n2, &n3, &n4] {
        node.set_blocked_peers(&[]);
    }
    n2.shutdown().await;
    let mut cfg2 = NodeConfig::voter(
        "joint-safety",
        2,
        init.clone(),
        temp.path().join("v2"),
        pki[&2].clone(),
    );
    cfg2.require_existing_disk = true;
    cfg2.seeds = vec![
        (1, n1.listen_addr()),
        (3, n3.listen_addr()),
        (4, n4.listen_addr()),
    ];
    let n2 = ClusterNode::start(cfg2).await.expect("restart n2 in joint");
    let (_, _, ver2, cfg_reloaded) = n2.local_shard_meta(0).await.expect("meta");
    assert_eq!(ver2, 2);
    assert_eq!(cfg_reloaded, VoterConfig::joint([1, 2, 3], [2, 3, 4]));
    connect_mesh(&[&n1, &n2, &n3, &n4]).await;

    assert_eq!(
        n2.propose(0, Command::ReconfigureFinalize, DEADLINE)
            .await
            .expect("finalize after joint restart"),
        Outcome::Reconfigured { config_version: 3 }
    );
    for node in [n1, n2, n3, n4] {
        node.shutdown().await;
    }

    // Lost-old-majority non-reconfiguration: with 2 of 3 old voters permanently down,
    // surviving voter 1 + joining {4, 5} MUST NOT be able to commit ReconfigureJoint!
    let temp2 = TempDir::new().expect("tempdir2");
    let pki2 = generate_cluster_pki("lost-old", &[1, 2, 3, 4, 5]);
    let mut lost_nodes = Vec::new();
    for &id in &init {
        let cfg = NodeConfig::voter(
            "lost-old",
            id,
            init.clone(),
            temp2.path().join(format!("v{id}")),
            pki2[&id].clone(),
        );
        lost_nodes.push(ClusterNode::start(cfg).await.expect("start"));
    }
    let [a1, a2, a3]: [ClusterNode; 3] = lost_nodes.try_into().expect("3");
    a2.shutdown().await;
    a3.shutdown().await;

    let mut a4_cfg = NodeConfig::voter(
        "lost-old",
        4,
        init.clone(),
        temp2.path().join("v4"),
        pki2[&4].clone(),
    );
    a4_cfg.seeds = vec![(1, a1.listen_addr())];
    let a4 = ClusterNode::start(a4_cfg).await.expect("a4");
    let mut a5_cfg = NodeConfig::voter(
        "lost-old",
        5,
        init.clone(),
        temp2.path().join("v5"),
        pki2[&5].clone(),
    );
    a5_cfg.seeds = vec![(1, a1.listen_addr())];
    let a5 = ClusterNode::start(a5_cfg).await.expect("a5");
    connect_mesh(&[&a1, &a4, &a5]).await;

    let blocked = a1
        .propose(
            0,
            Command::ReconfigureJoint {
                new_voters: vec![1, 4, 5],
            },
            Duration::from_millis(400),
        )
        .await;
    assert!(
        matches!(blocked, Err(ClusterError::Unknown)),
        "lost old majority MUST prevent ReconfigureJoint, got {blocked:?}"
    );
    let (_, _, ver_a1, cfg_a1) = a1.local_shard_meta(0).await.expect("meta");
    assert_eq!(ver_a1, 1);
    assert_eq!(cfg_a1, VoterConfig::single([1, 2, 3]));
    for node in [a1, a4, a5] {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end live chunked InstallSnapshot catch-up into joining voter followed by ReconfigureFinalize voting"
)]
async fn live_chunked_install_snapshot_into_joining_voter_then_reconfigure_finalize_and_vote() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("snap-join", &[1, 2, 3, 4]);
    let init = vec![1_u64, 2, 3];
    let small_frame_cap = 32 * 1024;

    let mut nodes = Vec::new();
    for &id in &init {
        let mut cfg = NodeConfig::voter(
            "snap-join",
            id,
            init.clone(),
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        cfg.max_frame_bytes = small_frame_cap;
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3");
    connect_mesh(&[&n1, &n2, &n3]).await;

    // Build a >64 KiB snapshot and compact all 3 initial voters so joining n4 MUST catch up
    // via chunked InstallSnapshot before participating in ReconfigureFinalize!
    let key = ChatKey::entity(88, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"seed".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(owner) = n1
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
                owner,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin")
    else {
        panic!("begin");
    };
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket,
                snapshot: vec![0x5E_u8; 64 * 1024],
                intents: Vec::new(),
            },
            DEADLINE
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );
    let (_, compact_slot, _, _) = n1.local_shard_meta(0).await.expect("meta");
    for node in [&n1, &n2, &n3] {
        wait_for_slot(node, 0, compact_slot).await;
        assert_eq!(
            node.compact_shard(0, compact_slot, DEADLINE)
                .await
                .expect("compact"),
            compact_slot
        );
    }

    // Start fresh joining voter 4 -> catches up via chunked InstallSnapshot.
    let mut cfg4 = NodeConfig::voter(
        "snap-join",
        4,
        init.clone(),
        temp.path().join("v4"),
        pki[&4].clone(),
    );
    cfg4.max_frame_bytes = small_frame_cap;
    cfg4.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    let n4 = ClusterNode::start(cfg4).await.expect("start n4");
    connect_mesh(&[&n1, &n2, &n3, &n4]).await;
    wait_for_slot(&n4, 0, compact_slot).await;
    let (base4, _, _, _) = n4.local_shard_meta(0).await.expect("n4 meta");
    assert_eq!(base4, compact_slot);

    // Enter Joint({1,2,3}, {2,3,4}), shut down n2 so n4's vote IS REQUIRED to finalize!
    assert_eq!(
        n1.propose(
            0,
            Command::ReconfigureJoint {
                new_voters: vec![2, 3, 4],
            },
            DEADLINE
        )
        .await
        .expect("joint"),
        Outcome::Reconfigured { config_version: 2 }
    );
    let (_, joint_slot, _, _) = n1.local_shard_meta(0).await.expect("meta");
    wait_for_slot(&n3, 0, joint_slot).await;
    wait_for_slot(&n4, 0, joint_slot).await;
    n2.shutdown().await;

    assert_eq!(
        n4.propose(0, Command::ReconfigureFinalize, DEADLINE)
            .await
            .expect("n4 votes in ReconfigureFinalize"),
        Outcome::Reconfigured { config_version: 3 }
    );
    let (_, fin_slot, _, _) = n4.local_shard_meta(0).await.expect("meta");
    wait_for_slot(&n3, 0, fin_slot).await;
    n1.shutdown().await;

    // Now {3, 4} alone is 2-of-3 majority of {2, 3, 4} and commits subsequent slots!
    assert_eq!(
        n4.propose(
            0,
            Command::enqueue(key.clone(), 2, b"post-snap-reconf".to_vec()),
            DEADLINE
        )
        .await
        .expect("n4+n3 commit post-finalize"),
        Outcome::Admitted(2)
    );
    let view = n3
        .read_chat_quorum(0, key, DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(view.snapshot.len(), 64 * 1024);
    assert_eq!(view.inbox, vec![(2, b"post-snap-reconf".to_vec())]);

    for node in [n3, n4] {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "live TCP+mTLS security test verifying worker and evicted-voter InstallSnapshot forgeries are rejected"
)]
async fn security_worker_and_evicted_voter_forged_install_snapshot_rejected() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("sec-cluster", &[1, 2, 3, 4, 5]);
    let init = vec![1_u64, 2, 3];

    let mut nodes = Vec::new();
    for &id in &init {
        let cfg = NodeConfig::voter(
            "sec-cluster",
            id,
            init.clone(),
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3");
    connect_mesh(&[&n1, &n2, &n3]).await;

    let key = ChatKey::entity(66, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"legit".to_vec()),
            DEADLINE
        )
        .await
        .expect("legit admit"),
        Outcome::Admitted(1)
    );
    let (_, slot_before, ver_before, cfg_before) = n1.local_shard_meta(0).await.expect("meta");
    assert_eq!(ver_before, 1);

    // Build a forged InstallSnapshot with config_version = current + 1 and base_slot = u64::MAX - 1.
    let mut forged_machine = Machine::for_entities_with_voters(16, 3, [1, 2, 3]);
    forged_machine.apply(&Command::ReconfigureJoint {
        new_voters: vec![5],
    });
    let worker_forged_msg = Message::InstallSnapshot(PartitionSnapshot {
        base_slot: u64::MAX - 1,
        config_version: forged_machine.config_version(),
        config: forged_machine.config().clone(),
        machine: forged_machine,
    });
    let worker_forged_bytes = encode_message(&worker_forged_msg);
    let forged_learn = encode_message(&Message::Learn {
        slot: slot_before + 1,
        proposal_id: ProposalId::new(Worker { node: 5, boot: 1 }, 1),
        command: Command::ReconfigureJoint {
            new_voters: vec![5],
        },
    });
    let forged_prepare = encode_message(&Message::Prepare {
        slot: slot_before + 1,
        ballot: Ballot {
            counter: 99,
            node: 5,
        },
    });

    // 1. Non-voting NodeRole::Worker (node 5) sends forged single + chunked InstallSnapshot,
    //    Learn, and Prepare -> MUST be rejected at BOTH network role filter AND Replica!
    for role in [NodeRole::Worker, NodeRole::Voter] {
        let frames = vec![
            WireFrame::ReplicaPacket {
                shard: 0,
                config_version: 2,
                payload: worker_forged_bytes.clone(),
            },
            WireFrame::ReplicaPacketChunk {
                transfer_id: 9001,
                shard: 0,
                config_version: 2,
                chunk_index: 0,
                total_chunks: 1,
                data: worker_forged_bytes.clone(),
            },
            WireFrame::ReplicaPacket {
                shard: 0,
                config_version: 2,
                payload: forged_learn.clone(),
            },
            WireFrame::ReplicaPacket {
                shard: 0,
                config_version: 2,
                payload: forged_prepare.clone(),
            },
        ];
        send_raw_mtls_frames(
            "sec-cluster",
            5,
            role,
            &pki[&5],
            n1.listen_addr(),
            frames,
            false,
        )
        .await;
    }
    sleep(Duration::from_millis(120)).await;
    for node in [&n1, &n2, &n3] {
        let (base, last, ver, cfg) = node.local_shard_meta(0).await.expect("meta");
        assert_eq!(base, 0, "worker forgery must not install snapshot");
        assert_eq!(last, slot_before);
        assert_eq!(ver, ver_before);
        assert_eq!(cfg, cfg_before);
    }

    // 2. Reconfigure {1, 2, 3} -> {2, 3, 4}, then evicted ex-voter 1 sends forged InstallSnapshot
    //    with config_version = current + 1 and base_slot = u64::MAX - 1 -> MUST be rejected!
    let mut cfg4 = NodeConfig::voter(
        "sec-cluster",
        4,
        init.clone(),
        temp.path().join("v4"),
        pki[&4].clone(),
    );
    cfg4.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    let n4 = ClusterNode::start(cfg4).await.expect("n4");
    connect_mesh(&[&n1, &n2, &n3, &n4]).await;
    wait_for_slot(&n4, 0, slot_before).await;

    assert_eq!(
        n1.reconfigure_voters(0, vec![2, 3, 4], DEADLINE)
            .await
            .expect("reconf"),
        3
    );
    let (_, slot_after_reconf, _, _) = n1.local_shard_meta(0).await.expect("meta");
    for node in [&n2, &n3, &n4] {
        wait_for_slot(node, 0, slot_after_reconf).await;
    }

    let mut evicted_forged = Machine::for_entities_with_voters(16, 3, [2, 3, 4]);
    evicted_forged.apply(&Command::ReconfigureJoint {
        new_voters: vec![1],
    });
    evicted_forged.apply(&Command::ReconfigureFinalize);
    evicted_forged.apply(&Command::ReconfigureJoint {
        new_voters: vec![1],
    });
    let evicted_snap = encode_message(&Message::InstallSnapshot(PartitionSnapshot {
        base_slot: u64::MAX - 1,
        config_version: evicted_forged.config_version(),
        config: evicted_forged.config().clone(),
        machine: evicted_forged,
    }));
    for target in [&n2, &n3, &n4] {
        send_raw_mtls_frames(
            "sec-cluster",
            1,
            NodeRole::Voter,
            &pki[&1],
            target.listen_addr(),
            vec![WireFrame::ReplicaPacket {
                shard: 0,
                config_version: 4,
                payload: evicted_snap.clone(),
            }],
            false,
        )
        .await;
    }
    sleep(Duration::from_millis(120)).await;
    for node in [&n2, &n3, &n4] {
        let (base, last, ver, cfg) = node.local_shard_meta(0).await.expect("meta");
        assert_eq!(base, 0, "evicted voter forgery must not install snapshot");
        assert_eq!(last, slot_after_reconf);
        assert_eq!(ver, 3);
        assert_eq!(cfg, VoterConfig::single([2, 3, 4]));
    }
    assert_eq!(
        n4.propose(
            0,
            Command::enqueue(key, 2, b"still-healthy".to_vec()),
            DEADLINE
        )
        .await
        .expect("healthy commit after rejected forgeries"),
        Outcome::Admitted(2)
    );

    for node in [n1, n2, n3, n4] {
        node.shutdown().await;
    }
}

#[test]
fn child_compaction_crash_helper() {
    let Ok(dir_str) = env::var("RELEGA_S85_CHILD_DIR") else {
        return;
    };
    let mode = env::var("RELEGA_S85_CRASH_MODE").expect("crash mode");
    let point = match mode.as_str() {
        "before_write" => DiskCrashPoint::BeforeWrite,
        "after_temp_before_rename" => DiskCrashPoint::AfterTempSyncBeforeRename,
        "after_rename_before_notify" => DiskCrashPoint::AfterRenameBeforeNotify,
        other => panic!("unexpected crash mode: {other}"),
    };
    let dir = PathBuf::from(dir_str);
    let (store, durable) =
        DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, true).expect("reopen");
    let mut replica = Replica::open(Worker { node: 1, boot: 99 }, durable);
    let target = replica.last_slot();
    let actions = replica.step(Event::Compact(target));
    for action in actions {
        if let Action::Persist { delta, .. } = action {
            let _ = store.persist(&delta, Some(point));
        }
    }
    panic!("child should have aborted during compaction at {mode}");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies all 3 real OS crash boundaries preserving active ticket, epoch, counter, promised, and accepted"
)]
fn real_process_crash_boundaries_during_consensus_compaction() {
    let key = ChatKey::entity(10, 7);
    let owner = Owner {
        worker: Worker { node: 1, boot: 1 },
        epoch: 1,
    };
    let vote_ballot = Ballot {
        counter: 5,
        node: 2,
    };
    let slot4_cmd = Command::enqueue(key.clone(), 4, b"in-flight-slot4".to_vec());

    for mode in [
        "before_write",
        "after_temp_before_rename",
        "after_rename_before_notify",
    ] {
        let temp = TempDir::new().expect("tempdir");
        let dir = temp.path().join(mode);
        let (store, initial) =
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, false).expect("open");
        let mut replica = Replica::open(Worker { node: 1, boot: 1 }, initial);

        let persist_all = |replica: &mut Replica, event: Event| {
            let mut pending: VecDeque<Action> = replica.step(event).into();
            while let Some(act) = pending.pop_front() {
                if let Action::Persist { id, delta } = act {
                    store.persist(&delta, None).expect("persist pre-crash");
                    pending.extend(replica.step(Event::Persisted(id)));
                }
            }
        };

        // First reserve local counter > 0 via local proposal before Learn commits slots 1..=3.
        persist_all(
            &mut replica,
            Event::Propose(Command::enqueue(key.clone(), 1, b"job-1".to_vec())),
        );
        let cmds = [
            Command::enqueue(key.clone(), 1, b"job-1".to_vec()),
            Command::Claim {
                key: key.clone(),
                worker: owner.worker,
            },
            Command::Begin {
                key: key.clone(),
                owner,
                seq: 1,
            },
        ];
        for (idx, cmd) in cmds.into_iter().enumerate() {
            let slot = u64::try_from(idx + 1).expect("slot");
            persist_all(
                &mut replica,
                Event::Received {
                    from: 2,
                    message: Message::Learn {
                        slot,
                        proposal_id: ProposalId::new(Worker { node: 2, boot: 1 }, slot),
                        command: cmd,
                    },
                },
            );
        }
        // Record durable promise + accepted vote on undecided slot 4 BEFORE compaction crash!
        persist_all(
            &mut replica,
            Event::Received {
                from: 2,
                message: Message::Accept {
                    slot: 4,
                    ballot: vote_ballot,
                    proposal_id: ProposalId::new(Worker { node: 2, boot: 1 }, 4),
                    command: slot4_cmd.clone(),
                },
            },
        );
        assert_eq!(replica.base_slot(), 0);
        assert_eq!(replica.last_slot(), 3);

        let exe = env::current_exe().expect("exe");
        let mut cmd = OsCommand::new(exe);
        cmd.env_clear();
        if let Ok(path) = env::var("PATH") {
            cmd.env("PATH", path);
        }
        let status = cmd
            .arg("--exact")
            .arg("child_compaction_crash_helper")
            .arg("--nocapture")
            .env("RELEGA_S85_CHILD_DIR", &dir)
            .env("RELEGA_S85_CRASH_MODE", mode)
            .status()
            .expect("spawn child");
        assert!(!status.success(), "child must abort at {mode}");

        // Reopen snapshot + WAL: CRC32, active ticket, epoch, counter > 0, promised, and accepted MUST survive!
        let raw_snap = fs::read(store.image_path()).expect("read snap");
        let _ = decode_durable(&raw_snap, DEFAULT_MAX_BYTES).expect("valid crc32 base snapshot");
        let (_reopened_store, loaded) =
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, true)
                .expect("valid crc32 snapshot + wal recovery");
        if mode == "after_rename_before_notify" {
            assert_eq!(loaded.base_slot(), 3);
            assert!(loaded.log().is_empty());
        } else {
            assert_eq!(loaded.base_slot(), 0);
            assert_eq!(loaded.log().len(), 3);
        }
        assert!(loaded.counter() > 0, "counter must survive crash at {mode}");
        assert_eq!(
            loaded.promised(),
            Some(vote_ballot),
            "promised ballot must survive crash at {mode}"
        );
        assert_eq!(
            loaded.accepted(),
            Some((vote_ballot, &slot4_cmd)),
            "accepted vote must survive crash at {mode}"
        );
        let mut reopened = Replica::open(Worker { node: 1, boot: 2 }, loaded);
        let chat = reopened.machine().chat(&key).expect("chat survives crash");
        assert_eq!(chat.owner, Some(owner));
        let ticket = chat.running.as_ref().expect("active ticket survives crash");
        assert_eq!(ticket.seq(), 1);
        assert_eq!(ticket.owner(), owner);

        // Verify reopened replica enforces the preserved promise against a lower ballot!
        let low = Ballot {
            counter: 4,
            node: 3,
        };
        let reject_acts = reopened.step(Event::Received {
            from: 3,
            message: Message::Prepare {
                slot: 4,
                ballot: low,
            },
        });
        assert!(reject_acts.iter().any(|a| matches!(
            a,
            Action::Send {
                to: 3,
                message: Message::Reject {
                    slot: 4,
                    ballot,
                    promised,
                }
            } if *ballot == low && *promised == vote_ballot
        )));
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end live compaction + chunked InstallSnapshot + ticket/receipt preservation"
)]
async fn live_compaction_chunked_install_snapshot_preserves_tickets_epochs_and_receipts() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("compact-cluster", &[1, 2, 3, 4]);
    let voters = vec![1_u64, 2, 3];
    // Small wire frame cap (32 KiB) forces transparent chunked ReplicaPacketChunk transfer
    // for the >64 KiB compacted snapshot!
    let small_frame_cap = 32 * 1024;

    let mut nodes = Vec::new();
    for &id in &voters {
        let mut cfg = NodeConfig::voter(
            "compact-cluster",
            id,
            voters.clone(),
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        cfg.entity_scope = false;
        cfg.max_frame_bytes = small_frame_cap;
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3 voters");
    connect_mesh(&[&n1, &n2, &n3]).await;

    let key = ChatKey::canonical(99, 1001, "v1:cs:555");
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: key.clone(),
                update_id: 100,
                payload: b"first".to_vec(),
            },
            DEADLINE
        )
        .await
        .expect("admit 100"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(owner) = n1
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
    let Outcome::Begun(t1) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin 1")
    else {
        panic!("begin 1");
    };

    // Stop voter 3 BEFORE writing the large 64 KiB snapshot, active turn 2 ticket, and compacting!
    n3.shutdown().await;

    let big_snapshot = vec![0xAB_u8; 64 * 1024];
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket: t1,
                snapshot: big_snapshot.clone(),
                intents: vec![b"reply-100".to_vec()],
            },
            DEADLINE
        )
        .await
        .expect("finish 1"),
        Outcome::Finished
    );
    assert_eq!(
        n1.propose(
            0,
            Command::Admit {
                key: key.clone(),
                update_id: 101,
                payload: b"second".to_vec(),
            },
            DEADLINE
        )
        .await
        .expect("admit 101"),
        Outcome::Admitted(2)
    );
    let Outcome::Begun(t2) = n1
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner,
                seq: 2,
            },
            DEADLINE,
        )
        .await
        .expect("begin 2")
    else {
        panic!("begin 2");
    };
    assert_eq!(
        n1.propose(
            0,
            Command::Drain {
                key: key.clone(),
                owner,
                to: n2.worker(),
            },
            DEADLINE
        )
        .await
        .expect("drain"),
        Outcome::Draining
    );

    // Compact both surviving voters {1, 2} up to their committed slot!
    let (_, compact_slot, _, _) = n1.local_shard_meta(0).await.expect("meta");
    wait_for_slot(&n2, 0, compact_slot).await;
    assert_eq!(
        n1.compact_shard(0, compact_slot, DEADLINE)
            .await
            .expect("compact n1"),
        compact_slot
    );
    assert_eq!(
        n2.compact_shard(0, compact_slot, DEADLINE)
            .await
            .expect("compact n2"),
        compact_slot
    );
    assert_eq!(n1.local_log_len(0).await.expect("len"), 0);
    assert_eq!(n2.local_log_len(0).await.expect("len"), 0);

    // Commit one tail entry AFTER compaction.
    assert_eq!(
        n2.propose(
            0,
            Command::Admit {
                key: key.clone(),
                update_id: 102,
                payload: b"third".to_vec(),
            },
            DEADLINE
        )
        .await
        .expect("admit 102"),
        Outcome::Admitted(3)
    );

    // Duplicate retry across compaction boundary returns Outcome::Duplicate(1)!
    assert_eq!(
        n2.propose(
            0,
            Command::Admit {
                key: key.clone(),
                update_id: 100,
                payload: b"first".to_vec(),
            },
            DEADLINE
        )
        .await
        .expect("dup 100"),
        Outcome::Duplicate(1)
    );

    // Restart lagging voter 3 AND join fresh voter 4 with small_frame_cap (32 KiB) ->
    // MUST catch up via chunked InstallSnapshot (>64 KiB) + suffix Learn!
    let mut cfg3 = NodeConfig::voter(
        "compact-cluster",
        3,
        voters.clone(),
        temp.path().join("v3"),
        pki[&3].clone(),
    );
    cfg3.entity_scope = false;
    cfg3.require_existing_disk = true;
    cfg3.max_frame_bytes = small_frame_cap;
    cfg3.seeds = vec![(1, n1.listen_addr()), (2, n2.listen_addr())];
    let n3 = ClusterNode::start(cfg3).await.expect("restart n3");
    n1.connect_peer(3, n3.listen_addr()).await.expect("c3");
    n2.connect_peer(3, n3.listen_addr()).await.expect("c3");

    let mut cfg4 = NodeConfig::voter(
        "compact-cluster",
        4,
        voters.clone(),
        temp.path().join("v4"),
        pki[&4].clone(),
    );
    cfg4.entity_scope = false;
    cfg4.max_frame_bytes = small_frame_cap;
    cfg4.seeds = vec![(1, n1.listen_addr()), (2, n2.listen_addr())];
    let n4 = ClusterNode::start(cfg4).await.expect("start n4");
    n1.connect_peer(4, n4.listen_addr()).await.expect("c4");
    n2.connect_peer(4, n4.listen_addr()).await.expect("c4");

    let (_, target_slot, _, _) = n2.local_shard_meta(0).await.expect("meta");
    wait_for_slot(&n3, 0, target_slot).await;
    wait_for_slot(&n4, 0, target_slot).await;

    let (base3, _, _, _) = n3.local_shard_meta(0).await.expect("n3 meta");
    let (base4, _, _, _) = n4.local_shard_meta(0).await.expect("n4 meta");
    assert_eq!(base3, compact_slot, "n3 caught up via InstallSnapshot");
    assert_eq!(base4, compact_slot, "n4 caught up via InstallSnapshot");

    // Pre-compaction active ticket t2 STILL commits Finish cleanly, preserving owner & draining!
    let view_before_fin = n3
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("read n3")
        .expect("chat");
    assert!(view_before_fin.running);
    assert_eq!(
        view_before_fin.draining_to,
        Some((n2.worker().node, n2.worker().boot))
    );
    assert_eq!(view_before_fin.snapshot, big_snapshot);

    assert_eq!(
        n3.propose(
            0,
            Command::Finish {
                ticket: t2,
                snapshot: b"snap-2".to_vec(),
                intents: vec![b"reply-101".to_vec()],
            },
            DEADLINE
        )
        .await
        .expect("finish t2 after compaction"),
        Outcome::Finished
    );

    // Explicit PruneReceipts removes completed 100 & 101 while keeping unfinished inbox 102!
    assert_eq!(
        n3.propose(
            0,
            Command::PruneReceipts {
                bot: 99,
                entity: None,
                up_to_update_id_exclusive: 103,
            },
            DEADLINE
        )
        .await
        .expect("prune receipts"),
        Outcome::ReceiptsPruned(2)
    );
    assert_eq!(
        n3.propose(
            0,
            Command::Admit {
                key: key.clone(),
                update_id: 102,
                payload: b"tampered".to_vec(),
            },
            DEADLINE
        )
        .await
        .expect("unfinished receipt 102 still enforced"),
        Outcome::Rejected(Rejection::ConflictingUpdate)
    );

    for node in [n1, n2, n3, n4] {
        node.shutdown().await;
    }
}
