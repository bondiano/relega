//! Length-bounded, versioned binary framing for TCP + mTLS peer connections (`R5`, `MSG4`).
//!
//! Validates magic bytes, wire version, and declared payload length BEFORE
//! allocating the frame buffer, handles fragmented and coalesced TCP reads,
//! supports bounded chunked snapshot transfers, and discards incomplete frames
//! cleanly on disconnect.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;

use relega_cluster::NodeId;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::placement::{NodeRole, PeerRecord};

/// 4-byte framing magic prefix.
pub const FRAME_MAGIC: [u8; 4] = *b"RLNW";

/// Current peer TCP framing version (v2: matches `PACKET_VERSION = 2` + per-shard voters + bound reservations).
pub const WIRE_VERSION: u16 = 2;

/// Fixed 11-byte header length (`magic[4] + version[2] + kind[1] + len[4]`).
pub const HEADER_LEN: usize = 11;

/// Default maximum frame payload size (2 MiB).
pub const DEFAULT_MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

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
    },
    /// Read quorum-confirmed state of one chat after a barrier.
    ReadChat {
        /// Bot / namespace ID.
        bot: u64,
        /// Chat / entity ID.
        chat: i64,
        /// Optional canonical sub-key within `(bot, chat)`.
        #[serde(default)]
        scope: String,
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
    /// Retained committed replies indexed by `seq` (`AC-A4.4`).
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
    /// Explicit error (for example `Unknown` on quorum loss or `NotVoter`).
    Error {
        /// Machine-readable error code (`"unknown"`, `"not_voter"`, `"bad_shard"`, `"bad_request"`).
        code: String,
        /// Safe diagnostic detail.
        message: String,
    },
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
        /// Protocol version (`WIRE_VERSION`).
        protocol_version: u16,
        /// Cluster handshake configuration version.
        config_version: u64,
        /// Voter vs non-voting worker role.
        role: NodeRole,
        /// Free capacity hint.
        free_capacity: u32,
        /// Program / codec capabilities.
        capabilities: Vec<String>,
    },
    /// Handshake acknowledgment carrying verified cluster config and known peers.
    JoinAck {
        /// Logical cluster identifier.
        cluster_id: String,
        /// Live shard-0 configuration version (at least `NodeConfig.config_version`).
        config_version: u64,
        /// Authenticated remote peer's role (`Voter` vs `Worker`).
        role: NodeRole,
        /// Active partition voter list snapshot (shard 0).
        voters: Vec<NodeId>,
        /// Live per-shard `(config_version, voters)` directory.
        #[serde(default)]
        shard_voters: BTreeMap<usize, (u64, Vec<NodeId>)>,
        /// Current known peers for transitive discovery.
        peers: Vec<PeerRecord>,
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
    },
    /// Authenticated Paxos / Probe packet routed to `Replica::step`.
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

/// Encode `frame` into a length-prefixed wire byte buffer.
pub fn encode_frame(frame: &WireFrame, max_frame_bytes: usize) -> Result<Vec<u8>, WireError> {
    let payload = serde_json::to_vec(frame).map_err(|e| WireError::Decode(e.to_string()))?;
    if payload.len() > max_frame_bytes {
        return Err(WireError::Oversized {
            declared: payload.len(),
            limit: max_frame_bytes,
        });
    }
    let len = u32::try_from(payload.len()).map_err(|_| WireError::Oversized {
        declared: payload.len(),
        limit: max_frame_bytes,
    })?;
    let mut buf = Vec::with_capacity(HEADER_LEN + payload.len());
    buf.extend_from_slice(&FRAME_MAGIC);
    buf.extend_from_slice(&WIRE_VERSION.to_be_bytes());
    buf.push(frame.kind_tag());
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(&payload);
    Ok(buf)
}

/// Write one framed message and flush the stream.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    max_frame_bytes: usize,
) -> Result<(), WireError> {
    let bytes = encode_frame(frame, max_frame_bytes)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Read one framed message, checking magic, version, and `len <= max_frame_bytes`
/// BEFORE allocating the payload buffer.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<WireFrame, WireError> {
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
    if version != WIRE_VERSION {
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
    let frame: WireFrame =
        serde_json::from_slice(&body).map_err(|e| WireError::Decode(e.to_string()))?;
    if frame.kind_tag() != tag {
        return Err(WireError::UnknownKind(tag));
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncWriteExt, duplex};

    use super::*;

    #[tokio::test]
    async fn handles_fragmented_coalesced_oversized_and_truncated_frames() {
        let f1 = WireFrame::SwimPing { from: 1, seq: 10 };
        let f2 = WireFrame::SwimAck { from: 2, seq: 10 };
        let b1 = encode_frame(&f1, DEFAULT_MAX_FRAME_BYTES).expect("encode f1");
        let b2 = encode_frame(&f2, DEFAULT_MAX_FRAME_BYTES).expect("encode f2");

        // Coalesced + byte-by-byte fragmented read.
        let (mut tx, mut rx) = duplex(1024);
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

        // Wire version 1 header rejected cleanly by v2 peer.
        assert_eq!(WIRE_VERSION, 2);
        let (mut tx4, mut rx4) = duplex(64);
        let mut v1_hdr = Vec::new();
        v1_hdr.extend_from_slice(&FRAME_MAGIC);
        v1_hdr.extend_from_slice(&1_u16.to_be_bytes());
        v1_hdr.push(4);
        v1_hdr.extend_from_slice(&2_u32.to_be_bytes());
        v1_hdr.extend_from_slice(b"{}");
        tx4.write_all(&v1_hdr).await.expect("write v1 hdr");
        drop(tx4);
        assert!(matches!(
            read_frame(&mut rx4, DEFAULT_MAX_FRAME_BYTES).await,
            Err(WireError::UnsupportedVersion(1))
        ));
    }
}
