//! File-backed SQLite (`WAL` + verified `PRAGMA synchronous = FULL`) implementation
//! of [`relega_storage::KeyValueStore`] (`S1`) and single-process durable turn host (`S7`).

pub mod kv;

pub use kv::SqliteStore;
