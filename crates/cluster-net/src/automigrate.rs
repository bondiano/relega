//! Opt-in auto-migration controller with CPU vs external-I/O separation,
//! sustained-overload windowing, capacity reservation, rollback on candidate failure,
//! node-wide & per-chat in-flight exclusivity, cooldown, bounded chat tracking, and
//! primary HRW move-back.
//!
//! Disabled by default ([`AutoMigrationConfig::default`] sets `enabled = false`):
//! until explicitly opted in, live actor handoff runs only manually or during
//! graceful drain (`ClusterNode::begin_drain`).

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, NodeId, Outcome, Owner, Worker};
use tokio::runtime::Handle;
use tokio::time::Instant;

use crate::node::{ClusterError, ClusterNode, HandoffReservationGrant};
use crate::placement::{PeerRecord, PeerState, rank_candidates, rank_candidates_zone_aware};

/// Boxed `Send` future returned by [`MigrationLeaseCoordinator`].
pub type MigrationCoordinatorFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Outcome of requesting a cluster-wide migration lease from [`MigrationLeaseCoordinator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationLeaseOutcome {
    /// Exclusive migration lease granted across the cluster.
    Granted,
    /// Another node currently holds an active migration lease for this key.
    InFlight,
    /// Cluster-wide cooldown window after the previous migration has not elapsed yet.
    Cooldown {
        /// Remaining cooldown duration.
        remaining: Duration,
    },
}

/// Cluster-wide migration lease and cooldown coordinator preventing multi-node ping-pong.
///
/// Implemented over replicated Metadata Shard 0 in `relega-cluster-store` (or custom store).
pub trait MigrationLeaseCoordinator: Send + Sync {
    /// Atomically check cluster-wide active lease & cooldown for `chat_key` and acquire lease.
    fn acquire_lease<'a>(
        &'a self,
        chat_key: &'a str,
        source_node: NodeId,
        target_node: NodeId,
        home_node: NodeId,
        lease_ttl: Duration,
        cooldown: Duration,
    ) -> MigrationCoordinatorFuture<'a, Result<MigrationLeaseOutcome, ClusterError>>;

    /// Release the active migration lease and record cluster-wide cooldown completion timestamp.
    fn finish_lease<'a>(
        &'a self,
        chat_key: &'a str,
        source_node: NodeId,
        cooldown: Duration,
    ) -> MigrationCoordinatorFuture<'a, Result<(), ClusterError>>;
}

/// Configuration governing opt-in automatic live migration of overloaded actors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoMigrationConfig {
    /// Explicit opt-in switch (default `false`: manual / graceful-drain handoff only).
    pub enabled: bool,
    /// Per-turn local CPU compute threshold separating compute load from external API waits.
    pub cpu_overload_threshold: Duration,
    /// Optional queue-wait overload threshold (only counts when local CPU exceeds external I/O).
    pub queue_wait_overload_threshold: Option<Duration>,
    /// Maximum snapshot size eligible for automatic migration (prevents stalling handoffs).
    pub max_snapshot_bytes: usize,
    /// Hard upper bound on tracked chats in memory (oldest-idle chats are evicted).
    pub max_tracked_chats: usize,
    /// Overload must persist continuously for at least this window (ignores short spikes).
    pub sustained_window: Duration,
    /// Minimum number of CPU-overloaded turns observed inside `sustained_window`.
    pub min_overloaded_samples: usize,
    /// Minimum cooldown after a migration or rollback before re-migrating or moving back.
    pub cooldown: Duration,
    /// Calm CPU duration required before moving an actor back to its primary HRW home node.
    pub move_back_calm_window: Duration,
    /// Lease TTL requested from candidate workers during `ReserveHandoff`.
    pub reservation_ttl: Duration,
    /// End-to-end deadline for a single migration attempt.
    pub handoff_deadline: Duration,
    /// Optional capability tag required on target workers (for example `"video/v1"`).
    pub required_capability: Option<String>,
}

impl Default for AutoMigrationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cpu_overload_threshold: Duration::from_millis(15),
            queue_wait_overload_threshold: Some(Duration::from_millis(50)),
            max_snapshot_bytes: 16 * 1024 * 1024,
            max_tracked_chats: 4096,
            sustained_window: Duration::from_secs(5),
            min_overloaded_samples: 3,
            cooldown: Duration::from_secs(30),
            move_back_calm_window: Duration::from_secs(15),
            reservation_ttl: Duration::from_secs(5),
            handoff_deadline: Duration::from_secs(3),
            required_capability: None,
        }
    }
}

/// Measured cost of one actor turn, separating local CPU work from external service waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnSample {
    /// Local CPU / compute execution time spent inside the actor turn.
    pub cpu_duration: Duration,
    /// Time spent awaiting external HTTP/RPC services (never triggers node migration).
    pub external_io_duration: Duration,
    /// Time spent waiting in the actor queue before turn execution began.
    pub queue_wait: Duration,
    /// Serialized snapshot size in bytes after the turn.
    pub snapshot_bytes: usize,
    /// Observation timestamp.
    pub observed_at: Instant,
}

/// Result of evaluating whether a chat is eligible for automatic migration or move-back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerStatus {
    /// Auto-migration is disabled in configuration.
    Disabled,
    /// Chat is healthy, bottlenecked only on external I/O, oversized, or within a short spike.
    Idle,
    /// Another migration for this chat or source node is already in progress.
    InFlight,
    /// Cooldown window after the last migration/rollback has not elapsed yet.
    Cooldown {
        /// Remaining time until cooldown expires.
        remaining: Duration,
    },
    /// Sustained CPU overload confirmed: ready to migrate off this node.
    ReadyToMigrate,
    /// Load has remained calm after cooldown: ready to move back to HRW home node.
    ReadyToMoveBack {
        /// Primary HRW home node to return to.
        home_node: NodeId,
    },
}

/// Outcome of one [`AutoMigrationController::try_migrate`] or [`AutoMigrationController::try_move_back`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationDecision {
    /// Auto-migration is disabled.
    Disabled,
    /// Overload or calm trigger conditions were not satisfied.
    NotTriggered(TriggerStatus),
    /// Every candidate refused capacity reservation; `Command::Drain` was never issued.
    CandidateRefused {
        /// Last refusal diagnostic.
        reason: String,
    },
    /// Candidate failed or became incompatible after `Drain`; rolled back via `Command::Abort`.
    RolledBack {
        /// Failed candidate worker incarnation.
        target: Worker,
        /// Resumed owner on the original node with bumped epoch.
        resumed_owner: Owner,
        /// Diagnostic cause.
        reason: String,
    },
    /// Live migration succeeded via `ReserveHandoff -> Drain -> Verify -> Activate`.
    Migrated {
        /// Previous owner before migration.
        from: Owner,
        /// New owner after activation.
        to: Owner,
        /// Elapsed time from `Command::Drain` until `Command::Activate` committed.
        drain_to_activate: Duration,
        /// Serialized snapshot size in bytes transferred at handoff.
        snapshot_bytes: usize,
        /// Number of new inputs admitted to the chat while draining/handing off.
        events_admitted_during_handoff: usize,
    },
    /// Calm actor moved cleanly back to its primary HRW home node after cooldown.
    MovedBack {
        /// Previous owner on the overflow worker.
        from: Owner,
        /// New owner back on the home node.
        to: Owner,
        /// Elapsed time from `Command::Drain` until `Command::Activate` committed.
        drain_to_activate: Duration,
        /// Serialized snapshot size in bytes transferred at handoff.
        snapshot_bytes: usize,
        /// Number of new inputs admitted during move-back handoff.
        events_admitted_during_handoff: usize,
    },
}

#[derive(Clone, Debug, Default)]
struct ChatLoadState {
    owner_node: Option<NodeId>,
    home_node: Option<NodeId>,
    overload_since: Option<Instant>,
    overloaded_samples: usize,
    calm_since: Option<Instant>,
    last_cpu_duration: Duration,
    last_queue_wait: Duration,
    last_snapshot_bytes: usize,
    last_observed_at: Option<Instant>,
    in_flight: bool,
    last_migration_finished: Option<Instant>,
}

#[derive(Clone, Debug, Default)]
struct NodeMigrationState {
    in_flight: Option<ChatKey>,
    last_migration_finished: Option<Instant>,
}

#[derive(Clone, Debug, Default)]
struct ControllerState {
    chats: BTreeMap<ChatKey, ChatLoadState>,
    nodes: BTreeMap<NodeId, NodeMigrationState>,
}

/// Stateful controller managing opt-in automatic actor migration and HRW move-back.
///
/// Attach a replicated [`MigrationLeaseCoordinator`] via [`Self::with_coordinator`] so
/// multi-node clusters share migration leases and cooldowns across nodes (eliminating ping-pong).
#[derive(Clone)]
pub struct AutoMigrationController {
    config: AutoMigrationConfig,
    state: Arc<Mutex<ControllerState>>,
    coordinator: Option<Arc<dyn MigrationLeaseCoordinator>>,
}

impl fmt::Debug for AutoMigrationController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoMigrationController")
            .field("config", &self.config)
            .field("has_coordinator", &self.coordinator.is_some())
            .finish_non_exhaustive()
    }
}

struct InFlightGuard {
    state: Arc<Mutex<ControllerState>>,
    key: ChatKey,
    source_node: NodeId,
    record_cooldown: bool,
    reset_load: bool,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if let Some(chat) = guard.chats.get_mut(&self.key) {
            chat.in_flight = false;
            if self.record_cooldown {
                chat.last_migration_finished = Some(now);
            }
            if self.reset_load {
                chat.overload_since = None;
                chat.overloaded_samples = 0;
                chat.calm_since = None;
            }
        }
        let node_st = guard.nodes.entry(self.source_node).or_default();
        if node_st.in_flight.as_ref() == Some(&self.key) {
            node_st.in_flight = None;
        }
        if self.record_cooldown {
            node_st.last_migration_finished = Some(now);
        }
    }
}

fn evaluate_locked(
    state: &ControllerState,
    config: &AutoMigrationConfig,
    key: &ChatKey,
    current_node: NodeId,
    hrw_home: Option<NodeId>,
    now: Instant,
) -> TriggerStatus {
    if !config.enabled {
        return TriggerStatus::Disabled;
    }
    let node_state = state.nodes.get(&current_node);
    if node_state.is_some_and(|n| n.in_flight.is_some()) {
        return TriggerStatus::InFlight;
    }
    let Some(chat) = state.chats.get(key) else {
        return TriggerStatus::Idle;
    };
    if chat.in_flight {
        return TriggerStatus::InFlight;
    }
    let last_done = match (
        chat.last_migration_finished,
        node_state.and_then(|n| n.last_migration_finished),
    ) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    if let Some(done_at) = last_done {
        let elapsed = now.saturating_duration_since(done_at);
        if elapsed < config.cooldown {
            return TriggerStatus::Cooldown {
                remaining: config.cooldown.saturating_sub(elapsed),
            };
        }
    }
    if chat.last_snapshot_bytes > config.max_snapshot_bytes {
        return TriggerStatus::Idle;
    }
    if let Some(since) = chat.overload_since
        && now.saturating_duration_since(since) >= config.sustained_window
        && chat.overloaded_samples >= config.min_overloaded_samples
    {
        return TriggerStatus::ReadyToMigrate;
    }
    if let Some(home) = hrw_home.or(chat.home_node)
        && home != current_node
        && let Some(calm) = chat.calm_since
        && now.saturating_duration_since(calm) >= config.move_back_calm_window
    {
        return TriggerStatus::ReadyToMoveBack { home_node: home };
    }
    TriggerStatus::Idle
}

impl AutoMigrationController {
    /// Construct a new controller from `config`.
    #[must_use]
    pub fn new(config: AutoMigrationConfig) -> Self {
        Self {
            config,
            state: Arc::new(Mutex::new(ControllerState::default())),
            coordinator: None,
        }
    }

    /// Attach a cluster-wide replicated [`MigrationLeaseCoordinator`] preventing multi-node
    /// migration ping-pong across independent controllers.
    #[must_use]
    pub fn with_coordinator(mut self, coordinator: Arc<dyn MigrationLeaseCoordinator>) -> Self {
        self.coordinator = Some(coordinator);
        self
    }

    /// Borrow the active configuration.
    #[must_use]
    pub const fn config(&self) -> &AutoMigrationConfig {
        &self.config
    }

    /// Number of chats currently tracked in the bounded controller table.
    #[must_use]
    pub fn tracked_chats(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .chats
            .len()
    }

    /// Explicitly evict `key` from load tracking (returns `false` if absent or currently in flight).
    pub fn evict_chat(&self, key: &ChatKey) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.chats.get(key).is_some_and(|c| c.in_flight) {
            return false;
        }
        guard.chats.remove(key).is_some()
    }

    /// Record one completed turn sample for `key` owned by `owner_node`.
    ///
    /// Local CPU work (`sample.cpu_duration`) and CPU-dominated queue wait (`sample.queue_wait`
    /// when `cpu_duration > external_io_duration`) drive overload detection; external service
    /// latency (`sample.external_io_duration`) never triggers node migration.
    pub fn record_turn(&self, key: &ChatKey, owner_node: NodeId, sample: TurnSample) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let cap = self.config.max_tracked_chats.max(1);
        if !guard.chats.contains_key(key) && guard.chats.len() >= cap {
            let victim = guard
                .chats
                .iter()
                .filter(|(_, st)| !st.in_flight)
                .min_by_key(|(_, st)| st.last_observed_at)
                .map(|(k, _)| k.clone());
            if let Some(evict_key) = victim {
                guard.chats.remove(&evict_key);
            }
        }
        let chat = guard.chats.entry(key.clone()).or_default();
        chat.owner_node = Some(owner_node);
        if chat.home_node.is_none() {
            chat.home_node = Some(owner_node);
        }
        chat.last_cpu_duration = sample.cpu_duration;
        chat.last_queue_wait = sample.queue_wait;
        chat.last_snapshot_bytes = sample.snapshot_bytes;
        chat.last_observed_at = Some(sample.observed_at);

        let cpu_heavy = sample.cpu_duration >= self.config.cpu_overload_threshold;
        let queue_starved_on_cpu = self.config.queue_wait_overload_threshold.is_some_and(|qt| {
            sample.queue_wait >= qt
                && !sample.cpu_duration.is_zero()
                && sample.cpu_duration > sample.external_io_duration
        });
        if cpu_heavy || queue_starved_on_cpu {
            if chat.overload_since.is_none() {
                chat.overload_since = Some(sample.observed_at);
            }
            chat.overloaded_samples = chat.overloaded_samples.saturating_add(1);
            chat.calm_since = None;
        } else {
            chat.overload_since = None;
            chat.overloaded_samples = 0;
            if chat.calm_since.is_none() {
                chat.calm_since = Some(sample.observed_at);
            }
        }
    }

    /// Inspect current migration / move-back eligibility for `key` on `current_node` at `now`.
    #[must_use]
    pub fn evaluate(&self, key: &ChatKey, current_node: NodeId, now: Instant) -> TriggerStatus {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        evaluate_locked(&guard, &self.config, key, current_node, None, now)
    }

    /// Pick the heaviest migration-eligible chat owned by `owner_node` at `now`.
    ///
    /// Ranks eligible chats by combined CPU + queue wait descending, breaking ties by
    /// smaller snapshot size (cheaper handoff) and chat key ascending.
    #[must_use]
    pub fn select_heavy_chat(&self, owner_node: NodeId, now: Instant) -> Option<ChatKey> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut best: Option<(&ChatKey, Duration, usize)> = None;
        for (key, chat) in &guard.chats {
            if chat.owner_node != Some(owner_node) {
                continue;
            }
            if evaluate_locked(&guard, &self.config, key, owner_node, None, now)
                != TriggerStatus::ReadyToMigrate
            {
                continue;
            }
            let load = chat.last_cpu_duration.saturating_add(chat.last_queue_wait);
            let snap = chat.last_snapshot_bytes;
            let replace = match best {
                None => true,
                Some((best_key, best_load, best_snap)) => {
                    load > best_load
                        || (load == best_load
                            && (snap < best_snap || (snap == best_snap && key < best_key)))
                }
            };
            if replace {
                best = Some((key, load, snap));
            }
        }
        best.map(|(k, _, _)| k.clone())
    }

    /// Attempt to live-migrate `key` off `current_owner` onto a live, reserved candidate node.
    ///
    /// Atomically checks eligibility, cooldown, and node-wide/chat in-flight exclusivity under
    /// one lock before executing `ReserveHandoff -> Drain -> Verify -> Activate/Abort`.
    pub async fn try_migrate(
        &self,
        node: &ClusterNode,
        shard: usize,
        key: ChatKey,
        current_owner: Owner,
        placement_key: &str,
        schema_compatible: impl Fn(&[u8]) -> bool,
    ) -> Result<MigrationDecision, ClusterError> {
        let now = Instant::now();
        let source_node = current_owner.worker.node;
        let mut guard = match self.try_acquire_migration(&key, source_node, None, now, false) {
            Ok(g) => g,
            Err(decision) => return Ok(decision),
        };

        let peers = node.peers();
        let source_zone = peers
            .iter()
            .find(|p| p.node_id == source_node)
            .map(|p| p.zone.as_str())
            .filter(|z| !z.is_empty());
        let ranked = rank_candidates_zone_aware(
            placement_key,
            &peers,
            self.config.required_capability.as_deref(),
            source_zone,
        );
        let candidates: Vec<PeerRecord> = ranked
            .into_iter()
            .filter(|p| p.node_id != source_node && p.state == PeerState::Alive && p.boot_id > 0)
            .collect();

        self.execute_reserved_handoff(
            node,
            shard,
            key,
            current_owner,
            &candidates,
            schema_compatible,
            false,
            &mut guard,
        )
        .await
    }

    /// Attempt to move a previously migrated, now-calm chat back to its true primary HRW home
    /// node (computed from `placement_key` via [`rank_candidates`]) once `cooldown` and
    /// `move_back_calm_window` have elapsed.
    pub async fn try_move_back(
        &self,
        node: &ClusterNode,
        shard: usize,
        key: ChatKey,
        current_owner: Owner,
        placement_key: &str,
        schema_compatible: impl Fn(&[u8]) -> bool,
    ) -> Result<MigrationDecision, ClusterError> {
        let peers = node.peers();
        let ranked = rank_candidates(
            placement_key,
            &peers,
            self.config.required_capability.as_deref(),
        );
        let primary_home = ranked.into_iter().next();
        let hrw_home_id = primary_home.as_ref().map(|p| p.node_id);

        let now = Instant::now();
        let source_node = current_owner.worker.node;
        let mut guard = match self.try_acquire_migration(&key, source_node, hrw_home_id, now, true)
        {
            Ok(g) => g,
            Err(decision) => return Ok(decision),
        };
        let candidates: Vec<PeerRecord> = primary_home
            .into_iter()
            .filter(|p| p.node_id != source_node && p.state == PeerState::Alive && p.boot_id > 0)
            .collect();

        self.execute_reserved_handoff(
            node,
            shard,
            key,
            current_owner,
            &candidates,
            schema_compatible,
            true,
            &mut guard,
        )
        .await
    }

    fn try_acquire_migration(
        &self,
        key: &ChatKey,
        source_node: NodeId,
        hrw_home: Option<NodeId>,
        now: Instant,
        is_move_back: bool,
    ) -> Result<InFlightGuard, MigrationDecision> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let status = evaluate_locked(&state, &self.config, key, source_node, hrw_home, now);
        if status == TriggerStatus::Disabled {
            return Err(MigrationDecision::Disabled);
        }
        let eligible = if is_move_back {
            matches!(status, TriggerStatus::ReadyToMoveBack { .. })
        } else {
            status == TriggerStatus::ReadyToMigrate
        };
        if !eligible {
            return Err(MigrationDecision::NotTriggered(status));
        }
        state.chats.entry(key.clone()).or_default().in_flight = true;
        state.nodes.entry(source_node).or_default().in_flight = Some(key.clone());
        Ok(InFlightGuard {
            state: Arc::clone(&self.state),
            key: key.clone(),
            source_node,
            record_cooldown: false,
            reset_load: false,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "shared handoff transaction coordinates reservation, cluster lease, cancel guard, and cleanup"
    )]
    async fn execute_reserved_handoff(
        &self,
        node: &ClusterNode,
        shard: usize,
        key: ChatKey,
        current_owner: Owner,
        candidates: &[PeerRecord],
        schema_compatible: impl Fn(&[u8]) -> bool,
        is_move_back: bool,
        guard: &mut InFlightGuard,
    ) -> Result<MigrationDecision, ClusterError> {
        let started = Instant::now();
        let deadline = self.config.handoff_deadline;
        let mut selected: Option<(PeerRecord, HandoffReservationGrant)> = None;
        let mut last_refusal = String::from("no eligible Alive candidate with free capacity");
        for cand in candidates {
            let rem = deadline.saturating_sub(started.elapsed());
            if rem.is_zero() {
                return Err(ClusterError::Unknown);
            }
            match node
                .reserve_handoff_on_peer(
                    cand.node_id,
                    &key,
                    self.config.required_capability.clone(),
                    self.config.reservation_ttl,
                    rem,
                )
                .await
            {
                Ok(Ok(grant)) => {
                    selected = Some((cand.clone(), grant));
                    break;
                }
                Ok(Err(reason)) => last_refusal = reason,
                Err(err) => last_refusal = err.to_string(),
            }
        }
        let Some((target_peer, grant)) = selected else {
            return Ok(MigrationDecision::CandidateRefused {
                reason: last_refusal,
            });
        };

        // Construct `MigrationCancelGuard` IMMEDIATELY after holding a remote reservation
        // (BEFORE `coord.acquire_lease`) so ANY error or future cancellation releases the
        // remote `HandoffReservation` without leaking capacity on the candidate peer!
        let chat_key_str = format!("{}:{}:{}", key.bot, key.chat, key.scope);
        let mut cancel_guard = MigrationCancelGuard {
            node: node.clone(),
            shard,
            key: key.clone(),
            chat_key_str: chat_key_str.clone(),
            current_owner,
            target_node: target_peer.node_id,
            reservation_id: grant.reservation_id,
            drained: false,
            completed: false,
            reservation_released: false,
            coordinator: None,
            cooldown: self.config.cooldown,
        };

        let home_node = {
            let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.chats
                .get(&key)
                .and_then(|c| c.home_node)
                .unwrap_or(current_owner.worker.node)
        };
        if let Some(ref coord) = self.coordinator {
            let lease_res = coord
                .acquire_lease(
                    &chat_key_str,
                    current_owner.worker.node,
                    target_peer.node_id,
                    home_node,
                    self.config.handoff_deadline.saturating_mul(2),
                    self.config.cooldown,
                )
                .await;
            match lease_res {
                Ok(MigrationLeaseOutcome::Granted) => {
                    cancel_guard.coordinator = Some(Arc::clone(coord));
                }
                Ok(MigrationLeaseOutcome::InFlight) => {
                    cancel_guard.completed = true;
                    let _ = node
                        .release_handoff_on_peer(
                            target_peer.node_id,
                            &key,
                            grant.reservation_id,
                            Duration::from_secs(1).min(deadline),
                        )
                        .await;
                    cancel_guard.reservation_released = true;
                    return Ok(MigrationDecision::NotTriggered(TriggerStatus::InFlight));
                }
                Ok(MigrationLeaseOutcome::Cooldown { remaining }) => {
                    cancel_guard.completed = true;
                    let _ = node
                        .release_handoff_on_peer(
                            target_peer.node_id,
                            &key,
                            grant.reservation_id,
                            Duration::from_secs(1).min(deadline),
                        )
                        .await;
                    cancel_guard.reservation_released = true;
                    return Ok(MigrationDecision::NotTriggered(TriggerStatus::Cooldown {
                        remaining,
                    }));
                }
                Err(err) => {
                    cancel_guard.completed = true;
                    let _ = node
                        .release_handoff_on_peer(
                            target_peer.node_id,
                            &key,
                            grant.reservation_id,
                            Duration::from_secs(1).min(deadline),
                        )
                        .await;
                    cancel_guard.reservation_released = true;
                    return Err(err);
                }
            }
        }

        guard.record_cooldown = true;
        let rem_tx = deadline.saturating_sub(started.elapsed());
        let result = if rem_tx.is_zero() {
            Err(ClusterError::Unknown)
        } else {
            self.run_reserved_transaction(
                node,
                shard,
                &key,
                current_owner,
                &target_peer,
                grant,
                schema_compatible,
                is_move_back,
                rem_tx,
                guard,
                &mut cancel_guard,
            )
            .await
        };

        cancel_guard.completed = true;
        let release_deadline = Duration::from_secs(1).min(deadline);
        let _ = node
            .release_handoff_on_peer(
                target_peer.node_id,
                &key,
                grant.reservation_id,
                release_deadline,
            )
            .await;
        cancel_guard.reservation_released = true;
        if let Some(ref coord) = self.coordinator {
            let _ = coord
                .finish_lease(
                    &chat_key_str,
                    current_owner.worker.node,
                    self.config.cooldown,
                )
                .await;
        }
        cancel_guard.coordinator = None;
        result
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "linear Drain -> Quiesce -> Verify -> Activate/Abort phase with cancellation-safe cleanup guard"
    )]
    async fn run_reserved_transaction(
        &self,
        node: &ClusterNode,
        shard: usize,
        key: &ChatKey,
        current_owner: Owner,
        target_peer: &PeerRecord,
        grant: HandoffReservationGrant,
        schema_compatible: impl Fn(&[u8]) -> bool,
        is_move_back: bool,
        deadline: Duration,
        guard: &mut InFlightGuard,
        cancel_guard: &mut MigrationCancelGuard,
    ) -> Result<MigrationDecision, ClusterError> {
        let tx_started = Instant::now();
        let remaining = || deadline.saturating_sub(tx_started.elapsed());
        let target_worker = Worker {
            node: target_peer.node_id,
            boot: grant.boot_id,
        };
        let before_total = node
            .read_chat_quorum(shard, key.clone(), remaining())
            .await?
            .map_or(0, |v| v.done.saturating_add(v.inbox.len() as u64));

        let drain_started = Instant::now();
        let rem_drain = remaining();
        if rem_drain.is_zero() {
            return Err(ClusterError::Unknown);
        }
        // Arm cancel_guard BEFORE sending Command::Drain so future cancellation while
        // Drain is in flight (or just committed before its reply returns) still issues an
        // idempotent Abort cleanup rather than leaving the chat stuck in Draining.
        cancel_guard.drained = true;
        let drain_out = node
            .propose(
                shard,
                Command::Drain {
                    key: key.clone(),
                    owner: current_owner,
                    to: target_worker,
                },
                rem_drain,
            )
            .await?;
        if drain_out != Outcome::Draining {
            cancel_guard.drained = false;
            return Err(ClusterError::HandoffAborted);
        }

        let rem = remaining();
        let view = match node.wait_chat_quiescent(shard, key, rem).await {
            Ok(v) => v,
            Err(err) => {
                let _ = node
                    .try_abort_draining(shard, key, current_owner, Duration::from_secs(1))
                    .await;
                cancel_guard.drained = false;
                return Err(err);
            }
        };

        let schema_ok = schema_compatible(&view.snapshot);
        let peer_ok = if schema_ok {
            node.verify_handoff_on_peer(
                target_peer.node_id,
                key,
                grant.reservation_id,
                grant.boot_id,
                Duration::from_millis(500).min(remaining().max(Duration::from_millis(50))),
            )
            .await
            .unwrap_or(false)
        } else {
            false
        };

        if !schema_ok || !peer_ok {
            let reason = if schema_ok {
                String::from("candidate failed readiness verification before Activate")
            } else {
                String::from("snapshot schema incompatible with candidate")
            };
            cancel_guard.drained = false;
            return abort_handoff(
                node,
                shard,
                key,
                current_owner,
                target_worker,
                view.done,
                reason,
                remaining().max(Duration::from_millis(500)),
            )
            .await;
        }

        let rem_activate = remaining().max(Duration::from_millis(50));
        let activate_res = node
            .propose(
                shard,
                Command::Activate {
                    key: key.clone(),
                    owner: current_owner,
                    to: target_worker,
                    done: view.done,
                },
                rem_activate,
            )
            .await;
        let drain_to_activate = drain_started.elapsed();

        let activate_out = match activate_res {
            Ok(Outcome::Owned(new_owner)) => {
                cancel_guard.drained = false;
                new_owner
            }
            Err(ClusterError::Unknown) => {
                // Re-read authoritative ownership via ReadIndex before deciding whether Activate
                // committed or still needs Abort!
                let check_budget = Duration::from_millis(500).min(deadline);
                if let Ok(Some(after_view)) = node
                    .read_chat_quorum(shard, key.clone(), check_budget)
                    .await
                    && let Some((n, b, e)) = after_view.owner
                    && n == target_worker.node
                    && b == target_worker.boot
                    && after_view.draining_to.is_none()
                {
                    cancel_guard.drained = false;
                    Owner {
                        worker: target_worker,
                        epoch: e,
                    }
                } else {
                    let _ = node
                        .try_abort_draining(shard, key, current_owner, Duration::from_secs(1))
                        .await;
                    cancel_guard.drained = false;
                    return Err(ClusterError::Unknown);
                }
            }
            Ok(_) => {
                let _ = node
                    .try_abort_draining(shard, key, current_owner, Duration::from_secs(1))
                    .await;
                cancel_guard.drained = false;
                return Err(ClusterError::HandoffAborted);
            }
            Err(err) => {
                let _ = node
                    .try_abort_draining(shard, key, current_owner, Duration::from_secs(1))
                    .await;
                cancel_guard.drained = false;
                return Err(err);
            }
        };
        if let Some(chat) = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .chats
            .get_mut(key)
        {
            chat.owner_node = Some(activate_out.worker.node);
        }
        let after_total = view.done.saturating_add(view.inbox.len() as u64);
        let events_admitted_during_handoff =
            usize::try_from(after_total.saturating_sub(before_total)).unwrap_or(usize::MAX);
        guard.reset_load = true;
        Ok(build_completed_decision(
            is_move_back,
            current_owner,
            activate_out,
            drain_to_activate,
            view.snapshot.len(),
            events_admitted_during_handoff,
        ))
    }
}

/// Drop-based cancellation safety guard: if a migration future is cancelled after
/// `ReserveHandoff` or `Command::Drain`, spawns bounded cleanup proposing `Command::Abort`,
/// releasing the remote reservation, and settling the cluster migration lease.
struct MigrationCancelGuard {
    node: ClusterNode,
    shard: usize,
    key: ChatKey,
    chat_key_str: String,
    current_owner: Owner,
    target_node: NodeId,
    reservation_id: u64,
    drained: bool,
    completed: bool,
    reservation_released: bool,
    coordinator: Option<Arc<dyn MigrationLeaseCoordinator>>,
    cooldown: Duration,
}

impl Drop for MigrationCancelGuard {
    fn drop(&mut self) {
        if self.completed && self.reservation_released && self.coordinator.is_none() {
            return;
        }
        let Ok(handle) = Handle::try_current() else {
            return;
        };
        let node = self.node.clone();
        let shard = self.shard;
        let key = self.key.clone();
        let chat_key_str = self.chat_key_str.clone();
        let current_owner = self.current_owner;
        let target_node = self.target_node;
        let reservation_id = self.reservation_id;
        let needs_abort = self.drained;
        let needs_release = !self.reservation_released;
        let coord = self.coordinator.take();
        let cooldown = self.cooldown;
        handle.spawn(async move {
            if needs_abort {
                let _ = node
                    .try_abort_draining(shard, &key, current_owner, Duration::from_secs(2))
                    .await;
            }
            if needs_release {
                let _ = node
                    .release_handoff_on_peer(
                        target_node,
                        &key,
                        reservation_id,
                        Duration::from_secs(1),
                    )
                    .await;
            }
            if let Some(c) = coord {
                let _ = c
                    .finish_lease(&chat_key_str, current_owner.worker.node, cooldown)
                    .await;
            }
        });
    }
}

const fn build_completed_decision(
    is_move_back: bool,
    from: Owner,
    to: Owner,
    drain_to_activate: Duration,
    snapshot_bytes: usize,
    events_admitted_during_handoff: usize,
) -> MigrationDecision {
    if is_move_back {
        MigrationDecision::MovedBack {
            from,
            to,
            drain_to_activate,
            snapshot_bytes,
            events_admitted_during_handoff,
        }
    } else {
        MigrationDecision::Migrated {
            from,
            to,
            drain_to_activate,
            snapshot_bytes,
            events_admitted_during_handoff,
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "rollback helper constructs Command::Abort and MigrationDecision::RolledBack"
)]
async fn abort_handoff(
    node: &ClusterNode,
    shard: usize,
    key: &ChatKey,
    current_owner: Owner,
    target_worker: Worker,
    done: u64,
    reason: String,
    deadline: Duration,
) -> Result<MigrationDecision, ClusterError> {
    let abort_out = node
        .propose(
            shard,
            Command::Abort {
                key: key.clone(),
                owner: current_owner,
                done,
            },
            deadline,
        )
        .await?;
    let Outcome::Owned(resumed_owner) = abort_out else {
        return Err(ClusterError::HandoffAborted);
    };
    Ok(MigrationDecision::RolledBack {
        target: target_worker,
        resumed_owner,
        reason,
    })
}
