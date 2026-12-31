//! Redis / Valkey implementation of [`relega_storage::DurableHost`].
//!
//! Provides full parity with `SqliteDurableHost` and `PostgresDurableHost` across:
//! - Two-transaction durable turns (`Tx1` atomic admission and deduplication receipt;
//!   `Tx2` owner-epoch-fenced snapshot, stream revision guard, domain operation key,
//!   fact stream append, schedule mutations, and outbox recording).
//! - Pre-send outbox claiming, `EffectStatus::Unknown` blocking for non-idempotent
//!   sends, retry/fail transitions, and operator reconciliation.
//! - Resumable stream subscriptions with bounded in-flight delivery, contiguous
//!   prefix acknowledgments, and explicit compaction gap detection.
//! - Three-phase CRC32-verified checkpoint staging, promotion, and policy-guarded
//!   batched compaction with atomic [`ReplaySnapshot`] reads.
//! - Atomic durable schedules (`claim_due_s4` and `admit_due_msg5` with per-address
//!   `InboxFull` isolation and unknown-handler preservation).
//! - Unified [`DurableDiagnostics`] reporting.
//!
//! Every multi-step state transition runs as an atomic Lua 5.1 script with statically
//! declared `KEYS[...]` and 20-digit zero-padded decimal `u64` / sign-flipped `i64`
//! encodings, avoiding Lua 5.1's 53-bit float precision ceiling and `cjson` pitfalls.
//! For Redis Cluster deployments, configure [`RedisConfig::with_key_prefix`] with a
//! shared hash tag (for example `"{relega}:"`) so all durable keys map to one slot.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use redis::{Script, Value as RedisValue, cmd};
use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy, GapReport};
use relega_storage::{
    AdmitDueReport, AdmitOutcome, AdmitRequest, BackendErrorKind, CheckpointState, Clock,
    CompactionReport, DueOccurrence, DurableActor, DurableDiagnostics, DurableEffectId,
    DurableError, DurableHost, DurableReceipt, EffectStatus, ExhaustedInboxInfo, InboxEntry,
    LatePolicy, MissedRunPolicy, OutboxRecord, ReconcileAction, Recurrence, ReplaySnapshot,
    RetentionPolicy, SCHEDULE_INBOX_CODEC, ScheduleOp, ScheduleRecord, ScheduleSpec,
    ScheduledCommandEnvelope, StorageError, StreamCheckpoint, StreamEvent, StreamRevisionGuard,
    SubscriberRetentionMode, SubscriptionLagInfo, SubscriptionPoll, SystemClock, TurnCommit,
    TurnCommitKind, TurnFailure, UnknownEffectInfo, VerifiedCheckpoint, compute_advance_plan,
    validate_checkpoint_promotion, validate_stream_guard_facts,
};
use serde::{Deserialize, Serialize};

use crate::kv::{RedisConfig, RedisKvStore};

const ZERO20: &str = "00000000000000000000";
const DEFAULT_SUB_INFLIGHT_LEASE: Duration = Duration::from_secs(300);
const RECEIPT_PRUNE_BATCH: usize = 512;

const LUA_CLAIM_OWNER: &str = r"
local ZERO20 = '00000000000000000000'
local actors_zset = KEYS[1]
local actor_hash = KEYS[2]
local address = ARGV[1]
local owner_id = ARGV[2]
local epoch20 = ARGV[3]

if redis.call('EXISTS', actor_hash) == 1 then
  local cur_ep = redis.call('HGET', actor_hash, 'owner_epoch') or ZERO20
  if epoch20 <= cur_ep then
    return {0}
  end
  redis.call('HSET', actor_hash, 'owner_id', owner_id, 'owner_epoch', epoch20)
  redis.call('ZADD', actors_zset, 0, address)
  local sv = redis.call('HGET', actor_hash, 'schema_version') or '0'
  local rev = redis.call('HGET', actor_hash, 'revision') or ZERO20
  local snap = redis.call('HGET', actor_hash, 'snapshot') or ''
  local comp = redis.call('HGET', actor_hash, 'completed_seq') or ZERO20
  return {1, sv, rev, snap, comp}
end

redis.call('HSET', actor_hash,
  'schema_version', '0',
  'revision', ZERO20,
  'owner_id', owner_id,
  'owner_epoch', epoch20,
  'snapshot', '',
  'completed_seq', ZERO20
)
redis.call('ZADD', actors_zset, 0, address)
return {1, '0', ZERO20, '', ZERO20}
";

const LUA_ADMIT: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end
local function u64_max(a, b)
  a = norm20(a)
  b = norm20(b)
  if a >= b then return a else return b end
end

local actor_hash = KEYS[1]
local inbox_order = KEYS[2]
local inbox_rcpt = KEYS[3]
local inbox_codec = KEYS[4]
local inbox_payload = KEYS[5]
local inbox_addrs = KEYS[6]
local rcpt_addr = KEYS[7]
local rcpt_seq = KEYS[8]
local rcpt_payload = KEYS[9]
local rcpt_status = KEYS[10]
local rcpt_outcome = KEYS[11]
local rcpt_src_stream = KEYS[12]
local rcpt_src_id = KEYS[13]
local rcpt_src_id_ord = KEYS[14]

local address = ARGV[1]
local receipt_key = ARGV[2]
local codec = ARGV[3]
local payload = ARGV[4]
local cap = tonumber(ARGV[5]) or 1
if cap < 1 then cap = 1 end
local has_src_stream = ARGV[6]
local src_stream = ARGV[7]
local has_src_id = ARGV[8]
local src_id = ARGV[9]
local src_id_ord = ARGV[10]

if redis.call('HEXISTS', rcpt_status, receipt_key) == 1 then
  local ex_addr = redis.call('HGET', rcpt_addr, receipt_key) or ''
  local ex_payload = redis.call('HGET', rcpt_payload, receipt_key) or ''
  if ex_addr ~= address or ex_payload ~= payload then
    return {'CONFLICT'}
  end
  local ex_seq = redis.call('HGET', rcpt_seq, receipt_key) or ZERO20
  local ex_st = redis.call('HGET', rcpt_status, receipt_key) or 'accepted'
  local has_out = redis.call('HEXISTS', rcpt_outcome, receipt_key)
  local out_bytes = ''
  if has_out == 1 then
    out_bytes = redis.call('HGET', rcpt_outcome, receipt_key) or ''
  end
  return {'DUP', ex_seq, ex_st, tostring(has_out), out_bytes}
end

local queued = redis.call('ZCARD', inbox_order)
if queued >= cap then
  return {'FULL'}
end

local completed = norm20(redis.call('HGET', actor_hash, 'completed_seq'))
local tail = redis.call('ZRANGE', inbox_order, -1, -1)
local max_q = ZERO20
if #tail > 0 then
  max_q = norm20(tail[1])
end
local seq = u64_inc(u64_max(completed, max_q))

redis.call('ZADD', inbox_order, 0, seq)
redis.call('HSET', inbox_rcpt, seq, receipt_key)
redis.call('HSET', inbox_codec, seq, codec)
redis.call('HSET', inbox_payload, seq, payload)
redis.call('SADD', inbox_addrs, address)

redis.call('HSET', rcpt_addr, receipt_key, address)
redis.call('HSET', rcpt_seq, receipt_key, seq)
redis.call('HSET', rcpt_payload, receipt_key, payload)
redis.call('HSET', rcpt_status, receipt_key, 'accepted')
if has_src_stream == '1' then
  redis.call('HSET', rcpt_src_stream, receipt_key, src_stream)
end
if has_src_id == '1' then
  redis.call('HSET', rcpt_src_id, receipt_key, src_id)
  redis.call('HSET', rcpt_src_id_ord, receipt_key, src_id_ord)
end
return {'OK', seq}
";

const LUA_PEEK_HEAD: &str = r"
local inbox_order = KEYS[1]
local inbox_rcpt = KEYS[2]
local inbox_codec = KEYS[3]
local inbox_payload = KEYS[4]
local inbox_retry = KEYS[5]

local head = redis.call('ZRANGE', inbox_order, 0, 0)
if #head == 0 then
  return {}
end
local seq = head[1]
local rcpt = redis.call('HGET', inbox_rcpt, seq) or ''
local codec = redis.call('HGET', inbox_codec, seq) or ''
local payload = redis.call('HGET', inbox_payload, seq) or ''
local att = redis.call('HGET', inbox_retry, seq .. ':att') or '0'
local nrm = redis.call('HGET', inbox_retry, seq .. ':nrm') or '00000000000000000000'
local exh = redis.call('HGET', inbox_retry, seq .. ':exh') or '0'
local has_err = redis.call('HEXISTS', inbox_retry, seq .. ':err')
local err = ''
if has_err == 1 then
  err = redis.call('HGET', inbox_retry, seq .. ':err') or ''
end
return {seq, rcpt, codec, payload, att, nrm, exh, tostring(has_err), err}
";

const LUA_COMPLETE_TURN: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end

-- Fixed keys 1..30:
local actor_hash = KEYS[1]
local inbox_order = KEYS[2]
local inbox_rcpt = KEYS[3]
local inbox_codec = KEYS[4]
local inbox_payload = KEYS[5]
local inbox_retry = KEYS[6]
local inbox_addrs = KEYS[7]
local rcpt_status = KEYS[8]
local rcpt_outcome = KEYS[9]
local rcpt_exp = KEYS[10]
local domain_ops = KEYS[11]
local streams_earliest = KEYS[12]
local streams_latest = KEYS[13]
local outbox_order = KEYS[14]
local outbox_active = KEYS[15]
local outbox_static = KEYS[16]
local outbox_idem = KEYS[17]
local outbox_status = KEYS[18]
local outbox_epoch = KEYS[19]
local outbox_att = KEYS[20]
local outbox_nrm = KEYS[21]
local outbox_addrs = KEYS[22]
local sched_data = KEYS[23]
local sched_active = KEYS[24]
local sched_gen = KEYS[25]
local sched_occ = KEYS[26]
local sched_nrm = KEYS[27]
local sched_unk = KEYS[28]
local rcpt_exp_z = KEYS[29]
-- KEYS[30..] hold pairs (stream_pos_i, stream_ev_i) for unique target streams.

local address = ARGV[1]
local expected_seq = ARGV[2]
local expected_rev = ARGV[3]
local owner_id = ARGV[4]
local owner_epoch = ARGV[5]
local has_stream_guard = ARGV[6]
local guard_sid = ARGV[7]
local guard_exp_rev = ARGV[8]
local kind = ARGV[9] -- 'commit' or 'reject'
local schema_ver = ARGV[10]
local next_snapshot = ARGV[11]
local has_outcome = ARGV[12]
local outcome_bytes = ARGV[13]
local has_op_key = ARGV[14]
local op_key = ARGV[15]
local op_val = ARGV[16]
local has_expires = ARGV[17]
local expires20 = ARGV[18]
local num_facts = tonumber(ARGV[19]) or 0
local num_effects = tonumber(ARGV[20]) or 0
local num_sched_ops = tonumber(ARGV[21]) or 0

-- 1. Verify actor owner & epoch
if redis.call('EXISTS', actor_hash) == 0 then
  return {'ERR_STALE'}
end
local cur_owner = redis.call('HGET', actor_hash, 'owner_id') or ''
local cur_epoch = norm20(redis.call('HGET', actor_hash, 'owner_epoch'))
if cur_owner ~= owner_id or cur_epoch ~= owner_epoch then
  return {'ERR_STALE'}
end

-- 2. Verify revision
local cur_rev = norm20(redis.call('HGET', actor_hash, 'revision'))
if cur_rev ~= expected_rev then
  return {'ERR_SEQ'}
end

-- 3. Verify inbox head
local head = redis.call('ZRANGE', inbox_order, 0, 0)
if #head == 0 or head[1] ~= expected_seq then
  return {'ERR_SEQ'}
end

-- 4. Verify optional stream revision guard
if has_stream_guard == '1' then
  local actual_rev = norm20(redis.call('HGET', streams_latest, guard_sid))
  if actual_rev ~= guard_exp_rev then
    return {'ERR_STREAM_REV', actual_rev}
  end
end

-- 5. Verify optional domain operation key uniqueness
if kind == 'commit' and has_op_key == '1' then
  if redis.call('HEXISTS', domain_ops, op_key) == 1 then
    return {'ERR_DUP_OP'}
  end
end

-- All preconditions passed; apply mutations atomically.
local receipt_key = redis.call('HGET', inbox_rcpt, expected_seq)
local idx = 22

local status_str = 'rejected'
if kind == 'commit' then
  status_str = 'committed'
  if has_op_key == '1' then
    redis.call('HSET', domain_ops, op_key, op_val)
  end
  local next_rev = u64_inc(cur_rev)
  redis.call('HSET', actor_hash,
    'schema_version', schema_ver,
    'revision', next_rev,
    'snapshot', next_snapshot,
    'completed_seq', expected_seq
  )

  for _ = 1, num_facts do
    local stream_slot = tonumber(ARGV[idx])
    local sid = ARGV[idx + 1]
    local static_json = ARGV[idx + 2]
    idx = idx + 3
    local pos_key = KEYS[29 + (stream_slot - 1) * 2 + 1]
    local ev_key = KEYS[29 + (stream_slot - 1) * 2 + 2]
    local latest = norm20(redis.call('HGET', streams_latest, sid))
    local pos = u64_inc(latest)
    local earliest = redis.call('HGET', streams_earliest, sid)
    if not earliest or #earliest ~= 20 or earliest == ZERO20 then
      redis.call('HSET', streams_earliest, sid, pos)
    end
    redis.call('HSET', streams_latest, sid, pos)
    redis.call('ZADD', pos_key, 0, pos)
    redis.call('HSET', ev_key, pos, static_json)
  end

  if num_effects > 0 then
    redis.call('SADD', outbox_addrs, address)
  end
  for _ = 1, num_effects do
    local member = ARGV[idx]
    local static_json = ARGV[idx + 1]
    local idem = ARGV[idx + 2]
    idx = idx + 3
    redis.call('ZADD', outbox_order, 0, member)
    redis.call('ZADD', outbox_active, 0, member)
    redis.call('HSET', outbox_static, member, static_json)
    redis.call('HSET', outbox_idem, member, idem)
    redis.call('HSET', outbox_status, member, 'pending')
    redis.call('HSET', outbox_epoch, member, ZERO20)
    redis.call('HSET', outbox_att, member, '0')
    redis.call('HSET', outbox_nrm, member, ZERO20)
  end
else
  redis.call('HSET', actor_hash, 'completed_seq', expected_seq)
end

for _ = 1, num_sched_ops do
  local op = ARGV[idx]
  if op == 'upsert' then
    local sched_id = ARGV[idx + 1]
    local due_at20 = ARGV[idx + 2]
    local static_json = ARGV[idx + 3]
    idx = idx + 4
    local cur_g = norm20(redis.call('HGET', sched_gen, sched_id))
    local next_g = u64_inc(cur_g)
    redis.call('HSET', sched_gen, sched_id, next_g)
    redis.call('HSET', sched_occ, sched_id, ZERO20)
    redis.call('HSET', sched_nrm, sched_id, due_at20)
    redis.call('HSET', sched_unk, sched_id, '0')
    redis.call('HSET', sched_data, sched_id, static_json)
    redis.call('SADD', sched_active, sched_id)
  else
    local sched_id = ARGV[idx + 1]
    idx = idx + 2
    redis.call('SREM', sched_active, sched_id)
  end
end

redis.call('ZREM', inbox_order, expected_seq)
redis.call('HDEL', inbox_rcpt, expected_seq)
redis.call('HDEL', inbox_codec, expected_seq)
redis.call('HDEL', inbox_payload, expected_seq)
redis.call('HDEL', inbox_retry,
  expected_seq .. ':att',
  expected_seq .. ':nrm',
  expected_seq .. ':exh',
  expected_seq .. ':err'
)
if redis.call('ZCARD', inbox_order) == 0 then
  redis.call('SREM', inbox_addrs, address)
end

if receipt_key and redis.call('HEXISTS', rcpt_status, receipt_key) == 1 then
  redis.call('HSET', rcpt_status, receipt_key, status_str)
  if has_outcome == '1' then
    redis.call('HSET', rcpt_outcome, receipt_key, outcome_bytes)
  else
    redis.call('HDEL', rcpt_outcome, receipt_key)
  end
  local old_exp = redis.call('HGET', rcpt_exp, receipt_key)
  if old_exp and #old_exp == 20 then
    redis.call('ZREM', rcpt_exp_z, old_exp .. ':' .. receipt_key)
  end
  if has_expires == '1' then
    redis.call('HSET', rcpt_exp, receipt_key, expires20)
    redis.call('ZADD', rcpt_exp_z, 0, expires20 .. ':' .. receipt_key)
  else
    redis.call('HDEL', rcpt_exp, receipt_key)
  end
end

return {'OK'}
";

const LUA_RECORD_TURN_FAILURE: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local actor_hash = KEYS[1]
local inbox_order = KEYS[2]
local inbox_rcpt = KEYS[3]
local inbox_codec = KEYS[4]
local inbox_payload = KEYS[5]
local inbox_retry = KEYS[6]

local expected_seq = ARGV[1]
local owner_id = ARGV[2]
local owner_epoch = ARGV[3]
local safe_cause = ARGV[4]
local next_retry20 = ARGV[5]
local max_attempts = tonumber(ARGV[6]) or 1
if max_attempts < 1 then max_attempts = 1 end

if redis.call('EXISTS', actor_hash) == 0 then
  return {'ERR_STALE'}
end
local cur_owner = redis.call('HGET', actor_hash, 'owner_id') or ''
local cur_epoch = norm20(redis.call('HGET', actor_hash, 'owner_epoch'))
if cur_owner ~= owner_id or cur_epoch ~= owner_epoch then
  return {'ERR_STALE'}
end

local head = redis.call('ZRANGE', inbox_order, 0, 0)
if #head == 0 or head[1] ~= expected_seq then
  return {'ERR_SEQ'}
end

local att = (tonumber(redis.call('HGET', inbox_retry, expected_seq .. ':att')) or 0) + 1
local exh = '0'
if att >= max_attempts then
  exh = '1'
end
redis.call('HSET', inbox_retry,
  expected_seq .. ':att', tostring(att),
  expected_seq .. ':nrm', next_retry20,
  expected_seq .. ':exh', exh,
  expected_seq .. ':err', safe_cause
)

local rcpt = redis.call('HGET', inbox_rcpt, expected_seq) or ''
local codec = redis.call('HGET', inbox_codec, expected_seq) or ''
local payload = redis.call('HGET', inbox_payload, expected_seq) or ''
return {'OK', expected_seq, rcpt, codec, payload, tostring(att), next_retry20, exh, '1', safe_cause}
";

const LUA_MANUAL_RETRY_HEAD: &str = r"
local ZERO20 = '00000000000000000000'
local inbox_order = KEYS[1]
local inbox_rcpt = KEYS[2]
local inbox_codec = KEYS[3]
local inbox_payload = KEYS[4]
local inbox_retry = KEYS[5]

local head = redis.call('ZRANGE', inbox_order, 0, 0)
if #head == 0 then
  return {'ERR_NOT_FOUND'}
end
local seq = head[1]
redis.call('HSET', inbox_retry,
  seq .. ':att', '0',
  seq .. ':nrm', ZERO20,
  seq .. ':exh', '0'
)
local rcpt = redis.call('HGET', inbox_rcpt, seq) or ''
local codec = redis.call('HGET', inbox_codec, seq) or ''
local payload = redis.call('HGET', inbox_payload, seq) or ''
local has_err = redis.call('HEXISTS', inbox_retry, seq .. ':err')
local err = ''
if has_err == 1 then
  err = redis.call('HGET', inbox_retry, seq .. ':err') or ''
end
return {'OK', seq, rcpt, codec, payload, '0', ZERO20, '0', tostring(has_err), err}
";

const LUA_CLAIM_NEXT_EFFECT: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local actor_hash = KEYS[1]
local outbox_active = KEYS[2]
local outbox_static = KEYS[3]
local outbox_idem = KEYS[4]
local outbox_status = KEYS[5]
local outbox_owner = KEYS[6]
local outbox_epoch = KEYS[7]
local outbox_att = KEYS[8]
local outbox_nrm = KEYS[9]
local outbox_err = KEYS[10]

local owner_id = ARGV[1]
local owner_epoch = ARGV[2]
local now20 = ARGV[3]

if redis.call('EXISTS', actor_hash) == 0 then
  return {'ERR_STALE'}
end
local cur_owner = redis.call('HGET', actor_hash, 'owner_id') or ''
local cur_epoch = norm20(redis.call('HGET', actor_hash, 'owner_epoch'))
if cur_owner ~= owner_id or cur_epoch ~= owner_epoch then
  return {'ERR_STALE'}
end

local head = redis.call('ZRANGE', outbox_active, 0, 0)
if #head == 0 then
  return {'NONE'}
end
local m = head[1]
local st = redis.call('HGET', outbox_status, m) or 'pending'
if st == 'unknown' then
  return {'BLOCKED', m}
end
local idem = redis.call('HGET', outbox_idem, m) or '0'
if st == 'claimed' and idem ~= '1' then
  redis.call('HSET', outbox_status, m, 'unknown')
  redis.call('HSET', outbox_err, m, 'unresolved prior claim on non-idempotent effect')
  return {'BLOCKED', m}
end
local nrm = norm20(redis.call('HGET', outbox_nrm, m))
if now20 < nrm then
  return {'NONE'}
end

local att = (tonumber(redis.call('HGET', outbox_att, m)) or 0) + 1
redis.call('HSET', outbox_status, m, 'claimed')
redis.call('HSET', outbox_owner, m, owner_id)
redis.call('HSET', outbox_epoch, m, owner_epoch)
redis.call('HSET', outbox_att, m, tostring(att))

local static_json = redis.call('HGET', outbox_static, m) or ''
local has_err = redis.call('HEXISTS', outbox_err, m)
local err = ''
if has_err == 1 then
  err = redis.call('HGET', outbox_err, m) or ''
end
return {'CLAIMED', static_json, owner_id, owner_epoch, tostring(att), nrm, tostring(has_err), err}
";

const LUA_MARK_EFFECT_DELIVERED: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local actor_hash = KEYS[1]
local outbox_active = KEYS[2]
local outbox_status = KEYS[3]
local outbox_epoch = KEYS[4]
local outbox_err = KEYS[5]
local outbox_addrs = KEYS[6]
local outbox_failed_cnt = KEYS[7]
local outbox_delivered_addrs = KEYS[8]

local member = ARGV[1]
local owner_id = ARGV[2]
local owner_epoch = ARGV[3]
local address = ARGV[4]

if redis.call('EXISTS', actor_hash) == 0 then
  return 0
end
local cur_owner = redis.call('HGET', actor_hash, 'owner_id') or ''
local cur_epoch = norm20(redis.call('HGET', actor_hash, 'owner_epoch'))
if cur_owner ~= owner_id or cur_epoch ~= owner_epoch then
  return 0
end
local st = redis.call('HGET', outbox_status, member)
local cep = norm20(redis.call('HGET', outbox_epoch, member))
if st ~= 'claimed' or cep ~= owner_epoch then
  return 0
end
redis.call('HSET', outbox_status, member, 'delivered')
redis.call('HDEL', outbox_err, member)
redis.call('ZREM', outbox_active, member)
redis.call('SADD', outbox_delivered_addrs, address)
local failed_n = tonumber(redis.call('HGET', outbox_failed_cnt, address)) or 0
if redis.call('ZCARD', outbox_active) == 0 and failed_n == 0 then
  redis.call('SREM', outbox_addrs, address)
end
return 1
";

const LUA_MARK_EFFECT_UNKNOWN: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local actor_hash = KEYS[1]
local outbox_status = KEYS[2]
local outbox_epoch = KEYS[3]
local outbox_err = KEYS[4]

local member = ARGV[1]
local owner_id = ARGV[2]
local owner_epoch = ARGV[3]
local safe_cause = ARGV[4]

if redis.call('EXISTS', actor_hash) == 0 then
  return 0
end
local cur_owner = redis.call('HGET', actor_hash, 'owner_id') or ''
local cur_epoch = norm20(redis.call('HGET', actor_hash, 'owner_epoch'))
if cur_owner ~= owner_id or cur_epoch ~= owner_epoch then
  return 0
end
if redis.call('HEXISTS', outbox_status, member) == 0 then
  return 0
end
local cep = norm20(redis.call('HGET', outbox_epoch, member))
if cep ~= owner_epoch then
  return 0
end
redis.call('HSET', outbox_status, member, 'unknown')
redis.call('HSET', outbox_err, member, safe_cause)
return 1
";

const LUA_MARK_EFFECT_RETRY_OR_FAIL: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local actor_hash = KEYS[1]
local outbox_active = KEYS[2]
local outbox_status = KEYS[3]
local outbox_epoch = KEYS[4]
local outbox_att = KEYS[5]
local outbox_nrm = KEYS[6]
local outbox_err = KEYS[7]
local outbox_failed_cnt = KEYS[8]

local member = ARGV[1]
local owner_id = ARGV[2]
local owner_epoch = ARGV[3]
local safe_cause = ARGV[4]
local has_retry = ARGV[5]
local retry_at20 = ARGV[6]
local max_attempts = tonumber(ARGV[7]) or 1
local address = ARGV[8]
if max_attempts < 1 then max_attempts = 1 end

if redis.call('EXISTS', actor_hash) == 0 then
  return 'ERR_STALE'
end
local cur_owner = redis.call('HGET', actor_hash, 'owner_id') or ''
local cur_epoch = norm20(redis.call('HGET', actor_hash, 'owner_epoch'))
if cur_owner ~= owner_id or cur_epoch ~= owner_epoch then
  return 'ERR_STALE'
end
if redis.call('HEXISTS', outbox_status, member) == 0 then
  return 'ERR_STALE'
end
local cep = norm20(redis.call('HGET', outbox_epoch, member))
if cep ~= owner_epoch then
  return 'ERR_STALE'
end
redis.call('HSET', outbox_err, member, safe_cause)
local att = tonumber(redis.call('HGET', outbox_att, member)) or 0
if has_retry == '1' and att < max_attempts then
  redis.call('HSET', outbox_status, member, 'pending')
  redis.call('HSET', outbox_nrm, member, retry_at20)
  return 'pending'
end
redis.call('HSET', outbox_status, member, 'failed')
redis.call('HSET', outbox_nrm, member, ZERO20)
redis.call('ZREM', outbox_active, member)
redis.call('HINCRBY', outbox_failed_cnt, address, 1)
return 'failed'
";

const LUA_RECONCILE_UNKNOWN: &str = r"
local ZERO20 = '00000000000000000000'
local outbox_active = KEYS[1]
local outbox_status = KEYS[2]
local outbox_nrm = KEYS[3]
local outbox_addrs = KEYS[4]
local outbox_failed_cnt = KEYS[5]
local outbox_delivered_addrs = KEYS[6]

local member = ARGV[1]
local next_status = ARGV[2] -- 'delivered' | 'pending' | 'failed'
local address = ARGV[3]

local st = redis.call('HGET', outbox_status, member)
if st ~= 'unknown' then
  return 0
end
redis.call('HSET', outbox_status, member, next_status)
redis.call('HSET', outbox_nrm, member, ZERO20)
if next_status ~= 'pending' then
  redis.call('ZREM', outbox_active, member)
end
if next_status == 'failed' then
  redis.call('HINCRBY', outbox_failed_cnt, address, 1)
elseif next_status == 'delivered' then
  redis.call('SADD', outbox_delivered_addrs, address)
  local failed_n = tonumber(redis.call('HGET', outbox_failed_cnt, address)) or 0
  if redis.call('ZCARD', outbox_active) == 0 and failed_n == 0 then
    redis.call('SREM', outbox_addrs, address)
  end
end
return 1
";

const LUA_CONFIRM_SOURCE_OFFSET: &str = r"
local offsets = KEYS[1]
local offsets_ord = KEYS[2]
local stream = ARGV[1]
local raw = ARGV[2]
local ord = ARGV[3]

local cur_ord = redis.call('HGET', offsets_ord, stream)
if not cur_ord or ord > cur_ord then
  redis.call('HSET', offsets, stream, raw)
  redis.call('HSET', offsets_ord, stream, ord)
end
return 1
";

const LUA_PRUNE_RECEIPTS: &str = r"
local ZERO_I64_ORD20 = '09223372036854775808'
local rcpt_addr = KEYS[1]
local rcpt_seq = KEYS[2]
local rcpt_payload = KEYS[3]
local rcpt_status = KEYS[4]
local rcpt_outcome = KEYS[5]
local rcpt_src_stream = KEYS[6]
local rcpt_src_id = KEYS[7]
local rcpt_src_id_ord = KEYS[8]
local rcpt_exp = KEYS[9]
local source_offsets_ord = KEYS[10]
local rcpt_exp_z = KEYS[11]

local now20 = ARGV[1]
local cursor = ARGV[2]
local batch_limit = tonumber(ARGV[3]) or 512
if batch_limit < 1 then batch_limit = 1 end

local max_lex = '[' .. now20 .. ':\255'
local entries = redis.call('ZRANGEBYLEX', rcpt_exp_z, cursor, max_lex, 'LIMIT', 0, batch_limit)
local removed = 0
for i = 1, #entries do
  local entry = entries[i]
  local k = string.sub(entry, 22)
  local st = redis.call('HGET', rcpt_status, k)
  if not st then
    redis.call('ZREM', rcpt_exp_z, entry)
  elseif st ~= 'accepted' then
    local pinned = false
    local s_stream = redis.call('HGET', rcpt_src_stream, k)
    local s_id_ord = redis.call('HGET', rcpt_src_id_ord, k)
    if s_stream and s_id_ord then
      local conf_ord = redis.call('HGET', source_offsets_ord, s_stream) or ZERO_I64_ORD20
      if s_id_ord >= conf_ord then
        pinned = true
      end
    end
    if not pinned then
      redis.call('HDEL', rcpt_addr, k)
      redis.call('HDEL', rcpt_seq, k)
      redis.call('HDEL', rcpt_payload, k)
      redis.call('HDEL', rcpt_status, k)
      redis.call('HDEL', rcpt_outcome, k)
      redis.call('HDEL', rcpt_src_stream, k)
      redis.call('HDEL', rcpt_src_id, k)
      redis.call('HDEL', rcpt_src_id_ord, k)
      redis.call('HDEL', rcpt_exp, k)
      redis.call('ZREM', rcpt_exp_z, entry)
      removed = removed + 1
    end
  end
end
local next_cursor = ''
if #entries == batch_limit then
  next_cursor = '(' .. entries[#entries]
end
return {tostring(removed), next_cursor}
";

const LUA_PRUNE_DELIVERED_OUTBOX_ADDR: &str = r"
local outbox_order = KEYS[1]
local outbox_active = KEYS[2]
local outbox_static = KEYS[3]
local outbox_idem = KEYS[4]
local outbox_status = KEYS[5]
local outbox_owner = KEYS[6]
local outbox_epoch = KEYS[7]
local outbox_att = KEYS[8]
local outbox_nrm = KEYS[9]
local outbox_err = KEYS[10]
local outbox_addrs = KEYS[11]
local outbox_delivered_addrs = KEYS[12]

local address = ARGV[1]
local limit = tonumber(ARGV[2]) or 0
if limit <= 0 then
  return 0
end

local members = redis.call('ZRANGE', outbox_order, 0, -1)
local removed = 0
local remaining_delivered = 0
for i = 1, #members do
  local m = members[i]
  local st = redis.call('HGET', outbox_status, m)
  if st == 'delivered' then
    if removed < limit then
      redis.call('ZREM', outbox_order, m)
      redis.call('ZREM', outbox_active, m)
      redis.call('HDEL', outbox_static, m)
      redis.call('HDEL', outbox_idem, m)
      redis.call('HDEL', outbox_status, m)
      redis.call('HDEL', outbox_owner, m)
      redis.call('HDEL', outbox_epoch, m)
      redis.call('HDEL', outbox_att, m)
      redis.call('HDEL', outbox_nrm, m)
      redis.call('HDEL', outbox_err, m)
      removed = removed + 1
    else
      remaining_delivered = remaining_delivered + 1
    end
  end
end
if remaining_delivered == 0 then
  redis.call('SREM', outbox_delivered_addrs, address)
end
if redis.call('ZCARD', outbox_order) == 0 then
  redis.call('SREM', outbox_addrs, address)
end
return removed
";

const LUA_PRUNE_DOMAIN_OPS: &str = r"
local domain_ops = KEYS[1]
local limit = tonumber(ARGV[1]) or 0
if limit <= 0 then
  return 0
end
local keys = redis.call('HKEYS', domain_ops)
table.sort(keys)
local removed = 0
for i = 1, #keys do
  if removed >= limit then
    break
  end
  redis.call('HDEL', domain_ops, keys[i])
  removed = removed + 1
end
return removed
";

const LUA_PRUNE_INACTIVE_SCHEDULES: &str = r"
local sched_data = KEYS[1]
local sched_active = KEYS[2]
local sched_gen = KEYS[3]
local sched_occ = KEYS[4]
local sched_nrm = KEYS[5]
local sched_unk = KEYS[6]

local limit = tonumber(ARGV[1]) or 0
if limit <= 0 then
  return 0
end
local ids = redis.call('HKEYS', sched_data)
table.sort(ids)
local removed = 0
for i = 1, #ids do
  if removed >= limit then
    break
  end
  local id = ids[i]
  if redis.call('SISMEMBER', sched_active, id) == 0 then
    redis.call('HDEL', sched_data, id)
    redis.call('HDEL', sched_gen, id)
    redis.call('HDEL', sched_occ, id)
    redis.call('HDEL', sched_nrm, id)
    redis.call('HDEL', sched_unk, id)
    removed = removed + 1
  end
end
return removed
";

const LUA_REGISTER_SUB: &str = r"
local ZERO20 = '00000000000000000000'
local subs_meta = KEYS[1]
local sub_acked = KEYS[2]
local sub_max = KEYS[3]
local subs_by_stream = KEYS[4]

local sub_key = ARGV[1]
local meta_json = ARGV[2]
local max_in_flight = ARGV[3]

if redis.call('HEXISTS', sub_acked, sub_key) == 0 then
  redis.call('HSET', subs_meta, sub_key, meta_json)
  redis.call('HSET', sub_acked, sub_key, ZERO20)
  redis.call('HSET', sub_max, sub_key, max_in_flight)
  redis.call('SADD', subs_by_stream, sub_key)
  return ZERO20
end
return redis.call('HGET', sub_acked, sub_key) or ZERO20
";

const LUA_POLL_SUB_OR_READ: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end

local sub_acked = KEYS[1]
local sub_max = KEYS[2]
local streams_earliest = KEYS[3]
local streams_latest = KEYS[4]
local stream_pos = KEYS[5]
local stream_ev = KEYS[6]
local stream_ckpt = KEYS[7]
local stream_ckpt_state = KEYS[8]
local sub_deliv = KEYS[9]
local sub_ackbuf = KEYS[10]

local mode = ARGV[1] -- 'sub' or 'raw'
local sub_key = ARGV[2]
local stream_id = ARGV[3]
local after_pos20 = ARGV[4]
local fetch_limit = tonumber(ARGV[5]) or 1
local now20 = norm20(ARGV[6])
local lease_until20 = norm20(ARGV[7])
if fetch_limit < 1 then fetch_limit = 1 end

local acked20 = after_pos20
local max_in_flight = 0
local avail = fetch_limit
if mode == 'sub' then
  if redis.call('HEXISTS', sub_acked, sub_key) == 0 then
    return {'ERR_NOT_FOUND'}
  end
  acked20 = norm20(redis.call('HGET', sub_acked, sub_key))
  max_in_flight = tonumber(redis.call('HGET', sub_max, sub_key)) or 1
  if max_in_flight < 1 then max_in_flight = 1 end

  -- Expire stale delivered leases atomically across workers.
  local deliv_entries = redis.call('HGETALL', sub_deliv)
  local active_deliv = 0
  for i = 1, #deliv_entries, 2 do
    local p = deliv_entries[i]
    local exp = norm20(deliv_entries[i + 1])
    if exp <= now20 or p <= acked20 then
      redis.call('HDEL', sub_deliv, p)
    else
      active_deliv = active_deliv + 1
    end
  end
  avail = max_in_flight - active_deliv
  if avail <= 0 then
    return {'ERR_INFLIGHT'}
  end
  if fetch_limit < avail then
    avail = fetch_limit
  end
end

local expected_next = u64_inc(acked20)
local earliest = norm20(redis.call('HGET', streams_earliest, stream_id))
local latest = norm20(redis.call('HGET', streams_latest, stream_id))

if latest == ZERO20 and earliest == ZERO20 then
  return {'EVENTS', tostring(max_in_flight), {}}
end

if earliest > ZERO20 and expected_next < earliest then
  local states = redis.call('HGETALL', stream_ckpt_state)
  local best_gen = ''
  for i = 1, #states, 2 do
    local g = states[i]
    local st = states[i + 1]
    if st == 'active' and (best_gen == '' or g > best_gen) then
      best_gen = g
    end
  end
  if best_gen ~= '' then
    local cp_json = redis.call('HGET', stream_ckpt, best_gen) or ''
    return {'GAP', tostring(max_in_flight), expected_next, earliest, latest, '1', best_gen, cp_json}
  end
  return {'GAP', tostring(max_in_flight), expected_next, earliest, latest, '0', '', ''}
end

local out = {}
if mode == 'raw' then
  local positions = redis.call('ZRANGEBYLEX', stream_pos, '[' .. expected_next, '+', 'LIMIT', 0, fetch_limit)
  for i = 1, #positions do
    local p = positions[i]
    local body = redis.call('HGET', stream_ev, p) or ''
    out[#out + 1] = p
    out[#out + 1] = body
  end
  return {'EVENTS', '0', out}
end

local scan_cursor = '[' .. expected_next
local batch = avail + max_in_flight
if batch < 16 then batch = 16 end
local picked = 0
while picked < avail do
  local positions = redis.call('ZRANGEBYLEX', stream_pos, scan_cursor, '+', 'LIMIT', 0, batch)
  if #positions == 0 then
    break
  end
  for i = 1, #positions do
    local p = positions[i]
    if redis.call('HEXISTS', sub_deliv, p) == 0 and redis.call('ZSCORE', sub_ackbuf, p) == false then
      redis.call('HSET', sub_deliv, p, lease_until20)
      local body = redis.call('HGET', stream_ev, p) or ''
      out[#out + 1] = p
      out[#out + 1] = body
      picked = picked + 1
      if picked >= avail then
        break
      end
    end
  end
  if #positions < batch then
    break
  end
  scan_cursor = '(' .. positions[#positions]
end
return {'EVENTS', tostring(max_in_flight), out}
";

const LUA_UPDATE_SUB_ACK: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end

local sub_acked = KEYS[1]
local sub_deliv = KEYS[2]
local sub_ackbuf = KEYS[3]
local sub_key = ARGV[1]
local pos20 = norm20(ARGV[2])
local force = ARGV[3] -- '1' for resync, '0' for contiguous multi-worker ack

if redis.call('HEXISTS', sub_acked, sub_key) == 0 then
  return {'ERR_NOT_FOUND'}
end
if force == '1' then
  redis.call('HSET', sub_acked, sub_key, pos20)
  redis.call('DEL', sub_deliv)
  redis.call('DEL', sub_ackbuf)
  return {'OK', pos20}
end

local cur = norm20(redis.call('HGET', sub_acked, sub_key))
if pos20 <= cur then
  return {'OK', cur}
end
redis.call('HDEL', sub_deliv, pos20)
redis.call('ZADD', sub_ackbuf, 0, pos20)

local next_acked = cur
while true do
  local cand = u64_inc(next_acked)
  if redis.call('ZSCORE', sub_ackbuf, cand) ~= false then
    redis.call('ZREM', sub_ackbuf, cand)
    redis.call('HDEL', sub_deliv, cand)
    next_acked = cand
  else
    break
  end
end

if next_acked > cur then
  redis.call('HSET', sub_acked, sub_key, next_acked)
  local stale_ack = redis.call('ZRANGEBYLEX', sub_ackbuf, '-', '[' .. next_acked)
  for i = 1, #stale_ack do
    redis.call('ZREM', sub_ackbuf, stale_ack[i])
  end
end
return {'OK', next_acked}
";

const LUA_LOAD_CHECKPOINTS: &str = r"
local stream_ckpt = KEYS[1]
local stream_ckpt_state = KEYS[2]
local ckpts_out = {}
local states = redis.call('HGETALL', stream_ckpt_state)
for i = 1, #states, 2 do
  local g = states[i]
  local st = states[i + 1]
  local body = redis.call('HGET', stream_ckpt, g) or ''
  ckpts_out[#ckpts_out + 1] = g
  ckpts_out[#ckpts_out + 1] = st
  ckpts_out[#ckpts_out + 1] = body
end
return ckpts_out
";

const LUA_LOAD_SCHEDULE: &str = r"
local ZERO20 = '00000000000000000000'
local sched_data = KEYS[1]
local sched_active = KEYS[2]
local sched_gen = KEYS[3]
local sched_occ = KEYS[4]
local sched_nrm = KEYS[5]
local sched_unk = KEYS[6]

local id = ARGV[1]
local data = redis.call('HGET', sched_data, id)
if not data then
  return {}
end
local g = redis.call('HGET', sched_gen, id) or ZERO20
local occ = redis.call('HGET', sched_occ, id) or ZERO20
local nrm = redis.call('HGET', sched_nrm, id) or ZERO20
local unk = redis.call('HGET', sched_unk, id) or '0'
local act = tostring(redis.call('SISMEMBER', sched_active, id))
return {data, g, occ, nrm, unk, act}
";

const LUA_LIST_PENDING_SCHEDULES: &str = r"
local ZERO20 = '00000000000000000000'
local sched_data = KEYS[1]
local sched_active = KEYS[2]
local sched_gen = KEYS[3]
local sched_occ = KEYS[4]
local sched_nrm = KEYS[5]
local sched_unk = KEYS[6]

local ids = redis.call('SMEMBERS', sched_active)
local out = {}
for i = 1, #ids do
  local id = ids[i]
  local data = redis.call('HGET', sched_data, id)
  if data then
    out[#out + 1] = data
    out[#out + 1] = redis.call('HGET', sched_gen, id) or ZERO20
    out[#out + 1] = redis.call('HGET', sched_occ, id) or ZERO20
    out[#out + 1] = redis.call('HGET', sched_nrm, id) or ZERO20
    out[#out + 1] = redis.call('HGET', sched_unk, id) or '0'
    out[#out + 1] = '1'
  end
end
return out
";

const LUA_STAGE_CHECKPOINT: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end

local streams_ckpt_gen = KEYS[1]
local stream_ckpt = KEYS[2]
local stream_ckpt_state = KEYS[3]
local stream_ckpt_pos = KEYS[4]

local stream_id = ARGV[1]
local pos20 = ARGV[2]
local body_json = ARGV[3]

local cur_g = norm20(redis.call('HGET', streams_ckpt_gen, stream_id))
local next_g = u64_inc(cur_g)
redis.call('HSET', streams_ckpt_gen, stream_id, next_g)
redis.call('HSET', stream_ckpt, next_g, body_json)
redis.call('HSET', stream_ckpt_state, next_g, 'staging')
redis.call('HSET', stream_ckpt_pos, next_g, pos20)
return next_g
";

const LUA_PROMOTE_CHECKPOINT: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end

local streams_latest = KEYS[1]
local stream_pos = KEYS[2]
local stream_ckpt = KEYS[3]
local stream_ckpt_state = KEYS[4]
local stream_ckpt_pos = KEYS[5]

local stream_id = ARGV[1]
local gen20 = ARGV[2]
local staged_pos20 = ARGV[3]

local cur_st = redis.call('HGET', stream_ckpt_state, gen20)
if not cur_st then
  return {'ERR_NOT_FOUND'}
end
if cur_st ~= 'staging' then
  return {'ERR_NOT_STAGING', cur_st}
end

local latest = norm20(redis.call('HGET', streams_latest, stream_id))
if staged_pos20 > latest then
  return {'ERR_EXCEEDS', latest}
end

local states = redis.call('HGETALL', stream_ckpt_state)
local active_gens = {}
for i = 1, #states, 2 do
  local g = states[i]
  local st = states[i + 1]
  if st == 'active' then
    local ap = norm20(redis.call('HGET', stream_ckpt_pos, g))
    if ap > staged_pos20 then
      return {'ERR_REGRESS', ap}
    end
    active_gens[#active_gens + 1] = g
  end
end

-- Verify contiguous suffix strictly above staged_pos20 through latest.
local expected = u64_inc(staged_pos20)
local suffix = redis.call('ZRANGEBYLEX', stream_pos, '(' .. staged_pos20, '+')
for i = 1, #suffix do
  if suffix[i] ~= expected then
    return {'ERR_SUFFIX_GAP', expected, suffix[i]}
  end
  expected = u64_inc(expected)
end
if expected <= latest then
  return {'ERR_SUFFIX_INCOMPLETE', latest, expected}
end

for i = 1, #active_gens do
  redis.call('HSET', stream_ckpt_state, active_gens[i], 'superseded')
end
redis.call('HSET', stream_ckpt_state, gen20, 'active')

-- Retain at most the 2 newest superseded checkpoint generations.
local all_states = redis.call('HGETALL', stream_ckpt_state)
local sup = {}
for i = 1, #all_states, 2 do
  if all_states[i + 1] == 'superseded' then
    sup[#sup + 1] = all_states[i]
  end
end
table.sort(sup)
if #sup > 2 then
  for i = 1, (#sup - 2) do
    local old_g = sup[i]
    redis.call('HDEL', stream_ckpt, old_g)
    redis.call('HDEL', stream_ckpt_state, old_g)
    redis.call('HDEL', stream_ckpt_pos, old_g)
  end
end
return {'OK'}
";

const LUA_PRUNE_BATCH: &str = r"
local ZERO20 = '00000000000000000000'
local MAX20 = '18446744073709551615'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  if s == MAX20 then return MAX20 end
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end
local function u64_max(a, b)
  a = norm20(a)
  b = norm20(b)
  if a >= b then return a else return b end
end

local streams_earliest = KEYS[1]
local stream_pos = KEYS[2]
local stream_ev = KEYS[3]
local stream_ckpt_state = KEYS[4]
local subs_by_stream = KEYS[5]
local sub_acked = KEYS[6]

local stream_id = ARGV[1]
local active_gen20 = ARGV[2]
local active_pos20 = ARGV[3]
local retain_from20 = ARGV[4]
local has_audit = ARGV[5]
local audit_floor20 = ARGV[6]
local block_subs = ARGV[7]
local batch_limit = tonumber(ARGV[8]) or 500
if batch_limit < 1 then batch_limit = 1 end

if redis.call('HGET', stream_ckpt_state, active_gen20) ~= 'active' then
  return {'RETRY_CKPT'}
end

local ckpt_cap = u64_inc(active_pos20)
local effective = retain_from20
if ckpt_cap < effective then
  effective = ckpt_cap
end

local retained_audit = '0'
if has_audit == '1' and audit_floor20 < effective then
  effective = audit_floor20
  retained_audit = '1'
end

local retained_subs = '0'
if block_subs == '1' then
  local subs = redis.call('SMEMBERS', subs_by_stream)
  local min_acked = nil
  for i = 1, #subs do
    local a = norm20(redis.call('HGET', sub_acked, subs[i]))
    if not min_acked or a < min_acked then
      min_acked = a
    end
  end
  if min_acked then
    local sub_floor = u64_inc(min_acked)
    if sub_floor < effective then
      effective = sub_floor
      retained_subs = '1'
    end
  end
end

local to_del = redis.call('ZRANGEBYLEX', stream_pos, '-', '(' .. effective, 'LIMIT', 0, batch_limit)
for i = 1, #to_del do
  local p = to_del[i]
  redis.call('ZREM', stream_pos, p)
  redis.call('HDEL', stream_ev, p)
end

local prev_earliest = norm20(redis.call('HGET', streams_earliest, stream_id))
local rem = redis.call('ZRANGE', stream_pos, 0, 0)
local new_earliest = ''
if #rem > 0 then
  new_earliest = rem[1]
else
  new_earliest = u64_max(effective, prev_earliest)
end
redis.call('HSET', streams_earliest, stream_id, new_earliest)

local status = 'DONE'
if #to_del == batch_limit then
  local more = redis.call('ZRANGEBYLEX', stream_pos, '-', '(' .. effective, 'LIMIT', 0, 1)
  if #more > 0 then
    status = 'MORE'
  end
end
return {status, tostring(#to_del), new_earliest, retained_audit, retained_subs}
";

const LUA_LOAD_REPLAY_SNAPSHOT: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local streams_earliest = KEYS[1]
local streams_latest = KEYS[2]
local stream_pos = KEYS[3]
local stream_ev = KEYS[4]
local stream_ckpt = KEYS[5]
local stream_ckpt_state = KEYS[6]
local stream_id = ARGV[1]

local earliest = norm20(redis.call('HGET', streams_earliest, stream_id))
local latest = norm20(redis.call('HGET', streams_latest, stream_id))

local ckpts_out = {}
local states = redis.call('HGETALL', stream_ckpt_state)
for i = 1, #states, 2 do
  local g = states[i]
  local st = states[i + 1]
  local body = redis.call('HGET', stream_ckpt, g) or ''
  ckpts_out[#ckpts_out + 1] = g
  ckpts_out[#ckpts_out + 1] = st
  ckpts_out[#ckpts_out + 1] = body
end

local evs_out = {}
local positions = redis.call('ZRANGE', stream_pos, 0, -1)
for i = 1, #positions do
  local p = positions[i]
  local body = redis.call('HGET', stream_ev, p) or ''
  evs_out[#evs_out + 1] = p
  evs_out[#evs_out + 1] = body
end

return {earliest, latest, ckpts_out, evs_out}
";

const LUA_UPSERT_SCHEDULE: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end

local sched_data = KEYS[1]
local sched_active = KEYS[2]
local sched_gen = KEYS[3]
local sched_occ = KEYS[4]
local sched_nrm = KEYS[5]
local sched_unk = KEYS[6]

local sched_id = ARGV[1]
local due_at20 = ARGV[2]
local static_json = ARGV[3]

local cur_g = norm20(redis.call('HGET', sched_gen, sched_id))
local next_g = u64_inc(cur_g)
redis.call('HSET', sched_gen, sched_id, next_g)
redis.call('HSET', sched_occ, sched_id, ZERO20)
redis.call('HSET', sched_nrm, sched_id, due_at20)
redis.call('HSET', sched_unk, sched_id, '0')
redis.call('HSET', sched_data, sched_id, static_json)
redis.call('SADD', sched_active, sched_id)
return next_g
";

const LUA_CLAIM_DUE_S4: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local sched_active = KEYS[1]
local sched_gen = KEYS[2]
local sched_occ = KEYS[3]
local sched_nrm = KEYS[4]
local sched_unk = KEYS[5]

local sched_id = ARGV[1]
local exp_gen = ARGV[2]
local exp_nrm = ARGV[3]
local exp_occ = ARGV[4]
local next_occ = ARGV[5]
local next_nrm = ARGV[6]
local next_active = ARGV[7]

if redis.call('SISMEMBER', sched_active, sched_id) == 0 then
  return 0
end
if norm20(redis.call('HGET', sched_gen, sched_id)) ~= exp_gen then
  return 0
end
if norm20(redis.call('HGET', sched_nrm, sched_id)) ~= exp_nrm then
  return 0
end
if norm20(redis.call('HGET', sched_occ, sched_id)) ~= exp_occ then
  return 0
end

redis.call('HSET', sched_occ, sched_id, next_occ)
redis.call('HSET', sched_nrm, sched_id, next_nrm)
redis.call('HSET', sched_unk, sched_id, '0')
if next_active ~= '1' then
  redis.call('SREM', sched_active, sched_id)
end
return 1
";

const LUA_MARK_SCHED_UNKNOWN_HANDLER: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local sched_active = KEYS[1]
local sched_gen = KEYS[2]
local sched_nrm = KEYS[3]
local sched_unk = KEYS[4]

local sched_id = ARGV[1]
local exp_gen = ARGV[2]
local exp_nrm = ARGV[3]

if redis.call('SISMEMBER', sched_active, sched_id) == 0 then
  return 0
end
if norm20(redis.call('HGET', sched_gen, sched_id)) ~= exp_gen then
  return 0
end
if norm20(redis.call('HGET', sched_nrm, sched_id)) ~= exp_nrm then
  return 0
end
redis.call('HSET', sched_unk, sched_id, '1')
return 1
";

const LUA_ADMIT_DUE_ONE: &str = r"
local ZERO20 = '00000000000000000000'
local function norm20(s)
  if s and #s == 20 then return s end
  return ZERO20
end
local function u64_inc(s)
  s = norm20(s)
  local t = {}
  local carry = 1
  for i = 20, 1, -1 do
    local d = string.byte(s, i) - 48 + carry
    if d >= 10 then
      t[i] = string.char(d - 10 + 48)
      carry = 1
    else
      t[i] = string.char(d + 48)
      carry = 0
    end
  end
  return table.concat(t)
end
local function u64_max(a, b)
  a = norm20(a)
  b = norm20(b)
  if a >= b then return a else return b end
end

local sched_active = KEYS[1]
local sched_gen = KEYS[2]
local sched_occ = KEYS[3]
local sched_nrm = KEYS[4]
local sched_unk = KEYS[5]
local actor_hash = KEYS[6]
local inbox_order = KEYS[7]
local inbox_rcpt = KEYS[8]
local inbox_codec = KEYS[9]
local inbox_payload = KEYS[10]
local inbox_addrs = KEYS[11]
local rcpt_addr = KEYS[12]
local rcpt_seq = KEYS[13]
local rcpt_payload = KEYS[14]
local rcpt_status = KEYS[15]

local sched_id = ARGV[1]
local exp_gen = ARGV[2]
local exp_nrm = ARGV[3]
local exp_occ = ARGV[4]
local next_occ = ARGV[5]
local next_nrm = ARGV[6]
local next_active = ARGV[7]
local target_addr = ARGV[8]
local cap = tonumber(ARGV[9]) or 1
if cap < 1 then cap = 1 end
local sched_codec = ARGV[10]
local num_occs = tonumber(ARGV[11]) or 0

if redis.call('SISMEMBER', sched_active, sched_id) == 0 then
  return {'SKIP'}
end
if norm20(redis.call('HGET', sched_gen, sched_id)) ~= exp_gen then
  return {'SKIP'}
end
if norm20(redis.call('HGET', sched_nrm, sched_id)) ~= exp_nrm then
  return {'SKIP'}
end
if norm20(redis.call('HGET', sched_occ, sched_id)) ~= exp_occ then
  return {'SKIP'}
end

local new_count = 0
for i = 0, num_occs - 1 do
  local occ_id = ARGV[12 + i * 2]
  if redis.call('HEXISTS', rcpt_status, occ_id) == 0 then
    new_count = new_count + 1
  end
end
local queued = redis.call('ZCARD', inbox_order)
if queued + new_count > cap then
  return {'FULL'}
end

local seqs = {'OK'}
for i = 0, num_occs - 1 do
  local occ_id = ARGV[12 + i * 2]
  local env_bytes = ARGV[12 + i * 2 + 1]
  if redis.call('HEXISTS', rcpt_status, occ_id) == 1 then
    seqs[#seqs + 1] = norm20(redis.call('HGET', rcpt_seq, occ_id))
  else
    local completed = norm20(redis.call('HGET', actor_hash, 'completed_seq'))
    local tail = redis.call('ZRANGE', inbox_order, -1, -1)
    local max_q = ZERO20
    if #tail > 0 then
      max_q = norm20(tail[1])
    end
    local seq = u64_inc(u64_max(completed, max_q))
    redis.call('ZADD', inbox_order, 0, seq)
    redis.call('HSET', inbox_rcpt, seq, occ_id)
    redis.call('HSET', inbox_codec, seq, sched_codec)
    redis.call('HSET', inbox_payload, seq, env_bytes)
    redis.call('SADD', inbox_addrs, target_addr)
    redis.call('HSET', rcpt_addr, occ_id, target_addr)
    redis.call('HSET', rcpt_seq, occ_id, seq)
    redis.call('HSET', rcpt_payload, occ_id, env_bytes)
    redis.call('HSET', rcpt_status, occ_id, 'accepted')
    seqs[#seqs + 1] = seq
  end
end

redis.call('HSET', sched_occ, sched_id, next_occ)
redis.call('HSET', sched_nrm, sched_id, next_nrm)
redis.call('HSET', sched_unk, sched_id, '0')
if next_active ~= '1' then
  redis.call('SREM', sched_active, sched_id)
end
return seqs
";

#[derive(Serialize, Deserialize)]
struct OutboxStatic {
    address: String,
    seq: u64,
    index: usize,
    target: String,
    payload: Vec<u8>,
    idempotent: bool,
}

#[derive(Serialize, Deserialize)]
struct StreamEventStatic {
    stream_id: String,
    address: String,
    turn_seq: u64,
    schema_version: u32,
    payload: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct CheckpointBody {
    stream_id: String,
    position: u64,
    schema_version: u32,
    snapshot: Vec<u8>,
    crc32: u32,
}

#[derive(Serialize, Deserialize)]
struct StoredSubMeta {
    sub_id: String,
    stream_id: String,
    max_in_flight: usize,
}

#[derive(Serialize, Deserialize)]
struct ScheduleStatic {
    schedule_id: String,
    target_address: String,
    handler_name: String,
    codec: String,
    payload: Vec<u8>,
    recurrence: Recurrence,
    late_policy: LatePolicy,
    missed_policy: MissedRunPolicy,
    inbox_capacity: usize,
}

struct DurableScripts {
    claim_owner: Script,
    admit: Script,
    peek_head: Script,
    complete_turn: Script,
    record_turn_failure: Script,
    manual_retry_head: Script,
    claim_next_effect: Script,
    mark_effect_delivered: Script,
    mark_effect_unknown: Script,
    mark_effect_retry_or_fail: Script,
    reconcile_unknown: Script,
    confirm_source_offset: Script,
    prune_receipts: Script,
    prune_delivered_outbox_addr: Script,
    prune_domain_ops: Script,
    prune_inactive_schedules: Script,
    register_sub: Script,
    poll_sub_or_read: Script,
    update_sub_ack: Script,
    stage_checkpoint: Script,
    promote_checkpoint: Script,
    prune_batch: Script,
    load_checkpoints: Script,
    load_replay_snapshot: Script,
    load_schedule: Script,
    list_pending_schedules: Script,
    upsert_schedule: Script,
    claim_due_s4: Script,
    mark_sched_unknown: Script,
    admit_due_one: Script,
}

impl DurableScripts {
    fn new() -> Self {
        Self {
            claim_owner: Script::new(LUA_CLAIM_OWNER),
            admit: Script::new(LUA_ADMIT),
            peek_head: Script::new(LUA_PEEK_HEAD),
            complete_turn: Script::new(LUA_COMPLETE_TURN),
            record_turn_failure: Script::new(LUA_RECORD_TURN_FAILURE),
            manual_retry_head: Script::new(LUA_MANUAL_RETRY_HEAD),
            claim_next_effect: Script::new(LUA_CLAIM_NEXT_EFFECT),
            mark_effect_delivered: Script::new(LUA_MARK_EFFECT_DELIVERED),
            mark_effect_unknown: Script::new(LUA_MARK_EFFECT_UNKNOWN),
            mark_effect_retry_or_fail: Script::new(LUA_MARK_EFFECT_RETRY_OR_FAIL),
            reconcile_unknown: Script::new(LUA_RECONCILE_UNKNOWN),
            confirm_source_offset: Script::new(LUA_CONFIRM_SOURCE_OFFSET),
            prune_receipts: Script::new(LUA_PRUNE_RECEIPTS),
            prune_delivered_outbox_addr: Script::new(LUA_PRUNE_DELIVERED_OUTBOX_ADDR),
            prune_domain_ops: Script::new(LUA_PRUNE_DOMAIN_OPS),
            prune_inactive_schedules: Script::new(LUA_PRUNE_INACTIVE_SCHEDULES),
            register_sub: Script::new(LUA_REGISTER_SUB),
            poll_sub_or_read: Script::new(LUA_POLL_SUB_OR_READ),
            update_sub_ack: Script::new(LUA_UPDATE_SUB_ACK),
            stage_checkpoint: Script::new(LUA_STAGE_CHECKPOINT),
            promote_checkpoint: Script::new(LUA_PROMOTE_CHECKPOINT),
            prune_batch: Script::new(LUA_PRUNE_BATCH),
            load_checkpoints: Script::new(LUA_LOAD_CHECKPOINTS),
            load_replay_snapshot: Script::new(LUA_LOAD_REPLAY_SNAPSHOT),
            load_schedule: Script::new(LUA_LOAD_SCHEDULE),
            list_pending_schedules: Script::new(LUA_LIST_PENDING_SCHEDULES),
            upsert_schedule: Script::new(LUA_UPSERT_SCHEDULE),
            claim_due_s4: Script::new(LUA_CLAIM_DUE_S4),
            mark_sched_unknown: Script::new(LUA_MARK_SCHED_UNKNOWN_HANDLER),
            admit_due_one: Script::new(LUA_ADMIT_DUE_ONE),
        }
    }
}

/// Async Redis / Valkey [`DurableHost`] supporting two-transaction durable turns,
/// fenced outbox delivery, shared multi-worker resumable stream subscriptions, CRC32-verified
/// two-phase compaction, and atomic durable schedules.
#[derive(Clone)]
pub struct RedisDurableHost<C = SystemClock> {
    kv: RedisKvStore,
    prefix: String,
    clock: C,
    admission_level: AdmissionLevel,
    sub_in_flight_lease: Duration,
    scripts: Arc<DurableScripts>,
}

impl<C> fmt::Debug for RedisDurableHost<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisDurableHost")
            .field("prefix", &self.prefix)
            .field("admission_level", &self.admission_level)
            .finish_non_exhaustive()
    }
}

impl RedisDurableHost<SystemClock> {
    /// Connect to Redis or Valkey at `url` and verify connectivity with `PING`.
    ///
    /// # Errors
    /// Returns [`StorageError`] if `url` is malformed or the server is unreachable.
    pub async fn connect(url: impl Into<String>) -> Result<Self, StorageError> {
        Self::connect_with_config(RedisConfig::new(url)).await
    }

    /// Connect using explicit [`RedisConfig`] timeouts and key prefix.
    ///
    /// # Errors
    /// Returns [`StorageError`] if the configuration is invalid or the server fails `PING`.
    pub async fn connect_with_config(config: RedisConfig) -> Result<Self, StorageError> {
        Self::connect_with_clock(config, SystemClock).await
    }
}

impl<C: Clock> RedisDurableHost<C> {
    /// Connect with a custom [`Clock`] (such as `ManualClock` for deterministic tests).
    ///
    /// # Errors
    /// Returns [`StorageError`] if connection setup or `PING` fails.
    pub async fn connect_with_clock(config: RedisConfig, clock: C) -> Result<Self, StorageError> {
        let kv = RedisKvStore::connect_with_config(config).await?;
        Ok(Self::from_kv(kv, clock))
    }

    /// Build a [`RedisDurableHost`] sharing the underlying multiplexed connection and key
    /// prefix of an existing [`RedisKvStore`].
    ///
    /// Defaults to [`AdmissionLevel::Memory`] because standard Redis/Valkey defaults
    /// (`appendfsync everysec` or no AOF) do not `fsync` per command. Call
    /// [`Self::with_admission_level`] with [`AdmissionLevel::LocalDisk`] ONLY when
    /// `appendonly yes` and `appendfsync always` are enforced (verifiable via
    /// [`Self::is_appendfsync_always`]).
    #[must_use]
    pub fn from_kv(kv: RedisKvStore, clock: C) -> Self {
        let prefix = format!("{}d:", kv.key_prefix());
        Self {
            kv,
            prefix,
            clock,
            admission_level: AdmissionLevel::Memory,
            sub_in_flight_lease: DEFAULT_SUB_INFLIGHT_LEASE,
            scripts: Arc::new(DurableScripts::new()),
        }
    }

    /// Override the [`AdmissionLevel`] advertised in [`AdmitOutcome::Accepted`] receipts.
    ///
    /// Only set [`AdmissionLevel::LocalDisk`] when the Redis/Valkey server is configured with
    /// `appendonly yes` and `appendfsync always` (checked via [`Self::is_appendfsync_always`]).
    #[must_use]
    pub const fn with_admission_level(mut self, level: AdmissionLevel) -> Self {
        self.admission_level = level;
        self
    }

    /// Override the lease duration for Redis-shared multi-worker in-flight subscription deliveries.
    #[must_use]
    pub const fn with_subscription_lease(mut self, lease: Duration) -> Self {
        self.sub_in_flight_lease = lease;
        self
    }

    /// Inspect the live Redis/Valkey server configuration (`CONFIG GET appendonly` / `appendfsync`)
    /// and return `true` only when per-command durable AOF fsync (`appendonly=yes` AND
    /// `appendfsync=always`) is active.
    pub async fn is_appendfsync_always(&self) -> Result<bool, StorageError> {
        let (cg, mut conn) = self.kv.get_connection().await?;
        let aof: Vec<String> = self
            .kv
            .run_cmd(
                cg,
                cmd("CONFIG")
                    .arg("GET")
                    .arg("appendonly")
                    .query_async(&mut conn),
            )
            .await?;
        let fsync: Vec<String> = self
            .kv
            .run_cmd(
                cg,
                cmd("CONFIG")
                    .arg("GET")
                    .arg("appendfsync")
                    .query_async(&mut conn),
            )
            .await?;
        let aof_yes = aof.get(1).is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        let fsync_always = fsync
            .get(1)
            .is_some_and(|v| v.eq_ignore_ascii_case("always"));
        Ok(aof_yes && fsync_always)
    }

    /// Clear shared Redis in-flight delivery leases for `(sub_id, stream_id)`.
    pub async fn clear_subscription_in_flight(
        &self,
        sub_id: &str,
        stream_id: &str,
    ) -> Result<(), DurableError> {
        let sub_key = encode_sub_key(sub_id, stream_id)?;
        let (cg, mut conn) = self.kv.get_connection().await?;
        let _: i64 = self
            .kv
            .run_cmd(
                cg,
                cmd("DEL")
                    .arg(self.k_pair("sub_deliv", &sub_key))
                    .arg(self.k_pair("sub_ackbuf", &sub_key))
                    .query_async(&mut conn),
            )
            .await?;
        Ok(())
    }

    /// Borrow the underlying [`RedisKvStore`] sharing this connection and prefix.
    #[must_use]
    pub const fn kv(&self) -> &RedisKvStore {
        &self.kv
    }

    /// Execute `PING` to confirm server health.
    ///
    /// # Errors
    /// Returns [`StorageError`] on network or timeout failure.
    pub async fn ping(&self) -> Result<String, StorageError> {
        self.kv.ping().await
    }

    fn k(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.prefix)
    }

    fn k_pair(&self, kind: &str, id: &str) -> String {
        format!("{}{kind}:{id}", self.prefix)
    }

    async fn load_schedule_inner(
        &self,
        schedule_id: &str,
    ) -> Result<Option<ScheduleRecord>, DurableError> {
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut inv = self.scripts.load_schedule.prepare_invoke();
        inv.key(self.k("sched_data"))
            .key(self.k("sched_active"))
            .key(self.k("sched_gen"))
            .key(self.k("sched_occ"))
            .key(self.k("sched_nrm"))
            .key(self.k("sched_unk"))
            .arg(schedule_id);
        let raw: RedisValue = self
            .kv
            .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
            .await?;
        let items = expect_array(raw, "load_schedule")?;
        if items.is_empty() {
            return Ok(None);
        }
        decode_schedule_tuple(&items).map(Some)
    }

    async fn load_replay_snapshot_inner(
        &self,
        stream_id: &str,
    ) -> Result<ReplaySnapshot, DurableError> {
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut inv = self.scripts.load_replay_snapshot.prepare_invoke();
        inv.key(self.k("streams_earliest"))
            .key(self.k("streams_latest"))
            .key(self.k_pair("stream_pos", stream_id))
            .key(self.k_pair("stream_ev", stream_id))
            .key(self.k_pair("stream_ckpt", stream_id))
            .key(self.k_pair("stream_ckpt_state", stream_id))
            .arg(stream_id);
        let raw: RedisValue = self
            .kv
            .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
            .await?;
        decode_replay_snapshot(raw)
    }

    async fn poll_or_read_inner(
        &self,
        mode: &str,
        sub_key: &str,
        stream_id: &str,
        after_pos: u64,
        fetch_limit: usize,
    ) -> Result<RawStreamRead, DurableError> {
        let now_ms = self.clock.now_ms();
        let lease_ms = u64::try_from(self.sub_in_flight_lease.as_millis()).unwrap_or(u64::MAX);
        let lease_until = now_ms.saturating_add(lease_ms);
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut inv = self.scripts.poll_sub_or_read.prepare_invoke();
        inv.key(self.k("sub_acked"))
            .key(self.k("sub_max"))
            .key(self.k("streams_earliest"))
            .key(self.k("streams_latest"))
            .key(self.k_pair("stream_pos", stream_id))
            .key(self.k_pair("stream_ev", stream_id))
            .key(self.k_pair("stream_ckpt", stream_id))
            .key(self.k_pair("stream_ckpt_state", stream_id))
            .key(self.k_pair("sub_deliv", sub_key))
            .key(self.k_pair("sub_ackbuf", sub_key))
            .arg(mode)
            .arg(sub_key)
            .arg(stream_id)
            .arg(fmt_u64(after_pos))
            .arg(fetch_limit.max(1))
            .arg(fmt_u64(now_ms))
            .arg(fmt_u64(lease_until));
        let raw: RedisValue = self
            .kv
            .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
            .await?;
        decode_raw_stream_read(raw, stream_id)
    }
}

enum RawStreamRead {
    Events {
        events: Vec<StreamEvent>,
    },
    Gap {
        report: GapReport,
        checkpoint: Option<StreamCheckpoint>,
    },
}

impl<C: Clock> DurableHost for RedisDurableHost<C> {
    fn claim_owner(
        &self,
        address: &str,
        owner_id: &str,
        epoch: u64,
    ) -> impl Future<Output = Result<DurableActor, DurableError>> + Send {
        let address = address.to_owned();
        let owner_id = owner_id.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.claim_owner.prepare_invoke();
            inv.key(self.k("actors"))
                .key(self.k_pair("actor", &address))
                .arg(&address)
                .arg(&owner_id)
                .arg(fmt_u64(epoch));
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "claim_owner")?;
            if items.is_empty() {
                return Err(corrupt("empty claim_owner reply"));
            }
            if expect_int(&items[0], "claim_owner status")? == 0 {
                return Err(DurableError::StaleOwner);
            }
            if items.len() != 5 {
                return Err(corrupt("unexpected claim_owner array length"));
            }
            Ok(DurableActor {
                address,
                schema_version: parse_u32_str(&expect_string(&items[1], "schema_version")?)?,
                revision: parse_u64_str(&expect_string(&items[2], "revision")?)?,
                owner_id,
                owner_epoch: epoch,
                snapshot: expect_bytes(&items[3], "snapshot")?,
                completed_seq: parse_u64_str(&expect_string(&items[4], "completed_seq")?)?,
            })
        }
    }

    fn admit(
        &self,
        req: &AdmitRequest,
    ) -> impl Future<Output = Result<AdmitOutcome, DurableError>> + Send {
        let req = req.clone();
        async move {
            if matches!(req.policy, DeliveryPolicy::BestEffort) {
                return Err(DurableError::UnsupportedPolicy(req.policy));
            }
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.admit.prepare_invoke();
            let (has_ss, ss) = match &req.source_stream {
                Some(s) => ("1", s.as_str()),
                None => ("0", ""),
            };
            let (has_sid, sid_raw, sid_ord) = match req.source_id {
                Some(id) => ("1", id.to_string(), fmt_i64_ord(id)),
                None => ("0", String::new(), String::new()),
            };
            inv.key(self.k_pair("actor", &req.address))
                .key(self.k_pair("inbox_order", &req.address))
                .key(self.k_pair("inbox_rcpt", &req.address))
                .key(self.k_pair("inbox_codec", &req.address))
                .key(self.k_pair("inbox_payload", &req.address))
                .key(self.k("inbox_addrs"))
                .key(self.k("rcpt_addr"))
                .key(self.k("rcpt_seq"))
                .key(self.k("rcpt_payload"))
                .key(self.k("rcpt_status"))
                .key(self.k("rcpt_outcome"))
                .key(self.k("rcpt_src_stream"))
                .key(self.k("rcpt_src_id"))
                .key(self.k("rcpt_src_id_ord"))
                .arg(&req.address)
                .arg(&req.receipt_key)
                .arg(&req.codec)
                .arg(req.payload.as_slice())
                .arg(req.inbox_capacity.max(1))
                .arg(has_ss)
                .arg(ss)
                .arg(has_sid)
                .arg(&sid_raw)
                .arg(&sid_ord);
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "admit")?;
            let tag = expect_string(items.first().ok_or_else(|| corrupt("empty admit"))?, "tag")?;
            match tag.as_str() {
                "CONFLICT" => Err(DurableError::Conflict),
                "FULL" => Err(DurableError::InboxFull),
                "OK" => {
                    let seq = parse_u64_str(&expect_string(
                        items.get(1).ok_or_else(|| corrupt("missing admit seq"))?,
                        "seq",
                    )?)?;
                    Ok(AdmitOutcome::Accepted {
                        level: self.admission_level,
                        seq,
                    })
                }
                "DUP" => {
                    if items.len() != 5 {
                        return Err(corrupt("unexpected DUP reply length"));
                    }
                    let seq = parse_u64_str(&expect_string(&items[1], "dup seq")?)?;
                    let st_s = expect_string(&items[2], "dup status")?;
                    let has_out = expect_string(&items[3], "dup has_out")? == "1";
                    let cached_outcome = if has_out {
                        Some(expect_bytes(&items[4], "dup outcome")?)
                    } else {
                        None
                    };
                    Ok(AdmitOutcome::Duplicate {
                        seq,
                        status: decode_ack_status(&st_s, seq, self.admission_level)?,
                        cached_outcome,
                    })
                }
                other => Err(corrupt(&format!("unknown admit reply tag: {other}"))),
            }
        }
    }

    fn peek_head(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<InboxEntry>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.peek_head.prepare_invoke();
            inv.key(self.k_pair("inbox_order", &address))
                .key(self.k_pair("inbox_rcpt", &address))
                .key(self.k_pair("inbox_codec", &address))
                .key(self.k_pair("inbox_payload", &address))
                .key(self.k_pair("inbox_retry", &address));
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "peek_head")?;
            if items.is_empty() {
                return Ok(None);
            }
            decode_inbox_entry(&address, &items).map(Some)
        }
    }

    fn actor(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Option<DurableActor>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let fields: Vec<Option<Vec<u8>>> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HMGET")
                        .arg(self.k_pair("actor", &address))
                        .arg("schema_version")
                        .arg("revision")
                        .arg("owner_id")
                        .arg("owner_epoch")
                        .arg("snapshot")
                        .arg("completed_seq")
                        .query_async(&mut conn),
                )
                .await?;
            if fields.len() != 6 || fields[2].is_none() {
                return Ok(None);
            }
            let schema_version = parse_u32_opt_bytes(fields[0].as_deref())?;
            let revision = parse_u64_opt_bytes(fields[1].as_deref())?;
            let owner_id = bytes_to_utf8(fields[2].as_deref().unwrap_or_default(), "owner_id")?;
            let owner_epoch = parse_u64_opt_bytes(fields[3].as_deref())?;
            let snapshot = fields[4].clone().unwrap_or_default();
            let completed_seq = parse_u64_opt_bytes(fields[5].as_deref())?;
            Ok(Some(DurableActor {
                address,
                schema_version,
                revision,
                owner_id,
                owner_epoch,
                snapshot,
                completed_seq,
            }))
        }
    }

    fn list_actor_addresses(
        &self,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<String>, DurableError>> + Send {
        let prefix = prefix.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let key = self.k("actors");
            let addrs: Vec<String> = if prefix.is_empty() {
                self.kv
                    .run_cmd(
                        cg,
                        cmd("ZRANGE")
                            .arg(&key)
                            .arg(0)
                            .arg(-1)
                            .query_async(&mut conn),
                    )
                    .await?
            } else {
                let mut min_bound = Vec::with_capacity(prefix.len() + 1);
                min_bound.push(b'[');
                min_bound.extend_from_slice(prefix.as_bytes());
                let max_bound = match lex_prefix_upper_bound(prefix.as_bytes()) {
                    Some(upper) => {
                        let mut b = Vec::with_capacity(upper.len() + 1);
                        b.push(b'(');
                        b.extend_from_slice(&upper);
                        b
                    }
                    None => b"+".to_vec(),
                };
                self.kv
                    .run_cmd(
                        cg,
                        cmd("ZRANGEBYLEX")
                            .arg(&key)
                            .arg(min_bound)
                            .arg(max_bound)
                            .query_async(&mut conn),
                    )
                    .await?
            };
            Ok(addrs
                .into_iter()
                .filter(|a| a.starts_with(&prefix))
                .collect())
        }
    }

    fn receipt(
        &self,
        receipt_key: &str,
    ) -> impl Future<Output = Result<Option<DurableReceipt>, DurableError>> + Send {
        let receipt_key = receipt_key.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let status_opt: Option<String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("rcpt_status"))
                        .arg(&receipt_key)
                        .query_async(&mut conn),
                )
                .await?;
            let Some(st_s) = status_opt else {
                return Ok(None);
            };
            let address: String = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("rcpt_addr"))
                        .arg(&receipt_key)
                        .query_async(&mut conn),
                )
                .await?;
            let seq_s: String = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("rcpt_seq"))
                        .arg(&receipt_key)
                        .query_async(&mut conn),
                )
                .await?;
            let seq = parse_u64_str(&seq_s)?;
            let cached_outcome: Option<Vec<u8>> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("rcpt_outcome"))
                        .arg(&receipt_key)
                        .query_async(&mut conn),
                )
                .await?;
            let src_id_s: Option<String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("rcpt_src_id"))
                        .arg(&receipt_key)
                        .query_async(&mut conn),
                )
                .await?;
            let source_id = match src_id_s {
                Some(s) => Some(
                    s.parse::<i64>()
                        .map_err(|_| corrupt(&format!("invalid receipt source_id: {s:?}")))?,
                ),
                None => None,
            };
            Ok(Some(DurableReceipt {
                receipt_key,
                address,
                seq,
                status: decode_ack_status(&st_s, seq, self.admission_level)?,
                cached_outcome,
                source_id,
            }))
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "serializes all Tx2 preconditions, facts, effects, and schedules into one atomic Lua call"
    )]
    fn complete_turn_guarded(
        &self,
        commit: TurnCommit,
        schedule_ops: &[ScheduleOp],
        stream_guard: Option<&StreamRevisionGuard>,
    ) -> impl Future<Output = Result<AckStatus, DurableError>> + Send {
        let schedule_ops = schedule_ops.to_vec();
        let stream_guard = stream_guard.cloned();
        async move {
            validate_stream_guard_facts(stream_guard.as_ref(), &commit.kind)?;
            let now = self.clock.now_ms();
            let expires_at = commit
                .receipt_ttl
                .map(|ttl| now.saturating_add(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX)));

            // Map each unique fact stream_id to a 1-based KEYS slot index.
            let mut stream_slots: BTreeMap<String, usize> = BTreeMap::new();
            let mut ordered_streams: Vec<String> = Vec::new();
            if let TurnCommitKind::Commit { facts, .. } = &commit.kind {
                for f in facts {
                    if !stream_slots.contains_key(&f.stream_id) {
                        ordered_streams.push(f.stream_id.clone());
                        stream_slots.insert(f.stream_id.clone(), ordered_streams.len());
                    }
                }
            }

            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.complete_turn.prepare_invoke();
            inv.key(self.k_pair("actor", &commit.address))
                .key(self.k_pair("inbox_order", &commit.address))
                .key(self.k_pair("inbox_rcpt", &commit.address))
                .key(self.k_pair("inbox_codec", &commit.address))
                .key(self.k_pair("inbox_payload", &commit.address))
                .key(self.k_pair("inbox_retry", &commit.address))
                .key(self.k("inbox_addrs"))
                .key(self.k("rcpt_status"))
                .key(self.k("rcpt_outcome"))
                .key(self.k("rcpt_exp"))
                .key(self.k("domain_ops"))
                .key(self.k("streams_earliest"))
                .key(self.k("streams_latest"))
                .key(self.k_pair("outbox_order", &commit.address))
                .key(self.k_pair("outbox_active", &commit.address))
                .key(self.k_pair("outbox_static", &commit.address))
                .key(self.k_pair("outbox_idem", &commit.address))
                .key(self.k_pair("outbox_status", &commit.address))
                .key(self.k_pair("outbox_epoch", &commit.address))
                .key(self.k_pair("outbox_att", &commit.address))
                .key(self.k_pair("outbox_nrm", &commit.address))
                .key(self.k("outbox_addrs"))
                .key(self.k("sched_data"))
                .key(self.k("sched_active"))
                .key(self.k("sched_gen"))
                .key(self.k("sched_occ"))
                .key(self.k("sched_nrm"))
                .key(self.k("sched_unk"))
                .key(self.k("rcpt_exp_z"));

            for sid in &ordered_streams {
                inv.key(self.k_pair("stream_pos", sid))
                    .key(self.k_pair("stream_ev", sid));
            }

            let (has_sg, sg_sid, sg_exp) = match &stream_guard {
                Some(sg) => ("1", sg.stream_id.as_str(), fmt_u64(sg.expected_revision)),
                None => ("0", "", String::new()),
            };
            let (has_exp, exp20) = match expires_at {
                Some(t) => ("1", fmt_u64(t)),
                None => ("0", String::new()),
            };

            let (
                kind_str,
                schema_ver_s,
                next_snapshot,
                has_out,
                out_bytes,
                has_op,
                op_k,
                op_v,
                fact_args,
                effect_args,
                expected_ack,
            ) = match commit.kind {
                TurnCommitKind::Commit {
                    schema_version,
                    next_snapshot,
                    cached_reply,
                    operation_key,
                    facts,
                    effects,
                } => {
                    let (has_out, out_bytes) = match cached_reply {
                        Some(b) => ("1", b),
                        None => ("0", Vec::new()),
                    };
                    let (has_op, op_k, op_v) = match operation_key {
                        Some((k, v)) => ("1", k, v),
                        None => ("0", String::new(), Vec::new()),
                    };
                    let mut fact_args = Vec::with_capacity(facts.len());
                    for f in facts {
                        let slot = stream_slots[&f.stream_id];
                        let static_ev = StreamEventStatic {
                            stream_id: f.stream_id.clone(),
                            address: commit.address.clone(),
                            turn_seq: commit.expected_seq,
                            schema_version: f.schema_version,
                            payload: f.payload,
                        };
                        let json = encode_json(&static_ev, "stream event")?;
                        fact_args.push((slot, f.stream_id, json));
                    }
                    let mut effect_args = Vec::with_capacity(effects.len());
                    for (index, spec) in effects.into_iter().enumerate() {
                        let member = format_outbox_member(commit.expected_seq, index);
                        let idem = if spec.idempotent { "1" } else { "0" };
                        let static_ob = OutboxStatic {
                            address: commit.address.clone(),
                            seq: commit.expected_seq,
                            index,
                            target: spec.target,
                            payload: spec.payload,
                            idempotent: spec.idempotent,
                        };
                        let json = encode_json(&static_ob, "outbox record")?;
                        effect_args.push((member, json, idem));
                    }
                    (
                        "commit",
                        schema_version.to_string(),
                        next_snapshot,
                        has_out,
                        out_bytes,
                        has_op,
                        op_k,
                        op_v,
                        fact_args,
                        effect_args,
                        AckStatus::Committed {
                            seq: commit.expected_seq,
                        },
                    )
                }
                TurnCommitKind::Reject { cached_rejection } => (
                    "reject",
                    String::from("0"),
                    Vec::new(),
                    "1",
                    cached_rejection,
                    "0",
                    String::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    AckStatus::Rejected {
                        seq: commit.expected_seq,
                    },
                ),
            };

            let mut sched_args = Vec::with_capacity(schedule_ops.len());
            for op in &schedule_ops {
                match op {
                    ScheduleOp::Upsert(spec) => {
                        let static_sched = schedule_spec_to_static(spec);
                        let json = encode_json(&static_sched, "schedule spec")?;
                        sched_args.push((
                            "upsert",
                            spec.schedule_id.clone(),
                            Some(fmt_u64(spec.due_at_ms)),
                            Some(json),
                        ));
                    }
                    ScheduleOp::Cancel { schedule_id } => {
                        sched_args.push(("cancel", schedule_id.clone(), None, None));
                    }
                }
            }

            inv.arg(&commit.address)
                .arg(fmt_u64(commit.expected_seq))
                .arg(fmt_u64(commit.expected_revision))
                .arg(&commit.owner_id)
                .arg(fmt_u64(commit.owner_epoch))
                .arg(has_sg)
                .arg(sg_sid)
                .arg(&sg_exp)
                .arg(kind_str)
                .arg(&schema_ver_s)
                .arg(next_snapshot.as_slice())
                .arg(has_out)
                .arg(out_bytes.as_slice())
                .arg(has_op)
                .arg(&op_k)
                .arg(op_v.as_slice())
                .arg(has_exp)
                .arg(&exp20)
                .arg(fact_args.len())
                .arg(effect_args.len())
                .arg(sched_args.len());

            for (slot, sid, json) in &fact_args {
                inv.arg(*slot).arg(sid).arg(json.as_slice());
            }
            for (member, json, idem) in &effect_args {
                inv.arg(member).arg(json.as_slice()).arg(*idem);
            }
            for (op, sid, due_opt, json_opt) in &sched_args {
                inv.arg(*op).arg(sid);
                if let (Some(due), Some(json)) = (due_opt, json_opt) {
                    inv.arg(due).arg(json.as_slice());
                }
            }

            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "complete_turn")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty complete_turn"))?,
                "complete_turn tag",
            )?;
            match tag.as_str() {
                "OK" => Ok(expected_ack),
                "ERR_STALE" => Err(DurableError::StaleOwner),
                "ERR_SEQ" => Err(DurableError::SequenceMismatch),
                "ERR_DUP_OP" => Err(DurableError::DuplicateOperationKey),
                "ERR_STREAM_REV" => {
                    let actual = parse_u64_str(&expect_string(
                        items.get(1).ok_or_else(|| corrupt("missing actual rev"))?,
                        "actual_rev",
                    )?)?;
                    let expected = stream_guard.map_or(0, |sg| sg.expected_revision);
                    Err(DurableError::StreamRevisionConflict { expected, actual })
                }
                other => Err(corrupt(&format!("unknown complete_turn tag: {other}"))),
            }
        }
    }

    fn record_turn_failure(
        &self,
        failure: &TurnFailure<'_>,
    ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send {
        let address = failure.address.to_owned();
        let expected_seq = failure.expected_seq;
        let owner_id = failure.owner_id.to_owned();
        let owner_epoch = failure.owner_epoch;
        let safe_cause: String = failure.safe_cause.chars().take(256).collect();
        let backoff = failure.backoff;
        let max_attempts = failure.max_attempts.max(1);
        async move {
            let add = u64::try_from(backoff.as_millis()).unwrap_or(u64::MAX);
            let next_retry = self.clock.now_ms().saturating_add(add);
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.record_turn_failure.prepare_invoke();
            inv.key(self.k_pair("actor", &address))
                .key(self.k_pair("inbox_order", &address))
                .key(self.k_pair("inbox_rcpt", &address))
                .key(self.k_pair("inbox_codec", &address))
                .key(self.k_pair("inbox_payload", &address))
                .key(self.k_pair("inbox_retry", &address))
                .arg(fmt_u64(expected_seq))
                .arg(&owner_id)
                .arg(fmt_u64(owner_epoch))
                .arg(&safe_cause)
                .arg(fmt_u64(next_retry))
                .arg(max_attempts);
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "record_turn_failure")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty record_turn_failure"))?,
                "tag",
            )?;
            match tag.as_str() {
                "OK" => decode_inbox_entry(&address, &items[1..]),
                "ERR_STALE" => Err(DurableError::StaleOwner),
                "ERR_SEQ" => Err(DurableError::SequenceMismatch),
                other => Err(corrupt(&format!(
                    "unknown record_turn_failure tag: {other}"
                ))),
            }
        }
    }

    fn manual_retry_head(
        &self,
        address: &str,
        authorized: bool,
    ) -> impl Future<Output = Result<InboxEntry, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            if !authorized {
                return Err(DurableError::Unauthorized);
            }
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.manual_retry_head.prepare_invoke();
            inv.key(self.k_pair("inbox_order", &address))
                .key(self.k_pair("inbox_rcpt", &address))
                .key(self.k_pair("inbox_codec", &address))
                .key(self.k_pair("inbox_payload", &address))
                .key(self.k_pair("inbox_retry", &address));
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "manual_retry_head")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty manual_retry_head"))?,
                "tag",
            )?;
            match tag.as_str() {
                "OK" => decode_inbox_entry(&address, &items[1..]),
                "ERR_NOT_FOUND" => Err(DurableError::NotFound),
                other => Err(corrupt(&format!("unknown manual_retry_head tag: {other}"))),
            }
        }
    }

    fn claim_next_effect(
        &self,
        address: &str,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<Option<OutboxRecord>, DurableError>> + Send {
        let address = address.to_owned();
        let owner_id = owner_id.to_owned();
        async move {
            let now = self.clock.now_ms();
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.claim_next_effect.prepare_invoke();
            inv.key(self.k_pair("actor", &address))
                .key(self.k_pair("outbox_active", &address))
                .key(self.k_pair("outbox_static", &address))
                .key(self.k_pair("outbox_idem", &address))
                .key(self.k_pair("outbox_status", &address))
                .key(self.k_pair("outbox_owner", &address))
                .key(self.k_pair("outbox_epoch", &address))
                .key(self.k_pair("outbox_att", &address))
                .key(self.k_pair("outbox_nrm", &address))
                .key(self.k_pair("outbox_err", &address))
                .arg(&owner_id)
                .arg(fmt_u64(owner_epoch))
                .arg(fmt_u64(now));
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "claim_next_effect")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty claim_next_effect"))?,
                "tag",
            )?;
            match tag.as_str() {
                "ERR_STALE" => Err(DurableError::StaleOwner),
                "NONE" => Ok(None),
                "BLOCKED" => {
                    let member = expect_string(
                        items
                            .get(1)
                            .ok_or_else(|| corrupt("missing blocked member"))?,
                        "member",
                    )?;
                    let (seq, index) = parse_outbox_member(&member)?;
                    Err(DurableError::BlockedByUnknown(DurableEffectId {
                        address,
                        seq,
                        index,
                    }))
                }
                "CLAIMED" => {
                    if items.len() != 8 {
                        return Err(corrupt("unexpected CLAIMED reply length"));
                    }
                    let static_ob: OutboxStatic =
                        decode_json(&expect_bytes(&items[1], "outbox_static")?, "outbox")?;
                    let claim_owner = Some(expect_string(&items[2], "claim_owner")?);
                    let claim_epoch = parse_u64_str(&expect_string(&items[3], "claim_epoch")?)?;
                    let attempts = parse_u32_str(&expect_string(&items[4], "attempts")?)?;
                    let next_retry_ms = parse_u64_str(&expect_string(&items[5], "next_retry_ms")?)?;
                    let has_err = expect_string(&items[6], "has_err")? == "1";
                    let last_error = if has_err {
                        Some(expect_string(&items[7], "last_error")?)
                    } else {
                        None
                    };
                    Ok(Some(OutboxRecord {
                        id: DurableEffectId {
                            address: static_ob.address,
                            seq: static_ob.seq,
                            index: static_ob.index,
                        },
                        target: static_ob.target,
                        payload: static_ob.payload,
                        idempotent: static_ob.idempotent,
                        status: EffectStatus::Claimed,
                        claim_owner,
                        claim_epoch,
                        attempts,
                        next_retry_ms,
                        last_error,
                    }))
                }
                other => Err(corrupt(&format!("unknown claim_next_effect tag: {other}"))),
            }
        }
    }

    fn mark_effect_delivered(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let id = id.clone();
        let owner_id = owner_id.to_owned();
        async move {
            let member = format_outbox_member(id.seq, id.index);
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.mark_effect_delivered.prepare_invoke();
            inv.key(self.k_pair("actor", &id.address))
                .key(self.k_pair("outbox_active", &id.address))
                .key(self.k_pair("outbox_status", &id.address))
                .key(self.k_pair("outbox_epoch", &id.address))
                .key(self.k_pair("outbox_err", &id.address))
                .key(self.k("outbox_addrs"))
                .key(self.k("outbox_failed_cnt"))
                .key(self.k("outbox_delivered_addrs"))
                .arg(&member)
                .arg(&owner_id)
                .arg(fmt_u64(owner_epoch))
                .arg(&id.address);
            let ok: i64 = self
                .kv
                .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                .await?;
            if ok == 1 {
                Ok(())
            } else {
                Err(DurableError::StaleOwner)
            }
        }
    }

    fn mark_effect_unknown(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let id = id.clone();
        let owner_id = owner_id.to_owned();
        let safe_cause: String = safe_cause.chars().take(256).collect();
        async move {
            let member = format_outbox_member(id.seq, id.index);
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.mark_effect_unknown.prepare_invoke();
            inv.key(self.k_pair("actor", &id.address))
                .key(self.k_pair("outbox_status", &id.address))
                .key(self.k_pair("outbox_epoch", &id.address))
                .key(self.k_pair("outbox_err", &id.address))
                .arg(&member)
                .arg(&owner_id)
                .arg(fmt_u64(owner_epoch))
                .arg(&safe_cause);
            let ok: i64 = self
                .kv
                .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                .await?;
            if ok == 1 {
                Ok(())
            } else {
                Err(DurableError::StaleOwner)
            }
        }
    }

    fn mark_effect_retry_or_fail(
        &self,
        id: &DurableEffectId,
        owner_id: &str,
        owner_epoch: u64,
        safe_cause: &str,
        retry_after: Option<Duration>,
        max_attempts: u32,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
        let id = id.clone();
        let owner_id = owner_id.to_owned();
        let safe_cause: String = safe_cause.chars().take(256).collect();
        let max_attempts = max_attempts.max(1);
        async move {
            let now = self.clock.now_ms();
            let (has_retry, retry_at20) = match retry_after {
                Some(d) => {
                    let add = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
                    ("1", fmt_u64(now.saturating_add(add)))
                }
                None => ("0", String::from(ZERO20)),
            };
            let member = format_outbox_member(id.seq, id.index);
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.mark_effect_retry_or_fail.prepare_invoke();
            inv.key(self.k_pair("actor", &id.address))
                .key(self.k_pair("outbox_active", &id.address))
                .key(self.k_pair("outbox_status", &id.address))
                .key(self.k_pair("outbox_epoch", &id.address))
                .key(self.k_pair("outbox_att", &id.address))
                .key(self.k_pair("outbox_nrm", &id.address))
                .key(self.k_pair("outbox_err", &id.address))
                .key(self.k("outbox_failed_cnt"))
                .arg(&member)
                .arg(&owner_id)
                .arg(fmt_u64(owner_epoch))
                .arg(&safe_cause)
                .arg(has_retry)
                .arg(&retry_at20)
                .arg(max_attempts)
                .arg(&id.address);
            let reply: String = self
                .kv
                .run_cmd(cg, inv.invoke_async::<String>(&mut conn))
                .await?;
            match reply.as_str() {
                "ERR_STALE" => Err(DurableError::StaleOwner),
                "pending" => Ok(EffectStatus::Pending),
                "failed" => Ok(EffectStatus::Failed),
                other => Err(corrupt(&format!(
                    "unknown mark_effect_retry_or_fail reply: {other}"
                ))),
            }
        }
    }

    fn reconcile_unknown(
        &self,
        id: &DurableEffectId,
        action: ReconcileAction,
        authorized: bool,
    ) -> impl Future<Output = Result<EffectStatus, DurableError>> + Send {
        let id = id.clone();
        async move {
            if !authorized {
                return Err(DurableError::Unauthorized);
            }
            let (next_status, status_str) = match action {
                ReconcileAction::ConfirmDelivered => (EffectStatus::Delivered, "delivered"),
                ReconcileAction::RequeuePending => (EffectStatus::Pending, "pending"),
                ReconcileAction::MarkFailed => (EffectStatus::Failed, "failed"),
            };
            let member = format_outbox_member(id.seq, id.index);
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.reconcile_unknown.prepare_invoke();
            inv.key(self.k_pair("outbox_active", &id.address))
                .key(self.k_pair("outbox_status", &id.address))
                .key(self.k_pair("outbox_nrm", &id.address))
                .key(self.k("outbox_addrs"))
                .key(self.k("outbox_failed_cnt"))
                .key(self.k("outbox_delivered_addrs"))
                .arg(&member)
                .arg(status_str)
                .arg(&id.address);
            let ok: i64 = self
                .kv
                .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                .await?;
            if ok == 1 {
                Ok(next_status)
            } else {
                Err(DurableError::NotFound)
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "reconstructs ordered outbox records from parallel Redis hash fields"
    )]
    fn outbox_for(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Vec<OutboxRecord>, DurableError>> + Send {
        let address = address.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let members: Vec<String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("ZRANGE")
                        .arg(self.k_pair("outbox_order", &address))
                        .arg(0)
                        .arg(-1)
                        .query_async(&mut conn),
                )
                .await?;
            if members.is_empty() {
                return Ok(Vec::new());
            }
            let statics: BTreeMap<String, Vec<u8>> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_static", &address))
                        .query_async(&mut conn),
                )
                .await?;
            let statuses: BTreeMap<String, String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_status", &address))
                        .query_async(&mut conn),
                )
                .await?;
            let owners: BTreeMap<String, String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_owner", &address))
                        .query_async(&mut conn),
                )
                .await?;
            let epochs: BTreeMap<String, String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_epoch", &address))
                        .query_async(&mut conn),
                )
                .await?;
            let attempts_map: BTreeMap<String, String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_att", &address))
                        .query_async(&mut conn),
                )
                .await?;
            let nrms: BTreeMap<String, String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_nrm", &address))
                        .query_async(&mut conn),
                )
                .await?;
            let errs: BTreeMap<String, String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGETALL")
                        .arg(self.k_pair("outbox_err", &address))
                        .query_async(&mut conn),
                )
                .await?;

            let mut out = Vec::with_capacity(members.len());
            for m in members {
                let Some(raw_static) = statics.get(&m) else {
                    continue;
                };
                let static_ob: OutboxStatic = decode_json(raw_static, "outbox_static")?;
                let status =
                    decode_effect_status(statuses.get(&m).map_or("pending", String::as_str))?;
                out.push(OutboxRecord {
                    id: DurableEffectId {
                        address: static_ob.address,
                        seq: static_ob.seq,
                        index: static_ob.index,
                    },
                    target: static_ob.target,
                    payload: static_ob.payload,
                    idempotent: static_ob.idempotent,
                    status,
                    claim_owner: owners.get(&m).cloned(),
                    claim_epoch: parse_u64_opt(epochs.get(&m).map(String::as_str))?,
                    attempts: parse_u32_opt(attempts_map.get(&m).map(String::as_str))?,
                    next_retry_ms: parse_u64_opt(nrms.get(&m).map(String::as_str))?,
                    last_error: errs.get(&m).cloned(),
                });
            }
            Ok(out)
        }
    }

    fn confirm_source_offset(
        &self,
        source_stream: &str,
        confirmed_offset: i64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let source_stream = source_stream.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.confirm_source_offset.prepare_invoke();
            inv.key(self.k("source_offsets"))
                .key(self.k("source_offsets_ord"))
                .arg(&source_stream)
                .arg(confirmed_offset.to_string())
                .arg(fmt_i64_ord(confirmed_offset));
            let _: i64 = self
                .kv
                .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                .await?;
            Ok(())
        }
    }

    fn confirmed_source_offset(
        &self,
        source_stream: &str,
    ) -> impl Future<Output = Result<i64, DurableError>> + Send {
        let source_stream = source_stream.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let raw: Option<String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("source_offsets"))
                        .arg(&source_stream)
                        .query_async(&mut conn),
                )
                .await?;
            match raw {
                Some(s) => s
                    .parse::<i64>()
                    .map_err(|_| corrupt(&format!("invalid source_offset: {s:?}"))),
                None => Ok(0),
            }
        }
    }

    async fn prune_completed_receipts(&self) -> Result<usize, DurableError> {
        let now20 = fmt_u64(self.clock.now_ms());
        let mut total_removed = 0_usize;
        let mut cursor = String::from("-");
        loop {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.prune_receipts.prepare_invoke();
            inv.key(self.k("rcpt_addr"))
                .key(self.k("rcpt_seq"))
                .key(self.k("rcpt_payload"))
                .key(self.k("rcpt_status"))
                .key(self.k("rcpt_outcome"))
                .key(self.k("rcpt_src_stream"))
                .key(self.k("rcpt_src_id"))
                .key(self.k("rcpt_src_id_ord"))
                .key(self.k("rcpt_exp"))
                .key(self.k("source_offsets_ord"))
                .key(self.k("rcpt_exp_z"))
                .arg(&now20)
                .arg(&cursor)
                .arg(RECEIPT_PRUNE_BATCH);
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "prune_receipts")?;
            if items.len() != 2 {
                return Err(corrupt("unexpected prune_receipts reply length"));
            }
            let removed =
                usize::try_from(parse_u64_str(&expect_string(&items[0], "removed")?)?).unwrap_or(0);
            total_removed = total_removed.saturating_add(removed);
            let next_cursor = expect_string(&items[1], "next_cursor")?;
            if next_cursor.is_empty() {
                break;
            }
            cursor = next_cursor;
        }
        Ok(total_removed)
    }

    async fn prune_delivered_outbox(&self, limit: usize) -> Result<usize, DurableError> {
        if limit == 0 {
            return Ok(0);
        }
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut addrs: Vec<String> = self
            .kv
            .run_cmd(
                cg,
                cmd("SMEMBERS")
                    .arg(self.k("outbox_delivered_addrs"))
                    .query_async(&mut conn),
            )
            .await?;
        addrs.sort();
        let mut remaining = limit;
        let mut total = 0_usize;
        for addr in addrs {
            if remaining == 0 {
                break;
            }
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.prune_delivered_outbox_addr.prepare_invoke();
            inv.key(self.k_pair("outbox_order", &addr))
                .key(self.k_pair("outbox_active", &addr))
                .key(self.k_pair("outbox_static", &addr))
                .key(self.k_pair("outbox_idem", &addr))
                .key(self.k_pair("outbox_status", &addr))
                .key(self.k_pair("outbox_owner", &addr))
                .key(self.k_pair("outbox_epoch", &addr))
                .key(self.k_pair("outbox_att", &addr))
                .key(self.k_pair("outbox_nrm", &addr))
                .key(self.k_pair("outbox_err", &addr))
                .key(self.k("outbox_addrs"))
                .key(self.k("outbox_delivered_addrs"))
                .arg(&addr)
                .arg(remaining);
            let removed_i64: i64 = self
                .kv
                .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                .await?;
            let removed = usize::try_from(removed_i64).unwrap_or(0);
            total = total.saturating_add(removed);
            remaining = remaining.saturating_sub(removed);
        }
        Ok(total)
    }

    async fn prune_domain_operations(&self, limit: usize) -> Result<usize, DurableError> {
        if limit == 0 {
            return Ok(0);
        }
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut inv = self.scripts.prune_domain_ops.prepare_invoke();
        inv.key(self.k("domain_ops")).arg(limit);
        let removed: i64 = self
            .kv
            .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
            .await?;
        Ok(usize::try_from(removed).unwrap_or(0))
    }

    async fn prune_inactive_schedules(&self, limit: usize) -> Result<usize, DurableError> {
        if limit == 0 {
            return Ok(0);
        }
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut inv = self.scripts.prune_inactive_schedules.prepare_invoke();
        inv.key(self.k("sched_data"))
            .key(self.k("sched_active"))
            .key(self.k("sched_gen"))
            .key(self.k("sched_occ"))
            .key(self.k("sched_nrm"))
            .key(self.k("sched_unk"))
            .arg(limit);
        let removed: i64 = self
            .kv
            .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
            .await?;
        Ok(usize::try_from(removed).unwrap_or(0))
    }

    fn register_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        max_in_flight: usize,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        let cap = max_in_flight.max(1);
        async move {
            let sub_key = encode_sub_key(&sub_id, &stream_id)?;
            let meta = encode_json(
                &StoredSubMeta {
                    sub_id,
                    stream_id: stream_id.clone(),
                    max_in_flight: cap,
                },
                "subscription meta",
            )?;
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.register_sub.prepare_invoke();
            inv.key(self.k("subs_meta"))
                .key(self.k("sub_acked"))
                .key(self.k("sub_max"))
                .key(self.k_pair("subs_by_stream", &stream_id))
                .arg(&sub_key)
                .arg(meta.as_slice())
                .arg(cap);
            let acked_s: String = self
                .kv
                .run_cmd(cg, inv.invoke_async::<String>(&mut conn))
                .await?;
            parse_u64_str(&acked_s)
        }
    }

    fn poll_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            let sub_key = encode_sub_key(&sub_id, &stream_id)?;
            match self
                .poll_or_read_inner("sub", &sub_key, &stream_id, 0, limit.max(1))
                .await?
            {
                RawStreamRead::Gap { report, checkpoint } => {
                    Ok(SubscriptionPoll::Gap { report, checkpoint })
                }
                RawStreamRead::Events { events } => Ok(SubscriptionPoll::Events(events)),
            }
        }
    }

    fn ack_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        position: u64,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            let sub_key = encode_sub_key(&sub_id, &stream_id)?;
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.update_sub_ack.prepare_invoke();
            inv.key(self.k("sub_acked"))
                .key(self.k_pair("sub_deliv", &sub_key))
                .key(self.k_pair("sub_ackbuf", &sub_key))
                .arg(&sub_key)
                .arg(fmt_u64(position))
                .arg("0");
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "ack_subscription")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty ack_subscription"))?,
                "tag",
            )?;
            if tag == "ERR_NOT_FOUND" {
                return Err(DurableError::NotFound);
            }
            parse_u64_str(&expect_string(
                items.get(1).ok_or_else(|| corrupt("missing acked"))?,
                "acked",
            )?)
        }
    }

    fn resync_subscription(
        &self,
        sub_id: &str,
        stream_id: &str,
        checkpoint_pos: u64,
    ) -> impl Future<Output = Result<(), DurableError>> + Send {
        let sub_id = sub_id.to_owned();
        let stream_id = stream_id.to_owned();
        async move {
            let sub_key = encode_sub_key(&sub_id, &stream_id)?;
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.update_sub_ack.prepare_invoke();
            inv.key(self.k("sub_acked"))
                .key(self.k_pair("sub_deliv", &sub_key))
                .key(self.k_pair("sub_ackbuf", &sub_key))
                .arg(&sub_key)
                .arg(fmt_u64(checkpoint_pos))
                .arg("1");
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "resync_subscription")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty resync_subscription"))?,
                "tag",
            )?;
            if tag == "ERR_NOT_FOUND" {
                return Err(DurableError::NotFound);
            }
            Ok(())
        }
    }

    fn read_stream_after(
        &self,
        stream_id: &str,
        after_pos: u64,
        limit: usize,
    ) -> impl Future<Output = Result<SubscriptionPoll, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            match self
                .poll_or_read_inner("raw", "", &stream_id, after_pos, limit.max(1))
                .await?
            {
                RawStreamRead::Events { events } => Ok(SubscriptionPoll::Events(events)),
                RawStreamRead::Gap { report, checkpoint } => {
                    Ok(SubscriptionPoll::Gap { report, checkpoint })
                }
            }
        }
    }

    fn stream_revision(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<u64, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let raw: Option<String> = self
                .kv
                .run_cmd(
                    cg,
                    cmd("HGET")
                        .arg(self.k("streams_latest"))
                        .arg(&stream_id)
                        .query_async(&mut conn),
                )
                .await?;
            parse_u64_opt(raw.as_deref())
        }
    }

    fn install_staging_checkpoint(
        &self,
        stream_id: &str,
        position: u64,
        schema_version: u32,
        snapshot: Vec<u8>,
    ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let crc32 =
                VerifiedCheckpoint::compute_crc32(&stream_id, position, schema_version, &snapshot);
            let body = CheckpointBody {
                stream_id: stream_id.clone(),
                position,
                schema_version,
                snapshot: snapshot.clone(),
                crc32,
            };
            let body_json = encode_json(&body, "checkpoint body")?;
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.stage_checkpoint.prepare_invoke();
            inv.key(self.k("streams_ckpt_gen"))
                .key(self.k_pair("stream_ckpt", &stream_id))
                .key(self.k_pair("stream_ckpt_state", &stream_id))
                .key(self.k_pair("stream_ckpt_pos", &stream_id))
                .arg(&stream_id)
                .arg(fmt_u64(position))
                .arg(body_json.as_slice());
            let gen_s: String = self
                .kv
                .run_cmd(cg, inv.invoke_async::<String>(&mut conn))
                .await?;
            let generation = parse_u64_str(&gen_s)?;
            Ok(VerifiedCheckpoint {
                stream_id,
                generation,
                position,
                schema_version,
                snapshot,
                crc32,
                state: CheckpointState::Staging,
            })
        }
    }

    fn verify_and_promote_checkpoint<F>(
        &self,
        stream_id: &str,
        generation: u64,
        verify_snapshot: F,
    ) -> impl Future<Output = Result<VerifiedCheckpoint, DurableError>> + Send
    where
        F: Fn(u32, &[u8]) -> Result<(), String> + Send,
    {
        let stream_id = stream_id.to_owned();
        async move {
            let snap = self.load_replay_snapshot_inner(&stream_id).await?;
            let staged = snap
                .checkpoints
                .iter()
                .find(|cp| cp.generation == generation)
                .cloned()
                .ok_or(DurableError::NotFound)?;
            let active_pos = snap
                .checkpoints
                .iter()
                .filter(|cp| cp.state == CheckpointState::Active)
                .map(|cp| cp.position)
                .max();
            validate_checkpoint_promotion(&staged, active_pos, snap.latest_pos)?;
            verify_snapshot(staged.schema_version, &staged.snapshot)
                .map_err(DurableError::CheckpointInvalid)?;

            // Atomically re-verify state, monotonicity, and suffix continuity in Lua and promote.
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.promote_checkpoint.prepare_invoke();
            inv.key(self.k("streams_latest"))
                .key(self.k_pair("stream_pos", &stream_id))
                .key(self.k_pair("stream_ckpt", &stream_id))
                .key(self.k_pair("stream_ckpt_state", &stream_id))
                .key(self.k_pair("stream_ckpt_pos", &stream_id))
                .arg(&stream_id)
                .arg(fmt_u64(generation))
                .arg(fmt_u64(staged.position));
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let items = expect_array(raw, "promote_checkpoint")?;
            let tag = expect_string(
                items
                    .first()
                    .ok_or_else(|| corrupt("empty promote_checkpoint"))?,
                "tag",
            )?;
            match tag.as_str() {
                "OK" => Ok(VerifiedCheckpoint {
                    state: CheckpointState::Active,
                    ..staged
                }),
                "ERR_NOT_FOUND" => Err(DurableError::NotFound),
                "ERR_NOT_STAGING" => Err(DurableError::CheckpointInvalid(format!(
                    "checkpoint generation {generation} is not in Staging state"
                ))),
                "ERR_EXCEEDS" => Err(DurableError::CheckpointInvalid(format!(
                    "checkpoint position {} exceeds stream latest",
                    staged.position
                ))),
                "ERR_REGRESS" => Err(DurableError::CheckpointInvalid(format!(
                    "checkpoint position {} regresses below active checkpoint position",
                    staged.position
                ))),
                "ERR_SUFFIX_GAP" | "ERR_SUFFIX_INCOMPLETE" => Err(DurableError::CheckpointInvalid(
                    String::from("suffix gap or incomplete suffix before checkpoint promotion"),
                )),
                other => Err(corrupt(&format!("unknown promote_checkpoint tag: {other}"))),
            }
        }
    }

    fn prune_stream_with_policy(
        &self,
        stream_id: &str,
        retain_from_pos: u64,
        policy: RetentionPolicy,
    ) -> impl Future<Output = Result<CompactionReport, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let batch_limit = policy.prune_batch_size.max(1);
            let mut total_pruned = 0usize;
            let mut any_retained_audit = false;
            let mut any_retained_subs = false;

            let (has_audit, audit_floor20) = match policy.audit_retain_from {
                Some(floor) => ("1", fmt_u64(floor)),
                None => ("0", String::from(ZERO20)),
            };
            let block_subs = if policy.subscriber_mode == SubscriberRetentionMode::BlockActive {
                "1"
            } else {
                "0"
            };

            loop {
                let snap = self.load_replay_snapshot_inner(&stream_id).await?;
                if snap.latest_pos == 0 && snap.earliest_pos == 0 && snap.checkpoints.is_empty() {
                    return Err(DurableError::NotFound);
                }
                let active_cp = snap
                    .checkpoints
                    .iter()
                    .filter(|cp| cp.state == CheckpointState::Active)
                    .max_by_key(|cp| cp.generation)
                    .cloned()
                    .ok_or_else(|| {
                        DurableError::CheckpointInvalid(String::from(
                            "cannot prune stream before a verified active checkpoint is installed",
                        ))
                    })?;
                if !active_cp.verify_integrity() {
                    return Err(DurableError::CheckpointInvalid(String::from(
                        "active checkpoint CRC32 integrity failed before prune",
                    )));
                }

                let (cg, mut conn) = self.kv.get_connection().await?;
                let mut inv = self.scripts.prune_batch.prepare_invoke();
                inv.key(self.k("streams_earliest"))
                    .key(self.k_pair("stream_pos", &stream_id))
                    .key(self.k_pair("stream_ev", &stream_id))
                    .key(self.k_pair("stream_ckpt_state", &stream_id))
                    .key(self.k_pair("subs_by_stream", &stream_id))
                    .key(self.k("sub_acked"))
                    .arg(&stream_id)
                    .arg(fmt_u64(active_cp.generation))
                    .arg(fmt_u64(active_cp.position))
                    .arg(fmt_u64(retain_from_pos))
                    .arg(has_audit)
                    .arg(&audit_floor20)
                    .arg(block_subs)
                    .arg(batch_limit);
                let raw: RedisValue = self
                    .kv
                    .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                    .await?;
                let items = expect_array(raw, "prune_batch")?;
                let tag = expect_string(
                    items.first().ok_or_else(|| corrupt("empty prune_batch"))?,
                    "tag",
                )?;
                if tag == "RETRY_CKPT" {
                    continue;
                }
                if items.len() != 5 {
                    return Err(corrupt("unexpected prune_batch reply length"));
                }
                let pruned = usize::try_from(parse_u64_str(&expect_string(&items[1], "pruned")?)?)
                    .unwrap_or(0);
                let earliest_pos = parse_u64_str(&expect_string(&items[2], "earliest")?)?;
                any_retained_audit |= expect_string(&items[3], "retained_audit")? == "1";
                any_retained_subs |= expect_string(&items[4], "retained_subs")? == "1";
                total_pruned = total_pruned.saturating_add(pruned);
                if tag == "DONE" {
                    return Ok(CompactionReport {
                        checkpoint_generation: active_cp.generation,
                        checkpoint_position: active_cp.position,
                        pruned_events: total_pruned,
                        earliest_pos,
                        retained_by_audit: any_retained_audit,
                        retained_by_subscribers: any_retained_subs,
                    });
                }
            }
        }
    }

    fn load_checkpoints(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<Vec<VerifiedCheckpoint>, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.load_checkpoints.prepare_invoke();
            inv.key(self.k_pair("stream_ckpt", &stream_id))
                .key(self.k_pair("stream_ckpt_state", &stream_id));
            let raw: RedisValue = self
                .kv
                .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                .await?;
            let ckpts_arr = expect_array(raw, "load_checkpoints")?;
            decode_checkpoints_triples(&ckpts_arr)
        }
    }

    fn load_stream_range(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<(u64, u64, Vec<StreamEvent>), DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move {
            let snap = self.load_replay_snapshot_inner(&stream_id).await?;
            Ok((snap.earliest_pos, snap.latest_pos, snap.events))
        }
    }

    fn load_replay_snapshot(
        &self,
        stream_id: &str,
    ) -> impl Future<Output = Result<ReplaySnapshot, DurableError>> + Send {
        let stream_id = stream_id.to_owned();
        async move { self.load_replay_snapshot_inner(&stream_id).await }
    }

    fn upsert_schedule(
        &self,
        spec: &ScheduleSpec,
    ) -> impl Future<Output = Result<ScheduleRecord, DurableError>> + Send {
        let spec = spec.clone();
        async move {
            let static_sched = schedule_spec_to_static(&spec);
            let json = encode_json(&static_sched, "schedule spec")?;
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.upsert_schedule.prepare_invoke();
            inv.key(self.k("sched_data"))
                .key(self.k("sched_active"))
                .key(self.k("sched_gen"))
                .key(self.k("sched_occ"))
                .key(self.k("sched_nrm"))
                .key(self.k("sched_unk"))
                .arg(&spec.schedule_id)
                .arg(fmt_u64(spec.due_at_ms))
                .arg(json.as_slice());
            let gen_s: String = self
                .kv
                .run_cmd(cg, inv.invoke_async::<String>(&mut conn))
                .await?;
            let generation = parse_u64_str(&gen_s)?;
            Ok(ScheduleRecord {
                schedule_id: spec.schedule_id,
                generation,
                occurrence_seq: 0,
                target_address: spec.target_address,
                handler_name: spec.handler_name,
                codec: spec.codec,
                payload: spec.payload,
                next_run_ms: spec.due_at_ms,
                recurrence: spec.recurrence,
                late_policy: spec.late_policy,
                missed_policy: spec.missed_policy,
                inbox_capacity: spec.inbox_capacity.max(1),
                active: true,
                unknown_handler_preserved: false,
            })
        }
    }

    fn cancel_schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<bool, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            let (cg, mut conn) = self.kv.get_connection().await?;
            let removed: i64 = self
                .kv
                .run_cmd(
                    cg,
                    cmd("SREM")
                        .arg(self.k("sched_active"))
                        .arg(&schedule_id)
                        .query_async(&mut conn),
                )
                .await?;
            Ok(removed > 0)
        }
    }

    fn schedule(
        &self,
        schedule_id: &str,
    ) -> impl Future<Output = Result<Option<ScheduleRecord>, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move { self.load_schedule_inner(&schedule_id).await }
    }

    async fn list_pending_schedules(&self) -> Result<Vec<ScheduleRecord>, DurableError> {
        let (cg, mut conn) = self.kv.get_connection().await?;
        let mut inv = self.scripts.list_pending_schedules.prepare_invoke();
        inv.key(self.k("sched_data"))
            .key(self.k("sched_active"))
            .key(self.k("sched_gen"))
            .key(self.k("sched_occ"))
            .key(self.k("sched_nrm"))
            .key(self.k("sched_unk"));
        let raw: RedisValue = self
            .kv
            .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
            .await?;
        let items = expect_array(raw, "list_pending_schedules")?;
        let (chunks, rem) = items.as_chunks::<6>();
        if !rem.is_empty() {
            return Err(corrupt("invalid schedule tuple length"));
        }
        let mut records = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let rec = decode_schedule_tuple(chunk)?;
            if rec.active {
                records.push(rec);
            }
        }
        records.sort_by(|a, b| {
            a.next_run_ms
                .cmp(&b.next_run_ms)
                .then_with(|| a.schedule_id.cmp(&b.schedule_id))
        });
        Ok(records)
    }

    fn claim_due_s4(
        &self,
        schedule_id: &str,
        expected_generation: u64,
        expected_next_run_ms: u64,
    ) -> impl Future<Output = Result<Vec<DueOccurrence>, DurableError>> + Send {
        let schedule_id = schedule_id.to_owned();
        async move {
            let now = self.clock.now_ms();
            let Some(rec) = self.load_schedule_inner(&schedule_id).await? else {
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
            let (cg, mut conn) = self.kv.get_connection().await?;
            let mut inv = self.scripts.claim_due_s4.prepare_invoke();
            inv.key(self.k("sched_active"))
                .key(self.k("sched_gen"))
                .key(self.k("sched_occ"))
                .key(self.k("sched_nrm"))
                .key(self.k("sched_unk"))
                .arg(&schedule_id)
                .arg(fmt_u64(expected_generation))
                .arg(fmt_u64(expected_next_run_ms))
                .arg(fmt_u64(rec.occurrence_seq))
                .arg(fmt_u64(plan.next_occurrence_seq))
                .arg(fmt_u64(plan.next_run_ms))
                .arg(if plan.next_active { "1" } else { "0" });
            let won: i64 = self
                .kv
                .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                .await?;
            if won == 1 {
                Ok(plan.occurrences)
            } else {
                Ok(Vec::new())
            }
        }
    }

    fn admit_due_msg5(
        &self,
        known_handlers: Option<&BTreeSet<String>>,
    ) -> impl Future<Output = Result<AdmitDueReport, DurableError>> + Send {
        let known = known_handlers.cloned();
        async move {
            let now = self.clock.now_ms();
            let pending = self.list_pending_schedules().await?;
            let mut report = AdmitDueReport::default();

            for rec in pending {
                if rec.next_run_ms > now {
                    continue;
                }
                if let Some(ref known_set) = known
                    && !known_set.contains(&rec.handler_name)
                {
                    let (cg, mut conn) = self.kv.get_connection().await?;
                    let mut inv = self.scripts.mark_sched_unknown.prepare_invoke();
                    inv.key(self.k("sched_active"))
                        .key(self.k("sched_gen"))
                        .key(self.k("sched_nrm"))
                        .key(self.k("sched_unk"))
                        .arg(&rec.schedule_id)
                        .arg(fmt_u64(rec.generation))
                        .arg(fmt_u64(rec.next_run_ms));
                    let _: i64 = self
                        .kv
                        .run_cmd(cg, inv.invoke_async::<i64>(&mut conn))
                        .await?;
                    continue;
                }

                let Some(plan) = compute_advance_plan(&rec, now) else {
                    continue;
                };
                let mut encoded_envelopes = Vec::with_capacity(plan.occurrences.len());
                for occ in &plan.occurrences {
                    encoded_envelopes
                        .push(ScheduledCommandEnvelope::from_occurrence(occ).encode_bytes()?);
                }

                let (cg, mut conn) = self.kv.get_connection().await?;
                let mut inv = self.scripts.admit_due_one.prepare_invoke();
                inv.key(self.k("sched_active"))
                    .key(self.k("sched_gen"))
                    .key(self.k("sched_occ"))
                    .key(self.k("sched_nrm"))
                    .key(self.k("sched_unk"))
                    .key(self.k_pair("actor", &rec.target_address))
                    .key(self.k_pair("inbox_order", &rec.target_address))
                    .key(self.k_pair("inbox_rcpt", &rec.target_address))
                    .key(self.k_pair("inbox_codec", &rec.target_address))
                    .key(self.k_pair("inbox_payload", &rec.target_address))
                    .key(self.k("inbox_addrs"))
                    .key(self.k("rcpt_addr"))
                    .key(self.k("rcpt_seq"))
                    .key(self.k("rcpt_payload"))
                    .key(self.k("rcpt_status"))
                    .arg(&rec.schedule_id)
                    .arg(fmt_u64(rec.generation))
                    .arg(fmt_u64(rec.next_run_ms))
                    .arg(fmt_u64(rec.occurrence_seq))
                    .arg(fmt_u64(plan.next_occurrence_seq))
                    .arg(fmt_u64(plan.next_run_ms))
                    .arg(if plan.next_active { "1" } else { "0" })
                    .arg(&rec.target_address)
                    .arg(rec.inbox_capacity.max(1))
                    .arg(SCHEDULE_INBOX_CODEC)
                    .arg(plan.occurrences.len());

                for (occ, env_bytes) in plan.occurrences.iter().zip(&encoded_envelopes) {
                    inv.arg(&occ.occurrence_id).arg(env_bytes.as_slice());
                }

                let raw: RedisValue = self
                    .kv
                    .run_cmd(cg, inv.invoke_async::<RedisValue>(&mut conn))
                    .await?;
                let items = expect_array(raw, "admit_due_one")?;
                let tag = expect_string(
                    items
                        .first()
                        .ok_or_else(|| corrupt("empty admit_due_one"))?,
                    "tag",
                )?;
                match tag.as_str() {
                    "SKIP" => {}
                    "FULL" => {
                        report.deferred_full.push(rec.schedule_id);
                    }
                    "OK" => {
                        if items.len() != plan.occurrences.len() + 1 {
                            return Err(corrupt("admit_due_one seq count mismatch"));
                        }
                        for (mut occ, seq_val) in plan.occurrences.into_iter().zip(&items[1..]) {
                            let seq = parse_u64_str(&expect_string(seq_val, "admitted_seq")?)?;
                            occ.admitted_seq = Some(seq);
                            report.admitted.push(occ);
                        }
                    }
                    other => return Err(corrupt(&format!("unknown admit_due_one tag: {other}"))),
                }
            }
            Ok(report)
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "aggregates actors, exhausted inboxes, unknown outbox effects, subscriptions, receipts, and schedules in one report"
    )]
    async fn durable_diagnostics(&self) -> Result<DurableDiagnostics, DurableError> {
        let (cg, mut conn) = self.kv.get_connection().await?;
        let actors_count: usize = self
            .kv
            .run_cmd(
                cg,
                cmd("ZCARD").arg(self.k("actors")).query_async(&mut conn),
            )
            .await?;
        let unpruned_receipts: usize = self
            .kv
            .run_cmd(
                cg,
                cmd("HLEN")
                    .arg(self.k("rcpt_status"))
                    .query_async(&mut conn),
            )
            .await?;
        let active_schedules: usize = self
            .kv
            .run_cmd(
                cg,
                cmd("SCARD")
                    .arg(self.k("sched_active"))
                    .query_async(&mut conn),
            )
            .await?;

        let mut diag = DurableDiagnostics {
            actors_count,
            unpruned_receipts,
            active_schedules,
            ..DurableDiagnostics::default()
        };

        let mut inbox_addrs: Vec<String> = self
            .kv
            .run_cmd(
                cg,
                cmd("SMEMBERS")
                    .arg(self.k("inbox_addrs"))
                    .query_async(&mut conn),
            )
            .await?;
        inbox_addrs.sort();
        for addr in inbox_addrs {
            let count: usize = self
                .kv
                .run_cmd(
                    cg,
                    cmd("ZCARD")
                        .arg(self.k_pair("inbox_order", &addr))
                        .query_async(&mut conn),
                )
                .await?;
            diag.pending_inbox_total = diag.pending_inbox_total.saturating_add(count);
            if count > 0
                && let Some(head) = self.peek_head(&addr).await?
                && head.exhausted
            {
                diag.exhausted_inboxes.push(ExhaustedInboxInfo {
                    address: addr,
                    seq: head.seq,
                    receipt_key: head.receipt_key,
                    attempts: head.attempts,
                    last_error: head.last_error,
                    pending_count: count,
                });
            }
        }

        let mut outbox_addrs: Vec<String> = self
            .kv
            .run_cmd(
                cg,
                cmd("SMEMBERS")
                    .arg(self.k("outbox_addrs"))
                    .query_async(&mut conn),
            )
            .await?;
        outbox_addrs.sort();
        for addr in outbox_addrs {
            let records = self.outbox_for(&addr).await?;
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

        let subs_meta: BTreeMap<String, Vec<u8>> = self
            .kv
            .run_cmd(
                cg,
                cmd("HGETALL")
                    .arg(self.k("subs_meta"))
                    .query_async(&mut conn),
            )
            .await?;
        let sub_acked: BTreeMap<String, String> = self
            .kv
            .run_cmd(
                cg,
                cmd("HGETALL")
                    .arg(self.k("sub_acked"))
                    .query_async(&mut conn),
            )
            .await?;
        let earliest_map: BTreeMap<String, String> = self
            .kv
            .run_cmd(
                cg,
                cmd("HGETALL")
                    .arg(self.k("streams_earliest"))
                    .query_async(&mut conn),
            )
            .await?;
        let latest_map: BTreeMap<String, String> = self
            .kv
            .run_cmd(
                cg,
                cmd("HGETALL")
                    .arg(self.k("streams_latest"))
                    .query_async(&mut conn),
            )
            .await?;

        for (sub_key, meta_bytes) in subs_meta {
            let meta: StoredSubMeta = decode_json(&meta_bytes, "subscription meta")?;
            let acked_pos = parse_u64_opt(sub_acked.get(&sub_key).map(String::as_str))?;
            let earliest_pos =
                parse_u64_opt(earliest_map.get(&meta.stream_id).map(String::as_str))?;
            let latest_pos = parse_u64_opt(latest_map.get(&meta.stream_id).map(String::as_str))?;
            diag.subscriptions.push(SubscriptionLagInfo {
                subscription_id: meta.sub_id,
                stream_id: meta.stream_id,
                acked_pos,
                earliest_pos,
                latest_pos,
                lag: latest_pos.saturating_sub(acked_pos),
                gap_detected: earliest_pos > acked_pos.saturating_add(1),
            });
        }
        diag.subscriptions.sort_by(|a, b| {
            a.subscription_id
                .cmp(&b.subscription_id)
                .then_with(|| a.stream_id.cmp(&b.stream_id))
        });

        Ok(diag)
    }
}

fn fmt_u64(v: u64) -> String {
    format!("{v:020}")
}

fn fmt_i64_ord(v: i64) -> String {
    let sortable = u64::from_ne_bytes(v.to_ne_bytes()) ^ (1_u64 << 63);
    format!("{sortable:020}")
}

fn format_outbox_member(seq: u64, index: usize) -> String {
    format!("{seq:020}:{index:010}")
}

fn parse_outbox_member(member: &str) -> Result<(u64, usize), DurableError> {
    let Some((seq_s, idx_s)) = member.split_once(':') else {
        return Err(corrupt(&format!("invalid outbox member: {member:?}")));
    };
    let seq = parse_u64_str(seq_s)?;
    let idx = idx_s
        .parse::<usize>()
        .map_err(|_| corrupt(&format!("invalid outbox index: {idx_s:?}")))?;
    Ok((seq, idx))
}

fn encode_sub_key(sub_id: &str, stream_id: &str) -> Result<String, DurableError> {
    serde_json::to_string(&(sub_id, stream_id)).map_err(|e| {
        DurableError::Storage(StorageError::backend(BackendErrorKind::Io, e.to_string()))
    })
}

fn schedule_spec_to_static(spec: &ScheduleSpec) -> ScheduleStatic {
    ScheduleStatic {
        schedule_id: spec.schedule_id.clone(),
        target_address: spec.target_address.clone(),
        handler_name: spec.handler_name.clone(),
        codec: spec.codec.clone(),
        payload: spec.payload.clone(),
        recurrence: spec.recurrence,
        late_policy: spec.late_policy,
        missed_policy: spec.missed_policy,
        inbox_capacity: spec.inbox_capacity.max(1),
    }
}

fn lex_prefix_upper_bound(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut upper = prefix.to_vec();
    while let Some(last) = upper.pop() {
        if last < u8::MAX {
            upper.push(last + 1);
            return Some(upper);
        }
    }
    None
}

fn corrupt(msg: &str) -> DurableError {
    DurableError::Storage(StorageError::backend(BackendErrorKind::Corruption, msg))
}

fn encode_json<T: Serialize>(value: &T, label: &str) -> Result<Vec<u8>, DurableError> {
    serde_json::to_vec(value).map_err(|e| {
        DurableError::Storage(StorageError::backend(
            BackendErrorKind::Io,
            format!("failed to encode {label}: {e}"),
        ))
    })
}

fn decode_json<T: for<'de> Deserialize<'de>>(bytes: &[u8], label: &str) -> Result<T, DurableError> {
    serde_json::from_slice(bytes).map_err(|e| corrupt(&format!("failed to decode {label}: {e}")))
}

fn expect_array(val: RedisValue, label: &str) -> Result<Vec<RedisValue>, DurableError> {
    if let RedisValue::Array(items) = val {
        Ok(items)
    } else {
        Err(corrupt(&format!("expected Redis array for {label}")))
    }
}

fn expect_int(val: &RedisValue, label: &str) -> Result<i64, DurableError> {
    if let RedisValue::Int(n) = val {
        Ok(*n)
    } else {
        Err(corrupt(&format!("expected Redis int for {label}")))
    }
}

fn expect_bytes(val: &RedisValue, label: &str) -> Result<Vec<u8>, DurableError> {
    match val {
        RedisValue::BulkString(b) => Ok(b.clone()),
        RedisValue::SimpleString(s) => Ok(s.as_bytes().to_vec()),
        RedisValue::Nil => Ok(Vec::new()),
        _ => Err(corrupt(&format!("expected Redis bytes for {label}"))),
    }
}

fn expect_string(val: &RedisValue, label: &str) -> Result<String, DurableError> {
    match val {
        RedisValue::BulkString(b) => bytes_to_utf8(b, label),
        RedisValue::SimpleString(s) => Ok(s.clone()),
        RedisValue::Int(n) => Ok(n.to_string()),
        RedisValue::Nil => Ok(String::new()),
        _ => Err(corrupt(&format!("expected Redis string for {label}"))),
    }
}

fn bytes_to_utf8(bytes: &[u8], label: &str) -> Result<String, DurableError> {
    String::from_utf8(bytes.to_vec())
        .map_err(|_| corrupt(&format!("invalid UTF-8 in Redis field {label}")))
}

fn parse_u64_str(s: &str) -> Result<u64, DurableError> {
    s.parse::<u64>()
        .map_err(|_| corrupt(&format!("invalid u64 field: {s:?}")))
}

fn parse_u64_opt(s: Option<&str>) -> Result<u64, DurableError> {
    match s {
        Some(raw) if !raw.is_empty() => parse_u64_str(raw),
        _ => Ok(0),
    }
}

fn parse_u64_opt_bytes(b: Option<&[u8]>) -> Result<u64, DurableError> {
    match b {
        Some(raw) if !raw.is_empty() => parse_u64_str(&bytes_to_utf8(raw, "u64")?),
        _ => Ok(0),
    }
}

fn parse_u32_str(s: &str) -> Result<u32, DurableError> {
    s.parse::<u32>()
        .map_err(|_| corrupt(&format!("invalid u32 field: {s:?}")))
}

fn parse_u32_opt(s: Option<&str>) -> Result<u32, DurableError> {
    match s {
        Some(raw) if !raw.is_empty() => parse_u32_str(raw),
        _ => Ok(0),
    }
}

fn parse_u32_opt_bytes(b: Option<&[u8]>) -> Result<u32, DurableError> {
    match b {
        Some(raw) if !raw.is_empty() => parse_u32_str(&bytes_to_utf8(raw, "u32")?),
        _ => Ok(0),
    }
}

fn decode_ack_status(
    status: &str,
    seq: u64,
    admission_level: AdmissionLevel,
) -> Result<AckStatus, DurableError> {
    match status {
        "accepted" => Ok(AckStatus::Accepted {
            level: admission_level,
            seq,
        }),
        "committed" => Ok(AckStatus::Committed { seq }),
        "rejected" => Ok(AckStatus::Rejected { seq }),
        other => Err(corrupt(&format!("unknown receipt status: {other:?}"))),
    }
}

fn decode_effect_status(status: &str) -> Result<EffectStatus, DurableError> {
    match status {
        "pending" => Ok(EffectStatus::Pending),
        "claimed" => Ok(EffectStatus::Claimed),
        "delivered" => Ok(EffectStatus::Delivered),
        "unknown" => Ok(EffectStatus::Unknown),
        "failed" => Ok(EffectStatus::Failed),
        other => Err(corrupt(&format!("unknown effect status: {other:?}"))),
    }
}

fn decode_checkpoint_state(state: &str) -> Result<CheckpointState, DurableError> {
    match state {
        "staging" => Ok(CheckpointState::Staging),
        "active" => Ok(CheckpointState::Active),
        "superseded" => Ok(CheckpointState::Superseded),
        other => Err(corrupt(&format!("unknown checkpoint state: {other:?}"))),
    }
}

fn decode_inbox_entry(address: &str, items: &[RedisValue]) -> Result<InboxEntry, DurableError> {
    if items.len() != 9 {
        return Err(corrupt(&format!(
            "unexpected inbox entry field count: {}",
            items.len()
        )));
    }
    let has_err = expect_string(&items[7], "has_err")? == "1";
    let last_error = if has_err {
        Some(expect_string(&items[8], "last_error")?)
    } else {
        None
    };
    Ok(InboxEntry {
        address: address.to_owned(),
        seq: parse_u64_str(&expect_string(&items[0], "seq")?)?,
        receipt_key: expect_string(&items[1], "receipt_key")?,
        codec: expect_string(&items[2], "codec")?,
        payload: expect_bytes(&items[3], "payload")?,
        attempts: parse_u32_str(&expect_string(&items[4], "attempts")?)?,
        next_retry_ms: parse_u64_str(&expect_string(&items[5], "next_retry_ms")?)?,
        exhausted: expect_string(&items[6], "exhausted")? == "1",
        last_error,
    })
}

fn decode_stream_events_pairs(items: &[RedisValue]) -> Result<Vec<StreamEvent>, DurableError> {
    let (pairs, rem) = items.as_chunks::<2>();
    if !rem.is_empty() {
        return Err(corrupt("odd number of stream event pairs"));
    }
    let mut events = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let position = parse_u64_str(&expect_string(&pair[0], "event pos")?)?;
        let raw_body = expect_bytes(&pair[1], "event body")?;
        let stat: StreamEventStatic = decode_json(&raw_body, "stream event")?;
        events.push(StreamEvent {
            stream_id: stat.stream_id,
            position,
            address: stat.address,
            turn_seq: stat.turn_seq,
            schema_version: stat.schema_version,
            payload: stat.payload,
        });
    }
    Ok(events)
}

fn decode_raw_stream_read(raw: RedisValue, stream_id: &str) -> Result<RawStreamRead, DurableError> {
    let items = expect_array(raw, "poll_sub_or_read")?;
    let tag = expect_string(
        items
            .first()
            .ok_or_else(|| corrupt("empty poll_sub_or_read"))?,
        "tag",
    )?;
    match tag.as_str() {
        "ERR_NOT_FOUND" => Err(DurableError::NotFound),
        "ERR_INFLIGHT" => Err(DurableError::InFlightLimit),
        "EVENTS" => {
            if items.len() != 3 {
                return Err(corrupt("unexpected EVENTS reply length"));
            }
            let ev_arr = expect_array(items[2].clone(), "events list")?;
            let events = decode_stream_events_pairs(&ev_arr)?;
            Ok(RawStreamRead::Events { events })
        }
        "GAP" => {
            if items.len() != 8 {
                return Err(corrupt("unexpected GAP reply length"));
            }
            let expected_next = parse_u64_str(&expect_string(&items[2], "expected_next")?)?;
            let earliest_available =
                parse_u64_str(&expect_string(&items[3], "earliest_available")?)?;
            let latest_position = parse_u64_str(&expect_string(&items[4], "latest_position")?)?;
            let has_cp = expect_string(&items[5], "has_cp")? == "1";
            let checkpoint = if has_cp {
                let generation = parse_u64_str(&expect_string(&items[6], "cp_gen")?)?;
                let body: CheckpointBody =
                    decode_json(&expect_bytes(&items[7], "cp_json")?, "gap checkpoint")?;
                let cp = VerifiedCheckpoint {
                    stream_id: body.stream_id,
                    generation,
                    position: body.position,
                    schema_version: body.schema_version,
                    snapshot: body.snapshot,
                    crc32: body.crc32,
                    state: CheckpointState::Active,
                };
                if !cp.verify_integrity() {
                    return Err(corrupt(&format!(
                        "active checkpoint generation {generation} for stream {stream_id:?} failed CRC32 verification on gap resync"
                    )));
                }
                Some(cp.to_stream_checkpoint())
            } else {
                None
            };
            Ok(RawStreamRead::Gap {
                report: GapReport {
                    expected_next,
                    earliest_available,
                    latest_position,
                },
                checkpoint,
            })
        }
        other => Err(corrupt(&format!("unknown poll_sub_or_read tag: {other}"))),
    }
}

fn decode_checkpoints_triples(
    items: &[RedisValue],
) -> Result<Vec<VerifiedCheckpoint>, DurableError> {
    let (triples, rem) = items.as_chunks::<3>();
    if !rem.is_empty() {
        return Err(corrupt("invalid checkpoint triple length"));
    }
    let mut checkpoints = Vec::with_capacity(triples.len());
    for triple in triples {
        let generation = parse_u64_str(&expect_string(&triple[0], "ckpt gen")?)?;
        let state = decode_checkpoint_state(&expect_string(&triple[1], "ckpt state")?)?;
        let body: CheckpointBody = decode_json(&expect_bytes(&triple[2], "ckpt body")?, "ckpt")?;
        checkpoints.push(VerifiedCheckpoint {
            stream_id: body.stream_id,
            generation,
            position: body.position,
            schema_version: body.schema_version,
            snapshot: body.snapshot,
            crc32: body.crc32,
            state,
        });
    }
    checkpoints.sort_by_key(|cp| cp.generation);
    Ok(checkpoints)
}

fn decode_schedule_tuple(items: &[RedisValue]) -> Result<ScheduleRecord, DurableError> {
    if items.len() != 6 {
        return Err(corrupt("unexpected schedule tuple length"));
    }
    let bytes = expect_bytes(&items[0], "sched_data")?;
    let stat: ScheduleStatic = decode_json(&bytes, "schedule")?;
    let generation = parse_u64_str(&expect_string(&items[1], "sched_gen")?)?;
    let occurrence_seq = parse_u64_str(&expect_string(&items[2], "sched_occ")?)?;
    let next_run_ms = parse_u64_str(&expect_string(&items[3], "sched_nrm")?)?;
    let unknown_handler_preserved = expect_string(&items[4], "sched_unk")? == "1";
    let active = expect_string(&items[5], "sched_active")? == "1";
    Ok(ScheduleRecord {
        schedule_id: stat.schedule_id,
        generation,
        occurrence_seq,
        target_address: stat.target_address,
        handler_name: stat.handler_name,
        codec: stat.codec,
        payload: stat.payload,
        next_run_ms,
        recurrence: stat.recurrence,
        late_policy: stat.late_policy,
        missed_policy: stat.missed_policy,
        inbox_capacity: stat.inbox_capacity.max(1),
        active,
        unknown_handler_preserved,
    })
}

fn decode_replay_snapshot(raw: RedisValue) -> Result<ReplaySnapshot, DurableError> {
    let items = expect_array(raw, "load_replay_snapshot")?;
    if items.len() != 4 {
        return Err(corrupt("unexpected load_replay_snapshot length"));
    }
    let earliest_pos = parse_u64_str(&expect_string(&items[0], "earliest_pos")?)?;
    let latest_pos = parse_u64_str(&expect_string(&items[1], "latest_pos")?)?;
    let ckpts_arr = expect_array(items[2].clone(), "checkpoints")?;
    let checkpoints = decode_checkpoints_triples(&ckpts_arr)?;
    let evs_arr = expect_array(items[3].clone(), "events")?;
    let events = decode_stream_events_pairs(&evs_arr)?;
    Ok(ReplaySnapshot {
        checkpoints,
        earliest_pos,
        latest_pos,
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn i64_sortable_encoding_is_strictly_monotonic() {
        let samples = [i64::MIN, -100, -1, 0, 1, 42, i64::MAX];
        let encoded: Vec<String> = samples.iter().copied().map(fmt_i64_ord).collect();
        for pair in encoded.windows(2) {
            assert!(pair[0] < pair[1], "{} must sort < {}", pair[0], pair[1]);
        }
        assert_eq!(fmt_i64_ord(0), "09223372036854775808");
    }

    #[test]
    fn lex_prefix_upper_bound_handles_regular_and_0xff_edges() {
        assert_eq!(lex_prefix_upper_bound(b"chat:"), Some(b"chat;".to_vec()));
        assert_eq!(lex_prefix_upper_bound(&[b'a', 0xFF]), Some(vec![b'b']));
        assert_eq!(lex_prefix_upper_bound(&[0xFF, 0xFF]), None);
    }

    #[test]
    fn outbox_member_roundtrip_and_ordering() {
        let a = format_outbox_member(1, 0);
        let b = format_outbox_member(1, 2);
        let c = format_outbox_member(2, 0);
        assert!(a < b && b < c);
        assert_eq!(parse_outbox_member(&b).expect("parse"), (1, 2));
    }
}
