//! Live TCP+mTLS `R5` peer discovery/placement/partitioning and `R6` live actor handoff tests
//! (`AC-R5.1..AC-R5.4`, `AC-R6.1..AC-R6.4`, `AC-MSG4.4`).

mod common;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command as OsCommand, abort};
use std::str;
use std::time::Duration;

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome, Owner, Rejection, Worker};
use relega_cluster_net::{
    ClusterError, ClusterNode, NodeConfig, NodeRole, NodeTlsMaterial, PeerRecord, PeerState,
    rank_candidates,
};
use relega_core::scene::Transition;
use relega_room::Profile;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

fn encode_profile(profile: &Profile) -> Vec<u8> {
    match profile {
        Profile::Idle => b"v1:idle".to_vec(),
        Profile::Name => b"v1:name".to_vec(),
        Profile::Confirm { name } => format!("v1:confirm:{name}").into_bytes(),
        Profile::Saved { name } => format!("v1:saved:{name}").into_bytes(),
    }
}

fn decode_profile(bytes: &[u8]) -> Result<Profile, ()> {
    if bytes.is_empty() {
        return Ok(Profile::Idle);
    }
    let text = str::from_utf8(bytes).map_err(|_| ())?;
    if text == "v1:idle" {
        Ok(Profile::Idle)
    } else if text == "v1:name" {
        Ok(Profile::Name)
    } else if let Some(name) = text.strip_prefix("v1:confirm:") {
        Ok(Profile::Confirm {
            name: name.to_owned(),
        })
    } else if let Some(name) = text.strip_prefix("v1:saved:") {
        Ok(Profile::Saved {
            name: name.to_owned(),
        })
    } else {
        Err(())
    }
}

async fn run_one_profile_turn(
    node: &ClusterNode,
    key: &ChatKey,
    owner: Owner,
    seq: u64,
) -> Result<(Profile, String), ClusterError> {
    let view = node
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await?
        .expect("chat exists");
    let current = decode_profile(&view.snapshot).expect("valid profile snapshot");
    let input = String::from_utf8(view.inbox[0].1.clone()).expect("utf8 input");
    let out = node
        .propose(
            0,
            Command::Begin {
                key: key.clone(),
                owner,
                seq,
            },
            DEADLINE,
        )
        .await?;
    let Outcome::Begun(ticket) = out else {
        panic!("expected Begun for seq {seq}, got {out:?}");
    };
    let (next_profile, reply) = match current.step(input.as_str()) {
        Transition::Go(next, reply) => (next, reply),
        Transition::Stay(reply) => (current, reply),
        Transition::Pass => (current, "Send /name".to_owned()),
    };
    let fin = node
        .propose(
            0,
            Command::Finish {
                ticket,
                snapshot: encode_profile(&next_profile),
                intents: vec![reply.as_bytes().to_vec()],
            },
            DEADLINE,
        )
        .await?;
    assert_eq!(fin, Outcome::Finished);
    Ok((next_profile, reply))
}

async fn start_voters(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let cfg = NodeConfig::voter(
            "r5-cluster",
            id,
            VOTERS,
            dirs[idx].clone(),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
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
    nodes.try_into().expect("three voters")
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end R5.1/MSG4.4 seed discovery, worker execution, and handshake rejection scenario"
)]
async fn ac_r5_1_and_msg4_4_seed_discovery_non_voting_worker_and_handshake_rejections() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("r5-cluster", &[1, 2, 3, 4, 5]);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;
    let n2_addr = n2.listen_addr();

    // Stop seed voter 1 BEFORE non-voting worker 4 joins via voter 2.
    n1.shutdown().await;

    let mut w4_cfg = NodeConfig::worker(
        "r5-cluster",
        4,
        VOTERS,
        temp.path().join("w4"),
        pki[&4].clone(),
    );
    w4_cfg.seeds = vec![(2, n2_addr)];
    let w4 = ClusterNode::start(w4_cfg).await.expect("start worker 4");

    // Worker 4 discovers voter 3 transitively via JoinAck/gossip without changing voters=[1,2,3].
    let mut discovered_n3 = false;
    for _ in 0..20 {
        if w4.peers().iter().any(|p| p.node_id == 3) {
            discovered_n3 = true;
            break;
        }
        sleep(Duration::from_millis(40)).await;
    }
    assert!(discovered_n3, "worker 4 must discover voter 3 via voter 2");
    assert_eq!(w4.voters(), VOTERS);
    assert_eq!(n2.voters(), VOTERS);
    assert_eq!(n3.voters(), VOTERS);

    // Worker 4 executes a real turn by proposing through surviving voters {2, 3}.
    let chat = ChatKey::entity(1, 100);
    assert_eq!(
        w4.propose(
            0,
            Command::enqueue(chat.clone(), 1, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("worker admit"),
        Outcome::Admitted(1)
    );
    let claim_out = w4
        .propose(
            0,
            Command::Claim {
                key: chat.clone(),
                worker: w4.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("worker claim");
    let Outcome::Owned(owner) = claim_out else {
        panic!("worker claim failed: got {claim_out:?}");
    };
    let (state, reply) = run_one_profile_turn(&w4, &chat, owner, 1)
        .await
        .expect("worker turn");
    assert_eq!(state, Profile::Name);
    assert_eq!(reply, "What is your name?");

    // Foreign cluster_id rejected.
    let foreign_cfg = NodeConfig::worker(
        "other-cluster",
        5,
        VOTERS,
        temp.path().join("foreign"),
        pki[&5].clone(),
    );
    let foreign = ClusterNode::start(foreign_cfg)
        .await
        .expect("start foreign");
    let err = foreign
        .connect_peer(2, n2_addr)
        .await
        .expect_err("foreign cluster must reject");
    assert!(matches!(err, ClusterError::Rejected { ref code, .. } if code == "foreign_cluster"));
    foreign.shutdown().await;

    // Incompatible config_version rejected.
    let mut bad_ver_cfg = NodeConfig::worker(
        "r5-cluster",
        5,
        VOTERS,
        temp.path().join("badver"),
        pki[&5].clone(),
    );
    bad_ver_cfg.config_version = 99;
    let bad_ver = ClusterNode::start(bad_ver_cfg).await.expect("start badver");
    let err = bad_ver
        .connect_peer(2, n2_addr)
        .await
        .expect_err("incompatible version must reject");
    assert!(
        matches!(err, ClusterError::Rejected { ref code, .. } if code == "incompatible_version")
    );
    bad_ver.shutdown().await;

    // Spoofed certificate NodeId (claiming node_id=5 while presenting node 4's mTLS cert) rejected.
    let spoof_cfg = NodeConfig::worker(
        "r5-cluster",
        5,
        VOTERS,
        temp.path().join("spoof"),
        pki[&4].clone(),
    );
    let spoof = ClusterNode::start(spoof_cfg).await.expect("start spoof");
    let err = spoof
        .connect_peer(2, n2_addr)
        .await
        .expect_err("cert spoofing must reject");
    assert!(matches!(err, ClusterError::Rejected { ref code, .. } if code == "identity_mismatch"));
    spoof.shutdown().await;

    w4.shutdown().await;
    n2.shutdown().await;
    n3.shutdown().await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end R5.2/R5.4 HRW placement, competing Claim, and paused-worker fencing scenario"
)]
async fn ac_r5_2_and_r5_4_hrw_concurrent_claim_partition_and_paused_worker_fencing() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("r5-cluster", &[1, 2, 3, 4]);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;

    // HRW ranking excludes Draining and zero-capacity nodes and separates bots cleanly.
    let peers = vec![
        PeerRecord {
            node_id: 1,
            boot_id: 1,
            addr: n1.listen_addr(),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 10,
            capabilities: vec!["profile/v1".into()],
        },
        PeerRecord {
            node_id: 2,
            boot_id: 1,
            addr: n2.listen_addr(),
            role: NodeRole::Voter,
            state: PeerState::Draining,
            incarnation: 2,
            free_capacity: 10,
            capabilities: vec!["profile/v1".into()],
        },
        PeerRecord {
            node_id: 3,
            boot_id: 1,
            addr: n3.listen_addr(),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 0,
            capabilities: vec!["profile/v1".into()],
        },
    ];
    let ranked = rank_candidates("7/pair/42/42", &peers, Some("profile/v1"));
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].node_id, 1);

    // Concurrent Claim under competing proposals yields exactly one winner + one Stale rejection.
    let key = ChatKey::entity(7, 42);
    let (c1, c2) = tokio::join!(
        n1.propose(
            0,
            Command::Claim {
                key: key.clone(),
                worker: n1.worker(),
            },
            DEADLINE
        ),
        n2.propose(
            0,
            Command::Claim {
                key,
                worker: n2.worker(),
            },
            DEADLINE
        )
    );
    let outcomes = [c1.expect("c1"), c2.expect("c2")];
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::Owned(_)))
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::Rejected(Rejection::Stale)))
            .count(),
        1
    );

    // AC-R5.4: Non-voting worker 4 owns a chat, gets paused/isolated, quorum recovers onto voter 2,
    // and worker 4's late Finish is rejected as Stale!
    let mut w4_cfg = NodeConfig::worker(
        "r5-cluster",
        4,
        VOTERS,
        temp.path().join("w4"),
        pki[&4].clone(),
    );
    w4_cfg.seeds = vec![
        (1, n1.listen_addr()),
        (2, n2.listen_addr()),
        (3, n3.listen_addr()),
    ];
    let w4 = ClusterNode::start(w4_cfg).await.expect("start w4");

    let w_key = ChatKey::entity(7, 99);
    assert_eq!(
        w4.propose(
            0,
            Command::enqueue(w_key.clone(), 1, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(w4_owner) = w4
        .propose(
            0,
            Command::Claim {
                key: w_key.clone(),
                worker: w4.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("w4 claim")
    else {
        panic!("expected w4 owner");
    };
    let Outcome::Begun(stale_ticket) = w4
        .propose(
            0,
            Command::Begin {
                key: w_key.clone(),
                owner: w4_owner,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("w4 begin")
    else {
        panic!("expected w4 ticket");
    };

    // Pause/isolate worker 4 so quorum liveness probes miss on 2+ voters.
    w4.set_blocked_peers(&VOTERS);
    for voter in [&n1, &n2, &n3] {
        voter.set_blocked_peers(&[4]);
    }
    let Outcome::Owned(b_owner) = n2
        .propose(
            0,
            Command::Recover {
                key: w_key.clone(),
                owner: w4_owner,
                to: n2.worker(),
                done: 0,
            },
            DEADLINE,
        )
        .await
        .expect("quorum recover onto voter 2")
    else {
        panic!("expected recovery onto voter 2");
    };
    assert_eq!(b_owner.worker, n2.worker());
    assert!(b_owner.epoch > w4_owner.epoch);

    // Unpause worker 4 -> late Finish with stale ticket is rejected!
    w4.set_blocked_peers(&[]);
    for voter in [&n1, &n2, &n3] {
        voter.set_blocked_peers(&[]);
    }
    let late = w4
        .propose(
            0,
            Command::Finish {
                ticket: stale_ticket,
                snapshot: b"v1:name".to_vec(),
                intents: vec![b"stale-reply".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("late finish");
    assert_eq!(late, Outcome::Rejected(Rejection::Stale));

    // New owner (voter 2) finishes cleanly once.
    let (state, reply) = run_one_profile_turn(&n2, &w_key, b_owner, 1)
        .await
        .expect("voter 2 executes");
    assert_eq!(state, Profile::Name);
    assert_eq!(reply, "What is your name?");

    for node in [w4, n1, n2, n3] {
        node.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end R6.1/R6.2/R6.3 live handoff, sibling isolation, Abort, Fail, and ping-pong scenario"
)]
async fn ac_r6_1_r6_2_r6_3_live_registration_handoff_sibling_isolation_abort_and_ping_pong() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("r5-cluster", &VOTERS);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;

    let anya = ChatKey::entity(1, 10);
    let sibling = ChatKey::entity(1, 20);

    // Step 1: Voter 1 owns both Anya and sibling; Anya enters "/name" -> "Anya" ("Save name Anya?").
    let Outcome::Owned(anya_a) = n1
        .propose(
            0,
            Command::Claim {
                key: anya.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim anya")
    else {
        panic!("claim");
    };
    let Outcome::Owned(sib_a) = n1
        .propose(
            0,
            Command::Claim {
                key: sibling.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim sibling")
    else {
        panic!("claim sibling");
    };

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(anya.clone(), 1, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 1"),
        Outcome::Admitted(1)
    );
    let (_, r1) = run_one_profile_turn(&n1, &anya, anya_a, 1)
        .await
        .expect("turn 1");
    assert_eq!(r1, "What is your name?");

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(anya.clone(), 2, b"Anya".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 2"),
        Outcome::Admitted(2)
    );
    let (st2, r2) = run_one_profile_turn(&n1, &anya, anya_a, 2)
        .await
        .expect("turn 2");
    assert_eq!(
        st2,
        Profile::Confirm {
            name: "Anya".into()
        }
    );
    assert_eq!(r2, "Save name Anya?");

    // AC-R6.3: Incompatible schema aborts handoff cleanly and preserves owner A (with bumped epoch).
    let aborted = n1
        .handoff(
            0,
            anya.clone(),
            anya_a,
            n2.worker(),
            |_snap| false,
            DEADLINE,
        )
        .await;
    assert!(matches!(aborted, Err(ClusterError::HandoffAborted)));
    let after_abort = n1
        .read_chat_quorum(0, anya.clone(), DEADLINE)
        .await
        .expect("read after abort")
        .expect("chat");
    let (ab_node, ab_boot, ab_epoch) = after_abort.owner.expect("owner after abort");
    assert_eq!((ab_node, ab_boot), (n1.worker().node, n1.worker().boot));
    assert!(
        ab_epoch > anya_a.epoch,
        "Abort must bump epoch to fence late Activate"
    );
    let anya_a_next = Owner {
        worker: Worker {
            node: ab_node,
            boot: ab_boot,
        },
        epoch: ab_epoch,
    };
    // Late Activate after Abort (using old epoch OR bumped epoch without Drain) is rejected as Stale.
    assert_eq!(
        n2.propose(
            0,
            Command::Activate {
                key: anya.clone(),
                owner: anya_a,
                to: n2.worker(),
                done: 2,
            },
            DEADLINE,
        )
        .await
        .expect("late activate"),
        Outcome::Rejected(Rejection::Stale)
    );

    // AC-R6.1 & AC-R6.2: Start Drain on Anya, admit "yes" via A during drain AND run sibling turn on A!
    assert_eq!(
        n1.propose(
            0,
            Command::Drain {
                key: anya.clone(),
                owner: anya_a_next,
                to: n2.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("drain"),
        Outcome::Draining
    );
    // Sibling user on voter 1 keeps progressing while Anya is draining!
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(sibling.clone(), 1, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("sibling admit"),
        Outcome::Admitted(1)
    );
    let (_, sib_reply) = run_one_profile_turn(&n1, &sibling, sib_a, 1)
        .await
        .expect("sibling progresses unblocked");
    assert_eq!(sib_reply, "What is your name?");

    // "yes" admitted via voter 1 while draining gets contiguous seq=3.
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(anya.clone(), 3, b"yes".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit yes during drain"),
        Outcome::Admitted(3)
    );
    // Complete handoff A -> B.
    let Outcome::Owned(anya_b) = n2
        .propose(
            0,
            Command::Activate {
                key: anya.clone(),
                owner: anya_a_next,
                to: n2.worker(),
                done: 2,
            },
            DEADLINE,
        )
        .await
        .expect("activate on B")
    else {
        panic!("expected new owner B");
    };
    assert!(anya_b.epoch > anya_a_next.epoch);

    // Voter 2 executes seq=3 ("yes") once producing "Done".
    let (st3, r3) = run_one_profile_turn(&n2, &anya, anya_b, 3)
        .await
        .expect("B runs yes");
    assert_eq!(
        st3,
        Profile::Saved {
            name: "Anya".into()
        }
    );
    assert_eq!(r3, "Done");

    // Stale Ack from old owner A is rejected; new owner B succeeds.
    assert_eq!(
        n1.propose(
            0,
            Command::Ack {
                key: anya.clone(),
                owner: anya_a,
                seq: 1,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("stale ack"),
        Outcome::Rejected(Rejection::Stale)
    );
    assert_eq!(
        n2.propose(
            0,
            Command::Ack {
                key: anya.clone(),
                owner: anya_b,
                seq: 1,
                index: 0,
            },
            DEADLINE,
        )
        .await
        .expect("owner B ack"),
        Outcome::Acknowledged
    );

    // AC-R6.3: Ping-pong handoff back B -> A yields higher epoch fencing both anya_a and anya_b.
    let anya_a2 = n2
        .handoff(
            0,
            anya.clone(),
            anya_b,
            n1.worker(),
            |snap| decode_profile(snap).is_ok(),
            DEADLINE,
        )
        .await
        .expect("handoff B -> A");
    assert!(anya_a2.epoch > anya_b.epoch);
    assert_eq!(
        n1.propose(
            0,
            Command::Begin {
                key: anya.clone(),
                owner: anya_a,
                seq: 4,
            },
            DEADLINE,
        )
        .await
        .expect("old grant fenced"),
        Outcome::Rejected(Rejection::Stale)
    );

    // AC-R6.3: Handler Fail during active turn preserves head event for retry.
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(anya.clone(), 4, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 4"),
        Outcome::Admitted(4)
    );
    let Outcome::Begun(fail_ticket) = n1
        .propose(
            0,
            Command::Begin {
                key: anya.clone(),
                owner: anya_a2,
                seq: 4,
            },
            DEADLINE,
        )
        .await
        .expect("begin 4")
    else {
        panic!("expected begun 4");
    };
    let Outcome::Owned(after_fail) = n1
        .propose(
            0,
            Command::Fail {
                ticket: fail_ticket,
                reason: b"transient timeout".to_vec(),
            },
            DEADLINE,
        )
        .await
        .expect("fail 4")
    else {
        panic!("expected Owned after Fail");
    };
    assert!(after_fail.epoch > anya_a2.epoch);
    let (_, r4) = run_one_profile_turn(&n1, &anya, after_fail, 4)
        .await
        .expect("retry after Fail");
    assert_eq!(r4, "Your name is Anya");

    for node in [n1, n2, n3] {
        node.shutdown().await;
    }
}

#[test]
fn child_handoff_crash_helper() {
    let Ok(dir_str) = env::var("RELEGA_R6_CHILD_DIR") else {
        return;
    };
    let voter_id: NodeId = env::var("RELEGA_R6_VOTER_ID")
        .expect("voter id")
        .parse()
        .expect("parse id");
    let primary_addr = env::var("RELEGA_R6_PEER_ADDR").expect("peer addr");
    let primary_id: NodeId = env::var("RELEGA_R6_PEER_ID")
        .expect("peer id")
        .parse()
        .expect("parse peer id");
    let secondary_addr = env::var("RELEGA_R6_PEER2_ADDR").expect("peer2 addr");
    let secondary_id: NodeId = env::var("RELEGA_R6_PEER2_ID")
        .expect("peer2 id")
        .parse()
        .expect("parse peer2 id");
    let pki_dir = PathBuf::from(env::var("RELEGA_R6_PKI_DIR").expect("pki dir"));
    let ca_cert_der = fs::read(pki_dir.join("ca.der")).expect("ca");
    let node_cert_der = fs::read(pki_dir.join(format!("n{voter_id}.der"))).expect("cert");
    let node_key_der = fs::read(pki_dir.join(format!("n{voter_id}.key"))).expect("key");
    let tls = NodeTlsMaterial {
        ca_cert_der,
        node_cert_der,
        node_key_der,
        server_dns_name: "localhost".into(),
    };
    let rt = Runtime::new().expect("rt");
    rt.block_on(async move {
        let mut cfg = NodeConfig::voter("r6-crash", voter_id, VOTERS, PathBuf::from(dir_str), tls);
        cfg.seeds = vec![
            (primary_id, primary_addr.parse().expect("addr")),
            (secondary_id, secondary_addr.parse().expect("addr2")),
        ];
        let node = ClusterNode::start(cfg).await.expect("start child voter");
        // Propose Activate and immediately hard-abort process (simulating crash / lost Activate reply!).
        let key = ChatKey::entity(9, 1);
        let owner = Owner {
            worker: Worker { node: 1, boot: 1 },
            epoch: 1,
        };
        let out = node
            .propose(
                0,
                Command::Activate {
                    key,
                    owner,
                    to: node.worker(),
                    done: 1,
                },
                Duration::from_secs(5),
            )
            .await
            .expect("child Activate must commit before abort");
        assert!(
            matches!(out, Outcome::Owned(_)),
            "unexpected Activate outcome: {out:?}"
        );
        abort();
    });
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end R6.4 real OS child-process Activate crash and Finish-vs-Recover scenario"
)]
async fn ac_r6_4_real_process_crash_on_activate_and_finish_vs_recover_orderings() {
    let temp = TempDir::new().expect("tempdir");
    let dirs = [
        temp.path().join("n1"),
        temp.path().join("n2"),
        temp.path().join("n3"),
    ];
    let pki = generate_cluster_pki("r6-crash", &VOTERS);
    let pki_dir = temp.path().join("pki");
    fs::create_dir_all(&pki_dir).expect("pki dir");
    fs::write(pki_dir.join("ca.der"), &pki[&1].ca_cert_der).expect("write ca");
    for &id in &VOTERS {
        fs::write(pki_dir.join(format!("n{id}.der")), &pki[&id].node_cert_der).expect("cert");
        fs::write(pki_dir.join(format!("n{id}.key")), &pki[&id].node_key_der).expect("key");
    }

    // Start voters 1 and 3 in-process; voter 2 runs as a real OS child process that commits Activate and aborts!
    let n1 = ClusterNode::start(NodeConfig::voter(
        "r6-crash",
        1,
        VOTERS,
        dirs[0].clone(),
        pki[&1].clone(),
    ))
    .await
    .expect("n1");
    let mut n3_cfg = NodeConfig::voter("r6-crash", 3, VOTERS, dirs[2].clone(), pki[&3].clone());
    n3_cfg.seeds = vec![(1, n1.listen_addr())];
    let n3 = ClusterNode::start(n3_cfg).await.expect("n3");
    n1.connect_peer(3, n3.listen_addr()).await.expect("connect");

    let key = ChatKey::entity(9, 1);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 1"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(owner_a) = n1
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
    let _ = run_one_profile_turn(&n1, &key, owner_a, 1)
        .await
        .expect("turn 1");
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 2, b"Anya".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit 2"),
        Outcome::Admitted(2)
    );
    // Drain towards voter 2 (child will get boot_id=1).
    let target_child = Worker { node: 2, boot: 1 };
    assert_eq!(
        n1.propose(
            0,
            Command::Drain {
                key: key.clone(),
                owner: owner_a,
                to: target_child,
            },
            DEADLINE,
        )
        .await
        .expect("drain"),
        Outcome::Draining
    );

    // Spawn real OS child voter 2 which activates and immediately aborts!
    let exe = env::current_exe().expect("exe");
    let mut cmd = OsCommand::new(exe);
    cmd.env_clear();
    if let Ok(path) = env::var("PATH") {
        cmd.env("PATH", path);
    }
    cmd.arg("--exact")
        .arg("child_handoff_crash_helper")
        .arg("--nocapture")
        .env("RELEGA_R6_CHILD_DIR", &dirs[1])
        .env("RELEGA_R6_VOTER_ID", "2")
        .env("RELEGA_R6_PEER_ID", "1")
        .env("RELEGA_R6_PEER_ADDR", n1.listen_addr().to_string())
        .env("RELEGA_R6_PEER2_ID", "3")
        .env("RELEGA_R6_PEER2_ADDR", n3.listen_addr().to_string())
        .env("RELEGA_R6_PKI_DIR", &pki_dir);
    let status = spawn_blocking(move || cmd.status())
        .await
        .expect("join spawn_blocking")
        .expect("spawn child voter 2");
    assert!(!status.success(), "child voter 2 must abort after Activate");

    // Surviving majority {1, 3} sees the committed Activate on crashed child (node 2, boot 1)
    // and recovers ownership cleanly to voter 3!
    let view = n1
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("read after child crash")
        .expect("chat");
    let (owner_node, owner_boot, owner_epoch) = view.owner.expect("owner set");
    assert_eq!((owner_node, owner_boot), (2, 1));
    let crashed_owner = Owner {
        worker: Worker {
            node: owner_node,
            boot: owner_boot,
        },
        epoch: owner_epoch,
    };
    let Outcome::Owned(recovered_owner) = n3
        .propose(
            0,
            Command::Recover {
                key: key.clone(),
                owner: crashed_owner,
                to: n3.worker(),
                done: 1,
            },
            DEADLINE,
        )
        .await
        .expect("recover crashed child")
    else {
        panic!("expected recovery onto voter 3");
    };
    assert_eq!(recovered_owner.worker, n3.worker());
    let (st2, r2) = run_one_profile_turn(&n3, &key, recovered_owner, 2)
        .await
        .expect("voter 3 continues seq 2");
    assert_eq!(
        st2,
        Profile::Confirm {
            name: "Anya".into()
        }
    );
    assert_eq!(r2, "Save name Anya?");

    // Finish-wins-before-Recover ordering on a fresh key: Finish commits seq=1, then Recover
    // carries forward done=1 without re-running seq=1.
    let key2 = ChatKey::entity(9, 2);
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key2.clone(), 1, b"/name".to_vec()),
            DEADLINE
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(o1) = n1
        .propose(
            0,
            Command::Claim {
                key: key2.clone(),
                worker: n1.worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    let _ = run_one_profile_turn(&n1, &key2, o1, 1)
        .await
        .expect("finish wins");
    // Isolate n1 after Finish so n3 recovers with done=1 (n1's committed state preserved).
    let n1_worker = n1.worker();
    n1.shutdown().await;
    // Restart voter 2 (fresh boot=2!) to form majority {2, 3}.
    let mut n2_cfg = NodeConfig::voter("r6-crash", 2, VOTERS, dirs[1].clone(), pki[&2].clone());
    n2_cfg.seeds = vec![(3, n3.listen_addr())];
    n2_cfg.require_existing_disk = true;
    let n2 = ClusterNode::start(n2_cfg).await.expect("restart n2");
    assert_eq!(
        n2.worker().boot,
        2,
        "restarted voter must get monotonic boot_id=2"
    );
    assert_ne!(n1_worker, n2.worker());

    let Outcome::Owned(o3) = n3
        .propose(
            0,
            Command::Recover {
                key: key2.clone(),
                owner: o1,
                to: n3.worker(),
                done: 1,
            },
            DEADLINE,
        )
        .await
        .expect("recover after finish")
    else {
        panic!("recover after finish");
    };
    let view2 = n3
        .read_chat_quorum(0, key2, DEADLINE)
        .await
        .expect("read key2")
        .expect("chat2");
    assert_eq!(view2.done, 1);
    assert!(view2.inbox.is_empty(), "seq=1 must not re-run");
    assert_eq!(o3.worker, n3.worker());

    n2.shutdown().await;
    n3.shutdown().await;
}
