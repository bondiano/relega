//! Metadata control plane (Shard 0): dynamic `u32` shard routing epochs, key-range
//! descriptors, online split/merge transitions, and cluster-wide [`ClusterMigrationCoordinator`].

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use relega_cluster::NodeId;
use relega_cluster_net::{
    ClusterError, ClusterNode, MigrationCoordinatorFuture, MigrationLeaseCoordinator,
    MigrationLeaseOutcome,
};
use relega_storage::{Clock, SystemClock};
use serde::{Deserialize, Serialize};

use crate::protocol::{DurableQuery, DurableQueryReply, duration_ms, stream_routing_key};

/// Logical shard identifier (`u32`, removing the legacy `u8` 256-shard static limit).
pub type ShardId = u32;

/// Reserved Metadata Control Plane shard ID (`0`).
pub const METADATA_SHARD_ID: ShardId = 0;

/// Stable `Command::OpaqueLog` namespace tag (`"RELM"`) owned by the metadata control plane.
pub const METADATA_LOG_NAMESPACE: u64 = 0x5245_4C4D;

/// Strictly monotonic shard routing epoch incremented on every split, merge, or voter change.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ShardEpoch(pub u64);

impl ShardEpoch {
    /// Raw numeric epoch value.
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Return the next strictly higher epoch.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Lifecycle state of one managed data shard in [`RoutingTable`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShardState {
    /// Serving reads and writes normally for `[range_lo, range_hi)`.
    Active,
    /// Two-phase online split in progress toward `child_id` at `split_key`.
    Splitting {
        /// Newly allocated child shard receiving `[split_key, range_hi)`.
        child_id: ShardId,
        /// Inclusive lower key bound of `child_id` (exclusive upper bound of parent after cutover).
        split_key: Vec<u8>,
    },
    /// Voter membership migration in progress.
    Migrating {
        /// Target voter set being transitioned into.
        target_voters: Vec<NodeId>,
    },
    /// Two-phase online merge in progress with adjacent `sibling_id`.
    Merging {
        /// Adjacent shard participating in the merge.
        sibling_id: ShardId,
    },
}

/// Authoritative routing descriptor for one data shard in the metadata table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardDescriptor {
    /// Unique `u32` shard identifier.
    pub shard_id: ShardId,
    /// Strictly monotonic epoch fencing stale clients across splits/merges.
    pub epoch: ShardEpoch,
    /// Inclusive lower key bound (empty slice represents `-infinity`).
    pub range_lo: Vec<u8>,
    /// Exclusive upper key bound (empty slice represents `+infinity`).
    pub range_hi: Vec<u8>,
    /// Current consensus voters hosting this shard.
    pub voters: Vec<NodeId>,
    /// Lifecycle state.
    pub state: ShardState,
}

impl ShardDescriptor {
    /// Construct a full-keyspace active shard covering `[-inf, +inf)` at epoch `1`.
    #[must_use]
    pub fn full_range(shard_id: ShardId, voters: Vec<NodeId>) -> Self {
        Self {
            shard_id,
            epoch: ShardEpoch(1),
            range_lo: Vec::new(),
            range_hi: Vec::new(),
            voters,
            state: ShardState::Active,
        }
    }

    /// Return `true` iff `key` lies inside this shard's half-open `[range_lo, range_hi)`.
    #[must_use]
    pub fn contains_key(&self, key: &[u8]) -> bool {
        range_contains(&self.range_lo, &self.range_hi, key)
    }
}

/// Check whether `key` falls inside half-open `[range_lo, range_hi)` where empty bounds
/// denote open infinity (`range_lo.is_empty()` = `-inf`, `range_hi.is_empty()` = `+inf`).
#[must_use]
pub fn range_contains(range_lo: &[u8], range_hi: &[u8], key: &[u8]) -> bool {
    let lo_ok = range_lo.is_empty() || key >= range_lo;
    let hi_ok = range_hi.is_empty() || key < range_hi;
    lo_ok && hi_ok
}

/// Check whether `split_key` strictly divides `(range_lo, range_hi)` into two non-empty halves.
#[must_use]
pub fn is_valid_split_key(range_lo: &[u8], range_hi: &[u8], split_key: &[u8]) -> bool {
    if split_key.is_empty() {
        return false;
    }
    let above_lo = range_lo.is_empty() || split_key > range_lo;
    let below_hi = range_hi.is_empty() || split_key < range_hi;
    above_lo && below_hi
}

/// Authoritative cluster routing table replicated via Metadata Shard 0.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingTable {
    /// Strictly monotonic table version incremented on every metadata mutation.
    pub version: u64,
    /// Managed data shards keyed by [`ShardId`].
    pub shards: BTreeMap<ShardId, ShardDescriptor>,
}

impl RoutingTable {
    /// Locate the shard owning raw routing `key`.
    #[must_use]
    pub fn route_key(&self, key: &[u8]) -> Option<&ShardDescriptor> {
        if self.shards.len() <= 8 {
            return self.shards.values().find(|desc| desc.contains_key(key));
        }
        let sorted = self.sorted_by_range();
        Self::route_key_in_sorted(&sorted, key)
    }

    /// Return all descriptors ordered by ascending inclusive `range_lo` for O(log N) routing.
    #[must_use]
    pub fn sorted_by_range(&self) -> Vec<&ShardDescriptor> {
        let mut sorted: Vec<&ShardDescriptor> = self.shards.values().collect();
        sorted.sort_by(|a, b| a.range_lo.cmp(&b.range_lo));
        sorted
    }

    /// Binary-search `sorted` (ordered by `range_lo`) for the shard owning `key`.
    #[must_use]
    pub fn route_key_in_sorted<'a>(
        sorted: &[&'a ShardDescriptor],
        key: &[u8],
    ) -> Option<&'a ShardDescriptor> {
        if sorted.is_empty() {
            return None;
        }
        let idx = sorted.partition_point(|desc| desc.range_lo.as_slice() <= key);
        if idx > 0 && sorted[idx - 1].contains_key(key) {
            return Some(sorted[idx - 1]);
        }
        sorted.iter().copied().find(|desc| desc.contains_key(key))
    }

    /// Locate the shard owning actor `address`.
    #[must_use]
    pub fn route_address(&self, address: &str) -> Option<&ShardDescriptor> {
        self.route_key(address.as_bytes())
    }

    /// Route `key` while avoiding an already-redirected non-Active shard during split/merge.
    #[must_use]
    pub fn route_after_redirect(
        &self,
        key: &str,
        redirected_from: Option<ShardId>,
    ) -> Option<&ShardDescriptor> {
        self.route_address(key).filter(|desc| {
            redirected_from != Some(desc.shard_id) || matches!(desc.state, ShardState::Active)
        })
    }

    /// Locate the shard owning fact `stream_id` (`es:<address>` co-locates with `<address>`).
    #[must_use]
    pub fn route_stream(&self, stream_id: &str) -> Option<&ShardDescriptor> {
        let routing_key = stream_routing_key(stream_id);
        self.route_key(routing_key.as_bytes())
    }

    /// Return all data shards in ascending [`ShardId`] order.
    #[must_use]
    pub fn data_shards(&self) -> Vec<&ShardDescriptor> {
        self.shards.values().collect()
    }
}

/// Replicated per-chat migration lease and cooldown record preventing multi-node ping-pong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationLeaseRecord {
    /// Monotonic lease identifier allocated by Metadata Shard 0.
    #[serde(default)]
    pub lease_id: u64,
    /// Canonical chat key string (`bot:chat:scope`).
    pub chat_key: String,
    /// Node currently orchestrating the migration.
    pub source_node: NodeId,
    /// Intended migration destination node.
    pub target_node: NodeId,
    /// Primary HRW home node recorded for move-back decisions.
    pub home_node: NodeId,
    /// Lease expiry timestamp in epoch milliseconds.
    pub lease_expires_ms: u64,
    /// Cooldown expiry timestamp in epoch milliseconds.
    pub cooldown_until_ms: u64,
    /// True while a migration transaction is actively holding the lease.
    pub active: bool,
}

/// Crash-recovery metadata persisted on Shard 0 for an in-flight online split.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSplitMeta {
    /// Newly allocated child shard ID.
    pub child_id: ShardId,
    /// Inclusive lower bound of child shard.
    pub split_key: Vec<u8>,
    /// Target voters hosting `child_id`.
    pub child_voters: Vec<NodeId>,
    /// Monotonic epoch assigned to `child_id` upon activation.
    pub child_epoch: ShardEpoch,
    /// Globally unique range-copy transfer identifier allocated by Shard 0.
    pub transfer_id: u64,
}

/// Wire mirror of [`MigrationLeaseOutcome`] serialized in [`MetadataReply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireMigrationLeaseOutcome {
    /// Lease acquired exclusively across the cluster.
    Granted,
    /// Another node currently holds a live unexpired migration lease.
    InFlight,
    /// Cluster-wide cooldown window has not elapsed yet.
    Cooldown {
        /// Remaining cooldown in milliseconds.
        remaining_ms: u64,
    },
}

impl From<WireMigrationLeaseOutcome> for MigrationLeaseOutcome {
    fn from(outcome: WireMigrationLeaseOutcome) -> Self {
        match outcome {
            WireMigrationLeaseOutcome::Granted => Self::Granted,
            WireMigrationLeaseOutcome::InFlight => Self::InFlight,
            WireMigrationLeaseOutcome::Cooldown { remaining_ms } => Self::Cooldown {
                remaining: Duration::from_millis(remaining_ms),
            },
        }
    }
}

/// Complete replicated state of the Metadata Shard (Shard 0).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataState {
    /// Current shard routing table.
    pub routing: RoutingTable,
    /// Cluster-wide active migration leases and cooldowns keyed by `chat_key`.
    pub migration_leases: BTreeMap<String, MigrationLeaseRecord>,
    /// In-flight split descriptors keyed by `parent_id` for crash-resumable reconciliation.
    #[serde(default)]
    pub pending_splits: BTreeMap<ShardId, PendingSplitMeta>,
    /// Monotonic next shard ID allocator.
    #[serde(default)]
    pub next_shard_id: ShardId,
    /// Monotonic cluster-wide epoch watermark so child shards never reset to epoch `1`.
    #[serde(default)]
    pub next_epoch: u64,
    /// Monotonic globally unique transfer ID for MVCC range copies.
    #[serde(default)]
    pub next_transfer_id: u64,
    /// Monotonic migration lease ID allocator.
    #[serde(default)]
    pub next_lease_id: u64,
}

/// Replicated mutation replicated through Metadata Shard 0 under [`METADATA_LOG_NAMESPACE`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MetadataOp {
    /// Idempotently initialize the routing table with `initial_shards` (no-op if already initialized).
    Bootstrap {
        /// Initial data shard descriptors partitioning the keyspace.
        initial_shards: Vec<ShardDescriptor>,
    },
    /// Register an additional shard descriptor directly.
    RegisterShard {
        /// Descriptor to register.
        descriptor: ShardDescriptor,
    },
    /// Phase 1 of online shard split: mark `parent_id` as `Splitting` and bump its epoch.
    BeginSplit {
        /// Existing parent shard to split.
        parent_id: ShardId,
        /// New child shard ID to host `[split_key, parent.range_hi)`.
        child_id: ShardId,
        /// Split boundary key strictly inside `(parent.range_lo, parent.range_hi)`.
        split_key: Vec<u8>,
        /// Consensus voters that will host `child_id`.
        child_voters: Vec<NodeId>,
    },
    /// Phase 2 of online shard split: atomically shrink `parent_id` to `[lo, split_key)`
    /// and activate `child_id` on `[split_key, hi)`.
    CommitSplit {
        /// Parent shard ID.
        parent_id: ShardId,
        /// Child shard ID.
        child_id: ShardId,
        /// Split boundary key matching `BeginSplit`.
        split_key: Vec<u8>,
        /// Consensus voters hosting `child_id`.
        child_voters: Vec<NodeId>,
        /// Parent consensus slot at which the cutover fence committed.
        cutover_slot: u64,
    },
    /// Abort an in-progress split on `parent_id` before cutover, returning it to `Active`.
    AbortSplit {
        /// Parent shard ID.
        parent_id: ShardId,
    },
    /// Phase 1 of online shard merge: mark adjacent `left_id` and `right_id` as `Merging`.
    BeginMerge {
        /// Lower key-range shard that will absorb `right_id`.
        left_id: ShardId,
        /// Upper key-range shard being drained into `left_id`.
        right_id: ShardId,
    },
    /// Phase 2 of online shard merge: expand `left_id` to cover `right_id`'s upper bound
    /// and retire `right_id`.
    CommitMerge {
        /// Surviving expanded shard ID.
        left_id: ShardId,
        /// Retired upper shard ID.
        right_id: ShardId,
    },
    /// Abort an in-progress merge before cutover.
    AbortMerge {
        /// Lower shard ID.
        left_id: ShardId,
        /// Upper shard ID.
        right_id: ShardId,
    },
    /// Update consensus voter list for `shard_id` and bump its epoch.
    UpdateShardVoters {
        /// Target shard ID.
        shard_id: ShardId,
        /// New voter set.
        voters: Vec<NodeId>,
    },
    /// Atomically check cluster-wide lease & cooldown and acquire a migration lease for `chat_key`.
    AcquireMigrationLease {
        /// Canonical chat key string.
        chat_key: String,
        /// Source node proposing migration.
        source_node: NodeId,
        /// Destination candidate node.
        target_node: NodeId,
        /// Primary HRW home node.
        home_node: NodeId,
        /// Deterministic timestamp in epoch milliseconds.
        now_ms: u64,
        /// Lease TTL in milliseconds.
        lease_ttl_ms: u64,
        /// Cluster-wide cooldown duration in milliseconds.
        cooldown_ms: u64,
    },
    /// Release an active migration lease and record cluster-wide cooldown completion timestamp.
    FinishMigrationLease {
        /// Canonical chat key string.
        chat_key: String,
        /// Node releasing the lease.
        source_node: NodeId,
        /// Deterministic timestamp in epoch milliseconds.
        now_ms: u64,
        /// Cooldown duration in milliseconds starting from `now_ms`.
        cooldown_ms: u64,
    },
}

/// Linearizable `ReadIndex` query served by Metadata Shard 0.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MetadataQuery {
    /// Fetch the current authoritative [`RoutingTable`].
    GetRoutingTable,
    /// Inspect the cluster-wide migration lease/cooldown record for `chat_key`.
    GetMigrationLease {
        /// Canonical chat key string.
        chat_key: String,
    },
    /// Fetch the full replicated [`MetadataState`] (including pending splits and allocators).
    GetMetadataState,
}

/// Reply returned by Metadata Shard 0 mutations and queries.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MetadataReply {
    /// Authoritative routing table snapshot.
    RoutingTable(RoutingTable),
    /// Full replicated metadata state.
    FullState(MetadataState),
    /// Updated shard descriptor.
    Shard(ShardDescriptor),
    /// Outcome of [`MetadataOp::AcquireMigrationLease`].
    MigrationLease(WireMigrationLeaseOutcome),
    /// Migration lease record lookup result.
    OptMigrationLease(Option<MigrationLeaseRecord>),
    /// Empty success.
    Unit,
    /// Validation or precondition error.
    Err(String),
}

/// Deterministically apply one [`MetadataOp`] to `state`.
#[expect(
    clippy::too_many_lines,
    reason = "dispatches all metadata routing and migration lease state transitions atomically"
)]
pub(crate) fn apply_metadata_op(state: &mut MetadataState, op: MetadataOp) -> MetadataReply {
    match op {
        MetadataOp::Bootstrap { initial_shards } => {
            if state.routing.version > 0 {
                return MetadataReply::RoutingTable(state.routing.clone());
            }
            if initial_shards.is_empty() {
                return MetadataReply::Err(String::from("bootstrap requires at least one shard"));
            }
            for desc in initial_shards {
                state.next_shard_id = state.next_shard_id.max(desc.shard_id.saturating_add(1));
                state.next_epoch = state.next_epoch.max(desc.epoch.as_u64());
                state.routing.shards.insert(desc.shard_id, desc);
            }
            state.routing.version = 1;
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::RegisterShard { descriptor } => {
            if state.routing.shards.contains_key(&descriptor.shard_id) {
                return MetadataReply::Err(format!(
                    "shard {} already registered",
                    descriptor.shard_id
                ));
            }
            state.next_shard_id = state
                .next_shard_id
                .max(descriptor.shard_id.saturating_add(1));
            state.next_epoch = state.next_epoch.max(descriptor.epoch.as_u64());
            state.routing.shards.insert(descriptor.shard_id, descriptor);
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::BeginSplit {
            parent_id,
            child_id,
            split_key,
            child_voters,
        } => {
            if child_voters.is_empty() {
                return MetadataReply::Err(String::from("child_voters cannot be empty"));
            }
            if child_id == METADATA_SHARD_ID || state.routing.shards.contains_key(&child_id) {
                return MetadataReply::Err(format!("child shard {child_id} is unavailable"));
            }
            let Some(parent) = state.routing.shards.get_mut(&parent_id) else {
                return MetadataReply::Err(format!("parent shard {parent_id} not found"));
            };
            if parent.state != ShardState::Active {
                return MetadataReply::Err(format!(
                    "parent shard {parent_id} is not Active ({:?})",
                    parent.state
                ));
            }
            if !is_valid_split_key(&parent.range_lo, &parent.range_hi, &split_key) {
                return MetadataReply::Err(String::from(
                    "split_key must lie strictly inside parent shard range",
                ));
            }
            // Keep `parent.epoch` unchanged during BeginSplit so parent's surviving `[lo, split_key)`
            // keys remain fully readable/writable without epoch mismatch during range copy!
            state.next_shard_id = state.next_shard_id.max(child_id.saturating_add(1));
            state.next_epoch = state
                .next_epoch
                .max(parent.epoch.as_u64())
                .saturating_add(1);
            let child_epoch = ShardEpoch(state.next_epoch);
            state.next_transfer_id = state.next_transfer_id.saturating_add(1);
            let transfer_id = state.next_transfer_id;
            parent.state = ShardState::Splitting {
                child_id,
                split_key: split_key.clone(),
            };
            let updated = parent.clone();
            state.pending_splits.insert(
                parent_id,
                PendingSplitMeta {
                    child_id,
                    split_key,
                    child_voters,
                    child_epoch,
                    transfer_id,
                },
            );
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::Shard(updated)
        }
        MetadataOp::CommitSplit {
            parent_id,
            child_id,
            split_key,
            child_voters,
            cutover_slot: _,
        } => {
            let Some(parent) = state.routing.shards.get(&parent_id).cloned() else {
                return MetadataReply::Err(format!("parent shard {parent_id} not found"));
            };
            match &parent.state {
                ShardState::Splitting {
                    child_id: expected_child,
                    split_key: expected_key,
                } if *expected_child == child_id && *expected_key == split_key => {}
                other => {
                    return MetadataReply::Err(format!(
                        "parent shard {parent_id} state mismatch for CommitSplit: {other:?}"
                    ));
                }
            }
            let pending_meta = state.pending_splits.remove(&parent_id);
            let next_parent_epoch = ShardEpoch(
                state
                    .next_epoch
                    .max(parent.epoch.as_u64())
                    .saturating_add(1),
            );
            state.next_epoch = next_parent_epoch.as_u64();
            let child_epoch = pending_meta.map_or(next_parent_epoch, |m| m.child_epoch);
            let child_desc = ShardDescriptor {
                shard_id: child_id,
                epoch: child_epoch,
                range_lo: split_key.clone(),
                range_hi: parent.range_hi.clone(),
                voters: child_voters,
                state: ShardState::Active,
            };
            let mut next_parent = parent;
            next_parent.range_hi = split_key;
            next_parent.epoch = next_parent_epoch;
            next_parent.state = ShardState::Active;
            state.routing.shards.insert(parent_id, next_parent);
            state.routing.shards.insert(child_id, child_desc);
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::AbortSplit { parent_id } => {
            let Some(parent) = state.routing.shards.get_mut(&parent_id) else {
                return MetadataReply::Err(format!("parent shard {parent_id} not found"));
            };
            let _ = state.pending_splits.remove(&parent_id);
            if matches!(parent.state, ShardState::Splitting { .. }) {
                parent.state = ShardState::Active;
                state.next_epoch = state
                    .next_epoch
                    .max(parent.epoch.as_u64())
                    .saturating_add(1);
                parent.epoch = ShardEpoch(state.next_epoch);
                state.routing.version = state.routing.version.saturating_add(1);
            }
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::BeginMerge { left_id, right_id } => {
            let Some(left) = state.routing.shards.get(&left_id).cloned() else {
                return MetadataReply::Err(format!("left shard {left_id} not found"));
            };
            let Some(right) = state.routing.shards.get(&right_id).cloned() else {
                return MetadataReply::Err(format!("right shard {right_id} not found"));
            };
            if left.state != ShardState::Active || right.state != ShardState::Active {
                return MetadataReply::Err(String::from("both shards must be Active to merge"));
            }
            if left.range_hi.is_empty() || left.range_hi != right.range_lo {
                return MetadataReply::Err(String::from(
                    "merge requires adjacent shards where left.range_hi == right.range_lo",
                ));
            }
            if let Some(left_mut) = state.routing.shards.get_mut(&left_id) {
                left_mut.epoch = left_mut.epoch.next();
                left_mut.state = ShardState::Merging {
                    sibling_id: right_id,
                };
            }
            if let Some(right_mut) = state.routing.shards.get_mut(&right_id) {
                right_mut.epoch = right_mut.epoch.next();
                right_mut.state = ShardState::Merging {
                    sibling_id: left_id,
                };
            }
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::CommitMerge { left_id, right_id } => {
            let Some(left) = state.routing.shards.get(&left_id).cloned() else {
                return MetadataReply::Err(format!("left shard {left_id} not found"));
            };
            let Some(right) = state.routing.shards.get(&right_id).cloned() else {
                return MetadataReply::Err(format!("right shard {right_id} not found"));
            };
            if left.state
                != (ShardState::Merging {
                    sibling_id: right_id,
                })
                || right.state
                    != (ShardState::Merging {
                        sibling_id: left_id,
                    })
            {
                return MetadataReply::Err(String::from(
                    "shards are not in matching Merging state for CommitMerge",
                ));
            }
            let mut merged = left;
            merged.range_hi = right.range_hi;
            merged.epoch = merged.epoch.next();
            merged.state = ShardState::Active;
            state.routing.shards.insert(left_id, merged);
            state.routing.shards.remove(&right_id);
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::AbortMerge { left_id, right_id } => {
            if let Some(left) = state.routing.shards.get_mut(&left_id)
                && left.state
                    == (ShardState::Merging {
                        sibling_id: right_id,
                    })
            {
                left.state = ShardState::Active;
                left.epoch = left.epoch.next();
            }
            if let Some(right) = state.routing.shards.get_mut(&right_id)
                && right.state
                    == (ShardState::Merging {
                        sibling_id: left_id,
                    })
            {
                right.state = ShardState::Active;
                right.epoch = right.epoch.next();
            }
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::RoutingTable(state.routing.clone())
        }
        MetadataOp::UpdateShardVoters { shard_id, voters } => {
            if voters.is_empty() {
                return MetadataReply::Err(String::from("voters cannot be empty"));
            }
            let Some(desc) = state.routing.shards.get_mut(&shard_id) else {
                return MetadataReply::Err(format!("shard {shard_id} not found"));
            };
            desc.voters = voters;
            desc.epoch = desc.epoch.next();
            let updated = desc.clone();
            state.routing.version = state.routing.version.saturating_add(1);
            MetadataReply::Shard(updated)
        }
        MetadataOp::AcquireMigrationLease {
            chat_key,
            source_node,
            target_node,
            home_node,
            now_ms,
            lease_ttl_ms,
            cooldown_ms,
        } => {
            if state.migration_leases.len() > 1024 {
                state.migration_leases.retain(|_, rec| {
                    (rec.active && now_ms < rec.lease_expires_ms) || now_ms < rec.cooldown_until_ms
                });
            }
            if let Some(existing) = state.migration_leases.get(&chat_key) {
                if existing.active && now_ms < existing.lease_expires_ms {
                    return MetadataReply::MigrationLease(WireMigrationLeaseOutcome::InFlight);
                }
                let effective_cooldown_until = existing
                    .cooldown_until_ms
                    .max(existing.lease_expires_ms.saturating_add(cooldown_ms));
                if !existing.active && now_ms < existing.cooldown_until_ms {
                    return MetadataReply::MigrationLease(WireMigrationLeaseOutcome::Cooldown {
                        remaining_ms: existing.cooldown_until_ms.saturating_sub(now_ms),
                    });
                }
                if existing.active
                    && now_ms >= existing.lease_expires_ms
                    && now_ms < effective_cooldown_until
                {
                    return MetadataReply::MigrationLease(WireMigrationLeaseOutcome::Cooldown {
                        remaining_ms: effective_cooldown_until.saturating_sub(now_ms),
                    });
                }
            }
            state.next_lease_id = state.next_lease_id.saturating_add(1);
            let rec = MigrationLeaseRecord {
                lease_id: state.next_lease_id,
                chat_key: chat_key.clone(),
                source_node,
                target_node,
                home_node,
                lease_expires_ms: now_ms.saturating_add(lease_ttl_ms.max(1)),
                cooldown_until_ms: 0,
                active: true,
            };
            state.migration_leases.insert(chat_key, rec);
            MetadataReply::MigrationLease(WireMigrationLeaseOutcome::Granted)
        }
        MetadataOp::FinishMigrationLease {
            chat_key,
            source_node,
            now_ms,
            cooldown_ms,
        } => {
            if let Some(existing) = state.migration_leases.get_mut(&chat_key)
                && existing.source_node == source_node
            {
                existing.active = false;
                existing.lease_expires_ms = now_ms;
                existing.cooldown_until_ms = now_ms.saturating_add(cooldown_ms);
            }
            MetadataReply::Unit
        }
    }
}

/// Evaluate one linearizable [`MetadataQuery`] against `state`.
pub(crate) fn run_metadata_query(state: &MetadataState, query: MetadataQuery) -> MetadataReply {
    match query {
        MetadataQuery::GetRoutingTable => MetadataReply::RoutingTable(state.routing.clone()),
        MetadataQuery::GetMigrationLease { chat_key } => {
            MetadataReply::OptMigrationLease(state.migration_leases.get(&chat_key).cloned())
        }
        MetadataQuery::GetMetadataState => MetadataReply::FullState(state.clone()),
    }
}

/// Client speaking to Metadata Shard 0 for routing epochs, split/merge control, and migration leases.
#[derive(Clone, Debug)]
pub struct MetadataClient<C = SystemClock> {
    node: ClusterNode,
    metadata_shard: ShardId,
    clock: C,
    deadline: Duration,
}

impl MetadataClient<SystemClock> {
    /// Construct a [`MetadataClient`] speaking to [`METADATA_SHARD_ID`] (`0`) using [`SystemClock`].
    #[must_use]
    pub fn new(node: ClusterNode) -> Self {
        Self::with_clock(node, METADATA_SHARD_ID, SystemClock)
    }
}

fn meta_err(msg: impl Into<String>) -> ClusterError {
    ClusterError::Io(io::Error::other(msg.into()))
}

impl<C: Clock> MetadataClient<C> {
    /// Construct a [`MetadataClient`] with an explicit metadata shard ID and deterministic [`Clock`].
    #[must_use]
    pub const fn with_clock(node: ClusterNode, metadata_shard: ShardId, clock: C) -> Self {
        Self {
            node,
            metadata_shard,
            clock,
            deadline: Duration::from_secs(5),
        }
    }

    /// Override per-RPC consensus / `ReadIndex` deadline.
    #[must_use]
    pub const fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Metadata shard ID (`0` by default).
    #[must_use]
    pub const fn metadata_shard(&self) -> ShardId {
        self.metadata_shard
    }

    /// Borrow underlying [`ClusterNode`].
    #[must_use]
    pub const fn cluster_node(&self) -> &ClusterNode {
        &self.node
    }

    async fn propose(&self, op: MetadataOp) -> Result<MetadataReply, ClusterError> {
        let bytes =
            serde_json::to_vec(&op).map_err(|e| meta_err(format!("encode MetadataOp: {e}")))?;
        let shard = usize::try_from(self.metadata_shard)
            .map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        let (_, reply_bytes) = self
            .node
            .propose_opaque(shard, METADATA_LOG_NAMESPACE, bytes, self.deadline)
            .await?;
        let reply: MetadataReply = serde_json::from_slice(&reply_bytes)
            .map_err(|e| meta_err(format!("decode MetadataReply: {e}")))?;
        if let MetadataReply::Err(msg) = reply {
            return Err(meta_err(format!("metadata error: {msg}")));
        }
        Ok(reply)
    }

    async fn query(&self, query: MetadataQuery) -> Result<MetadataReply, ClusterError> {
        let bytes = serde_json::to_vec(&DurableQuery::Metadata(query))
            .map_err(|e| meta_err(format!("encode MetadataQuery: {e}")))?;
        let shard = usize::try_from(self.metadata_shard)
            .map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        let reply_bytes = self.node.query_opaque(shard, bytes, self.deadline).await?;
        let outer: DurableQueryReply = serde_json::from_slice(&reply_bytes)
            .map_err(|e| meta_err(format!("decode MetadataQueryReply: {e}")))?;
        match outer {
            DurableQueryReply::Metadata(MetadataReply::Err(msg)) => {
                Err(meta_err(format!("metadata error: {msg}")))
            }
            DurableQueryReply::Metadata(reply) => Ok(reply),
            DurableQueryReply::Err(err) => Err(meta_err(format!("metadata query error: {err:?}"))),
            _ => Err(meta_err("unexpected reply for MetadataQuery")),
        }
    }

    /// Idempotently initialize Metadata Shard 0 with `initial_shards`.
    pub async fn bootstrap(
        &self,
        initial_shards: Vec<ShardDescriptor>,
    ) -> Result<RoutingTable, ClusterError> {
        match self
            .propose(MetadataOp::Bootstrap { initial_shards })
            .await?
        {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for Bootstrap")),
        }
    }

    /// Linearizable `ReadIndex` fetch of the authoritative [`RoutingTable`].
    pub async fn routing_table(&self) -> Result<RoutingTable, ClusterError> {
        match self.query(MetadataQuery::GetRoutingTable).await? {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for GetRoutingTable")),
        }
    }

    /// Linearizable `ReadIndex` fetch of the full replicated [`MetadataState`].
    pub async fn full_state(&self) -> Result<MetadataState, ClusterError> {
        match self.query(MetadataQuery::GetMetadataState).await? {
            MetadataReply::FullState(state) => Ok(state),
            _ => Err(meta_err("unexpected reply for GetMetadataState")),
        }
    }

    /// Phase 1 of online split: mark `parent_id` as `Splitting` in Metadata Shard 0.
    pub async fn begin_split(
        &self,
        parent_id: ShardId,
        child_id: ShardId,
        split_key: Vec<u8>,
        child_voters: Vec<NodeId>,
    ) -> Result<ShardDescriptor, ClusterError> {
        match self
            .propose(MetadataOp::BeginSplit {
                parent_id,
                child_id,
                split_key,
                child_voters,
            })
            .await?
        {
            MetadataReply::Shard(desc) => Ok(desc),
            _ => Err(meta_err("unexpected reply for BeginSplit")),
        }
    }

    /// Phase 2 of online split: atomically commit `[lo, split_key)` + `[split_key, hi)`.
    pub async fn commit_split(
        &self,
        parent_id: ShardId,
        child_id: ShardId,
        split_key: Vec<u8>,
        child_voters: Vec<NodeId>,
        cutover_slot: u64,
    ) -> Result<RoutingTable, ClusterError> {
        match self
            .propose(MetadataOp::CommitSplit {
                parent_id,
                child_id,
                split_key,
                child_voters,
                cutover_slot,
            })
            .await?
        {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for CommitSplit")),
        }
    }

    /// Abort an in-progress split before cutover.
    pub async fn abort_split(&self, parent_id: ShardId) -> Result<RoutingTable, ClusterError> {
        match self.propose(MetadataOp::AbortSplit { parent_id }).await? {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for AbortSplit")),
        }
    }

    /// Phase 1 of online merge: mark adjacent `left_id` and `right_id` as `Merging`.
    pub async fn begin_merge(
        &self,
        left_id: ShardId,
        right_id: ShardId,
    ) -> Result<RoutingTable, ClusterError> {
        match self
            .propose(MetadataOp::BeginMerge { left_id, right_id })
            .await?
        {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for BeginMerge")),
        }
    }

    /// Phase 2 of online merge: expand `left_id` and retire `right_id`.
    pub async fn commit_merge(
        &self,
        left_id: ShardId,
        right_id: ShardId,
    ) -> Result<RoutingTable, ClusterError> {
        match self
            .propose(MetadataOp::CommitMerge { left_id, right_id })
            .await?
        {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for CommitMerge")),
        }
    }

    /// Abort an in-progress merge before cutover.
    pub async fn abort_merge(
        &self,
        left_id: ShardId,
        right_id: ShardId,
    ) -> Result<RoutingTable, ClusterError> {
        match self
            .propose(MetadataOp::AbortMerge { left_id, right_id })
            .await?
        {
            MetadataReply::RoutingTable(table) => Ok(table),
            _ => Err(meta_err("unexpected reply for AbortMerge")),
        }
    }

    /// Update the consensus voters for `shard_id` in the routing table.
    pub async fn update_shard_voters(
        &self,
        shard_id: ShardId,
        voters: Vec<NodeId>,
    ) -> Result<ShardDescriptor, ClusterError> {
        match self
            .propose(MetadataOp::UpdateShardVoters { shard_id, voters })
            .await?
        {
            MetadataReply::Shard(desc) => Ok(desc),
            _ => Err(meta_err("unexpected reply for UpdateShardVoters")),
        }
    }

    /// Inspect the cluster-wide migration lease record for `chat_key` via `ReadIndex`.
    pub async fn migration_lease(
        &self,
        chat_key: &str,
    ) -> Result<Option<MigrationLeaseRecord>, ClusterError> {
        match self
            .query(MetadataQuery::GetMigrationLease {
                chat_key: chat_key.to_owned(),
            })
            .await?
        {
            MetadataReply::OptMigrationLease(rec) => Ok(rec),
            _ => Err(meta_err("unexpected reply for GetMigrationLease")),
        }
    }
}

/// Replicated [`MigrationLeaseCoordinator`] backed by Metadata Shard 0, eliminating
/// multi-node auto-migration ping-pong across independent worker controllers.
#[derive(Clone, Debug)]
pub struct ClusterMigrationCoordinator<C = SystemClock> {
    client: MetadataClient<C>,
}

impl<C: Clock> ClusterMigrationCoordinator<C> {
    /// Construct a [`ClusterMigrationCoordinator`] over `client`.
    #[must_use]
    pub const fn new(client: MetadataClient<C>) -> Self {
        Self { client }
    }

    /// Borrow underlying [`MetadataClient`].
    #[must_use]
    pub const fn client(&self) -> &MetadataClient<C> {
        &self.client
    }
}

impl<C: Clock + Clone + Send + Sync + 'static> MigrationLeaseCoordinator
    for ClusterMigrationCoordinator<C>
{
    fn acquire_lease<'a>(
        &'a self,
        chat_key: &'a str,
        source_node: NodeId,
        target_node: NodeId,
        home_node: NodeId,
        lease_ttl: Duration,
        cooldown: Duration,
    ) -> MigrationCoordinatorFuture<'a, Result<MigrationLeaseOutcome, ClusterError>> {
        Box::pin(async move {
            let now_ms = self.client.clock.now_ms();
            match self
                .client
                .propose(MetadataOp::AcquireMigrationLease {
                    chat_key: chat_key.to_owned(),
                    source_node,
                    target_node,
                    home_node,
                    now_ms,
                    lease_ttl_ms: duration_ms(lease_ttl),
                    cooldown_ms: duration_ms(cooldown),
                })
                .await?
            {
                MetadataReply::MigrationLease(outcome) => Ok(outcome.into()),
                _ => Err(meta_err("unexpected reply for AcquireMigrationLease")),
            }
        })
    }

    fn finish_lease<'a>(
        &'a self,
        chat_key: &'a str,
        source_node: NodeId,
        cooldown: Duration,
    ) -> MigrationCoordinatorFuture<'a, Result<(), ClusterError>> {
        Box::pin(async move {
            let now_ms = self.client.clock.now_ms();
            let _ = self
                .client
                .propose(MetadataOp::FinishMigrationLease {
                    chat_key: chat_key.to_owned(),
                    source_node,
                    now_ms,
                    cooldown_ms: duration_ms(cooldown),
                })
                .await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{RoutingTable, ShardDescriptor, ShardState};

    #[test]
    fn redirected_key_waits_for_merge_commit_or_abort() {
        let mut table = RoutingTable::default();
        let mut right = ShardDescriptor::full_range(2, vec![1]);
        right.range_lo = b"m".to_vec();
        right.state = ShardState::Merging { sibling_id: 1 };
        table.shards.insert(2, right);

        assert!(table.route_after_redirect("z", None).is_some());
        assert!(table.route_after_redirect("z", Some(2)).is_none());

        // Abort resumes the same shard. A successful merge moves the key left.
        table.shards.get_mut(&2).expect("right").state = ShardState::Active;
        assert_eq!(
            table
                .route_after_redirect("z", Some(2))
                .expect("abort")
                .shard_id,
            2
        );
        table.shards.remove(&2);
        table
            .shards
            .insert(1, ShardDescriptor::full_range(1, vec![1]));
        assert_eq!(
            table
                .route_after_redirect("z", Some(2))
                .expect("commit")
                .shard_id,
            1
        );
    }
}
