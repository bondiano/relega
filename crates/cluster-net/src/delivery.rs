//! External delivery worker beyond the simulator (`DM4`).
//!
//! Persists pre-send claims to real disk ([`DiskClaimLog`]), preserves the permanent
//! delivery identifier `(ChatKey, seq, index)` across owner handoffs, retries safely
//! only against receivers that durably deduplicate, and records `Unknown` + requires
//! explicit operator reconciliation on ambiguous non-idempotent sends.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner};
use thiserror::Error;

use crate::disk::{ClaimState, DiskClaimLog, DiskError};
use crate::node::{ClusterError, ClusterNode};

/// Permanent delivery identifier preserved across retries and owner changes (`AC-DM4.2`).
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

/// External sink receiving committed outbox intents from the cluster (`DM4`).
pub trait EffectReceiver: Send + Sync {
    /// True ONLY if this receiver durably deduplicates retries by [`DeliveryId`].
    fn supports_dedup(&self) -> bool;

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
    /// Stale owner attempted to acknowledge an intent after handoff (`AC-DM4.2`).
    #[error("stale owner rejected on cluster Ack")]
    StaleOwner,
    /// Unauthorized operator reconciliation attempt.
    #[error("unauthorized reconciliation")]
    Unauthorized,
}

/// Operator reconciliation decision after verifying external receiver state (`AC-DM4.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconciliation {
    /// Operator confirmed the external receiver applied the intent; mark delivered and `Ack`.
    ConfirmedDelivered,
    /// Operator confirmed the external receiver did not apply the intent; unblock resend.
    NotDeliveredReset,
}

/// Authorization decision for an operator reconciliation request (`AC-DM4.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconciliationAuth {
    /// Caller is authorized to reconcile `Unknown` deliveries.
    Authorized,
    /// Caller is not authorized; request must be rejected without mutating state.
    Denied,
}

/// Operator reconciliation request for an ambiguous (`Unknown`) delivery (`AC-DM4.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileRequest {
    /// Partition shard index hosting the entity.
    pub shard: usize,
    /// Permanent delivery identifier.
    pub id: DeliveryId,
    /// Current actor owner authorized to acknowledge the cluster outbox.
    pub owner: Owner,
    /// Verified external outcome.
    pub decision: Reconciliation,
    /// Authorization check outcome for the caller.
    pub auth: ReconciliationAuth,
}

/// Coordinates real-disk pre-send claims, external delivery, and quorum `Command::Ack`.
pub struct ExternalDeliveryWorker {
    claims: Arc<DiskClaimLog>,
    lock: Mutex<()>,
}

impl ExternalDeliveryWorker {
    /// Open a delivery worker backed by real-disk `claims`.
    #[must_use]
    pub fn new(claims: DiskClaimLog) -> Self {
        Self {
            claims: Arc::new(claims),
            lock: Mutex::new(()),
        }
    }

    /// Process the head pending outbox intent for `(shard, key)` under `owner`.
    ///
    /// Returns `Ok(Some(id))` if an intent was confirmed and `Ack`ed in the cluster,
    /// `Ok(None)` if the outbox is empty, or `Err(DeliveryError::BlockedByUnknown(id))`
    /// if a non-idempotent send had an ambiguous outcome requiring reconciliation.
    pub async fn dispatch_head<R: EffectReceiver>(
        &self,
        node: &ClusterNode,
        shard: usize,
        key: ChatKey,
        owner: Owner,
        receiver: &R,
        deadline: Duration,
    ) -> Result<Option<DeliveryId>, DeliveryError> {
        let Some(view) = node.read_chat_quorum(shard, key.clone(), deadline).await? else {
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

        // Step 1: Check existing durable claim and persist new claim BEFORE network send.
        {
            let guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
            let mut map = self.claims.load()?;
            match map.get(&claim_key).cloned() {
                Some(ClaimState::Unknown { .. }) => {
                    return Err(DeliveryError::BlockedByUnknown(id));
                }
                Some(ClaimState::Delivered) => {
                    // Already delivered before a crash prior to cluster Ack -> just Ack!
                    drop(guard);
                    return self.ack_cluster(node, shard, id, owner, deadline).await;
                }
                Some(ClaimState::Claimed {
                    idempotent: false, ..
                }) => {
                    // Prior process crashed after persisting claim on non-idempotent sink!
                    map.insert(
                        claim_key,
                        ClaimState::Unknown {
                            cause: "unresolved claim after crash on non-idempotent sink".into(),
                        },
                    );
                    self.claims.save(&map)?;
                    return Err(DeliveryError::BlockedByUnknown(id));
                }
                Some(ClaimState::Claimed {
                    attempts,
                    idempotent: true,
                    ..
                }) => {
                    map.insert(
                        claim_key.clone(),
                        ClaimState::Claimed {
                            owner_epoch: owner.epoch,
                            attempts: attempts.saturating_add(1),
                            idempotent: true,
                        },
                    );
                    self.claims.save(&map)?;
                }
                None => {
                    map.insert(
                        claim_key.clone(),
                        ClaimState::Claimed {
                            owner_epoch: owner.epoch,
                            attempts: 1,
                            idempotent: receiver.supports_dedup(),
                        },
                    );
                    self.claims.save(&map)?;
                }
            }
        }

        // Step 2: Execute external delivery outside disk lock.
        match receiver.deliver(id.clone(), payload).await {
            DeliveryOutcome::Confirmed => {
                {
                    let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut map = self.claims.load()?;
                    map.insert(claim_key, ClaimState::Delivered);
                    self.claims.save(&map)?;
                }
                self.ack_cluster(node, shard, id, owner, deadline).await
            }
            DeliveryOutcome::ResponseLost(reason) => {
                if receiver.supports_dedup() {
                    // Deduplicating receiver -> keep Claimed(idempotent=true) so retry/handoff
                    // safely re-sends using the exact same DeliveryId.
                    return Ok(None);
                }
                {
                    let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut map = self.claims.load()?;
                    map.insert(claim_key, ClaimState::Unknown { cause: reason });
                    self.claims.save(&map)?;
                }
                Err(DeliveryError::BlockedByUnknown(id))
            }
            DeliveryOutcome::Rejected(_) => Ok(None),
        }
    }

    /// Inspect persisted claim state for `id`.
    pub fn claim_state(&self, id: &DeliveryId) -> Result<Option<ClaimState>, DeliveryError> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let map = self.claims.load()?;
        Ok(map
            .get(&DiskClaimLog::claim_key(&id.key, id.seq, id.index))
            .cloned())
    }

    /// Reconcile an `Unknown` effect after operator verification (`AC-DM4.2`).
    pub async fn reconcile_unknown(
        &self,
        node: &ClusterNode,
        req: ReconcileRequest,
        deadline: Duration,
    ) -> Result<(), DeliveryError> {
        if req.auth != ReconciliationAuth::Authorized {
            return Err(DeliveryError::Unauthorized);
        }
        let claim_key = DiskClaimLog::claim_key(&req.id.key, req.id.seq, req.id.index);
        {
            let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
            let mut map = self.claims.load()?;
            match req.decision {
                Reconciliation::ConfirmedDelivered => {
                    map.insert(claim_key, ClaimState::Delivered);
                }
                Reconciliation::NotDeliveredReset => {
                    map.remove(&claim_key);
                }
            }
            self.claims.save(&map)?;
        }
        if req.decision == Reconciliation::ConfirmedDelivered {
            let _ = self
                .ack_cluster(node, req.shard, req.id, req.owner, deadline)
                .await?;
        }
        Ok(())
    }

    async fn ack_cluster(
        &self,
        node: &ClusterNode,
        shard: usize,
        id: DeliveryId,
        owner: Owner,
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
            Outcome::Acknowledged => Ok(Some(id)),
            Outcome::Rejected(_) => Err(DeliveryError::StaleOwner),
            _ => Ok(None),
        }
    }
}
