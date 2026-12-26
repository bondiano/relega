//! Persistent multi-step flows (`D2`) with versioned state, dual deadlines,
//! `S3` operational-key commits, and `MSG5` durable confirm-vs-timeout races.
//!
//! Only serializable data and stable identifiers are written to storage; closures
//! and suspended futures are never serialized.

pub mod durable;
pub mod engine;
pub mod handler;
pub mod instance;
#[cfg(feature = "telegram")]
pub mod plugin;
pub mod step;
pub mod store;

pub use durable::{
    ConfirmAdmitOutcome, ConfirmCommand, DurableFlowDecision, DurableFlowDriver, DurableFlowError,
    DurableFlowSnapshot, FLOW_CONFIRM_CODEC, FLOW_TIMEOUT_CODEC, FLOW_TIMEOUT_HANDLER,
    TimeoutPayload,
};
pub use engine::{
    CancelHookFn, CompleteHookFn, Flow, FlowAction, FlowBuildError, FlowBuilder, FlowEngine,
    FlowError, FlowErrorAction, FlowFuture, FlowOutcome, GlobalErrorHookFn, LifecycleHookFn,
    LocalErrorHookFn, StepDecision, StepHandlerFn,
};
pub use handler::{StepFuture, TextStep, callback_step, message_step};
#[cfg(feature = "telegram")]
pub use instance::canonical_session_key;
pub use instance::{
    CallFrame, FLOW_ENVELOPE_VERSION, FlowCodecError, FlowInstance, JsonCodec, RECENT_DELIVERY_CAP,
    StepScratch, WaitInput, WaitKind, decode_instance, encode_instance,
};
#[cfg(feature = "telegram")]
pub use plugin::FlowPlugin;
pub use relega_macros::FlowStep;
pub use step::FlowStep;
pub use store::{
    FlowStore, FlowStoreError, KvFlowStore, SaveOutcome, StoredFlowRecord, flow_storage_key,
};
