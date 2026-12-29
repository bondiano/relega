//! Live cluster topology diagnostic snapshots serialized over `relega-inspect`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Live SWIM peer diagnostic view included in [`ClusterTopology`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerTopologyView {
    /// Stable node identifier.
    pub node_id: u64,
    /// Monotonic process boot incarnation.
    pub boot_id: u64,
    /// Socket address of the peer.
    pub addr: String,
    /// Voter or Worker role label.
    pub role: String,
    /// SWIM health state label (`Alive`, `Suspect`, `Dead`, `Draining`).
    pub state: String,
    /// SWIM incarnation counter.
    pub incarnation: u64,
    /// Advertised free capacity score.
    pub free_capacity: u32,
}

/// Live consensus and ownership summary for one voter shard hosted on this node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardTopology {
    /// Partition shard index.
    pub shard: usize,
    /// Highest committed slot folded into `.snap`.
    pub base_slot: u64,
    /// Highest committed slot durable on this replica.
    pub last_slot: u64,
    /// Uncompacted suffix log length (`last_slot - base_slot`).
    pub log_len: usize,
    /// Active monotonic voter configuration version.
    pub config_version: u64,
    /// Whether this shard is currently in Joint Consensus transition.
    pub is_joint_config: bool,
    /// Active voting member IDs.
    pub voters: Vec<u64>,
    /// Current Multi-Paxos steady-state leader ballot `(counter, node)`, if held locally.
    pub steady_leader: Option<(u64, u64)>,
    /// Depth of the priority control proposal queue.
    pub control_queue_len: usize,
    /// Depth of the admission proposal queue.
    pub admit_queue_len: usize,
    /// Whether a consensus proposal is currently in flight on this shard.
    pub has_active_proposal: bool,
    /// Number of chats tracked in this shard's state machine.
    pub chats_count: usize,
    /// Number of chats currently owned by each worker node ID.
    pub ownership_by_node: BTreeMap<u64, usize>,
    /// Number of chats currently in `Draining` handoff state.
    pub draining_chats: usize,
    /// Total queued inbox items across all chats in this shard.
    pub total_inbox: usize,
    /// Total unacknowledged outbox intents across all chats in this shard.
    pub total_outbox: usize,
    /// Total retained admission receipts in this shard.
    pub receipt_count: usize,
    /// Combined `.snap` + `.wal` disk footprint in bytes.
    pub disk_bytes: u64,
}

/// Live diagnostic topology snapshot returned by `GET /_relega/cluster/topology`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterTopology {
    /// Cluster identifier.
    pub cluster_id: String,
    /// Local node ID.
    pub node_id: u64,
    /// Local monotonic boot ID.
    pub boot_id: u64,
    /// Local role label (`Voter` or `Worker`).
    pub role: String,
    /// Local TCP+mTLS listen address.
    pub listen_addr: String,
    /// Known SWIM cluster peers.
    pub peers: Vec<PeerTopologyView>,
    /// Live diagnostics for every voter shard hosted on this node.
    pub shards: Vec<ShardTopology>,
}
