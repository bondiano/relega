//! Persistent [`Flow`], [`FlowBuilder`], and [`FlowEngine`] execution state machine (`D2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use relega_storage::{Clock, SessionCodec};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::instance::{
    FlowCodecError, FlowInstance, JsonCodec, WaitInput, WaitKind, decode_instance, encode_instance,
};
use crate::step::FlowStep;
use crate::store::{FlowStore, FlowStoreError, SaveOutcome};

const MAX_STEP_HOPS: usize = 64;

/// Boxed async future returned by flow step handlers and lifecycle hooks.
pub type FlowFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Step handler callback receiving borrowed context and owned [`FlowInstance`].
pub type StepHandlerFn<Step, D, Ctx, E, Out> = Arc<
    dyn for<'a> Fn(
            &'a Ctx,
            FlowInstance<D>,
        ) -> FlowFuture<'a, Result<StepDecision<Step, D, Out>, E>>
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

type ConditionPred<D> = Arc<dyn Fn(&FlowInstance<D>) -> bool + Send + Sync>;

struct ConditionalRoute<Step, D> {
    branches: Vec<(ConditionPred<D>, Step)>,
    default: Step,
}

/// Control decision returned by a flow step handler (`AC-D2.2`, `AC-D2.3`).
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Clear `history`, `call_stack`, and `scratch`, and immediately execute `Step`.
    ResetTo(Step),
    /// Return to the previous non-routing step in `history` (or yield `AtBeginning` if empty).
    Back,
    /// Delete the active instance, then run `on_complete` and `on_exit`.
    Complete(Out),
    /// Delete the active instance, then run `on_cancel` (with optional user reply) and `on_exit`.
    Cancel {
        /// Optional user-facing cancellation message.
        reply: Option<String>,
    },
    /// Delete the active instance, then run `on_exit` with an optional exit payload.
    Exit(Option<Out>),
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
        /// Step currently parked on.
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
    /// Two variants of [`FlowStep`] mapped to the same wire name.
    #[error("duplicate step wire name `{0}`")]
    DuplicateWireName(String),
    /// A step handler was registered twice for the same wire name.
    #[error("duplicate step handler for `{0}`")]
    DuplicateStepHandler(String),
    /// Two conditional routes were registered for the same source step.
    #[error("duplicate conditional route from `{0}`")]
    DuplicateConditional(String),
    /// Initial step had neither a step handler nor a conditional route.
    #[error("initial step `{0}` is not registered in this flow")]
    MissingInitialStep(String),
    /// A conditional branch pointed at an unregistered target step.
    #[error("conditional target step `{0}` is not registered in this flow")]
    UnknownConditionalTarget(String),
}

/// Runtime errors produced by [`FlowEngine`].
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
}

/// Builder configuring a persistent [`Flow`].
pub struct FlowBuilder<Step, D, Ctx, E, Out = D, C = JsonCodec<D>> {
    name: String,
    initial_step: Step,
    codec: C,
    steps: BTreeMap<String, StepHandlerFn<Step, D, Ctx, E, Out>>,
    conditionals: BTreeMap<String, ConditionalRoute<Step, D>>,
    duplicate_step: Option<String>,
    duplicate_conditional: Option<String>,
    ttl_ms: Option<u64>,
    on_complete: Option<CompleteHookFn<D, Ctx, E, Out>>,
    on_timeout: Option<LifecycleHookFn<D, Ctx, E>>,
    on_cancel: Option<CancelHookFn<D, Ctx, E>>,
    on_exit: Option<LifecycleHookFn<D, Ctx, E>>,
    on_error: Option<LocalErrorHookFn<D, Ctx, E>>,
    on_global_error: Option<GlobalErrorHookFn<D, Ctx, E>>,
}

impl<Step, D, Ctx, E, Out> Flow<Step, D, Ctx, E, Out, JsonCodec<D>>
where
    Step: FlowStep,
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
    Step: FlowStep,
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
            conditionals: BTreeMap::new(),
            duplicate_step: None,
            duplicate_conditional: None,
            ttl_ms: None,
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
    Step: FlowStep,
    C: SessionCodec<D>,
{
    /// Register an async step handler (closure or built-in `TextStep` / `callback_step` / `message_step`).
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
        let wire = step.wire_name().to_owned();
        if self.steps.insert(wire.clone(), Arc::new(handler)).is_some()
            && self.duplicate_step.is_none()
        {
            self.duplicate_step = Some(wire);
        }
        self
    }

    /// Register a binary conditional routing step (does not pollute `history`, `AC-D2.3`).
    #[must_use]
    pub fn conditional<P>(self, from: Step, predicate: P, if_true: Step, if_false: Step) -> Self
    where
        P: Fn(&FlowInstance<D>) -> bool + Send + Sync + 'static,
    {
        let pred: ConditionPred<D> = Arc::new(predicate);
        self.multi_conditional(from, vec![(pred, if_true)], if_false)
    }

    /// Register a multi-way conditional routing step (does not pollute `history`, `AC-D2.3`).
    #[must_use]
    pub fn multi_conditional(
        mut self,
        from: Step,
        branches: Vec<(ConditionPred<D>, Step)>,
        default: Step,
    ) -> Self {
        let wire = from.wire_name().to_owned();
        let route = ConditionalRoute { branches, default };
        if self.conditionals.insert(wire.clone(), route).is_some()
            && self.duplicate_conditional.is_none()
        {
            self.duplicate_conditional = Some(wire);
        }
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

    /// Validate wire names, targets, and registrations, producing an executable [`Flow`].
    pub fn build(self) -> Result<Flow<Step, D, Ctx, E, Out, C>, FlowBuildError> {
        if self.name.trim().is_empty() || self.name.contains('\0') {
            return Err(FlowBuildError::EmptyFlowName);
        }
        if let Some(dup) = self.duplicate_step {
            return Err(FlowBuildError::DuplicateStepHandler(dup));
        }
        if let Some(dup) = self.duplicate_conditional {
            return Err(FlowBuildError::DuplicateConditional(dup));
        }

        // Validate FlowStep wire names are unique and non-empty even for manual impls.
        let mut unique_wires = BTreeSet::new();
        for &step in Step::ALL_STEPS {
            let wire = step.wire_name();
            if wire.trim().is_empty() || wire.contains('\0') {
                return Err(FlowBuildError::InvalidWireName);
            }
            if !unique_wires.insert(wire) {
                return Err(FlowBuildError::DuplicateWireName(wire.to_owned()));
            }
        }

        let is_registered =
            |wire: &str| self.steps.contains_key(wire) || self.conditionals.contains_key(wire);
        let initial_wire = self.initial_step.wire_name();
        if !is_registered(initial_wire) {
            return Err(FlowBuildError::MissingInitialStep(initial_wire.to_owned()));
        }
        for route in self.conditionals.values() {
            for (_, target) in &route.branches {
                let target_wire = target.wire_name();
                if !is_registered(target_wire) {
                    return Err(FlowBuildError::UnknownConditionalTarget(
                        target_wire.to_owned(),
                    ));
                }
            }
            let default_wire = route.default.wire_name();
            if !is_registered(default_wire) {
                return Err(FlowBuildError::UnknownConditionalTarget(
                    default_wire.to_owned(),
                ));
            }
        }

        Ok(Flow {
            name: self.name,
            initial_step: self.initial_step,
            codec: self.codec,
            steps: self.steps,
            conditionals: self.conditionals,
            ttl_ms: self.ttl_ms,
            on_complete: self.on_complete,
            on_timeout: self.on_timeout,
            on_cancel: self.on_cancel,
            on_exit: self.on_exit,
            on_error: self.on_error,
            on_global_error: self.on_global_error,
        })
    }
}

/// Validated, immutable definition of a persistent flow (`D2`).
pub struct Flow<Step, D, Ctx, E, Out = D, C = JsonCodec<D>> {
    name: String,
    initial_step: Step,
    codec: C,
    steps: BTreeMap<String, StepHandlerFn<Step, D, Ctx, E, Out>>,
    conditionals: BTreeMap<String, ConditionalRoute<Step, D>>,
    ttl_ms: Option<u64>,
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

    /// Configured total flow TTL in milliseconds.
    pub const fn ttl_ms(&self) -> Option<u64> {
        self.ttl_ms
    }

    /// Borrow the flow's data codec.
    pub const fn codec(&self) -> &C {
        &self.codec
    }

    fn resolve_conditional(&self, instance: &FlowInstance<D>) -> Option<Step>
    where
        Step: Copy,
    {
        let route = self.conditionals.get(&instance.step)?;
        for (pred, target) in &route.branches {
            if pred(instance) {
                return Some(*target);
            }
        }
        Some(route.default)
    }
}

/// Execution driver pairing a [`FlowStore`] and deterministic [`Clock`] (`D2`).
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

    /// Start a fresh flow instance with `initial_data` (replacing any expired instance).
    pub async fn start<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        bot_key: &str,
        session_key: &str,
        initial_data: D,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: FlowStep,
        D: Clone + Send + Sync,
        C: SessionCodec<D>,
    {
        let now = self.clock.now_ms();
        let seq = self.next_instance_seq.fetch_add(1, Ordering::Relaxed);
        let instance_id = format!("{}:{bot_key}:{session_key}:{now}:{seq}", flow.name());
        let instance = FlowInstance::new(
            instance_id,
            flow.name(),
            bot_key,
            session_key,
            C::CURRENT_VERSION,
            flow.initial_step().wire_name(),
            initial_data,
            now,
            flow.ttl_ms(),
        );
        let bytes = encode_instance(&instance, flow.codec())?;
        let version = self
            .store
            .put_raw(bot_key, session_key, flow.name(), &bytes)
            .await?;
        self.drive_steps(flow, ctx, instance, Some(version)).await
    }

    /// Deliver `input` with `delivery_id` to an active flow instance (`AC-D2.2`, `AC-D2.4`).
    ///
    /// Checks logical expiration before matching input (deleting the instance before
    /// running `on_timeout`), deduplicates repeated `delivery_id`s, and rejects inputs
    /// incompatible with the active [`WaitKind`].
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
        Step: FlowStep,
        D: Clone + Send + Sync,
        C: SessionCodec<D>,
    {
        let Some(stored) = self
            .store
            .load_raw(bot_key, session_key, flow.name())
            .await?
        else {
            return Ok(FlowOutcome::Ignored);
        };
        let mut instance = decode_instance(&stored.bytes, flow.codec())?;
        let now = self.clock.now_ms();

        // Check dual-deadline logical expiration (`AC-D2.4`): delete BEFORE `on_timeout`.
        if instance.is_expired(now) {
            return self.finish_timeout(flow, ctx, &instance).await;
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
        instance.scratch.input = input;
        instance.updated_at_ms = now;
        self.drive_steps(flow, ctx, instance, Some(stored.version))
            .await
    }

    /// Process a scheduled timeout occurrence matching `(expected_instance_id, expected_attempt_token)` (`AC-D2.7`).
    ///
    /// Stale timeouts whose instance ID or attempt token no longer match the stored
    /// active wait return `Ok(FlowOutcome::StaleTimeout)` without touching the active flow.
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
        Step: FlowStep,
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
        self.finish_timeout(flow, ctx, &instance).await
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
        self.finish_cancel(flow, ctx, &instance, reply).await
    }

    async fn finish_timeout<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        instance: &FlowInstance<D>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        // Delete BEFORE running terminal hooks so hook failure can never resurrect the form (`AC-D2.5`).
        self.store
            .delete(
                &instance.bot_key,
                &instance.session_key,
                &instance.flow_name,
            )
            .await?;
        if let Some(hook) = &flow.on_timeout {
            (hook)(ctx, instance).await.map_err(FlowError::Hook)?;
        }
        if let Some(hook) = &flow.on_exit {
            (hook)(ctx, instance).await.map_err(FlowError::Hook)?;
        }
        Ok(FlowOutcome::TimedOut {
            instance_id: instance.instance_id.clone(),
        })
    }

    async fn finish_cancel<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        instance: &FlowInstance<D>,
        reply: Option<String>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.store
            .delete(
                &instance.bot_key,
                &instance.session_key,
                &instance.flow_name,
            )
            .await?;
        if let Some(hook) = &flow.on_cancel {
            (hook)(ctx, instance, reply.as_deref())
                .await
                .map_err(FlowError::Hook)?;
        }
        if let Some(hook) = &flow.on_exit {
            (hook)(ctx, instance).await.map_err(FlowError::Hook)?;
        }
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
        result: Out,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.store
            .delete(
                &instance.bot_key,
                &instance.session_key,
                &instance.flow_name,
            )
            .await?;
        if let Some(hook) = &flow.on_complete {
            (hook)(ctx, instance, &result)
                .await
                .map_err(FlowError::Hook)?;
        }
        if let Some(hook) = &flow.on_exit {
            (hook)(ctx, instance).await.map_err(FlowError::Hook)?;
        }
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
        result: Option<Out>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.store
            .delete(
                &instance.bot_key,
                &instance.session_key,
                &instance.flow_name,
            )
            .await?;
        if let Some(hook) = &flow.on_exit {
            (hook)(ctx, instance).await.map_err(FlowError::Hook)?;
        }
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
        step_err: E,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: FlowStep,
    {
        if let Some(local) = &flow.on_error {
            match (local)(ctx, persisted_instance, &step_err).await {
                Ok(FlowErrorAction::KeepWaiting) => {
                    let step = Step::from_wire_name(&persisted_instance.step)
                        .ok_or_else(|| FlowError::UnknownStep(persisted_instance.step.clone()))?;
                    let wait_kind = persisted_instance
                        .wait_kind
                        .clone()
                        .unwrap_or(WaitKind::Any);
                    return Ok(FlowOutcome::Waiting {
                        instance_id: persisted_instance.instance_id.clone(),
                        step,
                        wait_kind,
                        attempt_token: persisted_instance.attempt_token.clone(),
                    });
                }
                Ok(FlowErrorAction::Cancel { reply }) => {
                    return self
                        .finish_cancel(flow, ctx, persisted_instance, reply)
                        .await;
                }
                Ok(FlowErrorAction::Propagate) => {
                    return self
                        .delete_and_escalate_error(flow, ctx, persisted_instance, step_err)
                        .await;
                }
                Err(escalated) => {
                    return self
                        .delete_and_escalate_error(flow, ctx, persisted_instance, escalated)
                        .await;
                }
            }
        }

        // Unhandled step error without local `on_error`: auto-cancel & delete BEFORE
        // escalating to the global error handler (`AC-D2.5`).
        self.delete_and_escalate_error(flow, ctx, persisted_instance, step_err)
            .await
    }

    async fn delete_and_escalate_error<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        persisted_instance: &FlowInstance<D>,
        err: E,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>> {
        self.store
            .delete(
                &persisted_instance.bot_key,
                &persisted_instance.session_key,
                &persisted_instance.flow_name,
            )
            .await?;
        if let Some(global) = &flow.on_global_error {
            (global)(ctx, persisted_instance, err)
                .await
                .map_err(FlowError::Hook)?;
            return Ok(FlowOutcome::Cancelled {
                instance_id: persisted_instance.instance_id.clone(),
                reply: None,
            });
        }
        Err(FlowError::Step(err))
    }

    async fn persist_instance<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        instance: &FlowInstance<D>,
        expected_version: Option<relega_storage::Version>,
    ) -> Result<relega_storage::Version, FlowError<E>>
    where
        Step: FlowStep,
        C: SessionCodec<D>,
    {
        let bytes = encode_instance(instance, flow.codec())?;
        match self
            .store
            .save_raw(
                &instance.bot_key,
                &instance.session_key,
                &instance.flow_name,
                expected_version,
                &bytes,
            )
            .await?
        {
            SaveOutcome::Saved(ver) => Ok(ver),
            SaveOutcome::Conflict => Err(FlowError::Conflict),
        }
    }

    async fn park_waiting<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        mut instance: FlowInstance<D>,
        expected_version: Option<relega_storage::Version>,
        kind: WaitKind,
        timeout_ms: Option<u64>,
        now: u64,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: FlowStep,
        C: SessionCodec<D>,
    {
        // Re-waiting on a step clears the prior answer (`AC-D2.2`) while
        // keeping attempt counters and `created_at_ms` intact (`AC-D2.4`).
        instance.scratch.clear_input();
        instance.wait_kind = Some(kind.clone());
        let attempt_token = instance.next_attempt_token();
        instance.updated_at_ms = now;
        instance.wait_timeout_at_ms = timeout_ms.map(|ms| now.saturating_add(ms));

        let _ = self
            .persist_instance(flow, &instance, expected_version)
            .await?;
        let step = Step::from_wire_name(&instance.step)
            .ok_or_else(|| FlowError::UnknownStep(instance.step.clone()))?;
        Ok(FlowOutcome::Waiting {
            instance_id: instance.instance_id,
            step,
            wait_kind: kind,
            attempt_token,
        })
    }

    async fn drive_steps<Step, D, Ctx, E, Out, C>(
        &self,
        flow: &Flow<Step, D, Ctx, E, Out, C>,
        ctx: &Ctx,
        mut instance: FlowInstance<D>,
        mut expected_version: Option<relega_storage::Version>,
    ) -> Result<FlowOutcome<Step, Out>, FlowError<E>>
    where
        Step: FlowStep,
        D: Clone + Send + Sync,
        C: SessionCodec<D>,
    {
        for _ in 0..MAX_STEP_HOPS {
            // Conditional routing steps never pollute `history` (`AC-D2.3`).
            if let Some(target) = flow.resolve_conditional(&instance) {
                target.wire_name().clone_into(&mut instance.step);
                instance.scratch.clear_all();
                instance.updated_at_ms = self.clock.now_ms();
                continue;
            }

            let Some(handler) = flow.steps.get(&instance.step) else {
                return Err(FlowError::UnknownStep(instance.step.clone()));
            };

            let before_step = instance.clone();
            let decision = match (handler)(ctx, instance).await {
                Ok(decision) => decision,
                Err(step_err) => {
                    return self
                        .handle_step_error(flow, ctx, &before_step, step_err)
                        .await;
                }
            };

            let StepDecision {
                action,
                instance: updated,
            } = decision;
            instance = updated;
            let now = self.clock.now_ms();

            match action {
                FlowAction::Wait { kind, timeout_ms } => {
                    return self
                        .park_waiting(flow, instance, expected_version, kind, timeout_ms, now)
                        .await;
                }
                FlowAction::Next(next_step) => {
                    let prev_wire = instance.step.clone();
                    instance.history.push(prev_wire);
                    next_step.wire_name().clone_into(&mut instance.step);
                    instance.scratch.clear_all();
                    instance.wait_kind = None;
                    instance.wait_timeout_at_ms = None;
                    instance.updated_at_ms = now;
                    expected_version = Some(
                        self.persist_instance(flow, &instance, expected_version)
                            .await?,
                    );
                }
                FlowAction::ResetTo(target) => {
                    // Hard reset clears history, call stack, and scratch (`AC-D2.3`).
                    instance.history.clear();
                    instance.call_stack.clear();
                    instance.scratch.clear_all();
                    target.wire_name().clone_into(&mut instance.step);
                    instance.wait_kind = None;
                    instance.wait_timeout_at_ms = None;
                    instance.updated_at_ms = now;
                    expected_version = Some(
                        self.persist_instance(flow, &instance, expected_version)
                            .await?,
                    );
                }
                FlowAction::Back => {
                    if let Some(prev_step) = instance.history.pop() {
                        instance.step = prev_step;
                        instance.scratch.clear_all();
                        instance.wait_kind = None;
                        instance.wait_timeout_at_ms = None;
                        instance.updated_at_ms = now;
                        expected_version = Some(
                            self.persist_instance(flow, &instance, expected_version)
                                .await?,
                        );
                        continue;
                    }

                    // Empty history: stay on current step with zero index error (`AC-D2.3`).
                    instance.scratch.clear_input();
                    instance.updated_at_ms = now;
                    let _ = self
                        .persist_instance(flow, &instance, expected_version)
                        .await?;
                    let step = Step::from_wire_name(&instance.step)
                        .ok_or_else(|| FlowError::UnknownStep(instance.step.clone()))?;
                    return Ok(FlowOutcome::AtBeginning {
                        instance_id: instance.instance_id,
                        step,
                    });
                }
                FlowAction::Complete(result) => {
                    return self.finish_complete(flow, ctx, &instance, result).await;
                }
                FlowAction::Cancel { reply } => {
                    return self.finish_cancel(flow, ctx, &instance, reply).await;
                }
                FlowAction::Exit(result) => {
                    return self.finish_exit(flow, ctx, &instance, result).await;
                }
            }
        }

        Err(FlowError::TransitionLoop {
            max_hops: MAX_STEP_HOPS,
        })
    }
}
