//! Unified key-value storage contract, in-memory backend, namespaces, and fault wrapper.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::future::{Future, ready};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use thiserror::Error;

use crate::clock::{Clock, SystemClock};

/// Preserved backend error category so callers never confuse version conflicts
/// with disk or availability errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BackendErrorKind {
    /// Filesystem or disk I/O failure.
    Io,
    /// Temporary lock contention or busy database.
    Busy,
    /// Stored bytes or database page failed integrity checks.
    Corruption,
    /// Backend is closed or unreachable.
    Unavailable,
    /// Unclassified backend failure.
    Other,
}

/// Errors returned by [`KeyValueStore`] operations.
///
/// Compare-and-set version mismatches are returned as `Ok(`[`CasOutcome::Conflict`]`)`
/// rather than [`StorageError`], preventing disk failures from triggering CAS retry loops.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum StorageError {
    /// Key was empty or contained disallowed control bytes.
    #[error("invalid storage key")]
    InvalidKey,
    /// Custom SQL table name failed strict identifier validation.
    #[error("invalid storage table name")]
    InvalidTableName,
    /// Scan page limit must be at least 1.
    #[error("scan limit must be positive")]
    InvalidLimit,
    /// Write queue or admission pipeline is temporarily full; caller should apply backpressure.
    #[error("storage backend is overloaded; retry with backoff")]
    Overloaded,
    /// Underlying backend error with preserved category.
    #[error("storage backend error ({kind:?}): {detail}")]
    Backend {
        /// Categorized backend failure.
        kind: BackendErrorKind,
        /// Safe diagnostic detail without secret values.
        detail: String,
    },
}

impl StorageError {
    /// Construct a categorized backend error.
    pub fn backend(kind: BackendErrorKind, detail: impl Into<String>) -> Self {
        Self::Backend {
            kind,
            detail: detail.into(),
        }
    }

    /// Extract the backend error category when this error came from a backend failure.
    pub const fn backend_kind(&self) -> Option<BackendErrorKind> {
        match self {
            Self::Backend { kind, .. } => Some(*kind),
            Self::InvalidKey | Self::InvalidTableName | Self::InvalidLimit | Self::Overloaded => {
                None
            }
        }
    }
}

/// Validate a custom SQL table identifier (`^[A-Za-z_][A-Za-z0-9_]{0,63}$`).
pub fn validate_table_name(name: &str) -> Result<(), StorageError> {
    if name.is_empty() || name.len() > 64 {
        return Err(StorageError::InvalidTableName);
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(StorageError::InvalidTableName);
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(StorageError::InvalidTableName);
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        return Err(StorageError::InvalidTableName);
    }
    Ok(())
}

/// Monotonic record version incremented on every successful mutation of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub u64);

/// Stored payload together with its current [`Version`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredValue {
    /// Opaque stored bytes.
    pub value: Vec<u8>,
    /// Version assigned when `value` was written.
    pub version: Version,
}

/// Precondition checked atomically by [`KeyValueStore::compare_and_set`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CasExpected {
    /// Key must not exist (or must already be expired at the exact boundary).
    Absent,
    /// Key must exist and match this exact [`Version`].
    Version(Version),
    /// Key must exist and match these exact raw bytes.
    Exact(Vec<u8>),
}

/// Outcome of an atomic [`KeyValueStore::compare_and_set`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CasOutcome {
    /// Precondition matched and the new value was written with the returned [`Version`].
    Applied(Version),
    /// Precondition did not match; existing value (if any) was NOT modified and its TTL was NOT extended.
    Conflict(Option<StoredValue>),
}

/// One page returned by [`KeyValueStore::scan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanPage {
    /// Live entries matching the scanned prefix.
    ///
    /// Ordering and page sizing depend on the backend's [`crate::ScanOrder`]:
    /// ordered backends (`MemoryStore`, SQLite, PostgreSQL) return entries in
    /// strictly ascending lexicographic key order with at most `limit` entries
    /// per page, while unordered backends (such as Redis/Valkey native `SCAN`)
    /// treat `limit` as a backend page-count hint (`COUNT`), may return keys in
    /// arbitrary hash-slot order, and may repeat a key across pages during a
    /// live table rehash.
    pub entries: Vec<(String, Vec<u8>)>,
    /// Opaque continuation cursor; `None` signals scan completion.
    pub next_cursor: Option<String>,
}

/// Unified key-value storage contract with versioned CAS/CAD, TTLs, and prefix scans.
///
/// Every implementation must satisfy [`crate::conformance::verify_kv_backend`].
pub trait KeyValueStore: Send + Sync {
    /// Fetch the raw value for `key`, returning `Ok(None)` when absent or expired.
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send;

    /// Fetch the raw value and its [`Version`], returning `Ok(None)` when absent or expired.
    fn get_versioned(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<Option<StoredValue>, StorageError>> + Send;

    /// Unconditionally overwrite `key` with `value` and explicit `ttl` (`None` clears any prior TTL).
    fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<Version, StorageError>> + Send;

    /// Idempotently delete `key`, returning `true` if a live key was removed.
    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// Atomically delete `key` only when it is live and its current version equals `expected`.
    ///
    /// Returns `Ok(true)` if the matching live record was deleted, or `Ok(false)` if the key
    /// was absent, expired, or had a different version (leaving any existing value and TTL
    /// untouched).
    fn compare_and_delete(
        &self,
        key: &str,
        expected: Version,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// Atomically compare `expected` and write `next` with `ttl`.
    fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> impl Future<Output = Result<CasOutcome, StorageError>> + Send;

    /// Walk live keys beginning with `prefix` in cursor-driven pages.
    ///
    /// Ordered backends ([`crate::ScanOrder::Ordered`]) return entries in strictly
    /// ascending lexicographic key order with at most `limit` entries per page and
    /// exact page boundaries. Unordered backends ([`crate::ScanOrder::Unordered`],
    /// such as Redis/Valkey native `SCAN`) treat `limit` as a page-count hint
    /// (`COUNT`), may return more or fewer than `limit` entries (including empty
    /// pages while `next_cursor` is `Some`), and may emit a key more than once
    /// across pages if the backend hash table rehashes mid-scan.
    fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> impl Future<Output = Result<ScanPage, StorageError>> + Send;

    /// Collect all live keys matching `prefix` by following [`ScanPage::next_cursor`] to completion.
    ///
    /// Callers using [`crate::ScanOrder::Unordered`] backends should deduplicate
    /// entries by key when concurrent mutations or server rehashes may occur.
    fn scan_all(
        &self,
        prefix: &str,
        page_size: usize,
    ) -> impl Future<Output = Result<Vec<(String, Vec<u8>)>, StorageError>> + Send {
        async move {
            if page_size == 0 {
                return Err(StorageError::InvalidLimit);
            }
            let mut all = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let page = self.scan(prefix, cursor.as_deref(), page_size).await?;
                all.extend(page.entries);
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => return Ok(all),
                }
            }
        }
    }
}

/// Namespace-isolated view over a shared [`KeyValueStore`].
///
/// Two bots or channels with distinct namespaces never collide even when using
/// identical numeric user IDs.
#[derive(Clone, Debug)]
pub struct NamespacedStore<B> {
    backend: B,
    prefix: String,
}

impl<B> NamespacedStore<B> {
    /// Wrap `backend` so every key is scoped under `namespace`.
    pub fn new(backend: B, namespace: impl AsRef<str>) -> Result<Self, StorageError> {
        let ns = namespace.as_ref();
        if ns.is_empty() || ns.contains('\0') {
            return Err(StorageError::InvalidKey);
        }
        // Length-delimited prefix prevents collisions between ("a:b", "c") and ("a", "b:c").
        let prefix = format!("{}:{ns}:", ns.len());
        Ok(Self { backend, prefix })
    }

    fn scoped(&self, key: &str) -> Result<String, StorageError> {
        validate_key(key)?;
        Ok(format!("{}{key}", self.prefix))
    }

    fn scoped_prefix(&self, prefix: &str) -> Result<String, StorageError> {
        if prefix.contains('\0') {
            return Err(StorageError::InvalidKey);
        }
        Ok(format!("{}{prefix}", self.prefix))
    }
}

impl<B: KeyValueStore> KeyValueStore for NamespacedStore<B> {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        let scoped = self.scoped(key)?;
        self.backend.get(&scoped).await
    }

    async fn get_versioned(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        let scoped = self.scoped(key)?;
        self.backend.get_versioned(&scoped).await
    }

    async fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> Result<Version, StorageError> {
        let scoped = self.scoped(key)?;
        self.backend.set(&scoped, value, ttl).await
    }

    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        let scoped = self.scoped(key)?;
        self.backend.delete(&scoped).await
    }

    async fn compare_and_delete(&self, key: &str, expected: Version) -> Result<bool, StorageError> {
        let scoped = self.scoped(key)?;
        self.backend.compare_and_delete(&scoped, expected).await
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        let scoped = self.scoped(key)?;
        self.backend
            .compare_and_set(&scoped, expected, next, ttl)
            .await
    }

    async fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<ScanPage, StorageError> {
        let scoped_prefix = self.scoped_prefix(prefix)?;
        // Cursors are opaque backend tokens (e.g., Redis hash-bucket indices),
        // so they must pass through unmodified without stripping or re-prefixing.
        let page = self.backend.scan(&scoped_prefix, cursor, limit).await?;
        let entries = page
            .entries
            .into_iter()
            .filter_map(|(k, v)| k.strip_prefix(&self.prefix).map(|s| (s.to_owned(), v)))
            .collect();
        Ok(ScanPage {
            entries,
            next_cursor: page.next_cursor,
        })
    }
}

#[derive(Clone, Debug)]
struct MemoryEntry {
    value: Vec<u8>,
    version: Version,
    expires_at_ms: Option<u64>,
}

/// Deterministic in-memory [`KeyValueStore`] with lazy boundary expiration and
/// zero background timers.
#[derive(Clone, Debug)]
pub struct MemoryStore<C = SystemClock> {
    clock: C,
    entries: Arc<Mutex<BTreeMap<String, MemoryEntry>>>,
}

impl Default for MemoryStore<SystemClock> {
    fn default() -> Self {
        Self::new(SystemClock)
    }
}

impl<C: Clock> MemoryStore<C> {
    /// Create a fresh in-memory store driven by `clock`.
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            entries: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// Borrow the store's clock.
    pub const fn clock(&self) -> &C {
        &self.clock
    }

    fn compute_expiry(&self, ttl: Option<Duration>) -> Option<u64> {
        ttl.map(|d| {
            let add = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
            self.clock.now_ms().saturating_add(add)
        })
    }

    fn is_expired(entry: &MemoryEntry, now_ms: u64) -> bool {
        entry.expires_at_ms.is_some_and(|exp| now_ms >= exp)
    }
}

impl<C: Clock> KeyValueStore for MemoryStore<C> {
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
        ready(self.get_sync(key))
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

impl<C: Clock> MemoryStore<C> {
    fn get_sync(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        validate_key(key)?;
        let now = self.clock.now_ms();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = map.get(key) {
            if Self::is_expired(entry, now) {
                map.remove(key);
                return Ok(None);
            }
            return Ok(Some(entry.value.clone()));
        }
        Ok(None)
    }

    fn get_versioned_sync(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        validate_key(key)?;
        let now = self.clock.now_ms();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = map.get(key) {
            if Self::is_expired(entry, now) {
                map.remove(key);
                return Ok(None);
            }
            return Ok(Some(StoredValue {
                value: entry.value.clone(),
                version: entry.version,
            }));
        }
        Ok(None)
    }

    fn set_sync(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> Result<Version, StorageError> {
        validate_key(key)?;
        let expires_at_ms = self.compute_expiry(ttl);
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let next_ver = Version(map.get(key).map_or(1, |e| e.version.0 + 1));
        map.insert(
            key.to_owned(),
            MemoryEntry {
                value: value.to_vec(),
                version: next_ver,
                expires_at_ms,
            },
        );
        Ok(next_ver)
    }

    fn delete_sync(&self, key: &str) -> Result<bool, StorageError> {
        validate_key(key)?;
        let now = self.clock.now_ms();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(map
            .remove(key)
            .is_some_and(|entry| !Self::is_expired(&entry, now)))
    }

    fn compare_and_delete_sync(&self, key: &str, expected: Version) -> Result<bool, StorageError> {
        validate_key(key)?;
        let now = self.clock.now_ms();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = map.get(key) else {
            return Ok(false);
        };
        if Self::is_expired(entry, now) {
            map.remove(key);
            return Ok(false);
        }
        if entry.version != expected {
            return Ok(false);
        }
        map.remove(key);
        Ok(true)
    }

    fn cas_sync(
        &self,
        key: &str,
        expected: &CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        validate_key(key)?;
        let now = self.clock.now_ms();
        let mut map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let expired = map.get(key).is_some_and(|e| Self::is_expired(e, now));
        let prior_ver = map.get(key).map_or(0, |e| e.version.0);
        if expired {
            map.remove(key);
        }
        let current = map.get(key);
        let matches = match (expected, current) {
            (CasExpected::Absent, None) => true,
            (CasExpected::Version(v), Some(e)) => e.version == *v,
            (CasExpected::Exact(bytes), Some(e)) => e.value == *bytes,
            _ => false,
        };
        if !matches {
            return Ok(CasOutcome::Conflict(current.map(|e| StoredValue {
                value: e.value.clone(),
                version: e.version,
            })));
        }
        let next_ver = Version(prior_ver + 1);
        let expires_at_ms = self.compute_expiry(ttl);
        map.insert(
            key.to_owned(),
            MemoryEntry {
                value: next.to_vec(),
                version: next_ver,
                expires_at_ms,
            },
        );
        Ok(CasOutcome::Applied(next_ver))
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
        let now = self.clock.now_ms();
        let map = self.entries.lock().unwrap_or_else(PoisonError::into_inner);

        // Collect all keys strictly greater than cursor that start with `prefix`,
        // iterating up to `limit` raw candidates so empty pages with continuation
        // behave identically across backends when expired keys sit in a page.
        let mut entries = Vec::new();
        let mut last_seen: Option<String> = None;
        let mut visited = 0_usize;
        let mut has_more = false;

        for (k, entry) in map.iter() {
            if !k.starts_with(prefix) {
                if k.as_str() > prefix {
                    break;
                }
                continue;
            }
            if let Some(cur) = cursor
                && k.as_str() <= cur
            {
                continue;
            }
            if visited == limit {
                has_more = true;
                break;
            }
            visited += 1;
            last_seen = Some(k.clone());
            if !Self::is_expired(entry, now) {
                entries.push((k.clone(), entry.value.clone()));
            }
        }

        let next_cursor = if has_more { last_seen } else { None };
        Ok(ScanPage {
            entries,
            next_cursor,
        })
    }
}

/// Fault-injection schedule for testing backend error propagation across KV, session,
/// and deduplication stores.
#[derive(Clone, Debug, Default)]
pub struct FaultSchedule {
    /// Fail `get` / `get_versioned` on the Nth call (1-based).
    pub fail_get_on: Option<usize>,
    /// Fail `set` on the Nth call (1-based).
    pub fail_set_on: Option<usize>,
    /// Fail `compare_and_set` on the Nth call (1-based).
    pub fail_cas_on: Option<usize>,
    /// Fail `scan` on the Nth call (1-based).
    pub fail_scan_on: Option<usize>,
    /// Fail every call while `fail_all` is set.
    pub fail_all: bool,
    /// Error category emitted on injected failures.
    pub kind: Option<BackendErrorKind>,
}

/// Fault-injecting wrapper around any [`KeyValueStore`].
#[derive(Clone, Debug)]
pub struct FaultyStore<B> {
    inner: B,
    schedule: Arc<Mutex<FaultSchedule>>,
    get_calls: Arc<AtomicUsize>,
    set_calls: Arc<AtomicUsize>,
    cas_calls: Arc<AtomicUsize>,
    scan_calls: Arc<AtomicUsize>,
}

impl<B> FaultyStore<B> {
    /// Wrap `inner` with an initial [`FaultSchedule`].
    pub fn new(inner: B, schedule: FaultSchedule) -> Self {
        Self {
            inner,
            schedule: Arc::new(Mutex::new(schedule)),
            get_calls: Arc::new(AtomicUsize::new(0)),
            set_calls: Arc::new(AtomicUsize::new(0)),
            cas_calls: Arc::new(AtomicUsize::new(0)),
            scan_calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Borrow the wrapped backend.
    pub const fn inner(&self) -> &B {
        &self.inner
    }

    /// Update the active [`FaultSchedule`].
    pub fn set_schedule(&self, schedule: FaultSchedule) {
        *self.schedule.lock().unwrap_or_else(PoisonError::into_inner) = schedule;
    }

    fn check(
        &self,
        counter: &AtomicUsize,
        pick: fn(&FaultSchedule) -> Option<usize>,
    ) -> Result<(), StorageError> {
        let call = counter.fetch_add(1, Ordering::SeqCst) + 1;
        let sched = self.schedule.lock().unwrap_or_else(PoisonError::into_inner);
        let kind = sched.kind.unwrap_or(BackendErrorKind::Io);
        if sched.fail_all || pick(&sched) == Some(call) {
            return Err(StorageError::backend(kind, "injected storage fault"));
        }
        Ok(())
    }
}

impl<B: KeyValueStore> KeyValueStore for FaultyStore<B> {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.check(&self.get_calls, |s| s.fail_get_on)?;
        self.inner.get(key).await
    }

    async fn get_versioned(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        self.check(&self.get_calls, |s| s.fail_get_on)?;
        self.inner.get_versioned(key).await
    }

    async fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> Result<Version, StorageError> {
        self.check(&self.set_calls, |s| s.fail_set_on)?;
        self.inner.set(key, value, ttl).await
    }

    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        self.check(&self.set_calls, |s| s.fail_set_on)?;
        self.inner.delete(key).await
    }

    async fn compare_and_delete(&self, key: &str, expected: Version) -> Result<bool, StorageError> {
        self.check(&self.cas_calls, |s| s.fail_cas_on)?;
        self.inner.compare_and_delete(key, expected).await
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        self.check(&self.cas_calls, |s| s.fail_cas_on)?;
        self.inner.compare_and_set(key, expected, next, ttl).await
    }

    async fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<ScanPage, StorageError> {
        self.check(&self.scan_calls, |s| s.fail_scan_on)?;
        self.inner.scan(prefix, cursor, limit).await
    }
}

pub(crate) fn validate_key(key: &str) -> Result<(), StorageError> {
    if key.is_empty() || key.contains('\0') {
        return Err(StorageError::InvalidKey);
    }
    Ok(())
}

type KvFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StorageError>> + Send + 'a>>;

trait ErasedKeyValueStore: Send + Sync {
    fn get<'a>(&'a self, key: &'a str) -> KvFuture<'a, Option<Vec<u8>>>;
    fn get_versioned<'a>(&'a self, key: &'a str) -> KvFuture<'a, Option<StoredValue>>;
    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a [u8],
        ttl: Option<Duration>,
    ) -> KvFuture<'a, Version>;
    fn delete<'a>(&'a self, key: &'a str) -> KvFuture<'a, bool>;
    fn compare_and_delete<'a>(&'a self, key: &'a str, expected: Version) -> KvFuture<'a, bool>;
    fn compare_and_set<'a>(
        &'a self,
        key: &'a str,
        expected: CasExpected,
        next: &'a [u8],
        ttl: Option<Duration>,
    ) -> KvFuture<'a, CasOutcome>;
    fn scan<'a>(
        &'a self,
        prefix: &'a str,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> KvFuture<'a, ScanPage>;
    fn scan_all<'a>(
        &'a self,
        prefix: &'a str,
        page_size: usize,
    ) -> KvFuture<'a, Vec<(String, Vec<u8>)>>;
}

impl<B: KeyValueStore + 'static> ErasedKeyValueStore for B {
    fn get<'a>(&'a self, key: &'a str) -> KvFuture<'a, Option<Vec<u8>>> {
        Box::pin(KeyValueStore::get(self, key))
    }

    fn get_versioned<'a>(&'a self, key: &'a str) -> KvFuture<'a, Option<StoredValue>> {
        Box::pin(KeyValueStore::get_versioned(self, key))
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a [u8],
        ttl: Option<Duration>,
    ) -> KvFuture<'a, Version> {
        Box::pin(KeyValueStore::set(self, key, value, ttl))
    }

    fn delete<'a>(&'a self, key: &'a str) -> KvFuture<'a, bool> {
        Box::pin(KeyValueStore::delete(self, key))
    }

    fn compare_and_delete<'a>(&'a self, key: &'a str, expected: Version) -> KvFuture<'a, bool> {
        Box::pin(KeyValueStore::compare_and_delete(self, key, expected))
    }

    fn compare_and_set<'a>(
        &'a self,
        key: &'a str,
        expected: CasExpected,
        next: &'a [u8],
        ttl: Option<Duration>,
    ) -> KvFuture<'a, CasOutcome> {
        Box::pin(KeyValueStore::compare_and_set(
            self, key, expected, next, ttl,
        ))
    }

    fn scan<'a>(
        &'a self,
        prefix: &'a str,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> KvFuture<'a, ScanPage> {
        Box::pin(KeyValueStore::scan(self, prefix, cursor, limit))
    }

    fn scan_all<'a>(
        &'a self,
        prefix: &'a str,
        page_size: usize,
    ) -> KvFuture<'a, Vec<(String, Vec<u8>)>> {
        Box::pin(KeyValueStore::scan_all(self, prefix, page_size))
    }
}

/// Cheaply cloneable, type-erased [`KeyValueStore`] handle hiding the concrete storage
/// backend (`MemoryStore`, SQLite, PostgreSQL, Redis/Valkey) behind an internal [`Arc`].
#[derive(Clone)]
pub struct DynKeyValueStore {
    inner: Arc<dyn ErasedKeyValueStore>,
}

impl DynKeyValueStore {
    /// Erase any [`KeyValueStore`] behind a [`DynKeyValueStore`].
    ///
    /// Passing an already-erased [`DynKeyValueStore`] reuses its existing [`Arc`]
    /// without adding another layer of indirection.
    #[must_use]
    pub fn new<B: KeyValueStore + 'static>(store: B) -> Self {
        let any: &dyn Any = &store;
        if let Some(existing) = any.downcast_ref::<Self>() {
            return existing.clone();
        }
        Self {
            inner: Arc::new(store),
        }
    }
}

impl fmt::Debug for DynKeyValueStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynKeyValueStore").finish_non_exhaustive()
    }
}

impl KeyValueStore for DynKeyValueStore {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.inner.get(key).await
    }

    async fn get_versioned(&self, key: &str) -> Result<Option<StoredValue>, StorageError> {
        self.inner.get_versioned(key).await
    }

    async fn set(
        &self,
        key: &str,
        value: &[u8],
        ttl: Option<Duration>,
    ) -> Result<Version, StorageError> {
        self.inner.set(key, value, ttl).await
    }

    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        self.inner.delete(key).await
    }

    async fn compare_and_delete(&self, key: &str, expected: Version) -> Result<bool, StorageError> {
        self.inner.compare_and_delete(key, expected).await
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: CasExpected,
        next: &[u8],
        ttl: Option<Duration>,
    ) -> Result<CasOutcome, StorageError> {
        self.inner.compare_and_set(key, expected, next, ttl).await
    }

    async fn scan(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<ScanPage, StorageError> {
        self.inner.scan(prefix, cursor, limit).await
    }

    async fn scan_all(
        &self,
        prefix: &str,
        page_size: usize,
    ) -> Result<Vec<(String, Vec<u8>)>, StorageError> {
        self.inner.scan_all(prefix, page_size).await
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<DynKeyValueStore>();
};

// ============================================================================
// K01: Formal Distributed Key-Value Store Contract Specification
// ============================================================================

/// Atomicity scope declared for a distributed KV operation (`K01`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KvAtomicityScope {
    /// Atomic and linearizable within the single shard owning the target key.
    SingleKeyAtomic,
    /// Multi-key read-only pagination across shards; NOT a cross-key snapshot transaction.
    MultiKeyNonTransactionalScan,
    /// Multi-key atomic transactions are explicitly outside the `KeyValueStore` contract.
    MultiKeyTransactionUnsupported,
}

/// Consistency guarantee for reads and writes on a distributed KV shard (`K01`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KvConsistencyModel {
    /// Linearizable quorum read (`ReadIndex`) and quorum write (Multi-Paxos majority commit).
    LinearizableQuorum,
}

/// Clock model governing distributed key expiration (`TTL`) across failover and PITR (`K01`, `K04`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KvTtlClockModel {
    /// Logical monotonic leader timestamp (`max(local_wall_ms, prev_log_ts_ms)`) replicated
    /// inside every committed log entry; bounded clock skew violations are surfaced explicitly.
    ReplicatedMonotonicLogicalMs,
}

/// Policy governing opaque prefix-scan cursors across online shard `split` / `merge` (`K01`, `K05`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KvCursorPolicy {
    /// Opaque base64/JSON token carrying `(last_returned_key, prefix, topology_epoch)`.
    /// On split/merge, the next page either resumes deterministically strictly after
    /// `last_returned_key` across the updated routing table OR returns an explicit
    /// `CursorInvalidated` error — silent truncation is strictly forbidden.
    OpaqueKeyAndEpochResumeOrInvalidate,
}

/// Formal specification entry for one distributed [`KeyValueStore`] operation (`K01`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KvOperationContract {
    /// Method name on [`KeyValueStore`].
    pub operation: &'static str,
    /// Atomicity boundary separating single-key ops from multi-key scans/transactions.
    pub atomicity: KvAtomicityScope,
    /// Verifiable expected outcome under normal quorum operation.
    pub expected_outcome: &'static str,
    /// Concrete failure / forbidden counterexample that conformance and linearizability tests enforce.
    pub counterexample: &'static str,
}

/// Complete formal contract for distributed [`KeyValueStore`] implementations (`K01` -> `K02..K07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DistributedKvContract {
    /// Consistency model for single-key operations.
    pub consistency: KvConsistencyModel,
    /// Clock model for distributed TTL evaluation.
    pub ttl_clock: KvTtlClockModel,
    /// Opaque cursor and topology-change invalidation rule.
    pub cursor_policy: KvCursorPolicy,
    /// Whether versions strictly increase across `delete` + recreate (never reset to `Version(1)`).
    pub monotonic_version_across_delete: bool,
    /// Behavior when a shard loses majority quorum.
    pub quorum_loss_behavior: &'static str,
    /// Per-operation verifiable outcomes and counterexamples.
    pub operations: &'static [KvOperationContract],
}

/// Canonical Relega `0.5.0` distributed KV contract (`K01`), documented in
/// `docs/architecture/distributed-kv-contract.md` and enforced by `K02`–`K06`.
pub const DISTRIBUTED_KV_CONTRACT: DistributedKvContract = DistributedKvContract {
    consistency: KvConsistencyModel::LinearizableQuorum,
    ttl_clock: KvTtlClockModel::ReplicatedMonotonicLogicalMs,
    cursor_policy: KvCursorPolicy::OpaqueKeyAndEpochResumeOrInvalidate,
    monotonic_version_across_delete: true,
    quorum_loss_behavior: "Return StorageError::Backend(Unavailable) or timeout; never return Ok(_) or stale uncommitted writes without majority quorum",
    operations: &[
        KvOperationContract {
            operation: "get / get_versioned",
            atomicity: KvAtomicityScope::SingleKeyAtomic,
            expected_outcome: "Linearizable ReadIndex returns latest committed value & Version (or None if absent/expired at replicated logical clock)",
            counterexample: "Stale follower or deposed leader returning a pre-write or already-expired value after quorum commit",
        },
        KvOperationContract {
            operation: "set (with optional TTL)",
            atomicity: KvAtomicityScope::SingleKeyAtomic,
            expected_outcome: "Commits via shard Multi-Paxos quorum, assigns strictly greater Version (even after prior delete), and stores logical expires_at_ms",
            counterexample: "Version resetting to Version(1) after delete+recreate or returning Ok without quorum fsync",
        },
        KvOperationContract {
            operation: "delete / compare_and_delete",
            atomicity: KvAtomicityScope::SingleKeyAtomic,
            expected_outcome: "Removes live key via quorum commit while retaining version tombstone so subsequent recreate receives Version(prev + 1); CAD checks exact Version",
            counterexample: "Stale CAD with pre-update Version deleting a newer value or erasing version monotonicity",
        },
        KvOperationContract {
            operation: "compare_and_set",
            atomicity: KvAtomicityScope::SingleKeyAtomic,
            expected_outcome: "At most one concurrent CAS for the same CasExpected succeeds; losers receive CasOutcome::Conflict without mutating value or version",
            counterexample: "Two concurrent CAS operations with the same Version(v) both returning CasOutcome::Updated",
        },
        KvOperationContract {
            operation: "scan (prefix pagination)",
            atomicity: KvAtomicityScope::MultiKeyNonTransactionalScan,
            expected_outcome: "Returns all live keys matching prefix across shard ranges using opaque cursor; split/merge resumes cleanly after last_key or returns explicit invalidation",
            counterexample: "Silent truncation or skipped shard range when a shard splits/merges mid-pagination",
        },
        KvOperationContract {
            operation: "multi_key_transaction",
            atomicity: KvAtomicityScope::MultiKeyTransactionUnsupported,
            expected_outcome: "Explicitly out of scope for KeyValueStore; cross-key atomicity belongs to single-aggregate ownership or durable sagas (X08)",
            counterexample: "Silently executing non-atomic two-key writes across shards while claiming transactional isolation",
        },
    ],
};
