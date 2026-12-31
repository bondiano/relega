//! Phase 0 / Phase 1 P0 safety, crash-recovery, delivery, mTLS, and worker regression tests
//! for `relega-cluster-net`.

mod common;

use std::fs;
use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::{ChatKey, Command, NodeId, Outcome, ReplicaConfig};
use relega_cluster_net::tls::extract_verified_node_id;
use relega_cluster_net::{
    ClusterNode, DeliveryId, DeliveryOutcome, DiskClaimLog, DiskReplicaStore, EffectReceiver,
    ExternalDeliveryWorker, NodeConfig, PeerState, negotiate_wire_version, rank_candidates,
};
use rustls::pki_types::CertificateDer;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

struct RejectOnceThenConfirmReceiver {
    calls: AtomicUsize,
}

impl EffectReceiver for RejectOnceThenConfirmReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(&self, _id: DeliveryId, _payload: &[u8]) -> impl Future<Output = DeliveryOutcome> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        ready(if n == 0 {
            DeliveryOutcome::Rejected(String::from("HTTP 429 rate limited"))
        } else {
            DeliveryOutcome::Confirmed
        })
    }
}

struct CountingNonDedupReceiver {
    calls: AtomicUsize,
    lose_first_response: bool,
}

impl EffectReceiver for CountingNonDedupReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(&self, _id: DeliveryId, _payload: &[u8]) -> impl Future<Output = DeliveryOutcome> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        ready(if n == 0 && self.lose_first_response {
            DeliveryOutcome::ResponseLost(String::from("socket dropped after receiver applied"))
        } else {
            DeliveryOutcome::Confirmed
        })
    }
}

async fn start_trio(temp: &TempDir) -> [ClusterNode; 3] {
    let pki = generate_cluster_pki("p0-net", &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let cfg = NodeConfig::voter(
            "p0-net",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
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
    nodes.try_into().expect("three voters")
}

#[test]
fn corrupt_boot_file_must_error_instead_of_resetting_boot_id_to_one() {
    let temp = TempDir::new().expect("tempdir");
    let first = DiskReplicaStore::next_boot_id(temp.path(), 1).expect("boot 1");
    assert_eq!(first, 1);
    let second = DiskReplicaStore::next_boot_id(temp.path(), 1).expect("boot 2");
    assert_eq!(second, 2);

    fs::write(temp.path().join("node_1.boot"), b"corrupted-bytes\n").expect("corrupt boot");
    let res = DiskReplicaStore::next_boot_id(temp.path(), 1);
    assert!(
        res.is_err(),
        "corrupt .boot file MUST fail loud instead of silently resetting boot_id to 1 (got {res:?})"
    );
}

#[test]
fn zero_filled_torn_wal_tail_must_recover_cleanly() {
    let temp = TempDir::new().expect("tempdir");
    let (store, _) =
        DiskReplicaStore::open(temp.path(), 0, 1, VOTERS, true, 16, 3, false).expect("open");
    // Append 32 zero bytes to simulate a preallocated / zero-filled torn extent after power cut.
    let mut wal = fs::read(store.wal_path()).expect("read wal");
    wal.extend_from_slice(&[0_u8; 32]);
    fs::write(store.wal_path(), &wal).expect("write zero tail");
    drop(store);

    let (_, reopened) = DiskReplicaStore::open(temp.path(), 0, 1, VOTERS, true, 16, 3, true)
        .expect("zero-filled torn WAL tail must truncate cleanly instead of bricking startup");
    assert_eq!(reopened.last_slot(), 0);
}

#[test]
fn parse_node_id_must_ignore_spoofed_marker_in_issuer_dn() {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    // Adversarial Issuer CN containing "relega-node-999." appears BEFORE Subject in X.509 DER!
    ca_dn.push(DnType::CommonName, "relega-node-999.evil-ca");
    ca_params.distinguished_name = ca_dn;
    let issuer = Issuer::new(ca_params, ca_key);

    let leaf_key = KeyPair::generate().expect("leaf key");
    let mut leaf_params = CertificateParams::new(vec!["localhost".to_owned()]).expect("leaf");
    let mut leaf_dn = DistinguishedName::new();
    leaf_dn.push(DnType::CommonName, "relega-node-2.relega");
    leaf_params.distinguished_name = leaf_dn;
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &issuer)
        .expect("sign leaf");

    let certs = [CertificateDer::from(leaf_cert.der().to_vec())];
    let parsed = extract_verified_node_id(Some(&certs)).expect("extract node id");
    assert_eq!(
        parsed, 2,
        "X.509 parser must read Subject CN (2), not spoofed Issuer DN (999)"
    );
}

#[tokio::test]
async fn rejected_429_delivery_must_not_wedge_chat_into_unknown() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_trio(&temp).await;
    let key = ChatKey::entity(100, 1);

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"hello".to_vec()),
            DEADLINE,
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
                snapshot: b"s1".to_vec(),
                intents: vec![b"send-msg-1".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    let claims = DiskClaimLog::open(temp.path().join("claims_n1")).expect("claims");
    let worker = ExternalDeliveryWorker::new(claims);
    let receiver = RejectOnceThenConfirmReceiver {
        calls: AtomicUsize::new(0),
    };

    // First attempt gets HTTP 429 Rejected (explicitly NOT applied by receiver).
    let first = worker
        .dispatch_head(&n1, 0, key.clone(), owner, &receiver, DEADLINE)
        .await
        .expect("rejected 429 should be retryable, not an error");
    assert!(first.is_none());

    // Second attempt MUST succeed instead of returning DeliveryError::BlockedByUnknown!
    let second = worker
        .dispatch_head(&n1, 0, key.clone(), owner, &receiver, DEADLINE)
        .await
        .expect("retry after explicit Rejected must succeed, not wedge into Unknown");
    assert!(second.is_some());
    assert_eq!(receiver.calls.load(Ordering::SeqCst), 2);

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn cross_node_failover_with_separate_claim_dirs_must_not_duplicate_non_idempotent_send() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_trio(&temp).await;
    let key = ChatKey::entity(101, 1);

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"charge-card".to_vec()),
            DEADLINE,
        )
        .await
        .expect("admit"),
        Outcome::Admitted(1)
    );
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
    assert_eq!(
        n1.propose(
            0,
            Command::Finish {
                ticket,
                snapshot: b"s1".to_vec(),
                intents: vec![b"charge-100usd".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    let receiver = Arc::new(CountingNonDedupReceiver {
        calls: AtomicUsize::new(0),
        lose_first_response: true,
    });

    // Node 1 has its OWN local disk dir `claims_n1`.
    let w1 = ExternalDeliveryWorker::new(
        DiskClaimLog::open(temp.path().join("claims_n1")).expect("claims n1"),
    );
    let r1 = w1
        .dispatch_head(&n1, 0, key.clone(), o1, receiver.as_ref(), DEADLINE)
        .await;
    assert!(
        r1.is_err(),
        "lost response on non-dedup sink must mark Unknown"
    );
    assert_eq!(receiver.calls.load(Ordering::SeqCst), 1);

    // Ownership moves to Node 2, which has its OWN separate local disk dir `claims_n2`!
    let o2 = n1
        .handoff(0, key.clone(), o1, n2.worker(), |_| true, DEADLINE)
        .await
        .expect("handoff 1->2");
    let w2 = ExternalDeliveryWorker::new(
        DiskClaimLog::open(temp.path().join("claims_n2")).expect("claims n2"),
    );
    let r2 = w2
        .dispatch_head(&n2, 0, key.clone(), o2, receiver.as_ref(), DEADLINE)
        .await;
    assert!(
        r2.is_err(),
        "node 2 MUST see replicated Unknown state and refuse to double-send!"
    );
    assert_eq!(
        receiver.calls.load(Ordering::SeqCst),
        1,
        "non-idempotent receiver must NEVER be invoked twice across cross-node failover"
    );

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

struct SlowConfirmReceiver {
    calls: AtomicUsize,
}

impl EffectReceiver for SlowConfirmReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    async fn deliver(&self, _id: DeliveryId, _payload: &[u8]) -> DeliveryOutcome {
        sleep(Duration::from_millis(80)).await;
        self.calls.fetch_add(1, Ordering::SeqCst);
        DeliveryOutcome::Confirmed
    }
}

#[tokio::test]
async fn concurrent_dispatch_head_serializes_per_key_and_prunes_delivered_after_ack() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_trio(&temp).await;
    let key = ChatKey::entity(102, 1);

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"m1".to_vec()),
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
                snapshot: b"s1".to_vec(),
                intents: vec![b"once".to_vec()],
            },
            DEADLINE,
        )
        .await
        .expect("finish"),
        Outcome::Finished
    );

    let worker = Arc::new(ExternalDeliveryWorker::new(
        DiskClaimLog::open(temp.path().join("claims_conc")).expect("claims"),
    ));
    let receiver = Arc::new(SlowConfirmReceiver {
        calls: AtomicUsize::new(0),
    });

    // Launch two concurrent dispatch_head calls for the SAME key!
    let (r1, r2) = tokio::join!(
        worker.dispatch_head(&n1, 0, key.clone(), owner, receiver.as_ref(), DEADLINE),
        worker.dispatch_head(&n1, 0, key.clone(), owner, receiver.as_ref(), DEADLINE),
    );
    let d1 = r1.expect("first dispatch must not fail into Unknown");
    let d2 = r2.expect("second dispatch must observe empty outbox, not Unknown");
    assert_eq!(receiver.calls.load(Ordering::SeqCst), 1);
    assert!(d1.is_some() ^ d2.is_some());

    // Local Delivered tombstone must be deleted after Command::Ack so DiskClaimLog stays bounded.
    let delivery_id = DeliveryId {
        key,
        seq: 1,
        index: 0,
    };
    assert_eq!(worker.claim_state(&delivery_id).expect("claim_state"), None);

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn stalled_peer_handshake_times_out_without_hanging_dial_lock() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p0-stall", &VOTERS);
    let mut cfg = NodeConfig::voter(
        "p0-stall",
        1,
        VOTERS,
        temp.path().join("n1"),
        pki[&1].clone(),
    );
    cfg.handshake_timeout = Duration::from_millis(200);
    let n1 = ClusterNode::start(cfg).await.expect("start n1");

    // Bind a black-hole TCP listener that accepts sockets and never completes TLS.
    let blackhole = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let bh_addr = blackhole.local_addr().expect("addr");
    let accept_task = tokio::spawn(async move {
        let (_stream, _) = blackhole.accept().await.expect("accept");
        sleep(Duration::from_secs(10)).await;
    });

    let started = Instant::now();
    let res = n1.connect_peer(2, bh_addr).await;
    assert!(res.is_err(), "black-hole peer handshake must time out");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "handshake_timeout must bound connect_peer promptly (took {:?})",
        started.elapsed()
    );

    accept_task.abort();
    n1.shutdown().await;
}

#[tokio::test]
async fn swim_promotes_unreachable_peer_to_dead_and_excludes_from_candidates() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p0-swim", &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            "p0-swim",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.swim_probe_interval = Duration::from_millis(50);
        cfg.swim_probe_timeout = Duration::from_millis(60);
        cfg.swim_suspicion_timeout = Duration::from_millis(250);
        nodes.push(ClusterNode::start(cfg).await.expect("start"));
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
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3");

    // Shut down node 3 cleanly; SWIM probes on n1 must transition node 3 -> Suspect -> Dead.
    n3.shutdown().await;
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut saw_dead = false;
    while Instant::now() < deadline {
        let peers = n1.peers();
        if peers
            .iter()
            .any(|p| p.node_id == 3 && p.state == PeerState::Dead)
        {
            saw_dead = true;
            let ranked = rank_candidates("chat-swim-check", &peers, None);
            assert!(
                !ranked.iter().any(|p| p.node_id == 3),
                "Dead peer 3 MUST be excluded from rank_candidates"
            );
            break;
        }
        sleep(Duration::from_millis(40)).await;
    }
    assert!(saw_dead, "SWIM must promote unreachable node 3 to Dead");

    for n in [n1, n2] {
        n.shutdown().await;
    }
}

#[test]
fn wire_v3_version_negotiation_supports_n_and_n_minus_1() {
    assert_eq!(negotiate_wire_version(3, 3, 3, 3), Some(3));
    assert_eq!(negotiate_wire_version(3, 4, 3, 3), Some(3));
    assert_eq!(negotiate_wire_version(3, 4, 4, 5), Some(4));
    assert_eq!(negotiate_wire_version(3, 3, 4, 5), None);
}

#[tokio::test]
async fn read_index_performs_zero_wal_appends_and_zero_fsyncs_on_steady_leader() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_trio(&temp).await;
    let key = ChatKey::entity(201, 1);

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"seed".to_vec()),
            DEADLINE
        )
        .await
        .expect("seed"),
        Outcome::Admitted(1)
    );
    // Wait briefly so followers apply slot 1 and stop writing WAL.
    sleep(Duration::from_millis(50)).await;

    let before: Vec<_> = [&n1, &n2, &n3]
        .iter()
        .map(|n| n.shard_disk_stats(0).expect("stats"))
        .collect();
    let slot_before = n1.local_shard_meta(0).await.expect("meta").1;

    for _ in 0..20 {
        let view = n1
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("read_chat_quorum")
            .expect("chat exists");
        assert_eq!(view.inbox.len(), 1);
    }
    assert!(n1.is_shard_healthy(0, DEADLINE).await);

    let after: Vec<_> = [&n1, &n2, &n3]
        .iter()
        .map(|n| n.shard_disk_stats(0).expect("stats"))
        .collect();
    let slot_after = n1.local_shard_meta(0).await.expect("meta").1;

    assert_eq!(
        slot_after, slot_before,
        "ReadIndex must not consume any consensus slot"
    );
    for (idx, (b, a)) in before.iter().zip(after.iter()).enumerate() {
        assert_eq!(
            a,
            b,
            "node {} performed disk WAL writes/fsyncs during ReadIndex: before={b:?} after={a:?}",
            idx + 1
        );
    }

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn leader_lease_serves_linearizable_reads_with_zero_wal_and_fsync() {
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("p2-lease", &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            "p2-lease",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.replica_config = ReplicaConfig {
            leader_lease_ticks: Some(30),
            ..ReplicaConfig::default()
        };
        nodes.push(ClusterNode::start(cfg).await.expect("start"));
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
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3");
    let key = ChatKey::entity(202, 1);

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"leased".to_vec()),
            DEADLINE
        )
        .await
        .expect("seed"),
        Outcome::Admitted(1)
    );
    let before = n1.shard_disk_stats(0).expect("stats");
    for _ in 0..20 {
        let view = n1
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("lease read")
            .expect("chat exists");
        assert_eq!(view.inbox.len(), 1);
    }
    let after = n1.shard_disk_stats(0).expect("stats");
    assert_eq!(before, after, "LeaderLease reads must do 0 WAL/fsync");

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn transfer_leadership_hands_off_steady_leader_to_target() {
    let temp = TempDir::new().expect("tempdir");
    let [n1, n2, n3] = start_trio(&temp).await;
    let key = ChatKey::entity(203, 1);

    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 1, b"m1".to_vec()),
            DEADLINE
        )
        .await
        .expect("seed"),
        Outcome::Admitted(1)
    );
    assert_eq!(n1.known_leader(0), Some(1));

    n1.transfer_leadership(0, 2).await.expect("transfer to 2");

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut transferred = false;
    while Instant::now() < deadline {
        if n2.known_leader(0) == Some(2) {
            transferred = true;
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }
    assert!(
        transferred,
        "node 2 must assume steady leadership after TransferLeadership"
    );

    // Subsequent write through node 1 forwards cleanly to the new leader (node 2) and commits.
    assert_eq!(
        n1.propose(
            0,
            Command::enqueue(key.clone(), 2, b"m2".to_vec()),
            DEADLINE
        )
        .await
        .expect("post-transfer write"),
        Outcome::Admitted(2)
    );

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}
