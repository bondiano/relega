//! PostgreSQL storage backend (`S5`) implementing [`relega_storage::KeyValueStore`]
//! (`S1`–`S4`) and the full multi-record transactional [`relega_storage::DurableHost`]
//! (`S7`, `MSG2`, `MSG3`, `MSG5`, `S8`).
//!
//! Uses a lightweight connection pool built directly on `tokio-postgres` so multiple
//! independent connections can run concurrent CAS, schedules, and durable turns without
//! pulling heavy driver stacks into the minimal Relega dependency graph.

pub mod durable;
pub mod kv;
pub mod pool;

pub use durable::{DEFAULT_DURABLE_PREFIX, PgCrashPoint, PostgresDurableHost};
pub use kv::{DEFAULT_KV_TABLE, PostgresKvStore};
pub use pool::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_MAX_CONNECTIONS, DEFAULT_QUERY_TIMEOUT, PgPool, PgPoolConfig,
    PooledClient,
};
