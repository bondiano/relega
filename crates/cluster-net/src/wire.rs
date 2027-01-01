//! Length-bounded, versioned binary framing (Wire v3) for TCP + mTLS peer connections.
//!
//! Replaces JSON payload expansion with compact raw binary encoding (1× wire size for
//! `ReplicaPacket` / `ReplicaPacketChunk` / RPC payloads), validates magic bytes,
//! protocol version range, and declared payload length BEFORE allocating buffers,
//! supports `N`/`N-1` version & capability negotiation during `Hello`/`JoinAck`, and
//! exposes zero-copy buffer appending (`encode_frame_into`) for coalesced peer writes.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use relega_cluster::NodeId;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::placement::{NodeRole, PeerRecord, PeerState};

/// 4-byte framing magic prefix.
pub const FRAME_MAGIC: [u8; 4] = *b"RLNW";

/// Current peer TCP framing version (v4: v3 rolling-upgrade compatible + `Hello`/`JoinAck`
/// incarnation/state/zone, multi-host shard management RPCs, follower reads, `PreVote`/`LearnRange`).
pub const WIRE_VERSION: u16 = 4;

/// Lowest wire protocol version supported by this binary during rolling upgrades (`v3 <-> v4`).
pub const MIN_SUPPORTED_WIRE_VERSION: u16 = 3;

/// Highest wire protocol version supported by this binary during rolling upgrades (`v3 <-> v4`).
pub const MAX_SUPPORTED_WIRE_VERSION: u16 = 4;

/// Capability bit: compact binary v3 wire framing.
pub const WIRE_CAP_BINARY_V3: u64 = 1 << 0;
/// Capability bit: clock-free quorum `ReadIndex` (zero WAL/fsync reads).
pub const WIRE_CAP_READ_INDEX: u64 = 1 << 1;
/// Capability bit: pipelined Multi-Paxos (`window > 1`).
pub const WIRE_CAP_PIPELINING: u64 = 1 << 2;
/// Capability bit: streaming MVCC chunked snapshots.
pub const WIRE_CAP_STREAM_SNAPSHOT: u64 = 1 << 3;
/// Capability bit: Wire v4 framing (`Hello`/`JoinAck` incarnation/state/zone + `PeerRecord` zone/`addr_epoch`).
pub const WIRE_CAP_WIRE_V4: u64 = 1 << 4;
/// Capability bit: read-only `PreVote` consensus phase.
pub const WIRE_CAP_PRE_VOTE: u64 = 1 << 5;
/// Capability bit: batched `LearnRange` replication.
pub const WIRE_CAP_LEARN_RANGE: u64 = 1 << 6;
/// Capability bit: true follower linearizable `ReadIndex` forwarding.
pub const WIRE_CAP_FOLLOWER_READ: u64 = 1 << 7;
/// Capability bit: authenticated multi-host shard lifecycle & range export RPCs.
pub const WIRE_CAP_SHARD_RPC: u64 = 1 << 8;
/// Capability bit: `Hello` / `JoinAck` carry authoritative SWIM `incarnation`, `state`, and `zone`.
pub const WIRE_CAP_HELLO_INCARNATION: u64 = 1 << 9;
/// Capability bitmask advertised by strict Wire v3 nodes.
pub const V3_WIRE_CAPABILITIES: u64 =
    WIRE_CAP_BINARY_V3 | WIRE_CAP_READ_INDEX | WIRE_CAP_PIPELINING | WIRE_CAP_STREAM_SNAPSHOT;
/// Default wire capabilities advertised in `Hello` / `JoinAck` by Wire v4 nodes.
pub const DEFAULT_WIRE_CAPABILITIES: u64 = V3_WIRE_CAPABILITIES
    | WIRE_CAP_WIRE_V4
    | WIRE_CAP_PRE_VOTE
    | WIRE_CAP_LEARN_RANGE
    | WIRE_CAP_FOLLOWER_READ
    | WIRE_CAP_SHARD_RPC
    | WIRE_CAP_HELLO_INCARNATION;

/// Fixed 11-byte header length (`magic[4] + version[2] + kind[1] + len[4]`).
pub const HEADER_LEN: usize = 11;

/// Default maximum frame payload size (2 MiB).
pub const DEFAULT_MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

const MAX_DECODE_ITEMS: usize = 65_536;

/// Negotiate the highest mutually supported wire version in `[local_min..=local_max]` and
/// `[peer_min..=peer_max]`, returning `None` if ranges do not overlap.
#[must_use]
pub fn negotiate_wire_version(
    local_min: u16,
    local_max: u16,
    peer_min: u16,
    peer_max: u16,
) -> Option<u16> {
    let low = local_min.max(peer_min);
    let high = local_max.min(peer_max);
    (low <= high).then_some(high)
}

/// Errors while reading or writing [`WireFrame`]s.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum WireError {
    /// Connection closed cleanly at a frame boundary.
    #[error("peer closed connection")]
    Closed,
    /// Connection closed mid-frame; partial bytes discarded.
    #[error("truncated frame on disconnect")]
    Truncated,
    /// Underlying TCP/TLS I/O error.
    #[error("wire I/O error: {0}")]
    Io(#[from] io::Error),
    /// Invalid frame magic bytes.
    #[error("invalid wire frame magic")]
    InvalidMagic,
    /// Unsupported wire protocol version.
    #[error("unsupported wire protocol version {0}")]
    UnsupportedVersion(u16),
    /// Declared payload length exceeded configured `max_frame_bytes` prior to allocation.
    #[error("frame length {declared} exceeds limit {limit}")]
    Oversized {
        /// Declared payload byte length from header.
        declared: usize,
        /// Configured limit.
        limit: usize,
    },
    /// Unknown frame kind tag.
    #[error("unknown wire frame tag {0}")]
    UnknownKind(u8),
    /// Malformed payload encoding.
    #[error("wire payload decode error: {0}")]
    Decode(String),
}

/// Logical RPC requests sent over authenticated peer links.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RpcBody {
    /// Propose a serialized `relega_cluster::Command` to `shard`.
    Propose {
        /// Encoded `Command` bytes (`relega_cluster::codec::encode_command`).
        command: Vec<u8>,
        /// Propagated caller deadline in milliseconds (`0` uses server default).
        #[serde(default)]
        deadline_ms: u64,
    },
    /// Read quorum-confirmed state of one chat via `ReadIndex` (zero WAL/fsync).
    ReadChat {
        /// Bot / namespace ID.
        bot: u64,
        /// Chat / entity ID.
        chat: i64,
        /// Optional canonical sub-key within `(bot, chat)`.
        #[serde(default)]
        scope: String,
        /// Propagated caller deadline in milliseconds (`0` uses server default).
        #[serde(default)]
        deadline_ms: u64,
    },
    /// Request capacity reservation on a candidate worker before proposing `Command::Drain`.
    ReserveHandoff {
        /// Bot / namespace ID.
        bot: u64,
        /// Chat / entity ID.
        chat: i64,
        /// Optional canonical sub-key.
        #[serde(default)]
        scope: String,
        /// Optional capability the candidate must advertise.
        required_capability: Option<String>,
        /// Reservation lease TTL in milliseconds.
        ttl_ms: u64,
    },
    /// Verify an existing handoff reservation is still active on the same candidate boot before `Activate`.
    VerifyReservation {
        /// Reservation ID returned by [`RpcResult::Reservation`].
        reservation_id: u64,
        /// Bot / namespace ID bound to this reservation.
        bot: u64,
        /// Chat / entity ID bound to this reservation.
        chat: i64,
        /// Optional canonical sub-key bound to this reservation.
        #[serde(default)]
        scope: String,
        /// Expected candidate `boot_id` to detect mid-handoff candidate restart.
        expected_boot: u64,
    },
    /// Release a previously granted handoff reservation after activation or abort.
    ReleaseHandoff {
        /// Reservation ID returned by [`RpcResult::Reservation`].
        reservation_id: u64,
        /// Bot / namespace ID bound to this reservation.
        bot: u64,
        /// Chat / entity ID bound to this reservation.
        chat: i64,
        /// Optional canonical sub-key bound to this reservation.
        #[serde(default)]
        scope: String,
    },
    /// Propose an opaque log entry (`Command::OpaqueLog`) and return the materialized reply bytes.
    ProposeOpaque {
        /// Application namespace identifier.
        namespace: u64,
        /// Opaque command payload bytes.
        payload: Vec<u8>,
        /// Propagated caller deadline in milliseconds (`0` uses server default).
        #[serde(default)]
        deadline_ms: u64,
    },
    /// Execute a linearizable `ReadIndex`-fenced query against the external opaque state engine.
    QueryOpaque {
        /// Opaque serialized query request bytes.
        request: Vec<u8>,
        /// Propagated caller deadline in milliseconds (`0` uses server default).
        #[serde(default)]
        deadline_ms: u64,
    },
    /// Fetch one bounded streaming chunk of an MVCC snapshot from an external opaque state engine.
    FetchSnapshotChunk {
        /// Sender-scoped snapshot transfer identifier (`0` opens a fresh MVCC snapshot).
        snapshot_id: u64,
        /// Byte offset within the snapshot stream.
        offset: u64,
        /// Maximum chunk payload bytes requested.
        max_bytes: u32,
    },
    /// Wire v4: list `(ChatKey, Owner)` entries owned by `owner_node` on `shard` (used by Worker `graceful_drain`).
    ListOwnedChats {
        /// Owner node ID to filter for.
        owner_node: NodeId,
    },
    /// Wire v4: dynamically mount consensus shard `shard` and its opaque engine on this voter.
    MountShard {
        /// Active voter list for the newly mounted shard.
        voters: Vec<NodeId>,
    },
    /// Wire v4: dynamically detach consensus shard `shard` from this voter (and optionally delete files).
    UnmountShard {
        /// True to delete on-disk consensus & opaque database files after unmounting.
        remove_files: bool,
    },
    /// Wire v4: export a frozen MVCC key range `[range_lo, range_hi)` in bounded chunks.
    ExportKeyRange {
        /// Inclusive lower bound key bytes.
        range_lo: Vec<u8>,
        /// Exclusive upper bound key bytes (empty means unbounded).
        range_hi: Vec<u8>,
        /// Target chunk size in bytes.
        chunk_bytes: u32,
    },
    /// Wire v4: request quorum-confirmed linearizable `ReadIndex` slot from the shard leader
    /// so a follower can serve a local zero-WAL read once `applied_slot >= at_slot`.
    FollowerReadIndex {
        /// Propagated caller deadline in milliseconds (`0` uses server default).
        #[serde(default)]
        deadline_ms: u64,
    },
    /// Wire v4: inspect local shard consensus + opaque engine catch-up progress (used by
    /// Learner catch-up promotion gate and readiness probes).
    ShardProgress,
}

/// Serializable snapshot of one replicated `Chat` returned by [`RpcBody::ReadChat`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireChatView {
    /// Current owner `(node, boot, epoch)` if assigned.
    pub owner: Option<(u64, u64, u64)>,
    /// True if a turn is currently in progress (`running.is_some()`).
    #[serde(default)]
    pub running: bool,
    /// Pending handoff destination `(node, boot)`, if draining.
    #[serde(default)]
    pub draining_to: Option<(u64, u64)>,
    /// Last completed turn sequence.
    pub done: u64,
    /// Committed snapshot bytes.
    pub snapshot: Vec<u8>,
    /// Queued `(update_id, payload)` entries.
    pub inbox: Vec<(i64, Vec<u8>)>,
    /// Unacknowledged outbox intents `(seq, index, payload)`.
    pub outbox: Vec<(u64, usize, Vec<u8>)>,
    /// Retained committed replies indexed by `seq`.
    pub committed: Vec<(u64, Vec<Vec<u8>>)>,
}

/// Response to an [`RpcBody`] request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RpcResult {
    /// Encoded `Outcome` bytes (`relega_cluster::codec::encode_outcome`).
    Outcome(Vec<u8>),
    /// Quorum-confirmed chat state (`None` if chat has no state yet).
    Chat(Option<WireChatView>),
    /// Candidate worker response to [`RpcBody::ReserveHandoff`], [`RpcBody::VerifyReservation`],
    /// or [`RpcBody::ReleaseHandoff`].
    Reservation {
        /// True if capacity was reserved/verified/released for the incoming actor.
        accepted: bool,
        /// Non-zero reservation token when `accepted` is `true`.
        reservation_id: u64,
        /// Authoritative candidate `boot_id` on which this reservation lives.
        #[serde(default)]
        boot_id: u64,
        /// Optional diagnostic refusal reason when `accepted` is `false`.
        reason: Option<String>,
    },
    /// Responder is not the current steady leader; caller should forward directly to `leader_hint`.
    NotLeader {
        /// Advisory steady-state leader node ID if known.
        leader_hint: Option<NodeId>,
    },
    /// Materialized opaque reply payload from [`RpcBody::ProposeOpaque`] or [`RpcBody::QueryOpaque`].
    Opaque {
        /// Committed consensus slot at which this reply was produced (`0` for read-only queries).
        slot: u64,
        /// Serialized application response payload bytes.
        payload: Vec<u8>,
    },
    /// Streamed MVCC snapshot chunk in response to [`RpcBody::FetchSnapshotChunk`].
    SnapshotChunk {
        /// Snapshot transfer identifier.
        snapshot_id: u64,
        /// Committed consensus slot captured by this MVCC snapshot.
        base_slot: u64,
        /// Byte offset of `data` inside the snapshot stream.
        offset: u64,
        /// Total serialized byte length of the snapshot stream.
        total_bytes: u64,
        /// Chunk payload bytes.
        data: Vec<u8>,
        /// True if this chunk completes the snapshot stream.
        is_last: bool,
    },
    /// Wire v4: response to [`RpcBody::ListOwnedChats`] listing `(bot, chat, scope, node, boot, epoch)`.
    OwnedChats(Vec<(u64, i64, String, u64, u64, u64)>),
    /// Wire v4: empty success acknowledgment (used by `MountShard` / `UnmountShard`).
    Unit,
    /// Wire v4: response to [`RpcBody::ExportKeyRange`].
    KeyRangeChunks {
        /// Committed consensus slot captured by the MVCC export.
        base_slot: u64,
        /// Ordered key-range snapshot chunks ready for `ImportRangeChunk`.
        chunks: Vec<Vec<u8>>,
    },
    /// Wire v4: response to [`RpcBody::FollowerReadIndex`].
    ReadIndex {
        /// Quorum-confirmed linearizable commit slot on the shard leader.
        at_slot: u64,
    },
    /// Wire v4: response to [`RpcBody::ShardProgress`].
    ShardProgress {
        /// Compacted snapshot base slot on the responder.
        base_slot: u64,
        /// Highest committed consensus slot durable on the responder.
        last_slot: u64,
        /// Highest slot materialized into the responder's attached `OpaqueStateEngine` (or `last_slot` if none).
        applied_slot: u64,
    },
    /// Explicit error (for example `Unknown` on quorum loss or `NotVoter`).
    Error {
        /// Machine-readable error code (`"unknown"`, `"not_voter"`, `"bad_shard"`, `"bad_request"`).
        code: String,
        /// Safe diagnostic detail.
        message: String,
    },
}

const fn default_hello_incarnation() -> u64 {
    1
}

const fn default_peer_state_alive() -> PeerState {
    PeerState::Alive
}

/// Versioned messages exchanged on mutual-TLS peer TCP links.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireFrame {
    /// Initial handshake verified against the peer's mTLS certificate and cluster config.
    Hello {
        /// Logical cluster identifier.
        cluster_id: String,
        /// Claimed persistent node ID (must match verified mTLS cert).
        node_id: NodeId,
        /// Process incarnation number.
        boot_id: u64,
        /// Peer's advertised listen address.
        listen_addr: SocketAddr,
        /// Preferred wire protocol version (`WIRE_VERSION`).
        protocol_version: u16,
        /// Lowest supported wire protocol version for rolling-upgrade negotiation.
        min_supported_version: u16,
        /// Highest supported wire protocol version for rolling-upgrade negotiation.
        max_supported_version: u16,
        /// Advertised wire capability bitmask (`WIRE_CAP_*`).
        capabilities_bits: u64,
        /// Cluster handshake configuration version (advisory; per-shard versions reconcile via `JoinAck`).
        config_version: u64,
        /// Voter vs non-voting worker role.
        role: NodeRole,
        /// Free capacity hint.
        free_capacity: u32,
        /// Program / codec capabilities.
        capabilities: Vec<String>,
        /// Wire v4: sender's authoritative SWIM incarnation (defaults to `1` on v3 links).
        #[serde(default = "default_hello_incarnation")]
        incarnation: u64,
        /// Wire v4: sender's current SWIM state (defaults to `Alive` on v3 links).
        #[serde(default = "default_peer_state_alive")]
        state: PeerState,
        /// Wire v4: sender's availability zone / rack label (empty on v3 links).
        #[serde(default)]
        zone: String,
    },
    /// Handshake acknowledgment carrying verified cluster config, negotiated version, and known peers.
    JoinAck {
        /// Logical cluster identifier.
        cluster_id: String,
        /// Negotiated wire protocol version for this connection.
        negotiated_version: u16,
        /// Mutually supported capability bitmask.
        capabilities_bits: u64,
        /// Live shard-0 configuration version (at least `NodeConfig.config_version`).
        config_version: u64,
        /// Authenticated remote peer's role (`Voter` vs `Worker`).
        role: NodeRole,
        /// Active partition voter list snapshot (shard 0).
        voters: Vec<NodeId>,
        /// Live per-shard `(config_version, voters)` directory.
        #[serde(default)]
        shard_voters: BTreeMap<usize, (u64, Vec<NodeId>)>,
        /// Advisory per-shard steady-state leader hints.
        #[serde(default)]
        leader_hints: BTreeMap<usize, NodeId>,
        /// Current known peers for transitive discovery.
        peers: Vec<PeerRecord>,
        /// Wire v4: responder's authoritative SWIM incarnation (defaults to `1` on v3 links).
        #[serde(default = "default_hello_incarnation")]
        incarnation: u64,
        /// Wire v4: responder's current SWIM state (defaults to `Alive` on v3 links).
        #[serde(default = "default_peer_state_alive")]
        state: PeerState,
        /// Wire v4: responder's availability zone / rack label (empty on v3 links).
        #[serde(default)]
        zone: String,
    },
    /// Handshake rejection explaining why the connection was denied.
    Reject {
        /// Machine-readable rejection code.
        code: String,
        /// Safe diagnostic message.
        message: String,
    },
    /// SWIM direct liveness ping.
    SwimPing {
        /// Sender node ID.
        from: NodeId,
        /// Probe sequence number.
        seq: u64,
    },
    /// SWIM direct liveness acknowledgment.
    SwimAck {
        /// Responder node ID.
        from: NodeId,
        /// Echoed probe sequence number.
        seq: u64,
    },
    /// SWIM indirect probe request asking a peer to probe `target`.
    SwimPingReq {
        /// Requester node ID.
        from: NodeId,
        /// Suspected target node ID.
        target: NodeId,
        /// Probe sequence number.
        seq: u64,
    },
    /// SWIM peer membership delta or reconciliation payload.
    SwimGossip {
        /// Peer records to merge.
        peers: Vec<PeerRecord>,
        /// Optional per-shard `(config_version, voters)` updates propagated from voters.
        #[serde(default)]
        shard_voters: BTreeMap<usize, (u64, Vec<NodeId>)>,
        /// Advisory per-shard steady-state leader hints.
        #[serde(default)]
        leader_hints: BTreeMap<usize, NodeId>,
    },
    /// Authenticated Paxos / `ReadIndex` / Probe packet routed to `Replica::step`.
    ReplicaPacket {
        /// Partition shard index.
        shard: usize,
        /// Cluster handshake configuration version.
        config_version: u64,
        /// Encoded `relega_cluster::Message` bytes.
        payload: Vec<u8>,
    },
    /// Client/worker RPC request routed to a peer.
    RpcRequest {
        /// Correlation ID scoped to this TCP connection.
        req_id: u64,
        /// Target partition shard.
        shard: usize,
        /// Request body.
        body: RpcBody,
    },
    /// Response to [`WireFrame::RpcRequest`].
    RpcResponse {
        /// Matching correlation ID.
        req_id: u64,
        /// Response payload.
        result: RpcResult,
    },
    /// One chunk of a large encoded [`relega_cluster::Message`] (for example a large
    /// [`relega_cluster::Message::InstallSnapshot`]) split cleanly under `max_frame_bytes`.
    ReplicaPacketChunk {
        /// Sender-unique transfer identifier.
        transfer_id: u64,
        /// Partition shard index.
        shard: usize,
        /// Cluster handshake configuration version.
        config_version: u64,
        /// Zero-based chunk index.
        chunk_index: u32,
        /// Total number of chunks in this transfer.
        total_chunks: u32,
        /// Raw bytes of this chunk.
        data: Vec<u8>,
    },
}

impl WireFrame {
    /// True if this frame belongs on the high-priority control lane (consensus, `ReadIndex`, SWIM).
    ///
    /// Bulk transfers (`ReplicaPacketChunk`, `FetchSnapshotChunk`/`SnapshotChunk`, and
    /// `ExportKeyRange`/`KeyRangeChunks`) route strictly onto `bulk_tx` so large snapshot
    /// streams never starve Paxos heartbeats or SWIM probes.
    #[must_use]
    pub const fn is_control_priority(&self) -> bool {
        match self {
            Self::ReplicaPacketChunk { .. }
            | Self::RpcRequest {
                body: RpcBody::FetchSnapshotChunk { .. } | RpcBody::ExportKeyRange { .. },
                ..
            }
            | Self::RpcResponse {
                result: RpcResult::SnapshotChunk { .. } | RpcResult::KeyRangeChunks { .. },
                ..
            } => false,
            Self::ReplicaPacket { .. }
            | Self::RpcRequest { .. }
            | Self::RpcResponse { .. }
            | Self::SwimPing { .. }
            | Self::SwimAck { .. }
            | Self::SwimPingReq { .. }
            | Self::SwimGossip { .. }
            | Self::Hello { .. }
            | Self::JoinAck { .. }
            | Self::Reject { .. } => true,
        }
    }

    const fn kind_tag(&self) -> u8 {
        match self {
            Self::Hello { .. } => 1,
            Self::JoinAck { .. } => 2,
            Self::Reject { .. } => 3,
            Self::SwimPing { .. } => 4,
            Self::SwimAck { .. } => 5,
            Self::SwimPingReq { .. } => 6,
            Self::SwimGossip { .. } => 7,
            Self::ReplicaPacket { .. } => 8,
            Self::RpcRequest { .. } => 9,
            Self::RpcResponse { .. } => 10,
            Self::ReplicaPacketChunk { .. } => 11,
        }
    }
}

// --- Compact Binary v3 Encoder ---

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_i64(out: &mut Vec<u8>, v: i64) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_len(out: &mut Vec<u8>, len: usize) -> Result<(), WireError> {
    let n = u32::try_from(len).map_err(|_| WireError::Oversized {
        declared: len,
        limit: u32::MAX as usize,
    })?;
    put_u32(out, n);
    Ok(())
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), WireError> {
    put_len(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Result<(), WireError> {
    put_bytes(out, s.as_bytes())
}

fn put_socket_addr(out: &mut Vec<u8>, addr: SocketAddr) {
    match addr.ip() {
        IpAddr::V4(v4) => {
            out.push(4);
            out.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            out.push(6);
            out.extend_from_slice(&v6.octets());
        }
    }
    put_u16(out, addr.port());
}

const fn role_tag(role: NodeRole) -> u8 {
    match role {
        NodeRole::Voter => 1,
        NodeRole::Worker => 2,
    }
}

const fn state_tag(state: PeerState) -> u8 {
    match state {
        PeerState::Alive => 1,
        PeerState::Suspect => 2,
        PeerState::Draining => 3,
        PeerState::Dead => 4,
    }
}

fn put_peer_record(
    out: &mut Vec<u8>,
    peer: &PeerRecord,
    wire_version: u16,
) -> Result<(), WireError> {
    put_u64(out, peer.node_id);
    put_u64(out, peer.boot_id);
    put_socket_addr(out, peer.addr);
    out.push(role_tag(peer.role));
    out.push(state_tag(peer.state));
    put_u64(out, peer.incarnation);
    put_u32(out, peer.free_capacity);
    put_len(out, peer.capabilities.len())?;
    for cap in &peer.capabilities {
        put_str(out, cap)?;
    }
    if wire_version >= 4 {
        put_str(out, &peer.zone)?;
        put_u64(out, peer.addr_epoch);
    }
    Ok(())
}

fn put_shard_voters(
    out: &mut Vec<u8>,
    map: &BTreeMap<usize, (u64, Vec<NodeId>)>,
) -> Result<(), WireError> {
    put_len(out, map.len())?;
    for (&shard, (ver, voters)) in map {
        put_u64(out, shard as u64);
        put_u64(out, *ver);
        put_len(out, voters.len())?;
        for &v in voters {
            put_u64(out, v);
        }
    }
    Ok(())
}

fn put_leader_hints(out: &mut Vec<u8>, map: &BTreeMap<usize, NodeId>) -> Result<(), WireError> {
    put_len(out, map.len())?;
    for (&shard, &leader) in map {
        put_u64(out, shard as u64);
        put_u64(out, leader);
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive binary encoder across all RpcBody wire variants"
)]
fn put_rpc_body(out: &mut Vec<u8>, body: &RpcBody, wire_version: u16) -> Result<(), WireError> {
    match body {
        RpcBody::Propose {
            command,
            deadline_ms,
        } => {
            out.push(1);
            put_u64(out, *deadline_ms);
            put_bytes(out, command)?;
        }
        RpcBody::ReadChat {
            bot,
            chat,
            scope,
            deadline_ms,
        } => {
            out.push(2);
            put_u64(out, *bot);
            put_i64(out, *chat);
            put_str(out, scope)?;
            put_u64(out, *deadline_ms);
        }
        RpcBody::ReserveHandoff {
            bot,
            chat,
            scope,
            required_capability,
            ttl_ms,
        } => {
            out.push(3);
            put_u64(out, *bot);
            put_i64(out, *chat);
            put_str(out, scope)?;
            match required_capability {
                Some(cap) => {
                    out.push(1);
                    put_str(out, cap)?;
                }
                None => out.push(0),
            }
            put_u64(out, *ttl_ms);
        }
        RpcBody::VerifyReservation {
            reservation_id,
            bot,
            chat,
            scope,
            expected_boot,
        } => {
            out.push(4);
            put_u64(out, *reservation_id);
            put_u64(out, *bot);
            put_i64(out, *chat);
            put_str(out, scope)?;
            put_u64(out, *expected_boot);
        }
        RpcBody::ReleaseHandoff {
            reservation_id,
            bot,
            chat,
            scope,
        } => {
            out.push(5);
            put_u64(out, *reservation_id);
            put_u64(out, *bot);
            put_i64(out, *chat);
            put_str(out, scope)?;
        }
        RpcBody::ProposeOpaque {
            namespace,
            payload,
            deadline_ms,
        } => {
            out.push(6);
            put_u64(out, *namespace);
            put_u64(out, *deadline_ms);
            put_bytes(out, payload)?;
        }
        RpcBody::QueryOpaque {
            request,
            deadline_ms,
        } => {
            out.push(7);
            put_u64(out, *deadline_ms);
            put_bytes(out, request)?;
        }
        RpcBody::FetchSnapshotChunk {
            snapshot_id,
            offset,
            max_bytes,
        } => {
            out.push(8);
            put_u64(out, *snapshot_id);
            put_u64(out, *offset);
            put_u32(out, *max_bytes);
        }
        RpcBody::ListOwnedChats { owner_node } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(9);
            put_u64(out, *owner_node);
        }
        RpcBody::MountShard { voters } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(10);
            put_len(out, voters.len())?;
            for &v in voters {
                put_u64(out, v);
            }
        }
        RpcBody::UnmountShard { remove_files } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(11);
            out.push(u8::from(*remove_files));
        }
        RpcBody::ExportKeyRange {
            range_lo,
            range_hi,
            chunk_bytes,
        } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(12);
            put_bytes(out, range_lo)?;
            put_bytes(out, range_hi)?;
            put_u32(out, *chunk_bytes);
        }
        RpcBody::FollowerReadIndex { deadline_ms } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(13);
            put_u64(out, *deadline_ms);
        }
        RpcBody::ShardProgress => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(14);
        }
    }
    Ok(())
}

fn put_chat_view(out: &mut Vec<u8>, view: &WireChatView) -> Result<(), WireError> {
    match view.owner {
        Some((n, b, e)) => {
            out.push(1);
            put_u64(out, n);
            put_u64(out, b);
            put_u64(out, e);
        }
        None => out.push(0),
    }
    out.push(u8::from(view.running));
    match view.draining_to {
        Some((n, b)) => {
            out.push(1);
            put_u64(out, n);
            put_u64(out, b);
        }
        None => out.push(0),
    }
    put_u64(out, view.done);
    put_bytes(out, &view.snapshot)?;
    put_len(out, view.inbox.len())?;
    for (uid, payload) in &view.inbox {
        put_i64(out, *uid);
        put_bytes(out, payload)?;
    }
    put_len(out, view.outbox.len())?;
    for (seq, idx, payload) in &view.outbox {
        put_u64(out, *seq);
        put_len(out, *idx)?;
        put_bytes(out, payload)?;
    }
    put_len(out, view.committed.len())?;
    for (seq, replies) in &view.committed {
        put_u64(out, *seq);
        put_len(out, replies.len())?;
        for r in replies {
            put_bytes(out, r)?;
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive binary encoder across all RpcResult wire variants"
)]
fn put_rpc_result(
    out: &mut Vec<u8>,
    result: &RpcResult,
    wire_version: u16,
) -> Result<(), WireError> {
    match result {
        RpcResult::Outcome(bytes) => {
            out.push(1);
            put_bytes(out, bytes)?;
        }
        RpcResult::Chat(opt) => {
            out.push(2);
            match opt {
                Some(view) => {
                    out.push(1);
                    put_chat_view(out, view)?;
                }
                None => out.push(0),
            }
        }
        RpcResult::Reservation {
            accepted,
            reservation_id,
            boot_id,
            reason,
        } => {
            out.push(3);
            out.push(u8::from(*accepted));
            put_u64(out, *reservation_id);
            put_u64(out, *boot_id);
            match reason {
                Some(r) => {
                    out.push(1);
                    put_str(out, r)?;
                }
                None => out.push(0),
            }
        }
        RpcResult::NotLeader { leader_hint } => {
            out.push(4);
            match leader_hint {
                Some(id) => {
                    out.push(1);
                    put_u64(out, *id);
                }
                None => out.push(0),
            }
        }
        RpcResult::Error { code, message } => {
            out.push(5);
            put_str(out, code)?;
            put_str(out, message)?;
        }
        RpcResult::Opaque { slot, payload } => {
            out.push(6);
            put_u64(out, *slot);
            put_bytes(out, payload)?;
        }
        RpcResult::SnapshotChunk {
            snapshot_id,
            base_slot,
            offset,
            total_bytes,
            data,
            is_last,
        } => {
            out.push(7);
            put_u64(out, *snapshot_id);
            put_u64(out, *base_slot);
            put_u64(out, *offset);
            put_u64(out, *total_bytes);
            out.push(u8::from(*is_last));
            put_bytes(out, data)?;
        }
        RpcResult::OwnedChats(entries) => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(8);
            put_len(out, entries.len())?;
            for (bot, chat, scope, node, boot, epoch) in entries {
                put_u64(out, *bot);
                put_i64(out, *chat);
                put_str(out, scope)?;
                put_u64(out, *node);
                put_u64(out, *boot);
                put_u64(out, *epoch);
            }
        }
        RpcResult::Unit => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(9);
        }
        RpcResult::KeyRangeChunks { base_slot, chunks } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(10);
            put_u64(out, *base_slot);
            put_len(out, chunks.len())?;
            for chunk in chunks {
                put_bytes(out, chunk)?;
            }
        }
        RpcResult::ReadIndex { at_slot } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(11);
            put_u64(out, *at_slot);
        }
        RpcResult::ShardProgress {
            base_slot,
            last_slot,
            applied_slot,
        } => {
            if wire_version < 4 {
                return Err(WireError::UnsupportedVersion(wire_version));
            }
            out.push(12);
            put_u64(out, *base_slot);
            put_u64(out, *last_slot);
            put_u64(out, *applied_slot);
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "flat versioned binary wire v3/v4 frame encoder keeping all 11 frame layouts auditable together"
)]
fn encode_body(frame: &WireFrame, wire_version: u16, out: &mut Vec<u8>) -> Result<(), WireError> {
    match frame {
        WireFrame::Hello {
            cluster_id,
            node_id,
            boot_id,
            listen_addr,
            protocol_version,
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
        } => {
            put_str(out, cluster_id)?;
            put_u64(out, *node_id);
            put_u64(out, *boot_id);
            put_socket_addr(out, *listen_addr);
            put_u16(out, *protocol_version);
            put_u16(out, *min_supported_version);
            put_u16(out, *max_supported_version);
            put_u64(out, *capabilities_bits);
            put_u64(out, *config_version);
            out.push(role_tag(*role));
            put_u32(out, *free_capacity);
            put_len(out, capabilities.len())?;
            for cap in capabilities {
                put_str(out, cap)?;
            }
            if wire_version >= 4 {
                put_u64(out, *incarnation);
                out.push(state_tag(*state));
                put_str(out, zone)?;
            }
        }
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
            incarnation,
            state,
            zone,
        } => {
            put_str(out, cluster_id)?;
            put_u16(out, *negotiated_version);
            put_u64(out, *capabilities_bits);
            put_u64(out, *config_version);
            out.push(role_tag(*role));
            put_len(out, voters.len())?;
            for &v in voters {
                put_u64(out, v);
            }
            put_shard_voters(out, shard_voters)?;
            put_leader_hints(out, leader_hints)?;
            put_len(out, peers.len())?;
            for peer in peers {
                put_peer_record(out, peer, wire_version)?;
            }
            if wire_version >= 4 {
                put_u64(out, *incarnation);
                out.push(state_tag(*state));
                put_str(out, zone)?;
            }
        }
        WireFrame::Reject { code, message } => {
            put_str(out, code)?;
            put_str(out, message)?;
        }
        WireFrame::SwimPing { from, seq } | WireFrame::SwimAck { from, seq } => {
            put_u64(out, *from);
            put_u64(out, *seq);
        }
        WireFrame::SwimPingReq { from, target, seq } => {
            put_u64(out, *from);
            put_u64(out, *target);
            put_u64(out, *seq);
        }
        WireFrame::SwimGossip {
            peers,
            shard_voters,
            leader_hints,
        } => {
            put_len(out, peers.len())?;
            for peer in peers {
                put_peer_record(out, peer, wire_version)?;
            }
            put_shard_voters(out, shard_voters)?;
            put_leader_hints(out, leader_hints)?;
        }
        WireFrame::ReplicaPacket {
            shard,
            config_version,
            payload,
        } => {
            put_u64(out, *shard as u64);
            put_u64(out, *config_version);
            put_bytes(out, payload)?;
        }
        WireFrame::RpcRequest {
            req_id,
            shard,
            body,
        } => {
            put_u64(out, *req_id);
            put_u64(out, *shard as u64);
            put_rpc_body(out, body, wire_version)?;
        }
        WireFrame::RpcResponse { req_id, result } => {
            put_u64(out, *req_id);
            put_rpc_result(out, result, wire_version)?;
        }
        WireFrame::ReplicaPacketChunk {
            transfer_id,
            shard,
            config_version,
            chunk_index,
            total_chunks,
            data,
        } => {
            put_u64(out, *transfer_id);
            put_u64(out, *shard as u64);
            put_u64(out, *config_version);
            put_u32(out, *chunk_index);
            put_u32(out, *total_chunks);
            put_bytes(out, data)?;
        }
    }
    Ok(())
}

// --- Compact Binary v3 Decoder ---

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| WireError::Decode("length overflow".into()))?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| WireError::Decode("truncated binary payload".into()))?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, WireError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(WireError::Decode(format!("invalid bool tag {other}"))),
        }
    }

    fn u16(&mut self) -> Result<u16, WireError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, WireError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, WireError> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn i64(&mut self) -> Result<i64, WireError> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn usize_count(&mut self) -> Result<usize, WireError> {
        let n = usize::try_from(self.u32()?)
            .map_err(|_| WireError::Decode("count overflows usize".into()))?;
        if n > MAX_DECODE_ITEMS || n > self.remaining() {
            return Err(WireError::Decode(format!("implausible item count {n}")));
        }
        Ok(n)
    }

    fn usize_u64(&mut self) -> Result<usize, WireError> {
        usize::try_from(self.u64()?).map_err(|_| WireError::Decode("value overflows usize".into()))
    }

    fn bytes(&mut self) -> Result<Vec<u8>, WireError> {
        let len = usize::try_from(self.u32()?)
            .map_err(|_| WireError::Decode("byte length overflows usize".into()))?;
        Ok(self.take(len)?.to_vec())
    }

    fn string(&mut self) -> Result<String, WireError> {
        let raw = self.bytes()?;
        String::from_utf8(raw).map_err(|_| WireError::Decode("invalid utf-8 string".into()))
    }

    fn socket_addr(&mut self) -> Result<SocketAddr, WireError> {
        let ip = match self.u8()? {
            4 => {
                let b = self.take(4)?;
                IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3]))
            }
            6 => {
                let b = self.take(16)?;
                let mut octets = [0_u8; 16];
                octets.copy_from_slice(b);
                IpAddr::V6(Ipv6Addr::from(octets))
            }
            other => return Err(WireError::Decode(format!("invalid ip version tag {other}"))),
        };
        let port = self.u16()?;
        Ok(SocketAddr::new(ip, port))
    }

    fn role(&mut self) -> Result<NodeRole, WireError> {
        match self.u8()? {
            1 => Ok(NodeRole::Voter),
            2 => Ok(NodeRole::Worker),
            other => Err(WireError::Decode(format!("invalid NodeRole tag {other}"))),
        }
    }

    fn peer_state(&mut self) -> Result<PeerState, WireError> {
        match self.u8()? {
            1 => Ok(PeerState::Alive),
            2 => Ok(PeerState::Suspect),
            3 => Ok(PeerState::Draining),
            4 => Ok(PeerState::Dead),
            other => Err(WireError::Decode(format!("invalid PeerState tag {other}"))),
        }
    }

    fn peer_record(&mut self, wire_version: u16) -> Result<PeerRecord, WireError> {
        let node_id = self.u64()?;
        let boot_id = self.u64()?;
        let addr = self.socket_addr()?;
        let role = self.role()?;
        let state = self.peer_state()?;
        let incarnation = self.u64()?;
        let free_capacity = self.u32()?;
        let cap_len = self.usize_count()?;
        let mut capabilities = Vec::with_capacity(cap_len);
        for _ in 0..cap_len {
            capabilities.push(self.string()?);
        }
        let (zone, addr_epoch) = if wire_version >= 4 {
            (self.string()?, self.u64()?)
        } else {
            (String::new(), 0)
        };
        Ok(PeerRecord {
            node_id,
            boot_id,
            addr,
            role,
            state,
            incarnation,
            free_capacity,
            capabilities,
            zone,
            addr_epoch,
        })
    }

    fn shard_voters(&mut self) -> Result<BTreeMap<usize, (u64, Vec<NodeId>)>, WireError> {
        let count = self.usize_count()?;
        let mut map = BTreeMap::new();
        for _ in 0..count {
            let shard = self.usize_u64()?;
            let ver = self.u64()?;
            let vlen = self.usize_count()?;
            let mut voters = Vec::with_capacity(vlen);
            for _ in 0..vlen {
                voters.push(self.u64()?);
            }
            map.insert(shard, (ver, voters));
        }
        Ok(map)
    }

    fn leader_hints(&mut self) -> Result<BTreeMap<usize, NodeId>, WireError> {
        let count = self.usize_count()?;
        let mut map = BTreeMap::new();
        for _ in 0..count {
            let shard = self.usize_u64()?;
            let leader = self.u64()?;
            map.insert(shard, leader);
        }
        Ok(map)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive binary decoder across all RpcBody wire variants"
    )]
    fn rpc_body(&mut self, wire_version: u16) -> Result<RpcBody, WireError> {
        match self.u8()? {
            1 => {
                let deadline_ms = self.u64()?;
                let command = self.bytes()?;
                Ok(RpcBody::Propose {
                    command,
                    deadline_ms,
                })
            }
            2 => {
                let bot = self.u64()?;
                let chat = self.i64()?;
                let scope = self.string()?;
                let deadline_ms = self.u64()?;
                Ok(RpcBody::ReadChat {
                    bot,
                    chat,
                    scope,
                    deadline_ms,
                })
            }
            3 => {
                let bot = self.u64()?;
                let chat = self.i64()?;
                let scope = self.string()?;
                let required_capability = if self.bool()? {
                    Some(self.string()?)
                } else {
                    None
                };
                let ttl_ms = self.u64()?;
                Ok(RpcBody::ReserveHandoff {
                    bot,
                    chat,
                    scope,
                    required_capability,
                    ttl_ms,
                })
            }
            4 => {
                let reservation_id = self.u64()?;
                let bot = self.u64()?;
                let chat = self.i64()?;
                let scope = self.string()?;
                let expected_boot = self.u64()?;
                Ok(RpcBody::VerifyReservation {
                    reservation_id,
                    bot,
                    chat,
                    scope,
                    expected_boot,
                })
            }
            5 => {
                let reservation_id = self.u64()?;
                let bot = self.u64()?;
                let chat = self.i64()?;
                let scope = self.string()?;
                Ok(RpcBody::ReleaseHandoff {
                    reservation_id,
                    bot,
                    chat,
                    scope,
                })
            }
            6 => {
                let namespace = self.u64()?;
                let deadline_ms = self.u64()?;
                let payload = self.bytes()?;
                Ok(RpcBody::ProposeOpaque {
                    namespace,
                    payload,
                    deadline_ms,
                })
            }
            7 => {
                let deadline_ms = self.u64()?;
                let request = self.bytes()?;
                Ok(RpcBody::QueryOpaque {
                    request,
                    deadline_ms,
                })
            }
            8 => {
                let snapshot_id = self.u64()?;
                let offset = self.u64()?;
                let max_bytes = self.u32()?;
                Ok(RpcBody::FetchSnapshotChunk {
                    snapshot_id,
                    offset,
                    max_bytes,
                })
            }
            9 if wire_version >= 4 => Ok(RpcBody::ListOwnedChats {
                owner_node: self.u64()?,
            }),
            10 if wire_version >= 4 => {
                let vlen = self.usize_count()?;
                let mut voters = Vec::with_capacity(vlen);
                for _ in 0..vlen {
                    voters.push(self.u64()?);
                }
                Ok(RpcBody::MountShard { voters })
            }
            11 if wire_version >= 4 => Ok(RpcBody::UnmountShard {
                remove_files: self.bool()?,
            }),
            12 if wire_version >= 4 => Ok(RpcBody::ExportKeyRange {
                range_lo: self.bytes()?,
                range_hi: self.bytes()?,
                chunk_bytes: self.u32()?,
            }),
            13 if wire_version >= 4 => Ok(RpcBody::FollowerReadIndex {
                deadline_ms: self.u64()?,
            }),
            14 if wire_version >= 4 => Ok(RpcBody::ShardProgress),
            other => Err(WireError::Decode(format!("unknown RpcBody tag {other}"))),
        }
    }

    fn chat_view(&mut self) -> Result<WireChatView, WireError> {
        let owner = if self.bool()? {
            Some((self.u64()?, self.u64()?, self.u64()?))
        } else {
            None
        };
        let running = self.bool()?;
        let draining_to = if self.bool()? {
            Some((self.u64()?, self.u64()?))
        } else {
            None
        };
        let done = self.u64()?;
        let snapshot = self.bytes()?;
        let inbox_len = self.usize_count()?;
        let mut inbox = Vec::with_capacity(inbox_len);
        for _ in 0..inbox_len {
            inbox.push((self.i64()?, self.bytes()?));
        }
        let outbox_len = self.usize_count()?;
        let mut outbox = Vec::with_capacity(outbox_len);
        for _ in 0..outbox_len {
            let seq = self.u64()?;
            let idx = usize::try_from(self.u32()?)
                .map_err(|_| WireError::Decode("outbox index overflow".into()))?;
            let payload = self.bytes()?;
            outbox.push((seq, idx, payload));
        }
        let committed_len = self.usize_count()?;
        let mut committed = Vec::with_capacity(committed_len);
        for _ in 0..committed_len {
            let seq = self.u64()?;
            let rlen = self.usize_count()?;
            let mut replies = Vec::with_capacity(rlen);
            for _ in 0..rlen {
                replies.push(self.bytes()?);
            }
            committed.push((seq, replies));
        }
        Ok(WireChatView {
            owner,
            running,
            draining_to,
            done,
            snapshot,
            inbox,
            outbox,
            committed,
        })
    }

    fn rpc_result(&mut self, wire_version: u16) -> Result<RpcResult, WireError> {
        match self.u8()? {
            1 => Ok(RpcResult::Outcome(self.bytes()?)),
            2 => {
                let view = if self.bool()? {
                    Some(self.chat_view()?)
                } else {
                    None
                };
                Ok(RpcResult::Chat(view))
            }
            3 => {
                let accepted = self.bool()?;
                let reservation_id = self.u64()?;
                let boot_id = self.u64()?;
                let reason = if self.bool()? {
                    Some(self.string()?)
                } else {
                    None
                };
                Ok(RpcResult::Reservation {
                    accepted,
                    reservation_id,
                    boot_id,
                    reason,
                })
            }
            4 => {
                let leader_hint = if self.bool()? {
                    Some(self.u64()?)
                } else {
                    None
                };
                Ok(RpcResult::NotLeader { leader_hint })
            }
            5 => {
                let code = self.string()?;
                let message = self.string()?;
                Ok(RpcResult::Error { code, message })
            }
            6 => {
                let slot = self.u64()?;
                let payload = self.bytes()?;
                Ok(RpcResult::Opaque { slot, payload })
            }
            7 => {
                let snapshot_id = self.u64()?;
                let base_slot = self.u64()?;
                let offset = self.u64()?;
                let total_bytes = self.u64()?;
                let is_last = self.bool()?;
                let data = self.bytes()?;
                Ok(RpcResult::SnapshotChunk {
                    snapshot_id,
                    base_slot,
                    offset,
                    total_bytes,
                    data,
                    is_last,
                })
            }
            8 if wire_version >= 4 => {
                let count = self.usize_count()?;
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    entries.push((
                        self.u64()?,
                        self.i64()?,
                        self.string()?,
                        self.u64()?,
                        self.u64()?,
                        self.u64()?,
                    ));
                }
                Ok(RpcResult::OwnedChats(entries))
            }
            9 if wire_version >= 4 => Ok(RpcResult::Unit),
            10 if wire_version >= 4 => {
                let base_slot = self.u64()?;
                let count = self.usize_count()?;
                let mut chunks = Vec::with_capacity(count);
                for _ in 0..count {
                    chunks.push(self.bytes()?);
                }
                Ok(RpcResult::KeyRangeChunks { base_slot, chunks })
            }
            11 if wire_version >= 4 => Ok(RpcResult::ReadIndex {
                at_slot: self.u64()?,
            }),
            12 if wire_version >= 4 => Ok(RpcResult::ShardProgress {
                base_slot: self.u64()?,
                last_slot: self.u64()?,
                applied_slot: self.u64()?,
            }),
            other => Err(WireError::Decode(format!("unknown RpcResult tag {other}"))),
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "flat versioned binary wire v3/v4 frame decoder mirroring encode_body tag for tag"
)]
fn decode_body(tag: u8, wire_version: u16, body: &[u8]) -> Result<WireFrame, WireError> {
    let mut c = Cursor::new(body);
    let frame = match tag {
        1 => {
            let cluster_id = c.string()?;
            let node_id = c.u64()?;
            let boot_id = c.u64()?;
            let listen_addr = c.socket_addr()?;
            let protocol_version = c.u16()?;
            let min_supported_version = c.u16()?;
            let max_supported_version = c.u16()?;
            let capabilities_bits = c.u64()?;
            let config_version = c.u64()?;
            let role = c.role()?;
            let free_capacity = c.u32()?;
            let cap_len = c.usize_count()?;
            let mut capabilities = Vec::with_capacity(cap_len);
            for _ in 0..cap_len {
                capabilities.push(c.string()?);
            }
            let (incarnation, state, zone) = if wire_version >= 4 {
                (c.u64()?, c.peer_state()?, c.string()?)
            } else {
                (1, PeerState::Alive, String::new())
            };
            WireFrame::Hello {
                cluster_id,
                node_id,
                boot_id,
                listen_addr,
                protocol_version,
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
            }
        }
        2 => {
            let cluster_id = c.string()?;
            let negotiated_version = c.u16()?;
            let capabilities_bits = c.u64()?;
            let config_version = c.u64()?;
            let role = c.role()?;
            let vlen = c.usize_count()?;
            let mut voters = Vec::with_capacity(vlen);
            for _ in 0..vlen {
                voters.push(c.u64()?);
            }
            let shard_voters = c.shard_voters()?;
            let leader_hints = c.leader_hints()?;
            let plen = c.usize_count()?;
            let mut peers = Vec::with_capacity(plen);
            for _ in 0..plen {
                peers.push(c.peer_record(wire_version)?);
            }
            let (incarnation, state, zone) = if wire_version >= 4 {
                (c.u64()?, c.peer_state()?, c.string()?)
            } else {
                (1, PeerState::Alive, String::new())
            };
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
                incarnation,
                state,
                zone,
            }
        }
        3 => WireFrame::Reject {
            code: c.string()?,
            message: c.string()?,
        },
        4 => WireFrame::SwimPing {
            from: c.u64()?,
            seq: c.u64()?,
        },
        5 => WireFrame::SwimAck {
            from: c.u64()?,
            seq: c.u64()?,
        },
        6 => WireFrame::SwimPingReq {
            from: c.u64()?,
            target: c.u64()?,
            seq: c.u64()?,
        },
        7 => {
            let plen = c.usize_count()?;
            let mut peers = Vec::with_capacity(plen);
            for _ in 0..plen {
                peers.push(c.peer_record(wire_version)?);
            }
            let shard_voters = c.shard_voters()?;
            let leader_hints = c.leader_hints()?;
            WireFrame::SwimGossip {
                peers,
                shard_voters,
                leader_hints,
            }
        }
        8 => WireFrame::ReplicaPacket {
            shard: c.usize_u64()?,
            config_version: c.u64()?,
            payload: c.bytes()?,
        },
        9 => WireFrame::RpcRequest {
            req_id: c.u64()?,
            shard: c.usize_u64()?,
            body: c.rpc_body(wire_version)?,
        },
        10 => WireFrame::RpcResponse {
            req_id: c.u64()?,
            result: c.rpc_result(wire_version)?,
        },
        11 => WireFrame::ReplicaPacketChunk {
            transfer_id: c.u64()?,
            shard: c.usize_u64()?,
            config_version: c.u64()?,
            chunk_index: c.u32()?,
            total_chunks: c.u32()?,
            data: c.bytes()?,
        },
        other => return Err(WireError::UnknownKind(other)),
    };
    if c.remaining() != 0 {
        return Err(WireError::Decode("trailing bytes in binary frame".into()));
    }
    Ok(frame)
}

/// Append one length-prefixed binary wire frame at explicit `wire_version` (`3` or `4`) directly
/// into `out` (for write coalescing and mixed `v3 <-> v4` rolling upgrades).
pub fn encode_frame_into_versioned(
    frame: &WireFrame,
    wire_version: u16,
    max_frame_bytes: usize,
    out: &mut Vec<u8>,
) -> Result<(), WireError> {
    if !(MIN_SUPPORTED_WIRE_VERSION..=MAX_SUPPORTED_WIRE_VERSION).contains(&wire_version) {
        return Err(WireError::UnsupportedVersion(wire_version));
    }
    let start = out.len();
    out.extend_from_slice(&FRAME_MAGIC);
    out.extend_from_slice(&wire_version.to_be_bytes());
    out.push(frame.kind_tag());
    out.extend_from_slice(&0_u32.to_be_bytes());
    let body_start = out.len();
    if let Err(err) = encode_body(frame, wire_version, out) {
        out.truncate(start);
        return Err(err);
    }
    let body_len = out.len() - body_start;
    if body_len > max_frame_bytes {
        out.truncate(start);
        return Err(WireError::Oversized {
            declared: body_len,
            limit: max_frame_bytes,
        });
    }
    let len_u32 = u32::try_from(body_len).map_err(|_| {
        out.truncate(start);
        WireError::Oversized {
            declared: body_len,
            limit: max_frame_bytes,
        }
    })?;
    out[start + 7..start + HEADER_LEN].copy_from_slice(&len_u32.to_be_bytes());
    Ok(())
}

/// Append one length-prefixed binary [`WIRE_VERSION`] frame directly into `out`.
pub fn encode_frame_into(
    frame: &WireFrame,
    max_frame_bytes: usize,
    out: &mut Vec<u8>,
) -> Result<(), WireError> {
    encode_frame_into_versioned(frame, WIRE_VERSION, max_frame_bytes, out)
}

/// Encode `frame` at explicit `wire_version` into a length-prefixed binary wire buffer.
pub fn encode_frame_versioned(
    frame: &WireFrame,
    wire_version: u16,
    max_frame_bytes: usize,
) -> Result<Vec<u8>, WireError> {
    let mut buf = Vec::with_capacity(HEADER_LEN + 64);
    encode_frame_into_versioned(frame, wire_version, max_frame_bytes, &mut buf)?;
    Ok(buf)
}

/// Encode `frame` into a length-prefixed binary [`WIRE_VERSION`] wire byte buffer.
pub fn encode_frame(frame: &WireFrame, max_frame_bytes: usize) -> Result<Vec<u8>, WireError> {
    encode_frame_versioned(frame, WIRE_VERSION, max_frame_bytes)
}

/// Write one framed message at explicit `wire_version` and flush the stream.
pub async fn write_frame_versioned<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    wire_version: u16,
    max_frame_bytes: usize,
) -> Result<(), WireError> {
    let bytes = encode_frame_versioned(frame, wire_version, max_frame_bytes)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Write one framed message at [`WIRE_VERSION`] and flush the stream.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    max_frame_bytes: usize,
) -> Result<(), WireError> {
    write_frame_versioned(writer, frame, WIRE_VERSION, max_frame_bytes).await
}

/// Read one framed message and its header wire version (`3` or `4`), checking magic, version,
/// and `len <= max_frame_bytes` BEFORE allocating the payload buffer.
pub async fn read_frame_versioned<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<(u16, WireFrame), WireError> {
    let mut header = [0_u8; HEADER_LEN];
    let first = reader.read(&mut header[..1]).await?;
    if first == 0 {
        return Err(WireError::Closed);
    }
    if let Err(err) = reader.read_exact(&mut header[1..]).await {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            return Err(WireError::Truncated);
        }
        return Err(WireError::Io(err));
    }
    if header[0..4] != FRAME_MAGIC {
        return Err(WireError::InvalidMagic);
    }
    let version = u16::from_be_bytes([header[4], header[5]]);
    if !(MIN_SUPPORTED_WIRE_VERSION..=MAX_SUPPORTED_WIRE_VERSION).contains(&version) {
        return Err(WireError::UnsupportedVersion(version));
    }
    let tag = header[6];
    if !(1..=11).contains(&tag) {
        return Err(WireError::UnknownKind(tag));
    }
    let declared = usize::try_from(u32::from_be_bytes([
        header[7], header[8], header[9], header[10],
    ]))
    .unwrap_or(usize::MAX);
    if declared > max_frame_bytes {
        return Err(WireError::Oversized {
            declared,
            limit: max_frame_bytes,
        });
    }
    let mut body = vec![0_u8; declared];
    if let Err(err) = reader.read_exact(&mut body).await {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            return Err(WireError::Truncated);
        }
        return Err(WireError::Io(err));
    }
    let frame = decode_body(tag, version, &body)?;
    Ok((version, frame))
}

/// Read one framed message (v3 or v4), checking magic, version, and `len <= max_frame_bytes`
/// BEFORE allocating the payload buffer.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<WireFrame, WireError> {
    let (_, frame) = read_frame_versioned(reader, max_frame_bytes).await?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncWriteExt, duplex};

    use super::*;

    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "end-to-end wire frame codec regression matrix"
    )]
    async fn handles_fragmented_coalesced_oversized_truncated_and_binary_v3_frames() {
        let f1 = WireFrame::SwimPing { from: 1, seq: 10 };
        let f2 = WireFrame::ReplicaPacket {
            shard: 3,
            config_version: 2,
            payload: vec![0xFF; 512],
        };
        let b1 = encode_frame(&f1, DEFAULT_MAX_FRAME_BYTES).expect("encode f1");
        let b2 = encode_frame(&f2, DEFAULT_MAX_FRAME_BYTES).expect("encode f2");
        // Compact binary v3: 512-byte payload takes ~543 bytes total (NOT ~2100 bytes of JSON!).
        assert!(
            b2.len() < 560,
            "binary frame must not expand payload: {}",
            b2.len()
        );

        // Coalesced + byte-by-byte fragmented read.
        let (mut tx, mut rx) = duplex(2048);
        let mut combined = b1.clone();
        combined.extend_from_slice(&b2);
        let writer = tokio::spawn(async move {
            for chunk in combined.chunks(3) {
                tx.write_all(chunk).await.expect("write chunk");
            }
        });
        assert_eq!(
            read_frame(&mut rx, DEFAULT_MAX_FRAME_BYTES)
                .await
                .expect("read f1"),
            f1
        );
        assert_eq!(
            read_frame(&mut rx, DEFAULT_MAX_FRAME_BYTES)
                .await
                .expect("read f2"),
            f2
        );
        writer.await.expect("join");

        // Oversized length rejected before allocating body (even if zero body bytes follow).
        let (mut tx2, mut rx2) = duplex(64);
        let mut bad_hdr = Vec::new();
        bad_hdr.extend_from_slice(&FRAME_MAGIC);
        bad_hdr.extend_from_slice(&WIRE_VERSION.to_be_bytes());
        bad_hdr.push(4);
        bad_hdr.extend_from_slice(&(10_000_000_u32).to_be_bytes());
        tx2.write_all(&bad_hdr).await.expect("write bad hdr");
        drop(tx2);
        assert!(matches!(
            read_frame(&mut rx2, 1024).await,
            Err(WireError::Oversized {
                declared: 10_000_000,
                limit: 1024
            })
        ));

        // Truncated body rejected cleanly on disconnect.
        let (mut tx3, mut rx3) = duplex(64);
        tx3.write_all(&b1[..b1.len() - 3]).await.expect("partial");
        drop(tx3);
        assert!(matches!(
            read_frame(&mut rx3, DEFAULT_MAX_FRAME_BYTES).await,
            Err(WireError::Truncated)
        ));

        // Wire version 2 header rejected cleanly by v3/v4 peer.
        assert_eq!(WIRE_VERSION, 4);
        assert_eq!(MIN_SUPPORTED_WIRE_VERSION, 3);
        assert_eq!(MAX_SUPPORTED_WIRE_VERSION, 4);
        let (mut tx4, mut rx4) = duplex(64);
        let mut v2_hdr = Vec::new();
        v2_hdr.extend_from_slice(&FRAME_MAGIC);
        v2_hdr.extend_from_slice(&2_u16.to_be_bytes());
        v2_hdr.push(4);
        v2_hdr.extend_from_slice(&2_u32.to_be_bytes());
        v2_hdr.extend_from_slice(b"{}");
        tx4.write_all(&v2_hdr).await.expect("write v2 hdr");
        drop(tx4);
        assert!(matches!(
            read_frame(&mut rx4, DEFAULT_MAX_FRAME_BYTES).await,
            Err(WireError::UnsupportedVersion(2))
        ));

        // Wire v3 <-> v4 versioned codec branching: v4-only RPCs rejected on v3 links,
        // while Hello/PeerRecord round-trip strictly at each negotiated version.
        let v4_rpc = WireFrame::RpcRequest {
            req_id: 9,
            shard: 1,
            body: RpcBody::ListOwnedChats { owner_node: 4 },
        };
        assert!(matches!(
            encode_frame_versioned(&v4_rpc, 3, DEFAULT_MAX_FRAME_BYTES),
            Err(WireError::UnsupportedVersion(3))
        ));
        let v4_bytes = encode_frame_versioned(&v4_rpc, 4, DEFAULT_MAX_FRAME_BYTES).expect("v4 rpc");
        let (mut tx5, mut rx5) = duplex(512);
        tx5.write_all(&v4_bytes).await.expect("write v4");
        drop(tx5);
        let (ver, decoded) = read_frame_versioned(&mut rx5, DEFAULT_MAX_FRAME_BYTES)
            .await
            .expect("read v4");
        assert_eq!(ver, 4);
        assert_eq!(decoded, v4_rpc);

        let hello_v4 = WireFrame::Hello {
            cluster_id: "c1".into(),
            node_id: 2,
            boot_id: 7,
            listen_addr: "127.0.0.1:7002".parse().expect("addr"),
            protocol_version: 4,
            min_supported_version: 3,
            max_supported_version: 4,
            capabilities_bits: DEFAULT_WIRE_CAPABILITIES,
            config_version: 1,
            role: NodeRole::Voter,
            free_capacity: 50,
            capabilities: vec!["profile/v1".into()],
            incarnation: 9,
            state: PeerState::Draining,
            zone: "us-east-1a".into(),
        };
        let v3_hello_bytes =
            encode_frame_versioned(&hello_v4, 3, DEFAULT_MAX_FRAME_BYTES).expect("v3 hello");
        let v4_hello_bytes =
            encode_frame_versioned(&hello_v4, 4, DEFAULT_MAX_FRAME_BYTES).expect("v4 hello");
        assert!(v4_hello_bytes.len() > v3_hello_bytes.len());
        let (mut tx6, mut rx6) = duplex(1024);
        tx6.write_all(&v3_hello_bytes)
            .await
            .expect("write v3 hello");
        tx6.write_all(&v4_hello_bytes)
            .await
            .expect("write v4 hello");
        drop(tx6);
        let (ver3, dec3) = read_frame_versioned(&mut rx6, DEFAULT_MAX_FRAME_BYTES)
            .await
            .expect("read v3 hello");
        assert_eq!(ver3, 3);
        if let WireFrame::Hello {
            incarnation,
            state,
            zone,
            ..
        } = dec3
        {
            assert_eq!(incarnation, 1);
            assert_eq!(state, PeerState::Alive);
            assert!(zone.is_empty());
        } else {
            panic!("expected Hello");
        }
        let (ver4, dec4) = read_frame_versioned(&mut rx6, DEFAULT_MAX_FRAME_BYTES)
            .await
            .expect("read v4 hello");
        assert_eq!(ver4, 4);
        assert_eq!(dec4, hello_v4);

        // Rolling upgrade version negotiation helper.
        assert_eq!(negotiate_wire_version(3, 4, 3, 3), Some(3));
        assert_eq!(negotiate_wire_version(3, 4, 4, 5), Some(4));
        assert_eq!(negotiate_wire_version(3, 3, 4, 5), None);
    }
}
