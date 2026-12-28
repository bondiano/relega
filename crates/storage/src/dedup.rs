//! Atomic event reservations, failure log, manual replay, and operational-key ledger.

use std::fmt::Write as _;
use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::clock::Clock;
use crate::kv::{CasExpected, CasOutcome, KeyValueStore, StorageError, StoredValue};

/// Scoped deduplication key identifying one logical source delivery.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DedupScope {
    /// Telegram update scoped by `(bot_id, update_id)`.
    Telegram {
        /// Bot numeric identifier.
        bot_id: u64,
        /// Telegram `update_id`.
        update_id: i64,
    },
    /// Domain entity command scoped by `(namespace, entity_id, command_id)`.
    Entity {
        /// Application namespace.
        namespace: u64,
        /// Stable entity identifier.
        entity_id: String,
        /// Caller command identifier.
        command_id: i64,
    },
    /// Web/room event scoped by `(conversation_id, producer_id, event_id)`.
    Web {
        /// Stable room or dialog identifier.
        conversation_id: String,
        /// Authenticated producer/user identifier.
        producer_id: String,
        /// Stable per-producer event identifier.
        event_id: u64,
    },
}

impl DedupScope {
    /// Stable string storage key preserving producer scope across restarts.
    pub fn storage_key(&self) -> String {
        match self {
            Self::Telegram { bot_id, update_id } => {
                format!("dedup:tg:{bot_id}:{update_id}")
            }
            Self::Entity {
                namespace,
                entity_id,
                command_id,
            } => format!(
                "dedup:ent:{namespace}:{}:{entity_id}:{command_id}",
                entity_id.len()
            ),
            Self::Web {
                conversation_id,
                producer_id,
                event_id,
            } => format!(
                "dedup:web:{}:{conversation_id}:{}:{producer_id}:{event_id}",
                conversation_id.len(),
                producer_id.len()
            ),
        }
    }
}

/// Behavior when deduplication storage is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureMode {
    /// Reject processing on backend failure (default for durable operations).
    FailClosed,
    /// Allow processing to proceed without deduplication (only valid for best-effort traffic).
    FailOpenBestEffort,
}

/// Fenced token proving ownership of an active reservation lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseToken {
    /// Scoped reservation identity.
    pub scope: DedupScope,
    /// Owner identifier that acquired the lease.
    pub owner: String,
    /// Monotonic lease epoch fencing stale owners after lease takeover.
    pub lease_epoch: u64,
}

/// Result of attempting to acquire a reservation for an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReserveOutcome {
    /// Reservation acquired; caller owns the active lease token.
    Acquired(LeaseToken),
    /// Event already completed; caller receives the stored outcome payload.
    Completed {
        /// Stored serialized outcome (if recorded).
        result: Option<Vec<u8>>,
    },
    /// Another owner holds an active non-expired lease for the same payload.
    InProgress {
        /// Current lease holder.
        owner: String,
        /// Current lease epoch.
        lease_epoch: u64,
    },
    /// Same ID was previously used with a different payload.
    Conflict,
    /// Storage was unavailable and [`FailureMode::FailOpenBestEffort`] permitted execution.
    FailedOpenBestEffort,
}

/// Errors returned by [`ReservationStore`], [`FailureLog`], and [`OperationLedger`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DedupError {
    /// Underlying key-value store failed.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// Stored record was malformed JSON.
    #[error("corrupt dedup record: {0}")]
    Corrupt(String),
    /// Caller's lease token is no longer active (expired or taken over by a newer epoch).
    #[error("stale reservation lease")]
    StaleLease,
    /// Reservation does not exist.
    #[error("reservation not found")]
    NotFound,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum ReservationState {
    Active {
        owner: String,
        lease_epoch: u64,
        lease_expires_at_ms: u64,
    },
    Completed {
        result: Option<Vec<u8>>,
        completed_at_ms: u64,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ReservationRecord {
    payload: Vec<u8>,
    state: ReservationState,
}

/// Atomic event reservation store supporting lease takeover fencing and
/// completion-time TTLs.
///
/// Concurrent callers racing on the same [`DedupScope`] receive at most one
/// [`ReserveOutcome::Acquired`] lease; conflicting payloads return
/// [`ReserveOutcome::Conflict`], expired leases may be taken over with a higher
/// `lease_epoch` that fences the prior holder, and backend outages honor [`FailureMode`].
#[derive(Clone, Debug)]
pub struct ReservationStore<B, C> {
    backend: B,
    clock: C,
}

impl<B, C> ReservationStore<B, C> {
    /// Create a reservation store backed by `backend` and `clock`.
    pub const fn new(backend: B, clock: C) -> Self {
        Self { backend, clock }
    }
}

struct CasAttempt<'a> {
    key: &'a str,
    scope: &'a DedupScope,
    expected: CasExpected,
    payload: Vec<u8>,
    owner: &'a str,
    lease_epoch: u64,
    lease_expires_at_ms: u64,
    mode: FailureMode,
}

impl<B: KeyValueStore, C: Clock> ReservationStore<B, C> {
    async fn try_cas_reservation(
        &self,
        attempt: CasAttempt<'_>,
    ) -> Result<Option<ReserveOutcome>, DedupError> {
        let record = ReservationRecord {
            payload: attempt.payload,
            state: ReservationState::Active {
                owner: attempt.owner.to_owned(),
                lease_epoch: attempt.lease_epoch,
                lease_expires_at_ms: attempt.lease_expires_at_ms,
            },
        };
        let bytes = serde_json::to_vec(&record).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        match self
            .backend
            .compare_and_set(attempt.key, attempt.expected, &bytes, None)
            .await
        {
            Ok(CasOutcome::Applied(_)) => Ok(Some(ReserveOutcome::Acquired(LeaseToken {
                scope: attempt.scope.clone(),
                owner: attempt.owner.to_owned(),
                lease_epoch: attempt.lease_epoch,
            }))),
            Ok(CasOutcome::Conflict(_)) => Ok(None),
            Err(err) => map_outage(attempt.mode, err).map(Some),
        }
    }

    /// Atomically acquire or inspect the reservation for `scope`.
    ///
    /// Active reservations carry NO storage-level TTL (so an active turn never
    /// vanishes merely because time passed since intake); lease expiry is tracked
    /// explicitly inside the record and renewed via [`Self::renew_lease`].
    pub async fn reserve(
        &self,
        scope: DedupScope,
        payload: &[u8],
        owner: &str,
        lease_ttl: Duration,
        mode: FailureMode,
    ) -> Result<ReserveOutcome, DedupError> {
        let key = scope.storage_key();
        let lease_ms = u64::try_from(lease_ttl.as_millis()).unwrap_or(u64::MAX);

        for _ in 0..32 {
            let now = self.clock.now_ms();
            let fetched: Option<StoredValue> = match self.backend.get_versioned(&key).await {
                Ok(val) => val,
                Err(err) => return map_outage(mode, err),
            };
            let expires_at_ms = now.saturating_add(lease_ms);

            let Some(stored) = fetched else {
                if let Some(outcome) = self
                    .try_cas_reservation(CasAttempt {
                        key: &key,
                        scope: &scope,
                        expected: CasExpected::Absent,
                        payload: payload.to_vec(),
                        owner,
                        lease_epoch: 1,
                        lease_expires_at_ms: expires_at_ms,
                        mode,
                    })
                    .await?
                {
                    return Ok(outcome);
                }
                continue;
            };

            let existing: ReservationRecord = serde_json::from_slice(&stored.value)
                .map_err(|e| DedupError::Corrupt(e.to_string()))?;
            if existing.payload != payload {
                return Ok(ReserveOutcome::Conflict);
            }
            match existing.state {
                ReservationState::Completed { result, .. } => {
                    return Ok(ReserveOutcome::Completed { result });
                }
                ReservationState::Active {
                    owner: cur_owner,
                    lease_epoch,
                    lease_expires_at_ms,
                } => {
                    if now < lease_expires_at_ms {
                        return Ok(ReserveOutcome::InProgress {
                            owner: cur_owner,
                            lease_epoch,
                        });
                    }
                    if let Some(outcome) = self
                        .try_cas_reservation(CasAttempt {
                            key: &key,
                            scope: &scope,
                            expected: CasExpected::Version(stored.version),
                            payload: existing.payload,
                            owner,
                            lease_epoch: lease_epoch + 1,
                            lease_expires_at_ms: expires_at_ms,
                            mode,
                        })
                        .await?
                    {
                        return Ok(outcome);
                    }
                }
            }
        }
        Err(DedupError::StaleLease)
    }

    /// Renew an active lease so long-running turns never expire purely from wall time since intake.
    pub async fn renew_lease(
        &self,
        token: &LeaseToken,
        extend_by: Duration,
    ) -> Result<(), DedupError> {
        let key = token.scope.storage_key();
        let Some(stored) = self.backend.get_versioned(&key).await? else {
            return Err(DedupError::StaleLease);
        };
        let record: ReservationRecord = serde_json::from_slice(&stored.value)
            .map_err(|e| DedupError::Corrupt(e.to_string()))?;
        let ReservationState::Active {
            owner, lease_epoch, ..
        } = record.state
        else {
            return Err(DedupError::StaleLease);
        };
        if owner != token.owner || lease_epoch != token.lease_epoch {
            return Err(DedupError::StaleLease);
        }
        let add = u64::try_from(extend_by.as_millis()).unwrap_or(u64::MAX);
        let updated = ReservationRecord {
            payload: record.payload,
            state: ReservationState::Active {
                owner,
                lease_epoch,
                lease_expires_at_ms: self.clock.now_ms().saturating_add(add),
            },
        };
        let bytes = serde_json::to_vec(&updated).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        match self
            .backend
            .compare_and_set(&key, CasExpected::Version(stored.version), &bytes, None)
            .await?
        {
            CasOutcome::Applied(_) => Ok(()),
            CasOutcome::Conflict(_) => Err(DedupError::StaleLease),
        }
    }

    /// Complete a reservation under fenced `token`. `completed_ttl` begins at completion time.
    pub async fn complete(
        &self,
        token: &LeaseToken,
        result: Option<Vec<u8>>,
        completed_ttl: Option<Duration>,
    ) -> Result<(), DedupError> {
        let key = token.scope.storage_key();
        let Some(stored) = self.backend.get_versioned(&key).await? else {
            return Err(DedupError::StaleLease);
        };
        let record: ReservationRecord = serde_json::from_slice(&stored.value)
            .map_err(|e| DedupError::Corrupt(e.to_string()))?;
        let ReservationState::Active {
            owner, lease_epoch, ..
        } = record.state
        else {
            return Err(DedupError::StaleLease);
        };
        if owner != token.owner || lease_epoch != token.lease_epoch {
            return Err(DedupError::StaleLease);
        }
        let updated = ReservationRecord {
            payload: record.payload,
            state: ReservationState::Completed {
                result,
                completed_at_ms: self.clock.now_ms(),
            },
        };
        let bytes = serde_json::to_vec(&updated).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        match self
            .backend
            .compare_and_set(
                &key,
                CasExpected::Version(stored.version),
                &bytes,
                completed_ttl,
            )
            .await?
        {
            CasOutcome::Applied(_) => Ok(()),
            CasOutcome::Conflict(_) => Err(DedupError::StaleLease),
        }
    }

    /// Release an active reservation (for example after queue rejection).
    ///
    /// Rejects stale owners whose lease was taken over by a newer epoch.
    pub async fn release(&self, token: &LeaseToken) -> Result<(), DedupError> {
        let key = token.scope.storage_key();
        let Some(stored) = self.backend.get_versioned(&key).await? else {
            return Err(DedupError::StaleLease);
        };
        let record: ReservationRecord = serde_json::from_slice(&stored.value)
            .map_err(|e| DedupError::Corrupt(e.to_string()))?;
        let ReservationState::Active {
            owner, lease_epoch, ..
        } = record.state
        else {
            return Err(DedupError::StaleLease);
        };
        if owner != token.owner || lease_epoch != token.lease_epoch {
            return Err(DedupError::StaleLease);
        }
        // Mark expired immediately via CAS with 0ms TTL so a racing takeover
        // cannot be clobbered by an unconditional delete.
        match self
            .backend
            .compare_and_set(
                &key,
                CasExpected::Version(stored.version),
                &stored.value,
                Some(Duration::ZERO),
            )
            .await?
        {
            CasOutcome::Applied(_) => {
                let _ = self.backend.delete(&key).await;
                Ok(())
            }
            CasOutcome::Conflict(_) => Err(DedupError::StaleLease),
        }
    }

    /// Delete a completed ticket, ending deduplication for that scope.
    pub async fn delete_ticket(&self, scope: &DedupScope) -> Result<bool, DedupError> {
        Ok(self.backend.delete(&scope.storage_key()).await?)
    }
}

/// Persisted failure-log entry for an unfinished or failed turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureRecord {
    /// Monotonic numeric failure record ID (used for ordered replay).
    pub id: u64,
    /// Stable reference to the original event identity.
    pub scope_key: String,
    /// Raw serialized event bytes.
    pub raw_payload: Vec<u8>,
    /// Failure reason.
    pub cause: String,
    /// Millisecond timestamp of latest recording.
    pub timestamp_ms: u64,
    /// Number of recorded failure attempts for this ID.
    pub attempts: u32,
}

const FAILURE_PREFIX: &str = "fail:";

fn failure_key(id: u64) -> String {
    // Fixed-width zero-padded decimal key ensures lexicographic scan order == numeric ID order.
    format!("{FAILURE_PREFIX}{id:020}")
}

/// TTL-bounded failure log with pagination, lookup, idempotent cause updates,
/// and ordered ID listing.
#[derive(Clone, Debug)]
pub struct FailureLog<B, C> {
    backend: B,
    clock: C,
}

impl<B, C> FailureLog<B, C> {
    /// Create a failure log backed by `backend` and `clock`.
    pub const fn new(backend: B, clock: C) -> Self {
        Self { backend, clock }
    }
}

impl<B: KeyValueStore, C: Clock> FailureLog<B, C> {
    /// Record or update a failure entry for `id` without creating duplicates.
    pub async fn record(
        &self,
        id: u64,
        scope_key: impl Into<String>,
        raw_payload: Vec<u8>,
        cause: impl Into<String>,
        ttl: Option<Duration>,
    ) -> Result<FailureRecord, DedupError> {
        let key = failure_key(id);
        let existing = self.get(id).await?;
        let attempts = existing.map_or(1, |rec| rec.attempts.saturating_add(1));
        let entry = FailureRecord {
            id,
            scope_key: scope_key.into(),
            raw_payload,
            cause: cause.into(),
            timestamp_ms: self.clock.now_ms(),
            attempts,
        };
        let bytes = serde_json::to_vec(&entry).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        self.backend.set(&key, &bytes, ttl).await?;
        Ok(entry)
    }

    /// Look up one failure record by ID.
    pub async fn get(&self, id: u64) -> Result<Option<FailureRecord>, DedupError> {
        let Some(bytes) = self.backend.get(&failure_key(id)).await? else {
            return Ok(None);
        };
        let rec = serde_json::from_slice(&bytes).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        Ok(Some(rec))
    }

    /// Delete one failure record by ID.
    pub async fn delete(&self, id: u64) -> Result<bool, DedupError> {
        Ok(self.backend.delete(&failure_key(id)).await?)
    }

    /// Paginate failure records in strictly ascending numeric ID order.
    pub async fn list_page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<FailureRecord>, Option<String>), DedupError> {
        let page = self.backend.scan(FAILURE_PREFIX, cursor, limit).await?;
        let mut records = Vec::with_capacity(page.entries.len());
        for (_, bytes) in page.entries {
            let rec: FailureRecord =
                serde_json::from_slice(&bytes).map_err(|e| DedupError::Corrupt(e.to_string()))?;
            records.push(rec);
        }
        Ok((records, page.next_cursor))
    }

    /// Collect all live failure records in strictly ascending ID order.
    pub async fn list_all(&self, page_size: usize) -> Result<Vec<FailureRecord>, DedupError> {
        let entries = self.backend.scan_all(FAILURE_PREFIX, page_size).await?;
        let mut records = Vec::with_capacity(entries.len());
        for (_, bytes) in entries {
            let rec: FailureRecord =
                serde_json::from_slice(&bytes).map_err(|e| DedupError::Corrupt(e.to_string()))?;
            records.push(rec);
        }
        Ok(records)
    }
}

/// Outcome of replaying a single [`FailureRecord`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayOutcome {
    /// Entry replayed cleanly and was deleted from the failure log.
    Succeeded,
    /// Entry failed again and remains retained in the failure log.
    Failed(String),
    /// Raw payload could not be decoded and remains retained in the failure log.
    Unreadable(String),
    /// Operator or user authorization check denied replay; entry remains retained.
    Unauthorized,
}

/// Summary of an operator manual replay batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplayReport {
    /// IDs that replayed cleanly and were removed from the log.
    pub succeeded: Vec<u64>,
    /// IDs that failed again with their updated error reason.
    pub failed: Vec<(u64, String)>,
    /// IDs with unreadable raw payloads left untouched in the log.
    pub unreadable: Vec<(u64, String)>,
    /// IDs blocked by current authorization checks and left in the log.
    pub unauthorized: Vec<u64>,
}

/// Planned outcome for one [`FailureRecord`] during [`ManualReplayer::dry_run`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DryRunStatus {
    /// Record passed authorization and would be executed on a live replay.
    WouldReplay,
    /// Record failed authorization checks and would remain untouched in the log.
    Unauthorized,
}

/// Read-only preview item produced by [`ManualReplayer::dry_run`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DryRunEntry {
    /// Failure record numeric ID.
    pub id: u64,
    /// Scoped event key.
    pub scope_key: String,
    /// Latest recorded failure cause.
    pub cause: String,
    /// Recorded failure attempt count.
    pub attempts: u32,
    /// Raw payload length in bytes.
    pub payload_bytes: usize,
    /// Planned replay classification.
    pub status: DryRunStatus,
}

/// Non-mutating dry-run preview of an operator manual replay batch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DryRunReport {
    /// Entries that would be replayed in ascending ID order.
    pub would_replay: Vec<DryRunEntry>,
    /// Entries blocked by current authorization checks.
    pub unauthorized: Vec<DryRunEntry>,
}

/// Operator-only manual replay runner, separated from user commands.
pub struct ManualReplayer;

impl ManualReplayer {
    /// Inspect every live entry in `log` in ascending ID order and classify which records
    /// would be replayed vs skipped without mutating the [`FailureLog`].
    pub async fn dry_run<B, C, Auth>(
        log: &FailureLog<B, C>,
        page_size: usize,
        mut authorize: Auth,
    ) -> Result<DryRunReport, DedupError>
    where
        B: KeyValueStore,
        C: Clock,
        Auth: FnMut(&FailureRecord) -> bool,
    {
        let records = log.list_all(page_size).await?;
        let mut report = DryRunReport::default();
        for record in records {
            let allowed = authorize(&record);
            let entry = DryRunEntry {
                id: record.id,
                scope_key: record.scope_key,
                cause: record.cause,
                attempts: record.attempts,
                payload_bytes: record.raw_payload.len(),
                status: if allowed {
                    DryRunStatus::WouldReplay
                } else {
                    DryRunStatus::Unauthorized
                },
            };
            if allowed {
                report.would_replay.push(entry);
            } else {
                report.unauthorized.push(entry);
            }
        }
        Ok(report)
    }

    /// Replay every live entry in `log` in ascending ID order.
    ///
    /// Runs `authorize(&record)` before `execute(&record)` so a revoked role
    /// blocks execution and prevents clearing the entry. Deletes only succeeded entries.
    pub async fn replay_all<B, C, Auth, Exec, Fut>(
        log: &FailureLog<B, C>,
        page_size: usize,
        mut authorize: Auth,
        mut execute: Exec,
    ) -> Result<ReplayReport, DedupError>
    where
        B: KeyValueStore,
        C: Clock,
        Auth: FnMut(&FailureRecord) -> bool,
        Exec: FnMut(&FailureRecord) -> Fut,
        Fut: Future<Output = ReplayOutcome>,
    {
        let records = log.list_all(page_size).await?;
        let mut report = ReplayReport::default();
        for record in records {
            if !authorize(&record) {
                report.unauthorized.push(record.id);
                continue;
            }
            match execute(&record).await {
                ReplayOutcome::Succeeded => {
                    log.delete(record.id).await?;
                    report.succeeded.push(record.id);
                }
                ReplayOutcome::Failed(reason) => {
                    log.record(
                        record.id,
                        record.scope_key.clone(),
                        record.raw_payload.clone(),
                        reason.clone(),
                        None,
                    )
                    .await?;
                    report.failed.push((record.id, reason));
                }
                ReplayOutcome::Unreadable(reason) => {
                    report.unreadable.push((record.id, reason));
                }
                ReplayOutcome::Unauthorized => {
                    report.unauthorized.push(record.id);
                }
            }
        }
        Ok(report)
    }
}

fn map_outage(mode: FailureMode, err: StorageError) -> Result<ReserveOutcome, DedupError> {
    match mode {
        FailureMode::FailOpenBestEffort => Ok(ReserveOutcome::FailedOpenBestEffort),
        FailureMode::FailClosed => Err(DedupError::Storage(err)),
    }
}

/// Build an injection-safe length-prefixed composite key under `namespace`.
///
/// Each component is encoded as `:<byte_len>:<value>` so keys containing `:`
/// characters can never collide across segment boundaries.
#[must_use]
pub fn scoped_key(namespace: &str, parts: &[&str]) -> String {
    let mut out = String::from(namespace);
    for part in parts {
        let _ = write!(out, ":{}:{part}", part.len());
    }
    out
}

/// Domain operational-key ledger preventing duplicate external/domain mutations
/// across crash replay.
#[derive(Clone, Debug)]
pub struct OperationLedger<B> {
    backend: B,
}

impl<B> OperationLedger<B> {
    /// Create an operational-key ledger over `backend`.
    pub const fn new(backend: B) -> Self {
        Self { backend }
    }
}

impl<B: KeyValueStore> OperationLedger<B> {
    /// Execute a domain mutation at most once for `operation_key`.
    ///
    /// Returns `(result, already_existed)`.
    pub async fn commit_once(
        &self,
        operation_key: &str,
        payload: &[u8],
    ) -> Result<(Vec<u8>, bool), DedupError> {
        let key = format!("op:{operation_key}");
        match self
            .backend
            .compare_and_set(&key, CasExpected::Absent, payload, None)
            .await?
        {
            CasOutcome::Applied(_) => Ok((payload.to_vec(), false)),
            CasOutcome::Conflict(Some(existing)) => Ok((existing.value, true)),
            CasOutcome::Conflict(None) => {
                let stored = self.backend.get(&key).await?.ok_or(DedupError::NotFound)?;
                Ok((stored, true))
            }
        }
    }

    /// JSON-encoded variant of [`Self::commit_once`] returning `(committed_value, already_existed)`.
    pub async fn commit_json_once<T: Serialize + DeserializeOwned>(
        &self,
        operation_key: &str,
        value: &T,
    ) -> Result<(T, bool), DedupError> {
        let payload = serde_json::to_vec(value).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        let (stored_bytes, existed) = self.commit_once(operation_key, &payload).await?;
        let committed: T = serde_json::from_slice(&stored_bytes)
            .map_err(|e| DedupError::Corrupt(e.to_string()))?;
        Ok((committed, existed))
    }

    /// Look up a previously committed JSON payload by `operation_key`.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        operation_key: &str,
    ) -> Result<Option<T>, DedupError> {
        let key = format!("op:{operation_key}");
        let Some(bytes) = self.backend.get(&key).await? else {
            return Ok(None);
        };
        let decoded: T =
            serde_json::from_slice(&bytes).map_err(|e| DedupError::Corrupt(e.to_string()))?;
        Ok(Some(decoded))
    }
}
