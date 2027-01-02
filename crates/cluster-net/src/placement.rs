//! Deterministic HRW placement (`SHA256`) and SWIM-style peer membership.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use relega_cluster::NodeId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Cluster role advertised in `Hello` and SWIM membership gossip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeRole {
    /// Participates in Paxos voting AND may also execute actor turns.
    Voter,
    /// Executes actor turns and handoffs without voting rights.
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
    /// Availability zone / rack label for failure-domain-aware placement (Wire v4).
    #[serde(default)]
    pub zone: String,
    /// Monotonic local/gossiped address epoch distinguishing DNS IP updates without bumping
    /// a remote peer's SWIM `incarnation` (Wire v4).
    #[serde(default)]
    pub addr_epoch: u64,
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

/// Rank eligible live candidates for `key` using HRW descending score, prioritizing `Alive`
/// peers strictly ahead of `Suspect` peers, and breaking ties by `node_id` ascending.
/// Excludes `Draining`, `Dead`, zero-capacity, and incompatible nodes.
#[must_use]
pub fn rank_candidates(
    key: &str,
    peers: &[PeerRecord],
    required_capability: Option<&str>,
) -> Vec<PeerRecord> {
    rank_candidates_zone_aware(key, peers, required_capability, None)
}

/// Rank eligible live candidates for `key` with optional failure-domain (availability zone/rack)
/// spread: when `avoid_zone` is `Some(z)` and `!z.is_empty()`, healthy `Alive` peers in a
/// different non-empty zone are ranked ahead of peers sharing `avoid_zone`, while preserving
/// deterministic HRW order within each tier.
#[must_use]
pub fn rank_candidates_zone_aware(
    key: &str,
    peers: &[PeerRecord],
    required_capability: Option<&str>,
    avoid_zone: Option<&str>,
) -> Vec<PeerRecord> {
    let avoid = avoid_zone.filter(|z| !z.is_empty());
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
    eligible.sort_by(|(pa, sa), (pb, sb)| {
        let za = u8::from(avoid.is_some_and(|z| !pa.zone.is_empty() && pa.zone == z));
        let zb = u8::from(avoid.is_some_and(|z| !pb.zone.is_empty() && pb.zone == z));
        state_rank(pa.state)
            .cmp(&state_rank(pb.state))
            .then_with(|| za.cmp(&zb))
            .then_with(|| sb.cmp(sa))
            .then_with(|| pa.node_id.cmp(&pb.node_id))
    });
    eligible.into_iter().map(|(peer, _)| peer).collect()
}

/// Outcome of updating a remote peer's reachable socket address from seed discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PeerAddrChange {
    /// Target was `self` or already stored the same socket address.
    Unchanged,
    /// Previously unknown peer was added at the discovered address.
    Added,
    /// Existing peer moved from the returned previous address to the new address.
    Changed(SocketAddr),
}

/// Thread-safe SWIM membership directory keeping live peer discovery strictly separate
/// from each partition's consensus voting group.
///
/// Dynamic worker discovery never alters consensus voting groups; per-shard voters only
/// advance when a committed Joint Consensus `Reconfigure`/`InstallSnapshot` updates a
/// hosted shard or when a higher `config_version` arrives via voter gossip/`JoinAck`.
#[derive(Debug)]
pub struct Membership {
    self_node: NodeId,
    nominal_capacity: AtomicU32,
    default_voters: Vec<NodeId>,
    shard_voters: Mutex<BTreeMap<usize, (u64, Vec<NodeId>)>>,
    peers: Mutex<BTreeMap<NodeId, PeerRecord>>,
}

impl Membership {
    /// Initialize membership containing `self_record` and the initial `voters` list for shard 0.
    pub fn new(self_record: PeerRecord, voters: impl Into<Vec<NodeId>>) -> Self {
        let self_node = self_record.node_id;
        let nominal_capacity = self_record.free_capacity.max(1);
        let initial_voters = voters.into();
        let mut shard_voters = BTreeMap::new();
        if !initial_voters.is_empty() {
            shard_voters.insert(0, (1, initial_voters.clone()));
        }
        let mut map = BTreeMap::new();
        map.insert(self_node, self_record);
        Self {
            self_node,
            nominal_capacity: AtomicU32::new(nominal_capacity),
            default_voters: initial_voters,
            shard_voters: Mutex::new(shard_voters),
            peers: Mutex::new(map),
        }
    }

    /// Active voting group for shard 0 (convenience accessor).
    #[must_use]
    pub fn voters(&self) -> Vec<NodeId> {
        self.voters_for_shard(0)
    }

    /// Active voting group known for `shard`, falling back to the initial default voter list.
    #[must_use]
    pub fn voters_for_shard(&self, shard: usize) -> Vec<NodeId> {
        self.shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .map_or_else(|| self.default_voters.clone(), |(_, v)| v.clone())
    }

    /// Returns `true` when `node_id` is in the active voting group known for `shard`.
    #[must_use]
    pub fn is_voter_for_shard(&self, shard: usize, node_id: NodeId) -> bool {
        let map = self
            .shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match map.get(&shard) {
            Some((_, voters)) => voters.contains(&node_id),
            None => self.default_voters.contains(&node_id),
        }
    }

    /// Latest known monotonic `config_version` for `shard` (defaults to `1`).
    #[must_use]
    pub fn config_version_for_shard(&self, shard: usize) -> u64 {
        self.shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .map_or(1, |(ver, _)| *ver)
    }

    /// Snapshot of all tracked per-shard `(config_version, voters)` entries.
    #[must_use]
    pub fn shard_voters_snapshot(&self) -> BTreeMap<usize, (u64, Vec<NodeId>)> {
        self.shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Authoritatively set `shard`'s `(config_version, voters)` from local `Replica` consensus state.
    pub fn set_shard_voters(&self, shard: usize, config_version: u64, voters: Vec<NodeId>) {
        if voters.is_empty() || config_version == 0 {
            return;
        }
        let mut map = self
            .shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match map.get(&shard) {
            Some((existing_ver, _)) if *existing_ver > config_version => {}
            _ => {
                map.insert(shard, (config_version, voters));
            }
        }
    }

    /// Merge a gossip/`JoinAck` voter update for `shard`, accepting ONLY strictly higher
    /// `config_version` values. Returns `true` if updated.
    pub fn merge_shard_voters(
        &self,
        shard: usize,
        config_version: u64,
        voters: Vec<NodeId>,
    ) -> bool {
        if voters.is_empty() || config_version == 0 {
            return false;
        }
        let mut map = self
            .shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match map.get(&shard) {
            Some((existing_ver, _)) if config_version <= *existing_ver => false,
            _ => {
                map.insert(shard, (config_version, voters));
                true
            }
        }
    }

    /// Replace shard 0's active voting group (convenience wrapper).
    pub fn update_voters(&self, voters: Vec<NodeId>) {
        if voters.is_empty() {
            return;
        }
        let mut map = self
            .shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let next_ver = map.get(&0).map_or(1, |(v, _)| *v);
        map.insert(0, (next_ver, voters));
    }

    /// Merge one peer announcement respecting `boot_id`, SWIM `incarnation`, `addr_epoch`, and
    /// state precedence (`Dead` > `Draining` > `Suspect` > `Alive` at equal incarnation).
    ///
    /// If another node reports any conflicting state or metadata for `self` (such as false
    /// `Suspect`/`Dead` or stale capacity/zone/addr at `>= self.incarnation`), increments
    /// `self`'s incarnation to refute it authoritatively.
    pub fn merge_peer(&self, mut incoming: PeerRecord) -> bool {
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if incoming.node_id == self.self_node {
            if let Some(me) = map.get_mut(&self.self_node) {
                let conflicting_state = incoming.state != me.state
                    && (matches!(incoming.state, PeerState::Suspect | PeerState::Dead)
                        || incoming.incarnation >= me.incarnation);
                let conflicting_meta = incoming.incarnation >= me.incarnation
                    && (incoming.free_capacity != me.free_capacity
                        || incoming.addr != me.addr
                        || (!incoming.zone.is_empty() && incoming.zone != me.zone)
                        || incoming.role != me.role);
                if conflicting_state || conflicting_meta {
                    me.incarnation = me.incarnation.max(incoming.incarnation).saturating_add(1);
                    return true;
                }
            }
            return false;
        }
        match map.get_mut(&incoming.node_id) {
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
                if newer_boot {
                    if incoming.addr_epoch < existing.addr_epoch && incoming.addr == existing.addr {
                        incoming.addr_epoch = existing.addr_epoch;
                    }
                    *existing = incoming;
                    true
                } else if same_boot_newer_inc {
                    // Preserve fresher DNS-resolved socket address when `addr_epoch` is newer.
                    if existing.addr_epoch > incoming.addr_epoch {
                        incoming.addr = existing.addr;
                        incoming.addr_epoch = existing.addr_epoch;
                    }
                    if incoming.zone.is_empty() && !existing.zone.is_empty() {
                        incoming.zone.clone_from(&existing.zone);
                    }
                    *existing = incoming;
                    true
                } else if incoming.boot_id == existing.boot_id
                    && incoming.addr_epoch > existing.addr_epoch
                {
                    existing.addr = incoming.addr;
                    existing.addr_epoch = incoming.addr_epoch;
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Update `self`'s advertised `free_capacity`, bumping `incarnation` so SWIM propagates it.
    pub fn update_self_capacity(&self, free_capacity: u32) {
        if free_capacity > 0 {
            self.nominal_capacity
                .store(free_capacity, Ordering::Relaxed);
        }
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(me) = map.get_mut(&self.self_node)
            && me.free_capacity != free_capacity
        {
            me.free_capacity = free_capacity;
            me.incarnation = me.incarnation.saturating_add(1);
        }
    }

    /// Mark `self` as `Draining` during graceful shutdown or load drain.
    pub fn mark_self_draining(&self) {
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(me) = map.get_mut(&self.self_node) {
            if me.free_capacity > 0 {
                self.nominal_capacity
                    .store(me.free_capacity, Ordering::Relaxed);
            }
            me.state = PeerState::Draining;
            me.free_capacity = 0;
            me.incarnation = me.incarnation.saturating_add(1);
        }
    }

    /// Resume `self` from `Draining` back to `Alive`, restoring nominal capacity and bumping
    /// `incarnation` so peers accept the state transition via SWIM gossip.
    ///
    /// Returns `true` if `self` transitioned from `Draining` to `Alive`.
    pub fn resume_self_from_drain(&self) -> bool {
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(me) = map.get_mut(&self.self_node)
            && me.state == PeerState::Draining
        {
            me.state = PeerState::Alive;
            me.free_capacity = self.nominal_capacity.load(Ordering::Relaxed).max(1);
            me.incarnation = me.incarnation.saturating_add(1);
            return true;
        }
        false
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

    /// Mark a `Suspect`, `Alive`, or `Draining` peer `Dead` once the SWIM suspicion timeout expires.
    pub fn mark_dead(&self, node_id: NodeId) -> Option<PeerRecord> {
        if node_id == self.self_node {
            return None;
        }
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        let peer = map.get_mut(&node_id)?;
        if matches!(
            peer.state,
            PeerState::Alive | PeerState::Suspect | PeerState::Draining
        ) {
            peer.state = PeerState::Dead;
            return Some(peer.clone());
        }
        None
    }

    /// Mark a responsive peer `Alive` again WITHOUT mutating the remote peer's `incarnation`
    /// (only a node itself may increment its own SWIM incarnation, otherwise local bumps would
    /// cause future `Draining` or refutation gossip from that peer to be dropped as stale!).
    pub fn mark_alive(&self, node_id: NodeId) -> Option<PeerRecord> {
        if node_id == self.self_node {
            return None;
        }
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        let peer = map.get_mut(&node_id)?;
        if matches!(peer.state, PeerState::Suspect | PeerState::Dead) {
            peer.state = PeerState::Alive;
            return Some(peer.clone());
        }
        None
    }

    /// Snapshot of all known peers.
    #[must_use]
    pub fn snapshot(&self) -> Vec<PeerRecord> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Snapshot of our own [`PeerRecord`].
    #[must_use]
    pub fn self_record(&self) -> PeerRecord {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.self_node)
            .cloned()
            .expect("self record present")
    }

    /// Look up one peer's address.
    #[must_use]
    pub fn addr_of(&self, node_id: NodeId) -> Option<SocketAddr> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&node_id)
            .map(|p| p.addr)
    }

    /// Look up one peer's advertised cluster role (`Voter` vs `Worker`).
    #[must_use]
    pub fn role_of(&self, node_id: NodeId) -> Option<NodeRole> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&node_id)
            .map(|p| p.role)
    }

    /// Look up one peer's latest known persistent `boot_id`.
    #[must_use]
    pub(crate) fn boot_id_of(&self, node_id: NodeId) -> Option<u64> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&node_id)
            .map(|p| p.boot_id)
    }

    /// Set of known remote peer IDs.
    #[must_use]
    pub fn known_ids(&self) -> BTreeSet<NodeId> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    fn is_known_voter(&self, node_id: NodeId) -> bool {
        if self.default_voters.contains(&node_id) {
            return true;
        }
        self.shard_voters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|(_, voters)| voters.contains(&node_id))
    }

    /// Update a remote peer's reachable socket address (for example after DNS re-resolution
    /// observes a restarted pod IP), bumping `addr_epoch` (NOT `incarnation`!) so stale SWIM
    /// gossip carrying the old IP cannot overwrite the fresh address without poisoning the
    /// remote peer's SWIM incarnation number.
    pub(crate) fn update_peer_addr(&self, node_id: NodeId, addr: SocketAddr) -> PeerAddrChange {
        if node_id == self.self_node {
            return PeerAddrChange::Unchanged;
        }
        let is_voter = self.is_known_voter(node_id);
        let mut map = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        match map.get_mut(&node_id) {
            Some(existing) if existing.addr == addr => PeerAddrChange::Unchanged,
            Some(existing) => {
                let previous = existing.addr;
                existing.addr = addr;
                existing.addr_epoch = existing.addr_epoch.saturating_add(1);
                PeerAddrChange::Changed(previous)
            }
            None => {
                map.insert(
                    node_id,
                    PeerRecord {
                        node_id,
                        boot_id: 0,
                        addr,
                        role: if is_voter {
                            NodeRole::Voter
                        } else {
                            NodeRole::Worker
                        },
                        state: PeerState::Alive,
                        incarnation: 0,
                        free_capacity: 100,
                        capabilities: Vec::new(),
                        zone: String::new(),
                        addr_epoch: 1,
                    },
                );
                PeerAddrChange::Added
            }
        }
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
            zone: String::new(),
            addr_epoch: 0,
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

    #[test]
    fn per_shard_voters_require_strictly_higher_config_version_for_gossip_merges() {
        let self_rec = PeerRecord {
            node_id: 4,
            boot_id: 1,
            addr: "127.0.0.1:7004".parse().expect("addr"),
            role: NodeRole::Worker,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 10,
            capabilities: Vec::new(),
            zone: String::new(),
            addr_epoch: 0,
        };
        let membership = Membership::new(self_rec, [1, 2, 3]);
        assert_eq!(membership.voters_for_shard(0), vec![1, 2, 3]);
        assert_eq!(membership.config_version_for_shard(0), 1);

        // Equal or lower config_version ignored by gossip merge.
        assert!(!membership.merge_shard_voters(0, 1, vec![2, 3, 4]));
        assert_eq!(membership.voters_for_shard(0), vec![1, 2, 3]);

        // Strictly higher config_version accepted independently per shard.
        assert!(membership.merge_shard_voters(0, 3, vec![2, 3, 4]));
        assert!(membership.merge_shard_voters(1, 2, vec![5, 6, 7]));
        assert_eq!(membership.voters_for_shard(0), vec![2, 3, 4]);
        assert_eq!(membership.config_version_for_shard(0), 3);
        assert_eq!(membership.voters_for_shard(1), vec![5, 6, 7]);
        assert_eq!(membership.config_version_for_shard(1), 2);
        // Stale update for shard 0 ignored.
        assert!(!membership.merge_shard_voters(0, 2, vec![9, 10, 11]));
        assert_eq!(membership.voters_for_shard(0), vec![2, 3, 4]);
    }

    #[test]
    fn drain_and_resume_propagate_with_higher_incarnation() {
        let self_rec = PeerRecord {
            node_id: 1,
            boot_id: 1,
            addr: "127.0.0.1:7001".parse().expect("addr"),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 64,
            capabilities: Vec::new(),
            zone: String::new(),
            addr_epoch: 0,
        };
        let observer_rec = PeerRecord {
            node_id: 2,
            boot_id: 1,
            addr: "127.0.0.1:7002".parse().expect("addr"),
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 64,
            capabilities: Vec::new(),
            zone: String::new(),
            addr_epoch: 0,
        };
        let node1 = Membership::new(self_rec, [1, 2, 3]);
        let node2 = Membership::new(observer_rec, [1, 2, 3]);

        assert!(!node1.resume_self_from_drain());

        node1.mark_self_draining();
        let drained = node1.self_record();
        assert_eq!(drained.state, PeerState::Draining);
        assert_eq!(drained.free_capacity, 0);
        assert_eq!(drained.incarnation, 2);
        assert!(node2.merge_peer(drained));
        assert_eq!(
            rank_candidates("chat-1", &node2.snapshot(), None)
                .into_iter()
                .map(|p| p.node_id)
                .collect::<Vec<_>>(),
            vec![2]
        );

        assert!(node1.resume_self_from_drain());
        let resumed = node1.self_record();
        assert_eq!(resumed.state, PeerState::Alive);
        assert_eq!(resumed.free_capacity, 64);
        assert_eq!(resumed.incarnation, 3);
        assert!(node2.merge_peer(resumed));
        assert_eq!(rank_candidates("chat-1", &node2.snapshot(), None).len(), 2);
    }

    #[test]
    fn update_peer_addr_handles_add_change_unchanged_and_ignores_self() {
        let self_addr: SocketAddr = "127.0.0.1:7001".parse().expect("self addr");
        let self_rec = PeerRecord {
            node_id: 1,
            boot_id: 1,
            addr: self_addr,
            role: NodeRole::Voter,
            state: PeerState::Alive,
            incarnation: 1,
            free_capacity: 64,
            capabilities: Vec::new(),
            zone: String::new(),
            addr_epoch: 0,
        };
        let membership = Membership::new(self_rec, [1, 2, 3]);

        // Self node is never overwritten via peer seed updates.
        let other_addr: SocketAddr = "127.0.0.1:9999".parse().expect("other addr");
        assert_eq!(
            membership.update_peer_addr(1, other_addr),
            PeerAddrChange::Unchanged
        );
        assert_eq!(membership.addr_of(1), Some(self_addr));

        // Unknown voter is inserted as NodeRole::Voter.
        let v2_old: SocketAddr = "127.0.0.1:7002".parse().expect("v2 old");
        assert_eq!(
            membership.update_peer_addr(2, v2_old),
            PeerAddrChange::Added
        );
        assert_eq!(membership.addr_of(2), Some(v2_old));
        assert_eq!(membership.role_of(2), Some(NodeRole::Voter));
        assert_eq!(
            membership.update_peer_addr(2, v2_old),
            PeerAddrChange::Unchanged
        );

        // Existing peer with higher boot_id/incarnation still gets its address updated by DNS
        // via `addr_epoch` WITHOUT mutating peer 2's authoritative SWIM `incarnation`!
        assert!(membership.merge_peer(PeerRecord {
            node_id: 2,
            boot_id: 5,
            addr: v2_old,
            role: NodeRole::Voter,
            state: PeerState::Suspect,
            incarnation: 3,
            free_capacity: 42,
            capabilities: vec!["profile/v1".into()],
            zone: String::from("az-a"),
            addr_epoch: 0,
        }));
        let v2_new: SocketAddr = "127.0.0.1:7102".parse().expect("v2 new");
        assert_eq!(
            membership.update_peer_addr(2, v2_new),
            PeerAddrChange::Changed(v2_old)
        );
        assert_eq!(membership.addr_of(2), Some(v2_new));
        let rec = membership
            .snapshot()
            .into_iter()
            .find(|p| p.node_id == 2)
            .expect("peer 2");
        assert_eq!(rec.boot_id, 5);
        assert_eq!(rec.incarnation, 3);
        assert!(rec.addr_epoch >= 2);
        assert_eq!(rec.free_capacity, 42);

        // Stale gossip with the old incarnation and old IP must NOT revert the DNS-updated IP,
        // yet peer 2 announcing Draining at incarnation 4 IS accepted while preserving `v2_new`!
        assert!(!membership.merge_peer(PeerRecord {
            node_id: 2,
            boot_id: 5,
            addr: v2_old,
            role: NodeRole::Voter,
            state: PeerState::Suspect,
            incarnation: 3,
            free_capacity: 42,
            capabilities: vec!["profile/v1".into()],
            zone: String::from("az-a"),
            addr_epoch: 0,
        }));
        assert_eq!(membership.addr_of(2), Some(v2_new));
        assert!(membership.merge_peer(PeerRecord {
            node_id: 2,
            boot_id: 5,
            addr: v2_old,
            role: NodeRole::Voter,
            state: PeerState::Draining,
            incarnation: 4,
            free_capacity: 0,
            capabilities: vec!["profile/v1".into()],
            zone: String::from("az-a"),
            addr_epoch: 0,
        }));
        let after_drain = membership
            .snapshot()
            .into_iter()
            .find(|p| p.node_id == 2)
            .expect("peer 2");
        assert_eq!(after_drain.state, PeerState::Draining);
        assert_eq!(after_drain.addr, v2_new);
        assert!(membership.mark_dead(2).is_some());

        // Unknown non-voter is inserted as NodeRole::Worker.
        let worker_addr: SocketAddr = "127.0.0.1:7009".parse().expect("worker addr");
        assert_eq!(
            membership.update_peer_addr(9, worker_addr),
            PeerAddrChange::Added
        );
        assert_eq!(membership.role_of(9), Some(NodeRole::Worker));
    }
}
