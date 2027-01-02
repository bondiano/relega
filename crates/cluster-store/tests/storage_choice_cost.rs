//! `A08`: Storage choice cost benchmark running identical `RoomReservation` commands,
//! duplicate replays, outbox external effects, and cold restart recovery across:
//! 1. `MemoryDurableHost` (volatile RAM, 0 fsync)
//! 2. `SqliteDurableHost` (WAL + `PRAGMA synchronous = FULL`)
//! 3. `AsyncSqliteDurableHost` (WAL + `FULL` + group-commit batching)
//! 4. 3-node `ClusterDurableHost` (TCP + mTLS + `F_FULLFSYNC`/`fdatasync` WAL + `redb` `WalBackedCheckpoint`)
//!
//! Reports separate latencies (p50/p99) for admit, commit, duplicate replay, outbox delivery,
//! cold restart recovery, and on-disk footprint across both a **single hot key** and **many keys**.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::{ClusterDurableHost, RedbDurabilityMode, RedbShardStore, ShardRouter};
use relega_core::domain::Aggregate as _;
use relega_core::messaging::DeliveryPolicy;
use relega_room::reservation::{ReservationCommand, RoomReservation};
use relega_sqlite::{AsyncSqliteDurableHost, GroupCommitConfig, SqliteDurableHost};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableHost, FactSpec, MemoryDurableHost, OutboxSpec, SystemClock,
    TurnCommit, TurnCommitKind,
};
use tempfile::TempDir;

const VOTERS: [NodeId; 3] = [1, 2, 3];

#[derive(Clone, Debug)]
struct ModeCostReport {
    backend: &'static str,
    workload: &'static str,
    durability_settings: &'static str,
    admit_p50_us: u128,
    admit_p99_us: u128,
    commit_p50_us: u128,
    commit_p99_us: u128,
    duplicate_p50_us: u128,
    duplicate_p99_us: u128,
    effect_p50_us: u128,
    effect_p99_us: u128,
    recovery_us: u128,
    disk_bytes: u64,
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile index lies strictly inside 0..sorted.len()"
)]
fn pct_us(samples: &mut [u128], p: f64) -> u128 {
    if samples.is_empty() {
        return 0;
    }
    samples.sort_unstable();
    let max_idx = samples.len() - 1;
    let idx = ((p * max_idx as f64).round() as usize).min(max_idx);
    samples[idx]
}

fn dir_bytes(path: &Path) -> u64 {
    if path.is_file() {
        return fs::metadata(path).map_or(0, |m| m.len());
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            total = total.saturating_add(dir_bytes(&p));
        } else if let Ok(m) = entry.metadata() {
            total = total.saturating_add(m.len());
        }
    }
    total
}

fn generate_pki(cluster_id: &str) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster_id}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in &VOTERS {
        let key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::new(vec![
            String::from("localhost"),
            format!("relega-node-{id}.relega"),
        ])
        .expect("leaf params");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("relega-node-{id}.{cluster_id}"));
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

async fn start_cluster_at(
    root: &Path,
    cluster_id: &str,
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
    shards: &[usize],
) -> Vec<ClusterNode> {
    let mut nodes = Vec::with_capacity(VOTERS.len());
    for &id in &VOTERS {
        let dir = root.join(format!("n{id}"));
        let store = Arc::new(
            RedbShardStore::open(dir.join("redb"), shards.iter().copied())
                .expect("open redb")
                .with_durability_mode(RedbDurabilityMode::default()),
        );
        let mut cfg = NodeConfig::voter(cluster_id, id, VOTERS, dir, pki[&id].clone())
            .with_opaque_engine(store as Arc<dyn OpaqueStateEngine>);
        cfg.shards = shards.to_vec();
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
    nodes
}

async fn measure_host_workload<H: DurableHost>(
    host: &H,
    keys: &[String],
    ops_total: usize,
) -> (Vec<u128>, Vec<u128>, Vec<u128>, Vec<u128>) {
    let mut states: BTreeMap<String, (RoomReservation, u64)> = BTreeMap::new();
    for key in keys {
        let actor = host
            .claim_owner(key, "bench-owner", 1)
            .await
            .expect("claim");
        states.insert(key.clone(), (RoomReservation::default(), actor.revision));
    }

    let mut admit_us = Vec::with_capacity(ops_total);
    let mut commit_us = Vec::with_capacity(ops_total);
    let mut dup_us = Vec::with_capacity(ops_total);
    let mut effect_us = Vec::with_capacity(ops_total);

    for i in 0..ops_total {
        let key = &keys[i % keys.len()];
        let slot_start = u64::try_from(i).expect("u64") * 10_000 + 1_000;
        let cmd = ReservationCommand::PlaceHold {
            tenant_id: format!("tenant-{i}"),
            reservation_id: format!("res-{i}"),
            slot_start_ms: slot_start,
            slot_end_ms: slot_start + 5_000,
            expires_at_ms: slot_start + 3_000,
        };
        let payload = serde_json::to_vec(&cmd).expect("encode cmd");
        let req = AdmitRequest {
            address: key.clone(),
            receipt_key: format!("rcpt:{key}:{i}"),
            codec: String::from("json/v1"),
            payload,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        };

        let t0 = Instant::now();
        let outcome = host.admit(&req).await.expect("admit");
        admit_us.push(t0.elapsed().as_micros());
        let AdmitOutcome::Accepted { seq, .. } = outcome else {
            panic!("expected fresh admission");
        };

        let (state, rev) = states.get_mut(key).expect("tracked key");
        let ev = state.decide(&cmd).expect("valid non-overlapping hold");
        let next_state = state.evolve(&ev);
        let commit = TurnCommit {
            address: key.clone(),
            expected_seq: seq,
            expected_revision: *rev,
            owner_id: String::from("bench-owner"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(&next_state).expect("snap"),
                cached_reply: Some(b"held".to_vec()),
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: format!("es:{key}"),
                    schema_version: 1,
                    payload: serde_json::to_vec(&ev).expect("ev"),
                }],
                effects: vec![OutboxSpec {
                    target: String::from("notify:webhook"),
                    payload: b"ok".to_vec(),
                    idempotent: true,
                }],
            },
            receipt_ttl: None,
        };

        let t1 = Instant::now();
        host.complete_turn(commit).await.expect("commit");
        commit_us.push(t1.elapsed().as_micros());
        *state = next_state;
        *rev += 1;

        // Duplicate replay cost (receipt hit).
        let t2 = Instant::now();
        let dup = host.admit(&req).await.expect("dup");
        dup_us.push(t2.elapsed().as_micros());
        assert!(matches!(dup, AdmitOutcome::Duplicate { .. }));

        // External effect lifecycle cost (claim + mark delivered).
        let t3 = Instant::now();
        let claimed = host
            .claim_next_effect(key, "bench-owner", 1)
            .await
            .expect("claim eff")
            .expect("eff present");
        host.mark_effect_delivered(&claimed.id, "bench-owner", 1)
            .await
            .expect("mark delivered");
        effect_us.push(t3.elapsed().as_micros());
    }

    (admit_us, commit_us, dup_us, effect_us)
}

struct WorkloadSamples {
    admit: Vec<u128>,
    commit: Vec<u128>,
    dup: Vec<u128>,
    eff: Vec<u128>,
    recovery_us: u128,
    disk_bytes: u64,
}

fn summarize(
    backend: &'static str,
    workload: &'static str,
    durability_settings: &'static str,
    mut samples: WorkloadSamples,
) -> ModeCostReport {
    ModeCostReport {
        backend,
        workload,
        durability_settings,
        admit_p50_us: pct_us(&mut samples.admit, 0.50),
        admit_p99_us: pct_us(&mut samples.admit, 0.99),
        commit_p50_us: pct_us(&mut samples.commit, 0.50),
        commit_p99_us: pct_us(&mut samples.commit, 0.99),
        duplicate_p50_us: pct_us(&mut samples.dup, 0.50),
        duplicate_p99_us: pct_us(&mut samples.dup, 0.99),
        effect_p50_us: pct_us(&mut samples.eff, 0.50),
        effect_p99_us: pct_us(&mut samples.eff, 0.99),
        recovery_us: samples.recovery_us,
        disk_bytes: samples.disk_bytes,
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "runs and compares single-hot-key and many-key RoomReservation workloads across Memory, SQLite, AsyncSQLite, and 3-node Cluster"
)]
async fn a08_storage_choice_cost_room_reservation_matrix() {
    let temp = TempDir::new().expect("tempdir");
    let single_key = vec![String::from("room:hot-1")];
    let many_keys: Vec<String> = (0..16).map(|i| format!("room:many-{i:02}")).collect();
    let ops_per_case = 16_usize;

    let mut reports = Vec::new();

    for (workload_label, keys) in [
        ("single_hot_key", &single_key),
        ("many_keys_16", &many_keys),
    ] {
        // 1. MemoryDurableHost (volatile RAM; recovery loses all state -> 0 persisted keys).
        let mem = MemoryDurableHost::new(SystemClock);
        let (a, c, d, e) = measure_host_workload(&mem, keys, ops_per_case).await;
        let t_rec = Instant::now();
        let mem_restarted = MemoryDurableHost::new(SystemClock);
        assert!(mem_restarted.actor(&keys[0]).is_none());
        let rec_us = t_rec.elapsed().as_micros();
        reports.push(summarize(
            "MemoryDurableHost",
            workload_label,
            "RAM only, 0 fsync (volatile; state lost on restart)",
            WorkloadSamples {
                admit: a,
                commit: c,
                dup: d,
                eff: e,
                recovery_us: rec_us,
                disk_bytes: 0,
            },
        ));

        // 2. SqliteDurableHost (WAL + PRAGMA synchronous = FULL).
        let sq_dir = temp.path().join(format!("sqlite-{workload_label}"));
        fs::create_dir_all(&sq_dir).expect("mkdir sqlite");
        let sq_path = sq_dir.join("room.sqlite");
        let sq = SqliteDurableHost::open(&sq_path).expect("open sqlite");
        let (a, c, d, e) = measure_host_workload(&sq, keys, ops_per_case).await;
        drop(sq);
        let disk = dir_bytes(&sq_dir);
        let t_rec = Instant::now();
        let sq_reopened = SqliteDurableHost::open(&sq_path).expect("reopen sqlite");
        let recovered = sq_reopened
            .actor(&keys[0])
            .expect("read recovered")
            .expect("actor survived sqlite restart");
        assert!(recovered.revision >= 1);
        let rec_us = t_rec.elapsed().as_micros();
        reports.push(summarize(
            "SqliteDurableHost",
            workload_label,
            "SQLite WAL + PRAGMA synchronous=FULL (local disk fsync)",
            WorkloadSamples {
                admit: a,
                commit: c,
                dup: d,
                eff: e,
                recovery_us: rec_us,
                disk_bytes: disk,
            },
        ));

        // 3. AsyncSqliteDurableHost (WAL + FULL + group commit).
        let asq_dir = temp.path().join(format!("async-sqlite-{workload_label}"));
        fs::create_dir_all(&asq_dir).expect("mkdir async sqlite");
        let asq_path = asq_dir.join("room.sqlite");
        let asq = AsyncSqliteDurableHost::open_with_config(&asq_path, GroupCommitConfig::default())
            .expect("open async sqlite");
        let (a, c, d, e) = measure_host_workload(&asq, keys, ops_per_case).await;
        drop(asq);
        let disk = dir_bytes(&asq_dir);
        let t_rec = Instant::now();
        let asq_reopened =
            AsyncSqliteDurableHost::open_with_config(&asq_path, GroupCommitConfig::default())
                .expect("reopen async sqlite");
        let recovered = asq_reopened
            .actor(&keys[0])
            .await
            .expect("read recovered")
            .expect("actor survived async sqlite restart");
        assert!(recovered.revision >= 1);
        let rec_us = t_rec.elapsed().as_micros();
        reports.push(summarize(
            "AsyncSqliteDurableHost",
            workload_label,
            "SQLite WAL + FULL + group-commit writer thread",
            WorkloadSamples {
                admit: a,
                commit: c,
                dup: d,
                eff: e,
                recovery_us: rec_us,
                disk_bytes: disk,
            },
        ));

        // 4. 3-node ClusterDurableHost (TCP + mTLS + F_FULLFSYNC WAL + redb WalBackedCheckpoint).
        let cl_dir = temp.path().join(format!("cluster-{workload_label}"));
        let cluster_id = format!("a08-{workload_label}");
        let pki = generate_pki(&cluster_id);
        let shards: Vec<usize> = if keys.len() == 1 {
            vec![0]
        } else {
            (0..4).collect()
        };
        let nodes = start_cluster_at(&cl_dir, &cluster_id, &pki, &shards).await;
        let host = ClusterDurableHost::new(nodes[0].clone(), ShardRouter::new(shards.clone()))
            .with_deadline(Duration::from_secs(10));
        let (a, c, d, e) = measure_host_workload(&host, keys, ops_per_case).await;
        for n in nodes {
            n.shutdown().await;
        }
        let disk = dir_bytes(&cl_dir);

        let t_rec = Instant::now();
        let restarted_nodes = start_cluster_at(&cl_dir, &cluster_id, &pki, &shards).await;
        let restarted_host =
            ClusterDurableHost::new(restarted_nodes[0].clone(), ShardRouter::new(shards))
                .with_deadline(Duration::from_secs(10));
        let recovered = restarted_host
            .actor(&keys[0])
            .await
            .expect("cluster recovered read")
            .expect("actor survived 3-node cluster restart");
        assert!(recovered.revision >= 1);
        let rec_us = t_rec.elapsed().as_micros();
        for n in restarted_nodes {
            n.shutdown().await;
        }

        reports.push(summarize(
            "ClusterDurableHost (3v)",
            workload_label,
            "3-voter Multi-Paxos TCP+mTLS + WAL fsync + redb WalBackedCheckpoint",
            WorkloadSamples {
                admit: a,
                commit: c,
                dup: d,
                eff: e,
                recovery_us: rec_us,
                disk_bytes: disk,
            },
        ));
    }

    assert_eq!(reports.len(), 8);
    println!(
        "\n| Backend | Workload | Settings | Admit p50/p99 (µs) | Commit p50/p99 (µs) | Dup p50/p99 (µs) | Effect p50/p99 (µs) | Recovery (µs) | Disk (KiB) |"
    );
    println!("|---|---|---|---:|---:|---:|---:|---:|---:|");
    for r in &reports {
        assert!(r.commit_p99_us >= r.commit_p50_us);
        assert!(r.admit_p99_us >= r.admit_p50_us);
        println!(
            "| {} | {} | {} | {} / {} | {} / {} | {} / {} | {} / {} | {} | {}.{} |",
            r.backend,
            r.workload,
            r.durability_settings,
            r.admit_p50_us,
            r.admit_p99_us,
            r.commit_p50_us,
            r.commit_p99_us,
            r.duplicate_p50_us,
            r.duplicate_p99_us,
            r.effect_p50_us,
            r.effect_p99_us,
            r.recovery_us,
            r.disk_bytes / 1024,
            (r.disk_bytes % 1024) * 10 / 1024,
        );
    }
}
