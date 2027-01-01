//! Cross-shard orchestrated Durable Saga coordinator using Two-Phase Holds
//! (`Reserve -> Confirm / Compensate`) built over [`DurableHost`],
//! [`relega_storage::StepJournal`], [`relega_storage::AwakeableRegistry`], and replicated
//! [`ScheduleOp`] timeouts.
//!
//! Guarantees exact balance / resource conservation across independent shards even under
//! mid-saga coordinator crash, voter crash, network retries, and downstream rejections.

use std::collections::BTreeMap;
use std::time::Duration;

use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_storage::{
    AdmitOutcome, AdmitRequest, Clock, DurableError, DurableExecutionEnvelope, DurableHost,
    ExecutionStatus, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleSpec, StepStatus, TurnCommit,
    TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::time::sleep;

/// Durable codec tag for ledger account turns.
pub const LEDGER_TURN_CODEC: &str = "relega.ledger.v1";
/// Durable codec tag for saga coordinator turns.
pub const SAGA_TURN_CODEC: &str = "relega.saga.v1";
/// Durable schedule handler name for saga timeout compensation.
pub const SAGA_TIMEOUT_HANDLER: &str = "relega.saga.timeout";

const MAX_DRAIN_RETRIES: usize = 96;

/// Errors returned by [`LedgerAccountClient`] or [`DurableSagaCoordinator`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SagaError {
    /// Underlying replicated [`DurableHost`] error.
    #[error("durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Serialization error.
    #[error("saga codec error: {0}")]
    Codec(String),
    /// Account rejected the hold (for example insufficient balance, frozen account, or cap).
    #[error("account rejected hold: {0}")]
    HoldRejected(String),
    /// Compensation failed and was recorded in `SagaPhase::CompensationFailed` for operator/DLQ recovery.
    #[error("saga compensation failed: {0}")]
    CompensationFailed(String),
}

/// Active two-phase pending hold stored inside a [`LedgerAccountState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingHold {
    /// Unique saga transfer identifier.
    pub transfer_id: String,
    /// Positive amount held.
    pub amount: u64,
    /// True for debit hold (deducted from available immediately); false for credit hold.
    pub is_debit: bool,
}

/// Durable double-entry account state persisted on one shard via [`DurableHost`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerAccountState {
    /// Posted (confirmed) balance.
    pub posted_balance: u64,
    /// Active debit holds currently reserved (subtracted from available balance).
    pub pending_debits: u64,
    /// Active credit holds currently reserved.
    pub pending_credits: u64,
    /// Optional upper balance cap (used to reject over-limit incoming transfers).
    pub max_balance: Option<u64>,
    /// True when account is frozen and refuses all new holds.
    pub frozen: bool,
    /// Active holds keyed by side-qualified transfer key (`D:<id>` / `C:<id>`) so self-transfers
    /// (`from == to`) never collide between debit and credit legs.
    pub holds: BTreeMap<String, PendingHold>,
}

impl LedgerAccountState {
    /// Available spendable balance (`posted_balance - pending_debits`).
    #[must_use]
    pub const fn available_balance(&self) -> u64 {
        self.posted_balance.saturating_sub(self.pending_debits)
    }
}

fn debit_hold_key(transfer_id: &str) -> String {
    format!("D:{transfer_id}")
}

fn credit_hold_key(transfer_id: &str) -> String {
    format!("C:{transfer_id}")
}

/// One replicated ledger mutation executed atomically on a single account actor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedgerOp {
    /// Seed initial posted balance and optional policy flags.
    Initialize {
        /// Starting balance.
        initial_balance: u64,
        /// Optional maximum allowed balance.
        max_balance: Option<u64>,
        /// Optional frozen flag.
        frozen: bool,
    },
    /// Phase 1: reserve a debit hold (fails if frozen, zero amount, or insufficient available balance).
    ReserveDebit {
        /// Unique transfer ID.
        transfer_id: String,
        /// Positive amount.
        amount: u64,
    },
    /// Phase 1: reserve a credit hold (fails if frozen, zero amount, overflow, or exceeding `max_balance`).
    ReserveCredit {
        /// Unique transfer ID.
        transfer_id: String,
        /// Positive amount.
        amount: u64,
    },
    /// Phase 2 (commit): finalize a reserved hold onto `posted_balance` (idempotent).
    ConfirmHold {
        /// Unique transfer ID.
        transfer_id: String,
    },
    /// Phase 2 (commit): finalize a specific side (`is_debit = true` for debit, `false` for credit).
    ConfirmSide {
        /// Unique transfer ID.
        transfer_id: String,
        /// True to confirm the debit leg; false to confirm the credit leg.
        is_debit: bool,
    },
    /// Phase 2 (compensate): release a reserved hold without changing `posted_balance` (idempotent).
    VoidHold {
        /// Unique transfer ID.
        transfer_id: String,
    },
    /// Phase 2 (compensate): release a specific side (`is_debit = true` for debit, `false` for credit).
    VoidSide {
        /// Unique transfer ID.
        transfer_id: String,
        /// True to void the debit leg; false to void the credit leg.
        is_debit: bool,
    },
}

/// Client executing fenced, concurrency-safe, idempotent [`LedgerOp`] turns on any [`DurableHost`].
#[derive(Clone)]
pub struct LedgerAccountClient<H> {
    host: H,
    owner_id: String,
    owner_epoch: u64,
}

impl<H: DurableHost> LedgerAccountClient<H> {
    /// Create a ledger client backed by `host`.
    pub fn new(host: H, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        Self {
            host,
            owner_id: owner_id.into(),
            owner_epoch,
        }
    }

    /// Read current [`LedgerAccountState`] for `account_addr`.
    pub async fn load(&self, account_addr: &str) -> Result<LedgerAccountState, SagaError> {
        let Some(actor) = self.host.actor(account_addr).await? else {
            return Ok(LedgerAccountState::default());
        };
        if actor.snapshot.is_empty() {
            return Ok(LedgerAccountState::default());
        }
        serde_json::from_slice(&actor.snapshot).map_err(|e| SagaError::Codec(e.to_string()))
    }

    async fn ensure_owner(&self, addr: &str) -> Result<relega_storage::DurableActor, SagaError> {
        for attempt in 0..MAX_DRAIN_RETRIES {
            let existing = self.host.actor(addr).await?;
            match existing {
                Some(a) if a.owner_id == self.owner_id => return Ok(a),
                Some(a) => {
                    let next_ep = a.owner_epoch.max(self.owner_epoch).saturating_add(1);
                    match self.host.claim_owner(addr, &self.owner_id, next_ep).await {
                        Ok(claimed) => return Ok(claimed),
                        Err(DurableError::StaleOwner) if attempt + 1 < MAX_DRAIN_RETRIES => {
                            sleep(Duration::from_millis(2 + (attempt as u64 % 5))).await;
                        }
                        Err(err) => return Err(err.into()),
                    }
                }
                None => {
                    let ep = self.owner_epoch.max(1);
                    match self.host.claim_owner(addr, &self.owner_id, ep).await {
                        Ok(claimed) => return Ok(claimed),
                        Err(DurableError::StaleOwner) if attempt + 1 < MAX_DRAIN_RETRIES => {
                            sleep(Duration::from_millis(2 + (attempt as u64 % 5))).await;
                        }
                        Err(err) => return Err(err.into()),
                    }
                }
            }
        }
        Err(SagaError::Durable(DurableError::StaleOwner))
    }

    /// Execute one idempotent [`LedgerOp`] under `receipt_key` on `account_addr` using a
    /// cooperative FIFO inbox head-drain loop so concurrent transfers never wedge on
    /// `SequenceMismatch` or `StaleOwner`.
    #[expect(
        clippy::too_many_lines,
        reason = "cooperative FIFO head-drain loop admits op and drains prior queued turns under fenced ownership"
    )]
    pub async fn apply(
        &self,
        account_addr: &str,
        receipt_key: &str,
        op: LedgerOp,
    ) -> Result<LedgerAccountState, SagaError> {
        let payload = serde_json::to_vec(&op).map_err(|e| SagaError::Codec(e.to_string()))?;
        let admit = self
            .host
            .admit(&AdmitRequest {
                address: account_addr.to_owned(),
                receipt_key: receipt_key.to_owned(),
                codec: String::from(LEDGER_TURN_CODEC),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 128,
            })
            .await?;

        if let AdmitOutcome::Duplicate {
            status,
            cached_outcome,
            ..
        } = admit
        {
            match status {
                AckStatus::Committed { .. } | AckStatus::Delivered => {
                    return self.load(account_addr).await;
                }
                AckStatus::Rejected { .. } => {
                    let reason = cached_outcome
                        .and_then(|b| String::from_utf8(b).ok())
                        .unwrap_or_else(|| String::from("rejected"));
                    return Err(SagaError::HoldRejected(reason));
                }
                AckStatus::Accepted { .. } | AckStatus::Unknown => {}
            }
        }

        // Cooperative FIFO head-drain loop: drain head entries in strict inbox sequence order
        // until our `receipt_key` reaches a terminal `Committed` or `Rejected` status.
        for attempt in 0..MAX_DRAIN_RETRIES {
            if let Some(rcpt) = self.host.receipt(receipt_key).await? {
                match rcpt.status {
                    AckStatus::Committed { .. } | AckStatus::Delivered => {
                        return self.load(account_addr).await;
                    }
                    AckStatus::Rejected { .. } => {
                        let reason = rcpt
                            .cached_outcome
                            .and_then(|b| String::from_utf8(b).ok())
                            .unwrap_or_else(|| String::from("rejected"));
                        return Err(SagaError::HoldRejected(reason));
                    }
                    AckStatus::Accepted { .. } | AckStatus::Unknown => {}
                }
            }

            let Some(head) = self.host.peek_head(account_addr).await? else {
                // Inbox drained by a concurrent peer; re-check receipt on next iteration.
                sleep(Duration::from_millis(2)).await;
                continue;
            };
            let actor = self.ensure_owner(account_addr).await?;
            let mut state: LedgerAccountState = if actor.snapshot.is_empty() {
                LedgerAccountState::default()
            } else {
                serde_json::from_slice(&actor.snapshot)
                    .map_err(|e| SagaError::Codec(e.to_string()))?
            };

            let head_op: LedgerOp = serde_json::from_slice(&head.payload)
                .map_err(|e| SagaError::Codec(format!("decode head LedgerOp: {e}")))?;
            let apply_res = apply_ledger_transition(&mut state, head_op);
            let is_mine = head.receipt_key == receipt_key;
            let commit_kind = match &apply_res {
                Ok(()) => {
                    let next_snap =
                        serde_json::to_vec(&state).map_err(|e| SagaError::Codec(e.to_string()))?;
                    TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: next_snap,
                        cached_reply: Some(b"ok".to_vec()),
                        operation_key: None,
                        facts: Vec::new(),
                        effects: Vec::new(),
                    }
                }
                Err(reason) => TurnCommitKind::Reject {
                    cached_rejection: reason.as_bytes().to_vec(),
                },
            };

            match self
                .host
                .complete_turn(TurnCommit {
                    address: account_addr.to_owned(),
                    expected_seq: head.seq,
                    expected_revision: actor.revision,
                    owner_id: actor.owner_id,
                    owner_epoch: actor.owner_epoch,
                    kind: commit_kind,
                    receipt_ttl: Some(Duration::from_secs(3600)),
                })
                .await
            {
                Ok(_) => {
                    if is_mine {
                        return match apply_res {
                            Ok(()) => Ok(state),
                            Err(reason) => Err(SagaError::HoldRejected(reason)),
                        };
                    }
                }
                Err(DurableError::StaleOwner | DurableError::SequenceMismatch)
                    if attempt + 1 < MAX_DRAIN_RETRIES =>
                {
                    sleep(Duration::from_millis(2 + (attempt as u64 % 6))).await;
                }
                Err(err) => return Err(err.into()),
            }
        }

        Err(SagaError::Durable(DurableError::SequenceMismatch))
    }
}

fn confirm_hold_key(state: &mut LedgerAccountState, key: &str) -> bool {
    if let Some(hold) = state.holds.remove(key) {
        if hold.is_debit {
            state.pending_debits = state.pending_debits.saturating_sub(hold.amount);
            state.posted_balance = state.posted_balance.saturating_sub(hold.amount);
        } else {
            state.pending_credits = state.pending_credits.saturating_sub(hold.amount);
            state.posted_balance = state.posted_balance.saturating_add(hold.amount);
        }
        true
    } else {
        false
    }
}

fn void_hold_key(state: &mut LedgerAccountState, key: &str) -> bool {
    if let Some(hold) = state.holds.remove(key) {
        if hold.is_debit {
            state.pending_debits = state.pending_debits.saturating_sub(hold.amount);
        } else {
            state.pending_credits = state.pending_credits.saturating_sub(hold.amount);
        }
        true
    } else {
        false
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single auditable double-entry balance and hold state transition table"
)]
fn apply_ledger_transition(state: &mut LedgerAccountState, op: LedgerOp) -> Result<(), String> {
    match op {
        LedgerOp::Initialize {
            initial_balance,
            max_balance,
            frozen,
        } => {
            state.posted_balance = initial_balance;
            state.max_balance = max_balance;
            state.frozen = frozen;
            Ok(())
        }
        LedgerOp::ReserveDebit {
            transfer_id,
            amount,
        } => {
            let key = debit_hold_key(&transfer_id);
            if state.holds.contains_key(&key) || state.holds.contains_key(&transfer_id) {
                return Ok(());
            }
            if state.frozen {
                return Err(String::from("source account is frozen"));
            }
            if amount == 0 || state.available_balance() < amount {
                return Err(String::from("insufficient available balance"));
            }
            let Some(next_pending) = state.pending_debits.checked_add(amount) else {
                return Err(String::from("pending_debits overflow"));
            };
            state.pending_debits = next_pending;
            state.holds.insert(
                key,
                PendingHold {
                    transfer_id,
                    amount,
                    is_debit: true,
                },
            );
            Ok(())
        }
        LedgerOp::ReserveCredit {
            transfer_id,
            amount,
        } => {
            let key = credit_hold_key(&transfer_id);
            if state.holds.contains_key(&key) {
                return Ok(());
            }
            if state.frozen {
                return Err(String::from("destination account is frozen"));
            }
            if amount == 0 {
                return Err(String::from("credit amount must be positive"));
            }
            let Some(next_pending) = state.pending_credits.checked_add(amount) else {
                return Err(String::from("pending_credits overflow"));
            };
            let Some(projected) = state.posted_balance.checked_add(next_pending) else {
                return Err(String::from("credit exceeds u64 balance range"));
            };
            if let Some(cap) = state.max_balance
                && projected > cap
            {
                return Err(format!("credit exceeds max_balance cap {cap}"));
            }
            state.pending_credits = next_pending;
            state.holds.insert(
                key,
                PendingHold {
                    transfer_id,
                    amount,
                    is_debit: false,
                },
            );
            Ok(())
        }
        LedgerOp::ConfirmHold { transfer_id } => {
            let d_key = debit_hold_key(&transfer_id);
            let c_key = credit_hold_key(&transfer_id);
            if !confirm_hold_key(state, &d_key) && !confirm_hold_key(state, &c_key) {
                let _ = confirm_hold_key(state, &transfer_id);
            }
            Ok(())
        }
        LedgerOp::ConfirmSide {
            transfer_id,
            is_debit,
        } => {
            let key = if is_debit {
                debit_hold_key(&transfer_id)
            } else {
                credit_hold_key(&transfer_id)
            };
            if !confirm_hold_key(state, &key) {
                let _ = confirm_hold_key(state, &transfer_id);
            }
            Ok(())
        }
        LedgerOp::VoidHold { transfer_id } => {
            let d_key = debit_hold_key(&transfer_id);
            let c_key = credit_hold_key(&transfer_id);
            if !void_hold_key(state, &d_key) && !void_hold_key(state, &c_key) {
                let _ = void_hold_key(state, &transfer_id);
            }
            Ok(())
        }
        LedgerOp::VoidSide {
            transfer_id,
            is_debit,
        } => {
            let key = if is_debit {
                debit_hold_key(&transfer_id)
            } else {
                credit_hold_key(&transfer_id)
            };
            if !void_hold_key(state, &key) {
                let _ = void_hold_key(state, &transfer_id);
            }
            Ok(())
        }
    }
}

/// Request describing a cross-shard two-phase transfer saga.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossShardTransfer {
    /// Globally unique idempotency / transfer identifier.
    pub transfer_id: String,
    /// Source account actor address (may live on shard A).
    pub from_account: String,
    /// Destination account actor address (may live on shard B).
    pub to_account: String,
    /// Positive transfer amount.
    pub amount: u64,
    /// Optional timeout schedule TTL for automatic compensation recovery.
    pub timeout: Duration,
}

/// Persisted state of one orchestrated cross-shard transfer saga.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSagaState {
    /// Transfer parameters.
    pub transfer: CrossShardTransfer,
    /// Current terminal or in-progress phase.
    pub phase: SagaPhase,
    /// Optional failure reason if compensated or rejected.
    pub failure_reason: Option<String>,
}

/// Lifecycle state of a [`DurableSagaCoordinator`] transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SagaPhase {
    /// Initial state before reserving holds.
    Started,
    /// Source debit hold reserved; reserving destination credit hold.
    DebitReserved,
    /// Both holds reserved; confirming both accounts.
    BothReserved,
    /// Both accounts confirmed; transfer durably committed.
    Committed,
    /// Durably committed to compensating (voiding source debit hold) before calling `VoidSide`.
    Compensating,
    /// Destination hold rejected or timed out; source debit hold compensated (voided).
    Compensated,
    /// Source debit hold itself was rejected before any hold was taken.
    Rejected,
    /// Compensation failed persistently and requires operator / DLQ intervention.
    CompensationFailed,
}

/// Final outcome of executing or resuming a cross-shard [`CrossShardTransfer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SagaOutcome {
    /// Both accounts confirmed atomically via Two-Phase Holds.
    Committed,
    /// Source debit hold was cleanly voided after downstream rejection or timeout.
    Compensated {
        /// Rejection or timeout reason.
        reason: String,
    },
    /// Rejected on source account before any hold was created.
    Rejected {
        /// Rejection reason from source account.
        reason: String,
    },
}

/// Crash-recoverable Two-Phase-Hold Saga orchestrator built directly over [`DurableHost`],
/// [`relega_storage::StepJournal`], [`relega_storage::AwakeableRegistry`], and replicated
/// [`ScheduleOp`] timeouts.
///
/// Re-invoking [`Self::execute_or_resume`] with the same `transfer_id` on ANY surviving node
/// replays completed journaled steps without double-debiting, double-crediting, or minting
/// money on compensation crashes, and drives interrupted or timed-out sagas cleanly to
/// `Committed` or `Compensated`.
pub struct DurableSagaCoordinator<H, C> {
    host: H,
    clock: C,
    owner_id: String,
    owner_epoch: u64,
}

impl<H: DurableHost + Clone, C: Clock> DurableSagaCoordinator<H, C> {
    /// Create a coordinator backed by `host` and `clock`.
    pub fn new(host: H, clock: C, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        Self {
            host,
            clock,
            owner_id: owner_id.into(),
            owner_epoch,
        }
    }

    fn saga_address(transfer_id: &str) -> String {
        format!("saga:transfer:{transfer_id}")
    }

    async fn load_or_init_envelope(
        &self,
        transfer: &CrossShardTransfer,
    ) -> Result<(DurableExecutionEnvelope, TransferSagaState), SagaError> {
        let addr = Self::saga_address(&transfer.transfer_id);
        if let Some(actor) = self.host.actor(&addr).await?
            && !actor.snapshot.is_empty()
        {
            let env = DurableExecutionEnvelope::decode_bytes(&actor.snapshot)
                .map_err(|e| SagaError::Codec(e.to_string()))?;
            let state: TransferSagaState = serde_json::from_value(env.state_json.clone())
                .map_err(|e| SagaError::Codec(e.to_string()))?;
            return Ok((env, state));
        }
        let state = TransferSagaState {
            transfer: transfer.clone(),
            phase: SagaPhase::Started,
            failure_reason: None,
        };
        let env = DurableExecutionEnvelope::new(
            transfer.transfer_id.clone(),
            "cross_shard_transfer_saga",
            1,
            &state,
        )
        .map_err(|e| SagaError::Codec(e.to_string()))?;
        Ok((env, state))
    }

    async fn ensure_saga_owner(
        &self,
        addr: &str,
    ) -> Result<relega_storage::DurableActor, SagaError> {
        for attempt in 0..MAX_DRAIN_RETRIES {
            let existing = self.host.actor(addr).await?;
            match existing {
                Some(a) if a.owner_id == self.owner_id => return Ok(a),
                Some(a) => {
                    let next_ep = a.owner_epoch.max(self.owner_epoch).saturating_add(1);
                    match self.host.claim_owner(addr, &self.owner_id, next_ep).await {
                        Ok(claimed) => return Ok(claimed),
                        Err(DurableError::StaleOwner) if attempt + 1 < MAX_DRAIN_RETRIES => {
                            sleep(Duration::from_millis(2 + (attempt as u64 % 5))).await;
                        }
                        Err(err) => return Err(err.into()),
                    }
                }
                None => {
                    let ep = self.owner_epoch.max(1);
                    match self.host.claim_owner(addr, &self.owner_id, ep).await {
                        Ok(claimed) => return Ok(claimed),
                        Err(DurableError::StaleOwner) if attempt + 1 < MAX_DRAIN_RETRIES => {
                            sleep(Duration::from_millis(2 + (attempt as u64 % 5))).await;
                        }
                        Err(err) => return Err(err.into()),
                    }
                }
            }
        }
        Err(SagaError::Durable(DurableError::StaleOwner))
    }

    /// Persist `env` + `state` + `schedule_ops` cleanly on `saga:transfer:{transfer_id}`,
    /// draining any stale inbox head entries (such as delivered `SAGA_TIMEOUT_HANDLER` schedule
    /// triggers or uncommitted crashed coordinator turns) without `SequenceMismatch`.
    async fn persist_envelope(
        &self,
        transfer_id: &str,
        step_tag: &str,
        env: &mut DurableExecutionEnvelope,
        state: &TransferSagaState,
        schedule_ops: &[ScheduleOp],
    ) -> Result<(), SagaError> {
        env.state_json =
            serde_json::to_value(state).map_err(|e| SagaError::Codec(e.to_string()))?;
        let bytes = env
            .encode_bytes()
            .map_err(|e| SagaError::Codec(e.to_string()))?;
        let addr = Self::saga_address(transfer_id);

        for attempt in 0..MAX_DRAIN_RETRIES {
            let actor = self.ensure_saga_owner(&addr).await?;
            // If an inbox entry is already waiting at the head (e.g. a delivered timeout schedule
            // or a previous crashed coordinator's uncommitted turn), consume it directly as the
            // turn that commits the new envelope instead of admitting behind it and wedging!
            let head = if let Some(h) = self.host.peek_head(&addr).await? {
                h
            } else {
                let receipt_key = format!(
                    "saga:{transfer_id}:{step_tag}:r{}:a{attempt}",
                    actor.revision
                );
                let _ = self
                    .host
                    .admit(&AdmitRequest {
                        address: addr.clone(),
                        receipt_key,
                        codec: String::from(SAGA_TURN_CODEC),
                        payload: Vec::new(),
                        policy: DeliveryPolicy::EffectivelyOnce,
                        source_id: None,
                        source_stream: None,
                        inbox_capacity: 64,
                    })
                    .await?;
                let Some(h) = self.host.peek_head(&addr).await? else {
                    continue;
                };
                h
            };

            match self
                .host
                .complete_turn_guarded(
                    TurnCommit {
                        address: addr.clone(),
                        expected_seq: head.seq,
                        expected_revision: actor.revision,
                        owner_id: actor.owner_id,
                        owner_epoch: actor.owner_epoch,
                        kind: TurnCommitKind::Commit {
                            schema_version: 1,
                            next_snapshot: bytes.clone(),
                            cached_reply: None,
                            operation_key: None,
                            facts: Vec::new(),
                            effects: Vec::new(),
                        },
                        receipt_ttl: Some(Duration::from_secs(3600)),
                    },
                    schedule_ops,
                    None,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(DurableError::StaleOwner | DurableError::SequenceMismatch)
                    if attempt + 1 < MAX_DRAIN_RETRIES =>
                {
                    sleep(Duration::from_millis(2 + (attempt as u64 % 6))).await;
                }
                Err(err) => return Err(err.into()),
            }
        }
        Err(SagaError::Durable(DurableError::SequenceMismatch))
    }

    async fn run_compensation(
        &self,
        transfer: &CrossShardTransfer,
        reason: String,
        timeout_sched_id: String,
        env: &mut DurableExecutionEnvelope,
        state: &mut TransferSagaState,
        ledger: &LedgerAccountClient<H>,
    ) -> Result<SagaOutcome, SagaError> {
        // Persist `SagaPhase::Compensating` BEFORE voiding the debit hold so a crash after
        // `VoidSide` can NEVER re-enter `ReserveCredit` and mint money!
        if state.phase != SagaPhase::Compensating {
            state.phase = SagaPhase::Compensating;
            state.failure_reason = Some(reason.clone());
            self.persist_envelope(&transfer.transfer_id, "compensating", env, state, &[])
                .await?;
        }

        if let Err(void_err) = ledger
            .apply(
                &transfer.from_account,
                &format!("tx:{}:void_debit", transfer.transfer_id),
                LedgerOp::VoidSide {
                    transfer_id: transfer.transfer_id.clone(),
                    is_debit: true,
                },
            )
            .await
        {
            state.phase = SagaPhase::CompensationFailed;
            state.failure_reason = Some(format!("{reason}; void failed: {void_err}"));
            env.status = ExecutionStatus::Failed(void_err.to_string());
            let _ = self
                .persist_envelope(
                    &transfer.transfer_id,
                    "compensation_failed",
                    env,
                    state,
                    &[],
                )
                .await;
            return Err(SagaError::CompensationFailed(void_err.to_string()));
        }

        let _ = env
            .journal
            .record_completed("compensate_debit", true, &true, self.clock.now_ms());
        state.phase = SagaPhase::Compensated;
        state.failure_reason = Some(reason.clone());
        env.status = ExecutionStatus::Completed;
        env.active_schedule_id = None;
        let cancel = ScheduleOp::Cancel {
            schedule_id: timeout_sched_id,
        };
        self.persist_envelope(&transfer.transfer_id, "compensated", env, state, &[cancel])
            .await?;
        Ok(SagaOutcome::Compensated { reason })
    }

    /// Handle a delivered [`SAGA_TIMEOUT_HANDLER`] timeout schedule for `transfer_id`.
    ///
    /// Drains the scheduled timeout entry cleanly and compensates any reserved debit hold if
    /// the saga has not already reached `BothReserved` or a terminal phase.
    pub async fn handle_timeout(
        &self,
        transfer_id: &str,
    ) -> Result<Option<SagaOutcome>, SagaError> {
        let addr = Self::saga_address(transfer_id);
        let Some(actor) = self.host.actor(&addr).await? else {
            return Ok(None);
        };
        if actor.snapshot.is_empty() {
            return Ok(None);
        }
        let mut env = DurableExecutionEnvelope::decode_bytes(&actor.snapshot)
            .map_err(|e| SagaError::Codec(e.to_string()))?;
        let mut state: TransferSagaState = serde_json::from_value(env.state_json.clone())
            .map_err(|e| SagaError::Codec(e.to_string()))?;
        let transfer = state.transfer.clone();
        let timeout_sched_id = format!("saga-timeout:{transfer_id}");
        let ledger =
            LedgerAccountClient::new(self.host.clone(), self.owner_id.clone(), self.owner_epoch);

        match state.phase {
            SagaPhase::Committed => Ok(Some(SagaOutcome::Committed)),
            SagaPhase::Compensated => Ok(Some(SagaOutcome::Compensated {
                reason: state
                    .failure_reason
                    .unwrap_or_else(|| String::from("timed out")),
            })),
            SagaPhase::Rejected => Ok(Some(SagaOutcome::Rejected {
                reason: state
                    .failure_reason
                    .unwrap_or_else(|| String::from("rejected")),
            })),
            SagaPhase::CompensationFailed => Err(SagaError::CompensationFailed(
                state
                    .failure_reason
                    .unwrap_or_else(|| String::from("compensation failed")),
            )),
            SagaPhase::BothReserved => {
                // Both holds are already reserved; finish committing instead of compensating.
                self.execute_or_resume(&transfer).await.map(Some)
            }
            SagaPhase::Started | SagaPhase::DebitReserved | SagaPhase::Compensating => {
                let reason = state
                    .failure_reason
                    .clone()
                    .unwrap_or_else(|| String::from("saga timed out"));
                let out = self
                    .run_compensation(
                        &transfer,
                        reason,
                        timeout_sched_id,
                        &mut env,
                        &mut state,
                        &ledger,
                    )
                    .await?;
                Ok(Some(out))
            }
        }
    }

    /// Execute a cross-shard two-phase transfer saga, or crash-recover and complete an
    /// interrupted saga cleanly on any cluster node.
    #[expect(
        clippy::too_many_lines,
        reason = "linear Two-Phase-Hold saga state machine (Reserve A -> Reserve B -> Confirm / Compensate)"
    )]
    pub async fn execute_or_resume(
        &self,
        transfer: &CrossShardTransfer,
    ) -> Result<SagaOutcome, SagaError> {
        let (mut env, mut state) = self.load_or_init_envelope(transfer).await?;
        let timeout_sched_id = format!("saga-timeout:{}", transfer.transfer_id);
        let ledger =
            LedgerAccountClient::new(self.host.clone(), self.owner_id.clone(), self.owner_epoch);

        match state.phase {
            SagaPhase::Committed => return Ok(SagaOutcome::Committed),
            SagaPhase::Compensated => {
                return Ok(SagaOutcome::Compensated {
                    reason: state
                        .failure_reason
                        .unwrap_or_else(|| String::from("compensated")),
                });
            }
            SagaPhase::Rejected => {
                return Ok(SagaOutcome::Rejected {
                    reason: state
                        .failure_reason
                        .unwrap_or_else(|| String::from("rejected")),
                });
            }
            SagaPhase::CompensationFailed => {
                return Err(SagaError::CompensationFailed(
                    state
                        .failure_reason
                        .unwrap_or_else(|| String::from("compensation failed")),
                ));
            }
            SagaPhase::Compensating => {
                let reason = state
                    .failure_reason
                    .clone()
                    .unwrap_or_else(|| String::from("compensated"));
                return self
                    .run_compensation(
                        transfer,
                        reason,
                        timeout_sched_id,
                        &mut env,
                        &mut state,
                        &ledger,
                    )
                    .await;
            }
            SagaPhase::Started | SagaPhase::DebitReserved | SagaPhase::BothReserved => {}
        }

        // If a timeout schedule fired into the saga inbox while in `DebitReserved` (before
        // `BothReserved`), honor the timeout by transitioning cleanly to compensation.
        if state.phase == SagaPhase::DebitReserved
            && let Some(head) = self
                .host
                .peek_head(&Self::saga_address(&transfer.transfer_id))
                .await?
            && head.codec == SCHEDULE_INBOX_CODEC
        {
            return self
                .run_compensation(
                    transfer,
                    String::from("saga timed out"),
                    timeout_sched_id,
                    &mut env,
                    &mut state,
                    &ledger,
                )
                .await;
        }

        let timeout_ms = u64::try_from(transfer.timeout.as_millis()).unwrap_or(30_000);
        let now_ms = self.clock.now_ms();

        // Step 1: Reserve debit hold on source account (shard A) + install recovery timeout timer.
        if !matches!(
            env.journal.get("reserve_debit").map(|r| &r.status),
            Some(StepStatus::Completed { .. })
        ) {
            let sched = ScheduleOp::Upsert(ScheduleSpec::one_shot(
                timeout_sched_id.clone(),
                Self::saga_address(&transfer.transfer_id),
                SAGA_TIMEOUT_HANDLER,
                transfer.transfer_id.as_bytes().to_vec(),
                now_ms.saturating_add(timeout_ms),
            ));
            env.active_schedule_id = Some(timeout_sched_id.clone());
            env.journal.record_pending("reserve_debit", true, now_ms);
            self.persist_envelope(&transfer.transfer_id, "start", &mut env, &state, &[sched])
                .await?;

            match ledger
                .apply(
                    &transfer.from_account,
                    &format!("tx:{}:reserve_debit", transfer.transfer_id),
                    LedgerOp::ReserveDebit {
                        transfer_id: transfer.transfer_id.clone(),
                        amount: transfer.amount,
                    },
                )
                .await
            {
                Ok(_) => {
                    let _ = env.journal.record_completed(
                        "reserve_debit",
                        true,
                        &true,
                        self.clock.now_ms(),
                    );
                    state.phase = SagaPhase::DebitReserved;
                    self.persist_envelope(
                        &transfer.transfer_id,
                        "debit_reserved",
                        &mut env,
                        &state,
                        &[],
                    )
                    .await?;
                }
                Err(SagaError::HoldRejected(reason)) => {
                    state.phase = SagaPhase::Rejected;
                    state.failure_reason = Some(reason.clone());
                    env.status = ExecutionStatus::Failed(reason.clone());
                    env.active_schedule_id = None;
                    let cancel = ScheduleOp::Cancel {
                        schedule_id: timeout_sched_id,
                    };
                    self.persist_envelope(
                        &transfer.transfer_id,
                        "rejected",
                        &mut env,
                        &state,
                        &[cancel],
                    )
                    .await?;
                    return Ok(SagaOutcome::Rejected { reason });
                }
                Err(other) => return Err(other),
            }
        }

        // Step 2: Reserve credit hold on destination account (shard B).
        if !matches!(
            env.journal.get("reserve_credit").map(|r| &r.status),
            Some(StepStatus::Completed { .. })
        ) {
            env.journal
                .record_pending("reserve_credit", true, self.clock.now_ms());
            match ledger
                .apply(
                    &transfer.to_account,
                    &format!("tx:{}:reserve_credit", transfer.transfer_id),
                    LedgerOp::ReserveCredit {
                        transfer_id: transfer.transfer_id.clone(),
                        amount: transfer.amount,
                    },
                )
                .await
            {
                Ok(_) => {
                    let _ = env.journal.record_completed(
                        "reserve_credit",
                        true,
                        &true,
                        self.clock.now_ms(),
                    );
                    state.phase = SagaPhase::BothReserved;
                    self.persist_envelope(
                        &transfer.transfer_id,
                        "both_reserved",
                        &mut env,
                        &state,
                        &[],
                    )
                    .await?;
                }
                Err(SagaError::HoldRejected(reason)) => {
                    return self
                        .run_compensation(
                            transfer,
                            reason,
                            timeout_sched_id,
                            &mut env,
                            &mut state,
                            &ledger,
                        )
                        .await;
                }
                Err(other) => return Err(other),
            }
        }

        // Step 3: Confirm both holds idempotently (persisting between legs) and cancel timer.
        if !matches!(
            env.journal.get("confirm_debit").map(|r| &r.status),
            Some(StepStatus::Completed { .. })
        ) {
            let _ = ledger
                .apply(
                    &transfer.from_account,
                    &format!("tx:{}:confirm_debit", transfer.transfer_id),
                    LedgerOp::ConfirmSide {
                        transfer_id: transfer.transfer_id.clone(),
                        is_debit: true,
                    },
                )
                .await?;
            let _ = env
                .journal
                .record_completed("confirm_debit", true, &true, self.clock.now_ms());
            self.persist_envelope(
                &transfer.transfer_id,
                "debit_confirmed",
                &mut env,
                &state,
                &[],
            )
            .await?;
        }
        if !matches!(
            env.journal.get("confirm_credit").map(|r| &r.status),
            Some(StepStatus::Completed { .. })
        ) {
            let _ = ledger
                .apply(
                    &transfer.to_account,
                    &format!("tx:{}:confirm_credit", transfer.transfer_id),
                    LedgerOp::ConfirmSide {
                        transfer_id: transfer.transfer_id.clone(),
                        is_debit: false,
                    },
                )
                .await?;
            let _ =
                env.journal
                    .record_completed("confirm_credit", true, &true, self.clock.now_ms());
        }

        state.phase = SagaPhase::Committed;
        env.status = ExecutionStatus::Completed;
        env.active_schedule_id = None;
        let cancel = ScheduleOp::Cancel {
            schedule_id: timeout_sched_id,
        };
        self.persist_envelope(
            &transfer.transfer_id,
            "committed",
            &mut env,
            &state,
            &[cancel],
        )
        .await?;
        Ok(SagaOutcome::Committed)
    }

    /// Inspect persisted [`TransferSagaState`], if initialized.
    pub async fn inspect(&self, transfer_id: &str) -> Result<Option<TransferSagaState>, SagaError> {
        let addr = Self::saga_address(transfer_id);
        let Some(actor) = self.host.actor(&addr).await? else {
            return Ok(None);
        };
        if actor.snapshot.is_empty() {
            return Ok(None);
        }
        let env = DurableExecutionEnvelope::decode_bytes(&actor.snapshot)
            .map_err(|e| SagaError::Codec(e.to_string()))?;
        let state: TransferSagaState =
            serde_json::from_value(env.state_json).map_err(|e| SagaError::Codec(e.to_string()))?;
        Ok(Some(state))
    }
}
