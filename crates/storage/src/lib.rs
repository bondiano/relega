//! Portable storage contracts (`S1`), versioned sessions and shared [`SharedStore`]
//! (`S2`), atomic event reservations and manual replay (`S3`), and deterministic
//! in-memory backends for testing without external database drivers.
//!
//! Concrete database drivers (such as `relega-sqlite`) implement [`KeyValueStore`]
//! outside this crate and run through [`conformance::verify_kv_backend`].

pub mod clock;
pub mod conformance;
pub mod dedup;
pub mod durable;
pub mod kv;
pub mod schedule;
pub mod session;
pub mod workflow;

pub use clock::{Clock, ManualClock, SystemClock};
pub use dedup::{
    DedupError, DedupScope, FailureLog, FailureMode, FailureRecord, LeaseToken, ManualReplayer,
    OperationLedger, ReplayOutcome, ReplayReport, ReservationStore, ReserveOutcome,
};
pub use durable::{
    AdmitOutcome, AdmitRequest, DurableActor, DurableEffectId, DurableError, DurableReceipt,
    EffectStatus, FactSpec, InboxEntry, MemoryDurableHost, OutboxRecord, OutboxSpec,
    ReconcileAction, StreamCheckpoint, StreamEvent, SubscriptionPoll, TurnCommit, TurnCommitKind,
};
pub use kv::{
    BackendErrorKind, CasExpected, CasOutcome, FaultSchedule, FaultyStore, KeyValueStore,
    MemoryStore, NamespacedStore, ScanPage, StorageError, StoredValue, Version,
    validate_table_name,
};
pub use schedule::{
    AdmitDueReport, AdvancePlan, DueOccurrence, LatePolicy, MissedRunPolicy, Recurrence,
    SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord, ScheduleSpec, ScheduledCommandEnvelope,
    compute_advance_plan, decode_missed_policy, encode_missed_policy, format_occurrence_id,
};
pub use session::{
    CodecError, CorruptDataPolicy, EvictStatus, OwnerEpoch, PersistPolicy, ReadFailurePolicy,
    SessionCodec, SessionError, SessionHandle, SessionScope, SharedStore, StoreKey,
    VersionedSessionStore,
};
pub use workflow::{
    CompensationOutcome, CompensationRecord, ExternalSendRecord, ExternalSendStatus,
    PendingCommand, WorkflowDecision, WorkflowMachine, WorkflowState, WorkflowStatus,
};
