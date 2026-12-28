//! External delivery worker with real-disk pre-send claims and `Unknown` reconciliation.
//!
//! Persists pre-send claims to real disk ([`DiskClaimLog`]), preserves the permanent
//! delivery identifier `(ChatKey, seq, index)` across owner handoffs, retries safely
//! only against receivers that durably deduplicate, and records `Unknown` + requires
//! explicit operator reconciliation on ambiguous non-idempotent sends.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use relega_cluster::{ChatKey, Command, Outcome, Owner};
use thiserror::Error;
use tokio::task::spawn_blocking;

use crate::disk::{ClaimMutation, ClaimState, DiskClaimLog, DiskError};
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
    /// Stale owner attempted to acknowledge an intent after handoff.
    #[error("stale owner rejected on cluster Ack")]
    StaleOwner,
    /// Unauthorized operator reconciliation attempt.
    #[error("unauthorized reconciliation")]
    Unauthorized,
}

/// Operator reconciliation decision after verifying external receiver state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconciliation {
    /// Operator confirmed the external receiver applied the intent; mark delivered and `Ack`.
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
}

impl ExternalDeliveryWorker {
    /// Open a delivery worker backed by real-disk `claims`.
    #[must_use]
    pub fn new(claims: DiskClaimLog) -> Self {
        Self {
            claims: Arc::new(claims),
        }
    }

    /// Process the head pending outbox intent for `(shard, key)` under `owner`.
    ///
    /// Returns `Ok(Some(id))` if an intent was confirmed and `Ack`ed in the cluster,
    /// `Ok(None)` if the outbox is empty, or `Err(DeliveryError::BlockedByUnknown(id))`
    /// if a non-idempotent send had an ambiguous outcome requiring reconciliation.
    #[expect(
        clippy::too_many_lines,
        reason = "pre-send claim persistence, external send, and post-send reconciliation are kept atomic in sequence"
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
        enum PreSendStep {
            Send,
            AlreadyDelivered,
            BlockedByUnknown,
        }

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
        let supports_dedup = receiver.supports_dedup();

        // Step 1: Check existing durable claim and append WAL claim on blocking pool BEFORE send.
        let claims_ref = Arc::clone(&self.claims);
        let pre_key = claim_key.clone();
        let owner_epoch = owner.epoch;
        let pre_step = spawn_blocking(move || {
            claims_ref.update_atomic(|map| match map.get(&pre_key) {
                Some(ClaimState::Unknown { .. }) => {
                    (ClaimMutation::None, PreSendStep::BlockedByUnknown)
                }
                Some(ClaimState::Delivered) => (ClaimMutation::None, PreSendStep::AlreadyDelivered),
                Some(ClaimState::Claimed {
                    idempotent: false, ..
                }) => (
                    ClaimMutation::Upsert(
                        pre_key,
                        ClaimState::Unknown {
                            cause: String::from(
                                "unresolved claim after crash on non-idempotent sink",
                            ),
                        },
                    ),
                    PreSendStep::BlockedByUnknown,
                ),
                Some(ClaimState::Claimed {
                    attempts,
                    idempotent: true,
                    ..
                }) => (
                    ClaimMutation::Upsert(
                        pre_key,
                        ClaimState::Claimed {
                            owner_epoch,
                            attempts: attempts.saturating_add(1),
                            idempotent: true,
                        },
                    ),
                    PreSendStep::Send,
                ),
                None => (
                    ClaimMutation::Upsert(
                        pre_key,
                        ClaimState::Claimed {
                            owner_epoch,
                            attempts: 1,
                            idempotent: supports_dedup,
                        },
                    ),
                    PreSendStep::Send,
                ),
            })
        })
        .await
        .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;

        match pre_step {
            PreSendStep::BlockedByUnknown => return Err(DeliveryError::BlockedByUnknown(id)),
            PreSendStep::AlreadyDelivered => {
                return self.ack_cluster(node, shard, id, owner, deadline).await;
            }
            PreSendStep::Send => {}
        }

        // Step 2: Execute external delivery outside disk lock.
        match receiver.deliver(id.clone(), payload).await {
            DeliveryOutcome::Confirmed => {
                let claims_ref = Arc::clone(&self.claims);
                spawn_blocking(move || claims_ref.upsert(claim_key, ClaimState::Delivered))
                    .await
                    .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
                self.ack_cluster(node, shard, id, owner, deadline).await
            }
            DeliveryOutcome::ResponseLost(reason) => {
                if supports_dedup {
                    // Deduplicating receiver -> keep Claimed(idempotent=true) so retry/handoff
                    // safely re-sends using the exact same DeliveryId.
                    return Ok(None);
                }
                let claims_ref = Arc::clone(&self.claims);
                spawn_blocking(move || {
                    claims_ref.upsert(claim_key, ClaimState::Unknown { cause: reason })
                })
                .await
                .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
                Err(DeliveryError::BlockedByUnknown(id))
            }
            DeliveryOutcome::Rejected(_) => Ok(None),
        }
    }

    /// Inspect persisted claim state for `id` with zero disk I/O.
    pub fn claim_state(&self, id: &DeliveryId) -> Result<Option<ClaimState>, DeliveryError> {
        Ok(self
            .claims
            .get(&DiskClaimLog::claim_key(&id.key, id.seq, id.index)))
    }

    /// Reconcile an `Unknown` effect after operator verification.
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
        let decision = req.decision;
        let claims_ref = Arc::clone(&self.claims);
        spawn_blocking(move || match decision {
            Reconciliation::ConfirmedDelivered => {
                claims_ref.upsert(claim_key, ClaimState::Delivered)
            }
            Reconciliation::NotDeliveredReset => claims_ref.remove(claim_key),
        })
        .await
        .map_err(|_| DiskError::Io(io::Error::other("claim worker task panicked")))??;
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
