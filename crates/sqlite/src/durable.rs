//! Single-process SQLite durable turn host (`S7`), reliable outbox (`MSG2`),
//! and resumable event publication/subscriptions (`MSG3`).
//!
//! Uses a single file-backed SQLite database in `WAL` mode with verified
//! `PRAGMA synchronous = FULL` so both transactions (`Admission` and
//! `Completion`) and pre-send `Effect claim` writes survive hard process crashes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::process::abort;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
use relega_storage::{
    AdmitDueReport, AdmitOutcome, AdmitRequest, Clock, DueOccurrence, DurableActor,
    DurableEffectId, DurableError, DurableReceipt, EffectStatus, InboxEntry, LatePolicy,
    OutboxRecord, ReconcileAction, Recurrence, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord,
    ScheduleSpec, ScheduledCommandEnvelope, StorageError, StreamCheckpoint, StreamEvent,
    SubscriptionPoll, SystemClock, TurnCommit, TurnCommitKind, compute_advance_plan,
    decode_missed_policy, encode_missed_policy,
};
use rusqlite::{
    Connection, Error as SqlError, OptionalExtension, Result as SqlResult, Row, Transaction,
    TransactionBehavior, params, types::Type as SqlType,
};

use crate::kv::{configure_connection, map_sqlite_err};

/// Parameters for recording a transient turn execution failure (`AC-MSG2.4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnFailure<'a> {
    /// Target actor address.
    pub address: &'a str,
    /// Expected head inbox sequence number.
    pub expected_seq: u64,
    /// Fenced owner identifier.
    pub owner_id: &'a str,
    /// Fenced owner epoch.
    pub owner_epoch: u64,
    /// Redacted diagnostic cause (bounded on write).
    pub safe_cause: &'a str,
    /// Backoff delay before the next retry attempt.
    pub backoff: Duration,
    /// Maximum allowed attempts before pausing this address.
    pub max_attempts: u32,
}

struct ReceiptRow {
    address: String,
    payload_bytes: Vec<u8>,
    seq: i64,
    status_str: String,
    cached_outcome: Option<Vec<u8>>,
}

struct StreamMetaRow {
    earliest: i64,
    latest: i64,
    cp_pos: Option<i64>,
    cp_schema: Option<u32>,
    cp_snap: Option<Vec<u8>>,
}

/// Deterministic crash-injection points for OS child-process crash-matrix tests (`S7`, `MSG2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashPoint {
    /// Hard-abort process inside Transaction 1 immediately before `COMMIT`.
    BeforeAdmitCommit,
    /// Hard-abort process immediately after Transaction 1 commits, before returning `Accepted`.
    AfterAdmitCommit,
    /// Hard-abort process inside Transaction 2 immediately before `COMMIT`.
    BeforeCompletionCommit,
    /// Hard-abort process immediately after Transaction 2 commits, before returning `Committed`.
    AfterCompletionCommit,
    /// Hard-abort process immediately after persisting an outbox `Effect claim`, before sending.
    AfterEffectClaim,
    /// Hard-abort process inside atomic `MSG5` schedule `admit+advance` immediately before `COMMIT`.
    BeforeScheduleAdmitCommit,
    /// Hard-abort process immediately after atomic `MSG5` schedule `admit+advance` commits.
    AfterScheduleAdmitCommit,
    /// Hard-abort process immediately after baseline `S4` CAS claim commits, before execution.
    AfterS4ClaimBeforeExecute,
}

/// File-backed SQLite WAL host implementing `S7`, `MSG2`, and `MSG3`.
#[derive(Clone)]
pub struct SqliteDurableHost<C = SystemClock> {
    conn: Arc<Mutex<Connection>>,
    clock: C,
    crash_point: Arc<Mutex<Option<CrashPoint>>>,
    in_flight_subs: Arc<Mutex<BTreeMap<(String, String), SubInFlight>>>,
}

#[derive(Default)]
struct SubInFlight {
    delivered: BTreeSet<u64>,
    buffered_acks: BTreeSet<u64>,
}

impl<C> fmt::Debug for SqliteDurableHost<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteDurableHost").finish_non_exhaustive()
    }
}

impl SqliteDurableHost<SystemClock> {
    /// Open or create a durable SQLite host at `path` (`WAL` + `synchronous=FULL`).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with_clock(path, SystemClock)
    }

    /// Open an in-memory SQLite durable host for unit tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::open_in_memory_with_clock(SystemClock)
    }
}

impl<C: Clock> SqliteDurableHost<C> {
    /// Open or create a durable SQLite host at `path` driven by `clock`.
    pub fn open_with_clock(path: impl AsRef<Path>, clock: C) -> Result<Self, StorageError> {
        let conn = Connection::open(path).map_err(map_sqlite_err)?;
        configure_connection(&conn, true)?;
        migrate_durable_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            clock,
            crash_point: Arc::new(Mutex::new(None)),
            in_flight_subs: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    /// Open an in-memory SQLite durable host driven by `clock`.
    pub fn open_in_memory_with_clock(clock: C) -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_connection(&conn, false)?;
        migrate_durable_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            clock,
            crash_point: Arc::new(Mutex::new(None)),
            in_flight_subs: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    /// Arm a deterministic process-abort point for child-process crash-matrix testing.
    pub fn arm_crash_point(&self, point: Option<CrashPoint>) {
        *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = point;
    }

    fn maybe_crash(&self, point: CrashPoint) {
        let armed = *self
            .crash_point
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if armed == Some(point) {
            abort();
        }
    }

    fn now_i64(&self) -> i64 {
        i64::try_from(self.clock.now_ms()).unwrap_or(i64::MAX)
    }

    /// Acquire or advance fenced owner authority for `address`.
    pub fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> Result<DurableActor, DurableError> {
        let now = self.now_i64();
        let epoch_i64 = u64_to_i64(epoch);
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let existing: Option<(u32, i64, String, i64, Vec<u8>, i64)> = tx
            .query_row(
                "SELECT schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq
                 FROM durable_actors WHERE address = ?1",
                params![address],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let actor = if let Some((
            schema_version,
            rev,
            _old_owner,
            old_epoch,
            snapshot,
            completed_seq,
        )) = existing
        {
            if epoch_i64 <= old_epoch {
                return Err(DurableError::StaleOwner);
            }
            tx.execute(
                "UPDATE durable_actors SET owner_id = ?2, owner_epoch = ?3, updated_at_ms = ?4
                 WHERE address = ?1",
                params![address, owner_id, epoch_i64, now],
            )
            .map_err(map_sqlite_err)?;
            DurableActor {
                address: address.to_owned(),
                schema_version,
                revision: i64_to_u64(rev),
                owner_id: owner_id.to_owned(),
                owner_epoch: epoch,
                snapshot,
                completed_seq: i64_to_u64(completed_seq),
            }
        } else {
            tx.execute(
                "INSERT INTO durable_actors
                 (address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq, updated_at_ms)
                 VALUES (?1, 0, 0, ?2, ?3, ?4, 0, ?5)",
                params![address, owner_id, epoch_i64, Vec::<u8>::new(), now],
            )
            .map_err(map_sqlite_err)?;
            DurableActor {
                address: address.to_owned(),
                schema_version: 0,
                revision: 0,
                owner_id: owner_id.to_owned(),
                owner_epoch: epoch,
                snapshot: Vec::new(),
                completed_seq: 0,
            }
        };
        tx.commit().map_err(map_sqlite_err)?;
        Ok(actor)
    }

    /// Transaction 1 (`Admission`): atomically deduplicate, validate inbox quota,
    /// assign per-address `seq`, and persist inbox + receipt rows (`AC-S7.1`).
    pub fn admit(&self, req: &AdmitRequest) -> Result<AdmitOutcome, DurableError> {
        if matches!(req.policy, DeliveryPolicy::BestEffort) {
            return Err(DurableError::UnsupportedPolicy(req.policy));
        }
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        // Receipt lookup MUST happen before inbox capacity checks so retries work even when full.
        let existing: Option<ReceiptRow> = tx
            .query_row(
                "SELECT address, payload_bytes, seq, status, cached_outcome
                 FROM durable_receipts WHERE receipt_key = ?1",
                params![req.receipt_key],
                |r| {
                    Ok(ReceiptRow {
                        address: r.get(0)?,
                        payload_bytes: r.get(1)?,
                        seq: r.get(2)?,
                        status_str: r.get(3)?,
                        cached_outcome: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some(row) = existing {
            if row.address != req.address || row.payload_bytes != req.payload {
                return Err(DurableError::Conflict);
            }
            let seq_u64 = i64_to_u64(row.seq);
            let status = decode_receipt_status(&row.status_str, seq_u64);
            tx.commit().map_err(map_sqlite_err)?;
            return Ok(AdmitOutcome::Duplicate {
                seq: seq_u64,
                status,
                cached_outcome: row.cached_outcome,
            });
        }

        let pending_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM durable_inbox WHERE address = ?1",
                params![req.address],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        if usize::try_from(pending_count).unwrap_or(usize::MAX) >= req.inbox_capacity.max(1) {
            return Err(DurableError::InboxFull);
        }

        let completed_seq: i64 = tx
            .query_row(
                "SELECT completed_seq FROM durable_actors WHERE address = ?1",
                params![req.address],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .unwrap_or(0);
        let max_inbox_seq: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM durable_inbox WHERE address = ?1",
                params![req.address],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        let next_seq = completed_seq.max(max_inbox_seq).saturating_add(1);

        tx.execute(
            "INSERT INTO durable_inbox
             (address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, NULL, 0)",
            params![req.address, next_seq, req.receipt_key, req.codec, req.payload],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO durable_receipts
             (receipt_key, address, payload_bytes, seq, status, cached_outcome, source_stream, source_id, completed_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'accepted', NULL, ?5, ?6, NULL, NULL)",
            params![
                req.receipt_key,
                req.address,
                req.payload,
                next_seq,
                req.source_stream,
                req.source_id,
            ],
        )
        .map_err(map_sqlite_err)?;

        self.maybe_crash(CrashPoint::BeforeAdmitCommit);
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterAdmitCommit);

        Ok(AdmitOutcome::Accepted {
            level: AdmissionLevel::LocalDisk,
            seq: i64_to_u64(next_seq),
        })
    }

    /// List all unfinished inbox items in strictly ascending `seq` order for `address`.
    pub fn pending_for(&self, address: &str) -> Result<Vec<InboxEntry>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut stmt = conn
            .prepare(
                "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
                 FROM durable_inbox WHERE address = ?1 ORDER BY seq ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![address], row_to_inbox)
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    /// List every address that currently has unfinished work in `durable_inbox`.
    pub fn addresses_with_pending_work(&self) -> Result<Vec<String>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut stmt = conn
            .prepare("SELECT DISTINCT address FROM durable_inbox ORDER BY address ASC")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |r| r.get(0))
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<String>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    /// Peek at the next runnable head inbox entry for `address`.
    pub fn peek_head(&self, address: &str) -> Result<Option<InboxEntry>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.query_row(
            "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
             FROM durable_inbox WHERE address = ?1 ORDER BY seq ASC LIMIT 1",
            params![address],
            row_to_inbox,
        )
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
    }

    /// Fetch the persisted actor snapshot for `address`.
    pub fn actor(&self, address: &str) -> Result<Option<DurableActor>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.query_row(
            "SELECT address, schema_version, revision, owner_id, owner_epoch, snapshot, completed_seq
             FROM durable_actors WHERE address = ?1",
            params![address],
            |r| {
                Ok(DurableActor {
                    address: r.get(0)?,
                    schema_version: r.get(1)?,
                    revision: i64_to_u64(r.get(2)?),
                    owner_id: r.get(3)?,
                    owner_epoch: i64_to_u64(r.get(4)?),
                    snapshot: r.get(5)?,
                    completed_seq: i64_to_u64(r.get(6)?),
                })
            },
        )
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
    }

    /// Look up one receipt by key.
    pub fn receipt(&self, receipt_key: &str) -> Result<Option<DurableReceipt>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.query_row(
            "SELECT receipt_key, address, seq, status, cached_outcome, source_id
             FROM durable_receipts WHERE receipt_key = ?1",
            params![receipt_key],
            |r| {
                let seq = i64_to_u64(r.get(2)?);
                let status_str: String = r.get(3)?;
                Ok(DurableReceipt {
                    receipt_key: r.get(0)?,
                    address: r.get(1)?,
                    seq,
                    status: decode_receipt_status(&status_str, seq),
                    cached_outcome: r.get(4)?,
                    source_id: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
    }

    /// Transaction 2 (`Completion`): atomically verify owner/epoch/revision/head,
    /// persist snapshot, optional domain operation key, facts, outbox intents,
    /// finalize receipt, and dequeue the inbox head (`AC-S7.2`).
    pub fn complete_turn(&self, commit: TurnCommit) -> Result<AckStatus, DurableError> {
        self.complete_turn_with_schedules(commit, &[])
    }

    /// Transaction 2 (`Completion` + `MSG5` timers): atomically commit the turn
    /// alongside schedule upserts/cancellations in one SQLite `BEGIN IMMEDIATE` transaction.
    pub fn complete_turn_with_schedules(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
    ) -> Result<AckStatus, DurableError> {
        let now = self.now_i64();
        let expires_at = commit.receipt_ttl.map(|ttl| {
            let add = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
            u64_to_i64(self.clock.now_ms().saturating_add(add))
        });

        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;

        let actor_row: Option<(i64, String, i64)> = tx
            .query_row(
                "SELECT revision, owner_id, owner_epoch FROM durable_actors WHERE address = ?1",
                params![commit.address],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        let Some((rev, cur_owner, cur_epoch)) = actor_row else {
            return Err(DurableError::StaleOwner);
        };
        if cur_owner != commit.owner_id || i64_to_u64(cur_epoch) != commit.owner_epoch {
            return Err(DurableError::StaleOwner);
        }
        if i64_to_u64(rev) != commit.expected_revision {
            return Err(DurableError::SequenceMismatch);
        }

        let head_row: Option<(i64, String)> = tx
            .query_row(
                "SELECT seq, receipt_key FROM durable_inbox
                 WHERE address = ?1 ORDER BY seq ASC LIMIT 1",
                params![commit.address],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        let Some((head_seq, receipt_key)) = head_row else {
            return Err(DurableError::SequenceMismatch);
        };
        if i64_to_u64(head_seq) != commit.expected_seq {
            return Err(DurableError::SequenceMismatch);
        }

        let (status, status_str, cached_outcome) = apply_turn_commit_tx(
            &tx,
            &commit.address,
            head_seq,
            commit.expected_seq,
            now,
            commit.kind,
        )?;

        for op in schedule_ops {
            apply_schedule_op_tx(&tx, op)?;
        }

        tx.execute(
            "DELETE FROM durable_inbox WHERE address = ?1 AND seq = ?2",
            params![commit.address, head_seq],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE durable_receipts
             SET status = ?2, cached_outcome = ?3, completed_at_ms = ?4, expires_at_ms = ?5
             WHERE receipt_key = ?1",
            params![receipt_key, status_str, cached_outcome, now, expires_at],
        )
        .map_err(map_sqlite_err)?;

        self.maybe_crash(CrashPoint::BeforeCompletionCommit);
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterCompletionCommit);

        Ok(status)
    }

    /// Record a transient execution error on the head inbox item with bounded
    /// backoff and retry budget exhaustion (`AC-MSG2.4`).
    pub fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> Result<InboxEntry, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        verify_owner_tx(&tx, failure.address, failure.owner_id, failure.owner_epoch)?;
        let head = tx
            .query_row(
                "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
                 FROM durable_inbox WHERE address = ?1 ORDER BY seq ASC LIMIT 1",
                params![failure.address],
                row_to_inbox,
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or(DurableError::SequenceMismatch)?;
        if head.seq != failure.expected_seq {
            return Err(DurableError::SequenceMismatch);
        }
        let next_attempts = head.attempts.saturating_add(1);
        let exhausted = next_attempts >= failure.max_attempts.max(1);
        let add = u64::try_from(failure.backoff.as_millis()).unwrap_or(u64::MAX);
        let next_retry = self.clock.now_ms().saturating_add(add);
        let bounded_cause: String = failure.safe_cause.chars().take(256).collect();
        tx.execute(
            "UPDATE durable_inbox
             SET attempts = ?3, next_retry_ms = ?4, last_error = ?5, exhausted = ?6
             WHERE address = ?1 AND seq = ?2",
            params![
                failure.address,
                u64_to_i64(failure.expected_seq),
                next_attempts,
                u64_to_i64(next_retry),
                bounded_cause,
                i64::from(exhausted),
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(InboxEntry {
            attempts: next_attempts,
            next_retry_ms: next_retry,
            last_error: Some(bounded_cause),
            exhausted,
            ..head
        })
    }

    /// Manually re-enable an exhausted head entry under explicit authorization (`AC-MSG2.4`).
    pub fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> Result<InboxEntry, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let head = tx
            .query_row(
                "SELECT address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted
                 FROM durable_inbox WHERE address = ?1 ORDER BY seq ASC LIMIT 1",
                params![address],
                row_to_inbox,
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or(DurableError::NotFound)?;
        tx.execute(
            "UPDATE durable_inbox SET attempts = 0, next_retry_ms = 0, exhausted = 0
             WHERE address = ?1 AND seq = ?2",
            params![address, u64_to_i64(head.seq)],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(InboxEntry {
            attempts: 0,
            next_retry_ms: 0,
            exhausted: false,
            ..head
        })
    }

    /// Persist a fenced pre-send `Effect claim` for the head unresolved effect of `address`
    /// (`AC-S7.3`, `AC-MSG2.3`).
    ///
    /// If a prior process crashed with a non-idempotent effect in `Claimed` state,
    /// recovery automatically promotes it to `Unknown` and blocks dependent sends
    /// until explicit reconciliation.
    pub fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<Option<OutboxRecord>, DurableError> {
        let now_u64 = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        verify_owner_tx(&tx, address, owner_id, owner_epoch)?;

        let head: Option<OutboxRecord> = tx
            .query_row(
                "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error
                 FROM durable_outbox
                 WHERE address = ?1 AND status NOT IN ('delivered', 'failed')
                 ORDER BY seq ASC, idx ASC LIMIT 1",
                params![address],
                row_to_outbox,
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let Some(mut rec) = head else {
            tx.commit().map_err(map_sqlite_err)?;
            return Ok(None);
        };

        if rec.status == EffectStatus::Unknown {
            tx.commit().map_err(map_sqlite_err)?;
            return Err(DurableError::BlockedByUnknown(rec.id));
        }

        if rec.status == EffectStatus::Claimed && !rec.idempotent {
            // Prior process stopped after persisting claim on a non-idempotent sink:
            // outcome is ambiguous -> transition to Unknown and pause dependent sends.
            tx.execute(
                "UPDATE durable_outbox SET status = 'unknown', last_error = ?4
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3",
                params![
                    rec.id.address,
                    u64_to_i64(rec.id.seq),
                    usize_to_i64(rec.id.index),
                    "unresolved prior claim on non-idempotent effect",
                ],
            )
            .map_err(map_sqlite_err)?;
            tx.commit().map_err(map_sqlite_err)?;
            return Err(DurableError::BlockedByUnknown(rec.id));
        }

        if now_u64 < rec.next_retry_ms {
            tx.commit().map_err(map_sqlite_err)?;
            return Ok(None);
        }

        let next_attempts = rec.attempts.saturating_add(1);
        tx.execute(
            "UPDATE durable_outbox
             SET status = 'claimed', claim_owner = ?4, claim_epoch = ?5, attempts = ?6
             WHERE address = ?1 AND seq = ?2 AND idx = ?3",
            params![
                rec.id.address,
                u64_to_i64(rec.id.seq),
                usize_to_i64(rec.id.index),
                owner_id,
                u64_to_i64(owner_epoch),
                next_attempts,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterEffectClaim);

        rec.status = EffectStatus::Claimed;
        rec.claim_owner = Some(owner_id.to_owned());
        rec.claim_epoch = owner_epoch;
        rec.attempts = next_attempts;
        Ok(Some(rec))
    }

    /// Record receiver delivery confirmation under current fenced authority.
    pub fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> Result<(), DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        verify_owner_tx(&tx, &id.address, owner_id, owner_epoch)?;
        let updated = tx
            .execute(
                "UPDATE durable_outbox SET status = 'delivered', last_error = NULL
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND status = 'claimed' AND claim_epoch = ?4",
                params![
                    id.address,
                    u64_to_i64(id.seq),
                    usize_to_i64(id.index),
                    u64_to_i64(owner_epoch),
                ],
            )
            .map_err(map_sqlite_err)?;
        if updated == 0 {
            return Err(DurableError::StaleOwner);
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Record an ambiguous send outcome as `Unknown`, blocking dependent sends (`AC-MSG2.3`).
    pub fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> Result<(), DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        verify_owner_tx(&tx, &id.address, owner_id, owner_epoch)?;
        let bounded: String = safe_cause.chars().take(256).collect();
        let updated = tx
            .execute(
                "UPDATE durable_outbox SET status = 'unknown', last_error = ?4
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND claim_epoch = ?5",
                params![
                    id.address,
                    u64_to_i64(id.seq),
                    usize_to_i64(id.index),
                    bounded,
                    u64_to_i64(owner_epoch),
                ],
            )
            .map_err(map_sqlite_err)?;
        if updated == 0 {
            return Err(DurableError::StaleOwner);
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Record a known retryable or terminal send refusal with bounded backoff (`AC-MSG2.4`).
    pub fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> Result<EffectStatus, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        verify_owner_tx(&tx, &id.address, owner_id, owner_epoch)?;
        let attempts: u32 = tx
            .query_row(
                "SELECT attempts FROM durable_outbox
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND claim_epoch = ?4",
                params![
                    id.address,
                    u64_to_i64(id.seq),
                    usize_to_i64(id.index),
                    u64_to_i64(owner_epoch),
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or(DurableError::StaleOwner)?;
        let bounded: String = safe_cause.chars().take(256).collect();
        let (next_status, status_str, next_retry) = match retry_after {
            Some(delay) if attempts < max_attempts.max(1) => {
                let add = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
                (
                    EffectStatus::Pending,
                    "pending",
                    self.clock.now_ms().saturating_add(add),
                )
            }
            _ => (EffectStatus::Failed, "failed", 0),
        };
        tx.execute(
            "UPDATE durable_outbox
             SET status = ?4, next_retry_ms = ?5, last_error = ?6
             WHERE address = ?1 AND seq = ?2 AND idx = ?3",
            params![
                id.address,
                u64_to_i64(id.seq),
                usize_to_i64(id.index),
                status_str,
                u64_to_i64(next_retry),
                bounded,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(next_status)
    }

    /// Explicitly reconcile an `Unknown` effect under operator authorization (`AC-MSG2.3`).
    pub fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> Result<EffectStatus, DurableError> {
        if !authorized {
            return Err(DurableError::Unauthorized);
        }
        let (status, status_str) = match action {
            ReconcileAction::ConfirmDelivered => (EffectStatus::Delivered, "delivered"),
            ReconcileAction::RequeuePending => (EffectStatus::Pending, "pending"),
            ReconcileAction::MarkFailed => (EffectStatus::Failed, "failed"),
        };
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let updated = tx
            .execute(
                "UPDATE durable_outbox SET status = ?4, next_retry_ms = 0
                 WHERE address = ?1 AND seq = ?2 AND idx = ?3 AND status = 'unknown'",
                params![
                    id.address,
                    u64_to_i64(id.seq),
                    usize_to_i64(id.index),
                    status_str,
                ],
            )
            .map_err(map_sqlite_err)?;
        if updated == 0 {
            return Err(DurableError::NotFound);
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(status)
    }

    /// List all outbox effects for `address` in permanent `(seq, idx)` order.
    pub fn outbox_for(&self, address: &str) -> Result<Vec<OutboxRecord>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut stmt = conn
            .prepare(
                "SELECT address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error
                 FROM durable_outbox WHERE address = ?1 ORDER BY seq ASC, idx ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![address], row_to_outbox)
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    /// Record the confirmed ingress offset for `source_stream` (for example Telegram polling
    /// `offset = 45` in `AC-S7.4`).
    pub fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> Result<(), DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "INSERT INTO durable_ingress_cursor (source_stream, confirmed_offset)
             VALUES (?1, ?2)
             ON CONFLICT(source_stream) DO UPDATE SET confirmed_offset = MAX(confirmed_offset, excluded.confirmed_offset)",
            params![source_stream, confirmed_offset],
        )
        .map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Read the durable confirmed ingress offset for `source_stream`.
    pub fn confirmed_source_offset(&self, source_stream: &str) -> Result<i64, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(conn
            .query_row(
                "SELECT confirmed_offset FROM durable_ingress_cursor WHERE source_stream = ?1",
                params![source_stream],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .unwrap_or(0))
    }

    /// Prune completed receipts whose TTL has expired AND whose `source_id` (if any)
    /// is strictly below the confirmed ingress offset (`AC-S7.3`, `AC-S7.4`).
    ///
    /// Active (`accepted`) receipts and receipts pinned behind an unconfirmed source gap
    /// are NEVER pruned.
    pub fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        let now = self.now_i64();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = conn
            .execute(
                "DELETE FROM durable_receipts
                 WHERE status != 'accepted'
                   AND expires_at_ms IS NOT NULL
                   AND expires_at_ms <= ?1
                   AND (
                       source_stream IS NULL
                       OR source_id IS NULL
                       OR source_id < COALESCE(
                           (SELECT confirmed_offset FROM durable_ingress_cursor c
                            WHERE c.source_stream = durable_receipts.source_stream),
                           0
                       )
                   )",
                params![now],
            )
            .map_err(map_sqlite_err)?;
        Ok(removed)
    }

    /// Register or fetch a durable `MSG3` subscription.
    pub fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> Result<u64, DurableError> {
        let limit = usize_to_i64(max_in_flight.max(1));
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "INSERT OR IGNORE INTO durable_subscriptions (subscription_id, stream_id, acked_pos, max_in_flight)
             VALUES (?1, ?2, 0, ?3)",
            params![sub_id, stream_id, limit],
        )
        .map_err(map_sqlite_err)?;
        let acked: i64 = conn
            .query_row(
                "SELECT acked_pos FROM durable_subscriptions WHERE subscription_id = ?1 AND stream_id = ?2",
                params![sub_id, stream_id],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        Ok(i64_to_u64(acked))
    }

    /// Reset transient in-flight tracking for a reconnecting subscriber (unacked
    /// events after `acked_pos` will be redelivered cleanly on the next poll).
    pub fn reset_subscription_in_flight(&self, sub_id: &str, stream_id: &str) {
        let mut map = self
            .in_flight_subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.remove(&(sub_id.to_owned(), stream_id.to_owned()));
    }

    /// Read durable confirmed cursor for `(sub_id, stream_id)`.
    pub fn subscription_cursor(&self, sub_id: &str, stream_id: &str) -> Result<u64, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let acked: i64 = conn
            .query_row(
                "SELECT acked_pos FROM durable_subscriptions WHERE subscription_id = ?1 AND stream_id = ?2",
                params![sub_id, stream_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or(DurableError::NotFound)?;
        Ok(i64_to_u64(acked))
    }

    /// Poll committed stream facts from a subscription cursor with bounded in-flight
    /// backpressure and explicit compaction gap detection (`AC-MSG3.1`..`AC-MSG3.4`).
    pub fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let (acked_pos, max_in_flight): (i64, i64) = conn
            .query_row(
                "SELECT acked_pos, max_in_flight FROM durable_subscriptions
                 WHERE subscription_id = ?1 AND stream_id = ?2",
                params![sub_id, stream_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or(DurableError::NotFound)?;

        let expected_next = i64_to_u64(acked_pos).saturating_add(1);
        let inflight_cap = usize::try_from(max_in_flight).unwrap_or(1).max(1);

        let mut in_flight_map = self
            .in_flight_subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let state = in_flight_map
            .entry((sub_id.to_owned(), stream_id.to_owned()))
            .or_default();
        let available = inflight_cap.saturating_sub(state.delivered.len());
        if available == 0 {
            return Err(DurableError::InFlightLimit);
        }

        let Some(meta) = load_stream_meta(&conn, stream_id)? else {
            return Ok(SubscriptionPoll::Events(Vec::new()));
        };
        let earliest_u64 = i64_to_u64(meta.earliest);
        let latest_u64 = i64_to_u64(meta.latest);
        if earliest_u64 > 0 && expected_next < earliest_u64 {
            return Ok(SubscriptionPoll::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available: earliest_u64,
                    latest_position: latest_u64,
                },
                checkpoint: meta.into_checkpoint(),
            });
        }

        let mut stmt = conn
            .prepare(
                "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
                 FROM durable_stream WHERE stream_id = ?1 AND pos >= ?2 ORDER BY pos ASC",
            )
            .map_err(map_sqlite_err)?;
        let cap = limit.max(1).min(available);
        let mut events = Vec::new();
        let rows = stmt
            .query_map(params![stream_id, u64_to_i64(expected_next)], |r| {
                Ok(StreamEvent {
                    stream_id: r.get(0)?,
                    position: i64_to_u64(r.get(1)?),
                    address: r.get(2)?,
                    turn_seq: i64_to_u64(r.get(3)?),
                    schema_version: r.get(4)?,
                    payload: r.get(5)?,
                })
            })
            .map_err(map_sqlite_err)?;
        for row in rows {
            let ev = row.map_err(map_sqlite_err)?;
            if state.delivered.contains(&ev.position) || state.buffered_acks.contains(&ev.position)
            {
                continue;
            }
            state.delivered.insert(ev.position);
            events.push(ev);
            if events.len() >= cap {
                break;
            }
        }
        Ok(SubscriptionPoll::Events(events))
    }

    /// Acknowledge processed stream position, advancing durable `acked_pos` strictly
    /// along the contiguous prefix (out-of-order acks never skip an earlier gap) (`AC-MSG3.3`).
    pub fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> Result<u64, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let cur: i64 = tx
            .query_row(
                "SELECT acked_pos FROM durable_subscriptions
                 WHERE subscription_id = ?1 AND stream_id = ?2",
                params![sub_id, stream_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or(DurableError::NotFound)?;
        let mut acked = i64_to_u64(cur);
        if position <= acked {
            tx.commit().map_err(map_sqlite_err)?;
            return Ok(acked);
        }

        let mut in_flight_map = self
            .in_flight_subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let state = in_flight_map
            .entry((sub_id.to_owned(), stream_id.to_owned()))
            .or_default();
        state.delivered.remove(&position);
        state.buffered_acks.insert(position);
        while state.buffered_acks.remove(&(acked + 1)) {
            acked += 1;
        }
        tx.execute(
            "UPDATE durable_subscriptions SET acked_pos = ?3
             WHERE subscription_id = ?1 AND stream_id = ?2",
            params![sub_id, stream_id, u64_to_i64(acked)],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(acked)
    }

    /// Compact stream events strictly older than `retain_from_pos` while persisting
    /// a compatible checkpoint snapshot (`AC-MSG3.4`).
    pub fn compact_stream(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        checkpoint: &StreamCheckpoint,
    ) -> Result<(), DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        tx.execute(
            "DELETE FROM durable_stream WHERE stream_id = ?1 AND pos < ?2",
            params![stream_id, u64_to_i64(retain_from_pos)],
        )
        .map_err(map_sqlite_err)?;
        let earliest: i64 = tx
            .query_row(
                "SELECT COALESCE(MIN(pos), ?2) FROM durable_stream WHERE stream_id = ?1",
                params![stream_id, u64_to_i64(retain_from_pos)],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        let latest: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(pos), ?2) FROM durable_stream WHERE stream_id = ?1",
                params![stream_id, u64_to_i64(checkpoint.position)],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO durable_stream_meta
             (stream_id, earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(stream_id) DO UPDATE SET
               earliest_pos = excluded.earliest_pos,
               latest_pos = MAX(latest_pos, excluded.latest_pos),
               checkpoint_pos = excluded.checkpoint_pos,
               checkpoint_schema = excluded.checkpoint_schema,
               checkpoint_snapshot = excluded.checkpoint_snapshot",
            params![
                stream_id,
                earliest,
                latest,
                u64_to_i64(checkpoint.position),
                checkpoint.schema_version,
                checkpoint.snapshot,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Resynchronize a lagging subscription cursor to `checkpoint_pos` after applying
    /// a gap snapshot (`AC-MSG3.4`).
    pub fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> Result<(), DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let updated = conn
            .execute(
                "UPDATE durable_subscriptions SET acked_pos = ?3
                 WHERE subscription_id = ?1 AND stream_id = ?2",
                params![sub_id, stream_id, u64_to_i64(checkpoint_pos)],
            )
            .map_err(map_sqlite_err)?;
        if updated == 0 {
            return Err(DurableError::NotFound);
        }
        self.reset_subscription_in_flight(sub_id, stream_id);
        Ok(())
    }

    /// Fetch committed stream events directly starting after `after_pos` (used for
    /// authorized cursor replay and `A4` fetch-by-sequence).
    pub fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> Result<SubscriptionPoll, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let expected_next = after_pos.saturating_add(1);
        let Some(meta) = load_stream_meta(&conn, stream_id)? else {
            return Ok(SubscriptionPoll::Events(Vec::new()));
        };
        let earliest_u64 = i64_to_u64(meta.earliest);
        let latest_u64 = i64_to_u64(meta.latest);
        if earliest_u64 > 0 && expected_next < earliest_u64 {
            return Ok(SubscriptionPoll::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available: earliest_u64,
                    latest_position: latest_u64,
                },
                checkpoint: meta.into_checkpoint(),
            });
        }
        let mut stmt = conn
            .prepare(
                "SELECT stream_id, pos, address, turn_seq, schema_version, fact_bytes
                 FROM durable_stream WHERE stream_id = ?1 AND pos >= ?2 ORDER BY pos ASC LIMIT ?3",
            )
            .map_err(map_sqlite_err)?;
        let events = stmt
            .query_map(
                params![
                    stream_id,
                    u64_to_i64(expected_next),
                    usize_to_i64(limit.max(1))
                ],
                |r| {
                    Ok(StreamEvent {
                        stream_id: r.get(0)?,
                        position: i64_to_u64(r.get(1)?),
                        address: r.get(2)?,
                        turn_seq: i64_to_u64(r.get(3)?),
                        schema_version: r.get(4)?,
                        payload: r.get(5)?,
                    })
                },
            )
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(SubscriptionPoll::Events(events))
    }

    /// Inspect stored domain operational key payload (`AC-S7.2`).
    pub fn domain_operation(&self, op_key: &str) -> Result<Option<Vec<u8>>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.query_row(
            "SELECT result_bytes FROM durable_domain_ops WHERE op_key = ?1",
            params![op_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
    }

    /// Insert or replace a schedule by `schedule_id`, incrementing `generation` (`S4`, `MSG5`).
    pub fn upsert_schedule(&self, spec: &ScheduleSpec) -> Result<ScheduleRecord, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        apply_schedule_op_tx(&tx, &ScheduleOp::Upsert(spec.clone()))?;
        let rec = load_schedule_tx(&tx, &spec.schedule_id)?.ok_or(DurableError::NotFound)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(rec)
    }

    /// Cancel an active schedule so no pending or future occurrence fires.
    pub fn cancel_schedule(&self, schedule_id: &str) -> Result<bool, DurableError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let changed = tx
            .execute(
                "UPDATE durable_timers SET active = 0 WHERE schedule_id = ?1 AND active = 1",
                params![schedule_id],
            )
            .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(changed > 0)
    }

    /// Inspect a single persisted schedule record by ID.
    pub fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRecord>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.query_row(
            "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                    payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                    inbox_capacity, active, unknown_preserved
             FROM durable_timers WHERE schedule_id = ?1",
            params![schedule_id],
            row_to_schedule,
        )
        .optional()
        .map_err(map_sqlite_err)
        .map_err(DurableError::Storage)
    }

    /// List all active pending schedules ordered by `(next_run_ms, schedule_id)` (`AC-S4.1`).
    pub fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut stmt = conn
            .prepare(
                "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                        payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                        inbox_capacity, active, unknown_preserved
                 FROM durable_timers WHERE active = 1
                 ORDER BY next_run_ms ASC, schedule_id ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], row_to_schedule)
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    /// Baseline `S4` CAS claim: atomically claim one due schedule by verifying
    /// `(generation, next_run_ms, active=1)` and advancing `next_run_ms` BEFORE execution
    /// (`AC-S4.1`, `AC-S4.2`, `AC-S4.3`).
    ///
    /// Returns all due occurrences produced by the schedule's missed-run policy (never
    /// dropping `CatchUpBounded` entries).
    pub fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let Some(rec) = load_schedule_tx(&tx, schedule_id)? else {
            return Ok(Vec::new());
        };
        if !rec.active
            || rec.generation != expected_generation
            || rec.next_run_ms != expected_next_run_ms
            || now < rec.next_run_ms
        {
            return Ok(Vec::new());
        }
        let Some(plan) = compute_advance_plan(&rec, now) else {
            return Ok(Vec::new());
        };
        let updated = tx
            .execute(
                "UPDATE durable_timers
                 SET occurrence_seq = ?4, next_run_ms = ?5, active = ?6, unknown_preserved = 0
                 WHERE schedule_id = ?1 AND generation = ?2 AND next_run_ms = ?3 AND active = 1",
                params![
                    schedule_id,
                    u64_to_i64(expected_generation),
                    u64_to_i64(expected_next_run_ms),
                    u64_to_i64(plan.next_occurrence_seq),
                    u64_to_i64(plan.next_run_ms),
                    i64::from(plan.next_active),
                ],
            )
            .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        if updated == 0 {
            return Ok(Vec::new());
        }
        self.maybe_crash(CrashPoint::AfterS4ClaimBeforeExecute);
        Ok(plan.occurrences)
    }

    /// Baseline `S4` poll: claim all currently due schedules whose `handler_name` is known,
    /// preserving unknown handler records intact for a future compatible deploy (`AC-S4.2`).
    pub fn claim_all_due_s4(
        &self,
        known_handlers: &BTreeSet<String>,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let due = load_due_schedules_tx(&tx, now)?;
        let mut claimed = Vec::new();
        for rec in due {
            if !known_handlers.contains(&rec.handler_name) {
                tx.execute(
                    "UPDATE durable_timers SET unknown_preserved = 1 WHERE schedule_id = ?1",
                    params![rec.schedule_id],
                )
                .map_err(map_sqlite_err)?;
                continue;
            }
            let Some(plan) = compute_advance_plan(&rec, now) else {
                continue;
            };
            tx.execute(
                "UPDATE durable_timers
                 SET occurrence_seq = ?2, next_run_ms = ?3, active = ?4, unknown_preserved = 0
                 WHERE schedule_id = ?1 AND generation = ?5 AND active = 1",
                params![
                    rec.schedule_id,
                    u64_to_i64(plan.next_occurrence_seq),
                    u64_to_i64(plan.next_run_ms),
                    i64::from(plan.next_active),
                    u64_to_i64(rec.generation),
                ],
            )
            .map_err(map_sqlite_err)?;
            claimed.extend(plan.occurrences);
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(claimed)
    }

    /// Durable `MSG5` atomic `admit + advance` for one specific `(schedule_id, expected_generation)`.
    ///
    /// Races against cancellation or replacement safely: if `schedule_id` was cancelled or
    /// replaced with a newer generation, returns `Ok(Vec::new())` without mutating state.
    pub fn admit_schedule_msg5(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<Vec<DueOccurrence>, DurableError> {
        let now = self.clock.now_ms();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_err)?;
        let Some(rec) = load_schedule_tx(&tx, schedule_id)? else {
            return Ok(Vec::new());
        };
        if !rec.active || rec.generation != expected_generation || now < rec.next_run_ms {
            return Ok(Vec::new());
        }
        let admitted = admit_one_schedule_tx(&tx, &rec, now, known_handlers)?;
        self.maybe_crash(CrashPoint::BeforeScheduleAdmitCommit);
        tx.commit().map_err(map_sqlite_err)?;
        self.maybe_crash(CrashPoint::AfterScheduleAdmitCommit);
        Ok(admitted)
    }

    /// Durable `MSG5` atomic `admit + advance` across all currently due schedules (`AC-MSG5.1`, `AC-MSG5.2`).
    ///
    /// Runs one atomic `BEGIN IMMEDIATE` transaction **per due schedule** so a full or
    /// paused target inbox (`DurableError::InboxFull`) leaves only that schedule deferred
    /// for retry without rolling back or starving unrelated healthy addresses.
    pub fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> Result<AdmitDueReport, DurableError> {
        let now = self.clock.now_ms();
        let due_ids: Vec<String> = {
            let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
            let mut stmt = conn
                .prepare(
                    "SELECT schedule_id FROM durable_timers
                     WHERE active = 1 AND next_run_ms <= ?1
                     ORDER BY next_run_ms ASC, schedule_id ASC",
                )
                .map_err(map_sqlite_err)?;
            stmt.query_map(params![u64_to_i64(now)], |r| r.get::<_, String>(0))
                .map_err(map_sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_sqlite_err)?
        };

        let mut report = AdmitDueReport::default();
        for schedule_id in due_ids {
            let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(map_sqlite_err)?;
            let Some(rec) = load_schedule_tx(&tx, &schedule_id)? else {
                continue;
            };
            if !rec.active || now < rec.next_run_ms {
                continue;
            }
            match admit_one_schedule_tx(&tx, &rec, now, known_handlers) {
                Ok(batch) => {
                    self.maybe_crash(CrashPoint::BeforeScheduleAdmitCommit);
                    tx.commit().map_err(map_sqlite_err)?;
                    self.maybe_crash(CrashPoint::AfterScheduleAdmitCommit);
                    report.admitted.extend(batch);
                }
                Err(DurableError::InboxFull) => {
                    drop(tx);
                    report.deferred_full.push(schedule_id);
                }
                Err(other) => return Err(other),
            }
        }
        Ok(report)
    }
}

fn apply_turn_commit_tx(
    tx: &Transaction<'_>,
    address: &str,
    head_seq: i64,
    expected_seq: u64,
    now: i64,
    kind: TurnCommitKind,
) -> Result<(AckStatus, &'static str, Option<Vec<u8>>), DurableError> {
    match kind {
        TurnCommitKind::Commit {
            schema_version,
            next_snapshot,
            cached_reply,
            operation_key,
            facts,
            effects,
        } => {
            if let Some((op_key, op_val)) = operation_key {
                let inserted = tx
                    .execute(
                        "INSERT OR IGNORE INTO durable_domain_ops (op_key, result_bytes) VALUES (?1, ?2)",
                        params![op_key, op_val],
                    )
                    .map_err(map_sqlite_err)?;
                if inserted == 0 {
                    return Err(DurableError::DuplicateOperationKey);
                }
            }
            tx.execute(
                "UPDATE durable_actors
                 SET schema_version = ?2, revision = revision + 1, snapshot = ?3,
                     completed_seq = ?4, updated_at_ms = ?5
                 WHERE address = ?1",
                params![address, schema_version, next_snapshot, head_seq, now],
            )
            .map_err(map_sqlite_err)?;
            for fact in facts {
                append_stream_fact(
                    tx,
                    &fact.stream_id,
                    address,
                    head_seq,
                    fact.schema_version,
                    &fact.payload,
                )?;
            }
            for (index, spec) in effects.into_iter().enumerate() {
                tx.execute(
                    "INSERT INTO durable_outbox
                     (address, seq, idx, target, payload, idempotent, status, claim_owner, claim_epoch, attempts, next_retry_ms, last_error)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', NULL, 0, 0, 0, NULL)",
                    params![
                        address,
                        head_seq,
                        usize_to_i64(index),
                        spec.target,
                        spec.payload,
                        i64::from(spec.idempotent),
                    ],
                )
                .map_err(map_sqlite_err)?;
            }
            Ok((
                AckStatus::Committed { seq: expected_seq },
                "committed",
                cached_reply,
            ))
        }
        TurnCommitKind::Reject { cached_rejection } => {
            tx.execute(
                "UPDATE durable_actors SET completed_seq = ?2, updated_at_ms = ?3 WHERE address = ?1",
                params![address, head_seq, now],
            )
            .map_err(map_sqlite_err)?;
            Ok((
                AckStatus::Rejected { seq: expected_seq },
                "rejected",
                Some(cached_rejection),
            ))
        }
    }
}

fn verify_owner_tx(
    tx: &Transaction<'_>,
    address: &str,
    owner_id: &str,
    owner_epoch: u64,
) -> Result<(), DurableError> {
    let row: Option<(String, i64)> = tx
        .query_row(
            "SELECT owner_id, owner_epoch FROM durable_actors WHERE address = ?1",
            params![address],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_sqlite_err)?;
    let Some((cur_owner, cur_epoch)) = row else {
        return Err(DurableError::StaleOwner);
    };
    if cur_owner != owner_id || i64_to_u64(cur_epoch) != owner_epoch {
        return Err(DurableError::StaleOwner);
    }
    Ok(())
}

fn append_stream_fact(
    tx: &Transaction<'_>,
    stream_id: &str,
    address: &str,
    turn_seq: i64,
    schema_version: u32,
    payload: &[u8],
) -> Result<u64, DurableError> {
    let cur_meta: Option<(i64, i64)> = tx
        .query_row(
            "SELECT earliest_pos, latest_pos FROM durable_stream_meta WHERE stream_id = ?1",
            params![stream_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_sqlite_err)?;
    let (earliest, next_pos) = match cur_meta {
        Some((e, l)) => (if e == 0 { l + 1 } else { e }, l + 1),
        None => (1, 1),
    };
    tx.execute(
        "INSERT INTO durable_stream (stream_id, pos, address, turn_seq, schema_version, fact_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            stream_id,
            next_pos,
            address,
            turn_seq,
            schema_version,
            payload
        ],
    )
    .map_err(map_sqlite_err)?;
    tx.execute(
        "INSERT INTO durable_stream_meta (stream_id, earliest_pos, latest_pos)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(stream_id) DO UPDATE SET earliest_pos = ?2, latest_pos = ?3",
        params![stream_id, earliest, next_pos],
    )
    .map_err(map_sqlite_err)?;
    Ok(i64_to_u64(next_pos))
}

fn row_to_inbox(r: &Row<'_>) -> SqlResult<InboxEntry> {
    let exhausted: i64 = r.get(8)?;
    Ok(InboxEntry {
        address: r.get(0)?,
        seq: i64_to_u64(r.get(1)?),
        receipt_key: r.get(2)?,
        codec: r.get(3)?,
        payload: r.get(4)?,
        attempts: r.get(5)?,
        next_retry_ms: i64_to_u64(r.get(6)?),
        last_error: r.get(7)?,
        exhausted: exhausted != 0,
    })
}

fn row_to_outbox(r: &Row<'_>) -> SqlResult<OutboxRecord> {
    let idempotent: i64 = r.get(5)?;
    let status_str: String = r.get(6)?;
    let status = match status_str.as_str() {
        "claimed" => EffectStatus::Claimed,
        "delivered" => EffectStatus::Delivered,
        "unknown" => EffectStatus::Unknown,
        "failed" => EffectStatus::Failed,
        _ => EffectStatus::Pending,
    };
    Ok(OutboxRecord {
        id: DurableEffectId {
            address: r.get(0)?,
            seq: i64_to_u64(r.get(1)?),
            index: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
        },
        target: r.get(3)?,
        payload: r.get(4)?,
        idempotent: idempotent != 0,
        status,
        claim_owner: r.get(7)?,
        claim_epoch: i64_to_u64(r.get(8)?),
        attempts: r.get(9)?,
        next_retry_ms: i64_to_u64(r.get(10)?),
        last_error: r.get(11)?,
    })
}

fn decode_receipt_status(status: &str, seq: u64) -> AckStatus {
    match status {
        "committed" => AckStatus::Committed { seq },
        "rejected" => AckStatus::Rejected { seq },
        _ => AckStatus::Accepted {
            level: AdmissionLevel::LocalDisk,
            seq,
        },
    }
}

const DURABLE_SCHEMA_SQL: &str = "CREATE TABLE IF NOT EXISTS durable_actors (
    address TEXT PRIMARY KEY NOT NULL,
    schema_version INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    owner_id TEXT NOT NULL,
    owner_epoch INTEGER NOT NULL,
    snapshot BLOB NOT NULL,
    completed_seq INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS durable_inbox (
    address TEXT NOT NULL,
    seq INTEGER NOT NULL,
    receipt_key TEXT NOT NULL,
    codec TEXT NOT NULL,
    payload BLOB NOT NULL,
    attempts INTEGER NOT NULL,
    next_retry_ms INTEGER NOT NULL,
    last_error TEXT,
    exhausted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (address, seq)
);
CREATE TABLE IF NOT EXISTS durable_receipts (
    receipt_key TEXT PRIMARY KEY NOT NULL,
    address TEXT NOT NULL,
    payload_bytes BLOB NOT NULL,
    seq INTEGER NOT NULL,
    status TEXT NOT NULL,
    cached_outcome BLOB,
    source_stream TEXT,
    source_id INTEGER,
    completed_at_ms INTEGER,
    expires_at_ms INTEGER
);
CREATE TABLE IF NOT EXISTS durable_outbox (
    address TEXT NOT NULL,
    seq INTEGER NOT NULL,
    idx INTEGER NOT NULL,
    target TEXT NOT NULL,
    payload BLOB NOT NULL,
    idempotent INTEGER NOT NULL,
    status TEXT NOT NULL,
    claim_owner TEXT,
    claim_epoch INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    next_retry_ms INTEGER NOT NULL,
    last_error TEXT,
    PRIMARY KEY (address, seq, idx)
);
CREATE TABLE IF NOT EXISTS durable_domain_ops (
    op_key TEXT PRIMARY KEY NOT NULL,
    result_bytes BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS durable_stream (
    stream_id TEXT NOT NULL,
    pos INTEGER NOT NULL,
    address TEXT NOT NULL,
    turn_seq INTEGER NOT NULL,
    schema_version INTEGER NOT NULL,
    fact_bytes BLOB NOT NULL,
    PRIMARY KEY (stream_id, pos)
);
CREATE TABLE IF NOT EXISTS durable_stream_meta (
    stream_id TEXT PRIMARY KEY NOT NULL,
    earliest_pos INTEGER NOT NULL,
    latest_pos INTEGER NOT NULL,
    checkpoint_pos INTEGER,
    checkpoint_schema INTEGER,
    checkpoint_snapshot BLOB
);
CREATE TABLE IF NOT EXISTS durable_subscriptions (
    subscription_id TEXT NOT NULL,
    stream_id TEXT NOT NULL,
    acked_pos INTEGER NOT NULL,
    max_in_flight INTEGER NOT NULL,
    PRIMARY KEY (subscription_id, stream_id)
);
CREATE TABLE IF NOT EXISTS durable_ingress_cursor (
    source_stream TEXT PRIMARY KEY NOT NULL,
    confirmed_offset INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS durable_timers (
    schedule_id TEXT PRIMARY KEY NOT NULL,
    generation INTEGER NOT NULL,
    occurrence_seq INTEGER NOT NULL,
    target_address TEXT NOT NULL,
    handler_name TEXT NOT NULL,
    codec TEXT NOT NULL,
    payload BLOB NOT NULL,
    next_run_ms INTEGER NOT NULL,
    interval_ms INTEGER,
    late_max_ms INTEGER,
    missed_policy TEXT NOT NULL,
    inbox_capacity INTEGER NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    unknown_preserved INTEGER NOT NULL DEFAULT 0
);";

fn migrate_durable_schema(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(DURABLE_SCHEMA_SQL)
        .map_err(map_sqlite_err)?;
    Ok(())
}

impl StreamMetaRow {
    fn into_checkpoint(self) -> Option<StreamCheckpoint> {
        match (self.cp_pos, self.cp_schema, self.cp_snap) {
            (Some(p), Some(s), Some(snap)) => Some(StreamCheckpoint {
                position: i64_to_u64(p),
                schema_version: s,
                snapshot: snap,
            }),
            _ => None,
        }
    }
}

fn load_stream_meta(
    conn: &Connection,
    stream_id: &str,
) -> Result<Option<StreamMetaRow>, DurableError> {
    conn.query_row(
        "SELECT earliest_pos, latest_pos, checkpoint_pos, checkpoint_schema, checkpoint_snapshot
         FROM durable_stream_meta WHERE stream_id = ?1",
        params![stream_id],
        |r| {
            Ok(StreamMetaRow {
                earliest: r.get(0)?,
                latest: r.get(1)?,
                cp_pos: r.get(2)?,
                cp_schema: r.get(3)?,
                cp_snap: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(map_sqlite_err)
    .map_err(DurableError::Storage)
}

fn u64_to_i64(val: u64) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

fn i64_to_u64(val: i64) -> u64 {
    u64::try_from(val).unwrap_or(0)
}

fn usize_to_i64(val: usize) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

fn apply_schedule_op_tx(tx: &Transaction<'_>, op: &ScheduleOp) -> Result<(), DurableError> {
    match op {
        ScheduleOp::Upsert(spec) => {
            let prev_gen: Option<i64> = tx
                .query_row(
                    "SELECT generation FROM durable_timers WHERE schedule_id = ?1",
                    params![spec.schedule_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sqlite_err)?;
            let next_gen = prev_gen.map_or(1, |g| g.saturating_add(1));
            let interval_ms = match spec.recurrence {
                Recurrence::OneShot => None,
                Recurrence::Every { interval_ms } => Some(u64_to_i64(interval_ms.max(1))),
            };
            let late_max_ms = match spec.late_policy {
                LatePolicy::FireImmediately => None,
                LatePolicy::ExpireAfter { max_lateness_ms } => Some(u64_to_i64(max_lateness_ms)),
            };
            let missed = encode_missed_policy(spec.missed_policy);
            tx.execute(
                "INSERT INTO durable_timers
                 (schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                  payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                  inbox_capacity, active, unknown_preserved)
                 VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, 0)
                 ON CONFLICT(schedule_id) DO UPDATE SET
                   generation = excluded.generation,
                   occurrence_seq = 0,
                   target_address = excluded.target_address,
                   handler_name = excluded.handler_name,
                   codec = excluded.codec,
                   payload = excluded.payload,
                   next_run_ms = excluded.next_run_ms,
                   interval_ms = excluded.interval_ms,
                   late_max_ms = excluded.late_max_ms,
                   missed_policy = excluded.missed_policy,
                   inbox_capacity = excluded.inbox_capacity,
                   active = 1,
                   unknown_preserved = 0",
                params![
                    spec.schedule_id,
                    next_gen,
                    spec.target_address,
                    spec.handler_name,
                    spec.codec,
                    spec.payload,
                    u64_to_i64(spec.due_at_ms),
                    interval_ms,
                    late_max_ms,
                    missed,
                    usize_to_i64(spec.inbox_capacity.max(1)),
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        ScheduleOp::Cancel { schedule_id } => {
            tx.execute(
                "UPDATE durable_timers SET active = 0 WHERE schedule_id = ?1",
                params![schedule_id],
            )
            .map_err(map_sqlite_err)?;
        }
    }
    Ok(())
}

fn load_schedule_tx(
    tx: &Transaction<'_>,
    schedule_id: &str,
) -> Result<Option<ScheduleRecord>, DurableError> {
    tx.query_row(
        "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                inbox_capacity, active, unknown_preserved
         FROM durable_timers WHERE schedule_id = ?1",
        params![schedule_id],
        row_to_schedule,
    )
    .optional()
    .map_err(map_sqlite_err)
    .map_err(DurableError::Storage)
}

fn load_due_schedules_tx(
    tx: &Transaction<'_>,
    now_ms: u64,
) -> Result<Vec<ScheduleRecord>, DurableError> {
    let mut stmt = tx
        .prepare(
            "SELECT schedule_id, generation, occurrence_seq, target_address, handler_name, codec,
                    payload, next_run_ms, interval_ms, late_max_ms, missed_policy,
                    inbox_capacity, active, unknown_preserved
             FROM durable_timers
             WHERE active = 1 AND next_run_ms <= ?1
             ORDER BY next_run_ms ASC, schedule_id ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![u64_to_i64(now_ms)], row_to_schedule)
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

fn admit_one_schedule_tx(
    tx: &Transaction<'_>,
    rec: &ScheduleRecord,
    now_ms: u64,
    known_handlers: Option<&BTreeSet<String>>,
) -> Result<Vec<DueOccurrence>, DurableError> {
    if let Some(known) = known_handlers
        && !known.contains(&rec.handler_name)
    {
        tx.execute(
            "UPDATE durable_timers SET unknown_preserved = 1 WHERE schedule_id = ?1",
            params![rec.schedule_id],
        )
        .map_err(map_sqlite_err)?;
        return Ok(Vec::new());
    }
    let Some(plan) = compute_advance_plan(rec, now_ms) else {
        return Ok(Vec::new());
    };
    let mut admitted = Vec::with_capacity(plan.occurrences.len());
    for mut occ in plan.occurrences {
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM durable_receipts WHERE receipt_key = ?1",
                params![occ.occurrence_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if let Some(seq) = existing_seq {
            occ.admitted_seq = Some(i64_to_u64(seq));
            admitted.push(occ);
            continue;
        }
        let queued_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM durable_inbox WHERE address = ?1",
                params![occ.target_address],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        if usize::try_from(queued_count).unwrap_or(usize::MAX) >= rec.inbox_capacity.max(1) {
            return Err(DurableError::InboxFull);
        }
        let completed_seq: i64 = tx
            .query_row(
                "SELECT completed_seq FROM durable_actors WHERE address = ?1",
                params![occ.target_address],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .unwrap_or(0);
        let max_inbox_seq: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM durable_inbox WHERE address = ?1",
                params![occ.target_address],
                |r| r.get(0),
            )
            .map_err(map_sqlite_err)?;
        let next_seq = completed_seq.max(max_inbox_seq).saturating_add(1);
        let envelope_bytes = ScheduledCommandEnvelope::from_occurrence(&occ).encode_bytes()?;
        tx.execute(
            "INSERT INTO durable_inbox
             (address, seq, receipt_key, codec, payload, attempts, next_retry_ms, last_error, exhausted)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, NULL, 0)",
            params![
                occ.target_address,
                next_seq,
                occ.occurrence_id,
                SCHEDULE_INBOX_CODEC,
                envelope_bytes,
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "INSERT INTO durable_receipts
             (receipt_key, address, payload_bytes, seq, status, cached_outcome, source_stream, source_id, completed_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'accepted', NULL, NULL, NULL, NULL, NULL)",
            params![occ.occurrence_id, occ.target_address, envelope_bytes, next_seq],
        )
        .map_err(map_sqlite_err)?;
        occ.admitted_seq = Some(i64_to_u64(next_seq));
        admitted.push(occ);
    }
    tx.execute(
        "UPDATE durable_timers
         SET occurrence_seq = ?2, next_run_ms = ?3, active = ?4, unknown_preserved = 0
         WHERE schedule_id = ?1 AND generation = ?5",
        params![
            rec.schedule_id,
            u64_to_i64(plan.next_occurrence_seq),
            u64_to_i64(plan.next_run_ms),
            i64::from(plan.next_active),
            u64_to_i64(rec.generation),
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(admitted)
}

fn row_to_schedule(r: &Row<'_>) -> SqlResult<ScheduleRecord> {
    let interval_opt: Option<i64> = r.get(8)?;
    let late_opt: Option<i64> = r.get(9)?;
    let missed_str: String = r.get(10)?;
    let active_i64: i64 = r.get(12)?;
    let unknown_i64: i64 = r.get(13)?;
    let missed_policy = decode_missed_policy(&missed_str)
        .map_err(|err| SqlError::FromSqlConversionFailure(10, SqlType::Text, Box::new(err)))?;
    Ok(ScheduleRecord {
        schedule_id: r.get(0)?,
        generation: i64_to_u64(r.get(1)?),
        occurrence_seq: i64_to_u64(r.get(2)?),
        target_address: r.get(3)?,
        handler_name: r.get(4)?,
        codec: r.get(5)?,
        payload: r.get(6)?,
        next_run_ms: i64_to_u64(r.get(7)?),
        recurrence: match interval_opt {
            Some(ms) => Recurrence::Every {
                interval_ms: i64_to_u64(ms).max(1),
            },
            None => Recurrence::OneShot,
        },
        late_policy: match late_opt {
            Some(ms) => LatePolicy::ExpireAfter {
                max_lateness_ms: i64_to_u64(ms),
            },
            None => LatePolicy::FireImmediately,
        },
        missed_policy,
        inbox_capacity: usize::try_from(r.get::<_, i64>(11)?).unwrap_or(1).max(1),
        active: active_i64 != 0,
        unknown_handler_preserved: unknown_i64 != 0,
    })
}
