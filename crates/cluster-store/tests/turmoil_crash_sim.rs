//! Level 3 Multi-Seed Deterministic Bifrost (`redb` + `ClusterDurableHost` + Split/Merge + Saga +
//! Compaction + `WalBackedCheckpoint` + PITR) Unified Crash-FS Simulation.
//!
//! Shares a single page-cache + `fsync` barrier storage model implementing BOTH
//! [`relega_cluster_net::ClusterFs`] (for Paxos WAL/snapshots & `StripedGroupWal`) AND
//! [`redb::StorageBackend`] (for per-shard ACID `redb::Database` files, including dynamically
//! created shards via `with_backend_factory`) inside single-threaded deterministic `turmoil`.
//!
//! Override seed count via `RELEGA_TURMOIL_SEEDS` (default `32` in PR / `256` in nightly).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use redb::{BackendError, StorageBackend};
use relega_cluster::NodeId;
use relega_cluster_net::{
    BoxedPeerStream, ClusterFs, ClusterNode, NodeConfig, NodeTlsMaterial, OpaqueStateEngine,
    PeerListener, PeerTransport, TransportFuture,
};
use relega_cluster_store::protocol::{DurableQuery, DurableQueryReply};
use relega_cluster_store::{
    ArchiveManager, ClusterDurableHost, CrossShardTransfer, DurableSagaCoordinator,
    InMemoryArchiveStore, LedgerAccountClient, LedgerOp, ManagedVoterHandle, MetadataClient,
    OnlineShardManager, RedbDurabilityMode, RedbShardStore, ShardDescriptor,
};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{AdmitRequest, DurableHost, SystemClock, TurnCommit, TurnCommitKind};
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio::time::sleep;
use turmoil::{Builder as TurmoilBuilder, lookup, net as tnet};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(12);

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

fn generate_pki(cluster: &str, node_ids: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
    let ca_key = KeyPair::generate().expect("ca key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, format!("{cluster}-ca"));
    ca_params.distinguished_name = ca_dn;
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let ca_der = ca_cert.der().to_vec();
    let issuer = Issuer::new(ca_params, ca_key);

    let mut out = BTreeMap::new();
    for &id in node_ids {
        let key = KeyPair::generate().expect("leaf key");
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

// ============================================================================
// Unified Page-Cache + fsync Barrier Store (`ClusterFs` + `redb::StorageBackend`)
// ============================================================================

#[derive(Clone, Debug, Default)]
struct DualBufferFile {
    page_cache: Vec<u8>,
    durable_disk: Vec<u8>,
}

#[derive(Debug, Default)]
struct UnifiedCrashFsInner {
    files: BTreeMap<PathBuf, DualBufferFile>,
    power_cuts: u64,
    redb_syncs: u64,
    wal_syncs: u64,
}

#[derive(Clone, Debug, Default)]
struct UnifiedCrashFs {
    inner: Arc<Mutex<UnifiedCrashFsInner>>,
}

impl UnifiedCrashFs {
    fn new() -> Self {
        Self::default()
    }

    fn redb_backend(&self, path: PathBuf) -> CrashRedbBackend {
        CrashRedbBackend {
            fs: self.clone(),
            path,
        }
    }

    /// Simulate sudden power loss across BOTH Paxos WAL files and `redb` database files:
    /// rolls back every byte written to `page_cache` after the last `sync_data`/`sync_durable`!
    fn power_cut(&self, seed: u64) {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.power_cuts += 1;
        let mut state = seed ^ g.power_cuts.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for (path, file) in &mut g.files {
            if file.page_cache != file.durable_disk {
                let is_wal = path.extension().and_then(|e| e.to_str()) == Some("wal");
                if is_wal && file.page_cache.len() > file.durable_disk.len() {
                    state = splitmix(state);
                    let dlen = file.durable_disk.len();
                    if state.is_multiple_of(2) {
                        for b in &mut file.page_cache[dlen..] {
                            *b = 0;
                        }
                    } else {
                        let keep = ((file.page_cache.len() - dlen) / 2).max(1);
                        file.page_cache.truncate(dlen + keep);
                    }
                } else {
                    file.page_cache.clone_from(&file.durable_disk);
                }
                file.durable_disk.clone_from(&file.page_cache);
            }
        }
    }

    fn sync_counts(&self) -> (u64, u64, u64) {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        (g.wal_syncs, g.redb_syncs, g.power_cuts)
    }

    fn existing_redb_shards(&self, node_id: NodeId) -> Vec<usize> {
        let prefix = format!("/sim/n{node_id}/shard_");
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut shards = BTreeSet::new();
        for path in g.files.keys() {
            let s = path.to_string_lossy();
            if let Some(rest) = s.strip_prefix(&prefix)
                && let Some(num) = rest.strip_suffix(".redb")
                && let Ok(id) = num.parse::<usize>()
            {
                shards.insert(id);
            }
        }
        shards.into_iter().collect()
    }
}

const fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl ClusterFs for UnifiedCrashFs {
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
        g.wal_syncs += 1;
        g.files.insert(
            path.to_path_buf(),
            DualBufferFile {
                page_cache: data.to_vec(),
                durable_disk: data.to_vec(),
            },
        );
        Ok(())
    }

    fn append_nosync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = g.files.entry(path.to_path_buf()).or_default();
        entry.page_cache.extend_from_slice(bytes);
        Ok(())
    }

    fn sync_data(&self, path: &Path) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.wal_syncs += 1;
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
        g.wal_syncs += 1;
        let entry = g.files.entry(path.to_path_buf()).or_default();
        entry.page_cache.extend_from_slice(bytes);
        entry.durable_disk.clone_from(&entry.page_cache);
        Ok(())
    }

    fn truncate_and_sync(&self, path: &Path, len: u64) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.wal_syncs += 1;
        let target = usize::try_from(len).unwrap_or(usize::MAX);
        if let Some(file) = g.files.get_mut(path) {
            file.page_cache.truncate(target);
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
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .files
            .contains_key(path)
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

#[derive(Debug)]
struct CrashRedbBackend {
    fs: UnifiedCrashFs,
    path: PathBuf,
}

impl StorageBackend for CrashRedbBackend {
    fn len(&self) -> Result<u64, BackendError> {
        let g = self.fs.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(g.files
            .get(&self.path)
            .map_or(0, |f| f.page_cache.len() as u64))
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
        let g = self.fs.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(file) = g.files.get(&self.path) else {
            return Err(BackendError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "redb file missing",
            )));
        };
        let start = usize::try_from(offset)
            .map_err(|_| BackendError::Io(io::Error::new(io::ErrorKind::InvalidInput, "offset")))?;
        let end = start.checked_add(out.len()).ok_or_else(|| {
            BackendError::Io(io::Error::new(io::ErrorKind::InvalidInput, "overflow"))
        })?;
        if end > file.page_cache.len() {
            return Err(BackendError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "read beyond eof",
            )));
        }
        out.copy_from_slice(&file.page_cache[start..end]);
        Ok(())
    }

    fn set_len(&self, len: u64) -> Result<(), BackendError> {
        let mut g = self.fs.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let target = usize::try_from(len)
            .map_err(|_| BackendError::Io(io::Error::new(io::ErrorKind::InvalidInput, "len")))?;
        let entry = g.files.entry(self.path.clone()).or_default();
        entry.page_cache.resize(target, 0);
        Ok(())
    }

    fn sync_data(&self) -> Result<(), BackendError> {
        let mut g = self.fs.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.redb_syncs += 1;
        if let Some(file) = g.files.get_mut(&self.path) {
            file.durable_disk.clone_from(&file.page_cache);
        }
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        let mut g = self.fs.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let start = usize::try_from(offset)
            .map_err(|_| BackendError::Io(io::Error::new(io::ErrorKind::InvalidInput, "offset")))?;
        let end = start.checked_add(data.len()).ok_or_else(|| {
            BackendError::Io(io::Error::new(io::ErrorKind::InvalidInput, "overflow"))
        })?;
        let entry = g.files.entry(self.path.clone()).or_default();
        if entry.page_cache.len() < end {
            entry.page_cache.resize(end, 0);
        }
        entry.page_cache[start..end].copy_from_slice(data);
        Ok(())
    }
}

// ============================================================================
// Turmoil Transport
// ============================================================================

struct TurmoilListener {
    inner: tnet::TcpListener,
    advertised: SocketAddr,
}

impl PeerListener for TurmoilListener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.advertised)
    }

    fn accept(&self) -> TransportFuture<'_, (BoxedPeerStream, SocketAddr)> {
        Box::pin(async move {
            let (s, addr) = self.inner.accept().await?;
            Ok((Box::pin(s) as BoxedPeerStream, addr))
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
            let port = inner.local_addr()?.port();
            Ok(Box::new(TurmoilListener {
                inner,
                advertised: SocketAddr::new(host_ip, port),
            }) as Box<dyn PeerListener>)
        })
    }

    fn connect(&self, addr: SocketAddr) -> TransportFuture<'_, BoxedPeerStream> {
        Box::pin(async move {
            let s = tnet::TcpStream::connect(addr).await?;
            Ok(Box::pin(s) as BoxedPeerStream)
        })
    }
}

fn open_crash_redb_store(
    staging: &Path,
    fs: &UnifiedCrashFs,
    node_id: NodeId,
    initial_shards: &[usize],
) -> Arc<RedbShardStore> {
    let mut all_shards: BTreeSet<usize> = initial_shards.iter().copied().collect();
    for s in fs.existing_redb_shards(node_id) {
        all_shards.insert(s);
    }
    let ordered: Vec<usize> = all_shards.into_iter().collect();
    let first = ordered[0];
    let fs_factory = fs.clone();
    let store = RedbShardStore::open_with_backend(
        staging.join(format!("n{node_id}")),
        first,
        fs.redb_backend(PathBuf::from(format!("/sim/n{node_id}/shard_{first}.redb"))),
    )
    .expect("open redb with crash backend")
    .with_durability_mode(RedbDurabilityMode::default())
    .with_backend_factory(move |s| {
        Ok(Box::new(
            fs_factory.redb_backend(PathBuf::from(format!("/sim/n{node_id}/shard_{s}.redb"))),
        ) as Box<dyn StorageBackend>)
    });
    for &s in &ordered[1..] {
        store
            .mount_shard_with_backend(
                s,
                fs.redb_backend(PathBuf::from(format!("/sim/n{node_id}/shard_{s}.redb"))),
            )
            .expect("mount shard with crash backend");
    }
    Arc::new(store)
}

type LiveNodesMap = Arc<Mutex<BTreeMap<NodeId, (ClusterNode, Arc<RedbShardStore>)>>>;

async fn commit_simple_turn(
    host: &ClusterDurableHost,
    addr: &str,
    rcpt: &str,
    payload: &[u8],
    snap: &[u8],
    epoch: u64,
) -> Result<(), Box<dyn Error>> {
    for attempt in 0..8_u32 {
        if let Ok(Some(actor)) = host.actor(addr).await
            && actor.snapshot == snap
        {
            return Ok(());
        }
        let step: Result<(), Box<dyn Error>> = async {
            let _ = host.admit(&admit_req(addr, rcpt, payload.to_vec())).await?;
            let Some(entry) = host.peek_head(addr).await? else {
                if let Some(actor) = host.actor(addr).await?
                    && actor.snapshot == snap
                {
                    return Ok(());
                }
                return Err(format!("missing head for {addr}").into());
            };
            let claimed = match host.claim_owner(addr, "turmoil-worker", epoch).await {
                Ok(a) => a,
                Err(_) => host
                    .actor(addr)
                    .await?
                    .ok_or_else(|| format!("missing actor after claim for {addr}"))?,
            };
            if claimed.snapshot == snap {
                return Ok(());
            }
            let _ = host
                .complete_turn_guarded(
                    TurnCommit {
                        address: addr.to_owned(),
                        expected_seq: entry.seq,
                        expected_revision: claimed.revision,
                        owner_id: String::from("turmoil-worker"),
                        owner_epoch: claimed.owner_epoch,
                        kind: TurnCommitKind::Commit {
                            schema_version: 1,
                            next_snapshot: snap.to_vec(),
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
                .await?;
            Ok(())
        }
        .await;
        match step {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < 8 => {
                let _ = err;
                sleep(Duration::from_millis(80)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn build_split_manager(
    meta: MetadataClient,
    live_nodes: &LiveNodesMap,
    staging: &Path,
) -> OnlineShardManager {
    let mut split_mgr = OnlineShardManager::new(meta);
    let guard = live_nodes.lock().unwrap_or_else(PoisonError::into_inner);
    for &id in &VOTERS {
        if let Some((n, s)) = guard.get(&id).cloned() {
            split_mgr.register_voter(
                id,
                ManagedVoterHandle {
                    node: n,
                    store: s,
                    store_dir: staging.join(format!("split_n{id}")),
                },
            );
        }
    }
    split_mgr
}

#[expect(
    clippy::too_many_lines,
    reason = "runs one deterministic turmoil + UnifiedCrashFs seed rotating power_cut across active leader and followers during split, merge, saga, compaction, WalBackedCheckpoint, and PITR"
)]
fn run_bifrost_crash_seed(seed: u64, scenario: usize, pki: &BTreeMap<NodeId, NodeTlsMaterial>) {
    let staging_temp = TempDir::new().expect("staging tempdir");
    let staging_root = staging_temp.path().to_path_buf();
    let ports: [(NodeId, u16); 3] = [(1, 9301), (2, 9302), (3, 9303)];
    let fs_map: BTreeMap<NodeId, UnifiedCrashFs> = VOTERS
        .iter()
        .map(|&id| (id, UnifiedCrashFs::new()))
        .collect();
    let live_nodes: LiveNodesMap = Arc::new(Mutex::new(BTreeMap::new()));
    let boot_counts: BTreeMap<NodeId, Arc<AtomicUsize>> = VOTERS
        .iter()
        .map(|&id| (id, Arc::new(AtomicUsize::new(0))))
        .collect();

    // Target ACTIVE LEADER (node 1) on scenarios 0 & 2, followers (node 2 / node 3) on 1 & 3!
    let victim_id: NodeId = match scenario % 4 {
        0 | 2 => 1,
        1 => 2,
        _ => 3,
    };
    let victim_host = format!("node{victim_id}");

    let crash_ready = Arc::new(AtomicBool::new(false));
    let victim_rebooted = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let done_notify = Arc::new(Notify::new());

    let mut sim = TurmoilBuilder::new()
        .rng_seed(seed)
        .enable_random_order()
        .simulation_duration(Duration::from_secs(180))
        .min_message_latency(Duration::from_millis(1))
        .max_message_latency(Duration::from_millis(6))
        .build();

    // All 3 voters run as crashable `sim.host`s backed by UnifiedCrashFs + WalBackedCheckpoint +
    // StripedGroupWal!
    for &id in &VOTERS {
        let tls = pki[&id].clone();
        let fs = fs_map[&id].clone();
        let staging = staging_root.clone();
        let nodes_ref = Arc::clone(&live_nodes);
        let boot_counter = Arc::clone(&boot_counts[&id]);
        let done_ref = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        let port = ports[usize::try_from(id - 1).expect("idx")].1;
        let host_name = format!("node{id}");
        sim.host(host_name.as_str(), move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let staging = staging.clone();
            let nodes_ref = Arc::clone(&nodes_ref);
            let boot_counter = Arc::clone(&boot_counter);
            let done_ref = Arc::clone(&done_ref);
            let notify = Arc::clone(&notify);
            async move {
                let attempt = boot_counter.fetch_add(1, Ordering::SeqCst);
                let host_ip = lookup(format!("node{id}"));
                let mut host_shards: BTreeSet<usize> = [0_usize, 1].into_iter().collect();
                for s in fs.existing_redb_shards(id) {
                    host_shards.insert(s);
                }
                let shard_vec: Vec<usize> = host_shards.into_iter().collect();
                let store = open_crash_redb_store(&staging, &fs, id, &shard_vec);
                let mut cfg = NodeConfig::voter(
                    "turmoil-bifrost",
                    id,
                    VOTERS,
                    PathBuf::from(format!("/sim/n{id}")),
                    tls,
                )
                .with_transport(Arc::new(TurmoilTransport { host_ip }))
                .with_fs(Arc::new(fs))
                .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
                cfg.shards = shard_vec;
                cfg.require_existing_disk = attempt > 0;
                cfg.auto_compact_wal_entries = 16;
                cfg.listen_addr = SocketAddr::new(host_ip, port);
                cfg.seeds = ports
                    .iter()
                    .filter(|&&(pid, _)| pid != id)
                    .map(|&(pid, p)| (pid, SocketAddr::new(lookup(format!("node{pid}")), p)))
                    .collect();
                let node = ClusterNode::start(cfg).await?;
                nodes_ref
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id, (node.clone(), Arc::clone(&store)));
                while !done_ref.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(80)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Non-crashable worker driver client (`node 99`) so ANY voter (including active leader `node1`!)
    // can suffer `sim.crash` + `UnifiedCrashFs::power_cut` + `sim.bounce`!
    {
        let tls = pki[&99].clone();
        let staging = staging_root.clone();
        let nodes_ref = Arc::clone(&live_nodes);
        let victim_boots = Arc::clone(&boot_counts[&victim_id]);
        let crash_ready = Arc::clone(&crash_ready);
        let victim_rebooted = Arc::clone(&victim_rebooted);
        let done_ref = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        sim.client("driver", async move {
            let host_ip = lookup("driver");
            let mut cfg = NodeConfig::worker(
                "turmoil-bifrost",
                99,
                VOTERS,
                PathBuf::from("/sim/driver"),
                tls,
            )
            .with_transport(Arc::new(TurmoilTransport { host_ip }))
            .with_fs(Arc::new(UnifiedCrashFs::new()));
            cfg.listen_addr = SocketAddr::new(host_ip, 9399);
            cfg.seeds = ports
                .iter()
                .map(|&(pid, p)| (pid, SocketAddr::new(lookup(format!("node{pid}")), p)))
                .collect();
            let driver = ClusterNode::start(cfg).await?;

            for _ in 0..80 {
                if nodes_ref
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .len()
                    == 3
                {
                    break;
                }
                sleep(Duration::from_millis(25)).await;
            }
            sleep(Duration::from_millis(250)).await;

            let meta = MetadataClient::new(driver.clone()).with_deadline(DEADLINE);
            let _ = meta
                .bootstrap(vec![ShardDescriptor::full_range(1, VOTERS.to_vec())])
                .await?;
            let host = ClusterDurableHost::with_metadata(driver.clone(), meta.clone())
                .with_deadline(DEADLINE);

            // Establish node 1 as active leader of Shard 1 by driving initial commits via node 1!
            let n1_handle = nodes_ref
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&1)
                .expect("n1")
                .0
                .clone();
            let host_n1 = ClusterDurableHost::with_metadata(
                n1_handle,
                MetadataClient::new(driver.clone()).with_deadline(DEADLINE),
            )
            .with_deadline(DEADLINE);
            for addr in ["alpha/1", "beta/2", "omega/3", "zeta/4"] {
                commit_simple_turn(
                    &host_n1,
                    addr,
                    &format!("rcpt-{addr}-1"),
                    format!("hello-{addr}").as_bytes(),
                    format!("state-{addr}-v1").as_bytes(),
                    1,
                )
                .await?;
            }

            let wait_for_victim_reboot = || {
                let crash_ready = Arc::clone(&crash_ready);
                let victim_rebooted = Arc::clone(&victim_rebooted);
                let victim_boots = Arc::clone(&victim_boots);
                async move {
                    crash_ready.store(true, Ordering::SeqCst);
                    while !victim_rebooted.load(Ordering::SeqCst) {
                        sleep(Duration::from_millis(25)).await;
                    }
                    for _ in 0..80 {
                        if victim_boots.load(Ordering::SeqCst) >= 2 {
                            break;
                        }
                        sleep(Duration::from_millis(25)).await;
                    }
                    sleep(Duration::from_millis(250)).await;
                }
            };

            match scenario % 4 {
                0 => {
                    // Scenario 0: power_cut of ACTIVE LEADER (`node1`) mid-`split_shard`!
                    let split_mgr = build_split_manager(meta.clone(), &nodes_ref, &staging);
                    let split_fut =
                        split_mgr.split_shard(1, 2, b"m".to_vec(), VOTERS.to_vec(), DEADLINE);
                    let crash_fut = async {
                        sleep(Duration::from_millis(15)).await;
                        wait_for_victim_reboot().await;
                    };
                    let (first_split_res, ()) = tokio::join!(split_fut, crash_fut);
                    if first_split_res.is_err() {
                        let mut last_err = None;
                        for _ in 0..5 {
                            let retry_mgr = build_split_manager(meta.clone(), &nodes_ref, &staging);
                            match retry_mgr
                                .split_shard(1, 2, b"m".to_vec(), VOTERS.to_vec(), DEADLINE)
                                .await
                            {
                                Ok(_) => {
                                    last_err = None;
                                    break;
                                }
                                Err(err) => {
                                    last_err = Some(err);
                                    sleep(Duration::from_millis(120)).await;
                                }
                            }
                        }
                        if let Some(err) = last_err {
                            return Err(format!("seed={seed} s0 retry split: {err}").into());
                        }
                    }
                    for addr in ["alpha/1", "zeta/4"] {
                        commit_simple_turn(
                            &host,
                            addr,
                            &format!("rcpt-{addr}-2"),
                            format!("post-split-{addr}").as_bytes(),
                            format!("state-{addr}-v2").as_bytes(),
                            2,
                        )
                        .await?;
                    }
                    assert_eq!(
                        host.actor("alpha/1").await?.expect("alpha").snapshot,
                        b"state-alpha/1-v2"
                    );
                    assert_eq!(
                        host.actor("zeta/4").await?.expect("zeta").snapshot,
                        b"state-zeta/4-v2"
                    );
                }
                1 => {
                    // Scenario 1: Split 1 -> (1, 2), follower power_cut, then online `merge_shards(1, 2)`!
                    let split_mgr = build_split_manager(meta.clone(), &nodes_ref, &staging);
                    let _ = split_mgr
                        .split_shard(1, 2, b"m".to_vec(), VOTERS.to_vec(), DEADLINE)
                        .await?;
                    commit_simple_turn(
                        &host,
                        "zeta/4",
                        "rcpt-zeta-2",
                        b"pre-merge",
                        b"state-zeta/4-v2",
                        2,
                    )
                    .await?;
                    wait_for_victim_reboot().await;
                    let mut merge_err = None;
                    for _ in 0..5 {
                        let merge_mgr = build_split_manager(meta.clone(), &nodes_ref, &staging);
                        match merge_mgr.merge_shards(1, 2, DEADLINE).await {
                            Ok(_) => {
                                merge_err = None;
                                break;
                            }
                            Err(err) => {
                                merge_err = Some(err);
                                sleep(Duration::from_millis(120)).await;
                            }
                        }
                    }
                    if let Some(err) = merge_err {
                        return Err(format!("seed={seed} s1 merge: {err}").into());
                    }
                    commit_simple_turn(
                        &host,
                        "zeta/4",
                        "rcpt-zeta-3",
                        b"post-merge",
                        b"state-zeta/4-v3",
                        3,
                    )
                    .await?;
                    assert_eq!(
                        host.actor("alpha/1").await?.expect("alpha").snapshot,
                        b"state-alpha/1-v1"
                    );
                    assert_eq!(
                        host.actor("zeta/4").await?.expect("zeta").snapshot,
                        b"state-zeta/4-v3"
                    );
                }
                2 => {
                    // Scenario 2: Cross-shard `DurableSagaCoordinator` transfer + ACTIVE LEADER power_cut!
                    let split_mgr = build_split_manager(meta.clone(), &nodes_ref, &staging);
                    let _ = split_mgr
                        .split_shard(1, 2, b"m".to_vec(), VOTERS.to_vec(), DEADLINE)
                        .await?;
                    let ledger = LedgerAccountClient::new(host.clone(), "turmoil-saga", 1);
                    for acct in ["acct:a", "acct:b", "zacct:c"] {
                        ledger
                            .apply(
                                acct,
                                &format!("init-{acct}"),
                                LedgerOp::Initialize {
                                    initial_balance: 10_000,
                                    max_balance: None,
                                    frozen: false,
                                },
                            )
                            .await?;
                    }
                    let saga = DurableSagaCoordinator::new(
                        host.clone(),
                        SystemClock,
                        "turmoil-saga",
                        1,
                    );
                    let xfer = CrossShardTransfer {
                        transfer_id: format!("tx-{seed}"),
                        from_account: String::from("acct:a"),
                        to_account: String::from("zacct:c"),
                        amount: 1_500,
                        timeout: Duration::from_secs(30),
                    };
                    let saga_fut = saga.execute_or_resume(&xfer);
                    let crash_fut = async {
                        sleep(Duration::from_millis(12)).await;
                        wait_for_victim_reboot().await;
                    };
                    let (first_res, ()) = tokio::join!(saga_fut, crash_fut);
                    if first_res.is_err() {
                        let mut saga_err = None;
                        for _ in 0..6 {
                            match saga.execute_or_resume(&xfer).await {
                                Ok(_) => {
                                    saga_err = None;
                                    break;
                                }
                                Err(err) => {
                                    saga_err = Some(err);
                                    sleep(Duration::from_millis(120)).await;
                                }
                            }
                        }
                        if let Some(err) = saga_err {
                            return Err(format!("seed={seed} s2 saga resume: {err}").into());
                        }
                    }
                    let mut sum = 0_u64;
                    for acct in ["acct:a", "acct:b", "zacct:c"] {
                        sum += ledger.load(acct).await?.posted_balance;
                    }
                    assert_eq!(
                        sum, 30_000,
                        "seed={seed}: double-entry conservation violated across active-leader power_cut"
                    );
                }
                _ => {
                    // Scenario 3: Compaction + InstallSnapshot + WalBackedCheckpoint + ArchiveManager PITR!
                    let archive_store = Arc::new(InMemoryArchiveStore::new());
                    let archive_mgr =
                        ArchiveManager::new("turmoil-bifrost", archive_store.clone());
                    let (n1, s1) = nodes_ref
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&1)
                        .expect("n1")
                        .clone();
                    let snap_manifest = archive_mgr
                        .upload_shard_snapshot(&s1, 1, 1_000)
                        .await
                        .map_err(|e| format!("archive upload: {e}"))?;
                    let pitr_slot = snap_manifest.base_slot;

                    for i in 2..=8_u64 {
                        commit_simple_turn(
                            &host,
                            "alpha/1",
                            &format!("rcpt-pitr-{i}"),
                            format!("pitr-{i}").as_bytes(),
                            format!("state-alpha/1-v{i}").as_bytes(),
                            i,
                        )
                        .await?;
                    }
                    let meta1 = n1.local_shard_meta(1).await?;
                    if meta1.1 > 4 {
                        let _ = n1.compact_shard(1, meta1.1 - 2, DEADLINE).await;
                    }
                    wait_for_victim_reboot().await;

                    assert_eq!(
                        host.actor("alpha/1").await?.expect("alpha").snapshot,
                        b"state-alpha/1-v8"
                    );

                    // Verify ArchiveManager PITR restores exact historical `v1` at `pitr_slot`!
                    let pitr_dir = staging.join("pitr_restore");
                    let pitr_store = RedbShardStore::open(&pitr_dir, [1])?;
                    let restored = archive_mgr
                        .restore_shard_to_slot(&pitr_store, 1, pitr_slot)
                        .await
                        .map_err(|e| format!("pitr restore: {e}"))?;
                    assert_eq!(restored, pitr_slot);
                    let hist_q = serde_json::to_vec(&DurableQuery::Actor {
                        address: String::from("alpha/1"),
                    })?;
                    let hist_raw = pitr_store
                        .query(1, pitr_slot, &hist_q)
                        .map_err(|e| format!("pitr query: {e}"))?;
                    let hist_resp: DurableQueryReply = serde_json::from_slice(&hist_raw)?;
                    match hist_resp {
                        DurableQueryReply::OptActor(Some(a)) => {
                            assert_eq!(
                                a.snapshot, b"state-alpha/1-v1",
                                "PITR must restore exact pre-crash historical v1 snapshot"
                            );
                        }
                        other => panic!("unexpected PITR query response: {other:?}"),
                    }
                }
            }

            // Verify rebooted victim converges cleanly on Shard 1 after power_cut!
            let victim_node = nodes_ref
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&victim_id)
                .expect("rebooted victim")
                .0
                .clone();
            let victim_host = ClusterDurableHost::with_metadata(
                victim_node,
                MetadataClient::new(driver.clone()).with_deadline(DEADLINE),
            )
            .with_deadline(DEADLINE);
            assert!(
                victim_host.actor("alpha/1").await?.is_some(),
                "seed={seed}: rebooted victim {victim_id} must serve recovered alpha/1"
            );

            done_ref.store(true, Ordering::SeqCst);
            notify.notify_waiters();
            sleep(Duration::from_millis(80)).await;
            driver.shutdown().await;
            Ok(())
        });
    }

    let mut did_crash = false;
    loop {
        if !did_crash && crash_ready.load(Ordering::SeqCst) {
            did_crash = true;
            sim.crash(victim_host.as_str());
            fs_map[&victim_id].power_cut(seed);
            sim.bounce(victim_host.as_str());
            victim_rebooted.store(true, Ordering::SeqCst);
        }
        let finished = sim.step().expect("turmoil step");
        if finished || done.load(Ordering::SeqCst) {
            for _ in 0..80 {
                if sim.step().expect("drain step") {
                    break;
                }
            }
            break;
        }
    }

    assert!(
        did_crash,
        "seed={seed}: must trigger power_cut on {victim_host}"
    );
    assert!(
        done.load(Ordering::SeqCst),
        "seed={seed} scenario={scenario}: turmoil simulation must complete cleanly"
    );
    assert_eq!(
        boot_counts[&victim_id].load(Ordering::SeqCst),
        2,
        "seed={seed}: victim {victim_host} must boot twice across power_cut"
    );
    let (wal_syncs, _redb_syncs, cuts) = fs_map[&victim_id].sync_counts();
    assert!(
        wal_syncs > 0 && cuts == 1,
        "seed={seed}: unified CrashFs must record WAL syncs ({wal_syncs}) and power_cut ({cuts})"
    );
}

#[test]
fn turmoil_bifrost_redb_durable_host_split_and_power_cut_recovery() {
    let pki = generate_pki("turmoil-bifrost", &[1, 2, 3, 99]);
    if let Ok(raw) = env::var("RELEGA_TURMOIL_ONLY_SEED")
        && let Ok(seed) = raw.parse::<u64>()
    {
        let scenario = env::var("RELEGA_TURMOIL_SCENARIO")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(2);
        let repeat = env::var("RELEGA_TURMOIL_REPEAT")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1);
        for _ in 0..repeat {
            run_bifrost_crash_seed(seed, scenario, &pki);
        }
        return;
    }
    let seeds: usize = env::var("RELEGA_TURMOIL_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(32);
    for i in 0..seeds {
        let seed = 202_604_u64.wrapping_add((i as u64).wrapping_mul(0x9E37_79B9));
        run_bifrost_crash_seed(seed, i % 4, &pki);
    }
    println!(
        "TURMOIL UNIFIED CRASH-FS PASSED: seeds={seeds} (leader+follower power_cut across split, merge, saga, compaction, WalBackedCheckpoint, and PITR)"
    );
}
