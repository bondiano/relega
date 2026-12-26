//! PostgreSQL implementation of [`relega_storage::KeyValueStore`] (`AC-S5.1`).
//!
//! Features:
//! - Validated custom table names (`validate_table_name` plus PostgreSQL's 63-byte
//!   `NAMEDATALEN` ceiling) and idempotent migration on empty or existing databases.
//! - Multi-connection linearizable `compare_and_set` guarded by transaction-scoped
//!   `pg_advisory_xact_lock`, preventing both absent-key races and stale-version overwrites.
//! - Index-friendly `COLLATE "C"` ascending range `scan` with literal prefix matching
//!   (no `LIKE` wildcards, no `left(k, n)` full-table scan) and empty-page continuation
//!   across expired entries.
//! - Exact TTL boundary evaluation driven by an injectable [`Clock`].

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use relega_storage::{
    CasExpected, CasOutcome, Clock, KeyValueStore, ScanPage, StorageError, StoredValue,
    SystemClock, Version, validate_table_name,
};
use tokio_postgres::{Client, Row};

use crate::pool::{PgPool, map_pg_err};

/// Default key-value table name created by [`PostgresKvStore`].
pub const DEFAULT_KV_TABLE: &str = "relega_kv";

/// PostgreSQL `NAMEDATALEN - 1` maximum unquoted/quoted identifier length in bytes.
pub(crate) const PG_MAX_IDENT_LEN: usize = 63;

/// Validate a PostgreSQL identifier against `validate_table_name` and `max_len` bytes.
pub(crate) fn validate_pg_ident(name: &str, max_len: usize) -> Result<(), StorageError> {
    validate_table_name(name)?;
    if name.len() > max_len {
        return Err(StorageError::InvalidTableName);
    }
    Ok(())
}

/// Thread-safe PostgreSQL-backed [`KeyValueStore`] driven by `clock`.
#[derive(Clone)]
pub struct PostgresKvStore<C = SystemClock> {
    pool: PgPool,
    table: Arc<str>,
    clock: C,
}

impl<C> fmt::Debug for PostgresKvStore<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresKvStore")
            .field("table", &self.table)
            .finish_non_exhaustive()
    }
}

impl PostgresKvStore<SystemClock> {
    /// Connect to PostgreSQL at `url` using [`DEFAULT_KV_TABLE`] and run idempotent migration.
    pub async fn connect(url: impl Into<String>) -> Result<Self, StorageError> {
        Self::connect_with_table_and_clock(url, DEFAULT_KV_TABLE, SystemClock).await
    }
}

impl<C: Clock> PostgresKvStore<C> {
    /// Connect to PostgreSQL at `url` with a validated custom table name (`<= 63` bytes)
    /// and clock, running idempotent schema migration.
    pub async fn connect_with_table_and_clock(
        url: impl Into<String>,
        table: &str,
        clock: C,
    ) -> Result<Self, StorageError> {
        validate_pg_ident(table, PG_MAX_IDENT_LEN)?;
        let pool = PgPool::connect(url, 8).await?;
        let store = Self {
            pool,
            table: Arc::from(table),
            clock,
        };
        store.migrate().await?;
        Ok(store)
    }

    /// Wrap an existing [`PgPool`] with a validated custom table name (`<= 63` bytes)
    /// and clock, running idempotent schema migration.
    pub async fn from_pool(pool: PgPool, table: &str, clock: C) -> Result<Self, StorageError> {
        validate_pg_ident(table, PG_MAX_IDENT_LEN)?;
        let store = Self {
            pool,
            table: Arc::from(table),
            clock,
        };
        store.migrate().await?;
        Ok(store)
    }

    /// Borrow the underlying connection pool.
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Configured KV table name.
    pub fn table(&self) -> &str {
        &self.table
    }

    /// Idempotently create the KV table if it does not yet exist (`AC-S5.1`).
    pub async fn migrate(&self) -> Result<(), StorageError> {
        let client = self.pool.checkout().await?;
        let ddl = format!(
            "CREATE TABLE IF NOT EXISTS \"{}\" (
                k TEXT COLLATE \"C\" PRIMARY KEY NOT NULL,
                val BYTEA NOT NULL,
                ver BIGINT NOT NULL,
                expires_at_ms BIGINT
            )",
            self.table
        );
        client.batch_execute(&ddl).await.map_err(map_pg_err)?;
        Ok(())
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

    fn lock_tag(&self, key: &str) -> String {
        format!("kv:{}:{key}", self.table)
    }
}

impl<C: Clock> KeyValueStore for PostgresKvStore<C> {
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
        let key = key.to_owned();
        async move { Ok(self.get_versioned(&key).await?.map(|sv| sv.value)) }
    }

    fn get_versioned(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> + Send {
        let key = key.to_owned();
        async move {
            validate_key(&key)?;
            let now = self.now_i64();
            let client = self.pool.checkout().await?;
            let sql = format!(
                "SELECT val, ver, expires_at_ms FROM \"{}\" WHERE k = $1",
                self.table
            );
            let row = client.query_opt(&sql, &[&key]).await.map_err(map_pg_err)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let expires_at: Option<i64> = row.get(2);
            if expires_at.is_some_and(|exp| now >= exp) {
                return Ok(None);
            }
            let value: Vec<u8> = row.get(0);
            let ver: i64 = row.get(1);
            Ok(Some(StoredValue {
                value,
                version: Version(u64::try_from(ver).unwrap_or(0)),
            }))
        }
    }

    fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<Version, StorageError>> + Send {
        let key = key.to_owned();
        let value = value.to_vec();
        async move {
            validate_key(&key)?;
            let expires_at = self.compute_expiry(ttl);
            let lock_tag = self.lock_tag(&key);
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            tx.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                &[&lock_tag],
            )
            .await
            .map_err(map_pg_err)?;
            let sql = format!(
                "INSERT INTO \"{}\" (k, val, ver, expires_at_ms) VALUES ($1, $2, 1, $3)
                 ON CONFLICT (k) DO UPDATE SET
                   val = EXCLUDED.val,
                   ver = \"{}\".ver + 1,
                   expires_at_ms = EXCLUDED.expires_at_ms
                 RETURNING ver",
                self.table, self.table
            );
            let row = tx
                .query_one(&sql, &[&key, &value, &expires_at])
                .await
                .map_err(map_pg_err)?;
            let next_ver: i64 = row.get(0);
            tx.commit().await.map_err(map_pg_err)?;
            Ok(Version(u64::try_from(next_ver).unwrap_or(1)))
        }
    }

    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, StorageError>> + Send {
        let key = key.to_owned();
        async move {
            validate_key(&key)?;
            let now = self.now_i64();
            let lock_tag = self.lock_tag(&key);
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            tx.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                &[&lock_tag],
            )
            .await
            .map_err(map_pg_err)?;
            let sel = format!("SELECT expires_at_ms FROM \"{}\" WHERE k = $1", self.table);
            let row = tx.query_opt(&sel, &[&key]).await.map_err(map_pg_err)?;
            let was_live = match row {
                Some(r) => {
                    let exp: Option<i64> = r.get(0);
                    exp.is_none_or(|e| now < e)
                }
                None => false,
            };
            let del = format!("DELETE FROM \"{}\" WHERE k = $1", self.table);
            tx.execute(&del, &[&key]).await.map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(was_live)
        }
    }

    fn compare_and_delete(
        &self,
        key: &str,
        expected: Version,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send {
        let key = key.to_owned();
        async move {
            validate_key(&key)?;
            let now = self.now_i64();
            let lock_tag = self.lock_tag(&key);
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            tx.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                &[&lock_tag],
            )
            .await
            .map_err(map_pg_err)?;
            let sel = format!(
                "SELECT ver, expires_at_ms FROM \"{}\" WHERE k = $1",
                self.table
            );
            let row = tx.query_opt(&sel, &[&key]).await.map_err(map_pg_err)?;
            let matched = match row {
                Some(r) => {
                    let ver: i64 = r.get(0);
                    let exp: Option<i64> = r.get(1);
                    exp.is_none_or(|e| now < e)
                        && Version(u64::try_from(ver).unwrap_or(0)) == expected
                }
                None => false,
            };
            if matched {
                let del = format!("DELETE FROM \"{}\" WHERE k = $1", self.table);
                tx.execute(&del, &[&key]).await.map_err(map_pg_err)?;
            }
            tx.commit().await.map_err(map_pg_err)?;
            Ok(matched)
        }
    }

    fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<CasOutcome, StorageError>> + Send {
        let key = key.to_owned();
        let next = next.to_vec();
        async move {
            validate_key(&key)?;
            let now = self.now_i64();
            let expires_at = self.compute_expiry(ttl);
            let lock_tag = self.lock_tag(&key);
            let mut client = self.pool.checkout().await?;
            let tx = client.transaction().await.map_err(map_pg_err)?;
            tx.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                &[&lock_tag],
            )
            .await
            .map_err(map_pg_err)?;

            let sel = format!(
                "SELECT val, ver, expires_at_ms FROM \"{}\" WHERE k = $1",
                self.table
            );
            let row = tx.query_opt(&sel, &[&key]).await.map_err(map_pg_err)?;
            let (prior_ver, live_current) = match row {
                Some(r) => {
                    let val: Vec<u8> = r.get(0);
                    let ver: i64 = r.get(1);
                    let exp: Option<i64> = r.get(2);
                    let live = if exp.is_some_and(|e| now >= e) {
                        None
                    } else {
                        Some(StoredValue {
                            value: val,
                            version: Version(u64::try_from(ver).unwrap_or(0)),
                        })
                    };
                    (ver, live)
                }
                None => (0_i64, None),
            };

            let matched = match (&expected, &live_current) {
                (CasExpected::Absent, None) => true,
                (CasExpected::Version(v), Some(cur)) => cur.version == *v,
                (CasExpected::Exact(bytes), Some(cur)) => cur.value == *bytes,
                _ => false,
            };

            if !matched {
                tx.commit().await.map_err(map_pg_err)?;
                return Ok(CasOutcome::Conflict(live_current));
            }

            let next_ver = prior_ver.saturating_add(1);
            let upsert = format!(
                "INSERT INTO \"{}\" (k, val, ver, expires_at_ms) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (k) DO UPDATE SET
                   val = EXCLUDED.val,
                   ver = EXCLUDED.ver,
                   expires_at_ms = EXCLUDED.expires_at_ms",
                self.table
            );
            tx.execute(&upsert, &[&key, &next, &next_ver, &expires_at])
                .await
                .map_err(map_pg_err)?;
            tx.commit().await.map_err(map_pg_err)?;
            Ok(CasOutcome::Applied(Version(
                u64::try_from(next_ver).unwrap_or(1),
            )))
        }
    }

    fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> impl Future<Output = Result<ScanPage, StorageError>> + Send {
        let prefix = prefix.to_owned();
        let cursor = cursor.map(str::to_owned);
        async move {
            if prefix.contains('\0') {
                return Err(StorageError::InvalidKey);
            }
            if limit == 0 {
                return Err(StorageError::InvalidLimit);
            }
            let now = self.now_i64();
            let fetch_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
            let client = self.pool.checkout().await?;
            let rows = query_scan_rows(
                &client,
                &self.table,
                &prefix,
                cursor.as_deref(),
                fetch_limit,
            )
            .await?;

            let has_more = rows.len() > limit;
            let page_rows = if has_more { &rows[..limit] } else { &rows[..] };
            let next_cursor = if has_more {
                page_rows.last().map(|r| r.get::<_, String>(0))
            } else {
                None
            };
            let mut entries = Vec::with_capacity(page_rows.len());
            for row in page_rows {
                let exp: Option<i64> = row.get(2);
                if exp.is_some_and(|e| now >= e) {
                    continue;
                }
                entries.push((row.get::<_, String>(0), row.get::<_, Vec<u8>>(1)));
            }
            Ok(ScanPage {
                entries,
                next_cursor,
            })
        }
    }
}

async fn query_scan_rows(
    client: &Client,
    table: &str,
    prefix: &str,
    cursor: Option<&str>,
    fetch_limit: i64,
) -> Result<Vec<Row>, StorageError> {
    if prefix.is_empty() {
        let res = if let Some(after) = cursor {
            let sql = format!(
                "SELECT k, val, expires_at_ms FROM \"{table}\"
                 WHERE k > $1
                 ORDER BY k COLLATE \"C\" ASC
                 LIMIT $2"
            );
            client.query(&sql, &[&after, &fetch_limit]).await
        } else {
            let sql = format!(
                "SELECT k, val, expires_at_ms FROM \"{table}\"
                 ORDER BY k COLLATE \"C\" ASC
                 LIMIT $1"
            );
            client.query(&sql, &[&fetch_limit]).await
        };
        return res.map_err(map_pg_err);
    }
    if let Some(upper) = prefix_upper_bound(prefix) {
        let res = if let Some(after) = cursor {
            let sql = format!(
                "SELECT k, val, expires_at_ms FROM \"{table}\"
                 WHERE k >= $1 AND k < $2 AND k > $3
                 ORDER BY k COLLATE \"C\" ASC
                 LIMIT $4"
            );
            client
                .query(&sql, &[&prefix, &upper, &after, &fetch_limit])
                .await
        } else {
            let sql = format!(
                "SELECT k, val, expires_at_ms FROM \"{table}\"
                 WHERE k >= $1 AND k < $2
                 ORDER BY k COLLATE \"C\" ASC
                 LIMIT $3"
            );
            client.query(&sql, &[&prefix, &upper, &fetch_limit]).await
        };
        return res.map_err(map_pg_err);
    }
    // Every scalar value in `prefix` is `char::MAX` (`U+10FFFF`), so every valid UTF-8
    // string `>= prefix` under `COLLATE "C"` necessarily starts with `prefix`.
    let res = if let Some(after) = cursor {
        let sql = format!(
            "SELECT k, val, expires_at_ms FROM \"{table}\"
             WHERE k >= $1 AND k > $2
             ORDER BY k COLLATE \"C\" ASC
             LIMIT $3"
        );
        client.query(&sql, &[&prefix, &after, &fetch_limit]).await
    } else {
        let sql = format!(
            "SELECT k, val, expires_at_ms FROM \"{table}\"
             WHERE k >= $1
             ORDER BY k COLLATE \"C\" ASC
             LIMIT $2"
        );
        client.query(&sql, &[&prefix, &fetch_limit]).await
    };
    res.map_err(map_pg_err)
}

/// Compute the exclusive UTF-8 upper bound for `COLLATE "C"` range scans matching `prefix`.
///
/// Because UTF-8 preserves Unicode scalar value (`char`) ordering identically to byte order,
/// stepping the last non-`char::MAX` character to the next valid scalar value produces the
/// smallest valid UTF-8 string strictly greater than every valid UTF-8 string beginning with
/// `prefix`. Returns `None` for empty prefixes or prefixes composed solely of `char::MAX`.
pub(crate) fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(ch) = chars.pop() {
        if let Some(next) = next_unicode_scalar(ch) {
            chars.push(next);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

fn next_unicode_scalar(ch: char) -> Option<char> {
    let code = u32::from(ch);
    let next_code = if code == 0xD7FF {
        0xE000
    } else {
        code.checked_add(1)?
    };
    char::from_u32(next_code)
}

fn validate_key(key: &str) -> Result<(), StorageError> {
    if key.is_empty() || key.contains('\0') {
        return Err(StorageError::InvalidKey);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn kv_table_name_enforces_postgres_63_byte_limit() {
        let len_63 = "a".repeat(63);
        let len_64 = "a".repeat(64);
        assert_eq!(validate_pg_ident(&len_63, PG_MAX_IDENT_LEN), Ok(()));
        assert_eq!(
            validate_pg_ident(&len_64, PG_MAX_IDENT_LEN),
            Err(StorageError::InvalidTableName)
        );
    }

    #[test]
    fn prefix_upper_bound_matches_exact_utf8_byte_order_for_ascii_wildcards_and_multibyte() {
        assert_eq!(prefix_upper_bound(""), None);
        assert_eq!(prefix_upper_bound("abc"), Some(String::from("abd")));

        // Special SQL/glob wildcards (`_`, `%`, `*`, `?`) remain literal range bounds.
        let special = "s1:scan_%*?_";
        let hi = prefix_upper_bound(special).expect("upper bound");
        assert_eq!(hi, "s1:scan_%*?`");
        for matching in [
            "s1:scan_%*?_",
            "s1:scan_%*?_a",
            "s1:scan_%*?_привет_🦀",
            "s1:scan_%*?_\u{10FFFF}",
        ] {
            assert!(
                matching.as_bytes() >= special.as_bytes() && matching.as_bytes() < hi.as_bytes(),
                "{matching:?} should fall in [{special:?}, {hi:?})"
            );
        }
        for non_matching in ["s1:scanX%X?Xother", "s1:scan_%*?`", "s1:scan_%*?a"] {
            assert!(
                !(non_matching.as_bytes() >= special.as_bytes()
                    && non_matching.as_bytes() < hi.as_bytes()),
                "{non_matching:?} must NOT fall in [{special:?}, {hi:?})"
            );
        }

        // Multi-byte UTF-8 and surrogate boundary (`U+D7FF -> U+E000`).
        let utf8_prefix = "привет_🦀";
        let utf8_hi = prefix_upper_bound(utf8_prefix).expect("utf8 upper");
        assert!(format!("{utf8_prefix}x").as_bytes() < utf8_hi.as_bytes());
        assert!(format!("{utf8_prefix}\u{10FFFF}").as_bytes() < utf8_hi.as_bytes());
        assert!(utf8_hi.as_bytes() > utf8_prefix.as_bytes());

        let surrogate_edge = "x\u{D7FF}";
        let surrogate_hi = prefix_upper_bound(surrogate_edge).expect("surrogate edge");
        assert_eq!(surrogate_hi, "x\u{E000}");

        // Trailing `char::MAX` carries cleanly; all `char::MAX` yields `None`.
        let carry_prefix = "a\u{10FFFF}";
        assert_eq!(prefix_upper_bound(carry_prefix), Some(String::from("b")));
        assert!(format!("{carry_prefix}z").as_bytes() < b"b".as_slice());
        assert_eq!(prefix_upper_bound("\u{10FFFF}\u{10FFFF}"), None);
    }
}
