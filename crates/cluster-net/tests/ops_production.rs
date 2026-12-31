//! Phase 4.1 production operations integration tests:
//! 1. Kubernetes `ClusterEnvConfig` (`POD_NAME` -> `NodeId`, `RELEGA_CLUSTER_*`, PEM files).
//! 2. Zero-downtime hot mTLS leaf-cert & CA rotation (CA1 -> CA1+CA2 -> CA2) under live
//!    consensus traffic + rejection of retired CA1 peers + corrupt PEM reload resilience.
//! 3. Production `ClusterNode::graceful_drain` (`preStop`): SWIM gossip flush, awaiting
//!    in-flight turns, live handoff of all owned chats, and shard leadership transfer.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use pretty_assertions::assert_eq;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::{ChatKey, Command, NodeId, Outcome, Worker};
use relega_cluster_net::{
    ClusterEnvConfig, ClusterNode, NodeConfig, NodeTlsMaterial, PeerState, encode_pem_block,
};
use tempfile::TempDir;
use tokio::time::sleep;

const DEADLINE: Duration = Duration::from_secs(5);

struct EphemeralCa {
    ca_der: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

impl EphemeralCa {
    fn generate(name: &str) -> Self {
        let ca_key = KeyPair::generate().expect("ca key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut ca_dn = DistinguishedName::new();
        ca_dn.push(DnType::CommonName, name.to_owned());
        ca_params.distinguished_name = ca_dn;
        let ca_cert = ca_params.self_signed(&ca_key).expect("self-sign ca");
        let ca_der = ca_cert.der().to_vec();
        let issuer = Issuer::new(ca_params, ca_key);
        Self { ca_der, issuer }
    }

    fn issue_node(&self, cluster_id: &str, node_id: NodeId) -> NodeTlsMaterial {
        let leaf_key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("node-{node_id}.{cluster_id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{node_id}.relega"));
        params.distinguished_name = dn;
        let leaf = params
            .signed_by(&leaf_key, &self.issuer)
            .expect("sign leaf");
        NodeTlsMaterial {
            ca_cert_der: self.ca_der.clone(),
            node_cert_der: leaf.der().to_vec(),
            node_key_der: leaf_key.serialize_der(),
            server_dns_name: String::from("localhost"),
        }
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end 3-stage hot mTLS CA1->CA1+CA2->CA2 rotation under live consensus traffic"
)]
async fn env_bootstrap_loads_per_pod_pem_certs_and_hot_rotates_ca_with_zero_dropped_proposals() {
    let temp = TempDir::new().expect("tempdir");
    let ca1 = EphemeralCa::generate("relega-ca-v1");
    let ca2 = EphemeralCa::generate("relega-ca-v2");

    let tls_dir = temp.path().join("tls");
    fs::create_dir_all(&tls_dir).expect("mkdir tls");
    let ca_pem_path = tls_dir.join("ca.pem");
    fs::write(&ca_pem_path, encode_pem_block("CERTIFICATE", &ca1.ca_der)).expect("write ca1");

    // Boot 3 voters purely from ClusterEnvConfig (POD_NAME -> NodeId, per-pod PEM files).
    let mut nodes = Vec::new();
    for ord in 0_u64..3 {
        let id = ord + 1;
        let pod = format!("relega-{ord}");
        let mat = ca1.issue_node("ops-rot", id);
        let cert_path = tls_dir.join(format!("{pod}-tls.crt"));
        let key_path = tls_dir.join(format!("{pod}-tls.key"));
        fs::write(
            &cert_path,
            encode_pem_block("CERTIFICATE", &mat.node_cert_der),
        )
        .expect("write cert");
        fs::write(
            &key_path,
            encode_pem_block("PRIVATE KEY", &mat.node_key_der),
        )
        .expect("write key");

        let data_dir = temp.path().join(format!("data-{id}"));
        let env_map: BTreeMap<&str, String> = BTreeMap::from([
            ("POD_NAME", pod),
            ("RELEGA_CLUSTER_ID", String::from("ops-rot")),
            ("RELEGA_CLUSTER_LISTEN", String::from("127.0.0.1:0")),
            ("RELEGA_CLUSTER_VOTERS", String::from("1,2,3")),
            ("RELEGA_CLUSTER_SHARDS", String::from("0")),
            ("RELEGA_DATA_DIR", data_dir.display().to_string()),
            ("RELEGA_TLS_CA_CERT", ca_pem_path.display().to_string()),
            (
                "RELEGA_TLS_NODE_CERT",
                format!("{}/{{pod_name}}-tls.crt", tls_dir.display()),
            ),
            (
                "RELEGA_TLS_NODE_KEY",
                format!("{}/{{pod_name}}-tls.key", tls_dir.display()),
            ),
            ("RELEGA_TLS_SERVER_DNS_NAME", String::from("localhost")),
            ("RELEGA_TLS_RELOAD_SECS", String::from("1")),
        ]);
        let parsed = ClusterEnvConfig::from_lookup(|k| env_map.get(k).cloned()).expect("parse env");
        assert_eq!(parsed.node_id, id);
        let cfg = parsed.into_node_config().expect("into_node_config");
        let node = ClusterNode::start(cfg).await.expect("start node");
        nodes.push(node);
    }

    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3 nodes");
    for a in [&n1, &n2, &n3] {
        for b in [&n1, &n2, &n3] {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("mesh connect");
            }
        }
    }

    // Spawn continuous consensus workload across the entire CA1 -> CA1+CA2 -> CA2 rollover!
    let stop = Arc::new(AtomicBool::new(false));
    let committed = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let worker_node = n1.clone();
    let stop_bg = Arc::clone(&stop);
    let committed_bg = Arc::clone(&committed);
    let dropped_bg = Arc::clone(&dropped);
    let workload = tokio::spawn(async move {
        let key = ChatKey::canonical(1, 1, "rot");
        let mut req_id = 1_i64;
        while !stop_bg.load(Ordering::Relaxed) {
            match worker_node
                .propose(
                    0,
                    Command::enqueue(key.clone(), req_id, format!("msg-{req_id}").into_bytes()),
                    DEADLINE,
                )
                .await
            {
                Ok(Outcome::Admitted(_)) => {
                    committed_bg.fetch_add(1, Ordering::Relaxed);
                }
                _ => {
                    dropped_bg.fetch_add(1, Ordering::Relaxed);
                }
            }
            req_id += 1;
            sleep(Duration::from_millis(15)).await;
        }
    });

    sleep(Duration::from_millis(120)).await;
    assert!(committed.load(Ordering::Relaxed) > 0, "baseline proposals");

    // Stage 1: Dual-CA bundle (CA1 + CA2) hot-reloaded on all 3 nodes without restart!
    let mut ca2_materials = BTreeMap::new();
    for node in [&n1, &n2, &n3] {
        let id = node.node_id();
        let mat_v2 = ca2.issue_node("ops-rot", id);
        let dual_v1 = ca1
            .issue_node("ops-rot", id)
            .with_additional_ca_der(&ca2.ca_der);
        let g = node.reload_tls(&dual_v1).expect("reload dual CA");
        assert_eq!(g, 2);
        ca2_materials.insert(id, mat_v2);
    }

    // Stage 2: Rotate leaf certs to CA2 (keeping dual CA1+CA2 trust) and roll connections!
    for node in [&n1, &n2, &n3] {
        let id = node.node_id();
        let mut dual_v2 = ca2_materials[&id].clone();
        dual_v2 = dual_v2.with_additional_ca_der(&ca1.ca_der);
        let g = node.reload_tls(&dual_v2).expect("reload CA2 leaf");
        assert_eq!(g, 3);
    }
    n1.rotate_peer_connections();
    n2.rotate_peer_connections();
    n3.rotate_peer_connections();
    sleep(Duration::from_millis(150)).await;

    // Fresh non-voting worker signed ONLY by CA2 connects seamlessly to live n1!
    let worker_v2_cfg = NodeConfig::worker(
        "ops-rot",
        4,
        [1, 2, 3],
        temp.path().join("data-4"),
        ca2.issue_node("ops-rot", 4),
    );
    let n4_v2 = ClusterNode::start(worker_v2_cfg)
        .await
        .expect("start n4 v2");
    n4_v2
        .connect_peer(1, n1.listen_addr())
        .await
        .expect("CA2 worker must authenticate against live hot-rotated n1");
    let _ = n4_v2
        .read_chat_quorum(0, ChatKey::canonical(1, 1, "rot"), DEADLINE)
        .await
        .expect("CA2 worker ReadIndex succeeds");

    // Stage 3: Retire CA1 completely (CA2-only trust store on disk via PEM hot-reload!).
    let ca2_pem = encode_pem_block("CERTIFICATE", &ca2.ca_der);
    fs::write(&ca_pem_path, &ca2_pem).expect("write ca2 pem");
    for (ord, node) in [&n1, &n2, &n3].iter().enumerate() {
        let id = (ord as u64) + 1;
        let pod = format!("relega-{ord}");
        let m2 = &ca2_materials[&id];
        fs::write(
            tls_dir.join(format!("{pod}-tls.crt")),
            encode_pem_block("CERTIFICATE", &m2.node_cert_der),
        )
        .expect("write ca2 cert");
        fs::write(
            tls_dir.join(format!("{pod}-tls.key")),
            encode_pem_block("PRIVATE KEY", &m2.node_key_der),
        )
        .expect("write ca2 key");
        // Trigger file-based hot-reload and confirm generation bumps cleanly.
        let reloaded = node.reload_tls_from_files().expect("reload from files");
        assert_eq!(reloaded, Some(4));
        assert_eq!(node.tls_generation(), 4);
    }

    // Corrupt PEM write must fail safely while preserving generation 4!
    fs::write(
        &ca_pem_path,
        "-----BEGIN CERTIFICATE-----\n!!!INVALID!!!\n-----END CERTIFICATE-----\n",
    )
    .expect("corrupt ca");
    assert!(n1.reload_tls_from_files().is_err());
    assert_eq!(n1.tls_generation(), 4);
    fs::write(&ca_pem_path, &ca2_pem).expect("restore ca2");

    // Retired CA1-only peer MUST now be rejected at mTLS handshake!
    let rogue_cfg = NodeConfig::worker(
        "ops-rot",
        5,
        [1, 2, 3],
        temp.path().join("data-5"),
        ca1.issue_node("ops-rot", 5),
    );
    let rogue = ClusterNode::start(rogue_cfg)
        .await
        .expect("start rogue ca1");
    assert!(
        rogue.connect_peer(1, n1.listen_addr()).await.is_err(),
        "retired CA1 peer must be rejected after CA1 retirement"
    );

    sleep(Duration::from_millis(120)).await;
    stop.store(true, Ordering::Relaxed);
    workload.await.expect("workload join");
    assert!(
        committed.load(Ordering::Relaxed) >= 5,
        "expected continuous commits across rotation, got {}",
        committed.load(Ordering::Relaxed)
    );
    assert_eq!(
        dropped.load(Ordering::Relaxed),
        0,
        "zero consensus proposals may drop during hot mTLS cert & CA rotation"
    );

    for n in [rogue, n4_v2, n1, n2, n3] {
        n.shutdown().await;
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end preStop graceful drain test with in-flight turn completion and handoff"
)]
async fn graceful_drain_awaits_in_flight_turn_hands_off_all_chats_and_transfers_leadership() {
    let temp = TempDir::new().expect("tempdir");
    let ca = EphemeralCa::generate("drain-ca");

    let mut nodes = Vec::new();
    for id in [1_u64, 2, 3] {
        let cfg = NodeConfig::voter(
            "drain-cl",
            id,
            [1, 2, 3],
            temp.path().join(format!("n{id}")),
            ca.issue_node("drain-cl", id),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start"));
    }
    let [n1, n2, n3]: [ClusterNode; 3] = nodes.try_into().expect("3 nodes");
    for a in [&n1, &n2, &n3] {
        for b in [&n1, &n2, &n3] {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect");
            }
        }
    }

    // Claim 3 chats on node 1, and start an in-flight turn (`Begin`) on chat #0!
    let w1 = Worker {
        node: 1,
        boot: n1.worker().boot,
    };
    let mut keys = Vec::new();
    let mut ticket0 = None;
    for i in 0_i64..3 {
        let key = ChatKey::canonical(1, 100 + i, "drain");
        let Outcome::Owned(owner) = n1
            .propose(
                0,
                Command::Claim {
                    key: key.clone(),
                    worker: w1,
                },
                DEADLINE,
            )
            .await
            .expect("claim")
        else {
            panic!("expected Owned");
        };
        if i == 0 {
            let _ = n1
                .propose(
                    0,
                    Command::enqueue(key.clone(), 1, b"work".to_vec()),
                    DEADLINE,
                )
                .await
                .expect("enqueue");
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
                panic!("expected Outcome::Began");
            };
            ticket0 = Some(ticket);
        }
        keys.push(key);
    }

    // Finish the in-flight turn on chat #0 120ms after graceful_drain begins!
    let n1_bg = n1.clone();
    let t0 = ticket0.expect("ticket0");
    let finisher = tokio::spawn(async move {
        sleep(Duration::from_millis(120)).await;
        let finished = n1_bg
            .propose(
                0,
                Command::Finish {
                    ticket: t0,
                    snapshot: b"done-before-handoff".to_vec(),
                    intents: Vec::new(),
                },
                DEADLINE,
            )
            .await
            .expect("finish");
        assert_eq!(finished, Outcome::Finished);
    });

    // Execute graceful_drain (preStop hook path)!
    let report = n1.graceful_drain(Duration::from_secs(10)).await;
    finisher.await.expect("finisher");

    assert_eq!(report.node_id, 1);
    assert_eq!(report.chats_handed_off, 3);
    assert_eq!(report.remaining_owned_chats, 0);
    assert_eq!(report.leaders_transferred, 1);
    assert!(!report.timed_out);
    assert_eq!(n1.self_record().state, PeerState::Draining);

    // Every chat MUST now be owned by a healthy peer (node 2 or 3), with chat #0's finished snapshot intact!
    for (idx, key) in keys.iter().enumerate() {
        let view = n2
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("quorum read")
            .expect("chat exists");
        let new_owner = view.owner.expect("must have active owner");
        assert_ne!(
            new_owner.0, 1,
            "chat {idx} must no longer be on draining node 1"
        );
        assert!(view.draining_to.is_none());
        if idx == 0 {
            assert_eq!(view.snapshot, b"done-before-handoff");
        }
    }

    // Peer n2 observes node 1 as Draining via SWIM gossip.
    sleep(Duration::from_millis(80)).await;
    let peer1_on_n2 = n2
        .peers()
        .into_iter()
        .find(|p| p.node_id == 1)
        .expect("peer 1 on n2");
    assert_eq!(peer1_on_n2.state, PeerState::Draining);

    for n in [n1, n2, n3] {
        n.shutdown().await;
    }
}
