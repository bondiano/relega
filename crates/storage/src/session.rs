//! Versioned session persistence, owner epoch fencing, and shared [`SharedStore`].

use std::fmt;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::kv::{CasExpected, CasOutcome, KeyValueStore, StorageError, Version};

/// Controls when clean/unchanged turns write back to the backing store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistPolicy {
    /// Only write when the session changed (or a prior failed write remains dirty).
    PersistOnChange,
    /// Write on every handled turn to refresh the session TTL.
    PersistAlways,
}

/// Controls how a session handle reacts to backend read errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailurePolicy {
    /// Fail the turn immediately without running the handler or overwriting storage.
    FailUpdate,
    /// Serve a default view without permitting writes until a healthy read succeeds.
    ReadOnly,
    /// Fall back to default state and allow subsequent writes.
    UseDefault,
}

/// Controls how corrupt stored JSON payloads are handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorruptDataPolicy {
    /// Preserve the raw payload untouched and return an explicit decode error.
    Quarantine,
    /// Explicitly reset to default state on next write.
    ResetToDefault,
}

/// Application and channel scoping preventing cross-channel ID collisions
/// (for example identical numeric IDs in Telegram vs browser `WebSocket` sessions).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionScope {
    /// Application name or bot identifier.
    pub app: String,
    /// Channel identifier (`"telegram"`, `"web"`, `"discord"`, etc.).
    pub channel: String,
}

impl SessionScope {
    /// Construct a scoped key prefix for `(app, channel)`.
    pub fn new(app: impl Into<String>, channel: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            channel: channel.into(),
        }
    }

    fn storage_key(&self, key: &str) -> String {
        format!(
            "sess:{}:{}:{}:{}:{key}",
            self.app.len(),
            self.app,
            self.channel.len(),
            self.channel
        )
    }

    fn authority_key(&self, key: &str) -> String {
        format!(
            "auth:{}:{}:{}:{}:{key}",
            self.app.len(),
            self.app,
            self.channel.len(),
            self.channel
        )
    }
}

/// Monotonic owner authority token checked independently of session data revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerEpoch {
    /// Logical owner/node identifier.
    pub owner: String,
    /// Strictly increasing authority epoch.
    pub epoch: u64,
}

impl OwnerEpoch {
    /// Construct an owner epoch token.
    pub fn new(owner: impl Into<String>, epoch: u64) -> Self {
        Self {
            owner: owner.into(),
            epoch,
        }
    }
}

/// Errors produced while encoding, decoding, or migrating versioned session state.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CodecError {
    /// Serialized JSON was malformed.
    #[error("corrupt session JSON: {0}")]
    CorruptJson(String),
    /// Stored record version is newer than this binary supports.
    #[error("unsupported future session schema version {found} (max supported {max_supported})")]
    UnsupportedFutureVersion {
        /// Version stored on disk.
        found: u32,
        /// Highest version understood by this codec.
        max_supported: u32,
    },
    /// Migration from an older version failed without modifying the stored bytes.
    #[error("migration from v{from} failed: {reason}")]
    MigrationFailed {
        /// Source version.
        from: u32,
        /// Reason migration failed.
        reason: String,
    },
    /// Serialization failed.
    #[error("encode error: {0}")]
    Encode(String),
}

/// Application-owned session codec with explicit schema version and migration support.
pub trait SessionCodec<S>: Send + Sync {
    /// Current schema version written by [`Self::encode`].
    const CURRENT_VERSION: u32;

    /// Serialize `state` into a JSON value stored inside `{"v": CURRENT_VERSION, "d": ...}`.
    fn encode(&self, state: &S) -> Result<Value, CodecError>;

    /// Decode `raw` from schema `version` (`0` represents legacy unwrapped payloads).
    fn decode_version(&self, version: u32, raw: Value) -> Result<S, CodecError>;

    /// Optional fast path streaming `state` directly as JSON bytes into `out`,
    /// bypassing intermediate [`Value`] allocation.
    ///
    /// Return `Ok(false)` to fall back to [`Self::encode`].
    fn encode_json_into(&self, state: &S, out: &mut Vec<u8>) -> Result<bool, CodecError> {
        let _ = (state, out);
        Ok(false)
    }

    /// Optional fast path decoding `state` directly from raw JSON bytes at schema `version`,
    /// bypassing intermediate [`Value`] allocation.
    ///
    /// Return `Ok(None)` to fall back to [`Self::decode_version`].
    fn decode_json_slice(&self, version: u32, raw: &[u8]) -> Result<Option<S>, CodecError> {
        let _ = (version, raw);
        Ok(None)
    }
}

/// Errors returned by [`VersionedSessionStore`] and [`SharedStore`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionError {
    /// Underlying key-value storage backend failed.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// Stored payload was corrupt or failed schema migration; raw payload preserved.
    #[error("codec error: {source}")]
    Codec {
        /// Underlying codec/migration error.
        source: CodecError,
        /// Preserved raw bytes from storage when available.
        raw_payload: Option<Vec<u8>>,
    },
    /// Concurrent writer modified the session revision.
    #[error("session revision conflict")]
    RevisionConflict,
    /// Caller's [`OwnerEpoch`] is stale (a newer owner epoch holds write authority).
    #[error("stale owner epoch: writer no longer owns this session")]
    StaleOwnerEpoch,
    /// Session is in read-only fallback mode after a read error.
    #[error("session is currently read-only after a read error")]
    ReadOnly,
}

/// Result reported when evicting a [`SessionHandle`] from memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvictStatus {
    /// All committed changes were persisted cleanly.
    Clean,
    /// An unpersisted dirty state was lost on eviction; never misreported as saved.
    LostDirtyState,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredEnvelope {
    v: u32,
    d: Value,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    epoch: Option<OwnerEpoch>,
}

/// Live in-memory session handle attached to one key owner.
pub struct SessionHandle<S> {
    key: String,
    state: S,
    revision: u64,
    completed_seq: u64,
    store_version: Option<Version>,
    dirty: bool,
    read_only: bool,
    migrated_from_older: bool,
    owner: Option<OwnerEpoch>,
}

impl<S: fmt::Debug> fmt::Debug for SessionHandle<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionHandle")
            .field("key", &self.key)
            .field("revision", &self.revision)
            .field("completed_seq", &self.completed_seq)
            .field("dirty", &self.dirty)
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

impl<S> SessionHandle<S> {
    /// Borrow the current in-memory session state.
    pub const fn state(&self) -> &S {
        &self.state
    }

    /// Current logical revision number (`0` before first save).
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Completed sequence covered by this snapshot in logged mode.
    pub const fn completed_seq(&self) -> u64 {
        self.completed_seq
    }

    /// Whether unpersisted mutations are waiting to be saved.
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Whether the handle is currently in `ReadOnly` fallback mode.
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Update in-memory state and mark dirty for persistence.
    pub fn apply_change(&mut self, next: S, completed_seq: u64) {
        self.state = next;
        self.completed_seq = completed_seq;
        self.dirty = true;
    }

    /// Evict this handle from memory without lying about unpersisted dirty state.
    pub fn evict(self) -> EvictStatus {
        if self.dirty {
            EvictStatus::LostDirtyState
        } else {
            EvictStatus::Clean
        }
    }
}

/// Versioned session persistence driver supporting migrations, write/read policies,
/// and independent owner-epoch fencing.
#[derive(Clone, Debug)]
pub struct VersionedSessionStore<B, C> {
    backend: B,
    scope: SessionScope,
    codec: C,
    persist_policy: PersistPolicy,
    read_policy: ReadFailurePolicy,
    corrupt_policy: CorruptDataPolicy,
    ttl: Option<Duration>,
}

impl<B, C> VersionedSessionStore<B, C> {
    /// Create a versioned session store scoped to `scope`.
    pub const fn new(backend: B, scope: SessionScope, codec: C) -> Self {
        Self {
            backend,
            scope,
            codec,
            persist_policy: PersistPolicy::PersistOnChange,
            read_policy: ReadFailurePolicy::FailUpdate,
            corrupt_policy: CorruptDataPolicy::Quarantine,
            ttl: None,
        }
    }

    /// Configure [`PersistPolicy`].
    #[must_use]
    pub const fn persist_policy(mut self, policy: PersistPolicy) -> Self {
        self.persist_policy = policy;
        self
    }

    /// Configure [`ReadFailurePolicy`].
    #[must_use]
    pub const fn read_failure_policy(mut self, policy: ReadFailurePolicy) -> Self {
        self.read_policy = policy;
        self
    }

    /// Configure [`CorruptDataPolicy`].
    #[must_use]
    pub const fn corrupt_data_policy(mut self, policy: CorruptDataPolicy) -> Self {
        self.corrupt_policy = policy;
        self
    }

    /// Configure explicit session TTL.
    #[must_use]
    pub const fn ttl(mut self, ttl: Option<Duration>) -> Self {
        self.ttl = ttl;
        self
    }

    /// Borrow the underlying backend.
    pub const fn backend(&self) -> &B {
        &self.backend
    }
}

impl<B, C> VersionedSessionStore<B, C>
where
    B: KeyValueStore,
{
    /// Grant write authority for `key` to `next` if its epoch strictly exceeds the
    /// currently stored authority epoch.
    pub async fn claim_owner(&self, key: &str, next: OwnerEpoch) -> Result<(), SessionError> {
        let auth_key = self.scope.authority_key(key);
        let payload = serde_json::to_vec(&next).map_err(|err| SessionError::Codec {
            source: CodecError::Encode(err.to_string()),
            raw_payload: None,
        })?;
        loop {
            let existing = self.backend.get_versioned(&auth_key).await?;
            let expected = match existing {
                None => CasExpected::Absent,
                Some(stored) => {
                    let current: OwnerEpoch =
                        serde_json::from_slice(&stored.value).map_err(|err| {
                            SessionError::Codec {
                                source: CodecError::CorruptJson(err.to_string()),
                                raw_payload: Some(stored.value.clone()),
                            }
                        })?;
                    if next.epoch <= current.epoch {
                        return Err(SessionError::StaleOwnerEpoch);
                    }
                    CasExpected::Version(stored.version)
                }
            };
            if let CasOutcome::Applied(_) = self
                .backend
                .compare_and_set(&auth_key, expected, &payload, None)
                .await?
            {
                return Ok(());
            }
        }
    }

    async fn verify_owner(&self, key: &str, expected: &OwnerEpoch) -> Result<(), SessionError> {
        let auth_key = self.scope.authority_key(key);
        let Some(raw) = self.backend.get(&auth_key).await? else {
            return Err(SessionError::StaleOwnerEpoch);
        };
        let current: OwnerEpoch =
            serde_json::from_slice(&raw).map_err(|err| SessionError::Codec {
                source: CodecError::CorruptJson(err.to_string()),
                raw_payload: Some(raw),
            })?;
        if &current != expected {
            return Err(SessionError::StaleOwnerEpoch);
        }
        Ok(())
    }

    /// Load a session handle for `key`, handling `v0` raw records, schema
    /// migrations, corrupt payloads, and backend read failures according to policy.
    pub async fn load<S>(
        &self,
        key: &str,
        owner: Option<OwnerEpoch>,
        default_state: impl FnOnce() -> S,
    ) -> Result<SessionHandle<S>, SessionError>
    where
        C: SessionCodec<S>,
    {
        let storage_key = self.scope.storage_key(key);
        let fetched = match self.backend.get_versioned(&storage_key).await {
            Ok(val) => val,
            Err(err) => match self.read_policy {
                ReadFailurePolicy::FailUpdate => return Err(SessionError::Storage(err)),
                ReadFailurePolicy::ReadOnly => {
                    return Ok(SessionHandle {
                        key: key.to_owned(),
                        state: default_state(),
                        revision: 0,
                        completed_seq: 0,
                        store_version: None,
                        dirty: false,
                        read_only: true,
                        migrated_from_older: false,
                        owner,
                    });
                }
                ReadFailurePolicy::UseDefault => {
                    return Ok(SessionHandle {
                        key: key.to_owned(),
                        state: default_state(),
                        revision: 0,
                        completed_seq: 0,
                        store_version: None,
                        dirty: false,
                        read_only: false,
                        migrated_from_older: false,
                        owner,
                    });
                }
            },
        };

        let Some(stored) = fetched else {
            return Ok(SessionHandle {
                key: key.to_owned(),
                state: default_state(),
                revision: 0,
                completed_seq: 0,
                store_version: None,
                dirty: false,
                read_only: false,
                migrated_from_older: false,
                owner,
            });
        };

        match self.decode_stored(&stored.value) {
            Ok((state, revision, completed_seq, migrated)) => Ok(SessionHandle {
                key: key.to_owned(),
                state,
                revision,
                completed_seq,
                store_version: Some(stored.version),
                dirty: false,
                read_only: false,
                migrated_from_older: migrated,
                owner,
            }),
            Err(source) => match self.corrupt_policy {
                CorruptDataPolicy::Quarantine => Err(SessionError::Codec {
                    source,
                    raw_payload: Some(stored.value),
                }),
                CorruptDataPolicy::ResetToDefault => Ok(SessionHandle {
                    key: key.to_owned(),
                    state: default_state(),
                    revision: 0,
                    completed_seq: 0,
                    store_version: Some(stored.version),
                    dirty: true,
                    read_only: false,
                    migrated_from_older: false,
                    owner,
                }),
            },
        }
    }

    fn decode_stored<S>(&self, bytes: &[u8]) -> Result<(S, u64, u64, bool), CodecError>
    where
        C: SessionCodec<S>,
    {
        let parsed: Value =
            serde_json::from_slice(bytes).map_err(|e| CodecError::CorruptJson(e.to_string()))?;

        // Wrapped record: `{"v": <u32>, "d": ...}`
        let is_wrapped = parsed
            .as_object()
            .is_some_and(|obj| obj.contains_key("v") && obj.contains_key("d"));
        if is_wrapped {
            let env: StoredEnvelope = serde_json::from_value(parsed)
                .map_err(|e| CodecError::CorruptJson(e.to_string()))?;
            if env.v > C::CURRENT_VERSION {
                return Err(CodecError::UnsupportedFutureVersion {
                    found: env.v,
                    max_supported: C::CURRENT_VERSION,
                });
            }
            let state = self.codec.decode_version(env.v, env.d)?;
            return Ok((state, env.rev, env.seq, env.v < C::CURRENT_VERSION));
        }

        // Unwrapped legacy record -> treated as v0.
        let state = self.codec.decode_version(0, parsed)?;
        Ok((state, 0, 0, C::CURRENT_VERSION > 0))
    }

    /// Persist `handle` according to [`PersistPolicy`], checking owner epoch
    /// fencing and atomic CAS revision. Returns `true` if a write occurred.
    pub async fn save<S>(&self, handle: &mut SessionHandle<S>) -> Result<bool, SessionError>
    where
        C: SessionCodec<S>,
    {
        if handle.read_only {
            return Err(SessionError::ReadOnly);
        }
        let should_write = match self.persist_policy {
            PersistPolicy::PersistOnChange => handle.dirty || handle.migrated_from_older,
            PersistPolicy::PersistAlways => true,
        };
        if !should_write {
            return Ok(false);
        }
        if let Some(owner) = &handle.owner {
            self.verify_owner(&handle.key, owner).await?;
        }
        let data = self
            .codec
            .encode(&handle.state)
            .map_err(|source| SessionError::Codec {
                source,
                raw_payload: None,
            })?;
        let next_rev = handle.revision + 1;
        let envelope = StoredEnvelope {
            v: C::CURRENT_VERSION,
            d: data,
            rev: next_rev,
            seq: handle.completed_seq,
            epoch: handle.owner.clone(),
        };
        let bytes = serde_json::to_vec(&envelope).map_err(|e| SessionError::Codec {
            source: CodecError::Encode(e.to_string()),
            raw_payload: None,
        })?;
        let storage_key = self.scope.storage_key(&handle.key);
        let expected = match handle.store_version {
            Some(ver) => CasExpected::Version(ver),
            None => CasExpected::Absent,
        };
        // Re-check owner authority immediately prior to CAS write (and for single-owner
        // fencing with two separate checks around the write window).
        if let Some(owner) = &handle.owner {
            self.verify_owner(&handle.key, owner).await?;
        }
        match self
            .backend
            .compare_and_set(&storage_key, expected, &bytes, self.ttl)
            .await?
        {
            CasOutcome::Applied(new_ver) => {
                handle.store_version = Some(new_ver);
                handle.revision = next_rev;
                handle.dirty = false;
                handle.migrated_from_older = false;
                Ok(true)
            }
            CasOutcome::Conflict(_) => Err(SessionError::RevisionConflict),
        }
    }

    /// Inspect raw stored bytes directly (for verifying quarantine preservation).
    pub async fn raw_bytes(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.backend.get(&self.scope.storage_key(key)).await
    }

    /// Write raw bytes directly (for seeding legacy `v0`/`v1` or corrupt test fixtures).
    pub async fn seed_raw(&self, key: &str, bytes: &[u8]) -> Result<Version, StorageError> {
        self.backend
            .set(&self.scope.storage_key(key), bytes, self.ttl)
            .await
    }
}

/// Typed key namespaces for [`SharedStore`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum StoreKey {
    /// Per-chat shared state (for example group message counter).
    Chat(i64),
    /// Cross-chat per-user profile or counter.
    User(i64),
    /// Global application state or flag.
    Global(String),
    /// Application-defined custom key.
    Custom(String),
}

impl StoreKey {
    fn encode(&self) -> String {
        match self {
            Self::Chat(id) => format!("store:chat:{id}"),
            Self::User(id) => format!("store:user:{id}"),
            Self::Global(name) => format!("store:global:{name}"),
            Self::Custom(name) => format!("store:custom:{name}"),
        }
    }
}

/// Cache-free shared [`KeyValueStore`] wrapper for chat, user, global, and custom
/// state updated atomically via compare-and-set.
#[derive(Clone, Debug)]
pub struct SharedStore<B> {
    backend: B,
    max_cas_retries: usize,
}

impl<B> SharedStore<B> {
    /// Wrap `backend` as a shared store with no local actor cache.
    pub const fn new(backend: B) -> Self {
        Self {
            backend,
            max_cas_retries: 256,
        }
    }

    /// Configure the maximum number of CAS conflict retries per [`Self::update`].
    #[must_use]
    pub const fn max_cas_retries(mut self, retries: usize) -> Self {
        self.max_cas_retries = retries;
        self
    }
}

impl<B: KeyValueStore> SharedStore<B> {
    /// Read a typed value directly from storage.
    pub async fn get<T: DeserializeOwned>(
        &self,
        key: &StoreKey,
    ) -> Result<Option<T>, SessionError> {
        let Some(bytes) = self.backend.get(&key.encode()).await? else {
            return Ok(None);
        };
        let value = serde_json::from_slice(&bytes).map_err(|err| SessionError::Codec {
            source: CodecError::CorruptJson(err.to_string()),
            raw_payload: Some(bytes),
        })?;
        Ok(Some(value))
    }

    /// Read a typed value or return `T::default()` if absent or expired.
    pub async fn get_or_default<T: DeserializeOwned + Default>(
        &self,
        key: &StoreKey,
    ) -> Result<T, SessionError> {
        Ok(self.get(key).await?.unwrap_or_default())
    }

    /// Unconditionally set `key` with optional TTL.
    pub async fn set<T: Serialize>(
        &self,
        key: &StoreKey,
        value: &T,
        ttl: Option<Duration>,
    ) -> Result<Version, SessionError> {
        let bytes = serde_json::to_vec(value).map_err(|err| SessionError::Codec {
            source: CodecError::Encode(err.to_string()),
            raw_payload: None,
        })?;
        Ok(self.backend.set(&key.encode(), &bytes, ttl).await?)
    }

    /// Delete `key`.
    pub async fn delete(&self, key: &StoreKey) -> Result<bool, SessionError> {
        Ok(self.backend.delete(&key.encode()).await?)
    }

    /// Atomically read-modify-write `key` via compare-and-set.
    ///
    /// Retries **only** on [`CasOutcome::Conflict`]; storage backend failures
    /// abort immediately without looping. `update_fn` must be pure (no outbound side effects).
    pub async fn update<T>(
        &self,
        key: &StoreKey,
        ttl: Option<Duration>,
        mut update_fn: impl FnMut(T) -> T,
    ) -> Result<T, SessionError>
    where
        T: Serialize + DeserializeOwned + Default,
    {
        let encoded_key = key.encode();
        for _ in 0..=self.max_cas_retries {
            let current = self.backend.get_versioned(&encoded_key).await?;
            let (base, expected) = match current {
                None => (T::default(), CasExpected::Absent),
                Some(stored) => {
                    let parsed = serde_json::from_slice(&stored.value).map_err(|err| {
                        SessionError::Codec {
                            source: CodecError::CorruptJson(err.to_string()),
                            raw_payload: Some(stored.value),
                        }
                    })?;
                    (parsed, CasExpected::Version(stored.version))
                }
            };
            let next = update_fn(base);
            let bytes = serde_json::to_vec(&next).map_err(|err| SessionError::Codec {
                source: CodecError::Encode(err.to_string()),
                raw_payload: None,
            })?;
            if let CasOutcome::Applied(_) = self
                .backend
                .compare_and_set(&encoded_key, expected, &bytes, ttl)
                .await?
            {
                return Ok(next);
            }
        }
        Err(SessionError::RevisionConflict)
    }
}
