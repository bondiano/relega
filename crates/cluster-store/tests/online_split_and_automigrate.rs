//! Phase 5 Exit Gate integration tests:
//! 1. Live 5-node cluster online shard split (`Shard 1 -> Shard 1 + Shard 2`) and merge
//!    (`Shard 1 + Shard 2 -> Shard 1`) under concurrent reads/writes, duplicate-receipt retries,
//!    and cross-shard Two-Phase-Hold Sagas — asserting 0 lost updates, 0 duplicate receipts,
//!    exact double-entry conservation, and full Porcupine linearizability across the boundary.
//! 2. Multi-node `AutoMigrationController` backed by replicated `ClusterMigrationCoordinator`
//!    (zero ping-pong across independent controllers) + mid-`Drain` future cancellation test
//!    proving `MigrationCancelGuard` automatically aborts `Draining` and frees reservations.

use std::collections::{BTreeMap, HashMap};
use std::mem;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::{ChatKey, Command, NodeId, Outcome, Owner};
use relega_cluster_net::{
    AutoMigrationConfig, AutoMigrationController, ClusterNode, MigrationDecision, NodeConfig,
    NodeTlsMaterial, OpaqueStateEngine, TriggerStatus, TurnSample,
};
use relega_cluster_store::{
    ClusterDurableHost, ClusterMigrationCoordinator, CrossShardTransfer, DurableSagaCoordinator,
    LedgerAccountClient, LedgerOp, ManagedVoterHandle, MetadataClient, OnlineShardManager,
    RedbShardStore, SagaOutcome, ShardDescriptor, ShardState,
};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableHost, SystemClock, TurnCommit, TurnCommitKind,
};
use tempfile::TempDir;
use tokio::time::{Instant as TokioInstant, sleep};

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

async fn start_n_node_cluster(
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
        let store = Arc::new(
            RedbShardStore::open(dir.join("redb"), shards.clone()).expect("open redb store"),
        );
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

/// Recorded linearizability history event for one single-key monotonic register operation.
#[derive(Clone, Debug)]
struct RegisterEvent {
    key: String,
    invoke_ns: u128,
    return_ns: u128,
    op: RegisterOp,
}

#[derive(Clone, Copy, Debug)]
enum RegisterOp {
    /// Admit a fresh sequence number (returns the assigned monotonic `seq`).
    AdmitFresh { assigned_seq: u64 },
    /// Linearizable `ReadIndex` peek of actor `completed_seq` + queued inbox count (`max_seq`).
    ReadMaxSeq { observed_max_seq: u64 },
}

/// Component-partitioned Porcupine linearizability verifier for monotonic sequence counters.
///
/// Splits history per key and per non-overlapping time component, then runs memoized DFS
/// over exact concurrency intervals to prove a valid linearizable sequential order exists.
fn verify_porcupine_linearizable(events: &[RegisterEvent]) -> Result<(), String> {
    let mut by_key: BTreeMap<&str, Vec<&RegisterEvent>> = BTreeMap::new();
    for ev in events {
        by_key.entry(ev.key.as_str()).or_default().push(ev);
    }

    for (key, mut key_events) in by_key {
        key_events.sort_by_key(|e| (e.invoke_ns, e.return_ns));
        // Partition into independent non-overlapping concurrency clusters (Porcupine splitting).
        let mut components: Vec<Vec<&RegisterEvent>> = Vec::new();
        let mut cur: Vec<&RegisterEvent> = Vec::new();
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

        let mut carried_state: u64 = 0;
        for comp in components {
            let n = comp.len();
            if n > 63 {
                return Err(format!(
                    "key {key:?} concurrency component exceeded bitmask width ({n})"
                ));
            }
            let mut memo: HashMap<(u64, u64), bool> = HashMap::new();
            let mut final_state: Option<u64> = None;
            let ok = search_component(&comp, 0, carried_state, &mut memo, &mut final_state);
            if !ok {
                return Err(format!(
                    "linearizability violation on key {key:?} starting from seq={carried_state} over component {comp:?}"
                ));
            }
            carried_state = final_state.unwrap_or(carried_state);
        }
    }
    Ok(())
}

fn search_component(
    ops: &[&RegisterEvent],
    done_mask: u64,
    state: u64,
    memo: &mut HashMap<(u64, u64), bool>,
    final_state: &mut Option<u64>,
) -> bool {
    let full_mask = (1_u64 << ops.len()) - 1;
    if done_mask == full_mask {
        *final_state = Some(state);
        return true;
    }
    if let Some(&cached) = memo.get(&(done_mask, state)) {
        return cached;
    }

    // Only operations that are minimal in the happens-before partial order can execute next:
    // no unfinished op j may have return_ns <= op[i].invoke_ns.
    let mut earliest_unfinished_return = u128::MAX;
    for (idx, op) in ops.iter().enumerate() {
        if (done_mask & (1_u64 << idx)) == 0 {
            earliest_unfinished_return = earliest_unfinished_return.min(op.return_ns);
        }
    }

    for (idx, op) in ops.iter().enumerate() {
        if (done_mask & (1_u64 << idx)) != 0 {
            continue;
        }
        if op.invoke_ns >= earliest_unfinished_return {
            continue;
        }
        let next_state = match op.op {
            RegisterOp::AdmitFresh { assigned_seq } => {
                if assigned_seq == state.saturating_add(1) {
                    Some(assigned_seq)
                } else {
                    None
                }
            }
            RegisterOp::ReadMaxSeq { observed_max_seq } => {
                if observed_max_seq == state {
                    Some(state)
                } else {
                    None
                }
            }
        };
        if let Some(ns) = next_state
            && search_component(ops, done_mask | (1_u64 << idx), ns, memo, final_state)
        {
            memo.insert((done_mask, state), true);
            return true;
        }
    }

    memo.insert((done_mask, state), false);
    false
}

fn admit_req(address: &str, receipt_key: &str, payload: Vec<u8>) -> AdmitRequest {
    AdmitRequest {
        address: address.to_owned(),
        receipt_key: receipt_key.to_owned(),
        codec: String::from("test/v1"),
        payload,
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 64,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end 5-node live split + merge + concurrent traffic + cross-shard Sagas + Porcupine check"
)]
async fn five_node_online_split_and_merge_linearizable_under_concurrent_traffic_and_sagas() {
    let temp = TempDir::new().expect("tempdir");
    let voters: Vec<NodeId> = vec![1, 2, 3, 4, 5];
    // Boot all 5 nodes hosting Metadata Shard 0 + initial Data Shard 1 (full keyspace).
    let (nodes, stores) = start_n_node_cluster(&temp, "phase5-split", &voters, vec![0, 1]).await;

    let meta_n1 = MetadataClient::new(nodes[0].clone()).with_deadline(DEADLINE);
    let table0 = meta_n1
        .bootstrap(vec![ShardDescriptor::full_range(1, voters.clone())])
        .await
        .expect("bootstrap metadata shard 0");
    assert_eq!(table0.version, 1);
    assert_eq!(table0.shards.len(), 1);
    assert_eq!(table0.shards[&1].state, ShardState::Active);

    // Build dynamic metadata-routed hosts on different cluster nodes (N1, N2, N4).
    let host_n1 = ClusterDurableHost::with_metadata(nodes[0].clone(), meta_n1.clone())
        .with_deadline(DEADLINE);
    let host_n2 = ClusterDurableHost::with_metadata(
        nodes[1].clone(),
        MetadataClient::new(nodes[1].clone()).with_deadline(DEADLINE),
    )
    .with_deadline(DEADLINE);
    let host_n4 = ClusterDurableHost::with_metadata(
        nodes[3].clone(),
        MetadataClient::new(nodes[3].clone()).with_deadline(DEADLINE),
    )
    .with_deadline(DEADLINE);

    // Seed cross-shard Saga ledger accounts on opposite sides of split boundary `"acct:m"`.
    let ledger = LedgerAccountClient::new(host_n1.clone(), "ledger-worker", 1);
    let src_acct = "acct:a_src";
    let dst_acct = "acct:z_dst";
    ledger
        .apply(
            src_acct,
            "fund:src:init",
            LedgerOp::Initialize {
                initial_balance: 10_000,
                max_balance: None,
                frozen: false,
            },
        )
        .await
        .expect("fund src");
    ledger
        .apply(
            dst_acct,
            "fund:dst:init",
            LedgerOp::Initialize {
                initial_balance: 5_000,
                max_balance: None,
                frozen: false,
            },
        )
        .await
        .expect("fund dst");
    assert_eq!(
        ledger.load(src_acct).await.expect("bal src").posted_balance,
        10_000
    );
    assert_eq!(
        ledger.load(dst_acct).await.expect("bal dst").posted_balance,
        5_000
    );

    // Shared Porcupine history collector and stop flag for concurrent client workloads.
    let origin = Instant::now();
    let history: Arc<Mutex<Vec<RegisterEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let committed_writes = Arc::new(AtomicU64::new(0));
    let saga_successes = Arc::new(AtomicU64::new(0));

    // Pre-admit receipts on both sides of `"acct:m"` to assert duplicate-receipt safety across split/merge.
    let pre_keys = ["acct:alpha", "acct:bravo", "acct:mike", "acct:zulu"];
    let mut pre_receipts = Vec::new();
    for key in pre_keys {
        let rcpt = format!("pre:{key}:1");
        let inv = origin.elapsed().as_nanos();
        let out = host_n1
            .admit(&admit_req(key, &rcpt, b"seed-payload".to_vec()))
            .await
            .expect("pre admit");
        let ret = origin.elapsed().as_nanos();
        let AdmitOutcome::Accepted { seq, .. } = out else {
            panic!("expected Accepted for {key}, got {out:?}");
        };
        assert_eq!(seq, 1);
        history.lock().expect("hist").push(RegisterEvent {
            key: key.to_owned(),
            invoke_ns: inv,
            return_ns: ret,
            op: RegisterOp::AdmitFresh { assigned_seq: seq },
        });
        pre_receipts.push((key.to_owned(), rcpt, seq));
    }

    // Spawn 4 concurrent client workers driving reads, writes, and duplicate retries on BOTH halves.
    let mut workers = Vec::new();
    let worker_specs = [
        ("acct:alpha", host_n1.clone(), "w1"),
        ("acct:bravo", host_n2.clone(), "w2"),
        ("acct:mike", host_n4.clone(), "w3"),
        ("acct:zulu", host_n2.clone(), "w4"),
    ];
    for (key, host, tag) in worker_specs {
        let key_owned = key.to_owned();
        let tag_owned = tag.to_owned();
        let history_ref = Arc::clone(&history);
        let stop_ref = Arc::clone(&stop_flag);
        let writes_ref = Arc::clone(&committed_writes);
        workers.push(tokio::spawn(async move {
            let mut local_seq = 1_u64; // seq 1 was pre-admitted
            let mut iter_idx = 0_u64;
            while !stop_ref.load(Ordering::Relaxed) || iter_idx < 8 {
                iter_idx += 1;
                let rcpt_key = format!("live:{tag_owned}:{key_owned}:{iter_idx}");
                let payload = format!("op-{iter_idx}").into_bytes();
                let req = admit_req(&key_owned, &rcpt_key, payload);

                // Linearizable write (admit).
                let inv = origin.elapsed().as_nanos();
                let out = host
                    .admit(&req)
                    .await
                    .expect("concurrent admit must survive split/merge");
                let ret = origin.elapsed().as_nanos();
                let assigned = match out {
                    AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
                };
                assert_eq!(
                    assigned,
                    local_seq + 1,
                    "monotonic sequence must never gap or duplicate on {key_owned}"
                );
                local_seq = assigned;
                writes_ref.fetch_add(1, Ordering::Relaxed);
                history_ref.lock().expect("hist lock").push(RegisterEvent {
                    key: key_owned.clone(),
                    invoke_ns: inv,
                    return_ns: ret,
                    op: RegisterOp::AdmitFresh {
                        assigned_seq: assigned,
                    },
                });

                // Immediately retry the exact same receipt_key to prove deduplication across cutover!
                let dup = host
                    .admit(&req)
                    .await
                    .expect("duplicate retry must survive split/merge");
                match dup {
                    AdmitOutcome::Duplicate { seq, .. } => assert_eq!(seq, assigned),
                    AdmitOutcome::Accepted { seq, .. } => {
                        panic!("DUPLICATE RECEIPT ACCEPTED TWICE on {key_owned}: seq={seq}");
                    }
                }

                // Drain all queued inbox entries (including pre-admitted seq=1 on first iter)
                // so actor snapshots migrate AND ReadIndex verifies every single write linearly!
                let mut claim_epoch_bump = 0_u64;
                while let Some(entry) = host.peek_head(&key_owned).await.expect("peek head") {
                    claim_epoch_bump += 1;
                    let next_epoch = iter_idx * 10 + claim_epoch_bump;
                    let claimed = host
                        .claim_owner(&key_owned, &tag_owned, next_epoch)
                        .await
                        .expect("claim owner");
                    let _ = host
                        .complete_turn_guarded(
                            TurnCommit {
                                address: key_owned.clone(),
                                expected_seq: entry.seq,
                                expected_revision: claimed.revision,
                                owner_id: tag_owned.clone(),
                                owner_epoch: next_epoch,
                                kind: TurnCommitKind::Commit {
                                    schema_version: 1,
                                    next_snapshot: format!("snap:{}", entry.seq).into_bytes(),
                                    cached_reply: None,
                                    operation_key: None,
                                    facts: Vec::new(),
                                    effects: Vec::new(),
                                },
                                receipt_ttl: None,
                            },
                            &[],
                            None,
                        )
                        .await
                        .expect("complete turn");
                }
                let r_inv = origin.elapsed().as_nanos();
                let after = host
                    .actor(&key_owned)
                    .await
                    .expect("actor read after commit")
                    .expect("actor exists");
                let r_ret = origin.elapsed().as_nanos();
                assert_eq!(after.completed_seq, local_seq);
                history_ref.lock().expect("hist lock").push(RegisterEvent {
                    key: key_owned.clone(),
                    invoke_ns: r_inv,
                    return_ns: r_ret,
                    op: RegisterOp::ReadMaxSeq {
                        observed_max_seq: after.completed_seq,
                    },
                });
                sleep(Duration::from_millis(5)).await;
            }
            (key_owned, local_seq)
        }));
    }

    // Spawn concurrent cross-shard Saga driver transferring funds across the split boundary!
    let saga_stop = Arc::clone(&stop_flag);
    let saga_count_ref = Arc::clone(&saga_successes);
    let saga_host = host_n4.clone();
    let saga_task = tokio::spawn(async move {
        let saga = DurableSagaCoordinator::new(saga_host, SystemClock, "saga-split-worker", 1);
        let mut idx = 0_u64;
        while !saga_stop.load(Ordering::Relaxed) || idx < 4 {
            idx += 1;
            let outcome = saga
                .execute_or_resume(&CrossShardTransfer {
                    transfer_id: format!("tx-split-{idx}"),
                    from_account: src_acct.to_owned(),
                    to_account: dst_acct.to_owned(),
                    amount: 50,
                    timeout: Duration::from_secs(30),
                })
                .await
                .expect("saga must survive online split and merge");
            assert_eq!(outcome, SagaOutcome::Committed);
            saga_count_ref.fetch_add(1, Ordering::Relaxed);
            sleep(Duration::from_millis(10)).await;
        }
    });

    // Wait briefly so live concurrent traffic is actively running before splitting!
    sleep(Duration::from_millis(80)).await;

    // Build OnlineShardManager across all 5 live voters.
    let mut manager = OnlineShardManager::new(meta_n1.clone()).with_chunk_bytes(16 * 1024);
    for (idx, &vid) in voters.iter().enumerate() {
        manager.register_voter(
            vid,
            ManagedVoterHandle {
                node: nodes[idx].clone(),
                store: Arc::clone(&stores[idx]),
                store_dir: temp.path().join(format!("n{vid}")).join("redb"),
            },
        );
    }

    // === PHASE 1: LIVE ONLINE SPLIT Shard 1 [-inf, +inf) -> Shard 1 [-inf, "acct:m") + Shard 2 ["acct:m", +inf) ===
    // Notice Shard 2 dynamically mounts on a DIFFERENT voter subset `[3, 4, 5]` with zero restart!
    let split_table = manager
        .split_shard(
            1,
            2,
            b"acct:m".to_vec(),
            vec![3, 4, 5],
            Duration::from_secs(15),
        )
        .await
        .expect("online split must succeed under live traffic");
    assert_eq!(split_table.shards.len(), 2);
    assert_eq!(split_table.shards[&1].range_hi, b"acct:m");
    assert_eq!(split_table.shards[&2].range_lo, b"acct:m");
    assert_eq!(split_table.shards[&2].voters, vec![3, 4, 5]);
    assert_eq!(
        split_table.route_address("acct:alpha").map(|d| d.shard_id),
        Some(1)
    );
    assert_eq!(
        split_table.route_address("acct:zulu").map(|d| d.shard_id),
        Some(2)
    );
    assert_eq!(
        split_table.route_address(src_acct).map(|d| d.shard_id),
        Some(1)
    );
    assert_eq!(
        split_table.route_address(dst_acct).map(|d| d.shard_id),
        Some(2)
    );

    // Verify Shard 2 is actively hosted on nodes 3, 4, 5 and NOT on nodes 1, 2!
    assert!(nodes[2].hosted_shards().contains(&2));
    assert!(nodes[3].hosted_shards().contains(&2));
    assert!(nodes[4].hosted_shards().contains(&2));
    assert!(!nodes[0].hosted_shards().contains(&2));

    // Let concurrent traffic + cross-shard Sagas hammer the split 2-shard cluster!
    sleep(Duration::from_millis(150)).await;

    // Re-verify pre-split receipts on BOTH shards (must still deduplicate with exact seq=1!).
    for (key, rcpt, orig_seq) in &pre_receipts {
        let dup = host_n1
            .admit(&admit_req(key, rcpt, b"seed-payload".to_vec()))
            .await
            .expect("post-split duplicate receipt check");
        match dup {
            AdmitOutcome::Duplicate { seq, .. } => assert_eq!(seq, *orig_seq),
            AdmitOutcome::Accepted { seq, .. } => {
                panic!("pre-split receipt {rcpt} lost across split (got seq={seq})");
            }
        }
    }

    // === PHASE 2: LIVE ONLINE MERGE Shard 1 + Shard 2 -> Shard 1 [-inf, +inf) ===
    let merged_table = manager
        .merge_shards(1, 2, Duration::from_secs(15))
        .await
        .expect("online merge must succeed under live traffic");
    assert_eq!(merged_table.shards.len(), 1);
    assert!(merged_table.shards[&1].range_lo.is_empty());
    assert!(merged_table.shards[&1].range_hi.is_empty());
    assert!(!nodes[2].hosted_shards().contains(&2));
    assert!(!stores[2].mounted_shards().contains(&2));

    // Let post-merge traffic run briefly, then stop cleanly.
    sleep(Duration::from_millis(80)).await;
    stop_flag.store(true, Ordering::Relaxed);

    let mut final_seqs = BTreeMap::new();
    for handle in workers {
        let (k, seq) = handle.await.expect("worker join");
        final_seqs.insert(k, seq);
    }
    saga_task.await.expect("saga join");

    assert!(
        committed_writes.load(Ordering::Relaxed) >= 32,
        "expected >=32 concurrent writes across split/merge"
    );
    let total_sagas = saga_successes.load(Ordering::Relaxed);
    assert!(total_sagas >= 4, "expected >=4 committed cross-shard sagas");

    // 1. Verify ZERO lost updates across all 4 actors after split + merge.
    for (key, expected_seq) in &final_seqs {
        let actor = host_n1
            .actor(key)
            .await
            .expect("final actor read")
            .expect("actor must exist");
        let head = host_n1.peek_head(key).await.expect("final head read");
        assert!(
            actor.completed_seq == *expected_seq || head.is_some_and(|h| h.seq <= *expected_seq),
            "lost update detected for {key}: expected_seq={expected_seq}, completed={}",
            actor.completed_seq
        );
        assert_eq!(
            actor.completed_seq, *expected_seq,
            "every admitted turn for {key} must be accounted for with 0 lost updates"
        );
    }

    // 2. Verify ZERO duplicate pre-split receipts after merge as well.
    for (key, rcpt, orig_seq) in &pre_receipts {
        let dup = host_n2
            .admit(&admit_req(key, rcpt, b"seed-payload".to_vec()))
            .await
            .expect("post-merge duplicate check");
        match dup {
            AdmitOutcome::Duplicate { seq, .. } => assert_eq!(seq, *orig_seq),
            AdmitOutcome::Accepted { .. } => {
                panic!("pre-split receipt {rcpt} lost after merge!");
            }
        }
    }

    // 3. Verify EXACT double-entry balance conservation across all Sagas!
    let final_src = ledger
        .load(src_acct)
        .await
        .expect("final src bal")
        .posted_balance;
    let final_dst = ledger
        .load(dst_acct)
        .await
        .expect("final dst bal")
        .posted_balance;
    assert_eq!(final_src + final_dst, 15_000, "double-entry sum violated");
    assert_eq!(final_src, 10_000 - total_sagas * 50);
    assert_eq!(final_dst, 5_000 + total_sagas * 50);

    // Confirm a post-merge ledger two-phase debit still works cleanly on Shard 1.
    let _ = ledger
        .apply(
            dst_acct,
            "post-merge:reserve",
            LedgerOp::ReserveDebit {
                transfer_id: String::from("post-merge-1"),
                amount: 10,
            },
        )
        .await
        .expect("post-merge reserve debit");
    let _ = ledger
        .apply(
            dst_acct,
            "post-merge:confirm",
            LedgerOp::ConfirmHold {
                transfer_id: String::from("post-merge-1"),
            },
        )
        .await
        .expect("post-merge confirm debit");
    assert_eq!(
        ledger
            .load(dst_acct)
            .await
            .expect("bal after debit")
            .posted_balance,
        final_dst - 10
    );

    // 4. Verify full Porcupine linearizability over the entire recorded concurrent history!
    let recorded = history.lock().expect("history").clone();
    assert!(recorded.len() >= 32, "expected rich recorded history");
    verify_porcupine_linearizable(&recorded).expect("history must be Porcupine-linearizable");

    for node in nodes {
        node.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[expect(
    clippy::too_many_lines,
    reason = "verifies ClusterMigrationCoordinator zero-ping-pong + deterministic mid-Drain cancellation cleanup"
)]
async fn cluster_migration_coordinator_prevents_ping_pong_and_cancel_guard_cleans_draining() {
    let temp = TempDir::new().expect("tempdir");
    let voters: Vec<NodeId> = vec![1, 2, 3];
    // Shard 0 = Metadata Shard (stores ClusterMigrationCoordinator leases/cooldowns), Shard 1 = Chat shard.
    let (nodes, _stores) = start_n_node_cluster(&temp, "phase5-automig", &voters, vec![0, 1]).await;

    let meta_n1 = MetadataClient::new(nodes[0].clone()).with_deadline(DEADLINE);
    let meta_n2 = MetadataClient::new(nodes[1].clone()).with_deadline(DEADLINE);
    let _ = meta_n1
        .bootstrap(vec![ShardDescriptor::full_range(1, voters.clone())])
        .await
        .expect("bootstrap metadata");

    // Wait for SWIM membership to converge across all 3 nodes with Alive peers.
    for _ in 0..40 {
        if nodes[0].peers().len() == 3 && nodes[1].peers().len() == 3 {
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }

    let coord_n1 = Arc::new(ClusterMigrationCoordinator::new(meta_n1.clone()));
    let coord_n2 = Arc::new(ClusterMigrationCoordinator::new(meta_n2));

    let cfg = AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(10),
        sustained_window: Duration::from_millis(20),
        min_overloaded_samples: 2,
        cooldown: Duration::from_secs(5),
        move_back_calm_window: Duration::from_secs(2),
        reservation_ttl: Duration::from_secs(5),
        handoff_deadline: Duration::from_secs(4),
        ..AutoMigrationConfig::default()
    };

    // Two independent per-node controllers backed by the SAME replicated Metadata Shard 0!
    let ctrl_n1 = AutoMigrationController::new(cfg.clone()).with_coordinator(coord_n1);
    let ctrl_n2 = AutoMigrationController::new(cfg).with_coordinator(coord_n2);

    // === Part A: Zero ping-pong across independent node controllers ===
    let chat_key = ChatKey::entity(77, 1001);
    let claim_out = nodes[0]
        .propose(
            1,
            Command::Claim {
                key: chat_key.clone(),
                worker: nodes[0].worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim chat on node 1");
    let owner_n1 = match claim_out {
        Outcome::Owned(o) => o,
        other => panic!("expected Owned, got {other:?}"),
    };

    let t0 = TokioInstant::now();
    ctrl_n1.record_turn(
        &chat_key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(25),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 64,
            observed_at: t0,
        },
    );
    sleep(Duration::from_millis(30)).await;
    ctrl_n1.record_turn(
        &chat_key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(25),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 64,
            observed_at: TokioInstant::now(),
        },
    );

    let dec1 = ctrl_n1
        .try_migrate(
            &nodes[0],
            1,
            chat_key.clone(),
            owner_n1,
            "chat:77:1001",
            |_| true,
        )
        .await
        .expect("node 1 migrate");
    let new_owner: Owner = match dec1 {
        MigrationDecision::Migrated { to, .. } => to,
        other => panic!("expected Migrated from node 1, got {other:?}"),
    };
    assert_ne!(new_owner.worker.node, 1);

    // Now the destination node's independent controller immediately observes high CPU too!
    // Without ClusterMigrationCoordinator it would immediately ping-pong back; WITH it,
    // Metadata Shard 0 enforces cluster-wide cooldown and blocks ping-pong!
    let dest_idx = usize::try_from(new_owner.worker.node - 1).expect("idx");
    let t1 = TokioInstant::now();
    ctrl_n2.record_turn(
        &chat_key,
        new_owner.worker.node,
        TurnSample {
            cpu_duration: Duration::from_millis(30),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 64,
            observed_at: t1,
        },
    );
    sleep(Duration::from_millis(30)).await;
    ctrl_n2.record_turn(
        &chat_key,
        new_owner.worker.node,
        TurnSample {
            cpu_duration: Duration::from_millis(30),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 64,
            observed_at: TokioInstant::now(),
        },
    );

    let dec2 = ctrl_n2
        .try_migrate(
            &nodes[dest_idx],
            1,
            chat_key.clone(),
            new_owner,
            "chat:77:1001",
            |_| true,
        )
        .await
        .expect("dest node migrate attempt");
    match dec2 {
        MigrationDecision::NotTriggered(TriggerStatus::Cooldown { remaining }) => {
            assert!(
                remaining > Duration::ZERO,
                "cooldown must be enforced cluster-wide"
            );
        }
        other => panic!("expected cluster-wide Cooldown blocking ping-pong, got {other:?}"),
    }

    // Verify metadata shard recorded the lease cooldown.
    let lease_key = format!("{}:{}:{}", chat_key.bot, chat_key.chat, chat_key.scope);
    let lease = meta_n1
        .migration_lease(&lease_key)
        .await
        .expect("read lease")
        .expect("lease record exists");
    assert!(!lease.active);
    assert!(lease.cooldown_until_ms > 0);

    // === Part B: Mid-Drain Future Cancellation Cleanup (zero chats stuck in Draining) ===
    // Use a fresh controller so Node 1's per-node cooldown from Part A does not block Part B.
    let ctrl_cancel = AutoMigrationController::new(AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(10),
        sustained_window: Duration::from_millis(20),
        min_overloaded_samples: 2,
        cooldown: Duration::from_millis(50),
        move_back_calm_window: Duration::from_secs(2),
        reservation_ttl: Duration::from_secs(5),
        handoff_deadline: Duration::from_secs(4),
        ..AutoMigrationConfig::default()
    })
    .with_coordinator(Arc::new(ClusterMigrationCoordinator::new(meta_n1)));

    let cancel_key = ChatKey::entity(88, 2002);
    let _ = nodes[0]
        .propose(
            1,
            Command::enqueue(cancel_key.clone(), 1, b"inflight-work".to_vec()),
            DEADLINE,
        )
        .await
        .expect("enqueue work");
    let cancel_owner = match nodes[0]
        .propose(
            1,
            Command::Claim {
                key: cancel_key.clone(),
                worker: nodes[0].worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim cancel_key")
    {
        Outcome::Owned(o) => o,
        other => panic!("expected Owned, got {other:?}"),
    };
    let ticket = match nodes[0]
        .propose(
            1,
            Command::Begin {
                key: cancel_key.clone(),
                owner: cancel_owner,
                seq: 1,
            },
            DEADLINE,
        )
        .await
        .expect("begin in-flight turn")
    {
        Outcome::Begun(t) => t,
        other => panic!("expected Begun, got {other:?}"),
    };

    // Trigger sustained overload on cancel_key.
    let t2 = TokioInstant::now();
    ctrl_cancel.record_turn(
        &cancel_key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(25),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 32,
            observed_at: t2,
        },
    );
    sleep(Duration::from_millis(30)).await;
    ctrl_cancel.record_turn(
        &cancel_key,
        1,
        TurnSample {
            cpu_duration: Duration::from_millis(25),
            external_io_duration: Duration::ZERO,
            queue_wait: Duration::ZERO,
            snapshot_bytes: 32,
            observed_at: TokioInstant::now(),
        },
    );

    // Spawn try_migrate while the Begin turn is still in flight so it deterministically
    // commits Command::Drain and parks in wait_chat_quiescent!
    let mig_ctrl = ctrl_cancel.clone();
    let mig_node = nodes[0].clone();
    let mig_key = cancel_key.clone();
    let mig_handle = tokio::spawn(async move {
        let _ = mig_ctrl
            .try_migrate(&mig_node, 1, mig_key, cancel_owner, "chat:88:2002", |_| {
                true
            })
            .await;
    });

    // Wait until Command::Drain is committed and observable via quorum read.
    let mut saw_draining = false;
    for _ in 0..80 {
        if let Ok(Some(view)) = nodes[0]
            .read_chat_quorum(1, cancel_key.clone(), Duration::from_secs(1))
            .await
            && view.draining_to.is_some()
        {
            saw_draining = true;
            break;
        }
        sleep(Duration::from_millis(15)).await;
    }
    assert!(
        saw_draining,
        "expected chat to enter Draining while turn is in flight"
    );

    // Cancel the in-flight migration future RIGHT IN THE MIDDLE OF DRAINING!
    mig_handle.abort();
    let _ = mig_handle.await;

    // Now finish the in-flight turn; MigrationCancelGuard's spawned cleanup must abort Draining!
    let fin = nodes[0]
        .propose(
            1,
            Command::Finish {
                ticket,
                snapshot: b"done".to_vec(),
                intents: Vec::new(),
            },
            DEADLINE,
        )
        .await
        .expect("finish in-flight turn");
    assert_eq!(fin, Outcome::Finished);

    // Poll until MigrationCancelGuard's Command::Abort clears Draining and restores Owned!
    let mut recovered = false;
    for _ in 0..80 {
        if let Ok(Some(view)) = nodes[0]
            .read_chat_quorum(1, cancel_key.clone(), Duration::from_secs(1))
            .await
            && view.draining_to.is_none()
            && !view.running
            && view.owner.is_some_and(|(node_id, _, _)| node_id == 1)
        {
            recovered = true;
            break;
        }
        sleep(Duration::from_millis(20)).await;
    }
    assert!(
        recovered,
        "MigrationCancelGuard must abort Draining and restore Owned after mid-Drain future cancellation"
    );

    for node in nodes {
        node.shutdown().await;
    }
}
