//! Live Tokio TCP + mutual TLS cluster node (`S6`, `R5`, `R6`).
//!
//! Runs real `Replica` instances backed by `fsync`ed [`DiskReplicaStore`] files on
//! voting nodes, non-voting worker processes (`NodeRole::Worker`), SWIM peer discovery,
//! periodic `Sync`/`Barrier` recovery, and live cross-process actor handoff.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::future::Future;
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
    Action, ChatKey, Command, Event, Message, NodeId, Outcome, Owner, Replica, Worker,
};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, split};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::debug;

use crate::disk::{DiskCrashPoint, DiskError, DiskReplicaStore};
use crate::placement::{Membership, NodeRole, PeerRecord, PeerState};
use crate::tls::{
    NodeTlsMaterial, TlsError, build_client_config, build_server_config, extract_verified_node_id,
    peer_server_name,
};
use crate::wire::{
    DEFAULT_MAX_FRAME_BYTES, RpcBody, RpcResult, WIRE_VERSION, WireChatView, WireError, WireFrame,
    read_frame, write_frame,
};

const TICK_MS: u64 = 25;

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
    /// Proposal timed out or lost quorum; caller MUST resolve by original identity (`AC-S6.2`).
    #[error("uncertain outcome (timeout or lost quorum)")]
    Unknown,
    /// Requested shard is not configured on this node.
    #[error("unknown shard {0}")]
    UnknownShard(usize),
    /// Local admission queue headroom is saturated (control/completion commands remain unaffected).
    #[error("admission queue saturated")]
    AdmissionBackpressure,
    /// Replica halted due to disk failure or node shutdown.
    #[error("cluster node halted")]
    Halted,
    /// Schema mismatch during live handoff triggered `Abort` (`AC-R6.3`).
    #[error("handoff aborted due to incompatible schema")]
    HandoffAborted,
}

/// Startup configuration for one [`ClusterNode`].
#[derive(Clone, Debug)]
pub struct NodeConfig {
    /// Logical cluster identifier checked during every mTLS handshake.
    pub cluster_id: String,
    /// Persistent numeric node ID (must match the node's X.509 certificate).
    pub node_id: NodeId,
    /// Voter vs non-voting worker role.
    pub role: NodeRole,
    /// Fixed voting trio for hosted partitions.
    pub voters: [NodeId; 3],
    /// Shard indices hosted by this node (empty allowed for workers).
    pub shards: Vec<usize>,
    /// True for entity-scoped receipts (`DM3`); false for Telegram bot-wide receipts.
    pub entity_scope: bool,
    /// Per-chat inbox capacity in `relega-cluster`.
    pub capacity: usize,
    /// Retry budget per inbox head in `relega-cluster`.
    pub max_attempts: u32,
    /// Configuration version verified on every peer handshake and packet.
    pub config_version: u64,
    /// Local TCP bind address (use `127.0.0.1:0` for ephemeral test ports).
    pub listen_addr: SocketAddr,
    /// Initial seed peers `(node_id, addr)` for discovery.
    pub seeds: Vec<(NodeId, SocketAddr)>,
    /// Directory storing real voter images and persistent `boot_id`.
    pub data_dir: PathBuf,
    /// Reject startup if an expected voter image is missing (`AC-S6.4`).
    pub require_existing_disk: bool,
    /// Maximum wire frame payload bytes accepted before allocating.
    pub max_frame_bytes: usize,
    /// Reserved limit for concurrent pending `Admit` proposals per shard (control commands bypass).
    pub max_pending_admits: usize,
    /// Capabilities advertised in `Hello` / SWIM gossip.
    pub capabilities: Vec<String>,
    /// Mutual TLS certificates and private key for this node.
    pub tls: NodeTlsMaterial,
}

impl NodeConfig {
    /// Build a standard voter configuration with sensible defaults.
    pub fn voter(
        cluster_id: impl Into<String>,
        node_id: NodeId,
        voters: [NodeId; 3],
        data_dir: PathBuf,
        tls: NodeTlsMaterial,
    ) -> Self {
        Self {
            cluster_id: cluster_id.into(),
            node_id,
            role: NodeRole::Voter,
            voters,
            shards: vec![0],
            entity_scope: true,
            capacity: 16,
            max_attempts: 3,
            config_version: 1,
            listen_addr: "127.0.0.1:0".parse().expect("loopback"),
            seeds: Vec::new(),
            data_dir,
            require_existing_disk: false,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            max_pending_admits: 64,
            capabilities: vec!["profile/v1".into()],
            tls,
        }
    }

    /// Build a non-voting worker configuration (`NodeRole::Worker`).
    pub fn worker(
        cluster_id: impl Into<String>,
        node_id: NodeId,
        voters: [NodeId; 3],
        data_dir: PathBuf,
        tls: NodeTlsMaterial,
    ) -> Self {
        Self {
            role: NodeRole::Worker,
            shards: Vec::new(),
            ..Self::voter(cluster_id, node_id, voters, data_dir, tls)
        }
    }
}

enum ShardInput {
    Event(Event),
    Propose {
        command: Command,
        reply: oneshot::Sender<Result<Outcome, ClusterError>>,
    },
    BackgroundBarrier,
    RetryActive,
    ReadChat {
        key: ChatKey,
        reply: oneshot::Sender<Option<WireChatView>>,
    },
    LogLen(oneshot::Sender<usize>),
}

struct PendingProposal {
    command: Command,
    reply: Option<oneshot::Sender<Result<Outcome, ClusterError>>>,
}

struct PeerTx {
    conn_id: u64,
    tx: mpsc::Sender<WireFrame>,
}

struct NodeInner {
    cluster_id: String,
    worker: Worker,
    role: NodeRole,
    voters: [NodeId; 3],
    config_version: u64,
    max_frame_bytes: usize,
    max_pending_admits: usize,
    listen_addr: SocketAddr,
    membership: Membership,
    tls_acceptor: TlsAcceptor,
    tls_connector: TlsConnector,
    server_dns_name: String,
    shards: BTreeMap<usize, mpsc::Sender<ShardInput>>,
    peers: Mutex<BTreeMap<NodeId, PeerTx>>,
    dial_locks: Mutex<BTreeMap<NodeId, Arc<AsyncMutex<()>>>>,
    next_conn_id: AtomicU64,
    rpc_waiters: Mutex<BTreeMap<u64, oneshot::Sender<RpcResult>>>,
    next_rpc_id: AtomicU64,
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
    /// binding its listener, and connecting to configured seeds.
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

        let membership = build_initial_membership(&config, boot, listen_addr);
        let (shard_handles, shard_runners) = bootstrap_shards(&config, worker)?;

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let inner = Arc::new(NodeInner {
            cluster_id: config.cluster_id,
            worker,
            role: config.role,
            voters: config.voters,
            config_version: config.config_version,
            max_frame_bytes: config.max_frame_bytes,
            max_pending_admits: config.max_pending_admits.max(1),
            listen_addr,
            membership,
            tls_acceptor: TlsAcceptor::from(server_cfg),
            tls_connector: TlsConnector::from(client_cfg),
            server_dns_name: config.tls.server_dns_name,
            shards: shard_handles,
            peers: Mutex::new(BTreeMap::new()),
            dial_locks: Mutex::new(BTreeMap::new()),
            next_conn_id: AtomicU64::new(1),
            rpc_waiters: Mutex::new(BTreeMap::new()),
            next_rpc_id: AtomicU64::new(1),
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
            let sd = shutdown_rx;
            tasks.spawn(run_gossip_and_sync_loop(node, sd));
        }

        let handle = Self {
            inner,
            tasks: Arc::new(Mutex::new(tasks)),
        };

        // Kick off initial seed handshakes immediately.
        for &(peer_id, addr) in &config.seeds {
            if peer_id != handle.node_id() {
                let _ = handle.connect_peer(peer_id, addr).await;
            }
        }

        Ok(handle)
    }

    /// Persistent node ID.
    pub fn node_id(&self) -> NodeId {
        self.inner.worker.node
    }

    /// Current `(node, boot)` worker incarnation.
    pub fn worker(&self) -> Worker {
        self.inner.worker
    }

    /// Bound TCP+mTLS socket address.
    pub fn listen_addr(&self) -> SocketAddr {
        self.inner.listen_addr
    }

    /// Snapshot of SWIM membership directory.
    pub fn peers(&self) -> Vec<PeerRecord> {
        self.inner.membership.snapshot()
    }

    /// Immutable configured voting triple.
    pub fn voters(&self) -> [NodeId; 3] {
        self.inner.voters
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
        // Drop cached outbound connections to blocked peers so packets immediately stop flowing.
        let mut peers = self
            .inner
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for id in blocked {
            peers.remove(id);
        }
    }

    /// Fault-injection switch dropping outgoing `Message::Learn` packets (for `AC-S6.1`).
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
        self.inner.membership.merge_peer(PeerRecord {
            node_id: peer_id,
            boot_id: 0,
            addr,
            role: if self.inner.voters.contains(&peer_id) {
                NodeRole::Voter
            } else {
                NodeRole::Worker
            },
            state: PeerState::Alive,
            incarnation: 0,
            free_capacity: 100,
            capabilities: Vec::new(),
        });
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
        if let Some(tx) = self.inner.shards.get(&shard) {
            let (reply_tx, reply_rx) = oneshot::channel();
            tx.send(ShardInput::Propose {
                command,
                reply: reply_tx,
            })
            .await
            .map_err(|_| ClusterError::Halted)?;
            return match timeout(deadline, reply_rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err(ClusterError::Halted),
                Err(_) => Err(ClusterError::Unknown),
            };
        }
        // Non-voting worker or remote shard -> forward RPC over mTLS to a reachable voter.
        let bytes = encode_command(&command);
        let result = self
            .call_voter_rpc(shard, RpcBody::Propose { command: bytes }, deadline)
            .await?;
        match result {
            RpcResult::Outcome(raw) => decode_outcome(&raw)
                .map_err(|e| ClusterError::Wire(WireError::Decode(format!("{e:?}")))),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Chat(_) => Err(ClusterError::Unknown),
        }
    }

    /// Execute a quorum `Barrier` on `shard` and return the committed state of `key`.
    pub async fn read_chat_quorum(
        &self,
        shard: usize,
        key: ChatKey,
        deadline: Duration,
    ) -> Result<Option<WireChatView>, ClusterError> {
        if let Some(tx) = self.inner.shards.get(&shard) {
            let _ = self.propose(shard, Command::Barrier, deadline).await?;
            let (reply_tx, reply_rx) = oneshot::channel();
            tx.send(ShardInput::ReadChat {
                key,
                reply: reply_tx,
            })
            .await
            .map_err(|_| ClusterError::Halted)?;
            return reply_rx.await.map_err(|_| ClusterError::Halted);
        }
        let result = self
            .call_voter_rpc(
                shard,
                RpcBody::ReadChat {
                    bot: key.bot,
                    chat: key.chat,
                },
                deadline,
            )
            .await?;
        match result {
            RpcResult::Chat(view) => Ok(view),
            RpcResult::Error { code, .. } if code == "unknown" => Err(ClusterError::Unknown),
            RpcResult::Error { code, message } => Err(ClusterError::Rejected { code, message }),
            RpcResult::Outcome(_) => Err(ClusterError::Unknown),
        }
    }

    /// Inspect local replicated log length for `shard` (voters only).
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

    /// Execute a planned handoff (`Drain` -> read snapshot -> schema check -> `Activate` or `Abort`)
    /// per `distributed-chats.md#handoff` (`AC-R6.1`, `AC-R6.3`).
    pub async fn handoff(
        &self,
        shard: usize,
        key: ChatKey,
        current_owner: Owner,
        target: Worker,
        schema_compatible: impl FnOnce(&[u8]) -> bool,
        deadline: Duration,
    ) -> Result<Owner, ClusterError> {
        let drain_out = self
            .propose(
                shard,
                Command::Drain {
                    key,
                    owner: current_owner,
                    to: target,
                },
                deadline,
            )
            .await?;
        if drain_out != Outcome::Draining {
            return Err(ClusterError::HandoffAborted);
        }
        let view = self
            .read_chat_quorum(shard, key, deadline)
            .await?
            .ok_or(ClusterError::HandoffAborted)?;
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

    async fn call_voter_rpc(
        &self,
        shard: usize,
        body: RpcBody,
        deadline: Duration,
    ) -> Result<RpcResult, ClusterError> {
        let mut last_err = ClusterError::Unknown;
        for voter in self.inner.voters {
            if is_blocked(&self.inner, voter) {
                continue;
            }
            let Some(addr) = self.inner.membership.addr_of(voter) else {
                continue;
            };
            if ensure_peer_connection(&self.inner, voter, addr)
                .await
                .is_err()
            {
                continue;
            }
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
                body: body.clone(),
            };
            if send_frame_to_peer(&self.inner, voter, frame).await.is_err() {
                self.inner
                    .rpc_waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&req_id);
                continue;
            }
            match timeout(deadline, rx).await {
                Ok(Ok(res)) => return Ok(res),
                Ok(Err(_)) => last_err = ClusterError::Unknown,
                Err(_) => {
                    self.inner
                        .rpc_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&req_id);
                    // Request was transmitted over the network; outcome is uncertain.
                    // Never silently re-propose a potentially non-idempotent command to another voter.
                    return Err(ClusterError::Unknown);
                }
            }
        }
        Err(last_err)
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

fn build_initial_membership(config: &NodeConfig, boot: u64, listen_addr: SocketAddr) -> Membership {
    let self_record = PeerRecord {
        node_id: config.node_id,
        boot_id: boot,
        addr: listen_addr,
        role: config.role,
        state: PeerState::Alive,
        incarnation: 1,
        free_capacity: 100,
        capabilities: config.capabilities.clone(),
    };
    let membership = Membership::new(self_record, config.voters);
    for &(peer_id, addr) in &config.seeds {
        if peer_id != config.node_id {
            membership.merge_peer(PeerRecord {
                node_id: peer_id,
                boot_id: 0,
                addr,
                role: if config.voters.contains(&peer_id) {
                    NodeRole::Voter
                } else {
                    NodeRole::Worker
                },
                state: PeerState::Alive,
                incarnation: 0,
                free_capacity: 100,
                capabilities: Vec::new(),
            });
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

fn bootstrap_shards(
    config: &NodeConfig,
    worker: Worker,
) -> Result<(ShardHandles, Vec<ShardRunner>), ClusterError> {
    let mut shard_handles = BTreeMap::new();
    let mut shard_runners = Vec::new();
    if config.role == NodeRole::Voter {
        for &shard in &config.shards {
            let (disk, durable) = DiskReplicaStore::open(
                &config.data_dir,
                shard,
                config.node_id,
                config.voters,
                config.entity_scope,
                config.capacity,
                config.max_attempts,
                config.require_existing_disk,
            )?;
            let replica = Replica::open(worker, durable);
            let (tx, rx) = mpsc::channel(256);
            shard_handles.insert(shard, tx);
            shard_runners.push((shard, replica, Arc::new(disk), rx));
        }
    }
    Ok((shard_handles, shard_runners))
}

fn build_chat_view(replica: &Replica, key: ChatKey) -> Option<WireChatView> {
    replica.machine().chat(key).map(|chat| WireChatView {
        owner: chat.owner.map(|o| (o.worker.node, o.worker.boot, o.epoch)),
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

async fn run_voter_shard(
    node: Arc<NodeInner>,
    shard: usize,
    mut replica: Replica,
    disk: Arc<DiskReplicaStore>,
    mut rx: mpsc::Receiver<ShardInput>,
    mut shutdown: watch::Receiver<bool>,
) {
    let self_tx = node.shards[&shard].clone();
    let mut control_queue: VecDeque<PendingProposal> = VecDeque::new();
    let mut admit_queue: VecDeque<PendingProposal> = VecDeque::new();
    let mut active_proposal: Option<PendingProposal> = None;

    loop {
        if *shutdown.borrow() {
            return;
        }
        let next = tokio::select! {
            biased;
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    return;
                }
                continue;
            }
            item = rx.recv() => item,
        };
        let Some(input) = next else {
            return;
        };

        let Some(actions) = handle_shard_input(
            input,
            &node,
            &mut replica,
            &mut active_proposal,
            &mut control_queue,
            &mut admit_queue,
        ) else {
            continue;
        };

        if process_replica_actions(
            &node,
            shard,
            &disk,
            &self_tx,
            actions,
            &mut active_proposal,
            &mut control_queue,
            &mut admit_queue,
            &mut replica,
        ) {
            return;
        }
    }
}

fn handle_shard_input(
    input: ShardInput,
    node: &NodeInner,
    replica: &mut Replica,
    active_proposal: &mut Option<PendingProposal>,
    control_queue: &mut VecDeque<PendingProposal>,
    admit_queue: &mut VecDeque<PendingProposal>,
) -> Option<Vec<Action>> {
    match input {
        ShardInput::ReadChat { key, reply } => {
            let _ = reply.send(build_chat_view(replica, key));
            None
        }
        ShardInput::LogLen(reply) => {
            let _ = reply.send(replica.log().len());
            None
        }
        ShardInput::Propose { command, reply } => {
            node.last_activity_ms.fetch_add(1, Ordering::Relaxed);
            let is_admit = matches!(command, Command::Admit { .. });
            if is_admit && admit_queue.len() >= node.max_pending_admits {
                let _ = reply.send(Err(ClusterError::AdmissionBackpressure));
                return None;
            }
            let pending = PendingProposal {
                command,
                reply: Some(reply),
            };
            if active_proposal.is_none() {
                let cmd = pending.command.clone();
                *active_proposal = Some(pending);
                Some(replica.step(Event::Propose(cmd)))
            } else {
                if is_admit {
                    admit_queue.push_back(pending);
                } else {
                    control_queue.push_back(pending);
                }
                None
            }
        }
        ShardInput::BackgroundBarrier => {
            if active_proposal.is_none() && control_queue.is_empty() && admit_queue.is_empty() {
                *active_proposal = Some(PendingProposal {
                    command: Command::Barrier,
                    reply: None,
                });
                Some(replica.step(Event::Propose(Command::Barrier)))
            } else {
                None
            }
        }
        ShardInput::RetryActive => {
            let active = active_proposal.as_ref()?;
            if active.reply.as_ref().is_none_or(oneshot::Sender::is_closed) {
                *active_proposal = None;
                let next = pop_next_live_proposal(control_queue, admit_queue)?;
                let cmd = next.command.clone();
                *active_proposal = Some(next);
                Some(replica.step(Event::Propose(cmd)))
            } else {
                let cmd = active.command.clone();
                Some(replica.step(Event::Propose(cmd)))
            }
        }
        ShardInput::Event(ev) => Some(replica.step(ev)),
    }
}

fn dispatch_send_action(
    node: &Arc<NodeInner>,
    shard: usize,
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
    } else {
        let frame = WireFrame::ReplicaPacket {
            shard,
            config_version: node.config_version,
            payload: encode_message(&message),
        };
        let node_ref = Arc::clone(node);
        tokio::spawn(async move {
            let _ = send_frame_to_peer(&node_ref, to, frame).await;
        });
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single-threaded shard driver state transition helper"
)]
fn process_replica_actions(
    node: &Arc<NodeInner>,
    shard: usize,
    disk: &Arc<DiskReplicaStore>,
    self_tx: &mpsc::Sender<ShardInput>,
    mut actions: Vec<Action>,
    active_proposal: &mut Option<PendingProposal>,
    control_queue: &mut VecDeque<PendingProposal>,
    admit_queue: &mut VecDeque<PendingProposal>,
    replica: &mut Replica,
) -> bool {
    let mut queue: VecDeque<Action> = actions.drain(..).collect();
    while let Some(action) = queue.pop_front() {
        match action {
            Action::Persist { id, state } => {
                let crash_point = node
                    .disk_crash
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                let disk_ref = Arc::clone(disk);
                let tx = self_tx.clone();
                tokio::spawn(async move {
                    let res = spawn_blocking(move || disk_ref.persist(&state, crash_point)).await;
                    let ev = match res {
                        Ok(Ok(_)) => Event::Persisted(id),
                        _ => Event::StorageFailed(id),
                    };
                    let _ = tx.send(ShardInput::Event(ev)).await;
                });
            }
            Action::Send { to, message } => {
                dispatch_send_action(node, shard, self_tx, to, message);
            }
            Action::Schedule { id, after } => {
                let tx = self_tx.clone();
                let delay = Duration::from_millis(after.saturating_mul(TICK_MS));
                tokio::spawn(async move {
                    sleep(delay).await;
                    let _ = tx.send(ShardInput::Event(Event::Timeout(id))).await;
                });
            }
            Action::Applied { outcome, local, .. } => {
                if local {
                    if let Some(active) = active_proposal.take()
                        && let Some(reply) = active.reply
                    {
                        let _ = reply.send(Ok(outcome));
                    }
                    if let Some(next) = pop_next_live_proposal(control_queue, admit_queue) {
                        let cmd = next.command.clone();
                        *active_proposal = Some(next);
                        queue.extend(replica.step(Event::Propose(cmd)));
                    }
                }
            }
            Action::Retry(_) => {
                let cancelled = active_proposal
                    .as_ref()
                    .is_none_or(|a| a.reply.as_ref().is_none_or(oneshot::Sender::is_closed));
                if cancelled {
                    *active_proposal = None;
                    if let Some(next) = pop_next_live_proposal(control_queue, admit_queue) {
                        let cmd = next.command.clone();
                        *active_proposal = Some(next);
                        queue.extend(replica.step(Event::Propose(cmd)));
                    }
                } else {
                    let tx = self_tx.clone();
                    tokio::spawn(async move {
                        sleep(Duration::from_millis(TICK_MS * 2)).await;
                        let _ = tx.send(ShardInput::RetryActive).await;
                    });
                }
            }
            Action::Halted => {
                if let Some(active) = active_proposal.take()
                    && let Some(reply) = active.reply
                {
                    let _ = reply.send(Err(ClusterError::Halted));
                }
                for pending in control_queue.drain(..).chain(admit_queue.drain(..)) {
                    if let Some(reply) = pending.reply {
                        let _ = reply.send(Err(ClusterError::Halted));
                    }
                }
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
    node.membership.merge_peer(peer);
    write_frame(
        &mut tls_stream,
        &WireFrame::JoinAck {
            cluster_id: node.cluster_id.clone(),
            config_version: node.config_version,
            voters: node.voters,
            peers: node.membership.snapshot(),
        },
        node.max_frame_bytes,
    )
    .await?;

    let (reader, writer) = split(tls_stream);
    let (conn_id, rx) = register_peer_channel(&node, peer_id);
    drive_peer_io(node, peer_id, conn_id, rx, reader, writer, shutdown).await;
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
    if node
        .peers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&peer_id)
        .is_some_and(|p| !p.tx.is_closed())
    {
        return Ok(());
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
    process_join_ack(
        node,
        read_frame(&mut tls_stream, node.max_frame_bytes).await?,
    )?;

    let (reader, writer) = split(tls_stream);
    let (conn_id, rx) = register_peer_channel(node, peer_id);
    let node_ref = Arc::clone(node);
    let sd = node.shutdown_tx.subscribe();
    tokio::spawn(async move {
        drive_peer_io(node_ref, peer_id, conn_id, rx, reader, writer, sd).await;
    });
    Ok(())
}

fn register_peer_channel(node: &NodeInner, peer_id: NodeId) -> (u64, mpsc::Receiver<WireFrame>) {
    let conn_id = node.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<WireFrame>(256);
    node.peers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(peer_id, PeerTx { conn_id, tx });
    (conn_id, rx)
}

fn process_join_ack(node: &NodeInner, reply: WireFrame) -> Result<(), ClusterError> {
    match reply {
        WireFrame::JoinAck {
            cluster_id,
            config_version,
            voters,
            peers,
        } => {
            if cluster_id != node.cluster_id
                || config_version != node.config_version
                || voters != node.voters
            {
                return Err(ClusterError::Rejected {
                    code: "config_mismatch".into(),
                    message: "remote cluster configuration disagreed with local config".into(),
                });
            }
            for peer in peers {
                node.membership.merge_peer(peer);
            }
            Ok(())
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

async fn drive_peer_io<R, W>(
    node: Arc<NodeInner>,
    peer_id: NodeId,
    conn_id: u64,
    mut rx: mpsc::Receiver<WireFrame>,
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
    run_peer_reader(Arc::clone(&node), peer_id, reader, shutdown).await;
    remove_peer_if_same(&node, peer_id, conn_id);
    // Let writer drain any already-queued frames (like RpcResponse) before closing.
    let _ = timeout(Duration::from_millis(100), writer_task).await;
}

async fn run_peer_reader<R>(
    node: Arc<NodeInner>,
    peer_id: NodeId,
    mut reader: R,
    mut shutdown: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin,
{
    loop {
        if *shutdown.borrow() || is_blocked(&node, peer_id) {
            return;
        }
        let res = tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            frame = read_frame(&mut reader, node.max_frame_bytes) => frame,
        };
        let Ok(frame) = res else {
            return;
        };
        if is_blocked(&node, peer_id) {
            return;
        }
        handle_peer_frame(&node, peer_id, frame).await;
    }
}

async fn handle_peer_frame(node: &Arc<NodeInner>, from: NodeId, frame: WireFrame) {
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
        WireFrame::SwimGossip { peers } => {
            for peer in peers {
                node.membership.merge_peer(peer);
            }
        }
        WireFrame::ReplicaPacket {
            shard,
            config_version,
            payload,
        } => {
            if config_version != node.config_version {
                return;
            }
            let Ok(message) = decode_message(&payload, DEFAULT_MAX_BYTES) else {
                return;
            };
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
                        config_version: node.config_version,
                        payload: encode_message(&pong),
                    },
                )
                .await;
            }
        }
        WireFrame::RpcRequest {
            req_id,
            shard,
            body,
        } => {
            let node_ref = Arc::clone(node);
            tokio::spawn(async move {
                let result = handle_rpc_request(&node_ref, shard, body).await;
                let _ =
                    send_frame_to_peer(&node_ref, from, WireFrame::RpcResponse { req_id, result })
                        .await;
            });
        }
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
        WireFrame::SwimAck { .. }
        | WireFrame::Hello { .. }
        | WireFrame::JoinAck { .. }
        | WireFrame::Reject { .. } => {}
    }
}

async fn handle_rpc_request(node: &Arc<NodeInner>, shard: usize, body: RpcBody) -> RpcResult {
    let Some(tx) = node.shards.get(&shard) else {
        return RpcResult::Error {
            code: "not_voter".into(),
            message: format!("node {} does not host shard {shard}", node.worker.node),
        };
    };
    match body {
        RpcBody::Propose { command } => {
            let Ok(cmd) = decode_command(&command, DEFAULT_MAX_BYTES) else {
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
                Ok(Ok(Ok(outcome))) => RpcResult::Outcome(encode_outcome(outcome)),
                _ => RpcResult::Error {
                    code: "unknown".into(),
                    message: "quorum timeout".into(),
                },
            }
        }
        RpcBody::ReadChat { bot, chat } => {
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
            if !matches!(
                timeout(Duration::from_secs(3), bar_rx).await,
                Ok(Ok(Ok(Outcome::Barrier)))
            ) {
                return RpcResult::Error {
                    code: "unknown".into(),
                    message: "barrier failed".into(),
                };
            }
            let (read_tx, read_rx) = oneshot::channel();
            let _ = tx
                .send(ShardInput::ReadChat {
                    key: ChatKey { bot, chat },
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
        for peer in &peers {
            if peer.node_id == node.worker.node || is_blocked(&node, peer.node_id) {
                continue;
            }
            if send_frame_to_peer(
                &node,
                peer.node_id,
                WireFrame::SwimGossip {
                    peers: peers.clone(),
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
