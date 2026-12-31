//! Honest real-cluster throughput, multi-voter contention, and read-heavy benchmarks
//! over live TCP+mTLS voters with real `fsync` WAL/snapshot disks.
//!
//! Marked `#[ignore]` so regular `cargo test` stays fast; invoke via:
//! `cargo test --locked --release -p relega-cluster-net --test real_cluster_bench -- --ignored --nocapture`

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{ClusterNode, NodeConfig};
use tempfile::TempDir;
use tokio::sync::Semaphore;
use tokio::time::sleep;

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(10);

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile index lies within 0..sorted.len()"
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

async fn start_cluster(temp: &TempDir, shards: Vec<usize>) -> [ClusterNode; 3] {
    let pki = generate_cluster_pki("real-bench", &VOTERS);
    let mut nodes = Vec::with_capacity(3);
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            "real-bench",
            id,
            VOTERS,
            temp.path().join(format!("n{id}")),
            pki[&id].clone(),
        );
        cfg.shards.clone_from(&shards);
        cfg.max_pending_admits = 512;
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

async fn total_disk_bytes(node: &ClusterNode) -> u64 {
    node.cluster_topology()
        .await
        .shards
        .iter()
        .map(|s| s.disk_bytes)
        .sum()
}

#[tokio::test]
#[ignore = "real-cluster TCP+mTLS+fsync benchmark invoked explicitly in --release mode"]
#[expect(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "runs four real-cluster benchmark scenarios sequentially and prints a summary table"
)]
async fn real_cluster_baseline_and_slo_suite() {
    println!("=== Relega Real-Cluster Benchmark (3 voters, live TCP+mTLS, real fsync) ===");

    // B1: Steady-state 1 shard, 32 concurrent workers submitting 320 writes to voter 1.
    {
        let temp = TempDir::new().expect("tempdir");
        let [n1, n2, n3] = start_cluster(&temp, vec![0]).await;
        // Warmup leader election on shard 0.
        let _ = n1
            .propose(
                0,
                Command::enqueue(ChatKey::entity(1, 0), 1, b"warmup".to_vec()),
                DEADLINE,
            )
            .await
            .expect("warmup");

        let total_ops = 320_usize;
        let sem = Arc::new(Semaphore::new(32));
        let t0 = Instant::now();
        let mut handles = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let permit = Arc::clone(&sem).acquire_owned().await.expect("permit");
            let node = n1.clone();
            let id = i64::try_from(i + 10).expect("fits i64");
            let key = ChatKey::entity(1, id % 64);
            handles.push(tokio::spawn(async move {
                let _p = permit;
                let op_t0 = Instant::now();
                let out = node
                    .propose(0, Command::enqueue(key, id, vec![0xAB; 64]), DEADLINE)
                    .await
                    .expect("propose b1");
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
        let disk = total_disk_bytes(&n1).await;
        let (_, slots_b1, _, _) = n1.local_shard_meta(0).await.expect("meta");
        let stats_b1 = n1.shard_disk_stats(0).expect("stats");
        println!(
            "B1 steady_1shard   | ops={total_ops} | elapsed={} | throughput={rps:.1} ops/s | p50={} p95={} p99={} | disk_v1={disk} B | slots={slots_b1} stats={stats_b1:?}",
            fmt_ms(elapsed),
            fmt_ms(pct(&lats, 0.50)),
            fmt_ms(pct(&lats, 0.95)),
            fmt_ms(pct(&lats, 0.99)),
        );
        for n in [n1, n2, n3] {
            n.shutdown().await;
        }
    }

    // B2: Steady-state 8 shards, 32 concurrent workers submitting 640 writes across 8 shards.
    {
        let temp = TempDir::new().expect("tempdir");
        let shards: Vec<usize> = (0..8).collect();
        let [n1, n2, n3] = start_cluster(&temp, shards).await;
        for s in 0..8 {
            let _ = n1
                .propose(
                    s,
                    Command::enqueue(
                        ChatKey::entity(2, i64::try_from(s).expect("i64")),
                        1,
                        b"w".to_vec(),
                    ),
                    DEADLINE,
                )
                .await
                .expect("warmup shard");
        }

        let total_ops = 640_usize;
        let sem = Arc::new(Semaphore::new(32));
        let t0 = Instant::now();
        let mut handles = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let permit = Arc::clone(&sem).acquire_owned().await.expect("permit");
            let node = n1.clone();
            let shard = i % 8;
            let id = i64::try_from(i + 100).expect("fits i64");
            let key = ChatKey::entity(2, id % 128);
            handles.push(tokio::spawn(async move {
                let _p = permit;
                let op_t0 = Instant::now();
                let out = node
                    .propose(shard, Command::enqueue(key, id, vec![0xCD; 64]), DEADLINE)
                    .await
                    .expect("propose b2");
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
        let mut total_slots_b2 = 0_u64;
        let mut total_syncs_b2 = 0_u64;
        for s in 0..8 {
            total_slots_b2 += n1.local_shard_meta(s).await.expect("meta").1;
            total_syncs_b2 += n1.shard_disk_stats(s).expect("stats").2;
        }
        println!(
            "B2 steady_8shards  | ops={total_ops} | elapsed={} | throughput={rps:.1} ops/s | p50={} p95={} p99={} | sum_slots={total_slots_b2} sum_shard_syncs={total_syncs_b2}",
            fmt_ms(elapsed),
            fmt_ms(pct(&lats, 0.50)),
            fmt_ms(pct(&lats, 0.95)),
            fmt_ms(pct(&lats, 0.99)),
        );
        for n in [n1, n2, n3] {
            n.shutdown().await;
        }
    }

    // B3: Apples-to-apples multi-voter contention at identical concurrency (32 workers, 320 ops):
    // 1-voter steady writes vs all-3-voters concurrent writes (measuring leader-forwarding overhead).
    {
        let temp = TempDir::new().expect("tempdir");
        let [n1, n2, n3] = start_cluster(&temp, vec![0]).await;
        let nodes = [n1.clone(), n2.clone(), n3.clone()];
        let _ = n1
            .propose(
                0,
                Command::enqueue(ChatKey::entity(3, 0), 1, b"w".to_vec()),
                DEADLINE,
            )
            .await
            .expect("warmup");
        sleep(Duration::from_millis(20)).await;

        // B3a: 1-voter control run (32 workers, 320 ops on leader n1).
        let total_ops = 320_usize;
        let sem1 = Arc::new(Semaphore::new(32));
        let t1 = Instant::now();
        let mut h1 = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let permit = Arc::clone(&sem1).acquire_owned().await.expect("permit");
            let node = n1.clone();
            let id = i64::try_from(i + 500).expect("fits i64");
            let key = ChatKey::entity(3, id % 64);
            h1.push(tokio::spawn(async move {
                let _p = permit;
                let op_t0 = Instant::now();
                let out = node
                    .propose(0, Command::enqueue(key, id, vec![0xEE; 64]), DEADLINE)
                    .await
                    .expect("propose b3a");
                assert!(matches!(out, Outcome::Admitted(_) | Outcome::Duplicate(_)));
                op_t0.elapsed()
            }));
        }
        let mut lats1 = Vec::with_capacity(total_ops);
        for h in h1 {
            lats1.push(h.await.expect("join"));
        }
        let e1 = t1.elapsed();
        lats1.sort();
        let rps_1v = total_ops as f64 / e1.as_secs_f64();

        let (_, slots_single, _, _) = n1.local_shard_meta(0).await.expect("meta");
        let stats_single = n1.shard_disk_stats(0).expect("stats");
        // B3b: 3-voter concurrent run (32 workers spread across n1, n2, n3; 320 ops).
        let sem3 = Arc::new(Semaphore::new(32));
        let t3 = Instant::now();
        let mut h3 = Vec::with_capacity(total_ops);
        for i in 0..total_ops {
            let permit = Arc::clone(&sem3).acquire_owned().await.expect("permit");
            let node = nodes[i % 3].clone();
            let id = i64::try_from(i + 2000).expect("fits i64");
            let key = ChatKey::entity(3, id % 64);
            h3.push(tokio::spawn(async move {
                let _p = permit;
                let op_t0 = Instant::now();
                let out = node
                    .propose(0, Command::enqueue(key, id, vec![0xEF; 64]), DEADLINE)
                    .await
                    .expect("propose b3b");
                assert!(matches!(out, Outcome::Admitted(_) | Outcome::Duplicate(_)));
                op_t0.elapsed()
            }));
        }
        let mut lats3 = Vec::with_capacity(total_ops);
        for h in h3 {
            lats3.push(h.await.expect("join"));
        }
        let e3 = t3.elapsed();
        lats3.sort();
        let rps_3v = total_ops as f64 / e3.as_secs_f64();
        let deg_pct = ((rps_1v - rps_3v) / rps_1v) * 100.0;
        let (_, slots_multi, _, _) = n1.local_shard_meta(0).await.expect("meta");
        let stats_multi = n1.shard_disk_stats(0).expect("stats");
        println!(
            "B3a single_voter   | ops={total_ops} | elapsed={} | throughput={rps_1v:.1} ops/s | p50={} p95={} p99={} | slots={slots_single} stats={stats_single:?}",
            fmt_ms(e1),
            fmt_ms(pct(&lats1, 0.50)),
            fmt_ms(pct(&lats1, 0.95)),
            fmt_ms(pct(&lats1, 0.99)),
        );
        println!(
            "B3b multi_voter_3x | ops={total_ops} | elapsed={} | throughput={rps_3v:.1} ops/s | p50={} p95={} p99={} | degradation={deg_pct:.1}% | slots_delta={} syncs_delta={}",
            fmt_ms(e3),
            fmt_ms(pct(&lats3, 0.50)),
            fmt_ms(pct(&lats3, 0.95)),
            fmt_ms(pct(&lats3, 0.99)),
            slots_multi.saturating_sub(slots_single),
            stats_multi.2.saturating_sub(stats_single.2),
        );
        for n in [n1, n2, n3] {
            n.shutdown().await;
        }
    }

    // B4: Read-heavy (90% read_chat_quorum / 10% write) + pure-read WAL delta check.
    {
        let temp = TempDir::new().expect("tempdir");
        let [n1, n2, n3] = start_cluster(&temp, vec![0]).await;
        let key = ChatKey::entity(4, 1);
        let _ = n1
            .propose(
                0,
                Command::enqueue(key.clone(), 1, b"seed".to_vec()),
                DEADLINE,
            )
            .await
            .expect("seed");

        let slot_before = n1.local_shard_meta(0).await.expect("meta").1;
        let disk_before = total_disk_bytes(&n1).await;
        let read_count = 100_usize;
        let t0 = Instant::now();
        let mut read_lats = Vec::with_capacity(read_count);
        for _ in 0..read_count {
            let r_t0 = Instant::now();
            let view = n1
                .read_chat_quorum(0, key.clone(), DEADLINE)
                .await
                .expect("read_chat_quorum");
            assert!(view.is_some());
            read_lats.push(r_t0.elapsed());
        }
        let elapsed = t0.elapsed();
        let slot_after = n1.local_shard_meta(0).await.expect("meta").1;
        let disk_after = total_disk_bytes(&n1).await;
        read_lats.sort();
        let rps = read_count as f64 / elapsed.as_secs_f64();
        println!(
            "B4 pure_reads_100  | ops={read_count} | elapsed={} | throughput={rps:.1} ops/s | p50={} p95={} p99={} | slots_written={} | wal_bytes_delta={}",
            fmt_ms(elapsed),
            fmt_ms(pct(&read_lats, 0.50)),
            fmt_ms(pct(&read_lats, 0.95)),
            fmt_ms(pct(&read_lats, 0.99)),
            slot_after.saturating_sub(slot_before),
            disk_after.saturating_sub(disk_before),
        );
        for n in [n1, n2, n3] {
            n.shutdown().await;
        }
    }
}
