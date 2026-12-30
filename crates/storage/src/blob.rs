//! Portable binary blob storage contracts ([`BlobStore`]), bounded in-memory backend
//! ([`MemoryBlobStore`]), and persistent [`KeyValueStore`]-backed adapter ([`KvBlobStore`]).
//!
//! Blobs are size-bounded, keyed either explicitly or by content SHA-256 (`"sha256:<hex>"`)
//! using [`crate::file_cache::sha256_hex`], and verified against their stored digest on read.

use std::collections::{BTreeMap, VecDeque};
use std::future::{Future, ready};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::file_cache::sha256_hex;
use crate::kv::{BackendErrorKind, KeyValueStore, StorageError};

/// Default maximum permitted blob payload size (20 MiB).
pub const DEFAULT_MAX_BLOB_BYTES: u64 = 20 * 1024 * 1024;

/// Default maximum entry count retained by [`MemoryBlobStore`].
pub const DEFAULT_MEMORY_BLOB_CAPACITY: usize = 1024;

/// Default key prefix used by [`KvBlobStore`].
pub const DEFAULT_KV_BLOB_PREFIX: &str = "blob:";

/// Reference to a stored binary blob returned by [`BlobStore::put`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlobRef {
    /// Retrieval key assigned to the stored blob.
    pub key: String,
    /// Lowercase 64-character hex SHA-256 digest of the stored bytes.
    pub sha256: String,
    /// MIME media type recorded for the blob (e.g. `"image/png"`).
    pub mime_type: String,
    /// Exact payload length in bytes.
    pub size_bytes: u64,
}

/// Binary blob payload returned by [`BlobStore::get`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobData {
    /// Raw blob bytes.
    pub bytes: Vec<u8>,
    /// MIME media type recorded for the blob.
    pub mime_type: String,
    /// Lowercase 64-character hex SHA-256 digest of `bytes`.
    pub sha256: String,
}

/// Errors returned by [`BlobStore`] operations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum BlobStoreError {
    /// Requested blob key was not found.
    #[error("blob not found: {0}")]
    NotFound(String),
    /// Blob payload exceeded the configured byte limit.
    #[error("blob size {size} bytes exceeds limit {limit} bytes")]
    TooLarge {
        /// Actual payload length in bytes.
        size: u64,
        /// Maximum allowed payload length in bytes.
        limit: u64,
    },
    /// Supplied blob key failed validation.
    #[error("invalid blob key: {0}")]
    InvalidKey(String),
    /// Underlying [`KeyValueStore`] or storage backend failure.
    #[error("blob storage error: {0}")]
    Storage(#[from] StorageError),
}

/// Boxed `Send` future returned by async [`BlobStore`] methods.
pub type BlobFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Object-safe asynchronous binary blob storage contract.
pub trait BlobStore: Send + Sync {
    /// Maximum permitted blob payload size in bytes (defaults to [`DEFAULT_MAX_BLOB_BYTES`]).
    fn max_blob_bytes(&self) -> u64 {
        DEFAULT_MAX_BLOB_BYTES
    }

    /// Store `bytes` tagged with `mime_type` under an optional explicit `key`.
    ///
    /// When `key` is `None`, implementations assign a deterministic content-addressed key of the
    /// form `"sha256:<hex>"`.
    fn put<'a>(
        &'a self,
        key: Option<&'a str>,
        mime_type: &'a str,
        bytes: &'a [u8],
    ) -> BlobFuture<'a, Result<BlobRef, BlobStoreError>>;

    /// Fetch the blob stored under `key`, returning `Ok(None)` when absent.
    fn get<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Result<Option<BlobData>, BlobStoreError>>;

    /// Delete the blob stored under `key`, returning `Ok(true)` if an entry was removed.
    fn delete<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Result<bool, BlobStoreError>>;
}

fn validate_blob_key(key: &str) -> Result<(), BlobStoreError> {
    if key.is_empty() {
        return Err(BlobStoreError::InvalidKey(String::from(
            "blob key must not be empty",
        )));
    }
    if key.contains("..") {
        return Err(BlobStoreError::InvalidKey(format!(
            "blob key must not contain '..': {key}"
        )));
    }
    if key.chars().any(char::is_control) {
        return Err(BlobStoreError::InvalidKey(String::from(
            "blob key must not contain control characters",
        )));
    }
    Ok(())
}

fn check_blob_size(bytes: &[u8], limit: u64) -> Result<u64, BlobStoreError> {
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if size > limit {
        return Err(BlobStoreError::TooLarge { size, limit });
    }
    Ok(size)
}

#[derive(Debug, Default)]
struct MemoryBlobState {
    entries: BTreeMap<String, BlobData>,
    order: VecDeque<String>,
}

/// Bounded in-memory [`BlobStore`] that evicts the oldest entry when full.
#[derive(Clone, Debug)]
pub struct MemoryBlobStore {
    state: Arc<Mutex<MemoryBlobState>>,
    max_entries: usize,
    max_blob_bytes: u64,
}

impl Default for MemoryBlobStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryBlobStore {
    /// Create a [`MemoryBlobStore`] with [`DEFAULT_MEMORY_BLOB_CAPACITY`] and
    /// [`DEFAULT_MAX_BLOB_BYTES`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(MemoryBlobState::default())),
            max_entries: DEFAULT_MEMORY_BLOB_CAPACITY,
            max_blob_bytes: DEFAULT_MAX_BLOB_BYTES,
        }
    }

    /// Create a [`MemoryBlobStore`] bounded to `max_entries` blobs.
    #[must_use]
    pub fn with_capacity(max_entries: usize) -> Self {
        Self::new().with_max_entries(max_entries)
    }

    /// Override the maximum number of retained blobs before evicting the oldest entry.
    #[must_use]
    pub const fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries;
        self
    }

    /// Override the maximum accepted blob payload size in bytes.
    #[must_use]
    pub const fn with_max_blob_bytes(mut self, max_blob_bytes: u64) -> Self {
        self.max_blob_bytes = max_blob_bytes;
        self
    }

    /// Configured maximum number of blobs retained in memory.
    #[must_use]
    pub const fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Number of blobs currently stored in memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .len()
    }

    /// Whether no blobs are currently stored in memory.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn put_sync(
        &self,
        key: Option<&str>,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<BlobRef, BlobStoreError> {
        if let Some(explicit) = key {
            validate_blob_key(explicit)?;
        }
        let size_bytes = check_blob_size(bytes, self.max_blob_bytes)?;
        let sha256 = sha256_hex(bytes);
        let resolved_key = key.map_or_else(|| format!("sha256:{sha256}"), str::to_owned);
        let data = BlobData {
            bytes: bytes.to_vec(),
            mime_type: mime_type.to_owned(),
            sha256: sha256.clone(),
        };

        if self.max_entries > 0 {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.entries.contains_key(&resolved_key) {
                let _ = state.entries.insert(resolved_key.clone(), data);
                state.order.retain(|k| k != &resolved_key);
                state.order.push_back(resolved_key.clone());
            } else {
                while state.entries.len() >= self.max_entries {
                    let Some(oldest) = state.order.pop_front() else {
                        break;
                    };
                    let _ = state.entries.remove(&oldest);
                }
                state.order.push_back(resolved_key.clone());
                let _ = state.entries.insert(resolved_key.clone(), data);
            }
        }

        Ok(BlobRef {
            key: resolved_key,
            sha256,
            mime_type: mime_type.to_owned(),
            size_bytes,
        })
    }

    fn get_sync(&self, key: &str) -> Result<Option<BlobData>, BlobStoreError> {
        validate_blob_key(key)?;
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(state.entries.get(key).cloned())
    }

    fn delete_sync(&self, key: &str) -> Result<bool, BlobStoreError> {
        validate_blob_key(key)?;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = state.entries.remove(key).is_some();
        if removed {
            state.order.retain(|k| k != key);
        }
        Ok(removed)
    }
}

impl BlobStore for MemoryBlobStore {
    fn max_blob_bytes(&self) -> u64 {
        self.max_blob_bytes
    }

    fn put<'a>(
        &'a self,
        key: Option<&'a str>,
        mime_type: &'a str,
        bytes: &'a [u8],
    ) -> BlobFuture<'a, Result<BlobRef, BlobStoreError>> {
        Box::pin(ready(self.put_sync(key, mime_type, bytes)))
    }

    fn get<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Result<Option<BlobData>, BlobStoreError>> {
        Box::pin(ready(self.get_sync(key)))
    }

    fn delete<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Result<bool, BlobStoreError>> {
        Box::pin(ready(self.delete_sync(key)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct BlobMetadata {
    sha256: String,
    mime_type: String,
    size_bytes: u64,
}

/// Persistent [`BlobStore`] layered over any [`KeyValueStore`].
///
/// Each blob is stored under two deterministic keys derived from `prefix`:
/// `<prefix>meta:<key>` (JSON metadata) and `<prefix>data:<key>` (raw payload bytes).
#[derive(Clone, Debug)]
pub struct KvBlobStore<S> {
    store: S,
    prefix: String,
    max_blob_bytes: u64,
}

impl<S> KvBlobStore<S> {
    /// Wrap `store` using [`DEFAULT_KV_BLOB_PREFIX`] and [`DEFAULT_MAX_BLOB_BYTES`].
    #[must_use]
    pub fn new(store: S) -> Self {
        Self {
            store,
            prefix: String::from(DEFAULT_KV_BLOB_PREFIX),
            max_blob_bytes: DEFAULT_MAX_BLOB_BYTES,
        }
    }

    /// Override the key prefix used for metadata and payload keys (default `"blob:"`).
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Override the maximum accepted blob payload size in bytes.
    #[must_use]
    pub const fn with_max_blob_bytes(mut self, max_blob_bytes: u64) -> Self {
        self.max_blob_bytes = max_blob_bytes;
        self
    }

    /// Borrow the underlying [`KeyValueStore`].
    #[must_use]
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// Configured key prefix.
    #[must_use]
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Consume this adapter and return the underlying store.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.store
    }

    fn meta_key(&self, key: &str) -> String {
        format!("{}meta:{key}", self.prefix)
    }

    fn data_key(&self, key: &str) -> String {
        format!("{}data:{key}", self.prefix)
    }
}

impl<S: KeyValueStore> BlobStore for KvBlobStore<S> {
    fn max_blob_bytes(&self) -> u64 {
        self.max_blob_bytes
    }

    fn put<'a>(
        &'a self,
        key: Option<&'a str>,
        mime_type: &'a str,
        bytes: &'a [u8],
    ) -> BlobFuture<'a, Result<BlobRef, BlobStoreError>> {
        Box::pin(async move {
            if let Some(explicit) = key {
                validate_blob_key(explicit)?;
            }
            let size_bytes = check_blob_size(bytes, self.max_blob_bytes)?;
            let sha256 = sha256_hex(bytes);
            let resolved_key = key.map_or_else(|| format!("sha256:{sha256}"), str::to_owned);
            let meta = BlobMetadata {
                sha256: sha256.clone(),
                mime_type: mime_type.to_owned(),
                size_bytes,
            };
            let meta_bytes = serde_json::to_vec(&meta)
                .map_err(|e| StorageError::backend(BackendErrorKind::Io, e.to_string()))?;

            // Persist raw payload before metadata so a partial failure never leaves metadata
            // pointing to absent payload bytes.
            let data_key = self.data_key(&resolved_key);
            let meta_key = self.meta_key(&resolved_key);
            let _ = self.store.set(&data_key, bytes, None).await?;
            let _ = self.store.set(&meta_key, &meta_bytes, None).await?;

            Ok(BlobRef {
                key: resolved_key,
                sha256,
                mime_type: mime_type.to_owned(),
                size_bytes,
            })
        })
    }

    fn get<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Result<Option<BlobData>, BlobStoreError>> {
        Box::pin(async move {
            validate_blob_key(key)?;
            let meta_key = self.meta_key(key);
            let Some(meta_raw) = self.store.get(&meta_key).await? else {
                return Ok(None);
            };
            let meta: BlobMetadata = serde_json::from_slice(&meta_raw).map_err(|e| {
                StorageError::backend(
                    BackendErrorKind::Corruption,
                    format!("corrupt blob metadata for '{key}': {e}"),
                )
            })?;
            let data_key = self.data_key(key);
            let Some(bytes) = self.store.get(&data_key).await? else {
                return Err(BlobStoreError::Storage(StorageError::backend(
                    BackendErrorKind::Corruption,
                    format!("missing blob payload for '{key}'"),
                )));
            };
            let actual_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            if actual_size != meta.size_bytes {
                return Err(BlobStoreError::Storage(StorageError::backend(
                    BackendErrorKind::Corruption,
                    format!(
                        "blob size mismatch for '{key}': expected {} bytes, got {actual_size}",
                        meta.size_bytes
                    ),
                )));
            }
            let actual_sha256 = sha256_hex(&bytes);
            if actual_sha256 != meta.sha256 {
                return Err(BlobStoreError::Storage(StorageError::backend(
                    BackendErrorKind::Corruption,
                    format!("blob sha256 mismatch for '{key}'"),
                )));
            }
            Ok(Some(BlobData {
                bytes,
                mime_type: meta.mime_type,
                sha256: meta.sha256,
            }))
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Result<bool, BlobStoreError>> {
        Box::pin(async move {
            validate_blob_key(key)?;
            let meta_removed = self.store.delete(&self.meta_key(key)).await?;
            let data_removed = self.store.delete(&self.data_key(key)).await?;
            Ok(meta_removed || data_removed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv::MemoryStore;

    const _: () = {
        const fn assert_blob_store_object_safe(_: Option<&dyn BlobStore>) {}
        assert_blob_store_object_safe(None);
    };

    #[tokio::test]
    async fn memory_blob_store_put_get_delete_and_content_addressing() {
        let store = MemoryBlobStore::new();
        assert!(store.is_empty());
        assert_eq!(store.max_blob_bytes(), DEFAULT_MAX_BLOB_BYTES);

        let payload = b"hello blob world";
        let expected_hash = sha256_hex(payload);
        let blob_ref = store
            .put(None, "text/plain", payload)
            .await
            .expect("put content-addressed");
        assert_eq!(blob_ref.key, format!("sha256:{expected_hash}"));
        assert_eq!(blob_ref.sha256, expected_hash);
        assert_eq!(blob_ref.mime_type, "text/plain");
        assert_eq!(
            blob_ref.size_bytes,
            u64::try_from(payload.len()).expect("len")
        );
        assert_eq!(store.len(), 1);

        let fetched = store
            .get(&blob_ref.key)
            .await
            .expect("get")
            .expect("present");
        assert_eq!(fetched.bytes, payload);
        assert_eq!(fetched.mime_type, "text/plain");
        assert_eq!(fetched.sha256, expected_hash);

        assert!(store.delete(&blob_ref.key).await.expect("delete"));
        assert!(!store.delete(&blob_ref.key).await.expect("delete twice"));
        assert_eq!(store.get(&blob_ref.key).await.expect("get deleted"), None);
        assert!(store.is_empty());
    }

    #[tokio::test]
    async fn memory_blob_store_evicts_oldest_and_refreshes_on_overwrite() {
        let store = MemoryBlobStore::with_capacity(2);
        let _ = store
            .put(Some("k1"), "image/png", b"one")
            .await
            .expect("k1");
        let _ = store
            .put(Some("k2"), "image/png", b"two")
            .await
            .expect("k2");
        assert_eq!(store.len(), 2);

        // Overwriting k1 refreshes its age so k2 becomes the oldest entry.
        let _ = store
            .put(Some("k1"), "image/png", b"one-v2")
            .await
            .expect("k1 overwrite");
        assert_eq!(store.len(), 2);

        let _ = store
            .put(Some("k3"), "image/png", b"three")
            .await
            .expect("k3 evicts k2");
        assert_eq!(store.len(), 2);
        assert_eq!(store.get("k2").await.expect("get k2"), None);
        assert_eq!(
            store
                .get("k1")
                .await
                .expect("get k1")
                .expect("k1 present")
                .bytes,
            b"one-v2"
        );
        assert_eq!(
            store
                .get("k3")
                .await
                .expect("get k3")
                .expect("k3 present")
                .bytes,
            b"three"
        );
    }

    #[tokio::test]
    async fn memory_blob_store_rejects_oversized_and_invalid_keys() {
        let store = MemoryBlobStore::new().with_max_blob_bytes(4);
        assert_eq!(store.max_blob_bytes(), 4);

        let err = store
            .put(Some("ok"), "application/octet-stream", b"12345")
            .await
            .expect_err("must reject > limit");
        assert_eq!(err, BlobStoreError::TooLarge { size: 5, limit: 4 });

        for bad_key in [
            "",
            "../escape",
            "dir/../file",
            "bad\0key",
            "bad\nkey",
            "tab\tkey",
        ] {
            assert!(matches!(
                store.put(Some(bad_key), "text/plain", b"a").await,
                Err(BlobStoreError::InvalidKey(_))
            ));
            assert!(matches!(
                store.get(bad_key).await,
                Err(BlobStoreError::InvalidKey(_))
            ));
            assert!(matches!(
                store.delete(bad_key).await,
                Err(BlobStoreError::InvalidKey(_))
            ));
        }
    }

    #[tokio::test]
    async fn kv_blob_store_roundtrip_size_limit_invalid_keys_and_sha256_verification() {
        let kv = MemoryStore::default();
        let store = KvBlobStore::new(kv.clone())
            .with_prefix("att:")
            .with_max_blob_bytes(16);
        assert_eq!(store.prefix(), "att:");
        assert_eq!(store.max_blob_bytes(), 16);

        let payload = b"binary-payload!";
        let expected_hash = sha256_hex(payload);

        // Content-addressed put/get
        let auto_ref = store
            .put(None, "application/pdf", payload)
            .await
            .expect("put auto");
        assert_eq!(auto_ref.key, format!("sha256:{expected_hash}"));
        assert_eq!(auto_ref.sha256, expected_hash);
        assert_eq!(auto_ref.size_bytes, 15);

        let got = store
            .get(&auto_ref.key)
            .await
            .expect("get auto")
            .expect("exists");
        assert_eq!(got.bytes, payload);
        assert_eq!(got.mime_type, "application/pdf");
        assert_eq!(got.sha256, expected_hash);

        // Explicit key put + deterministic underlying KV layout
        let explicit = store
            .put(Some("uploads/doc.bin"), "application/octet-stream", b"abcd")
            .await
            .expect("put explicit");
        assert_eq!(explicit.key, "uploads/doc.bin");
        assert!(
            kv.get("att:meta:uploads/doc.bin")
                .await
                .expect("raw meta")
                .is_some()
        );
        assert_eq!(
            kv.get("att:data:uploads/doc.bin").await.expect("raw data"),
            Some(b"abcd".to_vec())
        );

        // Tampering with stored payload triggers SHA-256 verification corruption error.
        let _ = kv
            .set("att:data:uploads/doc.bin", b"abce", None)
            .await
            .expect("tamper");
        let corrupt = store
            .get("uploads/doc.bin")
            .await
            .expect_err("must detect sha256 mismatch");
        assert!(matches!(
            corrupt,
            BlobStoreError::Storage(ref err) if err.backend_kind() == Some(BackendErrorKind::Corruption)
        ));

        // TooLarge enforcement
        let too_big = store
            .put(Some("big"), "application/octet-stream", &[0_u8; 17])
            .await
            .expect_err("too large");
        assert_eq!(
            too_big,
            BlobStoreError::TooLarge {
                size: 17,
                limit: 16
            }
        );

        // Invalid key rejection
        for bad in ["", "a/../b", "x\0y", "line\rbreak"] {
            assert!(matches!(
                store.put(Some(bad), "text/plain", b"x").await,
                Err(BlobStoreError::InvalidKey(_))
            ));
            assert!(matches!(
                store.get(bad).await,
                Err(BlobStoreError::InvalidKey(_))
            ));
            assert!(matches!(
                store.delete(bad).await,
                Err(BlobStoreError::InvalidKey(_))
            ));
        }

        // Delete cleans both metadata and payload keys
        assert!(store.delete(&auto_ref.key).await.expect("delete"));
        assert!(!store.delete(&auto_ref.key).await.expect("delete twice"));
        assert_eq!(store.get(&auto_ref.key).await.expect("get absent"), None);
    }
}
