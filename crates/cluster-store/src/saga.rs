//! Cross-shard orchestrated Durable Saga coordinator using TigerBeetle-inspired
//! Two-Phase Holds (`Reserve -> Confirm / Compensate`) built over [`DurableHost`],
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
    ExecutionStatus, ScheduleOp, ScheduleSpec, StepStatus, TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Durable codec tag for ledger account turns.
pub const LEDGER_TURN_CODEC: &str = "relega.ledger.v1";
/// Durable codec tag for saga coordinator turns.
pub const SAGA_TURN_CODEC: &str = "relega.saga.v1";
/// Durable schedule handler name for saga timeout compensation.
pub const SAGA_TIMEOUT_HANDLER: &str = "relega.saga.timeout";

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
    /// Active holds keyed by `transfer_id` for idempotent confirm/void.
    pub holds: BTreeMap<String, PendingHold>,
}

impl LedgerAccountState {
    /// Available spendable balance (`posted_balance - pending_debits`).
    #[must_use]
    pub const fn available_balance(&self) -> u64 {
        self.posted_balance.saturating_sub(self.pending_debits)
    }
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
    /// Phase 1: reserve a debit hold (fails if frozen or insufficient available balance).
    ReserveDebit {
        /// Unique transfer ID.
        transfer_id: String,
        /// Positive amount.
        amount: u64,
    },
    /// Phase 1: reserve a credit hold (fails if frozen or exceeding `max_balance`).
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
    /// Phase 2 (compensate): release a reserved hold without changing `posted_balance` (idempotent).
    VoidHold {
        /// Unique transfer ID.
        transfer_id: String,
    },
}

/// Client executing fenced, idempotent [`LedgerOp`] turns on any [`DurableHost`].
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

    /// Execute one idempotent [`LedgerOp`] under `receipt_key` on `account_addr`.
    pub async fn apply(
        &self,
        account_addr: &str,
        receipt_key: &str,
        op: LedgerOp,
    ) -> Result<LedgerAccountState, SagaError> {
        let actor = match self.host.actor(account_addr).await? {
            Some(a) if a.owner_id == self.owner_id && a.owner_epoch == self.owner_epoch => a,
            Some(a) => {
                let next_ep = a.owner_epoch.max(self.owner_epoch) + 1;
                self.host
                    .claim_owner(account_addr, &self.owner_id, next_ep)
                    .await?
            }
            None => {
                self.host
                    .claim_owner(account_addr, &self.owner_id, self.owner_epoch)
                    .await?
            }
        };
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
                inbox_capacity: 64,
            })
            .await?;

        let seq = match admit {
            AdmitOutcome::Accepted { seq, .. } => seq,
            AdmitOutcome::Duplicate {
                seq,
                status,
                cached_outcome,
            } => match status {
                AckStatus::Committed { .. } | AckStatus::Delivered => {
                    return self.load(account_addr).await;
                }
                AckStatus::Rejected { .. } => {
                    let reason = cached_outcome
                        .and_then(|b| String::from_utf8(b).ok())
                        .unwrap_or_else(|| String::from("rejected"));
                    return Err(SagaError::HoldRejected(reason));
                }
                AckStatus::Accepted { .. } | AckStatus::Unknown => seq,
            },
        };

        let mut state: LedgerAccountState = if actor.snapshot.is_empty() {
            LedgerAccountState::default()
        } else {
            serde_json::from_slice(&actor.snapshot).map_err(|e| SagaError::Codec(e.to_string()))?
        };

        let apply_res = apply_ledger_transition(&mut state, op);
        match apply_res {
            Ok(()) => {
                let next_snap =
                    serde_json::to_vec(&state).map_err(|e| SagaError::Codec(e.to_string()))?;
                let _ = self
                    .host
                    .complete_turn(TurnCommit {
                        address: account_addr.to_owned(),
                        expected_seq: seq,
                        expected_revision: actor.revision,
                        owner_id: actor.owner_id,
                        owner_epoch: actor.owner_epoch,
                        kind: TurnCommitKind::Commit {
                            schema_version: 1,
                            next_snapshot: next_snap,
                            cached_reply: Some(b"ok".to_vec()),
                            operation_key: None,
                            facts: Vec::new(),
                            effects: Vec::new(),
                        },
                        receipt_ttl: Some(Duration::from_secs(3600)),
                    })
                    .await?;
                Ok(state)
            }
            Err(reason) => {
                let _ = self
                    .host
                    .complete_turn(TurnCommit {
                        address: account_addr.to_owned(),
                        expected_seq: seq,
                        expected_revision: actor.revision,
                        owner_id: actor.owner_id,
                        owner_epoch: actor.owner_epoch,
                        kind: TurnCommitKind::Reject {
                            cached_rejection: reason.as_bytes().to_vec(),
                        },
                        receipt_ttl: Some(Duration::from_secs(3600)),
                    })
                    .await?;
                Err(SagaError::HoldRejected(reason))
            }
        }
    }
}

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
            if state.holds.contains_key(&transfer_id) {
                return Ok(());
            }
            if state.frozen {
                return Err(String::from("source account is frozen"));
            }
            if amount == 0 || state.available_balance() < amount {
                return Err(String::from("insufficient available balance"));
            }
            state.pending_debits = state.pending_debits.saturating_add(amount);
            state.holds.insert(
                transfer_id.clone(),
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
            if state.holds.contains_key(&transfer_id) {
                return Ok(());
            }
            if state.frozen {
                return Err(String::from("destination account is frozen"));
            }
            let projected = state
                .posted_balance
                .saturating_add(state.pending_credits)
                .saturating_add(amount);
            if let Some(cap) = state.max_balance
                && projected > cap
            {
                return Err(format!("credit exceeds max_balance cap {cap}"));
            }
            state.pending_credits = state.pending_credits.saturating_add(amount);
            state.holds.insert(
                transfer_id.clone(),
                PendingHold {
                    transfer_id,
                    amount,
                    is_debit: false,
                },
            );
            Ok(())
        }
        LedgerOp::ConfirmHold { transfer_id } => {
            if let Some(hold) = state.holds.remove(&transfer_id) {
                if hold.is_debit {
                    state.pending_debits = state.pending_debits.saturating_sub(hold.amount);
                    state.posted_balance = state.posted_balance.saturating_sub(hold.amount);
                } else {
                    state.pending_credits = state.pending_credits.saturating_sub(hold.amount);
                    state.posted_balance = state.posted_balance.saturating_add(hold.amount);
                }
            }
            Ok(())
        }
        LedgerOp::VoidHold { transfer_id } => {
            if let Some(hold) = state.holds.remove(&transfer_id) {
                if hold.is_debit {
                    state.pending_debits = state.pending_debits.saturating_sub(hold.amount);
                } else {
                    state.pending_credits = state.pending_credits.saturating_sub(hold.amount);
                }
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
    /// Destination hold rejected or timed out; source debit hold compensated (voided).
    Compensated,
    /// Source debit hold itself was rejected before any hold was taken.
    Rejected,
}

/// Final outcome of executing or resuming a cross-shard [`CrossShardTransfer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SagaOutcome {
    /// Both accounts confirmed atomically via Two-Phase Holds.
    Committed,
    /// Source debit hold was cleanly voided after downstream rejection.
    Compensated {
        /// Rejection reason from destination account.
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
/// replays completed journaled steps without double-debiting or double-crediting and drives
/// an interrupted saga cleanly to `Committed` or `Compensated`.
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
        let addr = Self::saga_address(transfer_id);
        let actor = match self.host.actor(&addr).await? {
            Some(a) if a.owner_id == self.owner_id && a.owner_epoch == self.owner_epoch => a,
            Some(a) => {
                let next_ep = a.owner_epoch.max(self.owner_epoch) + 1;
                self.host
                    .claim_owner(&addr, &self.owner_id, next_ep)
                    .await?
            }
            None => {
                self.host
                    .claim_owner(&addr, &self.owner_id, self.owner_epoch)
                    .await?
            }
        };
        let receipt_key = format!("saga:{transfer_id}:{step_tag}:r{}", actor.revision);
        let admit = self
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
        let seq = match admit {
            AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
        };
        let bytes = env
            .encode_bytes()
            .map_err(|e| SagaError::Codec(e.to_string()))?;
        let _ = self
            .host
            .complete_turn_guarded(
                TurnCommit {
                    address: addr,
                    expected_seq: seq,
                    expected_revision: actor.revision,
                    owner_id: actor.owner_id,
                    owner_epoch: actor.owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: bytes,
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
            .await?;
        Ok(())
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
            SagaPhase::Started | SagaPhase::DebitReserved | SagaPhase::BothReserved => {}
        }

        let ledger =
            LedgerAccountClient::new(self.host.clone(), self.owner_id.clone(), self.owner_epoch);
        let timeout_sched_id = format!("saga-timeout:{}", transfer.transfer_id);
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
                    let _ = ledger
                        .apply(
                            &transfer.from_account,
                            &format!("tx:{}:void_debit", transfer.transfer_id),
                            LedgerOp::VoidHold {
                                transfer_id: transfer.transfer_id.clone(),
                            },
                        )
                        .await?;
                    let _ = env.journal.record_completed(
                        "compensate_debit",
                        true,
                        &true,
                        self.clock.now_ms(),
                    );
                    state.phase = SagaPhase::Compensated;
                    state.failure_reason = Some(reason.clone());
                    env.status = ExecutionStatus::Completed;
                    env.active_schedule_id = None;
                    let cancel = ScheduleOp::Cancel {
                        schedule_id: timeout_sched_id,
                    };
                    self.persist_envelope(
                        &transfer.transfer_id,
                        "compensated",
                        &mut env,
                        &state,
                        &[cancel],
                    )
                    .await?;
                    return Ok(SagaOutcome::Compensated { reason });
                }
                Err(other) => return Err(other),
            }
        }

        // Step 3: Confirm both holds idempotently and cancel timeout timer.
        if !matches!(
            env.journal.get("confirm_debit").map(|r| &r.status),
            Some(StepStatus::Completed { .. })
        ) {
            let _ = ledger
                .apply(
                    &transfer.from_account,
                    &format!("tx:{}:confirm_debit", transfer.transfer_id),
                    LedgerOp::ConfirmHold {
                        transfer_id: transfer.transfer_id.clone(),
                    },
                )
                .await?;
            let _ = env
                .journal
                .record_completed("confirm_debit", true, &true, self.clock.now_ms());
        }
        if !matches!(
            env.journal.get("confirm_credit").map(|r| &r.status),
            Some(StepStatus::Completed { .. })
        ) {
            let _ = ledger
                .apply(
                    &transfer.to_account,
                    &format!("tx:{}:confirm_credit", transfer.transfer_id),
                    LedgerOp::ConfirmHold {
                        transfer_id: transfer.transfer_id.clone(),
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
