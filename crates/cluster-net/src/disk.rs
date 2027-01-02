//! Real-disk persistence for partition voter images using an append-only CRC32-framed
//! write-ahead log (`.wal`) paired with atomic compacted snapshots (`.snap`), monotonic
//! `boot_id` files, and external delivery pre-send claims.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::mem;
use std::path::{Path, PathBuf};
use std::process::{self, abort};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, mpsc as std_mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::telemetry::record_wal_fsync;

use relega_cluster::codec::{
    CodecError, DEFAULT_MAX_BYTES, WAL_MAGIC, WAL_VERSION, crc32, decode_durable, decode_wal_frame,
    encode_durable, encode_wal_frame,
};
use relega_cluster::{ChatKey, Command, Durable, Event, NodeId, VoterConfig, WalDelta, WriteId};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc as tokio_mpsc;

const MAX_IMAGE_BYTES: usize = DEFAULT_MAX_BYTES * 4;
const WAL_HEADER_LEN: usize = 6;
const GROUP_WAL_MAGIC: [u8; 4] = *b"RLGW";
const GROUP_WAL_SEGMENT_MAX_BYTES: u64 = 32 * 1024 * 1024;
const SHARD_CATALOG_MAGIC: [u8; 4] = *b"RLSC";
const SHARD_CATALOG_VERSION: u16 = 1;
const CLAIM_SNAP_MAGIC: [u8; 4] = *b"RLCS";
const CLAIM_WAL_MAGIC: [u8; 4] = *b"RLCW";
const CLAIM_FORMAT_VERSION_V1: u16 = 1;
const CLAIM_FORMAT_VERSION: u16 = 2;
const CLAIM_WAL_HEADER_LEN_V2: usize = WAL_HEADER_LEN + 8;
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
    /// Monotonic boot counter file was corrupt or contained an invalid boot number.
    #[error("corrupt boot counter file: {}", .0.display())]
    CorruptBootFile(PathBuf),
    /// Claim ledger JSON decoding failed.
    #[error("claim ledger JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Dependency-injected filesystem abstraction for durable cluster state and deterministic
/// crash-FS simulation (zero `cfg(test)` branching).
pub trait ClusterFs: Send + Sync + fmt::Debug {
    /// Ensure `dir` and all parent directories exist.
    fn create_dir_all(&self, dir: &Path) -> io::Result<()>;
    /// Read the full contents of `path`.
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// Atomically write `data` to `path` inside `dir` (temp + fsync + rename + dir fsync).
    fn atomic_write(&self, dir: &Path, path: &Path, data: &[u8], seq: u64) -> io::Result<()>;
    /// Append `bytes` to `path` into the OS page cache without issuing an `fsync` barrier yet.
    fn append_nosync(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// Flush pending page-cache writes for `path` (`fdatasync` / drive controller write).
    fn sync_data(&self, path: &Path) -> io::Result<()>;
    /// Flush pending page-cache writes durably (`F_FULLFSYNC` on macOS, `fdatasync` on Linux).
    fn sync_durable(&self, path: &Path) -> io::Result<()>;
    /// Append `bytes` to `path` and flush durably (`F_FULLFSYNC` on macOS, `fdatasync` on Linux).
    fn append_and_sync(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// Truncate `path` to `len` bytes and flush durably.
    fn truncate_and_sync(&self, path: &Path, len: u64) -> io::Result<()>;
    /// Return the current byte length of `path`.
    fn file_len(&self, path: &Path) -> io::Result<u64>;
    /// True if `path` exists.
    fn exists(&self, path: &Path) -> bool;
    /// List all entries directly inside `dir`.
    fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(dir)? {
            out.push(entry?.path());
        }
        Ok(out)
    }
    /// Remove `path` if present and sync its parent directory.
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    let _ = sync_dir(parent);
                }
                Ok(())
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

/// Default production [`ClusterFs`] backed directly by `std::fs` with atomic renames and
/// platform-appropriate durable flushes.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdClusterFs;

impl ClusterFs for StdClusterFs {
    fn create_dir_all(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn atomic_write(&self, dir: &Path, path: &Path, data: &[u8], seq: u64) -> io::Result<()> {
        atomic_write_file(dir, path, data, seq).map_err(disk_err_to_io)
    }

    fn append_nosync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut file = open_wal_rw(path).map_err(disk_err_to_io)?;
        let prev_pos = file.seek(SeekFrom::End(0))?;
        if let Err(err) = file.write_all(bytes) {
            let _ = file.set_len(prev_pos);
            let _ = file.seek(SeekFrom::Start(prev_pos));
            return Err(err);
        }
        Ok(())
    }

    fn sync_data(&self, path: &Path) -> io::Result<()> {
        let file = open_wal_rw(path).map_err(disk_err_to_io)?;
        file.sync_data()
    }

    fn sync_durable(&self, path: &Path) -> io::Result<()> {
        let file = open_wal_rw(path).map_err(disk_err_to_io)?;
        sync_file_durable(&file)
    }

    fn append_and_sync(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut file = open_wal_rw(path).map_err(disk_err_to_io)?;
        let _ = file.seek(SeekFrom::End(0))?;
        append_frame_or_rewind(&mut file, bytes).map_err(disk_err_to_io)
    }

    fn truncate_and_sync(&self, path: &Path, len: u64) -> io::Result<()> {
        let file = open_wal_rw(path).map_err(disk_err_to_io)?;
        file.set_len(len)?;
        sync_file_durable(&file)
    }

    fn file_len(&self, path: &Path) -> io::Result<u64> {
        Ok(fs::metadata(path)?.len())
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
}

fn disk_err_to_io(err: DiskError) -> io::Error {
    match err {
        DiskError::Io(io_err) => io_err,
        other => io::Error::other(other.to_string()),
    }
}

#[derive(Debug)]
enum WalBacking {
    Std(Mutex<File>),
    /// Per-shard incremental writes flow through `NodeGroupWal`; do not hold an unused `.wal` FD.
    ExternalGroup,
    Fs(Arc<dyn ClusterFs>),
}

/// Durable single-partition voter storage backed by an atomic base snapshot (`.snap`)
/// and an append-only CRC32-framed write-ahead log (`.wal`).
///
/// Steady-state Paxos writes (`ReserveBallot`, `Vote`, `Commit`) append CRC32-framed
/// records and coalesce batches into a single `write_all` + durable sync (`persist_batch`).
/// Compaction and `InstallSnapshot` (`WalDelta::ReplaceImage`) atomically replace `.snap`
/// via temp-file `fsync` + `rename` + dir `fsync`, then atomically replace `.wal`.
#[derive(Debug)]
pub struct DiskReplicaStore {
    dir: PathBuf,
    snap_path: PathBuf,
    wal_path: PathBuf,
    tmp_seq: AtomicU64,
    backing: WalBacking,
    wal_bytes: AtomicU64,
    wal_append_count: AtomicU64,
    wal_sync_count: AtomicU64,
}

impl DiskReplicaStore {
    /// Allocate and durably persist the next monotonic `boot_id` for `node` in `dir`.
    ///
    /// Fails loud with [`DiskError::CorruptBootFile`] if an existing `.boot` file cannot
    /// be parsed as a positive `u64` (never silently resets `boot_id` to `1`).
    pub fn next_boot_id(dir: &Path, node: NodeId) -> Result<u64, DiskError> {
        Self::next_boot_id_with_fs(dir, node, None)
    }

    /// Allocate and durably persist the next monotonic `boot_id` using an optional custom [`ClusterFs`].
    pub fn next_boot_id_with_fs(
        dir: &Path,
        node: NodeId,
        fs_override: Option<&Arc<dyn ClusterFs>>,
    ) -> Result<u64, DiskError> {
        let boot_path = dir.join(format!("node_{node}.boot"));
        let prior = if let Some(cfs) = fs_override {
            cfs.create_dir_all(dir)?;
            if cfs.exists(&boot_path) {
                let raw_bytes = cfs.read(&boot_path)?;
                let raw = String::from_utf8(raw_bytes)
                    .map_err(|_| DiskError::CorruptBootFile(boot_path.clone()))?;
                let parsed = raw
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| DiskError::CorruptBootFile(boot_path.clone()))?;
                if parsed == 0 {
                    return Err(DiskError::CorruptBootFile(boot_path));
                }
                parsed
            } else {
                0
            }
        } else {
            fs::create_dir_all(dir)?;
            cleanup_orphan_temps(dir);
            if boot_path.exists() {
                let raw = fs::read_to_string(&boot_path)?;
                let parsed = raw
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| DiskError::CorruptBootFile(boot_path.clone()))?;
                if parsed == 0 {
                    return Err(DiskError::CorruptBootFile(boot_path));
                }
                parsed
            } else {
                0
            }
        };
        let next = prior
            .checked_add(1)
            .ok_or_else(|| DiskError::CorruptBootFile(boot_path.clone()))?;
        let data = format!("{next}\n");
        if let Some(cfs) = fs_override {
            cfs.atomic_write(dir, &boot_path, data.as_bytes(), 0)?;
        } else {
            atomic_write_file(dir, &boot_path, data.as_bytes(), 0)?;
        }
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
        Self::open_with_fs(
            dir,
            shard,
            node,
            voters,
            entity_scope,
            capacity,
            max_attempts,
            require_existing,
            None,
        )
    }

    /// Open an existing partition snapshot + WAL using an optional custom [`ClusterFs`] backend.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit partition bootstrap parameters with optional DI ClusterFs backend"
    )]
    pub fn open_with_fs(
        dir: impl AsRef<Path>,
        shard: usize,
        node: NodeId,
        voters: impl Into<Vec<NodeId>>,
        entity_scope: bool,
        capacity: usize,
        max_attempts: u32,
        require_existing: bool,
        fs_override: Option<Arc<dyn ClusterFs>>,
    ) -> Result<(Self, Durable), DiskError> {
        Self::open_with_group_deltas(
            dir,
            shard,
            node,
            voters,
            entity_scope,
            capacity,
            max_attempts,
            require_existing,
            fs_override,
            &[],
            false,
        )
    }

    /// Open an existing partition snapshot + WAL, applying pre-replayed [`NodeGroupWal`] deltas
    /// BEFORE membership `ConfigMismatch` validation and skipping an unused per-shard `.wal` FD
    /// when `use_group_wal` is `true`.
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "explicit partition bootstrap parameters with group-WAL replay and FD elision"
    )]
    pub fn open_with_group_deltas(
        dir: impl AsRef<Path>,
        shard: usize,
        node: NodeId,
        voters: impl Into<Vec<NodeId>>,
        entity_scope: bool,
        capacity: usize,
        max_attempts: u32,
        require_existing: bool,
        fs_override: Option<Arc<dyn ClusterFs>>,
        extra_group_deltas: &[WalDelta],
        use_group_wal: bool,
    ) -> Result<(Self, Durable), DiskError> {
        let dir = dir.as_ref().to_path_buf();
        let voters = voters.into();
        if !VoterConfig::is_valid_group(&voters) {
            return Err(DiskError::ConfigMismatch);
        }
        if let Some(ref cfs) = fs_override {
            cfs.create_dir_all(&dir)?;
        } else {
            fs::create_dir_all(&dir)?;
            cleanup_orphan_temps(&dir);
        }
        let snap_path = dir.join(format!("shard_{shard}_node_{node}.snap"));
        let wal_path = dir.join(format!("shard_{shard}_node_{node}.wal"));

        let snap_exists = fs_override
            .as_ref()
            .map_or_else(|| snap_path.exists(), |cfs| cfs.exists(&snap_path));
        let (durable, wal_len) = if snap_exists {
            let snap_bytes = match fs_override {
                Some(ref cfs) => cfs.read(&snap_path)?,
                None => fs::read(&snap_path)?,
            };
            let mut loaded =
                decode_durable(&snap_bytes, MAX_IMAGE_BYTES).map_err(DiskError::Codec)?;
            let wal_exists = fs_override
                .as_ref()
                .map_or_else(|| wal_path.exists(), |cfs| cfs.exists(&wal_path));
            let wal_len = if wal_exists {
                replay_wal_with_fs(&wal_path, &mut loaded, fs_override.as_deref())?
            } else if use_group_wal {
                0
            } else {
                init_empty_wal_with_fs(&dir, &wal_path, 0, fs_override.as_deref())?;
                WAL_HEADER_LEN as u64
            };
            for delta in extra_group_deltas {
                loaded.apply_delta(delta.clone());
            }
            let reconfigured = loaded.base_config_version() > 1
                || loaded.log().iter().any(Command::is_reconfiguration);
            let mut sorted_expected = voters.clone();
            sorted_expected.sort_unstable();
            if loaded.node() != node
                || !loaded.base_config().is_valid()
                || (!reconfigured && loaded.voters() != sorted_expected.as_slice())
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
            let mut fresh = match (entity_scope, is_member) {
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
            if let Some(ref cfs) = fs_override {
                cfs.atomic_write(&dir, &snap_path, &encoded, 0)?;
                if !use_group_wal {
                    cfs.atomic_write(&dir, &wal_path, &wal_header_bytes(), 1)?;
                }
            } else {
                atomic_write_file(&dir, &snap_path, &encoded, 0)?;
                if !use_group_wal {
                    init_empty_wal(&dir, &wal_path, 1)?;
                }
            }
            for delta in extra_group_deltas {
                fresh.apply_delta(delta.clone());
            }
            (
                fresh,
                if use_group_wal {
                    0
                } else {
                    WAL_HEADER_LEN as u64
                },
            )
        };

        let backing = if let Some(cfs) = fs_override {
            WalBacking::Fs(cfs)
        } else if use_group_wal {
            WalBacking::ExternalGroup
        } else {
            let mut wal_file = open_wal_rw(&wal_path)?;
            let _ = wal_file.seek(SeekFrom::End(0))?;
            WalBacking::Std(Mutex::new(wal_file))
        };

        Ok((
            Self {
                dir,
                snap_path,
                wal_path,
                tmp_seq: AtomicU64::new(1),
                backing,
                wal_bytes: AtomicU64::new(wal_len),
                wal_append_count: AtomicU64::new(0),
                wal_sync_count: AtomicU64::new(0),
            },
            durable,
        ))
    }

    /// Remove `.snap` and `.wal` files for a retired or aborted shard.
    pub fn remove_shard_files(
        dir: &Path,
        shard: usize,
        node: NodeId,
        fs_override: Option<&Arc<dyn ClusterFs>>,
    ) {
        let snap_path = dir.join(format!("shard_{shard}_node_{node}.snap"));
        let wal_path = dir.join(format!("shard_{shard}_node_{node}.wal"));
        if let Some(cfs) = fs_override {
            let _ = cfs.remove_file(&snap_path);
            let _ = cfs.remove_file(&wal_path);
        } else {
            let _ = fs::remove_file(&snap_path);
            let _ = fs::remove_file(&wal_path);
            let _ = sync_dir(dir);
        }
    }

    /// Durably persist one [`WalDelta`].
    ///
    /// - Incremental deltas (`ReserveBallot`, `Vote`, `Commit`) append a single
    ///   CRC32-framed record to `.wal` and call durable sync.
    /// - Full image replacements (`ReplaceImage`, from compaction or `InstallSnapshot`)
    ///   atomically write and rename `.snap` (`fsync` + `rename` + dir `fsync`), then
    ///   atomically replace `.wal` with a fresh header.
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

    /// Group-commit a contiguous slice of incremental WAL deltas into a single `write_all`
    /// and a single durable `fsync` (`F_FULLFSYNC` on macOS, `fdatasync` on Linux).
    ///
    /// All items in `deltas` must be incremental deltas (`ReserveBallot`, `Vote`, or `Commit`).
    pub fn persist_wal_group(&self, deltas: &[&WalDelta]) -> Result<usize, DiskError> {
        let (written, _) = self.write_wal_group_nosync(deltas)?;
        if written > 0 {
            self.sync_wal_full()?;
        }
        Ok(written)
    }

    /// Append a contiguous slice of incremental WAL deltas via a single `write_all` (rewinding
    /// on partial write) without issuing an `fsync` yet. Returns `(written_bytes, needs_sync)`.
    pub(crate) fn write_wal_group_nosync(
        &self,
        deltas: &[&WalDelta],
    ) -> Result<(usize, bool), DiskError> {
        if deltas.is_empty() {
            return Ok((0, false));
        }
        let mut combined = Vec::with_capacity(deltas.len().saturating_mul(96));
        let mut needs_sync = false;
        for delta in deltas {
            if delta_needs_durable_sync(delta) {
                needs_sync = true;
            }
            let frame = encode_wal_frame(delta);
            if frame.len() > MAX_IMAGE_BYTES {
                return Err(DiskError::Codec(CodecError::Oversized));
            }
            combined.extend_from_slice(&frame);
        }
        match &self.backing {
            WalBacking::Std(mutex) => {
                let mut file = mutex.lock().unwrap_or_else(PoisonError::into_inner);
                let prev_pos = file.stream_position()?;
                if let Err(err) = file.write_all(&combined) {
                    let _ = file.set_len(prev_pos);
                    let _ = file.seek(SeekFrom::Start(prev_pos));
                    return Err(DiskError::Io(err));
                }
            }
            WalBacking::ExternalGroup => {
                if !self.wal_path.exists() {
                    let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
                    init_empty_wal(&self.dir, &self.wal_path, seq)?;
                }
                let mut file = open_wal_rw(&self.wal_path)?;
                let prev_pos = file.seek(SeekFrom::End(0))?;
                if let Err(err) = file.write_all(&combined) {
                    let _ = file.set_len(prev_pos);
                    let _ = file.seek(SeekFrom::Start(prev_pos));
                    return Err(DiskError::Io(err));
                }
            }
            WalBacking::Fs(cfs) => {
                cfs.append_nosync(&self.wal_path, &combined)?;
            }
        }
        self.wal_bytes
            .fetch_add(combined.len() as u64, Ordering::Relaxed);
        self.wal_append_count
            .fetch_add(deltas.len() as u64, Ordering::Relaxed);
        Ok((combined.len(), needs_sync))
    }

    pub(crate) fn sync_wal_data(&self) -> Result<(), DiskError> {
        match &self.backing {
            WalBacking::Std(mutex) => {
                let file = mutex.lock().unwrap_or_else(PoisonError::into_inner);
                file.sync_data()?;
            }
            WalBacking::ExternalGroup => {
                if self.wal_path.exists() {
                    let file = open_wal_rw(&self.wal_path)?;
                    file.sync_data()?;
                }
            }
            WalBacking::Fs(cfs) => {
                cfs.sync_data(&self.wal_path)?;
            }
        }
        self.wal_sync_count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) fn sync_wal_full(&self) -> Result<(), DiskError> {
        match &self.backing {
            WalBacking::Std(mutex) => {
                let file = mutex.lock().unwrap_or_else(PoisonError::into_inner);
                sync_file_durable(&file)?;
            }
            WalBacking::ExternalGroup => {
                if self.wal_path.exists() {
                    let file = open_wal_rw(&self.wal_path)?;
                    sync_file_durable(&file)?;
                }
            }
            WalBacking::Fs(cfs) => {
                cfs.sync_durable(&self.wal_path)?;
            }
        }
        self.wal_sync_count.fetch_add(1, Ordering::Relaxed);
        Ok(())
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
        match &self.backing {
            WalBacking::Std(mutex) => {
                let mut file = mutex.lock().unwrap_or_else(PoisonError::into_inner);
                append_frame_or_rewind(&mut file, &frame)?;
            }
            WalBacking::ExternalGroup => {
                if !self.wal_path.exists() {
                    let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
                    init_empty_wal(&self.dir, &self.wal_path, seq)?;
                }
                let mut file = open_wal_rw(&self.wal_path)?;
                let _ = file.seek(SeekFrom::End(0))?;
                append_frame_or_rewind(&mut file, &frame)?;
            }
            WalBacking::Fs(cfs) => {
                cfs.append_and_sync(&self.wal_path, &frame)?;
            }
        }
        self.wal_bytes
            .fetch_add(frame.len() as u64, Ordering::Relaxed);
        self.wal_append_count.fetch_add(1, Ordering::Relaxed);
        self.wal_sync_count.fetch_add(1, Ordering::Relaxed);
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
        match &self.backing {
            WalBacking::Std(mutex) => {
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
                // Snapshot now durably covers all prior WAL entries: atomically replace `.wal`
                // via temp-file + fsync + rename + dir fsync so no 0-byte `.wal` window can exist.
                {
                    let mut file = mutex.lock().unwrap_or_else(PoisonError::into_inner);
                    let wal_seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
                    init_empty_wal(&self.dir, &self.wal_path, wal_seq)?;
                    let mut reopened = open_wal_rw(&self.wal_path)?;
                    let _ = reopened.seek(SeekFrom::End(0))?;
                    *file = reopened;
                }
            }
            WalBacking::ExternalGroup => {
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
                if self.wal_path.exists() {
                    let _ = fs::remove_file(&self.wal_path);
                    let _ = sync_dir(&self.dir);
                }
            }
            WalBacking::Fs(cfs) => {
                cfs.atomic_write(&self.dir, &self.snap_path, &encoded, seq)?;
                if cfs.exists(&self.wal_path) {
                    let wal_seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
                    cfs.atomic_write(&self.dir, &self.wal_path, &wal_header_bytes(), wal_seq)?;
                }
            }
        }
        self.wal_bytes.store(
            if matches!(self.backing, WalBacking::ExternalGroup) {
                0
            } else {
                WAL_HEADER_LEN as u64
            },
            Ordering::Relaxed,
        );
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

    /// Total incremental WAL deltas appended since this store was opened.
    #[must_use]
    pub fn wal_append_count(&self) -> u64 {
        self.wal_append_count.load(Ordering::Relaxed)
    }

    /// Total durable WAL `fsync`/`fdatasync` calls performed since this store was opened.
    #[must_use]
    pub fn wal_sync_count(&self) -> u64 {
        self.wal_sync_count.load(Ordering::Relaxed)
    }

    pub(crate) fn record_external_wal_write(&self, bytes: u64, count: u64, synced: bool) {
        self.wal_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.wal_append_count.fetch_add(count, Ordering::Relaxed);
        if synced {
            self.wal_sync_count.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Combined `.snap` + `.wal` bytes currently on disk.
    #[must_use]
    pub fn total_disk_bytes(&self) -> u64 {
        match &self.backing {
            WalBacking::Std(_) | WalBacking::ExternalGroup => {
                let snap = fs::metadata(&self.snap_path).map_or(0, |m| m.len());
                let wal = fs::metadata(&self.wal_path).map_or(0, |m| m.len());
                snap.saturating_add(wal)
            }
            WalBacking::Fs(cfs) => {
                let snap = cfs.file_len(&self.snap_path).unwrap_or(0);
                let wal = cfs.file_len(&self.wal_path).unwrap_or(0);
                snap.saturating_add(wal)
            }
        }
    }
}

struct GroupWalSegment {
    seg_id: u64,
    path: PathBuf,
    shards_touched: BTreeSet<usize>,
}

struct GroupWalState {
    active_seg_id: u64,
    active_path: PathBuf,
    active_bytes: u64,
    active_file: Option<File>,
    active_shards: BTreeSet<usize>,
    closed_segments: Vec<GroupWalSegment>,
    compacted_through_seg: BTreeMap<usize, u64>,
}

impl fmt::Debug for GroupWalState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupWalState")
            .field("active_seg_id", &self.active_seg_id)
            .field("active_path", &self.active_path)
            .field("active_bytes", &self.active_bytes)
            .field("closed_segments", &self.closed_segments.len())
            .finish_non_exhaustive()
    }
}

/// Shared per-node multiplexed, rotating, segment-compacting group-commit WAL
/// (`node_{id}_group_{seg:08}.wal`) used by multi-shard nodes so concurrent writes across
/// hosted shards coalesce into a single `write_all` + single hardware `F_FULLFSYNC` / `fdatasync`
/// barrier while old segments are automatically deleted once every touched shard compacts.
#[derive(Debug)]
pub struct NodeGroupWal {
    dir: PathBuf,
    node: NodeId,
    stripe: Option<usize>,
    segment_max_bytes: u64,
    fs_override: Option<Arc<dyn ClusterFs>>,
    tmp_seq: AtomicU64,
    sync_count: AtomicU64,
    state: Mutex<GroupWalState>,
}

fn group_wal_header_bytes() -> [u8; WAL_HEADER_LEN] {
    let ver = WAL_VERSION.to_be_bytes();
    [
        GROUP_WAL_MAGIC[0],
        GROUP_WAL_MAGIC[1],
        GROUP_WAL_MAGIC[2],
        GROUP_WAL_MAGIC[3],
        ver[0],
        ver[1],
    ]
}

fn group_wal_segment_path(dir: &Path, node: NodeId, stripe: Option<usize>, seg_id: u64) -> PathBuf {
    match stripe {
        Some(s) => dir.join(format!("node_{node}_group_s{s}_{seg_id:08}.wal")),
        None => dir.join(format!("node_{node}_group_{seg_id:08}.wal")),
    }
}

fn parse_group_wal_segment_id(file_name: &str, node: NodeId, stripe: Option<usize>) -> Option<u64> {
    if stripe.is_none() && file_name == format!("node_{node}_group.wal") {
        return Some(0);
    }
    let prefix = match stripe {
        Some(s) => format!("node_{node}_group_s{s}_"),
        None => format!("node_{node}_group_"),
    };
    let rest = file_name.strip_prefix(&prefix)?;
    let num_str = rest.strip_suffix(".wal")?;
    num_str.parse::<u64>().ok()
}

fn discover_group_wal_segments(
    dir: &Path,
    node: NodeId,
    stripe: Option<usize>,
    fs_override: Option<&dyn ClusterFs>,
) -> Result<Vec<(u64, PathBuf)>, DiskError> {
    let entries = match fs_override {
        Some(cfs) => cfs.list_dir(dir).unwrap_or_default(),
        None => match fs::read_dir(dir) {
            Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(DiskError::Io(err)),
        },
    };
    let mut found = Vec::new();
    for path in entries {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && let Some(seg_id) = parse_group_wal_segment_id(name, node, stripe)
        {
            found.push((seg_id, path));
        }
    }
    found.sort_by_key(|(id, _)| *id);
    Ok(found)
}

fn replay_group_wal_segment(
    path: &Path,
    fs_override: Option<&dyn ClusterFs>,
    shard_filter: Option<usize>,
    by_shard: &mut BTreeMap<usize, Vec<WalDelta>>,
) -> Result<(u64, BTreeSet<usize>), DiskError> {
    let mut touched = BTreeSet::new();
    if let Some(cfs) = fs_override {
        let bytes = cfs.read(path)?;
        let (valid_len, needs_truncate) =
            replay_group_wal_slice(&bytes, shard_filter, by_shard, &mut touched)?;
        if needs_truncate {
            cfs.truncate_and_sync(path, valid_len)?;
        }
        return Ok((valid_len, touched));
    }

    // Streaming BufReader replay so multi-GB WAL segments never allocate full-file RAM buffers.
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut header = [0_u8; WAL_HEADER_LEN];
    if file_len < WAL_HEADER_LEN as u64 {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    reader.read_exact(&mut header)?;
    if header[..4] != GROUP_WAL_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([header[4], header[5]]);
    if version != WAL_VERSION {
        return Err(DiskError::Codec(CodecError::UnsupportedVersion(version)));
    }
    let mut offset = WAL_HEADER_LEN as u64;
    let mut needs_truncate = false;
    let mut frame_buf = Vec::new();
    while offset < file_len {
        let rem = file_len - offset;
        if rem < 8 {
            // Check whether remaining tail bytes are all zero (preallocated torn extent) or torn.
            let mut tail = vec![0_u8; usize::try_from(rem).unwrap_or(0)];
            reader.read_exact(&mut tail)?;
            needs_truncate = true;
            break;
        }
        let mut prefix = [0_u8; 8];
        reader.read_exact(&mut prefix)?;
        let shard = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
        let payload_len = u32::from_be_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]) as usize;
        if prefix == [0_u8; 8] {
            // Check if the rest of the segment is zero-filled preallocation.
            let rest_len = usize::try_from(rem - 8).unwrap_or(usize::MAX);
            if rest_len <= MAX_IMAGE_BYTES {
                let mut tail = vec![0_u8; rest_len];
                reader.read_exact(&mut tail)?;
                if tail.iter().all(|&b| b == 0) {
                    needs_truncate = true;
                    break;
                }
            }
            return Err(DiskError::Codec(CodecError::ChecksumMismatch));
        }
        if payload_len > MAX_IMAGE_BYTES {
            return Err(DiskError::Codec(CodecError::Oversized));
        }
        let total_frame = 4_u64.saturating_add(payload_len as u64).saturating_add(4);
        if rem < 4_u64.saturating_add(total_frame) {
            needs_truncate = true;
            break;
        }
        frame_buf.clear();
        frame_buf.extend_from_slice(&prefix[4..8]);
        let body_and_crc_len = payload_len.saturating_add(4);
        frame_buf.resize(4 + body_and_crc_len, 0);
        reader.read_exact(&mut frame_buf[4..])?;
        match decode_wal_frame(&frame_buf, MAX_IMAGE_BYTES) {
            Ok((delta, consumed)) => {
                touched.insert(shard);
                if shard_filter.is_none() || shard_filter == Some(shard) {
                    by_shard.entry(shard).or_default().push(delta);
                }
                offset = offset.saturating_add(4 + consumed as u64);
            }
            Err(CodecError::Truncated) => {
                needs_truncate = true;
                break;
            }
            Err(other) => return Err(DiskError::Codec(other)),
        }
    }
    drop(reader);
    if needs_truncate {
        let f = open_wal_rw(path)?;
        f.set_len(offset)?;
        sync_file_durable(&f)?;
    }
    Ok((offset, touched))
}

fn replay_group_wal_slice(
    bytes: &[u8],
    shard_filter: Option<usize>,
    by_shard: &mut BTreeMap<usize, Vec<WalDelta>>,
    touched: &mut BTreeSet<usize>,
) -> Result<(u64, bool), DiskError> {
    if bytes.len() < WAL_HEADER_LEN {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    if bytes[..4] != GROUP_WAL_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if version != WAL_VERSION {
        return Err(DiskError::Codec(CodecError::UnsupportedVersion(version)));
    }
    let mut offset = WAL_HEADER_LEN;
    let mut needs_truncate = false;
    while offset < bytes.len() {
        if bytes[offset..].iter().all(|&b| b == 0) {
            needs_truncate = true;
            break;
        }
        if offset + 4 > bytes.len() {
            needs_truncate = true;
            break;
        }
        let shard = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        match decode_wal_frame(&bytes[offset + 4..], MAX_IMAGE_BYTES) {
            Ok((delta, consumed)) => {
                touched.insert(shard);
                if shard_filter.is_none() || shard_filter == Some(shard) {
                    by_shard.entry(shard).or_default().push(delta);
                }
                offset += 4 + consumed;
            }
            Err(CodecError::Truncated) => {
                needs_truncate = true;
                break;
            }
            Err(other) => return Err(DiskError::Codec(other)),
        }
    }
    Ok((offset as u64, needs_truncate))
}

impl NodeGroupWal {
    /// Returns `true` if `dir` already contains any legacy or segmented group WAL files for `node`.
    #[must_use]
    pub fn exists_in_dir(dir: &Path, node: NodeId, fs_override: Option<&dyn ClusterFs>) -> bool {
        discover_group_wal_segments(dir, node, None, fs_override).is_ok_and(|list| !list.is_empty())
    }

    /// Open or create segmented group WAL for `node` in `dir`, replaying and returning all
    /// valid committed/voted deltas grouped by shard ID.
    pub fn open(
        dir: impl AsRef<Path>,
        node: NodeId,
    ) -> Result<(Self, BTreeMap<usize, Vec<WalDelta>>), DiskError> {
        Self::open_with_fs(dir, node, None)
    }

    /// Open or create segmented group WAL using an optional custom [`ClusterFs`] backend.
    pub fn open_with_fs(
        dir: impl AsRef<Path>,
        node: NodeId,
        fs_override: Option<Arc<dyn ClusterFs>>,
    ) -> Result<(Self, BTreeMap<usize, Vec<WalDelta>>), DiskError> {
        Self::open_stripe_with_fs(dir, node, None, GROUP_WAL_SEGMENT_MAX_BYTES, fs_override)
    }

    /// Open or create a specific WAL stripe (`None` for single-stripe, `Some(k)` for striped WAL).
    pub fn open_stripe_with_fs(
        dir: impl AsRef<Path>,
        node: NodeId,
        stripe: Option<usize>,
        segment_max_bytes: u64,
        fs_override: Option<Arc<dyn ClusterFs>>,
    ) -> Result<(Self, BTreeMap<usize, Vec<WalDelta>>), DiskError> {
        let dir = dir.as_ref().to_path_buf();
        if let Some(ref cfs) = fs_override {
            cfs.create_dir_all(&dir)?;
        } else {
            fs::create_dir_all(&dir)?;
            cleanup_orphan_temps(&dir);
        }
        let segments = discover_group_wal_segments(&dir, node, stripe, fs_override.as_deref())?;
        let mut by_shard: BTreeMap<usize, Vec<WalDelta>> = BTreeMap::new();
        let mut closed_segments = Vec::new();
        let tmp_seq = AtomicU64::new(900_000);

        let (active_seg_id, active_path, active_bytes, active_shards) = if segments.is_empty() {
            let seg_id = 1_u64;
            let path = group_wal_segment_path(&dir, node, stripe, seg_id);
            let header = group_wal_header_bytes();
            let seq = tmp_seq.fetch_add(1, Ordering::Relaxed);
            if let Some(ref cfs) = fs_override {
                cfs.atomic_write(&dir, &path, &header, seq)?;
            } else {
                atomic_write_file(&dir, &path, &header, seq)?;
            }
            (seg_id, path, WAL_HEADER_LEN as u64, BTreeSet::new())
        } else {
            let last_idx = segments.len() - 1;
            let mut active = None;
            for (idx, (seg_id, path)) in segments.into_iter().enumerate() {
                let (valid_len, touched) =
                    replay_group_wal_segment(&path, fs_override.as_deref(), None, &mut by_shard)?;
                if idx == last_idx && seg_id > 0 {
                    active = Some((seg_id, path, valid_len, touched));
                } else {
                    closed_segments.push(GroupWalSegment {
                        seg_id,
                        path,
                        shards_touched: touched,
                    });
                }
            }
            if let Some(a) = active {
                a
            } else {
                // Only legacy seg_id == 0 existed: start fresh active segment 1 so legacy seg 0
                // can be compacted and unlinked cleanly.
                let seg_id = 1_u64;
                let path = group_wal_segment_path(&dir, node, stripe, seg_id);
                let header = group_wal_header_bytes();
                let seq = tmp_seq.fetch_add(1, Ordering::Relaxed);
                if let Some(ref cfs) = fs_override {
                    cfs.atomic_write(&dir, &path, &header, seq)?;
                } else {
                    atomic_write_file(&dir, &path, &header, seq)?;
                }
                (seg_id, path, WAL_HEADER_LEN as u64, BTreeSet::new())
            }
        };

        let active_file = if fs_override.is_some() {
            None
        } else {
            let mut file = open_wal_rw(&active_path)?;
            let _ = file.seek(SeekFrom::End(0))?;
            Some(file)
        };

        Ok((
            Self {
                dir,
                node,
                stripe,
                segment_max_bytes: segment_max_bytes.max(64 * 1024),
                fs_override,
                tmp_seq,
                sync_count: AtomicU64::new(0),
                state: Mutex::new(GroupWalState {
                    active_seg_id,
                    active_path,
                    active_bytes,
                    active_file,
                    active_shards,
                    closed_segments,
                    compacted_through_seg: BTreeMap::new(),
                }),
            },
            by_shard,
        ))
    }

    /// Path to the currently active group-commit WAL segment file on disk.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_path
            .clone()
    }

    /// Total durable `fsync`/`F_FULLFSYNC` barriers issued by this group WAL since open.
    #[must_use]
    pub fn sync_count(&self) -> u64 {
        self.sync_count.load(Ordering::Relaxed)
    }

    /// Total bytes across all live (active + closed) segments on disk.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut total = guard.active_bytes;
        for seg in &guard.closed_segments {
            let len = match &self.fs_override {
                Some(cfs) => cfs.file_len(&seg.path).unwrap_or(0),
                None => fs::metadata(&seg.path).map_or(0, |m| m.len()),
            };
            total = total.saturating_add(len);
        }
        total
    }

    /// Stream-replay all deltas for `shard` currently residing across live group WAL segments
    /// (used by `add_shard_runtime` so re-attached shards never lose uncompacted deltas).
    pub fn replay_shard(&self, shard: usize) -> Result<Vec<WalDelta>, DiskError> {
        let paths: Vec<PathBuf> = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(ref mut f) = guard.active_file {
                let _ = f.flush();
            }
            let mut list: Vec<PathBuf> = guard
                .closed_segments
                .iter()
                .map(|s| s.path.clone())
                .collect();
            list.push(guard.active_path.clone());
            list
        };
        let mut by_shard: BTreeMap<usize, Vec<WalDelta>> = BTreeMap::new();
        for path in paths {
            let exists = match &self.fs_override {
                Some(cfs) => cfs.exists(&path),
                None => path.exists(),
            };
            if exists {
                let _ = replay_group_wal_segment(
                    &path,
                    self.fs_override.as_deref(),
                    Some(shard),
                    &mut by_shard,
                )?;
            }
        }
        Ok(by_shard.remove(&shard).unwrap_or_default())
    }

    /// Notify that `shard` durably replaced its `.snap` image (compaction or `InstallSnapshot`),
    /// rotating the active segment if needed and deleting any closed segments whose touched
    /// shards have all subsequently compacted.
    pub fn on_shard_compacted(&self, shard: usize) -> Result<usize, DiskError> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.active_bytes > WAL_HEADER_LEN as u64 {
            self.rotate_locked(&mut guard)?;
        }
        let watermark = guard.active_seg_id.saturating_sub(1);
        let prev = guard
            .compacted_through_seg
            .get(&shard)
            .copied()
            .unwrap_or(0);
        guard
            .compacted_through_seg
            .insert(shard, prev.max(watermark));

        let mut retained = Vec::with_capacity(guard.closed_segments.len());
        let mut removed_paths = Vec::new();
        let closed = mem::take(&mut guard.closed_segments);
        for seg in closed {
            let all_compacted = seg
                .shards_touched
                .iter()
                .all(|s| guard.compacted_through_seg.get(s).copied().unwrap_or(0) >= seg.seg_id);
            if all_compacted {
                removed_paths.push(seg.path);
            } else {
                retained.push(seg);
            }
        }
        guard.closed_segments = retained;
        drop(guard);

        let removed = removed_paths.len();
        for path in removed_paths {
            if let Some(ref cfs) = self.fs_override {
                let _ = cfs.remove_file(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
        if removed > 0 && self.fs_override.is_none() {
            let _ = sync_dir(&self.dir);
        }
        Ok(removed)
    }

    fn rotate_locked(&self, guard: &mut GroupWalState) -> Result<(), DiskError> {
        if let Some(file) = guard.active_file.take() {
            let _ = sync_file_durable(&file);
        }
        let old_seg = GroupWalSegment {
            seg_id: guard.active_seg_id,
            path: guard.active_path.clone(),
            shards_touched: mem::take(&mut guard.active_shards),
        };
        guard.closed_segments.push(old_seg);

        let next_seg_id = guard.active_seg_id.saturating_add(1);
        let next_path = group_wal_segment_path(&self.dir, self.node, self.stripe, next_seg_id);
        let header = group_wal_header_bytes();
        let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        if let Some(ref cfs) = self.fs_override {
            cfs.atomic_write(&self.dir, &next_path, &header, seq)?;
        } else {
            atomic_write_file(&self.dir, &next_path, &header, seq)?;
            let mut file = open_wal_rw(&next_path)?;
            let _ = file.seek(SeekFrom::End(0))?;
            guard.active_file = Some(file);
        }
        guard.active_seg_id = next_seg_id;
        guard.active_path = next_path;
        guard.active_bytes = WAL_HEADER_LEN as u64;
        Ok(())
    }

    /// Append a multi-shard batch of `(shard, delta)` pairs in a single `write_all` and at
    /// most one durable `fsync`/`F_FULLFSYNC` barrier when `needs_sync` is true.
    pub(crate) fn append_batch(
        &self,
        entries: &[(usize, &WalDelta)],
        needs_sync: bool,
    ) -> Result<Vec<(usize, u64)>, DiskError> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let mut combined = Vec::with_capacity(entries.len().saturating_mul(112));
        let mut per_shard_bytes: BTreeMap<usize, u64> = BTreeMap::new();
        for &(shard, delta) in entries {
            let shard_u32 = u32::try_from(shard).map_err(|_| DiskError::ConfigMismatch)?;
            let frame = encode_wal_frame(delta);
            if frame.len() > MAX_IMAGE_BYTES {
                return Err(DiskError::Codec(CodecError::Oversized));
            }
            combined.extend_from_slice(&shard_u32.to_be_bytes());
            combined.extend_from_slice(&frame);
            *per_shard_bytes.entry(shard).or_default() += (4 + frame.len()) as u64;
        }

        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(ref cfs) = self.fs_override {
            if needs_sync {
                cfs.append_and_sync(&guard.active_path, &combined)?;
                self.sync_count.fetch_add(1, Ordering::Relaxed);
            } else {
                cfs.append_nosync(&guard.active_path, &combined)?;
            }
        } else if let Some(ref mut file) = guard.active_file {
            let prev_pos = file.stream_position()?;
            let write_res = file.write_all(&combined).and_then(|()| {
                if needs_sync {
                    let r = sync_file_durable(file);
                    if r.is_ok() {
                        self.sync_count.fetch_add(1, Ordering::Relaxed);
                    }
                    r
                } else {
                    Ok(())
                }
            });
            if let Err(err) = write_res {
                let _ = file.set_len(prev_pos);
                let _ = file.seek(SeekFrom::Start(prev_pos));
                return Err(DiskError::Io(err));
            }
        } else {
            return Err(DiskError::Io(io::Error::other(
                "NodeGroupWal active file closed",
            )));
        }

        guard.active_bytes = guard.active_bytes.saturating_add(combined.len() as u64);
        for &shard in per_shard_bytes.keys() {
            guard.active_shards.insert(shard);
        }
        if guard.active_bytes >= self.segment_max_bytes {
            let _ = self.rotate_locked(&mut guard);
        }
        Ok(per_shard_bytes.into_iter().collect())
    }
}

/// Atomic on-disk catalog persisting dynamically mounted runtime shards (`shard_id -> voters`)
/// so node restarts automatically re-open child shards created by online splits.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DynamicShardCatalog {
    /// Dynamically mounted shard IDs mapped to their bootstrap voter sets.
    pub shards: BTreeMap<u32, Vec<NodeId>>,
}

impl DynamicShardCatalog {
    /// Path to `node_{node}_shards_catalog.bin` inside `dir`.
    #[must_use]
    pub fn path(dir: &Path, node: NodeId) -> PathBuf {
        dir.join(format!("node_{node}_shards_catalog.bin"))
    }

    /// Load the dynamic shard catalog from `dir`, returning an empty catalog if none exists yet.
    pub fn load(
        dir: &Path,
        node: NodeId,
        fs_override: Option<&dyn ClusterFs>,
    ) -> Result<Self, DiskError> {
        let path = Self::path(dir, node);
        let exists = match fs_override {
            Some(cfs) => cfs.exists(&path),
            None => path.exists(),
        };
        if !exists {
            return Ok(Self::default());
        }
        let raw = match fs_override {
            Some(cfs) => cfs.read(&path)?,
            None => fs::read(&path)?,
        };
        if raw.len() < 4 + 2 + 4 {
            return Err(DiskError::Codec(CodecError::Truncated));
        }
        if raw[..4] != SHARD_CATALOG_MAGIC {
            return Err(DiskError::Codec(CodecError::InvalidMagic));
        }
        let ver = u16::from_be_bytes([raw[4], raw[5]]);
        if ver != SHARD_CATALOG_VERSION {
            return Err(DiskError::Codec(CodecError::UnsupportedVersion(ver)));
        }
        let body_end = raw.len() - 4;
        let expected_crc = u32::from_be_bytes([
            raw[body_end],
            raw[body_end + 1],
            raw[body_end + 2],
            raw[body_end + 3],
        ]);
        if crc32(&raw[..body_end]) != expected_crc {
            return Err(DiskError::Codec(CodecError::ChecksumMismatch));
        }
        Ok(serde_json::from_slice(&raw[6..body_end])?)
    }

    /// Atomically persist the dynamic shard catalog to `dir`.
    pub fn save(
        &self,
        dir: &Path,
        node: NodeId,
        fs_override: Option<&dyn ClusterFs>,
    ) -> Result<(), DiskError> {
        let path = Self::path(dir, node);
        let json = serde_json::to_vec(self)?;
        let mut out = Vec::with_capacity(6 + json.len() + 4);
        out.extend_from_slice(&SHARD_CATALOG_MAGIC);
        out.extend_from_slice(&SHARD_CATALOG_VERSION.to_be_bytes());
        out.extend_from_slice(&json);
        let sum = crc32(&out);
        out.extend_from_slice(&sum.to_be_bytes());
        if let Some(cfs) = fs_override {
            cfs.create_dir_all(dir)?;
            cfs.atomic_write(dir, &path, &out, 777_000)?;
        } else {
            fs::create_dir_all(dir)?;
            atomic_write_file(dir, &path, &out, 777_000)?;
        }
        Ok(())
    }
}

/// Striped group-commit WAL fanning shards across `wal_stripes` independent [`NodeGroupWal`]
/// files and OS threads (`shard % wal_stripes`) so multi-shard NVMe/disk sync bandwidth scales
/// horizontally while still coalescing sibling shards within each stripe.
#[derive(Debug)]
pub struct StripedGroupWal {
    stripes: Vec<Arc<NodeGroupWal>>,
    legacy: Option<Arc<NodeGroupWal>>,
}

impl StripedGroupWal {
    /// Default stripe count: `1` so all hosted shards coalesce into one `write_all` + one
    /// hardware `fdatasync`/`F_FULLFSYNC` barrier instead of contending N-way on a single
    /// filesystem journal (e.g. Linux ext4 JBD2 or macOS APFS drive cache). Deployments on
    /// multi-device RAID/NVMe arrays can opt into `2..=8` stripes via `with_wal_stripes`.
    #[must_use]
    pub const fn default_stripes() -> usize {
        1
    }

    /// True if any striped or legacy unstriped group WAL files exist for `node` in `dir`.
    #[must_use]
    pub fn exists_in_dir(dir: &Path, node: NodeId, fs_override: Option<&dyn ClusterFs>) -> bool {
        let prefix = format!("node_{node}_group");
        let entries = match fs_override {
            Some(cfs) => cfs.list_dir(dir).unwrap_or_default(),
            None => fs::read_dir(dir)
                .map(|rd| rd.flatten().map(|e| e.path()).collect())
                .unwrap_or_default(),
        };
        entries.into_iter().any(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wal"))
        })
    }

    /// Open or create `stripe_count` independent segmented WAL stripes for `node` in `dir`,
    /// replaying all stripe segments (plus any legacy unstriped `node_{node}_group*.wal`
    /// segments for seamless rolling upgrade!).
    pub fn open_with_fs(
        dir: impl AsRef<Path>,
        node: NodeId,
        stripe_count: usize,
        fs_override: Option<Arc<dyn ClusterFs>>,
    ) -> Result<(Self, BTreeMap<usize, Vec<WalDelta>>), DiskError> {
        let dir = dir.as_ref();
        let count = stripe_count.clamp(1, 8);
        let mut combined: BTreeMap<usize, Vec<WalDelta>> = BTreeMap::new();

        if count == 1 {
            let (single, deltas) = NodeGroupWal::open_with_fs(dir, node, fs_override)?;
            return Ok((
                Self {
                    stripes: vec![Arc::new(single)],
                    legacy: None,
                },
                deltas,
            ));
        }

        let legacy = if NodeGroupWal::exists_in_dir(dir, node, fs_override.as_deref()) {
            let (leg, leg_deltas) = NodeGroupWal::open_with_fs(dir, node, fs_override.clone())?;
            for (shard, mut list) in leg_deltas {
                combined.entry(shard).or_default().append(&mut list);
            }
            Some(Arc::new(leg))
        } else {
            None
        };

        let mut stripes = Vec::with_capacity(count);
        for k in 0..count {
            let (wal, deltas) = NodeGroupWal::open_stripe_with_fs(
                dir,
                node,
                Some(k),
                GROUP_WAL_SEGMENT_MAX_BYTES,
                fs_override.clone(),
            )?;
            for (shard, mut list) in deltas {
                combined.entry(shard).or_default().append(&mut list);
            }
            stripes.push(Arc::new(wal));
        }
        Ok((Self { stripes, legacy }, combined))
    }

    /// Number of active WAL stripes (`>= 1`).
    #[must_use]
    pub fn stripe_count(&self) -> usize {
        self.stripes.len()
    }

    /// Borrow all underlying stripe WAL handles.
    #[must_use]
    pub fn stripes(&self) -> &[Arc<NodeGroupWal>] {
        &self.stripes
    }

    /// Return the stripe WAL owning `shard`.
    #[must_use]
    pub fn stripe_for(&self, shard: usize) -> &Arc<NodeGroupWal> {
        &self.stripes[shard % self.stripes.len()]
    }

    /// Replay all uncompacted deltas for `shard` across legacy and stripe segments.
    pub fn replay_shard(&self, shard: usize) -> Result<Vec<WalDelta>, DiskError> {
        let mut out = Vec::new();
        if let Some(ref leg) = self.legacy {
            out.extend(leg.replay_shard(shard)?);
        }
        out.extend(self.stripe_for(shard).replay_shard(shard)?);
        Ok(out)
    }

    /// Notify that `shard` compacted its `.snap` image so eligible WAL segments are reaped.
    pub fn on_shard_compacted(&self, shard: usize) -> Result<usize, DiskError> {
        let mut removed = self.stripe_for(shard).on_shard_compacted(shard)?;
        if let Some(ref leg) = self.legacy {
            removed += leg.on_shard_compacted(shard)?;
        }
        Ok(removed)
    }

    /// Total durable `fsync`/`F_FULLFSYNC` barriers across all stripes of this group WAL.
    #[must_use]
    pub fn sync_count(&self) -> u64 {
        self.stripes.iter().map(|s| s.sync_count()).sum()
    }

    /// Total bytes across all live segments of all stripes.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        let mut total: u64 = self.stripes.iter().map(|s| s.total_bytes()).sum();
        if let Some(ref leg) = self.legacy {
            total = total.saturating_add(leg.total_bytes());
        }
        total
    }
}

/// Job submitted by a shard runner to the shared [`DiskWriterPool`].
pub(crate) struct DiskPoolJob {
    pub(crate) shard: usize,
    pub(crate) store: Arc<DiskReplicaStore>,
    pub(crate) id: WriteId,
    pub(crate) delta: WalDelta,
    pub(crate) crash_point: Option<DiskCrashPoint>,
    pub(crate) done_tx: tokio_mpsc::UnboundedSender<Event>,
}

/// Shared bounded OS writer pool for multi-shard WAL group commits and isolated background
/// compaction (`ReplaceImage`).
pub struct DiskWriterPool {
    senders: RwLock<Vec<std_mpsc::Sender<DiskPoolJob>>>,
    compact_sender: RwLock<Option<std_mpsc::Sender<DiskPoolJob>>>,
    handles: Mutex<Vec<JoinHandle<()>>>,
    inline_mode: bool,
    inline_group_wal: Option<Arc<StripedGroupWal>>,
    ewma_fsync_us: Arc<AtomicU64>,
}

impl fmt::Debug for DiskWriterPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let threads = self
            .senders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("DiskWriterPool")
            .field("threads", &threads)
            .field("inline", &self.inline_mode)
            .finish_non_exhaustive()
    }
}

impl DiskWriterPool {
    /// Start a shared disk writer pool with `threads` bounded OS workers (clamped `>= 1`).
    #[must_use]
    pub fn new(threads: usize) -> Self {
        Self::new_with_group_wal(threads, None)
    }

    /// Create an inline, zero-thread disk writer pool for deterministic single-threaded
    /// simulations (such as `turmoil` + custom [`ClusterFs`]).
    #[must_use]
    pub fn inline(group_wal: Option<&Arc<NodeGroupWal>>) -> Self {
        let striped = group_wal.map(|g| {
            Arc::new(StripedGroupWal {
                stripes: vec![Arc::clone(g)],
                legacy: None,
            })
        });
        Self::inline_striped(striped.as_ref())
    }

    /// Create an inline, zero-thread disk writer pool backed by an optional [`StripedGroupWal`].
    #[must_use]
    pub fn inline_striped(group_wal: Option<&Arc<StripedGroupWal>>) -> Self {
        Self {
            senders: RwLock::new(Vec::new()),
            compact_sender: RwLock::new(None),
            handles: Mutex::new(Vec::new()),
            inline_mode: true,
            inline_group_wal: group_wal.cloned(),
            ewma_fsync_us: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Start a shared disk writer pool optionally backed by a multiplexed [`NodeGroupWal`]
    /// so all hosted shards coalesce into one `write_all` + one hardware `fsync` barrier.
    #[must_use]
    pub fn new_with_group_wal(threads: usize, group_wal: Option<&Arc<NodeGroupWal>>) -> Self {
        let striped = group_wal.map(|g| {
            Arc::new(StripedGroupWal {
                stripes: vec![Arc::clone(g)],
                legacy: None,
            })
        });
        Self::new_with_striped_group_wal(threads, striped.as_ref())
    }

    /// Start a shared disk writer pool backed by a [`StripedGroupWal`] (one hot OS thread per
    /// stripe + one dedicated background OS thread for `ReplaceImage` compactions so heavy
    /// snapshot rewrites NEVER stall hot `Vote`/`ReserveBallot` writes).
    #[must_use]
    pub fn new_with_striped_group_wal(
        threads: usize,
        striped_wal: Option<&Arc<StripedGroupWal>>,
    ) -> Self {
        Self::new_with_striped_group_wal_shards(threads, striped_wal, 64)
    }

    /// Start a shared disk writer pool backed by a [`StripedGroupWal`], sizing each stripe's
    /// group-commit coalesce target to `hosted_shards / stripes` so multi-shard waves flush
    /// immediately once every hosted shard on the stripe joins the batch.
    #[must_use]
    pub fn new_with_striped_group_wal_shards(
        threads: usize,
        striped_wal: Option<&Arc<StripedGroupWal>>,
        hosted_shards: usize,
    ) -> Self {
        let count = striped_wal.map_or_else(|| threads.max(1), |s| s.stripe_count());
        let shards_per_stripe = hosted_shards.div_ceil(count).clamp(2, 64);
        let ewma_fsync_us = Arc::new(AtomicU64::new(0));
        let mut senders = Vec::with_capacity(count);
        let mut handles = Vec::with_capacity(count + 1);
        for idx in 0..count {
            let (tx, rx) = std_mpsc::channel::<DiskPoolJob>();
            let gwal = striped_wal.map(|s| Arc::clone(&s.stripes[idx]));
            let fsync_ewma = Arc::clone(&ewma_fsync_us);
            let handle = thread::Builder::new()
                .name(format!("relega-disk-{idx}"))
                .spawn(move || {
                    run_disk_pool_worker(&rx, gwal.as_deref(), shards_per_stripe, &fsync_ewma);
                })
                .expect("spawn disk writer thread");
            senders.push(tx);
            handles.push(handle);
        }
        let (compact_tx, compact_rx) = std_mpsc::channel::<DiskPoolJob>();
        let compact_wal = striped_wal.cloned();
        let compact_handle = thread::Builder::new()
            .name(String::from("relega-compact"))
            .spawn(move || run_compaction_worker(&compact_rx, compact_wal.as_deref()))
            .expect("spawn disk compaction thread");
        handles.push(compact_handle);
        Self {
            senders: RwLock::new(senders),
            compact_sender: RwLock::new(Some(compact_tx)),
            handles: Mutex::new(handles),
            inline_mode: false,
            inline_group_wal: None,
            ewma_fsync_us,
        }
    }

    /// Measured EWMA of physical WAL `fsync`/`F_FULLFSYNC` duration in microseconds (`0` until first sync).
    #[must_use]
    pub(crate) fn ewma_fsync_us(&self) -> u64 {
        self.ewma_fsync_us.load(Ordering::Relaxed)
    }

    /// Default pool size (`min(available_parallelism, 4)`).
    #[must_use]
    pub fn default_threads() -> usize {
        StripedGroupWal::default_stripes()
    }

    pub(crate) fn submit(&self, job: DiskPoolJob) -> bool {
        if self.inline_mode {
            let is_groupable =
                job.crash_point.is_none() && !matches!(job.delta, WalDelta::ReplaceImage(_));
            if is_groupable {
                if let Some(ref gwal) = self.inline_group_wal {
                    let stripe = gwal.stripe_for(job.shard);
                    let mut one = vec![job];
                    flush_group_wal_batch(stripe, &mut one, &self.ewma_fsync_us);
                    return true;
                }
                let mut groups = BTreeMap::new();
                groups.insert(job.shard, vec![job]);
                flush_shard_groups(&mut groups, &self.ewma_fsync_us);
                return true;
            }
            let is_replace = matches!(job.delta, WalDelta::ReplaceImage(_));
            let ev = match job.store.persist(&job.delta, job.crash_point) {
                Ok(_) => {
                    if is_replace && let Some(ref gwal) = self.inline_group_wal {
                        let _ = gwal.on_shard_compacted(job.shard);
                    }
                    Event::Persisted(job.id)
                }
                Err(_) => Event::StorageFailed(job.id),
            };
            let _ = job.done_tx.send(ev);
            return true;
        }
        if matches!(job.delta, WalDelta::ReplaceImage(_)) {
            let guard = self
                .compact_sender
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(ref tx) = *guard {
                return tx.send(job).is_ok();
            }
            return false;
        }
        let guard = self.senders.read().unwrap_or_else(PoisonError::into_inner);
        if guard.is_empty() {
            return false;
        }
        let worker_idx = job.shard % guard.len();
        guard[worker_idx].send(job).is_ok()
    }

    /// Close worker channels and join all OS threads cleanly on node shutdown.
    pub fn shutdown(&self) {
        let senders = mem::take(&mut *self.senders.write().unwrap_or_else(PoisonError::into_inner));
        let compact = self
            .compact_sender
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(senders);
        drop(compact);
        let handles = mem::take(&mut *self.handles.lock().unwrap_or_else(PoisonError::into_inner));
        for handle in handles {
            let _ = handle.join();
        }
    }
}

fn run_compaction_worker(
    rx: &std_mpsc::Receiver<DiskPoolJob>,
    group_wal: Option<&StripedGroupWal>,
) {
    while let Ok(job) = rx.recv() {
        let is_replace = matches!(job.delta, WalDelta::ReplaceImage(_));
        let ev = match job.store.persist(&job.delta, job.crash_point) {
            Ok(_) => {
                if is_replace && let Some(gwal) = group_wal {
                    let _ = gwal.on_shard_compacted(job.shard);
                }
                Event::Persisted(job.id)
            }
            Err(_) => Event::StorageFailed(job.id),
        };
        let _ = job.done_tx.send(ev);
    }
}

/// Paxos safety durability rule:
/// - `ReserveBallot`, `Vote` (`Prepare` promise / `Accept` vote), `ReplaceImage`, and
///   reconfiguration `Commit`s MUST hit non-volatile storage (`fsync` / `F_FULLFSYNC`) before
///   any dependent network packet or client completion escapes.
/// - Normal (non-reconfiguration) `Commit` records are emitted ONLY AFTER a majority of voters
///   have already durably synced `Vote` (`Accept`) for that exact `(slot, ballot, command)`.
///   Writing `Commit` with `write_all()` preserves it across process `SIGKILL` immediately and
///   coalesces its disk barrier into the next `Vote`/`ReserveBallot`/`ReplaceImage` sync.
fn delta_needs_durable_sync(delta: &WalDelta) -> bool {
    match delta {
        WalDelta::Commit { command, .. } => command.is_reconfiguration(),
        WalDelta::ReserveBallot { .. } | WalDelta::Vote { .. } | WalDelta::ReplaceImage(_) => true,
    }
}

fn record_fsync_ewma(ewma_fsync_us: &AtomicU64, elapsed: Duration) {
    let sample = u64::try_from(elapsed.as_micros())
        .unwrap_or(u64::MAX)
        .max(1);
    let prev = ewma_fsync_us.load(Ordering::Relaxed);
    let next = if prev == 0 {
        sample
    } else {
        (prev.saturating_mul(3).saturating_add(sample)) / 4
    };
    ewma_fsync_us.store(next, Ordering::Relaxed);
}

fn flush_shard_groups(groups: &mut BTreeMap<usize, Vec<DiskPoolJob>>, ewma_fsync_us: &AtomicU64) {
    if groups.is_empty() {
        return;
    }
    let mut results: Vec<(Arc<DiskReplicaStore>, Vec<DiskPoolJob>, bool, bool)> =
        Vec::with_capacity(groups.len());
    for (_, jobs) in mem::take(groups) {
        if jobs.is_empty() {
            continue;
        }
        let store = Arc::clone(&jobs[0].store);
        let deltas: Vec<&WalDelta> = jobs.iter().map(|j| &j.delta).collect();
        match store.write_wal_group_nosync(&deltas) {
            Ok((_, needs_sync)) => results.push((store, jobs, true, needs_sync)),
            Err(_) => results.push((store, jobs, false, false)),
        }
    }

    // Collect indices of shards whose written deltas require a durable storage barrier.
    let dirty_indices: Vec<usize> = results
        .iter()
        .enumerate()
        .filter_map(|(i, (_, _, write_ok, needs_sync))| (*write_ok && *needs_sync).then_some(i))
        .collect();

    if !dirty_indices.is_empty() {
        let sync_started = Instant::now();
        #[cfg(target_os = "macos")]
        {
            // Push every dirty shard's pages to the drive controller via `fsync` (`sync_data`),
            // then issue ONE hardware `F_FULLFSYNC` (`sync_all`) barrier on the final dirty shard
            // to drain the physical NVMe volatile write cache for the entire coalesced batch.
            let last_pos = dirty_indices.len() - 1;
            let mut batch_barrier_ok = true;
            for (pos, &idx) in dirty_indices.iter().enumerate() {
                let res = if pos < last_pos {
                    results[idx].0.sync_wal_data()
                } else {
                    results[idx].0.sync_wal_full()
                };
                if res.is_err() {
                    if pos == last_pos {
                        batch_barrier_ok = false;
                    } else {
                        results[idx].2 = false;
                    }
                }
            }
            if !batch_barrier_ok {
                for &idx in &dirty_indices {
                    results[idx].2 = false;
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            for &idx in &dirty_indices {
                if results[idx].0.sync_wal_data().is_err() {
                    results[idx].2 = false;
                }
            }
        }
        record_fsync_ewma(ewma_fsync_us, sync_started.elapsed());
    }

    for (_, jobs, ok, _) in results {
        for job in jobs {
            let ev = if ok {
                Event::Persisted(job.id)
            } else {
                Event::StorageFailed(job.id)
            };
            let _ = job.done_tx.send(ev);
        }
    }
}

fn flush_group_wal_batch(
    gwal: &NodeGroupWal,
    jobs: &mut Vec<DiskPoolJob>,
    ewma_fsync_us: &AtomicU64,
) {
    if jobs.is_empty() {
        return;
    }
    let needs_sync = jobs.iter().any(|j| delta_needs_durable_sync(&j.delta));
    let entries: Vec<(usize, &WalDelta)> = jobs.iter().map(|j| (j.shard, &j.delta)).collect();
    let sync_started = needs_sync.then(Instant::now);
    let res = gwal.append_batch(&entries, needs_sync);
    if let Some(started) = sync_started {
        record_fsync_ewma(ewma_fsync_us, started.elapsed());
    }
    let ok = match res {
        Ok(per_shard_bytes) => {
            let mut per_shard_counts: BTreeMap<usize, (Arc<DiskReplicaStore>, u64)> =
                BTreeMap::new();
            for job in jobs.iter() {
                per_shard_counts
                    .entry(job.shard)
                    .and_modify(|(_, c)| *c += 1)
                    .or_insert_with(|| (Arc::clone(&job.store), 1));
            }
            for (shard, bytes) in per_shard_bytes {
                if let Some((store, count)) = per_shard_counts.get(&shard) {
                    store.record_external_wal_write(bytes, *count, needs_sync);
                }
            }
            true
        }
        Err(_) => false,
    };
    for job in jobs.drain(..) {
        let ev = if ok {
            Event::Persisted(job.id)
        } else {
            Event::StorageFailed(job.id)
        };
        let _ = job.done_tx.send(ev);
    }
}

fn run_disk_pool_worker(
    rx: &std_mpsc::Receiver<DiskPoolJob>,
    group_wal: Option<&NodeGroupWal>,
    coalesce_target: usize,
    ewma_fsync_us: &AtomicU64,
) {
    const MAX_DRAIN: usize = 512;
    let mut batch: Vec<DiskPoolJob> = Vec::with_capacity(MAX_DRAIN);
    let mut groups: BTreeMap<usize, Vec<DiskPoolJob>> = BTreeMap::new();
    let mut gwal_jobs: Vec<DiskPoolJob> = Vec::with_capacity(MAX_DRAIN);

    while let Ok(first) = rx.recv() {
        let first_groupable =
            first.crash_point.is_none() && !matches!(first.delta, WalDelta::ReplaceImage(_));
        let mut sync_jobs = usize::from(delta_needs_durable_sync(&first.delta));
        batch.push(first);
        while batch.len() < MAX_DRAIN {
            match rx.try_recv() {
                Ok(more) => {
                    if delta_needs_durable_sync(&more.delta) {
                        sync_jobs += 1;
                    }
                    batch.push(more);
                }
                Err(_) => break,
            }
        }
        // Adaptive fsync-aware group-commit window: scale coalescing proportionally to the
        // measured hardware `fsync`/`F_FULLFSYNC` latency so slow barriers (e.g. macOS ~10 ms
        // `F_FULLFSYNC`) coalesce heavily while fast NVMe/Linux `fdatasync` (~100-500 us) never
        // burns multi-millisecond artificial sleep per wave.
        if group_wal.is_some() && first_groupable && sync_jobs > 0 && sync_jobs < coalesce_target {
            let fsync_us = ewma_fsync_us.load(Ordering::Relaxed);
            let cap_us = if coalesce_target >= 32 { 8_000 } else { 2_000 };
            let min_us = u64::try_from(coalesce_target)
                .unwrap_or(64)
                .saturating_mul(if coalesce_target >= 32 { 40 } else { 25 })
                .clamp(400, 2_500);
            let max_us = if fsync_us == 0 {
                min_us
            } else {
                fsync_us.saturating_mul(2).clamp(min_us, cap_us)
            };
            let idle_us = (max_us / 3).clamp(250, cap_us / 3);
            let deadline = Instant::now() + Duration::from_micros(max_us);
            let idle_gap = Duration::from_micros(idle_us);
            while sync_jobs < coalesce_target && batch.len() < MAX_DRAIN {
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let wait = rem.min(idle_gap);
                match rx.recv_timeout(wait) {
                    Ok(more) => {
                        if delta_needs_durable_sync(&more.delta) {
                            sync_jobs += 1;
                        }
                        batch.push(more);
                        while batch.len() < MAX_DRAIN {
                            match rx.try_recv() {
                                Ok(extra) => {
                                    if delta_needs_durable_sync(&extra.delta) {
                                        sync_jobs += 1;
                                    }
                                    batch.push(extra);
                                }
                                Err(_) => break,
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        for job in batch.drain(..) {
            let groupable =
                job.crash_point.is_none() && !matches!(job.delta, WalDelta::ReplaceImage(_));
            if groupable {
                if group_wal.is_some() {
                    gwal_jobs.push(job);
                } else {
                    groups.entry(job.shard).or_default().push(job);
                }
            } else {
                if let Some(gwal) = group_wal {
                    flush_group_wal_batch(gwal, &mut gwal_jobs, ewma_fsync_us);
                } else {
                    flush_shard_groups(&mut groups, ewma_fsync_us);
                }
                let is_replace = matches!(job.delta, WalDelta::ReplaceImage(_));
                let ev = match job.store.persist(&job.delta, job.crash_point) {
                    Ok(_) => {
                        if is_replace && let Some(gwal) = group_wal {
                            let _ = gwal.on_shard_compacted(job.shard);
                        }
                        Event::Persisted(job.id)
                    }
                    Err(_) => Event::StorageFailed(job.id),
                };
                let _ = job.done_tx.send(ev);
            }
        }
        if let Some(gwal) = group_wal {
            flush_group_wal_batch(gwal, &mut gwal_jobs, ewma_fsync_us);
        } else {
            flush_shard_groups(&mut groups, ewma_fsync_us);
        }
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

fn init_empty_wal(dir: &Path, path: &Path, seq: u64) -> Result<(), DiskError> {
    atomic_write_file(dir, path, &wal_header_bytes(), seq)
}

fn init_empty_wal_with_fs(
    dir: &Path,
    path: &Path,
    seq: u64,
    fs_override: Option<&dyn ClusterFs>,
) -> Result<(), DiskError> {
    if let Some(cfs) = fs_override {
        cfs.atomic_write(dir, path, &wal_header_bytes(), seq)?;
        Ok(())
    } else {
        init_empty_wal(dir, path, seq)
    }
}

fn open_wal_rw(path: &Path) -> Result<File, DiskError> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true);
    Ok(opts.open(path)?)
}

fn sync_file_durable(file: &File) -> io::Result<()> {
    let started = Instant::now();
    #[cfg(target_os = "macos")]
    let res = file.sync_all();
    #[cfg(not(target_os = "macos"))]
    let res = file.sync_data();
    if res.is_ok() {
        record_wal_fsync(started.elapsed());
    }
    res
}

fn append_frame_or_rewind(file: &mut File, frame: &[u8]) -> Result<(), DiskError> {
    let prev_pos = file.stream_position()?;
    if let Err(err) = file.write_all(frame).and_then(|()| sync_file_durable(file)) {
        let _ = file.set_len(prev_pos);
        let _ = file.seek(SeekFrom::Start(prev_pos));
        return Err(DiskError::Io(err));
    }
    Ok(())
}

fn replay_wal_with_fs(
    wal_path: &Path,
    durable: &mut Durable,
    fs_override: Option<&dyn ClusterFs>,
) -> Result<u64, DiskError> {
    let bytes = match fs_override {
        Some(cfs) => cfs.read(wal_path)?,
        None => fs::read(wal_path)?,
    };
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
        // Recover cleanly from preallocated / zero-filled torn extents left by power loss
        // on ext4, XFS, or APFS while still failing loud on non-zero CRC corruption.
        if bytes[offset..].iter().all(|&b| b == 0) {
            needs_truncate = true;
            break;
        }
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
        if let Some(cfs) = fs_override {
            cfs.truncate_and_sync(wal_path, offset as u64)?;
        } else {
            let file = open_wal_rw(wal_path)?;
            file.set_len(offset as u64)?;
            sync_file_durable(&file)?;
        }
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
    generation: u64,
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
        cleanup_orphan_temps(&dir);
        let snap_path = dir.join("claims.snap");
        let wal_path = dir.join("claims.wal");

        let (mut map, generation) = if snap_path.exists() {
            let bytes = fs::read(&snap_path)?;
            decode_claim_snapshot(&bytes)?
        } else {
            (BTreeMap::new(), 0)
        };

        let (wal_records, wal_bytes) = if wal_path.exists() {
            if let Some((recs, len)) = replay_claim_wal(&wal_path, generation, &mut map)? {
                (recs, len)
            } else {
                // Stale WAL from an older snapshot generation (crash inside save/compact):
                // discard stale records and re-init empty WAL at current `generation`.
                init_empty_claim_wal(&dir, &wal_path, generation, 0)?;
                (0, CLAIM_WAL_HEADER_LEN_V2 as u64)
            }
        } else {
            init_empty_claim_wal(&dir, &wal_path, generation, 0)?;
            (0, CLAIM_WAL_HEADER_LEN_V2 as u64)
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
                generation,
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
                append_frame_or_rewind(&mut guard.wal_file, &frame)?;
                guard.wal_records = guard.wal_records.saturating_add(1);
                guard.wal_bytes = guard.wal_bytes.saturating_add(frame.len() as u64);
                guard.map.insert(key, claim_state);
            }
            ClaimMutation::Remove(key) => {
                let frame = encode_claim_wal_remove(&key);
                append_frame_or_rewind(&mut guard.wal_file, &frame)?;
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
        let next_gen = guard.generation.saturating_add(1);
        let bytes = encode_claim_snapshot(&guard.map, next_gen);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        atomic_write_file(&self.dir, &self.snap_path, &bytes, seq)?;
        guard.generation = next_gen;
        let wal_seq = self.seq.fetch_add(1, Ordering::Relaxed);
        init_empty_claim_wal(&self.dir, &self.wal_path, next_gen, wal_seq)?;
        let mut reopened = open_wal_rw(&self.wal_path)?;
        let _ = reopened.seek(SeekFrom::End(0))?;
        guard.wal_file = reopened;
        guard.wal_records = 0;
        guard.wal_bytes = CLAIM_WAL_HEADER_LEN_V2 as u64;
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

fn claim_wal_header_bytes(generation: u64) -> [u8; CLAIM_WAL_HEADER_LEN_V2] {
    let ver = CLAIM_FORMAT_VERSION.to_be_bytes();
    let gen_b = generation.to_be_bytes();
    [
        CLAIM_WAL_MAGIC[0],
        CLAIM_WAL_MAGIC[1],
        CLAIM_WAL_MAGIC[2],
        CLAIM_WAL_MAGIC[3],
        ver[0],
        ver[1],
        gen_b[0],
        gen_b[1],
        gen_b[2],
        gen_b[3],
        gen_b[4],
        gen_b[5],
        gen_b[6],
        gen_b[7],
    ]
}

fn init_empty_claim_wal(
    dir: &Path,
    path: &Path,
    generation: u64,
    seq: u64,
) -> Result<(), DiskError> {
    atomic_write_file(dir, path, &claim_wal_header_bytes(generation), seq)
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

fn encode_claim_snapshot(map: &BTreeMap<String, ClaimState>, generation: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + map.len() * 48);
    out.extend_from_slice(&CLAIM_SNAP_MAGIC);
    out.extend_from_slice(&CLAIM_FORMAT_VERSION.to_be_bytes());
    put_u64_be(&mut out, generation);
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

fn decode_claim_snapshot(bytes: &[u8]) -> Result<(BTreeMap<String, ClaimState>, u64), DiskError> {
    if bytes.len() < 4 + 2 + 4 + 4 {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    if bytes[..4] != CLAIM_SNAP_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if version != CLAIM_FORMAT_VERSION_V1 && version != CLAIM_FORMAT_VERSION {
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
    let generation = if version >= CLAIM_FORMAT_VERSION {
        read_u64_be(&bytes[..body_end], &mut pos).map_err(DiskError::Codec)?
    } else {
        0
    };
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
    Ok((map, generation))
}

fn replay_claim_wal(
    wal_path: &Path,
    expected_generation: u64,
    map: &mut BTreeMap<String, ClaimState>,
) -> Result<Option<(usize, u64)>, DiskError> {
    let bytes = fs::read(wal_path)?;
    if bytes.len() < WAL_HEADER_LEN {
        return Err(DiskError::Codec(CodecError::Truncated));
    }
    if bytes[..4] != CLAIM_WAL_MAGIC {
        return Err(DiskError::Codec(CodecError::InvalidMagic));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    let (wal_gen, mut offset) = match version {
        CLAIM_FORMAT_VERSION_V1 => (0_u64, WAL_HEADER_LEN),
        CLAIM_FORMAT_VERSION => {
            if bytes.len() < CLAIM_WAL_HEADER_LEN_V2 {
                return Err(DiskError::Codec(CodecError::Truncated));
            }
            let g = u64::from_be_bytes([
                bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13],
            ]);
            (g, CLAIM_WAL_HEADER_LEN_V2)
        }
        other => return Err(DiskError::Codec(CodecError::UnsupportedVersion(other))),
    };
    if wal_gen < expected_generation {
        return Ok(None);
    }

    let mut records = 0_usize;
    let mut needs_truncate = false;
    while offset < bytes.len() {
        if bytes[offset..].iter().all(|&b| b == 0) {
            needs_truncate = true;
            break;
        }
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
        sync_file_durable(&file)?;
    }
    Ok(Some((records, offset as u64)))
}

fn cleanup_orphan_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let my_pid = process::id();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with('.') {
            continue;
        }
        let Some((_, after_tmp)) = name_str.split_once(".tmp.") else {
            continue;
        };
        let pid_part = after_tmp.split('.').next().unwrap_or("");
        let Ok(file_pid) = pid_part.parse::<u32>() else {
            continue;
        };
        if file_pid == my_pid {
            continue;
        }
        #[cfg(target_os = "linux")]
        if Path::new(&format!("/proc/{file_pid}")).exists() {
            continue;
        }
        let _ = fs::remove_file(entry.path());
    }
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
    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(DiskError::Io(err));
    }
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
    if let Err(err) = file.write_all(data).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(DiskError::Io(err));
    }
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<(), DiskError> {
    let handle = File::open(dir)?;
    handle.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use relega_cluster::{Action, Event, Message, ProposalId, Replica, Worker};
    use tempfile::TempDir;

    use super::*;

    const TEST_PROP: ProposalId = ProposalId::new(Worker { node: 2, boot: 1 }, 1);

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
                proposal_id: TEST_PROP,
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
                proposal_id: ProposalId::new(Worker { node: 2, boot: 1 }, 2),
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
                proposal_id: TEST_PROP,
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
        assert_eq!(log.wal_bytes(), CLAIM_WAL_HEADER_LEN_V2 as u64);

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
