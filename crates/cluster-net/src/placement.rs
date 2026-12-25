//! Deterministic HRW placement (`SHA256`) and SWIM-style peer membership (`R5`).

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::{Mutex, PoisonError};

use relega_cluster::NodeId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Cluster role advertised in `Hello` and SWIM membership gossip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeRole {
    /// Participates in Paxos voting AND may also execute actor turns.
    Voter,
    /// Executes actor turns and handoffs without voting rights (`AC-R5.1`, `AC-R5.4`).
    Worker,
}

/// SWIM liveness state of a discovered peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PeerState {
    /// Reachable and eligible for new actor offers.
    Alive,
    /// Missed direct/indirect probes; may refute with a higher incarnation.
    Suspect,
    /// Gracefully draining; excluded from new actor offers.
    Draining,
    /// Declared unreachable; excluded from routing hints until a new boot joins.
    Dead,
}

/// Peer record exchanged during `JoinAck` and SWIM delta/full reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRecord {
    /// Persistent node identity verified against the peer's mTLS certificate.
    pub node_id: NodeId,
    /// Monotonic boot number changed on every process restart.
    pub boot_id: u64,
    /// Reachable TCP+mTLS address.
    pub addr: SocketAddr,
    /// Voter vs non-voting worker role.
    pub role: NodeRole,
    /// Current SWIM state.
    pub state: PeerState,
    /// SWIM incarnation number used to refute false suspicion.
    pub incarnation: u64,
    /// Advertised free actor capacity (`0` excludes node from new offers).
    pub free_capacity: u32,
    /// Advertised program / codec capabilities (no tokens or message bodies).
    pub capabilities: Vec<String>,
}

/// Compute the 0..255 logical shard index per `docs/decisions/proposed/architecture/distributed-chats.md`.
///
/// Formula: `SHA256("shard\0" + key)[0]`.
#[must_use]
pub fn shard_for_key(key: &str) -> u8 {
    let mut hasher = Sha256::new();
    hasher.update(b"shard\0");
    hasher.update(key.as_bytes());
    hasher.finalize()[0]
}

/// Compute the deterministic HRW placement score per `distributed-chats.md#placement`.
///
/// Formula: `SHA256("owner\0" + key + "\0" + node)`.
#[must_use]
pub fn owner_score(key: &str, node: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"owner\0");
    hasher.update(key.as_bytes());
    hasher.update(b"\0");
    hasher.update(node.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0_u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Rank eligible live candidates for `key` using HRW descending score, breaking ties by
/// `node_id` ascending. Excludes `Draining`, `Dead`, zero-capacity, and incompatible nodes.
#[must_use]
pub fn rank_candidates(
    key: &str,
    peers: &[PeerRecord],
    required_capability: Option<&str>,
) -> Vec<PeerRecord> {
    let mut eligible: Vec<(PeerRecord, [u8; 32])> = peers
        .iter()
        .filter(|peer| {
            matches!(peer.state, PeerState::Alive | PeerState::Suspect)
                && peer.free_capacity > 0
                && required_capability.is_none_or(|cap| peer.capabilities.iter().any(|c| c == cap))
        })
        .map(|peer| {
            let score = owner_score(key, &peer.node_id.to_string());
            (peer.clone(), score)
        })
        .collect();
    eligible.sort_by(|(pa, sa), (pb, sb)| sb.cmp(sa).then_with(|| pa.node_id.cmp(&pb.node_id)));
    eligible.into_iter().map(|(peer, _)| peer).collect()
}

/// Thread-safe SWIM membership directory keeping live peer discovery strictly separate
/// from the immutable voting trio (`AC-R5.1`, `AC-S6.4`).
#[derive(Debug)]
pub struct Membership {
    self_node: NodeId,
    voters: [NodeId; 3],
    peers: Mutex<BTreeMap<NodeId, PeerRecord>>,
}

impl Membership {
    /// Initialize membership containing `self_record` and the immutable `voters` triple.
    pub fn new(self_record: PeerRecord, voters: [NodeId; 3]) -> Self {
        let self_node = self_record.node_id;
        let mut map = BTreeMap::new();
        map.insert(self_node, self_record);
        Self {
            self_node,
            voters,
            peers: Mutex::new(map),
        }
    }

    /// Configured immutable voting triple (never altered by dynamic worker discovery).
    pub const fn voters(&self) -> [NodeId; 3] {
        self.voters
    }

    /// Merge one peer announcement respecting `boot_id`, SWIM `incarnation`, and
    /// state precedence (`Dead` > `Draining` > `Suspect` > `Alive` at equal incarnation).
    ///
    /// If another node reports `self` as `Suspect`, increments `self`'s incarnation
    /// and refutes suspicion (`Alive`) (`AC-R5.4`).
    pub fn merge_peer(&self, incoming: PeerRecord) -> bool {
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if incoming.node_id == self.self_node {
            if incoming.state == PeerState::Suspect
                && let Some(me) = map.get_mut(&self.self_node)
                && me.state == PeerState::Alive
            {
                me.incarnation = me.incarnation.max(incoming.incarnation).saturating_add(1);
                return true;
            }
            return false;
        }
        match map.get(&incoming.node_id) {
            None => {
                map.insert(incoming.node_id, incoming);
                true
            }
            Some(existing) => {
                let newer_boot = incoming.boot_id > existing.boot_id;
                let same_boot_newer_inc = incoming.boot_id == existing.boot_id
                    && (incoming.incarnation > existing.incarnation
                        || (incoming.incarnation == existing.incarnation
                            && state_rank(incoming.state) > state_rank(existing.state)));
                let addr_changed = incoming.boot_id == existing.boot_id
                    && incoming.incarnation == existing.incarnation
                    && incoming.addr != existing.addr;
                if newer_boot || same_boot_newer_inc || addr_changed {
                    map.insert(incoming.node_id, incoming);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Mark `self` as `Draining` during graceful shutdown.
    pub fn mark_self_draining(&self) {
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(me) = map.get_mut(&self.self_node) {
            me.state = PeerState::Draining;
            me.free_capacity = 0;
            me.incarnation = me.incarnation.saturating_add(1);
        }
    }

    /// Mark a peer `Suspect` after a missed direct/indirect probe.
    pub fn mark_suspect(&self, node_id: NodeId) -> Option<PeerRecord> {
        if node_id == self.self_node {
            return None;
        }
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        let peer = map.get_mut(&node_id)?;
        if peer.state == PeerState::Alive {
            peer.state = PeerState::Suspect;
            return Some(peer.clone());
        }
        None
    }

    /// Snapshot of all known peers.
    pub fn snapshot(&self) -> Vec<PeerRecord> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Snapshot of our own [`PeerRecord`].
    pub fn self_record(&self) -> PeerRecord {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.self_node)
            .cloned()
            .expect("self record present")
    }

    /// Look up one peer's address.
    pub fn addr_of(&self, node_id: NodeId) -> Option<SocketAddr> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&node_id)
            .map(|p| p.addr)
    }

    /// Set of known remote peer IDs.
    pub fn known_ids(&self) -> BTreeSet<NodeId> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }
}

const fn state_rank(state: PeerState) -> u8 {
    match state {
        PeerState::Alive => 0,
        PeerState::Suspect => 1,
        PeerState::Draining => 2,
        PeerState::Dead => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hrw_matches_distributed_chats_adr_reference_vector() {
        let key = "7/pair/42/42";
        assert_eq!(shard_for_key(key), 244);
        let score_a = owner_score(key, "A");
        let score_b = owner_score(key, "B");
        let score_c = owner_score(key, "C");
        assert!(score_a > score_c);
        assert!(score_c > score_b);
        assert_eq!(score_a[0], 0x62);
        assert_eq!(score_c[0], 0x3a);
        assert_eq!(score_b[0], 0x22);
    }

    #[test]
    fn swim_refutes_false_suspicion_with_higher_incarnation() {
        let self_rec = PeerRecord {
            node_id: 1,
            boot_id: 1,
            addr: "127.0.0.1:7001".parse().expect("addr"),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 10,
            capabilities: vec!["profile/v1".into()],
        };
        let membership = Membership::new(self_rec.clone(), [1, 2, 3]);
        let suspect = PeerRecord {
            state: PeerState::Suspect,
            incarnation: 1,
            ..self_rec
        };
        assert!(membership.merge_peer(suspect));
        let refuted = membership.self_record();
        assert_eq!(refuted.state, PeerState::Alive);
        assert_eq!(refuted.incarnation, 2);
    }
}
