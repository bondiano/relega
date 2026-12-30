//! Live Tokio TCP + mutual TLS cluster node.
//!
//! Runs real `Replica` instances backed by `fsync`ed [`DiskReplicaStore`] files on
//! voting nodes, non-voting worker processes (`NodeRole::Worker`), SWIM peer discovery,
//! dynamic Joint Consensus voter reconfiguration, consensus-log compaction with
//! wire-level chunked `InstallSnapshot` catch-up, capacity reservation RPCs,
//! periodic `Sync`/`Barrier` recovery, and live cross-process actor handoff.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::fmt;
use std::future::{Future, pending};
use std::io;
use std::mem;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_cluster::codec::{
    DEFAULT_MAX_BYTES, decode_command, decode_message, decode_outcome, encode_command,
    encode_message, encode_outcome, respond_worker_probe,
};
use relega_cluster::{
    Action, ChatKey, Command, Event, Message, NodeId, Outcome, Owner, Probe, Replica, TimerId,
    VoterConfig, WalDelta, Worker, WriteId,
};
pub use relega_inspect_wire::{ClusterTopology, PeerTopologyView, ShardTopology};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, split};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::debug;

use crate::discovery::{
    DnsDiscoveryConfig, HostResolver, ResolvedSeeds, SeedEndpoint, TokioHostResolver,
    resolve_host_port, resolve_seed_endpoints,
};
use crate::disk::{DiskCrashPoint, DiskError, DiskReplicaStore};
use crate::placement::{Membership, NodeRole, PeerAddrChange, PeerRecord, PeerState};
use crate::tls::{
    NodeTlsMaterial, TlsError, build_client_config, build_server_config, extract_verified_node_id,
    peer_server_name,
};
use crate::wire::{
    DEFAULT_MAX_FRAME_BYTES, RpcBody, RpcResult, WIRE_VERSION, WireChatView, WireError, WireFrame,
    encode_frame, read_frame, write_frame,
};

const TICK_MS: u64 = 25;
const MAX_GROUP_COMMIT_BATCH: usize = 64;
const MAX_CHUNK_TRANSFERS: usize = 64;
const MAX_CHUNK_TRANSFERS_PER_PEER: usize = 8;
const MAX_TOTAL_CHUNK_BYTES: usize = 64 * 1024 * 1024;
const CHUNK_TRANSFER_TTL: Duration = Duration::from_secs(30);
const MAX_REASSEMBLED_PACKET_BYTES: usize = DEFAULT_MAX_BYTES * 4;

/// Authoritative reservation grant returned by a candidate worker for [`ClusterNode::reserve_handoff_on_peer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandoffReservationGrant {
    /// Non-zero reservation token bound to the requester and chat key.
    pub reservation_id: u64,
    /// Authoritative live `boot_id` of the candidate worker holding this reservation.
    pub boot_id: u64,
}

/// Errors returned by [`ClusterNode`] startup, proposals, handoffs, and queries.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClusterError {
    /// Local disk error or invalid voter image.
    #[error("disk error: {0}")]
    Disk(#[from] DiskError),
    /// TLS configuration or peer certificate failure.
    #[error("TLS error: {0}")]
    Tls(#[from] TlsError),
    /// TCP listener or stream I/O failure.
    #[error("network I/O error: {0}")]
    Io(#[from] io::Error),
    /// Wire framing or handshake rejection error.
    #[error("wire error: {0}")]
    Wire(#[from] WireError),
    /// Handshake was explicitly rejected by the remote peer.
    #[error("peer rejected handshake ({code}): {message}")]
    Rejected {
        /// Machine-readable rejection code.
        code: String,
        /// Safe diagnostic detail.
        message: String,
    },
    /// Proposal timed out or lost quorum; caller MUST resolve by original identity.
    #[error("uncertain outcome (timeout or lost quorum)")]
    Unknown,
    /// Requested shard is not configured on this node.
    #[error("unknown shard {0}")]
    UnknownShard(usize),
    /// Local shard replica does not currently have voting rights (evicted or still joining).
    #[error("local node is not an active voter for shard {0}")]
    NotVoter(usize),
    /// Local admission queue headroom is saturated (control/completion commands remain unaffected).
    #[error("admission queue saturated")]
    AdmissionBackpressure,
    /// Replica halted due to disk failure or node shutdown.
    #[error("cluster node halted")]
    Halted,
    /// Schema mismatch, in-flight timeout, or candidate refusal aborted handoff.
    #[error("handoff aborted")]
    HandoffAborted,
}

/// Startup configuration for one [`ClusterNode`].
#[derive(Clone)]
pub struct NodeConfig {
    /// Logical cluster identifier checked during every mTLS handshake.
    pub cluster_id: String,
    /// Persistent numeric node ID (must match the node's X.509 certificate).
    pub node_id: NodeId,
    /// Voter vs non-voting worker role.
    pub role: NodeRole,
    /// Initial voting group for hosted partitions (may change later via Joint Consensus).
    pub voters: Vec<NodeId>,
    /// Shard indices hosted by this node (empty allowed for workers).
    pub shards: Vec<usize>,
    /// True for entity-scoped receipts; false for Telegram bot-wide receipts.
    pub entity_scope: bool,
    /// Per-chat inbox capacity in `relega-cluster`.
    pub capacity: usize,
    /// Retry budget per inbox head in `relega-cluster`.
    pub max_attempts: u32,
    /// Cluster handshake configuration version verified on every peer handshake.
    pub config_version: u64,
    /// Local TCP bind address (use `127.0.0.1:0` for ephemeral test ports).
    pub listen_addr: SocketAddr,
    /// Initial seed peers `(node_id, addr)` for discovery.
    pub seeds: Vec<(NodeId, SocketAddr)>,
    /// Typed seed endpoints `(node_id, endpoint)` supporting fixed socket addresses and
    /// dynamically resolved DNS `host:port` records (such as Kubernetes headless Services).
    pub seed_endpoints: Vec<(NodeId, SeedEndpoint)>,
    /// Startup retry and periodic refresh settings for DNS seed discovery.
    pub dns_discovery: DnsDiscoveryConfig,
    /// Optional custom asynchronous host resolver (defaults to [`TokioHostResolver`]).
    pub host_resolver: Option<Arc<dyn HostResolver>>,
    /// Directory storing real voter images and persistent `boot_id`.
    pub data_dir: PathBuf,
    /// Reject startup if an expected voter image is missing.
    pub require_existing_disk: bool,
    /// Maximum wire frame payload bytes accepted before allocating.
    pub max_frame_bytes: usize,
    /// Reserved limit for concurrent pending `Admit` proposals per shard (control commands bypass).
    pub max_pending_admits: usize,
    /// Auto-compact voter `.wal` into `.snap` once uncommitted suffix log reaches this count (`0` disables).
    pub auto_compact_wal_entries: usize,
    /// Auto-compact voter `.wal` into `.snap` once `.wal` reaches this size in bytes (`0` disables).
    pub auto_compact_wal_bytes: u64,
    /// Initial free actor capacity advertised in `Hello` / SWIM gossip.
    pub initial_free_capacity: u32,
    /// Capabilities advertised in `Hello` / SWIM gossip.
    pub capabilities: Vec<String>,
    /// Mutual TLS certificates and private key for this node.
    pub tls: NodeTlsMaterial,
}

impl fmt::Debug for NodeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeConfig")
            .field("cluster_id", &self.cluster_id)
            .field("node_id", &self.node_id)
            .field("role", &self.role)
            .field("voters", &self.voters)
            .field("shards", &self.shards)
            .field("entity_scope", &self.entity_scope)
            .field("capacity", &self.capacity)
            .field("max_attempts", &self.max_attempts)
            .field("config_version", &self.config_version)
            .field("listen_addr", &self.listen_addr)
            .field("seeds", &self.seeds)
            .field("seed_endpoints", &self.seed_endpoints)
            .field("dns_discovery", &self.dns_discovery)
            .field(
                "host_resolver",
                &self.host_resolver.as_ref().map(|_| "<HostResolver>"),
            )
            .field("data_dir", &self.data_dir)
            .field("require_existing_disk", &self.require_existing_disk)
            .field("max_frame_bytes", &self.max_frame_bytes)
            .field("max_pending_admits", &self.max_pending_admits)
            .field("auto_compact_wal_entries", &self.auto_compact_wal_entries)
            .field("auto_compact_wal_bytes", &self.auto_compact_wal_bytes)
            .field("initial_free_capacity", &self.initial_free_capacity)
            .field("capabilities", &self.capabilities)
            .field("tls", &self.tls)
            .finish()
    }
}

impl NodeConfig {
    /// Build a standard voter configuration with sensible defaults.
    pub fn voter(
        cluster_id: impl Into<String>,
        node_id: NodeId,
        voters: impl Into<Vec<NodeId>>,
        data_dir: PathBuf,
        tls: NodeTlsMaterial,
    ) -> Self {
        Self {
            cluster_id: cluster_id.into(),
            node_id,
            role: NodeRole::Voter,
            voters: voters.into(),
            shards: vec![0],
            entity_scope: true,
            capacity: 16,
            max_attempts: 3,
            config_version: 1,
            listen_addr: "127.0.0.1:0".parse().expect("loopback"),
            seeds: Vec::new(),
            seed_endpoints: Vec::new(),
            dns_discovery: DnsDiscoveryConfig::default(),
            host_resolver: None,
            data_dir,
            require_existing_disk: false,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            max_pending_admits: 64,
            auto_compact_wal_entries: 512,
            auto_compact_wal_bytes: 2 * 1024 * 1024,
            initial_free_capacity: 100,
            capabilities: vec!["profile/v1".into()],
            tls,
        }
    }

    /// Build a non-voting worker configuration (`NodeRole::Worker`).
    pub fn worker(
        cluster_id: impl Into<String>,
        node_id: NodeId,
        voters: impl Into<Vec<NodeId>>,
        data_dir: PathBuf,
        tls: NodeTlsMaterial,
    ) -> Self {
        Self {
            role: NodeRole::Worker,
            shards: Vec::new(),
            ..Self::voter(cluster_id, node_id, voters, data_dir, tls)
        }
    }

    /// Configure typed seed endpoints (`SocketAddr` or DNS `host:port`) for startup
    /// resolution and periodic background refresh.
    #[must_use]
    pub fn with_seed_endpoints(
        mut self,
        endpoints: impl IntoIterator<Item = (NodeId, SeedEndpoint)>,
    ) -> Self {
        self.seed_endpoints = endpoints.into_iter().collect();
        self
    }

    /// Configure startup retry and periodic background refresh settings for DNS discovery.
    #[must_use]
    pub fn with_dns_discovery(mut self, config: DnsDiscoveryConfig) -> Self {
        self.dns_discovery = config;
        self
    }

    /// Override the asynchronous [`HostResolver`] used for [`SeedEndpoint::HostPort`] seeds.
    #[must_use]
    pub fn with_host_resolver(mut self, resolver: Arc<dyn HostResolver>) -> Self {
        self.host_resolver = Some(resolver);
        self
    }
}

/// Active handoff capacity reservation held on a candidate node, bound to requester and chat key.
#[derive(Clone, Debug)]
struct HandoffReservation {
    requester: NodeId,
    key: ChatKey,
    expires_at: Instant,
}

struct ChunkTransfer {
    shard: usize,
    total_chunks: u32,
    received: BTreeMap<u32, Vec<u8>>,
    total_bytes: usize,
    seq: u64,
    created_at: Instant,
}

#[derive(Default)]
struct ChunkReassemblyTable {
    transfers: BTreeMap<(NodeId, u64), ChunkTransfer>,
    total_bytes: usize,
    next_seq: u64,
}

impl ChunkReassemblyTable {
    fn remove_key(&mut self, key: &(NodeId, u64)) -> Option<ChunkTransfer> {
        let removed = self.transfers.remove(key)?;
        self.total_bytes = self.total_bytes.saturating_sub(removed.total_bytes);
        Some(removed)
    }

    fn expire_stale(&mut self, now: Instant) {
        let expired: Vec<(NodeId, u64)> = self
            .transfers
            .iter()
            .filter(|(_, t)| now.saturating_duration_since(t.created_at) >= CHUNK_TRANSFER_TTL)
            .map(|(k, _)| *k)
            .collect();
        for key in expired {
            let _ = self.remove_key(&key);
        }
    }

    fn evict_oldest_matching(&mut self, predicate: impl Fn(&(NodeId, u64)) -> bool) -> bool {
        let oldest = self
            .transfers
            .iter()
            .filter(|(k, _)| predicate(k))
            .min_by_key(|(_, t)| t.seq)
            .map(|(k, _)| *k);
        oldest.is_some_and(|key| self.remove_key(&key).is_some())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "chunk transfer key, shard, indices, payload, and explicit timestamp for TTL testing"
    )]
    fn ingest(
        &mut self,
        from: NodeId,
        transfer_id: u64,
        shard: usize,
        chunk_index: u32,
        total_chunks: u32,
        data: Vec<u8>,
        now: Instant,
    ) -> Option<(usize, Vec<u8>)> {
        if total_chunks == 0
            || chunk_index >= total_chunks
            || data.len() > MAX_REASSEMBLED_PACKET_BYTES
            || data.len() > MAX_TOTAL_CHUNK_BYTES
        {
            return None;
        }
        self.expire_stale(now);

        let key = (from, transfer_id);
        if !self.transfers.contains_key(&key) {
            while self
                .transfers
                .keys()
                .filter(|(peer, _)| *peer == from)
                .count()
                >= MAX_CHUNK_TRANSFERS_PER_PEER
            {
                if !self.evict_oldest_matching(|(peer, _)| *peer == from) {
                    break;
                }
            }
            while self.transfers.len() >= MAX_CHUNK_TRANSFERS {
                if !self.evict_oldest_matching(|_| true) {
                    break;
                }
            }
            let seq = self.next_seq;
            self.next_seq = self.next_seq.saturating_add(1);
            self.transfers.insert(
                key,
                ChunkTransfer {
                    shard,
                    total_chunks,
                    received: BTreeMap::new(),
                    total_bytes: 0,
                    seq,
                    created_at: now,
                },
            );
        }

        let (mismatch, already_has, next_entry_bytes) = {
            let entry = self.transfers.get(&key)?;
            (
                entry.shard != shard || entry.total_chunks != total_chunks,
                entry.received.contains_key(&chunk_index),
                entry.total_bytes.saturating_add(data.len()),
            )
        };
        if mismatch {
            let _ = self.remove_key(&key);
            return None;
        }
        if !already_has {
            if next_entry_bytes > MAX_REASSEMBLED_PACKET_BYTES {
                let _ = self.remove_key(&key);
                return None;
            }
            while self.total_bytes.saturating_add(data.len()) > MAX_TOTAL_CHUNK_BYTES {
                if !self.evict_oldest_matching(|k| *k != key) {
                    let _ = self.remove_key(&key);
                    return None;
                }
            }
            let added = data.len();
            let entry = self.transfers.get_mut(&key)?;
            entry.total_bytes = next_entry_bytes;
            entry.received.insert(chunk_index, data);
            self.total_bytes = self.total_bytes.saturating_add(added);
        }

        let ready = self.transfers.get(&key).is_some_and(|e| {
            e.received.len() == usize::try_from(total_chunks).unwrap_or(usize::MAX)
        });
        if ready {
            let done = self.remove_key(&key)?;
            let mut full = Vec::with_capacity(done.total_bytes);
            for part in done.received.into_values() {
                full.extend_from_slice(&part);
            }
            Some((done.shard, full))
        } else {
            None
        }
    }
}

enum ShardInput {
    Event(Event),
    Propose {
        command: Command,
        reply: oneshot::Sender<Result<Outcome, ClusterError>>,
    },
    Compact {
        up_to_slot: u64,
        reply: oneshot::Sender<Result<u64, ClusterError>>,
    },
    BackgroundBarrier,
    RetryActive,
    ReadChat {
        key: ChatKey,
        reply: oneshot::Sender<Option<WireChatView>>,
    },
    LogLen(oneshot::Sender<usize>),
    LocalMeta(oneshot::Sender<(u64, u64, u64, VoterConfig)>),
    Topology(oneshot::Sender<ShardTopology>),
}

struct PendingProposal {
    command: Command,
    reply: Option<oneshot::Sender<Result<Outcome, ClusterError>>>,
}

struct PendingCompact {
    target_slot: u64,
    reply: oneshot::Sender<Result<u64, ClusterError>>,
}

struct PeerTx {
    conn_id: u64,
    addr: SocketAddr,
    tx: mpsc::Sender<WireFrame>,
    evict_tx: watch::Sender<bool>,
}

struct NodeInner {
    cluster_id: String,
    worker: Worker,
    role: NodeRole,
    config_version: u64,
    max_frame_bytes: usize,
    max_pending_admits: usize,
    auto_compact_wal_entries: usize,
    auto_compact_wal_bytes: u64,
    listen_addr: SocketAddr,
    membership: Membership,
    tls_acceptor: TlsAcceptor,
    tls_connector: TlsConnector,
    server_dns_name: String,
    shards: BTreeMap<usize, mpsc::Sender<ShardInput>>,
    peers: Mutex<BTreeMap<NodeId, PeerTx>>,
    dial_locks: Mutex<BTreeMap<NodeId, Arc<AsyncMutex<()>>>>,
    next_conn_id: AtomicU64,
    next_transfer_id: AtomicU64,
    chunk_reassembly: Mutex<ChunkReassemblyTable>,
    rpc_waiters: Mutex<BTreeMap<u64, oneshot::Sender<RpcResult>>>,
    next_rpc_id: AtomicU64,
    accept_reservations: AtomicBool,
    reservations: Mutex<BTreeMap<u64, HandoffReservation>>,
    next_reservation_id: AtomicU64,
    blocked_peers: Mutex<BTreeSet<NodeId>>,
    drop_learn: AtomicBool,
    disk_crash: Mutex<Option<DiskCrashPoint>>,
    last_activity_ms: AtomicU64,
    shutdown_tx: watch::Sender<bool>,
}

/// Live Tokio TCP + mTLS cluster node handle.
#[derive(Clone)]
pub struct ClusterNode {
    inner: Arc<NodeInner>,
    tasks: Arc<Mutex<JoinSet<()>>>,
}

impl fmt::Debug for ClusterNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClusterNode")
            .field("worker", &self.inner.worker)
            .field("role", &self.inner.role)
            .field("listen_addr", &self.inner.listen_addr)
            .finish_non_exhaustive()
    }
}

impl ClusterNode {
    /// Start a live TCP + mTLS cluster node, opening real voter disk images (for voters),
    /// binding its listener, resolving configured static and DNS seeds, and starting background
    /// gossip and DNS refresh loops.
    pub async fn start(config: NodeConfig) -> Result<Self, ClusterError> {
        let boot = DiskReplicaStore::next_boot_id(&config.data_dir, config.node_id)?;
        let worker = Worker {
            node: config.node_id,
            boot,
        };
        let server_cfg = build_server_config(&config.tls)?;
        let client_cfg = build_client_config(&config.tls)?;
        let listener = TcpListener::bind(config.listen_addr).await?;
        let listen_addr = listener.local_addr()?;

        let (resolver, initial_seeds, dynamic_seeds) = resolve_initial_seeds(&config).await;

        let (shard_handles, shard_runners, initial_shard_voters) =
            bootstrap_shards(&config, worker)?;
        let membership = build_initial_membership(
            &config,
            &initial_seeds,
            &initial_shard_voters,
            boot,
            listen_addr,
        );

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let inner = Arc::new(NodeInner {
            cluster_id: config.cluster_id,
            worker,
            role: config.role,
            config_version: config.config_version,
            max_frame_bytes: config.max_frame_bytes,
            max_pending_admits: config.max_pending_admits.max(1),
            auto_compact_wal_entries: config.auto_compact_wal_entries,
            auto_compact_wal_bytes: config.auto_compact_wal_bytes,
            listen_addr,
            membership,
            tls_acceptor: TlsAcceptor::from(server_cfg),
            tls_connector: TlsConnector::from(client_cfg),
            server_dns_name: config.tls.server_dns_name,
            shards: shard_handles,
            peers: Mutex::new(BTreeMap::new()),
            dial_locks: Mutex::new(BTreeMap::new()),
            next_conn_id: AtomicU64::new(1),
            next_transfer_id: AtomicU64::new(1),
            chunk_reassembly: Mutex::new(ChunkReassemblyTable::default()),
            rpc_waiters: Mutex::new(BTreeMap::new()),
            next_rpc_id: AtomicU64::new(1),
            accept_reservations: AtomicBool::new(true),
            reservations: Mutex::new(BTreeMap::new()),
            next_reservation_id: AtomicU64::new(1),
            blocked_peers: Mutex::new(BTreeSet::new()),
            drop_learn: AtomicBool::new(false),
            disk_crash: Mutex::new(None),
            last_activity_ms: AtomicU64::new(0),
            shutdown_tx,
        });

        let mut tasks = JoinSet::new();
        for (shard, replica, disk, rx) in shard_runners {
            let node = Arc::clone(&inner);
            let sd = shutdown_rx.clone();
            tasks.spawn(run_voter_shard(node, shard, replica, disk, rx, sd));
        }
        {
            let node = Arc::clone(&inner);
            let sd = shutdown_rx.clone();
            tasks.spawn(run_accept_loop(node, listener, sd));
        }
        {
            let node = Arc::clone(&inner);
            let sd = shutdown_rx.clone();
            tasks.spawn(run_gossip_and_sync_loop(node, sd));
        }
        if !dynamic_seeds.is_empty() && !config.dns_discovery.refresh_interval.is_zero() {
            let node = Arc::clone(&inner);
            let sd = shutdown_rx;
            tasks.spawn(run_dns_refresh_loop(
                node,
                dynamic_seeds,
                resolver,
                config.dns_discovery.refresh_interval,
                sd,
            ));
        }

        let handle = Self {
            inner,
            tasks: Arc::new(Mutex::new(tasks)),
        };

        for (peer_id, addr) in initial_seeds {
            if peer_id != handle.node_id() {
                let _ = handle.connect_peer(peer_id, addr).await;
            }
        }

        Ok(handle)
    }

    /// Persistent node ID.
    #[must_use]
    pub fn node_id(&self) -> NodeId {
        self.inner.worker.node
    }

    /// Current `(node, boot)` worker incarnation.
    #[must_use]
    pub fn worker(&self) -> Worker {
        self.inner.worker
    }

    /// Bound TCP+mTLS socket address.
    #[must_use]
    pub fn listen_addr(&self) -> SocketAddr {
        self.inner.listen_addr
    }

    /// Snapshot of SWIM membership directory.
    #[must_use]
    pub fn peers(&self) -> Vec<PeerRecord> {
        self.inner.membership.snapshot()
    }

    /// Snapshot of our own SWIM [`PeerRecord`].
    #[must_use]
    pub fn self_record(&self) -> PeerRecord {
        self.inner.membership.self_record()
    }

    /// Current active voting group for shard 0 (updated via Joint Consensus or voter gossip).
    #[must_use]
    pub fn voters(&self) -> Vec<NodeId> {
        self.inner.membership.voters()
    }

    /// Current active voting group known for `shard`.
    #[must_use]
    pub fn voters_for_shard(&self, shard: usize) -> Vec<NodeId> {
        self.inner.membership.voters_for_shard(shard)
    }

    /// Update this node's advertised free capacity and propagate via SWIM gossip.
    pub fn update_free_capacity(&self, free_capacity: u32) {
        self.inner.membership.update_self_capacity(free_capacity);
    }

    /// Mark this node as `Draining` in SWIM so no new chats are placed here.
    pub fn begin_drain(&self) {
        self.inner.membership.mark_self_draining();
    }

    /// Resume this node from `Draining` back to `Alive` in SWIM, restoring nominal
    /// advertised capacity and propagating via higher incarnation.
    ///
    /// Returns `true` when the node transitioned out of `Draining`.
    #[must_use]
    pub fn end_drain(&self) -> bool {
        self.inner.membership.resume_self_from_drain()
    }

    /// Control whether this node accepts incoming `ReserveHandoff` capacity reservations.
    pub fn set_accept_handoff_reservations(&self, accept: bool) {
        self.inner
            .accept_reservations
            .store(accept, Ordering::SeqCst);
    }

    /// Number of currently live (unexpired) incoming handoff capacity reservations.
    #[must_use]
    pub fn active_reservations(&self) -> usize {
        let now = Instant::now();
        let mut map = self
            .inner
            .reservations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.retain(|_, res| res.expires_at > now);
        map.len()
    }

    /// Simulate a network partition by blocking traffic to/from `blocked` node IDs.
    pub fn set_blocked_peers(&self, blocked: &[NodeId]) {
        let mut set = self
            .inner
            .blocked_peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        set.clear();
        set.extend(blocked.iter().copied());
        let mut peers = self
            .inner
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for id in blocked {
            peers.remove(id);
        }
    }

    /// Fault-injection switch dropping outgoing `Message::Learn` packets (for quorum recovery tests).
    pub fn set_drop_learn(&self, drop_learn: bool) {
        self.inner.drop_learn.store(drop_learn, Ordering::SeqCst);
    }

    /// Arm a deterministic process-abort point on the next disk write (for child-process tests).
    pub fn arm_disk_crash(&self, point: Option<DiskCrashPoint>) {
        *self
            .inner
            .disk_crash
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = point;
    }

    /// Explicitly connect to peer `(peer_id, addr)` and perform mTLS + `Hello`/`JoinAck`.
    pub async fn connect_peer(
        &self,
        peer_id: NodeId,
        addr: SocketAddr,
    ) -> Result<(), ClusterError> {
        let _ = self.inner.membership.update_peer_addr(peer_id, addr);
        ensure_peer_connection(&self.inner, peer_id, addr).await
    }

    /// Propose `command` to `shard`, returning the quorum-committed [`Outcome`] or
    /// [`ClusterError::Unknown`] if quorum cannot confirm within `deadline`.
    pub async fn propose(
        &self,
        shard: usize,
        command: Command,
        deadline: Duration,
    ) -> Result<Outcome, ClusterError> {
        let started = Instant::now();
        if let Some(tx) = self.inner.shards.get(&shard) {
            let (reply_tx, reply_rx) = oneshot::channel();
            tx.send(ShardInput::Propose {
                command: command.clone(),
                reply: reply_tx,
            })
            .await
            .map_err(|_| ClusterError::Halted)?;
            match timeout(deadline, reply_rx).await {
                Ok(Ok(Err(ClusterError::NotVoter(_)))) => {
                    // Local replica is evicted or still joining: forward to active voters.
                }
                Ok(Ok(res)) => return res,
                Ok(Err(_)) => return Err(ClusterError::Halted),
                Err(_) => return Err(ClusterError::Unknown),
            }
        }
        let rem = deadline.saturating_sub(started.elapsed());
        if rem.is_zero() {
            return Err(ClusterError::Unknown);
        }
        let bytes = encode_command(&command);
        let result = self
            .call_voter_rpc(shard, RpcBody::Propose { command: bytes }, rem)
            .await?;
        match result {
            RpcResult::Outcome(raw) => decode_outcome(&raw)
                .map_err(|e| ClusterError::Wire(WireError::Decode(format!("{e:?}")))),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, .. } if code == "backpressure" => {
                Err(ClusterError::AdmissionBackpressure)
            }
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Chat(_) | RpcResult::Reservation { .. } => Err(ClusterError::Unknown),
        }
    }

    /// Execute a quorum `Barrier` on `shard` and return the committed state of `key`.
    pub async fn read_chat_quorum(
        &self,
        shard: usize,
        key: ChatKey,
        deadline: Duration,
    ) -> Result<Option<WireChatView>, ClusterError> {
        let started = Instant::now();
        if let Some(tx) = self.inner.shards.get(&shard) {
            let (bar_tx, bar_rx) = oneshot::channel();
            tx.send(ShardInput::Propose {
                command: Command::Barrier,
                reply: bar_tx,
            })
            .await
            .map_err(|_| ClusterError::Halted)?;
            match timeout(deadline, bar_rx).await {
                Ok(Ok(Ok(_))) => {
                    let (reply_tx, reply_rx) = oneshot::channel();
                    tx.send(ShardInput::ReadChat {
                        key,
                        reply: reply_tx,
                    })
                    .await
                    .map_err(|_| ClusterError::Halted)?;
                    return reply_rx.await.map_err(|_| ClusterError::Halted);
                }
                Ok(Ok(Err(ClusterError::NotVoter(_)))) => {
                    // Forward linearizable read to active voters.
                }
                Ok(Ok(Err(err))) => return Err(err),
                Ok(Err(_)) => return Err(ClusterError::Halted),
                Err(_) => return Err(ClusterError::Unknown),
            }
        }
        let rem = deadline.saturating_sub(started.elapsed());
        if rem.is_zero() {
            return Err(ClusterError::Unknown);
        }
        let result = self
            .call_voter_rpc(
                shard,
                RpcBody::ReadChat {
                    bot: key.bot,
                    chat: key.chat,
                    scope: key.scope,
                },
                rem,
            )
            .await?;
        match result {
            RpcResult::Chat(view) => Ok(view),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Outcome(_) | RpcResult::Reservation { .. } => Err(ClusterError::Unknown),
        }
    }

    /// Inspect local replicated state of `key` on `shard` without issuing a quorum `Barrier` (voters only).
    pub async fn local_chat_view(
        &self,
        shard: usize,
        key: ChatKey,
    ) -> Result<Option<WireChatView>, ClusterError> {
        let tx = self
            .inner
            .shards
            .get(&shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ShardInput::ReadChat {
            key,
            reply: reply_tx,
        })
        .await
        .map_err(|_| ClusterError::Halted)?;
        reply_rx.await.map_err(|_| ClusterError::Halted)
    }

    /// Wait until any in-flight turn on `key` commits `Finish`, then return a linearizable
    /// quorum-confirmed [`WireChatView`] without spamming quorum `Barrier` proposals.
    pub(crate) async fn wait_chat_quiescent(
        &self,
        shard: usize,
        key: &ChatKey,
        deadline: Duration,
    ) -> Result<WireChatView, ClusterError> {
        let started = Instant::now();
        let is_voter = self.inner.shards.contains_key(&shard);
        let mut last_quorum_probe = Instant::now();
        loop {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                return Err(ClusterError::HandoffAborted);
            }
            if is_voter {
                if let Some(local) = self.local_chat_view(shard, key.clone()).await?
                    && !local.running
                {
                    let confirmed = self
                        .read_chat_quorum(shard, key.clone(), rem)
                        .await?
                        .ok_or(ClusterError::HandoffAborted)?;
                    if !confirmed.running {
                        return Ok(confirmed);
                    }
                }
                if last_quorum_probe.elapsed() >= Duration::from_millis(120) {
                    last_quorum_probe = Instant::now();
                    let confirmed = self
                        .read_chat_quorum(shard, key.clone(), rem)
                        .await?
                        .ok_or(ClusterError::HandoffAborted)?;
                    if !confirmed.running {
                        return Ok(confirmed);
                    }
                }
                sleep(Duration::from_millis(10).min(rem)).await;
            } else {
                let confirmed = self
                    .read_chat_quorum(shard, key.clone(), rem)
                    .await?
                    .ok_or(ClusterError::HandoffAborted)?;
                if !confirmed.running {
                    return Ok(confirmed);
                }
                sleep(Duration::from_millis(40).min(rem)).await;
            }
        }
    }

    /// Inspect local replicated suffix log length for `shard` (voters only).
    pub async fn local_log_len(&self, shard: usize) -> Result<usize, ClusterError> {
        let tx = self
            .inner
            .shards
            .get(&shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ShardInput::LogLen(reply_tx))
            .await
            .map_err(|_| ClusterError::Halted)?;
        reply_rx.await.map_err(|_| ClusterError::Halted)
    }

    /// Inspect local `(base_slot, last_slot, config_version, VoterConfig)` for `shard`.
    pub async fn local_shard_meta(
        &self,
        shard: usize,
    ) -> Result<(u64, u64, u64, VoterConfig), ClusterError> {
        let tx = self
            .inner
            .shards
            .get(&shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ShardInput::LocalMeta(reply_tx))
            .await
            .map_err(|_| ClusterError::Halted)?;
        reply_rx.await.map_err(|_| ClusterError::Halted)
    }

    /// Compact the local durable consensus log for `shard` up to `up_to_slot` inclusive,
    /// returning the new durable `base_slot` once `fsync`ed.
    pub async fn compact_shard(
        &self,
        shard: usize,
        up_to_slot: u64,
        deadline: Duration,
    ) -> Result<u64, ClusterError> {
        let tx = self
            .inner
            .shards
            .get(&shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ShardInput::Compact {
            up_to_slot,
            reply: reply_tx,
        })
        .await
        .map_err(|_| ClusterError::Halted)?;
        match timeout(deadline, reply_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(ClusterError::Halted),
            Err(_) => Err(ClusterError::Unknown),
        }
    }

    /// Execute two-phase Joint Consensus reconfiguration (`ReconfigureJoint` ->
    /// `ReconfigureFinalize`) on `shard`, returning the final shard `config_version`.
    pub async fn reconfigure_voters(
        &self,
        shard: usize,
        new_voters: Vec<NodeId>,
        deadline: Duration,
    ) -> Result<u64, ClusterError> {
        let joint = self
            .propose(shard, Command::ReconfigureJoint { new_voters }, deadline)
            .await?;
        let Outcome::Reconfigured { .. } = joint else {
            return Err(ClusterError::Rejected {
                code: "reconfig_rejected".into(),
                message: format!("ReconfigureJoint rejected: {joint:?}"),
            });
        };
        let finalized = self
            .propose(shard, Command::ReconfigureFinalize, deadline)
            .await?;
        match finalized {
            Outcome::Reconfigured { config_version } => Ok(config_version),
            other => Err(ClusterError::Rejected {
                code: "reconfig_finalize_rejected".into(),
                message: format!("ReconfigureFinalize rejected: {other:?}"),
            }),
        }
    }

    /// Trigger an immediate `Event::Sync` catch-up request on `shard`.
    pub async fn trigger_sync(&self, shard: usize) -> Result<(), ClusterError> {
        let tx = self
            .inner
            .shards
            .get(&shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        tx.send(ShardInput::Event(Event::Sync))
            .await
            .map_err(|_| ClusterError::Halted)
    }

    /// Request capacity reservation on candidate peer `target_node` before proposing `Drain`.
    pub async fn reserve_handoff_on_peer(
        &self,
        target_node: NodeId,
        key: &ChatKey,
        required_capability: Option<String>,
        ttl: Duration,
        deadline: Duration,
    ) -> Result<Result<HandoffReservationGrant, String>, ClusterError> {
        let body = RpcBody::ReserveHandoff {
            bot: key.bot,
            chat: key.chat,
            scope: key.scope.clone(),
            required_capability,
            ttl_ms: u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX),
        };
        let res = self.send_peer_rpc(target_node, 0, body, deadline).await?;
        match res {
            RpcResult::Reservation {
                accepted: true,
                reservation_id,
                boot_id,
                ..
            } => Ok(Ok(HandoffReservationGrant {
                reservation_id,
                boot_id,
            })),
            RpcResult::Reservation {
                accepted: false,
                reason,
                ..
            } => Ok(Err(reason.unwrap_or_else(|| "candidate refused".into()))),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Outcome(_) | RpcResult::Chat(_) => Err(ClusterError::Unknown),
        }
    }

    /// Verify that `reservation_id` is still held by `target_node` for `key` on `expected_boot`.
    pub async fn verify_handoff_on_peer(
        &self,
        target_node: NodeId,
        key: &ChatKey,
        reservation_id: u64,
        expected_boot: u64,
        deadline: Duration,
    ) -> Result<bool, ClusterError> {
        let res = self
            .send_peer_rpc(
                target_node,
                0,
                RpcBody::VerifyReservation {
                    reservation_id,
                    bot: key.bot,
                    chat: key.chat,
                    scope: key.scope.clone(),
                    expected_boot,
                },
                deadline,
            )
            .await?;
        Ok(matches!(res, RpcResult::Reservation { accepted: true, .. }))
    }

    /// Release a previously acquired handoff reservation for `key` on `target_node`.
    ///
    /// Returns `Ok(true)` if the reservation was owned by this requester for `key` and removed.
    pub async fn release_handoff_on_peer(
        &self,
        target_node: NodeId,
        key: &ChatKey,
        reservation_id: u64,
        deadline: Duration,
    ) -> Result<bool, ClusterError> {
        let res = self
            .send_peer_rpc(
                target_node,
                0,
                RpcBody::ReleaseHandoff {
                    reservation_id,
                    bot: key.bot,
                    chat: key.chat,
                    scope: key.scope.clone(),
                },
                deadline,
            )
            .await?;
        Ok(matches!(res, RpcResult::Reservation { accepted: true, .. }))
    }

    /// Best-effort cleanup proposing `Command::Abort` if `key` is still draining and idle.
    pub(crate) async fn try_abort_draining(
        &self,
        shard: usize,
        key: &ChatKey,
        current_owner: Owner,
        deadline: Duration,
    ) -> Option<Owner> {
        let half = deadline / 2;
        let view = match self.wait_chat_quiescent(shard, key, half).await {
            Ok(v) => v,
            Err(_) => self
                .read_chat_quorum(shard, key.clone(), half)
                .await
                .ok()??,
        };
        if view.draining_to.is_none() || view.running {
            return None;
        }
        let abort_out = self
            .propose(
                shard,
                Command::Abort {
                    key: key.clone(),
                    owner: current_owner,
                    done: view.done,
                },
                deadline
                    .saturating_sub(half)
                    .max(Duration::from_millis(250)),
            )
            .await
            .ok()?;
        match abort_out {
            Outcome::Owned(resumed) => Some(resumed),
            _ => None,
        }
    }

    /// Execute a planned handoff (`Drain` -> await in-flight `Finish` -> read snapshot ->
    /// schema check -> `Activate` or `Abort`) per `distributed-chats.md#handoff`.
    pub async fn handoff(
        &self,
        shard: usize,
        key: ChatKey,
        current_owner: Owner,
        target: Worker,
        schema_compatible: impl FnOnce(&[u8]) -> bool,
        deadline: Duration,
    ) -> Result<Owner, ClusterError> {
        let start = Instant::now();
        let drain_out = self
            .propose(
                shard,
                Command::Drain {
                    key: key.clone(),
                    owner: current_owner,
                    to: target,
                },
                deadline,
            )
            .await?;
        if drain_out != Outcome::Draining {
            return Err(ClusterError::HandoffAborted);
        }
        // Wait for any in-flight turn (`running == true`) to finish before `Activate`.
        let rem = deadline.saturating_sub(start.elapsed());
        let view = match self.wait_chat_quiescent(shard, &key, rem).await {
            Ok(v) => v,
            Err(err) => {
                let _ = self
                    .try_abort_draining(shard, &key, current_owner, Duration::from_secs(1))
                    .await;
                return Err(err);
            }
        };
        if !schema_compatible(&view.snapshot) {
            let _ = self
                .propose(
                    shard,
                    Command::Abort {
                        key,
                        owner: current_owner,
                        done: view.done,
                    },
                    deadline,
                )
                .await?;
            return Err(ClusterError::HandoffAborted);
        }
        match self
            .propose(
                shard,
                Command::Activate {
                    key,
                    owner: current_owner,
                    to: target,
                    done: view.done,
                },
                deadline,
            )
            .await?
        {
            Outcome::Owned(new_owner) => Ok(new_owner),
            _ => Err(ClusterError::HandoffAborted),
        }
    }

    async fn send_peer_rpc(
        &self,
        peer: NodeId,
        shard: usize,
        body: RpcBody,
        deadline: Duration,
    ) -> Result<RpcResult, ClusterError> {
        if is_blocked(&self.inner, peer) {
            return Err(ClusterError::Unknown);
        }
        let addr = self
            .inner
            .membership
            .addr_of(peer)
            .ok_or(ClusterError::Unknown)?;
        ensure_peer_connection(&self.inner, peer, addr).await?;
        let req_id = self.inner.next_rpc_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.inner
            .rpc_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(req_id, tx);
        let frame = WireFrame::RpcRequest {
            req_id,
            shard,
            body,
        };
        if send_frame_to_peer(&self.inner, peer, frame).await.is_err() {
            self.inner
                .rpc_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&req_id);
            return Err(ClusterError::Unknown);
        }
        match timeout(deadline, rx).await {
            Ok(Ok(res)) => Ok(res),
            Ok(Err(_)) => Err(ClusterError::Unknown),
            Err(_) => {
                self.inner
                    .rpc_waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&req_id);
                Err(ClusterError::Unknown)
            }
        }
    }

    async fn call_voter_rpc(
        &self,
        shard: usize,
        body: RpcBody,
        deadline: Duration,
    ) -> Result<RpcResult, ClusterError> {
        let started = Instant::now();
        let mut tried = BTreeSet::new();
        let mut last_result: Option<RpcResult> = None;
        loop {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                break;
            }
            let candidates: Vec<NodeId> = self
                .inner
                .membership
                .voters_for_shard(shard)
                .into_iter()
                .filter(|&v| {
                    v != self.inner.worker.node
                        && !tried.contains(&v)
                        && !is_blocked(&self.inner, v)
                })
                .collect();
            let Some(&voter) = candidates.first() else {
                break;
            };
            tried.insert(voter);
            let remaining_count = u32::try_from(candidates.len()).unwrap_or(1).max(1);
            let per_try = (rem / remaining_count)
                .max(Duration::from_millis(800))
                .min(rem);
            match self
                .send_peer_rpc(voter, shard, body.clone(), per_try)
                .await
            {
                Ok(RpcResult::Error { code, message })
                    if code == "not_voter" || code == "unknown" =>
                {
                    last_result = Some(RpcResult::Error { code, message });
                }
                Ok(res) => return Ok(res),
                Err(_) => {}
            }
        }
        last_result.ok_or(ClusterError::Unknown)
    }

    /// Collect a live cluster diagnostic snapshot covering SWIM peers, every local shard's
    /// Paxos slots, voter config, steady-state leader, proposal queues, disk footprint,
    /// ownership balance, and in-flight handoffs.
    pub async fn cluster_topology(&self) -> ClusterTopology {
        let peers = self
            .inner
            .membership
            .snapshot()
            .into_iter()
            .map(|p| PeerTopologyView {
                node_id: p.node_id,
                boot_id: p.boot_id,
                addr: p.addr.to_string(),
                role: format!("{:?}", p.role),
                state: format!("{:?}", p.state),
                incarnation: p.incarnation,
                free_capacity: p.free_capacity,
            })
            .collect();
        let mut shards = Vec::with_capacity(self.inner.shards.len());
        for tx in self.inner.shards.values() {
            let (reply_tx, reply_rx) = oneshot::channel();
            if tx.send(ShardInput::Topology(reply_tx)).await.is_ok()
                && let Ok(Ok(view)) = timeout(Duration::from_secs(1), reply_rx).await
            {
                shards.push(view);
            }
        }
        ClusterTopology {
            cluster_id: self.inner.cluster_id.clone(),
            node_id: self.inner.worker.node,
            boot_id: self.inner.worker.boot,
            role: format!("{:?}", self.inner.role),
            listen_addr: self.inner.listen_addr.to_string(),
            peers,
            shards,
        }
    }

    /// Announce `Draining`, close listeners and peer links, and await full task quiescence.
    pub async fn shutdown(self) {
        self.inner.membership.mark_self_draining();
        let _ = self.inner.shutdown_tx.send(true);
        self.inner
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.inner
            .rpc_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let mut taken = {
            let mut guard = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            mem::take(&mut *guard)
        };
        taken.abort_all();
        while taken.join_next().await.is_some() {}
    }
}

fn is_blocked(inner: &NodeInner, peer: NodeId) -> bool {
    inner
        .blocked_peers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&peer)
}

type InitialSeedPlan = (
    Arc<dyn HostResolver>,
    Vec<(NodeId, SocketAddr)>,
    Vec<(NodeId, String, u16)>,
);

async fn resolve_initial_seeds(config: &NodeConfig) -> InitialSeedPlan {
    let resolver: Arc<dyn HostResolver> = config
        .host_resolver
        .clone()
        .unwrap_or_else(|| Arc::new(TokioHostResolver));

    let remote_seed_endpoints: Vec<(NodeId, SeedEndpoint)> = config
        .seed_endpoints
        .iter()
        .filter(|(peer_id, _)| *peer_id != config.node_id)
        .cloned()
        .collect();

    let resolved_seeds = if remote_seed_endpoints.is_empty() {
        ResolvedSeeds::default()
    } else {
        resolve_seed_endpoints(
            &remote_seed_endpoints,
            resolver.as_ref(),
            &config.dns_discovery,
        )
        .await
    };

    for (peer_id, endpoint, err) in &resolved_seeds.unresolved {
        debug!(
            peer_id,
            endpoint = %endpoint,
            error = %err,
            "seed endpoint unresolved at startup; periodic DNS refresh will retry"
        );
    }

    let mut merged_seeds: BTreeMap<NodeId, SocketAddr> = BTreeMap::new();
    for &(peer_id, addr) in &config.seeds {
        if peer_id != config.node_id {
            merged_seeds.insert(peer_id, addr);
        }
    }
    for &(peer_id, addr) in &resolved_seeds.resolved {
        if peer_id != config.node_id {
            merged_seeds.insert(peer_id, addr);
        }
    }
    let initial_seeds: Vec<(NodeId, SocketAddr)> = merged_seeds.into_iter().collect();

    let dynamic_seeds: Vec<(NodeId, String, u16)> = remote_seed_endpoints
        .into_iter()
        .filter_map(|(peer_id, endpoint)| match endpoint {
            SeedEndpoint::HostPort { host, port } => Some((peer_id, host, port)),
            SeedEndpoint::Addr(_) => None,
        })
        .collect();

    (resolver, initial_seeds, dynamic_seeds)
}

fn build_initial_membership(
    config: &NodeConfig,
    initial_seeds: &[(NodeId, SocketAddr)],
    shard_voters: &[(usize, u64, Vec<NodeId>)],
    boot: u64,
    listen_addr: SocketAddr,
) -> Membership {
    let self_record = PeerRecord {
        node_id: config.node_id,
        boot_id: boot,
        addr: listen_addr,
        role: config.role,
        state: PeerState::Alive,
        incarnation: 1,
        free_capacity: config.initial_free_capacity,
        capabilities: config.capabilities.clone(),
    };
    let initial_voters = shard_voters
        .first()
        .map_or_else(|| config.voters.clone(), |(_, _, v)| v.clone());
    let membership = Membership::new(self_record, initial_voters.clone());
    for (shard, ver, voters) in shard_voters {
        membership.set_shard_voters(*shard, *ver, voters.clone());
    }
    for &(peer_id, addr) in initial_seeds {
        if peer_id != config.node_id {
            let _ = membership.update_peer_addr(peer_id, addr);
        }
    }
    membership
}

type ShardRunner = (
    usize,
    Replica,
    Arc<DiskReplicaStore>,
    mpsc::Receiver<ShardInput>,
);

type ShardHandles = BTreeMap<usize, mpsc::Sender<ShardInput>>;

type InitialShardVoters = Vec<(usize, u64, Vec<NodeId>)>;

fn bootstrap_shards(
    config: &NodeConfig,
    worker: Worker,
) -> Result<(ShardHandles, Vec<ShardRunner>, InitialShardVoters), ClusterError> {
    let mut shard_handles = BTreeMap::new();
    let mut shard_runners = Vec::new();
    let mut initial_shard_voters = Vec::new();
    if config.role == NodeRole::Voter {
        for &shard in &config.shards {
            let (disk, durable) = DiskReplicaStore::open(
                &config.data_dir,
                shard,
                config.node_id,
                config.voters.clone(),
                config.entity_scope,
                config.capacity,
                config.max_attempts,
                config.require_existing_disk,
            )?;
            let replica = Replica::open(worker, durable);
            initial_shard_voters.push((
                shard,
                replica.config_version(),
                replica.config().all_voters(),
            ));
            let (tx, rx) = mpsc::channel(256);
            shard_handles.insert(shard, tx);
            shard_runners.push((shard, replica, Arc::new(disk), rx));
        }
    }
    Ok((shard_handles, shard_runners, initial_shard_voters))
}

fn build_chat_view(replica: &Replica, key: &ChatKey) -> Option<WireChatView> {
    replica.machine().chat(key).map(|chat| WireChatView {
        owner: chat.owner.map(|o| (o.worker.node, o.worker.boot, o.epoch)),
        running: chat.running.is_some(),
        draining_to: chat.draining_to.map(|w| (w.node, w.boot)),
        done: chat.done,
        snapshot: chat.snapshot.clone(),
        inbox: chat.inbox.iter().cloned().collect(),
        outbox: chat
            .outbox
            .iter()
            .map(|i| (i.seq, i.index, i.payload.clone()))
            .collect(),
        committed: chat
            .committed
            .iter()
            .map(|(seq, list)| (*seq, list.clone()))
            .collect(),
    })
}

enum ActiveProposal {
    Single(PendingProposal),
    Batch(Vec<PendingProposal>),
}

impl ActiveProposal {
    fn is_cancelled(&self) -> bool {
        match self {
            Self::Single(p) => p.reply.as_ref().is_none_or(oneshot::Sender::is_closed),
            Self::Batch(items) => items
                .iter()
                .all(|p| p.reply.as_ref().is_none_or(oneshot::Sender::is_closed)),
        }
    }

    fn command(&self) -> Command {
        match self {
            Self::Single(p) => p.command.clone(),
            Self::Batch(items) => Command::Batch(items.iter().map(|p| p.command.clone()).collect()),
        }
    }

    fn resolve(self, outcome: Outcome) {
        match self {
            Self::Single(p) => {
                if let Some(reply) = p.reply {
                    let _ = reply.send(Ok(outcome));
                }
            }
            Self::Batch(items) => match outcome {
                Outcome::Batch(outcomes) => {
                    for (pending, out) in items.into_iter().zip(outcomes) {
                        if let Some(reply) = pending.reply {
                            let _ = reply.send(Ok(out));
                        }
                    }
                }
                other => {
                    for pending in items {
                        if let Some(reply) = pending.reply {
                            let _ = reply.send(Ok(other.clone()));
                        }
                    }
                }
            },
        }
    }

    fn fail(self, make_err: impl Fn() -> ClusterError) {
        match self {
            Self::Single(p) => {
                if let Some(reply) = p.reply {
                    let _ = reply.send(Err(make_err()));
                }
            }
            Self::Batch(items) => {
                for pending in items {
                    if let Some(reply) = pending.reply {
                        let _ = reply.send(Err(make_err()));
                    }
                }
            }
        }
    }
}

fn pop_next_live_proposal(
    control_queue: &mut VecDeque<PendingProposal>,
    admit_queue: &mut VecDeque<PendingProposal>,
) -> Option<PendingProposal> {
    while let Some(next) = control_queue
        .pop_front()
        .or_else(|| admit_queue.pop_front())
    {
        if !next.reply.as_ref().is_some_and(oneshot::Sender::is_closed) {
            return Some(next);
        }
    }
    None
}

fn pop_next_batchable(queue: &mut VecDeque<PendingProposal>) -> Option<PendingProposal> {
    while let Some(front) = queue.front() {
        if front.reply.as_ref().is_some_and(oneshot::Sender::is_closed) {
            let _ = queue.pop_front();
            continue;
        }
        if front.command.is_batchable() {
            return queue.pop_front();
        }
        return None;
    }
    None
}

/// Dequeue either one standalone command or a group-committed [`Command::Batch`] of up to
/// [`MAX_GROUP_COMMIT_BATCH`] queued batchable commands (preserving control priority).
fn pop_next_active_proposal(
    control_queue: &mut VecDeque<PendingProposal>,
    admit_queue: &mut VecDeque<PendingProposal>,
) -> Option<(ActiveProposal, Command)> {
    let first = pop_next_live_proposal(control_queue, admit_queue)?;
    if !first.command.is_batchable() {
        let cmd = first.command.clone();
        return Some((ActiveProposal::Single(first), cmd));
    }
    let mut batch = Vec::new();
    batch.push(first);
    while batch.len() < MAX_GROUP_COMMIT_BATCH {
        if let Some(next) = pop_next_batchable(control_queue) {
            batch.push(next);
        } else if let Some(next) = pop_next_batchable(admit_queue) {
            batch.push(next);
        } else {
            break;
        }
    }
    if batch.len() == 1 {
        let only = batch.pop().expect("len == 1");
        let cmd = only.command.clone();
        Some((ActiveProposal::Single(only), cmd))
    } else {
        let cmds: Vec<Command> = batch.iter().map(|p| p.command.clone()).collect();
        Some((ActiveProposal::Batch(batch), Command::Batch(cmds)))
    }
}

struct PersistJob {
    id: WriteId,
    delta: WalDelta,
    crash_point: Option<DiskCrashPoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ShardTimerKind {
    Replica(TimerId),
    RetryActive,
}

#[derive(Default)]
struct ShardTimerQueue {
    heap: BinaryHeap<Reverse<(Instant, u64, ShardTimerKind)>>,
    next_seq: u64,
    retry_scheduled: bool,
}

impl ShardTimerQueue {
    fn schedule_replica(&mut self, id: TimerId, delay: Duration) {
        let due = Instant::now() + delay;
        self.next_seq = self.next_seq.saturating_add(1);
        self.heap
            .push(Reverse((due, self.next_seq, ShardTimerKind::Replica(id))));
    }

    fn schedule_retry(&mut self, delay: Duration) {
        if self.retry_scheduled {
            return;
        }
        self.retry_scheduled = true;
        let due = Instant::now() + delay;
        self.next_seq = self.next_seq.saturating_add(1);
        self.heap
            .push(Reverse((due, self.next_seq, ShardTimerKind::RetryActive)));
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.heap.peek().map(|Reverse((at, _, _))| *at)
    }

    fn pop_due(&mut self, now: Instant) -> Option<ShardTimerKind> {
        let Reverse((due, _, _)) = *self.heap.peek()?;
        if due <= now {
            let Reverse((_, _, kind)) = self.heap.pop()?;
            if kind == ShardTimerKind::RetryActive {
                self.retry_scheduled = false;
            }
            Some(kind)
        } else {
            None
        }
    }
}

struct ShardDriverState {
    control_queue: VecDeque<PendingProposal>,
    admit_queue: VecDeque<PendingProposal>,
    active_proposal: Option<ActiveProposal>,
    compact_waiters: Vec<PendingCompact>,
    timers: ShardTimerQueue,
    auto_compact_target: u64,
}

impl ShardDriverState {
    fn new() -> Self {
        Self {
            control_queue: VecDeque::new(),
            admit_queue: VecDeque::new(),
            active_proposal: None,
            compact_waiters: Vec::new(),
            timers: ShardTimerQueue::default(),
            auto_compact_target: 0,
        }
    }

    fn resolve_compactions(&mut self, base_slot: u64) {
        if self.auto_compact_target > 0 && base_slot >= self.auto_compact_target {
            self.auto_compact_target = 0;
        }
        let mut remaining = Vec::new();
        for waiter in self.compact_waiters.drain(..) {
            if base_slot >= waiter.target_slot {
                let _ = waiter.reply.send(Ok(base_slot));
            } else {
                remaining.push(waiter);
            }
        }
        self.compact_waiters = remaining;
    }

    fn fail_proposals_not_voter(&mut self, shard: usize) {
        if let Some(active) = self.active_proposal.take() {
            active.fail(|| ClusterError::NotVoter(shard));
        }
        for pending in self
            .control_queue
            .drain(..)
            .chain(self.admit_queue.drain(..))
        {
            if let Some(reply) = pending.reply {
                let _ = reply.send(Err(ClusterError::NotVoter(shard)));
            }
        }
    }

    fn halt_all(&mut self) {
        if let Some(active) = self.active_proposal.take() {
            active.fail(|| ClusterError::Halted);
        }
        for pending in self
            .control_queue
            .drain(..)
            .chain(self.admit_queue.drain(..))
        {
            if let Some(reply) = pending.reply {
                let _ = reply.send(Err(ClusterError::Halted));
            }
        }
        for waiter in self.compact_waiters.drain(..) {
            let _ = waiter.reply.send(Err(ClusterError::Halted));
        }
    }
}

fn enqueue_shard_proposal(
    node: &NodeInner,
    shard: usize,
    command: Command,
    reply: oneshot::Sender<Result<Outcome, ClusterError>>,
    replica: &Replica,
    driver: &mut ShardDriverState,
) {
    if !replica.can_vote() {
        let _ = reply.send(Err(ClusterError::NotVoter(shard)));
        return;
    }
    node.last_activity_ms.fetch_add(1, Ordering::Relaxed);
    let is_admit = matches!(command, Command::Admit { .. });
    if is_admit && driver.admit_queue.len() >= node.max_pending_admits {
        let _ = reply.send(Err(ClusterError::AdmissionBackpressure));
        return;
    }
    let pending = PendingProposal {
        command,
        reply: Some(reply),
    };
    if is_admit {
        driver.admit_queue.push_back(pending);
    } else {
        driver.control_queue.push_back(pending);
    }
}

/// Greedily drain ready `Propose` inputs from `rx` into the shard queues so idle
/// bursts immediately launch as one `Command::Batch` instead of single-slot rounds.
fn drain_ready_proposals(
    rx: &mut mpsc::Receiver<ShardInput>,
    deferred: &mut VecDeque<ShardInput>,
    node: &NodeInner,
    shard: usize,
    replica: &Replica,
    driver: &mut ShardDriverState,
) {
    let mut drained = 0_usize;
    while drained < MAX_GROUP_COMMIT_BATCH {
        match rx.try_recv() {
            Ok(ShardInput::Propose { command, reply }) => {
                enqueue_shard_proposal(node, shard, command, reply, replica, driver);
                drained += 1;
            }
            Ok(other) => {
                deferred.push_back(other);
                drained += 1;
            }
            Err(_) => break,
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single-task voter shard loop coordinates dedicated WAL writer, timer wheel, and biased select"
)]
async fn run_voter_shard(
    node: Arc<NodeInner>,
    shard: usize,
    mut replica: Replica,
    disk: Arc<DiskReplicaStore>,
    mut rx: mpsc::Receiver<ShardInput>,
    mut shutdown: watch::Receiver<bool>,
) {
    let self_tx = node.shards[&shard].clone();
    let mut driver = ShardDriverState::new();
    let mut deferred_inputs: VecDeque<ShardInput> = VecDeque::new();

    // Dedicated per-shard blocking disk writer thread: preserves strict FIFO WAL order
    // and eliminates per-Action::Persist `tokio::spawn` + `spawn_blocking` churn.
    let (persist_tx, mut persist_rx) = mpsc::unbounded_channel::<PersistJob>();
    let (persist_done_tx, mut persist_done_rx) = mpsc::unbounded_channel::<Event>();
    let writer_disk = Arc::clone(&disk);
    let writer_handle = spawn_blocking(move || {
        while let Some(job) = persist_rx.blocking_recv() {
            let ev = match writer_disk.persist(&job.delta, job.crash_point) {
                Ok(_) => Event::Persisted(job.id),
                Err(_) => Event::StorageFailed(job.id),
            };
            if persist_done_tx.send(ev).is_err() {
                break;
            }
        }
    });

    loop {
        if *shutdown.borrow() {
            break;
        }
        let input = if let Ok(ev) = persist_done_rx.try_recv() {
            ShardInput::Event(ev)
        } else if let Some(queued) = deferred_inputs.pop_front() {
            queued
        } else if let Some(timer_kind) = driver.timers.pop_due(Instant::now()) {
            match timer_kind {
                ShardTimerKind::Replica(id) => ShardInput::Event(Event::Timeout(id)),
                ShardTimerKind::RetryActive => ShardInput::RetryActive,
            }
        } else if let Some(next_due) = driver.timers.next_deadline() {
            tokio::select! {
                biased;
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
                ev = persist_done_rx.recv() => match ev {
                    Some(ev) => ShardInput::Event(ev),
                    None => break,
                },
                () = sleep_until(next_due) => {
                    let Some(kind) = driver.timers.pop_due(Instant::now()) else {
                        continue;
                    };
                    match kind {
                        ShardTimerKind::Replica(id) => ShardInput::Event(Event::Timeout(id)),
                        ShardTimerKind::RetryActive => ShardInput::RetryActive,
                    }
                }
                item = rx.recv() => match item {
                    Some(item) => item,
                    None => break,
                },
            }
        } else {
            tokio::select! {
                biased;
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
                ev = persist_done_rx.recv() => match ev {
                    Some(ev) => ShardInput::Event(ev),
                    None => break,
                },
                item = rx.recv() => match item {
                    Some(item) => item,
                    None => break,
                },
            }
        };

        let Some(actions) = handle_shard_input(
            input,
            &mut rx,
            &mut deferred_inputs,
            &node,
            shard,
            &disk,
            &mut replica,
            &mut driver,
        ) else {
            continue;
        };

        if process_replica_actions(
            &node,
            shard,
            &persist_tx,
            &self_tx,
            &mut rx,
            &mut deferred_inputs,
            actions,
            &mut driver,
            &mut replica,
        ) {
            break;
        }
    }

    drop(persist_tx);
    let _ = writer_handle.await;
}

#[expect(
    clippy::too_many_arguments,
    reason = "shard proposal helper coordinates batch draining, deferred queue, and replica state"
)]
fn handle_shard_propose(
    node: &NodeInner,
    shard: usize,
    command: Command,
    reply: oneshot::Sender<Result<Outcome, ClusterError>>,
    rx: &mut mpsc::Receiver<ShardInput>,
    deferred: &mut VecDeque<ShardInput>,
    replica: &mut Replica,
    driver: &mut ShardDriverState,
) -> Option<Vec<Action>> {
    enqueue_shard_proposal(node, shard, command, reply, replica, driver);
    if driver.active_proposal.is_none() {
        drain_ready_proposals(rx, deferred, node, shard, replica, driver);
        let (next, cmd) =
            pop_next_active_proposal(&mut driver.control_queue, &mut driver.admit_queue)?;
        driver.active_proposal = Some(next);
        Some(replica.step(Event::Propose(cmd)))
    } else {
        None
    }
}

fn build_shard_topology(
    shard: usize,
    disk: &DiskReplicaStore,
    replica: &Replica,
    driver: &ShardDriverState,
) -> ShardTopology {
    let mut ownership_by_node: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut draining_chats = 0;
    let mut total_inbox = 0;
    let mut total_outbox = 0;
    let mut chats_count = 0;
    for (_, chat) in replica.machine().chats() {
        chats_count += 1;
        if let Some(owner) = chat.owner {
            *ownership_by_node.entry(owner.worker.node).or_insert(0) += 1;
        }
        if chat.draining_to.is_some() {
            draining_chats += 1;
        }
        total_inbox += chat.inbox.len();
        total_outbox += chat.outbox.len();
    }
    ShardTopology {
        shard,
        base_slot: replica.base_slot(),
        last_slot: replica.last_slot(),
        log_len: replica.log().len(),
        config_version: replica.config_version(),
        is_joint_config: replica.config().is_joint(),
        voters: replica.config().all_voters(),
        steady_leader: replica.steady_leader().map(|b| (b.counter, b.node)),
        control_queue_len: driver.control_queue.len(),
        admit_queue_len: driver.admit_queue.len(),
        has_active_proposal: driver.active_proposal.is_some(),
        chats_count,
        ownership_by_node,
        draining_chats,
        total_inbox,
        total_outbox,
        receipt_count: replica.machine().receipt_count(),
        disk_bytes: disk.total_disk_bytes(),
    }
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "shard event handler coordinates rx batch draining, deferred inputs, disk metrics, and replica state"
)]
fn handle_shard_input(
    input: ShardInput,
    rx: &mut mpsc::Receiver<ShardInput>,
    deferred: &mut VecDeque<ShardInput>,
    node: &Arc<NodeInner>,
    shard: usize,
    disk: &DiskReplicaStore,
    replica: &mut Replica,
    driver: &mut ShardDriverState,
) -> Option<Vec<Action>> {
    match input {
        ShardInput::ReadChat { key, reply } => {
            let _ = reply.send(build_chat_view(replica, &key));
            None
        }
        ShardInput::LogLen(reply) => {
            let _ = reply.send(replica.log().len());
            None
        }
        ShardInput::LocalMeta(reply) => {
            let _ = reply.send((
                replica.base_slot(),
                replica.last_slot(),
                replica.config_version(),
                replica.config().clone(),
            ));
            None
        }
        ShardInput::Topology(reply) => {
            let _ = reply.send(build_shard_topology(shard, disk, replica, driver));
            None
        }
        ShardInput::Compact { up_to_slot, reply } => {
            let target = up_to_slot.min(replica.last_slot());
            if target <= replica.base_slot() {
                let _ = reply.send(Ok(replica.base_slot()));
                return None;
            }
            driver.compact_waiters.push(PendingCompact {
                target_slot: target,
                reply,
            });
            Some(replica.step(Event::Compact(target)))
        }
        ShardInput::Propose { command, reply } => {
            handle_shard_propose(node, shard, command, reply, rx, deferred, replica, driver)
        }
        ShardInput::BackgroundBarrier => {
            if replica.can_vote()
                && driver.active_proposal.is_none()
                && driver.control_queue.is_empty()
                && driver.admit_queue.is_empty()
            {
                driver.active_proposal = Some(ActiveProposal::Single(PendingProposal {
                    command: Command::Barrier,
                    reply: None,
                }));
                Some(replica.step(Event::Propose(Command::Barrier)))
            } else {
                None
            }
        }
        ShardInput::RetryActive => {
            if !replica.can_vote() {
                driver.fail_proposals_not_voter(shard);
                return None;
            }
            let active = driver.active_proposal.as_ref()?;
            if active.is_cancelled() {
                driver.active_proposal = None;
                drain_ready_proposals(rx, deferred, node, shard, replica, driver);
                let (next, cmd) =
                    pop_next_active_proposal(&mut driver.control_queue, &mut driver.admit_queue)?;
                driver.active_proposal = Some(next);
                Some(replica.step(Event::Propose(cmd)))
            } else {
                let cmd = active.command();
                Some(replica.step(Event::Propose(cmd)))
            }
        }
        ShardInput::Event(ev) => {
            let was_persisted = matches!(ev, Event::Persisted(_));
            let prev_cfg_ver = replica.config_version();
            let mut actions = replica.step(ev);
            if was_persisted {
                driver.resolve_compactions(replica.base_slot());
                if replica.config_version() != prev_cfg_ver {
                    node.membership.set_shard_voters(
                        shard,
                        replica.config_version(),
                        replica.config().all_voters(),
                    );
                    spawn_gossip_broadcast(Arc::clone(node));
                }
                let entry_trigger = node.auto_compact_wal_entries > 0
                    && replica.log().len() >= node.auto_compact_wal_entries;
                let byte_trigger = node.auto_compact_wal_bytes > 0
                    && disk.wal_bytes() >= node.auto_compact_wal_bytes;
                if driver.auto_compact_target == 0
                    && replica.can_vote()
                    && replica.last_slot() > replica.base_slot()
                    && (entry_trigger || byte_trigger)
                {
                    let target = replica.last_slot();
                    driver.auto_compact_target = target;
                    actions.extend(replica.step(Event::Compact(target)));
                }
            }
            Some(actions)
        }
    }
}

fn spawn_gossip_broadcast(node: Arc<NodeInner>) {
    tokio::spawn(async move {
        let peers = node.membership.snapshot();
        let shard_voters = node.membership.shard_voters_snapshot();
        for peer in &peers {
            if peer.node_id == node.worker.node || is_blocked(&node, peer.node_id) {
                continue;
            }
            let _ = send_frame_to_peer(
                &node,
                peer.node_id,
                WireFrame::SwimGossip {
                    peers: peers.clone(),
                    shard_voters: shard_voters.clone(),
                },
            )
            .await;
        }
    });
}

fn dispatch_send_action(
    node: &Arc<NodeInner>,
    shard: usize,
    config_version: u64,
    self_tx: &mpsc::Sender<ShardInput>,
    to: NodeId,
    message: Message,
) {
    if node.drop_learn.load(Ordering::SeqCst)
        && matches!(message, Message::Learn { .. })
        && to != node.worker.node
    {
        return;
    }
    if to == node.worker.node {
        let tx = self_tx.clone();
        let from = node.worker.node;
        tokio::spawn(async move {
            let _ = tx
                .send(ShardInput::Event(Event::Received { from, message }))
                .await;
        });
        return;
    }
    let payload = encode_message(&message);
    let single = WireFrame::ReplicaPacket {
        shard,
        config_version,
        payload: payload.clone(),
    };
    let frames = if encode_frame(&single, node.max_frame_bytes).is_ok() {
        vec![single]
    } else {
        let transfer_id = node.next_transfer_id.fetch_add(1, Ordering::Relaxed);
        build_chunk_frames(
            node.max_frame_bytes,
            transfer_id,
            shard,
            config_version,
            &payload,
        )
    };
    let node_ref = Arc::clone(node);
    tokio::spawn(async move {
        for frame in frames {
            if send_frame_to_peer(&node_ref, to, frame).await.is_err() {
                break;
            }
        }
    });
}

fn build_chunk_frames(
    max_frame_bytes: usize,
    transfer_id: u64,
    shard: usize,
    config_version: u64,
    payload: &[u8],
) -> Vec<WireFrame> {
    // JSON encodes each byte in Vec<u8> as up to 4 bytes ("255,"), with <= 256 bytes of envelope.
    let chunk_size = (max_frame_bytes.saturating_sub(256) / 4).clamp(1, 128 * 1024);
    let total_chunks = u32::try_from(payload.len().div_ceil(chunk_size).max(1)).unwrap_or(u32::MAX);
    payload
        .chunks(chunk_size)
        .enumerate()
        .map(|(idx, part)| WireFrame::ReplicaPacketChunk {
            transfer_id,
            shard,
            config_version,
            chunk_index: u32::try_from(idx).unwrap_or(u32::MAX),
            total_chunks,
            data: part.to_vec(),
        })
        .collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "replica action dispatcher owns writer channel, timer queue, rx batch draining, and replica state"
)]
fn process_replica_actions(
    node: &Arc<NodeInner>,
    shard: usize,
    persist_tx: &mpsc::UnboundedSender<PersistJob>,
    self_tx: &mpsc::Sender<ShardInput>,
    rx: &mut mpsc::Receiver<ShardInput>,
    deferred: &mut VecDeque<ShardInput>,
    mut actions: Vec<Action>,
    driver: &mut ShardDriverState,
    replica: &mut Replica,
) -> bool {
    let mut queue: VecDeque<Action> = actions.drain(..).collect();
    while let Some(action) = queue.pop_front() {
        match action {
            Action::Persist { id, delta } => {
                let crash_point = node
                    .disk_crash
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                let _ = persist_tx.send(PersistJob {
                    id,
                    delta,
                    crash_point,
                });
            }
            Action::Send { to, message } => {
                dispatch_send_action(node, shard, replica.config_version(), self_tx, to, message);
            }
            Action::Schedule { id, after } => {
                let delay = Duration::from_millis(after.saturating_mul(TICK_MS));
                driver.timers.schedule_replica(id, delay);
            }
            Action::Applied {
                command,
                outcome,
                local,
                ..
            } => {
                if command.is_reconfiguration() {
                    node.membership.set_shard_voters(
                        shard,
                        replica.config_version(),
                        replica.config().all_voters(),
                    );
                    spawn_gossip_broadcast(Arc::clone(node));
                }
                if local {
                    if let Some(active) = driver.active_proposal.take() {
                        active.resolve(outcome);
                    }
                    if replica.can_vote() {
                        drain_ready_proposals(rx, deferred, node, shard, replica, driver);
                        if let Some((next, cmd)) = pop_next_active_proposal(
                            &mut driver.control_queue,
                            &mut driver.admit_queue,
                        ) {
                            driver.active_proposal = Some(next);
                            queue.extend(replica.step(Event::Propose(cmd)));
                        }
                    } else {
                        driver.fail_proposals_not_voter(shard);
                    }
                }
            }
            Action::Retry(_) => {
                if !replica.can_vote() {
                    driver.fail_proposals_not_voter(shard);
                    continue;
                }
                let cancelled = driver
                    .active_proposal
                    .as_ref()
                    .is_none_or(ActiveProposal::is_cancelled);
                if cancelled {
                    driver.active_proposal = None;
                    drain_ready_proposals(rx, deferred, node, shard, replica, driver);
                    if let Some((next, cmd)) =
                        pop_next_active_proposal(&mut driver.control_queue, &mut driver.admit_queue)
                    {
                        driver.active_proposal = Some(next);
                        queue.extend(replica.step(Event::Propose(cmd)));
                    }
                } else {
                    driver
                        .timers
                        .schedule_retry(Duration::from_millis(TICK_MS * 2));
                }
            }
            Action::Halted => {
                driver.halt_all();
                return true;
            }
        }
    }
    false
}

async fn run_accept_loop(
    node: Arc<NodeInner>,
    listener: TcpListener,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        if *shutdown.borrow() {
            return;
        }
        let accepted = tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            res = listener.accept() => res,
        };
        let Ok((stream, _addr)) = accepted else {
            continue;
        };
        let node_ref = Arc::clone(&node);
        let sd = shutdown.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_inbound_connection(node_ref, stream, sd).await {
                debug!(error = %err, "inbound cluster peer connection ended");
            }
        });
    }
}

fn validate_inbound_hello(
    node: &NodeInner,
    verified_node_id: NodeId,
    hello: WireFrame,
) -> Result<PeerRecord, (&'static str, &'static str)> {
    let WireFrame::Hello {
        cluster_id,
        node_id,
        boot_id,
        listen_addr,
        protocol_version,
        config_version,
        role,
        free_capacity,
        capabilities,
    } = hello
    else {
        return Err(("expected_hello", "first frame must be Hello"));
    };
    if node_id != verified_node_id {
        return Err((
            "identity_mismatch",
            "Hello node_id does not match peer certificate",
        ));
    }
    if cluster_id != node.cluster_id {
        return Err(("foreign_cluster", "cluster_id mismatch"));
    }
    if protocol_version != WIRE_VERSION || config_version != node.config_version {
        return Err((
            "incompatible_version",
            "protocol or config version mismatch",
        ));
    }
    Ok(PeerRecord {
        node_id,
        boot_id,
        addr: listen_addr,
        role,
        state: PeerState::Alive,
        incarnation: 1,
        free_capacity,
        capabilities,
    })
}

async fn handle_inbound_connection(
    node: Arc<NodeInner>,
    stream: TcpStream,
    shutdown: watch::Receiver<bool>,
) -> Result<(), ClusterError> {
    let mut tls_stream = node.tls_acceptor.accept(stream).await?;
    let (_, server_conn) = tls_stream.get_ref();
    let verified_node_id = extract_verified_node_id(server_conn.peer_certificates())?;

    let hello = read_frame(&mut tls_stream, node.max_frame_bytes).await?;
    let peer = match validate_inbound_hello(&node, verified_node_id, hello) {
        Ok(peer) => peer,
        Err((code, message)) => {
            let _ = write_frame(
                &mut tls_stream,
                &WireFrame::Reject {
                    code: code.into(),
                    message: message.into(),
                },
                node.max_frame_bytes,
            )
            .await;
            return Err(ClusterError::Rejected {
                code: code.into(),
                message: message.into(),
            });
        }
    };
    if is_blocked(&node, peer.node_id) {
        return Err(ClusterError::Unknown);
    }

    let peer_id = peer.node_id;
    let peer_role = peer.role;
    let peer_addr = peer.addr;
    node.membership.merge_peer(peer);
    let live_cfg_ver = node
        .membership
        .config_version_for_shard(0)
        .max(node.config_version);
    write_frame(
        &mut tls_stream,
        &WireFrame::JoinAck {
            cluster_id: node.cluster_id.clone(),
            config_version: live_cfg_ver,
            role: node.role,
            voters: node.membership.voters_for_shard(0),
            shard_voters: node.membership.shard_voters_snapshot(),
            peers: node.membership.snapshot(),
        },
        node.max_frame_bytes,
    )
    .await?;

    let (reader, writer) = split(tls_stream);
    let (conn_id, rx, evict_rx) = register_peer_channel(&node, peer_id, peer_addr);
    drive_peer_io(
        node, peer_id, peer_role, conn_id, rx, evict_rx, reader, writer, shutdown,
    )
    .await;
    Ok(())
}

fn peer_dial_lock(node: &NodeInner, peer_id: NodeId) -> Arc<AsyncMutex<()>> {
    let mut locks = node
        .dial_locks
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::clone(
        locks
            .entry(peer_id)
            .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
    )
}

async fn ensure_peer_connection(
    node: &Arc<NodeInner>,
    peer_id: NodeId,
    addr: SocketAddr,
) -> Result<(), ClusterError> {
    if is_blocked(node, peer_id) {
        return Err(ClusterError::Unknown);
    }
    let lock = peer_dial_lock(node, peer_id);
    let _dial_guard = lock.lock().await;
    let stale = {
        let mut peers = node.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = peers.get(&peer_id) {
            if !existing.tx.is_closed() && existing.addr == addr {
                return Ok(());
            }
            if existing.addr == addr {
                None
            } else {
                peers.remove(&peer_id)
            }
        } else {
            None
        }
    };
    if let Some(stale) = stale {
        let _ = stale.evict_tx.send(true);
    }
    let tcp = timeout(Duration::from_millis(500), TcpStream::connect(addr))
        .await
        .map_err(|_| ClusterError::Unknown)??;
    let sni = peer_server_name(&node.server_dns_name)?;
    let mut tls_stream = node.tls_connector.connect(sni, tcp).await?;
    let (_, client_conn) = tls_stream.get_ref();
    let verified = extract_verified_node_id(client_conn.peer_certificates())?;
    if verified != peer_id {
        return Err(ClusterError::Rejected {
            code: "identity_mismatch".into(),
            message: "peer certificate node_id did not match expected peer".into(),
        });
    }
    let me = node.membership.self_record();
    write_frame(
        &mut tls_stream,
        &WireFrame::Hello {
            cluster_id: node.cluster_id.clone(),
            node_id: node.worker.node,
            boot_id: node.worker.boot,
            listen_addr: node.listen_addr,
            protocol_version: WIRE_VERSION,
            config_version: node.config_version,
            role: node.role,
            free_capacity: me.free_capacity,
            capabilities: me.capabilities,
        },
        node.max_frame_bytes,
    )
    .await?;
    let peer_role = process_join_ack(
        node,
        read_frame(&mut tls_stream, node.max_frame_bytes).await?,
    )?;

    let (reader, writer) = split(tls_stream);
    let (conn_id, rx, evict_rx) = register_peer_channel(node, peer_id, addr);
    let node_ref = Arc::clone(node);
    let sd = node.shutdown_tx.subscribe();
    tokio::spawn(async move {
        drive_peer_io(
            node_ref, peer_id, peer_role, conn_id, rx, evict_rx, reader, writer, sd,
        )
        .await;
    });
    Ok(())
}

fn register_peer_channel(
    node: &NodeInner,
    peer_id: NodeId,
    addr: SocketAddr,
) -> (u64, mpsc::Receiver<WireFrame>, watch::Receiver<bool>) {
    let conn_id = node.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<WireFrame>(256);
    let (evict_tx, evict_rx) = watch::channel(false);
    node.peers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            peer_id,
            PeerTx {
                conn_id,
                addr,
                tx,
                evict_tx,
            },
        );
    (conn_id, rx, evict_rx)
}

async fn drop_stale_peer_connection(node: &Arc<NodeInner>, peer_id: NodeId, new_addr: SocketAddr) {
    let lock = peer_dial_lock(node, peer_id);
    let _dial_guard = lock.lock().await;
    let stale = {
        let mut peers = node.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if peers.get(&peer_id).is_some_and(|p| p.addr != new_addr) {
            peers.remove(&peer_id)
        } else {
            None
        }
    };
    if let Some(stale) = stale {
        let _ = stale.evict_tx.send(true);
    }
}

async fn wait_evicted(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    pending::<()>().await;
}

fn process_join_ack(node: &NodeInner, reply: WireFrame) -> Result<NodeRole, ClusterError> {
    match reply {
        WireFrame::JoinAck {
            cluster_id,
            config_version,
            role,
            voters,
            shard_voters,
            peers,
        } => {
            if cluster_id != node.cluster_id
                || config_version == 0
                || config_version < node.config_version
                || !VoterConfig::is_valid_group(&voters)
            {
                return Err(ClusterError::Rejected {
                    code: "config_mismatch".into(),
                    message: "remote cluster configuration disagreed with local config".into(),
                });
            }
            let local_ver = node.membership.config_version_for_shard(0);
            if config_version == 1
                && local_ver == 1
                && voters != node.membership.voters_for_shard(0)
            {
                return Err(ClusterError::Rejected {
                    code: "config_mismatch".into(),
                    message: "initial voter configuration disagreed with remote peer".into(),
                });
            }
            for (&shard, (ver, s_voters)) in &shard_voters {
                if *ver == 1
                    && node.membership.config_version_for_shard(shard) == 1
                    && node.shards.contains_key(&shard)
                    && *s_voters != node.membership.voters_for_shard(shard)
                {
                    return Err(ClusterError::Rejected {
                        code: "config_mismatch".into(),
                        message: format!("initial voter mismatch for shard {shard}"),
                    });
                }
            }
            if role == NodeRole::Voter {
                if !node.shards.contains_key(&0) {
                    let _ = node
                        .membership
                        .merge_shard_voters(0, config_version, voters);
                }
                for (shard, (ver, s_voters)) in shard_voters {
                    if !node.shards.contains_key(&shard) && VoterConfig::is_valid_group(&s_voters) {
                        let _ = node.membership.merge_shard_voters(shard, ver, s_voters);
                    }
                }
            }
            for peer in peers {
                node.membership.merge_peer(peer);
            }
            Ok(role)
        }
        WireFrame::Reject { code, message } => Err(ClusterError::Rejected { code, message }),
        _ => Err(ClusterError::Rejected {
            code: "unexpected_reply".into(),
            message: "expected JoinAck".into(),
        }),
    }
}

fn remove_peer_if_same(node: &NodeInner, peer_id: NodeId, conn_id: u64) {
    let mut guard = node.peers.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.get(&peer_id).is_some_and(|p| p.conn_id == conn_id) {
        guard.remove(&peer_id);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "peer connection driver owns authenticated peer identity, role, split stream halves, eviction, and shutdown signals"
)]
async fn drive_peer_io<R, W>(
    node: Arc<NodeInner>,
    peer_id: NodeId,
    peer_role: NodeRole,
    conn_id: u64,
    mut rx: mpsc::Receiver<WireFrame>,
    evict_rx: watch::Receiver<bool>,
    reader: R,
    mut writer: W,
    shutdown: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let max_bytes = node.max_frame_bytes;
    let writer_node = Arc::clone(&node);
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if is_blocked(&writer_node, peer_id) {
                break;
            }
            if write_frame(&mut writer, &frame, max_bytes).await.is_err() {
                break;
            }
        }
    });
    run_peer_reader(
        Arc::clone(&node),
        peer_id,
        peer_role,
        reader,
        evict_rx,
        shutdown,
    )
    .await;
    remove_peer_if_same(&node, peer_id, conn_id);
    let _ = timeout(Duration::from_millis(100), writer_task).await;
}

async fn run_peer_reader<R>(
    node: Arc<NodeInner>,
    peer_id: NodeId,
    peer_role: NodeRole,
    mut reader: R,
    mut evict_rx: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin,
{
    loop {
        if *shutdown.borrow() || *evict_rx.borrow() || is_blocked(&node, peer_id) {
            return;
        }
        let res = tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            () = wait_evicted(&mut evict_rx) => return,
            frame = read_frame(&mut reader, node.max_frame_bytes) => frame,
        };
        let Ok(frame) = res else {
            return;
        };
        if is_blocked(&node, peer_id) {
            return;
        }
        handle_peer_frame(&node, peer_id, peer_role, frame).await;
    }
}

fn is_worker_sender(node: &NodeInner, from: NodeId, session_role: NodeRole) -> bool {
    session_role == NodeRole::Worker || node.membership.role_of(from) == Some(NodeRole::Worker)
}

async fn deliver_replica_payload(
    node: &Arc<NodeInner>,
    from: NodeId,
    peer_role: NodeRole,
    shard: usize,
    payload: &[u8],
) {
    let Ok(message) = decode_message(payload, MAX_REASSEMBLED_PACKET_BYTES) else {
        return;
    };
    if is_worker_sender(node, from, peer_role) && !matches!(message, Message::Probe(Probe::Pong(_)))
    {
        return;
    }
    if let Some(tx) = node.shards.get(&shard) {
        let _ = tx
            .send(ShardInput::Event(Event::Received { from, message }))
            .await;
    } else if let Some(pong) = respond_worker_probe(node.worker, &message) {
        let _ = send_frame_to_peer(
            node,
            from,
            WireFrame::ReplicaPacket {
                shard,
                config_version: node.membership.config_version_for_shard(shard),
                payload: encode_message(&pong),
            },
        )
        .await;
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "authenticated chunk metadata validated before entering bounded reassembly table"
)]
fn ingest_packet_chunk(
    node: &NodeInner,
    from: NodeId,
    peer_role: NodeRole,
    transfer_id: u64,
    shard: usize,
    chunk_index: u32,
    total_chunks: u32,
    data: Vec<u8>,
) -> Option<(usize, Vec<u8>)> {
    if !node.shards.contains_key(&shard) || is_worker_sender(node, from, peer_role) {
        return None;
    }
    let mut table = node
        .chunk_reassembly
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    table.ingest(
        from,
        transfer_id,
        shard,
        chunk_index,
        total_chunks,
        data,
        Instant::now(),
    )
}

fn spawn_rpc_handler(
    node: &Arc<NodeInner>,
    from: NodeId,
    req_id: u64,
    shard: usize,
    body: RpcBody,
) {
    let node_ref = Arc::clone(node);
    tokio::spawn(async move {
        let result = handle_rpc_request(&node_ref, from, shard, body).await;
        if matches!(&result, RpcResult::Error { code, .. } if code == "not_voter") {
            // Push updated voter membership BEFORE the RpcResponse on the ordered TCP
            // stream so the caller learns active voters immediately before failing over.
            let _ = send_frame_to_peer(
                &node_ref,
                from,
                WireFrame::SwimGossip {
                    peers: node_ref.membership.snapshot(),
                    shard_voters: node_ref.membership.shard_voters_snapshot(),
                },
            )
            .await;
        }
        let _ =
            send_frame_to_peer(&node_ref, from, WireFrame::RpcResponse { req_id, result }).await;
    });
}

async fn handle_peer_frame(
    node: &Arc<NodeInner>,
    from: NodeId,
    peer_role: NodeRole,
    frame: WireFrame,
) {
    match frame {
        WireFrame::SwimPing { seq, .. } => {
            let _ = send_frame_to_peer(
                node,
                from,
                WireFrame::SwimAck {
                    from: node.worker.node,
                    seq,
                },
            )
            .await;
        }
        WireFrame::SwimPingReq { target, seq, .. } => {
            let target_ok = send_frame_to_peer(
                node,
                target,
                WireFrame::SwimPing {
                    from: node.worker.node,
                    seq,
                },
            )
            .await
            .is_ok();
            if target_ok {
                let _ =
                    send_frame_to_peer(node, from, WireFrame::SwimAck { from: target, seq }).await;
            }
        }
        WireFrame::SwimGossip {
            peers,
            shard_voters,
        } => {
            for peer in peers {
                node.membership.merge_peer(peer);
            }
            if !is_worker_sender(node, from, peer_role) {
                for (shard, (ver, voters)) in shard_voters {
                    if !node.shards.contains_key(&shard) && VoterConfig::is_valid_group(&voters) {
                        let _ = node.membership.merge_shard_voters(shard, ver, voters);
                    }
                }
            }
        }
        WireFrame::ReplicaPacket {
            shard,
            config_version,
            payload,
        } if config_version > 0 => {
            deliver_replica_payload(node, from, peer_role, shard, &payload).await;
        }
        WireFrame::ReplicaPacketChunk {
            transfer_id,
            shard,
            config_version,
            chunk_index,
            total_chunks,
            data,
        } if config_version > 0 => {
            if let Some((ready_shard, full)) = ingest_packet_chunk(
                node,
                from,
                peer_role,
                transfer_id,
                shard,
                chunk_index,
                total_chunks,
                data,
            ) {
                deliver_replica_payload(node, from, peer_role, ready_shard, &full).await;
            }
        }
        WireFrame::RpcRequest {
            req_id,
            shard,
            body,
        } => spawn_rpc_handler(node, from, req_id, shard, body),
        WireFrame::RpcResponse { req_id, result } => {
            let waiter = node
                .rpc_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&req_id);
            if let Some(tx) = waiter {
                let _ = tx.send(result);
            }
        }
        WireFrame::ReplicaPacket { .. }
        | WireFrame::ReplicaPacketChunk { .. }
        | WireFrame::SwimAck { .. }
        | WireFrame::Hello { .. }
        | WireFrame::JoinAck { .. }
        | WireFrame::Reject { .. } => {}
    }
}

fn handle_reserve_handoff(
    node: &NodeInner,
    from: NodeId,
    key: ChatKey,
    required_capability: Option<&str>,
    ttl_ms: u64,
) -> RpcResult {
    let boot_id = node.worker.boot;
    if !node.accept_reservations.load(Ordering::SeqCst) {
        return RpcResult::Reservation {
            accepted: false,
            reservation_id: 0,
            boot_id,
            reason: Some("node refusing handoff reservations".into()),
        };
    }
    let me = node.membership.self_record();
    if me.state != PeerState::Alive {
        return RpcResult::Reservation {
            accepted: false,
            reservation_id: 0,
            boot_id,
            reason: Some(format!("node state is {:?}", me.state)),
        };
    }
    if let Some(cap) = required_capability
        && !me.capabilities.iter().any(|c| c == cap)
    {
        return RpcResult::Reservation {
            accepted: false,
            reservation_id: 0,
            boot_id,
            reason: Some(format!("missing capability {cap}")),
        };
    }
    let now = Instant::now();
    let mut map = node
        .reservations
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    map.retain(|_, res| res.expires_at > now);
    if u32::try_from(map.len()).unwrap_or(u32::MAX) >= me.free_capacity {
        return RpcResult::Reservation {
            accepted: false,
            reservation_id: 0,
            boot_id,
            reason: Some("no free capacity".into()),
        };
    }
    let id = node.next_reservation_id.fetch_add(1, Ordering::Relaxed);
    map.insert(
        id,
        HandoffReservation {
            requester: from,
            key,
            expires_at: now + Duration::from_millis(ttl_ms.clamp(100, 60_000)),
        },
    );
    RpcResult::Reservation {
        accepted: true,
        reservation_id: id,
        boot_id,
        reason: None,
    }
}

fn handle_verify_reservation(
    node: &NodeInner,
    from: NodeId,
    key: &ChatKey,
    reservation_id: u64,
    expected_boot: u64,
) -> RpcResult {
    let boot_id = node.worker.boot;
    if !node.accept_reservations.load(Ordering::SeqCst)
        || boot_id != expected_boot
        || node.membership.self_record().state != PeerState::Alive
    {
        return RpcResult::Reservation {
            accepted: false,
            reservation_id,
            boot_id,
            reason: Some("candidate unavailable or restarted".into()),
        };
    }
    let now = Instant::now();
    let mut map = node
        .reservations
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    map.retain(|_, res| res.expires_at > now);
    let accepted = map
        .get(&reservation_id)
        .is_some_and(|res| res.requester == from && &res.key == key);
    RpcResult::Reservation {
        accepted,
        reservation_id,
        boot_id,
        reason: if accepted {
            None
        } else {
            Some("reservation missing, expired, or unauthorized".into())
        },
    }
}

fn handle_release_handoff(
    node: &NodeInner,
    from: NodeId,
    key: &ChatKey,
    reservation_id: u64,
) -> RpcResult {
    let boot_id = node.worker.boot;
    let mut map = node
        .reservations
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let authorized = map
        .get(&reservation_id)
        .is_some_and(|res| res.requester == from && &res.key == key);
    if authorized {
        map.remove(&reservation_id);
        RpcResult::Reservation {
            accepted: true,
            reservation_id,
            boot_id,
            reason: None,
        }
    } else {
        RpcResult::Reservation {
            accepted: false,
            reservation_id,
            boot_id,
            reason: Some("reservation missing or unauthorized".into()),
        }
    }
}

fn not_voter_rpc_error(node: &NodeInner, shard: usize) -> RpcResult {
    RpcResult::Error {
        code: "not_voter".into(),
        message: format!(
            "node {} is not an active voter for shard {shard} (active: {:?})",
            node.worker.node,
            node.membership.voters_for_shard(shard)
        ),
    }
}

async fn handle_propose_rpc(node: &NodeInner, shard: usize, command: &[u8]) -> RpcResult {
    let Some(tx) = node.shards.get(&shard) else {
        return not_voter_rpc_error(node, shard);
    };
    let Ok(cmd) = decode_command(command, DEFAULT_MAX_BYTES) else {
        return RpcResult::Error {
            code: "bad_request".into(),
            message: "failed to decode Command".into(),
        };
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    if tx
        .send(ShardInput::Propose {
            command: cmd,
            reply: reply_tx,
        })
        .await
        .is_err()
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped".into(),
        };
    }
    match timeout(Duration::from_secs(3), reply_rx).await {
        Ok(Ok(Ok(outcome))) => RpcResult::Outcome(encode_outcome(&outcome)),
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => not_voter_rpc_error(node, shard),
        Ok(Ok(Err(ClusterError::AdmissionBackpressure))) => RpcResult::Error {
            code: "backpressure".into(),
            message: "admission queue saturated".into(),
        },
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "quorum timeout".into(),
        },
    }
}

async fn handle_read_chat_rpc(node: &NodeInner, shard: usize, key: ChatKey) -> RpcResult {
    let Some(tx) = node.shards.get(&shard) else {
        return not_voter_rpc_error(node, shard);
    };
    let (bar_tx, bar_rx) = oneshot::channel();
    if tx
        .send(ShardInput::Propose {
            command: Command::Barrier,
            reply: bar_tx,
        })
        .await
        .is_err()
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped".into(),
        };
    }
    match timeout(Duration::from_secs(3), bar_rx).await {
        Ok(Ok(Ok(Outcome::Barrier))) => {}
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => return not_voter_rpc_error(node, shard),
        _ => {
            return RpcResult::Error {
                code: "unknown".into(),
                message: "barrier failed".into(),
            };
        }
    }
    let (read_tx, read_rx) = oneshot::channel();
    let _ = tx
        .send(ShardInput::ReadChat {
            key,
            reply: read_tx,
        })
        .await;
    match timeout(Duration::from_secs(1), read_rx).await {
        Ok(Ok(view)) => RpcResult::Chat(view),
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "read timed out".into(),
        },
    }
}

async fn handle_rpc_request(
    node: &Arc<NodeInner>,
    from: NodeId,
    shard: usize,
    body: RpcBody,
) -> RpcResult {
    match body {
        RpcBody::ReserveHandoff {
            bot,
            chat,
            scope,
            required_capability,
            ttl_ms,
        } => handle_reserve_handoff(
            node,
            from,
            ChatKey { bot, chat, scope },
            required_capability.as_deref(),
            ttl_ms,
        ),
        RpcBody::VerifyReservation {
            reservation_id,
            bot,
            chat,
            scope,
            expected_boot,
        } => handle_verify_reservation(
            node,
            from,
            &ChatKey { bot, chat, scope },
            reservation_id,
            expected_boot,
        ),
        RpcBody::ReleaseHandoff {
            reservation_id,
            bot,
            chat,
            scope,
        } => handle_release_handoff(node, from, &ChatKey { bot, chat, scope }, reservation_id),
        RpcBody::Propose { command } => handle_propose_rpc(node, shard, &command).await,
        RpcBody::ReadChat { bot, chat, scope } => {
            handle_read_chat_rpc(node, shard, ChatKey { bot, chat, scope }).await
        }
    }
}

fn send_frame_to_peer<'a>(
    node: &'a Arc<NodeInner>,
    to: NodeId,
    frame: WireFrame,
) -> Pin<Box<dyn Future<Output = Result<(), ClusterError>> + Send + 'a>> {
    Box::pin(async move {
        if is_blocked(node, to) {
            return Err(ClusterError::Unknown);
        }
        let existing = node
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&to)
            .map(|p| p.tx.clone());
        if let Some(tx) = existing
            && tx.send(frame.clone()).await.is_ok()
        {
            return Ok(());
        }
        let Some(addr) = node.membership.addr_of(to) else {
            return Err(ClusterError::Unknown);
        };
        ensure_peer_connection(node, to, addr).await?;
        let tx = node
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&to)
            .map(|p| p.tx.clone())
            .ok_or(ClusterError::Unknown)?;
        tx.send(frame).await.map_err(|_| ClusterError::Unknown)
    })
}

async fn run_dns_refresh_loop(
    node: Arc<NodeInner>,
    dynamic_seeds: Vec<(NodeId, String, u16)>,
    resolver: Arc<dyn HostResolver>,
    refresh_interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    return;
                }
                continue;
            }
            () = sleep(refresh_interval) => {}
        }
        if *shutdown.borrow() {
            return;
        }
        for (peer_id, host, port) in &dynamic_seeds {
            if *shutdown.borrow() {
                return;
            }
            let peer_id = *peer_id;
            let port = *port;
            let lookup_result = tokio::select! {
                biased;
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        return;
                    }
                    continue;
                }
                res = resolve_host_port(host, port, resolver.as_ref()) => res,
            };
            let new_addr = match lookup_result {
                Ok(addr) => addr,
                Err(err) => {
                    debug!(
                        peer_id,
                        host = %host,
                        port,
                        error = %err,
                        "periodic DNS refresh failed for seed endpoint"
                    );
                    continue;
                }
            };
            match node.membership.update_peer_addr(peer_id, new_addr) {
                PeerAddrChange::Unchanged => {}
                PeerAddrChange::Added => {
                    debug!(
                        peer_id,
                        addr = %new_addr,
                        "previously unresolved DNS seed resolved"
                    );
                    tokio::select! {
                        biased;
                        res = shutdown.changed() => {
                            if res.is_err() || *shutdown.borrow() {
                                return;
                            }
                        }
                        _ = ensure_peer_connection(&node, peer_id, new_addr) => {}
                    }
                }
                PeerAddrChange::Changed(old_addr) => {
                    debug!(
                        peer_id,
                        old_addr = %old_addr,
                        new_addr = %new_addr,
                        "DNS seed address changed; dropping stale connection and reconnecting"
                    );
                    drop_stale_peer_connection(&node, peer_id, new_addr).await;
                    tokio::select! {
                        biased;
                        res = shutdown.changed() => {
                            if res.is_err() || *shutdown.borrow() {
                                return;
                            }
                        }
                        _ = ensure_peer_connection(&node, peer_id, new_addr) => {}
                    }
                }
            }
        }
    }
}

async fn run_gossip_and_sync_loop(node: Arc<NodeInner>, mut shutdown: watch::Receiver<bool>) {
    let mut last_barrier = Instant::now();
    let mut last_seen_activity = node.last_activity_ms.load(Ordering::Relaxed);
    let stagger_ms = 1_200_u64.saturating_add((node.worker.node % 3).saturating_mul(400));
    let barrier_interval = Duration::from_millis(stagger_ms);
    loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            () = sleep(Duration::from_millis(100)) => {}
        }
        if *shutdown.borrow() {
            return;
        }
        let peers = node.membership.snapshot();
        let shard_voters = node.membership.shard_voters_snapshot();
        for peer in &peers {
            if peer.node_id == node.worker.node || is_blocked(&node, peer.node_id) {
                continue;
            }
            if send_frame_to_peer(
                &node,
                peer.node_id,
                WireFrame::SwimGossip {
                    peers: peers.clone(),
                    shard_voters: shard_voters.clone(),
                },
            )
            .await
            .is_err()
            {
                let _ = node.membership.mark_suspect(peer.node_id);
            }
        }
        for tx in node.shards.values() {
            let _ = tx.try_send(ShardInput::Event(Event::Sync));
        }
        let now_activity = node.last_activity_ms.load(Ordering::Relaxed);
        if now_activity != last_seen_activity {
            last_seen_activity = now_activity;
            last_barrier = Instant::now();
        } else if last_barrier.elapsed() >= barrier_interval {
            last_barrier = Instant::now();
            for tx in node.shards.values() {
                let _ = tx.try_send(ShardInput::BackgroundBarrier);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunking_at_small_max_frame_bytes_never_exceeds_limit_and_reassembles() {
        let small_limit = 1024;
        // 0xFF maximizes JSON byte encoding length ("255," = 4 bytes per raw byte).
        let payload = vec![0xFF_u8; 4096];
        let frames = build_chunk_frames(small_limit, 42, 0, 3, &payload);
        assert!(frames.len() > 1);

        let mut table = ChunkReassemblyTable::default();
        let now = Instant::now();
        let mut reassembled = None;
        for frame in frames {
            assert!(
                encode_frame(&frame, small_limit).is_ok(),
                "chunk frame exceeded small_limit={small_limit}"
            );
            let WireFrame::ReplicaPacketChunk {
                transfer_id,
                shard,
                chunk_index,
                total_chunks,
                data,
                ..
            } = frame
            else {
                panic!("expected chunk");
            };
            if let Some(done) =
                table.ingest(2, transfer_id, shard, chunk_index, total_chunks, data, now)
            {
                reassembled = Some(done);
            }
        }
        assert_eq!(reassembled, Some((0, payload)));
        assert_eq!(table.total_bytes, 0);
    }

    #[test]
    fn chunk_reassembly_evicts_oldest_by_seq_enforces_per_peer_cap_and_expires_ttl() {
        let mut table = ChunkReassemblyTable::default();
        let t0 = Instant::now();

        // Insert MAX_CHUNK_TRANSFERS_PER_PEER transfers for peer 2 with reverse-lexicographic IDs
        // (100 down to 93) so lexicographic eviction would wrongly evict 93 instead of oldest 100!
        for i in 0..MAX_CHUNK_TRANSFERS_PER_PEER {
            let tid = 100_u64 - u64::try_from(i).expect("small");
            assert!(table.ingest(2, tid, 0, 0, 2, vec![1; 16], t0).is_none());
        }
        // Adding one more for peer 2 must evict the oldest inserted (tid = 100), NOT tid = 93!
        assert!(table.ingest(2, 200, 0, 0, 2, vec![1; 16], t0).is_none());
        assert!(!table.transfers.contains_key(&(2, 100)));
        assert!(table.transfers.contains_key(&(2, 93)));
        assert!(table.transfers.contains_key(&(2, 200)));

        // After CHUNK_TRANSFER_TTL elapses, stale transfers are purged and memory returns to zero.
        let t_later = t0 + CHUNK_TRANSFER_TTL + Duration::from_secs(1);
        assert!(table.ingest(3, 1, 0, 0, 2, vec![2; 8], t_later).is_none());
        assert_eq!(table.transfers.len(), 1);
        assert_eq!(table.total_bytes, 8);

        // Enforce aggregate byte budget (MAX_TOTAL_CHUNK_BYTES) by evicting oldest transfers.
        let mut budget_table = ChunkReassemblyTable::default();
        let chunk_16m = vec![0xAA_u8; 16 * 1024 * 1024];
        for peer in 10_u64..15 {
            assert!(
                budget_table
                    .ingest(peer, 1, 0, 0, 2, chunk_16m.clone(), t_later)
                    .is_none()
            );
            assert!(budget_table.total_bytes <= MAX_TOTAL_CHUNK_BYTES);
        }
        assert!(
            !budget_table.transfers.contains_key(&(10, 1)),
            "oldest 16 MiB transfer must be evicted to stay within MAX_TOTAL_CHUNK_BYTES"
        );
        assert!(budget_table.transfers.contains_key(&(14, 1)));
    }
}
