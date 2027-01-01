//! Level 3 Deterministic Network & Crash-FS Simulation (`turmoil` + `CrashModelingClusterFs`).
//!
//! Runs real [`ClusterNode`] instances (mTLS 1.3, binary Wire v3, SWIM failure detection,
//! chunked `InstallSnapshot`, `ExternalDeliveryWorker`, `AutoMigrationController`, and DNS IP
//! churn) inside a single-threaded deterministic `turmoil` simulation backed by an explicit
//! page-cache + `fsync` barrier crash filesystem (`CrashModelingClusterFs`).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, ready};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use common::generate_cluster_pki;
use relega_cluster::{ChatKey, Command, NodeId, Outcome, Owner, ReplicaConfig};
use relega_cluster_net::{
    AutoMigrationConfig, AutoMigrationController, BoxedPeerStream, ClusterFs, ClusterNode,
    DeliveryId, DeliveryOutcome, DiskClaimLog, DnsDiscoveryConfig, EffectReceiver,
    ExternalDeliveryWorker, HostResolver, MigrationDecision, NodeConfig, NodeTlsMaterial,
    PeerListener, PeerState, PeerTransport, SeedEndpoint, TransportFuture, TriggerStatus,
    TurnSample,
};
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio::time::{Instant as TokioInstant, sleep};
use turmoil::{Builder as TurmoilBuilder, lookup, net as tnet};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(12);

// ============================================================================
// Crash-Modeling Page-Cache + fsync Barrier Filesystem (`ClusterFs`)
// ============================================================================

#[derive(Clone, Debug, Default)]
struct VirtualFile {
    /// Bytes currently visible to live reads (volatile OS page cache).
    page_cache: Vec<u8>,
    /// Bytes durably flushed past an `fsync` / `F_FULLFSYNC` barrier.
    durable_disk: Vec<u8>,
}

#[derive(Debug, Default)]
struct CrashFsInner {
    files: BTreeMap<PathBuf, VirtualFile>,
    sync_ops: u64,
    unsynced_writes: u64,
    power_cuts: u64,
    dirty_files_torn: u64,
}

/// Deterministic page-cache + `fsync` barrier filesystem implementing [`ClusterFs`].
///
/// Unflushed appends (`append_nosync`) mutate only `page_cache`. Simulated [`Self::power_cut`]
/// drops, truncates, zero-fills, or reorders ONLY the unflushed suffix (`page_cache` beyond
/// `durable_disk`) while strictly preserving every byte that crossed a `sync_data`,
/// `sync_durable`, `append_and_sync`, `truncate_and_sync`, or `atomic_write` barrier.
#[derive(Clone, Debug, Default)]
struct CrashModelingClusterFs {
    inner: Arc<Mutex<CrashFsInner>>,
}

impl CrashModelingClusterFs {
    fn new() -> Self {
        Self::default()
    }

    /// Simulate sudden power loss on this host's filesystem with deterministic `seed`.
    fn power_cut(&self, seed: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.power_cuts += 1;
        let mut state = seed ^ guard.power_cuts.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut torn = 0_u64;
        for file in guard.files.values_mut() {
            if file.page_cache != file.durable_disk {
                torn += 1;
                state = next_rand(state);
                let durable_len = file.durable_disk.len();
                let cache_len = file.page_cache.len();
                match state % 4 {
                    0 => {
                        // Complete loss of unflushed page cache back to last fsync barrier.
                        file.page_cache.clone_from(&file.durable_disk);
                    }
                    1 if cache_len > durable_len => {
                        // Partial torn prefix of the unflushed suffix.
                        let extra = cache_len - durable_len;
                        let keep = usize::try_from(next_rand(state) % (extra as u64)).unwrap_or(0);
                        file.page_cache.truncate(durable_len + keep);
                    }
                    2 if cache_len > durable_len => {
                        // Zero-filled preallocated extent tail (ext4/XFS/APFS power-loss artifact).
                        for byte in &mut file.page_cache[durable_len..] {
                            *byte = 0;
                        }
                    }
                    _ if cache_len > durable_len => {
                        // Truncated half-frame tail after durable prefix.
                        let keep = ((cache_len - durable_len) / 2).max(1);
                        file.page_cache.truncate(durable_len + keep);
                    }
                    _ => {
                        file.page_cache.clone_from(&file.durable_disk);
                    }
                }
                // After reboot, the torn on-disk image becomes the new durable baseline.
                file.durable_disk.clone_from(&file.page_cache);
            }
        }
        guard.dirty_files_torn += torn;
    }

    fn stats(&self) -> (u64, u64, u64, u64) {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        (
            g.sync_ops,
            g.unsynced_writes,
            g.power_cuts,
            g.dirty_files_torn,
        )
    }
}

const fn next_rand(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl ClusterFs for CrashModelingClusterFs {
    fn create_dir_all(&self, _dir: &Path) -> io::Result<()> {
        Ok(())
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.files
            .get(path)
            .map(|f| f.page_cache.clone())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.display().to_string()))
    }

    fn atomic_write(&self, _dir: &Path, path: &Path, data: &[u8], _seq: u64) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.sync_ops += 1;
        g.files.insert(
            path.to_path_buf(),
            VirtualFile {
                page_cache: data.to_vec(),
                durable_disk: data.to_vec(),
            },
        );
        Ok(())
    }

    fn append_nosync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.unsynced_writes += 1;
        let entry = g.files.entry(path.to_path_buf()).or_default();
        entry.page_cache.extend_from_slice(bytes);
        Ok(())
    }

    fn sync_data(&self, path: &Path) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.sync_ops += 1;
        if let Some(file) = g.files.get_mut(path) {
            file.durable_disk.clone_from(&file.page_cache);
        }
        Ok(())
    }

    fn sync_durable(&self, path: &Path) -> io::Result<()> {
        self.sync_data(path)
    }

    fn append_and_sync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.sync_ops += 1;
        let entry = g.files.entry(path.to_path_buf()).or_default();
        entry.page_cache.extend_from_slice(bytes);
        entry.durable_disk.clone_from(&entry.page_cache);
        Ok(())
    }

    fn truncate_and_sync(&self, path: &Path, len: u64) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.sync_ops += 1;
        let target_len = usize::try_from(len).unwrap_or(usize::MAX);
        if let Some(file) = g.files.get_mut(path) {
            file.page_cache.truncate(target_len);
            file.durable_disk.clone_from(&file.page_cache);
        }
        Ok(())
    }

    fn file_len(&self, path: &Path) -> io::Result<u64> {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.files
            .get(path)
            .map(|f| f.page_cache.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.display().to_string()))
    }

    fn exists(&self, path: &Path) -> bool {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.files.contains_key(path)
    }

    fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(g.files
            .keys()
            .filter(|p| p.parent() == Some(dir))
            .cloned()
            .collect())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.files.remove(path);
        Ok(())
    }
}

// ============================================================================
// Deterministic `turmoil` PeerTransport Adapter
// ============================================================================

struct TurmoilPeerListener {
    inner: tnet::TcpListener,
    advertised_addr: SocketAddr,
}

impl PeerListener for TurmoilPeerListener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.advertised_addr)
    }

    fn accept(&self) -> TransportFuture<'_, (BoxedPeerStream, SocketAddr)> {
        Box::pin(async move {
            let (stream, remote) = self.inner.accept().await?;
            Ok((Box::pin(stream) as BoxedPeerStream, remote))
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct TurmoilTransport {
    host_ip: IpAddr,
}

impl PeerTransport for TurmoilTransport {
    fn bind(&self, addr: SocketAddr) -> TransportFuture<'_, Box<dyn PeerListener>> {
        let host_ip = self.host_ip;
        Box::pin(async move {
            let inner = tnet::TcpListener::bind(("0.0.0.0", addr.port())).await?;
            let bound_port = inner.local_addr()?.port();
            let advertised_addr = SocketAddr::new(host_ip, bound_port);
            Ok(Box::new(TurmoilPeerListener {
                inner,
                advertised_addr,
            }) as Box<dyn PeerListener>)
        })
    }

    fn connect(&self, addr: SocketAddr) -> TransportFuture<'_, BoxedPeerStream> {
        Box::pin(async move {
            let stream = tnet::TcpStream::connect(addr).await?;
            Ok(Box::pin(stream) as BoxedPeerStream)
        })
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "turmoil test helper configures node identity, seeds, TLS, crash-FS, and shard list"
)]
fn turmoil_voter_config(
    cluster_id: &str,
    node_id: NodeId,
    port: u16,
    seeds: Vec<(NodeId, SocketAddr)>,
    tls: NodeTlsMaterial,
    fs: CrashModelingClusterFs,
    require_existing: bool,
    shards: Vec<usize>,
) -> NodeConfig {
    let host_ip = lookup(format!("node{node_id}"));
    let mut cfg = NodeConfig::voter(
        cluster_id,
        node_id,
        VOTERS,
        PathBuf::from(format!("/sim/node{node_id}")),
        tls,
    )
    .with_transport(Arc::new(TurmoilTransport { host_ip }))
    .with_fs(Arc::new(fs));
    cfg.shards = shards;
    cfg.listen_addr = SocketAddr::new(host_ip, port);
    cfg.seeds = seeds;
    cfg.require_existing_disk = require_existing;
    cfg.auto_compact_wal_entries = 12;
    cfg.swim_probe_interval = Duration::from_millis(80);
    cfg.swim_probe_timeout = Duration::from_millis(120);
    cfg.swim_suspicion_timeout = Duration::from_millis(260);
    cfg
}

fn seed_list(self_id: NodeId, ports: &[(NodeId, u16)]) -> Vec<(NodeId, SocketAddr)> {
    ports
        .iter()
        .filter(|&&(id, _)| id != self_id)
        .map(|&(id, port)| (id, SocketAddr::new(lookup(format!("node{id}")), port)))
        .collect()
}

// ============================================================================
// Test 1: Deterministic 3-Voter mTLS + SWIM + Partitions + Crash-FS Power Cut
// ============================================================================

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end deterministic turmoil simulation orchestrating partitions, SWIM suspicion, crash-FS power cuts, and recovery"
)]
fn run_turmoil_core_chaos_seed(seed: u64) {
    let pki = generate_cluster_pki("turmoil-core", &VOTERS);
    let ports: [(NodeId, u16); 3] = [(1, 9101), (2, 9102), (3, 9103)];
    let fs_map: BTreeMap<NodeId, CrashModelingClusterFs> = VOTERS
        .iter()
        .map(|&id| (id, CrashModelingClusterFs::new()))
        .collect();
    let boots_seen: Arc<Mutex<BTreeMap<NodeId, Vec<u64>>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let n3_boots = Arc::new(AtomicUsize::new(0));

    let phase_ready_for_crash = Arc::new(AtomicBool::new(false));
    let phase_n3_rebooted = Arc::new(AtomicBool::new(false));
    let n3_verified = Arc::new(AtomicBool::new(false));
    let test_done = Arc::new(AtomicBool::new(false));
    let done_notify = Arc::new(Notify::new());

    let mut sim = TurmoilBuilder::new()
        .rng_seed(seed)
        .enable_random_order()
        .simulation_duration(Duration::from_secs(90))
        .min_message_latency(Duration::from_millis(1))
        .max_message_latency(Duration::from_millis(10))
        .build();

    // Voter 1 (`sim.client` keeps simulation running until all assertions + node3 check complete).
    {
        let tls = pki[&1].clone();
        let fs = fs_map[&1].clone();
        let boots = Arc::clone(&boots_seen);
        let ready_crash = Arc::clone(&phase_ready_for_crash);
        let n3_up = Arc::clone(&phase_n3_rebooted);
        let n3_ok = Arc::clone(&n3_verified);
        let done = Arc::clone(&test_done);
        let notify = Arc::clone(&done_notify);
        sim.client("node1", async move {
            let seeds = seed_list(1, &ports);
            let cfg = turmoil_voter_config(
                "turmoil-core",
                1,
                9101,
                seeds,
                tls,
                fs,
                false,
                vec![0, 1, 2],
            );
            let node = ClusterNode::start(cfg).await?;
            boots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(1)
                .or_default()
                .push(node.worker().boot);

            // Wait for peers to finish initial mTLS handshakes.
            sleep(Duration::from_millis(250)).await;
            let key = ChatKey::entity(10, 42);
            let key_s1 = ChatKey::entity(11, 1);
            let key_s2 = ChatKey::entity(12, 1);

            // Phase A: Multi-shard (`0, 1, 2` via NodeGroupWal) pipelined writes + linearizable ReadIndex.
            for uid in 1..=10_i64 {
                let out = node
                    .propose(
                        0,
                        Command::enqueue(key.clone(), uid, format!("a-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?;
                assert_eq!(out, Outcome::Admitted(u64::try_from(uid).expect("pos")));
            }
            for uid in 1..=4_i64 {
                assert_eq!(
                    node.propose(
                        1,
                        Command::enqueue(key_s1.clone(), uid, format!("s1-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?,
                    Outcome::Admitted(u64::try_from(uid).expect("pos"))
                );
                assert_eq!(
                    node.propose(
                        2,
                        Command::enqueue(key_s2.clone(), uid, format!("s2-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?,
                    Outcome::Admitted(u64::try_from(uid).expect("pos"))
                );
            }
            let view_a = node
                .read_chat_quorum(0, key.clone(), DEADLINE)
                .await?
                .expect("chat present");
            assert_eq!(view_a.inbox.len(), 10);

            // Phase B: One-way asymmetric partition (`node1 -> node3` dropped) — quorum must hold!
            turmoil::partition_oneway("node1", "node3");
            for uid in 11..=15_i64 {
                let out = node
                    .propose(
                        0,
                        Command::enqueue(key.clone(), uid, format!("b-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?;
                assert_eq!(out, Outcome::Admitted(u64::try_from(uid).expect("pos")));
            }
            turmoil::repair_oneway("node1", "node3");

            // Phase C: Full partition isolating node3 -> SWIM must strictly reach `PeerState::Dead`
            // while majority [1, 2] compacts log past slot 12 (forcing chunked InstallSnapshot later!).
            turmoil::partition("node3", "node1");
            turmoil::partition("node3", "node2");
            for uid in 16..=20_i64 {
                let out = node
                    .propose(
                        0,
                        Command::enqueue(key.clone(), uid, format!("c-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?;
                assert!(matches!(out, Outcome::Admitted(_) | Outcome::Rejected(_)));
            }
            // Strictly assert SWIM completes full `Alive -> Suspect -> Dead` transition (NO weak fallback!).
            let mut saw_dead = false;
            for _ in 0..80 {
                if node
                    .peers()
                    .iter()
                    .any(|p| p.node_id == 3 && p.state == PeerState::Dead)
                {
                    saw_dead = true;
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
            assert!(
                saw_dead,
                "seed={seed}: SWIM must strictly transition isolated node3 to PeerState::Dead"
            );

            // Compact shard 0 on node1 so rebooted node3 must catch up via chunked InstallSnapshot!
            let meta = node.local_shard_meta(0).await?;
            if meta.1 > 4 {
                let _ = node.compact_shard(0, meta.1 - 2, DEADLINE).await;
            }

            // Signal outer driver to execute abrupt crash + CrashFs::power_cut + bounce on node3!
            ready_crash.store(true, Ordering::SeqCst);
            while !n3_up.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(30)).await;
            }
            turmoil::repair("node3", "node1");
            turmoil::repair("node3", "node2");

            // Phase D: Post-power-cut commits across ALL 3 shards + SWIM Dead -> Alive refutation!
            let key2 = ChatKey::entity(10, 43);
            for uid in 1..=4_i64 {
                let out = node
                    .propose(
                        0,
                        Command::enqueue(key2.clone(), uid, format!("d-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?;
                assert_eq!(out, Outcome::Admitted(u64::try_from(uid).expect("pos")));
            }
            assert_eq!(
                node.propose(
                    1,
                    Command::enqueue(key_s1.clone(), 5, b"s1-post".to_vec()),
                    DEADLINE,
                )
                .await?,
                Outcome::Admitted(5)
            );
            assert_eq!(
                node.propose(
                    2,
                    Command::enqueue(key_s2.clone(), 5, b"s2-post".to_vec()),
                    DEADLINE,
                )
                .await?,
                Outcome::Admitted(5)
            );

            let mut saw_alive_again = false;
            for _ in 0..60 {
                if node
                    .peers()
                    .iter()
                    .any(|p| p.node_id == 3 && p.state == PeerState::Alive && p.boot_id >= 2)
                {
                    saw_alive_again = true;
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
            assert!(
                saw_alive_again,
                "seed={seed}: SWIM must refute Dead->Alive with boot_id >= 2 after node3 reboot"
            );

            done.store(true, Ordering::SeqCst);
            notify.notify_waiters();
            for _ in 0..80 {
                if n3_ok.load(Ordering::SeqCst) {
                    break;
                }
                sleep(Duration::from_millis(25)).await;
            }
            assert!(
                n3_ok.load(Ordering::SeqCst),
                "seed={seed}: node3 must verify catch-up"
            );
            node.shutdown().await;
            Ok(())
        });
    }

    // Voter 2: stays up throughout to maintain majority quorum.
    {
        let tls = pki[&2].clone();
        let fs = fs_map[&2].clone();
        let done = Arc::clone(&test_done);
        let notify = Arc::clone(&done_notify);
        sim.host("node2", move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            async move {
                let seeds = seed_list(2, &ports);
                let cfg = turmoil_voter_config(
                    "turmoil-core",
                    2,
                    9102,
                    seeds,
                    tls,
                    fs,
                    false,
                    vec![0, 1, 2],
                );
                let node = ClusterNode::start(cfg).await?;
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(150)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Voter 3: crashes abruptly, suffers `power_cut` on its CrashModelingClusterFs, and reboots
    // with `require_existing_disk = true` verifying monotonic boot_id + catch-up convergence!
    {
        let tls = pki[&3].clone();
        let fs = fs_map[&3].clone();
        let boots = Arc::clone(&boots_seen);
        let boot_counter = Arc::clone(&n3_boots);
        let n3_ok = Arc::clone(&n3_verified);
        let done = Arc::clone(&test_done);
        let notify = Arc::clone(&done_notify);
        sim.host("node3", move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let boots = Arc::clone(&boots);
            let boot_counter = Arc::clone(&boot_counter);
            let n3_ok = Arc::clone(&n3_ok);
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            async move {
                let attempt = boot_counter.fetch_add(1, Ordering::SeqCst);
                let require_existing = attempt > 0;
                let seeds = seed_list(3, &ports);
                let cfg = turmoil_voter_config(
                    "turmoil-core",
                    3,
                    9103,
                    seeds,
                    tls,
                    fs,
                    require_existing,
                    vec![0, 1, 2],
                );
                let node = ClusterNode::start(cfg).await?;
                boots
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(3)
                    .or_default()
                    .push(node.worker().boot);
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                // Verify rebooted voter 3 caught up completely on ALL 3 NodeGroupWal shards after power_cut!
                let key2 = ChatKey::entity(10, 43);
                let key_s1 = ChatKey::entity(11, 1);
                let key_s2 = ChatKey::entity(12, 1);
                let mut caught_up = false;
                for _ in 0..80 {
                    let ok0 = node
                        .local_chat_view(0, key2.clone())
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|v| v.inbox.len() == 4);
                    let ok1 = node
                        .local_chat_view(1, key_s1.clone())
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|v| v.inbox.len() == 5);
                    let ok2 = node
                        .local_chat_view(2, key_s2.clone())
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|v| v.inbox.len() == 5);
                    if ok0 && ok1 && ok2 {
                        caught_up = true;
                        break;
                    }
                    sleep(Duration::from_millis(25)).await;
                }
                assert!(
                    caught_up,
                    "seed={seed}: rebooted node3 failed to converge across all 3 NodeGroupWal shards after power_cut"
                );
                n3_ok.store(true, Ordering::SeqCst);
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Step the single-threaded turmoil simulator, triggering abrupt crash + power_cut + bounce!
    let mut crashed_once = false;
    loop {
        if !crashed_once && phase_ready_for_crash.load(Ordering::SeqCst) {
            crashed_once = true;
            sim.crash("node3");
            fs_map[&3].power_cut(seed);
            sim.bounce("node3");
            phase_n3_rebooted.store(true, Ordering::SeqCst);
        }
        let finished = sim.step().expect("turmoil step");
        if finished || test_done.load(Ordering::SeqCst) {
            // Let shutdown drain cleanly for a few ticks.
            for _ in 0..60 {
                if sim.step().expect("drain step") {
                    break;
                }
            }
            break;
        }
    }

    assert!(crashed_once, "seed={seed}: must execute crash + power_cut");
    assert!(
        test_done.load(Ordering::SeqCst),
        "seed={seed}: simulation must finish"
    );
    let n3_boot_history = boots_seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&3)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        n3_boot_history,
        vec![1, 2],
        "seed={seed}: node3 boot_id must advance monotonically across power_cut"
    );
    let (syncs, _, cuts, _) = fs_map[&3].stats();
    assert!(
        syncs > 0 && cuts == 1,
        "seed={seed}: crash-FS must record syncs and power_cut"
    );
}

#[test]
fn turmoil_3_voter_mtls_swim_partitions_and_crash_fs_power_cut() {
    for seed in [11_u64, 42, 99, 2026] {
        run_turmoil_core_chaos_seed(seed);
    }
}

// ============================================================================
// Test 2: ExternalDeliveryWorker + AutoMigrationController + DNS IP Churn
// ============================================================================

#[derive(Debug)]
struct DynamicDnsResolver {
    table: Arc<Mutex<BTreeMap<String, Vec<SocketAddr>>>>,
}

impl HostResolver for DynamicDnsResolver {
    fn resolve(
        &self,
        host: &str,
        _port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + '_>> {
        let host = host.to_owned();
        let table = Arc::clone(&self.table);
        Box::pin(async move {
            let addrs = table
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&host)
                .cloned()
                .unwrap_or_default();
            if addrs.is_empty() {
                Err(String::from("no dns record"))
            } else {
                Ok(addrs)
            }
        })
    }
}

#[derive(Default)]
struct AuditReceiver {
    delivered_non_idempotent: Mutex<Vec<DeliveryId>>,
    fail_first_429: AtomicBool,
    calls: AtomicU64,
}

impl EffectReceiver for AuditReceiver {
    fn supports_dedup(&self) -> bool {
        false
    }

    fn deliver(
        &self,
        id: DeliveryId,
        _payload: &[u8],
    ) -> impl Future<Output = DeliveryOutcome> + Send {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 && self.fail_first_429.swap(false, Ordering::SeqCst) {
            return ready(DeliveryOutcome::Rejected(String::from("429 rate limited")));
        }
        self.delivered_non_idempotent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(id);
        ready(DeliveryOutcome::Confirmed)
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "single-threaded turmoil scenario verifying DNS IP churn, ExternalDeliveryWorker 0-duplicate failover, and AutoMigrationController handoff"
)]
fn turmoil_delivery_worker_automigration_and_dns_ip_churn() {
    let pki = generate_cluster_pki("turmoil-ops", &[1, 2, 3, 4]);
    let dns_table: Arc<Mutex<BTreeMap<String, Vec<SocketAddr>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let receiver = Arc::new(AuditReceiver {
        delivered_non_idempotent: Mutex::new(Vec::new()),
        fail_first_429: AtomicBool::new(true),
        calls: AtomicU64::new(0),
    });
    let done = Arc::new(AtomicBool::new(false));
    let done_notify = Arc::new(Notify::new());
    let dns_churn_ready = Arc::new(AtomicBool::new(false));
    let dns_churn_done = Arc::new(AtomicBool::new(false));
    let drain_worker4_ready = Arc::new(AtomicBool::new(false));
    let drain_worker4_done = Arc::new(AtomicBool::new(false));

    let mut sim = TurmoilBuilder::new()
        .rng_seed(777)
        .enable_random_order()
        .simulation_duration(Duration::from_secs(90))
        .min_message_latency(Duration::from_millis(1))
        .max_message_latency(Duration::from_millis(6))
        .build();

    let fs_n3 = CrashModelingClusterFs::new();

    // Node 1 (`sim.client`): voter + ExternalDeliveryWorker + AutoMigrationController + DNS refresh client.
    {
        let tls = pki[&1].clone();
        let dns = Arc::clone(&dns_table);
        let recv = Arc::clone(&receiver);
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        let churn_ready = Arc::clone(&dns_churn_ready);
        let churn_done = Arc::clone(&dns_churn_done);
        let drain_ready = Arc::clone(&drain_worker4_ready);
        let drain_done = Arc::clone(&drain_worker4_done);
        sim.client("node1", async move {
            let ip1 = lookup("node1");
            let ip2 = lookup("node2");
            let initial_peer3_ip = lookup("node3a");
            let ip4 = lookup("node4");
            dns.lock().unwrap_or_else(PoisonError::into_inner).insert(
                "peer3.cluster.local".into(),
                vec![SocketAddr::new(initial_peer3_ip, 9203)],
            );

            let mut cfg = turmoil_voter_config(
                "turmoil-ops",
                1,
                9201,
                vec![
                    (2, SocketAddr::new(ip2, 9202)),
                    (4, SocketAddr::new(ip4, 9204)),
                ],
                tls,
                CrashModelingClusterFs::new(),
                false,
                vec![0],
            )
            .with_host_resolver(Arc::new(DynamicDnsResolver {
                table: Arc::clone(&dns),
            }))
            .with_seed_endpoints([(
                3,
                SeedEndpoint::HostPort {
                    host: "peer3.cluster.local".into(),
                    port: 9203,
                },
            )])
            .with_dns_discovery(DnsDiscoveryConfig {
                startup_retries: 2,
                startup_retry_delay: Duration::from_millis(50),
                refresh_interval: Duration::from_millis(120),
            });
            cfg.listen_addr = SocketAddr::new(ip1, 9201);
            let node = ClusterNode::start(cfg).await?;
            sleep(Duration::from_millis(300)).await;

            // 1. Produce non-idempotent outbox intent + deliver via ExternalDeliveryWorker
            //    (first attempt returns HTTP 429 Rejected -> must cleanly retry without Unknown!).
            let key = ChatKey::entity(55, 1);
            assert_eq!(
                node.propose(
                    0,
                    Command::enqueue(key.clone(), 1, b"pay".to_vec()),
                    DEADLINE
                )
                .await?,
                Outcome::Admitted(1)
            );
            let Outcome::Owned(o1) = node
                .propose(
                    0,
                    Command::Claim {
                        key: key.clone(),
                        worker: node.worker(),
                    },
                    DEADLINE,
                )
                .await?
            else {
                panic!("expected Owned");
            };
            let Outcome::Begun(ticket) = node
                .propose(
                    0,
                    Command::Begin {
                        key: key.clone(),
                        owner: o1,
                        seq: 1,
                    },
                    DEADLINE,
                )
                .await?
            else {
                panic!("expected Begun");
            };
            assert_eq!(
                node.propose(
                    0,
                    Command::Finish {
                        ticket,
                        snapshot: b"snap-1".to_vec(),
                        intents: vec![b"charge-100".to_vec()],
                    },
                    DEADLINE,
                )
                .await?,
                Outcome::Finished
            );

            let claim_dir = TempDir::new()?;
            let delivery_worker =
                ExternalDeliveryWorker::new(DiskClaimLog::open(claim_dir.path())?);
            let r1 = delivery_worker
                .dispatch_head(&node, 0, key.clone(), o1, recv.as_ref(), DEADLINE)
                .await?;
            assert_eq!(
                r1, None,
                "first 429 Rejected must release claim cleanly without Unknown"
            );
            let r2 = delivery_worker
                .dispatch_head(&node, 0, key.clone(), o1, recv.as_ref(), DEADLINE)
                .await?;
            assert!(
                r2.is_some(),
                "retry after 429 Rejected must succeed and ack"
            );
            // Repeated call after Ack is a no-op (zero duplicate non-idempotent delivery!).
            let r3 = delivery_worker
                .dispatch_head(&node, 0, key.clone(), o1, recv.as_ref(), DEADLINE)
                .await?;
            assert_eq!(r3, None);

            // 2. Live AutoMigrationController handoff from voter 1 -> worker 4 over turmoil!
            let ctrl = AutoMigrationController::new(AutoMigrationConfig {
                enabled: true,
                cpu_overload_threshold: Duration::from_millis(5),
                sustained_window: Duration::from_millis(20),
                min_overloaded_samples: 2,
                cooldown: Duration::from_millis(100),
                required_capability: Some("gpu/v1".into()),
                ..AutoMigrationConfig::default()
            });
            let now = TokioInstant::now();
            ctrl.record_turn(
                &key,
                1,
                TurnSample {
                    cpu_duration: Duration::from_millis(25),
                    external_io_duration: Duration::ZERO,
                    queue_wait: Duration::from_millis(15),
                    snapshot_bytes: 64,
                    observed_at: now,
                },
            );
            sleep(Duration::from_millis(30)).await;
            ctrl.record_turn(
                &key,
                1,
                TurnSample {
                    cpu_duration: Duration::from_millis(25),
                    external_io_duration: Duration::ZERO,
                    queue_wait: Duration::from_millis(15),
                    snapshot_bytes: 64,
                    observed_at: TokioInstant::now(),
                },
            );
            assert_eq!(
                ctrl.evaluate(&key, 1, TokioInstant::now()),
                TriggerStatus::ReadyToMigrate
            );
            let decision = ctrl
                .try_migrate(&node, 0, key.clone(), o1, "55/1", |_| true)
                .await?;
            assert!(
                matches!(
                    decision,
                    MigrationDecision::Migrated {
                        to: Owner { worker, .. },
                        ..
                    } if worker.node == 4
                ),
                "expected AutoMigrationController handoff to gpu worker 4, got {decision:?}"
            );

            // 2b. Verify NodeRole::Worker `graceful_drain` hands off ownership off worker 4!
            drain_ready.store(true, Ordering::SeqCst);
            while !drain_done.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(25)).await;
            }
            let after_drain = node
                .read_chat_quorum(0, key.clone(), DEADLINE)
                .await?
                .expect("chat present after worker drain");
            assert!(
                after_drain.owner.is_some_and(|o| o.0 != 4),
                "worker 4 graceful_drain must move ownership off node 4, got {:?}",
                after_drain.owner
            );

            // 3. Trigger DNS IP churn for voter 3 (`node3a -> node3b`) and verify reconnect!
            churn_ready.store(true, Ordering::SeqCst);
            while !churn_done.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(30)).await;
            }
            let rescheduled_peer3_ip = lookup("node3b");
            dns.lock().unwrap_or_else(PoisonError::into_inner).insert(
                "peer3.cluster.local".into(),
                vec![SocketAddr::new(rescheduled_peer3_ip, 9203)],
            );
            // Wait for periodic DNS refresh loop to pick up the new IP and reconnect!
            let mut reconnected_new_ip = false;
            for _ in 0..40 {
                if node.peers().iter().any(|p| {
                    p.node_id == 3 && p.addr == SocketAddr::new(rescheduled_peer3_ip, 9203)
                }) {
                    reconnected_new_ip = true;
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
            assert!(
                reconnected_new_ip,
                "DNS refresh must detect peer3 IP change to node3b and reconnect"
            );
            assert_eq!(
                node.propose(
                    0,
                    Command::enqueue(key.clone(), 2, b"after-dns-churn".to_vec()),
                    DEADLINE,
                )
                .await?,
                Outcome::Admitted(2)
            );

            done.store(true, Ordering::SeqCst);
            notify.notify_waiters();
            sleep(Duration::from_millis(150)).await;
            node.shutdown().await;
            Ok(())
        });
    }

    // Node 2: steady voter.
    {
        let tls = pki[&2].clone();
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        sim.host("node2", move || {
            let tls = tls.clone();
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            async move {
                let seeds = vec![(1, SocketAddr::new(lookup("node1"), 9201))];
                let cfg = turmoil_voter_config(
                    "turmoil-ops",
                    2,
                    9202,
                    seeds,
                    tls,
                    CrashModelingClusterFs::new(),
                    false,
                    vec![0],
                );
                let node = ClusterNode::start(cfg).await?;
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(100)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Node 3a: initial pod IP for voter 3 (stopped when DNS IP churn migrates pod to node3b).
    {
        let tls = pki[&3].clone();
        let fs = fs_n3.clone();
        let churn_ready = Arc::clone(&dns_churn_ready);
        sim.host("node3a", move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let churn_ready = Arc::clone(&churn_ready);
            async move {
                let host_ip = lookup("node3a");
                let mut cfg =
                    NodeConfig::voter("turmoil-ops", 3, VOTERS, PathBuf::from("/sim/node3"), tls)
                        .with_transport(Arc::new(TurmoilTransport { host_ip }))
                        .with_fs(Arc::new(fs));
                cfg.listen_addr = SocketAddr::new(host_ip, 9203);
                cfg.seeds = vec![(1, SocketAddr::new(lookup("node1"), 9201))];
                let node = ClusterNode::start(cfg).await?;
                while !churn_ready.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(30)).await;
                }
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Node 3b: rescheduled pod IP for voter 3 mounting the SAME persistent volume after power_cut!
    {
        let tls = pki[&3].clone();
        let fs = fs_n3.clone();
        let churn_ready = Arc::clone(&dns_churn_ready);
        let churn_done = Arc::clone(&dns_churn_done);
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        sim.host("node3b", move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let churn_ready = Arc::clone(&churn_ready);
            let churn_done = Arc::clone(&churn_done);
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            async move {
                while !churn_ready.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(30)).await;
                }
                sleep(Duration::from_millis(60)).await;
                fs.power_cut(777);
                let host_ip = lookup("node3b");
                let mut cfg =
                    NodeConfig::voter("turmoil-ops", 3, VOTERS, PathBuf::from("/sim/node3"), tls)
                        .with_transport(Arc::new(TurmoilTransport { host_ip }))
                        .with_fs(Arc::new(fs));
                cfg.listen_addr = SocketAddr::new(host_ip, 9203);
                cfg.require_existing_disk = true;
                cfg.seeds = vec![
                    (1, SocketAddr::new(lookup("node1"), 9201)),
                    (2, SocketAddr::new(lookup("node2"), 9202)),
                ];
                let node = ClusterNode::start(cfg).await?;
                churn_done.store(true, Ordering::SeqCst);
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(100)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Node 4: non-voting worker advertising `gpu/v1` capability for AutoMigrationController
    // handoff AND executing `graceful_drain` for NodeRole::Worker verification!
    {
        let tls = pki[&4].clone();
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        let drain_ready = Arc::clone(&drain_worker4_ready);
        let drain_done = Arc::clone(&drain_worker4_done);
        sim.host("node4", move || {
            let tls = tls.clone();
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            let drain_ready = Arc::clone(&drain_ready);
            let drain_done = Arc::clone(&drain_done);
            async move {
                let host_ip = lookup("node4");
                let mut cfg =
                    NodeConfig::worker("turmoil-ops", 4, VOTERS, PathBuf::from("/sim/node4"), tls)
                        .with_transport(Arc::new(TurmoilTransport { host_ip }))
                        .with_fs(Arc::new(CrashModelingClusterFs::new()));
                cfg.listen_addr = SocketAddr::new(host_ip, 9204);
                cfg.capabilities = vec!["gpu/v1".into()];
                cfg.initial_free_capacity = 500;
                cfg.seeds = vec![
                    (1, SocketAddr::new(lookup("node1"), 9201)),
                    (2, SocketAddr::new(lookup("node2"), 9202)),
                ];
                let node = ClusterNode::start(cfg).await?;
                while !drain_ready.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(25)).await;
                }
                let report = node.graceful_drain(DEADLINE).await;
                assert!(
                    !report.timed_out
                        && report.remaining_owned_chats == 0
                        && report.chats_handed_off >= 1,
                    "worker graceful_drain must hand off owned entity cleanly, got {report:?}"
                );
                drain_done.store(true, Ordering::SeqCst);
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(100)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    sim.run().expect("turmoil ops simulation");
    assert!(done.load(Ordering::SeqCst));
    let delivered = receiver
        .delivered_non_idempotent
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let unique: BTreeSet<DeliveryId> = delivered.iter().cloned().collect();
    assert_eq!(
        delivered.len(),
        1,
        "must deliver non-idempotent effect exactly once"
    );
    assert_eq!(unique.len(), 1, "0 duplicate non-idempotent deliveries");
}

// ============================================================================
// Test 3: Deterministic `PreVote` Partition-Heal Protection & True Follower Reads
// ============================================================================

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies PreVote prevents ballot disruption on partition heal and True Follower Reads serve linearizable state with 0 follower WAL writes"
)]
fn turmoil_pre_vote_and_true_follower_reads() {
    let pki = generate_cluster_pki("turmoil-pv-fr", &VOTERS);
    let ports: [(NodeId, u16); 3] = [(1, 9401), (2, 9402), (3, 9403)];
    let done = Arc::new(AtomicBool::new(false));
    let done_notify = Arc::new(Notify::new());
    let follower_reads_ready = Arc::new(AtomicBool::new(false));
    let follower_reads_ok = Arc::new(AtomicBool::new(false));
    let n3_isolated = Arc::new(AtomicBool::new(false));

    let mut sim = TurmoilBuilder::new()
        .rng_seed(909)
        .enable_random_order()
        .simulation_duration(Duration::from_secs(90))
        .min_message_latency(Duration::from_millis(1))
        .max_message_latency(Duration::from_millis(5))
        .build();

    let pv_cfg = ReplicaConfig {
        enable_pre_vote: true,
        leader_lease_ticks: Some(8),
        ..ReplicaConfig::default()
    };

    // Node 1: steady leader.
    {
        let tls = pki[&1].clone();
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        let fr_ready = Arc::clone(&follower_reads_ready);
        let fr_ok = Arc::clone(&follower_reads_ok);
        let n3_iso = Arc::clone(&n3_isolated);
        sim.client("node1", async move {
            let seeds = seed_list(1, &ports);
            let mut cfg = turmoil_voter_config(
                "turmoil-pv-fr",
                1,
                9401,
                seeds,
                tls,
                CrashModelingClusterFs::new(),
                false,
                vec![0],
            )
            .with_replica_config(pv_cfg);
            cfg.auto_compact_wal_entries = 0;
            let node = ClusterNode::start(cfg).await?;
            sleep(Duration::from_millis(250)).await;

            let key = ChatKey::entity(70, 1);
            for uid in 1..=6_i64 {
                assert_eq!(
                    node.propose(
                        0,
                        Command::enqueue(key.clone(), uid, format!("pv-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?,
                    Outcome::Admitted(u64::try_from(uid).expect("pos"))
                );
            }
            let leader_changes_before = node.metrics_snapshot().leader_changes_total;

            // Trigger True Follower Reads on follower node 2!
            fr_ready.store(true, Ordering::SeqCst);
            for _ in 0..80 {
                if fr_ok.load(Ordering::SeqCst) {
                    break;
                }
                sleep(Duration::from_millis(25)).await;
            }
            assert!(
                fr_ok.load(Ordering::SeqCst),
                "follower node 2 must complete zero-WAL True Follower Reads"
            );

            // Partition voter 3, advance writes on [1, 2], let voter 3 attempt isolated PreVote,
            // then heal and verify leader 1 was NEVER disrupted!
            turmoil::partition("node3", "node1");
            turmoil::partition("node3", "node2");
            n3_iso.store(true, Ordering::SeqCst);
            for uid in 7..=10_i64 {
                assert_eq!(
                    node.propose(
                        0,
                        Command::enqueue(key.clone(), uid, format!("pv-{uid}").into_bytes()),
                        DEADLINE,
                    )
                    .await?,
                    Outcome::Admitted(u64::try_from(uid).expect("pos"))
                );
            }
            sleep(Duration::from_millis(400)).await;
            turmoil::repair("node3", "node1");
            turmoil::repair("node3", "node2");
            sleep(Duration::from_millis(400)).await;

            // Leader 1 must still serve writes cleanly without leader churn!
            assert_eq!(
                node.propose(
                    0,
                    Command::enqueue(key.clone(), 11, b"pv-post-heal".to_vec()),
                    DEADLINE,
                )
                .await?,
                Outcome::Admitted(11)
            );
            let leader_changes_after = node.metrics_snapshot().leader_changes_total;
            assert_eq!(
                leader_changes_after, leader_changes_before,
                "PreVote + lease holdoff must prevent returning partitioned voter 3 from disrupting live leader 1"
            );

            done.store(true, Ordering::SeqCst);
            notify.notify_waiters();
            sleep(Duration::from_millis(100)).await;
            node.shutdown().await;
            Ok(())
        });
    }

    // Node 2: follower verifying zero-WAL True Follower Reads!
    {
        let tls = pki[&2].clone();
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        let fr_ready = Arc::clone(&follower_reads_ready);
        let fr_ok = Arc::clone(&follower_reads_ok);
        sim.host("node2", move || {
            let tls = tls.clone();
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            let fr_ready = Arc::clone(&fr_ready);
            let fr_ok = Arc::clone(&fr_ok);
            async move {
                let seeds = seed_list(2, &ports);
                let mut cfg = turmoil_voter_config(
                    "turmoil-pv-fr",
                    2,
                    9402,
                    seeds,
                    tls,
                    CrashModelingClusterFs::new(),
                    false,
                    vec![0],
                )
                .with_replica_config(pv_cfg);
                cfg.auto_compact_wal_entries = 0;
                let node = ClusterNode::start(cfg).await?;
                while !fr_ready.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(25)).await;
                }
                let (_, app_before, sync_before) = node.shard_disk_stats(0).expect("stats");
                let key = ChatKey::entity(70, 1);
                for _ in 0..5 {
                    let view = node
                        .read_chat_quorum(0, key.clone(), DEADLINE)
                        .await?
                        .expect("follower read view");
                    assert_eq!(view.inbox.len(), 6);
                }
                let (_, app_after, sync_after) = node.shard_disk_stats(0).expect("stats");
                assert_eq!(
                    app_after.saturating_sub(app_before),
                    0,
                    "True Follower Read must perform 0 WAL appends on follower"
                );
                assert_eq!(
                    sync_after.saturating_sub(sync_before),
                    0,
                    "True Follower Read must perform 0 WAL syncs on follower"
                );
                fr_ok.store(true, Ordering::SeqCst);
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(100)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Node 3: partitioned follower that attempts local proposals while isolated and then heals!
    {
        let tls = pki[&3].clone();
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        let n3_iso = Arc::clone(&n3_isolated);
        sim.host("node3", move || {
            let tls = tls.clone();
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            let n3_iso = Arc::clone(&n3_iso);
            async move {
                let seeds = seed_list(3, &ports);
                let mut cfg = turmoil_voter_config(
                    "turmoil-pv-fr",
                    3,
                    9403,
                    seeds,
                    tls,
                    CrashModelingClusterFs::new(),
                    false,
                    vec![0],
                )
                .with_replica_config(pv_cfg);
                cfg.auto_compact_wal_entries = 0;
                let node = ClusterNode::start(cfg).await?;
                while !n3_iso.load(Ordering::SeqCst) {
                    sleep(Duration::from_millis(25)).await;
                }
                // Attempt a short-deadline local proposal while isolated -> triggers PreVote rounds!
                let _ = node
                    .propose(0, Command::Barrier, Duration::from_millis(300))
                    .await;
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(100)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    sim.run().expect("turmoil pre_vote + follower reads");
    assert!(done.load(Ordering::SeqCst));
}
