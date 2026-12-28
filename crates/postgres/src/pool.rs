//! Lightweight `tokio-postgres` connection pool with bounded concurrency, timeouts,
//! optional TLS connectors, health-checked checkout, and driver error tracking.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::io::{Error as IoError, ErrorKind as IoErrorKind};
use std::mem;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_storage::{BackendErrorKind, StorageError};
use tokio::spawn;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use tokio_postgres::error::SqlState;
use tokio_postgres::tls::{MakeTlsConnect, TlsConnect};
use tokio_postgres::{Client, Error as PgError, NoTls, Socket, Statement, Transaction, connect};

/// Maximum cached prepared statements retained per pooled PostgreSQL connection.
const MAX_CACHED_STATEMENTS_PER_CONN: usize = 256;

/// Default timeout for establishing a new PostgreSQL connection.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Default timeout applied to checkout health probes and per-statement execution.
pub const DEFAULT_QUERY_TIMEOUT: Duration = Duration::from_secs(5);
/// Default maximum concurrent PostgreSQL connections in a [`PgPool`].
pub const DEFAULT_MAX_CONNECTIONS: usize = 8;

type DialFuture = Pin<Box<dyn Future<Output = Result<Client, StorageError>> + Send>>;
type DialFn =
    Arc<dyn Fn(&str, Duration, Duration, Arc<Mutex<Option<String>>>) -> DialFuture + Send + Sync>;

/// Configuration for [`PgPool`].
#[derive(Clone)]
pub struct PgPoolConfig {
    /// PostgreSQL connection string (credentials are redacted in [`fmt::Debug`]).
    pub url: String,
    /// Maximum concurrent connections checked out from the pool.
    pub max_connections: usize,
    /// Maximum time allowed to establish a TCP + PostgreSQL startup connection.
    pub connect_timeout: Duration,
    /// Maximum time allowed for checkout health checks and server-side statement execution.
    pub query_timeout: Duration,
}

impl PgPoolConfig {
    /// Build a pool configuration targeting `url` with safe 5-second timeouts and 8 max connections.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            query_timeout: DEFAULT_QUERY_TIMEOUT,
        }
    }

    /// Override maximum concurrent pool connections (clamped to at least 1).
    #[must_use]
    pub fn with_max_connections(mut self, max_connections: usize) -> Self {
        self.max_connections = max_connections.max(1);
        self
    }

    /// Override connection and query/health-check timeouts.
    #[must_use]
    pub const fn with_timeouts(
        mut self,
        connect_timeout: Duration,
        query_timeout: Duration,
    ) -> Self {
        self.connect_timeout = connect_timeout;
        self.query_timeout = query_timeout;
        self
    }
}

impl fmt::Debug for PgPoolConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgPoolConfig")
            .field("url", &redact_url(&self.url))
            .field("max_connections", &self.max_connections)
            .field("connect_timeout", &self.connect_timeout)
            .field("query_timeout", &self.query_timeout)
            .finish()
    }
}

/// Lightweight async PostgreSQL connection pool built directly on `tokio-postgres`.
#[derive(Clone)]
pub struct PgPool {
    inner: Arc<PgPoolInner>,
}

struct CachedClient {
    client: Client,
    statements: HashMap<String, Statement>,
}

/// Per-connection prepared statement cache paired with a [`Transaction`].
pub struct StatementCache<'a> {
    map: &'a mut HashMap<String, Statement>,
}

impl StatementCache<'_> {
    /// Prepare `sql` on `tx` once per pooled connection and reuse the cached [`Statement`].
    pub async fn prepare(&mut self, tx: &Transaction<'_>, sql: &str) -> Result<Statement, PgError> {
        if let Some(stmt) = self.map.get(sql) {
            return Ok(stmt.clone());
        }
        let stmt = tx.prepare(sql).await?;
        if self.map.len() < MAX_CACHED_STATEMENTS_PER_CONN {
            self.map.insert(sql.to_owned(), stmt.clone());
        }
        Ok(stmt)
    }

    /// Number of cached prepared statements currently stored for this connection.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether no prepared statements have been cached yet on this connection.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

struct PgPoolInner {
    url: String,
    connect_timeout: Duration,
    query_timeout: Duration,
    permits: Arc<Semaphore>,
    idle: Mutex<Vec<CachedClient>>,
    last_driver_error: Arc<Mutex<Option<String>>>,
    dialer: DialFn,
}

impl fmt::Debug for PgPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgPool")
            .field("url", &redact_url(&self.inner.url))
            .field("connect_timeout", &self.inner.connect_timeout)
            .field("query_timeout", &self.inner.query_timeout)
            .finish_non_exhaustive()
    }
}

/// Checked-out PostgreSQL client returned to [`PgPool`] automatically on drop,
/// retaining its per-connection prepared statement cache across checkouts.
pub struct PooledClient {
    pool: Arc<PgPoolInner>,
    client: Option<Client>,
    statements: HashMap<String, Statement>,
    _permit: OwnedSemaphorePermit,
}

impl PooledClient {
    /// Prepare `sql` once on this connection and reuse the cached [`Statement`] across calls.
    pub async fn prepare_cached(&mut self, sql: &str) -> Result<Statement, PgError> {
        if let Some(stmt) = self.statements.get(sql) {
            return Ok(stmt.clone());
        }
        let stmt = self
            .client
            .as_ref()
            .expect("pooled client present")
            .prepare(sql)
            .await?;
        if self.statements.len() < MAX_CACHED_STATEMENTS_PER_CONN {
            self.statements.insert(sql.to_owned(), stmt.clone());
        }
        Ok(stmt)
    }

    /// Begin a transaction while simultaneously borrowing this connection's [`StatementCache`].
    pub async fn transaction_with_cache(
        &mut self,
    ) -> Result<(Transaction<'_>, StatementCache<'_>), PgError> {
        let tx = self
            .client
            .as_mut()
            .expect("pooled client present")
            .transaction()
            .await?;
        Ok((
            tx,
            StatementCache {
                map: &mut self.statements,
            },
        ))
    }

    /// Number of prepared statements currently cached on this pooled connection.
    #[must_use]
    pub fn cached_statement_count(&self) -> usize {
        self.statements.len()
    }
}

impl fmt::Debug for PooledClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PooledClient")
            .field("cached_statements", &self.statements.len())
            .finish_non_exhaustive()
    }
}

impl Deref for PooledClient {
    type Target = Client;

    fn deref(&self) -> &Self::Target {
        self.client.as_ref().expect("pooled client present")
    }
}

impl DerefMut for PooledClient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.client.as_mut().expect("pooled client present")
    }
}

impl Drop for PooledClient {
    fn drop(&mut self) {
        if let Some(client) = self.client.take()
            && !client.is_closed()
        {
            let statements = mem::take(&mut self.statements);
            let mut idle = self
                .pool
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            idle.push(CachedClient { client, statements });
        }
    }
}

impl PgPool {
    /// Open a PostgreSQL pool against `url` bounded to `max_connections` concurrent clients
    /// using safe default timeouts and plaintext (`NoTls`) transport.
    ///
    /// Performs an initial connection check so unreachable servers fail immediately.
    pub async fn connect(
        url: impl Into<String>,
        max_connections: usize,
    ) -> Result<Self, StorageError> {
        let config = PgPoolConfig::new(url).with_max_connections(max_connections);
        Self::connect_with_config(config).await
    }

    /// Open a PostgreSQL pool using an explicit [`PgPoolConfig`] with plaintext (`NoTls`)
    /// transport.
    pub async fn connect_with_config(config: PgPoolConfig) -> Result<Self, StorageError> {
        Self::connect_with_tls(config, NoTls).await
    }

    /// Open a PostgreSQL pool using an explicit [`PgPoolConfig`] and TLS connector
    /// (for example `tokio_postgres_rustls::MakeRustlsConnect` or `NoTls`).
    pub async fn connect_with_tls<T>(config: PgPoolConfig, tls: T) -> Result<Self, StorageError>
    where
        T: MakeTlsConnect<Socket> + Clone + Send + Sync + 'static,
        T::Stream: Send + 'static,
        T::TlsConnect: Send,
        <T::TlsConnect as TlsConnect<Socket>>::Future: Send,
    {
        let cap = config.max_connections.max(1);
        let last_driver_error = Arc::new(Mutex::new(None));
        let dialer: DialFn = Arc::new(move |url, connect_t, query_t, err_slot| {
            let url = url.to_owned();
            let tls = tls.clone();
            Box::pin(async move { dial_with_tls(&url, tls, connect_t, query_t, err_slot).await })
        });
        let first = (dialer)(
            &config.url,
            config.connect_timeout,
            config.query_timeout,
            Arc::clone(&last_driver_error),
        )
        .await?;
        let inner = Arc::new(PgPoolInner {
            url: config.url,
            connect_timeout: config.connect_timeout,
            query_timeout: config.query_timeout,
            permits: Arc::new(Semaphore::new(cap)),
            idle: Mutex::new(vec![CachedClient {
                client: first,
                statements: HashMap::new(),
            }]),
            last_driver_error,
            dialer,
        });
        Ok(Self { inner })
    }

    /// Configured query and checkout health-probe timeout.
    pub fn query_timeout(&self) -> Duration {
        self.inner.query_timeout
    }

    /// Most recent background connection-driver error recorded by this pool, if any.
    pub fn last_driver_error(&self) -> Option<String> {
        self.inner
            .last_driver_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Checkout a live [`PooledClient`], validating idle connections and transparently
    /// dialing a replacement when PostgreSQL restarted or closed an idle socket.
    pub async fn checkout(&self) -> Result<PooledClient, StorageError> {
        let permit = Arc::clone(&self.inner.permits)
            .acquire_owned()
            .await
            .map_err(|_| {
                StorageError::backend(BackendErrorKind::Unavailable, "PostgreSQL pool closed")
            })?;

        loop {
            let candidate = {
                let mut idle = self
                    .inner
                    .idle
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let mut found = None;
                while let Some(c) = idle.pop() {
                    if !c.client.is_closed() {
                        found = Some(c);
                        break;
                    }
                }
                found
            };

            let Some(cached) = candidate else {
                break;
            };

            if is_client_healthy(&cached.client, self.inner.query_timeout).await {
                return Ok(PooledClient {
                    pool: Arc::clone(&self.inner),
                    client: Some(cached.client),
                    statements: cached.statements,
                    _permit: permit,
                });
            }
            // Stale or severed idle connection: drop it and try the next idle client or dial fresh.
        }

        let client = (self.inner.dialer)(
            &self.inner.url,
            self.inner.connect_timeout,
            self.inner.query_timeout,
            Arc::clone(&self.inner.last_driver_error),
        )
        .await?;
        Ok(PooledClient {
            pool: Arc::clone(&self.inner),
            client: Some(client),
            statements: HashMap::new(),
            _permit: permit,
        })
    }

    /// Dial an independent dedicated connection outside the idle cache (useful for
    /// multi-connection concurrency tests).
    pub async fn dial_dedicated(&self) -> Result<Client, StorageError> {
        (self.inner.dialer)(
            &self.inner.url,
            self.inner.connect_timeout,
            self.inner.query_timeout,
            Arc::clone(&self.inner.last_driver_error),
        )
        .await
    }
}

async fn is_client_healthy(client: &Client, query_timeout: Duration) -> bool {
    if client.is_closed() {
        return false;
    }
    matches!(
        timeout(query_timeout, client.simple_query("SELECT 1")).await,
        Ok(Ok(_))
    )
}

async fn dial_with_tls<T>(
    url: &str,
    tls: T,
    connect_timeout: Duration,
    query_timeout: Duration,
    last_driver_error: Arc<Mutex<Option<String>>>,
) -> Result<Client, StorageError>
where
    T: MakeTlsConnect<Socket>,
    T::Stream: Send + 'static,
{
    let (client, connection) = timeout(connect_timeout, connect(url, tls))
        .await
        .map_err(|_| {
            StorageError::backend(
                BackendErrorKind::Unavailable,
                "timed out connecting to PostgreSQL",
            )
        })?
        .map_err(map_pg_err)?;

    let _driver = spawn(async move {
        if let Err(err) = connection.await {
            let mut slot = last_driver_error
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = Some(err.to_string());
        }
    });

    if !query_timeout.is_zero() {
        let ms = u64::try_from(query_timeout.as_millis())
            .unwrap_or(u64::MAX)
            .clamp(1, i32::MAX as u64);
        let stmt = format!("SET statement_timeout = {ms}");
        timeout(query_timeout, client.batch_execute(&stmt))
            .await
            .map_err(|_| {
                StorageError::backend(
                    BackendErrorKind::Unavailable,
                    "timed out configuring PostgreSQL statement_timeout",
                )
            })?
            .map_err(map_pg_err)?;
    }

    Ok(client)
}

/// Map a `tokio-postgres` error into a categorized [`StorageError`] without leaking credentials.
#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as Result::map_err callback"
)]
pub fn map_pg_err(err: PgError) -> StorageError {
    if err.is_closed() {
        return StorageError::backend(
            BackendErrorKind::Unavailable,
            "PostgreSQL connection closed",
        );
    }
    if let Some(code) = err.code() {
        let kind = match *code {
            SqlState::T_R_DEADLOCK_DETECTED
            | SqlState::T_R_SERIALIZATION_FAILURE
            | SqlState::LOCK_NOT_AVAILABLE
            | SqlState::QUERY_CANCELED => BackendErrorKind::Busy,
            SqlState::CONNECTION_EXCEPTION
            | SqlState::CONNECTION_DOES_NOT_EXIST
            | SqlState::CONNECTION_FAILURE
            | SqlState::SQLCLIENT_UNABLE_TO_ESTABLISH_SQLCONNECTION
            | SqlState::SQLSERVER_REJECTED_ESTABLISHMENT_OF_SQLCONNECTION
            | SqlState::ADMIN_SHUTDOWN
            | SqlState::CRASH_SHUTDOWN
            | SqlState::CANNOT_CONNECT_NOW => BackendErrorKind::Unavailable,
            SqlState::DATA_CORRUPTED | SqlState::INDEX_CORRUPTED => BackendErrorKind::Corruption,
            _ => BackendErrorKind::Other,
        };
        return StorageError::backend(kind, format!("SQLSTATE {}: {err}", code.code()));
    }
    if let Some(io_err) = err.source().and_then(|s| s.downcast_ref::<IoError>()) {
        let kind = match io_err.kind() {
            IoErrorKind::ConnectionRefused
            | IoErrorKind::ConnectionReset
            | IoErrorKind::ConnectionAborted
            | IoErrorKind::BrokenPipe
            | IoErrorKind::NotConnected
            | IoErrorKind::UnexpectedEof
            | IoErrorKind::TimedOut => BackendErrorKind::Unavailable,
            _ => BackendErrorKind::Io,
        };
        return StorageError::backend(kind, err.to_string());
    }
    let detail = err.to_string();
    let lower = detail.to_ascii_lowercase();
    let kind = if lower.contains("invalid connection string")
        || lower.contains("invalid configuration")
        || lower.contains("invalid url")
        || lower.contains("invalid host")
        || lower.contains("invalid port")
    {
        BackendErrorKind::Other
    } else if lower.contains("deserializing column")
        || lower.contains("retrieving column")
        || lower.contains("cannot convert between")
        || lower.contains("unexpected column")
    {
        BackendErrorKind::Corruption
    } else if lower.contains("error connecting to server")
        || lower.contains("connection closed")
        || lower.contains("unexpected eof")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("tls")
    {
        BackendErrorKind::Unavailable
    } else {
        BackendErrorKind::Other
    };
    StorageError::backend(kind, detail)
}

fn redact_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        if let Some(at_pos) = authority.rfind('@') {
            return format!("{scheme}://<redacted>@{}", &rest[at_pos + 1..]);
        }
        return url.to_owned();
    }
    // Redact keyword/value `password=...` tokens in libpq-style connection strings.
    let mut redacted = Vec::new();
    for token in url.split_whitespace() {
        if token
            .split_once('=')
            .is_some_and(|(k, _)| k.eq_ignore_ascii_case("password"))
        {
            redacted.push("password=<redacted>");
        } else {
            redacted.push(token);
        }
    }
    redacted.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn pg_pool_config_debug_redacts_credentials() {
        let cfg = PgPoolConfig::new("postgres://alice:s3cr3t_pw@127.0.0.1:5432/relega");
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("s3cr3t_pw"), "password leaked: {dbg}");
        assert!(!dbg.contains("alice"), "username leaked: {dbg}");
        assert!(dbg.contains("<redacted>@127.0.0.1:5432/relega"), "{dbg}");

        let kv_cfg = PgPoolConfig::new("host=127.0.0.1 user=bob password=top_secret dbname=test");
        let kv_dbg = format!("{kv_cfg:?}");
        assert!(!kv_dbg.contains("top_secret"), "password leaked: {kv_dbg}");
        assert!(kv_dbg.contains("password=<redacted>"), "{kv_dbg}");
    }

    #[tokio::test]
    async fn invalid_pg_url_maps_to_other_not_unavailable() {
        let err = PgPool::connect("postgres://invalid:port:url", 2)
            .await
            .expect_err("invalid url");
        assert_eq!(err.backend_kind(), Some(BackendErrorKind::Other));
    }
}
