//! Deterministic `redb` transaction materializers (`apply_op`) and MVCC `ReadTransaction`
//! query handlers (`run_query`) implementing the complete `DurableHost` semantics.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use redb::{ReadTransaction, ReadableTable, Table, WriteTransaction};
use relega_core::messaging::AckStatus;
use relega_storage::{
    CheckpointState, DURABLE_SNAPSHOT_FORMAT_VERSION, DurableActor, DurableDiagnostics,
    DurableEffectId, DurableError, DurableHostSnapshot, DurableReceiptSnapshot,
    DurableStreamSnapshot, DurableSubscriptionSnapshot, EffectStatus, ExhaustedInboxInfo,
    InboxEntry, OutboxRecord, ReconcileAction, RetentionPolicy, SCHEDULE_INBOX_CODEC, ScheduleOp,
    ScheduleRecord, ScheduledCommandEnvelope, StreamCheckpoint, StreamEvent,
    SubscriberRetentionMode, SubscriptionLagInfo, UnknownEffectInfo, VerifiedCheckpoint,
    compute_advance_plan, compute_prune_boundary, validate_checkpoint_promotion,
};

use crate::metadata::{MetadataState, range_contains, run_metadata_query};
use crate::protocol::{
    DIRTY_FLAG_INBOX, DIRTY_FLAG_OUTBOX, DIRTY_FLAG_TIMER, DurableLogOp, DurableQuery,
    DurableQueryReply, DurableReply, RetentionPruneReport, ShardFence, WireAckStatus,
    WireAdmissionLevel, WireAdmitDueReport, WireAdmitOutcome, WireCasExpected, WireCasOutcome,
    WireCompactionReport, WireDeliveryPolicy, WireDurableError, WireDurableReceipt,
    WireReplaySnapshot, WireStoredValue, WireStreamGuard, WireSubscriptionPoll, WireTurnCommit,
    WireTurnCommitKind, stream_routing_key,
};
use crate::redb_engine::{
    ACTORS_TABLE, CHECKPOINTS_TABLE, DIRTY_KEYS_TABLE, DOMAIN_OPS_AGE_TABLE, DOMAIN_OPS_TABLE,
    INBOX_TABLE, KV_DATA_TABLE, META_KV_LOGICAL_MS_KEY, META_NEXT_DOMAIN_OP_SEQ_KEY,
    META_STATE_KEY, META_TABLE, METADATA_TABLE, OUTBOX_TABLE, RECEIPT_EXPIRY_TABLE, RECEIPTS_TABLE,
    SCHEDULES_TABLE, SHARD_FENCE_KEY, SOURCE_OFFSETS_TABLE, SPLIT_STAGING_TABLE,
    STREAMS_EVENTS_TABLE, STREAMS_META_TABLE, SUBSCRIPTIONS_TABLE, StoredKvEntry, StoredReceipt,
    StoredStreamMeta, StoredSubscription, TIMERS_INDEX_TABLE, apply_mvcc_stream_to_wtx,
    prune_key_range_wtx,
};

const DEFAULT_SUBSCRIPTION_VISIBILITY_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_EFFECT_CLAIM_LEASE_MS: u64 = 30_000;

fn db_err<E: Display>(e: E) -> WireDurableError {
    WireDurableError::Storage(e.to_string())
}

fn to_wire_durable_err(err: DurableError) -> WireDurableError {
    match err {
        DurableError::Storage(se) => WireDurableError::Storage(se.to_string()),
        DurableError::UnsupportedPolicy(p) => WireDurableError::UnsupportedPolicy(p.into()),
        DurableError::InboxFull => WireDurableError::InboxFull,
        DurableError::Conflict => WireDurableError::Conflict,
        DurableError::StaleOwner => WireDurableError::StaleOwner,
        DurableError::SequenceMismatch => WireDurableError::SequenceMismatch,
        DurableError::StreamRevisionConflict { expected, actual } => {
            WireDurableError::StreamRevisionConflict { expected, actual }
        }
        DurableError::CheckpointInvalid(s) => WireDurableError::CheckpointInvalid(s),
        DurableError::DuplicateOperationKey => WireDurableError::DuplicateOperationKey,
        DurableError::BlockedByUnknown(id) => WireDurableError::BlockedByUnknown(id),
        DurableError::NotFound => WireDurableError::NotFound,
        DurableError::Unauthorized => WireDurableError::Unauthorized,
        DurableError::OutOfOrderAck => WireDurableError::OutOfOrderAck,
        DurableError::InFlightLimit => WireDurableError::InFlightLimit,
        DurableError::InvalidArgument(s) => WireDurableError::InvalidArgument(s),
        other => WireDurableError::Storage(other.to_string()),
    }
}

/// Update `DIRTY_KEYS_TABLE` bitmask for `address` atomically inside `wtx`.
fn refresh_dirty_flags(wtx: &WriteTransaction, address: &str) -> Result<(), WireDurableError> {
    let has_inbox = {
        let tbl = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
        let mut found = false;
        for row in tbl
            .range((address, 0_u64)..=(address, u64::MAX))
            .map_err(db_err)?
        {
            let (_, v) = row.map_err(db_err)?;
            let entry: InboxEntry = serde_json::from_slice(v.value()).map_err(db_err)?;
            if !entry.exhausted {
                found = true;
                break;
            }
        }
        found
    };
    let has_outbox = {
        let tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
        let mut found = false;
        for row in tbl
            .range((address, 0_u64, 0_u64)..=(address, u64::MAX, u64::MAX))
            .map_err(db_err)?
        {
            let (_, v) = row.map_err(db_err)?;
            let rec: OutboxRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
            if matches!(rec.status, EffectStatus::Pending | EffectStatus::Claimed) {
                found = true;
                break;
            }
        }
        found
    };
    let mut dirty = wtx.open_table(DIRTY_KEYS_TABLE).map_err(db_err)?;
    let existing_timer = dirty
        .get(address)
        .map_err(db_err)?
        .map_or(0, |v| v.value() & DIRTY_FLAG_TIMER);
    let mut flags = existing_timer;
    if has_inbox {
        flags |= DIRTY_FLAG_INBOX;
    }
    if has_outbox {
        flags |= DIRTY_FLAG_OUTBOX;
    }
    if flags == 0 {
        let _ = dirty.remove(address);
    } else {
        let _ = dirty.insert(address, flags);
    }
    Ok(())
}

fn refresh_dirty_timer_flag(wtx: &WriteTransaction, address: &str) -> Result<(), WireDurableError> {
    let has_active_timer = {
        let idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
        let scheds = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
        let mut found = false;
        for row in idx.iter().map_err(db_err)? {
            let (k, _) = row.map_err(db_err)?;
            let sid = k.value().1;
            if let Some(raw) = scheds.get(sid).map_err(db_err)? {
                let rec: ScheduleRecord = serde_json::from_slice(raw.value()).map_err(db_err)?;
                if rec.active && rec.target_address == address {
                    found = true;
                    break;
                }
            }
        }
        found
    };
    mark_dirty_timer(wtx, address, has_active_timer)
}

fn mark_dirty_flag(
    wtx: &WriteTransaction,
    address: &str,
    flag: u8,
    active: bool,
) -> Result<(), WireDurableError> {
    let mut dirty = wtx.open_table(DIRTY_KEYS_TABLE).map_err(db_err)?;
    let cur = dirty.get(address).map_err(db_err)?.map_or(0, |v| v.value());
    let next = if active { cur | flag } else { cur & !flag };
    if next == 0 {
        let _ = dirty.remove(address);
    } else {
        let _ = dirty.insert(address, next);
    }
    Ok(())
}

fn mark_dirty_timer(
    wtx: &WriteTransaction,
    address: &str,
    active: bool,
) -> Result<(), WireDurableError> {
    mark_dirty_flag(wtx, address, DIRTY_FLAG_TIMER, active)
}

fn load_actor_wtx(
    wtx: &WriteTransaction,
    address: &str,
) -> Result<Option<DurableActor>, WireDurableError> {
    let tbl = wtx.open_table(ACTORS_TABLE).map_err(db_err)?;
    let Some(raw) = tbl.get(address).map_err(db_err)? else {
        return Ok(None);
    };
    serde_json::from_slice(raw.value())
        .map(Some)
        .map_err(db_err)
}

fn save_actor_wtx(wtx: &WriteTransaction, actor: &DurableActor) -> Result<(), WireDurableError> {
    let bytes = serde_json::to_vec(actor).map_err(db_err)?;
    let mut tbl = wtx.open_table(ACTORS_TABLE).map_err(db_err)?;
    let _ = tbl.insert(actor.address.as_str(), bytes.as_slice());
    Ok(())
}

fn apply_schedule_op_wtx(wtx: &WriteTransaction, op: &ScheduleOp) -> Result<(), WireDurableError> {
    match op {
        ScheduleOp::Upsert(spec) => {
            let prev = {
                let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                tbl.get(spec.schedule_id.as_str())
                    .map_err(db_err)?
                    .map(|v| serde_json::from_slice::<ScheduleRecord>(v.value()))
                    .transpose()
                    .map_err(db_err)?
            };
            if let Some(ref old) = prev
                && old.active
            {
                let mut idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
                let _ = idx.remove((old.next_run_ms, old.schedule_id.as_str()));
            }
            let next_gen = prev.map_or(1, |p| p.generation.saturating_add(1));
            let rec = ScheduleRecord {
                schedule_id: spec.schedule_id.clone(),
                generation: next_gen,
                occurrence_seq: 0,
                target_address: spec.target_address.clone(),
                handler_name: spec.handler_name.clone(),
                codec: spec.codec.clone(),
                payload: spec.payload.clone(),
                next_run_ms: spec.due_at_ms,
                recurrence: spec.recurrence,
                late_policy: spec.late_policy,
                missed_policy: spec.missed_policy,
                inbox_capacity: spec.inbox_capacity.max(1),
                active: true,
                unknown_handler_preserved: false,
            };
            let bytes = serde_json::to_vec(&rec).map_err(db_err)?;
            {
                let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                let _ = tbl.insert(rec.schedule_id.as_str(), bytes.as_slice());
            }
            {
                let mut idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
                let _ = idx.insert((rec.next_run_ms, rec.schedule_id.as_str()), 1);
            }
            mark_dirty_timer(wtx, &rec.target_address, true)?;
        }
        ScheduleOp::Cancel { schedule_id } => {
            let existing = {
                let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                tbl.get(schedule_id.as_str())
                    .map_err(db_err)?
                    .map(|v| serde_json::from_slice::<ScheduleRecord>(v.value()))
                    .transpose()
                    .map_err(db_err)?
            };
            if let Some(mut rec) = existing
                && rec.active
            {
                {
                    let mut idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
                    let _ = idx.remove((rec.next_run_ms, rec.schedule_id.as_str()));
                }
                rec.active = false;
                let target_addr = rec.target_address.clone();
                let bytes = serde_json::to_vec(&rec).map_err(db_err)?;
                {
                    let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                    let _ = tbl.insert(rec.schedule_id.as_str(), bytes.as_slice());
                }
                refresh_dirty_timer_flag(wtx, &target_addr)?;
            }
        }
    }
    Ok(())
}

/// Deterministically execute one replicated [`DurableLogOp`] inside `wtx`.
pub(crate) fn apply_op(wtx: &WriteTransaction, op: DurableLogOp) -> DurableReply {
    match apply_op_inner(wtx, op) {
        Ok(reply) => reply,
        Err(err) => DurableReply::Err(err),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single-admit helper operates directly on pre-opened redb tables across a batch run"
)]
fn apply_single_admit_in_tables(
    actors: &Table<'_, &str, &[u8]>,
    rcpts: &mut Table<'_, &str, &[u8]>,
    inbox: &mut Table<'_, (&str, u64), &[u8]>,
    dirty: &mut Table<'_, &str, u8>,
    address: &str,
    receipt_key: &str,
    codec: String,
    payload: Vec<u8>,
    policy: WireDeliveryPolicy,
    source_id: Option<i64>,
    source_stream: Option<String>,
    inbox_capacity: usize,
) -> Result<DurableReply, WireDurableError> {
    if matches!(policy, WireDeliveryPolicy::BestEffort) {
        return Err(WireDurableError::UnsupportedPolicy(policy));
    }
    if let Some(raw) = rcpts.get(receipt_key).map_err(db_err)? {
        let existing: StoredReceipt = serde_json::from_slice(raw.value()).map_err(db_err)?;
        if existing.record.address != address || existing.payload != payload {
            return Err(WireDurableError::Conflict);
        }
        return Ok(DurableReply::Admit(WireAdmitOutcome::Duplicate {
            seq: existing.record.seq,
            status: existing.record.status,
            cached_outcome: existing.record.cached_outcome,
        }));
    }
    let completed = match actors.get(address).map_err(db_err)? {
        Some(raw) => {
            let a: DurableActor = serde_json::from_slice(raw.value()).map_err(db_err)?;
            a.completed_seq
        }
        None => 0,
    };
    let mut queued_count = 0_usize;
    let mut max_queued = 0_u64;
    for row in inbox
        .range((address, 0_u64)..=(address, u64::MAX))
        .map_err(db_err)?
    {
        let (k, _) = row.map_err(db_err)?;
        queued_count += 1;
        max_queued = max_queued.max(k.value().1);
    }
    if queued_count >= inbox_capacity.max(1) {
        return Err(WireDurableError::InboxFull);
    }
    let seq = completed.max(max_queued).saturating_add(1);
    let entry = InboxEntry {
        address: address.to_owned(),
        seq,
        receipt_key: receipt_key.to_owned(),
        codec,
        payload: payload.clone(),
        attempts: 0,
        next_retry_ms: 0,
        last_error: None,
        exhausted: false,
    };
    let entry_bytes = serde_json::to_vec(&entry).map_err(db_err)?;
    let _ = inbox
        .insert((address, seq), entry_bytes.as_slice())
        .map_err(db_err)?;
    let stored_rcpt = StoredReceipt {
        record: WireDurableReceipt {
            receipt_key: receipt_key.to_owned(),
            address: address.to_owned(),
            seq,
            status: WireAckStatus::Accepted {
                level: WireAdmissionLevel::Quorum,
                seq,
            },
            cached_outcome: None,
            source_id,
        },
        payload,
        source_stream,
        expires_at_ms: None,
    };
    let rcpt_bytes = serde_json::to_vec(&stored_rcpt).map_err(db_err)?;
    let _ = rcpts
        .insert(receipt_key, rcpt_bytes.as_slice())
        .map_err(db_err)?;
    let cur = dirty.get(address).map_err(db_err)?.map_or(0, |v| v.value());
    if cur & DIRTY_FLAG_INBOX == 0 {
        let _ = dirty
            .insert(address, cur | DIRTY_FLAG_INBOX)
            .map_err(db_err)?;
    }
    Ok(DurableReply::Admit(WireAdmitOutcome::Accepted {
        level: WireAdmissionLevel::Quorum,
        seq,
    }))
}

/// Fast-path batch executor for consecutive [`DurableLogOp::Admit`] operations inside a single
/// `WriteTransaction`, opening `ACTORS_TABLE`, `RECEIPTS_TABLE`, `INBOX_TABLE`, and
/// `DIRTY_KEYS_TABLE` exactly once across the entire burst instead of 6× per operation.
pub(crate) fn apply_admit_run(wtx: &WriteTransaction, ops: Vec<DurableLogOp>) -> Vec<DurableReply> {
    let mut replies = Vec::with_capacity(ops.len());
    let Ok(actors) = wtx.open_table(ACTORS_TABLE) else {
        return vec![DurableReply::Err(db_err("open ACTORS_TABLE")); ops.len()];
    };
    let Ok(mut rcpts) = wtx.open_table(RECEIPTS_TABLE) else {
        return vec![DurableReply::Err(db_err("open RECEIPTS_TABLE")); ops.len()];
    };
    let Ok(mut inbox) = wtx.open_table(INBOX_TABLE) else {
        return vec![DurableReply::Err(db_err("open INBOX_TABLE")); ops.len()];
    };
    let Ok(mut dirty) = wtx.open_table(DIRTY_KEYS_TABLE) else {
        return vec![DurableReply::Err(db_err("open DIRTY_KEYS_TABLE")); ops.len()];
    };

    for op in ops {
        let DurableLogOp::Admit {
            address,
            receipt_key,
            codec,
            payload,
            policy,
            source_id,
            source_stream,
            inbox_capacity,
        } = op
        else {
            unreachable!("apply_admit_run only receives DurableLogOp::Admit");
        };
        match apply_single_admit_in_tables(
            &actors,
            &mut rcpts,
            &mut inbox,
            &mut dirty,
            &address,
            &receipt_key,
            codec,
            payload,
            policy,
            source_id,
            source_stream,
            inbox_capacity,
        ) {
            Ok(reply) => replies.push(reply),
            Err(err) => replies.push(DurableReply::Err(err)),
        }
    }
    replies
}

#[expect(
    clippy::too_many_lines,
    reason = "dispatches all DurableHost mutations deterministically inside one redb transaction"
)]
fn apply_op_inner(
    wtx: &WriteTransaction,
    op: DurableLogOp,
) -> Result<DurableReply, WireDurableError> {
    match op {
        DurableLogOp::ClaimOwner {
            address,
            owner_id,
            epoch,
        } => {
            let actor = if let Some(mut existing) = load_actor_wtx(wtx, &address)? {
                if epoch <= existing.owner_epoch {
                    return Err(WireDurableError::StaleOwner);
                }
                existing.owner_id = owner_id;
                existing.owner_epoch = epoch;
                existing
            } else {
                DurableActor {
                    address: address.clone(),
                    schema_version: 0,
                    revision: 0,
                    owner_id,
                    owner_epoch: epoch,
                    snapshot: Vec::new(),
                    completed_seq: 0,
                }
            };
            save_actor_wtx(wtx, &actor)?;
            Ok(DurableReply::Actor(actor))
        }
        DurableLogOp::Admit {
            address,
            receipt_key,
            codec,
            payload,
            policy,
            source_id,
            source_stream,
            inbox_capacity,
        } => {
            if matches!(policy, WireDeliveryPolicy::BestEffort) {
                return Err(WireDurableError::UnsupportedPolicy(policy));
            }
            {
                let rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
                if let Some(raw) = rcpts.get(receipt_key.as_str()).map_err(db_err)? {
                    let existing: StoredReceipt =
                        serde_json::from_slice(raw.value()).map_err(db_err)?;
                    if existing.record.address != address || existing.payload != payload {
                        return Err(WireDurableError::Conflict);
                    }
                    return Ok(DurableReply::Admit(WireAdmitOutcome::Duplicate {
                        seq: existing.record.seq,
                        status: existing.record.status,
                        cached_outcome: existing.record.cached_outcome,
                    }));
                }
            }
            let completed = load_actor_wtx(wtx, &address)?.map_or(0, |a| a.completed_seq);
            let (queued_count, max_queued) = {
                let inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
                let mut cnt = 0_usize;
                let mut max_s = 0_u64;
                for row in inbox
                    .range((address.as_str(), 0_u64)..=(address.as_str(), u64::MAX))
                    .map_err(db_err)?
                {
                    let (k, _) = row.map_err(db_err)?;
                    cnt += 1;
                    max_s = max_s.max(k.value().1);
                }
                (cnt, max_s)
            };
            if queued_count >= inbox_capacity.max(1) {
                return Err(WireDurableError::InboxFull);
            }
            let seq = completed.max(max_queued).saturating_add(1);
            let entry = InboxEntry {
                address: address.clone(),
                seq,
                receipt_key: receipt_key.clone(),
                codec,
                payload: payload.clone(),
                attempts: 0,
                next_retry_ms: 0,
                last_error: None,
                exhausted: false,
            };
            let entry_bytes = serde_json::to_vec(&entry).map_err(db_err)?;
            {
                let mut inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
                let _ = inbox.insert((address.as_str(), seq), entry_bytes.as_slice());
            }
            let stored_rcpt = StoredReceipt {
                record: WireDurableReceipt {
                    receipt_key: receipt_key.clone(),
                    address: address.clone(),
                    seq,
                    status: WireAckStatus::Accepted {
                        level: WireAdmissionLevel::Quorum,
                        seq,
                    },
                    cached_outcome: None,
                    source_id,
                },
                payload,
                source_stream,
                expires_at_ms: None,
            };
            let rcpt_bytes = serde_json::to_vec(&stored_rcpt).map_err(db_err)?;
            {
                let mut rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
                let _ = rcpts.insert(receipt_key.as_str(), rcpt_bytes.as_slice());
            }
            mark_dirty_flag(wtx, &address, DIRTY_FLAG_INBOX, true)?;
            Ok(DurableReply::Admit(WireAdmitOutcome::Accepted {
                level: WireAdmissionLevel::Quorum,
                seq,
            }))
        }
        DurableLogOp::CompleteTurnGuarded {
            commit,
            schedule_ops,
            stream_guard,
            now_ms,
        } => apply_complete_turn_guarded(wtx, commit, &schedule_ops, stream_guard.as_ref(), now_ms),
        DurableLogOp::RecordTurnFailure {
            address,
            expected_seq,
            owner_id,
            owner_epoch,
            safe_cause,
            backoff_ms,
            max_attempts,
            now_ms,
        } => {
            let actor = load_actor_wtx(wtx, &address)?.ok_or(WireDurableError::StaleOwner)?;
            if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
                return Err(WireDurableError::StaleOwner);
            }
            let head =
                first_inbox_entry_wtx(wtx, &address)?.ok_or(WireDurableError::SequenceMismatch)?;
            if head.seq != expected_seq {
                return Err(WireDurableError::SequenceMismatch);
            }
            let mut updated = head;
            updated.attempts = updated.attempts.saturating_add(1);
            updated.exhausted = updated.attempts >= max_attempts.max(1);
            updated.next_retry_ms = now_ms.saturating_add(backoff_ms);
            updated.last_error = Some(safe_cause.chars().take(256).collect());
            let bytes = serde_json::to_vec(&updated).map_err(db_err)?;
            {
                let mut inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
                let _ = inbox.insert((address.as_str(), updated.seq), bytes.as_slice());
            }
            refresh_dirty_flags(wtx, &address)?;
            Ok(DurableReply::InboxEntry(updated))
        }
        DurableLogOp::ManualRetryHead {
            address,
            authorized,
        } => {
            if !authorized {
                return Err(WireDurableError::Unauthorized);
            }
            let mut head =
                first_inbox_entry_wtx(wtx, &address)?.ok_or(WireDurableError::NotFound)?;
            head.attempts = 0;
            head.next_retry_ms = 0;
            head.exhausted = false;
            let bytes = serde_json::to_vec(&head).map_err(db_err)?;
            {
                let mut inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
                let _ = inbox.insert((address.as_str(), head.seq), bytes.as_slice());
            }
            refresh_dirty_flags(wtx, &address)?;
            Ok(DurableReply::InboxEntry(head))
        }
        DurableLogOp::ClaimNextEffect {
            address,
            owner_id,
            owner_epoch,
            now_ms,
            claim_lease_ms,
            target_filter,
        } => apply_claim_next_effect(
            wtx,
            &address,
            target_filter.as_deref(),
            &owner_id,
            owner_epoch,
            now_ms,
            claim_lease_ms,
        ),
        DurableLogOp::MarkEffectDelivered {
            id,
            owner_id,
            owner_epoch,
        } => {
            let actor = load_actor_wtx(wtx, &id.address)?.ok_or(WireDurableError::StaleOwner)?;
            if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
                return Err(WireDurableError::StaleOwner);
            }
            let mut rec = load_outbox_entry_wtx(wtx, &id)?.ok_or(WireDurableError::StaleOwner)?;
            let valid_claimed =
                rec.status == EffectStatus::Claimed && rec.claim_epoch == owner_epoch;
            let valid_fast_idempotent = rec.idempotent && rec.status == EffectStatus::Pending;
            if !valid_claimed && !valid_fast_idempotent {
                return Err(WireDurableError::StaleOwner);
            }
            rec.status = EffectStatus::Delivered;
            rec.last_error = None;
            save_outbox_entry_wtx(wtx, &rec)?;
            refresh_dirty_flags(wtx, &id.address)?;
            Ok(DurableReply::Unit)
        }
        DurableLogOp::MarkEffectUnknown {
            id,
            owner_id,
            owner_epoch,
            safe_cause,
        } => {
            let actor = load_actor_wtx(wtx, &id.address)?.ok_or(WireDurableError::StaleOwner)?;
            if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
                return Err(WireDurableError::StaleOwner);
            }
            let mut rec = load_outbox_entry_wtx(wtx, &id)?.ok_or(WireDurableError::StaleOwner)?;
            if rec.status != EffectStatus::Claimed || rec.claim_epoch != owner_epoch {
                return Err(WireDurableError::StaleOwner);
            }
            rec.status = EffectStatus::Unknown;
            rec.last_error = Some(safe_cause.chars().take(256).collect());
            save_outbox_entry_wtx(wtx, &rec)?;
            refresh_dirty_flags(wtx, &id.address)?;
            Ok(DurableReply::Unit)
        }
        DurableLogOp::MarkEffectRetryOrFail {
            id,
            owner_id,
            owner_epoch,
            safe_cause,
            retry_after_ms,
            max_attempts,
            now_ms,
        } => {
            let actor = load_actor_wtx(wtx, &id.address)?.ok_or(WireDurableError::StaleOwner)?;
            if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
                return Err(WireDurableError::StaleOwner);
            }
            let mut rec = load_outbox_entry_wtx(wtx, &id)?.ok_or(WireDurableError::StaleOwner)?;
            if rec.status != EffectStatus::Claimed || rec.claim_epoch != owner_epoch {
                return Err(WireDurableError::StaleOwner);
            }
            rec.last_error = Some(safe_cause.chars().take(256).collect());
            match retry_after_ms {
                Some(delay_ms) if rec.attempts < max_attempts.max(1) => {
                    rec.status = EffectStatus::Pending;
                    rec.next_retry_ms = now_ms.saturating_add(delay_ms);
                }
                _ => {
                    rec.status = EffectStatus::Failed;
                    rec.next_retry_ms = 0;
                }
            }
            let st = rec.status;
            save_outbox_entry_wtx(wtx, &rec)?;
            refresh_dirty_flags(wtx, &id.address)?;
            Ok(DurableReply::EffectStatus(st))
        }
        DurableLogOp::ReconcileUnknown {
            id,
            action,
            authorized,
        } => {
            if !authorized {
                return Err(WireDurableError::Unauthorized);
            }
            let mut rec = load_outbox_entry_wtx(wtx, &id)?.ok_or(WireDurableError::NotFound)?;
            if rec.status != EffectStatus::Unknown {
                return Err(WireDurableError::NotFound);
            }
            rec.status = match action {
                ReconcileAction::ConfirmDelivered => EffectStatus::Delivered,
                ReconcileAction::RequeuePending => EffectStatus::Pending,
                ReconcileAction::MarkFailed => EffectStatus::Failed,
            };
            rec.next_retry_ms = 0;
            let st = rec.status;
            save_outbox_entry_wtx(wtx, &rec)?;
            refresh_dirty_flags(wtx, &id.address)?;
            Ok(DurableReply::EffectStatus(st))
        }
        DurableLogOp::ManualRetryEffect { id, authorized } => {
            if !authorized {
                return Err(WireDurableError::Unauthorized);
            }
            let mut rec = load_outbox_entry_wtx(wtx, &id)?.ok_or(WireDurableError::NotFound)?;
            match rec.status {
                EffectStatus::Failed | EffectStatus::Pending => {
                    rec.status = EffectStatus::Pending;
                    rec.attempts = 0;
                    rec.next_retry_ms = 0;
                    save_outbox_entry_wtx(wtx, &rec)?;
                    refresh_dirty_flags(wtx, &id.address)?;
                    Ok(DurableReply::EffectStatus(EffectStatus::Pending))
                }
                EffectStatus::Unknown => Err(WireDurableError::BlockedByUnknown(rec.id)),
                EffectStatus::Delivered | EffectStatus::Claimed => Err(WireDurableError::Conflict),
            }
        }
        DurableLogOp::ConfirmSourceOffset {
            source_stream,
            confirmed_offset,
        } => {
            let mut tbl = wtx.open_table(SOURCE_OFFSETS_TABLE).map_err(db_err)?;
            let cur = tbl
                .get(source_stream.as_str())
                .map_err(db_err)?
                .map_or(i64::MIN, |v| v.value());
            let _ = tbl.insert(source_stream.as_str(), cur.max(confirmed_offset));
            Ok(DurableReply::Unit)
        }
        DurableLogOp::PruneCompletedReceipts { now_ms } => {
            let count = prune_expired_receipts_wtx(wtx, now_ms)?;
            Ok(DurableReply::Count(count))
        }
        DurableLogOp::RegisterSubscription {
            sub_id,
            stream_id,
            max_in_flight,
        } => {
            let mut tbl = wtx.open_table(SUBSCRIPTIONS_TABLE).map_err(db_err)?;
            if let Some(raw) = tbl
                .get((sub_id.as_str(), stream_id.as_str()))
                .map_err(db_err)?
            {
                let sub: StoredSubscription =
                    serde_json::from_slice(raw.value()).map_err(db_err)?;
                return Ok(DurableReply::U64(sub.acked_pos));
            }
            let sub = StoredSubscription {
                acked_pos: 0,
                max_in_flight: max_in_flight.max(1),
                delivered: BTreeSet::new(),
                delivered_leases: BTreeMap::new(),
                buffered_acks: BTreeSet::new(),
            };
            let bytes = serde_json::to_vec(&sub).map_err(db_err)?;
            let _ = tbl.insert((sub_id.as_str(), stream_id.as_str()), bytes.as_slice());
            Ok(DurableReply::U64(0))
        }
        DurableLogOp::PollSubscription {
            sub_id,
            stream_id,
            limit,
            now_ms,
            visibility_timeout_ms,
        } => apply_poll_subscription(
            wtx,
            &sub_id,
            &stream_id,
            limit,
            now_ms,
            visibility_timeout_ms,
        ),
        DurableLogOp::AckSubscription {
            sub_id,
            stream_id,
            position,
        } => {
            let mut sub = load_subscription_wtx(wtx, &sub_id, &stream_id)?
                .ok_or(WireDurableError::NotFound)?;
            let latest_pos = load_stream_meta_wtx(wtx, &stream_id)?.map_or(0, |m| m.latest_pos);
            if position > latest_pos {
                return Err(WireDurableError::OutOfOrderAck);
            }
            if position > sub.acked_pos {
                if !sub.delivered.remove(&position) && !sub.buffered_acks.contains(&position) {
                    return Err(WireDurableError::OutOfOrderAck);
                }
                sub.delivered_leases.remove(&position);
                sub.buffered_acks.insert(position);
                while sub.buffered_acks.remove(&(sub.acked_pos + 1)) {
                    sub.acked_pos += 1;
                }
            }
            let acked = sub.acked_pos;
            save_subscription_wtx(wtx, &sub_id, &stream_id, &sub)?;
            Ok(DurableReply::U64(acked))
        }
        DurableLogOp::ResyncSubscription {
            sub_id,
            stream_id,
            checkpoint_pos,
        } => {
            let mut sub = load_subscription_wtx(wtx, &sub_id, &stream_id)?
                .ok_or(WireDurableError::NotFound)?;
            sub.acked_pos = checkpoint_pos;
            sub.delivered.clear();
            sub.delivered_leases.clear();
            sub.buffered_acks.clear();
            save_subscription_wtx(wtx, &sub_id, &stream_id, &sub)?;
            Ok(DurableReply::Unit)
        }
        DurableLogOp::InstallStagingCheckpoint {
            stream_id,
            position,
            schema_version,
            snapshot,
        } => {
            let mut meta = load_stream_meta_wtx(wtx, &stream_id)?.unwrap_or_default();
            meta.next_checkpoint_gen = meta.next_checkpoint_gen.saturating_add(1);
            let generation = meta.next_checkpoint_gen;
            let cp = VerifiedCheckpoint::new(
                stream_id.clone(),
                generation,
                position,
                schema_version,
                snapshot,
                CheckpointState::Staging,
            );
            save_stream_meta_wtx(wtx, &stream_id, &meta)?;
            let cp_bytes = serde_json::to_vec(&cp).map_err(db_err)?;
            {
                let mut tbl = wtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
                let _ = tbl.insert((stream_id.as_str(), generation), cp_bytes.as_slice());
            }
            Ok(DurableReply::Checkpoint(cp))
        }
        DurableLogOp::PromoteCheckpoint {
            stream_id,
            generation,
        } => apply_promote_checkpoint(wtx, &stream_id, generation),
        DurableLogOp::PruneStreamWithPolicy {
            stream_id,
            retain_from_pos,
            audit_retain_from,
            allow_resync,
            prune_batch_size,
        } => apply_prune_stream(
            wtx,
            &stream_id,
            retain_from_pos,
            RetentionPolicy {
                audit_retain_from,
                subscriber_mode: if allow_resync {
                    SubscriberRetentionMode::AllowResyncWithCheckpoint
                } else {
                    SubscriberRetentionMode::BlockActive
                },
                prune_batch_size,
            },
        ),
        DurableLogOp::UpsertSchedule { spec } => {
            let id = spec.schedule_id.clone();
            apply_schedule_op_wtx(wtx, &ScheduleOp::Upsert(spec))?;
            let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            let raw = tbl
                .get(id.as_str())
                .map_err(db_err)?
                .ok_or(WireDurableError::NotFound)?;
            let rec: ScheduleRecord = serde_json::from_slice(raw.value()).map_err(db_err)?;
            Ok(DurableReply::Schedule(rec))
        }
        DurableLogOp::CancelSchedule { schedule_id } => {
            let fence = load_shard_fence_wtx(wtx)?;
            let was_active = {
                let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                tbl.get(schedule_id.as_str())
                    .map_err(db_err)?
                    .map(|v| serde_json::from_slice::<ScheduleRecord>(v.value()))
                    .transpose()
                    .map_err(db_err)?
                    .is_some_and(|r| {
                        r.active
                            && fence.as_ref().is_none_or(|f| {
                                f.active
                                    && range_contains(
                                        &f.range_lo,
                                        &f.range_hi,
                                        r.target_address.as_bytes(),
                                    )
                            })
                    })
            };
            if was_active {
                apply_schedule_op_wtx(wtx, &ScheduleOp::Cancel { schedule_id })?;
            }
            Ok(DurableReply::Bool(was_active))
        }
        DurableLogOp::ClaimDueS4 {
            schedule_id,
            expected_generation,
            expected_next_run_ms,
            now_ms,
        } => apply_claim_due_s4(
            wtx,
            &schedule_id,
            expected_generation,
            expected_next_run_ms,
            now_ms,
        ),
        DurableLogOp::AdmitDueMsg5 {
            known_handlers,
            now_ms,
        } => apply_admit_due_msg5(wtx, known_handlers.as_ref(), now_ms),
        DurableLogOp::PruneRetention {
            now_ms,
            prune_delivered_outbox,
            prune_inactive_schedules,
            max_domain_ops,
        } => apply_prune_retention(
            wtx,
            now_ms,
            prune_delivered_outbox,
            prune_inactive_schedules,
            max_domain_ops,
        ),
        DurableLogOp::PruneDeliveredOutbox { limit } => {
            let mut keys = Vec::new();
            if limit > 0 {
                let tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
                for row in tbl.iter().map_err(db_err)? {
                    if keys.len() >= limit {
                        break;
                    }
                    let (key_guard, val_guard) = row.map_err(db_err)?;
                    let rec: OutboxRecord =
                        serde_json::from_slice(val_guard.value()).map_err(db_err)?;
                    if rec.status == EffectStatus::Delivered {
                        let (addr, seq, idx) = key_guard.value();
                        keys.push((addr.to_owned(), seq, idx));
                    }
                }
            }
            let mut tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
            let mut removed = 0_usize;
            for (a, s, i) in keys {
                if tbl.remove((a.as_str(), s, i)).map_err(db_err)?.is_some() {
                    removed += 1;
                }
            }
            Ok(DurableReply::Count(removed))
        }
        DurableLogOp::PruneDomainOperations { limit } => {
            let removed = prune_oldest_domain_ops_wtx(wtx, limit)?;
            Ok(DurableReply::Count(removed))
        }
        DurableLogOp::PruneInactiveSchedules { limit } => {
            let mut keys: Vec<(String, String)> = Vec::new();
            if limit > 0 {
                let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                for row in tbl.iter().map_err(db_err)? {
                    if keys.len() >= limit {
                        break;
                    }
                    let (k, v) = row.map_err(db_err)?;
                    let rec: ScheduleRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
                    if !rec.active {
                        keys.push((k.value().to_owned(), rec.target_address));
                    }
                }
            }
            let mut removed = 0_usize;
            {
                let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
                for (k, _) in &keys {
                    if tbl.remove(k.as_str()).map_err(db_err)?.is_some() {
                        removed += 1;
                    }
                }
            }
            let mut touched_addrs = BTreeSet::new();
            for (_, addr) in keys {
                if touched_addrs.insert(addr.clone()) {
                    refresh_dirty_timer_flag(wtx, &addr)?;
                }
            }
            Ok(DurableReply::Count(removed))
        }
        DurableLogOp::Fenced {
            expected_epoch,
            routing_key,
            inner,
        } => {
            if let Some(fence) = load_shard_fence_wtx(wtx)? {
                validate_shard_fence(&fence, expected_epoch, &routing_key)?;
            }
            apply_op_inner(wtx, *inner)
        }
        DurableLogOp::SetShardFence { fence } => {
            let bytes = serde_json::to_vec(&fence).map_err(db_err)?;
            let mut tbl = wtx.open_table(METADATA_TABLE).map_err(db_err)?;
            let _ = tbl.insert(SHARD_FENCE_KEY, bytes.as_slice());
            Ok(DurableReply::Unit)
        }
        DurableLogOp::ImportRangeChunk {
            transfer_id,
            chunk_index,
            is_first,
            is_last,
            replace_existing,
            data,
        } => apply_import_range_chunk(
            wtx,
            transfer_id,
            chunk_index,
            is_first,
            is_last,
            replace_existing,
            &data,
        ),
        DurableLogOp::PruneKeyRange { range_lo, range_hi } => {
            let removed = prune_key_range_wtx(wtx, &range_lo, &range_hi)
                .map_err(WireDurableError::Storage)?;
            Ok(DurableReply::Count(removed))
        }
        DurableLogOp::ImportDurableSnapshotSlice { slice } => {
            apply_import_durable_snapshot_slice_wtx(wtx, &slice)?;
            Ok(DurableReply::Unit)
        }
        DurableLogOp::KvPut {
            key,
            value,
            ttl_ms,
            now_ms,
            max_backward_skew_ms,
        } => apply_kv_put_wtx(wtx, &key, value, ttl_ms, now_ms, max_backward_skew_ms),
        DurableLogOp::KvDelete {
            key,
            now_ms,
            max_backward_skew_ms,
        } => apply_kv_delete_wtx(wtx, &key, now_ms, max_backward_skew_ms),
        DurableLogOp::KvCompareAndSet {
            key,
            expected,
            value,
            ttl_ms,
            now_ms,
            max_backward_skew_ms,
        } => apply_kv_cas_wtx(
            wtx,
            &key,
            &expected,
            value,
            ttl_ms,
            now_ms,
            max_backward_skew_ms,
        ),
        DurableLogOp::KvCompareAndDelete {
            key,
            expected_version,
            now_ms,
            max_backward_skew_ms,
        } => apply_kv_cad_wtx(wtx, &key, expected_version, now_ms, max_backward_skew_ms),
    }
}

fn check_clock_skew(
    observed_ms: u64,
    logical_floor_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<(), WireDurableError> {
    if let Some(max_skew_ms) = max_backward_skew_ms
        && logical_floor_ms.saturating_sub(observed_ms) > max_skew_ms
    {
        return Err(WireDurableError::ClockSkew {
            observed_ms,
            logical_floor_ms,
            max_skew_ms,
        });
    }
    Ok(())
}

fn advance_kv_logical_ms_wtx(
    wtx: &WriteTransaction,
    proposed_now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<u64, WireDurableError> {
    let mut meta = wtx.open_table(META_TABLE).map_err(db_err)?;
    let prev = meta
        .get(META_KV_LOGICAL_MS_KEY)
        .map_err(db_err)?
        .map_or(0, |v| v.value());
    check_clock_skew(proposed_now_ms, prev, max_backward_skew_ms)?;
    let effective = prev.max(proposed_now_ms);
    if effective > prev {
        let _ = meta.insert(META_KV_LOGICAL_MS_KEY, effective);
    }
    Ok(effective)
}

fn read_kv_logical_ms_rtx(
    rtx: &ReadTransaction,
    caller_now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<u64, WireDurableError> {
    let meta = rtx.open_table(META_TABLE).map_err(db_err)?;
    let stored = meta
        .get(META_KV_LOGICAL_MS_KEY)
        .map_err(db_err)?
        .map_or(0, |v| v.value());
    check_clock_skew(caller_now_ms, stored, max_backward_skew_ms)?;
    Ok(stored.max(caller_now_ms))
}

fn is_kv_entry_live(entry: &StoredKvEntry, now_ms: u64) -> bool {
    entry.value.is_some() && entry.expires_at_ms.is_none_or(|exp| now_ms < exp)
}

fn compute_kv_expiry(now_ms: u64, ttl_ms: Option<u64>) -> Option<u64> {
    ttl_ms.map(|ms| now_ms.saturating_add(ms))
}

fn apply_kv_put_wtx(
    wtx: &WriteTransaction,
    key: &str,
    value: Vec<u8>,
    ttl_ms: Option<u64>,
    now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<DurableReply, WireDurableError> {
    let effective_now = advance_kv_logical_ms_wtx(wtx, now_ms, max_backward_skew_ms)?;
    let expires_at_ms = compute_kv_expiry(effective_now, ttl_ms);
    let mut tbl = wtx.open_table(KV_DATA_TABLE).map_err(db_err)?;
    let prev_ver = match tbl.get(key).map_err(db_err)? {
        Some(raw) => {
            serde_json::from_slice::<StoredKvEntry>(raw.value())
                .map_err(db_err)?
                .version
        }
        None => 0,
    };
    let next_ver = prev_ver.saturating_add(1);
    let entry = StoredKvEntry {
        value: Some(value),
        version: next_ver,
        expires_at_ms,
    };
    let encoded = serde_json::to_vec(&entry).map_err(db_err)?;
    let _ = tbl.insert(key, encoded.as_slice());
    Ok(DurableReply::U64(next_ver))
}

fn apply_kv_delete_wtx(
    wtx: &WriteTransaction,
    key: &str,
    now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<DurableReply, WireDurableError> {
    let effective_now = advance_kv_logical_ms_wtx(wtx, now_ms, max_backward_skew_ms)?;
    let mut tbl = wtx.open_table(KV_DATA_TABLE).map_err(db_err)?;
    let prev = match tbl.get(key).map_err(db_err)? {
        Some(raw) => serde_json::from_slice::<StoredKvEntry>(raw.value()).map_err(db_err)?,
        None => return Ok(DurableReply::Bool(false)),
    };
    if !is_kv_entry_live(&prev, effective_now) {
        return Ok(DurableReply::Bool(false));
    }
    let tombstone = StoredKvEntry {
        value: None,
        version: prev.version.saturating_add(1),
        expires_at_ms: None,
    };
    let encoded = serde_json::to_vec(&tombstone).map_err(db_err)?;
    let _ = tbl.insert(key, encoded.as_slice());
    Ok(DurableReply::Bool(true))
}

fn apply_kv_cas_wtx(
    wtx: &WriteTransaction,
    key: &str,
    expected: &WireCasExpected,
    value: Vec<u8>,
    ttl_ms: Option<u64>,
    now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<DurableReply, WireDurableError> {
    let effective_now = advance_kv_logical_ms_wtx(wtx, now_ms, max_backward_skew_ms)?;
    let mut tbl = wtx.open_table(KV_DATA_TABLE).map_err(db_err)?;
    let prev = tbl
        .get(key)
        .map_err(db_err)?
        .map(|raw| serde_json::from_slice::<StoredKvEntry>(raw.value()))
        .transpose()
        .map_err(db_err)?;
    let live = prev
        .as_ref()
        .filter(|entry| is_kv_entry_live(entry, effective_now));

    let matched = match expected {
        WireCasExpected::Absent => live.is_none(),
        WireCasExpected::Version(v) => live.is_some_and(|e| e.version == *v),
        WireCasExpected::Exact(bytes) => {
            live.is_some_and(|e| e.value.as_deref() == Some(bytes.as_slice()))
        }
    };
    if !matched {
        let current = live.map(|e| WireStoredValue {
            value: e.value.clone().unwrap_or_default(),
            version: e.version,
        });
        return Ok(DurableReply::KvCas(WireCasOutcome::Conflict(current)));
    }
    let next_ver = prev.map_or(1, |e| e.version.saturating_add(1));
    let entry = StoredKvEntry {
        value: Some(value),
        version: next_ver,
        expires_at_ms: compute_kv_expiry(effective_now, ttl_ms),
    };
    let encoded = serde_json::to_vec(&entry).map_err(db_err)?;
    let _ = tbl.insert(key, encoded.as_slice());
    Ok(DurableReply::KvCas(WireCasOutcome::Applied(next_ver)))
}

fn apply_kv_cad_wtx(
    wtx: &WriteTransaction,
    key: &str,
    expected_version: u64,
    now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<DurableReply, WireDurableError> {
    let effective_now = advance_kv_logical_ms_wtx(wtx, now_ms, max_backward_skew_ms)?;
    let mut tbl = wtx.open_table(KV_DATA_TABLE).map_err(db_err)?;
    let prev = match tbl.get(key).map_err(db_err)? {
        Some(raw) => serde_json::from_slice::<StoredKvEntry>(raw.value()).map_err(db_err)?,
        None => return Ok(DurableReply::Bool(false)),
    };
    if !is_kv_entry_live(&prev, effective_now) || prev.version != expected_version {
        return Ok(DurableReply::Bool(false));
    }
    let tombstone = StoredKvEntry {
        value: None,
        version: prev.version.saturating_add(1),
        expires_at_ms: None,
    };
    let encoded = serde_json::to_vec(&tombstone).map_err(db_err)?;
    let _ = tbl.insert(key, encoded.as_slice());
    Ok(DurableReply::Bool(true))
}

#[expect(
    clippy::too_many_lines,
    reason = "idempotently materializes all durable snapshot collections and secondary indexes inside one redb write transaction"
)]
fn apply_import_durable_snapshot_slice_wtx(
    wtx: &WriteTransaction,
    slice: &DurableHostSnapshot,
) -> Result<(), WireDurableError> {
    let mut touched_addresses: BTreeSet<String> = BTreeSet::new();
    let mut touched_timer_addresses: BTreeSet<String> = BTreeSet::new();

    for actor in &slice.actors {
        save_actor_wtx(wtx, actor)?;
        touched_addresses.insert(actor.address.clone());
    }
    {
        let mut tbl = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
        for entry in &slice.inbox {
            let bytes = serde_json::to_vec(entry).map_err(db_err)?;
            let _ = tbl.insert((entry.address.as_str(), entry.seq), bytes.as_slice());
            touched_addresses.insert(entry.address.clone());
        }
    }
    {
        let mut rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
        let mut exp = wtx.open_table(RECEIPT_EXPIRY_TABLE).map_err(db_err)?;
        for rcpt in &slice.receipts {
            let ack: AckStatus = rcpt.status.into();
            let stored = StoredReceipt {
                record: WireDurableReceipt {
                    receipt_key: rcpt.receipt_key.clone(),
                    address: rcpt.address.clone(),
                    seq: rcpt.seq,
                    status: ack.into(),
                    cached_outcome: rcpt.cached_outcome.clone(),
                    source_id: rcpt.source_id,
                },
                payload: rcpt.payload.clone(),
                source_stream: rcpt.source_stream.clone(),
                expires_at_ms: rcpt.expires_at_ms,
            };
            let bytes = serde_json::to_vec(&stored).map_err(db_err)?;
            let _ = rcpts.insert(rcpt.receipt_key.as_str(), bytes.as_slice());
            if let Some(exp_ms) = rcpt.expires_at_ms {
                let _ = exp.insert((exp_ms, rcpt.receipt_key.as_str()), 1);
            }
        }
    }
    {
        let mut tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
        for rec in &slice.outbox {
            let idx = u64::try_from(rec.id.index).unwrap_or(u64::MAX);
            let bytes = serde_json::to_vec(rec).map_err(db_err)?;
            let _ = tbl.insert((rec.id.address.as_str(), rec.id.seq, idx), bytes.as_slice());
            touched_addresses.insert(rec.id.address.clone());
        }
    }
    if !slice.domain_ops.is_empty() {
        let mut next_seq = {
            let meta = wtx.open_table(META_TABLE).map_err(db_err)?;
            meta.get(META_NEXT_DOMAIN_OP_SEQ_KEY)
                .map_err(db_err)?
                .map_or(1, |v| v.value())
        };
        let mut ops = wtx.open_table(DOMAIN_OPS_TABLE).map_err(db_err)?;
        let mut age = wtx.open_table(DOMAIN_OPS_AGE_TABLE).map_err(db_err)?;
        for (op_key, result_bytes) in &slice.domain_ops {
            let existed = ops.get(op_key.as_str()).map_err(db_err)?.is_some();
            let _ = ops.insert(op_key.as_str(), result_bytes.as_slice());
            if !existed {
                let _ = age.insert((next_seq, op_key.as_str()), "");
                next_seq = next_seq.saturating_add(1);
            }
        }
        drop(ops);
        drop(age);
        let mut meta = wtx.open_table(META_TABLE).map_err(db_err)?;
        let _ = meta.insert(META_NEXT_DOMAIN_OP_SEQ_KEY, next_seq);
    }
    for stream in &slice.streams {
        let max_gen = stream
            .checkpoints
            .iter()
            .map(|c| c.generation)
            .max()
            .unwrap_or(0);
        let meta = StoredStreamMeta {
            earliest_pos: stream.earliest_pos,
            latest_pos: stream.latest_pos,
            checkpoint: stream.checkpoint.clone(),
            next_checkpoint_gen: max_gen,
        };
        {
            let mut tbl = wtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
            let bytes = serde_json::to_vec(&meta).map_err(db_err)?;
            let _ = tbl.insert(stream.stream_id.as_str(), bytes.as_slice());
        }
        {
            let mut tbl = wtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
            for ev in &stream.events {
                let bytes = serde_json::to_vec(ev).map_err(db_err)?;
                let _ = tbl.insert((stream.stream_id.as_str(), ev.position), bytes.as_slice());
            }
        }
        {
            let mut tbl = wtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
            for cp in &stream.checkpoints {
                let bytes = serde_json::to_vec(cp).map_err(db_err)?;
                let _ = tbl.insert((stream.stream_id.as_str(), cp.generation), bytes.as_slice());
            }
        }
    }
    {
        let mut tbl = wtx.open_table(SUBSCRIPTIONS_TABLE).map_err(db_err)?;
        for sub in &slice.subscriptions {
            let stored = StoredSubscription {
                acked_pos: sub.acked_pos,
                max_in_flight: sub.max_in_flight.max(1),
                delivered: BTreeSet::new(),
                delivered_leases: BTreeMap::new(),
                buffered_acks: BTreeSet::new(),
            };
            let bytes = serde_json::to_vec(&stored).map_err(db_err)?;
            let _ = tbl.insert(
                (sub.subscription_id.as_str(), sub.stream_id.as_str()),
                bytes.as_slice(),
            );
        }
    }
    {
        let mut tbl = wtx.open_table(SOURCE_OFFSETS_TABLE).map_err(db_err)?;
        for (src, offset) in &slice.source_offsets {
            let prev = tbl.get(src.as_str()).map_err(db_err)?.map(|v| v.value());
            if prev.is_none_or(|p| *offset > p) {
                let _ = tbl.insert(src.as_str(), *offset);
            }
        }
    }
    {
        let mut scheds = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
        let mut idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
        for sched in &slice.schedules {
            if let Some(prev_raw) = scheds.get(sched.schedule_id.as_str()).map_err(db_err)? {
                let prev: ScheduleRecord =
                    serde_json::from_slice(prev_raw.value()).map_err(db_err)?;
                if prev.active {
                    let _ = idx.remove((prev.next_run_ms, prev.schedule_id.as_str()));
                }
            }
            let bytes = serde_json::to_vec(sched).map_err(db_err)?;
            let _ = scheds.insert(sched.schedule_id.as_str(), bytes.as_slice());
            if sched.active {
                let _ = idx.insert((sched.next_run_ms, sched.schedule_id.as_str()), 1);
            }
            touched_timer_addresses.insert(sched.target_address.clone());
        }
    }
    for addr in touched_addresses {
        refresh_dirty_flags(wtx, &addr)?;
    }
    for addr in touched_timer_addresses {
        refresh_dirty_timer_flag(wtx, &addr)?;
    }
    Ok(())
}

fn load_shard_fence_wtx(wtx: &WriteTransaction) -> Result<Option<ShardFence>, WireDurableError> {
    let tbl = wtx.open_table(METADATA_TABLE).map_err(db_err)?;
    let Some(raw) = tbl.get(SHARD_FENCE_KEY).map_err(db_err)? else {
        return Ok(None);
    };
    serde_json::from_slice(raw.value())
        .map(Some)
        .map_err(db_err)
}

fn load_shard_fence_rtx(rtx: &ReadTransaction) -> Result<Option<ShardFence>, WireDurableError> {
    let tbl = rtx.open_table(METADATA_TABLE).map_err(db_err)?;
    let Some(raw) = tbl.get(SHARD_FENCE_KEY).map_err(db_err)? else {
        return Ok(None);
    };
    serde_json::from_slice(raw.value())
        .map(Some)
        .map_err(db_err)
}

fn shard_moved_error(fence: &ShardFence, routing_key: &[u8]) -> WireDurableError {
    if let Some(ref hint) = fence.moved_hint
        && (routing_key.is_empty() || range_contains(&hint.range_lo, &hint.range_hi, routing_key))
    {
        return WireDurableError::ShardMoved {
            shard: hint.target_shard,
            epoch: hint.target_epoch,
            hint_voters: hint.target_voters.clone(),
        };
    }
    WireDurableError::ShardMoved {
        shard: fence.shard_id,
        epoch: fence.epoch,
        hint_voters: fence.voters.clone(),
    }
}

fn validate_shard_fence(
    fence: &ShardFence,
    expected_epoch: u64,
    routing_key: &[u8],
) -> Result<(), WireDurableError> {
    if !fence.active {
        return Err(shard_moved_error(fence, routing_key));
    }
    if expected_epoch != 0 && expected_epoch < fence.epoch {
        return Err(shard_moved_error(fence, routing_key));
    }
    if !routing_key.is_empty() && !range_contains(&fence.range_lo, &fence.range_hi, routing_key) {
        return Err(shard_moved_error(fence, routing_key));
    }
    Ok(())
}

fn apply_import_range_chunk(
    wtx: &WriteTransaction,
    transfer_id: u64,
    chunk_index: u32,
    is_first: bool,
    is_last: bool,
    replace_existing: bool,
    data: &[u8],
) -> Result<DurableReply, WireDurableError> {
    if is_first {
        let stale: Vec<u32> = {
            let tbl = wtx.open_table(SPLIT_STAGING_TABLE).map_err(db_err)?;
            let mut idxs = Vec::new();
            for row in tbl
                .range((transfer_id, 0_u32)..=(transfer_id, u32::MAX))
                .map_err(db_err)?
            {
                idxs.push(row.map_err(db_err)?.0.value().1);
            }
            idxs
        };
        let mut tbl = wtx.open_table(SPLIT_STAGING_TABLE).map_err(db_err)?;
        for idx in stale {
            let _ = tbl.remove((transfer_id, idx));
        }
    }
    {
        let mut tbl = wtx.open_table(SPLIT_STAGING_TABLE).map_err(db_err)?;
        let _ = tbl.insert((transfer_id, chunk_index), data);
    }
    if is_last {
        let (combined, idxs) = {
            let tbl = wtx.open_table(SPLIT_STAGING_TABLE).map_err(db_err)?;
            let mut buf = Vec::new();
            let mut idxs = Vec::new();
            for row in tbl
                .range((transfer_id, 0_u32)..=(transfer_id, u32::MAX))
                .map_err(db_err)?
            {
                let (k, v) = row.map_err(db_err)?;
                idxs.push(k.value().1);
                buf.extend_from_slice(v.value());
            }
            (buf, idxs)
        };
        // Validate strict chunk contiguity `0..=chunk_index` before applying.
        let expected_len = usize::try_from(chunk_index)
            .ok()
            .and_then(|v| v.checked_add(1))
            .ok_or_else(|| WireDurableError::Corruption(String::from("chunk_index overflow")))?;
        if idxs.len() != expected_len
            || idxs
                .iter()
                .enumerate()
                .any(|(pos, &idx)| usize::try_from(idx).ok() != Some(pos))
        {
            return Err(WireDurableError::Corruption(format!(
                "non-contiguous ImportRangeChunk sequence for transfer {transfer_id}"
            )));
        }
        apply_mvcc_stream_to_wtx(wtx, &combined, replace_existing)
            .map_err(WireDurableError::Corruption)?;
        let mut tbl = wtx.open_table(SPLIT_STAGING_TABLE).map_err(db_err)?;
        for idx in idxs {
            let _ = tbl.remove((transfer_id, idx));
        }
    }
    Ok(DurableReply::Unit)
}

fn prune_oldest_domain_ops_wtx(
    wtx: &WriteTransaction,
    limit: usize,
) -> Result<usize, WireDurableError> {
    if limit == 0 {
        return Ok(0);
    }
    let aged_keys: Vec<(u64, String)> = {
        let age_tbl = wtx.open_table(DOMAIN_OPS_AGE_TABLE).map_err(db_err)?;
        let mut list = Vec::new();
        for row in age_tbl.iter().map_err(db_err)? {
            if list.len() >= limit {
                break;
            }
            let (k, _) = row.map_err(db_err)?;
            let (seq, op_key) = k.value();
            list.push((seq, op_key.to_owned()));
        }
        list
    };
    let mut removed = 0_usize;
    {
        let mut age_tbl = wtx.open_table(DOMAIN_OPS_AGE_TABLE).map_err(db_err)?;
        let mut ops_tbl = wtx.open_table(DOMAIN_OPS_TABLE).map_err(db_err)?;
        for (seq, op_key) in &aged_keys {
            let _ = age_tbl.remove((*seq, op_key.as_str()));
            if ops_tbl.remove(op_key.as_str()).map_err(db_err)?.is_some() {
                removed += 1;
            }
        }
    }
    // Fallback for any legacy domain_ops rows created before DOMAIN_OPS_AGE_TABLE existed.
    if removed < limit {
        let rem = limit - removed;
        let legacy_keys: Vec<String> = {
            let ops_tbl = wtx.open_table(DOMAIN_OPS_TABLE).map_err(db_err)?;
            let mut list = Vec::new();
            for row in ops_tbl.iter().map_err(db_err)? {
                if list.len() >= rem {
                    break;
                }
                list.push(row.map_err(db_err)?.0.value().to_owned());
            }
            list
        };
        let mut ops_tbl = wtx.open_table(DOMAIN_OPS_TABLE).map_err(db_err)?;
        for k in legacy_keys {
            if ops_tbl.remove(k.as_str()).map_err(db_err)?.is_some() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

fn first_inbox_entry_wtx(
    wtx: &WriteTransaction,
    address: &str,
) -> Result<Option<InboxEntry>, WireDurableError> {
    let inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
    let mut iter = inbox
        .range((address, 0_u64)..=(address, u64::MAX))
        .map_err(db_err)?;
    if let Some(row) = iter.next() {
        let (_, v) = row.map_err(db_err)?;
        let entry: InboxEntry = serde_json::from_slice(v.value()).map_err(db_err)?;
        Ok(Some(entry))
    } else {
        Ok(None)
    }
}

fn load_outbox_entry_wtx(
    wtx: &WriteTransaction,
    id: &DurableEffectId,
) -> Result<Option<OutboxRecord>, WireDurableError> {
    let tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
    let Some(raw) = tbl
        .get((id.address.as_str(), id.seq, id.index as u64))
        .map_err(db_err)?
    else {
        return Ok(None);
    };
    serde_json::from_slice(raw.value())
        .map(Some)
        .map_err(db_err)
}

fn save_outbox_entry_wtx(
    wtx: &WriteTransaction,
    rec: &OutboxRecord,
) -> Result<(), WireDurableError> {
    let bytes = serde_json::to_vec(rec).map_err(db_err)?;
    let mut tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
    let _ = tbl.insert(
        (rec.id.address.as_str(), rec.id.seq, rec.id.index as u64),
        bytes.as_slice(),
    );
    Ok(())
}

fn load_stream_meta_wtx(
    wtx: &WriteTransaction,
    stream_id: &str,
) -> Result<Option<StoredStreamMeta>, WireDurableError> {
    let tbl = wtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
    let Some(raw) = tbl.get(stream_id).map_err(db_err)? else {
        return Ok(None);
    };
    serde_json::from_slice(raw.value())
        .map(Some)
        .map_err(db_err)
}

fn save_stream_meta_wtx(
    wtx: &WriteTransaction,
    stream_id: &str,
    meta: &StoredStreamMeta,
) -> Result<(), WireDurableError> {
    let bytes = serde_json::to_vec(meta).map_err(db_err)?;
    let mut tbl = wtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
    let _ = tbl.insert(stream_id, bytes.as_slice());
    Ok(())
}

fn load_subscription_wtx(
    wtx: &WriteTransaction,
    sub_id: &str,
    stream_id: &str,
) -> Result<Option<StoredSubscription>, WireDurableError> {
    let tbl = wtx.open_table(SUBSCRIPTIONS_TABLE).map_err(db_err)?;
    let Some(raw) = tbl.get((sub_id, stream_id)).map_err(db_err)? else {
        return Ok(None);
    };
    serde_json::from_slice(raw.value())
        .map(Some)
        .map_err(db_err)
}

fn save_subscription_wtx(
    wtx: &WriteTransaction,
    sub_id: &str,
    stream_id: &str,
    sub: &StoredSubscription,
) -> Result<(), WireDurableError> {
    let bytes = serde_json::to_vec(sub).map_err(db_err)?;
    let mut tbl = wtx.open_table(SUBSCRIPTIONS_TABLE).map_err(db_err)?;
    let _ = tbl.insert((sub_id, stream_id), bytes.as_slice());
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "atomic Transaction 2 validates owner, revision, seq, stream guard, domain op, facts, outbox, and schedules together"
)]
fn apply_complete_turn_guarded(
    wtx: &WriteTransaction,
    commit: WireTurnCommit,
    schedule_ops: &[ScheduleOp],
    stream_guard: Option<&WireStreamGuard>,
    now_ms: u64,
) -> Result<DurableReply, WireDurableError> {
    if let (Some(sg), WireTurnCommitKind::Commit { facts, .. }) = (stream_guard, &commit.kind)
        && let Some(bad) = facts.iter().find(|f| f.stream_id != sg.stream_id)
    {
        return Err(WireDurableError::InvalidArgument(format!(
            "fact stream_id {:?} does not match StreamRevisionGuard stream_id {:?}",
            bad.stream_id, sg.stream_id
        )));
    }

    let mut actor = load_actor_wtx(wtx, &commit.address)?.ok_or(WireDurableError::StaleOwner)?;
    if actor.owner_id != commit.owner_id || actor.owner_epoch != commit.owner_epoch {
        return Err(WireDurableError::StaleOwner);
    }
    if actor.revision != commit.expected_revision {
        return Err(WireDurableError::SequenceMismatch);
    }
    let head =
        first_inbox_entry_wtx(wtx, &commit.address)?.ok_or(WireDurableError::SequenceMismatch)?;
    if head.seq != commit.expected_seq {
        return Err(WireDurableError::SequenceMismatch);
    }
    if let Some(sg) = stream_guard {
        let actual = load_stream_meta_wtx(wtx, &sg.stream_id)?.map_or(0, |m| m.latest_pos);
        if actual != sg.expected_revision {
            return Err(WireDurableError::StreamRevisionConflict {
                expected: sg.expected_revision,
                actual,
            });
        }
    }

    if let Some(fence) = load_shard_fence_wtx(wtx)? {
        for op in schedule_ops {
            if let ScheduleOp::Upsert(spec) = op
                && !range_contains(
                    &fence.range_lo,
                    &fence.range_hi,
                    spec.target_address.as_bytes(),
                )
            {
                return Err(WireDurableError::InvalidArgument(format!(
                    "schedule target_address {:?} does not belong to actor shard",
                    spec.target_address
                )));
            }
        }
        if let WireTurnCommitKind::Commit { facts, .. } = &commit.kind {
            for fact in facts {
                let rk = stream_routing_key(&fact.stream_id);
                if !range_contains(&fence.range_lo, &fence.range_hi, rk.as_bytes()) {
                    return Err(WireDurableError::InvalidArgument(format!(
                        "fact stream_id {:?} does not belong to actor shard",
                        fact.stream_id
                    )));
                }
            }
        }
    }

    let (status, cached_outcome, emitted_effects) = match commit.kind {
        WireTurnCommitKind::Commit {
            schema_version,
            next_snapshot,
            cached_reply,
            operation_key,
            facts,
            effects,
        } => {
            let emitted_effects = !effects.is_empty();
            if let Some((op_key, op_val)) = operation_key {
                {
                    let mut ops = wtx.open_table(DOMAIN_OPS_TABLE).map_err(db_err)?;
                    if ops.get(op_key.as_str()).map_err(db_err)?.is_some() {
                        return Err(WireDurableError::DuplicateOperationKey);
                    }
                    let _ = ops.insert(op_key.as_str(), op_val.as_slice());
                }
                let seq = {
                    let mut meta = wtx.open_table(META_TABLE).map_err(db_err)?;
                    let next = meta
                        .get(META_NEXT_DOMAIN_OP_SEQ_KEY)
                        .map_err(db_err)?
                        .map_or(0, |v| v.value())
                        .saturating_add(1);
                    let _ = meta.insert(META_NEXT_DOMAIN_OP_SEQ_KEY, next);
                    next
                };
                let mut age_tbl = wtx.open_table(DOMAIN_OPS_AGE_TABLE).map_err(db_err)?;
                let _ = age_tbl.insert((seq, op_key.as_str()), commit.address.as_str());
            }
            actor.schema_version = schema_version;
            actor.revision = actor.revision.saturating_add(1);
            actor.snapshot = next_snapshot;
            actor.completed_seq = commit.expected_seq;
            save_actor_wtx(wtx, &actor)?;

            if !facts.is_empty() {
                let mut sev = wtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
                let mut smeta = wtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
                for fact in facts {
                    let mut meta = smeta
                        .get(fact.stream_id.as_str())
                        .map_err(db_err)?
                        .map(|v| serde_json::from_slice::<StoredStreamMeta>(v.value()))
                        .transpose()
                        .map_err(db_err)?
                        .unwrap_or_default();
                    let pos = meta.latest_pos.saturating_add(1);
                    if meta.earliest_pos == 0 {
                        meta.earliest_pos = pos;
                    }
                    meta.latest_pos = pos;
                    let ev = StreamEvent {
                        stream_id: fact.stream_id.clone(),
                        position: pos,
                        address: commit.address.clone(),
                        turn_seq: commit.expected_seq,
                        schema_version: fact.schema_version,
                        payload: fact.payload,
                    };
                    let ev_bytes = serde_json::to_vec(&ev).map_err(db_err)?;
                    let _ = sev.insert((fact.stream_id.as_str(), pos), ev_bytes.as_slice());
                    let meta_bytes = serde_json::to_vec(&meta).map_err(db_err)?;
                    let _ = smeta.insert(fact.stream_id.as_str(), meta_bytes.as_slice());
                }
            }

            if !effects.is_empty() {
                let mut outbox = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
                for (index, spec) in effects.into_iter().enumerate() {
                    let rec = OutboxRecord {
                        id: DurableEffectId {
                            address: commit.address.clone(),
                            seq: commit.expected_seq,
                            index,
                        },
                        target: spec.target,
                        payload: spec.payload,
                        idempotent: spec.idempotent,
                        status: EffectStatus::Pending,
                        claim_owner: None,
                        claim_epoch: 0,
                        attempts: 0,
                        next_retry_ms: 0,
                        last_error: None,
                    };
                    let bytes = serde_json::to_vec(&rec).map_err(db_err)?;
                    let _ = outbox.insert(
                        (commit.address.as_str(), commit.expected_seq, index as u64),
                        bytes.as_slice(),
                    );
                }
            }
            (
                WireAckStatus::Committed {
                    seq: commit.expected_seq,
                },
                cached_reply,
                emitted_effects,
            )
        }
        WireTurnCommitKind::Reject { cached_rejection } => {
            actor.completed_seq = commit.expected_seq;
            save_actor_wtx(wtx, &actor)?;
            (
                WireAckStatus::Rejected {
                    seq: commit.expected_seq,
                },
                Some(cached_rejection),
                false,
            )
        }
    };

    for op in schedule_ops {
        apply_schedule_op_wtx(wtx, op)?;
    }

    let has_inbox = {
        let mut inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
        let _ = inbox.remove((commit.address.as_str(), commit.expected_seq));
        let mut found = false;
        for row in inbox
            .range((commit.address.as_str(), 0_u64)..=(commit.address.as_str(), u64::MAX))
            .map_err(db_err)?
        {
            let (_, v) = row.map_err(db_err)?;
            let entry: InboxEntry = serde_json::from_slice(v.value()).map_err(db_err)?;
            if !entry.exhausted {
                found = true;
                break;
            }
        }
        found
    };

    {
        let mut rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
        let existing_rcpt = rcpts
            .get(head.receipt_key.as_str())
            .map_err(db_err)?
            .map(|v| serde_json::from_slice::<StoredReceipt>(v.value()))
            .transpose()
            .map_err(db_err)?;
        if let Some(mut rcpt) = existing_rcpt {
            rcpt.record.status = status;
            rcpt.record.cached_outcome = cached_outcome;
            let exp = commit.receipt_ttl_ms.map(|ttl| now_ms.saturating_add(ttl));
            rcpt.expires_at_ms = exp;
            let bytes = serde_json::to_vec(&rcpt).map_err(db_err)?;
            let _ = rcpts.insert(head.receipt_key.as_str(), bytes.as_slice());
            if let Some(exp_ms) = exp {
                let mut idx = wtx.open_table(RECEIPT_EXPIRY_TABLE).map_err(db_err)?;
                let _ = idx.insert((exp_ms, head.receipt_key.as_str()), 1);
            }
        }
    }

    // Incremental DIRTY_KEYS_TABLE update without re-scanning/re-opening INBOX_TABLE or
    // deserializing OUTBOX_TABLE when we already know outbox status!
    let mut dirty = wtx.open_table(DIRTY_KEYS_TABLE).map_err(db_err)?;
    let existing = dirty
        .get(commit.address.as_str())
        .map_err(db_err)?
        .map_or(0, |v| v.value());
    let mut flags = existing & (DIRTY_FLAG_TIMER | DIRTY_FLAG_OUTBOX);
    if has_inbox {
        flags |= DIRTY_FLAG_INBOX;
    }
    if emitted_effects {
        flags |= DIRTY_FLAG_OUTBOX;
    }
    if flags == 0 {
        let _ = dirty.remove(commit.address.as_str());
    } else if flags != existing {
        let _ = dirty.insert(commit.address.as_str(), flags);
    }
    Ok(DurableReply::AckStatus(status))
}

fn apply_claim_next_effect(
    wtx: &WriteTransaction,
    address: &str,
    target_filter: Option<&str>,
    owner_id: &str,
    owner_epoch: u64,
    now_ms: u64,
    claim_lease_ms: u64,
) -> Result<DurableReply, WireDurableError> {
    let actor = load_actor_wtx(wtx, address)?.ok_or(WireDurableError::StaleOwner)?;
    if actor.owner_id != owner_id || actor.owner_epoch != owner_epoch {
        return Err(WireDurableError::StaleOwner);
    }
    let head = {
        let tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
        let mut found = None;
        for row in tbl
            .range((address, 0_u64, 0_u64)..=(address, u64::MAX, u64::MAX))
            .map_err(db_err)?
        {
            let (_, v) = row.map_err(db_err)?;
            let rec: OutboxRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
            if target_filter.is_some_and(|t| rec.target != t) {
                continue;
            }
            if !matches!(rec.status, EffectStatus::Delivered | EffectStatus::Failed) {
                found = Some(rec);
                break;
            }
        }
        found
    };
    let Some(mut rec) = head else {
        return Ok(DurableReply::OptOutbox(None));
    };
    if rec.status == EffectStatus::Unknown {
        return Err(WireDurableError::BlockedByUnknown(rec.id));
    }
    if rec.status == EffectStatus::Claimed && !rec.idempotent {
        rec.status = EffectStatus::Unknown;
        rec.last_error = Some(String::from(
            "unresolved prior claim on non-idempotent effect",
        ));
        let blocked_id = rec.id.clone();
        save_outbox_entry_wtx(wtx, &rec)?;
        refresh_dirty_flags(wtx, address)?;
        return Err(WireDurableError::BlockedByUnknown(blocked_id));
    }
    if now_ms < rec.next_retry_ms {
        return Ok(DurableReply::OptOutbox(None));
    }
    rec.status = EffectStatus::Claimed;
    rec.claim_owner = Some(owner_id.to_owned());
    rec.claim_epoch = owner_epoch;
    rec.attempts = rec.attempts.saturating_add(1);
    if rec.idempotent {
        let lease = if claim_lease_ms > 0 {
            claim_lease_ms
        } else {
            DEFAULT_EFFECT_CLAIM_LEASE_MS
        };
        if now_ms > 0 {
            rec.next_retry_ms = now_ms.saturating_add(lease);
        }
    }
    save_outbox_entry_wtx(wtx, &rec)?;
    refresh_dirty_flags(wtx, address)?;
    Ok(DurableReply::OptOutbox(Some(rec)))
}

fn prune_expired_receipts_wtx(
    wtx: &WriteTransaction,
    now_ms: u64,
) -> Result<usize, WireDurableError> {
    let candidates: Vec<(u64, String)> = {
        let idx = wtx.open_table(RECEIPT_EXPIRY_TABLE).map_err(db_err)?;
        let mut list = Vec::new();
        for row in idx
            .range((0_u64, "")..=(now_ms, "\u{10ffff}"))
            .map_err(db_err)?
        {
            let (k, _) = row.map_err(db_err)?;
            let (exp, rkey) = k.value();
            if exp <= now_ms {
                list.push((exp, rkey.to_owned()));
            }
        }
        list
    };
    let offsets: BTreeMap<String, i64> = {
        let tbl = wtx.open_table(SOURCE_OFFSETS_TABLE).map_err(db_err)?;
        let mut map = BTreeMap::new();
        for row in tbl.iter().map_err(db_err)? {
            let (k, v) = row.map_err(db_err)?;
            map.insert(k.value().to_owned(), v.value());
        }
        map
    };

    let mut rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
    let mut idx = wtx.open_table(RECEIPT_EXPIRY_TABLE).map_err(db_err)?;
    let mut pruned = 0_usize;
    for (exp, rkey) in candidates {
        let should_delete = match rcpts.get(rkey.as_str()).map_err(db_err)? {
            None => true,
            Some(raw) => {
                let rec: StoredReceipt = serde_json::from_slice(raw.value()).map_err(db_err)?;
                if matches!(rec.record.status, WireAckStatus::Accepted { .. }) {
                    false
                } else if let (Some(stream), Some(src_id)) =
                    (&rec.source_stream, rec.record.source_id)
                {
                    let confirmed = offsets.get(stream).copied().unwrap_or(i64::MIN);
                    src_id < confirmed
                } else {
                    true
                }
            }
        };
        if should_delete {
            let existed = rcpts.remove(rkey.as_str()).map_err(db_err)?.is_some();
            let _ = idx.remove((exp, rkey.as_str()));
            if existed {
                pruned += 1;
            }
        }
    }
    Ok(pruned)
}

fn verified_gap_checkpoint_wtx(
    wtx: &WriteTransaction,
    meta: &StoredStreamMeta,
    stream_id: &str,
) -> Result<Option<StreamCheckpoint>, WireDurableError> {
    let cps = wtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
    let mut best_active: Option<VerifiedCheckpoint> = None;
    for row in cps
        .range((stream_id, 0_u64)..=(stream_id, u64::MAX))
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let cp: VerifiedCheckpoint = serde_json::from_slice(v.value()).map_err(db_err)?;
        if cp.state == CheckpointState::Active
            && best_active
                .as_ref()
                .is_none_or(|b| cp.generation > b.generation)
        {
            best_active = Some(cp);
        }
    }
    if let Some(active) = best_active {
        if !active.verify_integrity() {
            return Err(WireDurableError::Corruption(format!(
                "active checkpoint generation {} for stream {stream_id:?} failed CRC32",
                active.generation
            )));
        }
        return Ok(Some(active.to_stream_checkpoint()));
    }
    Ok(meta.checkpoint.clone())
}

fn apply_poll_subscription(
    wtx: &WriteTransaction,
    sub_id: &str,
    stream_id: &str,
    limit: usize,
    now_ms: u64,
    visibility_timeout_ms: u64,
) -> Result<DurableReply, WireDurableError> {
    let mut sub =
        load_subscription_wtx(wtx, sub_id, stream_id)?.ok_or(WireDurableError::NotFound)?;
    // Reclaim any in-flight positions whose visibility lease expired (crashed consumer recovery).
    if now_ms > 0 && !sub.delivered_leases.is_empty() {
        let expired: Vec<u64> = sub
            .delivered_leases
            .iter()
            .filter_map(|(&pos, &until)| (until > 0 && now_ms >= until).then_some(pos))
            .collect();
        for pos in expired {
            sub.delivered_leases.remove(&pos);
            sub.delivered.remove(&pos);
        }
    }
    let expected_next = sub.acked_pos.saturating_add(1);
    let avail = sub.max_in_flight.max(1).saturating_sub(sub.delivered.len());
    if avail == 0 {
        return Err(WireDurableError::InFlightLimit);
    }
    let Some(meta) = load_stream_meta_wtx(wtx, stream_id)? else {
        return Ok(DurableReply::SubPoll(WireSubscriptionPoll::Events(
            Vec::new(),
        )));
    };
    if meta.earliest_pos > 0 && expected_next < meta.earliest_pos {
        let checkpoint = verified_gap_checkpoint_wtx(wtx, &meta, stream_id)?;
        return Ok(DurableReply::SubPoll(WireSubscriptionPoll::Gap {
            expected_next,
            earliest_available: meta.earliest_pos,
            latest_position: meta.latest_pos,
            checkpoint,
        }));
    }
    let cap = limit.max(1).min(avail);
    let events = {
        let sev = wtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
        let mut out = Vec::with_capacity(cap);
        for row in sev
            .range((stream_id, expected_next)..=(stream_id, u64::MAX))
            .map_err(db_err)?
        {
            if out.len() >= cap {
                break;
            }
            let (k, v) = row.map_err(db_err)?;
            let pos = k.value().1;
            if !sub.delivered.contains(&pos) && !sub.buffered_acks.contains(&pos) {
                let ev: StreamEvent = serde_json::from_slice(v.value()).map_err(db_err)?;
                out.push(ev);
            }
        }
        out
    };
    let lease_dur = if visibility_timeout_ms > 0 {
        visibility_timeout_ms
    } else {
        DEFAULT_SUBSCRIPTION_VISIBILITY_TIMEOUT_MS
    };
    let lease_until = if now_ms > 0 {
        now_ms.saturating_add(lease_dur)
    } else {
        0
    };
    for ev in &events {
        sub.delivered.insert(ev.position);
        if lease_until > 0 {
            sub.delivered_leases.insert(ev.position, lease_until);
        }
    }
    save_subscription_wtx(wtx, sub_id, stream_id, &sub)?;
    Ok(DurableReply::SubPoll(WireSubscriptionPoll::Events(events)))
}

fn apply_promote_checkpoint(
    wtx: &WriteTransaction,
    stream_id: &str,
    generation: u64,
) -> Result<DurableReply, WireDurableError> {
    let mut meta = load_stream_meta_wtx(wtx, stream_id)?.ok_or(WireDurableError::NotFound)?;
    let all_cps: Vec<VerifiedCheckpoint> = {
        let tbl = wtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
        let mut list = Vec::new();
        for row in tbl
            .range((stream_id, 0_u64)..=(stream_id, u64::MAX))
            .map_err(db_err)?
        {
            let (_, v) = row.map_err(db_err)?;
            list.push(serde_json::from_slice::<VerifiedCheckpoint>(v.value()).map_err(db_err)?);
        }
        list
    };
    let staged = all_cps
        .iter()
        .find(|cp| cp.generation == generation)
        .cloned()
        .ok_or(WireDurableError::NotFound)?;
    let active_position = all_cps
        .iter()
        .filter(|cp| cp.state == CheckpointState::Active)
        .map(|cp| cp.position)
        .max();
    validate_checkpoint_promotion(&staged, active_position, meta.latest_pos)
        .map_err(to_wire_durable_err)?;

    // Verify suffix continuity strictly above staged.position up to meta.latest_pos.
    {
        let sev = wtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
        let mut expected = staged.position.saturating_add(1);
        for row in sev
            .range((stream_id, expected)..=(stream_id, u64::MAX))
            .map_err(db_err)?
        {
            let (k, _) = row.map_err(db_err)?;
            let pos = k.value().1;
            if pos != expected {
                return Err(WireDurableError::CheckpointInvalid(format!(
                    "suffix gap before promotion: expected {expected}, found {pos}"
                )));
            }
            expected = expected.saturating_add(1);
        }
        if expected <= meta.latest_pos {
            return Err(WireDurableError::CheckpointInvalid(format!(
                "incomplete suffix before promotion: expected through {}, reached {}",
                meta.latest_pos,
                expected.saturating_sub(1)
            )));
        }
    }

    let mut superseded_gens = Vec::new();
    {
        let mut tbl = wtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
        for mut cp in all_cps {
            if cp.generation == generation {
                continue;
            }
            if cp.state == CheckpointState::Active {
                cp.state = CheckpointState::Superseded;
                let b = serde_json::to_vec(&cp).map_err(db_err)?;
                let _ = tbl.insert((stream_id, cp.generation), b.as_slice());
            }
            if cp.state == CheckpointState::Superseded {
                superseded_gens.push(cp.generation);
            }
        }
        let promoted = VerifiedCheckpoint {
            state: CheckpointState::Active,
            ..staged
        };
        meta.checkpoint = Some(promoted.to_stream_checkpoint());
        let p_bytes = serde_json::to_vec(&promoted).map_err(db_err)?;
        let _ = tbl.insert((stream_id, generation), p_bytes.as_slice());
        superseded_gens.sort_unstable();
        if superseded_gens.len() > 2 {
            for &old_gen in &superseded_gens[..superseded_gens.len() - 2] {
                let _ = tbl.remove((stream_id, old_gen));
            }
        }
        save_stream_meta_wtx(wtx, stream_id, &meta)?;
        Ok(DurableReply::Checkpoint(promoted))
    }
}

fn apply_prune_stream(
    wtx: &WriteTransaction,
    stream_id: &str,
    retain_from_pos: u64,
    policy: RetentionPolicy,
) -> Result<DurableReply, WireDurableError> {
    let mut meta = load_stream_meta_wtx(wtx, stream_id)?.ok_or(WireDurableError::NotFound)?;
    let min_sub_acked: Option<u64> = match policy.subscriber_mode {
        SubscriberRetentionMode::BlockActive => {
            let subs = wtx.open_table(SUBSCRIPTIONS_TABLE).map_err(db_err)?;
            let mut min_pos: Option<u64> = None;
            for row in subs.iter().map_err(db_err)? {
                let (k, v) = row.map_err(db_err)?;
                if k.value().1 == stream_id {
                    let sub: StoredSubscription =
                        serde_json::from_slice(v.value()).map_err(db_err)?;
                    min_pos = Some(min_pos.map_or(sub.acked_pos, |m| m.min(sub.acked_pos)));
                }
            }
            min_pos
        }
        SubscriberRetentionMode::AllowResyncWithCheckpoint => None,
    };

    let active_cp = {
        let tbl = wtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
        let mut best: Option<VerifiedCheckpoint> = None;
        for row in tbl
            .range((stream_id, 0_u64)..=(stream_id, u64::MAX))
            .map_err(db_err)?
        {
            let (_, v) = row.map_err(db_err)?;
            let cp: VerifiedCheckpoint = serde_json::from_slice(v.value()).map_err(db_err)?;
            if cp.state == CheckpointState::Active
                && best.as_ref().is_none_or(|b| cp.generation > b.generation)
            {
                best = Some(cp);
            }
        }
        best
    }
    .ok_or_else(|| {
        WireDurableError::CheckpointInvalid(String::from(
            "cannot prune stream before a verified active checkpoint is installed",
        ))
    })?;
    if !active_cp.verify_integrity() {
        return Err(WireDurableError::CheckpointInvalid(String::from(
            "active checkpoint CRC32 integrity failed before prune",
        )));
    }
    let plan = compute_prune_boundary(active_cp.position, retain_from_pos, policy, min_sub_acked);
    let effective = plan.effective_retain_from;

    let to_delete: Vec<u64> = {
        let sev = wtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
        let mut keys = Vec::new();
        for row in sev
            .range((stream_id, 0_u64)..(stream_id, effective))
            .map_err(db_err)?
        {
            if policy.prune_batch_size > 0 && keys.len() >= policy.prune_batch_size {
                break;
            }
            let (k, _) = row.map_err(db_err)?;
            keys.push(k.value().1);
        }
        keys
    };
    let pruned = to_delete.len();
    let new_earliest = {
        let mut sev = wtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
        for pos in to_delete {
            let _ = sev.remove((stream_id, pos));
        }
        let mut next_iter = sev
            .range((stream_id, 0_u64)..=(stream_id, u64::MAX))
            .map_err(db_err)?;
        if let Some(first) = next_iter.next() {
            first.map_err(db_err)?.0.value().1
        } else {
            effective.max(meta.earliest_pos)
        }
    };
    meta.earliest_pos = new_earliest;
    save_stream_meta_wtx(wtx, stream_id, &meta)?;
    Ok(DurableReply::Compaction(WireCompactionReport {
        checkpoint_generation: active_cp.generation,
        checkpoint_position: active_cp.position,
        pruned_events: pruned,
        earliest_pos: meta.earliest_pos,
        retained_by_audit: plan.retained_by_audit,
        retained_by_subscribers: plan.retained_by_subscribers,
    }))
}

fn apply_claim_due_s4(
    wtx: &WriteTransaction,
    schedule_id: &str,
    expected_generation: u64,
    expected_next_run_ms: u64,
    now_ms: u64,
) -> Result<DurableReply, WireDurableError> {
    let fence = load_shard_fence_wtx(wtx)?;
    if let Some(ref f) = fence
        && !f.active
    {
        return Ok(DurableReply::DueOccurrences(Vec::new()));
    }
    let existing = {
        let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
        tbl.get(schedule_id)
            .map_err(db_err)?
            .map(|v| serde_json::from_slice::<ScheduleRecord>(v.value()))
            .transpose()
            .map_err(db_err)?
    };
    let Some(mut rec) = existing else {
        return Ok(DurableReply::DueOccurrences(Vec::new()));
    };
    if let Some(ref f) = fence
        && !range_contains(&f.range_lo, &f.range_hi, rec.target_address.as_bytes())
    {
        return Ok(DurableReply::DueOccurrences(Vec::new()));
    }
    if !rec.active
        || rec.generation != expected_generation
        || rec.next_run_ms != expected_next_run_ms
        || now_ms < rec.next_run_ms
    {
        return Ok(DurableReply::DueOccurrences(Vec::new()));
    }
    let Some(plan) = compute_advance_plan(&rec, now_ms) else {
        return Ok(DurableReply::DueOccurrences(Vec::new()));
    };
    {
        let mut idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
        let _ = idx.remove((rec.next_run_ms, rec.schedule_id.as_str()));
        if plan.next_active {
            let _ = idx.insert((plan.next_run_ms, rec.schedule_id.as_str()), 1);
        }
    }
    let target_addr = rec.target_address.clone();
    rec.occurrence_seq = plan.next_occurrence_seq;
    rec.next_run_ms = plan.next_run_ms;
    rec.active = plan.next_active;
    rec.unknown_handler_preserved = false;
    let bytes = serde_json::to_vec(&rec).map_err(db_err)?;
    {
        let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
        let _ = tbl.insert(rec.schedule_id.as_str(), bytes.as_slice());
    }
    if !plan.next_active {
        refresh_dirty_timer_flag(wtx, &target_addr)?;
    }
    Ok(DurableReply::DueOccurrences(plan.occurrences))
}

#[expect(
    clippy::too_many_lines,
    reason = "atomic due-schedule admission sweep checks fence, capacity, inserts inbox+receipts, and advances timer index"
)]
fn apply_admit_due_msg5(
    wtx: &WriteTransaction,
    known_handlers: Option<&BTreeSet<String>>,
    now_ms: u64,
) -> Result<DurableReply, WireDurableError> {
    let fence = load_shard_fence_wtx(wtx)?;
    if let Some(ref f) = fence
        && !f.active
    {
        return Ok(DurableReply::AdmitDue(WireAdmitDueReport::default()));
    }
    let due_ids: Vec<(u64, String)> = {
        let idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
        let mut list = Vec::new();
        for row in idx
            .range((0_u64, "")..=(now_ms, "\u{10ffff}"))
            .map_err(db_err)?
        {
            let (k, _) = row.map_err(db_err)?;
            let (run_ms, sid) = k.value();
            if run_ms <= now_ms {
                list.push((run_ms, sid.to_owned()));
            }
        }
        list
    };

    let mut report = WireAdmitDueReport::default();
    for (old_run_ms, sid) in due_ids {
        let Some(mut rec) = ({
            let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            tbl.get(sid.as_str())
                .map_err(db_err)?
                .map(|v| serde_json::from_slice::<ScheduleRecord>(v.value()))
                .transpose()
                .map_err(db_err)?
        }) else {
            continue;
        };
        if let Some(ref f) = fence
            && !range_contains(&f.range_lo, &f.range_hi, rec.target_address.as_bytes())
        {
            // Key has migrated to another shard; never double-fire a schedule across a split boundary.
            continue;
        }
        if !rec.active || rec.next_run_ms > now_ms {
            continue;
        }
        if let Some(known) = known_handlers
            && !known.contains(&rec.handler_name)
        {
            rec.unknown_handler_preserved = true;
            let bytes = serde_json::to_vec(&rec).map_err(db_err)?;
            let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            let _ = tbl.insert(rec.schedule_id.as_str(), bytes.as_slice());
            continue;
        }
        let Some(plan) = compute_advance_plan(&rec, now_ms) else {
            continue;
        };

        // Pre-check target address capacity before mutating this schedule.
        let new_count = {
            let rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
            let mut fresh = 0_usize;
            for occ in &plan.occurrences {
                if rcpts
                    .get(occ.occurrence_id.as_str())
                    .map_err(db_err)?
                    .is_none()
                {
                    fresh += 1;
                }
            }
            fresh
        };
        let (current_queued, mut max_seq) = {
            let inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
            let mut cnt = 0_usize;
            let mut ms = 0_u64;
            for row in inbox
                .range(
                    (rec.target_address.as_str(), 0_u64)..=(rec.target_address.as_str(), u64::MAX),
                )
                .map_err(db_err)?
            {
                cnt += 1;
                ms = ms.max(row.map_err(db_err)?.0.value().1);
            }
            (cnt, ms)
        };
        if current_queued.saturating_add(new_count) > rec.inbox_capacity.max(1) {
            report.deferred_full.push(sid);
            continue;
        }

        let completed = load_actor_wtx(wtx, &rec.target_address)?.map_or(0, |a| a.completed_seq);
        max_seq = max_seq.max(completed);

        for mut occ in plan.occurrences {
            let existing = {
                let rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
                rcpts
                    .get(occ.occurrence_id.as_str())
                    .map_err(db_err)?
                    .map(|v| serde_json::from_slice::<StoredReceipt>(v.value()))
                    .transpose()
                    .map_err(db_err)?
            };
            if let Some(ex) = existing {
                occ.admitted_seq = Some(ex.record.seq);
                report.admitted.push(occ);
                continue;
            }
            let envelope_bytes = ScheduledCommandEnvelope::from_occurrence(&occ)
                .encode_bytes()
                .map_err(db_err)?;
            max_seq = max_seq.saturating_add(1);
            let seq = max_seq;
            let entry = InboxEntry {
                address: occ.target_address.clone(),
                seq,
                receipt_key: occ.occurrence_id.clone(),
                codec: String::from(SCHEDULE_INBOX_CODEC),
                payload: envelope_bytes.clone(),
                attempts: 0,
                next_retry_ms: 0,
                last_error: None,
                exhausted: false,
            };
            let entry_bytes = serde_json::to_vec(&entry).map_err(db_err)?;
            {
                let mut inbox = wtx.open_table(INBOX_TABLE).map_err(db_err)?;
                let _ = inbox.insert((occ.target_address.as_str(), seq), entry_bytes.as_slice());
            }
            let stored = StoredReceipt {
                record: WireDurableReceipt {
                    receipt_key: occ.occurrence_id.clone(),
                    address: occ.target_address.clone(),
                    seq,
                    status: WireAckStatus::Accepted {
                        level: WireAdmissionLevel::Quorum,
                        seq,
                    },
                    cached_outcome: None,
                    source_id: None,
                },
                payload: envelope_bytes,
                source_stream: None,
                expires_at_ms: None,
            };
            let rcpt_bytes = serde_json::to_vec(&stored).map_err(db_err)?;
            {
                let mut rcpts = wtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
                let _ = rcpts.insert(occ.occurrence_id.as_str(), rcpt_bytes.as_slice());
            }
            occ.admitted_seq = Some(seq);
            report.admitted.push(occ);
        }

        {
            let mut idx = wtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
            let _ = idx.remove((old_run_ms, rec.schedule_id.as_str()));
            if plan.next_active {
                let _ = idx.insert((plan.next_run_ms, rec.schedule_id.as_str()), 1);
            }
        }
        rec.occurrence_seq = plan.next_occurrence_seq;
        rec.next_run_ms = plan.next_run_ms;
        rec.active = plan.next_active;
        rec.unknown_handler_preserved = false;
        let bytes = serde_json::to_vec(&rec).map_err(db_err)?;
        {
            let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            let _ = tbl.insert(rec.schedule_id.as_str(), bytes.as_slice());
        }
        if !plan.next_active {
            refresh_dirty_timer_flag(wtx, &rec.target_address)?;
        }
        refresh_dirty_flags(wtx, &rec.target_address)?;
    }
    Ok(DurableReply::AdmitDue(report))
}

fn apply_prune_retention(
    wtx: &WriteTransaction,
    now_ms: u64,
    drop_delivered_outbox: bool,
    drop_inactive_schedules: bool,
    max_domain_ops: usize,
) -> Result<DurableReply, WireDurableError> {
    let pruned_receipts = prune_expired_receipts_wtx(wtx, now_ms)?;
    let mut pruned_delivered_outbox = 0_usize;
    if drop_delivered_outbox {
        let keys: Vec<(String, u64, u64)> = {
            let tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
            let mut list = Vec::new();
            for row in tbl.iter().map_err(db_err)? {
                let (key_guard, val_guard) = row.map_err(db_err)?;
                let rec: OutboxRecord =
                    serde_json::from_slice(val_guard.value()).map_err(db_err)?;
                if rec.status == EffectStatus::Delivered {
                    let (addr, seq, idx) = key_guard.value();
                    list.push((addr.to_owned(), seq, idx));
                }
            }
            list
        };
        let mut tbl = wtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
        for (addr, seq, idx) in keys {
            if tbl
                .remove((addr.as_str(), seq, idx))
                .map_err(db_err)?
                .is_some()
            {
                pruned_delivered_outbox += 1;
            }
        }
    }
    let mut pruned_inactive_schedules = 0_usize;
    if drop_inactive_schedules {
        let keys: Vec<(String, String)> = {
            let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            let mut list = Vec::new();
            for row in tbl.iter().map_err(db_err)? {
                let (key_guard, val_guard) = row.map_err(db_err)?;
                let rec: ScheduleRecord =
                    serde_json::from_slice(val_guard.value()).map_err(db_err)?;
                if !rec.active {
                    list.push((key_guard.value().to_owned(), rec.target_address));
                }
            }
            list
        };
        {
            let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            for (sid, _) in &keys {
                if tbl.remove(sid.as_str()).map_err(db_err)?.is_some() {
                    pruned_inactive_schedules += 1;
                }
            }
        }
        let mut touched_addrs = BTreeSet::new();
        for (_, addr) in keys {
            if touched_addrs.insert(addr.clone()) {
                refresh_dirty_timer_flag(wtx, &addr)?;
            }
        }
    }
    let mut pruned_domain_ops = 0_usize;
    if max_domain_ops > 0 {
        let total = {
            let tbl = wtx.open_table(DOMAIN_OPS_TABLE).map_err(db_err)?;
            tbl.iter().map_err(db_err)?.count()
        };
        if total > max_domain_ops {
            pruned_domain_ops = prune_oldest_domain_ops_wtx(wtx, total - max_domain_ops)?;
        }
    }
    Ok(DurableReply::Retention(RetentionPruneReport {
        pruned_receipts,
        pruned_delivered_outbox,
        pruned_inactive_schedules,
        pruned_domain_ops,
    }))
}

/// Execute one read-only [`DurableQuery`] inside a non-blocking MVCC `ReadTransaction`.
pub(crate) fn run_query(rtx: &ReadTransaction, query: DurableQuery) -> DurableQueryReply {
    match run_query_inner(rtx, query) {
        Ok(reply) => reply,
        Err(err) => DurableQueryReply::Err(err),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "handles all ReadIndex-fenced MVCC queries against the 15 redb tables"
)]
fn run_query_inner(
    rtx: &ReadTransaction,
    query: DurableQuery,
) -> Result<DurableQueryReply, WireDurableError> {
    match query {
        DurableQuery::PeekHead { address } => {
            let tbl = rtx.open_table(INBOX_TABLE).map_err(db_err)?;
            let mut iter = tbl
                .range((address.as_str(), 0_u64)..=(address.as_str(), u64::MAX))
                .map_err(db_err)?;
            let entry = if let Some(row) = iter.next() {
                let (_, v) = row.map_err(db_err)?;
                Some(serde_json::from_slice::<InboxEntry>(v.value()).map_err(db_err)?)
            } else {
                None
            };
            Ok(DurableQueryReply::OptInbox(entry))
        }
        DurableQuery::Actor { address } => {
            let tbl = rtx.open_table(ACTORS_TABLE).map_err(db_err)?;
            let actor = match tbl.get(address.as_str()).map_err(db_err)? {
                Some(v) => Some(serde_json::from_slice::<DurableActor>(v.value()).map_err(db_err)?),
                None => None,
            };
            Ok(DurableQueryReply::OptActor(actor))
        }
        DurableQuery::ListActorAddresses { prefix } => {
            let fence = load_shard_fence_rtx(rtx)?;
            if let Some(ref f) = fence
                && !f.active
            {
                return Ok(DurableQueryReply::Addresses(Vec::new()));
            }
            let tbl = rtx.open_table(ACTORS_TABLE).map_err(db_err)?;
            let mut out = Vec::new();
            for row in tbl.range(prefix.as_str()..).map_err(db_err)? {
                let (k, _) = row.map_err(db_err)?;
                let addr = k.value();
                if !addr.starts_with(&prefix) {
                    break;
                }
                if let Some(ref f) = fence
                    && !range_contains(&f.range_lo, &f.range_hi, addr.as_bytes())
                {
                    continue;
                }
                out.push(addr.to_owned());
            }
            Ok(DurableQueryReply::Addresses(out))
        }
        DurableQuery::Receipt { receipt_key } => {
            let fence = load_shard_fence_rtx(rtx)?;
            if let Some(ref f) = fence
                && !f.active
            {
                return Ok(DurableQueryReply::OptReceipt(None));
            }
            let tbl = rtx.open_table(RECEIPTS_TABLE).map_err(db_err)?;
            let rec = match tbl.get(receipt_key.as_str()).map_err(db_err)? {
                Some(v) => {
                    let stored: StoredReceipt =
                        serde_json::from_slice(v.value()).map_err(db_err)?;
                    if let Some(ref f) = fence
                        && !range_contains(
                            &f.range_lo,
                            &f.range_hi,
                            stored.record.address.as_bytes(),
                        )
                    {
                        None
                    } else {
                        Some(stored.record)
                    }
                }
                None => None,
            };
            Ok(DurableQueryReply::OptReceipt(rec))
        }
        DurableQuery::OutboxFor { address } => {
            let tbl = rtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
            let mut list = Vec::new();
            for row in tbl
                .range((address.as_str(), 0_u64, 0_u64)..=(address.as_str(), u64::MAX, u64::MAX))
                .map_err(db_err)?
            {
                let (_, v) = row.map_err(db_err)?;
                list.push(serde_json::from_slice::<OutboxRecord>(v.value()).map_err(db_err)?);
            }
            Ok(DurableQueryReply::Outbox(list))
        }
        DurableQuery::ConfirmedSourceOffset { source_stream } => {
            let tbl = rtx.open_table(SOURCE_OFFSETS_TABLE).map_err(db_err)?;
            let offset = tbl
                .get(source_stream.as_str())
                .map_err(db_err)?
                .map_or(0, |v| v.value());
            Ok(DurableQueryReply::I64(offset))
        }
        DurableQuery::ReadStreamAfter {
            stream_id,
            after_pos,
            limit,
        } => {
            let smeta = rtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
            let Some(raw) = smeta.get(stream_id.as_str()).map_err(db_err)? else {
                return Ok(DurableQueryReply::SubPoll(WireSubscriptionPoll::Events(
                    Vec::new(),
                )));
            };
            let meta: StoredStreamMeta = serde_json::from_slice(raw.value()).map_err(db_err)?;
            let expected_next = after_pos.saturating_add(1);
            if meta.earliest_pos > expected_next {
                let checkpoint = verified_gap_checkpoint_rtx(rtx, &meta, &stream_id)?;
                return Ok(DurableQueryReply::SubPoll(WireSubscriptionPoll::Gap {
                    expected_next,
                    earliest_available: meta.earliest_pos,
                    latest_position: meta.latest_pos,
                    checkpoint,
                }));
            }
            let sev = rtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
            let cap = limit.max(1);
            let mut events = Vec::with_capacity(cap.min(256));
            for row in sev
                .range((stream_id.as_str(), expected_next)..=(stream_id.as_str(), u64::MAX))
                .map_err(db_err)?
            {
                if events.len() >= cap {
                    break;
                }
                let (_, v) = row.map_err(db_err)?;
                events.push(serde_json::from_slice::<StreamEvent>(v.value()).map_err(db_err)?);
            }
            Ok(DurableQueryReply::SubPoll(WireSubscriptionPoll::Events(
                events,
            )))
        }
        DurableQuery::StreamRevision { stream_id } => {
            let smeta = rtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
            let rev = match smeta.get(stream_id.as_str()).map_err(db_err)? {
                Some(v) => {
                    serde_json::from_slice::<StoredStreamMeta>(v.value())
                        .map_err(db_err)?
                        .latest_pos
                }
                None => 0,
            };
            Ok(DurableQueryReply::U64(rev))
        }
        DurableQuery::LoadCheckpoints { stream_id } => Ok(DurableQueryReply::Checkpoints(
            load_checkpoints_rtx(rtx, &stream_id)?,
        )),
        DurableQuery::LoadStreamRange { stream_id } => {
            let (e, l, evs) = load_stream_range_rtx(rtx, &stream_id)?;
            Ok(DurableQueryReply::StreamRange(e, l, evs))
        }
        DurableQuery::LoadReplaySnapshot { stream_id } => {
            let checkpoints = load_checkpoints_rtx(rtx, &stream_id)?;
            let (earliest_pos, latest_pos, events) = load_stream_range_rtx(rtx, &stream_id)?;
            Ok(DurableQueryReply::ReplaySnapshot(WireReplaySnapshot {
                checkpoints,
                earliest_pos,
                latest_pos,
                events,
            }))
        }
        DurableQuery::Schedule { schedule_id } => {
            let tbl = rtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            let rec = match tbl.get(schedule_id.as_str()).map_err(db_err)? {
                Some(v) => {
                    Some(serde_json::from_slice::<ScheduleRecord>(v.value()).map_err(db_err)?)
                }
                None => None,
            };
            Ok(DurableQueryReply::OptSchedule(rec))
        }
        DurableQuery::ListPendingSchedules => {
            let fence = load_shard_fence_rtx(rtx)?;
            if let Some(ref f) = fence
                && !f.active
            {
                return Ok(DurableQueryReply::Schedules(Vec::new()));
            }
            let idx = rtx.open_table(TIMERS_INDEX_TABLE).map_err(db_err)?;
            let tbl = rtx.open_table(SCHEDULES_TABLE).map_err(db_err)?;
            let mut list = Vec::new();
            for row in idx.iter().map_err(db_err)? {
                let (k, _) = row.map_err(db_err)?;
                let sid = k.value().1;
                if let Some(raw) = tbl.get(sid).map_err(db_err)? {
                    let rec: ScheduleRecord =
                        serde_json::from_slice(raw.value()).map_err(db_err)?;
                    if rec.active
                        && fence.as_ref().is_none_or(|f| {
                            range_contains(&f.range_lo, &f.range_hi, rec.target_address.as_bytes())
                        })
                    {
                        list.push(rec);
                    }
                }
            }
            Ok(DurableQueryReply::Schedules(list))
        }
        DurableQuery::DurableDiagnostics => Ok(DurableQueryReply::Diagnostics(
            collect_diagnostics_rtx(rtx)?,
        )),
        DurableQuery::ExportDurableSnapshot => Ok(DurableQueryReply::DurableSnapshot(Box::new(
            export_durable_snapshot_rtx(rtx)?,
        ))),
        DurableQuery::KvGet {
            key,
            now_ms,
            max_backward_skew_ms,
        } => {
            let effective_now = read_kv_logical_ms_rtx(rtx, now_ms, max_backward_skew_ms)?;
            let tbl = rtx.open_table(KV_DATA_TABLE).map_err(db_err)?;
            let found = match tbl.get(key.as_str()).map_err(db_err)? {
                Some(raw) => {
                    let entry: StoredKvEntry =
                        serde_json::from_slice(raw.value()).map_err(db_err)?;
                    if is_kv_entry_live(&entry, effective_now) {
                        Some(WireStoredValue {
                            value: entry.value.unwrap_or_default(),
                            version: entry.version,
                        })
                    } else {
                        None
                    }
                }
                None => None,
            };
            Ok(DurableQueryReply::OptKvValue(found))
        }
        DurableQuery::KvScanPrefix {
            prefix,
            after_key,
            limit,
            now_ms,
            max_backward_skew_ms,
        } => run_kv_scan_prefix_rtx(
            rtx,
            &prefix,
            after_key.as_deref(),
            limit,
            now_ms,
            max_backward_skew_ms,
        ),
        DurableQuery::ListDirtyKeys { after_key, limit } => {
            let fence = load_shard_fence_rtx(rtx)?;
            if let Some(ref f) = fence
                && !f.active
            {
                return Ok(DurableQueryReply::DirtyKeys(Vec::new()));
            }
            let tbl = rtx.open_table(DIRTY_KEYS_TABLE).map_err(db_err)?;
            let cap = limit.max(1);
            let mut out = Vec::with_capacity(cap.min(256));
            let iter = match after_key.as_deref() {
                Some(cursor) => tbl.range(cursor..).map_err(db_err)?,
                None => tbl.range(""..).map_err(db_err)?,
            };
            for row in iter {
                if out.len() >= cap {
                    break;
                }
                let (k, v) = row.map_err(db_err)?;
                let key = k.value();
                if after_key.as_deref() == Some(key) {
                    continue;
                }
                if let Some(ref f) = fence
                    && !range_contains(&f.range_lo, &f.range_hi, key.as_bytes())
                {
                    continue;
                }
                out.push((key.to_owned(), v.value()));
            }
            Ok(DurableQueryReply::DirtyKeys(out))
        }
        DurableQuery::FastPeekIdempotentEffect { address, now_ms } => {
            let tbl = rtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
            for row in tbl
                .range((address.as_str(), 0_u64, 0_u64)..=(address.as_str(), u64::MAX, u64::MAX))
                .map_err(db_err)?
            {
                let (_, v) = row.map_err(db_err)?;
                let rec: OutboxRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
                if matches!(rec.status, EffectStatus::Delivered | EffectStatus::Failed) {
                    continue;
                }
                if rec.status == EffectStatus::Unknown {
                    return Err(WireDurableError::BlockedByUnknown(rec.id));
                }
                if rec.idempotent && now_ms >= rec.next_retry_ms {
                    return Ok(DurableQueryReply::OptOutbox(Some(rec)));
                }
                return Ok(DurableQueryReply::OptOutbox(None));
            }
            Ok(DurableQueryReply::OptOutbox(None))
        }
        DurableQuery::Fenced {
            expected_epoch,
            routing_key,
            inner,
        } => {
            if let Some(fence) = load_shard_fence_rtx(rtx)? {
                validate_shard_fence(&fence, expected_epoch, &routing_key)?;
            }
            run_query_inner(rtx, *inner)
        }
        DurableQuery::Metadata(meta_query) => {
            let tbl = rtx.open_table(METADATA_TABLE).map_err(db_err)?;
            let state = match tbl.get(META_STATE_KEY).map_err(db_err)? {
                Some(raw) => {
                    serde_json::from_slice::<MetadataState>(raw.value()).map_err(db_err)?
                }
                None => MetadataState::default(),
            };
            Ok(DurableQueryReply::Metadata(run_metadata_query(
                &state, meta_query,
            )))
        }
        DurableQuery::GetShardFence => {
            Ok(DurableQueryReply::OptShardFence(load_shard_fence_rtx(rtx)?))
        }
    }
}

fn load_checkpoints_rtx(
    rtx: &ReadTransaction,
    stream_id: &str,
) -> Result<Vec<VerifiedCheckpoint>, WireDurableError> {
    let tbl = rtx.open_table(CHECKPOINTS_TABLE).map_err(db_err)?;
    let mut out = Vec::new();
    for row in tbl
        .range((stream_id, 0_u64)..=(stream_id, u64::MAX))
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        out.push(serde_json::from_slice::<VerifiedCheckpoint>(v.value()).map_err(db_err)?);
    }
    Ok(out)
}

fn load_stream_range_rtx(
    rtx: &ReadTransaction,
    stream_id: &str,
) -> Result<(u64, u64, Vec<StreamEvent>), WireDurableError> {
    let smeta = rtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
    let Some(raw) = smeta.get(stream_id).map_err(db_err)? else {
        return Ok((0, 0, Vec::new()));
    };
    let meta: StoredStreamMeta = serde_json::from_slice(raw.value()).map_err(db_err)?;
    let sev = rtx.open_table(STREAMS_EVENTS_TABLE).map_err(db_err)?;
    let mut events = Vec::new();
    for row in sev
        .range((stream_id, 0_u64)..=(stream_id, u64::MAX))
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        events.push(serde_json::from_slice::<StreamEvent>(v.value()).map_err(db_err)?);
    }
    Ok((meta.earliest_pos, meta.latest_pos, events))
}

fn verified_gap_checkpoint_rtx(
    rtx: &ReadTransaction,
    meta: &StoredStreamMeta,
    stream_id: &str,
) -> Result<Option<StreamCheckpoint>, WireDurableError> {
    let cps = load_checkpoints_rtx(rtx, stream_id)?;
    if let Some(active) = cps
        .into_iter()
        .filter(|cp| cp.state == CheckpointState::Active)
        .max_by_key(|cp| cp.generation)
    {
        if !active.verify_integrity() {
            return Err(WireDurableError::Corruption(format!(
                "active checkpoint generation {} for stream {stream_id:?} failed CRC32",
                active.generation
            )));
        }
        return Ok(Some(active.to_stream_checkpoint()));
    }
    Ok(meta.checkpoint.clone())
}

fn collect_diagnostics_rtx(rtx: &ReadTransaction) -> Result<DurableDiagnostics, WireDurableError> {
    let actors_count = rtx
        .open_table(ACTORS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
        .count();
    let unpruned_receipts = rtx
        .open_table(RECEIPTS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
        .count();
    let active_schedules = rtx
        .open_table(TIMERS_INDEX_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
        .count();

    let mut diag = DurableDiagnostics {
        actors_count,
        unpruned_receipts,
        active_schedules,
        ..DurableDiagnostics::default()
    };

    collect_inbox_diagnostics(rtx, &mut diag)?;
    collect_outbox_diagnostics(rtx, &mut diag)?;
    collect_subscription_diagnostics(rtx, &mut diag)?;

    Ok(diag)
}

#[expect(
    clippy::too_many_lines,
    reason = "reads all 10 durable redb tables inside one MVCC ReadTransaction snapshot"
)]
fn export_durable_snapshot_rtx(
    rtx: &ReadTransaction,
) -> Result<DurableHostSnapshot, WireDurableError> {
    let fence = load_shard_fence_rtx(rtx)?;
    if let Some(ref f) = fence
        && !f.active
    {
        return Ok(DurableHostSnapshot {
            format_version: DURABLE_SNAPSHOT_FORMAT_VERSION,
            source_backend: String::from("cluster"),
            actors: Vec::new(),
            inbox: Vec::new(),
            receipts: Vec::new(),
            outbox: Vec::new(),
            domain_ops: BTreeMap::new(),
            streams: Vec::new(),
            subscriptions: Vec::new(),
            source_offsets: BTreeMap::new(),
            schedules: Vec::new(),
            crc32: 0,
        }
        .seal());
    }
    let owns_key = |key: &str| {
        fence
            .as_ref()
            .is_none_or(|f| range_contains(&f.range_lo, &f.range_hi, key.as_bytes()))
    };

    let mut actors = Vec::new();
    for row in rtx
        .open_table(ACTORS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let actor: DurableActor = serde_json::from_slice(v.value()).map_err(db_err)?;
        if owns_key(&actor.address) {
            actors.push(actor);
        }
    }

    let mut inbox = Vec::new();
    for row in rtx
        .open_table(INBOX_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let entry: InboxEntry = serde_json::from_slice(v.value()).map_err(db_err)?;
        if owns_key(&entry.address) {
            inbox.push(entry);
        }
    }

    let mut receipts = Vec::new();
    for row in rtx
        .open_table(RECEIPTS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let stored: StoredReceipt = serde_json::from_slice(v.value()).map_err(db_err)?;
        if owns_key(&stored.record.address) {
            let status: AckStatus = stored.record.status.into();
            receipts.push(DurableReceiptSnapshot {
                receipt_key: stored.record.receipt_key,
                address: stored.record.address,
                payload: stored.payload,
                seq: stored.record.seq,
                status: status.into(),
                cached_outcome: stored.record.cached_outcome,
                source_stream: stored.source_stream,
                source_id: stored.record.source_id,
                expires_at_ms: stored.expires_at_ms,
            });
        }
    }

    let mut outbox = Vec::new();
    for row in rtx
        .open_table(OUTBOX_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let rec: OutboxRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
        if owns_key(&rec.id.address) {
            outbox.push(rec);
        }
    }

    let mut domain_ops = BTreeMap::new();
    for row in rtx
        .open_table(DOMAIN_OPS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (k, v) = row.map_err(db_err)?;
        domain_ops.insert(k.value().to_owned(), v.value().to_vec());
    }

    let mut streams_map: BTreeMap<String, DurableStreamSnapshot> = BTreeMap::new();
    for row in rtx
        .open_table(STREAMS_META_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (k, v) = row.map_err(db_err)?;
        let stream_id = k.value().to_owned();
        if !owns_key(&stream_routing_key(&stream_id)) {
            continue;
        }
        let meta: StoredStreamMeta = serde_json::from_slice(v.value()).map_err(db_err)?;
        streams_map.insert(
            stream_id.clone(),
            DurableStreamSnapshot {
                stream_id,
                earliest_pos: meta.earliest_pos,
                latest_pos: meta.latest_pos,
                events: Vec::new(),
                checkpoint: meta.checkpoint,
                checkpoints: Vec::new(),
            },
        );
    }
    for row in rtx
        .open_table(STREAMS_EVENTS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let ev: StreamEvent = serde_json::from_slice(v.value()).map_err(db_err)?;
        if !owns_key(&stream_routing_key(&ev.stream_id)) {
            continue;
        }
        streams_map
            .entry(ev.stream_id.clone())
            .or_insert_with(|| DurableStreamSnapshot {
                stream_id: ev.stream_id.clone(),
                earliest_pos: ev.position,
                latest_pos: ev.position,
                events: Vec::new(),
                checkpoint: None,
                checkpoints: Vec::new(),
            })
            .events
            .push(ev);
    }
    for row in rtx
        .open_table(CHECKPOINTS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let cp: VerifiedCheckpoint = serde_json::from_slice(v.value()).map_err(db_err)?;
        if !owns_key(&stream_routing_key(&cp.stream_id)) {
            continue;
        }
        streams_map
            .entry(cp.stream_id.clone())
            .or_insert_with(|| DurableStreamSnapshot {
                stream_id: cp.stream_id.clone(),
                earliest_pos: 0,
                latest_pos: cp.position,
                events: Vec::new(),
                checkpoint: None,
                checkpoints: Vec::new(),
            })
            .checkpoints
            .push(cp);
    }

    let mut subscriptions = Vec::new();
    for row in rtx
        .open_table(SUBSCRIPTIONS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (k, v) = row.map_err(db_err)?;
        let (sub_id, stream_id) = k.value();
        if !owns_key(&stream_routing_key(stream_id)) {
            continue;
        }
        let stored: StoredSubscription = serde_json::from_slice(v.value()).map_err(db_err)?;
        subscriptions.push(DurableSubscriptionSnapshot {
            subscription_id: sub_id.to_owned(),
            stream_id: stream_id.to_owned(),
            acked_pos: stored.acked_pos,
            max_in_flight: stored.max_in_flight,
        });
    }

    let mut source_offsets = BTreeMap::new();
    for row in rtx
        .open_table(SOURCE_OFFSETS_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (k, v) = row.map_err(db_err)?;
        source_offsets.insert(k.value().to_owned(), v.value());
    }

    let mut schedules = Vec::new();
    for row in rtx
        .open_table(SCHEDULES_TABLE)
        .map_err(db_err)?
        .iter()
        .map_err(db_err)?
    {
        let (_, v) = row.map_err(db_err)?;
        let sched: ScheduleRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
        if owns_key(&sched.target_address) {
            schedules.push(sched);
        }
    }

    Ok(DurableHostSnapshot {
        format_version: DURABLE_SNAPSHOT_FORMAT_VERSION,
        source_backend: String::from("cluster"),
        actors,
        inbox,
        receipts,
        outbox,
        domain_ops,
        streams: streams_map.into_values().collect(),
        subscriptions,
        source_offsets,
        schedules,
        crc32: 0,
    }
    .seal())
}

fn collect_inbox_diagnostics(
    rtx: &ReadTransaction,
    diag: &mut DurableDiagnostics,
) -> Result<(), WireDurableError> {
    let inbox = rtx.open_table(INBOX_TABLE).map_err(db_err)?;
    let mut per_addr: BTreeMap<String, (usize, Option<InboxEntry>)> = BTreeMap::new();
    for row in inbox.iter().map_err(db_err)? {
        let (k, v) = row.map_err(db_err)?;
        let addr = k.value().0.to_owned();
        diag.pending_inbox_total = diag.pending_inbox_total.saturating_add(1);
        let slot = per_addr.entry(addr).or_insert((0, None));
        slot.0 += 1;
        if slot.1.is_none() {
            let head: InboxEntry = serde_json::from_slice(v.value()).map_err(db_err)?;
            slot.1 = Some(head);
        }
    }
    for (address, (pending_count, head_opt)) in per_addr {
        if let Some(head) = head_opt
            && head.exhausted
        {
            diag.exhausted_inboxes.push(ExhaustedInboxInfo {
                address,
                seq: head.seq,
                receipt_key: head.receipt_key,
                attempts: head.attempts,
                last_error: head.last_error,
                pending_count,
            });
        }
    }
    Ok(())
}

fn collect_outbox_diagnostics(
    rtx: &ReadTransaction,
    diag: &mut DurableDiagnostics,
) -> Result<(), WireDurableError> {
    let outbox = rtx.open_table(OUTBOX_TABLE).map_err(db_err)?;
    let mut by_addr: BTreeMap<String, Vec<OutboxRecord>> = BTreeMap::new();
    for row in outbox.iter().map_err(db_err)? {
        let (k, v) = row.map_err(db_err)?;
        let rec: OutboxRecord = serde_json::from_slice(v.value()).map_err(db_err)?;
        by_addr.entry(k.value().0.to_owned()).or_default().push(rec);
    }
    for records in by_addr.values() {
        for (idx, rec) in records.iter().enumerate() {
            match rec.status {
                EffectStatus::Pending | EffectStatus::Claimed => {
                    diag.pending_outbox_total = diag.pending_outbox_total.saturating_add(1);
                }
                EffectStatus::Failed => {
                    diag.failed_outbox_total = diag.failed_outbox_total.saturating_add(1);
                }
                EffectStatus::Unknown => {
                    let blocked_count = records[idx + 1..]
                        .iter()
                        .filter(|later| {
                            matches!(
                                later.status,
                                EffectStatus::Pending
                                    | EffectStatus::Claimed
                                    | EffectStatus::Unknown
                            )
                        })
                        .count();
                    diag.unknown_effects.push(UnknownEffectInfo {
                        id: rec.id.clone(),
                        target: rec.target.clone(),
                        attempts: rec.attempts,
                        last_error: rec.last_error.clone(),
                        blocked_count,
                    });
                }
                EffectStatus::Delivered => {}
            }
        }
    }
    Ok(())
}

fn collect_subscription_diagnostics(
    rtx: &ReadTransaction,
    diag: &mut DurableDiagnostics,
) -> Result<(), WireDurableError> {
    let subs = rtx.open_table(SUBSCRIPTIONS_TABLE).map_err(db_err)?;
    let smeta = rtx.open_table(STREAMS_META_TABLE).map_err(db_err)?;
    for row in subs.iter().map_err(db_err)? {
        let (k, v) = row.map_err(db_err)?;
        let (sub_id, stream_id) = k.value();
        let sub: StoredSubscription = serde_json::from_slice(v.value()).map_err(db_err)?;
        let (earliest_pos, latest_pos) = match smeta.get(stream_id).map_err(db_err)? {
            Some(raw) => {
                let m: StoredStreamMeta = serde_json::from_slice(raw.value()).map_err(db_err)?;
                (m.earliest_pos, m.latest_pos)
            }
            None => (0, 0),
        };
        diag.subscriptions.push(SubscriptionLagInfo {
            subscription_id: sub_id.to_owned(),
            stream_id: stream_id.to_owned(),
            acked_pos: sub.acked_pos,
            earliest_pos,
            latest_pos,
            lag: latest_pos.saturating_sub(sub.acked_pos),
            gap_detected: earliest_pos > sub.acked_pos.saturating_add(1),
        });
    }
    Ok(())
}

const MAX_KV_RAW_ROWS_PER_SCAN_RPC: usize = 4_096;

fn run_kv_scan_prefix_rtx(
    rtx: &ReadTransaction,
    prefix: &str,
    after_key: Option<&str>,
    limit: usize,
    now_ms: u64,
    max_backward_skew_ms: Option<u64>,
) -> Result<DurableQueryReply, WireDurableError> {
    let fence = load_shard_fence_rtx(rtx)?;
    if let Some(ref f) = fence
        && !f.active
    {
        return Ok(DurableQueryReply::KvScanPage {
            entries: Vec::new(),
            has_more: false,
            last_scanned_key: None,
        });
    }
    let effective_now = read_kv_logical_ms_rtx(rtx, now_ms, max_backward_skew_ms)?;
    let tbl = rtx.open_table(KV_DATA_TABLE).map_err(db_err)?;
    let cap = limit.max(1);
    let start_key = match after_key {
        Some(cursor) if cursor > prefix => cursor,
        _ => prefix,
    };

    let mut entries = Vec::with_capacity(cap.min(256));
    let mut has_more = false;
    let mut last_scanned_key: Option<String> = None;
    let mut raw_visited = 0_usize;

    for row in tbl.range(start_key..).map_err(db_err)? {
        let (k, v) = row.map_err(db_err)?;
        let key = k.value();
        if !key.starts_with(prefix) {
            break;
        }
        if after_key == Some(key) {
            continue;
        }
        if let Some(ref f) = fence
            && !range_contains(&f.range_lo, &f.range_hi, key.as_bytes())
        {
            continue;
        }
        raw_visited = raw_visited.saturating_add(1);
        let entry: StoredKvEntry = serde_json::from_slice(v.value()).map_err(db_err)?;
        if is_kv_entry_live(&entry, effective_now) {
            if entries.len() >= cap {
                has_more = true;
                break;
            }
            entries.push((key.to_owned(), entry.value.unwrap_or_default()));
            last_scanned_key = Some(key.to_owned());
        } else {
            last_scanned_key = Some(key.to_owned());
        }
        if raw_visited >= MAX_KV_RAW_ROWS_PER_SCAN_RPC && entries.len() < cap {
            has_more = true;
            break;
        }
    }

    Ok(DurableQueryReply::KvScanPage {
        entries,
        has_more,
        last_scanned_key,
    })
}
