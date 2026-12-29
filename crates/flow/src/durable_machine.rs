//! Runtime engine for compiled serializable durable state machines (`durable_flow!` and
//! `#[durable_dialog]`) backed by [`relega_storage::DurableHost`].
//!
//! Combines deterministic per-step memoization ([`StepJournal`]), durable promises
//! ([`relega_storage::AwakeableRegistry`]), durable timers (`ScheduleOp`), and explicit schema version
//! migration ([`DurableExecutionEnvelope`]) with zero live closures or suspended futures
//! written to storage.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::mem::take;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use relega_core::messaging::{AckStatus, DeliveryPolicy};
use relega_storage::{
    AdmitOutcome, AdmitRequest, AwakeableId, BackendErrorKind, Clock, DurableError,
    DurableExecutionEnvelope, DurableHost, EXEC_AWAKEABLE_CODEC, EXEC_INPUT_CODEC,
    EXEC_RECONCILE_CODEC, EXEC_SLEEP_HANDLER, EXEC_START_CODEC, EXEC_TIMEOUT_HANDLER,
    ExecutionError, ExecutionStatus, OutboxSpec, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleSpec,
    ScheduledCommandEnvelope, StepJournal, StepReconcileAction, StepStatus, StorageError,
    SystemClock, TurnCommit, TurnCommitKind,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Boxed `Send` future returned by [`DurableMachine::step`] and [`StepBarrier::persist_pending`].
pub type MachineFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors produced by [`DurableMachineRunner`] or compiled [`DurableMachine`] transitions.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DurableMachineError {
    /// Underlying durable host error.
    #[error("durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Step journal, awakeable, or version migration error.
    #[error("durable execution error: {0}")]
    Execution(#[from] ExecutionError),
    /// Command or snapshot serialization error.
    #[error("durable machine payload error: {0}")]
    Payload(String),
    /// Attempted to run or migrate an unsupported state schema version.
    #[error("unsupported durable machine schema version {found} (expected {expected})")]
    UnsupportedVersion {
        /// Version stored on disk.
        found: u32,
        /// Version compiled into this binary.
        expected: u32,
    },
    /// User-defined machine error stringified at the runner boundary.
    #[error("durable machine failed: {0}")]
    Machine(String),
    /// Execution does not exist for this address.
    #[error("no active durable execution for address `{0}`")]
    NotStarted(String),
}

/// Event delivered into a suspended or running [`DurableMachine`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DurableInput {
    /// User free-text message satisfying `wait_text!`.
    Text(String),
    /// Interactive button/action click satisfying `wait_action!`.
    Action {
        /// Action wire ID (e.g. `"pay"`, `"cancel"`).
        id: String,
        /// Optional action argument payload.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<String>,
    },
    /// External resolution of a pending `awakeable!`.
    AwakeableResolved {
        /// Target awakeable token.
        id: AwakeableId,
        /// Serialized JSON payload bytes.
        payload: Vec<u8>,
        /// Optional identity of the resolver (e.g. approving admin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved_by: Option<String>,
    },
    /// External rejection or timeout of a pending `awakeable!`.
    AwakeableRejected {
        /// Target awakeable token.
        id: AwakeableId,
        /// Safe diagnostic explanation.
        reason: String,
        /// True when fired by a durable timeout schedule.
        timed_out: bool,
    },
    /// Durable `sleep!` schedule wakeup.
    SleepElapsed {
        /// Schedule identifier that fired.
        schedule_id: String,
    },
}

/// Outcome of inspecting [`StepJournal`] before executing a `step!` body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepLookup<T> {
    /// Step already completed in a prior turn; return cached output without re-running.
    Completed(T),
    /// Non-idempotent step is halted in [`StepStatus::Unknown`]; caller must block fail-closed.
    BlockedByUnknown {
        /// Safe diagnostic reason.
        reason: String,
    },
    /// Step has not yet completed and should execute now.
    Ready,
}

/// Outcome returned by one invocation of [`DurableMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineStep<O> {
    /// Machine suspended waiting for a free-text message (`wait_text!`).
    WaitText {
        /// Optional prompt text emitted to the user.
        prompt: Option<String>,
        /// Optional timeout duration in milliseconds.
        timeout_ms: Option<u64>,
    },
    /// Machine suspended waiting for an action button (`wait_action!`).
    WaitAction {
        /// Optional prompt text emitted to the user.
        prompt: Option<String>,
        /// Permitted action IDs for this prompt.
        allowed_actions: Vec<String>,
        /// Optional timeout duration in milliseconds.
        timeout_ms: Option<u64>,
    },
    /// Machine suspended waiting for a durable awakeable promise (`awakeable!`).
    WaitAwakeable {
        /// Unique durable awakeable token.
        id: AwakeableId,
        /// Domain tag (e.g. `"manager_approval"`).
        tag: String,
        /// Optional timeout duration in milliseconds.
        timeout_ms: Option<u64>,
    },
    /// Machine suspended until `duration_ms` elapses (`sleep!`).
    Sleep {
        /// Sleep duration in milliseconds.
        duration_ms: u64,
    },
    /// Machine halted fail-closed behind an unresolved non-idempotent `Unknown` step.
    BlockedByUnknown {
        /// Deterministic step identifier.
        step_id: String,
        /// Diagnostic reason.
        reason: String,
    },
    /// Machine finished successfully with typed output `O`.
    Complete(O),
}

/// Pre-step durability barrier flushed BEFORE a non-idempotent `step!` side effect runs.
///
/// If the host process crashes (`SIGKILL` / `abort`) after `persist_pending` returns and
/// before the enclosing turn commits `StepStatus::Completed`, crash recovery sees the
/// persisted `Pending` non-idempotent record and transitions it fail-closed to `Unknown`.
pub trait StepBarrier: Send + Sync {
    /// Flush the current [`StepJournal`] (containing the newly registered `Pending` record)
    /// to durable storage before the side effect executes.
    fn persist_pending<'a>(
        &'a mut self,
        journal: &'a StepJournal,
    ) -> MachineFuture<'a, Result<(), DurableError>>;
}

/// No-op barrier for pure in-memory unit tests without a pre-step disk flush.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopStepBarrier;

impl StepBarrier for NoopStepBarrier {
    fn persist_pending<'a>(
        &'a mut self,
        _journal: &'a StepJournal,
    ) -> MachineFuture<'a, Result<(), DurableError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Turn-local execution context passed into [`DurableMachine::step`].
pub struct DurableMachineCtx<'a, D> {
    address: String,
    deps: &'a D,
    envelope: &'a mut DurableExecutionEnvelope,
    now_ms: u64,
    outbox: Vec<OutboxSpec>,
    replies: Vec<String>,
    barrier: &'a mut dyn StepBarrier,
}

impl<'a, D> DurableMachineCtx<'a, D> {
    /// Create a machine context wrapping `deps`, `envelope`, current epoch timestamp, and `barrier`.
    pub fn new(
        address: impl Into<String>,
        deps: &'a D,
        envelope: &'a mut DurableExecutionEnvelope,
        now_ms: u64,
        barrier: &'a mut dyn StepBarrier,
    ) -> Self {
        Self {
            address: address.into(),
            deps,
            envelope,
            now_ms,
            outbox: Vec::new(),
            replies: Vec::new(),
            barrier,
        }
    }

    /// Actor address owning this durable execution.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Immutable reference to application dependencies `D`.
    #[must_use]
    pub const fn deps(&self) -> &D {
        self.deps
    }

    /// Current logical clock timestamp in epoch milliseconds.
    #[must_use]
    pub const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// Inspect the durable step journal.
    #[must_use]
    pub const fn journal(&self) -> &StepJournal {
        &self.envelope.journal
    }

    /// Mutably access the durable step journal.
    pub const fn journal_mut(&mut self) -> &mut StepJournal {
        &mut self.envelope.journal
    }

    /// Queue a text reply to be returned or emitted by the channel runner.
    pub fn emit_reply(&mut self, text: impl Into<String>) {
        self.replies.push(text.into());
    }

    /// Queue an ordered outbound effect to be committed atomically into `DurableHost` outbox.
    pub fn emit_outbox(&mut self, spec: OutboxSpec) {
        self.outbox.push(spec);
    }

    /// Drain emitted replies accumulated during this step.
    #[must_use]
    pub fn take_replies(&mut self) -> Vec<String> {
        take(&mut self.replies)
    }

    /// Drain emitted outbox specs accumulated during this step.
    #[must_use]
    pub fn take_outbox(&mut self) -> Vec<OutboxSpec> {
        take(&mut self.outbox)
    }

    /// Check whether `step_id` is already completed, blocked in `Unknown`, or ready to run.
    pub fn check_step<T: DeserializeOwned>(
        &self,
        step_id: &str,
    ) -> Result<StepLookup<T>, ExecutionError> {
        match self.envelope.journal.get_completed::<T>(step_id) {
            Ok(Some(val)) => Ok(StepLookup::Completed(val)),
            Ok(None) => Ok(StepLookup::Ready),
            Err(ExecutionError::BlockedByUnknown { reason, .. }) => {
                Ok(StepLookup::BlockedByUnknown { reason })
            }
            Err(err) => Err(err),
        }
    }

    /// Persist `StepStatus::Pending` before invoking a step body.
    ///
    /// For non-idempotent steps (`idempotent == false`), flushes the journal through
    /// [`StepBarrier::persist_pending`] so an OS crash mid-step transitions fail-closed
    /// to [`StepStatus::Unknown`] on recovery.
    pub async fn begin_step(
        &mut self,
        step_id: &str,
        idempotent: bool,
    ) -> Result<(), DurableMachineError> {
        self.envelope
            .journal
            .record_pending(step_id, idempotent, self.now_ms);
        if !idempotent {
            self.barrier.persist_pending(&self.envelope.journal).await?;
        }
        Ok(())
    }

    /// Record deterministic serialized completion output for `step_id`.
    pub fn finish_step<T: Serialize>(
        &mut self,
        step_id: &str,
        idempotent: bool,
        value: &T,
    ) -> Result<(), ExecutionError> {
        self.envelope
            .journal
            .record_completed(step_id, idempotent, value, self.now_ms)
    }

    /// Explicitly mark a non-idempotent step as [`StepStatus::Unknown`] (e.g. on network
    /// timeout after transmitting a non-idempotent request).
    pub fn mark_step_unknown(&mut self, step_id: &str, reason: impl Into<String>) {
        self.envelope
            .journal
            .record_unknown(step_id, reason, None, self.now_ms);
    }

    /// Record a known step failure.
    pub fn record_step_failed(
        &mut self,
        step_id: &str,
        idempotent: bool,
        reason: impl Into<String>,
        retryable: bool,
    ) {
        self.envelope
            .journal
            .record_failed(step_id, idempotent, reason, retryable, self.now_ms);
    }

    /// Allocate and register a new durable awakeable token.
    pub fn register_awakeable(
        &mut self,
        tag: impl Into<String>,
        timeout_ms: Option<u64>,
    ) -> Result<AwakeableId, ExecutionError> {
        let seq = self.envelope.next_seq();
        let id = AwakeableId::for_execution(&self.address, &self.envelope.execution_id, seq);
        let timeout_at_ms = timeout_ms.map(|ms| self.now_ms.saturating_add(ms));
        let schedule_id =
            timeout_ms.map(|_| format!("exec-awk-timeout:{}:{}", self.envelope.execution_id, seq));
        self.envelope.awakeables.register(
            id.clone(),
            tag,
            self.now_ms,
            timeout_at_ms,
            schedule_id,
        )?;
        Ok(id)
    }

    /// Check whether a previously registered awakeable has settled.
    pub fn check_awakeable<T: DeserializeOwned>(
        &self,
        id: &AwakeableId,
    ) -> Result<Option<T>, ExecutionError> {
        self.envelope.awakeables.check_typed::<T>(id)
    }

    /// Inspect the schedule ID attached to a waiting awakeable.
    #[must_use]
    pub fn awakeable_schedule_id(&self, id: &AwakeableId) -> Option<&str> {
        self.envelope.awakeables.waiting_schedule_id(id)
    }
}

/// Trait implemented by state machines compiled with `durable_flow!` or `#[durable_dialog]`.
pub trait DurableMachine: Send + Sync {
    /// Stable wire flow name.
    const NAME: &'static str;
    /// Mandatory schema version (`version = N`).
    const VERSION: u32;
    /// Serializable state machine snapshot type (no closures or futures).
    type State: Clone + fmt::Debug + Serialize + DeserializeOwned + Send + Sync + 'static;
    /// Typed terminal output returned on completion.
    type Output: Clone + fmt::Debug + Serialize + DeserializeOwned + Send + Sync + 'static;
    /// Application dependency bundle passed via `ctx.deps()`.
    type Deps: Send + Sync + 'static;
    /// Application error type.
    type Error: fmt::Display + Send + 'static;

    /// Construct the initial state at `Start`.
    fn initial_state() -> Self::State;

    /// Explicitly migrate a persisted state snapshot from `from_version < Self::VERSION`.
    fn migrate(from_version: u32, _raw_json: &Value) -> Result<Self::State, DurableMachineError> {
        Err(DurableMachineError::UnsupportedVersion {
            found: from_version,
            expected: Self::VERSION,
        })
    }

    /// Advance the state machine until it either suspends, completes, blocks on `Unknown`,
    /// or returns an error.
    fn step<'a>(
        &'a self,
        state: &'a mut Self::State,
        input: Option<DurableInput>,
        ctx: &'a mut DurableMachineCtx<'_, Self::Deps>,
    ) -> MachineFuture<'a, Result<MachineStep<Self::Output>, Self::Error>>;
}

/// Serialized inbox command payload for [`DurableMachineRunner`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum RunnerCommand {
    Start {
        execution_id: String,
    },
    Input(DurableInput),
    ReconcileStep {
        step_id: String,
        action: StepReconcileAction,
    },
}

/// Serialized schedule payload for `sleep!` and `awakeable!` timeouts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum TimerPayload {
    Sleep {
        schedule_id: String,
    },
    AwakeableTimeout {
        awakeable_id: AwakeableId,
        reason: String,
    },
}

/// Outcome of driving one admitted turn through [`DurableMachineRunner`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineTurnReport<O> {
    /// Current lifecycle status after the turn committed.
    pub status: ExecutionStatus,
    /// Replies queued by `ctx.emit_reply(...)` during this turn.
    pub replies: Vec<String>,
    /// Typed terminal output if the machine completed during this turn.
    pub output: Option<O>,
    /// Non-idempotent step IDs promoted to `Unknown` during crash recovery prior to stepping.
    pub recovered_unknown_steps: Vec<String>,
}

struct HostStepBarrier<'a, H> {
    host: &'a H,
    address: &'a str,
    owner_id: &'a str,
    owner_epoch: u64,
    envelope_template: DurableExecutionEnvelope,
}

impl<H: DurableHost> StepBarrier for HostStepBarrier<'_, H> {
    fn persist_pending<'a>(
        &'a mut self,
        journal: &'a StepJournal,
    ) -> MachineFuture<'a, Result<(), DurableError>> {
        Box::pin(async move {
            let mut env = self.envelope_template.clone();
            env.journal = journal.clone();
            let bytes = env.encode_bytes().map_err(|e| {
                DurableError::Storage(StorageError::backend(BackendErrorKind::Io, e.to_string()))
            })?;
            // Persist the pre-step journal marker via an internal synthetic admission + commit
            // on a side-channel key? Better: use a dedicated pre-step marker key on the host
            // so the active head inbox entry stays untouched until the real turn finishes!
            let marker_addr = step_marker_address(self.address);
            let actor = match self.host.actor(&marker_addr).await? {
                Some(existing)
                    if existing.owner_id == self.owner_id
                        && existing.owner_epoch == self.owner_epoch =>
                {
                    existing
                }
                _ => {
                    self.host
                        .claim_owner(&marker_addr, self.owner_id, self.owner_epoch)
                        .await?
                }
            };
            let receipt_key = format!(
                "step-barrier:{}:{}:{}",
                self.address,
                env.execution_id,
                actor.revision.saturating_add(1)
            );
            let admit = self
                .host
                .admit(&AdmitRequest {
                    address: marker_addr.clone(),
                    receipt_key,
                    codec: String::from("relega.exec.barrier.v1"),
                    payload: Vec::new(),
                    policy: DeliveryPolicy::AtLeastOnce,
                    source_id: None,
                    source_stream: None,
                    inbox_capacity: 16,
                })
                .await?;
            let seq = match admit {
                AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. } => seq,
            };
            let _ = self
                .host
                .complete_turn(TurnCommit {
                    address: marker_addr,
                    expected_seq: seq,
                    expected_revision: actor.revision,
                    owner_id: self.owner_id.to_owned(),
                    owner_epoch: self.owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: env.schema_version,
                        next_snapshot: bytes,
                        cached_reply: None,
                        operation_key: None,
                        facts: Vec::new(),
                        effects: Vec::new(),
                    },
                    receipt_ttl: Some(Duration::from_secs(60)),
                })
                .await?;
            Ok(())
        })
    }
}

fn step_marker_address(address: &str) -> String {
    format!("__exec_barrier:{address}")
}

/// Durable execution driver running any compiled [`DurableMachine`] over any
/// [`relega_storage::DurableHost`] (`MemoryDurableHost`, `SqliteDurableHost`, `PostgresDurableHost`).
pub struct DurableMachineRunner<M, H, C = SystemClock> {
    machine: Arc<M>,
    host: H,
    clock: C,
    owner_id: String,
    owner_epoch: u64,
    inbox_capacity: usize,
    receipt_ttl: Option<Duration>,
}

impl<M, H> DurableMachineRunner<M, H, SystemClock>
where
    M: DurableMachine,
    H: DurableHost,
{
    /// Construct a runner using the system wall clock.
    #[must_use]
    pub fn new(machine: M, host: H, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        Self::with_clock(machine, host, SystemClock, owner_id, owner_epoch)
    }
}

impl<M, H, C> DurableMachineRunner<M, H, C>
where
    M: DurableMachine,
    H: DurableHost,
    C: Clock,
{
    /// Construct a runner with an explicit [`Clock`] (such as [`relega_storage::ManualClock`]).
    #[must_use]
    pub fn with_clock(
        machine: M,
        host: H,
        clock: C,
        owner_id: impl Into<String>,
        owner_epoch: u64,
    ) -> Self {
        Self {
            machine: Arc::new(machine),
            host,
            clock,
            owner_id: owner_id.into(),
            owner_epoch,
            inbox_capacity: 256,
            receipt_ttl: Some(Duration::from_secs(3_600)),
        }
    }

    /// Borrow the underlying [`DurableHost`].
    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Borrow the configured [`Clock`].
    #[must_use]
    pub const fn clock(&self) -> &C {
        &self.clock
    }

    /// Inspect the persisted [`DurableExecutionEnvelope`] for `address`, if present.
    pub async fn inspect_envelope(
        &self,
        address: &str,
    ) -> Result<Option<DurableExecutionEnvelope>, DurableMachineError> {
        let Some(actor) = self.host.actor(address).await? else {
            return Ok(None);
        };
        if actor.snapshot.is_empty() {
            return Ok(None);
        }
        Ok(Some(DurableExecutionEnvelope::decode_bytes(
            &actor.snapshot,
        )?))
    }

    /// Admit and execute a new durable execution instance on `address`.
    pub async fn start(
        &self,
        address: &str,
        command_id: &str,
        execution_id: impl Into<String>,
        deps: &M::Deps,
    ) -> Result<MachineTurnReport<M::Output>, DurableMachineError> {
        let cmd = RunnerCommand::Start {
            execution_id: execution_id.into(),
        };
        self.admit_and_process(address, command_id, EXEC_START_CODEC, &cmd, deps)
            .await
    }

    /// Admit and deliver a [`DurableInput`] (`Text`, `Action`, `AwakeableResolved`, etc.).
    pub async fn deliver(
        &self,
        address: &str,
        command_id: &str,
        input: DurableInput,
        deps: &M::Deps,
    ) -> Result<MachineTurnReport<M::Output>, DurableMachineError> {
        let codec = match &input {
            DurableInput::AwakeableResolved { .. } | DurableInput::AwakeableRejected { .. } => {
                EXEC_AWAKEABLE_CODEC
            }
            DurableInput::Text(_)
            | DurableInput::Action { .. }
            | DurableInput::SleepElapsed { .. } => EXEC_INPUT_CODEC,
        };
        let cmd = RunnerCommand::Input(input);
        self.admit_and_process(address, command_id, codec, &cmd, deps)
            .await
    }

    /// Resolve a waiting durable awakeable and immediately advance the execution.
    pub async fn resolve_awakeable<T: Serialize>(
        &self,
        address: &str,
        command_id: &str,
        id: AwakeableId,
        value: &T,
        resolved_by: Option<String>,
        deps: &M::Deps,
    ) -> Result<MachineTurnReport<M::Output>, DurableMachineError> {
        let payload =
            serde_json::to_vec(value).map_err(|e| DurableMachineError::Payload(e.to_string()))?;
        self.deliver(
            address,
            command_id,
            DurableInput::AwakeableResolved {
                id,
                payload,
                resolved_by,
            },
            deps,
        )
        .await
    }

    /// Reject a waiting durable awakeable and advance the execution.
    pub async fn reject_awakeable(
        &self,
        address: &str,
        command_id: &str,
        id: AwakeableId,
        reason: impl Into<String>,
        timed_out: bool,
        deps: &M::Deps,
    ) -> Result<MachineTurnReport<M::Output>, DurableMachineError> {
        self.deliver(
            address,
            command_id,
            DurableInput::AwakeableRejected {
                id,
                reason: reason.into(),
                timed_out,
            },
            deps,
        )
        .await
    }

    /// Reconcile an `Unknown` non-idempotent step under operator authority and resume execution.
    pub async fn reconcile_step(
        &self,
        address: &str,
        command_id: &str,
        step_id: impl Into<String>,
        action: StepReconcileAction,
        deps: &M::Deps,
    ) -> Result<MachineTurnReport<M::Output>, DurableMachineError> {
        let cmd = RunnerCommand::ReconcileStep {
            step_id: step_id.into(),
            action,
        };
        self.admit_and_process(address, command_id, EXEC_RECONCILE_CODEC, &cmd, deps)
            .await
    }

    /// Admit all due sleep/timeout schedules via `DurableHost::admit_due_msg5` and process
    /// pending inbox entries for `address`.
    pub async fn poll_timers_and_process(
        &self,
        address: &str,
        deps: &M::Deps,
    ) -> Result<Option<MachineTurnReport<M::Output>>, DurableMachineError> {
        let mut handlers = BTreeSet::new();
        handlers.insert(String::from(EXEC_SLEEP_HANDLER));
        handlers.insert(String::from(EXEC_TIMEOUT_HANDLER));
        let _ = self.host.admit_due_msg5(Some(&handlers)).await?;
        self.process_next(address, deps).await
    }

    /// Process the next pending inbox entry for `address` (used both after admission and
    /// during crash recovery after process restart).
    #[expect(
        clippy::too_many_lines,
        reason = "atomic two-phase durable turn coordinator combining recovery, migration, step execution, and schedule commits"
    )]
    pub async fn process_next(
        &self,
        address: &str,
        deps: &M::Deps,
    ) -> Result<Option<MachineTurnReport<M::Output>>, DurableMachineError> {
        let Some(head) = self.host.peek_head(address).await? else {
            return Ok(None);
        };
        let actor = match self.host.actor(address).await? {
            Some(existing)
                if existing.owner_id == self.owner_id
                    && existing.owner_epoch == self.owner_epoch =>
            {
                existing
            }
            _ => {
                self.host
                    .claim_owner(address, &self.owner_id, self.owner_epoch)
                    .await?
            }
        };
        let now_ms = self.clock.now_ms();

        // Parse command (supports both direct RunnerCommand and scheduled TimerPayload).
        let command = if head.codec == SCHEDULE_INBOX_CODEC {
            let sched_env = ScheduledCommandEnvelope::decode_bytes(&head.payload)
                .map_err(DurableError::Storage)?;
            let timer: TimerPayload = serde_json::from_slice(&sched_env.payload)
                .map_err(|e| DurableMachineError::Payload(e.to_string()))?;
            match timer {
                TimerPayload::Sleep { schedule_id } => {
                    RunnerCommand::Input(DurableInput::SleepElapsed { schedule_id })
                }
                TimerPayload::AwakeableTimeout {
                    awakeable_id,
                    reason,
                } => RunnerCommand::Input(DurableInput::AwakeableRejected {
                    id: awakeable_id,
                    reason,
                    timed_out: true,
                }),
            }
        } else {
            serde_json::from_slice::<RunnerCommand>(&head.payload)
                .map_err(|e| DurableMachineError::Payload(e.to_string()))?
        };

        // Load existing envelope or construct a new one for `Start`.
        let mut envelope = match &command {
            RunnerCommand::Start { execution_id } => {
                if actor.snapshot.is_empty() {
                    DurableExecutionEnvelope::new(
                        execution_id.clone(),
                        M::NAME,
                        M::VERSION,
                        &M::initial_state(),
                    )?
                } else {
                    DurableExecutionEnvelope::decode_bytes(&actor.snapshot)?
                }
            }
            RunnerCommand::Input(_) | RunnerCommand::ReconcileStep { .. } => {
                if actor.snapshot.is_empty() {
                    return Err(DurableMachineError::NotStarted(address.to_owned()));
                }
                DurableExecutionEnvelope::decode_bytes(&actor.snapshot)?
            }
        };

        // Crash-recovery barrier check: if a pre-step barrier persisted a `Pending` non-idempotent
        // step for this execution before a crash, merge it into `envelope.journal` and fail-closed
        // to `Unknown` before resuming!
        let mut recovered_unknown_steps = Vec::new();
        let barrier_addr = step_marker_address(address);
        if let Some(barrier_actor) = self.host.actor(&barrier_addr).await?
            && !barrier_actor.snapshot.is_empty()
            && let Ok(barrier_env) = DurableExecutionEnvelope::decode_bytes(&barrier_actor.snapshot)
            && barrier_env.execution_id == envelope.execution_id
        {
            for (step_id, rec) in barrier_env.journal.entries() {
                if !envelope.journal.entries().contains_key(step_id)
                    && !rec.idempotent
                    && matches!(rec.status, StepStatus::Pending)
                {
                    envelope
                        .journal
                        .record_pending(step_id.clone(), false, rec.created_at_ms);
                }
            }
        }
        if !matches!(command, RunnerCommand::ReconcileStep { .. }) {
            recovered_unknown_steps = envelope
                .journal
                .fail_closed_interrupted_non_idempotent(now_ms);
        }

        let mut schedule_ops: Vec<ScheduleOp> = Vec::new();

        // Apply pre-step input mutations (reconcile / awakeable settle / schedule cancel).
        let step_input = match command {
            RunnerCommand::Start { .. } => None,
            RunnerCommand::ReconcileStep { step_id, action } => {
                let _ = envelope.journal.reconcile_step(&step_id, action, now_ms)?;
                if matches!(
                    &envelope.status,
                    ExecutionStatus::BlockedByUnknown { step_id: blocked, .. } if blocked == &step_id
                ) {
                    envelope.status = ExecutionStatus::Running;
                }
                None
            }
            RunnerCommand::Input(input) => {
                match &input {
                    DurableInput::AwakeableResolved {
                        id,
                        payload,
                        resolved_by,
                    } => {
                        if let Some(sched) = envelope.awakeables.waiting_schedule_id(id) {
                            schedule_ops.push(ScheduleOp::Cancel {
                                schedule_id: sched.to_owned(),
                            });
                        }
                        let _ = envelope.awakeables.resolve(
                            id,
                            payload.clone(),
                            resolved_by.clone(),
                            now_ms,
                        )?;
                    }
                    DurableInput::AwakeableRejected {
                        id,
                        reason,
                        timed_out,
                    } => {
                        if !timed_out
                            && let Some(sched) = envelope.awakeables.waiting_schedule_id(id)
                        {
                            schedule_ops.push(ScheduleOp::Cancel {
                                schedule_id: sched.to_owned(),
                            });
                        }
                        let _ =
                            envelope
                                .awakeables
                                .reject(id, reason.clone(), *timed_out, now_ms)?;
                    }
                    DurableInput::SleepElapsed { schedule_id } => {
                        if envelope.active_schedule_id.as_deref() == Some(schedule_id.as_str()) {
                            envelope.active_schedule_id = None;
                        }
                    }
                    DurableInput::Text(_) | DurableInput::Action { .. } => {
                        if let Some(sched) = envelope.active_schedule_id.take() {
                            schedule_ops.push(ScheduleOp::Cancel { schedule_id: sched });
                        }
                    }
                }
                Some(input)
            }
        };

        // Decode or explicitly migrate compiled state without corrupting bytes on error.
        let mut state: M::State = envelope.decode_or_migrate(M::VERSION, |from, raw| {
            M::migrate(from, raw).map_err(|e| match e {
                DurableMachineError::UnsupportedVersion { found, expected } => {
                    ExecutionError::UnsupportedVersion { found, expected }
                }
                other => ExecutionError::MigrationFailed {
                    from,
                    to: M::VERSION,
                    reason: other.to_string(),
                },
            })
        })?;

        // If crash recovery promoted an interrupted non-idempotent step to `Unknown`,
        // halt fail-closed immediately and commit the `BlockedByUnknown` status.
        let (step_outcome, replies, outbox) = if let Some(first_unknown) =
            recovered_unknown_steps.first()
        {
            (
                Ok(MachineStep::BlockedByUnknown {
                    step_id: first_unknown.clone(),
                    reason: String::from("process crashed while non-idempotent step was in flight"),
                }),
                Vec::new(),
                Vec::new(),
            )
        } else {
            let template = envelope.clone();
            let mut barrier = HostStepBarrier {
                host: &self.host,
                address,
                owner_id: &self.owner_id,
                owner_epoch: self.owner_epoch,
                envelope_template: template,
            };
            let mut ctx =
                DurableMachineCtx::new(address, deps, &mut envelope, now_ms, &mut barrier);
            let outcome = self.machine.step(&mut state, step_input, &mut ctx).await;
            let replies = ctx.take_replies();
            let outbox = ctx.take_outbox();
            (outcome, replies, outbox)
        };

        let mut completed_output: Option<M::Output> = None;

        match step_outcome {
            Ok(MachineStep::WaitText { prompt, timeout_ms }) => {
                envelope.status = ExecutionStatus::WaitingText { prompt };
                if let Some(ms) = timeout_ms {
                    let seq = envelope.next_seq();
                    let sched_id = format!("exec-wait-timeout:{}:{seq}", envelope.execution_id);
                    envelope.active_schedule_id = Some(sched_id.clone());
                    let payload = serde_json::to_vec(&TimerPayload::Sleep {
                        schedule_id: sched_id.clone(),
                    })
                    .map_err(|e| DurableMachineError::Payload(e.to_string()))?;
                    schedule_ops.push(ScheduleOp::Upsert(ScheduleSpec::one_shot(
                        sched_id,
                        address,
                        EXEC_TIMEOUT_HANDLER,
                        payload,
                        now_ms.saturating_add(ms),
                    )));
                }
            }
            Ok(MachineStep::WaitAction {
                prompt,
                allowed_actions,
                timeout_ms,
            }) => {
                envelope.status = ExecutionStatus::WaitingAction {
                    prompt,
                    allowed_actions,
                };
                if let Some(ms) = timeout_ms {
                    let seq = envelope.next_seq();
                    let sched_id = format!("exec-act-timeout:{}:{seq}", envelope.execution_id);
                    envelope.active_schedule_id = Some(sched_id.clone());
                    let payload = serde_json::to_vec(&TimerPayload::Sleep {
                        schedule_id: sched_id.clone(),
                    })
                    .map_err(|e| DurableMachineError::Payload(e.to_string()))?;
                    schedule_ops.push(ScheduleOp::Upsert(ScheduleSpec::one_shot(
                        sched_id,
                        address,
                        EXEC_TIMEOUT_HANDLER,
                        payload,
                        now_ms.saturating_add(ms),
                    )));
                }
            }
            Ok(MachineStep::WaitAwakeable {
                id,
                tag,
                timeout_ms,
            }) => {
                if let Some(ms) = timeout_ms
                    && let Some(sched_id) = envelope.awakeables.waiting_schedule_id(&id)
                {
                    let sched_id = sched_id.to_owned();
                    let payload = serde_json::to_vec(&TimerPayload::AwakeableTimeout {
                        awakeable_id: id.clone(),
                        reason: format!("awakeable `{tag}` timed out after {ms}ms"),
                    })
                    .map_err(|e| DurableMachineError::Payload(e.to_string()))?;
                    schedule_ops.push(ScheduleOp::Upsert(ScheduleSpec::one_shot(
                        sched_id,
                        address,
                        EXEC_TIMEOUT_HANDLER,
                        payload,
                        now_ms.saturating_add(ms),
                    )));
                }
                envelope.status = ExecutionStatus::WaitingAwakeable { id, tag };
            }
            Ok(MachineStep::Sleep { duration_ms }) => {
                let seq = envelope.next_seq();
                let sched_id = format!("exec-sleep:{}:{seq}", envelope.execution_id);
                let until_ms = now_ms.saturating_add(duration_ms);
                envelope.active_schedule_id = Some(sched_id.clone());
                let payload = serde_json::to_vec(&TimerPayload::Sleep {
                    schedule_id: sched_id.clone(),
                })
                .map_err(|e| DurableMachineError::Payload(e.to_string()))?;
                schedule_ops.push(ScheduleOp::Upsert(ScheduleSpec::one_shot(
                    sched_id.clone(),
                    address,
                    EXEC_SLEEP_HANDLER,
                    payload,
                    until_ms,
                )));
                envelope.status = ExecutionStatus::Sleeping {
                    until_ms,
                    schedule_id: sched_id,
                };
            }
            Ok(MachineStep::BlockedByUnknown { step_id, reason }) => {
                envelope.status = ExecutionStatus::BlockedByUnknown { step_id, reason };
            }
            Ok(MachineStep::Complete(out)) => {
                envelope.output_json = Some(
                    serde_json::to_value(&out)
                        .map_err(|e| DurableMachineError::Payload(e.to_string()))?,
                );
                envelope.status = ExecutionStatus::Completed;
                completed_output = Some(out);
            }
            Err(err) => {
                envelope.status = ExecutionStatus::Failed(err.to_string());
            }
        }

        envelope.save_state(&state)?;
        let next_snapshot = envelope.encode_bytes()?;
        let cached_reply = serde_json::to_vec(&envelope.status)
            .map_err(|e| DurableMachineError::Payload(e.to_string()))?;

        let _ = self
            .host
            .complete_turn_guarded(
                TurnCommit {
                    address: address.to_owned(),
                    expected_seq: head.seq,
                    expected_revision: actor.revision,
                    owner_id: self.owner_id.clone(),
                    owner_epoch: self.owner_epoch,
                    kind: TurnCommitKind::Commit {
                        schema_version: M::VERSION,
                        next_snapshot,
                        cached_reply: Some(cached_reply),
                        operation_key: None,
                        facts: Vec::new(),
                        effects: outbox,
                    },
                    receipt_ttl: self.receipt_ttl,
                },
                &schedule_ops,
                None,
            )
            .await?;

        Ok(Some(MachineTurnReport {
            status: envelope.status,
            replies,
            output: completed_output,
            recovered_unknown_steps,
        }))
    }

    async fn admit_and_process(
        &self,
        address: &str,
        command_id: &str,
        codec: &str,
        cmd: &RunnerCommand,
        deps: &M::Deps,
    ) -> Result<MachineTurnReport<M::Output>, DurableMachineError> {
        let payload =
            serde_json::to_vec(cmd).map_err(|e| DurableMachineError::Payload(e.to_string()))?;
        let receipt_key = format!("exec:{address}:{command_id}");
        let outcome = self
            .host
            .admit(&AdmitRequest {
                address: address.to_owned(),
                receipt_key,
                codec: codec.to_owned(),
                payload,
                policy: DeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: self.inbox_capacity,
            })
            .await?;
        if let AdmitOutcome::Duplicate {
            status: AckStatus::Committed { .. },
            cached_outcome,
            ..
        } = outcome
        {
            let status = cached_outcome
                .as_deref()
                .and_then(|bytes| serde_json::from_slice::<ExecutionStatus>(bytes).ok())
                .unwrap_or(ExecutionStatus::Running);
            let output = self
                .inspect_envelope(address)
                .await?
                .and_then(|env| env.output_json)
                .and_then(|val| serde_json::from_value::<M::Output>(val).ok());
            return Ok(MachineTurnReport {
                status,
                replies: Vec::new(),
                output,
                recovered_unknown_steps: Vec::new(),
            });
        }
        self.process_next(address, deps)
            .await?
            .ok_or_else(|| DurableMachineError::NotStarted(address.to_owned()))
    }
}
