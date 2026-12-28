//! Real-disk persistence for partition voter images using an append-only CRC32-framed
//! write-ahead log (`.wal`) paired with atomic compacted snapshots (`.snap`), monotonic
//! `boot_id` files, and external delivery pre-send claims.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{self, abort};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use relega_cluster::codec::{
    CodecError, DEFAULT_MAX_BYTES, WAL_MAGIC, WAL_VERSION, crc32, decode_durable, decode_wal_frame,
    encode_durable, encode_wal_frame,
};
use relega_cluster::{ChatKey, Command, Durable, NodeId, VoterConfig, WalDelta};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_IMAGE_BYTES: usize = DEFAULT_MAX_BYTES * 4;
const WAL_HEADER_LEN: usize = 6;
const CLAIM_SNAP_MAGIC: [u8; 4] = *b"RLCS";
const CLAIM_WAL_MAGIC: [u8; 4] = *b"RLCW";
const CLAIM_FORMAT_VERSION: u16 = 1;
const CLAIM_OP_UPSERT: u8 = 1;
const CLAIM_OP_REMOVE: u8 = 2;
const CLAIM_STATE_CLAIMED: u8 = 1;
const CLAIM_STATE_DELIVERED: u8 = 2;
const CLAIM_STATE_UNKNOWN: u8 = 3;
const DEFAULT_CLAIM_COMPACT_RECORDS: usize = 512;
const DEFAULT_CLAIM_COMPACT_BYTES: u64 = 512 * 1024;
const MAX_CLAIM_RECORD_BYTES: usize = 1024 * 1024;

/// Deterministic disk crash points for OS child-process crash-matrix verification
/// across replica WAL appends and snapshot compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskCrashPoint {
    /// Abort before writing any bytes to disk.
    BeforeWrite,
    /// Abort after writing/fsyncing staging data, before atomic commit becomes visible.
    AfterTempSyncBeforeRename,
    /// Abort immediately after durable commit (`fdatasync` / atomic rename), before notifying `Replica`.
    AfterRenameBeforeNotify,
}

/// Errors produced by [`DiskReplicaStore`] and [`DiskClaimLog`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DiskError {
    /// Filesystem I/O failure.
    #[error("disk I/O error: {0}")]
    Io(#[from] io::Error),
    /// Stored snapshot or WAL record failed CRC32, magic, version, or structural decoding.
    #[error("corrupt or unsupported replica disk image: {0:?}")]
    Codec(CodecError),
    /// Refused to start an empty voting replica under a reused identity.
    #[error("refusing to vote with empty disk for existing node identity {0}")]
    EmptyDiskRejoin(NodeId),
    /// Stored image's node, voter set, or receipt scope disagreed with startup config.
    #[error("replica disk image does not match configured membership or scope")]
    ConfigMismatch,
    /// Claim ledger JSON decoding failed.
    #[error("claim ledger JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Durable single-partition voter storage backed by an atomic base snapshot (`.snap`)
/// and an append-only CRC32-framed write-ahead log (`.wal`).
///
/// Steady-state Paxos writes (`ReserveBallot`, `Vote`, `Commit`) append a single
/// O(1) CRC32-framed record with `sync_data()`, avoiding O(N) full-image rewrites
/// and directory fsyncs. Compaction and `InstallSnapshot` (`WalDelta::ReplaceImage`)
/// atomically replace `.snap` via temp-file `fsync` + `rename` + dir `fsync`, then
/// truncate `.wal`.
#[derive(Debug)]
pub struct DiskReplicaStore {
    dir: PathBuf,
    snap_path: PathBuf,
    wal_path: PathBuf,
    tmp_seq: AtomicU64,
    wal_file: Mutex<File>,
    wal_bytes: AtomicU64,
}

impl DiskReplicaStore {
    /// Allocate and durably persist the next monotonic `boot_id` for `node` in `dir`.
    pub fn next_boot_id(dir: &Path, node: NodeId) -> Result<u64, DiskError> {
        fs::create_dir_all(dir)?;
        let boot_path = dir.join(format!("node_{node}.boot"));
        let prior = if boot_path.exists() {
            let raw = fs::read_to_string(&boot_path)?;
            raw.trim().parse::<u64>().unwrap_or(0)
        } else {
            0
        };
        let next = prior.saturating_add(1);
        atomic_write_file(dir, &boot_path, format!("{next}\n").as_bytes(), 0)?;
        Ok(next)
    }

    /// Open an existing partition snapshot + WAL or bootstrap a fresh voter (or joining node) disk.
    ///
    /// When `require_existing` is `true`, a missing base snapshot returns
    /// [`DiskError::EmptyDiskRejoin`] so a voter that lost its disk can never rejoin
    /// with empty promises.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit partition bootstrap parameters keep voter config validation self-contained"
    )]
    pub fn open(
        dir: impl AsRef<Path>,
        shard: usize,
        node: NodeId,
        voters: impl Into<Vec<NodeId>>,
        entity_scope: bool,
        capacity: usize,
        max_attempts: u32,
        require_existing: bool,
    ) -> Result<(Self, Durable), DiskError> {
        let dir = dir.as_ref().to_path_buf();
        let voters = voters.into();
        if !VoterConfig::is_valid_group(&voters) {
            return Err(DiskError::ConfigMismatch);
        }
        fs::create_dir_all(&dir)?;
        let snap_path = dir.join(format!("shard_{shard}_node_{node}.snap"));
        let wal_path = dir.join(format!("shard_{shard}_node_{node}.wal"));

        let (durable, wal_len) = if snap_path.exists() {
            let snap_bytes = fs::read(&snap_path)?;
            let mut loaded =
                decode_durable(&snap_bytes, MAX_IMAGE_BYTES).map_err(DiskError::Codec)?;
            let wal_len = if wal_path.exists() {
                replay_wal(&wal_path, &mut loaded)?
            } else {
                init_empty_wal(&wal_path)?;
                WAL_HEADER_LEN as u64
            };
            let reconfigured = loaded.base_config_version() > 1
                || loaded.log().iter().any(Command::is_reconfiguration);
            if loaded.node() != node
                || !loaded.base_config().is_valid()
                || (!reconfigured && loaded.voters() != voters.as_slice())
                || loaded.is_entity_scope() != entity_scope
                || loaded.capacity() != capacity
                || loaded.max_attempts() != max_attempts
            {
                return Err(DiskError::ConfigMismatch);
            }
            (loaded, wal_len)
        } else {
            if require_existing {
                return Err(DiskError::EmptyDiskRejoin(node));
            }
            let is_member = voters.contains(&node);
            let fresh = match (entity_scope, is_member) {
                (true, true) => Durable::for_entities(node, voters, capacity, max_attempts),
                (false, true) => Durable::new(node, voters, capacity, max_attempts),
                (true, false) => {
                    Durable::joining_for_entities(node, voters, capacity, max_attempts)
                }
                (false, false) => Durable::joining(node, voters, capacity, max_attempts),
            };
            let encoded = encode_durable(&fresh);
            if encoded.len() > MAX_IMAGE_BYTES {
                return Err(DiskError::Codec(CodecError::Oversized));
            }
            atomic_write_file(&dir, &snap_path, &encoded, 0)?;
            init_empty_wal(&wal_path)?;
            (fresh, WAL_HEADER_LEN as u64)
        };

        let mut wal_file = open_wal_rw(&wal_path)?;
        let _ = wal_file.seek(SeekFrom::End(0))?;

        Ok((
            Self {
                dir,
                snap_path,
                wal_path,
                tmp_seq: AtomicU64::new(1),
                wal_file: Mutex::new(wal_file),
                wal_bytes: AtomicU64::new(wal_len),
            },
            durable,
        ))
    }

    /// Durably persist one [`WalDelta`].
    ///
    /// - Incremental deltas (`ReserveBallot`, `Vote`, `Commit`) append a single
    ///   CRC32-framed record to `.wal` and call `sync_data()`.
    /// - Full image replacements (`ReplaceImage`, from compaction or `InstallSnapshot`)
    ///   atomically write and rename `.snap` (`fsync` + `rename` + dir `fsync`), then
    ///   truncate `.wal` back to its 6-byte header.
    ///
    /// Returns `Ok(written_bytes)` ONLY after durable flush completes.
    pub fn persist(
        &self,
        delta: &WalDelta,
        crash_point: Option<DiskCrashPoint>,
    ) -> Result<usize, DiskError> {
        if crash_point == Some(DiskCrashPoint::BeforeWrite) {
            abort();
        }
        match delta {
            WalDelta::ReplaceImage(state) => self.replace_snapshot(state, crash_point),
            WalDelta::ReserveBallot { .. } | WalDelta::Vote { .. } | WalDelta::Commit { .. } => {
                self.append_wal(delta, crash_point)
            }
        }
    }

    fn append_wal(
        &self,
        delta: &WalDelta,
        crash_point: Option<DiskCrashPoint>,
    ) -> Result<usize, DiskError> {
        let frame = encode_wal_frame(delta);
        if frame.len() > MAX_IMAGE_BYTES {
            return Err(DiskError::Codec(CodecError::Oversized));
        }
        if crash_point == Some(DiskCrashPoint::AfterTempSyncBeforeRename) {
            // Simulate a crash before the WAL append becomes visible on disk.
            abort();
        }
        {
            let mut file = self.wal_file.lock().unwrap_or_else(PoisonError::into_inner);
            file.write_all(&frame)?;
            file.sync_data()?;
        }
        self.wal_bytes
            .fetch_add(frame.len() as u64, Ordering::Relaxed);
        if crash_point == Some(DiskCrashPoint::AfterRenameBeforeNotify) {
            abort();
        }
        Ok(frame.len())
    }

    fn replace_snapshot(
        &self,
        state: &Durable,
        crash_point: Option<DiskCrashPoint>,
    ) -> Result<usize, DiskError> {
        let encoded = encode_durable(state);
        if encoded.len() > MAX_IMAGE_BYTES {
            return Err(DiskError::Codec(CodecError::Oversized));
        }
        let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.dir.join(format!(
            ".{}.tmp.{}.{seq}",
            self.snap_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("replica"),
            process::id()
        ));
        write_and_sync_temp(&tmp_path, &encoded)?;
        if crash_point == Some(DiskCrashPoint::AfterTempSyncBeforeRename) {
            abort();
        }
        fs::rename(&tmp_path, &self.snap_path)?;
        sync_dir(&self.dir)?;
        if crash_point == Some(DiskCrashPoint::AfterRenameBeforeNotify) {
            abort();
        }
        // Snapshot now durably covers all prior WAL entries: reset WAL cleanly.
        {
            let mut file = self.wal_file.lock().unwrap_or_else(PoisonError::into_inner);
            file.set_len(0)?;
            let _ = file.seek(SeekFrom::Start(0))?;
            file.write_all(&wal_header_bytes())?;
            file.sync_data()?;
        }
        self.wal_bytes
            .store(WAL_HEADER_LEN as u64, Ordering::Relaxed);
        Ok(encoded.len())
    }

    /// Path of the base atomic snapshot file (`.snap`).
    #[must_use]
    pub fn image_path(&self) -> &Path {
        &self.snap_path
    }

    /// Path of the append-only write-ahead log file (`.wal`).
    #[must_use]
    pub fn wal_path(&self) -> &Path {
        &self.wal_path
    }

    /// Current WAL size in bytes (approximate, for compaction triggers and diagnostics).
    #[must_use]
    pub fn wal_bytes(&self) -> u64 {
        self.wal_bytes.load(Ordering::Relaxed)
    }

    /// Combined `.snap` + `.wal` bytes currently on disk.
    #[must_use]
    pub fn total_disk_bytes(&self) -> u64 {
        let snap = fs::metadata(&self.snap_path).map_or(0, |m| m.len());
        let wal = fs::metadata(&self.wal_path).map_or(0, |m| m.len());
        snap.saturating_add(wal)
    }
}

fn wal_header_bytes() -> [u8; WAL_HEADER_LEN] {
    let ver = WAL_VERSION.to_be_bytes();
    [
        WAL_MAGIC[0],
        WAL_MAGIC[1],
        WAL_MAGIC[2],
        WAL_MAGIC[3],
        ver[0],
        ver[1],
    ]
}

fn init_empty_wal(path: &Path) -> Result<(), DiskError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(&wal_header_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn open_wal_rw(path: &Path) -> Result<File, DiskError> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true);
    Ok(opts.open(path)?)
}

fn replay_wal(wal_path: &Path, durable: &mut Durable) -> Result<u64, DiskError> {
    let bytes = fs::read(wal_path)?;
    if bytes.len() < WAL_HEADER_LEN {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    if bytes[..4] != WAL_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if version != WAL_VERSION {
        return Err(DiskError::Codec(CodecError::UnsupportedVersion(version)));
    }

    let mut offset = WAL_HEADER_LEN;
    let mut needs_truncate = false;
    while offset < bytes.len() {
        match decode_wal_frame(&bytes[offset..], MAX_IMAGE_BYTES) {
            Ok((delta, consumed)) => {
                durable.apply_delta(delta);
                offset += consumed;
            }
            Err(CodecError::Truncated) => {
                // Cleanly recover a torn trailing record left by power loss mid-append.
                needs_truncate = true;
                break;
            }
            Err(err) => {
                return Err(DiskError::Codec(err));
            }
        }
    }
    if needs_truncate {
        let file = open_wal_rw(wal_path)?;
        file.set_len(offset as u64)?;
        file.sync_data()?;
    }
    Ok(offset as u64)
}

/// Durable delivery claim state persisted before calling an external receiver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaimState {
    /// Claimed on disk under `owner_epoch` prior to network send.
    Claimed {
        /// Owner epoch that persisted the claim.
        owner_epoch: u64,
        /// Number of attempts issued.
        attempts: u32,
        /// Whether the target receiver supports durable deduplication by delivery ID.
        idempotent: bool,
    },
    /// Receiver confirmed delivery.
    Delivered,
    /// Send outcome is ambiguous; blocks dependent sends until explicit reconciliation.
    Unknown {
        /// Diagnostic cause.
        cause: String,
    },
}

/// Mutation returned by [`DiskClaimLog::update_atomic`] describing the single
/// WAL record to persist atomically before updating the in-memory ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimMutation {
    /// Leave the ledger unchanged (no disk write).
    None,
    /// Durably upsert `(key, state)` into the claim WAL.
    Upsert(String, ClaimState),
    /// Durably delete `key` from the claim WAL.
    Remove(String),
}

struct ClaimLogState {
    map: BTreeMap<String, ClaimState>,
    wal_file: File,
    wal_records: usize,
    wal_bytes: u64,
}

/// Real-disk durable ledger for external delivery claims and `Unknown` states,
/// backed by an append-only CRC32-framed binary WAL (`claims.wal`) and atomic
/// compacted snapshots (`claims.snap`).
#[derive(Debug)]
pub struct DiskClaimLog {
    dir: PathBuf,
    snap_path: PathBuf,
    wal_path: PathBuf,
    seq: AtomicU64,
    compact_records: usize,
    compact_bytes: u64,
    state: Mutex<ClaimLogState>,
}

impl fmt::Debug for ClaimLogState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimLogState")
            .field("entries", &self.map.len())
            .field("wal_records", &self.wal_records)
            .field("wal_bytes", &self.wal_bytes)
            .finish_non_exhaustive()
    }
}

impl DiskClaimLog {
    /// Open or create a binary WAL-backed claim ledger in `dir`.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, DiskError> {
        Self::open_with_compaction(
            dir,
            DEFAULT_CLAIM_COMPACT_RECORDS,
            DEFAULT_CLAIM_COMPACT_BYTES,
        )
    }

    /// Open or create a claim ledger with explicit auto-compaction thresholds (`0` disables).
    pub fn open_with_compaction(
        dir: impl AsRef<Path>,
        compact_records: usize,
        compact_bytes: u64,
    ) -> Result<Self, DiskError> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        let snap_path = dir.join("claims.snap");
        let wal_path = dir.join("claims.wal");

        let mut map = if snap_path.exists() {
            let bytes = fs::read(&snap_path)?;
            decode_claim_snapshot(&bytes)?
        } else {
            BTreeMap::new()
        };

        let (wal_records, wal_bytes) = if wal_path.exists() {
            replay_claim_wal(&wal_path, &mut map)?
        } else {
            init_empty_claim_wal(&wal_path)?;
            (0, WAL_HEADER_LEN as u64)
        };

        let mut wal_file = open_wal_rw(&wal_path)?;
        let _ = wal_file.seek(SeekFrom::End(0))?;

        Ok(Self {
            dir,
            snap_path,
            wal_path,
            seq: AtomicU64::new(1),
            compact_records,
            compact_bytes,
            state: Mutex::new(ClaimLogState {
                map,
                wal_file,
                wal_records,
                wal_bytes,
            }),
        })
    }

    /// Lookup a single claim state from the in-memory mirror with zero disk I/O.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<ClaimState> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.map.get(key).cloned()
    }

    /// Snapshot all persisted claims from the in-memory mirror with zero disk I/O.
    pub fn load(&self) -> Result<BTreeMap<String, ClaimState>, DiskError> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(guard.map.clone())
    }

    /// Durably append one upsert mutation to `claims.wal` (`fdatasync`) and auto-compact if due.
    pub fn upsert(&self, key: String, state: ClaimState) -> Result<(), DiskError> {
        self.update_atomic(|_| (ClaimMutation::Upsert(key, state), ()))
    }

    /// Durably append one delete mutation to `claims.wal` (`fdatasync`) and auto-compact if due.
    pub fn remove(&self, key: String) -> Result<(), DiskError> {
        self.update_atomic(|_| (ClaimMutation::Remove(key), ()))
    }

    /// Inspect current claims and durably persist one atomic WAL mutation under the ledger lock.
    pub fn update_atomic<F, R>(&self, decide: F) -> Result<R, DiskError>
    where
        F: FnOnce(&BTreeMap<String, ClaimState>) -> (ClaimMutation, R),
    {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (mutation, out) = decide(&guard.map);
        match mutation {
            ClaimMutation::None => return Ok(out),
            ClaimMutation::Upsert(key, claim_state) => {
                let frame = encode_claim_wal_upsert(&key, &claim_state);
                guard.wal_file.write_all(&frame)?;
                guard.wal_file.sync_data()?;
                guard.wal_records = guard.wal_records.saturating_add(1);
                guard.wal_bytes = guard.wal_bytes.saturating_add(frame.len() as u64);
                guard.map.insert(key, claim_state);
            }
            ClaimMutation::Remove(key) => {
                let frame = encode_claim_wal_remove(&key);
                guard.wal_file.write_all(&frame)?;
                guard.wal_file.sync_data()?;
                guard.wal_records = guard.wal_records.saturating_add(1);
                guard.wal_bytes = guard.wal_bytes.saturating_add(frame.len() as u64);
                guard.map.remove(&key);
            }
        }
        let should_compact = (self.compact_records > 0
            && guard.wal_records >= self.compact_records)
            || (self.compact_bytes > 0 && guard.wal_bytes >= self.compact_bytes);
        if should_compact {
            let _ = self.compact_locked(&mut guard)?;
        }
        Ok(out)
    }

    /// Atomically compact all live claims into `claims.snap` and reset `claims.wal`.
    pub fn compact(&self) -> Result<usize, DiskError> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.compact_locked(&mut guard)
    }

    /// Replace the entire claim map atomically via `claims.snap` + WAL reset.
    pub fn save(&self, claims: &BTreeMap<String, ClaimState>) -> Result<(), DiskError> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.map = claims.clone();
        let _ = self.compact_locked(&mut guard)?;
        Ok(())
    }

    fn compact_locked(&self, guard: &mut ClaimLogState) -> Result<usize, DiskError> {
        let bytes = encode_claim_snapshot(&guard.map);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        atomic_write_file(&self.dir, &self.snap_path, &bytes, seq)?;
        guard.wal_file.set_len(0)?;
        let _ = guard.wal_file.seek(SeekFrom::Start(0))?;
        guard.wal_file.write_all(&claim_wal_header_bytes())?;
        guard.wal_file.sync_data()?;
        guard.wal_records = 0;
        guard.wal_bytes = WAL_HEADER_LEN as u64;
        Ok(bytes.len())
    }

    /// Path to the compacted snapshot file (`claims.snap`).
    #[must_use]
    pub fn snap_path(&self) -> &Path {
        &self.snap_path
    }

    /// Path to the append-only write-ahead log (`claims.wal`).
    #[must_use]
    pub fn wal_path(&self) -> &Path {
        &self.wal_path
    }

    /// Current byte length of `claims.wal`.
    #[must_use]
    pub fn wal_bytes(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .wal_bytes
    }

    /// Stable string key for permanent delivery ID `(key, seq, index)`.
    #[must_use]
    pub fn claim_key(key: &ChatKey, seq: u64, index: usize) -> String {
        if key.scope.is_empty() {
            format!("{}:{}:{seq}:{index}", key.bot, key.chat)
        } else {
            format!("{}:{}:{}:{seq}:{index}", key.bot, key.chat, key.scope)
        }
    }
}

fn claim_wal_header_bytes() -> [u8; WAL_HEADER_LEN] {
    let ver = CLAIM_FORMAT_VERSION.to_be_bytes();
    [
        CLAIM_WAL_MAGIC[0],
        CLAIM_WAL_MAGIC[1],
        CLAIM_WAL_MAGIC[2],
        CLAIM_WAL_MAGIC[3],
        ver[0],
        ver[1],
    ]
}

fn init_empty_claim_wal(path: &Path) -> Result<(), DiskError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(&claim_wal_header_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn put_u32_be(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_u64_be(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
    put_u32_be(out, len);
    out.extend_from_slice(s.as_bytes());
}

fn encode_claim_state(out: &mut Vec<u8>, state: &ClaimState) {
    match state {
        ClaimState::Claimed {
            owner_epoch,
            attempts,
            idempotent,
        } => {
            out.push(CLAIM_STATE_CLAIMED);
            put_u64_be(out, *owner_epoch);
            put_u32_be(out, *attempts);
            out.push(u8::from(*idempotent));
        }
        ClaimState::Delivered => {
            out.push(CLAIM_STATE_DELIVERED);
        }
        ClaimState::Unknown { cause } => {
            out.push(CLAIM_STATE_UNKNOWN);
            put_str(out, cause);
        }
    }
}

fn wrap_claim_wal_frame(body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(4 + body.len() + 4);
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    put_u32_be(&mut frame, len);
    frame.extend_from_slice(body);
    put_u32_be(&mut frame, crc32(body));
    frame
}

fn encode_claim_wal_upsert(key: &str, state: &ClaimState) -> Vec<u8> {
    let mut body = Vec::with_capacity(32 + key.len());
    body.push(CLAIM_OP_UPSERT);
    put_str(&mut body, key);
    encode_claim_state(&mut body, state);
    wrap_claim_wal_frame(&body)
}

fn encode_claim_wal_remove(key: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(8 + key.len());
    body.push(CLAIM_OP_REMOVE);
    put_str(&mut body, key);
    wrap_claim_wal_frame(&body)
}

fn encode_claim_snapshot(map: &BTreeMap<String, ClaimState>) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + map.len() * 48);
    out.extend_from_slice(&CLAIM_SNAP_MAGIC);
    out.extend_from_slice(&CLAIM_FORMAT_VERSION.to_be_bytes());
    let count = u32::try_from(map.len()).unwrap_or(u32::MAX);
    put_u32_be(&mut out, count);
    for (key, state) in map {
        put_str(&mut out, key);
        encode_claim_state(&mut out, state);
    }
    let sum = crc32(&out);
    put_u32_be(&mut out, sum);
    out
}

fn read_u8(buf: &[u8], pos: &mut usize) -> Result<u8, CodecError> {
    let b = *buf.get(*pos).ok_or(CodecError::Truncated)?;
    *pos += 1;
    Ok(b)
}

fn read_u32_be(buf: &[u8], pos: &mut usize) -> Result<u32, CodecError> {
    let slice = buf.get(*pos..*pos + 4).ok_or(CodecError::Truncated)?;
    *pos += 4;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_be(buf: &[u8], pos: &mut usize) -> Result<u64, CodecError> {
    let slice = buf.get(*pos..*pos + 8).ok_or(CodecError::Truncated)?;
    *pos += 8;
    Ok(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_str(buf: &[u8], pos: &mut usize) -> Result<String, CodecError> {
    let len = usize::try_from(read_u32_be(buf, pos)?).map_err(|_| CodecError::Oversized)?;
    if len > MAX_CLAIM_RECORD_BYTES {
        return Err(CodecError::Oversized);
    }
    let slice = buf.get(*pos..*pos + len).ok_or(CodecError::Truncated)?;
    *pos += len;
    String::from_utf8(slice.to_vec()).map_err(|_| CodecError::InvalidUtf8)
}

fn decode_claim_state(buf: &[u8], pos: &mut usize) -> Result<ClaimState, CodecError> {
    match read_u8(buf, pos)? {
        CLAIM_STATE_CLAIMED => {
            let owner_epoch = read_u64_be(buf, pos)?;
            let attempts = read_u32_be(buf, pos)?;
            let idempotent = match read_u8(buf, pos)? {
                0 => false,
                1 => true,
                other => return Err(CodecError::InvalidTag(other)),
            };
            Ok(ClaimState::Claimed {
                owner_epoch,
                attempts,
                idempotent,
            })
        }
        CLAIM_STATE_DELIVERED => Ok(ClaimState::Delivered),
        CLAIM_STATE_UNKNOWN => {
            let cause = read_str(buf, pos)?;
            Ok(ClaimState::Unknown { cause })
        }
        other => Err(CodecError::InvalidTag(other)),
    }
}

fn decode_claim_snapshot(bytes: &[u8]) -> Result<BTreeMap<String, ClaimState>, DiskError> {
    if bytes.len() < 4 + 2 + 4 + 4 {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    if bytes[..4] != CLAIM_SNAP_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if version != CLAIM_FORMAT_VERSION {
        return Err(DiskError::Codec(CodecError::UnsupportedVersion(version)));
    }
    let body_end = bytes.len() - 4;
    let expected_crc = u32::from_be_bytes([
        bytes[body_end],
        bytes[body_end + 1],
        bytes[body_end + 2],
        bytes[body_end + 3],
    ]);
    if crc32(&bytes[..body_end]) != expected_crc {
        return Err(DiskError::Codec(CodecError::ChecksumMismatch));
    }
    let mut pos = 6;
    let count = read_u32_be(&bytes[..body_end], &mut pos).map_err(DiskError::Codec)?;
    let mut map = BTreeMap::new();
    for _ in 0..count {
        let key = read_str(&bytes[..body_end], &mut pos).map_err(DiskError::Codec)?;
        let state = decode_claim_state(&bytes[..body_end], &mut pos).map_err(DiskError::Codec)?;
        map.insert(key, state);
    }
    if pos != body_end {
        return Err(DiskError::Codec(CodecError::TrailingBytes));
    }
    Ok(map)
}

fn replay_claim_wal(
    wal_path: &Path,
    map: &mut BTreeMap<String, ClaimState>,
) -> Result<(usize, u64), DiskError> {
    let bytes = fs::read(wal_path)?;
    if bytes.len() < WAL_HEADER_LEN {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    if bytes[..4] != CLAIM_WAL_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if version != CLAIM_FORMAT_VERSION {
        return Err(DiskError::Codec(CodecError::UnsupportedVersion(version)));
    }

    let mut offset = WAL_HEADER_LEN;
    let mut records = 0_usize;
    let mut needs_truncate = false;
    while offset < bytes.len() {
        if bytes.len() - offset < 4 {
            needs_truncate = true;
            break;
        }
        let body_len = usize::try_from(u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]))
        .map_err(|_| DiskError::Codec(CodecError::Oversized))?;
        if body_len > MAX_CLAIM_RECORD_BYTES {
            return Err(DiskError::Codec(CodecError::Oversized));
        }
        let Some(total_len) = 4_usize.checked_add(body_len).and_then(|v| v.checked_add(4)) else {
            return Err(DiskError::Codec(CodecError::Oversized));
        };
        if bytes.len() - offset < total_len {
            needs_truncate = true;
            break;
        }
        let body = &bytes[offset + 4..offset + 4 + body_len];
        let crc_pos = offset + 4 + body_len;
        let expected_crc = u32::from_be_bytes([
            bytes[crc_pos],
            bytes[crc_pos + 1],
            bytes[crc_pos + 2],
            bytes[crc_pos + 3],
        ]);
        if crc32(body) != expected_crc {
            return Err(DiskError::Codec(CodecError::ChecksumMismatch));
        }
        let mut pos = 0;
        let op = read_u8(body, &mut pos).map_err(DiskError::Codec)?;
        match op {
            CLAIM_OP_UPSERT => {
                let key = read_str(body, &mut pos).map_err(DiskError::Codec)?;
                let state = decode_claim_state(body, &mut pos).map_err(DiskError::Codec)?;
                if pos != body.len() {
                    return Err(DiskError::Codec(CodecError::TrailingBytes));
                }
                map.insert(key, state);
            }
            CLAIM_OP_REMOVE => {
                let key = read_str(body, &mut pos).map_err(DiskError::Codec)?;
                if pos != body.len() {
                    return Err(DiskError::Codec(CodecError::TrailingBytes));
                }
                map.remove(&key);
            }
            other => return Err(DiskError::Codec(CodecError::InvalidTag(other))),
        }
        offset += total_len;
        records += 1;
    }
    if needs_truncate {
        let file = open_wal_rw(wal_path)?;
        file.set_len(offset as u64)?;
        file.sync_data()?;
    }
    Ok((records, offset as u64))
}

fn atomic_write_file(dir: &Path, target: &Path, data: &[u8], seq: u64) -> Result<(), DiskError> {
    let tmp = dir.join(format!(
        ".{}.tmp.{}.{seq}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        process::id()
    ));
    write_and_sync_temp(&tmp, data)?;
    fs::rename(&tmp, target)?;
    sync_dir(dir)?;
    Ok(())
}

fn write_and_sync_temp(path: &Path, data: &[u8]) -> Result<(), DiskError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<(), DiskError> {
    let handle = File::open(dir)?;
    handle.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use relega_cluster::{Action, Event, Message, Replica, Worker};
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn open_validates_voter_group_rejects_non_reconfigured_mismatch_and_bounds_persist() {
        let temp = TempDir::new().expect("tempdir");

        assert!(matches!(
            DiskReplicaStore::open(temp.path().join("empty"), 0, 1, [], true, 16, 3, false),
            Err(DiskError::ConfigMismatch)
        ));
        assert!(matches!(
            DiskReplicaStore::open(temp.path().join("dup"), 0, 1, [1, 1, 2], true, 16, 3, false),
            Err(DiskError::ConfigMismatch)
        ));

        let dir = temp.path().join("non_reconf");
        let (store, initial) =
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, false).expect("open");
        let mut replica = Replica::open(Worker { node: 1, boot: 1 }, initial);
        let acts = replica.step(Event::Received {
            from: 2,
            message: Message::Learn {
                slot: 1,
                command: Command::enqueue(ChatKey::entity(1, 1), 1, b"hello".to_vec()),
            },
        });
        for act in acts {
            if let Action::Persist { id, delta } = act {
                store.persist(&delta, None).expect("persist slot 1");
                let _ = replica.step(Event::Persisted(id));
            }
        }
        assert!(matches!(
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 9], true, 16, 3, true),
            Err(DiskError::ConfigMismatch)
        ));

        // Persisting a delta exceeding MAX_IMAGE_BYTES returns typed DiskError::Codec(Oversized).
        let huge_acts = replica.step(Event::Received {
            from: 2,
            message: Message::Learn {
                slot: 2,
                command: Command::enqueue(
                    ChatKey::entity(1, 1),
                    2,
                    vec![0xAA_u8; MAX_IMAGE_BYTES + 128],
                ),
            },
        });
        let mut persisted_huge = false;
        for act in huge_acts {
            if let Action::Persist { delta, .. } = act {
                persisted_huge = true;
                assert!(matches!(
                    store.persist(&delta, None),
                    Err(DiskError::Codec(CodecError::Oversized))
                ));
            }
        }
        assert!(persisted_huge);
    }

    #[test]
    fn wal_recovers_torn_tail_and_truncates_cleanly() {
        let temp = TempDir::new().expect("tempdir");
        let dir = temp.path().join("torn");
        let (store, initial) =
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, false).expect("open");
        let mut replica = Replica::open(Worker { node: 1, boot: 1 }, initial);
        for act in replica.step(Event::Received {
            from: 2,
            message: Message::Learn {
                slot: 1,
                command: Command::enqueue(ChatKey::entity(1, 1), 1, b"ok".to_vec()),
            },
        }) {
            if let Action::Persist { id, delta } = act {
                store.persist(&delta, None).expect("persist slot 1");
                let _ = replica.step(Event::Persisted(id));
            }
        }
        let valid_len = fs::metadata(store.wal_path()).expect("meta").len();
        // Append partial torn tail simulating mid-write power loss.
        let mut f = OpenOptions::new()
            .append(true)
            .open(store.wal_path())
            .expect("open append");
        f.write_all(&[0, 0, 0, 99, 1, 2, 3]).expect("torn bytes");
        f.sync_all().expect("sync");
        drop(f);
        drop(store);

        let (reopened_store, durable) =
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, true).expect("recover");
        assert_eq!(durable.last_slot(), 1);
        assert_eq!(reopened_store.wal_bytes(), valid_len);
    }

    #[test]
    fn claim_log_wal_upsert_remove_compaction_and_torn_tail_recovery() {
        let temp = TempDir::new().expect("tempdir");
        let dir = temp.path().join("claims");
        let log = DiskClaimLog::open_with_compaction(&dir, 4, 0).expect("open claims");

        log.upsert(
            String::from("k1"),
            ClaimState::Claimed {
                owner_epoch: 7,
                attempts: 1,
                idempotent: true,
            },
        )
        .expect("upsert k1");
        log.upsert(String::from("k2"), ClaimState::Delivered)
            .expect("upsert k2");
        log.upsert(
            String::from("k3"),
            ClaimState::Unknown {
                cause: String::from("timeout"),
            },
        )
        .expect("upsert k3");
        assert!(log.wal_bytes() > WAL_HEADER_LEN as u64);

        // Fourth write hits compact_records = 4 -> auto-compacts into claims.snap and resets WAL!
        log.remove(String::from("k2")).expect("remove k2");
        assert!(log.snap_path().exists());
        assert_eq!(log.wal_bytes(), WAL_HEADER_LEN as u64);

        // Append one more record plus a torn trailing frame.
        log.upsert(String::from("k4"), ClaimState::Delivered)
            .expect("upsert k4");
        let valid_wal_len = log.wal_bytes();
        let wal_path = log.wal_path().to_path_buf();
        drop(log);

        let mut f = OpenOptions::new()
            .append(true)
            .open(&wal_path)
            .expect("open append");
        f.write_all(&[0, 0, 0, 50, 1, 2]).expect("torn tail");
        f.sync_all().expect("sync");
        drop(f);

        let reopened = DiskClaimLog::open(&dir).expect("reopen claims");
        assert_eq!(reopened.wal_bytes(), valid_wal_len);
        assert_eq!(
            reopened.get("k1"),
            Some(ClaimState::Claimed {
                owner_epoch: 7,
                attempts: 1,
                idempotent: true,
            })
        );
        assert_eq!(reopened.get("k2"), None);
        assert_eq!(
            reopened.get("k3"),
            Some(ClaimState::Unknown {
                cause: String::from("timeout"),
            })
        );
        assert_eq!(reopened.get("k4"), Some(ClaimState::Delivered));
    }
}
