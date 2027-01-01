//! Tiered snapshot & WAL segment archive abstraction, built-in local/in-memory stores,
//! Point-in-Time Recovery (PITR), and Learner archive bootstrap for [`RedbShardStore`].

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use relega_cluster::codec::crc32;
use relega_cluster_net::{OpaqueSlotBatch, OpaqueSnapshotChunk, OpaqueStateEngine};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, info};

use crate::redb_engine::RedbShardStore;
use crate::telemetry::record_archive_upload;

/// Current serialized format version for archived MVCC snapshot blobs.
pub const ARCHIVE_SNAPSHOT_FORMAT_VERSION: u16 = 1;

/// Default streaming chunk size when exporting/installing archived MVCC snapshots (256 KiB).
const ARCHIVE_CHUNK_BYTES: usize = 256 * 1024;

/// Boxed async future returned by [`SnapshotArchiveStore`] methods.
pub type ArchiveFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ArchiveError>> + Send + 'a>>;

/// Errors returned by [`SnapshotArchiveStore`] backends and [`ArchiveManager`] PITR workflows.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ArchiveError {
    /// Local filesystem I/O error.
    #[error("archive I/O error: {0}")]
    Io(#[from] io::Error),
    /// Checksum mismatch, length mismatch, or corrupt manifest/segment encoding.
    #[error("archive corruption detected: {0}")]
    Corrupt(String),
    /// Requested snapshot or WAL segment does not exist in the archive.
    #[error("archive object not found: {0}")]
    NotFound(String),
    /// Underlying `redb` / `OpaqueStateEngine` export, apply, or install error.
    #[error("archive storage engine error: {0}")]
    Storage(String),
    /// Remote object store / HTTP / authentication error.
    #[error("archive backend error: {0}")]
    Backend(String),
}

/// Authoritative metadata describing one archived MVCC shard snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotManifest {
    /// Cluster identifier isolating multi-tenant archive prefixes.
    pub cluster_id: String,
    /// Shard identifier captured by this snapshot.
    pub shard_id: usize,
    /// Highest committed consensus slot materialized in this MVCC snapshot.
    pub base_slot: u64,
    /// Wall-clock UTC epoch milliseconds when the snapshot was captured.
    pub timestamp_ms: u64,
    /// IEEE 802.3 CRC32 checksum of the raw MVCC snapshot payload bytes.
    pub crc32: u32,
    /// Exact byte length of the raw MVCC snapshot payload bytes.
    pub byte_len: u64,
    /// Snapshot archive format version ([`ARCHIVE_SNAPSHOT_FORMAT_VERSION`]).
    pub format_version: u16,
}

/// Authoritative metadata describing one archived closed WAL segment for PITR replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalSegmentManifest {
    /// Cluster identifier.
    pub cluster_id: String,
    /// Shard identifier.
    pub shard_id: usize,
    /// First consensus slot contained in this segment (inclusive).
    pub start_slot: u64,
    /// Last consensus slot contained in this segment (inclusive).
    pub end_slot: u64,
    /// Maximum wall-clock UTC epoch milliseconds across entries in this segment.
    pub timestamp_ms: u64,
    /// IEEE 802.3 CRC32 checksum of the serialized WAL segment bytes.
    pub crc32: u32,
    /// Exact byte length of the serialized WAL segment bytes.
    pub byte_len: u64,
}

/// One committed opaque consensus slot recorded inside an archived WAL segment for PITR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivedWalEntry {
    /// One-based committed consensus slot.
    pub slot: u64,
    /// Wall-clock UTC epoch milliseconds when this slot was committed/archived.
    pub timestamp_ms: u64,
    /// Ordered `(namespace, payload)` opaque entries committed at `slot`.
    pub entries: Vec<(u64, Vec<u8>)>,
}

/// Verify snapshot bytes match `manifest.byte_len` and `manifest.crc32`.
pub fn verify_snapshot_bytes(
    manifest: &SnapshotManifest,
    bytes: &[u8],
) -> Result<(), ArchiveError> {
    if bytes.len() as u64 != manifest.byte_len {
        return Err(ArchiveError::Corrupt(format!(
            "snapshot byte_len mismatch for shard {} slot {}: manifest={} actual={}",
            manifest.shard_id,
            manifest.base_slot,
            manifest.byte_len,
            bytes.len()
        )));
    }
    let actual_crc = crc32(bytes);
    if actual_crc != manifest.crc32 {
        return Err(ArchiveError::Corrupt(format!(
            "snapshot CRC32 mismatch for shard {} slot {}: manifest={:#010x} actual={:#010x}",
            manifest.shard_id, manifest.base_slot, manifest.crc32, actual_crc
        )));
    }
    Ok(())
}

/// Verify WAL segment bytes match `manifest.byte_len` and `manifest.crc32`.
pub fn verify_wal_segment_bytes(
    manifest: &WalSegmentManifest,
    bytes: &[u8],
) -> Result<(), ArchiveError> {
    if bytes.len() as u64 != manifest.byte_len {
        return Err(ArchiveError::Corrupt(format!(
            "WAL segment byte_len mismatch for shard {} slots {}..={}: manifest={} actual={}",
            manifest.shard_id,
            manifest.start_slot,
            manifest.end_slot,
            manifest.byte_len,
            bytes.len()
        )));
    }
    let actual_crc = crc32(bytes);
    if actual_crc != manifest.crc32 {
        return Err(ArchiveError::Corrupt(format!(
            "WAL segment CRC32 mismatch for shard {} slots {}..={}: manifest={:#010x} actual={:#010x}",
            manifest.shard_id, manifest.start_slot, manifest.end_slot, manifest.crc32, actual_crc
        )));
    }
    Ok(())
}

/// Pluggable asynchronous tiered object store for shard MVCC snapshots and closed WAL segments.
pub trait SnapshotArchiveStore: Send + Sync + fmt::Debug {
    /// Persist one MVCC snapshot payload together with its [`SnapshotManifest`].
    fn put_snapshot<'a>(
        &'a self,
        manifest: &'a SnapshotManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()>;

    /// Fetch an archived MVCC snapshot and its manifest, validating byte length and CRC32.
    fn get_snapshot<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        base_slot: u64,
    ) -> ArchiveFuture<'a, (SnapshotManifest, Vec<u8>)>;

    /// Persist one closed WAL segment together with its [`WalSegmentManifest`].
    fn put_wal_segment<'a>(
        &'a self,
        manifest: &'a WalSegmentManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()>;

    /// Fetch one closed WAL segment and its manifest, validating byte length and CRC32.
    fn get_wal_segment<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        start_slot: u64,
        end_slot: u64,
    ) -> ArchiveFuture<'a, (WalSegmentManifest, Vec<u8>)>;

    /// List all archived snapshot manifests for `(cluster_id, shard_id)` sorted by ascending `base_slot`.
    fn list_snapshots<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<SnapshotManifest>>;

    /// List all archived WAL segment manifests for `(cluster_id, shard_id)` sorted by ascending `start_slot`.
    fn list_wal_segments<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<WalSegmentManifest>>;

    /// Delete archived snapshots and WAL segments strictly older than `cutoff_timestamp_ms`,
    /// always preserving the newest snapshot so recovery remains possible. Returns total objects deleted.
    fn delete_before<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        cutoff_timestamp_ms: u64,
    ) -> ArchiveFuture<'a, usize>;
}

// ============================================================================
// InMemoryArchiveStore (deterministic offline & turmoil testing)
// ============================================================================

type SnapshotKey = (String, usize, u64);
type WalSegmentKey = (String, usize, u64, u64);
type WalSegmentValue = (WalSegmentManifest, Vec<u8>);

#[derive(Default)]
struct InMemoryArchiveState {
    snapshots: BTreeMap<SnapshotKey, (SnapshotManifest, Vec<u8>)>,
    wal_segments: BTreeMap<WalSegmentKey, WalSegmentValue>,
}

/// Thread-safe in-memory [`SnapshotArchiveStore`] for deterministic offline and `turmoil` tests.
#[derive(Default)]
pub struct InMemoryArchiveStore {
    state: Mutex<InMemoryArchiveState>,
}

impl fmt::Debug for InMemoryArchiveStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("InMemoryArchiveStore")
            .field("snapshots", &guard.snapshots.len())
            .field("wal_segments", &guard.wal_segments.len())
            .finish()
    }
}

impl InMemoryArchiveStore {
    /// Construct an empty in-memory archive store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl SnapshotArchiveStore for InMemoryArchiveStore {
    fn put_snapshot<'a>(
        &'a self,
        manifest: &'a SnapshotManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()> {
        Box::pin(async move {
            verify_snapshot_bytes(manifest, &data)?;
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.snapshots.insert(
                (
                    manifest.cluster_id.clone(),
                    manifest.shard_id,
                    manifest.base_slot,
                ),
                (manifest.clone(), data),
            );
            Ok(())
        })
    }

    fn get_snapshot<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        base_slot: u64,
    ) -> ArchiveFuture<'a, (SnapshotManifest, Vec<u8>)> {
        Box::pin(async move {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((manifest, data)) =
                guard
                    .snapshots
                    .get(&(cluster_id.to_owned(), shard_id, base_slot))
            else {
                return Err(ArchiveError::NotFound(format!(
                    "snapshot {cluster_id}/shard_{shard_id}/slot_{base_slot}"
                )));
            };
            verify_snapshot_bytes(manifest, data)?;
            Ok((manifest.clone(), data.clone()))
        })
    }

    fn put_wal_segment<'a>(
        &'a self,
        manifest: &'a WalSegmentManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()> {
        Box::pin(async move {
            verify_wal_segment_bytes(manifest, &data)?;
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.wal_segments.insert(
                (
                    manifest.cluster_id.clone(),
                    manifest.shard_id,
                    manifest.start_slot,
                    manifest.end_slot,
                ),
                (manifest.clone(), data),
            );
            Ok(())
        })
    }

    fn get_wal_segment<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        start_slot: u64,
        end_slot: u64,
    ) -> ArchiveFuture<'a, (WalSegmentManifest, Vec<u8>)> {
        Box::pin(async move {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((manifest, data)) =
                guard
                    .wal_segments
                    .get(&(cluster_id.to_owned(), shard_id, start_slot, end_slot))
            else {
                return Err(ArchiveError::NotFound(format!(
                    "wal segment {cluster_id}/shard_{shard_id}/{start_slot}..={end_slot}"
                )));
            };
            verify_wal_segment_bytes(manifest, data)?;
            Ok((manifest.clone(), data.clone()))
        })
    }

    fn list_snapshots<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<SnapshotManifest>> {
        Box::pin(async move {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut out: Vec<SnapshotManifest> = guard
                .snapshots
                .iter()
                .filter(|((cid, sid, _), _)| cid == cluster_id && *sid == shard_id)
                .map(|(_, (m, _))| m.clone())
                .collect();
            out.sort_by_key(|m| m.base_slot);
            Ok(out)
        })
    }

    fn list_wal_segments<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<WalSegmentManifest>> {
        Box::pin(async move {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut out: Vec<WalSegmentManifest> = guard
                .wal_segments
                .iter()
                .filter(|((cid, sid, _, _), _)| cid == cluster_id && *sid == shard_id)
                .map(|(_, (m, _))| m.clone())
                .collect();
            out.sort_by_key(|m| (m.start_slot, m.end_slot));
            Ok(out)
        })
    }

    fn delete_before<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        cutoff_timestamp_ms: u64,
    ) -> ArchiveFuture<'a, usize> {
        Box::pin(async move {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let newest_snap = guard
                .snapshots
                .iter()
                .filter(|((cid, sid, _), _)| cid == cluster_id && *sid == shard_id)
                .map(|((_, _, slot), _)| *slot)
                .max();
            let snap_before = guard.snapshots.len();
            guard.snapshots.retain(|(cid, sid, slot), (m, _)| {
                if cid != cluster_id || *sid != shard_id {
                    return true;
                }
                if Some(*slot) == newest_snap {
                    return true;
                }
                m.timestamp_ms >= cutoff_timestamp_ms
            });
            let snap_deleted = snap_before.saturating_sub(guard.snapshots.len());

            let wal_before = guard.wal_segments.len();
            guard.wal_segments.retain(|(cid, sid, _, _), (m, _)| {
                if cid != cluster_id || *sid != shard_id {
                    return true;
                }
                m.timestamp_ms >= cutoff_timestamp_ms
            });
            let wal_deleted = wal_before.saturating_sub(guard.wal_segments.len());
            Ok(snap_deleted + wal_deleted)
        })
    }
}

// ============================================================================
// LocalFsArchiveStore (atomic local disk / NFS archive)
// ============================================================================

/// Filesystem-backed [`SnapshotArchiveStore`] using atomic temp-file `sync_all` + rename.
#[derive(Debug)]
pub struct LocalFsArchiveStore {
    root: PathBuf,
    tmp_seq: AtomicU64,
}

impl LocalFsArchiveStore {
    /// Open or create a local filesystem archive rooted at `root`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, ArchiveError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            tmp_seq: AtomicU64::new(1),
        })
    }

    fn shard_dir(&self, cluster_id: &str, shard_id: usize) -> PathBuf {
        self.root.join(cluster_id).join(format!("shard_{shard_id}"))
    }

    fn atomic_write(&self, path: &Path, bytes: &[u8]) -> Result<(), ArchiveError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("tmp.{seq}"));
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

impl SnapshotArchiveStore for LocalFsArchiveStore {
    fn put_snapshot<'a>(
        &'a self,
        manifest: &'a SnapshotManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()> {
        Box::pin(async move {
            verify_snapshot_bytes(manifest, &data)?;
            let dir = self.shard_dir(&manifest.cluster_id, manifest.shard_id);
            let data_path = dir.join(format!("snap_{:020}.bin", manifest.base_slot));
            let meta_path = dir.join(format!("snap_{:020}.manifest.json", manifest.base_slot));
            let meta_bytes =
                serde_json::to_vec(manifest).map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            // Write payload BEFORE manifest so any reader seeing the manifest sees a complete blob.
            self.atomic_write(&data_path, &data)?;
            self.atomic_write(&meta_path, &meta_bytes)?;
            Ok(())
        })
    }

    fn get_snapshot<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        base_slot: u64,
    ) -> ArchiveFuture<'a, (SnapshotManifest, Vec<u8>)> {
        Box::pin(async move {
            let dir = self.shard_dir(cluster_id, shard_id);
            let meta_path = dir.join(format!("snap_{base_slot:020}.manifest.json"));
            let data_path = dir.join(format!("snap_{base_slot:020}.bin"));
            if !meta_path.exists() || !data_path.exists() {
                return Err(ArchiveError::NotFound(format!(
                    "snapshot {cluster_id}/shard_{shard_id}/slot_{base_slot}"
                )));
            }
            let meta_bytes = fs::read(&meta_path)?;
            let manifest: SnapshotManifest = serde_json::from_slice(&meta_bytes)
                .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            let data = fs::read(&data_path)?;
            verify_snapshot_bytes(&manifest, &data)?;
            Ok((manifest, data))
        })
    }

    fn put_wal_segment<'a>(
        &'a self,
        manifest: &'a WalSegmentManifest,
        data: Vec<u8>,
    ) -> ArchiveFuture<'a, ()> {
        Box::pin(async move {
            verify_wal_segment_bytes(manifest, &data)?;
            let dir = self.shard_dir(&manifest.cluster_id, manifest.shard_id);
            let stem = format!("wal_{:020}_{:020}", manifest.start_slot, manifest.end_slot);
            let data_path = dir.join(format!("{stem}.bin"));
            let meta_path = dir.join(format!("{stem}.manifest.json"));
            let meta_bytes =
                serde_json::to_vec(manifest).map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            self.atomic_write(&data_path, &data)?;
            self.atomic_write(&meta_path, &meta_bytes)?;
            Ok(())
        })
    }

    fn get_wal_segment<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        start_slot: u64,
        end_slot: u64,
    ) -> ArchiveFuture<'a, (WalSegmentManifest, Vec<u8>)> {
        Box::pin(async move {
            let dir = self.shard_dir(cluster_id, shard_id);
            let stem = format!("wal_{start_slot:020}_{end_slot:020}");
            let meta_path = dir.join(format!("{stem}.manifest.json"));
            let data_path = dir.join(format!("{stem}.bin"));
            if !meta_path.exists() || !data_path.exists() {
                return Err(ArchiveError::NotFound(format!(
                    "wal segment {cluster_id}/shard_{shard_id}/{start_slot}..={end_slot}"
                )));
            }
            let meta_bytes = fs::read(&meta_path)?;
            let manifest: WalSegmentManifest = serde_json::from_slice(&meta_bytes)
                .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            let data = fs::read(&data_path)?;
            verify_wal_segment_bytes(&manifest, &data)?;
            Ok((manifest, data))
        })
    }

    fn list_snapshots<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<SnapshotManifest>> {
        Box::pin(async move {
            let dir = self.shard_dir(cluster_id, shard_id);
            if !dir.exists() {
                return Ok(Vec::new());
            }
            let mut out = Vec::new();
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if name.starts_with("snap_") && name.ends_with(".manifest.json") {
                    let bytes = fs::read(&path)?;
                    let manifest: SnapshotManifest = serde_json::from_slice(&bytes)
                        .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
                    out.push(manifest);
                }
            }
            out.sort_by_key(|m| m.base_slot);
            Ok(out)
        })
    }

    fn list_wal_segments<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
    ) -> ArchiveFuture<'a, Vec<WalSegmentManifest>> {
        Box::pin(async move {
            let dir = self.shard_dir(cluster_id, shard_id);
            if !dir.exists() {
                return Ok(Vec::new());
            }
            let mut out = Vec::new();
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if name.starts_with("wal_") && name.ends_with(".manifest.json") {
                    let bytes = fs::read(&path)?;
                    let manifest: WalSegmentManifest = serde_json::from_slice(&bytes)
                        .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
                    out.push(manifest);
                }
            }
            out.sort_by_key(|m| (m.start_slot, m.end_slot));
            Ok(out)
        })
    }

    fn delete_before<'a>(
        &'a self,
        cluster_id: &'a str,
        shard_id: usize,
        cutoff_timestamp_ms: u64,
    ) -> ArchiveFuture<'a, usize> {
        Box::pin(async move {
            let dir = self.shard_dir(cluster_id, shard_id);
            if !dir.exists() {
                return Ok(0);
            }
            let snaps = self.list_snapshots(cluster_id, shard_id).await?;
            let newest = snaps.last().map(|m| m.base_slot);
            let mut deleted = 0_usize;
            for snap in snaps {
                if Some(snap.base_slot) != newest && snap.timestamp_ms < cutoff_timestamp_ms {
                    let _ = fs::remove_file(dir.join(format!("snap_{:020}.bin", snap.base_slot)));
                    let _ = fs::remove_file(
                        dir.join(format!("snap_{:020}.manifest.json", snap.base_slot)),
                    );
                    deleted += 1;
                }
            }
            let wals = self.list_wal_segments(cluster_id, shard_id).await?;
            for wal in wals {
                if wal.timestamp_ms < cutoff_timestamp_ms {
                    let stem = format!("wal_{:020}_{:020}", wal.start_slot, wal.end_slot);
                    let _ = fs::remove_file(dir.join(format!("{stem}.bin")));
                    let _ = fs::remove_file(dir.join(format!("{stem}.manifest.json")));
                    deleted += 1;
                }
            }
            Ok(deleted)
        })
    }
}

// ============================================================================
// ArchiveManager: Backup, PITR Restore, and Learner Bootstrap
// ============================================================================

/// High-level backup, Point-in-Time Recovery (PITR), and Learner archive bootstrap manager.
#[derive(Clone, Debug)]
pub struct ArchiveManager {
    cluster_id: String,
    store: Arc<dyn SnapshotArchiveStore>,
    next_install_id: Arc<AtomicU64>,
}

impl ArchiveManager {
    /// Construct an [`ArchiveManager`] targeting `cluster_id` and `store`.
    #[must_use]
    pub fn new(cluster_id: impl Into<String>, store: Arc<dyn SnapshotArchiveStore>) -> Self {
        Self {
            cluster_id: cluster_id.into(),
            store,
            next_install_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Borrow the underlying [`SnapshotArchiveStore`].
    #[must_use]
    pub fn store(&self) -> &Arc<dyn SnapshotArchiveStore> {
        &self.store
    }

    /// Capture a live MVCC snapshot from `engine` for `shard` in bounded chunks and upload it
    /// to the archive store with an IEEE CRC32 [`SnapshotManifest`].
    pub async fn upload_shard_snapshot(
        &self,
        engine: &RedbShardStore,
        shard: usize,
        timestamp_ms: u64,
    ) -> Result<SnapshotManifest, ArchiveError> {
        let started = Instant::now();
        let mut snapshot_id = 0_u64;
        let mut offset = 0_u64;
        let mut base_slot;
        let mut data = Vec::new();
        loop {
            let chunk = engine
                .export_snapshot_chunk(shard, snapshot_id, offset, ARCHIVE_CHUNK_BYTES)
                .map_err(ArchiveError::Storage)?;
            snapshot_id = chunk.snapshot_id;
            base_slot = chunk.base_slot;
            if offset == 0 {
                let cap = usize::try_from(chunk.total_bytes).unwrap_or(0);
                data.reserve(cap);
            }
            data.extend_from_slice(&chunk.data);
            offset = chunk.offset.saturating_add(chunk.data.len() as u64);
            if chunk.is_last {
                break;
            }
        }
        let manifest = SnapshotManifest {
            cluster_id: self.cluster_id.clone(),
            shard_id: shard,
            base_slot,
            timestamp_ms,
            crc32: crc32(&data),
            byte_len: data.len() as u64,
            format_version: ARCHIVE_SNAPSHOT_FORMAT_VERSION,
        };
        self.store.put_snapshot(&manifest, data).await?;
        record_archive_upload("snapshot", started.elapsed());
        info!(
            cluster_id = %self.cluster_id,
            shard,
            base_slot,
            bytes = manifest.byte_len,
            "uploaded MVCC shard snapshot to archive"
        );
        Ok(manifest)
    }

    /// Serialize and archive a closed contiguous batch of [`ArchivedWalEntry`] slots for PITR.
    pub async fn upload_wal_segment(
        &self,
        shard: usize,
        entries: &[ArchivedWalEntry],
        timestamp_ms: u64,
    ) -> Result<WalSegmentManifest, ArchiveError> {
        let started = Instant::now();
        let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
            return Err(ArchiveError::Corrupt(String::from(
                "cannot archive empty WAL segment",
            )));
        };
        for pair in entries.windows(2) {
            if pair[1].slot != pair[0].slot.saturating_add(1) {
                return Err(ArchiveError::Corrupt(format!(
                    "non-contiguous archived WAL segment slots {} -> {}",
                    pair[0].slot, pair[1].slot
                )));
            }
        }
        let data = serde_json::to_vec(entries).map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
        let manifest = WalSegmentManifest {
            cluster_id: self.cluster_id.clone(),
            shard_id: shard,
            start_slot: first.slot,
            end_slot: last.slot,
            timestamp_ms,
            crc32: crc32(&data),
            byte_len: data.len() as u64,
        };
        self.store.put_wal_segment(&manifest, data).await?;
        record_archive_upload("wal_segment", started.elapsed());
        debug!(
            cluster_id = %self.cluster_id,
            shard,
            start_slot = manifest.start_slot,
            end_slot = manifest.end_slot,
            "uploaded closed WAL segment to archive"
        );
        Ok(manifest)
    }

    /// Point-in-Time Recovery (PITR) restoring `shard` in `target_engine` to exact `target_slot`:
    /// selects the newest archived snapshot with `base_slot <= target_slot`, verifies CRC32,
    /// installs it atomically, replays archived WAL segments through `target_slot`, and flushes
    /// an `Immediate` `redb` checkpoint.
    pub async fn restore_shard_to_slot(
        &self,
        target_engine: &RedbShardStore,
        shard: usize,
        target_slot: u64,
    ) -> Result<u64, ArchiveError> {
        let snaps = self.store.list_snapshots(&self.cluster_id, shard).await?;
        let chosen = snaps
            .into_iter()
            .filter(|m| m.base_slot <= target_slot)
            .max_by_key(|m| m.base_slot)
            .ok_or_else(|| {
                ArchiveError::NotFound(format!(
                    "no archived snapshot for shard {shard} with base_slot <= {target_slot}"
                ))
            })?;
        self.install_archived_snapshot(target_engine, shard, chosen.base_slot)
            .await?;

        let mut applied = chosen.base_slot;
        if applied < target_slot {
            let wals = self
                .store
                .list_wal_segments(&self.cluster_id, shard)
                .await?;
            for seg in wals {
                if seg.end_slot <= applied || seg.start_slot > target_slot {
                    continue;
                }
                let (_, raw) = self
                    .store
                    .get_wal_segment(&self.cluster_id, shard, seg.start_slot, seg.end_slot)
                    .await?;
                let entries: Vec<ArchivedWalEntry> = serde_json::from_slice(&raw)
                    .map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
                let batch: Vec<OpaqueSlotBatch> = entries
                    .into_iter()
                    .filter(|e| e.slot > applied && e.slot <= target_slot)
                    .map(|e| (e.slot, e.entries))
                    .collect();
                if let Some((last, _)) = batch.last() {
                    let next_applied = *last;
                    let _ = target_engine
                        .apply_slots_batch(shard, &batch)
                        .map_err(|e| ArchiveError::Storage(format!("{e:?}")))?;
                    applied = next_applied;
                }
            }
        }
        let cp = target_engine
            .checkpoint(shard)
            .map_err(ArchiveError::Storage)?;
        Ok(cp.max(applied))
    }

    /// Point-in-Time Recovery (PITR) restoring `shard` in `target_engine` to all committed slots
    /// whose timestamp is `<= target_timestamp_ms`.
    pub async fn restore_shard_to_timestamp(
        &self,
        target_engine: &RedbShardStore,
        shard: usize,
        target_timestamp_ms: u64,
    ) -> Result<u64, ArchiveError> {
        let snaps = self.store.list_snapshots(&self.cluster_id, shard).await?;
        let chosen = snaps
            .into_iter()
            .filter(|m| m.timestamp_ms <= target_timestamp_ms)
            .max_by_key(|m| m.base_slot)
            .ok_or_else(|| {
                ArchiveError::NotFound(format!(
                    "no archived snapshot for shard {shard} at or before timestamp {target_timestamp_ms}"
                ))
            })?;
        self.install_archived_snapshot(target_engine, shard, chosen.base_slot)
            .await?;

        let mut applied = chosen.base_slot;
        let wals = self
            .store
            .list_wal_segments(&self.cluster_id, shard)
            .await?;
        for seg in wals {
            if seg.end_slot <= applied {
                continue;
            }
            let (_, raw) = self
                .store
                .get_wal_segment(&self.cluster_id, shard, seg.start_slot, seg.end_slot)
                .await?;
            let entries: Vec<ArchivedWalEntry> =
                serde_json::from_slice(&raw).map_err(|e| ArchiveError::Corrupt(e.to_string()))?;
            let mut batch: Vec<OpaqueSlotBatch> = Vec::new();
            let mut hit_cutoff = false;
            for entry in entries {
                if entry.slot <= applied {
                    continue;
                }
                if entry.timestamp_ms > target_timestamp_ms {
                    hit_cutoff = true;
                    break;
                }
                batch.push((entry.slot, entry.entries));
            }
            if let Some((last, _)) = batch.last() {
                let next_applied = *last;
                let _ = target_engine
                    .apply_slots_batch(shard, &batch)
                    .map_err(|e| ArchiveError::Storage(format!("{e:?}")))?;
                applied = next_applied;
            }
            if hit_cutoff {
                break;
            }
        }
        let cp = target_engine
            .checkpoint(shard)
            .map_err(ArchiveError::Storage)?;
        Ok(cp.max(applied))
    }

    /// Bootstrap a fresh non-voting Learner's [`RedbShardStore`] directly from the newest archived
    /// snapshot plus all subsequent archived WAL segments so it starts nearly caught up without
    /// streaming multi-GB state from the live shard leader.
    pub async fn bootstrap_learner_from_archive(
        &self,
        target_engine: &RedbShardStore,
        shard: usize,
    ) -> Result<u64, ArchiveError> {
        self.restore_shard_to_slot(target_engine, shard, u64::MAX)
            .await
    }

    /// Prune archived snapshots and WAL segments strictly older than `cutoff_timestamp_ms`
    /// while preserving the newest snapshot.
    pub async fn prune_before(
        &self,
        shard: usize,
        cutoff_timestamp_ms: u64,
    ) -> Result<usize, ArchiveError> {
        self.store
            .delete_before(&self.cluster_id, shard, cutoff_timestamp_ms)
            .await
    }

    async fn install_archived_snapshot(
        &self,
        target_engine: &RedbShardStore,
        shard: usize,
        base_slot: u64,
    ) -> Result<(), ArchiveError> {
        let (manifest, data) = self
            .store
            .get_snapshot(&self.cluster_id, shard, base_slot)
            .await?;
        verify_snapshot_bytes(&manifest, &data)?;
        let install_id = self.next_install_id.fetch_add(1, Ordering::Relaxed);
        let total_bytes = data.len() as u64;
        if data.is_empty() {
            let chunk = OpaqueSnapshotChunk {
                snapshot_id: install_id,
                base_slot: manifest.base_slot,
                offset: 0,
                total_bytes: 0,
                data: Vec::new(),
                is_last: true,
            };
            target_engine
                .install_snapshot_chunk(shard, &chunk)
                .map_err(ArchiveError::Storage)?;
            return Ok(());
        }
        let mut offset = 0_usize;
        while offset < data.len() {
            let end = offset.saturating_add(ARCHIVE_CHUNK_BYTES).min(data.len());
            let chunk = OpaqueSnapshotChunk {
                snapshot_id: install_id,
                base_slot: manifest.base_slot,
                offset: offset as u64,
                total_bytes,
                data: data[offset..end].to_vec(),
                is_last: end == data.len(),
            };
            target_engine
                .install_snapshot_chunk(shard, &chunk)
                .map_err(ArchiveError::Storage)?;
            offset = end;
        }
        Ok(())
    }
}
