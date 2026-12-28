//! SQLite implementation of [`relega_storage::KeyValueStore`].
//!
//! Configures `WAL` journal mode on file-backed databases, enables and verifies
//! `PRAGMA synchronous = FULL` on every connection, validates custom table names,
//! and executes `compare_and_set` inside `BEGIN IMMEDIATE` transactions.

use std::fmt;
use std::future::{Future, ready};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_storage::{
    BackendErrorKind, CasExpected, CasOutcome, Clock, KeyValueStore, ScanPage, StorageError,
    StoredValue, SystemClock, Version, validate_table_name,
};
use rusqlite::{
    Connection, Error as SqliteError, ErrorCode, OptionalExtension, TransactionBehavior, params,
};

/// Default key-value table name created by [`SqliteStore`].
pub const DEFAULT_KV_TABLE: &str = "relega_kv";

/// Thread-safe SQLite-backed [`KeyValueStore`] driven by `clock`.
#[derive(Clone)]
pub struct SqliteStore<C = SystemClock> {
    conn: Arc<Mutex<Connection>>,
    table: Arc<str>,
    clock: C,
}

impl<C> fmt::Debug for SqliteStore<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteStore")
            .field("table", &self.table)
            .finish_non_exhaustive()
    }
}

impl SqliteStore<SystemClock> {
    /// Open or create a file-backed SQLite KV store using [`DEFAULT_KV_TABLE`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with_table_and_clock(path, DEFAULT_KV_TABLE, SystemClock)
    }

    /// Open an in-memory SQLite KV store for tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::open_in_memory_with_clock(SystemClock)
    }
}

impl<C: Clock> SqliteStore<C> {
    /// Open or create a file-backed SQLite KV store with a custom validated table name and clock.
    pub fn open_with_table_and_clock(
        path: impl AsRef<Path>,
        table: &str,
        clock: C,
    ) -> Result<Self, StorageError> {
        validate_table_name(table)?;
        let conn = Connection::open(path).map_err(map_sqlite_err)?;
        configure_connection(&conn, true)?;
        migrate_kv_table(&conn, table)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            table: Arc::from(table),
            clock,
        })
    }

    /// Open an in-memory SQLite KV store driven by `clock`.
    pub fn open_in_memory_with_clock(clock: C) -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_connection(&conn, false)?;
        migrate_kv_table(&conn, DEFAULT_KV_TABLE)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            table: Arc::from(DEFAULT_KV_TABLE),
            clock,
        })
    }

    /// Re-run schema migration idempotently without disturbing existing rows.
    pub fn migrate(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        migrate_kv_table(&conn, &self.table)
    }

    /// Read back the active `PRAGMA synchronous` value (`2` == `FULL`).
    pub fn verify_synchronous_full(&self) -> Result<bool, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let level: i64 = conn
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .map_err(map_sqlite_err)?;
        Ok(level == 2)
    }

    /// Read back the active `PRAGMA journal_mode`.
    pub fn journal_mode(&self) -> Result<String, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(map_sqlite_err)
    }

    fn compute_expiry(&self, ttl: Option<Duration>) -> Option<i64> {
        ttl.map(|d| {
            let add = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
            let exp = self.clock.now_ms().saturating_add(add);
            i64::try_from(exp).unwrap_or(i64::MAX)
        })
    }

    fn now_i64(&self) -> i64 {
        i64::try_from(self.clock.now_ms()).unwrap_or(i64::MAX)
    }

    fn get_versioned_sync(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        validate_key(key)?;
        let now = self.now_i64();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let sql = format!(
            "SELECT val, ver, expires_at_ms FROM \"{}\" WHERE k = ?1",
            self.table
        );
        let row: Option<(Vec<u8>, i64, Option<i64>)> = conn
            .query_row(&sql, params![key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .map_err(map_sqlite_err)?;
        let Some((value, ver, expires_at)) = row else {
            return Ok(None);
        };
        if expires_at.is_some_and(|exp| now >= exp) {
            return Ok(None);
        }
        Ok(Some(StoredValue {
            value,
            version: Version(u64::try_from(ver).unwrap_or(0)),
        }))
    }

    fn set_sync(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> Result<Version, StorageError> {
        validate_key(key)?;
        let expires_at = self.compute_expiry(ttl);
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let sel = format!("SELECT ver FROM \"{}\" WHERE k = ?1", self.table);
        let prior: Option<i64> = tx
            .query_row(&sel, params![key], |r| r.get(0))
            .optional()
            .map_err(map_sqlite_err)?;
        let next_ver = prior.unwrap_or(0).saturating_add(1);
        let upsert = format!(
            "INSERT INTO \"{}\" (k, val, ver, expires_at_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(k) DO UPDATE SET val = excluded.val, ver = excluded.ver, expires_at_ms = excluded.expires_at_ms",
            self.table
        );
        tx.execute(&upsert, params![key, value, next_ver, expires_at])
            .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(Version(u64::try_from(next_ver).unwrap_or(0)))
    }

    fn delete_sync(&self, key: &str) -> Result<bool, StorageError> {
        validate_key(key)?;
        let now = self.now_i64();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let sel = format!("SELECT expires_at_ms FROM \"{}\" WHERE k = ?1", self.table);
        let existing: Option<Option<i64>> = tx
            .query_row(&sel, params![key], |r| r.get(0))
            .optional()
            .map_err(map_sqlite_err)?;
        let was_live = existing.is_some_and(|exp| exp.is_none_or(|e| now < e));
        let del = format!("DELETE FROM \"{}\" WHERE k = ?1", self.table);
        tx.execute(&del, params![key]).map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(was_live)
    }

    fn compare_and_delete_sync(&self, key: &str, expected: Version) -> Result<bool, StorageError> {
        validate_key(key)?;
        let now = self.now_i64();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let sel = format!(
            "SELECT ver, expires_at_ms FROM \"{}\" WHERE k = ?1",
            self.table
        );
        let row: Option<(i64, Option<i64>)> = tx
            .query_row(&sel, params![key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(map_sqlite_err)?;
        let matched = match row {
            Some((ver, exp)) if exp.is_none_or(|e| now < e) => {
                Version(u64::try_from(ver).unwrap_or(0)) == expected
            }
            _ => false,
        };
        if matched {
            let del = format!("DELETE FROM \"{}\" WHERE k = ?1", self.table);
            tx.execute(&del, params![key]).map_err(map_sqlite_err)?;
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(matched)
    }

    fn cas_sync(
        &self,
        key: &str,
        expected: &CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        validate_key(key)?;
        let now = self.now_i64();
        let expires_at = self.compute_expiry(ttl);
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let sel = format!(
            "SELECT val, ver, expires_at_ms FROM \"{}\" WHERE k = ?1",
            self.table
        );
        let row: Option<(Vec<u8>, i64, Option<i64>)> = tx
            .query_row(&sel, params![key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .map_err(map_sqlite_err)?;

        let (prior_ver, live) = match row {
            None => (0_i64, None),
            Some((val, ver, exp)) => {
                if exp.is_some_and(|e| now >= e) {
                    (ver, None)
                } else {
                    (
                        ver,
                        Some(StoredValue {
                            value: val,
                            version: Version(u64::try_from(ver).unwrap_or(0)),
                        }),
                    )
                }
            }
        };

        let matches = match (expected, &live) {
            (CasExpected::Absent, None) => true,
            (CasExpected::Version(v), Some(cur)) => cur.version == *v,
            (CasExpected::Exact(bytes), Some(cur)) => cur.value == *bytes,
            _ => false,
        };
        if !matches {
            tx.commit().map_err(map_sqlite_err)?;
            return Ok(CasOutcome::Conflict(live));
        }

        let next_ver = prior_ver.saturating_add(1);
        let upsert = format!(
            "INSERT INTO \"{}\" (k, val, ver, expires_at_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(k) DO UPDATE SET val = excluded.val, ver = excluded.ver, expires_at_ms = excluded.expires_at_ms",
            self.table
        );
        tx.execute(&upsert, params![key, next, next_ver, expires_at])
            .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(CasOutcome::Applied(Version(
            u64::try_from(next_ver).unwrap_or(0),
        )))
    }

    fn scan_sync(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<ScanPage, StorageError> {
        if prefix.contains('\0') {
            return Err(StorageError::InvalidKey);
        }
        if limit == 0 {
            return Err(StorageError::InvalidLimit);
        }
        let now = self.now_i64();
        let prefix_len = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
        let fetch_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);

        // Use `substr(k, 1, ?1) = ?2` rather than LIKE/GLOB so literal `_`, `%`, `*`, `?`
        // and Unicode characters are matched strictly literally without wildcard interpretation.
        let sql = if cursor.is_some() {
            format!(
                "SELECT k, val, expires_at_ms FROM \"{}\"
                 WHERE substr(k, 1, ?1) = ?2 AND k > ?3
                 ORDER BY k ASC
                 LIMIT ?4",
                self.table
            )
        } else {
            format!(
                "SELECT k, val, expires_at_ms FROM \"{}\"
                 WHERE substr(k, 1, ?1) = ?2
                 ORDER BY k ASC
                 LIMIT ?3",
                self.table
            )
        };
        let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
        let rows: Vec<(String, Vec<u8>, Option<i64>)> = if let Some(cur) = cursor {
            stmt.query_map(params![prefix_len, prefix, cur, fetch_limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
        } else {
            stmt.query_map(params![prefix_len, prefix, fetch_limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
        };

        let has_more = rows.len() > limit;
        let mut entries = Vec::new();
        let mut last_key = None;
        for (k, val, exp) in rows.into_iter().take(limit) {
            last_key = Some(k.clone());
            if exp.is_none_or(|e| now < e) {
                entries.push((k, val));
            }
        }
        let next_cursor = if has_more { last_key } else { None };
        Ok(ScanPage {
            entries,
            next_cursor,
        })
    }
}

impl<C: Clock> KeyValueStore for SqliteStore<C> {
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
        ready(
            self.get_versioned_sync(key)
                .map(|opt| opt.map(|stored| stored.value)),
        )
    }

    fn get_versioned(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> + Send {
        ready(self.get_versioned_sync(key))
    }

    fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<Version, StorageError>> + Send {
        ready(self.set_sync(key, value, ttl))
    }

    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, StorageError>> + Send {
        ready(self.delete_sync(key))
    }

    fn compare_and_delete(
        &self,
        key: &str,
        expected: Version,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send {
        ready(self.compare_and_delete_sync(key, expected))
    }

    fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<CasOutcome, StorageError>> + Send {
        ready(self.cas_sync(key, &expected, next, ttl))
    }

    fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> impl Future<Output = Result<ScanPage, StorageError>> + Send {
        ready(self.scan_sync(prefix, cursor, limit))
    }
}

pub(crate) fn configure_connection(
    conn: &Connection,
    file_backed: bool,
) -> Result<(), StorageError> {
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(map_sqlite_err)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(map_sqlite_err)?;
    if file_backed {
        let mode: String = conn
            .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
            .map_err(map_sqlite_err)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(StorageError::backend(
                BackendErrorKind::Io,
                format!("expected SQLite WAL journal_mode, got {mode}"),
            ));
        }
    }
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(map_sqlite_err)?;
    let sync_level: i64 = conn
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .map_err(map_sqlite_err)?;
    if sync_level != 2 {
        return Err(StorageError::backend(
            BackendErrorKind::Io,
            format!("expected PRAGMA synchronous=FULL (2), got {sync_level}"),
        ));
    }
    Ok(())
}

fn migrate_kv_table(conn: &Connection, table: &str) -> Result<(), StorageError> {
    let sql = format!(
        "CREATE TABLE IF NOT EXISTS \"{table}\" (
            k TEXT PRIMARY KEY NOT NULL,
            val BLOB NOT NULL,
            ver INTEGER NOT NULL,
            expires_at_ms INTEGER
        )"
    );
    conn.execute_batch(&sql).map_err(map_sqlite_err)?;
    Ok(())
}

fn validate_key(key: &str) -> Result<(), StorageError> {
    if key.is_empty() || key.contains('\0') {
        return Err(StorageError::InvalidKey);
    }
    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a callback in Result::map_err"
)]
pub(crate) fn map_sqlite_err(err: SqliteError) -> StorageError {
    let kind = match &err {
        SqliteError::FromSqlConversionFailure(..)
        | SqliteError::IntegralValueOutOfRange(..)
        | SqliteError::InvalidColumnType(..) => BackendErrorKind::Corruption,
        _ => match err.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => BackendErrorKind::Busy,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                BackendErrorKind::Corruption
            }
            Some(
                ErrorCode::DiskFull
                | ErrorCode::SystemIoFailure
                | ErrorCode::ReadOnly
                | ErrorCode::CannotOpen,
            ) => BackendErrorKind::Io,
            _ => BackendErrorKind::Other,
        },
    };
    StorageError::backend(kind, err.to_string())
}
