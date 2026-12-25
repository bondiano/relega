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
pub mod session;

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
pub use session::{
    CodecError, CorruptDataPolicy, EvictStatus, OwnerEpoch, PersistPolicy, ReadFailurePolicy,
    SessionCodec, SessionError, SessionHandle, SessionScope, SharedStore, StoreKey,
    VersionedSessionStore,
};
