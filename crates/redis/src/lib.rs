//! Redis and Valkey key-value storage backend implementing [`relega_storage::KeyValueStore`].
//!
//! Features:
//! - Native server-enforced millisecond TTL (`PX`), with explicit clearing on overwrite.
//! - Atomic Lua compare-and-set storing an 8-byte big-endian version header alongside raw
//!   value bytes (zero 53-bit Lua float overflow, zero TTL extension on conflict, and
//!   atomic zero-TTL deletion for `ReservationStore::release`).
//! - Native `SCAN` pagination with opaque server cursors, glob-metacharacter escaping,
//!   strict literal prefix post-filtering, and automatic reconnect / timeout categorization.

pub mod kv;

pub use kv::{RedisConfig, RedisKvStore, escape_redis_glob};
