//! External delivery worker with consensus-replicated pre-send claims and `Unknown` reconciliation.
//!
//! - For **non-idempotent** sinks (`supports_dedup() == false`): persists pre-send claims and
//!   `Unknown` states directly in the Paxos consensus log (`Command::ClaimIntent`,
//!   `Command::ReleaseIntentClaim`, `Command::MarkIntentUnknown`, `Command::ReconcileIntent`)
//!   so cross-node failovers with separate local disks can NEVER double-send an uncertain effect.
//! - For **idempotent** sinks (`supports_dedup() == true`): uses a 0-RTT fast path skipping
//!   `ClaimIntent` and committing `Command::Ack` once confirmed.
//! - Guards concurrent `dispatch_head` calls on the same `ChatKey` with a bounded per-key async
//!   mutex, treats explicit `DeliveryOutcome::Rejected` (e.g., HTTP 429/4xx) as retryable by
//!   releasing the claim without poisoning `Unknown`, and deletes local `Delivered` records
//!   immediately after `Command::Ack`.

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner};
use thiserror::Error;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, timeout};

use crate::disk::{ClaimState, DiskClaimLog, DiskError};
use crate::node::{ClusterError, ClusterNode};

/// Permanent delivery identifier preserved across retries and owner changes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeliveryId {
    /// Target chat / entity key.
    pub key: ChatKey,
    /// Completed turn sequence number.
    pub seq: u64,
    /// Zero-based intent index within the turn.
    pub index: usize,
}

/// Outcome returned by an external [`EffectReceiver`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryOutcome {
    /// Named receiver explicitly confirmed acceptance of this effect.
    Confirmed,
    /// Network or response failure after transmission; receiver may already have applied it.
    ResponseLost(String),
    /// Receiver explicitly rejected the send before applying it.
    Rejected(String),
}

/// External sink receiving committed outbox intents from the cluster.
pub trait EffectReceiver: Send + Sync {
    /// True ONLY if this receiver durably deduplicates retries by [`DeliveryId`].
    fn supports_dedup(&self) -> bool;

    /// Per-payload deduplication hint (defaults to [`Self::supports_dedup`]).
    ///
    /// Receivers that serve a mix of idempotent and non-idempotent operations (for example
    /// REST APIs mixing `PUT`/`DELETE` with `POST`) can inspect `payload` so idempotent
    /// intents take the 0-RTT fast path while non-idempotent intents take consensus `ClaimIntent`.
    fn supports_dedup_for_payload(&self, _payload: &[u8]) -> bool {
        self.supports_dedup()
    }

    /// Transmit one intent payload carrying its permanent [`DeliveryId`].
    fn deliver(
        &self,
        id: DeliveryId,
        payload: &[u8],
    ) -> impl Future<Output = DeliveryOutcome> + Send;
}

/// Errors produced by [`ExternalDeliveryWorker`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DeliveryError {
    /// Local claim ledger I/O failure.
    #[error("claim disk error: {0}")]
    Disk(#[from] DiskError),
    /// Cluster proposal or read failure.
    #[error("cluster error: {0}")]
    Cluster(#[from] ClusterError),
    /// Head intent is stuck in `Unknown` and blocks dependent deliveries until reconciled.
    #[error("delivery blocked by Unknown effect {0:?}")]
    BlockedByUnknown(DeliveryId),
    /// Stale owner attempted to claim or acknowledge an intent after handoff.
    #[error("stale owner rejected on cluster delivery command")]
    StaleOwner,
    /// Unauthorized operator reconciliation attempt.
    #[error("unauthorized reconciliation")]
    Unauthorized,
}

/// Operator reconciliation decision after verifying external receiver state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconciliation {
    /// Operator confirmed the external receiver applied the intent; pop outbox head.
    ConfirmedDelivered,
    /// Operator confirmed the external receiver did not apply the intent; unblock resend.
    NotDeliveredReset,
}

/// Authorization decision for an operator reconciliation request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconciliationAuth {
    /// Caller is authorized to reconcile `Unknown` deliveries.
    Authorized,
    /// Caller is not authorized; request must be rejected without mutating state.
    Denied,
}

/// Operator reconciliation request for an ambiguous (`Unknown`) delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileRequest {
    /// Partition shard index hosting the entity.
    pub shard: usize,
    /// Permanent delivery identifier.
    pub id: DeliveryId,
    /// Current actor owner authorized to acknowledge or reset the cluster outbox.
    pub owner: Owner,
    /// Verified external outcome.
    pub decision: Reconciliation,
    /// Authorization check outcome for the caller.
    pub auth: ReconciliationAuth,
}

/// Coordinates consensus-replicated pre-send claims, per-key serialization, external delivery,
/// and quorum `Command::Ack`.
pub struct ExternalDeliveryWorker {
    claims: Arc<DiskClaimLog>,
    key_locks: Mutex<BTreeMap<ChatKey, Weak<AsyncMutex<()>>>>,
}

impl ExternalDeliveryWorker {
    /// Open a delivery worker backed by optional local cache/audit ledger `claims`.
    #[must_use]
    pub fn new(claims: DiskClaimLog) -> Self {
        Self {
            claims: Arc::new(claims),
            key_locks: Mutex::new(BTreeMap::new()),
        }
    }

    fn key_lock(&self, key: &ChatKey) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .key_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = locks.get(key).and_then(Weak::upgrade) {
            return existing;
        }
        // Opportunistically prune dead weak handles to keep memory O(active dispatches).
        if locks.len() >= 64 {
            locks.retain(|_, weak| weak.strong_count() > 0);
        }
        let fresh = Arc::new(AsyncMutex::new(()));
        locks.insert(key.clone(), Arc::downgrade(&fresh));
        fresh
    }

    /// Process the head pending outbox intent for `(shard, key)` under `owner`.
    ///
    /// Serializes concurrent callers for the same `key`, uses replicated `ClaimIntent`
    /// for non-idempotent receivers (`supports_dedup() == false`) and a 0-RTT fast path
    /// for idempotent receivers (`supports_dedup() == true`), releases claims cleanly on
    /// `DeliveryOutcome::Rejected`, and prunes local `Delivered` records after `Command::Ack`.
    #[expect(
        clippy::too_many_lines,
        reason = "serialized pre-send claim, external send, and post-send ack/release/unknown sequence"
    )]
    pub async fn dispatch_head<R: EffectReceiver>(
        &self,
        node: &ClusterNode,
        shard: usize,
        key: ChatKey,
        owner: Owner,
        receiver: &R,
        deadline: Duration,
    ) -> Result<Option<DeliveryId>, DeliveryError> {
        let started = Instant::now();
        let remaining = || deadline.saturating_sub(started.elapsed());
        let lock = self.key_lock(&key);
        let _key_guard = lock.lock().await;

        let rem = remaining();
        if rem.is_zero() {
            return Err(DeliveryError::Cluster(ClusterError::Unknown));
        }
        let Some(view) = node.read_chat_quorum(shard, key.clone(), rem).await? else {
            return Ok(None);
        };
        let Some((seq, index, payload)) = view.outbox.first() else {
            return Ok(None);
        };
        let id = DeliveryId {
            key: key.clone(),
            seq: *seq,
            index: *index,
        };
        let claim_key = DiskClaimLog::claim_key(&key, *seq, *index);
        let supports_dedup = receiver.supports_dedup_for_payload(payload);

        // Fast-path recovery if this node already confirmed delivery locally before crashing
        // prior to committing `Command::Ack`.
        if matches!(self.claims.get(&claim_key), Some(ClaimState::Delivered)) {
            let rem_ack = remaining();
            if rem_ack.is_zero() {
                return Err(DeliveryError::Cluster(ClusterError::Unknown));
            }
            return self
                .ack_and_prune_local(node, shard, id, owner, claim_key, rem_ack)
                .await;
        }

        // Step 1: For non-idempotent sinks, record the pre-send claim durably in consensus
        // so cross-node failover never double-sends an uncertain external side effect.
        if !supports_dedup {
            let rem_claim = remaining();
            if rem_claim.is_zero() {
                return Err(DeliveryError::Cluster(ClusterError::Unknown));
            }
            match node
                .propose(
                    shard,
                    Command::ClaimIntent {
                        key: key.clone(),
                        owner,
                        seq: *seq,
                        index: *index,
                    },
                    rem_claim,
                )
                .await?
            {
                Outcome::IntentClaimed => {
                    let claims_ref = Arc::clone(&self.claims);
                    let k = claim_key.clone();
                    let owner_epoch = owner.epoch;
                    spawn_blocking(move || {
                        claims_ref.upsert(
                            k,
                            ClaimState::Claimed {
                                owner_epoch,
                                attempts: 1,
                                idempotent: false,
                            },
                        )
                    })
                    .await
                    .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
                }
                Outcome::IntentUnknown { cause } => {
                    let claims_ref = Arc::clone(&self.claims);
                    let k = claim_key.clone();
                    spawn_blocking(move || claims_ref.upsert(k, ClaimState::Unknown { cause }))
                        .await
                        .map_err(|_| {
                            DiskError::Io(io::Error::other("claim worker task panicked"))
                        })??;
                    return Err(DeliveryError::BlockedByUnknown(id));
                }
                Outcome::Rejected(_) => return Err(DeliveryError::StaleOwner),
                _ => return Ok(None),
            }
        }

        // Step 2: Execute external delivery outside disk/consensus locks with explicit timeout.
        let deliver_budget = remaining().max(Duration::from_millis(1));
        let delivery_outcome = match timeout(deliver_budget, receiver.deliver(id.clone(), payload))
            .await
        {
            Ok(outcome) => outcome,
            Err(_) => DeliveryOutcome::ResponseLost(String::from("external delivery timed out")),
        };
        let post_budget = remaining().max(Duration::from_millis(500).min(deadline));
        match delivery_outcome {
            DeliveryOutcome::Confirmed => {
                let claims_ref = Arc::clone(&self.claims);
                let k = claim_key.clone();
                spawn_blocking(move || claims_ref.upsert(k, ClaimState::Delivered))
                    .await
                    .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
                self.ack_and_prune_local(node, shard, id, owner, claim_key, post_budget)
                    .await
            }
            DeliveryOutcome::ResponseLost(reason) => {
                if supports_dedup {
                    return Ok(None);
                }
                let _ = node
                    .propose(
                        shard,
                        Command::MarkIntentUnknown {
                            key: key.clone(),
                            owner,
                            seq: *seq,
                            index: *index,
                            cause: reason.clone(),
                        },
                        post_budget,
                    )
                    .await?;
                let claims_ref = Arc::clone(&self.claims);
                spawn_blocking(move || {
                    claims_ref.upsert(claim_key, ClaimState::Unknown { cause: reason })
                })
                .await
                .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
                Err(DeliveryError::BlockedByUnknown(id))
            }
            DeliveryOutcome::Rejected(reason) => {
                if !supports_dedup {
                    let release_out = node
                        .propose(
                            shard,
                            Command::ReleaseIntentClaim {
                                key: key.clone(),
                                owner,
                                seq: *seq,
                                index: *index,
                                reason,
                            },
                            post_budget,
                        )
                        .await?;
                    if matches!(release_out, Outcome::IntentReleased) {
                        let claims_ref = Arc::clone(&self.claims);
                        spawn_blocking(move || claims_ref.remove(claim_key))
                            .await
                            .map_err(|_| {
                                DiskError::Io(io::Error::other("claim worker task panicked"))
                            })??;
                    } else if matches!(release_out, Outcome::Rejected(_)) {
                        return Err(DeliveryError::StaleOwner);
                    }
                }
                Ok(None)
            }
        }
    }

    /// Inspect local mirrored claim state for `id` with zero disk I/O.
    pub fn claim_state(&self, id: &DeliveryId) -> Result<Option<ClaimState>, DeliveryError> {
        Ok(self
            .claims
            .get(&DiskClaimLog::claim_key(&id.key, id.seq, id.index)))
    }

    /// Reconcile an `Unknown` effect across the entire cluster after operator verification.
    pub async fn reconcile_unknown(
        &self,
        node: &ClusterNode,
        req: ReconcileRequest,
        deadline: Duration,
    ) -> Result<(), DeliveryError> {
        self.reconcile_unknown_as(node, req, "authorized_operator", deadline)
            .await
    }

    /// Reconcile an `Unknown` effect recording the exact `operator_id` in the consensus audit trail.
    pub async fn reconcile_unknown_as(
        &self,
        node: &ClusterNode,
        req: ReconcileRequest,
        operator_id: impl Into<String>,
        deadline: Duration,
    ) -> Result<(), DeliveryError> {
        if req.auth != ReconciliationAuth::Authorized {
            return Err(DeliveryError::Unauthorized);
        }
        let operator = operator_id.into();
        let lock = self.key_lock(&req.id.key);
        let _key_guard = lock.lock().await;

        let claim_key = DiskClaimLog::claim_key(&req.id.key, req.id.seq, req.id.index);
        let confirmed_delivered = req.decision == Reconciliation::ConfirmedDelivered;
        let outcome = node
            .propose(
                req.shard,
                Command::ReconcileIntent {
                    key: req.id.key.clone(),
                    owner: req.owner,
                    seq: req.id.seq,
                    index: req.id.index,
                    confirmed_delivered,
                    operator: if operator.is_empty() {
                        String::from("authorized_operator")
                    } else {
                        operator
                    },
                },
                deadline,
            )
            .await?;
        match outcome {
            Outcome::Acknowledged | Outcome::IntentReleased => {
                let claims_ref = Arc::clone(&self.claims);
                spawn_blocking(move || claims_ref.remove(claim_key))
                    .await
                    .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
                Ok(())
            }
            Outcome::Rejected(_) => Err(DeliveryError::StaleOwner),
            _ => Err(DeliveryError::Cluster(ClusterError::Unknown)),
        }
    }

    async fn ack_and_prune_local(
        &self,
        node: &ClusterNode,
        shard: usize,
        id: DeliveryId,
        owner: Owner,
        claim_key: String,
        deadline: Duration,
    ) -> Result<Option<DeliveryId>, DeliveryError> {
        match node
            .propose(
                shard,
                Command::Ack {
                    key: id.key.clone(),
                    owner,
                    seq: id.seq,
                    index: id.index,
                },
                deadline,
            )
            .await?
        {
            Outcome::Acknowledged => {
                let claims_ref = Arc::clone(&self.claims);
                let _ = spawn_blocking(move || claims_ref.remove(claim_key)).await;
                Ok(Some(id))
            }
            Outcome::Rejected(_) => {
                // Ownership moved on; drop stale local `Delivered` cache entry so this node does
                // not keep re-attempting Ack with an obsolete epoch.
                let claims_ref = Arc::clone(&self.claims);
                let _ = spawn_blocking(move || claims_ref.remove(claim_key)).await;
                Err(DeliveryError::StaleOwner)
            }
            _ => Ok(None),
        }
    }
}
