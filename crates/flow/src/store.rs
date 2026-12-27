//! Pluggable [`FlowStore`] persistence contract and [`KvFlowStore`] adapter over `S1` [`KeyValueStore`].

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use relega_storage::{CasExpected, CasOutcome, KeyValueStore, StorageError, Version};
use thiserror::Error;

/// Stored raw flow bytes together with their optimistic-concurrency [`Version`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFlowRecord {
    /// Versioned JSON envelope bytes.
    pub bytes: Vec<u8>,
    /// Backend CAS version observed on read.
    pub version: Version,
}

/// Outcome of an atomic [`FlowStore::save_raw`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Precondition matched and the record was saved at the returned [`Version`].
    Saved(Version),
    /// Concurrent writer modified or deleted the record.
    Conflict,
}

/// Errors returned by [`FlowStore`] implementations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlowStoreError {
    /// Underlying key-value storage backend failed.
    #[error("flow storage error: {0}")]
    Storage(#[from] StorageError),
    /// One of the scoping key components was empty or contained NUL bytes.
    #[error("invalid flow storage key component")]
    InvalidKey,
}

/// Storage abstraction for persistent flow instances (`D2`).
///
/// Logical expiration (`ttl_ms` / `wait_timeout_at_ms`) lives inside the serialized
/// record rather than as an equal backend TTL so expired records remain readable
/// until `on_timeout` deletes them (`AC-D2.4`).
pub trait FlowStore: Send + Sync {
    /// Load the active raw record for `(bot_key, session_key, flow_name)`.
    fn load_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> impl Future<Output = Result<Option<StoredFlowRecord>, FlowStoreError>> + Send;

    /// Atomically save `bytes` when the current backend version matches `expected`
    /// (`None` means key must be absent).
    fn save_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        expected: Option<Version>,
        bytes: &[u8],
    ) -> impl Future<Output = Result<SaveOutcome, FlowStoreError>> + Send;

    /// Unconditionally overwrite the record (used when replacing an expired or fresh instance).
    fn put_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        bytes: &[u8],
    ) -> impl Future<Output = Result<Version, FlowStoreError>> + Send;

    /// Delete the active record for `(bot_key, session_key, flow_name)`.
    fn delete(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> impl Future<Output = Result<bool, FlowStoreError>> + Send;

    /// Atomically delete the active record only if its backend version matches `expected` (`AC-D2.5`).
    ///
    /// Returns `Ok(true)` if the matching version was deleted, or `Ok(false)` if a concurrent
    /// writer already updated or removed the record.
    fn delete_if_version(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        expected: Version,
    ) -> impl Future<Output = Result<bool, FlowStoreError>> + Send;

    /// List all active flow records for `(bot_key, session_key)` (used by `D3` multi-flow dispatch).
    fn list_for_session(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> impl Future<Output = Result<Vec<(String, Vec<u8>)>, FlowStoreError>> + Send;
}

/// [`FlowStore`] backed by any `S1` [`KeyValueStore`] (`MemoryStore`, SQLite, PostgreSQL, Redis).
///
/// Uses length-delimited keys `flow:<bot_len>:<bot>:<sess_len>:<sess>:<flow_name>`
/// so two bots or channels never collide. Physical KV TTL defaults to `None` so
/// expired flows survive long enough for `on_timeout` to execute (`AC-D2.4`).
#[derive(Clone, Debug)]
pub struct KvFlowStore<B> {
    backend: B,
    gc_ttl: Option<Duration>,
}

impl<B> KvFlowStore<B> {
    /// Wrap `backend` with zero physical auto-expiration (recommended for `AC-D2.4`).
    pub const fn new(backend: B) -> Self {
        Self {
            backend,
            gc_ttl: None,
        }
    }

    /// Configure an optional physical garbage-collection TTL strictly longer than
    /// any logical flow TTL so abandoned instances eventually expire from KV storage.
    #[must_use]
    pub const fn with_gc_ttl(mut self, gc_ttl: Option<Duration>) -> Self {
        self.gc_ttl = gc_ttl;
        self
    }

    /// Borrow the underlying [`KeyValueStore`].
    pub const fn backend(&self) -> &B {
        &self.backend
    }
}

fn validate_part(part: &str) -> Result<(), FlowStoreError> {
    if part.is_empty() || part.contains('\0') {
        return Err(FlowStoreError::InvalidKey);
    }
    Ok(())
}

/// Compute the collision-free length-delimited storage key for one flow instance.
pub fn flow_storage_key(
    bot_key: &str,
    session_key: &str,
    flow_name: &str,
) -> Result<String, FlowStoreError> {
    validate_part(bot_key)?;
    validate_part(session_key)?;
    validate_part(flow_name)?;
    Ok(format!(
        "flow:{}:{bot_key}:{}:{session_key}:{flow_name}",
        bot_key.len(),
        session_key.len(),
    ))
}

fn session_prefix(bot_key: &str, session_key: &str) -> Result<String, FlowStoreError> {
    validate_part(bot_key)?;
    validate_part(session_key)?;
    Ok(format!(
        "flow:{}:{bot_key}:{}:{session_key}:",
        bot_key.len(),
        session_key.len(),
    ))
}

impl<B: KeyValueStore> FlowStore for KvFlowStore<B> {
    async fn load_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> Result<Option<StoredFlowRecord>, FlowStoreError> {
        let key = flow_storage_key(bot_key, session_key, flow_name)?;
        let Some(stored) = self.backend.get_versioned(&key).await? else {
            return Ok(None);
        };
        Ok(Some(StoredFlowRecord {
            bytes: stored.value,
            version: stored.version,
        }))
    }

    async fn save_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        expected: Option<Version>,
        bytes: &[u8],
    ) -> Result<SaveOutcome, FlowStoreError> {
        let key = flow_storage_key(bot_key, session_key, flow_name)?;
        let cas = match expected {
            Some(ver) => CasExpected::Version(ver),
            None => CasExpected::Absent,
        };
        match self
            .backend
            .compare_and_set(&key, cas, bytes, self.gc_ttl)
            .await?
        {
            CasOutcome::Applied(ver) => Ok(SaveOutcome::Saved(ver)),
            CasOutcome::Conflict(_) => Ok(SaveOutcome::Conflict),
        }
    }

    async fn put_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        bytes: &[u8],
    ) -> Result<Version, FlowStoreError> {
        let key = flow_storage_key(bot_key, session_key, flow_name)?;
        Ok(self.backend.set(&key, bytes, self.gc_ttl).await?)
    }

    async fn delete(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> Result<bool, FlowStoreError> {
        let key = flow_storage_key(bot_key, session_key, flow_name)?;
        Ok(self.backend.delete(&key).await?)
    }

    async fn delete_if_version(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        expected: Version,
    ) -> Result<bool, FlowStoreError> {
        let key = flow_storage_key(bot_key, session_key, flow_name)?;
        Ok(self.backend.compare_and_delete(&key, expected).await?)
    }

    async fn list_for_session(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, FlowStoreError> {
        let prefix = session_prefix(bot_key, session_key)?;
        let entries = self.backend.scan_all(&prefix, 64).await?;
        Ok(entries
            .into_iter()
            .filter_map(|(k, v)| {
                k.strip_prefix(&prefix)
                    .map(|flow_name| (flow_name.to_owned(), v))
            })
            .collect())
    }
}

type FlowStoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, FlowStoreError>> + Send + 'a>>;

trait ErasedFlowStore: Send + Sync {
    fn load_raw<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
    ) -> FlowStoreFuture<'a, Option<StoredFlowRecord>>;
    fn save_raw<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
        expected: Option<Version>,
        bytes: &'a [u8],
    ) -> FlowStoreFuture<'a, SaveOutcome>;
    fn put_raw<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
        bytes: &'a [u8],
    ) -> FlowStoreFuture<'a, Version>;
    fn delete<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
    ) -> FlowStoreFuture<'a, bool>;
    fn delete_if_version<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
        expected: Version,
    ) -> FlowStoreFuture<'a, bool>;
    fn list_for_session<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
    ) -> FlowStoreFuture<'a, Vec<(String, Vec<u8>)>>;
}

impl<S: FlowStore + 'static> ErasedFlowStore for S {
    fn load_raw<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
    ) -> FlowStoreFuture<'a, Option<StoredFlowRecord>> {
        Box::pin(FlowStore::load_raw(self, bot_key, session_key, flow_name))
    }

    fn save_raw<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
        expected: Option<Version>,
        bytes: &'a [u8],
    ) -> FlowStoreFuture<'a, SaveOutcome> {
        Box::pin(FlowStore::save_raw(
            self,
            bot_key,
            session_key,
            flow_name,
            expected,
            bytes,
        ))
    }

    fn put_raw<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
        bytes: &'a [u8],
    ) -> FlowStoreFuture<'a, Version> {
        Box::pin(FlowStore::put_raw(
            self,
            bot_key,
            session_key,
            flow_name,
            bytes,
        ))
    }

    fn delete<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
    ) -> FlowStoreFuture<'a, bool> {
        Box::pin(FlowStore::delete(self, bot_key, session_key, flow_name))
    }

    fn delete_if_version<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
        flow_name: &'a str,
        expected: Version,
    ) -> FlowStoreFuture<'a, bool> {
        Box::pin(FlowStore::delete_if_version(
            self,
            bot_key,
            session_key,
            flow_name,
            expected,
        ))
    }

    fn list_for_session<'a>(
        &'a self,
        bot_key: &'a str,
        session_key: &'a str,
    ) -> FlowStoreFuture<'a, Vec<(String, Vec<u8>)>> {
        Box::pin(FlowStore::list_for_session(self, bot_key, session_key))
    }
}

/// Cheaply cloneable, type-erased [`FlowStore`] handle hiding the concrete storage backend
/// behind an internal [`Arc`].
#[derive(Clone)]
pub struct DynFlowStore {
    inner: Arc<dyn ErasedFlowStore>,
}

impl DynFlowStore {
    /// Erase any [`FlowStore`] behind a [`DynFlowStore`].
    ///
    /// Passing an already-erased [`DynFlowStore`] reuses its existing [`Arc`] without
    /// adding another layer of indirection.
    #[must_use]
    pub fn new<S: FlowStore + 'static>(store: S) -> Self {
        let any: &dyn Any = &store;
        if let Some(existing) = any.downcast_ref::<Self>() {
            return existing.clone();
        }
        Self {
            inner: Arc::new(store),
        }
    }
}

impl fmt::Debug for DynFlowStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynFlowStore").finish_non_exhaustive()
    }
}

impl FlowStore for DynFlowStore {
    async fn load_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> Result<Option<StoredFlowRecord>, FlowStoreError> {
        self.inner.load_raw(bot_key, session_key, flow_name).await
    }

    async fn save_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        expected: Option<Version>,
        bytes: &[u8],
    ) -> Result<SaveOutcome, FlowStoreError> {
        self.inner
            .save_raw(bot_key, session_key, flow_name, expected, bytes)
            .await
    }

    async fn put_raw(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        bytes: &[u8],
    ) -> Result<Version, FlowStoreError> {
        self.inner
            .put_raw(bot_key, session_key, flow_name, bytes)
            .await
    }

    async fn delete(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
    ) -> Result<bool, FlowStoreError> {
        self.inner.delete(bot_key, session_key, flow_name).await
    }

    async fn delete_if_version(
        &self,
        bot_key: &str,
        session_key: &str,
        flow_name: &str,
        expected: Version,
    ) -> Result<bool, FlowStoreError> {
        self.inner
            .delete_if_version(bot_key, session_key, flow_name, expected)
            .await
    }

    async fn list_for_session(
        &self,
        bot_key: &str,
        session_key: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, FlowStoreError> {
        self.inner.list_for_session(bot_key, session_key).await
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<DynFlowStore>();
};
