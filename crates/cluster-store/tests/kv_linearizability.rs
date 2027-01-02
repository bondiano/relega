//! `K02` & `K03`: Experimental sharded distributed KV operations (`feature = "distributed-kv"`)
//! verified with a single-key Porcupine linearizability checker across:
//! 1. Concurrent CAS/CAD contention (exactly 1 winner per expected version);
//! 2. Monotonic high-water versions across delete & re-creation (stale versions rejected);
//! 3. Live 5-node cluster online shard split (`Shard 1 -> Shard 1 + Shard 2`), voter failover,
//!    and online shard merge (`Shard 1 + Shard 2 -> Shard 1`) under concurrent KV writers;
//! 4. Quorum loss returning explicit `Err(StorageError)` without false confirmation;
//! 5. Mandatory negative control proving the Porcupine checker rejects a forged history where
//!    two concurrent CAS writes claim success from the same expected version.

use std::collections::{BTreeMap, HashSet};
use std::mem;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::{
    ClusterDurableHost, ManagedVoterHandle, MetadataClient, OnlineShardManager, RedbShardStore,
    ShardDescriptor,
};
use relega_storage::{CasExpected, CasOutcome, StoredValue, Version};
use tempfile::TempDir;
use tokio::time::sleep;

const DEADLINE: Duration = Duration::from_secs(12);

/// One recorded KV invocation/completion interval for Porcupine linearizability checking (`K03`).
#[derive(Clone, Debug)]
struct KvHistoryEvent {
    op_id: u64,
    key: String,
    invoke_ns: u128,
    return_ns: u128,
    op: KvHistOp,
}

#[derive(Clone, Debug)]
enum KvHistOp {
    Get {
        result: Option<StoredValue>,
    },
    Put {
        value: Vec<u8>,
        version: Version,
    },
    Delete {
        deleted: bool,
    },
    Cas {
        expected: CasExpected,
        value: Vec<u8>,
        outcome: CasOutcome,
    },
    Cad {
        expected: Version,
        deleted: bool,
    },
}

/// Exact single-key versioned KV state matching the `K01` / `K02` contract:
/// `(live_value, high_water_version)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct SingleKeyModel {
    value: Option<Vec<u8>>,
    high_water_version: u64,
}

impl SingleKeyModel {
    fn step(&self, op: &KvHistOp) -> Option<Self> {
        match op {
            KvHistOp::Get { result } => {
                let expected = self.value.as_ref().map(|v| StoredValue {
                    value: v.clone(),
                    version: Version(self.high_water_version),
                });
                if *result == expected {
                    Some(self.clone())
                } else {
                    None
                }
            }
            KvHistOp::Put { value, version } => {
                let next_ver = self.high_water_version + 1;
                if *version == Version(next_ver) {
                    Some(Self {
                        value: Some(value.clone()),
                        high_water_version: next_ver,
                    })
                } else {
                    None
                }
            }
            KvHistOp::Delete { deleted } => match (&self.value, *deleted) {
                (Some(_), true) => Some(Self {
                    value: None,
                    high_water_version: self.high_water_version + 1,
                }),
                (None, false) => Some(self.clone()),
                _ => None,
            },
            KvHistOp::Cas {
                expected,
                value,
                outcome,
            } => {
                let matched = match expected {
                    CasExpected::Absent => self.value.is_none(),
                    CasExpected::Version(v) => {
                        self.value.is_some() && *v == Version(self.high_water_version)
                    }
                    CasExpected::Exact(bytes) => self.value.as_deref() == Some(bytes.as_slice()),
                };
                match (matched, outcome) {
                    (true, CasOutcome::Applied(v))
                        if *v == Version(self.high_water_version + 1) =>
                    {
                        Some(Self {
                            value: Some(value.clone()),
                            high_water_version: self.high_water_version + 1,
                        })
                    }
                    (false, CasOutcome::Conflict(cur)) => {
                        let expected_cur = self.value.as_ref().map(|b| StoredValue {
                            value: b.clone(),
                            version: Version(self.high_water_version),
                        });
                        if *cur == expected_cur {
                            Some(self.clone())
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            KvHistOp::Cad { expected, deleted } => {
                let matched = self.value.is_some() && *expected == Version(self.high_water_version);
                match (matched, *deleted) {
                    (true, true) => Some(Self {
                        value: None,
                        high_water_version: self.high_water_version + 1,
                    }),
                    (false, false) => Some(self.clone()),
                    _ => None,
                }
            }
        }
    }
}

/// Component-partitioned Porcupine linearizability verifier for single-key versioned KV (`K03`).
///
/// Returns `Err(reproducer_report)` containing the minimal failing concurrency component and
/// exact operation list whenever no sequential linearization exists.
fn verify_kv_porcupine_linearizable(events: &[KvHistoryEvent]) -> Result<(), String> {
    let mut by_key: BTreeMap<&str, Vec<&KvHistoryEvent>> = BTreeMap::new();
    for ev in events {
        by_key.entry(ev.key.as_str()).or_default().push(ev);
    }

    for (key, mut key_events) in by_key {
        key_events.sort_by_key(|e| (e.invoke_ns, e.return_ns, e.op_id));
        let mut components: Vec<Vec<&KvHistoryEvent>> = Vec::new();
        let mut cur: Vec<&KvHistoryEvent> = Vec::new();
        let mut max_ret: u128 = 0;
        for ev in key_events {
            if !cur.is_empty() && ev.invoke_ns >= max_ret {
                components.push(mem::take(&mut cur));
                max_ret = 0;
            }
            max_ret = max_ret.max(ev.return_ns);
            cur.push(ev);
        }
        if !cur.is_empty() {
            components.push(cur);
        }

        let mut reachable: HashSet<SingleKeyModel> = HashSet::from([SingleKeyModel::default()]);
        for (comp_idx, comp) in components.iter().enumerate() {
            assert!(
                comp.len() <= 63,
                "component too large for bitmask DFS ({} ops) on key {key:?}",
                comp.len()
            );
            let mut next_reachable: HashSet<SingleKeyModel> = HashSet::new();
            for start_state in &reachable {
                let mut memo_failed: HashSet<(u64, SingleKeyModel)> = HashSet::new();
                dfs_component(
                    comp,
                    0_u64,
                    start_state,
                    &mut memo_failed,
                    &mut next_reachable,
                );
            }
            if next_reachable.is_empty() {
                let trace: Vec<String> = comp
                    .iter()
                    .map(|e| {
                        format!(
                            "op#{}(invoke={}, return={}, {:?})",
                            e.op_id, e.invoke_ns, e.return_ns, e.op
                        )
                    })
                    .collect();
                return Err(format!(
                    "NON-LINEARIZABLE KV history on key {key:?} component #{comp_idx} (start_states={reachable:?}):\n  {}",
                    trace.join("\n  ")
                ));
            }
            reachable = next_reachable;
        }
    }
    Ok(())
}

fn dfs_component(
    comp: &[&KvHistoryEvent],
    done_mask: u64,
    state: &SingleKeyModel,
    memo_failed: &mut HashSet<(u64, SingleKeyModel)>,
    out_end_states: &mut HashSet<SingleKeyModel>,
) {
    let full_mask = (1_u64 << comp.len()) - 1;
    if done_mask == full_mask {
        out_end_states.insert(state.clone());
        return;
    }
    if memo_failed.contains(&(done_mask, state.clone())) {
        return;
    }

    // Minimal completion time among all remaining operations: any legal next linearized op must
    // have invoked strictly before `min_return_ns` (real-time precedence invariant).
    let mut min_return = u128::MAX;
    for (idx, ev) in comp.iter().enumerate() {
        if (done_mask & (1_u64 << idx)) == 0 {
            min_return = min_return.min(ev.return_ns);
        }
    }

    let before_count = out_end_states.len();
    for (idx, ev) in comp.iter().enumerate() {
        if (done_mask & (1_u64 << idx)) != 0 || ev.invoke_ns >= min_return {
            continue;
        }
        if let Some(next_state) = state.step(&ev.op) {
            dfs_component(
                comp,
                done_mask | (1_u64 << idx),
                &next_state,
                memo_failed,
                out_end_states,
            );
        }
    }
    if out_end_states.len() == before_count {
        memo_failed.insert((done_mask, state.clone()));
    }
}

#[test]
fn k03_porcupine_checker_rejects_forged_double_cas_with_minimal_reproducer() {
    // Valid baseline: Put -> v1, followed by two concurrent CAS(v1): only one Applied(v2), one Conflict!
    let valid = vec![
        KvHistoryEvent {
            op_id: 1,
            key: String::from("cfg:rate"),
            invoke_ns: 0,
            return_ns: 10,
            op: KvHistOp::Put {
                value: b"init".to_vec(),
                version: Version(1),
            },
        },
        KvHistoryEvent {
            op_id: 2,
            key: String::from("cfg:rate"),
            invoke_ns: 15,
            return_ns: 30,
            op: KvHistOp::Cas {
                expected: CasExpected::Version(Version(1)),
                value: b"winner".to_vec(),
                outcome: CasOutcome::Applied(Version(2)),
            },
        },
        KvHistoryEvent {
            op_id: 3,
            key: String::from("cfg:rate"),
            invoke_ns: 16,
            return_ns: 32,
            op: KvHistOp::Cas {
                expected: CasExpected::Version(Version(1)),
                value: b"loser".to_vec(),
                outcome: CasOutcome::Conflict(Some(StoredValue {
                    value: b"winner".to_vec(),
                    version: Version(2),
                })),
            },
        },
    ];
    verify_kv_porcupine_linearizable(&valid).expect("valid history must pass");

    // Negative control: FORGED history where BOTH concurrent CAS(v1) claim Applied(v2)!
    let forged = vec![
        valid[0].clone(),
        valid[1].clone(),
        KvHistoryEvent {
            op_id: 3,
            key: String::from("cfg:rate"),
            invoke_ns: 16,
            return_ns: 32,
            op: KvHistOp::Cas {
                expected: CasExpected::Version(Version(1)),
                value: b"forged-second-winner".to_vec(),
                outcome: CasOutcome::Applied(Version(2)),
            },
        },
    ];
    let err = verify_kv_porcupine_linearizable(&forged)
        .expect_err("Porcupine checker MUST reject forged double-CAS winner history");
    assert!(err.contains("NON-LINEARIZABLE"));
    assert!(err.contains("cfg:rate"));
    assert!(err.contains("op#2"));
    assert!(err.contains("op#3"));
}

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

async fn start_five_node_cluster(
    temp: &TempDir,
    cluster_id: &str,
    voters: &[NodeId],
    shards: Vec<usize>,
) -> (Vec<ClusterNode>, Vec<Arc<RedbShardStore>>) {
    let pki = generate_cluster_pki(cluster_id, voters);
    let mut nodes = Vec::with_capacity(voters.len());
    let mut stores = Vec::with_capacity(voters.len());
    for &id in voters {
        let dir = temp.path().join(format!("n{id}"));
        let store =
            Arc::new(RedbShardStore::open(dir.join("redb"), shards.clone()).expect("open redb"));
        let mut cfg = NodeConfig::voter(cluster_id, id, voters.to_vec(), dir, pki[&id].clone())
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
                node.connect_peer(pid, addr).await.expect("connect peer");
            }
        }
    }
    (nodes, stores)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end K02 & K03 5-node cluster KV verification covering concurrent CAS, post-delete version monotonicity, online split/merge, voter failover, Porcupine linearizability, and quorum loss"
)]
async fn k02_k03_distributed_kv_basic_ops_split_merge_failover_linearizability_and_quorum_loss() {
    let temp = TempDir::new().expect("tempdir");
    let voters = [1_u64, 2, 3, 4, 5];
    let (nodes, stores) = start_five_node_cluster(&temp, "k02-k03-kv", &voters, vec![0, 1]).await;

    let meta = MetadataClient::new(nodes[0].clone()).with_deadline(DEADLINE);
    let _ = meta
        .bootstrap(vec![ShardDescriptor::full_range(1, voters.to_vec())])
        .await
        .expect("bootstrap metadata");

    let host_n0 =
        ClusterDurableHost::with_metadata(nodes[0].clone(), meta.clone()).with_deadline(DEADLINE);
    let host_n1 = ClusterDurableHost::with_metadata(
        nodes[1].clone(),
        MetadataClient::new(nodes[1].clone()).with_deadline(DEADLINE),
    )
    .with_deadline(DEADLINE);

    // --- K02 Part 1: Concurrent CAS contention -> strictly 1 winner ---
    let v1 = host_n0
        .kv_put("cas:race", b"v1".to_vec())
        .await
        .expect("seed cas:race");
    assert_eq!(v1, Version(1));

    let (r_a, r_b) = tokio::join!(
        host_n0.kv_compare_and_set("cas:race", CasExpected::Version(v1), b"writer-a".to_vec()),
        host_n1.kv_compare_and_set("cas:race", CasExpected::Version(v1), b"writer-b".to_vec()),
    );
    let outcomes = [r_a.expect("cas a"), r_b.expect("cas b")];
    let winners = outcomes
        .iter()
        .filter(|o| matches!(o, CasOutcome::Applied(Version(2))))
        .count();
    let conflicts = outcomes
        .iter()
        .filter(|o| matches!(o, CasOutcome::Conflict(Some(sv)) if sv.version == Version(2)))
        .count();
    assert_eq!(winners, 1, "exactly one CAS writer must win from v1");
    assert_eq!(conflicts, 1, "second concurrent CAS writer must conflict");

    // --- K02 Part 2: Delete & re-create keeps strictly higher version; stale version rejected ---
    assert!(host_n0.kv_delete("cas:race").await.expect("delete live"));
    assert!(
        !host_n0.kv_delete("cas:race").await.expect("delete absent"),
        "second delete on absent key returns false"
    );
    assert_eq!(
        host_n0.kv_get_versioned("cas:race").await.expect("get"),
        None
    );

    // Re-creating after delete gets Version(4) > Version(3 tombstone) > Version(2)!
    let recreated_ver = match host_n0
        .kv_compare_and_set("cas:race", CasExpected::Absent, b"reborn".to_vec())
        .await
        .expect("recreate")
    {
        CasOutcome::Applied(v) => v,
        other @ CasOutcome::Conflict(_) => panic!("expected Applied after delete, got {other:?}"),
    };
    assert!(
        recreated_ver > Version(2),
        "re-created version {recreated_ver:?} must exceed pre-delete versions"
    );
    // Old pre-delete version v1 and v2 MUST be rejected by both CAS and CAD!
    assert!(matches!(
        host_n0
            .kv_compare_and_set("cas:race", CasExpected::Version(Version(2)), b"stale".to_vec())
            .await
            .expect("stale cas"),
        CasOutcome::Conflict(Some(sv)) if sv.version == recreated_ver
    ));
    assert!(
        !host_n0
            .kv_compare_and_delete("cas:race", Version(2))
            .await
            .expect("stale cad")
    );
    assert!(
        host_n0
            .kv_compare_and_delete("cas:race", recreated_ver)
            .await
            .expect("fresh cad")
    );

    // --- K03: Concurrent KV workload across online SPLIT -> voter failover -> online MERGE ---
    let mut mgr =
        OnlineShardManager::new(MetadataClient::new(nodes[1].clone()).with_deadline(DEADLINE));
    for (idx, &nid) in voters.iter().enumerate() {
        mgr.register_voter(
            nid,
            ManagedVoterHandle {
                node: nodes[idx].clone(),
                store: Arc::clone(&stores[idx]),
                store_dir: temp.path().join(format!("n{nid}")).join("redb"),
            },
        );
    }

    let origin = Instant::now();
    let history: Arc<Mutex<Vec<KvHistoryEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let next_op_id = Arc::new(AtomicU64::new(1));
    let stop_workers = Arc::new(AtomicBool::new(false));
    let tracked_keys = ["a:alpha", "z:omega"];

    // Spawn 2 concurrent worker tasks per key operating through surviving nodes (n1 & n2)
    // so shutting down voter n5 mid-run tests real voter failover without aborting client loops.
    let mut worker_handles = Vec::new();
    for (w_idx, &key) in tracked_keys.iter().enumerate() {
        for copy in 0..2_usize {
            let client_node = nodes[1 + ((w_idx + copy) % 2)].clone();
            let worker_host = ClusterDurableHost::with_metadata(
                client_node.clone(),
                MetadataClient::new(client_node).with_deadline(DEADLINE),
            )
            .with_deadline(DEADLINE);
            let hist = Arc::clone(&history);
            let op_gen = Arc::clone(&next_op_id);
            let stop = Arc::clone(&stop_workers);
            let key_owned = key.to_owned();
            worker_handles.push(tokio::spawn(async move {
                let mut iter = 0_u64;
                while !stop.load(Ordering::Relaxed) && iter < 14 {
                    iter += 1;
                    let op_id = op_gen.fetch_add(1, Ordering::Relaxed);
                    let invoke_ns = origin.elapsed().as_nanos();
                    match iter % 5 {
                        1 => {
                            let val = format!("w{copy}-i{iter}").into_bytes();
                            if let Ok(ver) = worker_host.kv_put(&key_owned, val.clone()).await {
                                let return_ns = origin.elapsed().as_nanos();
                                hist.lock().expect("lock").push(KvHistoryEvent {
                                    op_id,
                                    key: key_owned.clone(),
                                    invoke_ns,
                                    return_ns,
                                    op: KvHistOp::Put {
                                        value: val,
                                        version: ver,
                                    },
                                });
                            }
                        }
                        2 => {
                            if let Ok(cur) = worker_host.kv_get_versioned(&key_owned).await {
                                let return_ns = origin.elapsed().as_nanos();
                                hist.lock().expect("lock").push(KvHistoryEvent {
                                    op_id,
                                    key: key_owned.clone(),
                                    invoke_ns,
                                    return_ns,
                                    op: KvHistOp::Get {
                                        result: cur.clone(),
                                    },
                                });
                                let exp = cur.as_ref().map_or(CasExpected::Absent, |sv| {
                                    CasExpected::Version(sv.version)
                                });
                                let cas_id = op_gen.fetch_add(1, Ordering::Relaxed);
                                let cas_inv = origin.elapsed().as_nanos();
                                let next_val = format!("cas-{copy}-{iter}").into_bytes();
                                if let Ok(out) = worker_host
                                    .kv_compare_and_set(&key_owned, exp.clone(), next_val.clone())
                                    .await
                                {
                                    let cas_ret = origin.elapsed().as_nanos();
                                    hist.lock().expect("lock").push(KvHistoryEvent {
                                        op_id: cas_id,
                                        key: key_owned.clone(),
                                        invoke_ns: cas_inv,
                                        return_ns: cas_ret,
                                        op: KvHistOp::Cas {
                                            expected: exp,
                                            value: next_val,
                                            outcome: out,
                                        },
                                    });
                                }
                            }
                        }
                        3 => {
                            if let Ok(deleted) = worker_host.kv_delete(&key_owned).await {
                                let return_ns = origin.elapsed().as_nanos();
                                hist.lock().expect("lock").push(KvHistoryEvent {
                                    op_id,
                                    key: key_owned.clone(),
                                    invoke_ns,
                                    return_ns,
                                    op: KvHistOp::Delete { deleted },
                                });
                            }
                        }
                        4 => {
                            if let Ok(Some(cur)) = worker_host.kv_get_versioned(&key_owned).await {
                                let return_ns = origin.elapsed().as_nanos();
                                hist.lock().expect("lock").push(KvHistoryEvent {
                                    op_id,
                                    key: key_owned.clone(),
                                    invoke_ns,
                                    return_ns,
                                    op: KvHistOp::Get {
                                        result: Some(cur.clone()),
                                    },
                                });
                                let cad_id = op_gen.fetch_add(1, Ordering::Relaxed);
                                let cad_inv = origin.elapsed().as_nanos();
                                if let Ok(deleted) = worker_host
                                    .kv_compare_and_delete(&key_owned, cur.version)
                                    .await
                                {
                                    let cad_ret = origin.elapsed().as_nanos();
                                    hist.lock().expect("lock").push(KvHistoryEvent {
                                        op_id: cad_id,
                                        key: key_owned.clone(),
                                        invoke_ns: cad_inv,
                                        return_ns: cad_ret,
                                        op: KvHistOp::Cad {
                                            expected: cur.version,
                                            deleted,
                                        },
                                    });
                                }
                            }
                        }
                        _ => {
                            if let Ok(cur) = worker_host.kv_get_versioned(&key_owned).await {
                                let return_ns = origin.elapsed().as_nanos();
                                hist.lock().expect("lock").push(KvHistoryEvent {
                                    op_id,
                                    key: key_owned.clone(),
                                    invoke_ns,
                                    return_ns,
                                    op: KvHistOp::Get { result: cur },
                                });
                            }
                        }
                    }
                    sleep(Duration::from_millis(5)).await;
                }
            }));
        }
    }

    sleep(Duration::from_millis(40)).await;
    // 1. Live online shard SPLIT (`Shard 1` -> `Shard 1 [.., "m")` + `Shard 2 ["m", ..)`)!
    let split_table = mgr
        .split_shard(1, 2, b"m".to_vec(), voters.to_vec(), DEADLINE)
        .await
        .expect("online KV split");
    assert_eq!(split_table.shards.len(), 2);

    sleep(Duration::from_millis(40)).await;
    // 2. Kill voter n5 while split shards are serving traffic (still 4/5 quorum alive!).
    nodes[4].clone().shutdown().await;
    sleep(Duration::from_millis(40)).await;

    // 3. Live online shard MERGE (`Shard 1 + Shard 2 -> Shard 1`) with 4 of 5 voters alive!
    let merged_table = mgr
        .merge_shards(1, 2, DEADLINE)
        .await
        .expect("online KV merge");
    assert_eq!(merged_table.shards.len(), 1);

    stop_workers.store(true, Ordering::Relaxed);
    for handle in worker_handles {
        handle.await.expect("worker join");
    }

    let recorded = history.lock().expect("lock").clone();
    assert!(
        recorded.len() >= 12,
        "expected substantial KV history across split/failover/merge, got {}",
        recorded.len()
    );
    verify_kv_porcupine_linearizable(&recorded)
        .expect("all completed KV ops across split, failover, and merge MUST linearize");

    // --- K02 Part 3: Quorum loss (3 of 5 voters down -> only 2 left) MUST fail, never false ok! ---
    nodes[3].clone().shutdown().await;
    nodes[2].clone().shutdown().await;
    let short_host = host_n1.with_deadline(Duration::from_millis(600));
    let put_err = short_host.kv_put("quorum:lost", b"nope".to_vec()).await;
    assert!(
        put_err.is_err(),
        "quorum loss on kv_put must error, never false success: {put_err:?}"
    );
    let cas_err = short_host
        .kv_compare_and_set("quorum:lost", CasExpected::Absent, b"nope".to_vec())
        .await;
    assert!(
        cas_err.is_err(),
        "quorum loss on kv_compare_and_set must error, never false success: {cas_err:?}"
    );

    nodes[1].clone().shutdown().await;
    nodes[0].clone().shutdown().await;
}
