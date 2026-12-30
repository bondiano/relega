//! Redis and Valkey storage backend implementing [`relega_storage::KeyValueStore`] and
//! [`relega_storage::DurableHost`].
//!
//! Features:
//! - Native server-enforced millisecond TTL (`PX`), with explicit clearing on overwrite.
//! - Atomic Lua compare-and-set storing an 8-byte big-endian version header alongside raw
//!   value bytes (zero 53-bit Lua float overflow, zero TTL extension on conflict, and
//!   atomic zero-TTL deletion for `ReservationStore::release`).
//! - Full [`relega_storage::DurableHost`] parity via [`RedisDurableHost`]: two-transaction
//!   durable turns, owner-epoch fencing, pre-send outbox claiming with `Unknown` blocking,
//!   resumable stream subscriptions, CRC32-verified two-phase compaction, and atomic
//!   durable schedules (`admit_due_msg5` / `claim_due_s4`).
//! - Native `SCAN` pagination with opaque server cursors, glob-metacharacter escaping,
//!   strict literal prefix post-filtering, and automatic reconnect / timeout categorization.

pub mod durable;
pub mod kv;

pub use durable::RedisDurableHost;
pub use kv::{RedisConfig, RedisKvStore, escape_redis_glob};
