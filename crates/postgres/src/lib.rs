//! PostgreSQL storage backend implementing [`relega_storage::KeyValueStore`] and the
//! multi-record transactional [`relega_storage::DurableHost`] (two-transaction durable
//! turns, outbox delivery, stream subscriptions, schedules, and two-phase checkpoint
//! compaction).
//!
//! Uses a lightweight connection pool built directly on `tokio-postgres` so multiple
//! independent connections can run concurrent CAS, schedules, and durable turns without
//! pulling heavy driver stacks into the minimal Relega dependency graph.

pub mod durable;
pub mod kv;
pub mod memory;
pub mod pool;

pub use durable::{DEFAULT_DURABLE_PREFIX, PgCrashPoint, PostgresDurableHost};
pub use kv::{DEFAULT_KV_TABLE, PostgresKvStore};
pub use memory::{DEFAULT_MEMORY_TABLE, PostgresMemoryStore};
pub use pool::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_CONNECTIONS, DEFAULT_QUERY_TIMEOUT, PgPool, PgPoolConfig,
    PooledClient, StatementCache,
};
