//! Durable execution primitives shared by imperative durable flows (`durable_flow!` /
//! `#[durable_dialog]`) and durable AI agent loops (`relega-agent`).
//!
//! Provides:
//! - [`StepJournal`]: deterministic per-step memoization with fail-closed `Unknown`
//!   protection for non-idempotent side effects interrupted mid-flight.
//! - [`AwakeableRegistry`]: durable promise/callback correlation (`AwakeableId`) that
//!   suspends workers across restarts and resolves/rejects atomically with schedule timeouts.
//! - [`DurableExecutionEnvelope`]: versioned snapshot envelope carrying serialized state,
//!   step journal, awakeables, and active sleep/timeout schedule IDs without live futures.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::durable::DurableEffectId;

/// Inbox codec tag for durable execution start commands.
pub const EXEC_START_CODEC: &str = "relega.exec.start.v1";
/// Inbox codec tag for durable execution user input commands.
pub const EXEC_INPUT_CODEC: &str = "relega.exec.input.v1";
/// Inbox codec tag for durable awakeable resolution/rejection commands.
pub const EXEC_AWAKEABLE_CODEC: &str = "relega.exec.awakeable.v1";
/// Inbox codec tag for operator step reconciliation commands.
pub const EXEC_RECONCILE_CODEC: &str = "relega.exec.reconcile.v1";
/// Durable schedule handler name for `sleep!` wakeups.
pub const EXEC_SLEEP_HANDLER: &str = "relega.exec.sleep";
/// Durable schedule handler name for `awakeable!` / wait timeouts.
pub const EXEC_TIMEOUT_HANDLER: &str = "relega.exec.timeout";

/// Errors produced by durable execution journaling, awakeables, or schema migration.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutionError {
    /// Serialization or deserialization of a step output, awakeable payload, or state failed.
    #[error("durable execution codec error: {0}")]
    Codec(String),
    /// Requested step record does not exist in the journal.
    #[error("durable step `{0}` not found")]
    StepNotFound(String),
    /// Execution is halted because a non-idempotent step has an unresolved `Unknown` outcome.
    #[error("durable execution blocked by unknown step `{step_id}`: {reason}")]
    BlockedByUnknown {
        /// Deterministic step identifier requiring operator reconciliation.
        step_id: String,
        /// Safe diagnostic explanation.
        reason: String,
    },
    /// Attempted to register a duplicate awakeable identifier.
    #[error("duplicate awakeable `{0}`")]
    DuplicateAwakeable(String),
    /// Referenced awakeable does not exist in the registry.
    #[error("awakeable `{0}` not found")]
    AwakeableNotFound(String),
    /// Awakeable was rejected or timed out before yielding a value.
    #[error("awakeable `{id}` rejected (timed_out={timed_out}): {reason}")]
    AwakeableRejected {
        /// Awakeable identifier.
        id: String,
        /// Safe rejection explanation.
        reason: String,
        /// Whether the rejection was triggered by a durable timeout schedule.
        timed_out: bool,
    },
    /// Stored snapshot schema version is newer or unsupported by the active migrator.
    #[error("unsupported execution schema version {found} (expected {expected})")]
    UnsupportedVersion {
        /// Schema version found in durable storage.
        found: u32,
        /// Current schema version compiled into the binary.
        expected: u32,
    },
    /// Explicit state migration failed without mutating persisted bytes.
    #[error("execution schema migration from v{from} to v{to} failed: {reason}")]
    MigrationFailed {
        /// Persisted version.
        from: u32,
        /// Target compiled version.
        to: u32,
        /// Failure diagnostic.
        reason: String,
    },
}

/// Lifecycle state of one journaled durable step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepStatus {
    /// Persisted before invoking the step body; an interrupted non-idempotent `Pending`
    /// step transitions fail-closed to `Unknown` on crash recovery.
    Pending,
    /// Completed with deterministic serialized output cached for subsequent turns.
    Completed {
        /// JSON-encoded step return value.
        output: Vec<u8>,
        /// Completion timestamp in epoch milliseconds.
        completed_at_ms: u64,
    },
    /// Ambiguous outcome for a non-idempotent step; blocks further execution until reconciled.
    Unknown {
        /// Safe diagnostic explanation.
        reason: String,
        /// Timestamp when ambiguity was recorded.
        recorded_at_ms: u64,
        /// Optional correlated outbox effect ID.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effect_id: Option<DurableEffectId>,
    },
    /// Step failed with a known error.
    Failed {
        /// Safe diagnostic message.
        reason: String,
        /// Total attempts performed.
        attempts: u32,
        /// Whether automatic retry is permitted.
        retryable: bool,
    },
}

/// One deterministic step entry recorded in [`StepJournal`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRecord {
    /// Deterministic step identifier unique within an execution run.
    pub step_id: String,
    /// True if retrying the step after an uncertain failure is safe without reconciliation.
    pub idempotent: bool,
    /// Current step lifecycle state.
    pub status: StepStatus,
    /// Timestamp when this step was first registered.
    pub created_at_ms: u64,
    /// Number of execution attempts recorded.
    pub attempts: u32,
}

/// Operator reconciliation action for an `Unknown` durable step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepReconcileAction {
    /// Operator confirmed the external effect succeeded with serialized `output` JSON bytes.
    ConfirmCompleted(Vec<u8>),
    /// Operator verified the external effect did not execute; reset to `Pending` to retry.
    RequeuePending,
    /// Mark the step permanently failed so the caller can branch or abort cleanly.
    MarkFailed(String),
}

/// Durable step-memoization journal persisted inside [`DurableExecutionEnvelope`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepJournal {
    entries: BTreeMap<String, StepRecord>,
}

impl StepJournal {
    /// Create an empty step journal.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Number of recorded steps.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True if no steps have been recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inspect all journal records in deterministic key order.
    #[must_use]
    pub const fn entries(&self) -> &BTreeMap<String, StepRecord> {
        &self.entries
    }

    /// Clone a filtered copy of this journal keeping only step IDs contained in `keep_ids`
    /// (used for immutable Time-Travel Fork/Replay of durable agent runs).
    #[must_use]
    pub fn clone_filtered(&self, keep_ids: &BTreeSet<String>) -> Self {
        let entries = self
            .entries
            .iter()
            .filter(|(k, _)| keep_ids.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Self { entries }
    }

    /// Look up a single step record by identifier.
    #[must_use]
    pub fn get(&self, step_id: &str) -> Option<&StepRecord> {
        self.entries.get(step_id)
    }

    /// Return the first step currently blocked in [`StepStatus::Unknown`], if any.
    #[must_use]
    pub fn first_unknown(&self) -> Option<&StepRecord> {
        self.entries
            .values()
            .find(|rec| matches!(rec.status, StepStatus::Unknown { .. }))
    }

    /// Return the decoded cached output if `step_id` is already [`StepStatus::Completed`].
    ///
    /// Returns [`ExecutionError::BlockedByUnknown`] if `step_id` is currently `Unknown`.
    pub fn get_completed<T: DeserializeOwned>(
        &self,
        step_id: &str,
    ) -> Result<Option<T>, ExecutionError> {
        let Some(rec) = self.entries.get(step_id) else {
            return Ok(None);
        };
        match &rec.status {
            StepStatus::Completed { output, .. } => {
                let decoded = serde_json::from_slice(output)
                    .map_err(|e| ExecutionError::Codec(format!("step `{step_id}` decode: {e}")))?;
                Ok(Some(decoded))
            }
            StepStatus::Unknown { reason, .. } => Err(ExecutionError::BlockedByUnknown {
                step_id: step_id.to_owned(),
                reason: reason.clone(),
            }),
            StepStatus::Pending | StepStatus::Failed { .. } => Ok(None),
        }
    }

    /// Register or advance `step_id` as [`StepStatus::Pending`] before executing side effects.
    pub fn record_pending(&mut self, step_id: impl Into<String>, idempotent: bool, now_ms: u64) {
        let key = step_id.into();
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| StepRecord {
                step_id: key,
                idempotent,
                status: StepStatus::Pending,
                created_at_ms: now_ms,
                attempts: 0,
            });
        entry.idempotent = idempotent;
        entry.status = StepStatus::Pending;
        entry.attempts = entry.attempts.saturating_add(1);
    }

    /// Record deterministic completion output for `step_id`.
    pub fn record_completed<T: Serialize>(
        &mut self,
        step_id: impl Into<String>,
        idempotent: bool,
        value: &T,
        now_ms: u64,
    ) -> Result<(), ExecutionError> {
        let key = step_id.into();
        let output = serde_json::to_vec(value)
            .map_err(|e| ExecutionError::Codec(format!("step `{key}` encode: {e}")))?;
        self.record_completed_raw(key, idempotent, output, now_ms);
        Ok(())
    }

    /// Record pre-serialized JSON completion bytes for `step_id`.
    pub fn record_completed_raw(
        &mut self,
        step_id: impl Into<String>,
        idempotent: bool,
        output: Vec<u8>,
        now_ms: u64,
    ) {
        let key = step_id.into();
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| StepRecord {
                step_id: key,
                idempotent,
                status: StepStatus::Pending,
                created_at_ms: now_ms,
                attempts: 1,
            });
        entry.idempotent = idempotent;
        entry.status = StepStatus::Completed {
            output,
            completed_at_ms: now_ms,
        };
    }

    /// Transition a non-idempotent step into fail-closed [`StepStatus::Unknown`].
    pub fn record_unknown(
        &mut self,
        step_id: impl Into<String>,
        reason: impl Into<String>,
        effect_id: Option<DurableEffectId>,
        now_ms: u64,
    ) {
        let key = step_id.into();
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| StepRecord {
                step_id: key,
                idempotent: false,
                status: StepStatus::Pending,
                created_at_ms: now_ms,
                attempts: 1,
            });
        entry.idempotent = false;
        entry.status = StepStatus::Unknown {
            reason: reason.into(),
            recorded_at_ms: now_ms,
            effect_id,
        };
    }

    /// Record a known failure on `step_id`.
    pub fn record_failed(
        &mut self,
        step_id: impl Into<String>,
        idempotent: bool,
        reason: impl Into<String>,
        retryable: bool,
        now_ms: u64,
    ) {
        let key = step_id.into();
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| StepRecord {
                step_id: key,
                idempotent,
                status: StepStatus::Pending,
                created_at_ms: now_ms,
                attempts: 1,
            });
        let attempts = entry.attempts.max(1);
        entry.status = StepStatus::Failed {
            reason: reason.into(),
            attempts,
            retryable,
        };
    }

    /// Crash-recovery barrier: promote any interrupted non-idempotent [`StepStatus::Pending`]
    /// step to [`StepStatus::Unknown`] so recovery never silently re-runs a side effect
    /// whose outcome is unknown. Returns all promoted step IDs.
    pub fn fail_closed_interrupted_non_idempotent(&mut self, now_ms: u64) -> Vec<String> {
        let mut promoted = Vec::new();
        for rec in self.entries.values_mut() {
            if !rec.idempotent && matches!(rec.status, StepStatus::Pending) {
                rec.status = StepStatus::Unknown {
                    reason: String::from("process crashed while non-idempotent step was in flight"),
                    recorded_at_ms: now_ms,
                    effect_id: None,
                };
                promoted.push(rec.step_id.clone());
            }
        }
        promoted
    }

    /// Reconcile a [`StepStatus::Unknown`] entry under explicit operator action.
    pub fn reconcile_step(
        &mut self,
        step_id: &str,
        action: StepReconcileAction,
        now_ms: u64,
    ) -> Result<&StepRecord, ExecutionError> {
        let Some(rec) = self.entries.get_mut(step_id) else {
            return Err(ExecutionError::StepNotFound(step_id.to_owned()));
        };
        match action {
            StepReconcileAction::ConfirmCompleted(output) => {
                rec.status = StepStatus::Completed {
                    output,
                    completed_at_ms: now_ms,
                };
            }
            StepReconcileAction::RequeuePending => {
                rec.status = StepStatus::Pending;
            }
            StepReconcileAction::MarkFailed(reason) => {
                rec.status = StepStatus::Failed {
                    reason,
                    attempts: rec.attempts,
                    retryable: false,
                };
            }
        }
        Ok(rec)
    }
}

/// Globally stable durable awakeable token correlating external callbacks, HITL
/// approvals, or MCP prompts back to a suspended execution.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AwakeableId(String);

impl AwakeableId {
    /// Construct an [`AwakeableId`] from a validated string identifier.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Build a deterministic awakeable identifier scoped to `(address, execution_id, seq)`.
    #[must_use]
    pub fn for_execution(address: &str, execution_id: &str, seq: u64) -> Self {
        Self(format!("awk:{address}:{execution_id}:{seq}"))
    }

    /// Borrow the underlying string token.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AwakeableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for AwakeableId {
    type Err = ExecutionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.trim().is_empty() {
            return Err(ExecutionError::Codec(String::from(
                "awakeable ID cannot be empty",
            )));
        }
        Ok(Self(s.to_owned()))
    }
}

/// Lifecycle status of a durable awakeable promise.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AwakeableStatus {
    /// Suspended awaiting an external resolution, rejection, or durable schedule timeout.
    Waiting {
        /// Creation timestamp in epoch milliseconds.
        created_at_ms: u64,
        /// Optional deadline timestamp in epoch milliseconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_at_ms: Option<u64>,
        /// Optional correlated durable schedule ID for timeout enforcement.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule_id: Option<String>,
        /// Human/domain tag (e.g. `"hitl_approval"`, `"payment_webhook"`).
        tag: String,
    },
    /// Resolved once with serialized JSON payload bytes.
    Resolved {
        /// Serialized JSON resolution value.
        payload: Vec<u8>,
        /// Resolution timestamp in epoch milliseconds.
        resolved_at_ms: u64,
        /// Optional identity of the resolver (e.g. approving admin user ID).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved_by: Option<String>,
    },
    /// Rejected explicitly or timed out by a durable schedule.
    Rejected {
        /// Safe diagnostic explanation.
        reason: String,
        /// Rejection timestamp in epoch milliseconds.
        rejected_at_ms: u64,
        /// True when triggered by a durable timeout schedule.
        timed_out: bool,
    },
}

/// One durable awakeable record persisted in [`AwakeableRegistry`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwakeableRecord {
    /// Unique awakeable token.
    pub id: AwakeableId,
    /// Current promise status.
    pub status: AwakeableStatus,
}

/// Durable awakeable promise registry persisted inside [`DurableExecutionEnvelope`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwakeableRegistry {
    records: BTreeMap<String, AwakeableRecord>,
}

impl AwakeableRegistry {
    /// Create an empty awakeable registry.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            records: BTreeMap::new(),
        }
    }

    /// Inspect all awakeable records.
    #[must_use]
    pub const fn all(&self) -> &BTreeMap<String, AwakeableRecord> {
        &self.records
    }

    /// Look up one awakeable by ID.
    #[must_use]
    pub fn get(&self, id: &AwakeableId) -> Option<&AwakeableRecord> {
        self.records.get(id.as_str())
    }

    /// Return all awakeables currently in [`AwakeableStatus::Waiting`].
    #[must_use]
    pub fn waiting(&self) -> Vec<&AwakeableRecord> {
        self.records
            .values()
            .filter(|rec| matches!(rec.status, AwakeableStatus::Waiting { .. }))
            .collect()
    }

    /// Register a newly armed durable awakeable.
    pub fn register(
        &mut self,
        id: AwakeableId,
        tag: impl Into<String>,
        now_ms: u64,
        timeout_at_ms: Option<u64>,
        schedule_id: Option<String>,
    ) -> Result<(), ExecutionError> {
        if self.records.contains_key(id.as_str()) {
            return Err(ExecutionError::DuplicateAwakeable(id.0));
        }
        let key = id.0.clone();
        self.records.insert(
            key,
            AwakeableRecord {
                id,
                status: AwakeableStatus::Waiting {
                    created_at_ms: now_ms,
                    timeout_at_ms,
                    schedule_id,
                    tag: tag.into(),
                },
            },
        );
        Ok(())
    }

    /// Resolve a `Waiting` awakeable once. Returns `Ok(true)` if transitioned, `Ok(false)` if
    /// already resolved or rejected (idempotent duplicate / stale callback protection).
    pub fn resolve(
        &mut self,
        id: &AwakeableId,
        payload: Vec<u8>,
        resolved_by: Option<String>,
        now_ms: u64,
    ) -> Result<bool, ExecutionError> {
        let Some(rec) = self.records.get_mut(id.as_str()) else {
            return Err(ExecutionError::AwakeableNotFound(id.0.clone()));
        };
        if !matches!(rec.status, AwakeableStatus::Waiting { .. }) {
            return Ok(false);
        }
        rec.status = AwakeableStatus::Resolved {
            payload,
            resolved_at_ms: now_ms,
            resolved_by,
        };
        Ok(true)
    }

    /// Reject a `Waiting` awakeable once. Returns `Ok(true)` if transitioned, `Ok(false)` if
    /// already settled (prevents a late timeout from overwriting a winning resolution).
    pub fn reject(
        &mut self,
        id: &AwakeableId,
        reason: impl Into<String>,
        timed_out: bool,
        now_ms: u64,
    ) -> Result<bool, ExecutionError> {
        let Some(rec) = self.records.get_mut(id.as_str()) else {
            return Err(ExecutionError::AwakeableNotFound(id.0.clone()));
        };
        if !matches!(rec.status, AwakeableStatus::Waiting { .. }) {
            return Ok(false);
        }
        rec.status = AwakeableStatus::Rejected {
            reason: reason.into(),
            rejected_at_ms: now_ms,
            timed_out,
        };
        Ok(true)
    }

    /// Decode a settled awakeable result if resolved; returns `Ok(None)` while still `Waiting`,
    /// or `Err(ExecutionError::AwakeableRejected)` if rejected/timed out.
    pub fn check_typed<T: DeserializeOwned>(
        &self,
        id: &AwakeableId,
    ) -> Result<Option<T>, ExecutionError> {
        let Some(rec) = self.records.get(id.as_str()) else {
            return Err(ExecutionError::AwakeableNotFound(id.0.clone()));
        };
        match &rec.status {
            AwakeableStatus::Waiting { .. } => Ok(None),
            AwakeableStatus::Resolved { payload, .. } => {
                let value = serde_json::from_slice(payload).map_err(|e| {
                    ExecutionError::Codec(format!("awakeable `{}` decode: {e}", id.0))
                })?;
                Ok(Some(value))
            }
            AwakeableStatus::Rejected {
                reason, timed_out, ..
            } => Err(ExecutionError::AwakeableRejected {
                id: id.0.clone(),
                reason: reason.clone(),
                timed_out: *timed_out,
            }),
        }
    }

    /// Return the schedule ID attached to a `Waiting` awakeable, if any (for atomic cancel).
    #[must_use]
    pub fn waiting_schedule_id(&self, id: &AwakeableId) -> Option<&str> {
        match &self.records.get(id.as_str())?.status {
            AwakeableStatus::Waiting { schedule_id, .. } => schedule_id.as_deref(),
            AwakeableStatus::Resolved { .. } | AwakeableStatus::Rejected { .. } => None,
        }
    }
}

/// High-level suspension/lifecycle status of a durable execution instance.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionStatus {
    /// Actively advancing through state-machine transitions.
    #[default]
    Running,
    /// Suspended awaiting free-text user input (`wait_text!`).
    WaitingText {
        /// Optional prompt displayed to the user.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    /// Suspended awaiting an interactive button/action choice (`wait_action!`).
    WaitingAction {
        /// Optional prompt displayed to the user.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// Allowed action wire IDs accepted by this suspension point.
        #[serde(default)]
        allowed_actions: Vec<String>,
    },
    /// Suspended awaiting an external durable awakeable (`awakeable!`, HITL, webhook).
    WaitingAwakeable {
        /// Expected awakeable token.
        id: AwakeableId,
        /// Human/domain tag.
        tag: String,
    },
    /// Suspended until a durable sleep schedule fires (`sleep!`).
    Sleeping {
        /// Target wakeup timestamp in epoch milliseconds.
        until_ms: u64,
        /// Durable schedule ID armed in `DurableHost`.
        schedule_id: String,
    },
    /// Halted fail-closed behind an unresolved non-idempotent `Unknown` step.
    BlockedByUnknown {
        /// Step identifier requiring operator reconciliation.
        step_id: String,
        /// Diagnostic reason.
        reason: String,
    },
    /// Reached terminal success.
    Completed,
    /// Cancelled cleanly.
    Cancelled,
    /// Ended in a terminal application error.
    Failed(String),
}

/// Versioned persisted snapshot envelope for one durable execution instance.
///
/// Stores the compiled state machine as raw JSON (`state_json`) alongside `schema_version`,
/// [`StepJournal`], [`AwakeableRegistry`], and active durable schedule references so
/// version upgrades can inspect and migrate older records without losing data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableExecutionEnvelope {
    /// Unique execution instance ID.
    pub execution_id: String,
    /// Compiled flow or agent name.
    pub flow_name: String,
    /// Compiled schema version (`version = N`).
    pub schema_version: u32,
    /// Serialized state machine snapshot (plain JSON, zero closures/futures).
    pub state_json: Value,
    /// Durable step-memoization journal.
    #[serde(default)]
    pub journal: StepJournal,
    /// Durable awakeable promise registry.
    #[serde(default)]
    pub awakeables: AwakeableRegistry,
    /// Active timeout or sleep schedule ID armed in `DurableHost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_schedule_id: Option<String>,
    /// Current suspension or terminal lifecycle status.
    #[serde(default)]
    pub status: ExecutionStatus,
    /// Monotonic sequence counter for generating deterministic step and awakeable IDs.
    #[serde(default)]
    pub next_seq: u64,
    /// Optional serialized terminal output once `status == ExecutionStatus::Completed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_json: Option<Value>,
}

impl DurableExecutionEnvelope {
    /// Construct a fresh envelope for a newly started execution.
    pub fn new<S: Serialize>(
        execution_id: impl Into<String>,
        flow_name: impl Into<String>,
        schema_version: u32,
        initial_state: &S,
    ) -> Result<Self, ExecutionError> {
        let state_json = serde_json::to_value(initial_state)
            .map_err(|e| ExecutionError::Codec(format!("state encode: {e}")))?;
        Ok(Self {
            execution_id: execution_id.into(),
            flow_name: flow_name.into(),
            schema_version,
            state_json,
            journal: StepJournal::new(),
            awakeables: AwakeableRegistry::new(),
            active_schedule_id: None,
            status: ExecutionStatus::Running,
            next_seq: 1,
            output_json: None,
        })
    }

    /// Encode this envelope into JSON bytes for `durable_actors.snapshot`.
    pub fn encode_bytes(&self) -> Result<Vec<u8>, ExecutionError> {
        serde_json::to_vec(self).map_err(|e| ExecutionError::Codec(format!("envelope encode: {e}")))
    }

    /// Decode an envelope from `durable_actors.snapshot` bytes.
    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, ExecutionError> {
        serde_json::from_slice(bytes)
            .map_err(|e| ExecutionError::Codec(format!("envelope decode: {e}")))
    }

    /// Allocate the next monotonic execution sequence number.
    pub fn next_seq(&mut self) -> u64 {
        let cur = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        cur
    }

    /// Decode `state_json` into `S`, running `migrate` whenever `self.schema_version != target_version`.
    pub fn decode_or_migrate<S, F>(
        &mut self,
        target_version: u32,
        migrate: F,
    ) -> Result<S, ExecutionError>
    where
        S: Serialize + DeserializeOwned,
        F: FnOnce(u32, &Value) -> Result<S, ExecutionError>,
    {
        match self.schema_version.cmp(&target_version) {
            Ordering::Equal => serde_json::from_value(self.state_json.clone())
                .map_err(|e| ExecutionError::Codec(format!("state v{target_version} decode: {e}"))),
            Ordering::Greater => Err(ExecutionError::UnsupportedVersion {
                found: self.schema_version,
                expected: target_version,
            }),
            Ordering::Less => {
                let migrated = migrate(self.schema_version, &self.state_json)?;
                self.state_json = serde_json::to_value(&migrated)
                    .map_err(|e| ExecutionError::Codec(format!("migrated state encode: {e}")))?;
                self.schema_version = target_version;
                Ok(migrated)
            }
        }
    }

    /// Write updated state `S` back into `self.state_json`.
    pub fn save_state<S: Serialize>(&mut self, state: &S) -> Result<(), ExecutionError> {
        self.state_json = serde_json::to_value(state)
            .map_err(|e| ExecutionError::Codec(format!("state encode: {e}")))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn step_journal_memoizes_and_fails_closed_on_interrupted_non_idempotent() {
        let mut journal = StepJournal::new();
        journal.record_pending("charge", false, 100);
        journal.record_pending("fetch", true, 105);

        let promoted = journal.fail_closed_interrupted_non_idempotent(200);
        assert_eq!(promoted, vec![String::from("charge")]);
        assert!(matches!(
            journal.get_completed::<String>("charge"),
            Err(ExecutionError::BlockedByUnknown { .. })
        ));
        assert_eq!(journal.get_completed::<String>("fetch"), Ok(None));

        let reconciled = journal
            .reconcile_step(
                "charge",
                StepReconcileAction::ConfirmCompleted(b"\"tx_42\"".to_vec()),
                300,
            )
            .expect("reconcile succeeds");
        assert!(matches!(reconciled.status, StepStatus::Completed { .. }));
        assert_eq!(
            journal.get_completed::<String>("charge"),
            Ok(Some(String::from("tx_42")))
        );
    }

    #[test]
    fn awakeable_first_settlement_wins_over_late_timeout() {
        let mut reg = AwakeableRegistry::new();
        let id = AwakeableId::for_execution("chat:1", "exec-1", 1);
        reg.register(
            id.clone(),
            "approval",
            100,
            Some(500),
            Some(String::from("sched:1")),
        )
        .expect("register");

        assert_eq!(
            reg.resolve(&id, b"true".to_vec(), Some(String::from("admin:7")), 250),
            Ok(true)
        );
        // Late timeout cannot overwrite winning resolution.
        assert_eq!(reg.reject(&id, "timed out", true, 600), Ok(false));
        assert_eq!(reg.check_typed::<bool>(&id), Ok(Some(true)));
    }

    #[test]
    fn envelope_migrates_old_version_and_rejects_future_version() {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        struct V2 {
            name: String,
            tier: u8,
        }

        let mut env = DurableExecutionEnvelope::new("e1", "reg", 1, &json!({ "name": "Anya" }))
            .expect("new envelope");

        let v2: V2 = env
            .decode_or_migrate(2, |from, raw| {
                assert_eq!(from, 1);
                let name = raw
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                Ok(V2 { name, tier: 1 })
            })
            .expect("migrate v1 -> v2");
        assert_eq!(
            v2,
            V2 {
                name: String::from("Anya"),
                tier: 1
            }
        );
        assert_eq!(env.schema_version, 2);

        let future_err = env.decode_or_migrate::<V2, _>(1, |_, _| {
            Err(ExecutionError::Codec(String::from("unreachable")))
        });
        assert!(matches!(
            future_err,
            Err(ExecutionError::UnsupportedVersion {
                found: 2,
                expected: 1
            })
        ));
    }
}
