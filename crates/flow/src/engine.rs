//! Persistent [`Flow`], [`FlowBuilder`], and [`FlowEngine`] execution state machine (`D2`, `D3`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::mem;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use relega_core::wait::PersistentStepGuard;
use relega_storage::{Clock, SessionCodec, Version};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use thiserror::Error;

use crate::instance::{
    CallFrame, FlowCodecError, FlowInstance, JsonCodec, ParallelState, StepScratch,
    SubflowRuntimeState, WaitInput, WaitKind, decode_instance, encode_instance,
};
use crate::step::{DynStep, StepId};
use crate::store::{FlowStore, FlowStoreError, SaveOutcome};

const MAX_STEP_HOPS: usize = 64;
const MAX_GRAPH_SUBFLOW_DEPTH: usize = 4;

/// Boxed async future returned by flow step handlers and lifecycle hooks.
pub type FlowFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Factory creating a per-step RAII guard forbidding volatile short waits (`AC-D3.4`).
pub(crate) type StepGuardFactory<'a> = dyn Fn() -> PersistentStepGuard + Send + Sync + 'a;

/// Step handler callback receiving borrowed context and owned [`FlowInstance`].
pub type StepHandlerFn<Step, D, Ctx, E, Out> = Arc<
    dyn for<'a> Fn(
            &'a Ctx,
            FlowInstance<D>,
        ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
        + Send
        + Sync,
>;

/// Middleware callback wrapping step execution (`AC-D3.4`).
pub type StepMiddlewareFn<Step, D, Ctx, E, Out> = Arc<
    dyn for<'a> Fn(
            &'a Ctx,
            FlowInstance<D>,
            StepHandlerFn<Step, D, Ctx, E, Out>,
        ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
        + Send
        + Sync,
>;

/// Mutable hook invoked when entering or leaving a flow or step (`AC-D3.4`).
pub type MutLifecycleHookFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(&'a Ctx, FlowInstance<D>) -> FlowFuture<'a, Result<FlowInstance<D>, E>>
        + Send
        + Sync,
>;

/// Completion hook run **after** the active flow instance has been deleted (`AC-D2.5`).
pub type CompleteHookFn<D, Ctx, E, Out> = Arc<
    dyn for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, &'a Out) -> FlowFuture<'a, Result<(), E>>
        + Send
        + Sync,
>;

/// Lifecycle hook run on timeout or exit **after** the active instance has been deleted (`AC-D2.5`).
pub type LifecycleHookFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>> + Send + Sync,
>;

/// Cancel hook run **after** the active instance has been deleted, receiving the optional user message.
pub type CancelHookFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, Option<&'a str>) -> FlowFuture<'a, Result<(), E>>
        + Send
        + Sync,
>;

/// Local step-error handler deciding whether to keep waiting, cancel, or propagate (`AC-D2.5`).
pub type LocalErrorHookFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(
            &'a Ctx,
            &'a FlowInstance<D>,
            &'a E,
        ) -> FlowFuture<'a, Result<FlowErrorAction, E>>
        + Send
        + Sync,
>;

/// Global fallback error handler invoked when no local `on_error` is set or an error propagates.
pub type GlobalErrorHookFn<D, Ctx, E> = Arc<
    dyn for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, E) -> FlowFuture<'a, Result<(), E>> + Send + Sync,
>;

/// Condition predicate used in conditional routing steps.
pub type ConditionPred<D> = Arc<dyn Fn(&FlowInstance<D>) -> bool + Send + Sync>;

struct ConditionalRoute<Step, D> {
    branches: Vec<(ConditionPred<D>, Step)>,
    default: Step,
}

struct StepEntry<Step, D, Ctx, E, Out> {
    handler: StepHandlerFn<Step, D, Ctx, E, Out>,
    composed_handler: StepHandlerFn<Step, D, Ctx, E, Out>,
    middlewares: Vec<StepMiddlewareFn<Step, D, Ctx, E, Out>>,
    on_enter: Option<MutLifecycleHookFn<D, Ctx, E>>,
    on_exit: Option<MutLifecycleHookFn<D, Ctx, E>>,
}

/// Declarative parallel fork/join specification attached to a trigger step (`AC-D3.6`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParallelTriggerSpec {
    /// Step wire name whose entry starts the fork/join.
    pub trigger_step: String,
    /// Ordered branch wire names executed sequentially in declared order.
    pub steps: Vec<String>,
    /// Join step wire name entered once all branches complete.
    pub join_step: String,
}

/// Target of a declarative graph transition (`AC-D3.6`, `T3`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DeclaredTarget {
    /// Transition to another registered step wire name.
    ToStep(String),
    /// Transition completing the flow.
    ToComplete,
    /// Transition cancelling the flow.
    ToCancel,
}

/// Validated non-executing transition declaration used by `T3` graph export (`AC-D3.6`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredTransition {
    /// Source step wire name.
    pub from: String,
    /// Declared outgoing targets.
    pub targets: Vec<DeclaredTarget>,
}

/// Pure, read-only declarative structure of a [`Flow`] for `T3` graph export (`AC-D3.6`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowGraphMetadata {
    /// Flow name.
    pub name: String,
    /// Initial step wire name.
    pub initial_step: String,
    /// Registered handler step wire names.
    pub steps: Vec<String>,
    /// Conditional routes: `(from_wire, branch_targets, default_target)`.
    pub conditionals: Vec<(String, Vec<String>, String)>,
    /// Parallel fork/join specs.
    pub parallels: Vec<ParallelTriggerSpec>,
    /// Attached subflows: `(trigger_step_or_empty, child_metadata, return_step)`.
    pub subflows: Vec<(String, Self, String)>,
    /// Non-executing declared transitions.
    pub declared_transitions: Vec<DeclaredTransition>,
}

/// Result of driving one child subflow step inside a parent flow (`AC-D3.5`).
pub(crate) enum SubflowDriveOutcome {
    Waiting {
        state: Box<SubflowRuntimeState>,
        wait_kind: WaitKind,
        timeout_ms: Option<u64>,
    },
    Completed {
        result: Value,
    },
    Cancelled {
        reply: Option<String>,
    },
    Exited,
    TimedOut,
}

/// Parameters passed when driving a child subflow step.
pub(crate) struct SubflowDriveInput<'a> {
    pub(crate) bot_key: &'a str,
    pub(crate) session_key: &'a str,
    pub(crate) instance_id: &'a str,
    pub(crate) state: SubflowRuntimeState,
    pub(crate) now_ms: u64,
    pub(crate) step_guard: Option<&'a StepGuardFactory<'a>>,
}

pub(crate) trait ErasedSubflowRunner<Ctx, E>: Send + Sync {
    fn flow_name(&self) -> &str;
    fn initial_step_wire(&self) -> &str;
    fn data_version(&self) -> u32;
    fn drive<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: SubflowDriveInput<'a>,
    ) -> FlowFuture<'a, Result<SubflowDriveOutcome, FlowError<E>>>;
    fn describe_graph(&self, depth: usize) -> FlowGraphMetadata;
}

type MapSubflowArgsFn<D> =
    Arc<dyn Fn(&FlowInstance<D>, &Value) -> Result<Value, String> + Send + Sync>;
type MapSubflowResultFn<D> =
    Arc<dyn Fn(&mut FlowInstance<D>, Value) -> Result<(), String> + Send + Sync>;

struct SubflowAttachment<D, Ctx, E> {
    name: String,
    trigger_step: Option<String>,
    return_step: String,
    runner: Arc<dyn ErasedSubflowRunner<Ctx, E>>,
    map_args: MapSubflowArgsFn<D>,
    map_result: MapSubflowResultFn<D>,
}

/// Control decision returned by a flow step handler (`AC-D2.2`, `AC-D2.3`, `AC-D3.5`, `AC-D3.6`).
#[derive(Clone, Debug, PartialEq)]
#[must_use]
pub enum FlowAction<Step, Out> {
    /// Park the instance on the current step awaiting `kind`, with optional relative timeout.
    Wait {
        /// Expected input kind that can wake this step.
        kind: WaitKind,
        /// Optional per-wait timeout in milliseconds (`None` = no wait timeout).
        timeout_ms: Option<u64>,
    },
    /// Record the current step in `history`, clear `scratch`, and immediately execute `Step`.
    Next(Step),
    /// Move to `Step` without pushing onto `history` or clearing `history`/`call_stack` (`D3`, `D4`).
    Jump(Step),
    /// Clear `history`, `call_stack`, and `scratch`, and immediately execute `Step`.
    ResetTo(Step),
    /// Return to the previous non-routing step in `history` (or yield `AtBeginning` if empty).
    Back,
    /// Enter a registered child subflow by name, preserving parent state on `call_stack` (`AC-D3.5`).
    EnterSubflow {
        /// Registered subflow name.
        name: String,
        /// Optional JSON arguments passed to `map_args`.
        args: Value,
    },
    /// Return a JSON result from a child subflow to its parent's `map_result` (`AC-D3.5`).
    ReturnFromSubflow(Value),
    /// Start sequential declared-order fork/join branches ending at `join_at` (`AC-D3.6`).
    StartParallel {
        /// Ordered branch steps executed in declared order.
        steps: Vec<Step>,
        /// Step entered once all branches complete.
        join_at: Step,
    },
    /// Complete one parallel branch with `result`, advancing to the next branch or `join_at` (`AC-D3.6`).
    CompleteParallelStep {
        /// Branch step just completed.
        step: Step,
        /// JSON result collected for this branch.
        result: Value,
    },
    /// Delete the active instance, then run `on_complete` and `on_exit`.
    Complete(Out),
    /// Delete the active instance, then run `on_cancel` (with optional user reply) and `on_exit`.
    Cancel {
        /// Optional user-facing cancellation message.
        reply: Option<String>,
    },
    /// Delete the active instance, then run `on_exit` with an optional exit payload.
    Exit(Option<Out>),
    /// Abort the current turn with a non-application runtime/render validation error without
    /// advancing or corrupting persisted flow state (`AC-D5.3`).
    Fail(String),
}

/// Combined step return value carrying the [`FlowAction`] and updated [`FlowInstance`].
#[derive(Clone, Debug, PartialEq)]
#[must_use]
pub struct StepDecision<Step, D, Out = D> {
    /// Navigation or persistence action to execute.
    pub action: FlowAction<Step, Out>,
    /// Updated flow instance state.
    pub instance: FlowInstance<D>,
}

impl<Step, D, Out> StepDecision<Step, D, Out> {
    /// Park waiting for `kind` with no per-wait timeout.
    pub const fn wait(instance: FlowInstance<D>, kind: WaitKind) -> Self {
        Self {
            action: FlowAction::Wait {
                kind,
                timeout_ms: None,
            },
            instance,
        }
    }

    /// Park waiting for `kind` with a relative `timeout_ms` deadline.
    pub const fn wait_with_timeout(
        instance: FlowInstance<D>,
        kind: WaitKind,
        timeout_ms: u64,
    ) -> Self {
        Self {
            action: FlowAction::Wait {
                kind,
                timeout_ms: Some(timeout_ms),
            },
            instance,
        }
    }

    /// Advance to `step`, recording the current step in `history`.
    pub const fn next(instance: FlowInstance<D>, step: Step) -> Self {
        Self {
            action: FlowAction::Next(step),
            instance,
        }
    }

    /// Transition to `step` without modifying `history` or `call_stack`.
    pub const fn jump(instance: FlowInstance<D>, step: Step) -> Self {
        Self {
            action: FlowAction::Jump(step),
            instance,
        }
    }

    /// Abort the turn with a runtime/render validation error without advancing persisted state.
    pub fn fail(instance: FlowInstance<D>, message: impl Into<String>) -> Self {
        Self {
            action: FlowAction::Fail(message.into()),
            instance,
        }
    }

    /// Hard reset to `step`, clearing `history`, `call_stack`, and `scratch`.
    pub const fn reset_to(instance: FlowInstance<D>, step: Step) -> Self {
        Self {
            action: FlowAction::ResetTo(step),
            instance,
        }
    }

    /// Navigate back to the previous visited non-routing step.
    pub const fn back(instance: FlowInstance<D>) -> Self {
        Self {
            action: FlowAction::Back,
            instance,
        }
    }

    /// Enter registered subflow `name` with optional JSON `args` (`AC-D3.5`).
    pub fn enter_subflow(instance: FlowInstance<D>, name: impl Into<String>, args: Value) -> Self {
        Self {
            action: FlowAction::EnterSubflow {
                name: name.into(),
                args,
            },
            instance,
        }
    }

    /// Return JSON `result` from a child subflow (`AC-D3.5`).
    pub const fn return_from_subflow(instance: FlowInstance<D>, result: Value) -> Self {
        Self {
            action: FlowAction::ReturnFromSubflow(result),
            instance,
        }
    }

    /// Fork into `steps` in declared order and continue at `join_at` (`AC-D3.6`).
    pub const fn start_parallel(
        instance: FlowInstance<D>,
        steps: Vec<Step>,
        join_at: Step,
    ) -> Self {
        Self {
            action: FlowAction::StartParallel { steps, join_at },
            instance,
        }
    }

    /// Record `result` for branch `step` and proceed to the next pending branch or join (`AC-D3.6`).
    pub const fn complete_parallel_step(
        instance: FlowInstance<D>,
        step: Step,
        result: Value,
    ) -> Self {
        Self {
            action: FlowAction::CompleteParallelStep { step, result },
            instance,
        }
    }

    /// Finish the flow with `result` (deleting the active instance before `on_complete`).
    pub const fn complete(instance: FlowInstance<D>, result: Out) -> Self {
        Self {
            action: FlowAction::Complete(result),
            instance,
        }
    }

    /// Cancel the flow without a user message.
    pub const fn cancel(instance: FlowInstance<D>) -> Self {
        Self {
            action: FlowAction::Cancel { reply: None },
            instance,
        }
    }

    /// Cancel the flow with a user-facing message.
    pub fn cancel_with_message(instance: FlowInstance<D>, reply: impl Into<String>) -> Self {
        Self {
            action: FlowAction::Cancel {
                reply: Some(reply.into()),
            },
            instance,
        }
    }

    /// Exit the flow with an optional result payload.
    pub const fn exit(instance: FlowInstance<D>, result: Option<Out>) -> Self {
        Self {
            action: FlowAction::Exit(result),
            instance,
        }
    }
}

/// Decision returned by a flow's local `on_error` handler (`AC-D2.5`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum FlowErrorAction {
    /// Keep the previously persisted instance active so the user can retry.
    KeepWaiting,
    /// Delete the active instance before exit hooks and report cancellation.
    Cancel {
        /// Optional user-facing cancellation message.
        reply: Option<String>,
    },
    /// Delete the active instance and escalate the error to the global handler / caller.
    Propagate,
}

/// Observable result of one [`FlowEngine`] operation (`start`, `resume`, `handle_timeout`, `cancel`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlowOutcome<Step, Out> {
    /// Flow is parked waiting for the next matching user input.
    Waiting {
        /// Active flow instance ID.
        instance_id: String,
        /// Step currently parked on (in the parent flow when inside a subflow).
        step: Step,
        /// Expected input kind.
        wait_kind: WaitKind,
        /// Attempt token guarding this wait against delayed timeouts.
        attempt_token: String,
    },
    /// Flow completed; active instance was deleted before `on_complete`.
    Completed {
        /// Finished instance ID.
        instance_id: String,
        /// Final typed flow result.
        result: Out,
    },
    /// Flow was cancelled; active instance was deleted before cancel/exit hooks.
    Cancelled {
        /// Cancelled instance ID.
        instance_id: String,
        /// Optional user-facing cancellation message.
        reply: Option<String>,
    },
    /// Flow exited; active instance was deleted before `on_exit`.
    Exited {
        /// Exited instance ID.
        instance_id: String,
        /// Optional exit payload.
        result: Option<Out>,
    },
    /// Flow expired via TTL or wait deadline; active instance was deleted before `on_timeout`.
    TimedOut {
        /// Expired instance ID.
        instance_id: String,
    },
    /// `Back` was requested while `history` was empty; current step remains active (`AC-D2.3`).
    AtBeginning {
        /// Active instance ID.
        instance_id: String,
        /// Current step that remained active.
        step: Step,
    },
    /// Input did not match the active `WaitKind`, or no active flow existed (`AC-D2.2`).
    Ignored,
    /// Delivery ID was already applied to this instance; no second transition ran (`AC-D2.2`).
    Duplicate {
        /// Deduplicated delivery identifier.
        delivery_id: String,
    },
    /// A delayed timeout carried a stale `(instance_id, attempt_token)` and was ignored (`AC-D2.7`).
    StaleTimeout,
}

/// Validation errors returned by [`FlowBuilder::build`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlowBuildError {
    /// Flow name was empty or contained NUL bytes.
    #[error("flow name must be non-empty and contain no NUL bytes")]
    EmptyFlowName,
    /// A step variant had an empty or NUL-containing wire name.
    #[error("flow step wire name must be non-empty and contain no NUL bytes")]
    InvalidWireName,
    /// Two variants of [`crate::FlowStep`] mapped to the same wire name.
    #[error("duplicate step wire name `{0}`")]
    DuplicateWireName(String),
    /// A step wire name was registered across multiple step kinds (handler, conditional,
    /// parallel trigger, or subflow trigger).
    #[error("step wire name `{0}` is registered across multiple step kinds")]
    DuplicateStep(String),
    /// A step handler was registered twice for the same wire name.
    #[error("duplicate step handler for `{0}`")]
    DuplicateStepHandler(String),
    /// Two conditional routes were registered for the same source step.
    #[error("duplicate conditional route from `{0}`")]
    DuplicateConditional(String),
    /// Two parallel fork/join specs were registered for the same trigger step.
    #[error("duplicate parallel trigger on `{0}`")]
    DuplicateParallel(String),
    /// A parallel fork/join spec declared zero branch steps.
    #[error("parallel trigger `{0}` must declare at least one branch step")]
    EmptyParallelBranches(String),
    /// Two subflows were registered with the same name or trigger step.
    #[error("duplicate subflow registration `{0}`")]
    DuplicateSubflow(String),
    /// Initial step had neither a step handler nor a conditional/parallel/subflow trigger.
    #[error("initial step `{0}` is not registered in this flow")]
    MissingInitialStep(String),
    /// A conditional branch pointed at an unregistered target step.
    #[error("conditional target step `{0}` is not registered in this flow")]
    UnknownConditionalTarget(String),
    /// A parallel branch or join step was not registered in this flow.
    #[error("parallel target step `{0}` is not registered in this flow")]
    UnknownParallelTarget(String),
    /// A subflow return step was not registered in this flow.
    #[error("subflow return step `{0}` is not registered in this flow")]
    UnknownSubflowReturnStep(String),
    /// A declarative graph transition referenced an unknown source or target step (`AC-D3.6`).
    #[error("declared transition references unknown step `{0}`")]
    UnknownDeclaredStep(String),
    /// Per-step middleware or hook attached to an unregistered step.
    #[error("step hook or middleware attached to unknown step `{0}`")]
    UnknownHookStep(String),
}

/// Runtime errors produced by [`FlowEngine`] and [`crate::FlowRegistry`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum FlowError<E> {
    /// Storage backend failed.
    #[error("flow store error: {0}")]
    Store(#[from] FlowStoreError),
    /// Persisted instance failed schema version check or JSON decoding.
    #[error("flow codec error: {0}")]
    Codec(#[from] FlowCodecError),
    /// Persisted step wire name is unknown to this flow definition.
    #[error("unknown persisted flow step `{0}`")]
    UnknownStep(String),
    /// Named flow was not registered in the [`crate::FlowRegistry`] (`AC-D3.1`).
    #[error("unknown flow `{0}`")]
    UnknownFlow(String),
    /// Flow already has an active instance under `ReentryPolicy::RejectIfActive` (`AC-D3.1`).
    #[error("flow `{flow_name}` is already active for this session")]
    AlreadyActive {
        /// Active flow name.
        flow_name: String,
    },
    /// A persistent flow step attempted to arm a volatile short `wait` (`AC-D3.4`).
    #[error("short in-memory wait is forbidden inside persistent flow `{flow_name}` step `{step}`")]
    ShortWaitInPersistentStep {
        /// Flow name executing when the violation occurred.
        flow_name: String,
        /// Wire step name executing when the violation occurred.
        step: String,
    },
    /// Subflow invocation, argument mapping, or result mapping failed (`AC-D3.5`).
    #[error("subflow error: {0}")]
    Subflow(String),
    /// Optimistic CAS conflict against a concurrent update on the same instance.
    #[error("concurrent modification conflict on flow instance")]
    Conflict,
    /// Step handler returned an error (and no local `on_error` absorbed it).
    #[error("flow step failed: {0}")]
    Step(E),
    /// Terminal or error hook failed after instance deletion.
    #[error("flow hook failed: {0}")]
    Hook(E),
    /// Synchronous step transitions exceeded the cycle-protection hop limit.
    #[error("flow exceeded maximum {max_hops} synchronous transitions without waiting")]
    TransitionLoop {
        /// Configured hop limit.
        max_hops: usize,
    },
    /// Runtime render or button validation failed (for example callback payload > 64 bytes, `AC-D5.3`).
    #[error("flow render error: {0}")]
    Render(String),
}

type PendingStepMiddlewares<Step, D, Ctx, E, Out> =
    BTreeMap<String, Vec<StepMiddlewareFn<Step, D, Ctx, E, Out>>>;

/// Builder configuring a persistent [`Flow`].
pub struct FlowBuilder<Step, D, Ctx, E, Out = D, C = JsonCodec<D>> {
    name: String,
    initial_step: Step,
    codec: C,
    steps: BTreeMap<String, StepEntry<Step, D, Ctx, E, Out>>,
    pending_step_middlewares: PendingStepMiddlewares<Step, D, Ctx, E, Out>,
    pending_step_enter: BTreeMap<String, MutLifecycleHookFn<D, Ctx, E>>,
    pending_step_exit: BTreeMap<String, MutLifecycleHookFn<D, Ctx, E>>,
    global_middlewares: Vec<StepMiddlewareFn<Step, D, Ctx, E, Out>>,
    conditionals: BTreeMap<String, ConditionalRoute<Step, D>>,
    parallels: BTreeMap<String, ParallelTriggerSpec>,
    subflows: Vec<SubflowAttachment<D, Ctx, E>>,
    declared_transitions: Vec<DeclaredTransition>,
    duplicate_step: Option<String>,
    duplicate_conditional: Option<String>,
    duplicate_parallel: Option<String>,
    duplicate_subflow: Option<String>,
    ttl_ms: Option<u64>,
    on_flow_enter: Option<MutLifecycleHookFn<D, Ctx, E>>,
    on_flow_leave: Option<MutLifecycleHookFn<D, Ctx, E>>,
    on_complete: Option<CompleteHookFn<D, Ctx, E, Out>>,
    on_timeout: Option<LifecycleHookFn<D, Ctx, E>>,
    on_cancel: Option<CancelHookFn<D, Ctx, E>>,
    on_exit: Option<LifecycleHookFn<D, Ctx, E>>,
    on_error: Option<LocalErrorHookFn<D, Ctx, E>>,
    on_global_error: Option<GlobalErrorHookFn<D, Ctx, E>>,
}

impl<Step, D, Ctx, E, Out> Flow<Step, D, Ctx, E, Out, JsonCodec<D>>
where
    Step: StepId,
    D: Serialize + DeserializeOwned + Send + Sync + 'static,
{
    /// Begin building a persistent flow using the default v1 [`JsonCodec`].
    pub fn builder(
        name: impl Into<String>,
        initial_step: Step,
    ) -> FlowBuilder<Step, D, Ctx, E, Out, JsonCodec<D>> {
        Self::with_codec(name, initial_step, JsonCodec::new())
    }
}

impl<Step, D, Ctx, E, Out, C> Flow<Step, D, Ctx, E, Out, C>
where
    Step: StepId,
    C: SessionCodec<D>,
{
    /// Begin building a persistent flow with an explicit [`SessionCodec`] for versioned migrations.
    pub fn with_codec(
        name: impl Into<String>,
        initial_step: Step,
        codec: C,
    ) -> FlowBuilder<Step, D, Ctx, E, Out, C> {
        FlowBuilder {
            name: name.into(),
            initial_step,
            codec,
            steps: BTreeMap::new(),
            pending_step_middlewares: BTreeMap::new(),
            pending_step_enter: BTreeMap::new(),
            pending_step_exit: BTreeMap::new(),
            global_middlewares: Vec::new(),
            conditionals: BTreeMap::new(),
            parallels: BTreeMap::new(),
            subflows: Vec::new(),
            declared_transitions: Vec::new(),
            duplicate_step: None,
            duplicate_conditional: None,
            duplicate_parallel: None,
            duplicate_subflow: None,
            ttl_ms: None,
            on_flow_enter: None,
            on_flow_leave: None,
            on_complete: None,
            on_timeout: None,
            on_cancel: None,
            on_exit: None,
            on_error: None,
            on_global_error: None,
        }
    }
}

impl<Step, D, Ctx, E, Out, C> FlowBuilder<Step, D, Ctx, E, Out, C>
where
    Step: StepId,
    C: SessionCodec<D>,
{
    /// Register an async step handler (closure or built-in `TextStep` / `callback_step` / `message_step`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn step<H>(mut self, step: Step, handler: H) -> Self
    where
        H: for<'a> Fn(
                &'a Ctx,
                FlowInstance<D>,
            ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
            + Send
            + Sync
            + 'static,
    {
        let wire = step.step_wire_name().to_owned();
        let handler: StepHandlerFn<Step, D, Ctx, E, Out> = Arc::new(handler);
        let entry = StepEntry {
            composed_handler: Arc::clone(&handler),
            handler,
            middlewares: Vec::new(),
            on_enter: None,
            on_exit: None,
        };
        if self.steps.insert(wire.clone(), entry).is_some() && self.duplicate_step.is_none() {
            self.duplicate_step = Some(wire);
        }
        self
    }

    /// Add a global middleware wrapping every step in registration order (`AC-D3.4`).
    #[must_use]
    pub fn middleware<M>(mut self, middleware: M) -> Self
    where
        M: for<'a> Fn(
                &'a Ctx,
                FlowInstance<D>,
                StepHandlerFn<Step, D, Ctx, E, Out>,
            ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.global_middlewares.push(Arc::new(middleware));
        self
    }

    /// Add a per-step middleware wrapping `step` inside global middlewares (`AC-D3.4`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn step_middleware<M>(mut self, step: Step, middleware: M) -> Self
    where
        M: for<'a> Fn(
                &'a Ctx,
                FlowInstance<D>,
                StepHandlerFn<Step, D, Ctx, E, Out>,
            ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.pending_step_middlewares
            .entry(step.step_wire_name().to_owned())
            .or_default()
            .push(Arc::new(middleware));
        self
    }

    /// Register a step-enter hook running before `step`'s middleware and handler (`AC-D3.4`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn on_step_enter<H>(mut self, step: Step, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, FlowInstance<D>) -> FlowFuture<'a, Result<FlowInstance<D>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.pending_step_enter
            .insert(step.step_wire_name().to_owned(), Arc::new(hook));
        self
    }

    /// Register a step-exit hook running after `step` returns any non-`Wait` action (`AC-D3.4`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn on_step_exit<H>(mut self, step: Step, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, FlowInstance<D>) -> FlowFuture<'a, Result<FlowInstance<D>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.pending_step_exit
            .insert(step.step_wire_name().to_owned(), Arc::new(hook));
        self
    }

    /// Register a binary conditional routing step (does not pollute `history`, `AC-D2.3`, `AC-D3.4`).
    #[must_use]
    pub fn conditional<P>(self, from: Step, predicate: P, if_true: Step, if_false: Step) -> Self
    where
        P: Fn(&FlowInstance<D>) -> bool + Send + Sync + 'static,
    {
        let pred: ConditionPred<D> = Arc::new(predicate);
        self.multi_conditional(from, vec![(pred, if_true)], if_false)
    }

    /// Register a multi-way conditional routing step (does not pollute `history`, `AC-D2.3`, `AC-D3.4`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn multi_conditional(
        mut self,
        from: Step,
        branches: Vec<(ConditionPred<D>, Step)>,
        default: Step,
    ) -> Self {
        let wire = from.step_wire_name().to_owned();
        let route = ConditionalRoute { branches, default };
        if self.conditionals.insert(wire.clone(), route).is_some()
            && self.duplicate_conditional.is_none()
        {
            self.duplicate_conditional = Some(wire);
        }
        self
    }

    /// Register a sequential declared-order fork/join triggered on `trigger_step` (`AC-D3.6`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn parallel(mut self, trigger_step: Step, branches: Vec<Step>, join_step: Step) -> Self {
        let trigger_wire = trigger_step.step_wire_name().to_owned();
        let spec = ParallelTriggerSpec {
            trigger_step: trigger_wire.clone(),
            steps: branches
                .into_iter()
                .map(|s| s.step_wire_name().to_owned())
                .collect(),
            join_step: join_step.step_wire_name().to_owned(),
        };
        if self.parallels.insert(trigger_wire.clone(), spec).is_some()
            && self.duplicate_parallel.is_none()
        {
            self.duplicate_parallel = Some(trigger_wire);
        }
        self
    }

    /// Attach a persistent subflow triggered automatically upon entering `trigger_step` (`AC-D3.5`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn subflow<ChildStep, ChildData, ChildOut, ChildCodec, MapArgs, MapResult>(
        mut self,
        name: impl Into<String>,
        trigger_step: Step,
        return_step: Step,
        child: Arc<Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>>,
        map_args: MapArgs,
        map_result: MapResult,
    ) -> Self
    where
        ChildStep: StepId,
        ChildData: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        ChildOut: Serialize + DeserializeOwned + Send + Sync + 'static,
        ChildCodec: SessionCodec<ChildData> + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        MapArgs: Fn(&FlowInstance<D>, &Value) -> ChildData + Send + Sync + 'static,
        MapResult: Fn(&mut FlowInstance<D>, ChildOut) + Send + Sync + 'static,
    {
        let sub_name = name.into();
        let trigger_wire = trigger_step.step_wire_name().to_owned();
        let return_wire = return_step.step_wire_name().to_owned();
        self.register_subflow_attachment(
            sub_name,
            Some(trigger_wire),
            return_wire,
            child,
            map_args,
            map_result,
        );
        self
    }

    /// Attach a persistent subflow invoked explicitly via [`FlowAction::EnterSubflow`] (`AC-D3.5`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn callable_subflow<ChildStep, ChildData, ChildOut, ChildCodec, MapArgs, MapResult>(
        mut self,
        name: impl Into<String>,
        return_step: Step,
        child: Arc<Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>>,
        map_args: MapArgs,
        map_result: MapResult,
    ) -> Self
    where
        ChildStep: StepId,
        ChildData: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        ChildOut: Serialize + DeserializeOwned + Send + Sync + 'static,
        ChildCodec: SessionCodec<ChildData> + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        MapArgs: Fn(&FlowInstance<D>, &Value) -> ChildData + Send + Sync + 'static,
        MapResult: Fn(&mut FlowInstance<D>, ChildOut) + Send + Sync + 'static,
    {
        let sub_name = name.into();
        let return_wire = return_step.step_wire_name().to_owned();
        self.register_subflow_attachment(sub_name, None, return_wire, child, map_args, map_result);
        self
    }

    fn register_subflow_attachment<ChildStep, ChildData, ChildOut, ChildCodec, MapArgs, MapResult>(
        &mut self,
        name: String,
        trigger_step: Option<String>,
        return_step: String,
        child: Arc<Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>>,
        map_args: MapArgs,
        map_result: MapResult,
    ) where
        ChildStep: StepId,
        ChildData: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        ChildOut: Serialize + DeserializeOwned + Send + Sync + 'static,
        ChildCodec: SessionCodec<ChildData> + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        MapArgs: Fn(&FlowInstance<D>, &Value) -> ChildData + Send + Sync + 'static,
        MapResult: Fn(&mut FlowInstance<D>, ChildOut) + Send + Sync + 'static,
    {
        if self
            .subflows
            .iter()
            .any(|s| s.name == name || (trigger_step.is_some() && s.trigger_step == trigger_step))
            && self.duplicate_subflow.is_none()
        {
            self.duplicate_subflow = Some(name.clone());
        }
        let child_for_args = Arc::clone(&child);
        let map_args_erased: MapSubflowArgsFn<D> = Arc::new(move |parent_inst, args| {
            let child_data = map_args(parent_inst, args);
            child_for_args
                .codec()
                .encode(&child_data)
                .map_err(|err| err.to_string())
        });
        let map_result_erased: MapSubflowResultFn<D> = Arc::new(move |parent_inst, raw_out| {
            let typed_out: ChildOut =
                serde_json::from_value(raw_out).map_err(|err| err.to_string())?;
            map_result(parent_inst, typed_out);
            Ok(())
        });
        self.subflows.push(SubflowAttachment {
            name,
            trigger_step,
            return_step,
            runner: child,
            map_args: map_args_erased,
            map_result: map_result_erased,
        });
    }

    /// Declare a non-executing transition `from -> to` for `T3` graph export (`AC-D3.6`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn declare_next(mut self, from: Step, to: Step) -> Self {
        self.declared_transitions.push(DeclaredTransition {
            from: from.step_wire_name().to_owned(),
            targets: vec![DeclaredTarget::ToStep(to.step_wire_name().to_owned())],
        });
        self
    }

    /// Declare multiple non-executing target steps from `from` for `T3` graph export (`AC-D3.6`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn declare_choice(mut self, from: Step, targets: Vec<Step>) -> Self {
        self.declared_transitions.push(DeclaredTransition {
            from: from.step_wire_name().to_owned(),
            targets: targets
                .into_iter()
                .map(|t| DeclaredTarget::ToStep(t.step_wire_name().to_owned()))
                .collect(),
        });
        self
    }

    /// Declare that `from` may complete the flow for `T3` graph export (`AC-D3.6`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn declare_complete(mut self, from: Step) -> Self {
        self.declared_transitions.push(DeclaredTransition {
            from: from.step_wire_name().to_owned(),
            targets: vec![DeclaredTarget::ToComplete],
        });
        self
    }

    /// Declare that `from` may cancel the flow for `T3` graph export (`AC-D3.6`).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts Copy FlowStep enums and DynStep ergonomically by value"
    )]
    #[must_use]
    pub fn declare_cancel(mut self, from: Step) -> Self {
        self.declared_transitions.push(DeclaredTransition {
            from: from.step_wire_name().to_owned(),
            targets: vec![DeclaredTarget::ToCancel],
        });
        self
    }

    /// Set the total flow TTL in milliseconds relative to `created_at_ms` (`AC-D2.4`).
    #[must_use]
    pub const fn ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.ttl_ms = Some(ttl_ms);
        self
    }

    /// Set the total flow TTL as a [`Duration`].
    #[must_use]
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl_ms = Some(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX));
        self
    }

    /// Register `on_flow_enter`, invoked once when a fresh instance starts (`AC-D3.4`).
    #[must_use]
    pub fn on_flow_enter<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, FlowInstance<D>) -> FlowFuture<'a, Result<FlowInstance<D>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_flow_enter = Some(Arc::new(hook));
        self
    }

    /// Register `on_flow_leave`, invoked when transferring control into a subflow (`AC-D3.4`).
    #[must_use]
    pub fn on_flow_leave<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, FlowInstance<D>) -> FlowFuture<'a, Result<FlowInstance<D>, E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_flow_leave = Some(Arc::new(hook));
        self
    }

    /// Register `on_complete`, invoked **after** the active instance is deleted (`AC-D2.5`).
    #[must_use]
    pub fn on_complete<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, &'a Out) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_complete = Some(Arc::new(hook));
        self
    }

    /// Register `on_timeout`, invoked **after** an expired instance is deleted (`AC-D2.4`, `AC-D2.5`).
    #[must_use]
    pub fn on_timeout<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_timeout = Some(Arc::new(hook));
        self
    }

    /// Register `on_cancel`, invoked **after** the active instance is deleted (`AC-D2.5`).
    #[must_use]
    pub fn on_cancel<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(
                &'a Ctx,
                &'a FlowInstance<D>,
                Option<&'a str>,
            ) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_cancel = Some(Arc::new(hook));
        self
    }

    /// Register `on_exit`, invoked after deletion on complete, cancel, exit, and timeout.
    #[must_use]
    pub fn on_exit<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_exit = Some(Arc::new(hook));
        self
    }

    /// Register a local step-error handler returning [`FlowErrorAction`] (`AC-D2.5`).
    #[must_use]
    pub fn on_error<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(
                &'a Ctx,
                &'a FlowInstance<D>,
                &'a E,
            ) -> FlowFuture<'a, Result<FlowErrorAction, E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_error = Some(Arc::new(hook));
        self
    }

    /// Register a global fallback error handler invoked when no local `on_error` absorbs the error.
    #[must_use]
    pub fn on_global_error<H>(mut self, hook: H) -> Self
    where
        H: for<'a> Fn(&'a Ctx, &'a FlowInstance<D>, E) -> FlowFuture<'a, Result<(), E>>
            + Send
            + Sync
            + 'static,
    {
        self.on_global_error = Some(Arc::new(hook));
        self
    }

    /// Validate wire names, targets, hooks, and declarations, producing an executable [`Flow`].
    pub fn build(mut self) -> Result<Flow<Step, D, Ctx, E, Out, C>, FlowBuildError>
    where
        D: Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
    {
        self.validate_duplicates()?;
        self.attach_step_hooks()?;
        self.validate_wire_names()?;
        self.validate_targets()?;

        for entry in self.steps.values_mut() {
            if !self.global_middlewares.is_empty() || !entry.middlewares.is_empty() {
                entry.composed_handler = build_middleware_chain(
                    &self.global_middlewares,
                    &entry.middlewares,
                    Arc::clone(&entry.handler),
                );
            }
        }
        let routing_steps = Arc::new(self.conditionals.keys().cloned().collect());

        Ok(Flow {
            name: self.name,
            initial_step: self.initial_step,
            codec: self.codec,
            steps: self.steps,
            routing_steps,
            conditionals: self.conditionals,
            parallels: self.parallels,
            subflows: self.subflows,
            declared_transitions: self.declared_transitions,
            ttl_ms: self.ttl_ms,
            on_flow_enter: self.on_flow_enter,
            on_flow_leave: self.on_flow_leave,
            on_complete: self.on_complete,
            on_timeout: self.on_timeout,
            on_cancel: self.on_cancel,
            on_exit: self.on_exit,
            on_error: self.on_error,
            on_global_error: self.on_global_error,
        })
    }

    fn validate_duplicates(&self) -> Result<(), FlowBuildError> {
        if self.name.trim().is_empty() || self.name.contains('\0') {
            return Err(FlowBuildError::EmptyFlowName);
        }
        if let Some(dup) = &self.duplicate_step {
            return Err(FlowBuildError::DuplicateStepHandler(dup.clone()));
        }
        if let Some(dup) = &self.duplicate_conditional {
            return Err(FlowBuildError::DuplicateConditional(dup.clone()));
        }
        if let Some(dup) = &self.duplicate_parallel {
            return Err(FlowBuildError::DuplicateParallel(dup.clone()));
        }
        if let Some(dup) = &self.duplicate_subflow {
            return Err(FlowBuildError::DuplicateSubflow(dup.clone()));
        }
        let mut seen_wires = BTreeSet::new();
        let all_wires = self
            .steps
            .keys()
            .map(String::as_str)
            .chain(self.conditionals.keys().map(String::as_str))
            .chain(self.parallels.keys().map(String::as_str))
            .chain(
                self.subflows
                    .iter()
                    .filter_map(|s| s.trigger_step.as_deref()),
            );
        for wire in all_wires {
            if !seen_wires.insert(wire) {
                return Err(FlowBuildError::DuplicateStep(wire.to_owned()));
            }
        }
        Ok(())
    }

    fn attach_step_hooks(&mut self) -> Result<(), FlowBuildError> {
        for (wire, mws) in mem::take(&mut self.pending_step_middlewares) {
            let entry = self
                .steps
                .get_mut(&wire)
                .ok_or(FlowBuildError::UnknownHookStep(wire))?;
            entry.middlewares.extend(mws);
        }
        for (wire, hook) in mem::take(&mut self.pending_step_enter) {
            let entry = self
                .steps
                .get_mut(&wire)
                .ok_or(FlowBuildError::UnknownHookStep(wire))?;
            entry.on_enter = Some(hook);
        }
        for (wire, hook) in mem::take(&mut self.pending_step_exit) {
            let entry = self
                .steps
                .get_mut(&wire)
                .ok_or(FlowBuildError::UnknownHookStep(wire))?;
            entry.on_exit = Some(hook);
        }
        Ok(())
    }

    fn validate_wire_names(&self) -> Result<(), FlowBuildError> {
        let mut unique_wires = BTreeSet::new();
        Step::validate_all_static_names(&mut |wire| {
            if is_invalid_wire(wire) {
                return Err(FlowBuildError::InvalidWireName);
            }
            if !unique_wires.insert(wire.to_owned()) {
                return Err(FlowBuildError::DuplicateWireName(wire.to_owned()));
            }
            Ok(())
        })?;
        if is_invalid_wire(self.initial_step.step_wire_name()) {
            return Err(FlowBuildError::InvalidWireName);
        }
        for wire in self.steps.keys() {
            if is_invalid_wire(wire) {
                return Err(FlowBuildError::InvalidWireName);
            }
        }
        for (wire, route) in &self.conditionals {
            if is_invalid_wire(wire) || is_invalid_wire(route.default.step_wire_name()) {
                return Err(FlowBuildError::InvalidWireName);
            }
            for (_, target) in &route.branches {
                if is_invalid_wire(target.step_wire_name()) {
                    return Err(FlowBuildError::InvalidWireName);
                }
            }
        }
        for (wire, spec) in &self.parallels {
            if is_invalid_wire(wire) || is_invalid_wire(&spec.join_step) {
                return Err(FlowBuildError::InvalidWireName);
            }
            for branch in &spec.steps {
                if is_invalid_wire(branch) {
                    return Err(FlowBuildError::InvalidWireName);
                }
            }
        }
        for sub in &self.subflows {
            if is_invalid_wire(&sub.name) || is_invalid_wire(&sub.return_step) {
                return Err(FlowBuildError::InvalidWireName);
            }
            if let Some(trig) = &sub.trigger_step
                && is_invalid_wire(trig)
            {
                return Err(FlowBuildError::InvalidWireName);
            }
        }
        Ok(())
    }

    fn is_known_step(&self, wire: &str) -> bool {
        self.steps.contains_key(wire)
            || self.conditionals.contains_key(wire)
            || self.parallels.contains_key(wire)
            || self
                .subflows
                .iter()
                .any(|sub| sub.trigger_step.as_deref() == Some(wire))
    }

    fn validate_targets(&self) -> Result<(), FlowBuildError> {
        let initial_wire = self.initial_step.step_wire_name();
        if !self.is_known_step(initial_wire) {
            return Err(FlowBuildError::MissingInitialStep(initial_wire.to_owned()));
        }
        for route in self.conditionals.values() {
            for (_, target) in &route.branches {
                let wire = target.step_wire_name();
                if !self.is_known_step(wire) {
                    return Err(FlowBuildError::UnknownConditionalTarget(wire.to_owned()));
                }
            }
            let default_wire = route.default.step_wire_name();
            if !self.is_known_step(default_wire) {
                return Err(FlowBuildError::UnknownConditionalTarget(
                    default_wire.to_owned(),
                ));
            }
        }
        for spec in self.parallels.values() {
            if spec.steps.is_empty() {
                return Err(FlowBuildError::EmptyParallelBranches(
                    spec.trigger_step.clone(),
                ));
            }
            for branch in &spec.steps {
                if !self.is_known_step(branch) {
                    return Err(FlowBuildError::UnknownParallelTarget(branch.clone()));
                }
            }
            if !self.is_known_step(&spec.join_step) {
                return Err(FlowBuildError::UnknownParallelTarget(
                    spec.join_step.clone(),
                ));
            }
        }
        for sub in &self.subflows {
            if !self.is_known_step(&sub.return_step) {
                return Err(FlowBuildError::UnknownSubflowReturnStep(
                    sub.return_step.clone(),
                ));
            }
        }
        for decl in &self.declared_transitions {
            if !self.is_known_step(&decl.from) {
                return Err(FlowBuildError::UnknownDeclaredStep(decl.from.clone()));
            }
            for target in &decl.targets {
                if let DeclaredTarget::ToStep(to) = target
                    && !self.is_known_step(to)
                {
                    return Err(FlowBuildError::UnknownDeclaredStep(to.clone()));
                }
            }
        }
        Ok(())
    }
}

impl<D, Ctx, E, Out, C> FlowBuilder<DynStep, D, Ctx, E, Out, C>
where
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    C: SessionCodec<D>,
{
    /// Embed all steps, conditionals, and parallel fork/join triggers of `child` directly into
    /// this dynamic flow under `<namespace>::<step>` (`AC-D3.5`).
    ///
    /// Preserves child global and per-step middlewares plus `on_step_enter`/`on_step_exit` hooks.
    /// Transitions inside `child` are rewritten into `<namespace>::...`, and child completion,
    /// `Exit(Some(out))`, or `ReturnFromSubflow(val)` maps its output back into parent `D` and
    /// advances to `return_step`.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder accepts DynStep by value to match sibling methods"
    )]
    #[must_use]
    pub fn embed_steps<ChildStep, ChildData, ChildOut, ChildCodec, Extract, Save, MapResult>(
        mut self,
        namespace: impl Into<String>,
        child: &Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>,
        return_step: DynStep,
        extract_child: Extract,
        save_child: Save,
        map_result: MapResult,
    ) -> Self
    where
        ChildStep: StepId,
        ChildData: Clone + Send + Sync + 'static,
        ChildOut: DeserializeOwned + Send + 'static,
        ChildCodec: SessionCodec<ChildData> + 'static,
        Extract: Fn(&D) -> ChildData + Send + Sync + 'static,
        Save: Fn(&mut D, ChildData) + Send + Sync + 'static,
        MapResult: Fn(&mut D, ChildOut) + Send + Sync + 'static,
    {
        let ns = namespace.into();
        let ns_prefix = format!("{ns}::");
        let extract = Arc::new(extract_child);
        let save = Arc::new(save_child);
        let map_res = Arc::new(map_result);

        self = self.embed_child_steps(&ns, child, &return_step, &extract, &save, &map_res);
        self = self.embed_child_conditionals(&ns_prefix, child, &extract);
        self.embed_child_parallels(&ns_prefix, child)
    }

    fn embed_child_steps<ChildStep, ChildData, ChildOut, ChildCodec, Extract, Save, MapResult>(
        mut self,
        ns: &str,
        child: &Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>,
        return_step: &DynStep,
        extract: &Arc<Extract>,
        save: &Arc<Save>,
        map_res: &Arc<MapResult>,
    ) -> Self
    where
        ChildStep: StepId,
        ChildData: Clone + Send + Sync + 'static,
        ChildOut: DeserializeOwned + Send + 'static,
        ChildCodec: SessionCodec<ChildData> + 'static,
        Extract: Fn(&D) -> ChildData + Send + Sync + 'static,
        Save: Fn(&mut D, ChildData) + Send + Sync + 'static,
        MapResult: Fn(&mut D, ChildOut) + Send + Sync + 'static,
    {
        let ns_prefix = format!("{ns}::");
        for (child_wire, entry) in &child.steps {
            let namespaced_wire = format!("{ns_prefix}{child_wire}");
            let composed_handler = Arc::clone(&entry.composed_handler);
            let on_enter = entry.on_enter.clone();
            let on_exit = entry.on_exit.clone();
            let child_routing = Arc::clone(&child.routing_steps);
            let ns_clone = ns.to_owned();
            let prefix_clone = ns_prefix.clone();
            let ret_step = return_step.clone();
            let extract = Arc::clone(extract);
            let save = Arc::clone(save);
            let map_res = Arc::clone(map_res);
            let child_wire_owned = child_wire.clone();

            self = self.step(
                DynStep::new(namespaced_wire),
                move |ctx, mut parent_inst| {
                    let composed_handler = Arc::clone(&composed_handler);
                    let on_enter = on_enter.clone();
                    let on_exit = on_exit.clone();
                    let child_routing = Arc::clone(&child_routing);
                    let ns_clone = ns_clone.clone();
                    let prefix_clone = prefix_clone.clone();
                    let ret_step = ret_step.clone();
                    let extract = Arc::clone(&extract);
                    let save = Arc::clone(&save);
                    let map_res = Arc::clone(&map_res);
                    let child_wire_owned = child_wire_owned.clone();

                    Box::pin(async move {
                        let child_data = (extract)(&parent_inst.data);
                        let child_inst = build_embedded_child_instance(
                            &parent_inst,
                            &prefix_clone,
                            &child_wire_owned,
                            ChildCodec::CURRENT_VERSION,
                            child_data,
                        );
                        let orig_child_results = child_inst.parallel_results.clone();

                        let decision = execute_step_parts(
                            &composed_handler,
                            on_enter.as_ref(),
                            on_exit.as_ref(),
                            &child_routing,
                            ctx,
                            child_inst,
                        )
                        .await?;
                        (save)(&mut parent_inst.data, decision.instance.data);
                        parent_inst.scratch = decision.instance.scratch;
                        reflect_embedded_parallel_state(
                            &mut parent_inst,
                            decision.instance.parallel_state,
                            &prefix_clone,
                        );
                        reflect_embedded_parallel_results(
                            &mut parent_inst,
                            &orig_child_results,
                            decision.instance.parallel_results,
                            &prefix_clone,
                        );

                        let mapped_action = map_embedded_action(
                            decision.action,
                            &ns_clone,
                            ret_step,
                            &mut parent_inst,
                            map_res.as_ref(),
                        );
                        Ok(StepDecision {
                            action: mapped_action,
                            instance: parent_inst,
                        })
                    })
                },
            );
        }
        self
    }

    fn embed_child_conditionals<ChildStep, ChildData, ChildOut, ChildCodec, Extract>(
        mut self,
        ns_prefix: &str,
        child: &Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>,
        extract: &Arc<Extract>,
    ) -> Self
    where
        ChildStep: StepId,
        ChildData: Clone + Send + Sync + 'static,
        ChildCodec: SessionCodec<ChildData> + 'static,
        Extract: Fn(&D) -> ChildData + Send + Sync + 'static,
    {
        for (child_from, route) in &child.conditionals {
            let from = DynStep::new(format!("{ns_prefix}{child_from}"));
            let default = DynStep::new(format!("{ns_prefix}{}", route.default.step_wire_name()));
            let branches = route
                .branches
                .iter()
                .map(|(pred, target)| {
                    let pred = Arc::clone(pred);
                    let extract = Arc::clone(extract);
                    let prefix_clone = ns_prefix.to_owned();
                    let from_wire = child_from.clone();
                    let mapped_pred: ConditionPred<D> =
                        Arc::new(move |parent_inst: &FlowInstance<D>| {
                            let child_data = (extract)(&parent_inst.data);
                            let child_inst = build_embedded_child_instance(
                                parent_inst,
                                &prefix_clone,
                                &from_wire,
                                ChildCodec::CURRENT_VERSION,
                                child_data,
                            );
                            (pred)(&child_inst)
                        });
                    (
                        mapped_pred,
                        DynStep::new(format!("{ns_prefix}{}", target.step_wire_name())),
                    )
                })
                .collect();
            self = self.multi_conditional(from, branches, default);
        }
        self
    }

    fn embed_child_parallels<ChildStep, ChildData, ChildOut, ChildCodec>(
        mut self,
        ns_prefix: &str,
        child: &Flow<ChildStep, ChildData, Ctx, E, ChildOut, ChildCodec>,
    ) -> Self {
        for (child_trigger, spec) in &child.parallels {
            let trigger = DynStep::new(format!("{ns_prefix}{child_trigger}"));
            let branches = spec
                .steps
                .iter()
                .map(|s| DynStep::new(format!("{ns_prefix}{s}")))
                .collect();
            let join = DynStep::new(format!("{ns_prefix}{}", spec.join_step));
            self = self.parallel(trigger, branches, join);
        }
        self
    }
}

/// Validated, immutable definition of a persistent flow (`D2`, `D3`).
pub struct Flow<Step, D, Ctx, E, Out = D, C = JsonCodec<D>> {
    name: String,
    initial_step: Step,
    codec: C,
    steps: BTreeMap<String, StepEntry<Step, D, Ctx, E, Out>>,
    routing_steps: Arc<BTreeSet<String>>,
    conditionals: BTreeMap<String, ConditionalRoute<Step, D>>,
    parallels: BTreeMap<String, ParallelTriggerSpec>,
    subflows: Vec<SubflowAttachment<D, Ctx, E>>,
    declared_transitions: Vec<DeclaredTransition>,
    ttl_ms: Option<u64>,
    on_flow_enter: Option<MutLifecycleHookFn<D, Ctx, E>>,
    on_flow_leave: Option<MutLifecycleHookFn<D, Ctx, E>>,
    on_complete: Option<CompleteHookFn<D, Ctx, E, Out>>,
    on_timeout: Option<LifecycleHookFn<D, Ctx, E>>,
    on_cancel: Option<CancelHookFn<D, Ctx, E>>,
    on_exit: Option<LifecycleHookFn<D, Ctx, E>>,
    on_error: Option<LocalErrorHookFn<D, Ctx, E>>,
    on_global_error: Option<GlobalErrorHookFn<D, Ctx, E>>,
}

impl<Step, D, Ctx, E, Out, C> fmt::Debug for Flow<Step, D, Ctx, E, Out, C>
where
    Step: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Flow")
            .field("name", &self.name)
            .field("initial_step", &self.initial_step)
            .field("ttl_ms", &self.ttl_ms)
            .field("steps", &self.steps.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl<Step, D, Ctx, E, Out, C> Flow<Step, D, Ctx, E, Out, C> {
    /// Logical flow name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Initial step of this flow.
    pub const fn initial_step(&self) -> Step
    where
        Step: Copy,
    {
        self.initial_step
    }

    /// Initial step wire name of this flow.
    pub fn initial_step_wire(&self) -> &str
    where
        Step: StepId,
    {
        self.initial_step.step_wire_name()
    }

    /// Configured total flow TTL in milliseconds.
    pub const fn ttl_ms(&self) -> Option<u64> {
        self.ttl_ms
    }

    /// Borrow the flow's data codec.
    pub const fn codec(&self) -> &C {
        &self.codec
    }

    /// Declarative transition metadata for `T3` graph export (`AC-D3.6`).
    #[must_use]
    pub fn graph_metadata(&self) -> FlowGraphMetadata
    where
        Step: StepId,
    {
        self.graph_metadata_with_depth(MAX_GRAPH_SUBFLOW_DEPTH)
    }

    fn graph_metadata_with_depth(&self, depth: usize) -> FlowGraphMetadata
    where
        Step: StepId,
    {
        let mut steps: Vec<String> = self.steps.keys().cloned().collect();
        for key in self.conditionals.keys() {
            if !steps.contains(key) {
                steps.push(key.clone());
            }
        }
        for key in self.parallels.keys() {
            if !steps.contains(key) {
                steps.push(key.clone());
            }
        }
        for sub in &self.subflows {
            if let Some(trig) = &sub.trigger_step
                && !steps.contains(trig)
            {
                steps.push(trig.clone());
            }
        }
        steps.sort();

        let conditionals = self
            .conditionals
            .iter()
            .map(|(from, route)| {
                let branches = route
                    .branches
                    .iter()
                    .map(|(_, target)| target.step_wire_name().to_owned())
                    .collect();
                (
                    from.clone(),
                    branches,
                    route.default.step_wire_name().to_owned(),
                )
            })
            .collect();

        let parallels = self.parallels.values().cloned().collect();

        let subflows = if depth == 0 {
            Vec::new()
        } else {
            self.subflows
                .iter()
                .map(|sub| {
                    (
                        sub.trigger_step.clone().unwrap_or_default(),
                        sub.runner.describe_graph(depth - 1),
                        sub.return_step.clone(),
                    )
                })
                .collect()
        };

        FlowGraphMetadata {
            name: self.name.clone(),
            initial_step: self.initial_step.step_wire_name().to_owned(),
            steps,
            conditionals,
            parallels,
            subflows,
            declared_transitions: self.declared_transitions.clone(),
        }
    }

    fn resolve_conditional(&self, instance: &FlowInstance<D>) -> Option<Step>
    where
        Step: Clone,
    {
        let route = self.conditionals.get(&instance.step)?;
        for (pred, target) in &route.branches {
            if pred(instance) {
                return Some(target.clone());
            }
        }
        Some(route.default.clone())
    }

    fn find_subflow_by_trigger(&self, step_wire: &str) -> Option<&SubflowAttachment<D, Ctx, E>> {
        self.subflows
            .iter()
            .find(|sub| sub.trigger_step.as_deref() == Some(step_wire))
    }

    fn find_subflow_by_attachment_name(&self, name: &str) -> Option<&SubflowAttachment<D, Ctx, E>> {
        self.subflows.iter().find(|sub| sub.name == name)
    }

    fn find_subflow_for_enter(&self, name: &str) -> Option<&SubflowAttachment<D, Ctx, E>> {
        self.find_subflow_by_attachment_name(name).or_else(|| {
            self.subflows
                .iter()
                .find(|sub| sub.runner.flow_name() == name)
        })
    }

    fn is_known_step(&self, wire: &str) -> bool {
        self.steps.contains_key(wire)
            || self.conditionals.contains_key(wire)
            || self.parallels.contains_key(wire)
            || self
                .subflows
                .iter()
                .any(|sub| sub.trigger_step.as_deref() == Some(wire))
    }

    fn is_routing_step(&self, step_wire: &str) -> bool {
        self.conditionals.contains_key(step_wire)
    }
}

fn is_invalid_wire(wire: &str) -> bool {
    wire.trim().is_empty() || wire.contains('\0')
}

/// Compose middlewares outer-to-inner around `inner`.
fn build_middleware_chain<Step, D, Ctx, E, Out>(
    global: &[StepMiddlewareFn<Step, D, Ctx, E, Out>],
    per_step: &[StepMiddlewareFn<Step, D, Ctx, E, Out>],
    inner: StepHandlerFn<Step, D, Ctx, E, Out>,
) -> StepHandlerFn<Step, D, Ctx, E, Out>
where
    Step: Send + Sync + 'static,
    D: Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
{
    let mut chain = inner;
    for mw in global.iter().chain(per_step.iter()).rev() {
        let mw = Arc::clone(mw);
        let next = Arc::clone(&chain);
        chain = Arc::new(move |ctx, inst| {
            let mw = Arc::clone(&mw);
            let next = Arc::clone(&next);
            (mw)(ctx, inst, next)
        });
    }
    chain
}

impl<Step, D, Ctx, E, Out, C> ErasedSubflowRunner<Ctx, E> for Flow<Step, D, Ctx, E, Out, C>
where
    Step: StepId,
    D: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Serialize + DeserializeOwned + Send + Sync + 'static,
    C: SessionCodec<D> + 'static,
{
    fn flow_name(&self) -> &str {
        &self.name
    }

    fn initial_step_wire(&self) -> &str {
        self.initial_step.step_wire_name()
    }

    fn data_version(&self) -> u32 {
        C::CURRENT_VERSION
    }

    fn describe_graph(&self, depth: usize) -> FlowGraphMetadata {
        self.graph_metadata_with_depth(depth)
    }

    fn drive<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: SubflowDriveInput<'a>,
    ) -> FlowFuture<'a, Result<SubflowDriveOutcome, FlowError<E>>> {
        Box::pin(async move {
            let SubflowDriveInput {
                bot_key,
                session_key,
                instance_id,
                state,
                now_ms,
                step_guard,
            } = input;
            let attachment_name = state.subflow_name;
            let child_data = self
                .codec
                .decode_version(state.child_data_version, state.child_data)
                .map_err(FlowCodecError::DataCodec)?;
            let created_at_ms = state.child_created_at_ms.unwrap_or(now_ms);
            let mut inst = FlowInstance::new(
                instance_id,
                self.name.clone(),
                bot_key,
                session_key,
                C::CURRENT_VERSION,
                state.child_step,
                child_data,
                created_at_ms,
                self.ttl_ms,
            );
            inst.updated_at_ms = now_ms;
            inst.history = state.child_history;
            inst.scratch = state.child_scratch;
            inst.parallel_state = state.child_parallel_state;
            inst.parallel_results = state.child_parallel_results;
            inst.call_stack = state.child_call_stack;
            inst.subflow_state = state.child_subflow_state.map(|b| *b);
            inst.wait_kind = state.child_wait_kind;
            inst.wait_timeout_at_ms = state.child_wait_timeout_at_ms;

            if state.child_entered && inst.is_expired(now_ms) {
                let primary = self.on_timeout.as_ref().map(|hook| (hook)(ctx, &inst));
                run_terminal_hooks(self, ctx, &inst, primary).await?;
                return Ok(SubflowDriveOutcome::TimedOut);
            }

            if !state.child_entered
                && let Some(enter_hook) = &self.on_flow_enter
            {
                let before = inst.clone();
                match (enter_hook)(ctx, inst).await {
                    Ok(updated) => inst = updated,
                    Err(err) => {
                        return handle_child_step_error(
                            self,
                            ctx,
                            &attachment_name,
                            &before,
                            err,
                            now_ms,
                        )
                        .await;
                    }
                }
            }

            drive_child_steps_loop(self, ctx, &attachment_name, inst, now_ms, step_guard).await
        })
    }
}

fn pack_child_wait<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    attachment_name: &str,
    mut inst: FlowInstance<D>,
    wait_kind: WaitKind,
    timeout_ms: Option<u64>,
    now_ms: u64,
) -> Result<SubflowDriveOutcome, FlowError<E>>
where
    C: SessionCodec<D>,
{
    inst.scratch.clear_input();
    let child_data = flow
        .codec()
        .encode(&inst.data)
        .map_err(FlowCodecError::DataCodec)?;
    let wait_timeout_at_ms = timeout_ms.map(|ms| now_ms.saturating_add(ms));
    Ok(SubflowDriveOutcome::Waiting {
        state: Box::new(SubflowRuntimeState {
            subflow_name: attachment_name.to_owned(),
            child_step: inst.step,
            child_data,
            child_data_version: C::CURRENT_VERSION,
            child_history: inst.history,
            child_scratch: inst.scratch,
            child_parallel_state: inst.parallel_state,
            child_parallel_results: inst.parallel_results,
            child_call_stack: inst.call_stack,
            child_subflow_state: inst.subflow_state.map(Box::new),
            child_entered: true,
            child_created_at_ms: Some(inst.created_at_ms),
            child_wait_kind: Some(wait_kind.clone()),
            child_wait_timeout_at_ms: wait_timeout_at_ms,
        }),
        wait_kind,
        timeout_ms,
    })
}

async fn run_terminal_hooks<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    instance: &FlowInstance<D>,
    primary: Option<FlowFuture<'_, Result<(), E>>>,
) -> Result<(), FlowError<E>> {
    let primary_res = match primary {
        Some(fut) => fut.await.map_err(FlowError::Hook),
        None => Ok(()),
    };
    let exit_res = match &flow.on_exit {
        Some(hook) => (hook)(ctx, instance).await.map_err(FlowError::Hook),
        None => Ok(()),
    };
    primary_res?;
    exit_res?;
    Ok(())
}

async fn handle_child_step_error<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    attachment_name: &str,
    before: &FlowInstance<D>,
    step_err: E,
    now_ms: u64,
) -> Result<SubflowDriveOutcome, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    C: SessionCodec<D>,
{
    let escalated = if let Some(local) = &flow.on_error {
        match (local)(ctx, before, &step_err).await {
            Ok(FlowErrorAction::KeepWaiting) => {
                let preserved_kind = before.wait_kind.clone().unwrap_or(WaitKind::Any);
                let remaining_timeout_ms = before
                    .wait_timeout_at_ms
                    .map(|deadline| deadline.saturating_sub(now_ms));
                return pack_child_wait(
                    flow,
                    attachment_name,
                    before.clone(),
                    preserved_kind,
                    remaining_timeout_ms,
                    now_ms,
                );
            }
            Ok(FlowErrorAction::Cancel { reply }) => {
                let primary = flow
                    .on_cancel
                    .as_ref()
                    .map(|hook| (hook)(ctx, before, reply.as_deref()));
                run_terminal_hooks(flow, ctx, before, primary).await?;
                return Ok(SubflowDriveOutcome::Cancelled { reply });
            }
            Ok(FlowErrorAction::Propagate) => step_err,
            Err(err) => err,
        }
    } else {
        step_err
    };

    if let Some(global) = &flow.on_global_error {
        let primary = Some((global)(ctx, before, escalated));
        run_terminal_hooks(flow, ctx, before, primary).await?;
        return Ok(SubflowDriveOutcome::Cancelled { reply: None });
    }
    if let Some(exit) = &flow.on_exit {
        let _ = (exit)(ctx, before).await;
    }
    Err(FlowError::Step(escalated))
}

fn enter_subflow_state<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    instance: &mut FlowInstance<D>,
    sub: &SubflowAttachment<D, Ctx, E>,
    args: &Value,
    now_ms: u64,
) -> Result<(), FlowError<E>>
where
    C: SessionCodec<D>,
{
    let saved_parent_data = flow
        .codec()
        .encode(&instance.data)
        .map_err(FlowCodecError::DataCodec)?;
    let child_data = (sub.map_args)(instance, args).map_err(FlowError::Subflow)?;
    let saved_history = mem::take(&mut instance.history);
    instance.call_stack.push(CallFrame {
        flow_name: flow.name.clone(),
        return_step: sub.return_step.clone(),
        saved_data: saved_parent_data,
        subflow_id: sub.name.clone(),
        saved_history,
    });
    instance.subflow_state = Some(SubflowRuntimeState {
        subflow_name: sub.name.clone(),
        child_step: sub.runner.initial_step_wire().to_owned(),
        child_data,
        child_data_version: sub.runner.data_version(),
        child_history: Vec::new(),
        child_scratch: StepScratch::default(),
        child_parallel_state: None,
        child_parallel_results: BTreeMap::new(),
        child_call_stack: Vec::new(),
        child_subflow_state: None,
        child_entered: false,
        child_created_at_ms: Some(now_ms),
        child_wait_kind: None,
        child_wait_timeout_at_ms: None,
    });
    instance.scratch.clear_all();
    instance.wait_kind = None;
    instance.wait_timeout_at_ms = None;
    instance.updated_at_ms = now_ms;
    Ok(())
}

enum ChildLoopControl<D> {
    Continue(Box<FlowInstance<D>>),
    Return(SubflowDriveOutcome),
}

async fn drive_nested_child_subflow<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    attachment_name: &str,
    inst: FlowInstance<D>,
    nested_state: SubflowRuntimeState,
    now_ms: u64,
    step_guard: Option<&StepGuardFactory<'_>>,
) -> Result<ChildLoopControl<D>, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    C: SessionCodec<D>,
{
    let nested_name = nested_state.subflow_name.clone();
    let Some(nested_sub) = flow.find_subflow_by_attachment_name(&nested_name) else {
        return Err(FlowError::Subflow(format!(
            "unknown subflow `{nested_name}`"
        )));
    };
    let mut before_nested = inst.clone();
    before_nested.subflow_state = Some(nested_state.clone());

    let nested_outcome = match nested_sub
        .runner
        .drive(
            ctx,
            SubflowDriveInput {
                bot_key: &inst.bot_key,
                session_key: &inst.session_key,
                instance_id: &inst.instance_id,
                state: nested_state,
                now_ms,
                step_guard,
            },
        )
        .await
    {
        Ok(outcome) => outcome,
        Err(FlowError::Step(step_err)) => {
            let outcome = handle_child_step_error(
                flow,
                ctx,
                attachment_name,
                &before_nested,
                step_err,
                now_ms,
            )
            .await?;
            return Ok(ChildLoopControl::Return(outcome));
        }
        Err(other) => return Err(other),
    };

    settle_nested_child_outcome(
        flow,
        ctx,
        attachment_name,
        nested_sub,
        inst,
        nested_outcome,
        now_ms,
    )
    .await
}

async fn settle_nested_child_outcome<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    attachment_name: &str,
    nested_sub: &SubflowAttachment<D, Ctx, E>,
    mut inst: FlowInstance<D>,
    nested_outcome: SubflowDriveOutcome,
    now_ms: u64,
) -> Result<ChildLoopControl<D>, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    C: SessionCodec<D>,
{
    match nested_outcome {
        SubflowDriveOutcome::Waiting {
            mut state,
            wait_kind,
            timeout_ms,
        } => {
            state.subflow_name.clone_from(&nested_sub.name);
            inst.subflow_state = Some(*state);
            inst.wait_kind = Some(wait_kind.clone());
            inst.wait_timeout_at_ms = timeout_ms.map(|ms| now_ms.saturating_add(ms));
            let packed =
                pack_child_wait(flow, attachment_name, inst, wait_kind, timeout_ms, now_ms)?;
            Ok(ChildLoopControl::Return(packed))
        }
        SubflowDriveOutcome::Completed { result } => {
            let frame = inst.call_stack.pop().ok_or_else(|| {
                FlowError::Subflow(format!(
                    "missing call frame for subflow `{}`",
                    nested_sub.name
                ))
            })?;
            inst.history = frame.saved_history;
            (nested_sub.map_result)(&mut inst, result).map_err(FlowError::Subflow)?;
            inst.step = frame.return_step;
            clear_step_transition(&mut inst);
            Ok(ChildLoopControl::Continue(Box::new(inst)))
        }
        SubflowDriveOutcome::Cancelled { reply } => {
            let primary = flow
                .on_cancel
                .as_ref()
                .map(|hook| (hook)(ctx, &inst, reply.as_deref()));
            run_terminal_hooks(flow, ctx, &inst, primary).await?;
            Ok(ChildLoopControl::Return(SubflowDriveOutcome::Cancelled {
                reply,
            }))
        }
        SubflowDriveOutcome::Exited => {
            run_terminal_hooks(flow, ctx, &inst, None).await?;
            Ok(ChildLoopControl::Return(SubflowDriveOutcome::Exited))
        }
        SubflowDriveOutcome::TimedOut => {
            let primary = flow.on_timeout.as_ref().map(|hook| (hook)(ctx, &inst));
            run_terminal_hooks(flow, ctx, &inst, primary).await?;
            Ok(ChildLoopControl::Return(SubflowDriveOutcome::TimedOut))
        }
    }
}

async fn drive_child_steps_loop<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    attachment_name: &str,
    mut inst: FlowInstance<D>,
    now_ms: u64,
    step_guard: Option<&StepGuardFactory<'_>>,
) -> Result<SubflowDriveOutcome, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Serialize + Send + 'static,
    C: SessionCodec<D>,
{
    for _ in 0..MAX_STEP_HOPS {
        if let Some(nested_state) = inst.subflow_state.take() {
            match drive_nested_child_subflow(
                flow,
                ctx,
                attachment_name,
                inst,
                nested_state,
                now_ms,
                step_guard,
            )
            .await?
            {
                ChildLoopControl::Continue(next) => {
                    inst = *next;
                    continue;
                }
                ChildLoopControl::Return(outcome) => return Ok(outcome),
            }
        }
        if let Some(target) = flow.resolve_conditional(&inst) {
            target.step_wire_name().clone_into(&mut inst.step);
            inst.scratch.clear_all();
            inst.wait_kind = None;
            inst.wait_timeout_at_ms = None;
            continue;
        }
        if let Some(spec) = flow.parallels.get(&inst.step) {
            start_parallel_in_place(&mut inst, spec.steps.clone(), spec.join_step.clone());
            continue;
        }
        if let Some(sub) = flow.find_subflow_by_trigger(&inst.step) {
            if let Some(leave_hook) = &flow.on_flow_leave {
                let before = inst.clone();
                match (leave_hook)(ctx, inst).await {
                    Ok(updated) => inst = updated,
                    Err(err) => {
                        return handle_child_step_error(
                            flow,
                            ctx,
                            attachment_name,
                            &before,
                            err,
                            now_ms,
                        )
                        .await;
                    }
                }
            }
            enter_subflow_state(flow, &mut inst, sub, &Value::Null, now_ms)?;
            continue;
        }

        let Some(entry) = flow.steps.get(&inst.step) else {
            return Err(FlowError::UnknownStep(inst.step.clone()));
        };

        let before_step = inst.clone();
        let StepDecision { action, instance } =
            match execute_single_step_entry(flow, entry, ctx, inst, step_guard).await {
                Ok(decision) => decision,
                Err(FlowError::Step(step_err)) => {
                    return handle_child_step_error(
                        flow,
                        ctx,
                        attachment_name,
                        &before_step,
                        step_err,
                        now_ms,
                    )
                    .await;
                }
                Err(other) => return Err(other),
            };

        match apply_child_action(flow, ctx, attachment_name, instance, action, now_ms).await? {
            ChildLoopControl::Continue(next) => inst = *next,
            ChildLoopControl::Return(outcome) => return Ok(outcome),
        }
    }
    Err(FlowError::TransitionLoop {
        max_hops: MAX_STEP_HOPS,
    })
}

async fn apply_child_action<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    attachment_name: &str,
    mut inst: FlowInstance<D>,
    action: FlowAction<Step, Out>,
    now_ms: u64,
) -> Result<ChildLoopControl<D>, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Serialize + Send + 'static,
    C: SessionCodec<D>,
{
    match action {
        FlowAction::Wait { kind, timeout_ms } => {
            inst.wait_kind = Some(kind.clone());
            inst.wait_timeout_at_ms = timeout_ms.map(|ms| now_ms.saturating_add(ms));
            let packed = pack_child_wait(flow, attachment_name, inst, kind, timeout_ms, now_ms)?;
            Ok(ChildLoopControl::Return(packed))
        }
        FlowAction::Next(next_step) => {
            apply_next_in_place(flow, &mut inst, next_step.step_wire_name())?;
            Ok(ChildLoopControl::Continue(Box::new(inst)))
        }
        FlowAction::Jump(target) => {
            apply_jump_in_place(flow, &mut inst, target.step_wire_name())?;
            Ok(ChildLoopControl::Continue(Box::new(inst)))
        }
        FlowAction::ResetTo(target) => {
            apply_reset_in_place(flow, &mut inst, target.step_wire_name())?;
            Ok(ChildLoopControl::Continue(Box::new(inst)))
        }
        FlowAction::Back => {
            if let Some(prev) = pop_non_routing_history(flow, &mut inst.history) {
                inst.step = prev;
                clear_step_transition(&mut inst);
                return Ok(ChildLoopControl::Continue(Box::new(inst)));
            }
            let preserved_kind = inst.wait_kind.clone().unwrap_or(WaitKind::Any);
            let remaining_timeout_ms = inst
                .wait_timeout_at_ms
                .map(|deadline| deadline.saturating_sub(now_ms));
            let packed = pack_child_wait(
                flow,
                attachment_name,
                inst,
                preserved_kind,
                remaining_timeout_ms,
                now_ms,
            )?;
            Ok(ChildLoopControl::Return(packed))
        }
        FlowAction::EnterSubflow { name, args } => {
            enter_nested_subflow_action(flow, ctx, attachment_name, inst, &name, &args, now_ms)
                .await
        }
        FlowAction::StartParallel { steps, join_at } => {
            let branch_wires = validate_parallel_targets(flow, steps, &join_at)?;
            start_parallel_in_place(&mut inst, branch_wires, join_at.step_wire_name().to_owned());
            Ok(ChildLoopControl::Continue(Box::new(inst)))
        }
        FlowAction::CompleteParallelStep { step, result } => {
            advance_parallel_in_place(&mut inst, step.step_wire_name(), result)?;
            if !flow.is_known_step(&inst.step) {
                return Err(FlowError::UnknownStep(inst.step.clone()));
            }
            Ok(ChildLoopControl::Continue(Box::new(inst)))
        }
        FlowAction::Complete(out) => finish_child_complete(flow, ctx, &inst, out).await,
        FlowAction::ReturnFromSubflow(val) => {
            run_terminal_hooks(flow, ctx, &inst, None).await?;
            Ok(ChildLoopControl::Return(SubflowDriveOutcome::Completed {
                result: val,
            }))
        }
        FlowAction::Cancel { reply } => {
            let primary = flow
                .on_cancel
                .as_ref()
                .map(|hook| (hook)(ctx, &inst, reply.as_deref()));
            run_terminal_hooks(flow, ctx, &inst, primary).await?;
            Ok(ChildLoopControl::Return(SubflowDriveOutcome::Cancelled {
                reply,
            }))
        }
        FlowAction::Exit(_) => {
            run_terminal_hooks(flow, ctx, &inst, None).await?;
            Ok(ChildLoopControl::Return(SubflowDriveOutcome::Exited))
        }
        FlowAction::Fail(message) => Err(FlowError::Render(message)),
    }
}

async fn finish_child_complete<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    inst: &FlowInstance<D>,
    out: Out,
) -> Result<ChildLoopControl<D>, FlowError<E>>
where
    Out: Serialize,
{
    let result = serde_json::to_value(&out).map_err(|err| FlowError::Subflow(err.to_string()))?;
    let primary = flow
        .on_complete
        .as_ref()
        .map(|hook| (hook)(ctx, inst, &out));
    run_terminal_hooks(flow, ctx, inst, primary).await?;
    Ok(ChildLoopControl::Return(SubflowDriveOutcome::Completed {
        result,
    }))
}

async fn enter_nested_subflow_action<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    ctx: &Ctx,
    attachment_name: &str,
    mut inst: FlowInstance<D>,
    name: &str,
    args: &Value,
    now_ms: u64,
) -> Result<ChildLoopControl<D>, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
    C: SessionCodec<D>,
{
    let Some(sub) = flow.find_subflow_for_enter(name) else {
        return Err(FlowError::Subflow(format!("unknown subflow `{name}`")));
    };
    if let Some(leave_hook) = &flow.on_flow_leave {
        let before = inst.clone();
        match (leave_hook)(ctx, inst).await {
            Ok(updated) => inst = updated,
            Err(err) => {
                let out = handle_child_step_error(flow, ctx, attachment_name, &before, err, now_ms)
                    .await?;
                return Ok(ChildLoopControl::Return(out));
            }
        }
    }
    enter_subflow_state(flow, &mut inst, sub, args, now_ms)?;
    Ok(ChildLoopControl::Continue(Box::new(inst)))
}

fn apply_next_in_place<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    instance: &mut FlowInstance<D>,
    next_wire: &str,
) -> Result<(), FlowError<E>> {
    if !flow.is_known_step(next_wire) {
        return Err(FlowError::UnknownStep(next_wire.to_owned()));
    }
    let prev = instance.step.clone();
    instance.history.push(prev);
    next_wire.clone_into(&mut instance.step);
    clear_step_transition(instance);
    Ok(())
}

fn apply_jump_in_place<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    instance: &mut FlowInstance<D>,
    next_wire: &str,
) -> Result<(), FlowError<E>> {
    if !flow.is_known_step(next_wire) {
        return Err(FlowError::UnknownStep(next_wire.to_owned()));
    }
    next_wire.clone_into(&mut instance.step);
    clear_step_transition(instance);
    Ok(())
}

fn apply_reset_in_place<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    instance: &mut FlowInstance<D>,
    next_wire: &str,
) -> Result<(), FlowError<E>> {
    if !flow.is_known_step(next_wire) {
        return Err(FlowError::UnknownStep(next_wire.to_owned()));
    }
    instance.history.clear();
    instance.call_stack.clear();
    instance.parallel_state = None;
    instance.parallel_results.clear();
    next_wire.clone_into(&mut instance.step);
    clear_step_transition(instance);
    Ok(())
}

fn clear_step_transition<D>(instance: &mut FlowInstance<D>) {
    instance.scratch.clear_all();
    instance.wait_kind = None;
    instance.wait_timeout_at_ms = None;
}

fn validate_parallel_targets<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    steps: Vec<Step>,
    join_at: &Step,
) -> Result<Vec<String>, FlowError<E>>
where
    Step: StepId,
{
    let mut branch_wires = Vec::with_capacity(steps.len());
    for step in steps {
        let wire = step.step_wire_name();
        if !flow.is_known_step(wire) {
            return Err(FlowError::UnknownStep(wire.to_owned()));
        }
        branch_wires.push(wire.to_owned());
    }
    let join_wire = join_at.step_wire_name();
    if !flow.is_known_step(join_wire) {
        return Err(FlowError::UnknownStep(join_wire.to_owned()));
    }
    Ok(branch_wires)
}

async fn execute_step_parts<Step, D, Ctx, E, Out>(
    composed_handler: &StepHandlerFn<Step, D, Ctx, E, Out>,
    on_enter: Option<&MutLifecycleHookFn<D, Ctx, E>>,
    on_exit: Option<&MutLifecycleHookFn<D, Ctx, E>>,
    routing_steps: &BTreeSet<String>,
    ctx: &Ctx,
    mut inst: FlowInstance<D>,
) -> Result<StepDecision<Step, D, Out>, E>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
{
    if let Some(enter) = on_enter {
        inst = (enter)(ctx, inst).await?;
    }

    let decision = (composed_handler)(ctx, inst).await?;

    // `AC-D3.4`: Entering `Wait` or hitting `Back` at beginning MUST NOT fire `on_step_exit`!
    let should_fire_exit = match &decision.action {
        FlowAction::Wait { .. } => false,
        FlowAction::Back => decision
            .instance
            .history
            .iter()
            .any(|step| !routing_steps.contains(step)),
        _ => true,
    };
    if should_fire_exit && let Some(exit) = on_exit {
        let updated = (exit)(ctx, decision.instance).await?;
        return Ok(StepDecision {
            action: decision.action,
            instance: updated,
        });
    }
    Ok(decision)
}

async fn execute_single_step_entry<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    entry: &StepEntry<Step, D, Ctx, E, Out>,
    ctx: &Ctx,
    inst: FlowInstance<D>,
    step_guard: Option<&StepGuardFactory<'_>>,
) -> Result<StepDecision<Step, D, Out>, FlowError<E>>
where
    Step: StepId,
    D: Clone + Send + Sync + 'static,
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    Out: Send + 'static,
{
    let wire_step = inst.step.clone();
    let guard = step_guard.map(|make_guard| make_guard());
    let outcome = execute_step_parts(
        &entry.composed_handler,
        entry.on_enter.as_ref(),
        entry.on_exit.as_ref(),
        &flow.routing_steps,
        ctx,
        inst,
    )
    .await;
    let violated = guard
        .as_ref()
        .is_some_and(PersistentStepGuard::take_violation);
    drop(guard);
    if violated {
        return Err(FlowError::ShortWaitInPersistentStep {
            flow_name: flow.name.clone(),
            step: wire_step,
        });
    }
    outcome.map_err(FlowError::Step)
}

fn pop_non_routing_history<Step, D, Ctx, E, Out, C>(
    flow: &Flow<Step, D, Ctx, E, Out, C>,
    history: &mut Vec<String>,
) -> Option<String> {
    while let Some(step) = history.pop() {
        if !flow.is_routing_step(&step) {
            return Some(step);
        }
    }
    None
}

fn start_parallel_in_place<D>(
    instance: &mut FlowInstance<D>,
    branch_wires: Vec<String>,
    join_step: String,
) {
    instance.parallel_results.clear();
    let Some(first) = branch_wires.first().cloned() else {
        instance.step = join_step;
        clear_step_transition(instance);
        return;
    };
    instance.parallel_state = Some(ParallelState {
        pending_steps: branch_wires,
        completed_steps: Vec::new(),
        results: BTreeMap::new(),
        join_step,
    });
    instance.step = first;
    clear_step_transition(instance);
}

fn advance_parallel_in_place<D, E>(
    instance: &mut FlowInstance<D>,
    completed_wire: &str,
    result: Value,
) -> Result<(), FlowError<E>> {
    let Some(mut parallel) = instance.parallel_state.take() else {
        return Err(FlowError::Subflow(format!(
            "CompleteParallelStep `{completed_wire}` emitted without an active parallel_state"
        )));
    };
    parallel.pending_steps.retain(|s| s != completed_wire);
    parallel.completed_steps.push(completed_wire.to_owned());
    parallel.results.insert(completed_wire.to_owned(), result);

    if let Some(next_branch) = parallel.pending_steps.first().cloned() {
        instance.parallel_state = Some(parallel);
        instance.step = next_branch;
    } else {
        instance.step = parallel.join_step;
        instance.parallel_results = parallel.results;
    }
    clear_step_transition(instance);
    Ok(())
}

/// Session scope identifying one flow owner `(bot_key, session_key)`.
#[derive(Clone, Copy)]
pub(crate) struct FlowTarget<'a> {
    pub(crate) bot_key: &'a str,
    pub(crate) session_key: &'a str,
}

#[derive(Clone, Copy)]
enum WriteFence {
    Replace,
    MustBeAbsent,
    Version(Version),
}

/// Execution driver pairing a [`FlowStore`] and deterministic [`Clock`] (`D2`, `D3`).
pub struct FlowEngine<S, Cl> {
    store: S,
    clock: Cl,
    next_instance_seq: AtomicU64,
}

impl<S, Cl> fmt::Debug for FlowEngine<S, Cl> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlowEngine").finish_non_exhaustive()
    }
}

impl<S, Cl> FlowEngine<S, Cl> {
    /// Create a flow engine backed by `store` and `clock`.
    pub const fn new(store: S, clock: Cl) -> Self {
        Self {
            store,
            clock,
            next_instance_seq: AtomicU64::new(1),
        }
    }

    /// Borrow the underlying [`FlowStore`].
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// Borrow the [`Clock`].
    pub const fn clock(&self) -> &Cl {
        &self.clock
    }
}

impl<S: FlowStore, Cl: Clock> FlowEngine<S, Cl> {
    /// Load and decode the currently active [`FlowInstance`], if any.
    pub async fn load<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Option<FlowInstance<D>>, FlowError<E>>
    where
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(bot_key, session_key, flow.name())
            .await?
        else {
            return Ok(None);
        };
        let instance = decode_instance(&stored.bytes, flow.codec())?;
        Ok(Some(instance))
    }

    /// Start a fresh flow instance with `initial_data` (replacing any prior instance).
    pub async fn start<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
        initial_data: D,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        self.start_inner(
            flow,
            ctx,
            FlowTarget {
                bot_key,
                session_key,
            },
            initial_data,
            WriteFence::Replace,
            None,
        )
        .await
    }

    pub(crate) async fn start_with_guard<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        target: FlowTarget<'_>,
        initial_data: D,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        self.start_inner(
            flow,
            ctx,
            target,
            initial_data,
            WriteFence::Replace,
            step_guard,
        )
        .await
    }

    pub(crate) async fn start_if_absent_with_guard<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        target: FlowTarget<'_>,
        initial_data: D,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        self.start_inner(
            flow,
            ctx,
            target,
            initial_data,
            WriteFence::MustBeAbsent,
            step_guard,
        )
        .await
    }

    async fn start_inner<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        target: FlowTarget<'_>,
        initial_data: D,
        fence: WriteFence,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        let now = self.clock.now_ms();
        let seq = self.next_instance_seq.fetch_add(1, Ordering::Relaxed);
        let instance_id = format!(
            "{}:{}:{}:{now}:{seq}",
            flow.name(),
            target.bot_key,
            target.session_key
        );
        let mut instance = FlowInstance::new(
            instance_id,
            flow.name(),
            target.bot_key,
            target.session_key,
            C::CURRENT_VERSION,
            flow.initial_step_wire(),
            initial_data,
            now,
            flow.ttl_ms(),
        );

        if let Some(enter_hook) = &flow.on_flow_enter {
            let before = instance.clone();
            match (enter_hook)(ctx, instance).await {
                Ok(updated) => instance = updated,
                Err(err) => {
                    return self.handle_step_error(flow, ctx, &before, fence, err).await;
                }
            }
        }

        Box::pin(self.drive_steps(flow, ctx, instance, fence, step_guard)).await
    }

    /// Re-run the currently active step with [`WaitInput::Pending`] without resetting data
    /// or history (`AC-D3.1`, `D4` `refresh`).
    ///
    /// Returns `Ok(None)` if no instance is active. If the active instance has expired,
    /// cleans it up and returns `Ok(Some(FlowOutcome::TimedOut { .. }))`.
    pub async fn refresh<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Option<FlowOutcome<Step, Out>>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        self.refresh_with_guard(
            flow,
            ctx,
            FlowTarget {
                bot_key,
                session_key,
            },
            None,
        )
        .await
    }

    pub(crate) async fn refresh_with_guard<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        target: FlowTarget<'_>,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<Option<FlowOutcome<Step, Out>>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(target.bot_key, target.session_key, flow.name())
            .await?
        else {
            return Ok(None);
        };
        let mut instance = decode_instance(&stored.bytes, flow.codec())?;
        let now = self.clock.now_ms();
        let fence = WriteFence::Version(stored.version);
        if instance.is_expired(now) {
            let outcome = self.finish_timeout(flow, ctx, &instance, fence).await?;
            return Ok(Some(outcome));
        }

        if let Some(sub) = &mut instance.subflow_state {
            sub.innermost_scratch_mut().clear_input();
        } else {
            instance.scratch.clear_input();
        }
        instance.updated_at_ms = now;
        let outcome = self
            .drive_steps(flow, ctx, instance, fence, step_guard)
            .await?;
        Ok(Some(outcome))
    }

    /// Expire and delete the active instance if logically expired at `clock.now_ms()`.
    ///
    /// Returns `Ok(true)` if an expired instance was cleaned up (or was already cleaned up
    /// concurrently), `Ok(false)` otherwise.
    pub async fn expire_if_expired<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
    ) -> Result<bool, FlowError<E>>
    where
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(bot_key, session_key, flow.name())
            .await?
        else {
            return Ok(false);
        };
        let instance = decode_instance(&stored.bytes, flow.codec())?;
        if !instance.is_expired(self.clock.now_ms()) {
            return Ok(false);
        }
        match self
            .finish_timeout(flow, ctx, &instance, WriteFence::Version(stored.version))
            .await
        {
            Ok(_) | Err(FlowError::Conflict) => Ok(true),
            Err(err) => Err(err),
        }
    }

    /// Deliver `input` with `delivery_id` to an active flow instance (`AC-D2.2`, `AC-D2.4`).
    pub async fn resume<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
        delivery_id: impl Into<String>,
        input: WaitInput,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        self.resume_with_guard(
            flow,
            ctx,
            FlowTarget {
                bot_key,
                session_key,
            },
            delivery_id,
            input,
            None,
        )
        .await
    }

    pub(crate) async fn resume_with_guard<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        target: FlowTarget<'_>,
        delivery_id: impl Into<String>,
        input: WaitInput,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(target.bot_key, target.session_key, flow.name())
            .await?
        else {
            return Ok(FlowOutcome::Ignored);
        };
        let mut instance = decode_instance(&stored.bytes, flow.codec())?;
        let now = self.clock.now_ms();
        let fence = WriteFence::Version(stored.version);

        // Check dual-deadline logical expiration (`AC-D2.4`): delete BEFORE `on_timeout`.
        if instance.is_expired(now) {
            return self.finish_timeout(flow, ctx, &instance, fence).await;
        }

        let delivery_id = delivery_id.into();
        if instance.has_seen_delivery(&delivery_id) {
            return Ok(FlowOutcome::Duplicate { delivery_id });
        }

        let Some(wait_kind) = &instance.wait_kind else {
            return Ok(FlowOutcome::Ignored);
        };
        if !wait_kind.accepts(&input) {
            return Ok(FlowOutcome::Ignored);
        }

        instance.record_delivery(delivery_id);
        if let Some(sub) = &mut instance.subflow_state {
            sub.innermost_scratch_mut().input = input;
        } else {
            instance.scratch.input = input;
        }
        instance.updated_at_ms = now;
        Box::pin(self.drive_steps(flow, ctx, instance, fence, step_guard)).await
    }

    /// Process a scheduled timeout occurrence matching `(expected_instance_id, expected_attempt_token)` (`AC-D2.7`).
    ///
    /// Enforces strict `>` dual-deadline expiration so premature deliveries (including exact
    /// deadline equality) return [`FlowOutcome::StaleTimeout`] without expiring a live flow.
    pub async fn handle_timeout<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
        expected_instance_id: &str,
        expected_attempt_token: &str,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(bot_key, session_key, flow.name())
            .await?
        else {
            return Ok(FlowOutcome::StaleTimeout);
        };
        let instance = decode_instance(&stored.bytes, flow.codec())?;
        if instance.instance_id != expected_instance_id
            || instance.attempt_token != expected_attempt_token
        {
            return Ok(FlowOutcome::StaleTimeout);
        }
        if !instance.is_expired(self.clock.now_ms()) {
            return Ok(FlowOutcome::StaleTimeout);
        }
        match self
            .finish_timeout(flow, ctx, &instance, WriteFence::Version(stored.version))
            .await
        {
            Err(FlowError::Conflict) => Ok(FlowOutcome::StaleTimeout),
            other => other,
        }
    }

    /// Cancel any currently active flow instance for `(bot_key, session_key)` (`AC-D2.5`).
    pub async fn cancel<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
        reply: Option<String>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(bot_key, session_key, flow.name())
            .await?
        else {
            return Ok(FlowOutcome::Ignored);
        };
        let instance = decode_instance(&stored.bytes, flow.codec())?;
        self.finish_cancel(
            flow,
            ctx,
            &instance,
            WriteFence::Version(stored.version),
            reply,
        )
        .await
    }

    /// Delete any active flow instance without running `on_cancel` or `on_exit` hooks (`AC-D3.1`).
    pub async fn cancel_silent(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> Result<bool, FlowStoreError> {
        self.store.delete(bot_key, session_key, flow_name).await
    }

    async fn delete_fenced<D, E>(
        &self,
        instance: &FlowInstance<D>,
        fence: WriteFence,
    ) -> Result<(), FlowError<E>> {
        match fence {
            WriteFence::Version(ver) => {
                let deleted = self
                    .store
                    .delete_if_version(
                        &instance.bot_key,
                        &instance.session_key,
                        &instance.flow_name,
                        ver,
                    )
                    .await?;
                if !deleted {
                    return Err(FlowError::Conflict);
                }
            }
            WriteFence::Replace => {
                let _ = self
                    .store
                    .delete(
                        &instance.bot_key,
                        &instance.session_key,
                        &instance.flow_name,
                    )
                    .await?;
            }
            WriteFence::MustBeAbsent => {}
        }
        Ok(())
    }

    async fn finish_timeout<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        instance: &FlowInstance<D>,
        fence: WriteFence,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.delete_fenced(instance, fence).await?;
        let primary = flow.on_timeout.as_ref().map(|hook| (hook)(ctx, instance));
        run_terminal_hooks(flow, ctx, instance, primary).await?;
        Ok(FlowOutcome::TimedOut {
            instance_id: instance.instance_id.clone(),
        })
    }

    async fn finish_cancel<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        instance: &FlowInstance<D>,
        fence: WriteFence,
        reply: Option<String>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.delete_fenced(instance, fence).await?;
        let primary = flow
            .on_cancel
            .as_ref()
            .map(|hook| (hook)(ctx, instance, reply.as_deref()));
        run_terminal_hooks(flow, ctx, instance, primary).await?;
        Ok(FlowOutcome::Cancelled {
            instance_id: instance.instance_id.clone(),
            reply,
        })
    }

    async fn finish_complete<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        instance: &FlowInstance<D>,
        fence: WriteFence,
        result: Out,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.delete_fenced(instance, fence).await?;
        let primary = flow
            .on_complete
            .as_ref()
            .map(|hook| (hook)(ctx, instance, &result));
        run_terminal_hooks(flow, ctx, instance, primary).await?;
        Ok(FlowOutcome::Completed {
            instance_id: instance.instance_id.clone(),
            result,
        })
    }

    async fn finish_exit<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        instance: &FlowInstance<D>,
        fence: WriteFence,
        result: Option<Out>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.delete_fenced(instance, fence).await?;
        run_terminal_hooks(flow, ctx, instance, None).await?;
        Ok(FlowOutcome::Exited {
            instance_id: instance.instance_id.clone(),
            result,
        })
    }

    async fn handle_step_error<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        persisted_instance: &FlowInstance<D>,
        fence: WriteFence,
        step_err: E,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync,
        C: SessionCodec<D>,
    {
        if let Some(local) = &flow.on_error {
            match (local)(ctx, persisted_instance, &step_err).await {
                Ok(FlowErrorAction::KeepWaiting) => {
                    if let Some(wait_kind) = persisted_instance.wait_kind.clone() {
                        let step = Step::parse_step_wire_name(&persisted_instance.step)
                            .ok_or_else(|| {
                                FlowError::UnknownStep(persisted_instance.step.clone())
                            })?;
                        return Ok(FlowOutcome::Waiting {
                            instance_id: persisted_instance.instance_id.clone(),
                            step,
                            wait_kind,
                            attempt_token: persisted_instance.attempt_token.clone(),
                        });
                    }
                    let now = self.clock.now_ms();
                    return self
                        .park_waiting(
                            flow,
                            persisted_instance.clone(),
                            fence,
                            WaitKind::Any,
                            None,
                            now,
                        )
                        .await;
                }
                Ok(FlowErrorAction::Cancel { reply }) => {
                    return self
                        .finish_cancel(flow, ctx, persisted_instance, fence, reply)
                        .await;
                }
                Ok(FlowErrorAction::Propagate) => {
                    return self
                        .delete_and_escalate_error(flow, ctx, persisted_instance, fence, step_err)
                        .await;
                }
                Err(escalated) => {
                    return self
                        .delete_and_escalate_error(flow, ctx, persisted_instance, fence, escalated)
                        .await;
                }
            }
        }

        self.delete_and_escalate_error(flow, ctx, persisted_instance, fence, step_err)
            .await
    }

    async fn delete_and_escalate_error<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        persisted_instance: &FlowInstance<D>,
        fence: WriteFence,
        err: E,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.delete_fenced(persisted_instance, fence).await?;
        if let Some(global) = &flow.on_global_error {
            let primary = Some((global)(ctx, persisted_instance, err));
            run_terminal_hooks(flow, ctx, persisted_instance, primary).await?;
            return Ok(FlowOutcome::Cancelled {
                instance_id: persisted_instance.instance_id.clone(),
                reply: None,
            });
        }
        if let Some(hook) = &flow.on_exit {
            let _ = (hook)(ctx, persisted_instance).await;
        }
        Err(FlowError::Step(err))
    }

    async fn persist_instance<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        instance: &FlowInstance<D>,
        fence: WriteFence,
    ) -> Result<Version, FlowError<E>>
    where
        C: SessionCodec<D>,
    {
        let bytes = encode_instance(instance, flow.codec())?;
        match fence {
            WriteFence::Replace => Ok(self
                .store
                .put_raw(
                    &instance.bot_key,
                    &instance.session_key,
                    &instance.flow_name,
                    &bytes,
                )
                .await?),
            WriteFence::MustBeAbsent => match self
                .store
                .save_raw(
                    &instance.bot_key,
                    &instance.session_key,
                    &instance.flow_name,
                    None,
                    &bytes,
                )
                .await?
            {
                SaveOutcome::Saved(ver) => Ok(ver),
                SaveOutcome::Conflict => Err(FlowError::Conflict),
            },
            WriteFence::Version(ver) => match self
                .store
                .save_raw(
                    &instance.bot_key,
                    &instance.session_key,
                    &instance.flow_name,
                    Some(ver),
                    &bytes,
                )
                .await?
            {
                SaveOutcome::Saved(next_ver) => Ok(next_ver),
                SaveOutcome::Conflict => Err(FlowError::Conflict),
            },
        }
    }

    async fn park_waiting<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        mut instance: FlowInstance<D>,
        fence: WriteFence,
        kind: WaitKind,
        timeout_ms: Option<u64>,
        now: u64,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        C: SessionCodec<D>,
    {
        instance.scratch.clear_input();
        instance.wait_kind = Some(kind.clone());
        let attempt_token = instance.next_attempt_token();
        instance.updated_at_ms = now;
        instance.wait_timeout_at_ms = timeout_ms.map(|ms| now.saturating_add(ms));

        let _ = self.persist_instance(flow, &instance, fence).await?;
        let step = Step::parse_step_wire_name(&instance.step)
            .ok_or_else(|| FlowError::UnknownStep(instance.step.clone()))?;
        Ok(FlowOutcome::Waiting {
            instance_id: instance.instance_id,
            step,
            wait_kind: kind,
            attempt_token,
        })
    }

    async fn enter_subflow<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        mut instance: FlowInstance<D>,
        sub: &SubflowAttachment<D, Ctx, E>,
        args: &Value,
    ) -> Result<FlowInstance<D>, FlowError<E>>
    where
        D: Clone + Send + Sync,
        C: SessionCodec<D>,
    {
        if let Some(leave_hook) = &flow.on_flow_leave {
            instance = (leave_hook)(ctx, instance).await.map_err(FlowError::Step)?;
        }
        let now = self.clock.now_ms();
        enter_subflow_state(flow, &mut instance, sub, args, now)?;
        Ok(instance)
    }

    async fn step_active_subflow<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        mut instance: FlowInstance<D>,
        fence: WriteFence,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<SubflowStepControl<Step, D, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        let Some(sub_state) = instance.subflow_state.take() else {
            return Ok(SubflowStepControl::ContinueParent(Box::new(instance)));
        };
        let sub_name = sub_state.subflow_name.clone();
        let Some(sub) = flow.find_subflow_by_attachment_name(&sub_name) else {
            return Err(FlowError::Subflow(format!("unknown subflow `{sub_name}`")));
        };
        let now = self.clock.now_ms();
        let outcome = sub
            .runner
            .drive(
                ctx,
                SubflowDriveInput {
                    bot_key: &instance.bot_key,
                    session_key: &instance.session_key,
                    instance_id: &instance.instance_id,
                    state: sub_state,
                    now_ms: now,
                    step_guard,
                },
            )
            .await?;

        match outcome {
            SubflowDriveOutcome::Waiting {
                mut state,
                wait_kind,
                timeout_ms,
            } => {
                state.subflow_name = sub_name;
                instance.subflow_state = Some(*state);
                let out = self
                    .park_waiting(flow, instance, fence, wait_kind, timeout_ms, now)
                    .await?;
                Ok(SubflowStepControl::Return(out))
            }
            SubflowDriveOutcome::Completed { result } => {
                let frame = instance.call_stack.pop().ok_or_else(|| {
                    FlowError::Subflow(format!("missing call frame for subflow `{sub_name}`"))
                })?;
                instance.history = frame.saved_history;
                (sub.map_result)(&mut instance, result).map_err(FlowError::Subflow)?;
                instance.step = frame.return_step;
                clear_step_transition(&mut instance);
                instance.updated_at_ms = now;
                Ok(SubflowStepControl::ContinueParent(Box::new(instance)))
            }
            SubflowDriveOutcome::Cancelled { reply } => {
                let out = self
                    .finish_cancel(flow, ctx, &instance, fence, reply)
                    .await?;
                Ok(SubflowStepControl::Return(out))
            }
            SubflowDriveOutcome::Exited => {
                let out = self.finish_exit(flow, ctx, &instance, fence, None).await?;
                Ok(SubflowStepControl::Return(out))
            }
            SubflowDriveOutcome::TimedOut => {
                let out = self.finish_timeout(flow, ctx, &instance, fence).await?;
                Ok(SubflowStepControl::Return(out))
            }
        }
    }

    async fn drive_steps<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        mut instance: FlowInstance<D>,
        fence: WriteFence,
        step_guard: Option<&StepGuardFactory<'_>>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        for _ in 0..MAX_STEP_HOPS {
            if instance.subflow_state.is_some() {
                let before_subflow = instance.clone();
                match self
                    .step_active_subflow(flow, ctx, instance, fence, step_guard)
                    .await
                {
                    Ok(SubflowStepControl::Return(outcome)) => return Ok(outcome),
                    Ok(SubflowStepControl::ContinueParent(inst)) => {
                        instance = *inst;
                        continue;
                    }
                    Err(FlowError::Step(step_err)) => {
                        return self
                            .handle_step_error(flow, ctx, &before_subflow, fence, step_err)
                            .await;
                    }
                    Err(other) => return Err(other),
                }
            }

            // Conditional routing steps never pollute `history` (`AC-D2.3`).
            if let Some(target) = flow.resolve_conditional(&instance) {
                target.step_wire_name().clone_into(&mut instance.step);
                clear_step_transition(&mut instance);
                instance.updated_at_ms = self.clock.now_ms();
                continue;
            }

            if let Some(spec) = flow.parallels.get(&instance.step) {
                start_parallel_in_place(&mut instance, spec.steps.clone(), spec.join_step.clone());
                instance.updated_at_ms = self.clock.now_ms();
                continue;
            }

            if let Some(sub) = flow.find_subflow_by_trigger(&instance.step) {
                let before_leave = instance.clone();
                match self
                    .enter_subflow(flow, ctx, instance, sub, &Value::Null)
                    .await
                {
                    Ok(next_inst) => {
                        instance = next_inst;
                        continue;
                    }
                    Err(FlowError::Step(leave_err)) => {
                        return self
                            .handle_step_error(flow, ctx, &before_leave, fence, leave_err)
                            .await;
                    }
                    Err(other) => return Err(other),
                }
            }

            let Some(entry) = flow.steps.get(&instance.step) else {
                return Err(FlowError::UnknownStep(instance.step.clone()));
            };

            let before_step = instance.clone();
            let StepDecision {
                action,
                instance: updated,
            } = match execute_single_step_entry(flow, entry, ctx, instance, step_guard).await {
                Ok(decision) => decision,
                Err(FlowError::Step(step_err)) => {
                    return self
                        .handle_step_error(flow, ctx, &before_step, fence, step_err)
                        .await;
                }
                Err(other) => return Err(other),
            };
            instance = updated;

            match self
                .apply_parent_action(flow, ctx, instance, &before_step, fence, action)
                .await?
            {
                ParentStepControl::Continue(inst) => instance = *inst,
                ParentStepControl::Return(outcome) => return Ok(outcome),
            }
        }

        Err(FlowError::TransitionLoop {
            max_hops: MAX_STEP_HOPS,
        })
    }

    async fn apply_parent_action<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        mut instance: FlowInstance<D>,
        before_step: &FlowInstance<D>,
        fence: WriteFence,
        action: FlowAction<Step, Out>,
    ) -> Result<ParentStepControl<Step, D, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        let now = self.clock.now_ms();
        match action {
            FlowAction::Wait { kind, timeout_ms } => Ok(ParentStepControl::Return(
                self.park_waiting(flow, instance, fence, kind, timeout_ms, now)
                    .await?,
            )),
            FlowAction::Next(next_step) => {
                apply_next_in_place(flow, &mut instance, next_step.step_wire_name())?;
                instance.updated_at_ms = now;
                Ok(ParentStepControl::Continue(Box::new(instance)))
            }
            FlowAction::Jump(target) => {
                apply_jump_in_place(flow, &mut instance, target.step_wire_name())?;
                instance.updated_at_ms = now;
                Ok(ParentStepControl::Continue(Box::new(instance)))
            }
            FlowAction::ResetTo(target) => {
                apply_reset_in_place(flow, &mut instance, target.step_wire_name())?;
                instance.updated_at_ms = now;
                Ok(ParentStepControl::Continue(Box::new(instance)))
            }
            FlowAction::Back => self.apply_back_action(flow, instance, fence, now).await,
            FlowAction::EnterSubflow { name, args } => {
                let Some(sub) = flow.find_subflow_for_enter(&name) else {
                    return Err(FlowError::Subflow(format!("unknown subflow `{name}`")));
                };
                match self.enter_subflow(flow, ctx, instance, sub, &args).await {
                    Ok(inst) => Ok(ParentStepControl::Continue(Box::new(inst))),
                    Err(FlowError::Step(leave_err)) => Ok(ParentStepControl::Return(
                        self.handle_step_error(flow, ctx, before_step, fence, leave_err)
                            .await?,
                    )),
                    Err(other) => Err(other),
                }
            }
            FlowAction::ReturnFromSubflow(_) => Err(FlowError::Subflow(String::from(
                "ReturnFromSubflow emitted outside a child subflow",
            ))),
            FlowAction::StartParallel { steps, join_at } => {
                let branch_wires = validate_parallel_targets(flow, steps, &join_at)?;
                start_parallel_in_place(
                    &mut instance,
                    branch_wires,
                    join_at.step_wire_name().to_owned(),
                );
                instance.updated_at_ms = now;
                Ok(ParentStepControl::Continue(Box::new(instance)))
            }
            FlowAction::CompleteParallelStep { step, result } => {
                advance_parallel_in_place(&mut instance, step.step_wire_name(), result)?;
                if !flow.is_known_step(&instance.step) {
                    return Err(FlowError::UnknownStep(instance.step.clone()));
                }
                instance.updated_at_ms = now;
                Ok(ParentStepControl::Continue(Box::new(instance)))
            }
            FlowAction::Complete(result) => Ok(ParentStepControl::Return(
                self.finish_complete(flow, ctx, &instance, fence, result)
                    .await?,
            )),
            FlowAction::Cancel { reply } => Ok(ParentStepControl::Return(
                self.finish_cancel(flow, ctx, &instance, fence, reply)
                    .await?,
            )),
            FlowAction::Exit(result) => Ok(ParentStepControl::Return(
                self.finish_exit(flow, ctx, &instance, fence, result)
                    .await?,
            )),
            FlowAction::Fail(message) => Err(FlowError::Render(message)),
        }
    }

    async fn apply_back_action<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        mut instance: FlowInstance<D>,
        fence: WriteFence,
        now: u64,
    ) -> Result<ParentStepControl<Step, D, Out>, FlowError<E>>
    where
        Step: StepId,
        D: Clone + Send + Sync + 'static,
        Ctx: Send + Sync + 'static,
        E: Send + 'static,
        Out: Send + 'static,
        C: SessionCodec<D>,
    {
        if let Some(prev_step) = pop_non_routing_history(flow, &mut instance.history) {
            instance.step = prev_step;
            clear_step_transition(&mut instance);
            instance.updated_at_ms = now;
            return Ok(ParentStepControl::Continue(Box::new(instance)));
        }
        instance.scratch.clear_input();
        instance.updated_at_ms = now;
        let _ = self.persist_instance(flow, &instance, fence).await?;
        let step = Step::parse_step_wire_name(&instance.step)
            .ok_or_else(|| FlowError::UnknownStep(instance.step.clone()))?;
        Ok(ParentStepControl::Return(FlowOutcome::AtBeginning {
            instance_id: instance.instance_id,
            step,
        }))
    }
}

fn build_embedded_child_instance<D, ChildData>(
    parent_inst: &FlowInstance<D>,
    ns_prefix: &str,
    child_wire: &str,
    child_data_version: u32,
    child_data: ChildData,
) -> FlowInstance<ChildData> {
    let mut child_inst = FlowInstance::new(
        parent_inst.instance_id.clone(),
        parent_inst.flow_name.clone(),
        parent_inst.bot_key.clone(),
        parent_inst.session_key.clone(),
        child_data_version,
        child_wire.to_owned(),
        child_data,
        parent_inst.created_at_ms,
        parent_inst.ttl_ms,
    );
    child_inst.envelope_version = parent_inst.envelope_version;
    child_inst.scratch = parent_inst.scratch.clone();
    child_inst.history = parent_inst
        .history
        .iter()
        .map(|step| step.strip_prefix(ns_prefix).unwrap_or(step).to_owned())
        .collect();
    child_inst.call_stack.clone_from(&parent_inst.call_stack);
    child_inst.parallel_state = parent_inst
        .parallel_state
        .as_ref()
        .map(|ps| strip_parallel_state_prefix(ps, ns_prefix));
    child_inst.parallel_results =
        strip_parallel_results_prefix(&parent_inst.parallel_results, ns_prefix);
    child_inst.wait_kind.clone_from(&parent_inst.wait_kind);
    child_inst.attempt_seq = parent_inst.attempt_seq;
    child_inst
        .attempt_token
        .clone_from(&parent_inst.attempt_token);
    child_inst
        .recent_deliveries
        .clone_from(&parent_inst.recent_deliveries);
    child_inst.updated_at_ms = parent_inst.updated_at_ms;
    child_inst.wait_timeout_at_ms = parent_inst.wait_timeout_at_ms;
    child_inst
}

fn strip_parallel_state_prefix(ps: &ParallelState, ns_prefix: &str) -> ParallelState {
    ParallelState {
        pending_steps: ps
            .pending_steps
            .iter()
            .map(|s| s.strip_prefix(ns_prefix).unwrap_or(s).to_owned())
            .collect(),
        completed_steps: ps
            .completed_steps
            .iter()
            .map(|s| s.strip_prefix(ns_prefix).unwrap_or(s).to_owned())
            .collect(),
        results: ps
            .results
            .iter()
            .map(|(k, v)| (k.strip_prefix(ns_prefix).unwrap_or(k).to_owned(), v.clone()))
            .collect(),
        join_step: ps
            .join_step
            .strip_prefix(ns_prefix)
            .unwrap_or(&ps.join_step)
            .to_owned(),
    }
}

fn prefix_parallel_state(ps: ParallelState, ns_prefix: &str) -> ParallelState {
    let prefix_name = |name: String| -> String {
        if name.starts_with(ns_prefix) {
            name
        } else {
            format!("{ns_prefix}{name}")
        }
    };
    ParallelState {
        pending_steps: ps.pending_steps.into_iter().map(prefix_name).collect(),
        completed_steps: ps.completed_steps.into_iter().map(prefix_name).collect(),
        results: ps
            .results
            .into_iter()
            .map(|(k, v)| (prefix_name(k), v))
            .collect(),
        join_step: prefix_name(ps.join_step),
    }
}

fn strip_parallel_results_prefix(
    parent_results: &BTreeMap<String, Value>,
    ns_prefix: &str,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (k, v) in parent_results {
        if let Some(stripped) = k.strip_prefix(ns_prefix) {
            out.insert(stripped.to_owned(), v.clone());
        } else {
            out.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    out
}

fn reflect_embedded_parallel_state<D>(
    parent_inst: &mut FlowInstance<D>,
    child_parallel: Option<ParallelState>,
    ns_prefix: &str,
) {
    match child_parallel {
        Some(ps) => {
            if parent_inst
                .parallel_state
                .as_ref()
                .is_none_or(|orig| orig.join_step.starts_with(ns_prefix))
            {
                parent_inst.parallel_state = Some(prefix_parallel_state(ps, ns_prefix));
            }
        }
        None => {
            if parent_inst
                .parallel_state
                .as_ref()
                .is_some_and(|orig| orig.join_step.starts_with(ns_prefix))
            {
                parent_inst.parallel_state = None;
            }
        }
    }
}

fn reflect_embedded_parallel_results<D>(
    parent_inst: &mut FlowInstance<D>,
    orig_child_results: &BTreeMap<String, Value>,
    updated_child_results: BTreeMap<String, Value>,
    ns_prefix: &str,
) {
    if &updated_child_results == orig_child_results {
        return;
    }
    parent_inst
        .parallel_results
        .retain(|k, _| !k.starts_with(ns_prefix));
    for (k, v) in updated_child_results {
        if parent_inst.parallel_results.contains_key(&k) {
            parent_inst.parallel_results.insert(k, v);
        } else {
            parent_inst
                .parallel_results
                .insert(format!("{ns_prefix}{k}"), v);
        }
    }
}

fn map_embedded_action<ChildStep, ChildOut, D, Out, MapResult>(
    action: FlowAction<ChildStep, ChildOut>,
    ns: &str,
    ret_step: DynStep,
    parent_inst: &mut FlowInstance<D>,
    map_res: &MapResult,
) -> FlowAction<DynStep, Out>
where
    ChildStep: StepId,
    ChildOut: DeserializeOwned,
    MapResult: Fn(&mut D, ChildOut),
{
    match action {
        FlowAction::Wait { kind, timeout_ms } => FlowAction::Wait { kind, timeout_ms },
        FlowAction::Next(s) => {
            FlowAction::Next(DynStep::new(format!("{ns}::{}", s.step_wire_name())))
        }
        FlowAction::Jump(s) => {
            FlowAction::Jump(DynStep::new(format!("{ns}::{}", s.step_wire_name())))
        }
        FlowAction::ResetTo(s) => {
            let prefix = format!("{ns}::");
            parent_inst.history.retain(|h| !h.starts_with(&prefix));
            if parent_inst
                .parallel_state
                .as_ref()
                .is_some_and(|ps| ps.join_step.starts_with(&prefix))
            {
                parent_inst.parallel_state = None;
            }
            parent_inst
                .parallel_results
                .retain(|k, _| !k.starts_with(&prefix));
            FlowAction::Jump(DynStep::new(format!("{ns}::{}", s.step_wire_name())))
        }
        FlowAction::Back => FlowAction::Back,
        FlowAction::Complete(out) => {
            map_res(&mut parent_inst.data, out);
            FlowAction::Next(ret_step)
        }
        FlowAction::Cancel { reply } => FlowAction::Cancel { reply },
        FlowAction::Exit(opt_out) => {
            if let Some(out) = opt_out {
                map_res(&mut parent_inst.data, out);
            }
            FlowAction::Next(ret_step)
        }
        FlowAction::EnterSubflow { name, args } => FlowAction::EnterSubflow { name, args },
        FlowAction::ReturnFromSubflow(val) => {
            if let Ok(typed) = serde_json::from_value::<ChildOut>(val.clone()) {
                map_res(&mut parent_inst.data, typed);
                FlowAction::Next(ret_step)
            } else {
                FlowAction::ReturnFromSubflow(val)
            }
        }
        FlowAction::StartParallel { steps, join_at } => FlowAction::StartParallel {
            steps: steps
                .into_iter()
                .map(|s| DynStep::new(format!("{ns}::{}", s.step_wire_name())))
                .collect(),
            join_at: DynStep::new(format!("{ns}::{}", join_at.step_wire_name())),
        },
        FlowAction::CompleteParallelStep { step, result } => FlowAction::CompleteParallelStep {
            step: DynStep::new(format!("{ns}::{}", step.step_wire_name())),
            result,
        },
        FlowAction::Fail(message) => FlowAction::Fail(message),
    }
}

enum SubflowStepControl<Step, D, Out> {
    Return(FlowOutcome<Step, Out>),
    ContinueParent(Box<FlowInstance<D>>),
}

enum ParentStepControl<Step, D, Out> {
    Continue(Box<FlowInstance<D>>),
    Return(FlowOutcome<Step, Out>),
}
