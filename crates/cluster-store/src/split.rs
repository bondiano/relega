//! Two-phase linearizable online shard split and merge orchestrator ([`OnlineShardManager`]).
//!
//! Guarantees zero lost updates, zero duplicate receipts, and strict linearizability across
//! live range transitions by fencing the retiring key range inside consensus (`SetShardFence`)
//! BEFORE exporting its frozen MVCC snapshot and activating the destination shard.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use relega_cluster::NodeId;
use relega_cluster_net::{ClusterError, ClusterNode, DiskReplicaStore, OpaqueStateEngine};
use relega_storage::{Clock, SystemClock};
use tokio::time::sleep;
use tracing::info;

use crate::metadata::{MetadataClient, RoutingTable, ShardEpoch, ShardId, ShardState};
use crate::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableReply, ShardFence, ShardRedirectHint,
};
use crate::redb_engine::RedbShardStore;
use crate::telemetry::record_split_phase;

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

/// Orchestrates crash-resumable two-phase online shard split (`A -> A + B`) and merge
/// (`A + B -> A`) coordinated through Metadata Shard 0 with zero restarts, zero freeze of
/// surviving parent keys, and linearizable fencing.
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

    /// Execute (or crash-resume) a two-phase online shard split:
    /// `parent_id [lo, hi)` -> `parent_id [lo, split_key)` + `child_id [split_key, hi)`.
    ///
    /// - If `parent_id` is already in `ShardState::Splitting` for the same `(child_id, split_key)`
    ///   (for example after a coordinator crash mid-split), seamlessly resumes and completes it.
    /// - Keeps parent's `[lo, split_key)` keys live at the active epoch during copy and cutover.
    /// - Runs a single exact frozen MVCC range copy after the parent cutover fence commits.
    /// - Automatically calls `abort_split` and cleans up child shard files if any pre-cutover step fails.
    #[expect(
        clippy::too_many_lines,
        reason = "crash-resumable two-phase online split state machine with atomic cutover fence and rollback"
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
        let mut full = self.metadata.full_state().await?;
        let existing_parent = full
            .routing
            .shards
            .get(&parent_id)
            .cloned()
            .ok_or_else(|| split_err(format!("parent shard {parent_id} not found")))?;

        let parent_desc = match &existing_parent.state {
            ShardState::Splitting {
                child_id: cur_child,
                split_key: cur_key,
            } if *cur_child == child_id && *cur_key == split_key => existing_parent,
            ShardState::Active => {
                let desc = self
                    .metadata
                    .begin_split(parent_id, child_id, split_key.clone(), child_voters.clone())
                    .await?;
                full = self.metadata.full_state().await?;
                desc
            }
            other => {
                return Err(split_err(format!(
                    "parent shard {parent_id} cannot split from state {other:?}"
                )));
            }
        };

        let pending_meta = full.pending_splits.get(&parent_id);
        let child_epoch = pending_meta.map_or_else(
            || {
                ShardEpoch(
                    full.next_epoch
                        .max(parent_desc.epoch.as_u64())
                        .saturating_add(1),
                )
            },
            |m| m.child_epoch,
        );
        let transfer_id = pending_meta
            .map(|m| m.transfer_id)
            .filter(|&id| id > 0)
            .unwrap_or_else(|| self.next_transfer_id.fetch_add(1, Ordering::Relaxed));

        let child_shard_usize =
            usize::try_from(child_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;
        let parent_shard_usize =
            usize::try_from(parent_id).map_err(|_| ClusterError::UnknownShard(usize::MAX))?;

        // Phase 1: Mount child shard idempotently on every designated voter (via local handle OR
        // authenticated Wire v4 `MountShard` RPC for remote hosts) and install inactive fence.
        // Any failure before parent cutover triggers a clean `abort_split` + file cleanup.
        let pre_cutover = async {
            for &vid in &child_voters {
                if let Some(handle) = self.voters.get(&vid) {
                    if !handle.store.mounted_shards().contains(&child_shard_usize)
                        && OpaqueStateEngine::mount_shard_runtime(
                            handle.store.as_ref(),
                            child_shard_usize,
                        )
                        .is_err()
                    {
                        handle
                            .store
                            .mount_shard(&handle.store_dir, child_shard_usize)
                            .map_err(|e| split_err(format!("mount child shard: {e}")))?;
                    }
                    handle
                        .node
                        .add_shard_runtime(child_id, child_voters.clone())
                        .await?;
                } else {
                    self.metadata
                        .cluster_node()
                        .mount_shard_on_peer(
                            vid,
                            child_id,
                            child_voters.clone(),
                            remaining_budget(started, deadline)?,
                        )
                        .await?;
                }
            }
            self.broadcast_voter_hint(child_id, child_epoch.as_u64(), &child_voters);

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
            let _ = propose_durable_op(
                child_proposer,
                child_shard_usize,
                DurableLogOp::SetShardFence {
                    fence: init_child_fence,
                },
                remaining_budget(started, deadline)?,
            )
            .await?;
            Ok::<(), ClusterError>(())
        }
        .await;

        if let Err(err) = pre_cutover {
            let _ = self
                .abort_split(parent_id, Some(child_id), &child_voters)
                .await;
            return Err(err);
        }

        // Phase 2: Atomic cutover fence on parent at `parent_desc.epoch` (keeps `[lo, split_key)` live
        // with ZERO freeze while strictly rejecting & redirecting `[split_key, hi)` to `child_id`).
        record_split_phase("pre_cutover", started.elapsed());
        let cutover_started = Instant::now();
        let parent_source_id = self.pick_voter_id(&parent_desc.voters)?;
        let parent_proposer = self.pick_proposer(&parent_desc.voters);
        let child_proposer = self.pick_proposer(&child_voters);
        let parent_cutover_fence = ShardFence {
            shard_id: parent_id,
            epoch: parent_desc.epoch.as_u64(),
            range_lo: parent_desc.range_lo.clone(),
            range_hi: split_key.clone(),
            voters: parent_desc.voters.clone(),
            active: true,
            moved_hint: Some(ShardRedirectHint {
                range_lo: split_key.clone(),
                range_hi: parent_desc.range_hi.clone(),
                target_shard: child_id,
                target_epoch: child_epoch.as_u64(),
                target_voters: child_voters.clone(),
            }),
        };
        let cutover_slot = propose_durable_op(
            parent_proposer,
            parent_shard_usize,
            DurableLogOp::SetShardFence {
                fence: parent_cutover_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;

        // Ensure source voter reflects >= cutover_slot before single frozen export.
        if let Some(local_src) = self.voters.get(&parent_source_id) {
            wait_for_applied_slot(
                &local_src.node,
                &local_src.store,
                parent_shard_usize,
                cutover_slot,
                remaining_budget(started, deadline)?,
            )
            .await?;
        }

        // Single exact post-cutover MVCC range copy into child shard via child Paxos quorum
        // (supports both local handles and remote Wire v4 `ExportKeyRange` RPC!).
        record_split_phase("cutover_fence", cutover_started.elapsed());
        let copy_started = Instant::now();
        self.replicate_range_copy(
            parent_source_id,
            parent_shard_usize,
            child_proposer,
            child_shard_usize,
            &split_key,
            &parent_desc.range_hi,
            transfer_id,
            cutover_slot,
            true,
            remaining_budget(started, deadline)?,
        )
        .await?;
        record_split_phase("range_copy", copy_started.elapsed());
        let commit_started = Instant::now();

        // Activate child shard fence on [split_key, hi) at monotonic `child_epoch`.
        let active_child_fence = ShardFence {
            shard_id: child_id,
            epoch: child_epoch.as_u64(),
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
        let committed_parent_epoch = table
            .shards
            .get(&parent_id)
            .map_or(parent_desc.epoch.next().as_u64(), |d| d.epoch.as_u64());
        let committed_child_epoch = table
            .shards
            .get(&child_id)
            .map_or(child_epoch.as_u64(), |d| d.epoch.as_u64());
        self.broadcast_voter_hint(parent_id, committed_parent_epoch, &parent_desc.voters);
        self.broadcast_voter_hint(child_id, committed_child_epoch, &child_voters);

        // Advance parent fence to `committed_parent_epoch` and prune migrated `[split_key, hi)` rows.
        let final_parent_fence = ShardFence {
            shard_id: parent_id,
            epoch: committed_parent_epoch,
            range_lo: parent_desc.range_lo,
            range_hi: split_key.clone(),
            voters: parent_desc.voters,
            active: true,
            moved_hint: Some(ShardRedirectHint {
                range_lo: split_key.clone(),
                range_hi: parent_desc.range_hi.clone(),
                target_shard: child_id,
                target_epoch: committed_child_epoch,
                target_voters: child_voters,
            }),
        };
        let _ = propose_durable_op(
            parent_proposer,
            parent_shard_usize,
            DurableLogOp::SetShardFence {
                fence: final_parent_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;
        let _ = propose_durable_op(
            parent_proposer,
            parent_shard_usize,
            DurableLogOp::PruneKeyRange {
                range_lo: split_key,
                range_hi: parent_desc.range_hi,
            },
            remaining_budget(started, deadline)?,
        )
        .await?;
        record_split_phase("commit_split", commit_started.elapsed());
        info!(
            parent_id,
            child_id,
            elapsed_ms = started.elapsed().as_millis(),
            "completed online shard split"
        );

        Ok(table)
    }

    /// Abort an in-progress split before cutover, returning `parent_id` to `Active` and
    /// unmounting/cleaning up any staged `child_id` runtime shard and disk files.
    pub async fn abort_split(
        &self,
        parent_id: ShardId,
        child_id: Option<ShardId>,
        child_voters: &[NodeId],
    ) -> Result<RoutingTable, ClusterError> {
        let table = self.metadata.abort_split(parent_id).await?;
        if let Some(cid) = child_id
            && let Ok(c_usize) = usize::try_from(cid)
        {
            for &vid in child_voters {
                if let Some(handle) = self.voters.get(&vid) {
                    let _ = handle.node.remove_shard_runtime(cid);
                    let _ = handle.store.unmount_and_remove_shard(c_usize);
                    if let Some(parent_dir) = handle.store_dir.parent() {
                        DiskReplicaStore::remove_shard_files(parent_dir, c_usize, vid, None);
                    }
                } else {
                    let _ = self
                        .metadata
                        .cluster_node()
                        .unmount_shard_on_peer(vid, cid, true, Duration::from_secs(2))
                        .await;
                }
            }
        }
        Ok(table)
    }

    /// Execute (or crash-resume) a two-phase online shard merge:
    /// `left_id [lo, mid)` + `right_id [mid, hi)` -> `left_id [lo, hi)`.
    ///
    /// Freezes `right_id` via an inactive redirecting fence, transfers its exact MVCC state
    /// into `left_id` (`replace_existing = false`), expands `left_id`'s fence, commits the
    /// merge in Metadata Shard 0, and cleanly detaches and cleans up `right_id` at runtime.
    #[expect(
        clippy::too_many_lines,
        reason = "crash-resumable two-phase online merge state machine with atomic right-shard freeze and cleanup"
    )]
    pub async fn merge_shards(
        &self,
        left_id: ShardId,
        right_id: ShardId,
        deadline: Duration,
    ) -> Result<RoutingTable, ClusterError> {
        let started = Instant::now();
        let current_table = self.metadata.routing_table().await?;
        let already_merging = current_table.shards.get(&left_id).is_some_and(|l| {
            l.state
                == ShardState::Merging {
                    sibling_id: right_id,
                }
        }) && current_table.shards.get(&right_id).is_some_and(|r| {
            r.state
                == ShardState::Merging {
                    sibling_id: left_id,
                }
        });

        let merging_table = if already_merging {
            current_table
        } else {
            self.metadata.begin_merge(left_id, right_id).await?
        };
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

        let right_source_id = self.pick_voter_id(&right.voters)?;
        let right_proposer = self.pick_proposer(&right.voters);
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
        let cutover_slot = match propose_durable_op(
            right_proposer,
            right_usize,
            DurableLogOp::SetShardFence {
                fence: frozen_right_fence,
            },
            remaining_budget(started, deadline)?,
        )
        .await
        {
            Ok(slot) => slot,
            Err(err) => {
                let _ = self.abort_merge(left_id, right_id).await;
                return Err(err);
            }
        };

        if let Some(local_right) = self.voters.get(&right_source_id) {
            wait_for_applied_slot(
                &local_right.node,
                &local_right.store,
                right_usize,
                cutover_slot,
                remaining_budget(started, deadline)?,
            )
            .await?;
        }

        // Merge right shard's frozen MVCC rows into left shard (preserving left's existing range).
        let transfer_id = self.next_transfer_id.fetch_add(1, Ordering::Relaxed);
        self.replicate_range_copy(
            right_source_id,
            right_usize,
            left_proposer,
            left_usize,
            &right.range_lo,
            &right.range_hi,
            transfer_id,
            cutover_slot,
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

        // Commit merge in Metadata Shard 0 and detach + clean up right shard at runtime.
        let table = self.metadata.commit_merge(left_id, right_id).await?;
        self.broadcast_voter_hint(left_id, post_merge_left_epoch, &left.voters);
        for &vid in &right.voters {
            if let Some(handle) = self.voters.get(&vid) {
                let _ = handle.node.remove_shard_runtime(right_id);
                let _ = handle.store.unmount_and_remove_shard(right_usize);
                if let Some(parent_dir) = handle.store_dir.parent() {
                    DiskReplicaStore::remove_shard_files(parent_dir, right_usize, vid, None);
                }
            } else {
                let _ = self
                    .metadata
                    .cluster_node()
                    .unmount_shard_on_peer(vid, right_id, true, Duration::from_secs(2))
                    .await;
            }
        }
        Ok(table)
    }

    /// Abort an in-progress merge before cutover, returning both shards to `Active`.
    pub async fn abort_merge(
        &self,
        left_id: ShardId,
        right_id: ShardId,
    ) -> Result<RoutingTable, ClusterError> {
        self.metadata.abort_merge(left_id, right_id).await
    }

    /// Inspect Metadata Shard 0 for any shards stranded in `Splitting` or `Merging` (after a
    /// coordinator crash) and drive each to completion idempotently. Returns the count resolved.
    pub async fn reconcile_in_progress(&self, deadline: Duration) -> Result<usize, ClusterError> {
        let started = Instant::now();
        let full = self.metadata.full_state().await?;
        let mut resolved = 0_usize;
        let mut handled_merges = BTreeSet::new();
        for (&shard_id, desc) in &full.routing.shards {
            match &desc.state {
                ShardState::Splitting {
                    child_id,
                    split_key,
                } => {
                    let voters = full
                        .pending_splits
                        .get(&shard_id)
                        .map_or_else(|| desc.voters.clone(), |m| m.child_voters.clone());
                    let _ = self
                        .split_shard(
                            shard_id,
                            *child_id,
                            split_key.clone(),
                            voters,
                            remaining_budget(started, deadline)?,
                        )
                        .await?;
                    resolved += 1;
                }
                ShardState::Merging { sibling_id } => {
                    let (left, right) = if let Some(sib) = full.routing.shards.get(sibling_id) {
                        if desc.range_hi == sib.range_lo {
                            (shard_id, *sibling_id)
                        } else {
                            (*sibling_id, shard_id)
                        }
                    } else {
                        continue;
                    };
                    if handled_merges.insert((left, right)) {
                        let _ = self
                            .merge_shards(left, right, remaining_budget(started, deadline)?)
                            .await?;
                        resolved += 1;
                    }
                }
                ShardState::Active | ShardState::Migrating { .. } => {}
            }
        }
        Ok(resolved)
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

    fn pick_voter_id(&self, voters: &[NodeId]) -> Result<NodeId, ClusterError> {
        for &vid in voters {
            if self.voters.contains_key(&vid) {
                return Ok(vid);
            }
        }
        voters
            .first()
            .copied()
            .ok_or_else(|| split_err("no voter available for shard"))
    }

    fn pick_proposer(&self, voters: &[NodeId]) -> &ClusterNode {
        for &vid in voters {
            if let Some(h) = self.voters.get(&vid) {
                return &h.node;
            }
        }
        self.metadata.cluster_node()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "streams bounded MVCC key-range chunks across local or remote Wire v4 consensus groups"
    )]
    async fn replicate_range_copy(
        &self,
        source_voter_id: NodeId,
        source_shard: usize,
        dest_proposer: &ClusterNode,
        dest_shard: usize,
        range_lo: &[u8],
        range_hi: &[u8],
        transfer_id: u64,
        min_slot: u64,
        replace_existing: bool,
        deadline: Duration,
    ) -> Result<(), ClusterError> {
        let started = Instant::now();
        let chunks = if let Some(source) = self.voters.get(&source_voter_id) {
            source
                .store
                .export_key_range_chunks(source_shard, range_lo, range_hi, self.chunk_bytes)
                .map_err(|e| split_err(format!("export range chunks: {e}")))?
                .1
        } else {
            let chunk_bytes_u32 = u32::try_from(self.chunk_bytes).unwrap_or(128 * 1024);
            loop {
                let rem = remaining_budget(started, deadline)?;
                let (base_slot, exported) = self
                    .metadata
                    .cluster_node()
                    .export_key_range_from_peer(
                        source_voter_id,
                        source_shard,
                        range_lo.to_vec(),
                        range_hi.to_vec(),
                        chunk_bytes_u32,
                        rem,
                    )
                    .await?;
                if base_slot >= min_slot {
                    break exported;
                }
                sleep(Duration::from_millis(15).min(rem)).await;
            }
        };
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
