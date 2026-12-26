//! Persistent sequential and conditional flow composition (`AC-D3.4`).
//!
//! Composed flows run their child stages as persisted subflows so intermediate
//! `Wait` steps and process restarts resume cleanly without skipping stages.

use std::sync::Arc;

use relega_storage::SessionCodec;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{Flow, FlowBuildError, FlowBuilder, FlowFuture, StepDecision};
use crate::instance::FlowInstance;
use crate::step::{DynStep, StepId};

type AttachSeqFn<Ctx, E> = Box<
    dyn FnOnce(
        FlowBuilder<DynStep, ComposedState, Ctx, E, Vec<Value>>,
        String,
        DynStep,
        DynStep,
    ) -> FlowBuilder<DynStep, ComposedState, Ctx, E, Vec<Value>>,
>;

type AttachCondFn<Ctx, E> = Box<
    dyn FnOnce(
        FlowBuilder<DynStep, ComposedState, Ctx, E, Value>,
        String,
        DynStep,
        DynStep,
    ) -> FlowBuilder<DynStep, ComposedState, Ctx, E, Value>,
>;

/// Type-erased persistent stage used by [`compose_sequential`] and [`compose_conditional`].
pub struct ComposedStage<Ctx, E> {
    name: String,
    attach_seq: AttachSeqFn<Ctx, E>,
    attach_cond: AttachCondFn<Ctx, E>,
}

/// Persisted state carried by a sequentially or conditionally composed flow.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ComposedState {
    /// Initial seed value supplied when the composed flow starts.
    pub seed: Value,
    /// Outputs collected from completed stages in execution order.
    pub outputs: Vec<Value>,
}

impl ComposedState {
    /// Create initial composed state from a JSON seed value.
    #[must_use]
    pub const fn new(seed: Value) -> Self {
        Self {
            seed,
            outputs: Vec::new(),
        }
    }

    /// Borrow the output of the most recently completed stage, if any.
    #[must_use]
    pub fn last_output(&self) -> Option<&Value> {
        self.outputs.last()
    }
}

impl<Ctx, E> ComposedStage<Ctx, E>
where
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Wrap any typed persistent [`Flow`] as a composable stage (`AC-D3.4`).
    ///
    /// `build_initial` derives the stage's initial data from the composed state
    /// (`seed` and all prior stage `outputs`).
    pub fn new<Step, D, Out, C, F>(
        flow: Arc<Flow<Step, D, Ctx, E, Out, C>>,
        build_initial: F,
    ) -> Self
    where
        Step: StepId,
        D: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
        Out: Serialize + DeserializeOwned + Send + Sync + 'static,
        C: SessionCodec<D> + 'static,
        F: Fn(&ComposedState) -> D + Send + Sync + 'static,
    {
        let stage_name = flow.name().to_owned();
        let build_initial = Arc::new(build_initial);
        let flow_cond = Arc::clone(&flow);
        let init_cond = Arc::clone(&build_initial);

        Self {
            name: stage_name,
            attach_seq: Box::new(move |builder, attach_name, trigger_step, return_step| {
                builder.subflow(
                    attach_name,
                    trigger_step,
                    return_step,
                    flow,
                    move |parent: &FlowInstance<ComposedState>, _args| build_initial(&parent.data),
                    move |parent: &mut FlowInstance<ComposedState>, out: Out| {
                        let encoded = serde_json::to_value(out).unwrap_or(Value::Null);
                        parent.data.outputs.push(encoded);
                    },
                )
            }),
            attach_cond: Box::new(move |builder, branch_name, trigger_step, return_step| {
                builder.subflow(
                    branch_name,
                    trigger_step,
                    return_step,
                    flow_cond,
                    move |parent: &FlowInstance<ComposedState>, _args| init_cond(&parent.data),
                    move |parent: &mut FlowInstance<ComposedState>, out: Out| {
                        let encoded = serde_json::to_value(out).unwrap_or(Value::Null);
                        parent.data.outputs.push(encoded);
                    },
                )
            }),
        }
    }

    /// Name of the underlying stage flow.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Compose `stages` into a single persistent sequential [`Flow`] (`AC-D3.4`).
///
/// Stage `i + 1` starts only after stage `i` completes (including across `Wait`
/// steps and process restarts). Completing the final stage finishes the composed
/// flow with the ordered `Vec<Value>` of stage outputs.
pub fn compose_sequential<Ctx, E>(
    name: impl Into<String>,
    stages: Vec<ComposedStage<Ctx, E>>,
) -> Result<Flow<DynStep, ComposedState, Ctx, E, Vec<Value>>, FlowBuildError>
where
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
{
    let finish_step = DynStep::new("__seq_finish");
    if stages.is_empty() {
        return Flow::builder(name, finish_step.clone())
            .step(finish_step, |_ctx, inst: FlowInstance<ComposedState>| {
                Box::pin(async move {
                    let outputs = inst.data.outputs.clone();
                    Ok(StepDecision::complete(inst, outputs))
                })
                    as FlowFuture<'_, Result<StepDecision<DynStep, ComposedState, Vec<Value>>, E>>
            })
            .build();
    }

    let stage_count = stages.len();
    let mut builder = Flow::builder(name, DynStep::new("stage_0"));
    for (idx, stage) in stages.into_iter().enumerate() {
        let attach_name = format!("stage_{idx}_{}", stage.name());
        let trigger = DynStep::new(format!("stage_{idx}"));
        let next = if idx + 1 < stage_count {
            DynStep::new(format!("stage_{}", idx + 1))
        } else {
            finish_step.clone()
        };
        builder = (stage.attach_seq)(builder, attach_name, trigger, next);
    }

    builder
        .step(finish_step, |_ctx, inst: FlowInstance<ComposedState>| {
            Box::pin(async move {
                let outputs = inst.data.outputs.clone();
                Ok(StepDecision::complete(inst, outputs))
            })
                as FlowFuture<'_, Result<StepDecision<DynStep, ComposedState, Vec<Value>>, E>>
        })
        .build()
}

/// Compose two persistent flows behind a runtime `predicate` evaluated on initial state (`AC-D3.4`).
///
/// The chosen branch executes persistently (including `Wait` steps and restarts) and
/// finishes the composed flow with the branch's serialized output.
pub fn compose_conditional<Ctx, E, P>(
    name: impl Into<String>,
    predicate: P,
    if_true: ComposedStage<Ctx, E>,
    if_false: ComposedStage<Ctx, E>,
) -> Result<Flow<DynStep, ComposedState, Ctx, E, Value>, FlowBuildError>
where
    Ctx: Send + Sync + 'static,
    E: Send + 'static,
    P: Fn(&ComposedState) -> bool + Send + Sync + 'static,
{
    let route_step = DynStep::new("__cond_route");
    let true_step = DynStep::new("__cond_true");
    let false_step = DynStep::new("__cond_false");
    let finish_step = DynStep::new("__cond_finish");

    let builder = Flow::builder(name, route_step.clone()).conditional(
        route_step,
        move |inst: &FlowInstance<ComposedState>| predicate(&inst.data),
        true_step.clone(),
        false_step.clone(),
    );
    let builder = (if_true.attach_cond)(
        builder,
        String::from("branch_true"),
        true_step,
        finish_step.clone(),
    );
    let builder = (if_false.attach_cond)(
        builder,
        String::from("branch_false"),
        false_step,
        finish_step.clone(),
    );

    builder
        .step(finish_step, |_ctx, inst: FlowInstance<ComposedState>| {
            Box::pin(async move {
                let result = inst.data.outputs.last().cloned().unwrap_or(Value::Null);
                Ok(StepDecision::complete(inst, result))
            }) as FlowFuture<'_, Result<StepDecision<DynStep, ComposedState, Value>, E>>
        })
        .build()
}
