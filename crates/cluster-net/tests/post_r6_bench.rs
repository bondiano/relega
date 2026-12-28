//! Full `T2` + heavy video workload benchmark and isolation experiment (`cargo relega bench`).
//!
//! Marked `#[ignore]` so regular `cargo test` remains fast; invoke via:
//! `cargo relega bench`
//! (runs `cargo test --locked --release -p relega-cluster-net --test post_r6_bench -- --ignored --nocapture`).

mod common;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::future::{Future, ready};
use std::hint::black_box;
use std::path::PathBuf;
use std::process::{self, Command as OsCommand};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome};
use relega_cluster_net::{
    AutoMigrationConfig, AutoMigrationController, ClusterNode, MigrationDecision, NodeConfig,
    NodeTlsMaterial, TriggerStatus, TurnSample,
};
use relega_core::bot::{Actor, Bot, Change, Context, Plugin, Program};
use tempfile::TempDir;
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant as TokioInstant, sleep};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(5);
const HEAVY_ROUNDS: usize = 4_500;
const HEAVY_BUF_KB: usize = 256;
const LIGHT_ROUNDS: usize = 120;

/// Deterministic synthetic CPU + memory video processing step (~15-30 ms in `--release`).
fn heavy_video_frame(rounds: usize, buffer_kb: usize) -> u64 {
    let mut frame = vec![0x5A_u8; buffer_kb * 1024];
    let mut acc = 0x9E37_79B9_7F4A_7C15_u64;
    for r in 0..rounds {
        for chunk in frame.as_chunks_mut::<64>().0 {
            let idx = r & 63;
            acc = acc.wrapping_mul(0x517C_C1B7_2722_0A95) ^ u64::from(chunk[idx]);
            chunk[idx] = (acc & 0xFF) as u8;
        }
    }
    black_box(acc)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile index is bounded in 0..=sorted.len()-1"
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

fn fmt_ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1_000.0)
}

// ============================================================================
// Real bounded `relega_core::Actor` programs used across T2 & Load benchmarks
// ============================================================================

#[derive(Clone, Debug)]
struct SiblingSession {
    turns: u64,
    payload: Vec<u8>,
}

struct SiblingEvent {
    round: u8,
    enqueued_at: Instant,
    done: Option<oneshot::Sender<Duration>>,
}

struct SiblingPlugin;

impl Plugin<SiblingSession, (), (), SiblingEvent> for SiblingPlugin {
    fn handle(
        &self,
        ctx: Context<'_, SiblingSession, (), SiblingEvent>,
    ) -> impl Future<Output = Result<Change<SiblingSession>, ()>> + Send {
        let mut next = ctx.session.clone();
        next.turns = next.turns.saturating_add(1);
        if let Some(first) = next.payload.first_mut() {
            *first = first.wrapping_add(ctx.update.round);
        }
        black_box(next.turns);
        ready(Ok(Change::Set(next)))
    }
}

#[derive(Clone, Debug, Default)]
struct VideoSession {
    frames: u64,
    last_hash: u64,
}

#[derive(Clone, Copy)]
enum VideoWorkKind {
    HeavyCpu,
    ExternalIo,
}

struct VideoEvent {
    kind: VideoWorkKind,
    enqueued_at: Instant,
    done: Option<oneshot::Sender<(Duration, Duration, Duration)>>,
}

struct VideoPlugin;

impl Plugin<VideoSession, (), (), VideoEvent> for VideoPlugin {
    async fn handle(
        &self,
        ctx: Context<'_, VideoSession, (), VideoEvent>,
    ) -> Result<Change<VideoSession>, ()> {
        let hash = match ctx.update.kind {
            VideoWorkKind::HeavyCpu => heavy_video_frame(HEAVY_ROUNDS, HEAVY_BUF_KB),
            VideoWorkKind::ExternalIo => {
                let h = heavy_video_frame(LIGHT_ROUNDS, 64);
                sleep(Duration::from_millis(25)).await;
                h
            }
        };
        let next = VideoSession {
            frames: ctx.session.frames.saturating_add(1),
            last_hash: ctx.session.last_hash ^ hash,
        };
        black_box(next.last_hash);
        Ok(Change::Set(next))
    }
}

struct T2Metrics {
    active_elapsed: Duration,
    turns_completed: usize,
    queue_waits: Vec<Duration>,
    peak_queue_depth: usize,
    peak_active_tasks: usize,
    after_evict_tasks: usize,
    final_tasks: usize,
    rss_peak_kib: u64,
    rss_after_evict_kib: u64,
}

/// Real `T2` actor scale runner (`20_000` baseline or `100_000` dedicated scale run):
/// populate `total_keys` keyed `relega_core::Actor` mailboxes, execute 1,000 active actors x 5 turns
/// measuring genuine enqueue-to-start queue wait and peak queue depth, evict all idle actors,
/// and drain to 0 live owners.
async fn run_t2_scale_and_eviction(total_keys: usize) -> T2Metrics {
    let program =
        Arc::new(Bot::<SiblingSession, (), (), SiblingEvent>::new(()).plugin(SiblingPlugin));
    let active_tasks = Arc::new(AtomicUsize::new(0));
    let live_queued = Arc::new(AtomicUsize::new(0));
    let peak_queue_depth = Arc::new(AtomicUsize::new(0));

    let total_i64 = i64::try_from(total_keys).expect("fits i64");
    let mut table: BTreeMap<ChatKey, (mpsc::Sender<SiblingEvent>, JoinHandle<()>)> =
        BTreeMap::new();
    for chat_id in 0..total_i64 {
        let (tx, mut rx) = mpsc::channel::<SiblingEvent>(16);
        let prog = Arc::clone(&program);
        let tasks_ref = Arc::clone(&active_tasks);
        let queued_ref = Arc::clone(&live_queued);
        tasks_ref.fetch_add(1, Ordering::SeqCst);
        let handle = tokio::spawn(async move {
            let mut actor = Actor::new(SiblingSession {
                turns: 0,
                payload: vec![0x33_u8; 256],
            });
            while let Some(ev) = rx.recv().await {
                queued_ref.fetch_sub(1, Ordering::Relaxed);
                let wait = ev.enqueued_at.elapsed();
                let _ = actor.receive(&*prog, &ev).await;
                if let Some(reply) = ev.done {
                    let _ = reply.send(wait);
                }
            }
            tasks_ref.fetch_sub(1, Ordering::SeqCst);
        });
        table.insert(ChatKey::entity(1, chat_id), (tx, handle));
    }

    let peak_active_tasks = active_tasks.load(Ordering::SeqCst);
    assert_eq!(peak_active_tasks, total_keys);
    let rss_peak_kib = current_rss_kib();

    let active_t0 = Instant::now();
    let mut waiters = Vec::with_capacity(5_000);
    for round in 0..5_u8 {
        for chat_id in 0..1_000_i64 {
            let key = ChatKey::entity(1, chat_id);
            let (tx, _) = table.get(&key).expect("active actor");
            let (done_tx, done_rx) = oneshot::channel();
            let depth = live_queued.fetch_add(1, Ordering::Relaxed) + 1;
            peak_queue_depth.fetch_max(depth, Ordering::Relaxed);
            tx.send(SiblingEvent {
                round,
                enqueued_at: Instant::now(),
                done: Some(done_tx),
            })
            .await
            .expect("enqueue active turn");
            waiters.push(done_rx);
        }
    }
    let mut queue_waits = Vec::with_capacity(waiters.len());
    for rx in waiters {
        queue_waits.push(rx.await.expect("turn completed"));
    }
    let active_elapsed = active_t0.elapsed();
    let turns_completed = queue_waits.len();
    assert_eq!(turns_completed, 5_000);

    // Evict all idle actors beyond the first 1,000 and wait for every task to terminate cleanly.
    let idle_count = total_keys.saturating_sub(1_000);
    let mut idle_handles = Vec::with_capacity(idle_count);
    for chat_id in 1_000..total_i64 {
        if let Some((tx, handle)) = table.remove(&ChatKey::entity(1, chat_id)) {
            drop(tx);
            idle_handles.push(handle);
        }
    }
    for handle in idle_handles {
        handle.await.expect("idle actor exit");
    }
    let after_evict_tasks = active_tasks.load(Ordering::SeqCst);
    assert_eq!(after_evict_tasks, 1_000);
    let rss_after_evict_kib = current_rss_kib();

    // Drain remaining 1,000 active actors -> 0 live owners!
    let active_handles: Vec<JoinHandle<()>> = table
        .into_values()
        .map(|(tx, handle)| {
            drop(tx);
            handle
        })
        .collect();
    for handle in active_handles {
        handle.await.expect("active actor exit");
    }
    let final_tasks = active_tasks.load(Ordering::SeqCst);
    assert_eq!(final_tasks, 0);

    T2Metrics {
        active_elapsed,
        turns_completed,
        queue_waits,
        peak_queue_depth: peak_queue_depth.load(Ordering::Relaxed),
        peak_active_tasks,
        after_evict_tasks,
        final_tasks,
        rss_peak_kib,
        rss_after_evict_kib,
    }
}

struct BenchStats {
    heavy_waits: Vec<Duration>,
    sibling_waits: Vec<Duration>,
    rss_kib: u64,
    cpu_busy_ms: f64,
    ext_io_ms: f64,
    wall_ms: f64,
}

impl BenchStats {
    fn print(&self, label: &str) {
        let mut h = self.heavy_waits.clone();
        let mut s = self.sibling_waits.clone();
        h.sort();
        s.sort();
        let util_pct = if self.wall_ms > 0.0 {
            (self.cpu_busy_ms / self.wall_ms * 100.0).min(100.0)
        } else {
            0.0
        };
        println!(
            "| {label:<30} | heavy p50/p95/p99: {:>8} / {:>8} / {:>8} | sibling p50/p95/p99: {:>8} / {:>8} / {:>8} | CPU: {:>6.1} ms ({:>4.0}%) | ExtIO: {:>6.1} ms | RSS: {:>6} KiB |",
            fmt_ms(pct(&h, 0.50)),
            fmt_ms(pct(&h, 0.95)),
            fmt_ms(pct(&h, 0.99)),
            fmt_ms(pct(&s, 0.50)),
            fmt_ms(pct(&s, 0.95)),
            fmt_ms(pct(&s, 0.99)),
            self.cpu_busy_ms,
            util_pct,
            self.ext_io_ms,
            self.rss_kib,
        );
    }
}

/// Spawn a clean producer thread that injects timestamped events into bounded sibling
/// `relega_core::Actor` mailboxes every 2 ms without OS-sleep distortion inside the measured runtime.
fn spawn_sibling_pool(
    stop: Arc<AtomicBool>,
) -> (thread::JoinHandle<()>, JoinHandle<Vec<Duration>>) {
    let sibling_program =
        Arc::new(Bot::<SiblingSession, (), (), SiblingEvent>::new(()).plugin(SiblingPlugin));
    let mut senders = Vec::with_capacity(4);
    let mut actor_handles = Vec::with_capacity(4);
    for _ in 0..4 {
        let (tx, mut rx) = mpsc::channel::<SiblingEvent>(64);
        let prog = Arc::clone(&sibling_program);
        senders.push(tx);
        actor_handles.push(tokio::spawn(async move {
            let mut actor = Actor::new(SiblingSession {
                turns: 0,
                payload: vec![0x11_u8; 64],
            });
            let mut waits = Vec::new();
            while let Some(ev) = rx.recv().await {
                waits.push(ev.enqueued_at.elapsed());
                let _ = actor.receive(&*prog, &ev).await;
            }
            waits
        }));
    }

    let producer = thread::spawn(move || {
        let rt = RuntimeBuilder::new_current_thread()
            .enable_time()
            .build()
            .expect("producer rt");
        rt.block_on(async move {
            let mut idx = 0_usize;
            while !stop.load(Ordering::SeqCst) {
                let ev = SiblingEvent {
                    round: u8::try_from(idx & 0xFF).unwrap_or(0),
                    enqueued_at: Instant::now(),
                    done: None,
                };
                if senders[idx % senders.len()].try_send(ev).is_err() {
                    // Bounded mailbox saturated under overload; still pace arrivals.
                }
                idx = idx.wrapping_add(1);
                sleep(Duration::from_millis(2)).await;
            }
            drop(senders);
        });
    });

    let collector = tokio::spawn(async move {
        let mut all = Vec::new();
        for h in actor_handles {
            all.extend(h.await.expect("sibling actor"));
        }
        all
    });
    (producer, collector)
}

#[derive(Clone, Copy)]
enum LoadMode {
    SharedCpu,
    SharedExternalIo,
    DedicatedThread,
}

async fn run_video_actor_batch(
    kind: VideoWorkKind,
    count: usize,
    cpu_ns: Arc<AtomicUsize>,
    io_ns: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
) -> Vec<Duration> {
    let program = Arc::new(Bot::<VideoSession, (), (), VideoEvent>::new(()).plugin(VideoPlugin));
    let (tx, mut rx) = mpsc::channel::<VideoEvent>(count.max(16));
    for _ in 0..count {
        tx.send(VideoEvent {
            kind,
            enqueued_at: Instant::now(),
            done: None,
        })
        .await
        .expect("enqueue heavy");
    }
    drop(tx);
    let mut actor = Actor::new(VideoSession::default());
    let mut waits = Vec::with_capacity(count);
    while let Some(ev) = rx.recv().await {
        waits.push(ev.enqueued_at.elapsed());
        let t0 = Instant::now();
        let _ = actor.receive(&*program, &ev).await;
        let elapsed = t0.elapsed();
        match ev.kind {
            VideoWorkKind::HeavyCpu => {
                cpu_ns.fetch_add(
                    usize::try_from(elapsed.as_nanos()).unwrap_or(0),
                    Ordering::Relaxed,
                );
            }
            VideoWorkKind::ExternalIo => {
                let ext = Duration::from_millis(25).min(elapsed);
                let cpu = elapsed.saturating_sub(ext);
                cpu_ns.fetch_add(
                    usize::try_from(cpu.as_nanos()).unwrap_or(0),
                    Ordering::Relaxed,
                );
                io_ns.fetch_add(
                    usize::try_from(ext.as_nanos()).unwrap_or(0),
                    Ordering::Relaxed,
                );
            }
        }
    }
    stop.store(true, Ordering::SeqCst);
    waits
}

/// Configuration 1 (Shared CPU) vs 1b (Shared + External I/O bottleneck) vs 2 (Dedicated Thread),
/// using real bounded `relega_core::Actor` mailboxes for BOTH the heavy video actor (8 pre-enqueued
/// video events measuring genuine enqueue-to-start wait) and sibling actors.
#[expect(
    clippy::cast_precision_loss,
    reason = "human-readable millisecond benchmark summary formatting"
)]
fn run_load_mode(mode: LoadMode) -> BenchStats {
    let rt = RuntimeBuilder::new_current_thread()
        .enable_time()
        .build()
        .expect("rt");
    rt.block_on(async move {
        let wall_t0 = Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        let cpu_ns = Arc::new(AtomicUsize::new(0));
        let io_ns = Arc::new(AtomicUsize::new(0));
        let (producer, sibling_collector) = spawn_sibling_pool(Arc::clone(&stop));

        let heavy_waits = match mode {
            LoadMode::DedicatedThread => {
                let stop_w = Arc::clone(&stop);
                let cpu_w = Arc::clone(&cpu_ns);
                let io_w = Arc::clone(&io_ns);
                let worker_thread = thread::spawn(move || {
                    let dedicated_rt = RuntimeBuilder::new_current_thread()
                        .enable_time()
                        .build()
                        .expect("dedicated rt");
                    dedicated_rt.block_on(run_video_actor_batch(
                        VideoWorkKind::HeavyCpu,
                        8,
                        cpu_w,
                        io_w,
                        stop_w,
                    ))
                });
                while !stop.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(2)).await;
                }
                worker_thread.join().expect("join dedicated")
            }
            LoadMode::SharedCpu | LoadMode::SharedExternalIo => {
                let kind = match mode {
                    LoadMode::SharedExternalIo => VideoWorkKind::ExternalIo,
                    _ => VideoWorkKind::HeavyCpu,
                };
                tokio::spawn(run_video_actor_batch(
                    kind,
                    8,
                    Arc::clone(&cpu_ns),
                    Arc::clone(&io_ns),
                    Arc::clone(&stop),
                ))
                .await
                .expect("heavy actor task")
            }
        };

        producer.join().expect("producer join");
        let sibling_waits = sibling_collector.await.expect("sibling collector");
        let wall_ms = wall_t0.elapsed().as_secs_f64() * 1_000.0;

        BenchStats {
            heavy_waits,
            sibling_waits,
            rss_kib: current_rss_kib(),
            cpu_busy_ms: cpu_ns.load(Ordering::Relaxed) as f64 / 1_000_000.0,
            ext_io_ms: io_ns.load(Ordering::Relaxed) as f64 / 1_000_000.0,
            wall_ms,
        }
    })
}

/// Measure real sibling `relega_core::Actor` latency while running `heavy_turns` real
/// `heavy_video_frame` turns either inline on the shared runtime or offloaded to another thread,
/// returning `(sibling_waits, recorded_turn_samples)`.
fn measure_shared_runtime_with_video_turns(
    heavy_turns: usize,
    run_heavy_inline: bool,
    snapshot_bytes: usize,
) -> (Vec<Duration>, Vec<TurnSample>) {
    let rt = RuntimeBuilder::new_current_thread()
        .enable_time()
        .build()
        .expect("shared rt");
    rt.block_on(async move {
        let stop = Arc::new(AtomicBool::new(false));
        let (producer, sibling_collector) = spawn_sibling_pool(Arc::clone(&stop));

        let samples = if run_heavy_inline {
            let program =
                Arc::new(Bot::<VideoSession, (), (), VideoEvent>::new(()).plugin(VideoPlugin));
            let (tx, mut rx) = mpsc::channel::<VideoEvent>(16);
            let mut reply_rxs = Vec::with_capacity(heavy_turns);
            for _ in 0..heavy_turns {
                let (dtx, drx) = oneshot::channel();
                tx.send(VideoEvent {
                    kind: VideoWorkKind::HeavyCpu,
                    enqueued_at: Instant::now(),
                    done: Some(dtx),
                })
                .await
                .expect("enqueue");
                reply_rxs.push(drx);
            }
            drop(tx);
            let stop_h = Arc::clone(&stop);
            let actor_task = tokio::spawn(async move {
                let mut actor = Actor::new(VideoSession::default());
                while let Some(ev) = rx.recv().await {
                    let wait = ev.enqueued_at.elapsed();
                    let c0 = Instant::now();
                    let _ = actor.receive(&*program, &ev).await;
                    let cpu = c0.elapsed();
                    if let Some(reply) = ev.done {
                        let _ = reply.send((wait, cpu, Duration::ZERO));
                    }
                }
                stop_h.store(true, Ordering::SeqCst);
            });
            let mut out = Vec::with_capacity(heavy_turns);
            for drx in reply_rxs {
                let (queue_wait, cpu_duration, external_io_duration) = drx.await.expect("turn");
                out.push(TurnSample {
                    cpu_duration,
                    external_io_duration,
                    queue_wait,
                    snapshot_bytes,
                    observed_at: TokioInstant::now(),
                });
            }
            actor_task.await.expect("actor task");
            out
        } else {
            let stop_w = Arc::clone(&stop);
            let remote = thread::spawn(move || {
                for _ in 0..heavy_turns {
                    let _ = heavy_video_frame(HEAVY_ROUNDS, HEAVY_BUF_KB);
                }
                stop_w.store(true, Ordering::SeqCst);
            });
            while !stop.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(2)).await;
            }
            remote.join().expect("remote worker");
            Vec::new()
        };

        producer.join().expect("producer");
        let sibling_waits = sibling_collector.await.expect("siblings");
        (sibling_waits, samples)
    })
}

/// Child OS worker entrypoint for separate-process isolation measurement.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "standalone child OS process entrypoint running a bounded video Actor over TCP+mTLS"
)]
fn bench_child_process_worker() {
    let Ok(dir_str) = env::var("RELEGA_BENCH_CHILD_DIR") else {
        return;
    };
    let pki_dir = PathBuf::from(env::var("RELEGA_BENCH_PKI_DIR").expect("pki"));
    let seed1 = env::var("RELEGA_BENCH_SEED1").expect("s1");
    let seed2 = env::var("RELEGA_BENCH_SEED2").expect("s2");
    let seed3 = env::var("RELEGA_BENCH_SEED3").expect("s3");
    let tls = NodeTlsMaterial {
        ca_cert_der: fs::read(pki_dir.join("ca.der")).expect("ca"),
        node_cert_der: fs::read(pki_dir.join("n4.der")).expect("cert"),
        node_key_der: fs::read(pki_dir.join("n4.key")).expect("key"),
        server_dns_name: String::from("localhost"),
    };
    let rt = Runtime::new().expect("rt");
    rt.block_on(async move {
        let wall_t0 = Instant::now();
        let mut cfg = NodeConfig::worker("bench-iso", 4, VOTERS, PathBuf::from(dir_str), tls);
        cfg.seeds = vec![
            (1, seed1.parse().expect("s1")),
            (2, seed2.parse().expect("s2")),
            (3, seed3.parse().expect("s3")),
        ];
        let w = ClusterNode::start(cfg).await.expect("worker");
        let heavy_key = ChatKey::entity(900, 1);
        let Outcome::Owned(owner) = w
            .propose(
                0,
                Command::Claim {
                    key: heavy_key.clone(),
                    worker: w.worker(),
                },
                DEADLINE,
            )
            .await
            .expect("claim")
        else {
            panic!("claim");
        };

        let program =
            Arc::new(Bot::<VideoSession, (), (), VideoEvent>::new(()).plugin(VideoPlugin));
        let (tx, mut rx) = mpsc::channel::<(u64, VideoEvent)>(16);
        for seq in 1..=6_u64 {
            tx.send((
                seq,
                VideoEvent {
                    kind: VideoWorkKind::HeavyCpu,
                    enqueued_at: Instant::now(),
                    done: None,
                },
            ))
            .await
            .expect("enqueue child frame");
        }
        drop(tx);

        let mut actor = Actor::new(VideoSession::default());
        let mut heavy_waits = Vec::with_capacity(6);
        let mut cpu_total = Duration::ZERO;
        while let Some((seq, ev)) = rx.recv().await {
            heavy_waits.push(ev.enqueued_at.elapsed());
            let Outcome::Begun(ticket) = w
                .propose(
                    0,
                    Command::Begin {
                        key: heavy_key.clone(),
                        owner,
                        seq,
                    },
                    DEADLINE,
                )
                .await
                .expect("begin")
            else {
                panic!("begin");
            };
            let c0 = Instant::now();
            let _ = actor.receive(&*program, &ev).await;
            cpu_total += c0.elapsed();
            assert_eq!(
                w.propose(
                    0,
                    Command::Finish {
                        ticket,
                        snapshot: vec![0x99_u8; 32 * 1024],
                        intents: Vec::new(),
                    },
                    DEADLINE,
                )
                .await
                .expect("finish"),
                Outcome::Finished
            );
        }
        heavy_waits.sort();
        println!(
            "Child OS Worker: heavy p50/p95/p99={} / {} / {}, CPU={}, wall={}, RSS={} KiB",
            fmt_ms(pct(&heavy_waits, 0.50)),
            fmt_ms(pct(&heavy_waits, 0.95)),
            fmt_ms(pct(&heavy_waits, 0.99)),
            fmt_ms(cpu_total),
            fmt_ms(wall_t0.elapsed()),
            current_rss_kib(),
        );
        w.shutdown().await;
    });
}

#[tokio::test]
#[ignore = "full post-R6 load benchmark invoked via `cargo relega bench`"]
#[expect(
    clippy::too_many_lines,
    reason = "orchestrates full T2 + heavy video benchmark across all 3 configs and thread vs process isolation"
)]
async fn run_post_r6_load_and_automigration_benchmark() {
    println!("=== Post-R6 Load Experiment & Auto-Migration Benchmark ===");
    let mut t2 = run_t2_scale_and_eviction(20_000).await;
    t2.queue_waits.sort();
    println!(
        "T2 baseline (20,000 keyed relega_core::Actor mailboxes, 1,000 active x5 turns, 19,000 idle evicted): elapsed={}, turns={}, queue_wait p50/p95/p99={} / {} / {}, peak_queue_depth={}, tasks peak/after_evict/final={}/{}/{}, RSS peak/after_evict={}/{} KiB",
        fmt_ms(t2.active_elapsed),
        t2.turns_completed,
        fmt_ms(pct(&t2.queue_waits, 0.50)),
        fmt_ms(pct(&t2.queue_waits, 0.95)),
        fmt_ms(pct(&t2.queue_waits, 0.99)),
        t2.peak_queue_depth,
        t2.peak_active_tasks,
        t2.after_evict_tasks,
        t2.final_tasks,
        t2.rss_peak_kib,
        t2.rss_after_evict_kib,
    );

    println!("\n--- Queue Wait & CPU vs External I/O Separation ---");
    let shared = thread::spawn(|| run_load_mode(LoadMode::SharedCpu))
        .join()
        .expect("shared bench thread");
    shared.print("Config 1: Shared Node (CPU)");
    let shared_ext = thread::spawn(|| run_load_mode(LoadMode::SharedExternalIo))
        .join()
        .expect("shared ext bench thread");
    shared_ext.print("Config 1b: Shared + ExtAPI");
    let dedicated = thread::spawn(|| run_load_mode(LoadMode::DedicatedThread))
        .join()
        .expect("dedicated bench thread");
    dedicated.print("Config 2: Dedicated Thread");

    // Configuration 3: Live TCP+mTLS cluster migration triggered from REAL CPU samples
    // (no synthetic backdated timestamps!), measuring sibling latency before vs after migration,
    // snapshot bytes, Drain -> Activate, Drain -> first Begin, and exact mid-handoff inbox order!
    println!("\n--- Config 3: Live Migration (Short Spike vs Sustained Overload) ---");
    let temp = TempDir::new().expect("tempdir");
    let pki = generate_cluster_pki("bench-mig", &[1, 2, 3, 4]);
    let mut voters = Vec::new();
    for &id in &VOTERS {
        let mut cfg = NodeConfig::voter(
            "bench-mig",
            id,
            VOTERS,
            temp.path().join(format!("v{id}")),
            pki[&id].clone(),
        );
        cfg.capabilities = vec![String::from("video/v1")];
        voters.push(ClusterNode::start(cfg).await.expect("voter"));
    }
    let addrs: Vec<_> = voters
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for v in &voters {
        for &(pid, addr) in &addrs {
            if pid != v.node_id() {
                v.connect_peer(pid, addr).await.expect("connect");
            }
        }
    }
    let mut w4_cfg = NodeConfig::worker(
        "bench-mig",
        4,
        VOTERS,
        temp.path().join("w4"),
        pki[&4].clone(),
    );
    w4_cfg.seeds = addrs.clone();
    w4_cfg.capabilities = vec![String::from("video/v1")];
    let w4 = ClusterNode::start(w4_cfg).await.expect("w4");
    for v in &voters {
        v.connect_peer(4, w4.listen_addr())
            .await
            .expect("connect w4");
    }
    sleep(Duration::from_millis(200)).await;

    let heavy_key = ChatKey::entity(700, 1);
    let snapshot_payload = vec![0xCD_u8; 64 * 1024];
    assert_eq!(
        voters[0]
            .propose(
                0,
                Command::enqueue(heavy_key.clone(), 1, b"init".to_vec()),
                DEADLINE
            )
            .await
            .expect("admit 1"),
        Outcome::Admitted(1)
    );
    let Outcome::Owned(o1) = voters[0]
        .propose(
            0,
            Command::Claim {
                key: heavy_key.clone(),
                worker: voters[0].worker(),
            },
            DEADLINE,
        )
        .await
        .expect("claim")
    else {
        panic!("claim");
    };
    let Outcome::Begun(t1) = voters[0]
        .propose(
            0,
            Command::Begin {
                key: heavy_key.clone(),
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
        voters[0]
            .propose(
                0,
                Command::Finish {
                    ticket: t1,
                    snapshot: snapshot_payload.clone(),
                    intents: Vec::new(),
                },
                DEADLINE
            )
            .await
            .expect("finish"),
        Outcome::Finished
    );

    let mig_cfg = AutoMigrationConfig {
        enabled: true,
        cpu_overload_threshold: Duration::from_millis(8),
        sustained_window: Duration::from_millis(60),
        min_overloaded_samples: 3,
        cooldown: Duration::from_secs(2),
        required_capability: Some(String::from("video/v1")),
        ..AutoMigrationConfig::default()
    };

    // Short spike: 1 REAL heavy_video_frame turn -> must NOT trigger migration!
    let spike_ctrl = AutoMigrationController::new(mig_cfg.clone());
    let snap_len = snapshot_payload.len();
    let (_, spike_samples) =
        thread::spawn(move || measure_shared_runtime_with_video_turns(1, true, snap_len))
            .join()
            .expect("spike thread");
    for sample in spike_samples {
        spike_ctrl.record_turn(&heavy_key, voters[0].node_id(), sample);
    }
    let spike_res = spike_ctrl
        .try_migrate(&voters[0], 0, heavy_key.clone(), o1, "700/video/1", |_| {
            true
        })
        .await
        .expect("spike check");
    println!("Short spike decision (1 real video turn): {spike_res:?}");
    assert!(matches!(spike_res, MigrationDecision::NotTriggered(_)));

    // Sustained overload: run REAL heavy_video_frame turns alongside real sibling actors until
    // real CPU samples cross `sustained_window` (measuring BEFORE-migration sibling latency!).
    let ctrl = AutoMigrationController::new(mig_cfg);
    let mut before_sibling_waits = Vec::new();
    while ctrl.evaluate(&heavy_key, voters[0].node_id(), TokioInstant::now())
        != TriggerStatus::ReadyToMigrate
    {
        let (waits, real_samples) =
            thread::spawn(move || measure_shared_runtime_with_video_turns(4, true, snap_len))
                .join()
                .expect("overload thread");
        before_sibling_waits.extend(waits);
        for sample in real_samples {
            ctrl.record_turn(&heavy_key, voters[0].node_id(), sample);
        }
    }
    before_sibling_waits.sort();

    // Start in-flight turn 2 on voters[0] while migration Drains AND client admits events 3, 4, 5!
    assert_eq!(
        voters[0]
            .propose(
                0,
                Command::enqueue(heavy_key.clone(), 2, b"v2".to_vec()),
                DEADLINE
            )
            .await
            .expect("admit 2"),
        Outcome::Admitted(2)
    );
    let Outcome::Begun(t2) = voters[0]
        .propose(
            0,
            Command::Begin {
                key: heavy_key.clone(),
                owner: o1,
                seq: 2,
            },
            DEADLINE,
        )
        .await
        .expect("begin 2")
    else {
        panic!("begin 2");
    };

    let drain_t0 = Instant::now();
    let mig_ctrl = ctrl.clone();
    let mig_v0 = voters[0].clone();
    let mig_key = heavy_key.clone();
    let mig_handle = tokio::spawn(async move {
        mig_ctrl
            .try_migrate(&mig_v0, 0, mig_key, o1, "700/video/1", |_| true)
            .await
    });

    for _ in 0..100 {
        if let Ok(Some(v)) = voters[0].local_chat_view(0, heavy_key.clone()).await
            && v.draining_to.is_some()
        {
            break;
        }
        sleep(Duration::from_millis(5)).await;
    }
    for (idx, uid) in (3..=5_i64).enumerate() {
        let expected_seq = 3_u64 + u64::try_from(idx).expect("small");
        assert_eq!(
            voters[0]
                .propose(
                    0,
                    Command::enqueue(heavy_key.clone(), uid, format!("mid-{uid}").into_bytes()),
                    DEADLINE,
                )
                .await
                .expect("mid-handoff admit"),
            Outcome::Admitted(expected_seq),
            "every mid-handoff Admit must return exact Outcome::Admitted({expected_seq})"
        );
    }
    assert_eq!(
        voters[0]
            .propose(
                0,
                Command::Finish {
                    ticket: t2,
                    snapshot: snapshot_payload.clone(),
                    intents: Vec::new(),
                },
                DEADLINE
            )
            .await
            .expect("finish 2"),
        Outcome::Finished
    );

    let mig_out = mig_handle.await.expect("join").expect("migrate");
    let MigrationDecision::Migrated {
        to: new_owner,
        drain_to_activate,
        snapshot_bytes,
        events_admitted_during_handoff,
        ..
    } = mig_out
    else {
        panic!("expected Migrated, got {mig_out:?}");
    };
    let target_node = voters
        .iter()
        .chain([&w4])
        .find(|n| n.node_id() == new_owner.worker.node)
        .expect("target node");
    let migrated_view = target_node
        .read_chat_quorum(0, heavy_key.clone(), DEADLINE)
        .await
        .expect("read migrated view")
        .expect("chat present");
    assert_eq!(
        migrated_view.inbox,
        vec![
            (3, b"mid-3".to_vec()),
            (4, b"mid-4".to_vec()),
            (5, b"mid-5".to_vec()),
        ],
        "exact mid-handoff inbox order must be preserved on target node"
    );
    let first_begin = target_node
        .propose(
            0,
            Command::Begin {
                key: heavy_key.clone(),
                owner: new_owner,
                seq: 3,
            },
            DEADLINE,
        )
        .await
        .expect("first begin on target");
    let drain_to_first_begin = drain_t0.elapsed();
    assert!(matches!(first_begin, Outcome::Begun(_)));

    // Measure AFTER-migration sibling latency on the original shared runtime while heavy work
    // runs off-node!
    let (mut after_sibling_waits, _) =
        thread::spawn(move || measure_shared_runtime_with_video_turns(4, false, snap_len))
            .join()
            .expect("after-migration thread");
    after_sibling_waits.sort();

    println!(
        "Sustained overload migration: target=node {}, snapshot={} B, Drain->Activate={}, Drain->first Begin={}, events_admitted_during_handoff={events_admitted_during_handoff}",
        new_owner.worker.node,
        snapshot_bytes,
        fmt_ms(drain_to_activate),
        fmt_ms(drain_to_first_begin),
    );
    println!(
        "Config 3 sibling latency BEFORE migration p50/p95/p99={} / {} / {} -> AFTER migration p50/p95/p99={} / {} / {}",
        fmt_ms(pct(&before_sibling_waits, 0.50)),
        fmt_ms(pct(&before_sibling_waits, 0.95)),
        fmt_ms(pct(&before_sibling_waits, 0.99)),
        fmt_ms(pct(&after_sibling_waits, 0.50)),
        fmt_ms(pct(&after_sibling_waits, 0.95)),
        fmt_ms(pct(&after_sibling_waits, 0.99)),
    );

    w4.shutdown().await;
    for v in voters {
        v.shutdown().await;
    }

    // Separate OS Process isolation over live TCP+mTLS with real sibling `relega_core::Actor` pool!
    println!("\n--- Isolation Comparison: Separate OS Worker Process (TCP + mTLS) ---");
    let iso_temp = TempDir::new().expect("iso temp");
    let iso_pki = generate_cluster_pki("bench-iso", &[1, 2, 3, 4]);
    let pki_dir = iso_temp.path().join("pki");
    fs::create_dir_all(&pki_dir).expect("pki dir");
    fs::write(pki_dir.join("ca.der"), &iso_pki[&1].ca_cert_der).expect("ca");
    fs::write(pki_dir.join("n4.der"), &iso_pki[&4].node_cert_der).expect("cert");
    fs::write(pki_dir.join("n4.key"), &iso_pki[&4].node_key_der).expect("key");

    let mut iso_voters = Vec::new();
    for &id in &VOTERS {
        let cfg = NodeConfig::voter(
            "bench-iso",
            id,
            VOTERS,
            iso_temp.path().join(format!("v{id}")),
            iso_pki[&id].clone(),
        );
        iso_voters.push(ClusterNode::start(cfg).await.expect("voter"));
    }
    let iso_addrs: Vec<_> = iso_voters
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for v in &iso_voters {
        for &(pid, addr) in &iso_addrs {
            if pid != v.node_id() {
                v.connect_peer(pid, addr).await.expect("connect");
            }
        }
    }
    let iso_key = ChatKey::entity(900, 1);
    for uid in 1..=6_i64 {
        assert_eq!(
            iso_voters[0]
                .propose(
                    0,
                    Command::enqueue(iso_key.clone(), uid, format!("frame-{uid}").into_bytes()),
                    DEADLINE,
                )
                .await
                .expect("admit"),
            Outcome::Admitted(u64::try_from(uid).expect("pos"))
        );
    }

    let stop_iso = Arc::new(AtomicBool::new(false));
    let (iso_producer, iso_sibling) = spawn_sibling_pool(Arc::clone(&stop_iso));

    let exe = env::current_exe().expect("exe");
    let mut cmd = OsCommand::new(exe);
    cmd.env_clear();
    if let Ok(path) = env::var("PATH") {
        cmd.env("PATH", path);
    }
    let proc_t0 = Instant::now();
    let mut child = cmd
        .arg("--exact")
        .arg("bench_child_process_worker")
        .arg("--nocapture")
        .env("RELEGA_BENCH_CHILD_DIR", iso_temp.path().join("w4"))
        .env("RELEGA_BENCH_PKI_DIR", &pki_dir)
        .env("RELEGA_BENCH_SEED1", iso_addrs[0].1.to_string())
        .env("RELEGA_BENCH_SEED2", iso_addrs[1].1.to_string())
        .env("RELEGA_BENCH_SEED3", iso_addrs[2].1.to_string())
        .spawn()
        .expect("spawn child");
    while child.try_wait().expect("poll").is_none() {
        sleep(Duration::from_millis(5)).await;
    }
    assert!(child.wait().expect("wait").success());
    let proc_elapsed = proc_t0.elapsed();
    stop_iso.store(true, Ordering::SeqCst);
    iso_producer.join().expect("iso producer");
    let mut proc_sibling_waits = iso_sibling.await.expect("iso sibling");
    proc_sibling_waits.sort();
    println!(
        "| {:<30} | total: {:>8} | sibling p50/p95/p99: {:>8} / {:>8} / {:>8} | Parent RSS: {:>6} KiB |",
        "Isolation: Separate OS Process",
        fmt_ms(proc_elapsed),
        fmt_ms(pct(&proc_sibling_waits, 0.50)),
        fmt_ms(pct(&proc_sibling_waits, 0.95)),
        fmt_ms(pct(&proc_sibling_waits, 0.99)),
        current_rss_kib(),
    );

    for v in iso_voters {
        v.shutdown().await;
    }
}

/// Dedicated `T2` 100,000-key actor scale benchmark (`docs/roadmap/testing.md#t2`).
///
/// Populates 100,000 keyed `relega_core::Actor` mailboxes, runs 1,000 active actors x 5 turns,
/// evicts 99,000 idle actors, drains the remaining 1,000, and asserts zero live owners remain.
#[tokio::test]
#[ignore = "dedicated T2 100,000-key scale run invoked via `cargo relega bench`"]
async fn t2_scale_100k_keyed_actors_eviction_and_zero_owners() {
    let mut t2 = run_t2_scale_and_eviction(100_000).await;
    t2.queue_waits.sort();
    assert_eq!(t2.peak_active_tasks, 100_000);
    assert_eq!(t2.after_evict_tasks, 1_000);
    assert_eq!(t2.final_tasks, 0);
    println!(
        "T2 scale (100,000 keyed relega_core::Actor mailboxes, 1,000 active x5 turns, 99,000 idle evicted): elapsed={}, turns={}, queue_wait p50/p95/p99={} / {} / {}, peak_queue_depth={}, tasks peak/after_evict/final={}/{}/{}, RSS peak/after_evict={}/{} KiB",
        fmt_ms(t2.active_elapsed),
        t2.turns_completed,
        fmt_ms(pct(&t2.queue_waits, 0.50)),
        fmt_ms(pct(&t2.queue_waits, 0.95)),
        fmt_ms(pct(&t2.queue_waits, 0.99)),
        t2.peak_queue_depth,
        t2.peak_active_tasks,
        t2.after_evict_tasks,
        t2.final_tasks,
        t2.rss_peak_kib,
        t2.rss_after_evict_kib,
    );
}
