//! File-backed SQLite (`WAL` + verified `PRAGMA synchronous = FULL`) implementation
//! of [`relega_storage::KeyValueStore`] and the single-process transactional
//! [`relega_storage::DurableHost`] (two-transaction durable turns, fenced outbox
//! delivery, resumable stream subscriptions, durable schedules, and guarded compaction).

#[cfg(feature = "tokio")]
pub mod async_durable;
pub mod durable;
pub mod kv;
pub mod memory;

#[cfg(feature = "tokio")]
pub use async_durable::{
    AsyncSqliteDurableHost, DEFAULT_GROUP_COMMIT_MAX_BATCH, DEFAULT_MAX_PENDING_WRITES,
    DEFAULT_READ_POOL_SIZE, GroupCommitConfig,
};
pub use durable::{CrashPoint, SqliteDurableHost, TurnFailure};
pub use kv::SqliteStore;
pub use memory::{DEFAULT_MEMORY_TABLE, SqliteMemoryStore};
