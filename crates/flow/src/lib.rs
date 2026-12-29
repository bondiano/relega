//! Persistent multi-step flows with versioned state, dual deadlines,
//! operational-key commits, durable confirm-vs-timeout races, multi-flow
//! registry, composition, hooks, middleware, subflows, and sequential fork/join.
//!
//! Only serializable data and stable identifiers are written to storage; closures
//! and suspended futures are never serialized.

pub mod bg;
pub mod compose;
#[cfg(feature = "dialog")]
pub mod dialog;
#[cfg(feature = "discord-dialog")]
pub mod discord_dialog;
pub mod durable;
pub mod durable_machine;
pub mod engine;
pub mod handler;
pub mod instance;
#[cfg(feature = "telegram")]
pub mod plugin;
pub mod registry;
pub mod step;
pub mod store;
pub mod widgets;

pub use bg::{
    BgDialogCommand, BgDialogOp, BgDialogResult, BgError, BgFuture, BgMailboxTarget, BgManager,
    BgUpdateMode, apply_json_merge_patch,
};
pub use compose::{ComposedStage, ComposedState, compose_conditional, compose_sequential};
pub use durable::{
    ConfirmAdmitOutcome, ConfirmCommand, DurableFlowDecision, DurableFlowDriver, DurableFlowError,
    DurableFlowSnapshot, FLOW_CONFIRM_CODEC, FLOW_INSTALL_CODEC, FLOW_TIMEOUT_CODEC,
    FLOW_TIMEOUT_HANDLER, TimeoutPayload,
};
pub use durable_machine::{
    DurableInput, DurableMachine, DurableMachineCtx, DurableMachineError, DurableMachineRunner,
    MachineFuture, MachineStep, MachineTurnReport, NoopStepBarrier, StepBarrier, StepLookup,
};
pub use engine::{
    CancelHookFn, CompleteHookFn, ConditionPred, DeclaredTarget, DeclaredTransition, Flow,
    FlowAction, FlowBuildError, FlowBuilder, FlowEngine, FlowError, FlowErrorAction, FlowFuture,
    FlowGraphMetadata, FlowOutcome, GlobalErrorHookFn, LifecycleHookFn, LocalErrorHookFn,
    MutLifecycleHookFn, ParallelTriggerSpec, StepDecision, StepHandlerFn, StepMiddlewareFn,
};
pub use handler::{StepFuture, TextStep, callback_step, message_step};
#[cfg(feature = "telegram")]
pub use instance::canonical_session_key;
pub use instance::{
    CallFrame, EnvelopeHeader, FLOW_ENVELOPE_VERSION, FlowCodecError, FlowInstance, JsonCodec,
    ParallelState, RECENT_DELIVERY_CAP, StepScratch, SubflowRuntimeState, WaitInput, WaitKind,
    decode_instance, encode_instance,
};
#[cfg(feature = "telegram")]
pub use plugin::FlowPlugin;
pub use registry::{
    CallbackFilterFn, DispatchOutcome, FlowRegistry, FlowTrigger, OrphanCallbackHandlerFn,
    ReentryPolicy,
};
#[cfg(feature = "telegram")]
pub use registry::{FlowRegistryPlugin, TelegramFlowCtx};
#[cfg(feature = "telegram")]
pub use relega_core::command::{BotCommands, CommandOutcome, CommandTrigger};
#[cfg(feature = "telegram")]
pub use relega_macros::BotCommands;
#[cfg(feature = "discord-dialog")]
pub use relega_macros::discord_dialog;
#[cfg(feature = "dialog")]
pub use relega_macros::{DialogForm, RadioChoice, dialog};
pub use relega_macros::{FlowStep, durable_dialog, durable_flow};
pub use step::{DynStep, FlowStep, StepId};
pub use store::{
    DynFlowStore, FlowStore, FlowStoreError, KvFlowStore, SaveOutcome, StoredFlowRecord,
    flow_storage_key,
};
pub use widgets::{
    CustomWidgetEventFn, CustomWidgetRenderFn, ParsedWidgetAction, PortableButtonStyle,
    PortableSelectItem, PortableSelectMenu, PortableWidget, PortableWidgetButton,
    PortableWidgetLabels, PortableWidgetOutcome, PortableWidgetSet, PortableWidgetStore,
    PortableWidgetView, encode_portable_widget_action, parse_portable_widget_action,
};
