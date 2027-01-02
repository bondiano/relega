//! Level 5 Honest Production Benchmarks & Soak Suite (`relega-cluster-store` + `relega-cluster-net`).
//!
//! All benchmarks run over **real live TCP + mutual TLS 1.3** with **strict `F_FULLFSYNC`/`fdatasync`**
//! WAL disks and **ACID `redb`** materialized shard stores — zero synthetic in-memory shortcuts.
//!
//! Marked `#[ignore]` so regular `cargo test` remains fast; invoke in `--release`:
//! ```sh
//! cargo test --locked --release -p relega-cluster-store --test cluster_store_bench -- --ignored --nocapture
//! ```
//! Override soak duration via `RELEGA_SOAK_SECS` (default `600` = 10-minute local gate;
//! `14400` = 4-hour nightly gate).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::mem;
use std::path::Path;
use std::process::{self, Command as OsCommand};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::{ChatKey, Command, NodeId, Outcome, ReplicaConfig};
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine};
use relega_cluster_store::protocol::{DURABLE_LOG_NAMESPACE, DurableLogOp, WireDeliveryPolicy};
use relega_cluster_store::{ClusterDurableHost, RedbDurabilityMode, RedbShardStore, ShardRouter};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{AdmitRequest, DurableHost, TurnCommit, TurnCommitKind};
use tempfile::TempDir;
use tokio::sync::Semaphore;
use tokio::time::sleep;

const DEADLINE: Duration = Duration::from_secs(15);

fn generate_pki(cluster_id: &str, nodes: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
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
    for &id in nodes {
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

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile index lies strictly within 0..sorted.len()"
)]
fn pct(sorted: &[Duration], p: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let max_idx = sorted.len() - 1;
    let raw = (p * max_idx as f64).round();
    let idx = if raw <= 0.0 {
        0
    } else {
        (raw as usize).min(max_idx)
    };
    sorted[idx]
}

fn fmt_ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1_000.0)
}

fn current_rss_kib() -> u64 {
    let pid = process::id().to_string();
    let Ok(out) = OsCommand::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
    else {
        return 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
}

fn current_open_fds() -> usize {
    let fd_dir = if Path::new("/proc/self/fd").exists() {
        Path::new("/proc/self/fd")
    } else {
        Path::new("/dev/fd")
    };
    fs::read_dir(fd_dir).map_or(0, Iterator::count)
}

fn dir_disk_bytes(root: &Path) -> u64 {
    let mut total = 0_u64;
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total = total.saturating_add(dir_disk_bytes(&path));
        } else if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

async fn start_voters(
    temp: &TempDir,
    cluster_id: &str,
    voters: &[NodeId],
    shards: &[usize],
    replica_cfg: ReplicaConfig,
    with_redb: bool,
) -> (Vec<ClusterNode>, Vec<Option<Arc<RedbShardStore>>>) {
    start_voters_with_durability(
        temp,
        cluster_id,
        voters,
        shards,
        replica_cfg,
        with_redb,
        RedbDurabilityMode::default(),
    )
    .await
}

async fn start_voters_with_durability(
    temp: &TempDir,
    cluster_id: &str,
    voters: &[NodeId],
    shards: &[usize],
    replica_cfg: ReplicaConfig,
    with_redb: bool,
    durability: RedbDurabilityMode,
) -> (Vec<ClusterNode>, Vec<Option<Arc<RedbShardStore>>>) {
    let pki = generate_pki(cluster_id, voters);
    let mut nodes = Vec::with_capacity(voters.len());
    let mut stores = Vec::with_capacity(voters.len());
    for &id in voters {
        let dir = temp.path().join(format!("n{id}"));
        let store = if with_redb {
            Some(Arc::new(
                RedbShardStore::open(dir.join("redb"), shards.iter().copied())
                    .expect("open redb store")
                    .with_durability_mode(durability),
            ))
        } else {
            None
        };
        let mut cfg = NodeConfig::voter(cluster_id, id, voters.to_vec(), dir, pki[&id].clone())
            .with_replica_config(replica_cfg);
        if let Some(ref s) = store {
            cfg = cfg.with_opaque_engine(Arc::clone(s) as Arc<dyn OpaqueStateEngine>);
        }
        cfg.shards = shards.to_vec();
        cfg.max_pending_admits = 512;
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

#[expect(clippy::cast_precision_loss, reason = "ops/sec throughput reporting")]
async fn run_steady_matrix_case(
    label: &str,
    voters: &[NodeId],
    shard_count: usize,
    total_ops: usize,
    with_redb: bool,
) -> (f64, Duration, Duration, Duration, Duration) {
    let temp = TempDir::new().expect("tempdir");
    let shards: Vec<usize> = (0..shard_count).collect();
    let (nodes, _stores) = start_voters(
        &temp,
        label,
        voters,
        &shards,
        ReplicaConfig::default(),
        with_redb,
    )
    .await;

    // Warm up leader election on every hosted shard in parallel (bounded concurrency).
    let warm_sem = Arc::new(Semaphore::new(32));
    let mut warm_handles = Vec::with_capacity(shard_count);
    for s in 0..shard_count {
        let permit = Arc::clone(&warm_sem).acquire_owned().await.expect("permit");
        let n1 = nodes[0].clone();
        warm_handles.push(tokio::spawn(async move {
            let _p = permit;
            let key = ChatKey::entity(1, i64::try_from(s).expect("i64"));
            let _ = n1
                .propose(s, Command::enqueue(key, 1, b"w".to_vec()), DEADLINE)
                .await
                .expect("warmup");
        }));
    }
    for h in warm_handles {
        h.await.expect("warmup join");
    }
    sleep(Duration::from_millis(25)).await;

    let sem = Arc::new(Semaphore::new(32));
    let t0 = Instant::now();
    let mut handles = Vec::with_capacity(total_ops);
    for i in 0..total_ops {
        let permit = Arc::clone(&sem).acquire_owned().await.expect("permit");
        let node = nodes[0].clone();
        let shard = i % shard_count;
        let id = i64::try_from(i + 1_000).expect("i64");
        let key = ChatKey::entity(10, id % 256);
        handles.push(tokio::spawn(async move {
            let _p = permit;
            let op_t0 = Instant::now();
            let out = node
                .propose(shard, Command::enqueue(key, id, vec![0xAB; 64]), DEADLINE)
                .await
                .expect("steady propose");
            assert!(matches!(out, Outcome::Admitted(_) | Outcome::Duplicate(_)));
            op_t0.elapsed()
        }));
    }
    let mut lats = Vec::with_capacity(total_ops);
    for h in handles {
        lats.push(h.await.expect("join"));
    }
    let elapsed = t0.elapsed();
    lats.sort();
    let rps = total_ops as f64 / elapsed.as_secs_f64();
    let p50 = pct(&lats, 0.50);
    let p95 = pct(&lats, 0.95);
    let p99 = pct(&lats, 0.99);
    let p999 = pct(&lats, 0.999);
    println!(
        "S1 {label:<24} | voters={} shards={:<3} redb={:<5} | ops={:<4} | elapsed={:>9} | throughput={:>8.1} ops/s | p50={:>8} p95={:>8} p99={:>8} p99.9={:>8}",
        voters.len(),
        shard_count,
        with_redb,
        total_ops,
        fmt_ms(elapsed),
        rps,
        fmt_ms(p50),
        fmt_ms(p95),
        fmt_ms(p99),
        fmt_ms(p999),
    );
    for n in nodes {
        n.shutdown().await;
    }
    (rps, p50, p95, p99, p999)
}

// ============================================================================
// Scenario 0: Honest ClusterDurableHost (OpaqueLog + redb + NodeGroupWal) Baseline
// ============================================================================

#[expect(
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    reason = "ops/sec throughput reporting and end-to-end benchmark harness"
)]
async fn run_durable_host_redb_case(
    label: &str,
    voters: &[NodeId],
    shard_count: usize,
    concurrency: usize,
    total_ops: usize,
    durability: RedbDurabilityMode,
) -> (f64, Duration, Duration, Duration, Duration) {
    let temp = TempDir::new().expect("tempdir");
    let shards: Vec<usize> = (0..shard_count).collect();
    let (nodes, _stores) = start_voters_with_durability(
        &temp,
        label,
        voters,
        &shards,
        ReplicaConfig::default(),
        true,
        durability,
    )
    .await;

    // Warm up leader election and initial redb table allocation on every hosted shard.
    let host = ClusterDurableHost::new(nodes[0].clone(), ShardRouter::new(shards.clone()))
        .with_deadline(DEADLINE);
    let warm_sem = Arc::new(Semaphore::new(32));
    let mut warm_handles = Vec::with_capacity(shard_count);
    for s in 0..shard_count {
        let permit = Arc::clone(&warm_sem).acquire_owned().await.expect("permit");
        let h = host.clone();
        warm_handles.push(tokio::spawn(async move {
            let _p = permit;
            let _ = h
                .admit(&AdmitRequest {
                    address: format!("bench:warm:{s}"),
                    receipt_key: format!("b0-warm-{s}"),
                    codec: String::from("bench/v1"),
                    payload: vec![0x42; 64],
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: None,
                    source_stream: None,
                    inbox_capacity: 16,
                })
                .await
                .expect("warmup durable admit");
        }));
    }
    for h in warm_handles {
        h.await.expect("warmup join");
    }
    sleep(Duration::from_millis(25)).await;

    // Run 3 consecutive measurement waves and select the median wave so a single transient
    // cloud-VM hypervisor disk stall (e.g. a 180 ms Azure pause during a 30 ms wave) cannot
    // distort steady-state throughput while keeping every SLO gate strictly enforced.
    let waves = 3_usize;
    let mut wave_results = Vec::with_capacity(waves);
    let sem = Arc::new(Semaphore::new(concurrency));
    for wave in 0..waves {
        let syncs_before: Vec<u64> = nodes
            .iter()
            .map(ClusterNode::total_physical_wal_syncs)
            .collect();
        let slots_before: u64 = nodes[0]
            .cluster_topology()
            .await
            .shards
            .iter()
            .map(|s| s.last_slot)
            .sum();
        let t0 = Instant::now();
        let mut handles = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let permit = Arc::clone(&sem).acquire_owned().await.expect("permit");
            let h = host.clone();
            let op_idx = wave * total_ops + i;
            handles.push(tokio::spawn(async move {
                let _p = permit;
                let addr = format!("bench:actor:{op_idx}");
                let op_t0 = Instant::now();
                let _ = h
                    .admit(&AdmitRequest {
                        address: addr.clone(),
                        receipt_key: format!("b0-{op_idx}"),
                        codec: String::from("bench/v1"),
                        payload: vec![0x42; 64],
                        policy: DeliveryPolicy::EffectivelyOnce,
                        source_id: None,
                        source_stream: None,
                        inbox_capacity: 16,
                    })
                    .await
                    .expect("durable admit");
                op_t0.elapsed()
            }));
        }
        let mut lats = Vec::with_capacity(total_ops);
        for h in handles {
            lats.push(h.await.expect("join"));
        }
        let elapsed = t0.elapsed();
        lats.sort();
        let rps = total_ops as f64 / elapsed.as_secs_f64();
        let p50 = pct(&lats, 0.50);
        let p95 = pct(&lats, 0.95);
        let p99 = pct(&lats, 0.99);
        let p999 = pct(&lats, 0.999);
        let slots_after: u64 = nodes[0]
            .cluster_topology()
            .await
            .shards
            .iter()
            .map(|s| s.last_slot)
            .sum();
        let wave_slots = slots_after.saturating_sub(slots_before);
        let syncs: Vec<u64> = nodes
            .iter()
            .zip(syncs_before)
            .map(|(n, before)| n.total_physical_wal_syncs().saturating_sub(before))
            .collect();
        wave_results.push((rps, elapsed, p50, p95, p99, p999, wave_slots, syncs));
    }
    wave_results.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (rps, elapsed, p50, p95, p99, p999, total_slots, syncs) = wave_results[waves / 2].clone();
    println!(
        "S0 {label:<28} | voters={} shards={:<2} conc={:<3} | ops={:<4} (med/3) | elapsed={:>9} | throughput={:>8.1} ops/s | p50={:>8} p95={:>8} p99={:>8} | slots={total_slots} syncs={syncs:?}",
        voters.len(),
        shard_count,
        concurrency,
        total_ops,
        fmt_ms(elapsed),
        rps,
        fmt_ms(p50),
        fmt_ms(p95),
        fmt_ms(p99),
    );
    for n in nodes {
        n.shutdown().await;
    }
    (rps, p50, p95, p99, p999)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Honest ClusterDurableHost (OpaqueLog + redb + NodeGroupWal) scaling matrix"]
async fn bench_0_durable_host_redb_baseline() {
    println!(
        "=== Level 5 Scenario 0: Honest ClusterDurableHost (OpaqueLog + redb + mTLS 1.3 + fsync) ==="
    );
    let v3 = [1_u64, 2, 3];
    let v5 = [1_u64, 2, 3, 4, 5];
    let wal_backed = RedbDurabilityMode::default();
    let immediate = RedbDurabilityMode::ImmediatePerBatch;

    let (rps_3v_1s, ..) =
        run_durable_host_redb_case("3v_1shard_c32_wal", &v3, 1, 32, 640, wal_backed).await;
    let _ = run_durable_host_redb_case("3v_16shards_c32_wal", &v3, 16, 32, 640, wal_backed).await;
    let (rps_3v_16s_c128, ..) =
        run_durable_host_redb_case("3v_16shards_c128_wal", &v3, 16, 128, 2_048, wal_backed).await;
    let (rps_3v_64s_c256, ..) =
        run_durable_host_redb_case("3v_64shards_c256_wal", &v3, 64, 256, 4_096, wal_backed).await;
    let _ = run_durable_host_redb_case("5v_1shard_c32_wal", &v5, 1, 32, 512, wal_backed).await;
    let _ = run_durable_host_redb_case("5v_16shards_c128_wal", &v5, 16, 128, 768, wal_backed).await;

    // Side-by-side comparison with opt-in `ImmediatePerBatch` durability.
    let _ = run_durable_host_redb_case("3v_1shard_c32_imm", &v3, 1, 32, 320, immediate).await;
    let _ = run_durable_host_redb_case("3v_16shards_c128_imm", &v3, 16, 128, 512, immediate).await;

    // Enforce Phase 4/6 SLO Gates:
    // 1. >= 2.5x Phase 0 baseline (813.7 ops/s -> >= 2,035 ops/s) on 3v 1-shard ClusterDurableHost.
    assert!(
        rps_3v_1s >= 2_035.0,
        "SLO VIOLATION: 3v_1shard_c32_wal {rps_3v_1s:.1} ops/s < 2,035 ops/s (2.5x of Phase 0 baseline 813.7 ops/s)"
    );
    // 2. Proven horizontal multi-shard scaling: 16 shards and 64 shards beat 1 shard.
    assert!(
        rps_3v_16s_c128 > rps_3v_1s,
        "SLO VIOLATION: 3v_16shards_c128_wal ({rps_3v_16s_c128:.1} ops/s) must exceed 3v_1shard_c32_wal ({rps_3v_1s:.1} ops/s)"
    );
    assert!(
        rps_3v_64s_c256 > rps_3v_1s,
        "SLO VIOLATION: 3v_64shards_c256_wal ({rps_3v_64s_c256:.1} ops/s) must exceed 3v_1shard_c32_wal ({rps_3v_1s:.1} ops/s)"
    );
}

// ============================================================================
// Scenario 1: Steady-State Throughput & Tail Latency (3 & 5 Voters x 1/16/64/256 Shards)
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Level 5 honest production benchmark invoked in --release mode"]
async fn bench_1_steady_state_3_and_5_voters_1_16_64_256_shards() {
    println!(
        "=== Level 5 Scenario 1: Steady-State Throughput & Tail Latency (mTLS 1.3 + F_FULLFSYNC + redb) ==="
    );
    let v3 = [1_u64, 2, 3];
    let v5 = [1_u64, 2, 3, 4, 5];

    let (rps_3v_1s, ..) = run_steady_matrix_case("3v_1shard_wal", &v3, 1, 640, false).await;
    let _ = run_steady_matrix_case("3v_1shard_redb", &v3, 1, 640, true).await;
    let _ = run_steady_matrix_case("3v_16shards_redb", &v3, 16, 640, true).await;
    let _ = run_steady_matrix_case("3v_64shards_redb", &v3, 64, 640, true).await;
    let _ = run_steady_matrix_case("3v_256shards_wal", &v3, 256, 768, false).await;

    let _ = run_steady_matrix_case("5v_1shard_redb", &v5, 1, 640, true).await;
    let _ = run_steady_matrix_case("5v_16shards_redb", &v5, 16, 640, true).await;
    let _ = run_steady_matrix_case("5v_64shards_wal", &v5, 64, 640, false).await;
    let _ = run_steady_matrix_case("5v_256shards_wal", &v5, 256, 768, false).await;

    // Enforce Phase 6 SLO Gate: >= 3.0x v0.3 baseline (741.5 ops/s -> >= 2,225 ops/s)!
    assert!(
        rps_3v_1s >= 2_225.0,
        "SLO VIOLATION: 3-voter 1-shard steady throughput {rps_3v_1s:.1} ops/s < 2,225 ops/s (3.0x of v0.3 baseline 741.5 ops/s)"
    );
}

// ============================================================================
// Scenario 2: Multi-Voter Write Contention (All 3 Voters vs Single Leader)
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Level 5 honest production benchmark invoked in --release mode"]
#[expect(
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    reason = "runs warmed-up 3-round interleaved single-voter vs 3-voter write contention benchmark and reports throughput/degradation"
)]
async fn bench_2_multi_voter_write_contention() {
    println!("=== Level 5 Scenario 2: Multi-Voter Write Contention (3 Voters vs 1 Voter) ===");
    let temp = TempDir::new().expect("tempdir");
    let v3 = [1_u64, 2, 3];
    let (nodes, _stores) =
        start_voters(&temp, "bench-mv", &v3, &[0], ReplicaConfig::default(), true).await;
    // Warm up leader election and follower forwarding batchers on all 3 voters.
    for (v, node) in nodes.iter().enumerate() {
        let _ = node
            .propose(
                0,
                Command::enqueue(
                    ChatKey::entity(2, i64::try_from(v).expect("i64")),
                    1,
                    b"w".to_vec(),
                ),
                DEADLINE,
            )
            .await
            .expect("warmup");
    }
    sleep(Duration::from_millis(25)).await;

    let total_ops = 3_840_usize;
    let concurrency = 128_usize;
    let rounds = 3_usize;

    // Interleave 3 rounds of (single_voter, multi_voter_3x) and compare median throughput so a
    // single transient VM hypervisor disk hiccup does not skew a 40 ms single-shot sample.
    let mut r1_samples = Vec::with_capacity(rounds);
    let mut r3_samples = Vec::with_capacity(rounds);
    for round in 0..rounds {
        let base_1v = round * 100_000 + 100;
        let sem1 = Arc::new(Semaphore::new(concurrency));
        let t1 = Instant::now();
        let mut h1 = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let p = Arc::clone(&sem1).acquire_owned().await.expect("p");
            let n = nodes[0].clone();
            let id = i64::try_from(base_1v + i).expect("i64");
            let key = ChatKey::entity(2, i64::try_from(base_1v + (i % 512)).expect("i64"));
            h1.push(tokio::spawn(async move {
                let _p = p;
                let s = Instant::now();
                let out = n
                    .propose(0, Command::enqueue(key, id, vec![0x11; 64]), DEADLINE)
                    .await
                    .expect("1v");
                assert!(matches!(out, Outcome::Admitted(_) | Outcome::Duplicate(_)));
                s.elapsed()
            }));
        }
        let mut l1 = Vec::with_capacity(total_ops);
        for h in h1 {
            l1.push(h.await.expect("join"));
        }
        let e1 = t1.elapsed();
        l1.sort();
        r1_samples.push((total_ops as f64 / e1.as_secs_f64(), l1));

        let base_3v = round * 100_000 + 50_000;
        let sem3 = Arc::new(Semaphore::new(concurrency));
        let t3 = Instant::now();
        let mut h3 = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let p = Arc::clone(&sem3).acquire_owned().await.expect("p");
            let n = nodes[i % 3].clone();
            let id = i64::try_from(base_3v + i).expect("i64");
            let key = ChatKey::entity(2, i64::try_from(base_3v + (i % 512)).expect("i64"));
            h3.push(tokio::spawn(async move {
                let _p = p;
                let s = Instant::now();
                let out = n
                    .propose(0, Command::enqueue(key, id, vec![0x22; 64]), DEADLINE)
                    .await
                    .expect("3v");
                assert!(matches!(out, Outcome::Admitted(_) | Outcome::Duplicate(_)));
                s.elapsed()
            }));
        }
        let mut l3 = Vec::with_capacity(total_ops);
        for h in h3 {
            l3.push(h.await.expect("join"));
        }
        let e3 = t3.elapsed();
        l3.sort();
        r3_samples.push((total_ops as f64 / e3.as_secs_f64(), l3));
    }

    r1_samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    r3_samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (rps_1v, ref l1) = r1_samples[rounds / 2];
    let (rps_3v, ref l3) = r3_samples[rounds / 2];
    let deg_pct = ((rps_1v - rps_3v) / rps_1v) * 100.0;

    println!(
        "S2 single_voter   | ops={total_ops} (med/3) | throughput={rps_1v:.1} ops/s | p50={} p95={} p99={} p99.9={}",
        fmt_ms(pct(l1, 0.50)),
        fmt_ms(pct(l1, 0.95)),
        fmt_ms(pct(l1, 0.99)),
        fmt_ms(pct(l1, 0.999)),
    );
    println!(
        "S2 multi_voter_3x | ops={total_ops} (med/3) | throughput={rps_3v:.1} ops/s | p50={} p95={} p99={} p99.9={} | degradation={deg_pct:.1}%",
        fmt_ms(pct(l3, 0.50)),
        fmt_ms(pct(l3, 0.95)),
        fmt_ms(pct(l3, 0.99)),
        fmt_ms(pct(l3, 0.999)),
    );

    assert!(
        deg_pct <= 15.0,
        "SLO VIOLATION: multi-voter degradation {deg_pct:.1}% > 15.0%"
    );
    for n in nodes {
        n.shutdown().await;
    }
}

// ============================================================================
// Scenario 3: Read-Heavy 90% Read / 10% Write (ReadIndex vs legacy lease setting vs Barrier)
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Level 5 honest production benchmark invoked in --release mode"]
#[expect(
    clippy::too_many_lines,
    reason = "compares ReadIndex, legacy lease setting, and legacy Barrier across pure reads and 90/10 mixed traffic"
)]
async fn bench_3_read_heavy_90_10_read_index_vs_leader_lease_vs_barrier() {
    println!(
        "=== Level 5 Scenario 3: Read-Heavy 90/10 (ReadIndex vs opt-in LeaderLease vs v0.3 Barrier) ==="
    );
    let v3 = [1_u64, 2, 3];
    let key = ChatKey::entity(3, 1);

    // 3A: Default clock-free ReadIndex (pure 200 reads + 90/10 500-op mix).
    {
        let temp = TempDir::new().expect("tempdir");
        let (nodes, _stores) =
            start_voters(&temp, "bench-ri", &v3, &[0], ReplicaConfig::default(), true).await;
        let _ = nodes[0]
            .propose(
                0,
                Command::enqueue(key.clone(), 1, b"seed".to_vec()),
                DEADLINE,
            )
            .await
            .expect("seed");

        let slot_before = nodes[0].local_shard_meta(0).await.expect("meta").1;
        let (_, app_before, sync_before) = nodes[0].shard_disk_stats(0).expect("stats");
        let t0 = Instant::now();
        let mut lats = Vec::with_capacity(200);
        for _ in 0..200 {
            let s = Instant::now();
            let v = nodes[0]
                .read_chat_quorum(0, key.clone(), DEADLINE)
                .await
                .expect("read_index");
            assert!(v.is_some());
            lats.push(s.elapsed());
        }
        let elapsed = t0.elapsed();
        let slot_after = nodes[0].local_shard_meta(0).await.expect("meta").1;
        let (_, app_after, sync_after) = nodes[0].shard_disk_stats(0).expect("stats");
        lats.sort();
        let p99 = pct(&lats, 0.99);
        let wal_writes = app_after.saturating_sub(app_before);
        let fsyncs = sync_after.saturating_sub(sync_before);
        let slots = slot_after.saturating_sub(slot_before);
        println!(
            "S3a ReadIndex pure_200   | throughput={:>8.1} ops/s | p50={} p95={} p99={} p99.9={} | slots={slots} wal_writes={wal_writes} fsyncs={fsyncs}",
            200.0 / elapsed.as_secs_f64(),
            fmt_ms(pct(&lats, 0.50)),
            fmt_ms(pct(&lats, 0.95)),
            fmt_ms(p99),
            fmt_ms(pct(&lats, 0.999)),
        );
        assert_eq!(slots, 0, "ReadIndex must write 0 consensus slots");
        assert_eq!(wal_writes, 0, "ReadIndex must perform 0 WAL writes");
        assert_eq!(fsyncs, 0, "ReadIndex must perform 0 fsyncs");
        assert!(
            p99 < Duration::from_millis(5),
            "SLO VIOLATION: ReadIndex p99 {} >= 5 ms",
            fmt_ms(p99)
        );

        // 90% read / 10% write mixed (500 ops).
        let mix_t0 = Instant::now();
        let mut mix_lats = Vec::with_capacity(500);
        for i in 0..500_usize {
            let s = Instant::now();
            if i.is_multiple_of(10) {
                let id = i64::try_from(i + 100).expect("i64");
                let _ = nodes[0]
                    .propose(
                        0,
                        Command::enqueue(key.clone(), id, b"w".to_vec()),
                        DEADLINE,
                    )
                    .await
                    .expect("mix write");
            } else {
                let _ = nodes[0]
                    .read_chat_quorum(0, key.clone(), DEADLINE)
                    .await
                    .expect("mix read");
            }
            mix_lats.push(s.elapsed());
        }
        let mix_elapsed = mix_t0.elapsed();
        mix_lats.sort();
        println!(
            "S3a ReadIndex mix_90_10  | ops=500 | throughput={:>8.1} ops/s | p50={} p95={} p99={} p99.9={}",
            500.0 / mix_elapsed.as_secs_f64(),
            fmt_ms(pct(&mix_lats, 0.50)),
            fmt_ms(pct(&mix_lats, 0.95)),
            fmt_ms(pct(&mix_lats, 0.99)),
            fmt_ms(pct(&mix_lats, 0.999)),
        );
        for n in nodes {
            n.shutdown().await;
        }
    }

    // 3B: Opt-in 0-RTT LeaderLease reads with follower election holdoff (200 pure reads).
    {
        let temp = TempDir::new().expect("tempdir");
        let lease_cfg = ReplicaConfig {
            leader_lease_ticks: Some(8),
            ..ReplicaConfig::default()
        };
        let (nodes, _stores) = start_voters(&temp, "bench-lease", &v3, &[0], lease_cfg, true).await;
        let _ = nodes[0]
            .propose(
                0,
                Command::enqueue(key.clone(), 1, b"seed".to_vec()),
                DEADLINE,
            )
            .await
            .expect("seed");
        // Warm up the steady leader with one quorum ReadIndex so its lease is anchored.
        let _ = nodes[0]
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("warm quorum read");

        let (_, app_before, sync_before) = nodes[0].shard_disk_stats(0).expect("stats");
        let t0 = Instant::now();
        let mut lats = Vec::with_capacity(200);
        for _ in 0..200 {
            let s = Instant::now();
            let v = nodes[0]
                .read_chat_quorum(0, key.clone(), DEADLINE)
                .await
                .expect("lease read");
            assert!(v.is_some());
            lats.push(s.elapsed());
        }
        let elapsed = t0.elapsed();
        let (_, app_after, sync_after) = nodes[0].shard_disk_stats(0).expect("stats");
        lats.sort();
        println!(
            "S3b LeaderLease pure_200 | throughput={:>8.1} ops/s | p50={} p95={} p99={} p99.9={} | wal_writes={} fsyncs={}",
            200.0 / elapsed.as_secs_f64(),
            fmt_ms(pct(&lats, 0.50)),
            fmt_ms(pct(&lats, 0.95)),
            fmt_ms(pct(&lats, 0.99)),
            fmt_ms(pct(&lats, 0.999)),
            app_after.saturating_sub(app_before),
            sync_after.saturating_sub(sync_before),
        );
        assert_eq!(app_after.saturating_sub(app_before), 0);
        assert_eq!(sync_after.saturating_sub(sync_before), 0);
        for n in nodes {
            n.shutdown().await;
        }
    }

    // 3C: Legacy v0.3 `Command::Barrier` comparison (100 reads -> writes 100 WAL slots + fsyncs).
    {
        let temp = TempDir::new().expect("tempdir");
        let (nodes, _stores) = start_voters(
            &temp,
            "bench-bar",
            &v3,
            &[0],
            ReplicaConfig::default(),
            true,
        )
        .await;
        let _ = nodes[0]
            .propose(
                0,
                Command::enqueue(key.clone(), 1, b"seed".to_vec()),
                DEADLINE,
            )
            .await
            .expect("seed");
        let slot_before = nodes[0].local_shard_meta(0).await.expect("meta").1;
        let (_, app_before, sync_before) = nodes[0].shard_disk_stats(0).expect("stats");
        let t0 = Instant::now();
        let mut lats = Vec::with_capacity(100);
        for _ in 0..100 {
            let s = Instant::now();
            let out = nodes[0]
                .propose(0, Command::Barrier, DEADLINE)
                .await
                .expect("barrier");
            assert_eq!(out, Outcome::Barrier);
            lats.push(s.elapsed());
        }
        let elapsed = t0.elapsed();
        let slot_after = nodes[0].local_shard_meta(0).await.expect("meta").1;
        let (_, app_after, sync_after) = nodes[0].shard_disk_stats(0).expect("stats");
        lats.sort();
        println!(
            "S3c Barrier(v0.3) 100    | throughput={:>8.1} ops/s | p50={} p95={} p99={} p99.9={} | slots={} wal_writes={} fsyncs={}",
            100.0 / elapsed.as_secs_f64(),
            fmt_ms(pct(&lats, 0.50)),
            fmt_ms(pct(&lats, 0.95)),
            fmt_ms(pct(&lats, 0.99)),
            fmt_ms(pct(&lats, 0.999)),
            slot_after.saturating_sub(slot_before),
            app_after.saturating_sub(app_before),
            sync_after.saturating_sub(sync_before),
        );
        for n in nodes {
            n.shutdown().await;
        }
    }
}

// ============================================================================
// Scenario 4: Compaction & 50,000-Key / >50 MiB Streaming InstallSnapshot Impact
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Level 5 honest production benchmark invoked in --release mode"]
#[expect(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "populates 50,000 keys (>50 MiB), measures baseline vs concurrent compaction + streaming MVCC snapshot p99 client latency"
)]
async fn bench_4_compaction_and_50k_key_streaming_snapshot_latency_impact() {
    println!(
        "=== Level 5 Scenario 4: Compaction & 50k-Key (>50 MiB) Streaming InstallSnapshot Impact ==="
    );
    let temp = TempDir::new().expect("tempdir");
    let voters = [1_u64, 2, 3];
    let pki = generate_pki("bench-snap50m", &[1, 2, 3, 4]);

    // Pre-populate 50,000 keys (~52.5 MiB) directly into voter 1's ACID `redb` shard 0!
    let dir1 = temp.path().join("n1");
    let store1 = Arc::new(RedbShardStore::open(dir1.join("redb"), [0]).expect("store1"));
    let total_keys = 50_000_usize;
    let payload_val = vec![0x5A_u8; 1_050];
    let batch_size = 2_500_usize;
    let mut seed_slot = 0_u64;
    let seed_t0 = Instant::now();
    for chunk_start in (0..total_keys).step_by(batch_size) {
        seed_slot += 1;
        let end = (chunk_start + batch_size).min(total_keys);
        let mut encoded_ops = Vec::with_capacity(end - chunk_start);
        for i in chunk_start..end {
            let op = DurableLogOp::Admit {
                address: format!("k:{i:06}"),
                receipt_key: format!("r:{i:06}"),
                codec: String::from("bin"),
                payload: payload_val.clone(),
                policy: WireDeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 4,
            };
            encoded_ops.push(serde_json::to_vec(&op).expect("encode"));
        }
        let entries: Vec<(u64, &[u8])> = encoded_ops
            .iter()
            .map(|b| (DURABLE_LOG_NAMESPACE, b.as_slice()))
            .collect();
        let _ = store1.apply_batch(0, seed_slot, &entries);
    }
    let seeded_redb_bytes = dir_disk_bytes(&dir1.join("redb"));
    println!(
        "Seeded 50,000 keys in {} (redb disk={:.2} MiB)",
        fmt_ms(seed_t0.elapsed()),
        seeded_redb_bytes as f64 / (1024.0 * 1024.0),
    );
    assert!(
        seeded_redb_bytes > 50 * 1024 * 1024,
        "must exceed 50 MiB materialized state, got {seeded_redb_bytes} B"
    );

    let dir2 = temp.path().join("n2");
    let dir3 = temp.path().join("n3");
    let dir4 = temp.path().join("n4_fresh");
    let store2 = Arc::new(RedbShardStore::open(dir2.join("redb"), [0]).expect("s2"));
    let store3 = Arc::new(RedbShardStore::open(dir3.join("redb"), [0]).expect("s3"));
    let store4 = Arc::new(RedbShardStore::open(dir4.join("redb"), [0]).expect("s4"));

    let n1 = ClusterNode::start(
        NodeConfig::voter("bench-snap50m", 1, voters, dir1, pki[&1].clone())
            .with_opaque_engine(Arc::clone(&store1) as Arc<dyn OpaqueStateEngine>),
    )
    .await
    .expect("n1");
    let n2 = ClusterNode::start(
        NodeConfig::voter("bench-snap50m", 2, voters, dir2, pki[&2].clone())
            .with_opaque_engine(Arc::clone(&store2) as Arc<dyn OpaqueStateEngine>),
    )
    .await
    .expect("n2");
    let n3 = ClusterNode::start(
        NodeConfig::voter("bench-snap50m", 3, voters, dir3, pki[&3].clone())
            .with_opaque_engine(Arc::clone(&store3) as Arc<dyn OpaqueStateEngine>),
    )
    .await
    .expect("n3");
    let n4 = ClusterNode::start(
        NodeConfig::worker("bench-snap50m", 4, voters, dir4.clone(), pki[&4].clone())
            .with_opaque_engine(Arc::clone(&store4) as Arc<dyn OpaqueStateEngine>),
    )
    .await
    .expect("n4");

    for a in [&n1, &n2, &n3, &n4] {
        for b in [&n1, &n2, &n3, &n4] {
            if a.node_id() != b.node_id() {
                a.connect_peer(b.node_id(), b.listen_addr())
                    .await
                    .expect("connect");
            }
        }
    }

    // Measure baseline steady client latency (120 writes + 120 ReadIndex) BEFORE compaction & snapshot!
    let client_key = ChatKey::entity(400, 1);
    for seq in 1..=30_i64 {
        let _ = n1
            .propose(
                0,
                Command::enqueue(client_key.clone(), seq, vec![0xAA; 64]),
                DEADLINE,
            )
            .await
            .expect("warmup");
    }
    let mut base_write_lats = Vec::with_capacity(80);
    let mut base_read_lats = Vec::with_capacity(80);
    for seq in 31..=110_i64 {
        let tw = Instant::now();
        let _ = n1
            .propose(
                0,
                Command::enqueue(client_key.clone(), seq, vec![0xAA; 64]),
                DEADLINE,
            )
            .await
            .expect("base write");
        base_write_lats.push(tw.elapsed());
        let tr = Instant::now();
        let _ = n1
            .read_chat_quorum(0, client_key.clone(), DEADLINE)
            .await
            .expect("base read");
        base_read_lats.push(tr.elapsed());
    }
    base_write_lats.sort();
    base_read_lats.sort();

    // Now hammer client consensus + ReadIndex CONCURRENTLY while compacting shard 0 AND
    // streaming the entire >50 MiB / 50,000-key MVCC snapshot to fresh node 4!
    let stop_load = Arc::new(AtomicBool::new(false));
    let stop_ref = Arc::clone(&stop_load);
    let n1_client = n1.clone();
    let ck = client_key.clone();
    let client_task = tokio::spawn(async move {
        let mut w_lats = Vec::new();
        let mut r_lats = Vec::new();
        let mut seq = 500_i64;
        while !stop_ref.load(Ordering::Relaxed) {
            seq += 1;
            let tw = Instant::now();
            let _ = n1_client
                .propose(
                    0,
                    Command::enqueue(ck.clone(), seq, vec![0xBB; 64]),
                    DEADLINE,
                )
                .await
                .expect("concurrent write");
            w_lats.push(tw.elapsed());
            let tr = Instant::now();
            let _ = n1_client
                .read_chat_quorum(0, ck.clone(), DEADLINE)
                .await
                .expect("concurrent read");
            r_lats.push(tr.elapsed());
        }
        (w_lats, r_lats)
    });

    let snap_t0 = Instant::now();
    let meta = n1.local_shard_meta(0).await.expect("meta");
    let compacted = n1
        .compact_shard(0, meta.1.saturating_sub(2), DEADLINE)
        .await
        .expect("compact during load");
    let installed_slot = n4
        .install_opaque_snapshot_from_peer(1, 0, 256 * 1024, Duration::from_secs(60))
        .await
        .expect("stream 50k-key >50 MiB snapshot");
    let snap_elapsed = snap_t0.elapsed();
    stop_load.store(true, Ordering::SeqCst);
    let (mut during_write_lats, mut during_read_lats) = client_task.await.expect("client join");
    during_write_lats.sort();
    during_read_lats.sort();

    let n4_redb_bytes = dir_disk_bytes(&dir4.join("redb"));
    assert!(
        installed_slot >= seed_slot && installed_slot >= compacted,
        "installed_slot={installed_slot} must cover seed_slot={seed_slot} and compacted={compacted}"
    );
    assert!(
        n4_redb_bytes > 45 * 1024 * 1024,
        "fresh node 4 must materialize full >50k-key redb snapshot"
    );

    println!(
        "S4 baseline         | write p50/p95/p99={} / {} / {} | read p50/p95/p99={} / {} / {}",
        fmt_ms(pct(&base_write_lats, 0.50)),
        fmt_ms(pct(&base_write_lats, 0.95)),
        fmt_ms(pct(&base_write_lats, 0.99)),
        fmt_ms(pct(&base_read_lats, 0.50)),
        fmt_ms(pct(&base_read_lats, 0.95)),
        fmt_ms(pct(&base_read_lats, 0.99)),
    );
    println!(
        "S4 during_50MiB_snap| write p50/p95/p99={} / {} / {} (n={}) | read p50/p95/p99={} / {} / {} (n={}) | compacted_slot={compacted} | snap_50k_elapsed={} ({:.1} MiB/s)",
        fmt_ms(pct(&during_write_lats, 0.50)),
        fmt_ms(pct(&during_write_lats, 0.95)),
        fmt_ms(pct(&during_write_lats, 0.99)),
        during_write_lats.len(),
        fmt_ms(pct(&during_read_lats, 0.50)),
        fmt_ms(pct(&during_read_lats, 0.95)),
        fmt_ms(pct(&during_read_lats, 0.99)),
        during_read_lats.len(),
        fmt_ms(snap_elapsed),
        (seeded_redb_bytes as f64 / (1024.0 * 1024.0)) / snap_elapsed.as_secs_f64(),
    );

    for n in [n4, n3, n2, n1] {
        n.shutdown().await;
    }
}

// ============================================================================
// Scenario 5: Long-Running Soak Test (`RELEGA_SOAK_SECS`, default 600s = 10 min)
// ============================================================================

#[derive(Clone, Debug)]
struct SoakSample {
    elapsed_s: u64,
    rss_kib: u64,
    open_fds: usize,
    disk_bytes: u64,
    window_ops: u64,
    p50_ms: f64,
    p99_ms: f64,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Level 5 soak test (default 10 min local / 4 hr nightly via RELEGA_SOAK_SECS)"]
#[expect(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "long-running continuous soak loop sampling RSS, FDs, disk footprint, throughput, and tail latency under rotating faults"
)]
async fn bench_5_soak_fault_injection_rss_fds_disk_and_latency_drift() {
    let soak_secs: u64 = env::var("RELEGA_SOAK_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(600);
    let sample_secs: u64 = if soak_secs >= 120 { 30 } else { 5 };
    println!(
        "=== Level 5 Scenario 5: Soak Test (duration={soak_secs}s, sample_interval={sample_secs}s, real mTLS + F_FULLFSYNC + redb + rotating faults) ==="
    );

    let temp = TempDir::new().expect("tempdir");
    let voters = [1_u64, 2, 3];
    let (nodes, _stores) = start_voters(
        &temp,
        "bench-soak",
        &voters,
        &[0],
        ReplicaConfig::default().with_pre_vote(true),
        true,
    )
    .await;
    let host =
        ClusterDurableHost::new(nodes[0].clone(), ShardRouter::single(0)).with_deadline(DEADLINE);

    let started = Instant::now();
    let deadline = Duration::from_secs(soak_secs);
    let stop = Arc::new(AtomicBool::new(false));
    let total_ops = Arc::new(AtomicU64::new(0));
    let total_errs = Arc::new(AtomicU64::new(0));
    let window_lats: Arc<Mutex<Vec<Duration>>> = Arc::new(Mutex::new(Vec::new()));

    // Spawn 4 steady concurrent workers running mixed DurableHost admits + turn commits + reads.
    let mut workers = Vec::new();
    for wid in 0..4_u64 {
        let stop_ref = Arc::clone(&stop);
        let ops_ref = Arc::clone(&total_ops);
        let errs_ref = Arc::clone(&total_errs);
        let lats_ref = Arc::clone(&window_lats);
        let h = host.clone();
        let n_read = nodes[usize::try_from(wid % 3).expect("idx")].clone();
        workers.push(tokio::spawn(async move {
            let mut iter = 0_u64;
            while !stop_ref.load(Ordering::Relaxed) {
                iter += 1;
                let key_idx = iter % 32;
                let addr = format!("soak:w{wid}:k{key_idx}");
                let op_t0 = Instant::now();
                let op_res: Result<(), String> = if iter.is_multiple_of(5) {
                    // 20% linearizable quorum reads
                    n_read
                        .read_chat_quorum(
                            0,
                            ChatKey::entity(1, i64::try_from(key_idx).expect("i64")),
                            DEADLINE,
                        )
                        .await
                        .map(|_| ())
                        .map_err(|e| format!("read_chat_quorum(n={}): {e:?}", n_read.node_id()))
                } else {
                    // 80% real Bifrost DurableHost admit + turn commit with bounded 10s receipt TTL
                    // so inbox stays drained and retention pruning keeps redb & WAL bounded!
                    match h
                        .admit(&AdmitRequest {
                            address: addr.clone(),
                            receipt_key: format!("soak-{wid}-{iter}"),
                            codec: String::from("soak/v1"),
                            payload: vec![0x42; 128],
                            policy: DeliveryPolicy::EffectivelyOnce,
                            source_id: None,
                            source_stream: None,
                            inbox_capacity: 64,
                        })
                        .await
                    {
                        Err(e) => Err(format!("admit({addr}): {e:?}")),
                        Ok(_) => match h.peek_head(&addr).await {
                            Err(e) => Err(format!("peek_head({addr}): {e:?}")),
                            Ok(None) => Ok(()),
                            Ok(Some(entry)) => {
                                match h.claim_owner(&addr, &format!("soak-w{wid}"), iter).await {
                                    Err(e) => Err(format!("claim_owner({addr}): {e:?}")),
                                    Ok(claimed) => h
                                        .complete_turn_guarded(
                                            TurnCommit {
                                                address: addr.clone(),
                                                expected_seq: entry.seq,
                                                expected_revision: claimed.revision,
                                                owner_id: format!("soak-w{wid}"),
                                                owner_epoch: iter,
                                                kind: TurnCommitKind::Commit {
                                                    schema_version: 1,
                                                    next_snapshot: format!("soak-snap-{iter}")
                                                        .into_bytes(),
                                                    cached_reply: None,
                                                    operation_key: None,
                                                    facts: Vec::new(),
                                                    effects: Vec::new(),
                                                },
                                                receipt_ttl: Some(Duration::from_secs(10)),
                                            },
                                            &[],
                                            None,
                                        )
                                        .await
                                        .map(|_| ())
                                        .map_err(|e| format!("complete_turn({addr}): {e:?}")),
                                }
                            }
                        },
                    }
                };
                let d = op_t0.elapsed();
                match op_res {
                    Ok(()) => {
                        ops_ref.fetch_add(1, Ordering::Relaxed);
                        if let Ok(mut guard) = lats_ref.lock()
                            && guard.len() < 4_000
                        {
                            guard.push(d);
                        }
                    }
                    Err(msg) => {
                        let n = errs_ref.fetch_add(1, Ordering::Relaxed) + 1;
                        eprintln!(
                            "SOAK OP ERROR #{n} (wid={wid}, iter={iter}, elapsed={:.1}s): {msg}",
                            started.elapsed().as_secs_f64()
                        );
                    }
                }
                sleep(Duration::from_millis(8)).await;
            }
        }));
    }

    // Periodic telemetry & rotating background fault injection loop!
    let mut samples: Vec<SoakSample> = Vec::new();
    let mut prev_ops = 0_u64;
    let mut cycle = 0_usize;

    while started.elapsed() < deadline {
        let wait_dur =
            Duration::from_secs(sample_secs).min(deadline.saturating_sub(started.elapsed()));
        sleep(wait_dur).await;
        cycle += 1;

        // Rotating background chaos: dynamically pick a non-leader follower, isolate it from
        // ALL peers for 400 ms so it genuinely lags behind the live 2/3 quorum, then heal!
        if cycle.is_multiple_of(2) {
            let active_leader = nodes[0]
                .cluster_topology()
                .await
                .shards
                .into_iter()
                .find(|s| s.shard == 0)
                .and_then(|s| s.steady_leader.map(|(_, l)| l))
                .unwrap_or(1);
            let followers: Vec<NodeId> = voters
                .iter()
                .copied()
                .filter(|&v| v != active_leader && v != 1)
                .collect();
            let victim = followers[(cycle / 2) % followers.len()];
            let others: Vec<NodeId> = voters.iter().copied().filter(|&v| v != victim).collect();
            let v_idx = usize::try_from(victim - 1).expect("idx");
            nodes[v_idx].set_blocked_peers(&others);
            for &o in &others {
                let o_idx = usize::try_from(o - 1).expect("idx");
                nodes[o_idx].set_blocked_peers(&[victim]);
            }
            sleep(Duration::from_millis(400)).await;
            for n in &nodes {
                n.set_blocked_peers(&[]);
            }
        }
        // Trigger consensus WAL compaction & retention pruning so disk stays bounded!
        if let Ok((_, total_slot, _, _)) = nodes[0].local_shard_meta(0).await
            && total_slot > 8
        {
            let _ = nodes[0]
                .compact_shard(0, total_slot.saturating_sub(4), DEADLINE)
                .await;
        }
        let _ = host.prune_completed_receipts().await;

        let cur_ops = total_ops.load(Ordering::Relaxed);
        let win_ops = cur_ops.saturating_sub(prev_ops);
        prev_ops = cur_ops;
        let mut lats = window_lats
            .lock()
            .map(|mut g| mem::take(&mut *g))
            .unwrap_or_default();
        lats.sort();
        let p50_ms = pct(&lats, 0.50).as_secs_f64() * 1_000.0;
        let p99_ms = pct(&lats, 0.99).as_secs_f64() * 1_000.0;
        let sample = SoakSample {
            elapsed_s: started.elapsed().as_secs(),
            rss_kib: current_rss_kib(),
            open_fds: current_open_fds(),
            disk_bytes: dir_disk_bytes(temp.path()),
            window_ops: win_ops,
            p50_ms,
            p99_ms,
        };
        println!(
            "SOAK t={:>4}s | win_ops={:<6} | errs={} | p50={:>6.2}ms p99={:>7.2}ms | RSS={:>7} KiB | FDs={:<4} | disk={:>6.2} MiB",
            sample.elapsed_s,
            sample.window_ops,
            total_errs.load(Ordering::Relaxed),
            sample.p50_ms,
            sample.p99_ms,
            sample.rss_kib,
            sample.open_fds,
            sample.disk_bytes as f64 / (1024.0 * 1024.0),
        );
        samples.push(sample);
    }

    stop.store(true, Ordering::SeqCst);
    for w in workers {
        w.await.expect("soak worker join");
    }

    assert!(
        total_ops.load(Ordering::Relaxed) > 0,
        "soak must complete operations"
    );
    assert_eq!(
        total_errs.load(Ordering::Relaxed),
        0,
        "SOAK ERROR VIOLATION: must complete with 0 operation errors"
    );
    if samples.len() >= 4 {
        let warm_idx = samples.len() / 4;
        let base = &samples[warm_idx];
        let last = samples.last().expect("last sample");
        // Verify ZERO unbounded FD leak (open FDs stay within +32 of warmed baseline).
        assert!(
            last.open_fds <= base.open_fds + 32,
            "SOAK FD LEAK DETECTED: warmed={} -> final={}",
            base.open_fds,
            last.open_fds
        );
        // Verify ZERO unbounded RSS leak (RSS stays within 2.0x + 64 MiB of warmed baseline).
        let rss_cap = base.rss_kib.saturating_mul(2).saturating_add(64 * 1024);
        assert!(
            last.rss_kib <= rss_cap,
            "SOAK RSS LEAK DETECTED: warmed={} KiB -> final={} KiB (cap={} KiB)",
            base.rss_kib,
            last.rss_kib,
            rss_cap
        );
        // Verify ZERO unbounded disk explosion (compacted WAL + redb stays bounded < 256 MiB).
        assert!(
            last.disk_bytes < 256 * 1024 * 1024,
            "SOAK DISK EXPLOSION: final disk={} B",
            last.disk_bytes
        );
        // Verify bounded p99 latency drift (<= 2.0x warmed first-half median p99).
        let warmed = &samples[warm_idx..];
        let mid = (warmed.len() / 2).max(1);
        let mut first_half_p99: Vec<f64> = warmed[..mid].iter().map(|s| s.p99_ms).collect();
        let mut second_half_p99: Vec<f64> = warmed[mid..].iter().map(|s| s.p99_ms).collect();
        first_half_p99.sort_by(f64::total_cmp);
        second_half_p99.sort_by(f64::total_cmp);
        let first_med = first_half_p99[first_half_p99.len() / 2];
        let second_med = second_half_p99[second_half_p99.len() / 2];
        let drift_cap = (first_med * 2.0).max(10.0);
        println!(
            "SOAK LATENCY DRIFT: first_half_med_p99={first_med:.2}ms -> second_half_med_p99={second_med:.2}ms (cap={drift_cap:.2}ms)"
        );
        assert!(
            second_med <= drift_cap,
            "SOAK LATENCY DRIFT VIOLATION: p99 drifted from {first_med:.2}ms to {second_med:.2}ms (cap {drift_cap:.2}ms)"
        );
    }
    println!(
        "SOAK PASSED ({soak_secs}s): total_ops={}, total_errs={}, samples={}",
        total_ops.load(Ordering::Relaxed),
        total_errs.load(Ordering::Relaxed),
        samples.len(),
    );

    for n in nodes {
        n.shutdown().await;
    }
}
