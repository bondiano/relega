//! Durable step-driven workflow/saga primitives (`MSG5`: `AC-MSG5.3`, `AC-MSG5.4`).
//!
//! Workflows are pure, serializable state machines whose snapshots contain only
//! named steps, versioned data, deterministic pending command/correlation IDs,
//! persisted compensation outcomes, and explicit `Unknown` visibility for
//! unresolved external sends — never live sockets, closures, or futures.
//!
//! Because all waiting state lives in serialized bytes, a waiting workflow
//! releases its worker immediately and resumes identically after either a local
//! `SqliteDurableHost` process restart or a live `ClusterNode` `R6` handoff.

use std::collections::BTreeSet;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::kv::{BackendErrorKind, StorageError};
use crate::schedule::ScheduleOp;

/// High-level lifecycle status of a durable workflow instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkflowStatus {
    /// Actively advancing through steps.
    Running,
    /// Paused awaiting a correlated reply or timeout schedule; worker is released.
    Waiting,
    /// A later step failed; waiting for one or more idempotent compensation commands.
    Compensating,
    /// Reached terminal success.
    Completed,
    /// Rolled back via explicit separate idempotent compensation commands.
    Compensated,
    /// Ended in a non-compensated terminal failure or timeout.
    Failed,
}

/// Deterministic outbound command emitted by a workflow step to another independent owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCommand {
    /// Stable deduplication key preserved across restarts, retries, and `R6` handoffs.
    pub command_id: String,
    /// Target owner address (independent service/actor).
    pub target_owner: String,
    /// Logical action name understood by `target_owner`.
    pub action: String,
    /// Serialized command arguments.
    pub payload: Vec<u8>,
    /// Whether retrying with `command_id` is safe without reconciliation.
    pub idempotent: bool,
    /// Correlated reply key expected back from `target_owner`.
    pub correlation_id: String,
}

/// Persisted outcome of one explicit idempotent compensation command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompensationOutcome {
    /// Compensation command was emitted and awaits confirmation.
    Pending,
    /// Target owner confirmed compensation with optional receipt bytes.
    Succeeded(Vec<u8>),
    /// Compensation permanently failed and requires operator intervention.
    Failed(String),
}

/// Durable compensation record persisted inside [`WorkflowState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompensationRecord {
    /// Distinct idempotent command ID for this compensation (never reuses forward ID).
    pub compensation_id: String,
    /// Independent owner that executes the undo action.
    pub target_owner: String,
    /// Undo action name (for example `"release_table"`).
    pub action: String,
    /// Persisted outcome of the compensation.
    pub outcome: CompensationOutcome,
}

/// Visibility status of an external non-idempotent side effect (for example guest notification).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExternalSendStatus {
    /// Queued in outbox, not yet attempted.
    Pending,
    /// Receiver confirmed delivery.
    Delivered,
    /// Outcome could not be determined (transport dropped after send); visible for reconciliation.
    Unknown(String),
}

/// Durable record of an external send tracked inside [`WorkflowState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSendRecord {
    /// Stable effect identifier.
    pub effect_id: String,
    /// External sink or channel identifier.
    pub target: String,
    /// Current visibility status (`Pending`, `Delivered`, or `Unknown`).
    pub status: ExternalSendStatus,
}

/// Serializable workflow snapshot persisted inside `durable_actors` or cluster snapshots.
///
/// Holds **zero** live handles, timers, sockets, or closures so waiting workflows
/// release their worker and resume cleanly in a fresh process or on a handoff target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowState<D> {
    /// Stable workflow identifier (matches the owner address).
    pub workflow_id: String,
    /// Application schema version of `data`.
    pub schema_version: u32,
    /// Current named step (for example `"awaiting_table_hold"`, `"awaiting_deposit"`).
    pub step: String,
    /// High-level lifecycle status.
    pub status: WorkflowStatus,
    /// Typed domain state for this workflow.
    pub data: D,
    /// Currently expected outbound commands awaiting correlated replies.
    pub outstanding_commands: Vec<PendingCommand>,
    /// Active timeout schedule ID cancelled automatically when the awaited reply arrives.
    pub active_timeout_schedule: Option<String>,
    /// Deduplication set of already-processed confirmation / reply keys.
    pub processed_keys: BTreeSet<String>,
    /// Persisted compensation history with outcomes.
    pub compensations: Vec<CompensationRecord>,
    /// Persisted visibility of external sends, including `Unknown`.
    pub external_sends: Vec<ExternalSendRecord>,
    /// Terminal outcome description once completed, compensated, or failed.
    pub terminal_result: Option<String>,
}

impl<D> WorkflowState<D> {
    /// Create a fresh workflow snapshot at `initial_step`.
    pub fn new(
        workflow_id: impl Into<String>,
        schema_version: u32,
        initial_step: impl Into<String>,
        data: D,
    ) -> Self {
        Self {
            workflow_id: workflow_id.into(),
            schema_version,
            step: initial_step.into(),
            status: WorkflowStatus::Running,
            data,
            outstanding_commands: Vec::new(),
            active_timeout_schedule: None,
            processed_keys: BTreeSet::new(),
            compensations: Vec::new(),
            external_sends: Vec::new(),
            terminal_result: None,
        }
    }

    /// Whether the workflow is waiting or terminal so the runtime should release its worker.
    pub const fn should_release_worker(&self) -> bool {
        matches!(
            self.status,
            WorkflowStatus::Waiting
                | WorkflowStatus::Compensating
                | WorkflowStatus::Completed
                | WorkflowStatus::Compensated
                | WorkflowStatus::Failed
        )
    }

    /// Pending outbound command IDs in deterministic emission order.
    pub fn pending_command_ids(&self) -> Vec<&str> {
        self.outstanding_commands
            .iter()
            .map(|c| c.command_id.as_str())
            .collect()
    }

    /// Whether any external send remains unresolved (`Unknown`).
    pub fn has_unresolved_external_send(&self) -> bool {
        self.external_sends
            .iter()
            .any(|s| matches!(s.status, ExternalSendStatus::Unknown(_)))
    }
}

impl<D: Serialize + DeserializeOwned> WorkflowState<D> {
    /// Encode into deterministic JSON bytes for `durable_actors` or cluster snapshot storage.
    pub fn encode_bytes(&self) -> Result<Vec<u8>, StorageError> {
        serde_json::to_vec(self)
            .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))
    }

    /// Decode from persisted snapshot bytes.
    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, StorageError> {
        serde_json::from_slice(bytes)
            .map_err(|e| StorageError::backend(BackendErrorKind::Corruption, e.to_string()))
    }
}

/// Pure deterministic output of one workflow transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowDecision<D> {
    /// Next persisted workflow state snapshot.
    pub next_state: WorkflowState<D>,
    /// New outbound commands to record atomically in outbox / replica intents.
    pub emit_commands: Vec<PendingCommand>,
    /// Timer upserts or cancellations to apply atomically in `Tx2`.
    pub schedule_ops: Vec<ScheduleOp>,
    /// `true` when the runtime should release the worker after persisting `next_state`.
    pub release_worker: bool,
}

/// Pure, replay-safe workflow transition contract executable identically on
/// `SqliteDurableHost` and `ClusterNode` (`AC-MSG5.3`, `AC-MSG5.4`).
pub trait WorkflowMachine {
    /// Persisted domain data stored inside [`WorkflowState`].
    type Data: Clone + Serialize + DeserializeOwned;
    /// Admitted input command, correlated reply, or due timeout occurrence.
    type Input: Clone + Serialize + DeserializeOwned;

    /// Compute the deterministic next state, emitted commands, and schedule mutations.
    fn step(
        state: &WorkflowState<Self::Data>,
        input: &Self::Input,
        now_ms: u64,
    ) -> WorkflowDecision<Self::Data>;
}
