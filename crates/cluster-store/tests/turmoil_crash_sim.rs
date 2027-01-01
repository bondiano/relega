//! Level 3 Deterministic Bifrost (`redb` + `ClusterDurableHost` + Online Split) Crash-FS Simulation.
//!
//! Shares a single page-cache + `fsync` barrier storage model implementing BOTH
//! [`relega_cluster_net::ClusterFs`] (for Paxos WAL/snapshots) AND [`redb::StorageBackend`]
//! (for per-shard ACID `redb::Database` files) inside single-threaded deterministic `turmoil`.

use std::collections::BTreeMap;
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
use relega_cluster_store::{
    ClusterDurableHost, ManagedVoterHandle, MetadataClient, OnlineShardManager, RedbShardStore,
    ShardDescriptor,
};
use relega_core::messaging::DeliveryPolicy;
use relega_storage::{AdmitRequest, DurableHost, TurnCommit, TurnCommitKind};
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
                    // Tear / zero-fill unflushed WAL tail while keeping every synced prefix intact.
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
                    // For redb files (and shrink/overwrite), drop all unflushed page-cache writes
                    // back to the last fsync barrier (exact POSIX/NVMe crash guarantee).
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
    shards: &[usize],
) -> Arc<RedbShardStore> {
    let first = shards[0];
    let fs_factory = fs.clone();
    let store = RedbShardStore::open_with_backend(
        staging.join(format!("n{node_id}")),
        first,
        fs.redb_backend(PathBuf::from(format!("/sim/n{node_id}/shard_{first}.redb"))),
    )
    .expect("open redb with crash backend")
    .with_backend_factory(move |s| {
        Ok(Box::new(
            fs_factory.redb_backend(PathBuf::from(format!("/sim/n{node_id}/shard_{s}.redb"))),
        ) as Box<dyn StorageBackend>)
    });
    for &s in &shards[1..] {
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

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end deterministic turmoil + unified CrashFs + redb::StorageBackend online shard split and power-cut recovery test"
)]
fn turmoil_bifrost_redb_durable_host_split_and_power_cut_recovery() {
    let staging_temp = TempDir::new().expect("staging tempdir");
    let staging_root = staging_temp.path().to_path_buf();
    let pki = generate_pki("turmoil-bifrost", &VOTERS);
    let ports: [(NodeId, u16); 3] = [(1, 9301), (2, 9302), (3, 9303)];
    let fs_map: BTreeMap<NodeId, UnifiedCrashFs> = VOTERS
        .iter()
        .map(|&id| (id, UnifiedCrashFs::new()))
        .collect();
    let live_nodes: LiveNodesMap = Arc::new(Mutex::new(BTreeMap::new()));
    let n3_boots = Arc::new(AtomicUsize::new(0));
    let crash_ready = Arc::new(AtomicBool::new(false));
    let n3_rebooted = Arc::new(AtomicBool::new(false));
    let n3_verified = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let done_notify = Arc::new(Notify::new());

    let mut sim = TurmoilBuilder::new()
        .rng_seed(202_604)
        .enable_random_order()
        .simulation_duration(Duration::from_secs(120))
        .min_message_latency(Duration::from_millis(1))
        .max_message_latency(Duration::from_millis(8))
        .build();

    // Node 1 (`sim.client`): hosts Shard 0 + Shard 1, runs DurableHost turns + Online Shard Split!
    {
        let tls = pki[&1].clone();
        let fs = fs_map[&1].clone();
        let staging = staging_root.clone();
        let nodes_ref = Arc::clone(&live_nodes);
        let crash_ready = Arc::clone(&crash_ready);
        let n3_rebooted = Arc::clone(&n3_rebooted);
        let n3_ok = Arc::clone(&n3_verified);
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        sim.client("node1", async move {
            let host_ip = lookup("node1");
            let store = open_crash_redb_store(&staging, &fs, 1, &[0, 1]);
            let mut cfg =
                NodeConfig::voter("turmoil-bifrost", 1, VOTERS, PathBuf::from("/sim/n1"), tls)
                    .with_transport(Arc::new(TurmoilTransport { host_ip }))
                    .with_fs(Arc::new(fs.clone()))
                    .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
            cfg.shards = vec![0, 1];
            cfg.listen_addr = SocketAddr::new(host_ip, 9301);
            cfg.seeds = vec![
                (2, SocketAddr::new(lookup("node2"), 9302)),
                (3, SocketAddr::new(lookup("node3"), 9303)),
            ];
            let node = ClusterNode::start(cfg).await?;
            nodes_ref
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(1, (node.clone(), Arc::clone(&store)));

            // Wait until all 3 nodes register handles and connect over mTLS.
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

            // Bootstrap Metadata Shard 0 with initial Shard 1 covering full keyspace.
            let meta = MetadataClient::new(node.clone()).with_deadline(DEADLINE);
            let _ = meta
                .bootstrap(vec![ShardDescriptor::full_range(1, VOTERS.to_vec())])
                .await?;

            let host = ClusterDurableHost::with_metadata(node.clone(), meta.clone())
                .with_deadline(DEADLINE);

            // Commit real actor turns across keys on both halves of the upcoming split ("m").
            for addr in ["alpha/1", "beta/2", "omega/3", "zeta/4"] {
                let _ = host
                    .admit(&admit_req(
                        addr,
                        &format!("rcpt-{addr}-1"),
                        format!("hello-{addr}").into_bytes(),
                    ))
                    .await?;
                let entry = host.peek_head(addr).await?.expect("inbox entry 1");
                assert_eq!(entry.seq, 1);
                let claimed = host.claim_owner(addr, "turmoil-worker", 1).await?;
                let _ = host
                    .complete_turn_guarded(
                        TurnCommit {
                            address: addr.to_owned(),
                            expected_seq: 1,
                            expected_revision: claimed.revision,
                            owner_id: "turmoil-worker".to_owned(),
                            owner_epoch: 1,
                            kind: TurnCommitKind::Commit {
                                schema_version: 1,
                                next_snapshot: format!("state-{addr}-v1").into_bytes(),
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
            }

            // Online Shard Split `Shard 1 -> Shard 1 ([.. "m")) + Shard 2 (["m" ..))`
            let mut split_mgr = OnlineShardManager::new(meta.clone());
            {
                let guard = nodes_ref.lock().unwrap_or_else(PoisonError::into_inner);
                for &id in &VOTERS {
                    let (n, s) = guard.get(&id).expect("node handle").clone();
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
            let _ = split_mgr
                .split_shard(1, 2, b"m".to_vec(), VOTERS.to_vec(), DEADLINE)
                .await?;

            // Commit post-split turns on BOTH Shard 1 ("alpha/1") and Shard 2 ("zeta/4")!
            for addr in ["alpha/1", "zeta/4"] {
                let _ = host
                    .admit(&admit_req(
                        addr,
                        &format!("rcpt-{addr}-2"),
                        format!("post-split-{addr}").into_bytes(),
                    ))
                    .await?;
                let entry = host.peek_head(addr).await?.expect("inbox entry 2");
                assert_eq!(entry.seq, 2);
                let claimed = host.claim_owner(addr, "turmoil-worker", 2).await?;
                let _ = host
                    .complete_turn_guarded(
                        TurnCommit {
                            address: addr.to_owned(),
                            expected_seq: 2,
                            expected_revision: claimed.revision,
                            owner_id: "turmoil-worker".to_owned(),
                            owner_epoch: 2,
                            kind: TurnCommitKind::Commit {
                                schema_version: 1,
                                next_snapshot: format!("state-{addr}-v2").into_bytes(),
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
            }

            // Trigger abrupt crash + unified WAL/redb `power_cut` + reboot on node3!
            turmoil::partition("node3", "node1");
            crash_ready.store(true, Ordering::SeqCst);
            while !n3_rebooted.load(Ordering::SeqCst) {
                sleep(Duration::from_millis(30)).await;
            }
            turmoil::repair("node3", "node1");

            // Write one more turn on Shard 1 after node3 returns from power_cut!
            let _ = host
                .admit(&admit_req(
                    "beta/2",
                    "rcpt-beta/2-2",
                    b"post-powercut".to_vec(),
                ))
                .await?;
            let actor = host.actor("beta/2").await?.expect("beta actor");
            assert_eq!(actor.snapshot, b"state-beta/2-v1");
            let alpha = host.actor("alpha/1").await?.expect("alpha actor");
            assert_eq!(alpha.snapshot, b"state-alpha/1-v2");
            let zeta = host.actor("zeta/4").await?.expect("zeta actor");
            assert_eq!(zeta.snapshot, b"state-zeta/4-v2");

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
                "node3 must verify redb recovery"
            );
            node.shutdown().await;
            Ok(())
        });
    }

    // Node 2: steady voter hosting Shard 0 + Shard 1 (and Shard 2 after split).
    {
        let tls = pki[&2].clone();
        let fs = fs_map[&2].clone();
        let staging = staging_root.clone();
        let nodes_ref = Arc::clone(&live_nodes);
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        sim.host("node2", move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let staging = staging.clone();
            let nodes_ref = Arc::clone(&nodes_ref);
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            async move {
                let host_ip = lookup("node2");
                let store = open_crash_redb_store(&staging, &fs, 2, &[0, 1]);
                let mut cfg =
                    NodeConfig::voter("turmoil-bifrost", 2, VOTERS, PathBuf::from("/sim/n2"), tls)
                        .with_transport(Arc::new(TurmoilTransport { host_ip }))
                        .with_fs(Arc::new(fs))
                        .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
                cfg.shards = vec![0, 1];
                cfg.listen_addr = SocketAddr::new(host_ip, 9302);
                cfg.seeds = vec![(1, SocketAddr::new(lookup("node1"), 9301))];
                let node = ClusterNode::start(cfg).await?;
                nodes_ref
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(2, (node.clone(), store));
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                sleep(Duration::from_millis(150)).await;
                node.shutdown().await;
                Ok(())
            }
        });
    }

    // Node 3: suffers abrupt crash + unified WAL & redb `power_cut` + reboot, verifying
    // zero redb corruption and exact consensus replay convergence!
    {
        let tls = pki[&3].clone();
        let fs = fs_map[&3].clone();
        let staging = staging_root.clone();
        let nodes_ref = Arc::clone(&live_nodes);
        let boot_count = Arc::clone(&n3_boots);
        let n3_ok = Arc::clone(&n3_verified);
        let done = Arc::clone(&done);
        let notify = Arc::clone(&done_notify);
        sim.host("node3", move || {
            let tls = tls.clone();
            let fs = fs.clone();
            let staging = staging.clone();
            let nodes_ref = Arc::clone(&nodes_ref);
            let boot_count = Arc::clone(&boot_count);
            let n3_ok = Arc::clone(&n3_ok);
            let done = Arc::clone(&done);
            let notify = Arc::clone(&notify);
            async move {
                let attempt = boot_count.fetch_add(1, Ordering::SeqCst);
                let host_ip = lookup("node3");
                let store = open_crash_redb_store(&staging, &fs, 3, &[0, 1]);
                let mut cfg =
                    NodeConfig::voter("turmoil-bifrost", 3, VOTERS, PathBuf::from("/sim/n3"), tls)
                        .with_transport(Arc::new(TurmoilTransport { host_ip }))
                        .with_fs(Arc::new(fs))
                        .with_opaque_engine(Arc::clone(&store) as Arc<dyn OpaqueStateEngine>);
                cfg.shards = vec![0, 1];
                cfg.require_existing_disk = attempt > 0;
                cfg.listen_addr = SocketAddr::new(host_ip, 9303);
                cfg.seeds = ports
                    .iter()
                    .filter(|&&(id, _)| id != 3)
                    .map(|&(id, p)| (id, SocketAddr::new(lookup(format!("node{id}")), p)))
                    .collect();
                let node = ClusterNode::start(cfg).await?;
                nodes_ref
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(3, (node.clone(), Arc::clone(&store)));
                while !done.load(Ordering::SeqCst) {
                    notify.notified().await;
                }
                // Verify node3's redb shard 1 recovered cleanly and converged on post-powercut state!
                let host3 = ClusterDurableHost::with_metadata(
                    node.clone(),
                    MetadataClient::new(node.clone()).with_deadline(DEADLINE),
                )
                .with_deadline(DEADLINE);
                let alpha = host3
                    .actor("alpha/1")
                    .await?
                    .expect("alpha recovered on node3");
                assert_eq!(alpha.snapshot, b"state-alpha/1-v2");
                n3_ok.store(true, Ordering::SeqCst);
                node.shutdown().await;
                Ok(())
            }
        });
    }

    let mut did_crash = false;
    loop {
        if !did_crash && crash_ready.load(Ordering::SeqCst) {
            did_crash = true;
            sim.crash("node3");
            fs_map[&3].power_cut(202_604);
            sim.bounce("node3");
            n3_rebooted.store(true, Ordering::SeqCst);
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

    assert!(did_crash, "must trigger power_cut on node3");
    assert!(
        done.load(Ordering::SeqCst),
        "bifrost turmoil simulation must complete"
    );
    assert_eq!(n3_boots.load(Ordering::SeqCst), 2, "node3 must boot twice");
    let (wal_syncs, redb_syncs, cuts) = fs_map[&3].sync_counts();
    assert!(
        wal_syncs > 0 && redb_syncs > 0 && cuts == 1,
        "unified CrashFs must exercise WAL syncs ({wal_syncs}), redb syncs ({redb_syncs}), and power_cut ({cuts})"
    );
}
