//! File-backed SQLite (`WAL` + verified `PRAGMA synchronous = FULL`) implementation
//! of [`relega_storage::KeyValueStore`] (`S1`) and single-process durable turn host
//! (`S7`, `MSG2`, `MSG3`).

pub mod durable;
pub mod kv;

pub use durable::{CrashPoint, SqliteDurableHost, TurnFailure};
pub use kv::SqliteStore;
