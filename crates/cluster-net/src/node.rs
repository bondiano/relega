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
use std::future::{Future, pending, poll_fn};
use std::io;
use std::mem;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::task::Poll;
use std::time::Duration;

use relega_cluster::codec::{
    DEFAULT_MAX_BYTES, decode_command, decode_message, decode_outcome, encode_command,
    encode_message, encode_outcome, respond_worker_probe,
};
use relega_cluster::{
    Action, ChatKey, Command, Event, Message, NodeId, Outcome, Owner, Probe, ProposalId, ReadId,
    Replica, ReplicaConfig, TimerId, VoterConfig, Worker,
};
pub use relega_inspect_wire::{ClusterTopology, PeerTopologyView, ShardTopology};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, split};
use tokio::sync::{
    Mutex as AsyncMutex, Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch,
};
use tokio::task::{JoinHandle, JoinSet, spawn_blocking, yield_now};
use tokio::time::{Instant, Sleep, sleep, sleep_until, timeout};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{debug, info, warn};

use crate::discovery::{
    DnsDiscoveryConfig, HostResolver, ResolvedSeeds, SeedEndpoint, TokioHostResolver,
    resolve_host_port, resolve_seed_endpoints,
};
use crate::disk::{
    ClusterFs, DiskCrashPoint, DiskError, DiskPoolJob, DiskReplicaStore, DiskWriterPool,
    DynamicShardCatalog, StripedGroupWal,
};
use crate::opaque::{
    OpaqueApplyError, OpaqueQueryError, OpaqueSlotBatch, OpaqueSnapshotChunk, OpaqueStateEngine,
};
use crate::placement::{
    Membership, NodeRole, PeerAddrChange, PeerRecord, PeerState, rank_candidates_zone_aware,
};
use crate::telemetry::{ClusterMetricsSnapshot, ClusterTelemetry, global_wal_fsync_count};
use crate::tls::{
    NodeTlsMaterial, PeerCertIdentity, ReloadableTlsMaterial, TlsError,
    extract_verified_peer_identity, peer_server_name_for_node,
};
use crate::transport::{BoxedPeerStream, PeerListener, PeerTransport, TokioTcpTransport};
use crate::wire::{
    DEFAULT_MAX_FRAME_BYTES, DEFAULT_WIRE_CAPABILITIES, MAX_SUPPORTED_WIRE_VERSION,
    MIN_SUPPORTED_WIRE_VERSION, RpcBody, RpcResult, V3_WIRE_CAPABILITIES, WIRE_CAP_FOLLOWER_READ,
    WIRE_CAP_LEARN_RANGE, WIRE_CAP_PRE_VOTE, WIRE_CAP_WIRE_V4, WIRE_VERSION, WireChatView,
    WireError, WireFrame, encode_frame_into_versioned, negotiate_wire_version,
    read_frame_versioned, write_frame_versioned,
};

const TICK_MS: u64 = 25;
const MAX_GROUP_COMMIT_BATCH: usize = 128;
const BATCH_IMMEDIATE_THRESHOLD: usize = 32;
const FAST_FSYNC_THRESHOLD_US: u64 = 2_000;
const SINGLE_SHARD_COALESCE_MAX_US: u64 = 450;
const SINGLE_SHARD_REMOTE_COALESCE_MIN_US: u64 = 250;
const SINGLE_SHARD_REMOTE_COALESCE_MAX_US: u64 = 900;
const REMOTE_FORWARD_BURST_WINDOW: Duration = Duration::from_millis(50);
const MAX_FORWARD_BATCH: usize = 128;
const MAX_FORWARD_BATCH_BYTES: usize = 128 * 1024;
const MAX_FORWARD_IN_FLIGHT: usize = 4;
const FORWARD_FAST_DISK_MAX_YIELDS: usize = 8;
const FORWARD_BATCH_COALESCE_US: u64 = 80;
const FORWARD_BATCHER_IDLE_TIMEOUT: Duration = Duration::from_secs(5);
const MULTI_SHARD_BATCH_WINDOW_MAX_US: u64 = 10_000;
const MULTI_SHARD_BATCH_MIN_LINGER_MAX_US: u64 = 2_000;
const MAX_CHUNK_TRANSFERS: usize = 64;
const MAX_CHUNK_TRANSFERS_PER_PEER: usize = 8;
const MAX_TOTAL_CHUNK_BYTES: usize = 64 * 1024 * 1024;
const CHUNK_TRANSFER_TTL: Duration = Duration::from_secs(30);
const MAX_REASSEMBLED_PACKET_BYTES: usize = DEFAULT_MAX_BYTES * 4;
const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_INBOUND_HANDSHAKES: usize = 64;
const MAX_CONCURRENT_INBOUND_RPCS: usize = 256;
const PER_PEER_INBOUND_RPCS: usize = 128;
const MAX_CONCURRENT_INBOUND_PING_REQS: usize = 32;
const DEFAULT_MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
const MAX_PENDING_CONTROL: usize = 4096;
const OPAQUE_APPLIER_QUEUE_CAPACITY: usize = 512;
const OPAQUE_APPLIER_MAX_BATCH_SLOTS: usize = 32;
const DEFAULT_SWIM_PROBE_INTERVAL: Duration = Duration::from_millis(200);
const DEFAULT_SWIM_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const DEFAULT_SWIM_SUSPICION_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_SWIM_GOSSIP_FANOUT: usize = 3;
const CONTROL_LANE_CAPACITY: usize = 1024;
const BULK_LANE_CAPACITY: usize = 256;
const MAX_COALESCED_WRITE_FRAMES: usize = 64;
const MAX_COALESCED_WRITE_BYTES: usize = 256 * 1024;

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
    /// Node or shard queue/byte budget is saturated; caller should back off and retry.
    #[error("cluster node overloaded (pending byte or queue limit reached)")]
    Overloaded,
    /// Replica halted due to disk failure or node shutdown.
    #[error("cluster node halted")]
    Halted,
    /// Schema mismatch, in-flight timeout, or candidate refusal aborted handoff.
    #[error("handoff aborted")]
    HandoffAborted,
    /// Client targeted a stale shard epoch or split/merged key range; refresh metadata and retry.
    #[error("shard {shard} moved (current epoch {epoch})")]
    ShardMoved {
        /// Shard ID that rejected the stale routing request.
        shard: u32,
        /// Latest known routing epoch on the shard.
        epoch: u64,
        /// Voter hint list to refresh routing metadata from.
        hint_voters: Vec<NodeId>,
    },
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
    /// Reserved limit for concurrent pending `Admit`/`OpaqueLog` proposals per shard.
    pub max_pending_admits: usize,
    /// Hard byte budget for pending `Admit`/`OpaqueLog` proposal payloads per shard (default 32 MiB).
    pub max_pending_bytes: usize,
    /// Number of independent WAL stripes (`0` uses default `min(num_cpus, 4)`).
    pub wal_stripes: usize,
    /// Auto-compact voter `.wal` into `.snap` once uncommitted suffix log reaches this count (`0` disables).
    pub auto_compact_wal_entries: usize,
    /// Auto-compact voter `.wal` into `.snap` once `.wal` reaches this size in bytes (`0` disables).
    pub auto_compact_wal_bytes: u64,
    /// Initial free actor capacity advertised in `Hello` / SWIM gossip.
    pub initial_free_capacity: u32,
    /// Capabilities advertised in `Hello` / SWIM gossip.
    pub capabilities: Vec<String>,
    /// Timeout enforced on inbound and outbound TCP+mTLS+`Hello`/`JoinAck` handshakes.
    pub handshake_timeout: Duration,
    /// Interval between SWIM probe + O(1) fan-out gossip cycles.
    pub swim_probe_interval: Duration,
    /// Timeout awaiting direct `SwimPing` or indirect `SwimPingReq` `SwimAck`.
    pub swim_probe_timeout: Duration,
    /// Duration a `Suspect` peer remains suspected before promotion to `PeerState::Dead`.
    pub swim_suspicion_timeout: Duration,
    /// Number of random peers selected per SWIM gossip cycle (`O(1)` fan-out).
    pub swim_gossip_fanout: usize,
    /// Multi-Paxos pipeline window and retry ticks. Reads always require a quorum.
    pub replica_config: ReplicaConfig,
    /// Bounded OS thread count for the shared group-commit WAL writer pool (`0` uses default).
    pub disk_writer_threads: usize,
    /// Optional custom dependency-injected [`PeerTransport`] (defaults to [`TokioTcpTransport`]).
    pub transport: Option<Arc<dyn PeerTransport>>,
    /// Optional custom dependency-injected [`ClusterFs`] (for deterministic crash-FS simulation).
    pub fs: Option<Arc<dyn ClusterFs>>,
    /// Optional external [`OpaqueStateEngine`] materialized deterministically from committed
    /// `Command::OpaqueLog` entries (used by `relega-cluster-store` / `redb`).
    pub opaque_engine: Option<Arc<dyn OpaqueStateEngine>>,
    /// Optional hot-reloadable mutual TLS identity & CA trust store (overrides static `tls`).
    pub tls_reloader: Option<Arc<ReloadableTlsMaterial>>,
    /// Interval for polling file-backed [`ReloadableTlsMaterial`] for rotated PEM certificates.
    pub tls_reload_interval: Duration,
    /// Evict live peer TCP connections automatically after a hot mTLS certificate/CA reload.
    pub rotate_connections_on_tls_reload: bool,
    /// Availability zone / rack label advertised in Wire v4 `Hello`/`JoinAck`/`PeerRecord`.
    pub zone: String,
    /// Lowest wire protocol version advertised/accepted by this node (default `3`).
    pub min_wire_version: u16,
    /// Highest wire protocol version advertised/accepted by this node (default `4`).
    pub max_wire_version: u16,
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
            .field("max_pending_bytes", &self.max_pending_bytes)
            .field("wal_stripes", &self.wal_stripes)
            .field("auto_compact_wal_entries", &self.auto_compact_wal_entries)
            .field("auto_compact_wal_bytes", &self.auto_compact_wal_bytes)
            .field("initial_free_capacity", &self.initial_free_capacity)
            .field("capabilities", &self.capabilities)
            .field("handshake_timeout", &self.handshake_timeout)
            .field("swim_probe_interval", &self.swim_probe_interval)
            .field("swim_probe_timeout", &self.swim_probe_timeout)
            .field("swim_suspicion_timeout", &self.swim_suspicion_timeout)
            .field("swim_gossip_fanout", &self.swim_gossip_fanout)
            .field("replica_config", &self.replica_config)
            .field("disk_writer_threads", &self.disk_writer_threads)
            .field("transport", &self.transport)
            .field("fs", &self.fs)
            .field("opaque_engine", &self.opaque_engine)
            .field("tls_reloader", &self.tls_reloader)
            .field("tls_reload_interval", &self.tls_reload_interval)
            .field(
                "rotate_connections_on_tls_reload",
                &self.rotate_connections_on_tls_reload,
            )
            .field("zone", &self.zone)
            .field("min_wire_version", &self.min_wire_version)
            .field("max_wire_version", &self.max_wire_version)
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
            max_pending_bytes: DEFAULT_MAX_PENDING_BYTES,
            wal_stripes: 0,
            auto_compact_wal_entries: 512,
            auto_compact_wal_bytes: 2 * 1024 * 1024,
            initial_free_capacity: 100,
            capabilities: vec!["profile/v1".into()],
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            swim_probe_interval: DEFAULT_SWIM_PROBE_INTERVAL,
            swim_probe_timeout: DEFAULT_SWIM_PROBE_TIMEOUT,
            swim_suspicion_timeout: DEFAULT_SWIM_SUSPICION_TIMEOUT,
            swim_gossip_fanout: DEFAULT_SWIM_GOSSIP_FANOUT,
            replica_config: ReplicaConfig::default(),
            disk_writer_threads: DiskWriterPool::default_threads(),
            transport: None,
            fs: None,
            opaque_engine: None,
            tls_reloader: None,
            tls_reload_interval: Duration::from_secs(5),
            rotate_connections_on_tls_reload: false,
            zone: String::new(),
            min_wire_version: MIN_SUPPORTED_WIRE_VERSION,
            max_wire_version: MAX_SUPPORTED_WIRE_VERSION,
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

    /// Override the [`ReplicaConfig`] (pipeline window and probe/retry ticks).
    #[must_use]
    pub const fn with_replica_config(mut self, replica_config: ReplicaConfig) -> Self {
        self.replica_config = replica_config;
        self
    }

    /// Override the shared [`DiskWriterPool`] thread count.
    #[must_use]
    pub const fn with_disk_writer_threads(mut self, threads: usize) -> Self {
        self.disk_writer_threads = threads;
        self
    }

    /// Inject a custom [`PeerTransport`] (for example a deterministic `turmoil` simulator).
    #[must_use]
    pub fn with_transport(mut self, transport: Arc<dyn PeerTransport>) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Inject a custom [`ClusterFs`] (for deterministic page-cache + `fsync` crash simulation).
    #[must_use]
    pub fn with_fs(mut self, fs: Arc<dyn ClusterFs>) -> Self {
        self.fs = Some(fs);
        self
    }

    /// Attach an external [`OpaqueStateEngine`] materialized from committed `Command::OpaqueLog` entries.
    #[must_use]
    pub fn with_opaque_engine(mut self, engine: Arc<dyn OpaqueStateEngine>) -> Self {
        self.opaque_engine = Some(engine);
        self
    }

    /// Attach a hot-reloadable [`ReloadableTlsMaterial`] for zero-downtime cert & CA rotation.
    #[must_use]
    pub fn with_tls_reloader(
        mut self,
        reloader: Arc<ReloadableTlsMaterial>,
        poll_interval: Duration,
    ) -> Self {
        self.tls_reloader = Some(reloader);
        self.tls_reload_interval = poll_interval;
        self
    }

    /// Set the node's failure-domain availability zone / rack label (Wire v4 placement).
    #[must_use]
    pub fn with_zone(mut self, zone: impl Into<String>) -> Self {
        self.zone = zone.into();
        self
    }

    /// Restrict the advertised/accepted wire protocol version range (for `v3 <-> v4` rolling upgrades).
    #[must_use]
    pub fn with_wire_version_range(mut self, min_ver: u16, max_ver: u16) -> Self {
        self.min_wire_version =
            min_ver.clamp(MIN_SUPPORTED_WIRE_VERSION, MAX_SUPPORTED_WIRE_VERSION);
        self.max_wire_version = max_ver.clamp(self.min_wire_version, MAX_SUPPORTED_WIRE_VERSION);
        self
    }

    /// Automatically evict existing peer TCP connections after hot mTLS cert/CA rotation.
    #[must_use]
    pub const fn with_rotate_connections_on_tls_reload(mut self, rotate: bool) -> Self {
        self.rotate_connections_on_tls_reload = rotate;
        self
    }

    /// Configure the number of independent striped group WAL files/threads (`0` = default `min(cpus, 4)`).
    #[must_use]
    pub const fn with_wal_stripes(mut self, stripes: usize) -> Self {
        self.wal_stripes = stripes;
        self
    }

    /// Configure the per-shard pending proposal byte budget (default 32 MiB).
    #[must_use]
    pub const fn with_max_pending_bytes(mut self, max_bytes: usize) -> Self {
        self.max_pending_bytes = max_bytes;
        self
    }
}

/// Structured result returned by [`ClusterNode::graceful_drain`] for Kubernetes `preStop` hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrainReport {
    /// Local node ID that was drained.
    pub node_id: NodeId,
    /// Number of hosted shards where steady-state leadership was transferred to a peer.
    pub leaders_transferred: usize,
    /// Number of chats handed off cleanly to healthy `Alive` peers.
    pub chats_handed_off: usize,
    /// Number of chats still owned by this node when drain finished or timed out.
    pub remaining_owned_chats: usize,
    /// Total elapsed wall-clock milliseconds spent draining.
    pub elapsed_ms: u64,
    /// True if `deadline` elapsed before all owned chats were handed off.
    pub timed_out: bool,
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
        reply: ProposalReply,
    },
    ReadChatQuorum {
        key: Option<ChatKey>,
        reply: oneshot::Sender<Result<Option<WireChatView>, ClusterError>>,
    },
    QueryOpaque {
        request: Vec<u8>,
        reply: oneshot::Sender<Result<Vec<u8>, ClusterError>>,
    },
    ReadIndexOnly {
        reply: oneshot::Sender<Result<u64, ClusterError>>,
    },
    TransferLeadership {
        target: NodeId,
    },
    Compact {
        up_to_slot: u64,
        reply: oneshot::Sender<Result<u64, ClusterError>>,
    },
    RetryActive,
    FlushBatch,
    ReadChat {
        key: ChatKey,
        reply: oneshot::Sender<Option<WireChatView>>,
    },
    ListOwnedChats {
        node_id: NodeId,
        reply: oneshot::Sender<Vec<(ChatKey, Owner)>>,
    },
    LogLen(oneshot::Sender<usize>),
    LocalMeta(oneshot::Sender<(u64, u64, u64, VoterConfig)>),
    Topology(oneshot::Sender<ShardTopology>),
    OpaqueSnapshotSynced {
        installed_slot: u64,
    },
    OpaqueSnapshotSyncFailed,
    Shutdown,
}

struct ApplierSlotItem {
    slot: u64,
    command: Command,
    outcome: Outcome,
    active: Option<ActiveProposal>,
}

enum ApplierItem {
    Slot(Box<ApplierSlotItem>),
    Checkpoint {
        requested_target: u64,
        auto_compact: bool,
        reply: Option<oneshot::Sender<Result<u64, ClusterError>>>,
    },
    SnapshotSynced {
        installed_slot: u64,
        tail_slots: Vec<(u64, Command)>,
        waiters: BTreeMap<u64, (Outcome, ActiveProposal)>,
    },
}

enum ApplierEvent {
    SlotGap {
        expected: u64,
        got: u64,
    },
    Halted(String),
    CompactReady {
        target: u64,
        auto_compact: bool,
        reply: Option<oneshot::Sender<Result<u64, ClusterError>>>,
    },
    CompactFailed {
        auto_compact: bool,
        message: String,
        reply: Option<oneshot::Sender<Result<u64, ClusterError>>>,
    },
}

struct RemoteRpcReply {
    node: Arc<NodeInner>,
    from: NodeId,
    shard: usize,
    req_id: u64,
    deadline: Instant,
    control_tx: mpsc::Sender<WireFrame>,
    global_permit: OwnedSemaphorePermit,
    peer_permit: OwnedSemaphorePermit,
}

impl RemoteRpcReply {
    fn is_closed(&self) -> bool {
        self.control_tx.is_closed() || Instant::now() >= self.deadline
    }

    fn deliver(self, result: RpcResult) {
        let Self {
            node,
            from,
            req_id,
            control_tx,
            global_permit,
            peer_permit,
            ..
        } = self;
        if is_blocked(&node, from) {
            return;
        }
        let frame = WireFrame::RpcResponse { req_id, result };
        if let Err(mpsc::error::TrySendError::Full(frame)) = control_tx.try_send(frame) {
            tokio::spawn(async move {
                let _permits = (global_permit, peer_permit);
                let _ = control_tx.send(frame).await;
            });
        }
    }

    fn send_err(self, err: &ClusterError) {
        let (result, send_gossip) = match err {
            ClusterError::NotVoter(_) => (not_voter_rpc_error(&self.node, self.shard), true),
            ClusterError::AdmissionBackpressure => (
                RpcResult::Error {
                    code: "backpressure".into(),
                    message: "admission queue saturated".into(),
                },
                false,
            ),
            ClusterError::Overloaded => (
                RpcResult::Error {
                    code: "overloaded".into(),
                    message: "shard pending queue or byte budget saturated".into(),
                },
                false,
            ),
            _ => (
                RpcResult::Error {
                    code: "unknown".into(),
                    message: "quorum timeout".into(),
                },
                false,
            ),
        };
        if send_gossip && !is_blocked(&self.node, self.from) {
            let _ = self.control_tx.try_send(WireFrame::SwimGossip {
                peers: self.node.membership.snapshot(),
                shard_voters: self.node.membership.shard_voters_snapshot(),
                leader_hints: known_leaders_snapshot(&self.node),
            });
        }
        self.deliver(result);
    }
}

enum ProposalReply {
    Outcome(oneshot::Sender<Result<Outcome, ClusterError>>),
    Opaque(oneshot::Sender<Result<(u64, Vec<u8>), ClusterError>>),
    RemoteOutcome(Box<RemoteRpcReply>),
    RemoteOpaque(Box<RemoteRpcReply>),
}

impl ProposalReply {
    fn is_closed(&self) -> bool {
        match self {
            Self::Outcome(tx) => tx.is_closed(),
            Self::Opaque(tx) => tx.is_closed(),
            Self::RemoteOutcome(remote) | Self::RemoteOpaque(remote) => remote.is_closed(),
        }
    }

    const fn is_opaque(&self) -> bool {
        matches!(self, Self::Opaque(_) | Self::RemoteOpaque(_))
    }

    const fn is_remote(&self) -> bool {
        matches!(self, Self::RemoteOutcome(_) | Self::RemoteOpaque(_))
    }

    fn send_err(self, err: ClusterError) {
        match self {
            Self::Outcome(tx) => {
                let _ = tx.send(Err(err));
            }
            Self::Opaque(tx) => {
                let _ = tx.send(Err(err));
            }
            Self::RemoteOutcome(remote) | Self::RemoteOpaque(remote) => remote.send_err(&err),
        }
    }

    fn resolve(self, slot: u64, outcome: Outcome, opaque: Option<Vec<u8>>) {
        match self {
            Self::Outcome(tx) => {
                let _ = tx.send(Ok(outcome));
            }
            Self::Opaque(tx) => {
                let _ = tx.send(Ok((slot, opaque.unwrap_or_default())));
            }
            Self::RemoteOutcome(remote) => {
                remote.deliver(RpcResult::Outcome(encode_outcome(&outcome)));
            }
            Self::RemoteOpaque(remote) => {
                remote.deliver(RpcResult::Opaque {
                    slot,
                    payload: opaque.unwrap_or_default(),
                });
            }
        }
    }
}

enum ForwardBatchOutcome {
    Outcome(Outcome),
    NotLeader(Option<NodeId>),
    Err(ClusterError),
    Fallback,
}

struct ForwardProposeItem {
    command: Command,
    approx_bytes: usize,
    deadline: Instant,
    reply: oneshot::Sender<ForwardBatchOutcome>,
}

struct AtomicInFlightGuard(Arc<AtomicUsize>);

impl Drop for AtomicInFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn is_pure_admit_batch(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::Batch(items)
            if !items.is_empty() && items.iter().all(|c| matches!(c, Command::Admit { .. }))
    )
}

fn command_op_count(cmd: &Command) -> usize {
    match cmd {
        Command::Batch(items) if !items.is_empty() => items.len(),
        _ => 1,
    }
}

struct PendingProposal {
    command: Command,
    reply: Option<ProposalReply>,
    approx_bytes: usize,
}

fn command_approx_bytes(cmd: &Command) -> usize {
    match cmd {
        Command::Admit { payload, .. } => payload.len().saturating_add(64),
        Command::OpaqueLog { payload, .. } => payload.len().saturating_add(32),
        Command::Batch(items) => items.iter().map(command_approx_bytes).sum(),
        _ => 128,
    }
}

struct PendingCompact {
    target_slot: u64,
    reply: oneshot::Sender<Result<u64, ClusterError>>,
}

enum PendingReadWaiter {
    Chat {
        key: Option<ChatKey>,
        reply: oneshot::Sender<Result<Option<WireChatView>, ClusterError>>,
    },
    Opaque {
        request: Vec<u8>,
        reply: oneshot::Sender<Result<Vec<u8>, ClusterError>>,
    },
    SlotOnly {
        reply: oneshot::Sender<Result<u64, ClusterError>>,
    },
}

impl PendingReadWaiter {
    fn is_closed(&self) -> bool {
        match self {
            Self::Chat { reply, .. } => reply.is_closed(),
            Self::Opaque { reply, .. } => reply.is_closed(),
            Self::SlotOnly { reply } => reply.is_closed(),
        }
    }

    fn send_err(self, err: ClusterError) {
        match self {
            Self::Chat { reply, .. } => {
                let _ = reply.send(Err(err));
            }
            Self::Opaque { reply, .. } => {
                let _ = reply.send(Err(err));
            }
            Self::SlotOnly { reply } => {
                let _ = reply.send(Err(err));
            }
        }
    }
}

struct PeerTx {
    conn_id: u64,
    addr: SocketAddr,
    negotiated_version: u16,
    negotiated_caps: u64,
    control_tx: mpsc::Sender<WireFrame>,
    bulk_tx: mpsc::Sender<WireFrame>,
    evict_tx: watch::Sender<bool>,
}

impl PeerTx {
    fn is_closed(&self) -> bool {
        self.control_tx.is_closed() || self.bulk_tx.is_closed()
    }

    fn lane_for(&self, frame: &WireFrame) -> &mpsc::Sender<WireFrame> {
        if frame.is_control_priority() {
            &self.control_tx
        } else {
            &self.bulk_tx
        }
    }
}

#[derive(Default)]
struct MultiShardBarrierState {
    epoch: u64,
    opened_at: Option<Instant>,
    deadline: Option<Instant>,
    settled_shards: BTreeSet<usize>,
}

/// Event-driven node-wide coalescing barrier with settled-quorum early release for multi-shard
/// `NodeGroupWal` nodes.
///
/// The first shard arriving in an idle wave opens a bounded capture window (`window`); every
/// sibling shard arriving before `deadline` joins the same epoch and wakes on the exact same
/// `Instant`. Only shards whose previous wave has fully settled (`in_flight.is_empty()` and
/// `applier_in_flight == 0`) count toward early release, preventing fast shards from firing the
/// barrier prematurely while sibling shards are still completing their previous wave's `redb`
/// apply and holding the rest of the concurrency permits.
#[derive(Default)]
struct MultiShardBatchBarrier {
    state: Mutex<MultiShardBarrierState>,
    notify: Notify,
}

impl MultiShardBatchBarrier {
    fn register(
        &self,
        shard: usize,
        is_settled: bool,
        now: Instant,
        window: Duration,
        min_linger: Duration,
        target: usize,
    ) -> (u64, Instant, bool) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.deadline.is_none_or(|d| d <= now) {
            guard.epoch = guard.epoch.saturating_add(1);
            guard.opened_at = Some(now);
            guard.deadline = Some(now + window);
            guard.settled_shards.clear();
        }
        if is_settled {
            guard.settled_shards.insert(shard);
            if guard.settled_shards.len() >= target {
                let early_due = guard.opened_at.unwrap_or(now) + min_linger;
                if now >= early_due {
                    let released_epoch = guard.epoch;
                    guard.epoch = guard.epoch.saturating_add(1);
                    guard.opened_at = None;
                    guard.deadline = None;
                    guard.settled_shards.clear();
                    drop(guard);
                    self.notify.notify_waiters();
                    return (released_epoch, now, true);
                }
                if guard.deadline.is_none_or(|d| early_due < d) {
                    guard.deadline = Some(early_due);
                }
                return (guard.epoch, early_due, false);
            }
        }
        let epoch = guard.epoch;
        let due = guard.deadline.unwrap_or(now + window);
        (epoch, due, false)
    }

    fn mark_settled(
        &self,
        epoch: u64,
        shard: usize,
        now: Instant,
        min_linger: Duration,
        target: usize,
    ) -> Option<(Instant, bool)> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.epoch != epoch {
            return None;
        }
        guard.settled_shards.insert(shard);
        if guard.settled_shards.len() >= target {
            let early_due = guard.opened_at.unwrap_or(now) + min_linger;
            if now >= early_due {
                guard.epoch = guard.epoch.saturating_add(1);
                guard.opened_at = None;
                guard.deadline = None;
                guard.settled_shards.clear();
                drop(guard);
                self.notify.notify_waiters();
                return Some((now, true));
            }
            if guard.deadline.is_none_or(|d| early_due < d) {
                guard.deadline = Some(early_due);
            }
            return Some((early_due, false));
        }
        None
    }

    fn release_if_current(&self, epoch: u64) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.epoch == epoch {
            guard.epoch = guard.epoch.saturating_add(1);
            guard.opened_at = None;
            guard.deadline = None;
            guard.settled_shards.clear();
            drop(guard);
            self.notify.notify_waiters();
        }
    }

    fn epoch_completed(&self, epoch: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .epoch
            > epoch
    }
}

struct NodeInner {
    cluster_id: String,
    worker: Worker,
    role: NodeRole,
    config_version: u64,
    min_wire_version: u16,
    max_wire_version: u16,
    rotate_connections_on_tls_reload: bool,
    started_at: Instant,
    max_frame_bytes: usize,
    max_pending_admits: usize,
    max_pending_bytes: usize,
    auto_compact_wal_entries: usize,
    auto_compact_wal_bytes: u64,
    listen_addr: SocketAddr,
    membership: Membership,
    transport: Arc<dyn PeerTransport>,
    fs: Option<Arc<dyn ClusterFs>>,
    tls_acceptor: TlsAcceptor,
    tls_connector: TlsConnector,
    tls_reloader: Arc<ReloadableTlsMaterial>,
    disk_pool: Arc<DiskWriterPool>,
    group_wal: Option<Arc<StripedGroupWal>>,
    multi_shard_barrier: MultiShardBatchBarrier,
    shard_catalog: Mutex<DynamicShardCatalog>,
    opaque_engine: RwLock<Option<Arc<dyn OpaqueStateEngine>>>,
    data_dir: PathBuf,
    entity_scope: bool,
    capacity: usize,
    max_attempts: u32,
    replica_config: ReplicaConfig,
    shard_disks: RwLock<BTreeMap<usize, Arc<DiskReplicaStore>>>,
    shards: RwLock<BTreeMap<usize, mpsc::Sender<ShardInput>>>,
    shard_applied_watches: RwLock<BTreeMap<usize, watch::Receiver<u64>>>,
    shard_last_slots: RwLock<BTreeMap<usize, u64>>,
    shard_learners: RwLock<BTreeMap<usize, usize>>,
    known_leaders: RwLock<BTreeMap<usize, NodeId>>,
    forward_batchers: RwLock<BTreeMap<(NodeId, usize), mpsc::Sender<ForwardProposeItem>>>,
    telemetry: ClusterTelemetry,
    peers: RwLock<BTreeMap<NodeId, PeerTx>>,
    per_peer_rpc_sems: RwLock<BTreeMap<NodeId, Arc<Semaphore>>>,
    dial_locks: Mutex<BTreeMap<NodeId, Arc<AsyncMutex<()>>>>,
    peer_dial_inflight: Mutex<BTreeSet<NodeId>>,
    next_conn_id: AtomicU64,
    next_transfer_id: AtomicU64,
    chunk_reassembly: Mutex<ChunkReassemblyTable>,
    rpc_waiters: Mutex<BTreeMap<(NodeId, u64, u64), oneshot::Sender<RpcResult>>>,
    next_rpc_id: AtomicU64,
    swim_waiters: Mutex<BTreeMap<(NodeId, u64), oneshot::Sender<()>>>,
    next_swim_seq: AtomicU64,
    swim_suspect_since: Mutex<BTreeMap<NodeId, Instant>>,
    peer_backoff: Mutex<BTreeMap<NodeId, (Instant, u32)>>,
    inbound_handshake_sem: Arc<Semaphore>,
    inbound_rpc_sem: Arc<Semaphore>,
    inbound_ping_req_sem: Arc<Semaphore>,
    handshake_timeout: Duration,
    swim_probe_interval: Duration,
    swim_probe_timeout: Duration,
    swim_suspicion_timeout: Duration,
    swim_gossip_fanout: usize,
    accept_reservations: AtomicBool,
    reservations: Mutex<BTreeMap<u64, HandoffReservation>>,
    next_reservation_id: AtomicU64,
    blocked_peers: Mutex<BTreeSet<NodeId>>,
    drop_learn: AtomicBool,
    disk_crash: Mutex<Option<DiskCrashPoint>>,
    opaque_bg_tasks: Mutex<Vec<JoinHandle<()>>>,
    shutdown_tx: watch::Sender<bool>,
}

impl NodeInner {
    fn track_opaque_bg_task(&self, handle: JoinHandle<()>) {
        let mut guard = self
            .opaque_bg_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }
    const fn local_capabilities(&self) -> u64 {
        if self.max_wire_version <= 3 {
            V3_WIRE_CAPABILITIES
        } else {
            DEFAULT_WIRE_CAPABILITIES
        }
    }

    fn current_tick(&self) -> u64 {
        (u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX) / TICK_MS)
            .saturating_add(1)
    }
    fn has_shard(&self, shard: usize) -> bool {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&shard)
    }

    fn shard_tx(&self, shard: usize) -> Option<mpsc::Sender<ShardInput>> {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .cloned()
    }

    fn shard_txs(&self) -> Vec<mpsc::Sender<ShardInput>> {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    fn shard_ids(&self) -> Vec<usize> {
        self.shards
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    fn shard_disk(&self, shard: usize) -> Option<Arc<DiskReplicaStore>> {
        self.shard_disks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .cloned()
    }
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
    #[expect(
        clippy::too_many_lines,
        reason = "single bootstrap entrypoint initializes TLS, disk shards, membership, and background tasks"
    )]
    pub async fn start(config: NodeConfig) -> Result<Self, ClusterError> {
        let boot = DiskReplicaStore::next_boot_id_with_fs(
            &config.data_dir,
            config.node_id,
            config.fs.as_ref(),
        )?;
        let worker = Worker {
            node: config.node_id,
            boot,
        };
        let tls_reloader = match config.tls_reloader {
            Some(ref r) => Arc::clone(r),
            None => Arc::new(ReloadableTlsMaterial::new(&config.tls)?),
        };
        let server_cfg = tls_reloader.build_server_config()?;
        let client_cfg = tls_reloader.build_client_config()?;
        let transport: Arc<dyn PeerTransport> = config
            .transport
            .clone()
            .unwrap_or_else(|| Arc::new(TokioTcpTransport));
        let listener = transport.bind(config.listen_addr).await?;
        let listen_addr = listener.local_addr()?;

        let (resolver, initial_seeds, dynamic_seeds) = resolve_initial_seeds(&config).await;

        let (
            shard_handles,
            shard_runners,
            initial_shard_voters,
            shard_disks,
            group_wal,
            shard_catalog,
        ) = bootstrap_shards(&config, worker)?;
        let membership = build_initial_membership(
            &config,
            &initial_seeds,
            &initial_shard_voters,
            boot,
            listen_addr,
        );

        let disk_pool = if config.fs.is_some() {
            Arc::new(DiskWriterPool::inline_striped(group_wal.as_ref()))
        } else {
            let disk_threads = if config.disk_writer_threads == 0 {
                DiskWriterPool::default_threads()
            } else {
                config.disk_writer_threads
            };
            Arc::new(DiskWriterPool::new_with_striped_group_wal_shards(
                disk_threads,
                group_wal.as_ref(),
                shard_handles.len(),
            ))
        };

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let min_wire_version = config
            .min_wire_version
            .clamp(MIN_SUPPORTED_WIRE_VERSION, MAX_SUPPORTED_WIRE_VERSION);
        let max_wire_version = config
            .max_wire_version
            .clamp(min_wire_version, MAX_SUPPORTED_WIRE_VERSION);
        let inner = Arc::new(NodeInner {
            cluster_id: config.cluster_id,
            worker,
            role: config.role,
            config_version: config.config_version,
            min_wire_version,
            max_wire_version,
            rotate_connections_on_tls_reload: config.rotate_connections_on_tls_reload,
            started_at: Instant::now(),
            max_frame_bytes: config.max_frame_bytes,
            max_pending_admits: config.max_pending_admits.max(1),
            max_pending_bytes: config.max_pending_bytes.max(64 * 1024),
            auto_compact_wal_entries: config.auto_compact_wal_entries,
            auto_compact_wal_bytes: config.auto_compact_wal_bytes,
            listen_addr,
            membership,
            transport,
            fs: config.fs,
            tls_acceptor: TlsAcceptor::from(server_cfg),
            tls_connector: TlsConnector::from(client_cfg),
            tls_reloader: Arc::clone(&tls_reloader),
            disk_pool,
            group_wal,
            multi_shard_barrier: MultiShardBatchBarrier::default(),
            shard_catalog: Mutex::new(shard_catalog),
            opaque_engine: RwLock::new(config.opaque_engine),
            data_dir: config.data_dir,
            entity_scope: config.entity_scope,
            capacity: config.capacity,
            max_attempts: config.max_attempts,
            replica_config: config.replica_config,
            shard_disks: RwLock::new(shard_disks),
            shards: RwLock::new(shard_handles),
            shard_applied_watches: RwLock::new(BTreeMap::new()),
            shard_last_slots: RwLock::new(
                shard_runners
                    .iter()
                    .map(|(s, r, _, _)| (*s, r.last_slot()))
                    .collect(),
            ),
            shard_learners: RwLock::new(
                shard_runners
                    .iter()
                    .map(|(s, r, _, _)| (*s, r.learners().len()))
                    .collect(),
            ),
            known_leaders: RwLock::new(BTreeMap::new()),
            forward_batchers: RwLock::new(BTreeMap::new()),
            telemetry: ClusterTelemetry::default(),
            peers: RwLock::new(BTreeMap::new()),
            per_peer_rpc_sems: RwLock::new(BTreeMap::new()),
            dial_locks: Mutex::new(BTreeMap::new()),
            peer_dial_inflight: Mutex::new(BTreeSet::new()),
            next_conn_id: AtomicU64::new(1),
            next_transfer_id: AtomicU64::new(1),
            chunk_reassembly: Mutex::new(ChunkReassemblyTable::default()),
            rpc_waiters: Mutex::new(BTreeMap::new()),
            next_rpc_id: AtomicU64::new(1),
            swim_waiters: Mutex::new(BTreeMap::new()),
            next_swim_seq: AtomicU64::new(1),
            swim_suspect_since: Mutex::new(BTreeMap::new()),
            peer_backoff: Mutex::new(BTreeMap::new()),
            inbound_handshake_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_INBOUND_HANDSHAKES)),
            inbound_rpc_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_INBOUND_RPCS)),
            inbound_ping_req_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_INBOUND_PING_REQS)),
            handshake_timeout: config.handshake_timeout,
            swim_probe_interval: config.swim_probe_interval.max(Duration::from_millis(20)),
            swim_probe_timeout: config.swim_probe_timeout.max(Duration::from_millis(20)),
            swim_suspicion_timeout: config.swim_suspicion_timeout.max(Duration::from_millis(50)),
            swim_gossip_fanout: config.swim_gossip_fanout.max(1),
            accept_reservations: AtomicBool::new(true),
            reservations: Mutex::new(BTreeMap::new()),
            next_reservation_id: AtomicU64::new(1),
            blocked_peers: Mutex::new(BTreeSet::new()),
            drop_learn: AtomicBool::new(false),
            disk_crash: Mutex::new(None),
            opaque_bg_tasks: Mutex::new(Vec::new()),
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
            let sd = shutdown_rx.clone();
            tasks.spawn(run_dns_refresh_loop(
                node,
                dynamic_seeds,
                resolver,
                config.dns_discovery.refresh_interval,
                sd,
            ));
        }
        if tls_reloader.has_file_backing() && !config.tls_reload_interval.is_zero() {
            let node = Arc::clone(&inner);
            let reloader = Arc::clone(&tls_reloader);
            let interval = config.tls_reload_interval;
            let sd = shutdown_rx;
            tasks.spawn(run_tls_reload_loop(node, reloader, interval, sd));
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

    /// Advisory steady-state leader currently known for `shard`, if any.
    #[must_use]
    pub fn known_leader(&self, shard: usize) -> Option<NodeId> {
        self.inner
            .known_leaders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .copied()
    }

    /// Snapshot of local voter shard IDs hosted on this node.
    #[must_use]
    pub fn hosted_shards(&self) -> Vec<usize> {
        self.inner.shard_ids()
    }

    /// Negotiated wire protocol version (`3` or `4`) for an active peer connection, if connected.
    #[must_use]
    pub fn peer_wire_version(&self, peer_id: NodeId) -> Option<u16> {
        self.inner
            .peers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&peer_id)
            .map(|p| p.negotiated_version)
    }

    /// Negotiated wire capability bitmask for an active peer connection, if connected.
    #[must_use]
    pub fn peer_capabilities(&self, peer_id: NodeId) -> Option<u64> {
        self.inner
            .peers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&peer_id)
            .map(|p| p.negotiated_caps)
    }

    /// Update this node's routing directory with authoritative `(config_version, voters)`
    /// for `shard_id` obtained from the Metadata Control Plane (Shard 0), enabling immediate
    /// client routing to newly split or rebalanced shards without waiting for SWIM gossip.
    pub fn register_shard_voters_hint(
        &self,
        shard_id: u32,
        config_version: u64,
        voters: Vec<NodeId>,
    ) {
        if let Ok(shard) = usize::try_from(shard_id) {
            self.inner
                .membership
                .set_shard_voters(shard, config_version.max(1), voters);
        }
    }

    /// Dynamically boot and attach a new consensus shard (`shard_id: u32`) at runtime
    /// with `voters` (no node restart required — used by online shard split and rebalancing).
    pub async fn add_shard_runtime(
        &self,
        shard_id: u32,
        voters: Vec<NodeId>,
    ) -> Result<(), ClusterError> {
        let shard =
            usize::try_from(shard_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        if self.inner.role != NodeRole::Voter {
            return Err(ClusterError::NotVoter(shard));
        }
        if self.inner.has_shard(shard) {
            return Ok(());
        }
        let extra_group_deltas = match self.inner.group_wal {
            Some(ref gwal) => gwal.replay_shard(shard)?,
            None => Vec::new(),
        };
        let (disk, durable) = DiskReplicaStore::open_with_group_deltas(
            &self.inner.data_dir,
            shard,
            self.inner.worker.node,
            voters.clone(),
            self.inner.entity_scope,
            self.inner.capacity,
            self.inner.max_attempts,
            false,
            self.inner.fs.clone(),
            &extra_group_deltas,
            self.inner.group_wal.is_some(),
        )?;
        let replica =
            Replica::open_with_config(self.inner.worker, durable, self.inner.replica_config);
        if let Some(engine) = self.opaque_engine() {
            let already_applied = engine.applied_slot(shard);
            let base_slot = replica.base_slot();
            if base_slot <= already_applied {
                for (idx, cmd) in replica.log().iter().enumerate() {
                    let slot = base_slot.saturating_add(idx as u64).saturating_add(1);
                    if slot > already_applied {
                        match apply_opaque_command(engine.as_ref(), shard, slot, cmd) {
                            Ok(_) => {}
                            Err(OpaqueApplyError::SlotGap { .. }) => break,
                            Err(OpaqueApplyError::Storage(msg)) => {
                                return Err(ClusterError::Io(io::Error::other(msg)));
                            }
                        }
                    }
                }
            }
        }
        {
            let mut cat = self
                .inner
                .shard_catalog
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cat.shards.insert(shard_id, voters);
            cat.save(
                &self.inner.data_dir,
                self.inner.worker.node,
                self.inner.fs.as_deref(),
            )?;
        }
        let cfg_ver = replica.config_version();
        let all_voters = replica.config().all_voters();
        let disk = Arc::new(disk);
        let (tx, rx) = mpsc::channel(1024);

        self.inner
            .shard_disks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, Arc::clone(&disk));
        self.inner
            .shards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, tx);
        self.inner
            .membership
            .set_shard_voters(shard, cfg_ver, all_voters);
        self.inner
            .shard_last_slots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, replica.last_slot());
        self.inner
            .shard_learners
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, replica.learners().len());

        let node_ref = Arc::clone(&self.inner);
        let sd = self.inner.shutdown_tx.subscribe();
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .spawn(run_voter_shard(node_ref, shard, replica, disk, rx, sd));
        broadcast_gossip_now(&self.inner).await;
        Ok(())
    }

    /// Dynamically stop and detach `shard_id` from this voter node at runtime (used after
    /// online shard merge or voter migration completes).
    pub fn remove_shard_runtime(&self, shard_id: u32) -> bool {
        let Ok(shard) = usize::try_from(shard_id) else {
            return false;
        };
        let removed_tx = self
            .inner
            .shards
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard);
        let _ = self
            .inner
            .shard_disks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard);
        self.inner
            .known_leaders
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard);
        self.inner
            .shard_last_slots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard);
        self.inner
            .shard_learners
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard);
        {
            let mut cat = self
                .inner
                .shard_catalog
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if cat.shards.remove(&shard_id).is_some() {
                let _ = cat.save(
                    &self.inner.data_dir,
                    self.inner.worker.node,
                    self.inner.fs.as_deref(),
                );
            }
        }
        if let Some(tx) = removed_tx {
            let _ = tx.try_send(ShardInput::Shutdown);
            true
        } else {
            false
        }
    }

    /// Return a clone of the attached external [`OpaqueStateEngine`], if configured and active.
    #[must_use]
    pub fn opaque_engine(&self) -> Option<Arc<dyn OpaqueStateEngine>> {
        self.inner
            .opaque_engine
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Inspect local disk counters `(wal_bytes, wal_append_count, wal_sync_count)` for `shard`.
    #[must_use]
    pub fn shard_disk_stats(&self, shard: usize) -> Option<(u64, u64, u64)> {
        self.inner
            .shard_disk(shard)
            .map(|d| (d.wal_bytes(), d.wal_append_count(), d.wal_sync_count()))
    }

    /// Total physical durable `fsync`/`F_FULLFSYNC` barriers issued by this node's shared
    /// [`StripedGroupWal`] (or per-shard WAL when running single-shard without a group WAL).
    #[must_use]
    pub fn total_physical_wal_syncs(&self) -> u64 {
        if let Some(ref gwal) = self.inner.group_wal {
            gwal.sync_count()
        } else {
            self.inner
                .shard_disks
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .map(|d| d.wal_sync_count())
                .sum()
        }
    }

    /// Capture a lock-free snapshot of live cluster metrics (histograms, counters, gauges)
    /// and publish current gauges to `metrics` when `feature = "metrics"` is enabled.
    #[must_use]
    pub fn metrics_snapshot(&self) -> ClusterMetricsSnapshot {
        let mut alive = 0_u64;
        let mut suspect = 0_u64;
        let mut draining = 0_u64;
        let mut dead = 0_u64;
        for p in self.inner.membership.snapshot() {
            match p.state {
                PeerState::Alive => alive += 1,
                PeerState::Suspect => suspect += 1,
                PeerState::Draining => draining += 1,
                PeerState::Dead => dead += 1,
            }
        }
        let wal_segment_bytes = if let Some(ref gwal) = self.inner.group_wal {
            gwal.total_bytes()
        } else {
            self.inner
                .shard_disks
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .map(|d| d.wal_bytes())
                .sum()
        };
        let engine_opt = self.opaque_engine();
        let mut max_redb_lag = 0_u64;
        if let Some(ref engine) = engine_opt {
            let last_slots = self
                .inner
                .shard_last_slots
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            for (&shard, &last_slot) in last_slots.iter() {
                let applied = engine.applied_slot(shard);
                let lag = last_slot.saturating_sub(applied);
                if lag > max_redb_lag {
                    max_redb_lag = lag;
                }
            }
        }
        let learners_count: u64 = self
            .inner
            .shard_learners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|&n| n as u64)
            .sum();

        let t = &self.inner.telemetry;
        let snap = ClusterMetricsSnapshot {
            paxos_commits_total: t.paxos_commit.count(),
            wal_fsyncs_total: global_wal_fsync_count(),
            read_index_total: t.read_index.count(),
            leader_changes_total: t.leader_changes_total.load(Ordering::Relaxed),
            pre_votes_total: t.pre_votes_total.load(Ordering::Relaxed),
            backpressure_rejected_total: t.backpressure_rejected_total.load(Ordering::Relaxed),
            tls_reloads_ok_total: t.tls_reloads_ok_total.load(Ordering::Relaxed),
            tls_reloads_error_total: t.tls_reloads_error_total.load(Ordering::Relaxed),
            swim_transitions_total: t.swim_transitions_total.load(Ordering::Relaxed),
            redb_lag_slots: max_redb_lag,
            wal_segment_bytes,
            swim_peers_alive: alive,
            swim_peers_suspect: suspect,
            swim_peers_draining: draining,
            swim_peers_dead: dead,
            learners_count,
        };
        snap.emit_gauges();
        snap
    }

    /// Render live cluster + attached opaque storage metrics in Prometheus text exposition format.
    #[must_use]
    pub fn render_prometheus_metrics(&self) -> String {
        let snap = self.metrics_snapshot();
        let opaque_fragment = self
            .opaque_engine()
            .map(|e| e.prometheus_metrics_fragment())
            .unwrap_or_default();
        snap.render_prometheus(&self.inner.telemetry, &opaque_fragment)
    }

    /// Evaluate Kubernetes `/readyz` readiness:
    /// - node is not shutting down, `Draining`, or `Dead`,
    /// - for every hosted voter shard, a majority quorum of configured voters is reachable (not `Dead`),
    /// - if an [`OpaqueStateEngine`] is attached, `redb` lag across hosted shards is `<= max_redb_lag_slots`.
    pub fn readiness_check(&self, max_redb_lag_slots: u64) -> Result<(), String> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(String::from("node shutting down"));
        }
        let me = self.inner.membership.self_record();
        if matches!(me.state, PeerState::Draining | PeerState::Dead) {
            return Err(format!("node state is {:?}", me.state));
        }
        let peers_by_id: BTreeMap<NodeId, PeerState> = self
            .inner
            .membership
            .snapshot()
            .into_iter()
            .map(|p| (p.node_id, p.state))
            .collect();
        for shard in self.inner.shard_ids() {
            let voters = self.voters_for_shard(shard);
            if voters.is_empty() {
                continue;
            }
            let quorum = (voters.len() / 2) + 1;
            let live_voters = voters
                .iter()
                .filter(|vid| {
                    **vid == self.node_id()
                        || !matches!(peers_by_id.get(vid), Some(PeerState::Dead))
                })
                .count();
            if live_voters < quorum {
                return Err(format!(
                    "shard {shard} quorum unreachable ({live_voters}/{quorum} live voters)"
                ));
            }
        }
        let snap = self.metrics_snapshot();
        if snap.redb_lag_slots > max_redb_lag_slots {
            return Err(format!(
                "redb apply lag {} exceeds readiness limit {max_redb_lag_slots}",
                snap.redb_lag_slots
            ));
        }
        Ok(())
    }

    /// Step down steady-state leadership on `shard` and invite `target` to assume leadership.
    pub async fn transfer_leadership(
        &self,
        shard: usize,
        target: NodeId,
    ) -> Result<(), ClusterError> {
        let tx = self
            .inner
            .shard_tx(shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        tx.send(ShardInput::TransferLeadership { target })
            .await
            .map_err(|_| ClusterError::Halted)
    }

    /// Verify linearizable quorum health of `shard` via `ReadIndex` (zero WAL writes, zero `fsync`).
    pub async fn is_shard_healthy(&self, shard: usize, deadline: Duration) -> bool {
        let started = Instant::now();
        let ok = self.read_quorum_inner(shard, None, deadline).await.is_ok();
        if ok {
            self.inner.telemetry.record_read_index(started.elapsed());
        }
        ok
    }

    /// Update this node's advertised free capacity and propagate via SWIM gossip.
    pub fn update_free_capacity(&self, free_capacity: u32) {
        self.inner.membership.update_self_capacity(free_capacity);
    }

    /// Mark this node as `Draining` in SWIM so no new chats are placed here.
    pub fn begin_drain(&self) {
        self.inner.membership.mark_self_draining();
        self.inner.telemetry.record_swim_transition("draining");
        info!(
            node_id = self.node_id(),
            "cluster node entered Draining state"
        );
    }

    /// Execute a full production graceful drain for Kubernetes `preStop` hooks:
    /// 1. Mark `self` as [`PeerState::Draining`] and flush SWIM gossip to connected peers.
    /// 2. Discover owned chats across all known cluster shards (locally for voters AND via
    ///    authenticated `RpcBody::ListOwnedChats` for `NodeRole::Worker`), reserve capacity on
    ///    the best healthy `Alive` candidate, and execute live [`Self::handoff`].
    /// 3. For voters, transfer steady-state leadership off this node and confirm step-down.
    #[expect(
        clippy::too_many_lines,
        reason = "graceful drain handles both Voter and Worker roles with reservation, handoff, and confirmed leader step-down"
    )]
    pub async fn graceful_drain(&self, deadline: Duration) -> DrainReport {
        let started = Instant::now();
        self.begin_drain();
        broadcast_gossip_now(&self.inner).await;

        let my_id = self.node_id();
        let my_zone = self.self_record().zone;
        let hosted = self.hosted_shards();
        let mut all_shards: BTreeSet<usize> = hosted.iter().copied().collect();
        for shard in self.inner.membership.shard_voters_snapshot().keys() {
            all_shards.insert(*shard);
        }
        all_shards.insert(0);
        let shards: Vec<usize> = all_shards.into_iter().collect();

        let mut chats_handed_off = 0_usize;
        let mut leaders_transferred = 0_usize;
        let mut timed_out = false;

        for &shard in &shards {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                timed_out = true;
                break;
            }
            let Ok(owned) = self.list_owned_chats_on_shard(shard, my_id, rem).await else {
                continue;
            };
            if owned.is_empty() {
                continue;
            }
            let peers = self.peers();
            for (key, owner) in owned {
                let rem_chat = deadline.saturating_sub(started.elapsed());
                if rem_chat.is_zero() {
                    timed_out = true;
                    break;
                }
                let routing_key = format!("{}:{}:{}", key.bot, key.chat, key.scope);
                let candidates: Vec<PeerRecord> = rank_candidates_zone_aware(
                    &routing_key,
                    &peers,
                    None,
                    if my_zone.is_empty() {
                        None
                    } else {
                        Some(my_zone.as_str())
                    },
                )
                .into_iter()
                .filter(|p| {
                    p.node_id != my_id
                        && p.state == PeerState::Alive
                        && p.boot_id > 0
                        && p.free_capacity > 0
                        && !is_blocked(&self.inner, p.node_id)
                })
                .collect();

                for target in candidates {
                    let rem_try = deadline.saturating_sub(started.elapsed());
                    if rem_try.is_zero() {
                        timed_out = true;
                        break;
                    }
                    let Ok(Ok(grant)) = self
                        .reserve_handoff_on_peer(
                            target.node_id,
                            &key,
                            None,
                            rem_try.min(Duration::from_secs(5)),
                            rem_try.min(Duration::from_secs(2)),
                        )
                        .await
                    else {
                        continue;
                    };
                    let target_worker = Worker {
                        node: target.node_id,
                        boot: grant.boot_id,
                    };
                    let rem_handoff = deadline.saturating_sub(started.elapsed());
                    let handoff_ok = if rem_handoff.is_zero() {
                        timed_out = true;
                        false
                    } else {
                        self.handoff(
                            shard,
                            key.clone(),
                            owner,
                            target_worker,
                            |_| true,
                            rem_handoff,
                        )
                        .await
                        .is_ok()
                    };
                    let _ = self
                        .release_handoff_on_peer(
                            target.node_id,
                            &key,
                            grant.reservation_id,
                            Duration::from_millis(500),
                        )
                        .await;
                    if handoff_ok {
                        chats_handed_off += 1;
                        break;
                    }
                }
            }
        }

        let mut remaining_owned_chats = 0_usize;
        for &shard in &shards {
            let rem = deadline
                .saturating_sub(started.elapsed())
                .max(Duration::from_millis(250));
            if let Ok(owned) = self.list_owned_chats_on_shard(shard, my_id, rem).await {
                remaining_owned_chats += owned.len();
            }
        }

        let peers = self.peers();
        for &shard in &hosted {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                timed_out = true;
                break;
            }
            let voters = self.voters_for_shard(shard);
            let target_voter = voters.into_iter().find(|&v| {
                v != my_id
                    && !is_blocked(&self.inner, v)
                    && peers
                        .iter()
                        .any(|p| p.node_id == v && p.state == PeerState::Alive)
            });
            if let Some(target) = target_voter
                && self.transfer_leadership(shard, target).await.is_ok()
            {
                // Confirm steady-state leadership actually moved off `my_id`.
                let confirm_deadline = Instant::now() + rem.min(Duration::from_millis(300));
                while Instant::now() < confirm_deadline {
                    if self.known_leader(shard) != Some(my_id) {
                        break;
                    }
                    sleep(Duration::from_millis(15)).await;
                }
                if self.known_leader(shard) != Some(my_id) {
                    leaders_transferred += 1;
                }
            }
        }

        broadcast_gossip_now(&self.inner).await;

        DrainReport {
            node_id: my_id,
            leaders_transferred,
            chats_handed_off,
            remaining_owned_chats,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            timed_out,
        }
    }

    /// List all `(ChatKey, Owner)` pairs currently owned by `node_id` on `shard`, querying
    /// locally when hosted or via Wire v4 [`RpcBody::ListOwnedChats`] when running as a Worker.
    pub async fn list_owned_chats_on_shard(
        &self,
        shard: usize,
        node_id: NodeId,
        deadline: Duration,
    ) -> Result<Vec<(ChatKey, Owner)>, ClusterError> {
        if self.inner.has_shard(shard) {
            return self.owned_chats_on_shard(shard, node_id).await;
        }
        let res = self
            .call_voter_rpc(
                shard,
                RpcBody::ListOwnedChats {
                    owner_node: node_id,
                },
                deadline,
            )
            .await?;
        match res {
            RpcResult::OwnedChats(entries) => Ok(entries
                .into_iter()
                .map(|(bot, chat, scope, node, boot, epoch)| {
                    (
                        ChatKey { bot, chat, scope },
                        Owner {
                            worker: Worker { node, boot },
                            epoch,
                        },
                    )
                })
                .collect()),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// Wire v4 RPC: dynamically mount `shard_id` with `voters` on remote peer `peer_id`
    /// (or locally when `peer_id == self.node_id()`).
    pub async fn mount_shard_on_peer(
        &self,
        peer_id: NodeId,
        shard_id: u32,
        voters: Vec<NodeId>,
        deadline: Duration,
    ) -> Result<(), ClusterError> {
        if peer_id == self.node_id() {
            if let Some(engine) = self.opaque_engine()
                && let Ok(shard) = usize::try_from(shard_id)
            {
                engine
                    .mount_shard_runtime(shard)
                    .map_err(|msg| ClusterError::Io(io::Error::other(msg)))?;
            }
            return self.add_shard_runtime(shard_id, voters).await;
        }
        let shard =
            usize::try_from(shard_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        match self
            .send_peer_rpc(peer_id, shard, RpcBody::MountShard { voters }, deadline)
            .await?
        {
            RpcResult::Unit => Ok(()),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// Wire v4 RPC: dynamically unmount `shard_id` from remote peer `peer_id`
    /// (or locally when `peer_id == self.node_id()`).
    pub async fn unmount_shard_on_peer(
        &self,
        peer_id: NodeId,
        shard_id: u32,
        remove_files: bool,
        deadline: Duration,
    ) -> Result<(), ClusterError> {
        let shard =
            usize::try_from(shard_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        if peer_id == self.node_id() {
            let _ = self.remove_shard_runtime(shard_id);
            if let Some(engine) = self.opaque_engine() {
                let _ = engine.unmount_shard_runtime(shard);
            }
            if remove_files {
                DiskReplicaStore::remove_shard_files(
                    &self.inner.data_dir,
                    shard,
                    self.inner.worker.node,
                    self.inner.fs.as_ref(),
                );
            }
            return Ok(());
        }
        match self
            .send_peer_rpc(
                peer_id,
                shard,
                RpcBody::UnmountShard { remove_files },
                deadline,
            )
            .await?
        {
            RpcResult::Unit => Ok(()),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// Wire v4 RPC: export a frozen MVCC key range `[range_lo, range_hi)` from `peer_id` on `shard`.
    pub async fn export_key_range_from_peer(
        &self,
        peer_id: NodeId,
        shard: usize,
        range_lo: Vec<u8>,
        range_hi: Vec<u8>,
        chunk_bytes: u32,
        deadline: Duration,
    ) -> Result<(u64, Vec<Vec<u8>>), ClusterError> {
        if peer_id == self.node_id() {
            let engine = self.opaque_engine().ok_or_else(|| ClusterError::Rejected {
                code: "no_opaque_engine".into(),
                message: "node has no OpaqueStateEngine attached".into(),
            })?;
            return engine
                .export_key_range(shard, &range_lo, &range_hi, chunk_bytes as usize)
                .map_err(|message| ClusterError::Rejected {
                    code: "export_range_failed".into(),
                    message,
                });
        }
        match self
            .send_peer_rpc(
                peer_id,
                shard,
                RpcBody::ExportKeyRange {
                    range_lo,
                    range_hi,
                    chunk_bytes,
                },
                deadline,
            )
            .await?
        {
            RpcResult::KeyRangeChunks { base_slot, chunks } => Ok((base_slot, chunks)),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// List all `(ChatKey, Owner)` pairs currently owned by `node_id` on local `shard`.
    pub async fn owned_chats_on_shard(
        &self,
        shard: usize,
        node_id: NodeId,
    ) -> Result<Vec<(ChatKey, Owner)>, ClusterError> {
        let tx = self
            .inner
            .shard_tx(shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ShardInput::ListOwnedChats {
            node_id,
            reply: reply_tx,
        })
        .await
        .map_err(|_| ClusterError::Halted)?;
        reply_rx.await.map_err(|_| ClusterError::Halted)
    }

    /// Atomically hot-reload mutual TLS leaf certificate, key, and/or CA trust store without
    /// restarting this node. Returns the new monotonic TLS generation.
    pub fn reload_tls(&self, material: &NodeTlsMaterial) -> Result<u64, ClusterError> {
        match self.inner.tls_reloader.reload(material) {
            Ok(gen_id) => {
                self.inner.telemetry.record_tls_reload(true);
                info!(
                    node_id = self.node_id(),
                    tls_generation = gen_id,
                    "reloaded mTLS material"
                );
                Ok(gen_id)
            }
            Err(err) => {
                self.inner.telemetry.record_tls_reload(false);
                warn!(node_id = self.node_id(), error = %err, "mTLS reload failed");
                Err(err.into())
            }
        }
    }

    /// Re-check file-backed PEM files and hot-reload if changed (returns `Ok(Some(gen))` on reload).
    pub fn reload_tls_from_files(&self) -> Result<Option<u64>, ClusterError> {
        match self.inner.tls_reloader.reload_from_files() {
            Ok(Some(gen_id)) => {
                self.inner.telemetry.record_tls_reload(true);
                info!(
                    node_id = self.node_id(),
                    tls_generation = gen_id,
                    "reloaded mTLS certificates from PEM files"
                );
                Ok(Some(gen_id))
            }
            Ok(None) => Ok(None),
            Err(err) => {
                self.inner.telemetry.record_tls_reload(false);
                warn!(node_id = self.node_id(), error = %err, "mTLS PEM reload failed");
                Err(err.into())
            }
        }
    }

    /// Current monotonic TLS reload generation (`>= 1`).
    #[must_use]
    pub fn tls_generation(&self) -> u64 {
        self.inner.tls_reloader.generation()
    }

    /// Gracefully evict current peer TCP connections so subsequent traffic re-handshakes
    /// immediately under the latest hot-reloaded mTLS certificates and CA trust store.
    pub fn rotate_peer_connections(&self) {
        rotate_peer_connections_inner(&self.inner);
    }

    /// Resume this node from `Draining` back to `Alive` in SWIM, restoring nominal
    /// advertised capacity and propagating via higher incarnation.
    ///
    /// Returns `true` when the node transitioned out of `Draining`.
    #[must_use]
    pub fn end_drain(&self) -> bool {
        let resumed = self.inner.membership.resume_self_from_drain();
        if resumed {
            self.inner.telemetry.record_swim_transition("alive");
            info!(
                node_id = self.node_id(),
                "cluster node resumed Alive from Draining"
            );
        }
        resumed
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
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for id in blocked {
            if let Some(old) = peers.remove(id) {
                let _ = old.evict_tx.send(true);
            }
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

    /// Propose `command` to `shard`, forwarding to the current `known_leader` when known to
    /// avoid multi-voter proposer duels, returning the quorum-committed [`Outcome`] or
    /// [`ClusterError::Unknown`] if quorum cannot confirm within `deadline`.
    pub async fn propose(
        &self,
        shard: usize,
        command: Command,
        deadline: Duration,
    ) -> Result<Outcome, ClusterError> {
        let started = Instant::now();
        let res = self.propose_inner(shard, command, deadline, started).await;
        if res.is_ok() {
            self.inner.telemetry.record_paxos_commit(started.elapsed());
        }
        res
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles leader forwarding fast path, local voter admission, and fallback RPC routing in one linear flow"
    )]
    async fn propose_inner(
        &self,
        shard: usize,
        command: Command,
        deadline: Duration,
        started: Instant,
    ) -> Result<Outcome, ClusterError> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(ClusterError::Halted);
        }
        let bytes_for_fwd = || encode_command(&command);
        let deadline_ms = u64::try_from(deadline.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);

        // Leader forwarding fast path: when this node is a follower and knows a live steady leader
        // for `shard`, forward normal commands directly to that leader (following up to 2
        // `NotLeader` redirects) to keep commits 1-RTT without proposer duels. Keep
        // reconfiguration proposals local when this node is a voter so we never forward an
        // eviction to the outgoing leader and the caller observes the new config_version locally.
        if !command.is_reconfiguration() && self.inner.has_shard(shard) {
            let mut hops = 0_u8;
            while hops < 2 {
                let Some(leader) = self.known_leader(shard) else {
                    break;
                };
                if leader == self.node_id()
                    || is_blocked(&self.inner, leader)
                    || !is_peer_connected(&self.inner, leader)
                    || !self.inner.membership.is_voter_for_shard(shard, leader)
                {
                    break;
                }
                let rem = deadline.saturating_sub(started.elapsed());
                if rem.is_zero() {
                    return Err(ClusterError::Unknown);
                }
                let fwd_deadline = rem.min(Duration::from_secs(5));
                if matches!(command, Command::Admit { .. }) {
                    match forward_admit_batched(
                        &self.inner,
                        leader,
                        shard,
                        command.clone(),
                        fwd_deadline,
                    )
                    .await
                    {
                        Ok(ForwardBatchOutcome::Outcome(out)) => return Ok(out),
                        Ok(ForwardBatchOutcome::NotLeader(leader_hint)) => {
                            set_known_leader(&self.inner, shard, leader_hint);
                            hops += 1;
                            continue;
                        }
                        Ok(ForwardBatchOutcome::Err(err)) | Err(err) => return Err(err),
                        Ok(ForwardBatchOutcome::Fallback) => {
                            clear_known_leader_if(&self.inner, shard, leader);
                            break;
                        }
                    }
                }
                let fwd_ms = u64::try_from(fwd_deadline.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                match self
                    .send_peer_rpc(
                        leader,
                        shard,
                        RpcBody::Propose {
                            command: bytes_for_fwd(),
                            deadline_ms: fwd_ms,
                        },
                        fwd_deadline,
                    )
                    .await
                {
                    Ok(RpcResult::Outcome(raw)) => {
                        return decode_outcome(&raw)
                            .map_err(|e| ClusterError::Wire(WireError::Decode(format!("{e:?}"))));
                    }
                    Ok(RpcResult::NotLeader { leader_hint }) => {
                        set_known_leader(&self.inner, shard, leader_hint);
                        hops += 1;
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "backpressure" => {
                        return Err(ClusterError::AdmissionBackpressure);
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "overloaded" => {
                        return Err(ClusterError::Overloaded);
                    }
                    Ok(RpcResult::Error { code, message })
                        if code != "unknown" && code != "not_voter" =>
                    {
                        return Err(ClusterError::Rejected { code, message });
                    }
                    _ => {
                        clear_known_leader_if(&self.inner, shard, leader);
                        break;
                    }
                }
            }
        }

        let rem_local = deadline.saturating_sub(started.elapsed());
        if rem_local.is_zero() {
            return Err(ClusterError::Unknown);
        }
        if let Some(tx) = self.inner.shard_tx(shard) {
            let (reply_tx, reply_rx) = oneshot::channel();
            if timeout(
                rem_local,
                tx.send(ShardInput::Propose {
                    command: command.clone(),
                    reply: ProposalReply::Outcome(reply_tx),
                }),
            )
            .await
            .map_err(|_| ClusterError::Unknown)?
            .is_err()
            {
                return Err(ClusterError::Halted);
            }
            let rem_wait = deadline.saturating_sub(started.elapsed());
            match timeout(rem_wait, reply_rx).await {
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
        let result = self
            .call_voter_rpc(
                shard,
                RpcBody::Propose {
                    command: bytes_for_fwd(),
                    deadline_ms: u64::try_from(rem.as_millis()).unwrap_or(deadline_ms).max(1),
                },
                rem,
            )
            .await?;
        match result {
            RpcResult::Outcome(raw) => decode_outcome(&raw)
                .map_err(|e| ClusterError::Wire(WireError::Decode(format!("{e:?}")))),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, .. } if code == "not_voter" => {
                Err(ClusterError::NotVoter(shard))
            }
            RpcResult::Error { code, .. } if code == "backpressure" => {
                Err(ClusterError::AdmissionBackpressure)
            }
            RpcResult::Error { code, .. } if code == "overloaded" => Err(ClusterError::Overloaded),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Chat(_)
            | RpcResult::Reservation { .. }
            | RpcResult::NotLeader { .. }
            | RpcResult::Opaque { .. }
            | RpcResult::SnapshotChunk { .. }
            | RpcResult::OwnedChats(_)
            | RpcResult::Unit
            | RpcResult::KeyRangeChunks { .. }
            | RpcResult::ReadIndex { .. }
            | RpcResult::ShardProgress { .. } => Err(ClusterError::Unknown),
        }
    }

    /// Propose an opaque log entry (`Command::OpaqueLog`) to `shard`, returning the
    /// committed consensus slot and the deterministic materialized reply bytes from the
    /// shard's [`OpaqueStateEngine`].
    pub async fn propose_opaque(
        &self,
        shard: usize,
        namespace: u64,
        payload: Vec<u8>,
        deadline: Duration,
    ) -> Result<(u64, Vec<u8>), ClusterError> {
        let started = Instant::now();
        let res = self
            .propose_opaque_inner(shard, namespace, payload, deadline, started)
            .await;
        if res.is_ok() {
            self.inner.telemetry.record_paxos_commit(started.elapsed());
        }
        res
    }

    #[expect(
        clippy::too_many_lines,
        reason = "mirrors leader-forwarded propose flow for opaque materialized state engines"
    )]
    async fn propose_opaque_inner(
        &self,
        shard: usize,
        namespace: u64,
        payload: Vec<u8>,
        deadline: Duration,
        started: Instant,
    ) -> Result<(u64, Vec<u8>), ClusterError> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(ClusterError::Halted);
        }
        let deadline_ms = u64::try_from(deadline.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);

        if self.inner.has_shard(shard) {
            let mut hops = 0_u8;
            while hops < 2 {
                let Some(leader) = self.known_leader(shard) else {
                    break;
                };
                if leader == self.node_id()
                    || is_blocked(&self.inner, leader)
                    || !is_peer_connected(&self.inner, leader)
                    || !self.inner.membership.is_voter_for_shard(shard, leader)
                {
                    break;
                }
                let rem = deadline.saturating_sub(started.elapsed());
                if rem.is_zero() {
                    return Err(ClusterError::Unknown);
                }
                let fwd_deadline = rem.min(Duration::from_secs(5));
                let fwd_ms = u64::try_from(fwd_deadline.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                match self
                    .send_peer_rpc(
                        leader,
                        shard,
                        RpcBody::ProposeOpaque {
                            namespace,
                            payload: payload.clone(),
                            deadline_ms: fwd_ms,
                        },
                        fwd_deadline,
                    )
                    .await
                {
                    Ok(RpcResult::Opaque { slot, payload }) => return Ok((slot, payload)),
                    Ok(RpcResult::NotLeader { leader_hint }) => {
                        set_known_leader(&self.inner, shard, leader_hint);
                        hops += 1;
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "backpressure" => {
                        return Err(ClusterError::AdmissionBackpressure);
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "overloaded" => {
                        return Err(ClusterError::Overloaded);
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "not_voter" => {
                        clear_known_leader_if(&self.inner, shard, leader);
                        break;
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "unknown" => {
                        // Do NOT locally re-propose a potentially non-idempotent OpaqueLog after
                        // a forwarding timeout; surface `Unknown` so caller reconciles by receipt.
                        clear_known_leader_if(&self.inner, shard, leader);
                        return Err(ClusterError::Unknown);
                    }
                    Ok(RpcResult::Error { code, message }) => {
                        return Err(ClusterError::Rejected { code, message });
                    }
                    Err(ClusterError::Unknown) => {
                        clear_known_leader_if(&self.inner, shard, leader);
                        if is_peer_connected(&self.inner, leader) {
                            return Err(ClusterError::Unknown);
                        }
                        break;
                    }
                    _ => {
                        clear_known_leader_if(&self.inner, shard, leader);
                        break;
                    }
                }
            }
        }

        let rem_local = deadline.saturating_sub(started.elapsed());
        if rem_local.is_zero() {
            return Err(ClusterError::Unknown);
        }
        if let Some(tx) = self.inner.shard_tx(shard) {
            let (reply_tx, reply_rx) = oneshot::channel();
            if timeout(
                rem_local,
                tx.send(ShardInput::Propose {
                    command: Command::OpaqueLog {
                        namespace,
                        payload: payload.clone(),
                    },
                    reply: ProposalReply::Opaque(reply_tx),
                }),
            )
            .await
            .map_err(|_| ClusterError::Unknown)?
            .is_err()
            {
                return Err(ClusterError::Halted);
            }
            let rem_wait = deadline.saturating_sub(started.elapsed());
            match timeout(rem_wait, reply_rx).await {
                Ok(Ok(Err(ClusterError::NotVoter(_)))) => {}
                Ok(Ok(res)) => return res,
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
                RpcBody::ProposeOpaque {
                    namespace,
                    payload,
                    deadline_ms: u64::try_from(rem.as_millis()).unwrap_or(deadline_ms).max(1),
                },
                rem,
            )
            .await?;
        match result {
            RpcResult::Opaque { slot, payload } => Ok((slot, payload)),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, .. } if code == "not_voter" => {
                Err(ClusterError::NotVoter(shard))
            }
            RpcResult::Error { code, .. } if code == "backpressure" => {
                Err(ClusterError::AdmissionBackpressure)
            }
            RpcResult::Error { code, .. } if code == "overloaded" => Err(ClusterError::Overloaded),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Outcome(_)
            | RpcResult::Chat(_)
            | RpcResult::Reservation { .. }
            | RpcResult::NotLeader { .. }
            | RpcResult::SnapshotChunk { .. }
            | RpcResult::OwnedChats(_)
            | RpcResult::Unit
            | RpcResult::KeyRangeChunks { .. }
            | RpcResult::ReadIndex { .. }
            | RpcResult::ShardProgress { .. } => Err(ClusterError::Unknown),
        }
    }

    /// Execute a linearizable quorum `ReadIndex` query against the external
    /// [`OpaqueStateEngine`] for `shard` (zero WAL writes, zero `fsync` on steady leader).
    ///
    /// When this node is a follower hosting `shard` with an attached [`OpaqueStateEngine`] and
    /// the steady leader negotiated [`WIRE_CAP_FOLLOWER_READ`], this automatically executes a
    /// **True Follower Read** (fetching only `at_slot` via `FollowerReadIndex`, waiting for local
    /// `applied_slot >= at_slot`, and serving `engine.query` locally with 0 WAL writes and 0
    /// leader query CPU).
    pub async fn query_opaque(
        &self,
        shard: usize,
        request: Vec<u8>,
        deadline: Duration,
    ) -> Result<Vec<u8>, ClusterError> {
        let started = Instant::now();
        let res = self
            .query_opaque_inner(shard, request, deadline, started)
            .await;
        if res.is_ok() {
            self.inner.telemetry.record_read_index(started.elapsed());
        }
        res
    }

    #[expect(
        clippy::too_many_lines,
        reason = "automatic true follower read, leader forwarding, local ReadIndex quorum wait, and opaque engine dispatch"
    )]
    async fn query_opaque_inner(
        &self,
        shard: usize,
        request: Vec<u8>,
        deadline: Duration,
        started: Instant,
    ) -> Result<Vec<u8>, ClusterError> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(ClusterError::Halted);
        }
        if self.inner.has_shard(shard)
            && self.opaque_engine().is_some()
            && let Some(leader) = self.known_leader(shard)
            && leader != self.node_id()
            && !is_blocked(&self.inner, leader)
            && peer_has_cap(&self.inner, leader, WIRE_CAP_FOLLOWER_READ)
            && self.voters_for_shard(shard).contains(&leader)
        {
            let fr_deadline = deadline.min(Duration::from_secs(2));
            match self
                .follower_read_opaque_inner(shard, request.clone(), fr_deadline)
                .await
            {
                Ok(bytes) => return Ok(bytes),
                Err(ClusterError::Rejected { code, message }) => {
                    return Err(ClusterError::Rejected { code, message });
                }
                Err(_) => {}
            }
        }
        if self.inner.has_shard(shard) {
            let mut hops = 0_u8;
            while hops < 2 {
                let Some(leader) = self.known_leader(shard) else {
                    break;
                };
                if leader == self.node_id()
                    || is_blocked(&self.inner, leader)
                    || !is_peer_connected(&self.inner, leader)
                    || !self.inner.membership.is_voter_for_shard(shard, leader)
                {
                    break;
                }
                let rem = deadline.saturating_sub(started.elapsed());
                if rem.is_zero() {
                    return Err(ClusterError::Unknown);
                }
                let fwd_deadline = rem.min(Duration::from_secs(5));
                let fwd_ms = u64::try_from(fwd_deadline.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                match self
                    .send_peer_rpc(
                        leader,
                        shard,
                        RpcBody::QueryOpaque {
                            request: request.clone(),
                            deadline_ms: fwd_ms,
                        },
                        fwd_deadline,
                    )
                    .await
                {
                    Ok(RpcResult::Opaque { payload, .. }) => return Ok(payload),
                    Ok(RpcResult::NotLeader { leader_hint }) => {
                        set_known_leader(&self.inner, shard, leader_hint);
                        hops += 1;
                    }
                    Ok(RpcResult::Error { code, .. }) if code == "overloaded" => {
                        return Err(ClusterError::Overloaded);
                    }
                    Ok(RpcResult::Error { code, message })
                        if code != "unknown" && code != "not_voter" =>
                    {
                        return Err(ClusterError::Rejected { code, message });
                    }
                    _ => {
                        clear_known_leader_if(&self.inner, shard, leader);
                        break;
                    }
                }
            }
        }

        let rem_local = deadline.saturating_sub(started.elapsed());
        if rem_local.is_zero() {
            return Err(ClusterError::Unknown);
        }
        if let Some(tx) = self.inner.shard_tx(shard) {
            let (reply_tx, reply_rx) = oneshot::channel();
            if timeout(
                rem_local,
                tx.send(ShardInput::QueryOpaque {
                    request: request.clone(),
                    reply: reply_tx,
                }),
            )
            .await
            .map_err(|_| ClusterError::Unknown)?
            .is_err()
            {
                return Err(ClusterError::Halted);
            }
            let rem_wait = deadline.saturating_sub(started.elapsed());
            match timeout(rem_wait, reply_rx).await {
                Ok(Ok(Err(ClusterError::NotVoter(_)))) => {}
                Ok(Ok(res)) => return res,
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
                RpcBody::QueryOpaque {
                    request,
                    deadline_ms: u64::try_from(rem.as_millis()).unwrap_or(u64::MAX).max(1),
                },
                rem,
            )
            .await?;
        match result {
            RpcResult::Opaque { payload, .. } => Ok(payload),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, .. } if code == "not_voter" => {
                Err(ClusterError::NotVoter(shard))
            }
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Outcome(_)
            | RpcResult::Chat(_)
            | RpcResult::Reservation { .. }
            | RpcResult::NotLeader { .. }
            | RpcResult::SnapshotChunk { .. }
            | RpcResult::OwnedChats(_)
            | RpcResult::Unit
            | RpcResult::KeyRangeChunks { .. }
            | RpcResult::ReadIndex { .. }
            | RpcResult::ShardProgress { .. } => Err(ClusterError::Unknown),
        }
    }

    /// Execute a linearizable **True Follower Read** on `shard` (`WIRE_CAP_FOLLOWER_READ`):
    /// obtains the leader's quorum-confirmed `at_slot` via `RpcBody::FollowerReadIndex` (0 WAL
    /// writes, 0 leadership theft, 0 leader query CPU), waits until this replica's local
    /// [`OpaqueStateEngine`] has materialized `applied_slot >= at_slot`, and evaluates `request`
    /// locally against this node's own MVCC snapshot.
    pub async fn follower_read_opaque(
        &self,
        shard: usize,
        request: Vec<u8>,
        deadline: Duration,
    ) -> Result<Vec<u8>, ClusterError> {
        let started = Instant::now();
        let res = self
            .follower_read_opaque_inner(shard, request, deadline)
            .await;
        if res.is_ok() {
            self.inner.telemetry.record_read_index(started.elapsed());
        }
        res
    }

    async fn follower_read_opaque_inner(
        &self,
        shard: usize,
        request: Vec<u8>,
        deadline: Duration,
    ) -> Result<Vec<u8>, ClusterError> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(ClusterError::Halted);
        }
        let engine = self.opaque_engine().ok_or_else(|| ClusterError::Rejected {
            code: "no_opaque_engine".into(),
            message: "node has no OpaqueStateEngine attached".into(),
        })?;
        let shard_tx = self
            .inner
            .shard_tx(shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let started = Instant::now();
        let at_slot = self.fetch_leader_read_index(shard, deadline).await?;

        // Wait until local opaque state has applied up to `at_slot`.
        let mut watch_opt = self
            .inner
            .shard_applied_watches
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .cloned();
        let mut nudged_sync = false;
        loop {
            let cur = engine
                .applied_slot(shard)
                .max(watch_opt.as_ref().map_or(0, |rx| *rx.borrow()));
            if cur >= at_slot {
                break;
            }
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                return Err(ClusterError::Unknown);
            }
            if !nudged_sync {
                let _ = shard_tx.try_send(ShardInput::Event(Event::Sync));
                nudged_sync = true;
            }
            if let Some(ref mut rx) = watch_opt {
                let step = rem.min(Duration::from_millis(50));
                match timeout(step, rx.changed()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => return Err(ClusterError::Halted),
                    Err(_) => {
                        let _ = shard_tx.try_send(ShardInput::Event(Event::Sync));
                    }
                }
            } else {
                sleep(rem.min(Duration::from_millis(10))).await;
                let _ = shard_tx.try_send(ShardInput::Event(Event::Sync));
            }
        }

        if self.inner.fs.is_some() {
            match engine.query(shard, at_slot, &request) {
                Ok(bytes) => Ok(bytes),
                Err(OpaqueQueryError::Behind { .. }) => Err(ClusterError::Unknown),
                Err(OpaqueQueryError::Storage(message)) => Err(ClusterError::Rejected {
                    code: "opaque_query_error".into(),
                    message,
                }),
            }
        } else {
            match spawn_blocking(move || engine.query(shard, at_slot, &request)).await {
                Ok(Ok(bytes)) => Ok(bytes),
                Ok(Err(OpaqueQueryError::Behind { .. })) => Err(ClusterError::Unknown),
                Ok(Err(OpaqueQueryError::Storage(message))) => Err(ClusterError::Rejected {
                    code: "opaque_query_error".into(),
                    message,
                }),
                Err(_) => Err(ClusterError::Halted),
            }
        }
    }

    async fn fetch_leader_read_index(
        &self,
        shard: usize,
        deadline: Duration,
    ) -> Result<u64, ClusterError> {
        let started = Instant::now();
        let mut hops = 0_u8;
        while hops < 3 {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                return Err(ClusterError::Unknown);
            }
            let target = self.known_leader(shard).filter(|&l| {
                l != self.node_id()
                    && !is_blocked(&self.inner, l)
                    && self.voters_for_shard(shard).contains(&l)
            });
            let Some(leader) = target else {
                // Fall back to trying active voter peers supporting FollowerReadIndex.
                let voters = self.voters_for_shard(shard);
                for voter in voters {
                    if voter == self.node_id() || is_blocked(&self.inner, voter) {
                        continue;
                    }
                    let rem_v = deadline.saturating_sub(started.elapsed());
                    if rem_v.is_zero() {
                        return Err(ClusterError::Unknown);
                    }
                    let ms = u64::try_from(rem_v.as_millis()).unwrap_or(u64::MAX).max(1);
                    let res = self
                        .send_peer_rpc(
                            voter,
                            shard,
                            RpcBody::FollowerReadIndex { deadline_ms: ms },
                            rem_v.min(Duration::from_secs(2)),
                        )
                        .await;
                    if let Ok(RpcResult::ReadIndex { at_slot }) = res {
                        set_known_leader(&self.inner, shard, Some(voter));
                        return Ok(at_slot);
                    } else if let Ok(RpcResult::NotLeader { leader_hint }) = res {
                        set_known_leader(&self.inner, shard, leader_hint);
                        break;
                    }
                }
                hops += 1;
                continue;
            };
            let ms = u64::try_from(rem.as_millis()).unwrap_or(u64::MAX).max(1);
            match self
                .send_peer_rpc(
                    leader,
                    shard,
                    RpcBody::FollowerReadIndex { deadline_ms: ms },
                    rem,
                )
                .await
            {
                Ok(RpcResult::ReadIndex { at_slot }) => return Ok(at_slot),
                Ok(RpcResult::NotLeader { leader_hint }) => {
                    set_known_leader(&self.inner, shard, leader_hint);
                    hops += 1;
                }
                Ok(RpcResult::Error { code, message })
                    if code != "unknown" && code != "not_voter" =>
                {
                    return Err(ClusterError::Rejected { code, message });
                }
                _ => {
                    clear_known_leader_if(&self.inner, shard, leader);
                    return Err(ClusterError::Unknown);
                }
            }
        }
        Err(ClusterError::Unknown)
    }

    /// Inspect local consensus and opaque-engine progress `(base_slot, last_slot, applied_slot)` for `shard`.
    pub async fn local_shard_progress(
        &self,
        shard: usize,
    ) -> Result<(u64, u64, u64), ClusterError> {
        let tx = self
            .inner
            .shard_tx(shard)
            .ok_or(ClusterError::UnknownShard(shard))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ShardInput::LocalMeta(reply_tx))
            .await
            .map_err(|_| ClusterError::Halted)?;
        let (base_slot, last_slot, _, _) = reply_rx.await.map_err(|_| ClusterError::Halted)?;
        let applied_slot = self
            .opaque_engine()
            .map_or(last_slot, |e| e.applied_slot(shard));
        Ok((base_slot, last_slot, applied_slot))
    }

    /// Query a remote peer's consensus and opaque-engine progress `(base_slot, last_slot, applied_slot)`
    /// for `shard` over Wire v4 (`RpcBody::ShardProgress`).
    pub async fn remote_shard_progress(
        &self,
        peer: NodeId,
        shard: usize,
        deadline: Duration,
    ) -> Result<(u64, u64, u64), ClusterError> {
        if peer == self.node_id() {
            return self.local_shard_progress(shard).await;
        }
        match self
            .send_peer_rpc(peer, shard, RpcBody::ShardProgress, deadline)
            .await?
        {
            RpcResult::ShardProgress {
                base_slot,
                last_slot,
                applied_slot,
            } => Ok((base_slot, last_slot, applied_slot)),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// Register a non-voting Learner replica on `shard` via [`Command::AddLearner`] so it receives
    /// active `Learn`/`LearnRange` replication without participating in quorum votes.
    pub async fn add_learner(
        &self,
        shard: usize,
        learner: NodeId,
        deadline: Duration,
    ) -> Result<Outcome, ClusterError> {
        self.propose(shard, Command::AddLearner { node: learner }, deadline)
            .await
    }

    /// Remove a non-voting Learner replica from `shard` via [`Command::RemoveLearner`].
    pub async fn remove_learner(
        &self,
        shard: usize,
        learner: NodeId,
        deadline: Duration,
    ) -> Result<Outcome, ClusterError> {
        self.propose(shard, Command::RemoveLearner { node: learner }, deadline)
            .await
    }

    /// Promote a caught-up non-voting Learner to full voting membership via Joint Consensus,
    /// enforcing a strict catch-up gate: if `learner` lags behind the shard's current `last_slot`
    /// by more than `max_lag_slots` (in either consensus log or attached `OpaqueStateEngine`),
    /// promotion is rejected BEFORE proposing `ReconfigureJoint` so a lagging node can never
    /// destabilize quorum availability.
    pub async fn promote_learner_to_voter(
        &self,
        shard: usize,
        learner: NodeId,
        max_lag_slots: u64,
        deadline: Duration,
    ) -> Result<u64, ClusterError> {
        let started = Instant::now();
        let rem = || deadline.saturating_sub(started.elapsed());
        let (_, leader_last_slot, _) = self.local_shard_progress(shard).await?;
        let (_, learner_last_slot, learner_applied) = self
            .remote_shard_progress(learner, shard, rem().min(Duration::from_secs(3)))
            .await?;
        let effective_learner_slot = learner_last_slot.min(learner_applied);
        let lag = leader_last_slot.saturating_sub(effective_learner_slot);
        if lag > max_lag_slots {
            return Err(ClusterError::Rejected {
                code: "learner_not_caught_up".into(),
                message: format!(
                    "learner {learner} lags shard {shard} by {lag} slots (max allowed {max_lag_slots})"
                ),
            });
        }
        let mut new_voters = self.voters_for_shard(shard);
        if !new_voters.contains(&learner) {
            new_voters.push(learner);
            new_voters.sort_unstable();
        }
        self.reconfigure_voters(shard, new_voters, rem()).await
    }

    /// Fetch one streamed MVCC snapshot chunk for `shard` from `peer`.
    pub async fn fetch_opaque_snapshot_chunk(
        &self,
        peer: NodeId,
        shard: usize,
        snapshot_id: u64,
        offset: u64,
        max_bytes: u32,
        deadline: Duration,
    ) -> Result<OpaqueSnapshotChunk, ClusterError> {
        let res = self
            .send_peer_rpc(
                peer,
                shard,
                RpcBody::FetchSnapshotChunk {
                    snapshot_id,
                    offset,
                    max_bytes,
                },
                deadline,
            )
            .await?;
        match res {
            RpcResult::SnapshotChunk {
                snapshot_id,
                base_slot,
                offset,
                total_bytes,
                data,
                is_last,
            } => Ok(OpaqueSnapshotChunk {
                snapshot_id,
                base_slot,
                offset,
                total_bytes,
                data,
                is_last,
            }),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            _ => Err(ClusterError::Unknown),
        }
    }

    /// Stream an entire MVCC snapshot for `shard` from `peer` in bounded chunks (`chunk_bytes`)
    /// and install it atomically into this node's attached [`OpaqueStateEngine`], returning
    /// the installed `base_slot`.
    pub async fn install_opaque_snapshot_from_peer(
        &self,
        peer: NodeId,
        shard: usize,
        chunk_bytes: u32,
        deadline: Duration,
    ) -> Result<u64, ClusterError> {
        install_opaque_snapshot_from_peer_inner(&self.inner, peer, shard, chunk_bytes, deadline)
            .await
    }

    /// Execute a linearizable quorum `ReadIndex` on `shard` (zero WAL writes, zero `fsync` on
    /// steady leader) and return the committed state of `key`.
    pub async fn read_chat_quorum(
        &self,
        shard: usize,
        key: ChatKey,
        deadline: Duration,
    ) -> Result<Option<WireChatView>, ClusterError> {
        let started = Instant::now();
        let res = self.read_quorum_inner(shard, Some(key), deadline).await;
        if res.is_ok() {
            self.inner.telemetry.record_read_index(started.elapsed());
        }
        res
    }

    #[expect(
        clippy::too_many_lines,
        reason = "leader forwarding, local ReadIndex barrier, and chat view extraction"
    )]
    async fn read_quorum_inner(
        &self,
        shard: usize,
        key: Option<ChatKey>,
        deadline: Duration,
    ) -> Result<Option<WireChatView>, ClusterError> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(ClusterError::Halted);
        }
        let started = Instant::now();
        // Forward read directly to steady leader when local node is a follower so the read
        // completes via 0-WAL `ReadIndex` instead of triggering a cold leadership barrier.
        if self.inner.has_shard(shard) {
            let mut hops = 0_u8;
            while hops < 2 {
                let Some(leader) = self.known_leader(shard) else {
                    break;
                };
                if leader == self.node_id()
                    || is_blocked(&self.inner, leader)
                    || !self.voters_for_shard(shard).contains(&leader)
                {
                    break;
                }
                let rem = deadline.saturating_sub(started.elapsed());
                if rem.is_zero() {
                    return Err(ClusterError::Unknown);
                }
                let fwd_deadline = rem.min(Duration::from_millis(500));
                let fwd_ms = u64::try_from(fwd_deadline.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                let k = key.clone().unwrap_or_else(|| ChatKey::entity(0, 0));
                match self
                    .send_peer_rpc(
                        leader,
                        shard,
                        RpcBody::ReadChat {
                            bot: k.bot,
                            chat: k.chat,
                            scope: k.scope,
                            deadline_ms: fwd_ms,
                        },
                        fwd_deadline,
                    )
                    .await
                {
                    Ok(RpcResult::Chat(view)) => {
                        return Ok(if key.is_some() { view } else { None });
                    }
                    Ok(RpcResult::NotLeader { leader_hint }) => {
                        set_known_leader(&self.inner, shard, leader_hint);
                        hops += 1;
                    }
                    _ => {
                        clear_known_leader_if(&self.inner, shard, leader);
                        break;
                    }
                }
            }
        }

        let rem_local = deadline.saturating_sub(started.elapsed());
        if rem_local.is_zero() {
            return Err(ClusterError::Unknown);
        }
        if let Some(tx) = self.inner.shard_tx(shard) {
            let (reply_tx, reply_rx) = oneshot::channel();
            if timeout(
                rem_local,
                tx.send(ShardInput::ReadChatQuorum {
                    key: key.clone(),
                    reply: reply_tx,
                }),
            )
            .await
            .map_err(|_| ClusterError::Unknown)?
            .is_err()
            {
                return Err(ClusterError::Halted);
            }
            let rem_wait = deadline.saturating_sub(started.elapsed());
            match timeout(rem_wait, reply_rx).await {
                Ok(Ok(Err(ClusterError::NotVoter(_)))) => {
                    // Forward linearizable read to active voters.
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
        let k = key.clone().unwrap_or_else(|| ChatKey::entity(0, 0));
        let result = self
            .call_voter_rpc(
                shard,
                RpcBody::ReadChat {
                    bot: k.bot,
                    chat: k.chat,
                    scope: k.scope,
                    deadline_ms: u64::try_from(rem.as_millis()).unwrap_or(u64::MAX).max(1),
                },
                rem,
            )
            .await?;
        match result {
            RpcResult::Chat(view) => Ok(if key.is_some() { view } else { None }),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, .. } if code == "not_voter" => {
                Err(ClusterError::NotVoter(shard))
            }
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Outcome(_)
            | RpcResult::Reservation { .. }
            | RpcResult::NotLeader { .. }
            | RpcResult::Opaque { .. }
            | RpcResult::SnapshotChunk { .. }
            | RpcResult::OwnedChats(_)
            | RpcResult::Unit
            | RpcResult::KeyRangeChunks { .. }
            | RpcResult::ReadIndex { .. }
            | RpcResult::ShardProgress { .. } => Err(ClusterError::Unknown),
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
            .shard_tx(shard)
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
        let is_voter = self.inner.has_shard(shard);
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
            .shard_tx(shard)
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
            .shard_tx(shard)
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
            .shard_tx(shard)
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
            .shard_tx(shard)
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
            RpcResult::Outcome(_)
            | RpcResult::Chat(_)
            | RpcResult::NotLeader { .. }
            | RpcResult::Opaque { .. }
            | RpcResult::SnapshotChunk { .. }
            | RpcResult::OwnedChats(_)
            | RpcResult::Unit
            | RpcResult::KeyRangeChunks { .. }
            | RpcResult::ReadIndex { .. }
            | RpcResult::ShardProgress { .. } => Err(ClusterError::Unknown),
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
        send_peer_rpc_inner(&self.inner, peer, shard, body, deadline).await
    }

    async fn call_voter_rpc(
        &self,
        shard: usize,
        body: RpcBody,
        deadline: Duration,
    ) -> Result<RpcResult, ClusterError> {
        if *self.inner.shutdown_tx.borrow() {
            return Err(ClusterError::Halted);
        }
        let started = Instant::now();
        let mut tried = BTreeSet::new();
        let mut last_result: Option<RpcResult> = None;
        let mut saw_not_leader_only = true;
        let mut tried_any_this_round = false;
        loop {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                break;
            }
            let mut candidates: Vec<NodeId> = self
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
            if let Some(leader) = self.known_leader(shard)
                && let Some(pos) = candidates.iter().position(|&v| v == leader)
            {
                candidates.swap(0, pos);
            }
            let Some(&voter) = candidates.first() else {
                if tried_any_this_round && saw_not_leader_only && rem > Duration::from_millis(30) {
                    tried.clear();
                    tried_any_this_round = false;
                    saw_not_leader_only = true;
                    sleep(Duration::from_millis(25).min(rem)).await;
                    continue;
                }
                break;
            };
            tried.insert(voter);
            tried_any_this_round = true;
            let remaining_count = u32::try_from(candidates.len()).unwrap_or(1).max(1);
            let per_try = (rem / remaining_count)
                .max(Duration::from_millis(800))
                .min(rem);
            match self
                .send_peer_rpc(voter, shard, body.clone(), per_try)
                .await
            {
                Ok(RpcResult::NotLeader { leader_hint }) => {
                    set_known_leader(&self.inner, shard, leader_hint);
                }
                Ok(RpcResult::Error { code, message })
                    if code == "not_voter" || code == "unknown" =>
                {
                    saw_not_leader_only = false;
                    clear_known_leader_if(&self.inner, shard, voter);
                    last_result = Some(RpcResult::Error { code, message });
                }
                Ok(res) => return Ok(res),
                Err(_) => {
                    saw_not_leader_only = false;
                    clear_known_leader_if(&self.inner, shard, voter);
                }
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
        let shard_txs = self.inner.shard_txs();
        let mut shards = Vec::with_capacity(shard_txs.len());
        for tx in shard_txs {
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
        let evicted: Vec<PeerTx> = {
            let mut guard = self
                .inner
                .peers
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            mem::take(&mut *guard).into_values().collect()
        };
        for peer in evicted {
            let _ = peer.evict_tx.send(true);
        }
        self.inner
            .rpc_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.inner
            .swim_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let mut taken = {
            let mut guard = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            mem::take(&mut *guard)
        };
        taken.abort_all();
        while taken.join_next().await.is_some() {}
        let bg_handles = {
            let mut guard = self
                .inner
                .opaque_bg_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            mem::take(&mut *guard)
        };
        for handle in bg_handles {
            let _ = handle.await;
        }
        let pool = Arc::clone(&self.inner.disk_pool);
        if self.inner.fs.is_some() {
            pool.shutdown();
        } else {
            let _ = spawn_blocking(move || pool.shutdown()).await;
        }
        self.inner
            .shard_disks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.inner
            .shard_applied_watches
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let _ = self
            .inner
            .opaque_engine
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

fn set_known_leader(inner: &NodeInner, shard: usize, leader: Option<NodeId>) {
    let prev = inner
        .known_leaders
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&shard)
        .copied();
    if prev == leader {
        return;
    }
    let mut guard = inner
        .known_leaders
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if guard.get(&shard).copied() == leader {
        return;
    }
    match leader {
        Some(id) => {
            guard.insert(shard, id);
            drop(guard);
            inner.telemetry.record_leader_change();
            info!(
                node_id = inner.worker.node,
                shard,
                old_leader = ?prev,
                new_leader = id,
                "cluster shard leader changed"
            );
        }
        None => {
            guard.remove(&shard);
        }
    }
}

fn clear_known_leader_if(inner: &NodeInner, shard: usize, stale_leader: NodeId) {
    if inner
        .known_leaders
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&shard)
        != Some(&stale_leader)
    {
        return;
    }
    let mut guard = inner
        .known_leaders
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if guard.get(&shard) == Some(&stale_leader) {
        guard.remove(&shard);
    }
}

fn known_leaders_snapshot(inner: &NodeInner) -> BTreeMap<usize, NodeId> {
    inner
        .known_leaders
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn clear_known_leaders_for_peer(inner: &NodeInner, peer_id: NodeId) {
    inner
        .known_leaders
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|_, leader| *leader != peer_id);
}

fn merge_peer_and_invalidate_rebooted_leader(inner: &NodeInner, peer: PeerRecord) {
    let peer_id = peer.node_id;
    let boot_advanced = inner
        .membership
        .boot_id_of(peer_id)
        .is_some_and(|prev_boot| peer.boot_id > prev_boot);
    inner.membership.merge_peer(peer);
    if boot_advanced {
        clear_known_leaders_for_peer(inner, peer_id);
    }
}

fn merge_leader_hints(inner: &NodeInner, hints: BTreeMap<usize, NodeId>) {
    if hints.is_empty() {
        return;
    }
    let mut guard = inner
        .known_leaders
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    for (shard, leader) in hints {
        // Voters hosting `shard` learn leadership authoritatively from Paxos traffic
        // (`replica.leader_hint()`), never from stale asynchronous SWIM gossip.
        if inner.has_shard(shard) {
            continue;
        }
        guard.insert(shard, leader);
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
        zone: config.zone.clone(),
        addr_epoch: 0,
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

type ShardDisks = BTreeMap<usize, Arc<DiskReplicaStore>>;

type BootstrapShardsResult = (
    ShardHandles,
    Vec<ShardRunner>,
    InitialShardVoters,
    ShardDisks,
    Option<Arc<StripedGroupWal>>,
    DynamicShardCatalog,
);

#[expect(
    clippy::too_many_lines,
    reason = "boots dynamic shard catalog, striped group WAL, per-shard disk stores, and opaque tail replay"
)]
fn bootstrap_shards(
    config: &NodeConfig,
    worker: Worker,
) -> Result<BootstrapShardsResult, ClusterError> {
    let mut shard_handles = BTreeMap::new();
    let mut shard_runners = Vec::new();
    let mut initial_shard_voters = Vec::new();
    let mut shard_disks = BTreeMap::new();
    let mut group_wal: Option<Arc<StripedGroupWal>> = None;
    let shard_catalog = if config.role == NodeRole::Voter {
        DynamicShardCatalog::load(&config.data_dir, config.node_id, config.fs.as_deref())?
    } else {
        DynamicShardCatalog::default()
    };
    if config.role == NodeRole::Voter {
        let mut boot_shards: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        for &shard in &config.shards {
            boot_shards.insert(shard, config.voters.clone());
        }
        for (&dyn_id, dyn_voters) in &shard_catalog.shards {
            if let Ok(shard) = usize::try_from(dyn_id) {
                boot_shards
                    .entry(shard)
                    .or_insert_with(|| dyn_voters.clone());
            }
        }
        let gwal_exists =
            StripedGroupWal::exists_in_dir(&config.data_dir, config.node_id, config.fs.as_deref());
        let mut replayed_group = if boot_shards.len() > 1 || gwal_exists {
            let requested_stripes = if config.fs.is_some() {
                1
            } else if config.wal_stripes == 0 {
                StripedGroupWal::default_stripes().min(boot_shards.len().max(1))
            } else {
                config.wal_stripes.clamp(1, 8)
            };
            let (gwal, deltas) = StripedGroupWal::open_with_fs(
                &config.data_dir,
                config.node_id,
                requested_stripes,
                config.fs.clone(),
            )?;
            group_wal = Some(Arc::new(gwal));
            deltas
        } else {
            BTreeMap::new()
        };
        for (shard, voters) in boot_shards {
            let extra_deltas = replayed_group.remove(&shard).unwrap_or_default();
            let require_existing = config.require_existing_disk && config.shards.contains(&shard);
            let (disk, durable) = DiskReplicaStore::open_with_group_deltas(
                &config.data_dir,
                shard,
                config.node_id,
                voters,
                config.entity_scope,
                config.capacity,
                config.max_attempts,
                require_existing,
                config.fs.clone(),
                &extra_deltas,
                group_wal.is_some(),
            )?;
            let replica = Replica::open_with_config(worker, durable, config.replica_config);
            if let Some(ref engine) = config.opaque_engine {
                engine
                    .mount_shard_runtime(shard)
                    .map_err(|msg| ClusterError::Io(io::Error::other(msg)))?;
                let already_applied = engine.applied_slot(shard);
                let base_slot = replica.base_slot();
                if base_slot <= already_applied {
                    for (idx, cmd) in replica.log().iter().enumerate() {
                        let slot = base_slot.saturating_add(idx as u64).saturating_add(1);
                        if slot > already_applied {
                            match apply_opaque_command(engine.as_ref(), shard, slot, cmd) {
                                Ok(_) => {}
                                Err(OpaqueApplyError::SlotGap { .. }) => break,
                                Err(OpaqueApplyError::Storage(msg)) => {
                                    return Err(ClusterError::Io(io::Error::other(msg)));
                                }
                            }
                        }
                    }
                }
            }
            initial_shard_voters.push((
                shard,
                replica.config_version(),
                replica.config().all_voters(),
            ));
            let disk = Arc::new(disk);
            shard_disks.insert(shard, Arc::clone(&disk));
            let (tx, rx) = mpsc::channel(1024);
            shard_handles.insert(shard, tx);
            shard_runners.push((shard, replica, disk, rx));
        }
    }
    Ok((
        shard_handles,
        shard_runners,
        initial_shard_voters,
        shard_disks,
        group_wal,
        shard_catalog,
    ))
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

struct RpcWaiterGuard<'a> {
    inner: &'a NodeInner,
    key: (NodeId, u64, u64),
    armed: bool,
}

impl Drop for RpcWaiterGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.inner
                .rpc_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.key);
        }
    }
}

async fn forward_admit_batched(
    node: &Arc<NodeInner>,
    leader: NodeId,
    shard: usize,
    command: Command,
    deadline: Duration,
) -> Result<ForwardBatchOutcome, ClusterError> {
    if *node.shutdown_tx.borrow() {
        return Err(ClusterError::Halted);
    }
    let approx_bytes = command_approx_bytes(&command);
    let abs_deadline = Instant::now() + deadline;
    let mut cmd_slot = Some(command);
    for _ in 0..2 {
        let tx = get_or_spawn_forward_batcher(node, leader, shard);
        let (reply_tx, reply_rx) = oneshot::channel();
        let item = ForwardProposeItem {
            command: cmd_slot.take().expect("command present"),
            approx_bytes,
            deadline: abs_deadline,
            reply: reply_tx,
        };
        let rem = abs_deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(ClusterError::Unknown);
        }
        match timeout(rem, tx.send(item)).await {
            Ok(Ok(())) => {
                let rem_wait = abs_deadline.saturating_duration_since(Instant::now());
                return match timeout(rem_wait, reply_rx).await {
                    Ok(Ok(outcome)) => Ok(outcome),
                    Ok(Err(_)) => {
                        if *node.shutdown_tx.borrow() {
                            Err(ClusterError::Halted)
                        } else {
                            Ok(ForwardBatchOutcome::Fallback)
                        }
                    }
                    Err(_) => Err(ClusterError::Unknown),
                };
            }
            Ok(Err(mpsc::error::SendError(returned))) => {
                // Batcher exited on idle concurrently; recreate once and retry.
                cmd_slot = Some(returned.command);
                node.forward_batchers
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&(leader, shard));
            }
            Err(_) => return Err(ClusterError::Unknown),
        }
    }
    Ok(ForwardBatchOutcome::Fallback)
}

fn get_or_spawn_forward_batcher(
    node: &Arc<NodeInner>,
    leader: NodeId,
    shard: usize,
) -> mpsc::Sender<ForwardProposeItem> {
    if let Some(tx) = node
        .forward_batchers
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(leader, shard))
        .filter(|tx| !tx.is_closed())
        .cloned()
    {
        return tx;
    }
    let mut map = node
        .forward_batchers
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(tx) = map.get(&(leader, shard)).filter(|tx| !tx.is_closed()) {
        return tx.clone();
    }
    let (tx, rx) = mpsc::channel(512);
    map.insert((leader, shard), tx.clone());
    let node_ref = Arc::clone(node);
    let sd = node.shutdown_tx.subscribe();
    tokio::spawn(run_forward_batcher(node_ref, leader, shard, rx, sd));
    tx
}

struct PendingForwardReply {
    waiter_key: (NodeId, u64, u64),
    rx: oneshot::Receiver<RpcResult>,
    deadline: Pin<Box<Sleep>>,
    is_single: bool,
    waiters: Vec<oneshot::Sender<ForwardBatchOutcome>>,
}

fn drain_ready_forward_items(
    rx: &mut mpsc::Receiver<ForwardProposeItem>,
    batch: &mut Vec<ForwardProposeItem>,
    batch_bytes: &mut usize,
) -> usize {
    let before = batch.len();
    while batch.len() < MAX_FORWARD_BATCH && *batch_bytes < MAX_FORWARD_BATCH_BYTES {
        match rx.try_recv() {
            Ok(item) => {
                if item.reply.is_closed() {
                    continue;
                }
                *batch_bytes = batch_bytes.saturating_add(item.approx_bytes);
                batch.push(item);
            }
            Err(_) => break,
        }
    }
    batch.len() - before
}

async fn poll_next_forward_reply(
    pending_replies: &mut Vec<PendingForwardReply>,
    node: &NodeInner,
) -> (
    Result<RpcResult, ClusterError>,
    bool,
    Vec<oneshot::Sender<ForwardBatchOutcome>>,
) {
    if pending_replies.is_empty() {
        pending::<()>().await;
        unreachable!("pending() never resolves");
    }
    poll_fn(|cx| {
        for idx in 0..pending_replies.len() {
            if let Poll::Ready(res) = Pin::new(&mut pending_replies[idx].rx).poll(cx) {
                let entry = pending_replies.swap_remove(idx);
                if let Ok(rpc_res) = res {
                    return Poll::Ready((Ok(rpc_res), entry.is_single, entry.waiters));
                }
                node.rpc_waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&entry.waiter_key);
                return Poll::Ready((Err(ClusterError::Unknown), entry.is_single, entry.waiters));
            }
            if pending_replies[idx].deadline.as_mut().poll(cx).is_ready() {
                let entry = pending_replies.swap_remove(idx);
                node.rpc_waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&entry.waiter_key);
                return Poll::Ready((Err(ClusterError::Unknown), entry.is_single, entry.waiters));
            }
        }
        Poll::Pending
    })
    .await
}

fn resolve_forward_batch_rpc(
    res: Result<RpcResult, ClusterError>,
    is_single: bool,
    waiters: Vec<oneshot::Sender<ForwardBatchOutcome>>,
) {
    match res {
        Ok(RpcResult::Outcome(raw)) => match decode_outcome(&raw) {
            Ok(out) if is_single => {
                if let Some(tx) = waiters.into_iter().next() {
                    let _ = tx.send(ForwardBatchOutcome::Outcome(out));
                }
            }
            Ok(Outcome::Batch(outcomes)) if outcomes.len() == waiters.len() => {
                for (tx, out) in waiters.into_iter().zip(outcomes) {
                    let _ = tx.send(ForwardBatchOutcome::Outcome(out));
                }
            }
            Ok(_) => {
                for tx in waiters {
                    let _ = tx.send(ForwardBatchOutcome::Fallback);
                }
            }
            Err(e) => {
                let msg = format!("{e:?}");
                for tx in waiters {
                    let _ = tx.send(ForwardBatchOutcome::Err(ClusterError::Wire(
                        WireError::Decode(msg.clone()),
                    )));
                }
            }
        },
        Ok(RpcResult::NotLeader { leader_hint }) => {
            for tx in waiters {
                let _ = tx.send(ForwardBatchOutcome::NotLeader(leader_hint));
            }
        }
        Ok(RpcResult::Error { code, .. }) if code == "backpressure" => {
            for tx in waiters {
                let _ = tx.send(ForwardBatchOutcome::Err(
                    ClusterError::AdmissionBackpressure,
                ));
            }
        }
        Ok(RpcResult::Error { code, .. }) if code == "overloaded" => {
            for tx in waiters {
                let _ = tx.send(ForwardBatchOutcome::Err(ClusterError::Overloaded));
            }
        }
        Ok(RpcResult::Error { code, message }) if code != "unknown" && code != "not_voter" => {
            for tx in waiters {
                let _ = tx.send(ForwardBatchOutcome::Err(ClusterError::Rejected {
                    code: code.clone(),
                    message: message.clone(),
                }));
            }
        }
        _ => {
            for tx in waiters {
                let _ = tx.send(ForwardBatchOutcome::Fallback);
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "zero-spawn adaptive burst coalescing and event-driven pipelined forwarded-batch RPC dispatch for a single (leader, shard)"
)]
async fn run_forward_batcher(
    node: Arc<NodeInner>,
    leader: NodeId,
    shard: usize,
    mut rx: mpsc::Receiver<ForwardProposeItem>,
    mut shutdown: watch::Receiver<bool>,
) {
    let fallback_in_flight = Arc::new(AtomicUsize::new(0));
    let mut pending_replies: Vec<PendingForwardReply> =
        Vec::with_capacity(MAX_FORWARD_IN_FLIGHT + 1);
    let mut cached_peer: Option<(u64, mpsc::Sender<WireFrame>)> = None;
    let mut last_burst_at: Option<Instant> = None;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let first = if pending_replies.is_empty() {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                res = timeout(FORWARD_BATCHER_IDLE_TIMEOUT, rx.recv()) => match res {
                    Ok(Some(item)) => item,
                    Ok(None) | Err(_) => break,
                },
            }
        } else {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                (res, is_single, waiters) = poll_next_forward_reply(&mut pending_replies, &node) => {
                    resolve_forward_batch_rpc(res, is_single, waiters);
                    continue;
                }
                maybe = rx.recv() => match maybe {
                    Some(item) => item,
                    None => break,
                },
            }
        };
        if first.reply.is_closed() {
            continue;
        }
        let mut batch = Vec::with_capacity(MAX_FORWARD_BATCH);
        let mut batch_bytes = first.approx_bytes;
        batch.push(first);
        let _ = drain_ready_forward_items(&mut rx, &mut batch, &mut batch_bytes);
        let recent_burst = last_burst_at.is_some_and(|t| t.elapsed() < REMOTE_FORWARD_BURST_WINDOW);
        let fast_disk = node.disk_pool.ewma_fsync_us() < FAST_FSYNC_THRESHOLD_US;
        let total_in_flight = pending_replies.len() + fallback_in_flight.load(Ordering::Relaxed);
        if batch.len() < MAX_FORWARD_BATCH && batch_bytes < MAX_FORWARD_BATCH_BYTES {
            if fast_disk {
                if total_in_flight >= MAX_FORWARD_IN_FLIGHT && !pending_replies.is_empty() {
                    // Two forwarded batches are already pipelined on the leader: coalesce
                    // additional arrivals event-driven until a pipelined reply returns or the
                    // batch fills — zero Tokio 1 ms timer-wheel slack.
                    while batch.len() < MAX_FORWARD_BATCH
                        && batch_bytes < MAX_FORWARD_BATCH_BYTES
                        && pending_replies.len() + fallback_in_flight.load(Ordering::Relaxed)
                            >= MAX_FORWARD_IN_FLIGHT
                    {
                        tokio::select! {
                            biased;
                            _ = shutdown.changed() => break,
                            (res, is_single, waiters) = poll_next_forward_reply(&mut pending_replies, &node) => {
                                resolve_forward_batch_rpc(res, is_single, waiters);
                                let _ = drain_ready_forward_items(&mut rx, &mut batch, &mut batch_bytes);
                                break;
                            }
                            maybe = rx.recv() => match maybe {
                                Some(item) => {
                                    if !item.reply.is_closed() {
                                        batch_bytes = batch_bytes.saturating_add(item.approx_bytes);
                                        batch.push(item);
                                    }
                                    let _ = drain_ready_forward_items(&mut rx, &mut batch, &mut batch_bytes);
                                }
                                None => break,
                            }
                        }
                    }
                } else if total_in_flight > 0 || recent_burst {
                    // Sweep sibling tasks awakened on other Tokio workers using bounded yields
                    // (zero kernel timer slack) while arrivals keep flowing.
                    let mut empty_yields = 0_usize;
                    for _ in 0..FORWARD_FAST_DISK_MAX_YIELDS {
                        if batch.len() >= MAX_FORWARD_BATCH
                            || batch_bytes >= MAX_FORWARD_BATCH_BYTES
                        {
                            break;
                        }
                        yield_now().await;
                        let added =
                            drain_ready_forward_items(&mut rx, &mut batch, &mut batch_bytes);
                        if added == 0 {
                            empty_yields += 1;
                            if empty_yields >= 3
                                || (empty_yields >= 2 && total_in_flight == 0 && batch.len() >= 32)
                            {
                                break;
                            }
                        } else {
                            empty_yields = 0;
                        }
                    }
                }
            } else if total_in_flight > 0 || recent_burst {
                let due = Instant::now() + Duration::from_micros(FORWARD_BATCH_COALESCE_US);
                while batch.len() < MAX_FORWARD_BATCH && batch_bytes < MAX_FORWARD_BATCH_BYTES {
                    tokio::select! {
                        biased;
                        _ = shutdown.changed() => break,
                        (res, is_single, waiters) = poll_next_forward_reply(&mut pending_replies, &node), if !pending_replies.is_empty() => {
                            resolve_forward_batch_rpc(res, is_single, waiters);
                        }
                        () = sleep_until(due) => break,
                        maybe = rx.recv() => match maybe {
                            Some(item) => {
                                if !item.reply.is_closed() {
                                    batch_bytes = batch_bytes.saturating_add(item.approx_bytes);
                                    batch.push(item);
                                }
                                let _ = drain_ready_forward_items(&mut rx, &mut batch, &mut batch_bytes);
                            }
                            None => break,
                        }
                    }
                }
            }
        }
        if batch.len() > 1 {
            last_burst_at = Some(Instant::now());
        }
        let now = Instant::now();
        let rpc_deadline = batch
            .iter()
            .map(|item| item.deadline.saturating_duration_since(now))
            .max()
            .unwrap_or(Duration::from_secs(1))
            .clamp(Duration::from_millis(50), Duration::from_secs(5));
        let fwd_ms = u64::try_from(rpc_deadline.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let is_single = batch.len() == 1;
        let mut cmds = Vec::with_capacity(batch.len());
        let mut waiters = Vec::with_capacity(batch.len());
        for item in batch {
            cmds.push(item.command);
            waiters.push(item.reply);
        }
        let encoded = if is_single {
            encode_command(&cmds[0])
        } else {
            encode_command(&Command::Batch(cmds))
        };
        if cached_peer.as_ref().is_none_or(|(_, tx)| tx.is_closed()) {
            cached_peer = node
                .peers
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&leader)
                .filter(|p| !p.is_closed())
                .map(|p| (p.conn_id, p.control_tx.clone()));
        }
        let mut fallback_body = Some(RpcBody::Propose {
            command: encoded,
            deadline_ms: fwd_ms,
        });
        if !is_blocked(&node, leader)
            && let Some((conn_id, peer_tx)) = cached_peer.as_ref()
        {
            let req_id = node.next_rpc_id.fetch_add(1, Ordering::Relaxed);
            let waiter_key = (leader, *conn_id, req_id);
            let (resp_tx, resp_rx) = oneshot::channel();
            node.rpc_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(waiter_key, resp_tx);
            let frame = WireFrame::RpcRequest {
                req_id,
                shard,
                body: fallback_body.take().expect("body present"),
            };
            match peer_tx.try_send(frame) {
                Ok(()) => {
                    pending_replies.push(PendingForwardReply {
                        waiter_key,
                        rx: resp_rx,
                        deadline: Box::pin(sleep_until(Instant::now() + rpc_deadline)),
                        is_single,
                        waiters,
                    });
                    continue;
                }
                Err(mpsc::error::TrySendError::Full(WireFrame::RpcRequest { body, .. })) => {
                    node.rpc_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&waiter_key);
                    fallback_body = Some(body);
                }
                Err(mpsc::error::TrySendError::Closed(WireFrame::RpcRequest { body, .. })) => {
                    node.rpc_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&waiter_key);
                    cached_peer = None;
                    fallback_body = Some(body);
                }
                Err(_) => {
                    node.rpc_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&waiter_key);
                    cached_peer = None;
                }
            }
        }
        let Some(body) = fallback_body else {
            for tx in waiters {
                let _ = tx.send(ForwardBatchOutcome::Fallback);
            }
            continue;
        };
        fallback_in_flight.fetch_add(1, Ordering::Relaxed);
        let guard = AtomicInFlightGuard(Arc::clone(&fallback_in_flight));
        let node_ref = Arc::clone(&node);
        tokio::spawn(async move {
            let _guard = guard;
            let res = send_peer_rpc_inner(&node_ref, leader, shard, body, rpc_deadline).await;
            resolve_forward_batch_rpc(res, is_single, waiters);
        });
    }
    if !pending_replies.is_empty() {
        let mut guard = node
            .rpc_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for entry in pending_replies {
            guard.remove(&entry.waiter_key);
        }
    }
    let mut map = node
        .forward_batchers
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if map
        .get(&(leader, shard))
        .is_some_and(mpsc::Sender::is_closed)
    {
        map.remove(&(leader, shard));
    }
}

async fn send_peer_rpc_inner(
    inner: &Arc<NodeInner>,
    peer: NodeId,
    shard: usize,
    body: RpcBody,
    deadline: Duration,
) -> Result<RpcResult, ClusterError> {
    if is_blocked(inner, peer) {
        return Err(ClusterError::Unknown);
    }
    let req_id = inner.next_rpc_id.fetch_add(1, Ordering::Relaxed);
    let frame = WireFrame::RpcRequest {
        req_id,
        shard,
        body,
    };
    let existing = {
        let guard = inner.peers.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .get(&peer)
            .filter(|p| !p.is_closed())
            .map(|p| (p.conn_id, p.lane_for(&frame).clone()))
    };
    let (conn_id, peer_tx) = if let Some(pair) = existing {
        pair
    } else {
        let addr = inner
            .membership
            .addr_of(peer)
            .ok_or(ClusterError::Unknown)?;
        ensure_peer_connection(inner, peer, addr).await?;
        let guard = inner.peers.read().unwrap_or_else(PoisonError::into_inner);
        let Some(p) = guard.get(&peer) else {
            return Err(ClusterError::Unknown);
        };
        (p.conn_id, p.lane_for(&frame).clone())
    };
    let waiter_key = (peer, conn_id, req_id);
    let (tx, rx) = oneshot::channel();
    inner
        .rpc_waiters
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(waiter_key, tx);
    let mut guard = RpcWaiterGuard {
        inner,
        key: waiter_key,
        armed: true,
    };
    if !timeout(deadline, peer_tx.send(frame))
        .await
        .is_ok_and(|res| res.is_ok())
    {
        return Err(ClusterError::Unknown);
    }
    match timeout(deadline, rx).await {
        Ok(Ok(res)) => {
            guard.armed = false;
            Ok(res)
        }
        Ok(Err(_)) | Err(_) => Err(ClusterError::Unknown),
    }
}

fn rotate_peer_connections_inner(inner: &NodeInner) {
    let evicted: Vec<PeerTx> = {
        let mut guard = inner.peers.write().unwrap_or_else(PoisonError::into_inner);
        let mut out = Vec::with_capacity(guard.len());
        let keys: Vec<NodeId> = guard.keys().copied().collect();
        for peer_id in keys {
            if let Some(tx) = guard.remove(&peer_id) {
                out.push(tx);
            }
        }
        out
    };
    for tx in evicted {
        let _ = tx.evict_tx.send(true);
    }
}

async fn install_opaque_snapshot_from_peer_inner(
    inner: &Arc<NodeInner>,
    peer: NodeId,
    shard: usize,
    chunk_bytes: u32,
    deadline: Duration,
) -> Result<u64, ClusterError> {
    let Some(engine) = inner
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    else {
        return Err(ClusterError::Rejected {
            code: "no_opaque_engine".into(),
            message: "node has no OpaqueStateEngine attached".into(),
        });
    };
    let started = Instant::now();
    let max_bytes = chunk_bytes.clamp(4 * 1024, 512 * 1024);
    let mut snapshot_id = 0_u64;
    let mut offset = 0_u64;
    loop {
        let rem = deadline.saturating_sub(started.elapsed());
        if rem.is_zero() {
            return Err(ClusterError::Unknown);
        }
        let res = send_peer_rpc_inner(
            inner,
            peer,
            shard,
            RpcBody::FetchSnapshotChunk {
                snapshot_id,
                offset,
                max_bytes,
            },
            rem,
        )
        .await?;
        let chunk = match res {
            RpcResult::SnapshotChunk {
                snapshot_id,
                base_slot,
                offset,
                total_bytes,
                data,
                is_last,
            } => OpaqueSnapshotChunk {
                snapshot_id,
                base_slot,
                offset,
                total_bytes,
                data,
                is_last,
            },
            RpcResult::Error { code, message } => {
                return Err(ClusterError::Rejected { code, message });
            }
            _ => return Err(ClusterError::Unknown),
        };
        snapshot_id = chunk.snapshot_id;
        offset = chunk.offset.saturating_add(chunk.data.len() as u64);
        let is_last = chunk.is_last;
        let base_slot = chunk.base_slot;
        engine
            .install_snapshot_chunk(shard, &chunk)
            .map_err(|message| ClusterError::Rejected {
                code: "snapshot_install_failed".into(),
                message,
            })?;
        if is_last {
            return Ok(base_slot);
        }
    }
}

fn apply_opaque_command(
    engine: &dyn OpaqueStateEngine,
    shard: usize,
    slot: u64,
    command: &Command,
) -> Result<Vec<Option<Vec<u8>>>, OpaqueApplyError> {
    match command {
        Command::OpaqueLog { namespace, payload } => {
            let mut replies =
                engine.apply_batch(shard, slot, &[(*namespace, payload.as_slice())])?;
            Ok(vec![replies.pop()])
        }
        Command::Batch(cmds) => {
            let mut opaque_indices = Vec::new();
            let mut batch_entries: Vec<(u64, &[u8])> = Vec::new();
            for (idx, sub) in cmds.iter().enumerate() {
                if let Command::OpaqueLog { namespace, payload } = sub {
                    opaque_indices.push(idx);
                    batch_entries.push((*namespace, payload.as_slice()));
                }
            }
            if batch_entries.is_empty() {
                let _ = engine.apply_batch(shard, slot, &[])?;
                return Ok(Vec::new());
            }
            let replies = engine.apply_batch(shard, slot, &batch_entries)?;
            let mut out = vec![None; cmds.len()];
            for (idx, reply) in opaque_indices.into_iter().zip(replies) {
                if idx < out.len() {
                    out[idx] = Some(reply);
                }
            }
            Ok(out)
        }
        _ => {
            // Advance `applied_slot` even on non-opaque consensus commands (Barrier,
            // ReconfigureJoint, Chat) so slot contiguity and ReadIndex fences stay exact.
            let _ = engine.apply_batch(shard, slot, &[])?;
            Ok(Vec::new())
        }
    }
}

type OpaqueSlotsBatchOutcome = Vec<Vec<Option<Vec<u8>>>>;

fn apply_opaque_slots_batch(
    engine: &dyn OpaqueStateEngine,
    shard: usize,
    slots: Vec<(u64, Command)>,
) -> Result<OpaqueSlotsBatchOutcome, OpaqueApplyError> {
    let mut per_slot_meta: Vec<(usize, Vec<usize>)> = Vec::with_capacity(slots.len());
    let mut per_slot_entries: Vec<OpaqueSlotBatch> = Vec::with_capacity(slots.len());
    for (slot, command) in slots {
        match command {
            Command::OpaqueLog { namespace, payload } => {
                per_slot_meta.push((1, vec![0]));
                per_slot_entries.push((slot, vec![(namespace, payload)]));
            }
            Command::Batch(cmds) => {
                let total_len = cmds.len();
                let mut opaque_indices = Vec::new();
                let mut batch_entries = Vec::new();
                for (idx, sub) in cmds.into_iter().enumerate() {
                    if let Command::OpaqueLog { namespace, payload } = sub {
                        opaque_indices.push(idx);
                        batch_entries.push((namespace, payload));
                    }
                }
                per_slot_meta.push((total_len, opaque_indices));
                per_slot_entries.push((slot, batch_entries));
            }
            _ => {
                per_slot_meta.push((0, Vec::new()));
                per_slot_entries.push((slot, Vec::new()));
            }
        }
    }
    let raw_replies = engine.apply_slots_batch(shard, &per_slot_entries)?;
    let mut outcomes = Vec::with_capacity(per_slot_meta.len());
    for ((total_len, opaque_indices), replies) in per_slot_meta.into_iter().zip(raw_replies) {
        if opaque_indices.is_empty() {
            outcomes.push(Vec::new());
        } else {
            let mut out = vec![None; total_len];
            for (idx, reply) in opaque_indices.into_iter().zip(replies) {
                if idx < out.len() {
                    out[idx] = Some(reply);
                }
            }
            outcomes.push(out);
        }
    }
    Ok(outcomes)
}

#[expect(
    clippy::too_many_lines,
    reason = "async batched opaque applier drains consecutive slots, applies in one redb txn, and serializes checkpoints and snapshot catch-up"
)]
async fn run_shard_opaque_applier(
    node: Arc<NodeInner>,
    shard: usize,
    mut rx: mpsc::Receiver<ApplierItem>,
    applied_slot_tx: watch::Sender<u64>,
    applier_event_tx: mpsc::UnboundedSender<ApplierEvent>,
    applier_in_flight: Arc<AtomicUsize>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut pending_non_slot: Option<ApplierItem> = None;
    let mut paused_for_sync = false;
    let mut paused_waiters: BTreeMap<u64, (Outcome, ActiveProposal)> = BTreeMap::new();

    loop {
        let first = if let Some(item) = pending_non_slot.take() {
            item
        } else {
            tokio::select! {
                biased;
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
                item = rx.recv() => match item {
                    Some(item) => item,
                    None => break,
                },
            }
        };

        match first {
            ApplierItem::Slot(slot_item) => {
                let mut batch = Vec::with_capacity(OPAQUE_APPLIER_MAX_BATCH_SLOTS);
                batch.push(slot_item);
                while batch.len() < OPAQUE_APPLIER_MAX_BATCH_SLOTS {
                    match rx.try_recv() {
                        Ok(ApplierItem::Slot(next)) => batch.push(next),
                        Ok(other) => {
                            pending_non_slot = Some(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let batch_len = batch.len();
                if paused_for_sync {
                    for item in batch {
                        if let Some(active) = item.active {
                            paused_waiters.insert(item.slot, (item.outcome, active));
                        }
                    }
                    applier_in_flight.fetch_sub(batch_len, Ordering::Relaxed);
                    continue;
                }
                let engine_opt = node
                    .opaque_engine
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                let Some(engine) = engine_opt else {
                    for item in batch {
                        if let Some(active) = item.active {
                            active.resolve(item.slot, item.outcome, Vec::new());
                        }
                    }
                    applier_in_flight.fetch_sub(batch_len, Ordering::Relaxed);
                    continue;
                };
                let mut slot_cmds: Vec<(u64, Command)> = Vec::with_capacity(batch_len);
                let mut meta: Vec<(u64, Outcome, Option<ActiveProposal>)> =
                    Vec::with_capacity(batch_len);
                for item in batch {
                    slot_cmds.push((item.slot, item.command));
                    meta.push((item.slot, item.outcome, item.active));
                }
                let last_slot = slot_cmds.last().map_or(0, |(s, _)| *s);
                let fast_disk = node.disk_pool.ewma_fsync_us() < FAST_FSYNC_THRESHOLD_US;
                let shard_count = node
                    .shards
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .len();
                // Inline non-blocking `redb` applies only on single-shard / tiny-shard (<= 4)
                // fast-fdatasync hosts to eliminate `spawn_blocking` handoff jitter, while
                // offloading multi-shard sets (>= 8 shards) and slow-disk hosts so 48-192
                // concurrent `redb::commit()` calls never starve Tokio async consensus loops
                // or shatter `MultiShardBatchBarrier` lockstep.
                let apply_res = if (node.group_wal.is_none() || (fast_disk && shard_count <= 4))
                    && engine.apply_is_nonblocking(shard, last_slot)
                {
                    Ok(apply_opaque_slots_batch(engine.as_ref(), shard, slot_cmds))
                } else {
                    spawn_blocking(move || {
                        apply_opaque_slots_batch(engine.as_ref(), shard, slot_cmds)
                    })
                    .await
                };
                applier_in_flight.fetch_sub(batch_len, Ordering::Relaxed);

                match apply_res {
                    Ok(Ok(per_slot_replies)) => {
                        let _ = applied_slot_tx.send_replace(last_slot);
                        for ((slot, outcome, active), replies) in
                            meta.into_iter().zip(per_slot_replies)
                        {
                            if let Some(active) = active {
                                active.resolve(slot, outcome, replies);
                            }
                        }
                    }
                    Ok(Err(OpaqueApplyError::SlotGap { expected, got })) => {
                        for (slot, outcome, active) in meta {
                            if let Some(active) = active {
                                paused_waiters.insert(slot, (outcome, active));
                            }
                        }
                        paused_for_sync = true;
                        let _ = applier_event_tx.send(ApplierEvent::SlotGap { expected, got });
                    }
                    Ok(Err(OpaqueApplyError::Storage(msg))) => {
                        for (_, _, active) in meta {
                            if let Some(active) = active {
                                active.fail(|| ClusterError::Halted);
                            }
                        }
                        for (_, (_, active)) in mem::take(&mut paused_waiters) {
                            active.fail(|| ClusterError::Halted);
                        }
                        let _ = applier_event_tx.send(ApplierEvent::Halted(msg));
                        return;
                    }
                    Err(err) => {
                        for (_, _, active) in meta {
                            if let Some(active) = active {
                                active.fail(|| ClusterError::Halted);
                            }
                        }
                        for (_, (_, active)) in mem::take(&mut paused_waiters) {
                            active.fail(|| ClusterError::Halted);
                        }
                        let _ = applier_event_tx.send(ApplierEvent::Halted(format!(
                            "opaque applier blocking task panicked: {err}"
                        )));
                        return;
                    }
                }
            }
            ApplierItem::Checkpoint {
                requested_target,
                auto_compact,
                reply,
            } => {
                let engine_opt = node
                    .opaque_engine
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                let Some(engine) = engine_opt else {
                    let _ = applier_event_tx.send(ApplierEvent::CompactReady {
                        target: requested_target,
                        auto_compact,
                        reply,
                    });
                    continue;
                };
                match spawn_blocking(move || engine.checkpoint(shard)).await {
                    Ok(Ok(cp_slot)) => {
                        let _ = applied_slot_tx.send_if_modified(|cur| {
                            if cp_slot > *cur {
                                *cur = cp_slot;
                                true
                            } else {
                                false
                            }
                        });
                        let _ = applier_event_tx.send(ApplierEvent::CompactReady {
                            target: requested_target.min(cp_slot),
                            auto_compact,
                            reply,
                        });
                    }
                    Ok(Err(message)) => {
                        let _ = applier_event_tx.send(ApplierEvent::CompactFailed {
                            auto_compact,
                            message,
                            reply,
                        });
                    }
                    Err(err) => {
                        let _ = applier_event_tx.send(ApplierEvent::CompactFailed {
                            auto_compact,
                            message: format!("checkpoint task failed: {err}"),
                            reply,
                        });
                    }
                }
            }
            ApplierItem::SnapshotSynced {
                installed_slot,
                tail_slots,
                waiters,
            } => {
                paused_for_sync = false;
                paused_waiters.extend(waiters);
                let engine_opt = node
                    .opaque_engine
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                let Some(engine) = engine_opt else {
                    for (slot, (outcome, active)) in mem::take(&mut paused_waiters) {
                        active.resolve(slot, outcome, Vec::new());
                    }
                    continue;
                };
                let res = spawn_blocking(
                    move || -> Result<(u64, Vec<u64>, OpaqueSlotsBatchOutcome), OpaqueApplyError> {
                        let cur = engine.applied_slot(shard).max(installed_slot);
                        let remaining: Vec<(u64, Command)> = tail_slots
                            .into_iter()
                            .filter(|(slot, _)| *slot > cur)
                            .collect();
                        if remaining.is_empty() {
                            return Ok((cur, Vec::new(), Vec::new()));
                        }
                        let applied_slots: Vec<u64> =
                            remaining.iter().map(|(s, _)| *s).collect();
                        let final_slot = applied_slots.last().copied().unwrap_or(cur);
                        let per_slot_replies =
                            apply_opaque_slots_batch(engine.as_ref(), shard, remaining)?;
                        Ok((final_slot, applied_slots, per_slot_replies))
                    },
                )
                .await;
                match res {
                    Ok(Ok((cur_applied, applied_slots, per_slot_replies))) => {
                        let _ = applied_slot_tx.send_replace(cur_applied);
                        for (slot, replies) in applied_slots.into_iter().zip(per_slot_replies) {
                            if let Some((outcome, active)) = paused_waiters.remove(&slot) {
                                active.resolve(slot, outcome, replies);
                            }
                        }
                        // Any waiter whose slot was already baked into the installed MVCC snapshot
                        // cannot recover its transient reply bytes; fail honestly with `Unknown`
                        // instead of returning empty `Vec::new()` corruption bytes!
                        let stale_slots: Vec<u64> = paused_waiters
                            .keys()
                            .copied()
                            .filter(|&s| s <= cur_applied)
                            .collect();
                        for s in stale_slots {
                            if let Some((_, active)) = paused_waiters.remove(&s) {
                                active.fail(|| ClusterError::Unknown);
                            }
                        }
                    }
                    Ok(Err(OpaqueApplyError::SlotGap { expected, got })) => {
                        paused_for_sync = true;
                        let _ = applier_event_tx.send(ApplierEvent::SlotGap { expected, got });
                    }
                    Ok(Err(OpaqueApplyError::Storage(msg))) => {
                        for (_, (_, active)) in mem::take(&mut paused_waiters) {
                            active.fail(|| ClusterError::Halted);
                        }
                        let _ = applier_event_tx.send(ApplierEvent::Halted(msg));
                        return;
                    }
                    Err(err) => {
                        for (_, (_, active)) in mem::take(&mut paused_waiters) {
                            active.fail(|| ClusterError::Halted);
                        }
                        let _ = applier_event_tx.send(ApplierEvent::Halted(format!(
                            "snapshot tail replay panicked: {err}"
                        )));
                        return;
                    }
                }
            }
        }
    }

    for (_, (_, active)) in mem::take(&mut paused_waiters) {
        active.fail(|| ClusterError::Halted);
    }

    // Flush a final durable checkpoint on graceful shutdown so restart replay is minimal.
    let final_engine = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(engine) = final_engine {
        let _ = spawn_blocking(move || engine.checkpoint(shard)).await;
    }
}

fn flush_deferred_opaque_reads(
    engine: &dyn OpaqueStateEngine,
    shard: usize,
    driver: &mut ShardDriverState,
) {
    if driver.deferred_opaque_reads.is_empty() {
        return;
    }
    let applied = engine.applied_slot(shard);
    let pending = mem::take(&mut driver.deferred_opaque_reads);
    for item in pending {
        if item.reply.is_closed() {
            continue;
        }
        if applied < item.at_slot {
            driver.deferred_opaque_reads.push(item);
            continue;
        }
        match engine.query(shard, item.at_slot, &item.request) {
            Ok(bytes) => {
                let _ = item.reply.send(Ok(bytes));
            }
            Err(OpaqueQueryError::Behind { .. }) => {
                driver.deferred_opaque_reads.push(item);
            }
            Err(OpaqueQueryError::Storage(message)) => {
                let _ = item.reply.send(Err(ClusterError::Rejected {
                    code: "opaque_query_error".into(),
                    message,
                }));
            }
        }
    }
}

fn trigger_opaque_snapshot_sync(
    node: &Arc<NodeInner>,
    shard: usize,
    preferred_peer: Option<NodeId>,
    target_slot: u64,
    driver: &mut ShardDriverState,
) {
    driver.opaque_sync_target = driver.opaque_sync_target.max(target_slot);
    if driver.opaque_sync_in_flight {
        return;
    }
    driver.opaque_sync_in_flight = true;
    let node_ref = Arc::clone(node);
    let handle = tokio::spawn(async move {
        let mut candidates = Vec::new();
        if let Some(p) = preferred_peer
            && p != node_ref.worker.node
        {
            candidates.push(p);
        }
        for v in node_ref.membership.voters_for_shard(shard) {
            if v != node_ref.worker.node && !candidates.contains(&v) {
                candidates.push(v);
            }
        }
        let mut installed = None;
        for peer in candidates {
            if *node_ref.shutdown_tx.borrow() {
                return;
            }
            if is_blocked(&node_ref, peer) {
                continue;
            }
            match install_opaque_snapshot_from_peer_inner(
                &node_ref,
                peer,
                shard,
                256 * 1024,
                Duration::from_secs(10),
            )
            .await
            {
                Ok(base_slot) if base_slot >= target_slot => {
                    installed = Some(base_slot);
                    break;
                }
                Ok(base_slot) => {
                    installed = Some(base_slot);
                }
                Err(err) => {
                    debug!(
                        shard,
                        peer,
                        error = %err,
                        "opaque snapshot sync attempt from peer failed"
                    );
                }
            }
        }
        let Some(tx) = node_ref.shard_tx(shard) else {
            return;
        };
        if let Some(installed_slot) = installed {
            let _ = tx
                .send(ShardInput::OpaqueSnapshotSynced { installed_slot })
                .await;
        } else {
            sleep(Duration::from_millis(120)).await;
            if !*node_ref.shutdown_tx.borrow() {
                let _ = tx.send(ShardInput::OpaqueSnapshotSyncFailed).await;
            }
        }
    });
    node.track_opaque_bg_task(handle);
}

enum ActiveProposal {
    Single(PendingProposal),
    Batch(Vec<PendingProposal>),
}

impl ActiveProposal {
    fn is_cancelled(&self) -> bool {
        match self {
            Self::Single(p) => p.reply.as_ref().is_some_and(ProposalReply::is_closed),
            Self::Batch(items) => items
                .iter()
                .all(|p| p.reply.as_ref().is_some_and(ProposalReply::is_closed)),
        }
    }

    fn into_pending(self) -> Vec<PendingProposal> {
        match self {
            Self::Single(p) => vec![p],
            Self::Batch(items) => items,
        }
    }

    fn resolve(self, slot: u64, outcome: Outcome, mut opaque_replies: Vec<Option<Vec<u8>>>) {
        match self {
            Self::Single(p) => {
                if let Some(reply) = p.reply {
                    let opaque = opaque_replies.pop().flatten();
                    reply.resolve(slot, outcome, opaque);
                }
            }
            Self::Batch(items) => match outcome {
                Outcome::Batch(outcomes) => {
                    let mut out_iter = outcomes.into_iter();
                    let mut op_iter = opaque_replies.into_iter();
                    for pending in items {
                        if is_pure_admit_batch(&pending.command) {
                            let count = command_op_count(&pending.command);
                            let sub_outcomes: Vec<Outcome> =
                                out_iter.by_ref().take(count).collect();
                            for _ in 0..count {
                                let _ = op_iter.next();
                            }
                            if let Some(reply) = pending.reply {
                                reply.resolve(slot, Outcome::Batch(sub_outcomes), None);
                            }
                        } else if let Some(out) = out_iter.next() {
                            let opaque = op_iter.next().flatten();
                            if let Some(reply) = pending.reply {
                                reply.resolve(slot, out, opaque);
                            }
                        }
                    }
                }
                other => {
                    let mut op_iter = opaque_replies.into_iter();
                    for pending in items {
                        let count = command_op_count(&pending.command);
                        let opaque = if count == 1 {
                            op_iter.next().flatten()
                        } else {
                            for _ in 0..count {
                                let _ = op_iter.next();
                            }
                            None
                        };
                        if let Some(reply) = pending.reply {
                            reply.resolve(slot, other.clone(), opaque);
                        }
                    }
                }
            },
        }
    }

    /// Resolve all non-opaque (`ProposalReply::Outcome`) replies immediately once `replica.machine()`
    /// has applied the slot, returning `Some(remaining)` only if one or more `ProposalReply::Opaque`
    /// replies still need materialized reply bytes from the async `OpaqueStateEngine` applier.
    fn resolve_non_opaque_now(self, slot: u64, outcome: &Outcome) -> Option<Self> {
        match self {
            Self::Single(p) => {
                if p.reply.as_ref().is_some_and(ProposalReply::is_opaque) {
                    Some(Self::Single(p))
                } else {
                    if let Some(reply) = p.reply {
                        reply.resolve(slot, outcome.clone(), None);
                    }
                    None
                }
            }
            Self::Batch(mut items) => {
                let mut any_opaque = false;
                match outcome {
                    Outcome::Batch(outcomes) => {
                        let mut offset = 0_usize;
                        for pending in &mut items {
                            if is_pure_admit_batch(&pending.command) {
                                let count = command_op_count(&pending.command);
                                let end = offset.saturating_add(count).min(outcomes.len());
                                if let Some(reply) = pending.reply.take() {
                                    reply.resolve(
                                        slot,
                                        Outcome::Batch(outcomes[offset..end].to_vec()),
                                        None,
                                    );
                                }
                                offset = end;
                            } else {
                                if let Some(out) = outcomes.get(offset) {
                                    if pending.reply.as_ref().is_some_and(ProposalReply::is_opaque)
                                    {
                                        any_opaque = true;
                                    } else if let Some(reply) = pending.reply.take() {
                                        reply.resolve(slot, out.clone(), None);
                                    }
                                }
                                offset = offset.saturating_add(1);
                            }
                        }
                    }
                    other => {
                        for pending in &mut items {
                            if pending.reply.as_ref().is_some_and(ProposalReply::is_opaque) {
                                any_opaque = true;
                            } else if let Some(reply) = pending.reply.take() {
                                reply.resolve(slot, other.clone(), None);
                            }
                        }
                    }
                }
                if any_opaque {
                    Some(Self::Batch(items))
                } else {
                    None
                }
            }
        }
    }

    fn fail(self, make_err: impl Fn() -> ClusterError) {
        match self {
            Self::Single(p) => {
                if let Some(reply) = p.reply {
                    reply.send_err(make_err());
                }
            }
            Self::Batch(items) => {
                for pending in items {
                    if let Some(reply) = pending.reply {
                        reply.send_err(make_err());
                    }
                }
            }
        }
    }
}

fn pop_next_live_proposal(
    control_queue: &mut VecDeque<PendingProposal>,
    admit_queue: &mut VecDeque<PendingProposal>,
    admit_queue_ops: &mut usize,
    pending_bytes: &mut usize,
) -> Option<PendingProposal> {
    loop {
        let (next, from_admit) = if let Some(item) = control_queue.pop_front() {
            (item, false)
        } else {
            let item = admit_queue.pop_front()?;
            (item, true)
        };
        if from_admit {
            *admit_queue_ops = admit_queue_ops.saturating_sub(command_op_count(&next.command));
        }
        *pending_bytes = pending_bytes.saturating_sub(next.approx_bytes);
        if !next.reply.as_ref().is_some_and(ProposalReply::is_closed) {
            return Some(next);
        }
    }
}

fn pop_next_batchable(
    queue: &mut VecDeque<PendingProposal>,
    mut admit_queue_ops: Option<&mut usize>,
    pending_bytes: &mut usize,
    remaining_slots: usize,
) -> Option<PendingProposal> {
    while let Some(front) = queue.front() {
        if front.reply.as_ref().is_some_and(ProposalReply::is_closed) {
            if let Some(dropped) = queue.pop_front() {
                if let Some(ops) = admit_queue_ops.as_deref_mut() {
                    *ops = ops.saturating_sub(command_op_count(&dropped.command));
                }
                *pending_bytes = pending_bytes.saturating_sub(dropped.approx_bytes);
            }
            continue;
        }
        let batchable = front.command.is_batchable() || is_pure_admit_batch(&front.command);
        let ops = command_op_count(&front.command);
        if batchable && ops <= remaining_slots {
            let item = queue.pop_front()?;
            if let Some(ops_ctr) = admit_queue_ops {
                *ops_ctr = ops_ctr.saturating_sub(ops);
            }
            *pending_bytes = pending_bytes.saturating_sub(item.approx_bytes);
            return Some(item);
        }
        return None;
    }
    None
}

/// Dequeue either one standalone command or a group-committed [`Command::Batch`] of up to
/// [`MAX_GROUP_COMMIT_BATCH`] queued batchable commands (preserving control priority and
/// flattening forwarded pure-admit batches cleanly).
fn pop_next_active_proposal(
    control_queue: &mut VecDeque<PendingProposal>,
    admit_queue: &mut VecDeque<PendingProposal>,
    admit_queue_ops: &mut usize,
    pending_bytes: &mut usize,
) -> Option<(ActiveProposal, Command)> {
    let first = pop_next_live_proposal(control_queue, admit_queue, admit_queue_ops, pending_bytes)?;
    let first_batchable = first.command.is_batchable() || is_pure_admit_batch(&first.command);
    if !first_batchable {
        let cmd = first.command.clone();
        return Some((ActiveProposal::Single(first), cmd));
    }
    let mut total_ops = command_op_count(&first.command);
    let mut batch = Vec::new();
    batch.push(first);
    while total_ops < MAX_GROUP_COMMIT_BATCH {
        let rem = MAX_GROUP_COMMIT_BATCH - total_ops;
        if let Some(next) = pop_next_batchable(control_queue, None, pending_bytes, rem) {
            total_ops += command_op_count(&next.command);
            batch.push(next);
        } else if let Some(next) =
            pop_next_batchable(admit_queue, Some(admit_queue_ops), pending_bytes, rem)
        {
            total_ops += command_op_count(&next.command);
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
        let mut cmds = Vec::with_capacity(total_ops);
        for pending in &batch {
            if let Command::Batch(sub) = &pending.command {
                cmds.extend(sub.iter().cloned());
            } else {
                cmds.push(pending.command.clone());
            }
        }
        Some((ActiveProposal::Batch(batch), Command::Batch(cmds)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ShardTimerKind {
    Replica(TimerId),
    RetryActive,
    FlushBatch,
    LeaseTick,
}

#[derive(Default)]
struct ShardTimerQueue {
    heap: BinaryHeap<Reverse<(Instant, u64, ShardTimerKind)>>,
    next_seq: u64,
    retry_scheduled: bool,
    batch_flush_deadline: Option<Instant>,
    lease_tick_scheduled: bool,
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

    fn schedule_batch_flush_at(&mut self, due: Instant) {
        if self.batch_flush_deadline.is_some_and(|prev| prev <= due) {
            return;
        }
        self.batch_flush_deadline = Some(due);
        self.next_seq = self.next_seq.saturating_add(1);
        self.heap
            .push(Reverse((due, self.next_seq, ShardTimerKind::FlushBatch)));
    }

    fn schedule_lease_tick(&mut self, delay: Duration) {
        if self.lease_tick_scheduled {
            return;
        }
        self.lease_tick_scheduled = true;
        let due = Instant::now() + delay;
        self.next_seq = self.next_seq.saturating_add(1);
        self.heap
            .push(Reverse((due, self.next_seq, ShardTimerKind::LeaseTick)));
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.heap.peek().map(|Reverse((at, _, _))| *at)
    }

    fn pop_due(&mut self, now: Instant) -> Option<ShardTimerKind> {
        let Reverse((due, _, _)) = *self.heap.peek()?;
        if due <= now {
            let Reverse((_, _, kind)) = self.heap.pop()?;
            match kind {
                ShardTimerKind::RetryActive => self.retry_scheduled = false,
                ShardTimerKind::FlushBatch => {
                    if self.batch_flush_deadline.is_some_and(|d| d <= now) {
                        self.batch_flush_deadline = None;
                    }
                }
                ShardTimerKind::LeaseTick => self.lease_tick_scheduled = false,
                ShardTimerKind::Replica(_) => {}
            }
            Some(kind)
        } else {
            None
        }
    }
}

struct DeferredOpaqueRead {
    at_slot: u64,
    request: Vec<u8>,
    reply: oneshot::Sender<Result<Vec<u8>, ClusterError>>,
}

#[derive(Default)]
struct AutoCompactTracker {
    target: u64,
    pending: bool,
}

#[derive(Clone, Copy)]
struct BatchBarrierTicket {
    epoch: u64,
    settled: bool,
}

struct ShardDriverState {
    control_queue: VecDeque<PendingProposal>,
    admit_queue: VecDeque<PendingProposal>,
    admit_queue_ops: usize,
    pending_bytes: usize,
    in_flight: BTreeMap<ProposalId, ActiveProposal>,
    read_waiters: BTreeMap<ReadId, PendingReadWaiter>,
    deferred_opaque_reads: Vec<DeferredOpaqueRead>,
    opaque_sync_waiters: BTreeMap<u64, (Outcome, ActiveProposal)>,
    opaque_sync_in_flight: bool,
    opaque_sync_target: u64,
    opaque_halted: bool,
    next_read_seq: u64,
    compact_waiters: Vec<PendingCompact>,
    timers: ShardTimerQueue,
    auto_compact: AutoCompactTracker,
    recent_batch_size: usize,
    last_batch_at: Instant,
    last_remote_propose_at: Option<Instant>,
    pending_force_flush: bool,
    batch_barrier: Option<BatchBarrierTicket>,
    applier_tx: Option<mpsc::Sender<ApplierItem>>,
    applier_overflow: VecDeque<ApplierItem>,
    applier_in_flight: Arc<AtomicUsize>,
    applied_slot_rx: Option<watch::Receiver<u64>>,
    last_replica_hint: Option<NodeId>,
}

impl ShardDriverState {
    fn new(
        applier_tx: Option<mpsc::Sender<ApplierItem>>,
        applier_in_flight: Arc<AtomicUsize>,
        applied_slot_rx: Option<watch::Receiver<u64>>,
    ) -> Self {
        Self {
            control_queue: VecDeque::new(),
            admit_queue: VecDeque::new(),
            admit_queue_ops: 0,
            pending_bytes: 0,
            in_flight: BTreeMap::new(),
            read_waiters: BTreeMap::new(),
            deferred_opaque_reads: Vec::new(),
            opaque_sync_waiters: BTreeMap::new(),
            opaque_sync_in_flight: false,
            opaque_sync_target: 0,
            opaque_halted: false,
            next_read_seq: 0,
            compact_waiters: Vec::new(),
            timers: ShardTimerQueue::default(),
            auto_compact: AutoCompactTracker::default(),
            recent_batch_size: 1,
            last_batch_at: Instant::now(),
            last_remote_propose_at: None,
            pending_force_flush: false,
            batch_barrier: None,
            applier_tx,
            applier_overflow: VecDeque::new(),
            applier_in_flight,
            applied_slot_rx,
            last_replica_hint: None,
        }
    }

    fn sync_leader_hint(&mut self, node: &NodeInner, shard: usize, replica: &Replica) {
        let hint = replica.leader_hint();
        if replica.is_steady_leader() || hint != self.last_replica_hint {
            self.last_replica_hint = hint;
            set_known_leader(node, shard, hint);
        }
    }

    fn enqueue_applier(&mut self, item: ApplierItem) {
        if matches!(item, ApplierItem::Slot(_)) {
            self.applier_in_flight.fetch_add(1, Ordering::Relaxed);
        }
        if !self.applier_overflow.is_empty() {
            self.applier_overflow.push_back(item);
            return;
        }
        if let Some(ref tx) = self.applier_tx {
            match tx.try_send(item) {
                Err(mpsc::error::TrySendError::Full(item)) => {
                    self.applier_overflow.push_back(item);
                }
                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        }
    }

    fn drain_applier_overflow(&mut self) {
        let Some(ref tx) = self.applier_tx else {
            self.applier_overflow.clear();
            return;
        };
        while let Some(front) = self.applier_overflow.pop_front() {
            match tx.try_send(front) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(item)) => {
                    self.applier_overflow.push_front(item);
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.applier_overflow.clear();
                    break;
                }
            }
        }
    }

    fn next_is_reconfig(&self) -> bool {
        self.control_queue
            .front()
            .or_else(|| self.admit_queue.front())
            .is_some_and(|p| p.command.is_reconfiguration())
    }

    fn has_queued_proposals(&self) -> bool {
        !self.control_queue.is_empty() || !self.admit_queue.is_empty()
    }

    fn requeue_front(&mut self, active: ActiveProposal) {
        for item in active.into_pending().into_iter().rev() {
            if item.reply.as_ref().is_some_and(ProposalReply::is_closed) {
                continue;
            }
            self.pending_bytes = self.pending_bytes.saturating_add(item.approx_bytes);
            if matches!(
                item.command,
                Command::Admit { .. } | Command::OpaqueLog { .. }
            ) || is_pure_admit_batch(&item.command)
            {
                self.admit_queue_ops = self
                    .admit_queue_ops
                    .saturating_add(command_op_count(&item.command));
                self.admit_queue.push_front(item);
            } else {
                self.control_queue.push_front(item);
            }
        }
    }

    fn resolve_compactions(&mut self, base_slot: u64) {
        if self.auto_compact.target > 0 && base_slot >= self.auto_compact.target {
            self.auto_compact.target = 0;
            self.auto_compact.pending = false;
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
        for (_, active) in mem::take(&mut self.in_flight) {
            active.fail(|| ClusterError::NotVoter(shard));
        }
        for (_, (_, active)) in mem::take(&mut self.opaque_sync_waiters) {
            active.fail(|| ClusterError::NotVoter(shard));
        }
        for (_, waiter) in mem::take(&mut self.read_waiters) {
            waiter.send_err(ClusterError::NotVoter(shard));
        }
        for pending in self
            .control_queue
            .drain(..)
            .chain(self.admit_queue.drain(..))
        {
            if let Some(reply) = pending.reply {
                reply.send_err(ClusterError::NotVoter(shard));
            }
        }
        self.admit_queue_ops = 0;
        self.pending_bytes = 0;
    }

    fn halt_all(&mut self) {
        for (_, active) in mem::take(&mut self.in_flight) {
            active.fail(|| ClusterError::Halted);
        }
        for (_, (_, active)) in mem::take(&mut self.opaque_sync_waiters) {
            active.fail(|| ClusterError::Halted);
        }
        for (_, waiter) in mem::take(&mut self.read_waiters) {
            waiter.send_err(ClusterError::Halted);
        }
        for deferred in self.deferred_opaque_reads.drain(..) {
            let _ = deferred.reply.send(Err(ClusterError::Halted));
        }
        for pending in self
            .control_queue
            .drain(..)
            .chain(self.admit_queue.drain(..))
        {
            if let Some(reply) = pending.reply {
                reply.send_err(ClusterError::Halted);
            }
        }
        self.admit_queue_ops = 0;
        self.pending_bytes = 0;
        for waiter in self.compact_waiters.drain(..) {
            let _ = waiter.reply.send(Err(ClusterError::Halted));
        }
        for overflow in self.applier_overflow.drain(..) {
            match overflow {
                ApplierItem::Slot(item) => {
                    if let Some(active) = item.active {
                        active.fail(|| ClusterError::Halted);
                    }
                }
                ApplierItem::Checkpoint {
                    reply: Some(reply), ..
                } => {
                    let _ = reply.send(Err(ClusterError::Halted));
                }
                ApplierItem::SnapshotSynced { waiters, .. } => {
                    for (_, (_, active)) in waiters {
                        active.fail(|| ClusterError::Halted);
                    }
                }
                ApplierItem::Checkpoint { reply: None, .. } => {}
            }
        }
    }
}

fn enqueue_shard_proposal(
    node: &NodeInner,
    shard: usize,
    command: Command,
    reply: ProposalReply,
    replica: &Replica,
    driver: &mut ShardDriverState,
) {
    if !replica.can_vote() {
        reply.send_err(ClusterError::NotVoter(shard));
        return;
    }
    let approx_bytes = command_approx_bytes(&command);
    let op_count = command_op_count(&command);
    let is_data_write = matches!(command, Command::Admit { .. } | Command::OpaqueLog { .. })
        || is_pure_admit_batch(&command);
    if is_data_write {
        if matches!(command, Command::OpaqueLog { .. })
            && driver.applier_tx.is_some()
            && driver.applier_in_flight.load(Ordering::Relaxed) >= OPAQUE_APPLIER_QUEUE_CAPACITY
        {
            node.telemetry.record_backpressure_rejected("applier");
            warn!(
                node_id = node.worker.node,
                shard, "rejecting proposal: opaque applier overloaded"
            );
            reply.send_err(ClusterError::Overloaded);
            return;
        }
        if driver.admit_queue_ops >= node.max_pending_admits {
            node.telemetry.record_backpressure_rejected("admission");
            warn!(
                node_id = node.worker.node,
                shard, "rejecting proposal: admission queue full"
            );
            reply.send_err(ClusterError::AdmissionBackpressure);
            return;
        }
        if driver.pending_bytes.saturating_add(approx_bytes) > node.max_pending_bytes {
            node.telemetry.record_backpressure_rejected("bytes");
            warn!(
                node_id = node.worker.node,
                shard, "rejecting proposal: pending byte budget exceeded"
            );
            reply.send_err(ClusterError::Overloaded);
            return;
        }
    } else if driver.control_queue.len() >= MAX_PENDING_CONTROL {
        node.telemetry.record_backpressure_rejected("control");
        warn!(
            node_id = node.worker.node,
            shard, "rejecting control command: control queue full"
        );
        reply.send_err(ClusterError::Overloaded);
        return;
    }
    if reply.is_remote() {
        driver.last_remote_propose_at = Some(Instant::now());
    }
    driver.pending_bytes = driver.pending_bytes.saturating_add(approx_bytes);
    let pending = PendingProposal {
        command,
        reply: Some(reply),
        approx_bytes,
    };
    if is_data_write {
        driver.admit_queue_ops = driver.admit_queue_ops.saturating_add(op_count);
        driver.admit_queue.push_back(pending);
    } else {
        driver.control_queue.push_back(pending);
    }
}

/// Greedily drain ready `Propose` inputs from `rx` into the shard queues so bursts
/// coalesce into `Command::Batch` and fill the Multi-Paxos pipeline window.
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

fn multi_shard_coalesce_timings(
    local_leaders: usize,
    fsync_us: u64,
    fast_disk: bool,
) -> (Duration, Duration) {
    let target_u64 = u64::try_from(local_leaders).unwrap_or(64);
    let min_window = if fast_disk {
        // Fast-fsync disks (Linux ext4/xfs fdatasync <2 ms): keep barrier deadlines
        // proportional to real commit cost so sparse or hashed waves never sit idle for 9 ms.
        if local_leaders >= 32 {
            2_500
        } else if local_leaders >= 16 {
            1_800
        } else {
            target_u64.saturating_mul(100).clamp(800, 1_500)
        }
    } else if local_leaders >= 32 {
        // Slow-fsync disks (macOS F_FULLFSYNC / cloud EBS): 64-shard waves spread 192 `redb`
        // commits across ~6-9 ms; keep the barrier ceiling wide enough to share one sync.
        9_000
    } else if local_leaders >= 16 {
        3_500
    } else {
        target_u64.saturating_mul(50).clamp(800, 2_500)
    };
    let window = if fsync_us == 0 {
        Duration::from_micros(min_window)
    } else {
        Duration::from_micros(
            fsync_us
                .saturating_mul(2)
                .clamp(min_window, MULTI_SHARD_BATCH_WINDOW_MAX_US),
        )
    };
    let min_linger_floor = if fast_disk {
        if local_leaders >= 32 {
            900
        } else if local_leaders >= 16 {
            500
        } else {
            target_u64.saturating_mul(20).clamp(350, 800)
        }
    } else if local_leaders >= 32 {
        1_800
    } else if local_leaders >= 16 {
        700
    } else {
        target_u64.saturating_mul(20).clamp(350, 1_000)
    };
    let min_linger = if fsync_us == 0 {
        Duration::from_micros(min_linger_floor)
    } else {
        Duration::from_micros(
            (fsync_us / 2).clamp(min_linger_floor, MULTI_SHARD_BATCH_MIN_LINGER_MAX_US),
        )
    };
    (window, min_linger)
}

/// Returns `true` when a steady-leader small admit batch should defer launch and wait for
/// siblings (either via [`MultiShardBatchBarrier`] or single-shard `BATCH_COALESCE_DELAY`).
fn should_coalesce_small_batch(
    node: &NodeInner,
    shard: usize,
    driver: &mut ShardDriverState,
    remote_burst_active: bool,
) -> bool {
    let fsync_us = node.disk_pool.ewma_fsync_us();
    let fast_disk = fsync_us > 0 && fsync_us < FAST_FSYNC_THRESHOLD_US;
    if node.group_wal.is_none() {
        let slow_disk_remote = remote_burst_active && fsync_us >= FAST_FSYNC_THRESHOLD_US;
        let delay = if slow_disk_remote {
            Duration::from_micros((fsync_us / 2).clamp(
                SINGLE_SHARD_REMOTE_COALESCE_MIN_US,
                SINGLE_SHARD_REMOTE_COALESCE_MAX_US,
            ))
        } else if fast_disk && remote_burst_active {
            // Coalesce local + forwarded batches into full >=64-op Paxos slots instead of
            // firing fragmented 15-40 op fsyncs; steady-state bursts wake immediately via
            // `rx.recv()` when `admit_queue_ops >= immediate_threshold`, while tail batches
            // flush cleanly on this short fallback deadline.
            Duration::from_micros((fsync_us / 2).clamp(80, 250))
        } else if fsync_us == 0 {
            Duration::from_micros(80)
        } else {
            Duration::from_micros((fsync_us / 4).clamp(60, SINGLE_SHARD_COALESCE_MAX_US))
        };
        driver
            .timers
            .schedule_batch_flush_at(Instant::now() + delay);
        return true;
    }
    let hosted_shards = node
        .shards
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .len();
    let local_leaders = {
        let leaders = node
            .known_leaders
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let mine = leaders
            .values()
            .filter(|&&leader_id| leader_id == node.worker.node)
            .count();
        if mine > 0 { mine } else { hosted_shards }
    }
    .clamp(2, 64);
    // On fast-fsync disks (Linux fdatasync <2 ms), release at a 75% settled quorum so 1-2
    // empty hashed shards never force a wave to sleep until the barrier ceiling; on slow-fsync
    // disks (macOS F_FULLFSYNC / cloud EBS), hold for full local-leader lockstep so every shard
    // shares a single expensive physical sync.
    let target = if fast_disk {
        (local_leaders.saturating_mul(3) / 4).clamp(2, local_leaders)
    } else {
        local_leaders
    };
    let (window, min_linger) = multi_shard_coalesce_timings(local_leaders, fsync_us, fast_disk);
    let is_settled =
        driver.in_flight.is_empty() && driver.applier_in_flight.load(Ordering::Relaxed) == 0;
    if let Some(mut ticket) = driver.batch_barrier {
        if node.multi_shard_barrier.epoch_completed(ticket.epoch) {
            // Our barrier epoch already released while this proposal was arriving;
            // flush immediately so this shard lands in the exact same fsync wave!
            driver.batch_barrier = None;
            return false;
        }
        if !ticket.settled && is_settled {
            ticket.settled = true;
            driver.batch_barrier = Some(ticket);
            match node.multi_shard_barrier.mark_settled(
                ticket.epoch,
                shard,
                Instant::now(),
                min_linger,
                target,
            ) {
                Some((_, true)) => {
                    driver.batch_barrier = None;
                    return false;
                }
                Some((early_due, false)) => {
                    driver.timers.schedule_batch_flush_at(early_due);
                }
                None => {}
            }
        }
        return true;
    }
    let (epoch, due, ready_now) = node.multi_shard_barrier.register(
        shard,
        is_settled,
        Instant::now(),
        window,
        min_linger,
        target,
    );
    if !ready_now {
        driver.batch_barrier = Some(BatchBarrierTicket {
            epoch,
            settled: is_settled,
        });
        driver.timers.schedule_batch_flush_at(due);
        return true;
    }
    driver.batch_barrier = None;
    false
}

/// Launch queued proposals into available Multi-Paxos pipeline slots (up to `pipeline_window`).
///
/// Event-driven micro-batching:
/// - Full batches (`>= BATCH_IMMEDIATE_THRESHOLD`) and control commands launch immediately with
///   0 ms wait.
/// - Single-shard nodes coalesce small bursts with `BATCH_COALESCE_DELAY` (`1.2 ms`).
/// - Multi-shard nodes sharing a `NodeGroupWal` join [`MultiShardBatchBarrier`] so sibling shards
///   wake immediately once all active shards join (or at `MULTI_SHARD_BATCH_WINDOW`) and share one
///   `F_FULLFSYNC` barrier.
#[expect(
    clippy::too_many_arguments,
    reason = "pipelined launch helper coordinates rx draining, adaptive batch coalescing, and replica submission"
)]
fn launch_pipelined_proposals(
    rx: &mut mpsc::Receiver<ShardInput>,
    deferred: &mut VecDeque<ShardInput>,
    node: &NodeInner,
    shard: usize,
    replica: &mut Replica,
    driver: &mut ShardDriverState,
    force_flush: bool,
    out: &mut Vec<Action>,
) {
    while replica.can_vote() && !replica.has_pending_write() && driver.has_queued_proposals() {
        let is_reconfig = driver.next_is_reconfig();
        let next_is_recover = driver
            .control_queue
            .front()
            .is_some_and(|p| matches!(p.command, Command::Recover { .. }));
        if !next_is_recover && !replica.can_accept_pipeline(is_reconfig) {
            break;
        }
        // While this shard is mid-MVCC opaque snapshot catch-up (`~50-200 ms`), hold queued
        // `admit_queue` (`OpaqueLog`) proposals until `OpaqueSnapshotSynced` completes so every
        // committed `OpaqueLog` slot lands strictly at `slot > installed_slot` and returns real
        // materialized reply bytes rather than racing with the snapshot cutoff.
        if driver.opaque_sync_in_flight
            && driver.control_queue.is_empty()
            && driver
                .admit_queue
                .front()
                .is_some_and(|p| matches!(p.command, Command::OpaqueLog { .. }))
        {
            break;
        }
        drain_ready_proposals(rx, deferred, node, shard, replica, driver);
        let remote_burst_active = driver
            .last_remote_propose_at
            .is_some_and(|t| t.elapsed() < REMOTE_FORWARD_BURST_WINDOW);
        let fsync_us = node.disk_pool.ewma_fsync_us();
        let slow_disk_remote = remote_burst_active && fsync_us >= FAST_FSYNC_THRESHOLD_US;
        let fast_disk_remote =
            remote_burst_active && fsync_us > 0 && fsync_us < FAST_FSYNC_THRESHOLD_US;
        let immediate_threshold = if slow_disk_remote {
            MAX_GROUP_COMMIT_BATCH
        } else if fast_disk_remote && node.group_wal.is_none() {
            // Require >1/3 of a 128-op wave so local writers on the leader wait ~150 us for at
            // least one follower batch to join before claiming a Paxos fsync slot.
            64
        } else {
            BATCH_IMMEDIATE_THRESHOLD
        };
        if !force_flush
            && driver.control_queue.is_empty()
            && replica.is_steady_leader()
            && driver.admit_queue_ops < immediate_threshold
            && should_coalesce_small_batch(node, shard, driver, remote_burst_active)
        {
            break;
        }
        driver.batch_barrier = None;
        let Some((active, cmd)) = pop_next_active_proposal(
            &mut driver.control_queue,
            &mut driver.admit_queue,
            &mut driver.admit_queue_ops,
            &mut driver.pending_bytes,
        ) else {
            break;
        };
        if matches!(
            cmd,
            Command::Admit { .. } | Command::OpaqueLog { .. } | Command::Batch(_)
        ) {
            let batch_ops = match &active {
                ActiveProposal::Single(_) => 1,
                ActiveProposal::Batch(items) => items.len(),
            };
            if batch_ops >= driver.recent_batch_size || force_flush {
                driver.recent_batch_size = batch_ops;
            }
            driver.last_batch_at = Instant::now();
        }
        let proposal_id = replica.allocate_proposal_id();
        driver.in_flight.insert(proposal_id, active);
        out.extend(replica.step(Event::ProposeWithId {
            proposal_id,
            command: cmd,
        }));
        // Non-steady or reconfig rounds accept only 1 slot until steady_ballot is established,
        // and any emitted disk persist stops launching so arrivals coalesce during the fsync.
        if !replica.is_steady_leader() || replica.has_pending_write() {
            break;
        }
    }
}

fn timer_kind_to_input(node: &NodeInner, kind: ShardTimerKind) -> ShardInput {
    match kind {
        ShardTimerKind::Replica(id) => ShardInput::Event(Event::Timeout(id)),
        ShardTimerKind::RetryActive => ShardInput::RetryActive,
        ShardTimerKind::FlushBatch => ShardInput::FlushBatch,
        ShardTimerKind::LeaseTick => ShardInput::Event(Event::Tick(node.current_tick())),
    }
}

async fn wait_applier_overflow_capacity(
    applier_tx: Option<&mpsc::Sender<ApplierItem>>,
    has_overflow: bool,
) {
    if has_overflow && let Some(tx) = applier_tx {
        let _ = tx.reserve().await;
        return;
    }
    pending::<()>().await;
}

async fn wait_multi_shard_barrier(barrier: &MultiShardBatchBarrier, expected_epoch: Option<u64>) {
    let Some(epoch) = expected_epoch else {
        pending::<()>().await;
        return;
    };
    loop {
        let notified = barrier.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if barrier.epoch_completed(epoch) {
            return;
        }
        notified.await;
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single shard event loop multiplexes disk persist completions, async opaque applier events, timers, and proposals"
)]
async fn run_voter_shard(
    node: Arc<NodeInner>,
    shard: usize,
    mut replica: Replica,
    disk: Arc<DiskReplicaStore>,
    mut rx: mpsc::Receiver<ShardInput>,
    mut shutdown: watch::Receiver<bool>,
) {
    let applier_in_flight = Arc::new(AtomicUsize::new(0));
    let (applier_event_tx, mut applier_event_rx) = mpsc::unbounded_channel::<ApplierEvent>();
    let (applier_tx, applied_slot_rx) = if node.fs.is_none()
        && let Some(engine) = node
            .opaque_engine
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    {
        let initial_applied = engine.applied_slot(shard);
        let (tx, applier_rx) = mpsc::channel::<ApplierItem>(OPAQUE_APPLIER_QUEUE_CAPACITY);
        let (slot_tx, slot_rx) = watch::channel(initial_applied);
        let handle = tokio::spawn(run_shard_opaque_applier(
            Arc::clone(&node),
            shard,
            applier_rx,
            slot_tx,
            applier_event_tx,
            Arc::clone(&applier_in_flight),
            shutdown.clone(),
        ));
        node.track_opaque_bg_task(handle);
        node.shard_applied_watches
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, slot_rx.clone());
        (Some(tx), Some(slot_rx))
    } else {
        (None, None)
    };

    let mut driver = ShardDriverState::new(applier_tx, applier_in_flight, applied_slot_rx);
    let mut deferred_inputs: VecDeque<ShardInput> = VecDeque::new();
    let (persist_done_tx, mut persist_done_rx) = mpsc::unbounded_channel::<Event>();

    // If an external opaque engine lags behind the compacted consensus `base_slot` on boot,
    // immediately trigger automatic MVCC opaque snapshot catch-up from a healthy peer.
    if let Some(engine) = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        && replica.base_slot() > engine.applied_slot(shard)
    {
        trigger_opaque_snapshot_sync(&node, shard, None, replica.base_slot(), &mut driver);
    }

    if node.replica_config.leader_lease_ticks.is_some() {
        let init_actions = replica.step(Event::Tick(node.current_tick()));
        let _ = process_replica_actions(
            &node,
            shard,
            &disk,
            &persist_done_tx,
            &mut rx,
            &mut deferred_inputs,
            init_actions,
            &mut driver,
            &mut replica,
        );
        driver
            .timers
            .schedule_lease_tick(Duration::from_millis(TICK_MS));
    }

    loop {
        if *shutdown.borrow() {
            break;
        }
        driver.drain_applier_overflow();

        if let Ok(applier_ev) = applier_event_rx.try_recv() {
            if let Some(actions) =
                handle_applier_event(applier_ev, &node, shard, &mut replica, &mut driver)
                && (driver.opaque_halted
                    || process_replica_actions(
                        &node,
                        shard,
                        &disk,
                        &persist_done_tx,
                        &mut rx,
                        &mut deferred_inputs,
                        actions,
                        &mut driver,
                        &mut replica,
                    ))
            {
                break;
            }
            if driver.opaque_halted {
                break;
            }
            driver.sync_leader_hint(&node, shard, &replica);
            continue;
        }

        let input = if let Ok(ev) = persist_done_rx.try_recv() {
            ShardInput::Event(ev)
        } else if let Some(queued) = deferred_inputs.pop_front() {
            queued
        } else if let Some(timer_kind) = driver.timers.pop_due(Instant::now()) {
            if timer_kind == ShardTimerKind::LeaseTick {
                driver
                    .timers
                    .schedule_lease_tick(Duration::from_millis(TICK_MS));
            }
            timer_kind_to_input(&node, timer_kind)
        } else if let Some(next_due) = driver.timers.next_deadline() {
            let has_overflow = !driver.applier_overflow.is_empty();
            tokio::select! {
                biased;
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
                applier_ev = applier_event_rx.recv() => {
                    if let Some(ev) = applier_ev
                        && let Some(actions) =
                            handle_applier_event(ev, &node, shard, &mut replica, &mut driver)
                        && (driver.opaque_halted
                            || process_replica_actions(
                                &node,
                                shard,
                                &disk,
                                &persist_done_tx,
                                &mut rx,
                                &mut deferred_inputs,
                                actions,
                                &mut driver,
                                &mut replica,
                            ))
                    {
                        break;
                    }
                    if driver.opaque_halted {
                        break;
                    }
                    continue;
                }
                ev = persist_done_rx.recv() => match ev {
                    Some(ev) => ShardInput::Event(ev),
                    None => break,
                },
                () = wait_applier_overflow_capacity(driver.applier_tx.as_ref(), has_overflow) => {
                    driver.drain_applier_overflow();
                    continue;
                }
                () = wait_multi_shard_barrier(&node.multi_shard_barrier, driver.batch_barrier.map(|b| b.epoch)) => {
                    driver.batch_barrier = None;
                    ShardInput::FlushBatch
                }
                () = sleep_until(next_due) => {
                    let Some(kind) = driver.timers.pop_due(Instant::now()) else {
                        continue;
                    };
                    if kind == ShardTimerKind::LeaseTick {
                        driver
                            .timers
                            .schedule_lease_tick(Duration::from_millis(TICK_MS));
                    }
                    timer_kind_to_input(&node, kind)
                }
                item = rx.recv() => match item {
                    Some(item) => item,
                    None => break,
                },
            }
        } else {
            let has_overflow = !driver.applier_overflow.is_empty();
            tokio::select! {
                biased;
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                    continue;
                }
                applier_ev = applier_event_rx.recv() => {
                    if let Some(ev) = applier_ev
                        && let Some(actions) =
                            handle_applier_event(ev, &node, shard, &mut replica, &mut driver)
                        && (driver.opaque_halted
                            || process_replica_actions(
                                &node,
                                shard,
                                &disk,
                                &persist_done_tx,
                                &mut rx,
                                &mut deferred_inputs,
                                actions,
                                &mut driver,
                                &mut replica,
                            ))
                    {
                        break;
                    }
                    if driver.opaque_halted {
                        break;
                    }
                    continue;
                }
                ev = persist_done_rx.recv() => match ev {
                    Some(ev) => ShardInput::Event(ev),
                    None => break,
                },
                () = wait_applier_overflow_capacity(driver.applier_tx.as_ref(), has_overflow) => {
                    driver.drain_applier_overflow();
                    continue;
                }
                item = rx.recv() => match item {
                    Some(item) => item,
                    None => break,
                },
            }
        };

        if matches!(input, ShardInput::Propose { .. })
            && driver.in_flight.is_empty()
            && !replica.has_pending_write()
            && rx.is_empty()
        {
            // Yield once (~10 us) when waking from idle so concurrent local + forwarded tasks
            // already scheduled in this poll cycle coalesce into one Command::Batch.
            yield_now().await;
        }

        if matches!(input, ShardInput::Shutdown) {
            break;
        }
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
            if driver.opaque_halted {
                break;
            }
            continue;
        };

        if driver.opaque_halted
            || process_replica_actions(
                &node,
                shard,
                &disk,
                &persist_done_tx,
                &mut rx,
                &mut deferred_inputs,
                actions,
                &mut driver,
                &mut replica,
            )
        {
            break;
        }
        driver.sync_leader_hint(&node, shard, &replica);
    }
    driver.halt_all();
    drop(driver.applier_tx.take());
    drop(rx);
    node.shard_applied_watches
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&shard);
    let mut shards = node.shards.write().unwrap_or_else(PoisonError::into_inner);
    if shards.get(&shard).is_some_and(mpsc::Sender::is_closed) {
        shards.remove(&shard);
    }
}

fn handle_applier_event(
    ev: ApplierEvent,
    node: &Arc<NodeInner>,
    shard: usize,
    replica: &mut Replica,
    driver: &mut ShardDriverState,
) -> Option<Vec<Action>> {
    match ev {
        ApplierEvent::SlotGap { expected, got } => {
            debug!(
                shard,
                expected,
                got,
                "async opaque applier detected slot gap; scheduling MVCC snapshot catch-up"
            );
            trigger_opaque_snapshot_sync(node, shard, None, got.max(replica.base_slot()), driver);
            None
        }
        ApplierEvent::Halted(msg) => {
            warn!(
                shard,
                error = %msg,
                "async opaque applier storage error; halting shard replica"
            );
            driver.opaque_halted = true;
            driver.halt_all();
            None
        }
        ApplierEvent::CompactReady {
            target,
            auto_compact,
            reply,
        } => {
            let clamped = target.min(replica.last_slot());
            if clamped <= replica.base_slot() {
                if auto_compact {
                    driver.auto_compact.pending = false;
                }
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(replica.base_slot()));
                }
                return None;
            }
            if auto_compact {
                driver.auto_compact.target = clamped;
            }
            if let Some(reply) = reply {
                driver.compact_waiters.push(PendingCompact {
                    target_slot: clamped,
                    reply,
                });
            }
            if replica.has_pending_write() {
                None
            } else {
                Some(replica.step(Event::Compact(clamped)))
            }
        }
        ApplierEvent::CompactFailed {
            auto_compact,
            message,
            reply,
        } => {
            if auto_compact {
                driver.auto_compact.pending = false;
            }
            if let Some(reply) = reply {
                let _ = reply.send(Err(ClusterError::Io(io::Error::other(message))));
            }
            None
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "shard proposal helper coordinates batch draining, deferred queue, and pipelined replica state"
)]
fn handle_shard_propose(
    node: &NodeInner,
    shard: usize,
    command: Command,
    reply: ProposalReply,
    rx: &mut mpsc::Receiver<ShardInput>,
    deferred: &mut VecDeque<ShardInput>,
    replica: &mut Replica,
    driver: &mut ShardDriverState,
) -> Option<Vec<Action>> {
    enqueue_shard_proposal(node, shard, command, reply, replica, driver);
    let mut actions = Vec::new();
    launch_pipelined_proposals(
        rx,
        deferred,
        node,
        shard,
        replica,
        driver,
        false,
        &mut actions,
    );
    if actions.is_empty() {
        None
    } else {
        Some(actions)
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
        admit_queue_len: driver.admit_queue_ops,
        has_active_proposal: !driver.in_flight.is_empty(),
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
        ShardInput::ListOwnedChats { node_id, reply } => {
            let owned = replica
                .machine()
                .chats()
                .filter_map(|(key, chat)| {
                    chat.owner.and_then(|owner| {
                        (owner.worker.node == node_id).then(|| (key.clone(), owner))
                    })
                })
                .collect();
            let _ = reply.send(owned);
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
        ShardInput::OpaqueSnapshotSynced { installed_slot } => {
            driver.opaque_sync_in_flight = false;
            let base_slot = replica.base_slot();
            if driver.applier_tx.is_some() {
                if installed_slot < base_slot {
                    trigger_opaque_snapshot_sync(node, shard, None, base_slot, driver);
                    return None;
                }
                let tail_slots: Vec<(u64, Command)> = replica
                    .log()
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, cmd)| {
                        let slot = base_slot.saturating_add(idx as u64).saturating_add(1);
                        (slot > installed_slot).then(|| (slot, cmd.clone()))
                    })
                    .collect();
                if replica.last_slot().max(installed_slot) >= driver.opaque_sync_target {
                    driver.opaque_sync_target = 0;
                }
                let waiters = mem::take(&mut driver.opaque_sync_waiters);
                driver.enqueue_applier(ApplierItem::SnapshotSynced {
                    installed_slot,
                    tail_slots,
                    waiters,
                });
                let mut actions = Vec::new();
                if !replica.has_pending_write() && driver.has_queued_proposals() {
                    launch_pipelined_proposals(
                        rx,
                        deferred,
                        node,
                        shard,
                        replica,
                        driver,
                        true,
                        &mut actions,
                    );
                }
                return (!actions.is_empty()).then_some(actions);
            }
            if let Some(engine) = node
                .opaque_engine
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
            {
                let mut cur_applied = engine.applied_slot(shard).max(installed_slot);
                if cur_applied < base_slot {
                    trigger_opaque_snapshot_sync(node, shard, None, base_slot, driver);
                    return None;
                }
                for (idx, cmd) in replica.log().iter().enumerate() {
                    let slot = base_slot.saturating_add(idx as u64).saturating_add(1);
                    if slot > cur_applied {
                        match apply_opaque_command(engine.as_ref(), shard, slot, cmd) {
                            Ok(replies) => {
                                cur_applied = slot;
                                if let Some((outcome, active)) =
                                    driver.opaque_sync_waiters.remove(&slot)
                                {
                                    active.resolve(slot, outcome, replies);
                                }
                            }
                            Err(OpaqueApplyError::SlotGap { .. }) => {
                                trigger_opaque_snapshot_sync(
                                    node,
                                    shard,
                                    None,
                                    replica.last_slot(),
                                    driver,
                                );
                                return None;
                            }
                            Err(OpaqueApplyError::Storage(msg)) => {
                                warn!(
                                    shard,
                                    slot,
                                    error = %msg,
                                    "opaque tail replay failed after snapshot sync; halting shard"
                                );
                                driver.opaque_halted = true;
                                driver.halt_all();
                                return None;
                            }
                        }
                    }
                }
                let stale_slots: Vec<u64> = driver
                    .opaque_sync_waiters
                    .keys()
                    .copied()
                    .filter(|&s| s <= cur_applied)
                    .collect();
                for s in stale_slots {
                    if let Some((_, active)) = driver.opaque_sync_waiters.remove(&s) {
                        active.fail(|| ClusterError::Unknown);
                    }
                }
                if cur_applied >= driver.opaque_sync_target {
                    driver.opaque_sync_target = 0;
                }
                flush_deferred_opaque_reads(engine.as_ref(), shard, driver);
            }
            let mut actions = Vec::new();
            if !replica.has_pending_write() && driver.has_queued_proposals() {
                launch_pipelined_proposals(
                    rx,
                    deferred,
                    node,
                    shard,
                    replica,
                    driver,
                    true,
                    &mut actions,
                );
            }
            (!actions.is_empty()).then_some(actions)
        }
        ShardInput::OpaqueSnapshotSyncFailed => {
            driver.opaque_sync_in_flight = false;
            if let Some(engine) = node
                .opaque_engine
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
            {
                let need = driver.opaque_sync_target.max(replica.base_slot());
                if need > engine.applied_slot(shard) {
                    trigger_opaque_snapshot_sync(node, shard, None, need, driver);
                }
            }
            None
        }
        ShardInput::Shutdown => None,
        ShardInput::Compact { up_to_slot, reply } => {
            let mut target = up_to_slot.min(replica.last_slot());
            if driver.applier_tx.is_some() {
                driver.enqueue_applier(ApplierItem::Checkpoint {
                    requested_target: target,
                    auto_compact: false,
                    reply: Some(reply),
                });
                return None;
            }
            if let Some(engine) = node
                .opaque_engine
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
            {
                match engine.checkpoint(shard) {
                    Ok(cp_slot) => {
                        target = target.min(cp_slot);
                    }
                    Err(msg) => {
                        let _ = reply.send(Err(ClusterError::Io(io::Error::other(msg))));
                        return None;
                    }
                }
            }
            if target <= replica.base_slot() {
                let _ = reply.send(Ok(replica.base_slot()));
                return None;
            }
            driver.compact_waiters.push(PendingCompact {
                target_slot: target,
                reply,
            });
            if replica.has_pending_write() {
                None
            } else {
                Some(replica.step(Event::Compact(target)))
            }
        }
        ShardInput::Propose { command, reply } => {
            handle_shard_propose(node, shard, command, reply, rx, deferred, replica, driver)
        }
        ShardInput::ReadChatQuorum { key, reply } => {
            if !replica.can_vote() {
                let _ = reply.send(Err(ClusterError::NotVoter(shard)));
                return None;
            }
            driver.next_read_seq = driver.next_read_seq.saturating_add(1);
            let read_id = ReadId::new(replica.worker(), driver.next_read_seq);
            driver
                .read_waiters
                .insert(read_id, PendingReadWaiter::Chat { key, reply });
            Some(replica.step(Event::ReadIndex(read_id)))
        }
        ShardInput::QueryOpaque { request, reply } => {
            if !replica.can_vote() {
                let _ = reply.send(Err(ClusterError::NotVoter(shard)));
                return None;
            }
            driver.read_waiters.retain(|_, w| !w.is_closed());
            driver.next_read_seq = driver.next_read_seq.saturating_add(1);
            let read_id = ReadId::new(replica.worker(), driver.next_read_seq);
            driver
                .read_waiters
                .insert(read_id, PendingReadWaiter::Opaque { request, reply });
            Some(replica.step(Event::ReadIndex(read_id)))
        }
        ShardInput::ReadIndexOnly { reply } => {
            if !replica.can_vote() {
                let _ = reply.send(Err(ClusterError::NotVoter(shard)));
                return None;
            }
            driver.read_waiters.retain(|_, w| !w.is_closed());
            driver.next_read_seq = driver.next_read_seq.saturating_add(1);
            let read_id = ReadId::new(replica.worker(), driver.next_read_seq);
            driver
                .read_waiters
                .insert(read_id, PendingReadWaiter::SlotOnly { reply });
            Some(replica.step(Event::ReadIndex(read_id)))
        }
        ShardInput::TransferLeadership { target } => {
            Some(replica.step(Event::TransferLeadership(target)))
        }
        ShardInput::RetryActive | ShardInput::FlushBatch => {
            if !replica.can_vote() {
                driver.batch_barrier = None;
                driver.fail_proposals_not_voter(shard);
                return None;
            }
            let force_flush = matches!(input, ShardInput::FlushBatch);
            if force_flush && let Some(ticket) = driver.batch_barrier.take() {
                node.multi_shard_barrier.release_if_current(ticket.epoch);
            }
            if force_flush && replica.has_pending_write() && driver.has_queued_proposals() {
                // Remember that this shard's phase-aligned flush deadline already elapsed while
                // a `WalDelta::Commit` write was finishing, so `Event::Persisted` launches right
                // away instead of bouncing the shard to the next quantum bucket!
                driver.pending_force_flush = true;
                return None;
            }
            if force_flush {
                driver.pending_force_flush = false;
            }
            let mut actions = Vec::new();
            launch_pipelined_proposals(
                rx,
                deferred,
                node,
                shard,
                replica,
                driver,
                force_flush,
                &mut actions,
            );
            if actions.is_empty() {
                None
            } else {
                Some(actions)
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
                if driver.auto_compact.target == 0
                    && !driver.auto_compact.pending
                    && replica.can_vote()
                    && replica.last_slot() > replica.base_slot()
                    && (entry_trigger || byte_trigger)
                {
                    if driver.applier_tx.is_some() {
                        driver.auto_compact.pending = true;
                        driver.enqueue_applier(ApplierItem::Checkpoint {
                            requested_target: replica.last_slot(),
                            auto_compact: true,
                            reply: None,
                        });
                    } else {
                        let mut target = replica.last_slot();
                        if let Some(engine) = node
                            .opaque_engine
                            .read()
                            .unwrap_or_else(PoisonError::into_inner)
                            .clone()
                            && let Ok(cp_slot) = engine.checkpoint(shard)
                        {
                            target = target.min(cp_slot);
                        }
                        if target > replica.base_slot() {
                            driver.auto_compact.target = target;
                            actions.extend(replica.step(Event::Compact(target)));
                        }
                    }
                }
                let pending_compact_target = driver
                    .compact_waiters
                    .iter()
                    .map(|w| w.target_slot)
                    .chain((driver.auto_compact.target > 0).then_some(driver.auto_compact.target))
                    .max();
                if !replica.has_pending_write()
                    && let Some(max_target) = pending_compact_target
                    && max_target > replica.base_slot()
                {
                    actions.extend(replica.step(Event::Compact(max_target)));
                }
                if !replica.has_pending_write() && driver.has_queued_proposals() {
                    let force_flush = mem::take(&mut driver.pending_force_flush);
                    launch_pipelined_proposals(
                        rx,
                        deferred,
                        node,
                        shard,
                        replica,
                        driver,
                        force_flush,
                        &mut actions,
                    );
                }
            }
            Some(actions)
        }
    }
}

fn spawn_gossip_broadcast(node: Arc<NodeInner>) {
    tokio::spawn(async move {
        broadcast_gossip_now(&node).await;
    });
}

async fn broadcast_gossip_now(node: &Arc<NodeInner>) {
    let peers = node.membership.snapshot();
    let shard_voters = node.membership.shard_voters_snapshot();
    let leader_hints = known_leaders_snapshot(node);
    for peer in &peers {
        if peer.node_id == node.worker.node || is_blocked(node, peer.node_id) {
            continue;
        }
        let _ = send_frame_to_peer(
            node,
            peer.node_id,
            WireFrame::SwimGossip {
                peers: peers.clone(),
                shard_voters: shard_voters.clone(),
                leader_hints: leader_hints.clone(),
            },
        )
        .await;
    }
}

async fn run_tls_reload_loop(
    node: Arc<NodeInner>,
    reloader: Arc<ReloadableTlsMaterial>,
    interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            () = sleep(interval) => {
                let r = Arc::clone(&reloader);
                match spawn_blocking(move || r.reload_from_files()).await {
                    Ok(Ok(Some(tls_gen))) => {
                        node.telemetry.record_tls_reload(true);
                        info!(
                            node_id = node.worker.node,
                            tls_generation = tls_gen,
                            "hot-reloaded mTLS certificates from disk"
                        );
                        if node.rotate_connections_on_tls_reload {
                            rotate_peer_connections_inner(&node);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(err)) => {
                        node.telemetry.record_tls_reload(false);
                        warn!(node_id = node.worker.node, error = %err, "mTLS hot-reload failed; retaining active valid certificates");
                    }
                    Err(err) => {
                        node.telemetry.record_tls_reload(false);
                        warn!(node_id = node.worker.node, error = %err, "mTLS hot-reload blocking task failed");
                    }
                }
            }
        }
    }
}

fn peer_has_cap(node: &NodeInner, peer_id: NodeId, cap_bit: u64) -> bool {
    node.peers
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&peer_id)
        .is_some_and(|p| p.negotiated_caps & cap_bit != 0)
}

fn dispatch_send_action(
    node: &Arc<NodeInner>,
    shard: usize,
    config_version: u64,
    deferred: &mut VecDeque<ShardInput>,
    to: NodeId,
    message: Message,
) {
    if node.drop_learn.load(Ordering::SeqCst)
        && matches!(message, Message::Learn { .. } | Message::LearnRange { .. })
        && to != node.worker.node
    {
        return;
    }
    // Loopback directly onto the local shard queue (0 tokio::spawn, 0 channel hops).
    if to == node.worker.node {
        deferred.push_back(ShardInput::Event(Event::Received {
            from: node.worker.node,
            message,
        }));
        return;
    }
    if is_blocked(node, to) {
        return;
    }
    // Wire v3 <-> v4 rolling-upgrade compatibility: never send v4-only consensus tags to peers
    // whose negotiated capabilities do not advertise them.
    if matches!(message, Message::PrePrepare { .. }) {
        node.telemetry.record_pre_vote("started");
        if !peer_has_cap(node, to, WIRE_CAP_PRE_VOTE) {
            return;
        }
    } else if let Message::PrePromise { granted, .. } = &message {
        if *granted {
            node.telemetry.record_pre_vote("granted");
        } else {
            node.telemetry.record_pre_vote("rejected");
            info!(
                node_id = node.worker.node,
                shard,
                candidate = to,
                "rejected PreVote from candidate"
            );
        }
        if !peer_has_cap(node, to, WIRE_CAP_PRE_VOTE) {
            return;
        }
    }
    if let Message::LearnRange {
        start_slot,
        entries,
    } = message
    {
        if !peer_has_cap(node, to, WIRE_CAP_LEARN_RANGE) {
            for (offset, (proposal_id, command)) in entries.into_iter().enumerate() {
                dispatch_send_action(
                    node,
                    shard,
                    config_version,
                    deferred,
                    to,
                    Message::Learn {
                        slot: start_slot.saturating_add(offset as u64),
                        proposal_id,
                        command,
                    },
                );
            }
            return;
        }
        let downgraded = Message::LearnRange {
            start_slot,
            entries,
        };
        let payload = encode_message(&downgraded);
        dispatch_encoded_replica_payload(node, shard, config_version, to, payload);
        return;
    }
    let payload = encode_message(&message);
    dispatch_encoded_replica_payload(node, shard, config_version, to, payload);
}

fn dispatch_encoded_replica_payload(
    node: &Arc<NodeInner>,
    shard: usize,
    config_version: u64,
    to: NodeId,
    payload: Vec<u8>,
) {
    let frames = if payload.len().saturating_add(24) <= node.max_frame_bytes {
        vec![WireFrame::ReplicaPacket {
            shard,
            config_version,
            payload,
        }]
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
    // Zero-spawn fast path: enqueue directly onto the peer's priority lane if connected and ready.
    if frames.len() == 1 {
        let existing_lane = node
            .peers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&to)
            .map(|p| p.lane_for(&frames[0]).clone());
        if let Some(lane) = existing_lane {
            match lane.try_send(frames[0].clone()) {
                Ok(()) => return,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    // Drop consensus packet on saturated peer lane rather than spawning unbounded tasks;
                    // Multi-Paxos anti-entropy / retry timers re-sync cleanly without OOM.
                    return;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        }
    }
    // Avoid unbounded dial task pileup when disconnected peer is backed off or already dialing.
    let connected = is_peer_connected(node, to);
    if !connected {
        if is_peer_backed_off(node, to, Instant::now()) {
            return;
        }
        let inserted = node
            .peer_dial_inflight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(to);
        if !inserted {
            return;
        }
    }
    let node_ref = Arc::clone(node);
    let release_dial_flag = !connected;
    tokio::spawn(async move {
        for frame in frames {
            if send_frame_to_peer(&node_ref, to, frame).await.is_err() {
                record_peer_failure_backoff(&node_ref, to);
                break;
            }
        }
        if release_dial_flag {
            node_ref
                .peer_dial_inflight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&to);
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
    // Binary Wire v3 stores raw chunk bytes directly with <= 64 bytes of envelope.
    let chunk_size = max_frame_bytes.saturating_sub(128).clamp(1, 512 * 1024);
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
    clippy::too_many_lines,
    reason = "replica action dispatcher owns shared disk pool submission, pipelined in-flight map, ReadIndex waiters, and timer queue"
)]
fn process_replica_actions(
    node: &Arc<NodeInner>,
    shard: usize,
    disk: &Arc<DiskReplicaStore>,
    persist_done_tx: &mpsc::UnboundedSender<Event>,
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
                let _ = node.disk_pool.submit(DiskPoolJob {
                    shard,
                    store: Arc::clone(disk),
                    id,
                    delta,
                    crash_point,
                    done_tx: persist_done_tx.clone(),
                });
            }
            Action::Send { to, message } => {
                dispatch_send_action(node, shard, replica.config_version(), deferred, to, message);
            }
            Action::Schedule { id, after } => {
                let delay = Duration::from_millis(after.saturating_mul(TICK_MS));
                driver.timers.schedule_replica(id, delay);
            }
            Action::Applied {
                slot,
                proposal_id,
                command,
                outcome,
                local,
            } => {
                node.shard_last_slots
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(shard, replica.last_slot().max(slot));
                if command.is_reconfiguration()
                    || matches!(
                        command,
                        Command::AddLearner { .. } | Command::RemoveLearner { .. }
                    )
                {
                    node.shard_learners
                        .write()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(shard, replica.learners().len());
                }
                if command.is_reconfiguration() {
                    node.membership.set_shard_voters(
                        shard,
                        replica.config_version(),
                        replica.config().all_voters(),
                    );
                    spawn_gossip_broadcast(Arc::clone(node));
                }
                let active = if local {
                    driver.in_flight.remove(&proposal_id)
                } else {
                    None
                };
                if driver.applier_tx.is_some() {
                    let pending_opaque =
                        active.and_then(|a| a.resolve_non_opaque_now(slot, &outcome));
                    if !driver.opaque_sync_in_flight {
                        driver.enqueue_applier(ApplierItem::Slot(Box::new(ApplierSlotItem {
                            slot,
                            command,
                            outcome,
                            active: pending_opaque,
                        })));
                    } else if let Some(pending) = pending_opaque {
                        // Hold opaque proposal callers until `OpaqueSnapshotSynced` replays the
                        // tail slots and produces their real materialized reply bytes!
                        driver.opaque_sync_waiters.insert(slot, (outcome, pending));
                    }
                } else {
                    let engine_opt = node
                        .opaque_engine
                        .read()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    if let Some(ref engine) = engine_opt {
                        if driver.opaque_sync_in_flight {
                            if let Some(pending) =
                                active.and_then(|a| a.resolve_non_opaque_now(slot, &outcome))
                            {
                                driver.opaque_sync_waiters.insert(slot, (outcome, pending));
                            }
                        } else {
                            match apply_opaque_command(engine.as_ref(), shard, slot, &command) {
                                Ok(replies) => {
                                    flush_deferred_opaque_reads(engine.as_ref(), shard, driver);
                                    if let Some(active) = active {
                                        active.resolve(slot, outcome, replies);
                                    }
                                }
                                Err(OpaqueApplyError::SlotGap { expected, got }) => {
                                    debug!(
                                        shard,
                                        expected,
                                        got,
                                        "opaque engine detected slot gap; scheduling MVCC snapshot catch-up"
                                    );
                                    trigger_opaque_snapshot_sync(node, shard, None, got, driver);
                                    if let Some(pending) = active
                                        .and_then(|a| a.resolve_non_opaque_now(slot, &outcome))
                                    {
                                        driver.opaque_sync_waiters.insert(slot, (outcome, pending));
                                    }
                                }
                                Err(OpaqueApplyError::Storage(msg)) => {
                                    warn!(
                                        shard,
                                        slot,
                                        error = %msg,
                                        "opaque state engine storage error; halting shard replica"
                                    );
                                    if let Some(active) = active {
                                        active.fail(|| ClusterError::Halted);
                                    }
                                    driver.opaque_halted = true;
                                    driver.halt_all();
                                    return true;
                                }
                            }
                        }
                    } else if let Some(active) = active {
                        active.resolve(slot, outcome, Vec::new());
                    }
                }
                if local {
                    if replica.can_vote() {
                        let mut launched = Vec::new();
                        launch_pipelined_proposals(
                            rx,
                            deferred,
                            node,
                            shard,
                            replica,
                            driver,
                            false,
                            &mut launched,
                        );
                        queue.extend(launched);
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
                // Identify exact dropped in-flight proposals via `replica.has_proposal(pid)` and
                // requeue any still-live callers cleanly.
                let dropped_ids: Vec<ProposalId> = driver
                    .in_flight
                    .keys()
                    .copied()
                    .filter(|&pid| !replica.has_proposal(pid))
                    .collect();
                let mut requeued = false;
                for pid in dropped_ids {
                    if let Some(active) = driver.in_flight.remove(&pid)
                        && !active.is_cancelled()
                    {
                        driver.requeue_front(active);
                        requeued = true;
                    }
                }
                if requeued {
                    driver
                        .timers
                        .schedule_retry(Duration::from_millis(TICK_MS * 2));
                } else {
                    let mut launched = Vec::new();
                    launch_pipelined_proposals(
                        rx,
                        deferred,
                        node,
                        shard,
                        replica,
                        driver,
                        false,
                        &mut launched,
                    );
                    queue.extend(launched);
                }
            }
            Action::ReadReady { read_id, at_slot } => {
                if let Some(waiter) = driver.read_waiters.remove(&read_id) {
                    match waiter {
                        PendingReadWaiter::Chat { key, reply } => {
                            let view = key.as_ref().and_then(|k| build_chat_view(replica, k));
                            let _ = reply.send(Ok(view));
                        }
                        PendingReadWaiter::Opaque { request, reply } => {
                            let engine_opt = node
                                .opaque_engine
                                .read()
                                .unwrap_or_else(PoisonError::into_inner)
                                .clone();
                            match engine_opt {
                                Some(engine) => {
                                    if let Some(mut slot_rx) = driver.applied_slot_rx.clone() {
                                        let observed =
                                            (*slot_rx.borrow()).max(engine.applied_slot(shard));
                                        if replica.base_slot() > observed {
                                            trigger_opaque_snapshot_sync(
                                                node,
                                                shard,
                                                None,
                                                at_slot.max(replica.base_slot()),
                                                driver,
                                            );
                                        }
                                        let handle = tokio::spawn(async move {
                                            loop {
                                                if reply.is_closed() {
                                                    return;
                                                }
                                                let cur = (*slot_rx.borrow())
                                                    .max(engine.applied_slot(shard));
                                                if cur >= at_slot {
                                                    break;
                                                }
                                                if slot_rx.changed().await.is_err() {
                                                    let _ = reply.send(Err(ClusterError::Halted));
                                                    return;
                                                }
                                            }
                                            match spawn_blocking(move || {
                                                engine.query(shard, at_slot, &request)
                                            })
                                            .await
                                            {
                                                Ok(Ok(bytes)) => {
                                                    let _ = reply.send(Ok(bytes));
                                                }
                                                Ok(Err(OpaqueQueryError::Behind { .. })) => {
                                                    let _ = reply.send(Err(ClusterError::Unknown));
                                                }
                                                Ok(Err(OpaqueQueryError::Storage(message))) => {
                                                    let _ =
                                                        reply.send(Err(ClusterError::Rejected {
                                                            code: "opaque_query_error".into(),
                                                            message,
                                                        }));
                                                }
                                                Err(_) => {
                                                    let _ = reply.send(Err(ClusterError::Halted));
                                                }
                                            }
                                        });
                                        node.track_opaque_bg_task(handle);
                                    } else {
                                        match engine.query(shard, at_slot, &request) {
                                            Ok(bytes) => {
                                                let _ = reply.send(Ok(bytes));
                                            }
                                            Err(OpaqueQueryError::Behind { applied, required }) => {
                                                driver.deferred_opaque_reads.push(
                                                    DeferredOpaqueRead {
                                                        at_slot: required,
                                                        request,
                                                        reply,
                                                    },
                                                );
                                                if replica.base_slot() > applied {
                                                    trigger_opaque_snapshot_sync(
                                                        node,
                                                        shard,
                                                        None,
                                                        required.max(replica.base_slot()),
                                                        driver,
                                                    );
                                                }
                                            }
                                            Err(OpaqueQueryError::Storage(message)) => {
                                                let _ = reply.send(Err(ClusterError::Rejected {
                                                    code: "opaque_query_error".into(),
                                                    message,
                                                }));
                                            }
                                        }
                                    }
                                }
                                None => {
                                    let _ = reply.send(Err(ClusterError::Rejected {
                                        code: "no_opaque_engine".into(),
                                        message: "node has no OpaqueStateEngine attached".into(),
                                    }));
                                }
                            }
                        }
                        PendingReadWaiter::SlotOnly { reply } => {
                            let _ = reply.send(Ok(at_slot));
                        }
                    }
                }
            }
            Action::SnapshotInstalled {
                base_slot, from, ..
            } => {
                driver.resolve_compactions(base_slot);
                if let Some(engine) = node
                    .opaque_engine
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    && engine.applied_slot(shard) < base_slot
                {
                    trigger_opaque_snapshot_sync(node, shard, Some(from), base_slot, driver);
                }
            }
            Action::LeadershipTransferred { .. } => {}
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
    listener: Box<dyn PeerListener>,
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
    verified_identity: &PeerCertIdentity,
    hello: WireFrame,
) -> Result<(PeerRecord, u16, u64), (&'static str, &'static str)> {
    let WireFrame::Hello {
        cluster_id,
        node_id,
        boot_id,
        listen_addr,
        min_supported_version,
        max_supported_version,
        capabilities_bits,
        config_version,
        role,
        free_capacity,
        capabilities,
        incarnation,
        state,
        zone,
        ..
    } = hello
    else {
        return Err(("expected_hello", "first frame must be Hello"));
    };
    if node_id != verified_identity.node_id {
        return Err((
            "identity_mismatch",
            "Hello node_id does not match peer certificate",
        ));
    }
    if cluster_id != node.cluster_id {
        return Err(("foreign_cluster", "cluster_id mismatch"));
    }
    if let Some(ref cert_cid) = verified_identity.cluster_id
        && cert_cid != &node.cluster_id
    {
        return Err(("foreign_cluster", "certificate cluster_id mismatch"));
    }
    if let Some(cert_role) = verified_identity.role
        && cert_role != role
    {
        return Err((
            "role_mismatch",
            "Hello role does not match verified certificate role",
        ));
    }
    let Some(negotiated_version) = negotiate_wire_version(
        node.min_wire_version,
        node.max_wire_version,
        min_supported_version,
        max_supported_version,
    ) else {
        return Err((
            "incompatible_version",
            "no mutually supported wire protocol version",
        ));
    };
    let live_cfg_ver = node
        .membership
        .config_version_for_shard(0)
        .max(node.config_version);
    if config_version == 0 || config_version > live_cfg_ver {
        return Err((
            "incompatible_version",
            "cluster config version incompatible with live cluster state",
        ));
    }
    let version_cap_mask = if negotiated_version <= 3 {
        V3_WIRE_CAPABILITIES
    } else {
        node.local_capabilities()
    };
    let negotiated_caps = capabilities_bits & version_cap_mask;
    Ok((
        PeerRecord {
            node_id,
            boot_id,
            addr: listen_addr,
            role,
            state,
            incarnation: incarnation.max(1),
            free_capacity,
            capabilities,
            zone,
            addr_epoch: 0,
        },
        negotiated_version,
        negotiated_caps,
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "TLS handshake, peer identity verification, capability negotiation, and frame loop"
)]
async fn handle_inbound_connection(
    node: Arc<NodeInner>,
    stream: BoxedPeerStream,
    shutdown: watch::Receiver<bool>,
) -> Result<(), ClusterError> {
    let Ok(handshake_permit) = Arc::clone(&node.inbound_handshake_sem).try_acquire_owned() else {
        return Err(ClusterError::Rejected {
            code: "too_many_handshakes".into(),
            message: "inbound handshake concurrency limit reached".into(),
        });
    };
    let hs_timeout = node.handshake_timeout;
    let mut tls_stream = timeout(hs_timeout, node.tls_acceptor.accept(stream))
        .await
        .map_err(|_| ClusterError::Unknown)??;
    let (_, server_conn) = tls_stream.get_ref();
    let verified_identity = extract_verified_peer_identity(server_conn.peer_certificates())?;

    let (hello_header_ver, hello) = timeout(
        hs_timeout,
        read_frame_versioned(&mut tls_stream, node.max_frame_bytes),
    )
    .await
    .map_err(|_| ClusterError::Unknown)??;
    let (peer, negotiated_version, negotiated_caps) =
        match validate_inbound_hello(&node, &verified_identity, hello) {
            Ok(ok) => ok,
            Err((code, message)) => {
                let _ = timeout(
                    hs_timeout,
                    write_frame_versioned(
                        &mut tls_stream,
                        &WireFrame::Reject {
                            code: code.into(),
                            message: message.into(),
                        },
                        hello_header_ver,
                        node.max_frame_bytes,
                    ),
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
    let peer_boot_advanced = node
        .membership
        .boot_id_of(peer_id)
        .is_some_and(|prev_boot| peer.boot_id > prev_boot);
    merge_peer_and_invalidate_rebooted_leader(&node, peer);
    let _ = node.membership.mark_alive(peer_id);
    clear_peer_suspicion_and_backoff(&node, peer_id);
    let live_cfg_ver = node
        .membership
        .config_version_for_shard(0)
        .max(node.config_version);
    let me = node.membership.self_record();
    timeout(
        hs_timeout,
        write_frame_versioned(
            &mut tls_stream,
            &WireFrame::JoinAck {
                cluster_id: node.cluster_id.clone(),
                negotiated_version,
                capabilities_bits: negotiated_caps,
                config_version: live_cfg_ver,
                role: node.role,
                voters: node.membership.voters_for_shard(0),
                shard_voters: node.membership.shard_voters_snapshot(),
                leader_hints: known_leaders_snapshot(&node),
                peers: node.membership.snapshot(),
                incarnation: me.incarnation,
                state: me.state,
                zone: me.zone,
            },
            negotiated_version,
            node.max_frame_bytes,
        ),
    )
    .await
    .map_err(|_| ClusterError::Unknown)??;
    drop(handshake_permit);

    // Coordinate registration under per-peer dial lock with deterministic simultaneous-dial
    // tie-break: when an active connection already exists for the same peer and `self < peer_id`,
    // our outbound dial wins; otherwise the inbound connection replaces cleanly.
    let (conn_id, control_rx, bulk_rx, evict_rx) = {
        let lock = peer_dial_lock(&node, peer_id);
        let _dial_guard = lock.lock().await;
        let keep_existing_outbound = !peer_boot_advanced && node.worker.node < peer_id && {
            let peers = node.peers.read().unwrap_or_else(PoisonError::into_inner);
            peers.get(&peer_id).is_some_and(|p| {
                !p.is_closed() && p.addr == peer_addr && p.negotiated_version == negotiated_version
            })
        };
        if keep_existing_outbound {
            let _ = timeout(Duration::from_millis(100), tls_stream.shutdown()).await;
            return Ok(());
        }
        register_peer_channel(
            &node,
            peer_id,
            peer_addr,
            negotiated_version,
            negotiated_caps,
        )
    };
    let (reader, writer) = split(tls_stream);
    drive_peer_io(
        node,
        peer_id,
        peer_role,
        conn_id,
        negotiated_version,
        control_rx,
        bulk_rx,
        evict_rx,
        reader,
        writer,
        shutdown,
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

#[expect(
    clippy::too_many_lines,
    reason = "single-flight outbound dial, mTLS handshake, version negotiation, and lane setup"
)]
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
        let mut peers = node.peers.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = peers.get(&peer_id) {
            if !existing.is_closed() && existing.addr == addr {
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
    let hs_timeout = node.handshake_timeout;
    // Allow at least 2.5s (bounded by `hs_timeout`) so a single dropped TCP SYN under
    // lossy links survives Linux's 1s `TCP_TIMEOUT_INIT` retransmit timer.
    let connect_timeout = Duration::from_millis(2_500).min(hs_timeout);
    let tcp = timeout(connect_timeout, node.transport.connect(addr))
        .await
        .map_err(|_| ClusterError::Unknown)??;
    let dns_template = node.tls_reloader.server_dns_name();
    let sni = peer_server_name_for_node(&dns_template, peer_id)?;
    let mut tls_stream = timeout(hs_timeout, node.tls_connector.connect(sni, tcp))
        .await
        .map_err(|_| ClusterError::Unknown)??;
    let (_, client_conn) = tls_stream.get_ref();
    let verified = extract_verified_peer_identity(client_conn.peer_certificates())?;
    if verified.node_id != peer_id {
        return Err(ClusterError::Rejected {
            code: "identity_mismatch".into(),
            message: "peer certificate node_id did not match expected peer".into(),
        });
    }
    if let Some(ref cert_cid) = verified.cluster_id
        && cert_cid != &node.cluster_id
    {
        return Err(ClusterError::Rejected {
            code: "foreign_cluster".into(),
            message: "peer certificate cluster_id mismatch".into(),
        });
    }
    let me = node.membership.self_record();
    // Send initial `Hello` at `min_wire_version` (v3 during v3<->v4 rolling upgrades) so both
    // v3-only and v4 listeners parse `Hello` cleanly in 1 RTT and negotiate up to `max_wire_version`!
    let hello_wire_ver = node.min_wire_version;
    let hello_frame = WireFrame::Hello {
        cluster_id: node.cluster_id.clone(),
        node_id: node.worker.node,
        boot_id: node.worker.boot,
        listen_addr: node.listen_addr,
        protocol_version: node.max_wire_version.min(WIRE_VERSION),
        min_supported_version: node.min_wire_version,
        max_supported_version: node.max_wire_version,
        capabilities_bits: node.local_capabilities(),
        config_version: node.config_version,
        role: node.role,
        free_capacity: me.free_capacity,
        capabilities: me.capabilities.clone(),
        incarnation: me.incarnation,
        state: me.state,
        zone: me.zone.clone(),
    };
    timeout(
        hs_timeout,
        write_frame_versioned(
            &mut tls_stream,
            &hello_frame,
            hello_wire_ver,
            node.max_frame_bytes,
        ),
    )
    .await
    .map_err(|_| ClusterError::Unknown)??;
    let (_, join_ack) = timeout(
        hs_timeout,
        read_frame_versioned(&mut tls_stream, node.max_frame_bytes),
    )
    .await
    .map_err(|_| ClusterError::Unknown)??;
    let (peer_role, negotiated_version, negotiated_caps) =
        process_join_ack(node, &verified, join_ack)?;
    let _ = node.membership.mark_alive(peer_id);
    clear_peer_suspicion_and_backoff(node, peer_id);

    let (reader, writer) = split(tls_stream);
    let (conn_id, control_rx, bulk_rx, evict_rx) =
        register_peer_channel(node, peer_id, addr, negotiated_version, negotiated_caps);
    // If Hello was framed in v3-compat mode while peer negotiated v4, immediately push our
    // v4 self_record (`incarnation`, `state`, `zone`) on the newly established v4 channel.
    if hello_wire_ver < 4 && negotiated_version >= 4 {
        let tx = node
            .peers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&peer_id)
            .map(|p| p.control_tx.clone());
        if let Some(control_tx) = tx {
            let _ = control_tx.try_send(WireFrame::SwimGossip {
                peers: vec![me],
                shard_voters: BTreeMap::new(),
                leader_hints: BTreeMap::new(),
            });
        }
    }
    let node_ref = Arc::clone(node);
    let sd = node.shutdown_tx.subscribe();
    tokio::spawn(async move {
        drive_peer_io(
            node_ref,
            peer_id,
            peer_role,
            conn_id,
            negotiated_version,
            control_rx,
            bulk_rx,
            evict_rx,
            reader,
            writer,
            sd,
        )
        .await;
    });
    Ok(())
}

type PeerChannelParts = (
    u64,
    mpsc::Receiver<WireFrame>,
    mpsc::Receiver<WireFrame>,
    watch::Receiver<bool>,
);

fn register_peer_channel(
    node: &NodeInner,
    peer_id: NodeId,
    addr: SocketAddr,
    negotiated_version: u16,
    negotiated_caps: u64,
) -> PeerChannelParts {
    let conn_id = node.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (control_tx, control_rx) = mpsc::channel::<WireFrame>(CONTROL_LANE_CAPACITY);
    let (bulk_tx, bulk_rx) = mpsc::channel::<WireFrame>(BULK_LANE_CAPACITY);
    let (evict_tx, evict_rx) = watch::channel(false);
    let displaced = node
        .peers
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            peer_id,
            PeerTx {
                conn_id,
                addr,
                negotiated_version,
                negotiated_caps,
                control_tx,
                bulk_tx,
                evict_tx,
            },
        );
    if let Some(old) = displaced {
        let _ = old.evict_tx.send(true);
    }
    (conn_id, control_rx, bulk_rx, evict_rx)
}

async fn drop_stale_peer_connection(node: &Arc<NodeInner>, peer_id: NodeId, new_addr: SocketAddr) {
    let lock = peer_dial_lock(node, peer_id);
    let _dial_guard = lock.lock().await;
    let stale = {
        let mut peers = node.peers.write().unwrap_or_else(PoisonError::into_inner);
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

fn process_join_ack(
    node: &NodeInner,
    verified: &PeerCertIdentity,
    reply: WireFrame,
) -> Result<(NodeRole, u16, u64), ClusterError> {
    match reply {
        WireFrame::JoinAck {
            cluster_id,
            negotiated_version,
            capabilities_bits,
            config_version,
            role,
            voters,
            shard_voters,
            leader_hints,
            peers,
            ..
        } => {
            if let Some(cert_role) = verified.role
                && cert_role != role
            {
                return Err(ClusterError::Rejected {
                    code: "role_mismatch".into(),
                    message: "JoinAck role did not match verified certificate role".into(),
                });
            }
            if cluster_id != node.cluster_id
                || negotiated_version < node.min_wire_version
                || negotiated_version > node.max_wire_version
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
                    && node.has_shard(shard)
                    && *s_voters != node.membership.voters_for_shard(shard)
                {
                    return Err(ClusterError::Rejected {
                        code: "config_mismatch".into(),
                        message: format!("initial voter mismatch for shard {shard}"),
                    });
                }
            }
            if role == NodeRole::Voter {
                if !node.has_shard(0) {
                    let _ = node
                        .membership
                        .merge_shard_voters(0, config_version, voters);
                }
                for (shard, (ver, s_voters)) in shard_voters {
                    if !node.has_shard(shard) && VoterConfig::is_valid_group(&s_voters) {
                        let _ = node.membership.merge_shard_voters(shard, ver, s_voters);
                    }
                }
                merge_leader_hints(node, leader_hints);
            }
            for peer in peers {
                merge_peer_and_invalidate_rebooted_leader(node, peer);
            }
            let version_cap_mask = if negotiated_version <= 3 {
                V3_WIRE_CAPABILITIES
            } else {
                node.local_capabilities()
            };
            let caps = if negotiated_version >= 4 {
                (capabilities_bits & version_cap_mask) | WIRE_CAP_WIRE_V4
            } else {
                capabilities_bits & version_cap_mask
            };
            Ok((role, negotiated_version, caps))
        }
        WireFrame::Reject { code, message } => Err(ClusterError::Rejected { code, message }),
        _ => Err(ClusterError::Rejected {
            code: "unexpected_reply".into(),
            message: "expected JoinAck".into(),
        }),
    }
}

fn is_peer_connected(node: &NodeInner, peer_id: NodeId) -> bool {
    node.peers
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&peer_id)
}

fn remove_peer_if_same(node: &NodeInner, peer_id: NodeId, conn_id: u64) {
    let removed = {
        let mut guard = node.peers.write().unwrap_or_else(PoisonError::into_inner);
        if guard.get(&peer_id).is_some_and(|p| p.conn_id == conn_id) {
            guard.remove(&peer_id);
            true
        } else {
            false
        }
    };
    if removed {
        node.known_leaders
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, leader| *leader != peer_id);
    }
}

fn fail_rpc_waiters_for_conn(node: &NodeInner, peer_id: NodeId, conn_id: u64) {
    let mut waiters = node
        .rpc_waiters
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    waiters.retain(|&(p, c, _), _| !(p == peer_id && c == conn_id));
}

fn fail_one_rpc_waiter(
    node: &NodeInner,
    peer_id: NodeId,
    conn_id: u64,
    req_id: u64,
    code: &str,
    message: String,
) {
    let waiter = node
        .rpc_waiters
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&(peer_id, conn_id, req_id));
    if let Some(tx) = waiter {
        let _ = tx.send(RpcResult::Error {
            code: code.to_owned(),
            message,
        });
    }
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "peer connection driver owns negotiated wire version, priority lanes, split halves, graceful TLS shutdown, and eviction"
)]
async fn drive_peer_io<R, W>(
    node: Arc<NodeInner>,
    peer_id: NodeId,
    peer_role: NodeRole,
    conn_id: u64,
    negotiated_version: u16,
    mut control_rx: mpsc::Receiver<WireFrame>,
    mut bulk_rx: mpsc::Receiver<WireFrame>,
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
    let mut writer_evict = evict_rx.clone();
    let mut writer_shutdown = shutdown.clone();
    let mut writer_task = tokio::spawn(async move {
        let mut write_buf = Vec::with_capacity(8192);
        loop {
            if *writer_shutdown.borrow()
                || *writer_evict.borrow()
                || is_blocked(&writer_node, peer_id)
            {
                break;
            }
            let first = tokio::select! {
                biased;
                _ = writer_shutdown.changed() => break,
                () = wait_evicted(&mut writer_evict) => break,
                msg = control_rx.recv() => match msg {
                    Some(f) => f,
                    None => break,
                },
                msg = bulk_rx.recv() => match msg {
                    Some(f) => f,
                    None => break,
                },
            };
            if is_blocked(&writer_node, peer_id) {
                break;
            }
            write_buf.clear();
            if let Err(err) =
                encode_frame_into_versioned(&first, negotiated_version, max_bytes, &mut write_buf)
            {
                warn!(peer_id, negotiated_version, error = %err, "dropped unencodable outbound wire frame");
                if let WireFrame::RpcRequest { req_id, .. } = first {
                    fail_one_rpc_waiter(
                        &writer_node,
                        peer_id,
                        conn_id,
                        req_id,
                        "wire_encode_error",
                        err.to_string(),
                    );
                }
                continue;
            }
            // Coalesce additional ready frames (strictly prioritizing control_rx over bulk_rx)
            // into a single TLS record write + flush syscall.
            let mut frames = 1_usize;
            while frames < MAX_COALESCED_WRITE_FRAMES && write_buf.len() < MAX_COALESCED_WRITE_BYTES
            {
                let next = match control_rx.try_recv() {
                    Ok(f) => f,
                    Err(_) => match bulk_rx.try_recv() {
                        Ok(f) => f,
                        Err(_) => break,
                    },
                };
                match encode_frame_into_versioned(
                    &next,
                    negotiated_version,
                    max_bytes,
                    &mut write_buf,
                ) {
                    Ok(()) => frames += 1,
                    Err(err) => {
                        warn!(peer_id, negotiated_version, error = %err, "dropped unencodable coalesced outbound wire frame");
                        if let WireFrame::RpcRequest { req_id, .. } = next {
                            fail_one_rpc_waiter(
                                &writer_node,
                                peer_id,
                                conn_id,
                                req_id,
                                "wire_encode_error",
                                err.to_string(),
                            );
                        }
                    }
                }
            }
            if !timeout(WRITE_FRAME_TIMEOUT, async {
                writer.write_all(&write_buf).await?;
                writer.flush().await
            })
            .await
            .is_ok_and(|res| res.is_ok())
            {
                break;
            }
        }
        let _ = timeout(Duration::from_millis(100), writer.shutdown()).await;
    });
    let peer_rpc_sem = per_peer_rpc_sem(&node, peer_id);
    let peer_control_tx = node
        .peers
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&peer_id)
        .filter(|p| p.conn_id == conn_id)
        .map(|p| p.control_tx.clone());
    run_peer_reader(
        Arc::clone(&node),
        peer_id,
        peer_role,
        conn_id,
        peer_rpc_sem,
        peer_control_tx,
        reader,
        evict_rx,
        shutdown,
    )
    .await;
    remove_peer_if_same(&node, peer_id, conn_id);
    fail_rpc_waiters_for_conn(&node, peer_id, conn_id);
    if timeout(Duration::from_millis(200), &mut writer_task)
        .await
        .is_err()
    {
        writer_task.abort();
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "caches per-peer RPC semaphore and control lane sender across the authenticated reader loop"
)]
async fn run_peer_reader<R>(
    node: Arc<NodeInner>,
    peer_id: NodeId,
    peer_role: NodeRole,
    conn_id: u64,
    peer_rpc_sem: Arc<Semaphore>,
    peer_control_tx: Option<mpsc::Sender<WireFrame>>,
    reader: R,
    mut evict_rx: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin,
{
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    loop {
        if *shutdown.borrow() || *evict_rx.borrow() || is_blocked(&node, peer_id) {
            return;
        }
        let res = tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            () = wait_evicted(&mut evict_rx) => return,
            frame = read_frame_versioned(&mut reader, node.max_frame_bytes) => frame,
        };
        let Ok((_, frame)) = res else {
            return;
        };
        if is_blocked(&node, peer_id) {
            return;
        }
        handle_peer_frame(
            &node,
            peer_id,
            peer_role,
            conn_id,
            &peer_rpc_sem,
            peer_control_tx.as_ref(),
            frame,
        )
        .await;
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
    if let Some(tx) = node.shard_tx(shard) {
        // Non-blocking route prevents one saturated shard from head-of-line blocking other
        // shards sharing this peer TCP/mTLS stream; Multi-Paxos retries / anti-entropy heal drops.
        let _ = tx.try_send(ShardInput::Event(Event::Received { from, message }));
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
    if !node.has_shard(shard) || is_worker_sender(node, from, peer_role) {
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

fn per_peer_rpc_sem(node: &NodeInner, peer: NodeId) -> Arc<Semaphore> {
    if let Some(sem) = node
        .per_peer_rpc_sems
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&peer)
        .cloned()
    {
        return sem;
    }
    let mut guard = node
        .per_peer_rpc_sems
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::clone(
        guard
            .entry(peer)
            .or_insert_with(|| Arc::new(Semaphore::new(PER_PEER_INBOUND_RPCS))),
    )
}

fn should_redirect_to_known_leader(node: &NodeInner, shard: usize, from: NodeId) -> Option<NodeId> {
    if !node.membership.is_voter_for_shard(shard, node.worker.node) {
        return None;
    }
    let leader = node
        .known_leaders
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&shard)
        .copied()?;
    if leader != node.worker.node
        && leader != from
        && !is_blocked(node, leader)
        && is_peer_connected(node, leader)
        && node.membership.is_voter_for_shard(shard, leader)
    {
        Some(leader)
    } else {
        None
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "inline Propose and ProposeOpaque fast paths avoid per-request spawn jitter before falling back to general RPC dispatch"
)]
fn spawn_rpc_handler(
    node: &Arc<NodeInner>,
    from: NodeId,
    peer_rpc_sem: &Arc<Semaphore>,
    cached_control_tx: Option<&mpsc::Sender<WireFrame>>,
    req_id: u64,
    shard: usize,
    body: RpcBody,
) {
    let Ok(global_permit) = Arc::clone(&node.inbound_rpc_sem).try_acquire_owned() else {
        let node_ref = Arc::clone(node);
        tokio::spawn(async move {
            let _ = send_frame_to_peer(
                &node_ref,
                from,
                WireFrame::RpcResponse {
                    req_id,
                    result: RpcResult::Error {
                        code: "overloaded".into(),
                        message: "inbound RPC concurrency limit reached".into(),
                    },
                },
            )
            .await;
        });
        return;
    };
    let Ok(peer_permit) = Arc::clone(peer_rpc_sem).try_acquire_owned() else {
        let node_ref = Arc::clone(node);
        tokio::spawn(async move {
            drop(global_permit);
            let _ = send_frame_to_peer(
                &node_ref,
                from,
                WireFrame::RpcResponse {
                    req_id,
                    result: RpcResult::Error {
                        code: "overloaded".into(),
                        message: "per-peer inbound RPC concurrency limit reached".into(),
                    },
                },
            )
            .await;
        });
        return;
    };
    // Synchronous zero-spawn fast path for forwarded `RpcBody::Propose` and
    // `RpcBody::ProposeOpaque`: push directly onto the shard queue with a direct peer
    // `control_tx` reply handle so committed batch responses coalesce into a single TLS write
    // without per-RPC `tokio::spawn` overhead or wake jitter.
    let peer_control_tx = cached_control_tx.cloned().or_else(|| {
        node.peers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&from)
            .map(|p| p.control_tx.clone())
    });
    match body {
        RpcBody::Propose {
            command,
            deadline_ms,
        } => {
            if let Some(control_tx) = peer_control_tx
                && let Some(tx) = node.shard_tx(shard)
                && let Ok(cmd) = decode_command(&command, DEFAULT_MAX_BYTES)
            {
                let redirect = !cmd.is_reconfiguration()
                    && should_redirect_to_known_leader(node, shard, from).is_some();
                if !redirect {
                    let remote = Box::new(RemoteRpcReply {
                        node: Arc::clone(node),
                        from,
                        shard,
                        req_id,
                        deadline: Instant::now() + rpc_deadline(deadline_ms),
                        control_tx,
                        global_permit,
                        peer_permit,
                    });
                    match tx.try_send(ShardInput::Propose {
                        command: cmd,
                        reply: ProposalReply::RemoteOutcome(remote),
                    }) {
                        Err(mpsc::error::TrySendError::Full(ShardInput::Propose {
                            reply: ProposalReply::RemoteOutcome(remote),
                            ..
                        })) => {
                            let RemoteRpcReply {
                                global_permit: gp,
                                peer_permit: pp,
                                ..
                            } = *remote;
                            let body = RpcBody::Propose {
                                command,
                                deadline_ms,
                            };
                            let node_ref = Arc::clone(node);
                            tokio::spawn(async move {
                                let _permits = (gp, pp);
                                dispatch_rpc_task(&node_ref, from, req_id, shard, body).await;
                            });
                            return;
                        }
                        Err(mpsc::error::TrySendError::Closed(ShardInput::Propose {
                            reply: ProposalReply::RemoteOutcome(remote),
                            ..
                        })) => {
                            remote.deliver(RpcResult::Error {
                                code: "unknown".into(),
                                message: "shard stopped".into(),
                            });
                            return;
                        }
                        Ok(()) | Err(_) => return,
                    }
                }
            }
            let body = RpcBody::Propose {
                command,
                deadline_ms,
            };
            let node_ref = Arc::clone(node);
            tokio::spawn(async move {
                let _permits = (global_permit, peer_permit);
                dispatch_rpc_task(&node_ref, from, req_id, shard, body).await;
            });
        }
        RpcBody::ProposeOpaque {
            namespace,
            payload,
            deadline_ms,
        } => {
            if let Some(control_tx) = peer_control_tx
                && let Some(tx) = node.shard_tx(shard)
                && should_redirect_to_known_leader(node, shard, from).is_none()
            {
                let remote = Box::new(RemoteRpcReply {
                    node: Arc::clone(node),
                    from,
                    shard,
                    req_id,
                    deadline: Instant::now() + rpc_deadline(deadline_ms),
                    control_tx,
                    global_permit,
                    peer_permit,
                });
                match tx.try_send(ShardInput::Propose {
                    command: Command::OpaqueLog { namespace, payload },
                    reply: ProposalReply::RemoteOpaque(remote),
                }) {
                    Err(mpsc::error::TrySendError::Full(ShardInput::Propose {
                        command: Command::OpaqueLog { namespace, payload },
                        reply: ProposalReply::RemoteOpaque(remote),
                    })) => {
                        let RemoteRpcReply {
                            global_permit: gp,
                            peer_permit: pp,
                            ..
                        } = *remote;
                        let body = RpcBody::ProposeOpaque {
                            namespace,
                            payload,
                            deadline_ms,
                        };
                        let node_ref = Arc::clone(node);
                        tokio::spawn(async move {
                            let _permits = (gp, pp);
                            dispatch_rpc_task(&node_ref, from, req_id, shard, body).await;
                        });
                        return;
                    }
                    Err(mpsc::error::TrySendError::Closed(ShardInput::Propose {
                        reply: ProposalReply::RemoteOpaque(remote),
                        ..
                    })) => {
                        remote.deliver(RpcResult::Error {
                            code: "unknown".into(),
                            message: "shard stopped".into(),
                        });
                        return;
                    }
                    Ok(()) | Err(_) => return,
                }
            }
            let body = RpcBody::ProposeOpaque {
                namespace,
                payload,
                deadline_ms,
            };
            let node_ref = Arc::clone(node);
            tokio::spawn(async move {
                let _permits = (global_permit, peer_permit);
                dispatch_rpc_task(&node_ref, from, req_id, shard, body).await;
            });
        }
        other => {
            let node_ref = Arc::clone(node);
            tokio::spawn(async move {
                let _permits = (global_permit, peer_permit);
                dispatch_rpc_task(&node_ref, from, req_id, shard, other).await;
            });
        }
    }
}

async fn dispatch_rpc_task(
    node_ref: &Arc<NodeInner>,
    from: NodeId,
    req_id: u64,
    shard: usize,
    body: RpcBody,
) {
    let result = handle_rpc_request(node_ref, from, shard, body).await;
    if matches!(&result, RpcResult::Error { code, .. } if code == "not_voter") {
        // Push updated voter membership BEFORE the RpcResponse on the ordered TCP
        // stream so the caller learns active voters immediately before failing over.
        let _ = send_frame_to_peer(
            node_ref,
            from,
            WireFrame::SwimGossip {
                peers: node_ref.membership.snapshot(),
                shard_voters: node_ref.membership.shard_voters_snapshot(),
                leader_hints: known_leaders_snapshot(node_ref),
            },
        )
        .await;
    }
    let _ = send_frame_to_peer(node_ref, from, WireFrame::RpcResponse { req_id, result }).await;
}

fn clear_peer_suspicion_and_backoff(node: &NodeInner, peer_id: NodeId) {
    node.swim_suspect_since
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&peer_id);
    node.peer_backoff
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&peer_id);
}

fn record_peer_failure_backoff(node: &NodeInner, peer_id: NodeId) {
    let mut map = node
        .peer_backoff
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let failures = map.get(&peer_id).map_or(0, |(_, f)| *f).saturating_add(1);
    let shift = failures.saturating_sub(1).min(5);
    let delay_ms = 200_u64.saturating_mul(1_u64 << shift).min(5_000);
    map.insert(
        peer_id,
        (Instant::now() + Duration::from_millis(delay_ms), failures),
    );
}

fn is_peer_backed_off(node: &NodeInner, peer_id: NodeId, now: Instant) -> bool {
    node.peer_backoff
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&peer_id)
        .is_some_and(|(until, _)| *until > now)
}

async fn probe_peer_direct(node: &Arc<NodeInner>, target: NodeId, probe_timeout: Duration) -> bool {
    if is_blocked(node, target) {
        return false;
    }
    let seq = node.next_swim_seq.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    node.swim_waiters
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((target, seq), tx);
    let send_ok = timeout(
        probe_timeout,
        send_frame_to_peer(
            node,
            target,
            WireFrame::SwimPing {
                from: node.worker.node,
                seq,
            },
        ),
    )
    .await
    .is_ok_and(|res| res.is_ok());
    if !send_ok {
        node.swim_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(target, seq));
        return false;
    }
    if let Ok(Ok(())) = timeout(probe_timeout, rx).await {
        true
    } else {
        node.swim_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(target, seq));
        false
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "central authenticated peer frame dispatcher for SWIM, consensus packets, and RPCs"
)]
async fn handle_peer_frame(
    node: &Arc<NodeInner>,
    from: NodeId,
    peer_role: NodeRole,
    conn_id: u64,
    peer_rpc_sem: &Arc<Semaphore>,
    peer_control_tx: Option<&mpsc::Sender<WireFrame>>,
    frame: WireFrame,
) {
    // Any authenticated inbound frame proves `from` is alive on the wire: clear local suspicion/backoff.
    let _ = node.membership.mark_alive(from);
    clear_peer_suspicion_and_backoff(node, from);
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
        WireFrame::SwimAck {
            from: ack_from,
            seq,
        } => {
            // Complete direct or indirect probe waiter matching `(ack_from, seq)`.
            let waiter = node
                .swim_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(ack_from, seq));
            if let Some(tx) = waiter {
                let _ = tx.send(());
            }
            if ack_from == from {
                let _ = node.membership.mark_alive(from);
                clear_peer_suspicion_and_backoff(node, from);
            }
        }
        WireFrame::SwimPingReq { target, seq, .. } => {
            if target == node.worker.node || is_blocked(node, target) {
                return;
            }
            let Ok(permit) = Arc::clone(&node.inbound_ping_req_sem).try_acquire_owned() else {
                return;
            };
            let node_ref = Arc::clone(node);
            tokio::spawn(async move {
                let _permit = permit;
                // Genuinely ping `target` and wait for its `SwimAck` before forwarding `SwimAck` back!
                if probe_peer_direct(&node_ref, target, node_ref.swim_probe_timeout).await {
                    let _ = send_frame_to_peer(
                        &node_ref,
                        from,
                        WireFrame::SwimAck { from: target, seq },
                    )
                    .await;
                }
            });
        }
        WireFrame::SwimGossip {
            peers,
            shard_voters,
            leader_hints,
        } => {
            for peer in peers {
                merge_peer_and_invalidate_rebooted_leader(node, peer);
            }
            if !is_worker_sender(node, from, peer_role) {
                for (shard, (ver, voters)) in shard_voters {
                    if !node.has_shard(shard) && VoterConfig::is_valid_group(&voters) {
                        let _ = node.membership.merge_shard_voters(shard, ver, voters);
                    }
                }
                merge_leader_hints(node, leader_hints);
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
        } => spawn_rpc_handler(
            node,
            from,
            peer_rpc_sem,
            peer_control_tx,
            req_id,
            shard,
            body,
        ),
        WireFrame::RpcResponse { req_id, result } => {
            // Strictly match `(authenticated_peer_id, conn_id, req_id)` to prevent cross-peer spoofing.
            let waiter = node
                .rpc_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(from, conn_id, req_id));
            if let Some(tx) = waiter {
                let _ = tx.send(result);
            }
        }
        WireFrame::ReplicaPacket { .. }
        | WireFrame::ReplicaPacketChunk { .. }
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

fn rpc_deadline(deadline_ms: u64) -> Duration {
    if deadline_ms == 0 {
        Duration::from_secs(3)
    } else {
        Duration::from_millis(deadline_ms.clamp(50, 30_000))
    }
}

async fn handle_propose_rpc(
    node: &NodeInner,
    from: NodeId,
    shard: usize,
    command: &[u8],
    deadline_ms: u64,
) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    let Ok(cmd) = decode_command(command, DEFAULT_MAX_BYTES) else {
        return RpcResult::Error {
            code: "bad_request".into(),
            message: "failed to decode Command".into(),
        };
    };
    // Redirect forwarded non-reconfig writes to our known steady leader to prevent multi-voter duels,
    // but only when this node is itself an active voter (evicted voters must return `not_voter`).
    if !cmd.is_reconfiguration()
        && let Some(leader) = should_redirect_to_known_leader(node, shard, from)
    {
        return RpcResult::NotLeader {
            leader_hint: Some(leader),
        };
    }
    let deadline = rpc_deadline(deadline_ms);
    let (reply_tx, reply_rx) = oneshot::channel();
    if !timeout(
        deadline,
        tx.send(ShardInput::Propose {
            command: cmd,
            reply: ProposalReply::Outcome(reply_tx),
        }),
    )
    .await
    .is_ok_and(|res| res.is_ok())
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped or saturated".into(),
        };
    }
    match timeout(deadline, reply_rx).await {
        Ok(Ok(Ok(outcome))) => RpcResult::Outcome(encode_outcome(&outcome)),
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => not_voter_rpc_error(node, shard),
        Ok(Ok(Err(ClusterError::AdmissionBackpressure))) => RpcResult::Error {
            code: "backpressure".into(),
            message: "admission queue saturated".into(),
        },
        Ok(Ok(Err(ClusterError::Overloaded))) => RpcResult::Error {
            code: "overloaded".into(),
            message: "shard pending queue or byte budget saturated".into(),
        },
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "quorum timeout".into(),
        },
    }
}

async fn handle_read_chat_rpc(
    node: &NodeInner,
    from: NodeId,
    shard: usize,
    key: ChatKey,
    deadline_ms: u64,
) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    if let Some(leader) = should_redirect_to_known_leader(node, shard, from) {
        return RpcResult::NotLeader {
            leader_hint: Some(leader),
        };
    }
    let deadline = rpc_deadline(deadline_ms);
    let (reply_tx, reply_rx) = oneshot::channel();
    if !timeout(
        deadline,
        tx.send(ShardInput::ReadChatQuorum {
            key: Some(key),
            reply: reply_tx,
        }),
    )
    .await
    .is_ok_and(|res| res.is_ok())
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped or saturated".into(),
        };
    }
    match timeout(deadline, reply_rx).await {
        Ok(Ok(Ok(view))) => RpcResult::Chat(view),
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => not_voter_rpc_error(node, shard),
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
        RpcBody::Propose {
            command,
            deadline_ms,
        } => handle_propose_rpc(node, from, shard, &command, deadline_ms).await,
        RpcBody::ReadChat {
            bot,
            chat,
            scope,
            deadline_ms,
        } => {
            handle_read_chat_rpc(node, from, shard, ChatKey { bot, chat, scope }, deadline_ms).await
        }
        RpcBody::ProposeOpaque {
            namespace,
            payload,
            deadline_ms,
        } => handle_propose_opaque_rpc(node, from, shard, namespace, payload, deadline_ms).await,
        RpcBody::QueryOpaque {
            request,
            deadline_ms,
        } => handle_query_opaque_rpc(node, from, shard, request, deadline_ms).await,
        RpcBody::FetchSnapshotChunk {
            snapshot_id,
            offset,
            max_bytes,
        } => handle_fetch_snapshot_chunk_rpc(node, shard, snapshot_id, offset, max_bytes),
        RpcBody::ListOwnedChats { owner_node } => {
            handle_list_owned_chats_rpc(node, shard, owner_node).await
        }
        RpcBody::MountShard { voters } => handle_mount_shard_rpc(node, shard, voters).await,
        RpcBody::UnmountShard { remove_files } => {
            handle_unmount_shard_rpc(node, shard, remove_files)
        }
        RpcBody::ExportKeyRange {
            range_lo,
            range_hi,
            chunk_bytes,
        } => handle_export_key_range_rpc(node, shard, &range_lo, &range_hi, chunk_bytes),
        RpcBody::FollowerReadIndex { deadline_ms } => {
            handle_follower_read_index_rpc(node, from, shard, deadline_ms).await
        }
        RpcBody::ShardProgress => handle_shard_progress_rpc(node, shard).await,
    }
}

async fn handle_shard_progress_rpc(node: &NodeInner, shard: usize) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    if tx.send(ShardInput::LocalMeta(reply_tx)).await.is_err() {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped".into(),
        };
    }
    let Ok(Ok((base_slot, last_slot, _, _))) = timeout(Duration::from_secs(2), reply_rx).await
    else {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard progress timed out".into(),
        };
    };
    let applied_slot = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(last_slot, |e| e.applied_slot(shard));
    RpcResult::ShardProgress {
        base_slot,
        last_slot,
        applied_slot,
    }
}

async fn handle_list_owned_chats_rpc(
    node: &NodeInner,
    shard: usize,
    owner_node: NodeId,
) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    if tx
        .send(ShardInput::ListOwnedChats {
            node_id: owner_node,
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
        Ok(Ok(entries)) => RpcResult::OwnedChats(
            entries
                .into_iter()
                .map(|(k, o)| {
                    (
                        k.bot,
                        k.chat,
                        k.scope,
                        o.worker.node,
                        o.worker.boot,
                        o.epoch,
                    )
                })
                .collect(),
        ),
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "list owned chats timed out".into(),
        },
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "shard mount validation, disk/WAL open, opaque engine attach, and voter bootstrap"
)]
async fn handle_mount_shard_rpc(
    node: &Arc<NodeInner>,
    shard: usize,
    voters: Vec<NodeId>,
) -> RpcResult {
    if node.role != NodeRole::Voter {
        return not_voter_rpc_error(node, shard);
    }
    let Ok(shard_id) = u32::try_from(shard) else {
        return RpcResult::Error {
            code: "bad_shard".into(),
            message: "shard id overflows u32".into(),
        };
    };
    if let Some(engine) = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        && let Err(message) = engine.mount_shard_runtime(shard)
    {
        return RpcResult::Error {
            code: "mount_failed".into(),
            message,
        };
    }
    if node.has_shard(shard) {
        return RpcResult::Unit;
    }
    let extra_group_deltas = match node.group_wal {
        Some(ref gwal) => match gwal.replay_shard(shard) {
            Ok(d) => d,
            Err(err) => {
                return RpcResult::Error {
                    code: "mount_failed".into(),
                    message: err.to_string(),
                };
            }
        },
        None => Vec::new(),
    };
    let (disk, durable) = match DiskReplicaStore::open_with_group_deltas(
        &node.data_dir,
        shard,
        node.worker.node,
        voters.clone(),
        node.entity_scope,
        node.capacity,
        node.max_attempts,
        false,
        node.fs.clone(),
        &extra_group_deltas,
        node.group_wal.is_some(),
    ) {
        Ok(pair) => pair,
        Err(err) => {
            return RpcResult::Error {
                code: "mount_failed".into(),
                message: err.to_string(),
            };
        }
    };
    let replica = Replica::open_with_config(node.worker, durable, node.replica_config);
    if let Some(engine) = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        let already_applied = engine.applied_slot(shard);
        let base_slot = replica.base_slot();
        if base_slot <= already_applied {
            for (idx, cmd) in replica.log().iter().enumerate() {
                let slot = base_slot.saturating_add(idx as u64).saturating_add(1);
                if slot > already_applied {
                    match apply_opaque_command(engine.as_ref(), shard, slot, cmd) {
                        Ok(_) => {}
                        Err(OpaqueApplyError::SlotGap { .. }) => break,
                        Err(OpaqueApplyError::Storage(message)) => {
                            return RpcResult::Error {
                                code: "mount_failed".into(),
                                message,
                            };
                        }
                    }
                }
            }
        }
    }
    {
        let mut cat = node
            .shard_catalog
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cat.shards.insert(shard_id, voters);
        if let Err(err) = cat.save(&node.data_dir, node.worker.node, node.fs.as_deref()) {
            return RpcResult::Error {
                code: "mount_failed".into(),
                message: err.to_string(),
            };
        }
    }
    let cfg_ver = replica.config_version();
    let all_voters = replica.config().all_voters();
    let disk = Arc::new(disk);
    let (tx, rx) = mpsc::channel(1024);
    node.shard_disks
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(shard, Arc::clone(&disk));
    node.shards
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(shard, tx);
    node.membership.set_shard_voters(shard, cfg_ver, all_voters);
    let node_ref = Arc::clone(node);
    let sd = node.shutdown_tx.subscribe();
    tokio::spawn(run_voter_shard(node_ref, shard, replica, disk, rx, sd));
    broadcast_gossip_now(node).await;
    RpcResult::Unit
}

fn handle_unmount_shard_rpc(node: &NodeInner, shard: usize, remove_files: bool) -> RpcResult {
    let removed_tx = node
        .shards
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&shard);
    let _ = node
        .shard_disks
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&shard);
    node.known_leaders
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&shard);
    if let Ok(shard_id) = u32::try_from(shard) {
        let mut cat = node
            .shard_catalog
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if cat.shards.remove(&shard_id).is_some() {
            let _ = cat.save(&node.data_dir, node.worker.node, node.fs.as_deref());
        }
    }
    if let Some(tx) = removed_tx {
        let _ = tx.try_send(ShardInput::Shutdown);
    }
    if let Some(engine) = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        let _ = engine.unmount_shard_runtime(shard);
    }
    if remove_files {
        DiskReplicaStore::remove_shard_files(
            &node.data_dir,
            shard,
            node.worker.node,
            node.fs.as_ref(),
        );
    }
    RpcResult::Unit
}

fn handle_export_key_range_rpc(
    node: &NodeInner,
    shard: usize,
    range_lo: &[u8],
    range_hi: &[u8],
    chunk_bytes: u32,
) -> RpcResult {
    let guard = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(engine) = guard.as_ref() else {
        return RpcResult::Error {
            code: "no_opaque_engine".into(),
            message: "node has no OpaqueStateEngine attached".into(),
        };
    };
    match engine.export_key_range(shard, range_lo, range_hi, chunk_bytes as usize) {
        Ok((base_slot, chunks)) => RpcResult::KeyRangeChunks { base_slot, chunks },
        Err(message) => RpcResult::Error {
            code: "export_range_failed".into(),
            message,
        },
    }
}

async fn handle_follower_read_index_rpc(
    node: &NodeInner,
    from: NodeId,
    shard: usize,
    deadline_ms: u64,
) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    if let Some(leader) = should_redirect_to_known_leader(node, shard, from) {
        return RpcResult::NotLeader {
            leader_hint: Some(leader),
        };
    }
    let deadline = rpc_deadline(deadline_ms);
    let (reply_tx, reply_rx) = oneshot::channel();
    if !timeout(
        deadline,
        tx.send(ShardInput::ReadIndexOnly { reply: reply_tx }),
    )
    .await
    .is_ok_and(|res| res.is_ok())
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped or saturated".into(),
        };
    }
    match timeout(deadline, reply_rx).await {
        Ok(Ok(Ok(at_slot))) => RpcResult::ReadIndex { at_slot },
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => not_voter_rpc_error(node, shard),
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "follower ReadIndex timed out".into(),
        },
    }
}

async fn handle_propose_opaque_rpc(
    node: &NodeInner,
    from: NodeId,
    shard: usize,
    namespace: u64,
    payload: Vec<u8>,
    deadline_ms: u64,
) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    if let Some(leader) = should_redirect_to_known_leader(node, shard, from) {
        return RpcResult::NotLeader {
            leader_hint: Some(leader),
        };
    }
    let deadline = rpc_deadline(deadline_ms);
    let (reply_tx, reply_rx) = oneshot::channel();
    if !timeout(
        deadline,
        tx.send(ShardInput::Propose {
            command: Command::OpaqueLog { namespace, payload },
            reply: ProposalReply::Opaque(reply_tx),
        }),
    )
    .await
    .is_ok_and(|res| res.is_ok())
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped or saturated".into(),
        };
    }
    match timeout(deadline, reply_rx).await {
        Ok(Ok(Ok((slot, payload)))) => RpcResult::Opaque { slot, payload },
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => not_voter_rpc_error(node, shard),
        Ok(Ok(Err(ClusterError::AdmissionBackpressure))) => RpcResult::Error {
            code: "backpressure".into(),
            message: "admission queue saturated".into(),
        },
        Ok(Ok(Err(ClusterError::Overloaded))) => RpcResult::Error {
            code: "overloaded".into(),
            message: "shard pending queue or byte budget saturated".into(),
        },
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "quorum timeout".into(),
        },
    }
}

async fn handle_query_opaque_rpc(
    node: &NodeInner,
    from: NodeId,
    shard: usize,
    request: Vec<u8>,
    deadline_ms: u64,
) -> RpcResult {
    let Some(tx) = node.shard_tx(shard) else {
        return not_voter_rpc_error(node, shard);
    };
    if let Some(leader) = should_redirect_to_known_leader(node, shard, from) {
        return RpcResult::NotLeader {
            leader_hint: Some(leader),
        };
    }
    let deadline = rpc_deadline(deadline_ms);
    let (reply_tx, reply_rx) = oneshot::channel();
    if !timeout(
        deadline,
        tx.send(ShardInput::QueryOpaque {
            request,
            reply: reply_tx,
        }),
    )
    .await
    .is_ok_and(|res| res.is_ok())
    {
        return RpcResult::Error {
            code: "unknown".into(),
            message: "shard stopped or saturated".into(),
        };
    }
    match timeout(deadline, reply_rx).await {
        Ok(Ok(Ok(payload))) => RpcResult::Opaque { slot: 0, payload },
        Ok(Ok(Err(ClusterError::NotVoter(_)))) => not_voter_rpc_error(node, shard),
        Ok(Ok(Err(ClusterError::Rejected { code, message }))) => RpcResult::Error { code, message },
        _ => RpcResult::Error {
            code: "unknown".into(),
            message: "opaque read timed out".into(),
        },
    }
}

fn handle_fetch_snapshot_chunk_rpc(
    node: &NodeInner,
    shard: usize,
    snapshot_id: u64,
    offset: u64,
    max_bytes: u32,
) -> RpcResult {
    let guard = node
        .opaque_engine
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(engine) = guard.as_ref() else {
        return RpcResult::Error {
            code: "no_opaque_engine".into(),
            message: "node has no OpaqueStateEngine attached".into(),
        };
    };
    match engine.export_snapshot_chunk(shard, snapshot_id, offset, max_bytes as usize) {
        Ok(chunk) => RpcResult::SnapshotChunk {
            snapshot_id: chunk.snapshot_id,
            base_slot: chunk.base_slot,
            offset: chunk.offset,
            total_bytes: chunk.total_bytes,
            data: chunk.data,
            is_last: chunk.is_last,
        },
        Err(message) => RpcResult::Error {
            code: "snapshot_export_failed".into(),
            message,
        },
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
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&to)
            .map(|p| p.lane_for(&frame).clone());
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
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&to)
            .map(|p| p.lane_for(&frame).clone())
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
        let mut lookups = JoinSet::new();
        for &(peer_id, ref host, port) in &dynamic_seeds {
            let host = host.clone();
            let resolver_ref = Arc::clone(&resolver);
            lookups.spawn(async move {
                let res = resolve_host_port(&host, port, resolver_ref.as_ref()).await;
                (peer_id, host, port, res)
            });
        }
        loop {
            let joined = tokio::select! {
                biased;
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        lookups.abort_all();
                        return;
                    }
                    continue;
                }
                item = lookups.join_next() => match item {
                    Some(j) => j,
                    None => break,
                },
            };
            let Ok((peer_id, host, port, lookup_result)) = joined else {
                continue;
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
                    let node_ref = Arc::clone(&node);
                    tokio::spawn(async move {
                        let _ = ensure_peer_connection(&node_ref, peer_id, new_addr).await;
                    });
                }
                PeerAddrChange::Changed(old_addr) => {
                    debug!(
                        peer_id,
                        old_addr = %old_addr,
                        new_addr = %new_addr,
                        "DNS seed address changed; dropping stale connection and reconnecting"
                    );
                    let node_ref = Arc::clone(&node);
                    tokio::spawn(async move {
                        drop_stale_peer_connection(&node_ref, peer_id, new_addr).await;
                        let _ = ensure_peer_connection(&node_ref, peer_id, new_addr).await;
                    });
                }
            }
        }
    }
}

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

async fn run_swim_probe_target(node: &Arc<NodeInner>, target: NodeId, peers: &[PeerRecord]) {
    if probe_peer_direct(node, target, node.swim_probe_timeout).await {
        let _ = node.membership.mark_alive(target);
        clear_peer_suspicion_and_backoff(node, target);
        return;
    }

    // Indirect SWIM probe: ask up to 3 other Alive peers to probe `target`.
    let helpers: Vec<NodeId> = peers
        .iter()
        .filter(|p| {
            p.node_id != node.worker.node
                && p.node_id != target
                && p.state == PeerState::Alive
                && !is_blocked(node, p.node_id)
        })
        .take(3)
        .map(|p| p.node_id)
        .collect();
    if !helpers.is_empty() {
        let seq = node.next_swim_seq.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        node.swim_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((target, seq), tx);
        for helper in helpers {
            let node_ref = Arc::clone(node);
            tokio::spawn(async move {
                let _ = timeout(
                    node_ref.swim_probe_timeout,
                    send_frame_to_peer(
                        &node_ref,
                        helper,
                        WireFrame::SwimPingReq {
                            from: node_ref.worker.node,
                            target,
                            seq,
                        },
                    ),
                )
                .await;
            });
        }
        let indirect_timeout = node
            .swim_probe_timeout
            .saturating_mul(2)
            .saturating_add(Duration::from_millis(100));
        if timeout(indirect_timeout, rx).await.is_ok_and(|r| r.is_ok()) {
            if node.membership.mark_alive(target).is_some() {
                node.telemetry.record_swim_transition("alive");
                info!(
                    node_id = node.worker.node,
                    peer = target,
                    "SWIM peer recovered Alive"
                );
            }
            clear_peer_suspicion_and_backoff(node, target);
            return;
        }
        node.swim_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(target, seq));
    }

    // Direct and indirect probes failed -> mark Suspect and start suspicion timer.
    if node.membership.mark_suspect(target).is_some() {
        node.telemetry.record_swim_transition("suspect");
        warn!(
            node_id = node.worker.node,
            peer = target,
            "SWIM peer marked Suspect"
        );
    }
    node.swim_suspect_since
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(target)
        .or_insert_with(Instant::now);
    record_peer_failure_backoff(node, target);
}

#[expect(
    clippy::too_many_lines,
    reason = "SWIM suspicion promotion, direct/indirect probing, O(1) fan-out gossip, and read-only shard sync loop"
)]
async fn run_gossip_and_sync_loop(node: Arc<NodeInner>, mut shutdown: watch::Receiver<bool>) {
    let mut rng_state = node.worker.node.wrapping_mul(0x517C_C1B7_2722_0A95)
        ^ node.worker.boot.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut probe_cursor: usize = 0;
    let mut sync_cursor: usize = 0;

    loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            () = sleep(node.swim_probe_interval) => {}
        }
        if *shutdown.borrow() {
            return;
        }

        let now = Instant::now();
        // 1. Promote expired Suspect peers to Dead.
        let expired_suspects: Vec<NodeId> = {
            let mut suspect_map = node
                .swim_suspect_since
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let expired: Vec<NodeId> = suspect_map
                .iter()
                .filter(|(_, since)| {
                    now.saturating_duration_since(**since) >= node.swim_suspicion_timeout
                })
                .map(|(id, _)| *id)
                .collect();
            for id in &expired {
                suspect_map.remove(id);
            }
            expired
        };
        for dead_id in expired_suspects {
            if node.membership.mark_dead(dead_id).is_some() {
                node.telemetry.record_swim_transition("dead");
                warn!(
                    node_id = node.worker.node,
                    peer = dead_id,
                    "SWIM peer promoted to Dead"
                );
            }
        }

        let peers = node.membership.snapshot();
        let shard_voters = node.membership.shard_voters_snapshot();
        let leader_hints = known_leaders_snapshot(&node);
        let remote_peers: Vec<PeerRecord> = peers
            .iter()
            .filter(|p| p.node_id != node.worker.node)
            .cloned()
            .collect();

        // 2. Run one SWIM direct/indirect probe on a rotating eligible target (non-blocking).
        if !remote_peers.is_empty() {
            let idx = probe_cursor % remote_peers.len();
            probe_cursor = probe_cursor.wrapping_add(1);
            let target = &remote_peers[idx];
            if !is_blocked(&node, target.node_id)
                && (!matches!(target.state, PeerState::Dead | PeerState::Draining)
                    || !is_peer_backed_off(&node, target.node_id, now))
            {
                let node_ref = Arc::clone(&node);
                let target_id = target.node_id;
                let peers_copy = peers.clone();
                tokio::spawn(async move {
                    run_swim_probe_target(&node_ref, target_id, &peers_copy).await;
                });
            }
        }

        // 3. O(1) randomized fan-out gossip (`swim_gossip_fanout` random peers per cycle) with
        //    non-blocking sends and exponential backoff on unreachable peers.
        let mut gossip_pool: Vec<NodeId> = remote_peers
            .iter()
            .filter(|p| {
                !is_blocked(&node, p.node_id)
                    && (!matches!(p.state, PeerState::Dead | PeerState::Draining)
                        || !is_peer_backed_off(&node, p.node_id, now))
            })
            .map(|p| p.node_id)
            .collect();
        let fanout = node.swim_gossip_fanout.min(gossip_pool.len());
        for i in 0..fanout {
            let rem = gossip_pool.len() - i;
            let pick = i + usize::try_from(xorshift64(&mut rng_state) % (rem as u64)).unwrap_or(0);
            gossip_pool.swap(i, pick);
            let peer_id = gossip_pool[i];
            let node_ref = Arc::clone(&node);
            let frame = WireFrame::SwimGossip {
                peers: peers.clone(),
                shard_voters: shard_voters.clone(),
                leader_hints: leader_hints.clone(),
            };
            tokio::spawn(async move {
                // Local channel enqueue of `SwimGossip` is NOT an end-to-end liveness proof:
                // NEVER call `clear_peer_suspicion_and_backoff` here! Only real inbound frames,
                // `SwimAck`, or a fresh mTLS handshake may clear suspicion.
                if !timeout(
                    node_ref.swim_probe_timeout,
                    send_frame_to_peer(&node_ref, peer_id, frame),
                )
                .await
                .is_ok_and(|res| res.is_ok())
                {
                    record_peer_failure_backoff(&node_ref, peer_id);
                    if node_ref.membership.mark_suspect(peer_id).is_some() {
                        node_ref.telemetry.record_swim_transition("suspect");
                        warn!(
                            node_id = node_ref.worker.node,
                            peer = peer_id,
                            "SWIM gossip send failed; peer marked Suspect"
                        );
                    }
                    node_ref
                        .swim_suspect_since
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .entry(peer_id)
                        .or_insert_with(Instant::now);
                }
            });
        }

        // Staggered jittered read-only anti-entropy sync (zero WAL writes on idle clusters,
        // avoiding a 256-shard thundering herd every probe interval).
        let shard_txs = node.shard_txs();
        if !shard_txs.is_empty() {
            let batch = if shard_txs.len() <= 8 {
                shard_txs.len().min(4)
            } else {
                (shard_txs.len() / 6).max(4)
            };
            let jitter = usize::try_from(xorshift64(&mut rng_state) % 2).unwrap_or(0);
            let start = sync_cursor.wrapping_add(jitter) % shard_txs.len();
            sync_cursor = sync_cursor.wrapping_add(batch) % shard_txs.len();
            for offset in 0..batch {
                let tx = &shard_txs[(start + offset) % shard_txs.len()];
                let _ = tx.try_send(ShardInput::Event(Event::Sync));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::encode_frame;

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
