//! Durable `MSG5` flow confirmation & timeout driver over [`relega_storage::DurableHost`] (`AC-D2.6`, `AC-D2.7`).
//!
//! Persists the waiting [`FlowInstance`] inside `durable_actors`, schedules its
//! wait timeout atomically via `ScheduleOp::Upsert`, and resolves the `confirm` vs
//! `timeout` race inside a single fenced Transaction 2 (`complete_turn_guarded`):
//! - Verifies exact `(instance_id, attempt_token)` before confirming or expiring.
//! - Commits the domain booking/profile under a unique `S3` `operation_key` and
//!   cancels the timeout schedule in the same atomic transaction as deleting the
//!   active flow and recording the outbound notification in the outbox.
//! - Retrying a winning `confirm` with the original `command_id` returns the cached
//!   [`DurableFlowDecision`] from `durable_receipts` without booking twice.
//! - A delayed timeout from an older attempt cannot cancel a newer wait.

use std::collections::BTreeSet;
use std::time::Duration;

use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_storage::{
    AdmitOutcome, AdmitRequest, Clock, DurableError, DurableHost, OutboxSpec, SCHEDULE_INBOX_CODEC,
    ScheduleOp, ScheduleSpec, ScheduledCommandEnvelope, SessionCodec, TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::instance::{FlowCodecError, FlowInstance, decode_instance, encode_instance};

/// Inbox codec tag for durable flow installation commands.
pub const FLOW_INSTALL_CODEC: &str = "relega.flow.install.v1";

/// Inbox codec tag for durable flow confirmation commands.
pub const FLOW_CONFIRM_CODEC: &str = "relega.flow.confirm.v1";

/// Registered `MSG5` handler name for durable flow wait-timeout occurrences.
pub const FLOW_TIMEOUT_HANDLER: &str = "relega.flow.timeout";

/// Schedule payload codec tag for durable flow timeout occurrences.
pub const FLOW_TIMEOUT_CODEC: &str = "relega.flow.timeout.v1";

/// Errors produced by [`DurableFlowDriver`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DurableFlowError {
    /// Underlying durable host error.
    #[error("durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Flow instance codec error.
    #[error("flow codec error: {0}")]
    Codec(#[from] FlowCodecError),
    /// Command or receipt payload serialization/deserialization error.
    #[error("durable flow payload error: {0}")]
    Payload(String),
}

/// Persisted actor state storing the active versioned flow envelope (or `None` once finished).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableFlowSnapshot {
    /// Encoded versioned [`FlowInstance`] bytes when a flow is active, `None` once deleted.
    pub active_flow: Option<Vec<u8>>,
    /// Active timeout schedule ID associated with `active_flow`.
    pub active_timeout_schedule_id: Option<String>,
}

impl DurableFlowSnapshot {
    /// Encode to JSON bytes for `durable_actors.snapshot`.
    pub fn encode(&self) -> Result<Vec<u8>, DurableFlowError> {
        serde_json::to_vec(self).map_err(|e| DurableFlowError::Payload(e.to_string()))
    }

    /// Decode from `durable_actors.snapshot` (empty bytes map to empty snapshot).
    pub fn decode(bytes: &[u8]) -> Result<Self, DurableFlowError> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_slice(bytes).map_err(|e| DurableFlowError::Payload(e.to_string()))
    }
}

/// Command admitted to confirm a waiting flow step under a unique `S3` `operation_key` (`AC-D2.6`, `AC-D2.7`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmCommand {
    /// Expected active flow instance ID.
    pub instance_id: String,
    /// Expected wait attempt token.
    pub attempt_token: String,
    /// Unique `S3` domain operation key written atomically before completion.
    pub operation_key: String,
    /// Serialized domain record (for example booking or profile payload).
    pub domain_payload: Vec<u8>,
    /// Outbox notification destination (for example `"telegram:sendMessage"`).
    pub notification_target: String,
    /// Serialized outbound notification payload.
    pub notification_payload: Vec<u8>,
    /// Whether the notification sink deduplicates by `DurableEffectId`.
    pub notification_idempotent: bool,
}

/// Scheduled timeout payload emitted into `MSG5` schedules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeoutPayload {
    /// Flow name owning this wait.
    pub flow_name: String,
    /// Expected active flow instance ID.
    pub instance_id: String,
    /// Expected wait attempt token.
    pub attempt_token: String,
}

/// Durable cached decision recorded in `durable_receipts` (`AC-D2.7`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DurableFlowDecision {
    /// Waiting flow instance was installed and its timeout schedule armed (including
    /// crash-recovery replay of `relega.flow.install.v1` in [`DurableFlowDriver::process_next`]).
    Installed {
        /// Installed flow instance ID.
        instance_id: String,
        /// Installed wait attempt token.
        attempt_token: String,
    },
    /// Confirmation matched `(instance_id, attempt_token)` before expiration, committed
    /// `operation_key`, deleted the active flow, cancelled its timer, and enqueued notification work.
    Confirmed {
        /// Confirmed flow instance ID.
        instance_id: String,
        /// Committed unique domain operation key.
        operation_key: String,
    },
    /// Active flow expired strictly past `ttl_ms` or `wait_timeout_at_ms` (`AC-D2.4`) and was deleted.
    TimedOut {
        /// Expired flow instance ID.
        instance_id: String,
        /// Expired wait attempt token.
        attempt_token: String,
    },
    /// Timeout delivery arrived before strict `>` expiration (e.g. exact deadline equality);
    /// active flow remains alive (`AC-D2.4`).
    NotYetExpired {
        /// Active flow instance ID.
        instance_id: String,
        /// Active wait attempt token.
        attempt_token: String,
    },
    /// Command or delayed timeout did not match the currently active `(instance_id, attempt_token)`.
    StaleAttempt {
        /// Instance ID requested by the command/timeout.
        expected_instance_id: String,
        /// Attempt token requested by the command/timeout.
        expected_attempt_token: String,
        /// Currently active instance ID, if any.
        actual_instance_id: Option<String>,
        /// Currently active attempt token, if any.
        actual_attempt_token: Option<String>,
    },
}

/// Result of admitting a `confirm` command by `command_id` (`AC-D2.7`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmAdmitOutcome {
    /// Newly admitted at `seq` and waiting for turn processing.
    Accepted {
        /// Assigned per-address inbox sequence number.
        seq: u64,
    },
    /// `command_id` was already committed earlier; returns the exact recorded outcome without re-booking.
    AlreadyCompleted {
        /// Original admission sequence.
        seq: u64,
        /// Recorded terminal outcome from `durable_receipts`.
        decision: DurableFlowDecision,
    },
    /// `command_id` is already admitted and pending execution.
    AlreadyPending {
        /// Original admission sequence.
        seq: u64,
    },
}

/// Deterministic `MSG5` driver resolving persistent flow confirmation vs timeout races
/// on top of any [`DurableHost`] (`MemoryDurableHost`, `SqliteDurableHost`, `PostgresDurableHost`).
#[derive(Clone, Debug)]
pub struct DurableFlowDriver<H, C> {
    host: H,
    clock: C,
    receipt_ttl: Option<Duration>,
    inbox_capacity: usize,
}

impl<H, C> DurableFlowDriver<H, C> {
    /// Wrap `host` and `clock` with safe defaults (`inbox_capacity = 64`, 24h receipt retention).
    pub const fn new(host: H, clock: C) -> Self {
        Self {
            host,
            clock,
            receipt_ttl: Some(Duration::from_hours(24)),
            inbox_capacity: 64,
        }
    }

    /// Override completed receipt retention TTL.
    #[must_use]
    pub const fn with_receipt_ttl(mut self, ttl: Option<Duration>) -> Self {
        self.receipt_ttl = ttl;
        self
    }

    /// Override per-address inbox capacity.
    #[must_use]
    pub const fn with_inbox_capacity(mut self, capacity: usize) -> Self {
        self.inbox_capacity = capacity;
        self
    }

    /// Borrow the underlying [`DurableHost`].
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Borrow the [`Clock`].
    pub const fn clock(&self) -> &C {
        &self.clock
    }
}

/// Earliest strict `>` expiration timestamp (`min(created_at + ttl, wait_timeout_at) + 1`)
/// matching Telega's dual-deadline rule (`AC-D2.4`).
fn earliest_expiry_due_ms<D>(instance: &FlowInstance<D>) -> Option<u64> {
    let ttl_bound = instance
        .ttl_ms
        .map(|ttl| instance.created_at_ms.saturating_add(ttl));
    let wait_bound = instance.wait_timeout_at_ms;
    let bound = match (ttl_bound, wait_bound) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    bound.map(|b| b.saturating_add(1))
}

impl<H: DurableHost, C: Clock> DurableFlowDriver<H, C> {
    /// Persist a waiting [`FlowInstance`] into `address` and atomically arm its `MSG5`
    /// timeout schedule at strict `>` expiration (`min(created_at + ttl, wait_timeout_at) + 1`).
    pub async fn install_waiting_flow<D, Codec>(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
        install_command_id: &str,
        instance: &FlowInstance<D>,
        codec: &Codec,
    ) -> Result<Option<String>, DurableFlowError>
    where
        Codec: SessionCodec<D>,
    {
        let actor = self
            .host
            .claim_owner(address, owner_id, owner_epoch)
            .await?;
        let prev_snapshot = DurableFlowSnapshot::decode(&actor.snapshot)?;
        let flow_bytes = encode_instance(instance, codec)?;
        let due_at_ms = earliest_expiry_due_ms(instance);
        let schedule_id = due_at_ms.map(|_| {
            format!(
                "flow_timeout:{}:{}",
                instance.instance_id, instance.attempt_token
            )
        });

        let admit = self
            .host
            .admit(&AdmitRequest {
                address: address.to_owned(),
                receipt_key: install_command_id.to_owned(),
                codec: String::from(FLOW_INSTALL_CODEC),
                payload: flow_bytes.clone(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: self.inbox_capacity.max(1),
            })
            .await?;

        let seq = match admit {
            AdmitOutcome::Duplicate {
                status: AckStatus::Committed { .. },
                ..
            } => return Ok(schedule_id),
            AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
        };

        let plan = self.plan_install(address, &prev_snapshot, flow_bytes, instance)?;
        let cached_reply = serde_json::to_vec(&plan.decision)
            .map_err(|e| DurableFlowError::Payload(e.to_string()))?;

        let _ = self
            .host
            .complete_turn_guarded(
                TurnCommit {
                    address: address.to_owned(),
                    expected_seq: seq,
                    expected_revision: actor.revision,
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: plan.next_snapshot.encode()?,
                        cached_reply: Some(cached_reply),
                        operation_key: None,
                        facts: Vec::new(),
                        effects: Vec::new(),
                    },
                    receipt_ttl: self.receipt_ttl,
                },
                &plan.schedule_ops,
                None,
            )
            .await?;

        Ok(schedule_id)
    }

    /// Admit a `confirm` command under its stable `command_id` (`receipt_key`) (`AC-D2.7`).
    ///
    /// Retrying the same `command_id` after completion immediately returns
    /// [`ConfirmAdmitOutcome::AlreadyCompleted`] with the original recorded outcome.
    pub async fn admit_confirm(
        &self,
        address: &str,
        command_id: &str,
        cmd: &ConfirmCommand,
    ) -> Result<ConfirmAdmitOutcome, DurableFlowError> {
        let payload =
            serde_json::to_vec(cmd).map_err(|e| DurableFlowError::Payload(e.to_string()))?;
        let outcome = self
            .host
            .admit(&AdmitRequest {
                address: address.to_owned(),
                receipt_key: command_id.to_owned(),
                codec: String::from(FLOW_CONFIRM_CODEC),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: self.inbox_capacity.max(1),
            })
            .await?;

        match outcome {
            AdmitOutcome::Accepted { seq, .. } => Ok(ConfirmAdmitOutcome::Accepted { seq }),
            AdmitOutcome::Duplicate {
                seq,
                status: AckStatus::Committed { .. },
                cached_outcome: Some(bytes),
            } => {
                let decision: DurableFlowDecision = serde_json::from_slice(&bytes)
                    .map_err(|e| DurableFlowError::Payload(e.to_string()))?;
                Ok(ConfirmAdmitOutcome::AlreadyCompleted { seq, decision })
            }
            AdmitOutcome::Duplicate { seq, .. } => Ok(ConfirmAdmitOutcome::AlreadyPending { seq }),
        }
    }

    /// Atomically admit all due `MSG5` flow timeout schedules into `durable_inbox`.
    pub async fn admit_due_timeouts(&self) -> Result<usize, DurableFlowError> {
        let mut handlers = BTreeSet::new();
        handlers.insert(String::from(FLOW_TIMEOUT_HANDLER));
        let report = self.host.admit_due_msg5(Some(&handlers)).await?;
        Ok(report.admitted.len())
    }

    /// Execute the head inbox command (`confirm` or `MSG5` `timeout`) for `address` in one
    /// atomic Transaction 2 (`AC-D2.6`, `AC-D2.7`).
    pub async fn process_next<D, Codec>(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
        codec: &Codec,
    ) -> Result<Option<DurableFlowDecision>, DurableFlowError>
    where
        Codec: SessionCodec<D>,
    {
        let Some(head) = self.host.peek_head(address).await? else {
            return Ok(None);
        };
        let actor = self
            .host
            .actor(address)
            .await?
            .ok_or(DurableError::NotFound)?;
        let snapshot = DurableFlowSnapshot::decode(&actor.snapshot)?;
        let active_instance = match &snapshot.active_flow {
            Some(bytes) => Some(decode_instance(bytes, codec)?),
            None => None,
        };

        let TransitionPlan {
            decision,
            next_snapshot,
            operation_key,
            effects,
            schedule_ops,
        } = if head.codec == FLOW_INSTALL_CODEC {
            let install_instance = decode_instance(&head.payload, codec)?;
            self.plan_install(address, &snapshot, head.payload, &install_instance)?
        } else if head.codec == FLOW_CONFIRM_CODEC {
            let cmd: ConfirmCommand = serde_json::from_slice(&head.payload)
                .map_err(|e| DurableFlowError::Payload(e.to_string()))?;
            self.decide_confirm(&snapshot, active_instance.as_ref(), cmd)
        } else if head.codec == SCHEDULE_INBOX_CODEC {
            let env = ScheduledCommandEnvelope::decode_bytes(&head.payload)
                .map_err(DurableError::Storage)?;
            let timeout_payload: TimeoutPayload = serde_json::from_slice(&env.payload)
                .map_err(|e| DurableFlowError::Payload(e.to_string()))?;
            self.decide_timeout(
                address,
                &snapshot,
                active_instance.as_ref(),
                timeout_payload,
            )?
        } else {
            return Err(DurableFlowError::Payload(format!(
                "unsupported durable flow inbox codec: {}",
                head.codec
            )));
        };

        let cached_reply =
            serde_json::to_vec(&decision).map_err(|e| DurableFlowError::Payload(e.to_string()))?;

        let _ = self
            .host
            .complete_turn_guarded(
                TurnCommit {
                    address: address.to_owned(),
                    expected_seq: head.seq,
                    expected_revision: actor.revision,
                    owner_id: owner_id.to_owned(),
                    owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: next_snapshot.encode()?,
                        cached_reply: Some(cached_reply),
                        operation_key,
                        facts: Vec::new(),
                        effects,
                    },
                    receipt_ttl: self.receipt_ttl,
                },
                &schedule_ops,
                None,
            )
            .await?;

        Ok(Some(decision))
    }

    /// Inspect the active persisted [`FlowInstance`] inside `address`, if any.
    pub async fn active_flow<D, Codec>(
        &self,
        address: &str,
        codec: &Codec,
    ) -> Result<Option<FlowInstance<D>>, DurableFlowError>
    where
        Codec: SessionCodec<D>,
    {
        let Some(actor) = self.host.actor(address).await? else {
            return Ok(None);
        };
        let snapshot = DurableFlowSnapshot::decode(&actor.snapshot)?;
        match snapshot.active_flow {
            Some(bytes) => Ok(Some(decode_instance(&bytes, codec)?)),
            None => Ok(None),
        }
    }

    fn build_timeout_schedule_op<D>(
        &self,
        address: &str,
        schedule_id: &str,
        instance: &FlowInstance<D>,
        due_ms: u64,
    ) -> Result<ScheduleOp, DurableFlowError> {
        let payload = serde_json::to_vec(&TimeoutPayload {
            flow_name: instance.flow_name.clone(),
            instance_id: instance.instance_id.clone(),
            attempt_token: instance.attempt_token.clone(),
        })
        .map_err(|e| DurableFlowError::Payload(e.to_string()))?;
        let mut spec = ScheduleSpec::one_shot(
            schedule_id.to_owned(),
            address.to_owned(),
            FLOW_TIMEOUT_HANDLER,
            payload,
            due_ms,
        )
        .with_inbox_capacity(self.inbox_capacity.max(1));
        spec.codec = String::from(FLOW_TIMEOUT_CODEC);
        Ok(ScheduleOp::Upsert(spec))
    }

    fn plan_install<D>(
        &self,
        address: &str,
        prev_snapshot: &DurableFlowSnapshot,
        flow_bytes: Vec<u8>,
        instance: &FlowInstance<D>,
    ) -> Result<TransitionPlan, DurableFlowError> {
        let due_at_ms = earliest_expiry_due_ms(instance);
        let schedule_id = due_at_ms.map(|_| {
            format!(
                "flow_timeout:{}:{}",
                instance.instance_id, instance.attempt_token
            )
        });
        let mut schedule_ops = Vec::new();
        if let Some(prev_sid) = &prev_snapshot.active_timeout_schedule_id
            && schedule_id.as_deref() != Some(prev_sid.as_str())
        {
            schedule_ops.push(ScheduleOp::Cancel {
                schedule_id: prev_sid.clone(),
            });
        }
        if let (Some(sid), Some(due_ms)) = (&schedule_id, due_at_ms) {
            schedule_ops.push(self.build_timeout_schedule_op(address, sid, instance, due_ms)?);
        }

        Ok(TransitionPlan {
            decision: DurableFlowDecision::Installed {
                instance_id: instance.instance_id.clone(),
                attempt_token: instance.attempt_token.clone(),
            },
            next_snapshot: DurableFlowSnapshot {
                active_flow: Some(flow_bytes),
                active_timeout_schedule_id: schedule_id,
            },
            operation_key: None,
            effects: Vec::new(),
            schedule_ops,
        })
    }

    fn decide_confirm<D>(
        &self,
        snapshot: &DurableFlowSnapshot,
        active: Option<&FlowInstance<D>>,
        cmd: ConfirmCommand,
    ) -> TransitionPlan {
        let Some(inst) = active else {
            return TransitionPlan::stale(snapshot, cmd.instance_id, cmd.attempt_token, None, None);
        };
        if inst.instance_id != cmd.instance_id || inst.attempt_token != cmd.attempt_token {
            return TransitionPlan::stale(
                snapshot,
                cmd.instance_id,
                cmd.attempt_token,
                Some(inst.instance_id.clone()),
                Some(inst.attempt_token.clone()),
            );
        }

        let mut schedule_ops = Vec::new();
        if let Some(sid) = &snapshot.active_timeout_schedule_id {
            schedule_ops.push(ScheduleOp::Cancel {
                schedule_id: sid.clone(),
            });
        }

        // Enforce strict `>` dual-deadline (`ttl_ms` OR `wait_timeout_at_ms`, `AC-D2.4`):
        // never confirm a logically expired flow!
        let now = self.clock.now_ms();
        if inst.is_expired(now) {
            return TransitionPlan {
                decision: DurableFlowDecision::TimedOut {
                    instance_id: inst.instance_id.clone(),
                    attempt_token: inst.attempt_token.clone(),
                },
                next_snapshot: DurableFlowSnapshot {
                    active_flow: None,
                    active_timeout_schedule_id: None,
                },
                operation_key: None,
                effects: Vec::new(),
                schedule_ops,
            };
        }

        // Winning confirm: commit unique S3 operation_key, delete active flow,
        // enqueue notification in outbox, and cancel timeout schedule atomically!
        TransitionPlan {
            decision: DurableFlowDecision::Confirmed {
                instance_id: cmd.instance_id,
                operation_key: cmd.operation_key.clone(),
            },
            next_snapshot: DurableFlowSnapshot {
                active_flow: None,
                active_timeout_schedule_id: None,
            },
            operation_key: Some((cmd.operation_key, cmd.domain_payload)),
            effects: vec![OutboxSpec {
                target: cmd.notification_target,
                payload: cmd.notification_payload,
                idempotent: cmd.notification_idempotent,
            }],
            schedule_ops,
        }
    }

    fn decide_timeout<D>(
        &self,
        address: &str,
        snapshot: &DurableFlowSnapshot,
        active: Option<&FlowInstance<D>>,
        payload: TimeoutPayload,
    ) -> Result<TransitionPlan, DurableFlowError> {
        let Some(inst) = active else {
            return Ok(TransitionPlan::stale(
                snapshot,
                payload.instance_id,
                payload.attempt_token,
                None,
                None,
            ));
        };
        if inst.instance_id != payload.instance_id || inst.attempt_token != payload.attempt_token {
            return Ok(TransitionPlan::stale(
                snapshot,
                payload.instance_id,
                payload.attempt_token,
                Some(inst.instance_id.clone()),
                Some(inst.attempt_token.clone()),
            ));
        }

        let now = self.clock.now_ms();
        if !inst.is_expired(now) {
            let mut next_snapshot = snapshot.clone();
            let mut schedule_ops = Vec::new();
            if let Some(due_ms) = earliest_expiry_due_ms(inst) {
                let sid = snapshot
                    .active_timeout_schedule_id
                    .clone()
                    .unwrap_or_else(|| {
                        format!("flow_timeout:{}:{}", inst.instance_id, inst.attempt_token)
                    });
                schedule_ops.push(self.build_timeout_schedule_op(address, &sid, inst, due_ms)?);
                next_snapshot.active_timeout_schedule_id = Some(sid);
            }
            return Ok(TransitionPlan {
                decision: DurableFlowDecision::NotYetExpired {
                    instance_id: payload.instance_id,
                    attempt_token: payload.attempt_token,
                },
                next_snapshot,
                operation_key: None,
                effects: Vec::new(),
                schedule_ops,
            });
        }

        let mut schedule_ops = Vec::new();
        if let Some(sid) = &snapshot.active_timeout_schedule_id {
            schedule_ops.push(ScheduleOp::Cancel {
                schedule_id: sid.clone(),
            });
        }
        Ok(TransitionPlan {
            decision: DurableFlowDecision::TimedOut {
                instance_id: payload.instance_id,
                attempt_token: payload.attempt_token,
            },
            next_snapshot: DurableFlowSnapshot {
                active_flow: None,
                active_timeout_schedule_id: None,
            },
            operation_key: None,
            effects: Vec::new(),
            schedule_ops,
        })
    }
}

struct TransitionPlan {
    decision: DurableFlowDecision,
    next_snapshot: DurableFlowSnapshot,
    operation_key: Option<(String, Vec<u8>)>,
    effects: Vec<OutboxSpec>,
    schedule_ops: Vec<ScheduleOp>,
}

impl TransitionPlan {
    fn stale(
        snapshot: &DurableFlowSnapshot,
        expected_instance_id: String,
        expected_attempt_token: String,
        actual_instance_id: Option<String>,
        actual_attempt_token: Option<String>,
    ) -> Self {
        Self {
            decision: DurableFlowDecision::StaleAttempt {
                expected_instance_id,
                expected_attempt_token,
                actual_instance_id,
                actual_attempt_token,
            },
            next_snapshot: snapshot.clone(),
            operation_key: None,
            effects: Vec::new(),
            schedule_ops: Vec::new(),
        }
    }
}
