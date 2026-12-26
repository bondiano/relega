//! Real-disk `S6` and live TCP+mTLS quorum acceptance tests (`AC-S6.1..AC-S6.6`).

mod common;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command as OsCommand;
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::{
    Action, ChatKey, Command, Event, NodeId, Outcome, Rejection, Replica, Worker,
};
use relega_cluster_net::{
    ClusterError, ClusterNode, DiskCrashPoint, DiskError, DiskReplicaStore, NodeConfig,
    NodeTlsMaterial,
};
use tempfile::TempDir;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

fn key(id: i64) -> ChatKey {
    ChatKey::entity(10, id)
}

async fn start_trio(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
    entity_scope: bool,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let mut cfg = NodeConfig::voter("s6-test", id, VOTERS, dirs[idx].clone(), pki[&id].clone());
        cfg.entity_scope = entity_scope;
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<(NodeId, _)> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr)
                    .await
                    .expect("connect peer");
            }
        }
    }
    nodes.try_into().expect("three voters")
}

async fn start_voter(
    id: NodeId,
    dir: PathBuf,
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
    seeds: Vec<(NodeId, SocketAddr)>,
    entity_scope: bool,
    require_existing: bool,
) -> Result<ClusterNode, ClusterError> {
    let mut cfg = NodeConfig::voter("s6-test", id, VOTERS, dir, pki[&id].clone());
    cfg.entity_scope = entity_scope;
    cfg.seeds = seeds;
    cfg.require_existing_disk = require_existing;
    ClusterNode::start(cfg).await
}

fn scrubbed_child_cmd(test_name: &str) -> OsCommand {
    let exe = env::current_exe().expect("test executable path");
    let mut cmd = OsCommand::new(exe);
    cmd.env_clear();
    if let Ok(path) = env::var("PATH") {
        cmd.env("PATH", path);
    }
    cmd.arg("--exact").arg(test_name).arg("--nocapture");
    cmd
}

#[test]
fn child_disk_crash_helper() {
    let Ok(dir_str) = env::var("RELEGA_S6_CHILD_DIR") else {
        return;
    };
    let mode = env::var("RELEGA_S6_CRASH_MODE").expect("crash mode");
    let point = match mode.as_str() {
        "before_write" => DiskCrashPoint::BeforeWrite,
        "after_temp_before_rename" => DiskCrashPoint::AfterTempSyncBeforeRename,
        "after_rename_before_notify" => DiskCrashPoint::AfterRenameBeforeNotify,
        other => panic!("unexpected crash mode: {other}"),
    };
    let dir = PathBuf::from(dir_str);
    let (store, mut durable) =
        DiskReplicaStore::open(&dir, 0, 1, VOTERS, true, 16, 3, false).expect("open store");
    // Advance durable state by opening a Replica and proposing a local command so a ballot promise
    // is written through DiskReplicaStore::persist with the armed crash point.
    let worker = Worker { node: 1, boot: 1 };
    let mut replica = Replica::open(worker, durable);
    let actions = replica.step(Event::Propose(Command::enqueue(
        key(1),
        101,
        b"hello".to_vec(),
    )));
    for action in actions {
        if let Action::Persist { state, .. } = action {
            durable = state;
            let _ = store.persist(&durable, Some(point));
        }
    }
    panic!("child should have aborted at {mode}");
}

#[test]
fn ac_s6_1_and_s6_4_real_process_disk_crash_boundaries_and_empty_or_corrupt_rejection() {
    let temp = TempDir::new().expect("tempdir");

    // 1. Abort before write & after temp fsync before rename: original clean image stays valid.
    for mode in ["before_write", "after_temp_before_rename"] {
        let dir = temp.path().join(mode);
        let (_, initial) =
            DiskReplicaStore::open(&dir, 0, 1, VOTERS, true, 16, 3, false).expect("bootstrap");
        assert!(initial.promised().is_none());

        let status = scrubbed_child_cmd("child_disk_crash_helper")
            .env("RELEGA_S6_CHILD_DIR", &dir)
            .env("RELEGA_S6_CRASH_MODE", mode)
            .status()
            .expect("spawn child");
        assert!(!status.success(), "{mode} child must terminate abnormally");

        let (_, reopened) =
            DiskReplicaStore::open(&dir, 0, 1, VOTERS, true, 16, 3, true).expect("reopen clean");
        assert!(
            reopened.promised().is_none(),
            "atomic rename did not happen"
        );
    }

    // 2. Abort after atomic rename + dir fsync before notifying Replica: promise MUST survive!
    let dir = temp.path().join("after_rename");
    let (_, _) = DiskReplicaStore::open(&dir, 0, 1, VOTERS, true, 16, 3, false).expect("bootstrap");
    let status = scrubbed_child_cmd("child_disk_crash_helper")
        .env("RELEGA_S6_CHILD_DIR", &dir)
        .env("RELEGA_S6_CRASH_MODE", "after_rename_before_notify")
        .status()
        .expect("spawn child");
    assert!(!status.success(), "after_rename child must abort");
    let (store, reopened) =
        DiskReplicaStore::open(&dir, 0, 1, VOTERS, true, 16, 3, true).expect("reopen promised");
    assert!(
        reopened.promised().is_some(),
        "committed ballot promise must never be forgotten after rename"
    );

    // 3. AC-S6.4: Corrupt CRC32 disk image is refused on startup.
    let mut bytes = fs::read(store.image_path()).expect("read image");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    fs::write(store.image_path(), &bytes).expect("corrupt image");
    let err = DiskReplicaStore::open(&dir, 0, 1, VOTERS, true, 16, 3, true)
        .expect_err("corrupt image must fail");
    assert!(matches!(err, DiskError::Codec(_)));

    // 4. AC-S6.4: Empty disk under reused identity is refused when require_existing=true.
    let empty_dir = temp.path().join("empty_rejoin");
    let err = DiskReplicaStore::open(&empty_dir, 0, 1, VOTERS, true, 16, 3, true)
        .expect_err("empty disk rejoin must fail");
    assert!(matches!(err, DiskError::EmptyDiskRejoin(1)));

    // 5. AC-S6.4: Mismatched receipt scope / voter triple is refused on reopen.
    let scope_dir = temp.path().join("scope_mismatch");
    let _ = DiskReplicaStore::open(&scope_dir, 0, 1, VOTERS, true, 16, 3, false).expect("create");
    let err = DiskReplicaStore::open(&scope_dir, 0, 1, VOTERS, false, 16, 3, true)
        .expect_err("scope mismatch must fail");
    assert!(matches!(err, DiskError::ConfigMismatch));
}

#[tokio::test]
async fn ac_s6_1_all_nine_quorum_pairs_recover_unannounced_decision_and_idle_sync_catches_up() {
    let pairs: [[NodeId; 2]; 3] = [[1, 2], [1, 3], [2, 3]];
    let pki = generate_cluster_pki("s6-test", &VOTERS);

    for first in pairs {
        for next in pairs {
            let temp = TempDir::new().expect("tempdir");
            let dirs = [
                temp.path().join("n1"),
                temp.path().join("n2"),
                temp.path().join("n3"),
            ];
            let [n1, n2, n3] = start_trio(&dirs, &pki, true).await;
            let all = [n1, n2, n3];

            // Isolate the third voter and suppress Learn broadcasts from the proposer so the
            // decision is committed on disk only at `first` without being announced to others.
            let missing = VOTERS
                .into_iter()
                .find(|n| !first.contains(n))
                .expect("3rd");
            for node in &all {
                if node.node_id() == missing {
                    node.set_blocked_peers(&first);
                } else {
                    node.set_blocked_peers(&[missing]);
                }
            }
            let proposer = all.iter().find(|n| n.node_id() == first[0]).expect("p");
            proposer.set_drop_learn(true);
            let cmd = Command::enqueue(key(77), 41, b"durable-msg".to_vec());
            let out = proposer
                .propose(0, cmd.clone(), DEADLINE)
                .await
                .expect("majority commit");
            assert_eq!(out, Outcome::Admitted(1));

            for node in all {
                node.shutdown().await;
            }

            // Restart ONLY the replacement quorum `next` from real disk images and issue Barrier.
            let mut restarted = Vec::new();
            for &id in &next {
                let dir = dirs[usize::try_from(id - 1).expect("idx")].clone();
                let node = start_voter(id, dir, &pki, Vec::new(), true, true)
                    .await
                    .expect("restart voter");
                restarted.push(node);
            }
            let a_addr = restarted[0].listen_addr();
            let b_addr = restarted[1].listen_addr();
            restarted[0]
                .connect_peer(restarted[1].node_id(), b_addr)
                .await
                .expect("connect");
            restarted[1]
                .connect_peer(restarted[0].node_id(), a_addr)
                .await
                .expect("connect");

            let view = restarted[0]
                .read_chat_quorum(0, key(77), DEADLINE)
                .await
                .expect("quorum read")
                .expect("chat must survive across all 9 voting pairs");
            assert_eq!(view.inbox, vec![(41, b"durable-msg".to_vec())]);

            // Start the third voter cold and verify zero-new-traffic periodic Sync catches it up.
            let third = VOTERS.into_iter().find(|n| !next.contains(n)).expect("3rd");
            let third_dir = dirs[usize::try_from(third - 1).expect("idx")].clone();
            let seeds = vec![
                (restarted[0].node_id(), restarted[0].listen_addr()),
                (restarted[1].node_id(), restarted[1].listen_addr()),
            ];
            let catchup = start_voter(third, third_dir, &pki, seeds, true, true)
                .await
                .expect("restart third");
            let mut caught_up = false;
            for _ in 0..30 {
                if catchup.local_log_len(0).await.expect("len") >= 1 {
                    caught_up = true;
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
            assert!(
                caught_up,
                "periodic Sync must catch up lagging voter without new traffic"
            );

            catchup.shutdown().await;
            for node in restarted {
                node.shutdown().await;
            }
        }
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end S6.2/S6.3/S6.5 partition, Finish, Ack, and reopen verification"
)]
async fn ac_s6_2_s6_3_s6_5_partition_unknown_atomic_finish_and_entity_reopen() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("s6-test", &VOTERS);
    let [n1, n2, n3] = start_trio(&dirs, &pki, true).await;

    // Partition voter 1 alone: single voter cannot commit and MUST return Unknown.
    n1.set_blocked_peers(&[2, 3]);
    n2.set_blocked_peers(&[1]);
    n3.set_blocked_peers(&[1]);

    let cmd = Command::enqueue(key(5), 900, b"pay".to_vec());
    let minority = n1.propose(0, cmd.clone(), Duration::from_millis(250)).await;
    assert!(matches!(minority, Err(ClusterError::Unknown)));

    // Retry on surviving majority {2, 3} commits once with seq=1; duplicate returns seq=1.
    assert_eq!(
        n2.propose(0, cmd.clone(), DEADLINE)
            .await
            .expect("majority"),
        Outcome::Admitted(1)
    );
    assert_eq!(
        n3.propose(0, cmd.clone(), DEADLINE)
            .await
            .expect("dup")
            .admitted_seq(),
        Some(1)
    );
    assert_eq!(
        n3.propose(
            0,
            Command::enqueue(key(5), 900, b"tampered".to_vec()),
            DEADLINE
        )
        .await
        .expect("conflict"),
        Outcome::Rejected(Rejection::ConflictingUpdate)
    );

    // Claim + Begin + atomic Finish on voter 2, then Ack checks (AC-S6.3 & AC-S6.5).
    let Outcome::Owned(owner) = n2
        .propose(
            0,
            Command::Claim {
                key: key(5),
                worker: n2.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("expected owner");
    };
    let Outcome::Begun(ticket) = n2
        .propose(
            0,
            Command::Begin {
                key: key(5),
                owner,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin")
    else {
        panic!("expected ticket");
    };
    assert_eq!(
        n2.propose(
            0,
            Command::Finish {
                ticket,
                snapshot: b"snap-v1".to_vec(),
                intents: vec![b"reply-0".to_vec(), b"reply-1".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    // Out-of-order Ack (index 1 before 0) rejected; head Ack succeeds; duplicate rejected.
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: key(5),
                owner,
                seq: 1,
                index: 1,
            },
            DEADLINE,
        )
        .await
        .expect("ooo ack"),
        Outcome::Rejected(Rejection::Stale)
    );
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: key(5),
                owner,
                seq: 1,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("head ack"),
        Outcome::Acknowledged
    );
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: key(5),
                owner,
                seq: 1,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("dup ack"),
        Outcome::Rejected(Rejection::Stale)
    );

    // Heal voter 1 and verify lagging voter catches up with full entity receipt + snapshot + remaining outbox.
    n1.set_blocked_peers(&[]);
    n2.set_blocked_peers(&[]);
    n3.set_blocked_peers(&[]);
    let view = n1
        .read_chat_quorum(0, key(5), DEADLINE)
        .await
        .expect("caught up read")
        .expect("chat present");
    assert_eq!(view.done, 1);
    assert_eq!(view.snapshot, b"snap-v1");
    assert_eq!(view.outbox, vec![(1, 1, b"reply-1".to_vec())]);
    // Both committed replies remain retrievable by sequence (AC-A4.4).
    assert_eq!(
        view.committed,
        vec![(1, vec![b"reply-0".to_vec(), b"reply-1".to_vec()])]
    );

    // Full shutdown + reopen preserves entity receipt scope and state (AC-S6.4 & AC-S6.5).
    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
    let [r1, r2, r3] = start_trio(&dirs, &pki, true).await;
    assert_eq!(
        r1.propose(0, cmd, DEADLINE).await.expect("reopen dup"),
        Outcome::Duplicate(1)
    );
    let reopened_view = r2
        .read_chat_quorum(0, key(5), DEADLINE)
        .await
        .expect("read")
        .expect("chat");
    assert_eq!(reopened_view.snapshot, b"snap-v1");
    assert_eq!(reopened_view.outbox, vec![(1, 1, b"reply-1".to_vec())]);
    for node in [r1, r2, r3] {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn ac_s6_6_latency_disk_bytes_and_control_headroom_under_admission_backpressure() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("s6-test", &VOTERS);

    let mut nodes = Vec::new();
    for (idx, &id) in VOTERS.iter().enumerate() {
        let mut cfg = NodeConfig::voter("s6-test", id, VOTERS, dirs[idx].clone(), pki[&id].clone());
        cfg.max_pending_admits = 1; // tight admission headroom to prove control bypasses it
        nodes.push(ClusterNode::start(cfg).await.expect("start"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr).await.expect("connect");
            }
        }
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("trio");

    // Measure steady-state quorum commit latency and on-disk bytes per event.
    let t0 = Instant::now();
    for i in 1..=10_i64 {
        let out = n1
            .propose(0, Command::enqueue(key(1), i, b"evt".to_vec()), DEADLINE)
            .await
            .expect("admit");
        assert_eq!(out, Outcome::Admitted(u64::try_from(i).expect("pos")));
    }
    let elapsed = t0.elapsed();
    let img_bytes = fs::metadata(dirs[0].join("shard_0_node_1.rlci"))
        .expect("image metadata")
        .len();
    assert!(
        elapsed < Duration::from_secs(5),
        "10 commits took {elapsed:?}"
    );
    assert!(
        img_bytes > 0 && img_bytes < 64 * 1024,
        "unexpected disk size {img_bytes}"
    );

    // Control headroom: even while flooding concurrent Admit calls on n1, a control Barrier
    // is never rejected with AdmissionBackpressure and completes cleanly.
    let mut admit_futs = Vec::new();
    for i in 11..=20_i64 {
        let h = n1.clone();
        admit_futs.push(tokio::spawn(async move {
            h.propose(0, Command::enqueue(key(2), i, b"flood".to_vec()), DEADLINE)
                .await
        }));
    }
    let control = n1.propose(0, Command::Barrier, DEADLINE).await;
    assert_eq!(
        control.expect("control must bypass admit limit"),
        Outcome::Barrier
    );
    for fut in admit_futs {
        let res = fut.await.expect("join");
        assert!(
            matches!(
                res,
                Ok(Outcome::Admitted(_)) | Err(ClusterError::AdmissionBackpressure)
            ),
            "unexpected result: {res:?}"
        );
    }

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

#[test]
fn disk_boot_id_is_strictly_monotonic_across_restarts() {
    let temp = TempDir::new().expect("tempdir");
    let b1 = DiskReplicaStore::next_boot_id(Path::new(temp.path()), 1).expect("boot 1");
    let b2 = DiskReplicaStore::next_boot_id(Path::new(temp.path()), 1).expect("boot 2");
    let b3 = DiskReplicaStore::next_boot_id(Path::new(temp.path()), 1).expect("boot 3");
    assert_eq!((b1, b2, b3), (1, 2, 3));
}
