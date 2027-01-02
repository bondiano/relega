//! Replicated [`DurableHost`] implementation (`ClusterDurableHost`) and HRW dirty-key
//! worker discovery (`ClusterWorkerPool`) built over [`ClusterNode`] + [`crate::RedbShardStore`].

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use relega_cluster::NodeId;
use relega_cluster_net::{ClusterError, ClusterNode, rank_candidates};
use relega_core::messaging::AckStatus;
use relega_storage::{
    AdmitDueReport, AdmitOutcome, AdmitRequest, BackendErrorKind, Clock, CompactionReport,
    DURABLE_SNAPSHOT_FORMAT_VERSION, DueOccurrence, DurableActor, DurableDiagnostics,
    DurableEffectId, DurableError, DurableHost, DurableHostSnapshot, DurableImportReport,
    DurableReceipt, EffectStatus, InboxEntry, OutboxRecord, ReconcileAction, ReplaySnapshot,
    RetentionPolicy, ScheduleOp, ScheduleRecord, ScheduleSpec, StorageError, StreamEvent,
    StreamRevisionGuard, SubscriberRetentionMode, SubscriptionPoll, SystemClock, TurnCommit,
    TurnCommitKind, TurnFailure, VerifiedCheckpoint, address_stream_id,
    validate_stream_guard_facts,
};
#[cfg(feature = "distributed-kv")]
use relega_storage::{CasExpected, CasOutcome, StoredValue, Version};

use tokio::sync::Mutex as AsyncMutex;
use tokio::time::sleep;
use tracing::warn;

use crate::metadata::{MetadataClient, RoutingTable, ShardDescriptor, ShardState};
use crate::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableQueryReply, DurableReply,
    RetentionPruneReport, ShardRouter, WireDurableError, duration_ms, stream_routing_key,
};

const DEFAULT_OP_DEADLINE: Duration = Duration::from_secs(5);
const DEFAULT_SUBSCRIPTION_VISIBILITY_MS: u64 = 30_000;
const DEFAULT_EFFECT_CLAIM_LEASE_MS: u64 = 30_000;

fn map_cluster_err(err: &ClusterError) -> DurableError {
    DurableError::Storage(StorageError::backend(BackendErrorKind::Io, err.to_string()))
}

fn shard_moved_backoff(routing_key: &str, attempt: u32) -> Duration {
    let base_ms = 10_u64.saturating_mul(1_u64 << attempt.min(4)).min(150);
    let mut hash = 0x517C_C1B7_2722_0A95_u64 ^ u64::from(attempt);
    for &b in routing_key.as_bytes() {
        hash = hash.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(b);
    }
    let jitter_ms = hash % (base_ms / 2 + 1);
    Duration::from_millis(base_ms.saturating_add(jitter_ms))
}

/// Distributed, multi-node replicated [`DurableHost`] backed by [`ClusterNode`] consensus
/// and [`crate::RedbShardStore`] MVCC materialization.
///
/// - Writes (`admit`, `complete_turn_guarded`, `claim_next_effect`, schedules, subscriptions,
///   compaction) replicate through pipelined Multi-Paxos (`Command::OpaqueLog`) and materialize
///   atomically into `redb` on every voter.
/// - Reads (`actor`, `peek_head`, `receipt`, `outbox_for`, `load_replay_snapshot`,
///   `durable_diagnostics`, `dirty_keys`) execute clock-free quorum `ReadIndex` against `redb`
///   MVCC snapshots with **0 WAL writes and 0 `fsync`**.
#[derive(Clone, Debug)]
struct CachedRouting {
    table: RoutingTable,
    sorted: Vec<ShardDescriptor>,
}

impl CachedRouting {
    fn from_table(table: RoutingTable) -> Self {
        let mut sorted: Vec<ShardDescriptor> = table.shards.values().cloned().collect();
        sorted.sort_by(|a, b| a.range_lo.cmp(&b.range_lo));
        Self { table, sorted }
    }

    fn route_after_redirect(
        &self,
        key: &str,
        redirected_from: Option<u32>,
    ) -> Option<&ShardDescriptor> {
        let kb = key.as_bytes();
        let idx = self
            .sorted
            .partition_point(|desc| desc.range_lo.as_slice() <= kb);
        let found = if idx > 0 && self.sorted[idx - 1].contains_key(kb) {
            Some(&self.sorted[idx - 1])
        } else {
            self.sorted.iter().find(|desc| desc.contains_key(kb))
        };
        found.filter(|desc| {
            redirected_from != Some(desc.shard_id) || matches!(desc.state, ShardState::Active)
        })
    }
}

/// Distributed, multi-node replicated [`DurableHost`] backed by [`ClusterNode`] consensus
/// and [`crate::RedbShardStore`] MVCC materialization.
///
/// - Writes (`admit`, `complete_turn_guarded`, `claim_next_effect`, schedules, subscriptions,
///   compaction) replicate through pipelined Multi-Paxos (`Command::OpaqueLog`) and materialize
///   atomically into `redb` on every voter.
/// - Reads (`actor`, `peek_head`, `receipt`, `outbox_for`, `load_replay_snapshot`,
///   `durable_diagnostics`, `dirty_keys`) execute clock-free quorum `ReadIndex` against `redb`
///   MVCC snapshots with **0 WAL writes and 0 `fsync`**.
#[derive(Clone, Debug)]
pub struct ClusterDurableHost<C = SystemClock> {
    node: ClusterNode,
    router: ShardRouter,
    metadata: Option<MetadataClient<C>>,
    routing_cache: Arc<RwLock<Option<CachedRouting>>>,
    refresh_lock: Arc<AsyncMutex<()>>,
    last_hint_version: Arc<AtomicU64>,
    clock: C,
    deadline: Duration,
    subscription_visibility_timeout_ms: u64,
    effect_claim_lease_ms: u64,
}

impl ClusterDurableHost<SystemClock> {
    /// Create a [`ClusterDurableHost`] over `node` using [`SystemClock`] and `router`.
    #[must_use]
    pub fn new(node: ClusterNode, router: ShardRouter) -> Self {
        Self::with_clock(node, router, SystemClock)
    }

    /// Create a dynamically routed [`ClusterDurableHost`] backed by Metadata Shard 0 (`metadata`).
    ///
    /// Automatically enforces shard routing epochs and transparently refreshes + retries on
    /// `ShardMoved` during online shard split, merge, or voter migration.
    #[must_use]
    pub fn with_metadata(node: ClusterNode, metadata: MetadataClient<SystemClock>) -> Self {
        Self::with_clock(node, ShardRouter::single(1), SystemClock).with_metadata_client(metadata)
    }
}

impl<C: Clock> ClusterDurableHost<C> {
    /// Create a [`ClusterDurableHost`] with an explicit deterministic [`Clock`].
    #[must_use]
    pub fn with_clock(node: ClusterNode, router: ShardRouter, clock: C) -> Self {
        Self {
            node,
            router,
            metadata: None,
            routing_cache: Arc::new(RwLock::new(None)),
            refresh_lock: Arc::new(AsyncMutex::new(())),
            last_hint_version: Arc::new(AtomicU64::new(0)),
            clock,
            deadline: DEFAULT_OP_DEADLINE,
            subscription_visibility_timeout_ms: DEFAULT_SUBSCRIPTION_VISIBILITY_MS,
            effect_claim_lease_ms: DEFAULT_EFFECT_CLAIM_LEASE_MS,
        }
    }

    /// Attach a [`MetadataClient`] for epoch-fenced dynamic routing with automatic `ShardMoved` retry.
    #[must_use]
    pub fn with_metadata_client(mut self, metadata: MetadataClient<C>) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// Override the per-operation consensus / `ReadIndex` RPC deadline.
    #[must_use]
    pub const fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Override subscription in-flight visibility lease timeout before crashed-consumer reclaim.
    #[must_use]
    pub fn with_subscription_visibility_timeout(mut self, timeout: Duration) -> Self {
        self.subscription_visibility_timeout_ms = duration_ms(timeout).max(1);
        self
    }

    /// Override idempotent outbox effect claim visibility lease timeout.
    #[must_use]
    pub fn with_effect_claim_lease(mut self, lease: Duration) -> Self {
        self.effect_claim_lease_ms = duration_ms(lease).max(1);
        self
    }

    /// Borrow the underlying [`ClusterNode`].
    #[must_use]
    pub const fn cluster_node(&self) -> &ClusterNode {
        &self.node
    }

    /// Borrow the active static fallback [`ShardRouter`].
    #[must_use]
    pub const fn router(&self) -> &ShardRouter {
        &self.router
    }

    /// Borrow the attached [`MetadataClient`], if dynamic metadata routing is enabled.
    #[must_use]
    pub const fn metadata_client(&self) -> Option<&MetadataClient<C>> {
        self.metadata.as_ref()
    }

    /// Force-refresh the cached [`RoutingTable`] from Metadata Shard 0 (singleflight coalesced).
    pub async fn refresh_routing_table(&self) -> Result<Option<RoutingTable>, DurableError> {
        let Some(ref meta) = self.metadata else {
            return Ok(None);
        };
        let prev_ver = self
            .routing_cache
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(0, |c| c.table.version);
        let _guard = self.refresh_lock.lock().await;
        // If another task refreshed while we waited on singleflight lock and version advanced, reuse it.
        {
            let cur = self
                .routing_cache
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(ref c) = *cur
                && c.table.version > prev_ver
            {
                return Ok(Some(c.table.clone()));
            }
        }
        let started = Instant::now();
        let mut attempt = 0_u32;
        let table = loop {
            match meta.routing_table().await {
                Ok(t) => break t,
                Err(err) => {
                    attempt = attempt.saturating_add(1);
                    let rem = self.deadline.saturating_sub(started.elapsed());
                    if rem.is_zero() || attempt >= 5 {
                        return Err(map_cluster_err(&err));
                    }
                    let backoff =
                        Duration::from_millis(15_u64.saturating_mul(1_u64 << attempt.min(4)))
                            .min(Duration::from_millis(150))
                            .min(rem);
                    sleep(backoff).await;
                }
            }
        };
        if self.last_hint_version.swap(table.version, Ordering::AcqRel) != table.version {
            for desc in table.shards.values() {
                self.node.register_shard_voters_hint(
                    desc.shard_id,
                    desc.epoch.as_u64(),
                    desc.voters.clone(),
                );
            }
        }
        let cached = CachedRouting::from_table(table.clone());
        *self
            .routing_cache
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(cached);
        Ok(Some(table))
    }

    async fn current_routing_cached(&self) -> Result<Option<CachedRouting>, DurableError> {
        if self.metadata.is_none() {
            return Ok(None);
        }
        let cached = self
            .routing_cache
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if cached.is_some() {
            return Ok(cached);
        }
        let _ = self.refresh_routing_table().await?;
        Ok(self
            .routing_cache
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    async fn active_shards(&self) -> Result<Vec<usize>, DurableError> {
        // Multi-shard scans cannot rely on a stale routing cache because newly split child
        // shards do not return `ShardMoved` on sibling shards. Refresh linearly via ReadIndex.
        if let Some(table) = self.refresh_routing_table().await? {
            let mut ids = Vec::with_capacity(table.shards.len());
            for &sid in table.shards.keys() {
                if let Ok(u) = usize::try_from(sid) {
                    ids.push(u);
                }
            }
            if !ids.is_empty() {
                return Ok(ids);
            }
        }
        Ok(self.router.shards().to_vec())
    }

    async fn propose_op(
        &self,
        shard: usize,
        op: DurableLogOp,
    ) -> Result<DurableReply, DurableError> {
        match self.propose_op_raw(shard, &op, self.deadline).await? {
            DurableReply::Err(err) => Err(err.into()),
            other => Ok(other),
        }
    }

    async fn propose_op_raw(
        &self,
        shard: usize,
        op: &DurableLogOp,
        deadline: Duration,
    ) -> Result<DurableReply, DurableError> {
        let bytes = serde_json::to_vec(op).map_err(|e| {
            DurableError::Storage(StorageError::backend(BackendErrorKind::Io, e.to_string()))
        })?;
        let (_, reply_bytes) = self
            .node
            .propose_opaque(shard, DURABLE_LOG_NAMESPACE, bytes, deadline)
            .await
            .map_err(|e| map_cluster_err(&e))?;
        serde_json::from_slice(&reply_bytes).map_err(|e| {
            DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("decode DurableReply: {e}"),
            ))
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "epoch-fenced proposal retry loop with singleflight routing refresh and jittered ShardMoved backoff"
    )]
    async fn propose_for_key(
        &self,
        routing_key: &str,
        op: DurableLogOp,
    ) -> Result<DurableReply, DurableError> {
        if self.metadata.is_none() {
            let shard = self.router.shard_for_address(routing_key);
            return self.propose_op(shard, op).await;
        }
        let started = Instant::now();
        let mut need_refresh = false;
        let mut redirected_from = None;
        let mut attempt = 0_u32;
        loop {
            let remaining = self.deadline.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(DurableError::Storage(StorageError::backend(
                    BackendErrorKind::Io,
                    format!(
                        "deadline exceeded routing write for key {routing_key:?} across shard move"
                    ),
                )));
            }
            let cached = if mem::take(&mut need_refresh) {
                let _ = self.refresh_routing_table().await?;
                self.routing_cache
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            } else {
                self.current_routing_cached().await?
            };
            let Some(cached) = cached else {
                let shard = self.router.shard_for_address(routing_key);
                return self.propose_op(shard, op).await;
            };
            let Some(desc) = cached.route_after_redirect(routing_key, redirected_from) else {
                need_refresh = true;
                attempt = attempt.saturating_add(1);
                sleep(shard_moved_backoff(routing_key, attempt).min(remaining)).await;
                continue;
            };
            let shard = usize::try_from(desc.shard_id).map_err(|_| {
                DurableError::Storage(StorageError::backend(
                    BackendErrorKind::Io,
                    "shard_id exceeds usize",
                ))
            })?;
            let fenced = DurableLogOp::Fenced {
                expected_epoch: desc.epoch.as_u64(),
                routing_key: routing_key.as_bytes().to_vec(),
                inner: Box::new(op.clone()),
            };
            let bytes = serde_json::to_vec(&fenced).map_err(|e| {
                DurableError::Storage(StorageError::backend(BackendErrorKind::Io, e.to_string()))
            })?;
            match self
                .node
                .propose_opaque(shard, DURABLE_LOG_NAMESPACE, bytes, remaining)
                .await
            {
                Ok((_, reply_bytes)) => {
                    let reply: DurableReply =
                        serde_json::from_slice(&reply_bytes).map_err(|e| {
                            DurableError::Storage(StorageError::backend(
                                BackendErrorKind::Corruption,
                                format!("decode DurableReply: {e}"),
                            ))
                        })?;
                    match reply {
                        DurableReply::Err(WireDurableError::ShardMoved {
                            shard: hint_shard,
                            epoch,
                            hint_voters,
                        }) => {
                            redirected_from =
                                (hint_shard != desc.shard_id).then_some(desc.shard_id);
                            if !hint_voters.is_empty() {
                                self.node.register_shard_voters_hint(
                                    hint_shard,
                                    epoch,
                                    hint_voters,
                                );
                            }
                        }
                        DurableReply::Err(err) => return Err(err.into()),
                        ok => return Ok(ok),
                    }
                }
                Err(
                    ClusterError::UnknownShard(_)
                    | ClusterError::NotVoter(_)
                    | ClusterError::ShardMoved { .. },
                ) => {}
                Err(err) => return Err(map_cluster_err(&err)),
            }
            need_refresh = true;
            attempt = attempt.saturating_add(1);
            let pause = shard_moved_backoff(routing_key, attempt)
                .min(self.deadline.saturating_sub(started.elapsed()));
            if !pause.is_zero() {
                sleep(pause).await;
            }
        }
    }

    async fn propose_for_stream(
        &self,
        stream_id: &str,
        op: DurableLogOp,
    ) -> Result<DurableReply, DurableError> {
        let routing_key = stream_routing_key(stream_id);
        self.propose_for_key(&routing_key, op).await
    }

    async fn query_op(
        &self,
        shard: usize,
        query: DurableQuery,
    ) -> Result<DurableQueryReply, DurableError> {
        let bytes = serde_json::to_vec(&query).map_err(|e| {
            DurableError::Storage(StorageError::backend(BackendErrorKind::Io, e.to_string()))
        })?;
        let reply_bytes = self
            .node
            .query_opaque(shard, bytes, self.deadline)
            .await
            .map_err(|e| map_cluster_err(&e))?;
        let reply: DurableQueryReply = serde_json::from_slice(&reply_bytes).map_err(|e| {
            DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("decode DurableQueryReply: {e}"),
            ))
        })?;
        if let DurableQueryReply::Err(err) = reply {
            return Err(err.into());
        }
        Ok(reply)
    }

    async fn query_for_key(
        &self,
        routing_key: &str,
        query: DurableQuery,
    ) -> Result<DurableQueryReply, DurableError> {
        if self.metadata.is_none() {
            let shard = self.router.shard_for_address(routing_key);
            return self.query_op(shard, query).await;
        }
        let started = Instant::now();
        let mut need_refresh = false;
        let mut redirected_from = None;
        let mut attempt = 0_u32;
        loop {
            let remaining = self.deadline.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(DurableError::Storage(StorageError::backend(
                    BackendErrorKind::Io,
                    format!(
                        "deadline exceeded routing read for key {routing_key:?} across shard move"
                    ),
                )));
            }
            let cached = if mem::take(&mut need_refresh) {
                let _ = self.refresh_routing_table().await?;
                self.routing_cache
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            } else {
                self.current_routing_cached().await?
            };
            let Some(cached) = cached else {
                let shard = self.router.shard_for_address(routing_key);
                return self.query_op(shard, query).await;
            };
            let Some(desc) = cached.route_after_redirect(routing_key, redirected_from) else {
                need_refresh = true;
                attempt = attempt.saturating_add(1);
                sleep(shard_moved_backoff(routing_key, attempt).min(remaining)).await;
                continue;
            };
            let shard = usize::try_from(desc.shard_id).map_err(|_| {
                DurableError::Storage(StorageError::backend(
                    BackendErrorKind::Io,
                    "shard_id exceeds usize",
                ))
            })?;
            let fenced = DurableQuery::Fenced {
                expected_epoch: desc.epoch.as_u64(),
                routing_key: routing_key.as_bytes().to_vec(),
                inner: Box::new(query.clone()),
            };
            let bytes = serde_json::to_vec(&fenced).map_err(|e| {
                DurableError::Storage(StorageError::backend(BackendErrorKind::Io, e.to_string()))
            })?;
            match self.node.query_opaque(shard, bytes, remaining).await {
                Ok(reply_bytes) => {
                    let reply: DurableQueryReply =
                        serde_json::from_slice(&reply_bytes).map_err(|e| {
                            DurableError::Storage(StorageError::backend(
                                BackendErrorKind::Corruption,
                                format!("decode DurableQueryReply: {e}"),
                            ))
                        })?;
                    match reply {
                        DurableQueryReply::Err(WireDurableError::ShardMoved {
                            shard: hint_shard,
                            epoch,
                            hint_voters,
                        }) => {
                            redirected_from =
                                (hint_shard != desc.shard_id).then_some(desc.shard_id);
                            if !hint_voters.is_empty() {
                                self.node.register_shard_voters_hint(
                                    hint_shard,
                                    epoch,
                                    hint_voters,
                                );
                            }
                        }
                        DurableQueryReply::Err(err) => return Err(err.into()),
                        ok => return Ok(ok),
                    }
                }
                Err(
                    ClusterError::UnknownShard(_)
                    | ClusterError::NotVoter(_)
                    | ClusterError::ShardMoved { .. },
                ) => {}
                Err(err) => return Err(map_cluster_err(&err)),
            }
            need_refresh = true;
            attempt = attempt.saturating_add(1);
            let pause = shard_moved_backoff(routing_key, attempt)
                .min(self.deadline.saturating_sub(started.elapsed()));
            if !pause.is_zero() {
                sleep(pause).await;
            }
        }
    }

    async fn query_for_stream(
        &self,
        stream_id: &str,
        query: DurableQuery,
    ) -> Result<DurableQueryReply, DurableError> {
        let routing_key = stream_routing_key(stream_id);
        self.query_for_key(&routing_key, query).await
    }

    /// Query up to `limit` dirty `(address, flags)` keys on `shard` via linearizable `ReadIndex`
    /// (zero WAL writes, zero `fsync`).
    pub async fn dirty_keys(
        &self,
        shard: usize,
        limit: usize,
    ) -> Result<Vec<(String, u8)>, DurableError> {
        self.dirty_keys_after(shard, None, limit).await
    }

    /// Cursor-paginated dirty-key query resuming strictly after `after_key`.
    pub async fn dirty_keys_after(
        &self,
        shard: usize,
        after_key: Option<String>,
        limit: usize,
    ) -> Result<Vec<(String, u8)>, DurableError> {
        match self
            .query_op(shard, DurableQuery::ListDirtyKeys { after_key, limit })
            .await?
        {
            DurableQueryReply::DirtyKeys(list) => Ok(list),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ListDirtyKeys",
            ))),
        }
    }

    /// Discover up to `limit_per_shard` dirty `(shard, address, flags)` keys per shard whose
    /// primary HRW owner is this cluster node, paginating past keys owned by other nodes so no
    /// local actor starves behind foreign dirty keys.
    pub async fn poll_hrw_dirty_keys(
        &self,
        limit_per_shard: usize,
    ) -> Result<Vec<(usize, String, u8)>, DurableError> {
        let peers = self.node.peers();
        let my_id = self.node.node_id();
        let mut owned = Vec::new();
        let shards = self.active_shards().await?;
        let target = limit_per_shard.max(1);
        let page_size = target.clamp(16, 256);
        for shard in shards {
            let mut shard_found = 0_usize;
            let mut cursor: Option<String> = None;
            for _page in 0..32 {
                let batch = self
                    .dirty_keys_after(shard, cursor.clone(), page_size)
                    .await?;
                if batch.is_empty() {
                    break;
                }
                let batch_len = batch.len();
                for (addr, flags) in batch {
                    cursor = Some(addr.clone());
                    let ranked = rank_candidates(&addr, &peers, None);
                    if ranked.first().is_some_and(|p| p.node_id == my_id) {
                        owned.push((shard, addr, flags));
                        shard_found += 1;
                        if shard_found >= target {
                            break;
                        }
                    }
                }
                if shard_found >= target || batch_len < page_size {
                    break;
                }
            }
        }
        Ok(owned)
    }

    /// Zero-WAL `ReadIndex` fast path peeking the head idempotent outbox effect for `address`
    /// (skips pre-send consensus `ClaimNextEffect` when the sink deduplicates by `DurableEffectId`).
    pub async fn fast_peek_idempotent_effect(
        &self,
        address: &str,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        match self
            .query_for_key(
                address,
                DurableQuery::FastPeekIdempotentEffect {
                    address: address.to_owned(),
                    now_ms: self.clock.now_ms(),
                },
            )
            .await?
        {
            DurableQueryReply::OptOutbox(opt) => Ok(opt),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for FastPeekIdempotentEffect",
            ))),
        }
    }

    /// Run a deterministic consensus-replicated retention pruning sweep across all shards
    /// (expired receipts, delivered outbox records, inactive schedules, and domain-op cap).
    pub async fn prune_retention(
        &self,
        prune_delivered_outbox: bool,
        prune_inactive_schedules: bool,
        max_domain_ops: usize,
    ) -> Result<RetentionPruneReport, DurableError> {
        let now_ms = self.clock.now_ms();
        let mut total = RetentionPruneReport::default();
        for shard in self.active_shards().await? {
            if let DurableReply::Retention(r) = self
                .propose_op(
                    shard,
                    DurableLogOp::PruneRetention {
                        now_ms,
                        prune_delivered_outbox,
                        prune_inactive_schedules,
                        max_domain_ops,
                    },
                )
                .await?
            {
                total.pruned_receipts += r.pruned_receipts;
                total.pruned_delivered_outbox += r.pruned_delivered_outbox;
                total.pruned_inactive_schedules += r.pruned_inactive_schedules;
                total.pruned_domain_ops += r.pruned_domain_ops;
            }
        }
        Ok(total)
    }

    /// Export a linearizable, CRC32-sealed [`DurableHostSnapshot`] merged across all active shards (`A07`).
    pub async fn export_durable_snapshot(&self) -> Result<DurableHostSnapshot, DurableError> {
        let mut merged = DurableHostSnapshot {
            format_version: DURABLE_SNAPSHOT_FORMAT_VERSION,
            source_backend: String::from("cluster"),
            actors: Vec::new(),
            inbox: Vec::new(),
            receipts: Vec::new(),
            outbox: Vec::new(),
            domain_ops: BTreeMap::new(),
            streams: Vec::new(),
            subscriptions: Vec::new(),
            source_offsets: BTreeMap::new(),
            schedules: Vec::new(),
            crc32: 0,
        };
        for shard in self.active_shards().await? {
            if let DurableQueryReply::DurableSnapshot(part) = self
                .query_op(shard, DurableQuery::ExportDurableSnapshot)
                .await?
            {
                merged.actors.extend(part.actors);
                merged.inbox.extend(part.inbox);
                merged.receipts.extend(part.receipts);
                merged.outbox.extend(part.outbox);
                merged.domain_ops.extend(part.domain_ops);
                merged.streams.extend(part.streams);
                merged.subscriptions.extend(part.subscriptions);
                for (src, off) in part.source_offsets {
                    let cur = merged.source_offsets.entry(src).or_insert(off);
                    if off > *cur {
                        *cur = off;
                    }
                }
                merged.schedules.extend(part.schedules);
            }
        }
        Ok(merged.seal())
    }

    /// Validate format/CRC32 before mutating any shard, then idempotently import `snapshot`
    /// across all owning cluster shards (`A07`).
    pub async fn import_durable_snapshot(
        &self,
        snapshot: &DurableHostSnapshot,
    ) -> Result<DurableImportReport, DurableError> {
        self.import_durable_snapshot_with_max_chunks(snapshot, None)
            .await
    }

    /// Validate and idempotently import `snapshot` chunk-by-chunk (grouped by entity routing key),
    /// optionally stopping after `max_chunks` slices to test crash/resume idempotency (`A07`).
    #[expect(
        clippy::too_many_lines,
        reason = "partitions validated snapshot cleanly by entity routing key and replicates idempotent slices"
    )]
    pub async fn import_durable_snapshot_with_max_chunks(
        &self,
        snapshot: &DurableHostSnapshot,
        max_chunks: Option<usize>,
    ) -> Result<DurableImportReport, DurableError> {
        snapshot.validate()?;

        let empty_slice = || DurableHostSnapshot {
            format_version: DURABLE_SNAPSHOT_FORMAT_VERSION,
            source_backend: snapshot.source_backend.clone(),
            actors: Vec::new(),
            inbox: Vec::new(),
            receipts: Vec::new(),
            outbox: Vec::new(),
            domain_ops: BTreeMap::new(),
            streams: Vec::new(),
            subscriptions: Vec::new(),
            source_offsets: BTreeMap::new(),
            schedules: Vec::new(),
            crc32: 0,
        };

        let mut by_key: BTreeMap<String, DurableHostSnapshot> = BTreeMap::new();
        for actor in &snapshot.actors {
            by_key
                .entry(actor.address.clone())
                .or_insert_with(&empty_slice)
                .actors
                .push(actor.clone());
        }
        for entry in &snapshot.inbox {
            by_key
                .entry(entry.address.clone())
                .or_insert_with(&empty_slice)
                .inbox
                .push(entry.clone());
        }
        for rcpt in &snapshot.receipts {
            by_key
                .entry(rcpt.address.clone())
                .or_insert_with(&empty_slice)
                .receipts
                .push(rcpt.clone());
        }
        for rec in &snapshot.outbox {
            by_key
                .entry(rec.id.address.clone())
                .or_insert_with(&empty_slice)
                .outbox
                .push(rec.clone());
        }
        for stream in &snapshot.streams {
            let key = stream_routing_key(&stream.stream_id).into_owned();
            by_key
                .entry(key)
                .or_insert_with(&empty_slice)
                .streams
                .push(stream.clone());
        }
        for sub in &snapshot.subscriptions {
            let key = stream_routing_key(&sub.stream_id).into_owned();
            by_key
                .entry(key)
                .or_insert_with(&empty_slice)
                .subscriptions
                .push(sub.clone());
        }
        for sched in &snapshot.schedules {
            by_key
                .entry(sched.target_address.clone())
                .or_insert_with(&empty_slice)
                .schedules
                .push(sched.clone());
        }

        let mut report = DurableImportReport::default();
        let limit = max_chunks.unwrap_or(usize::MAX);

        for (routing_key, raw_slice) in by_key {
            if report.chunks_applied >= limit {
                report.completed = false;
                return Ok(report);
            }
            let sealed = raw_slice.seal();
            let _ = self
                .propose_for_key(
                    &routing_key,
                    DurableLogOp::ImportDurableSnapshotSlice {
                        slice: Box::new(sealed.clone()),
                    },
                )
                .await?;
            report.actors += sealed.actors.len();
            report.inbox += sealed.inbox.len();
            report.receipts += sealed.receipts.len();
            report.outbox += sealed.outbox.len();
            report.streams += sealed.streams.len();
            report.subscriptions += sealed.subscriptions.len();
            report.schedules += sealed.schedules.len();
            report.chunks_applied += 1;
        }

        if !snapshot.domain_ops.is_empty() || !snapshot.source_offsets.is_empty() {
            if report.chunks_applied >= limit {
                report.completed = false;
                return Ok(report);
            }
            let mut global_slice = empty_slice();
            global_slice.domain_ops.clone_from(&snapshot.domain_ops);
            global_slice
                .source_offsets
                .clone_from(&snapshot.source_offsets);
            let sealed = global_slice.seal();
            let shards = self.active_shards().await?;
            let primary_shard = *shards.first().ok_or_else(|| {
                DurableError::Storage(StorageError::backend(
                    BackendErrorKind::Unavailable,
                    "no active cluster shards available for durable snapshot import",
                ))
            })?;
            let _ = self
                .propose_op(
                    primary_shard,
                    DurableLogOp::ImportDurableSnapshotSlice {
                        slice: Box::new(sealed.clone()),
                    },
                )
                .await?;
            report.domain_ops += sealed.domain_ops.len();
            report.source_offsets += sealed.source_offsets.len();
            report.chunks_applied += 1;
        }

        report.completed = true;
        Ok(report)
    }
}

#[cfg(feature = "distributed-kv")]
fn validate_kv_key(key: &str) -> Result<(), StorageError> {
    if key.is_empty() || key.contains('\0') {
        return Err(StorageError::InvalidKey);
    }
    Ok(())
}

#[cfg(feature = "distributed-kv")]
fn map_durable_to_storage_err(err: DurableError) -> StorageError {
    match err {
        DurableError::Storage(se) => se,
        other => StorageError::backend(BackendErrorKind::Unavailable, other.to_string()),
    }
}

/// Replicated sharded distributed KV operations (`K02`–`K06`).
///
/// Enabled behind `feature = "distributed-kv"`. Wrapped by [`crate::ClusterKvStore`] for full
/// [`relega_storage::KeyValueStore`] conformance (monotonic versions, replicated logical-clock
/// TTL, clock-skew guard, and ordered prefix-scan cursors).
#[cfg(feature = "distributed-kv")]
impl<C: Clock> ClusterDurableHost<C> {
    /// Linearizable quorum `ReadIndex` versioned lookup for `key` (zero WAL writes).
    pub async fn kv_get_versioned(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        self.kv_get_versioned_with_skew(key, None).await
    }

    /// Linearizable `ReadIndex` lookup with an optional maximum backward clock-skew bound (`K04`).
    pub async fn kv_get_versioned_with_skew(
        &self,
        key: &str,
        max_backward_skew: Option<Duration>,
    ) -> Result<Option<StoredValue>, StorageError> {
        validate_kv_key(key)?;
        let now_ms = self.clock.now_ms();
        match self
            .query_for_key(
                key,
                DurableQuery::KvGet {
                    key: key.to_owned(),
                    now_ms,
                    max_backward_skew_ms: max_backward_skew.map(duration_ms),
                },
            )
            .await
            .map_err(map_durable_to_storage_err)?
        {
            DurableQueryReply::OptKvValue(opt) => Ok(opt.map(Into::into)),
            other => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unexpected KvGet reply: {other:?}"),
            )),
        }
    }

    /// Replicated single-key write assigning a strictly monotonic [`Version`].
    pub async fn kv_put(
        &self,
        key: &str,
        value: impl Into<Vec<u8>>,
    ) -> Result<Version, StorageError> {
        self.kv_put_with_ttl(key, value, None, None).await
    }

    /// Replicated single-key write with explicit optional TTL and backward clock-skew bound (`K04`).
    pub async fn kv_put_with_ttl(
        &self,
        key: &str,
        value: impl Into<Vec<u8>>,
        ttl: Option<Duration>,
        max_backward_skew: Option<Duration>,
    ) -> Result<Version, StorageError> {
        validate_kv_key(key)?;
        let now_ms = self.clock.now_ms();
        match self
            .propose_for_key(
                key,
                DurableLogOp::KvPut {
                    key: key.to_owned(),
                    value: value.into(),
                    ttl_ms: ttl.map(duration_ms),
                    now_ms,
                    max_backward_skew_ms: max_backward_skew.map(duration_ms),
                },
            )
            .await
            .map_err(map_durable_to_storage_err)?
        {
            DurableReply::U64(ver) => Ok(Version(ver)),
            other => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unexpected KvPut reply: {other:?}"),
            )),
        }
    }

    /// Replicated single-key delete preserving a high-water version tombstone so post-delete
    /// re-creation receives a strictly higher version and rejects stale CAS/CAD calls.
    pub async fn kv_delete(&self, key: &str) -> Result<bool, StorageError> {
        self.kv_delete_with_skew(key, None).await
    }

    /// Replicated single-key delete with optional backward clock-skew bound (`K04`).
    pub async fn kv_delete_with_skew(
        &self,
        key: &str,
        max_backward_skew: Option<Duration>,
    ) -> Result<bool, StorageError> {
        validate_kv_key(key)?;
        let now_ms = self.clock.now_ms();
        match self
            .propose_for_key(
                key,
                DurableLogOp::KvDelete {
                    key: key.to_owned(),
                    now_ms,
                    max_backward_skew_ms: max_backward_skew.map(duration_ms),
                },
            )
            .await
            .map_err(map_durable_to_storage_err)?
        {
            DurableReply::Bool(deleted) => Ok(deleted),
            other => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unexpected KvDelete reply: {other:?}"),
            )),
        }
    }

    /// Replicated atomic compare-and-set on `key`.
    pub async fn kv_compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        value: impl Into<Vec<u8>>,
    ) -> Result<CasOutcome, StorageError> {
        self.kv_compare_and_set_with_ttl(key, expected, value, None, None)
            .await
    }

    /// Replicated atomic compare-and-set on `key` with optional TTL and backward clock-skew bound (`K04`).
    pub async fn kv_compare_and_set_with_ttl(
        &self,
        key: &str,
        expected: CasExpected,
        value: impl Into<Vec<u8>>,
        ttl: Option<Duration>,
        max_backward_skew: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        validate_kv_key(key)?;
        let now_ms = self.clock.now_ms();
        match self
            .propose_for_key(
                key,
                DurableLogOp::KvCompareAndSet {
                    key: key.to_owned(),
                    expected: expected.into(),
                    value: value.into(),
                    ttl_ms: ttl.map(duration_ms),
                    now_ms,
                    max_backward_skew_ms: max_backward_skew.map(duration_ms),
                },
            )
            .await
            .map_err(map_durable_to_storage_err)?
        {
            DurableReply::KvCas(outcome) => Ok(outcome.into()),
            other => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unexpected KvCompareAndSet reply: {other:?}"),
            )),
        }
    }

    /// Replicated atomic compare-and-delete on `key` matching `expected` version.
    pub async fn kv_compare_and_delete(
        &self,
        key: &str,
        expected: Version,
    ) -> Result<bool, StorageError> {
        self.kv_compare_and_delete_with_skew(key, expected, None)
            .await
    }

    /// Replicated atomic compare-and-delete on `key` with optional backward clock-skew bound (`K04`).
    pub async fn kv_compare_and_delete_with_skew(
        &self,
        key: &str,
        expected: Version,
        max_backward_skew: Option<Duration>,
    ) -> Result<bool, StorageError> {
        validate_kv_key(key)?;
        let now_ms = self.clock.now_ms();
        match self
            .propose_for_key(
                key,
                DurableLogOp::KvCompareAndDelete {
                    key: key.to_owned(),
                    expected_version: expected.0,
                    now_ms,
                    max_backward_skew_ms: max_backward_skew.map(duration_ms),
                },
            )
            .await
            .map_err(map_durable_to_storage_err)?
        {
            DurableReply::Bool(deleted) => Ok(deleted),
            other => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unexpected KvCompareAndDelete reply: {other:?}"),
            )),
        }
    }

    /// Return `(routing_version, shards)` ordered strictly by ascending `range_lo` for
    /// ordered multi-shard prefix scans (`K05`–`K06`).
    pub(crate) async fn ordered_shards_for_scan(
        &self,
    ) -> Result<(u64, Vec<(usize, Vec<u8>, Vec<u8>)>), StorageError> {
        if let Some(table) = self
            .refresh_routing_table()
            .await
            .map_err(map_durable_to_storage_err)?
        {
            let mut descriptors: Vec<_> = table.shards.values().cloned().collect();
            descriptors.sort_by(|a, b| a.range_lo.cmp(&b.range_lo));
            let mut out = Vec::with_capacity(descriptors.len());
            for desc in descriptors {
                if let Ok(sid) = usize::try_from(desc.shard_id) {
                    out.push((sid, desc.range_lo, desc.range_hi));
                }
            }
            if !out.is_empty() {
                return Ok((table.version, out));
            }
        }
        let shards = self
            .router
            .shards()
            .iter()
            .map(|&sid| (sid, Vec::new(), Vec::new()))
            .collect();
        Ok((0, shards))
    }

    /// Execute one linearizable `ReadIndex` prefix scan page against a specific shard (`K05`).
    pub(crate) async fn kv_scan_shard_page(
        &self,
        shard: usize,
        prefix: &str,
        after_key: Option<&str>,
        limit: usize,
        max_backward_skew: Option<Duration>,
    ) -> Result<(Vec<(String, Vec<u8>)>, bool, Option<String>), StorageError> {
        let now_ms = self.clock.now_ms();
        match self
            .query_op(
                shard,
                DurableQuery::KvScanPrefix {
                    prefix: prefix.to_owned(),
                    after_key: after_key.map(str::to_owned),
                    limit,
                    now_ms,
                    max_backward_skew_ms: max_backward_skew.map(duration_ms),
                },
            )
            .await
            .map_err(map_durable_to_storage_err)?
        {
            DurableQueryReply::KvScanPage {
                entries,
                has_more,
                last_scanned_key,
            } => Ok((entries, has_more, last_scanned_key)),
            other => Err(StorageError::backend(
                BackendErrorKind::Corruption,
                format!("unexpected KvScanPrefix reply: {other:?}"),
            )),
        }
    }
}

impl<C: Clock> DurableHost for ClusterDurableHost<C> {
    fn actor_stream_id(&self, address: &str, configured: String) -> String {
        // "stream:ledger:k" can mean namespace "ledger", key "k", or the
        // default namespace with key "ledger:k". Only the caller knows which.
        // Preserve historical IDs when no routing is needed. Only disambiguate
        // the two automatic formats, leaving custom stream prefixes intact.
        if (self.metadata.is_some() || self.router.shards().len() > 1)
            && let Some(key) = configured.strip_prefix("stream:")
            && ((key.contains(':') && address.strip_prefix("actor:") == Some(key))
                || (!key.contains(':') && key == address))
        {
            return address_stream_id(address);
        }
        configured
    }

    async fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        match self
            .propose_for_key(
                address,
                DurableLogOp::ClaimOwner {
                    address: address.to_owned(),
                    owner_id: owner_id.to_owned(),
                    epoch,
                },
            )
            .await?
        {
            DurableReply::Actor(a) => Ok(a),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ClaimOwner",
            ))),
        }
    }

    async fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        match self
            .propose_for_key(
                &req.address,
                DurableLogOp::Admit {
                    address: req.address.clone(),
                    receipt_key: req.receipt_key.clone(),
                    codec: req.codec.clone(),
                    payload: req.payload.clone(),
                    policy: req.policy.into(),
                    source_id: req.source_id,
                    source_stream: req.source_stream.clone(),
                    inbox_capacity: req.inbox_capacity,
                },
            )
            .await?
        {
            DurableReply::Admit(out) => Ok(out.into()),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for Admit",
            ))),
        }
    }

    async fn peek_head(&self, address: &str) -> Result<Option<InboxEntry>, DurableError> {
        match self
            .query_for_key(
                address,
                DurableQuery::PeekHead {
                    address: address.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::OptInbox(opt) => Ok(opt),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for PeekHead",
            ))),
        }
    }

    async fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        match self
            .query_for_key(
                address,
                DurableQuery::Actor {
                    address: address.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::OptActor(opt) => Ok(opt),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for Actor",
            ))),
        }
    }

    async fn list_actor_addresses(&self, prefix: &str) -> Result<Vec<String>, DurableError> {
        let mut all = Vec::new();
        for shard in self.active_shards().await? {
            if let DurableQueryReply::Addresses(list) = self
                .query_op(
                    shard,
                    DurableQuery::ListActorAddresses {
                        prefix: prefix.to_owned(),
                    },
                )
                .await?
            {
                all.extend(list);
            }
        }
        all.sort();
        all.dedup();
        Ok(all)
    }

    async fn receipt(&self, receipt_key: &str) -> Result<Option<DurableReceipt>, DurableError> {
        for shard in self.active_shards().await? {
            if let DurableQueryReply::OptReceipt(Some(rec)) = self
                .query_op(
                    shard,
                    DurableQuery::Receipt {
                        receipt_key: receipt_key.to_owned(),
                    },
                )
                .await?
            {
                return Ok(Some(rec.into()));
            }
        }
        Ok(None)
    }

    async fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> Result<AckStatus, DurableError> {
        validate_stream_guard_facts(stream_guard, &commit.kind)?;
        // A single Tx2 cannot touch another shard. Range routing also requires
        // equal keys so that a later split cannot separate a fact from its actor.
        let check_stream = |stream: &str| {
            let colocated = if self.metadata.is_some() {
                stream_routing_key(stream) == commit.address
            } else {
                self.router.shard_for_stream(stream)
                    == self.router.shard_for_address(&commit.address)
            };
            if !colocated {
                return Err(DurableError::InvalidArgument(format!(
                    "stream {stream:?} does not route with actor {:?}",
                    commit.address
                )));
            }
            Ok(())
        };
        if let Some(guard) = stream_guard {
            check_stream(&guard.stream_id)?;
        } else if let TurnCommitKind::Commit { facts, .. } = &commit.kind {
            for fact in facts {
                check_stream(&fact.stream_id)?;
            }
        }
        for op in schedule_ops {
            if let ScheduleOp::Upsert(spec) = op {
                let colocated = if self.metadata.is_some() {
                    spec.target_address == commit.address
                } else {
                    self.router.shard_for_address(&spec.target_address)
                        == self.router.shard_for_address(&commit.address)
                };
                if !colocated {
                    return Err(DurableError::InvalidArgument(format!(
                        "schedule target {:?} does not route with actor {:?}",
                        spec.target_address, commit.address
                    )));
                }
            }
        }
        let addr = commit.address.clone();
        match self
            .propose_for_key(
                &addr,
                DurableLogOp::CompleteTurnGuarded {
                    commit: commit.into(),
                    schedule_ops: schedule_ops.to_vec(),
                    stream_guard: stream_guard.map(Into::into),
                    now_ms: self.clock.now_ms(),
                },
            )
            .await?
        {
            DurableReply::AckStatus(st) => Ok(st.into()),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for CompleteTurnGuarded",
            ))),
        }
    }

    async fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> Result<InboxEntry, DurableError> {
        match self
            .propose_for_key(
                failure.address,
                DurableLogOp::RecordTurnFailure {
                    address: failure.address.to_owned(),
                    expected_seq: failure.expected_seq,
                    owner_id: failure.owner_id.to_owned(),
                    owner_epoch: failure.owner_epoch,
                    safe_cause: failure.safe_cause.to_owned(),
                    backoff_ms: duration_ms(failure.backoff),
                    max_attempts: failure.max_attempts,
                    now_ms: self.clock.now_ms(),
                },
            )
            .await?
        {
            DurableReply::InboxEntry(entry) => Ok(entry),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for RecordTurnFailure",
            ))),
        }
    }

    async fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> Result<InboxEntry, DurableError> {
        match self
            .propose_for_key(
                address,
                DurableLogOp::ManualRetryHead {
                    address: address.to_owned(),
                    authorized,
                },
            )
            .await?
        {
            DurableReply::InboxEntry(entry) => Ok(entry),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ManualRetryHead",
            ))),
        }
    }

    async fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        match self
            .propose_for_key(
                address,
                DurableLogOp::ClaimNextEffect {
                    address: address.to_owned(),
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                    now_ms: self.clock.now_ms(),
                    claim_lease_ms: self.effect_claim_lease_ms,
                    target_filter: None,
                },
            )
            .await?
        {
            DurableReply::OptOutbox(opt) => Ok(opt),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ClaimNextEffect",
            ))),
        }
    }

    async fn claim_next_effect_for_target(
        &self,
        address: &str,
        target: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        match self
            .propose_for_key(
                address,
                DurableLogOp::ClaimNextEffect {
                    address: address.to_owned(),
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                    now_ms: self.clock.now_ms(),
                    claim_lease_ms: self.effect_claim_lease_ms,
                    target_filter: Some(target.to_owned()),
                },
            )
            .await?
        {
            DurableReply::OptOutbox(opt) => Ok(opt),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ClaimNextEffect",
            ))),
        }
    }

    async fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<(), DurableError> {
        let _ = self
            .propose_for_key(
                &id.address,
                DurableLogOp::MarkEffectDelivered {
                    id: id.clone(),
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                },
            )
            .await?;
        Ok(())
    }

    async fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> Result<(), DurableError> {
        let _ = self
            .propose_for_key(
                &id.address,
                DurableLogOp::MarkEffectUnknown {
                    id: id.clone(),
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                    safe_cause: safe_cause.to_owned(),
                },
            )
            .await?;
        Ok(())
    }

    async fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> Result<EffectStatus, DurableError> {
        match self
            .propose_for_key(
                &id.address,
                DurableLogOp::MarkEffectRetryOrFail {
                    id: id.clone(),
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                    safe_cause: safe_cause.to_owned(),
                    retry_after_ms: retry_after.map(duration_ms),
                    max_attempts,
                    now_ms: self.clock.now_ms(),
                },
            )
            .await?
        {
            DurableReply::EffectStatus(st) => Ok(st),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for MarkEffectRetryOrFail",
            ))),
        }
    }

    async fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        match self
            .propose_for_key(
                &id.address,
                DurableLogOp::ReconcileUnknown {
                    id: id.clone(),
                    action,
                    authorized,
                },
            )
            .await?
        {
            DurableReply::EffectStatus(st) => Ok(st),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ReconcileUnknown",
            ))),
        }
    }

    async fn manual_retry_effect(
        &self,
        id: &DurableEffectId,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        match self
            .propose_for_key(
                &id.address,
                DurableLogOp::ManualRetryEffect {
                    id: id.clone(),
                    authorized,
                },
            )
            .await?
        {
            DurableReply::EffectStatus(st) => Ok(st),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ManualRetryEffect",
            ))),
        }
    }

    async fn outbox_for(&self, address: &str) -> Result<Vec<OutboxRecord>, DurableError> {
        match self
            .query_for_key(
                address,
                DurableQuery::OutboxFor {
                    address: address.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::Outbox(list) => Ok(list),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for OutboxFor",
            ))),
        }
    }

    async fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> Result<(), DurableError> {
        for shard in self.active_shards().await? {
            let _ = self
                .propose_op(
                    shard,
                    DurableLogOp::ConfirmSourceOffset {
                        source_stream: source_stream.to_owned(),
                        confirmed_offset,
                    },
                )
                .await?;
        }
        Ok(())
    }

    async fn confirmed_source_offset(&self, source_stream: &str) -> Result<i64, DurableError> {
        let shards = self.active_shards().await?;
        let shard = shards.first().copied().unwrap_or(0);
        match self
            .query_op(
                shard,
                DurableQuery::ConfirmedSourceOffset {
                    source_stream: source_stream.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::I64(v) => Ok(v),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ConfirmedSourceOffset",
            ))),
        }
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        let now_ms = self.clock.now_ms();
        let mut total = 0_usize;
        for shard in self.active_shards().await? {
            if let DurableReply::Count(c) = self
                .propose_op(shard, DurableLogOp::PruneCompletedReceipts { now_ms })
                .await?
            {
                total = total.saturating_add(c);
            }
        }
        Ok(total)
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        let mut remaining = limit;
        let mut total = 0_usize;
        for shard in self.active_shards().await? {
            if remaining == 0 {
                break;
            }
            if let DurableReply::Count(c) = self
                .propose_op(
                    shard,
                    DurableLogOp::PruneDeliveredOutbox { limit: remaining },
                )
                .await?
            {
                total = total.saturating_add(c);
                remaining = remaining.saturating_sub(c);
            }
        }
        Ok(total)
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        let mut remaining = limit;
        let mut total = 0_usize;
        for shard in self.active_shards().await? {
            if remaining == 0 {
                break;
            }
            if let DurableReply::Count(c) = self
                .propose_op(
                    shard,
                    DurableLogOp::PruneDomainOperations { limit: remaining },
                )
                .await?
            {
                total = total.saturating_add(c);
                remaining = remaining.saturating_sub(c);
            }
        }
        Ok(total)
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        let mut remaining = limit;
        let mut total = 0_usize;
        for shard in self.active_shards().await? {
            if remaining == 0 {
                break;
            }
            if let DurableReply::Count(c) = self
                .propose_op(
                    shard,
                    DurableLogOp::PruneInactiveSchedules { limit: remaining },
                )
                .await?
            {
                total = total.saturating_add(c);
                remaining = remaining.saturating_sub(c);
            }
        }
        Ok(total)
    }

    async fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        match self
            .propose_for_stream(
                stream_id,
                DurableLogOp::RegisterSubscription {
                    sub_id: sub_id.to_owned(),
                    stream_id: stream_id.to_owned(),
                    max_in_flight,
                },
            )
            .await?
        {
            DurableReply::U64(pos) => Ok(pos),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for RegisterSubscription",
            ))),
        }
    }

    async fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        match self
            .propose_for_stream(
                stream_id,
                DurableLogOp::PollSubscription {
                    sub_id: sub_id.to_owned(),
                    stream_id: stream_id.to_owned(),
                    limit,
                    now_ms: self.clock.now_ms(),
                    visibility_timeout_ms: self.subscription_visibility_timeout_ms,
                },
            )
            .await?
        {
            DurableReply::SubPoll(poll) => Ok(poll.into()),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for PollSubscription",
            ))),
        }
    }

    async fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> Result<u64, DurableError> {
        match self
            .propose_for_stream(
                stream_id,
                DurableLogOp::AckSubscription {
                    sub_id: sub_id.to_owned(),
                    stream_id: stream_id.to_owned(),
                    position,
                },
            )
            .await?
        {
            DurableReply::U64(pos) => Ok(pos),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for AckSubscription",
            ))),
        }
    }

    async fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> Result<(), DurableError> {
        let _ = self
            .propose_for_stream(
                stream_id,
                DurableLogOp::ResyncSubscription {
                    sub_id: sub_id.to_owned(),
                    stream_id: stream_id.to_owned(),
                    checkpoint_pos,
                },
            )
            .await?;
        Ok(())
    }

    async fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        match self
            .query_for_stream(
                stream_id,
                DurableQuery::ReadStreamAfter {
                    stream_id: stream_id.to_owned(),
                    after_pos,
                    limit,
                },
            )
            .await?
        {
            DurableQueryReply::SubPoll(poll) => Ok(poll.into()),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for ReadStreamAfter",
            ))),
        }
    }

    async fn stream_revision(&self, stream_id: &str) -> Result<u64, DurableError> {
        match self
            .query_for_stream(
                stream_id,
                DurableQuery::StreamRevision {
                    stream_id: stream_id.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::U64(rev) => Ok(rev),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for StreamRevision",
            ))),
        }
    }

    async fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> Result<VerifiedCheckpoint, DurableError> {
        match self
            .propose_for_stream(
                stream_id,
                DurableLogOp::InstallStagingCheckpoint {
                    stream_id: stream_id.to_owned(),
                    position,
                    schema_version,
                    snapshot,
                },
            )
            .await?
        {
            DurableReply::Checkpoint(cp) => Ok(cp),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for InstallStagingCheckpoint",
            ))),
        }
    }

    async fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> Result<VerifiedCheckpoint, DurableError>
    where
        F: Fn(u32, &[u8]) -> Result<(), String> + Send,
    {
        // Read staged checkpoint linearly via ReadIndex and execute caller's decoder verification
        // BEFORE proposing consensus promotion.
        let cps = self.load_checkpoints(stream_id).await?;
        let staged = cps
            .into_iter()
            .find(|c| c.generation == generation)
            .ok_or(DurableError::NotFound)?;
        verify_snapshot(staged.schema_version, &staged.snapshot)
            .map_err(DurableError::CheckpointInvalid)?;

        match self
            .propose_for_stream(
                stream_id,
                DurableLogOp::PromoteCheckpoint {
                    stream_id: stream_id.to_owned(),
                    generation,
                },
            )
            .await?
        {
            DurableReply::Checkpoint(cp) => Ok(cp),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for PromoteCheckpoint",
            ))),
        }
    }

    async fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> Result<CompactionReport, DurableError> {
        match self
            .propose_for_stream(
                stream_id,
                DurableLogOp::PruneStreamWithPolicy {
                    stream_id: stream_id.to_owned(),
                    retain_from_pos,
                    audit_retain_from: policy.audit_retain_from,
                    allow_resync: matches!(
                        policy.subscriber_mode,
                        SubscriberRetentionMode::AllowResyncWithCheckpoint
                    ),
                    prune_batch_size: policy.prune_batch_size,
                },
            )
            .await?
        {
            DurableReply::Compaction(rep) => Ok(rep.into()),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for PruneStreamWithPolicy",
            ))),
        }
    }

    async fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
        match self
            .query_for_stream(
                stream_id,
                DurableQuery::LoadCheckpoints {
                    stream_id: stream_id.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::Checkpoints(cps) => Ok(cps),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for LoadCheckpoints",
            ))),
        }
    }

    async fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> Result<(u64, u64, Vec<StreamEvent>), DurableError> {
        match self
            .query_for_stream(
                stream_id,
                DurableQuery::LoadStreamRange {
                    stream_id: stream_id.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::StreamRange(e, l, evs) => Ok((e, l, evs)),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for LoadStreamRange",
            ))),
        }
    }

    async fn load_replay_snapshot(&self, stream_id: &str) -> Result<ReplaySnapshot, DurableError> {
        match self
            .query_for_stream(
                stream_id,
                DurableQuery::LoadReplaySnapshot {
                    stream_id: stream_id.to_owned(),
                },
            )
            .await?
        {
            DurableQueryReply::ReplaySnapshot(snap) => Ok(snap.into()),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for LoadReplaySnapshot",
            ))),
        }
    }

    async fn upsert_schedule(&self, spec: &ScheduleSpec) -> Result<ScheduleRecord, DurableError> {
        match self
            .propose_for_key(
                &spec.target_address,
                DurableLogOp::UpsertSchedule { spec: spec.clone() },
            )
            .await?
        {
            DurableReply::Schedule(rec) => Ok(rec),
            _ => Err(DurableError::Storage(StorageError::backend(
                BackendErrorKind::Corruption,
                "unexpected reply for UpsertSchedule",
            ))),
        }
    }

    async fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, DurableError> {
        for shard in self.active_shards().await? {
            if let DurableReply::Bool(true) = self
                .propose_op(
                    shard,
                    DurableLogOp::CancelSchedule {
                        schedule_id: schedule_id.to_owned(),
                    },
                )
                .await?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRecord>, DurableError> {
        for shard in self.active_shards().await? {
            if let DurableQueryReply::OptSchedule(Some(rec)) = self
                .query_op(
                    shard,
                    DurableQuery::Schedule {
                        schedule_id: schedule_id.to_owned(),
                    },
                )
                .await?
            {
                return Ok(Some(rec));
            }
        }
        Ok(None)
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        let mut all = Vec::new();
        for shard in self.active_shards().await? {
            if let DurableQueryReply::Schedules(list) = self
                .query_op(shard, DurableQuery::ListPendingSchedules)
                .await?
            {
                all.extend(list);
            }
        }
        all.sort_by(|a, b| {
            a.next_run_ms
                .cmp(&b.next_run_ms)
                .then_with(|| a.schedule_id.cmp(&b.schedule_id))
        });
        Ok(all)
    }

    async fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now_ms = self.clock.now_ms();
        for shard in self.active_shards().await? {
            if let DurableReply::DueOccurrences(occs) = self
                .propose_op(
                    shard,
                    DurableLogOp::ClaimDueS4 {
                        schedule_id: schedule_id.to_owned(),
                        expected_generation,
                        expected_next_run_ms,
                        now_ms,
                    },
                )
                .await?
                && !occs.is_empty()
            {
                return Ok(occs);
            }
        }
        Ok(Vec::new())
    }

    async fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        let now_ms = self.clock.now_ms();
        let mut merged = AdmitDueReport::default();
        for shard in self.active_shards().await? {
            if let DurableReply::AdmitDue(part) = self
                .propose_op(
                    shard,
                    DurableLogOp::AdmitDueMsg5 {
                        known_handlers: known_handlers.cloned(),
                        now_ms,
                    },
                )
                .await?
            {
                let part: AdmitDueReport = part.into();
                merged.admitted.extend(part.admitted);
                merged.deferred_full.extend(part.deferred_full);
            }
        }
        Ok(merged)
    }

    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        let mut total = DurableDiagnostics::default();
        for shard in self.active_shards().await? {
            if let DurableQueryReply::Diagnostics(d) = self
                .query_op(shard, DurableQuery::DurableDiagnostics)
                .await?
            {
                total.actors_count = total.actors_count.saturating_add(d.actors_count);
                total.pending_inbox_total = total
                    .pending_inbox_total
                    .saturating_add(d.pending_inbox_total);
                total.pending_outbox_total = total
                    .pending_outbox_total
                    .saturating_add(d.pending_outbox_total);
                total.failed_outbox_total = total
                    .failed_outbox_total
                    .saturating_add(d.failed_outbox_total);
                total.unpruned_receipts =
                    total.unpruned_receipts.saturating_add(d.unpruned_receipts);
                total.active_schedules = total.active_schedules.saturating_add(d.active_schedules);
                total.unknown_effects.extend(d.unknown_effects);
                total.exhausted_inboxes.extend(d.exhausted_inboxes);
                total.subscriptions.extend(d.subscriptions);
            }
        }
        Ok(total)
    }
}

/// Automatic HRW dirty-key discovery & actor pump for cluster workers.
///
/// Polls [`ClusterDurableHost::poll_hrw_dirty_keys`] so workers automatically claim and
/// drain ready actors owned by this node under HRW placement without manual key orchestration.
pub struct ClusterWorkerPool<C = SystemClock> {
    host: ClusterDurableHost<C>,
    owner_id: String,
    owner_epoch_by_addr: Mutex<BTreeMap<String, u64>>,
}

impl<C: Clock> ClusterWorkerPool<C> {
    /// Construct a new worker pool bound to `host` with stable `owner_id`.
    #[must_use]
    pub fn new(host: ClusterDurableHost<C>, owner_id: impl Into<String>) -> Self {
        Self {
            host,
            owner_id: owner_id.into(),
            owner_epoch_by_addr: Mutex::new(BTreeMap::new()),
        }
    }

    /// Persistent node ID of this worker.
    #[must_use]
    pub fn node_id(&self) -> NodeId {
        self.host.cluster_node().node_id()
    }

    /// Poll HRW-owned dirty keys across all shards and invoke `handler(address, flags, owner_epoch)`
    /// for each ready actor, isolating individual actor failures so one failing actor never
    /// starves healthy siblings.
    pub async fn poll_once<F, Fut>(
        &self,
        limit_per_shard: usize,
        mut handler: F,
    ) -> Result<usize, DurableError>
    where
        F: FnMut(String, u8, String, u64) -> Fut,
        Fut: Future<Output = Result<(), DurableError>>,
    {
        let dirty = self.host.poll_hrw_dirty_keys(limit_per_shard).await?;
        let mut processed = 0_usize;
        for (_, addr, flags) in dirty {
            let epoch = match self.ensure_owner(&addr).await {
                Ok(e) => e,
                Err(err) => {
                    warn!(address = %addr, error = %err, "worker pool failed to claim owner; skipping actor");
                    continue;
                }
            };
            if let Err(err) = handler(addr.clone(), flags, self.owner_id.clone(), epoch).await {
                warn!(address = %addr, error = %err, "worker pool actor turn failed; isolating error");
                continue;
            }
            processed += 1;
        }
        Ok(processed)
    }

    async fn ensure_owner(&self, address: &str) -> Result<u64, DurableError> {
        let existing = self.host.actor(address).await?;
        if let Some(ref actor) = existing
            && actor.owner_id == self.owner_id
        {
            return Ok(actor.owner_epoch);
        }
        let current = existing.map_or(0, |a| a.owner_epoch);
        let next_epoch = {
            let mut map = self
                .owner_epoch_by_addr
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let e = map.get(address).copied().unwrap_or(0).max(current) + 1;
            map.insert(address.to_owned(), e);
            e
        };
        let actor = self
            .host
            .claim_owner(address, &self.owner_id, next_epoch)
            .await?;
        Ok(actor.owner_epoch)
    }
}
