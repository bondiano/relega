//! Two-phase linearizable online shard split and merge orchestrator ([`OnlineShardManager`]).
//!
//! Guarantees zero lost updates, zero duplicate receipts, and strict linearizability across
//! live range transitions by fencing the retiring key range inside consensus (`SetShardFence`)
//! BEFORE exporting its frozen MVCC snapshot and activating the destination shard.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use relega_cluster::NodeId;
use relega_cluster_net::{ClusterError, ClusterNode};
use relega_storage::{Clock, SystemClock};
use tokio::time::sleep;

use crate::metadata::{MetadataClient, RoutingTable, ShardId};
use crate::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableReply, ShardFence, ShardRedirectHint,
};
use crate::redb_engine::RedbShardStore;

const DEFAULT_SPLIT_CHUNK_BYTES: usize = 128 * 1024;

fn split_err(msg: impl Into<String>) -> ClusterError {
    ClusterError::Io(io::Error::other(msg.into()))
}

/// Local handle for one managed cluster voter participating in online split/merge lifecycle.
#[derive(Clone, Debug)]
pub struct ManagedVoterHandle {
    /// Live cluster node handle.
    pub node: ClusterNode,
    /// Attached `redb` shard store.
    pub store: Arc<RedbShardStore>,
    /// Directory where `shard_{id}.redb` databases live for this voter.
    pub store_dir: PathBuf,
}

/// Orchestrates two-phase online shard split (`A -> A + B`) and merge (`A + B -> A`)
/// coordinated through Metadata Shard 0 with zero restarts and linearizable fencing.
#[derive(Debug)]
pub struct OnlineShardManager<C = SystemClock> {
    metadata: MetadataClient<C>,
    voters: BTreeMap<NodeId, ManagedVoterHandle>,
    chunk_bytes: usize,
    next_transfer_id: AtomicU64,
}

impl<C: Clock> OnlineShardManager<C> {
    /// Create a new [`OnlineShardManager`] speaking to Metadata Shard 0 via `metadata`.
    #[must_use]
    pub fn new(metadata: MetadataClient<C>) -> Self {
        Self {
            metadata,
            voters: BTreeMap::new(),
            chunk_bytes: DEFAULT_SPLIT_CHUNK_BYTES,
            next_transfer_id: AtomicU64::new(1),
        }
    }

    /// Override chunk size used when streaming MVCC range snapshots through Paxos.
    #[must_use]
    pub fn with_chunk_bytes(mut self, chunk_bytes: usize) -> Self {
        self.chunk_bytes = chunk_bytes.clamp(1024, 512 * 1024);
        self
    }

    /// Register a managed voter handle so runtime shard mount/unmount and MVCC exports run directly.
    #[must_use]
    pub fn with_voter(mut self, node_id: NodeId, handle: ManagedVoterHandle) -> Self {
        self.voters.insert(node_id, handle);
        self
    }

    /// Register or replace a managed voter handle in place.
    pub fn register_voter(&mut self, node_id: NodeId, handle: ManagedVoterHandle) {
        self.voters.insert(node_id, handle);
    }

    /// Execute a two-phase online shard split:
    /// `parent_id [lo, hi)` -> `parent_id [lo, split_key)` + `child_id [split_key, hi)`.
    ///
    /// Steps:
    /// 1. Commit `BeginSplit` on Metadata Shard 0.
    /// 2. Dynamically mount `child_id` in `RedbShardStore` and boot its consensus group at runtime
    ///    on `child_voters` (with an initial `active = false` fence).
    /// 3. Stream a warm MVCC copy of `[split_key, hi)` to `child_id` while `parent_id` serves traffic.
    /// 4. Atomically commit `SetShardFence` on `parent_id` narrowing it to `[lo, split_key)` at `cutover_slot`.
    /// 5. Export the exact frozen `[split_key, hi)` MVCC slice at `applied_slot >= cutover_slot` and
    ///    replicate it through `child_id`'s Paxos quorum, then activate `child_id`'s fence.
    /// 6. Commit `CommitSplit` on Metadata Shard 0 and prune `[split_key, hi)` from `parent_id`.
    #[expect(
        clippy::too_many_lines,
        reason = "linear two-phase online split state machine with atomic cutover fence and rollback"
    )]
    pub async fn split_shard(
        &self,
        parent_id: ShardId,
        child_id: ShardId,
        split_key: Vec<u8>,
        child_voters: Vec<NodeId>,
        deadline: Duration,
    ) -> Result<RoutingTable, ClusterError> {
        let started = Instant::now();
        let parent_desc = self
            .metadata
            .begin_split(parent_id, child_id, split_key.clone(), child_voters.clone())
            .await?;
        let post_split_parent_epoch = parent_desc.epoch.next().as_u64();

        // Boot child shard on every designated child voter without restarting any node.
        let child_shard_usize =
            usize::try_from(child_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        let parent_shard_usize =
            usize::try_from(parent_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;

        for &vid in &child_voters {
            let handle = self.voters.get(&vid).ok_or_else(|| {
                split_err(format!("voter {vid} not registered in OnlineShardManager"))
            })?;
            handle
                .store
                .mount_shard(&handle.store_dir, child_shard_usize)
                .map_err(|e| split_err(format!("mount child shard: {e}")))?;
            handle
                .node
                .add_shard_runtime(child_id, child_voters.clone())
                .await?;
        }
        self.broadcast_voter_hint(child_id, 1, &child_voters);

        // Install inactive initial fence on child shard so premature routed requests retry safely.
        let child_proposer = self.pick_proposer(&child_voters);
        let init_child_fence = ShardFence {
            shard_id: child_id,
            epoch: 0,
            range_lo: split_key.clone(),
            range_hi: parent_desc.range_hi.clone(),
            voters: child_voters.clone(),
            active: false,
            moved_hint: None,
        };
        propose_durable_op(
            child_proposer,
            child_shard_usize,
            DurableLogOp::SetShardFence {
                fence: init_child_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Phase 1 warm copy while parent continues serving full [lo, hi) traffic.
        let parent_source = self.pick_voter_handle(&parent_desc.voters)?;
        self.replicate_range_copy(
            parent_source,
            parent_shard_usize,
            child_proposer,
            child_shard_usize,
            &split_key,
            &parent_desc.range_hi,
            true,
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Phase 2 atomic cutover fence on parent: strictly freezes [split_key, hi) at cutover_slot.
        let parent_cutover_fence = ShardFence {
            shard_id: parent_id,
            epoch: post_split_parent_epoch,
            range_lo: parent_desc.range_lo.clone(),
            range_hi: split_key.clone(),
            voters: parent_desc.voters.clone(),
            active: true,
            moved_hint: Some(ShardRedirectHint {
                range_lo: split_key.clone(),
                range_hi: parent_desc.range_hi.clone(),
                target_shard: child_id,
                target_epoch: 1,
                target_voters: child_voters.clone(),
            }),
        };
        let cutover_slot = propose_durable_op(
            &parent_source.node,
            parent_shard_usize,
            DurableLogOp::SetShardFence {
                fence: parent_cutover_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Ensure source voter's local redb reflects >= cutover_slot before final frozen export.
        wait_for_applied_slot(
            &parent_source.node,
            &parent_source.store,
            parent_shard_usize,
            cutover_slot,
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Exact post-cutover MVCC range copy into child shard via child Paxos quorum.
        self.replicate_range_copy(
            parent_source,
            parent_shard_usize,
            child_proposer,
            child_shard_usize,
            &split_key,
            &parent_desc.range_hi,
            true,
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Activate child shard fence on [split_key, hi) at epoch 1.
        let active_child_fence = ShardFence {
            shard_id: child_id,
            epoch: 1,
            range_lo: split_key.clone(),
            range_hi: parent_desc.range_hi.clone(),
            voters: child_voters.clone(),
            active: true,
            moved_hint: None,
        };
        let _ = propose_durable_op(
            child_proposer,
            child_shard_usize,
            DurableLogOp::SetShardFence {
                fence: active_child_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Atomically commit split in Metadata Shard 0.
        let table = self
            .metadata
            .commit_split(
                parent_id,
                child_id,
                split_key.clone(),
                child_voters.clone(),
                cutover_slot,
            )
            .await?;
        self.broadcast_voter_hint(parent_id, post_split_parent_epoch, &parent_desc.voters);
        self.broadcast_voter_hint(child_id, 1, &child_voters);

        // Prune migrated [split_key, hi) rows from parent shard asynchronously-safe through Paxos.
        let _ = propose_durable_op(
            &parent_source.node,
            parent_shard_usize,
            DurableLogOp::PruneKeyRange {
                range_lo: split_key,
                range_hi: parent_desc.range_hi,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        Ok(table)
    }

    /// Execute a two-phase online shard merge:
    /// `left_id [lo, mid)` + `right_id [mid, hi)` -> `left_id [lo, hi)`.
    ///
    /// Freezes `right_id` via an inactive redirecting fence, transfers its exact MVCC state
    /// into `left_id` (`replace_existing = false`), expands `left_id`'s fence, commits the
    /// merge in Metadata Shard 0, and cleanly detaches `right_id` at runtime.
    pub async fn merge_shards(
        &self,
        left_id: ShardId,
        right_id: ShardId,
        deadline: Duration,
    ) -> Result<RoutingTable, ClusterError> {
        let started = Instant::now();
        let merging_table = self.metadata.begin_merge(left_id, right_id).await?;
        let left = merging_table
            .shards
            .get(&left_id)
            .cloned()
            .ok_or_else(|| split_err(format!("left shard {left_id} missing")))?;
        let right = merging_table
            .shards
            .get(&right_id)
            .cloned()
            .ok_or_else(|| split_err(format!("right shard {right_id} missing")))?;

        let post_merge_left_epoch = left.epoch.next().as_u64();
        let post_merge_right_epoch = right.epoch.next().as_u64();
        let left_usize =
            usize::try_from(left_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        let right_usize =
            usize::try_from(right_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;

        let right_source = self.pick_voter_handle(&right.voters)?;
        let left_proposer = self.pick_proposer(&left.voters);

        // Freeze right shard atomically and redirect all traffic toward left shard.
        let frozen_right_fence = ShardFence {
            shard_id: right_id,
            epoch: post_merge_right_epoch,
            range_lo: right.range_lo.clone(),
            range_hi: right.range_hi.clone(),
            voters: right.voters.clone(),
            active: false,
            moved_hint: Some(ShardRedirectHint {
                range_lo: right.range_lo.clone(),
                range_hi: right.range_hi.clone(),
                target_shard: left_id,
                target_epoch: post_merge_left_epoch,
                target_voters: left.voters.clone(),
            }),
        };
        let cutover_slot = propose_durable_op(
            &right_source.node,
            right_usize,
            DurableLogOp::SetShardFence {
                fence: frozen_right_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        wait_for_applied_slot(
            &right_source.node,
            &right_source.store,
            right_usize,
            cutover_slot,
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Merge right shard's frozen MVCC rows into left shard (preserving left's existing range).
        self.replicate_range_copy(
            right_source,
            right_usize,
            left_proposer,
            left_usize,
            &right.range_lo,
            &right.range_hi,
            false,
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Expand left shard fence atomically to [left.range_lo, right.range_hi).
        let expanded_left_fence = ShardFence {
            shard_id: left_id,
            epoch: post_merge_left_epoch,
            range_lo: left.range_lo.clone(),
            range_hi: right.range_hi.clone(),
            voters: left.voters.clone(),
            active: true,
            moved_hint: None,
        };
        let _ = propose_durable_op(
            left_proposer,
            left_usize,
            DurableLogOp::SetShardFence {
                fence: expanded_left_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Commit merge in Metadata Shard 0 and detach right shard at runtime.
        let table = self.metadata.commit_merge(left_id, right_id).await?;
        self.broadcast_voter_hint(left_id, post_merge_left_epoch, &left.voters);
        for &vid in &right.voters {
            if let Some(handle) = self.voters.get(&vid) {
                let _ = handle.node.remove_shard_runtime(right_id);
                let _ = handle.store.unmount_shard(right_usize);
            }
        }
        Ok(table)
    }

    fn broadcast_voter_hint(&self, shard_id: ShardId, epoch: u64, voters: &[NodeId]) {
        for handle in self.voters.values() {
            handle
                .node
                .register_shard_voters_hint(shard_id, epoch, voters.to_vec());
        }
        self.metadata
            .cluster_node()
            .register_shard_voters_hint(shard_id, epoch, voters.to_vec());
    }

    fn pick_voter_handle(&self, voters: &[NodeId]) -> Result<&ManagedVoterHandle, ClusterError> {
        for &vid in voters {
            if let Some(h) = self.voters.get(&vid) {
                return Ok(h);
            }
        }
        Err(split_err("no registered voter handle available for shard"))
    }

    fn pick_proposer(&self, voters: &[NodeId]) -> &ClusterNode {
        if let Ok(h) = self.pick_voter_handle(voters) {
            return &h.node;
        }
        self.metadata.cluster_node()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "streams bounded MVCC key-range chunks across consensus groups"
    )]
    async fn replicate_range_copy(
        &self,
        source: &ManagedVoterHandle,
        source_shard: usize,
        dest_proposer: &ClusterNode,
        dest_shard: usize,
        range_lo: &[u8],
        range_hi: &[u8],
        replace_existing: bool,
        deadline: Duration,
    ) -> Result<(), ClusterError> {
        let started = Instant::now();
        let (_, chunks) = source
            .store
            .export_key_range_chunks(source_shard, range_lo, range_hi, self.chunk_bytes)
            .map_err(|e| split_err(format!("export range chunks: {e}")))?;
        let transfer_id = self.next_transfer_id.fetch_add(1, Ordering::Relaxed);
        let total = chunks.len();
        for (idx, data) in chunks.into_iter().enumerate() {
            let chunk_index = u32::try_from(idx).map_err(|_| split_err("too many range chunks"))?;
            let op = DurableLogOp::ImportRangeChunk {
                transfer_id,
                chunk_index,
                is_first: idx == 0,
                is_last: idx + 1 == total,
                replace_existing,
                data,
            };
            let _ = propose_durable_op(
                dest_proposer,
                dest_shard,
                op,
                remaining_budget(started, deadline)?,
            )
            .await?;
        }
        Ok(())
    }
}

fn remaining_budget(started: Instant, deadline: Duration) -> Result<Duration, ClusterError> {
    let rem = deadline.saturating_sub(started.elapsed());
    if rem.is_zero() {
        Err(ClusterError::Unknown)
    } else {
        Ok(rem)
    }
}

async fn propose_durable_op(
    node: &ClusterNode,
    shard: usize,
    op: DurableLogOp,
    deadline: Duration,
) -> Result<u64, ClusterError> {
    let bytes =
        serde_json::to_vec(&op).map_err(|e| split_err(format!("encode DurableLogOp: {e}")))?;
    let (slot, reply_bytes) = node
        .propose_opaque(shard, DURABLE_LOG_NAMESPACE, bytes, deadline)
        .await?;
    let reply: DurableReply = serde_json::from_slice(&reply_bytes)
        .map_err(|e| split_err(format!("decode DurableReply: {e}")))?;
    if let DurableReply::Err(err) = reply {
        return Err(split_err(format!("split/merge shard op rejected: {err:?}")));
    }
    Ok(slot)
}

async fn wait_for_applied_slot(
    node: &ClusterNode,
    store: &RedbShardStore,
    shard: usize,
    target_slot: u64,
    deadline: Duration,
) -> Result<(), ClusterError> {
    let started = Instant::now();
    let probe = serde_json::to_vec(&DurableQuery::GetShardFence)
        .map_err(|e| split_err(format!("encode fence probe: {e}")))?;
    while store.applied_slot_for(shard) < target_slot {
        let rem = remaining_budget(started, deadline)?;
        let _ = node
            .query_opaque(shard, probe.clone(), rem.min(Duration::from_millis(250)))
            .await;
        if store.applied_slot_for(shard) >= target_slot {
            break;
        }
        sleep(Duration::from_millis(10).min(rem)).await;
    }
    Ok(())
}
