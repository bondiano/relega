//! `redb`-backed materialized shard storage engine implementing [`OpaqueStateEngine`].
//!
//! Each shard owns an independent ACID `redb::Database` (backed either by a real file on disk
//! or a custom [`redb::StorageBackend`] such as `ClusterFs` for deterministic crash testing).
//! Committed `Command::OpaqueLog` batches execute in exact consensus slot order inside one
//! `redb::WriteTransaction` alongside `meta.applied_slot`, linearizable `ReadIndex` queries
//! execute directly against non-blocking `redb::ReadTransaction` MVCC snapshots, and multi-GB
//! catch-up snapshots stream in bounded chunks with `O(chunk_size)` memory.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use redb::{Builder, Database, ReadableDatabase, ReadableTable, StorageBackend, TableDefinition};
use relega_cluster_net::{OpaqueSnapshotChunk, OpaqueStateEngine};
use serde::{Deserialize, Serialize};

use crate::metadata::{
    METADATA_LOG_NAMESPACE, MetadataOp, MetadataReply, MetadataState, apply_metadata_op,
    range_contains,
};
use crate::protocol::{
    DURABLE_LOG_NAMESPACE, DurableLogOp, DurableQuery, DurableReply, WireDurableError,
    WireDurableReceipt,
};
use crate::redb_apply::{apply_op, run_query};
use relega_storage::ScheduleRecord;

/// Metadata table (`"applied_slot"`, etc.).
pub(crate) const META_TABLE: TableDefinition<'_, &str, u64> = TableDefinition::new("meta");
/// Persisted [`relega_storage::DurableActor`] snapshots keyed by `address`.
pub(crate) const ACTORS_TABLE: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("actors");
/// Per-address FIFO inbox entries keyed by `(address, seq)`.
pub(crate) const INBOX_TABLE: TableDefinition<'_, (&str, u64), &[u8]> =
    TableDefinition::new("inbox");
/// Admission deduplication receipts keyed by `receipt_key`.
pub(crate) const RECEIPTS_TABLE: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("receipts");
/// Secondary expiry index `(expires_at_ms, receipt_key)` for `O(expired)` pruning.
pub(crate) const RECEIPT_EXPIRY_TABLE: TableDefinition<'_, (u64, &str), u8> =
    TableDefinition::new("receipt_expiry");
/// Ordered outbox effects keyed by `(address, seq, index)`.
pub(crate) const OUTBOX_TABLE: TableDefinition<'_, (&str, u64, u64), &[u8]> =
    TableDefinition::new("outbox");
/// Unique domain operation keys preventing double-execution across retries.
pub(crate) const DOMAIN_OPS_TABLE: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("domain_ops");
/// Per-stream metadata (`earliest_pos`, `latest_pos`, `checkpoint`, `next_checkpoint_gen`).
pub(crate) const STREAMS_META_TABLE: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("streams_meta");
/// Committed fact stream events keyed by `(stream_id, position)`.
pub(crate) const STREAMS_EVENTS_TABLE: TableDefinition<'_, (&str, u64), &[u8]> =
    TableDefinition::new("streams_events");
/// Verifiable CRC32 checkpoints keyed by `(stream_id, generation)`.
pub(crate) const CHECKPOINTS_TABLE: TableDefinition<'_, (&str, u64), &[u8]> =
    TableDefinition::new("checkpoints");
/// Shared durable stream subscriptions including cross-worker in-flight tracker.
pub(crate) const SUBSCRIPTIONS_TABLE: TableDefinition<'_, (&str, &str), &[u8]> =
    TableDefinition::new("subscriptions");
/// Confirmed monotonic ingress source offsets keyed by `source_stream`.
pub(crate) const SOURCE_OFFSETS_TABLE: TableDefinition<'_, &str, i64> =
    TableDefinition::new("source_offsets");
/// Durable schedule records keyed by `schedule_id`.
pub(crate) const SCHEDULES_TABLE: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("schedules");
/// Secondary active-schedule index `(next_run_ms, schedule_id)` for `O(due)` scans.
pub(crate) const TIMERS_INDEX_TABLE: TableDefinition<'_, (u64, &str), u8> =
    TableDefinition::new("timers_index");
/// Dirty actor address bitmask (`DIRTY_FLAG_*`) for `O(dirty)` HRW worker discovery.
pub(crate) const DIRTY_KEYS_TABLE: TableDefinition<'_, &str, u8> =
    TableDefinition::new("dirty_keys");
/// Control-plane metadata table storing `"metadata_state"` (Shard 0) and `"shard_fence"` (data shards).
pub(crate) const METADATA_TABLE: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("cluster_meta");
/// Crash-safe staging table for replicated online split/merge `ImportRangeChunk` transfers.
pub(crate) const SPLIT_STAGING_TABLE: TableDefinition<'_, (u64, u32), &[u8]> =
    TableDefinition::new("split_staging");

pub(crate) const META_APPLIED_SLOT_KEY: &str = "applied_slot";
pub(crate) const META_STATE_KEY: &str = "metadata_state";
pub(crate) const SHARD_FENCE_KEY: &str = "shard_fence";
const SNAP_MAGIC: [u8; 4] = *b"RLRS";
const SNAP_VERSION: u16 = 1;

/// Persisted receipt row inside [`RECEIPTS_TABLE`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredReceipt {
    pub(crate) record: WireDurableReceipt,
    pub(crate) payload: Vec<u8>,
    pub(crate) source_stream: Option<String>,
    pub(crate) expires_at_ms: Option<u64>,
}

/// Persisted stream metadata row inside [`STREAMS_META_TABLE`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct StoredStreamMeta {
    pub(crate) earliest_pos: u64,
    pub(crate) latest_pos: u64,
    pub(crate) checkpoint: Option<relega_storage::StreamCheckpoint>,
    pub(crate) next_checkpoint_gen: u64,
}

/// Persisted shared subscription state inside [`SUBSCRIPTIONS_TABLE`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredSubscription {
    pub(crate) acked_pos: u64,
    pub(crate) max_in_flight: usize,
    pub(crate) delivered: BTreeSet<u64>,
    pub(crate) buffered_acks: BTreeSet<u64>,
}

struct ExportSession {
    shard: usize,
    base_slot: u64,
    total_bytes: u64,
    path: PathBuf,
}

struct InstallSession {
    shard: usize,
    base_slot: u64,
    expected_offset: u64,
    path: PathBuf,
}

/// Errors opening or operating a [`RedbShardStore`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// Filesystem I/O error.
    #[error("store I/O error: {0}")]
    Io(#[from] io::Error),
    /// Embedded `redb` database error.
    #[error("redb database error: {0}")]
    Redb(String),
    /// Requested shard is not opened in this store.
    #[error("shard {0} is not mounted in RedbShardStore")]
    UnknownShard(usize),
}

/// Multi-shard Bifrost state engine backed by one ACID `redb::Database` per hosted shard.
pub struct RedbShardStore {
    staging_dir: PathBuf,
    shards: Mutex<BTreeMap<usize, Arc<Database>>>,
    next_snapshot_id: AtomicU64,
    exports: Mutex<BTreeMap<u64, ExportSession>>,
    installs: Mutex<BTreeMap<(usize, u64), InstallSession>>,
}

impl fmt::Debug for RedbShardStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shard_ids: Vec<usize> = self
            .shards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect();
        f.debug_struct("RedbShardStore")
            .field("staging_dir", &self.staging_dir)
            .field("shards", &shard_ids)
            .finish_non_exhaustive()
    }
}

impl RedbShardStore {
    /// Open or create file-backed `redb` databases (`shard_{s}.redb`) inside `dir` for all `shards`.
    pub fn open(
        dir: impl AsRef<Path>,
        shards: impl IntoIterator<Item = usize>,
    ) -> Result<Self, StoreError> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let staging_dir = dir.join(".snap_staging");
        fs::create_dir_all(&staging_dir)?;
        let mut map = BTreeMap::new();
        for shard in shards {
            let db_path = dir.join(format!("shard_{shard}.redb"));
            let db = Builder::new()
                .create(&db_path)
                .map_err(|e| StoreError::Redb(e.to_string()))?;
            init_all_tables(&db)?;
            map.insert(shard, Arc::new(db));
        }
        Ok(Self {
            staging_dir,
            shards: Mutex::new(map),
            next_snapshot_id: AtomicU64::new(1),
            exports: Mutex::new(BTreeMap::new()),
            installs: Mutex::new(BTreeMap::new()),
        })
    }

    /// Open a single-shard `RedbShardStore` backed by a custom [`StorageBackend`]
    /// (for example a deterministic page-cache crash-modeling `ClusterFs` backend).
    pub fn open_with_backend<B>(
        staging_dir: impl AsRef<Path>,
        shard: usize,
        backend: B,
    ) -> Result<Self, StoreError>
    where
        B: StorageBackend + 'static,
    {
        let staging_dir = staging_dir.as_ref().to_path_buf();
        fs::create_dir_all(&staging_dir)?;
        let db = Builder::new()
            .create_with_backend(backend)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        init_all_tables(&db)?;
        let mut map = BTreeMap::new();
        map.insert(shard, Arc::new(db));
        Ok(Self {
            staging_dir,
            shards: Mutex::new(map),
            next_snapshot_id: AtomicU64::new(1),
            exports: Mutex::new(BTreeMap::new()),
            installs: Mutex::new(BTreeMap::new()),
        })
    }

    /// Dynamically mount a new file-backed shard database at runtime (used by online split/rebalance).
    pub fn mount_shard(&self, dir: impl AsRef<Path>, shard: usize) -> Result<(), StoreError> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let db_path = dir.join(format!("shard_{shard}.redb"));
        let db = Builder::new()
            .create(&db_path)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        init_all_tables(&db)?;
        self.shards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, Arc::new(db));
        Ok(())
    }

    /// Dynamically mount a shard database backed by a custom [`StorageBackend`]
    /// (for deterministic multi-shard and online-split crash-FS simulations).
    pub fn mount_shard_with_backend<B>(&self, shard: usize, backend: B) -> Result<(), StoreError>
    where
        B: StorageBackend + 'static,
    {
        let db = Builder::new()
            .create_with_backend(backend)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        init_all_tables(&db)?;
        self.shards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(shard, Arc::new(db));
        Ok(())
    }

    /// Unmount a shard database cleanly at runtime.
    pub fn unmount_shard(&self, shard: usize) -> bool {
        self.shards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&shard)
            .is_some()
    }

    /// List all shard IDs currently mounted in this store.
    #[must_use]
    pub fn mounted_shards(&self) -> Vec<usize> {
        self.shards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    fn shard_db(&self, shard: usize) -> Result<Arc<Database>, StoreError> {
        self.shards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&shard)
            .cloned()
            .ok_or(StoreError::UnknownShard(shard))
    }

    /// Direct local MVCC read of `applied_slot` for `shard` (`0` if unmounted or empty).
    #[must_use]
    pub fn applied_slot_for(&self, shard: usize) -> u64 {
        let Ok(db) = self.shard_db(shard) else {
            return 0;
        };
        let Ok(rtx) = db.begin_read() else {
            return 0;
        };
        let Ok(meta) = rtx.open_table(META_TABLE) else {
            return 0;
        };
        meta.get(META_APPLIED_SLOT_KEY)
            .ok()
            .flatten()
            .map_or(0, |v| v.value())
    }

    /// Export a consistent non-blocking MVCC slice of all rows in `[range_lo, range_hi)` on
    /// `shard`, framed into bounded `chunk_bytes` pieces ready for replicated [`DurableLogOp::ImportRangeChunk`].
    pub fn export_key_range_chunks(
        &self,
        shard: usize,
        range_lo: &[u8],
        range_hi: &[u8],
        chunk_bytes: usize,
    ) -> Result<(u64, Vec<Vec<u8>>), StoreError> {
        let db = self.shard_db(shard)?;
        let (base_slot, payload) =
            export_mvcc_range_bytes(&db, range_lo, range_hi).map_err(StoreError::Redb)?;
        let chunk_size = chunk_bytes.clamp(1024, 512 * 1024);
        let mut chunks: Vec<Vec<u8>> = payload.chunks(chunk_size).map(<[u8]>::to_vec).collect();
        if chunks.is_empty() {
            chunks.push(Vec::new());
        }
        Ok((base_slot, chunks))
    }
}

fn init_all_tables(db: &Database) -> Result<(), StoreError> {
    let wtx = db
        .begin_write()
        .map_err(|e| StoreError::Redb(e.to_string()))?;
    {
        let _ = wtx
            .open_table(META_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(ACTORS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(INBOX_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(RECEIPTS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(RECEIPT_EXPIRY_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(OUTBOX_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(DOMAIN_OPS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(STREAMS_META_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(STREAMS_EVENTS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(CHECKPOINTS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(SUBSCRIPTIONS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(SOURCE_OFFSETS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(SCHEDULES_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(TIMERS_INDEX_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(DIRTY_KEYS_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(METADATA_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
        let _ = wtx
            .open_table(SPLIT_STAGING_TABLE)
            .map_err(|e| StoreError::Redb(e.to_string()))?;
    }
    wtx.commit().map_err(|e| StoreError::Redb(e.to_string()))?;
    Ok(())
}

impl OpaqueStateEngine for RedbShardStore {
    fn apply_batch(&self, shard: usize, slot: u64, entries: &[(u64, &[u8])]) -> Vec<Vec<u8>> {
        let Ok(db) = self.shard_db(shard) else {
            return vec![Vec::new(); entries.len()];
        };
        let Ok(wtx) = db.begin_write() else {
            return vec![Vec::new(); entries.len()];
        };
        let already_applied = wtx
            .open_table(META_TABLE)
            .ok()
            .and_then(|t| {
                t.get(META_APPLIED_SLOT_KEY)
                    .ok()
                    .flatten()
                    .map(|v| v.value())
            })
            .unwrap_or(0);
        if slot <= already_applied {
            // Idempotent crash-recovery skip: this slot was already durably committed to redb.
            return vec![Vec::new(); entries.len()];
        }

        let mut replies = Vec::with_capacity(entries.len());
        for &(namespace, payload) in entries {
            if namespace == DURABLE_LOG_NAMESPACE {
                let reply = match serde_json::from_slice::<DurableLogOp>(payload) {
                    Ok(op) => apply_op(&wtx, op),
                    Err(err) => DurableReply::Err(WireDurableError::Storage(format!(
                        "corrupt DurableLogOp: {err}"
                    ))),
                };
                replies.push(serde_json::to_vec(&reply).unwrap_or_default());
            } else if namespace == METADATA_LOG_NAMESPACE {
                let reply = apply_metadata_entry(&wtx, payload);
                replies.push(serde_json::to_vec(&reply).unwrap_or_default());
            } else {
                replies.push(Vec::new());
            }
        }
        if let Ok(mut meta) = wtx.open_table(META_TABLE) {
            let _ = meta.insert(META_APPLIED_SLOT_KEY, slot);
        }
        if wtx.commit().is_err() {
            return vec![Vec::new(); entries.len()];
        }
        replies
    }

    fn query(&self, shard: usize, _at_slot: u64, request: &[u8]) -> Result<Vec<u8>, String> {
        let db = self.shard_db(shard).map_err(|e| e.to_string())?;
        let req: DurableQuery =
            serde_json::from_slice(request).map_err(|e| format!("decode query: {e}"))?;
        let rtx = db.begin_read().map_err(|e| e.to_string())?;
        let reply = run_query(&rtx, req);
        serde_json::to_vec(&reply).map_err(|e| e.to_string())
    }

    fn applied_slot(&self, shard: usize) -> u64 {
        self.applied_slot_for(shard)
    }

    fn export_snapshot_chunk(
        &self,
        shard: usize,
        snapshot_id: u64,
        offset: u64,
        max_bytes: usize,
    ) -> Result<OpaqueSnapshotChunk, String> {
        let max_bytes = max_bytes.clamp(1024, 1024 * 1024);
        let snap_id = if snapshot_id == 0 {
            let id = self.next_snapshot_id.fetch_add(1, Ordering::Relaxed);
            let db = self.shard_db(shard).map_err(|e| e.to_string())?;
            let path = self
                .staging_dir
                .join(format!("export_s{shard}_id{id}.snap"));
            let (base_slot, total_bytes) = stream_mvcc_to_file(&db, &path)?;
            self.exports
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    id,
                    ExportSession {
                        shard,
                        base_slot,
                        total_bytes,
                        path,
                    },
                );
            id
        } else {
            snapshot_id
        };

        let (base_slot, total_bytes, path) = {
            let guard = self.exports.lock().unwrap_or_else(PoisonError::into_inner);
            let sess = guard
                .get(&snap_id)
                .ok_or_else(|| format!("unknown snapshot export session {snap_id}"))?;
            if sess.shard != shard {
                return Err(String::from("snapshot session shard mismatch"));
            }
            (sess.base_slot, sess.total_bytes, sess.path.clone())
        };

        if offset > total_bytes {
            return Err(format!("snapshot offset {offset} > total {total_bytes}"));
        }
        let remaining = total_bytes - offset;
        let to_read = usize::try_from(remaining)
            .unwrap_or(max_bytes)
            .min(max_bytes);
        let mut buf = vec![0_u8; to_read];
        let mut file = File::open(&path).map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;
        file.read_exact(&mut buf).map_err(|e| e.to_string())?;

        let is_last = offset.saturating_add(to_read as u64) >= total_bytes;
        if is_last
            && let Some(done) = self
                .exports
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&snap_id)
        {
            let _ = fs::remove_file(done.path);
        }

        Ok(OpaqueSnapshotChunk {
            snapshot_id: snap_id,
            base_slot,
            offset,
            total_bytes,
            data: buf,
            is_last,
        })
    }

    fn install_snapshot_chunk(
        &self,
        shard: usize,
        chunk: &OpaqueSnapshotChunk,
    ) -> Result<(), String> {
        let key = (shard, chunk.snapshot_id);
        let path = {
            let mut installs = self.installs.lock().unwrap_or_else(PoisonError::into_inner);
            let sess = installs.entry(key).or_insert_with(|| InstallSession {
                shard,
                base_slot: chunk.base_slot,
                expected_offset: 0,
                path: self
                    .staging_dir
                    .join(format!("install_s{shard}_id{}.snap", chunk.snapshot_id)),
            });
            if sess.shard != shard || sess.base_slot != chunk.base_slot {
                return Err(String::from("snapshot install metadata mismatch"));
            }
            if chunk.offset != sess.expected_offset {
                return Err(format!(
                    "out-of-order snapshot chunk: expected offset {}, got {}",
                    sess.expected_offset, chunk.offset
                ));
            }
            let mut f = if chunk.offset == 0 {
                File::create(&sess.path).map_err(|e| e.to_string())?
            } else {
                fs::OpenOptions::new()
                    .append(true)
                    .open(&sess.path)
                    .map_err(|e| e.to_string())?
            };
            f.write_all(&chunk.data).map_err(|e| e.to_string())?;
            sess.expected_offset = sess.expected_offset.saturating_add(chunk.data.len() as u64);
            sess.path.clone()
        };

        if chunk.is_last {
            let db = self.shard_db(shard).map_err(|e| e.to_string())?;
            let res = load_mvcc_from_file(&db, &path, chunk.base_slot);
            if let Some(done) = self
                .installs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key)
            {
                let _ = fs::remove_file(done.path);
            }
            res?;
        }
        Ok(())
    }
}

fn write_u32(w: &mut BufWriter<File>, v: u32) -> Result<(), String> {
    w.write_all(&v.to_be_bytes()).map_err(|e| e.to_string())
}

fn write_u64(w: &mut BufWriter<File>, v: u64) -> Result<(), String> {
    w.write_all(&v.to_be_bytes()).map_err(|e| e.to_string())
}

fn write_bytes(w: &mut BufWriter<File>, b: &[u8]) -> Result<(), String> {
    let len = u32::try_from(b.len()).map_err(|_| String::from("snapshot field too large"))?;
    write_u32(w, len)?;
    w.write_all(b).map_err(|e| e.to_string())
}

fn read_u8(r: &mut BufReader<File>) -> Result<Option<u8>, String> {
    let mut b = [0_u8; 1];
    match r.read(&mut b) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(b[0])),
        Err(e) => Err(e.to_string()),
    }
}

fn read_u32(r: &mut BufReader<File>) -> Result<u32, String> {
    let mut b = [0_u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_be_bytes(b))
}

fn read_u64(r: &mut BufReader<File>) -> Result<u64, String> {
    let mut b = [0_u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_be_bytes(b))
}

fn read_i64(r: &mut BufReader<File>) -> Result<i64, String> {
    let mut b = [0_u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(i64::from_be_bytes(b))
}

fn read_bytes(r: &mut BufReader<File>) -> Result<Vec<u8>, String> {
    let len = read_u32(r)? as usize;
    let mut buf = vec![0_u8; len];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

fn read_string(r: &mut BufReader<File>) -> Result<String, String> {
    let raw = read_bytes(r)?;
    String::from_utf8(raw).map_err(|e| e.to_string())
}

#[expect(
    clippy::too_many_lines,
    reason = "streams all 15 redb MVCC tables directly to a buffered file without RAM cloning"
)]
fn stream_mvcc_to_file(db: &Database, path: &Path) -> Result<(u64, u64), String> {
    let rtx = db.begin_read().map_err(|e| e.to_string())?;
    let base_slot = rtx
        .open_table(META_TABLE)
        .ok()
        .and_then(|t| {
            t.get(META_APPLIED_SLOT_KEY)
                .ok()
                .flatten()
                .map(|v| v.value())
        })
        .unwrap_or(0);

    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut w = BufWriter::with_capacity(64 * 1024, file);
    w.write_all(&SNAP_MAGIC).map_err(|e| e.to_string())?;
    w.write_all(&SNAP_VERSION.to_be_bytes())
        .map_err(|e| e.to_string())?;
    write_u64(&mut w, base_slot)?;

    // Tag 1: ACTORS_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(ACTORS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[1]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 2: INBOX_TABLE ((&str, u64) -> &[u8])
    for row in rtx
        .open_table(INBOX_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (addr, seq) = k.value();
        w.write_all(&[2]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, addr.as_bytes())?;
        write_u64(&mut w, seq)?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 3: RECEIPTS_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(RECEIPTS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[3]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 4: RECEIPT_EXPIRY_TABLE ((u64, &str) -> u8)
    for row in rtx
        .open_table(RECEIPT_EXPIRY_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (exp, rkey) = k.value();
        w.write_all(&[4]).map_err(|e| e.to_string())?;
        write_u64(&mut w, exp)?;
        write_bytes(&mut w, rkey.as_bytes())?;
        w.write_all(&[v.value()]).map_err(|e| e.to_string())?;
    }
    // Tag 5: OUTBOX_TABLE ((&str, u64, u64) -> &[u8])
    for row in rtx
        .open_table(OUTBOX_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (addr, seq, idx) = k.value();
        w.write_all(&[5]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, addr.as_bytes())?;
        write_u64(&mut w, seq)?;
        write_u64(&mut w, idx)?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 6: DOMAIN_OPS_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(DOMAIN_OPS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[6]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 7: STREAMS_META_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(STREAMS_META_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[7]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 8: STREAMS_EVENTS_TABLE ((&str, u64) -> &[u8])
    for row in rtx
        .open_table(STREAMS_EVENTS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (sid, pos) = k.value();
        w.write_all(&[8]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, sid.as_bytes())?;
        write_u64(&mut w, pos)?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 9: CHECKPOINTS_TABLE ((&str, u64) -> &[u8])
    for row in rtx
        .open_table(CHECKPOINTS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (sid, gen_id) = k.value();
        w.write_all(&[9]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, sid.as_bytes())?;
        write_u64(&mut w, gen_id)?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 10: SUBSCRIPTIONS_TABLE ((&str, &str) -> &[u8])
    for row in rtx
        .open_table(SUBSCRIPTIONS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (sub_id, sid) = k.value();
        w.write_all(&[10]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, sub_id.as_bytes())?;
        write_bytes(&mut w, sid.as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 11: SOURCE_OFFSETS_TABLE (&str -> i64)
    for row in rtx
        .open_table(SOURCE_OFFSETS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[11]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        w.write_all(&v.value().to_be_bytes())
            .map_err(|e| e.to_string())?;
    }
    // Tag 12: SCHEDULES_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(SCHEDULES_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[12]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }
    // Tag 13: TIMERS_INDEX_TABLE ((u64, &str) -> u8)
    for row in rtx
        .open_table(TIMERS_INDEX_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (run_ms, sid) = k.value();
        w.write_all(&[13]).map_err(|e| e.to_string())?;
        write_u64(&mut w, run_ms)?;
        write_bytes(&mut w, sid.as_bytes())?;
        w.write_all(&[v.value()]).map_err(|e| e.to_string())?;
    }
    // Tag 14: DIRTY_KEYS_TABLE (&str -> u8)
    for row in rtx
        .open_table(DIRTY_KEYS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[14]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        w.write_all(&[v.value()]).map_err(|e| e.to_string())?;
    }
    // Tag 15: METADATA_TABLE (&str -> &[u8])
    for row in rtx
        .open_table(METADATA_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        w.write_all(&[15]).map_err(|e| e.to_string())?;
        write_bytes(&mut w, k.value().as_bytes())?;
        write_bytes(&mut w, v.value())?;
    }

    w.flush().map_err(|e| e.to_string())?;
    let total_bytes = fs::metadata(path).map_err(|e| e.to_string())?.len();
    Ok((base_slot, total_bytes))
}

#[expect(
    clippy::too_many_lines,
    reason = "atomically replaces all 15 redb tables from a buffered MVCC snapshot stream"
)]
fn load_mvcc_from_file(db: &Database, path: &Path, expected_base_slot: u64) -> Result<(), String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut r = BufReader::with_capacity(64 * 1024, file);
    let mut magic = [0_u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if magic != SNAP_MAGIC {
        return Err(String::from("invalid redb snapshot magic"));
    }
    let mut ver_b = [0_u8; 2];
    r.read_exact(&mut ver_b).map_err(|e| e.to_string())?;
    let ver = u16::from_be_bytes(ver_b);
    if ver != SNAP_VERSION {
        return Err(format!("unsupported redb snapshot version {ver}"));
    }
    let snap_slot = read_u64(&mut r)?;
    let final_slot = snap_slot.max(expected_base_slot);

    let wtx = db.begin_write().map_err(|e| e.to_string())?;
    // Clear existing tables cleanly before inserting streamed snapshot rows.
    let _ = wtx.delete_table(ACTORS_TABLE);
    let _ = wtx.delete_table(INBOX_TABLE);
    let _ = wtx.delete_table(RECEIPTS_TABLE);
    let _ = wtx.delete_table(RECEIPT_EXPIRY_TABLE);
    let _ = wtx.delete_table(OUTBOX_TABLE);
    let _ = wtx.delete_table(DOMAIN_OPS_TABLE);
    let _ = wtx.delete_table(STREAMS_META_TABLE);
    let _ = wtx.delete_table(STREAMS_EVENTS_TABLE);
    let _ = wtx.delete_table(CHECKPOINTS_TABLE);
    let _ = wtx.delete_table(SUBSCRIPTIONS_TABLE);
    let _ = wtx.delete_table(SOURCE_OFFSETS_TABLE);
    let _ = wtx.delete_table(SCHEDULES_TABLE);
    let _ = wtx.delete_table(TIMERS_INDEX_TABLE);
    let _ = wtx.delete_table(DIRTY_KEYS_TABLE);
    let _ = wtx.delete_table(METADATA_TABLE);

    {
        let mut t_actors = wtx.open_table(ACTORS_TABLE).map_err(|e| e.to_string())?;
        let mut t_inbox = wtx.open_table(INBOX_TABLE).map_err(|e| e.to_string())?;
        let mut t_rcpt = wtx.open_table(RECEIPTS_TABLE).map_err(|e| e.to_string())?;
        let mut t_rcpt_exp = wtx
            .open_table(RECEIPT_EXPIRY_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_outbox = wtx.open_table(OUTBOX_TABLE).map_err(|e| e.to_string())?;
        let mut t_ops = wtx
            .open_table(DOMAIN_OPS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_smeta = wtx
            .open_table(STREAMS_META_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_sev = wtx
            .open_table(STREAMS_EVENTS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_cp = wtx
            .open_table(CHECKPOINTS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_sub = wtx
            .open_table(SUBSCRIPTIONS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_src = wtx
            .open_table(SOURCE_OFFSETS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_sched = wtx.open_table(SCHEDULES_TABLE).map_err(|e| e.to_string())?;
        let mut t_timers = wtx
            .open_table(TIMERS_INDEX_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_dirty = wtx
            .open_table(DIRTY_KEYS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut t_cluster_meta = wtx.open_table(METADATA_TABLE).map_err(|e| e.to_string())?;

        while let Some(tag) = read_u8(&mut r)? {
            match tag {
                1 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_actors
                        .insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                2 => {
                    let addr = read_string(&mut r)?;
                    let seq = read_u64(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_inbox
                        .insert((addr.as_str(), seq), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                3 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_rcpt
                        .insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                4 => {
                    let exp = read_u64(&mut r)?;
                    let rkey = read_string(&mut r)?;
                    let flag = read_u8(&mut r)?.ok_or_else(|| String::from("truncated expiry"))?;
                    t_rcpt_exp
                        .insert((exp, rkey.as_str()), flag)
                        .map_err(|e| e.to_string())?;
                }
                5 => {
                    let addr = read_string(&mut r)?;
                    let seq = read_u64(&mut r)?;
                    let idx = read_u64(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_outbox
                        .insert((addr.as_str(), seq, idx), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                6 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_ops
                        .insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                7 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_smeta
                        .insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                8 => {
                    let sid = read_string(&mut r)?;
                    let pos = read_u64(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_sev
                        .insert((sid.as_str(), pos), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                9 => {
                    let sid = read_string(&mut r)?;
                    let gen_id = read_u64(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_cp.insert((sid.as_str(), gen_id), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                10 => {
                    let sub_id = read_string(&mut r)?;
                    let sid = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_sub
                        .insert((sub_id.as_str(), sid.as_str()), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                11 => {
                    let k = read_string(&mut r)?;
                    let v = read_i64(&mut r)?;
                    t_src.insert(k.as_str(), v).map_err(|e| e.to_string())?;
                }
                12 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_sched
                        .insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                13 => {
                    let run_ms = read_u64(&mut r)?;
                    let sid = read_string(&mut r)?;
                    let flag = read_u8(&mut r)?.ok_or_else(|| String::from("truncated timer"))?;
                    t_timers
                        .insert((run_ms, sid.as_str()), flag)
                        .map_err(|e| e.to_string())?;
                }
                14 => {
                    let k = read_string(&mut r)?;
                    let flag = read_u8(&mut r)?.ok_or_else(|| String::from("truncated dirty"))?;
                    t_dirty
                        .insert(k.as_str(), flag)
                        .map_err(|e| e.to_string())?;
                }
                15 => {
                    let k = read_string(&mut r)?;
                    let v = read_bytes(&mut r)?;
                    t_cluster_meta
                        .insert(k.as_str(), v.as_slice())
                        .map_err(|e| e.to_string())?;
                }
                other => return Err(format!("unknown snapshot table tag {other}")),
            }
        }
    }
    {
        let mut meta = wtx.open_table(META_TABLE).map_err(|e| e.to_string())?;
        meta.insert(META_APPLIED_SLOT_KEY, final_slot)
            .map_err(|e| e.to_string())?;
    }
    wtx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

fn apply_metadata_entry(wtx: &redb::WriteTransaction, payload: &[u8]) -> MetadataReply {
    let op = match serde_json::from_slice::<MetadataOp>(payload) {
        Ok(op) => op,
        Err(err) => return MetadataReply::Err(format!("corrupt MetadataOp: {err}")),
    };
    let mut state = match wtx.open_table(METADATA_TABLE) {
        Ok(tbl) => match tbl.get(META_STATE_KEY) {
            Ok(Some(raw)) => match serde_json::from_slice::<MetadataState>(raw.value()) {
                Ok(st) => st,
                Err(err) => return MetadataReply::Err(format!("corrupt MetadataState: {err}")),
            },
            Ok(None) => MetadataState::default(),
            Err(err) => return MetadataReply::Err(err.to_string()),
        },
        Err(err) => return MetadataReply::Err(err.to_string()),
    };
    let reply = apply_metadata_op(&mut state, op);
    if !matches!(reply, MetadataReply::Err(_)) {
        let Ok(bytes) = serde_json::to_vec(&state) else {
            return MetadataReply::Err(String::from("failed to encode MetadataState"));
        };
        if let Ok(mut tbl) = wtx.open_table(METADATA_TABLE) {
            let _ = tbl.insert(META_STATE_KEY, bytes.as_slice());
        }
    }
    reply
}

fn stream_routing_key(stream_id: &str) -> &str {
    stream_id.strip_prefix("es:").unwrap_or(stream_id)
}

fn write_u32_vec(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn write_u64_vec(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn write_bytes_vec(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), String> {
    let len = u32::try_from(bytes.len()).map_err(|_| String::from("range field too large"))?;
    write_u32_vec(out, len);
    out.extend_from_slice(bytes);
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "filters all 14 data tables by [range_lo, range_hi) inside one consistent MVCC ReadTransaction"
)]
fn export_mvcc_range_bytes(
    db: &Database,
    range_lo: &[u8],
    range_hi: &[u8],
) -> Result<(u64, Vec<u8>), String> {
    let rtx = db.begin_read().map_err(|e| e.to_string())?;
    let base_slot = rtx
        .open_table(META_TABLE)
        .ok()
        .and_then(|t| {
            t.get(META_APPLIED_SLOT_KEY)
                .ok()
                .flatten()
                .map(|v| v.value())
        })
        .unwrap_or(0);

    let mut out = Vec::new();
    out.extend_from_slice(&SNAP_MAGIC);
    out.extend_from_slice(&SNAP_VERSION.to_be_bytes());
    write_u64_vec(&mut out, base_slot);

    for row in rtx
        .open_table(ACTORS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        if range_contains(range_lo, range_hi, k.value().as_bytes()) {
            out.push(1);
            write_bytes_vec(&mut out, k.value().as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(INBOX_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (addr, seq) = k.value();
        if range_contains(range_lo, range_hi, addr.as_bytes()) {
            out.push(2);
            write_bytes_vec(&mut out, addr.as_bytes())?;
            write_u64_vec(&mut out, seq);
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    let mut moved_receipts = BTreeSet::new();
    for row in rtx
        .open_table(RECEIPTS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let stored: StoredReceipt = serde_json::from_slice(v.value()).map_err(|e| e.to_string())?;
        if range_contains(range_lo, range_hi, stored.record.address.as_bytes()) {
            moved_receipts.insert(k.value().to_owned());
            out.push(3);
            write_bytes_vec(&mut out, k.value().as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(RECEIPT_EXPIRY_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (exp, rkey) = k.value();
        if moved_receipts.contains(rkey) {
            out.push(4);
            write_u64_vec(&mut out, exp);
            write_bytes_vec(&mut out, rkey.as_bytes())?;
            out.push(v.value());
        }
    }
    for row in rtx
        .open_table(OUTBOX_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (addr, seq, idx) = k.value();
        if range_contains(range_lo, range_hi, addr.as_bytes()) {
            out.push(5);
            write_bytes_vec(&mut out, addr.as_bytes())?;
            write_u64_vec(&mut out, seq);
            write_u64_vec(&mut out, idx);
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    // Preserve domain-op uniqueness and monotonic source offsets across split boundaries.
    for row in rtx
        .open_table(DOMAIN_OPS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        out.push(6);
        write_bytes_vec(&mut out, k.value().as_bytes())?;
        write_bytes_vec(&mut out, v.value())?;
    }
    for row in rtx
        .open_table(STREAMS_META_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        if range_contains(range_lo, range_hi, stream_routing_key(k.value()).as_bytes()) {
            out.push(7);
            write_bytes_vec(&mut out, k.value().as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(STREAMS_EVENTS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (sid, pos) = k.value();
        if range_contains(range_lo, range_hi, stream_routing_key(sid).as_bytes()) {
            out.push(8);
            write_bytes_vec(&mut out, sid.as_bytes())?;
            write_u64_vec(&mut out, pos);
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(CHECKPOINTS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (sid, gen_id) = k.value();
        if range_contains(range_lo, range_hi, stream_routing_key(sid).as_bytes()) {
            out.push(9);
            write_bytes_vec(&mut out, sid.as_bytes())?;
            write_u64_vec(&mut out, gen_id);
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(SUBSCRIPTIONS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (sub_id, sid) = k.value();
        if range_contains(range_lo, range_hi, stream_routing_key(sid).as_bytes()) {
            out.push(10);
            write_bytes_vec(&mut out, sub_id.as_bytes())?;
            write_bytes_vec(&mut out, sid.as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(SOURCE_OFFSETS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        out.push(11);
        write_bytes_vec(&mut out, k.value().as_bytes())?;
        out.extend_from_slice(&v.value().to_be_bytes());
    }
    let mut moved_schedules = BTreeSet::new();
    for row in rtx
        .open_table(SCHEDULES_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let rec: ScheduleRecord = serde_json::from_slice(v.value()).map_err(|e| e.to_string())?;
        if range_contains(range_lo, range_hi, rec.target_address.as_bytes()) {
            moved_schedules.insert(k.value().to_owned());
            out.push(12);
            write_bytes_vec(&mut out, k.value().as_bytes())?;
            write_bytes_vec(&mut out, v.value())?;
        }
    }
    for row in rtx
        .open_table(TIMERS_INDEX_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        let (run_ms, sid) = k.value();
        if moved_schedules.contains(sid) {
            out.push(13);
            write_u64_vec(&mut out, run_ms);
            write_bytes_vec(&mut out, sid.as_bytes())?;
            out.push(v.value());
        }
    }
    for row in rtx
        .open_table(DIRTY_KEYS_TABLE)
        .map_err(|e| e.to_string())?
        .iter()
        .map_err(|e| e.to_string())?
    {
        let (k, v) = row.map_err(|e| e.to_string())?;
        if range_contains(range_lo, range_hi, k.value().as_bytes()) {
            out.push(14);
            write_bytes_vec(&mut out, k.value().as_bytes())?;
            out.push(v.value());
        }
    }

    Ok((base_slot, out))
}

fn read_u8_cur(r: &mut Cursor<&[u8]>) -> Result<Option<u8>, String> {
    let mut b = [0_u8; 1];
    match r.read(&mut b) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(b[0])),
        Err(e) => Err(e.to_string()),
    }
}

fn read_u32_cur(r: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut b = [0_u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_be_bytes(b))
}

fn read_u64_cur(r: &mut Cursor<&[u8]>) -> Result<u64, String> {
    let mut b = [0_u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_be_bytes(b))
}

fn read_i64_cur(r: &mut Cursor<&[u8]>) -> Result<i64, String> {
    let mut b = [0_u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(i64::from_be_bytes(b))
}

fn read_bytes_cur(r: &mut Cursor<&[u8]>) -> Result<Vec<u8>, String> {
    let len = read_u32_cur(r)? as usize;
    let mut buf = vec![0_u8; len];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

fn read_string_cur(r: &mut Cursor<&[u8]>) -> Result<String, String> {
    let raw = read_bytes_cur(r)?;
    String::from_utf8(raw).map_err(|e| e.to_string())
}

/// Apply a framed MVCC key-range stream atomically inside an existing `WriteTransaction`.
#[expect(
    clippy::too_many_lines,
    reason = "materializes all 14 data tables atomically inside a replicated WriteTransaction"
)]
pub(crate) fn apply_mvcc_stream_to_wtx(
    wtx: &redb::WriteTransaction,
    bytes: &[u8],
    replace_existing: bool,
) -> Result<(), String> {
    let mut r = Cursor::new(bytes);
    let mut magic = [0_u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if magic != SNAP_MAGIC {
        return Err(String::from("invalid range snapshot magic"));
    }
    let mut ver_b = [0_u8; 2];
    r.read_exact(&mut ver_b).map_err(|e| e.to_string())?;
    let ver = u16::from_be_bytes(ver_b);
    if ver != SNAP_VERSION {
        return Err(format!("unsupported range snapshot version {ver}"));
    }
    let _snap_slot = read_u64_cur(&mut r)?;

    if replace_existing {
        let _ = wtx.delete_table(ACTORS_TABLE);
        let _ = wtx.delete_table(INBOX_TABLE);
        let _ = wtx.delete_table(RECEIPTS_TABLE);
        let _ = wtx.delete_table(RECEIPT_EXPIRY_TABLE);
        let _ = wtx.delete_table(OUTBOX_TABLE);
        let _ = wtx.delete_table(DOMAIN_OPS_TABLE);
        let _ = wtx.delete_table(STREAMS_META_TABLE);
        let _ = wtx.delete_table(STREAMS_EVENTS_TABLE);
        let _ = wtx.delete_table(CHECKPOINTS_TABLE);
        let _ = wtx.delete_table(SUBSCRIPTIONS_TABLE);
        let _ = wtx.delete_table(SOURCE_OFFSETS_TABLE);
        let _ = wtx.delete_table(SCHEDULES_TABLE);
        let _ = wtx.delete_table(TIMERS_INDEX_TABLE);
        let _ = wtx.delete_table(DIRTY_KEYS_TABLE);
    }

    let mut t_actors = wtx.open_table(ACTORS_TABLE).map_err(|e| e.to_string())?;
    let mut t_inbox = wtx.open_table(INBOX_TABLE).map_err(|e| e.to_string())?;
    let mut t_rcpt = wtx.open_table(RECEIPTS_TABLE).map_err(|e| e.to_string())?;
    let mut t_rcpt_exp = wtx
        .open_table(RECEIPT_EXPIRY_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_outbox = wtx.open_table(OUTBOX_TABLE).map_err(|e| e.to_string())?;
    let mut t_ops = wtx
        .open_table(DOMAIN_OPS_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_smeta = wtx
        .open_table(STREAMS_META_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_sev = wtx
        .open_table(STREAMS_EVENTS_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_cp = wtx
        .open_table(CHECKPOINTS_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_sub = wtx
        .open_table(SUBSCRIPTIONS_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_src = wtx
        .open_table(SOURCE_OFFSETS_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_sched = wtx.open_table(SCHEDULES_TABLE).map_err(|e| e.to_string())?;
    let mut t_timers = wtx
        .open_table(TIMERS_INDEX_TABLE)
        .map_err(|e| e.to_string())?;
    let mut t_dirty = wtx
        .open_table(DIRTY_KEYS_TABLE)
        .map_err(|e| e.to_string())?;

    while let Some(tag) = read_u8_cur(&mut r)? {
        match tag {
            1 => {
                let k = read_string_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_actors
                    .insert(k.as_str(), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            2 => {
                let addr = read_string_cur(&mut r)?;
                let seq = read_u64_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_inbox
                    .insert((addr.as_str(), seq), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            3 => {
                let k = read_string_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_rcpt
                    .insert(k.as_str(), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            4 => {
                let exp = read_u64_cur(&mut r)?;
                let rkey = read_string_cur(&mut r)?;
                let flag = read_u8_cur(&mut r)?.ok_or_else(|| String::from("truncated expiry"))?;
                t_rcpt_exp
                    .insert((exp, rkey.as_str()), flag)
                    .map_err(|e| e.to_string())?;
            }
            5 => {
                let addr = read_string_cur(&mut r)?;
                let seq = read_u64_cur(&mut r)?;
                let idx = read_u64_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_outbox
                    .insert((addr.as_str(), seq, idx), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            6 => {
                let k = read_string_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_ops
                    .insert(k.as_str(), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            7 => {
                let k = read_string_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_smeta
                    .insert(k.as_str(), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            8 => {
                let sid = read_string_cur(&mut r)?;
                let pos = read_u64_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_sev
                    .insert((sid.as_str(), pos), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            9 => {
                let sid = read_string_cur(&mut r)?;
                let gen_id = read_u64_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_cp.insert((sid.as_str(), gen_id), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            10 => {
                let sub_id = read_string_cur(&mut r)?;
                let sid = read_string_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_sub
                    .insert((sub_id.as_str(), sid.as_str()), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            11 => {
                let k = read_string_cur(&mut r)?;
                let incoming = read_i64_cur(&mut r)?;
                let cur = t_src
                    .get(k.as_str())
                    .map_err(|e| e.to_string())?
                    .map_or(i64::MIN, |v| v.value());
                t_src
                    .insert(k.as_str(), cur.max(incoming))
                    .map_err(|e| e.to_string())?;
            }
            12 => {
                let k = read_string_cur(&mut r)?;
                let v = read_bytes_cur(&mut r)?;
                t_sched
                    .insert(k.as_str(), v.as_slice())
                    .map_err(|e| e.to_string())?;
            }
            13 => {
                let run_ms = read_u64_cur(&mut r)?;
                let sid = read_string_cur(&mut r)?;
                let flag = read_u8_cur(&mut r)?.ok_or_else(|| String::from("truncated timer"))?;
                t_timers
                    .insert((run_ms, sid.as_str()), flag)
                    .map_err(|e| e.to_string())?;
            }
            14 => {
                let k = read_string_cur(&mut r)?;
                let flag = read_u8_cur(&mut r)?.ok_or_else(|| String::from("truncated dirty"))?;
                t_dirty
                    .insert(k.as_str(), flag)
                    .map_err(|e| e.to_string())?;
            }
            other => return Err(format!("unknown range snapshot table tag {other}")),
        }
    }
    Ok(())
}

/// Delete all shard rows owned by `[range_lo, range_hi)` after an online split completes.
#[expect(
    clippy::too_many_lines,
    reason = "prunes migrated range across all key-partitioned redb tables in one WriteTransaction"
)]
pub(crate) fn prune_key_range_wtx(
    wtx: &redb::WriteTransaction,
    range_lo: &[u8],
    range_hi: &[u8],
) -> Result<usize, String> {
    let mut removed = 0_usize;

    let actor_keys: Vec<String> = {
        let tbl = wtx.open_table(ACTORS_TABLE).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let k = row.map_err(|e| e.to_string())?.0.value().to_owned();
            if range_contains(range_lo, range_hi, k.as_bytes()) {
                out.push(k);
            }
        }
        out
    };
    {
        let mut tbl = wtx.open_table(ACTORS_TABLE).map_err(|e| e.to_string())?;
        for k in &actor_keys {
            if tbl.remove(k.as_str()).map_err(|e| e.to_string())?.is_some() {
                removed += 1;
            }
        }
    }

    let inbox_keys: Vec<(String, u64)> = {
        let tbl = wtx.open_table(INBOX_TABLE).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, _) = row.map_err(|e| e.to_string())?;
            let (addr, seq) = k.value();
            if range_contains(range_lo, range_hi, addr.as_bytes()) {
                out.push((addr.to_owned(), seq));
            }
        }
        out
    };
    {
        let mut tbl = wtx.open_table(INBOX_TABLE).map_err(|e| e.to_string())?;
        for (addr, seq) in &inbox_keys {
            if tbl
                .remove((addr.as_str(), *seq))
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let mut pruned_receipts = BTreeSet::new();
    let rcpt_keys: Vec<(String, Option<u64>)> = {
        let tbl = wtx.open_table(RECEIPTS_TABLE).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, v) = row.map_err(|e| e.to_string())?;
            let stored: StoredReceipt =
                serde_json::from_slice(v.value()).map_err(|e| e.to_string())?;
            if range_contains(range_lo, range_hi, stored.record.address.as_bytes()) {
                pruned_receipts.insert(k.value().to_owned());
                out.push((k.value().to_owned(), stored.expires_at_ms));
            }
        }
        out
    };
    {
        let mut tbl = wtx.open_table(RECEIPTS_TABLE).map_err(|e| e.to_string())?;
        let mut exp_tbl = wtx
            .open_table(RECEIPT_EXPIRY_TABLE)
            .map_err(|e| e.to_string())?;
        for (rkey, exp_opt) in &rcpt_keys {
            if tbl
                .remove(rkey.as_str())
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
            if let Some(exp) = exp_opt {
                let _ = exp_tbl.remove((*exp, rkey.as_str()));
            }
        }
    }
    let _ = pruned_receipts;

    let outbox_keys: Vec<(String, u64, u64)> = {
        let tbl = wtx.open_table(OUTBOX_TABLE).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, _) = row.map_err(|e| e.to_string())?;
            let (addr, seq, idx) = k.value();
            if range_contains(range_lo, range_hi, addr.as_bytes()) {
                out.push((addr.to_owned(), seq, idx));
            }
        }
        out
    };
    {
        let mut tbl = wtx.open_table(OUTBOX_TABLE).map_err(|e| e.to_string())?;
        for (addr, seq, idx) in &outbox_keys {
            if tbl
                .remove((addr.as_str(), *seq, *idx))
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let smeta_keys: Vec<String> = {
        let tbl = wtx
            .open_table(STREAMS_META_TABLE)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let sid = row.map_err(|e| e.to_string())?.0.value().to_owned();
            if range_contains(range_lo, range_hi, stream_routing_key(&sid).as_bytes()) {
                out.push(sid);
            }
        }
        out
    };
    {
        let mut tbl = wtx
            .open_table(STREAMS_META_TABLE)
            .map_err(|e| e.to_string())?;
        for sid in &smeta_keys {
            if tbl
                .remove(sid.as_str())
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let sev_keys: Vec<(String, u64)> = {
        let tbl = wtx
            .open_table(STREAMS_EVENTS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, _) = row.map_err(|e| e.to_string())?;
            let (sid, pos) = k.value();
            if range_contains(range_lo, range_hi, stream_routing_key(sid).as_bytes()) {
                out.push((sid.to_owned(), pos));
            }
        }
        out
    };
    {
        let mut tbl = wtx
            .open_table(STREAMS_EVENTS_TABLE)
            .map_err(|e| e.to_string())?;
        for (sid, pos) in &sev_keys {
            if tbl
                .remove((sid.as_str(), *pos))
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let cp_keys: Vec<(String, u64)> = {
        let tbl = wtx
            .open_table(CHECKPOINTS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, _) = row.map_err(|e| e.to_string())?;
            let (sid, gen_id) = k.value();
            if range_contains(range_lo, range_hi, stream_routing_key(sid).as_bytes()) {
                out.push((sid.to_owned(), gen_id));
            }
        }
        out
    };
    {
        let mut tbl = wtx
            .open_table(CHECKPOINTS_TABLE)
            .map_err(|e| e.to_string())?;
        for (sid, gen_id) in &cp_keys {
            if tbl
                .remove((sid.as_str(), *gen_id))
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let sub_keys: Vec<(String, String)> = {
        let tbl = wtx
            .open_table(SUBSCRIPTIONS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, _) = row.map_err(|e| e.to_string())?;
            let (sub_id, sid) = k.value();
            if range_contains(range_lo, range_hi, stream_routing_key(sid).as_bytes()) {
                out.push((sub_id.to_owned(), sid.to_owned()));
            }
        }
        out
    };
    {
        let mut tbl = wtx
            .open_table(SUBSCRIPTIONS_TABLE)
            .map_err(|e| e.to_string())?;
        for (sub_id, sid) in &sub_keys {
            if tbl
                .remove((sub_id.as_str(), sid.as_str()))
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
        }
    }

    let sched_keys: Vec<(String, u64)> = {
        let tbl = wtx.open_table(SCHEDULES_TABLE).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let (k, v) = row.map_err(|e| e.to_string())?;
            let rec: ScheduleRecord =
                serde_json::from_slice(v.value()).map_err(|e| e.to_string())?;
            if range_contains(range_lo, range_hi, rec.target_address.as_bytes()) {
                out.push((k.value().to_owned(), rec.next_run_ms));
            }
        }
        out
    };
    {
        let mut tbl = wtx.open_table(SCHEDULES_TABLE).map_err(|e| e.to_string())?;
        let mut timers = wtx
            .open_table(TIMERS_INDEX_TABLE)
            .map_err(|e| e.to_string())?;
        for (sid, run_ms) in &sched_keys {
            if tbl
                .remove(sid.as_str())
                .map_err(|e| e.to_string())?
                .is_some()
            {
                removed += 1;
            }
            let _ = timers.remove((*run_ms, sid.as_str()));
        }
    }

    let dirty_keys: Vec<String> = {
        let tbl = wtx
            .open_table(DIRTY_KEYS_TABLE)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in tbl.iter().map_err(|e| e.to_string())? {
            let k = row.map_err(|e| e.to_string())?.0.value().to_owned();
            if range_contains(range_lo, range_hi, k.as_bytes()) {
                out.push(k);
            }
        }
        out
    };
    {
        let mut tbl = wtx
            .open_table(DIRTY_KEYS_TABLE)
            .map_err(|e| e.to_string())?;
        for k in &dirty_keys {
            if tbl.remove(k.as_str()).map_err(|e| e.to_string())?.is_some() {
                removed += 1;
            }
        }
    }

    Ok(removed)
}
