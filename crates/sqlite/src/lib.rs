//! File-backed SQLite (`WAL` + verified `PRAGMA synchronous = FULL`) implementation
//! of [`relega_storage::KeyValueStore`] and the single-process transactional
//! [`relega_storage::DurableHost`] (two-transaction durable turns, fenced outbox
//! delivery, resumable stream subscriptions, durable schedules, and guarded compaction).

pub mod durable;
pub mod kv;

pub use durable::{CrashPoint, SqliteDurableHost, TurnFailure};
pub use kv::SqliteStore;
